//! The grid a diagram is drawn on. A cell holds text or line bits; lines drawn over each other
//! merge their bits, and the glyphs are picked at the end, so a frame crossing a lifeline
//! becomes `┼` and an arrow leaving one `├` without either knowing about the other. In the
//! weighted style (DG-015) each arm of a cell carries its line's weight, so a heavy lifeline
//! crossing a light frame becomes `╂`.

use unicode_width::UnicodeWidthChar;

use super::{MAX_CELLS, Text};
use crate::doc::InlineStyle;
use crate::theme::StyleKey;

const UP: u16 = 1;
const DOWN: u16 = 1 << 1;
const UP_DOWN: u16 = UP | DOWN;
const LEFT: u16 = 1 << 2;
const RIGHT: u16 = 1 << 3;
const DASHED: u16 = 1 << 4;
const ROUND: u16 = 1 << 5;
/// Vertical lines drawn heavy: an active lifeline, in the uniform style.
const HEAVY: u16 = 1 << 6;
/// Every line in the cell heavy: a flowchart's thick edge (`==>`), in the uniform style.
const THICK: u16 = 1 << 7;
/// The weighted style's arm weights, two bits an arm from here in `UP`, `DOWN`, `LEFT`, `RIGHT`
/// order: 0 light, 1 heavy, 2 (or 3, heavy merged with double) double. Merging by `|` keeps the
/// heavier.
const WEIGHTS: u16 = 8;

/// How a diagram's lines are drawn: by `[glyphs] diagram_lines`, ASCII under `table_border =
/// "ascii"`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Lines {
    /// What connects (lifelines, messages, edges) heavy, boxes and frames light, so a frame
    /// recedes behind the lines it holds (DG-015); an idle lifeline heavy dashed, an active one
    /// solid.
    #[default]
    Weighted,
    /// Every line light: an active lifeline and a thick edge heavy.
    Uniform,
    Ascii,
}

/// How a line is drawn.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Pen {
    pub dashed: bool,
    /// Rounded corners.
    pub round: bool,
    pub thick: bool,
    /// A line that connects (a lifeline, a message, an edge), not a box's or a frame's outline:
    /// heavy in the weighted style, double when also thick.
    pub link: bool,
}

impl Pen {
    pub const SOLID: Pen = Pen {
        dashed: false,
        round: false,
        thick: false,
        link: false,
    };
    pub const DASHED: Pen = Pen {
        dashed: true,
        ..Pen::SOLID
    };
    pub const ROUND: Pen = Pen {
        round: true,
        ..Pen::SOLID
    };
    /// A connecting line.
    pub const LINK: Pen = Pen {
        link: true,
        ..Pen::SOLID
    };
    /// A dotted connecting line.
    pub const LINK_DASHED: Pen = Pen {
        dashed: true,
        link: true,
        ..Pen::SOLID
    };
    /// A thick connecting line (`==>`).
    pub const THICK: Pen = Pen {
        thick: true,
        link: true,
        ..Pen::SOLID
    };

    /// The pen's bits for a cell with arms `dirs`.
    fn bits(self, dirs: u16, lines: Lines) -> u16 {
        let flags = (if self.dashed { DASHED } else { 0 }) | if self.round { ROUND } else { 0 };
        if lines != Lines::Weighted {
            return dirs | flags | if self.thick { THICK } else { 0 };
        }
        dirs | flags | weights(dirs, self.weight())
    }

    /// Its weight in the weighted style, as [`WEIGHTS`] packs one arm's.
    fn weight(self) -> u16 {
        match (self.link, self.thick) {
            (false, _) => 0,
            (true, false) => 1,
            (true, true) => 2,
        }
    }
}

/// Weight `weight` on each arm of `dirs`, as [`WEIGHTS`] packs it.
fn weights(dirs: u16, weight: u16) -> u16 {
    (0..4)
        .filter(|i| dirs & (1 << i) != 0)
        .fold(0, |w, i| w | weight << (WEIGHTS + 2 * i))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Cell {
    Empty,
    Text(char, StyleKey, InlineStyle),
    /// The columns after the first of a wide character (two for most, three for a few, such as
    /// U+17D8).
    Wide,
    Lines(u16, StyleKey),
}

/// Label text from the block's source, as written: `len` bytes from byte `at` of the source,
/// from `(row, col)` on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Found {
    pub row: u32,
    pub col: u32,
    pub at: u32,
    pub len: u32,
}

