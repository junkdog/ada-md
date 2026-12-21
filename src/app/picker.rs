//! The picker (ACT-002): `a` labels the JSON on screen, and in a repository the commits' hashes
//! (ACT-005); a label opens the menu of what can be done with it, and a right click opens the menu
//! for what is under it. With text selected, `a` opens the menu for what is in the selection.
//!
//! Both are looked for in the search units on screen (ADR-12), not in the rows, so a value that wraps
//! over many of them or runs out of sight sideways is found whole. What is picked is a span of the
//! document's text as it is held ([`Source::Derived`], ADR-53): one that shows otherwise than it is
//! written there (a table cell's `\|`, a paragraph's value broken over two lines) isn't offered.

use std::borrow::Cow;
use std::iter::from_fn;
use std::ops::Range;
use std::sync::Arc;

use super::{Cmd, Document, State};
use crate::doc::{BlockKind, LineRange, UnitId};
use crate::filetype::FileType;
use crate::git;
use crate::json::{self, Found};
use crate::select::{self, cut_copy};
use crate::source::{Action, Derived, Source, Span};
use crate::stdin::Strip;

/// The most text a key press looks for targets in: a longer line is left out.
const MAX_READ: usize = 8 << 20;

/// The letters of the labels: the home row, then the others for a screen of more than 81.
const LETTERS: &[u8; 26] = b"asdfghjklqwertyuiopzxcvbnm";
const HOME: usize = 9;

/// The targets on screen labeled, or once one is picked, that with its menu.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Picker {
    pub targets: Vec<Target>,
    /// The letters typed of a label.
    pub typed: String,
    pub menu: Option<Menu>,
}

/// JSON or a commit's hash on screen that can be picked.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Target {
    pub label: String,
    /// Where it shows: rows of the layout, and columns counted from where rows start.
    pub cells: Vec<(u32, Range<u16>)>,
    made: Derived,
    what: What,
}

/// What a target is, and where in its unit's text.
#[derive(Clone, Debug, PartialEq, Eq)]
enum What {
    Json(Found),
    Commit { range: Range<usize>, hash: String },
}

impl What {
    fn range(&self) -> &Range<usize> {
        match self {
            What::Json(found) => &found.range,
            What::Commit { range, .. } => range,
        }
    }

    fn action(&self) -> Action {
        match self {
            What::Json(_) => Action::Json,
            What::Commit { .. } => Action::Show,
        }
    }
}

/// The words of `text` that may be commits' hashes. A word of digits alone, or of letters alone, is
/// a number or a word unless it's a whole hash or follows `commit `, and one that a `-` or a `#`
/// joins to another is a part of an id or a color.
fn hashes(text: &str) -> impl Iterator<Item = What> + '_ {
    let b = text.as_bytes();
    let word = |c: u8| c.is_ascii_alphanumeric() || c == b'_' || !c.is_ascii();
    let mut at = 0;
    let words = std::iter::from_fn(move || {
        let start = at + b.get(at..)?.iter().position(|&c| word(c))?;
        let len = b[start..].iter().take_while(|&&c| word(c)).count();
        at = start + len;
        Some(start..at)
    });
    words.filter_map(move |range| {
        let hash = text.get(range.clone()).filter(|w| git::is_hash(w))?;
        let (before, after) = (&b[..range.start], &b[range.end..]);
        let joined = match (before, after) {
            ([.., b'#'], _) => true,
            ([.., c, b'-'], _) if word(*c) => true,
            (_, [b'-', c, ..]) if word(*c) => true,
            _ => false,
        };
        let digits = hash.bytes().filter(u8::is_ascii_digit).count();
        let mixed = (1..hash.len()).contains(&digits);
        let named = hash.len() == 40 || before.ends_with(b"commit ");
        (!joined && (mixed || named)).then(|| What::Commit {
            hash: hash.to_owned(),
            range,
        })
    })
}

/// What can be done with what was picked.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Menu {
    /// By target, the innermost first.
    pub choices: Vec<Choice>,
    pub selected: usize,
    /// The screen's cell it opened for.
    pub at: (u16, u16),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Choice {
    /// An index into [`Picker::targets`].
    pub target: usize,
    act: Act,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Act {
    View,
    Copy,
    CopyPretty,
    CopyMinified,
    Show,
    CopyHash,
}

impl Choice {
    pub fn label(self) -> &'static str {
        match self.act {
            Act::View => "view pretty-printed",
            Act::Copy => "copy as written",
            Act::CopyPretty => "copy pretty-printed",
            Act::CopyMinified => "copy minified",
            Act::Show => "show the commit",
            Act::CopyHash => "copy the hash",
        }
    }
}

/// What the picker has open: what the keys are for.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Picking {
    #[default]
    Closed,
    Labels,
    Menu,
}

impl Target {
    /// `JSON · 12 KB`, `commit 9d552f3`.
    pub fn title(&self) -> String {
        match &self.what {
            What::Json(found) => {
                let what = match found.escaped {
                    true => "JSON in a string",
                    false => "JSON",
                };
                format!("{what} · {}", size(found.range.len()))
            }
            What::Commit { hash, .. } => format!("commit {}", git::short(hash)),
        }
    }

    /// What can be done with it, the view first.
    fn acts(&self) -> &'static [Act] {
        match &self.what {
            // minified as written already
            What::Json(found) if found.compact && !found.escaped => {
                &[Act::View, Act::Copy, Act::CopyPretty]
            }
            What::Json(_) => &[Act::View, Act::Copy, Act::CopyPretty, Act::CopyMinified],
            What::Commit { .. } => &[Act::Show, Act::CopyHash],
        }
    }

    /// Whether it shows on column `col` of row `row`.
    fn is_at(&self, row: u32, col: u16) -> bool {
        self.cells
            .iter()
            .any(|(r, c)| *r == row && c.contains(&col))
    }
}

fn size(bytes: usize) -> String {
    match bytes {
        0..1024 => format!("{bytes} B"),
        1024..0x10_0000 => format!("{} KB", bytes.div_ceil(1024)),
        _ => format!("{:.1} MB", bytes as f64 / f64::from(1 << 20)),
    }
}

/// `n` labels, none the start of another: a letter each, or two.
fn labels(n: usize) -> impl Iterator<Item = String> {
    let letters = match n {
        0..=81 => &LETTERS[..HOME],
        _ => &LETTERS[..],
    };
    let one = letters.iter().map(|&a| char::from(a).to_string());
    let two = (letters.iter()).flat_map(move |&a| {
        (letters.iter()).map(move |&b| String::from_iter([char::from(a), char::from(b)]))
    });
    let (one, two) = match n <= HOME {
        true => (Some(one), None),
        false => (None, Some(two)),
    };
    (one.into_iter().flatten())
        .chain(two.into_iter().flatten())
        .take(n)
}

/// The most targets [`labels`] tells apart.
const MOST: usize = LETTERS.len() * LETTERS.len();

/// Lines of a document's text as it is held, to find in them what shows.
struct Written<'a> {
    text: &'a str,
    /// Their bytes of it.
    bytes: Range<usize>,
    lines: LineRange,
    /// Them without a terminal's escapes and the `\r` of a line's end.
    plain: Cow<'a, str>,
    /// Where each byte of `plain` is in the lines, when something was dropped from them.
    at: Vec<u32>,
}

