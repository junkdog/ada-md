//! Bytes written as text, found in text (ACT-007): base64, hex, PEM and JSON web tokens, in a log's
//! line, a JSON string or a selection, and what they hold.
//!
//! What a text decodes to decides whether it is encoded: a run of base64's letters is as often a long
//! name, so it's one only when it holds a whole DER or CBOR item, JSON or text. Hex needs no such
//! proof, being bytes whatever they are (a digest), unless it may be a number.
//!
//! [`find`] and [`whole`] find them, and [`decode`] reads a found one again: a document made of one
//! (`source`) keeps its place alone, not what it was taken for. A file or stdin that is nothing else shows
//! as what it holds (ACT-010): [`may_be_items`] tells by its start, [`is_items`] by all of it.

use std::borrow::Cow;
use std::ops::Range;

use ada_tlv::{Format, base64, cbor, hex, pem};
use memchr::memmem;

use crate::json;

/// The fewest letters of base64 that are looked at.
const MIN_BASE64: usize = 16;

/// The fewest bytes of hex.
const MIN_HEX: usize = 8;

/// How the bytes are written.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Form {
    /// In either alphabet.
    Base64,
    /// Digits in one word, or bytes apart: `de ad`, `de:ad`, `0xde, 0xad`.
    Hex,
    /// A block of DER, its lines' ends as they are or escaped (`\n`), as a JSON string has them.
    Pem,
    /// A JSON web token: its header, its payload and its signature, a `.` between them.
    Jwt,
}

impl Form {
    pub fn name(self) -> &'static str {
        match self {
            Form::Base64 => "base64",
            Form::Hex => "hex",
            Form::Pem => "PEM",
            Form::Jwt => "JWT",
        }
    }
}

/// What the bytes are.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Holds {
    Asn1,
    Cbor,
    /// Text that is PEM of DER, as a Kubernetes secret has a certificate.
    Pem,
    Json,
    Text,
    /// Nothing that is told.
    Bytes,
}

impl Holds {
    fn of(bytes: &[u8]) -> Holds {
        match Format::detect(bytes) {
            Some(Format::Asn1) => return Holds::Asn1,
            // a tag or an array of one string is what one digest in 2,500 reads as
            Some(Format::Cbor) if cbor::read(bytes).items.len() > 2 => return Holds::Cbor,
            _ => {}
        }
        let control = |c: char| c.is_control() && !matches!(c, '\n' | '\r' | '\t');
        match std::str::from_utf8(bytes) {
            Ok(text) if text.contains(control) || text.trim().is_empty() => Holds::Bytes,
            Ok(text) if json::is_value(text) => Holds::Json,
            Ok(_) if is_pem(bytes) => Holds::Pem,
            Ok(_) => Holds::Text,
            Err(_) => Holds::Bytes,
        }
    }

    /// What `ada-hex` is told to read the bytes as.
    pub fn format(self) -> &'static str {
        match self {
            // which reads PEM too
            Holds::Asn1 | Holds::Pem => "asn1",
            Holds::Cbor => "cbor",
            Holds::Json | Holds::Text | Holds::Bytes => "hex",
        }
    }
}

/// Encoded bytes found in a text.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Found {
    /// Where in the text.
    pub range: Range<usize>,
    pub form: Form,
    pub holds: Holds,
    /// How many bytes it holds; a token's, its header's and its payload's.
    pub len: usize,
}

/// A text decoded.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Decoded {
    pub form: Form,
    pub holds: Holds,
    /// A token's are its header's and its payload's, a line each.
    pub bytes: Vec<u8>,
}

impl Decoded {
    fn new(form: Form, bytes: Vec<u8>) -> Decoded {
        Decoded {
            form,
            holds: Holds::of(&bytes),
            bytes,
        }
    }

    fn found(&self, range: Range<usize>) -> Found {
        Found {
            range,
            form: self.form,
            holds: self.holds,
            len: self.bytes.len(),
        }
    }

