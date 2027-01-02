//! Search (ADR-12, architecture §6). A regex runs over markup-free text built from the IR, so it
//! never has to account for `**`, backticks or decorations. Link destinations, aliased wiki
//! targets and image sources are searched too, as *hidden* units owned by a visible link, and
//! typeset math's TeX as units *behind* the math it shows as (OBS-003).
//!
//! The text depends only on the Doc. Matches are projected onto rows and columns per layout, so
//! they survive resize and table-mode changes. A reload that parsed only what changed keeps the
//! rest of all three (`splice`). A file of code or a log is searched in its own text (`file`).

mod around;
mod file;
mod pattern;
mod pieces;
mod splice;
mod units;

pub use around::{Around, Kept, merge};
pub use pattern::{Regex, compile};
pub use splice::{NewUnits, rematch, stays_in_line};
pub use units::{UnitTexts, code_with};

use std::ops::Range;

use file::Lines;

use crate::doc::{Block, BlockKind, CodeBlock, Doc, Inlines, LinkId, LinkKind, UnitId, code_lines};
use crate::layout::{self, Layout, LineCol, Row, RowKind, WindowCol, expand_tabs_onto, wrap};
use crate::order;

/// Matches past this many are dropped: a pattern like `.` shouldn't stall the UI. A search in the
/// viewer keeps those around its screen ([`Around`]). Under Miri 2,000, so the tests that reach it
/// finish in minutes.
pub const MAX_MATCHES: usize = if cfg!(miri) { 2_000 } else { 100_000 };

