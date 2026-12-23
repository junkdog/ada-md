//! Files that aren't text, as `ada-hex` shows them (ACT-006, ADR-54): a binary of its own that writes a
//! view, the tree of what a file holds and its bytes as hex, which ada styles and links as a document.
//!
//! A view is text ([`ada_hex::view`]), so it goes the way a file's text does: loaded, recorded and reloaded as
//! the text of the file it is of. Its document is one code block, [`LANG`], whose text is the view's without
//! what styles and links it, which the highlighting reads (as text in its own colors is held, FEAT-022).

use std::ffi::OsStr;
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::process::{ChildStderr, ChildStdout, Command, Stdio};
use std::{env, fs, iter, thread};

use ada_hex::view::{self, Bytes, Geometry, Line, Sink, Style, To, Writer};
use ada_tlv::utf16::Decoder;
use ada_tlv::{Format, pem, whole_chars};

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

/// As much of an input as fills the longest view that is read, whatever its bytes: 8 MiB of most, 11.4 of
/// zeros.
pub const ENOUGH: usize = 12 << 20;

/// A file of this many bytes or more is looked at before it's read whole: a binary one needn't be.
const LARGE: u64 = 1 << 20;

/// The most text that is looked at for the bytes written in it (ACT-010): `ada-hex` makes no tree of more.
const MAX_TEXT: usize = ada_hex::TREE_MAX;

/// The bytes that tell what any file is, a tree's most and one more: a file of no more is told by all of it, and
/// a longer one, which shows as hex alone, by so much of its start, however much of it was read.
const TELLS: usize = MAX_TEXT + 1;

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

/// The item of the view `doc` that link `link` is on: the one whose bytes it leads to, or whose line, from the
/// byte it starts at.
pub fn item_of(doc: &Doc, link: LinkId) -> Option<Bytes> {
    let view = doc.view.as_ref()?;
    let bytes = |link| match view.to(link) {
        Some(To::Bytes(bytes)) => Some(bytes),
        _ => None,
    };
    let To::Line(line) = view.to(link)? else {
        return bytes(link);
    };
    let first = doc.code_links.partition_point(|l| l.line < line);
    let on_line = doc.code_links[first..].iter();
    on_line
        .take_while(|l| l.line == line)
        .find_map(|l| bytes(l.link))
}

/// The bytes of `item` as the view `doc` shows them, two digits each and a blank between them; `None` when
/// it doesn't show them all.
pub fn hex_of(doc: &Doc, item: &Bytes) -> Option<String> {
    let shown = doc.view.as_ref()?.bytes?;
    let blocks = doc.code_blocks();
    let text = &blocks.first()?.text;
    let [_, end] = item.ends();
    let mut hex = String::new();
    for line in shown.line_of(item.start)..=shown.line_of(end.checked_sub(1)?) {
        let [(from, to), _] = shown.columns(line, item.start..end)?;
        let start = *doc.line_starts.get(line as usize)?;
        let row = text.get(start as usize..)?.split('\n').next()?;
        for byte in row
            .get(from as usize..to as usize)?
            .split_ascii_whitespace()
        {
            if !hex.is_empty() {
                hex.push(' ');
            }
            hex.push_str(byte);
        }
    }
    (!hex.is_empty()).then_some(hex)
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
    read(text, true)
}

/// [`doc`] for a print, which shows neither its links nor its outline: without them (PRN-017). A link takes about
/// 200 bytes, and a tree of small items has one for every few bytes of its file.
pub fn printed(text: &Text) -> Doc {
    read(text, false)
}

/// The document of the view `text`, its links and its outline too when it's `linked`.
fn read(text: &Text, linked: bool) -> Doc {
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
        shown.push_str(fields.text);
        shown.push_str(end);
        if !linked {
            continue;
        }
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

/// A view's highlighting: the view, whose lines say what styles them, read a line at a time as they're painted
/// (HL-018). Read up front, the runs of a file of 8 MB took a print 84 ms on one thread and half its peak.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Runs {
    /// Shared with the document's block.
    view: Text,
    /// Where each line starts in the view, and last where one after them would; empty without lines.
    starts: Box<[u32]>,
    /// The theme's rule for each scope the runs name.
    rules: Box<[Rule]>,
}

impl Runs {
    /// Those of `view`'s lines, as [`crate::doc::code_lines`] splits them.
    pub fn new(view: &Text, theme: &SyntaxTheme) -> Runs {
        let header = view::header(view).unwrap_or_default();
        let rules = header.scopes.iter().map(|scope| theme.rule(&[scope]));
        let body = &view[header.len..];
        let body = body.strip_suffix('\n').unwrap_or(body);
        let at = |i: usize| (header.len + i) as u32;
        let starts = match body.is_empty() {
            true => Box::default(),
            false => iter::once(at(0))
                .chain(memchr::memchr_iter(b'\n', body.as_bytes()).map(|i| at(i + 1)))
                .chain(iter::once(at(body.len() + 1)))
                .collect(),
        };
        Runs {
            view: view.clone(),
            starts,
            rules: rules.collect(),
        }
    }

    /// How many lines there are.
    pub fn line_count(&self) -> u32 {
        self.starts.len().saturating_sub(1) as u32
    }