    /// The text it holds, JSON pretty-printed; none of bytes that aren't text.
    pub fn text(self) -> Result<String, json::Error> {
        let text = String::from_utf8(self.bytes).map_err(|_| json::Error::NotJson)?;
        match (self.form, self.holds) {
            (Form::Jwt, _) => {
                let (header, payload) = text.split_once('\n').ok_or(json::Error::NotJson)?;
                Ok(json::pretty(header)? + "\n" + &json::pretty(payload)?)
            }
            (_, Holds::Json) => json::pretty(&text),
            _ => Ok(text),
        }
    }
}

/// What `text`, all of it but the blanks around it, holds encoded.
pub fn decode(text: &str) -> Option<Decoded> {
    // the blanks the decoders pass over, `ada-hex`'s too: a file is handed to it as it is
    let text = text.trim_ascii();
    pem_block(text)
        .or_else(|| token(text))
        .or_else(|| hex_bytes(text))
        .or_else(|| base64_text(text))
}

/// All of `text`, as [`decode`] reads it: base64 or hex over several lines is known by nothing else.
pub fn whole(text: &str) -> Option<Found> {
    let start = text.len() - text.trim_ascii_start().len();
    let decoded = decode(text)?;
    Some(decoded.found(start..start + text.trim_ascii().len()))
}

/// The lengths of digests, in bytes: MD5's, SHA-1's and SHA-2's.
const DIGESTS: [usize; 6] = [16, 20, 28, 32, 48, 64];

/// Whether `text`, all of a file, is DER, CBOR or PEM in base64 or hex, and nothing else.
pub fn is_items(text: &str) -> bool {
    may_be_items(text.as_bytes())
        && whole(text).is_some_and(|found| match found.holds {
            Holds::Asn1 | Holds::Pem => true,
            // one digest in 7,500 reads as CBOR, and a file of one is common
            Holds::Cbor => !DIGESTS.contains(&found.len),
            Holds::Json | Holds::Text | Holds::Bytes => false,
        })
}

/// Whether a file that starts with `start` may be what [`is_items`] tells: base64's letters or hex, in
/// lines as long as each other but the last, whose first bytes start an item. Most text is told apart
/// by its first few words.
pub fn may_be_items(start: &[u8]) -> bool {
    let start = start[..start.len().min(8 << 10)].trim_ascii_start();
    let head = start[..start.len().min(32)].trim_ascii_end();
    let starts_item = |decode: fn(&[u8]) -> Option<Vec<u8>>| {
        // the head may be cut inside a byte
        let mut ends = (head.len().saturating_sub(4)..=head.len()).rev();
        let bytes = ends.find_map(|end| decode(&head[..end]));
        bytes.is_some_and(|bytes| {
            matches!(bytes.first(), Some(0x30 | 0x81..=0xdb)) || bytes.starts_with(BEGIN.as_bytes())
        })
    };
    // words, and a log's times, are base64's letters too, but for what is between them
    let words = head.contains(&b' ');
    if !starts_item(hex::decode) && (words || !starts_item(base64::decode)) {
        return false;
    }
    let written =
        |b: &u8| b.is_ascii_alphanumeric() || b.is_ascii_whitespace() || b"+/-_=:,".contains(b);
    if !start.iter().all(written) {
        return false;
    }
    let mut lines = start.split(|&b| b == b'\n').map(<[u8]>::trim_ascii);
    let len = lines.next().unwrap_or_default().len();
    let mut lines = lines.peekable();
    while let Some(line) = lines.next() {
        // the last may be shorter, or cut
        if line.len() != len && lines.peek().is_some_and(|next| !next.is_empty()) {
            return false;
        }
    }
    true
}

/// Whether `text` starts as PEM does and has DER in a block.
fn is_pem(text: &[u8]) -> bool {
    pem::starts_der(text) && has_pem(text)
}

/// Whether `text` has DER in a block of PEM on lines of its own, as `ada-hex` reads them: not one in a line,
/// which [`find`] finds too.
pub fn has_pem(text: &[u8]) -> bool {
    let der = |block: &pem::Block| Format::detect(&block.bytes) == Some(Format::Asn1);
    pem::blocks(text).iter().any(der)
}

