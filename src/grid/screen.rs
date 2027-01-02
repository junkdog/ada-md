//! Frames to the terminal. The diff against the last frame follows ratatui's `BufferDiff`, wide
//! graphemes and images included; the encoder writes each changed cell's cursor move, one SGR
//! sequence for what changed of its style, and its symbol, straight into one buffer. A list that
//! scrolled moves its rows in the terminal first, so only the rows that came in are drawn. Each
//! frame is one write and one synchronized update.

use std::io::{self, Write};
use std::ops::Range;

use crate::geom::{Rect, Size};
use crate::style::{Color, Kind, Modifier};

use super::{COVERED, Cell, Cover, Grid, LONG};
use crate::kitty::{self, PLACEHOLDER as KITTY_PLACEHOLDER};

/// Styles that show on a blank cell: a blank with none of them shows only its background.
const VISIBLE_ON_BLANK: u16 = Modifier::REVERSED
    .union(Modifier::UNDERLINED)
    .union(Modifier::SLOW_BLINK)
    .union(Modifier::RAPID_BLINK)
    .union(Modifier::CROSSED_OUT)
    .bits();

/// The pen's style when a frame starts and after SGR 0: no modifier, the default colors.
const PLAIN: (u16, u32, u32) = (0, Color::RESET.bits(), Color::RESET.bits());

/// Synchronized output (DEC mode 2026): the terminal shows nothing of a frame until its end, so a
/// frame is never seen half drawn. Terminals without the mode ignore it.
const BEGIN_SYNC: &[u8] = b"\x1b[?2026h";
const END_SYNC: &[u8] = b"\x1b[?2026l";
/// Hidden after every frame that changes something, as ratatui does after every frame, and by
/// a screen's first; `b2 flood` counts frames by it.
const HIDE_CURSOR: &[u8] = b"\x1b[?25l";

/// What the terminal does with a sixel or iTerm2 image's pixels when the rows they're in move within a
/// scroll region. Kitty's placeholders are text, and always move.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Carry {
    /// They may stay behind: rows don't move while such an image shows, and a changed row of a sixel
    /// image has the whole image written again.
    #[default]
    No,
    /// They move with the rows.
    Yes,
    /// They move, but an image pushed past the region's bottom is lost whole (foot): rows don't move
    /// down then.
    Inside,
}

impl Carry {
    pub const ALL: [Carry; 3] = [Carry::No, Carry::Yes, Carry::Inside];

    pub fn name(self) -> &'static str {
        match self {
            Carry::No => "no",
            Carry::Yes => "yes",
            Carry::Inside => "inside",
        }
    }

    pub fn parse(name: &str) -> Option<Carry> {
        Carry::ALL.into_iter().find(|c| c.name() == name)
    }
}

/// The terminal, as the frames written to it left it.
pub struct Screen<W: Write> {
    out: W,
    /// What the terminal shows.
    last: Grid,
    next: Grid,
    bytes: Vec<u8>,
    /// The size changed: the next frame clears the terminal first.
    clear: bool,
    /// A frame written has hidden the cursor. Nothing else shows it while the screen lives: the
    /// editor's return makes a new one.
    hidden: bool,
    carry: Carry,
}

impl<W: Write> Screen<W> {
    /// A screen of `size` over a blank terminal, such as a new alternate screen.
    pub fn new(out: W, size: Size) -> Screen<W> {
        let area = Rect::new(0, 0, size.width, size.height);
        Screen {
            out,
            last: Grid::empty(area),
            next: Grid::empty(area),
            bytes: Vec::new(),
            clear: false,
            hidden: false,
            carry: Carry::No,
        }
    }

    /// What the terminal does with images' pixels in the rows a scroll moves, once it's known.
    pub fn set_carry(&mut self, carry: Carry) {
        self.carry = carry;
    }

    pub fn size(&self) -> Size {
        self.last.area.as_size()
    }

    /// What the terminal shows, as the frames written so far left it.
    pub fn shown(&self) -> &Grid {
        &self.last
    }

    /// A new size: the next frame clears the terminal and draws every cell, in one synchronized
    /// update, so the terminal never shows the cleared screen.
    pub fn resize(&mut self, size: Size) {
        let area = Rect::new(0, 0, size.width, size.height);
        self.last.resize(area);
        self.next.resize(area);
        self.clear = true;
    }

    /// Paint a frame on a blank grid and write what differs from the last one, in one write and
    /// one synchronized update. A frame that changes nothing writes nothing once the cursor is
    /// hidden (TRM-01: each highlight result for a block off screen cost a write and a syscall).
    pub fn draw(&mut self, paint: impl FnOnce(&mut Grid)) -> io::Result<()> {
        self.next.reset();
        paint(&mut self.next);
        self.bytes.clear();
        self.bytes.extend_from_slice(BEGIN_SYNC);
        if std::mem::take(&mut self.clear) {
            self.bytes.extend_from_slice(b"\x1b[2J");
        }
        if let Some(scroll) = Scroll::between(&self.last, &self.next, self.carry) {
            scroll.encode(self.last.area.bottom(), &mut self.bytes);
            self.last.scroll_rows(scroll.rows, scroll.by);
        }
        encode(&self.last, &self.next, self.carry, &mut self.bytes);
        let changed = self.bytes.len() > BEGIN_SYNC.len();
        if !changed && self.hidden {
            std::mem::swap(&mut self.last, &mut self.next);
            return Ok(());
        }
        self.bytes.extend_from_slice(HIDE_CURSOR);
        // a frame that changes nothing needs no update around it
        let frame = if changed {
            self.bytes.extend_from_slice(END_SYNC);
            &self.bytes[..]
        } else {
            &self.bytes[BEGIN_SYNC.len()..]
        };
        self.out.write_all(frame)?;
        self.out.flush()?;
        self.hidden = true;
        std::mem::swap(&mut self.last, &mut self.next);
        Ok(())
    }

    /// Write the top `rows` rows of what the terminal shows as lines from the cursor, once ada
    /// has left the alternate screen, so that they stay on the screen and in the scrollback after
    /// it quits.
    pub fn keep(&mut self, rows: u16) -> io::Result<()> {
        self.bytes.clear();
        keep(&self.last, rows, &mut self.bytes);
        self.out.write_all(&self.bytes)?;
        self.out.flush()
    }
}

/// Rows of `grid` as lines from the cursor, which is where the shell's next line would go, so
/// nothing about where they land is known. Each line is its cells left to right, with the style
/// reset before the newline so that a scroll brings in a default blank row. Kitty images' cells
/// are text like the rest, without the transmission the first cell may carry (the image goes to
/// the terminal before, again: a transmission in shared memory can't be read twice). Other images' cells go as
/// blanks on their background; then, from the saved cursor below the last line, each image's
/// rows are drawn up and across from their first cell.
fn keep(grid: &Grid, rows: u16, out: &mut Vec<u8>) {
    let w = usize::from(grid.area.width);
    let rows = rows.min(grid.area.height);
    let mut pen = Pen::new(grid.area);
    for y in 0..usize::from(rows) {
        let mut x = 0;
        while x < w {
            let i = y * w + x;
            let c = &grid.cells[i];
            // a kitty image's cells are text, which takes its id from the foreground color
            let placeholder = c.forced() && grid.symbol_at(i).contains(KITTY_PLACEHOLDER);
            if c.is_image() && !placeholder {
                pen.set((0, pen.fg, c.bg), out);
                out.push(b' ');
                x += 1;
                continue;
            }
            pen.set(pen.wants(c), out);
            match grid.symbol_at(i) {
                s if placeholder && s.starts_with("\x1b_G") => {
                    let at = s.find(KITTY_PLACEHOLDER).unwrap_or(0);
                    out.extend_from_slice(&s.as_bytes()[at..]);
                }
                _ => symbol(grid, i, out),
            }
            let width = usize::from(c.width()).max(1);
            x += width;
            // terminals disagree on how wide some graphemes are: the next cell goes where the
            // grid has it
            if width > 1 && x < w {
                out.extend_from_slice(b"\x1b[");
                number(out, x as u16 + 1);
                out.push(b'G');
            }
        }
        pen.set(PLAIN, out);
        out.extend_from_slice(b"\r\n");
    }
    if grid.covers.iter().all(|c| c.area.top() >= rows) {
        return;
    }
    out.extend_from_slice(b"\x1b7");
    let to = |i: usize, out: &mut Vec<u8>| {
        let (x, y) = (i % w, i / w);
        out.extend_from_slice(b"\x1b8\x1b[");
        number(out, rows - y as u16);
        out.push(b'A');
        if x > 0 {
            out.extend_from_slice(b"\x1b[");
            number(out, x as u16 + 1);
            out.push(b'G');
        }
    };
    for cover in &grid.covers {
        for strip in cover.strips(cover.area.top()..cover.area.bottom().min(rows)) {
            let first = cover.cells(grid, strip.start).start;
            to(first, out);
            // the restored cursor's style is the default
            (pen.modifier, pen.fg, pen.bg) = PLAIN;
            pen.set((0, pen.fg, grid.cells[first].bg), out);
            cover.draw(strip.clone(), out);
            // the image erased its area: what was drawn over parts of it goes over it again, from
            // the restored cursor's style, the default
            for y in strip {
                // each row from the restored cursor, in its style, the default; then across it
                let mut at = None;
                let cells = cover.cells(grid, y);
                let mut k = cells.start;
                while k < cells.end {
                    let c = &grid.cells[k];
                    let width = usize::from(c.width()).max(1);
                    if !c.skip() {
                        match at {
                            None => {
                                to(k, out);
                                (pen.modifier, pen.fg, pen.bg) = PLAIN;
                            }
                            Some(at) if at != k => {
                                out.extend_from_slice(b"\x1b[");
                                number(out, (k % w) as u16 + 1);
                                out.push(b'G');
                            }
                            Some(_) => {}
                        }
                        pen.set(pen.wants(c), out);
                        symbol(grid, k, out);
                        // after a wide grapheme, the next cell goes where the grid has it
                        at = Some(if width == 1 { k + 1 } else { usize::MAX });
                    }
                    k += width;
                }
            }
        }
    }
    // an image's escape sequence may leave a style set, which the restore resets
    out.extend_from_slice(b"\x1b8");
}

