//! `--print` of a big text file, or of code ada lexes itself, a piece at a time (O-52). A whole
//! print holds the file, its layout and its highlighting at once, ~6× the file at the peak (476
//! MiB for an 80 MB log). Here a reader cuts the input into pieces of whole lines, workers
//! highlight, lay out and paint each piece as a document of its own, and the caller's thread writes them in order. The
//! output is the whole print's, byte for byte: a piece's rows are the rows its lines get in the
//! whole layout, numbered for the whole file; a file of code has no rows besides its lines'.
//!
//! Only ada's own lexers stream ([`Lexer`]). Where lines don't depend on each other, each piece
//! is highlighted on the thread that paints it; JSON's one state, a `/* */` comment left open,
//! the reader carries from piece to piece, scanning only the lines that can open or close one.
//! A diff is cut where a file's section starts, and the reader tells each piece what the lines before
//! it leave it, without lexing them (HL-026, [`DiffPieces`]).
//! Any other ada-parse language's state the reader carries by highlighting each piece itself,
//! in order, before handing it on (PRN-003): one thread lexes, the rest lay out and paint.
//! Text in its own colors is read on the threads that paint it, the reader finding the pen each piece
//! starts with; a piped man page is a carried language, once its struck characters are read (PRN-014,
//! `Shows`).

use std::borrow::Cow;
use std::collections::BTreeMap;
use std::fs::{self, File};
use std::io::{self, ErrorKind, Read, Write};
use std::panic::{self, AssertUnwindSafe};
use std::path::Path;
use std::sync::mpsc::{self, Receiver, SyncSender};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread;

use ada_tlv::utf16::Decoder;

use crate::app;
use crate::doc::{self, BlockKind};
use crate::filetype::{self, FileType};
use crate::highlight::{
    self, AnsiPen, Carrier, CodeSpans, DiffPiece, DiffPieces, Highlights, Lexer, SyntaxTheme,
};
use crate::layout::{self, Layout, LayoutParams, LineNumbers};
use crate::stdin::{Strip, Stripped};
use crate::text::Text;
use crate::theme::Theme;
use crate::ui::Painter;
use crate::utf8;

use super::{Overlay, Sgr, end_line, start_line};

/// Inputs smaller than this print whole: streaming them saves little.
const FIRST: usize = 1 << 20;

/// How much of a file is read to tell what it holds: more than [`crate::sniff`] looks at, and
/// little enough that the whole print, if it comes to that, finds malloc as it would have.
const SAMPLE: usize = 64 << 10;

/// About how much of the input a piece holds; a piece ends on a newline, so a longer line makes
/// a longer piece.
const PIECE: usize = 128 << 10;

/// [`PIECE`] for text in its own colors. The thread that paints a piece holds it with its escapes and
/// without them, and the reader, which hardly reads it, always has the most there may be waiting: at
/// [`PIECE`] they were 4 MiB of a print's peak on eight cores (PRN-021). Smaller ones still take more CPU.
const COLORED_PIECE: usize = PIECE / 2;

/// The most lines a piece holds: a short line can print many times its size, a row of code
/// background and all.
const LINES: usize = 1024;

/// Where the reader cuts: [`PIECE`] and [`LINES`], or smaller for the fuzzer (F-07), whose inputs
/// stay far under a piece.
#[doc(hidden)]
#[derive(Clone, Copy, Debug)]
pub struct Limits {
    /// About how many bytes a piece holds.
    pub piece: usize,
    /// The most lines a piece holds.
    pub lines: usize,
}

impl Limits {
    const DEFAULT: Limits = Limits {
        piece: PIECE,
        lines: LINES,
    };
}

/// How much is read at a time.
const READ: usize = 64 << 10;

/// The start of a file or stdin, and whether it prints a piece at a time.
pub enum Start {
    Stream(Stream),
    /// Print it whole, with what was read of stdin so far, which can't be read again.
    Whole(Vec<u8>),
}

/// An input that prints a piece at a time: what was read of it so far, and the rest.
pub struct Stream {
    first: Vec<u8>,
    rest: Box<dyn Read + Send>,
    lang: Option<&'static str>,
    shows: Shows,
    /// The file's line count, which sets the width of line numbers; 0 without them.
    lines: u32,
    limits: Limits,
}

/// How a stream's text shows (PRN-014): the piece-by-piece half of [`FileType::shown_text`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Shows {
    /// As it's read, its escapes gone by then.
    AsRead,
    /// In its own colors (FEAT-022): a piece keeps its escapes until it's painted. A `piped` one's
    /// control strings may end in a lone `0x9C` byte ([`crate::stdin::text`]).
    Colored { piped: bool },
    /// Without its characters struck over: a piped man page (X-188).
    Struck,
}

impl Shows {
    /// `bytes`, whole lines of the input, as text.
    fn text(self, bytes: &[u8]) -> Text {
        let text = match utf8::str(bytes) {
            Some(text) => Cow::Borrowed(text),
            None if matches!(self, Shows::Struck | Shows::Colored { piped: true }) => {
                crate::stdin::text(bytes.to_vec()).into()
            }
            None => String::from_utf8_lossy(bytes),
        };
        match (self, text) {
            (Shows::Struck, text) => highlight::ansi_shown(&text).into_owned().into(),
            (_, Cow::Borrowed(text)) => text.into(),
            (_, Cow::Owned(text)) => text.into(),
        }
    }

    /// What `text`, as [`Shows::text`] has it, shows once it's painted.
    fn shown(self, text: &str) -> Cow<'_, str> {
        match self {
            Shows::Colored { .. } => highlight::ansi_shown(text),
            Shows::AsRead | Shows::Struck => text.into(),
        }
    }
}