/// Whether a line of `text` begins a block of PEM that may be DER.
pub fn begins_pem(text: &[u8]) -> bool {
    memmem::find_iter(text, BEGIN.as_bytes()).any(|at| {
        let line = at == 0 || text[at - 1] == b'\n';
        line && pem::starts_der(&text[at..])
    })
}

/// The encoded bytes in `text`, in order and none in another, those over several lines of it only as
/// PEM.
pub fn find(text: &str) -> Vec<Found> {
    if text.len() < MIN_BASE64 {
        return Vec::new();
    }
    // the surer first, which what overlaps them gives way to: a token's parts are base64, and so
    // is a digest. But a whole item or JSON is surer than the hex in it, which its zeros may be:
    // `/8AAAAAAAAAAAAAAA/`
    let (texts, items): (Vec<_>, Vec<_>) =
        (base64s(text).into_iter()).partition(|found| found.holds == Holds::Text);
    let mut found: Vec<Found> = pem_blocks(text).collect();
    for more in [tokens(text), items, hexes(text), texts] {
        found = merge(found, more);
    }
    found
}

/// Both in order, but for those of `more` that overlap one of `sure`.
fn merge(sure: Vec<Found>, more: Vec<Found>) -> Vec<Found> {
    if sure.is_empty() || more.is_empty() {
        return if sure.is_empty() { more } else { sure };
    }
    let mut out = Vec::with_capacity(sure.len() + more.len());
    let mut more = more.into_iter().peekable();
    for found in sure {
        while let Some(m) = more.next_if(|m| m.range.start < found.range.end) {
            if m.range.end <= found.range.start {
                out.push(m);
            }
        }
        out.push(found);
    }
    out.extend(more);
    out
}

const BEGIN: &str = "-----BEGIN ";
const DASHES: &str = "-----";

/// The blocks of DER in `text`, in order. Reads on only as they are asked for.
pub fn pem_blocks(text: &str) -> impl Iterator<Item = Found> + '_ {
    let mut at = 0;
    std::iter::from_fn(move || {
        loop {
            let start = at + memmem::find(&text.as_bytes()[at..], BEGIN.as_bytes())?;
            at = start + BEGIN.len();
            // each looks no further than the next dashes, so a text of beginnings is read once
            let Some(end) = pem_end(&text[start..]).map(|end| start + end) else {
                continue;
            };
            at = end;
            if let Some(block) = pem_block(&text[start..end]) {
                return Some(block.found(start..end));
            }
        }
    })
}

/// Where the block that `text` begins with ends: its label's lines have the only dashes in a row.
fn pem_end(text: &str) -> Option<usize> {
    let dashes =
        |from: usize| Some(from + memmem::find(&text.as_bytes()[from..], DASHES.as_bytes())?);
    let label = BEGIN.len()..dashes(BEGIN.len())?;
    let end = dashes(label.end + DASHES.len())?;
    let rest = text[end..].strip_prefix("-----END ")?;
    let rest = rest.strip_prefix(&text[label])?.strip_prefix(DASHES)?;
    Some(text.len() - rest.len())
}

/// The DER of `text`, one PEM block.
fn pem_block(text: &str) -> Option<Decoded> {
    if !text.starts_with(BEGIN) || pem_end(text) != Some(text.len()) {
        return None;
    }
    let label = text[BEGIN.len()..].find(DASHES)?;
    let (begin, rest) = text.split_at(BEGIN.len() + label + DASHES.len());
    let (body, end) = rest.split_at(rest.rfind("-----END ")?);
    let body = match body.contains('\\') {
        true => Cow::Owned(body.replace("\\r", "").replace("\\n", "\n")),
        false => Cow::Borrowed(body),
    };
    let blocks = pem::blocks(format!("{begin}\n{body}\n{end}").as_bytes());
    let [block] = <[pem::Block; 1]>::try_from(blocks).ok()?;
    // not an OpenSSH key, a PGP message or an encrypted one
    Some(Decoded::new(Form::Pem, block.bytes)).filter(|d| d.holds == Holds::Asn1)
}

