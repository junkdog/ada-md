//! Links and navigation (ADR-13, architecture §7): link states, keyboard focus, following links,
//! and the back and forward stacks. Documents loaded for a navigation arrive as `DocLoaded`; the
//! history changes only once they have, so a failed load leaves it alone. Back or forward to a
//! document the cache holds shows it at once, history and all, and its file is read behind it: the
//! same text changes nothing, another arrives as a reload's does (RLD-007). A document made from
//! another (ADR-53) goes through the same history, but there is no file to check.

use std::collections::HashMap;
use std::mem;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use ada_hex::view::{Bytes, To};

use super::load::Discard;
use super::selecting::Kept;
use super::{Cmd, Dir, Discarded, Document, Loaded, Prepared, ScrollAnchor, State, diffs};
use crate::doc::{AnchorId, AnchorKind, BlockKind, Doc, LineRange, LinkId, LinkKind};
use crate::filetype::FileType;
use crate::git::{Change, LineMarks, Moved};
use crate::layout::Hit;
use crate::links::{self, LocalTarget, Resolved, Target};
use crate::source::{self, Source};
use crate::text::Text;

/// Recently visited documents kept parsed, besides the current one.
const CACHE: usize = 15;

/// The most recent of them that stay laid out too, and searchable while a search is on (MEM-038):
/// one step back and one forward from a place in the middle of the history. A layout and the
/// searchable text are ~70% of what a note holds, and laying one out again takes 0.2–1 ms.
const LAID_OUT: usize = 2;

/// A document of this many bytes or more is big: it keeps no spare layout (MEM-031), and the cache
/// keeps one such document, the most recent (MEM-018). A 2 MB note parsed and laid out holds
/// ~20 MiB; one coming back after it was dropped is read and parsed again, off the screen's
/// thread, as when it's first opened.
pub(super) const BIG: usize = 1 << 20;

/// What the history lets go of a document of this many bytes or more is freed on the loader
/// (O-034): a 2 MB note's takes ~1.3 ms of the navigation that drops it, 600 KB's ~0.5 ms, and
/// 86 KB's is within the noise already.
pub(super) const FREED_OFF: usize = 64 << 10;

/// The rows a jump into a source file leaves above the line it's to (FEAT-036).
const CONTEXT: u32 = 7;

/// Whether `doc` is [`BIG`]. Stdin never is: it can't be read again.
fn big(doc: &Document) -> bool {
    doc.text.len() >= BIG && !doc.source.is_stdin()
}

/// Where a link leads.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LinkState {
    /// Waiting for the resolver.
    Pending,
    /// A heading or footnote in the same document.
    Anchor(AnchorId),
    /// A note ada opens itself, maybe at a heading.
    Doc {
        path: PathBuf,
        frag: Option<String>,
    },
    /// Any other local file: handed to the system.
    File(PathBuf),
    External(String),
    /// An item's bytes, or its line, in the same view (ACT-006).
    View(To),
    /// Why it can't be followed.
    Broken(String),
}

/// A place in the history: enough to come back to the same scroll position, focus and selection,
/// even if the width changed meanwhile.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Entry {
    source: Source,
    anchor: Option<ScrollAnchor>,
    focus: Option<LinkId>,
    /// What was selected as another document took its place. A step within the document leaves
    /// the selection as it is.
    selected: Option<Kept>,
    /// The commit's change its gutter shows ([`Document::change`]).
    change: Option<Arc<Change>>,
}

/// The status until stdin ends, its lines shown as they come (PGR-008, FEAT-027).
pub const READING: &str = "reading stdin…";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum NavOp {
    Follow,
    /// Back this many places: one, or with `Shift-Backspace`, to the last place in another file.
    Back(usize),
    Forward,
    /// The same document again: no history.
    Reload,
    /// The file of a cached document that back or forward has put on screen already (RLD-007): a
    /// reload, silent when it still reads the same.
    Check,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Landing {
    /// Where a link leads: the top, or its `#frag`, a heading or a line; with what the commit over
    /// it in a diff changed in the file (ACT-004).
    Link {
        frag: Option<String>,
        change: Option<Arc<Change>>,
    },
    Entry(Entry),
}

/// A navigation waiting for `source` to load.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Nav {
    pub source: Source,
    op: NavOp,
    land: Landing,
}

impl Nav {
    /// Whether it waits for `source` only to check the document on screen ([`NavOp::Check`]).
    pub(super) fn checks(&self, source: &Source) -> bool {
        self.op == NavOp::Check && self.source == *source
    }
}

/// A document's local targets, and the answer each had, if any ([`Document::link_answers`]).
pub(super) type LinkAnswers = (Vec<(PathBuf, LocalTarget)>, Vec<Option<Resolved>>);

/// The local targets of `doc`'s links, the file at `path`, each with the file it's resolved
/// from (a transcluded note's links from that note, OBS-007), without duplicates, and each
/// link's index among them.
///
/// The targets are in the order their first links have, so links added after a document's
/// (a growing diff's paths, FEAT-029) only add targets after its: an answer for the targets it
/// had still holds for them. A map finds a target seen before, since a long `git log -p` has
/// thousands of them.
fn local_targets(doc: &Doc, path: &Path) -> (Vec<(PathBuf, LocalTarget)>, Vec<Option<usize>>) {
    let mut targets: Vec<(PathBuf, LocalTarget)> = Vec::new();
    let mut seen: HashMap<(&Path, LocalTarget), usize> = HashMap::new();
    let index = (doc.links.iter().enumerate())
        .map(|(id, link)| match Target::of(link) {
            Target::Local { target, .. } => {
                let from = doc.link_source(id as LinkId, path);
                Some(
                    *seen
                        .entry((from, target))
                        .or_insert_with_key(|(from, target)| {
                            targets.push((from.to_path_buf(), target.clone()));
                            targets.len() - 1
                        }),
                )
            }
            _ => None,
        })
        .collect();
    (targets, index)
}