    /// Only the first `lines` lines.
    pub fn first(mut self, lines: u32) -> Runs {
        if lines < self.line_count() {
            self.starts = self.starts[..=lines as usize].into();
        }
        self
    }

    /// Line `n`'s runs, each its end and its rule.
    pub fn line(&self, n: u32) -> Option<impl Iterator<Item = (u32, Rule)>> {
        let n = n as usize;
        let (from, next) = (*self.starts.get(n)?, *self.starts.get(n + 1)?);
        let line = &self.view[from as usize..next as usize - 1];
        let line = line.strip_suffix('\r').unwrap_or(line);
        Some(view::fields(line).runs().map(|(end, scope)| {
            let rule = scope.and_then(|s| self.rules.get(s)).copied();
            (end, rule.unwrap_or(Rule(Rule::NONE)))
        }))
    }

    /// About the bytes it keeps: the view too, which outlives a document that is gone.
    pub fn heap_bytes(&self) -> usize {
        self.view.len() + size_of_val(&*self.starts) + size_of_val(&*self.rules)
    }
}

/// Whether the file `path`, all of whose bytes are `bytes`, shows as a view: one that `-l` asks one
/// of, or one that isn't text or is DER in PEM, unless `-l` names a type; one named as a note only when it can
/// be none. What is written in a text is [`takes_text`]'s, and a file read in part [`tell_start`]'s.
pub fn takes(path: &Path, bytes: &[u8], forced: Option<FileType>) -> bool {
    if let Some(forced) = forced {
        return forced.view_format().is_some();
    }
    if is_note(path) {
        return is_no_note(bytes);
    }
    let format = match bytes.len() <= TELLS {
        true => Format::of_file(extension(path), bytes),
        false => Format::of_start(extension(path), &bytes[..TELLS], Some(bytes.len() as u64)),
    };
    format.is_some() || starts_view(bytes)
}

fn is_note(path: &Path) -> bool {
    FileType::by_path(path) == Some(FileType::Markdown)
}

/// Whether `bytes`, all of a file named as a note, are none (ACT-028): binary, and no UTF-8 either. A NUL alone may
/// have got into a note, which shows all the same (the user, 2026-12-22).
pub fn is_no_note(bytes: &[u8]) -> bool {
    filetype::is_binary(bytes) && !utf8::valid(bytes)
}

/// Whether the first bytes of a file say that it shows as a view, whatever comes after `start`.
fn starts_view(start: &[u8]) -> bool {
    filetype::is_binary(start)
        // text, which shows as it is without the program
        || pem::starts_der(start) && program().is_some()
}

fn extension(path: &Path) -> Option<&str> {
    path.extension().and_then(OsStr::to_str)
}

/// What the file `path`, of `size` bytes when that is known, is told to be by its `start`, all of it or not
/// (ACT-025): unsure when more of it may tell, up to `TELLS` bytes. A preview and a print a piece at a time
/// read no more than a start, and it must show as the whole file does.
pub fn tell_start(path: &Path, start: &[u8], size: Option<u64>, forced: Option<FileType>) -> Told {
    let told = |view| if view { Told::View } else { Told::Text };
    if forced.is_some() || size == Some(start.len() as u64) {
        return told(takes(path, start, forced) || takes_text(path, start, forced));
    }
    if starts_view(start) {
        return Told::View;
    }
    let start = &start[..start.len().min(TELLS)];
    let may_be_text = || size.is_none_or(|size| size <= MAX_TEXT as u64);
    if start.len() < TELLS
        && (Format::may_be_cbor(start, size) || may_be_text() && may_take_text(path, start, forced))
    {
        return Told::Unsure;
    }
    told(Format::of_start(extension(path), start, size).is_some())
}

/// Whether the file `path` shows as a view, by its `start` or, where that doesn't tell, by as much `more` of it
/// as does, read onto `start`: [`tell_start`]'s answer, never unsure.
pub fn takes_start(
    path: &Path,
    start: &mut Vec<u8>,
    more: &mut impl Read,
    size: Option<u64>,
    forced: Option<FileType>,
) -> io::Result<bool> {
    let mut told = tell_start(path, start, size, forced);
    if told == Told::Unsure {
        let left = TELLS - start.len();
        more.take(left as u64).read_to_end(start)?;
        // or it ended
        let ended = (start.len() < TELLS).then_some(start.len() as u64);
        told = tell_start(path, start, ended.or(size), forced);
    }
    Ok(told == Told::View)
}

/// Whether the file `path`, `bytes` of it read, is text that shows as a view for what is written in it: it
/// shows as it is when `ada-hex` fails, as it does without one (ACT-026).
pub fn is_written(path: &Path, bytes: &[u8], forced: Option<FileType>) -> bool {
    forced.is_none()
        && !filetype::is_binary(bytes)
        && (pem::starts_der(bytes) || holds_items(path, bytes))
}

/// Whether the file `path`, all of whose bytes are `text`, shows as a view for what is written in it
/// (ACT-010): DER, CBOR or PEM in base64 or hex and nothing else, or PEM after other text
/// (`is_around_pem`). Not a note, not when `-l` names a type, and not without the program, as the text shows as
/// it is.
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

