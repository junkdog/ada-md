//! A layout kept across a reload that parsed only what changed (RLD-004): the rows of the blocks
//! replaced are cut out, the new blocks laid out alone and put in their place, and everything after
//! them that names a row, a span, a byte of the text, a search segment, an image slot or one of the
//! IR's ids is moved as what it names moved. A top-level block's rows depend only on the block, the
//! params, the measure and the glyphs, so the rows kept are those a whole layout would lay out.
//!
//! [`splice`] is held to a whole layout by the `reparse` fuzz target and `doc::reparse`'s tests;
//! architecture §3, "Spliced on a reload".

use std::ops::Range;
use std::sync::OnceLock;

use super::{
    Builder, Layout, Measure, NO_LINK, RowKind, block_bytes, gap_before, lay_out_blocks,
    number_width,
};
use crate::doc::{Doc, LineRange, Spliced};
use crate::theme::Glyphs;

/// New blocks of more source than this are left to a whole layout, which goes on threads or draws
/// its first frame before the rest (LAY-014, LAY-015).
const MOST: usize = 64 << 10;

impl Measure {
    /// Take the tables' measurements from `old`, the measure of the document this one was reparsed
    /// from, for the tables `s` kept. Its image sizes and sorted tables aren't taken.
    pub fn keep_tables(&mut self, old: &mut Measure, s: &Spliced) {
        let mut tables = std::mem::take(&mut old.tables);
        let (from, to) = (s.from.tables, s.to.tables);
        let new = to.wrapping_add(s.after.tables) - from;
        tables.splice(
            from as usize..to as usize,
            (0..new).map(|_| OnceLock::new()),
        );
        debug_assert_eq!(tables.len(), self.tables.len());
        self.tables = tables;
    }
}

/// Items `old` of a list replaced by `new` others.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Cut {
    pub old: Range<u32>,
    pub new: u32,
}

impl Cut {
    /// How far what follows moves, wrapping.
    pub fn by(&self) -> u32 {
        self.new.wrapping_sub(self.old.len() as u32)
    }
}