impl Cover {
    /// The cells of `grid` the image covers on row `y`.
    fn cells(&self, grid: &Grid, y: u16) -> Range<usize> {
        let i = grid.index(self.area.x, y);
        i..i + usize::from(self.area.width)
    }

    /// The grid's rows `rows` as the runs that one escape sequence each draws: a sixel image's
    /// together, iTerm2's one by one.
    fn strips(&self, rows: Range<u16>) -> impl Iterator<Item = Range<u16>> + use<> {
        let most = if self.image.joins() {
            rows.len().max(1)
        } else {
            1
        };
        let end = rows.end;
        rows.step_by(most).map(move |y| y..end.min(y + most as u16))
    }

    /// Draw the image over the grid's rows `rows`, from the cursor on their first cell.
    fn draw(&self, rows: Range<u16>, out: &mut Vec<u8>) {
        let at = |y: u16| self.row + (y - self.area.y);
        self.image
            .draw(at(rows.start)..at(rows.end), self.area.width, out);
    }
}

/// Rows the terminal moves before a frame is drawn: `rows` up by `by` rows, or down when it's
/// negative.
struct Scroll {
    rows: Range<u16>,
    by: i32,
}

impl Scroll {
    /// The move that lets `next` keep the most of `last`'s rows, when the painter marked the same
    /// rows of both as one list from different rows, and more of them match moved than in place.
    /// Rows at either end that don't match moved, such as a table's sticky header, stay out.
    ///
    /// Sixel and iTerm2 images hold it back by what the terminal does with them (`carry`), and
    /// anywhere when one is on both sides of the region's edge, which no terminal was tried with.
    fn between(last: &Grid, next: &Grid, carry: Carry) -> Option<Scroll> {
        let ((top, bottom, from), (t, b, to)) = (last.scrolled?, next.scrolled?);
        if (top, bottom) != (t, b) || last.area != next.area {
            return None;
        }
        if carry == Carry::No && !(last.covers.is_empty() && next.covers.is_empty()) {
            return None;
        }
        let by = i64::from(to) - i64::from(from);
        if by == 0 || by.unsigned_abs() >= u64::from(bottom - top) {
            return None;
        }
        let by = by as i32;
        let moved = |y: u16| same_row(next, y, last, (i32::from(y) + by) as u16);
        // the rows of `next` whose row in `last` is in the region, trimmed to those that match
        let (mut lo, mut hi) = (top + (-by).max(0) as u16, bottom - by.max(0) as u16);
        while lo < hi && !moved(lo) {
            lo += 1;
        }
        while hi > lo && !moved(hi - 1) {
            hi -= 1;
        }
        let rows = (i32::from(lo) + by.min(0)) as u16..(i32::from(hi) + by.max(0)) as u16;
        // an image across the region's edge, or one foot would lose
        let held = |c: &Cover| {
            let (top, bottom) = (c.area.top(), c.area.bottom());
            let meets = top < rows.end && bottom > rows.start;
            let inside = top >= rows.start && bottom <= rows.end;
            let pushed = i32::from(bottom) - by > i32::from(rows.end);
            meets && (!inside || carry == Carry::Inside && pushed)
        };
        if last.covers.iter().any(held) {
            return None;
        }
        let kept = (lo..hi).filter(|&y| moved(y)).count();
        let in_place = rows.clone().filter(|&y| same_row(next, y, last, y)).count();
        (kept > in_place).then_some(Scroll { rows, by })
    }

    /// Set the margins to the rows unless they end at the screen's, then delete or insert lines
    /// from the first row, and reset the margins. `DECSTBM`, `DL` and `IL` are VT100 and VT102,
    /// unlike `SU` and `SD`, which the Linux console lacks. The style is the default when a frame
    /// starts, so the blank rows come in on the default background, with bce or without. Not on
    /// the theme's: kitty fills the lines a move brings in with default cells, though it erases
    /// with the current background (TRM-03).
    fn encode(&self, screen_bottom: u16, out: &mut Vec<u8>) {
        let margins = self.rows.end < screen_bottom;
        if margins {
            out.extend_from_slice(b"\x1b[");
            number(out, self.rows.start + 1);
            out.push(b';');
            number(out, self.rows.end);
            out.push(b'r');
        }
        out.extend_from_slice(b"\x1b[");
        number(out, self.rows.start + 1);
        out.extend_from_slice(b"H\x1b[");
        let n = self.by.unsigned_abs() as u16;
        if n > 1 {
            number(out, n);
        }
        out.push(if self.by > 0 { b'M' } else { b'L' });
        if margins {
            out.extend_from_slice(b"\x1b[r");
        }
    }
}

/// Whether cell `i` is the same in both grids.
fn same(a: &Grid, b: &Grid, i: usize) -> bool {
    same_cell(a, i, b, i)
}

/// Whether cell `i` of `a` is the same as cell `j` of `b`.
fn same_cell(a: &Grid, i: usize, b: &Grid, j: usize) -> bool {
    let (x, y) = (&a.cells[i], &b.cells[j]);
    if x.bits() == y.bits() && x.len != LONG {
        return true;
    }
    let style = |c: &Cell| (c.meta, c.modifier, c.fg, c.bg);
    x.len == LONG && y.len == LONG && style(x) == style(y) && a.symbol_at(i) == b.symbol_at(j)
}

/// Whether row `ya` of `a` is the same as row `yb` of `b`, grids of one width.
fn same_row(a: &Grid, ya: u16, b: &Grid, yb: u16) -> bool {
    let w = usize::from(a.area.width);
    let i = usize::from(ya - a.area.y) * w;
    let j = usize::from(yb - b.area.y) * w;
    let (x, y) = (&a.cells[i..i + w], &b.cells[j..j + w]);
    // most rows have no long symbol, and compare as plain bytes
    if a.plain(usize::from(ya - a.area.y)) {
        return bytes(x) == bytes(y);
    }
    if alike(x, y, |x, y| (x.bits() == y.bits()) & (x.len != LONG)) == w {
        return true;
    }
    (0..w).all(|k| same_cell(a, i + k, b, j + k))
}

/// The cells as their bytes, which compare in a few wide loads.
fn bytes(cells: &[Cell]) -> &[u8] {
    // SAFETY: a `Cell` is `repr(C)` integers with no padding, 16 bytes, so every byte of the
    // slice is initialized, and `u8` has no alignment to meet.
    unsafe { std::slice::from_raw_parts(cells.as_ptr().cast(), size_of_val(cells)) }
}

/// The first cell of `next` from `i` up to `len` that changed or doesn't take one column alone,
/// or `len`. A row of `next` with nothing but narrow, short symbols compares as plain bytes: a
/// cell of `last` that is any other kind can't equal one of them (TRM-04).
fn unchanged(next: &Grid, last: &Grid, mut i: usize, len: usize) -> usize {
    let w = usize::from(next.area.width);
    while i < len {
        let y = i / w;
        let end = ((y + 1) * w).min(len);
        let (x, p) = (&next.cells[i..end], &last.cells[i..end]);
        let n = if !next.plain(y) {
            alike(x, p, |c, p| {
                (c.bits() == p.bits()) & (c.meta == 1) & (c.len != LONG)
            })
        } else if bytes(x) == bytes(p) {
            x.len()
        } else {
            alike(x, p, |c, p| c.bits() == p.bits())
        };
        i += n;
        if n < x.len() {
            break;
        }
    }
    i
}

/// How many cells from the start of `a` and `b` are alike by `alike`, eight at a time while they
/// all are, so that the comparisons don't branch on every cell.
fn alike(a: &[Cell], b: &[Cell], alike: impl Fn(&Cell, &Cell) -> bool) -> usize {
    let mut n = 0;
    for (x, y) in a.as_chunks::<8>().0.iter().zip(b.as_chunks::<8>().0) {
        if !x.iter().zip(y).fold(true, |all, (x, y)| all & alike(x, y)) {
            break;
        }
        n += 8;
    }
    n + a[n..]
        .iter()
        .zip(&b[n..])
        .take_while(|(x, y)| alike(x, y))
        .count()
}

/// Whether a cell shows nothing but its background: a narrow space with no style that marks a
/// blank. Its foreground and other modifiers don't show, so the encoder needn't send them.
fn blank(c: &Cell) -> bool {
    c.len == 1 && c.sym[0] == b' ' && c.meta == 1 && c.modifier & VISIBLE_ON_BLANK == 0
}

/// Where the row's run of blank cells on one background starts, and the background, which an
/// erase to the end of the line can draw: terminals erase with the current background (bce),
/// so a theme's background erases as the default does (TRM-02).
fn blank_tail(grid: &Grid, row: std::ops::Range<usize>) -> (usize, u32) {
    let cells = &grid.cells[row.clone()];
    let bg = cells.last().map_or(PLAIN.2, |c| c.bg);
    let blanks = cells
        .iter()
        .rev()
        .take_while(|c| blank(c) && c.bg == bg)
        .count();
    (row.end - blanks, bg)
}

/// How many cells from `i` up to `end` an erase on background `bg` can draw: blanks of `next`
/// on it, over narrow cells of `last`, changed or not.
fn blanks(next: &Grid, last: &Grid, i: usize, end: usize, bg: u32) -> usize {
    next.cells[i..end]
        .iter()
        .zip(&last.cells[i..end])
        .take_while(|(c, p)| blank(c) && c.bg == bg && p.width() <= 1)
        .count()
}

