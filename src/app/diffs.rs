//! A diff's files and commits (X-174): where `n`/`N` jump to before any search, and what `o`
//! lists in place of headings, each file with how it changed. Its paths and hunks as links
//! (FEAT-029, FEAT-030), and what a commit changed in the file one leads to (ACT-004).

use crate::doc::{CodeLink, Doc, ImageSize, LinkId, LinkKind, LinkRef, code_lines, more_lines};
use crate::git::{Change, Run};
use crate::layout::Layout;

/// A file in a diff, or a commit in `git log -p`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DiffFile {
    /// The line (from 1) it starts on: its `diff …` line (or `--- ` line, in a diff without
    /// them), or the commit's `commit <hash>` line.
    pub line: u32,
    /// 1 for a commit, and for a file when the diff has no commits; 2 for a commit's files.
    pub level: u8,
    /// The file's path, or a commit's short hash and subject.
    pub name: String,
    /// How a file changed: `added`, `renamed from …`, `binary`, and its lines `+12 -3`.
    pub note: Option<String>,
    pub commit: bool,
}

/// Every file and commit in a diff, in order. A file starts at each `diff …` line, or in a diff
/// without them at each `--- ` line with a `+++ ` line after it (a context diff's `*** ` and
/// `--- ` lines with its `***************` after them), outside a hunk. A commit starts at
/// each `commit <hash>` line, a `format-patch` mail's `From <hash>` and an annotated tag's
/// `tag <name>` (PGR-004). In a git diff with none of them (`git log -p --oneline`, a custom
/// `--format`), a commit's header is the text between files: its first line at the margin.
pub fn files(text: &str) -> Vec<DiffFile> {
    let lines: Vec<&str> = code_lines(text).collect();
    let git = lines.iter().any(|l| l.starts_with("diff "));
    // commits named by their header's first line, when no line names one as git's formats do
    let bare = !lines
        .iter()
        .enumerate()
        .any(|(i, l)| commit_header(l, lines.get(i + 1).copied()).is_some())
        && lines.iter().any(|l| is_git_file(l));
    let mut found = Vec::new();
    let mut file: Option<Parts> = None;
    // the commit still waiting for its subject, and where its header has it
    let mut subject: Option<(usize, Subject)> = None;
    let mut hunk = Hunk::None;
    // between files, where a bare commit's header is, and none named in it yet
    let mut gap = bare;
    for (i, &l) in lines.iter().enumerate() {
        let was = !matches!(hunk, Hunk::None);
        if hunk.takes(l, file.as_mut()) {
            continue;
        }
        let next = lines.get(i + 1).copied();
        if let Some((name, how)) = commit_header(l, next) {
            found.extend(file.take().map(Parts::finish));
            subject = Some((found.len(), how));
            found.push(DiffFile {
                line: i as u32 + 1,
                level: 1,
                name,
                note: None,
                commit: true,
            });
            continue;
        }
        // a hunk's end, or a file's header without hunks ending at a line that's no part of it
        gap |= bare
            && (was
                || file
                    .as_ref()
                    .is_some_and(|f| !f.hunks && !f.patch && !is_header(l)));
        let starts = if git {
            l.starts_with("diff ")
        } else {
            l.starts_with("--- ") && next.is_some_and(|n| n.starts_with("+++ "))
                || is_context_file(l, next, lines.get(i + 2).copied())
        };
        if gap && !starts && names_bare_commit(l) {
            found.extend(file.take().map(Parts::finish));
            gap = false;
            found.push(DiffFile {
                line: i as u32 + 1,
                level: 1,
                name: l.trim_end().to_owned(),
                note: None,
                commit: true,
            });
            continue;
        }
        if starts {
            found.extend(file.take().map(Parts::finish));
            subject = None;
            gap = false;
            let (header, prefixes) = match l.strip_prefix("diff --git ").and_then(one_path) {
                Some((a, b, path)) => (Some(path), [a, b]),
                None => {
                    let prefixes = if git { ["a/", "b/"] } else { ["", ""] };
                    (l.strip_prefix("diff ").map(header_path), prefixes)
                }
            };
            file = Some(Parts {
                line: i as u32 + 1,
                header,
                prefixes: prefixes.map(str::to_owned),
                ..Parts::default()
            });
        }
        let Some(f) = &mut file else {
            if let Some((at, how)) = &mut subject
                && let Some(text) = how.subject(l)
            {
                found[*at].name = format!("{} {text}", found[*at].name);
                subject = None;
            }
            continue;
        };
        // a context diff's file header: the old file's `*** ` line, then the new one's `--- `
        if is_context_file(l, next, lines.get(i + 2).copied()) {
            f.context = true;
        }
        if f.context
            && let Some(p) = l.strip_prefix("*** ")
        {
            f.old = Some(clean(p, &f.prefixes[0]));
        } else if f.context
            && let Some(p) = l.strip_prefix("--- ")
        {
            f.new = Some(clean(p, &f.prefixes[1]));
        } else if l == CONTEXT_HUNK && f.context {
            hunk = Hunk::Context { new: false };
            f.hunks = true;
        } else if let Some(p) = l.strip_prefix("--- ") {
            f.old = Some(clean(p, &f.prefixes[0]));
        } else if let Some(p) = l.strip_prefix("+++ ") {
            f.new = Some(clean(p, &f.prefixes[1]));
        } else if l.starts_with("@@") {
            hunk = Hunk::parse(l);
            f.hunks = true;
        } else if l.starts_with("new file mode") {
            f.added = true;
        } else if l.starts_with("deleted file mode") {
            f.deleted = true;
        } else if let Some(p) = l.strip_prefix("rename from ") {
            f.from = Some(("renamed", p.to_owned()));
        } else if let Some(p) = l.strip_prefix("copy from ") {
            f.from = Some(("copied", p.to_owned()));
        } else if let Some(p) = l
            .strip_prefix("rename to ")
            .or_else(|| l.strip_prefix("copy to "))
        {
            f.to = Some(p.to_owned());
        } else if let Some(mode) = l.strip_prefix("new mode ") {
            f.mode = Some(mode.to_owned());
        } else if l.starts_with("Binary files ") {
            f.binary = true;
        } else if l == "GIT binary patch" {
            (f.binary, f.patch) = (true, true);
        }
    }
    found.extend(file.map(Parts::finish));
    // a commit's files under it
    if found.iter().any(|f| f.commit) {
        for f in found.iter_mut().filter(|f| !f.commit) {
            f.level = 2;
        }
    }
    found
}

/// The rows `files` start on in `layout`, `None` past its end.
pub fn rows(layout: &Layout, files: &[DiffFile]) -> Vec<Option<u32>> {
    rows_of(layout, files.iter().map(|f| f.line))
}

/// The rows `lines` (from 1, ascending) start on in `layout`, `None` past its end: a diff's
/// files, a man page's sections (X-188). Both are whole files, whose rows are told from the line.
pub fn rows_of(layout: &Layout, lines: impl IntoIterator<Item = u32>) -> Vec<Option<u32>> {
    (lines.into_iter())
        .map(|line| layout.row_for_line(line))
        .collect()
}

