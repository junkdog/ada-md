//! What can be decoded underlined, without `a` pressed (ACT-042): by `underline_decodable`, encoded data and text
//! written with escapes, or all that `a` labels ([`picker`](super::picker) finds both).
//!
//! No frame waits for it. The event loop looks at the rows of the frame it has just drawn, and draws another when
//! they have something ([`State::find_decodable`]). Each search unit is looked in once and what is in it kept, so a
//! line's scroll looks at the lines that came into view alone; more than [`AT_ONCE`] of them goes to another
//! thread ([`Look`]). What a relayout or a reload moves is found again before its frame, so that no underline goes
//! out and comes back.
//!
//! Beside the units, the cells to underline are kept for each row looked at, for [`Decodable::on_row`]: a frame
//! only patches them.

use std::collections::HashMap;
use std::ops::Range;

use foldhash::fast::FixedState;

use super::picker::{self, Kind, PemBlock, Plain, Starts};
use super::{Cmd, Computed, Document, Msg, State};
use crate::config::Underline;
use crate::doc::{CodeId, LineRange, UnitId};
use crate::encoded::Room;
use crate::layout::{self, Layout, RowKind, WindowCol, wrap};
use crate::order;
use crate::search::{self, Cells, UnitTexts};

/// The most text looked in between two frames, in bytes: ~0.15 ms of one-line JSON, the slowest. A screen of
/// code has a tenth of it.
pub const AT_ONCE: usize = 32 << 10;

/// The most text a unit is looked in with, as `a` has it.
const MAX_UNIT: usize = 8 << 20;

/// Rows and units looked at past this many are forgotten but for the screen's.
const KEPT: usize = 4096;

/// Letters of base64 in a row that may be a line of PEM.
const PEM_RUN: usize = 40;

/// How often what was found may be missing in the text as it is held before the rest is let go.
const MAX_MISSED: usize = 64;

type Map<K, V> = HashMap<K, V, FixedState>;

/// Bytes of a unit, in order and apart.
pub type Found = Box<[Range<u32>]>;

/// What was looked at of a document, and what it has to underline.
#[derive(Debug, Default)]
pub struct Decodable {
    /// What it was looked at for.
    which: Underline,
    /// What each unit looked in has; none while another thread looks in it.
    units: Map<UnitId, Option<Found>>,
    /// The cells to underline on each row looked at, on the layout as it is.
    rows: Map<u32, Box<[Cells]>>,
    /// The units of each code block that is minified code or dense XML, underlined whole.
    dense: Map<CodeId, Option<Range<UnitId>>>,
    /// Counts up as all is forgotten: what another thread looked for before is none of it.
    asked: u64,
    /// The last lines looked at may be some of a block of PEM: a short last one goes with them.
    in_pem: bool,
    /// Rows that had something were laid out again: found again before the next frame.
    again: bool,
}

impl Decodable {
    /// The cells to underline on row `row` for `which`.
    pub fn on_row(&self, which: Underline, row: u32) -> &[Cells] {
        match which != Underline::Off && which == self.which {
            true => self.rows.get(&row).map_or(&[], |cells| cells),
            false => &[],
        }
    }

    /// The document was laid out again: what its units have stays.
    pub(super) fn laid_out_again(&mut self) {
        self.again |= self.shows();
        self.rows.clear();
    }

    /// This takes the place of `old`, of the same file as it was.
    pub(super) fn replaces(&mut self, old: &Decodable) {
        self.again |= old.shows();
    }

    /// The document grew: a block of code may be dense now, or none any more.
    pub(super) fn grew(&mut self) {
        self.dense.clear();
    }

    /// Whether it has anything to look at again before the next frame, asked once.
    pub(super) fn take_again(&mut self) -> bool {
        std::mem::take(&mut self.again)
    }

    /// Forget all of it, to look for `which`.
    fn restart(&mut self, which: Underline) {
        *self = Decodable {
            which,
            asked: self.asked + 1,
            ..Decodable::default()
        };
    }

    fn shows(&self) -> bool {
        self.rows.values().any(|cells| !cells.is_empty())
    }
}

/// Lines another thread looks in, more than a frame may wait for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Look {
    doc_gen: u64,
    asked: u64,
    all: bool,
    kind: Kind,
    lines: Vec<Line>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Line {
    unit: UnitId,
    text: String,
    /// The lines it is on as the document holds them, where they aren't it.
    held: Option<String>,
    is_markup: bool,
}

