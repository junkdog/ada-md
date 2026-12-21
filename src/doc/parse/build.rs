//! Stage 3: the records into ada's blocks, their text into runs.

use crate::doc::lines::code_line_count;
use crate::doc::slug::{Slugger, github};
use crate::doc::{
    Anchor, AnchorKind, Block, BlockKind, Callout, CalloutKind, CodeBlock, Doc, Embedded, Fold,
    FootnoteId, InlineStyle, Inlines, LineRange, List, ListItem, Run, RunKind, Slots, Table,
    TableRow, Task, TextRange, UnitId, content_hash, diagram, fence_language, tex,
};
use crate::text::Text;

use super::blocks::{Blocks, K, PLAIN, Rec, Seg};
use super::graft::Embedding;
use super::index::{Index, marks_of};
use super::inline::{Display, Displays, Inline, Scratch, Source, next};
use super::out::Out;
use super::scan;

/// A note's first two stages, and how it is read.
#[derive(Clone, Copy)]
pub struct Note<'a> {
    pub text: &'a str,
    pub ix: &'a Index,
    pub recs: &'a Blocks,
    /// Obsidian's dialect, or a drawing's: tags are styled, block ids hidden (ADR-45).
    pub obsidian: bool,
    /// A single newline breaks the line (OBS-001).
    pub line_breaks: bool,
    pub embedding: Option<Embedding<'a>>,
}

/// What a [`Build`] that stopped goes on with, past what is in the document it gave
/// ([`Build::until`]).
#[derive(Default)]
pub struct Kept {
    /// The next record.
    pub rec: usize,
    caret: usize,
    ids: std::collections::HashMap<Box<str>, FootnoteId, foldhash::fast::FixedState>,
    order: Vec<FootnoteId>,
    /// `None` before the first record: a note's own length.
    expansion: Option<usize>,
    slugs: Slugger,
}

pub struct Build<'a> {
    pub note: Note<'a>,
    pub out: Out<'a>,
    s: Scratch,
    /// The lines of a top-level paragraph, their blanks off.
    plain: Vec<Seg>,
    open: Vec<Open>,
    pub blocks: Vec<Block>,
    items: Vec<ListItem>,
    pub anchors: Vec<Anchor>,
    slugs: Slugger,
    pub embedded: Vec<Embedded>,
    rec: usize,
    /// The first of [`Index::carets`] not before the last paragraph read.
    caret: usize,
    pub tables: u32,
    pub codes: u32,
    pub units: UnitId,
}

/// A container being read: its record, what to go on with after it, and what its kind keeps.
struct Open {
    rec: Rec,
    /// The blocks, or for a list the items, read before it in what it is in.
    blocks: Vec<Block>,
    items: Vec<ListItem>,
    callout: Option<Callout>,
    /// A list with a paragraph right in an item of it, as only a loose one has.
    spaced: bool,
    note: FootnoteId,
}

/// The most cells a table's short rows are filled up with: a wide header over many rows of one `|` each
/// would be a table as long as the one times the other. (pulldown-cmark's and md4c's limit too.)
const FILLED: usize = 1 << 18;

/// Links copy as many bytes of their definitions as the note has, or this.
const EXPANSION: usize = 100_000;

/// The first search unit of `block`, by which layout finds the row a block id names (OBS-009):
/// none for a block without text of its own, as a rule.
fn first_unit(block: &Block) -> Option<UnitId> {
    match &block.kind {
        BlockKind::Heading { inlines, .. }
        | BlockKind::Paragraph(inlines)
        | BlockKind::Math(inlines) => Some(inlines.unit),
        BlockKind::List(list) => {
            (list.items.iter()).find_map(|i| i.blocks.iter().find_map(first_unit))
        }
        BlockKind::Quote { callout, blocks } => match callout {
            Some(c) => Some(c.title.unit),
            None => blocks.iter().find_map(first_unit),
        },
        BlockKind::Code(code) => Some(code.first_unit),
        BlockKind::Table(table) => table.cells.first().map(|c| c.unit),
        BlockKind::Image { unit, .. } => Some(*unit),
        BlockKind::Embed(e) => Some(e.title.unit),
        BlockKind::Rule
        | BlockKind::Html(_)
        | BlockKind::FootnoteDefs
        | BlockKind::Properties(_) => None,
    }
}

fn lines(r: &Rec) -> LineRange {
    LineRange::new(r.line + 1, r.end + 1)
}

/// Lines `from..=to`, the blanks before each off: as stage 2 wrote them from `seg` on, or read into
/// `plain`.
fn lines_at<'b>(
    note: Note<'b>,
    (from, to, seg): (u32, u32, u32),
    plain: &'b mut Vec<Seg>,
) -> &'b [Seg] {
    if seg != PLAIN {
        return &note.recs.segs[seg as usize..(seg + to - from) as usize + 1];
    }
    let b = note.text.as_bytes();
    plain.clear();
    for w in note.ix.starts[from as usize..to as usize + 2].windows(2) {
        let (mut s, mut e) = (w[0] as usize, w[1] as usize);
        if e > s && b[e - 1] == b'\n' {
            e -= 1;
        }
        if e > s && b[e - 1] == b'\r' {
            e -= 1;
        }
        while s < e && matches!(b[s], b' ' | b'\t') {
            s += 1;
        }
        plain.push(Seg(s as u32, e as u32));
    }
    plain
}

