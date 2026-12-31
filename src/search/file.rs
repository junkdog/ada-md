//! The searchable text of a [whole file](crate::doc::CodeBlock::whole_file) (SRCH-006): a file of
//! code, a log, a man page. Its units are its lines, so it is searched in the text its document
//! holds, with only where each line starts beside it. A line not shown as it is written (tabs,
//! other control characters) is searched as shown, in a copy; the `\r` of a line that ends in
//! `\r\n` isn't in its line, and no pattern [compiled](super::compile) here takes it for `.`.
//!
//! Copied out whole, as a note's units are, an 80 MB log took 160 MB more on its first search.
//!
//! Held to the units of the same text in a note's block by `layout::tests`.
//!
//! In a view (ACT-006) a pattern of [bytes as hex](Regex::hex) is searched in the bytes its rows show, so
//! it's found over the gap in a row's middle and over its end (ACT-027).

use std::ops::Range;

use ada_hex::view::Geometry;

use super::splice::stays_in_line;
use super::{MAX_MATCHES, Match, Regex, SearchMap, UnitKind, pieces};
use crate::doc::{BlockKind, CodeBlock, Doc, UnitId, line_starts};
use crate::layout::{block_needs_expanding, expand_tabs_onto, needs_expanding, seek};
use crate::text::Text;

/// A whole file's lines, the search's units.
#[derive(Debug, PartialEq, Eq)]
pub(super) struct Lines {
    /// The file's text, shared with its document.
    text: Text,
    /// Where each line starts in it.
    starts: Vec<u32>,
    /// The lines not shown as they are written, as shown, a `\n` after each.
    copied: String,
    /// Those lines, in order.
    copies: Vec<Copied>,
    /// Where a view shows bytes, their characters after their digits.
    rows: Option<Geometry>,
}

/// A line of [`Lines::copied`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Copied {
    line: UnitId,
    /// Where it starts there.
    start: u32,
}

/// The block of a document that is a whole file, unless it shows as a diagram.
pub(super) fn whole_file(doc: &Doc) -> Option<&CodeBlock> {
    match &doc.blocks.first()?.kind {
        BlockKind::Code(code) if code.whole_file && code.diagram.is_none() => Some(code),
        _ => None,
    }
}

impl Lines {
    /// The lines of `doc`, if it is a whole file.
    pub fn of(doc: &Doc) -> Option<Self> {
        let code = whole_file(doc)?;
        let lines = doc.unit_count as usize;
        let mut starts = match doc.line_starts.get(..lines) {
            Some(starts) => starts.to_vec(),
            // a piece of a longer file has none (`doc::file::code_piece`)
            None => line_starts(&code.text),
        };
        // a text without lines starts one
        starts.truncate(lines);
        let rows = doc.view.as_ref().and_then(|v| v.bytes);
        let mut of = Lines {
            text: code.text.clone(),
            starts,
            copied: String::new(),
            copies: Vec::new(),
            // any text may say that it's a view
            rows: rows.filter(|r| r.per_line > 0 && r.digits_at(r.per_line - 1) + 2 <= r.text),
        };
        of.copy_from(0);
        Some(of)
    }

    /// Take the lines `doc`, whose lines these are, [grew](crate::doc::file::append) by; false
    /// when it's no whole file.
    pub fn grow(&mut self, doc: &Doc) -> bool {
        let first = self.starts.len();
        let (Some(code), Some(new)) = (
            whole_file(doc),
            doc.line_starts.get(first..doc.unit_count as usize),
        ) else {
            return false;
        };
        self.text = code.text.clone();
        self.starts.extend_from_slice(new);
        self.copy_from(first);
        true
    }

    /// Copy the lines from `first` on that aren't shown as they are written.
    fn copy_from(&mut self, first: usize) {
        let Some(&from) = self.starts.get(first) else {
            return;
        };
        let rest = self.text.len() - from as usize;
        if !block_needs_expanding(&self.text[from as usize..]) {
            return;
        }
        for line in first..self.starts.len() {
            let written = written(&self.text, &self.starts, line);
            if !needs_expanding(written) {
                continue;
            }
            if self.copied.is_empty() {
                // for all of them up front, as a layout takes it: what isn't filled isn't touched
                self.copied.reserve(rest + rest / 4);
            }
            self.copies.push(Copied {
                line: line as UnitId,
                start: self.copied.len() as u32,
            });
            expand_tabs_onto(written, &mut self.copied);
            self.copied.push('\n');
        }
    }

    pub fn len(&self) -> usize {
        self.starts.len()
    }

