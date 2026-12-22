//! A view: lines of text with what styles them, the links between them and an outline, as `ada-hex` writes
//! one and ada reads it (ADR-54).
//!
//! A view is text. Its first lines are the header, up to a blank one:
//!
//! ```text
//! ada-view 1
//! scopes comment;markup.heading;…      the scopes runs name, `a` the first, `b` the second, …
//! bytes 12 16 10 60                    where bytes show, if they do: the first one's line, how many a
//!                                      line, and the columns of the first one's digits and character
//! ```
//!
//! Then each line is up to four fields, those at the end left out when empty, a unit separator (`\x1f`)
//! between them:
//!
//! 1. the text, without control characters;
//! 2. its runs: a length in bytes, left out when it's 1, and its scope's letter, or `_` for none;
//! 3. its links, `;` between them: `start+length:L12`, to line 12, or `start+length:B8,2+20+0`, to the item
//!    whose header is at byte 8 and 2 bytes long, with 20 bytes of content and 0 that end it;
//! 4. its level in the outline.
//!
//! Lines count from 0, columns and lengths are in bytes, and so that a line of bytes can be measured, those
//! are ASCII. A reader takes any text: what isn't as described is no run, no link.

use std::io::{self, Write};

/// A view's first line, its version with it: another version is another format.
pub const MAGIC: &str = "ada-view 1\n";

/// Between a line's fields.
const FIELD: char = '\x1f';

/// What a run of text is.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[repr(u8)]
pub enum Style {
    #[default]
    Plain,
    /// Offsets, lengths, what is said about the bytes and isn't in them.
    Dim,
    Heading,
    /// An item's type, and the bytes of its tag.
    Tag,
    /// The bytes of a length.
    Length,
    Number,
    Text,
    /// What a number or an identifier is called.
    Name,
    /// `true`, `null`.
    Constant,
    /// A whitespace byte.
    Space,
    Error,
}

/// The scopes of the styles after [`Style::Plain`], in their order.
const SCOPES: [&str; 10] = [
    "comment",
    "markup.heading",
    "entity.name.tag",
    "keyword",
    "constant.numeric",
    "string",
    "support.function",
    "constant.language",
    "constant.character.escape",
    "markup.error",
];

/// Where a link leads.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum To {
    /// A line of the view.
    Line(u32),
    Bytes(Bytes),
}

/// An item's bytes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Bytes {
    pub start: u64,
    pub header: u64,
    pub content: u64,
    pub trailer: u64,
}

impl Bytes {
    /// Past its content, and past its last byte.
    pub fn ends(&self) -> [u64; 2] {
        let content = self.content_start().saturating_add(self.content);
        [content, content.saturating_add(self.trailer)]
    }

    pub fn content_start(&self) -> u64 {
        self.start.saturating_add(self.header)
    }
}

/// A link: the bytes of its line it is on, and where it leads.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Link {
    pub start: u32,
    pub end: u32,
    pub to: To,
}

/// Where a view shows bytes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Geometry {
    /// The line of the first one.
    pub line: u32,
    /// How many a line shows.
    pub per_line: u32,
    /// The columns of a line's first byte: its two digits, and its character.
    pub digits: u32,
    pub text: u32,
}

impl Geometry {
    /// The column of the `i`th byte's digits on its line: a space between bytes, one more every eight.
    pub fn digits_at(&self, i: u32) -> u32 {
        self.digits + 3 * i + i / 8
    }

    /// The line byte `at` is on.
    pub fn line_of(&self, at: u64) -> u32 {
        let line = at / u64::from(self.per_line.max(1));
        let line = u32::try_from(line).unwrap_or(u32::MAX);
        self.line.saturating_add(line)
    }

    /// The columns of `line` that show bytes `range`, of its digits and of its characters.
    pub fn columns(&self, line: u32, range: std::ops::Range<u64>) -> Option<[(u32, u32); 2]> {
        let per_line = u64::from(self.per_line);
        let first = u64::from(line.checked_sub(self.line)?) * per_line;
        let from = range.start.max(first);
        let to = range.end.min(first + per_line);
        if from >= to {
            return None;
        }
        // within the line, whose bytes fit in 32 bits
        let (from, last) = ((from - first) as u32, (to - first - 1) as u32);
        Some([
            (self.digits_at(from), self.digits_at(last) + 2),
            (self.text + from, self.text + last + 1),
        ])
    }
}

