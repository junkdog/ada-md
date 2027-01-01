//! `--print`, and output to a pipe (ADR-15): the same [`Layout`], written
//! as SGR-styled text, so ada can stand in for glow in pipes and fzf preview panes.

use std::io::{self, Write};
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex, PoisonError, mpsc};
use std::{mem, thread};

use crate::geom::Size;
use crate::style::{Color, Kind, Modifier, Style};
use image::DynamicImage;

use crate::app;
use crate::doc::{BlockKind, Doc, LineRange, LinkId};
use crate::git::LineMarks;
use crate::highlight::{self, Arriving, Highlighting, Highlights, Rule, SyntaxTheme};
use crate::images::{self, Probe, Proto};
use crate::kitty;
use crate::layout::wrap::graphemes;
use crate::layout::{
    self, ImageSlot, Layout, LayoutParams, Measure, Part, PieceRoom, Pieces, ReadRow, RowKind, Span,
};
use crate::links::{self, Resolved, Resolver, Target};
use crate::pixels::{self, HalfBlock};
use crate::search::{self, Projection, Regex, SearchMap};
use crate::theme::{StyleKey, Theme};
use crate::ui::{Cut, Emit, Painter};

pub mod follow;
pub mod stream;

/// How to print, besides the layout.
#[derive(Clone, Copy, Debug, Default)]
pub struct Options<'a> {
    /// Shift the output so that the row rendering this source line is output line `align`. A
    /// pager or fzf preview that scrolls by source line, as it would for `bat`, then lands on
    /// the right row, which is marked as the viewer marks where a jump landed (FEAT-008).
    pub align: Option<u32>,
    /// The most rows to write, from the one `align` lands on when there is one: those above it
    /// come on top, or a line further down than this would never print.
    pub rows: Option<usize>,
    /// Draw block images, which are otherwise `🖼 alt (path)` lines.
    pub images: Option<&'a Pictures>,
    /// Mark what this matches, as the viewer's search does; on `align`'s row as the current
    /// match (FEAT-007).
    pub matches: Option<&'a Regex>,
    /// The git gutter, in the left margin (FEAT-006).
    pub gutter: Option<&'a LineMarks>,
}

/// The images a printed document shows, and how to draw them (architecture §12).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Pictures {
    /// Kitty or half-blocks.
    pub proto: Proto,
    /// The font's cell size in pixels.
    pub cell: Size,
    /// The image each link leads to, with its upright size in pixels, by [`LinkId`].
    pub files: Vec<Option<(PathBuf, (u32, u32))>>,
    /// Give kitty images the ids the previous run gave them, which replaces those ([`kitty::image_id`]).
    pub reuse_ids: bool,
}

impl Pictures {
    /// Resolve `doc`'s image links as the file `source` holds them, and read the headers of the
    /// images they lead to.
    pub fn find(
        doc: &Doc,
        source: &Path,
        resolver: &dyn Resolver,
        proto: Proto,
        cell: Size,
        reuse_ids: bool,
    ) -> Pictures {
        let mut probed: Vec<(PathBuf, Option<(u32, u32)>)> = Vec::new();
        let files = (doc.links.iter().enumerate())
            .map(|(id, link)| {
                // a transcluded note's image is found from that note (OBS-007)
                let source = doc.link_source(id as u32, source);
                let Target::Local { target, .. } = Target::of(link) else {
                    return None;
                };
                // only an image is drawn: other links aren't looked for, under a root or not
                if !links::is_image(Path::new(target.name())) {
                    return None;
                }
                let Resolved::Found(path) = resolver.resolve(source, &target) else {
                    return None;
                };
                if !links::is_image(&path) {
                    return None;
                }
                let px = match probed.iter().find(|(p, _)| *p == path) {
                    Some(&(_, px)) => px,
                    None => {
                        let px = match images::probe(&path) {
                            Probe::Image { w, h, .. } => Some((w, h)),
                            Probe::Failed(_) => None,
                        };
                        probed.push((path.clone(), px));
                        px
                    }
                };
                px.map(|px| (path, px))
            })
            .collect();
        Pictures {
            proto,
            cell,
            files,
            reuse_ids,
        }
    }
}

/// Render a document as ANSI text, one line per row. Code is highlighted first, synchronously,
/// because the output has to be complete (architecture §12).
pub fn render(doc: &Doc, theme: &Theme, params: LayoutParams, opts: Options) -> String {
    let mut out = Vec::new();
    write(doc, theme, params, opts, &mut out).expect("writing to a Vec");
    String::from_utf8_lossy(&out).into_owned()
}

/// A block image's rows in [`render_reserved`]'s output, left for the host to draw (FEAT-037).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Reserved {
    /// The image's link: its index in the document's links and in [`Pictures::files`].
    pub link: LinkId,
    /// The image file, as [`Pictures`] found it.
    pub path: PathBuf,
    /// The output line that shows the first of [`rows`](Reserved::rows), counted from 0.
    pub line: usize,
    /// The column the image starts at: its rows' text is blank up to it, and ends there.
    pub x: u16,
    /// Its size in cells, columns × rows, as the layout fitted it: what to encode it at.
    pub size: Size,
    /// The image's rows the output holds, on lines `line` on: all of them, unless
    /// [`Options::align`] or [`Options::rows`] cut it.
    pub rows: Range<u16>,
}

/// [`render`], with each block image's rows laid out and left blank for the host to draw, and
/// where they are: for a host that paints rows of text and decodes images on a thread of its own
/// (FEAT-037), with [`images::encode`] and [`Encoded::rows`](images::Encoded::rows). The images
/// are those of `opts.images`, at the sizes its files give and `params.images` fits (whose
/// `proto` and `reuse_ids` don't matter here); nothing is decoded and no image is sent.
pub fn render_reserved(
    doc: &Doc,
    theme: &Theme,
    params: LayoutParams,
    opts: Options,
) -> (String, Vec<Reserved>) {
    let mut out = Vec::new();
    let mut reserved = Vec::new();
    let how = (false, Some(&mut reserved));
    write_with(doc, theme, params, opts, &mut out, how).expect("writing to a Vec");
    (String::from_utf8_lossy(&out).into_owned(), reserved)
}

/// Output is written in pieces of about this size: building all of it first held up to twice
/// its size (6.3 MB in an 8 MB buffer for XL) at the peak (O-16).
const PIECE: usize = 64 * 1024;

/// [`render`] into `w`, a piece at a time, as [`run`] writes to stdout: no UTF-8 check, no copy.
/// One copy for every writer (stdout, `-F`'s buffer, a test's): a call a 64 KB piece, where a
/// copy a writer was 54 KB more of the binary, image decoding with it (BIN-001).
pub fn write(
    doc: &Doc,
    theme: &Theme,
    params: LayoutParams,
    opts: Options,
    w: &mut dyn Write,
) -> io::Result<()> {
    write_with(doc, theme, params, opts, w, (false, None)).map(drop)
}

/// The rows to print of a note read only to a line ([`doc::parse_head`](crate::doc::parse_head)), as
/// [`write()`] prints them of the whole note, or how many lines were written when the head has too few
/// (PRN-013): the note read to its end is written past them then ([`Past`]). The matches of
/// `opts.matches` must be [within a line](search::stays_in_line), or the rest of the note may change
/// the head's.
pub fn write_head(
    doc: &Doc,
    theme: &Theme,
    params: LayoutParams,
    opts: Options,
    w: &mut dyn Write,
) -> io::Result<Option<usize>> {
    match write_with(doc, theme, params, opts, w, (true, None))? {
        Wrote::All => Ok(None),
        Wrote::Short(lines) => Ok(Some(lines)),
    }
}

/// A writer that leaves out the first `lines` lines it's given: those written already
/// ([`write_head`]).
pub struct Past<W> {
    pub lines: usize,
    pub to: W,
}

impl<W: Write> Write for Past<W> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        if self.lines == 0 {
            return self.to.write(bytes);
        }
        let rest = past_lines(bytes, &mut self.lines);
        self.to.write_all(rest)?;
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        self.to.flush()
    }
}

/// What [`write_with`] wrote.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Wrote {
    /// Every row asked for that there is.
    All,
    /// This many lines, the first of them: the note's head has no more rows.
    Short(usize),
}

/// [`write`], or with `head` [`write_head`]; the block images' rows left blank and added to `reserved`
/// when it's given, not drawn ([`render_reserved`]).
fn write_with(
    doc: &Doc,
    theme: &Theme,
    params: LayoutParams,
    opts: Options,
    w: &mut dyn Write,
    (head, mut reserved): (bool, Option<&mut Vec<Reserved>>),
) -> io::Result<Wrote> {
    let part = part(doc, opts, head);
    if head && (part.is_none() || opts.rows.is_none()) {
        return Ok(Wrote::Short(0));
    }
    // git's marks and images take the rows before them, or after: those lay out on one thread
    let pictured = (opts.images).is_some_and(|p| p.files.iter().any(Option::is_some));
    if let Some(part) = part
        && opts.gutter.is_none()
        && !pictured
        && (opts.matches).is_none_or(|re| search::stays_in_line(re.as_str()))
        && let Some(pieces) = Pieces::plan(doc, &theme.glyphs, params, part)
        && let Some(wrote) = write_pieces(doc, theme, &pieces, params, opts, w)?
    {
        return Ok(match head {
            true => wrote,
            false => Wrote::All,
        });
    }
    let plain = opts.align.is_none() && opts.matches.is_none() && opts.gutter.is_none();
    // a file too short for several painters, about, and placed by nothing: its rows needn't be counted
    let in_order = plain
        && !pictured
        && matches!(doc.blocks.first().map(|b| &b.kind), Some(BlockKind::Code(code))
            if code.whole_file && doc.line_starts.len() + code.text.len() / 80 < 2 * BATCH);
    // a note is laid out as far as its rows show (PRN-010)
    let part = part.filter(|_| opts.rows.is_some());
    let lay_out = || {
        let mut measure = Measure::new(doc, &theme.glyphs);
        for (id, file) in opts.images.map_or(&[][..], |p| &p.files).iter().enumerate() {
            measure.set_image(id as LinkId, file.as_ref().map(|f| f.1));
        }
        // matches are projected through the search segments, which only they need
        match (part, opts.matches) {
            (Some(part), _) => layout::layout_part(doc, &measure, &theme.glyphs, params, part),
            (_, Some(_)) => layout::layout_marked(doc, &measure, &theme.glyphs, params),
            _ => layout::layout_print(doc, &measure, &theme.glyphs, params, in_order),
        }
    };
    // only what shows: front matter shown as rows needs no YAML highlight, nor its thread (PRN-006)
    let blocks = doc.shown_code(|p| params.properties.as_written(p));
    // the code is highlighted while the rest is laid out, and waited for after (PRN-011: a thread
    // to wait on it meanwhile cost 50 µs of CPU); the theme's rules are built only for it (PRN-007)
    let highlighting = (blocks.iter().any(|&b| highlight::key(b).is_some()))
        .then(|| Highlighting::start(&blocks, &Arc::new(SyntaxTheme::new(&theme.syntax))));
    let layout = lay_out();
    let cut = part.is_some_and(|part| layout.is_cut(doc, part));
    if head && !cut {
        return Ok(Wrote::Short(0));
    }
    let highlights = highlighting.map_or_else(Highlights::default, |made| match cut {
        true => made.finish_those(layout.code.iter().filter_map(|c| c.key)),
        false => made.finish(),
    });
    let landed = opts.align.and_then(|line| layout.row_for_line(line));
    let (skip, pad) = match (opts.align, landed) {
        (Some(line), Some(row)) => alignment(row, line),
        _ => (0, 0),
    };
    let painter = Painter {
        theme,
        layout: &layout,
        highlights: &highlights,
        lexer: None,
        code_x: 0,
        links: &[],
    };
    let overlay = Overlay::new(doc, &layout, opts);
    // the budget counts from the row `align` lands on, not from the top
    let above = (landed.unwrap_or(0) as usize).saturating_sub(skip);
    let rows = opts
        .rows
        .map_or(usize::MAX, |rows| rows.saturating_add(above));
    let end = skip.saturating_add(rows).min(layout.row_count() as usize);
    // an image is drawn between its rows, on this thread. A preview that could show some but has none
    // paints on threads too when it's long: M's gained no time by it, for 12% more CPU
    let least = if opts.images.is_some() { 8 * BATCH } else { 0 };
    let shown = end.saturating_sub(skip);
    let painters = crate::threads_for(shown / BATCH);
    if painters > 1 && shown >= least && layout.images.is_empty() {
        w.write_all("\n".repeat(pad).as_bytes())?;
        return paint_on(&painter, &overlay, skip..end, painters, w).map(|()| Wrote::All);
    }
    let mut out = Vec::with_capacity(PIECE * 2);
    out.resize(pad, b'\n');
    let mut sgr = Sgr::new();
    let mut image: Option<(u32, Drawn)> = None;
    // the image slot whose rows are being reserved
    let mut held: Option<u32> = None;
    let mut reader = layout.reader();
    if let Some(before) = skip.checked_sub(1) {
        reader.read(before as u32);
    }
    for row in reader.take(rows) {
        let r = row.r as usize;
        let mut line = start_line(&painter, &overlay, &row, &mut out, &mut sgr);
        if let (RowKind::Image { slot }, Some(pictures)) = (row.row.kind, opts.images)
            && let Some(at) = layout.images.get(slot as usize)
        {
            if let Some(reserved) = reserved.as_deref_mut() {
                // the first of its rows that shows says where it goes
                if held != Some(slot)
                    && let Some(Some((path, _))) = pictures.files.get(at.link as usize)
                {
                    let first = r as u32 - at.row;
                    let last = (at.row + u32::from(at.size.height)).min(end as u32) - at.row;
                    reserved.push(Reserved {
                        link: at.link,
                        path: path.clone(),
                        line: pad + (r - skip),
                        x: layout.numbers + at.x,
                        size: at.size,
                        rows: first as u16..last as u16,
                    });
                }
                held = Some(slot);
                // blank out to the image, so that its text follows the row's
                line.pad(&mut out, &mut sgr);
            } else {
                if image.as_ref().is_none_or(|(s, _)| *s != slot) {
                    // a kitty image is sent before the first of its rows that shows
                    w.write_all(&out)?;
                    out.clear();
                    image = Some((slot, Drawn::new(pictures, at, slot, w)?));
                }
                if let Some((_, drawn)) = &image {
                    let frame = Pen::of(theme.style(StyleKey::ImageFrame));
                    drawn.row(r as u32 - at.row, frame, &mut line, &mut out, &mut sgr);
                }
            }
        }
        end_line(&line, &mut out);
        if out.len() >= PIECE {
            w.write_all(&out)?;
            out.clear();
        }
    }
    w.write_all(&out)?;
    Ok(Wrote::All)
}