impl Look {
    pub fn run(self) -> Msg {
        let room = Room::default();
        let found = self.lines.iter().map(|line| {
            let what = (self.kind, self.all, line.is_markup);
            let found = find(&line.text, line.held.as_deref(), what, &[], &room);
            (line.unit, found)
        });
        Msg::DecodableFound {
            doc_gen: self.doc_gen,
            asked: self.asked,
            found: Computed(Some(found.collect())),
        }
    }
}

/// Where `text` has something to underline. `held` is the lines it is on, as the document holds them, for what
/// shows otherwise than it is written there, which `a` can't pick; `blocks` the PEM they have some of.
fn find(
    text: &str,
    held: Option<&str>,
    (kind, all, is_markup): (Kind, bool, bool),
    blocks: &[PemBlock],
    room: &Room,
) -> Found {
    let mut found = picker::underlined(kind, text, all, is_markup, room);
    if let Some(held) = held
        && !found.is_empty()
    {
        let plain = Plain::of(held);
        let plain = plain.as_ref().map_or("", |plain| &plain.text).as_bytes();
        let (mut from, mut missed) = (0, 0);
        found.retain(|(range, is_pem)| {
            let value = &text[range.clone()];
            if missed < MAX_MISSED
                && let Some(at) = memchr::memmem::find(&plain[from..], value.as_bytes())
            {
                from += at;
                return true;
            }
            missed += 1;
            // a paragraph has a block's lines as one
            *is_pem && blocks.iter().any(|block| block.is(value))
        });
    }
    joined(found.into_iter().map(|(range, _)| range))
}

/// `ranges`, in the order of their starts, those that touch as one.
fn joined(ranges: impl Iterator<Item = Range<usize>>) -> Found {
    let mut out: Vec<Range<u32>> = Vec::new();
    for range in ranges {
        let range = range.start as u32..range.end as u32;
        match out.last_mut() {
            Some(last) if range.start <= last.end => last.end = last.end.max(range.end),
            _ => out.push(range),
        }
    }
    out.into()
}

/// Whether `text` may be a line of a block of PEM: its first or last, or one with a long run of base64.
fn may_be_pem(text: &str) -> bool {
    let is_letter = |b: &u8| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'/');
    text.len() >= PEM_RUN
        && (text.as_bytes().split(|b| !is_letter(b))).any(|run| run.len() >= PEM_RUN)
        || memchr::memmem::find(text.as_bytes(), b"-----").is_some()
}

/// The code block row `row` shows a line of.
fn block_on(layout: &Layout, row: u32) -> Option<CodeId> {
    match layout.get_row(row)?.kind {
        RowKind::Code { block, .. } => Some(block),
        _ => None,
    }
}

/// The lines of the document that unit `unit`, with segment `seg` of `layout`, is on, rows off the screen too.
fn lines_of(layout: &Layout, unit: UnitId, seg: usize) -> LineRange {
    let src = |i: usize| {
        let row = layout.get_row(layout.seg_row(i));
        row.map_or(LineRange::NONE, |row| row.src)
    };
    let is_its = |i: &usize| layout.seg(*i).unit == unit;
    let before = (0..seg).rev().take_while(is_its);
    let after = (seg..layout.seg_count()).take_while(is_its);
    before
        .chain(after)
        .fold(LineRange::NONE, |all, i| all.union(src(i)))
}

/// A unit not looked in yet: a segment of it that is drawn, that one's row, and the lines it's on.
struct New {
    unit: UnitId,
    row: u32,
    lines: LineRange,
}

impl Decodable {
    /// Those of `drawn` that weren't looked at.
    fn unseen(&self, drawn: &[Range<u32>]) -> Vec<u32> {
        let drawn = drawn.iter().cloned().flatten();
        drawn.filter(|row| !self.rows.contains_key(row)).collect()
    }

    /// The units on `rows` that weren't looked in.
    fn new_units(&self, layout: &Layout, rows: &[u32]) -> Vec<New> {
        let mut new: Vec<New> = Vec::new();
        let is_file = layout.is_file();
        for &row in rows {
            for (i, seg) in layout.segs(layout.row_segs(row..row + 1)) {
                let unit = seg.unit;
                if self.units.contains_key(&unit) || new.iter().rev().any(|n| n.unit == unit) {
                    continue;
                }
                let lines = match is_file {
                    true => layout.get_row(row).map_or(LineRange::NONE, |r| r.src),
                    false => lines_of(layout, unit, i),
                };
                new.push(New { unit, row, lines });
            }
        }
        new
    }