/// `list` taken, an empty one of room `n` left. Its three words are read one by one: the last was just
/// written, and two read at once would wait for it.
#[inline(always)]
fn taken<T>(list: &mut Vec<T>, n: usize) -> Vec<T> {
    let mut out = std::mem::MaybeUninit::<Vec<T>>::uninit();
    // SAFETY: a `Vec` is three words, copied whole; the one copied is forgotten by the write after. They are read
    // as pointers, which one of them is: read as a number, it would lead nowhere (Miri)
    unsafe {
        let (from, to) = (
            std::ptr::from_ref(list).cast::<*mut ()>(),
            out.as_mut_ptr().cast::<*mut ()>(),
        );
        for i in 0..size_of::<Vec<T>>() / size_of::<*mut ()>() {
            to.add(i).write(from.add(i).read_volatile());
        }
        std::ptr::write(list, Vec::with_capacity(n));
        out.assume_init()
    }
}

pub fn is_break(run: &Run) -> bool {
    matches!(run.kind(), RunKind::SoftBreak | RunKind::HardBreak)
}

impl<'a> Build<'a> {
    /// What reads `note`'s records from where `kept` has it on, into `doc`.
    pub fn new(note: Note<'a>, kept: Kept, doc: Doc) -> Self {
        let fresh = kept.expansion.is_none();
        let mut b = Build {
            note,
            out: Out {
                note: note.text,
                added: doc.text.added,
                runs: doc.runs,
                links: doc.links,
                math: doc.math,
                footnotes: doc.footnotes,
                ids: kept.ids,
                order: kept.order,
                expansion: kept
                    .expansion
                    .unwrap_or_else(|| note.text.len().max(EXPANSION)),
            },
            s: Scratch::default(),
            plain: Vec::new(),
            open: Vec::new(),
            blocks: doc.blocks,
            items: Vec::new(),
            anchors: doc.anchors,
            slugs: kept.slugs,
            embedded: doc.embedded,
            rec: kept.rec,
            caret: kept.caret,
            tables: doc.table_count,
            codes: doc.code_count,
            units: doc.unit_count,
        };
        if fresh {
            b.blocks.reserve_exact(note.recs.top + 2);
        } else {
            // the place of the footnotes is the document's last block
            let footnotes = |b: &mut Block| matches!(b.kind, BlockKind::FootnoteDefs);
            b.blocks.pop_if(footnotes);
        }
        b
    }

    /// Keep where the note's code and math are, for [`Build::found_code`].
    pub fn find_code(&mut self) {
        self.s.code = Some(Vec::new());
    }

    /// The note's code and math, in order.
    pub fn found_code(&mut self) -> Vec<std::ops::Range<usize>> {
        let mut code = self.s.code.take().unwrap_or_default();
        code.sort_unstable_by_key(|r| r.start);
        code
    }

    /// Read every record.
    pub fn all(&mut self) {
        // a run every 16 to 25 bytes; room never touched costs nothing
        self.out.runs.reserve(self.note.text.len() / 20 + 16);
        while self.rec < self.note.recs.recs.len() {
            self.rec(self.rec);
            self.rec += 1;
        }
    }

    /// Read records up to a top-level block that starts past the first `lines` lines; whether any is left.
    pub fn until(&mut self, lines: u32) -> bool {
        while let Some(r) = self.note.recs.recs.get(self.rec) {
            if r.line >= lines && self.open.is_empty() && !self.names_before(r) {
                return true;
            }
            self.rec(self.rec);
            self.rec += 1;
        }
        false
    }

    /// Whether `r` may be a block id alone, which names the block before it: that one may still change.
    fn names_before(&self, r: &Rec) -> bool {
        let line = &self.note.text[self.note.ix.starts[r.line as usize] as usize..];
        line.trim_start_matches([' ', '\t']).starts_with('^')
    }

    /// The runs of `lines`, whose first is line `first` (from 1), put at the end of the document's:
    /// where they start.
    #[inline(always)]
    fn inlines(&mut self, lines: &[Seg], first: u32) -> usize {
        let start = self.out.runs.len();
        // a line without markup, as most cells and many items are, is one run
        if let &[Seg(from, to)] = lines
            && from < to
            && !scan::ws(self.note.text.as_bytes()[to as usize - 1])
            && next(&self.note.ix.marks, from as usize, to as usize, |w| w.any) >= to as usize
        {
            let text = TextRange {
                start: from,
                end: to,
            };
            let run = Run::new(text, InlineStyle::NONE, None, first, RunKind::Text);
            self.out.runs.push(run);
            return start;
        }
        let source = Source {
            text: self.note.text,
            marks: &self.note.ix.marks,
            base: 0,
        };
        self.inlines_of(source, lines, first);
        start
    }

    fn inlines_of(&mut self, src: Source<'_>, lines: &[Seg], first: u32) {
        Inline {
            src,
            lines,
            first,
            blocks: self.note.recs,
            soft: match self.note.line_breaks {
                true => RunKind::HardBreak,
                false => RunKind::SoftBreak,
            },
            out: &mut self.out,
            s: &mut self.s,
        }
        .read();
    }