/// The part of `doc`, a note's head alone or all of it, that a print with `opts` shows. `None` for a whole
/// file, and where only all the rows tell the one it's aligned to: the line is in a footnote, which shows
/// at the end wherever it's defined, or past the note's last, or a `\r` ends lines alone, which code
/// counts and the note's lines don't.
fn part(doc: &Doc, opts: Options, head: bool) -> Option<Part> {
    let file = matches!(doc.blocks.first().map(|b| &b.kind), Some(BlockKind::Code(code))
        if code.whole_file);
    let sought = |line: u32| {
        // a newline stands for such a `\r` in the text the parser read
        let note = doc.text.note.as_bytes();
        let last = usize::from(!note.ends_with(b"\n"));
        let lines = memchr::memchr_iter(b'\n', note).count() + last;
        line > doc.line_count()
            || lines > doc.line_starts.len()
            || doc.footnotes.iter().any(|f| f.src.contains(line))
    };
    (!file && !opts.align.is_some_and(sought)).then(|| Part {
        head,
        line: opts.align,
        rows: opts.rows,
        marked: opts.matches.is_some(),
    })
}

/// [`render`] of `doc` cut into pieces at the top-level blocks `cuts`, whatever its size, as a large
/// note is printed (LAY-015): the output is [`render`]'s, without a gutter or images. `None` where the
/// line of `opts` lands in no piece known before, and a print lays out whole. For the tests and the
/// `print` fuzz target.
#[doc(hidden)]
pub fn render_cut(
    doc: &Doc,
    theme: &Theme,
    params: LayoutParams,
    opts: Options,
    cuts: &[usize],
) -> Option<String> {
    let mut out = Vec::new();
    let pieces = Pieces::cut(doc, &theme.glyphs, params, part(doc, opts, false)?, cuts);
    write_pieces(doc, theme, &pieces, params, opts, &mut out).expect("writing to a Vec")?;
    Some(String::from_utf8_lossy(&out).into_owned())
}

/// Print a large note a piece at a time, each laid out and painted on one thread and written in
/// order (LAY-015), as far as the rows of `opts` go: the whole layout never exists. Its code is
/// highlighted beside them, and a piece waits only for its own. `None`, and nothing written, where the
/// line it's aligned to lands on no row of its [home](Pieces::home).
fn write_pieces(
    doc: &Doc,
    theme: &Theme,
    pieces: &Pieces,
    params: LayoutParams,
    opts: Options,
    w: &mut dyn Write,
) -> io::Result<Option<Wrote>> {
    let blocks = doc.shown_code(|p| params.properties.as_written(p));
    if !blocks.iter().any(|&b| highlight::key(b).is_some()) {
        return paint_pieces(doc, theme, pieces, None, opts, w);
    }
    let syntax = Arc::new(SyntaxTheme::new(&theme.syntax));
    let spans = Arriving::default();
    thread::scope(|s| {
        s.spawn(|| spans.compute(&blocks, &syntax));
        let painted = paint_pieces(doc, theme, pieces, Some(&spans), opts, w);
        spans.stop();
        painted
    })
}

/// Pieces a thread may be ahead of the writer: the output held is at most these, and all that comes
/// before the row a print is aligned to ([`Pieces::home`]).
const AHEAD: usize = 2;

/// A piece of a print, painted.
#[derive(Clone, Debug, Default)]
struct Piece {
    out: Vec<u8>,
    rows: usize,
    /// The row the print's line lands on, in its home piece.
    landed: Option<usize>,
}

/// Where [`paint_pieces`] is.
struct Turns {
    /// The next piece to claim.
    next: usize,
    /// The pieces the writer took.
    written: usize,
    /// Each piece until the writer takes it, `None` in it when its thread panicked.
    done: Vec<Option<Option<Piece>>>,
    /// Outputs written, for the next ones.
    spare: Vec<Vec<u8>>,
}

/// [`write_pieces`] on the [crew](crate::crew): each thread claims the next piece no thread has, up
/// to [`AHEAD`] a thread past the last written; this one writes them in order as they come, and
/// paints pieces of its own between. A print aligned to a line writes nothing until the row it lands on
/// is counted, which says how many rows to leave out at the top.
fn paint_pieces(
    doc: &Doc,
    theme: &Theme,
    pieces: &Pieces,
    spans: Option<&Arriving>,
    opts: Options,
    w: &mut dyn Write,
) -> io::Result<Option<Wrote>> {
    let (count, threads) = (pieces.count(), pieces.threads());
    let home = pieces.home();
    let line = opts.align.unwrap_or(0);
    // the pieces painted whatever is written: those up to the line's
    let held = home.map_or(0, |home| home + 1);
    let turns = Mutex::new(Turns {
        next: 0,
        written: 0,
        done: vec![None; count],
        spare: Vec::new(),
    });
    let turn = || turns.lock().unwrap_or_else(PoisonError::into_inner);
    // told when a piece is painted, and when one is written
    let (painted, wrote) = (Condvar::new(), Condvar::new());
    let claim = |wait: bool| {
        let mut t = turn();
        while t.next < count {
            if t.next < t.written.max(held) + AHEAD * threads {
                t.next += 1;
                return Some((t.next - 1, t.spare.pop().unwrap_or_default()));
            }
            if !wait {
                break;
            }
            t = wrote.wait(t).unwrap_or_else(PoisonError::into_inner);
        }
        None
    };
    let paint = |k: usize, mut out: Vec<u8>, room: &mut PieceRoom, sgr: &mut Sgr| {
        let layout = pieces.lay_out(k, room);
        let matches = opts.matches.map_or_else(Projection::default, |re| {
            Projection::of_piece(doc, pieces.blocks(k), re, layout)
        });
        let landed = (home == Some(k))
            .then(|| layout.row_for_line(line))
            .flatten();
        let overlay = Overlay {
            landed: landed.and_then(|r| landed_lines(layout, r)),
            matches,
            gutter: None,
        };
        let highlights = spans.map_or_else(Highlights::default, |spans| {
            spans.take(layout.code.iter().filter_map(|c| c.key))
        });
        let painter = Painter {
            theme,
            layout,
            highlights: &highlights,
            lexer: None,
            code_x: 0,
            links: &[],
        };
        for row in layout.reader() {
            let line = start_line(&painter, &overlay, &row, &mut out, sgr);
            end_line(&line, &mut out);
        }
        Piece {
            out,
            rows: layout.row_count() as usize,
            landed: landed.map(|r| r as usize),
        }
    };
    let fill = |k: usize, piece: Option<Piece>| {
        turn().done[k] = Some(piece);
        painted.notify_one();
    };
    let help = || {
        /// Says its piece isn't coming when the thread panics on it.
        struct Claimed<'f>(&'f (dyn Fn(usize, Option<Piece>) + Sync), usize);
        impl Drop for Claimed<'_> {
            fn drop(&mut self) {
                (self.0)(self.1, None);
            }
        }
        let (mut room, mut sgr) = (PieceRoom::default(), Sgr::new());
        while let Some((k, out)) = claim(true) {
            let claimed = Claimed(&fill, k);
            let piece = paint(k, out, &mut room, &mut sgr);
            mem::forget(claimed);
            fill(k, Some(piece));
        }
    };
    crate::crew::with_help(threads - 1, &help, || {
        /// Ends the helpers' claims however the writer ends: a closed pipe, a panic.
        struct Over<'f>(&'f dyn Fn());
        impl Drop for Over<'_> {
            fn drop(&mut self) {
                (self.0)();
            }
        }
        let over = || {
            turn().next = count;
            wrote.notify_all();
        };
        let _over = Over(&over);
        let (mut room, mut sgr) = (PieceRoom::default(), Sgr::new());
        let most = opts.rows.unwrap_or(usize::MAX);
        // the rows left to write, counted once the line's row is, those to leave out before them, and the
        // blank lines written first
        let mut budget = if held > 0 { usize::MAX } else { most };
        let (mut left, mut skip, mut pad) = (budget, 0, 0);
        let write = |w: &mut dyn Write, piece: &mut Piece, left: &mut usize, skip: &mut usize| {
            if *skip >= piece.rows {
                *skip -= piece.rows;
            } else {
                w.write_all(first_lines(past_lines(&piece.out, skip), left))?;
            }
            piece.out.clear();
            turn().spare.push(mem::take(&mut piece.out));
            io::Result::Ok(())
        };
        // the pieces up to the line's, until its row is counted
        let mut before: Vec<Piece> = Vec::new();
        let mut at = 0;
        while at < count && left > 0 {
            let done = turn().done[at].take();
            if let Some(piece) = done {
                // none when its thread panicked, which the crew then passes on
                let Some(mut piece) = piece else { break };
                if at >= held {
                    write(w, &mut piece, &mut left, &mut skip)?;
                } else {
                    let landed = piece.landed;
                    let above: usize = before.iter().map(|p| p.rows).sum();
                    before.push(piece);
                    if at + 1 == held {
                        let Some(landed) = landed.map(|r| above + r) else {
                            return Ok(None);
                        };
                        (skip, pad) = alignment(landed as u32, line);
                        // the budget counts from the row the line lands on
                        budget = most.saturating_add(landed - skip);
                        left = budget;
                        w.write_all("\n".repeat(pad).as_bytes())?;
                        for piece in &mut before {
                            write(w, piece, &mut left, &mut skip)?;
                        }
                    }
                }
                at += 1;
                turn().written = at;
                wrote.notify_all();
            } else if let Some((k, out)) = claim(false) {
                let piece = paint(k, out, &mut room, &mut sgr);
                turn().done[k] = Some(Some(piece));
            } else {
                let mut t = turn();
                while t.done[at].is_none() {
                    t = painted.wait(t).unwrap_or_else(PoisonError::into_inner);
                }
            }
        }
        Ok(Some(match left {
            0 => Wrote::All,
            _ => Wrote::Short(pad + (budget - left)),
        }))
    })
}

/// `out` past its first `skip` lines, taken off `skip`.
fn past_lines<'a>(out: &'a [u8], skip: &mut usize) -> &'a [u8] {
    let mut at = 0;
    while *skip > 0 {
        match memchr::memchr(b'\n', &out[at..]) {
            Some(end) => at += end + 1,
            None => return &[],
        }
        *skip -= 1;
    }
    &out[at..]
}

/// The first `left` lines of `out`, taken off `left`.
fn first_lines<'a>(out: &'a [u8], left: &mut usize) -> &'a [u8] {
    match *left {
        0 => return &[],
        usize::MAX => return out,
        _ => {}
    }
    for end in memchr::memchr_iter(b'\n', out) {
        *left -= 1;
        if *left == 0 {
            return &out[..=end];
        }
    }
    out
}

/// Rows a painting thread takes at a time: about 80 KB of output on XL.
const BATCH: usize = 512;

/// Paint `rows` on `n` threads, and write them in order (PRN-01). Thread `i` takes every `n`th
/// batch of [`BATCH`] rows from the `i`th on, and paints its next only once the writer has
/// taken all but its last, so the output is held a few batches at a time, not whole (O-16).
fn paint_on(
    painter: &Painter,
    overlay: &Overlay,
    rows: Range<usize>,
    n: usize,
    w: &mut dyn Write,
) -> io::Result<()> {
    let batches = rows.len().div_ceil(BATCH);
    thread::scope(|s| {
        let painted: Vec<_> = (0..n)
            .map(|i| {
                let (tx, rx) = mpsc::sync_channel::<Vec<u8>>(1);
                let rows = rows.clone();
                s.spawn(move || {
                    let mut sgr = Sgr::new();
                    let mut reader = painter.layout.reader();
                    for b in (i..batches).step_by(n) {
                        let from = rows.start + b * BATCH;
                        let mut out = Vec::with_capacity(PIECE * 2);
                        for r in from..(from + BATCH).min(rows.end) {
                            let row = reader.read(r as u32);
                            let line = start_line(painter, overlay, &row, &mut out, &mut sgr);
                            end_line(&line, &mut out);
                        }
                        if tx.send(out).is_err() {
                            return;
                        }
                    }
                });
                rx
            })
            .collect();
        for b in 0..batches {
            // none when its thread panicked, which the scope then passes on
            let Ok(out) = painted[b % n].recv() else {
                break;
            };
            w.write_all(&out)?;
        }
        Ok(())
    })
}