/// The hash of a `commit <hash>` line, as `git log` writes it, decorations after it.
pub(super) fn commit_hash(l: &str) -> Option<&str> {
    let hash = l.strip_prefix("commit ")?.split(' ').next()?;
    (hash.len() >= 7 && hash.bytes().all(|b| b.is_ascii_hexdigit())).then_some(hash)
}

/// Where a commit's header has its subject.
#[derive(Clone, Copy)]
enum Subject {
    /// `git log`'s: its message's first line, indented.
    Indented,
    /// A mail's (`format-patch`): its `Subject:` line, without `[PATCH n/m]`.
    Mail,
    /// An annotated tag's: its message's first line, at the margin after the fields' blank
    /// line, once that has come.
    Tag { blank: bool },
}

impl Subject {
    /// The subject `l` holds, if it's the line of the header that has it.
    fn subject<'a>(&mut self, l: &'a str) -> Option<&'a str> {
        let text = match self {
            Subject::Indented => l.strip_prefix("    ")?.trim(),
            Subject::Mail => {
                let s = l.strip_prefix("Subject: ")?.trim();
                match s.strip_prefix('[').and_then(|s| s.split_once("] ")) {
                    Some((_, rest)) => rest.trim(),
                    None => s,
                }
            }
            Subject::Tag { blank: false } => {
                *self = Subject::Tag {
                    blank: l.is_empty(),
                };
                return None;
            }
            Subject::Tag { blank: true } => l.trim(),
        };
        (!text.is_empty()).then_some(text)
    }
}

/// A commit's or a tag's header line, as git's formats write it: what the outline names it
/// before its subject, and where the subject is. `next` is the line after it.
fn commit_header(l: &str, next: Option<&str>) -> Option<(String, Subject)> {
    if let Some(hash) = commit_hash(l) {
        return Some((hash[..7].to_owned(), Subject::Indented));
    }
    // `format-patch`'s `From <hash> Mon Sep 17 00:00:00 2001`, an mbox's first line
    if let Some(rest) = l.strip_prefix("From ") {
        let hash = rest.split(' ').next()?;
        let full = hash.len() == 40 && hash.bytes().all(|b| b.is_ascii_hexdigit());
        return full.then(|| (hash[..7].to_owned(), Subject::Mail));
    }
    let name = l.strip_prefix("tag ")?;
    let tagged = next.is_some_and(|n| n.starts_with("Tagger: ")) && !name.contains(' ');
    tagged.then(|| (format!("tag {name}"), Subject::Tag { blank: false }))
}

/// A git diff's file header: `diff --git`, or a merge's `diff --cc`, `diff --combined`.
fn is_git_file(l: &str) -> bool {
    ["diff --git ", "diff --cc ", "diff --combined "]
        .iter()
        .any(|d| l.starts_with(d))
}

/// A line that can name a bare commit, between files: one at the margin, not one of the
/// lines a diff has there (`--stat`'s indented, a mail signature's `-- `).
fn names_bare_commit(l: &str) -> bool {
    l.bytes()
        .next()
        .is_some_and(|b| !b.is_ascii_whitespace() && !b"-+@\\".contains(&b))
}

/// A line of a git file's extended header, after its `diff` line and before its hunks.
fn is_header(l: &str) -> bool {
    const HEADERS: [&str; 15] = [
        "index ",
        "mode ",
        "old mode ",
        "new mode ",
        "new file mode ",
        "deleted file mode ",
        "similarity index ",
        "dissimilarity index ",
        "rename from ",
        "rename to ",
        "copy from ",
        "copy to ",
        "--- ",
        "+++ ",
        "Binary files ",
    ];
    l.starts_with("@@") || HEADERS.iter().any(|h| l.starts_with(h))
}

/// The line that opens each of a context diff's (`diff -c`) hunks.
const CONTEXT_HUNK: &str = "***************";

/// A context diff's file header: its `*** old` line, `--- new` after it, then a hunk.
fn is_context_file(l: &str, next: Option<&str>, after: Option<&str>) -> bool {
    l.starts_with("*** ")
        && !l.ends_with(" ****")
        && next.is_some_and(|n| n.starts_with("--- "))
        && after == Some(CONTEXT_HUNK)
}

/// A path from a `--- ` or `+++ ` line: before a tab (a plain diff's timestamp), and without
/// the file's `prefix` (a git diff's `a/` or `b/`), inside quotes too.
fn clean(p: &str, prefix: &str) -> String {
    let p = p.split('\t').next().unwrap_or(p);
    if p == "/dev/null" {
        return p.to_owned();
    }
    match p.strip_prefix('"') {
        Some(q) => format!("\"{}", q.strip_prefix(prefix).unwrap_or(q)),
        None => p.strip_prefix(prefix).unwrap_or(p).to_owned(),
    }
}

/// A `diff --git` line's paths when they name one file, as git writes them for any change but
/// a rename or a copy: the prefixes its `--- ` and `+++ ` paths carry, and the path. Halves
/// alike as they stand are `diff.noprefix`'s; alike past a character and `/` each, git's `a/`
/// and `b/` or `diff.mnemonicPrefix`'s `c/`, `i/`, `w/`, `o/`. Quotes (`core.quotePath`) stay.
/// Split this way as a path with ` b/` in it can't be split at it.
fn one_path(paths: &str) -> Option<(&str, &str, String)> {
    let half = paths.len() / 2;
    if paths.len().is_multiple_of(2)
        || !paths.is_char_boundary(half)
        || paths.as_bytes()[half] != b' '
    {
        return None;
    }
    let (a, b) = (&paths[..half], &paths[half + 1..]);
    if a == b {
        return Some(("", "", a.to_owned()));
    }
    let (qa, qb) = (a.strip_prefix('"'), b.strip_prefix('"'));
    if qa.is_some() != qb.is_some() {
        return None;
    }
    let quote = if qa.is_some() { "\"" } else { "" };
    // a `/` second means the first character is one byte
    fn split(p: &str) -> Option<(&str, &str)> {
        (p.as_bytes().get(1) == Some(&b'/')).then(|| p.split_at(2))
    }
    let ((pa, ra), (pb, rb)) = (split(qa.unwrap_or(a))?, split(qb.unwrap_or(b))?);
    (ra == rb).then(|| (pa, pb, format!("{quote}{ra}")))
}

/// The path a `diff …` line names, for a file with no `--- `/`+++ ` lines (a mode change, a
/// binary file), when [`one_path`] can't tell it: `--git a/P b/Q`'s `Q`, `--cc P`, or a plain
/// diff's last word.
fn header_path(rest: &str) -> String {
    if let Some(paths) = rest.strip_prefix("--git ") {
        return paths
            .rsplit_once(" b/")
            .map_or(paths, |(_, b)| b)
            .to_owned();
    }
    for combined in ["--cc ", "--combined "] {
        if let Some(p) = rest.strip_prefix(combined) {
            return p.to_owned();
        }
    }
    rest.split_whitespace().last().unwrap_or(rest).to_owned()
}