    /// Look at the rows `drawn` that weren't yet, in no more than `at_once` bytes of them: whether any has
    /// something to underline, and the rest for another thread.
    fn look(
        &mut self,
        doc: &Document,
        drawn: &[Range<u32>],
        at_once: usize,
    ) -> (bool, Option<Look>) {
        let layout = &doc.layout;
        let mut rows = self.unseen(drawn);
        let mut new = self.new_units(layout, &rows);
        let texts_of = |new: &[New]| UnitTexts::of(&doc.doc, new.iter().map(|n| n.unit).collect());
        let mut texts = texts_of(&new);
        let kind = Kind::of(doc);
        // a view's lines are bytes in hex, none of them PEM
        let near_pem = self.in_pem;
        if !new.is_empty() {
            self.in_pem = !doc.is_view() && new.iter().any(|n| may_be_pem(texts.unit_text(n.unit)));
        }
        let src = |row: u32| layout.get_row(row).map_or(LineRange::NONE, |r| r.src);
        let all_lines = |new: &[New]| {
            new.iter()
                .fold(LineRange::NONE, |all, n| all.union(n.lines))
        };
        let mut lines = all_lines(&new);
        let mut blocks = Vec::new();
        if (near_pem || self.in_pem) && !new.is_empty() && !doc.is_view() {
            let on_screen =
                (drawn.iter().cloned().flatten()).fold(lines, |all, r| all.union(src(r)));
            blocks = Starts::of(doc, on_screen).map_or(Vec::new(), |s| picker::pem_blocks(doc, &s));
        }
        if !blocks.is_empty() {
            // lines looked at before the block's last had come, or its first was near
            let forgotten: Vec<u32> = (self.rows.iter())
                .filter(|(_, cells)| cells.is_empty())
                .map(|(&row, _)| row)
                .filter(|&row| blocks.iter().any(|b| b.lines.contains(src(row).start)))
                .collect();
            for row in forgotten {
                self.rows.remove(&row);
                for (_, seg) in layout.segs(layout.row_segs(row..row + 1)) {
                    self.units.remove(&seg.unit);
                }
            }
            rows = self.unseen(drawn);
            new = self.new_units(layout, &rows);
            texts = texts_of(&new);
            lines = all_lines(&new);
        }
        // what a note's text shows is written otherwise there, as a file's is where it has a tab
        let is_held_as_it_is = new.iter().all(|n| texts.is_as_written(n.unit));
        let starts = (!is_held_as_it_is)
            .then(|| Starts::of(doc, lines))
            .flatten();
        let all = self.which == Underline::All;
        let room = Room::default();
        let (mut left, mut later) = (at_once, Vec::new());
        let mut markup: Option<(CodeId, bool)> = None;
        for New { unit, row, lines } in new {
            let text = texts.unit_text(unit);
            let block = block_on(layout, row);
            let dense = block.filter(|_| all).and_then(|block| {
                let code = || search::code_with(&doc.doc, block, unit);
                let dense = || Some(picker::dense_in(doc, code()?)?.units);
                self.dense.entry(block).or_insert_with(dense).clone()
            });
            if dense.is_some_and(|units| units.contains(&unit)) {
                let whole = std::iter::once(0..text.len()).filter(|line| !line.is_empty());
                self.units.insert(unit, Some(joined(whole)));
                continue;
            }
            let of_block = blocks.iter().find_map(|b| b.line_in(text, lines));
            // most often all there is
            if let Some(line) = &of_block
                && line.len() == text.trim().len()
            {
                let line = std::iter::once(line.clone());
                self.units.insert(unit, Some(joined(line)));
                continue;
            }
            if text.len() > MAX_UNIT {
                self.units.insert(unit, Some(Found::default()));
                continue;
            }
            let held = match texts.is_as_written(unit) {
                true => None,
                false => {
                    let held = starts.as_ref().and_then(|s| s.text.get(s.bytes(lines)?));
                    Some(held.unwrap_or(""))
                }
            };
            let is_markup = block.is_some_and(|block| match markup {
                Some((of, is)) if of == block => is,
                _ => {
                    let code = search::code_with(&doc.doc, block, unit);
                    markup.insert((block, code.is_some_and(picker::is_html))).1
                }
            });
            let Some(rest) = left.checked_sub(text.len()) else {
                self.units.insert(unit, None);
                later.push(Line {
                    unit,
                    text: text.to_owned(),
                    held: held.map(str::to_owned),
                    is_markup,
                });
                continue;
            };
            left = rest;
            let mut found = find(text, held, (kind, all, is_markup), &blocks, &room);
            if let Some(line) = of_block {
                let beside = found.iter().map(|r| r.start as usize..r.end as usize);
                let mut both: Vec<Range<usize>> = beside.chain([line]).collect();
                order::by_key(&mut both, |range| range.start as u64);
                found = joined(both.into_iter());
            }
            self.units.insert(unit, Some(found));
        }
        let shows = self.project(doc, &rows);
        let later = (!later.is_empty()).then_some(Look {
            doc_gen: doc.generation,
            asked: self.asked,
            all,
            kind,
            lines: later,
        });
        (shows, later)
    }

