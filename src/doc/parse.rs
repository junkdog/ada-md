//! Markdown into [`Doc`], by a parser of ada's own (PAR-025, ADR-01): CommonMark with GFM's tables,
//! strikethrough, task items and footnotes, and what Obsidian and GitHub write past them: wiki links, callouts,
//! math, highlights, tags, block ids.
//!
//! Three stages, each reading what the one before wrote, front to back, with no tree, no events and nothing
//! allocated for a delimiter:
//!
//! 1. [`index`]: one SIMD pass over the bytes, for where lines start and where markup is.
//! 2. [`blocks`]: the lines into flat records, with a stack of open containers; link definitions and footnotes'
//!    labels are collected, as a link can come before its definition.
//! 3. [`build`]: the records into ada's blocks, each paragraph's, heading's and cell's text straight into runs
//!    ([`inline`]). A run's text is a range of the note, so nothing that shows as written is copied.
//!
//! The third can stop at a top-level block past a first screen and go on later ([`parse_head`]). What each
//! means is held to pulldown-cmark's reading, the parser before this one (`doc::reference`), by the tests,
//! CommonMark's spec examples among them, and by `examples/against_reference.rs` over corpora and notes made at
//! random; where the two differ, the spec decides, then what ada showed. That it takes any input, in time in its
//! length, is the `markdown` fuzz target's and a test's to show.

mod blocks;
mod build;
mod entities;
mod graft;
mod index;
mod inline;
mod matter;
mod out;
mod punct;
pub(super) mod scan;
mod spans;
#[cfg(test)]
mod tests;

use std::cell::Cell;
use std::ops::Range;
use std::path::Path;

use super::embed::Embeds;
use super::flavor::Dialect;
use super::{Doc, DocText, LineRange, comments, front};
use crate::guard;
use crate::text::Text;

use blocks::Blocks;
use build::{Build, Kept, Note};
use graft::{Budget, Embedding, Stack};
use index::Index;

/// Parse CommonMark into the IR: [`parse_as`] its dialect.
pub fn parse(text: &str) -> Doc {
    parse_as(text, Dialect::CommonMark)
}

/// Parse markdown of `dialect` into the IR. Never panics, whatever the input: where the parser does, the
/// text shows as plain (F-05), as a note of 1 GiB or more does.
pub fn parse_as(text: &str, dialect: Dialect) -> Doc {
    parse_text(&text.into(), dialect)
}

/// [`parse_as`] of `text`, which the document shares with whoever else holds it.
pub fn parse_text(text: &Text, dialect: Dialect) -> Doc {
    guard::catch(|| markdown(text, dialect, None))
        .flatten()
        .unwrap_or_else(|| super::file::code_of(text.clone(), None))
}

/// [`parse_text`] of the note at `path`, transcluding the notes its embeds name from `embeds`, as a
/// load read them (OBS-007): an embed alone in its paragraph shows the note, or the heading's
/// section of it, in place.
pub fn parse_with(text: &Text, dialect: Dialect, path: &Path, embeds: &Embeds) -> Doc {
    if embeds.is_empty() {
        return parse_text(text, dialect);
    }
    let budget = Budget::default();
    let stack = Stack {
        path,
        up: None,
        depth: 0,
    };
    let embedding = Embedding {
        embeds,
        stack: &stack,
        budget: &budget,
        dialect,
    };
    guard::catch(std::panic::AssertUnwindSafe(|| {
        markdown(text, dialect, Some(embedding))
    }))
    .flatten()
    .unwrap_or_else(|| super::file::code_of(text.clone(), None))
}

/// A note's whole lines parsed alone, from the start of one of its top-level blocks, as the note
/// reads them there (RLD-004): past its front matter, so none is read here, and without embeds.
/// `None` where the parser panics, which a reload takes for a whole parse. The caller has made sure
/// no `%%` comment is in an Obsidian note, and no line ends in a `\r` alone.
pub(super) fn slice(text: &str, dialect: Dialect) -> Option<Doc> {
    let how = How {
        obsidian: matches!(dialect, Dialect::Obsidian { .. }),
        line_breaks: dialect.line_breaks(),
        ..How::default()
    };
    let text = Text::from(text);
    guard::catch(std::panic::AssertUnwindSafe(|| whole(&text, &how, None)))
}

/// The most bytes a note may have, just under 1 GiB: a longer one shows as plain. A line inside a container keeps
/// what is left of a split tab in the top two bits of where it ends ([`blocks::Seg`]).
const MAX_NOTE: usize = (1 << 30) - 1;