/// The bytes of `raw` that show, and where they are in it: without a terminal's escapes and the `\r`
/// before a line's end.
fn kept(raw: &str) -> impl Iterator<Item = (usize, u8)> + '_ {
    let (b, mut strip) = (raw.as_bytes(), Strip::default());
    (b.iter().copied().enumerate())
        .filter(move |&(i, c)| strip.byte(c) && !(c == b'\r' && b.get(i + 1) == Some(&b'\n')))
}

impl<'a> Written<'a> {
    /// Lines `lines` of `doc`'s text.
    fn of(doc: &'a Document, lines: LineRange) -> Option<Self> {
        let text: &str = &doc.text;
        let shown = match doc.doc.blocks.first().map(|b| &b.kind) {
            Some(BlockKind::Code(code)) if code.whole_file => &code.text,
            _ => &doc.doc.text.note,
        };
        let first = lines.start.checked_sub(1)? as usize;
        // the lines are of the text without its escapes, which has as many
        let bytes = if shown.as_ptr() == text.as_ptr() {
            let starts = &doc.doc.line_starts;
            let start = *starts.get(first)? as usize;
            start..(starts.get(lines.end as usize)).map_or(text.len(), |&s| s as usize)
        } else {
            let mut ends = memchr::memchr_iter(b'\n', text.as_bytes()).map(|i| i + 1);
            let start = match first.checked_sub(1) {
                Some(before) => ends.nth(before)?,
                None => 0,
            };
            start..(ends.nth(lines.end as usize - first - 1)).unwrap_or(text.len())
        };
        let raw = text.get(bytes.clone())?;
        let (plain, at) = match memchr::memchr2(0x1b, b'\r', raw.as_bytes()) {
            None => (Cow::Borrowed(raw), Vec::new()),
            Some(_) => {
                let (at, plain) = kept(raw).map(|(i, c)| (i as u32, c)).unzip();
                (Cow::Owned(String::from_utf8(plain).ok()?), at)
            }
        };
        Some(Written {
            text,
            bytes,
            lines,
            plain,
            at,
        })
    }

    /// Where `json` is in the lines, looked for from byte `from` of them as they show: its span of
    /// the text, and where to look for the next.
    fn find(&self, json: &str, from: usize) -> Option<(Span, usize)> {
        let rest = self.plain.as_bytes().get(from..)?;
        let start = from + memchr::memmem::find(rest, json.as_bytes())?;
        let end = start + json.len();
        let (a, b) = match self.plain {
            Cow::Borrowed(_) => (start, end),
            Cow::Owned(_) => (self.at[start] as usize, self.at[end - 1] as usize + 1),
        };
        let range = self.bytes.start + a..self.bytes.start + b;
        // mostly one line, which may be long and hold many values
        let above = match self.lines.start == self.lines.end {
            true => 0,
            false => {
                let above = &self.text.as_bytes()[self.bytes.start..range.start];
                memchr::memchr_iter(b'\n', above).count() as u32
            }
        };
        let span = Span::of(self.text, range, self.lines.start + above);
        Some((span, end))
    }
}

impl Target {
    fn new(doc: &Document, span: Span, what: What) -> Self {
        Target {
            label: String::new(),
            cells: Vec::new(),
            made: Derived {
                from: doc.source.clone(),
                span,
                action: what.action(),
            },
            what,
        }
    }
}

/// What can be picked in `text`, some of `doc`'s, in its order: JSON, and in a repository commits'
/// hashes. One inside a JSON value comes after it with `nested`, else not at all: its label would
/// be inside another.
fn targets_in(doc: &Document, text: &str, nested: bool) -> Vec<What> {
    let json = json::find(text);
    // a diff's `index` line has its files' hashes, no commit's
    if !doc.in_repo || text.starts_with("index ") && doc.filetype == FileType::DIFF {
        return json.into_iter().map(What::Json).collect();
    }
    let mut hashes = hashes(text).peekable();
    let mut found = Vec::new();
    for json in json {
        let (start, end) = (json.range.start, json.range.end);
        found.extend(from_fn(|| hashes.next_if(|h| h.range().start < start)));
        found.push(What::Json(json));
        let inside = from_fn(|| hashes.next_if(|h| h.range().start < end));
        found.extend(inside.filter(|_| nested));
    }
    found.extend(hashes);
    found
}

/// The targets of `doc` that `seen`, the segments of `view` on screen, shows some of, in their
/// order, and whether some of the text was too long to look in. With `at`, a row and a column, only
/// what is there, the innermost first: a hash, the JSON in a string, the JSON around them.
fn seen_in(
    doc: &Document,
    view: &select::View,
    seen: &[(usize, Range<u32>)],
    at: Option<(u32, u16)>,
) -> (Vec<Target>, bool) {
    // each unit with its segments: a table's cells wrap side by side
    type Segs = Vec<(usize, Range<u32>)>;
    let mut units: Vec<(UnitId, Segs)> = Vec::new();
    for (i, range) in seen {
        let unit = view.layout.seg(*i).unit;
        match units.iter_mut().rev().find(|(u, _)| *u == unit) {
            Some((_, segs)) => segs.push((*i, range.clone())),
            None => units.push((unit, vec![(*i, range.clone())])),
        }
    }
    let (mut targets, mut left, mut skipped) = (Vec::new(), MAX_READ, false);
    for (unit, segs) in units {
        let row = |i: usize| view.layout.seg_row(i);
        if at.is_some_and(|(r, _)| segs.iter().all(|&(i, _)| row(i) != r)) {
            continue;
        }
        let text = view.map.unit_text(unit);
        let Some(rest) = left.checked_sub(text.len()) else {
            skipped = true;
            continue;
        };
        left = rest;
        let found = targets_in(doc, text, at.is_some());
        if found.is_empty() {
            continue;
        }
        let lines = (segs.iter())
            .filter_map(|&(i, _)| view.layout.get_row(row(i)))
            .fold(LineRange::NONE, |lines, r| lines.union(r.src));
        let Some(written) = Written::of(doc, lines) else {
            continue;
        };
        let cells = |range: &Range<usize>| -> Vec<(u32, Range<u16>)> {
            (segs.iter())
                .filter_map(|(i, on)| {
                    let (a, b) = (range.start as u32, range.end as u32);
                    view.stretch(*i, on.start.max(a)..on.end.min(b))
                })
                .collect()
        };
        // only what shows is looked for in the text: a long line may hold a hundred thousand values. One
        // written there twice may be found where the first is, which says the same
        let shown = segs.iter().map(|(_, on)| on.start).min().unwrap_or(0) as usize
            ..segs.iter().map(|(_, on)| on.end).max().unwrap_or(0) as usize;
        let found = (found.into_iter())
            .take_while(|w| w.range().start < shown.end)
            .filter(|w| w.range().end > shown.start);
        let mut from = 0;
        for what in found {
            let range = what.range().clone();
            let cells_of = cells(&range);
            if cells_of.is_empty() {
                continue;
            }
            let Some((span, end)) = written.find(&text[range.clone()], from) else {
                continue;
            };
            // what a click is on may hold the next
            let next = match at {
                Some(_) => end - range.len() + 1,
                None => end,
            };
            let within = std::mem::replace(&mut from, next);
            let mut target = Target::new(doc, span, what);
            target.cells = cells_of;
            if let Some((r, c)) = at {
                if !target.is_at(r, c) {
                    continue;
                }
                if let What::Json(json) = &target.what
                    && let Some(pos) = view.place(r, c, false)
                    && let Some(inner) = json::inside(text, json, pos.off as usize)
                    && let Some((span, _)) = written.find(&text[inner.range.clone()], within)
                {
                    let cells = cells(&inner.range);
                    let inner = Target::new(doc, span, What::Json(inner));
                    targets.push(Target { cells, ..inner });
                }
            }
            targets.push(target);
            if targets.len() >= MOST {
                return (targets, skipped);
            }
        }
    }
    if at.is_some() {
        targets.sort_by_key(|t| t.what.range().len());
    }
    (targets, skipped)
}

