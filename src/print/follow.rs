//! `--print --follow` (FEAT-027, ADR-49): print the input, then keep printing what's appended to
//! it, as `tail -f` does, until the input ends (a pipe) or ada is stopped (a file). It prints
//! whole lines a batch at a time: what a pipe gave until it paused, or what a file grew by, a
//! `TAKE` at most, each batch a piece painted as the streaming print paints one
//! ([`super::stream`]), its highlighting carried on from the batch before. Markdown prints each
//! batch as a note of its own. A file waits for its next change on the live-reload watcher, so
//! following costs nothing while nothing is written; one that's truncated, replaced or written in
//! place (`Held`, RLD-010) is printed again from its start, as `tail -F` reopens it, with a note
//! on stderr. A binary input is refused, as a view of it can't be read on.

use std::fs::File;
use std::io::{self, ErrorKind, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver};
use std::time::{Duration, SystemTime};

use ada_tlv::utf16::Decoder;

use crate::app::{Compared, Msg, Watcher};
use crate::doc::{Dialect, Embeds};
use crate::filetype::FileType;
use crate::hexview::{self, Told};
use crate::highlight::{self, Highlighter, Kept, Lexer, SyntaxTheme};
use crate::layout::{Layout, LayoutParams, LineNumbers};
use crate::stdin::{Chunk, Chunks};
use crate::text::Text;
use crate::theme::Theme;
use crate::utf8;

use super::stream::{Paint, Piece};
use super::{Options, write};

/// How long a pipe may pause before what it gave is printed.
const PAUSE: Duration = Duration::from_millis(40);

/// The most of the input one batch prints, and so holds at once.
const TAKE: usize = 4 << 20;

/// The width line numbers take while the input grows, as a file of up to this many lines: its
/// last line isn't known.
const LINES: u32 = 999_999;

/// Print `path` (`-` for stdin) as `forced` or what its first batch holds, then what's appended;
/// markdown in `dialect`.
pub fn run(
    path: &Path,
    forced: Option<FileType>,
    theme: &Theme,
    params: LayoutParams,
    dialect: Dialect,
) -> io::Result<()> {
    let mut input = match path == Path::new("-") {
        true => Input::Pipe(Chunks::spawn(crate::stdin::input())),
        false => Input::File(Box::new(Followed::open(path)?)),
    };
    let mut stdout = io::stdout().lock();
    // a file of code prints on the terminal's background, as a note's text does
    let code_theme = theme.without_code_bg();
    let how = How {
        path,
        forced,
        theme,
        code_theme: &code_theme,
        params,
        dialect,
    };
    let mut out = Printer::new(how);
    let mut buf: Vec<u8> = Vec::new();
    // of text in UTF-16, which prints as its UTF-8 does (ACT-028)
    let mut utf16: Option<Decoder> = None;
    let result: io::Result<()> = (|| {
        loop {
            let got = input.next()?;
            let ended = got == Got::Ended;
            // a file's end so far, or the input's
            let all = ended || got == Got::Paused && matches!(input, Input::File(_));
            match got {
                Got::Bytes(bytes) => {
                    match &mut utf16 {
                        Some(decoder) => read_utf16(decoder, &bytes, &mut buf),
                        None => buf.extend_from_slice(&bytes),
                    }
                    if buf.len() < TAKE {
                        continue;
                    }
                }
                Got::Reset(why) => {
                    eprintln!(
                        "ada: {}: {why}, printed again from its start",
                        path.display()
                    );
                    buf.clear();
                    utf16 = None;
                    out = Printer::new(how);
                    continue;
                }
                Got::Paused | Got::Ended => {}
            }
            if out.typed.is_none()
                && utf16.is_none()
                && let Some(mut decoder) = Decoder::of(&buf)
            {
                let read = std::mem::take(&mut buf);
                read_utf16(&mut decoder, &read, &mut buf);
                utf16 = Some(decoder);
            }
            // cut inside a character
            if ended && let Some(decoder) = &mut utf16 {
                let mut text = String::new();
                decoder.end(&mut text);
                buf.extend_from_slice(text.as_bytes());
            }
            if out.typed.is_none() && is_bytes(path, &buf, all, forced) {
                let why = "--print --follow prints text, not a binary file's view";
                let name = match input {
                    Input::Pipe(_) => "stdin".into(),
                    Input::File(_) => path.to_string_lossy(),
                };
                return Err(io::Error::other(format!("{name}: {why}")));
            }
            // whole lines, a take at a time; at the end, the last line too
            while let Some(end) = whole(&buf, ended) {
                let rest = buf.split_off(end);
                let mut lines = std::mem::replace(&mut buf, rest);
                // the input's start, without its byte order mark (PAR-029)
                if out.typed.is_none() {
                    lines = utf8::unmarked(lines);
                }
                // of an input that is nothing else
                if lines.is_empty() {
                    continue;
                }
                out.batch(&String::from_utf8_lossy(&lines), &mut stdout)?;
                stdout.flush()?;
            }
            if ended {
                return Ok(());
            }
        }
    })();
    match result {
        Err(e) if e.kind() == ErrorKind::BrokenPipe => Ok(()),
        result => result,
    }
}