    /// How long the file's text is.
    pub fn bytes(&self) -> usize {
        self.text.len()
    }

    /// The first line past `from` that starts `bytes` or more after it, or the line count.
    pub fn line_past(&self, from: usize, bytes: usize) -> usize {
        let Some(&start) = self.starts.get(from) else {
            return self.starts.len();
        };
        let to = start as usize + bytes;
        from + 1 + self.starts[from + 1..].partition_point(|&s| (s as usize) < to)
    }

    /// The first of the lines before `until` that take `bytes` at most, or the one before it alone.
    pub fn line_before(&self, until: usize, bytes: usize) -> usize {
        let last = until.saturating_sub(1);
        let end = (self.starts.get(until)).map_or(self.text.len(), |&s| s as usize);
        let before = &self.starts[..last.min(self.starts.len())];
        before.partition_point(|&s| s as usize + bytes < end)
    }

    /// Line `line` as shown.
    pub fn line(&self, line: UnitId) -> &str {
        match self.copies.binary_search_by_key(&line, |c| c.line) {
            Ok(i) => &self.copied[self.copies[i].start as usize..self.copy_end(i)],
            Err(_) if (line as usize) < self.starts.len() => {
                written(&self.text, &self.starts, line as usize)
            }
            Err(_) => "",
        }
    }

    /// Where copy `i` ends, before its `\n`.
    fn copy_end(&self, i: usize) -> usize {
        (self.copies.get(i + 1)).map_or(self.copied.len(), |c| c.start as usize) - 1
    }

    /// Every match of `re` in the lines from `first` on, put after those in the lines before them,
    /// `out`, [`MAX_MATCHES`] in all. False, and `out` is left as it was, where matches in some of
    /// the lines can't be told alone: the pattern may match across them.
    pub fn find_from(&self, re: &Regex, first: UnitId, out: &mut Vec<Match>) -> bool {
        let alone = stays_in_line(re.as_str());
        if !alone && first > 0 {
            return false;
        }
        if !alone && out.len() < MAX_MATCHES {
            let text: &str = &self.text;
            let text = text.strip_suffix('\n').unwrap_or(text);
            if !self.copies.is_empty() || memchr::memchr(b'\r', text.as_bytes()).is_some() {
                *out = self.as_units().find(re);
                return true;
            }
        }
        self.find_lines(re, first..self.starts.len() as UnitId, out);
        true
    }

    /// [`Lines::find_in`] in a view, of a pattern that writes the bytes `hex`: those among a row's
    /// digits, and the text `re` matches beside them, in the tree, the offsets and the characters.
    ///
    /// Each row is searched from its start, so what is found in it doesn't depend on `lines`. Bytes that
    /// go on in the next row match in the row they start in, as any match is clipped to its line.
    fn find_bytes(
        &self,
        re: &Regex,
        (rows, hex): (Geometry, &str),
        lines: Range<UnitId>,
        out: &mut Vec<Match>,
    ) {
        let end = lines.end.min(self.starts.len() as UnitId);
        let at = |line: UnitId| {
            (self.starts.get(line as usize)).map_or(self.text.len(), |&s| s as usize)
        };
        let from = at(lines.start);
        let mut text = (re.find_iter(&self.text[from..at(end)]))
            .map(|m| (from + m.start(), from + m.end()))
            .peekable();
        for line in lines.start..end {
            if out.len() >= MAX_MATCHES {
                break;
            }
            let (start, next) = (at(line), at(line + 1));
            let mut push = |from: usize, to: usize| {
                out.push(Match {
                    unit: line,
                    start: from as u32,
                    end: to as u32,
                });
            };
            // where its bytes' digits are
            let digits = match line >= rows.line {
                true => start + rows.digits as usize..start + rows.text as usize,
                false => next..next,
            };
            while let Some((a, b)) = text.next_if(|m| m.0 < next.min(digits.start)) {
                push(a - start, b - start);
            }
            if digits.start >= next {
                continue;
            }
            let row = self.line(line).as_bytes();
            let mut i = 0;
            while i < rows.per_line {
                let col = rows.digits_at(i) as usize;
                let Some(shown) = row.get(col..) else {
                    break;
                };
                let found = (shown.starts_with(&hex.as_bytes()[..2]))
                    .then(|| self.bytes_from(&rows, hex, (line, i)))
                    .flatten();
                i += match found {
                    Some(n) => {
                        let last = 2 * (n as usize - 1);
                        let len = (hex.len() - last).min(2);
                        push(col, rows.digits_at(i + n - 1) as usize + len);
                        n
                    }
                    None => 1,
                };
            }
            while let Some((a, b)) = text.next_if(|m| m.0 < next) {
                if a >= digits.end {
                    push(a - start, b - start);
                }
            }
        }
        out.truncate(MAX_MATCHES);
    }

