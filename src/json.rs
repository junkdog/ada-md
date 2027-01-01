//! JSON found in text (ACT-002) and written out again (ACT-003): the values in a log's line or a
//! note's paragraph, and those escaped inside a string (`"{\"a\":1}"`), as logs often hold.
//!
//! One strict walk over a value's tokens (`walk`) tells where it ends and writes it pretty or
//! minified. Strings and numbers stay as they are written, keys in their order and duplicates kept: a
//! view of what the text says, not of what a parser makes of it. The sniffers have a laxer reader of
//! their own (`sniff`), which takes a text cut anywhere.

use std::borrow::Cow;
use std::ops::Range;

/// Objects and arrays inside one another past this many aren't read, as serde_json has it: written
/// pretty, each level indents every line in it.
const MAX_DEPTH: usize = 128;

/// The longest text written pretty: a value nested deep may take a hundred times its bytes.
pub const MAX_PRETTY: usize = 64 << 20;

/// A JSON value found in a text.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Found {
    /// Its bytes of the text, an escaped one's with the quotes of the string holding it.
    pub range: Range<usize>,
    /// Whether it is escaped, inside a string.
    pub escaped: bool,
    /// Whether it is minified already: no blanks between its tokens.
    pub compact: bool,
}

/// Why a text isn't written out.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    NotJson,
    /// Longer than [`MAX_PRETTY`] once written.
    TooLong,
}

/// A token of a value: a string, a number or a word by its bytes of the text.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Token {
    Open(u8),
    Close(u8),
    Comma,
    Colon,
    Text(Range<usize>),
}

/// Why a walk stopped before its value's end: where in the text.
struct Stopped(usize);

/// Where the string opening at `b[at]` ends, or where it stops being one.
fn string(b: &[u8], at: usize) -> Result<usize, Stopped> {
    let mut i = at + 1;
    loop {
        match b.get(i) {
            Some(b'"') => return Ok(i + 1),
            Some(b'\\') => match b.get(i + 1) {
                Some(b'"' | b'\\' | b'/' | b'b' | b'f' | b'n' | b'r' | b't') => i += 2,
                Some(b'u')
                    if (b.get(i + 2..i + 6))
                        .is_some_and(|h| h.iter().all(u8::is_ascii_hexdigit)) =>
                {
                    i += 6;
                }
                _ => return Err(Stopped(i)),
            },
            Some(&c) if c >= 0x20 => i += 1,
            _ => return Err(Stopped(i)),
        }
    }
}

/// Where the string opening at `text[at]` ends, if it's one.
pub(crate) fn string_end(text: &str, at: usize) -> Option<usize> {
    let b = text.as_bytes();
    (b.get(at) == Some(&b'"')).then(|| string(b, at).ok())?
}

/// Whether bytes `range` of `text` are in a string, as the quotes on their line pair up: JSON's, or a log's.
pub(crate) fn is_in_string(text: &str, range: &Range<usize>) -> bool {
    let mut from = memchr::memrchr(b'\n', &text.as_bytes()[..range.start]).map_or(0, |i| i + 1);
    while let Some(i) = memchr::memchr(b'"', &text.as_bytes()[from..range.start]) {
        let start = from + i;
        match string_end(text, start) {
            Some(end) if end > range.end => return true,
            Some(end) if end > range.start => return false,
            Some(end) => from = end,
            None => from = start + 1,
        }
    }
    false
}

/// Where the number, `true`, `false` or `null` at `b[at]` ends.
fn word(b: &[u8], at: usize) -> Result<usize, Stopped> {
    for w in ["true", "false", "null"] {
        if b[at..].starts_with(w.as_bytes()) {
            return Ok(at + w.len());
        }
    }
    let digits = |from: usize| from + b[from..].iter().take_while(|c| c.is_ascii_digit()).count();
    let mut i = at + usize::from(b[at] == b'-');
    let int = digits(i);
    // no digits, or a zero before others
    if int == i || (b[i] == b'0' && int > i + 1) {
        return Err(Stopped(i));
    }
    i = int;
    if b.get(i) == Some(&b'.') {
        let end = digits(i + 1);
        if end == i + 1 {
            return Err(Stopped(i));
        }
        i = end;
    }
    if matches!(b.get(i), Some(b'e' | b'E')) {
        let from = i + 1 + usize::from(matches!(b.get(i + 1), Some(b'+' | b'-')));
        let end = digits(from.min(b.len()));
        if end == from.min(b.len()) {
            return Err(Stopped(i));
        }
        i = end;
    }
    Ok(i)
}

