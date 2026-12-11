//! Search (ADR-12, architecture §6). A regex runs over markup-free text built from the IR, so it
//! never has to account for `**`, backticks or decorations. Link destinations, aliased wiki
//! targets and image sources are searched too, as *hidden* units owned by a visible link, and
//! typeset math's TeX as units *behind* the math it shows as (OBS-003).
//!
//! The text depends only on the Doc. Matches are projected onto rows and columns per layout, so
//! they survive resize and table-mode changes.

use std::ops::Range;

use regex::{Regex, RegexBuilder};
use unicode_width::UnicodeWidthStr;

use crate::doc::{
    Block, BlockKind, CodeBlock, Doc, Inlines, LinkId, LinkKind, RunKind, UnitId, code_lines,
};
use crate::geom;
use crate::layout::{self, Layout, RowKind, expand_tabs, wrap};
use crate::theme::Glyphs;

/// Matches past this many are dropped: a pattern like `.` shouldn't stall the UI.
pub const MAX_MATCHES: usize = 100_000;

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
/// [`UnitId`], then the hidden ones.
#[derive(Debug, Default)]
pub struct SearchMap {
    pub text: String,
    pub units: Vec<Unit>,
}

impl SearchMap {
    pub fn build(doc: &Doc, glyphs: &Glyphs) -> Self {
        let mut texts = Texts {
            units: vec![String::new(); doc.unit_count as usize],
            math: Vec::new(),
        };
        let footnotes = doc.footnotes.iter().map(|f| &f.blocks[..]);
        for blocks in std::iter::once(&doc.blocks[..]).chain(footnotes) {
            collect(blocks, doc, glyphs, &mut texts);
        }
        // sized up front, for at most every unit below: grown by doubling, each step left the last
        // copy in glibc's heap as a hole (O-035)
        let math = |(_, id, _): &(UnitId, u32, Range<u32>)| {
            doc.math
                .get(*id as usize)
                .map_or(0, |t| t.of(&doc.text).len() + 1)
        };
        let len = (texts.units.iter().map(|t| t.len() + 1).sum::<usize>())
            + texts.math.iter().map(math).sum::<usize>()
            + doc.links.iter().map(|l| l.dest.len() + 1).sum::<usize>();
        let mut map = SearchMap {
            text: String::with_capacity(len),
            units: Vec::with_capacity(texts.units.len() + texts.math.len() + doc.links.len()),
        };
        for text in &texts.units {
            map.push(text, UnitKind::Visible);
        }
        for (unit, id, range) in texts.math {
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
        for (id, link) in doc.links.iter().enumerate() {
            let hidden = match link.kind {
                LinkKind::Inline | LinkKind::Reference | LinkKind::Image => true,
                LinkKind::Wiki { aliased } => aliased,
                // a diff's path or hunk is the text it's on (FEAT-029, FEAT-030)
                LinkKind::Autolink | LinkKind::Email | LinkKind::Footnote(_) | LinkKind::Path => {
                    false
                }
            };
            if hidden && !link.dest.is_empty() {
                let owner = id as LinkId;
                map.push(&wrap::clean(&link.dest), UnitKind::Hidden { owner });
            }
        }
        map
    }

    fn push(&mut self, text: &str, kind: UnitKind) {
        if !self.units.is_empty() {
            self.text.push('\n');
        }
        let start = self.text.len() as u32;
        self.text.push_str(text);
        self.units.push(Unit {
            start,
            end: self.text.len() as u32,
            kind,
        });
    }

    pub fn unit_text(&self, unit: UnitId) -> &str {
        self.units
            .get(unit as usize)
            .map_or("", |u| &self.text[u.start as usize..u.end as usize])
    }

    /// Every non-empty match of `re`, in text order, clipped to the unit it starts in.
    pub fn find(&self, re: &Regex) -> Vec<Match> {
        let mut out = Vec::new();
        for m in re.find_iter(&self.text) {
            if m.is_empty() {
                continue;
            }
            let (start, end) = (m.start() as u32, m.end() as u32);
            let i = self.units.partition_point(|u| u.start <= start);
            let Some(unit) = i.checked_sub(1).and_then(|i| self.units.get(i)) else {
                continue;
            };
            let end = end.min(unit.end);
            if start >= end {
                continue;
            }
            out.push(Match {
                unit: (i - 1) as UnitId,
                start: start - unit.start,
                end: end - unit.start,
            });
            if out.len() >= MAX_MATCHES {
                break;
            }
        }
        out
    }
}

/// The texts [`collect`] gathers: each visible unit's, and where typeset math is in them.
struct Texts {
    units: Vec<String>,
    /// The unit of each run of math, its [`crate::doc::MathId`], and its bytes in the unit.
    math: Vec<(UnitId, u32, Range<u32>)>,
}

fn collect(blocks: &[Block], doc: &Doc, glyphs: &Glyphs, texts: &mut Texts) {
    fn put(texts: &mut Texts, unit: UnitId, text: String) {
        if let Some(slot) = texts.units.get_mut(unit as usize) {
            *slot = text;
        }
    }
    // runs' text, and where their math is
    fn put_runs(texts: &mut Texts, inlines: &Inlines, doc: &Doc, glyphs: &Glyphs) {
        let runs = doc.runs(inlines);
        if !runs.iter().any(|r| matches!(r.kind(), RunKind::Math(_))) {
            return put(texts, inlines.unit, wrap::unit_text(runs, doc, glyphs));
        }
        let (text, math) = wrap::unit_text_math(runs, doc, glyphs);
        let unit = inlines.unit;
        texts
            .math
            .extend(math.into_iter().map(|(id, r)| (unit, id, r)));
        put(texts, unit, text);
    }
    for block in blocks {
        match &block.kind {
            BlockKind::Heading { inlines, .. }
            | BlockKind::Paragraph(inlines)
            | BlockKind::Math(inlines) => put_runs(texts, inlines, doc, glyphs),
            BlockKind::Table(t) => {
                // the header's cells, then each row's
                for cell in &t.cells {
                    put_runs(texts, cell, doc, glyphs);
                }
            }
            BlockKind::Code(code) => code_units(code, &mut texts.units),
            BlockKind::Image { alt, unit, .. } => {
                put(texts, *unit, wrap::clean(layout::image_alt(alt)));
            }
            BlockKind::List(list) => {
                for item in &list.items {
                    collect(&item.blocks, doc, glyphs, texts);
                }
            }
            BlockKind::Quote { callout, blocks } => {
                if let Some(c) = callout {
                    put_runs(texts, &c.title, doc, glyphs);
                }
                collect(blocks, doc, glyphs, texts);
            }
            BlockKind::Embed(e) => {
                put_runs(texts, &e.title, doc, glyphs);
                collect(&e.blocks, doc, glyphs, texts);
            }
            BlockKind::Properties(p) => {
                for row in &p.rows {
                    put_runs(texts, &row.value, doc, glyphs);
                }
                code_units(&p.source, &mut texts.units);
            }
            BlockKind::Rule | BlockKind::Html(_) | BlockKind::FootnoteDefs => {}
        }
    }
}

/// A code block's lines, a unit each.
fn code_units(code: &CodeBlock, texts: &mut [String]) {
    for (n, line) in code_lines(&code.text).enumerate() {
        if let Some(slot) = texts.get_mut((code.first_unit + n as UnitId) as usize) {
            *slot = expand_tabs(line).into_owned();
        }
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

/// Compile a user pattern. Smart-case: case-insensitive unless the pattern has an uppercase
/// letter; `\c` forces insensitive and `\C` sensitive.
pub fn compile(pattern: &str) -> Result<Regex, String> {
    let mut clean = String::with_capacity(pattern.len());
    let mut force = None;
    let mut chars = pattern.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            clean.push(c);
            continue;
        }
        match chars.next() {
            Some('c') => force = Some(true),
            Some('C') => force = Some(false),
            Some(n) => {
                clean.push('\\');
                clean.push(n);
            }
            None => clean.push('\\'),
        }
    }
    let insensitive = force.unwrap_or_else(|| !has_uppercase(&clean));
    RegexBuilder::new(&clean)
        .case_insensitive(insensitive)
        .size_limit(1 << 23)
        .build()
        .map_err(|e| match e {
            regex::Error::Syntax(s) => s.lines().last().unwrap_or_default().trim().to_owned(),
            other => other.to_string(),
        })
}

/// Uppercase letters outside escapes: `\S` or `\W` don't make a pattern case-sensitive.
fn has_uppercase(pattern: &str) -> bool {
    let mut escaped = false;
    for c in pattern.chars() {
        if escaped {
            escaped = false;
        } else if c == '\\' {
            escaped = true;
        } else if c.is_uppercase() {
            return true;
        }
    }
    false
}

/// Cells a match covers on one row.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Cells {
    pub row: u32,
    pub cols: Range<u16>,
    /// The match, an index into the match list.
    pub at: u32,
    /// Painted on the owner of a hidden match.
    pub hidden: bool,
    /// In no-wrap code and diagrams: where the block's window starts, for paint to shift by
    /// the offset.
    pub window: Option<u16>,
}

