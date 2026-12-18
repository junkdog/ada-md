//! A reload that parses only what changed (RLD-004). A note's top-level blocks are independent
//! in its parse but for what names across them (reference definitions, footnotes, `%%`
//! comments, embeds, front matter), so the blocks around a change are parsed alone, from the
//! last block that ends a line clear of it to the first that starts past it, and spliced into the
//! IR in place of the old ones: the blocks after them, and every numbering they hold (text, runs,
//! links, anchors, math, tables, code, search units, source lines), moved by what the change
//! added or took.
//!
//! The slice parses as the note does at its first line: a top-level block starts there, decided
//! by lines before the change. Its last block, the first past the change, is parsed only to show
//! that a top-level block still starts where it did; it's dropped, and the old one kept, as the
//! text from there on reads as before. Where any of that can't be shown, or the note holds what
//! names across blocks near the change, nothing changes and the caller parses whole. So do a
//! footnote defined twice and a `\r` alone, which the `reparse` fuzz target found reading otherwise than a
//! whole parse.
//!
//! [`reparse`] is held to a whole parse by the `reparse` fuzz target and by tests over generated
//! notes and edits and over every note of the corpora (an ignored test); architecture §2,
//! "Reparsing".

use std::ops::Range;

use super::comments;
use super::embed::Offsets;
use super::flavor::Dialect;
use super::front;
use super::parse;
use super::slug::{Slugger, github};
use super::{AnchorKind, Block, BlockKind, Doc, Inlines, RunKind, TextRange};
use crate::text::Text;

/// `doc`, the IR of `old` read in `dialect`, made the IR of `new` by parsing only the blocks
/// around what changed, and where they went, for its layout to be spliced too
/// ([`crate::layout::splice`]); `None`, and `doc` as it was, where that can't be done, so `new` is
/// to be parsed whole. `doc` must be what [`super::parse_as`] made of `old` (not a note with
/// embeds).
pub fn reparse(doc: &mut Doc, old: &str, new: &Text, dialect: Dialect) -> Option<Spliced> {
    plan(doc, old, new, dialect).map(|patch| {
        doc.text.note = new.clone();
        apply(doc, patch)
    })
}

/// What a [`reparse`] replaced, and how far it moved what follows.
#[derive(Debug)]
pub struct Spliced {
    /// The old top-level blocks replaced, and how many took their place.
    pub(crate) blocks: Range<usize>,
    pub(crate) new: usize,
    /// The old document's numberings at the first block replaced, and past the last: what the
    /// blocks after them (and the footnotes) hold from `to` on moved by `after`, wrapping, and the
    /// new blocks' stand from `from` to `to` so moved. Lines from `to.lines` on moved too
    /// (`u32::MAX` where no block with lines follows).
    pub(crate) from: Offsets,
    pub(crate) to: Offsets,
    pub(crate) after: Offsets,
}

/// Whether `new`, read in `dialect`, may be [`reparse`]d from `old`, from the texts alone: what a
/// loader checks before it leaves the parse to the IR. The blocks around the change may still
/// stop it.
pub fn may_reparse(old: &str, new: &str, dialect: Dialect) -> bool {
    change(old, new, dialect).is_some() && !may_define(old)
}

/// What changed between two texts, in whole lines: bytes `start..old_end` of the old text are
/// `start..new_end` of the new, and the rest is the same.
struct Change {
    /// Where the first changed line starts, in both.
    start: usize,
    /// Where the first line after the change starts (or the text's end), in each.
    old_end: usize,
    new_end: usize,
    /// Where the note's markdown starts, past its front matter, in both.
    front: usize,
}

/// The change from `old` to `new`, unless a part of either that names across blocks rules out a
/// parse of the blocks around it: a `%%` comment in Obsidian's dialect, front matter changed or
/// an Excalidraw drawing; or a `\r` alone. A reference definition anywhere, a footnote defined
/// twice, and a footnote or a block id in the lines changed, are found with the blocks ([`plan`]).
fn change(old: &str, new: &str, dialect: Dialect) -> Option<Change> {
    if old == new {
        return None;
    }
    let obsidian = matches!(dialect, Dialect::Obsidian { .. });
    if obsidian && (comments::any(old) || comments::any(new)) {
        return None;
    }
    // a `\r` alone ends a line for the parser, not for the IR's lines, which the slice's
    // ends and a definition's place are found by
    if lone_cr(old) || lone_cr(new) {
        return None;
    }
    // where the markdown starts, as `parse::markdown` finds it
    let front = |text: &str| match front::read(text, true) {
        Some(f) if f.excalidraw => None,
        Some(f) if f.taken(obsidian) => Some(f.end),
        _ => Some(0),
    };
    let front = Some(front(old)?).filter(|&f| Some(f) == front(new))?;
    let (o, n) = (old.as_bytes(), new.as_bytes());
    let same = common_prefix(o, n);
    let tail = common_suffix(&o[same..], &n[same..]);
    let start = memchr::memrchr(b'\n', &o[..same]).map_or(0, |i| i + 1);
    let end = o.len() - tail;
    let old_end = memchr::memchr(b'\n', &o[end..]).map_or(o.len(), |i| end + i + 1);
    let new_end = old_end + n.len() - o.len();
    if start < front {
        return None;
    }
    Some(Change {
        start,
        old_end,
        new_end,
        front,
    })
}

/// Whether `text` holds a `\r` not before a `\n` (old Mac line ends; Windows' `\r\n` is a line
/// end as the IR's lines have it).
fn lone_cr(text: &str) -> bool {
    let bytes = text.as_bytes();
    memchr::memchr_iter(b'\r', bytes).any(|at| bytes.get(at + 1) != Some(&b'\n'))
}

/// How many leading bytes `a` and `b` share.
fn common_prefix(a: &[u8], b: &[u8]) -> usize {
    const STEP: usize = 4096;
    let len = a.len().min(b.len());
    let mut at = 0;
    while at + STEP <= len && a[at..at + STEP] == b[at..at + STEP] {
        at += STEP;
    }
    at + (a[at..len].iter().zip(&b[at..len]))
        .take_while(|(x, y)| x == y)
        .count()
}

/// How many trailing bytes `a` and `b` share.
fn common_suffix(a: &[u8], b: &[u8]) -> usize {
    const STEP: usize = 4096;
    let len = a.len().min(b.len());
    let (a, b) = (&a[a.len() - len..], &b[b.len() - len..]);
    let mut at = len;
    while at >= STEP && a[at - STEP..at] == b[at - STEP..at] {
        at -= STEP;
    }
    len - at
        + (a[..at].iter().rev().zip(b[..at].iter().rev()))
            .take_while(|(x, y)| x == y)
            .count()
}

/// Where in `text` a link reference definition, which links anywhere in the note may use, may
/// be: the start of each line holding a `]:` with only container markers before its `[` (not a
/// footnote's `[^`, nor a wiki link's `[[`: a label holds no bracket), or no `[` at all (a label
/// may span lines). Code's `a[i]: T` holds none.
fn definitions(text: &str) -> impl Iterator<Item = usize> {
    let bytes = text.as_bytes();
    memchr::memmem::find_iter(bytes, b"]:").filter_map(|at| {
        let line = memchr::memrchr(b'\n', &bytes[..at]).map_or(0, |i| i + 1);
        let head = &bytes[line..at];
        let may = match memchr::memchr(b'[', head) {
            None => true,
            Some(open) => {
                !matches!(head.get(open + 1), Some(b'^' | b'['))
                    && head[..open].iter().all(|c| {
                        matches!(c, b' ' | b'\t' | b'>' | b'-' | b'*' | b'+' | b'.' | b')')
                            || c.is_ascii_digit()
                    })
            }
        };
        may.then_some(line)
    })
}