/// The cells of `next` that differ from `last`, as ratatui's `BufferDiff` picks them, encoded, then
/// the rows of its images that did.
fn encode(last: &Grid, next: &Grid, carry: Carry, out: &mut Vec<u8>) {
    let mut pen = Pen::new(next.area);
    let len = next.cells.len().min(last.cells.len());
    let w = usize::from(next.area.width).max(1);
    let mut tail = (usize::MAX, 0, 0);
    let mut i = 0;
    while i < len {
        // the cells that didn't change and take one column, most of them, in one sweep
        i = unchanged(next, last, i, len);
        if i == len {
            break;
        }
        let cur = &next.cells[i];
        let at = i;
        i += 1;
        if cur.skip() {
            continue;
        }
        let width = usize::from(cur.width());
        if cur.forced() {
            i += width.saturating_sub(1);
            if !same(next, last, at) {
                pen.cell(next, at, out);
            }
            continue;
        }
        if same(next, last, at) {
            i += width.saturating_sub(1);
            continue;
        }
        // The rest of the row is blank: erase it in one go, if more than this cell changed.
        let row = at / w;
        if tail.0 != row {
            let (start, bg) = blank_tail(next, row * w..(row + 1) * w);
            tail = (row, start, bg);
        }
        let end = ((row + 1) * w).min(len);
        if at >= tail.1 && (at + 1..end).any(|k| !same(next, last, k)) {
            pen.erase_line(at, tail.2, out);
            i = end;
            continue;
        }
        // A grapheme written over part of a wide one, a narrow one over its first column or a
        // wide one over either, leaves the columns the wide one covered past it to the
        // terminal, which erases them by its own rules (tmux and alacritty to a default blank,
        // others with the pen, F-04): redraw those after it, even where the grid's cell is the
        // same, as a blank a wide grapheme covered is the same as any other. Each one redrawn
        // may be written over part of another.
        let reach = |k: usize, w: usize| {
            (k..(k + w).min(len))
                .map(|k| k + usize::from(last.cells[k].width()).max(1))
                .fold(k + w, usize::max)
                .min(len)
        };
        let span = (at + width.max(1)).min(len);
        let covered = reach(at, width.max(1));
        let trailing = (covered > span).then_some((span, covered));
        i = span;
        // A wide emoji with VS16 is drawn two columns wide by most terminals and one by some:
        // the column it covers goes first, so the emoji covers it in the first kind and leaves
        // it shown in the second. Drawn after the emoji, the column would erase it (F-04).
        if width > 1 && next.symbol_at(at).contains('\u{FE0F}') {
            for k in at + 1..span {
                if !next.cells[k].skip() && last.symbol_at(k) != next.symbol_at(k) {
                    pen.cell(next, k, out);
                }
            }
        }
        pen.cell(next, at, out);
        if trailing.is_none() && width == 1 {
            i = pen.run(next, last, i, end.min(tail.1), out);
        }
        if let Some((mut j, mut end)) = trailing {
            while j < end {
                let (k, w) = (j, usize::from(next.cells[j].width()).max(1));
                j += w;
                end = end.max(reach(k, w));
                if !next.cells[k].skip() {
                    pen.cell(next, k, out);
                }
            }
            i = end;
        }
    }
    covers(last, next, carry, &mut pen, out);
    if pen.styled() {
        out.extend_from_slice(b"\x1b[0m");
    }
}

/// The rows of `next`'s sixel and iTerm2 images with a cell that differs from `last`: one that came
/// in or changed, or that a popup was over. An image's sequence erases its cells and draws over
/// them, so what covers part of such a row (a popup) goes over it again, the same or not. They come
/// after the text, which may erase half a wide grapheme next to an image, and in the order they were
/// painted, one drawn over another again with it.
fn covers(last: &Grid, next: &Grid, carry: Carry, pen: &mut Pen, out: &mut Vec<u8>) {
    let mut drawn: Vec<Rect> = Vec::new();
    for cover in &next.covers {
        let area = cover.area;
        let id = cover.image.cover_id().bits();
        let dirty = |y: u16| {
            let row = Rect::new(area.x, y, area.width, 1);
            let mut cells = cover.cells(next, y);
            // a row nothing shows of, under a popup, needn't be drawn
            (cells.clone()).any(|k| next.cells[k].len == COVERED && next.cells[k].fg == id)
                && (cells.any(|k| !same(next, last, k))
                    || drawn.iter().any(|d| !d.intersection(row).is_empty()))
        };
        let rows = area.top()..area.bottom();
        let mut runs: Vec<Range<u16>> = Vec::new();
        for y in rows.clone().filter(|&y| dirty(y)) {
            match runs.last_mut() {
                Some(run) if run.end == y => run.end = y + 1,
                _ => runs.push(y..y + 1),
            }
        }
        // a terminal that wasn't tried gets a sixel image whole, as one sequence
        if carry == Carry::No && cover.image.joins() && !runs.is_empty() {
            runs = vec![rows];
        }
        for strip in runs.into_iter().flat_map(|run| cover.strips(run)) {
            let first = cover.cells(next, strip.start).start;
            pen.goto_cup(pen.at(first), out);
            pen.set((0, pen.fg, next.cells[first].bg), out);
            cover.draw(strip.clone(), out);
            // the sequence moves the cursor its own way
            pen.cursor = None;
            for y in strip.clone() {
                let cells = cover.cells(next, y);
                let mut k = cells.start;
                while k < cells.end {
                    if !next.cells[k].skip() {
                        pen.cell(next, k, out);
                    }
                    k += usize::from(next.cells[k].width()).max(1);
                }
            }
            drawn.push(Rect::new(
                area.x,
                strip.start,
                area.width,
                strip.len() as u16,
            ));
        }
    }
}

/// The terminal's cursor and current style while a frame is written. A frame starts with the
/// style reset (the last one ended with SGR 0) and the cursor unknown.
struct Pen {
    area: Rect,
    cursor: Option<(u16, u16)>,
    modifier: u16,
    fg: u32,
    bg: u32,
}

impl Pen {
    fn new(area: Rect) -> Pen {
        Pen {
            area,
            cursor: None,
            modifier: PLAIN.0,
            fg: PLAIN.1,
            bg: PLAIN.2,
        }
    }

    fn styled(&self) -> bool {
        self.style() != PLAIN
    }

    fn at(&self, i: usize) -> (u16, u16) {
        let w = usize::from(self.area.width);
        (self.area.x + (i % w) as u16, self.area.y + (i / w) as u16)
    }

    /// The style to write `c` with: the pen's, for a blank it can draw as it is, or else its
    /// own. A blank that needs a new background takes its own style too, since the cells after
    /// it are likely to share it.
    fn wants(&self, c: &Cell) -> (u16, u32, u32) {
        if blank(c) && self.modifier & VISIBLE_ON_BLANK == 0 && self.bg == c.bg {
            self.style()
        } else {
            (c.modifier, c.fg, c.bg)
        }
    }

    /// Write cell `i` of `grid`: move there unless the cursor is there, set what differs of its
    /// style, then its symbol.
    fn cell(&mut self, grid: &Grid, i: usize, out: &mut Vec<u8>) {
        let (x, y) = self.at(i);
        let c = &grid.cells[i];
        if self.cursor != Some((x, y)) {
            self.goto(grid, i, (x, y), out);
        }
        let wants = self.wants(c);
        if wants != self.style() {
            self.set(wants, out);
        }
        symbol(grid, i, out);
        // Terminals disagree on how wide some graphemes are (emoji with modifiers, ZWJ sequences,
        // halfwidth sound marks), and an image's escape sequence moves the cursor its own way, so
        // after anything but a narrow cell the next one is placed explicitly, as ratatui does. A
        // kitty placeholder is a narrow character in the terminals that draw them.
        let narrow = c.width() == 1 && (!c.forced() || c.placed().is_some());
        self.cursor = narrow.then_some((x + 1, y));
    }

    /// Write the changed cells from `i` up to `end` that follow a narrow cell just written, while
    /// they are narrow too: the cursor is already at each, so each is what changed of its style
    /// and its symbol, as [`Pen::cell`] writes it. A long run of blanks on one background is
    /// erased instead, with the cursor moved past it when the run goes on. Returns where the run
    /// stopped.
    fn run(
        &mut self,
        next: &Grid,
        last: &Grid,
        mut i: usize,
        end: usize,
        out: &mut Vec<u8>,
    ) -> usize {
        let start = i;
        // cells erased ahead of the cursor
        let mut erased = 0;
        while i < end {
            let (c, p) = (&next.cells[i], &last.cells[i]);
            // a wide cell, a long symbol, or the leftovers of a wide one go the long way
            if c.meta != 1 || c.len == LONG || p.width() > 1 || c.bits() == p.bits() {
                break;
            }
            if erased > 0 {
                forward_by(out, erased as u16);
                erased = 0;
            }
            if blank(c) {
                let n = blanks(next, last, i, end, c.bg);
                if n > 2 * (3 + digits(n as u16)) {
                    self.erase(n as u16, c.bg, out);
                    (i, erased) = (i + n, n);
                    continue;
                }
            }
            let wants = self.wants(c);
            if wants != self.style() {
                self.set(wants, out);
            }
            if c.len == 1 {
                out.push(c.sym[0]);
            } else {
                out.extend_from_slice(&c.sym[..usize::from(c.len)]);
            }
            i += 1;
        }
        if let Some((x, _)) = &mut self.cursor {
            *x += (i - start - erased) as u16;
        }
        i
    }

    /// Clear from cell `i` to the end of its row, to background `bg`.
    fn erase_line(&mut self, i: usize, bg: u32, out: &mut Vec<u8>) {
        self.goto_cup(self.at(i), out);
        self.set((self.modifier & !VISIBLE_ON_BLANK, self.fg, bg), out);
        out.extend_from_slice(b"\x1b[K");
    }

    /// Clear `n` cells from the cursor, to background `bg` (`ECH`), leaving the cursor where it
    /// is.
    fn erase(&mut self, n: u16, bg: u32, out: &mut Vec<u8>) {
        self.set((self.modifier & !VISIBLE_ON_BLANK, self.fg, bg), out);
        out.extend_from_slice(b"\x1b[");
        number(out, n);
        out.push(b'X');
    }

    /// Move the cursor to cell `i` by the shortest way the pen knows: from where it is, by
    /// writing again the cells in between when they need no new style, or else forward, or to
    /// the start of the next row, or by row and column.
    fn goto(&mut self, grid: &Grid, i: usize, (x, y): (u16, u16), out: &mut Vec<u8>) {
        let cup = 3 + digits(y + 1) + if x == 0 { 0 } else { 1 + digits(x + 1) };
        match self.cursor {
            Some((cx, cy)) if cy == y && cx < x => {
                let n = x - cx;
                let forward = 3 + digits(n);
                let gap = i - usize::from(n)..i;
                let mut bytes = 0;
                let fits = grid.cells[gap.clone()].iter().all(|c| {
                    bytes += usize::from(c.len);
                    c.meta == 1
                        && c.len != LONG
                        && self.wants(c) == self.style()
                        && bytes <= cup.min(forward)
                });
                if fits {
                    for k in gap {
                        symbol(grid, k, out);
                    }
                } else if forward < cup {
                    forward_by(out, n);
                } else {
                    return self.goto_cup((x, y), out);
                }
            }
            Some((_, cy)) if y == cy + 1 && 2 + if x == 0 { 0 } else { 3 + digits(x) } < cup => {
                out.extend_from_slice(b"\r\n");
                if x > 0 {
                    forward_by(out, x);
                }
            }
            _ => return self.goto_cup((x, y), out),
        }
        self.cursor = Some((x, y));
    }

