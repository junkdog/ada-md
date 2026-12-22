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

use ada_tlv::{Format, base64, pem};
use view::{Line, Sink, Style};

/// The most bytes shown as a tree: past it an input is hex alone, a row at a time. A view takes about twenty
/// times what a certificate does, and ada reads 64 MiB of one.
pub const TREE_MAX: usize = 1 << 20;

/// What `-f` asks for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum As {
    /// Items of the format, wherever the input says nothing of it.
    Format(Format),
    /// Hex alone, the bytes as they are.
    Hex,
}

impl As {
    pub fn named(name: &str) -> Option<As> {
        match name.to_ascii_lowercase().as_str() {
            "asn1" | "asn.1" | "der" | "ber" | "pem" => Some(As::Format(Format::Asn1)),
            "cbor" | "cose" => Some(As::Format(Format::Cbor)),
            "hex" => Some(As::Hex),
            _ => None,
        }
    }
}

/// A part of the bytes shown, read by itself: all of them, or a PEM block's.
struct Part {
    label: Option<String>,
    start: usize,
    end: usize,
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
    let what = match (format, parts.iter().any(|p| p.label.is_some())) {
        (Some(Format::Asn1), true) => "ASN.1 in PEM  ",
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
        Some(format) => tree::show(&title, &bytes, &parts, format, out),
        None => {
            out.begin(Some(hex::geometry(2)))?;
            out.line(&title)?;
            out.line(&Line::default())?;
            hex::plain(&*bytes, out)
        }
    }
}

/// The bytes of the blocks of PEM in `text`, one after another, and a part for each; `None` without any.
fn blocks(text: &[u8]) -> Option<(Vec<u8>, Vec<Part>)> {
    let (mut bytes, mut parts) = (Vec::new(), Vec::new());
    for block in pem::blocks(text) {
        let start = bytes.len();
        bytes.extend_from_slice(&block.bytes);
        parts.push(Part {
            label: Some(block.label),
            start,
            end: bytes.len(),
        });
    }
    (!parts.is_empty()).then_some((bytes, parts))
}

/// The bytes `input` holds, or writes as text, the parts they're read in, and their format.
fn decode<'a>(
    input: &'a [u8],
    extension: Option<&str>,
    wanted: Option<As>,
) -> (Cow<'a, [u8]>, Vec<Part>, Option<Format>) {
    let whole = |bytes: Cow<'a, [u8]>, format| {
        let part = Part {
            label: None,
            start: 0,
            end: bytes.len(),
        };
        (bytes, vec![part], format)
    };
    let wanted = match wanted {
        Some(As::Hex) => return whole(input.into(), None),
        Some(As::Format(format)) => Some(format),
        None => None,
    };
    let told = |bytes: &[u8]| match wanted {
        Some(format) => {
            let tree = format.read(bytes);
            (tree.error.is_none() && !tree.items.is_empty()).then_some(format)
        }
        None => Format::detect(bytes),
    };
    // before the PEM in it: an item may hold some as text, a CBOR map a bundle of certificates
    if let Some(format) = told(input) {
        return whole(input.into(), Some(format));
    }
    let blocks = |text: &[u8]| (wanted != Some(Format::Cbor)).then(|| blocks(text))?;
    if let Some((bytes, parts)) = blocks(input) {
        return (bytes.into(), parts, Some(Format::Asn1));
    }
    // the text of bytes, when they are what is looked for
    if input.is_ascii() && !input.is_empty() {
        let texts = [ada_tlv::hex::decode(input), base64::decode(input)];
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
    // broken, or a sequence of items that aren't told from other bytes: what its name says, but for text
    let format = wanted.or_else(|| Format::of_file(extension, input));
    whole(input.into(), format.filter(|_| !input.is_empty()))
}

#[cfg(test)]
mod tests;