/// Whether `text` may hold a link reference definition ([`definitions`]), from the text alone:
/// not on a line indented four columns, code at the top level (in a list item, a definition may
/// be, which the IR tells: [`defines`]).
fn may_define(text: &str) -> bool {
    let bytes = text.as_bytes();
    definitions(text).any(|line| {
        let indent = bytes[line..].iter().take_while(|&&c| c == b' ').count();
        indent < 4 && bytes.get(line + indent) != Some(&b'\t')
    })
}

/// Whether `text`, of which `doc` is the IR, may hold a link reference definition: one of
/// [`definitions`] not on a line of a block that is no container (code, HTML, a paragraph, a
/// table), where none can be.
fn defines(text: &str, doc: &Doc) -> bool {
    let starts = &doc.line_starts;
    definitions(text).any(|at| {
        let line = starts.partition_point(|&s| s as usize <= at) as u32;
        !in_leaf(&doc.blocks, line)
    })
}

/// Whether a footnote of `doc` is defined twice: the last definition's blocks are kept, the
/// earlier one's anchor stays among the anchors, which no block holds, and which [`firsts`] can't
/// place, as a link may still find it by its slug.
fn defined_twice(doc: &Doc) -> bool {
    (doc.anchors.iter().enumerate()).any(|(i, a)| match a.kind {
        AnchorKind::Footnote(f) => {
            doc.footnotes.get(f as usize).and_then(|n| n.anchor) != Some(i as u32)
        }
        _ => false,
    })
}

/// Whether `line` is one of a leaf block's among `blocks`, inside containers or not.
fn in_leaf(blocks: &[Block], line: u32) -> bool {
    // where the footnotes show, a block without lines, is last
    let own = blocks
        .iter()
        .rposition(|b| !b.src.is_none())
        .map_or(0, |i| i + 1);
    let blocks = &blocks[..own];
    let i = blocks.partition_point(|b| b.src.end < line);
    let Some(b) = blocks.get(i).filter(|b| b.src.start <= line) else {
        return false;
    };
    match &b.kind {
        BlockKind::List(list) => {
            (list.items.iter()).any(|item| item.src.contains(line) && in_leaf(&item.blocks, line))
        }
        BlockKind::Quote { blocks, .. } => in_leaf(blocks, line),
        BlockKind::Embed(_) | BlockKind::FootnoteDefs => false,
        _ => true,
    }
}

/// Whether `text` may hold a block id (OBS-009): a `^` that starts a line or follows a blank or a
/// quote's `>`. Math's `x^2` holds none.
fn may_name_block(text: &str) -> bool {
    let bytes = text.as_bytes();
    memchr::memchr_iter(b'^', bytes)
        .any(|at| at == 0 || matches!(bytes[at - 1], b'\n' | b' ' | b'\t' | b'>'))
}

/// How many lines start in `bytes`, one after each newline.
fn newlines(bytes: &[u8]) -> usize {
    memchr::memchr_iter(b'\n', bytes).count()
}

/// Each numbering's count in `doc`: where it stands past its last block.
fn counts(doc: &Doc) -> Offsets {
    Offsets {
        added: doc.text.added.len() as u32,
        bytes: doc.text.note.len() as u32,
        runs: doc.runs.len() as u32,
        links: doc.links.len() as u32,
        anchors: doc.anchors.len() as u32,
        footnotes: doc.footnotes.len() as u32,
        math: doc.math.len() as u32,
        tables: doc.table_count,
        codes: doc.code_count,
        units: doc.unit_count,
        notes: doc.embedded.len() as u32,
        lines: 0,
    }
}

/// Where each of `doc`'s numberings stands at its top-level block `blocks.start`, which starts
/// on `line`: the first of each that its blocks `blocks`, the footnotes defined from `line` on
/// and the block ids naming lines from there hold (each numbering runs in source order), else
/// `past`'s. In [`Offsets`]' shape, `lines` unused.
fn firsts(doc: &Doc, blocks: Range<usize>, line: u32, past: Offsets) -> Offsets {
    let mut f = Firsts(past);
    f.blocks(doc, &doc.blocks[blocks]);
    for note in doc.footnotes.iter().filter(|n| n.src.start >= line) {
        if let Some(a) = note.anchor {
            f.0.anchors = f.0.anchors.min(a);
        }
        f.blocks(doc, &note.blocks);
    }
    // a block id is an anchor no block holds (OBS-009)
    let id = (doc.anchors.iter())
        .position(|a| matches!(a.kind, AnchorKind::Block { lines, .. } if lines.start >= line));
    if let Some(i) = id {
        f.0.anchors = f.0.anchors.min(i as u32);
    }
    f.0
}

/// The least of each numbering found, [`firsts`]'.
struct Firsts(Offsets);

impl Firsts {
    fn text(&mut self, range: TextRange) {
        if range.is_added() {
            self.0.added = self.0.added.min(range.start & !TextRange::ADDED);
        }
    }

    fn inlines(&mut self, doc: &Doc, inlines: &Inlines) {
        self.0.runs = self.0.runs.min(inlines.runs.start);
        self.0.units = self.0.units.min(inlines.unit);
        for run in doc.runs(inlines) {
            self.text(run.text);
            if let Some(l) = run.link() {
                self.0.links = self.0.links.min(l);
            }
            match run.kind() {
                RunKind::Math(m) => {
                    self.0.math = self.0.math.min(m);
                    if let Some(tex) = doc.math.get(m as usize) {
                        self.text(*tex);
                    }
                }
                RunKind::InlineImage(l) | RunKind::Embed(l) => {
                    self.0.links = self.0.links.min(l);
                }
                RunKind::Text
                | RunKind::SoftBreak
                | RunKind::HardBreak
                | RunKind::FootnoteRef(_) => {}
            }
        }
    }

    fn blocks(&mut self, doc: &Doc, blocks: &[Block]) {
        for block in blocks {
            match &block.kind {
                BlockKind::Heading {
                    inlines, anchor, ..
                } => {
                    self.0.anchors = self.0.anchors.min(*anchor);
                    self.inlines(doc, inlines);
                }
                BlockKind::Paragraph(inlines) | BlockKind::Math(inlines) => {
                    self.inlines(doc, inlines);
                }
                BlockKind::List(list) => {
                    for item in &list.items {
                        self.blocks(doc, &item.blocks);
                    }
                }
                BlockKind::Quote { callout, blocks } => {
                    if let Some(c) = callout {
                        self.inlines(doc, &c.title);
                    }
                    self.blocks(doc, blocks);
                }
                BlockKind::Code(code) => {
                    self.0.codes = self.0.codes.min(code.id);
                    self.0.units = self.0.units.min(code.first_unit);
                }
                BlockKind::Table(table) => {
                    self.0.tables = self.0.tables.min(table.id);
                    for cell in &table.cells {
                        self.inlines(doc, cell);
                    }
                }
                BlockKind::Image { link, unit, .. } => {
                    self.0.links = self.0.links.min(*link);
                    self.0.units = self.0.units.min(*unit);
                }
                BlockKind::Properties(p) => {
                    for row in &p.rows {
                        self.inlines(doc, &row.value);
                    }
                    self.0.codes = self.0.codes.min(p.source.id);
                    self.0.units = self.0.units.min(p.source.first_unit);
                }
                BlockKind::Embed(e) => {
                    self.0.notes = self.0.notes.min(e.note);
                    self.inlines(doc, &e.title);
                    self.blocks(doc, &e.blocks);
                }
                BlockKind::Rule | BlockKind::Html(_) | BlockKind::FootnoteDefs => {}
            }
        }
    }
}

