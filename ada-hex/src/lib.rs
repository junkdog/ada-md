#![doc = include_str!("../README.md")]

// The library is ada's: `view`, the format `ada-hex` writes a view in and ada reads, is one module, so
// that the two can't differ, and ada links nothing else of the crate (ADR-54). Outside semver, as ada-md's.

pub mod ansi;
mod cose;
mod hex;
mod names;
mod tree;
pub mod view;

use std::borrow::Cow;
use std::io::{self, BufRead, Read};

use ada_tlv::{Format, base64, pem, utf16, without_bom};
use cose::In;
use view::{Line, Sink, Style};

/// The most bytes shown as a tree: past it an input is hex alone, a row at a time. A view takes about twenty
/// times what a certificate does, and ada reads 64 MiB of one.
pub const TREE_MAX: usize = 1 << 20;

/// What `-f` asks for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum As {
    /// ASN.1's items: the input's, or those of the bytes it writes as hex, base64 or PEM.
    Asn1,
    /// CBOR's: the input's, or those of the bytes it writes as hex or base64.
    Cbor,
    /// CBOR that is a CWT, or a CWT's claims.
    Cwt,
    /// Hex alone, the bytes as they are.
    Hex,
}

impl As {
    /// The one `-f` calls `name`, in any case.
    pub fn named(name: &str) -> Option<As> {
        match name.to_ascii_lowercase().as_str() {
            "asn1" | "asn.1" | "der" | "ber" | "pem" => Some(As::Asn1),
            "cbor" | "cose" => Some(As::Cbor),
            "cwt" => Some(As::Cwt),
            "hex" => Some(As::Hex),
            _ => None,
        }
    }
}

/// What a view's title says of its input.
#[derive(Clone, Copy, Debug, Default)]
pub struct Input<'a> {
    pub name: &'a str,
    /// How many bytes there are before it, not shown: hex alone counts from there.
    pub skipped: u64,
    /// How many bytes it has, where that is known before it is read.
    pub size: Option<u64>,
}

impl<'a> From<&'a str> for Input<'a> {
    fn from(name: &'a str) -> Self {
        Input {
            name,
            ..Input::default()
        }
    }
}

impl Input<'_> {
    /// The title: its name, then what is `said` of it and where it starts.
    fn title(&self, said: &str) -> Line {
        let mut title = Line::default();
        title.add(Style::Heading, &view::shown(self.name));
        title.add(Style::Dim, &format!("  {said}"));
        if self.skipped > 0 {
            title.add(Style::Dim, &format!(", from offset {:#x}", self.skipped));
        }
        title
    }
}

/// A part of the bytes shown, read by itself: all of them, or a PEM block's.
struct Part {
    block: Option<Label>,
    start: usize,
    end: usize,
}

/// What a PEM block says it is, and what is said of it.
struct Label {
    name: String,
    /// Why its bytes are shown as hex alone: they are no items.
    opaque: Option<&'static str>,
    broken: Option<pem::Broken>,
}

impl Part {
    fn opaque(&self) -> Option<&'static str> {
        self.block.as_ref()?.opaque
    }
}

/// Write the view of `input`, which `of` says more of or names, to `out`.
pub fn show<'a>(
    of: impl Into<Input<'a>>,
    mut input: impl BufRead,
    wanted: Option<As>,
    out: &mut impl Sink,
) -> io::Result<()> {
    let of = of.into();
    let (mut read, mut most) = (Vec::new(), TREE_MAX);
    let mut fill = |read: &mut Vec<u8>, most: usize| {
        let left = (most + 1 - read.len()) as u64;
        input.by_ref().take(left).read_to_end(read)
    };
    fill(&mut read, most)?;
    // as long a text takes twice the bytes, and two for its mark
    if read.len() > most && wanted != Some(As::Hex) && utf16::Decoder::of(&read).is_some() {
        most = 2 * TREE_MAX + 2;
        fill(&mut read, most)?;
    }
    if read.len() > most {
        let size = of.size.filter(|&size| size > most as u64).map(tree::bytes);
        let max = TREE_MAX >> 20;
        let said = match (size, wanted) {
            (Some(size), Some(As::Hex)) => size,
            (Some(size), _) => format!("{size}, hex alone over {max} MB"),
            (None, Some(As::Hex)) => format!("over {max} MB"),
            (None, _) => format!("hex alone, over {max} MB"),
        };
        out.begin(Some(hex::geometry(2)))?;
        out.line(&of.title(&said))?;
        out.line(&Line::default())?;
        return hex::plain(io::Cursor::new(read).chain(input), of.skipped, out);
    }
    let extension = of.name.rsplit_once('.').map(|(_, ext)| ext);
    let text = match wanted {
        Some(As::Hex) => None,
        _ => utf16::decode(&read),
    };
    let mut shown = decode(
        text.as_ref().map_or(&read, |text| text.as_bytes()),
        extension,
        wanted,
    );
    // no items written in the text: its bytes, as they are
    if text.is_some() && shown.format.is_none() {
        shown = decode(&read, extension, Some(As::Hex));
    }
    let title = of.title(&shown.said());
    let Decoded {
        bytes,
        parts,
        format,
        ..
    } = shown;
    match format {
        Some(format) => {
            let of = match wanted {
                Some(As::Cwt) => In::Token,
                _ => In::Nothing,
            };
            tree::show(&title, &bytes, &parts, format, of, out)
        }
        None => {
            out.begin(Some(hex::geometry(2)))?;
            out.line(&title)?;
            out.line(&Line::default())?;
            hex::plain(&*bytes, of.skipped, out)
        }
    }
}

