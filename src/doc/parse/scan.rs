//! What a piece of one line is: the small recognizers stages 2 and 3 share.

use std::borrow::Cow;

use crate::doc::{Align, Task};

use super::blocks::Def;
use super::entities;

/// ASCII blanks but for line ends.
#[inline]
pub fn ws(c: u8) -> bool {
    matches!(c, b' ' | b'\t' | 0x0b | 0x0c)
}

pub fn blank(s: &[u8]) -> bool {
    s.iter().all(|&c| ws(c))
}

/// A thematic break: three or more of one of `*-_`, with blanks between.
pub fn rule(s: &[u8]) -> bool {
    let Some(&ch) = s.first() else { return false };
    let mut n = 0;
    for &c in s {
        match c {
            _ if c == ch => n += 1,
            b' ' | b'\t' => {}
            _ => return false,
        }
    }
    n >= 3
}

pub fn atx(s: &[u8]) -> Option<usize> {
    let n = s.iter().take(7).take_while(|&&c| c == b'#').count();
    ((1..=6).contains(&n) && s.get(n).is_none_or(|&c| ws(c))).then_some(n)
}

/// An ATX heading's text between `from` and `to`, its closing `#`s off.
pub fn atx_text(b: &[u8], mut from: usize, mut to: usize) -> (usize, usize) {
    while from < to && ws(b[from]) {
        from += 1;
    }
    while to > from && ws(b[to - 1]) {
        to -= 1;
    }
    let mut p = to;
    while p > from && b[p - 1] == b'#' {
        p -= 1;
    }
    if p == from {
        return (from, from);
    }
    if p < to && ws(b[p - 1]) {
        to = p;
        while to > from && ws(b[to - 1]) {
            to -= 1;
        }
    }
    (from, to)
}

/// How many characters a line's opening fence has.
pub fn fence(s: &[u8]) -> Option<usize> {
    let ch = s[0];
    let n = s.iter().take_while(|&&c| c == ch).count();
    (n >= 3 && (ch == b'~' || memchr::memchr(b'`', &s[n..]).is_none())).then_some(n)
}

pub fn closes_fence(s: &[u8], ch: u8, n: usize) -> bool {
    let indent = s.iter().take(3).take_while(|&&c| c == b' ').count();
    let s = &s[indent..];
    let run = s.iter().take_while(|&&c| c == ch).count();
    run >= n && s[run..].iter().all(|&c| c == b' ')
}

pub fn setext(s: &[u8]) -> Option<u8> {
    let ch = *s.first()?;
    let level = match ch {
        b'=' => 1,
        b'-' => 2,
        _ => return None,
    };
    let run = s.iter().take_while(|&&c| c == ch).count();
    blank(&s[run..]).then_some(level)
}

/// GitHub's alert alone on a quote's first line: 1 to 5, in [`ALERTS`]' order.
pub fn alert(s: &[u8]) -> u8 {
    let Some(rest) = s.strip_prefix(b"[!") else {
        return 0;
    };
    let kind = ALERTS.iter().position(|a| {
        rest.len() > a.len()
            && rest[..a.len()].eq_ignore_ascii_case(a.as_bytes())
            && rest[a.len()] == b']'
            && blank(&rest[a.len() + 1..])
    });
    kind.map_or(0, |k| k as u8 + 1)
}

pub const ALERTS: [&str; 5] = ["note", "tip", "important", "warning", "caution"];

/// A task's box at `p`, a blank or the line's end after it: its character, and where it ends.
pub fn task(b: &[u8], p: usize, end: usize) -> Option<(u8, usize)> {
    let s = &b[p..end];
    if s.len() < 3 || s[0] != b'[' || s[2] != b']' || !s.get(3).is_none_or(|&c| ws(c)) {
        return None;
    }
    let known = match s[1] {
        c if ws(c) => return Some((b' ', p + 3)),
        b'x' | b'X' => return Some((b'x', p + 3)),
        b'*' => !s[3..].contains(&b'*'),
        c => Task::STATUSES.contains(&char::from(c)),
    };
    // a status of Obsidian's only with text after it
    (known && s.len() > 3).then_some((s[1], p + 3))
}

