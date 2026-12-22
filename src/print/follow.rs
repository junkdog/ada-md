//! `--print --follow` (FEAT-027, ADR-49): print the input, then keep printing what's appended to
//! it, as `tail -f` does, until the input ends (a pipe) or ada is stopped (a file). It prints
//! whole lines a batch at a time: what a pipe gave until it paused, or what a file grew by, a
//! `TAKE` at most, each batch a piece painted as the streaming print paints one
//! ([`super::stream`]), its highlighting carried on from the batch before. Markdown prints each
//! batch as a note of its own. A file waits for its next change on the live-reload watcher, so
//! following costs nothing while nothing is written; one that's truncated or replaced is printed
//! again from its start, as `tail -F` reopens it, with a note on stderr. A binary input is refused, as a
//! view of it can't be read on.

use std::fs::File;
use std::io::{self, ErrorKind, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver};
use std::time::Duration;

use ada_tlv::utf16::Decoder;

use crate::app::{Msg, Watcher};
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
        false => Input::File(Followed::open(path)?),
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
    /// A file truncated, or replaced under its name: it's read again from its start.
    Reset(&'static str),
}

enum Input {
    Pipe(Chunks),
    File(Followed),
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
    changes: Receiver<Msg>,
    _watcher: Watcher,
}

impl Followed {
    fn open(path: &Path) -> io::Result<Self> {
        let file = File::open(path)?;
        let (tx, changes) = mpsc::channel();
        let mut watcher = Watcher::new(tx);
        watcher.watch(path.to_owned(), crate::images::mtime_of(path), Vec::new());
        Ok(Followed {
            path: path.to_owned(),
            id: id(&file),
            file,
            paused: false,
            changes,
            _watcher: watcher,
        })
    }

    fn next(&mut self) -> io::Result<Got> {
        loop {
            let mut buf = vec![0; 64 << 10];
            let n = match self.file.read(&mut buf) {
                Err(e) if e.kind() == ErrorKind::Interrupted => continue,
                n => n?,
            };
            if n > 0 {
                self.paused = false;
                buf.truncate(n);
                return Ok(Got::Bytes(buf));
            }
            if !std::mem::replace(&mut self.paused, true) {
                return Ok(Got::Paused);
            }
            // at the end: wait for the file to change, then see how
            if self.changes.recv().is_err() {
                return Ok(Got::Ended);
            }
            let at = self.file.stream_position()?;
            // another file under the name: that one from its start
            if let Ok(now) = File::open(&self.path)
                && id(&now).is_some_and(|now| Some(now) != self.id)
            {
                self.id = id(&now);
                self.file = now;
                self.paused = false;
                return Ok(Got::Reset("replaced"));
            }
            if self.file.metadata()?.len() < at {
                self.file.seek(SeekFrom::Start(0))?;
                self.paused = false;
                return Ok(Got::Reset("truncated"));
            }
        }
    }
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
                    lexer: Lexer::new(lang, &syntax),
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