/// Read the object or array starting at `text[at]`, handing each token to `on`, which says whether
/// to go on: where the value ends.
fn walk(text: &str, at: usize, mut on: impl FnMut(Token) -> bool) -> Result<usize, Stopped> {
    #[derive(Clone, Copy, PartialEq)]
    enum Want {
        /// Only an object or an array: the start.
        Top,
        Value,
        ValueOrClose,
        Key,
        KeyOrClose,
        Colon,
        /// A comma or the closer, after a value.
        Next,
    }
    let b = text.as_bytes();
    // a level a bit: whether it is an object
    let (mut levels, mut depth) = (0u128, 0usize);
    let mut want = Want::Top;
    let mut i = at;
    loop {
        while matches!(b.get(i), Some(b' ' | b'\t' | b'\n' | b'\r')) {
            i += 1;
        }
        let Some(&c) = b.get(i) else {
            return Err(Stopped(i));
        };
        let object = levels & 1 == 1;
        let (token, next) = match (want, c) {
            (Want::Top | Want::Value | Want::ValueOrClose, b'{' | b'[') if depth < MAX_DEPTH => {
                levels = levels << 1 | u128::from(c == b'{');
                depth += 1;
                let inside = match c {
                    b'{' => Want::KeyOrClose,
                    _ => Want::ValueOrClose,
                };
                (Token::Open(c), inside)
            }
            (Want::KeyOrClose | Want::ValueOrClose | Want::Next, b'}' | b']')
                if object == (c == b'}') =>
            {
                levels >>= 1;
                depth -= 1;
                (Token::Close(c), Want::Next)
            }
            (Want::Next, b',') => (Token::Comma, if object { Want::Key } else { Want::Value }),
            (Want::Colon, b':') => (Token::Colon, Want::Value),
            (Want::Key | Want::KeyOrClose, b'"') => (Token::Text(i..string(b, i)?), Want::Colon),
            (Want::Value | Want::ValueOrClose, b'"') => (Token::Text(i..string(b, i)?), Want::Next),
            (Want::Value | Want::ValueOrClose, b'-' | b'0'..=b'9' | b't' | b'f' | b'n') => {
                (Token::Text(i..word(b, i)?), Want::Next)
            }
            _ => return Err(Stopped(i)),
        };
        i = match &token {
            Token::Text(r) => r.end,
            _ => i + 1,
        };
        if !on(token) {
            return Err(Stopped(i));
        }
        want = next;
        if depth == 0 {
            return Ok(i);
        }
    }
}

/// The object or array starting at `text[at]`, and how far it was read to tell: none where there is
/// none, or one that holds next to nothing (`{}`, `[1]`), as a log's thread ids do.
fn read(text: &str, at: usize) -> (Option<Found>, usize) {
    let (mut keys, mut texts, mut bytes) = (0usize, 0usize, 0usize);
    let end = walk(text, at, |token| {
        match token {
            Token::Text(r) => {
                texts += 1;
                bytes += r.len();
            }
            token => {
                keys += usize::from(token == Token::Colon);
                bytes += 1;
            }
        }
        true
    });
    match end {
        Err(Stopped(to)) => (None, to),
        Ok(end) => {
            let found = Found {
                range: at..end,
                escaped: false,
                compact: bytes == end - at,
            };
            ((keys > 0 || texts > 1).then_some(found), end)
        }
    }
}

/// What the string `span`, its quotes included, says: its escapes read. Half a surrogate pair is
/// U+FFFD.
pub(crate) fn unescape(span: &str) -> Option<String> {
    let inner = span.strip_prefix('"')?.strip_suffix('"')?;
    let mut out = String::with_capacity(inner.len());
    let mut rest = inner;
    while let Some(i) = rest.find('\\') {
        out.push_str(&rest[..i]);
        let c = *rest.as_bytes().get(i + 1)?;
        rest = &rest[i + 2..];
        out.push(match c {
            b'b' => '\u{8}',
            b'f' => '\u{c}',
            b'n' => '\n',
            b'r' => '\r',
            b't' => '\t',
            b'u' => {
                let hex = |s: &str| u32::from_str_radix(s.get(..4)?, 16).ok();
                let first = hex(rest)?;
                rest = &rest[4..];
                let low = (rest.strip_prefix("\\u"))
                    .and_then(hex)
                    .filter(|low| (0xdc00..0xe000).contains(low));
                match (first, low) {
                    (0xd800..0xdc00, Some(low)) => {
                        rest = &rest[6..];
                        char::from_u32(0x10000 + ((first - 0xd800) << 10) + (low - 0xdc00))?
                    }
                    _ => char::from_u32(first).unwrap_or(char::REPLACEMENT_CHARACTER),
                }
            }
            c => char::from(c),
        });
    }
    out.push_str(rest);
    Some(out)
}