#[derive(Debug)]
pub struct Canvas {
    width: usize,
    cells: Vec<Cell>,
    over: bool,
    lines: Lines,
    /// Where labels went, for search; text written over later may have replaced some.
    pub found: Vec<Found>,
    /// The inline markup on text written while it is set: a class member's UML classifier.
    pub inline: InlineStyle,
}

impl Canvas {
    pub fn new(width: usize, lines: Lines) -> Self {
        Self {
            width: width.max(1),
            cells: Vec::new(),
            over: false,
            lines,
            found: Vec::new(),
            inline: InlineStyle::NONE,
        }
    }

    pub fn width(&self) -> usize {
        self.width
    }

    /// The style its lines are drawn in.
    pub fn lines(&self) -> Lines {
        self.lines
    }

    pub fn height(&self) -> usize {
        self.cells.len() / self.width
    }

    pub fn cells(&self) -> usize {
        self.cells.len()
    }

    /// Whether something was drawn on a row that would have taken it past the most cells it may have:
    /// that row isn't there, and the diagram is too big to show.
    pub fn is_over(&self) -> bool {
        self.over
    }

    /// Make sure rows `..=row` exist; `false` when that is more than [`MAX_CELLS`] (SEC-002).
    fn reach(&mut self, row: usize) -> bool {
        let need = row.saturating_add(1).saturating_mul(self.width);
        if need <= self.cells.len() {
            return true;
        }
        if need > MAX_CELLS {
            self.over = true;
            return false;
        }
        self.cells.resize(need, Cell::Empty);
        true
    }

    /// Add blank rows up to `rows`; `false` when they are more than the canvas may have.
    pub fn grow(&mut self, rows: usize) -> bool {
        rows == 0 || self.reach(rows - 1)
    }

    fn at(&mut self, row: usize, col: usize) -> Option<&mut Cell> {
        if col >= self.width || !self.reach(row) {
            return None;
        }
        self.cells.get_mut(row * self.width + col)
    }

    fn bits(&mut self, row: usize, col: usize, bits: u16, key: StyleKey) {
        if let Some(cell) = self.at(row, col) {
            *cell = match *cell {
                Cell::Lines(b, k) => Cell::Lines(b | bits, k),
                Cell::Empty => Cell::Lines(bits, key),
                text => text,
            };
        }
    }

    /// A horizontal line over columns `from..=to` of `row`.
    pub fn hline(&mut self, row: usize, from: usize, to: usize, pen: Pen, key: StyleKey) {
        let (a, b) = (from.min(to), from.max(to));
        for col in a..=b {
            let mut dirs = 0;
            if col > a {
                dirs |= LEFT;
            }
            if col < b {
                dirs |= RIGHT;
            }
            self.bits(row, col, pen.bits(dirs, self.lines), key);
        }
    }

    /// A vertical line over rows `from..=to` of `col`.
    pub fn vline(&mut self, col: usize, from: usize, to: usize, pen: Pen, key: StyleKey) {
        let (a, b) = (from.min(to), from.max(to));
        for row in a..=b {
            let mut dirs = 0;
            if row > a {
                dirs |= UP;
            }
            if row < b {
                dirs |= DOWN;
            }
            self.bits(row, col, pen.bits(dirs, self.lines), key);
        }
    }

    /// A box with corners at `(top, left)` and `(bottom, right)`.
    pub fn rect(
        &mut self,
        top: usize,
        left: usize,
        bottom: usize,
        right: usize,
        pen: Pen,
        key: StyleKey,
    ) {
        self.hline(top, left, right, pen, key);
        self.hline(bottom, left, right, pen, key);
        self.vline(left, top, bottom, pen, key);
        self.vline(right, top, bottom, pen, key);
    }

    /// Mark the lines in column `col` over rows `from..=to` active: an active lifeline, heavy in
    /// the uniform style and solid in the weighted one, where an idle lifeline is dashed.
    pub fn thicken(&mut self, col: usize, from: usize, to: usize) {
        let weighted = self.lines == Lines::Weighted;
        for row in from..=to {
            if let Some(Cell::Lines(bits, _)) = self.at(row, col) {
                if weighted {
                    *bits = (*bits & !DASHED) | weights(*bits & UP_DOWN, 1);
                } else {
                    *bits |= HEAVY;
                }
            }
        }
    }