/// `row` of the painter's layout, numbered and marked, as the start of an output line.
fn start_line(
    painter: &Painter,
    overlay: &Overlay,
    row: &ReadRow,
    out: &mut Vec<u8>,
    sgr: &mut Sgr,
) -> Line {
    debug_assert!(painter.links.is_empty(), "a print's links aren't resolved");
    let mut line = Line::default();
    let mut emit = Painted {
        line: &mut line,
        out,
        sgr,
    };
    painter.number(row, &mut emit);
    overlay.row(painter, row, &mut emit);
    line
}

/// A row's pieces written to its line, each look's and each syntax rule's pen made once: a style
/// looked up and made a pen again for every span was half of painting (PRN-009).
struct Painted<'a> {
    line: &'a mut Line,
    out: &'a mut Vec<u8>,
    sgr: &'a mut Sgr,
}

impl Emit for Painted<'_> {
    #[inline]
    fn text(&mut self, text: &str, style: Style) {
        self.line.span(text, Pen::of(style), self.out, self.sgr);
    }

    #[inline]
    fn span(&mut self, piece: Cut, span: &Span, striped: bool, style: impl FnOnce() -> Style) {
        let pen = self.sgr.pen(look(span, striped), style);
        (self.line).piece(piece.rest, piece.text.len(), pen, self.out, self.sgr);
    }

    #[inline]
    fn run(&mut self, piece: Cut, rule: Rule, style: impl FnOnce() -> Style) {
        let pen = self.sgr.pen(RUN | u32::from(rule.0), style);
        (self.line).piece(piece.rest, piece.text.len(), pen, self.out, self.sgr);
    }
}

/// What a print marks over the painted rows, as the viewer patches them over its grid
/// (`ui::overlays`, `ui::gutter`): where `--line` landed, `--match`'s matches and the git gutter.
#[derive(Default)]
struct Overlay<'a> {
    /// The source lines of the row `--line` lands on, tinted `ui.landed` (FEAT-008).
    landed: Option<LineRange>,
    /// `--match`'s matches on this layout (FEAT-007).
    matches: Projection,
    /// `--gutter`'s marks, when the layout has a margin to draw them in (FEAT-006).
    gutter: Option<&'a LineMarks>,
}

/// The source lines [`Overlay::landed`] marks, when `--line` lands on row `r` of `layout`.
fn landed_lines(layout: &Layout, r: u32) -> Option<LineRange> {
    let row = layout.get_row(r)?;
    Some(row.src).filter(|&src| src != LineRange::NONE)
}

impl<'a> Overlay<'a> {
    fn new(doc: &Doc, layout: &Layout, opts: Options<'a>) -> Self {
        let landed = opts
            .align
            .and_then(|line| layout.row_for_line(line))
            .and_then(|r| landed_lines(layout, r));
        let matches = opts.matches.map_or_else(Projection::default, |re| {
            let map = SearchMap::build(doc);
            Projection::new(&map, &map.find(re), layout)
        });
        let gutter = opts
            .gutter
            .filter(|marks| !marks.is_empty() && layout.margin > 0);
        Overlay {
            landed,
            matches,
            gutter,
        }
    }

    /// `read`'s styled pieces from `painter`, with the marks on it patched over them: the
    /// landed tint on the page's background (and a code line's block's), out to the edge, then
    /// matches, then the gutter's glyph in place of the margin's first column.
    fn row(&self, painter: &Painter, read: &ReadRow, emit: &mut impl Emit) {
        if self.landed.is_none() && self.matches.cells.is_empty() && self.gutter.is_none() {
            return painter.row(read, emit);
        }
        let (r, row) = (read.r, &read.row);
        let (theme, layout) = (painter.theme, painter.layout);
        let landed = self.landed.is_some_and(|src| row.src == src);
        let tint = landed.then(|| theme.style(StyleKey::Landed).bg).flatten();
        // a code line is tinted on its block's background too, or only its margins would show it;
        // looked up only for a tinted row, not for every code row (PAR-022)
        let block = (tint.is_some() && matches!(row.kind, RowKind::Code { .. }))
            .then(|| theme.style(StyleKey::CodeBlock).bg)
            .flatten()
            .filter(|&bg| bg != Color::RESET);
        let patches: Vec<(Range<u16>, Style)> = (self.matches.on_rows(r..r + 1).iter())
            .map(|cells| {
                let key = if landed {
                    StyleKey::SearchCurrent
                } else if cells.hidden {
                    StyleKey::SearchMatchHidden
                } else {
                    StyleKey::SearchMatch
                };
                // no-wrap code and diagrams show from their window's start, never scrolled
                let cols = layout.shown_cols(&cells.cols, cells.window, 0, || Some(row.kind));
                (cols, theme.styles[key as usize])
            })
            .collect();
        let glyph = self
            .gutter
            .and_then(|marks| marks.row_mark(layout, r))
            .map(|mark| {
                (
                    &theme.glyphs.gutter[mark.index()],
                    StyleKey::gutter(mark.index()),
                )
            })
            .filter(|(glyph, _)| !glyph.is_empty())
            .map(|(glyph, key)| (&**glyph, theme.style(key)));
        if tint.is_none() && patches.is_empty() && glyph.is_none() {
            return painter.row(read, emit);
        }
        // each grapheme's style, patched, in runs of the same
        let mut x = 0u16;
        let mut run = String::new();
        let mut run_style = Style::default();
        let mut emit = |text: &str, style| emit.text(text, style);
        let flush = |run: &mut String, style: Style, emit: &mut dyn FnMut(&str, Style)| {
            if !run.is_empty() {
                emit(run, style);
                run.clear();
            }
        };
        // `style` patched at column `at`, and the column up to which that holds
        let patched = |mut style: Style, at: u16| {
            let mut until = u16::MAX;
            for (cols, patch) in &patches {
                if cols.contains(&at) {
                    style = style.patch(*patch);
                    until = until.min(cols.end);
                } else if cols.start > at {
                    until = until.min(cols.start);
                }
            }
            (style, until)
        };
        painter.row(read, &mut |text: &str, mut style: Style| {
            if let Some(tint) = tint
                && (style.bg.is_none_or(|bg| bg == Color::RESET) || style.bg == block)
            {
                style.bg = Some(tint);
            }
            // a column a byte: a stretch at a time
            if text.bytes().all(|c| (0x20..0x7f).contains(&c)) {
                let mut rest = text;
                while !rest.is_empty() {
                    let (s, until) = patched(style, x);
                    if let (0, Some((glyph, gs))) = (x, glyph) {
                        flush(&mut run, run_style, &mut emit);
                        emit(glyph, s.patch(gs));
                        (x, rest) = (1, &rest[1..]);
                        continue;
                    }
                    if s != run_style {
                        flush(&mut run, run_style, &mut emit);
                        run_style = s;
                    }
                    let (piece, after) = rest.split_at(rest.len().min(usize::from(until - x)));
                    run.push_str(piece);
                    (x, rest) = (x + piece.len() as u16, after);
                }
                return;
            }
            // the text from here on isn't in `run` yet
            let mut from = 0;
            let (mut s, mut until) = (style, 0);
            for (i, g, w) in graphemes(text) {
                let w = w as u16;
                // a mark apart from what it is on, in another style, joins that
                let at = if w == 0 { x.saturating_sub(1) } else { x };
                if at >= until || i == 0 {
                    (s, until) = patched(style, at);
                }
                if let (0, 1, Some((glyph, gs))) = (x, w, glyph) {
                    flush(&mut run, run_style, &mut emit);
                    emit(glyph, s.patch(gs));
                    (x, from) = (1, i + g.len());
                    continue;
                }
                if s != run_style {
                    run.push_str(&text[from..i]);
                    from = i;
                    flush(&mut run, run_style, &mut emit);
                    run_style = s;
                }
                x += w;
            }
            run.push_str(&text[from..]);
        });
        flush(&mut run, run_style, &mut emit);
        // out to the edge, as the viewer tints the whole line; not beside an image, whose
        // cells follow
        let width = layout.params.width.saturating_sub(layout.numbers);
        if let (Some(tint), false) = (tint, matches!(row.kind, RowKind::Image { .. }))
            && x < width
        {
            let blank = theme.style(StyleKey::Text).bg(tint);
            emit(&" ".repeat(usize::from(width - x)), blank);
        }
    }
}

/// End an output line with no style left on.
fn end_line(line: &Line, out: &mut Vec<u8>) {
    if line.pen != Pen::default() {
        out.extend_from_slice(b"\x1b[0m");
    }
    out.push(b'\n');
}

/// A block image, ready for its rows.
enum Drawn {
    /// Sent to the terminal as image `id`: each row is placeholders.
    Kitty { id: u32, cols: u16 },
    /// Two pixels a cell, the top one in the foreground of `▀`.
    Halfblocks {
        image: DynamicImage,
        cols: u16,
        rows: u16,
    },
    /// Why not, shown on its first row: one line ([`images::one_line`]).
    Failed(String),
}

impl Drawn {
    /// Decode the image `at` shows, and for kitty send it.
    fn new(pictures: &Pictures, at: &ImageSlot, slot: u32, w: &mut dyn Write) -> io::Result<Drawn> {
        let Some(Some((path, px))) = pictures.files.get(at.link as usize) else {
            return Ok(Drawn::Failed(String::new()));
        };
        let (cols, rows) = (at.size.width, at.size.height);
        Ok(match pictures.proto {
            Proto::Kitty => {
                let (cols, rows) = (cols.min(kitty::MAX_CELLS), rows.min(kitty::MAX_CELLS));
                let cell = pictures.cell;
                let max = (
                    u32::from(cols) * u32::from(cell.width),
                    u32::from(rows) * u32::from(cell.height),
                );
                let id = kitty::image_id(slot, pictures.reuse_ids);
                match kitty::pixels(path, *px, max) {
                    Ok(image) => {
                        let payload = match &image {
                            Some(image) => kitty::Payload::Pixels(image),
                            None => kitty::Payload::Png(path),
                        };
                        kitty::transmit(w, id, &payload, cols, rows)?;
                        Drawn::Kitty { id, cols }
                    }
                    Err(why) => Drawn::Failed(images::one_line(&why)),
                }
            }
            _ => match pixels::decode_to(path, |_| (u32::from(cols), 2 * u32::from(rows))) {
                Ok(image) => Drawn::Halfblocks { image, cols, rows },
                Err(why) => Drawn::Failed(images::one_line(&why)),
            },
        })
    }

    /// Row `y` of the image.
    fn row(&self, y: u32, frame: Pen, line: &mut Line, out: &mut Vec<u8>, sgr: &mut Sgr) {
        match self {
            Drawn::Kitty { id, cols } => {
                let (r, g, b) = kitty::id_color(*id);
                let mut cells = String::new();
                kitty::placeholders(y as u16, *cols, &mut cells);
                let pen = Pen::new(Modifier::empty(), Some(Color::rgb(r, g, b)), None, None);
                line.span(&cells, pen, out, sgr);
            }
            Drawn::Halfblocks { image, cols, rows } => {
                let rgb = |c: Option<pixels::Rgb>| c.map(|(r, g, b)| Color::rgb(r, g, b));
                for x in 0..u32::from(*cols) {
                    let (text, fg, bg) = HalfBlock::of(image, (*cols, *rows), (x, y)).cell();
                    let pen = Pen::new(Modifier::empty(), rgb(fg), rgb(bg), None);
                    line.span(text, pen, out, sgr);
                }
            }
            Drawn::Failed(why) if y == 0 && !why.is_empty() => line.span(why, frame, out, sgr),
            Drawn::Failed(_) => {}
        }
    }
}

/// One output line as it's written. A line starts with no style and ends with none, so a
/// pager or fzf can show it on its own; within it, each SGR sequence sends only what changes.
#[derive(Default)]
struct Line {
    pen: Pen,
    /// Blanks on the default background not written yet: at the end of the line they needn't be.
    spaces: usize,
}

impl Line {
    fn span(&mut self, text: &str, style: Pen, out: &mut Vec<u8>, sgr: &mut Sgr) {
        self.piece(text.as_bytes(), text.len(), style, out, sgr);
    }

    /// The first `len` bytes of `from`, whose others let a short piece be copied at a fixed size.
    fn piece(&mut self, from: &[u8], len: usize, style: Pen, out: &mut Vec<u8>, sgr: &mut Sgr) {
        let text = &from[..len];
        let blank = is_blank(text) && !style.modifier().intersects(VISIBLE_ON_BLANK);
        if blank && style.bg().is_none() {
            self.spaces += text.len();
            return;
        }
        if self.spaces > 0 {
            // with this span's style, if that draws them
            let fits = style.bg().is_none() && !style.modifier().intersects(VISIBLE_ON_BLANK);
            self.blank(if fits { style } else { Pen::default() }, out, sgr);
            put(&BLANKS, self.spaces, out);
            self.spaces = 0;
        }
        if blank {
            self.blank(style, out, sgr);
        } else {
            self.set(style, out, sgr);
        }
        put(from, len, out);
    }