    /// Keep the cells that `rows` have to underline; whether there are any. A row with a unit that another
    /// thread looks in waits for it.
    fn project(&mut self, doc: &Document, rows: &[u32]) -> bool {
        let layout = &doc.layout;
        let segs_of = |row: u32| layout.segs(layout.row_segs(row..row + 1));
        // only those with something in them are measured
        let has_some =
            |unit: &UnitId| matches!(self.units.get(unit), Some(Some(found)) if !found.is_empty());
        let units = rows
            .iter()
            .flat_map(|&row| segs_of(row).map(|(_, seg)| seg.unit));
        let texts = UnitTexts::of(&doc.doc, units.filter(has_some).collect());
        let mut shows = false;
        for &row in rows {
            if segs_of(row).any(|(_, seg)| matches!(self.units.get(&seg.unit), Some(None))) {
                continue;
            }
            let cells = self.cells_on(layout, row, &texts);
            shows |= !cells.is_empty();
            self.rows.insert(row, cells);
        }
        shows
    }

    /// The cells to underline on `row`.
    fn cells_on(&self, layout: &Layout, row: u32, texts: &UnitTexts) -> Box<[Cells]> {
        let mut cells: Vec<Cells> = Vec::new();
        // the unit of the last cells, and which of its values they are of
        let mut last = None;
        for (_, seg) in layout.segs(layout.row_segs(row..row + 1)) {
            let Some(Some(found)) = self.units.get(&seg.unit) else {
                continue;
            };
            let from = found.partition_point(|range| range.end <= seg.start);
            if found.get(from).is_none_or(|range| range.start >= seg.end) {
                continue;
            }
            let window = match layout.row(row).kind {
                RowKind::Code { .. } if !layout.params.code_wrap => Some(WindowCol::new(seg.col)),
                RowKind::Diagram { x, .. } => Some(WindowCol::new(x.into())),
                _ => None,
            };
            let text = texts.unit_text(seg.unit);
            // a byte, and the columns from the segment's start to it: carried on from value to value
            let mut measured = (seg.start, 0);
            let mut col = |to: u32| {
                let piece = text.get(measured.0 as usize..to as usize);
                measured = (to, measured.1 + piece.map_or(0, wrap::text_width));
                seg.col.saturating_add(layout::line_cols(measured.1))
            };
            for (at, range) in found.iter().enumerate().skip(from) {
                if range.start >= seg.end {
                    break;
                }
                let cols = col(range.start.max(seg.start))..col(range.end.min(seg.end));
                match cells.last_mut() {
                    // what lies between two stretches of one, such as inline code's padding, is in too
                    Some(before) if last == Some((seg.unit, at)) => before.cols.end = cols.end,
                    _ => cells.push(Cells {
                        row,
                        cols,
                        at: 0,
                        hidden: false,
                        window,
                    }),
                }
                last = Some((seg.unit, at));
            }
        }
        cells.into()
    }

    /// Forget the rows and the units that aren't `drawn`, once there are many.
    fn trim(&mut self, layout: &Layout, drawn: &[Range<u32>]) {
        if self.rows.len() <= KEPT && self.units.len() <= KEPT {
            return;
        }
        self.rows
            .retain(|row, _| drawn.iter().any(|r| r.contains(row)));
        let segs = drawn
            .iter()
            .flat_map(|r| layout.segs(layout.row_segs(r.clone())));
        let on_screen: Vec<UnitId> = segs.map(|(_, seg)| seg.unit).collect();
        self.units.retain(|unit, _| on_screen.contains(unit));
    }
}