    /// Extend the line at `(row, col)` one way in `pen`, as a corner reaching up into a label
    /// above it: `(up, down, left, right)`. Nothing happens where there is no line.
    pub fn extend(&mut self, row: usize, col: usize, way: (bool, bool, bool, bool), pen: Pen) {
        let dirs = (if way.0 { UP } else { 0 })
            | (if way.1 { DOWN } else { 0 })
            | (if way.2 { LEFT } else { 0 })
            | if way.3 { RIGHT } else { 0 };
        // the arm and its weight only: a dashed pen doesn't make the cell's other lines dashed
        let bits = match self.lines {
            Lines::Weighted => dirs | weights(dirs, pen.weight()),
            _ => dirs,
        };
        if let Some(Cell::Lines(b, _)) = self.at(row, col) {
            *b |= bits;
        }
    }

    /// Write `text` from `col`, over whatever is there; it stops at the right edge. Returns the
    /// column after it.
    pub fn text(&mut self, row: usize, col: usize, text: &str, key: StyleKey) -> usize {
        self.write(row, col, text, |_| key).0
    }

    /// [`text`](Self::text) for label text, noting where it went when it is from the source.
    pub fn label(&mut self, row: usize, col: usize, text: &Text, key: StyleKey) -> usize {
        self.label_keyed(row, col, text, |_| key)
    }

    /// [`label`](Self::label), each character in the style `key` gives the byte it starts at.
    pub fn label_keyed(
        &mut self,
        row: usize,
        col: usize,
        text: &Text,
        key: impl FnMut(usize) -> StyleKey,
    ) -> usize {
        let (end, bytes) = self.write(row, col, text, key);
        if let Some(o) = text.origin {
            let len = o.len.min(bytes as u32);
            if len > 0 {
                self.found.push(Found {
                    row: row as u32,
                    col: col as u32,
                    at: o.at,
                    len,
                });
            }
        }
        end
    }

    /// Whether row `row` shows `text` from `col` on, as [`text`](Self::text) wrote it.
    pub fn holds(&self, row: usize, col: usize, text: &str) -> bool {
        let Some(cells) = self.cells.get(row * self.width..(row + 1) * self.width) else {
            return false;
        };
        let mut col = col;
        for c in text.chars() {
            let w = c.width().unwrap_or(0);
            if w == 0 {
                continue;
            }
            if !matches!(cells.get(col), Some(Cell::Text(t, ..)) if *t == c) {
                return false;
            }
            col += w;
        }
        true
    }

    /// [`text`](Self::text), returning the column after it and the bytes of `text` written.
    fn write(
        &mut self,
        row: usize,
        col: usize,
        text: &str,
        mut key: impl FnMut(usize) -> StyleKey,
    ) -> (usize, usize) {
        if !self.reach(row) {
            return (col, 0);
        }
        let base = row * self.width;
        let mut col = col;
        let mut bytes = text.len();
        for (i, c) in text.char_indices() {
            let w = c.width().unwrap_or(0);
            if w == 0 {
                continue;
            }
            if col + w > self.width {
                bytes = i;
                break;
            }
            for k in 0..w {
                self.clear(base, col + k);
            }
            self.cells[base + col] = Cell::Text(c, key(i), self.inline);
            for k in 1..w {
                self.cells[base + col + k] = Cell::Wide;
            }
            col += w;
        }
        (col, bytes)
    }

    /// Empty the character the cell at `base + col` is part of, every column of it, when it is
    /// wider than one: writing over part of one must not leave the rest, or the row would come
    /// out wider than the canvas. `base` is the row's first cell, and the row exists.
    fn clear(&mut self, base: usize, col: usize) {
        let row = &mut self.cells[base..base + self.width];
        let mut start = col;
        while start > 0 && row[start] == Cell::Wide {
            start -= 1;
        }
        let wide = matches!(row[start], Cell::Text(c, ..) if c.width().unwrap_or(0) > 1);
        if !wide && start == col {
            return;
        }
        row[start] = Cell::Empty;
        for cell in row[start + 1..]
            .iter_mut()
            .take_while(|c| **c == Cell::Wide)
        {
            *cell = Cell::Empty;
        }
    }

    /// `c` in every column of `from..to` on `row`, as [`text`](Self::text) would write it: a
    /// gantt bar.
    pub fn fill(&mut self, row: usize, from: usize, to: usize, c: char, key: StyleKey) {
        if c.width() != Some(1) {
            let mut buf = [0; 4];
            let s = c.encode_utf8(&mut buf);
            let mut col = from;
            while col < to {
                let next = self.text(row, col, s, key);
                if next == col {
                    break;
                }
                col = next;
            }
            return;
        }
        if !self.reach(row) {
            return;
        }
        let base = row * self.width;
        for col in from..to.min(self.width) {
            self.clear(base, col);
            self.cells[base + col] = Cell::Text(c, key, self.inline);
        }
    }