/// `text` as a view may show it: control characters, those that turn the direction of text, and those that
/// don't show at all written as escapes. The joiners (U+200C, U+200D) stay, as Persian, Hindi and emoji are
/// written with them.
pub fn shown(text: &str) -> String {
    let turns = |c| matches!(c, '\u{61c}' | '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}');
    let hidden = |c| {
        matches!(
            c,
            '\u{ad}' | '\u{200b}' | '\u{2028}' | '\u{2029}' | '\u{2060}'..='\u{2064}' | '\u{feff}'
        )
    };
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '\n' | '\r' | '\t' => out.extend(c.escape_default()),
            c if c.is_control() || turns(c) || hidden(c) => out.extend(c.escape_unicode()),
            c => out.push(c),
        }
    }
    out
}

/// One line, as it's made.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Line {
    pub text: String,
    /// Each run's style and end, in order.
    pub runs: Vec<(Style, u32)>,
    pub links: Vec<Link>,
    /// Its level in the outline, if it's in it.
    pub level: Option<u16>,
}

impl Line {
    pub fn clear(&mut self) {
        self.text.clear();
        self.runs.clear();
        self.links.clear();
        self.level = None;
    }

    pub fn len(&self) -> u32 {
        self.text.len() as u32
    }

    pub fn is_empty(&self) -> bool {
        self.text.is_empty()
    }

    /// Add `text`, without control characters, in `style`.
    pub fn add(&mut self, style: Style, text: &str) {
        self.text.push_str(text);
        self.styled(style);
    }

    /// The text added since the last run is `style`.
    pub fn styled(&mut self, style: Style) {
        self.run_to(style, self.len());
    }

    /// The text from the last run to `end` is `style`.
    pub fn run_to(&mut self, style: Style, end: u32) {
        match self.runs.last_mut() {
            Some((last, to)) if *last == style => *to = end,
            Some((_, to)) if *to == end => {}
            _ if end == 0 => {}
            _ => self.runs.push((style, end)),
        }
    }

    /// The text from `start` on leads to `to`.
    pub fn link(&mut self, start: u32, to: To) {
        let end = self.len();
        self.links.push(Link { start, end, to });
    }
}

/// Takes a view a line at a time.
pub trait Sink {
    /// Before the first line: where the view shows bytes.
    fn begin(&mut self, bytes: Option<Geometry>) -> io::Result<()>;
    fn line(&mut self, line: &Line) -> io::Result<()>;
}

/// Writes a view as ada reads it.
pub struct Writer<W> {
    out: W,
    buf: String,
}

impl<W: Write> Writer<W> {
    pub fn new(out: W) -> Self {
        let buf = String::new();
        Self { out, buf }
    }
}

/// Add `n` in decimal.
fn number(out: &mut String, n: u64) {
    // a run's length, nearly always
    if n < 100 {
        if n >= 10 {
            out.push(char::from(b'0' + (n / 10) as u8));
        }
        out.push(char::from(b'0' + (n % 10) as u8));
        return;
    }
    let (mut digits, mut at, mut n) = ([0; 20], 20, n);
    loop {
        at -= 1;
        digits[at] = b'0' + (n % 10) as u8;
        n /= 10;
        if n == 0 {
            break;
        }
    }
    out.extend(digits[at..].iter().map(|&d| char::from(d)));
}

impl<W: Write> Sink for Writer<W> {
    fn begin(&mut self, bytes: Option<Geometry>) -> io::Result<()> {
        writeln!(self.out, "{MAGIC}scopes {}", SCOPES.join(";"))?;
        if let Some(Geometry {
            line,
            per_line,
            digits,
            text,
        }) = bytes
        {
            writeln!(self.out, "bytes {line} {per_line} {digits} {text}")?;
        }
        writeln!(self.out)
    }

    fn line(&mut self, line: &Line) -> io::Result<()> {
        let buf = &mut self.buf;
        buf.clear();
        buf.push_str(&line.text);
        let fields = match (line.runs.is_empty(), line.links.is_empty(), line.level) {
            (_, _, Some(_)) => 3,
            (_, false, _) => 2,
            (false, ..) => 1,
            _ => 0,
        };
        if fields > 0 {
            buf.push(FIELD);
            let mut from = 0;
            for &(style, end) in &line.runs {
                if end - from != 1 {
                    number(buf, (end - from).into());
                }
                buf.push(match style {
                    Style::Plain => '_',
                    style => char::from(b'a' + style as u8 - 1),
                });
                from = end;
            }
        }
        if fields > 1 {
            buf.push(FIELD);
            for (i, &Link { start, end, to }) in line.links.iter().enumerate() {
                if i > 0 {
                    buf.push(';');
                }
                number(buf, start.into());
                buf.push('+');
                number(buf, (end - start).into());
                match to {
                    To::Line(line) => {
                        buf.push_str(":L");
                        number(buf, line.into());
                    }
                    To::Bytes(b) => {
                        let numbers = [
                            (":B", b.start),
                            (",", b.header),
                            ("+", b.content),
                            ("+", b.trailer),
                        ];
                        for (before, n) in numbers {
                            buf.push_str(before);
                            number(buf, n);
                        }
                    }
                }
            }
        }
        if let Some(level) = line.level {
            buf.push(FIELD);
            number(buf, level.into());
        }
        buf.push('\n');
        self.out.write_all(buf.as_bytes())
    }
}