    fn goto_cup(&mut self, (x, y): (u16, u16), out: &mut Vec<u8>) {
        if self.cursor == Some((x, y)) {
            return;
        }
        out.extend_from_slice(b"\x1b[");
        number(out, y + 1);
        if x > 0 {
            out.push(b';');
            number(out, x + 1);
        }
        out.push(b'H');
        self.cursor = Some((x, y));
    }

    fn style(&self) -> (u16, u32, u32) {
        (self.modifier, self.fg, self.bg)
    }

    /// One SGR sequence for what differs of `(modifier, fg, bg)`, or none.
    fn set(&mut self, (modifier, fg, bg): (u16, u32, u32), out: &mut Vec<u8>) {
        let start = out.len();
        out.extend_from_slice(b"\x1b[");
        let params = out.len();
        if modifier != self.modifier {
            modifiers(out, self.modifier, modifier);
            self.modifier = modifier;
        }
        if fg != self.fg {
            color(out, 30, fg);
            self.fg = fg;
        }
        if bg != self.bg {
            color(out, 40, bg);
            self.bg = bg;
        }
        if out.len() == params {
            out.truncate(start);
        } else {
            // the last parameter's separator ends the sequence
            *out.last_mut().unwrap_or(&mut 0) = b'm';
        }
    }
}

/// Cell `i`'s symbol; most are one byte, which needn't go through a copy.
fn symbol(grid: &Grid, i: usize, out: &mut Vec<u8>) {
    let c = &grid.cells[i];
    if c.len == 1 {
        out.push(c.sym[0]);
    } else if let Some(at) = c.placed() {
        placeholder(grid, i, at, out);
    } else {
        out.extend_from_slice(grid.symbol_bytes(i));
    }
}

/// A kitty placeholder at `row` and `col` of its image, with the diacritics that number them
/// unless kitty can tell both from the cell to its left. Once the frame is written the terminal
/// shows the grid's cell there, and when that's the same image's previous column, the placeholder
/// alone is this one; anything else there, such as a popup's border, and it's numbered.
fn placeholder(grid: &Grid, i: usize, (row, col): (u16, u16), out: &mut Vec<u8>) {
    let follows = !i.is_multiple_of(usize::from(grid.area.width)) && col > 0 && {
        let left = &grid.cells[i - 1];
        left.fg == grid.cells[i].fg && left.placed() == Some((row, col - 1))
    };
    let chars = kitty::placeholder(row, col);
    let mut buf = [0; 4];
    for c in &chars[..if follows { 1 } else { 3 }] {
        out.extend_from_slice(c.encode_utf8(&mut buf).as_bytes());
    }
}

/// `CSI n C`: the cursor `n` columns right.
fn forward_by(out: &mut Vec<u8>, n: u16) {
    out.extend_from_slice(b"\x1b[");
    number(out, n);
    out.push(b'C');
}

fn digits(n: u16) -> usize {
    match n {
        0..10 => 1,
        10..100 => 2,
        100..1000 => 3,
        1000..10000 => 4,
        _ => 5,
    }
}

/// SGR parameters from `from` to `to`, as ratatui's crossterm backend sends them but dim before
/// bold (below), each followed by `;`.
fn modifiers(out: &mut Vec<u8>, from: u16, to: u16) {
    let (from, to) = (
        Modifier::from_bits_truncate(from),
        Modifier::from_bits_truncate(to),
    );
    let mut sgr = |n: &[u8]| {
        out.extend_from_slice(n);
        out.push(b';');
    };
    let removed = from - to;
    if removed.contains(Modifier::REVERSED) {
        sgr(b"27");
    }
    let reset_intensity = removed.intersects(Modifier::BOLD | Modifier::DIM);
    if reset_intensity {
        sgr(b"22");
        if to.contains(Modifier::DIM) {
            sgr(b"2");
        }
        if to.contains(Modifier::BOLD) {
            sgr(b"1");
        }
    }
    for (m, n) in [
        (Modifier::ITALIC, &b"23"[..]),
        (Modifier::UNDERLINED, b"24"),
        (Modifier::CROSSED_OUT, b"29"),
        (Modifier::HIDDEN, b"28"),
    ] {
        if removed.contains(m) {
            sgr(n);
        }
    }
    if removed.intersects(Modifier::SLOW_BLINK | Modifier::RAPID_BLINK) {
        sgr(b"25");
    }
    let mut added = to - from;
    // dim before bold, here and past a reset above: a terminal with one intensity (ECMA-48's, as
    // WezTerm and vt100 keep it) shows the last, so a cell both bold and dim shows bold there, in
    // every frame, and both where they're two flags (xterm, VTE, kitty). Dim added to bold sends
    // bold again after it.
    let intensity = Modifier::BOLD | Modifier::DIM;
    if to.contains(intensity) && added.intersects(intensity) {
        added |= intensity;
    }
    for (m, n) in [
        (Modifier::REVERSED, &b"7"[..]),
        (Modifier::DIM, b"2"),
        (Modifier::BOLD, b"1"),
        (Modifier::ITALIC, b"3"),
        (Modifier::UNDERLINED, b"4"),
        (Modifier::CROSSED_OUT, b"9"),
        (Modifier::HIDDEN, b"8"),
        (Modifier::SLOW_BLINK, b"5"),
        (Modifier::RAPID_BLINK, b"6"),
    ] {
        let intensity = m == Modifier::BOLD || m == Modifier::DIM;
        if added.contains(m) && !(intensity && reset_intensity) {
            sgr(n);
        }
    }
}

/// A color's SGR parameters, followed by `;`. `base` is 30 for the foreground and 40 for the
/// background; the 16 named colors (indexes 0 to 15) go as `3x` and `9x`, as print writes them.
fn color(out: &mut Vec<u8>, base: u16, c: u32) {
    match Color::from_bits(c).kind() {
        Kind::Reset => number(out, base + 9),
        Kind::Rgb(r, g, b) => {
            number(out, base + 8);
            out.extend_from_slice(b";2;");
            number(out, r.into());
            out.push(b';');
            number(out, g.into());
            out.push(b';');
            number(out, b.into());
        }
        Kind::Indexed(n @ 0..8) => number(out, base + u16::from(n)),
        Kind::Indexed(n @ 8..16) => number(out, base + 60 + u16::from(n - 8)),
        Kind::Indexed(n) => {
            number(out, base + 8);
            out.extend_from_slice(b";5;");
            number(out, n.into());
        }
    }
    out.push(b';');
}

fn number(out: &mut Vec<u8>, n: u16) {
    let mut digits = [0u8; 5];
    let mut i = digits.len();
    let mut n = n;
    loop {
        i -= 1;
        digits[i] = b'0' + (n % 10) as u8;
        n /= 10;
        if n == 0 {
            break;
        }
    }
    out.extend_from_slice(&digits[i..]);
}

#[cfg(test)]
mod tests {
    use super::*;

    use crate::images::{self, Encoded};
    use crate::style::Style;

    /// A cell both bold and dim gets dim before bold however it's reached, so that a terminal
    /// with one intensity (WezTerm, vt100) shows it bold in every frame.
    #[test]
    fn dim_before_bold() {
        let run = |from: Modifier, to: Modifier| {
            let mut out = Vec::new();
            modifiers(&mut out, from.bits(), to.bits());
            String::from_utf8(out).unwrap()
        };
        let (b, d, i) = (Modifier::BOLD, Modifier::DIM, Modifier::ITALIC);
        assert_eq!(run(Modifier::empty(), b | d), "2;1;");
        assert_eq!(run(b, b | d), "2;1;");
        assert_eq!(run(d, b | d), "2;1;");
        assert_eq!(run(b | d | i, b | d), "23;");
        assert_eq!(run(b | d, d), "22;2;");
        assert_eq!(run(b | d | i, b), "22;1;23;");
    }

    /// What a cell of the replayed terminal holds of an image starts with it, then names the pixels.
    const PIXELS: &str = "pixels ";

