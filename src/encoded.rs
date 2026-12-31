//! Bytes written as text, found in text (ACT-007): base64, hex, PEM and JSON web tokens, in a log's
//! line, a JSON string or a selection, and what they hold.
//!
//! What a text decodes to decides whether it is encoded: a run of base64's letters is as often a long
//! name, so it's one only when it holds a whole DER or CBOR item, a whole image (ACT-040), JSON or text.
//! Hex needs no such proof, being bytes whatever they are (a digest), unless it may be a number.
//!
//! In a JSON string or a URL some of it is written with escapes (`escape`): a `\n` where base64's lines end,
//! `\/` or `%2B` for a letter. Base64 and PEM are read over them, and any other value starts after one.
//!
//! Text written with escapes, a string with line ends in it or what a URL has percent-encoded, is found
//! apart from those ([`texts`]), as it may have some of them in it.
//!
//! Bytes that are compressed are inflated, and hold what comes out (`packed`, ACT-034), those in base64 twice
//! over too.
//!
//! [`find`], [`whole`] and [`body`] find them, and [`decode`] reads a found one again: a document made of one
//! (`source`) keeps its place alone, not what it was taken for. A file or stdin that is nothing else shows
//! as what it holds (ACT-010): [`may_be_items`] tells by its start, [`is_items`] by all of it.

use std::borrow::Cow;
use std::ops::Range;

use ada_tlv::cbor::Head;
use ada_tlv::{Format, What, base64, hex, pem, without_bom};
use memchr::memmem;

use crate::{filetype, images, json, stdin, xml};

pub(crate) mod packed;
mod texts;

pub use packed::{Packed, Room};
pub use texts::texts;

/// The fewest letters of base64 that are looked at.
const MIN_BASE64: usize = 16;

/// The fewest letters in a line of base64 that goes on after a written `\n`: shorter ones are values, a line
/// each. Encoders write 60, 64 or 76.
const MIN_LINE: usize = 32;

/// The most places in a word that a value is tried from, a name before it: each reads the rest of the word.
const MAX_JOINS: usize = 8;

/// The fewest bytes of base64 after a name that are text when it isn't all ASCII.
const MIN_NAMED_TEXT: usize = 16;

/// The fewest bytes that are Latin-1, which any from `A0` on may be: 16 random ones are once in 35,000.
const MIN_LATIN: usize = 16;

/// The fewest bytes of hex.
const MIN_HEX: usize = 8;

/// The fewest in one word that are shown as the text they hold: of random ids, one in 560 of 8 bytes holds
/// some, one in 13,000 of 12.
const MIN_HEX_TEXT: usize = 12;

/// How the bytes are written.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Form {
    /// In either alphabet.
    Base64,
    /// Digits in one word, or bytes apart: `de ad`, `dead beef`, `de:ad`, `de-ad`, `0xde, 0xad`, `\xde\xad`; or
    /// those of a literal that aren't printable: `b'0\x11'`.
    Hex,
    /// A block of DER, as it is or as a JSON string has it, its lines' ends and some letters escaped.
    Pem,
    /// A JSON web token: its header, its payload and its signature, a `.` between them.
    Jwt,
    /// A JSON string of several lines, their ends escaped (ACT-033).
    String,
    /// A part of a URL, or a form's fields, some of its bytes `%XX` (ACT-035).
    Percent,
}

impl Form {
    pub fn name(self) -> &'static str {
        match self {
            Form::Base64 => "base64",
            Form::Hex => "hex",
            Form::Pem => "PEM",
            Form::Jwt => "JWT",
            Form::String => "string",
            Form::Percent => "percent-encoded text",
        }
    }
}

/// What the bytes are.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Holds {
    Asn1,
    Cbor,
    /// A PNG, JPEG or GIF, by its extension.
    Image(&'static str),
    /// Text that is PEM of DER, as a Kubernetes secret has a certificate.
    Pem,
    Json,
    /// One element, whatever is in it (ACT-037).
    Xml,
    Text,
    /// Parameters, of a URL's query or a form: only percent-encoded text does.
    Query,
    /// Nothing that is told.
    Bytes,
}

impl Holds {
    fn of(bytes: &[u8]) -> Holds {
        match Format::detect(bytes) {
            Some(Format::Asn1) => return Holds::Asn1,
            // a tag or an array of one string is what one digest in 2,500 reads as
            Some(cbor @ Format::Cbor) if cbor.read(bytes).items.len() > 2 => return Holds::Cbor,
            _ => {}
        }
        if let Some(ext) = images::whole_ext(bytes) {
            return Holds::Image(ext);
        }
        match text_of(bytes) {
            Some(text) if json::is_value(&text) => Holds::Json,
            // its view has no byte order mark
            Some(text) if xml::is_value(text.strip_prefix(BOM).unwrap_or(&text)) => Holds::Xml,
            Some(_) if is_pem(bytes) => Holds::Pem,
            Some(_) => Holds::Text,
            None => Holds::Bytes,
        }
    }

    /// What it is called; nothing for bytes that aren't told.
    pub fn name(self) -> &'static str {
        match self {
            Holds::Asn1 => "ASN.1",
            Holds::Cbor => "CBOR",
            Holds::Image(ext) => filetype::image_name(ext),
            Holds::Pem => "PEM",
            Holds::Json => "JSON",
            Holds::Xml => "XML",
            Holds::Text => "text",
            Holds::Query => "query",
            Holds::Bytes => "",
        }
    }

    /// What `ada-hex` is told to read the bytes as.
    pub fn format(self) -> &'static str {
        match self {
            // which reads PEM too
            Holds::Asn1 | Holds::Pem => "asn1",
            Holds::Cbor => "cbor",
            Holds::Image(_)
            | Holds::Json
            | Holds::Xml
            | Holds::Text
            | Holds::Query
            | Holds::Bytes => "hex",
        }
    }
}

/// The text that `bytes` write, in UTF-8, UTF-16 or Latin-1, without a terminal's colors. None of blanks alone, or
/// with a control character other than those that end a line, or a page after one.
fn text_of(bytes: &[u8]) -> Option<Cow<'_, str>> {
    let nul = memchr::memchr(0, bytes).is_some();
    let text = match std::str::from_utf8(bytes) {
        Ok(text) if !nul => Cow::Borrowed(text),
        _ => Cow::Owned(utf16(bytes, nul).or_else(|| latin1(bytes))?),
    };
    let is_control = |(i, c): (usize, char)| match c {
        '\n' | '\r' | '\t' => false,
        // elsewhere it is as often the tag of a string of DER, cut from its item
        '\x0c' => !text[..i].ends_with('\n'),
        '\x1b' => !is_color(&text.as_bytes()[i + 1..]),
        c => c.is_control(),
    };
    if text.char_indices().any(is_control) {
        return None;
    }
    let text = match text {
        Cow::Borrowed(text) => stdin::strip(text),
        Cow::Owned(text) => Cow::Owned(stdin::strip(&text).into_owned()),
    };
    (!text.trim().is_empty()).then_some(text)
}

/// Whether an escape that goes on with `b` is a color's, or erases the rest of a line, as `grep` does after one.
fn is_color(b: &[u8]) -> bool {
    let Some(b) = b.strip_prefix(b"[") else {
        return false;
    };
    let end = b.iter().find(|c| !matches!(c, b'0'..=b';'));
    matches!(end, Some(b'm' | b'K'))
}

/// The text of `bytes`, UTF-16: with a byte order mark, or as `powershell -enc` takes it, the lower byte first and
/// three quarters of it Latin or more, whose upper bytes are each a `nul`: half is what a table of glyphs has.
fn utf16(bytes: &[u8], nul: bool) -> Option<String> {
    let (rest, unit): (_, fn([u8; 2]) -> u16) = match bytes {
        [0xff, 0xfe, rest @ ..] => (rest, u16::from_le_bytes),
        [0xfe, 0xff, rest @ ..] => (rest, u16::from_be_bytes),
        _ if nul => (bytes, u16::from_le_bytes),
        _ => return None,
    };
    let (units, []) = rest.as_chunks::<2>() else {
        return None;
    };
    let marked = rest.len() < bytes.len();
    let latin = units.iter().filter(|b| b[1] == 0);
    if !marked && latin.count() * 4 < units.len() * 3 {
        return None;
    }
    let units = units.iter().map(|&b| unit(b));
    let text: String = char::decode_utf16(units).collect::<Result<_, _>>().ok()?;
    // bytes that count down from `ff`, or are mostly `ff`, start as a mark does
    let is_none = |c| matches!(c, '\u{e000}'..='\u{f8ff}' | '\u{fff0}'..='\u{ffff}');
    (!text.contains(is_none)).then_some(text)
}

/// The text of `bytes`, Latin-1: ASCII, but for one in eight at most. One at either end is as often a length, or a
/// part of a character of UTF-8 that is cut there.
fn latin1(bytes: &[u8]) -> Option<String> {
    let others = bytes.iter().filter(|b| !b.is_ascii()).count();
    let whole = bytes.first()?.is_ascii() && bytes.last()?.is_ascii();
    let is_text = whole && bytes.len() >= MIN_LATIN && others * 8 <= bytes.len();
    // those from `80` to `9F` are control characters
    is_text.then(|| bytes.iter().map(|&b| char::from(b)).collect())
}

/// Encoded bytes found in a text.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Found {
    /// Where in the text.
    pub range: Range<usize>,
    pub form: Form,
    pub holds: Holds,
    /// How those bytes are compressed in the ones written.
    pub packed: Option<Packed>,
    /// Whether those are in base64 twice over.
    pub twice: bool,
    /// How many bytes it holds, inflated; a token's, its header's and its payload's.
    pub len: usize,
}

impl Found {
    /// Whether what it holds is known: a checksum says so of what was compressed, whatever it is.
    pub fn is_told(&self) -> bool {
        self.holds != Holds::Bytes || self.packed.is_some()
    }

