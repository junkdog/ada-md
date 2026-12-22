//! Files that aren't text, as `ada-hex` shows them (ACT-006, ADR-54): a binary of its own that writes a
//! view, the tree of what a file holds and its bytes as hex, which ada styles and links as a document.
//!
//! A view is text ([`ada_hex::view`]), so it goes the way a file's text does: loaded, recorded and reloaded as
//! the text of the file it is of. Its document is one code block, [`LANG`], whose text is the view's without
//! what styles and links it, which the highlighting reads (as text in its own colors is held, FEAT-022).

use std::ffi::OsStr;
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::{env, fs, thread};

use ada_hex::view::{self, Geometry, Line, Sink, Style, To, Writer};
use ada_tlv::{Format, pem};

use crate::doc::{BlockKind, CodeLink, Doc, ImageSize, LinkId, LinkKind, LinkRef, content_hash};
use crate::filetype::{self, FileType};
use crate::highlight::{Rule, SyntaxTheme};
use crate::text::Text;
use crate::utf8;
use crate::{encoded, sniff};

/// The language of a view's block.
pub const LANG: &str = "Bytes";

/// The binary that writes the views.
const PROGRAM: &str = "ada-hex";

/// The most of a view that is read: 64 MiB, the bytes of a file of ~8 MiB. The rest isn't shown.
const MAX_VIEW: usize = if cfg!(test) { 4 << 10 } else { 64 << 20 };

/// A file of this many bytes or more is looked at before it's read whole: a binary one needn't be.
const LARGE: u64 = 1 << 20;

/// The most text that is looked at for the bytes written in it (ACT-010): `ada-hex` makes no tree of more.
const MAX_TEXT: usize = ada_hex::TREE_MAX;

/// How much of a text is looked at for a block of PEM after other text: `openssl` writes the numbers of a
/// 4096-bit key out in 8 KB before its block.
const BEFORE_PEM: usize = 16 << 10;

/// What a view's document has beside its lines.
#[derive(Debug, Default)]
pub struct View {
    /// Where the bytes show.
    pub bytes: Option<Geometry>,
    /// Where each link leads, by [`LinkId`].
    to: Vec<To>,
    /// The lines `o` lists.
    pub outline: Vec<Listed>,
}

/// A line of the outline.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Listed {
    /// The line, from 0, and the byte of it its item starts at.
    pub line: u32,
    pub start: u32,
    pub level: u16,
}

impl View {
    pub fn to(&self, link: LinkId) -> Option<To> {
        self.to.get(link as usize).copied()
    }
}

/// Whether `text` is a view.
pub fn is_view(text: &str) -> bool {
    text.starts_with(view::MAGIC)
}

/// Whether `bytes`, the start of an input, start a view: one `ada-hex --view` was piped from.
pub fn is_view_of(bytes: &[u8]) -> bool {
    bytes.starts_with(view::MAGIC.as_bytes())
}

/// The document of the view `text`, which its block shares.
pub fn doc(text: &Text) -> Doc {
    let header = view::header(text).unwrap_or_default();
    let body = &text[header.len..];
    let mut shown = String::with_capacity(body.len() / 2);
    let mut found = View {
        bytes: header.bytes,
        ..View::default()
    };
    let (mut links, mut code_links) = (Vec::new(), Vec::new());
    for (i, line) in body.split_inclusive('\n').enumerate() {
        let (line, end) = match line.strip_suffix('\n') {
            Some(line) => (line, "\n"),
            None => (line, ""),
        };
        let (n, fields) = (i as u32, view::fields(line));
        let mut first = None;
        for link in fields.links() {
            first.get_or_insert(link.start);
            code_links.push(CodeLink {
                link: links.len() as LinkId,
                line: n,
                start: link.start,
                end: link.end,
            });
            links.push(LinkRef {
                dest: "".into(),
                title: "".into(),
                kind: LinkKind::View,
                src_line: n + 1,
                size: ImageSize::NONE,
            });
            found.to.push(link.to);
        }
        if let Some(level) = fields.level() {
            let blank = fields.text.len() - fields.text.trim_start().len();
            found.outline.push(Listed {
                line: n,
                start: first.unwrap_or(blank as u32),
                level,
            });
        }
        shown.push_str(fields.text);
        shown.push_str(end);
    }
    let mut doc = crate::doc::file::code_of(shown.into(), Some(LANG));
    if let Some(BlockKind::Code(code)) = doc.blocks.first_mut().map(|b| &mut b.kind) {
        code.hash = content_hash(text);
        code.colors = Some(text.clone());
    }
    (doc.links, doc.code_links) = (links, code_links);
    doc.view = Some(Box::new(found));
    doc
}