/// Read the start of `path` (`-` for stdin) and tell whether it streams: a text file, or code
/// in a language ada lexes itself, of 1 MiB (`FIRST`) or more, shown as `forced` or as what it
/// holds. With line numbers (`numbered`) the lines are counted first, which stdin can't do, nor text
/// in its own colors, whose last line may show as none.
pub fn start(path: &Path, forced: Option<FileType>, numbered: bool) -> Start {
    let stdin = path == Path::new("-");
    if stdin && numbered {
        return Start::Whole(Vec::new());
    }
    let by_path = FileType::by_path(path);
    if matches!(by_path, Some(FileType::Markdown | FileType::Image)) {
        return Start::Whole(Vec::new());
    }
    // a file's size tells whether it streams, and only its start is read to tell what it is;
    // stdin is read as far as that size
    let (mut rest, want, size): (Box<dyn Read + Send>, usize, Option<u64>) = if stdin {
        // as it comes: its type says whether its escapes are dropped (FEAT-022)
        (crate::stdin::input(), FIRST, None)
    } else {
        let big = fs::metadata(path).is_ok_and(|m| m.len() >= FIRST as u64);
        match File::open(path) {
            Ok(file) if big => {
                let size = app::size_past(&file, FIRST as u64);
                (Box::new(file), SAMPLE, size)
            }
            _ => return Start::Whole(Vec::new()),
        }
    };
    let whole = |first: Vec<u8>| Start::Whole(if stdin { first } else { Vec::new() });
    let mut first = Vec::new();
    let Ok(full) = fill(&mut rest, &mut first, want) else {
        return whole(first);
    };
    // a piped image is shown whole, as an image
    let image = stdin && forced.is_none() && filetype::image_ext(&first).is_some();
    // the text leaves out a byte order mark (PAR-029), which what is printed whole keeps until it is read
    let mark = utf8::mark_len(&first);
    // nor does text in UTF-16 stream, which the whole print reads as UTF-8 (ACT-028)
    let as_is =
        image || crate::hexview::is_view_of(&first[mark..]) || Decoder::of(&first).is_some();
    if !full || as_is || !first.contains(&b'\n') {
        return whole(first);
    }
    // and what isn't text, or is asked for so, as a view (ACT-006), told as the whole print tells it (ACT-025)
    match crate::hexview::takes_start(path, &mut first, &mut rest, size, forced) {
        Ok(false) => {}
        _ => return whole(first),
    }
    // the whole print's type: sniffing looks only at the first few KB and the first line
    let sniffed = || FileType::of(path, &String::from_utf8_lossy(&first[mark..]));
    let filetype = forced.unwrap_or_else(sniffed);
    let FileType::Text { lang } = filetype else {
        return whole(first);
    };
    let shows = match filetype {
        FileType::ANSI if numbered => return whole(first),
        FileType::ANSI => Shows::Colored { piped: stdin },
        FileType::MANPAGE if stdin => Shows::Struck,
        _ => Shows::AsRead,
    };
    let limits = match shows {
        Shows::Colored { .. } => Limits {
            piece: COLORED_PIECE,
            ..Limits::DEFAULT
        },
        Shows::AsRead | Shows::Struck => Limits::DEFAULT,
    };
    first.drain(..mark);
    // any other piped text without its escapes, wherever the reads cut them
    if stdin && shows == Shows::AsRead {
        let mut strip = Strip::default();
        let kept = strip.bytes(&mut first);
        first.truncate(kept);
        rest = Box::new(Stripped::new(rest, strip));
    }
    let lines = if numbered {
        match File::open(path).and_then(count_lines) {
            Ok(lines) => lines,
            Err(_) => return whole(first),
        }
    } else {
        0
    };
    Start::Stream(Stream {
        first,
        rest,
        lang,
        shows,
        lines,
        limits,
    })
}

/// Print `bytes`, a file of `lang`, as [`start`] would stream it, but cut at `limits`, `first`
/// bytes of it read before the rest, and line numbers counted as the whole print counts them. The fuzzer's way in (F-07): it checks the
/// output against [`super::render`] of the whole file. `lang` must be one a lexer highlights
/// (`None`, `"log"`, `"JSON"`, or any other ada-parse language, as `"Diff"` or `"bash"`, or
/// `git blame`'s, as `"Git Blame (Rust)"`). Text in its own colors ([`FileType::ANSI`]) and a man page
/// ([`FileType::MANPAGE`]) print as piped ones, which have no line numbers.
#[doc(hidden)]
pub fn write_bytes(
    bytes: &[u8],
    lang: Option<&'static str>,
    first: usize,
    limits: Limits,
    theme: &Theme,
    params: LayoutParams,
    w: &mut impl Write,
) -> io::Result<()> {
    let first = first.min(bytes.len());
    Stream {
        first: bytes[..first].to_vec(),
        rest: Box::new(io::Cursor::new(bytes[first..].to_vec())),
        lang,
        shows: match (FileType::Text { lang }) {
            FileType::ANSI => Shows::Colored { piped: true },
            FileType::MANPAGE => Shows::Struck,
            _ => Shows::AsRead,
        },
        lines: count_lines(bytes)?,
        limits: Limits {
            piece: limits.piece.max(1),
            lines: limits.lines.max(1),
        },
    }
    .write(theme, params, w)
}

/// Read into `buf` until it holds `n` bytes or the input ends. Whether it holds them.
fn fill(input: &mut impl Read, buf: &mut Vec<u8>, n: usize) -> io::Result<bool> {
    while buf.len() < n {
        if read_more(input, buf)? == 0 {
            return Ok(false);
        }
    }
    Ok(true)
}

/// Read up to [`READ`] more bytes onto `buf`; 0 at the end.
fn read_more(input: &mut impl Read, buf: &mut Vec<u8>) -> io::Result<usize> {
    let start = buf.len();
    buf.resize(start + READ, 0);
    let read = loop {
        match input.read(&mut buf[start..]) {
            Err(e) if e.kind() == ErrorKind::Interrupted => {}
            other => break other,
        }
    };
    buf.truncate(start + *read.as_ref().unwrap_or(&0));
    read
}

/// A file's lines as the whole document counts them ([`doc::Doc::line_count`]): one more than
/// its newlines, but for one that ends it. More than a `u32` counts fails, and the file is
/// read whole, which refuses it by its size.
fn count_lines(mut file: impl Read) -> io::Result<u32> {
    let mut buf = vec![0; 256 << 10];
    let (mut newlines, mut last) = (0usize, None);
    loop {
        let n = match file.read(&mut buf) {
            Err(e) if e.kind() == ErrorKind::Interrupted => continue,
            other => other?,
        };
        if n == 0 {
            break;
        }
        newlines += buf[..n].iter().filter(|&&b| b == b'\n').count();
        last = Some(buf[n - 1]);
    }
    u32::try_from(1 + newlines - usize::from(last == Some(b'\n'))).map_err(|_| too_many_lines())
}

/// A file of more lines than a `u32` counts, which takes 4 GiB of newlines.
fn too_many_lines() -> io::Error {
    io::Error::new(ErrorKind::FileTooLarge, "more than 4 Gi lines")
}

/// A line too long for a piece: 4 GiB or more.
fn line_too_long() -> io::Error {
    io::Error::new(ErrorKind::FileTooLarge, "a line of 4 GiB or more")
}

