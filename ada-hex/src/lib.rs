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

use ada_tlv::{Format, base64, pem, without_bom};
use cose::In;
use view::{Line, Sink, Style};

/// The most bytes shown as a tree: past it an input is hex alone, a row at a time. A view takes about twenty
/// times what a certificate does, and ada reads 64 MiB of one.
pub const TREE_MAX: usize = 1 << 20;

/// What `-f` asks for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum As {
    /// Items of the format: the input's, or those of the bytes it writes as hex, base64 or PEM.
    Format(Format),
    /// CBOR that is a CWT, or a CWT's claims.
    Cwt,
    /// Hex alone, the bytes as they are.
    Hex,
}

impl As {
    pub fn named(name: &str) -> Option<As> {
        match name.to_ascii_lowercase().as_str() {
            "asn1" | "asn.1" | "der" | "ber" | "pem" => Some(As::Format(Format::Asn1)),
            "cbor" | "cose" => Some(As::Format(Format::Cbor)),
            "cwt" => Some(As::Cwt),
            "hex" => Some(As::Hex),
            _ => None,
        }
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

/// Write the view of `input`, named `name`, to `out`.
pub fn show(
    name: &str,
    mut input: impl BufRead,
    wanted: Option<As>,
    out: &mut impl Sink,
) -> io::Result<()> {
    let mut read = Vec::new();
    input
        .by_ref()
        .take(TREE_MAX as u64 + 1)
        .read_to_end(&mut read)?;
    if read.len() > TREE_MAX {
        let mut title = Line::default();
        title.add(Style::Heading, &view::shown(name));
        if wanted != Some(As::Hex) {
            let max = TREE_MAX >> 20;
            title.add(Style::Dim, &format!("  hex alone, over {max} MB"));
        }
        out.begin(Some(hex::geometry(2)))?;
        out.line(&title)?;
        out.line(&Line::default())?;
        return hex::plain(io::Cursor::new(read).chain(input), out);
    }
    let extension = name.rsplit_once('.').map(|(_, ext)| ext);
    let (bytes, parts, format) = decode(&read, extension, wanted);
    let in_pem = parts.iter().any(|p| p.block.is_some());
    let items = parts
        .iter()
        .any(|p| p.end > p.start && p.opaque().is_none());
    let what = match (format, in_pem) {
        (Some(Format::Asn1), true) if items => "ASN.1 in PEM  ",
        (Some(Format::Asn1), true) => "PEM  ",
        (Some(Format::Asn1), false) => "ASN.1  ",
        (Some(Format::Cbor), _) => "CBOR  ",
        (None, _) => "",
    };
    let mut title = Line::default();
    title.add(Style::Heading, &view::shown(name));
    title.add(
        Style::Dim,
        &format!("  {what}{}", tree::bytes(bytes.len() as u64)),
    );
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
            hex::plain(&*bytes, out)
        }
    }
}

/// The bytes of the blocks of PEM in `text`, one after another, and a part for each; `None` without any.
/// `is_items` tells whether a block that doesn't start as DER does is read as items all the same.
fn blocks(text: &[u8], is_items: impl Fn(&[u8]) -> bool) -> Option<(Vec<u8>, Vec<Part>)> {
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
    (!parts.is_empty()).then_some((bytes, parts))
}

/// The bytes that `text`, all hex or base64, writes, less the one it is cut in: half a byte's digits, or
/// a letter too few.
fn written(text: &[u8]) -> Option<Vec<u8>> {
    let text = text.trim_ascii_end();
    let less = |of: fn(&u8) -> bool| match text.split_last() {
        Some((last, rest)) if of(last) => rest,
        _ => text,
    };
    let digits = less(u8::is_ascii_hexdigit);
    let letters = less(|b| b.is_ascii_alphanumeric() || b"+/-_=".contains(b));
    // hex first: its digits are base64's letters too
    let bytes = ada_tlv::hex::decode(text)
        .or_else(|| ada_tlv::hex::decode(digits.strip_suffix(b"-").unwrap_or(digits)))
        .or_else(|| base64::decode(text))
        .or_else(|| base64::decode(letters))?;
    (!bytes.is_empty()).then_some(bytes)
}

/// The bytes `input` holds, or writes as text, the parts they're read in, and their format.
fn decode<'a>(
    input: &'a [u8],
    extension: Option<&str>,
    wanted: Option<As>,
) -> (Cow<'a, [u8]>, Vec<Part>, Option<Format>) {
    let whole = |bytes: Cow<'a, [u8]>, format| {
        let part = Part {
            block: None,
            start: 0,
            end: bytes.len(),
        };
        (bytes, vec![part], format)
    };
    let wanted = match wanted {
        Some(As::Hex) => return whole(input.into(), None),
        Some(As::Format(format)) => Some(format),
        Some(As::Cwt) => Some(Format::Cbor),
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
        && let Some(bytes) = written(text)
    {
        if told(&bytes).is_some() {
            return whole(bytes.into(), Some(format));
        }
        // PEM without padding is all base64url's letters
        if let Some((bytes, parts)) = blocks(input).or_else(|| blocks(&bytes)) {
            return (bytes.into(), parts, Some(Format::Asn1));
        }
        // but for one item of such characters alone, as a short CBOR string is
        if !format.is_one(input) {
            return whole(bytes.into(), Some(format));
        }
    }
    // before the PEM in it: an item may hold some as text, a CBOR map a bundle of certificates
    let surely = match wanted {
        Some(_) => told(input),
        None => Format::sure(extension, input),
    };
    if let Some(format) = surely {
        return whole(input.into(), Some(format));
    }
    if let Some((bytes, parts)) = blocks(input) {
        return (bytes.into(), parts, Some(Format::Asn1));
    }
    // the text of bytes, when they are what is looked for
    if text.is_ascii() && !text.is_empty() {
        let texts = [ada_tlv::hex::decode(text), base64::decode(text)];
        for bytes in texts.into_iter().flatten() {
            if let Some(format) = told(&bytes) {
                return whole(bytes.into(), Some(format));
            }
            // PEM written so once more, as a Kubernetes secret has it
            if let Some((bytes, parts)) = blocks(&bytes) {
                return (bytes.into(), parts, Some(Format::Asn1));
            }
        }
    }
    // broken, or a sequence of items that aren't told from other bytes: what its name says, or how it starts,
    // but for text
    let format = wanted.or_else(|| Format::of_file(extension, input));
    whole(input.into(), format.filter(|_| !input.is_empty()))
}

#[cfg(test)]
mod tests;