    /// One glyph, as text.
    pub fn glyph(&mut self, row: usize, col: usize, c: char, key: StyleKey) {
        let mut buf = [0; 4];
        self.text(row, col, c.encode_utf8(&mut buf), key);
    }

    /// Row `row` as pieces of one style each, with the inline markup on them, trailing blanks
    /// left out. `blank` styles the gaps.
    pub fn pieces(
        &self,
        row: usize,
        blank: StyleKey,
        emit: &mut impl FnMut(&str, usize, (StyleKey, InlineStyle)),
    ) {
        let cells = &self.cells[row * self.width..(row + 1) * self.width];
        let end = cells
            .iter()
            .rposition(|c| *c != Cell::Empty)
            .map_or(0, |i| i + 1);
        let mut buf = String::new();
        let mut cols = 0;
        let none = InlineStyle::NONE;
        let mut key = (blank, none);
        for cell in &cells[..end] {
            let (c, k) = match *cell {
                Cell::Empty => (' ', (blank, none)),
                Cell::Text(c, k, inline) => (c, (k, inline)),
                Cell::Wide => continue,
                Cell::Lines(bits, k) => (glyph(bits, self.lines), (k, none)),
            };
            if k != key && !buf.is_empty() {
                emit(&buf, cols, key);
                buf.clear();
                cols = 0;
            }
            key = k;
            buf.push(c);
            cols += c.width().unwrap_or(1);
        }
        if !buf.is_empty() {
            emit(&buf, cols, key);
        }
    }

    /// Row `row` as plain text, for tests.
    pub fn row_text(&self, row: usize) -> String {
        let mut out = String::new();
        self.pieces(row, StyleKey::DiagramLine, &mut |t, _, _| out.push_str(t));
        out
    }
}

/// An arm's weight in [`BOX`]'s index: none, light, heavy, double.
const L: u8 = 1;
const H: u8 = 2;
const D: u8 = 3;

