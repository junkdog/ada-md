//! `--print`, and output to a pipe (ADR-15): the same [`Layout`], written
//! as SGR-styled text, so ada can stand in for glow in pipes and fzf preview panes.

use std::io::{self, Write};
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::{Arc, mpsc};
use std::{panic, thread};

use crate::geom::Size;
use crate::style::{Color, Kind, Modifier, Style};
use image::DynamicImage;
use regex::Regex;
use unicode_width::UnicodeWidthChar;

use crate::app;
use crate::doc::{Doc, LineRange, LinkId};
use crate::git::LineMarks;
use crate::highlight::{self, Highlights, SyntaxTheme, Words};
use crate::images::{self, Probe, Proto};
use crate::kitty;
use crate::layout::{self, ImageSlot, Layout, LayoutParams, Measure, Row, RowKind};
use crate::links::{self, LocalTarget, Resolved, Resolver, Target};
use crate::pixels::{self, HalfBlock};
use crate::search::{Projection, SearchMap};
use crate::theme::{StyleKey, Theme};
use crate::ui::Painter;

pub mod follow;
pub mod stream;

/// How to print, besides the layout.
#[derive(Clone, Copy, Debug, Default)]
pub struct Options<'a> {
    /// Shift the output so that the row rendering this source line is output line `align`. A
    /// pager or fzf preview that scrolls by source line, as it would for `bat`, then lands on
    /// the right row, which is marked as the viewer marks where a jump landed (FEAT-008).
    pub align: Option<u32>,
    /// The most rows to write, after the ones `align` drops.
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
                let (LocalTarget::Path(name) | LocalTarget::Wiki(name)) = &target;
                if !links::is_image(Path::new(name)) {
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
    let lay_out = || {
        let mut measure = Measure::new(doc, &theme.glyphs);
        for (id, file) in opts.images.map_or(&[][..], |p| &p.files).iter().enumerate() {
            measure.set_image(id as LinkId, file.as_ref().map(|f| f.1));
        }
        // matches are projected through the search segments, which only they need
        match opts.matches {
            Some(_) => layout::layout_measured(doc, &measure, &theme.glyphs, params),
            None => layout::layout_print(doc, &measure, &theme.glyphs, params),
        }
    };
    // only what shows: front matter shown as rows needs no YAML highlight, nor its thread (PRN-006)
    let blocks = doc.shown_code(|p| params.properties.as_written(p));
    // the code is highlighted while the rest is laid out; the theme's rules are built only then
    // (PRN-007: selector parsing and sorting, 24% of a small note's print)
    let (layout, highlights) = if blocks.iter().any(|&b| highlight::key(b).is_some()) {
        let syntax = Arc::new(SyntaxTheme::new(&theme.syntax));
        thread::scope(|s| {
            let highlights = s.spawn(|| Highlights::compute_all(&blocks, &syntax));
            let layout = lay_out();
            let highlights = highlights
                .join()
                .unwrap_or_else(|e| panic::resume_unwind(e));
            (layout, highlights)
        })
    } else {
        (lay_out(), Highlights::default())
    };
    let (skip, pad) = opts.align.map_or((0, 0), |line| alignment(&layout, line));
    let painter = Painter {
        theme,
        layout: &layout,
        highlights: &highlights,
        code_x: 0,
        links: &[],
    };
    let overlay = Overlay::new(doc, &layout, theme, opts);
    let end = skip
        .saturating_add(opts.rows.unwrap_or(usize::MAX))
        .min(layout.rows.len());
    let painters = crate::cores().min(end.saturating_sub(skip) / BATCH);
    if painters > 1 && opts.images.is_none() {
        w.write_all("\n".repeat(pad).as_bytes())?;
        return paint_on(&painter, &overlay, skip..end, painters, w);
    }
    let mut out = Vec::with_capacity(PIECE * 2);
    out.resize(pad, b'\n');
    let mut sgr = Sgr::new();
    let mut image: Option<(u32, Drawn)> = None;
    let rows = layout.rows.iter().enumerate().skip(skip);
    for (r, row) in rows.take(opts.rows.unwrap_or(usize::MAX)) {
        let mut line = start_line(&painter, &overlay, r, row, &mut out, &mut sgr);
        if let (RowKind::Image { slot }, Some(pictures)) = (row.kind, opts.images)
            && let Some(at) = layout.images.get(slot as usize)
        {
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
        end_line(&line, &mut out);
        if out.len() >= PIECE {
            w.write_all(&out)?;
            out.clear();
        }
    }
    w.write_all(&out)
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
                    for b in (i..batches).step_by(n) {
                        let from = rows.start + b * BATCH;
                        let mut out = Vec::with_capacity(PIECE * 2);
                        for r in from..(from + BATCH).min(rows.end) {
                            let row = &painter.layout.rows[r];
                            let line = start_line(painter, overlay, r, row, &mut out, &mut sgr);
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

/// Row `r` of the painter's layout, numbered and marked, as the start of an output line.
fn start_line(
    painter: &Painter,
    overlay: &Overlay,
    r: usize,
    row: &Row,
    out: &mut Vec<u8>,
    sgr: &mut Sgr,
) -> Line {
    let mut line = Line::default();
    let mut emit = |text: &str, style| {
        line.span(text, Pen::of(style), out, sgr);
    };
    painter.number(r as u32, &mut emit);
    overlay.row(painter, r as u32, row, &mut emit);
    line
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

impl<'a> Overlay<'a> {
    fn new(doc: &Doc, layout: &Layout, theme: &Theme, opts: Options<'a>) -> Self {
        let landed = opts
            .align
            .and_then(|line| layout.row_for_line(line))
            .and_then(|r| layout.rows.get(r as usize))
            .map(|row| row.src)
            .filter(|&src| src != LineRange::NONE);
        let matches = opts.matches.map_or_else(Projection::default, |re| {
            let map = SearchMap::build(doc, &theme.glyphs);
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

    /// Row `r`'s styled pieces from `painter`, with the marks on it patched over them: the
    /// landed tint on the page's background (and a code line's block's), out to the edge, then
    /// matches, then the gutter's glyph in place of the margin's first column.
    fn row(&self, painter: &Painter, r: u32, row: &Row, emit: &mut impl FnMut(&str, Style)) {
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
                let cols = match (cells.window, row.kind) {
                    (Some(start), RowKind::Code { block, .. } | RowKind::Diagram { block, .. }) => {
                        let info = layout.code.get(block as usize).copied().unwrap_or_default();
                        let end = start + info.window;
                        cells.cols.start.clamp(start, end)..cells.cols.end.clamp(start, end)
                    }
                    _ => cells.cols.clone(),
                };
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
            .map(|(glyph, key)| (glyph.as_str(), theme.style(key)));
        if tint.is_none() && patches.is_empty() && glyph.is_none() {
            return painter.row(row, emit);
        }
        // each character's style, patched, in runs of the same
        let mut x = 0u16;
        let mut run = String::new();
        let mut run_style = Style::default();
        let flush = |run: &mut String, style: Style, emit: &mut dyn FnMut(&str, Style)| {
            if !run.is_empty() {
                emit(run, style);
                run.clear();
            }
        };
        painter.row(row, &mut |text, style| {
            for c in text.chars() {
                let w = c.width().unwrap_or(0) as u16;
                // a zero-width character joins the one before it
                let at = if w == 0 { x.saturating_sub(1) } else { x };
                let mut s = style;
                if let Some(tint) = tint
                    && (s.bg.is_none_or(|bg| bg == Color::RESET) || s.bg == block)
                {
                    s.bg = Some(tint);
                }
                for (cols, patch) in &patches {
                    if cols.contains(&at) {
                        s = s.patch(*patch);
                    }
                }
                if let (0, 1, Some((glyph, gs))) = (x, w, glyph) {
                    flush(&mut run, run_style, emit);
                    emit(glyph, s.patch(gs));
                    x = 1;
                    continue;
                }
                if s != run_style {
                    flush(&mut run, run_style, emit);
                    run_style = s;
                }
                run.push(c);
                x += w;
            }
        });
        flush(&mut run, run_style, emit);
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
    /// Why not, shown on its first row.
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
                    Err(why) => Drawn::Failed(why),
                }
            }
            _ => match pixels::decode_to(path, |_| (u32::from(cols), 2 * u32::from(rows))) {
                Ok(image) => Drawn::Halfblocks { image, cols, rows },
                Err(why) => Drawn::Failed(why),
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
        let blank =
            text.bytes().all(|b| b == b' ') && !style.modifier().intersects(VISIBLE_ON_BLANK);
        if blank && style.bg().is_none() {
            self.spaces += text.len();
            return;
        }
        if self.spaces > 0 {
            // with this span's style, if that draws them
            let fits = style.bg().is_none() && !style.modifier().intersects(VISIBLE_ON_BLANK);
            self.blank(if fits { style } else { Pen::default() }, out, sgr);
            out.resize(out.len() + self.spaces, b' ');
            self.spaces = 0;
        }
        if blank {
            self.blank(style, out, sgr);
        } else {
            self.set(style, out, sgr);
        }
        out.extend_from_slice(text.as_bytes());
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

/// Pen changes already written, keyed by the pens on either side (PRN-005): a theme has a few
/// colors, and striped rows, borders and code spans switch between the same pens cell by cell,
/// so most changes are a lookup and one fixed-size copy. Direct-mapped; a miss writes the change
/// and takes the slot.
struct Sgr {
    slots: Box<[Slot]>,
    /// The reset form of a change, beside the diff.
    scratch: Vec<u8>,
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
const SLOTS: usize = 64;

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
        }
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

/// Rows to drop from the top, and blank lines to add, so that the first row rendering `line`
/// becomes output line `line`.
fn alignment(layout: &Layout, line: u32) -> (usize, usize) {
    let Some(row) = layout.row_for_line(line) else {
        return (0, 0);
    };
    let (row, target) = (row as usize, line.saturating_sub(1) as usize);
    (row.saturating_sub(target), target.saturating_sub(row))
}

/// Get ready to print a whole file, before any other thread starts. glibc fixes how many malloc
/// arenas there are when a thread first allocates, and the threads that highlight and paint
/// need one each: on one, XL's 231 blocks took 1.7× the CPU, and M's layout and highlighting
/// side by side 1.2× (PRN-01; ADR-27 amended).
pub fn start() {
    // the main thread, the one waiting on the highlighting, then one a core
    app::arenas(crate::cores() + 2);
}

/// `--color-only` (X-174): `text`'s lines, each in `lang`'s colors and a diff's tints and changed
/// words (FEAT-023), one line
/// out for each line in: no layout, no margin, no padding rows, nothing past a line's text, as
/// git's `interactive.diffFilter` wants it (`git add -p` pairs the lines up). Tabs expand as the
/// highlighter reads them. Written to stdout, a closed pipe the end of it.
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
    let base = theme.style(StyleKey::CodeText);
    let palette = spans.as_ref().map_or(&[][..], |s| s.palette());
    let (mut out, mut sgr) = (Vec::new(), Sgr::new());
    for (n, line) in crate::doc::code_lines(text).enumerate() {
        let n = n as u32;
        let line = layout::expand_tabs(line);
        let runs = spans.as_ref().map_or(&[][..], |s| s.line(n));
        let tint = spans.as_ref().and_then(|s| s.tint(n));
        let words = spans.as_ref().map_or(Words::default(), |s| s.words(n));
        let base = tint.map_or(base, |t| base.patch(theme.tint(t)));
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
    let mut stdout = io::stdout().lock();
    match write(doc, theme, params, opts, &mut stdout).and_then(|()| stdout.flush()) {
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
        // and IHDR, in base64) says 360×72
        let out = with_image("![big](pic.png)\n", 2000, 400, Proto::Kitty, None);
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
        let re = Regex::new("foo").unwrap();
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

    /// A long note, with code, laid out and highlighted, ready to paint.
    fn painted(f: impl FnOnce(&Painter, usize)) {
        let mut text = String::new();
        for i in 0..1500 {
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
            code_x: 0,
            links: &[],
        };
        f(&painter, layout.rows.len());
    }

    /// Rows painted on several threads are written as one thread writes them (PRN-01), marks
    /// and all.
    #[test]
    fn rows_painted_on_threads_come_out_in_order() {
        painted(|painter, len| {
            let rows = 7..len;
            assert!(rows.len() > 3 * BATCH);
            let overlay = Overlay {
                landed: Some(painter.layout.rows[7 + BATCH].src),
                ..Overlay::default()
            };
            let (mut one, mut sgr) = (Vec::new(), Sgr::new());
            for r in rows.clone() {
                let row = &painter.layout.rows[r];
                let line = start_line(painter, &overlay, r, row, &mut one, &mut sgr);
                end_line(&line, &mut one);
            }
            for n in [2, 3, 5] {
                let mut out = Vec::new();
                paint_on(painter, &overlay, rows.clone(), n, &mut out).unwrap();
                assert!(out == one, "{n} threads");
            }
        });
    }

    /// A pipe closed while rows are painted (fzf moving on) ends the print, threads and all.
    #[test]
    fn a_closed_pipe_stops_the_painting_threads() {
        struct Closed;
        impl Write for Closed {
            fn write(&mut self, _: &[u8]) -> io::Result<usize> {
                Err(io::ErrorKind::BrokenPipe.into())
            }
            fn flush(&mut self) -> io::Result<()> {
                Ok(())
            }
        }
        painted(|painter, len| {
            let err = paint_on(painter, &Overlay::default(), 0..len, 3, &mut Closed).unwrap_err();
            assert_eq!(err.kind(), io::ErrorKind::BrokenPipe);
        });
    }
}
