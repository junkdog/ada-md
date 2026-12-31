//! XML found in text and written out (ACT-037): SOAP and SAML in a log's line, an SVG, HTML whose tags all close,
//! and those a string holds escaped (`"<a b=\"1\">…"`), as JSON logs have them.
//!
//! What proves it is that its tags nest and close (`Scan`): one pass with the tags that are open on a stack. A close
//! tag that isn't the last open one's, or a `<` that starts no tag, drops all that is open, and what had closed
//! whole by then stays: after a log's `List<String>` an envelope is found, and in one cut short its whole parts are.
//!
//! Written out, only an element that holds nothing but elements has them on lines of their own, as blanks beside
//! text are a part of it. Only blanks change, those inside a tag among them.
//!
//! A file or a fence of XML on a few long lines ([`dense`]) is one value, as minified code is.

use std::ops::Range;

use memchr::{memchr, memchr_iter, memchr2, memchr3, memmem};

use crate::code;
use crate::json::{self, Error, MAX_PRETTY};

/// Elements inside one another past this many aren't read, as JSON's objects.
const MAX_DEPTH: usize = 128;

/// The fewest elements that are offered: written out, fewer change little.
const MIN_ELEMENTS: usize = 3;

/// The fewest bytes that are.
const MIN_LEN: usize = 80;

/// The longest tag that has its attributes on its line, in bytes without its longest value: that of a `d="…"` is
/// long wherever it is.
const MAX_TAG: usize = 80;

const BLANKS: [char; 4] = [' ', '\t', '\n', '\r'];

/// XML found in a text.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Found {
    /// Its bytes of the text, an escaped one's with the quotes of the string holding it.
    pub range: Range<usize>,
    /// Whether it is escaped, inside a string.
    pub escaped: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    Open,
    /// `<a/>`.
    Empty,
    Close,
    /// What may be right before an element and goes with it: `<?xml …?>`, a doctype, a comment.
    Prolog,
    /// Any other instruction, `<?php …?>`.
    Instruction,
    Cdata,
}

/// What a `<` starts.
struct Tag {
    kind: Kind,
    /// An element's.
    name: Range<usize>,
    end: usize,
    /// Whether it says that the blanks in it are a part of it: `xml:space="preserve"`.
    preserves: bool,
}

struct Attribute {
    name: Range<usize>,
    /// With its quotes.
    value: Range<usize>,
}

fn is_blank(c: u8) -> bool {
    matches!(c, b' ' | b'\t' | b'\n' | b'\r')
}

/// Where the blanks at `b[at]` end.
fn after_blanks(b: &[u8], at: usize) -> usize {
    at + b[at..].iter().take_while(|&&c| is_blank(c)).count()
}

/// Where the name at `b[at]` ends, if one starts there.
fn name(b: &[u8], at: usize) -> Option<usize> {
    let starts = |c: u8| c.is_ascii_alphabetic() || matches!(c, b'_' | b':') || !c.is_ascii();
    let goes_on = |&&c: &&u8| starts(c) || c.is_ascii_digit() || matches!(c, b'-' | b'.');
    let name = b
        .get(at..)
        .filter(|b| b.first().is_some_and(|&c| starts(c)))?;
    Some(at + name.iter().take_while(goes_on).count())
}

/// The attribute at `b[at]`. Its value has no `<`, as XML has it: so no tag is read past the next one's start.
fn attribute(b: &[u8], at: usize) -> Option<Attribute> {
    let end = name(b, at)?;
    let equals = after_blanks(b, end);
    if b.get(equals) != Some(&b'=') {
        return None;
    }
    let from = after_blanks(b, equals + 1);
    let quote = *b.get(from).filter(|c| matches!(c, b'"' | b'\''))?;
    let to = from + 1 + memchr2(quote, b'<', &b[from + 1..])?;
    (b[to] == quote).then_some(Attribute {
        name: at..end,
        value: from..to + 1,
    })
}

