//! Search (ADR-12) and the outline: the prompt, `n`/`N`, and the filterable list of headings,
//! links, themes or a table's columns. Both work on messages carrying what the user typed so far,
//! so recordings replay them exactly.

use std::borrow::Cow;
use std::cell::LazyCell;

use ada_hex::view::To;

use super::symbols::Symbol;
use super::{Cmd, Dir, Document, Growth, Input, State};
use crate::doc::{BlockKind, LinkId, LinkKind, TableId, UnitId};
use crate::layout::{Cut, Layout, LineCol, RowKind};
use crate::search::{self, Around, Kept, Match, NewUnits, Projection, Regex, SearchMap, UnitKind};

#[derive(Debug)]
pub struct Search {
    pub pattern: String,
    regex: Regex,
    /// In search-text order; stable across relayouts.
    pub matches: Vec<Match>,
    /// The matches on the current layout.
    pub projection: Projection,
    /// The current match, an index into `matches`.
    pub current: Option<u32>,
    /// While `matches` are only those on the screen the search landed on (SRCH-012): the rest,
    /// found once that frame is out ([`State::search_more`]).
    rest: Option<Rest>,
    /// Where there are more matches than are kept (SRCH-015), which of them are.
    near: Option<Near>,
}

/// The matches kept of a pattern that has more than [`search::MAX_MATCHES`]: those around a screen.
#[derive(Debug)]
struct Near {
    /// The units that have all of their matches.
    units: Kept,
    /// The scroll position they were last looked at for, if the layout is still that one.
    scroll: Option<u32>,
}

impl Near {
    fn of(units: Kept) -> Self {
        Self {
            units,
            scroll: None,
        }
    }
}

/// A search whose first frame showed only the matches on its screen (SRCH-012), and the rest of
/// it as far as it is found.
#[derive(Debug)]
struct Rest {
    /// Where the prompt opened, which the search started from.
    origin: u32,
    /// The matches found so far, from that screen on, then before it.
    found: Around,
}

impl Search {
    /// The match picked.
    fn picked(&self) -> Option<Match> {
        self.matches.get(self.current? as usize).copied()
    }

    /// Where match `m` is in the matches.
    fn index_of(&self, m: &Match) -> Option<u32> {
        let at = (self.matches).binary_search_by_key(&(m.unit, m.start), |m| (m.unit, m.start));
        at.ok().map(|at| at as u32)
    }

    /// `3/17`: the current match's position among the ones on screen, and how many there are;
    /// `…` until they're all known (SRCH-012).
    pub fn counter(&self) -> String {
        if self.rest.is_some() {
            return "…".into();
        }
        let total = self.projection.order.len();
        match self.current.and_then(|c| self.projection.rank(c)) {
            Some(rank) => format!("{}/{total}", rank + 1),
            None => format!("{total}"),
        }
    }
}

/// The matches of `re`, compiled from `pattern`, in text order, and of more than are kept, those
/// around row `row` (SRCH-015) and the units that have all of theirs. A pattern that may match
/// across lines, which can't be matched from there on alone, keeps the text's first.
fn find_near(
    (map, layout): (&SearchMap, &Layout),
    re: &Regex,
    pattern: &str,
    row: u32,
) -> (Vec<Match>, Option<Kept>) {
    if !search::stays_in_line(pattern) {
        return (map.find(re), None);
    }
    let mut around = Around::new(map, layout, row);
    while !around.step(map, re, None) {}
    around.finish()
}

/// The rows below the screen a search looks for its first match on before its first frame
/// (SRCH-012); without one there, it finds them all first. A pattern with no match on so many rows
/// has few, which are found and projected quickly, while the rows walked for none cost: at 2,048,
/// a rare pattern's key on XL took 0.1 ms longer.
const HEAD_ROWS: u32 = 512;

/// The search prompt, while it is open.
#[derive(Debug)]
pub struct Prompt {
    pub input: Input,
    /// Why the input doesn't compile; the previous matches stay meanwhile.
    pub error: Option<String>,
    /// The search before the prompt opened, for `Esc`.
    saved: Option<Search>,
    /// The scroll position when the prompt opened: incremental matches start from it.
    origin: u32,
}

/// What the outline lists.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Listing {
    /// `o`: the headings, indented by level; in a diff, its commits and files (X-174).
    #[default]
    Headings,
    /// `l`: every link, in the order Tab visits them.
    Links,
    /// `T`: the themes, each previewed while it is selected.
    Themes,
    /// `s`: the columns to sort a table by, each ascending and descending, then the source order
    /// if it is sorted; `None` when
    /// no table on screen has rows to sort.
    Columns(Option<TableId>),
}

#[derive(Debug, Default, PartialEq, Eq)]
pub struct Outline {
    pub listing: Listing,
    pub filter: Input,
    /// An index into the filtered entries.
    pub selected: usize,
    /// The theme before the theme list opened, put back unless another one is picked.
    theme: Option<String>,
    /// The theme list shows the light themes, not the dark ones; `←`/`→` switch.
    pub light: bool,
}

/// A source file's definition picked from the outline, and the view it led to: several lead to
/// the file's top, or to its end, so the view alone doesn't say which.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Picked {
    doc_gen: u64,
    scroll: u32,
    id: u32,
}