/// A footnote definition's `[^label]:` at `p`: the label, and where its text starts.
pub fn footnote(b: &[u8], p: usize, end: usize) -> Option<((usize, usize), usize)> {
    if b.get(p + 1) != Some(&b'^') {
        return None;
    }
    let from = p + 2;
    let mut i = from;
    loop {
        match *b[..end].get(i)? {
            b'[' => return None,
            b']' => break,
            b'\\' if b.get(i + 1).is_some_and(u8::is_ascii_punctuation) => i += 2,
            _ => i += 1,
        }
    }
    if blank(&b[from..i]) || i - from > 999 || b.get(i + 1) != Some(&b':') {
        return None;
    }
    let mut after = i + 2;
    while after < end && ws(b[after]) {
        after += 1;
    }
    Some(((from, i), after))
}

/// A label as labels are compared: its blanks runs of one space, its case folded.
pub fn label_key(s: &str) -> String {
    let mut key = String::with_capacity(s.len());
    for word in s
        .split(|c: char| c.is_ascii_whitespace())
        .filter(|w| !w.is_empty())
    {
        if !key.is_empty() {
            key.push(' ');
        }
        key.push_str(word);
    }
    match key.bytes().any(|c| !c.is_ascii() || c.is_ascii_uppercase()) {
        true if key.is_ascii() => key.to_ascii_lowercase(),
        // Unicode's full folding, near enough: `ẞ`, `ß` and `SS` are one
        true => key.to_lowercase().to_uppercase().to_lowercase(),
        false => key,
    }
}

