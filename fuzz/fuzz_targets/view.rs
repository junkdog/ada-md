//! `ada-hex`'s views (ACT-006): `ada-tlv`'s decoders, which read bytes no one vouches for, the view written of
//! them, and ada's reading of it. For any input, as ASN.1, as CBOR, as a CWT, as what it's told to be and as hex
//! alone:
//!   - the items nest and are in order, inside the input and inside what holds them, after those before them
//!     there and as many as it says, at most 64 deep, and without an error they are all of it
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
//! Where the crates meet:
//!   - an item's bytes, where ada tints them, are digits and the character of the same byte, and the first
//!     one's digits link back to the item
//!   - the input, and a `SEQUENCE` around it, written as hex, base64 and PEM (`written`) are found in a line,
//!     read back as they were, open as a view when they are all of a file, and show as the bytes themselves do
//!     but for the title, which says how they were written
//!   - so are they as a literal of Python's; and a text shows the same in UTF-16, when it shows as items (ACT-028)
//!   - a text percent-encoded, alone and in a query, or as a JSON string, is found whole when it is found, and
//!     decodes to the text (ACT-033, ACT-035)
//!   - the input compressed as gzip and as zlib, in base64, once and twice over, and in hex, is found whole, and is
//!     the input inflated; read as a stream of deflate itself, it inflates or not, in bounds (ACT-034)
//!   - an input that is a whole image, in base64 and in hex, is found whole, and is the image (ACT-040)
//!   - the values that are almost JSON in a text are in order, apart and none of them JSON, and are written out
//!     with other blanks alone; one without what a line's end may cut is written the same again (ACT-036)
//!   - the XML in a text is in order and apart, and is written out with other blanks alone, and the same again
//!     (ACT-037)
//!   - a text read as JavaScript and as CSS is broken into lines with other blanks alone, in bounds (ACT-038)
//!   - with their format named, bytes written as hex or base64 show as they do themselves, cut ones too
//!   - a text ada hands to `ada-hex` for what is written in it (`hexview::takes_text`) is one it may have
//!     been from its start, and shows as items, not as the hex of a text; so does one that starts with PEM of DER,
//!     and a broken block hides none of those around it
//!   - a start of what ada takes, CBOR too, never says that it is text (`hexview::tell_start`), and lacks no more
//!     of an item than there is (`Format::may_be_cbor`)
//!   - some of the input's bytes, searched as hex, are found over the gaps and ends of the view's rows, and copied
//!     from it as they are (ACT-027)
//!   - a view prints, and `ada-hex` alone writes the same text without its colors
//!
//! ```zsh
//! cargo +nightly fuzz run -s none -a view -- -dict=fuzz/view.dict -max_len=8192
//! ```

#![no_main]

use std::path::Path;
use std::sync::Once;

use ada::code;
use ada::encoded::{self, Form, Found, Holds, Packed, Room};
use ada::filetype::FileType;
use ada::hexview;
use ada::highlight::{SyntaxTheme, highlight};
use ada::images;
use ada::json;
use ada::layout::{LayoutParams, LineNumbers, TableMode};
use ada::object;
use ada::print::{self, Options};
use ada::search::{self, SearchMap};
use ada::text::Text;
use ada::theme::Theme;
use ada::xml;
use ada_hex::ansi::Ansi;
use ada_hex::view::{self, To, Writer};
use ada_hex::{As, show};
use ada_parse::Lang;
use ada_tlv::{Format, Item, MAX_DEPTH, base64, hex, pem, utf16};
use libfuzzer_sys::fuzz_target;