/// A match in a link's hidden text shows on the link's first rows, this many stretches of them at
/// most: an image's `data:` URI may wrap to thousands of rows and match thousands of times, and
/// each match on every row took 3.9 GB for a key in a 1 MB note (SRCH-009).
const OWNER_ROWS: usize = 32;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UnitKind {
    Visible,
    /// Text that isn't on screen, such as a link's destination: matches show on its owner.
    Hidden {
        owner: LinkId,
    },
    /// The TeX of typeset math (OBS-003): matches show on bytes `start..end` of visible unit
    /// `unit`, the math as it shows.
    Behind {
        unit: UnitId,
        start: u32,
        end: u32,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Unit {
    /// Bytes of [`SearchMap::text`].
    pub start: u32,
    pub end: u32,
    pub kind: UnitKind,
}

/// A Doc's searchable text: every unit, joined with `\n`. Visible units come first, indexed by
/// [`UnitId`], then the TeX behind math, in its units' order, then links' hidden text, in the
/// links'. A whole file's are its lines, read from the text it has already: `text` and `units`
/// are empty.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct SearchMap {
    pub text: String,
    pub units: Vec<Unit>,
    file: Option<Lines>,
}

impl SearchMap {
    pub fn build(doc: &Doc) -> Self {
        let file = Lines::of(doc);
        if file.is_some() {
            return SearchMap {
                file,
                ..SearchMap::default()
            };
        }
        // sized up front, for about what the units take: grown by doubling, each step left the
        // last copy in glibc's heap as a hole (O-035). What isn't filled isn't touched, and goes
        // back below
        let units = doc.unit_count as usize;
        let hidden: usize = doc.links.iter().map(|l| l.dest.len() + 1).sum();
        let room = doc.text.note.len() + doc.text.added.len() + units + hidden;
        let mut texts = Texts::new(0..doc.unit_count, room);
        texts.map.units.reserve_exact(units + doc.links.len());
        let footnotes = doc.footnotes.iter().map(|f| &f.blocks[..]);
        for blocks in std::iter::once(&doc.blocks[..]).chain(footnotes) {
            collect(blocks, doc, &mut texts);
        }
        let mut map = Self::of(texts, doc, 0..doc.links.len());
        map.text.pop();
        map.text.shrink_to_fit();
        map.units.shrink_to_fit();
        map
    }

    /// The units of `texts` and what `doc`'s links `links` hide, a `\n` after each.
    fn of(texts: Texts, doc: &Doc, links: Range<usize>) -> Self {
        let (mut map, mut math) = texts.finish();
        // footnotes come last, wherever they're defined
        order::by_key(&mut math, |&(unit, ..)| u64::from(unit));
        let hiding = &doc.links[links.clone()];
        for (unit, id, range) in math {
            let Some(tex) = doc.math.get(id as usize) else {
                continue;
            };
            let kind = UnitKind::Behind {
                unit,
                start: range.start,
                end: range.end,
            };
            map.push(&wrap::clean(&tex.of(&doc.text).replace('\n', " ")), kind);
        }
        for (id, link) in links.zip(hiding) {
            let hidden = match link.kind {
                LinkKind::Inline | LinkKind::Reference | LinkKind::Image => true,
                LinkKind::Wiki { aliased } => aliased,
                // a diff's path or hunk is the text it's on (FEAT-029, FEAT-030)
                LinkKind::Autolink
                | LinkKind::Email
                | LinkKind::Footnote(_)
                | LinkKind::Path
                | LinkKind::View => false,
            };
            if hidden && !link.dest.is_empty() {
                let owner = id as LinkId;
                map.push(&wrap::clean(&link.dest), UnitKind::Hidden { owner });
            }
        }
        map
    }

    fn push(&mut self, text: &str, kind: UnitKind) {
        self.push_with(kind, |out| out.push_str(text));
    }

    /// Empty units up to `units` in all.
    fn pad(&mut self, units: usize) {
        while self.units.len() < units {
            self.push("", UnitKind::Visible);
        }
    }

    /// Add a unit, whose text `write` appends.
    fn push_with(&mut self, kind: UnitKind, write: impl FnOnce(&mut String)) {
        let start = self.text.len() as u32;
        write(&mut self.text);
        self.units.push(Unit {
            start,
            end: self.text.len() as u32,
            kind,
        });
        self.text.push('\n');
    }

    /// Take the lines a whole file grew by (FEAT-027), making this the map
    /// [`SearchMap::build`] makes of `doc`; false when it isn't a whole file's.
    pub fn grow(&mut self, doc: &Doc) -> bool {
        self.file.as_mut().is_some_and(|lines| lines.grow(doc))
    }

    pub fn unit_text(&self, unit: UnitId) -> &str {
        if let Some(lines) = &self.file {
            return lines.line(unit);
        }
        self.units
            .get(unit as usize)
            .map_or("", |u| &self.text[u.start as usize..u.end as usize])
    }

    /// What unit `unit` is, if there is one.
    pub fn kind(&self, unit: UnitId) -> Option<UnitKind> {
        match &self.file {
            Some(lines) => ((unit as usize) < lines.len()).then_some(UnitKind::Visible),
            None => self.units.get(unit as usize).map(|u| u.kind),
        }
    }

    /// Add to `matches`, those of `re` before a whole file [grew](SearchMap::grow) by the lines
    /// from `first` on, the ones in these: then they are what [`SearchMap::find`] finds (SRCH-004).
    /// False, and `matches` stays as it was, where only that can tell: a pattern that may match
    /// across lines.
    pub fn find_new(&self, re: &Regex, first: UnitId, matches: &mut Vec<Match>) -> bool {
        (self.file.as_ref()).is_some_and(|lines| lines.find_from(re, first, matches))
    }

    /// Every non-empty match of `re`, in text order, clipped to the unit it starts in.
    pub fn find(&self, re: &Regex) -> Vec<Match> {
        let mut out = Vec::new();
        match &self.file {
            Some(lines) => _ = lines.find_from(re, 0, &mut out),
            None => self.find_units(re, 0..self.unit_count(), &mut out),
        }
        out
    }

    /// How many units there are: a note's visible ones, those behind math and those hidden, or a
    /// whole file's lines.
    pub fn unit_count(&self) -> UnitId {
        match &self.file {
            Some(lines) => lines.len() as UnitId,
            None => self.units.len() as UnitId,
        }
    }

    /// How many threads search it for `re`, a pattern that [stays in a line](stays_in_line): only a
    /// long file's text is cut for several (SRCH-013).
    fn threads(&self, re: &Regex) -> usize {
        (self.file.as_ref()).map_or(1, |lines| pieces::threads(re, lines.bytes()))
    }

    /// The first unit past `from` that starts `bytes` or more after it, or the unit count.
    pub fn units_past(&self, from: UnitId, bytes: usize) -> UnitId {
        let from = from as usize;
        let past = match &self.file {
            Some(lines) => lines.line_past(from, bytes),
            None => self.units.get(from).map_or(from, |u| {
                let to = u.start as usize + bytes;
                from + 1 + self.units[from + 1..].partition_point(|u| (u.start as usize) < to)
            }),
        };
        (past.max(from + 1) as UnitId).min(self.unit_count())
    }

    /// The first of the units before `until` that take `bytes` at most, or the one before it alone.
    pub fn units_before(&self, until: UnitId, bytes: usize) -> UnitId {
        let last = (until as usize).saturating_sub(1);
        let from = match &self.file {
            Some(lines) => lines.line_before(until as usize, bytes),
            None => self.units.get(last).map_or(last, |l| {
                self.units[..last].partition_point(|u| u.start as usize + bytes < l.end as usize)
            }),
        };
        from as UnitId
    }

    /// The matches of `re` in units `units`, put after `out`'s, [`MAX_MATCHES`] in all: what
    /// [`SearchMap::find`] finds in them, for a pattern that [stays in a line](stays_in_line), and
    /// in all the units for any (SRCH-012).
    pub fn find_units(&self, re: &Regex, units: Range<UnitId>, out: &mut Vec<Match>) {
        if let Some(lines) = &self.file {
            return lines.find_lines(re, units, out);
        }
        let (Some(first), Some(last)) = (
            self.units.get(units.start as usize),
            (units.end.checked_sub(1)).and_then(|u| self.units.get(u as usize)),
        ) else {
            return;
        };
        if out.len() >= MAX_MATCHES {
            return;
        }
        let base = first.start;
        // the unit of the match before, where the next one's is looked for from: they come in the
        // text's order (SRCH-005)
        let mut near = units.start as usize;
        for m in re.find_iter(&self.text[base as usize..last.end as usize]) {
            if m.is_empty() {
                continue;
            }
            let (start, end) = (base + m.start() as u32, base + m.end() as u32);
            let past = layout::seek(&self.units, near, |u| u.start <= start);
            let Some(unit) = past.checked_sub(1).and_then(|i| self.units.get(i)) else {
                continue;
            };
            near = past - 1;
            let end = end.min(unit.end);
            if start >= end {
                continue;
            }
            out.push(Match {
                unit: near as UnitId,
                start: start - unit.start,
                end: end - unit.start,
            });
            if out.len() >= MAX_MATCHES {
                break;
            }
        }
    }
}

/// The matches of `re`, a pattern that [stays in a line](stays_in_line), that show on rows `rows`
/// of `layout` and their projection: those of [`SearchMap::find`] and [`Projection::new`] whose
/// units show there, so what a frame of those rows shows of them (SRCH-012). The rest of the
/// matches waits for the frame.
///
/// A match's first cells, which tell its place in the screen's order, are where they'd be among
/// all: in a note, the segments are walked from the first of the unit the rows start in, and
/// from the first row of a table or a diagram they start in, whose units show on rows apart (a
/// card's header, cells wrapped side by side, labels drawn twice, or cut and listed in full in the
/// notes under the drawing); a match in a link's hidden text shows on the link's first rows,
/// wherever they are.
pub fn head(
    map: &SearchMap,
    re: &Regex,
    layout: &Layout,
    rows: Range<u32>,
) -> (Vec<Match>, Projection) {
    let mut matches = Vec::new();
    if layout.is_file() {
        let segs = layout.row_segs(rows.clone());
        if segs.is_empty() {
            return (matches, Projection::default());
        }
        // its lines, in its rows' order, each searched from its start
        let lines = layout.seg(segs.start).unit..layout.seg(segs.end - 1).unit + 1;
        map.find_units(re, lines, &mut matches);
        let all = 0..matches.len() as u32;
        let cells = file_cells(map, &matches, &[all], layout);
        let projection = Projection::of(cells, matches.len());
        return (matches, projection);
    }
    // from the first row of the table or diagram the rows start in: a table's cards each show its
    // header, a row of its cells wraps them side by side, and a diagram draws some labels twice
    let mut from = rows.start;
    let table = layout.tables.partition_point(|t| t.rows.end <= from);
    if let Some(t) = layout.tables.get(table).filter(|t| t.rows.contains(&from)) {
        from = t.rows.start;
    }
    // a diagram's notes are text under its drawing, of the same source, and what they say in full
    // the drawing may show further up
    if let Some(Row {
        kind: RowKind::Text,
        src,
        ..
    }) = layout.get_row(from)
    {
        let mut above = from;
        while above > 0
            && layout.row(above).kind == RowKind::Text
            && layout.row(above - 1).src.start == src.start
        {
            above -= 1;
        }
        if matches!(layout.row(above).kind, RowKind::Diagram { .. }) {
            from = above;
        }
    }
    if let Some(Row {
        kind: RowKind::Diagram { block, .. },
        ..
    }) = layout.get_row(from)
    {
        let drawn =
            |r: u32| matches!(layout.row(r).kind, RowKind::Diagram { block: b, .. } if b == block);
        while from > 0 && drawn(from - 1) {
            from -= 1;
        }
    }
    let mut segs = layout.row_segs(from..rows.end);
    if segs.is_empty() {
        return (matches, Projection::default());
    }
    // and from the first segment of the unit they start in
    let top = layout.seg(segs.start).unit;
    while segs.start > 0 && layout.seg(segs.start - 1).unit == top {
        segs.start -= 1;
    }
    let mut units: Vec<UnitId> = layout.segs(segs.clone()).map(|(_, s)| s.unit).collect();
    units.sort_unstable();
    units.dedup();
    add_unseen(map, layout, rows, &mut units);
    // runs of units one after the other, each searched as one text
    let mut k = 0;
    while let Some(&start) = units.get(k) {
        let run = units[k..]
            .iter()
            .zip(start..)
            .take_while(|&(&u, n)| u == n)
            .count();
        map.find_units(re, start..start + run as UnitId, &mut matches);
        k += run;
    }
    if matches.is_empty() {
        return (matches, Projection::default());
    }
    let all = 0..matches.len() as u32;
    let shown = cells_in::<true>(map, &matches, &[all], layout, segs);
    let projection = Projection::of(shown, matches.len());
    (matches, projection)
}

/// The units whose matches show on rows `rows` of `layout`, in order: those of the text there, of
/// the TeX behind their math and of the hidden text of the links there.
pub fn units_on(map: &SearchMap, layout: &Layout, rows: Range<u32>) -> Vec<UnitId> {
    let segs = layout.row_segs(rows.clone());
    let mut units: Vec<UnitId> = layout.segs(segs).map(|(_, s)| s.unit).collect();
    units.sort_unstable();
    units.dedup();
    add_unseen(map, layout, rows, &mut units);
    units
}

/// Add to `units`, visible ones in order, those of the TeX behind their math and of the hidden text
/// of the links on rows `rows`.
fn add_unseen(map: &SearchMap, layout: &Layout, rows: Range<u32>, units: &mut Vec<UnitId>) {
    let (tex, hidden) = map.sections();
    if tex < hidden {
        // the TeX behind the math in them
        let behind = |u: &Unit| match u.kind {
            UnitKind::Behind { unit, .. } => unit,
            _ => UnitId::MAX,
        };
        let math = &map.units[tex..hidden];
        for k in 0..units.len() {
            let from = math.partition_point(|u| behind(u) < units[k]);
            let to = from + math[from..].partition_point(|u| behind(u) == units[k]);
            units.extend((tex + from..tex + to).map(|i| i as UnitId));
        }
    }
    if hidden < map.units.len() {
        // the hidden text of the links on the rows
        let owner = |u: &Unit| match u.kind {
            UnitKind::Hidden { owner } => owner,
            _ => LinkId::MAX,
        };
        let links = &map.units[hidden..];
        // the link before's, where the next one's is looked for from: they mostly come in order
        let mut at = 0;
        for hit in layout.hits_on(rows) {
            at = layout::seek(links, at, |u| owner(u) < hit.link);
            if links.get(at).is_some_and(|u| owner(u) == hit.link) {
                units.push((hidden + at) as UnitId);
            }
        }
    }
    units.sort_unstable();
    units.dedup();
}

/// The visible units [`collect`] reads, each written where the map keeps it (SRCH-007), and where
/// typeset math is in them.
struct Texts {
    /// The units to read, the map's first being the first of them.
    units: Range<UnitId>,
    /// Those read so far, in their order, a `\n` after each.
    map: SearchMap,
    /// Those read after a later one, a footnote's defined before the note's end, and which each is.
    late: (SearchMap, Vec<UnitId>),
    math: Vec<InMath>,
}

/// The unit of a run of math, its [`crate::doc::MathId`], and its bytes in the unit.
type InMath = (UnitId, u32, Range<u32>);

impl Texts {
    /// None read yet of `units`, with room for `room` bytes of them.
    fn new(units: Range<UnitId>, room: usize) -> Self {
        Self {
            units,
            map: SearchMap {
                text: String::with_capacity(room),
                ..SearchMap::default()
            },
            late: Default::default(),
            math: Vec::new(),
        }
    }

    /// Unit `unit`, whose text `write` appends.
    fn put(&mut self, unit: UnitId, write: impl FnOnce(&mut String)) {
        if !self.units.contains(&unit) {
            return;
        }
        let slot = (unit - self.units.start) as usize;
        let map = if slot < self.map.units.len() {
            self.late.1.push(unit);
            &mut self.late.0
        } else {
            self.map.pad(slot);
            &mut self.map
        };
        map.push_with(UnitKind::Visible, write);
    }

    /// Every unit of these, in order, those never read empty; and the math in them.
    fn finish(mut self) -> (SearchMap, Vec<InMath>) {
        self.map.pad(self.units.len());
        let (late, which) = &self.late;
        if which.is_empty() {
            return (self.map, self.math);
        }
        let mut order: Vec<(UnitId, usize)> = which.iter().copied().zip(0..).collect();
        order.sort_unstable();
        let mut map = SearchMap {
            text: String::with_capacity(self.map.text.capacity() + late.text.len()),
            units: Vec::with_capacity(self.map.units.capacity()),
            file: None,
        };
        let mut order = order.into_iter().peekable();
        for (unit, of) in self.units.zip(&self.map.units) {
            let (mut from, mut of) = (&self.map, of);
            while let Some((_, i)) = order.next_if(|&(u, _)| u == unit) {
                (from, of) = (late, &late.units[i]);
            }
            map.push(&from.text[of.start as usize..of.end as usize], of.kind);
        }
        (map, self.math)
    }
}

fn collect(blocks: &[Block], doc: &Doc, texts: &mut Texts) {
    // runs' text, and where their math is
    fn put_runs(texts: &mut Texts, inlines: &Inlines, doc: &Doc) {
        let unit = inlines.unit;
        let mut math = std::mem::take(&mut texts.math);
        texts.put(unit, |out| {
            wrap::unit_text(doc.runs(inlines), doc, out, |id, r| {
                math.push((unit, id, r));
            });
        });
        texts.math = math;
    }
    for block in blocks {
        match &block.kind {
            BlockKind::Heading { inlines, .. }
            | BlockKind::Paragraph(inlines)
            | BlockKind::Math(inlines) => put_runs(texts, inlines, doc),
            BlockKind::Table(t) => {
                // the header's cells, then each row's
                for cell in &t.cells {
                    put_runs(texts, cell, doc);
                }
            }
            BlockKind::Code(code) => code_units(code, texts),
            BlockKind::Image { alt, unit, .. } => {
                texts.put(*unit, |out| {
                    out.push_str(&wrap::clean(layout::image_alt(alt)));
                });
            }
            BlockKind::List(list) => {
                for item in &list.items {
                    collect(&item.blocks, doc, texts);
                }
            }
            BlockKind::Quote { callout, blocks } => {
                if let Some(c) = callout {
                    put_runs(texts, &c.title, doc);
                }
                collect(blocks, doc, texts);
            }
            BlockKind::Embed(e) => {
                put_runs(texts, &e.title, doc);
                collect(&e.blocks, doc, texts);
            }
            BlockKind::Properties(p) => {
                for row in &p.rows {
                    put_runs(texts, &row.value, doc);
                }
                code_units(&p.source, texts);
            }
            BlockKind::Rule | BlockKind::Html(_) | BlockKind::FootnoteDefs => {}
        }
    }
}

/// A code block's lines, a unit each.
fn code_units(code: &CodeBlock, texts: &mut Texts) {
    for (unit, line) in (code.first_unit..).zip(code_lines(&code.text)) {
        texts.put(unit, |out| expand_tabs_onto(line, out));
    }
}

/// Bytes `a..b` of `text` without the [`NBSP`](crate::layout::wrap::NBSP)s at their ends.
fn unpadded(text: &str, a: u32, b: u32) -> (u32, u32) {
    let Some(t) = text.get(a as usize..b as usize) else {
        return (a, b);
    };
    let pad = wrap::NBSP;
    let lead = t.len() - t.trim_start_matches(pad).len();
    let trail = t.len() - t.trim_end_matches(pad).len();
    (a + lead as u32, (b - trail as u32).max(a + lead as u32))
}

/// A match: bytes `start..end` of a unit's text.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Match {
    pub unit: UnitId,
    pub start: u32,
    pub end: u32,
}