/// What a file's header lines said, and its hunks' lines counted.
#[derive(Default)]
struct Parts {
    line: u32,
    header: Option<String>,
    /// What its `--- ` and `+++ ` paths start with: [`one_path`]'s, else `a/` and `b/` in a
    /// git diff.
    prefixes: [String; 2],
    old: Option<String>,
    new: Option<String>,
    added: bool,
    deleted: bool,
    /// `renamed` or `copied`, and from where.
    from: Option<(&'static str, String)>,
    to: Option<String>,
    mode: Option<String>,
    binary: bool,
    /// A `GIT binary patch`, whose data lines are no header's: a bare commit after it isn't told.
    patch: bool,
    /// Whether a hunk has started: a file without one ends at a line that's no header's.
    hunks: bool,
    /// A context diff's (`diff -c`): its old path on the `*** ` line, the new one on `--- `.
    context: bool,
    plus: u32,
    minus: u32,
}

impl Parts {
    fn finish(self) -> DiffFile {
        let null = |p: &Option<String>| p.as_deref() == Some("/dev/null");
        let (added, deleted) = (
            self.added || null(&self.old),
            self.deleted || null(&self.new),
        );
        let path = |p: Option<String>| p.filter(|p| p != "/dev/null");
        let name = self
            .to
            .or_else(|| path(self.new))
            .or_else(|| path(self.old))
            .or(self.header)
            .unwrap_or_default();
        let mut note = Vec::new();
        if added {
            note.push("added".to_owned());
        } else if deleted {
            note.push("deleted".to_owned());
        }
        if let Some((how, from)) = self.from {
            note.push(format!("{how} from {from}"));
        }
        if let Some(mode) = self.mode.filter(|_| !added && !deleted) {
            note.push(format!("mode {mode}"));
        }
        if self.binary {
            note.push("binary".to_owned());
        }
        let counts = match (self.plus, self.minus) {
            (0, 0) => String::new(),
            (p, 0) => format!("+{p}"),
            (0, m) => format!("-{m}"),
            (p, m) => format!("+{p} -{m}"),
        };
        if !counts.is_empty() {
            note.push(counts);
        }
        DiffFile {
            line: self.line,
            level: 1,
            name,
            note: (!note.is_empty()).then(|| note.join(" · ")),
            commit: false,
        }
    }
}

/// Where a hunk's lines are being read.
#[derive(Debug, Default)]
enum Hunk {
    #[default]
    None,
    /// The old and new lines it has left.
    Two { old: u32, new: u32 },
    /// A merge's combined hunk: a column of `+`, `-` or space for each parent.
    Combined { parents: usize },
    /// A context diff's hunk, in its old file's lines or, past its `--- a,b ----`, the new
    /// one's: `- ` removed, `+ ` added, `! ` changed, two spaces of context.
    Context { new: bool },
}

impl Hunk {
    /// A hunk's `@@ -a,b +c,d @@` line, or a combined one's `@@@ -a,b -c,d +e,f @@@`.
    fn parse(l: &str) -> Self {
        let ats = l.bytes().take_while(|&b| b == b'@').count();
        if ats > 2 {
            return Hunk::Combined { parents: ats - 1 };
        }
        match ada_parse::diff_hunk(l) {
            Some(h) => Hunk::Two {
                old: h.old,
                new: h.new,
            },
            None => Hunk::None,
        }
    }

    /// Whether `l` is one of the hunk's lines, counted into `file`; a line that can't be ends it.
    fn takes(&mut self, l: &str, file: Option<&mut Parts>) -> bool {
        let (plus, minus) = match self {
            Hunk::None => return false,
            Hunk::Two { old: 0, new: 0 } => {
                *self = Hunk::None;
                return false;
            }
            Hunk::Two { old, new } => match l.as_bytes().first() {
                Some(b'+') => {
                    *new = new.saturating_sub(1);
                    (true, false)
                }
                Some(b'-') => {
                    *old = old.saturating_sub(1);
                    (false, true)
                }
                // an empty line is an empty context line, as `diff.suppressBlankEmpty` writes it
                Some(b' ') | None => {
                    *old = old.saturating_sub(1);
                    *new = new.saturating_sub(1);
                    (false, false)
                }
                Some(b'\\') => (false, false),
                Some(_) => {
                    *self = Hunk::None;
                    return false;
                }
            },
            Hunk::Combined { parents } => match l.as_bytes().get(..*parents) {
                Some(cols) if cols.iter().all(|b| b" +-".contains(b)) => {
                    (cols.contains(&b'+'), cols.contains(&b'-'))
                }
                _ => {
                    *self = Hunk::None;
                    return false;
                }
            },
            Hunk::Context { new } => {
                let b = l.as_bytes();
                if l == CONTEXT_HUNK || l.starts_with("*** ") && l.ends_with(" ****") {
                    *new = false;
                    (false, false)
                } else if l.starts_with("--- ") && l.ends_with(" ----") {
                    *new = true;
                    (false, false)
                } else {
                    match (b.first(), b.get(1)) {
                        (None, _) | (Some(b' '), Some(b' ')) => (false, false),
                        (Some(b'-'), Some(b' ')) if !*new => (false, true),
                        (Some(b'+'), Some(b' ')) if *new => (true, false),
                        (Some(b'!'), Some(b' ')) => (*new, !*new),
                        _ => {
                            *self = Hunk::None;
                            return false;
                        }
                    }
                }
            }
        };
        if let Some(f) = file {
            f.plus += u32::from(plus);
            f.minus += u32::from(minus);
        }
        true
    }
}

/// A diff's link to a file (FEAT-029, FEAT-030): its path, on the file's header, or the line one
/// of its hunks starts on in the new file, on the hunk's header.
///
/// A file's path is on its `diff --git` line, the new side's path; for a rename or a copy, on
/// its `rename to`/`copy to` line; in a merge's combined diff, on its `diff --cc` line; in a
/// diff without git's headers, on its `+++ ` line, or a context diff's `--- ` line. A quoted
/// path (`core.quotePath`) has none, nor has a `/dev/null`. A hunk's is its `@@ -a,b +c,d @@`
/// line's `+c,d` (a combined hunk's `+e,f`), or a context hunk's `--- c,d ----` line's `c,d`, in
/// a file with a path link; a deleted file's `+0,0` has none.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PathLink {
    /// The line, from 0, and the bytes it covers there.
    pub line: u32,
    pub start: u32,
    pub end: u32,
    /// The file's path.
    pub path: String,
    /// The line it leads to in the new file: a hunk's own; for a path, its file's first hunk's,
    /// when it has come.
    pub at: Option<u32>,
}

/// What a [`PathScan::scan`] found: the links in the lines it read, and the line found for
/// links of an earlier scan, by their index among all the links, whose first hunk was in them.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Found {
    pub links: Vec<PathLink>,
    pub at: Vec<(usize, u32)>,
}

/// Reads a diff's paths and hunks as links (FEAT-029, FEAT-030) a batch of whole lines at a
/// time, as a growing input comes (FEAT-027): it keeps where it is, so links are only ever
/// added, each on lines read in the batch that adds it, and an earlier one only learns its line.
#[derive(Debug, Default)]
pub struct PathScan {
    /// The next line's number, from 0.
    line: u32,
    /// The links found so far.
    count: usize,
    hunk: Hunk,
    file: Option<Scanned>,
    /// The line before, when it may open a file: a `--- ` line, or a context diff's `*** ` line
    /// and then its `--- ` line, with the path it names.
    before: Before,
}