fn tree(input: &[u8], format: Format) {
    let tree = format.read(input);
    // the items around the next one: where one in each may start, and how many it holds so far
    let mut open: Vec<(&Item, usize, u32)> = Vec::new();
    let mut top = 0;
    let counted = |&(item, _, held): &(&Item, usize, u32)| {
        // one that reading stopped at may be no item
        let is_broken = tree.error.is_some() && item.children == held + 1;
        assert!(item.children == held || is_broken, "{item:?} holds {held}");
    };
    for item in &tree.items {
        assert!(item.depth < MAX_DEPTH);
        assert!(usize::from(item.depth) <= open.len(), "{item:?}");
        open.drain(usize::from(item.depth)..)
            .for_each(|open| counted(&open));
        let content = item.content();
        assert!(item.start < content.start && content.end <= item.end());
        let (next, end) = match open.last_mut() {
            Some((parent, next, held)) => {
                *held += 1;
                (next, parent.content().end)
            }
            None => (&mut top, input.len()),
        };
        assert!(
            *next <= item.start && item.end() <= end,
            "{item:?} in {next}..{end}"
        );
        *next = item.end();
        open.push((item, content.start, 0));
    }
    open.iter().for_each(counted);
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
    let map = SearchMap::build(&doc);
    for m in map.find(&search::compile("00 0").unwrap()) {
        // the line as shown, its tabs expanded
        let line = map.unit_text(m.unit);
        let found = line.get(m.start as usize..m.end as usize);
        assert!(found.is_some_and(|f| f.starts_with("00")), "{line:?}");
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
    for wanted in ["asn1", "cbor", "cwt", "hex", ""].map(As::named) {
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
        for (n, line) in lines.iter().enumerate() {
            let fields = view::fields(line);
            assert!(!fields.text.contains(char::is_control), "{line:?}");
            for link in fields.links() {
                let at = match link.to {
                    To::Line(line) => line,
                    To::Bytes(bytes) => {
                        let shown = header.bytes.unwrap();
                        tinted(&lines, shown, &bytes, n as u32);
                        shown.line_of(bytes.start)
                    }
                };
                assert!((at as usize) < lines.len(), "{line:?}");
            }
        }
        document(&text, theme);
        // `ada-hex` alone: the same lines, less the blanks at their ends
        let mut plain = Vec::new();
        show(
            "in\x1bput.der",
            input,
            wanted,
            &mut Ansi::new(&mut plain, false),
        )
        .unwrap();
        let plain = String::from_utf8(plain).unwrap();
        let plain: Vec<&str> = plain.split_terminator('\n').collect();
        assert_eq!(plain.len(), lines.len());
        for (plain, line) in plain.iter().zip(&lines) {
            assert_eq!(*plain, view::fields(line).text.trim_end_matches(' '));
        }
    }
}

/// An item's bytes, which line `from` links to, are where ada tints them: on each line digits and the
/// character of the same bytes, no more of them than the item has; and the first one leads back.
fn tinted(lines: &[&str], shown: view::Geometry, item: &view::Bytes, from: u32) {
    let [_, end] = item.ends();
    let (first, last) = (shown.line_of(item.start), shown.line_of(end - 1));
    let mut count = 0;
    for n in first..=last {
        let text = view::fields(lines[n as usize]).text;
        let [digits, characters] = shown.columns(n, item.start..end).unwrap();
        let digits = &text[digits.0 as usize..digits.1 as usize];
        let characters = &text.as_bytes()[characters.0 as usize..characters.1 as usize];
        let bytes = hex::decode(digits.as_bytes()).unwrap();
        let as_shown = |&b: &u8| if matches!(b, b' '..=b'~') { b } else { b'.' };
        assert!(
            bytes.iter().map(as_shown).eq(characters.iter().copied()),
            "{item:?}: {text:?}"
        );
        count += bytes.len() as u64;
    }
    assert_eq!(count, end - item.start, "{item:?}");
    // an error's place is no item's
    if item.header > 0 {
        let at = shown.columns(first, item.start..item.start + 1).unwrap()[0].0;
        let mut back = view::fields(lines[first as usize]).links();
        assert!(
            back.any(|l| l.start == at && l.to == To::Line(from)),
            "{item:?} from line {from}"
        );
    }
}

/// Some of `input`'s bytes, searched as hex in its view, are found in each row wherever they start there, one
/// after the other, and are what `y` copies of an item of them (ACT-027).
fn searched(input: &[u8]) {
    let doc = hexview::doc(&view_as(input, Some(As::Hex)).into());
    let shown = doc.view.as_ref().unwrap().bytes.unwrap();
    let map = SearchMap::build(&doc);
    let len = input.len();
    for (at, n) in [(0, 2), (len / 3, 2 + len % 19), (len * 2 / 3, 3)] {
        let bytes = &input[at..(at + n).min(len)];
        if bytes.len() < 2 {
            continue;
        }
        let digits: Vec<String> = bytes.iter().map(|b| format!("{b:02x}")).collect();
        let pattern = digits.join(" ");
        let item = view::Bytes {
            start: at as u64,
            header: 0,
            content: bytes.len() as u64,
            trailer: 0,
        };
        assert_eq!(hexview::hex_of(&doc, &item).as_ref(), Some(&pattern));
        let mut expected = Vec::new();
        for row in 0..len.div_ceil(16) {
            let mut i = 0;
            while i < 16 {
                let start = row * 16 + i;
                if !input.get(start..).is_some_and(|b| b.starts_with(bytes)) {
                    i += 1;
                    continue;
                }
                let here = bytes.len().min(16 - i);
                expected.push((
                    shown.line + row as u32,
                    shown.digits_at(i as u32),
                    shown.digits_at((i + here - 1) as u32) + 2,
                ));
                i += here;
            }
        }
        let found = map.find(&search::compile(&pattern).unwrap());
        let found: Vec<_> = (found.iter())
            .filter(|m| m.unit >= shown.line && (shown.digits..shown.text).contains(&m.start))
            .map(|m| (m.unit, m.start, m.end))
            .collect();
        assert_eq!(found, expected, "{pattern}");
    }
}

/// `ada-hex`'s view of `input`, told by nothing but its bytes.
fn view_of(input: &[u8]) -> String {
    view_as(input, None)
}

fn view_as(input: &[u8], wanted: Option<As>) -> String {
    let mut out = Vec::new();
    show("bytes", input, wanted, &mut Writer::new(&mut out)).unwrap();
    String::from_utf8(out).unwrap()
}

/// `view` as that of the bytes themselves, whose title doesn't say how they were written (ACT-028).
fn unwritten(view: String) -> String {
    let title = view::header(&view).unwrap().len;
    let end = title + view[title..].find('\n').unwrap();
    // its fields too: the runs count the title's bytes
    format!("{}{}", &view[..title], &view[end..])
}

/// `bytes` written as hex and base64 show as they do themselves when their format is named, whole and cut
/// (ACT-017).
fn named(bytes: &[u8], format: Format) {
    for bytes in [bytes, &bytes[..bytes.len() * 2 / 3]] {
        // these may be hex or base64 themselves
        if bytes.is_ascii() {
            continue;
        }
        let digits: String = bytes.iter().map(|b| format!("{b:02x}")).collect();
        let letters = Some(to_base64(bytes)).filter(|t| hex::decode(t.as_bytes()).is_none());
        let wanted = Some(match format {
            Format::Asn1 => As::Asn1,
            Format::Cbor => As::Cbor,
        });
        let view_as = |bytes: &[u8], wanted| unwritten(view_as(bytes, wanted));
        let view = view_as(bytes, wanted);
        for text in [Some(&digits), letters.as_ref()].into_iter().flatten() {
            // the text itself may be an item, by a rare chance
            if !format.is_one(text.as_bytes()) {
                assert!(view_as(text.as_bytes(), wanted) == view, "{text:?}");
            }
        }
        // cut inside its last byte, or what opens it (ACT-031), it shows those before
        let before = &bytes[..bytes.len() - 1];
        if before.is_ascii() {
            continue;
        }
        let itself = view_as(before, wanted);
        let escaped: String = bytes.iter().map(|b| format!("\\x{b:02x}")).collect();
        let listed: String = bytes.iter().map(|b| format!("0x{b:02x},")).collect();
        let cuts = [(&digits, 1..2), (&escaped, 1..4), (&listed, 2..5)];
        for (text, cuts) in cuts {
            for cut in cuts {
                let half = &text[..text.len() - cut];
                assert!(
                    format.is_one(half.as_bytes()) || view_as(half.as_bytes(), wanted) == itself,
                    "{half:?}"
                );
            }
        }
    }
}

/// `text` in lines of `width` bytes.
fn in_lines(text: &str, width: usize) -> String {
    let lines: Vec<&str> = (text.as_bytes().chunks(width))
        .map(|line| std::str::from_utf8(line).unwrap())
        .collect();
    lines.join("\n")
}

fn to_base64(bytes: &[u8]) -> String {
    const LETTERS: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::new();
    for three in bytes.chunks(3) {
        let n = (0..3).fold(0, |n, i| {
            n << 8 | u32::from(three.get(i).copied().unwrap_or(0))
        });
        for i in 0..4 {
            out.push(match i <= three.len() {
                true => char::from(LETTERS[(n >> (18 - 6 * i)) as usize & 63]),
                false => '=',
            });
        }
    }
    out
}

/// `bytes`, one item, as the texts that write them: each is found in a line, reads back, is told for a file
/// of items, and shows as the bytes do.
fn written(bytes: &[u8]) {
    let format = match Format::detect(bytes) {
        Some(format) if bytes.len() >= 16 => format,
        _ => return,
    };
    named(bytes, format);
    // a file of the bytes themselves that is text isn't taken for items, nor is it one of these (ACT-018)
    if Format::of_file(None, bytes) != Some(format) {
        let is_text = std::str::from_utf8(bytes).is_ok();
        assert!(is_text && !bytes.contains(&0), "{bytes:02x?}");
        return;
    }
    let view = unwritten(view_of(bytes));
    let holds = match format {
        Format::Asn1 => Holds::Asn1,
        // fewer are as often a digest
        Format::Cbor if format.read(bytes).items.len() > 2 => Holds::Cbor,
        Format::Cbor => return,
    };
    // what a digest's length says of CBOR in a file (`encoded::is_items`)
    let digest = holds == Holds::Cbor && [16, 20, 28, 32, 48, 64].contains(&bytes.len());

    let reads = |text: &str, form: Form| {
        let decoded = encoded::decode(text).unwrap_or_else(|| panic!("{form:?}: {text:?}"));
        assert_eq!((decoded.form, decoded.holds), (form, holds), "{text:?}");
        assert!(decoded.bytes == bytes, "{form:?}: {text:?}");
    };
    let in_a_line = |text: &str, form: Form| {
        let line = format!("12:00 INFO body=\"{text}\", done\n");
        let found = encoded::find(&line, &Room::default());
        let at = 17..17 + text.len();
        assert!(
            (found.iter())
                .any(|f| f.range == at && (f.form, f.holds, f.len) == (form, holds, bytes.len())),
            "{found:?} in {line:?}"
        );
    };
    // all told, and one of `forms`, by the input's length, shown: a view takes the longest
    let is_file = |text: &str, form: usize, forms: usize| {
        // the text itself may read as an item, by a rare chance
        if Format::detect(text.as_bytes()).is_none() {
            assert_eq!(encoded::is_items(text), !digest, "{text:?}");
            if bytes.len() % forms == form {
                let shown = view_of(text.as_bytes());
                assert!(unwritten(shown.clone()) == view, "{text:?}");
                assert!(view_of(&to_utf16(text)) == shown, "{text:?}");
            }
        }
    };

    let digits: Vec<String> = bytes.iter().map(|b| format!("{b:02x}")).collect();
    in_a_line(&digits.concat(), Form::Hex);
    in_a_line(&digits.join(":"), Form::Hex);
    // as .NET, `xxd`, C and Postgres write them (ACT-013); the last two in a JSON string too
    let pairs = |n: usize| {
        let words: Vec<String> = digits.chunks(n).map(<[String]>::concat).collect();
        words.join(" ")
    };
    in_a_line(&digits.join("-"), Form::Hex);
    in_a_line(&pairs(1), Form::Hex);
    in_a_line(&pairs(2), Form::Hex);
    for escape in ["\\x", "\\\\x"] {
        for text in [
            format!("{escape}{}", digits.concat()),
            format!("{escape}{}", digits.join(escape)),
        ] {
            reads(&text, Form::Hex);
            in_a_line(&text, Form::Hex);
        }
    }
    // as Python prints them, in a JSON string too (ACT-028)
    for backslash in ["\\", "\\\\"] {
        let text = python(bytes, backslash);
        if text.contains("\\x") {
            // read as one of a JSON string only when it is none of its own
            if backslash.len() == 1 || python(bytes, "\\") != text {
                reads(&text, Form::Hex);
            }
            in_a_line(&text, Form::Hex);
        }
    }
    let rows: Vec<String> = digits.chunks(16).map(|row| row.join(" ")).collect();
    let texts = [
        digits.concat(),
        in_lines(&digits.concat(), 64),
        digits.join(" "),
        digits.join(":"),
        digits.join("-"),
        pairs(2),
        format!("0x{}", digits.join(", 0x")),
        rows.join("\n"),
    ];
    for (form, text) in texts.iter().enumerate() {
        reads(text, Form::Hex);
        is_file(text, form, texts.len());
    }

    let text = to_base64(bytes);
    let has = |of: fn(&u8) -> bool| text.as_bytes().iter().any(of);
    // hex is tried first, and base64 in one case is a name
    let told = hex::decode(text.as_bytes()).is_none()
        && has(u8::is_ascii_uppercase)
        && has(u8::is_ascii_lowercase);
    if told {
        in_a_line(&text, Form::Base64);
        // with a name stuck to it (ACT-014), which may be read with it by a rare chance. Of CBOR only what has a
        // map counts then, so DER is asked for
        if format == Format::Asn1 {
            for name in ["key_", "my-key-"] {
                let line = format!("body=\"{name}{text}\"");
                let found = encoded::find(&line, &Room::default());
                let from = 6 + name.len();
                assert!(
                    found.iter().any(|f| f.range.end == from + text.len()),
                    "{found:?} in {line:?}"
                );
            }
        }
        let texts = [text.clone(), in_lines(&text, 64), in_lines(&text, 76)];
        for (form, text) in texts.iter().enumerate() {
            reads(text, Form::Base64);
            is_file(text, form, texts.len());
        }
        // as a JSON string or a URL has it, its line ends and letters escaped (ACT-012)
        let lines = in_lines(&text, 64);
        let escaped = [
            lines.replace('\n', "\\n"),
            lines.replace('\n', "\\r\\n").replace('/', "\\/"),
            (lines.replace('\n', "%0A").replace('+', "%2B"))
                .replace('/', "%2F")
                .replace('=', "%3D"),
        ];
        for text in &escaped {
            reads(text, Form::Base64);
            in_a_line(text, Form::Base64);
        }
    }

    if format == Format::Asn1 {
        let block = |end: &str| {
            let body = in_lines(&text, 64).replace('\n', end);
            format!("-----BEGIN X Y-----{end}{body}{end}-----END X Y-----")
        };
        // the last three as programs have it, a string a line (ACT-015)
        for end in [
            "\n",
            "\r\n",
            "\\n",
            "\\n\"\n    \"",
            "\\n' +\n  '",
            "\\n\\\n",
        ] {
            reads(&block(end), Form::Pem);
            in_a_line(&block(end), Form::Pem);
        }
        let whole = block("\n");
        assert!(pem::starts_der(whole.as_bytes()));
        let after = format!("Certificate:\n  of: x\n{whole}\n");
        assert!(encoded::begins_pem(after.as_bytes()));
        taken(after.as_bytes(), Some(&["-", "a.pem", "a.crt", "NOTES"]));
        // a byte order mark before it, and broken blocks between two of it, hide none (ACT-016)
        let bad = whole.replacen("-----\n", "-----\n*", 1);
        let begun = "-----BEGIN Z-----";
        // and one that another's line ends (ACT-030)
        let other = whole.replace("END X Y", "END X");
        let bundle = format!("\u{feff}{whole}\n{bad}\n{begun}\n{other}\n{whole}");
        assert!(pem::starts_der(bundle.as_bytes()));
        let blocks = pem::blocks(bundle.as_bytes());
        let read: Vec<_> = (blocks.iter())
            .map(|b| (b.bytes == bytes, b.broken))
            .collect();
        let line = whole.lines().count() + 2;
        let end = 3 * whole.lines().count() + 1;
        let expected = [
            (true, None),
            (false, Some(pem::Broken::Line(line))),
            (false, Some(pem::Broken::NoEnd)),
            (true, Some(pem::Broken::End(end))),
            (true, None),
        ];
        assert_eq!(read, expected, "{bundle:?}");
    }
}

/// What ada hands to `ada-hex` for what is written in it: a text that may be so from its start, and that
/// `ada-hex` then reads as items. `sure` names files it's taken from.
fn taken(input: &[u8], sure: Option<&[&str]>) {
    // the rules ask whether the program is there: a file of its name does
    static PROGRAM: Once = Once::new();
    PROGRAM.call_once(|| {
        let dir = std::env::temp_dir().join(format!("ada-fuzz-view-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("scratch dir");
        let program = dir.join("ada-hex");
        std::fs::write(&program, "").expect("scratch file");
        let runs = std::os::unix::fs::PermissionsExt::from_mode(0o755);
        std::fs::set_permissions(&program, runs).expect("a mode");
        // SAFETY: the first input's, and libFuzzer runs inputs on one thread
        unsafe { std::env::set_var("PATH", dir) };
    });
    for name in ["-", "a.pem", "a.KEY", "a.crt", "a.md", "a.log", "NOTES"] {
        let path = Path::new(name);
        let _ = hexview::takes(path, input, None);
        let takes = hexview::takes_text(path, input, None);
        if sure.is_some_and(|names| names.contains(&name)) {
            assert!(takes, "{name}: {:?}", String::from_utf8_lossy(input));
        }
        // a block's first letters say that it is DER, whatever comes after them
        let starts = pem::starts_der(input);
        if takes {
            assert!(hexview::may_take_text(path, input, None), "{name}");
        }
        // its start never says that it is text, when it is written so or CBOR (ACT-025)
        let is_cbor = matches!(input, [0x81..=0xdb, ..]) && Format::Cbor.is_one(input);
        let items = takes && encoded::may_be_items(input);
        if items || !starts && is_cbor && hexview::takes(path, input, None) {
            let size = Some(input.len() as u64);
            // enough of a text for `may_take_text`: a preview's start is 64 KiB at least
            let blanks = input.len() - ada_tlv::without_bom(input).trim_ascii_start().len();
            for end in [input.len() / 2, input.len() - 1] {
                if end >= blanks + 32 {
                    let told = hexview::tell_start(path, &input[..end], size, None);
                    assert!(told != hexview::Told::Text, "{name}, {end}: {input:02x?}");
                }
            }
        }
        if takes || starts {
            let mut out = Vec::new();
            show(name, input, None, &mut Writer::new(&mut out)).unwrap();
            let text = String::from_utf8(out).unwrap();
            let title = text[view::header(&text).unwrap().len..].lines().next();
            let title = title.unwrap_or_default();
            assert!(
                title.contains("  ASN.1") || title.contains("  CBOR"),
                "{name}: {title:?}"
            );
        }
    }
}

/// The view `text` printed, wrapped and cut, at a width of its own: the same without its links (PRN-017).
fn printed(text: &str, theme: &Theme) {
    let text: Text = text.into();
    let [doc, unlinked] = [hexview::doc(&text), hexview::printed(&text)];
    for code_wrap in [true, false] {
        let params = LayoutParams {
            width: (text.len() % 160) as u16 + 1,
            max_width: None,
            table_mode: TableMode::Auto,
            properties: Default::default(),
            code_wrap,
            code_labels: false,
            bare: text.len() & 1 == 0,
            line_numbers: LineNumbers::Code,
            glyphs_gen: theme.glyphs.generation(),
            images: None,
        };
        let opts = Options {
            align: None,
            rows: Some(200),
            images: None,
            matches: None,
            gutter: None,
        };
        let out = print::render(&doc, theme, FileType::VIEW.params(params), opts);
        assert!(!out.contains('\u{fffd}') || text.contains('\u{fffd}'));
        assert!(out == print::render(&unlinked, theme, FileType::VIEW.params(params), opts));
    }
}

/// `bytes` as Python prints them, each backslash written `backslash`.
fn python(bytes: &[u8], backslash: &str) -> String {
    let shown: String = (bytes.iter())
        .map(|b| match b {
            b'\\' => backslash.repeat(2),
            b'\'' => format!("{backslash}'"),
            // JSON's own
            b'"' if backslash.len() == 2 => "\\\"".to_owned(),
            b'\n' => format!("{backslash}n"),
            b' '..=b'~' => char::from(*b).to_string(),
            _ => format!("{backslash}x{b:02x}"),
        })
        .collect();
    format!("b'{shown}'")
}

/// `text` as Windows' tools write it, a mark first.
fn to_utf16(text: &str) -> Vec<u8> {
    let marked = format!("\u{feff}{text}");
    marked.encode_utf16().flat_map(u16::to_le_bytes).collect()
}

/// `text` in base64 of UTF-16 with a byte order mark (ACT-015) reads as the text its UTF-8 does, and so does a
/// file of it, but for one that is told as none (ACT-028).
fn in_utf16(text: &str) {
    // a mark in the text is one of its own; what holds an item, or hex, is no text
    let bytes = to_utf16(text);
    match utf16::decode(&bytes) {
        Some(read) => assert_eq!(read, text),
        None => assert!(text.contains(['\0', '\u{fffe}', '\u{ffff}']), "{text:?}"),
    }
    // its UTF-8 would lose a mark that starts it, as UTF-16's own is lost (PAR-029)
    let text = text.trim_start_matches('\u{feff}');
    let [plain, wide] = [text.as_bytes(), &to_utf16(text)].map(to_base64);
    let [plain, wide] = [&plain, &wide].map(|text| encoded::decode(text));
    let (Some(plain), Some(wide)) = (plain, wide) else {
        return;
    };
    let is_text = |d: &encoded::Decoded| {
        let is_text = matches!(d.holds, Holds::Text | Holds::Json | Holds::Xml | Holds::Pem);
        d.form == Form::Base64 && is_text
    };
    if is_text(&plain) && is_text(&wide) {
        assert_eq!(plain.text(), wide.text());
    }
}

/// `text` with each of its bytes percent-encoded (ACT-035), a query's value too, and as a JSON string (ACT-033):
/// what is found is all of it, and says the same.
fn with_escapes(text: &str) {
    let percents: String = text.bytes().map(|b| format!("%{b:02X}")).collect();
    let one = |line: &str, form: Form| {
        // a string of a line or two is none, but what is in it may be
        let mut found = encoded::texts(line, &Room::default()).into_iter();
        let found = found.find(|found| found.form == form)?;
        let decoded = encoded::decode(&line[found.range.clone()]).expect("found");
        Some((found, decoded))
    };
    let shows = one(&format!("at {percents} on"), Form::Percent).map(|(found, decoded)| {
        assert_eq!(found.range, 3..3 + percents.len(), "{text:?}");
        assert_eq!(decoded.bytes, text.as_bytes());
    });
    if shows.is_some() {
        let line = format!("at /x?a=1&b={percents} on");
        let (found, decoded) = one(&line, Form::Percent).expect("found alone");
        assert_eq!((found.range.start, found.holds), (5, Holds::Query));
        assert_eq!(decoded.bytes, format!("a=1&b={text}").as_bytes());
        assert!(decoded.pretty().unwrap().starts_with("a = 1\nb = "));
    }
    let string: String = (text.chars())
        .map(|c| match c {
            '"' | '\\' => format!("\\{c}"),
            '\n' => "\\n".to_owned(),
            c if c < ' ' => format!("\\u{:04x}", u32::from(c)),
            c => c.to_string(),
        })
        .collect();
    let lines = text.trim();
    // what is encoded itself, or JSON or XML, is found as that
    let line = format!("at \"{string}\" on");
    let is_xml = |f: &xml::Found| f.escaped && f.range == (3..5 + string.len());
    let is_other = pem::starts_der(lines.as_bytes())
        || json::is_value(lines)
        || xml::find(&line).iter().any(is_xml)
        || encoded::decode(lines).is_some();
    match one(&line, Form::String) {
        Some((found, decoded)) => {
            assert_eq!(found.range, 3..5 + string.len(), "{text:?}");
            assert_eq!(decoded.bytes, text.as_bytes());
        }
        // it is text that shows, as the other says
        None if shows.is_some() => {
            assert!(is_other || lines.matches('\n').count() < 2, "{text:?}");
        }
        None => {}
    }
}

/// What is almost JSON in `text` (ACT-036): each is written out, its letters as they were.
fn objects(text: &str) {
    let json = json::find(text);
    let letters = |text: &str| -> String { text.split_ascii_whitespace().collect() };
    let mut from = 0;
    for range in object::find(text, &json, false) {
        assert!(from <= range.start && range.start < range.end, "{range:?}");
        from = range.end;
        assert!(json.iter().all(|j| j.range != range), "{range:?}");
        let span = &text[range];
        let pretty = object::pretty(span).unwrap_or_else(|e| panic!("{e:?}: {span:?}"));
        // one with its quotes escaped is written as its string says it
        if !span.contains('\\') {
            assert_eq!(letters(&pretty), letters(span));
        }
        // a quote whose other is on another line is an apostrophe, and none once the two are on one
        if !span.contains(['\\', '\'', '`']) {
            assert_eq!(object::pretty(&pretty).as_ref(), Ok(&pretty), "{span:?}");
        }
        let _ = object::lang(&pretty);
    }
    // in the strings of JSON too
    for range in object::find(text, &json, true) {
        assert!(object::pretty(&text[range.clone()]).is_ok(), "{range:?}");
    }
}

/// The XML in `text` (ACT-037), and `text` when it is one element, are written out with their letters as they were,
/// and the same again; `text` as a file of it on a few long lines too.
fn elements(text: &str) {
    let letters = |text: &str| -> String { text.split_ascii_whitespace().collect() };
    let written = |span: &str| {
        let pretty = xml::pretty(span).unwrap_or_else(|e| panic!("{e:?}: {span:?}"));
        assert_eq!(xml::pretty(&pretty).as_ref(), Ok(&pretty), "{span:?}");
        assert!(xml::is_value(&pretty), "{span:?}");
        pretty
    };
    let mut from = 0;
    for found in xml::find(text) {
        let range = found.range;
        assert!(from <= range.start && range.start < range.end, "{range:?}");
        from = range.end;
        let span = &text[range];
        let pretty = written(span);
        if !found.escaped {
            assert_eq!(letters(&pretty), letters(span));
        }
    }
    let is_value = xml::is_value(text);
    if is_value {
        assert_eq!(letters(&written(text)), letters(text));
    }
    // a dense one has a label for all of it, and its view none
    if let Some(root) = xml::dense(text) {
        assert!(is_value && xml::is_value(&text[root]), "{text:?}");
        assert_eq!(xml::dense(&written(text)), None, "{text:?}");
    }
}

/// `text` as minified code (ACT-038), which it seldom is: it is written out all the same, its letters as they were,
/// and so is what comes out.
fn broken(text: &str) {
    let letters = |text: &str| -> String { text.split_ascii_whitespace().collect() };
    for lang in [Lang::JavaScript, Lang::Css] {
        let _ = code::is_dense(lang, text);
        // brackets nested thousands deep take more than there may be
        let Ok(pretty) = code::pretty(lang, text) else {
            assert!(text.len() > 4096, "{text:?}");
            continue;
        };
        assert_eq!(letters(&pretty), letters(text), "{lang:?}");
        if let Ok(again) = code::pretty(lang, &pretty) {
            assert_eq!(letters(&again), letters(text), "{lang:?}, again");
        }
    }
}

/// `bytes` compressed, in base64, once and twice over, and in hex, are found in a line as what they are compressed
/// as, and are themselves inflated (ACT-034).
fn compressed(bytes: &[u8]) {
    let zlib = fdeflate::compress_to_vec(bytes);
    let deflate = &zlib[2..zlib.len() - 4];
    let head = [0x1f, 0x8b, 8, 0, 0, 0, 0, 0, 0, 0xff];
    let sum = crc32fast::hash(bytes).to_le_bytes();
    let len = (bytes.len() as u32).to_le_bytes();
    let gzip = [&head[..], deflate, &sum, &len].concat();
    for (packed, written) in [(Packed::Gzip, gzip), (Packed::Zlib, zlib)] {
        // these start with a letter in each case (`H4`, `eA`), and no hex has the first
        let digits: String = written.iter().map(|b| format!("{b:02x}")).collect();
        let once = to_base64(&written);
        let again = to_base64(once.as_bytes());
        for (form, twice, text) in [
            (Form::Base64, false, once),
            (Form::Base64, true, again),
            (Form::Hex, false, digits),
        ] {
            let is = (form, twice, Some(packed));
            let line = format!("12:00 INFO body=\"{text}\", done\n");
            let found = encoded::find(&line, &Room::default());
            let found = found.iter().find(|f| f.range == (17..17 + text.len()));
            let told = found.is_some_and(|f| (f.form, f.twice, f.packed) == is);
            // nothing to show, which hex is the bytes of all the same
            assert_eq!(told, !bytes.is_empty(), "{found:?} in {line:?}");
            if told {
                let decoded = encoded::decode(&text).expect("found");
                assert_eq!((decoded.form, decoded.twice, decoded.packed), is);
                assert!(decoded.bytes == bytes, "{packed:?}: {text:?}");
            }
        }
    }
    // a stream that nobody wrote: libFuzzer's build of the decoder passes over zlib's checksum
    let stream = [&[0x78, 0x01], bytes, &[0; 4]].concat();
    for text in [to_base64(&stream), to_base64(bytes)] {
        if let Some(decoded) = encoded::decode(&text)
            && let Some(packed) = decoded.packed
        {
            assert!(!decoded.bytes.is_empty() && decoded.bytes.len() <= 64 << 20);
            let is_xml = matches!(decoded.holds, Holds::Xml | Holds::Text)
                && decoded.bytes.starts_with(b"<");
            assert!(packed != Packed::Deflate || is_xml, "{text:?}");
        }
    }
}

/// `bytes`, when they are all of an image, in base64 and in hex are found in a line as one, and are themselves decoded
/// (ACT-040).
fn pictured(bytes: &[u8]) {
    let Some(ext) = images::whole_ext(bytes) else {
        return;
    };
    let digits: String = bytes.iter().map(|b| format!("{b:02x}")).collect();
    for (form, text) in [(Form::Base64, to_base64(bytes)), (Form::Hex, digits)] {
        let line = format!("12:00 INFO photo=\"{text}\", done\n");
        let found = encoded::find(&line, &Room::default());
        let is_it = |f: &Found| {
            let (range, holds) = (18..18 + text.len(), Holds::Image(ext));
            f.range == range && (f.form, f.holds, f.len) == (form, holds, bytes.len())
        };
        assert!(found.iter().any(is_it), "{found:?} in {line:?}");
        assert!(encoded::decode(&text).expect("found").bytes == bytes);
    }
}

/// What is found encoded in `text`, and in all of it.
fn encoded_in(text: &str) {
    let again = |found: &Found| {
        let span = &text[found.range.clone()];
        let decoded = encoded::decode(span).unwrap_or_else(|| panic!("{found:?}: {span:?}"));
        assert_eq!(
            (
                decoded.form,
                decoded.packed,
                decoded.twice,
                decoded.holds,
                decoded.bytes.len()
            ),
            (
                found.form,
                found.packed,
                found.twice,
                found.holds,
                found.len
            ),
            "{span:?}"
        );
        // what is offered as text is
        if matches!(
            found.holds,
            Holds::Json | Holds::Xml | Holds::Text | Holds::Pem
        ) {
            assert!(decoded.text().is_some(), "{span:?}");
            assert!(decoded.pretty().is_ok(), "{span:?}");
        }
    };
    // what is in a text with escapes is found apart from it (ACT-033, ACT-035)
    let room = Room::default();
    for all in [encoded::find(text, &room), encoded::texts(text, &room)] {
        let mut from = 0;
        for found in all {
            assert!(from <= found.range.start && found.range.start < found.range.end);
            from = found.range.end;
            again(&found);
        }
    }
    with_escapes(text);
    let whole = encoded::whole(text);
    whole.iter().for_each(again);
    // all of it, or all but a line around it (ACT-015)
    let body = encoded::body(text);
    body.iter().for_each(again);
    assert!(whole.is_none() || whole == body, "{whole:?}, {body:?}");
    in_utf16(text);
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
        static THEME: (Theme, SyntaxTheme) = {
            let theme = Theme::builtin();
            let syntax = SyntaxTheme::new(&theme.syntax);
            (theme, syntax)
        };
    }
    for format in [Format::Asn1, Format::Cbor] {
        tree(data, format);
    }
    // the items kept, and not: one, whose text is UTF-8, and as much of it lacking as was cut
    if Format::Cbor.is_one(data) {
        let read = Format::Cbor.read(data);
        assert!(read.error.is_none() && read.items.iter().filter(|i| i.depth == 0).count() == 1);
        // an array's, a map's or a tag's: what is told by its start
        if matches!(data, [0x81..=0xdb, ..]) {
            let size = Some(data.len() as u64);
            for end in [data.len() / 3, data.len() / 2, data.len() - 1] {
                let start = &data[..end];
                assert!(
                    start.is_empty() || Format::may_be_cbor(start, size),
                    "at {end}"
                );
            }
        }
    }
    // what recognizes them, and the texts they are kept as
    let _ = (Format::detect(data), Format::of_file(Some("cer"), data));
    let _ = (
        pem::starts_der(data),
        pem::blocks(data),
        base64::decode(data),
        hex::decode(data),
    );
    written(data);
    // a SEQUENCE around the input, whatever that is: told by its length alone
    let mut around = vec![0x30, 0x82];
    around.extend((data.len() as u16).to_be_bytes());
    around.extend(data);
    written(&around);
    compressed(data);
    pictured(data);
    taken(data, None);
    searched(data);
    THEME.with(|(theme, syntax)| {
        views(data, syntax);
        printed(&view_of(data), theme);
        if let Ok(text) = std::str::from_utf8(data) {
            encoded_in(text);
            objects(text);
            elements(text);
            broken(text);
            document(text, syntax);
            let claimed = format!("{}{text}", view::MAGIC);
            document(&claimed, syntax);
            printed(&claimed, theme);
        }
    });
});