struct Reader<'a> {
    b: &'a [u8],
    /// The ends that were looked for and aren't in the rest of the text: of a comment, CDATA, an instruction and a
    /// doctype's own declarations. Looked for from each start they would be read to the text's end each time.
    lacks: [bool; 4],
}

impl Reader<'_> {
    fn new(text: &str) -> Reader<'_> {
        Reader {
            b: text.as_bytes(),
            lacks: [false; 4],
        }
    }

    /// Where the first of end `which` after `from` ends.
    fn past(&mut self, which: usize, from: usize) -> Option<usize> {
        const ENDS: [&[u8]; 4] = [b"-->", b"]]>", b"?>", b"]>"];
        if self.lacks[which] {
            return None;
        }
        let end = memmem::find(self.b.get(from..)?, ENDS[which]);
        self.lacks[which] = end.is_none();
        Some(from + end? + ENDS[which].len())
    }

    /// What the `<` at `at` starts, if it is a tag or the like.
    fn tag(&mut self, at: usize) -> Option<Tag> {
        let b = self.b;
        let rest = &b[at + 1..];
        let other = |kind, end| Tag {
            kind,
            name: at..at,
            end,
            preserves: false,
        };
        match rest {
            [b'/', ..] => {
                let end = name(b, at + 2)?;
                let close = after_blanks(b, end);
                (b.get(close) == Some(&b'>')).then_some(Tag {
                    name: at + 2..end,
                    ..other(Kind::Close, close + 1)
                })
            }
            [b'!', b'-', b'-', ..] => Some(other(Kind::Prolog, self.past(0, at + 4)?)),
            [b'!', ..] if rest.starts_with(b"![CDATA[") => {
                Some(other(Kind::Cdata, self.past(1, at + 9)?))
            }
            [b'!', ..] => {
                // HTML's may be in lower case
                let (word, rest) = rest[1..].split_at_checked(7)?;
                if !word.eq_ignore_ascii_case(b"DOCTYPE") {
                    return None;
                }
                let i = b.len() - rest.len() + memchr3(b'>', b'[', b'<', rest)?;
                let end = match b[i] {
                    b'>' => i + 1,
                    b'[' => self.past(3, i + 1)?,
                    _ => return None,
                };
                Some(other(Kind::Prolog, end))
            }
            [b'?', ..] => {
                let named = &b[at + 2..name(b, at + 2)?];
                let kind = match named.starts_with(b"xml") {
                    true => Kind::Prolog,
                    false => Kind::Instruction,
                };
                Some(other(kind, self.past(2, at + 2)?))
            }
            _ => self.element(at),
        }
    }

    /// The tag at `at` that opens an element.
    fn element(&self, at: usize) -> Option<Tag> {
        let b = self.b;
        let named = at + 1..name(b, at + 1)?;
        let (mut i, mut preserves) = (named.end, false);
        let (kind, end) = loop {
            let next = after_blanks(b, i);
            match b.get(next..)? {
                [b'>', ..] => break (Kind::Open, next + 1),
                [b'/', b'>', ..] => break (Kind::Empty, next + 2),
                // a blank before each
                _ if next == i => return None,
                _ => {}
            }
            let Attribute { name, value } = attribute(b, next)?;
            i = value.end;
            preserves |= &b[name] == b"xml:space" && &b[value.start + 1..i - 1] == b"preserve";
        };
        Some(Tag {
            kind,
            name: named,
            end,
            preserves,
        })
    }
}

/// An element whose close tag hasn't come.
struct Open {
    name: Range<usize>,
    /// Where it starts, with what goes with it.
    start: usize,
    /// How many elements it is with those in it so far.
    elements: usize,
    /// Whether it has text of its own that isn't all blanks.
    has_text: bool,
    preserves: bool,
    /// How many were done before it, and which one of `splits` is its.
    done: usize,
    nth: usize,
}

