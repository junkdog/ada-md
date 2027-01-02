//! Text written with escapes, found in text: a string with line ends in it (ACT-033), as a JSON log has a
//! stack trace, and what a URL has percent-encoded (ACT-035).
//!
//! Each holds text and nothing else, so it is told by how much of it is escaped, not by what it decodes to.
//! And each may hold what `find` finds: it is around that, as JSON is, not beside it.

use std::borrow::Cow;
use std::ops::Range;

use memchr::{memchr, memchr2, memchr2_iter, memmem};

use super::{Decoded, Form, Found, Holds, Room, find, text_of, without_bom};
use crate::stdin::strip;
use crate::{json, order, xml};

/// The fewest line ends between the lines of a string: two lines are read as they are.
const MIN_BREAKS: usize = 2;

/// The fewest bytes written `%XX`.
const MIN_PERCENTS: usize = 2;

/// The strings and the percent-encoded text in `text`, in order and none in another. One that is something
/// compressed is told so while there is `room` for it.
pub fn texts(text: &str, room: &Room) -> Vec<Found> {
    let mut found = strings(text, room);
    // no string's quotes are in a URL, but a string may hold one
    let apart = |p: &Found| {
        let i = found.partition_point(|s| s.range.end <= p.range.start);
        found.get(i).is_none_or(|s| p.range.end <= s.range.start)
    };
    let more: Vec<_> = percents(text, room).into_iter().filter(apart).collect();
    found.extend(more);
    order::by_key(&mut found, |f| f.range.start as u64);
    found
}

/// What `text`, all of it, holds as one of [`texts`].
pub(super) fn decode(text: &str, room: &Room) -> Option<Decoded> {
    string(text, room).or_else(|| url(text, room))
}

/// `text`, a `data:` URL or a part of any other.
fn url(text: &str, room: &Room) -> Option<Decoded> {
    data_url(text).or_else(|| percent(text, room))
}

/// `text`, which `form` writes, if it is any that shows.
fn decoded(form: Form, text: String) -> Option<Decoded> {
    // a `nul` would have it read as UTF-16
    if text.contains('\0') {
        return None;
    }
    let held = text_of(without_bom(text.as_bytes()))?;
    // `%5B%5D` is `[]`
    if !held.contains(char::is_alphanumeric) {
        return None;
    }
    let holds = match form {
        _ if json::is_value(&held) => Holds::Json,
        // a string that has some is shown as the lines it says: `xml` finds the ones to write out
        Form::Percent if xml::is_value(&held) => Holds::Xml,
        _ => Holds::Text,
    };
    Some(Decoded {
        form,
        holds,
        packed: None,
        twice: false,
        bytes: text.into_bytes(),
        params: Vec::new(),
    })
}

fn strings(text: &str, room: &Room) -> Vec<Found> {
    let b = text.as_bytes();
    let mut found = Vec::new();
    // most lines have no escape at all
    if memchr(b'\\', b).is_none() {
        return found;
    }
    let mut from = 0;
    while let Some(start) = memchr(b'"', &b[from..]).map(|i| from + i) {
        from = start + 1;
        // one inside a string, which would be read to that string's end from each
        if start > 0 && b[start - 1] == b'\\' {
            continue;
        }
        // a quote that ends a string starts none, but nothing tells which it is: each is read to the next
        let Some(end) = json::string_end(text, start) else {
            continue;
        };
        if let Some(string) = string(&text[start..end], room) {
            found.push(string.found(start..end));
            from = end;
        }
    }
    found
}

/// The text of `span`, a string in its quotes, when it has lines. One that is encoded itself, as a certificate
/// is, or JSON or XML, is left to what finds those.
fn string(span: &str, room: &Room) -> Option<Decoded> {
    // before anything is copied
    if memchr(b'\\', span.as_bytes()).is_none() || json::string_end(span, 0) != Some(span.len()) {
        return None;
    }
    let held = json::unescape(span)?;
    let lines = held.trim();
    let breaks = memchr::memchr_iter(b'\n', lines.as_bytes()).count();
    if breaks < MIN_BREAKS || super::pem::starts_der(lines.as_bytes()) {
        return None;
    }
    if json::is_value(lines) || xml::is_offered(lines) {
        return None;
    }
    if super::base64_text(lines, room).is_some() || super::hex_bytes(lines, room).is_some() {
        return None;
    }
    decoded(Form::String, held)
}