/// Add the text of `bytes`, the next that `decoder` reads, to `buf`.
fn read_utf16(decoder: &mut Decoder, bytes: &[u8], buf: &mut Vec<u8>) {
    let mut text = String::new();
    decoder.decode(bytes, &mut text);
    buf.extend_from_slice(text.as_bytes());
}

/// Whether the input, `read` its start or `all` of it so far, shows as a view alone, which is made of a whole
/// input (ACT-027). PEM and the like, which are text as well, print as they are written.
fn is_bytes(path: &Path, read: &[u8], all: bool, forced: Option<FileType>) -> bool {
    let size = all.then_some(read.len() as u64);
    !read.is_empty()
        && hexview::tell_start(path, read, size, forced) == Told::View
        && !hexview::is_written(path, read, forced)
}

/// Where the next batch of `buf` ends: after its last whole line in its first [`TAKE`] bytes, or
/// a longer line's end; at the `end` of the input, after all of it. `None` when it holds none.
fn whole(buf: &[u8], end: bool) -> Option<usize> {
    let head = &buf[..buf.len().min(TAKE)];
    let cut = memchr::memrchr(b'\n', head)
        .or_else(|| memchr::memchr(b'\n', buf))
        .map(|nl| nl + 1);
    match cut {
        None if end && !buf.is_empty() => Some(buf.len()),
        cut => cut,
    }
}

/// What the input gave.
#[derive(Debug, PartialEq, Eq)]
enum Got {
    Bytes(Vec<u8>),
    /// Nothing more for now.
    Paused,
    Ended,
    /// A file truncated, rewritten in place, or replaced under its name: it's read again from its
    /// start.
    Reset(&'static str),
}

enum Input {
    Pipe(Chunks),
    File(Box<Followed>),
}

impl Input {
    fn next(&mut self) -> io::Result<Got> {
        match self {
            Input::Pipe(chunks) => Ok(match chunks.next(Some(PAUSE))? {
                Chunk::Bytes(bytes) => Got::Bytes(bytes),
                Chunk::Paused => Got::Paused,
                Chunk::Ended => Got::Ended,
            }),
            Input::File(file) => file.next(),
        }
    }
}

/// A file read as it grows: to its end, then on from there each time it changes.
struct Followed {
    path: PathBuf,
    file: File,
    /// Which file the name held when it was opened: device and inode.
    id: Option<(u64, u64)>,
    /// At the end, told so.
    paused: bool,
    /// What was read of it.
    held: Held,
    compared: Compared,
    /// What it was before it was last read on: a write during the read makes it another.
    seen: Seen,
    changes: Receiver<Msg>,
    _watcher: Watcher,
}

impl Followed {
    fn open(path: &Path) -> io::Result<Self> {
        let file = File::open(path)?;
        let (tx, changes) = mpsc::channel();
        let mut watcher = Watcher::new(tx);
        let mtime = crate::images::mtime_of(path);
        watcher.watch(path.to_owned(), mtime, Vec::new(), true, Duration::ZERO);
        Ok(Followed {
            path: path.to_owned(),
            id: id(&file),
            seen: seen(&file)?,
            file,
            paused: false,
            held: Held::default(),
            compared: Compared::default(),
            changes,
            _watcher: watcher,
        })
    }

    fn next(&mut self) -> io::Result<Got> {
        // at the end: wait for the file to change, then see how, before more of it is read
        while self.paused {
            if self.changes.recv().is_err() {
                return Ok(Got::Ended);
            }
            // another file under the name: that one from its start
            if let Ok(now) = File::open(&self.path)
                && id(&now).is_some_and(|now| Some(now) != self.id)
            {
                self.id = id(&now);
                self.file = now;
                return self.reset("replaced");
            }
            let at = self.held.len();
            let was = std::mem::replace(&mut self.seen, seen(&self.file)?);
            let (len, modified) = self.seen;
            if len < at {
                return self.reset("truncated");
            }
            // told of what was read already
            if len == at && modified.is_some() && self.seen == was {
                continue;
            }
            let back = (len > at).then(|| self.compared.next());
            if !self.held.is_in(&mut self.file, back)? {
                return self.reset("rewritten");
            }
            self.paused = false;
        }
        let mut buf = vec![0; CHUNK];
        let n = loop {
            match self.file.read(&mut buf) {
                Err(e) if e.kind() == ErrorKind::Interrupted => {}
                n => break n?,
            }
        };
        if n == 0 {
            self.paused = true;
            return Ok(Got::Paused);
        }
        buf.truncate(n);
        self.held.push(&buf);
        Ok(Got::Bytes(buf))
    }