/// What a file or stdin is told to be by what was read of it so far, or by all of it (ACT-024, ACT-025).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Told {
    View,
    /// Text, which more of it won't change.
    Text,
    /// Text so far: more of it, or its end, may tell that it is a view.
    Unsure,
}

/// What stdin is told to be as more of it comes, `read` all that came: by its start until a binary file would
/// be told by it, then by all of it, once it has `ended`. Text around PEM stays the text it was shown as, which
/// may have been read for minutes, as what `openssl s_client` writes over its open pipe.
pub fn tell(read: &[u8], ended: bool, forced: Option<FileType>) -> Told {
    let path = Path::new("-");
    let items = || read.len() <= MAX_TEXT && encoded::may_be_items(read);
    match forced {
        Some(_) if takes(path, read, forced) => Told::View,
        Some(_) => Told::Text,
        None if ended => match takes(path, read, None) || items() && takes_text(path, read, None) {
            true => Told::View,
            false => Told::Text,
        },
        None if takes(path, whole_chars(read), None) => Told::View,
        None if read.len() < filetype::BINARY_SAMPLE => Told::Unsure,
        // enough for good
        None if read.len() >= TELLS => tell_start(path, read, None, None),
        None if Format::may_be_cbor(read, None) || items() => Told::Unsure,
        None => Told::Text,
    }
}