    /// Whether it is text as written, which a part of a value or a name may read as too.
    fn is_plain_text(&self) -> bool {
        self.holds == Holds::Text && self.packed.is_none()
    }
}

/// A text decoded.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Decoded {
    pub form: Form,
    pub holds: Holds,
    /// How `bytes` were compressed in the ones written.
    pub packed: Option<Packed>,
    /// Whether those are in base64 twice over, as a Kubernetes secret has Helm's release: only of gzip or zlib.
    pub twice: bool,
    /// A token's are its header's and its payload's, a line each.
    pub bytes: Vec<u8>,
    /// The parameters of a query, decoded: a name each, and most often a value.
    params: Vec<(String, Option<String>)>,
}

impl Decoded {
    /// `bytes`, which `form` writes, or what is compressed in them.
    fn new(form: Form, bytes: Vec<u8>, room: &Room) -> Decoded {
        let decoded = Decoded {
            form,
            holds: Holds::of(&bytes),
            packed: None,
            twice: false,
            bytes,
            params: Vec::new(),
        };
        let inflated = match decoded.holds {
            Holds::Bytes => packed::inflate(&decoded.bytes, room),
            _ => None,
        };
        match inflated {
            Some((packed, bytes)) => decoded.inflated(packed, bytes),
            None => decoded,
        }
    }

    /// It with `bytes`, which were compressed in its own.
    fn inflated(self, packed: Packed, bytes: Vec<u8>) -> Decoded {
        Decoded {
            holds: Holds::of(&bytes),
            packed: Some(packed),
            bytes,
            ..self
        }
    }

    fn found(&self, range: Range<usize>) -> Found {
        Found {
            range,
            form: self.form,
            holds: self.holds,
            packed: self.packed,
            twice: self.twice,
            len: self.bytes.len(),
        }
    }

    /// Whether what it holds shows that a part of a word is a value. The last word of a name may be CBOR by
    /// chance, `epoxy_glBeginConditionalRenderNV`, or a few rare characters, `XKB_KEY_XF86Numeric9`.
    fn is_sure(&self) -> bool {
        // but for what a byte string holds, which is as often chance; a COSE message has one beside it
        let has_map = |bytes| {
            let mut read = 0;
            Format::Cbor.read(bytes).items.iter().any(|item| {
                let within = item.start < read;
                if !within && matches!(item.what, What::Cbor(Head::Bytes(_))) {
                    read = item.end();
                }
                !within && matches!(item.what, What::Cbor(Head::Map(_)))
            })
        };
        match self.holds {
            _ if self.packed.is_some() => true,
            Holds::Cbor => has_map(&self.bytes),
            Holds::Text => self.bytes.len() >= MIN_NAMED_TEXT || self.bytes.is_ascii(),
            Holds::Asn1 | Holds::Image(_) | Holds::Pem | Holds::Json | Holds::Xml => true,
            Holds::Query | Holds::Bytes => false,
        }
    }

    /// The text it holds as it is, but for a terminal's colors; none of bytes that aren't text.
    pub fn text(&self) -> Option<Cow<'_, str>> {
        match self.form {
            // which its JSON is, whatever its strings have in them
            Form::Jwt => std::str::from_utf8(&self.bytes).ok().map(Cow::Borrowed),
            // a document's, so without a byte order mark (PAR-029)
            _ => text_of(ada_tlv::without_bom(&self.bytes)),
        }
    }

    /// The text it holds, JSON and XML pretty-printed, and a query a parameter a line.
    pub fn pretty(&self) -> Result<String, json::Error> {
        let text = self.text().ok_or(json::Error::NotJson)?;
        match (self.form, self.holds) {
            (Form::Jwt, _) => {
                let (header, payload) = text.split_once('\n').ok_or(json::Error::NotJson)?;
                Ok(json::pretty(header)? + "\n" + &json::pretty(payload)?)
            }
            (_, Holds::Json) => json::pretty(&text),
            (_, Holds::Xml) => xml::pretty(&text),
            (_, Holds::Query) => texts::pretty(&self.params),
            _ => Ok(text.into_owned()),
        }
    }
}

/// What `text`, all of it but the blanks around it, holds encoded.
pub fn decode(text: &str) -> Option<Decoded> {
    // the blanks the decoders pass over, `ada-hex`'s too: a file is handed to it as it is
    let (text, room) = (text.trim_ascii(), &Room::default());
    pem_block(text)
        .or_else(|| token(text))
        .or_else(|| {
            literal(text, 0, room)
                .filter(|(_, end)| *end == text.len())
                .map(|(d, _)| d)
        })
        .or_else(|| hex_bytes(text, room))
        .or_else(|| base64_text(text, room))
        .or_else(|| texts::decode(text, room))
}

/// All of `text`, as [`decode`] reads it: base64 or hex over several lines is known by nothing else.
pub fn whole(text: &str) -> Option<Found> {
    let start = text.len() - text.trim_ascii_start().len();
    let decoded = decode(text)?;
    Some(decoded.found(start..start + text.trim_ascii().len()))
}

/// [`whole`], or all of `text` but its first line, its last or both, where those are no base64: the key of a value
/// under it, `ca: |`, or the quotes around one.
pub fn body(text: &str) -> Option<Found> {
    whole(text).or_else(|| {
        let (first, last) = (text.find('\n')?, text.trim_ascii_end().rfind('\n')?);
        let is_other = |line: &str| {
            let line = line.trim_ascii().as_bytes();
            // YAML's `---` is all letters
            let sign = !line.is_empty() && !line.iter().any(u8::is_ascii_alphanumeric);
            sign || line.iter().any(|&c| letter(&[c], 0).is_none())
        };
        let from = is_other(&text[..first]).then_some(first + 1);
        let to = is_other(&text[last..]).then_some(last);
        let parts = [
            from.map(|from| from..text.len()),
            to.map(|to| 0..to),
            from.zip(to).map(|(from, to)| from..to),
        ];
        parts.into_iter().flatten().find_map(|part| {
            let mut found = whole(text.get(part.clone())?)?;
            found.range = part.start + found.range.start..part.start + found.range.end;
            Some(found)
        })
    })
}

/// The lengths of digests, in bytes: MD5's, SHA-1's and SHA-2's.
const DIGESTS: [usize; 6] = [16, 20, 28, 32, 48, 64];

/// Whether `text`, all of a file, is DER, CBOR or PEM in base64 or hex, and nothing else.
pub fn is_items(text: &str) -> bool {
    let text = text.strip_prefix(BOM).unwrap_or(text);
    may_be_items(text.as_bytes())
        // past the start too: `ada-hex` reads no escapes but hex's `\x`
        && memchr::memchr2(b'\\', b'%', text.as_bytes()).is_none()
        && whole(text).is_some_and(|found| match found.holds {
            Holds::Asn1 | Holds::Pem => true,
            // one digest in 7,500 reads as CBOR, and a file of one is common
            Holds::Cbor => !DIGESTS.contains(&found.len),
            Holds::Image(_)
            | Holds::Json
            | Holds::Xml
            | Holds::Text
            | Holds::Query
            | Holds::Bytes => false,
        })
}

/// Whether a file that starts with `start` may be what [`is_items`] tells: base64's letters or hex, in
/// lines as long as each other but the last, whose first bytes start an item. Most text is told apart
/// by its first few words.
pub fn may_be_items(start: &[u8]) -> bool {
    let start = without_bom(&start[..start.len().min(8 << 10)]).trim_ascii_start();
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

/// Whether `text` has DER in a whole block of PEM on lines of its own, as `ada-hex` reads them: not one in a
/// line, which [`find`] finds too.
pub fn has_pem(text: &[u8]) -> bool {
    pem::blocks(text).iter().any(is_whole)
}

/// Whether `block` is one item of DER, and nothing is wrong with it.
fn is_whole(block: &pem::Block) -> bool {
    let whole = block.broken.is_none() && !block.encrypted;
    whole && Format::detect(&block.bytes) == Some(Format::Asn1)
}

/// Whether a line of `text` begins a block of PEM that may be DER.
pub fn begins_pem(text: &[u8]) -> bool {
    memmem::find_iter(text, BEGIN.as_bytes()).any(|at| {
        let before = text[..at].strip_suffix(BOM.as_bytes());
        let line = matches!(
            before.unwrap_or(&text[..at]).last(),
            None | Some(b'\n' | b'\r')
        );
        line && pem::starts_der(&text[at..])
    })
}

/// The encoded bytes in `text`, in order and none in another, those over several lines of it only as
/// PEM. What is compressed is found while there is `room` for it.
pub fn find(text: &str, room: &Room) -> Vec<Found> {
    if text.len() < MIN_BASE64 {
        return Vec::new();
    }
    // the surer first, which what overlaps them gives way to: a token's parts are base64, and so
    // is a digest. But a whole item or JSON is surer than the hex in it, which its zeros may be:
    // `/8AAAAAAAAAAAAAAA/`
    let (texts, items): (Vec<_>, Vec<_>) =
        (base64s(text, room).into_iter()).partition(Found::is_plain_text);
    // and a literal that is one itself hides what is in it, which its view has, but any other doesn't
    let (mut found, literals): (Vec<_>, Vec<_>) =
        (literals(text, room).into_iter()).partition(|found| {
            let item = matches!(
                found.holds,
                Holds::Asn1 | Holds::Cbor | Holds::Image(_) | Holds::Json | Holds::Xml
            );
            item || found.packed.is_some()
        });
    let blocks = pem_blocks(text).collect();
    let hexes = hexes(text, room);
    for more in [blocks, tokens(text), items, literals, hexes, texts] {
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

/// The mark a text may start with.
const BOM: &str = "\u{feff}";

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
    let body = unquoted(body);
    let body = unescaped(&body);
    let blocks = pem::blocks(format!("{begin}\n{body}\n{end}").as_bytes());
    let [block] = <[pem::Block; 1]>::try_from(blocks).ok()?;
    // not an OpenSSH key, a PGP message or an encrypted one
    is_whole(&block).then(|| Decoded {
        form: Form::Pem,
        holds: Holds::Asn1,
        packed: None,
        twice: false,
        bytes: block.bytes,
        params: Vec::new(),
    })
}

/// `body`, a block's lines, without what a program's source writes around them, a string a line: `"…\n"`,
/// `'…' +`, or a `\` at a line's end.
fn unquoted(body: &str) -> Cow<'_, str> {
    let b = body.as_bytes();
    if memchr::memchr(b'\n', b).is_none() || memchr::memchr3(b'"', b'\'', b'\\', b).is_none() {
        return Cow::Borrowed(body);
    }
    let quotes = ['"', '\''];
    let mut out = String::with_capacity(body.len() + 1);
    let mut lines = body.split('\n').enumerate().peekable();
    while let Some((i, line)) = lines.next() {
        let mut line = line.trim_ascii();
        // what joins two strings goes with a quote alone: a `+` is a letter. The first line has the end of
        // one, after the label, and the last the start of one
        if lines.peek().is_some() {
            line = line.strip_suffix('\\').unwrap_or(line).trim_ascii_end();
            let end = line.strip_suffix(['+', ',', '.']).unwrap_or(line);
            line = end.trim_ascii_end().strip_suffix(quotes).unwrap_or(line);
        }
        if i > 0 {
            let start = line.strip_prefix(['+', '.']).unwrap_or(line);
            let start = start.trim_ascii_start().strip_prefix(quotes);
            line = start.unwrap_or(line);
        }
        out.push_str(line);
        out.push('\n');
    }
    Cow::Owned(out)
}

/// What an escape writes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Escape {
    /// A line's end, or half of one.
    Break,
    /// `+`, `/` or `=`: what base64 has beside letters and digits.
    Letter(u8),
    Other,
}