impl State {
    /// Look for what can be decoded on the rows drawn that weren't looked at yet, `at_once` bytes of them at most
    /// and the rest on another thread: whether a frame shows more now is `take_redraw`'s. Called with the
    /// frame out and nothing waiting; a replay's frames have all of it.
    pub fn find_decodable(&mut self, at_once: usize) -> Option<Cmd> {
        let which = self.config.underline;
        if which == Underline::Off || self.view.is_some() || self.layout_partial() || self.unread()
        {
            return None;
        }
        let drawn = self.drawn_rows();
        let doc = self.doc.as_mut()?;
        let mut of = std::mem::take(&mut doc.decodable);
        if of.which != which {
            of.restart(which);
        }
        let mut look = None;
        if !of.unseen(&drawn).is_empty() {
            of.trim(&doc.layout, &drawn);
            let (shows, later) = of.look(doc, &drawn, at_once);
            self.redraw |= shows;
            look = later;
        }
        doc.decodable = of;
        look.map(Cmd::FindDecodable)
    }

    /// What another thread [looked](Look) for. A recording has none of it, and its replay finds it itself.
    pub(super) fn decodable_found(
        &mut self,
        doc_gen: u64,
        asked: u64,
        found: Option<Vec<(UnitId, Found)>>,
    ) -> Option<Cmd> {
        let doc = self.doc_by_gen_mut(doc_gen)?;
        if doc.decodable.asked != asked {
            return None;
        }
        for (unit, found) in found? {
            // one forgotten meanwhile stays so
            if let Some(waits @ None) = doc.decodable.units.get_mut(&unit) {
                *waits = Some(found);
            }
        }
        self.find_decodable(AT_ONCE)
    }

    /// Look again for what a relayout or a reload moved, before its frame.
    pub(super) fn keep_decodable(&mut self) -> Option<Cmd> {
        let doc = self.doc.as_mut()?;
        match doc.decodable.take_again() {
            true => self.find_decodable(AT_ONCE),
            false => None,
        }
    }