/// Styles a view's lines: the theme's rule for each scope its runs name.
pub struct Styles(Vec<Rule>);

impl Styles {
    /// The styles of the view `text`, and its lines.
    pub fn new<'a>(text: &'a str, theme: &SyntaxTheme) -> (Styles, &'a str) {
        let header = view::header(text).unwrap_or_default();
        let rules = header.scopes.iter().map(|scope| theme.rule(&[scope]));
        (Styles(rules.collect()), &text[header.len..])
    }

    /// The runs of `line`, each its end and its rule.
    pub fn runs<'a>(&'a self, line: &'a str) -> impl Iterator<Item = (u32, Rule)> + 'a {
        view::fields(line).runs().map(|(end, scope)| {
            let rule = scope.and_then(|s| self.0.get(s)).copied();
            (end, rule.unwrap_or(Rule(Rule::NONE)))
        })
    }
}

/// Whether the file `path`, `bytes` of it read (all, or its start), shows as a view: one that `-l` asks one
/// of, or one that isn't text or is DER in PEM, unless `-l` names a type. What only all of a text tells
/// is [`takes_text`]'s.
pub fn takes(path: &Path, bytes: &[u8], forced: Option<FileType>) -> bool {
    if let Some(forced) = forced {
        return forced.view_format().is_some();
    }
    let extension = path.extension().and_then(OsStr::to_str);
    filetype::is_binary(bytes)
        || Format::of_file(extension, bytes).is_some()
        // text, which shows as it is without the program
        || pem::starts_der(bytes) && program().is_some()
}

/// Whether the file `path`, all of whose bytes are `text`, shows as a view for what is written in it
/// (ACT-010): DER, CBOR or PEM in base64 or hex and nothing else, or PEM after other text
/// (`is_around_pem`). Not when `-l` names a type, and not without the program, as the text shows as it is.
pub fn takes_text(path: &Path, text: &[u8], forced: Option<FileType>) -> bool {
    forced.is_none() && holds_items(path, text) && program().is_some()
}

/// Whether [`takes_text`] may take the file `path`, which starts with `start`, once all of it is read.
pub fn may_take_text(path: &Path, start: &[u8], forced: Option<FileType>) -> bool {
    forced.is_none()
        && start.len() <= MAX_TEXT
        && (encoded::may_be_items(start) || is_around_pem(path, start))
        && program().is_some()
}

/// [`takes_text`], whether or not the program is there.
fn holds_items(path: &Path, text: &[u8]) -> bool {
    if text.len() > MAX_TEXT {
        return false;
    }
    let items = encoded::may_be_items(text);
    if !items && !is_around_pem(path, text) {
        return false;
    }
    std::str::from_utf8(text).is_ok_and(|text| match items {
        true => encoded::is_items(text),
        false => encoded::has_pem(text.as_bytes()),
    })
}