/// How many of `bytes`, from the first on, may be a URL's: not a bracket that has no other, `open` first, as
/// it is around the URL.
fn url_len<'a>(bytes: impl Iterator<Item = &'a u8>, [open, close]: [u8; 2]) -> usize {
    let mut depth = 0u32;
    let is_url = |&&c: &&u8| match c {
        _ if c == open => {
            depth += 1;
            true
        }
        _ if c == close => {
            let has_other = depth > 0;
            depth = depth.saturating_sub(1);
            has_other
        }
        c => c.is_ascii_alphanumeric() || b"-._~%:/?#@!$&*+,;=".contains(&c),
    };
    bytes.take_while(is_url).count()
}

fn percents(text: &str, room: &Room) -> Vec<Found> {
    let b = text.as_bytes();
    let (mut found, mut from) = (Vec::new(), 0);
    while let Some(at) = memchr(b'%', &b[from..]).map(|i| from + i) {
        let start = at - url_len(b[from..at].iter().rev(), *b")(");
        // what an image in a style sheet has in it is written with blanks and quotes
        let quote = start.checked_sub(1).map(|i| b[i]);
        if let Some(quote @ (b'"' | b'\'')) = quote
            && let Some(end) = memchr(quote, &b[start..]).map(|i| start + i)
            // read again by itself it has no blanks after it
            && let url = text[start..end].trim_ascii_end()
            && let Some(data) = data_url(url)
        {
            found.push(data.found(start..start + url.len()));
            from = end;
            continue;
        }
        let (mut start, mut end) = (start, start);
        while end <= at {
            end = start + url_len(b[start..].iter(), *b"()");
            // at a bracket whose other isn't there
            start = if end <= at { end + 1 } else { start };
        }
        from = end;
        for run in urls(b, start..end) {
            for part in parts(&text[run.clone()]) {
                let part = run.start + part.start..run.start + part.end;
                if let Some(decoded) = url(&text[part.clone()], room) {
                    found.push(decoded.found(part));
                }
            }
        }
    }
    found
}

/// `run` of `b` with the fields of a row that are around its URLs apart: `1,cat,https://…,https://…,2`. Those
/// after a query are a part of it, as it may have a `,`.
fn urls(b: &[u8], run: Range<usize>) -> impl Iterator<Item = Range<usize>> {
    let mut from = run.start;
    let starts = memmem::find_iter(&b[run.clone()], b",http").map(move |i| run.start + i);
    let ends = starts.chain(std::iter::once(run.end));
    ends.map(move |end| {
        let url = std::mem::replace(&mut from, end + 1)..end;
        let comma = memchr2(b',', b'?', &b[url.clone()]).map(|i| url.start + i);
        match comma.filter(|&i| b[i] == b',' && b[url.clone()].starts_with(b"http")) {
            Some(end) => url.start..end,
            None => url,
        }
    })
}

/// What is read apart in `run`, a URL or a part of one: what is before its query, the query with its `?`, and
/// the fragment with its `#`.
fn parts(run: &str) -> impl Iterator<Item = Range<usize>> {
    // a sentence's
    let len = run.trim_end_matches(['.', ',', ';', ':', '!', '?']).len();
    let run = &run.as_bytes()[..len];
    let fragment = memchr(b'#', run).unwrap_or(len);
    let query = memchr(b'?', &run[..fragment]).unwrap_or(fragment);
    // a field's name, `url=https%3A…`, is no part of its value; several of them are a form's
    let path = &run[..query];
    let value = match (memchr(b'&', path), memchr2(b'=', b'%', path)) {
        (None, Some(i)) if path[i] == b'=' && path[..i].iter().all(|&c| is_name(c)) => i + 1,
        _ => 0,
    };
    [value..query, query..fragment, fragment..len]
        .into_iter()
        .filter(|part| !part.is_empty())
}

/// What `text`, a `data:` URL that isn't base64, has after its comma.
fn data_url(text: &str) -> Option<Decoded> {
    let (kind, data) = text.strip_prefix("data:")?.split_once(',')?;
    let escapes = memchr::memchr_iter(b'%', data.as_bytes()).count();
    if escapes < MIN_PERCENTS || kind.ends_with(";base64") || data.contains(['\n', '\\']) {
        return None;
    }
    decoded(Form::Percent, unpercent(data, false)?)
}

fn is_name(c: u8) -> bool {
    super::is_word(c) || matches!(c, b'-' | b'.')
}