/// How a note is read, once its dialect and what it opens with are known.
#[derive(Clone, Copy, Default)]
struct How<'e> {
    /// Obsidian's dialect, or an Excalidraw drawing's.
    obsidian: bool,
    line_breaks: bool,
    /// An Excalidraw drawing: a notice stands for what comes before [`How::front`] (OBS-015).
    drawing: bool,
    /// Where its markdown starts, past its front matter.
    front: usize,
    embedding: Option<Embedding<'e>>,
}

/// [`parse_text`], or `None` for a note too long.
///
/// In Obsidian's dialect, its `%%comments%%` go first (OBS-004), their line ends kept: what's
/// parsed is the note without them, its lines numbered as the note's. A `%%` in code opens none, the code
/// as the note reads as written: a note whose `%%`s all look like code is that reading unless it finds a
/// comment, and any other is read for its code alone first (PAR-021). The markdown starts past the note's
/// front matter (found by [`front`]; with a blank line after its `---` in that dialect, OBS-011), which is
/// read into the note's first block, its properties (ADR-46).
fn markdown(text: &Text, dialect: Dialect, embedding: Option<Embedding<'_>>) -> Option<Doc> {
    if text.len() > MAX_NOTE {
        return None;
    }
    // the front matter as Obsidian reads it, taken below as the dialect does; an Excalidraw
    // drawing's makes the note Obsidian's, cut where the drawing's data starts (OBS-015)
    let read = front::read(text, true);
    let drawing = (read.as_ref())
        .filter(|f| f.excalidraw)
        .map(|f| front::drawing(text, f));
    let cut;
    let shown = match &drawing {
        Some(d) => {
            cut = Text::from(&text[..d.end]);
            &cut
        }
        None => text,
    };
    let obsidian = matches!(dialect, Dialect::Obsidian { .. }) || drawing.is_some();
    // where the front matter ends, as the dialect takes it; comments start past it, which keeps
    // its place
    let matter = read.filter(|f| f.taken(obsidian)).map_or(0, |f| f.end);
    let how = How {
        obsidian,
        // a drawing's text elements keep their lines, as Obsidian's default does
        line_breaks: match dialect {
            Dialect::Obsidian { .. } => dialect.line_breaks(),
            Dialect::CommonMark => drawing.is_some(),
        },
        drawing: drawing.is_some(),
        front: drawing.as_ref().map_or(matter, |d| d.start),
        embedding,
    };
    if !obsidian || !comments::any(shown) {
        return Some(whole(shown, &how, None));
    }
    let comments = match drawing.is_none() && comments::look_like_code(shown, matter) {
        true => {
            // what the notes transcluded took is given back where this reading isn't the one
            let spent = embedding.map(|e| e.budget.spent.get());
            let mut code = Vec::new();
            let doc = whole(shown, &how, Some(&mut code));
            let comments = comments::find(shown, &before(how.front, code));
            if comments.is_empty() {
                return Some(doc);
            }
            if let Some((e, spent)) = embedding.zip(spent) {
                e.budget.spent.set(spent);
            }
            comments
        }
        false => {
            let mut code = Vec::new();
            let plain = How {
                drawing: false,
                embedding: None,
                ..how
            };
            whole(shown, &plain, Some(&mut code));
            comments::find(shown, &before(how.front, code))
        }
    };
    if comments.is_empty() {
        return Some(whole(shown, &how, None));
    }
    let uncommented = Text::from(comments::strip(shown, &comments)?);
    Some(whole(&uncommented, &how, None))
}

/// A note's `code`, what is before its markdown, up to `front`, first: a `%%` in either opens no comment.
fn before(front: usize, mut code: Vec<Range<usize>>) -> Vec<Range<usize>> {
    code.insert(0, 0..front);
    code
}

/// Where the code and math of `text` are, past its front matter up to `front`, as an Obsidian note reads as
/// written.
#[cfg(test)]
pub(super) fn code_of(text: &str, front: usize) -> Vec<Range<usize>> {
    let mut code = Vec::new();
    let how = How {
        obsidian: true,
        front,
        ..How::default()
    };
    whole(&text.into(), &how, Some(&mut code));
    before(front, code)
}

/// `text` parsed as `how` says; where its code and math are, into `code`.
fn whole(text: &Text, how: &How<'_>, code: Option<&mut Vec<Range<usize>>>) -> Doc {
    let ix = index::index(text);
    if ix.returns && lone_returns(text) {
        return returned(text, how, code);
    }
    let recs = blocks::blocks(text, &ix, how.front);
    let mut b = Build::new(how.note(text, &ix, &recs), Kept::default(), Doc::default());
    if code.is_some() {
        b.find_code();
    }
    how.start(&mut b);
    b.all();
    if let Some(code) = code {
        *code = b.found_code();
    }
    let (mut doc, _) = b.finish();
    doc.runs.shrink_to_fit();
    doc.blocks.shrink_to_fit();
    doc.text.note = text.clone();
    doc.line_starts = ix.starts;
    doc.line_starts.pop();
    doc
}