/// The JSON escaped inside the string starting at `text[at]`, if there is any, and how far it was
/// read to tell.
fn escaped(text: &str, at: usize) -> (Option<Found>, usize) {
    // most strings say at once that they hold none
    let inner = text.as_bytes()[at + 1..].trim_ascii_start();
    if !matches!(inner.first(), Some(b'{' | b'[')) {
        return (None, at + 1);
    }
    let end = match string(text.as_bytes(), at) {
        Ok(end) => end,
        Err(Stopped(to)) => return (None, to),
    };
    let span = &text[at..end];
    // one without an escape is found as it is
    let held = span.contains('\\').then(|| unescape(span)).flatten();
    let found = held.and_then(|held| {
        let from = held.len() - held.trim_start().len();
        let inner = read(&held, from).0?;
        held[inner.range.end..].trim().is_empty().then_some(Found {
            range: at..end,
            escaped: true,
            compact: inner.compact,
        })
    });
    (found, end)
}

/// The JSON in `text`, in order and none inside another: objects and arrays that hold a key or two
/// values, and strings that hold one of those escaped.
pub fn find(text: &str) -> Vec<Found> {
    let b = text.as_bytes();
    let mut found = Vec::new();
    // brackets that open nothing are each read until that shows, which may be far: past a few times
    // the text's length the rest is left
    let mut left = 4 * text.len() + 4096;
    let mut at = 0;
    while let Some(i) = memchr::memchr3(b'{', b'[', b'"', &b[at..]).map(|i| at + i) {
        let (json, to) = match b[i] {
            b'"' => escaped(text, i),
            _ => read(text, i),
        };
        at = json.as_ref().map_or(i + 1, |f| f.range.end);
        found.extend(json);
        match left.checked_sub(to - i) {
            Some(rest) => left = rest,
            None => break,
        }
    }
    found
}

/// The JSON escaped in a string of `outer`, found in `text`, that byte `at` is in.
pub fn inside(text: &str, outer: &Found, at: usize) -> Option<Found> {
    if outer.escaped {
        return None;
    }
    let mut on = None;
    let _ = walk(text, outer.range.start, |token| {
        if let Token::Text(r) = token {
            if r.contains(&at) {
                on = Some(r.start);
            }
            return r.end <= at;
        }
        true
    });
    let from = on.filter(|&from| text.as_bytes()[from] == b'"')?;
    escaped(text, from).0
}

/// The strings in `outer`, found in `text`, that hold no JSON escaped, their quotes included.
pub(crate) fn strings(text: &str, outer: &Found) -> Vec<Range<usize>> {
    let mut strings = Vec::new();
    if outer.escaped {
        return strings;
    }
    let _ = walk(text, outer.range.start, |token| {
        if let Token::Text(r) = token
            && text.as_bytes()[r.start] == b'"'
            && escaped(text, r.start).0.is_none()
        {
            strings.push(r);
        }
        true
    });
    strings
}

/// The JSON escaped in the strings of `outer`, found in `text`, in order.
pub(crate) fn escaped_in(text: &str, outer: &Found) -> Vec<Found> {
    let mut found = Vec::new();
    // one that is a string has a `\` before its first quote
    let span = text[outer.range.clone()].as_bytes();
    if outer.escaped || memchr::memmem::find(span, b"\\\"").is_none() {
        return found;
    }
    let _ = walk(text, outer.range.start, |token| {
        if let Token::Text(r) = token
            && text.as_bytes()[r.start] == b'"'
        {
            found.extend(escaped(text, r.start).0);
        }
        true
    });
    found
}

/// Whether `text`, all of it but the blanks around it, is one object or array.
pub fn is_value(text: &str) -> bool {
    let text = text.trim();
    walk(text, 0, |_| true).is_ok_and(|end| end == text.len())
}

