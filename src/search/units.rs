//! The text of a few of a document's units, those on a screen, without a [`SearchMap`] of all of them (ACT-042):
//! of a note only the blocks that have them are read, of a whole file only its lines.

use std::borrow::Cow;
use std::ops::Range;

use super::file::{whole_file, written};
use super::{SearchMap, Texts, collect};
use crate::doc::{Block, BlockKind, CodeBlock, CodeId, Doc, UnitId};
use crate::layout::{expand_tabs_onto, needs_expanding};

/// A note's units this far apart or less are read in one go, those between them too.
const NEAR: UnitId = 32;

/// The text of some of a document's units, as [`SearchMap::unit_text`] has it.
#[derive(Debug, Default)]
pub struct UnitTexts<'a> {
    /// A note's units one after the other: the first, and those from it on.
    runs: Vec<(UnitId, SearchMap)>,
    /// A whole file's, in order.
    lines: Vec<(UnitId, Cow<'a, str>)>,
}

impl<'a> UnitTexts<'a> {
    pub fn of(doc: &'a Doc, mut units: Vec<UnitId>) -> Self {
        units.sort_unstable();
        units.dedup();
        if let Some(code) = whole_file(doc) {
            let starts = &doc.line_starts[..];
            let there = units
                .into_iter()
                .filter(|&unit| (unit as usize) < starts.len());
            let lines = there.map(|unit| {
                let line = written(&code.text, starts, unit as usize);
                if !needs_expanding(line) {
                    return (unit, Cow::Borrowed(line));
                }
                let mut out = String::new();
                expand_tabs_onto(line, &mut out);
                (unit, Cow::Owned(out))
            });
            return UnitTexts {
                lines: lines.collect(),
                runs: Vec::new(),
            };
        }
        let runs = units.chunk_by(|a, b| b - a <= NEAR).map(|run| {
            let units = run[0]..run[run.len() - 1] + 1;
            let mut texts = Texts::new(units.clone(), 0);
            collect(with_units(&doc.blocks, &units), doc, &mut texts);
            for footnote in &doc.footnotes {
                collect(with_units(&footnote.blocks, &units), doc, &mut texts);
            }
            (units.start, texts.finish().0)
        });
        UnitTexts {
            runs: runs.collect(),
            lines: Vec::new(),
        }
    }

    /// Unit `unit`'s; empty for one that wasn't asked for.
    pub fn unit_text(&self, unit: UnitId) -> &str {
        if let Ok(line) = self.lines.binary_search_by_key(&unit, |(u, _)| *u) {
            return &self.lines[line].1;
        }
        let after = self.runs.partition_point(|(first, _)| *first <= unit);
        let run = after.checked_sub(1).map(|run| &self.runs[run]);
        run.map_or("", |(first, map)| map.unit_text(unit - first))
    }

    /// Whether unit `unit` is a whole file's line, shown as it is written there.
    pub fn is_as_written(&self, unit: UnitId) -> bool {
        (self.lines.binary_search_by_key(&unit, |(u, _)| *u))
            .is_ok_and(|line| matches!(self.lines[line].1, Cow::Borrowed(_)))
    }
}

/// Code block `id`, which unit `unit` is a line of, found without a walk over the others: a long note's thousands
/// took longer for each line that came into view than all else its look does.
pub fn code_with(doc: &Doc, id: CodeId, unit: UnitId) -> Option<&CodeBlock> {
    fn within(blocks: &[Block], unit: UnitId) -> Option<&CodeBlock> {
        let near = with_units(blocks, &(unit..unit + 1)).iter().rev();
        near.filter(|block| first_unit(block).is_some_and(|first| first <= unit))
            .find_map(|block| match &block.kind {
                BlockKind::Code(code) => Some(&**code),
                BlockKind::Properties(props) => Some(&props.source),
                BlockKind::List(list) => {
                    let items = list.items.iter().rev();
                    items.map(|item| within(&item.blocks, unit)).find_map(|c| c)
                }
                BlockKind::Quote { blocks, .. } => within(blocks, unit),
                BlockKind::Embed(embed) => within(&embed.blocks, unit),
                _ => None,
            })
    }
    let notes = doc.footnotes.iter().map(|note| &note.blocks[..]);
    std::iter::once(&doc.blocks[..])
        .chain(notes)
        .find_map(|blocks| within(blocks, unit).filter(|code| code.id == id))
}

