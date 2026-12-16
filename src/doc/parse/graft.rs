//! Notes transcluded where their embeds stand (OBS-007, ADR-48): each parsed on its own, its IR added
//! to its host's.

use std::borrow::Cow;
use std::cell::{Cell, RefCell};
use std::path::{Path, PathBuf};

use crate::doc::embed::{self, Embed, Embedded, Embeds, Offsets};
use crate::doc::{
    AnchorKind, Block, BlockKind, Dialect, Doc, FootnoteId, Inlines, LineRange, LinkId, Slots,
};
use crate::guard;
use crate::links::Target;
use crate::text::Text;

use super::build::Build;
use super::markdown;

/// What a parse transcludes embeds from: the notes read, and the notes being parsed.
#[derive(Clone, Copy)]
pub struct Embedding<'a> {
    pub embeds: &'a Embeds,
    pub stack: &'a Stack<'a>,
    pub budget: &'a Budget,
    pub dialect: Dialect,
}

/// What one parse has spent on embeds, shared by the notes it transcludes.
#[derive(Default)]
pub struct Budget {
    /// The bytes of notes transcluded so far, against [`embed::MAX_TRANSCLUDED`].
    pub spent: Cell<usize>,
    /// The notes parsed whole to find an embed's section, each once a parse (`None`: it didn't
    /// parse): a note embedded by many of its sections is parsed for them once, so these parses
    /// are bounded by the notes a load reads (PAR-012).
    parsed: RefCell<Vec<(PathBuf, Option<Doc>)>>,
}

/// The notes being parsed, the innermost first: a note is never transcluded inside itself.
pub struct Stack<'a> {
    pub path: &'a Path,
    pub up: Option<&'a Stack<'a>>,
    pub depth: u32,
}

impl Stack<'_> {
    fn holds(&self, path: &Path) -> bool {
        self.path == path || self.up.is_some_and(|up| up.holds(path))
    }
}

impl Build<'_> {
    /// The paragraph whose runs, from `start` on, hold nothing but the embed `link`, as the note that
    /// names, when the note was read: the embed's runs title the note's blocks. Else it stays a
    /// paragraph, and nothing changes.
    pub fn embed(&mut self, start: usize, link: LinkId, src: LineRange) -> bool {
        let Some(e) = self.note.embedding else {
            return false;
        };
        match self.transcluded(e, link) {
            Some((doc, path)) => {
                let title = Inlines {
                    unit: self.unit(),
                    runs: self.slots(start),
                };
                let (blocks, note) = self.graft(doc, &path);
                let embed = Box::new(Embed {
                    title,
                    blocks,
                    note,
                });
                self.put(move || BlockKind::Embed(embed), src);
                true
            }
            None => false,
        }
    }

    /// The note (or the part of it) `link` names, parsed, and its path.
    fn transcluded(&self, e: Embedding<'_>, link: LinkId) -> Option<(Doc, PathBuf)> {
        if e.stack.depth >= embed::MAX_DEPTH {
            return None;
        }
        let Target::Local { target, frag } = Target::of(&self.out.links[link as usize]) else {
            return None;
        };
        let note = e.embeds.find(e.stack.path, &target)?;
        if e.stack.holds(&note.path) {
            return None;
        }
        let text = match &frag {
            Some(frag) => {
                let mut parsed = e.budget.parsed.borrow_mut();
                let at = match parsed.iter().position(|(p, _)| *p == note.path) {
                    Some(at) => at,
                    None => {
                        let text = Text::from(&*note.text);
                        let doc = guard::catch(|| markdown(&text, e.dialect, None)).flatten();
                        parsed.push((note.path.clone(), doc));
                        parsed.len() - 1
                    }
                };
                section(&note.text, parsed[at].1.as_ref()?, frag)?
            }
            None => Cow::Borrowed(&*note.text),
        };
        let spent = e.budget.spent.get() + text.len();
        if spent > embed::MAX_TRANSCLUDED {
            return None;
        }
        e.budget.spent.set(spent);
        let stack = Stack {
            path: &note.path,
            up: Some(e.stack),
            depth: e.stack.depth + 1,
        };
        let inner = Embedding { stack: &stack, ..e };
        let text = Text::from(&*text);
        let parse = std::panic::AssertUnwindSafe(|| markdown(&text, e.dialect, Some(inner)));
        Some((guard::catch(parse).flatten()?, note.path.clone()))
    }

    /// Take `doc`'s IR, the note at `path`, into this one's: its text, runs, links, anchors,
    /// footnotes and math after this one's, its tables, code and search units numbered on from
    /// this one's. Its blocks are returned, with their place in [`Doc::embedded`]. Its footnotes
    /// join this one's, numbered in order of reference as they come; its front matter stays (an
    /// embed's layout hides it).
    fn graft(&mut self, mut doc: Doc, path: &Path) -> (Vec<Block>, u32) {
        // a document shares one note's text, its own: what another says is added
        doc.add_note();
        let o = Offsets {
            added: self.out.added.len() as u32,
            bytes: 0,
            runs: self.out.runs.len() as u32,
            links: self.out.links.len() as u32,
            anchors: self.anchors.len() as u32,
            footnotes: self.out.footnotes.len() as u32,
            math: self.out.math.len() as u32,
            tables: self.tables,
            codes: self.codes,
            units: self.units,
            notes: self.embedded.len() as u32,
            lines: 0,
        };
        self.out.add(&doc.text.added);
        self.out.runs.extend(doc.runs.iter().map(|r| o.run(r)));
        self.out.math.extend(doc.math.iter().map(|&r| o.text(r)));
        let (links, anchors) = (doc.links.len() as u32, doc.anchors.len() as u32);
        (self.out.links).extend(doc.links.into_iter().map(|l| o.link(l)));
        self.anchors
            .extend(doc.anchors.into_iter().map(|a| o.anchor(a)));
        // in the order the note numbered them, which joins the host's order of reference
        let mut order: Vec<(u32, FootnoteId)> = Vec::new();
        for (i, note) in doc.footnotes.into_iter().enumerate() {
            order.push((note.number, o.footnotes + i as FootnoteId));
            self.out.footnotes.push(o.footnote(note));
        }
        order.sort_unstable();
        (self.out.order).extend(order.into_iter().map(|(_, id)| id));
        self.tables += doc.table_count;
        self.codes += doc.code_count;
        self.units += doc.unit_count;
        self.embedded
            .extend(doc.embedded.into_iter().map(|e| o.embedded(e)));
        let note = self.embedded.len() as u32;
        self.embedded.push(Embedded {
            path: path.to_owned(),
            links: Slots {
                start: o.links,
                end: o.links + links,
            },
            anchors: Slots {
                start: o.anchors,
                end: o.anchors + anchors,
            },
        });
        let mut blocks = doc.blocks;
        blocks.retain(|b| !matches!(b.kind, BlockKind::FootnoteDefs));
        o.blocks(&mut blocks);
        (blocks, note)
    }
}