    /// What the encoder wrote, replayed over the terminal's cells, within the scroll margins
    /// the terminal kept from the frame before. Images' pixels are in the cells they're drawn
    /// over, and do as `carry` says when their rows move: a terminal that doesn't move them
    /// leaves them, and foot loses them all when some are pushed past the bottom margin.
    fn replay(
        cells: &mut [(String, Style)],
        area: Rect,
        margins: &mut Range<usize>,
        carry: Carry,
        bytes: &[u8],
    ) {
        let (mut x, mut y, mut style) = (0usize, 0usize, Style::reset());
        let w = usize::from(area.width);
        // `n` rows from row `y` to the bottom margin move up, or down when negative, and the
        // rows left behind are blank on the current background (bce)
        let shift = |cells: &mut [(String, Style)], y: usize, end: usize, n: isize, bg| {
            let rows = &mut cells[y * w..end * w];
            let k = n.unsigned_abs().min(end - y) * w;
            let pixels = |c: &(String, Style)| c.0.starts_with(PIXELS);
            assert!(
                carry != Carry::No || !rows.iter().any(pixels),
                "rows moved under an image"
            );
            if carry == Carry::Inside && n < 0 && rows[rows.len() - k..].iter().any(pixels) {
                for c in rows.iter_mut().filter(|c| pixels(c)) {
                    *c = ("lost".to_owned(), Style::reset());
                }
            }
            if n > 0 {
                rows.rotate_left(k);
            } else {
                rows.rotate_right(k);
            }
            let len = rows.len();
            let blank = if n > 0 { len - k..len } else { 0..k };
            for c in &mut rows[blank] {
                *c = (" ".to_owned(), Style::reset().bg(bg));
            }
        };
        let text = String::from_utf8_lossy(bytes);
        let mut rest = &*text;
        while !rest.is_empty() {
            if let Some(seq) = rest.strip_prefix("\x1b[") {
                let end = seq.find(|c: char| c.is_ascii_alphabetic()).unwrap();
                let (params, kind) = (&seq[..end], &seq[end..end + 1]);
                match kind {
                    "H" => {
                        let (r, c) = params.split_once(';').unwrap_or((params, "1"));
                        (y, x) = (
                            r.parse::<usize>().unwrap() - 1,
                            c.parse::<usize>().unwrap() - 1,
                        );
                    }
                    "A" => y -= params.parse::<usize>().unwrap(),
                    "B" => y += params.parse::<usize>().unwrap_or(1),
                    "C" => x += params.parse::<usize>().unwrap(),
                    "G" => x = params.parse::<usize>().unwrap() - 1,
                    "K" | "X" => {
                        let row = y * usize::from(area.width);
                        let end = match kind {
                            "K" => usize::from(area.width),
                            _ => {
                                (x + params.parse::<usize>().unwrap()).min(usize::from(area.width))
                            }
                        };
                        for c in &mut cells[row + x..row + end] {
                            *c = (" ".to_owned(), Style::reset().bg(style.bg.unwrap()));
                        }
                    }
                    "m" => style = sgr(style, params),
                    "r" => {
                        *margins = match params.split_once(';') {
                            Some((t, b)) => t.parse::<usize>().unwrap() - 1..b.parse().unwrap(),
                            None => 0..usize::from(area.height),
                        };
                        (x, y) = (0, 0);
                    }
                    "L" | "M" if margins.contains(&y) => {
                        let n = params.parse::<isize>().unwrap_or(1);
                        let n = if kind == "M" { n } else { -n };
                        shift(cells, y, margins.end, n, style.bg.unwrap());
                        x = 0;
                    }
                    _ => {}
                }
                rest = &seq[end + 1..];
                continue;
            }
            // an image, over the cells it was erased from; the cursor ends up anywhere
            if rest.starts_with("\x1bP") || rest.starts_with("\x1b]") {
                let end = rest.find("\x1b\\").unwrap() + 2;
                let (cols, pixels) = images::tests::pixels(&rest[..end]);
                for (i, p) in pixels.into_iter().enumerate() {
                    let c = &mut cells[(y + i / cols) * w + x + i % cols];
                    assert_eq!(c.0, " ", "drawn over cells not erased");
                    *c = (format!("{PIXELS}{p}"), Style::reset());
                }
                (x, y) = (usize::MAX, usize::MAX);
                rest = &rest[end..];
                continue;
            }
            if let Some(after) = rest.strip_prefix('\r') {
                x = 0;
                rest = after;
                continue;
            }
            if let Some(after) = rest.strip_prefix('\n') {
                if y + 1 == margins.end {
                    shift(cells, margins.start, margins.end, 1, style.bg.unwrap());
                } else {
                    y += 1;
                }
                rest = after;
                continue;
            }
            let g = unicode_segmentation::UnicodeSegmentation::graphemes(rest, true)
                .next()
                .unwrap();
            let at = y * usize::from(area.width) + x;
            let width = usize::from(super::super::cell_width(g).max(1));
            cells[at] = (g.to_owned(), style);
            for covered in &mut cells[at + 1..at + width] {
                *covered = (" ".to_owned(), style_of(&Cell::BLANK));
            }
            x += width;
            rest = &rest[g.len()..];
        }
    }

    /// What the replayed terminal should hold in cell `i` of `grid`: its text, or an image's pixels.
    fn shown(grid: &Grid, i: usize) -> (String, Style) {
        let c = &grid.cells[i];
        if c.len != COVERED {
            return (grid.symbol_at(i).to_owned(), style_of(c));
        }
        let of = |cover: &&Cover| cover.image.cover_id() == c.fg();
        let cover = grid.covers.iter().find(of).expect("the cell's image");
        let [r0, r1, c0, c1] = c.sym;
        let (row, col) = (u16::from_le_bytes([r0, r1]), u16::from_le_bytes([c0, c1]));
        let mut seq = Vec::new();
        cover.image.draw(row..row + 1, cover.area.width, &mut seq);
        let seq = String::from_utf8(seq).unwrap();
        // past the cells' erase
        let from = seq
            .find("\x1bP")
            .or_else(|| seq.find("\x1b]"))
            .expect("pixels");
        let (_, pixels) = images::tests::pixels(&seq[from..]);
        (
            format!("{PIXELS}{}", pixels[usize::from(col)]),
            Style::reset(),
        )
    }

    fn style_of(c: &Cell) -> Style {
        Style::reset()
            .fg(c.fg())
            .bg(c.bg())
            .add_modifier(c.modifier())
    }

    fn sgr(mut style: Style, params: &str) -> Style {
        let p: Vec<u8> = params
            .split(';')
            .map(|p| p.parse::<u8>().unwrap())
            .collect();
        let mut it = p.iter().copied();
        let color = |it: &mut dyn Iterator<Item = u8>| match it.next() {
            Some(2) => Color::rgb(it.next().unwrap(), it.next().unwrap(), it.next().unwrap()),
            _ => Color::indexed(it.next().unwrap()),
        };
        while let Some(n) = it.next() {
            let m = |m| style.add_modifier(m);
            let off = |m| style.remove_modifier(m);
            style = match n {
                0 => Style::reset(),
                1 => m(Modifier::BOLD),
                2 => m(Modifier::DIM),
                3 => m(Modifier::ITALIC),
                4 => m(Modifier::UNDERLINED),
                7 => m(Modifier::REVERSED),
                9 => m(Modifier::CROSSED_OUT),
                22 => off(Modifier::BOLD | Modifier::DIM),
                23 => off(Modifier::ITALIC),
                24 => off(Modifier::UNDERLINED),
                27 => off(Modifier::REVERSED),
                29 => off(Modifier::CROSSED_OUT),
                30..=37 => style.fg(Color::indexed(n - 30)),
                90..=97 => style.fg(Color::indexed(n - 90 + 8)),
                40..=47 => style.bg(Color::indexed(n - 40)),
                100..=107 => style.bg(Color::indexed(n - 100 + 8)),
                38 => style.fg(color(&mut it)),
                39 => style.fg(Color::RESET),
                48 => style.bg(color(&mut it)),
                49 => style.bg(Color::RESET),
                n => panic!("unexpected SGR {n}"),
            };
        }
        style
    }

    fn seen(cells: &[(String, Style)]) -> Vec<(String, Option<Color>, Option<Color>, Modifier)> {
        cells
            .iter()
            .map(|(s, st)| {
                // a blank shows only its background
                let blank = s == " "
                    && !st
                        .add_modifier
                        .intersects(Modifier::from_bits_truncate(VISIBLE_ON_BLANK));
                (
                    s.clone(),
                    st.fg.filter(|_| !blank),
                    st.bg,
                    if blank {
                        Modifier::empty()
                    } else {
                        st.add_modifier
                    },
                )
            })
            .collect()
    }

    /// A terminal of `area` that the frames drawn on it are replayed on.
    struct Term {
        screen: Screen<Vec<u8>>,
        cells: Vec<(String, Style)>,
        margins: Range<usize>,
    }

    impl Term {
        fn new(area: Rect) -> Term {
            let blank = (" ".to_owned(), style_of(&Cell::BLANK));
            Term {
                screen: Screen::new(Vec::new(), area.as_size()),
                cells: vec![blank; area.area() as usize],
                margins: 0..usize::from(area.height),
            }
        }

        /// Draw a frame: what the encoder wrote, replayed, shows the frame. A frame that changes
        /// anything is one synchronized update, which `screen.out` is left holding the inside of.
        fn draw(&mut self, paint: impl FnOnce(&mut Grid)) {
            let screen = &mut self.screen;
            screen.out.clear();
            screen.draw(paint).unwrap();
            if !screen.out.is_empty() && screen.out != HIDE_CURSOR {
                let inner = screen
                    .out
                    .strip_prefix(BEGIN_SYNC)
                    .and_then(|o| o.strip_suffix(END_SYNC))
                    .expect("a frame in a synchronized update");
                assert!(inner.ends_with(HIDE_CURSOR), "the cursor hidden last");
                screen.out = inner.to_vec();
            }
            replay(
                &mut self.cells,
                screen.last.area,
                &mut self.margins,
                screen.carry,
                &screen.out,
            );
            let full = 0..usize::from(screen.last.area.height);
            assert_eq!(self.margins, full, "a frame leaves the margins reset");
            let want: Vec<_> = (0..screen.last.cells.len())
                .map(|i| shown(&screen.last, i))
                .collect();
            assert_eq!(seen(&self.cells), seen(&want));
        }
    }

    /// Frames painted in turn on a 10×3 terminal.
    fn frames(paints: &[&dyn Fn(&mut Grid)]) {
        let mut term = Term::new(Rect::new(0, 0, 10, 3));
        for paint in paints {
            term.draw(paint);
        }
    }

    #[test]
    fn the_encoded_frames_replay_to_the_frames() {
        let bg = Style::new().bg(Color::rgb(40, 40, 40)).fg(Color::GRAY);
        frames(&[
            &|g| {
                g.set_style(g.area(), bg);
                g.set_string(0, 0, "hello 日本", Style::new().bold());
                g.set_string(
                    1,
                    1,
                    "x",
                    Style::new().underlined().underline_color(Color::RED),
                );
            },
            &|g| {
                g.set_style(g.area(), bg);
                g.set_string(0, 0, "hel", Style::new().italic());
                g.set_string(6, 0, "ab", Style::new().reversed());
                g.set_string(0, 2, "→ two", Style::new().fg(Color::indexed(100)).dim());
            },
            &|g| {
                g.set_style(g.area(), bg);
                g.set_string(0, 2, "→ two", Style::new().fg(Color::indexed(100)));
            },
        ]);
    }