/// The most backslashes read as one escape's: `\n` in JSON in a string is `\\n`, in one more `\\\\n`.
const MAX_BACKSLASHES: usize = 4;

/// The escape that starts at `b[at]`, as JSON's strings and URLs write them, and where it ends: `\n`,
/// `\/`, `%2B`.
fn escape(b: &[u8], at: usize) -> Option<(Escape, usize)> {
    let code = |start: usize, digits: usize| {
        let mut digits = b.get(start..start + digits)?.iter();
        let code = digits.try_fold(0, |n, &c| Some(n << 4 | char::from(c).to_digit(16)?))?;
        Some(match code {
            0x0a | 0x0d => Escape::Break,
            0x2b | 0x2f | 0x3d => Escape::Letter(code as u8),
            _ => Escape::Other,
        })
    };
    if b.get(at) == Some(&b'%') {
        return Some((code(at + 1, 2)?, at + 3));
    }
    let backslashes = b.get(at..)?.iter().take(MAX_BACKSLASHES + 1);
    let backslashes = backslashes.take_while(|&&c| c == b'\\').count();
    if !(1..=MAX_BACKSLASHES).contains(&backslashes) {
        return None;
    }
    let at = at + backslashes;
    match b.get(at)? {
        b'n' | b'r' => Some((Escape::Break, at + 1)),
        b't' => Some((Escape::Other, at + 1)),
        b'/' => Some((Escape::Letter(b'/'), at + 1)),
        b'u' => Some((code(at + 1, 4)?, at + 5)),
        _ => None,
    }
}

/// `text`, base64, with the line ends and the letters that are written escaped in it.
fn unescaped(text: &str) -> Cow<'_, str> {
    let b = text.as_bytes();
    let next = |from: usize| Some(from + memchr::memchr2(b'\\', b'%', &b[from..])?);
    let Some(mut at) = next(0) else {
        return Cow::Borrowed(text);
    };
    let (mut out, mut from) = (String::with_capacity(text.len()), 0);
    loop {
        let (c, end) = match escape(b, at) {
            Some((Escape::Break, end)) => (Some('\n'), end),
            Some((Escape::Letter(c), end)) => (Some(char::from(c)), end),
            // no base64: left as it is
            _ => (None, at + 1),
        };
        if let Some(c) = c {
            out.push_str(&text[from..at]);
            out.push(c);
            from = end;
        }
        match next(end) {
            Some(i) => at = i,
            None => break,
        }
    }
    out.push_str(&text[from..]);
    Cow::Owned(out)
}

/// The runs of `text` whose bytes are all `of`. An escape before one is no part of it, though its letters
/// look so: `\n9f86d081`.
fn runs(text: &str, of: impl Fn(u8) -> bool) -> impl Iterator<Item = Range<usize>> {
    let (b, mut at) = (text.as_bytes(), 0);
    std::iter::from_fn(move || {
        loop {
            let mut start = at + b.get(at..)?.iter().position(|&c| of(c))?;
            if let Some(before) = start.checked_sub(1)
                && matches!(b[before], b'\\' | b'%')
                && let Some((_, end)) = escape(b, before)
            {
                start = end;
            }
            at = start + b[start..].iter().take_while(|&&c| of(c)).count();
            if at > start {
                return Some(start..at);
            }
        }
    })
}

/// Whether `c` is a word's, which hex digits beside it are a part of. ASCII's alone: `“`, `→` and `—` are no
/// letters, and Chinese and Japanese have no blanks between words.
pub(crate) fn is_word(c: u8) -> bool {
    c.is_ascii_alphanumeric() || c == b'_'
}

/// The words of `text`.
pub(crate) fn words(text: &str) -> impl Iterator<Item = Range<usize>> {
    runs(text, is_word)
}

fn is_url_letter(c: u8) -> bool {
    c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_')
}

/// Where in `range` of `b` a value may start that a name is stuck to, `key_` or `my-key-`: after its `-` and
/// `_`, up to the first byte that no name has. What is looked for starts with neither.
fn joins(b: &[u8], range: Range<usize>) -> impl Iterator<Item = usize> {
    let is_join = |c: u8| matches!(c, b'-' | b'_');
    let name = range.start..range.end.min(b.len());
    name.take_while(|&i| is_url_letter(b[i]))
        .filter(move |&i| is_join(b[i]) && b.get(i + 1).is_some_and(|&c| !is_join(c)))
        .map(|i| i + 1)
}

/// The tokens in `text`, whatever a dot, a `-` or a `_` joins to them: `jwt.…`, `key_…`, `….`. One of five
/// parts is encrypted, its payload not to be read.
fn tokens(text: &str) -> Vec<Found> {
    let b = text.as_bytes();
    let mut found = Vec::new();
    for run in runs(text, |c| is_url_letter(c) || c == b'.') {
        let part = |at: usize| at + memchr::memchr(b'.', &b[at..run.end]).unwrap_or(run.end - at);
        let mut at = run.start;
        while at < run.end {
            let header = at..part(at);
            at = header.end + 1;
            // most words have no dot
            if at >= run.end {
                break;
            }
            let mut starts = std::iter::once(header.start)
                .chain(joins(b, header.clone()))
                .filter(|&start| begins_token(&text[start..header.end]))
                .take(MAX_JOINS)
                .peekable();
            if starts.peek().is_none() {
                continue;
            }
            let payload = part(at);
            if payload == run.end {
                break;
            }
            // one without a signature ends with a dot
            let end = part(payload + 1);
            let token = starts.find_map(|start| Some(token(&text[start..end])?.found(start..end)));
            if let Some(token) = token {
                found.push(token);
                at = end + 1;
            }
        }
    }
    found
}

/// Whether `text` starts as a token's header does: `{"`, or a brace and a blank.
fn begins_token(text: &str) -> bool {
    text.starts_with("ey") || text.starts_with("ew")
}

/// The header and the payload of `text`, a token.
fn token(text: &str) -> Option<Decoded> {
    if !begins_token(text) {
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
        packed: None,
        twice: false,
        bytes: format!("{header}\n{}", object(payload)?).into_bytes(),
        params: Vec::new(),
    })
}

/// The literals of bytes in `text`.
fn literals(text: &str, room: &Room) -> Vec<Found> {
    let b = text.as_bytes();
    let (mut found, mut from) = (Vec::new(), 0);
    // each is read to the next quote like its own, where another may start
    for quote in memchr::memchr2_iter(b'\'', b'"', b) {
        let Some(at) = quote.checked_sub(1).filter(|&at| at >= from) else {
            continue;
        };
        // `rb'…'` has no escapes
        let is_start = b[at] == b'b' && (at == 0 || !is_word(b[at - 1]) && b[at - 1] != b'\\');
        if is_start && let Some((decoded, end)) = literal(text, at, room) {
            found.push(decoded.found(at..end));
            from = end;
        }
    }
    found
}

/// The bytes of the literal at `at` of `text`, as Python prints them and Rust writes them, and where it ends:
/// `b'0\x11\x02'`, whose printable ones are themselves. One without any `\x` is a text to read as it is.
fn literal(text: &str, at: usize, room: &Room) -> Option<(Decoded, usize)> {
    let b = text.as_bytes();
    let (b'b', quote @ (b'\'' | b'"')) = (*b.get(at)?, *b.get(at + 1)?) else {
        return None;
    };
    // in a JSON string each backslash is two
    let (bytes, end) = [false, true]
        .into_iter()
        .find_map(|in_json| literal_bytes(b, at + 2, quote, in_json))?;
    (bytes.len() >= MIN_HEX).then(|| (Decoded::new(Form::Hex, bytes, room), end))
}