impl State {
    /// What the picker has open.
    pub fn picking(&self) -> Picking {
        match &self.picker {
            None => Picking::Closed,
            Some(Picker { menu: None, .. }) => Picking::Labels,
            Some(Picker { menu: Some(_), .. }) => Picking::Menu,
        }
    }

    fn may_pick(&self) -> bool {
        let popup = self.outline.is_some()
            || self.help.is_some()
            || self.save.is_some()
            || self.settings.is_some()
            || self.view.is_some()
            || self.prompt.is_some();
        // a document back on screen can be picked from while its file is checked (RLD-007): one
        // that changed closes the picker as it comes
        let stays = |doc: &Document| self.nav.as_ref().is_none_or(|nav| nav.checks(&doc.source));
        !popup && self.doc.as_ref().is_some_and(stays)
    }

    /// The rows of the document drawn on screen: those of a pinned header, and those under it.
    fn drawn_rows(&self) -> [Range<u32>; 2] {
        let bottom = self.scroll + self.viewport_height();
        let header = self.pinned().unwrap_or(0..0);
        let top = self.scroll + header.len() as u32;
        [header, top..bottom.min(self.scroll + self.rows_below())]
    }

    /// How many rows there are from the top of the screen on.
    fn rows_below(&self) -> u32 {
        let rows = self.doc.as_ref().map_or(0, |d| d.layout.row_count());
        rows.saturating_sub(self.scroll)
    }

    /// The layout's row and column drawn at the screen's cell `col`, `row`, if a row is.
    fn drawn_cell(&self, col: u16, row: u16) -> Option<(u32, u16)> {
        let drawn = self.viewport_height().min(self.rows_below());
        self.layout_cell(col, row)
            .filter(|_| u32::from(row) < drawn)
    }