/// A view's header, read.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Header<'a> {
    pub scopes: Vec<&'a str>,
    pub bytes: Option<Geometry>,
    /// Its bytes: the view's first line starts after them.
    pub len: usize,
}

/// The header of `view`, if it is one of this version.
pub fn header(view: &str) -> Option<Header<'_>> {
    let mut rest = view.strip_prefix(MAGIC)?;
    let mut header = Header::default();
    while let Some((line, after)) = rest.split_once('\n') {
        rest = after;
        match line.split_once(' ') {
            Some(("scopes", scopes)) => header.scopes = scopes.split(';').collect(),
            Some(("bytes", numbers)) => {
                let mut n = numbers.split(' ').map(|n| n.parse::<u32>().ok());
                let mut next = || n.next().flatten();
                header.bytes = (|| {
                    let geometry = Geometry {
                        line: next()?,
                        per_line: next()?,
                        digits: next()?,
                        text: next()?,
                    };
                    // columns a line can have, so that sums of them stay in range
                    let sane = |n| n <= 1 << 16;
                    let Geometry { per_line, .. } = geometry;
                    (per_line > 0 && sane(per_line) && sane(geometry.digits) && sane(geometry.text))
                        .then_some(geometry)
                })();
            }
            // a blank line ends it; one this version doesn't know is passed over
            None if line.is_empty() => break,
            _ => {}
        }
    }
    header.len = view.len() - rest.len();
    Some(header)
}

/// A line of a view, its fields told apart.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Fields<'a> {
    pub text: &'a str,
    runs: &'a str,
    links: &'a str,
    level: &'a str,
}

/// The fields of `line`, without its end.
pub fn fields(line: &str) -> Fields<'_> {
    let mut fields = line.split(FIELD);
    let mut next = || fields.next().unwrap_or_default();
    let text = next();
    // a control character may show as another number of bytes, and then nothing after it is where it says
    let control = |b: &u8| *b < b' ' || *b == 0x7f;
    if text.as_bytes().iter().any(control) || !text.is_ascii() && text.contains(char::is_control) {
        return Fields {
            text,
            ..Fields::default()
        };
    }
    Fields {
        text,
        runs: next(),
        links: next(),
        level: next(),
    }
}