/// A change's blocks parsed, and where they go.
struct Patch {
    /// The new blocks' IR, numbered from 0, its lines from the slice's first.
    win: Doc,
    /// The old top-level blocks they replace.
    blocks: Range<usize>,
    /// The old document's numberings at the first of those blocks, and past the last.
    from: Offsets,
    to: Offsets,
    /// The slice's first line, in both texts.
    line: u32,
    /// The first line past the old blocks, in the old text and the new; 0 where they run to the
    /// end.
    old_next: u32,
    new_next: u32,
    /// Where the slice starts, in both texts.
    start: usize,
    /// How many bytes longer the new text is, wrapping.
    bytes: u32,
    /// Whether the headings changed, which may change the slugs of the ones after.
    reslug: bool,
}

/// The [`Patch`] that makes `doc`, the IR of `old`, that of `new`.
fn plan(doc: &Doc, old: &str, new: &str, dialect: Dialect) -> Option<Patch> {
    // a note that didn't parse (F-05), or one with embeds, is parsed whole
    let failed =
        matches!(doc.blocks.first(), Some(Block { kind: BlockKind::Code(c), .. }) if c.whole_file);
    if failed || !doc.embedded.is_empty() {
        return None;
    }
    let ch = change(old, new, dialect)?;
    if defines(old, doc) || defined_twice(doc) {
        return None;
    }
    let starts = &doc.line_starts;
    let line_at = |at: usize| starts.partition_point(|&s| s as usize <= at) as u32;
    // the first line changed, and the first past the change (none past the last line)
    let first = line_at(ch.start);
    let past = match ch.old_end < old.len() {
        true => line_at(ch.old_end),
        false => u32::MAX,
    };
    let lines_moved = newlines(&new.as_bytes()[ch.start..ch.new_end]) as i64
        - newlines(&old.as_bytes()[ch.start..ch.old_end]) as i64;
    let bytes_moved = new.len() as i64 - old.len() as i64;

    // the top-level blocks with lines: all but where the footnotes show, at the end
    let blocks = &doc.blocks;
    let own = (blocks.iter())
        .position(|b| b.src.is_none())
        .unwrap_or(blocks.len());
    if !(blocks[own..].iter()).all(|b| matches!(b.kind, BlockKind::FootnoteDefs)) {
        return None;
    }
    let props = matches!(
        blocks.first(),
        Some(Block {
            kind: BlockKind::Properties(_),
            ..
        })
    );
    let lowest = usize::from(props);
    // where a group of blocks parsed as one ends: a block and the pieces of its paragraph that
    // display math split off after it
    let group_end = |i: usize| {
        let more = blocks[i + 1..own].iter().zip(&blocks[i..own]);
        let more = more.take_while(|(b, prev)| !starts_alone(prev, b)).count();
        blocks[i + more].src.end
    };
    // the slice's first block: the last whose group ends before the change, and whose first line
    // and the next, which the parser may look at to start it, are clear of it too; else the
    // note's first
    let mut a = blocks[..own].partition_point(|b| b.src.end < first);
    while a > lowest
        && (blocks[a - 1].src.start + 1 >= first
            || (a - 1 > 0 && !starts_alone(&blocks[a - 2], &blocks[a - 1]))
            || group_end(a - 1) >= first)
    {
        a -= 1;
    }
    let a = a.checked_sub(1).filter(|&a| a >= lowest);
    // the first block past the change, which the slice holds only to show it still starts its
    // line; else none, and the slice runs to the end
    // not one that opens with a block id, which alone on its lines names the block before it
    // (OBS-009), or is text where that block has none to name
    let lone_id = |b: &Block| {
        let from = starts[b.src.start as usize - 1] as usize;
        old[from..].trim_start_matches([' ', '\t']).starts_with('^')
    };
    let mut c = blocks[..own].partition_point(|b| b.src.start < past);
    while c < own && ((c > 0 && !starts_alone(&blocks[c - 1], &blocks[c])) || lone_id(&blocks[c])) {
        c += 1;
    }
    let c = (c < own).then_some(c);
    let (line, start) = match a {
        Some(a) => {
            let line = blocks[a].src.start;
            (line, starts[line as usize - 1] as usize)
        }
        // counted: past a final newline, the line has no start in `line_starts`
        None => (newlines(&old.as_bytes()[..ch.front]) as u32 + 1, ch.front),
    };
    // a line of the old text past the change, in the new; where one past the change starts in
    // each text (past the last line, at the end)
    let shift = |line: u32| (i64::from(line) + lines_moved) as u32;
    let old_at = |line: u32| starts.get(line as usize - 1).map(|&s| s as usize);
    let new_at = |line: u32| old_at(line).map_or(new.len(), |s| (s as i64 + bytes_moved) as usize);
    let (old_next, new_next, old_end, slice_end) = match c {
        Some(c) => {
            let src = blocks[c].src;
            // all of it, and a line past its first, which the parser may look at to start it
            let last = src.end.max(src.start + 1);
            let old_end = old_at(src.start).unwrap_or(old.len());
            (src.start, shift(src.start), old_end, new_at(last + 1))
        }
        None => (0, 0, old.len(), new.len()),
    };
    // a footnote anywhere in the lines parsed or replaced, or a reference defined in the new
    // ones, is named across blocks
    let slice = &new[start..slice_end];
    // and a block id, which may name a block before the lines (its anchor is placed by the lines
    // it names, [`firsts`])
    let named = |t: &str| {
        let footnote = memchr::memmem::find(t.as_bytes(), b"[^").is_some();
        footnote || may_name_block(t)
    };
    if slice.is_empty() || named(&old[start..old_end]) || named(slice) {
        return None;
    }
    let mut win = parse::slice(slice, dialect)?;
    if !win.footnotes.is_empty() || !win.embedded.is_empty() || defines(slice, &win) {
        return None;
    }
    // the slice's own blocks: those before the one past the change, which must start its line
    if c.is_some() {
        let rel = new_next - line + 1;
        let k = win.blocks.partition_point(|b| b.src.start < rel);
        let alone = |b: &Block| k == 0 || starts_alone(&win.blocks[k - 1], b);
        if win
            .blocks
            .get(k)
            .is_none_or(|b| b.src.start != rel || !alone(b))
        {
            return None;
        }
        truncate(&mut win, k, rel);
    }
    if win.blocks.iter().any(|b| b.src.is_none()) {
        return None;
    }
    let (from, to) = (a.unwrap_or(lowest), c.unwrap_or(own));
    let past_all = counts(doc);
    let tail = match c {
        Some(_) => firsts(doc, to..own, old_next, past_all),
        None => past_all,
    };
    let head = firsts(doc, from..to, line, tail);
    let reslug = !same_headings(doc, head.anchors..tail.anchors, &win);
    Some(Patch {
        win,
        blocks: from..to,
        from: Offsets {
            bytes: start as u32,
            ..head
        },
        to: Offsets {
            bytes: old_end as u32,
            ..tail
        },
        line,
        old_next,
        new_next,
        start,
        bytes: bytes_moved as u32,
        reslug,
    })
}