    /// Write the blanks held back, which a line's end would drop.
    fn pad(&mut self, out: &mut Vec<u8>, sgr: &mut Sgr) {
        if self.spaces > 0 {
            self.blank(Pen::default(), out, sgr);
            put(&BLANKS, self.spaces, out);
            self.spaces = 0;
        }
    }

    /// For blanks, which show only their background: keep the pen if it draws them so.
    fn blank(&mut self, style: Pen, out: &mut Vec<u8>, sgr: &mut Sgr) {
        if self.pen.bg() != style.bg() || self.pen.modifier().intersects(VISIBLE_ON_BLANK) {
            self.set(style, out, sgr);
        }
    }

    /// Change the pen to `to`, through the pen changes `sgr` holds.
    fn set(&mut self, to: Pen, out: &mut Vec<u8>, sgr: &mut Sgr) {
        if self.pen != to {
            sgr.write(self.pen, to, out);
            self.pen = to;
        }
    }
}

/// Blanks for [`put`].
const BLANKS: [u8; 256] = [b' '; 256];

/// Append the first `len` bytes of `from`. Most pieces are a word or less of a row: up to 32
/// bytes are copied as 32 and cut to their length, with no call to `memcpy` (PRN-009).
#[inline(always)]
fn put(from: &[u8], len: usize, out: &mut Vec<u8>) {
    match from.first_chunk::<32>() {
        Some(chunk) if len <= 32 => {
            let end = out.len() + len;
            out.extend_from_slice(chunk);
            out.truncate(end);
        }
        _ => match from.get(..len) {
            Some(text) => out.extend_from_slice(text),
            // blanks past [`BLANKS`]
            None => out.resize(out.len() + len, b' '),
        },
    }
}

/// Whether `text` is all blanks.
#[inline]
fn is_blank(text: &[u8]) -> bool {
    // most pieces aren't, and say so with their first byte
    if text.first().is_some_and(|&b| b != b' ') {
        return false;
    }
    let (words, rest) = text.as_chunks::<8>();
    rest.iter().all(|&b| b == b' ') && words.iter().all(|w| *w == [b' '; 8])
}

/// Pen changes already written, keyed by the pens on either side (PRN-005): a theme has a few
/// colors, and striped rows, borders and code spans switch between the same pens cell by cell,
/// so most changes are a lookup and one fixed-size copy. Direct-mapped; a miss writes the change
/// and takes the slot.
struct Sgr {
    slots: Box<[Slot]>,
    /// The reset form of a change, beside the diff.
    scratch: Vec<u8>,
    /// The pens of spans' looks, by [`look`], and of syntax rules, by [`RUN`] (PRN-009).
    /// Direct-mapped, as `slots`; one theme's, as a print has one.
    pens: Box<[(u32, Pen)]>,
}

/// [`Sgr`]'s pens, a power of two: a theme's keys, most of them plain, and a few links and marks.
const PENS: usize = 128;

/// A syntax rule's key in [`Sgr`]'s pens, the rule below it.
const RUN: u32 = 1 << 30;

/// A span's key in [`Sgr`]'s pens, never 0: what its pen depends on besides the theme, its
/// [`StyleKey`], its inline markup, whether it's a link, and whether it's on a table's stripe.
fn look(span: &Span, striped: bool) -> u32 {
    1 << 31
        | u32::from(striped) << 17
        | u32::from(span.link().is_some()) << 16
        | u32::from(span.inline.bits()) << 8
        | span.key as u32
}

/// One change: the pens' bits, and the sequence from `ESC` to `m`. Two cache lines.
#[derive(Clone, Copy)]
#[repr(align(64))]
struct Slot {
    from: u128,
    to: u128,
    len: u8,
    bytes: [u8; SGR_MAX],
}

/// [`Sgr`]'s slots, a power of two.
const SLOTS: usize = 128;

/// Room for the longest pen change, nine modifiers and RGB foreground, background and underline
/// color (71 bytes; a reset form is chosen only when shorter than the diff, and the diff turns
/// something off only when `to` lacks something), rounded up to fill a [`Slot`].
const SGR_MAX: usize = 95;

impl Sgr {
    fn new() -> Sgr {
        // pens that are the same are never looked up, so no slot is taken while both keys are 0
        let empty = Slot {
            from: 0,
            to: 0,
            len: 0,
            bytes: [0; SGR_MAX],
        };
        Sgr {
            slots: vec![empty; SLOTS].into_boxed_slice(),
            scratch: Vec::new(),
            pens: vec![(0, Pen::default()); PENS].into_boxed_slice(),
        }
    }

    /// The pen of `look`, which `style` comes to.
    #[inline]
    fn pen(&mut self, look: u32, style: impl FnOnce() -> Style) -> Pen {
        let hash = look.wrapping_mul(0x9e37_79b1);
        let slot = &mut self.pens[(hash >> (32 - PENS.trailing_zeros())) as usize];
        if slot.0 != look {
            *slot = (look, Pen::of(style()));
        }
        slot.1
    }

    /// The change from `from` to `to`, which differ.
    fn write(&mut self, from: Pen, to: Pen, out: &mut Vec<u8>) {
        let (f, t) = (from.0, to.0);
        // one multiply for both keys takes 7× the misses on tables
        let fold = |k: u128| (k as u64) ^ ((k >> 64) as u64).rotate_left(32);
        let hash = (fold(f).wrapping_mul(0x9e37_79b9_7f4a_7c15) ^ fold(t))
            .wrapping_mul(0xff51_afd7_ed55_8ccd);
        let slot = &mut self.slots[(hash >> (64 - SLOTS.trailing_zeros())) as usize];
        let start = out.len();
        if (slot.from, slot.to) == (f, t) {
            out.extend_from_slice(&slot.bytes);
            out.truncate(start + usize::from(slot.len));
            return;
        }
        change(from, to, out, &mut self.scratch);
        let written = &out[start..];
        if written.len() > SGR_MAX {
            return;
        }
        *slot = Slot {
            from: f,
            to: t,
            len: written.len() as u8,
            bytes: [0; SGR_MAX],
        };
        slot.bytes[..written.len()].copy_from_slice(written);
    }
}

/// The SGR sequence from `from` to `to`: what differs, or a reset and all of `to`, whichever is
/// shorter. Only a change that turns something off can be longer than the reset. Every parameter
/// is written after a `;`, and the first `;` becomes the `[` (pens that differ write at least one).
fn change(from: Pen, to: Pen, out: &mut Vec<u8>, scratch: &mut Vec<u8>) {
    let start = out.len();
    out.push(b'\x1b');
    if diff(from, to, out) {
        scratch.clear();
        scratch.extend_from_slice(b"[0");
        diff(Pen::default(), to, scratch);
        if scratch.len() < out.len() - (start + 1) {
            out.truncate(start + 1);
            out.extend_from_slice(scratch);
        }
    }
    out[start + 1] = b'[';
    out.push(b'm');
}

/// What shows of a style in print: its modifiers, the colors, and an underline color, in one
/// number that is the same for the same pen only (PRN-005), so that a pen change compares two and
/// looks them up in [`Sgr`] as they are. From the top: the modifiers (16 bits), then the
/// foreground, background and underline colors (32 each) as a cell holds them, 0 for none.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Pen(u128);

const PRINTED: Modifier = Modifier::BOLD
    .union(Modifier::DIM)
    .union(Modifier::ITALIC)
    .union(Modifier::UNDERLINED)
    .union(Modifier::SLOW_BLINK)
    .union(Modifier::RAPID_BLINK)
    .union(Modifier::REVERSED)
    .union(Modifier::HIDDEN)
    .union(Modifier::CROSSED_OUT);

/// Modifiers that show on a space.
const VISIBLE_ON_BLANK: Modifier = Modifier::UNDERLINED
    .union(Modifier::REVERSED)
    .union(Modifier::CROSSED_OUT);

impl Pen {
    fn of(style: Style) -> Pen {
        let modifier = style.add_modifier & PRINTED;
        let set = |c: Option<Color>| c.filter(|&c| c != Color::RESET);
        // only an underline shows its color: text in its own colors sets one (`58;5;n`) apart
        let underline =
            set(style.underline_color).filter(|_| modifier.contains(Modifier::UNDERLINED));
        Pen::new(modifier, set(style.fg), set(style.bg), underline)
    }

    /// Colors as [`Pen::of`] leaves them: none for the default.
    fn new(modifier: Modifier, fg: Option<Color>, bg: Option<Color>, ul: Option<Color>) -> Pen {
        let color = |c: Option<Color>| u128::from(c.map_or(0, Color::bits));
        Pen(u128::from(modifier.bits()) << 96 | color(fg) << 64 | color(bg) << 32 | color(ul))
    }

    fn modifier(self) -> Modifier {
        Modifier::from_bits_truncate((self.0 >> 96) as u16)
    }

    fn fg(self) -> Option<Color> {
        color_at(self.0 >> 64)
    }

    fn bg(self) -> Option<Color> {
        color_at(self.0 >> 32)
    }

    fn underline(self) -> Option<Color> {
        color_at(self.0)
    }
}

/// The color in the low 32 bits, none for 0.
fn color_at(bits: u128) -> Option<Color> {
    let bits = bits as u32;
    (bits != 0).then(|| Color::from_bits(bits))
}

/// SGR parameters from `from` to `to`, each after a `;`. Returns whether any turns something off.
fn diff(from: Pen, to: Pen, out: &mut Vec<u8>) -> bool {
    let removed = from.modifier() - to.modifier();
    let mut added = to.modifier() - from.modifier();
    // 22 ends both bold and dim, 25 both blinks
    for pair in [
        Modifier::BOLD | Modifier::DIM,
        Modifier::SLOW_BLINK | Modifier::RAPID_BLINK,
    ] {
        if removed.intersects(pair) {
            let code: &[u8] = if pair.contains(Modifier::BOLD) {
                b";22"
            } else {
                b";25"
            };
            out.extend_from_slice(code);
            added |= to.modifier() & pair;
        }
    }
    for (flag, code) in [
        (Modifier::ITALIC, b";23"),
        (Modifier::UNDERLINED, b";24"),
        (Modifier::REVERSED, b";27"),
        (Modifier::HIDDEN, b";28"),
        (Modifier::CROSSED_OUT, b";29"),
    ] {
        if removed.contains(flag) {
            out.extend_from_slice(code);
        }
    }
    // dim before bold: a terminal with one intensity (ECMA-48's, as WezTerm keeps it) shows the
    // last, so text both bold and dim shows bold there, and both where they're two flags. Dim
    // added to bold sends bold again after it.
    let intensity = Modifier::BOLD | Modifier::DIM;
    if to.modifier().contains(intensity) && added.intersects(intensity) {
        added |= intensity;
    }
    for (flag, code) in [
        (Modifier::DIM, b";2"),
        (Modifier::BOLD, b";1"),
        (Modifier::ITALIC, b";3"),
        (Modifier::UNDERLINED, b";4"),
        (Modifier::SLOW_BLINK, b";5"),
        (Modifier::RAPID_BLINK, b";6"),
        (Modifier::REVERSED, b";7"),
        (Modifier::HIDDEN, b";8"),
        (Modifier::CROSSED_OUT, b";9"),
    ] {
        if added.contains(flag) {
            out.extend_from_slice(code);
        }
    }
    let mut off = !removed.is_empty();
    if from.fg() != to.fg() {
        off |= to.fg().is_none();
        color(to.fg().unwrap_or(Color::RESET), 30, out);
    }
    if from.bg() != to.bg() {
        off |= to.bg().is_none();
        color(to.bg().unwrap_or(Color::RESET), 40, out);
    }
    if from.underline() != to.underline() {
        match to.underline() {
            // `;58;2;r;g;b` or `;58;5;n`: no short form
            Some(c) => match c.kind() {
                Kind::Indexed(n) => {
                    out.extend_from_slice(b";58;5");
                    number(n, out);
                }
                _ => color(c, 50, out),
            },
            None => {
                off = true;
                out.extend_from_slice(b";59");
            }
        }
    }
    off
}

/// Rows to drop from the top, and blank lines to add, so that `row`, the first rendering `line`,
/// becomes output line `line`.
fn alignment(row: u32, line: u32) -> (usize, usize) {
    let (row, target) = (row as usize, line.saturating_sub(1) as usize);
    (row.saturating_sub(target), target.saturating_sub(row))
}

/// Get ready to print a whole file, before any other thread starts. glibc fixes how many malloc
/// arenas there are when a thread first allocates, and the threads that highlight and paint
/// need one each: on one, XL's 231 blocks took 1.7× the CPU, and M's layout and highlighting
/// side by side 1.2× (PRN-01; ADR-27 amended).
pub fn start() {
    // the main thread, a large note's one that waits on the highlighting, then one a core: the most
    // there may be, as a cap costs nothing unused and reading the cores costs 30 µs (PRN-011)
    app::arenas(crate::MOST_CORES + 2);
}