impl How<'_> {
    fn note<'a>(&'a self, text: &'a str, ix: &'a Index, recs: &'a Blocks) -> Note<'a> {
        Note {
            text,
            ix,
            recs,
            obsidian: self.obsidian,
            line_breaks: self.line_breaks,
            embedding: self.embedding,
        }
    }

    /// What a note shows before its markdown.
    fn start(&self, b: &mut Build<'_>) {
        if self.drawing {
            b.drawing(self.front);
        } else if self.front > 0 {
            b.properties();
        }
    }
}

/// Whether `text` holds a `\r` not before a `\n`: an old Mac's line end.
fn lone_returns(text: &str) -> bool {
    let b = text.as_bytes();
    memchr::memchr_iter(b'\r', b).any(|at| b.get(at + 1) != Some(&b'\n'))
}

/// [`whole`] of a text with a `\r` that ends a line alone, as CommonMark has it and the document's lines
/// (git's, an editor's) don't: parsed with a newline for each, every place in the text the same, and the
/// lines numbered as they were.
#[cold]
fn returned(text: &Text, how: &How<'_>, code: Option<&mut Vec<Range<usize>>>) -> Doc {
    let mut lines = String::with_capacity(text.len());
    let mut rest = &**text;
    while let Some(at) = memchr::memchr(b'\r', rest.as_bytes()) {
        let (line, after) = rest.split_at(at);
        lines.push_str(line);
        lines.push(if after[1..].starts_with('\n') {
            '\r'
        } else {
            '\n'
        });
        rest = &after[1..];
    }
    lines.push_str(rest);
    // the notes an embed names have lines of their own, which the numbering below isn't of
    let how = How {
        embedding: None,
        ..*how
    };
    let mut doc = whole(&lines.into(), &how, code);
    let starts = super::lines::line_starts(text);
    let read = std::mem::replace(&mut doc.line_starts, starts);
    // each line read, as the text's lines have it: they come in order
    let mut line = 0;
    let written: Vec<u32> = read
        .iter()
        .map(|&s| {
            while doc.line_starts.get(line).is_some_and(|&start| start <= s) {
                line += 1;
            }
            line as u32
        })
        .collect();
    let of = |line: u32| match line {
        0 => 0,
        _ => (written.get(line as usize - 1).or(written.last())).map_or(line, |&l| l),
    };
    doc.each_line(&of);
    doc
}

/// A note's first blocks, its document as far as line `lines` at least, and the rest to go on with
/// ([`Rest::finish`]); `None` for a note shown whole, and for one that can't be stopped in: Obsidian's `%%`
/// comments are found in all of it. What is left may turn out to show nothing: `[]()`, or tags alone. The
/// head's blocks, runs and links are the first of the whole document's, ids and all, and so are its lines,
/// the whole note's; a footnote defined in it but not referred to yet may still change its number. The note must
/// have no embeds to transclude.
pub fn parse_head(text: &Text, dialect: Dialect, lines: u32) -> (Doc, Option<Rest>) {
    let head = || {
        let read = front::read(text, true);
        let obsidian = matches!(dialect, Dialect::Obsidian { .. });
        if text.len() > MAX_NOTE
            || read.as_ref().is_some_and(|f| f.excalidraw)
            || obsidian && comments::any(text)
        {
            return None;
        }
        let mut ix = index::index(text);
        if ix.returns && lone_returns(text) {
            return None;
        }
        let how = How {
            obsidian,
            line_breaks: dialect.line_breaks(),
            front: read.filter(|f| f.taken(obsidian)).map_or(0, |f| f.end),
            ..How::default()
        };
        let recs = blocks::blocks(text, &ix, how.front);
        let mut b = Build::new(how.note(text, &ix, &recs), Kept::default(), Doc::default());
        how.start(&mut b);
        let more = b.until(lines);
        let (mut doc, kept) = b.finish();
        doc.text.note = text.clone();
        // the lines are the document's from here on, lent back to finish with: 200 KB of XL's not copied
        doc.line_starts = std::mem::take(&mut ix.starts);
        doc.line_starts.pop();
        let rest = more.then(|| Rest {
            text: text.clone(),
            obsidian,
            line_breaks: how.line_breaks,
            ix,
            recs,
            kept,
        });
        Some((doc, rest))
    };
    match guard::catch(head).flatten() {
        Some(head) => head,
        None => (parse_text(text, dialect), None),
    }
}