/// Cells a match covers on one row.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Cells {
    pub row: u32,
    pub cols: Range<LineCol>,
    /// The match, an index into the match list.
    pub at: u32,
    /// Painted on the owner of a hidden match.
    pub hidden: bool,
    /// In no-wrap code and diagrams: where the block's window starts, for paint to shift by
    /// the offset ([`Layout::shown_cols`]).
    pub window: Option<WindowCol>,
}

const _: () = assert!(size_of::<Cells>() == 20);

/// Matches projected onto one layout.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Projection {
    /// Sorted by row.
    pub cells: Vec<Cells>,
    /// Match indices in screen order; matches that don't render are left out.
    pub order: Vec<u32>,
    /// Beside `order`: the index of each match's first cells. Looking a match's row up by a scan
    /// of the cells, for each match in turn, took 1 s a key on XL scrolled to its end (100k
    /// matches above the screen, F-012).
    first: Vec<u32>,
    /// Match index → its position in `order`.
    rank: Vec<Option<u32>>,
}

impl Projection {
    pub fn new(map: &SearchMap, matches: &[Match], layout: &Layout) -> Self {
        let all = 0..matches.len() as u32;
        Self::of(cells(map, matches, &[all], layout), matches.len())
    }

    /// The matches of `re`, a pattern that [stays in a line](stays_in_line), on a piece of a print: the
    /// top-level blocks `blocks` of `doc`, laid out alone in `layout` with their search segments
    /// (LAY-015). They show where the whole note's do ([`Projection::new`]), their numbers the piece's
    /// own, as are `layout`'s units after.
    pub fn of_piece(doc: &Doc, blocks: Range<usize>, re: &Regex, layout: &mut Layout) -> Self {
        let units = layout.count_units();
        let mut texts = Texts::new(units.clone(), layout.text.len());
        let blocks = &doc.blocks[blocks];
        collect(blocks, doc, &mut texts);
        if (blocks.iter()).any(|b| matches!(b.kind, BlockKind::FootnoteDefs)) {
            for footnote in &doc.footnotes {
                collect(&footnote.blocks, doc, &mut texts);
            }
        }
        texts.math.retain(|(unit, ..)| units.contains(unit));
        let links = || layout.hits.iter().map(|h| h.link);
        let links = links().min().unwrap_or(0)..links().max().map_or(0, |l| l + 1);
        let mut map = SearchMap::of(texts, doc, links.start as usize..links.end as usize);
        for u in &mut map.units {
            if let UnitKind::Behind { unit, .. } = &mut u.kind {
                *unit -= units.start;
            }
        }
        Self::new(&map, &map.find(re), layout)
    }