    /// The runs from `start` on, whole, as a block or a cell holds them: their highlights and tags found.
    #[inline(always)]
    pub fn slots(&mut self, start: usize) -> Slots {
        if self.s.lit {
            self.out.highlight(start);
            self.s.lit = false;
        }
        if self.note.obsidian {
            self.out.tags(start);
        }
        Slots {
            start: start as u32,
            end: self.out.runs.len() as u32,
        }
    }

    pub fn unit(&mut self) -> UnitId {
        self.units += 1;
        self.units - 1
    }

    /// `rec` opened: what is read from here on is its own.
    fn open(&mut self, rec: Rec) -> &mut Open {
        let blocks = match rec.kind {
            K::List => Vec::new(),
            K::Foot => taken(&mut self.blocks, 0),
            _ => taken(&mut self.blocks, rec.b as usize),
        };
        let items = match rec.kind {
            K::List => taken(&mut self.items, rec.b as usize / 2),
            _ => Vec::new(),
        };
        self.open.reserve(1);
        // SAFETY: there is room for one more, and every field of it is written
        unsafe {
            let at = self.open.as_mut_ptr().add(self.open.len());
            (&raw mut (*at).rec).write(rec);
            (&raw mut (*at).blocks).write(blocks);
            (&raw mut (*at).items).write(items);
            (&raw mut (*at).callout).write(None);
            (&raw mut (*at).spaced).write(false);
            (&raw mut (*at).note).write(0);
            self.open.set_len(self.open.len() + 1);
            &mut *at
        }
    }

    /// The innermost container, a list apart, closed: what it held, and the blocks before it gone on with.
    fn closed(&mut self) -> (Open, Vec<Block>) {
        let mut open = self
            .open
            .pop()
            .expect("a container's end is after its start");
        let before = std::mem::take(&mut open.blocks);
        let held = std::mem::replace(&mut self.blocks, before);
        (open, held)
    }

    /// A block added to those of what is open. Written a field at a time where it goes: put together
    /// first, it is read back before its parts have arrived.
    #[inline(always)]
    pub fn put(&mut self, kind: impl FnOnce() -> BlockKind, src: LineRange) {
        self.blocks.reserve(1);
        // SAFETY: there is room for one more, and every field of it is written
        unsafe {
            let at = self.blocks.as_mut_ptr().add(self.blocks.len());
            (&raw mut (*at).kind).write(kind());
            (&raw mut (*at).src.start).write(src.start);
            (&raw mut (*at).src.end).write(src.end);
            self.blocks.set_len(self.blocks.len() + 1);
        }
    }

    fn rec(&mut self, i: usize) {
        let note = self.note;
        let r = note.recs.recs[i];
        let src = lines(&r);
        match r.kind {
            K::Para => self.paragraph(&r),
            K::Atx => {
                let start = self.inlines(&[Seg(r.a, r.b)], r.line + 1);
                self.heading(r.x, start, src);
            }
            K::Setext => {
                let mut plain = std::mem::take(&mut self.plain);
                let lines = lines_at(note, (r.line, r.end - 1, r.a), &mut plain);
                let start = self.inlines(lines, r.line + 1);
                self.plain = plain;
                self.heading(r.x, start, src);
            }
            K::Fence => {
                let (from, to) = note.recs.infos[r.b as usize];
                let info = scan::unescape(&note.text[from as usize..to as usize]);
                let count = r.end - r.line - u32::from(r.x);
                let kind = self.code(fence_language(&info), (r.line + 1, count, r.a), true);
                self.found(&r);
                self.put(move || kind, src);
            }
            K::Code => {
                let kind = self.code(None, (r.line, r.end - r.line + 1, r.a), false);
                self.found(&r);
                self.put(move || kind, src);
            }
            K::Html => {
                let html = self.verbatim(r.line, r.end - r.line + 1, r.a);
                let html = html.trim();
                if html.is_empty() || html.starts_with("<!--") && html.ends_with("-->") {
                    return;
                }
                let html = html.into();
                self.put(move || BlockKind::Html(html), src);
            }
            K::Rule => self.put(|| BlockKind::Rule, src),
            K::Table => {
                let kind = self.table(&r);
                self.put(move || kind, src);
            }
            K::Quote => {
                // GitHub's form, alone on its line: the title is the kind's name
                let callout = (r.x != 0).then(|| {
                    let name = scan::ALERTS[r.x as usize - 1];
                    Callout {
                        kind: CalloutKind::of(name, note.obsidian),
                        title: self.name(name, r.line + 1),
                        fold: None,
                    }
                });
                self.open(r).callout = callout;
            }
            K::List | K::Item => {
                self.open(r);
            }
            K::Foot => {
                let label = &note.text[r.a as usize..r.b as usize];
                let id = self.out.footnote(label, scan::label_key(label));
                self.open(r).note = id;
            }
            K::QuoteEnd => {
                let (open, blocks) = self.closed();
                let callout = open.callout;
                self.put(move || BlockKind::Quote { callout, blocks }, src);
            }
            K::ListEnd => {
                // the blocks before a list wait where they are: its items hold theirs
                let open = self.open.pop().expect("a list's end is after its start");
                let items = std::mem::replace(&mut self.items, open.items);
                let list = List {
                    start: (open.rec.b % 2 == 1).then_some(open.rec.a),
                    tight: !open.spaced,
                    items,
                };
                self.put(move || BlockKind::List(list), src);
            }
            K::ItemEnd => {
                let (open, blocks) = self.closed();
                let task = match open.rec.x {
                    0 => None,
                    b' ' => Some(Task::Open),
                    b'x' => Some(Task::Done),
                    c => Some(Task::Status(char::from(c))),
                };
                self.items.reserve(1);
                // SAFETY: there is room for one more, and every field of it is written
                unsafe {
                    let at = self.items.as_mut_ptr().add(self.items.len());
                    (&raw mut (*at).task).write(task);
                    (&raw mut (*at).blocks).write(blocks);
                    (&raw mut (*at).src.start).write(src.start);
                    (&raw mut (*at).src.end).write(src.end);
                    self.items.set_len(self.items.len() + 1);
                }
            }
            K::FootEnd => {
                let (open, blocks) = self.closed();
                let label = self.out.footnotes[open.note as usize].label.clone();
                let slug = github(&format!("fn-{label}"));
                let anchor = self.anchor(slug, label, AnchorKind::Footnote(open.note));
                let note = &mut self.out.footnotes[open.note as usize];
                note.anchor = Some(anchor);
                note.blocks = blocks;
                note.src = src;
            }
        }
    }

