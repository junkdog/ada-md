//! `ada-hex`'s views (ACT-006): `ada-tlv`'s decoders, which read bytes no one vouches for, the view written of
//! them, and ada's reading of it. For any input, as ASN.1, as CBOR, as what it's told to be and as hex alone:
//!   - the items nest and are in order, inside the input and inside what holds them, at most 64 deep, and
//!     without an error they are all of it
//!   - the view has no control character but its own, and a line of hex for each 16 bytes
//!   - its links are on their line's text, to an item's bytes that are there, and from an item's first byte to
//!     the item's line
//!   - ada's document of it has a line for each of the view's, its links and its outline, and is highlighted
//!     to the same number of lines, runs in order on characters of the line
//!   - time and output are bounded by the input's length (libFuzzer's timeout, and the size asserted)
//!
//! And the input itself read as a view, as a file that says it is one is: the same of ada's document. What
//! is found encoded in it (ACT-007) is in order and apart, and reads again by itself as it was found; and
//! when all of it is a certificate or the like (ACT-010), its start says that it may be.
//!
//! ```zsh
//! cargo +nightly fuzz run -s none -a view -- -max_len=4096
//! ```

#![no_main]

use ada::encoded::{self, Found, Holds};
use ada::hexview;
use ada::highlight::{SyntaxTheme, highlight};
use ada_hex::view::{self, To, Writer};
use ada_hex::{As, show};
use ada_tlv::{Format, MAX_DEPTH, base64, hex, pem};
use libfuzzer_sys::fuzz_target;

fn tree(input: &[u8], format: Format) {
    let tree = format.read(input);
    let mut open = Vec::new();
    let mut top = 0;
    for item in &tree.items {
        assert!(item.depth < MAX_DEPTH);
        assert!(usize::from(item.depth) <= open.len(), "{item:?}");
        open.truncate(item.depth.into());
        let content = item.content();
        assert!(item.start < content.start && content.end <= item.end());
        assert!(item.end() <= input.len(), "{item:?}");
        let within: std::ops::Range<usize> = open.last().cloned().unwrap_or(top..input.len());
        assert!(
            within.start <= item.start && item.end() <= within.end,
            "{item:?} in {within:?}"
        );
        if item.depth == 0 {
            top = item.end();
        }
        open.push(content);
    }
    assert!(tree.error.is_some() || top == input.len());
}

/// ada's document of the view `text`, and its highlighting.
fn document(text: &str, theme: &SyntaxTheme) {
    let doc = hexview::doc(&text.into());
    let blocks = doc.code_blocks();
    let lines: Vec<&str> = blocks[0].lines().collect();
    assert_eq!(lines.len(), doc.unit_count as usize);
    for link in &doc.code_links {
        let line = lines.get(link.line as usize).copied().unwrap_or_default();
        assert!(line.get(link.start as usize..link.end as usize).is_some());
    }
    let listed = doc.view.iter().flat_map(|v| &v.outline);
    for listed in listed {
        if let Some(line) = lines.get(listed.line as usize) {
            assert!(line.get(listed.start as usize..).is_some());
        }
    }
    if !hexview::is_view(text) {
        return;
    }
    let spans = highlight(1, hexview::LANG, text, theme);
    let mut buf = Vec::new();
    for (n, line) in lines.iter().enumerate() {
        let mut from = 0;
        for run in spans.line_spans(n as u32, &mut buf).runs() {
            assert!(
                run.end > from && line.is_char_boundary(run.end as usize),
                "{line:?}"
            );
            from = run.end;
        }
    }
}

fn views(input: &[u8], theme: &SyntaxTheme) {
    for wanted in ["asn1", "cbor", "hex", ""].map(As::named) {
        let mut out = Vec::new();
        show("in\x1bput.der", input, wanted, &mut Writer::new(&mut out)).unwrap();
        // a row of an item takes its indent, cut values and names; one of bytes, sixteen of them linked
        assert!(
            out.len() <= 1000 * (input.len() + 4),
            "{} of {}",
            out.len(),
            input.len()
        );
        let text = String::from_utf8(out).unwrap();
        let header = view::header(&text).unwrap();
        let lines: Vec<&str> = text[header.len..].split_terminator('\n').collect();
        for line in &lines {
            let fields = view::fields(line);
            assert!(!fields.text.contains(char::is_control), "{line:?}");
            for link in fields.links() {
                let at = match link.to {
                    To::Line(line) => line,
                    To::Bytes(bytes) => header.bytes.unwrap().line_of(bytes.start),
                };
                assert!((at as usize) < lines.len(), "{line:?}");
            }
        }
        document(&text, theme);
    }
}

/// What is found encoded in `text`, and in all of it.
fn encoded_in(text: &str) {
    let again = |found: &Found| {
        let span = &text[found.range.clone()];
        let decoded = encoded::decode(span).unwrap_or_else(|| panic!("{found:?}: {span:?}"));
        assert_eq!(
            (decoded.form, decoded.holds, decoded.bytes.len()),
            (found.form, found.holds, found.len),
            "{span:?}"
        );
        // what is offered as text is
        if matches!(found.holds, Holds::Json | Holds::Text | Holds::Pem) {
            assert!(decoded.text().is_ok(), "{span:?}");
        }
    };
    let mut from = 0;
    for found in encoded::find(text) {
        assert!(from <= found.range.start && found.range.start < found.range.end);
        from = found.range.end;
        again(&found);
    }
    encoded::whole(text).iter().for_each(again);
    // a file that is items may be from its start on, as far as it has come
    let text = text.trim_start();
    if text.len() >= 32 && encoded::is_items(text) {
        for end in [32, text.len() / 2, text.len() - 1] {
            assert!(
                encoded::may_be_items(&text.as_bytes()[..end.max(32)]),
                "{text:?}"
            );
        }
    }
    let _ = encoded::begins_pem(text.as_bytes());
}

fuzz_target!(|data: &[u8]| {
    thread_local! {
        static THEME: SyntaxTheme = SyntaxTheme::new(&ada::theme::Theme::builtin().syntax);
    }
    for format in [Format::Asn1, Format::Cbor] {
        tree(data, format);
    }
    // what recognizes them, and the texts they are kept as
    let _ = (Format::detect(data), Format::of_file(Some("cer"), data));
    let _ = (
        pem::starts_der(data),
        pem::blocks(data),
        base64::decode(data),
        hex::decode(data),
    );
    THEME.with(|theme| {
        views(data, theme);
        if let Ok(text) = std::str::from_utf8(data) {
            encoded_in(text);
            document(text, theme);
            document(&format!("{}{text}", view::MAGIC), theme);
        }
    });
});