/// Make `layout`, of a document before the reparse `s` made it `doc`, the layout [`super::relayout`]
/// would make of `doc`, by laying out only the new blocks, and answer with the rows replaced. `None`,
/// and nothing changes, where that can't be done or isn't worth it: a layout laid out head first with
/// its rest to come, or one made for print; line numbers that take another column; or over 64 KiB of
/// new blocks to lay out. `measure` is `doc`'s, and must say of the blocks kept what it did when
/// `layout` was made: the same images' sizes, sorted tables and glyphs.
pub fn splice(
    layout: &mut Layout,
    doc: &Doc,
    measure: &Measure,
    glyphs: &Glyphs,
    s: &Spliced,
) -> Option<Cut> {
    let (from, to) = (s.blocks.start, s.blocks.end);
    let end = from + s.new;
    let bytes = block_bytes(doc, from..end);
    if layout.is_partial()
        || layout.row_segs.len() != layout.rows.len() + 1
        || layout.block_rows.len() + s.new != doc.blocks.len() + (to - from)
        || number_width(doc.line_count(), layout.params) != layout.numbers
        || bytes > MOST
    {
        return None;
    }

    // the new blocks' rows, and the blank one before the block after them, which may come or go
    // with them
    let columns = (layout.params, layout.numbers, layout.margin);
    let mut piece = Layout::piece(columns, doc, bytes, true, None);
    // block 1's blank row depends on whether block 0 took rows
    let seeded = usize::from(from == 1);
    (piece.block_rows).extend_from_slice(&layout.block_rows[..seeded]);
    let mut b = Builder::new(doc, measure, glyphs, piece, true);
    lay_out_blocks(&mut b, from, end, None);
    if end < doc.blocks.len() && gap_before(&b, end) {
        b.blank_row();
    }
    b.out.end_segs();
    let piece = b.out;

    // the rows they replace, with the same blank one, and the spans, text and segments on them
    let first = match from {
        0 => 0,
        _ => layout.block_rows[from - 1].end as usize,
    };
    let last = (layout.block_rows.get(to)).map_or(layout.rows.len(), |r| r.start as usize);
    let rows = first..last;
    let replaced = Cut {
        old: first as u32..last as u32,
        new: piece.rows.len() as u32,
    };
    let span_at =
        |r: usize| (layout.rows.get(r)).map_or(layout.spans.len(), |r| r.first_span as usize);
    let spans = span_at(rows.start)..span_at(rows.end);
    let byte_at = |i: usize| (layout.spans.get(i)).map_or(layout.text.len(), |s| s.start as usize);
    let text = byte_at(spans.start)..byte_at(spans.end);
    let segs = layout.row_segs[rows.start] as usize..layout.row_segs[rows.end] as usize;

    // how far what follows moves, wrapping: the rows' own, and the IR's ids from `to` on
    let moved = |new: usize, old: &Range<usize>| (new as u32).wrapping_sub(old.len() as u32);
    let d_rows = moved(piece.rows.len(), &rows);
    let d_spans = moved(piece.spans.len(), &spans);
    let d_text = moved(piece.text.len(), &text);
    let d_segs = moved(piece.search.len(), &segs);
    let (ids, by) = (s.to, s.after);
    let past = |n: u32, end: u32, by: u32| if n >= end { n.wrapping_add(by) } else { n };
    let lines = |src: LineRange| LineRange {
        start: past(src.start, ids.lines, by.lines),
        end: past(src.end, ids.lines, by.lines),
    };
    let below = |r: &Range<u32>| r.start.wrapping_add(d_rows)..r.end.wrapping_add(d_rows);
    // where the piece goes
    let (at_row, at_span) = (rows.start as u32, spans.start as u32);
    let (at_text, at_seg) = (text.start as u32, segs.start as u32);
    let into = |r: &Range<u32>| r.start + at_row..r.end + at_row;

    reserve(&mut layout.text, piece.text.len(), &text);
    layout.text.replace_range(text, &piece.text);
    layout.spans_end = layout.text.len() as u32;

    let at = spans.start + piece.spans.len();
    put(
        &mut layout.spans,
        spans,
        piece.spans.iter().map(|s| super::Span {
            start: s.start + at_text,
            ..*s
        }),
    );
    if d_text != 0 || by.links != 0 {
        for s in &mut layout.spans[at..] {
            s.start = s.start.wrapping_add(d_text);
            if s.link != NO_LINK {
                s.link = past(s.link, ids.links, by.links);
            }
        }
    }

    // what each list in row order holds on the rows replaced, sought before the rows move
    let cut = |row_of: &dyn Fn(usize) -> u32, len: usize| {
        let at = |row: usize| {
            let (mut lo, mut hi) = (0, len);
            while lo < hi {
                let mid = (lo + hi) / 2;
                match (row_of(mid) as usize) < row {
                    true => lo = mid + 1,
                    false => hi = mid,
                }
            }
            lo
        };
        at(rows.start)..at(rows.end)
    };

    let old_slots = cut(&|i| layout.images[i].row, layout.images.len());
    let (at_slot, d_slots) = (
        old_slots.start as u32,
        moved(piece.images.len(), &old_slots),
    );
    let at = old_slots.start + piece.images.len();
    put(
        &mut layout.images,
        old_slots,
        piece.images.iter().map(|i| super::ImageSlot {
            row: i.row + at_row,
            ..*i
        }),
    );
    for i in &mut layout.images[at..] {
        i.row = i.row.wrapping_add(d_rows);
        i.link = past(i.link, ids.links, by.links);
    }

    let old_hits = cut(&|i| layout.hits[i].row, layout.hits.len());
    let at = old_hits.start + piece.hits.len();
    put_each(
        &mut layout.hits,
        old_hits,
        piece.hits.iter().map(|h| super::Hit {
            row: h.row + at_row,
            ..h.clone()
        }),
    );
    for h in &mut layout.hits[at..] {
        h.row = h.row.wrapping_add(d_rows);
        h.link = past(h.link, ids.links, by.links);
    }

    // headings and tables by id: one that takes no rows (a table with only a header, as records)
    // stands on the row after it, which may be the rows' first or the one past them. Those after
    // the rows are past `to`, but for footnotes' defined before them
    let tail = to < layout.block_rows.len();
    let held = |of: &dyn Fn(usize) -> (u32, u32), len: usize, ids: Range<u32>| {
        let start = (0..len).find(|&i| {
            let (id, row) = of(i);
            id >= ids.start || (tail && row as usize >= rows.end)
        });
        let start = start.unwrap_or(len);
        let end = (start..len).find(|&i| !ids.contains(&of(i).0));
        start..end.unwrap_or(len)
    };

    let old_headings = held(
        &|i| (layout.headings[i].anchor, layout.headings[i].row),
        layout.headings.len(),
        s.from.anchors..ids.anchors,
    );
    let at = old_headings.start + piece.headings.len();
    put(
        &mut layout.headings,
        old_headings,
        piece.headings.iter().map(|h| super::HeadingRow {
            row: h.row + at_row,
            ..*h
        }),
    );
    for h in &mut layout.headings[at..] {
        h.row = h.row.wrapping_add(d_rows);
        h.anchor = past(h.anchor, ids.anchors, by.anchors);
    }

    let old_grids = cut(&|i| layout.grids[i].header.start, layout.grids.len());
    let at = old_grids.start + piece.grids.len();
    put_each(
        &mut layout.grids,
        old_grids,
        piece.grids.iter().map(|g| super::GridRows {
            header: into(&g.header),
            end: g.end + at_row,
        }),
    );
    for g in &mut layout.grids[at..] {
        g.header = below(&g.header);
        g.end = g.end.wrapping_add(d_rows);
    }

    let old_tables = held(
        &|i| (layout.tables[i].table, layout.tables[i].rows.start),
        layout.tables.len(),
        s.from.tables..ids.tables,
    );
    let at = old_tables.start + piece.tables.len();
    put_each(
        &mut layout.tables,
        old_tables,
        piece.tables.iter().map(|t| super::TableRows {
            table: t.table,
            rows: into(&t.rows),
        }),
    );
    for t in &mut layout.tables[at..] {
        t.table = past(t.table, ids.tables, by.tables);
        t.rows = below(&t.rows);
    }

    // a footnote defined before the new blocks shows after them all, so an anchor's row decides,
    // not its id; with none after them, none moves, though one that takes no rows may stand past
    // the last row
    if tail && d_rows != 0 {
        for r in &mut layout.anchor_rows {
            if *r != u32::MAX && *r as usize >= rows.end {
                *r = r.wrapping_add(d_rows);
            }
        }
    }
    let new_ids = |from: u32, to: u32, by: u32| from as usize..to.wrapping_add(by) as usize;
    let anchors = &piece.anchor_rows[new_ids(s.from.anchors, ids.anchors, by.anchors)];
    put(
        &mut layout.anchor_rows,
        s.from.anchors as usize..ids.anchors as usize,
        anchors.iter().map(|&r| match r {
            u32::MAX => r,
            r => r + at_row,
        }),
    );
    put(
        &mut layout.code,
        s.from.codes as usize..ids.codes as usize,
        (piece.code[new_ids(s.from.codes, ids.codes, by.codes)].iter()).copied(),
    );

    let at = segs.start + piece.search.len();
    put(&mut layout.search, segs, piece.search.iter().copied());
    if by.units != 0 {
        for s in &mut layout.search[at..] {
            s.unit = past(s.unit, ids.units, by.units);
        }
    }
    let at = rows.start + piece.rows.len();
    let starts = &piece.row_segs[..piece.rows.len()];
    put(
        &mut layout.row_segs,
        rows.clone(),
        starts.iter().map(|&s| s + at_seg),
    );
    if d_segs != 0 {
        for s in &mut layout.row_segs[at..] {
            *s = s.wrapping_add(d_segs);
        }
    }

    put(
        &mut layout.rows,
        rows,
        piece.rows.iter().map(|r| super::Row {
            first_span: r.first_span + at_span,
            kind: match r.kind {
                RowKind::Image { slot } => RowKind::Image {
                    slot: slot + at_slot,
                },
                kind => kind,
            },
            ..*r
        }),
    );
    if d_spans != 0 || d_slots != 0 || by.lines != 0 || by.codes != 0 {
        for r in &mut layout.rows[at..] {
            r.first_span = r.first_span.wrapping_add(d_spans);
            r.src = lines(r.src);
            match &mut r.kind {
                RowKind::Image { slot } => *slot = slot.wrapping_add(d_slots),
                RowKind::Code { block, .. } | RowKind::Diagram { block, .. } => {
                    *block = past(*block, ids.codes, by.codes);
                }
                _ => {}
            }
        }
    }
    let at = end;
    put_each(
        &mut layout.block_rows,
        from..to,
        piece.block_rows[seeded..].iter().map(into),
    );
    for r in &mut layout.block_rows[at..] {
        *r = below(r);
    }
    Some(replaced)
}