/// The solid glyphs of Box Drawing (U+2500–257F) by their arms' weights, `[up, down, left,
/// right]`; the dashes, arcs and diagonals aside.
const GLYPHS: &[(char, [u8; 4])] = &[
    ('─', [0, 0, L, L]),
    ('━', [0, 0, H, H]),
    ('│', [L, L, 0, 0]),
    ('┃', [H, H, 0, 0]),
    ('┌', [0, L, 0, L]),
    ('┍', [0, L, 0, H]),
    ('┎', [0, H, 0, L]),
    ('┏', [0, H, 0, H]),
    ('┐', [0, L, L, 0]),
    ('┑', [0, L, H, 0]),
    ('┒', [0, H, L, 0]),
    ('┓', [0, H, H, 0]),
    ('└', [L, 0, 0, L]),
    ('┕', [L, 0, 0, H]),
    ('┖', [H, 0, 0, L]),
    ('┗', [H, 0, 0, H]),
    ('┘', [L, 0, L, 0]),
    ('┙', [L, 0, H, 0]),
    ('┚', [H, 0, L, 0]),
    ('┛', [H, 0, H, 0]),
    ('├', [L, L, 0, L]),
    ('┝', [L, L, 0, H]),
    ('┞', [H, L, 0, L]),
    ('┟', [L, H, 0, L]),
    ('┠', [H, H, 0, L]),
    ('┡', [H, L, 0, H]),
    ('┢', [L, H, 0, H]),
    ('┣', [H, H, 0, H]),
    ('┤', [L, L, L, 0]),
    ('┥', [L, L, H, 0]),
    ('┦', [H, L, L, 0]),
    ('┧', [L, H, L, 0]),
    ('┨', [H, H, L, 0]),
    ('┩', [H, L, H, 0]),
    ('┪', [L, H, H, 0]),
    ('┫', [H, H, H, 0]),
    ('┬', [0, L, L, L]),
    ('┭', [0, L, H, L]),
    ('┮', [0, L, L, H]),
    ('┯', [0, L, H, H]),
    ('┰', [0, H, L, L]),
    ('┱', [0, H, H, L]),
    ('┲', [0, H, L, H]),
    ('┳', [0, H, H, H]),
    ('┴', [L, 0, L, L]),
    ('┵', [L, 0, H, L]),
    ('┶', [L, 0, L, H]),
    ('┷', [L, 0, H, H]),
    ('┸', [H, 0, L, L]),
    ('┹', [H, 0, H, L]),
    ('┺', [H, 0, L, H]),
    ('┻', [H, 0, H, H]),
    ('┼', [L, L, L, L]),
    ('┽', [L, L, H, L]),
    ('┾', [L, L, L, H]),
    ('┿', [L, L, H, H]),
    ('╀', [H, L, L, L]),
    ('╁', [L, H, L, L]),
    ('╂', [H, H, L, L]),
    ('╃', [H, L, H, L]),
    ('╄', [H, L, L, H]),
    ('╅', [L, H, H, L]),
    ('╆', [L, H, L, H]),
    ('╇', [H, L, H, H]),
    ('╈', [L, H, H, H]),
    ('╉', [H, H, H, L]),
    ('╊', [H, H, L, H]),
    ('╋', [H, H, H, H]),
    ('═', [0, 0, D, D]),
    ('║', [D, D, 0, 0]),
    ('╒', [0, L, 0, D]),
    ('╓', [0, D, 0, L]),
    ('╔', [0, D, 0, D]),
    ('╕', [0, L, D, 0]),
    ('╖', [0, D, L, 0]),
    ('╗', [0, D, D, 0]),
    ('╘', [L, 0, 0, D]),
    ('╙', [D, 0, 0, L]),
    ('╚', [D, 0, 0, D]),
    ('╛', [L, 0, D, 0]),
    ('╜', [D, 0, L, 0]),
    ('╝', [D, 0, D, 0]),
    ('╞', [L, L, 0, D]),
    ('╟', [D, D, 0, L]),
    ('╠', [D, D, 0, D]),
    ('╡', [L, L, D, 0]),
    ('╢', [D, D, L, 0]),
    ('╣', [D, D, D, 0]),
    ('╤', [0, L, D, D]),
    ('╥', [0, D, L, L]),
    ('╦', [0, D, D, D]),
    ('╧', [L, 0, D, D]),
    ('╨', [D, 0, L, L]),
    ('╩', [D, 0, D, D]),
    ('╪', [L, L, D, D]),
    ('╫', [D, D, L, L]),
    ('╬', [D, D, D, D]),
    ('╴', [0, 0, L, 0]),
    ('╵', [L, 0, 0, 0]),
    ('╶', [0, 0, 0, L]),
    ('╷', [0, L, 0, 0]),
    ('╸', [0, 0, H, 0]),
    ('╹', [H, 0, 0, 0]),
    ('╺', [0, 0, 0, H]),
    ('╻', [0, H, 0, 0]),
    ('╼', [0, 0, L, H]),
    ('╽', [L, H, 0, 0]),
    ('╾', [0, 0, H, L]),
    ('╿', [H, L, 0, 0]),
];

/// [`GLYPHS`] by `up + 4 down + 16 left + 64 right`; `\0` where Box Drawing has no glyph.
static BOX: [char; 256] = {
    let mut out = ['\0'; 256];
    let mut i = 0;
    while i < GLYPHS.len() {
        let (c, [u, d, l, r]) = GLYPHS[i];
        out[u as usize + 4 * d as usize + 16 * l as usize + 64 * r as usize] = c;
        i += 1;
    }
    out
};

/// A solid box-drawing glyph drawn light, its arms kept (`┰` → `┬`, `╋` → `┼`); anything
/// else as it is: for tests that read a drawing back by its light glyphs.
#[cfg(test)]
pub fn light(c: char) -> char {
    match GLYPHS.iter().find(|g| g.0 == c) {
        Some((_, arms)) => {
            let at = arms.iter().enumerate();
            BOX[at
                .map(|(k, &a)| usize::from(a.min(L)) << (2 * k))
                .sum::<usize>()]
        }
        None => c,
    }
}