/// The [`OutlineEntry::id`] of a note's title from its properties, which has no anchor.
pub const TITLE: u32 = u32::MAX;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OutlineEntry<'a> {
    /// The heading's anchor, the link, the theme's index, how to sort a table (see
    /// `sort::entry_id`), a diff's file's index, or a source file's definition's.
    pub id: u32,
    /// The heading level; 0 for links.
    pub level: u8,
    pub(super) place: Place,
    pub text: Cow<'a, str>,
    /// Where a link leads, as written, unless the text already says so; how a diff's file
    /// changed; what a source file's definition defines (`fn`, `struct`).
    pub dest: Option<Cow<'a, str>>,
    pub broken: bool,
}

/// Where an entry of the outline is. A frame shows no entry's, so a whole file's, whose rows are
/// told from its text, are left to be sought for the entries asked about (PGR-017).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Place {
    Row(u32),
    /// The first row of this line of a whole file, from 1.
    Line(u32),
}

/// What is typed to filter the outline by: every word of it occurs in an entry's text or its
/// destination. Smart-case, as search is: ignoring case unless it has an uppercase letter.
struct Filter {
    words: Vec<String>,
    any_case: bool,
}

impl Filter {
    fn new(typed: &str) -> Self {
        let any_case = !typed.chars().any(char::is_uppercase);
        let word = |w: &str| match any_case {
            true => w.to_lowercase(),
            false => w.to_owned(),
        };
        Self {
            words: typed.split_whitespace().map(word).collect(),
            any_case,
        }
    }

    fn takes(&self, text: &str, dest: Option<&str>) -> bool {
        let read = |s| match self.any_case {
            true => Cow::Owned(str::to_lowercase(s)),
            false => Cow::Borrowed(s),
        };
        let (text, dest) = (read(text), dest.map(read));
        (self.words.iter())
            .all(|w| text.contains(w) || dest.as_ref().is_some_and(|d| d.contains(w)))
    }
}

/// The lines a view lists (ACT-006): its tree's, by depth, and its parts' headings.
fn view_entries(doc: &Document) -> Vec<OutlineEntry<'_>> {
    let listed = doc.doc.view.iter().flat_map(|v| &v.outline);
    (listed.enumerate())
        .filter_map(|(i, listed)| {
            Some(OutlineEntry {
                id: i as u32,
                level: u8::try_from(listed.level.saturating_add(1)).unwrap_or(u8::MAX),
                place: Place::Line(listed.line.checked_add(1)?),
                text: Cow::Borrowed(view_line(doc, listed.line)?.get(listed.start as usize..)?),
                dest: None,
                broken: false,
            })
        })
        .collect()
}

/// The text of a view's line `line`, from 0.
fn view_line(doc: &Document, line: u32) -> Option<&str> {
    let BlockKind::Code(code) = &doc.doc.blocks.first()?.kind else {
        return None;
    };
    let start = *doc.doc.line_starts.get(line as usize)?;
    code.text.get(start as usize..)?.split('\n').next()
}

/// A view's links from its tree, with the text of each and the bytes it leads to (ACT-006): not
/// those of the bytes, two digits each, which lead back.
fn view_links(doc: &Document) -> Vec<OutlineEntry<'_>> {
    let to_bytes = |link| {
        let to = doc.doc.view.as_ref().and_then(|v| v.to(link));
        matches!(to, Some(To::Bytes(_)))
    };
    let links = doc.doc.code_links.iter().filter(|l| to_bytes(l.link));
    links
        .filter_map(|l| {
            let text = view_line(doc, l.line)?;
            Some(OutlineEntry {
                id: l.link,
                level: 0,
                place: Place::Line(l.line.checked_add(1)?),
                text: Cow::Borrowed(text.get(l.start as usize..l.end as usize)?),
                dest: Some(Cow::Owned(super::nav::written_dest(&doc.doc, l.link))),
                broken: false,
            })
        })
        .collect()
}

/// Each link once, in row order, with the text it renders as: the text of its spans on every
/// row it spans, whitespace collapsed.
pub(super) fn link_entries(doc: &Document) -> Vec<OutlineEntry<'_>> {
    if doc.is_view() {
        return view_links(doc);
    }
    let layout = &doc.layout;
    let mut entries: Vec<OutlineEntry<'_>> = Vec::new();
    // per link: its entry, and the last row its text was taken from
    let mut seen: Vec<Option<(usize, u32)>> = vec![None; doc.doc.links.len()];
    for hit in layout.hits.iter().filter(|h| doc.shows(h.link)) {
        let Some(slot) = seen.get_mut(hit.link as usize) else {
            continue;
        };
        let at = match *slot {
            Some((_, row)) if row == hit.row => continue,
            Some((at, _)) => at,
            None => {
                entries.push(OutlineEntry {
                    id: hit.link,
                    level: 0,
                    place: Place::Row(hit.row),
                    text: Cow::Owned(String::new()),
                    dest: None,
                    broken: doc.is_broken(hit.link),
                });
                entries.len() - 1
            }
        };
        *slot = Some((at, hit.row));
        if hit.row >= layout.row_count() {
            continue;
        }
        let text = entries[at].text.to_mut();
        if !hit.joined {
            text.push(' ');
        }
        for (t, _) in layout
            .spans(hit.row as usize)
            .filter(|(_, s)| s.link() == Some(hit.link))
        {
            text.push_str(&t);
        }
    }
    for entry in &mut entries {
        let text = entry.text.split_whitespace().collect::<Vec<_>>().join(" ");
        let Some(link) = doc.doc.links.get(entry.id as usize) else {
            continue;
        };
        let written = super::nav::written_dest(&doc.doc, entry.id);
        if text.is_empty() {
            entry.text = Cow::Owned(written);
        } else {
            entry.dest = (text != *link.dest).then_some(Cow::Owned(written));
            entry.text = Cow::Owned(text);
        }
    }
    entries
}