/// [`takes_text`], whether or not the program is there.
fn holds_items(path: &Path, text: &[u8]) -> bool {
    if text.len() > MAX_TEXT || is_note(path) {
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

/// Whether the file `path`, which isn't named as a note, is a large one that shows as a view, told before it's
/// read whole.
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
        // text in UTF-16 is read whole, and told as its UTF-8 is
        && sample().is_ok_and(|start| filetype::is_binary(&start) && Decoder::of(&start).is_none())
}

/// The first [`programs`].
fn program() -> Option<PathBuf> {
    programs().next()
}

/// Each `ada-hex` that can be run, looked for as they are asked for: beside ada's own binary, then on `$PATH`.
fn programs() -> impl Iterator<Item = PathBuf> {
    // the folder of the link ada was run by, where the system says that one, then of what it leads to
    let exe = env::current_exe().ok();
    let real = {
        let exe = exe.clone();
        iter::once_with(move || fs::canonicalize(exe?).ok()).flatten()
    };
    let beside = exe.into_iter().chain(real);
    let beside = beside.filter_map(|exe| exe.parent().map(Path::to_owned));
    let path = iter::once_with(|| {
        let path = env::var_os("PATH").unwrap_or_default();
        env::split_paths(&path).collect::<Vec<_>>()
    });
    programs_in(beside.chain(path.flatten()))
}

/// Each `ada-hex` in `dirs` that can be run, once.
fn programs_in(dirs: impl Iterator<Item = PathBuf>) -> impl Iterator<Item = PathBuf> {
    let name = format!("{PROGRAM}{}", env::consts::EXE_SUFFIX);
    let mut seen = Vec::new();
    // an empty entry of `$PATH`, or a relative one, would be a file of the directory ada is in
    dirs.filter(|dir| dir.is_absolute())
        .map(move |dir| dir.join(&name))
        .filter(|program| can_run(program))
        .filter(move |program| {
            let new = !seen.contains(program);
            if new {
                seen.push(program.clone());
            }
            new
        })
}

/// Whether `program` is a file that says it may be run.
fn can_run(program: &Path) -> bool {
    let Ok(meta) = fs::metadata(program) else {
        return false;
    };
    #[cfg(unix)]
    let runs = std::os::unix::fs::PermissionsExt::mode(&meta.permissions()) & 0o111 != 0;
    #[cfg(not(unix))]
    let runs = true;
    meta.is_file() && runs
}

/// What the first of `programs` that doesn't fail `shows` (ACT-026), else how the first of them did; `None` without
/// one.
fn first_that_shows(
    programs: impl Iterator<Item = PathBuf>,
    mut shows: impl FnMut(&Path) -> Result<Shown, String>,
) -> Option<Result<Shown, String>> {
    let mut failed = None;
    for program in programs {
        match shows(&program) {
            Ok(shown) => return Some(Ok(shown)),
            Err(error) => _ = failed.get_or_insert(error),
        }
    }
    failed.map(Err)
}

/// The one of `programs` to hand a pipe to, which can't be read again for the next: the first that shows an
/// empty input, asked only when there are several.
fn one_that_works(programs: impl Iterator<Item = PathBuf>) -> Option<PathBuf> {
    let mut programs: Vec<PathBuf> = programs.collect();
    let works = |program: &PathBuf| {
        let from = Box::new(io::empty());
        run(program, Input::Piped { name: "", from }, None, None).is_ok()
    };
    let first = match programs.len() {
        0 => return None,
        1 => 0,
        _ => programs.iter().position(works).unwrap_or(0),
    };
    Some(programs.swap_remove(first))
}

/// The view of the file `path`, as `-l` asks for it; its first `lines` lines at least, when a preview needs no
/// more. Without `ada-hex`, a view that says so.
pub fn show(path: &Path, forced: Option<FileType>, lines: Option<usize>) -> Result<String, String> {
    let format = forced.and_then(FileType::view_format);
    let show = |program: &Path| run(program, Input::File(path), format, lines);
    match first_that_shows(programs(), show) {
        Some(shown) => shown.map(|shown| shown.text),
        None => {
            let size = fs::metadata(path).map_err(|e| e.to_string())?.len();
            let name = path.file_name().unwrap_or(path.as_os_str());
            Ok(placeholder(&name.to_string_lossy(), Some(size), forced))
        }
    }
}

/// [`show`] of stdin: `start`, what was read of it, and the `rest`, handed on as it comes and read no
/// further than the view shows (ACT-023).
pub fn show_stdin(
    start: Vec<u8>,
    rest: impl Read + Send + 'static,
    forced: Option<FileType>,
    lines: Option<usize>,
) -> Result<Shown, String> {
    let mut from = io::Cursor::new(start).chain(rest);
    let name = "stdin";
    match one_that_works(programs()) {
        Some(program) => {
            let format = forced.and_then(FileType::view_format);
            let from = Box::new(from);
            run(&program, Input::Piped { name, from }, format, lines)
        }
        None => {
            // a pipe has no size to ask for, and may have no end
            let size = io::copy(&mut from.by_ref().take(LARGE + 1), &mut io::sink())
                .map_err(|e| format!("stdin: {e}"))?;
            let whole = size <= LARGE;
            Ok(Shown {
                text: placeholder(name, whole.then_some(size), forced),
                whole,
            })
        }
    }
}

/// [`show_stdin`] of what was `read` of it so far, more of which may come (ACT-024).
pub fn show_read(read: &[u8], forced: Option<FileType>) -> Result<Shown, String> {
    show_stdin(read.to_vec(), io::empty(), forced, None)
}

/// The view of `bytes`, named `name`, read as `format`, `ada-hex`'s name of it.
pub fn show_bytes(name: &str, bytes: &[u8], format: &str) -> Result<String, String> {
    let show = |program: &Path| {
        let from = Box::new(io::Cursor::new(bytes.to_vec()));
        run(program, Input::Piped { name, from }, Some(format), None)
    };
    let shown = first_that_shows(programs(), show);
    shown
        .ok_or("ada-hex shows bytes: cargo install ada-hex")?
        .map(|shown| shown.text)
}

/// A view as `ada-hex` wrote it.
#[derive(Debug)]
pub struct Shown {
    pub text: String,
    /// It is of all the input: not cut at the lines asked for, or where it grew too long to show, which more
    /// input wouldn't change.
    pub whole: bool,
}

/// What a view is written of.
enum Input<'a> {
    File(&'a Path),
    /// What the program is handed on its stdin.
    Piped {
        name: &'a str,
        from: Box<dyn Read + Send>,
    },
}

/// What shows of the file `name`, of `size` bytes, or of more than [`LARGE`], without `ada-hex`: a binary one,
/// unless a view of it was `forced` by `-l`, which may be of a text (ACT-027).
fn placeholder(name: &str, size: Option<u64>, forced: Option<FileType>) -> String {
    let size = match size {
        Some(1) => "1 byte".to_owned(),
        Some(size) => format!("{size} bytes"),
        None => format!("over {} MB", LARGE >> 20),
    };
    let mut title = Line::default();
    title.add(Style::Heading, &view::shown(name));
    let what = match forced {
        Some(_) => "",
        None => "binary file, ",
    };
    title.add(Style::Dim, &format!("  {what}{size}"));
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
) -> Result<Shown, String> {
    let failed = |e: io::Error| format!("{PROGRAM}: {e}");
    let mut command = Command::new(program);
    command.arg("--view");
    if let Some(format) = format {
        command.args(["-f", format]);
    }
    let (stdin, from) = match input {
        Input::File(path) => {
            command.arg("--").arg(path);
            (Stdio::null(), None)
        }
        Input::Piped { name, from } => {
            command.args(["--name", name, "-"]);
            (Stdio::piped(), Some(from))
        }
    };
    let mut child = command
        .stdin(stdin)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(failed)?;
    let mut read = Vec::new();
    let to = child.stdin.take();
    let mut out =
        (child.stdout.take().zip(child.stderr.take())).map(|(out, err)| Output::of(out, err));
    // beside the reading, as the program writes before it has read all. Not waited for when the view is cut:
    // a pipe may pause, or never end, past what shows
    let handed = to
        .zip(from)
        .map(|(mut to, mut from)| thread::spawn(move || io::copy(&mut from, &mut to)));
    let whole = match &mut out {
        Some(out) => read_view(out, &mut read, lines),
        None => Ok(true),
    };
    let mut said = String::new();
    match (&whole, out) {
        // before the program is waited for, as it waits for its reader
        (Ok(true), Some(out)) => said = out.said(),
        _ => _ = child.kill(),
    }
    let status = child.wait().map_err(failed)?;
    let whole = whole.map_err(failed)?;
    if whole && !status.success() {
        let said = said.lines().next().unwrap_or_default();
        let said = match said.trim_start_matches("ada-hex: ") {
            "" => "it failed",
            said => said,
        };
        return Err(format!("{PROGRAM}: {}", view::shown(said)));
    }
    let text = utf8::lossy(read);
    if !is_view(&text) {
        return Err(format!(
            "{PROGRAM}: {} is of another version than ada",
            program.display()
        ));
    }
    // a whole view is of all the input, unless reading that failed
    if whole
        && let Some(Ok(Err(e))) = handed.map(thread::JoinHandle::join)
        && e.kind() != io::ErrorKind::BrokenPipe
    {
        return Err(format!("stdin: {e}"));
    }
    Ok(Shown { text, whole })
}

/// What a program writes, and beside it what it says on stderr, all of it read and the start kept: a program
/// that has more to say than a pipe holds waits for its reader, and its view with it (ACT-026).
#[cfg(unix)]
struct Output {
    out: ChildStdout,
    /// Until its end.
    err: Option<ChildStderr>,
    said: Vec<u8>,
}

#[cfg(unix)]
impl Output {
    fn of(out: ChildStdout, err: ChildStderr) -> Output {
        Output {
            out,
            err: Some(err),
            said: Vec::new(),
        }
    }

    /// Read some of what the program says, once there is some or it ends.
    fn hear(&mut self) {
        let mut chunk = [0; 4 << 10];
        let read = self.err.as_mut().map(|err| err.read(&mut chunk));
        match read {
            Some(Ok(n @ 1..)) if self.said.len() < chunk.len() => {
                self.said.extend_from_slice(&chunk[..n]);
            }
            Some(Ok(1..)) => {}
            Some(Err(e)) if e.kind() == io::ErrorKind::Interrupted => {}
            // failing, what was read stands
            _ => self.err = None,
        }
    }

    /// What the program said, once it has said all.
    fn said(mut self) -> String {
        while self.err.is_some() {
            self.hear();
        }
        String::from_utf8_lossy(&self.said).into_owned()
    }
}

#[cfg(unix)]
impl Read for Output {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        use rustix::event::{PollFd, PollFlags, poll};
        while let Some(err) = &self.err {
            let mut fds = [&self.out as &dyn std::os::fd::AsFd, err]
                .map(|fd| PollFd::from_borrowed_fd(fd.as_fd(), PollFlags::IN));
            match poll(&mut fds, None) {
                Err(rustix::io::Errno::INTR) => continue,
                polled => polled?,
            };
            let [out, err] = fds.map(|fd| !fd.revents().is_empty());
            if err {
                self.hear();
            }
            if out {
                break;
            }
        }
        self.out.read(buf)
    }
}