    /// Blanks on a theme's background are erased with it set, as on the default one (TRM-02):
    /// a row's tail to the end of the line, a long run inside it in place, the cursor moved past
    /// it when the row goes on.
    #[test]
    fn blanks_on_a_background_are_erased() {
        let theme = Style::new().bg(Color::rgb(40, 40, 40)).fg(Color::GRAY);
        let code = Style::new().bg(Color::rgb(60, 56, 54)).fg(Color::GREEN);
        let mut term = Term::new(Rect::new(0, 0, 40, 3));
        let page = |text: &'static str| {
            move |g: &mut Grid| {
                g.set_style(g.area(), theme);
                g.set_style(Rect::new(2, 1, 30, 1), code);
                g.set_string(2, 0, text, theme);
                g.set_string(3, 1, text, code);
                g.set_string(34, 1, "end", theme);
            }
        };
        term.draw(page("a paragraph's line"));
        term.draw(page("x"));
        let out = String::from_utf8_lossy(&term.screen.out).into_owned();
        assert!(out.contains("\x1b[K"), "the row's tail erased: {out:?}");
        assert!(out.contains("X\x1b["), "the code's padding erased: {out:?}");
        assert!(!out.contains("    "), "no run of spaces: {out:?}");
        // a run that ends the changed cells leaves the cursor where it erased from (above);
        // one that goes on moves it past the erased cells
        term.draw(page("a paragraph's line"));
        term.draw(|g| {
            page("x")(g);
            g.set_string(32, 1, "END", theme);
        });
        let out = String::from_utf8_lossy(&term.screen.out).into_owned();
        assert!(out.contains("26X\x1b[26C"), "erased, then past it: {out:?}");
    }

    /// The 16 named colors go as `3x`/`9x` and `4x`/`10x`, as print writes them, and other
    /// indexes as `38;5;n`.
    #[test]
    fn named_colors_go_by_their_own_codes() {
        let mut term = Term::new(Rect::new(0, 0, 12, 1));
        term.draw(|g| {
            g.set_string(0, 0, "a", Style::new().fg(Color::RED).bg(Color::BLACK));
            g.set_string(
                1,
                0,
                "b",
                Style::new().fg(Color::WHITE).bg(Color::LIGHT_BLUE),
            );
            g.set_string(2, 0, "c", Style::new().fg(Color::indexed(16)));
        });
        let out = String::from_utf8_lossy(&term.screen.out).into_owned();
        for sgr in ["\x1b[31;40ma", "\x1b[97;104mb", "\x1b[38;5;16;49mc"] {
            assert!(out.contains(sgr), "{sgr:?} in {out:?}");
        }
    }

    /// A frame that changes anything is one synchronized update, a resize's clear inside it; one
    /// that changes nothing writes nothing once the cursor is hidden, and only hides it before.
    #[test]
    fn frames_are_synchronized_updates() {
        let mut screen = Screen::new(Vec::new(), Size::new(10, 3));
        let draw = |screen: &mut Screen<Vec<u8>>, text: &str| {
            screen.out.clear();
            screen
                .draw(|g| g.set_string(0, 0, text, Style::new()))
                .unwrap();
            String::from_utf8(screen.out.clone()).unwrap()
        };
        assert_eq!(draw(&mut screen, ""), "\x1b[?25l");
        assert_eq!(draw(&mut screen, ""), "");
        assert_eq!(
            draw(&mut screen, "hi"),
            "\x1b[?2026h\x1b[1Hhi\x1b[?25l\x1b[?2026l"
        );
        assert_eq!(draw(&mut screen, "hi"), "");
        screen.resize(Size::new(8, 3));
        assert_eq!(
            draw(&mut screen, "hi"),
            "\x1b[?2026h\x1b[2J\x1b[1Hhi\x1b[?25l\x1b[?2026l"
        );
    }

    /// A narrow grapheme over a wide one redraws the column the wide one covered, even blank on
    /// blank: terminals erase it by their own rules, some with the pen just used (F-04).
    #[test]
    fn a_narrow_grapheme_over_a_wide_one_redraws_its_other_column() {
        let mut screen = Screen::new(Vec::new(), Size::new(10, 3));
        screen
            .draw(|g| g.set_string(0, 0, "日x", Style::new()))
            .unwrap();
        screen.out.clear();
        let border = Style::new().bg(Color::rgb(60, 56, 54));
        screen
            .draw(|g| {
                g.set_string(0, 0, "│", border);
                g.set_string(2, 0, "x", Style::new());
            })
            .unwrap();
        assert_eq!(
            text_of(&screen.out),
            "│ ",
            "{:?}",
            screen.out.escape_ascii()
        );
    }

    /// A wide grapheme over the first column of another wide one redraws the column the other
    /// one covered, even when the grid's cell there is unchanged: the terminal erased it (F-04).
    #[test]
    fn a_wide_grapheme_over_half_a_wide_one_redraws_its_other_column() {
        let mut screen = Screen::new(Vec::new(), Size::new(10, 3));
        let hit = Style::new().bg(Color::rgb(254, 128, 25));
        let paint = |g: &mut Grid, x| {
            g.set_string(x, 0, "日", Style::new());
            g.set_style(Rect::new(2, 0, 1, 1), hit);
        };
        screen.draw(|g| paint(g, 1)).unwrap();
        screen.out.clear();
        screen.draw(|g| paint(g, 0)).unwrap();
        assert_eq!(
            text_of(&screen.out),
            "日 ",
            "{:?}",
            screen.out.escape_ascii()
        );
    }

    /// A column redrawn after a narrow grapheme over a wide one can itself be a wide grapheme
    /// over half of the next wide one, whose other column is redrawn too (F-04).
    #[test]
    fn a_redrawn_column_over_half_a_wide_one_redraws_its_other_column() {
        let mut screen = Screen::new(Vec::new(), Size::new(10, 3));
        let hit = Style::new().bg(Color::rgb(254, 128, 25));
        let paint = |g: &mut Grid, s| {
            g.set_string(1, 0, s, Style::new());
            g.set_style(Rect::new(4, 0, 1, 1), hit);
        };
        screen.draw(|g| paint(g, "日日")).unwrap();
        screen.out.clear();
        screen.draw(|g| paint(g, "x本")).unwrap();
        assert_eq!(
            text_of(&screen.out),
            "x本 ",
            "{:?}",
            screen.out.escape_ascii()
        );
    }

    /// A VS16 emoji's covered column is drawn before the emoji, which a terminal drawing it two
    /// columns wide would erase if it came after (F-04).
    #[test]
    fn a_vs16_emoji_comes_after_the_column_it_covers() {
        let mut screen = Screen::new(Vec::new(), Size::new(10, 3));
        screen
            .draw(|g| g.set_string(0, 0, "ab", Style::new()))
            .unwrap();
        screen.out.clear();
        screen
            .draw(|g| g.set_string(0, 0, "❤\u{fe0f}", Style::new()))
            .unwrap();
        assert_eq!(
            text_of(&screen.out),
            " ❤\u{fe0f}",
            "{:?}",
            screen.out.escape_ascii()
        );
    }

    /// The text a frame wrote, without its escape sequences.
    fn text_of(out: &[u8]) -> String {
        let mut text = String::new();
        let mut chars = std::str::from_utf8(out).unwrap().chars();
        while let Some(c) = chars.next() {
            if c == '\x1b' {
                chars.by_ref().find(char::is_ascii_alphabetic);
            } else {
                text.push(c);
            }
        }
        text
    }

    /// Frames of random strings and styles, shifted a row or a column at a time as scrolling
    /// does, so the encoder's cursor moves, refills and erases all come up.
    #[test]
    fn random_frames_replay_to_the_frames() {
        let mut seed = 0x9e37_79b9_7f4a_7c15u64;
        let mut next = move |n: usize| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            (seed % n as u64) as usize
        };
        let words = [
            "ab", "  ", "日本", "x y", "    ", "👍", "é", "wörd", " ", "ﾊﾞ",
        ];
        let styles = [
            Style::new(),
            Style::new().fg(Color::rgb(200, 10, 10)),
            Style::new().bg(Color::rgb(40, 40, 40)),
            Style::new().fg(Color::BLUE).bg(Color::rgb(40, 40, 40)),
            Style::new().underlined(),
            Style::new().reversed(),
            Style::new().bold().italic(),
            Style::new().crossed_out().fg(Color::indexed(100)),
        ];
        let area = Rect::new(0, 0, 24, 8);
        let doc: Vec<Vec<(u16, &str, Style)>> = (0..40)
            .map(|_| {
                (0..next(5))
                    .map(|_| {
                        (
                            next(24) as u16,
                            words[next(words.len())],
                            styles[next(styles.len())],
                        )
                    })
                    .collect()
            })
            .collect();
        let mut term = Term::new(area);
        let (mut top, mut left, mut base, mut scrolled) = (0, 0, styles[0], 0);
        // Miri takes 12 minutes for the 300
        let frames = if cfg!(miri) { 80 } else { 300 };
        for frame in 0..frames {
            // a few rows up or down, and now and then a shift sideways or a new background
            top = (top + next(7)).saturating_sub(3).min(32);
            if next(4) == 0 {
                (left, base) = (next(3) as u16, styles[next(3)]);
            }
            term.draw(|g| {
                if frame % 7 != 0 {
                    g.set_style(area, base);
                }
                // rows 1 to 6 as one list, which the screen may scroll within margins
                g.set_scroll(Rect::new(0, 1, 24, 6), top as u32 + 1);
                for (y, row) in doc[top..top + 8].iter().enumerate() {
                    for &(x, word, style) in row {
                        g.set_string(x.saturating_sub(left), y as u16, word, style);
                    }
                }
            });
            scrolled += usize::from(term.screen.out.starts_with(b"\x1b[2;7r"));
        }
        assert!(
            scrolled > frames / 6,
            "{scrolled} of {frames} frames scrolled"
        );
    }

    /// A list that scrolls moves its rows in the terminal: only the rows that came in are drawn.
    #[test]
    fn a_scrolled_list_moves_its_rows() {
        let image = images::tests::sixels((1, 1), 1);
        let image = &image;
        let list = |top: u32, header: bool, images: bool| {
            move |g: &mut Grid| {
                let rows = Rect::new(0, 0, 10, 5);
                g.set_scroll(rows, top);
                let red = Style::new().fg(Color::rgb(200, 10, 10));
                for y in 0..5 {
                    g.set_string(0, y, format!("line {}", top + u32::from(y)), red);
                }
                if header {
                    g.set_string(0, 0, format!("{:<10}", "header"), Style::new().bold());
                }
                if g.area.height > 5 {
                    g.set_string(0, 5, format!("{top}%"), Style::new().reversed());
                }
                if images {
                    g.cover(Rect::new(8, 0, 1, 1), 0, image);
                }
            }
        };
        let mut term = Term::new(Rect::new(0, 0, 10, 6));
        let mut draw = |top, header, images| {
            term.draw(list(top, header, images));
            String::from_utf8(term.screen.out.clone()).unwrap()
        };
        draw(0, false, false);
        let down = draw(1, false, false);
        assert!(down.starts_with("\x1b[1;5r\x1b[1H\x1b[M\x1b[r"), "{down:?}");
        assert!(down.contains("line 5"), "{down:?}");
        assert!(
            !["line 2", "line 3", "line 4"]
                .iter()
                .any(|l| down.contains(l))
        );
        let up = draw(0, false, false);
        assert!(up.starts_with("\x1b[1;5r\x1b[1H\x1b[L\x1b[r"), "{up:?}");
        let three = draw(3, false, false);
        assert!(
            three.starts_with("\x1b[1;5r\x1b[1H\x1b[3M\x1b[r"),
            "{three:?}"
        );
        // a page down keeps no row, and sixel and iTerm2 images stay where they are in a terminal
        // that wasn't tried
        for (top, images) in [(8, false), (9, true)] {
            let frame = draw(top, false, images);
            assert!(!frame.contains('r'), "{frame:?}");
        }
        // a sticky first row stays out of the margins
        draw(3, true, false);
        let sticky = draw(4, true, false);
        assert!(
            sticky.starts_with("\x1b[2;5r\x1b[2H\x1b[M\x1b[r"),
            "{sticky:?}"
        );
        assert!(!sticky.contains("header"), "{sticky:?}");

        // a list down to the screen's last row needs no margins
        let mut term = Term::new(Rect::new(0, 0, 10, 5));
        term.draw(list(0, false, false));
        term.draw(list(1, false, false));
        let out = String::from_utf8(term.screen.out.clone()).unwrap();
        assert!(out.starts_with("\x1b[1H\x1b[M\x1b[5H"), "{out:?}");
    }

    /// A kitty image's placeholders move with their rows, as text does: a line scrolled past the
    /// image draws only the image's row that came in, and the transmission isn't sent again.
    #[test]
    fn a_kitty_image_moves_with_its_rows() {
        let id = Color::rgb(0, 0, 9);
        let cell: String = kitty::placeholder(0, 0).iter().collect();
        let first = format!("\x1b_Ga=T,i=9;AAAA\x1b\\{cell}");
        // a list of a line, then an image of eight rows, in the rows over a status bar
        let mut screen = Screen::new(Vec::new(), Size::new(6, 6));
        let mut draw = |top: u16, sent: bool| {
            screen.out.clear();
            screen
                .draw(|g| {
                    g.set_scroll(Rect::new(0, 0, 6, 5), u32::from(top));
                    for y in 0..5 {
                        match (top + y).checked_sub(1) {
                            None => g.set_string(0, y, "line", Style::new()),
                            Some(row) => {
                                for x in 0..3 {
                                    g.placeholder((x, y), (row, x), id);
                                }
                            }
                        }
                    }
                    if !sent {
                        g.image_cell((0, 1), &first, id);
                    }
                    g.set_string(0, 5, format!("{top}%"), Style::new());
                })
                .unwrap();
            String::from_utf8(screen.out.clone()).unwrap()
        };
        let placeholders = |frame: &str| frame.matches(KITTY_PLACEHOLDER).count();
        let whole = draw(0, false);
        assert_eq!(
            (placeholders(&whole), whole.matches("\x1b_G").count()),
            (12, 1)
        );
        // the row whose first cell carried the transmission is drawn again, once, and stays out of
        // the margins; the others move, and one comes in
        let down = draw(1, true);
        assert!(down.contains("\x1b[2;5r\x1b[2H\x1b[M\x1b[r"), "{down:?}");
        assert!(!down.contains("\x1b_G"), "{down:?}");
        assert_eq!(placeholders(&down), 3 + 3, "{down:?}");
        let next = draw(2, true);
        assert!(next.contains("\x1b[1;5r\x1b[1H\x1b[M\x1b[r"), "{next:?}");
        assert_eq!(placeholders(&next), 3, "{next:?}");
        let up = draw(1, true);
        assert!(up.contains("\x1b[1;5r\x1b[1H\x1b[L\x1b[r"), "{up:?}");
        assert_eq!(placeholders(&up), 3, "{up:?}");
    }

    /// The test documents, scrolled and searched through the real view.
    #[test]
    fn scrolled_documents_replay_to_their_frames() {
        use crate::app::{Cmd, Computed, Config, Dir, Msg, ScrollBy, Size, State, update};
        let docs = [
            include_str!("../../tests/fixtures/basics.md"),
            include_str!("../../tests/fixtures/code.md"),
            include_str!("../../tests/fixtures/tables.md"),
            include_str!("../../tests/fixtures/wide.md"),
            include_str!("../../tests/fixtures/quotes.md"),
        ];
        // Miri takes hours for them all: the small screen, code's highlighting and wide
        // graphemes, and fewer single-row scrolls
        let (sizes, picks, rows): (&[(u16, u16)], &[usize], usize) = match cfg!(miri) {
            true => (&[(60, 20)], &[1, 3], 2),
            false => (&[(60, 20), (120, 40)], &[0, 1, 2, 3, 4], 6),
        };
        for &(w, h) in sizes {
            for text in picks.iter().map(|&i| docs[i]) {
                let size = Size { w, h };
                let mut term = Term::new(Rect::new(0, 0, w, h));
                let mut state = State::new(crate::theme::Theme::builtin(), Config::default());
                update(&mut state, Msg::Init { size });
                let cmds = update(
                    &mut state,
                    Msg::DocLoaded {
                        path: "test.md".into(),
                        mtime: None,
                        text: text.into(),
                        vault: crate::doc::Vault::None,
                        embeds: Default::default(),
                        doc: Computed(None),
                    },
                );
                term.draw(|g| crate::ui::view(&state, g));
                for cmd in cmds {
                    if let Cmd::Highlight(job) = cmd {
                        update(&mut state, job.run());
                    }
                }
                let mut moves = vec![ScrollBy::Rows(1); rows];
                moves.extend([
                    ScrollBy::Page(Dir::Next),
                    ScrollBy::HalfPage(Dir::Next),
                    ScrollBy::Rows(-1),
                    ScrollBy::Bottom,
                    ScrollBy::Page(Dir::Prev),
                    ScrollBy::Top,
                ]);
                for by in moves {
                    update(&mut state, Msg::Scroll { by });
                    term.draw(|g| crate::ui::view(&state, g));
                }
            }
        }
    }

    /// The rows kept on quit, written as lines over a blank terminal, show as the frame did: its
    /// cells, wide graphemes and styles, with no row or column given by number.
    #[test]
    fn kept_rows_replay_to_the_frame() {
        let area = Rect::new(0, 0, 10, 3);
        let mut term = Term::new(area);
        let bg = Style::new().bg(Color::rgb(40, 40, 40)).fg(Color::GRAY);
        term.draw(|g| {
            g.fill(bg);
            g.set_string(0, 0, "hello 日本", Style::new().bold());
            g.set_string(1, 1, "→ ok", Style::new().fg(Color::RED));
            g.set_string(0, 2, "status", Style::new().reversed());
        });
        term.screen.out.clear();
        term.screen.keep(2).unwrap();
        let out = std::mem::take(&mut term.screen.out);
        assert!(!out.contains(&b'H'), "{:?}", out.escape_ascii());
        let blank = (" ".to_owned(), style_of(&Cell::BLANK));
        let mut cells = vec![blank; area.area() as usize];
        replay(&mut cells, area, &mut (0..3), Carry::No, &out);
        let want: Vec<_> = (0..20)
            .map(|i| {
                let last = &term.screen.last;
                (last.symbol_at(i).to_owned(), style_of(&last.cells[i]))
            })
            .collect();
        assert_eq!(seen(&cells[..20]), seen(&want));
        assert!(
            cells[20..]
                .iter()
                .all(|(s, st)| s == " " && st.bg == Some(Color::RESET))
        );
    }

    /// A kitty image's cells are kept as placeholders, without the transmission the first one
    /// carried: the caller sends the image again before.
    #[test]
    fn kept_kitty_cells_leave_out_the_transmission() {
        let mut screen = Screen::new(Vec::new(), Size::new(4, 1));
        let (cell, color) = (kitty::placeholder(0, 0), Color::rgb(0, 0, 7));
        let cell: String = cell.iter().collect();
        screen
            .draw(|g| {
                let first = format!("\x1b_Ga=T,i=7,t=s;L2FkYQ==\x1b\\{cell}");
                g.image_cell((0, 0), &first, color);
                g.placeholder((1, 0), (0, 1), color);
            })
            .unwrap();
        assert!(String::from_utf8_lossy(&screen.out).contains("\x1b_G"));
        screen.out.clear();
        screen.keep(1).unwrap();
        let out = String::from_utf8(screen.out).unwrap();
        assert!(!out.contains("\x1b_G"), "{out:?}");
        assert!(out.contains(&cell), "{out:?}");
    }

    /// An image's cells are kept as blanks, then its rows go over them, moved to from the saved
    /// cursor below the lines, but for those below the rows kept.
    #[test]
    fn kept_images_are_drawn_over_their_cells() {
        let mut screen = Screen::new(Vec::new(), Size::new(6, 4));
        let image = images::tests::iterms((3, 3), 0);
        screen
            .draw(|g| g.cover(Rect::new(1, 1, 3, 3), 0, &image))
            .unwrap();
        screen.out.clear();
        screen.keep(3).unwrap();
        let out = String::from_utf8(screen.out).unwrap();
        let row = |r| format!("\x1b[3X\x1b]1337;3;0.{r}\x1b\\");
        let rows = format!(
            "\x1b7\x1b8\x1b[2A\x1b[2G{}\x1b8\x1b[1A\x1b[2G{}\x1b8",
            row(0),
            row(1)
        );
        assert!(out.ends_with(&rows), "{out:?}");
        let lines: Vec<_> = out.split("\r\n").collect();
        assert_eq!(lines[1], "      ", "the image's cells as blanks");
    }

    /// An image on `carry`'s terminal, scrolled past a line at a time: the bytes of a frame past
    /// the first, and whether its rows moved.
    fn scrolled_past(image: &Encoded, carry: Carry, tops: &[u16]) -> Vec<(usize, bool)> {
        let mut term = Term::new(Rect::new(0, 0, 8, 9));
        term.screen.set_carry(carry);
        let rows = image.size().height;
        tops.iter()
            .map(|&top| {
                term.draw(|g| {
                    // four lines, the image and more lines, over a status bar
                    g.set_scroll(Rect::new(0, 0, 8, 8), top.into());
                    for y in 0..8 {
                        match (top + y).checked_sub(4).filter(|&r| r < rows) {
                            Some(row) if row == 0 || y == 0 => {
                                let most = (rows - row).min(8 - y);
                                g.cover(Rect::new(1, y, 5, most), row, image);
                            }
                            Some(_) => {}
                            None => g.set_string(0, y, format!("line {}", top + y), Style::new()),
                        }
                    }
                    g.set_string(0, 8, format!("{top}%"), Style::new());
                });
                let moved = term.screen.out.windows(6).any(|w| w == b"\x1b[1;8r");
                (term.screen.out.len(), moved)
            })
            .collect()
    }

    /// In a terminal that moves an image's pixels with its rows, a line scrolled past the image
    /// draws the image's row that came in and no other (O-029); foot keeps its rows in place where
    /// the move would push some of an image past the region's bottom.
    #[test]
    fn an_image_moves_with_its_rows() {
        let tops: Vec<u16> = (0..10).chain((0..9).rev()).collect();
        // Miri takes over a quarter of an hour with the sixels, decoded again each frame
        let mut kinds = vec![images::tests::iterms((5, 6), 0)];
        if !cfg!(miri) {
            kinds.push(images::tests::sixels((5, 6), 0));
        }
        for image in kinds {
            let moves = |carry| {
                let frames = scrolled_past(&image, carry, &tops);
                (
                    frames.iter().map(|f| f.0).sum::<usize>(),
                    frames.iter().filter(|f| f.1).count(),
                )
            };
            let (still, none) = moves(Carry::No);
            let (bytes, all) = moves(Carry::Yes);
            assert_eq!((none, all), (0, tops.len() - 1));
            assert!(bytes < still / 2, "{bytes} of {still}");
            // up from 9, the image ends in the region's rows until it's back at row 2
            let (_, inside) = moves(Carry::Inside);
            assert_eq!(inside, 9 + 7);
        }
    }

    /// Images and lines scrolled at random, with popups over them that come, go and stay while the
    /// rows under them move, and images changed for others: every frame shows, in a terminal that
    /// moves images with their rows, in one that doesn't, and in foot.
    #[test]
    fn random_frames_of_images_replay_to_the_frames() {
        let mut seed = 0x9e37_79b9_7f4a_7c15u64;
        let mut next = move |n: usize| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            (seed % n as u64) as usize
        };
        use images::tests::iterms;
        // as above, no sixels under Miri
        let sixels = match cfg!(miri) {
            true => iterms,
            false => images::tests::sixels,
        };
        // each one's first row in the document, and its column
        let mut images = [
            (3, 2, sixels((5, 4), 0)),
            (9, 0, iterms((9, 6), 1)),
            // one next to another
            (16, 1, sixels((6, 12), 2)),
            (17, 9, iterms((4, 3), 3)),
            (33, 15, sixels((9, 9), 4)),
        ];
        let area = Rect::new(0, 0, 20, 14);
        // a header, the list and a status bar
        let list = Rect::new(0, 1, 20, 12);
        let frames = if cfg!(miri) { 40 } else { 600 };
        for carry in Carry::ALL {
            let mut term = Term::new(area);
            term.screen.set_carry(carry);
            let (mut top, mut popup, mut moved) = (0u16, None, 0);
            for frame in 0..frames {
                top = match next(12) {
                    0 => next(34) as u16,
                    _ => (top + next(7) as u16).saturating_sub(3).min(34),
                };
                match next(6) {
                    0 => {
                        let (x, y) = (next(12) as u16, next(8) as u16 + 1);
                        popup = Some(Rect::new(x, y, next(8) as u16 + 1, next(4) as u16 + 1));
                    }
                    1 | 2 => popup = None,
                    _ => {}
                }
                if next(20) == 0 {
                    images[0].2 = sixels((5, 4), frame as u8);
                }
                let bg = Style::new().bg(Color::rgb(40, 40, 40));
                term.draw(|g| {
                    if frame % 9 < 5 {
                        g.fill(bg);
                    }
                    g.set_string(0, 0, "header", Style::new());
                    g.set_scroll(list, top.into());
                    for y in 0..list.height {
                        let line = format!("{:>20}", format!("row {}", top + y));
                        g.set_string(0, list.y + y, line, Style::new());
                    }
                    for (at, x, image) in &images {
                        let y = *at - i32::from(top);
                        images::render(image, g, list, *x, y);
                    }
                    if let Some(popup) = popup {
                        for y in popup.top()..popup.bottom() {
                            for x in popup.left()..popup.right() {
                                g[(x, y)].reset();
                            }
                            let text = "p".repeat(popup.width.into());
                            g.set_string(popup.x, y, text, Style::new().bold());
                        }
                    }
                    g.set_string(0, 13, format!("{top}%"), Style::new());
                });
                // the margins, which a frame starts with
                let kind = term.screen.out.iter().find(|b| b.is_ascii_alphabetic());
                moved += usize::from(kind == Some(&b'r'));
            }
            let most = match carry {
                Carry::No => 0..frames / 10,
                Carry::Yes => frames / 3..frames,
                Carry::Inside => frames / 5..frames,
            };
            assert!(
                most.contains(&moved),
                "{carry:?}: {moved} of {frames} moved"
            );
        }
    }

    /// A sixel or iTerm2 image erases its area and draws over it: what a popup drew over part of
    /// it is written after it whenever it's written, though unchanged, and the image is written
    /// again when the popup closes (fuzz round 8, 2026-10-21).
    #[test]
    fn what_is_drawn_over_an_image_goes_after_it() {
        let mut screen = Screen::new(Vec::new(), Size::new(6, 3));
        let draw = |screen: &mut Screen<Vec<u8>>, image: &Encoded, popup: bool| {
            screen.out.clear();
            screen
                .draw(|g| {
                    g.cover(Rect::new(0, 1, 6, 2), 0, image);
                    if popup {
                        // a popup clears its cells first, which an image's skipped cells need
                        g[(2, 1)].reset();
                        g[(3, 1)].reset();
                        g.set_stringn(2, 1, "ab", 2, Style::new());
                    }
                })
                .unwrap();
            String::from_utf8(std::mem::take(&mut screen.out)).unwrap()
        };
        // the rows of cells in the frame's sixel images, one after another
        let rows = |out: &str| -> Vec<usize> {
            let images = out.split("\x1bP").skip(1);
            let height = |i: &str| i.split([';', '#']).nth(5)?.parse::<usize>().ok();
            images.map(|i| height(i).unwrap().div_ceil(7)).collect()
        };
        let after = |out: &str| out.rfind("\x1bP").is_some_and(|i| out[i..].contains("ab"));
        let sixels = |seed| images::tests::sixels((6, 2), seed);
        let (a, b) = (&sixels(0), &sixels(1));
        let first = draw(&mut screen, a, true);
        assert!(after(&first), "{first:?}");
        // the image written again, a scroll's other rows say, and the popup the same
        let other = draw(&mut screen, b, true);
        assert!(after(&other) && rows(&other) == [2], "{other:?}");
        // nothing changed: nothing written
        assert_eq!(draw(&mut screen, b, true), "");
        // the popup closed: the image again, over where it was, whole
        assert_eq!(rows(&draw(&mut screen, b, false)), [2]);
        // and only the row it was over in a terminal that was tried
        screen.set_carry(Carry::Yes);
        draw(&mut screen, b, true);
        assert_eq!(rows(&draw(&mut screen, b, false)), [1]);
        // and kept on quit: the image, then the popup over it
        draw(&mut screen, a, true);
        screen.keep(3).unwrap();
        let out = String::from_utf8(screen.out).unwrap();
        assert!(after(&out), "{out:?}");
        assert_eq!(rows(&out), [2], "{out:?}");
    }

    /// A kitty image's cells are text in its color, which names the image: they're kept in the
    /// lines, with nothing drawn over them after.
    #[test]
    fn kept_kitty_placeholders_are_text_in_their_color() {
        let mut screen = Screen::new(Vec::new(), Size::new(4, 2));
        let id = Color::rgb(1, 2, 3);
        screen
            .draw(|g| {
                g.placeholder((1, 0), (0, 0), id);
                g.placeholder((2, 0), (0, 1), id);
            })
            .unwrap();
        screen.out.clear();
        screen.keep(1).unwrap();
        let out = String::from_utf8(screen.out).unwrap();
        assert_eq!(
            out,
            " \x1b[38;2;1;2;3m\u{10EEEE}\u{305}\u{305}\u{10EEEE} \x1b[39m\r\n"
        );
    }

    /// A kitty placeholder is numbered unless the cell to its left is the same image's previous
    /// column in the same row, which kitty numbers it from: not after a popup's border over the
    /// image, a gap, another image, or at the start of a row. The cursor follows them.
    #[test]
    fn placeholders_are_numbered_where_kitty_cant_tell() {
        let mut screen = Screen::new(Vec::new(), Size::new(7, 2));
        let (a, b) = (Color::rgb(0, 0, 1), Color::rgb(0, 0, 2));
        screen
            .draw(|g| {
                for x in 0..7 {
                    g.placeholder((x, 0), (0, x), a);
                    g.placeholder((x, 1), (1, x), a);
                }
                // a popup's border, which keeps the image cell's width, and a gap
                g.set_string(2, 0, "│", Style::new());
                g.placeholder((5, 0), (0, 6), a);
                g.placeholder((6, 0), (0, 7), a);
                g.placeholder((6, 1), (0, 6), b);
            })
            .unwrap();
        let out = String::from_utf8(screen.out).unwrap();
        let p = |row: u16, col: u16| {
            let d = |n| crate::kitty::placeholder(0, n)[2];
            format!("\u{10EEEE}{}{}", d(row), d(col))
        };
        let q = "\u{10EEEE}";
        let rows = [
            format!("{}{q}│\x1b[1;4H{}{q}{}{q}", p(0, 0), p(0, 3), p(0, 6)),
            format!("{}{q}{q}{q}{q}{q}\x1b[38;2;0;0;2m{}", p(1, 0), p(0, 6)),
        ];
        let frame = format!("\x1b[1H\x1b[38;2;0;0;1m{}\r\n{}\x1b[0m", rows[0], rows[1]);
        assert!(out.contains(&frame), "{out:?}");
    }
}