/// The file being read.
#[derive(Debug, Default)]
struct Scanned {
    /// Its path, once it has a link, and the link's index, while its first hunk hasn't come.
    path: Option<String>,
    waits: Option<usize>,
    /// What its `--- ` and `+++ ` paths start with.
    prefix: String,
    /// Its `---` and `+++` lines have come: a pair after them is a new file's.
    minus: bool,
}

/// A line that opens a file only with the right line after it: a `--- ` line without its
/// `+++ ` is a line of a word diff (FEAT-032), whose lines have no mark. Each says whether the
/// file is a new one, or the one a `diff` line opened.
#[derive(Debug, Default)]
enum Before {
    #[default]
    Other,
    /// A `--- ` line.
    Minus(bool),
    /// A context diff's `*** old` line.
    ContextOld(bool),
    /// Then its `--- new` line, and the link the `***************` after it makes.
    ContextNew(bool, Option<PathLink>),
}

impl PathScan {
    /// The links in `text`, whole lines that follow those read so far.
    pub fn scan(&mut self, text: &str) -> Found {
        let first = self.count;
        let mut found = Found::default();
        for l in more_lines(text) {
            let line = self.line;
            self.line += 1;
            let before = std::mem::take(&mut self.before);
            let context = matches!(self.hunk, Hunk::Context { .. });
            if self.hunk.takes(l, None) {
                // a context hunk's new lines, past its old ones
                if let Some(range) = context.then(|| context_new_range(l)).flatten() {
                    self.hunk_link(line, range, first, &mut found);
                }
                continue;
            }
            if let Some(link) = self.read(line, l, before) {
                let file = self.file.get_or_insert_default();
                file.path = Some(link.path.clone());
                file.waits = Some(self.count);
                found.links.push(link);
                self.count += 1;
            }
            if l.starts_with("@@") {
                self.hunk = Hunk::parse(l);
                match new_range(l) {
                    Some(range) => self.hunk_link(line, range, first, &mut found),
                    // a deleted file's: no line to land on
                    None => {
                        if let Some(f) = &mut self.file {
                            f.waits = None;
                        }
                    }
                }
            } else if l == CONTEXT_HUNK {
                self.hunk = Hunk::Context { new: false };
            }
        }
        found
    }

    /// A hunk's link (FEAT-030): bytes `start..end` of line `line`, which say it starts on line
    /// `at` of the new file, in a file with a path link. The file's first hunk gives its path's
    /// link that line, among this scan's links from `first` on or in [`Found::at`].
    fn hunk_link(
        &mut self,
        line: u32,
        (start, end, at): (u32, u32, u32),
        first: usize,
        found: &mut Found,
    ) {
        let Some(f) = &mut self.file else {
            return;
        };
        if let Some(i) = f.waits.take() {
            match i.checked_sub(first) {
                Some(k) => found.links[k].at = Some(at),
                None => found.at.push((i, at)),
            }
        }
        if let Some(path) = &f.path {
            found.links.push(PathLink {
                line,
                start,
                end,
                path: path.clone(),
                at: Some(at),
            });
            self.count += 1;
        }
    }

    /// A file's `--- ` and `+++ ` lines, or a context diff's `*** ` and `--- `, have come: a
    /// `new` file's, or those of the one a `diff` line opened.
    fn open(&mut self, new: bool) -> &Scanned {
        if new {
            self.file = None;
        }
        let file = self.file.get_or_insert_default();
        file.minus = true;
        file
    }

    /// The link `l`, line `line` and outside a hunk, makes, given the line `before` it: on it, or
    /// on a context diff's `--- ` line before it; the file it opens or reads on as it says.
    fn read(&mut self, line: u32, l: &str, before: Before) -> Option<PathLink> {
        let on = |(start, end, path)| PathLink {
            line,
            start,
            end,
            path,
            at: None,
        };
        // a file opened by a pair of lines is new unless a `diff` line opened it
        let new = self.file.as_ref().is_none_or(|f| f.minus);
        if let Some(rest) = l.strip_prefix("diff ") {
            let (prefix, link) = match rest.strip_prefix("--git ") {
                Some(paths) => match one_path(paths) {
                    Some((_, b, path)) => {
                        let end = l.len();
                        let start = end - path.len();
                        (b.to_owned(), Some((start, end, path)))
                    }
                    None => ("b/".to_owned(), None),
                },
                None => match ["--cc ", "--combined "]
                    .iter()
                    .find_map(|c| rest.strip_prefix(c))
                {
                    Some(path) => (
                        "b/".to_owned(),
                        Some((l.len() - path.len(), l.len(), path.to_owned())),
                    ),
                    None => (String::new(), None),
                },
            };
            self.file = Some(Scanned {
                prefix,
                ..Scanned::default()
            });
            return link.and_then(|(s, e, p)| unquoted(s, e, p)).map(on);
        }
        if let Some(rest) = l.strip_prefix("--- ") {
            self.before = match before {
                Before::ContextOld(new) => {
                    let prefix = self
                        .file
                        .as_ref()
                        .filter(|_| !new)
                        .map_or("", |f| &f.prefix);
                    Before::ContextNew(new, side_path(rest, prefix).map(on))
                }
                _ => Before::Minus(new),
            };
            return None;
        }
        if let Some(rest) = l.strip_prefix("+++ ") {
            let Before::Minus(new) = before else {
                return None;
            };
            let file = self.open(new);
            return match file.path {
                None => side_path(rest, &file.prefix).map(on),
                Some(_) => None,
            };
        }
        if l.starts_with("*** ") && !l.ends_with(" ****") {
            self.before = Before::ContextOld(new);
            return None;
        }
        if l == CONTEXT_HUNK
            && let Before::ContextNew(new, link) = before
        {
            return link.filter(|_| self.open(new).path.is_none());
        }
        let to = l
            .strip_prefix("rename to ")
            .or_else(|| l.strip_prefix("copy to "));
        match to {
            Some(path) if self.file.as_ref().is_none_or(|f| f.path.is_none()) => {
                unquoted(l.len() - path.len(), l.len(), path.to_owned()).map(on)
            }
            _ => None,
        }
    }
}

/// What the commit over a file changed in it (ACT-004): the file whose path or hunk is on line
/// `line` (from 1) of the diff `text`. `None` where no `commit <hash>` line is over the file, as in
/// a `git diff`. Read back from the line to the file's `diff` line, and from there to the
/// commit's: a hunk's lines start with their marks, so neither is one of them.
pub fn change_at(text: &str, line: u32) -> Option<Change> {
    let b = text.as_bytes();
    let start = match line.checked_sub(2) {
        None => 0,
        Some(before) => memchr::memchr_iter(b'\n', b).nth(before as usize)? + 1,
    };
    // the last line that starts with `word`, among those that start before byte `end`
    let last = |word: &str, end: usize| {
        let mut end = end;
        loop {
            let at = memchr::memmem::rfind(&b[..end], word.as_bytes())?;
            if at == 0 || b[at - 1] == b'\n' {
                return Some(at);
            }
            end = at;
        }
    };
    let file = match text.get(start..)?.starts_with("diff ") {
        true => start,
        false => last("diff ", start)?,
    };
    let mut end = file;
    let commit = loop {
        let at = last("commit ", end)?;
        if let Some(hash) = commit_hash(text[at..].lines().next()?) {
            break hash.to_owned();
        }
        end = at;
    };
    Some(Change {
        commit,
        runs: runs(&text[file..]),
    })
}