/// The same, stderr read on a thread.
#[cfg(not(unix))]
struct Output {
    out: ChildStdout,
    said: thread::JoinHandle<Vec<u8>>,
}

#[cfg(not(unix))]
impl Output {
    fn of(out: ChildStdout, mut err: ChildStderr) -> Output {
        let said = thread::spawn(move || {
            let mut said = Vec::new();
            // failing, what was read stands
            let _ = err.by_ref().take(4 << 10).read_to_end(&mut said);
            let _ = io::copy(&mut err, &mut io::sink());
            said
        });
        Output { out, said }
    }

    fn said(self) -> String {
        let said = self.said.join().unwrap_or_default();
        String::from_utf8_lossy(&said).into_owned()
    }
}

#[cfg(not(unix))]
impl Read for Output {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.out.read(buf)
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
            // at the same line however the program's writes fall
            read.truncate(MAX_VIEW);
            let end = memchr::memrchr(b'\n', read).map_or(0, |nl| nl + 1);
            read.truncate(end);
            if long {
                let mut more = Line::default();
                more.add(
                    Style::Dim,
                    "… the rest isn't shown: ada-hex --skip starts further on",
                );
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
    use crate::layout::{LayoutParams, LineNumbers, TableMode};
    use crate::print;
    use crate::theme::Theme;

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

    /// HL-018: a line's runs are read when it's painted, whoever asked for the highlighting, and those of
    /// the first lines alone when only they are wanted.
    #[test]
    fn runs_are_read_from_the_view() {
        use crate::highlight::{highlight, highlight_first, highlight_parallel};
        let theme = SyntaxTheme::new(&Theme::builtin().syntax);
        let long: Vec<u8> = (0..20_000_u32).map(|i| ((i * i) >> 7) as u8).collect();
        let odd = "ada-view 1\nscopes comment;string\n\nab\x1f_b\r\n\na\u{9b}b\x1f3a\nabc\x1fab9a\x1f\x1f1\nabcd\x1f2a2a";
        for text in [
            view_of("a.der", &der()),
            view_of("a.bin", &long),
            odd.into(),
            "ada-view 1\n\n".into(),
        ] {
            let text = Text::from(text);
            let doc = doc(&text);
            let shown: Vec<&str> = doc.code_blocks()[0].lines().collect();
            let header = view::header(&text).unwrap();
            let rule = |scope: Option<usize>| match scope.and_then(|s| header.scopes.get(s)) {
                Some(scope) => theme.rule(&[scope]),
                None => Rule(Rule::NONE),
            };
            let whole = highlight_parallel(7, LANG, &text, &theme);
            assert_eq!(whole, highlight(7, LANG, &text, &theme));
            assert!(!whole.partial && whole.line_count() == shown.len() as u32);
            let lines: Vec<&str> = text[header.len..].lines().collect();
            for (n, line) in lines.iter().enumerate() {
                let read = whole.line(n as u32);
                // the rule of each byte, as one run may stand for several
                let of = |runs: &mut dyn Iterator<Item = (u32, Rule)>| {
                    let mut rules = Vec::new();
                    runs.for_each(|(end, rule)| rules.resize(end as usize, rule));
                    rules
                };
                let mut expected = view::fields(line).runs().map(|(end, s)| (end, rule(s)));
                let rules = of(&mut read.iter().map(|r| (r.end, r.rule)));
                assert_eq!(rules, of(&mut expected), "{line:?}");
                assert!(rules.len() <= shown[n].len(), "{line:?}");
                assert!(read.windows(2).all(|r| r[0].rule != r[1].rule), "{line:?}");
            }
            let lines = shown.len() as u32;
            for n in [0, 1, lines / 2, lines, lines + 9] {
                let first = highlight_first(7, LANG, &text, &theme, n);
                assert!(first.partial && first.line_count() == n.min(lines));
                assert!((0..first.line_count()).all(|n| first.line(n) == whole.line(n)));
                assert!(first.line(first.line_count()).is_empty());
            }
        }
        // a fence that names the language, of text that is no view
        assert_eq!(highlight(7, LANG, "a\x1f1a\n", &theme).line_count(), 0);
    }

    /// PRN-017: a print's document has no links and no outline, and prints the same.
    #[test]
    fn a_print_does_without_links() {
        let theme = Theme::builtin();
        let text: Text = view_of("a.der", &der()).into();
        let [doc, printed] = [doc(&text), printed(&text)];
        assert!(printed.links.is_empty() && printed.code_links.is_empty());
        let (all, none) = (doc.view.as_ref().unwrap(), printed.view.as_ref().unwrap());
        assert!(none.to.is_empty() && none.outline.is_empty() && none.bytes == all.bytes);
        let print = |doc: &Doc, width| {
            let params = LayoutParams {
                width,
                max_width: None,
                table_mode: TableMode::Auto,
                properties: Default::default(),
                code_wrap: true,
                code_labels: false,
                bare: true,
                line_numbers: LineNumbers::Off,
                glyphs_gen: theme.glyphs.generation(),
                images: None,
            };
            print::render(
                doc,
                &theme,
                FileType::VIEW.params(params),
                Default::default(),
            )
        };
        for width in [20, 120] {
            let shown = print(&printed, width);
            assert_eq!(shown, print(&doc, width));
            assert!(shown.contains("\x1b["));
        }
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
        assert_eq!(named("cwt").and_then(FileType::view_format), Some("cwt"));
        assert_eq!(named("der").and_then(FileType::view_format), Some("asn1"));
        assert_eq!(FileType::DIFF.view_format(), None);
    }

    /// ACT-024: what a slow pipe is, asked again as it comes. What needs `ada-hex` to be there is left out.
    #[test]
    fn a_slow_pipe_is_told_as_it_comes() {
        let tell = |read: &[u8], ended| tell(read, ended, None);
        assert_eq!(tell(b"%PDF-1.4\n%some\n", false), Told::Unsure);
        assert_eq!(tell(b"%PDF-1.4\n%some\n\0\0", false), Told::View);
        assert_eq!(tell(b"%PDF-1.4\n%some\n", true), Told::Text);
        // past what tells a binary file, a NUL changes nothing
        let long = b"some words\n".repeat(filetype::BINARY_SAMPLE / 11 + 1);
        assert_eq!(tell(&long, false), Told::Text);
        assert_eq!(tell(&[&long[..], b"\0"].concat(), true), Told::Text);
        // DER that is cut
        assert_eq!(tell(&[0x30], false), Told::Unsure);
        let cut = [0x30, 60, 2, 1, 5, 2, 1, 6, 2, 1, 0xff, 4, 40, 0xff];
        assert_eq!(tell(&cut, false), Told::View);
        // CBOR without a zero byte, which only its end tells: 200 strings of 50 bytes
        let mut cbor = vec![0x98, 200];
        for _ in 0..200 {
            cbor.extend([0x78, 50]);
            cbor.extend([b'a'; 50]);
        }
        let part = &cbor[..cbor.len() - 1];
        assert!(part.len() > filetype::BINARY_SAMPLE);
        assert_eq!(tell(part, false), Told::Unsure);
        assert_eq!(tell(&cbor, true), Told::View);
        assert_eq!(
            tell(&[&cbor[..2], &[0xff; 1 << 20]].concat(), false),
            Told::Text
        );
        // CBOR of more than a tree is made of is told before its end (ACT-025)
        let long = [&[0x9f][..], &cbor.repeat(TELLS / cbor.len() + 1)].concat();
        assert_eq!(tell(&long[..TELLS - 1], false), Told::Unsure);
        assert_eq!(tell(&long, false), Told::View);
        // text cut inside a character is text
        assert_eq!(whole_chars(&"0é".as_bytes()[..2]), b"0");
        assert_eq!(whole_chars(b"0\xe9t\xe9"), b"0\xe9t\xe9");
        // -l says what it is
        let named = |name, read| super::tell(read, false, FileType::named(name));
        assert_eq!(named("txt", b"\0"), Told::Text);
        assert_eq!(named("hex", b"words"), Told::View);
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
        assert!(placeholder("stdin", None, None).contains("binary file, over 1 MB"));
        // a view that `-l` asks for may be of a text (ACT-027)
        let asked = placeholder("a.rs", Some(9), FileType::named("hex"));
        assert!(asked.contains("9 bytes") && !asked.contains("binary"));
        let text = placeholder("a.bin", Some(1), None);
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
        // at the same one, however the program's writes fall (ACT-027)
        for first in [1, MAX_VIEW - 9, MAX_VIEW + 1, text.len() - 1] {
            let (a, b) = text.as_bytes().split_at(first);
            let mut again = Vec::new();
            assert!(!read_view(a.chain(b), &mut again, None).unwrap());
            assert_eq!(again, read.as_bytes(), "{first}");
        }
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
        let from = Box::new(io::Cursor::new(vec![7; 1 << 20]));
        let input = Input::Piped { name: "x", from };
        assert!(run(Path::new("/bin/false"), input, None, None).is_err());
    }

    /// A shell's command that writes a view with nothing in it.
    #[cfg(unix)]
    const VIEW: &str = "printf 'ada-view 1\\n\\n\\n'";

    /// A program at `path`, in a folder made for it, that runs `script`. Written by another process: while this
    /// one had it open to write, a child that another test's thread starts would too, and running it would fail.
    #[cfg(unix)]
    fn script_at(path: &Path, script: &str) -> PathBuf {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        let write = "printf '#!/bin/sh\\n%s\\n' \"$2\" >\"$1\" && chmod 755 \"$1\"";
        let mut sh = Command::new("/bin/sh");
        let written = sh.args(["-c", write, "sh"]).arg(path).arg(script).status();
        assert!(written.unwrap().success());
        path.to_owned()
    }

    /// ACT-026: one that can't be run is passed over, and one that fails, for the next that works.
    #[cfg(unix)]
    #[test]
    fn a_bad_program_leaves_the_next_one() {
        let root = env::temp_dir().join(format!("ada-programs-{}", std::process::id()));
        let program = |dir: &str, script: &str| script_at(&root.join(dir).join(PROGRAM), script);
        let crashes = program("crashes", "echo 'ada-hex: no' >&2; exit 1");
        let other = program("other", "echo ada-view 0");
        let works = program("works", &format!("cat >/dev/null; {VIEW}; echo works"));
        let not = program("not", VIEW);
        let mode = std::os::unix::fs::PermissionsExt::from_mode(0o644);
        fs::set_permissions(&not, mode).unwrap();
        fs::create_dir_all(root.join("folder").join(PROGRAM)).unwrap();
        let found = |dirs: &[&str]| {
            let dirs: Vec<_> = dirs.iter().map(|dir| root.join(dir)).collect();
            programs_in(dirs.into_iter()).collect::<Vec<_>>()
        };
        let all = found(&[
            "none", "folder", "not", "crashes", "other", "crashes", "works",
        ]);
        assert_eq!(all, [&*crashes, &*other, &*works]);
        let relative = programs_in([PathBuf::new(), "works".into()].into_iter());
        assert_eq!(relative.count(), 0);

        let show = |program: &Path| run(program, Input::File(Path::new("/dev/null")), None, None);
        let shown = |programs: &[PathBuf]| first_that_shows(programs.iter().cloned(), show);
        assert!(shown(&all).unwrap().unwrap().text.ends_with("works\n"));
        // the first one's error, when none works
        assert_eq!(shown(&all[..2]).unwrap().unwrap_err(), "ada-hex: no");
        assert!(shown(&[]).is_none());

        let one = |programs: &[PathBuf]| one_that_works(programs.iter().cloned());
        assert_eq!(one(&all).as_ref(), Some(&works));
        assert_eq!(one(&all[..2]).as_ref(), Some(&crashes));
        assert_eq!((one(&all[..1]).as_ref(), one(&[])), (Some(&crashes), None));
        fs::remove_dir_all(&root).unwrap();
    }

    /// ACT-026: a program that says more than a pipe holds, before its view or as it fails.
    #[cfg(unix)]
    #[test]
    fn a_program_that_says_a_lot_is_read() {
        let dir = env::temp_dir().join(format!("ada-says-a-lot-{}", std::process::id()));
        let says = "echo 'ada-hex: first' >&2; head -c 300000 /dev/zero | tr '\\0' x >&2";
        let show = |program: &Path| run(program, Input::File(Path::new("/dev/null")), None, None);
        let shows = script_at(&dir.join("shows"), &format!("{says}; {VIEW}"));
        assert!(show(&shows).unwrap().whole);
        let fails = script_at(&dir.join("fails"), &format!("{says}; exit 1"));
        assert_eq!(show(&fails).unwrap_err(), "ada-hex: first");
        fs::remove_dir_all(&dir).unwrap();
    }

    /// ACT-025: a file is told by its start as it is by all of it, `more` read only where that doesn't tell.
    #[test]
    fn a_start_is_told_as_the_whole_is() {
        // the answer, and how much was read, by a start of `start` bytes
        let told = |name: &str, whole: &[u8], start: usize, sized: bool| {
            let (mut read, mut more) = (whole[..start].to_vec(), &whole[start..]);
            let size = sized.then_some(whole.len() as u64);
            let takes = takes_start(Path::new(name), &mut read, &mut more, size, None);
            (takes.unwrap(), read.len())
        };
        // CBOR without a zero byte: an array of strings of 50 letters
        let strings = |n: u16| {
            let mut cbor = vec![0x99];
            cbor.extend(n.to_be_bytes());
            for _ in 0..n {
                cbor.extend([0x78, 50]);
                cbor.extend([b'a'; 50]);
            }
            cbor
        };
        let start = 64 << 10;
        for sized in [true, false] {
            let cbor = strings(0x3535);
            assert_eq!(told("a", &cbor, start, sized), (true, cbor.len()));
            // with bytes after it, it is none, as by all of it
            let more = [&cbor[..], b"\xff"].concat();
            assert_eq!(told("a", &more, start, sized), (false, more.len()));
            assert!(!takes(Path::new("a"), &more, None));
            // of more than a tree is made of, by as much
            let long = strings(0x7575);
            assert!(long.len() > TELLS && takes(Path::new("a"), &long, None));
            assert_eq!(told("a", &long, start, sized), (true, TELLS));
            // Latin-1 that starts as an array does
            let latin = [&b"\x93Words\x94, "[..], &b"and more of them\n".repeat(9000)].concat();
            assert_eq!(told("a.txt", &latin, start, sized), (false, start));
            // a text cut inside a character, whatever it's named
            let text = "é".repeat(start);
            for name in ["a.crt", "a.cer", "a.csr", "a.cbor", "a"] {
                assert_eq!(
                    told(name, text.as_bytes(), start + 1, sized),
                    (false, start + 1)
                );
            }
            // but bytes that are no text are what the name says
            let bytes = [0xff; 9000];
            assert_eq!(told("a.crt", &bytes, 8500, sized), (true, 8500));
        }
        // all of it is there
        assert!(told("a", &strings(3), strings(3).len(), true).0);
        // -l says what it is, by nothing read
        let forced = |name| tell_start(Path::new("a"), b"\x82a", None, FileType::named(name));
        assert_eq!((forced("txt"), forced("cbor")), (Told::Text, Told::View));
    }

    /// ACT-026: only a text shows without `ada-hex`.
    #[test]
    fn what_shows_when_a_view_fails() {
        let written = |bytes: &[u8], forced| is_written(Path::new("-"), bytes, forced);
        let der64 = crate::encoded::tests::DER;
        let pem = format!("-----BEGIN X-----\n{der64}\n-----END X-----\n");
        assert!(written(pem.as_bytes(), None) && written(der64.as_bytes(), None));
        assert!(!written(&der(), None) && !written(b"\0", None));
        assert!(!written(pem.as_bytes(), FileType::named("asn1")));
    }

    /// ACT-023: a cut view, and one of a program that failed, wait for no more of a pipe that stays open.
    #[cfg(unix)]
    #[test]
    fn a_pipe_that_stays_open_is_left() {
        let dir = env::temp_dir().join(format!("ada-open-pipe-{}", std::process::id()));
        let program = |name: &str, script: &str| script_at(&dir.join(name), script);
        // the writer is kept, so the pipe has no end
        let (from, _to) = io::pipe().unwrap();
        let open = || Input::Piped {
            name: "stdin",
            from: Box::new(from.try_clone().unwrap()),
        };
        let endless = "printf 'ada-view 1\\n\\n\\n'; while :; do echo line; done";
        let endless = program("endless", endless);
        assert!(
            run(&endless, open(), None, Some(5))
                .unwrap()
                .text
                .contains("line")
        );
        let cut = run(&endless, open(), None, None).unwrap();
        assert!(cut.text.contains("isn't shown") && !cut.whole);
        let fails = program("fails", "echo 'ada-hex: no' >&2; exit 1");
        assert_eq!(run(&fails, open(), None, None).unwrap_err(), "ada-hex: no");
        fs::remove_dir_all(&dir).unwrap();
    }

    /// An input that fails before its end is no whole view.
    #[cfg(unix)]
    #[test]
    fn an_input_that_fails_says_so() {
        struct Fails;
        impl Read for Fails {
            fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
                Err(io::Error::other("gone"))
            }
        }
        let dir = env::temp_dir().join(format!("ada-failing-pipe-{}", std::process::id()));
        let path = script_at(&dir.join("reads"), &format!("cat >/dev/null; {VIEW}"));
        let from = Box::new(io::Cursor::new(b"start".to_vec()).chain(Fails));
        let input = Input::Piped {
            name: "stdin",
            from,
        };
        assert_eq!(run(&path, input, None, None).unwrap_err(), "stdin: gone");
        fs::remove_dir_all(&dir).unwrap();
    }
}