/// The weighted style's glyph for a cell's line bits: each arm as heavy as the heaviest line
/// drawn along it. Where Box Drawing has no glyph for the mix (heavy beside double), heavy
/// arms are drawn light, then double ones.
fn weighted(bits: u16) -> char {
    let arm = |i: u16| -> u8 {
        if bits & (1 << i) == 0 {
            return 0;
        }
        match (bits >> (WEIGHTS + 2 * i)) & 3 {
            0 => L,
            1 => H,
            _ => D,
        }
    };
    let mut arms = [arm(0), arm(1), arm(2), arm(3)];
    // a line's end: its one arm drawn across the cell
    match arms {
        [0, 0, 0, 0] => return ' ',
        [u, d, 0, 0] => arms = [u.max(d), u.max(d), 0, 0],
        [0, 0, l, r] => arms = [0, 0, l.max(r), l.max(r)],
        _ => {}
    }
    if bits & DASHED != 0 {
        match arms {
            [L, L, 0, 0] => return '┆',
            [H, H, 0, 0] => return '┇',
            [0, 0, L, L] => return '┄',
            [0, 0, H, H] => return '┅',
            _ => {}
        }
    }
    if bits & ROUND != 0 {
        match arms {
            [0, L, 0, L] => return '╭',
            [0, L, L, 0] => return '╮',
            [L, 0, 0, L] => return '╰',
            [L, 0, L, 0] => return '╯',
            _ => {}
        }
    }
    let at = |a: [u8; 4]| {
        BOX[a[0] as usize + 4 * a[1] as usize + 16 * a[2] as usize + 64 * a[3] as usize]
    };
    let lighter = |a: [u8; 4], from: u8| a.map(|w| if w == from { L } else { w });
    [arms, lighter(arms, H), lighter(lighter(arms, H), D)]
        .into_iter()
        .map(at)
        .find(|&c| c != '\0')
        .unwrap_or(' ')
}

/// The glyph for a heavy vertical line with light lines joining it.
fn heavy(dirs: u16, ascii: bool) -> char {
    let (v, h) = (dirs & (UP | DOWN), dirs & (LEFT | RIGHT));
    if ascii {
        return if h == 0 { '#' } else { '+' };
    }
    match (v, h) {
        (_, 0) => '┃',
        (UP_DOWN, RIGHT) => '┝',
        (UP_DOWN, LEFT) => '┥',
        (UP_DOWN, _) => '┿',
        (DOWN, RIGHT) => '┎',
        (DOWN, LEFT) => '┒',
        (DOWN, _) => '┰',
        (_, RIGHT) => '┖',
        (_, LEFT) => '┚',
        _ => '┸',
    }
}

/// The glyph for a cell whose lines are all heavy.
fn thick(dirs: u16, ascii: bool) -> char {
    let vertical = dirs & !(UP | DOWN) == 0;
    let horizontal = dirs & !(LEFT | RIGHT) == 0;
    if ascii {
        return match () {
            _ if vertical => '|',
            _ if horizontal => '=',
            _ => '+',
        };
    }
    match dirs {
        _ if vertical => '┃',
        _ if horizontal => '━',
        d if d == DOWN | RIGHT => '┏',
        d if d == DOWN | LEFT => '┓',
        d if d == UP | RIGHT => '┗',
        d if d == UP | LEFT => '┛',
        d if d == UP | DOWN | RIGHT => '┣',
        d if d == UP | DOWN | LEFT => '┫',
        d if d == DOWN | LEFT | RIGHT => '┳',
        d if d == UP | LEFT | RIGHT => '┻',
        _ => '╋',
    }
}

