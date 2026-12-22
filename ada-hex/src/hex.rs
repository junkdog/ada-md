//! Bytes as xxd and hexyl lay them out: the offset, sixteen bytes as digits, and as characters.

use std::io::{self, BufRead};

use crate::view::{Geometry, Line, Sink, Style, To};

const PER_LINE: usize = 16;

/// Where the bytes show, from line `line` on.
pub fn geometry(line: u32) -> Geometry {
    Geometry {
        line,
        per_line: PER_LINE as u32,
        digits: 10,
        text: 60,
    }
}

/// A byte's style when nothing says what it is.
pub fn class(byte: u8) -> Style {
    match byte {
        0 => Style::Dim,
        b'!'..=b'~' => Style::Text,
        b' ' | b'\t' | b'\n' | b'\r' | 0x0b | 0x0c => Style::Space,
        _ => Style::Number,
    }
}

/// The line of `bytes`, at most sixteen, the first at `offset`, each in its style, into `line`.
fn row(line: &mut Line, offset: u64, bytes: &[u8], styles: &[Style]) {
    const DIGITS: &[u8; 16] = b"0123456789abcdef";
    // where a byte's digits start, and the characters
    const fn digits(i: usize) -> usize {
        10 + 3 * i + i / 8
    }
    const TEXT: usize = 60;
    line.clear();
    let mut text = [b' '; TEXT + PER_LINE];
    // eight digits: past 4 GiB the first are left out, as more would move the columns after them (`rows` says
    // them on a line of their own)
    for (i, digit) in text[..8].iter_mut().enumerate() {
        *digit = DIGITS[(offset >> (4 * (7 - i))) as usize & 15];
    }
    for (i, &b) in bytes.iter().enumerate() {
        text[digits(i)] = DIGITS[usize::from(b >> 4)];
        text[digits(i) + 1] = DIGITS[usize::from(b & 15)];
        text[TEXT + i] = match b {
            b' '..=b'~' => b,
            _ => b'.',
        };
    }
    let text = std::str::from_utf8(&text[..TEXT + bytes.len()]);
    line.text.push_str(text.unwrap_or_default());

    line.run_to(Style::Dim, 8);
    // the space between two bytes of a style is theirs
    let mut from = 0;
    for group in styles.chunk_by(|a, b| a == b) {
        let to = from + group.len();
        line.run_to(Style::Plain, digits(from) as u32);
        line.run_to(group[0], digits(to - 1) as u32 + 2);
        from = to;
    }
    line.run_to(Style::Plain, TEXT as u32);
    from = 0;
    for group in styles.chunk_by(|a, b| a == b) {
        from += group.len();
        line.run_to(group[0], (TEXT + from) as u32);
    }
}

/// All of `input`, its bytes styled by what kind they are.
pub fn plain(input: impl BufRead, out: &mut impl Sink) -> io::Result<()> {
    rows(input, 0, out)
}

/// The rows of `input`, whose first byte is at `offset`, and at each 4 GiB a line that says so, as the rows'
/// offsets start again at 0. ada, which goes by the rows' places, reads no view that far.
fn rows(mut input: impl BufRead, mut offset: u64, out: &mut impl Sink) -> io::Result<()> {
    let mut line = Line::default();
    let mut bytes = [0; PER_LINE];
    loop {
        let mut n = 0;
        while n < PER_LINE {
            let read = input.fill_buf()?;
            if read.is_empty() {
                break;
            }
            let take = read.len().min(PER_LINE - n);
            bytes[n..n + take].copy_from_slice(&read[..take]);
            input.consume(take);
            n += take;
        }
        if n == 0 {
            return Ok(());
        }
        if offset > 0 && offset.trailing_zeros() >= 32 {
            line.clear();
            line.add(
                Style::Dim,
                &format!("from {offset:#x}, {} GiB", offset >> 30),
            );
            out.line(&line)?;
        }
        row(&mut line, offset, &bytes[..n], &bytes.map(class)[..n]);
        out.line(&line)?;
        offset += n as u64;
    }
}

/// `bytes`, each in its style; `starts` are the first bytes of items, in order, and the lines they link to.
pub fn styled(
    bytes: &[u8],
    styles: &[Style],
    starts: &[(usize, u32)],
    out: &mut impl Sink,
) -> io::Result<()> {
    let (mut line, geometry, mut starts) = (Line::default(), geometry(0), starts);
    let rows = bytes.chunks(PER_LINE).zip(styles.chunks(PER_LINE));
    for (i, (bytes, styles)) in rows.enumerate() {
        let offset = i * PER_LINE;
        row(&mut line, offset as u64, bytes, styles);
        while let [(at, to), rest @ ..] = starts
            && *at < offset + PER_LINE
        {
            let start = geometry.digits_at((at - offset) as u32);
            line.links.push(crate::view::Link {
                start,
                end: start + 2,
                to: To::Line(*to),
            });
            starts = rest;
        }
        out.line(&line)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ansi::Ansi;

    #[test]
    fn offsets_past_4_gib_say_where_they_are() {
        let mut out = Vec::new();
        let start = (1 << 32) - 16;
        rows(&[0; 40][..], start, &mut Ansi::new(&mut out, false)).unwrap();
        let text = String::from_utf8(out).unwrap();
        let lines: Vec<&str> = text
            .lines()
            .map(|l| l.split("  ").next().unwrap())
            .collect();
        let said = "from 0x100000000, 4 GiB";
        assert_eq!(lines, ["fffffff0", said, "00000000", "00000010"]);
    }
}