/// The part of the note `text`, parsed as `doc`, that `frag` names, as Obsidian embeds it: a
/// heading's section, from the heading's line to the line before the next heading of its level
/// or above, at the note's top level; or a block's, `^id` (OBS-009), its lines read as the block
/// alone. `None` when nothing has the name.
fn section<'t>(text: &'t str, doc: &Doc, frag: &str) -> Option<Cow<'t, str>> {
    let anchor = crate::links::find_anchor(doc, frag)?;
    if let AnchorKind::Block { lines, .. } = doc.anchors.get(anchor as usize)?.kind {
        return Some(outdent(embed::lines(text, lines.start, Some(lines.end))));
    }
    let heading = |b: &Block| match b.kind {
        BlockKind::Heading { level, anchor, .. } => Some((level, anchor, b.src.start)),
        _ => None,
    };
    let mut headings = doc.blocks.iter().filter_map(heading);
    let (level, _, first) = headings.find(|&(_, a, _)| a == anchor)?;
    let next = headings
        .find(|&(l, _, _)| l <= level)
        .map(|(_, _, line)| line - 1);
    Some(Cow::Borrowed(embed::lines(text, first, next)))
}

/// `lines` of a block nested in a list or quote, without the blanks and quote marks (`> `) its
/// first line has before it, as far as each line has them: the block alone, so a list item
/// four spaces in isn't read as code, and a quote's paragraph is a paragraph.
fn outdent(lines: &str) -> Cow<'_, str> {
    let prefix = |line: &str| {
        let bytes = line
            .bytes()
            .take_while(|b| matches!(b, b' ' | b'\t' | b'>'));
        bytes.count()
    };
    let width = prefix(lines);
    if width == 0 {
        return Cow::Borrowed(lines);
    }
    let mut out = String::with_capacity(lines.len());
    for line in lines.split_inclusive('\n') {
        out.push_str(&line[prefix(line).min(width)..]);
    }
    Cow::Owned(out)
}