impl State {
    /// Run the search pattern again: the document changed.
    pub(super) fn rematch(&mut self) {
        let (Some(search), Some(doc)) = (&mut self.search, &mut self.doc) else {
            return;
        };
        let (map, layout) = doc.search_view();
        let on = (map, layout);
        let (matches, units) = find_near(on, &search.regex, &search.pattern, self.scroll);
        search.matches = matches;
        search.near = units.map(Near::of);
        search.current = None;
        self.reproject();
    }

    /// [`State::rematch`] for a document just loaded, whose scroll position isn't known yet: of
    /// more matches than are kept, those near it are found once it is
    /// ([`State::keep_matches_near`]).
    pub(super) fn rematch_loaded(&mut self) {
        let Some(search) = self.search.as_mut().filter(|s| s.near.is_some()) else {
            return self.rematch();
        };
        search.matches = Vec::new();
        search.projection = Projection::default();
        search.current = None;
        search.near = Some(Near::of(Kept::default()));
    }

    /// Where a search has more matches than are kept (SRCH-015) and the screen moved off those that
    /// are, keep the ones around it instead. For the end of `update`, whatever moved it.
    pub(super) fn keep_matches_near(&mut self) {
        let height = self.viewport_height().max(1);
        let (Some(search), Some(doc)) = (&mut self.search, &self.doc) else {
            return;
        };
        let Some(near) = &mut search.near else {
            return;
        };
        if doc.layout.is_partial() || near.scroll == Some(self.scroll) {
            return;
        }
        near.scroll = Some(self.scroll);
        let rows = self.scroll..self.scroll + height;
        // matches none of which are found yet, or a unit without all of its own
        let all_kept = near.units.iter().any(|r| !r.is_empty())
            && doc.search_map.as_ref().is_some_and(|map| {
                (search::units_on(map, &doc.layout, rows).iter())
                    .all(|u| near.units.iter().any(|r| r.contains(u)))
            });
        if !all_kept {
            self.search_around(self.scroll);
        }
    }

    /// Keep the matches around row `row`, of a search that has more than are kept; the match
    /// picked stays picked where it is one of them.
    fn search_around(&mut self, row: u32) {
        let height = self.viewport_height();
        let (Some(search), Some(doc)) = (&mut self.search, &mut self.doc) else {
            return;
        };
        if search.near.is_none() {
            return;
        }
        let picked = search.picked();
        let (map, layout) = doc.search_view();
        let on = (map, layout);
        let (mut matches, units) = find_near(on, &search.regex, &search.pattern, row);
        if units.is_some() {
            // and units far from those beside them on screen: a card's header, footnotes
            let rows = row..row.saturating_add(height).min(layout.row_count());
            search::merge(
                &mut matches,
                &search::head(map, &search.regex, layout, rows).0,
            );
        }
        search.projection = Projection::new(map, &matches, layout);
        search.matches = matches;
        search.near = units.map(|units| Near {
            units,
            scroll: Some(self.scroll),
        });
        search.current = picked.and_then(|m| search.index_of(&m));
    }

    /// [`State::rematch`] after the document grew (FEAT-027) by the lines from `first` on: only
    /// those are matched, and where they were laid out after the rows it had, only their matches
    /// projected (SRCH-004). The match picked stays picked. A pattern that may match across lines
    /// is matched whole.
    pub(super) fn rematch_grown(&mut self, first: UnitId, grown: Growth) {
        let (Some(search), Some(doc)) = (&mut self.search, &self.doc) else {
            return;
        };
        let Some(map) = (doc.search_map.as_ref())
            .filter(|map| map.find_new(&search.regex, first, &mut search.matches))
        else {
            return self.rematch_kept();
        };
        if search.near.is_none()
            && search.matches.len() >= search::MAX_MATCHES
            && let Some(last) = search.matches.last()
        {
            search.near = Some(Near::of([0..last.unit, 0..0, 0..0]));
        }
        if grown != Growth::After {
            return self.reproject();
        }
        (search.projection).grow(map, &search.matches, &doc.layout);
        #[cfg(test)]
        super::tests::PROJECTED.set(super::tests::PROJECTED.get() + 1);
    }

    /// [`State::rematch`] for the search from before the prompt, under which the document may have
    /// changed, or after it grew: the match picked stays picked.
    pub(super) fn rematch_kept(&mut self) {
        let before = (self.search.as_ref()).map(|s| (s.current, s.picked(), s.near.is_some()));
        self.rematch();
        if let (Some(search), Some((current, picked, some))) = (&mut self.search, before) {
            search.current = match some || search.near.is_some() {
                // not the same ones kept, perhaps
                true => picked.and_then(|m| search.index_of(&m)),
                false => current.filter(|&c| (c as usize) < search.matches.len()),
            };
        }
    }