/// Whether the text of the file `path`, which starts with `start`, is there for the PEM that comes after some
/// of it, as in what `openssl x509 -text` and `openssl s_client` write and in a bundle with comments: a file
/// named as certificates and keys are, or one whose name says nothing, stdin among them, when its text isn't
/// a log's, a diff's, a note's or code (the user, 2026-12-22). In any other the block is a part of the text.
fn is_around_pem(path: &Path, start: &[u8]) -> bool {
    let named = path.extension().and_then(OsStr::to_str).map(|ext| {
        ["pem", "key"].iter().any(|e| ext.eq_ignore_ascii_case(e))
            || Format::by_extension(ext) == Some(Format::Asn1)
    });
    let start = &start[..start.len().min(BEFORE_PEM)];
    match named {
        Some(named) => named && encoded::begins_pem(start),
        None => {
            encoded::begins_pem(start)
                && FileType::by_path(path).is_none()
                && !is_told(&String::from_utf8_lossy(start))
        }
    }
}

/// What `openssl` starts the text it writes over a block of PEM with: `x509`, `req` and `crl`, `rsa` and `pkey`
/// with `-text`, `s_client` with its errors or without, and `pkcs12`.
const OPENSSL: [&str; 9] = [
    "Certificate:",
    "Certificate Request:",
    "Certificate Revocation List",
    "Private-Key: (",
    "Public-Key: (",
    "CONNECTED(",
    "Connecting to ",
    "depth=",
    "Bag Attributes",
];

/// Whether `text`, which has PEM in it, is of a type that its contents tell. What `openssl` writes isn't, whatever
/// it reads as: its fields are YAML's keys, and its rules a note's.
fn is_told(text: &str) -> bool {
    let start = text.trim_start();
    if OPENSSL.iter().any(|line| start.starts_with(line)) {
        return false;
    }
    sniff::sniff(text).is_some() || is_log_around(text)
}

/// Whether `text` is a log but for the lines of its blocks of PEM, which outnumber its own.
fn is_log_around(text: &str) -> bool {
    let mut inside = false;
    let around = text.split_inclusive('\n').filter(|line| {
        let (begins, was) = (line.starts_with("-----BEGIN "), inside);
        inside = begins || inside && !line.starts_with("-----END ");
        !begins && !was
    });
    let around: String = around.collect();
    let log = FileType::Text {
        lang: Some(ada_parse::Lang::Log.label()),
    };
    sniff::sniff(&around) == Some(log)
}

/// Whether the file `path` is a large one that shows as a view, told before it's read whole.
pub fn takes_large(path: &Path, forced: Option<FileType>) -> bool {
    if forced.is_some_and(|t| t.view_format().is_some()) {
        return true;
    }
    let sample = || {
        let mut sample = Vec::new();
        let file = fs::File::open(path)?;
        file.take(filetype::BINARY_SAMPLE as u64)
            .read_to_end(&mut sample)?;
        io::Result::Ok(sample)
    };
    forced.is_none()
        && fs::metadata(path).is_ok_and(|m| m.is_file() && m.len() >= LARGE)
        && sample().is_ok_and(|sample| filetype::is_binary(&sample))
}

/// `ada-hex` beside ada's own binary, else on `$PATH`.
fn program() -> Option<PathBuf> {
    let name = format!("{PROGRAM}{}", env::consts::EXE_SUFFIX);
    let beside = env::current_exe().ok();
    let beside = beside.as_deref().and_then(Path::parent).map(Path::to_owned);
    let path = env::var_os("PATH").unwrap_or_default();
    (beside.into_iter().chain(env::split_paths(&path)))
        // an empty entry of `$PATH`, or a relative one, would be a file of the directory ada is in
        .filter(|dir| dir.is_absolute())
        .map(|dir| dir.join(&name))
        .find(|program| program.is_file())
}

/// The view of the file `path`, as `-l` asks for it; its first `lines` lines at least, when a preview needs no
/// more. Without `ada-hex`, a view that says so.
pub fn show(path: &Path, forced: Option<FileType>, lines: Option<usize>) -> Result<String, String> {
    match program() {
        Some(program) => {
            let format = forced.and_then(FileType::view_format);
            run(&program, Input::File(path), format, lines)
        }
        None => {
            let size = fs::metadata(path).map_err(|e| e.to_string())?.len();
            Ok(placeholder(path, size))
        }
    }
}