    /// How many of the bytes `hex` row `line` shows from its byte `i` on, if they are there and the others
    /// at the start of the rows after it.
    fn bytes_from(
        &self,
        rows: &Geometry,
        hex: &str,
        (mut line, mut i): (UnitId, u32),
    ) -> Option<u32> {
        let mut row = self.line(line).as_bytes();
        let mut here = None;
        for (n, byte) in hex.as_bytes().chunks(2).enumerate() {
            if i == rows.per_line {
                here.get_or_insert(n as u32);
                (line, i) = (line + 1, 0);
                row = self.line(line).as_bytes();
            }
            if !row.get(rows.digits_at(i) as usize..)?.starts_with(byte) {
                return None;
            }
            i += 1;
        }
        Some(here.unwrap_or(hex.len().div_ceil(2) as u32))
    }

    /// Every match of `re` in lines `lines`, put after `out`'s, [`MAX_MATCHES`] in all: a pattern
    /// that [stays in a line](stays_in_line), or one in a file whose text is what shows, matched
    /// in all its lines. A long text is searched by several threads for the first kind (SRCH-013).
    pub fn find_lines(&self, re: &Regex, lines: Range<UnitId>, out: &mut Vec<Match>) {
        let room = MAX_MATCHES.saturating_sub(out.len());
        if room == 0 {
            return;
        }
        let Some((threads, cuts)) = self.cuts(re, &lines) else {
            return self.find_in(re, lines, out);
        };
        let found = pieces::find(threads, cuts.len() - 1, room, |k, out| {
            self.find_in(re, cuts[k]..cuts[k + 1], out);
        });
        out.reserve(found.iter().map(Vec::len).sum::<usize>().min(room));
        for piece in found {
            let room = MAX_MATCHES - out.len();
            out.extend_from_slice(&piece[..piece.len().min(room)]);
        }
    }

    /// How many threads search `lines`, where the pieces they do start, and the last one's end. `None`
    /// where this thread searches them alone.
    fn cuts(&self, re: &Regex, lines: &Range<UnitId>) -> Option<(usize, Vec<UnitId>)> {
        let end = (lines.end as usize).min(self.starts.len());
        let mut line = lines.start as usize;
        let from = *self.starts.get(line)? as usize;
        let to = (self.starts.get(end)).map_or(self.text.len(), |&s| s as usize);
        let threads = pieces::threads(re, to.saturating_sub(from));
        if threads < 2 || !stays_in_line(re.as_str()) {
            return None;
        }
        let mut cuts = vec![lines.start];
        while line < end {
            line = self.line_past(line, pieces::PIECE).min(end);
            cuts.push(line as UnitId);
        }
        Some((threads, cuts))
    }

    /// [`Lines::find_lines`] on this thread.
    fn find_in(&self, re: &Regex, lines: Range<UnitId>, out: &mut Vec<Match>) {
        let first = lines.start;
        let Some(&from) = self.starts.get(first as usize) else {
            return;
        };
        if out.len() >= MAX_MATCHES || lines.is_empty() {
            return;
        }
        if let Some((rows, hex)) = self.rows.zip(re.hex())
            && self.copies.is_empty()
        {
            return self.find_bytes(re, (rows, hex), lines, out);
        }
        let text: &str = &self.text;
        let text = text.strip_suffix('\n').unwrap_or(text);
        // up to the next line's `\n`, which no pattern matched here takes
        let text = match self.starts.get(lines.end as usize) {
            Some(&next) => &text[..next as usize - 1],
            None => text,
        };

        // the copied lines' matches, and the text's but for those lines', both in order
        let skipped = self.copies.partition_point(|c| c.line < first);
        let to = self.copies.partition_point(|c| c.line < lines.end);
        let copies = &self.copies[skipped..to];
        let at_copy =
            |i: usize| (self.copies.get(i)).map_or(self.copied.len(), |c| c.start as usize);
        let (base, past) = (at_copy(skipped), at_copy(to));
        let mut at = 0;
        let in_copies = re.find_iter(&self.copied[base..past]).filter_map(|m| {
            if m.is_empty() {
                return None;
            }
            let start = (base + m.start()) as u32;
            at = seek(copies, at, |c| c.start <= start) - 1;
            let end = (base + m.end()).min(self.copy_end(skipped + at)) as u32;
            let copy = copies[at];
            (start < end).then(|| Match {
                unit: copy.line,
                start: start - copy.start,
                end: end - copy.start,
            })
        });
        let (mut line, mut near) = (first as usize, 0);
        let in_text = re.find_iter(&text[from as usize..]).filter_map(|m| {
            if m.is_empty() {
                return None;
            }
            let start = from + m.start() as u32;
            line = seek(&self.starts, line, |&s| s <= start) - 1;
            near = seek(copies, near, |c| (c.line as usize) < line);
            if (copies.get(near)).is_some_and(|c| c.line as usize == line) {
                return None;
            }
            let at = self.starts[line];
            let end = at + written(text, &self.starts, line).len() as u32;
            let end = end.min(from + m.end() as u32);
            (start < end).then(|| Match {
                unit: line as UnitId,
                start: start - at,
                end: end - at,
            })
        });
        let mut in_copies = in_copies.peekable();
        for m in in_text {
            while let Some(copied) = in_copies.next_if(|c| c.unit < m.unit) {
                out.push(copied);
            }
            out.push(m);
            if out.len() >= MAX_MATCHES {
                out.truncate(MAX_MATCHES);
                return;
            }
        }
        out.extend(in_copies.take(MAX_MATCHES - out.len()));
    }