/// The JSON that `span`, a value [found](find) in a text, holds: itself, or what it says when it is
/// escaped.
fn held(span: &str) -> Result<Cow<'_, str>, Error> {
    let span = span.trim();
    match span.starts_with('"') && string(span.as_bytes(), 0).is_ok_and(|end| end == span.len()) {
        true => unescape(span).map(|s| Cow::Owned(s.trim().to_owned())),
        false => Some(Cow::Borrowed(span)),
    }
    .ok_or(Error::NotJson)
}

/// Write the whole of `json`, a value, token by token with `write`, up to `max` bytes.
fn write(
    json: &str,
    max: usize,
    mut write: impl FnMut(&mut String, Token),
) -> Result<String, Error> {
    let mut out = String::with_capacity(json.len().min(max));
    let end = walk(json, 0, |token| {
        write(&mut out, token);
        out.len() <= max
    });
    match end {
        Ok(end) if end == json.len() => Ok(out),
        _ if out.len() > max => Err(Error::TooLong),
        _ => Err(Error::NotJson),
    }
}

/// `span`, a value [found](find) in a text, two columns a level and a key or a value a line, with a
/// newline at its end.
pub fn pretty(span: &str) -> Result<String, Error> {
    pretty_to(span, MAX_PRETTY)
}

/// [`pretty`], of `max` bytes at most but for the newline.
pub(crate) fn pretty_to(span: &str, max: usize) -> Result<String, Error> {
    let json = held(span)?;
    let mut depth = 0;
    // an opener waits for what follows it, as an empty object or array stays on its line
    let mut opened = false;
    let mut out = write(&json, max, |out, token| {
        let line = |out: &mut String, depth: usize| {
            out.push('\n');
            out.extend(std::iter::repeat_n("  ", depth));
        };
        let first = std::mem::take(&mut opened);
        match token {
            Token::Close(c) => {
                depth -= 1;
                if !first {
                    line(out, depth);
                }
                out.push(char::from(c));
                return;
            }
            _ if first => line(out, depth),
            _ => {}
        }
        match token {
            Token::Open(c) => {
                out.push(char::from(c));
                depth += 1;
                opened = true;
            }
            Token::Comma => {
                out.push(',');
                line(out, depth);
            }
            Token::Colon => out.push_str(": "),
            Token::Text(r) => out.push_str(&json[r]),
            Token::Close(_) => {}
        }
    })?;
    out.push('\n');
    Ok(out)
}