/// The view of `bytes`, named `name`, read as `format`, `ada-hex`'s name of it.
pub fn show_bytes(name: &str, bytes: &[u8], format: &str) -> Result<String, String> {
    let program = program().ok_or("ada-hex shows bytes: cargo install ada-hex")?;
    run(&program, Input::Bytes { name, bytes }, Some(format), None)
}

/// What a view is written of.
#[derive(Clone, Copy)]
enum Input<'a> {
    File(&'a Path),
    /// Bytes the program is handed on its stdin.
    Bytes {
        name: &'a str,
        bytes: &'a [u8],
    },
}

/// What shows of the binary file `path`, of `size` bytes, without `ada-hex`.
fn placeholder(path: &Path, size: u64) -> String {
    let name = path.file_name().unwrap_or(path.as_os_str());
    let plural = if size == 1 { "" } else { "s" };
    let mut title = Line::default();
    title.add(Style::Heading, &view::shown(&name.to_string_lossy()));
    title.add(Style::Dim, &format!("  binary file, {size} byte{plural}"));
    let mut hint = Line::default();
    hint.add(Style::Plain, "ada-hex shows what it holds: ");
    hint.add(Style::Text, "cargo install ada-hex");
    let mut out = Vec::new();
    let mut writer = Writer::new(&mut out);
    // written to memory
    let _ = writer.begin(None);
    for line in [&title, &Line::default(), &hint] {
        let _ = writer.line(line);
    }
    utf8::lossy(out)
}

/// The view `program` writes of `input`, read as `format`.
fn run(
    program: &Path,
    input: Input,
    format: Option<&str>,
    lines: Option<usize>,
) -> Result<String, String> {
    let failed = |e: io::Error| format!("{PROGRAM}: {e}");
    let mut command = Command::new(program);
    command.arg("--view");
    if let Some(format) = format {
        command.args(["-f", format]);
    }
    let (stdin, bytes) = match input {
        Input::File(path) => {
            command.arg("--").arg(path);
            (Stdio::null(), None)
        }
        Input::Bytes { name, bytes } => {
            command.args(["--name", name, "-"]);
            (Stdio::piped(), Some(bytes))
        }
    };
    let mut child = command
        .stdin(stdin)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(failed)?;
    let mut read = Vec::new();
    let (to, out) = (child.stdin.take(), child.stdout.take());
    let whole = thread::scope(|scope| {
        // beside the reading, as the program writes before it has read all
        if let Some((mut to, bytes)) = to.zip(bytes) {
            // one that stops reading says why itself
            scope.spawn(move || to.write_all(bytes));
        }
        let whole = match out {
            Some(out) => read_view(out, &mut read, lines),
            None => Ok(true),
        };
        if !matches!(whole, Ok(true)) {
            let _ = child.kill();
        }
        whole
    });
    let ended = child.wait_with_output().map_err(failed)?;
    if whole.map_err(failed)? && !ended.status.success() {
        let said = String::from_utf8_lossy(&ended.stderr);
        let said = said.lines().next().unwrap_or("it failed");
        let said = said.trim_start_matches("ada-hex: ");
        return Err(format!("{PROGRAM}: {}", view::shown(said)));
    }
    let text = utf8::lossy(read);
    match is_view(&text) {
        true => Ok(text),
        false => Err(format!(
            "{PROGRAM}: {} is of another version than ada",
            program.display()
        )),
    }
}