/// What ends an HTML block.
#[derive(Clone, Copy)]
pub enum Until {
    /// A line holding this, in any case.
    Holds(&'static str),
    Blank,
}

impl Until {
    pub fn in_line(self, s: &[u8]) -> bool {
        match self {
            Until::Holds(tag) => s
                .windows(tag.len())
                .any(|w| w.eq_ignore_ascii_case(tag.as_bytes())),
            Until::Blank => false,
        }
    }
    pub fn blank(self) -> bool {
        matches!(self, Until::Blank)
    }
}

/// The HTML block a line starting with `<` opens; one of any complete tag only where `any` is set,
/// as it can't end a paragraph.
pub fn html_block(s: &[u8], any: bool) -> Option<Until> {
    const RAW: [(&str, &str); 4] = [
        ("pre", "</pre>"),
        ("style", "</style>"),
        ("script", "</script>"),
        ("textarea", "</textarea>"),
    ];
    let t = &s[1..];
    for (tag, end) in RAW {
        if t.len() >= tag.len()
            && t[..tag.len()].eq_ignore_ascii_case(tag.as_bytes())
            && t.get(tag.len()).is_none_or(|&c| ws(c) || c == b'>')
        {
            return Some(Until::Holds(end));
        }
    }
    if t.starts_with(b"!--") {
        return Some(Until::Holds("-->"));
    }
    if t.starts_with(b"?") {
        return Some(Until::Holds("?>"));
    }
    if t.starts_with(b"![CDATA[") {
        return Some(Until::Holds("]]>"));
    }
    if t.first() == Some(&b'!') && t.get(1).is_some_and(u8::is_ascii_alphabetic) {
        return Some(Until::Holds(">"));
    }
    let name = &t[usize::from(t.first() == Some(&b'/'))..];
    let len = name
        .iter()
        .take_while(|c| c.is_ascii_alphanumeric())
        .count();
    let after = &name[len..];
    if len > 0
        && (after.first().is_none_or(|&c| ws(c) || c == b'>') || after.starts_with(b"/>"))
        && BLOCK_TAGS
            .iter()
            .any(|tag| name[..len].eq_ignore_ascii_case(tag.as_bytes()))
    {
        return Some(Until::Blank);
    }
    let alone = any
        && t.first()
            .is_some_and(|c| c.is_ascii_alphabetic() || *c == b'/')
        && matches!(tag(s), Tag::Ends(rest) if blank(rest));
    alone.then_some(Until::Blank)
}

const BLOCK_TAGS: [&str; 62] = [
    "address",
    "article",
    "aside",
    "base",
    "basefont",
    "blockquote",
    "body",
    "caption",
    "center",
    "col",
    "colgroup",
    "dd",
    "details",
    "dialog",
    "dir",
    "div",
    "dl",
    "dt",
    "fieldset",
    "figcaption",
    "figure",
    "footer",
    "form",
    "frame",
    "frameset",
    "h1",
    "h2",
    "h3",
    "h4",
    "h5",
    "h6",
    "head",
    "header",
    "hr",
    "html",
    "iframe",
    "legend",
    "li",
    "link",
    "main",
    "menu",
    "menuitem",
    "nav",
    "noframes",
    "ol",
    "optgroup",
    "option",
    "p",
    "param",
    "search",
    "section",
    "summary",
    "table",
    "tbody",
    "td",
    "tfoot",
    "th",
    "thead",
    "title",
    "tr",
    "track",
    "ul",
];

/// Text read a byte at a time: a line's, or a paragraph's with a newline between its lines.
pub trait Read: Copy {
    /// The byte it stands at, if it isn't at the text's end.
    fn byte(&self) -> Option<u8>;
    /// One byte on.
    fn step(&mut self);
}

impl Read for &[u8] {
    #[inline(always)]
    fn byte(&self) -> Option<u8> {
        self.first().copied()
    }
    #[inline(always)]
    fn step(&mut self) {
        *self = &self[1..];
    }
}

/// What comes of reading a tag.
pub enum Tag<R> {
    /// It ends before this.
    Ends(R),
    /// There is none, whatever follows the text.
    None,
    /// The text ended in it.
    Open,
}

/// An opening or closing HTML tag from its `<` on.
pub fn tag<R: Read>(mut r: R) -> Tag<R> {
    /// The byte `r` stands at, or the tag is open where the text ends.
    macro_rules! at {
        () => {
            match r.byte() {
                Some(c) => c,
                None => return Tag::Open,
            }
        };
    }
    macro_rules! blanks {
        () => {{
            let mut any = false;
            while at!().is_ascii_whitespace() || at!() == 0x0b {
                r.step();
                any = true;
            }
            any
        }};
    }
    r.step();
    let close = at!() == b'/';
    if close {
        r.step();
    }
    if !at!().is_ascii_alphabetic() {
        return Tag::None;
    }
    while at!().is_ascii_alphanumeric() || at!() == b'-' {
        r.step();
    }
    if close {
        blanks!();
        if at!() != b'>' {
            return Tag::None;
        }
        r.step();
        return Tag::Ends(r);
    }
    let mut spaced = blanks!();
    loop {
        match at!() {
            b'>' => {
                r.step();
                return Tag::Ends(r);
            }
            b'/' => {
                r.step();
                if at!() != b'>' {
                    return Tag::None;
                }
                r.step();
                return Tag::Ends(r);
            }
            c if spaced && (c.is_ascii_alphabetic() || matches!(c, b'_' | b':')) => {}
            _ => return Tag::None,
        }
        while at!().is_ascii_alphanumeric() || matches!(at!(), b'_' | b':' | b'.' | b'-') {
            r.step();
        }
        spaced = blanks!();
        if at!() != b'=' {
            continue;
        }
        r.step();
        blanks!();
        match at!() {
            quote @ (b'"' | b'\'') => {
                r.step();
                while at!() != quote {
                    r.step();
                }
                r.step();
            }
            _ => {
                let mut any = false;
                while !matches!(at!(), b'"' | b'\'' | b'=' | b'<' | b'>' | b'`' | 0..=b' ') {
                    r.step();
                    any = true;
                }
                if !any {
                    return Tag::None;
                }
            }
        }
        spaced = blanks!();
    }
}

/// What ends the inline HTML that `s`, from its `<` on, starts with if it's no tag: how many bytes open
/// it, and the bytes that close it, from there on.
pub fn markup(s: &[u8]) -> Option<(usize, Closer)> {
    match s {
        // whole comments of CommonMark's own
        [b'<', b'!', b'-', b'-', b'>', ..] => Some((5, Closer::Nothing)),
        [b'<', b'!', b'-', b'-', b'-', b'>', ..] => Some((6, Closer::Nothing)),
        [b'<', b'!', b'-', b'-', ..] => Some((4, Closer::Comment)),
        [b'<', b'?', ..] => Some((2, Closer::Instruction)),
        [b'<', b'!', c, ..] if c.is_ascii_alphabetic() => Some((2, Closer::Declaration)),
        _ => s.starts_with(b"<![CDATA[").then_some((9, Closer::Data)),
    }
}

/// What closes a piece of inline HTML that is no tag.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Closer {
    /// Nothing more: it's whole.
    Nothing,
    Comment,
    Instruction,
    Declaration,
    Data,
}