/// The runs of `text` whose bytes are all `of`.
fn runs(text: &str, of: impl Fn(u8) -> bool) -> impl Iterator<Item = Range<usize>> {
    let (b, mut at) = (text.as_bytes(), 0);
    std::iter::from_fn(move || {
        let start = at + b.get(at..)?.iter().position(|&c| of(c))?;
        at = start + b[start..].iter().take_while(|&&c| of(c)).count();
        Some(start..at)
    })
}

fn is_url_letter(c: u8) -> bool {
    c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_')
}

/// The tokens in `text`. One of five parts is encrypted, its payload not to be read.
fn tokens(text: &str) -> Vec<Found> {
    let dotted = runs(text, |c| is_url_letter(c) || c == b'.');
    dotted
        .filter_map(|run| {
            // a sentence's end, or a token without a signature: a dot is its own then
            let read = |run: Range<usize>| Some(token(&text[run.clone()])?.found(run));
            read(run.clone()).or_else(|| {
                let less = text[run.clone()].strip_suffix('.')?.len();
                read(run.start..run.start + less)
            })
        })
        .collect()
}

/// The header and the payload of `text`, a token.
fn token(text: &str) -> Option<Decoded> {
    // `{"` or a brace and a blank
    if !text.starts_with("ey") && !text.starts_with("ew") {
        return None;
    }
    let mut parts = text.split('.');
    let (header, payload, signature) = (parts.next()?, parts.next()?, parts.next()?);
    if parts.next().is_some() || !signature.bytes().all(is_url_letter) {
        return None;
    }
    let object = |part: &str| {
        let bytes = part
            .bytes()
            .all(is_url_letter)
            .then(|| base64::decode(part.as_bytes()));
        let json = String::from_utf8(bytes??).ok()?;
        json.trim_start().starts_with('{').then_some(())?;
        // a line of its own
        json::minified(&json).ok()
    };
    let header = object(header).filter(|h| h.contains("\"alg\":"))?;
    Some(Decoded {
        form: Form::Jwt,
        holds: Holds::Json,
        bytes: format!("{header}\n{}", object(payload)?).into_bytes(),
    })
}

/// A byte of a word: hex digits beside one are a part of it.
fn in_word(c: u8) -> bool {
    c.is_ascii_alphanumeric() || c == b'_' || !c.is_ascii()
}

/// The hex in `text`: words of digits, and rows of bytes.
fn hexes(text: &str) -> Vec<Found> {
    let b = text.as_bytes();
    let mut words = runs(text, in_word).peekable();
    let mut found = Vec::new();
    while let Some(word) = words.next() {
        let mut range = word.clone();
        if is_byte(&b[word]) {
            // the bytes after it, as far apart as the first two are
            let mut apart = None;
            while let Some(next) = words.next_if(|next| {
                let between = &b[range.end..next.start];
                is_byte(&b[next.clone()])
                    && is_between(between)
                    && *apart.get_or_insert(between[0]) == between[0]
            }) {
                range.end = next.end;
            }
        }
        if let Some(bytes) = hex_bytes(&text[range.clone()]) {
            found.push(bytes.found(range));
        }
    }
    found
}

/// Whether `word` is one byte: `de` or `0xde`.
fn is_byte(word: &[u8]) -> bool {
    let digits = match word {
        [b'0', b'x' | b'X', digits @ ..] => digits,
        digits => digits,
    };
    digits.len() == 2 && digits.iter().all(u8::is_ascii_hexdigit)
}

/// Whether `between` is what bytes in a row are kept apart by. Two blanks are a dump's middle.
fn is_between(between: &[u8]) -> bool {
    matches!(between, b" " | b"  " | b":" | b"," | b", ")
}

/// The bytes of `text`, hex.
fn hex_bytes(text: &str) -> Option<Decoded> {
    let b = text.as_bytes();
    let bytes = hex::decode(b).filter(|bytes| bytes.len() >= MIN_HEX)?;
    let hex = Decoded::new(Form::Hex, bytes);
    // digits alone are a number, or a row of them, and one word of letters alone is no digest
    let letters = b.iter().filter(|c| c.is_ascii_alphabetic()).count();
    let sure = (1..b.len()).contains(&letters);
    (sure || matches!(hex.holds, Holds::Asn1 | Holds::Cbor)).then_some(hex)
}