/// An element read whole.
struct Element {
    /// With what goes with it.
    range: Range<usize>,
    /// Where its own tag starts.
    tag: usize,
    elements: usize,
    /// Whether what is in it goes on lines of its own.
    splits: bool,
    escaped: bool,
}

impl Element {
    fn is_offered(&self) -> bool {
        self.splits && self.elements >= MIN_ELEMENTS && self.range.len() >= MIN_LEN
    }
}

/// One pass over a text's tags.
struct Scan<'a> {
    reader: Reader<'a>,
    open: Vec<Open>,
    /// Those that are in no other, in order.
    done: Vec<Element>,
    /// Whether what is in each goes on lines of its own, by the order they open in.
    splits: Vec<bool>,
    /// Where what goes with the next element starts, if it is right before it.
    prolog: Option<usize>,
    /// Whether there is text around the elements.
    has_text: bool,
}

impl<'a> Scan<'a> {
    fn new(text: &'a str) -> Self {
        Scan {
            reader: Reader::new(text),
            open: Vec::new(),
            done: Vec::new(),
            splits: Vec::new(),
            prolog: None,
            has_text: false,
        }
    }

    /// `range` has no tag in it.
    fn text(&mut self, range: Range<usize>) {
        if self.reader.b[range].iter().all(|&c| is_blank(c)) {
            return;
        }
        self.prolog = None;
        match self.open.last_mut() {
            Some(open) => open.has_text = true,
            None => self.has_text = true,
        }
    }

    /// Read what the `<` at `at` starts: where it ends. None where no element that is open goes on.
    fn tag(&mut self, at: usize) -> Option<usize> {
        let tag = self.reader.tag(at)?;
        let end = tag.end;
        match tag.kind {
            Kind::Open | Kind::Empty => {
                // too deep: the outermost is none, and its close tag will be no one's
                if self.open.len() == MAX_DEPTH {
                    self.open.remove(0);
                }
                self.open.push(Open {
                    name: tag.name,
                    start: self.prolog.take().unwrap_or(at),
                    elements: 1,
                    has_text: false,
                    preserves: tag.preserves,
                    done: self.done.len(),
                    nth: self.splits.len(),
                });
                self.splits.push(false);
                if tag.kind == Kind::Empty {
                    self.close(end);
                }
            }
            Kind::Close => {
                let b = self.reader.b;
                self.open
                    .last()
                    .filter(|open| b[open.name.clone()] == b[tag.name])?;
                self.close(end);
            }
            Kind::Prolog => {
                self.prolog.get_or_insert(at);
            }
            Kind::Instruction => self.prolog = None,
            Kind::Cdata => self.text(at..end),
        }
        Some(end)
    }

    /// The last that is open ends at `end`.
    fn close(&mut self, end: usize) {
        self.prolog = None;
        let Some(open) = self.open.pop() else {
            return;
        };
        let splits = open.elements > 1 && !open.has_text && !open.preserves;
        self.splits[open.nth] = splits;
        if let Some(around) = self.open.last_mut() {
            around.elements += open.elements;
        }
        self.done.truncate(open.done);
        self.done.push(Element {
            range: open.start..end,
            tag: open.name.start - 1,
            elements: open.elements,
            splits,
            escaped: false,
        });
    }

    /// None that is open closes.
    fn drop_open(&mut self) {
        self.open.clear();
        self.prolog = None;
    }
}

/// The one element that `text`, without blanks around it, is, comments and the like beside it, and whether what is
/// in each of its elements goes on lines of its own.
fn whole(text: &str) -> Option<(Element, Vec<bool>)> {
    if !text.starts_with('<') {
        return None;
    }
    let mut scan = Scan::new(text);
    let mut from = 0;
    while let Some(at) = memchr(b'<', &text.as_bytes()[from..]).map(|i| from + i) {
        scan.text(from..at);
        if scan.has_text {
            return None;
        }
        from = scan.tag(at)?;
    }
    scan.text(from..text.len());
    if scan.has_text || !scan.open.is_empty() || scan.done.len() != 1 {
        return None;
    }
    Some((scan.done.pop()?, scan.splits))
}