impl Closer {
    pub fn bytes(self) -> &'static [u8] {
        match self {
            Closer::Nothing => b"",
            Closer::Comment => b"-->",
            Closer::Instruction => b"?>",
            Closer::Declaration => b">",
            Closer::Data => b"]]>",
        }
    }
}

/// An autolink at the start of `s`: its length, and whether it is an email address.
pub fn autolink(s: &[u8]) -> Option<(usize, bool)> {
    let t = &s[1..];
    let end = t
        .iter()
        .position(|&c| c == b'>' || c == b'<' || c <= b' ')?;
    if t[end] != b'>' {
        return None;
    }
    let t = &t[..end];
    let scheme = t
        .iter()
        .take_while(|c| c.is_ascii_alphanumeric() || matches!(c, b'+' | b'.' | b'-'))
        .count();
    if t.first()?.is_ascii_alphabetic()
        && (2..=32).contains(&scheme)
        && t.get(scheme) == Some(&b':')
    {
        return Some((end + 2, false));
    }
    let at = t.iter().position(|&c| c == b'@')?;
    let user = |c: &u8| c.is_ascii_alphanumeric() || b".!#$%&'*+/=?^_`{|}~-".contains(c);
    let host = t[at + 1..].split(|&c| c == b'.').all(|l| {
        !l.is_empty()
            && l.len() <= 63
            && l.iter().all(|c| c.is_ascii_alphanumeric() || *c == b'-')
            && l[0] != b'-'
            && l[l.len() - 1] != b'-'
    });
    (at > 0 && t[..at].iter().all(user) && host).then_some((end + 2, true))
}

/// `s` with its backslash escapes and entities read.
pub fn unescape(s: &str) -> Cow<'_, str> {
    let b = s.as_bytes();
    if memchr::memchr2(b'\\', b'&', b).is_none() {
        return Cow::Borrowed(s);
    }
    let mut out = String::with_capacity(s.len());
    let (mut from, mut i) = (0, 0);
    while let Some(n) = memchr::memchr2(b'\\', b'&', &b[i..]) {
        i += n;
        if b[i] == b'\\' {
            if b.get(i + 1).is_some_and(u8::is_ascii_punctuation) {
                out.push_str(&s[from..i]);
                from = i + 1;
                i += 1;
            }
            i += 1;
        } else {
            let mut made = String::new();
            match entities::read(&b[i..], &mut made) {
                Some(n) => {
                    out.push_str(&s[from..i]);
                    out.push_str(&made);
                    i += n;
                    from = i;
                }
                None => i += 1,
            }
        }
    }
    out.push_str(&s[from..]);
    Cow::Owned(out)
}

/// A link's destination at `p`, not past `end`: the text (in `<>` or not), and where it ends.
pub fn destination(b: &[u8], p: usize, end: usize) -> Option<((usize, usize), usize)> {
    let mut i = p;
    if b[..end].get(p) == Some(&b'<') {
        i += 1;
        while i < end {
            match b[i] {
                b'<' | b'\n' => return None,
                b'>' => return Some(((p + 1, i), i + 1)),
                b'\\' if i + 1 < end && b[i + 1].is_ascii_punctuation() => i += 2,
                _ => i += 1,
            }
        }
        return None;
    }
    let mut depth = 0;
    while i < end {
        match b[i] {
            0..=b' ' => break,
            b'(' => {
                depth += 1;
                if depth > 32 {
                    return None;
                }
            }
            b')' if depth == 0 => break,
            b')' => depth -= 1,
            b'\\' if i + 1 < end && b[i + 1].is_ascii_punctuation() => i += 1,
            _ => {}
        }
        i += 1;
    }
    (depth == 0).then_some(((p, i), i))
}