    /// [`State::rematch`] after a reload that kept the searchable text but for `units` (SRCH-008):
    /// only those are matched, and where the layout was kept too, but for `rows`, only their matches
    /// projected. A pattern that may match across units is matched whole.
    pub(super) fn rematch_new(&mut self, units: &NewUnits, rows: Option<Cut>) {
        let (Some(search), Some(doc)) = (&mut self.search, &self.doc) else {
            return;
        };
        let found = search::rematch(&search.regex, &search.pattern, &search.matches, units);
        let (Some((matches, cuts)), Some(map)) = (found, &doc.search_map) else {
            return self.rematch_loaded();
        };
        search.matches = matches;
        search.current = None;
        let Some(rows) = rows else {
            return self.reproject();
        };
        let old = std::mem::take(&mut search.projection);
        let matches = (&search.matches[..], &cuts);
        search.projection = old.splice(map, matches, (&doc.layout, &rows));
        #[cfg(test)]
        super::tests::PROJECTED.set(super::tests::PROJECTED.get() + 1);
    }

    /// Project the matches onto the current layout.
    pub(super) fn reproject(&mut self) {
        let (Some(search), Some(doc)) = (&mut self.search, &mut self.doc) else {
            return;
        };
        let (map, layout) = doc.search_view();
        search.projection = Projection::new(map, &search.matches, layout);
        if let Some(near) = &mut search.near {
            near.scroll = None;
        }
    }

    /// A search for `regex` from the scroll position. In the event loop, for a pattern whose
    /// matches [stay in a line](search::stays_in_line), only those on the screen the search lands
    /// on are found at first (SRCH-012): the frame waits for no others.
    fn new_search(&mut self, pattern: String, regex: Regex) -> Option<Search> {
        let head = (self.head_first && search::stays_in_line(&pattern))
            .then(|| self.search_head(&regex))
            .flatten();
        let (map, layout) = self.doc.as_mut()?.search_view();
        let ((matches, projection), rest, units) = match head {
            Some(head) => {
                let rest = Rest {
                    origin: self.scroll,
                    found: Around::new(map, layout, self.scroll),
                };
                (head, Some(rest), None)
            }
            None => {
                let (mut matches, units) = find_near((map, layout), &regex, &pattern, self.scroll);
                if units.is_some()
                    && let Some((on_screen, _)) = self.search_head(&regex)
                {
                    search::merge(&mut matches, &on_screen);
                }
                let (map, layout) = self.doc.as_mut()?.search_view();
                let projection = Projection::new(map, &matches, layout);
                ((matches, projection), None, units)
            }
        };
        Some(Search {
            pattern,
            regex,
            matches,
            projection,
            current: None,
            rest,
            near: units.map(Near::of),
        })
    }

    /// The matches of `regex` on the rows a search from the scroll position shows, and their
    /// projection: from the screen on, the rows taken growing until a match starts on them, then
    /// the screen that match is revealed on ([`search::head`]). `None` where none is near.
    fn search_head(&mut self, regex: &Regex) -> Option<(Vec<Match>, Projection)> {
        let (top, height, max) = (self.scroll, self.viewport_height(), self.max_scroll());
        let doc = self.doc.as_mut().filter(|d| !d.layout.is_partial())?;
        let (map, layout) = doc.search_view();
        let rows = layout.row_count();
        let mut end = top.saturating_add(height.max(1));
        // where the rows searched start: past those found to have no match
        let mut from = top;
        loop {
            let (matches, projection) = search::head(map, regex, layout, from..end.min(rows));
            if let Some(&at) = projection.order.get(projection.above(top)) {
                // where `reveal_match` puts it
                let row = projection.row_of(at)?;
                let shown = match row < top + height {
                    true => top + height,
                    false => row.saturating_sub(height / 3).min(max) + height,
                };
                if shown <= end || end >= rows {
                    return Some((matches, projection));
                }
                end = shown;
            } else if end >= rows || end - top >= HEAD_ROWS {
                return None;
            } else {
                if matches.is_empty() {
                    from = end;
                }
                end = top + 2 * (end - top);
            }
        }
    }

    /// Whether the search's first frame showed only the matches on its screen, the rest to come
    /// (SRCH-012).
    pub(super) fn search_partial(&self) -> bool {
        self.search.as_ref().is_some_and(|s| s.rest.is_some())
    }

    /// Find the rest of a search whose first frame showed only its screen's matches (SRCH-012),
    /// `bytes` of its text at a time or all at once; true once they're all found and projected,
    /// and the match is picked from the screen the prompt opened on, as a search of them all
    /// picks it.
    pub(super) fn search_more(&mut self, bytes: Option<usize>) -> bool {
        let (Some(search), Some(doc)) = (&mut self.search, &mut self.doc) else {
            return false;
        };
        let Some(rest) = &mut search.rest else {
            return false;
        };
        let (map, layout) = doc.search_view();
        while !rest.found.step(map, &search.regex, bytes) {
            if bytes.is_some() {
                return false;
            }
        }
        let Some(Rest { origin, found }) = search.rest.take() else {
            return false;
        };
        let (mut matches, units) = found.finish();
        if units.is_some() {
            // the first frame's stay: some may be in units far from those beside them on screen
            search::merge(&mut matches, &search.matches);
        }
        search.projection = Projection::new(map, &matches, layout);
        search.matches = matches;
        search.near = units.map(Near::of);
        search.current = None;
        self.scroll = origin;
        self.step_match(Dir::Next, false);
        self.keep_matches_near();
        true
    }