    /// An anchor added, its slug told apart from those before it.
    fn anchor(&mut self, slug: String, text: Box<str>, kind: AnchorKind) -> u32 {
        self.anchors.push(Anchor {
            slug: slug.into(),
            text,
            kind,
        });
        let at = self.anchors.len() - 1;
        self.slugs.tell_apart(&mut self.anchors, at);
        at as u32
    }

    /// The code or math block of `r` noted, its fences too, where that is asked.
    fn found(&mut self, r: &Rec) {
        if let Some(code) = &mut self.s.code {
            let starts = &self.note.ix.starts;
            code.push(starts[r.line as usize] as usize..starts[r.end as usize + 1] as usize);
        }
    }

    fn heading(&mut self, level: u8, start: usize, src: LineRange) {
        let inlines = Inlines {
            runs: self.slots(start),
            unit: self.unit(),
        };
        let text: Box<str> = match inlines.runs.of(&self.out.runs) {
            [run] if run.is_text() => self.out.of(run.text).into(),
            runs => {
                let mut text = String::new();
                for run in runs {
                    match run.kind() {
                        RunKind::SoftBreak | RunKind::HardBreak => text.push(' '),
                        RunKind::FootnoteRef(_) => {}
                        _ => text.push_str(self.out.of(run.text)),
                    }
                }
                text.into()
            }
        };
        let anchor = self.anchor(github(&text), text, AnchorKind::Heading(level));
        self.put(
            move || BlockKind::Heading {
                level,
                inlines,
                anchor,
            },
            src,
        );
    }

    /// A kind's `name` in title case, as Obsidian shows a callout without a title of its own.
    fn name(&mut self, name: &str, line: u32) -> Inlines {
        let mut title = name.to_ascii_lowercase();
        title[..1.min(name.len())].make_ascii_uppercase();
        let text = self.out.add(&title);
        let start = self.out.runs.len();
        let run = Run::new(text, InlineStyle::NONE, None, line, RunKind::Text);
        self.out.runs.push(run);
        Inlines {
            runs: self.slots(start),
            unit: self.unit(),
        }
    }

    fn paragraph(&mut self, r: &Rec) {
        let mut plain = std::mem::take(&mut self.plain);
        let mut lines = lines_at(self.note, (r.line, r.end, r.a), &mut plain);
        let mut first = r.line + 1;
        // in a tight item, the lines its runs are on
        let n = self.open.len();
        let mut tight = false;
        if let [.., list, item] = &mut self.open[..]
            && item.rec.kind == K::Item
        {
            tight = list.rec.x == 0;
            list.spaced |= !tight;
        } else if let Some(quote) = self.open.last()
            && quote.rec.kind == K::Quote
            && quote.callout.is_none()
            && quote.rec.line == r.line
            && self.blocks.is_empty()
            && let Some(callout) = self.callout(lines[0], first)
        {
            self.open[n - 1].callout = Some(callout);
            lines = &lines[1..];
            if lines.is_empty() {
                self.plain = plain;
                return;
            }
            first += 1;
        }
        // a block id needs a `^` on the paragraph's lines, and few have one
        let (carets, starts) = (&self.note.ix.carets, &self.note.ix.starts);
        while carets
            .get(self.caret)
            .is_some_and(|&at| at < starts[r.line as usize])
        {
            self.caret += 1;
        }
        let caret = (carets.get(self.caret)).is_some_and(|&at| at < starts[r.end as usize + 1]);
        self.s.math = match tight {
            true => Displays::PastText,
            false => Displays::Apart,
        };
        let start = self.inlines(lines, first);
        self.s.math = Displays::Inline;
        self.plain = plain;
        let src = LineRange::new(first, r.end + 1);
        match self.s.displays.is_empty() {
            true => self.close(start, src, (tight, caret)),
            false => self.split(start, src, (tight, caret)),
        }
    }