/// The link definition at `at` of `s`, a paragraph's lines each ending in a newline: its key, what
/// it defines, and where the line after it starts.
pub fn definition(s: &str, at: usize) -> Option<(String, Def, usize)> {
    let b = s.as_bytes();
    // `[^x]:` is a footnote; `[^]:` names none, so it's a label like any other
    let footnote = b.get(at + 1) == Some(&b'^') && b.get(at + 2) != Some(&b']');
    if b.get(at) != Some(&b'[') || footnote {
        return None;
    }
    let mut i = at + 1;
    loop {
        match *b.get(i)? {
            b'[' => return None,
            b']' => break,
            b'\\' if b.get(i + 1).is_some_and(u8::is_ascii_punctuation) => i += 2,
            _ => i += 1,
        }
    }
    let label = &s[at + 1..i];
    if label.trim().is_empty() || label.len() > 999 || b.get(i + 1) != Some(&b':') {
        return None;
    }
    // blanks with at most one line end: where they end, and whether they had one
    let space = |mut i: usize| {
        let mut lines = 0;
        while let Some(&c) = b.get(i) {
            match c {
                b'\n' if lines == 1 => break,
                b'\n' => lines += 1,
                c if ws(c) => {}
                _ => break,
            }
            i += 1;
        }
        (i, lines)
    };
    let (i, _) = space(i + 2);
    let ((from, to), end) = destination(b, i, b.len())?;
    if end == i {
        return None;
    }
    let mut def = Def {
        dest: unescape(&s[from..to]).into(),
        title: "".into(),
    };
    let line_end = |i: usize| {
        let e = i + memchr::memchr(b'\n', &b[i..])?;
        blank(&b[i..e]).then_some(e + 1)
    };
    let bare = line_end(end);
    let (t, _) = space(end);
    if t > end
        && let Some(((from, to), close)) = title(b, t)
        && let Some(after) = line_end(close)
    {
        def.title = unescape(&s[from..to]).into();
        return Some((label_key(label), def, after));
    }
    Some((label_key(label), def, bare?))
}

/// A link's title at `p`, quotes and all: the text in them, and where it ends.
pub fn title(b: &[u8], p: usize) -> Option<((usize, usize), usize)> {
    let close = match b.get(p)? {
        b'"' => b'"',
        b'\'' => b'\'',
        b'(' => b')',
        _ => return None,
    };
    let mut i = p + 1;
    loop {
        match *b.get(i)? {
            c if c == close => return Some(((p + 1, i), i + 1)),
            b'(' if close == b')' => return None,
            b'\\' => i += 2,
            _ => i += 1,
        }
    }
}

/// How many columns a table's delimiter row has: each hyphens with a colon before, after or neither, blanks
/// around them, and a pipe between, or after the only one.
pub fn delimiters(s: &[u8]) -> Option<usize> {
    let skip = |i: &mut usize, of: fn(u8) -> bool| {
        let from = *i;
        while s.get(*i).is_some_and(|&c| of(c)) {
            *i += 1;
        }
        *i - from
    };
    let mut i = 0;
    if skip(&mut i, ws) > 3 {
        return None;
    }
    let mut pipe = s.get(i) == Some(&b'|');
    i += usize::from(pipe);
    let mut cols = 0;
    loop {
        skip(&mut i, ws);
        if i == s.len() {
            return (pipe && cols > 0).then_some(cols);
        }
        i += usize::from(s[i] == b':');
        if skip(&mut i, |c| c == b'-') == 0 {
            return None;
        }
        i += usize::from(s.get(i) == Some(&b':'));
        skip(&mut i, ws);
        cols += 1;
        match s.get(i) {
            None => {}
            Some(b'|') => (pipe, i) = (true, i + 1),
            _ => return None,
        }
    }
}

pub fn aligns(s: &[u8], out: &mut Vec<Align>) {
    let s = s.trim_ascii();
    let s = s.strip_prefix(b"|").unwrap_or(s);
    let s = s.strip_suffix(b"|").unwrap_or(s);
    out.extend(s.split(|&c| c == b'|').map(|col| {
        let col = col.trim_ascii();
        match (col.first() == Some(&b':'), col.last() == Some(&b':')) {
            (true, true) => Align::Center,
            (true, false) => Align::Left,
            (false, true) => Align::Right,
            (false, false) => Align::None,
        }
    }));
}

/// How many columns the header row `s` has, if it has a pipe.
pub fn header_cols(s: &[u8]) -> Option<usize> {
    let s = s.trim_ascii();
    let mut n = 0;
    let mut last = 0;
    for i in memchr::memchr_iter(b'|', s) {
        if i == 0 || s[i - 1] != b'\\' {
            n += 1;
            last = i;
        }
    }
    (n > 0).then(|| n + 1 - usize::from(s[0] == b'|') - usize::from(last + 1 == s.len()))
}