    /// Bring match `at` on screen, a third of the way down, unless it already is.
    fn reveal_match(&mut self, at: u32) {
        let Some(search) = &self.search else {
            return;
        };
        let Some(cells) = search.projection.first_cells(at) else {
            return;
        };
        let (row, window, cols) = (cells.row, cells.window, cells.cols.clone());
        let height = self.viewport_height();
        if !(self.scroll..self.scroll + height).contains(&row) {
            self.scroll = row.saturating_sub(height / 3).min(self.max_scroll());
        }
        // in a block that scrolls sideways, bring it into the window
        let block = self
            .doc
            .as_ref()
            .and_then(|d| match d.layout.row(row).kind {
                RowKind::Code { block, .. } | RowKind::Diagram { block, .. } => {
                    d.layout.code.get(block as usize).copied()
                }
                _ => None,
            });
        if let (Some(start), Some(info)) = (window, block) {
            let (start, window) = (LineCol::from(start.get()), LineCol::from(info.window));
            let (a, b) = (
                cols.start.saturating_sub(start),
                cols.end.saturating_sub(start),
            );
            let x = self.code_x.min(info.max_x());
            if a < x || b > x.saturating_add(window) {
                self.code_x = a.saturating_sub(window / 3).min(info.max_x());
            }
        }
    }

    /// Build the searchable text of the document on screen, if the prompt is open and it isn't
    /// built yet: the first letter typed needs it. For the event loop, once the prompt's frame is
    /// out and nothing waits (SRCH-007); without it, that letter builds it, so a replay finds the
    /// same. Not while a document loads, which takes this one's place.
    pub(super) fn ready_search(&mut self) {
        if self.prompt.is_none() || self.loading() {
            return;
        }
        if let Some(doc) = &mut self.doc {
            doc.search_map();
        }
    }

    pub(super) fn search_open(&mut self) -> Vec<Cmd> {
        let cmds = self.outline_close();
        self.prompt = Some(Prompt {
            input: Input::default(),
            error: None,
            saved: self.search.take(),
            origin: self.scroll,
        });
        cmds
    }

    /// Incremental search: match as the pattern is typed, from where the prompt opened. A move
    /// of the cursor alone searches nothing.
    pub(super) fn search_input(&mut self, input: Input) {
        let Some(prompt) = &mut self.prompt else {
            return;
        };
        let unchanged = prompt.input.text() == input.text();
        let pattern = input.text().to_owned();
        prompt.input = input;
        if unchanged {
            return;
        }
        let origin = prompt.origin;
        if pattern.is_empty() {
            prompt.error = None;
            self.search = None;
            self.scroll = origin;
            return;
        }
        let regex = match search::compile(&pattern) {
            Ok(regex) => regex,
            Err(e) => {
                prompt.error = Some(e);
                return;
            }
        };
        prompt.error = None;
        self.scroll = origin;
        self.search = self.new_search(pattern, regex);
        self.step_match(Dir::Next, false);
    }

    pub(super) fn search_submit(&mut self) {
        let Some(prompt) = self.prompt.take() else {
            return;
        };
        if prompt.input.is_empty() || prompt.error.is_some() {
            // An empty pattern repeats the previous search, like vim.
            if let Some(e) = &prompt.error {
                self.status = Some(format!("bad pattern: {e}"));
            }
            self.search = prompt.saved;
            self.scroll = prompt.origin;
            self.rematch_kept();
            if prompt.error.is_none() {
                self.search_next(Dir::Next);
            }
            return;
        }
        if let Some(search) = &self.search
            && search.projection.order.is_empty()
        {
            self.status = Some(format!("pattern not found: {}", search.pattern));
        }
    }

    pub(super) fn search_cancel(&mut self) {
        let Some(prompt) = self.prompt.take() else {
            return;
        };
        self.search = prompt.saved;
        self.scroll = prompt.origin;
        self.rematch_kept();
    }

    /// `n` / `N`.
    pub(super) fn search_next(&mut self, dir: Dir) {
        // a diff's files, until a search is made (X-174)
        if self.search.is_none() && self.jump_file(dir) {
            return;
        }
        match &self.search {
            None => self.status = Some("no previous search: / starts one".into()),
            Some(s) if s.projection.order.is_empty() => {
                self.status = Some(format!("pattern not found: {}", s.pattern));
            }
            Some(_) => self.step_match(dir, true),
        }
    }