impl<'a> Fields<'a> {
    /// Each run's end, no further than the text's, and the index of its scope in the header.
    pub fn runs(self) -> impl Iterator<Item = (u32, Option<usize>)> + 'a {
        let (text, mut n, mut end) = (self.text, None::<u32>, 0_u32);
        self.runs.bytes().filter_map(move |b| {
            if b.is_ascii_digit() {
                let digit = u32::from(b - b'0');
                n = Some(n.unwrap_or(0).saturating_mul(10).saturating_add(digit));
                return None;
            }
            let was = end;
            let to = end.saturating_add(n.take().unwrap_or(1));
            end = text.floor_char_boundary(to as usize) as u32;
            let scope = b.is_ascii_lowercase().then(|| usize::from(b - b'a'));
            (end > was).then_some((end, scope))
        })
    }

    /// Its links on text of the line.
    pub fn links(self) -> impl Iterator<Item = Link> + 'a {
        let text = self.text;
        self.links.split(';').filter_map(move |link| {
            let (place, to) = link.split_once(':')?;
            let (start, len) = place.split_once('+')?;
            let start: u32 = start.parse().ok()?;
            let end = start.checked_add(len.parse().ok()?)?;
            if start >= end || text.get(start as usize..end as usize).is_none() {
                return None;
            }
            let to = match to.split_at_checked(1)? {
                ("L", line) => To::Line(line.parse().ok()?),
                ("B", item) => {
                    let (start, sizes) = item.split_once(',')?;
                    let mut sizes = sizes.split('+').map(|n| n.parse::<u64>().ok());
                    let mut size = || sizes.next().flatten();
                    To::Bytes(Bytes {
                        start: start.parse().ok()?,
                        header: size()?,
                        content: size()?,
                        trailer: size()?,
                    })
                }
                _ => return None,
            };
            Some(Link { start, end, to })
        })
    }

    /// Its level in the outline, if it's in it.
    pub fn level(self) -> Option<u16> {
        self.level.parse().ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line() -> Line {
        let mut line = Line::default();
        line.add(Style::Dim, "8");
        line.add(Style::Plain, "  ");
        line.add(Style::Tag, "SEQUENCE");
        line.link(
            3,
            To::Bytes(Bytes {
                start: 8,
                header: 2,
                content: 20,
                trailer: 0,
            }),
        );
        line.add(Style::Text, " \"é\"");
        line.link(11, To::Line(12));
        line.level = Some(1);
        line
    }

    #[test]
    fn a_line_reads_as_it_was_written() {
        let mut out = Vec::new();
        let mut writer = Writer::new(&mut out);
        let bytes = Geometry {
            line: 3,
            per_line: 16,
            digits: 10,
            text: 60,
        };
        writer.begin(Some(bytes)).unwrap();
        writer.line(&line()).unwrap();
        writer.line(&Line::default()).unwrap();
        let text = String::from_utf8(out).unwrap();
        let header = header(&text).unwrap();
        assert_eq!(
            (header.bytes, &header.scopes[..]),
            (Some(bytes), &SCOPES[..])
        );
        let lines: Vec<&str> = text[header.len..].split_terminator('\n').collect();
        assert_eq!(
            lines,
            [
                "8  SEQUENCE \"é\"\x1fa2_8c5f\x1f3+8:B8,2+20+0;11+5:L12\x1f1",
                ""
            ]
        );
        let read = fields(lines[0]);
        assert_eq!(read.text, line().text);
        let runs: Vec<_> = read.runs().collect();
        assert_eq!(
            runs,
            [(1, Some(0)), (3, None), (11, Some(2)), (16, Some(5))]
        );
        assert_eq!(read.links().collect::<Vec<_>>(), line().links);
        assert_eq!(read.level(), Some(1));
        assert_eq!(fields("").level(), None);
    }

    #[test]
    fn any_text_reads() {
        assert_eq!(header("ada-view 2\n\n"), None);
        assert_eq!(header(MAGIC).unwrap().len, MAGIC.len());
        let bad = header("ada-view 1\nbytes 1 0 2 3\nnew thing\nscopes\n\nx").unwrap();
        assert_eq!((bad.bytes, bad.scopes.len()), (None, 0));
        // runs past the text's end and inside a character; links on nothing, or to nowhere
        let line = "aé\x1f2a99999999999b\x1f0+0:L1;0+2:L1;0+9:L1;0+1:X;0+1:L;0+1:B1,2;0+1:L4\x1fx";
        let read = fields(line);
        assert_eq!(
            read.runs().collect::<Vec<_>>(),
            [(1, Some(0)), (3, Some(1))]
        );
        let links: Vec<Link> = read.links().collect();
        assert_eq!(links.len(), 1);
        assert_eq!(links[0].to, To::Line(4));
        assert_eq!(read.level(), None);
        for line in ["a\tb\x1f3a", "a\u{9b}b\x1f3a"] {
            assert_eq!(fields(line).runs().count(), 0, "{line:?}");
        }
    }

    #[test]
    fn bytes_have_two_places_on_a_line() {
        let g = Geometry {
            line: 5,
            per_line: 16,
            digits: 10,
            text: 60,
        };
        assert_eq!((g.line_of(0), g.line_of(15), g.line_of(16)), (5, 5, 6));
        assert_eq!(g.columns(5, 0..2), Some([(10, 15), (60, 62)]));
        // over the gap in the middle, then what is left on the next line
        assert_eq!(g.columns(5, 7..17), Some([(31, 58), (67, 76)]));
        assert_eq!(g.columns(6, 7..17), Some([(10, 12), (60, 61)]));
        assert_eq!((g.columns(7, 7..17), g.columns(4, 0..2)), (None, None));
        assert_eq!(g.columns(5, 3..3), None);
    }

    #[test]
    fn control_characters_are_written_out() {
        assert_eq!(
            shown("a\tb\x1b[31m\u{202e}\u{9b}é\x1f"),
            "a\\tb\\u{1b}[31m\\u{202e}\\u{9b}é\\u{1f}"
        );
        // and those that don't show, but for a joiner
        assert_eq!(
            shown("\u{61c}a\u{ad}\u{200b}\u{2060}b\u{feff}\u{200d}"),
            "\\u{61c}a\\u{ad}\\u{200b}\\u{2060}b\\u{feff}\u{200d}"
        );
    }
}