    /// Project the matches a whole file's new lines added to `matches`
    /// ([`SearchMap::find_new`]), where `layout` laid them out after the rows it had.
    pub fn grow(&mut self, map: &SearchMap, matches: &[Match], layout: &Layout) {
        let new = self.rank.len() as u32..matches.len() as u32;
        self.add(cells(map, matches, &[new], layout), matches.len());
    }

    /// The projection of `matches` matches that show on `cells`.
    fn of(cells: Vec<Cells>, matches: usize) -> Self {
        let mut of = Self::default();
        of.add(cells, matches);
        of
    }

    /// Add `cells`, on rows after those there are, of matches that make `matches` in all.
    fn add(&mut self, cells: Vec<Cells>, matches: usize) {
        self.rank.resize(matches, None);
        let before = self.cells.len();
        for (k, c) in cells.iter().enumerate() {
            if let Some(slot) = self.rank.get_mut(c.at as usize)
                && slot.is_none()
            {
                *slot = Some(self.order.len() as u32);
                self.order.push(c.at);
                self.first.push((before + k) as u32);
            }
        }
        match before {
            0 => self.cells = cells,
            _ => self.cells.extend(cells),
        }
    }

    /// The position of match `at` in screen order.
    pub fn rank(&self, at: u32) -> Option<u32> {
        self.rank.get(at as usize).copied().flatten()
    }

    /// The first cells match `at` shows on.
    pub fn first_cells(&self, at: u32) -> Option<&Cells> {
        let rank = self.rank(at)?;
        self.cells.get(self.first[rank as usize] as usize)
    }

    /// The first row match `at` shows on.
    pub fn row_of(&self, at: u32) -> Option<u32> {
        self.first_cells(at).map(|c| c.row)
    }

    /// How many matches, the first ones in screen order, start showing above row `row`.
    pub fn above(&self, row: u32) -> usize {
        (self.first).partition_point(|&k| self.cells[k as usize].row < row)
    }

    /// The cells on rows `rows`.
    pub fn on_rows(&self, rows: Range<u32>) -> &[Cells] {
        let a = self.cells.partition_point(|c| c.row < rows.start);
        let b = self.cells.partition_point(|c| c.row < rows.end);
        &self.cells[a..b]
    }
}

/// [`cells`] in a whole file (LAY-016): its units are its lines, each on rows of its own one after
/// the other, and a file's links hide no text, so the matches and the rows they show on are walked
/// together, with no segment looked up or sorted: a [`SHARE`] of the matches at a time on the
/// [crew](crate::crew), when there are several.
fn file_cells(
    map: &SearchMap,
    matches: &[Match],
    which: &[Range<u32>],
    layout: &Layout,
) -> Vec<Cells> {
    let count: usize = which.iter().map(ExactSizeIterator::len).sum();
    if count < 2 * SHARE {
        return walk_cells(map, matches, which, layout);
    }
    let (mut shares, mut share) = (Vec::new(), Vec::new());
    let mut room = SHARE as u32;
    for range in which {
        let mut range = range.clone();
        while !range.is_empty() {
            let end = range.end.min(range.start.saturating_add(room));
            room -= end - range.start;
            share.push(range.start..end);
            range.start = end;
            if room == 0 {
                shares.push(std::mem::take(&mut share));
                room = SHARE as u32;
            }
        }
    }
    shares.push(share);
    let cells = crate::crew::pieces(shares.len(), |k| {
        walk_cells(map, matches, &shares[k], layout)
    });
    cells.concat()
}