/// The lines changed in the file whose `diff` line `text` starts with, as a `-U0` diff would have
/// them: each `-` run with the `+` run after it. In a merge's combined diff, a line that any of its
/// parents lacks is added, and one that any had is removed.
fn runs(text: &str) -> Vec<Run> {
    let mut runs = Vec::new();
    let mut hunk = Hunk::None;
    // the run being read, and the new file's line that comes next
    let mut run: Option<Run> = None;
    let mut next = 0u32;
    for l in more_lines(text).skip(1) {
        let mut marks = 1;
        if let Hunk::Combined { parents } = hunk {
            marks = parents;
        }
        if !hunk.takes(l, None) {
            runs.extend(run.take());
            if l.starts_with("diff ") || commit_hash(l).is_some() {
                break;
            }
            if l.starts_with("@@") {
                hunk = Hunk::parse(l);
                // a side with no lines names the line before
                next = match (new_range(l), &hunk) {
                    (Some((_, _, at)), Hunk::Two { new: 0, .. }) => at.saturating_add(1),
                    (Some((_, _, at)), _) => at,
                    (None, _) => 1,
                };
            }
            continue;
        }
        let cols = l.as_bytes().get(..marks).unwrap_or_default();
        let (plus, minus) = (cols.contains(&b'+'), cols.contains(&b'-'));
        if !plus && !minus {
            // `\ No newline at end of file` is no line of the file's
            if !cols.starts_with(b"\\") {
                runs.extend(run.take());
                next = next.saturating_add(1);
            }
            continue;
        }
        if minus && run.is_some_and(|r| r.new > 0) {
            runs.extend(run.take());
        }
        let r = run.get_or_insert(Run {
            old: 0,
            new_start: next.saturating_sub(1),
            new: 0,
        });
        if minus {
            r.old += 1;
        } else {
            if r.new == 0 {
                r.new_start = next;
            }
            r.new += 1;
            next = next.saturating_add(1);
        }
    }
    runs.extend(run);
    runs
}

/// Add what a [`PathScan`] found to `doc` as links (FEAT-029), after those it has: each a link
/// of [`LinkKind::Path`] and where it is in the block's lines. The links of earlier scans whose
/// first hunk came are given its line. Those links, by [`LinkId`], with the line.
pub fn add_links(doc: &mut Doc, found: Found) -> Vec<(LinkId, u32)> {
    let mut lines = Vec::with_capacity(found.at.len());
    for (i, at) in found.at {
        let Some(&CodeLink { link, .. }) = doc.code_links.get(i) else {
            continue;
        };
        if let Some(l) = doc.links.get_mut(link as usize) {
            l.dest = format!("{}#L{at}", l.dest).into();
            lines.push((link, at));
        }
    }
    for p in found.links {
        let link = doc.links.len() as LinkId;
        let mut dest = crate::doc::file::dest(&p.path);
        if let Some(at) = p.at {
            dest = format!("{dest}#L{at}");
        }
        doc.links.push(LinkRef {
            dest: dest.into(),
            title: "".into(),
            kind: LinkKind::Path,
            src_line: p.line + 1,
            size: ImageSize::NONE,
        });
        doc.code_links.push(CodeLink {
            link,
            line: p.line,
            start: p.start,
            end: p.end,
        });
    }
    lines
}

/// A `--- ` or `+++ ` line's path, `rest` after the mark: before a tab (a plain diff's
/// timestamp), without the file's `prefix`, its bytes counted from the line's start.
fn side_path(rest: &str, prefix: &str) -> Option<(u32, u32, String)> {
    let p = rest.split('\t').next().unwrap_or(rest);
    let path = p.strip_prefix(prefix).unwrap_or(p);
    let end = 4 + p.len();
    (path != "/dev/null" && p != "/dev/null")
        .then(|| unquoted((end - path.len()) as u32, end as u32, path.to_owned()))
        .flatten()
}

/// A path's link, unless it is quoted or empty.
fn unquoted<N: TryInto<u32>>(start: N, end: N, path: String) -> Option<(u32, u32, String)> {
    let (start, end) = (start.try_into().ok()?, end.try_into().ok()?);
    (!path.is_empty() && !path.starts_with('"')).then_some((start, end, path))
}

/// A hunk's new range, `@@ -a,b +c,d @@`'s `+c,d` (a combined hunk's `+e,f`, its last): its
/// bytes in the line, and `c`, the line the hunk starts on in the new file; none for a deleted
/// file's `+0,0`.
fn new_range(l: &str) -> Option<(u32, u32, u32)> {
    let ats = l.bytes().take_while(|&b| b == b'@').count();
    let ranges = l[ats..].split('@').next()?;
    let mut at = ats;
    for range in ranges.split(' ') {
        if let Some(new) = range.strip_prefix('+') {
            let end = at + range.len();
            return first_line(new).map(|n| (at as u32, end as u32, n));
        }
        at += range.len() + 1;
    }
    None
}

/// A context hunk's new range, its `--- c,d ----` line's `c,d`: its bytes, and `c`.
fn context_new_range(l: &str) -> Option<(u32, u32, u32)> {
    let range = l.strip_prefix("--- ")?.strip_suffix(" ----")?;
    first_line(range).map(|n| (4, 4 + range.len() as u32, n))
}