    /// Every line as shown, as a note's units are: for a pattern that may match across lines, in a
    /// file where the text between them isn't what shows.
    fn as_units(&self) -> SearchMap {
        let mut map = SearchMap::default();
        (map.text).reserve(self.text.len() + self.copied.len() + 1);
        map.units.reserve(self.starts.len());
        // the next copy, walked beside the lines
        let mut next = 0;
        for line in 0..self.starts.len() {
            let shown = match self.copies.get(next) {
                Some(c) if c.line as usize == line => {
                    next += 1;
                    &self.copied[c.start as usize..self.copy_end(next - 1)]
                }
                _ => written(&self.text, &self.starts, line),
            };
            map.push(shown, UnitKind::Visible);
        }
        map.text.pop();
        map
    }
}

/// Line `line` of `text`, whose lines start at `starts`, as it is written.
pub(super) fn written<'a>(text: &'a str, starts: &[u32], line: usize) -> &'a str {
    let start = starts[line] as usize;
    let line = match starts.get(line + 1) {
        Some(&next) => &text[start..next as usize - 1],
        None => {
            let rest = &text[start..];
            rest.strip_suffix('\n').unwrap_or(rest)
        }
    };
    line.strip_suffix('\r').unwrap_or(line)
}

#[cfg(test)]
mod tests {
    use super::super::compile;
    use super::*;
    use crate::doc::file::{Shared, append, code};

    /// ACT-027: bytes are found wherever a view's rows show them, and in some of its lines as in all.
    #[test]
    fn a_views_bytes_are_found_over_its_gaps() {
        // an OCTET STRING of 40 bytes, 0 to 39
        let der: Vec<u8> = [4, 40].into_iter().chain(0..40).collect();
        let view = crate::hexview::tests::view_of("a.der", &der);
        let doc = crate::hexview::doc(&view.into());
        let map = Lines::of(&doc).unwrap();
        let first = doc.view.as_ref().unwrap().bytes.unwrap().line;
        // each match's row and text
        let found = |pattern: &str| {
            let re = compile(pattern).unwrap();
            let mut all = Vec::new();
            assert!(map.find_from(&re, 0, &mut all));
            let mut apart = Vec::new();
            for line in 0..map.len() as UnitId {
                map.find_lines(&re, line..line + 1, &mut apart);
            }
            assert_eq!(all, apart, "{pattern}");
            let shown = all.iter().map(|m| {
                let text = &map.line(m.unit)[m.start as usize..m.end as usize];
                (i64::from(m.unit) - i64::from(first), text.to_owned())
            });
            shown.collect::<Vec<_>>()
        };
        let one = |row, text: &str| vec![(row, text.to_owned())];
        assert_eq!(found("00 01"), one(0, "00 01"));
        // over the gap, as it's typed too, however it's written
        assert_eq!(found("05 06"), one(0, "05  06"));
        assert_eq!(found("05 0"), one(0, "05  0"));
        assert_eq!(found("05:06"), one(0, "05  06"));
        // and in the tree, where the string's value is written without blanks
        let value = (-3, "04050607".to_owned());
        assert_eq!(found("04050607"), [value, (0, "04 05  06 07".to_owned())]);
        // over a row's end, in the row it starts in, and over a whole row
        assert_eq!(found("0c 0D 0e 0f"), one(0, "0c 0d"));
        let long: Vec<String> = (13..31).map(|b| format!("{b:02x}")).collect();
        assert_eq!(found(&long.join(" ")), one(0, "0d"));
        // not past the last byte, nor where an offset or the characters come in between
        for none in ["27 28", "0f 0d", "00 04 28", "20 21 23", "0d 2e"] {
            assert_eq!(found(none), [], "{none}");
        }
        // the text beside the digits: an offset, which no bytes are
        assert_eq!(found("00000010"), one(1, "00000010"));

        // bytes over bytes: each row from its start
        let view = crate::hexview::tests::view_of("a.bin", &[0; 40]);
        let map = Lines::of(&crate::hexview::doc(&view.into())).unwrap();
        let mut zeros = Vec::new();
        assert!(map.find_from(&compile("00 00 00").unwrap(), 0, &mut zeros));
        let rows = zeros.chunk_by(|a, b| a.unit == b.unit).map(<[Match]>::len);
        assert_eq!(rows.collect::<Vec<_>>(), [6, 6, 2]);
    }