/// Whether `text`, all of it but the blanks around it, is one element.
pub fn is_value(text: &str) -> bool {
    whole(text.trim_matches(BLANKS)).is_some()
}

/// Whether `text`, all of it, is XML that [`find`] finds in a string.
pub(crate) fn is_offered(text: &str) -> bool {
    whole(text.trim_matches(BLANKS)).is_some_and(|(element, _)| element.is_offered())
}

/// The root of `text`, a file or a fence of XML, without what goes with it, if the text is dense: one element over
/// several lines, long ones holding half of it, that takes twice as many written out. One on a line is found as in
/// any other.
pub fn dense(text: &str) -> Option<Range<usize>> {
    let ends = |text: &str| memchr_iter(b'\n', text.as_bytes()).count();
    let body = text.trim_matches(BLANKS);
    let lines = ends(body) + 1;
    if lines == 1 || !code::has_long_lines(text) {
        return None;
    }
    let (element, splits) = whole(body)?;
    let written = write_read(body, splits, MAX_PRETTY).ok()?;
    let start = text.len() - text.trim_start_matches(BLANKS).len();
    (ends(&written) >= 2 * lines).then(|| start + element.tag..start + element.range.end)
}

/// Whether `b`, what a string has after its first quote, starts as XML does, a `<` written `\u003c` too, as Go
/// writes it.
fn begins(mut b: &[u8]) -> bool {
    while let [b' ', rest @ ..] | [b'\\', b'n' | b'r' | b't', rest @ ..] = b {
        b = rest;
    }
    let escape = b.get(..6);
    b.starts_with(b"<") || escape.is_some_and(|e| e.eq_ignore_ascii_case(b"\\u003c"))
}

/// Where the string starting at `text[at]` ends, if it holds XML escaped, and nothing else.
fn escaped(text: &str, at: usize) -> Option<usize> {
    let b = text.as_bytes();
    // a quote in a string starts none
    if b[..at].ends_with(b"\\") || !begins(&b[at + 1..]) {
        return None;
    }
    let end = json::string_end(text, at)?;
    let span = &text[at..end];
    // one without an escape is found as it is
    memchr(b'\\', span.as_bytes())?;
    is_offered(&json::unescape(span)?).then_some(end)
}

/// The XML in `text`, in order and none inside another: elements that hold elements alone, three with those in them
/// and 80 bytes or more, and strings that hold one of those escaped.
pub fn find(text: &str) -> Vec<Found> {
    let b = text.as_bytes();
    let mut scan = Scan::new(text);
    // where what was read last ends, and where to look on
    let (mut from, mut at) = (0, 0);
    while let Some(i) = memchr2(b'<', b'"', &b[at..]).map(|i| at + i) {
        at = i + 1;
        if b[i] == b'"' {
            if let Some(end) = escaped(text, i) {
                scan.text(from..end);
                scan.done.push(Element {
                    range: i..end,
                    tag: i,
                    elements: MIN_ELEMENTS,
                    splits: true,
                    escaped: true,
                });
                (from, at) = (end, end);
            }
            continue;
        }
        scan.text(from..i);
        match scan.tag(i) {
            Some(end) => at = end,
            None => scan.drop_open(),
        }
        from = at;
    }
    let found = scan
        .done
        .into_iter()
        .filter(|e| e.escaped || e.is_offered());
    found
        .map(|e| Found {
            range: e.range,
            escaped: e.escaped,
        })
        .collect()
}

/// `span`, XML [found](find) in a text, an element a line, two columns a level, with a newline at its end; what a
/// string says, when it is one. An element that has text in it stays as it is, and a long tag has an attribute a line.
pub fn pretty(span: &str) -> Result<String, Error> {
    pretty_to(span, MAX_PRETTY)
}