/// Whether top-level block `b`, after `prev`, starts where the parse began a block of its own: not
/// a piece of a paragraph display math split (OBS-003), the math or what follows it, which may
/// even start a line of its own past the paragraph's last (a comment's lines hidden).
fn starts_alone(prev: &Block, b: &Block) -> bool {
    let split = |b: &Block| match &b.kind {
        BlockKind::Math(_) => true,
        BlockKind::Code(c) => !c.fenced && c.lang.as_deref() == Some("math"),
        _ => false,
    };
    prev.src.end < b.src.start && !split(prev) && !split(b)
}

/// `win`, a slice's IR, cut before its block `k`, which starts on its line `line`.
fn truncate(win: &mut Doc, k: usize, line: u32) {
    let f = firsts(win, k..win.blocks.len(), line, counts(win));
    win.blocks.truncate(k);
    win.text.added.truncate(f.added as usize);
    win.runs.truncate(f.runs as usize);
    win.links.truncate(f.links as usize);
    win.anchors.truncate(f.anchors as usize);
    win.math.truncate(f.math as usize);
    win.table_count = f.tables;
    win.code_count = f.codes;
    win.unit_count = f.units;
    win.line_starts.truncate(line as usize - 1);
}

/// Whether the headings of `doc`'s anchors `range` read as `win`'s anchors do, one for one: then
/// each keeps its slug, and so does every one after them.
fn same_headings(doc: &Doc, range: Range<u32>, win: &Doc) -> bool {
    let old = &doc.anchors[range.start as usize..range.end as usize];
    old.len() == win.anchors.len()
        && old
            .iter()
            .zip(&win.anchors)
            .all(|(o, n)| match (o.kind, n.kind) {
                (AnchorKind::Heading(_), AnchorKind::Heading(_)) => o.text == n.text,
                (AnchorKind::Heading(_), _) | (_, AnchorKind::Heading(_)) => false,
                _ => true,
            })
}

/// Splice `p`'s blocks into `doc`, and move what follows them.
fn apply(doc: &mut Doc, p: Patch) -> Spliced {
    let Patch {
        win,
        blocks,
        from,
        to,
        line,
        old_next,
        new_next,
        start,
        bytes,
        reslug,
    } = p;
    // the text and links before the slice's first a block holds, which none does, are dropped:
    // the old blocks' stay where they were (`from` is past them, [`firsts`]), so reloads leave
    // no copies of them (an image paragraph's alt, a highlight's `==`; a linked block image's
    // link, which the block doesn't keep). Nothing reads either but through what holds them
    let held = firsts(&win, 0..win.blocks.len(), 1, counts(&win));
    let (lead, lead_links) = (held.added, held.links);
    let Doc {
        blocks: mut win_blocks,
        text,
        runs,
        math,
        links,
        anchors,
        line_starts,
        table_count,
        code_count,
        unit_count,
        ..
    } = win;
    // how much more of a numbering the new blocks hold than the old ones did, wrapping
    let more = |new: u32, old_from: u32, old_to: u32| new.wrapping_sub(old_to - old_from);
    let len = |n: usize| n as u32;
    // the new blocks' numberings start where the old ones' did; what follows moves by the
    // difference
    let into = Offsets {
        added: from.added.wrapping_sub(lead),
        bytes: start as u32,
        links: from.links.wrapping_sub(lead_links),
        footnotes: 0,
        notes: 0,
        lines: line - 1,
        ..from
    };
    let after = Offsets {
        added: more(len(text.added.len()) - lead, from.added, to.added),
        bytes,
        runs: more(len(runs.len()), from.runs, to.runs),
        links: more(len(links.len()) - lead_links, from.links, to.links),
        anchors: more(len(anchors.len()), from.anchors, to.anchors),
        footnotes: 0,
        math: more(len(math.len()), from.math, to.math),
        tables: more(table_count, from.tables, to.tables),
        codes: more(code_count, from.codes, to.codes),
        units: more(unit_count, from.units, to.units),
        notes: 0,
        lines: new_next.wrapping_sub(old_next),
    };
    let range = |a: u32, b: u32| a as usize..b as usize;

    (doc.text.added).replace_range(range(from.added, to.added), &text.added[lead as usize..]);
    let at = from.runs as usize + runs.len();
    doc.runs
        .splice(range(from.runs, to.runs), runs.iter().map(|r| into.run(r)));
    // what a run after them holds past the old blocks' moves; a run no block holds may hold what
    // comes before them (a footnote defined twice keeps only its last definition's blocks)
    let past = |n: u32, end: u32, by: u32| if n >= end { n.wrapping_add(by) } else { n };
    let place = |n: u32| match n & TextRange::ADDED {
        0 => past(n, to.bytes, after.bytes),
        bit => past(n - bit, to.added, after.added) | bit,
    };
    for run in &mut doc.runs[at..] {
        let text = TextRange {
            start: place(run.text.start),
            end: place(run.text.end),
        };
        let kind = match run.kind() {
            RunKind::Math(m) => RunKind::Math(past(m, to.math, after.math)),
            RunKind::InlineImage(l) => RunKind::InlineImage(past(l, to.links, after.links)),
            RunKind::Embed(l) => RunKind::Embed(past(l, to.links, after.links)),
            kind => kind,
        };
        let link = run.link().map(|l| past(l, to.links, after.links));
        let line = after.line(run.src_line);
        *run = super::Run::new(text, run.style, link, line, kind);
    }
    let at = from.math as usize + math.len();
    doc.math.splice(
        range(from.math, to.math),
        math.into_iter().map(|m| into.text(m)),
    );
    for m in &mut doc.math[at..] {
        *m = after.text(*m);
    }
    let at = from.links as usize + links.len() - lead_links as usize;
    let links = links
        .into_iter()
        .skip(lead_links as usize)
        .map(|l| into.link(l));
    doc.links.splice(range(from.links, to.links), links);
    for link in &mut doc.links[at..] {
        after.move_link(link);
    }
    let old = range(from.anchors, to.anchors);
    let mut anchors: Vec<_> = anchors.into_iter().map(|a| into.anchor(a)).collect();
    if !reslug {
        // the same headings in the same place: the slugs the whole note gave them
        for (a, o) in anchors.iter_mut().zip(&doc.anchors[old.clone()]) {
            if let AnchorKind::Heading(_) = a.kind {
                a.slug = o.slug.clone();
            }
        }
    }
    let at = old.start + anchors.len();
    doc.anchors.splice(old, anchors);
    for a in &mut doc.anchors[at..] {
        after.move_anchor(a);
    }

    into.blocks(&mut win_blocks);
    let new = win_blocks.len();
    let at = blocks.start + new;
    doc.blocks.splice(blocks.clone(), win_blocks);
    after.blocks(&mut doc.blocks[at..]);
    if old_next != 0 {
        for note in doc.footnotes.iter_mut().filter(|n| n.src.start >= old_next) {
            after.move_footnote(note);
        }
    }

    let first = line as usize - 1;
    let old_lines = match old_next {
        0 => doc.line_starts.len(),
        n => n as usize - 1,
    };
    let at = first + line_starts.len();
    let start = start as u32;
    (doc.line_starts).splice(first..old_lines, line_starts.iter().map(|&s| s + start));
    for s in &mut doc.line_starts[at..] {
        *s = s.wrapping_add(bytes);
    }

    doc.table_count = doc.table_count.wrapping_add(after.tables);
    doc.code_count = doc.code_count.wrapping_add(after.codes);
    doc.unit_count = doc.unit_count.wrapping_add(after.units);
    if reslug {
        let mut slugs = Slugger::default();
        for i in 0..doc.anchors.len() {
            let a = &mut doc.anchors[i];
            a.slug = match a.kind {
                AnchorKind::Heading(_) => github(&a.text).into(),
                AnchorKind::Footnote(_) => github(&format!("fn-{}", a.text)).into(),
                AnchorKind::Block { .. } => continue,
            };
            slugs.tell_apart(&mut doc.anchors, i);
        }
    }
    let lines = match old_next {
        0 => u32::MAX,
        n => n,
    };
    Spliced {
        blocks,
        new,
        from,
        to: Offsets { lines, ..to },
        after,
    }
}