/// Matches projected onto one layout.
#[derive(Debug, Default)]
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
        // Segments by unit, then by where they start in it. `reach[k]` is the furthest any
        // segment of `by_unit[..=k]` in the same unit ends, so a match finds its first segment by
        // binary search even where segments overlap (a diagram's label drawn twice). A scan of
        // the unit's every segment for every match was quadratic: a paragraph has a segment a
        // row (fuzz round 10: 1.6 KB at one column took 3.1 s).
        // Sorted as (unit, start) packed in one key beside the segment's index, so neither the
        // sort nor the searches look a segment up. Only the segments of units a match is in:
        // sorting all of them was half of a warm search on a 2 MB note (SRCH-003).
        let key = |unit: UnitId, at: u32| (u64::from(unit) << 32) | u64::from(at);
        let mut wanted = vec![0u64; map.units.len().div_ceil(64)];
        let mut hidden_matches = false;
        for m in matches {
            let unit = match map.units.get(m.unit as usize).map(|u| u.kind) {
                Some(UnitKind::Visible) => m.unit,
                Some(UnitKind::Behind { unit, .. }) => unit,
                Some(UnitKind::Hidden { .. }) => {
                    hidden_matches = true;
                    continue;
                }
                None => continue,
            };
            if let Some(w) = wanted.get_mut(unit as usize / 64) {
                *w |= 1 << (unit % 64);
            }
        }
        let is_wanted = |unit: UnitId| {
            (wanted.get(unit as usize / 64)).is_some_and(|w| w & (1 << (unit % 64)) != 0)
        };
        let mut by_unit: Vec<(u64, u32)> = (layout.search.iter().enumerate())
            .filter(|(_, s)| is_wanted(s.unit))
            .map(|(i, s)| (key(s.unit, s.start), i as u32))
            .collect();
        by_unit.sort_unstable();
        let mut reach: Vec<u32> = Vec::with_capacity(by_unit.len());
        for (k, &(at, i)) in by_unit.iter().enumerate() {
            let end = layout.search[i as usize].end;
            let same = k > 0 && by_unit[k - 1].0 >> 32 == at >> 32;
            reach.push(if same { reach[k - 1].max(end) } else { end });
        }
        // the link hits by link, for matches in links' hidden text, when there are any
        let mut by_link: Vec<u32> = Vec::new();
        if hidden_matches {
            by_link.extend(0..layout.hits.len() as u32);
            by_link.sort_by_key(|&i| layout.hits[i as usize].link);
        }
        let nowrap = !layout.params.code_wrap;

        let mut cells = Vec::new();
        // (segment, byte, columns from the segment's start to the byte)
        let mut measured = (u32::MAX, 0, 0);
        // the row of the last segment a match was on, where the next one's row is looked for from
        let mut near = 0;
        for (at, m) in matches.iter().enumerate() {
            let at = at as u32;
            match map.units.get(m.unit as usize).map(|u| u.kind) {
                Some(kind @ (UnitKind::Visible | UnitKind::Behind { .. })) => {
                    // a match in TeX shows on the whole of the math it typesets as
                    let (m, hidden) = match kind {
                        UnitKind::Behind { unit, start, end } => (Match { unit, start, end }, true),
                        _ => (*m, false),
                    };
                    let text = map.unit_text(m.unit);
                    // the unit's segments that start before the match ends, from the first
                    // whose reach passes its start
                    let first = by_unit.partition_point(|&(k, _)| k < key(m.unit, 0));
                    let end = by_unit.partition_point(|&(k, _)| k < key(m.unit, m.end));
                    let from = first + reach[first..end].partition_point(|&r| r <= m.start);
                    for &(_, i) in &by_unit[from..end] {
                        let seg = layout.search[i as usize];
                        let (mut a, mut b) = (m.start.max(seg.start), m.end.min(seg.end));
                        if hidden {
                            // the math as it shows, not the padding that aligns its rows
                            (a, b) = unpadded(text, a, b);
                        }
                        if a >= b {
                            continue;
                        }
                        // columns from the segment's start, carried on from the last match
                        // measured in it: a no-wrap line of n matches is measured once, not n
                        // times (70k matches on a line took 3 s a frame, F-012)
                        let mut width = |to: u32| {
                            let (from, cols) = match measured {
                                (s, from, cols) if s == i && from <= to => (from, cols),
                                _ => (seg.start, 0),
                            };
                            let cols =
                                cols + text.get(from as usize..to as usize).map_or(0, str::width);
                            measured = (i, to, cols);
                            geom::cells(cols)
                        };
                        let row = layout.seg_row_from(i as usize, near);
                        near = row;
                        let window = match layout.rows[row as usize].kind {
                            RowKind::Code { .. } if nowrap => Some(seg.col),
                            // a diagram scrolls sideways whether code wraps or not
                            RowKind::Diagram { x, .. } => Some(x),
                            _ => None,
                        };
                        cells.push(Cells {
                            row,
                            cols: seg.col.saturating_add(width(a))
                                ..seg.col.saturating_add(width(b)),
                            at,
                            hidden,
                            window,
                        });
                    }
                }
                Some(UnitKind::Hidden { owner }) => {
                    let first = by_link.partition_point(|&i| layout.hits[i as usize].link < owner);
                    for &i in &by_link[first..] {
                        let hit = &layout.hits[i as usize];
                        if hit.link != owner {
                            break;
                        }
                        cells.push(Cells {
                            row: hit.row,
                            cols: hit.cols.clone(),
                            at,
                            hidden: true,
                            window: None,
                        });
                    }
                }
                None => {}
            }
        }
        cells.sort_by_key(|c| (c.row, c.cols.start));
        // One stretch per row, covering decoration inside the match, such as inline code padding.
        cells.dedup_by(|next, prev| {
            let same = (prev.at, prev.row, prev.hidden) == (next.at, next.row, next.hidden);
            if same {
                prev.cols.end = prev.cols.end.max(next.cols.end);
            }
            same
        });

        let (mut order, mut first) = (Vec::new(), Vec::new());
        let mut rank = vec![None; matches.len()];
        for (k, c) in cells.iter().enumerate() {
            if let Some(slot) = rank.get_mut(c.at as usize)
                && slot.is_none()
            {
                *slot = Some(order.len() as u32);
                order.push(c.at);
                first.push(k as u32);
            }
        }
        Self {
            cells,
            order,
            first,
            rank,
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

    /// The cells on rows `rows`.
    pub fn on_rows(&self, rows: Range<u32>) -> &[Cells] {
        let a = self.cells.partition_point(|c| c.row < rows.start);
        let b = self.cells.partition_point(|c| c.row < rows.end);
        &self.cells[a..b]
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
        let map = SearchMap::build(&doc, &theme.glyphs);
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

    fn cells_text(row: &str, cols: Range<u16>) -> String {
        let mut col = 0;
        let mut out = String::new();
        for c in row.chars() {
            let w = unicode_width::UnicodeWidthChar::width(c).unwrap_or(0) as u16;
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
            re.find(text).map(|m| m.as_str().to_owned())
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
        for path in paths {
            let doc = parse(&std::fs::read_to_string(&path).unwrap());
            let map = SearchMap::build(&doc, &theme.glyphs);
            for pattern in ["[a-z]+", "e", "a.*b", r"\w+ \w+"] {
                let matches = map.find(&compile(pattern).unwrap());
                for width in [1, 24, 80] {
                    let layout = crate::layout::layout(&doc, &theme.glyphs, params(width));
                    let mut scanned = Vec::new();
                    for (at, m) in matches.iter().enumerate() {
                        if map.units[m.unit as usize].kind != UnitKind::Visible {
                            continue;
                        }
                        for (i, seg) in layout.search.iter().enumerate() {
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
        let map = SearchMap::build(&doc, &theme.glyphs);
        let matches = map.find(&compile("two").unwrap());
        let layout = crate::layout::layout(&doc, &theme.glyphs, params(80));
        let proj = Projection::new(&map, &matches, &layout);
        let c = &proj.cells[0];
        let RowKind::Diagram { x, .. } = layout.rows[c.row as usize].kind else {
            panic!("not a diagram row");
        };
        assert!(x > 0, "inside the quote");
        assert_eq!(c.window, Some(x), "code wraps, but a diagram doesn't");
    }

    #[test]
    fn nowrap_code_cells_know_their_window() {
        let theme = Theme::builtin();
        let doc = parse("```\nabc def\n```\n");
        let map = SearchMap::build(&doc, &theme.glyphs);
        let matches = map.find(&compile("def").unwrap());
        let p = LayoutParams {
            code_wrap: false,
            ..params(40)
        };
        let layout = crate::layout::layout(&doc, &theme.glyphs, p);
        let proj = Projection::new(&map, &matches, &layout);
        let c = &proj.cells[0];
        let w = c.window.expect("a window");
        assert_eq!(c.cols.start - w, 4);
    }
}