/// The text of `part`, one of a URL's [`parts`]: a query's or a form's with its parameters.
fn percent(part: &str, room: &Room) -> Option<Decoded> {
    let b = part.as_bytes();
    let escapes = memchr::memchr_iter(b'%', b).count();
    let is_url = url_len(b.iter(), *b"()") == b.len();
    if escapes < MIN_PERCENTS || !is_url || !parts(part).eq(std::iter::once(0..b.len())) {
        return None;
    }
    let query = part.strip_prefix(['?', '#']);
    let is_query = match query {
        Some(query) => query.contains('='),
        None => part.contains('&') && part.contains('='),
    };
    let fields = query.filter(|_| is_query).unwrap_or(part);
    // a name or a value that isn't UTF-8 stays as it is written in a query, and leaves the others theirs (ACT-046)
    let in_query = |text: &str| unpercent(text, true).unwrap_or_else(|| text.to_owned());
    let params: Vec<(String, Option<String>)> = match is_query {
        true => fields
            .split('&')
            .filter(|p| !p.is_empty())
            .map(|param| {
                // HTML's `&amp;`
                let param = param.strip_prefix("amp;").unwrap_or(param);
                match param.split_once('=') {
                    Some((name, value)) => (in_query(name), Some(in_query(value))),
                    None => (in_query(param), None),
                }
            })
            .collect(),
        false => Vec::new(),
    };
    let held = match is_query {
        true => {
            let parts: Vec<_> = fields.split('&').map(in_query).collect();
            // none of them is any
            if parts.iter().map(String::as_str).eq(fields.split('&')) {
                return None;
            }
            parts.join("&")
        }
        false => unpercent(fields, false)?,
    };
    // the escapes of base64 are read with it, by `find`
    let within = find(part, room);
    let apart = memchr::memchr_iter(b'%', b)
        .filter(|at| !within.iter().any(|f| f.range.contains(at)))
        .count();
    // all of it may be base64 that `find` doesn't take for one value, its lines not as long as each other
    if apart < MIN_PERCENTS || super::base64_text(part, room).is_some() {
        return None;
    }
    let mut decoded = decoded(Form::Percent, held)?;
    if is_query {
        decoded.holds = Holds::Query;
        decoded.params = params;
    }
    Some(decoded)
}

/// What `text` says, each `%XX` a byte of UTF-8; none if one isn't. In a query a `+` is a blank.
fn unpercent(text: &str, is_query: bool) -> Option<String> {
    let b = text.as_bytes();
    let (mut out, mut from) = (Vec::with_capacity(b.len()), 0);
    for at in memchr2_iter(b'%', b'+', b) {
        let (byte, end) = match b[at] {
            b'+' if is_query => (b' ', at + 1),
            b'+' => continue,
            _ => {
                let digit = |i: usize| char::from(*b.get(i)?).to_digit(16);
                ((digit(at + 1)? << 4 | digit(at + 2)?) as u8, at + 3)
            }
        };
        out.extend(&b[from..at]);
        out.push(byte);
        from = end;
    }
    out.extend(&b[from..]);
    String::from_utf8(out).ok()
}

/// `params` a line each, `name = value`, a value that is JSON or XML pretty-printed, and the lines of one that has
/// more under its first. A terminal's colors go, as in every other text.
pub(super) fn pretty(params: &[(String, Option<String>)]) -> Result<String, json::Error> {
    let mut out = String::new();
    for (name, value) in params {
        out.push_str(&on_lines(&strip(name)));
        if let Some(value) = value {
            let value = &*strip(value);
            out.push_str(" = ");
            // each is small, but may be nested deep
            let left = json::MAX_PRETTY.saturating_sub(out.len());
            if json::is_value(value) {
                out.push_str(json::pretty_to(value, left)?.trim_end());
            } else if xml::is_value(value) {
                out.push_str(xml::pretty_to(value, left)?.trim_end());
            } else {
                out.push_str(&on_lines(value));
            }
        }
        out.push('\n');
    }
    Ok(out)
}