    /// Make the next match current: after the current one if it's on screen, otherwise the
    /// first one from the top of the viewport (or the last one from its bottom, going back).
    fn step_match(&mut self, dir: Dir, from_current: bool) {
        let Some(search) = &self.search else {
            return;
        };
        let p = &search.projection;
        if p.order.is_empty() {
            return;
        }
        let (top, bottom) = (self.scroll, self.scroll + self.viewport_height());
        let row = |rank: usize| p.row_of(p.order[rank]).unwrap_or(0);
        let current = search
            .current
            .filter(|_| from_current)
            .and_then(|c| p.rank(c))
            .map(|r| r as usize)
            .filter(|&r| (top..bottom).contains(&row(r)));
        let last = p.order.len() - 1;
        let (next, wrapped) = match (current, dir) {
            (Some(r), Dir::Next) if r < last => (r + 1, false),
            (Some(_), Dir::Next) => (0, true),
            (Some(r), Dir::Prev) if r > 0 => (r - 1, false),
            (Some(_), Dir::Prev) => (last, true),
            (None, Dir::Next) => match p.above(top) {
                r if r <= last => (r, false),
                _ => (0, true),
            },
            (None, Dir::Prev) => match p.above(bottom).checked_sub(1) {
                Some(r) => (r, false),
                None => (last, true),
            },
        };
        let mut at = p.order[next];
        // the text's first or last match, not that of those kept (SRCH-015)
        if wrapped && search.near.is_some() {
            let rows = self.doc.as_ref().map_or(0, |d| d.layout.row_count());
            self.search_around(match dir {
                Dir::Next => 0,
                Dir::Prev => rows.saturating_sub(self.viewport_height()),
            });
            let order = self.search.as_ref().map(|s| &s.projection.order[..]);
            let end = order.and_then(|o| match dir {
                Dir::Next => o.first(),
                Dir::Prev => o.last(),
            });
            let Some(&end) = end else {
                return;
            };
            at = end;
        }
        if wrapped && from_current {
            self.status = Some(match dir {
                Dir::Next => "search wrapped to the top".into(),
                Dir::Prev => "search wrapped to the bottom".into(),
            });
        }
        if let Some(search) = &mut self.search {
            search.current = Some(at);
        }
        self.reveal_match(at);
    }

    /// The current match, when it is in hidden text: what kind of text, the text, and the
    /// matched bytes in it.
    pub fn hidden_match(&self) -> Option<(&'static str, &str, std::ops::Range<usize>)> {
        let search = self.search.as_ref()?;
        let m = search.matches.get(search.current? as usize)?;
        let doc = self.doc.as_ref()?;
        let map = doc.search_map.as_ref()?;
        let kind = match map.kind(m.unit)? {
            UnitKind::Hidden { owner } => match doc.doc.links.get(owner as usize)?.kind {
                LinkKind::Image => "image",
                LinkKind::Wiki { .. } => "wiki",
                _ => "link",
            },
            // typeset math's TeX (OBS-003)
            UnitKind::Behind { .. } => "tex",
            UnitKind::Visible => return None,
        };
        Some((
            kind,
            map.unit_text(m.unit),
            m.start as usize..m.end as usize,
        ))
    }