    /// At [`MAX_MATCHES`] the first matches are kept, a copied line's among them, and a file that
    /// grows past it adds none.
    #[test]
    fn the_first_matches_are_kept() {
        let re = compile("x").unwrap();
        // every third line is copied
        let line = |i: usize| match i % 3 {
            0 => "\tx x\n",
            _ => "x x\n",
        };
        let lines = MAX_MATCHES / 2 - 2;
        let text: String = (0..lines).map(line).collect();
        let mut doc = code(&text, None);
        let mut map = Lines::of(&doc).unwrap();
        let mut found = Vec::new();
        assert!(map.find_from(&re, 0, &mut found));
        assert_eq!(found.len(), MAX_MATCHES - 4);
        assert_eq!(found, map.as_units().find(&re));

        let more: String = (lines..lines + 9).map(line).collect();
        assert!(append(&mut doc, (&more, None), &Shared::default()));
        assert!(map.grow(&doc));
        assert!(map.find_from(&re, lines as UnitId, &mut found));
        assert_eq!(found.len(), MAX_MATCHES);
        assert_eq!(found, map.as_units().find(&re));
        assert!(map.find_from(&re, lines as UnitId + 5, &mut found));
        assert_eq!(found.len(), MAX_MATCHES);

        // copied lines alone, past it
        let map = Lines::of(&code(&"\tx x\n".repeat(lines + 9), None)).unwrap();
        found.clear();
        assert!(map.find_from(&re, 0, &mut found));
        assert_eq!(found.len(), MAX_MATCHES);
        assert_eq!(found, map.as_units().find(&re));
    }

    /// Searched in pieces, a text's lines have the matches they have searched as one, wherever the
    /// lines asked for start and end: with copied lines, `\r\n`, blank lines, one longer than a
    /// piece, and no `\n` at the end.
    #[test]
    fn pieces_have_the_matches_of_the_whole() {
        let mut text = String::new();
        for i in 0..60 {
            text += match i % 7 {
                0 => "\tset x = \u{e9}s\n",
                1 => "xx x\r\n",
                2 => "\n",
                3 => "a line of words, some of them axe and xenon\n",
                _ => "tax 12\n",
            };
            if i == 30 {
                text += &"long x ".repeat(2 * pieces::PIECE / 7);
                text.push('\n');
            }
        }
        for text in [text.as_str(), text.trim_end()] {
            let map = Lines::of(&code(text, None)).unwrap();
            let lines = map.len() as UnitId;
            for pattern in [
                "x", "s", "xenon", r"\bx\b", "[a-z]+", "x .", "zq", r"\d+", "x|",
            ] {
                let re = compile(pattern).unwrap();
                if crate::cores() > 1 {
                    let (_, cuts) = map.cuts(&re, &(0..lines)).expect("a long text");
                    assert!(cuts.len() > 4 && cuts.is_sorted(), "{cuts:?}");
                    assert_eq!((cuts[0], cuts[cuts.len() - 1]), (0, lines));
                }
                for range in [0..lines, 5..lines, 0..lines - 3, 9..40] {
                    let (mut pieces, mut one) = (Vec::new(), Vec::new());
                    map.find_lines(&re, range.clone(), &mut pieces);
                    map.find_in(&re, range.clone(), &mut one);
                    assert_eq!(pieces, one, "{pattern} in {range:?}");
                }
            }
            // one that may match across lines is searched as one
            let re = compile(r"x\s").unwrap();
            assert_eq!(map.cuts(&re, &(0..lines)), None);
        }
    }
}