/// The bytes written from `at` of `b` to the next `quote`, with a `\x` among them, and past that quote.
fn literal_bytes(b: &[u8], mut at: usize, quote: u8, in_json: bool) -> Option<(Vec<u8>, usize)> {
    let (mut bytes, mut has_hex) = (Vec::new(), false);
    loop {
        let c = *b.get(at)?;
        at += 1;
        match c {
            _ if c == quote => return has_hex.then_some((bytes, at)),
            b'\\' if in_json && b.get(at) == Some(&b'"') => {
                bytes.push(b'"');
                at += 1;
                continue;
            }
            b'\\' => {}
            // the JSON string's end
            b'"' if in_json => return None,
            b' '..=b'~' => {
                bytes.push(c);
                continue;
            }
            _ => return None,
        }
        // past a backslash of JSON's
        let next = |at: &mut usize| {
            let is_one = !in_json || b.get(*at) == Some(&b'\\');
            *at += usize::from(in_json);
            is_one.then_some(())
        };
        next(&mut at)?;
        let c = *b.get(at)?;
        at += 1;
        bytes.push(match c {
            b'x' => {
                let digit = |i: usize| char::from(*b.get(i)?).to_digit(16);
                let byte = digit(at)? << 4 | digit(at + 1)?;
                at += 2;
                has_hex = true;
                byte as u8
            }
            b'n' => b'\n',
            b'r' => b'\r',
            b't' => b'\t',
            b'0' => 0,
            b'\\' => {
                next(&mut at)?;
                b'\\'
            }
            b'\'' | b'"' => c,
            _ => return None,
        });
    }
}

/// The hex in `text`: words of digits, and rows of bytes.
fn hexes(text: &str, room: &Room) -> Vec<Found> {
    let mut words = words(text).peekable();
    let (mut found, mut back) = (Vec::new(), None);
    while let Some(word) = back.take().or_else(|| words.next()) {
        // most words
        if word.len() < 2 * MIN_HEX && Unit::of(&text.as_bytes()[word.clone()]) == Unit::Alone {
            continue;
        }
        let mut row = Row::new(text.as_bytes(), word);
        while words.next_if(|next| row.takes(next)).is_some() {}
        if let Some(hex) = row.found(text, room) {
            found.push(hex);
        } else if row.count > 1 {
            // the first of the next row, which its blank joined to this one: `22 1D:5A`
            back = Some(row.last);
        }
    }
    found
}

/// What a word of a row writes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Unit {
    /// `de` or `0xde`.
    Byte,
    /// `dead`, as `xxd` and `tcpdump` have them.
    Two,
    /// `\xde`.
    Escaped,
    /// All there is, or no hex.
    Alone,
}

impl Unit {
    fn of(word: &[u8]) -> Unit {
        let hex = |digits: &[u8]| digits.iter().all(u8::is_ascii_hexdigit);
        match word {
            [b'0', b'x' | b'X', digits @ ..] if digits.len() == 2 && hex(digits) => Unit::Byte,
            [b'x', digits @ ..] if digits.len() == 2 && hex(digits) => Unit::Escaped,
            digits if digits.len() == 2 && hex(digits) => Unit::Byte,
            digits if digits.len() == 4 && hex(digits) => Unit::Two,
            _ => Unit::Alone,
        }
    }
}

/// Words of hex, each as far from the next as the first two are.
struct Row<'a> {
    b: &'a [u8],
    unit: Unit,
    /// Where it starts: at its first word, or at the backslashes before that.
    start: usize,
    first: Range<usize>,
    last: Range<usize>,
    count: usize,
    /// Where the second word starts.
    second: usize,
    /// Where the last but one ends.
    before: usize,
    /// What the first two words have between them, a comma's blank aside.
    apart: Option<u8>,
    /// Whether a dump's middle, wider than the rest, has been.
    middle: bool,
    /// Whether nothing goes on after its last word, half as long as the others.
    ended: bool,
}

impl<'a> Row<'a> {
    fn new(b: &'a [u8], word: Range<usize>) -> Row<'a> {
        let mut start = word.start;
        if b[start] == b'x' {
            let before = b[..start].iter().rev().take(MAX_BACKSLASHES + 1);
            let backslashes = before.take_while(|&&c| c == b'\\').count();
            if backslashes <= MAX_BACKSLASHES {
                start -= backslashes;
            }
        }
        Row {
            b,
            unit: Unit::of(&b[word.clone()]),
            start,
            first: word.clone(),
            second: word.end,
            before: word.end,
            last: word,
            count: 1,
            apart: None,
            middle: false,
            ended: false,
        }
    }

    /// Whether `next`, the word after the last, is of the row, which it then is the last of.
    fn takes(&mut self, next: &Range<usize>) -> bool {
        let word = &self.b[next.clone()];
        let (unit, between) = (Unit::of(word), &self.b[self.last.end..next.start]);
        let takes = !self.ended
            && match (self.unit, unit) {
                (Unit::Byte, Unit::Byte) => self.is_apart(between, next.end),
                (Unit::Two, Unit::Two) => between == b" ",
                (Unit::Two, Unit::Byte) => {
                    self.ended = word.len() == 2 && between == b" ";
                    self.ended
                }
                (Unit::Escaped, Unit::Escaped) => {
                    between.len() == self.first.start - self.start
                        && between.iter().all(|&c| c == b'\\')
                }
                _ => false,
            };
        if takes {
            self.apart.get_or_insert(between[0]);
            if self.count == 1 {
                self.second = next.start;
            }
            self.before = self.last.end;
            self.last = next.clone();
            self.count += 1;
        }
        takes
    }

    /// Whether `between` keeps a byte that ends at `end` as far from the last as the others are.
    fn is_apart(&mut self, between: &[u8], end: usize) -> bool {
        let apart = match between {
            b" " | b":" | b"," | b"-" => between[0],
            b", " => b',',
            b"  " => 0,
            _ => return false,
        };
        if self.apart.is_none_or(|a| a == apart) && apart != 0 {
            // the first of a closer row, after enough bytes without it: `… 80 90 1D:5A`
            let closer = matches!(self.b.get(end..end + 3), Some([b':' | b'-' | b',', after @ ..])
                if after.iter().all(u8::is_ascii_hexdigit));
            return apart != b' ' || self.count < MIN_HEX || !closer;
        }
        // a dump's middle, or the blanks before its text, `ab.c`: OpenSSL's middle is a `-`
        let middle = match between {
            b"  " => self.b.get(end).is_none_or(u8::is_ascii_whitespace),
            b"-" => self.count == 8,
            _ => false,
        };
        let middle = middle && self.apart == Some(b' ') && !self.middle;
        self.middle |= middle;
        middle
    }

    /// The hex it is, without a neighbor where only that leaves an item.
    fn found(&self, text: &str, room: &Room) -> Option<Found> {
        // `hexdump` and `od` write numbers of two bytes, most often the second first
        if self.unit == Unit::Two && is_after_offset(&self.b[..self.start]) {
            return None;
        }
        let read = |range: Range<usize>| Some(hex_bytes(&text[range.clone()], room)?.found(range));
        let all = read(self.start..self.last.end);
        let told = all.as_ref().is_some_and(Found::is_told);
        if told || self.count < 3 || self.apart != Some(b' ') {
            return all;
        }
        // a number or a word may be beside it: `rx 19 30 11 …`, `… ff 19 bytes`
        let is_other = |word: &Range<usize>| {
            let digits = self.b[word.clone()].iter().filter(|c| c.is_ascii_digit());
            [0, word.len()].contains(&digits.count())
        };
        // but `30 82 02 d8 …` is a certificate cut short, and CBOR by chance without its first byte
        let from = is_other(&self.first) && !self.b[self.first.start..].starts_with(b"30");
        let from = from.then_some(self.second);
        let to = is_other(&self.last).then_some(self.before);
        let (start, end) = (self.start, self.last.end);
        let less = [
            from.map(|from| from..end),
            to.map(|to| start..to),
            from.zip(to).map(|(from, to)| from..to),
        ];
        let mut items = less.into_iter().flatten().filter_map(|range| {
            // plain numbers hold one by chance
            let hex = self.b[range.clone()].iter().any(u8::is_ascii_alphabetic);
            read(range).filter(|f| hex && matches!(f.holds, Holds::Asn1 | Holds::Cbor))
        });
        items.next().or(all)
    }
}

/// Whether `before` ends with the offset of a dump by `hexdump` or `od`: seven digits and a blank.
fn is_after_offset(before: &[u8]) -> bool {
    let word = before.strip_suffix(b" ").unwrap_or_default();
    let digits = word.iter().rev().take(8);
    digits.take_while(|c| c.is_ascii_hexdigit()).count() == 7
}

/// The bytes of `text`, hex.
fn hex_bytes(text: &str, room: &Room) -> Option<Decoded> {
    let b = text.as_bytes();
    let bytes = hex::decode(b).filter(|bytes| bytes.len() >= MIN_HEX)?;
    let mut hex = Decoded::new(Form::Hex, bytes, room);
    if hex.packed.is_some() {
        return Some(hex);
    }
    let short = hex.bytes.len() < MIN_HEX_TEXT && b.iter().all(u8::is_ascii_alphanumeric);
    if hex.holds == Holds::Text && short {
        hex.holds = Holds::Bytes;
    }
    // digits alone are a number, or a row of them, and one word of letters alone is no digest
    let letters = b.iter().filter(|c| c.is_ascii_alphabetic()).count();
    // `0x00007f8b1c2d3e4f`, as a stack trace has them
    let address = matches!(b, [b'0', b'x' | b'X', digits @ ..] if digits.len() == 16);
    let sure = (1..b.len()).contains(&letters) && !address;
    (sure || matches!(hex.holds, Holds::Asn1 | Holds::Cbor)).then_some(hex)
}

/// The base64 in `text`.
fn base64s(text: &str, room: &Room) -> Vec<Found> {
    let b = text.as_bytes();
    let decoded = |range: Range<usize>| {
        let part = &text[range];
        // hex that is a part of a word is neither: read again by itself, it would be hex
        base64_text(part, room).filter(|_| hex_bytes(part, room).is_none())
    };
    let read = |range: Range<usize>| Some(decoded(range.clone())?.found(range));
    let mut found = Vec::new();
    let (mut at, mut wrapped) = (0, 0);
    while let Some(line) = Line::next(b, at) {
        let Line {
            start, end, padded, ..
        } = line;
        at = padded;
        if line.letters < MIN_BASE64 - 2 {
            continue;
        }
        if start >= wrapped
            && let Some(last) = line.wrapped(b)
        {
            // a list, a line each, may read as one text, but its first line holds an item
            let item = |one: &Found| !one.is_plain_text();
            let all = read(start..last)
                .filter(|all| item(all) || !read(start..end).is_some_and(|first| item(&first)));
            if let Some(all) = all {
                found.push(all);
                at = last;
                continue;
            }
            wrapped = last;
        }
        // what one line of several says is cut: only an item shows that it's whole
        let cut = start < wrapped;
        let mut push = |one: Found| {
            if !cut || !one.is_plain_text() {
                found.push(one);
            }
        };
        // a diff's mark, or an option's dashes
        let signs = b[start..end]
            .iter()
            .take_while(|c| matches!(c, b'+' | b'-'))
            .count();
        let named = |range: Range<usize>| {
            // most names are in one case
            if !has_both_cases(&b[range.clone()]) {
                return None;
            }
            joins(b, range.start..range.end.min(end))
                .take(MAX_JOINS)
                .take_while(|from| from + MIN_BASE64 <= range.end)
                .find_map(|from| {
                    let decoded = decoded(from..range.end).filter(Decoded::is_sure)?;
                    Some(decoded.found(from..range.end))
                })
        };
        let all = read(start..padded)
            .or_else(|| read(start..end).filter(|_| padded > end))
            .or_else(|| read(start + signs..padded).filter(|_| signs > 0))
            .or_else(|| named(start + signs..padded))
            .or_else(|| named(start + signs..end).filter(|_| padded > end));
        if let Some(all) = all {
            push(all);
            continue;
        }
        // a part of a path: one as long as the line is all of it, read above
        let part = |range: Range<usize>| read(range.clone()).or_else(|| named(range));
        let (mut from, mut i) = (start, start);
        while let Some((c, next)) = letter(b, i).filter(|_| i < end) {
            if c == b'/' {
                part(from..i).into_iter().for_each(&mut push);
                from = next;
            }
            i = next;
        }
        if from > start {
            part(from..padded).into_iter().for_each(&mut push);
        }
    }
    found
}

/// The letter of base64, or its padding, at `b[at]`, as it is or escaped, and where it ends.
fn letter(b: &[u8], at: usize) -> Option<(u8, usize)> {
    match *b.get(at)? {
        c if is_url_letter(c) || matches!(c, b'+' | b'/' | b'=') => Some((c, at + 1)),
        b'\\' | b'%' => match escape(b, at)? {
            (Escape::Letter(c), end) => Some((c, end)),
            _ => None,
        },
        _ => None,
    }
}

/// Letters of base64 in a row, up to a line's end or whatever else is none.
#[derive(Clone, Copy, Debug)]
struct Line {
    start: usize,
    end: usize,
    /// Where the padding after them ends, `end` without any.
    padded: usize,
    /// How many: an escaped one is several bytes.
    letters: usize,
}

impl Line {
    /// The one that starts at `b[start]`, of no letters if none is there.
    fn at(b: &[u8], start: usize) -> Line {
        let (mut end, mut letters) = (start, 0);
        while let Some((_, next)) = letter(b, end).filter(|&(c, _)| c != b'=') {
            (end, letters) = (next, letters + 1);
        }
        let mut padded = end;
        for _ in 0..2 {
            if let Some((b'=', next)) = letter(b, padded) {
                padded = next;
            }
        }
        Line {
            start,
            end,
            padded,
            letters,
        }
    }