/// The [`local_targets`] of a file that grows, kept from the first links it grew by, so that each
/// batch of lines asks only for the files it names first (PGR-015): a 38 MB `git log -p` through a
/// pipe took a fifth of its load to resolve every link again at each batch.
#[derive(Debug, Default)]
pub(super) struct Targets {
    /// The number of each target, in the order their first links have.
    numbers: HashMap<LocalTarget, u32>,
    /// The first link to each.
    firsts: Vec<LinkId>,
    /// The number of each link's target.
    of: Vec<Option<u32>>,
}

impl Targets {
    /// Read the links of `doc`, one whole file's block, up to `end`, past those read: the targets no
    /// link before them has.
    fn read(&mut self, doc: &Doc, end: usize) -> Vec<LocalTarget> {
        let mut new = Vec::new();
        for (id, link) in doc.links.iter().enumerate().take(end).skip(self.of.len()) {
            let number = match Target::of(link) {
                Target::Local { target, .. } => {
                    let next = self.firsts.len() as u32;
                    Some(*self.numbers.entry(target).or_insert_with_key(|target| {
                        new.push(target.clone());
                        self.firsts.push(id as LinkId);
                        next
                    }))
                }
                _ => None,
            };
            self.of.push(number);
        }
        new
    }
}

/// Link states that need no filesystem: anchors, footnotes, external links. A link to what `doc`
/// lacks is broken only where it is `whole`: a note's head may have it still to come (PAR-027).
pub(super) fn initial_links(doc: &Doc, whole: bool) -> Vec<LinkState> {
    let lacks = |why: &dyn Fn() -> String| match whole {
        true => LinkState::Broken(why()),
        false => LinkState::Pending,
    };
    (doc.links.iter().enumerate())
        .map(|(id, link)| match Target::of(link) {
            // a transcluded note's `#heading` is its own (OBS-007)
            Target::Anchor(frag) => {
                match links::find_anchor_in(doc, &frag, doc.link_note(id as LinkId)) {
                    Some(a) => LinkState::Anchor(a),
                    None => lacks(&|| no_anchor(&frag)),
                }
            }
            Target::Footnote(id) => match doc.footnotes.get(id as usize).and_then(|f| f.anchor) {
                Some(a) => LinkState::Anchor(a),
                None => lacks(&|| "the footnote is never defined".into()),
            },
            Target::External(url) => LinkState::External(url),
            Target::Local { .. } => LinkState::Pending,
            Target::View => match doc.view.as_ref().and_then(|v| v.to(id as LinkId)) {
                Some(to) => LinkState::View(to),
                None => LinkState::Broken("no such place".into()),
            },
            Target::Empty => LinkState::Broken("empty link".into()),
        })
        .collect()
}

/// Why a link's `#frag` leads nowhere: no heading has the name, or no block the id (OBS-009).
fn no_anchor(frag: &str) -> String {
    match frag.strip_prefix('^') {
        Some(id) => format!("no block ^{id}"),
        None => format!("no heading #{frag}"),
    }
}

/// The first line a GitHub line fragment names: `L42` or `L42-L50`.
pub(super) fn line_frag(frag: &str) -> Option<u32> {
    let first = frag.strip_prefix('L')?.split('-').next()?;
    first.parse().ok().filter(|&n| n > 0)
}

/// The answer a local link's `state` was given, or none while it waits.
fn answer(state: &LinkState) -> Option<Resolved> {
    match state {
        LinkState::Doc { path, .. } | LinkState::File(path) => Some(Resolved::Found(path.clone())),
        LinkState::Broken(why) => Some(Resolved::Broken(why.clone())),
        LinkState::Pending | LinkState::Anchor(_) | LinkState::External(_) | LinkState::View(_) => {
            None
        }
    }
}

impl Document {
    /// Each local link's state from the answer for its target, `index` its index among the
    /// local targets; a link `answer_for` has none for stays as it is. Whether one shows otherwise
    /// now: a broken link does, and a diff's path once it leads to a file ([`Document::shows`]).
    fn set_links(
        &mut self,
        index: &[Option<usize>],
        answer_for: impl Fn(usize) -> Option<Resolved>,
    ) -> bool {
        let mut otherwise = false;
        for (id, &i) in index.iter().enumerate() {
            if let Some(answer) = i.and_then(&answer_for) {
                otherwise |= self.set_link(id, answer);
            }
        }
        otherwise
    }

    /// Local link `id`'s state from the answer for its target; whether it shows otherwise now
    /// ([`Document::set_links`]).
    fn set_link(&mut self, id: usize, answer: Resolved) -> bool {
        let Some(link) = self.doc.links.get(id) else {
            return false;
        };
        let frag = match Target::of(link) {
            Target::Local { frag, .. } => frag,
            _ => None,
        };
        // a diff's path opens in ada but for an image or a file of a kind ada doesn't
        // read, and one without an extension too, which notes' links leave to the system
        let path_link = link.kind == LinkKind::Path;
        let now = match answer {
            Resolved::Found(path)
                if FileType::opens_in_ada(&path) || path_link && path.extension().is_none() =>
            {
                LinkState::Doc { path, frag }
            }
            Resolved::Found(path) => LinkState::File(path),
            Resolved::Broken(why) => LinkState::Broken(why),
        };
        let was = &mut self.links[id];
        let broken = |s: &LinkState| matches!(s, LinkState::Broken(_));
        let otherwise = *was != now && (path_link || broken(was) || broken(&now));
        *was = now;
        otherwise
    }