    /// A paragraph around display math (OBS-003), its runs from `start` on: its parts, each a paragraph of
    /// its own without the breaks at its ends, and the math between.
    #[cold]
    fn split(&mut self, start: usize, src: LineRange, how: (bool, bool)) {
        let lit = std::mem::take(&mut self.s.lit);
        let displays = std::mem::take(&mut self.s.displays);
        let all = self.out.runs.split_off(start);
        let mut line = src.start;
        let part = |b: &mut Self, part: &[Run], line: u32, end: Option<u32>| {
            let from = part.iter().position(|r| !is_break(r)).unwrap_or(part.len());
            let to = part
                .iter()
                .rposition(|r| !is_break(r))
                .map_or(from, |i| i + 1);
            let part = &part[from..to];
            let (Some(first), Some(last)) = (part.first(), part.last()) else {
                return;
            };
            let start = b.out.runs.len();
            b.out.runs.extend_from_slice(part);
            b.s.lit = lit;
            let from = first.src_line.max(line);
            b.close(
                start,
                LineRange::new(from, end.unwrap_or(last.src_line)),
                how,
            );
            b.s.lit = false;
        };
        let mut from = 0;
        for (i, d) in displays.iter().enumerate() {
            // one a link took is text there
            let place = Display::place(i);
            let Some(at) = all[from..].iter().position(|r| r.kind() == place) else {
                continue;
            };
            part(self, &all[from..from + at], line, None);
            self.display(&d.tex, LineRange::new(d.from, d.to));
            (from, line) = (from + at + 1, d.to);
        }
        part(self, &all[from..], line, Some(src.end));
    }

    /// `$$…$$` (OBS-003): typeset as Unicode, a block of its rows set centered; else the TeX as
    /// written, a block of its own lines labeled `math`, as a ```` ```math ```` fence shows.
    fn display(&mut self, tex: &str, src: LineRange) {
        let Some(rows) = tex::display(tex) else {
            let body = tex.strip_prefix('\n').unwrap_or(tex);
            let first = src.start + u32::from(body.len() < tex.len());
            let body = body.strip_suffix('\n').unwrap_or(body);
            let count = code_line_count(body) as u32;
            let code = self.code_of(Some("math".into()), body, (first, count), false);
            return self.put(move || BlockKind::Code(Box::new(code)), src);
        };
        let start = self.out.runs.len();
        let mut last = None;
        // the lines before the last row's TeX, counted on from there: rows come in source order, and
        // counting from the block's start each row was quadratic in a tall block (PAR-013)
        let (mut counted, mut lines) = (0, 0);
        for row in &rows {
            let at = row.tex.start.min(tex.len());
            if at < counted || !tex.is_char_boundary(at) {
                (counted, lines) = (0, 0);
            }
            if let Some(between) = tex.get(counted..at) {
                lines += between.matches('\n').count();
                counted = at;
            }
            let line = src.start + lines as u32;
            if last.is_some() {
                let (text, kind) = (TextRange::default(), RunKind::HardBreak);
                (self.out.runs).push(Run::new(text, InlineStyle::NONE, None, line, kind));
            }
            // the rows of one line (a matrix's) share its TeX
            if last != Some(&row.tex) {
                let range = self.out.add(tex.get(row.tex.clone()).unwrap_or(tex));
                self.out.math.push(range);
                last = Some(&row.tex);
            }
            let text = self.out.add(&row.text);
            let kind = RunKind::Math(self.out.math.len() as u32 - 1);
            (self.out.runs).push(Run::new(text, InlineStyle::NONE, None, line, kind));
        }
        let inlines = Inlines {
            runs: Slots {
                start: start as u32,
                end: self.out.runs.len() as u32,
            },
            unit: self.unit(),
        };
        self.put(move || BlockKind::Math(inlines), src);
    }

    /// The paragraph whose runs, the last ones, start at `start`: `tight` in a tight item, where it has the
    /// lines its runs are on, and with a `^` on its lines where `caret`.
    #[inline(always)]
    fn close(&mut self, start: usize, src: LineRange, (tight, caret): (bool, bool)) {
        if caret && let Some(id) = self.block_id(start) {
            return self.close_named(start, src, tight, id);
        }
        let Some((first, last)) = self.out.runs[start..].first().zip(self.out.runs.last()) else {
            return;
        };
        let src = match tight {
            true => LineRange::new(first.src_line, last.src_line),
            false => src,
        };
        self.shown(start, src);
    }

    /// The runs from `start` on as a block: the note or the image they hold alone, else a paragraph.
    #[inline(always)]
    fn shown(&mut self, start: usize, src: LineRange) {
        // text that starts with printable ASCII, not a blank, as nearly every paragraph's does, is neither
        let first = self.out.runs[start];
        let text = first.is_text()
            && matches!(
                self.out.of(first.text).as_bytes().first(),
                Some(b'!'..=b'~')
            );
        if !text && self.alone(start, src) {
            return;
        }
        let inlines = Inlines {
            runs: self.slots(start),
            unit: self.unit(),
        };
        self.put(move || BlockKind::Paragraph(inlines), src);
    }