/// `v`'s items `old` replaced by `new`, what follows moved once. Where they don't fit, `v` takes
/// the room they need and a sixteenth more: grown by doubling, a note that grows a line a reload
/// would in time hold twice its layout (MEM-020). Not `Vec::splice`, which took 2.5 KB of code
/// for each of the lists.
pub(crate) fn put<T: Copy>(
    v: &mut Vec<T>,
    old: Range<usize>,
    new: impl ExactSizeIterator<Item = T>,
) {
    place(v, old, new, |v, from, to| v.copy_within(from, to));
}

/// [`put`] for items that hold a range, which isn't `Copy`: the short lists.
fn put_each<T: Clone>(v: &mut Vec<T>, old: Range<usize>, new: impl ExactSizeIterator<Item = T>) {
    place(v, old, new, |v, from, to| match to > from.start {
        true => (0..from.len())
            .rev()
            .for_each(|i| v[to + i] = v[from.start + i].clone()),
        false => (0..from.len()).for_each(|i| v[to + i] = v[from.start + i].clone()),
    });
}

/// [`put`], the items of a range moved to start at an index by `shift`, which may overlap it.
fn place<T: Clone>(
    v: &mut Vec<T>,
    old: Range<usize>,
    new: impl ExactSizeIterator<Item = T>,
    shift: impl Fn(&mut [T], Range<usize>, usize),
) {
    let (was, end) = (v.len(), old.start + new.len());
    let len = was - old.len() + new.len();
    let mut new = new.peekable();
    if len > was
        && let Some(fill) = new.peek().cloned()
    {
        if len > v.capacity() {
            v.reserve_exact(len + len / 16 - was);
        }
        v.resize(len, fill);
    }
    if end != old.end {
        shift(v, old.end..was, end);
    }
    v.truncate(len);
    for (at, item) in v[old.start..end].iter_mut().zip(new) {
        *at = item;
    }
}

/// [`put`]'s room, for the text.
pub(crate) fn reserve(text: &mut String, new: usize, old: &Range<usize>) {
    let len = text.len() - old.len() + new;
    if len > text.capacity() {
        text.reserve_exact(len + len / 16 - text.len());
    }
}