    /// The command that resolves the targets first named by the links past the `had` the document had
    /// before it grew, if there are any. A link to one asked for before takes the answer that had, or
    /// waits for it (PGR-015).
    pub(super) fn resolve_grown(&mut self, had: usize) -> Option<Cmd> {
        let mut targets = self.targets.take().unwrap_or_default();
        // those of the links it was loaded with, asked for then
        targets.read(&self.doc, had);
        let from = targets.firsts.len();
        let new = targets.read(&self.doc, self.doc.links.len());
        for id in had..targets.of.len() {
            let known = targets.of[id].filter(|&n| (n as usize) < from);
            let first = known.map(|n| targets.firsts[n as usize] as usize);
            if let Some(answer) = first.and_then(|first| answer(self.links.get(first)?)) {
                self.set_link(id, answer);
            }
        }
        self.targets = Some(targets);
        let path = self.source.as_path();
        (!new.is_empty()).then(|| Cmd::ResolveLinks {
            doc_gen: self.generation,
            from: Some(from as u32),
            targets: new.into_iter().map(|t| (path.to_path_buf(), t)).collect(),
            commit: None,
        })
    }

    /// Start a reloaded document's local links where `old`, the same file as it was, left
    /// them: each link to a target `old` had, from the same note, gets the answer `old`'s got
    /// (RLD-002). Without it every local link waits for the resolver again, so the reload's
    /// frame shows them all unresolved (a broken link no longer struck through) and the
    /// resolver's answer, on its own thread since RLD-001, makes a second frame. That answer
    /// still comes, and corrects a link whose file came or went meanwhile; when nothing did, it
    /// takes no frame (RLD-006).
    pub(super) fn keep_links(&mut self, old: &Document) {
        self.keep_answers(old.link_answers());
    }

    /// The answers this document's local links have, by target: what [`Document::keep_links`]
    /// gives a reload of it, taken apart for one whose IR becomes the reload's (RLD-004).
    pub(super) fn link_answers(&self) -> LinkAnswers {
        let (targets, index) = local_targets(&self.doc, self.source.as_path());
        let mut known = vec![None; targets.len()];
        for (&i, state) in index.iter().zip(&self.links) {
            if let Some(i) = i
                && known[i].is_none()
            {
                known[i] = answer(state);
            }
        }
        (targets, known)
    }

    /// [`Document::keep_links`] with the answers `old`'s links had.
    pub(super) fn keep_answers(&mut self, (old_targets, known): LinkAnswers) {
        if known.iter().all(Option::is_none) {
            return;
        }
        let (targets, index) = local_targets(&self.doc, self.source.as_path());
        let from_old: Vec<Option<Resolved>> = (targets.iter())
            .map(|t| {
                let at = old_targets.iter().position(|o| o == t)?;
                known[at].clone()
            })
            .collect();
        self.set_links(&index, |i| from_old[i].clone());
    }

    /// What the commit over `link`, a path or a hunk of a diff, changed in the file it leads to
    /// (ACT-004). None for a word diff, whose lines don't say.
    fn change_of(&self, link: LinkId) -> Option<Arc<Change>> {
        let link = self.doc.links.get(link as usize)?;
        if self.filetype != FileType::DIFF || link.kind != LinkKind::Path {
            return None;
        }
        let Some(BlockKind::Code(code)) = self.doc.blocks.first().map(|b| &b.kind) else {
            return None;
        };
        diffs::change_at(&code.text, link.src_line).map(Arc::new)
    }

    /// Have the gutter show `change`, or the uncommitted changes without one: whether git must be
    /// asked for it.
    pub(super) fn set_change(&mut self, change: Option<Arc<Change>>) -> bool {
        if self.change == change {
            return false;
        }
        self.change = change;
        self.marks = None;
        true
    }

    /// Ask git for the gutter. Stdin has no file to diff, an image no lines, and a view's lines
    /// aren't its file's.
    pub(super) fn git_cmd(&self) -> Option<Cmd> {
        if self.filetype == FileType::Image || self.is_view() {
            return None;
        }
        let (doc_gen, path) = (self.generation, self.source.file()?.to_path_buf());
        Some(match &self.change {
            Some(change) => Cmd::GitSince {
                doc_gen,
                path,
                commit: change.commit.clone(),
            },
            None => Cmd::RunGit { doc_gen, path },
        })
    }
}

/// The command that resolves a new document's local links, if it has any.
pub(super) fn resolve_cmd(doc: &Document) -> Option<Cmd> {
    let (targets, _) = local_targets(&doc.doc, doc.source.as_path());
    // the paths of a commit shown are from the top of its worktree, not the folder its hash was in
    let shown = (doc.source.derived()).is_some_and(|d| d.action == source::Action::Show);
    let commit = shown.then(|| doc.text.lines().find_map(diffs::commit_hash));
    let commit = commit.flatten();
    (!targets.is_empty()).then(|| Cmd::ResolveLinks {
        doc_gen: doc.generation,
        from: None,
        targets,
        commit: commit.map(str::to_owned),
    })
}

/// Where `Tab` stops: each link shown, at the first of its hits.
struct Stops<'a> {
    doc: &'a Document,
    /// Whether each of the layout's hits is its link's first.
    firsts: Vec<bool>,
}

impl<'a> Stops<'a> {
    fn new(doc: &'a Document) -> Self {
        let mut seen = vec![false; doc.doc.links.len()];
        let first =
            |h: &Hit| (seen.get_mut(h.link as usize)).is_some_and(|s| !mem::replace(s, true));
        let firsts = doc.layout.hits.iter().map(first).collect();
        Self { doc, firsts }
    }