    /// The runs from `start` on as the one image or embed they hold, blanks aside, where they do.
    #[cold]
    #[inline(never)]
    fn alone(&mut self, start: usize, src: LineRange) -> bool {
        let mut shown = (self.out.runs[start..].iter()).filter(|r| !self.out.is_blank(r));
        let (Some(&run), None) = (shown.next(), shown.next()) else {
            return false;
        };
        match run.kind() {
            RunKind::InlineImage(link) => {
                let alt = self.out.of(run.text).into();
                self.out.runs.truncate(start);
                let unit = self.unit();
                self.put(move || BlockKind::Image { link, alt, unit }, src);
                true
            }
            RunKind::Embed(link) => self.embed(start, link, src),
            _ => false,
        }
    }

    /// The paragraph of [`Build::close`] that ends in the block id `id` (OBS-009). The id names it, or the
    /// item it starts; an id alone names the block before it. In Obsidian's dialect the id is hidden,
    /// and a paragraph of the id alone goes; in others it shows, but names the block all the same, so
    /// a link to it finds it.
    #[cold]
    #[inline(never)]
    fn close_named(&mut self, start: usize, src: LineRange, tight: bool, id: BlockId) {
        let before = match id.keep {
            0 => (self.blocks.last()).and_then(|b| Some((first_unit(b)?, b.src))),
            _ => None,
        };
        // an id alone with no block before it to name is text
        let named = id.keep > 0 || before.is_some();
        let mut src = src;
        if named && self.note.obsidian {
            self.out.runs.truncate(start + id.keep);
            if let (Some(cut), Some(last)) = (id.cut, self.out.runs.last_mut()) {
                last.text.end = cut;
            }
            // on a line of its own it leaves the paragraph the lines above it
            if let Some(last) = self.out.runs[start..].last() {
                src.end = src.end.min(last.src_line.max(src.start));
            }
        }
        // an id at the end of an item's text names the item, its children too
        let item = (self.open.last())
            .filter(|o| o.rec.kind == K::Item && self.blocks.is_empty())
            .map(|o| lines(&o.rec));
        let had = self.blocks.len();
        if let Some((first, last)) = self.out.runs[start..].first().zip(self.out.runs.last()) {
            if tight {
                src = LineRange::new(first.src_line, last.src_line);
            }
            self.shown(start, src);
        }
        let own = || {
            let block = self.blocks.get(had)?;
            Some((first_unit(block)?, item.unwrap_or(block.src)))
        };
        if named && let Some((unit, lines)) = before.or_else(own) {
            self.anchors.push(Anchor {
                slug: format!("^{}", id.name).into(),
                text: id.name,
                kind: AnchorKind::Block { unit, lines },
            });
        }
    }

    /// The block id `^id` that the runs from `start` on end in (OBS-009): after a blank, or
    /// alone on the paragraph's last line, of letters, digits and `-`, as Obsidian names a block.
    /// Plain text only, as written: not in code or a link, nor an escaped `\^`.
    fn block_id(&self, start: usize) -> Option<BlockId> {
        let runs = &self.out.runs[start..];
        let last = runs.last()?;
        if !last.is_text() || last.link().is_some() || last.style.contains(InlineStyle::CODE) {
            return None;
        }
        let text = self.out.of(last.text).trim_end_matches([' ', '\t']);
        let name = |c: char| c.is_ascii_alphanumeric() || c == '-';
        let caret = text.trim_end_matches(name);
        let name = &text[caret.len()..];
        let caret = caret.strip_suffix('^').filter(|_| !name.is_empty())?;
        // the source's line says the `^` isn't escaped, and has a blank or the line's start
        // before it (a quote's `>`, a list's marker)
        let starts = &self.note.ix.starts;
        let line = last.src_line as usize;
        let written = &self.note.text[starts[line - 1] as usize..starts[line] as usize];
        let before = written.trim_end().strip_suffix(name)?.strip_suffix('^')?;
        if !before.is_empty() && !before.ends_with([' ', '\t', '>']) {
            return None;
        }
        // the runs left: those before the id's, the blanks and breaks before it gone
        let kept = caret.trim_end_matches([' ', '\t']);
        let (mut keep, mut cut) = match kept.is_empty() {
            true => (runs.len() - 1, None),
            false if kept.len() < caret.len() => {
                (runs.len(), Some(last.text.start + kept.len() as u32))
            }
            // `text^id`: no blank before the id
            false => return None,
        };
        if keep < runs.len() {
            // the id's run starts at the `^`: the run before it ends in a blank, as `**bold**^id`
            // doesn't, or is a break
            let blank = |r: &Run| {
                self.out.is_blank(r) || r.is_text() && self.out.of(r.text).ends_with([' ', '\t'])
            };
            if caret.is_empty() && keep > 0 && !blank(&runs[keep - 1]) {
                return None;
            }
            while keep > 0 && self.out.is_blank(&runs[keep - 1]) {
                keep -= 1;
            }
            if let Some(prev) = keep.checked_sub(1).map(|k| &runs[k])
                && prev.is_text()
            {
                let text = self.out.of(prev.text);
                let trimmed = text.trim_end_matches([' ', '\t']).len();
                if trimmed < text.len() {
                    cut = Some(prev.text.start + trimmed as u32);
                }
            }
        }
        Some(BlockId {
            name: name.into(),
            keep,
            cut,
        })
    }