/// `--color-only` (X-174): `text`'s lines, each in `lang`'s colors and a diff's tints and changed
/// words (FEAT-023), one line out for each line in: no layout, no margin, no padding rows, nothing
/// past a line's text, as git's `interactive.diffFilter` wants it (`git add -p` pairs the lines
/// up). Tabs expand as the highlighter reads them. Text in its own colors ([`highlight::ANSI`])
/// keeps them, its lines as a terminal shows them. The only escapes written are ada's SGR
/// sequences: none of the input's gets out (SEC-003). Written to stdout, a closed pipe the end of
/// it.
pub fn color_only(text: &str, lang: Option<&str>, theme: &Theme) -> io::Result<()> {
    let mut stdout = io::stdout().lock();
    let result = write_color_only(text, lang, theme, &mut stdout).and_then(|()| stdout.flush());
    match result {
        Err(e) if e.kind() == io::ErrorKind::BrokenPipe => Ok(()),
        result => result,
    }
}

/// [`color_only`] into `w`, a piece at a time.
pub fn write_color_only(
    text: &str,
    lang: Option<&str>,
    theme: &Theme,
    w: &mut impl Write,
) -> io::Result<()> {
    let syntax = SyntaxTheme::new(&theme.syntax);
    let spans = lang.map(|lang| highlight::highlight(1, lang, text, &syntax));
    // text in its own colors: the highlighting reads its escapes, the lines are without them
    let shown = match lang {
        Some(highlight::ANSI) => highlight::ansi_shown(text),
        _ => text.into(),
    };
    let base = theme.style(StyleKey::CodeText);
    let palette = spans.as_ref().map_or(&[][..], |s| s.palette());
    let (mut out, mut sgr, mut buf) = (Vec::new(), Sgr::new(), Vec::new());
    for (n, line) in crate::doc::code_lines(&shown).enumerate() {
        let line = layout::expand_tabs(line);
        let spans = spans.as_ref().map(|s| s.line_spans(n as u32, &mut buf));
        let spans = spans.unwrap_or_default();
        let (runs, words) = (spans.runs(), spans.words());
        let base = (spans.tint()).map_or(base, |t| base.patch(theme.tint(t)));
        let mut written = Line::default();
        let mut span = |text: &str, style: Style| {
            written.span(text, Pen::of(style), &mut out, &mut sgr);
        };
        if words.is_empty() {
            color_runs(
                &line,
                (runs, palette),
                base,
                theme,
                &mut |text, _, style| {
                    span(text, style);
                },
            );
        } else {
            let emph = |t| theme.emph(t);
            color_runs(
                &line,
                (runs, palette),
                base,
                theme,
                &mut |text, at, style| {
                    words.paint(text, at as u32, style, emph, &mut span);
                },
            );
            // a changed line end, on the cell after the text (PGR-005)
            if let Some((_, t)) = words.end() {
                span(" ", base.patch(theme.emph(t)));
            }
        }
        end_line(&written, &mut out);
        if out.len() >= PIECE {
            w.write_all(&out)?;
            out.clear();
        }
    }
    w.write_all(&out)
}

/// `line`'s `runs` in their styles over `base`, each piece emitted with its byte in the line.
fn color_runs(
    line: &str,
    (runs, palette): (&[highlight::Run], &[Style]),
    base: Style,
    theme: &Theme,
    emit: &mut impl FnMut(&str, usize, Style),
) {
    let mut start = 0;
    for run in runs {
        let end = (run.end as usize).min(line.len());
        let style =
            highlight::run_style(run.rule, &theme.syntax, palette).map_or(base, |s| base.patch(s));
        emit(&line[start..end], start, style);
        start = end;
    }
    if start < line.len() {
        emit(&line[start..], start, base);
    }
}

/// Print a document to stdout. A closed pipe (fzf moving on) is not an error.
pub fn run(doc: &Doc, theme: &Theme, params: LayoutParams, opts: Options) -> io::Result<()> {
    run_past(doc, theme, params, opts, 0)
}

/// [`run`] of a note's head, as [`write_head`] writes it: how many lines were written, when it has too
/// few rows, for [`run_past`] to go on from with the whole note.
pub fn run_head(
    doc: &Doc,
    theme: &Theme,
    params: LayoutParams,
    opts: Options,
) -> io::Result<Option<usize>> {
    let mut stdout = io::stdout().lock();
    let wrote = write_head(doc, theme, params, opts, &mut stdout);
    match wrote.and_then(|short| stdout.flush().map(|()| short)) {
        Err(e) if e.kind() == io::ErrorKind::BrokenPipe => Ok(None),
        result => result,
    }
}

/// [`run`] without the first `lines` lines, written already.
pub fn run_past(
    doc: &Doc,
    theme: &Theme,
    params: LayoutParams,
    opts: Options,
    lines: usize,
) -> io::Result<()> {
    let to = io::stdout().lock();
    let mut out = Past { lines, to };
    match write(doc, theme, params, opts, &mut out).and_then(|()| out.flush()) {
        Err(e) if e.kind() == io::ErrorKind::BrokenPipe => Ok(()),
        result => result,
    }
}

/// A color's SGR parameters, each after a `;`.
fn color(c: Color, base: u8, out: &mut Vec<u8>) {
    // the 16 named colors go as `3x`/`9x` (and `4x`/`10x`), the rest by index
    match c.kind() {
        Kind::Reset => number(base + 9, out),
        Kind::Rgb(r, g, b) => {
            number(base + 8, out);
            out.extend_from_slice(b";2");
            rgb(r, g, b, out);
        }
        Kind::Indexed(n @ 0..8) => number(base + n, out),
        Kind::Indexed(n @ 8..16) => number(base + 60 + n - 8, out),
        Kind::Indexed(n) => {
            number(base + 8, out);
            out.extend_from_slice(b";5");
            number(n, out);
        }
    }
}

/// `;r;g;b`.
fn rgb(r: u8, g: u8, b: u8, out: &mut Vec<u8>) {
    for n in [r, g, b] {
        number(n, out);
    }
}

/// `;n`: four bytes from [`PARAMS`] in one store, then cut to its length (PRN-004).
fn number(n: u8, out: &mut Vec<u8>) {
    let len = 2 + usize::from(n >= 10) + usize::from(n >= 100);
    let at = out.len();
    out.extend_from_slice(&PARAMS[usize::from(n)]);
    out.truncate(at + len);
}

/// `;` and the decimal digits of each of 0 to 255, padded to four bytes.
const PARAMS: [[u8; 4]; 256] = {
    let mut table = [[0; 4]; 256];
    let mut n = 0;
    while n < 256 {
        let digits = match n {
            0..10 => [b'0' + n as u8, 0, 0],
            10..100 => [b'0' + (n / 10) as u8, b'0' + (n % 10) as u8, 0],
            _ => [
                b'0' + (n / 100) as u8,
                b'0' + (n / 10 % 10) as u8,
                b'0' + (n % 10) as u8,
            ],
        };
        table[n] = [b';', digits[0], digits[1], digits[2]];
        n += 1;
    }
    table
};

#[cfg(test)]
mod tests {
    use super::*;

    /// The SGR sequence that takes a line from `from` to `to`.
    fn sgr(from: Style, to: Style) -> String {
        let mut line = Line {
            pen: Pen::of(from),
            spaces: 0,
        };
        let mut out = Vec::new();
        line.set(Pen::of(to), &mut out, &mut Sgr::new());
        String::from_utf8(out).unwrap()
    }

    #[test]
    fn sgr_sequences() {
        let rgb = Color::rgb(1, 2, 3);
        let to = Style::new()
            .fg(rgb)
            .bg(Color::LIGHT_RED)
            .add_modifier(Modifier::BOLD | Modifier::ITALIC);
        assert_eq!(sgr(Style::new(), to), "\x1b[1;3;38;2;1;2;3;101m");
        // only what changes
        assert_eq!(sgr(to, to.fg(Color::RED)), "\x1b[31m");
        assert_eq!(sgr(to, to.remove_modifier(Modifier::BOLD)), "\x1b[22m");
        assert_eq!(sgr(to, to.bg(Color::RESET)), "\x1b[49m");
        assert_eq!(
            sgr(to.dim(), to.not_bold().not_italic().dim()),
            "\x1b[22;23;2m"
        );
        // bold and dim: dim first, so a terminal with one intensity shows bold, and dim added
        // to bold sends bold again
        let both = Style::new().add_modifier(Modifier::BOLD | Modifier::DIM);
        assert_eq!(sgr(Style::new(), both), "\x1b[2;1m");
        assert_eq!(sgr(both.remove_modifier(Modifier::DIM), both), "\x1b[2;1m");
        assert_eq!(sgr(both.remove_modifier(Modifier::BOLD), both), "\x1b[2;1m");
        // or a reset, when that's shorter
        assert_eq!(sgr(to, Style::new()), "\x1b[0m");
        assert_eq!(sgr(to, Style::new().fg(rgb)), "\x1b[22;23;49m");
        assert_eq!(
            sgr(
                Style::new().underlined().underline_color(rgb),
                Style::new().underlined()
            ),
            "\x1b[59m"
        );
    }

    /// PGR-007: text in its own colors hides, blinks and colors its underlines by index.
    #[test]
    fn hidden_blinking_and_indexed_underlines() {
        let all = Style::new().add_modifier(Modifier::HIDDEN | Modifier::SLOW_BLINK);
        assert_eq!(sgr(Style::new(), all), "\x1b[5;8m");
        assert_eq!(sgr(all, all.remove_modifier(Modifier::HIDDEN)), "\x1b[28m");
        let fast = Style::new().add_modifier(Modifier::RAPID_BLINK | Modifier::BOLD);
        assert_eq!(sgr(fast, Style::new().bold()), "\x1b[25m");
        let ul = Style::new().underlined();
        assert_eq!(
            sgr(ul, ul.underline_color(Color::indexed(3))),
            "\x1b[58;5;3m"
        );
        assert_eq!(
            sgr(ul, ul.underline_color(Color::indexed(200))),
            "\x1b[58;5;200m"
        );
        // an underline color with no underline shows nothing
        assert_eq!(
            sgr(Style::new(), Style::new().underline_color(Color::RED)),
            ""
        );
    }

    /// SEC-003: `--color-only` keeps the input's colors and none of its other escapes: a title, the
    /// clipboard, a cleared screen, a link, C1 controls, a line written over. A line out for each
    /// line in, whatever the input is typed as.
    #[test]
    fn color_only_writes_colors_alone() {
        let theme = Theme::builtin().with_bg(false).without_code_bg();
        let print = |text: &str, lang| {
            let mut out = Vec::new();
            write_color_only(text, lang, &theme, &mut out).unwrap();
            String::from_utf8(out).unwrap()
        };
        // the text without its SGR sequences, each one's parameters checked
        let plain = |line: &str| {
            let (mut s, mut rest) = (String::new(), line);
            while let Some(i) = rest.find("\x1b[") {
                s += &rest[..i];
                let end = i + rest[i..].find('m').expect("an SGR sequence");
                let sets = |c: char| c.is_ascii_digit() || matches!(c, ';' | ':');
                assert!(rest[i + 2..end].chars().all(sets), "{line:?}");
                rest = &rest[end + 1..];
            }
            s += rest;
            assert!(!s.contains(char::is_control), "{line:?}");
            s
        };
        let cases = [
            ("\x1b]0;title\x07one", "one"),
            ("\x1b]52;c;cm0gLXJmIH4K\x1b\\two", "two"),
            ("\x1b[2J\x1b[H\x1b[31mthree\x1b[m", "three"),
            ("", ""),
            ("\x1b]8;;https://x\x1b\\four\x1b]8;;\x1b\\", "four"),
            ("\x1bP1$r0m\x1b\\\x1b_Gi=1;AAAA\x1b\\five\x1bc", "five"),
            ("\u{9d}0;t\u{9c}six \u{9b}2J", " 0;t six  2J"),
            ("hidden\rseven!", "seven!"),
            ("a\x07b\x0ec", "a b c"),
            ("\x1b[31mred\x1b[m\r", "red"),
            ("\x1b[?25l\x1b[>4;2mlast\x1b", "last"),
        ];
        let text: String = cases.iter().map(|(l, _)| format!("{l}\n")).collect();
        let out = print(&text, Some(highlight::ANSI));
        let lines: Vec<String> = out.lines().map(plain).collect();
        let shown: Vec<&str> = cases.iter().map(|&(_, shown)| shown).collect();
        assert_eq!(
            lines.iter().map(|l| l.trim_end()).collect::<Vec<_>>(),
            shown
        );
        // a file's escapes, read as text, are no terminal's either
        for lang in [None, Some("Diff"), Some("Rust")] {
            let out = print(&text, lang);
            assert_eq!(out.lines().map(plain).count(), cases.len(), "{lang:?}");
        }
        // the colors stay, of a word diff's words
        let words = "\x1b[36m@@ -1 +1 @@\x1b[m\nlet x = \x1b[31m1\x1b[m\x1b[1;32m2\x1b[m;\n";
        let out = print(words, Some(highlight::ANSI));
        let line = out.lines().nth(1).unwrap();
        assert_eq!(plain(line), "let x = 12;");
        assert!(line.contains("\x1b[31m1\x1b[1;32m2\x1b["), "{line:?}");
    }

    #[test]
    fn the_longest_change_fits_a_slot() {
        let white = Color::rgb(255, 255, 255);
        let all = Style::new()
            .fg(white)
            .bg(white)
            .underline_color(white)
            .add_modifier(PRINTED);
        let longest = sgr(Style::new(), all);
        assert_eq!(longest.len(), 71);
        assert!(longest.len() <= SGR_MAX);
        assert_eq!(size_of::<Slot>(), 128);
    }