/// `doc` as the checks that hold a reparse to a whole parse compare it, without what the two may
/// differ in that nothing reads: its text cut to what its runs and math hold, in order, their
/// ranges moved to match, none of it the note's (where a run's text is from, and what no run holds: an image
/// paragraph's alt);
/// and each run of plain text joined to the one before it, of the same style, link and
/// line, in the same inlines (the old parser split text where a delimiter that did nothing stood).
/// The links nothing holds go too (a linked block image keeps only one of its two), the others
/// numbered on.
/// Runs no block holds go first, and the math only they held (a footnote defined twice keeps
/// only its last definition's blocks).
#[doc(hidden)]
pub fn canonical(doc: &mut Doc) {
    drop_runs(doc);
    drop_math(doc);
    cut_text(doc);
    join_runs(doc);
    drop_links(doc);
}

/// Each item's place among those kept, `held` saying which are: how many kept come before it, and
/// at the end how many there are.
fn places(held: &[bool]) -> Vec<u32> {
    let mut place = Vec::with_capacity(held.len() + 1);
    let mut n = 0;
    for &h in held {
        place.push(n);
        n += u32::from(h);
    }
    place.push(n);
    place
}

/// [`canonical`]'s runs no inlines holds dropped.
fn drop_runs(doc: &mut Doc) {
    let mut held = vec![false; doc.runs.len()];
    each_inlines(doc, &mut |i| {
        held[i.runs.start as usize..i.runs.end as usize].fill(true);
    });
    let place = places(&held);
    let mut i = 0;
    doc.runs.retain(|_| {
        i += 1;
        held[i - 1]
    });
    each_inlines(doc, &mut |i| {
        i.runs.start = place[i.runs.start as usize];
        i.runs.end = place[i.runs.end as usize];
    });
}

/// [`canonical`]'s math no run holds dropped.
fn drop_math(doc: &mut Doc) {
    let mut held = vec![false; doc.math.len()];
    for run in &doc.runs {
        if let RunKind::Math(m) = run.kind() {
            held[m as usize] = true;
        }
    }
    let place = places(&held);
    let mut i = 0;
    doc.math.retain(|_| {
        i += 1;
        held[i - 1]
    });
    for run in &mut doc.runs {
        if let RunKind::Math(m) = run.kind() {
            let kind = RunKind::Math(place[m as usize]);
            *run = super::Run::new(run.text, run.style, run.link(), run.src_line, kind);
        }
    }
}

/// Every image block's link of `blocks`, nested ones too.
fn image_links(blocks: &mut [Block], f: &mut impl FnMut(&mut u32)) {
    for block in blocks {
        match &mut block.kind {
            BlockKind::Image { link, .. } => f(link),
            BlockKind::List(list) => {
                for item in &mut list.items {
                    image_links(&mut item.blocks, f);
                }
            }
            BlockKind::Quote { blocks, .. } => image_links(blocks, f),
            BlockKind::Embed(e) => image_links(&mut e.blocks, f),
            _ => {}
        }
    }
}

/// [`canonical`]'s links nothing holds dropped.
fn drop_links(doc: &mut Doc) {
    let mut held = vec![false; doc.links.len()];
    for run in &doc.runs {
        let id = match run.kind() {
            RunKind::InlineImage(l) | RunKind::Embed(l) => Some(l),
            _ => None,
        };
        for l in run.link().into_iter().chain(id) {
            held[l as usize] = true;
        }
    }
    let mut hold = |l: &mut u32| held[*l as usize] = true;
    image_links(&mut doc.blocks, &mut hold);
    for note in &mut doc.footnotes {
        image_links(&mut note.blocks, &mut hold);
    }
    doc.code_links
        .iter()
        .for_each(|c| held[c.link as usize] = true);
    let mut place = Vec::with_capacity(held.len());
    let mut n = 0;
    for &h in &held {
        place.push(n);
        n += u32::from(h);
    }
    let mut i = 0;
    doc.links.retain(|_| {
        i += 1;
        held[i - 1]
    });
    for run in &mut doc.runs {
        let kind = match run.kind() {
            RunKind::InlineImage(l) => RunKind::InlineImage(place[l as usize]),
            RunKind::Embed(l) => RunKind::Embed(place[l as usize]),
            kind => kind,
        };
        let link = run.link().map(|l| place[l as usize]);
        *run = super::Run::new(run.text, run.style, link, run.src_line, kind);
    }
    let mut moved = |l: &mut u32| *l = place[*l as usize];
    image_links(&mut doc.blocks, &mut moved);
    for note in &mut doc.footnotes {
        image_links(&mut note.blocks, &mut moved);
    }
    for c in &mut doc.code_links {
        c.link = place[c.link as usize];
    }
}

/// Every inlines of `doc`, nested and footnotes' too.
fn each_inlines(doc: &mut Doc, f: &mut impl FnMut(&mut Inlines)) {
    fn walk(blocks: &mut [Block], f: &mut impl FnMut(&mut Inlines)) {
        for block in blocks {
            match &mut block.kind {
                BlockKind::Heading { inlines, .. }
                | BlockKind::Paragraph(inlines)
                | BlockKind::Math(inlines) => f(inlines),
                BlockKind::List(list) => {
                    for item in &mut list.items {
                        walk(&mut item.blocks, f);
                    }
                }
                BlockKind::Quote { callout, blocks } => {
                    if let Some(c) = callout {
                        f(&mut c.title);
                    }
                    walk(blocks, f);
                }
                BlockKind::Table(table) => table.cells.iter_mut().for_each(&mut *f),
                BlockKind::Properties(p) => p.rows.iter_mut().for_each(|r| f(&mut r.value)),
                BlockKind::Embed(e) => {
                    f(&mut e.title);
                    walk(&mut e.blocks, f);
                }
                BlockKind::Code(_)
                | BlockKind::Image { .. }
                | BlockKind::Rule
                | BlockKind::Html(_)
                | BlockKind::FootnoteDefs => {}
            }
        }
    }
    walk(&mut doc.blocks, f);
    for note in &mut doc.footnotes {
        walk(&mut note.blocks, f);
    }
}