/// A range's first line, `c` of `c,d`, unless it is 0: a side with no lines.
fn first_line(range: &str) -> Option<u32> {
    let n: u32 = range.split(',').next()?.parse().ok()?;
    (n > 0).then_some(n)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Each link as its line, the text it covers and the line it leads to: a path's, where its
    /// file's first hunk starts; a hunk's, where it starts, in the file of the path before it.
    fn linked(text: &str) -> Vec<(u32, &str, Option<u32>)> {
        let lines: Vec<&str> = code_lines(text).collect();
        let found = PathScan::default().scan(text);
        assert!(found.at.is_empty());
        let mut file = None;
        (found.links.iter())
            .map(|l| {
                let shown = &lines[l.line as usize][l.start as usize..l.end as usize];
                if shown == l.path {
                    file = Some(&l.path);
                } else {
                    assert_eq!(Some(&l.path), file, "a hunk's link to {shown}");
                }
                (l.line, shown, l.at)
            })
            .collect()
    }

    #[test]
    fn a_git_diff_links_each_file_on_its_diff_line() {
        let diff = "\
diff --git a/src/x.rs b/src/x.rs
index 1..2 100644
--- a/src/x.rs
+++ b/src/x.rs
@@ -10,3 +12,4 @@ fn f()
-a
+++ b/not/a/header
+c
 d
 e
@@ -40 +42 @@
-x
+y
diff --git a/new.md b/new.md
new file mode 100644
--- /dev/null
+++ b/new.md
@@ -0,0 +1,2 @@
+one
+two
diff --git a/gone.md b/gone.md
deleted file mode 100644
--- a/gone.md
+++ /dev/null
@@ -1 +0,0 @@
-one
diff --git a/old.rs b/new name.rs
similarity index 90%
rename from old.rs
rename to new name.rs
--- a/old.rs
+++ b/new name.rs
@@ -1 +1 @@
-a
+b
diff --git a/pic.png b/pic.png
Binary files a/pic.png and b/pic.png differ
diff --git \"a/t\\303\\244st\" \"b/t\\303\\244st\"
";
        assert_eq!(
            linked(diff),
            [
                (0, "src/x.rs", Some(12)),
                (4, "+12,4", Some(12)),
                (10, "+42", Some(42)),
                (13, "new.md", Some(1)),
                (17, "+1,2", Some(1)),
                // a file deleted: no link shows unless it's there, and its hunk has no line
                (20, "gone.md", None),
                (29, "new name.rs", Some(1)),
                (32, "+1", Some(1)),
                (35, "pic.png", None),
            ]
        );
    }

    #[test]
    fn prefixes_as_the_diff_line_has_them() {
        let noprefix = "diff --git x.rs x.rs\n--- x.rs\n+++ x.rs\n@@ -1 +3 @@\n-a\n+b\n";
        assert_eq!(linked(noprefix), [(0, "x.rs", Some(3)), (3, "+3", Some(3))]);
        let mnemonic = "diff --git i/x.rs w/x.rs\n--- i/x.rs\n+++ w/x.rs\n";
        assert_eq!(linked(mnemonic), [(0, "x.rs", None)]);
        let combined = "diff --cc src/m.rs\nindex 1,2..3\n--- a/src/m.rs\n+++ b/src/m.rs\n\
                        @@@ -1,1 -1,1 +5,2 @@@\n- a\n -b\n++c\n";
        assert_eq!(
            linked(combined),
            [(0, "src/m.rs", Some(5)), (4, "+5,2", Some(5))]
        );
        // a quoted path is no link, nor are its hunks
        let quoted = "diff --git \"a/\\303\" \"b/\\303\"\n--- \"a/\\303\"\n+++ \"b/\\303\"\n\
                      @@ -1 +1 @@\n-a\n+b\n";
        assert_eq!(linked(quoted), []);
    }

    #[test]
    fn a_plain_diff_links_its_new_side() {
        let plain = "\
--- a/x.c\t2026-12-10 10:00:00
+++ b/x.c\t2026-12-10 11:00:00
@@ -1,2 +1,2 @@
--- a removed SQL comment
+++ an added one
 x
--- old/y.c
+++ new/y.c
@@ -7 +8 @@
-a
+b
";
        assert_eq!(
            linked(plain),
            [
                (1, "b/x.c", Some(1)),
                (2, "+1,2", Some(1)),
                (7, "new/y.c", Some(8)),
                (8, "+8", Some(8))
            ]
        );
        let recursive = "diff -ru old/y.c new/y.c\n--- old/y.c\n+++ new/y.c\n@@ -1 +1 @@\n-a\n+b\n";
        assert_eq!(
            linked(recursive),
            [(2, "new/y.c", Some(1)), (3, "+1", Some(1))]
        );
        assert_eq!(linked("--- a\n+++ /dev/null\n@@ -1 +0,0 @@\n-a\n"), []);
    }

    #[test]
    fn a_context_diff_links_its_new_side() {
        let context = "\
*** a/x.c\t2026-12-10
--- b/x.c\t2026-12-10
***************
*** 1,2 ****
! a
  b
--- 1,2 ----
! c
  b
*** y.c
--- y.c
***************
*** 3 ****
- x
--- 2 ----
";
        assert_eq!(
            linked(context),
            [
                (1, "b/x.c", Some(1)),
                (6, "1,2", Some(1)),
                (10, "y.c", Some(2)),
                (14, "2", Some(2))
            ]
        );
    }

    /// FEAT-032: a word diff's lines have no mark, so a hunk's end isn't known from them, and a
    /// line of it may read as a header: a `--- ` line opens no file without its `+++ `.
    #[test]
    fn a_word_diffs_lines_open_no_file() {
        let words = "\
diff --git a/f.rs b/f.rs
index 1..2 100644
--- a/f.rs
+++ b/f.rs
@@ -1,6 +1,6 @@
fn [-a()-]{+b()+} {
--- [-c-]{+d+}
keep
*** [-e-]{+f+}
--- g
keep
@@ -20 +20 @@
x
";
        assert_eq!(
            linked(words),
            [
                (0, "f.rs", Some(1)),
                (4, "+1,6", Some(1)),
                (11, "+20", Some(20))
            ]
        );
    }

    /// The scan's and the links' time over a diff, `ADA_DIFF` (`git log -p > big.diff`), the
    /// best of 5: `ADA_DIFF=big.diff cargo test --release --lib scan_speed -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn scan_speed() {
        let path = std::env::var("ADA_DIFF").expect("ADA_DIFF names a diff");
        let text = std::fs::read_to_string(path).unwrap();
        let mut best = (f64::MAX, f64::MAX, 0);
        for _ in 0..5 {
            let start = std::time::Instant::now();
            let found = PathScan::default().scan(&text);
            let scanned = start.elapsed().as_secs_f64();
            let mut doc = Doc::default();
            add_links(&mut doc, found);
            let all = start.elapsed().as_secs_f64();
            best = (best.0.min(scanned), best.1.min(all), doc.links.len());
        }
        println!(
            "{} MB: scan {:.1} ms, with the links {:.1} ms, {} links",
            text.len() / 1_000_000,
            best.0 * 1e3,
            best.1 * 1e3,
            best.2
        );
        // the commit's change, for the last file (ACT-004), and with no commit anywhere over it
        let last = PathScan::default().scan(&text).links.pop();
        let line = last.expect("a link").line + 1;
        let bare = text.replace("\ncommit ", "\nCommit ");
        for (name, text) in [("a commit's", &*text), ("no commit's", &bare[1..])] {
            let start = std::time::Instant::now();
            let change = change_at(text, line);
            let took = start.elapsed().as_secs_f64() * 1e3;
            let runs = change.map_or(0, |c| c.runs.len());
            println!("{name} change: {took:.1} ms, {runs} runs");
        }
    }

    /// ACT-004: a commit's change in a file, from any of the file's lines that link to it.
    #[test]
    fn a_commits_change_is_read_from_its_hunks() {
        let run = |old, new_start, new| Run {
            old,
            new_start,
            new,
        };
        let log = "\
commit 1111111111 (HEAD -> main)
Author: a

    commit 2222222222 is one the message names

 x | 2 +-

diff --git a/x b/x
index 1..2 100644
--- a/x
+++ b/x
@@ -1,6 +1,7 @@
-gone
 a
-b
-c
+B
+C
+D
 d
 e
+commit 3333333333
@@ -20,3 +21,2 @@ f
 g
-diff --git a/h b/h
 i
\\ No newline at end of file
diff --git a/old b/new
similarity index 90%
rename from old
rename to new
--- a/old
+++ b/new
@@ -4 +4,2 @@
-x
\\ No newline at end of file
+y
+z
\\ No newline at end of file

commit 4444444444
Merge: 1 2

diff --cc m
index 1,2..3
--- a/m
+++ b/m
@@@ -1,3 -1,2 +1,4 @@@
  a
 -b
++c
+ d
 +e
diff --git a/n b/n
new file mode 100644
--- /dev/null
+++ b/n
@@ -0,0 +1,2 @@
+one
+two
diff --git a/z b/z
--- a/z
+++ b/z
@@ -9,2 +8,0 @@
-p
-q
";
        let line = |needle: &str| {
            let at = code_lines(log).position(|l| l.starts_with(needle));
            at.unwrap_or_else(|| panic!("no {needle}")) as u32 + 1
        };
        let change = |needle: &str| {
            let change = change_at(log, line(needle)).unwrap();
            (change.commit, change.runs)
        };
        let x = vec![run(1, 0, 0), run(2, 2, 3), run(0, 7, 1), run(1, 21, 0)];
        assert_eq!(change("diff --git a/x"), ("1111111111".into(), x.clone()));
        assert_eq!(change("@@ -20"), ("1111111111".into(), x));
        assert_eq!(
            change("rename to"),
            ("1111111111".into(), vec![run(1, 4, 2)])
        );
        assert_eq!(
            change("diff --cc"),
            ("4444444444".into(), vec![run(1, 2, 3)])
        );
        assert_eq!(change("@@ -0,0").1, [run(0, 1, 2)]);
        assert_eq!(change("@@ -9,2").1, [run(2, 8, 0)]);

        // no commit over it
        let diff = &log[log.find("diff --git a/x").unwrap()..];
        assert_eq!(change_at(diff, 1), None);
        assert_eq!(change_at("", 1), None);
        assert_eq!(change_at(diff, 9999), None);
    }

    /// What is read from a commit's hunks is what git says without their context: every file of a
    /// history, `ADA_LOG` (`git log -p > log.diff`) and `ADA_LOG_U0` (`git log -p -U0`):
    /// `cargo test --profile quick --lib runs_as_git_has_them -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn runs_as_git_has_them() {
        let read = |var: &str| {
            let path = std::env::var(var).unwrap_or_else(|_| panic!("{var} names a diff"));
            crate::utf8::lossy(std::fs::read(path).unwrap())
        };
        let files = |text: &str| -> Vec<(String, Vec<Run>)> {
            let mut at = 0;
            let mut found = Vec::new();
            let mut commit = "";
            for l in text.split_inclusive('\n') {
                commit = commit_hash(l.trim_end()).unwrap_or(commit);
                if l.starts_with("diff ") {
                    found.push((format!("{commit} {l}"), runs(&text[at..])));
                }
                at += l.len();
            }
            found
        };
        let (with, without) = (files(&read("ADA_LOG")), files(&read("ADA_LOG_U0")));
        assert_eq!(with.len(), without.len());
        // git may pair lines alike otherwise without the context, so runs elsewhere are counted, not
        // refused: a wrong count of lines would show in every run after it
        let mut slid = 0;
        for ((name, a), (other, b)) in with.iter().zip(&without) {
            assert_eq!(name, other);
            let grown = |runs: &[Run]| -> i64 {
                (runs.iter().map(|r| i64::from(r.new) - i64::from(r.old))).sum()
            };
            assert_eq!(grown(a), grown(b), "{name}");
            slid += a.iter().filter(|run| !b.contains(run)).count();
        }
        let runs: usize = with.iter().map(|(_, runs)| runs.len()).sum();
        println!("{} files, {runs} runs, {slid} elsewhere", with.len());
        assert!(slid * 100 <= runs, "{slid} of {runs}");
    }

    /// Fed a line at a time, as a growing input comes, it finds what it finds in the whole.
    #[test]
    fn a_batch_at_a_time_finds_what_the_whole_does() {
        let diff = "diff --git a/x b/x\n--- a/x\n+++ b/x\n@@ -1 +4 @@\n-a\n+b\n\
                    --- p\n+++ q\n@@ -1 +2 @@\n-a\n+b\n*** c\n--- d\n***************\n";
        let whole = PathScan::default().scan(diff).links;
        let mut scan = PathScan::default();
        let mut links: Vec<PathLink> = Vec::new();
        for l in diff.split_inclusive('\n') {
            let found = scan.scan(l);
            for (i, at) in found.at {
                links[i].at = Some(at);
            }
            links.extend(found.links);
        }
        assert_eq!(links, whole);
        assert_eq!(whole.len(), 5);
    }

    fn lines(text: &str) -> Vec<u32> {
        files(text).iter().map(|f| f.line).collect()
    }

    fn listed(text: &str) -> Vec<(u8, String, Option<String>)> {
        files(text)
            .into_iter()
            .map(|f| (f.level, f.name, f.note))
            .collect()
    }

    #[test]
    fn starts_by_kind_of_diff() {
        let git =
            "commit 0123abc\n\ndiff --git a/x b/x\n--- a/x\n+++ b/x\n@@ -1 +1 @@\n--- a\n+++ b\n";
        assert_eq!(lines(git), [1, 3]);
        let plain = "--- a/x\n+++ b/x\n@@ -1 +1 @@\n-x\n+y\n--- a/y\t2026\n+++ b/y\t2026\n";
        assert_eq!(lines(plain), [1, 6]);
        assert_eq!(lines("commit message\n"), Vec::<u32>::new());
    }

    /// A removed `-- comment` line reads `--- comment`: inside a hunk, it starts no file.
    #[test]
    fn a_hunks_lines_start_no_file() {
        let plain = "--- x.lua\n+++ x.lua\n@@ -1,2 +1,2 @@\n--- old\n++++ new\n x\n--- y.lua\n+++ y.lua\n@@ -1 +1 @@\n-a\n+b\n";
        assert_eq!(lines(plain), [1, 7]);
        assert_eq!(
            listed(plain),
            [
                (1, "x.lua".into(), Some("+1 -1".into())),
                (1, "y.lua".into(), Some("+1 -1".into()))
            ]
        );
    }

    #[test]
    fn files_say_how_they_changed() {
        let git = "\
commit 0123abcdef0123abcdef (HEAD -> main)
Author: A <a@b>
Date:   today

    Fix the thing

    More words.

diff --git a/src/a.rs b/src/a.rs
index 1..2 100644
--- a/src/a.rs
+++ b/src/a.rs
@@ -1,3 +1,4 @@
 a
-b
+c
+d

diff --git a/new.txt b/new.txt
new file mode 100644
--- /dev/null
+++ b/new.txt
@@ -0,0 +1 @@
+hi
diff --git a/gone.txt b/gone.txt
deleted file mode 100644
--- a/gone.txt
+++ /dev/null
@@ -1 +0,0 @@
-bye
diff --git a/old name.rs b/new name.rs
similarity index 100%
rename from old name.rs
rename to new name.rs
diff --git a/run.sh b/run.sh
old mode 100644
new mode 100755
diff --git a/logo.png b/logo.png
index 1..2 100644
Binary files a/logo.png and b/logo.png differ
commit 4567abc
Author: A <a@b>
Date:   yesterday

diff --git a/b c/d b c/d
--- a/b c/d
+++ b/b c/d
@@ -1 +1 @@
-x
+y
";
        assert_eq!(
            listed(git),
            [
                (1, "0123abc Fix the thing".into(), None),
                (2, "src/a.rs".into(), Some("+2 -1".into())),
                (2, "new.txt".into(), Some("added · +1".into())),
                (2, "gone.txt".into(), Some("deleted · -1".into())),
                (
                    2,
                    "new name.rs".into(),
                    Some("renamed from old name.rs".into())
                ),
                (2, "run.sh".into(), Some("mode 100755".into())),
                (2, "logo.png".into(), Some("binary".into())),
                (1, "4567abc".into(), None),
                (2, "b c/d".into(), Some("+1 -1".into())),
            ]
        );
    }

    /// PGR-004: `git log -p --oneline` or a custom `--format`: a commit is the text between
    /// files, named by its first line; after a file without hunks too. A `--stat` without
    /// commits names none.
    #[test]
    fn bare_commits_are_the_text_between_files() {
        let oneline = "\
32450bc (HEAD -> x) fix: one
diff --git a/a b/a
--- a/a
+++ b/a
@@ -1,2 +1,2 @@
-x
+y
 z
d9843f2 feat: two
diff --git a/b b/b
new file mode 100644
index 0000000..e69de29
abc1234 docs: empty
---
 c | 2 +-

diff --git a/c b/c
--- a/c
+++ b/c
@@ -1 +1 @@
-x
+y
@@ -9 +9 @@
-x
+y
";
        assert_eq!(
            listed(oneline),
            [
                (1, "32450bc (HEAD -> x) fix: one".into(), None),
                (2, "a".into(), Some("+1 -1".into())),
                (1, "d9843f2 feat: two".into(), None),
                (2, "b".into(), Some("added".into())),
                (1, "abc1234 docs: empty".into(), None),
                (2, "c".into(), Some("+2 -2".into())),
            ]
        );
        let stat = " a | 2 +-\n 1 file changed\n\ndiff --git a/a b/a\n--- a/a\n+++ b/a\n@@ -1 +1 @@\n-x\n+y\n";
        assert_eq!(listed(stat), [(1, "a".into(), Some("+1 -1".into()))]);
    }

    /// PGR-004: a `format-patch` series' mails by their subjects, a signature between them; an
    /// annotated tag's header by its name and message, its commit after it.
    #[test]
    fn mails_and_tags_are_commits() {
        let mails = "\
From 0123456789abcdef0123456789abcdef01234567 Mon Sep 17 00:00:00 2001
From: A <a@b>
Date: Thu, 19 Nov 2026 18:06:31 +0100
Subject: [PATCH 1/2] fix: the thing

Body.
---
 x | 1 +

diff --git a/x b/x
--- a/x
+++ b/x
@@ -0,0 +1 @@
+x
--
2.56.1

From 89abcdef0123456789abcdef0123456789abcdef Mon Sep 17 00:00:00 2001
From: A <a@b>
Subject: no prefix

diff --git a/y b/y
--- a/y
+++ b/y
@@ -1 +0,0 @@
-y
";
        assert_eq!(
            listed(mails),
            [
                (1, "0123456 fix: the thing".into(), None),
                (2, "x".into(), Some("+1".into())),
                (1, "89abcde no prefix".into(), None),
                (2, "y".into(), Some("-1".into())),
            ]
        );
        let tag = "\
tag v1.0
Tagger: A <a@b>
Date:   today

Release one

-----BEGIN PGP SIGNATURE-----
commit 0123abcdef
Author: A <a@b>

    Last fix

diff --git a/x b/x
--- a/x
+++ b/x
@@ -1 +1 @@
-a
+b
";
        assert_eq!(
            listed(tag),
            [
                (1, "tag v1.0 Release one".into(), None),
                (1, "0123abc Last fix".into(), None),
                (2, "x".into(), Some("+1 -1".into())),
            ]
        );
    }

    /// PGR-004: a context diff's (`diff -c`) files, `!` lines counted on both sides.
    #[test]
    fn context_diffs_list_their_files() {
        let context = "\
*** a/x.txt\t2026-11-19 18:05:33
--- b/x.txt\t2026-11-19 18:05:34
***************
*** 1,3 ****
  one
! two
- gone
--- 1,3 ----
  one
! TWO
+ new
***************
*** 9 ****
--- 9,10 ----
+ more
*** a/y.txt\t2026-11-19
--- b/y.txt\t2026-11-19
***************
*** 1 ****
! y
--- 1 ----
! Y
";
        assert_eq!(
            listed(context),
            [
                (1, "b/x.txt".into(), Some("+3 -2".into())),
                (1, "b/y.txt".into(), Some("+1 -1".into())),
            ]
        );
        assert_eq!(lines(context), [1, 16]);
    }

    #[test]
    fn a_merges_combined_hunks_are_counted() {
        let cc = "diff --cc x.rs\nindex 1,2..3\n--- a/x.rs\n+++ b/x.rs\n@@@ -1,2 -1,2 +1,2 @@@\n  a\n- b\n +c\n++d\n";
        assert_eq!(listed(cc), [(1, "x.rs".into(), Some("+2 -1".into()))]);
    }

    #[test]
    fn header_paths() {
        let one = one_path;
        assert_eq!(one("a/x y b/x y"), Some(("a/", "b/", "x y".into())));
        assert_eq!(one("a/x b/y"), None);
        // diff.noprefix: no characters lost
        assert_eq!(one("build.sh build.sh"), Some(("", "", "build.sh".into())));
        assert_eq!(
            one("src/lib.rs src/lib.rs"),
            Some(("", "", "src/lib.rs".into()))
        );
        // diff.mnemonicPrefix
        assert_eq!(one("i/x.rs w/x.rs"), Some(("i/", "w/", "x.rs".into())));
        // core.quotePath
        let quoted = r#""a/caf\303\251" "b/caf\303\251""#;
        assert_eq!(one(quoted), Some(("a/", "b/", r#""caf\303\251""#.into())));
        assert_eq!(header_path("--git a/x b/y"), "y");
        assert_eq!(header_path("--cc x.rs"), "x.rs");
        assert_eq!(header_path("-ruN old/x new/x"), "new/x");
    }

    /// `diff.noprefix` and `diff.mnemonicPrefix`: a file's paths lose the prefixes its
    /// `diff --git` line shows, header-only files and others alike.
    #[test]
    fn other_prefixes_name_their_files() {
        let noprefix = "\
diff --git src/lib.rs src/lib.rs
new file mode 100644
index 0000000..e69de29
diff --git build.sh build.sh
old mode 100644
new mode 100755
diff --git a/x.rs a/x.rs
--- a/x.rs
+++ a/x.rs
@@ -1 +1 @@
-a
+b
";
        let names: Vec<String> = listed(noprefix).into_iter().map(|f| f.1).collect();
        assert_eq!(names, ["src/lib.rs", "build.sh", "a/x.rs"]);
        let mnemonic = "\
diff --git i/main.rs w/main.rs
--- i/main.rs
+++ w/main.rs
@@ -1 +1 @@
-a
+b
diff --git c/img.png w/img.png
Binary files c/img.png and w/img.png differ
";
        let names: Vec<String> = listed(mnemonic).into_iter().map(|f| f.1).collect();
        assert_eq!(names, ["main.rs", "img.png"]);
    }
}