    /// A commit's hash may be underlined now.
    pub(super) fn repo_found(&mut self, doc_gen: u64) {
        let Some(doc) = self.doc_by_gen_mut(doc_gen) else {
            return;
        };
        doc.in_repo = true;
        if doc.decodable.which == Underline::All {
            doc.decodable.restart(Underline::All);
        }
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use super::*;
    use crate::app::{Config, ScrollBy, Size, update};
    use crate::encoded::tests::{DER, JWT};
    use crate::geom::Rect;
    use crate::grid::Grid;
    use crate::source::Source;
    use crate::style::Modifier;
    use crate::text::Tail;
    use crate::theme::Theme;

    fn doc_loaded(path: &str, text: &str) -> Msg {
        Msg::DocLoaded {
            path: path.into(),
            mtime: None,
            text: text.into(),
            vault: crate::doc::Vault::None,
            embeds: Default::default(),
            doc: Computed(None),
        }
    }

    /// `text` as the file `path` on a `w`×`h` screen, nothing looked at yet.
    fn loaded(path: &str, text: &str, (w, h): (u16, u16), underline: Underline) -> State {
        let config = Config {
            underline,
            ..Config::default()
        };
        let mut state = State::new(Theme::builtin(), config);
        let size = Size { w, h };
        update(&mut state, Msg::Init { size });
        update(&mut state, doc_loaded(path, text));
        state
    }

    fn scroll(state: &mut State, rows: i32) {
        let by = ScrollBy::Rows(rows);
        update(state, Msg::Scroll { by });
    }

    fn grid(state: &State) -> Grid {
        let mut grid = Grid::empty(Rect::new(0, 0, state.size.w, state.size.h));
        crate::ui::view(state, &mut grid);
        grid
    }

    /// What the frame underlines, a stretch a string, above the status bar.
    fn underlined(state: &State) -> Vec<String> {
        let grid = grid(state);
        let mut out = Vec::new();
        for y in 0..state.size.h - 1 {
            let mut on = false;
            for x in 0..state.size.w {
                let is = grid[(x, y)].modifier().contains(Modifier::UNDERLINED);
                if is && !on {
                    out.push(String::new());
                }
                if is {
                    out.last_mut().unwrap().push_str(grid.symbol((x, y)));
                }
                on = is;
            }
        }
        out
    }

    /// What `text`, a file, has underlined once it was looked at.
    fn found(path: &str, text: &str, underline: Underline) -> Vec<String> {
        let mut state = loaded(path, text, (200, 40), underline);
        assert_eq!(underlined(&state), [""; 0], "no frame waits for it");
        assert_eq!(state.find_decodable(AT_ONCE), None);
        underlined(&state)
    }

    fn encoded(text: &str) -> Vec<String> {
        found("a.log", text, Underline::Encoded)
    }

    /// The layout's cells underlined on the rows drawn.
    fn cells(state: &State) -> BTreeSet<(u32, u16)> {
        let doc = state.doc.as_ref().unwrap();
        let mut out = BTreeSet::new();
        for row in state.drawn_rows().into_iter().flatten() {
            for cells in doc.decodable.on_row(state.config.underline, row) {
                let kind = || doc.layout.get_row(row).map(|r| r.kind);
                let cols = (doc.layout).shown_cols(&cells.cols, cells.window, state.code_x, kind);
                out.extend(cols.map(|col| (row, col)));
            }
        }
        out
    }

    /// The cells of what `a` labels.
    fn labeled(state: &mut State) -> BTreeSet<(u32, u16)> {
        update(state, Msg::PickOpen);
        let targets = state.picker.take().map_or(Vec::new(), |p| p.targets);
        let cells = targets.into_iter().flat_map(|t| t.cells);
        let cells = cells.flat_map(|(row, cols)| cols.map(move |col| (row, col)));
        cells.collect()
    }

    /// A sequence of an integer and 60 bytes, over two lines.
    const PEM: &str = "-----BEGIN CERTIFICATE-----\n\
                       MEECAQUEPP//////////////////////////////////////////////////////\n\
                       /////////////////////////w==\n-----END CERTIFICATE-----\n";

    fn samples() -> Vec<(&'static str, String)> {
        let crlf = "a\tb {\"a\":\t1}\r\n\r\n{\"b\": [1,\t2]}\r\n";
        let colored = format!("\x1b[32mok\x1b[0m {DER} \x1b[31m{{\"a\":1}}\x1b[0m\n").repeat(30);
        let min = format!("var a=1;{}\n", "function b(){return 1}".repeat(40));
        let table = format!(
            "| a | b |\n|---|---|\n{}",
            format!("| {DER} | {{\"a\":1}} |\n").repeat(40)
        );
        let note = format!(
            "{{\"a\": 1}} and `{DER}` in **a {{\"b\":2}} b** {} {JWT}\n\n> {{\"c\":3}}\n>\n> {DER}\n\n- {{\"d\":4}}\n\n[^1]\n\n\
             ```html\n<a><b><c>{{\"e\":5}}</c><d></d></b></a>\n```\n\n[^1]: {{\"f\":6}} {DER}\n\n{PEM}",
            "word ".repeat(60)
        );
        vec![
            ("a.md", include_str!("../../examples/unpack.md").to_owned()),
            ("encoded.rs", include_str!("../encoded.rs").to_owned()),
            ("a.log", crlf.to_owned()),
            ("-", colored),
            ("a.min.js", min),
            ("b.md", table),
            ("c.md", note),
            ("a.txt", format!("x\n{PEM}y\n").repeat(20)),
            // after emoji, whose characters add up to other columns than they take (LAY-029)
            (
                "b.log",
                format!("👍🏽👍🏽 got {{\"a\":1,\"b\":2}} ⚠️ {DER} 👨‍👩‍👧 ok {{\"c\":3}}\n").repeat(9),
            ),
        ]
    }

    /// With `all`, what is underlined is what `a` labels, wherever the screen is, in any layout.
    #[test]
    fn all_is_what_a_labels() {
        let mut some = 0;
        for (path, text) in samples() {
            for (size, wraps) in [((100, 30), true), ((37, 12), true), ((60, 20), false)] {
                let mut state = loaded(path, &text, size, Underline::All);
                state.doc.as_mut().unwrap().in_repo = true;
                if !wraps {
                    update(&mut state, Msg::ToggleCodeWrap);
                }
                let step = (state.max_scroll() / 12).max(1) as i32;
                for at in 0..=12 {
                    assert_eq!(state.find_decodable(usize::MAX), None);
                    let (is, labels) = (cells(&state), labeled(&mut state));
                    assert_eq!(is, labels, "{path} {size:?}, {at} steps down");
                    some += is.len();
                    scroll(&mut state, step);
                    if !wraps {
                        update(&mut state, Msg::ScrollCodeX { by: 8 });
                    }
                }
            }
        }
        assert!(some > 10_000, "{some}");
    }

    /// Looked at a line at a time, down and up again, it is what a look at the whole screen finds.
    #[test]
    fn a_line_at_a_time() {
        for (path, text) in samples() {
            for which in [Underline::Encoded, Underline::All] {
                let mut state = loaded(path, &text, (60, 9), which);
                let last = state.max_scroll().min(150);
                for by in std::iter::repeat_n(1, last as usize).chain(std::iter::repeat_n(-1, 40)) {
                    state.find_decodable(usize::MAX);
                    let mut fresh = loaded(path, &text, (60, 9), which);
                    fresh.scroll = state.scroll;
                    fresh.find_decodable(usize::MAX);
                    let (is, whole) = (cells(&state), cells(&fresh));
                    let other: BTreeSet<u32> = (is.symmetric_difference(&whole))
                        .map(|(row, _)| *row)
                        .collect();
                    let frame = crate::record::frame_text(&grid(&fresh));
                    let at = state.scroll;
                    assert!(
                        other.is_empty(),
                        "{path} {which:?} at {at}: {other:?}\n{frame}"
                    );
                    scroll(&mut state, by);
                }
            }
        }
    }

    #[test]
    fn what_can_be_decoded_in_a_log() {
        assert_eq!(encoded(&format!("got {DER} at 5\n")), [DER]);
        assert_eq!(encoded(&format!("auth: Bearer {JWT}, ok\n")), [JWT]);
        let stack = r#""at a\n\tat b\n\tat c""#;
        assert_eq!(encoded(&format!("err={stack} x\n")), [stack]);
        assert_eq!(encoded("GET /?q=a%20b%20c&x=1 200\n"), ["?q=a%20b%20c&x=1"]);
        assert_eq!(encoded(PEM), PEM.lines().collect::<Vec<_>>());
        // JSON is read as it is, but not when a string has it with escapes
        assert_eq!(encoded("got {\"a\": 1, \"b\": [1, 2]}\n"), [""; 0]);
        let escaped = r#""{\"a\":1,\"b\":2}""#;
        assert_eq!(encoded(&format!("body={escaped}\n")), [escaped]);
        // nor does a digest say anything, or a hash
        let digest = "9f86d081884c7d659a2feaa0c55ad015a3bf4f1b2b0b822cd15d6c15b0f00a08";
        assert_eq!(
            encoded(&format!("sha256 {digest}\ncommit 9d552f3\n")),
            [""; 0]
        );
    }

    /// Encoded data shows inside a value, which has the one label of `a`.
    #[test]
    fn inside_json() {
        let escaped = r#""{\"n\":1,\"m\":2}""#;
        let line = format!("{{\"cert\":\"{DER}\",\"n\":5,\"body\":{escaped},\"t\":\"{JWT}\"}}\n");
        assert_eq!(encoded(&line), [DER, escaped, JWT]);
        assert_eq!(found("a.log", &line, Underline::All), [line.trim_end()]);
        // an XML element's too
        let xml = format!("<a><b>1</b><c>{DER}</c><d>2</d><e>of a longer element</e><f>3</f></a>");
        assert_eq!(encoded(&format!("{xml}\n")), [DER]);
        assert_eq!(found("a.log", &xml, Underline::All), [xml.as_str()]);
    }

    /// Its text keeps its own colors, and nothing else of the frame changes.
    #[test]
    fn its_colors_stay() {
        let text = format!("let a = \"{DER}\"; // b\n");
        let mut state = loaded("a.rs", &text, (80, 5), Underline::Encoded);
        let before = grid(&state);
        assert!(!state.take_redraw());
        state.find_decodable(AT_ONCE);
        assert!(state.take_redraw(), "it takes a frame");
        let after = grid(&state);
        for (y, x) in (0..5).flat_map(|y| (0..80).map(move |x| (y, x))) {
            let (a, b) = (&before[(x, y)], &after[(x, y)]);
            assert_eq!((a.fg(), a.bg()), (b.fg(), b.bg()));
            assert_eq!(a.modifier(), b.modifier().difference(Modifier::UNDERLINED));
        }
        assert_eq!(underlined(&state), [DER]);
        // looked at once
        state.find_decodable(AT_ONCE);
        assert!(!state.take_redraw());
        let mut plain = loaded("a.rs", "let a = 1;\n", (80, 5), Underline::Encoded);
        plain.find_decodable(AT_ONCE);
        assert!(!plain.take_redraw(), "nothing there takes none");
        // off, nothing is looked for
        let mut off = loaded("a.rs", &text, (80, 5), Underline::Off);
        assert_eq!(off.find_decodable(AT_ONCE), None);
        assert!(!off.take_redraw() && underlined(&off).is_empty());
        assert!(off.doc.unwrap().decodable.rows.is_empty());
    }

    /// A resize, a reload and a change of the option have what they show in the frame that comes first.
    #[test]
    fn what_shows_stays() {
        let text = format!("# a\n\ngot {DER}\n\n{{\"b\": 1}}\n");
        let mut state = loaded("a.md", &text, (80, 9), Underline::Encoded);
        state.find_decodable(AT_ONCE);
        assert_eq!(underlined(&state), [DER]);
        let size = Size { w: 90, h: 9 };
        update(&mut state, Msg::Resize { size });
        assert_eq!(underlined(&state), [DER]);
        update(&mut state, Msg::Reload);
        update(&mut state, doc_loaded("a.md", &format!("new\n\n{text}")));
        assert_eq!(underlined(&state), [DER]);
        // another choice starts over
        state.config.underline = Underline::All;
        assert_eq!(underlined(&state), [""; 0]);
        state.find_decodable(AT_ONCE);
        assert_eq!(underlined(&state), [DER, "{\"b\": 1}"]);
        state.config.underline = Underline::Off;
        assert_eq!(underlined(&state), [""; 0]);
    }

    /// A long line is looked in on another thread, and the lines beside it here.
    #[test]
    fn a_long_line_waits_for_another_thread() {
        let long = format!("{} {DER}", "word ".repeat(AT_ONCE / 4));
        let text = format!("{DER}\n{DER} {long}\n{DER}\n");
        let mut state = loaded("a.log", &text, (80, 9), Underline::Encoded);
        update(&mut state, Msg::ToggleCodeWrap);
        let Some(Cmd::FindDecodable(look)) = state.find_decodable(AT_ONCE) else {
            panic!("it is looked in here");
        };
        assert_eq!(underlined(&state), [DER, DER], "the first and the last");
        assert!(state.take_redraw());
        assert_eq!(state.find_decodable(AT_ONCE), None, "asked for once");
        assert!(!state.take_redraw());
        let msg = look.clone().run();
        assert!(!state.may_show(&msg));
        assert_eq!(update(&mut state, msg), []);
        assert!(state.take_redraw());
        assert_eq!(underlined(&state), [DER, DER, DER]);
        // what was asked for before all was forgotten is no answer
        let mut again = loaded("a.log", &text, (80, 9), Underline::Encoded);
        update(&mut again, Msg::ToggleCodeWrap);
        again.find_decodable(AT_ONCE);
        again.config.underline = Underline::All;
        again.find_decodable(AT_ONCE);
        update(&mut again, look.run());
        assert_eq!(underlined(&again), [DER, DER]);
    }

    /// A block of PEM that comes a line at a time is underlined once its last line is there.
    #[test]
    fn a_block_of_pem_that_grows() {
        let mut lines = PEM.split_inclusive('\n');
        let mut text = format!("a\n{}", lines.next().unwrap());
        let mut state = loaded("-", &text, (80, 12), Underline::Encoded);
        state.find_decodable(AT_ONCE);
        for line in lines {
            assert_eq!(underlined(&state), [""; 0]);
            let from = text.len();
            text.push_str(line);
            let more = Tail {
                text: text.as_str().into(),
                from,
            };
            let (path, from) = (Source::Stdin, from as u64);
            update(&mut state, Msg::Appended { path, from, more });
            state.find_decodable(AT_ONCE);
        }
        assert_eq!(underlined(&state), PEM.lines().collect::<Vec<_>>());
    }

    /// Rows long off the screen are forgotten.
    #[test]
    fn what_is_kept_is_bounded() {
        let text = format!("got {DER}\n").repeat(3 * KEPT);
        let mut state = loaded("a.log", &text, (80, 101), Underline::Encoded);
        while state.scroll < state.max_scroll() {
            state.find_decodable(usize::MAX);
            assert_eq!(underlined(&state).len(), 100);
            let of = &state.doc.as_ref().unwrap().decodable;
            assert!(of.rows.len() <= KEPT + 100 && of.units.len() <= KEPT + 100);
            scroll(&mut state, 100);
        }
    }
}