    /// Whether `Tab` stops at hit `i`, on a row `on` takes. Whether its link shows is asked last, of
    /// the few hits looked at: that reads the link, and a view has one for nearly every item.
    fn at(&self, i: usize, on: impl Fn(u32) -> bool) -> bool {
        let hit = &self.doc.layout.hits[i];
        self.firsts[i] && on(hit.row) && self.doc.shows(hit.link)
    }

    /// The first stop from hit `from` on, on a row `on` takes.
    fn first(&self, from: usize, on: impl Fn(u32) -> bool) -> Option<usize> {
        (from..self.firsts.len()).find(|&i| self.at(i, &on))
    }

    /// The last stop before hit `to`, on a row `on` takes.
    fn last(&self, to: usize, on: impl Fn(u32) -> bool) -> Option<usize> {
        (0..to).rfind(|&i| self.at(i, &on))
    }
}

impl State {
    /// Take the answers for a document's local links, those from target `from` on or all, and ask for
    /// a frame when one on screen shows otherwise with them.
    pub(super) fn links_resolved(
        &mut self,
        doc_gen: u64,
        from: Option<u32>,
        resolved: &[Resolved],
    ) {
        let on_screen = (self.doc.as_ref()).is_some_and(|d| d.generation == doc_gen);
        let Some(doc) = self.doc_by_gen_mut(doc_gen) else {
            return;
        };
        // an answer for fewer targets than the document has now is for the document before
        // it grew (FEAT-029): the links it added wait for the answer asked for them
        let from = from.unwrap_or(0) as usize;
        let answer_for = |i: usize| resolved.get(i.checked_sub(from)?).cloned();
        let otherwise = match doc.targets.take() {
            Some(targets) => {
                let mut otherwise = false;
                for (id, n) in targets.of.iter().enumerate() {
                    if let Some(answer) = n.and_then(|n| answer_for(n as usize)) {
                        otherwise |= doc.set_link(id, answer);
                    }
                }
                doc.targets = Some(targets);
                otherwise
            }
            None => {
                let (_, index) = local_targets(&doc.doc, doc.source.as_path());
                doc.set_links(&index, answer_for)
            }
        };
        self.redraw |= on_screen && otherwise;
    }

    /// The header rows of a table pinned over the top of the viewport, as the view draws them.
    pub(super) fn pinned(&self) -> Option<Range<u32>> {
        let doc = self.doc.as_ref()?;
        crate::ui::sticky_header(&doc.layout, self.scroll, self.viewport_height())
    }

    /// The rows drawn: a pinned header's, and those below it. The rows under it aren't.
    fn visible_rows(&self) -> [Range<u32>; 2] {
        let header = self.pinned().unwrap_or(0..0);
        let below = self.scroll + header.len() as u32;
        [header, below..self.scroll + self.viewport_height()]
    }

    /// Whether `row` is drawn.
    pub(super) fn visible(&self, row: u32) -> bool {
        self.visible_rows().iter().any(|rows| rows.contains(&row))
    }

    /// Scroll as little as possible to bring `row` on screen, below a pinned header.
    pub(super) fn reveal(&mut self, row: u32) {
        let height = self.viewport_height().max(1);
        if row < self.scroll {
            self.scroll = row;
        } else if row >= self.scroll + height {
            self.scroll = row + 1 - height;
        }
        self.scroll = self.scroll.min(self.max_scroll());
        if let Some(header) = self.pinned()
            && !self.visible(row)
        {
            self.scroll = row.saturating_sub(header.len() as u32);
        }
    }

    /// The focused link, if it's on screen.
    pub fn visible_focus(&self) -> Option<LinkId> {
        let focus = self.focus?;
        let doc = self.doc.as_ref()?;
        let shown = |h: &Hit| h.link == focus && !doc.layout.hit_cols(h, self.code_x).is_empty();
        let on_screen = |rows| doc.layout.hits_on(rows).iter().any(shown);
        (doc.shows(focus) && self.visible_rows().into_iter().any(on_screen)).then_some(focus)
    }

    /// `Tab` / `S-Tab`: the next link after the focused one, or the first one from the top of
    /// the viewport, scrolling when it runs past the edge. Wraps around.
    pub(super) fn focus_link(&mut self, dir: Dir) {
        let Some(doc) = &self.doc else {
            self.status = Some("no links".into());
            return;
        };
        let (hits, stops) = (&doc.layout.hits, Stops::new(doc));
        let current = (self.visible_focus()).and_then(|f| hits.iter().position(|h| h.link == f));
        let rows = self.visible_rows();
        let visible = |r: u32| rows.iter().any(|rows| rows.contains(&r));
        let near = match (current, dir) {
            (Some(i), Dir::Next) => stops.first(i + 1, |_| true),
            (Some(i), Dir::Prev) => stops.last(i, |_| true),
            (None, Dir::Next) => stops.first(0, |r| visible(r) || r >= rows[1].end),
            (None, Dir::Prev) => stops.last(hits.len(), |r| visible(r) || r < self.scroll),
        };
        let wrapped = near.is_none();
        let next = near.or_else(|| match dir {
            Dir::Next => stops.first(0, |_| true),
            Dir::Prev => stops.last(hits.len(), |_| true),
        });
        let Some(next) = next else {
            self.status = Some("no links".into());
            return;
        };
        let (row, link) = (hits[next].row, hits[next].link);
        if wrapped {
            self.status = Some(match dir {
                Dir::Next => "links wrapped to the top".into(),
                Dir::Prev => "links wrapped to the bottom".into(),
            });
        }
        self.focus = Some(link);
        self.reveal(row);
        // a link in code shifted sideways out of its window (FEAT-029) shifts back into it
        if let Some(doc) = &self.doc
            && let Some(hit) = doc.layout.hits.get(next)
            && let Some(start) = hit.window
            && doc.layout.hit_cols(hit, self.code_x).is_empty()
        {
            self.code_x = hit.cols.start.saturating_sub(start.get().into());
        }
    }