/// The base64 in `text`.
fn base64s(text: &str) -> Vec<Found> {
    let b = text.as_bytes();
    let read = |range: Range<usize>| {
        let part = &text[range.clone()];
        // hex that is a part of a word is neither: read again by itself, it would be hex
        let decoded = base64_text(part).filter(|_| hex_bytes(part).is_none())?;
        Some(decoded.found(range))
    };
    let mut found = Vec::new();
    for run in runs(text, |c| is_url_letter(c) || matches!(c, b'+' | b'/')) {
        if run.len() < MIN_BASE64 - 2 {
            continue;
        }
        let padding = b[run.end..]
            .iter()
            .take(2)
            .take_while(|&&c| c == b'=')
            .count();
        let end = run.end + padding;
        // a diff's mark, or an option's dashes
        let signs = b[run.clone()]
            .iter()
            .take_while(|c| matches!(c, b'+' | b'-'))
            .count();
        let all = read(run.start..end)
            .or_else(|| read(run.clone()).filter(|_| padding > 0))
            .or_else(|| read(run.start + signs..end).filter(|_| signs > 0));
        if let Some(all) = all {
            found.push(all);
            continue;
        }
        // a part of a path: one as long as the run is all of it, read above
        let mut from = run.start;
        for part in text[run.clone()]
            .split('/')
            .filter(|part| part.len() < run.len())
        {
            let to = from + part.len();
            let last = to == run.end;
            found.extend(read(from..if last { end } else { to }));
            from = to + 1;
        }
    }
    found
}