/// The glyph for a cell's line bits.
fn glyph(bits: u16, lines: Lines) -> char {
    let ascii = match lines {
        Lines::Weighted => return weighted(bits),
        Lines::Uniform => false,
        Lines::Ascii => true,
    };
    let dashed = bits & DASHED != 0;
    let round = bits & ROUND != 0;
    let dirs = bits & (UP | DOWN | LEFT | RIGHT);
    let vertical = dirs & !(UP | DOWN) == 0;
    let horizontal = dirs & !(LEFT | RIGHT) == 0;
    if bits & HEAVY != 0 && dirs & (UP | DOWN) != 0 {
        return heavy(dirs, ascii);
    }
    if bits & THICK != 0 && dirs != 0 {
        return thick(dirs, ascii);
    }
    if ascii {
        return match () {
            _ if dirs == 0 => ' ',
            _ if vertical => {
                if dashed {
                    ':'
                } else {
                    '|'
                }
            }
            _ if horizontal => {
                if dashed {
                    '.'
                } else {
                    '-'
                }
            }
            _ => '+',
        };
    }
    match dirs {
        0 => ' ',
        _ if vertical => {
            if dashed {
                '┆'
            } else {
                '│'
            }
        }
        _ if horizontal => {
            if dashed {
                '┄'
            } else {
                '─'
            }
        }
        d if d == DOWN | RIGHT => {
            if round {
                '╭'
            } else {
                '┌'
            }
        }
        d if d == DOWN | LEFT => {
            if round {
                '╮'
            } else {
                '┐'
            }
        }
        d if d == UP | RIGHT => {
            if round {
                '╰'
            } else {
                '└'
            }
        }
        d if d == UP | LEFT => {
            if round {
                '╯'
            } else {
                '┘'
            }
        }
        d if d == UP | DOWN | RIGHT => '├',
        d if d == UP | DOWN | LEFT => '┤',
        d if d == DOWN | LEFT | RIGHT => '┬',
        d if d == UP | LEFT | RIGHT => '┴',
        _ => '┼',
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const K: StyleKey = StyleKey::DiagramLine;
    const U: Lines = Lines::Uniform;
    const W: Lines = Lines::Weighted;

    fn rows(c: &Canvas) -> Vec<String> {
        (0..c.height()).map(|r| c.row_text(r)).collect()
    }

    /// Whatever is drawn past the most cells is left out, and said (SEC-002).
    #[test]
    fn a_canvas_never_holds_more_than_it_may() {
        let width = 1_000;
        let last = MAX_CELLS / width - 1;
        let draws: [fn(&mut Canvas, usize); 5] = [
            |c, row| c.hline(row, 0, 5, Pen::SOLID, K),
            |c, row| c.vline(3, row, row, Pen::SOLID, K),
            |c, row| assert!(c.text(row, 0, "text", K) <= 4),
            |c, row| c.fill(row, 0, 5, '█', K),
            |c, row| c.fill(row, 0, 5, '令', K),
        ];
        for draw in draws {
            let mut c = Canvas::new(width, U);
            draw(&mut c, last);
            assert!(!c.is_over());
            assert_eq!(c.cells(), MAX_CELLS);
            for row in [last + 1, usize::MAX] {
                let mut c = Canvas::new(width, U);
                draw(&mut c, row);
                assert!(c.is_over());
                assert_eq!(c.cells(), 0);
            }
        }
        let mut c = Canvas::new(width, U);
        assert!(c.grow(0) && c.grow(last + 1) && !c.grow(last + 2));
        assert!(c.is_over());
        assert_eq!(c.height(), last + 1);
    }

    /// Every light and heavy mix Box Drawing has is in the table once, so no glyph was typed in
    /// another's place: each combination of two to four arms, light or heavy, has one.
    #[test]
    fn the_table_has_each_mix_once() {
        let mut seen = std::collections::HashSet::new();
        for (c, arms) in GLYPHS {
            assert!(seen.insert(*arms), "{c} repeats {arms:?}");
        }
        for i in 0..81u32 {
            let arms: [u8; 4] = std::array::from_fn(|k| (i / 3u32.pow(k as u32) % 3) as u8);
            if arms.iter().filter(|&&a| a > 0).count() >= 2 {
                let at = arms
                    .iter()
                    .enumerate()
                    .map(|(k, &a)| a as usize * 4usize.pow(k as u32));
                assert_ne!(BOX[at.sum::<usize>()], '\0', "{arms:?}");
            }
        }
    }

    /// Light lines draw the same in both styles: frames, boxes, notes and gantt's grid.
    #[test]
    fn light_lines_draw_as_in_the_uniform_style() {
        let draw = |lines| {
            let mut c = Canvas::new(7, lines);
            c.rect(0, 0, 4, 6, Pen::SOLID, K);
            c.rect(1, 1, 3, 3, Pen::ROUND, K);
            c.vline(2, 0, 4, Pen::SOLID, K);
            c.hline(2, 0, 6, Pen::DASHED, K);
            c.vline(5, 1, 3, Pen::DASHED, K);
            rows(&c)
        };
        assert_eq!(draw(W), draw(U));
    }

    #[test]
    fn links_are_heavy_and_join_light_boxes() {
        let mut c = Canvas::new(7, W);
        // a box, a lifeline from its bottom through a frame's edge, a message off it
        c.rect(0, 0, 2, 4, Pen::ROUND, K);
        c.vline(2, 2, 7, Pen::LINK_DASHED, K);
        c.hline(4, 0, 6, Pen::SOLID, K);
        c.hline(6, 2, 5, Pen::LINK, K);
        c.thicken(2, 6, 7);
        assert_eq!(
            rows(&c),
            [
                "╭───╮",
                "│   │",
                "╰─┰─╯",
                "  ┇",
                "──╂────",
                "  ┇",
                "  ┣━━━",
                "  ┃"
            ]
        );
        // dotted and thick links
        let mut c = Canvas::new(3, W);
        c.hline(0, 0, 2, Pen::LINK_DASHED, K);
        c.hline(1, 0, 2, Pen::THICK, K);
        c.vline(1, 1, 2, Pen::LINK, K);
        // no glyph mixes heavy with double: the heavy arm drawn light
        assert_eq!(rows(&c), ["┅┅┅", "═╤═", " ┃"]);
        // a label's line reaching up keeps its weight
        let mut c = Canvas::new(3, W);
        c.hline(1, 0, 2, Pen::LINK, K);
        c.extend(1, 1, (true, false, false, false), Pen::LINK);
        assert_eq!(rows(&c)[1], "━┻━");
    }

    #[test]
    fn crossing_lines_join() {
        let mut c = Canvas::new(5, U);
        c.rect(0, 0, 2, 4, Pen::SOLID, K);
        c.vline(2, 0, 2, Pen::SOLID, K);
        c.hline(1, 0, 4, Pen::SOLID, K);
        assert_eq!(rows(&c), ["┌─┬─┐", "├─┼─┤", "└─┴─┘"]);
    }

    #[test]
    fn heavy_lifelines_take_light_joins() {
        let mut c = Canvas::new(3, U);
        c.vline(1, 0, 3, Pen::SOLID, K);
        c.hline(1, 1, 2, Pen::SOLID, K);
        c.hline(2, 0, 2, Pen::SOLID, K);
        c.thicken(1, 1, 3);
        assert_eq!(rows(&c), [" │", " ┝─", "─┿─", " ┃"]);
        let mut c = Canvas::new(1, Lines::Ascii);
        c.vline(0, 0, 1, Pen::SOLID, K);
        c.thicken(0, 0, 1);
        assert_eq!(rows(&c), ["#", "#"]);
    }

    #[test]
    fn rounded_dashed_and_ascii() {
        let mut c = Canvas::new(4, U);
        c.rect(0, 0, 1, 3, Pen::ROUND, K);
        assert_eq!(rows(&c), ["╭──╮", "╰──╯"]);
        let mut c = Canvas::new(3, U);
        c.hline(0, 0, 2, Pen::DASHED, K);
        assert_eq!(rows(&c), ["┄┄┄"]);
        let mut c = Canvas::new(3, Lines::Ascii);
        c.rect(0, 0, 1, 2, Pen::SOLID, K);
        assert_eq!(rows(&c), ["+-+", "+-+"]);
    }

    #[test]
    fn text_wins_and_wide_characters_take_two_cells() {
        let mut c = Canvas::new(6, U);
        c.hline(0, 0, 5, Pen::SOLID, K);
        assert_eq!(c.text(0, 1, "日x", StyleKey::DiagramLabel), 4);
        c.hline(0, 0, 5, Pen::SOLID, K);
        assert_eq!(rows(&c), ["─日x──"]);
        // past the edge is dropped
        assert_eq!(c.text(1, 4, "abc", K), 6);
        assert_eq!(c.row_text(1), "    ab");
    }

    #[test]
    fn writing_over_half_a_wide_character_clears_the_other_half() {
        let mut c = Canvas::new(4, U);
        c.text(0, 0, "日本", K);
        c.text(0, 1, "x", K);
        assert_eq!(c.row_text(0), " x本");
        c.text(0, 2, "y", K);
        assert_eq!(c.row_text(0), " xy");
        c.text(0, 0, "語", K);
        assert_eq!(c.row_text(0), "語y");
        // unicode-width counts a few characters as three columns
        let mut c = Canvas::new(5, U);
        assert_eq!(c.text(0, 0, "\u{17D8}ab", K), 5);
        c.text(0, 1, "x", K);
        assert_eq!(c.row_text(0), " x ab");
        // a fill over half of one clears the rest of it
        let mut c = Canvas::new(5, U);
        c.text(0, 1, "日", K);
        c.fill(0, 0, 2, '█', K);
        assert_eq!(c.row_text(0), "██");
        c.fill(0, 3, 9, '本', K);
        assert_eq!(c.row_text(0), "██ 本");
    }

    #[test]
    fn pieces_split_by_style_and_drop_trailing_blanks() {
        let mut c = Canvas::new(8, U);
        c.text(0, 0, "ab", StyleKey::DiagramLabel);
        c.hline(0, 3, 4, Pen::SOLID, K);
        let mut got = Vec::new();
        c.pieces(0, K, &mut |t, w, (k, _)| got.push((t.to_owned(), w, k)));
        assert_eq!(
            got,
            [
                ("ab".to_owned(), 2, StyleKey::DiagramLabel),
                (" ──".to_owned(), 3, K)
            ]
        );
    }
}