/// Matches whose rows a thread looks up at a time ([`file_cells`]): ~0.2 ms of them.
const SHARE: usize = if cfg!(test) { 3 } else { 8 << 10 };

/// [`file_cells`] on one thread.
fn walk_cells(
    map: &SearchMap,
    matches: &[Match],
    which: &[Range<u32>],
    layout: &Layout,
) -> Vec<Cells> {
    let nowrap = !layout.params.code_wrap;
    let mut cells = Vec::new();
    let Some(mut walk) = layout.file_walk() else {
        return cells;
    };
    // the unit of the match before, and its text
    let mut on = (UnitId::MAX, "");
    // a row, a byte on it, and the columns from its segment's start to the byte: a no-wrap line of n
    // matches is measured once, not n times (F-012)
    let mut measured = (u32::MAX, 0, 0);
    for at in which.iter().cloned().flatten() {
        let m = &matches[at as usize];
        debug_assert!(
            map.kind(m.unit).is_none_or(|k| k == UnitKind::Visible),
            "a whole file hides no text"
        );
        if on.0 != m.unit {
            on = (m.unit, map.unit_text(m.unit));
        }
        let text = on.1;
        // from the row the match starts on
        walk.go_to_byte(m.unit, m.start);
        while let Some((row, seg)) = walk.seg() {
            let (a, b) = (m.start.max(seg.start), m.end.min(seg.end));
            if a >= b {
                break;
            }
            let mut width = |to: u32| {
                let (from, cols) = match measured {
                    (r, from, cols) if r == row && from <= to => (from, cols),
                    _ => (seg.start, 0),
                };
                let piece = text.get(from as usize..to as usize);
                let cols = cols + piece.map_or(0, wrap::text_width);
                measured = (row, to, cols);
                layout::line_cols(cols)
            };
            cells.push(Cells {
                row,
                cols: seg.col.saturating_add(width(a))..seg.col.saturating_add(width(b)),
                at,
                hidden: false,
                window: nowrap.then(|| WindowCol::new(seg.col)),
            });
            if m.end <= seg.end || !walk.go_on() {
                break;
            }
        }
    }
    debug_assert!(cells.is_sorted_by_key(|c| (c.row, c.cols.start)));
    cells
}

/// The cells `matches[r]` show on, for each `r` of `which` (ascending), sorted by row.
///
/// Matches come in their units' order: those in text, then those in TeX behind math, then those in
/// links' hidden text. The first two are walked beside the layout's segments ([`seg_cells`]), the
/// links' looked up by their hits; only where more than one kind shows are they sorted.
fn cells(map: &SearchMap, matches: &[Match], which: &[Range<u32>], layout: &Layout) -> Vec<Cells> {
    if layout.is_file() {
        return file_cells(map, matches, which, layout);
    }
    cells_in::<false>(map, matches, which, layout, 0..layout.seg_count())
}

/// [`cells`] in a note, with only segments `segs` walked: those of the matches' units' rows that
/// show there (SRCH-012). `FROM_FIRST` as [`seg_cells`]'s.
fn cells_in<const FROM_FIRST: bool>(
    map: &SearchMap,
    matches: &[Match],
    which: &[Range<u32>],
    layout: &Layout,
    segs: Range<usize>,
) -> Vec<Cells> {
    let kind = |m: &Match| map.units.get(m.unit as usize).map(|u| u.kind);
    let tex = matches.partition_point(|m| kind(m) == Some(UnitKind::Visible)) as u32;
    let hidden =
        matches.partition_point(|m| kind(m).is_some_and(|k| !matches!(k, UnitKind::Hidden { .. })));
    let parts = [
        0..tex,
        tex..hidden as u32,
        hidden as u32..matches.len() as u32,
    ];
    let mut cells = Vec::new();
    for range in which {
        let [text, tex, links] = parts.clone().map(|part| {
            range.start.clamp(part.start, part.end)..range.end.clamp(part.start, part.end)
        });
        let of = |r: &Range<u32>| &matches[r.start as usize..r.end as usize];
        let on = (layout, segs.clone());
        seg_cells::<FROM_FIRST>(map, (of(&text), text.start, false), on.clone(), &mut cells);
        if !tex.is_empty() {
            // a match in TeX shows on the whole of the math it typesets as
            let math = |m: &Match| match kind(m) {
                Some(UnitKind::Behind { unit, start, end }) => Match { unit, start, end },
                _ => *m,
            };
            let shown: Vec<Match> = of(&tex).iter().map(math).collect();
            seg_cells::<FROM_FIRST>(map, (&shown, tex.start, true), on, &mut cells);
        }
        if !links.is_empty() {
            hit_cells(map, matches, links, layout, &mut cells);
        }
    }
    sort_by_row(&mut cells);
    cells
}

/// Sort `cells` by row and column, where they aren't yet.
fn sort_by_row(cells: &mut [Cells]) {
    let by = |c: &Cells| order::pair(c.row as usize, c.cols.start as usize);
    if !cells.is_sorted_by_key(by) {
        order::by_key(cells, by);
    }
}

/// Add `next` to `cells`: one stretch for each row of a match, covering decoration inside it, such
/// as inline code's padding.
fn push_cells(cells: &mut Vec<Cells>, next: Cells) {
    match cells.last_mut() {
        Some(last) if (last.at, last.row, last.hidden) == (next.at, next.row, next.hidden) => {
            last.cols.end = last.cols.end.max(next.cols.end);
        }
        _ => cells.push(next),
    }
}