    /// The callout `head` opens, the first line of a quote's first paragraph (OBS-002): `[!kind]`, the
    /// kind of letters, digits, `-` and `_`, then `+` or `-`, then the title, its own line's.
    fn callout(&mut self, head: Seg, line: u32) -> Option<Callout> {
        let (s, e) = (head.0 as usize, head.1 as usize);
        let rest = self.note.text[s..e].strip_prefix("[!")?;
        let name = rest
            .bytes()
            .take_while(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_'))
            .count();
        if name == 0 || rest.as_bytes().get(name) != Some(&b']') {
            return None;
        }
        let after = rest.as_bytes().get(name + 1);
        let name = &rest[..name];
        if self.links(&[head], after, name) {
            return None;
        }
        let fold = match after {
            Some(b'+') => Some(Fold::Open),
            Some(b'-') => Some(Fold::Folded),
            _ => None,
        };
        let mut at = s + 2 + name.len() + 1 + usize::from(fold.is_some());
        let b = self.note.text.as_bytes();
        while at < e && scan::ws(b[at]) {
            at += 1;
        }
        let start = self.out.runs.len();
        if at < e {
            self.inlines(&[Seg(at as u32, e as u32)], line);
        }
        // a title of markup alone, as a comment, shows the kind's name too
        let blank = self.out.runs[start..].iter().all(|r| self.out.is_blank(r));
        let title = match blank {
            true => {
                self.out.runs.truncate(start);
                self.name(name, line)
            }
            false => Inlines {
                runs: self.slots(start),
                unit: self.unit(),
            },
        };
        Some(Callout {
            kind: CalloutKind::of(name, self.note.obsidian),
            title,
            fold,
        })
    }

    /// Whether the `[!name]` that starts `head` is a link's text: `[!name](url)`, or a label defined. The
    /// line is read to tell, and what that made taken back.
    fn links(&mut self, head: &[Seg], after: Option<&u8>, name: &str) -> bool {
        let defs = &self.note.recs.defs;
        let label = !defs.is_empty()
            && (matches!(after, Some(b'['))
                || defs.contains_key(&*scan::label_key(&format!("!{name}"))));
        if !label && !matches!(after, Some(b'(')) {
            return false;
        }
        let (runs, links) = (self.out.runs.len(), self.out.links.len());
        let (order, math) = (self.out.order.len(), self.out.math.len());
        let code = self.s.code.take();
        self.inlines(head, 1);
        self.s.code = code;
        self.s.lit = false;
        let link = (self.out.runs.get(runs)).is_some_and(|r| r.link().is_some());
        self.out.runs.truncate(runs);
        self.out.links.truncate(links);
        self.out.order.truncate(order);
        self.out.math.truncate(math);
        link
    }

    /// Lines `from..from + count` as written, inside their containers.
    fn verbatim(&self, from: u32, count: u32, seg: u32) -> std::borrow::Cow<'a, str> {
        if count == 0 {
            return "".into();
        }
        let note = self.note;
        if seg == PLAIN {
            let starts = &note.ix.starts;
            let (s, e) = (starts[from as usize], starts[(from + count) as usize]);
            let all = &note.text[s as usize..e as usize];
            return match note.ix.returns && all.contains('\r') {
                true => all.replace("\r\n", "\n").into(),
                false => all.into(),
            };
        }
        let segs = &note.recs.segs[seg as usize..(seg + count) as usize];
        let len = segs.iter().map(|s| (s.end() - s.0) as usize + 4).sum();
        let mut out = String::with_capacity(len);
        for s in segs {
            out.push_str(&"   "[..s.pad()]);
            out.push_str(&note.text[s.0 as usize..s.end() as usize]);
            out.push('\n');
        }
        // the note's last line may end in none
        if segs
            .last()
            .is_some_and(|s| s.end() as usize == note.text.len())
        {
            out.pop();
        }
        out.into()
    }

    /// The code of `count` lines from `from` on.
    fn code(
        &mut self,
        lang: Option<Box<str>>,
        (from, count, seg): (u32, u32, u32),
        fenced: bool,
    ) -> BlockKind {
        let text = self.verbatim(from, count, seg);
        // one blank line is no line of code, as `code_lines` has it; nor is a last one left empty by what its
        // containers took off it, so inside those they are counted
        let count = match &*text {
            "" | "\n" => 0,
            _ if seg != PLAIN => code_line_count(&text) as u32,
            _ => count,
        };
        BlockKind::Code(Box::new(self.code_of(
            lang,
            &text,
            (from + 1, count),
            fenced,
        )))
    }

    /// The code block `text`, of `count` lines from source line `first_line` on, numbered and given its
    /// search units.
    pub fn code_of(
        &mut self,
        lang: Option<Box<str>>,
        text: &str,
        (first_line, count): (u32, u32),
        fenced: bool,
    ) -> CodeBlock {
        debug_assert_eq!(count as usize, code_line_count(text));
        self.codes += 1;
        let first_unit = self.units;
        self.units += count;
        let diagram = diagram(lang.as_deref(), text);
        CodeBlock {
            id: self.codes - 1,
            lang,
            hash: content_hash(text),
            text: Text::from(text),
            first_line,
            fenced,
            whole_file: false,
            first_unit,
            diagram,
            colors: None,
        }
    }