/// The bytes of the blocks of PEM in `text`, one after another, and a part for each; `None` without any.
/// `is_items` tells whether a block that doesn't start as DER does is read as items all the same.
fn blocks(text: &[u8], is_items: impl Fn(&[u8]) -> bool) -> Option<Decoded<'static>> {
    let blocks = pem::blocks(text);
    // a line that begins a block in some other text begins none, unless there is something in it
    let start = without_bom(text.trim_ascii_start()).trim_ascii_start();
    let told = |b: &pem::Block| b.broken.is_none() || b.is_der();
    if !start.starts_with(b"-----BEGIN ") && !blocks.iter().any(told) {
        return None;
    }
    let (mut bytes, mut parts) = (Vec::new(), Vec::new());
    for block in blocks {
        let start = bytes.len();
        bytes.extend_from_slice(&block.bytes);
        let opaque = match () {
            () if block.bytes.is_empty() => None,
            () if block.encrypted => Some("encrypted"),
            () if block.is_der() || is_items(&block.bytes) => None,
            () => Some("not ASN.1"),
        };
        parts.push(Part {
            block: Some(Label {
                name: block.label,
                opaque,
                broken: block.broken,
            }),
            start,
            end: bytes.len(),
        });
    }
    (!parts.is_empty()).then_some(Decoded {
        bytes: bytes.into(),
        parts,
        format: Some(Format::Asn1),
        form: None,
    })
}

const HEX: &str = "hex";
const BASE64: &str = "base64";

/// The bytes that `text`, all hex or base64, writes, less the one it is cut in: half a byte's digits, what
/// is written before them, or a letter too few. With them, which of the two it is.
fn written(text: &[u8]) -> Option<(Vec<u8>, &'static str)> {
    let text = text.trim_ascii_end();
    let less = |of: fn(&u8) -> bool| match text.split_last() {
        Some((last, rest)) if of(last) => rest,
        _ => text,
    };
    let digits = less(u8::is_ascii_hexdigit);
    let letters = less(|b| b.is_ascii_alphanumeric() || b"+/-_=".contains(b));
    let hex = |text| Some((ada_tlv::hex::decode(text)?, HEX));
    let base64 = |text| Some((base64::decode(text)?, BASE64));
    // hex first: its digits are base64's letters too
    let written = hex(text)
        .or_else(|| hex(without_opener(digits)))
        .or_else(|| base64(text))
        .or_else(|| base64(letters))?;
    (!written.0.is_empty()).then_some(written)
}

/// `text`, some of the ways hex is written, less what opens a byte at its end: `0x`, `\x` or as much of it as
/// there is, its backslashes as many as `ada_tlv::hex::decode` takes, or the `-` before a byte.
fn without_opener(text: &[u8]) -> &[u8] {
    let backslashed = text.strip_suffix(b"x").unwrap_or(text);
    let last = backslashed.iter().rev().take(4);
    match last.take_while(|&&b| b == b'\\').count() {
        0 => [&b"0x"[..], b"0X", b"-"]
            .iter()
            .find_map(|opener| text.strip_suffix(*opener))
            .unwrap_or(text),
        n => &backslashed[..backslashed.len() - n],
    }
}

/// What an input holds.
struct Decoded<'a> {
    /// Its bytes, or those it writes as text.
    bytes: Cow<'a, [u8]>,
    /// The parts they're read in.
    parts: Vec<Part>,
    format: Option<Format>,
    /// How it writes them, or the PEM they are in: hex or base64.
    form: Option<&'static str>,
}