/// [`pretty`], of `max` bytes at most but for the newline.
pub(crate) fn pretty_to(span: &str, max: usize) -> Result<String, Error> {
    let span = span.trim_matches(BLANKS);
    if json::string_end(span, 0) == Some(span.len()) {
        let held = json::unescape(span).ok_or(Error::NotJson)?;
        return write(held.trim_matches(BLANKS), max);
    }
    write(span, max)
}

fn write(text: &str, max: usize) -> Result<String, Error> {
    let (_, splits) = whole(text).ok_or(Error::NotJson)?;
    write_read(text, splits, max)
}

/// [`write`], of a text that was read: `splits` is [`whole`]'s.
fn write_read(text: &str, splits: Vec<bool>, max: usize) -> Result<String, Error> {
    let mut splits = splits.into_iter();
    let mut reader = Reader::new(text);
    let mut out = String::with_capacity(text.len().min(max));
    let (mut depth, mut at) = (0, 0);
    // in an element that stays as it is: where that starts after its tag, and how many are open there
    let mut kept: Option<(usize, usize)> = None;
    while let Some(i) = memchr(b'<', &text.as_bytes()[at..]).map(|i| at + i) {
        let tag = reader.tag(i).ok_or(Error::NotJson)?;
        at = tag.end;
        let splits = match tag.kind {
            Kind::Open | Kind::Empty => splits.next() == Some(true),
            _ => false,
        };
        if let Some((from, open)) = &mut kept {
            match tag.kind {
                Kind::Open => *open += 1,
                Kind::Close => *open -= 1,
                _ => {}
            }
            if *open == 0 {
                out.push_str(&text[*from..at]);
                kept = None;
            }
        } else {
            depth -= usize::from(tag.kind == Kind::Close);
            if !out.is_empty() {
                line(&mut out, depth);
            }
            match tag.kind {
                Kind::Open | Kind::Empty => write_tag(&mut out, text, &tag, depth),
                Kind::Close => {
                    out.push_str("</");
                    out.push_str(&text[tag.name]);
                    out.push('>');
                }
                _ => out.push_str(&text[i..at]),
            }
            match tag.kind {
                Kind::Open if splits => depth += 1,
                Kind::Open => kept = Some((at, 1)),
                _ => {}
            }
        }
        if out.len() > max {
            return Err(Error::TooLong);
        }
    }
    out.push('\n');
    Ok(out)
}

fn line(out: &mut String, depth: usize) {
    out.push('\n');
    out.extend(std::iter::repeat_n("  ", depth));
}