/// Add to `cells` those the stretches `shown` of units take, in the order of their units and in
/// each from its start: the matches from `first` on, in text, or `hidden`, the math their TeX
/// shows as.
///
/// The segments are walked, not the matches, as they are in screen order already (SRCH-005):
/// looked up by unit for each match, then sorted by row, 100,000 matches on XL took 8.6 ms a key.
/// Each segment takes its unit's matches from the first that ends past its start, so neither a
/// paragraph of many rows (SRCH-001) nor a line of many matches (F-012) is gone through again for
/// each. Only segments `segs` are walked.
///
/// `FROM_FIRST`: the table of each unit's first match starts at the first match's unit, for a few
/// rows' (SRCH-012), where a table from unit 0 would be mostly zeroes. Not for all of them: the
/// offset is an instruction more for each segment, and on XL's 79k a rare pattern's key took 8%
/// longer.
fn seg_cells<const FROM_FIRST: bool>(
    map: &SearchMap,
    (shown, first, hidden): (&[Match], u32, bool),
    (layout, segs): (&Layout, Range<usize>),
    cells: &mut Vec<Cells>,
) {
    let (Some(head), Some(last)) = (shown.first(), shown.last()) else {
        return;
    };
    // sized for a stretch a match and some that wrap: grown by doubling, it left holes (O-035)
    cells.reserve(shown.len() + shown.len() / 8);
    // each unit's first of `shown`, from 1; 0 where none is in it
    let base = if FROM_FIRST { head.unit } else { 0 };
    let mut firsts = vec![0u32; (last.unit - base) as usize + 1];
    for (k, m) in shown.iter().enumerate() {
        let slot = &mut firsts[(m.unit - base) as usize];
        if *slot == 0 {
            *slot = k as u32 + 1;
        }
    }
    let nowrap = !layout.params.code_wrap;
    // the last segment's unit, where its stretches are in `shown`, and its text
    let (mut on, mut of, mut text) = (UnitId::MAX, 0..0, "");
    // the first of those that ended past the last segment's start
    let mut near = 0;
    // the last segment's row, the first segment past it, and what the row is
    let (mut row, mut row_end, mut kind) = (0, 0, RowKind::Blank);
    for (i, seg) in layout.segs(segs) {
        let Some(&start @ 1..) = firsts.get(seg.unit.wrapping_sub(base) as usize) else {
            continue;
        };
        if seg.unit != on {
            let start = start as usize - 1;
            let len = layout::seek(&shown[start..], 0, |m| m.unit == seg.unit);
            (on, of, text) = (seg.unit, start..start + len, map.unit_text(seg.unit));
            near = 0;
        }
        let in_unit = &shown[of.clone()];
        near = layout::seek(in_unit, near, |m| m.end <= seg.start);
        if in_unit.get(near).is_none_or(|m| m.start >= seg.end) {
            continue;
        }
        if i >= row_end {
            row = layout.seg_row_from(i, row);
            row_end = layout.row_segs(row..row + 1).end;
            kind = layout.row(row).kind;
        }
        let window = match kind {
            RowKind::Code { .. } if nowrap => Some(WindowCol::new(seg.col)),
            // a diagram scrolls sideways whether code wraps or not
            RowKind::Diagram { x, .. } => Some(WindowCol::new(x.into())),
            _ => None,
        };
        // a byte, and the columns from the segment's start to it: carried on from match to match
        let mut measured = (seg.start, 0);
        let mut col = |to: u32| {
            if to < measured.0 {
                measured = (seg.start, 0);
            }
            let piece = text.get(measured.0 as usize..to as usize);
            measured = (to, measured.1 + piece.map_or(0, wrap::text_width));
            seg.col.saturating_add(layout::line_cols(measured.1))
        };
        for (k, m) in in_unit.iter().enumerate().skip(near) {
            if m.start >= seg.end {
                break;
            }
            let (mut a, mut b) = (m.start.max(seg.start), m.end.min(seg.end));
            if hidden {
                // the math as it shows, not the padding that aligns its rows
                (a, b) = unpadded(text, a, b);
            }
            if a >= b {
                continue;
            }
            let next = Cells {
                row,
                cols: col(a)..col(b),
                at: first + (of.start + k) as u32,
                hidden,
                window,
            };
            push_cells(cells, next);
        }
    }
}