/// Those of `blocks`, siblings in their order, that may have one of `units`.
fn with_units<'a>(blocks: &'a [Block], units: &Range<UnitId>) -> &'a [Block] {
    // how many come before the first that starts past `unit`
    let up_to = |unit: UnitId| {
        let (mut from, mut to) = (0, blocks.len());
        while from < to {
            let mid = from.midpoint(to);
            // a rule or HTML has no unit: the next block's says where it is
            let next = (blocks[mid..to].iter().enumerate())
                .find_map(|(k, block)| Some((mid + k, first_unit(block)?)));
            match next {
                Some((k, first)) if first <= unit => from = k + 1,
                _ => to = mid,
            }
        }
        from
    };
    // the one before the first past them has the first of them, or a rule after it is
    let to = up_to(units.end - 1);
    let from = up_to(units.start);
    let from = (blocks[..from].iter()).rposition(|block| first_unit(block).is_some());
    &blocks[from.unwrap_or(0).min(to)..to]
}

/// The first unit in `block`, if it has any.
fn first_unit(block: &Block) -> Option<UnitId> {
    let first_of = |blocks: &[Block]| blocks.iter().find_map(first_unit);
    match &block.kind {
        BlockKind::Heading { inlines, .. }
        | BlockKind::Paragraph(inlines)
        | BlockKind::Math(inlines) => Some(inlines.unit),
        BlockKind::Table(table) => table.cells.first().map(|cell| cell.unit),
        BlockKind::Code(code) => Some(code.first_unit),
        BlockKind::Image { unit, .. } => Some(*unit),
        BlockKind::List(list) => list.items.iter().find_map(|item| first_of(&item.blocks)),
        BlockKind::Quote { callout, blocks } => match callout {
            Some(callout) => Some(callout.title.unit),
            None => first_of(blocks),
        },
        BlockKind::Embed(embed) => Some(embed.title.unit),
        BlockKind::Properties(props) => {
            let first = props.rows.first().map(|row| row.value.unit);
            Some(first.map_or(props.source.first_unit, |u| u.min(props.source.first_unit)))
        }
        BlockKind::Rule | BlockKind::Html(_) | BlockKind::FootnoteDefs => None,
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::*;
    use crate::filetype::FileType;

    /// Each unit read alone, a few at a time and at both ends together is as the whole text has it.
    fn are_as_the_whole_text_has_them(doc: &Doc) {
        let whole = SearchMap::build(doc);
        let count = doc.unit_count;
        assert!(count > 3);
        let same = |units: Vec<UnitId>| {
            let some = UnitTexts::of(doc, units.clone());
            for unit in units {
                assert_eq!(some.unit_text(unit), whole.unit_text(unit), "unit {unit}");
            }
        };
        for unit in 0..count {
            same(vec![unit]);
            same((unit..count.min(unit + 7)).collect());
            same(vec![count - 1, unit]);
        }
        assert_eq!(UnitTexts::default().unit_text(3), "");
        for (id, code) in (0..).zip(doc.code_blocks()) {
            let lines = code.first_unit..code.first_unit + code.lines().count() as UnitId;
            for unit in lines {
                let found = code_with(doc, id, unit).expect("its block");
                assert!(std::ptr::eq(found, code), "line {unit} of block {id}");
                assert!(code_with(doc, id + 1, unit).is_none(), "not another");
            }
        }
    }

    #[test]
    fn a_notes_units() {
        for note in [
            include_str!("../../examples/unpack.md"),
            include_str!("../../examples/obsidian.md"),
            "---\ntitle: a\ntags: [b, c]\n---\n\n---\n\na[^1] b\n\n[^1]: the *note*\n\n    more\n\n<p>x</p>\n\n\
             > [!note] title\n> - one\n>   - two\n>\n> three\n\n| a | b |\n|---|---|\n| 1 | $x^2$ |\n\n***\n\n\
             ```rust\nfn a() {}\n\n\tb\n```\n\n![alt](a.png)\n\n$$\ny\n$$\n\nlast[^2]\n\n[^2]: end\n",
        ] {
            are_as_the_whole_text_has_them(&crate::doc::parse(note));
        }
    }

    #[test]
    fn a_files_lines() {
        let path = Path::new("a.rs");
        for text in ["a\n\n\tb\tc\r\nd\r\n\r\né\u{7}\nlast\r", "a\nb\n\nc\n\n"] {
            let dialect = crate::doc::Dialect::default();
            let doc = FileType::of(path, text).parse(path, text, dialect);
            are_as_the_whole_text_has_them(&doc);
        }
    }
}