    fn entry(&self) -> Option<Entry> {
        let doc = self.doc.as_ref()?;
        Some(Entry {
            source: doc.source.clone(),
            anchor: ScrollAnchor::capture(&doc.layout, self.scroll),
            focus: self.focus,
            selected: self.kept_selection(),
            change: doc.change.clone(),
        })
    }

    /// A jump within the document that `Back` can undo.
    pub(super) fn jump_local(&mut self, row: u32) {
        if let Some(entry) = self.entry() {
            self.back.push(entry);
            self.forward.clear();
        }
        self.focus = None;
        self.scroll = row.min(self.max_scroll());
    }

    /// Mark where a jump to a heading, a footnote or a line landed: `row`'s source lines, so the
    /// eye finds them however far the scroll had to stop short (a footnote near the end).
    pub(super) fn land(&mut self, row: u32) {
        self.landed = self
            .doc
            .as_ref()
            .and_then(|d| d.layout.get_row(row))
            .map(|r| r.src)
            .filter(|&src| src != LineRange::NONE);
    }

    /// The row at the top after a jump to `row` in a source file, `above` the row its comment
    /// starts on (or `row`): [`CONTEXT`] rows above it, or more to show the comment, but `row`
    /// no lower than the middle of the screen (FEAT-036).
    pub(super) fn context_top(&self, row: u32, above: u32) -> u32 {
        let most = self.viewport_height().saturating_sub(1) / 2;
        row.saturating_sub(row.saturating_sub(above).max(CONTEXT).min(most))
    }

    /// The row at the top after a link's jump to `row`: `row`, or in a source file or a view the
    /// context above it. Its comment isn't sought, which would lex the whole file.
    fn link_top(&self, row: u32) -> u32 {
        match &self.doc {
            Some(doc) if doc.is_source() || doc.is_view() => self.context_top(row, row),
            _ => row,
        }
    }

    /// The row a link's `#frag` leads to: a heading, or a line as GitHub numbers them in code
    /// (`#L42`, `#L42-L50`). A heading that isn't shown leads to the top.
    fn frag_row(&self, frag: &str) -> Result<u32, String> {
        let Some(doc) = &self.doc else {
            return Err("no document".into());
        };
        if let Some(a) = links::find_anchor(&doc.doc, frag) {
            return Ok(self.anchor_row(a).unwrap_or(0));
        }
        match line_frag(frag) {
            Some(line) => doc
                .layout
                .row_for_line(line)
                .ok_or_else(|| format!("no line {line}")),
            None => Err(no_anchor(frag)),
        }
    }

    fn anchor_row(&self, anchor: AnchorId) -> Option<u32> {
        let doc = self.doc.as_ref()?;
        // a block id's row is sought now, not at layout (OBS-009)
        if let Some(AnchorKind::Block { unit, .. }) =
            doc.doc.anchors.get(anchor as usize).map(|a| a.kind)
        {
            return doc.layout.block_row(unit);
        }
        doc.layout
            .anchor_rows
            .get(anchor as usize)
            .copied()
            .filter(|&r| r != u32::MAX)
    }

    /// `Enter`: follow the focused link.
    pub(super) fn follow(&mut self) -> Vec<Cmd> {
        if self.nav.is_some() {
            return Vec::new();
        }
        let Some(link) = self.visible_focus() else {
            self.status = Some("no link focused: Tab picks one".into());
            return Vec::new();
        };
        self.follow_link(link)
    }

    /// A click: focus the link drawn at the screen's cell `col`, `row`, and follow it; off a link,
    /// open the menu for what can be picked there, unless the click cleared a selection. Over a
    /// popup or while a navigation loads, it does nothing.
    pub(super) fn click(&mut self, col: u16, row: u16) -> Vec<Cmd> {
        let deselected = std::mem::take(&mut self.deselected);
        self.picker = None;
        let popup = self.outline.is_some()
            || self.help.is_some()
            || self.save.is_some()
            || self.settings.is_some();
        if popup || self.prompt.is_some() {
            return Vec::new();
        }
        let Some(link) = self.link_at(col, row) else {
            if !deselected {
                self.pick_at(col, row);
            }
            return Vec::new();
        };
        if self.nav.is_some() {
            return Vec::new();
        }
        self.status = None;
        self.focus = Some(link);
        self.follow_link(link)
    }

    /// The link drawn at the screen's cell `col`, `row`: the rows from the scroll position, or
    /// the sticky header of a table straddling the top, as the view draws them.
    pub(super) fn link_at(&self, col: u16, row: u16) -> Option<LinkId> {
        let doc = self.doc.as_ref()?;
        let (layout, height) = (&doc.layout, self.viewport_height());
        let row = u32::from(row);
        if row >= height {
            return None;
        }
        let r = match crate::ui::sticky_header(layout, self.scroll, height) {
            Some(header) if row < header.end - header.start => header.start + row,
            _ => self.scroll + row,
        };
        // the rows' columns start right of the line numbers
        let col = col.checked_sub(layout.numbers.min(self.size.w))?;
        (layout.hits_on(r..r + 1).iter())
            .find(|h| layout.hit_cols(h, self.code_x).contains(&col) && doc.shows(h.link))
            .map(|h| h.link)
    }