/// What `text`, base64, holds, when that shows that it is any.
fn base64_text(text: &str) -> Option<Decoded> {
    // a number or a name in one case decodes to a tag or to rare characters now and then
    let has = |of: fn(&u8) -> bool| text.as_bytes().iter().any(of);
    if text.len() < MIN_BASE64 || !has(u8::is_ascii_uppercase) || !has(u8::is_ascii_lowercase) {
        return None;
    }
    let bytes = base64::decode(text.as_bytes())?;
    Some(Decoded::new(Form::Base64, bytes)).filter(|d| d.holds != Holds::Bytes)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// `{"alg":"HS256","typ":"JWT"}`, `{"sub":"1234567890","name":"Ada"}` and a signature.
    pub(crate) const JWT: &str = "eyJhbGciOiJIUzI1NiIsInR5cCI6IkpXVCJ9.\
        eyJzdWIiOiIxMjM0NTY3ODkwIiwibmFtZSI6IkFkYSJ9.c2ln_bmF0dXJl-";

    /// SEQUENCE { INTEGER 5, OCTET STRING of 12 bytes }, in base64.
    pub(crate) const DER: &str = "MBECAQUEDP///////////////w==";
    const DER_HEX: &str = "3011020105040cffffffffffffffffffffffff";

    /// What is found in `text`: each its form, what it holds and its text.
    fn found(text: &str) -> Vec<(Form, Holds, &str)> {
        (find(text).into_iter())
            .map(|f| (f.form, f.holds, &text[f.range]))
            .collect()
    }

    #[test]
    fn base64_is_told_by_what_it_holds() {
        use Holds::{Asn1, Cbor, Json, Text};
        // {"a": [1, 2], "b": h'ff…'}
        let cbor = "omFhggECYWJI//////////8=";
        for (text, holds) in [
            (DER, Asn1),
            (cbor, Cbor),
            ("eyJhIjoxLCJiIjpbMSwyXX0=", Json),
            ("eyJhIjoxLCJiIjpbMSwyXX0", Json),
            ("c29tZSB3b3JkcywgZW5jb2RlZA==", Text),
            ("SMOpbGxvLCB3w7ZybGQh", Text),
        ] {
            let line = format!("12:00 INFO x=1 body={text}, \"{text}\" done");
            let one = (Form::Base64, holds, text);
            assert_eq!(found(&line), [one, one], "{line}");
        }
        for none in [
            "",
            "aGVsbG8=",
            "a long line of words, none of them base64 at all",
            "getElementsByTagNameNS org/springframework/boot/SpringApplication",
            "/usr/local/share/applications/mimeinfo.cache",
            "AAAAAAAAAAAAAAAAAAAAAA==",
            "ICAgICAgICAgICAgICAg",
            // a tagged string, and text, by chance
            "10384555214134712795 wlan_notification_msm_associated deactivate-order",
            "================================",
        ] {
            assert_eq!(found(none), [], "{none}");
        }
    }

    #[test]
    fn base64_beside_its_own_letters() {
        let text = "c29tZSB3b3JkcywgZW5jb2RlZA==";
        let bare = text.trim_end_matches('=');
        for line in [
            format!("+{text}"),
            format!("GET /v1/items/{text}"),
            format!("GET /v1/items/{text}/next"),
            format!("data:text/plain;base64,{text}"),
        ] {
            assert_eq!(found(&line), [(Form::Base64, Holds::Text, text)], "{line}");
        }
        // a part of a path that isn't the last has no padding to its run
        let line = format!("/v1/items/{bare}/next");
        assert_eq!(found(&line), [(Form::Base64, Holds::Text, bare)]);
        // an item's zeros between slashes are hex digits, but a part of it
        let item = "MBkCAQUEFP////8AAAAAAAAAAAAAAAAA////";
        assert!(hex_bytes("8AAAAAAAAAAAAAAAAA").is_some());
        let line = format!("body=\"{item}\", done");
        assert_eq!(found(&line), [(Form::Base64, Holds::Asn1, item)]);
        // a name that is base64 of text, and its value
        let line = "c29tZSB3b3JkcyBv=1";
        assert_eq!(found(line), [(Form::Base64, Holds::Text, &line[..16])]);
    }

    #[test]
    fn hex_is_a_word_or_a_row_of_bytes() {
        use Holds::{Asn1, Bytes, Text};
        let row = |digits: &str, between: &str| {
            let bytes: Vec<&str> = (0..digits.len())
                .step_by(2)
                .map(|i| &digits[i..i + 2])
                .collect();
            bytes.join(between)
        };
        let digest = "9f86d081884c7d659a2feaa0c55ad015a3bf4f1b2b0b822cd15d6c15b0f00a08";
        for (text, holds) in [
            (digest.to_owned(), Bytes),
            (digest.to_uppercase(), Bytes),
            // a commit's, which reads as a tag of 18 bytes
            ("d75288fde2a0da850cd6834934cd9cba8cefc04d".to_owned(), Bytes),
            (format!("0x{digest}"), Bytes),
            (row(digest, ":"), Bytes),
            (DER_HEX.to_owned(), Asn1),
            (row(DER_HEX, " "), Asn1),
            (format!("0x{}", row(DER_HEX, ", 0x")), Asn1),
            ("48656c6c6f2c20776f726c64".to_owned(), Text),
            // a dump's row, its middle wider
            (
                "30 82 01 0a 02 82 01 01  00 c2 11 ff 00 00 00 01".to_owned(),
                Bytes,
            ),
        ] {
            let line = format!("sha256:{text}, /blobs/{text}/x ({text})");
            let one = (Form::Hex, holds, &*text);
            assert_eq!(found(&line), [one, one, one], "{line}");
        }
        for none in [
            // numbers, and rows of them
            "1234567890123456 4045505560657075",
            "10 20 30 40 50 60 70 80 90",
            "2026-12-22T00:05:54 12:01:33:44:55:66:77:88",
            // too short, odd, a part of a word, a UUID, a MAC address
            "deadbeef",
            "9f86d081884c7d659",
            "x9f86d081884c7d65 9f86d081884c7d65_",
            "550e8400-e29b-41d4-a716-446655440000",
            "de:ad:be:ef:00:01",
            // not as far apart
            "de ad be ef:de ad be ef",
        ] {
            assert_eq!(found(none), [], "{none}");
        }
    }

    #[test]
    fn a_token_is_its_header_and_payload() {
        for line in [
            format!("Authorization: Bearer {JWT}"),
            format!("{{\"token\":\"{JWT}\"}}"),
            format!("/callback/{JWT}?x=1"),
            format!("the token is {JWT}."),
        ] {
            assert_eq!(found(&line), [(Form::Jwt, Holds::Json, JWT)], "{line}");
        }
        let pretty = decode(JWT).unwrap().text().unwrap();
        assert_eq!(
            pretty,
            "{\n  \"alg\": \"HS256\",\n  \"typ\": \"JWT\"\n}\n\n\
             {\n  \"sub\": \"1234567890\",\n  \"name\": \"Ada\"\n}\n"
        );
        // without a signature
        let bare = &JWT[..=JWT.rfind('.').unwrap()];
        assert_eq!(found(bare), [(Form::Jwt, Holds::Json, bare)]);
        // five parts are an encrypted one, whose header alone is read
        let header = &JWT[..JWT.find('.').unwrap()];
        let encrypted = format!("{header}.a2V5.aXY.dGV4dA.dGFn");
        assert_eq!(found(&encrypted), [(Form::Base64, Holds::Json, header)]);
    }

    #[test]
    fn a_block_of_pem() {
        let block = |end: &str| {
            let (a, b) = DER.split_at(16);
            ["-----BEGIN X-----", a, b, "-----END X-----"].join(end)
        };
        for end in ["\n", "\r\n", "\\n", "\\r\\n", " "] {
            let text = block(end);
            let line = format!("cert=\"{text}\" and {text}\n");
            let one = (Form::Pem, Holds::Asn1, &*text);
            assert_eq!(found(&line), [one, one], "{line}");
            assert_eq!(decode(&text).unwrap().bytes, decode(DER_HEX).unwrap().bytes);
        }
        let text = block("\n");
        for none in [
            text.replace("END X", "END Y"),
            text.replace("END X-----", "END X"),
            // a length that isn't what there is
            text.replace("MBEC", "MBAC"),
            // a prefix on each line, as a diff's
            text.replace('\n', "\n>"),
        ] {
            assert!(found(&none).iter().all(|f| f.0 != Form::Pem), "{none}");
        }
        // one that doesn't end doesn't hide the next
        let two = format!("-----BEGIN X-----\n{text}");
        assert_eq!(found(&two), [(Form::Pem, Holds::Asn1, &*text)]);
    }

    /// What is all of a text is found over its lines, and read again as it was.
    #[test]
    fn a_whole_text_over_its_lines() {
        let (a, b) = DER.split_at(12);
        let text = format!("  {a}\n  {b}\n");
        let all = whole(&text).unwrap();
        assert_eq!(
            (all.form, all.holds, all.len),
            (Form::Base64, Holds::Asn1, 19)
        );
        assert_eq!(&text[all.range], text.trim());
        assert_eq!(whole("30 11 02 01\n05 04 0c ff\n").unwrap().form, Form::Hex);
        assert_eq!(whole("some words here, or there"), None);
        assert_eq!(whole(""), None);
        let decoded = decode("eyJhIjoxLCJiIjpbMSwyXX0=").unwrap();
        assert_eq!(
            decoded.text().unwrap(),
            "{\n  \"a\": 1,\n  \"b\": [\n    1,\n    2\n  ]\n}\n"
        );
        assert!(decode(DER).unwrap().text().is_err());
    }

    /// ACT-010: all of a file is a certificate, a key or CBOR, or it isn't.
    #[test]
    fn a_text_that_is_items_alone() {
        let lines = |text: &str, n: usize| {
            let lines: Vec<&str> = (0..text.len())
                .step_by(n)
                .map(|i| &text[i..text.len().min(i + n)])
                .collect();
            lines.join("\n") + "\n"
        };
        // {"a": [1, 2], "b": h'ff…'}, and the DER in PEM in base64
        let cbor = "omFhggECYWJI//////////8=";
        let pem =
            "LS0tLS1CRUdJTiBYLS0tLS0KTUJFQ0FRVUVEUC8vLy8vLy8vLy8vLy8vL3c9PQotLS0tLUVORCBYLS0tLS0K";
        assert_eq!(whole(pem).unwrap().holds, Holds::Pem);
        for text in [
            DER.to_owned(),
            format!("\n  {DER}\r\n"),
            lines(DER, 8),
            lines(DER_HEX, 16),
            lines(DER_HEX, 16).replace('\n', "\r\n"),
            lines(cbor, 10),
            pem.to_owned(),
            lines(pem, 30),
            "30 11 02 01 05 04 0c ff ff ff ff\nff ff ff ff ff ff ff ff\n".to_owned(),
            "30:11:02:01:05:04:0c:ff:ff:ff:ff:ff:ff:ff:ff:ff:ff:ff:ff".to_owned(),
        ] {
            assert!(is_items(&text), "{text:?}");
            // its start says so, wherever that is cut
            let text = text.trim_start();
            for end in 32.min(text.len())..text.len() {
                assert!(may_be_items(&text.as_bytes()[..end]), "{:?}", &text[..end]);
            }
        }
        for none in [
            String::new(),
            "\n\n".to_owned(),
            format!("{DER} and more"),
            format!("cert: {DER}"),
            format!("{DER}\n{DER}\n"),
            // cut
            DER[..20].to_owned(),
            // text, JSON and a digest
            "c29tZSB3b3JkcywgZW5jb2RlZA==".to_owned(),
            "eyJhIjoxLCJiIjpbMSwyXX0=".to_owned(),
            "9f86d081884c7d659a2feaa0c55ad015a3bf4f1b2b0b822cd15d6c15b0f00a08".to_owned(),
            JWT.to_owned(),
            "30\n31\n32\n33\n34\n35\n36\n37\n38\n39\n".to_owned(),
        ] {
            assert!(!is_items(&none), "{none:?}");
        }
        // one that reads as CBOR of three items, and its length says what it is
        let digest = format!("82{}{}", "01", "51".to_owned() + &"7a".repeat(17));
        assert_eq!(whole(&digest).unwrap().holds, Holds::Cbor, "{digest}");
        assert!(!is_items(&digest));
        // most text needn't be read whole to tell
        for text in [
            "fn main() {}\n",
            "Some words, in a note.\n",
            "2026-12-22 10:00:00 INFO line\n2026-12-22 10:00:01 INFO line\n",
            "one\nthree\ntwo\nfour\n",
        ] {
            assert!(!may_be_items(text.as_bytes()), "{text:?}");
        }
    }

    /// Long texts of what nearly is any of them are read in time to their length.
    #[test]
    fn hostile_text_is_quick() {
        // scaled to the build: CI's runners take over 20 s for all of it unoptimized
        let size = if cfg!(debug_assertions) {
            512 << 10
        } else {
            4 << 20
        };
        let start = std::time::Instant::now();
        for part in [
            BEGIN,
            "-----BEGIN X-----",
            "-----BEGIN X----------END X",
            "eyJ.",
            "eyJhbGciOiJub25lIn0.",
            "de ",
            "de:ad ",
            "0x",
            "/",
            "+",
            "A",
            "AAAAAAAAAAAAAAAA/",
            "c29tZSB3b3Jkcywg ",
            "9f86d081884c7d65 ",
        ] {
            let text = part.repeat(size / part.len());
            for found in find(&text) {
                assert!(found.range.end <= text.len());
            }
        }
        // a cost that is one shape's times another's: a long run, then many parts of it
        for (long, part) in [("A", "/"), ("A", "+/"), ("9f", " 9f"), ("eyJ", ".")] {
            let half = |part: &str| part.repeat(size / 2 / part.len());
            for text in [half(long) + &half(part), half(part) + &half(long)] {
                for found in find(&text) {
                    assert!(found.range.end <= text.len());
                }
            }
        }
        assert!(start.elapsed().as_secs() < 20, "{:?}", start.elapsed());
    }
}