    /// What the document on screen may hold to pick, for a message that there is none.
    fn pickable(&self) -> &'static str {
        match self.doc.as_ref().is_some_and(|d| d.in_repo) {
            true => "JSON or commit",
            false => "JSON",
        }
    }

    /// The targets on screen, or at a row and a column of the layout ([`seen_in`]).
    fn targets_on_screen(&mut self, at: Option<(u32, u16)>) -> (Vec<Target>, bool) {
        let rows = self.drawn_rows();
        let Some(doc) = &mut self.doc else {
            return (Vec::new(), false);
        };
        doc.search_map();
        let doc = &*doc;
        let Some(view) = doc.built_select_view(self.code_x) else {
            return (Vec::new(), false);
        };
        let seen: Vec<_> = rows.into_iter().flat_map(|r| view.on_screen(r)).collect();
        seen_in(doc, &view, &seen, at)
    }

    /// The JSON in the selection, the longest where there is more, or else the first hash, on the
    /// cells the selection shows on.
    fn target_selected(&self) -> Option<Target> {
        let (doc, sel) = (self.doc.as_ref()?, self.selection.as_ref()?);
        let view = doc.built_select_view(self.code_x)?;
        let picked = view.pick(sel);
        let (first, last) = (picked.segs.first()?.0, picked.segs.last()?.0);
        let text = view.copy(sel).text;
        if text.len() > MAX_READ {
            return None;
        }
        let (json, hashes): (Vec<What>, Vec<What>) = (targets_in(doc, &text, false).into_iter())
            .partition(|what| matches!(what, What::Json(_)));
        let longest = json.into_iter().max_by_key(|what| what.range().len());
        let what = longest.or_else(|| hashes.into_iter().next())?;
        let line = |i: usize| view.layout.get_row(view.layout.seg_row(i)).map(|r| r.src);
        let written = Written::of(doc, line(first)?.union(line(last)?))?;
        let (span, _) = written.find(&text[what.range().clone()], 0)?;
        let mut target = Target::new(doc, span, what);
        for rows in self.drawn_rows() {
            target.cells.extend(view.cells(&picked, rows));
        }
        Some(target)
    }

    /// The screen's cell a target first shows on.
    fn cell_of(&self, target: &Target) -> (u16, u16) {
        let (row, cols) = target.cells.first().cloned().unwrap_or((self.scroll, 0..0));
        let numbers = self.doc.as_ref().map_or(0, |d| d.layout.numbers);
        let y = match self.pinned() {
            Some(header) if header.contains(&row) => row - header.start,
            _ => row.saturating_sub(self.scroll),
        };
        (numbers.saturating_add(cols.start), y as u16)
    }

    /// Open the menu of `targets` at the screen's cell `at`.
    fn pick_menu(&mut self, targets: Vec<Target>, at: (u16, u16)) {
        let choices = (targets.iter().enumerate())
            .flat_map(|(target, t)| t.acts().iter().map(move |&act| Choice { target, act }))
            .collect();
        self.picker = Some(Picker {
            targets,
            typed: String::new(),
            menu: Some(Menu {
                choices,
                selected: 0,
                at,
            }),
        });
    }

    /// Label the targets on screen; or say why there is none to.
    fn pick_labels(&mut self) {
        let (mut targets, skipped) = self.targets_on_screen(None);
        if targets.is_empty() {
            let what = self.pickable();
            self.status = Some(match skipped {
                true => format!("over {} on screen to look for a {what} in", size(MAX_READ)),
                false => format!("no {what} on screen"),
            });
            return;
        }
        let labels = labels(targets.len());
        for (target, label) in targets.iter_mut().zip(labels) {
            target.label = label;
        }
        self.picker = Some(Picker {
            targets,
            typed: String::new(),
            menu: None,
        });
    }

    /// `a`: label the targets on screen, or open the menu for the one selected.
    pub(super) fn pick_open(&mut self) {
        self.picker = None;
        if !self.may_pick() {
            return;
        }
        if self.selection.is_none() {
            return self.pick_labels();
        }
        match self.target_selected() {
            Some(target) => {
                let at = self.cell_of(&target);
                self.pick_menu(vec![target], at);
            }
            None => self.status = Some(format!("no {} in the selection", self.pickable())),
        }
    }

    /// A right click: the menu for what is there, the innermost first, or for what is in the
    /// selection when that is what was clicked.
    pub(super) fn pick_at(&mut self, col: u16, row: u16) {
        self.picker = None;
        if !self.may_pick() {
            return;
        }
        let Some(cell) = self.drawn_cell(col, row) else {
            return;
        };
        let selected = self
            .target_selected()
            .filter(|target| target.is_at(cell.0, cell.1));
        let targets = match selected {
            Some(target) => vec![target],
            None => self.targets_on_screen(Some(cell)).0,
        };
        match targets.is_empty() {
            true => self.status = Some(format!("no {} here", self.pickable())),
            false => self.pick_menu(targets, (col, row)),
        }
    }

    /// A letter of a label: the menu for its target, once whole. A letter no label goes on with is
    /// none.
    pub(super) fn pick_type(&mut self, letter: char) {
        let Some(picker) = self.picker.as_mut().filter(|p| p.menu.is_none()) else {
            return;
        };
        let typed = format!("{}{letter}", picker.typed);
        if let Some(i) = picker.targets.iter().position(|t| t.label == typed) {
            self.pick_target(i);
        } else if picker.targets.iter().any(|t| t.label.starts_with(&typed)) {
            picker.typed = typed;
        }
    }

    /// The menu for labeled target `i`.
    fn pick_target(&mut self, i: usize) {
        if let Some(mut picker) = self.picker.take() {
            let target = picker.targets.swap_remove(i);
            let at = self.cell_of(&target);
            self.pick_menu(vec![target], at);
        }
    }

    pub(super) fn pick_erase(&mut self) {
        if let Some(picker) = &mut self.picker {
            picker.typed.pop();
        }
    }

    pub(super) fn pick_move(&mut self, by: i32) {
        if let Some(menu) = self.picker.as_mut().and_then(|p| p.menu.as_mut()) {
            // a step past an end goes round, as the menu is short
            let n = menu.choices.len().max(1) as i64;
            menu.selected = (menu.selected as i64 + i64::from(by)).rem_euclid(n) as usize;
        }
    }

    /// A click in the picker: an action in the menu, or a target among the labels; anywhere else
    /// closes it.
    pub(super) fn pick_click(&mut self, col: u16, row: u16) -> Vec<Cmd> {
        let Some(picker) = &self.picker else {
            return Vec::new();
        };
        if picker.menu.is_none() {
            let on = (self.drawn_cell(col, row))
                .and_then(|(r, c)| picker.targets.iter().position(|t| t.is_at(r, c)));
            return match on {
                Some(i) => {
                    self.pick_target(i);
                    Vec::new()
                }
                None => self.pick_close(),
            };
        }
        match crate::ui::picker_hit(self, col, row) {
            Some(Some(choice)) => {
                if let Some(menu) = self.picker.as_mut().and_then(|p| p.menu.as_mut()) {
                    menu.selected = choice;
                }
                self.pick_do()
            }
            // its frame, or a title
            Some(None) => Vec::new(),
            None => self.pick_close(),
        }
    }

    /// `Esc`. A view that follows its input was held while the picker was open: back to the end.
    pub(super) fn pick_close(&mut self) -> Vec<Cmd> {
        self.picker = None;
        if !self.following {
            return Vec::new();
        }
        self.scroll = self.max_scroll();
        self.visible_jobs()
    }

    /// `Enter` in the menu: do the selected action, which closes it.
    pub(super) fn pick_do(&mut self) -> Vec<Cmd> {
        let Some(picker) = &self.picker else {
            return Vec::new();
        };
        let Some((menu, doc)) = picker.menu.as_ref().zip(self.doc.as_ref()) else {
            return Vec::new();
        };
        let choice = menu.choices.get(menu.selected);
        let Some((act, target)) = choice.and_then(|c| Some((c.act, picker.targets.get(c.target)?)))
        else {
            return Vec::new();
        };
        if matches!(act, Act::View | Act::Show) {
            let source = Source::Derived(Arc::new(target.made.clone()));
            self.picker = None;
            // the document is being read again: what it says there may be gone
            if self.nav.is_some() {
                self.status = Some("still reading the document".into());
                return Vec::new();
            }
            self.status = None;
            return self.view_derived(source);
        }
        let copied = (target.made.span_text(&doc.text)).and_then(|span| {
            let (text, what) = match act {
                Act::CopyPretty => (json::pretty(&span), "the JSON pretty-printed"),
                Act::CopyMinified => (json::minified(&span), "the JSON minified"),
                Act::CopyHash => (Ok(span.into_owned()), "the hash"),
                Act::Copy | Act::View | Act::Show => (Ok(span.into_owned()), "the JSON as written"),
            };
            text.map(|text| (text, what))
                .map_err(|_| "too long to write out".to_owned())
        });
        let mut cmds = self.pick_close();
        match copied {
            Ok((text, what)) => {
                let whole = text.len();
                let (text, cut) = cut_copy(text);
                let cut = match cut {
                    true => format!(", cut to {}", size(text.len())),
                    false => String::new(),
                };
                self.status = Some(match act {
                    Act::CopyHash => format!("copied {text}"),
                    _ => format!("copied {what}, {}{cut}", size(whole)),
                });
                cmds.push(Cmd::Osc52(text));
            }
            Err(why) => self.status = Some(why),
        }
        cmds
    }

    /// The document was laid out again under the picker: label what is on screen now. A menu, which
    /// was opened for a place that has moved, closes.
    pub(super) fn pick_again(&mut self) {
        if self.picker.take().is_some_and(|p| p.menu.is_none()) {
            self.pick_labels();
        }
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::*;
    use crate::app::{Computed, Config, Effects, Msg, ScrollBy, Size, loader_answer, update};
    use crate::filetype::FileType;
    use crate::geom::Rect;
    use crate::grid::Grid;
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

    fn loaded(path: &str, text: &str, w: u16, h: u16) -> State {
        let mut state = State::new(Theme::builtin(), Config::default());
        let size = Size { w, h };
        update(&mut state, Msg::Init { size });
        update(&mut state, doc_loaded(path, text));
        state
    }

    /// The spans of the text that are labeled, as they are held.
    fn labeled(state: &mut State) -> Vec<String> {
        update(state, Msg::PickOpen);
        let text = state.doc.as_ref().unwrap().text.clone();
        let targets = state.picker.iter().flat_map(|p| &p.targets);
        (targets.map(|t| t.made.span.read(&text).unwrap().to_owned())).collect()
    }

    fn typed(state: &mut State, letters: &str) -> Vec<Cmd> {
        (letters.chars())
            .flat_map(|letter| update(state, Msg::PickType { letter }))
            .collect()
    }

    fn frame(state: &State) -> Vec<String> {
        let (w, h) = (state.size.w, state.size.h);
        let mut grid = Grid::empty(Rect::new(0, 0, w, h));
        crate::ui::view(state, &mut grid);
        (0..h)
            .map(|y| (0..w).map(|x| grid.symbol((x, y))).collect::<String>())
            .collect()
    }

    /// The screen's cell of `needle`'s first character.
    fn cell(state: &State, needle: &str) -> (u16, u16) {
        let rows = frame(state);
        let at = (rows.iter().enumerate()).find_map(|(y, row)| Some((row.find(needle)?, y)));
        let (x, y) = at.unwrap_or_else(|| panic!("no {needle:?} in {rows:#?}"));
        (rows[y][..x].chars().count() as u16, y as u16)
    }

    fn copied(cmds: &[Cmd]) -> Option<&str> {
        cmds.iter().find_map(|c| match c {
            Cmd::Osc52(text) => Some(text.as_str()),
            _ => None,
        })
    }

    /// Do the action of the menu that starts with `what`.
    fn act(state: &mut State, what: &str) -> Vec<Cmd> {
        let menu = state.picker.as_ref().and_then(|p| p.menu.as_ref());
        let choices = &menu.expect("a menu").choices;
        let at = choices.iter().position(|c| c.label().starts_with(what));
        let by = at.unwrap_or_else(|| panic!("no {what} in {choices:?}")) as i32;
        update(state, Msg::PickMove { by });
        update(state, Msg::PickDo)
    }

    /// View the target labeled `label`, the loader answering with what it makes of the documents
    /// held.
    fn view(state: &mut State, label: &str) {
        update(state, Msg::PickOpen);
        typed(state, label);
        let cmds = act(state, "view");
        load(state, &cmds);
    }

    /// Answer `cmds`' load as the effect runner does.
    fn load(state: &mut State, cmds: &[Cmd]) {
        let mut effects = Effects::new(None);
        let load = cmds.iter().find(|c| matches!(c, Cmd::LoadDoc { .. }));
        let msg = effects.run(load.expect("a load").clone()).unwrap();
        update(state, msg);
    }

    fn shown(state: &State) -> (&str, String) {
        let doc = state.doc.as_ref().unwrap();
        (&doc.text, doc.source.name().into_owned())
    }

    const LOG: &str = "12:00 INFO [main] started\n\
        12:01 INFO [main] got {\"id\":7,\"tags\":[\"a\",\"b\"]} in 3 ms\n\
        12:02 INFO [main] body=\"{\\\"ok\\\":true}\" [1]\n";

    #[test]
    fn a_log_lines_json_is_viewed_and_back() {
        let mut state = loaded("logs/app.log", LOG, 80, 12);
        assert_eq!(
            labeled(&mut state),
            ["{\"id\":7,\"tags\":[\"a\",\"b\"]}", "\"{\\\"ok\\\":true}\""]
        );
        assert_eq!(state.picking(), Picking::Labels);
        let screen = frame(&state);
        assert!(screen[1].contains("got a\"id\":7"), "{screen:#?}");
        assert!(screen[2].contains("body=s{"), "{screen:#?}");
        assert!(screen[11].contains("type a label"), "{screen:#?}");

        // a letter of no label changes nothing
        typed(&mut state, "l");
        assert_eq!(state.picking(), Picking::Labels);
        typed(&mut state, "a");
        assert_eq!(state.picking(), Picking::Menu);
        let screen = frame(&state).join("\n");
        for line in ["JSON · 25 B", "view pretty-printed", "copy as written"] {
            assert!(screen.contains(line), "{screen}");
        }
        // it is minified already
        assert!(!screen.contains("copy minified"), "{screen}");

        let cmds = update(&mut state, Msg::PickDo);
        assert_eq!(state.picking(), Picking::Closed);
        load(&mut state, &cmds);
        let pretty = "{\n  \"id\": 7,\n  \"tags\": [\n    \"a\",\n    \"b\"\n  ]\n}\n";
        assert_eq!(shown(&state), (pretty, "JSON · app.log:2".into()));
        let doc = state.doc.as_ref().unwrap();
        assert_eq!(doc.filetype, FileType::Text { lang: Some("JSON") });

        update(&mut state, Msg::Back);
        assert_eq!(shown(&state).0, LOG);
        // while its file is still being checked
        assert!(state.loading());
        assert_eq!(labeled(&mut state).len(), 2);
        update(&mut state, Msg::PickClose);
        update(&mut state, doc_loaded("logs/app.log", LOG));
        update(&mut state, Msg::Forward);
        assert_eq!(shown(&state).0, pretty);
    }

    /// Nothing of a derived document's is the file's: not its watch, its gutter or its check as it
    /// comes back. Picked again it is the one made before.
    #[test]
    fn a_derived_document_has_no_file() {
        let mut state = loaded("app.log", LOG, 80, 12);
        update(&mut state, Msg::PickOpen);
        typed(&mut state, "a");
        let cmds = act(&mut state, "view");
        let made = loader_answer(&cmds, "{\n  \"a\": 1\n}\n");
        let cmds = update(&mut state, made);
        let file = |c: &Cmd| matches!(c, Cmd::Watch { .. } | Cmd::RunGit { .. });
        assert!(!cmds.iter().any(file), "{cmds:?}");
        let generation = state.doc.as_ref().unwrap().generation;

        let back = update(&mut state, Msg::Back);
        // the log's own check
        assert!(back.iter().any(|c| matches!(c, Cmd::LoadDoc { .. })));
        update(&mut state, doc_loaded("app.log", LOG));
        let cmds = update(&mut state, Msg::Forward);
        assert!(!cmds.iter().any(|c| matches!(c, Cmd::LoadDoc { .. })));
        assert!(!state.loading());
        assert_eq!(state.doc.as_ref().unwrap().generation, generation);

        update(&mut state, Msg::Back);
        update(&mut state, doc_loaded("app.log", LOG));
        update(&mut state, Msg::PickOpen);
        typed(&mut state, "a");
        let cmds = act(&mut state, "view");
        assert!(!cmds.iter().any(|c| matches!(c, Cmd::LoadDoc { .. })));
        assert_eq!(state.doc.as_ref().unwrap().generation, generation);
        // it's in the history as a followed link is
        update(&mut state, Msg::Back);
        assert_eq!(shown(&state).0, LOG);
    }

    /// `e` edits the file at the line the JSON is on, from a view of a view too, and `r` makes the
    /// view again from what the file holds by then.
    #[test]
    fn e_edits_the_origin_and_r_makes_it_again() {
        let dir = std::env::temp_dir().join(format!("ada-picker-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("app.log");
        let log = "one\ntwo {\"a\":\"{\\\"b\\\":[1,2]}\"}\n";
        std::fs::write(&path, log).unwrap();
        let name = path.to_str().unwrap();
        let mut state = loaded(name, log, 60, 12);
        view(&mut state, "a");
        assert_eq!(shown(&state).1, "JSON · app.log:2");
        view(&mut state, "a");
        assert_eq!(
            shown(&state),
            (
                "{\n  \"b\": [\n    1,\n    2\n  ]\n}\n",
                "JSON · JSON · app.log:2:2".into()
            )
        );
        let edit = Cmd::SpawnEditor {
            file: path.clone(),
            line: 2,
        };
        assert_eq!(update(&mut state, Msg::Edit), [edit]);

        // what comes after it changes nothing
        std::fs::write(&path, format!("{log}three\n")).unwrap();
        let cmds = update(&mut state, Msg::Reload);
        load(&mut state, &cmds);
        assert_eq!(state.status.as_deref(), Some("reloaded"));
        std::fs::write(&path, format!("zero\n{log}")).unwrap();
        let cmds = update(&mut state, Msg::Reload);
        load(&mut state, &cmds);
        assert_eq!(
            state.status.as_deref(),
            Some("app.log changed since: the JSON at line 2 isn't there")
        );
        assert!(!state.loading());
        std::fs::remove_file(&path).unwrap();
        let cmds = update(&mut state, Msg::Reload);
        load(&mut state, &cmds);
        assert!(state.status.as_deref().unwrap().starts_with(name));
        std::fs::remove_dir(&dir).unwrap();

        let mut state = loaded("-", LOG, 60, 12);
        view(&mut state, "a");
        update(&mut state, Msg::Edit);
        assert_eq!(state.status.as_deref(), Some("stdin can't be edited"));
    }

    #[test]
    fn the_copies() {
        let line = "x \"{\\\"a\\\": [1, 2]}\" y\n";
        let mut state = loaded("a.log", line, 60, 12);
        let mut copy = |what: &str| {
            update(&mut state, Msg::PickOpen);
            typed(&mut state, "a");
            let cmds = act(&mut state, what);
            assert_eq!(state.picking(), Picking::Closed);
            (copied(&cmds).unwrap().to_owned(), state.status.take())
        };
        assert_eq!(copy("copy as").0, "\"{\\\"a\\\": [1, 2]}\"");
        assert_eq!(
            copy("copy pretty").0,
            "{\n  \"a\": [\n    1,\n    2\n  ]\n}\n"
        );
        let (text, status) = copy("copy minified");
        assert_eq!(text, "{\"a\":[1,2]}");
        assert_eq!(status.as_deref(), Some("copied the JSON minified, 11 B"));
    }

    /// A value that wraps over many rows, or runs out of sight sideways, is found whole, its label
    /// where it first shows.
    #[test]
    fn json_longer_than_the_screen() {
        let items: Vec<String> = (0..200).map(|i| format!("\"item {i}\"")).collect();
        let json = format!("[{}]", items.join(","));
        let text = format!("first\nsome words {json}\nlast\n");
        let mut state = loaded("a.log", &text, 40, 10);
        assert_eq!(labeled(&mut state), [json.as_str()]);
        assert_eq!(cell(&state, "words a"), (8, 1));
        update(&mut state, Msg::PickClose);
        // with its start and its end off the screen
        let by = ScrollBy::Rows(20);
        update(&mut state, Msg::Scroll { by });
        assert_eq!(labeled(&mut state), [json.as_str()]);
        update(&mut state, Msg::PickClose);
        update(&mut state, Msg::Scroll { by: ScrollBy::Top });
        update(&mut state, Msg::ToggleCodeWrap);
        update(&mut state, Msg::ScrollCodeX { by: 104 });
        assert_eq!(labeled(&mut state), [json.as_str()]);
        let target = &state.picker.as_ref().unwrap().targets[0];
        assert_eq!(target.cells.len(), 1);
        // and none once it is out of sight
        update(&mut state, Msg::PickClose);
        let text = format!("{{\"a\":1}} {}\n", "x ".repeat(200));
        let mut state = loaded("a.log", &text, 40, 10);
        update(&mut state, Msg::ToggleCodeWrap);
        assert_eq!(labeled(&mut state).len(), 1);
        update(&mut state, Msg::PickClose);
        update(&mut state, Msg::ScrollCodeX { by: 16 });
        assert_eq!(labeled(&mut state), Vec::<String>::new());
        assert_eq!(state.status.as_deref(), Some("no JSON on screen"));
    }

    /// A long line of many values, its first bracket never closed, costs what shows of it: 8 MB took
    /// 6 s, each value's line counted from the line's start.
    #[test]
    fn a_long_line_of_many_values_is_quick() {
        let text = format!("[{}\n", "{\"a\":1},".repeat(500_000));
        let colored = format!("\x1b[1m[\x1b[0m{}\n", "{\"a\":1},".repeat(500_000));
        let hashes = format!("{}\n", "9d552f3 ".repeat(1_000_000));
        for (path, text) in [("a.log", text), ("-", colored), ("b.log", hashes)] {
            let mut state = loaded(path, &text, 80, 24);
            let doc_gen = state.doc.as_ref().unwrap().generation;
            update(&mut state, Msg::InRepo { doc_gen });
            update(
                &mut state,
                Msg::Scroll {
                    by: ScrollBy::Bottom,
                },
            );
            let start = std::time::Instant::now();
            assert!(labeled(&mut state).len() > 100);
            assert!(start.elapsed().as_secs() < 2, "{:?}", start.elapsed());
        }
    }

    /// Tabs, a `\r\n`, and a pipe's escapes show otherwise than they are written: what is picked is
    /// where the text has it.
    #[test]
    fn spans_are_of_the_text_as_held() {
        let mut state = loaded("a.tsv.log", "a\tb\t{\"x\":1}\tc\r\nd\r\n", 60, 10);
        assert_eq!(labeled(&mut state), ["{\"x\":1}"]);

        let line = "\x1b[2m12:00\x1b[0m \x1b[32mINFO\x1b[0m";
        let json = "{\"x\":\x1b[33m1\x1b[0m,\"y\":\"é\"}";
        let text = format!("{line} up\n{line} \x1b[1m{json}\x1b[0m {{\"z\":2}}\n");
        let mut state = loaded("-", &text, 60, 10);
        assert_eq!(state.doc.as_ref().unwrap().filetype, FileType::ANSI);
        assert_eq!(labeled(&mut state), [json, "{\"z\":2}"]);
        typed(&mut state, "a");
        let cmds = act(&mut state, "copy as");
        assert_eq!(copied(&cmds), Some("{\"x\":1,\"y\":\"é\"}"));
    }

    /// In a note: in a paragraph, a code span, a block in a list and a table's cell, but not where
    /// the source says it otherwise.
    #[test]
    fn json_in_a_note() {
        let note = "# {\"h\":1}\n\nSome {\"p\": 1} and `{\"c\":1}` words\n\n\
            - item\n\n  ```\n  {\"b\":1}\n  ```\n\n\
            > ```json\n> {\"q\":1}\n> ```\n\n\
            | a | b |\n|---|---|\n| {\"t\":1} | {\"e\":\"\\|\"} |\n\n{\"two\":\n1}\n";
        let mut state = loaded("n.md", note, 60, 40);
        let found = labeled(&mut state);
        let keys: Vec<&str> = found.iter().map(|f| &f[2..3]).collect();
        assert_eq!(keys, ["h", "p", "c", "b", "q", "t"]);
        let picker = state.picker.as_ref().unwrap();
        let lines: Vec<u32> = picker.targets.iter().map(|t| t.made.span.line()).collect();
        assert_eq!(lines, [1, 3, 3, 8, 12, 17]);
        typed(&mut state, "d");
        let cmds = act(&mut state, "view");
        load(&mut state, &cmds);
        assert_eq!(shown(&state).1, "JSON · n.md:3");
    }

    #[test]
    fn a_right_click_opens_the_menu_there() {
        let line = "got {\"n\":1,\"body\":\"{\\\"a\\\":1}\"} ok\n";
        let mut state = loaded("a.log", line, 60, 20);
        let titles = |state: &State| {
            let picker = state.picker.as_ref();
            (picker.into_iter().flat_map(|p| &p.targets))
                .map(Target::title)
                .collect::<Vec<_>>()
        };
        let at = |state: &mut State, needle: &str| {
            let (col, row) = cell(state, needle);
            update(state, Msg::PickAt { col, row });
            let titles = titles(state);
            assert_eq!(state.picking() == Picking::Menu, !titles.is_empty());
            update(state, Msg::PickClose);
            titles
        };
        assert_eq!(at(&mut state, "\"n\""), ["JSON · 26 B"]);
        assert_eq!(
            at(&mut state, "a\\\""),
            ["JSON in a string · 11 B", "JSON · 26 B"]
        );
        assert_eq!(at(&mut state, "got"), Vec::<String>::new());
        assert_eq!(state.status.as_deref(), Some("no JSON here"));
        // under the document, and on the status bar
        for row in [5, 19, 40] {
            update(&mut state, Msg::PickAt { col: 6, row });
            assert_eq!(state.picking(), Picking::Closed);
        }

        // a click takes an action, on a title nothing, and off the menu closes it
        let (col, row) = cell(&state, "a\\\"");
        update(&mut state, Msg::PickAt { col, row });
        let (x, y) = cell(&state, "JSON in a string");
        update(&mut state, Msg::PickClick { col: x, row: y });
        assert_eq!(state.picking(), Picking::Menu);
        let (x, y) = cell(&state, "copy minified");
        let cmds = update(&mut state, Msg::PickClick { col: x, row: y });
        assert_eq!(copied(&cmds), Some("{\"a\":1}"));
        update(&mut state, Msg::PickAt { col, row });
        update(&mut state, Msg::PickClick { col: 59, row: 18 });
        assert_eq!(state.picking(), Picking::Closed);
        // and on a labeled value opens its menu
        update(&mut state, Msg::PickOpen);
        update(&mut state, Msg::PickClick { col, row });
        assert_eq!(titles(&state), ["JSON · 26 B"]);
    }

    /// Selected text covers what no unit holds: a value written over several lines.
    #[test]
    fn a_selection_is_looked_in() {
        for (path, end) in [("a.log", "\n"), ("b.log", "\r\n")] {
            let text = ["request: {", "  \"a\": 1", "} done", "next"].join(end);
            let mut state = loaded(path, &text, 60, 20);
            assert_eq!(labeled(&mut state), Vec::<String>::new());
            let select = |state: &mut State, from: (u16, u16), to: (u16, u16)| {
                let (col, row) = from;
                update(state, Msg::Press { col, row, count: 1 });
                update(
                    state,
                    Msg::Drag {
                        col: to.0,
                        row: to.1,
                    },
                );
                update(state, Msg::Release);
            };
            let (from, to) = (cell(&state, "request"), cell(&state, "done"));
            select(&mut state, from, to);
            update(&mut state, Msg::PickOpen);
            assert_eq!(state.picking(), Picking::Menu);
            let cmds = act(&mut state, "copy minified");
            assert_eq!(copied(&cmds), Some("{\"a\":1}"));
            // a right click in it is one on its JSON
            update(&mut state, Msg::PickAt { col: 4, row: 1 });
            let cmds = act(&mut state, "view");
            load(&mut state, &cmds);
            assert_eq!(shown(&state).0, "{\n  \"a\": 1\n}\n");
            update(&mut state, Msg::Back);
            // the file, read to check the document that came back, says the same
            update(&mut state, doc_loaded(path, &text));
            let at = cell(&state, "next");
            select(&mut state, at, (at.0 + 2, at.1));
            update(&mut state, Msg::PickOpen);
            assert_eq!(state.status.as_deref(), Some("no JSON in the selection"));
        }
    }

    /// Lines that come while the picker is open don't move what it labels; closed, the view is back
    /// at the end it follows.
    #[test]
    fn a_followed_input_holds_still() {
        let line = |i: usize| format!("{i} {{\"a\":{i}}}\n");
        let mut text: String = (0..30).map(line).collect();
        let mut state = loaded("-", &text, 40, 10);
        update(&mut state, Msg::Tail);
        let top = state.scroll;
        assert!(top > 0 && state.following);
        let mut more = |state: &mut State| {
            let from = text.len();
            text.push_str(&line(99));
            let appended = Msg::Appended {
                path: Source::Stdin,
                from: from as u64,
                more: Tail {
                    text: text.as_str().into(),
                    from,
                },
            };
            update(state, appended);
        };
        update(&mut state, Msg::PickOpen);
        more(&mut state);
        more(&mut state);
        assert_eq!((state.scroll, state.picking()), (top, Picking::Labels));
        update(&mut state, Msg::PickClose);
        assert_eq!((state.scroll, state.following), (top + 2, true));
        // viewing leaves the place it was picked at
        update(&mut state, Msg::PickOpen);
        more(&mut state);
        typed(&mut state, "a");
        let cmds = act(&mut state, "view");
        load(&mut state, &cmds);
        update(&mut state, Msg::Back);
        assert_eq!(state.scroll, top + 2);
    }

    #[test]
    fn labels_tell_a_full_screen_apart() {
        for n in [1, 9, 10, 81, 82, MOST] {
            let mut all: Vec<String> = labels(n).collect();
            assert_eq!(all.len(), n);
            assert!(all.iter().all(|l| l.len() == all[0].len()));
            all.sort();
            all.dedup();
            assert_eq!(all.len(), n);
        }
        let text: String = (0..12).map(|i| format!("{{\"a\":{i}}}\n")).collect();
        let mut state = loaded("a.log", &text, 40, 20);
        labeled(&mut state);
        typed(&mut state, "s");
        // those it can still be keep a letter, the others none
        let screen = frame(&state);
        assert!(screen[0].contains("{\"a\":0}"), "{screen:#?}");
        assert!(screen[9].contains("a\"a\":9}"), "{screen:#?}");
        update(&mut state, Msg::PickErase);
        assert!(frame(&state)[0].contains("aaa\":0}"));
        typed(&mut state, "sd");
        let cmds = act(&mut state, "copy as");
        assert_eq!(copied(&cmds), Some("{\"a\":11}"));
    }

    /// The rest of the screen is dimmed, and whatever else happens leaves no picker behind that
    /// points at what isn't there.
    #[test]
    fn what_the_picker_covers_and_what_closes_it() {
        let mut state = loaded("app.log", LOG, 80, 12);
        update(&mut state, Msg::PickOpen);
        let mut grid = Grid::empty(Rect::new(0, 0, 80, 12));
        crate::ui::view(&state, &mut grid);
        let dimmed = |x: u16, y: u16| grid[(x, y)].modifier().contains(Modifier::DIM);
        let (x, y) = cell(&state, "\"id\"");
        assert!(dimmed(x - 4, y) && !dimmed(x, y) && dimmed(x, 0) && dimmed(x, 8));

        // laid out again, it labels what is on screen then
        let size = Size { w: 30, h: 12 };
        update(&mut state, Msg::Resize { size });
        assert_eq!(state.picking(), Picking::Labels);
        frame(&state);
        typed(&mut state, "a");
        let size = Size { w: 5, h: 2 };
        update(&mut state, Msg::Resize { size });
        assert_eq!(state.picking(), Picking::Closed);
        let size = Size { w: 80, h: 12 };
        update(&mut state, Msg::Resize { size });

        for msg in [
            Msg::Scroll { by: ScrollBy::Top },
            Msg::Help,
            Msg::HelpClose,
            Msg::Cancel,
        ] {
            update(&mut state, Msg::PickOpen);
            update(&mut state, msg);
            assert_eq!(state.picking(), Picking::Closed);
        }
        // with a popup open there is nothing to pick
        state.quit = false;
        update(&mut state, Msg::OpenOutline);
        update(&mut state, Msg::PickOpen);
        assert_eq!(state.picking(), Picking::Closed);
        update(&mut state, Msg::OutlineClose);
        // another text under it
        update(&mut state, Msg::PickOpen);
        update(&mut state, doc_loaded("app.log", "gone\n"));
        assert_eq!(state.picking(), Picking::Closed);
    }

    /// ACT-005: which words are hashes.
    #[test]
    fn hashes_are_words_of_their_own() {
        let full = "0123456789012345678901234567890123456789";
        for (text, found) in [
            ("fixed in 9d552f3.", vec!["9d552f3"]),
            (
                "`6bf8f4f`..28a0133b, (abc1234)",
                vec!["6bf8f4f", "28a0133b", "abc1234"],
            ),
            // a number or a word, but where it can only be a hash
            ("1234567 defaced 20261221", vec![]),
            ("commit 1234567", vec!["1234567"]),
            (full, vec![full]),
            // too short, too long, another case, a part of a longer word
            (
                "9d552f 0123456789abcdef0123456789abcdef012345678 9D552F3",
                vec![],
            ),
            ("x9d552f3 9d552f3_ 0x9d552f3 é9d552f3", vec![]),
            // an id, a color, a file's name
            (
                "550e8400-e29b-41d4-a716-44665544000a #9d552f3a a-9d552f3.rs",
                vec![],
            ),
            ("- 9d552f3 - 6bf8f4f-", vec!["9d552f3", "6bf8f4f"]),
            ("", vec![]),
        ] {
            let words: Vec<&str> = hashes(text).map(|w| &text[w.range().clone()]).collect();
            assert_eq!(words, found, "{text}");
        }
    }

    /// ACT-005: a hash in a repository is labeled beside the JSON, and its commit shown as a diff
    /// whose paths are links, from the top of the commit's worktree.
    #[test]
    fn a_hash_shows_its_commit() {
        let text = "9d552f3 got {\"id\":7,\"sha\":\"6bf8f4f\"}\nand 28a0133 too\n";
        let mut state = loaded("log/app.log", text, 80, 12);
        assert_eq!(labeled(&mut state).len(), 1, "in no repository");
        update(&mut state, Msg::PickClose);
        let doc_gen = state.doc.as_ref().unwrap().generation;
        update(&mut state, Msg::InRepo { doc_gen });
        assert_eq!(
            labeled(&mut state),
            ["9d552f3", "{\"id\":7,\"sha\":\"6bf8f4f\"}", "28a0133"]
        );
        typed(&mut state, "d");
        let screen = frame(&state).join("\n");
        for line in ["commit 28a0133", "show the commit", "copy the hash"] {
            assert!(screen.contains(line), "{screen}");
        }
        let cmds = act(&mut state, "copy");
        assert_eq!(copied(&cmds), Some("28a0133"));
        assert_eq!(state.status.as_deref(), Some("copied 28a0133"));

        update(&mut state, Msg::PickOpen);
        typed(&mut state, "a");
        let cmds = act(&mut state, "show");
        let diff = "commit 9d552f3f8e79\n\n    fix\n\ndiff --git a/log/x.rs b/log/x.rs\n\
            --- a/log/x.rs\n+++ b/log/x.rs\n@@ -1 +1 @@\n-a\n+b\n";
        let made = loader_answer(&cmds, diff);
        let cmds = update(&mut state, made);
        assert_eq!(shown(&state), (diff, "commit · app.log:1".into()));
        assert_eq!(state.doc.as_ref().unwrap().filetype, FileType::DIFF);
        let resolve = cmds.iter().find_map(|c| match c {
            Cmd::ResolveLinks { commit, .. } => Some(commit.clone()),
            _ => None,
        });
        assert_eq!(resolve, Some(Some("9d552f3f8e79".into())));
        let repo = cmds.iter().find_map(|c| match c {
            Cmd::FindRepo { file, .. } => Some(file.clone()),
            _ => None,
        });
        assert_eq!(repo, Some(Some("log/app.log".into())));
        update(&mut state, Msg::Back);
        assert_eq!(shown(&state).0, text);
    }

    /// A right click on a hash inside JSON offers both, the hash first; a selection its first hash
    /// when it holds no JSON.
    #[test]
    fn a_hash_clicked_or_selected() {
        let text = "sha {\"id\":7,\"sha\":\"6bf8f4f\"} 6bf8f4f\nat 28a0133 too\n";
        let mut state = loaded("app.log", text, 80, 12);
        let doc_gen = state.doc.as_ref().unwrap().generation;
        update(&mut state, Msg::InRepo { doc_gen });
        let titles = |state: &State| {
            let picker = state.picker.as_ref();
            (picker.into_iter().flat_map(|p| &p.targets))
                .map(Target::title)
                .collect::<Vec<_>>()
        };
        for (needle, found) in [
            ("6bf8f4f\"", vec!["commit 6bf8f4f", "JSON · 24 B"]),
            ("id", vec!["JSON · 24 B"]),
            ("6bf8f4f ", vec!["commit 6bf8f4f"]),
            ("too", vec![]),
        ] {
            let (col, row) = cell(&state, needle);
            update(&mut state, Msg::PickAt { col, row });
            assert_eq!(titles(&state), found, "{needle}");
            update(&mut state, Msg::PickClose);
        }
        assert_eq!(state.status.as_deref(), Some("no JSON or commit here"));
        let (col, row) = cell(&state, "at 28a");
        update(&mut state, Msg::Press { col, row, count: 1 });
        update(&mut state, Msg::Drag { col: col + 12, row });
        update(&mut state, Msg::Release);
        update(&mut state, Msg::PickOpen);
        assert_eq!(titles(&state), ["commit 28a0133"]);

        // the hashes of a diff's files are no commits'
        let diff = "commit 9d552f3\n\ndiff --git a/x b/x\nindex 6bf8f4f..28a0133 100644\n";
        let mut state = loaded("x.diff", diff, 80, 12);
        let doc_gen = state.doc.as_ref().unwrap().generation;
        update(&mut state, Msg::InRepo { doc_gen });
        assert_eq!(labeled(&mut state), ["9d552f3"]);
    }

    /// `S-Backspace` counts a view as another file, and one the cache has let go of is made again
    /// from the file.
    #[test]
    fn a_view_the_cache_let_go_of() {
        let mut state = loaded("app.log", LOG, 80, 12);
        view(&mut state, "a");
        update(&mut state, Msg::BackFile);
        assert_eq!(shown(&state).0, LOG);
        update(&mut state, doc_loaded("app.log", LOG));
        state.cache.clear();
        let cmds = update(&mut state, Msg::Forward);
        let Some(Cmd::LoadDoc {
            source, prepare, ..
        }) = cmds.first()
        else {
            panic!("no load in {cmds:?}");
        };
        assert_eq!(source.as_path(), Path::new("app.log"));
        let origin = prepare.origin.clone().map(|(source, _)| source);
        assert_eq!(origin, Some("app.log".into()));
        load(&mut state, &cmds);
        assert!(shown(&state).0.starts_with("{\n  \"id\": 7"));
    }
}