/// Where the next piece of `buf` ends: on the newline that ends its `lines`th line, or else the
/// last newline in its first `piece` bytes, or else the first one after them (`scanned` bytes
/// past them are known to hold none). Never on the first byte, which would make a piece of a
/// lone empty line. `None` until `buf` holds a piece. The newlines are found by memchr's vector
/// search: a byte at a time, the reader's scans were 14% of a log's print's instructions, on
/// the one thread that feeds the rest, which waited on it (HL-011).
fn cut(buf: &[u8], scanned: usize, limits: Limits) -> Option<usize> {
    let head = &buf[..buf.len().min(limits.piece)];
    let mut newlines = memchr::memchr_iter(b'\n', head);
    // at the first byte only with `lines` 1, which the fuzzer sets: take the next newline
    let nth = match newlines.nth(limits.lines - 1) {
        Some(0) => newlines.next(),
        nth => nth,
    };
    if nth.is_some() {
        return nth;
    }
    if buf.len() < limits.piece {
        return None;
    }
    if let Some(c) = memchr::memrchr(b'\n', head).filter(|&c| c > 0) {
        return Some(c);
    }
    let from = scanned.max(limits.piece);
    memchr::memchr(b'\n', &buf[from..]).map(|c| from + c)
}

/// A run of whole lines of the input.
pub(super) struct Piece {
    pub(super) index: usize,
    pub(super) text: Text,
    /// The file's line number of its first line.
    pub(super) first_line: u32,
    /// The lexer's state at its start: JSON's `/* */` left open, else the default.
    pub(super) state: ada_parse::State,
    /// Its highlighting, done by the reader for a [`Lexer::Carry`] language but a diff, or by whoever
    /// carries the lexer from piece to piece (`--print --follow`'s).
    pub(super) spans: Option<CodeSpans>,
    /// How a diff's piece is highlighted, on the thread that paints it.
    pub(super) diff: Option<DiffPiece>,
    /// The pen its first line starts with, when `text` still has the escapes of text in its own
    /// colors: the thread that paints it reads them.
    pub(super) pen: Option<AnsiPen>,
}

/// What every piece is painted with.
pub(super) struct Paint<'a> {
    pub(super) theme: &'a Theme,
    pub(super) syntax: SyntaxTheme,
    pub(super) lexer: Lexer,
    pub(super) lang: Option<&'static str>,
    pub(super) params: LayoutParams,
    pub(super) lines: u32,
}

impl Paint<'_> {
    /// Paint a piece; `spare` is a layout no longer needed, and comes back for the next piece.
    pub(super) fn piece(&self, piece: Piece, spare: Layout) -> (Vec<u8>, Layout) {
        let text = match piece.pen {
            Some(_) => highlight::ansi_shown(&piece.text).into_owned().into(),
            None => piece.text.clone(),
        };
        let doc = doc::file::code_piece(text, self.lang, piece.first_line, piece.index as u64);
        let BlockKind::Code(code) = &doc.blocks[0].kind else {
            unreachable!("a piece is one code block");
        };
        let spans = match (&self.lexer, piece.spans, piece.diff) {
            (_, Some(spans), _) => Some(spans),
            (_, None, Some(diff)) => {
                highlight::key(code).map(|key| diff.highlight(key, &code.text, &self.syntax))
            }
            (Lexer::Carry(_), None, None) => None,
            (lexer, None, None) => match piece.pen {
                Some(pen) => highlight::key(code)
                    .map(|key| highlight::ansi_piece(key, &piece.text, pen, &self.syntax)),
                None => lexer.highlight(code, &self.syntax, piece.state).0,
            },
        };
        let mut highlights = Highlights::default();
        if let Some(spans) = spans {
            highlights.insert(Arc::new(spans));
        }
        let layout =
            layout::relayout_piece(&doc, &self.theme.glyphs, self.params, self.lines, spare);
        let painter = Painter {
            theme: self.theme,
            layout: &layout,
            highlights: &highlights,
            lexer: None,
            code_x: 0,
            links: &[],
        };
        let mut out = Vec::with_capacity(piece.text.len() * 2);
        let mut sgr = Sgr::new();
        for row in layout.reader() {
            let line = start_line(&painter, &Overlay::default(), &row, &mut out, &mut sgr);
            end_line(&line, &mut out);
        }
        (out, layout)
    }
}

impl Stream {
    /// Print to stdout. A closed pipe (fzf moving on) is not an error.
    pub fn run(self, theme: &Theme, params: LayoutParams) -> io::Result<()> {
        let mut stdout = io::stdout().lock();
        match self
            .write(theme, params, &mut stdout)
            .and_then(|()| stdout.flush())
        {
            Err(e) if e.kind() == ErrorKind::BrokenPipe => Ok(()),
            result => result,
        }
    }

    fn write(self, theme: &Theme, params: LayoutParams, w: &mut impl Write) -> io::Result<()> {
        let syntax = SyntaxTheme::new(&theme.syntax);
        let lexer = Lexer::new(self.lang);
        let params = FileType::Text { lang: self.lang }.params(params);
        let paint = Paint {
            theme,
            syntax,
            lexer,
            lang: self.lang,
            params,
            lines: if params.line_numbers == LineNumbers::Off {
                0
            } else {
                self.lines
            },
        };
        let workers = crate::cores();
        app::arenas(workers);
        // pieces read and not yet written: bounds the memory
        let in_flight = 2 * workers;
        let (
            Stream {
                first,
                rest,
                shows,
                limits,
                ..
            },
            paint,
        ) = (self, &paint);
        let (jobs_tx, jobs) = mpsc::sync_channel::<Piece>(in_flight);
        let jobs = Mutex::new(jobs);
        let (done_tx, done) = mpsc::channel();
        thread::scope(|s| {
            // dropped when the writing stops, or panics, so that a reader waiting for a token
            // stops too
            let (tokens_tx, tokens) = mpsc::sync_channel(in_flight);
            for _ in 0..in_flight {
                let _ = tokens_tx.send(());
            }
            let lexer = &paint.lexer;
            let carry = match *lexer {
                Lexer::Carry(highlight::Carry::DIFF) => {
                    Carried::Diff(Box::new(DiffPieces::new(&paint.syntax)))
                }
                Lexer::Carry(lang) => {
                    let carrier = Box::new(Carrier::new(lang, &paint.syntax));
                    Carried::Spans(carrier, paint.lang)
                }
                _ => Carried::Nothing,
            };
            let how = (limits, shows, lexer);
            let reader = s.spawn(move || read_pieces(rest, first, how, carry, &tokens, &jobs_tx));
            for _ in 0..workers {
                let (jobs, done_tx) = (&jobs, done_tx.clone());
                s.spawn(move || {
                    let mut spare = Layout::empty(paint.params);
                    loop {
                        let job = jobs.lock().unwrap_or_else(PoisonError::into_inner).recv();
                        let Ok(piece) = job else {
                            return;
                        };
                        // a panic stops the writing, which would wait for this piece, then goes
                        // on as it would in a whole print
                        let index = piece.index;
                        let painted =
                            panic::catch_unwind(AssertUnwindSafe(|| paint.piece(piece, spare)));
                        let (out, layout) = match painted {
                            Ok(painted) => painted,
                            Err(panic) => {
                                let _ = done_tx.send((index, None));
                                panic::resume_unwind(panic);
                            }
                        };
                        spare = layout;
                        if done_tx.send((index, Some(out))).is_err() {
                            return;
                        }
                    }
                });
            }
            drop(done_tx);
            let written = write_in_order(done, &tokens_tx, w);
            drop(tokens_tx);
            let read = reader.join().expect("reader thread");
            written.and(read)
        })
    }
}