/// [`canonical`]'s runs joined.
fn join_runs(doc: &mut Doc) {
    let mut edge = vec![false; doc.runs.len() + 1];
    each_inlines(doc, &mut |i| {
        edge[i.runs.start as usize] = true;
        edge[i.runs.end as usize] = true;
    });
    // each run's place among the runs joined
    let mut place = Vec::with_capacity(doc.runs.len() + 1);
    let mut runs: Vec<super::Run> = Vec::with_capacity(doc.runs.len());
    for (i, run) in doc.runs.iter().enumerate() {
        let joins = |last: &super::Run| {
            last.is_text()
                && run.is_text()
                && last.style == run.style
                && last.link() == run.link()
                && last.src_line == run.src_line
                && last.text.end == run.text.start
        };
        match runs.last_mut() {
            Some(last) if !edge[i] && joins(last) => last.text.end = run.text.end,
            _ => runs.push(*run),
        }
        place.push(runs.len() as u32 - 1);
    }
    place.push(runs.len() as u32);
    each_inlines(doc, &mut |i| {
        let end = match i.runs.is_empty() {
            true => place[i.runs.start as usize],
            false => place[i.runs.end as usize - 1] + 1,
        };
        i.runs.start = place[i.runs.start as usize];
        i.runs.end = end;
    });
    doc.runs = runs;
}