    /// The file from its start, and `why`.
    fn reset(&mut self, why: &'static str) -> io::Result<Got> {
        self.seen = seen(&self.file)?;
        self.file.seek(SeekFrom::Start(0))?;
        self.held = Held::default();
        self.paused = false;
        Ok(Got::Reset(why))
    }
}

/// A file's size, and when it was last written to.
type Seen = (u64, Option<SystemTime>);

fn seen(file: &File) -> io::Result<Seen> {
    let meta = file.metadata()?;
    Ok((meta.len(), meta.modified().ok()))
}

/// How much of a followed file is read at once, and hashed as one ([`Held`]).
const CHUNK: usize = 64 << 10;

/// What was read of a followed file, to tell whether it still holds that (RLD-010) without keeping
/// it: a hash of each [`CHUNK`] bytes, and the bytes after those.
#[derive(Default)]
struct Held {
    chunks: Vec<u64>,
    last: Vec<u8>,
}

impl Held {
    fn len(&self) -> u64 {
        (self.chunks.len() * CHUNK + self.last.len()) as u64
    }

    /// `bytes` were read next.
    fn push(&mut self, mut bytes: &[u8]) {
        while !bytes.is_empty() {
            let (next, rest) = bytes.split_at(bytes.len().min(CHUNK - self.last.len()));
            bytes = rest;
            if next.len() == CHUNK {
                self.chunks.push(hash(next));
                continue;
            }
            self.last.extend_from_slice(next);
            if self.last.len() == CHUNK {
                self.chunks.push(hash(&self.last));
                self.last.clear();
            }
        }
    }

    /// Whether `file` holds it still: the last `back` bytes, from the chunk they start in, or all
    /// of it. If so, `file` is read on from its end.
    fn is_in(&self, file: &mut File, back: Option<u64>) -> io::Result<bool> {
        let back = back.map_or(usize::MAX, |b| (b as usize).div_ceil(CHUNK));
        let from = self.chunks.len().saturating_sub(back);
        file.seek(SeekFrom::Start((from * CHUNK) as u64))?;
        let mut buf = vec![0; CHUNK];
        // false where the file was cut short meanwhile
        let mut read = |buf: &mut [u8]| match file.read_exact(buf) {
            Err(e) if e.kind() == ErrorKind::UnexpectedEof => Ok(false),
            read => read.map(|()| true),
        };
        for &chunk in &self.chunks[from..] {
            if !read(&mut buf)? || hash(&buf) != chunk {
                return Ok(false);
            }
        }
        let last = &mut buf[..self.last.len()];
        Ok(read(last)? && *last == *self.last)
    }
}

fn hash(bytes: &[u8]) -> u64 {
    use std::hash::BuildHasher;
    foldhash::quality::FixedState::with_seed(0).hash_one(bytes)
}

/// Which file `file` is: its device and inode. `None` where ada doesn't tell (Windows).
fn id(file: &File) -> Option<(u64, u64)> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        file.metadata().ok().map(|m| (m.dev(), m.ino()))
    }
    #[cfg(not(unix))]
    {
        let _ = file;
        None
    }
}

/// How the input prints.
#[derive(Clone, Copy)]
struct How<'a> {
    path: &'a Path,
    forced: Option<FileType>,
    theme: &'a Theme,
    code_theme: &'a Theme,
    params: LayoutParams,
    dialect: Dialect,
}

/// Prints batches of the input as one document would print, the highlighting carried on.
struct Printer<'a> {
    how: How<'a>,
    /// The input's type, from the first batch.
    typed: Option<Typed<'a>>,
}

/// How a typed input's batches print.
enum Typed<'a> {
    Markdown,
    Text(Box<Pieces<'a>>),
}

/// A text input's batches, each printed as a piece of it.
struct Pieces<'a> {
    paint: Paint<'a>,
    filetype: FileType,
    /// The lexer as the last batch left it.
    kept: Option<Kept>,
    index: usize,
    /// The first line of the next batch.
    line: u32,
    spare: Option<Layout>,
}