    fn follow_link(&mut self, link: LinkId) -> Vec<Cmd> {
        let Some(doc) = &self.doc else {
            return Vec::new();
        };
        let state = doc.links.get(link as usize).cloned();
        let same_doc = |path: &PathBuf| doc.source.file() == Some(path);
        match state {
            None | Some(LinkState::Pending) => {
                self.status = Some("still resolving links".into());
                Vec::new()
            }
            Some(LinkState::Anchor(a)) => {
                match self.anchor_row(a) {
                    Some(row) => {
                        self.jump_local(row);
                        self.land(row);
                    }
                    None => self.status = Some("that heading isn't shown".into()),
                }
                Vec::new()
            }
            Some(LinkState::View(to)) => {
                self.go_in_view(to);
                Vec::new()
            }
            Some(LinkState::Doc { path, frag }) if same_doc(&path) => {
                match frag {
                    None => self.jump_local(0),
                    Some(frag) => match self.frag_row(&frag) {
                        Ok(row) => {
                            self.jump_local(self.link_top(row));
                            self.land(row);
                        }
                        Err(why) => self.status = Some(why),
                    },
                }
                Vec::new()
            }
            Some(LinkState::Doc { path, frag }) => {
                let top = frag.is_none();
                let source = Source::File(path);
                let change = doc.change_of(link);
                self.nav = Some(Nav {
                    source: source.clone(),
                    op: NavOp::Follow,
                    land: Landing::Link { frag, change },
                });
                vec![self.load_cmd(source, top)]
            }
            Some(LinkState::File(path)) => {
                if let Some(cmds) = self.open_view(link) {
                    return cmds;
                }
                let what = if links::is_image(&path) {
                    "image"
                } else {
                    "file"
                };
                self.status = Some(format!("opening the {what} {}", path.display()));
                vec![Cmd::OpenWithSystem(path.into_os_string())]
            }
            Some(LinkState::External(url)) if links::is_openable(&url) => {
                self.status = Some(format!("opening {url}"));
                vec![Cmd::OpenWithSystem(url.into())]
            }
            Some(LinkState::External(url)) => {
                self.status = Some(format!("can't open links like {url}"));
                Vec::new()
            }
            Some(LinkState::Broken(why)) => {
                self.status = Some(format!("broken link: {why}"));
                Vec::new()
            }
        }
    }

    /// Follow a link of a view (ACT-006): mark the item's bytes, or its line, and jump there
    /// unless it's on screen already, where the link keeps its focus, for `Tab` to go on from.
    fn go_in_view(&mut self, to: To) {
        let line_of = |doc: &Document| match to {
            To::Line(line) => Some(line),
            To::Bytes(bytes) => Some(doc.doc.view.as_ref()?.bytes?.line_of(bytes.start)),
        };
        // the view's lines are counted from 0
        let row = self.doc.as_ref().and_then(|doc| {
            let line = line_of(doc)?.checked_add(1)?;
            doc.layout.row_for_line(line)
        });
        let Some(row) = row else {
            self.status = Some("not shown".into());
            return;
        };
        if !self.visible(row) {
            self.jump_local(self.link_top(row));
        }
        match to {
            To::Line(_) => self.land(row),
            To::Bytes(bytes) => self.landed_bytes = Some(bytes),
        }
    }

    /// Show `source`, made from the document on screen (ADR-53), as a followed link's document is:
    /// `Backspace` comes back to the place it was picked at. Picked before, it's shown as it is.
    pub(super) fn view_derived(&mut self, source: Source) -> Vec<Cmd> {
        if let Some(at) = self.cache.iter().position(|d| d.source == source) {
            self.shift_history(NavOp::Follow);
            return self.show_cached(at, None);
        }
        self.nav = Some(Nav {
            source: source.clone(),
            op: NavOp::Follow,
            land: Landing::Link {
                frag: None,
                change: None,
            },
        });
        vec![self.load_cmd(source, true)]
    }

    pub(super) fn go_back(&mut self) -> Vec<Cmd> {
        self.go(NavOp::Back(1))
    }

    /// `Shift-Backspace`: back past the places in the file on screen, a heading or a hunk it
    /// jumped to, to the last place in another file. The places passed join the forward stack as
    /// `Backspace` would have left them, so `L` walks through them again.
    pub(super) fn go_back_file(&mut self) -> Vec<Cmd> {
        if self.nav.is_some() {
            return Vec::new();
        }
        let here = self.doc.as_ref().map(|d| &d.source);
        match self.back.iter().rposition(|e| Some(&e.source) != here) {
            Some(i) => self.go(NavOp::Back(self.back.len() - i)),
            None if self.back.is_empty() => self.go(NavOp::Back(1)),
            None => {
                self.status = Some("no other file to go back to".into());
                Vec::new()
            }
        }
    }

    pub(super) fn go_forward(&mut self) -> Vec<Cmd> {
        self.go(NavOp::Forward)
    }

    fn go(&mut self, op: NavOp) -> Vec<Cmd> {
        if self.nav.is_some() {
            return Vec::new();
        }
        let entry = match op {
            NavOp::Back(steps) => self.back.len().checked_sub(steps).map(|i| &self.back[i]),
            _ => self.forward.last(),
        };
        let Some(entry) = entry.cloned() else {
            self.status = Some(match op {
                NavOp::Back(_) => "nothing to go back to".into(),
                _ => "nothing to go forward to".into(),
            });
            return Vec::new();
        };
        if self.doc.as_ref().is_some_and(|d| d.source == entry.source) {
            self.shift_history(op);
            self.restore(&entry);
            let asks = (self.doc.as_mut()).is_some_and(|d| d.set_change(entry.change));
            return (self.git_cmd().filter(|_| asks)).into_iter().collect();
        }
        if let Some(at) = self.cache.iter().position(|d| d.source == entry.source) {
            self.shift_history(op);
            let mut cmds = self.show_cached(at, entry.change.clone());
            self.restore(&entry);
            self.select_again(entry.selected);
            // one made from another stays as it was made until `r` (ADR-53)
            if entry.source.derived().is_some() {
                return cmds;
            }
            self.nav = Some(Nav {
                source: entry.source.clone(),
                op: NavOp::Check,
                land: Landing::Entry(entry.clone()),
            });
            // after the watch, so no write falls between the two
            cmds.push(self.load_cmd(entry.source, false));
            return cmds;
        }
        self.nav = Some(Nav {
            source: entry.source.clone(),
            op,
            land: Landing::Entry(entry.clone()),
        });
        vec![self.load_cmd(entry.source, false)]
    }

