//! Arbitrary bytes as a note → ada's markdown parser alone (PAR-025), many times as fast as through a
//! session or a print: it must not panic (caught in ada, the note shown as plain), stopped at a first screen and
//! gone on with it must give the whole note's document, and every range and id in that must lead somewhere. What
//! the document means is held to pulldown-cmark's by `examples/against_reference.rs`, and shown by `render`.
//!
//! The bytes: the dialect (the low bit, Obsidian's; the next, its line breaks), the first screen's lines, then the
//! note.
//!
//! ```zsh
//! cargo +nightly fuzz run markdown -- -max_total_time=600 -dict=fuzz/markdown.dict
//! ```

#![no_main]

use ada::doc::{self, Block, BlockKind, Dialect, Doc, Inlines, RunKind};
use ada::text::Text;
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    let [how, lines, note @ ..] = data else {
        return;
    };
    let text = Text::from(&*String::from_utf8_lossy(note));
    let dialect = match how & 1 {
        0 => Dialect::CommonMark,
        _ => Dialect::Obsidian {
            line_breaks: how & 2 != 0,
        },
    };
    let whole = doc::parse_text(&text, dialect);
    if let Some(BlockKind::Code(code)) = whole.blocks.first().map(|b| &b.kind) {
        assert!(!code.whole_file, "the parser panicked");
    }
    let (mut head, rest) = doc::parse_head(&text, dialect, u32::from(*lines));
    leads_somewhere(&head);
    if let Some(rest) = rest {
        rest.finish(&mut head);
    }
    assert_eq!(
        format!("{head:?}"),
        format!("{whole:?}"),
        "a head gone on with"
    );
    leads_somewhere(&whole);
});

/// Reads every range and id `doc` holds: one out of its list, or off a character's boundary, panics.
fn leads_somewhere(doc: &Doc) {
    let lines = doc.line_count();
    let inlines = |i: &Inlines| {
        assert!(i.unit < doc.unit_count);
        for run in doc.runs(i) {
            doc.run_text(run);
            assert!((1..=lines).contains(&run.src_line));
            let link = match run.kind() {
                RunKind::Math(id) => {
                    doc.math[id as usize].of(&doc.text);
                    None
                }
                RunKind::InlineImage(id) | RunKind::Embed(id) => Some(id),
                RunKind::FootnoteRef(id) => {
                    assert!(doc.footnotes[id as usize].number > 0);
                    None
                }
                _ => None,
            };
            for id in link.into_iter().chain(run.link()) {
                let _ = &doc.links[id as usize];
            }
        }
    };
    fn each<'a>(blocks: &'a [Block], f: &mut impl FnMut(&'a Block)) {
        for b in blocks {
            f(b);
            match &b.kind {
                BlockKind::List(list) => list.items.iter().for_each(|i| each(&i.blocks, f)),
                BlockKind::Quote { blocks, .. } => each(blocks, f),
                _ => {}
            }
        }
    }
    let mut block = |b: &Block| {
        assert!(b.src.end <= lines, "{:?} of {lines} lines", b.src);
        match &b.kind {
            BlockKind::Heading {
                inlines: i, anchor, ..
            } => {
                inlines(i);
                let _ = &doc.anchors[*anchor as usize];
            }
            BlockKind::Paragraph(i) | BlockKind::Math(i) => inlines(i),
            BlockKind::Quote { callout, .. } => {
                callout.iter().for_each(|c| inlines(&c.title));
            }
            BlockKind::Table(t) => {
                assert!(t.id < doc.table_count);
                t.cells.iter().for_each(&inlines);
                (std::iter::once(&t.header).chain(&t.rows)).for_each(|row| _ = t.cells(row));
            }
            BlockKind::Code(code) => {
                assert!(code.id < doc.code_count);
                assert!(code.first_unit + code.lines().count() as u32 <= doc.unit_count);
            }
            BlockKind::Image { link, unit, .. } => {
                let _ = &doc.links[*link as usize];
                assert!(*unit < doc.unit_count);
            }
            BlockKind::Properties(p) => p.rows.iter().for_each(|row| inlines(&row.value)),
            _ => {}
        }
    };
    each(&doc.blocks, &mut block);
    for note in &doc.footnotes {
        each(&note.blocks, &mut block);
        note.anchor
            .iter()
            .for_each(|&a| _ = &doc.anchors[a as usize]);
    }
}