impl<'a> Printer<'a> {
    fn new(how: How<'a>) -> Self {
        Printer { how, typed: None }
    }

    /// Print `text`, whole lines of the input but at its end.
    fn batch(&mut self, text: &str, w: &mut impl Write) -> io::Result<()> {
        let How { path, theme, .. } = self.how;
        let how = self.how;
        let typed = self.typed.get_or_insert_with(|| {
            let filetype = how.forced.unwrap_or_else(|| FileType::of(path, text));
            let FileType::Text { lang } = filetype else {
                return Typed::Markdown;
            };
            let params = LayoutParams {
                bare: true,
                ..filetype.params(how.params)
            };
            let theme = how.code_theme;
            let syntax = SyntaxTheme::new(&theme.syntax);
            let numbered = params.line_numbers != LineNumbers::Off;
            Typed::Text(Box::new(Pieces {
                paint: Paint {
                    theme,
                    lexer: Lexer::new(lang),
                    syntax,
                    lang,
                    params,
                    lines: if numbered { LINES } else { 0 },
                },
                filetype,
                kept: None,
                index: 0,
                line: 1,
                spare: None,
            }))
        });
        match typed {
            Typed::Markdown => {
                let filetype = how.forced.unwrap_or(FileType::Markdown);
                let doc = filetype.parse_with(path, text, how.dialect, &Embeds::default());
                let params = filetype.params(how.params);
                write(&doc, theme, params, Options::default(), w)
            }
            Typed::Text(pieces) => {
                let Pieces {
                    paint,
                    filetype,
                    kept,
                    index,
                    line,
                    spare,
                } = &mut **pieces;
                // text in its own colors shows without its escapes, and is highlighted from them
                let shown = match *filetype == FileType::ANSI {
                    true => highlight::ansi_shown(text),
                    false => filetype.shown_text(path, text),
                };
                let spans = match paint
                    .lang
                    .and_then(|l| highlight::key_of(Some(l), *index as u64))
                {
                    Some(key) => {
                        let lang = paint.lang.unwrap_or_default();
                        let read = if *filetype == FileType::ANSI {
                            text
                        } else {
                            &shown
                        };
                        let (spans, next) =
                            Highlighter::carried(key, lang, read, kept.take(), &paint.syntax);
                        *kept = next;
                        Some(spans)
                    }
                    None => None,
                };
                let piece = Piece {
                    index: *index,
                    text: Text::from(&*shown),
                    first_line: *line,
                    state: Default::default(),
                    spans,
                    diff: None,
                    pen: None,
                };
                let lines = memchr::memchr_iter(b'\n', shown.as_bytes()).count() as u32;
                let layout = spare.take().unwrap_or_else(|| Layout::empty(paint.params));
                let (out, layout) = paint.piece(piece, layout);
                *spare = Some(layout);
                *index += 1;
                *line = line.saturating_add(lines);
                w.write_all(&out)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A blank line that comes by itself prints, and the lines after it are colored as they are
    /// when they all come at once.
    #[test]
    fn a_blank_line_alone_is_printed() {
        let theme = Theme::builtin();
        let printed = |lang, batches: &[&str]| {
            let params = LayoutParams {
                width: 60,
                max_width: None,
                table_mode: Default::default(),
                code_wrap: true,
                code_labels: false,
                bare: true,
                line_numbers: LineNumbers::Code,
                glyphs_gen: 0,
                properties: Default::default(),
                images: None,
            };
            let mut printer = Printer::new(How {
                path: Path::new("-"),
                forced: Some(FileType::Text { lang: Some(lang) }),
                theme: &theme,
                code_theme: &theme,
                params,
                dialect: Dialect::default(),
            });
            let mut out = Vec::new();
            for batch in batches {
                printer.batch(batch, &mut out).unwrap();
            }
            String::from_utf8(out).unwrap()
        };
        for lang in ["Rust", crate::highlight::ANSI] {
            let whole = printed(lang, &["let a = 1; /* x\n\n\n*/ let b = 2;\n"]);
            assert_eq!(whole.lines().count(), 4);
            let apart = printed(lang, &["let a = 1; /* x\n", "\n", "\n", "*/ let b = 2;\n"]);
            assert_eq!(apart, whole, "{lang}");
        }
        assert_eq!(printed("Rust", &["\n", "x\n"]), printed("Rust", &["\nx\n"]));
    }

    /// RLD-010: a file is known by what was read of it, however that was cut into reads.
    #[test]
    fn what_was_read_is_told_from_a_file_written_in_place() {
        let path = std::env::temp_dir().join(format!("ada-held-{}", std::process::id()));
        let bytes: Vec<u8> = (0..CHUNK * 3 + 100).map(|i| (i % 251) as u8).collect();
        let is_in = |held: &Held, now: &[u8], back| {
            std::fs::write(&path, now).unwrap();
            let mut file = File::open(&path).unwrap();
            let is_in = held.is_in(&mut file, back).unwrap();
            if is_in {
                assert_eq!(file.stream_position().unwrap(), held.len());
            }
            is_in
        };
        for size in [CHUNK, 1000, CHUNK - 1, bytes.len()] {
            let mut held = Held::default();
            bytes.chunks(size).for_each(|read| held.push(read));
            assert_eq!(held.len(), bytes.len() as u64);
            assert_eq!((held.chunks.len(), held.last.len()), (3, 100));
            let grown = [&bytes[..], b"more"].concat();
            assert!(is_in(&held, &bytes, None) && is_in(&held, &grown, Some(1)));
            assert!(!is_in(&held, &bytes[1..], None), "cut short");
            for at in [0, CHUNK * 2, CHUNK * 3, bytes.len() - 1] {
                let mut now = grown.clone();
                now[at] ^= 1;
                assert!(!is_in(&held, &now, None), "{at}");
                // the last chunk and what follows it
                assert_eq!(is_in(&held, &now, Some(1)), at < CHUNK * 2, "{at}");
            }
        }
        assert!(is_in(&Held::default(), b"", None));
        let _ = std::fs::remove_file(&path);
    }

    /// RLD-010: a followed file written in place is read again from its start, one appended to or
    /// touched isn't.
    #[test]
    fn a_file_written_in_place_starts_again() {
        let path = std::env::temp_dir().join(format!("ada-again-{}.log", std::process::id()));
        std::fs::write(&path, "one\ntwo\n").unwrap();
        let mut file = Followed::open(&path).unwrap();
        // told by hand, not by the watcher, whose times are the system's
        let (told, changes) = mpsc::channel();
        file.changes = changes;
        let changed = || Msg::FileChanged {
            path: path.clone(),
            mtime: None,
        };
        let mut secs = 1;
        // what is read after the file holds `now`, up to its end
        let mut next = |now: &str| {
            std::fs::write(&path, now).unwrap();
            let written = File::options().write(true).open(&path).unwrap();
            let time = SystemTime::UNIX_EPOCH + Duration::from_secs(secs);
            written.set_modified(time).unwrap();
            secs += 1;
            told.send(changed()).unwrap();
            let mut read = String::new();
            loop {
                match file.next().unwrap() {
                    Got::Bytes(bytes) => read.push_str(std::str::from_utf8(&bytes).unwrap()),
                    Got::Reset(why) => read.push_str(&format!("[{why}]")),
                    Got::Paused | Got::Ended => return read,
                }
            }
        };
        assert_eq!(next("one\ntwo\n"), "one\ntwo\n");
        assert_eq!(next("one\ntwo\n"), "", "touched");
        assert_eq!(next("one\ntwo\nthree\n"), "three\n");
        assert_eq!(next("one\nTWO\nthree\n"), "[rewritten]one\nTWO\nthree\n");
        assert_eq!(
            next("zero\none\nTWO\nthree\n"),
            "[rewritten]zero\none\nTWO\nthree\n"
        );
        assert_eq!(next("one\n"), "[truncated]one\n");
        let _ = std::fs::remove_file(&path);
    }

    /// ACT-027: a binary input is no text to follow.
    #[test]
    fn a_binary_input_is_refused() {
        let refused = |name: &str, read: &[u8], all, forced| {
            is_bytes(Path::new(name), read, all, FileType::named(forced))
        };
        // SEQUENCE { INTEGER 5, INTEGER 6 }, without a zero byte
        let der = [0x30, 6, 2, 1, 5, 2, 1, 6];
        assert!(refused("a.der", &der, true, "") && refused("-", b"\x7fELF\0", false, ""));
        assert!(refused("a.log", b"words\n", true, "hex"));
        assert!(!refused("a.bin", b"\x7fELF\0", true, "txt"));
        assert!(!refused("a.log", b"words\n", true, "") && !refused("a.der", b"", true, ""));
        // text, whether or not `ada-hex` is there to show what it holds
        let pem = format!(
            "-----BEGIN X-----\n{}\n-----END X-----\n",
            crate::encoded::tests::DER
        );
        assert!(!refused("a.pem", pem.as_bytes(), true, ""));
    }
}