/// [`canonical`]'s text cut: what each run and its TeX say, in the runs' order, all of it added and the
/// note empty, however much of it the note held.
fn cut_text(doc: &mut Doc) {
    let was = std::mem::take(&mut doc.text);
    let mut math = vec![None; doc.math.len()];
    for run in &mut doc.runs {
        if let RunKind::Math(m) = run.kind() {
            let tex = doc.math[m as usize];
            math[m as usize].get_or_insert_with(|| doc.text.add(tex.of(&was)));
        }
        run.text = doc.text.add(run.text.of(&was));
    }
    // none is left that no run holds (`drop_math`)
    doc.math = math.into_iter().flatten().collect();
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::doc::parse_as;

    const OBSIDIAN: Dialect = Dialect::Obsidian { line_breaks: false };

    fn params(width: u16) -> crate::layout::LayoutParams {
        crate::layout::LayoutParams {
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
        }
    }

    thread_local! {
        /// How many layouts [`compare`] spliced.
        static SPLICED: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
    }

    /// The screens whose layouts [`compare`] splices: narrow, and wide with line numbers and every
    /// link's image measured.
    fn screens() -> [crate::layout::LayoutParams; 2] {
        let images = crate::layout::ImageFit {
            cell: crate::geom::Size::new(10, 20),
            max_rows: 6,
            screen_rows: 16,
        };
        let wide = crate::layout::LayoutParams {
            line_numbers: crate::layout::LineNumbers::All,
            images: Some(images),
            ..params(80)
        };
        [params(20), wide]
    }

    /// `doc` measured for `params`, each link's image 400×300 where they show images.
    fn measured(
        doc: &Doc,
        glyphs: &crate::theme::Glyphs,
        params: &crate::layout::LayoutParams,
    ) -> crate::layout::Measure {
        let mut measure = crate::layout::Measure::new(doc, glyphs);
        if params.images.is_some() {
            for link in 0..doc.links.len() {
                measure.set_image(link as u32, Some((400, 300)));
            }
        }
        measure
    }

    /// What [`compare`] searches for: a letter, words, what a search has in links and math's TeX,
    /// and what may match across lines, which is never matched in part.
    const PATTERNS: [&str; 4] = ["a", r"\b\w+ ?", r"[.x\-]p?|\^", r"a\s+b"];

    /// Whether `new` was reparsed from `old`, where it reads as the whole parse does (printed at
    /// `widths`, and its IR), and the old note's layout and searches spliced are the ones its IR
    /// gives; else what differs.
    fn compare(old: &str, new: &str, dialect: Dialect, widths: &[u16]) -> Result<bool, String> {
        use crate::search::{Projection, SearchMap, compile, rematch};
        thread_local! {
            static COMPILED: [regex::Regex; 4] = PATTERNS.map(|p| compile(p).unwrap());
        }
        let theme = crate::theme::Theme::builtin();
        let g = &theme.glyphs;
        let mut doc = parse_as(old, dialect);
        let mut map = SearchMap::build(&doc);
        let res = COMPILED.with(Clone::clone);
        let found = res.each_ref().map(|re| map.find(re));
        let laid_out = screens().map(|p| {
            let measure = measured(&doc, g, &p);
            let layout = crate::layout::layout_measured(&doc, &measure, g, p);
            let shown = found.each_ref().map(|m| Projection::new(&map, m, &layout));
            (measure, layout, shown)
        });
        let Some(spliced) = reparse(&mut doc, old, &new.into(), dialect) else {
            let was = parse_as(old, dialect);
            return match format!("{doc:?}") == format!("{was:?}") {
                true => Ok(false),
                false => Err("declined, but changed the IR".into()),
            };
        };
        let units = map.splice(&doc, &spliced);
        // compared as they are: written out, a large note's took 25 GB over the corpus test's threads
        let whole = SearchMap::build(&doc);
        if map != whole {
            same(&map, &whole).map_err(|e| format!("the search map:\n{e}"))?;
        }
        let mut again = Vec::new();
        for ((re, pattern), old) in res.iter().zip(PATTERNS).zip(&found) {
            let new = rematch(re, pattern, old, &units);
            let whole = map.find(re);
            let most = old.len().max(whole.len());
            let in_part = !pattern.contains(r"\s") && most < crate::search::MAX_MATCHES;
            if new.is_some() != in_part {
                return Err(format!("/{pattern}/ matched in part: {}", new.is_some()));
            }
            if let Some((matches, _)) = &new
                && *matches != whole
            {
                same(matches, &whole).map_err(|e| format!("/{pattern}/'s matches:\n{e}"))?;
            }
            again.push(new);
        }
        for (mut old_measure, mut layout, shown) in laid_out {
            let p = layout.params;
            let mut measure = measured(&doc, g, &p);
            let was = format!("{layout:?}");
            let want = crate::layout::layout_measured(&doc, &measure, g, p);
            if let Some(rows) = crate::layout::splice(&mut layout, &doc, &measure, g, &spliced) {
                SPLICED.set(SPLICED.get() + 1);
                same(&layout, &want)
                    .map_err(|e| format!("the layout at {}, spliced:\n{e}", p.width))?;
                for ((old, new), pattern) in shown.into_iter().zip(&again).zip(PATTERNS) {
                    let Some((matches, cuts)) = new else {
                        continue;
                    };
                    let got = old.splice(&map, (matches, cuts), (&layout, &rows));
                    let whole = Projection::new(&map, matches, &layout);
                    if got != whole {
                        same(&got, &whole)
                            .map_err(|e| format!("/{pattern}/ projected at {}:\n{e}", p.width))?;
                    }
                }
                // and the tables' measures kept are theirs
                measure.keep_tables(&mut old_measure, &spliced);
                let again = crate::layout::layout_measured(&doc, &measure, g, p);
                same(&again, &want)
                    .map_err(|e| format!("laid out at {} with measures kept:\n{e}", p.width))?;
            } else if format!("{layout:?}") != was {
                return Err(format!("declined at {}, but changed the layout", p.width));
            }
        }
        let mut whole = parse_as(new, dialect);
        // what shows, before the IR is compared without what nothing reads
        for &width in widths {
            let shown =
                |d: &Doc| crate::print::render(d, &theme, params(width), Default::default());
            let (got, want) = (shown(&doc), shown(&whole));
            if got != want {
                return Err(format!("printed at {width}:\n{got}\nwhole:\n{want}"));
            }
        }
        canonical(&mut doc);
        canonical(&mut whole);
        same(&doc, &whole).map_err(|e| format!("the IR, reparsed:\n{e}"))?;
        Ok(true)
    }

    /// `got` is `want`, as `Debug` writes them; else the lines around their first difference.
    fn same(got: &impl std::fmt::Debug, want: &impl std::fmt::Debug) -> Result<(), String> {
        if format!("{got:?}") == format!("{want:?}") {
            return Ok(());
        }
        let (got, want) = (format!("{got:#?}"), format!("{want:#?}"));
        let (g, w): (Vec<_>, Vec<_>) = (got.lines().collect(), want.lines().collect());
        let at = (g.iter().zip(&w))
            .position(|(a, b)| a != b)
            .unwrap_or(g.len().min(w.len()));
        let from = at.saturating_sub(12);
        Err(format!(
            "{}\nwhole:\n{}",
            g[from..(at + 6).min(g.len())].join("\n"),
            w[from..(at + 6).min(w.len())].join("\n")
        ))
    }

    /// [`compare`], which must find nothing different.
    fn check(old: &str, new: &str, dialect: Dialect) -> bool {
        match compare(old, new, dialect, &[20, 80]) {
            Ok(done) => done,
            Err(why) => panic!("{dialect:?} {old:?} → {new:?}: {why}"),
        }
    }

    fn both(old: &str, new: &str) -> bool {
        let a = check(old, new, Dialect::CommonMark);
        let b = check(old, new, OBSIDIAN);
        a && b
    }

    const NOTE: &str = "# Title\n\nSome *text* with a [link](x.md) and $x^2$ math.\n\n\
        ## Again\n\n- one\n- two [[wiki]]\n  - nested `code`\n\n| a | b |\n|---|---|\n| 1 | 2 |\n\n\
        ```rust\nfn main() {}\n```\n\n> [!note] A callout\n> with ==marks== and #tag\n\n\
        ## Again\n\nA para ^blockid\n\n![img](pic.png)\n\n$$\nx = 1\n$$\n\n---\n\nThe end.\n";

    #[test]
    fn a_word_changed_anywhere_is_reparsed_as_a_whole_parse_reads_it() {
        // Miri takes a minute or more a compare: three places spread over the note
        let step = if cfg!(miri) { 89 } else { 1 };
        let words: Vec<usize> = NOTE
            .match_indices(|c: char| c.is_alphabetic())
            .map(|(i, _)| i)
            .step_by(step)
            .collect();
        let mut done = 0;
        for &at in &words {
            let new = format!("{}Zq{}", &NOTE[..at], &NOTE[at..]);
            done += usize::from(both(NOTE, &new));
            let new = format!("{}{}", &NOTE[..at], &NOTE[at + 1..]);
            done += usize::from(both(NOTE, &new));
        }
        // three places are too few for the share: under Miri, that some were reparsed
        assert!(
            done > words.len() || cfg!(miri) && done > 0,
            "{done} of {} reparsed",
            2 * words.len()
        );
    }

    #[test]
    fn lines_added_and_taken_move_what_follows() {
        let lines: Vec<usize> = std::iter::once(0)
            .chain(NOTE.match_indices('\n').map(|(i, _)| i + 1))
            .filter(|&i| i < NOTE.len())
            .collect();
        let adds = [
            "new line\n",
            "\n",
            "# Head\n",
            "- item\n",
            "```\n",
            "> q\n",
            "---\n",
            "|x|\n",
        ];
        // Miri takes a minute or more a compare: every 13th line, each with one of the lines added
        // in turn
        let step = if cfg!(miri) { 13 } else { 1 };
        for (k, &at) in lines.iter().enumerate().step_by(step) {
            let some = match cfg!(miri) {
                true => &adds[k % adds.len()..][..1],
                false => &adds[..],
            };
            for add in some {
                both(NOTE, &format!("{}{add}{}", &NOTE[..at], &NOTE[at..]));
            }
            let end = NOTE[at..].find('\n').map_or(NOTE.len(), |i| at + i + 1);
            both(NOTE, &format!("{}{}", &NOTE[..at], &NOTE[end..]));
        }
    }

    /// A table with only a header takes no rows as records, and stands on the row after it: before,
    /// in, or after the blocks replaced, or last in the note, its place is kept.
    #[test]
    fn a_table_that_takes_no_rows_keeps_its_place() {
        let table = "| a | e | i | o | u | ü |\n|---|---|---|---|---|---|\n";
        let parts = [
            "one\n", table, "two\n", "#\n", "three\n", table, "four\n", table,
        ];
        let note = parts.join("\n");
        // Miri takes a minute or more a compare: every 11th letter, one edit or the other in turn;
        // the parts put in before the first, the fourth and last, one of the three edits at each
        let step = if cfg!(miri) { 11 } else { 1 };
        let letters = note.match_indices(|c: char| c.is_ascii_lowercase());
        for (k, (at, _)) in letters.enumerate().step_by(step) {
            let (head, rest) = note.split_at(at);
            if !cfg!(miri) || k % 2 == 0 {
                both(&note, &format!("{head}new {rest}"));
            }
            if !cfg!(miri) || k % 2 == 1 {
                both(&note, &format!("{head}\n\n{rest}"));
            }
        }
        let places = (0..=parts.len()).filter(|&i| !cfg!(miri) || i % 4 == 0 || i == parts.len());
        for (k, i) in places.enumerate() {
            let with = |more: &str| [&parts[..i], &[more], &parts[i..]].concat().join("\n");
            let edit = |e: usize| !cfg!(miri) || k % 3 == e;
            if edit(0) {
                assert!(both(&note, &with("new\n")));
            }
            if edit(1) {
                both(&note, &with(table));
            }
            if edit(2) {
                both(&with("new\n"), &note);
            }
        }
    }

    #[test]
    fn the_first_heading_changed_is_reparsed() {
        assert!(both(NOTE, &NOTE.replacen("Title", "Zqreload0x0", 1)));
        // its slug, and the duplicate's after it
        let dup = "# Same\n\ntext\n\n# Same\n\nmore\n\n# Same\n";
        assert!(both(dup, &dup.replacen("Same", "Other", 1)));
        assert!(both(dup, &dup.replacen("more", "Same\n\n# Same", 1)));
    }

    #[test]
    fn what_names_across_blocks_is_parsed_whole() {
        let refs = "[a]\n\ntext\n\n[a]: x.md\n";
        assert!(!both(refs, &refs.replace("text", "word")));
        let notes = "a[^1]\n\nb\n\ntext\n\nmore\n\n[^1]: note\n";
        assert!(both(notes, &notes.replace("text", "word")));
        assert!(!both(notes, &notes.replace("a[^1]", "a[^2]")));
        assert!(!check("%%x%%\n\ntext\n", "%%x%%\n\nword\n", OBSIDIAN));
        let front = "---\ntitle: a\n---\n\ntext\n";
        assert!(both(front, &front.replace("text", "word")));
        assert!(!both(front, &front.replace("title: a", "title: b")));
    }

    /// What the `reparse` fuzz target found parsed whole: a `\r` alone ends a line the IR's lines
    /// don't; a footnote defined twice leaves an anchor no block holds.
    #[test]
    fn what_the_fuzzer_found_is_parsed_whole() {
        let cr = "a\n\n[x]\rb\n\ntext\n\nc\n";
        assert!(!both(cr, &cr.replace("text", "word")));
        let twice = "a[^1]\n\n[^1]: one\n\n[^1]: two\n\nb\n\ntext\n\nc\n";
        assert!(!both(twice, &twice.replace("text", "word")));
        // a `$` before a digit closes no math wherever the block is read (PAR-025)
        let closer = "a\n\nb\n\nfrom $a$1 b$ text\n\nc\n\nd\n";
        assert!(both(closer, &closer.replace("text", "word")));
        let math = "a\n\nb\n\nfrom $x$ text\n\nc\n\nd\n";
        assert!(both(math, &math.replace("text", "word")));
    }

    #[test]
    fn a_fence_left_open_is_parsed_whole() {
        let text = "a\n\nb\n\nc\n\nd\n";
        assert!(!both(text, &text.replace("b\n", "```\nb\n")));
    }

    const PARTS: &[&str] = &[
        "\n",
        "\n\n",
        "\n\n",
        "    ",
        "> ",
        "- ",
        "1. ",
        "a",
        " b ",
        "word ",
        "$",
        "$$",
        "5",
        "\\",
        "|",
        "|---|\n",
        "[[a]]",
        "[[a#b]]",
        "<b>",
        "</b>\n",
        "*",
        "**",
        "# ",
        "## ",
        "```\n",
        "~~~\n",
        "---\n",
        "===\n",
        "[x](y)",
        "![i](p.png)",
        "^id",
        " ^id\n",
        "==",
        "#tag",
        "[!note]",
        "- [ ] ",
        "`",
        "<!--",
        "-->",
        "\t",
        "[a]",
        "[^a]",
        "[a]: b\n",
        "%%",
        // every punctuation byte a mask may be, which leaves a control byte (PAR-015)
        "%?^,@/#;+.",
    ];

    #[test]
    fn generated_notes_and_edits_reparse_as_a_whole_parse() {
        // Miri takes half a minute or more a compare
        let cases: usize = (std::env::var("ADA_REPARSE_CASES").ok())
            .and_then(|n| n.parse().ok())
            .unwrap_or(if cfg!(miri) { 10 } else { 20_000 });
        let mut seed = 0x9e37_79b9_7f4a_7c15_u64;
        let mut next = || {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            seed
        };
        let mut done = 0;
        for _ in 0..cases {
            let len = 4 + next() % 60;
            let old: String = (0..len)
                .map(|_| PARTS[(next() % PARTS.len() as u64) as usize])
                .collect();
            // a part added, taken or both somewhere
            let mut cuts: Vec<usize> = (0..=old.len())
                .filter(|&i| old.is_char_boundary(i))
                .collect();
            let at = cuts[(next() % cuts.len() as u64) as usize];
            cuts.retain(|&i| i >= at);
            let to = cuts[(next() % cuts.len().min(8) as u64) as usize];
            let add = match next() % 3 {
                0 => "",
                _ => PARTS[(next() % PARTS.len() as u64) as usize],
            };
            let new = format!("{}{add}{}", &old[..at], &old[to..]);
            let dialect = match next() % 2 {
                0 => Dialect::CommonMark,
                _ => OBSIDIAN,
            };
            done += usize::from(check(&old, &new, dialect));
        }
        if cfg!(miri) {
            return; // too few cases for the shares below
        }
        // most parts name across blocks or leave a fence open somewhere: ~15% reparse
        assert!(done > cases / 10, "{done} of {cases} reparsed");
        // and nearly all of those splice: not where a line number takes another digit
        let spliced = SPLICED.get() as usize;
        assert!(
            spliced > done * 2 * 9 / 10,
            "{spliced} of {} layouts spliced",
            done * 2
        );
    }

    /// The notes under the folders `ADA_REPARSE_CORPUS` names (`:` between them), each edited at
    /// up to `ADA_REPARSE_EDITS` places (12) four ways (a word put in, a character, a line and a
    /// blank line taken out) in both dialects, on 16 threads: every reparse reads as the whole
    /// parse, printed at 80 columns and in its IR. Prints the first differences as they're found,
    /// then how many were reparsed.
    ///
    /// ```zsh
    /// ADA_REPARSE_CORPUS=~/opt/birb-vault:bench/b2/root/corpus cargo test --release --lib \
    ///   reparse::tests::corpus -- --ignored --nocapture
    /// ```
    #[test]
    #[ignore]
    fn corpus_edits_reparse_as_a_whole_parse() {
        fn notes(dir: &std::path::Path, out: &mut Vec<std::path::PathBuf>) {
            let Ok(entries) = std::fs::read_dir(dir) else {
                return;
            };
            for e in entries.flatten() {
                let (path, kind) = (e.path(), e.file_type());
                match kind {
                    Ok(k) if k.is_dir() => notes(&path, out),
                    Ok(k) if k.is_file() && path.extension().is_some_and(|x| x == "md") => {
                        out.push(path);
                    }
                    _ => {}
                }
            }
        }
        let dirs = std::env::var("ADA_REPARSE_CORPUS").expect("ADA_REPARSE_CORPUS");
        let edits: usize = (std::env::var("ADA_REPARSE_EDITS").ok())
            .and_then(|n| n.parse().ok())
            .unwrap_or(12);
        let mut files = Vec::new();
        for dir in dirs.split(':') {
            notes(std::path::Path::new(dir), &mut files);
        }
        let next = std::sync::atomic::AtomicUsize::new(0);
        let [tried, done, bad] = [const { std::sync::atomic::AtomicUsize::new(0) }; 3];
        std::thread::scope(|s| {
            // not a thread per CPU: each took ~800 MB, 25 GB on 32
            for _ in 0..16 {
                s.spawn(|| {
                    use std::sync::atomic::Ordering::Relaxed;
                    while let Some(path) = files.get(next.fetch_add(1, Relaxed)) {
                        let Ok(old) = std::fs::read_to_string(path) else {
                            continue;
                        };
                        let lines: Vec<usize> = std::iter::once(0)
                            .chain(old.match_indices('\n').map(|(i, _)| i + 1))
                            .filter(|&i| i < old.len())
                            .collect();
                        let step = (lines.len() / edits).max(1);
                        for &at in lines.iter().step_by(step).take(edits) {
                            let end = old[at..].find('\n').map_or(old.len(), |i| at + i + 1);
                            let mid = (at..end)
                                .find(|&i| old.is_char_boundary(i) && i > at + (end - at) / 2);
                            let mut news = vec![
                                format!("{}{}", &old[..at], &old[end..]),
                                format!("{}\n{}", &old[..at], &old[at..]),
                            ];
                            if let Some(m) = mid {
                                news.push(format!("{}Zqword {}", &old[..m], &old[m..]));
                                let c = old[m..].chars().next().map_or(0, char::len_utf8);
                                news.push(format!("{}{}", &old[..m], &old[m + c..]));
                            }
                            for new in &news {
                                for dialect in [Dialect::CommonMark, OBSIDIAN] {
                                    tried.fetch_add(1, Relaxed);
                                    match compare(&old, new, dialect, &[80]) {
                                        Ok(d) => _ = done.fetch_add(usize::from(d), Relaxed),
                                        // at once, so a run that's stopped has shown them
                                        Err(why) if bad.fetch_add(1, Relaxed) < 5 => println!(
                                            "\n{} at byte {at}, {dialect:?}: {}",
                                            path.display(),
                                            why.chars().take(3000).collect::<String>()
                                        ),
                                        Err(_) => {}
                                    }
                                }
                            }
                        }
                    }
                });
            }
        });
        let bad = bad.into_inner();
        println!(
            "{} notes, {} edits, {} reparsed, {bad} differ",
            files.len(),
            tried.into_inner(),
            done.into_inner(),
        );
        assert_eq!(bad, 0);
    }
}