    /// Move the current place onto the stack opposite the one `op` takes from, and with it the
    /// places a `Back` of more than one step passes.
    fn shift_history(&mut self, op: NavOp) {
        let current = self.entry();
        match op {
            NavOp::Follow => {
                self.back.extend(current);
                self.forward.clear();
            }
            NavOp::Back(steps) => {
                // the places passed over go to the forward stack nearest first, as single steps
                // back would have put them
                self.forward.extend(current);
                for _ in 1..steps {
                    self.forward.extend(self.back.pop());
                }
                self.back.pop();
            }
            NavOp::Forward => {
                self.forward.pop();
                self.back.extend(current);
            }
            NavOp::Reload | NavOp::Check => {}
        }
    }

    fn restore(&mut self, entry: &Entry) {
        let Some(doc) = &self.doc else {
            return;
        };
        self.scroll = entry
            .anchor
            .as_ref()
            .map_or(0, |a| a.restore(&doc.layout))
            .min(self.max_scroll());
        self.focus = entry.focus.filter(|&f| (f as usize) < doc.doc.links.len());
    }

    /// `r`: read the file again, keeping the place; git runs again even when the text is the
    /// same, since staging changes the gutter without touching the file.
    pub(super) fn reload(&mut self) -> Vec<Cmd> {
        if self.nav.is_some() {
            return Vec::new();
        }
        let Some(entry) = self.entry() else {
            return Vec::new();
        };
        if entry.source.is_stdin() {
            self.status = Some("stdin can't be reloaded".into());
            return Vec::new();
        }
        self.nav = Some(Nav {
            source: entry.source.clone(),
            op: NavOp::Reload,
            land: Landing::Entry(entry.clone()),
        });
        let cmd = self.load_cmd(entry.source, false);
        if let Some(doc) = &mut self.doc {
            // a reload that may parse only what changed may keep a search's text too (SRCH-008)
            let may_keep = matches!(&cmd, Cmd::LoadDoc { prepare, .. } if prepare.reparse);
            let map = (doc.search_map.take()).filter(|_| may_keep && self.search.is_some());
            doc.release_caches();
            doc.search_map = map;
        }
        vec![cmd]
    }

    /// Read the document on screen again whole, keeping its place: the input it shows grew.
    pub(super) fn read_whole(&mut self) -> Vec<Cmd> {
        let Some(entry) = self.entry() else {
            return Vec::new();
        };
        self.nav = Some(Nav {
            source: entry.source.clone(),
            op: NavOp::Reload,
            land: Landing::Entry(entry.clone()),
        });
        vec![self.load_cmd(entry.source, false)]
    }

    /// The document a navigation waited for has loaded.
    pub(super) fn arrive(
        &mut self,
        mut nav: Nav,
        (mtime, vault, embeds): Loaded,
        text: Text,
        prepared: Option<Prepared>,
    ) -> Vec<Cmd> {
        // a reload at the top lands at the top, as a link without a `#frag` does, where a document
        // laid out head first has its rows (LAY-014, PAR-027); any other place is laid out whole first
        let check = nav.op == NavOp::Check;
        let again = check || nav.op == NavOp::Reload;
        let top = match &nav.land {
            Landing::Link { frag, .. } => frag.is_none(),
            Landing::Entry(_) => again && self.scroll == 0,
        };
        if again {
            // the document stayed on screen while it loaded: keep the place it has now
            if let Some(entry) = self.entry().filter(|e| e.source == nav.source) {
                nav.land = Landing::Entry(entry);
            }
            let dialect = self.config.flavor.dialect(vault);
            let same = (self.doc.as_mut())
                .filter(|d| d.source == nav.source && d.reads(&text, &embeds, dialect));
            // stdin isn't reloaded, but read on (PGR-008); a check that found the same says nothing
            if !nav.source.is_stdin() && !(check && same.is_some()) {
                self.status = Some("reloaded".into());
            }
            self.redraw |= check && same.as_ref().is_none_or(|d| !d.changed.is_empty());
            if let Some(doc) = same {
                let written = mem::replace(&mut doc.mtime, mtime) != mtime;
                doc.changed.clear();
                if check {
                    // git, its images and the watch were asked for as it came back: the watch
                    // again where the file was written meanwhile
                    let watch = written.then(|| self.watch_cmd()).flatten();
                    return watch.into_iter().collect();
                }
                // images may have changed even if the note hasn't
                let doc_gen = doc.generation;
                return self
                    .git_cmd()
                    .into_iter()
                    .chain(self.probe_cmd(doc_gen))
                    .chain(self.watch_cmd())
                    .collect();
            }
        }
        self.shift_history(nav.op);
        let change = match &nav.land {
            Landing::Link { change, .. } => change.clone(),
            Landing::Entry(entry) => entry.change.clone(),
        };
        // the line a commit's diff names is where the commit left it: git says where it is now
        let moves = change.is_some();
        let loaded = (mtime, vault, embeds);
        let mut cmds = self.install(nav.source, loaded, text, prepared, change);
        if !top {
            cmds.extend(self.lay_out_rest());
        }
        match nav.land {
            Landing::Entry(entry) => self.restore(&entry),
            Landing::Link { frag: None, .. } => {}
            Landing::Link {
                frag: Some(frag), ..
            } => {
                self.landing = line_frag(&frag).filter(|_| moves);
                match self.frag_row(&frag) {
                    Ok(row) => self.land_top(row),
                    Err(_) if self.landing.is_some() => {}
                    Err(why) => self.status = Some(why),
                }
            }
        }
        cmds
    }