    /// The first one from `b[at]` on. The letters of an escape start none.
    fn next(b: &[u8], mut at: usize) -> Option<Line> {
        loop {
            match *b.get(at)? {
                b'\\' | b'%' => match escape(b, at) {
                    Some((Escape::Letter(b'+' | b'/'), _)) => break,
                    Some((_, end)) => at = end,
                    None => at += 1,
                },
                c if is_url_letter(c) || matches!(c, b'+' | b'/') => break,
                _ => at += 1,
            }
        }
        Some(Line::at(b, at))
    }

    /// Where base64 that has this as its first line ends, when it goes on over escaped line ends: in
    /// lines as long as this one, but for a shorter last.
    fn wrapped(self, b: &[u8]) -> Option<usize> {
        if self.letters < MIN_LINE {
            return None;
        }
        let mut last = self;
        while last.letters == self.letters && last.padded == last.end {
            let mut at = last.end;
            while let Some((Escape::Break, end)) = escape(b, at) {
                at = end;
            }
            let next = Line::at(b, at);
            if at == last.end || !(1..=self.letters).contains(&next.letters) {
                break;
            }
            last = next;
        }
        (last.start > self.start).then_some(last.padded)
    }
}

/// What `text`, base64, holds, when that shows that it is any.
fn base64_text(text: &str, room: &Room) -> Option<Decoded> {
    if text.len() < MIN_BASE64 {
        return None;
    }
    let text = &*unescaped(text);
    // a number or a name in one case decodes to a tag or to rare characters now and then
    if text.len() < MIN_BASE64 || !has_both_cases(text.as_bytes()) {
        return None;
    }
    let bytes = base64::decode(text.as_bytes())?;
    let decoded = Decoded::new(Form::Base64, bytes, room);
    if decoded.holds == Holds::Text
        && decoded.packed.is_none()
        && let Some((packed, bytes)) = inflated_again(&decoded, room)
    {
        return Some(Decoded {
            twice: true,
            ..decoded.inflated(packed, bytes)
        });
    }
    if decoded.holds != Holds::Bytes || decoded.packed.is_some() {
        return Some(decoded);
    }
    // SAML's, in a URL
    let xml = packed::inflate_xml(&decoded.bytes, room)?;
    // text alone when it has more than one element, or an open one
    Some(decoded.inflated(Packed::Deflate, xml))
        .filter(|d| matches!(d.holds, Holds::Xml | Holds::Text))
}

/// What gzip or zlib has in the text that `once` holds, all of it base64 again. Of anything else that second base64
/// is no proof: a password or a key may read as some, and is what was asked for.
fn inflated_again(once: &Decoded, room: &Room) -> Option<(Packed, Vec<u8>)> {
    let bytes = base64::decode(once.text()?.as_bytes())?;
    packed::inflate(&bytes, room)
}

fn has_both_cases(text: &[u8]) -> bool {
    text.iter().any(u8::is_ascii_uppercase) && text.iter().any(u8::is_ascii_lowercase)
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
        (find(text, &Room::default()).into_iter())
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

    /// ACT-040: an image is told in either alphabet and in hex, in a `data:` URL, in JSON and stuck to a name; a
    /// part of one isn't.
    #[test]
    fn images_are_told() {
        use crate::encoded::packed::tests::{gzip_of, to_base64};
        use crate::images::tests::bytes_of;
        for ext in ["png", "jpg", "gif"] {
            let bytes = bytes_of(ext, 40, 30);
            let holds = Holds::Image(ext);
            let text = to_base64(&bytes);
            let url_text = text.replace('+', "-").replace('/', "_");
            for text in [&*text, &*url_text, text.trim_end_matches('=')] {
                for line in [
                    format!("photo: {text}"),
                    format!("background: url(data:image/{ext};base64,{text});"),
                    format!("<img src=\"data:image/{ext};base64,{text}\" alt=\"a pet\">"),
                    format!("{{\"photo\":\"{text}\",\"n\":1}}"),
                    // but for the `_` a JPEG starts with in a URL, which is as much the name's
                    format!(
                        "photo{}{text}",
                        if text.starts_with('_') { "=" } else { "_" }
                    ),
                ] {
                    assert_eq!(found(&line), [(Form::Base64, holds, text)], "{line}");
                }
                assert_eq!(decode(text).unwrap().bytes, bytes);
            }
            // a JSON string's and a URL's letters
            for escaped in [text.replace('/', "\\/"), text.replace('+', "%2B")] {
                let line = format!("\"{escaped}\"");
                assert_eq!(found(&line), [(Form::Base64, holds, &*escaped)], "{line}");
            }
            let digits: String = bytes.iter().map(|b| format!("{b:02x}")).collect();
            let literal: String = bytes.iter().map(|b| format!("\\x{b:02x}")).collect();
            for text in [digits, format!("b'{literal}'")] {
                let line = format!("x = {text}");
                assert_eq!(found(&line), [(Form::Hex, holds, &*text)], "{line}");
            }
            let gzip = decode(&to_base64(&gzip_of(&bytes))).unwrap();
            assert_eq!((gzip.holds, gzip.packed), (holds, Some(Packed::Gzip)));

            // wrapped, no line of it is one, but all of them are
            let lines: Vec<&str> = (0..text.len())
                .step_by(76)
                .map(|at| &text[at..text.len().min(at + 76)])
                .collect();
            for line in &lines {
                assert_eq!(found(line), [], "{line}");
            }
            let wrapped = lines.join("\n");
            assert_eq!(whole(&wrapped).unwrap().holds, holds);
            assert_eq!(
                body(&format!("photo: |\n{wrapped}\n")).unwrap().holds,
                holds
            );
            // a file of one stays the text it is
            assert!(!is_items(&wrapped));
            // cut, or of no size by its header
            assert_eq!(found(&text[..text.len() / 8 * 4]), []);
            let size = match ext {
                "png" => 16..24,
                "gif" => 6..10,
                _ => {
                    let frame = memmem::find(&bytes, &[0xff, 0xc0]).unwrap();
                    frame + 5..frame + 9
                }
            };
            let mut broken = bytes;
            broken[size].fill(0);
            assert_eq!(found(&to_base64(&broken)), []);
        }
        // an SVG is XML
        let svg = to_base64(b"<svg xmlns=\"http://www.w3.org/2000/svg\"/>");
        assert_eq!(found(&svg), [(Form::Base64, Holds::Xml, &*svg)]);
    }

    /// ACT-037: one element, whatever is in it and however it is written; anything else that has tags is text.
    #[test]
    fn xml_in_base64() {
        use crate::encoded::packed::tests::to_base64;
        let xml = "<bowl><of>steel</of><g>40</g></bowl>";
        let pretty = "<bowl>\n  <of>steel</of>\n  <g>40</g>\n</bowl>\n";
        let wide: Vec<u8> = xml.encode_utf16().flat_map(u16::to_le_bytes).collect();
        for bytes in [xml.into(), format!("{BOM}{xml}\n").into(), wide] {
            let text = to_base64(&bytes);
            assert_eq!(found(&text), [(Form::Base64, Holds::Xml, &*text)]);
            assert_eq!(decode(&text).unwrap().pretty().unwrap(), pretty);
        }
        for other in ["<p>one<br>two and three</p>", "<a>steel</a><b>40</b>"] {
            assert_eq!(
                decode(&to_base64(other.as_bytes())).unwrap().holds,
                Holds::Text
            );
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
        assert!(hex_bytes("8AAAAAAAAAAAAAAAAA", &Room::default()).is_some());
        let line = format!("body=\"{item}\", done");
        assert_eq!(found(&line), [(Form::Base64, Holds::Asn1, item)]);
        // a name that is base64 of text, and its value
        let line = "c29tZSB3b3JkcyBv=1";
        assert_eq!(found(line), [(Form::Base64, Holds::Text, &line[..16])]);
    }

    /// Text in base64, `+` and `/` in it, in lines as an encoder writes them.
    const LINES: [&str; 3] = [
        "TUlUIExpY2Vuc2U6IHBlcm1pc3Npb24gaXMgaGVyZWJ5IGdyYW50ZWQsIGZy",
        "ZWUgb2YgY2hhcmdlLCB0byBhbnkgcGVyc29uIH5+fj4+Pj8/PyBvYnRhaW5p",
        "bmcgYSBjb3B5IG9mIHRoaXMgc29mdHdhcmUgYW5kIGl0cyBmaWxlcy4=",
    ];

    /// JSON's escape of the character `code`, four digits.
    fn unicode(code: &str) -> String {
        format!("\\{}{code}", 'u')
    }

    /// ACT-012: base64 in a JSON string or a URL is read over its escaped line ends and letters.
    #[test]
    fn base64_goes_on_over_escapes() {
        let decoded = decode(&LINES.concat()).unwrap();
        assert!(decoded.bytes.starts_with(b"MIT") && decoded.bytes.ends_with(b"files."));
        let cert = include_str!("../examples/encoded/cert.b64").trim_end();
        let cert_bytes = decode(cert).unwrap().bytes;
        for end in ["\\n", "\\r\\n", "\\\\n", "%0A", "%0D%0A"] {
            let text = LINES.join(end);
            // GitHub's ends with one too
            let line = format!("{{\"content\":\"{text}{end}\",\"encoding\":\"base64\"}}");
            assert_eq!(found(&line), [(Form::Base64, Holds::Text, &*text)]);
            assert_eq!(decode(&text).unwrap(), decoded, "{text}");
            let text = cert.replace('\n', end);
            let line = format!("{{\"cert\":\"{text}{end}\"}}");
            assert_eq!(found(&line), [(Form::Base64, Holds::Asn1, &*text)]);
            assert_eq!(decode(&text).unwrap().bytes, cert_bytes, "{text}");
        }
        for [plus, slash, equals] in [
            ["+", "\\/", "="].map(str::to_owned),
            ["002B", "002f", "003d"].map(unicode),
            ["%2B", "%2F", "%3D"].map(str::to_owned),
            ["%2b", "%2f", "="].map(str::to_owned),
        ] {
            let text = LINES.concat().replace('=', &equals);
            let text = text.replace('+', &plus).replace('/', &slash);
            let line = format!("SAMLResponse={text}&RelayState=\"x\"");
            assert_eq!(found(&line), [(Form::Base64, Holds::Text, &*text)]);
            assert_eq!(decode(&text).unwrap(), decoded, "{text}");
        }
        // the parts of a path
        let text = "c29tZSB3b3JkcywgZW5jb2RlZA==";
        for slash in ["\\/", "%2F"] {
            let line = format!("\"{}\"", ["https:", "", "x", "items", text].join(slash));
            assert_eq!(found(&line), [(Form::Base64, Holds::Text, text)], "{line}");
        }
    }

    /// ACT-012: a line of base64 that goes on isn't shown as if it were all, and a list isn't one value.
    #[test]
    fn base64_cut_or_in_a_list() {
        let [a, _, c] = LINES;
        let broken = [a, &"/".repeat(60), c].join("\\n");
        assert_eq!(found(&broken), [], "{broken}");
        assert_eq!(found(a), [(Form::Base64, Holds::Text, a)]);

        let json =
            "eyJ1c2VyIjoiYWRhIiwic2NvcGVzIjpbInJlYWQiLCJ3cml0ZSJdLCJub3RlIjoifn5+Pj4+Pz8/In0";
        for (value, holds) in [
            (DER, Holds::Asn1),
            (json, Holds::Json),
            ("c29tZSB3b3JkcyBv", Holds::Text),
        ] {
            let list = [value; 3].join("\\n");
            assert_eq!(found(&list), [(Form::Base64, holds, value); 3], "{list}");
        }
        // CBOR that says it is, which its first line does too: 55799([1, h'ff…'])
        let cbor = format!("2dn3ggFYPP//{}\\n{}/w==", "/".repeat(48), "/".repeat(28));
        assert_eq!(found(&cbor), [(Form::Base64, Holds::Cbor, &*cbor)]);
        // a word before and after
        let text = LINES.join("\\n");
        let line = format!("\"the file\\n{text}\\nends here\"");
        assert_eq!(found(&line), [(Form::Base64, Holds::Text, &*text)]);
    }

    /// ACT-012: the letters of an escape are no part of the value after it.
    #[test]
    fn a_value_after_an_escape() {
        let digest = "9f86d081884c7d659a2feaa0c55ad015a3bf4f1b2b0b822cd15d6c15b0f00a08";
        for before in [
            "\\n",
            "\\t",
            "\\r\\n",
            "\\\\n",
            &unicode("0022"),
            "%3D",
            "%22",
            "%0A",
        ] {
            for (value, form, holds) in [
                (DER, Form::Base64, Holds::Asn1),
                (digest, Form::Hex, Holds::Bytes),
                (DER_HEX, Form::Hex, Holds::Asn1),
                ("30:82:01:0a:02:82:01:01:00:c2", Form::Hex, Holds::Bytes),
                (JWT, Form::Jwt, Holds::Json),
            ] {
                let line = format!("\"it says{before}{value}{before}and more\"");
                assert_eq!(found(&line), [(form, holds, value)], "{line}");
            }
        }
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

    /// `digits` with `between` after each `n` of them.
    fn apart(digits: &str, n: usize, between: &str) -> String {
        let words: Vec<&str> = (0..digits.len())
            .step_by(n)
            .map(|i| &digits[i..digits.len().min(i + n)])
            .collect();
        words.join(between)
    }

    /// ACT-013: the forms that tools and languages write bytes in.
    #[test]
    fn hex_as_tools_write_it() {
        use Holds::{Asn1, Bytes};
        let digest = "9f86d081884c7d659a2feaa0c55ad015a3bf4f1b2b0b822cd15d6c15b0f00a08";
        for (digits, holds) in [(DER_HEX, Asn1), (digest, Bytes)] {
            for text in [
                // `xxd` and `tcpdump`, .NET, C and Python, Postgres, and both in a JSON string
                apart(digits, 4, " "),
                apart(digits, 2, "-"),
                apart(digits, 2, "-").to_uppercase(),
                format!(r"\x{}", apart(digits, 2, r"\x")),
                format!(r"\\x{}", apart(digits, 2, r"\\x")),
                format!(r"\x{digits}"),
                format!(r"\\x{digits}"),
            ] {
                let line = format!("it says \"{text}\", ({text})\\n{text}\\n");
                let one = (Form::Hex, holds, &*text);
                assert_eq!(found(&line), [one, one, one], "{line}");
            }
        }
        for (line, hex) in [
            // the text beside a dump's bytes is none of them, though it begins as one
            (
                "00000000: ab11 0201 0504 0cff ffff ffff ffff ffff  ab..............",
                "ab11 0201 0504 0cff ffff ffff ffff ffff",
            ),
            (
                "00000000: ab 11 02 01 05 04 0c ff ff ff ff ff ff ff ff ff  ab..............",
                "ab 11 02 01 05 04 0c ff ff ff ff ff ff ff ff ff",
            ),
            (
                "00000000  30 82 01 0a 02 82 01 01  00 c2 11 ff 00 00 00 01  |0...............|",
                "30 82 01 0a 02 82 01 01  00 c2 11 ff 00 00 00 01",
            ),
            (
                "0000 - 16 03 01 02 00 01 00 01-fc 03 03 aa   ............",
                "16 03 01 02 00 01 00 01-fc 03 03 aa",
            ),
            (
                "\t0x0010:  ac10 0a63 ac10 0a0c 2e",
                "ac10 0a63 ac10 0a0c 2e",
            ),
            (
                "0010 30 82 01 0a 02 82 01 01 00 c2",
                "30 82 01 0a 02 82 01 01 00 c2",
            ),
        ] {
            assert_eq!(found(line), [(Form::Hex, Bytes, hex)], "{line}");
        }
        for none in [
            // numbers of two bytes, the second first
            "0000000 1130 0102 0405 ff0c ffff ffff ffff ffff",
            // addresses, in one word
            "#1 0x00007f8b1c2d3e4f in main () from 0x00007F8B1C2D3E4F",
            "2001:0db8:85a3:0000:0000:8a2e:0370:7334",
            "4111 1111 1111 1111, 2019 2020 2021 2022 2023",
            r"\x30\x11\x02 \\\\\x30\\\\\x11\\\\\x02\\\\\x01\\\\\x05\\\\\x04\\\\\x0c\\\\\xff",
        ] {
            assert_eq!(found(none), [], "{none}");
        }
        // a number longer than an address, or an item, is bytes
        for (hex, holds) in [
            ("0x00007f8b1c2d3e4f00", Bytes),
            ("0x3006020105020106", Asn1),
        ] {
            assert_eq!(found(hex), [(Form::Hex, holds, hex)]);
        }
        // an id is letters by chance, a row of bytes isn't
        for (hex, holds) in [
            ("4a6f686e20446f65", Bytes),
            ("4a 6f 68 6e 20 44 6f 65", Holds::Text),
            (
                "0x4a, 0x6f, 0x68, 0x6e, 0x20, 0x44, 0x6f, 0x65",
                Holds::Text,
            ),
        ] {
            assert_eq!(found(hex), [(Form::Hex, holds, hex)]);
        }
    }

    /// ACT-013: a number or a word beside a row of bytes, a blank between them as between the bytes.
    #[test]
    fn hex_beside_what_looks_like_it() {
        use Holds::{Asn1, Bytes};
        let print = "1D:5A:F6:07:2B:C8:00:11:22:33:44:55:66:77:88:B4";
        for line in [
            format!("Dec 22 {print} ok"),
            format!("Dec 22 {} ok", print.replace(':', "-")),
            format!("10 20 30 40 50 60 70 80 90 {print} 22 ok"),
        ] {
            let hex = &line[line.find("1D").unwrap()..][..print.len()];
            assert_eq!(found(&line), [(Form::Hex, Bytes, hex)], "{line}");
        }
        for item in [apart(DER_HEX, 2, " "), apart(DER_HEX, 4, " ")] {
            for line in [
                format!("rx 19 {item}"),
                format!("{item} 19 bytes"),
                format!("to be {item} ad"),
                format!("in 2026 {item}"),
            ] {
                assert_eq!(found(&line), [(Form::Hex, Asn1, &*item)], "{line}");
            }
        }
        // no neighbor is told from bytes that hold nothing, nor a byte with a digit and a letter from an item's,
        // and a certificate's start is none
        for row in [
            "19 9f 86 d0 81 88 4c 7d 65",
            "30 82 02 d8 30 82 01 c0  a0",
            &format!("1d {}", apart(DER_HEX, 2, " ")),
        ] {
            assert_eq!(found(row), [(Form::Hex, Bytes, row)]);
        }
    }

    /// `bytes` as Python prints them, each backslash written `backslash`.
    fn python(bytes: &[u8], backslash: &str) -> String {
        let shown: String = (bytes.iter())
            .map(|b| match b {
                b'\\' => backslash.repeat(2),
                b'\'' => format!("{backslash}'"),
                b'\n' => format!("{backslash}n"),
                b' '..=b'~' => char::from(*b).to_string(),
                _ => format!("{backslash}x{b:02x}"),
            })
            .collect();
        format!("b'{shown}'")
    }

    /// ACT-028: a literal of bytes is one value, its printable ones as they are.
    #[test]
    fn a_literal_of_bytes() {
        use Holds::{Asn1, Bytes, Json, Text};
        // SEQUENCE { INTEGER 5, UTF8String "it's\n\\" }
        let der = b"0\x0c\x02\x01\x05\x0c\x07it's\n\\!";
        for backslash in ["\\", "\\\\"] {
            let literal = python(der, backslash);
            for line in [
                format!("INFO got {literal} from 10.0.0.1"),
                format!("data={literal},"),
                literal.clone(),
            ] {
                assert_eq!(found(&line), [(Form::Hex, Asn1, &*literal)], "{line}");
            }
            assert_eq!(decode(&literal).unwrap().bytes, der);
        }
        // Python's other quotes, in which a `'` is itself, and Rust's `\0`
        let other = r#"b"0\x0c\x02\x01\x05\x0c\x07it's\n\\!""#;
        assert_eq!(decode(other).unwrap().bytes, der);
        assert_eq!(decode(r"b'\0\x01abcdef'").unwrap().bytes, b"\0\x01abcdef");
        for (literal, holds) in [
            (r#"b'{"a": "\xc3\xa9"}'"#, Json),
            (r"b'caf\xc3\xa9 au lait'", Text),
            (r"b'\x00\x01\x02 abc \xff'", Bytes),
        ] {
            assert_eq!(found(literal), [(Form::Hex, holds, literal)]);
        }
        // a `"` in one that a JSON string has
        let in_json = r#"{"body": "b'\\x00\\x01 \"abc\" \\xff'"}"#;
        let [(Form::Hex, Bytes, literal)] = found(in_json)[..] else {
            panic!("{:?}", found(in_json));
        };
        assert_eq!(decode(literal).unwrap().bytes, b"\0\x01 \"abc\" \xff");
        // what it holds is found when it is no item itself, and in its view when it is
        for (inside, form, holds) in [(DER, Form::Base64, Asn1), (JWT, Form::Jwt, Json)] {
            let around = format!(r"b'\x00\x01 {inside} \xff'");
            assert_eq!(found(&around), [(form, holds, inside)]);
            let json = format!(r#"b'{{"\xc3\xa9": "{inside}"}}'"#);
            assert_eq!(found(&json), [(Form::Hex, Json, &*json)]);
        }
        for none in [
            // text, no end, a raw one, a word's end, another escape, and too short
            "b'some words, and more'",
            r"b'\x00\x01 abcdef and on",
            r"rb'\x00\x01 abcdef'",
            r"tab'\x00\x01 abcdef'",
            r"b'\x00\q01 abcdef'",
            r"b'\x00\x0g abcdef'",
            r"b'\x00\x01 a'",
            "b'\\x00\\x01 é abcdef'",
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
        let pretty = decode(JWT).unwrap().pretty().unwrap();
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

    /// ACT-014: a token with something stuck to it is found whole, and without that.
    #[test]
    fn a_token_with_something_stuck_to_it() {
        let bare = &JWT[..=JWT.rfind('.').unwrap()];
        for token in [JWT, bare] {
            for (before, after) in [
                ("", "..."),
                ("", "…"),
                ("jwt.", ""),
                ("key_", ""),
                ("base64-", " "),
                ("__Host-my_key-", ""),
                // a word that begins as a header does, before one
                ("eyes-ewe_", ""),
                ("x.y.eyJ.", "."),
                ("“", "”"),
                ("令牌", "。"),
            ] {
                let line = format!("got {before}{token}{after}");
                assert_eq!(found(&line), [(Form::Jwt, Holds::Json, token)], "{line}");
            }
        }
        // Express's signed cookie, and one after another
        let cookie = format!("s%3A{JWT}.c2lnbmF0dXJl%2Bxyz");
        assert_eq!(found(&cookie), [(Form::Jwt, Holds::Json, JWT)]);
        let two = format!("{JWT}.{JWT}");
        assert_eq!(found(&two), [(Form::Jwt, Holds::Json, JWT); 2]);
    }

    /// ACT-014: base64 after a name is found, and a name's last word isn't taken for any.
    #[test]
    fn base64_after_a_name() {
        // {"a": [1, 2], "b": h'ff…'}, and `examples/encoded/sign1.cose`, whose map is in a tagged array
        let cbor = "omFhggECYWJI//////////8=";
        let cose = "0oRDoQEmoQRCMTFUVGhpcyBpcyB0aGUgY29udGVudC5YQI6zPkyjHRxGWrBarDTMayPVj+9cCDEG\
            xNJaka7wsBF+Kvmikaoy4Uq4NNxW7SoiNERUfgHxHTsJFuWkw0XKyzY=";
        let text = "c29tZSB3b3JkcywgZW5jb2RlZA==";
        for (value, holds) in [
            (DER, Holds::Asn1),
            (cbor, Holds::Cbor),
            (cose, Holds::Cbor),
            ("eyJhIjoxLCJiIjpbMSwyXX0=", Holds::Json),
            ("eyJhIjoxLCJiIjpbMSwyXX0", Holds::Json),
            (text, Holds::Text),
            ("c29tZSB3b3JkcyBv", Holds::Text),
        ] {
            for name in ["key_", "base64-", "my-long_key-", "--token-", "a__"] {
                for (before, after) in [("", ""), ("GET /v1/items/", ""), ("x=\"", "\", done")] {
                    // its own slashes are the path's there
                    if before.contains('/') && value.contains('/') {
                        continue;
                    }
                    let line = format!("{before}{name}{value}{after}");
                    let one = (Form::Base64, holds, value);
                    assert_eq!(found(&line), [one], "{line}");
                }
            }
        }
        let bare = text.trim_end_matches('=');
        let line = format!("/v1/key-{bare}/next");
        assert_eq!(found(&line), [(Form::Base64, Holds::Text, bare)]);
        // after a diff's mark
        let line = format!("+key_{cose}");
        assert_eq!(found(&line), [(Form::Base64, Holds::Cbor, cose)]);
        for none in [
            // CBOR and text by chance, the last CBOR with a map in a byte string
            "epoxy_glBeginConditionalRenderNV",
            "XKB_KEY_XF86Numeric9 XR_LIST_STRUCT_XrExtent2Df",
            "toolu_01Ch2jh4iDLmGxMwm2hjrAkM",
        ] {
            assert_eq!(found(none), [], "{none}");
        }
    }

    /// ACT-014: only ASCII's letters and digits join hex to a word.
    #[test]
    fn hex_beside_other_scripts() {
        let digest = "9f86d081884c7d659a2feaa0c55ad015a3bf4f1b2b0b822cd15d6c15b0f00a08";
        for (before, after) in [
            ("“", "”"),
            ("→", "…"),
            ("—", "—"),
            ("校验和", "。"),
            ("値は", "です"),
            ("\u{a0}", "\u{a0}"),
        ] {
            for hex in [digest.to_owned(), apart(digest, 2, ":")] {
                let line = format!("{before}{hex}{after}");
                assert_eq!(found(&line), [(Form::Hex, Holds::Bytes, &*hex)], "{line}");
            }
        }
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
        // in JSON in a string, and as PHP and .NET write a `/`
        let text = block("\\n");
        for text in [
            block("\\\\n"),
            text.replace('/', "\\/"),
            text.replace('/', &unicode("002F")),
        ] {
            let line = format!("{{\"cert\":\"{text}\"}}");
            assert_eq!(found(&line), [(Form::Pem, Holds::Asn1, &*text)], "{line}");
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
        // a string a line, as programs have it (ACT-015), a `+` at a line's start or end a letter
        for (before, between, after) in [
            ("(\n    \"", "\\n\"\n    \"", "\\n\"\n)"),
            ("'", "\\n' +\n  '", "'"),
            ("\"", "\\n\"\n  + \"", "\";"),
            ("['", "',\r\n '", "']"),
            ("\"", "\\n\\\n", "\\n\";"),
        ] {
            let text = block(between);
            let line = format!("cert = {before}{text}{after}\n");
            assert_eq!(found(&line), [(Form::Pem, Holds::Asn1, &*text)], "{line}");
            assert_eq!(decode(&text).unwrap().bytes, decode(DER_HEX).unwrap().bytes);
        }
        assert_eq!(
            unquoted("\" +\n+a+\n\"+b+\"\n'c' +\n+ '"),
            "\n+a+\n+b+\nc\n\n"
        );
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
        assert_eq!(decoded.text().unwrap(), "{\"a\":1,\"b\":[1,2]}");
        assert_eq!(
            decoded.pretty().unwrap(),
            "{\n  \"a\": 1,\n  \"b\": [\n    1,\n    2\n  ]\n}\n"
        );
        assert!(decode(DER).unwrap().text().is_none());
    }

    /// ACT-015: a selection has the key over its value, or the quotes around it, a line each.
    #[test]
    fn a_body_under_its_key() {
        let (a, b) = DER.split_at(12);
        let body = format!("{a}\n  {b}");
        for (before, after) in [
            ("", ""),
            ("ca: |\n  ", "\n"),
            ("ca: >-\n  ", "\n  \n"),
            ("  \"\"\"\n", "\n\"\"\""),
            ("", "\n---"),
        ] {
            let text = format!("{before}{body}{after}");
            let found = super::body(&text).unwrap();
            assert_eq!((found.form, found.holds), (Form::Base64, Holds::Asn1));
            assert_eq!(&text[found.range], body, "{text:?}");
        }
        // a line that may be base64 isn't left out
        let list = format!("c29tZSB3b3Jk\n{body}");
        assert_eq!(super::body(&list), None);
        for none in ["", "\n", "a: b\n", "a: b\n\n", "a: b\nc: d\ne: f"] {
            assert_eq!(super::body(none), None, "{none:?}");
        }
    }

    /// ACT-015: text is in UTF-16 or Latin-1 too, or has a terminal's colors, and shows without them.
    #[test]
    fn text_that_is_no_plain_utf8() {
        let utf16 = |text: &str, bytes: fn(u16) -> [u8; 2]| -> Vec<u8> {
            text.encode_utf16().flat_map(bytes).collect()
        };
        let le = u16::to_le_bytes;
        let command = "Write-Host 'héllo wörld'";
        let mark = |text: &str| format!("\u{feff}{text}");
        for (bytes, holds, text) in [
            (utf16(command, le), Holds::Text, command),
            (utf16(&mark(command), le), Holds::Text, command),
            (
                utf16(&mark(command), u16::to_be_bytes),
                Holds::Text,
                command,
            ),
            (utf16(&mark("令牌と値は"), le), Holds::Text, "令牌と値は"),
            (utf16("{\"a\": 1}", le), Holds::Json, "{\"a\": 1}"),
            (
                b"caf\xe9 cr\xe8me, d\xe9j\xe0 vu et tout cela".to_vec(),
                Holds::Text,
                "café crème, déjà vu et tout cela",
            ),
            (
                b"\x1b[1;32mok\x1b[0m 12 passed\x1b[K\n".to_vec(),
                Holds::Text,
                "ok 12 passed\n",
            ),
            (
                b"one page\n\x0canother".to_vec(),
                Holds::Text,
                "one page\n\x0canother",
            ),
        ] {
            assert_eq!(Holds::of(&bytes), holds, "{text}");
            assert_eq!(text_of(&bytes).unwrap(), text);
        }
        for bytes in [
            &b"\0\0\0\0\0\0\0\0\0\0\0\0"[..],
            b"\x01\0\x02\0\x03\0\x04\0\x05\0\x06\0",
            // of an odd length, and one unit of two
            b"a\0b\0c\0d\0e\0f\0g",
            b"a\0b\0c\0d\0\x00\xd8",
            // most of it isn't ASCII
            b"\xe9\xe8\xe0 caf\xe9 \xe9\xe8\xe0 caf\xe9",
            // Windows-1252's quotes, a cursor's move and a title
            b"\x93some words\x94 and more",
            b"\x1b[2Jsome words",
            b"\x1b]0;title\x07some words",
            b"\x1b[0m\x1b[0m\x1b[0m",
            // bytes that count down, a mask, a table of glyphs, a string of DER with its tag and length, a row that
            // cuts a character of UTF-8 and one that starts with a length
            b"\xff\xfe\xfd\xfc\xfb\xfa\xf9\xf8\xf7\xf6\xf5\xf4\xf3\xf2\xf1\xf0",
            b"\xfe\xff\xff\x07\xff\xff\xff\xff\xff\xff\xff\xff\xff\xc7\xff\x01",
            b"@AB\0DEF\0HIJ\0LMN\0",
            b"\x0c.SSL.com EV Root Certification Authority",
            b"uestapacientest\xc3",
            b"\xb3npresidentecont",
        ] {
            assert_eq!(text_of(bytes), None, "{bytes:x?}");
        }
        // `powershell -enc`'s: dir | sort Name
        let encoded = "ZABpAHIAIAB8ACAAcwBvAHIAdAAgAE4AYQBtAGUA";
        let line = format!("powershell -NoP -enc {encoded}");
        assert_eq!(found(&line), [(Form::Base64, Holds::Text, encoded)]);
        assert_eq!(
            decode(encoded).unwrap().pretty().unwrap(),
            "dir | sort Name"
        );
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
        // an escape past the start: found in a line, but `ada-hex` reads none
        let long = format!("MIIjJASCIyD/{}", "////".repeat(2997));
        assert!(is_items(&long));
        let (a, b) = long.split_at(10_000);
        let escaped = format!("{a}\\n{b}");
        assert_eq!(whole(&escaped).unwrap().holds, Holds::Asn1);
        assert!(!is_items(&escaped));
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
        // scaled to the build: unoptimized, all of it takes far longer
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
            "-eyJhbGciOiJub25lIn0",
            "-eyJhbGciOiJub25lIn0.eyJ.",
            "key_",
            "Key-c29tZSB3b3Jkcywg",
            "de ",
            "de:ad ",
            "de  ",
            "dead ",
            "dead be ",
            "10 20:",
            "de-",
            "\\x",
            "\\xde",
            "\\\\xde",
            "b'",
            "b'\\x00",
            "b\"\\x00' ",
            "b'\\\\x00\\\"",
            "b'\\x00abcdefgh' ",
            "0x",
            "/",
            "+",
            "A",
            "AAAAAAAAAAAAAAAA/",
            "c29tZSB3b3Jkcywg ",
            "9f86d081884c7d65 ",
            "\\",
            "\\n",
            "\\/",
            "%",
            "%2B",
            "%2F",
            "A\\n",
            "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA\\n",
            "c29tZSB3b3JkcywgZW5jb2RlZCBpbiBiYXNlNjQg\\n",
            // gzip's header, zlib's, and SAML's first letters, each to be inflated
            "H4sIAAAAAAACA0tM ",
            "eJxLTAQAASUAww== ",
            "fZDNCsJADIRfpey9dq2oENqC4EXQi4oHLxLaQAvdHzcp+PiuFaVePGbmm2RIwWh6D5tBWnuk+0AsycP0lmE0SjUE ",
            // an image, its header to be read
            "R0lGODlhAQABAAAAACwAAAAAAQABAAACAkQBADs= ",
        ] {
            let text = part.repeat(size / part.len());
            for found in find(&text, &Room::default()) {
                assert!(found.range.end <= text.len());
            }
        }
        // a cost that is one shape's times another's: a long run, then many parts of it
        for (long, part) in [
            ("A", "/"),
            ("A", "+/"),
            ("9f", " 9f"),
            ("eyJ", "."),
            ("-eyJ", "."),
            ("Ab", "-"),
            ("Ab", "-Ab"),
            ("A", "\\n"),
            ("A", "\\nA"),
            ("A", "%2F"),
            ("%2B", "\\/"),
            ("b'", "\\x00"),
            ("b\"b'", "\\\\x00"),
        ] {
            let half = |part: &str| part.repeat(size / 2 / part.len());
            for text in [half(long) + &half(part), half(part) + &half(long)] {
                for found in find(&text, &Room::default()) {
                    assert!(found.range.end <= text.len());
                }
            }
        }
        // CI's slowest runners take four times a desktop's time, 22 to 24 s for all of it
        assert!(start.elapsed().as_secs() < 60, "{:?}", start.elapsed());
    }
}