/// `span`, a value [found](find) in a text, without the blanks between its tokens.
pub fn minified(span: &str) -> Result<String, Error> {
    let json = held(span)?;
    write(&json, MAX_PRETTY, |out, token| match token {
        Token::Open(c) | Token::Close(c) => out.push(char::from(c)),
        Token::Comma => out.push(','),
        Token::Colon => out.push(':'),
        Token::Text(r) => out.push_str(&json[r]),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What is found in `text`, an escaped value marked with a `~`.
    fn found(text: &str) -> Vec<String> {
        (find(text).into_iter())
            .map(|f| format!("{}{}", if f.escaped { "~" } else { "" }, &text[f.range]))
            .collect()
    }

    #[test]
    fn json_in_a_log_line() {
        assert_eq!(
            found(r#"12:30 INFO [main] [42] c.a.Foo - got {"a":1,"b":[1,2]} in [3,4] ms"#),
            [r#"{"a":1,"b":[1,2]}"#, "[3,4]"]
        );
        // a bracket or a quote that opens nothing doesn't hide what follows
        assert_eq!(
            found(r#"5" disk {x} [2026-12-21] {"a":{}}"#),
            [r#"{"a":{}}"#]
        );
        assert_eq!(found(r#"req="{"a":1}" ok"#), [r#"{"a":1}"#]);
        assert_eq!(
            found(r#"{"日本":"é"} — {"b": null}"#),
            [r#"{"日本":"é"}"#, r#"{"b": null}"#]
        );
    }

    #[test]
    fn trivial_and_invalid_values_are_not_found() {
        for text in [
            "{}",
            "[]",
            "[1]",
            "[[]]",
            "[true]",
            r#"["one"]"#,
            "{a:1}",
            "{'a':1}",
            r#"{"a":1,}"#,
            r#"{"a":01}"#,
            r#"{"a":1.}"#,
            r#"{"a":+1}"#,
            r#"{"a":1e}"#,
            r#"{"a" 1}"#,
            r#"{"a":1"#,
            r#"{"a":"\x"}"#,
            r#"{"a":"\u12g4"}"#,
            "{\"a\":\"\t\"}",
            "[1 2]",
            "[1,2}",
            "",
            "\"",
            "\"{",
            "[2026-12-21, 2026-12-22]",
            r#"{"a":trueish}"#,
            r#"{"a":-}"#,
        ] {
            assert_eq!(found(text), Vec::<String>::new(), "{text}");
        }
        for text in [
            r#"{"a":-0.5e+10}"#,
            r#"["a","b"]"#,
            r#"{"a":"\"\\\/\b\f\n\r\t\u00e9"}"#,
        ] {
            assert_eq!(found(text), [text]);
        }
    }

    #[test]
    fn json_escaped_in_a_string() {
        let line = r#"msg="{\"a\":{\"b\":\"x\\\"y\"}}" n=1"#;
        assert_eq!(found(line), [r#"~"{\"a\":{\"b\":\"x\\\"y\"}}""#]);
        assert_eq!(
            pretty(&line[4..line.len() - 4]).unwrap(),
            "{\n  \"a\": {\n    \"b\": \"x\\\"y\"\n  }\n}\n"
        );
        assert_eq!(minified(r#"" { \"a\" : 1 } ""#).unwrap(), r#"{"a":1}"#);
        // a string that only starts as one, or says something after it
        assert_eq!(found(r#""{\"a\"" "[1,2] \n x""#), ["[1,2]"]);
        // inside a value found, only where it's pointed at
        let line = r#"{"n":1,"body":"{\"a\":1}","t":"[main]"}"#;
        assert_eq!(found(line), [line]);
        let outer = &find(line)[0];
        let at = |needle: &str| inside(line, outer, line.find(needle).unwrap());
        assert_eq!(&line[at("a\\\"").unwrap().range], r#""{\"a\":1}""#);
        assert_eq!((at("body"), at("main"), at("1,")), (None, None, None));
    }

    #[test]
    fn escapes_are_read() {
        assert_eq!(
            unescape(r#""\u00e9 \ud83e\udd80 \ud83e \n\/""#).unwrap(),
            "é 🦀 \u{fffd} \n/"
        );
        assert_eq!(unescape(r#""\ud83e\u0041""#).unwrap(), "\u{fffd}A");
    }

    #[test]
    fn written_pretty_and_minified() {
        let text = r#"{ "a":[1, 2.50,{}], "b" : {"c":[] ,"a":"x y","a":null}}"#;
        let pretty = pretty(text).unwrap();
        assert_eq!(
            pretty,
            "{\n  \"a\": [\n    1,\n    2.50,\n    {}\n  ],\n  \"b\": {\n    \"c\": [],\n    \"a\": \"x y\",\n    \"a\": null\n  }\n}\n"
        );
        let short = minified(text).unwrap();
        assert_eq!(
            short,
            r#"{"a":[1,2.50,{}],"b":{"c":[],"a":"x y","a":null}}"#
        );
        // each is the other's
        assert_eq!(minified(&pretty).unwrap(), short);
        assert_eq!(super::pretty(&short).unwrap(), pretty);
        assert_eq!(
            (find(&short)[0].compact, find(text)[0].compact),
            (true, false)
        );
        assert!(is_value(text) && is_value(&pretty) && is_value(" [] "));
        assert!(!is_value("{} x") && !is_value("1") && !is_value(""));
        assert_eq!(super::pretty("{} x"), Err(Error::NotJson));
        assert_eq!(super::pretty("x"), Err(Error::NotJson));
    }

    /// Nesting is bounded, so is what it takes written out, and brackets that open nothing don't make
    /// a line's reading quadratic.
    #[test]
    fn hostile_text_is_bounded() {
        let deep = |n: usize| format!("{}1,2{}", "[".repeat(n), "]".repeat(n));
        assert_eq!(find(&deep(MAX_DEPTH)).len(), 1);
        // too deep: what is found is the part that isn't
        assert_eq!(find(&deep(MAX_DEPTH + 1))[0].range.start, 1);
        assert_eq!(pretty_to(&deep(100), 1000), Err(Error::TooLong));
        let start = std::time::Instant::now();
        for open in [
            "[", "[1,", "[\"", "\"{", "{\"a\":[", "\"[\\", "\\\"{", "[[[]]]",
        ] {
            find(&open.repeat((1 << 20) / open.len()));
        }
        assert!(start.elapsed().as_secs() < 20, "{:?}", start.elapsed());
    }
}