#[cfg(test)]
thread_local! {
    /// Makes [`Rest::finish`] panic, for the tests of what shows then.
    pub(crate) static PANICS: Cell<bool> = const { Cell::new(false) };
}

/// What is left to read of a note after [`parse_head`].
pub struct Rest {
    text: Text,
    obsidian: bool,
    line_breaks: bool,
    /// Its lines' starts are the document's until it's finished.
    ix: Index,
    recs: Blocks,
    kept: Kept,
}

impl Rest {
    /// Whether a heading of the first level is left to read, wherever it is nested: the note's properties'
    /// title doesn't head it then ([`Doc::title`]), which its head alone can't tell.
    pub fn has_h1(&self) -> bool {
        (self.recs.recs[self.kept.rec..].iter())
            .any(|r| matches!(r.kind, blocks::K::Atx | blocks::K::Setext) && r.x == 1)
    }

    /// `doc`, the document [`parse_head`] gave, made the whole note's: what it held stays where it was, but
    /// for the footnotes' place, its last block. False where the parser panics: all of the note shows as plain
    /// then, and nothing of what `doc` held is left.
    pub fn finish(mut self, doc: &mut Doc) -> bool {
        let text = self.text.clone();
        let head = Cell::new(Some(std::mem::take(doc)));
        let rest = std::panic::AssertUnwindSafe(|| {
            #[cfg(test)]
            assert!(!PANICS.get(), "a test's");
            let mut head = head.take()?;
            let note = std::mem::take(&mut head.text.note);
            self.ix.starts = std::mem::take(&mut head.line_starts);
            self.ix.starts.push(self.text.len() as u32);
            let how = How {
                obsidian: self.obsidian,
                line_breaks: self.line_breaks,
                ..How::default()
            };
            let note_read = how.note(&self.text, &self.ix, &self.recs);
            let mut b = Build::new(note_read, self.kept, head);
            b.all();
            let (mut whole, _) = b.finish();
            whole.runs.shrink_to_fit();
            whole.blocks.shrink_to_fit();
            whole.text.note = note;
            whole.line_starts = self.ix.starts;
            whole.line_starts.pop();
            Some(whole)
        });
        let whole = guard::catch(rest).flatten();
        let went_on = whole.is_some();
        *doc = whole.unwrap_or_else(|| super::file::code_of(text, None));
        went_on
    }
}

impl Doc {
    /// Its text all in what was added, its note empty: what a document that takes its runs needs.
    pub(super) fn add_note(&mut self) {
        let DocText { note, mut added } = std::mem::take(&mut self.text);
        let ranges = (self.runs.iter_mut().map(|r| &mut r.text)).chain(&mut self.math);
        for r in ranges.filter(|r| !r.is_added()) {
            let text = &note[r.start as usize..r.end as usize];
            *r = super::text::added(&mut added, text);
        }
        self.text.added = added;
    }

    /// Every source line it holds made `of` it.
    fn each_line(&mut self, of: &impl Fn(u32) -> u32) {
        fn blocks(all: &mut [super::Block], of: &impl Fn(u32) -> u32) {
            let range = |r: &mut LineRange| (r.start, r.end) = (of(r.start), of(r.end));
            for b in all {
                range(&mut b.src);
                match &mut b.kind {
                    super::BlockKind::List(list) => {
                        for item in &mut list.items {
                            range(&mut item.src);
                            blocks(&mut item.blocks, of);
                        }
                    }
                    super::BlockKind::Quote { blocks: inner, .. } => blocks(inner, of),
                    super::BlockKind::Code(code) => code.first_line = of(code.first_line),
                    super::BlockKind::Table(table) => {
                        for row in std::iter::once(&mut table.header).chain(&mut table.rows) {
                            range(&mut row.src);
                        }
                    }
                    super::BlockKind::Properties(p) => {
                        p.rows.iter_mut().for_each(|row| range(&mut row.src));
                        p.source.first_line = of(p.source.first_line);
                    }
                    _ => {}
                }
            }
        }
        blocks(&mut self.blocks, of);
        for note in &mut self.footnotes {
            (note.src.start, note.src.end) = (of(note.src.start), of(note.src.end));
            blocks(&mut note.blocks, of);
        }
        self.links
            .iter_mut()
            .for_each(|l| l.src_line = of(l.src_line));
        self.runs
            .iter_mut()
            .for_each(|r| r.src_line = of(r.src_line));
        for a in &mut self.anchors {
            if let super::AnchorKind::Block { lines, .. } = &mut a.kind {
                (lines.start, lines.end) = (of(lines.start), of(lines.end));
            }
        }
    }
}