/// `tag`, one of `text` that opens an element at `depth`: on its line, or when it is long an attribute a line, two
/// levels in, as what is in the element is one.
fn write_tag(out: &mut String, text: &str, tag: &Tag, depth: usize) {
    let b = text.as_bytes();
    let next = |at: usize| attribute(b, after_blanks(b, at));
    let attributes = || std::iter::successors(next(tag.name.end), |a| next(a.value.end));
    let end = match tag.kind {
        Kind::Empty => "/>",
        _ => ">",
    };
    // as it is on one line, its blanks one each
    let (mut len, mut longest, mut count) = (1 + tag.name.len() + end.len(), 0, 0);
    for Attribute { name, value } in attributes() {
        len += name.len() + value.len() + 2;
        longest = longest.max(value.len() - 2);
        count += 1;
    }
    let on_lines = count > 1 && len - longest > MAX_TAG;
    out.push('<');
    out.push_str(&text[tag.name.clone()]);
    for Attribute { name, value } in attributes() {
        match on_lines {
            true => line(out, depth + 2),
            false => out.push(' '),
        }
        out.push_str(&text[name]);
        out.push('=');
        out.push_str(&text[value]);
    }
    // `<br />`
    if !on_lines && tag.kind == Kind::Empty && is_blank(b[tag.end - 3]) {
        out.push(' ');
    }
    out.push_str(end);
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What is found in `text`, an escaped one marked with a `~`.
    fn found(text: &str) -> Vec<String> {
        (find(text).into_iter())
            .map(|f| format!("{}{}", if f.escaped { "~" } else { "" }, &text[f.range]))
            .collect()
    }

    const SOAP: &str = "<s:Envelope xmlns:s=\"http://x.y/soap\"><s:Header/><s:Body><fed at='7'>40 g</fed></s:Body></s:Envelope>";

    #[test]
    fn xml_in_a_log_line() {
        for line in [
            format!("12:00 INFO [main] sent {SOAP} in 3 ms"),
            // what opens and never closes doesn't hide it, nor what is no tag
            format!("List<String> of a < b && c > d: {SOAP}, Map<K, V>"),
            format!("x=\"{SOAP}\" </b> <a><br></a>"),
            format!("<p>one<br>{SOAP}</p>"),
        ] {
            assert_eq!(found(&line), [SOAP], "{line}");
        }
        assert_eq!(found(&format!("{SOAP}{SOAP} and {SOAP}")), [SOAP; 3]);
        // cut short, its whole parts are found
        let line = format!("<log><a>1</a>{SOAP}<b>");
        assert_eq!(found(&line), [SOAP]);
    }

    /// What is right before the root goes with it.
    #[test]
    fn a_prolog_and_its_root() {
        for prolog in [
            "<?xml version=\"1.0\"?>",
            "<?xml version='1.0'?> <!-- <b> --><!DOCTYPE s:Envelope SYSTEM \"a.dtd\"> ",
            "<!DOCTYPE a [<!ENTITY b \"c\"> <!ELEMENT a (#PCDATA)>]>\n",
            "<!doctype html>",
        ] {
            let xml = format!("{prolog}{SOAP}");
            assert_eq!(found(&format!("got {xml}.")), [&*xml]);
            assert!(is_value(&xml));
        }
        // but not what is apart, or something else
        assert_eq!(found(&format!("<?xml version='1.0'?> is {SOAP}")), [SOAP]);
        assert_eq!(found(&format!("<?php f() ?>{SOAP}")), [SOAP]);
        assert!(is_value(&format!(" {SOAP}\n<!-- end -->\n")));
    }

    #[test]
    fn what_is_none() {
        let long = "x".repeat(MIN_LEN);
        for none in [
            "",
            "<",
            "<a",
            "</a>",
            "a < b > c",
            // short, or few
            "<a><b/><c/></a>",
            &format!("<a><b c=\"{long}\"/></a>"),
            // text beside its elements, CDATA too, or blanks it says are text
            &format!("<p>{long} <b>and</b> <i>more</i></p>"),
            &format!("<p><b/><i/><![CDATA[{long}]]></p>"),
            &format!("<a xml:space=\"preserve\"><b/><c d='{long}'/></a>"),
            // it isn't closed, or another is
            &format!("<a><b/><c d='{long}'/>"),
            &format!("<a><b/><c d='{long}'></a></c>"),
            &format!("<a><b/><c d='{long}'/></A>"),
            // no tags of XML's
            &format!("<a><b/><c d={long} /></a>"),
            &format!("<a><b/><input disabled value='{long}'/></a>"),
            &format!("<a><b/><c d='{long}'e='f'/></a>"),
            &format!("<a><b/><c d='<{long}'/></a>"),
            &format!("<a><b/><!-- {long} </a>"),
            &format!("<a><b/><1c d='{long}'/></a>"),
        ] {
            assert_eq!(found(none), Vec::<String>::new(), "{none}");
        }
    }

    #[test]
    fn xml_escaped_in_a_string() {
        let json = |xml: &str| format!("\"{}\"", xml.replace('"', "\\\"").replace('\n', "\\n"));
        let pretty_soap = pretty(SOAP).unwrap();
        for held in [
            SOAP.to_owned(),
            pretty_soap.clone(),
            format!("\n  <?xml version=\"1.0\"?>\n{SOAP}\n"),
        ] {
            let string = json(&held);
            let line = format!("{{\"n\":1,\"body\":{string},\"x\":\"<a>\"}}");
            assert_eq!(found(&line), [format!("~{string}")]);
            assert_eq!(pretty(&string), pretty(&held));
        }
        // as Go writes it
        let string = json(SOAP).replace('<', "\\u003c").replace('>', "\\u003E");
        assert_eq!(found(&format!("body={string}")), [format!("~{string}")]);
        assert_eq!(pretty(&string).unwrap(), pretty_soap);
        // without an escape it is found as it is
        let plain = SOAP.replace('"', "'");
        assert_eq!(found(&format!("{{\"body\":\"{plain}\"}}")), [plain]);
        // a string that says something else too
        assert_eq!(found(&json(&format!("{SOAP} ok"))), Vec::<String>::new());
    }

    #[test]
    fn written_out() {
        assert_eq!(
            pretty(SOAP).unwrap(),
            "<s:Envelope xmlns:s=\"http://x.y/soap\">\n  <s:Header/>\n  <s:Body>\n    <fed at='7'>40 g</fed>\n  \
             </s:Body>\n</s:Envelope>\n"
        );
        for (xml, shows) in [
            // text, CDATA and the elements beside them stay as they are
            (
                "<a><p>one <b><i/><i/></b>\n two</p><c><![CDATA[<x>]]> </c><d> </d><e></e></a>",
                "<a>\n  <p>one <b><i/><i/></b>\n two</p>\n  <c><![CDATA[<x>]]> </c>\n  <d> </d>\n  <e></e>\n</a>\n",
            ),
            (
                "<a><b xml:space='preserve'><c/> <d/></b><e><f/></e></a>",
                "<a>\n  <b xml:space='preserve'><c/> <d/></b>\n  <e>\n    <f/>\n  </e>\n</a>\n",
            ),
            // the like of comments is a line of its own, but where no element is
            (
                "<?xml version='1.0'?><!DOCTYPE a><a><!-- <b> --><b/><?php c ?><d><!-- e --></d></a><!-- f -->",
                "<?xml version='1.0'?>\n<!DOCTYPE a>\n<a>\n  <!-- <b> -->\n  <b/>\n  <?php c ?>\n  <d><!-- e --></d>\n</a>\n<!-- f -->\n",
            ),
            // the blanks in a tag
            (
                "<a\n  b = '1'\tc=\"2\n3\" ><d /><e  f='>'  /></a >",
                "<a b='1' c=\"2\n3\">\n  <d />\n  <e f='>' />\n</a>\n",
            ),
        ] {
            assert_eq!(pretty(xml).unwrap(), shows, "{xml}");
        }
        for none in [
            "",
            "x",
            "<a>",
            "<a/><b/>",
            "<a/> x",
            "x <a/>",
            "\"<a>\"",
            "<!-- a -->",
        ] {
            assert_eq!(pretty(none), Err(Error::NotJson), "{none}");
        }
    }

    /// A tag that is long without its longest value has an attribute a line.
    #[test]
    fn long_tags() {
        let path = format!("<path fill=\"none\" d=\"M{}z\"/>", " 1 1".repeat(40));
        let xml = format!(
            "<svg xmlns=\"http://www.w3.org/2000/svg\" xmlns:xlink=\"http://www.w3.org/1999/xlink\" width=\"8\" viewBox=\"0 0 8 8\"><g>{path}</g></svg>"
        );
        assert_eq!(
            pretty(&xml).unwrap(),
            format!(
                "<svg\n    xmlns=\"http://www.w3.org/2000/svg\"\n    xmlns:xlink=\"http://www.w3.org/1999/xlink\"\n    \
                 width=\"8\"\n    viewBox=\"0 0 8 8\">\n  <g>\n    {path}\n  </g>\n</svg>\n"
            )
        );
        // one attribute has nowhere to go
        let one = format!("<a {}='1'/>", "b".repeat(100));
        assert_eq!(pretty(&one).unwrap(), format!("{one}\n"));
    }

    /// Dense is what is one element, over several lines, long ones mostly, and takes twice the lines written out.
    #[test]
    fn a_dense_text() {
        let row = format!("<g>{}</g>", "<path d='M0 0h8'/>".repeat(12));
        let svg = format!("<svg>\n{row}\n{row}</svg>");
        for (before, after) in [
            ("", ""),
            ("<?xml version='1.0'?>\r\n<!-- a -->", "\n<!-- b -->\n"),
            ("\n  ", "\n\n"),
        ] {
            let text = format!("{before}{svg}{after}");
            assert_eq!(dense(&text).map(|root| &text[root]), Some(&*svg), "{text}");
            // written out it isn't
            assert_eq!(dense(&pretty(&text).unwrap()), None);
        }
        // a prolog's line makes it two
        let line = format!("<svg>{row}</svg>\n");
        assert_eq!(dense(&line), None);
        assert!(dense(&format!("<?xml version='1.0'?>\n{line}")).is_some());
        let long = "x".repeat(250);
        for none in [
            "",
            "\n",
            // short lines, but for less than half of it
            &format!("<svg>\n{row}\n{}</svg>", "<path d='M0 0h8'/>\n".repeat(20)),
            // nothing to break, or little
            &format!("<svg>\n<path d='{long}'/>\n<path d='{long}'/>\n</svg>"),
            &format!("<p>\n{long} <b>a</b> <i>b</i>\n{long}</p>"),
            // two, or none
            &format!("{svg}\n{svg}"),
            &format!("{svg}\n</svg>"),
            &format!("{svg}\ntext"),
        ] {
            assert_eq!(dense(none), None, "{none}");
        }
    }

    /// Only blanks change, and what is written out is written the same again.
    #[test]
    fn written_again() {
        let letters = |text: &str| text.split_ascii_whitespace().collect::<String>();
        let long = format!(
            "<a b='1'   c='{}' d='{}' />",
            "x".repeat(60),
            "y".repeat(50)
        );
        for xml in [
            SOAP,
            &format!("<!-- a\n   b -->\n<r><c >{long} t</c >{long}<d>{long}</d></r>"),
            "<a> <b>\n<c/>\n\n<d>e\n f</d> </b><!-- g\n h --></a>",
        ] {
            let once = pretty(xml).unwrap();
            assert_eq!(pretty(&once).as_ref(), Ok(&once), "{xml}");
            assert_eq!(letters(&once), letters(xml));
        }
    }

    #[test]
    fn hostile_text_is_bounded() {
        let deep = |n: usize| {
            let long = "x".repeat(MIN_LEN);
            format!("{}<b/><c d='{long}'/>{}", "<a>".repeat(n), "</a>".repeat(n))
        };
        assert_eq!(find(&deep(MAX_DEPTH - 1))[0].range.start, 0);
        // too deep: what is found is the part that isn't
        assert_eq!(find(&deep(MAX_DEPTH))[0].range.start, 3);
        assert!(!is_value(&deep(MAX_DEPTH)));
        assert_eq!(pretty_to(&deep(100), 1000), Err(Error::TooLong));
        let start = std::time::Instant::now();
        for part in [
            "<",
            "<a",
            "<a ",
            "<a>",
            "<a/>",
            "</a>",
            "<a b='",
            "<a b=\"' ",
            "<!--",
            "<![CDATA[",
            "<?a",
            "<!DOCTYPE a",
            "<!DOCTYPE a[",
            "<!DOCTYPE a[]",
            "\"<",
            "\"\\n",
            "\"<a>\\\"",
            "\"\\u003c",
            "<a>\"<b/>\\n\"",
            "<!---->",
        ] {
            let text = part.repeat((1 << 20) / part.len());
            find(&text);
            let _ = pretty(&text);
        }
        assert!(start.elapsed().as_secs() < 20, "{:?}", start.elapsed());
    }
}