/// Add to `cells` those of the matches `which`, in links' hidden text: their links' hits.
fn hit_cells(
    map: &SearchMap,
    matches: &[Match],
    which: Range<u32>,
    layout: &Layout,
    cells: &mut Vec<Cells>,
) {
    let mut by_link: Vec<u32> = (0..layout.hits.len() as u32).collect();
    order::by_key(&mut by_link, |&i| u64::from(layout.hits[i as usize].link));
    for at in which {
        let unit = map.units.get(matches[at as usize].unit as usize);
        let Some(UnitKind::Hidden { owner }) = unit.map(|u| u.kind) else {
            continue;
        };
        let first = by_link.partition_point(|&i| layout.hits[i as usize].link < owner);
        for &i in by_link[first..].iter().take(OWNER_ROWS) {
            let hit = &layout.hits[i as usize];
            if hit.link != owner {
                break;
            }
            let next = Cells {
                row: hit.row,
                cols: hit.cols.clone(),
                at,
                hidden: true,
                window: None,
            };
            push_cells(cells, next);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::doc::parse;
    use crate::layout::{LayoutParams, TableMode};
    use crate::theme::Theme;

    fn params(width: u16) -> LayoutParams {
        LayoutParams {
            width,
            max_width: None,
            table_mode: TableMode::Auto,
            code_wrap: true,
            code_labels: true,
            bare: false,
            line_numbers: Default::default(),
            glyphs_gen: 0,
            properties: Default::default(),
            images: None,
        }
    }

    /// The text under each match's cells, in screen order.
    fn found(md: &str, pattern: &str, width: u16) -> Vec<String> {
        found_with(md, pattern, params(width))
    }

    fn found_with(md: &str, pattern: &str, p: LayoutParams) -> Vec<String> {
        let theme = Theme::builtin();
        let doc = parse(md);
        let map = SearchMap::build(&doc);
        let matches = map.find(&compile(pattern).unwrap());
        let layout = crate::layout::layout(&doc, &theme.glyphs, p);
        let proj = Projection::new(&map, &matches, &layout);
        proj.order
            .iter()
            .map(|&at| {
                proj.cells
                    .iter()
                    .filter(|c| c.at == at)
                    .map(|c| {
                        let row = layout.row_text(c.row as usize);
                        let text: String = cells_text(&row, c.cols.clone());
                        if c.hidden { format!("[{text}]") } else { text }
                    })
                    .collect::<Vec<_>>()
                    .join("|")
            })
            .collect()
    }

    fn cells_text(row: &str, cols: Range<LineCol>) -> String {
        let mut col = 0;
        let mut out = String::new();
        for c in row.chars() {
            let w = unicode_width::UnicodeWidthChar::width(c).unwrap_or(0) as LineCol;
            if col >= cols.start && col < cols.end {
                out.push(c);
            }
            col += w;
        }
        out
    }

    #[test]
    fn markup_is_invisible_to_search() {
        let md = "**foo** _bar_\n\n[foo bar](x.md)\n\n`foo` bar\n\n## foo  bar\n";
        assert_eq!(
            found(md, "foo bar", 80),
            ["foo bar", "foo bar", "foo  bar"],
            "the heading has two spaces"
        );
        assert_eq!(found(md, "foo +bar", 80).len(), 4);
    }

    #[test]
    fn callout_titles_are_found() {
        let md = "> [!faq]- Are callouts foldable?\n> Yes, foldable.\n\n> [!tldr]\n> short\n";
        assert_eq!(found(md, "foldable", 80), ["foldable", "foldable"]);
        assert_eq!(found(md, "Tldr", 80), ["Tldr"]);
    }

    /// What a search keeps of Unicode (BIN-004): Perl's classes and case folding. Not `\p{…}`
    /// (README's search paragraph), but a `--workspace` build has it through xtask's fancy-regex,
    /// whose features unify with ada's, so that isn't asserted here.
    #[test]
    fn a_search_keeps_perls_classes_and_case_folding() {
        let first = |re: &str, text: &str| {
            let re = compile(re).unwrap();
            re.find_iter(text)
                .next()
                .map(|m| text[m.range()].to_owned())
        };
        assert_eq!(first(r"\w+", "– über").as_deref(), Some("über"));
        assert_eq!(first(r"\d+", "x ١٢٣").as_deref(), Some("١٢٣"));
        assert_eq!(
            first(r"\bstraße\b", "Die STRASSE, die Straße").as_deref(),
            Some("Straße")
        );
        assert_eq!(first("ärger", "ÄRGER").as_deref(), Some("ÄRGER"));
    }

    /// The binary search over a unit's segments finds what a scan of all of them finds, on every
    /// fixture (diagrams draw some labels twice, so their segments overlap), down to one column.
    #[test]
    fn projection_finds_what_a_scan_of_every_segment_finds() {
        let theme = Theme::builtin();
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures");
        let mut paths: Vec<_> = std::fs::read_dir(dir)
            .unwrap()
            .map(|e| e.unwrap().path())
            .filter(|p| p.extension().is_some_and(|e| e == "md"))
            .collect();
        paths.sort();
        // Miri takes minutes for them all: every other fixture (diagrams.md among them), one
        // pattern each in turn, at one column and at 80
        let step = if cfg!(miri) { 2 } else { 1 };
        let patterns = ["[a-z]+", "e", "a.*b", r"\w+ \w+"];
        let widths: &[u16] = if cfg!(miri) { &[1, 80] } else { &[1, 24, 80] };
        for (k, path) in paths.iter().enumerate().step_by(step) {
            let doc = parse(&std::fs::read_to_string(path).unwrap());
            let map = SearchMap::build(&doc);
            let some = match cfg!(miri) {
                true => &patterns[k / 2 % patterns.len()..][..1],
                false => &patterns[..],
            };
            for &pattern in some {
                let matches = map.find(&compile(pattern).unwrap());
                for &width in widths {
                    let layout = crate::layout::layout(&doc, &theme.glyphs, params(width));
                    let mut scanned = Vec::new();
                    for (at, m) in matches.iter().enumerate() {
                        if map.units[m.unit as usize].kind != UnitKind::Visible {
                            continue;
                        }
                        for (i, seg) in layout.segs(0..layout.seg_count()) {
                            if seg.unit == m.unit && m.start.max(seg.start) < m.end.min(seg.end) {
                                scanned.push((at as u32, layout.seg_row(i)));
                            }
                        }
                    }
                    let proj = Projection::new(&map, &matches, &layout);
                    let mut found: Vec<_> = (proj.cells.iter())
                        .filter(|c| !c.hidden)
                        .map(|c| (c.at, c.row))
                        .collect();
                    scanned.sort_unstable();
                    scanned.dedup();
                    found.sort_unstable();
                    found.dedup();
                    assert_eq!(found, scanned, "{} /{pattern}/ at {width}", path.display());
                }
            }
        }
    }

    #[test]
    fn matches_cross_soft_wraps() {
        let md = "alpha beta gamma delta\n";
        assert_eq!(found(md, "gamma delta", 20), ["gamma|delta"]);
    }

    #[test]
    fn smart_case() {
        let md = "Foo foo FOO\n";
        assert_eq!(found(md, "foo", 80).len(), 3);
        assert_eq!(found(md, "Foo", 80), ["Foo"]);
        assert_eq!(found(md, "Foo\\c", 80).len(), 3);
        assert_eq!(found(md, "\\Cfoo", 80), ["foo"]);
        assert_eq!(found(md, "\\w+", 80).len(), 3, "escapes are not uppercase");
        assert_eq!(found(md, "\\Sfoo", 80).len(), 0);
    }

    #[test]
    fn invalid_patterns_report_an_error() {
        let err = compile("foo(").unwrap_err();
        assert!(err.contains("unclosed"), "{err}");
    }

    /// An image's `data:` URI, long on screen and full of matches, doesn't take cells by both
    /// (SRCH-009): each match shows on the image's first rows.
    #[test]
    fn a_match_in_a_long_uri_shows_on_its_first_rows() {
        let theme = Theme::builtin();
        // Miri takes minutes for 64 KB: 4 KB, still hundreds of rows and matches
        let (n, rows, found) = match cfg!(miri) {
            true => (1 << 9, 100, 500),
            false => (8 << 10, 1000, 8000),
        };
        let md = format!("![](data:image/png;base64,{})\n", "aBc9/+xY".repeat(n));
        let doc = parse(&md);
        let map = SearchMap::build(&doc);
        let matches = map.find(&compile("abc").unwrap());
        let layout = crate::layout::layout(&doc, &theme.glyphs, params(20));
        assert!(layout.row_count() > rows && matches.len() > found);
        let proj = Projection::new(&map, &matches, &layout);
        let hidden = proj.cells.iter().filter(|c| c.hidden).count();
        assert!(hidden <= matches.len() * OWNER_ROWS, "{hidden} cells");
        assert_eq!(proj.order.len(), matches.len(), "every match shows");
    }

    /// A match's cells on a row are one stretch, over the padding of inline code in it, also where
    /// a match in the link's hidden text shows on the same cells.
    #[test]
    fn a_match_is_one_stretch_beside_a_hidden_one() {
        let md = "[foo `bar` baz](foo%20bar) and foo `bar`\n";
        let code_pad = 1;
        let glyphs = crate::theme::Glyphs {
            code_pad,
            ..Theme::builtin().glyphs.clone()
        };
        let doc = parse(md);
        let map = SearchMap::build(&doc);
        let layout = crate::layout::layout(&doc, &glyphs, params(80));
        let matches = map.find(&compile("foo.*bar").unwrap());
        let proj = Projection::new(&map, &matches, &layout);
        let visible: Vec<_> = proj.cells.iter().filter(|c| !c.hidden).collect();
        assert_eq!(visible.len(), 1, "{:?}", proj.cells);
        assert_eq!(proj.cells.iter().filter(|c| c.hidden).count(), 1);
        assert!(proj.cells.is_sorted_by_key(|c| (c.row, c.cols.start)));
    }

    /// Units read out of their order, a footnote's defined before the note's end, are put in it.
    #[test]
    fn units_come_in_their_order_wherever_a_footnote_is() {
        let md =
            "a[^1] $\\alpha$\n\n[^1]: first $\\beta$\n\n    more[^2]\n\nb\n\n[^2]: second\n\nc\n";
        let doc = parse(md);
        let map = SearchMap::build(&doc);
        let units: Vec<&str> = (0..doc.unit_count).map(|u| map.unit_text(u)).collect();
        assert_eq!(units, ["a α", "first β", "more", "b", "second", "c"]);
        assert!(map.units.is_sorted_by_key(|u| u.start));
        assert_eq!(map.text.len(), map.units.last().unwrap().end as usize);
        assert_eq!(found(md, "alpha|beta", 80), ["[α]", "[β]"]);
    }

    /// `n` and `N` start from the screen: how many matches show above a row, as a scan counts.
    #[test]
    fn matches_above_a_row() {
        let md = "x\n\ny\n\nx x\n\n| a | x |\n|---|---|\n| x | b |\n\nx\n";
        let (doc, theme) = (parse(md), Theme::builtin());
        let map = SearchMap::build(&doc);
        let layout = crate::layout::layout(&doc, &theme.glyphs, params(40));
        let proj = Projection::new(&map, &map.find(&compile("x").unwrap()), &layout);
        assert_eq!(proj.order.len(), 6);
        for row in 0..layout.row_count() + 1 {
            let above = |&&at: &&u32| proj.row_of(at).unwrap() < row;
            assert_eq!(proj.above(row), proj.order.iter().filter(above).count());
        }
    }

    #[test]
    fn hidden_text_matches_on_its_owner() {
        let md = "see [the docs](../resources/README.md) and [[note#Part|alias]] and [[plain]]\n\n![cat](img/cat.png)\n";
        assert_eq!(found(md, "readme", 80), ["[the docs]"]);
        assert_eq!(found(md, "note", 80), ["[alias]"]);
        assert_eq!(found(md, "plain", 80), ["plain"], "no hidden twin");
        // the image block shows its source, but as a hidden unit it lands on the whole block
        assert_eq!(found(md, "cat", 80), ["[🖼 cat (img/cat.png)]", "cat"]);
    }

    /// Typeset math (OBS-003) is found by what it shows, and by its TeX: a match in the TeX
    /// lights up the math it typesets as, the rows of its line in display math.
    #[test]
    fn typeset_math_is_found_by_its_tex_too() {
        let md = "if $\\alpha \\le 1$ then\n\n$$\nA = \\begin{pmatrix} 1 \\\\ 2 \\end{pmatrix} \\\\\n\\beta\n$$\n";
        assert_eq!(found(md, "α", 80), ["α"]);
        assert_eq!(found(md, "alpha", 80), ["[α ≤ 1]"]);
        // the matrix's line: both of its rows
        assert_eq!(found(md, "begin", 80), ["[A = ⎛1⎞]|[⎝2⎠]"]);
        assert_eq!(found(md, "beta", 80), ["[β]"]);
        // TeX ada doesn't read is code, searched as written
        assert_eq!(found("a $\\RR$ b\n", "RR", 80), ["RR"]);
    }

    #[test]
    fn units_do_not_join() {
        let md = "| a | b |\n|---|---|\n| foo | bar |\n\nfoo\n\nbar\n";
        assert!(found(md, "foo bar", 80).is_empty());
        assert!(found(md, "foo.bar", 80).is_empty());
    }

    #[test]
    fn code_lines_and_cells() {
        let md =
            "```rust\nlet\tx = 1;\nlet y = 2;\n```\n\n| k | v |\n|---|---|\n| x | **y** = 2 |\n";
        assert_eq!(found(md, "y = 2", 80), ["y = 2", "y = 2"]);
        assert_eq!(found(md, "let +x", 80), ["let x"], "tabs are expanded");
    }

    #[test]
    fn record_keys_match_on_every_card() {
        let md = "| key | v |\n|---|---|\n| 1 | a |\n| 2 | b |\n";
        let p = LayoutParams {
            table_mode: TableMode::Records,
            ..params(80)
        };
        assert_eq!(found_with(md, "key", p), ["key|key"]);
    }

    #[test]
    fn inline_images_and_footnotes() {
        let md = "a ![small icon](i.png) b[^1]\n\n[^1]: the note\n";
        assert_eq!(found(md, "icon", 80), ["icon"]);
        assert!(
            found(md, "\\[1\\]", 80).is_empty(),
            "footnote numbers are decoration"
        );
        assert_eq!(found(md, "note", 80), ["note"]);
    }

    #[test]
    fn diagram_labels_match_in_the_drawing() {
        let md = "```mermaid\nsequenceDiagram\n    participant A as Alice\n    A ->> B: pay the bill\n    Note right of B: a bill note\n```\n";
        assert_eq!(found(md, "bill", 80), ["bill", "bill"]);
        assert_eq!(found(md, "Alice", 80), ["Alice"]);
        assert_eq!(
            found(md, "B", 80),
            ["B"],
            "the box, not the source's mentions"
        );
        assert!(
            found(md, "participant", 80).is_empty(),
            "keywords aren't drawn"
        );
        assert!(found(md, "->>", 80).is_empty());
        let md = "```mermaid\nflowchart LR\n    A[start here] -->|go on| B{done?}\n```\n";
        assert_eq!(found(md, "here|go|done", 80), ["here", "go", "done"]);
        let md = "```mermaid\ngantt\n    dateFormat YYYY-MM-DD\n    section Build\n    Parse it : 2026-01-01, 3d\n```\n";
        assert_eq!(found(md, "parse|build", 80), ["Build", "Parse"]);
        let md = "```mermaid\nstateDiagram-v2\n    [*] --> Idle\n    Idle --> Busy : work\n```\n";
        assert_eq!(found(md, "idle|busy|work", 80), ["Idle", "work", "Busy"]);
    }

    #[test]
    fn diagram_labels_match_across_wraps_and_in_their_notes() {
        let label = "a label long enough to wrap and then be cut short to fit the width";
        let md =
            format!("```mermaid\nsequenceDiagram\n    A ->> B: {label}\n    B ->> C: ok\n```\n");
        let got = found(&md, "enough to wrap", 40);
        assert!(
            got.iter().any(|g| g.contains('|')),
            "across the wrap: {got:?}"
        );
        // the cut part shows only in the note under the diagram
        assert_eq!(found(&md, "the width", 40), ["the width"]);
        let tabs = "```mermaid\nflowchart TD\n\tA[tabbed] --> B\n```\n";
        assert_eq!(found(tabs, "tabbed", 80), ["tabbed"]);
    }

    #[test]
    fn diagram_cells_know_their_window() {
        let theme = Theme::builtin();
        let doc = parse("> ```mermaid\n> flowchart LR\n>     A[one] --> B[two]\n> ```\n");
        let map = SearchMap::build(&doc);
        let matches = map.find(&compile("two").unwrap());
        let layout = crate::layout::layout(&doc, &theme.glyphs, params(80));
        let proj = Projection::new(&map, &matches, &layout);
        let c = &proj.cells[0];
        let RowKind::Diagram { x, .. } = layout.row(c.row).kind else {
            panic!("not a diagram row");
        };
        assert!(x > 0, "inside the quote");
        let window = c.window.map(WindowCol::get);
        assert_eq!(window, Some(x), "code wraps, but a diagram doesn't");
    }

    #[test]
    fn nowrap_code_cells_know_their_window() {
        let theme = Theme::builtin();
        let doc = parse("```\nabc def\n```\n");
        let map = SearchMap::build(&doc);
        let matches = map.find(&compile("def").unwrap());
        let p = LayoutParams {
            code_wrap: false,
            ..params(40)
        };
        let layout = crate::layout::layout(&doc, &theme.glyphs, p);
        let proj = Projection::new(&map, &matches, &layout);
        let c = &proj.cells[0];
        let w = c.window.expect("a window");
        assert_eq!(c.cols.start - u32::from(w.get()), 4);
    }
}