    /// Everything the outline lists, before filtering.
    pub fn outline_all(&self) -> Vec<OutlineEntry<'_>> {
        let Some(outline) = &self.outline else {
            return Vec::new();
        };
        match (outline.listing, &self.doc) {
            (Listing::Themes, _) => self
                .themes
                .iter()
                .enumerate()
                .filter(|(_, t)| t.is_light() == outline.light)
                .map(|(i, t)| OutlineEntry {
                    id: i as u32,
                    level: 0,
                    place: Place::Row(0),
                    text: Cow::Borrowed(&t.name),
                    dest: (outline.theme.as_ref() == Some(&t.name)).then(|| "current".into()),
                    broken: false,
                })
                .collect(),
            (_, None) => Vec::new(),
            (Listing::Headings, Some(doc)) if doc.is_diff() => (doc.diff_files().iter())
                .enumerate()
                .map(|(i, f)| OutlineEntry {
                    id: i as u32,
                    level: f.level,
                    place: Place::Line(f.line),
                    text: Cow::Borrowed(&f.name),
                    dest: f.note.as_deref().map(Cow::Borrowed),
                    broken: false,
                })
                .collect(),
            (Listing::Headings, Some(doc)) if doc.is_view() => view_entries(doc),
            (Listing::Headings, Some(doc)) if doc.is_man_page() => (doc.chapters().iter())
                .enumerate()
                .map(|(i, c)| OutlineEntry {
                    id: i as u32,
                    level: c.level,
                    place: Place::Line(c.line),
                    text: Cow::Borrowed(&c.name),
                    dest: None,
                    broken: false,
                })
                .collect(),
            (Listing::Headings, Some(doc)) if doc.is_source() => (doc.symbols().iter())
                .enumerate()
                .map(|(i, s)| OutlineEntry {
                    id: i as u32,
                    level: s.level,
                    place: Place::Line(s.line),
                    text: Cow::Borrowed(&s.name),
                    dest: Some(Cow::Borrowed(s.kind.label())),
                    broken: false,
                })
                .collect(),
            // a note without an H1 is headed by its properties' title (ADR-46), at the top
            (Listing::Headings, Some(doc)) => (doc.title())
                .map(|title| OutlineEntry {
                    id: TITLE,
                    level: 1,
                    place: Place::Row(0),
                    text: Cow::Borrowed(title),
                    dest: None,
                    broken: false,
                })
                .into_iter()
                .chain(doc.layout.headings.iter().filter_map(|h| {
                    Some(OutlineEntry {
                        id: h.anchor,
                        level: h.level,
                        place: Place::Row(h.row),
                        text: Cow::Borrowed(&doc.doc.anchors.get(h.anchor as usize)?.text),
                        dest: None,
                        broken: false,
                    })
                }))
                .collect(),
            (Listing::Links, Some(doc)) => link_entries(doc),
            (Listing::Columns(None), Some(_)) => Vec::new(),
            (Listing::Columns(Some(id)), Some(_)) => self.column_entries(id),
        }
    }

    /// What the outline lists, filtered.
    pub fn outline_entries(&self) -> Vec<OutlineEntry<'_>> {
        let mut entries = self.outline_all();
        self.filter_entries(&mut entries);
        entries
    }

    /// Leave of `entries`, all the outline lists, those its filter takes.
    pub fn filter_entries(&self, entries: &mut Vec<OutlineEntry<'_>>) {
        let typed = self.outline.as_ref().map_or("", |o| o.filter.text());
        let filter = Filter::new(typed);
        if !filter.words.is_empty() {
            entries.retain(|e| filter.takes(&e.text, e.dest.as_deref()));
        }
    }

    /// The row `entry` of the outline is on.
    pub(super) fn entry_row(&self, entry: &OutlineEntry<'_>) -> u32 {
        match (entry.place, &self.doc) {
            (Place::Row(row), _) => row,
            (Place::Line(line), Some(doc)) => doc.layout.row_for_line(line).unwrap_or(0),
            (Place::Line(_), None) => 0,
        }
    }

    /// Whether an entry of the outline is above row `row`. A line's own row isn't sought, but the
    /// first line that starts on `row` or below it, once for all of them.
    fn above(&self, row: u32) -> impl Fn(&OutlineEntry<'_>) -> bool {
        let first = LazyCell::new(move || {
            let layout = &self.doc.as_ref()?.layout;
            let line = layout.get_row(row)?.src.start;
            let starts = layout.row_for_line(line) == Some(row);
            Some(if starts { line } else { line + 1 })
        });
        move |entry| match entry.place {
            Place::Row(at) => at < row,
            Place::Line(line) => first.is_none_or(|first| line < first),
        }
    }

    /// The row a source file's definition `symbol` is jumped to at, its comment above it
    /// (FEAT-036).
    fn definition_top(&self, doc: &Document, symbol: &Symbol) -> Option<u32> {
        let row = doc.layout.row_for_line(symbol.line)?;
        let above = doc.layout.row_for_line(symbol.doc).unwrap_or(row);
        Some(self.context_top(row, above))
    }

    /// Where the outline of a source file's definitions opens: at the one picked last, if the
    /// view hasn't moved since; or else at the last one whose jump leads to the view or above.
    fn definition_open(&self, doc: &Document, entries: &[OutlineEntry<'_>]) -> Option<usize> {
        let picked = self
            .picked
            .filter(|p| p.doc_gen == doc.generation && p.scroll == self.scroll)
            .and_then(|p| entries.iter().position(|e| e.id == p.id));
        // many lead to the top of the file: there, the first
        if picked.is_some() || self.scroll == 0 {
            return picked;
        }
        let symbols = doc.symbols();
        entries.iter().rposition(|e| {
            let symbol = symbols.get(e.id as usize);
            let top = symbol.and_then(|s| self.definition_top(doc, s));
            top.is_some_and(|top| top <= self.scroll)
        })
    }

    /// Open the outline at the heading the view is in, at the focused link or the first one on
    /// screen, at the current theme, or at the other way round from how the table is sorted.
    pub(super) fn open_outline(&mut self, listing: Listing) -> Vec<Cmd> {
        let cmds = self.outline_close();
        self.prompt = None;
        self.outline = Some(Outline {
            listing,
            theme: (listing == Listing::Themes).then(|| self.theme.name.clone()),
            light: self.designed.is_light(),
            ..Outline::default()
        });
        let (scroll, focus) = (self.scroll, self.visible_focus());
        let entries = self.outline_all();
        let selected = match listing {
            Listing::Headings => match self.doc.as_ref().filter(|d| d.is_source()) {
                Some(doc) => self.definition_open(doc, &entries),
                None => entries.iter().rposition(self.above(scroll + 1)),
            },
            Listing::Links => entries
                .iter()
                .position(|e| Some(e.id) == focus)
                .or_else(|| {
                    let above = self.above(scroll);
                    entries.iter().position(|e| !above(e))
                })
                .or(entries.len().checked_sub(1)),
            Listing::Themes => entries.iter().position(|e| e.dest.is_some()),
            Listing::Columns(table) => {
                let open = table.and_then(|t| self.column_to_open(t));
                entries.iter().position(|e| Some(e.id) == open)
            }
        };
        let selected = selected.unwrap_or(0);
        if let Some(outline) = &mut self.outline {
            outline.selected = selected;
        }
        cmds
    }

    /// Close the outline; the theme list puts back the theme it opened on.
    pub(super) fn outline_close(&mut self) -> Vec<Cmd> {
        match self.outline.take().and_then(|o| o.theme) {
            Some(name) => self.switch_theme(&name),
            None => Vec::new(),
        }
    }

    /// In the theme list, show the selected theme; or the one it opened on, when the filter
    /// leaves none.
    pub(super) fn preview_theme(&mut self) -> Vec<Cmd> {
        let Some(outline) = self
            .outline
            .as_ref()
            .filter(|o| o.listing == Listing::Themes)
        else {
            return Vec::new();
        };
        let selected = self.outline_entries().get(outline.selected).map(|e| e.id);
        let name = match selected.and_then(|i| self.themes.get(i as usize)) {
            Some(theme) => theme.name.clone(),
            None => outline.theme.clone().unwrap_or_default(),
        };
        self.switch_theme(&name)
    }

    /// In the theme list, `←` lists the dark themes and `→` the light ones, at the selected
    /// theme's counterpart: the first one sharing the most `-`-separated words of its name, as
    /// `gruvbox-light` does `gruvbox-dark`'s. The filter stays.
    pub(super) fn themes_tone(&mut self, dir: Dir) -> Vec<Cmd> {
        let light = dir == Dir::Next;
        let Some(outline) = self
            .outline
            .as_ref()
            .filter(|o| o.listing == Listing::Themes && o.light != light)
        else {
            return Vec::new();
        };
        let selected = self
            .outline_entries()
            .get(outline.selected)
            .map(|e| e.text.clone().into_owned());
        if let Some(outline) = &mut self.outline {
            outline.light = light;
        }
        let shared = |name: &str| {
            let words = selected.as_deref().unwrap_or("").split('-');
            words
                .zip(name.split('-'))
                .take_while(|(a, b)| a == b)
                .count()
        };
        let entries = self.outline_entries();
        // the first of the most alike, as `max_by_key` would take the last
        let best = entries
            .iter()
            .enumerate()
            .rev()
            .max_by_key(|(_, e)| shared(&e.text))
            .map_or(0, |(i, _)| i);
        if let Some(outline) = &mut self.outline {
            outline.selected = best;
        }
        self.preview_theme()
    }

    /// The filter typed so far, or only its cursor moved.
    pub(super) fn outline_filter(&mut self, filter: Input) {
        let Some(outline) = &mut self.outline else {
            return;
        };
        if outline.filter.text() == filter.text() {
            outline.filter = filter;
            return;
        }
        let at = outline.selected;
        let selected = self.outline_entries().get(at).map(|e| e.id);
        if let Some(outline) = &mut self.outline {
            outline.filter = filter;
        }
        let keep = self
            .outline_entries()
            .iter()
            .position(|e| Some(e.id) == selected);
        if let Some(outline) = &mut self.outline {
            outline.selected = keep.unwrap_or(0);
        }
    }

    pub(super) fn outline_move(&mut self, by: i32) {
        let len = self.outline_entries().len();
        if let Some(outline) = &mut self.outline {
            let target = outline.selected as i64 + i64::from(by);
            outline.selected = target.clamp(0, len.saturating_sub(1) as i64) as usize;
        }
    }

    /// Jump to the heading, or to the definition with its comment above it; bring the link on
    /// screen, a third of the way down, and focus it, so `Enter` follows it; keep the theme on
    /// show; or sort the table by the column.
    pub(super) fn outline_pick(&mut self) -> Vec<Cmd> {
        let picked = self
            .outline_entries()
            .get(self.outline.as_ref().map_or(0, |o| o.selected))
            .map(|e| (e.id, self.entry_row(e)));
        let (Some(outline), Some((id, row))) = (self.outline.take(), picked) else {
            return Vec::new();
        };
        match outline.listing {
            Listing::Headings => {
                let source = self.doc.as_ref().filter(|d| d.is_source());
                let top = source.and_then(|doc| {
                    let above = doc.symbols().get(id as usize)?.doc;
                    let above = doc.layout.row_for_line(above).unwrap_or(row);
                    Some((doc.generation, self.context_top(row, above)))
                });
                self.jump_local(top.map_or(row, |(_, top)| top));
                self.land(row);
                self.picked = top.map(|(doc_gen, _)| Picked {
                    doc_gen,
                    scroll: self.scroll,
                    id,
                });
            }
            Listing::Links => {
                if !self.visible(row) {
                    self.jump_local(row.saturating_sub(self.viewport_height() / 3));
                    // a third of the way down can still be under a pinned header
                    self.reveal(row);
                }
                self.focus = Some(id as LinkId);
            }
            Listing::Themes => self.status = Some(format!("theme: {}", self.theme.name)),
            Listing::Columns(None) => {}
            Listing::Columns(Some(table)) => return self.sort_column(table, id),
        }
        self.visible_jobs()
    }
}

#[cfg(test)]
mod tests {
    use super::Filter;

    fn matches_filter(text: &str, filter: &str) -> bool {
        Filter::new(filter).takes(text, None)
    }

    #[test]
    fn outline_filters_by_words() {
        assert!(matches_filter("P4 · Links, history", "hist p4"));
        assert!(matches_filter("anything", ""));
        assert!(!matches_filter("P4 · Links", "search"));
        // a word is in the text or in the destination, not across them
        let link = |filter: &str| Filter::new(filter).takes("The Plan", Some("plan.md#Next"));
        assert!(link("the next") && link("plan.md") && link("Plan Next"));
        assert!(!link("planplan") && !link("Plan the"));
    }

    #[test]
    fn outline_filters_are_smart_case() {
        assert!(matches_filter("P4 · Links, history", "links"));
        assert!(matches_filter("P4 · Links, history", "Links"));
        assert!(!matches_filter("P4 · links, history", "Links"));
        assert!(
            !matches_filter("P4 · Links, history", "History links"),
            "one uppercase letter makes every word case-sensitive"
        );
        assert!(matches_filter("Ärger", "ärger"));
        assert!(!matches_filter("ärger", "Ärger"));
    }
}