/// Write the painted pieces as they come back, in order, handing back a token for each to let
/// the reader read on. A piece that comes back unpainted stops the writing.
fn write_in_order(
    done: Receiver<(usize, Option<Vec<u8>>)>,
    tokens: &SyncSender<()>,
    w: &mut impl Write,
) -> io::Result<()> {
    let mut waiting = BTreeMap::new();
    let mut next = 0;
    for (index, out) in done {
        waiting.insert(index, out);
        while let Some(out) = waiting.remove(&next) {
            let Some(out) = out else {
                return Err(io::Error::other("a piece of the file failed to print"));
            };
            w.write_all(&out)?;
            next += 1;
            let _ = tokens.send(());
        }
    }
    Ok(())
}

/// What the reader of a [`Lexer::Carry`] language's pieces does for their highlighting.
enum Carried<'a> {
    Nothing,
    /// Highlights each, with the file's language.
    Spans(Box<Carrier<'a>>, Option<&'a str>),
    /// A diff's: tells how each is.
    Diff(Box<DiffPieces<'a>>),
}

/// Cut the input, `buf` read of it so far and `input` the rest, into pieces of whole lines, a
/// piece for each token. A piece ends on a newline and is never the lone newline of an empty
/// line, which [`doc::code_lines`] would read as no line at all; at the end, the file's last
/// empty line joins the piece before it for the same reason. With `carry`, for a [`Lexer::Carry`]
/// language, each piece is highlighted as it is sent, after any such join, and before waiting for
/// its token, so that lexing goes on while the workers paint; a diff's isn't yet, but what it's
/// highlighted by is found then. A diff is read past its piece (FEAT-023): with the next piece and
/// the whole lines read after it, read on until they're [`Carrier::enough_ahead`].
fn read_pieces(
    mut input: impl Read,
    mut buf: Vec<u8>,
    (limits, shows, lexer): (Limits, Shows, &Lexer),
    mut carry: Carried,
    tokens: &Receiver<()>,
    jobs: &SyncSender<Piece>,
) -> io::Result<()> {
    let is_diff = matches!(carry, Carried::Diff(_));
    let mut send = |mut piece: Piece, ahead: &[&str]| {
        match &mut carry {
            Carried::Nothing => {}
            Carried::Spans(carrier, lang) => {
                let key = highlight::key_of(*lang, piece.index as u64);
                piece.spans = key.map(|key| carrier.highlight(key, &piece.text, ahead));
            }
            Carried::Diff(pieces) => piece.diff = Some(pieces.next(&piece.text, ahead)),
        }
        tokens.recv().is_ok() && jobs.send(piece).is_ok()
    };
    let (mut index, mut line, mut state) = (0, 1, ada_parse::State::default());
    let mut pen = matches!(shows, Shows::Colored { .. }).then(AnsiPen::default);
    // a piece is a document of its own, its offsets `u32`s (PAR-001); under the cap, the last
    // empty line can still join it
    let mut piece = |text: &[u8]| {
        if text.len() as u64 >= app::MAX_DOC_BYTES {
            return Err(line_too_long());
        }
        let text = shows.text(text);
        let p = Piece {
            index,
            first_line: line,
            state,
            spans: None,
            diff: None,
            pen,
            text,
        };
        pen = pen.map(|pen| pen.after(&p.text));
        index += 1;
        let newlines = memchr::memchr_iter(b'\n', p.text.as_bytes()).count();
        line = u32::try_from(newlines)
            .ok()
            .and_then(|n| line.checked_add(n))
            .ok_or_else(too_many_lines)?;
        state = lexer.state_after(&p.text, state);
        Ok::<_, io::Error>(p)
    };
    let mut pending: Option<Piece> = None;
    // bytes of `buf` past `limits.piece` known to hold no newline
    let mut scanned = 0;
    let mut eof = false;
    loop {
        let cut = loop {
            if let Some(c) = cut(&buf, scanned, limits) {
                break Some(c);
            }
            if buf.len() >= limits.piece {
                scanned = buf.len();
            }
            if eof {
                break None;
            }
            // no newline in 4 GiB: stop before holding more
            if buf.len() as u64 >= app::MAX_DOC_BYTES {
                return Err(line_too_long());
            }
            eof = read_more(&mut input, &mut buf)? == 0;
        };
        let Some(mut cut) = cut else {
            break;
        };
        if is_diff {
            cut = DiffPieces::cut(&buf[..=cut]).unwrap_or(cut);
        }
        let p = piece(&buf[..=cut])?;
        buf.drain(..=cut);
        // stdin's start, or a long line, is read out: its room goes back
        let room = limits.piece + READ;
        if buf.len() <= room && buf.capacity() > 4 * room {
            buf.shrink_to(room);
        }
        scanned = 0;
        let Some(sent) = pending.replace(p) else {
            continue;
        };
        let next = pending.as_ref().map_or("", |p| &p.text);
        if !is_diff {
            if !send(sent, &[]) {
                return Ok(());
            }
            continue;
        }
        // `buf`'s whole lines, but at the end
        let whole = |buf: &[u8], eof: bool| match memchr::memrchr(b'\n', buf) {
            _ if eof => buf.len(),
            Some(i) => i + 1,
            None => 0,
        };
        let newlines = memchr::memchr_iter(b'\n', next.as_bytes()).count();
        // a line past what's held, read until it's longer than any a carrier reads ahead
        // through (PGR-008): its start stands for it, as much as a carrier tells of it
        let mut long = false;
        while !eof {
            let lines = newlines + memchr::memchr_iter(b'\n', &buf).count();
            if Carrier::enough_ahead(lines, next.len() + whole(&buf, eof)) {
                break;
            }
            let tail = buf.len() - whole(&buf, eof);
            if Carrier::enough_ahead(0, tail) {
                long = true;
                break;
            }
            eof = read_more(&mut input, &mut buf)? == 0;
        }
        let held = match long {
            true => String::from_utf8_lossy(&buf),
            false => String::from_utf8_lossy(&buf[..whole(&buf, eof)]),
        };
        if !send(sent, &[next, &held]) {
            return Ok(());
        }
    }
    // escapes after the last newline make no line (PGR-008)
    if shows != Shows::AsRead && shows.shown(&shows.text(&buf)).is_empty() {
        buf.clear();
    }
    // what's left after the last cut: nothing, the last empty line, or the last piece
    let mut last = match pending {
        Some(mut p) if buf.is_empty() || buf == b"\n" => {
            if !buf.is_empty() {
                p.text = format!("{}\n", p.text).into();
            }
            p
        }
        Some(p) => {
            if !send(p, &[&String::from_utf8_lossy(&buf)]) {
                return Ok(());
            }
            piece(&buf)?
        }
        None => piece(&buf)?,
    };
    // the whole input a blank line, which the whole print has no row for: the fuzzer's only
    if last.index == 0 && shows.shown(&last.text) == "\n" {
        last.text = Text::default();
    }
    send(last, &[]);
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::fmt::Write as _;
    use std::io::Cursor;

    use super::*;
    use crate::print::{Options, render};

    /// Under Miri the tests cut pieces 32 times smaller, of inputs 32 times smaller: it takes minutes
    /// for a print of several real pieces. These shadow the module's own [`super::PIECE`] and
    /// [`super::LINES`] here; natively they are the same.
    const DIV: usize = if cfg!(miri) { 32 } else { 1 };
    const PIECE: usize = super::PIECE / DIV;
    const LINES: usize = super::LINES / DIV;
    /// The reader's cuts in these tests: [`Limits::DEFAULT`], but under Miri.
    const CUTS: Limits = Limits {
        piece: PIECE,
        lines: LINES,
    };

    fn params(width: u16, line_numbers: LineNumbers) -> LayoutParams {
        LayoutParams {
            width,
            max_width: None,
            table_mode: Default::default(),
            code_wrap: true,
            code_labels: true,
            bare: false,
            line_numbers,
            glyphs_gen: 0,
            properties: Default::default(),
            images: None,
        }
    }

    /// PAR-029: a byte order mark isn't in what streams, nor in the way of its type.
    #[test]
    #[cfg_attr(miri, ignore)]
    fn a_byte_order_mark_doesnt_stream() {
        let path = std::env::temp_dir().join(format!("ada-stream-bom-{}", std::process::id()));
        let text = "#!/bin/sh\n".to_owned() + &"echo a\n".repeat(FIRST / 7 + 1);
        fs::write(&path, format!("\u{feff}{text}")).unwrap();
        let Start::Stream(mut stream) = start(&path, None, true) else {
            panic!("printed whole");
        };
        fs::remove_file(&path).unwrap();
        stream.rest.read_to_end(&mut stream.first).unwrap();
        assert!(stream.first == text.as_bytes());
        let lang = stream.lang;
        assert!(lang.is_some());
        assert_eq!(FileType::of(Path::new("a"), &text), FileType::Text { lang });
        assert_eq!(stream.lines as usize, text.lines().count());
    }

    /// Print `bytes` in `lang` whole and a piece at a time, and check that the two agree.
    fn same(bytes: &[u8], lang: Option<&'static str>, width: u16, numbers: LineNumbers) {
        same_at(bytes, lang, width, numbers, CUTS);
    }

    /// [`same`], with the reader cutting at `limits`, laid out bare as a print does and not.
    fn same_at(
        bytes: &[u8],
        lang: Option<&'static str>,
        width: u16,
        numbers: LineNumbers,
        limits: Limits,
    ) {
        let text = String::from_utf8_lossy(bytes);
        let doc = FileType::Text { lang }.parse(Path::new("x"), &text, Default::default());
        for bare in [false, true] {
            let params = LayoutParams {
                bare,
                ..params(width, numbers)
            };
            same_laid_out(bytes, lang, &doc, params, limits);
        }
    }

    /// [`same_at`] with `params`, for `doc`, which is `bytes` parsed.
    fn same_laid_out(
        bytes: &[u8],
        lang: Option<&'static str>,
        doc: &crate::doc::Doc,
        params: LayoutParams,
        limits: Limits,
    ) {
        let theme = Theme::builtin();
        let filetype = FileType::Text { lang };
        let whole = render(doc, &theme, filetype.params(params), Options::default());
        let lines = count_lines(bytes).unwrap();
        assert_eq!(lines, doc.line_count());
        let split = bytes.len().min(SAMPLE);
        let stream = Stream {
            first: bytes[..split].to_vec(),
            rest: Box::new(Cursor::new(bytes[split..].to_vec())),
            lang,
            shows: Shows::AsRead,
            lines,
            limits,
        };
        let mut out = Vec::new();
        stream.write(&theme, params, &mut out).unwrap();
        let streamed = String::from_utf8(out).unwrap();
        if streamed != whole {
            let (a, b): (Vec<_>, Vec<_>) = (whole.lines().collect(), streamed.lines().collect());
            let at = a
                .iter()
                .zip(&b)
                .position(|(a, b)| a != b)
                .unwrap_or(a.len().min(b.len()));
            panic!(
                "{lang:?}, bare {}, {} bytes: whole {} lines, streamed {}; first difference at line {at}:\n{:?}\n{:?}",
                params.bare,
                bytes.len(),
                a.len(),
                b.len(),
                a.get(at),
                b.get(at),
            );
        }
    }

    /// Journal lines of varied lengths, some with tabs, past several pieces.
    fn log(lines: usize) -> String {
        let mut out = String::new();
        for i in 0..lines {
            let level = ["INFO", "WARN", "ERROR", "debug"][i % 4];
            let pad = "x".repeat(i * 7 % 180);
            let _ = writeln!(
                out,
                "2026-10-19T18:{:02}:{:02}+0200 host unit[{i}]: {level} id=0x{i:x}\tpath=/a/b \"q {pad}\"",
                i / 60 % 60,
                i % 60
            );
        }
        out
    }

    #[test]
    fn a_streamed_log_prints_as_a_whole_one() {
        let text = log(5000 / DIV);
        let numbers = LineNumbers::Code;
        for ending in ["", "\n", "\n\n", "\n\n\n", "tail without a newline"] {
            same(
                format!("{text}{ending}").as_bytes(),
                Some("log"),
                100,
                numbers,
            );
        }
        same(
            format!("\n{text}").as_bytes(),
            Some("log"),
            100,
            LineNumbers::Off,
        );
        same(
            text.replace('\n', "\r\n").as_bytes(),
            Some("log"),
            100,
            numbers,
        );
        same(text.as_bytes(), Some("log"), 23, numbers);
        // a line longer than a piece, inside and at the end
        let long = "y".repeat(PIECE + 1000);
        let (head, tail) = text.split_at(text.len() / 2);
        let cut = head.rfind('\n').unwrap() + 1;
        let inside = format!("{}{long}\n{}{tail}", &head[..cut], &head[cut..]);
        same(inside.as_bytes(), Some("log"), 100, numbers);
        same(
            format!("{text}{long}\n\n").as_bytes(),
            Some("log"),
            100,
            numbers,
        );
        // invalid UTF-8, read as replacement characters either way
        let mut bad = text.clone().into_bytes();
        for i in (100..bad.len()).step_by(7777 / DIV) {
            bad[i] = 0xff;
        }
        same(&bad, Some("log"), 100, numbers);
    }

    #[test]
    fn short_lines_make_pieces_of_many_lines() {
        let text = "a line\n\n\n".repeat(LINES * 3);
        same(text.as_bytes(), None, 80, LineNumbers::Code);
        same(format!("{text}\n").as_bytes(), None, 80, LineNumbers::Off);
    }

    /// Blank lines at the start, the end and alone, wherever the pieces are cut.
    #[test]
    fn blank_lines_print_as_the_whole_does() {
        for text in [
            "",
            "\n",
            "\n\n",
            "\n\n\n",
            "a\n\n",
            "\na",
            "\n\na\n\n\n",
            "a\n\n\nb\n",
            "\r\n",
        ] {
            for (piece, lines) in [(1, 1), (1, 9), (2, 1), (3, 2), (64, 1)] {
                for lang in [None, Some("Rust")] {
                    let limits = Limits { piece, lines };
                    same_at(text.as_bytes(), lang, 40, LineNumbers::Code, limits);
                }
            }
        }
    }

    #[test]
    fn json_comments_carry_over_pieces() {
        let mut text = String::from("{\n");
        // four rounds of a comment across pieces; under Miri's smaller pieces, rounds to match
        let round = if cfg!(miri) { 100 } else { 1500 };
        for i in 0..4 * round {
            match i % round {
                10 => text.push_str("  /* a comment that runs on\n"),
                // the comment closes LINES lines later, pieces after it opened
                c if c == 10 + LINES + 7 => {
                    text.push_str("  still \"/*\" inside */ \"k\": 1, /* open\n");
                }
                c if c == 10 + LINES + 9 => {
                    text.push_str("  closed */ \"url\": \"http://x/*y\", // /* no\n");
                }
                // a `*/` in a string, but not inside the comment, where it would close it
                c if c > 10 + LINES + 9 => {
                    let _ = writeln!(text, "  \"key{i}\": [{i}, true, null, \"v*/\"],");
                }
                _ => {
                    let _ = writeln!(text, "  \"key{i}\": [{i}, true, null],");
                }
            }
        }
        text.push_str("}\n");
        same(text.as_bytes(), Some("JSON"), 100, LineNumbers::Code);
        same(text.as_bytes(), Some("JSON"), 31, LineNumbers::Off);
    }

    /// Print `bytes`, piped, as `filetype` whole and a piece at a time, cut at each of `cuts` (bytes and
    /// lines), and check that they agree.
    fn same_piped(bytes: &[u8], filetype: FileType, cuts: &[(usize, usize)]) {
        let theme = Theme::builtin();
        let FileType::Text { lang } = filetype else {
            panic!("{filetype:?}");
        };
        let text = crate::stdin::text(bytes.to_vec());
        let doc = filetype.parse(Path::new("-"), &text, Default::default());
        let params = LayoutParams {
            bare: true,
            ..params(40, LineNumbers::Off)
        };
        let whole = render(&doc, &theme, filetype.params(params), Options::default());
        for &(piece, lines) in cuts {
            let limits = Limits { piece, lines };
            let mut out = Vec::new();
            write_bytes(bytes, lang, 0, limits, &theme, params, &mut out).unwrap();
            let out = String::from_utf8(out).unwrap();
            assert!(
                out == whole,
                "{filetype:?}, {limits:?}, {text:?}: whole\n{whole:?}\nstreamed\n{out:?}"
            );
        }
    }

    /// Cuts at every line, and wider ones.
    const EVERYWHERE: [(usize, usize); 4] = [(1, 1), (30, 9), (64, 2), (700, 9)];

    /// PRN-014: the pen a piece starts with, whatever set it: lines before it that reset it or don't,
    /// that move over themselves, erase, or fill their row.
    #[test]
    fn text_in_its_own_colors_streams() {
        let lines = [
            "\x1b[31mred\x1b[m plain",
            "\x1b[1;32mopen, bold",
            "still \x1b[4munderlined\x1b[24m",
            "\x1b[48;5;17mon blue\x1b[K",
            "",
            "\x1b[K",
            "10%\r\x1b[33m100%",
            "a\tb\x1b[3D\x1b[7mc\x1b[27m",
            "\x1b[0;38;2;1;2;3mrgb \x1b]8;;http://a\x1b[35m link\x1b\\",
            "crlf\x1b[39m\r",
            "a\t\x1b[1;0Kb\t",
            "a\t\x1b[3K",
            "\x1b[3",
            "1m no sequence \x1b[?1m\x1b[0",
            "\x1b[00mzeros",
            "X\x08Xo\x08o _\x08u \x1b[95m",
            "a line longer than the width it is wrapped at, in its color still",
        ];
        let text: String = (0..85)
            .map(|i| lines[i * 7 % lines.len()].to_owned() + "\n")
            .collect();
        for ending in ["", "\n", "\n\n", "\x1b[m", "\n\x1b[m", "\x1b[m\n", "tail"] {
            let text = format!("{text}{ending}");
            // Miri takes minutes for them all
            if cfg!(miri) && ending != "\n\x1b[m" {
                continue;
            }
            same_piped(text.as_bytes(), FileType::ANSI, &EVERYWHERE);
            same_piped(text.as_bytes(), FileType::MANPAGE, &EVERYWHERE);
        }
        // each beside every other: how a line reads may not hang on lines past a cut
        for a in lines {
            for b in lines.iter().filter(|_| !cfg!(miri)) {
                same_piped(format!("{a}\n{b}").as_bytes(), FileType::ANSI, &[(1, 1)]);
            }
        }
        // a control string that a lone 0x9C ends, and bytes that aren't UTF-8
        let bytes = b"\x1b[31m\x1b]0;t\x9cshown\n\xff\xfe\n\x1b]0;t\x9cb\n".repeat(3);
        same_piped(&bytes, FileType::ANSI, &EVERYWHERE);
    }

    /// Text that shows as nothing, or as blank lines, once its escapes are read.
    #[test]
    fn colored_blank_lines_print_as_the_whole_does() {
        for text in [
            "\x1b[m",
            "\x1b[m\n",
            "\x1b[m\n\x1b[m",
            "\n\x1b[m",
            "\x1b[m\n\n",
            "\x1b[m\n\x1b[m\n",
            "a\n\x1b[m\n",
            "a\n\x1b[m",
            "\x1b[41m\x1b[K\n\x1b[K",
            "\r\t",
        ] {
            for filetype in [FileType::ANSI, FileType::MANPAGE] {
                same_piped(text.as_bytes(), filetype, &EVERYWHERE);
            }
        }
    }

    /// PRN-014: a page's bold and underline, struck over, and its lexer's state past the cuts.
    #[test]
    fn a_man_page_streams() {
        let bold = |s: &str| {
            s.chars()
                .fold(String::new(), |o, c| o + &format!("{c}\x08{c}"))
        };
        let mut text = String::from("ADA(1)      User Commands      ADA(1)\n\n");
        for i in 0..12 {
            let name = bold(["NAME", "SYNOPSIS", "OPTIONS"][i % 3]);
            let flag = bold("--flag");
            let _ = writeln!(
                text,
                "{name}\n       ada {flag} _\x08f_\x08i_\x08l_\x08e\n\n       {flag}=N  see ls(1), \"x\"\n"
            );
        }
        assert_eq!(FileType::of(Path::new("-"), &text), FileType::MANPAGE);
        same_piped(text.as_bytes(), FileType::MANPAGE, &EVERYWHERE);
    }

    /// PRN-014: a file `-l ansi` names streams, but with line numbers.
    #[test]
    #[cfg_attr(miri, ignore)]
    fn a_colored_file_streams() {
        let path = std::env::temp_dir().join(format!("ada-stream-ansi-{}", std::process::id()));
        fs::write(&path, "\x1b[31mred\n".repeat(FIRST / 9 + 1)).unwrap();
        let started = |numbered| start(&path, Some(FileType::ANSI), numbered);
        let (plain, numbered) = (started(false), started(true));
        fs::remove_file(&path).unwrap();
        let Start::Stream(stream) = plain else {
            panic!("printed whole");
        };
        assert_eq!(stream.shows, Shows::Colored { piped: false });
        assert!(matches!(numbered, Start::Whole(_)));
    }

    /// `reps` times: a few lines of `plain`, then `open`, `inside` lines past several pieces
    /// (some with a tab), and `close`, so that a lexer's state stays open across cuts.
    fn carried(plain: &str, open: &str, inside: &str, close: &str, reps: usize) -> String {
        let mut out = String::new();
        for r in 0..reps {
            // Miri takes minutes for the longer ones; its `LINES` are fewer too
            for i in 0..if cfg!(miri) { 10 } else { 40 } {
                let _ = writeln!(out, "{}", plain.replace('#', &(r * 100 + i).to_string()));
            }
            out.push_str(open);
            out.push('\n');
            for i in 0..LINES + if cfg!(miri) { 10 } else { 300 } {
                let tab = if (r + i) % 97 == 0 { "\t" } else { "" };
                let _ = writeln!(out, "{tab}{}", inside.replace('#', &i.to_string()));
            }
            out.push_str(close);
            out.push('\n');
        }
        out
    }

    /// Small pieces, so that cuts fall everywhere in the short inputs.
    const SMALL: Limits = Limits {
        piece: 700,
        lines: 9,
    };

    /// FEAT-023: a diff's change blocks read ahead past a cut, as the whole print reads them: blocks
    /// of many sizes, some past the lines or bytes a block's words are compared in, pieces of a
    /// few lines, of one, and of a long line.
    #[test]
    fn a_diffs_change_blocks_read_across_pieces() {
        let mut text = String::from("diff --git a/m.rs b/m.rs\n--- a/m.rs\n+++ b/m.rs\n");
        // Miri takes minutes for 30 hunks; ten still hold each kind of block, past the lines
        // (h = 0) and the bytes (h = 3) a block's words are compared in
        for h in 0..if cfg!(miri) { 10 } else { 30 } {
            let (old, new) = match h % 10 {
                0 => (70, 2),
                1 => (3, 0),
                _ => (h % 4 + 1, h % 3 + 1),
            };
            let _ = writeln!(text, "@@ -1,{} +1,{} @@ fn f{h}()", old + 2, new + 2);
            let _ = writeln!(text, " fn context_{h}() {{}}");
            for i in 0..old {
                let long = if h % 7 == 3 {
                    "x".repeat(9000)
                } else {
                    String::new()
                };
                let _ = writeln!(text, "-\tlet x{i} = foo(a, {h}); // {long}");
            }
            for i in 0..new {
                let _ = writeln!(text, "+\tlet y{i} = foo(a, {h} + 1);");
            }
            let _ = writeln!(text, " }}");
        }
        let lang = Some("Diff");
        same(text.as_bytes(), lang, 100, LineNumbers::Code);
        let limits = [
            SMALL,
            Limits {
                piece: 64,
                lines: 1,
            },
            Limits {
                piece: 4000,
                lines: 2,
            },
        ];
        // Miri takes minutes for each of them: the first cuts by lines and by bytes
        for limits in &limits[..if cfg!(miri) { 1 } else { 3 }] {
            same_at(text.as_bytes(), lang, 80, LineNumbers::Off, *limits);
        }
    }

    /// PGR-005: a diff without `@@`, its lines' `\r`s, tabs and blanks told apart, its files' headers
    /// ending its blocks, reads across pieces as the whole.
    #[test]
    fn a_diff_without_hunks_reads_across_pieces() {
        let lang = Some("Diff");
        let mut text = String::new();
        // Miri takes minutes for 30; twelve still have a second file, and every ending
        for h in 0..if cfg!(miri) { 12 } else { 30 } {
            if h % 6 == 0 {
                let _ = writeln!(text, "--- a/m{h}.rs\n+++ b/m{h}.rs");
            }
            let _ = writeln!(text, " fn context_{h}() {{");
            for i in 0..h % 5 + 1 {
                let cr = if (h + i) % 3 == 0 { "\r" } else { "" };
                let _ = writeln!(text, "-\tlet x{i} = foo(a, {h});{cr}");
            }
            for i in 0..h % 4 + 1 {
                let blank = if i % 2 == 0 { "  " } else { "" };
                let _ = writeln!(text, "+    let x{i} = foo(a, {h} + 1);{blank}");
            }
        }
        same(text.as_bytes(), lang, 100, LineNumbers::Code);
        for limits in [
            SMALL,
            Limits {
                piece: 64,
                lines: 1,
            },
        ] {
            same_at(text.as_bytes(), lang, 80, LineNumbers::Off, limits);
        }
    }

    /// HL-026: a diff's pieces cut at a file's section, or in one, read as the whole: a header reads as
    /// the C family's file before it, an assembly file as the one before, a mail's signature after its
    /// last hunk, wherever the pieces those were in were lexed.
    #[test]
    fn a_diffs_files_read_across_pieces() {
        let mut text = String::new();
        for i in 0..if cfg!(miri) { 9 } else { 40 } {
            if i % 8 == 5 {
                let _ = writeln!(text, "From {:040x} Mon Sep 17 00:00:00 2001\n\ntext", i + 1);
            }
            let path = ["a.cpp", "a.h", "x.s", "y.s", "m.rs", "b.c", "b.h"][i % 7];
            let _ = writeln!(text, "diff --git a/{path} b/{path}\n--- a/{path}");
            let long = if i % 6 == 4 { 30 } else { i % 3 };
            let _ = writeln!(text, "+++ b/{path}\n@@ -1,3 +1,{} @@", long + 3);
            let _ = writeln!(
                text,
                " class A {{ /* open\n-\tlet x = \"a b\";\n+\tlet x = \"a c\";"
            );
            for l in 0..long {
                let _ = writeln!(text, "+\tmovz x{l}, #1 // {i} */ class B");
            }
            let _ = writeln!(text, " */ ldr x0, [sp]");
            if i % 8 == 7 {
                let _ = writeln!(text, "-- \n2.43.0\n");
            }
        }
        let lang = Some("Diff");
        same(text.as_bytes(), lang, 100, LineNumbers::Code);
        let lines = |piece, lines| Limits { piece, lines };
        for limits in [SMALL, lines(64, 1), lines(4000, 2), lines(400, 50)] {
            same_at(text.as_bytes(), lang, 80, LineNumbers::Off, limits);
        }
    }

    #[test]
    fn carried_languages_keep_their_state_across_pieces() {
        // Miri takes minutes for three rounds a language
        let reps = if cfg!(miri) { 2 } else { 3 };
        let cases = [
            (
                "Bourne Again Shell (bash)",
                carried(
                    "x=$((# + 1)); echo \"v $x\" 'q' | grep -c a # note",
                    "cat <<EOF",
                    "inside a heredoc $HOME `date` # not a comment #",
                    "EOF",
                    reps,
                ),
            ),
            (
                "Rust",
                carried(
                    "fn f#(x: u32) -> u32 { x + 0x1f } // note",
                    "/* a comment /* nested */ that runs on",
                    "  still inside, \"not a string\" fn #",
                    "*/ const S: &str = r#\"",
                    reps,
                ) + "\"#;\n",
            ),
            (
                "Makefile",
                carried(
                    "VAR# := $(wildcard *.c) # note\ntarget#: dep\n\t$(CC) -o $@ $^",
                    "define BLOCK",
                    "  echo $(VAR#) \"inside define\"",
                    "endef",
                    reps,
                ),
            ),
            (
                "Python",
                carried(
                    "def f#(x): return x + 1  # note",
                    "s = \"\"\"a docstring",
                    "  that runs on, 'quoted' # not a comment #",
                    "\"\"\"",
                    reps,
                ),
            ),
        ];
        for (i, (lang, text)) in cases.iter().enumerate() {
            // Miri takes minutes for each of the seven prints: a language runs every fourth, from
            // its own, so each of them runs for one language
            let mut k = 0;
            let mut check = |print: &dyn Fn()| {
                if !cfg!(miri) || k % cases.len() == i {
                    print();
                }
                k += 1;
            };
            for numbers in [LineNumbers::Code, LineNumbers::Off] {
                check(&|| same(text.as_bytes(), Some(lang), 100, numbers));
            }
            check(&|| {
                same(
                    text.replace('\n', "\r\n").as_bytes(),
                    Some(lang),
                    37,
                    LineNumbers::Code,
                );
            });
            check(&|| same_at(text.as_bytes(), Some(lang), 80, LineNumbers::Code, SMALL));
            for ending in ["\n", "\n\n", "tail without a newline"] {
                let text = format!("{text}{ending}");
                check(&|| same_at(text.as_bytes(), Some(lang), 80, LineNumbers::Off, SMALL));
            }
        }
    }

    /// A language no lexer of ada's covers streams too, plain (ADR-43).
    #[test]
    fn a_language_with_no_lexer_streams_plain() {
        let text = "-module(main).\nmain() -> io:format(\"hi~n\").\n".repeat(40);
        same_at(
            text.as_bytes(),
            Some("Erlang"),
            80,
            LineNumbers::Code,
            SMALL,
        );
        assert!(matches!(Lexer::new(Some("Erlang")), Lexer::Plain));
    }

    /// HL-025: a crontab's and an SSH config's kinds are bash's too, which weren't resolved, and
    /// one long enough to stream printed plain.
    #[test]
    fn configs_with_the_shells_kinds_stream_in_color() {
        let cron = "# note\n*/5 * * * * root test -f \"$HOME/x\" && true\n";
        let ssh = "Host box\n  Port 22\n  ProxyCommand ssh -W \"%h\" $USER\n";
        for (lang, text) in [("crontab", cron), ("ssh_config", ssh), ("sshd_config", ssh)] {
            let text = text.repeat(20);
            same_at(text.as_bytes(), Some(lang), 80, LineNumbers::Code, SMALL);
        }
    }
}