/// `text` with its lines after the first indented, so that none looks like a parameter.
fn on_lines(text: &str) -> Cow<'_, str> {
    match memchr(b'\n', text.as_bytes()) {
        Some(_) => text.replace('\n', "\n    ").into(),
        None => text.into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn texts(text: &str) -> Vec<Found> {
        super::texts(text, &Room::default())
    }

    /// What is found in `text`: each its form, what it holds and its text.
    fn found(text: &str) -> Vec<(Form, Holds, &str)> {
        (texts(text).into_iter())
            .map(|f| (f.form, f.holds, &text[f.range]))
            .collect()
    }

    /// What the one found in `text` shows as.
    fn shown(text: &str) -> String {
        let [one] = &texts(text)[..] else {
            panic!("{:?}", found(text));
        };
        let decoded = super::super::decode(&text[one.range.clone()]).unwrap();
        let read = (decoded.form, decoded.holds, decoded.bytes.len());
        assert_eq!(read, (one.form, one.holds, one.len));
        decoded.pretty().unwrap()
    }

    #[test]
    fn a_string_of_several_lines() {
        let trace = r#""java.lang.Error: \"x\"\n\tat a.B.c(B.java:7)\r\n\tat a.D.e(D.java:9)\n""#;
        let line = format!("12:00 ERROR msg=\"no\" trace={trace} n=\"1\"");
        assert_eq!(found(&line), [(Form::String, Holds::Text, trace)]);
        assert_eq!(
            shown(&line),
            "java.lang.Error: \"x\"\n\tat a.B.c(B.java:7)\r\n\tat a.D.e(D.java:9)\n"
        );
        for none in [
            r#""one\ntwo""#,
            // line ends around one line, or alone
            r#""\n\none\n\n""#,
            r#""\n\n\n""#,
            // not JSON's escapes, or no end
            r#""a\nb\nc\x1b""#,
            r#""a\nb\nc"#,
            r#""a\nb\u0000\nc""#,
            r"a\nb\nc",
            // what is between two strings
            r#""a" \n + \n + \n "b""#,
        ] {
            let text = found(none);
            assert!(text.iter().all(|f| f.2 != none), "{text:?}");
        }
    }

    /// What is encoded itself keeps its own label, as it had before.
    #[test]
    fn a_string_that_is_something_else() {
        let pem = "-----BEGIN PUBLIC KEY-----\\nMFkw\\nEwYH\\n-----END PUBLIC KEY-----\\n";
        let base64 = "TUlUIExpY2Vuc2U6IHBlcm1pc3Npb24gaXMgaGVyZWJ5IGdyYW50ZWQsIGZy\\n\
            ZWUgb2YgY2hhcmdlLCB0byBhbnkgcGVyc29uIH5+fj4+Pj8/PyBvYnRhaW5p\\n\
            bmcgYSBjb3B5IG9mIHRoaXMgc29mdHdhcmUgYW5kIGl0cyBmaWxlcy4=";
        for held in [pem, base64, r#"{\n\"a\": 1,\n\"b\": 2\n}"#] {
            assert_eq!(found(&format!("x=\"{held}\"")), [], "{held}");
        }
    }

    #[test]
    fn a_query_is_a_parameter_a_line() {
        let query =
            "?q=caf%C3%A9+au%20lait&filter=%7B%22a%22%3A%5B1%2C2%5D%7D&amp;page=2&all&next=";
        let line = format!("\"GET /search{query} HTTP/1.1\" 200");
        assert_eq!(found(&line), [(Form::Percent, Holds::Query, query)]);
        let lines = "q = café au lait\nfilter = {\n  \"a\": [\n    1,\n    2\n  ]\n}\npage = 2\nall\nnext = \n";
        assert_eq!(shown(&line), lines);
        // copied as it is, on one line
        let decoded = decode("?a=x%20y&b=%26", &Room::default()).unwrap();
        assert_eq!(decoded.text().unwrap(), "a=x y&b=&");
        // a form's fields, and a fragment's
        assert_eq!(shown("body a=%20x&b=%C3%A9"), "a =  x\nb = é\n");
        assert_eq!(shown("https://x.y/cb#a=%20x&b=y%20"), "a =  x\nb = y \n");
        // a value of several lines, and one with a terminal's colors in it
        assert_eq!(
            shown("?a=x%0Ab%20=%20c&d=%1B%5B31mred&e=1"),
            "a = x\n    b = c\nd = red\ne = 1\n"
        );
        // Latin-1's is as it is written, and with none that is UTF-8 there is nothing to show
        assert_eq!(
            shown("?q=caf%E9&lang=%20fr%20&x=%41%42"),
            "q = caf%E9\nlang =  fr \nx = AB\n"
        );
        assert_eq!(found("?q=caf%E9&r=th%E9"), []);
    }

    #[test]
    fn percent_encoded_text() {
        for (line, shows) in [
            ("GET /men%C3%BC/caf%C3%A9.pdf HTTP/1.1", "/menü/café.pdf"),
            ("see <https://x.y/%E6%97%A5>.", "https://x.y/日"),
            ("url=https%3A%2F%2Fx.y%2F, ok", "https://x.y/"),
            // JSON alone, and a `+` that no query has
            ("ctx=%7B%22a%22%3A1%7D;", "{\n  \"a\": 1\n}\n"),
            ("a+b%20%26", "a+b &"),
            // the brackets around it, and its own
            ("[x](https://x.y/a%20b%20(c))", "https://x.y/a b (c)"),
            ("x) y)%20z%20", " z "),
            // a row's fields
            ("1,cat,https://x.y/a%20b%20c,DK,2", "https://x.y/a b c"),
        ] {
            assert_eq!(shown(line), shows, "{line}");
        }
        // each URL of a row, and a path and its query
        let row = "https://a.b/%C3%A9,https://a.b/%C3%A6?q=%20%20";
        let each: Vec<_> = found(row).into_iter().map(|f| f.2).collect();
        assert_eq!(
            each,
            ["https://a.b/%C3%A9", "https://a.b/%C3%A6", "?q=%20%20"]
        );
        for none in [
            "100%",
            "a%20b",
            "%5B%5D",
            "%d%s %20s%-20s",
            "%ae%cd",
            "%00%00ab",
            "%C3%28%C3%28",
            "%zz%20%20",
            "50%25%",
        ] {
            assert_eq!(found(none), [], "{none}");
        }
    }

    /// Base64 whose letters are escaped is base64, but one value of a query like any other.
    #[test]
    fn base64_in_a_query() {
        // {"bowl":"steel","p":4}
        let base64 = "eyJib3dsIjoic3RlZWwiLCJwIjo0fQ%3D%3D";
        assert_eq!(found(&format!("/cb?state={base64}&code=7")), []);
        let line = format!("/cb?state={base64}&to=%2Fa%2Fb");
        assert_eq!(
            shown(&line),
            "state = eyJib3dsIjoic3RlZWwiLCJwIjo0fQ==\nto = /a/b\n"
        );
        // in lines of any length, which `find` doesn't join: base64 when all of it is picked
        let lines = "eyJib3dsIjoi%0Ac3RlZWwi%0ALCJwIjo0fQ%3D%3D";
        assert_eq!(found(lines), []);
        assert_eq!(super::super::decode(lines).unwrap().form, Form::Base64);
    }

    #[test]
    fn an_image_in_a_style_sheet() {
        let line = "background: url(\"data:image/svg+xml,%3csvg viewBox='0 0 8 8'%3e%3cpath fill='%23fff'/%3e%3c/svg%3e\");";
        assert_eq!(
            shown(line),
            "<svg viewBox='0 0 8 8'>\n  <path fill='#fff'/>\n</svg>\n"
        );
        // the blanks before its quote are no part of it; and an attribute without a value isn't XML's
        assert_eq!(shown("url('data:,%3Ca b/%3E  ')"), "<a b/>");
        // with nothing around it, its blanks encoded too
        let line = "url(data:image/svg+xml,%3Csvg%20id=%27a%27/%3E)";
        assert_eq!(shown(line), "<svg id='a'/>\n");
    }

    /// ACT-037: XML in a URL is written out, in a query too, and a string of several lines that is XML is `xml`'s.
    #[test]
    fn xml_in_a_url_or_a_string() {
        let line = "/x?a=%3Cb%3E%3Cc/%3E%3C/b%3E&d=1%20";
        assert_eq!(found(line)[0].1, Holds::Query);
        assert_eq!(shown(line), "a = <b>\n  <c/>\n</b>\nd = 1 \n");
        assert_eq!(found("x=%3Cb%3E%3Cc/%3E%3C/b%3E")[0].1, Holds::Xml);
        let long = "y".repeat(80);
        let xml = format!("\"<a>\\n<b/>\\n<c>{long}</c>\\n</a>\"");
        assert_eq!(found(&xml), []);
        // one that isn't offered as that is shown as the lines it has
        let text = xml.replace("<b/>", "b");
        assert_eq!(found(&text), [(Form::String, Holds::Text, &*text)]);
        assert_eq!(shown(&text), format!("<a>\nb\n<c>{long}</c>\n</a>"));
    }

    /// The outer of two: a string that has a URL in it.
    #[test]
    fn none_in_another() {
        let line = r#"x "a\nb\nhttps://x.y/%C3%A9\n" /%C3%A9"#;
        let forms: Vec<_> = texts(line).into_iter().map(|f| f.form).collect();
        assert_eq!(forms, [Form::String, Form::Percent]);
    }

    /// Each is read once or twice, however many quotes, brackets and escapes there are.
    #[test]
    fn long_lines_are_quick() {
        let start = std::time::Instant::now();
        for part in [
            "\"",
            "\\\"",
            "\\n\"",
            "\"\\n",
            "%20",
            "%20)",
            "(%20",
            ")%20(",
            "'%20",
            "'data:,%20 ",
            "?%20",
            ",http%20",
            "=%20&",
            "%",
            "\"a\\nb\\nc\"",
        ] {
            let _ = texts(&part.repeat((1 << 20) / part.len()));
        }
        assert!(start.elapsed().as_secs() < 20, "{:?}", start.elapsed());
    }
}