/// Read a view from `out`: whether to its end, not to its first `lines` lines or [`MAX_VIEW`], where a line
/// says that there is more.
fn read_view(mut out: impl Read, read: &mut Vec<u8>, lines: Option<usize>) -> io::Result<bool> {
    // the header's lines come before the view's
    let mut left = lines.map(|n| n.saturating_add(4));
    let mut chunk = vec![0; 64 << 10];
    loop {
        let n = match out.read(&mut chunk) {
            Ok(0) => return Ok(true),
            Ok(n) => n,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(e),
        };
        read.extend_from_slice(&chunk[..n]);
        if let Some(left) = &mut left {
            *left = left.saturating_sub(memchr::memchr_iter(b'\n', &chunk[..n]).count());
        }
        let long = read.len() > MAX_VIEW;
        if long || left == Some(0) {
            let end = memchr::memrchr(b'\n', read).map_or(0, |nl| nl + 1);
            read.truncate(end);
            if long {
                let mut more = Line::default();
                more.add(Style::Dim, "… the rest isn't shown");
                Writer::new(read).line(&more)?;
            }
            return Ok(false);
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::doc::code_lines;

    /// The view of `bytes`, the file `name`, as `ada-hex` writes it.
    pub(crate) fn view_of(name: &str, bytes: &[u8]) -> String {
        let mut out = Vec::new();
        ada_hex::show(name, bytes, None, &mut Writer::new(&mut out)).unwrap();
        String::from_utf8(out).unwrap()
    }

    /// SEQUENCE { INTEGER 5, OCTET STRING of 40 bytes }.
    pub(crate) fn der() -> Vec<u8> {
        let mut der = vec![0x30, 45, 2, 1, 5, 4, 40];
        der.resize(47, 0xff);
        der
    }

    #[test]
    fn a_view_is_a_block_with_links_and_an_outline() {
        let text: Text = view_of("a.der", &der()).into();
        let doc = doc(&text);
        let blocks = doc.code_blocks();
        let lines: Vec<&str> = blocks[0].lines().collect();
        assert_eq!(lines[0], "a.der  ASN.1  47 bytes");
        assert_eq!(lines[4], "     2  2+1       INTEGER  5");
        assert!(lines[8].starts_with("00000000  30 2d 02 01 05 04 28 ff"));
        assert_eq!(doc.line_count(), lines.len() as u32);
        let view = doc.view.as_ref().unwrap();
        // three items' lines, then three bytes that start them
        assert_eq!((view.to.len(), doc.links.len()), (6, 6));
        assert!(
            matches!(view.to(1), Some(To::Bytes(b)) if (b.start, b.header, b.content) == (2, 2, 1))
        );
        assert_eq!(view.to(4), Some(To::Line(4)));
        assert_eq!(view.to(6), None);
        let listed: Vec<&str> = (view.outline.iter())
            .map(|l| &lines[l.line as usize][l.start as usize..])
            .collect();
        assert_eq!(listed[..2], ["SEQUENCE  2 items", "INTEGER  5"]);
        assert_eq!((listed.len(), listed[3]), (4, "Bytes"));
    }

    #[test]
    fn a_view_that_is_none_is_text() {
        for text in [
            "",
            "ada-view 1",
            "ada-view 1\n",
            "ada-view 1\n\n\n",
            "ada-view 1\n\na\tb\x1f3a\x1f0+1:L9\r\n",
        ] {
            let doc = doc(&text.into());
            let blocks = doc.code_blocks();
            assert_eq!(
                code_lines(&blocks[0].text).count() as u32,
                doc.unit_count,
                "{text:?}"
            );
        }
    }

    #[test]
    fn what_shows_as_a_view() {
        let takes = |name: &str, bytes: &[u8], forced| takes(Path::new(name), bytes, forced);
        assert!(takes("a.bin", b"\x7fELF\0", None));
        assert!(takes("a.der", &der(), None) && takes("unnamed", &der(), None));
        // CBOR without a zero byte: {"a": 1}
        assert!(takes("a.cbor", &[0xa1, 0x61, 0x61, 1], None));
        assert!(!takes("a.cbor", b"plain words\n", None));
        assert!(!takes("a.rs", b"fn main() {}\n", None));
        // -l: a view of any file, and any type of a binary one
        let named = |name| FileType::named(name);
        assert!(takes("a.rs", b"fn main() {}\n", named("hex")));
        assert!(!takes("a.bin", b"\0", named("txt")));
        assert_eq!(named("cbor").and_then(FileType::view_format), Some("cbor"));
        assert_eq!(named("der").and_then(FileType::view_format), Some("asn1"));
        assert_eq!(FileType::DIFF.view_format(), None);
    }

    /// ACT-010: PEM after other text, by the file's name or by what the text is.
    #[test]
    fn text_around_pem() {
        let holds = |name: &str, text: &str| holds_items(Path::new(name), text.as_bytes());
        let der = crate::encoded::tests::DER;
        let pem = format!("-----BEGIN X-----\n{der}\n-----END X-----\n");
        let x509 = format!("Certificate:\n    Data:\n        Version: 3 (0x2)\n{pem}");
        for name in ["-", "stdin", "cert-text", "a.pem", "a.CRT", "site.key"] {
            assert!(holds(name, &x509), "{name}");
        }
        for name in ["a.txt", "a.log", "a.rs", "a.yaml", "Makefile"] {
            assert!(!holds(name, &x509), "{name}");
        }
        // its rules are a note's as well
        let s_client = format!(
            "CONNECTED(00000003)\n---\nCertificate chain\n 0 s:CN=x\n   i:CN=y\n---\nServer certificate\n\
             {pem}subject=CN=x\nissuer=CN=y\n---\nNo client certificate CA names sent\n---\n"
        );
        assert!(holds("-", &s_client));
        // a long key's numbers, past what the sniffers look at
        let numbers = "        00:c2:11:ff:00:00:00:01:\n".repeat(300);
        assert!(holds(
            "-",
            &x509.replace("-----BEGIN", &(numbers + "-----BEGIN"))
        ));
        // a bundle's comments, on stdin
        assert!(holds("-", &format!("# Root\n{pem}\n# Site\n{pem}")));
        // after a byte order mark, and a block that is broken beside one that isn't
        let marked = format!("\u{feff}{pem}");
        assert!(holds("-", &marked) && pem::starts_der(marked.as_bytes()));
        assert!(holds("-", &format!("\u{feff}{der}\n")));
        let broken = format!("# Root\n{}{pem}", pem.replace("\n-----END", "*\n-----END"));
        assert!(holds("-", &broken));
        assert!(view_of("-", broken.as_bytes()).contains("✗ line 3 isn't base64"));
        // text the block is a part of, but in a file named as a certificate
        for text in [
            format!("# A note\n\nThe key:\n\n```\n{pem}```\n"),
            format!("2026-12-22 10:00:00 INFO got\n{pem}2026-12-22 10:00:01 INFO ok\n"),
            format!("diff --git a/x b/x\n--- a/x\n+++ b/x\n@@ -1 +1,4 @@\n x\n{pem}"),
        ] {
            assert!(!holds("-", &text), "{text}");
            assert!(holds("a.pem", &text), "{text}");
        }
        // no DER in it, not at a line's start, or far into the text
        for text in [
            x509.replace("MBEC", "MBAC"),
            x509.replace("-----BEGIN", "> -----BEGIN"),
            format!("{}{pem}", "Some words.\n".repeat(BEFORE_PEM / 12 + 1)),
            // one block in a line, which `ada-hex` doesn't read, and one cut
            format!(
                "some words -----BEGIN X-----\n{der}\n-----END X-----\n-----BEGIN Y-----\nMBE\n"
            ),
        ] {
            assert!(!holds("-", &text) && !holds("a.pem", &text));
        }
        // all of it encoded, whatever it's called, but not when there is more than a tree is made of
        assert!(holds("a.txt", der) && holds("-", der));
        // `ada-hex` reads what ada takes for items: a form feed is a blank to both, and a no-break
        // space to neither
        let fed = format!("\x0c{der}\x0c\n");
        assert!(holds("-", &fed) && view_of("-", fed.as_bytes()).contains("SEQUENCE"));
        assert!(!holds("-", &format!("{der}{}\u{a0}", "\n".repeat(9 << 10))));
        let long = pem.clone() + &" ".repeat(MAX_TEXT);
        assert!(!holds("a.pem", &long));
        // -l says what the file is
        let forced = FileType::named("txt");
        assert!(!takes_text(Path::new("-"), x509.as_bytes(), forced));
        assert!(!may_take_text(Path::new("-"), x509.as_bytes(), forced));
    }

    /// The files of `examples/encoded` open as its README says.
    #[test]
    fn the_examples_of_encoded_data() {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("examples/encoded");
        let readme = fs::read_to_string(dir.join("README.md")).unwrap();
        let mut seen = 0;
        for entry in fs::read_dir(&dir).unwrap() {
            let path = entry.unwrap().path();
            let name = path.file_name().unwrap().to_str().unwrap();
            if name == "README.md" {
                continue;
            }
            seen += 1;
            assert!(readme.contains(&format!("| `{name}` |")), "{name}");
            let bytes = fs::read(&path).unwrap();
            let as_text = ["token.jwt", "feeder.log", "secret.yaml"].contains(&name);
            // as `takes` tells PEM, but for the program
            let is_view = Format::of_file(None, &bytes).is_some()
                || pem::starts_der(&bytes)
                || holds_items(&path, &bytes);
            assert_eq!(is_view, !as_text, "{name}");
            let mut out = Vec::new();
            ada_hex::show(name, &bytes[..], None, &mut Writer::new(&mut out)).unwrap();
            let shown = String::from_utf8(out).unwrap();
            // the title says what it was read as
            let title = &shown[view::header(&shown).unwrap().len..];
            let title = view::fields(title.lines().next().unwrap()).text;
            let tree = title.contains("ASN.1") || title.contains("CBOR");
            assert_eq!(tree, !as_text, "{name}");
        }
        assert_eq!(seen, 15);
    }

    #[test]
    fn without_the_program_a_view_says_what_shows_it() {
        let text = placeholder(Path::new("dir/a.bin"), 1);
        assert!(is_view(&text));
        let doc = doc(&text.into());
        assert_eq!(
            *doc.code_blocks()[0].text,
            *"a.bin  binary file, 1 byte\n\nada-hex shows what it holds: cargo install ada-hex\n"
        );
    }

    #[test]
    fn a_long_view_is_cut_at_a_line() {
        let text = view_of("a.bin", &[7; 4096]);
        assert!(text.len() > MAX_VIEW);
        let mut read = Vec::new();
        assert!(!read_view(text.as_bytes(), &mut read, None).unwrap());
        let read = String::from_utf8(read).unwrap();
        assert!(read.contains("… the rest isn't shown"));
        // a preview's lines, and all of a short one
        let mut read = Vec::new();
        assert!(!read_view(text.as_bytes(), &mut read, Some(5)).unwrap());
        let mut read = Vec::new();
        let short = view_of("a.der", &der());
        assert!(read_view(short.as_bytes(), &mut read, None).unwrap());
        assert_eq!(read, short.as_bytes());
    }

    #[cfg(unix)]
    #[test]
    fn a_program_that_fails_says_why() {
        let sh = |path: &str| {
            let input = Input::File(Path::new("/nonexistent"));
            run(Path::new(path), input, None, None)
        };
        // it writes nothing, or something else, or isn't there
        assert!(sh("/bin/false").unwrap_err().starts_with("ada-hex: "));
        assert!(sh("/bin/echo").unwrap_err().contains("another version"));
        assert!(sh("/nonexistent").is_err());
        // one that reads none of what it is handed
        let bytes = &[7; 1 << 20][..];
        let input = Input::Bytes { name: "x", bytes };
        assert!(run(Path::new("/bin/false"), input, None, None).is_err());
    }
}