    /// Land on `row` where a link leads to it.
    fn land_top(&mut self, row: u32) {
        self.scroll = self.link_top(row).min(self.max_scroll());
        self.land(row);
    }

    /// Git's answer to [`Cmd::GitSince`]: `diff`, from the file as `commit` left it to the working
    /// tree's, puts the commit's change on the lines where it is now, and so the line a link landed
    /// on, unless the user has moved since. Where git doesn't know the commit the gutter is the
    /// usual one.
    pub(super) fn git_since(
        &mut self,
        doc_gen: u64,
        commit: &str,
        known: bool,
        diff: &str,
    ) -> Vec<Cmd> {
        let on_screen = (self.doc.as_ref()).is_some_and(|d| d.generation == doc_gen);
        let Some(doc) = self.doc_by_gen_mut(doc_gen) else {
            return Vec::new();
        };
        // the answer for another commit, whose diff it was followed from before
        let Some(change) = doc.change.clone().filter(|c| c.commit == commit) else {
            return Vec::new();
        };
        let moved = Moved::new(diff);
        if known {
            doc.marks = Some(LineMarks::of_change(&change, &moved));
        } else {
            doc.set_change(None);
        }
        if !on_screen {
            return Vec::new();
        }
        let asks = (self.doc.as_ref()).filter(|_| !known);
        let cmds = asks.and_then(Document::git_cmd).into_iter().collect();
        if let Some(line) = self.landing.take() {
            let to = moved.line(line).unwrap_or_else(|near| near);
            if to != line || self.landed.is_none() {
                match self.frag_row(&format!("L{to}")) {
                    Ok(row) => self.land_top(row),
                    Err(why) => self.status = Some(why),
                }
            }
        }
        cmds
    }

    /// Keep a document we navigated away from, dropping the least recent beyond the cap, and any
    /// other [`big`] one (MEM-018). It keeps neither its spare layout, which only a resize back to
    /// the width it had before swaps in, nor its searchable text, which a search there builds
    /// again; while a search goes on the text stays, since coming back matches it at once (a 2 MB
    /// note's 8 ms). Four 2 MB notes visited, each searched and resized: the session's peak
    /// 150 → 71 MiB (94 → 66 just visited); the most recent comes back as fast as before, the
    /// others are parsed again, ~1 → 32–40 ms. Past the last [`LAID_OUT`] a document gives up its
    /// layout and searchable text too, and is laid out again as it comes back (MEM-038). What goes
    /// of a document of [`FREED_OFF`] bytes or more is freed by the command it returns (O-034).
    pub(super) fn stash(&mut self, mut doc: Document) -> Option<Cmd> {
        let mut discards: Vec<Discard> = Vec::new();
        let mut discard = |bytes: usize, what: Discard| {
            if bytes >= FREED_OFF {
                discards.push(what);
            }
        };
        let bytes = doc.text.len();
        if let Some(prev) = doc.prev.take() {
            discard(bytes, Box::new(prev));
        }
        if self.search.is_none()
            && let Some(map) = doc.search_map.take()
        {
            discard(bytes, Box::new(map));
        }
        let one_big = big(&doc);
        let gone = |d: &mut Document| d.source == doc.source || one_big && big(d);
        for old in self.cache.extract_if(.., gone) {
            discard(old.text.len(), Box::new(old));
        }
        self.cache.push(doc);
        if self.cache.len() > CACHE {
            let old = self.cache.remove(0);
            discard(old.text.len(), Box::new(old));
        }
        // those before it gave theirs up as they came to its place
        if let Some(i) = self.cache.len().checked_sub(LAID_OUT + 1)
            && let old = &mut self.cache[i]
            && old.laid_out
        {
            discard(old.text.len(), Box::new(old.give_up_layout()));
        }
        Discarded::cmd(discards)
    }

    /// What the status line shows for the focused link: its destination as written, and why
    /// it's broken if it is.
    pub fn focus_text(&self) -> Option<String> {
        let link = self.visible_focus()?;
        let doc = self.doc.as_ref()?;
        doc.doc.links.get(link as usize)?;
        let shown = written_dest(&doc.doc, link);
        Some(match doc.links.get(link as usize) {
            Some(LinkState::Broken(why)) => format!("{shown}  ✗ {why}"),
            _ => shown,
        })
    }
}

/// A link's destination as written: `[[note]]` for a wiki link, `footnote [3]` for a footnote.
pub(super) fn written_dest(doc: &Doc, link: LinkId) -> String {
    let Some(link_ref) = doc.links.get(link as usize) else {
        return String::new();
    };
    match link_ref.kind {
        LinkKind::Footnote(id) => {
            let n = doc.footnotes.get(id as usize).map_or(0, |f| f.number);
            format!("footnote [{n}]")
        }
        LinkKind::Wiki { .. } => format!("[[{}]]", link_ref.dest),
        LinkKind::View => match doc.view.as_ref().and_then(|v| v.to(link)) {
            Some(To::Bytes(bytes)) => place_of(&bytes),
            Some(To::Line(_)) => "its item".to_owned(),
            None => String::new(),
        },
        _ => link_ref.dest.to_string(),
    }
}

/// Where an item's bytes are, as offsets, the last one's among them.
pub(super) fn place_of(bytes: &Bytes) -> String {
    let (start, last) = (bytes.start, bytes.ends()[1].saturating_sub(1));
    match last > start {
        true => format!("bytes {start}–{last}"),
        false => format!("byte {start}"),
    }
}