    fn table(&mut self, r: &Rec) -> BlockKind {
        let rows = (r.end - r.line) as usize;
        let mut aligns = Vec::new();
        let mut plain = std::mem::take(&mut self.plain);
        let all = lines_at(self.note, (r.line, r.end, r.a), &mut plain);
        let Seg(s, e) = all[1];
        scan::aligns(
            &self.note.text.as_bytes()[s as usize..e as usize],
            &mut aligns,
        );
        let cols = aligns.len();
        let bytes = (all[rows].1 - all[0].0) as usize;
        let mut cells = Vec::with_capacity((cols * rows).min(bytes + FILLED));
        let mut header = TableRow::default();
        let mut body = Vec::with_capacity(rows - 1);
        let mut filled = 0;
        for (i, &Seg(s, e)) in all.iter().enumerate() {
            if i == 1 {
                continue;
            }
            let start = cells.len() as u32;
            let line = r.line + i as u32 + 1;
            self.row(
                (s as usize, e as usize),
                line,
                cols,
                (&mut cells, &mut filled),
            );
            let row = TableRow {
                cells: Slots {
                    start,
                    end: cells.len() as u32,
                },
                src: LineRange::line(line),
            };
            match i {
                0 => header = row,
                _ => body.push(row),
            }
        }
        self.plain = plain;
        self.tables += 1;
        BlockKind::Table(Box::new(Table {
            id: self.tables - 1,
            aligns,
            header,
            rows: body,
            cells,
        }))
    }

    /// The cells of the row `s..e`, as many as there are columns; those the row lacks are empty, up to
    /// [`FILLED`] of them in a table.
    fn row(
        &mut self,
        (mut s, mut e): (usize, usize),
        line: u32,
        cols: usize,
        (cells, filled): (&mut Vec<Inlines>, &mut usize),
    ) {
        let b = self.note.text.as_bytes();
        while e > s && scan::ws(b[e - 1]) {
            e -= 1;
        }
        s += usize::from(s < e && b[s] == b'|');
        for _ in 0..cols {
            let (from, mut to, mut piped) = (s, e, false);
            if s < e {
                let mut p = s;
                loop {
                    p = next(&self.note.ix.marks, p, e, |w| w.pipes);
                    if p >= e {
                        break;
                    }
                    if p == from || b[p - 1] != b'\\' {
                        to = p;
                        break;
                    }
                    piped = true;
                    p += 1;
                    if p >= e {
                        break;
                    }
                }
                s = to + 1;
            } else {
                *filled += 1;
                if *filled > FILLED {
                    return;
                }
                to = from;
            }
            let (mut a, mut z) = (from, to);
            while a < z && scan::ws(b[a]) {
                a += 1;
            }
            while z > a && scan::ws(b[z - 1]) {
                z -= 1;
            }
            let start = self.out.runs.len();
            if a < z {
                if piped {
                    self.rewritten(&self.note.text[a..z].replace("\\|", "|"), line);
                } else {
                    self.inlines(&[Seg(a as u32, z as u32)], line);
                }
            }
            cells.push(Inlines {
                runs: self.slots(start),
                unit: self.units,
            });
            self.units += 1;
        }
    }

    /// The runs of a cell whose escaped pipes were read, its text put past the note's.
    #[cold]
    fn rewritten(&mut self, text: &str, line: u32) {
        let base = self.out.add(text).start;
        let mut marks = Vec::new();
        marks_of(text.as_bytes(), &mut marks);
        let source = Source {
            text,
            marks: &marks,
            base,
        };
        self.inlines_of(source, &[Seg(0, text.len() as u32)], line);
    }

    /// The document as far as it is read, and what to go on with. Its text's note and its line starts
    /// are the caller's to give.
    pub fn finish(self) -> (Doc, Kept) {
        debug_assert!(self.open.is_empty() && self.items.is_empty());
        let Out {
            added,
            runs,
            links,
            math,
            mut footnotes,
            ids,
            order,
            expansion,
            ..
        } = self.out;
        // footnotes are numbered in order of first reference, then any that are never referred to
        footnotes.iter_mut().for_each(|f| f.number = 0);
        let mut next = 0;
        for id in order.iter().copied().chain(0..footnotes.len() as u32) {
            let n = &mut footnotes[id as usize].number;
            if *n == 0 {
                next += 1;
                *n = next;
            }
        }
        let mut blocks = self.blocks;
        if footnotes.iter().any(|f| f.anchor.is_some()) {
            blocks.push(Block {
                kind: BlockKind::FootnoteDefs,
                src: LineRange::NONE,
            });
        }
        let doc = Doc {
            blocks,
            links,
            anchors: self.anchors,
            footnotes,
            line_starts: Vec::new(),
            table_count: self.tables,
            code_count: self.codes,
            unit_count: self.units,
            text: crate::doc::DocText {
                note: Text::default(),
                added,
            },
            math,
            runs,
            embedded: self.embedded,
            code_links: Vec::new(),
            view: None,
        };
        let kept = Kept {
            rec: self.rec,
            caret: self.caret,
            ids,
            order,
            expansion: Some(expansion),
            slugs: self.slugs,
        };
        (doc, kept)
    }
}

/// A block id at the end of a paragraph's runs (OBS-009), and the runs left without it.
struct BlockId {
    name: Box<str>,
    /// How many of the paragraph's runs are left: 0 for the id alone.
    keep: usize,
    /// Where the last of them now ends, before the blanks before the id.
    cut: Option<u32>,
}