impl<'a> Decoded<'a> {
    fn whole(bytes: impl Into<Cow<'a, [u8]>>, format: Option<Format>) -> Self {
        let bytes = bytes.into();
        let part = Part {
            block: None,
            start: 0,
            end: bytes.len(),
        };
        Decoded {
            bytes,
            parts: vec![part],
            format,
            form: None,
        }
    }

    fn written_in(self, form: &'static str) -> Self {
        let form = Some(form);
        Decoded { form, ..self }
    }

    /// What the title says of it: its format, how it's written, and its size.
    fn said(&self) -> String {
        let in_pem = self.parts.iter().any(|p| p.block.is_some());
        let mut parts = self.parts.iter();
        let items = parts.any(|p| p.end > p.start && p.opaque().is_none());
        let mut said = match (self.format, in_pem) {
            (Some(Format::Asn1), true) if items => "ASN.1 in PEM",
            (Some(Format::Asn1), true) => "PEM",
            (Some(Format::Asn1), false) => "ASN.1",
            (Some(Format::Cbor), _) => "CBOR",
            (None, _) => "",
        }
        .to_owned();
        if let Some(form) = self.form {
            said.push_str(" in ");
            said.push_str(form);
        }
        if !said.is_empty() {
            said.push_str("  ");
        }
        said + &tree::bytes(self.bytes.len() as u64)
    }
}

/// What `input` holds, or writes as text.
fn decode<'a>(input: &'a [u8], extension: Option<&str>, wanted: Option<As>) -> Decoded<'a> {
    let wanted = match wanted {
        Some(As::Hex) => return Decoded::whole(input, None),
        Some(As::Asn1) => Some(Format::Asn1),
        Some(As::Cbor | As::Cwt) => Some(Format::Cbor),
        None => None,
    };
    let told = |bytes: &[u8]| match wanted {
        Some(format) => {
            let tree = format.read(bytes);
            (tree.error.is_none() && !tree.items.is_empty()).then_some(format)
        }
        None => Format::detect(bytes),
    };
    // asked for ASN.1, a block may be any item
    let is_items = |bytes: &[u8]| wanted.is_some() && told(bytes).is_some();
    let blocks = |text: &[u8]| (wanted != Some(Format::Cbor)).then(|| blocks(text, is_items))?;
    let text = without_bom(input);
    // asked for a format, a text that is all hex or base64 is the bytes it writes, broken ones too: nearly
    // all of its characters are CBOR items themselves, and some of them ASN.1's (ACT-017)
    if let Some(format) = wanted
        && let Some((bytes, form)) = written(text)
    {
        if told(&bytes).is_some() {
            return Decoded::whole(bytes, Some(format)).written_in(form);
        }
        // PEM without padding is all base64url's letters
        if let Some(blocks) = blocks(input) {
            return blocks;
        }
        if let Some(blocks) = blocks(&bytes) {
            return blocks.written_in(form);
        }
        // but for one item of such characters alone, as a short CBOR string is
        if !format.is_one(input) {
            return Decoded::whole(bytes, Some(format)).written_in(form);
        }
    }
    // before the PEM in it: an item may hold some as text, a CBOR map a bundle of certificates
    let surely = match wanted {
        Some(_) => told(input),
        None => Format::sure(extension, input),
    };
    if let Some(format) = surely {
        return Decoded::whole(input, Some(format));
    }
    if let Some(blocks) = blocks(input) {
        return blocks;
    }
    // the text of bytes, when they are what is looked for
    if text.is_ascii() && !text.is_empty() {
        let texts = [
            (ada_tlv::hex::decode(text), HEX),
            (base64::decode(text), BASE64),
        ];
        for (bytes, form) in texts {
            let Some(bytes) = bytes else {
                continue;
            };
            if let Some(format) = told(&bytes) {
                return Decoded::whole(bytes, Some(format)).written_in(form);
            }
            // PEM written so once more, as a Kubernetes secret has it
            if let Some(blocks) = blocks(&bytes) {
                return blocks.written_in(form);
            }
        }
    }
    // broken, or a sequence of items that aren't told from other bytes: what its name says, or how it starts,
    // but for text
    let format = wanted.or_else(|| Format::of_file(extension, input));
    Decoded::whole(input, format.filter(|_| !input.is_empty()))
}

#[cfg(test)]
mod tests;