    #[test]
    fn a_change_from_the_cache_is_the_change_written() {
        // more pairs than slots, each written twice, so that slots are taken, hit and replaced
        let pens: Vec<Pen> = (0..24u8)
            .map(|i| {
                let style = Style::new()
                    .fg(Color::rgb(i, 200, 255 - i))
                    .add_modifier(Modifier::from_bits_truncate(u16::from(i) * 37) & PRINTED);
                Pen::of(if i % 3 == 0 {
                    style.bg(Color::indexed(i))
                } else {
                    style
                })
            })
            .collect();
        let mut cache = Sgr::new();
        for _ in 0..2 {
            for &from in &pens {
                for &to in pens.iter().filter(|&&to| to != from) {
                    let (mut cached, mut fresh) = (Vec::new(), Vec::new());
                    cache.write(from, to, &mut cached);
                    change(from, to, &mut fresh, &mut Vec::new());
                    assert_eq!(cached, fresh);
                }
            }
        }
    }

    #[test]
    fn numbers_are_written_after_a_separator() {
        for n in 0..=u8::MAX {
            let mut out = b"x".to_vec();
            number(n, &mut out);
            assert_eq!(out, format!("x;{n}").as_bytes());
        }
    }

    /// A line's spans, printed.
    fn line(spans: &[(&str, Style)]) -> String {
        let mut line = Line::default();
        let mut out = Vec::new();
        for &(text, style) in spans {
            line.span(text, Pen::of(style), &mut out, &mut Sgr::new());
        }
        String::from_utf8(out).unwrap()
    }

    #[test]
    fn blanks_show_only_their_background() {
        let (a, b) = (Color::rgb(1, 1, 1), Color::rgb(2, 2, 2));
        let code = Style::new().bg(b);
        // a margin and a space between words take no style of their own
        assert_eq!(
            line(&[
                ("  ", Style::new().fg(a)),
                ("x", Style::new().fg(b)),
                (" ", Style::new().fg(a)),
                ("y", Style::new().fg(b)),
            ]),
            "  \x1b[38;2;2;2;2mx y"
        );
        // a blank on a background takes its own style, and the next span need not change it
        assert_eq!(
            line(&[("x", Style::new()), (" ", code.fg(a)), ("y", code.fg(a))]),
            "x\x1b[38;2;1;1;1;48;2;2;2;2m y"
        );
        // an underlined space shows
        assert_eq!(
            line(&[
                ("x", Style::new().underlined()),
                (" ", Style::new().fg(a)),
                ("y", Style::new().fg(a)),
            ]),
            "\x1b[4mx\x1b[0;38;2;1;1;1m y"
        );
        // blanks at the end of a line aren't written, but within it, on the default background
        assert_eq!(
            line(&[
                ("x", code),
                (" ", Style::new()),
                ("y", Style::new()),
                ("  ", Style::new())
            ]),
            "\x1b[48;2;2;2;2mx\x1b[0m y"
        );
    }

    #[test]
    fn renders_one_line_per_row() {
        let doc = crate::doc::parse("# Title\n\nsome *text*\n");
        let params = LayoutParams {
            width: 40,
            max_width: None,
            table_mode: Default::default(),
            code_wrap: true,
            code_labels: true,
            bare: false,
            line_numbers: Default::default(),
            glyphs_gen: 0,
            properties: Default::default(),
            images: None,
        };
        let out = render(&doc, &Theme::builtin(), params, Options::default());
        assert_eq!(out.lines().count(), 3);
        assert!(out.contains("Title"));
    }

    #[test]
    fn aligned_output_puts_the_line_on_its_own_row() {
        let params = LayoutParams {
            width: 30,
            max_width: None,
            table_mode: Default::default(),
            code_wrap: true,
            code_labels: true,
            bare: false,
            line_numbers: Default::default(),
            glyphs_gen: 0,
            properties: Default::default(),
            images: None,
        };
        let plain = |text: &str, line| {
            let opts = Options {
                align: Some(line),
                ..Options::default()
            };
            let out = render(&crate::doc::parse(text), &Theme::builtin(), params, opts);
            let mut lines: Vec<String> = Vec::new();
            for l in out.lines() {
                let mut s = String::new();
                let mut esc = false;
                for c in l.chars() {
                    match (esc, c) {
                        (_, '\x1b') => esc = true,
                        (true, 'm') => esc = false,
                        (true, _) => {}
                        (false, c) => s.push(c),
                    }
                }
                lines.push(s.trim().to_owned());
            }
            lines
        };
        // more rows than lines above the target: rows are dropped
        let wrapped = "a paragraph long enough to wrap over several rows at thirty\n\ntarget\n";
        assert_eq!(plain(wrapped, 3)[2], "target");
        // fewer rows than lines above it: blank lines are added
        let fence = "```\nx\n```\n\n\n\n\ntarget\n";
        let out = plain(fence, 8);
        assert_eq!(out[7], "target");
        // a line past the end leaves the output alone
        assert_eq!(plain("one\n", 50), ["one"]);
    }

    /// A row budget counts from the row `--line` lands on, so a line further down than the budget
    /// is printed too, with the rows after it.
    #[test]
    fn a_row_budget_counts_from_the_line_asked_for() {
        let text: String = (1..=50).map(|n| format!("p{n}\n\n")).collect();
        let printed = |text: &str, line| {
            let opts = Options {
                align: line,
                rows: Some(3),
                ..Options::default()
            };
            let out = marked(text, opts);
            let lines: Vec<String> = out.iter().map(|l| plain(l).trim().to_owned()).collect();
            lines
        };
        assert_eq!(printed(&text, None), ["p1", "", "p2"]);
        // line 41 is `p21`, on output line 41
        let out = printed(&text, Some(41));
        assert_eq!(out.len(), 43);
        assert_eq!(out[40..], ["p21", "", "p22"]);
        // the same where rows are dropped above the line, and where blank lines are added
        let wrapped = format!("{}\n\ntarget\n\nafter\n\nlast\n", "word ".repeat(40));
        assert_eq!(printed(&wrapped, Some(3))[2..], ["target", "", "after"]);
        let fence = "```\nx\n```\n\n\n\n\ntarget\n\nafter\n\nlast\n";
        assert_eq!(printed(fence, Some(8))[7..], ["target", "", "after"]);
        // a line past the end moves nothing
        assert_eq!(printed(&text, Some(500)), ["p1", "", "p2"]);
    }

    #[test]
    fn line_numbers_lead_the_rows_that_start_a_line() {
        let doc = crate::doc::parse("# Title\n\nsome text\n");
        let params = LayoutParams {
            width: 40,
            max_width: None,
            table_mode: Default::default(),
            code_wrap: true,
            code_labels: true,
            bare: false,
            line_numbers: crate::layout::LineNumbers::All,
            glyphs_gen: 0,
            properties: Default::default(),
            images: None,
        };
        // as `main` prints it: on the terminal's background
        let out = render(
            &doc,
            &Theme::builtin().with_bg(false),
            params,
            Options::default(),
        );
        let mut plain = String::new();
        let mut esc = false;
        for c in out.chars() {
            match (esc, c) {
                (_, '\x1b') => esc = true,
                (true, 'm') => esc = false,
                (true, _) => {}
                (false, c) => plain.push(c),
            }
        }
        let lines: Vec<&str> = plain.lines().collect();
        assert!(
            lines[0].starts_with("1   ") && lines[0].contains("Title"),
            "{lines:?}"
        );
        assert_eq!(lines[1], "");
        assert!(lines[2].starts_with("3   some text"), "{lines:?}");
    }

    /// `text` as a note in a fresh directory beside a `w`×`h` PNG named `pic.png`, printed with
    /// images at 10×20-pixel cells.
    fn with_image(text: &str, w: u32, h: u32, proto: Proto, rows: Option<usize>) -> String {
        // a directory of its own for each call, as tests run at once
        static N: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
        let n = N.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let png = crate::images::tests::png(&format!("print{n}"), w, h);
        let dir = png.parent().unwrap();
        std::fs::rename(&png, dir.join("pic.png")).unwrap();
        let note = dir.join("note.md");
        let doc = crate::doc::parse(text);
        let cell = Size::new(10, 20);
        let pictures = Pictures::find(&doc, &note, &links::BuiltinResolver, proto, cell, false);
        let params = LayoutParams {
            width: 40,
            max_width: None,
            table_mode: Default::default(),
            code_wrap: true,
            code_labels: true,
            bare: false,
            line_numbers: Default::default(),
            glyphs_gen: 0,
            properties: Default::default(),
            images: Some(crate::layout::ImageFit {
                cell,
                max_rows: 6,
                screen_rows: 10,
            }),
        };
        let opts = Options {
            rows,
            images: Some(&pictures),
            ..Options::default()
        };
        let out = render(&doc, &Theme::builtin(), params, opts);
        std::fs::remove_dir_all(dir).unwrap();
        out
    }

    #[test]
    fn kitty_images_are_sent_once_then_drawn_with_placeholders() {
        // 60×40 px: 6×2 cells, small enough to go as the PNG it is
        let out = with_image(
            "# Pic\n\n![a cat](pic.png)\n\nafter\n",
            60,
            40,
            Proto::Kitty,
            None,
        );
        assert_eq!(out.matches("\x1b_G").count(), 1, "{out:?}");
        assert!(out.contains(",c=6,r=2,f=100,m=0;"), "{out:?}");
        let rows: Vec<&str> = out.lines().filter(|l| l.contains('\u{10EEEE}')).collect();
        assert_eq!(rows.len(), 2);
        for row in rows {
            assert_eq!(row.matches('\u{10EEEE}').count(), 6, "{row:?}");
        }
        assert!(out.contains("a cat") && out.contains("after"));
        // too large for its cells: decoded, shrunk and sent as a new PNG, whose header (signature
        // and IHDR, in base64) says 360×72. Under Miri 400×80, the same shape still too large: it
        // takes minutes for 2000×400's pixels
        let (w, h) = if cfg!(miri) { (400, 80) } else { (2000, 400) };
        let out = with_image("![big](pic.png)\n", w, h, Proto::Kitty, None);
        assert!(
            out.contains(",c=36,r=4,f=100,m=0;iVBORw0KGgoAAAANSUhEUgAAAWgAAABI"),
            "{out:?}"
        );
    }

    #[test]
    fn half_block_images_are_cells_of_two_pixels() {
        let out = with_image("![a cat](pic.png)\n", 60, 40, Proto::Halfblocks, None);
        let rows: Vec<&str> = out.lines().filter(|l| l.contains('▀')).collect();
        assert_eq!(rows.len(), 2, "{out:?}");
        assert!(rows.iter().all(|r| r.matches('▀').count() == 6));
        assert!(!out.contains("\x1b_G"));
    }

    /// An image that fails to decode says why on its first row, on that row alone: zune-jpeg's
    /// "Not enough bytes" ends in a line break, which was an extra line (fuzz round 16). The JPEG
    /// is cut after it was found, at its scan's start, where the probe read its size.
    #[test]
    fn an_image_that_fails_says_why_on_one_row() {
        let dir = std::env::temp_dir().join(format!("ada-print-cut-jpeg-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let img = image::RgbImage::from_fn(64, 64, |x, y| image::Rgb([x as u8, y as u8, 90]));
        let mut jpeg = Vec::new();
        image::codecs::jpeg::JpegEncoder::new(&mut jpeg)
            .encode_image(&img)
            .unwrap();
        let path = dir.join("pic.jpg");
        std::fs::write(&path, &jpeg).unwrap();
        let doc = crate::doc::parse("![a cat](pic.jpg)\n\nafter\n");
        let cell = Size::new(10, 20);
        let resolver = &links::BuiltinResolver;
        let note = dir.join("note.md");
        let found = [Proto::Kitty, Proto::Halfblocks]
            .map(|proto| Pictures::find(&doc, &note, resolver, proto, cell, false));
        let sos = jpeg.windows(2).position(|w| w == [0xff, 0xda]).unwrap();
        std::fs::write(&path, &jpeg[..sos]).unwrap();
        for pictures in &found {
            assert_eq!(pictures.files[0], Some((path.clone(), (64, 64))));
            let params = LayoutParams {
                width: 40,
                max_width: None,
                table_mode: Default::default(),
                code_wrap: true,
                code_labels: true,
                bare: false,
                line_numbers: Default::default(),
                glyphs_gen: 0,
                properties: Default::default(),
                images: Some(crate::layout::ImageFit {
                    cell,
                    max_rows: 6,
                    screen_rows: 10,
                }),
            };
            let opts = Options {
                images: Some(pictures),
                ..Options::default()
            };
            let proto = pictures.proto;
            let out = render(&doc, &Theme::builtin(), params, opts);
            let (kept, _) = render_reserved(&doc, &Theme::builtin(), params, opts);
            assert!(out.contains("found 0\x1b"), "{proto:?}: {out:?}");
            assert_eq!(
                out.lines().count(),
                kept.lines().count(),
                "{proto:?}: {out:?}"
            );
        }
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn one_line_says_why() {
        assert_eq!(
            images::one_line("I/O errors Not enough bytes, expected 1 but found 0\n"),
            "I/O errors Not enough bytes, expected 1 but found 0"
        );
        assert_eq!(images::one_line(" a\r\n\tb\x1b c  "), "a b c");
        assert_eq!(images::one_line("\n"), "");
    }

    /// A host's print (FEAT-037): each block image's rows laid out at the size the pictures give,
    /// left blank out to where the image starts, and where they are; one in a list, under a
    /// table, and one from a transcluded note, found from that note. Nothing is decoded or sent,
    /// and the lines are the ones a print that draws the images has.
    #[test]
    fn a_hosts_print_reserves_the_image_rows() {
        use crate::doc::{Dialect, Embeds, embed::Note, parse_with};
        use crate::links::LocalTarget;

        let png = crate::images::tests::png("reserved", 60, 40);
        let dir = png.parent().unwrap().to_owned();
        std::fs::rename(&png, dir.join("pic.png")).unwrap();
        std::fs::create_dir_all(dir.join("sub")).unwrap();
        let other = crate::images::tests::png("reserved-other", 30, 40);
        std::fs::rename(&other, dir.join("sub/pic2.png")).unwrap();
        std::fs::remove_dir_all(other.parent().unwrap()).unwrap();
        let host = dir.join("note.md");
        let embeds = Embeds(
            vec![Note {
                from: host.clone(),
                target: LocalTarget::Wiki("other".into()),
                path: dir.join("sub/other.md"),
                mtime: None,
                text: "![from other](pic2.png)\n".into(),
            }]
            .into(),
        );
        let md = "| a | b |\n|---|---|\n| 1 | 2 |\n\n- item\n\n  ![in a list](pic.png)\n\n\
                  ![[other]]\n\nend\n";
        let doc = parse_with(&md.into(), Dialect::CommonMark, &host, &embeds);
        let cell = Size::new(10, 20);
        let pictures = Pictures::find(
            &doc,
            &host,
            &links::BuiltinResolver,
            Proto::Kitty,
            cell,
            false,
        );
        let params = LayoutParams {
            width: 40,
            max_width: None,
            table_mode: Default::default(),
            code_wrap: true,
            code_labels: false,
            bare: false,
            line_numbers: Default::default(),
            glyphs_gen: 0,
            properties: Default::default(),
            images: Some(crate::layout::ImageFit {
                cell,
                max_rows: 6,
                screen_rows: 10,
            }),
        };
        let theme = Theme::builtin();
        let opts = Options {
            images: Some(&pictures),
            ..Options::default()
        };
        let (out, reserved) = render_reserved(&doc, &theme, params, opts);
        assert!(!out.contains("\x1b_G") && !out.contains('\u{10EEEE}') && !out.contains('▀'));
        let paths: Vec<_> = reserved.iter().map(|r| r.path.clone()).collect();
        assert_eq!(
            paths,
            [dir.join("pic.png"), dir.join("sub/pic2.png")],
            "{reserved:?}"
        );
        let sizes: Vec<_> = reserved.iter().map(|r| (r.size, r.rows.clone())).collect();
        assert_eq!(sizes, [(Size::new(6, 2), 0..2), (Size::new(3, 2), 0..2)]);
        let lines: Vec<&str> = out.lines().collect();
        let width = |l: &str| layout::wrap::text_width(&plain(l));
        for r in &reserved {
            assert!(r.x > 0, "indented by the list and the embed: {r:?}");
            for l in &lines[r.line..r.line + 2] {
                assert_eq!(width(l), usize::from(r.x), "{l:?} for {r:?}");
            }
        }
        assert!(
            lines[reserved[0].line + 2].contains("in a list"),
            "{lines:#?}"
        );
        assert!(lines[..reserved[0].line].iter().any(|l| l.contains('1')));
        // drawn, the same lines; but the image rows, each its row's text then the image's
        let drawn = render(&doc, &theme, params, opts);
        let drawn: Vec<&str> = drawn.lines().collect();
        assert_eq!(drawn.len(), lines.len());
        let image_rows = |r: &Reserved| r.line..r.line + usize::from(r.size.height);
        for (i, (l, d)) in lines.iter().zip(&drawn).enumerate() {
            if !reserved.iter().any(|r| image_rows(r).contains(&i)) {
                assert_eq!(l, d);
            }
        }
        // numbered, the image starts past the numbers
        let numbered = LayoutParams {
            line_numbers: crate::layout::LineNumbers::All,
            ..params
        };
        let (out, at) = render_reserved(&doc, &theme, numbered, opts);
        let lines: Vec<&str> = out.lines().collect();
        assert!(at[0].x > reserved[0].x, "{at:?}");
        assert_eq!(width(lines[at[0].line]), usize::from(at[0].x));
        // a row budget that cuts the first image: its first row alone, and no second
        let opts = Options {
            rows: Some(reserved[0].line + 1),
            ..opts
        };
        let (_, cut) = render_reserved(&doc, &theme, params, opts);
        assert_eq!(cut.len(), 1);
        assert_eq!((cut[0].line, cut[0].rows.clone()), (reserved[0].line, 0..1));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_row_budget_stops_the_output() {
        let text = "one\n\ntwo\n\nthree\n";
        assert_eq!(
            with_image(text, 1, 1, Proto::Kitty, Some(3))
                .lines()
                .count(),
            3
        );
        // a missing image is its link line
        let out = with_image("![gone](nope.png)\n", 1, 1, Proto::Kitty, None);
        assert!(out.contains("nope.png") && !out.contains("\x1b_G"));
    }

    #[test]
    fn code_is_highlighted() {
        let doc = crate::doc::parse("```rust\nlet s = \"hi\";\n```\n");
        let params = LayoutParams {
            width: 40,
            max_width: None,
            table_mode: Default::default(),
            code_wrap: true,
            code_labels: true,
            bare: false,
            line_numbers: Default::default(),
            glyphs_gen: 0,
            properties: Default::default(),
            images: None,
        };
        let theme = Theme::builtin();
        let out = render(&doc, &theme, params, Options::default());
        let string = theme.syntax.iter().find(|(s, _)| s == "string").unwrap().1;
        let Some(Kind::Rgb(r, g, b)) = string.fg.map(Color::kind) else {
            panic!("strings have an rgb color");
        };
        assert!(
            out.contains("48;2;50;48;47m")
                && out.contains(&format!("\x1b[38;2;{r};{g};{b}m\"hi\"\x1b")),
            "{out:?}"
        );
    }

    /// A print names no language, and a file of code prints on the terminal's background,
    /// where a note's code block keeps its own.
    #[test]
    fn a_printed_code_file_has_no_background_and_no_label() {
        let params = LayoutParams {
            width: 40,
            max_width: None,
            table_mode: Default::default(),
            code_wrap: true,
            code_labels: false,
            bare: false,
            line_numbers: Default::default(),
            glyphs_gen: 0,
            properties: Default::default(),
            images: None,
        };
        let theme = Theme::builtin().with_bg(false);
        let block = bg_of(StyleKey::CodeBlock);

        let file = crate::doc::file::code("fn main() {}\n", Some("Rust"));
        let out = render(&file, &theme.without_code_bg(), params, Options::default());
        assert!(!out.contains("Rust") && !out.contains(&block), "{out:?}");
        assert!(!out.contains("\x1b[48") && !out.contains(";48;"), "{out:?}");
        assert!(plain(&out).contains("fn main() {}"), "{out:?}");

        let note = crate::doc::parse("```rust\nfn main() {}\n```\n");
        let out = render(&note, &theme, params, Options::default());
        assert!(!out.contains("rust") && out.contains(&block), "{out:?}");
    }

    /// A printed file of code is bare: its lines start at the edge, or a space past their
    /// numbers, and a wrapped line's continuation at its mark, the width out to the edge.
    #[test]
    fn a_bare_code_file_takes_no_columns_of_its_own() {
        let params = LayoutParams {
            width: 30,
            max_width: None,
            table_mode: Default::default(),
            code_wrap: true,
            code_labels: false,
            bare: true,
            line_numbers: crate::layout::LineNumbers::Code,
            glyphs_gen: 0,
            properties: Default::default(),
            images: None,
        };
        let theme = Theme::builtin().with_bg(false).without_code_bg();
        let long = "x".repeat(60);
        let file = crate::doc::file::code(&format!("fn main() {{}}\n{long}\n"), Some("Rust"));
        let lines = |params| -> Vec<String> {
            let filetype = crate::filetype::FileType::Text { lang: Some("Rust") };
            let out = render(&file, &theme, filetype.params(params), Options::default());
            out.lines().map(plain).collect()
        };
        let mark = &theme.glyphs.wrap_mark;
        let numbered = lines(params);
        assert_eq!(numbered[0], "1 fn main() {}");
        assert_eq!(numbered[1], format!("2 {}", "x".repeat(28)));
        assert_eq!(numbered[2], format!("  {mark}{}", "x".repeat(27)));
        assert_eq!(numbered[3], format!("  {mark}xxxxx"));
        assert_eq!(numbered.len(), 4);
        let off = LayoutParams {
            line_numbers: crate::layout::LineNumbers::Off,
            ..params
        };
        assert_eq!(lines(off)[0], "fn main() {}");
        assert_eq!(lines(off)[1], "x".repeat(30));
        assert_eq!(lines(off)[2], format!("{mark}{}", "x".repeat(29)));
        assert_eq!(lines(off)[3], format!("{mark}x"));
    }

    /// PGR-005: a diff's line whose `\r` its pair hasn't has the cell after its text on the
    /// changed words' tint, its lines wrapped or not; its pair hasn't.
    #[test]
    fn a_changed_line_end_is_printed() {
        let theme = Theme::builtin();
        let text = "--- a/m.rs\n+++ b/m.rs\n@@ -1 +1 @@\n-let x = 1;\r\n+let x = 1;\n";
        let file = crate::doc::file::code(text, Some("Diff"));
        let emph = sgr_of(theme.emph(highlight::Tint::Deleted).bg.unwrap(), 40);
        for code_wrap in [true, false] {
            let params = LayoutParams {
                width: 40,
                max_width: None,
                table_mode: Default::default(),
                code_wrap,
                code_labels: false,
                bare: true,
                line_numbers: crate::layout::LineNumbers::Off,
                glyphs_gen: 0,
                properties: Default::default(),
                images: None,
            };
            let filetype = crate::filetype::FileType::Text { lang: Some("Diff") };
            let out = render(&file, &theme, filetype.params(params), Options::default());
            let lines: Vec<&str> = out.lines().collect();
            let after = |n: usize| lines[n].split_once("1;").unwrap().1.to_owned();
            assert!(after(3).contains(&emph), "wrap {code_wrap}: {:?}", lines[3]);
            assert!(
                !after(4).contains(&emph),
                "wrap {code_wrap}: {:?}",
                lines[4]
            );
        }
    }

    /// LAY-025: a no-break space shows as a space, and the colors after it stay on their
    /// characters, as with any other character of two bytes in its place: in code, a diff's
    /// changed words and line ends, and text in its own colors, wrapped or not.
    #[test]
    fn colors_keep_their_place_after_a_no_break_space() {
        let theme = Theme::builtin();
        let code = "let a = \"x\u{a0}y\"; let b = \"z\u{a0}\u{a0}w\"; // c\u{a0}d\n";
        let diff = "--- a/m.rs\n+++ b/m.rs\n@@ -1,2 +1,2 @@\n-let x = \"a\u{a0}b\";\r\n\
                    -let y = \"a\u{a0}b\" + 1;\n+let x = \"a\u{a0}b\";\n+let y = \"a\u{a0}b\" + 2;\n";
        let colored = "a\u{a0}b \x1b[31mred\u{a0}one\x1b[0m and \x1b[1;32mgreen\x1b[0m\n";
        type Read = fn(&str) -> Doc;
        let docs: [(&str, Read); 4] = [
            (code, |s| crate::doc::file::code(s, Some("Rust"))),
            (code, |s| crate::doc::parse(&format!("```rust\n{s}```\n"))),
            (diff, |s| crate::doc::file::code(s, Some("Diff"))),
            (colored, crate::doc::file::colored),
        ];
        for (text, doc) in docs {
            for (code_wrap, width) in [(true, 80), (true, 24), (false, 80), (false, 24)] {
                let params = LayoutParams {
                    width,
                    max_width: None,
                    table_mode: Default::default(),
                    code_wrap,
                    code_labels: false,
                    bare: false,
                    line_numbers: Default::default(),
                    glyphs_gen: 0,
                    properties: Default::default(),
                    images: None,
                };
                let shown = |s: &str| render(&doc(s), &theme, params, Options::default());
                let out = shown(text);
                let expected = shown(&text.replace('\u{a0}', "é")).replace('é', " ");
                assert_eq!(out, expected, "{text:?}, wrap {code_wrap}, {width} wide");
            }
        }
    }

    /// `md` printed 40 columns wide with `opts`, a line each.
    fn marked(md: &str, opts: Options) -> Vec<String> {
        let params = LayoutParams {
            width: 40,
            max_width: None,
            table_mode: Default::default(),
            code_wrap: true,
            code_labels: true,
            bare: false,
            line_numbers: Default::default(),
            glyphs_gen: 0,
            properties: Default::default(),
            images: None,
        };
        let theme = Theme::builtin().with_bg(false);
        let out = render(&crate::doc::parse(md), &theme, params, opts);
        out.lines().map(str::to_owned).collect()
    }

    /// The SGR parameters of color `c`, as a print writes them: base 30 a foreground, 40 a
    /// background.
    fn sgr_of(c: Color, base: u8) -> String {
        let mut out = Vec::new();
        color(c, base, &mut out);
        String::from_utf8(out)
            .unwrap()
            .trim_start_matches(';')
            .to_owned()
    }

    fn bg_of(key: StyleKey) -> String {
        sgr_of(Theme::builtin().style(key).bg.unwrap(), 40)
    }

    /// A line without its SGR sequences.
    fn plain(line: &str) -> String {
        let mut out = String::new();
        let mut rest = line;
        while let Some(at) = rest.find('\x1b') {
            out.push_str(&rest[..at]);
            rest = rest[at..].split_once('m').map_or("", |(_, r)| r);
        }
        out + rest
    }

    /// `--line`'s rows are marked as the viewer marks where a jump landed, out to the edge: a
    /// code line on its block's background too (FEAT-008).
    #[test]
    fn the_line_asked_for_is_tinted_to_the_edge() {
        let landed = bg_of(StyleKey::Landed);
        let opts = |line| Options {
            align: Some(line),
            ..Options::default()
        };
        let out = marked("one\n\ntwo\n\nthree\n", opts(3));
        assert!(out[2].contains(&landed), "{out:?}");
        assert_eq!(plain(&out[2]).len(), 40, "{:?}", out[2]);
        assert!(out.iter().filter(|l| l.contains(&landed)).count() == 1);

        let out = marked("```rust\nlet a = 1;\nlet b = 2;\n```\n", opts(3));
        let row = out.iter().position(|l| l.contains("let")).unwrap() + 1;
        assert!(!out[row - 1].contains(&landed), "{out:?}");
        // between the margins, where the block's background would be
        let inside = out[row].find("let").unwrap();
        assert!(out[row][..inside].contains(&landed), "{:?}", out[row]);
        assert!(!out[row][..inside].contains(&bg_of(StyleKey::CodeBlock)));
    }

    /// `--match` marks what the search would, the matches on `--line`'s row as the current
    /// one (FEAT-007).
    #[test]
    fn matches_are_marked_and_the_current_line_s_as_current() {
        let re = crate::search::compile("foo").unwrap();
        let (hit, current) = (bg_of(StyleKey::SearchMatch), bg_of(StyleKey::SearchCurrent));
        let out = marked(
            "foo bar\n\nbar [foo](x.md) baz\n\n[link](foo.md)\n",
            Options {
                align: Some(3),
                matches: Some(&re),
                ..Options::default()
            },
        );
        assert!(out[0].contains(&format!("{hit}mfoo")), "{out:?}");
        assert!(out[2].contains(&format!("{current}mfoo")), "{out:?}");
        assert!(!out[2].contains(&hit));
        // a hidden match, in a link's destination, on the link
        let hidden = bg_of(StyleKey::SearchMatchHidden);
        assert!(out[4].contains(&format!("{hidden}mlink")), "{out:?}");
        // what the marks cut stays whole
        assert_eq!(plain(&out[0]), "  foo bar");
    }

    /// `--gutter` draws the viewer's gutter in the left margin, and needs one (FEAT-006).
    #[test]
    fn the_gutter_takes_the_margin_s_first_column() {
        let marks = LineMarks::new("@@ -3 +3 @@\n", "", false);
        let opts = Options {
            gutter: Some(&marks),
            ..Options::default()
        };
        let out = marked("one\n\ntwo\n\nthree\n", opts);
        let theme = Theme::builtin();
        let staged = crate::git::Mark {
            stage: crate::git::Stage::Staged,
            kind: crate::git::Kind::Modified,
        };
        let glyph = &theme.glyphs.gutter[staged.index()];
        assert_eq!(plain(&out[2]), format!("{glyph} two"));
        let fg = theme.style(StyleKey::gutter(staged.index())).fg.unwrap();
        assert!(out[2].contains(&sgr_of(fg, 30)), "{:?}", out[2]);
        assert_eq!(plain(&out[0]), "  one");
        assert_eq!(plain(&out[4]), "  three");
    }

    /// A row with no marks on it prints as [`Painter::row`] paints it, though its pens are looked
    /// up by its spans' looks (PRN-009): on every theme, at widths that cut tables too.
    #[test]
    fn plain_rows_print_as_the_painter_paints_them() {
        let text = "# One *two* `three`\n\nSome *emph*, **strong `code`**, ~~gone~~, [a *link*](x.md), \
            ![pic](p.png) and a note[^1].\n\n> [!tip] Tip\n> quoted `code`\n\n- [x] done\n- 日本語 ⚠️\n\n\
            | a | b `c` | 日本 |\n|---|:-:|--:|\n| 1 | *two* | [l](y.md) |\n| `x` | ⚠️ | 日本語 |\n\
            | e\u{301} | | **b** |\n| long words in a cell | `code` ~~s~~ | 3 |\n\n---\n\n\
            ```rust\nfn main() { let s = \"é\"; } // say\n```\n\n\
            ```diff\n-let a = 1;\n+let a = 2;\n same\n```\n\n[^1]: The note.\n";
        let doc = crate::doc::parse(text);
        let mut striped = 0;
        // Miri takes minutes for them all: every 11th theme from gruvbox-light on, at two widths
        let (skip, step) = if cfg!(miri) { (1, 11) } else { (0, 1) };
        let widths: &[u16] = if cfg!(miri) {
            &[12, 40]
        } else {
            &[12, 25, 40, 100]
        };
        for theme in Theme::builtins().into_iter().skip(skip).step_by(step) {
            let syntax = Arc::new(SyntaxTheme::new(&theme.syntax));
            let highlights = Highlights::compute_all(&doc.code_blocks(), &syntax);
            for &width in widths {
                let params = LayoutParams {
                    width,
                    max_width: None,
                    table_mode: Default::default(),
                    code_wrap: true,
                    code_labels: true,
                    bare: false,
                    line_numbers: Default::default(),
                    glyphs_gen: 0,
                    properties: Default::default(),
                    images: None,
                };
                let layout = layout::layout(&doc, &theme.glyphs, params);
                let painter = Painter {
                    theme: &theme,
                    layout: &layout,
                    highlights: &highlights,
                    lexer: None,
                    code_x: 0,
                    links: &[],
                };
                let mut sgr = Sgr::new();
                let mut reader = layout.reader();
                for r in 0..layout.row_count() {
                    let row = reader.read(r);
                    striped += usize::from(row.row.stripe().is_some());
                    let (mut got, mut want) = (Vec::new(), Vec::new());
                    let overlay = Overlay::default();
                    let line = start_line(&painter, &overlay, &row, &mut got, &mut sgr);
                    end_line(&line, &mut got);
                    let mut line = Line::default();
                    painter.row(&row, &mut |text: &str, style| {
                        line.span(text, Pen::of(style), &mut want, &mut sgr);
                    });
                    end_line(&line, &mut want);
                    let text = String::from_utf8_lossy;
                    assert_eq!(
                        text(&got),
                        text(&want),
                        "{} at {width}, row {r}",
                        theme.name
                    );
                }
            }
        }
        assert!(striped > 0);
    }

    #[test]
    fn short_and_long_pieces_are_copied_whole() {
        let text: Vec<u8> = (0..100).map(|i| b'a' + i % 26).collect();
        for at in [0, 60, 70, 99] {
            for len in 0..=100 - at {
                let mut out = b"x".to_vec();
                put(&text[at..], len, &mut out);
                assert_eq!(out, [b"x", &text[at..at + len]].concat());
            }
        }
        for len in [0, 1, 32, 33, 256, 257, 1000] {
            let mut out = Vec::new();
            put(&BLANKS, len, &mut out);
            assert!(out.len() == len && is_blank(&out), "{len}");
            out.push(b'x');
            assert!(!is_blank(&out));
        }
    }

    /// A long note, with code, laid out and highlighted, ready to paint. Under Miri 700 paragraphs, about
    /// 2,100 rows: still past three batches of [`BATCH`], and it takes minutes for 1,500.
    fn painted(f: impl FnOnce(&Painter, usize)) {
        let mut text = String::new();
        for i in 0..if cfg!(miri) { 700 } else { 1500 } {
            text.push_str(&format!("paragraph {i}, with *some* `code` in it\n\n"));
            if i % 100 == 0 {
                text.push_str("```rust\nfn main() {}\n```\n\n");
            }
        }
        let doc = crate::doc::parse(&text);
        let theme = Theme::builtin();
        let params = LayoutParams {
            width: 30,
            max_width: None,
            table_mode: Default::default(),
            code_wrap: true,
            code_labels: true,
            bare: false,
            line_numbers: crate::layout::LineNumbers::All,
            glyphs_gen: 0,
            properties: Default::default(),
            images: None,
        };
        let layout = layout::layout(&doc, &theme.glyphs, params);
        let syntax = Arc::new(SyntaxTheme::new(&theme.syntax));
        let highlights = Highlights::compute_all(&doc.code_blocks(), &syntax);
        let painter = Painter {
            theme: &theme,
            layout: &layout,
            highlights: &highlights,
            lexer: None,
            code_x: 0,
            links: &[],
        };
        f(&painter, layout.row_count() as usize);
    }

    /// Rows painted on several threads are written as one thread writes them (PRN-01), marks
    /// and all.
    #[test]
    fn rows_painted_on_threads_come_out_in_order() {
        painted(|painter, len| {
            let rows = 7..len;
            assert!(rows.len() > 3 * BATCH);
            let overlay = Overlay {
                landed: Some(painter.layout.row(7 + BATCH as u32).src),
                ..Overlay::default()
            };
            let (mut one, mut sgr) = (Vec::new(), Sgr::new());
            let mut reader = painter.layout.reader();
            for r in rows.clone() {
                let row = reader.read(r as u32);
                let line = start_line(painter, &overlay, &row, &mut one, &mut sgr);
                end_line(&line, &mut one);
            }
            // Miri takes minutes for each: three threads alone, each with batches to wait on
            let threads: &[usize] = if cfg!(miri) { &[3] } else { &[2, 3, 5] };
            for &n in threads {
                let mut out = Vec::new();
                paint_on(painter, &overlay, rows.clone(), n, &mut out).unwrap();
                assert!(out == one, "{n} threads");
            }
        });
    }

    /// A large note is printed in pieces (LAY-015), as it's printed whole; and a pipe closed on it
    /// ends that print too, with pieces still to claim.
    #[test]
    fn a_large_note_is_printed_in_pieces() {
        let mut text = String::new();
        // Miri takes minutes for 6,000 paragraphs; 300 still make eight pieces of the cuts below,
        // though too few for `Pieces::plan` to cut them itself
        for i in 0..if cfg!(miri) { 300 } else { 6000 } {
            text.push_str(&format!("paragraph {i}, *some* `code` in it, "));
            text.push_str(&"and words to wrap ".repeat(5));
            text.push_str("\n\n");
            if i % 50 == 0 {
                text.push_str(&format!("```rust\nfn main() {{ {i} }}\n```\n\n"));
            }
        }
        let doc = crate::doc::parse(&text);
        let theme = Theme::builtin();
        let params = LayoutParams {
            width: 60,
            max_width: None,
            table_mode: Default::default(),
            code_wrap: true,
            code_labels: true,
            bare: false,
            line_numbers: crate::layout::LineNumbers::All,
            glyphs_gen: 0,
            properties: Default::default(),
            images: None,
        };
        let layout = layout::layout(&doc, &theme.glyphs, params);
        let syntax = Arc::new(SyntaxTheme::new(&theme.syntax));
        let highlights = Highlights::compute_all(&doc.code_blocks(), &syntax);
        let painter = Painter {
            theme: &theme,
            layout: &layout,
            highlights: &highlights,
            lexer: None,
            code_x: 0,
            links: &[],
        };
        let mut whole = Vec::new();
        let rows = 0..layout.row_count() as usize;
        paint_on(&painter, &Overlay::default(), rows, 2, &mut whole).unwrap();
        if crate::cores() > 1 && !cfg!(miri) {
            assert!(Pieces::plan(&doc, &theme.glyphs, params, Part::default()).is_some());
        }
        let out = render(&doc, &theme, params, Options::default());
        assert!(out.as_bytes() == whole);

        let cuts: Vec<usize> = (2..doc.blocks.len()).step_by(40).collect();
        for align in [None, Some(doc.line_count() / 2)] {
            let opts = Options {
                align,
                ..Options::default()
            };
            let part = part(&doc, opts, false).unwrap();
            let pieces = Pieces::cut(&doc, &theme.glyphs, params, part, &cuts);
            let err = write_pieces(&doc, &theme, &pieces, params, opts, &mut Closed).unwrap_err();
            assert_eq!(err.kind(), io::ErrorKind::BrokenPipe);
        }
    }

    /// What a pipe nobody reads any more is to its writer.
    struct Closed;

    impl Write for Closed {
        fn write(&mut self, _: &[u8]) -> io::Result<usize> {
            Err(io::ErrorKind::BrokenPipe.into())
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    /// A pipe closed while rows are painted (fzf moving on) ends the print, threads and all.
    #[test]
    fn a_closed_pipe_stops_the_painting_threads() {
        painted(|painter, len| {
            let err = paint_on(painter, &Overlay::default(), 0..len, 3, &mut Closed).unwrap_err();
            assert_eq!(err.kind(), io::ErrorKind::BrokenPipe);
        });
    }
}
