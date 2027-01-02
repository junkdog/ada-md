//! The git gutter (ADR-06, architecture §8). Two diffs whose `+` side is the working tree, so
//! their line numbers agree: `git diff HEAD` (every change) and `git diff` (the unstaged ones).
//! A line marked by the unstaged diff is unstaged; one only the total diff marks is staged.
//!
//! [`run`] reads the outside world and runs in the effect runner; its raw diff text is the
//! recorded payload (ADR-19). Turning it into [`LineMarks`] is pure and happens in `update`.
//!
//! A file followed from a commit's diff (`git show`, `git log -p`) has that commit's change in its
//! gutter instead (ACT-004): the diff's own hunks ([`Change`]), whose lines are the commit's, moved
//! onto the working tree's by one more diff, [`since`] the commit. [`show`] makes the document of
//! a commit picked by its hash (ACT-005).

use std::env;
use std::ffi::OsStr;
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::OnceLock;
use std::thread;

use anpa::combinators::{map, right, succeed};
use anpa::core::{ParserExtNoState, StrParser};
use anpa::number::integer;
use anpa::parsers::skip;
use anpa::tuplify;

use crate::doc::LineRange;
use crate::layout::Layout;
use crate::order;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Kind {
    /// Lines were deleted after this one.
    Deleted,
    Added,
    Modified,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Stage {
    /// The index differs from `HEAD`, and the working tree matches the index.
    Staged,
    /// The working tree differs from the index.
    Unstaged,
}

/// Ordered by strength: unstaged beats staged, then modified beats added beats deleted.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Mark {
    pub stage: Stage,
    pub kind: Kind,
}

impl Mark {
    /// The index of the mark's glyph and style, in the order of the `Gutter*` style keys.
    pub fn index(self) -> usize {
        let kind = match self.kind {
            Kind::Added => 0,
            Kind::Modified => 1,
            Kind::Deleted => 2,
        };
        match self.stage {
            Stage::Unstaged => kind,
            Stage::Staged => 3 + kind,
        }
    }
}

/// `@@ -a,b +c,d @@`: `b` old lines at `a` became `d` new lines at `c`. A missing count is 1, and
/// a side with no lines starts after the line it names.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Hunk {
    old_start: u32,
    old: u32,
    new_start: u32,
    new: u32,
}

/// Lines a diff changed together, as a `-U0` hunk counts them: `old` lines became `new` at line
/// `new_start`, or went after it when `new` is 0.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Run {
    pub old: u32,
    pub new_start: u32,
    pub new: u32,
}

impl Run {
    /// The lines it marks, a deletion before the first line on line 0.
    fn marks(self) -> impl Iterator<Item = (u32, Kind)> {
        let modified = self.old.min(self.new);
        let deleted = (self.new == 0 && self.old > 0).then_some((self.new_start, Kind::Deleted));
        let lines = self.new_start..self.new_start.saturating_add(self.new);
        let changed = lines.map(move |l| match l - self.new_start < modified {
            true => (l, Kind::Modified),
            false => (l, Kind::Added),
        });
        deleted.into_iter().chain(changed)
    }
}

/// What a commit changed in a file, by the lines of the file as the commit left it (ACT-004).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Change {
    /// The commit's hash, as the diff has it.
    pub commit: String,
    /// In order.
    pub runs: Vec<Run>,
}

/// A hash short enough to read, as git abbreviates them.
pub fn short(hash: &str) -> &str {
    hash.get(..7).unwrap_or(hash)
}

/// Where the lines of a file as a commit left it are in the working tree's: read from the diff
/// between the two ([`since`]).
#[derive(Clone, Debug, Default)]
pub struct Moved(Vec<Hunk>);

impl Moved {
    pub fn new(diff: &str) -> Self {
        Moved(hunks(diff).collect())
    }

    /// Where line `line` is now; or, edited or gone since, the line that is where it was.
    pub fn line(&self, line: u32) -> Result<u32, u32> {
        // the first line past a side, which with no lines is after the one it names
        let past = |start: u32, n: u32| start.saturating_add(n.max(1));
        let i = self.0.partition_point(|h| past(h.old_start, h.old) <= line);
        if let Some(h) = self.0.get(i)
            && h.old > 0
            && h.old_start <= line
        {
            let into = (line - h.old_start).min(h.new.saturating_sub(1));
            return Err(h.new_start.saturating_add(into).max(1));
        }
        Ok(match i.checked_sub(1).map(|i| self.0[i]) {
            None => line,
            Some(h) => (line.saturating_sub(past(h.old_start, h.old)))
                .saturating_add(past(h.new_start, h.new)),
        })
    }
}

fn range<'a>() -> impl StrParser<'a, (u32, u32)> {
    tuplify!(
        integer(),
        map(succeed(right(skip(','), integer())), |n: Option<u32>| n
            .unwrap_or(1))
    )
}

fn hunk_header<'a>() -> impl StrParser<'a, Hunk> {
    map(
        tuplify!(right(skip("@@ -"), range()), right(skip(" +"), range())),
        |((old_start, old), (new_start, new))| Hunk {
            old_start,
            old,
            new_start,
            new,
        },
    )
}

/// The hunks of a `-U0` diff.
fn hunks(diff: &str) -> impl Iterator<Item = Hunk> + '_ {
    (diff.lines())
        .filter(|l| l.starts_with("@@ "))
        .filter_map(|l| hunk_header().parse(l).result)
}

/// The working-tree lines a `-U0` diff marks, by line, unsorted.
fn diff_marks(diff: &str) -> Vec<(u32, Kind)> {
    let run = |h: Hunk| Run {
        old: h.old,
        new_start: h.new_start,
        new: h.new,
    };
    (hunks(diff).flat_map(|h| run(h).marks()))
        .map(|(l, kind)| (l.max(1), kind))
        .collect()
}

/// The strongest mark of each line, in their order: unstaged wins, as the newest edit.
fn strongest_by_line(mut marks: Vec<(u32, Mark)>) -> Vec<(u32, Mark)> {
    // the strongest of a line's first, in `Mark`'s order
    order::by_key(&mut marks, |&(line, Mark { stage, kind })| {
        u64::from(line) << 32 | u64::from(!((stage as u32) << 8 | kind as u32))
    });
    marks.dedup_by_key(|&mut (line, _)| line);
    marks
}

/// Which source lines changed, and how.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct LineMarks {
    /// One mark per line, sorted by line.
    marks: Vec<(u32, Mark)>,
    /// The file isn't tracked: every line is new.
    untracked: bool,
    /// The commit whose change they are, when it isn't the uncommitted one (ACT-004).
    commit: Option<String>,
}

impl LineMarks {
    /// Combine the total diff (`git diff HEAD`) with the unstaged one (`git diff`).
    pub fn new(total: &str, unstaged: &str, untracked: bool) -> Self {
        let mut marks: Vec<(u32, Mark)> = Vec::new();
        let mut add = |diff: &str, stage| {
            for (line, kind) in diff_marks(diff) {
                marks.push((line, Mark { stage, kind }));
            }
        };
        add(total, Stage::Staged);
        add(unstaged, Stage::Unstaged);
        Self {
            marks: strongest_by_line(marks),
            untracked,
            commit: None,
        }
    }

    /// What a commit changed, on the lines where the working tree has it: a line edited since has no
    /// mark. In the staged marks' colors, as a commit's change is settled.
    pub fn of_change(change: &Change, moved: &Moved) -> Self {
        let mark = |kind| Mark {
            stage: Stage::Staged,
            kind,
        };
        let marks = (change.runs.iter().flat_map(|run| run.marks()))
            .filter_map(|(l, kind)| Some((moved.line(l).ok()?.max(1), mark(kind))))
            .collect();
        Self {
            marks: strongest_by_line(marks),
            untracked: false,
            commit: Some(change.commit.clone()),
        }
    }

    /// The commit whose change they are, when it isn't the uncommitted one.
    pub fn commit(&self) -> Option<&str> {
        self.commit.as_deref()
    }

    pub fn is_empty(&self) -> bool {
        self.marks.is_empty() && !self.untracked
    }

    /// The strongest mark on `lines`.
    fn strongest(&self, lines: LineRange) -> Option<Mark> {
        if lines.is_none() {
            return None;
        }
        if self.untracked {
            return Some(Mark {
                stage: Stage::Unstaged,
                kind: Kind::Added,
            });
        }
        let from = self.marks.partition_point(|&(l, _)| l < lines.start);
        self.marks[from..]
            .iter()
            .take_while(|&&(l, _)| l <= lines.end)
            .map(|&(_, m)| m)
            .max()
    }

    /// Row `row`'s mark: the strongest mark on its lines. A deletion shows on the last row
    /// above the gap it left, where the glyph's low bar sits, even when the line it follows
    /// renders nothing (a blank line between blocks). A row without source (spacing, table
    /// borders) bridges the rows around it when both carry the same mark, so a changed run
    /// reads as one bar; never a deletion, which marks a point, not a span.
    pub fn row_mark(&self, layout: &Layout, row: u32) -> Option<Mark> {
        if !layout.get_row(row)?.src.is_none() {
            return self.source_row_mark(layout, row);
        }
        let sourced = |&r: &u32| !layout.row(r).src.is_none();
        let above = (0..row).rev().find(sourced)?;
        let below = (row..layout.row_count()).find(sourced)?;
        let mark = self.source_row_mark(layout, above)?;
        (mark.kind != Kind::Deleted && self.source_row_mark(layout, below) == Some(mark))
            .then_some(mark)
    }

    /// [`Self::row_mark`] for a row that renders source lines.
    fn source_row_mark(&self, layout: &Layout, row: u32) -> Option<Mark> {
        let mut rows = layout.rows_from(row).map(|r| r.src);
        let src = rows.next()?;
        self.lines_mark(src, || rows.find(|s| !s.is_none()))
    }

    /// The mark of a row that renders `src`, `next` the lines of the next row that renders any.
    fn lines_mark(&self, src: LineRange, next: impl FnOnce() -> Option<LineRange>) -> Option<Mark> {
        if self.untracked {
            return self.strongest(src);
        }
        // This row owns the deletions after its first line, up to the next row's first line.
        let next = next().map_or(u32::MAX, |s| s.start);
        let owned = src.start..next.max(src.start);
        let last = src.end.max(owned.end.saturating_sub(1));
        let from = self.marks.partition_point(|&(l, _)| l < src.start);
        self.marks[from..]
            .iter()
            .take_while(|&&(l, _)| l <= last)
            .filter(|&&(l, m)| match m.kind {
                Kind::Deleted => owned.contains(&l),
                _ => l <= src.end,
            })
            .map(|&(_, m)| m)
            .max()
    }

    /// The rows where a run of changed rows starts, in order, by [`Self::row_mark`]'s marks. The rows
    /// are read once, in order: a file's row on its own is read from the last kept one before it.
    pub fn change_starts(&self, layout: &Layout) -> Vec<u32> {
        let mut starts = Vec::new();
        let mut rows = (layout.reader())
            .map(|r| (r.r, r.row.src))
            .filter(|(_, src)| !src.is_none())
            .peekable();
        // the last row that renders source lines, and its mark
        let mut above: Option<(u32, Mark)> = None;
        while let Some((r, src)) = rows.next() {
            let mark = self.lines_mark(src, || rows.peek().map(|&(_, src)| src));
            // the rows without source between the two go on with a mark both have, but a deletion's
            let goes_on = above.is_some_and(|(row, m)| {
                Some(m) == mark && (row + 1 == r || m.kind != Kind::Deleted)
            });
            if mark.is_some() && !goes_on {
                starts.push(r);
            }
            above = mark.map(|m| (r, m));
        }
        starts
    }
}

/// What `git` says about a file. `None` from [`run`] means no gutter: not in a repository, or
/// git isn't there.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Diffs {
    pub total: String,
    pub unstaged: String,
    pub untracked: bool,
}

/// `git`'s path, looked up in `PATH` once: given a bare name, every run would try each entry
/// before it. A bare `git` when none of the absolute entries has one, for the OS to find.
fn git_program() -> &'static Path {
    static GIT: OnceLock<PathBuf> = OnceLock::new();
    GIT.get_or_init(|| {
        let exe = format!("git{}", env::consts::EXE_SUFFIX);
        let runnable = |p: &Path| {
            p.metadata().is_ok_and(|m| {
                #[cfg(unix)]
                let runs = std::os::unix::fs::PermissionsExt::mode(&m.permissions()) & 0o111 != 0;
                #[cfg(not(unix))]
                let runs = true;
                m.is_file() && runs
            })
        };
        env::var_os("PATH")
            .and_then(|paths| {
                env::split_paths(&paths)
                    .filter(|d| d.is_absolute())
                    .map(|d| d.join(&exe))
                    .find(|p| runnable(p))
            })
            .unwrap_or_else(|| PathBuf::from("git"))
    })
}

fn command<S: AsRef<OsStr>>(dir: &Path, args: &[S]) -> Command {
    let mut command = Command::new(git_program());
    (command.arg("-C").arg(dir).args(args))
        .env("GIT_OPTIONAL_LOCKS", "0")
        // the file's name is a path, never a pattern: `*` or a leading `:` match only themselves
        .env("GIT_LITERAL_PATHSPECS", "1")
        .stdin(Stdio::null())
        .stderr(Stdio::null());
    command
}

fn git<S: AsRef<OsStr>>(dir: &Path, args: &[S]) -> Option<String> {
    let out = command(dir, args).output().ok()?;
    out.status
        .success()
        .then(|| String::from_utf8_lossy(&out.stdout).into_owned())
}

/// Whether git could find a repository from `dir`: a `.git` there or in a directory above it,
/// along the path as given or the one its links resolve to. It only rules a repository out, so
/// a file outside every one costs a few `stat`s and no process; git has the last word on the
/// rest. `GIT_DIR` or `GIT_WORK_TREE` in the environment may place one anywhere.
fn maybe_in_repo(dir: &Path) -> bool {
    if env::var_os("GIT_DIR").is_some() || env::var_os("GIT_WORK_TREE").is_some() {
        return true;
    }
    let found = |d: &Path| {
        d.ancestors()
            .any(|a| a.join(".git").symlink_metadata().is_ok())
    };
    let Ok(dir) = std::path::absolute(dir) else {
        return true;
    };
    // git walks up from the resolved directory: a link into a repository is in it
    found(&dir) || fs::canonicalize(&dir).is_ok_and(|real| real != dir && found(&real))
}

/// One file's state, from `git status --porcelain=v2`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Status {
    /// Git ignores the file, or a directory it's in.
    Ignored,
    Untracked,
    /// In the index: `staged` when the index differs from `HEAD`, `unstaged` when the working
    /// tree differs from the index. A conflict is both.
    Tracked {
        staged: bool,
        unstaged: bool,
    },
}

/// The first entry of `git status --porcelain=v2` for one file. No entry is a tracked file
/// with no changes.
fn status(out: &str) -> Status {
    for line in out.lines() {
        match line.as_bytes() {
            [b'!', ..] => return Status::Ignored,
            [b'?', ..] => return Status::Untracked,
            [b'u', ..] => {
                return Status::Tracked {
                    staged: true,
                    unstaged: true,
                };
            }
            // `1 XY …` or `2 XY …` (renamed): X the index against `HEAD`, Y the work tree
            [b'1' | b'2', b' ', x, y, ..] => {
                return Status::Tracked {
                    staged: *x != b'.',
                    unstaged: *y != b'.',
                };
            }
            _ => {}
        }
    }
    Status::Tracked {
        staged: false,
        unstaged: false,
    }
}

/// A diff between a file's versions, its hunks without context.
const DIFF: [&str; 5] = [
    "diff",
    "--no-color",
    "--no-ext-diff",
    "--no-textconv",
    "-U0",
];

/// The folder a file is in.
fn dir_of(path: &Path) -> &Path {
    match path.parent() {
        Some(p) if !p.as_os_str().is_empty() => p,
        _ => Path::new("."),
    }
}

/// The diff from `path` as `commit` left it to the working tree's ([`Moved`]): empty when it's the
/// same. `None` where git doesn't know the commit, as outside its repository.
pub fn since(path: &Path, commit: &str) -> Option<String> {
    let dir = dir_of(path);
    if !is_id(commit) || !maybe_in_repo(dir) {
        return None;
    }
    let mut args = DIFF.map(OsStr::new).to_vec();
    args.extend([OsStr::new(commit), OsStr::new("--"), path.file_name()?]);
    git(dir, &args)
}

/// Whether git can be handed `commit` for a commit: hex digits alone, and so no option of its.
fn is_id(commit: &str) -> bool {
    commit.len() >= 7 && commit.bytes().all(|b| b.is_ascii_hexdigit())
}

/// Whether `word` may be a commit's hash, whole or cut short: 7 to 40 lowercase hex digits.
pub fn is_hash(word: &str) -> bool {
    (7..=40).contains(&word.len()) && word.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

/// The folders whose repositories a hash in `file` may be from: the file's own, then the working
/// directory, which is all there is for text from stdin. A note may be kept in another repository
/// than the code it's about.
fn dirs(file: Option<&Path>) -> impl Iterator<Item = &Path> + Clone {
    (file.map(dir_of).into_iter()).chain(std::iter::once(Path::new(".")))
}

/// Whether a hash in `file`, or in stdin's text, may name a commit: there is a repository for it to
/// be in. A few `stat`s, and no process.
pub fn may_have_commits(file: Option<&Path>) -> bool {
    dirs(file).any(maybe_in_repo)
}

/// The top of the worktree `commit` is in, for a hash in `file` or in stdin's text: empty when
/// that is the working directory, so that the paths under it read as they do on the command line.
pub fn top(file: Option<&Path>, commit: &str) -> Option<PathBuf> {
    if !is_id(commit) {
        return None;
    }
    let commit = format!("{commit}^{{commit}}");
    let args = ["rev-parse", "--show-toplevel", &commit, "--"];
    let out = (dirs(file).filter(|d| maybe_in_repo(d))).find_map(|dir| git(dir, &args))?;
    let top = PathBuf::from(out.lines().next()?);
    let here = |top: &Path| {
        let (top, here) = (fs::canonicalize(top), fs::canonicalize("."));
        top.is_ok_and(|top| here.is_ok_and(|here| here == top))
    };
    Some(match here(&top) {
        true => PathBuf::new(),
        false => top,
    })
}

/// The most of a commit's diff ada shows.
const MAX_SHOWN: u64 = 64 << 20;

/// `git show` of `hash`, a commit's or an annotated tag's found in `file` or in stdin's text; or
/// why there is none to show. As git writes it whatever its config says, where the config would
/// leave out what ada reads in it: the `commit <hash>` line, and paths from the worktree's top.
pub fn show(file: Option<&Path>, hash: &str) -> Result<String, String> {
    if !is_id(hash) {
        return Err(format!("{hash} is no commit's hash"));
    }
    let mut found = (dirs(file).filter(|d| maybe_in_repo(d))).peekable();
    if found.peek().is_none() {
        return Err("not in a git repository".to_owned());
    }
    let kind = |dir| Some((dir, git(dir, &["cat-file", "-t", hash])?));
    let Some((dir, kind)) = found.find_map(kind) else {
        return Err(format!("the repository has no commit {hash}"));
    };
    match kind.trim() {
        "commit" | "tag" => {}
        kind => return Err(format!("{hash} is a {kind}, not a commit")),
    }
    let args = [
        "-c",
        "diff.relative=false",
        "show",
        "--no-color",
        "--no-ext-diff",
        "--no-textconv",
        "--no-show-signature",
        "--format=medium",
        hash,
        "--",
    ];
    let failed = |e: std::io::Error| format!("can't run git: {e}");
    let mut child = (command(dir, &args).stdout(Stdio::piped()).spawn()).map_err(failed)?;
    let mut bytes = Vec::new();
    let read = match child.stdout.take() {
        Some(out) => out.take(MAX_SHOWN + 1).read_to_end(&mut bytes),
        None => Ok(0),
    };
    let over = bytes.len() as u64 > MAX_SHOWN;
    if over || read.is_err() {
        let _ = child.kill();
    }
    let status = child.wait().map_err(failed)?;
    read.map_err(failed)?;
    match status.success() {
        _ if over => Err(format!("over {} MB", MAX_SHOWN >> 20)),
        true => Ok(crate::utf8::lossy(bytes)),
        false => Err(format!("git can't show {hash}")),
    }
}

/// The diffs for `path`. One `git status` says which of them can show anything, and only those
/// run, two at once when both do; outside every repository nothing runs (INIT-011). `None`
/// outside a work tree, and for a file git ignores: git shows nothing for one, so neither does
/// the gutter (an ignored note isn't a new one).
pub fn run(path: &Path) -> Option<Diffs> {
    let dir = dir_of(path);
    let name = path.file_name()?;
    if !maybe_in_repo(dir) {
        return None;
    }
    let os = |s: &'static str| OsStr::new(s);
    // the untracked and ignored files asked for, whatever `status.showUntrackedFiles` says
    let out = git(
        dir,
        &[
            os("status"),
            os("--porcelain=v2"),
            os("--untracked-files=all"),
            os("--ignored=matching"),
            os("--"),
            name,
        ],
    )?;
    let (staged, unstaged) = match status(&out) {
        Status::Ignored => return None,
        Status::Untracked => {
            return Some(Diffs {
                total: String::new(),
                unstaged: String::new(),
                untracked: true,
            });
        }
        Status::Tracked { staged, unstaged } => (staged, unstaged),
    };
    let diff = DIFF.map(os);
    fn with<'a>(diff: &[&'a OsStr], base: &'a OsStr, name: &'a OsStr) -> Vec<&'a OsStr> {
        let mut args = diff.to_vec();
        args.extend([base, OsStr::new("--"), name]);
        args
    }
    let unstaged_diff = || {
        let mut args = diff.to_vec();
        args.extend([os("--"), name]);
        git(dir, &args).unwrap_or_default()
    };
    let total_diff = || {
        git(dir, &with(&diff, os("HEAD"), name))
            .or_else(|| {
                // no commits yet: everything is new relative to the empty tree
                let empty = git(
                    dir,
                    &[os("hash-object"), os("-t"), os("tree"), os("/dev/null")],
                )?;
                git(dir, &with(&diff, OsStr::new(empty.trim()), name))
            })
            .unwrap_or_default()
    };
    let (total, unstaged) = match (staged, unstaged) {
        (false, false) => Default::default(),
        // the index matches `HEAD`, so every change since `HEAD` is unstaged
        (false, true) => {
            let unstaged = unstaged_diff();
            (unstaged.clone(), unstaged)
        }
        // the working tree matches the index: nothing is unstaged
        (true, false) => (total_diff(), String::new()),
        (true, true) => thread::scope(|s| {
            let unstaged = s.spawn(unstaged_diff);
            (total_diff(), unstaged.join().unwrap_or_default())
        }),
    };
    Some(Diffs {
        total,
        unstaged,
        untracked: false,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn m(stage: Stage, kind: Kind) -> Mark {
        Mark { stage, kind }
    }

    #[test]
    fn hunk_headers() {
        let h = |s: &str| hunk_header().parse(s).result;
        assert_eq!(
            h("@@ -12,3 +12,0 @@ fn foo"),
            Some(Hunk {
                old_start: 12,
                old: 3,
                new_start: 12,
                new: 0
            })
        );
        assert_eq!(
            h("@@ -5 +7 @@"),
            Some(Hunk {
                old_start: 5,
                old: 1,
                new_start: 7,
                new: 1
            })
        );
        assert_eq!(h("@@@ -1 +1 @@@"), None);
    }

    #[test]
    fn hunks_become_marks() {
        let diff = "diff --git a/x b/x\n--- a/x\n+++ b/x\n@@ -0,0 +1,2 @@\n+a\n+b\n@@ -5,1 +7,3 @@\n-x\n+y\n+z\n+w\n@@ -9,2 +11,0 @@\n-p\n-q\n@@ -20,2 +20 @@\n-1\n-2\n+3\n@@ -30,1 +0,0 @@\n";
        let mut marks = diff_marks(diff);
        marks.sort_unstable();
        use Kind::*;
        assert_eq!(
            marks,
            [
                (1, Deleted),
                (1, Added),
                (2, Added),
                (7, Modified),
                (8, Added),
                (9, Added),
                (11, Deleted),
                (20, Modified)
            ]
        );
    }

    #[test]
    fn hunks_at_the_end_of_u32_saturate() {
        // found by fuzz round 2: `new_start + modified` overflowed; lines past the end drop
        assert_eq!(diff_marks("@@ -1,2 +4294967295,3 @@\n"), []);
    }

    /// Lines moved through a diff as a walk over both files moves them.
    #[test]
    fn lines_move_through_a_diff() {
        let moved = Moved::new("");
        assert_eq!((moved.line(0), moved.line(7)), (Ok(0), Ok(7)));
        // two lines in at the top; 4 gone; 6 and 7 now one line; three in after 9
        let diff = "@@ -0,0 +1,2 @@\n@@ -4 +5,0 @@\n@@ -6,2 +7 @@\n@@ -9,0 +10,3 @@\n";
        let moved = Moved::new(diff);
        let lines: Vec<_> = (0..=11).map(|l| moved.line(l)).collect();
        assert_eq!(
            lines,
            [
                Ok(0),
                Ok(3),
                Ok(4),
                Ok(5),
                Err(5),
                Ok(6),
                Err(7),
                Err(7),
                Ok(8),
                Ok(9),
                Ok(13),
                Ok(14)
            ]
        );
        assert_eq!(Moved::new("@@ -1,9 +0,0 @@\n").line(3), Err(1));
        // hunks no diff has, out of order and past the last line there can be
        let odd = "@@ -9 +4294967295,9 @@\n@@ -2,4294967295 +1 @@\n@@ -4294967295 +1 @@\n";
        for line in [0, 1, 2, 9, 10, u32::MAX] {
            let _ = Moved::new(odd).line(line);
        }
    }

    /// A commit's marks go where its lines are now, but for those of lines edited since.
    #[test]
    fn a_commits_change_moves_with_its_lines() {
        let run = |old, new_start, new| Run {
            old,
            new_start,
            new,
        };
        let change = Change {
            commit: "0123abcd".into(),
            runs: vec![run(1, 0, 0), run(1, 3, 2), run(2, 8, 0), run(0, 20, 2)],
        };
        use Kind::*;
        let marks = |diff: &str| {
            let lm = LineMarks::of_change(&change, &Moved::new(diff));
            assert_eq!(lm.commit(), Some("0123abcd"));
            assert!(lm.marks.iter().all(|(_, m)| m.stage == Stage::Staged));
            (lm.marks.iter().map(|&(l, m)| (l, m.kind))).collect::<Vec<_>>()
        };
        assert_eq!(
            marks(""),
            [
                (1, Deleted),
                (3, Modified),
                (4, Added),
                (8, Deleted),
                (20, Added),
                (21, Added)
            ]
        );
        assert_eq!(
            marks("@@ -4 +4 @@\n@@ -10,0 +11,5 @@\n@@ -21,3 +25,0 @@\n"),
            [(1, Deleted), (3, Modified), (8, Deleted), (25, Added)]
        );
    }

    #[test]
    fn hashes_are_hex_words() {
        assert!(is_hash("9d552f3") && is_hash(&"a".repeat(40)));
        for word in ["9d552f", &"a".repeat(41), "9D552F3", "9d552g3", "--hel"] {
            assert!(!is_hash(word), "{word}");
        }
    }

    #[test]
    fn unstaged_beats_staged() {
        let total = "@@ -1 +1 @@\n@@ -0,0 +5,2 @@\n";
        let unstaged = "@@ -0,0 +6 @@\n@@ -9 +8,0 @@\n";
        let lm = LineMarks::new(total, unstaged, false);
        use Kind::*;
        use Stage::*;
        assert_eq!(
            lm.marks,
            [
                (1, m(Staged, Modified)),
                (5, m(Staged, Added)),
                (6, m(Unstaged, Added)),
                (8, m(Unstaged, Deleted)),
            ]
        );
        assert_eq!(lm.strongest(LineRange::new(5, 6)), Some(m(Unstaged, Added)));
        assert_eq!(lm.strongest(LineRange::new(2, 4)), None);
        assert_eq!(lm.strongest(LineRange::NONE), None);
        assert_eq!(m(Staged, Deleted).index(), 5);
        assert_eq!(m(Unstaged, Modified).index(), 1);
    }

    #[test]
    fn rows_get_marks_and_deletions_sit_on_the_last_row() {
        let theme = crate::theme::Theme::builtin();
        let doc = crate::doc::parse("alpha beta gamma delta\n\nnext\n");
        let params = crate::layout::LayoutParams {
            width: 20,
            max_width: None,
            table_mode: Default::default(),
            code_wrap: true,
            code_labels: true,
            bare: false,
            line_numbers: Default::default(),
            glyphs_gen: 0,
            properties: Default::default(),
            images: None,
        };
        let layout = crate::layout::layout(&doc, &theme.glyphs, params);
        let rows: Vec<_> = layout.rows_from(0).map(|r| r.src).collect();
        // alpha beta gamma / delta / (blank) / next
        let line = LineRange::line;
        assert_eq!(rows, [line(1), line(1), LineRange::NONE, line(3)]);
        let lm = LineMarks::new("@@ -2 +1,0 @@\n@@ -0,0 +3 @@\n", "", false);
        let marks: Vec<_> = (0..layout.row_count())
            .map(|r| lm.row_mark(&layout, r).map(|m| m.kind))
            .collect();
        assert_eq!(marks, [None, Some(Kind::Deleted), None, Some(Kind::Added)]);
        assert_eq!(lm.change_starts(&layout), [1, 3]);

        // a deletion after the blank line 2, which no row renders, lands above the gap
        let lm = LineMarks::new("@@ -3 +2,0 @@\n", "", false);
        let marks: Vec<_> = (0..layout.row_count())
            .map(|r| lm.row_mark(&layout, r).map(|m| m.kind))
            .collect();
        assert_eq!(marks, [None, Some(Kind::Deleted), None, None]);
    }

    #[test]
    fn rows_without_source_bridge_matching_marks() {
        let theme = crate::theme::Theme::builtin();
        let doc = crate::doc::parse("one\n\ntwo\n\nthree\n");
        let params = crate::layout::LayoutParams {
            width: 20,
            max_width: None,
            table_mode: Default::default(),
            code_wrap: true,
            code_labels: true,
            bare: false,
            line_numbers: Default::default(),
            glyphs_gen: 0,
            properties: Default::default(),
            images: None,
        };
        let layout = crate::layout::layout(&doc, &theme.glyphs, params);
        let line = LineRange::line;
        let rows: Vec<_> = layout.rows_from(0).map(|r| r.src).collect();
        assert_eq!(
            rows,
            [line(1), LineRange::NONE, line(3), LineRange::NONE, line(5)]
        );
        let kinds = |lm: &LineMarks| -> Vec<_> {
            (0..layout.row_count())
                .map(|r| lm.row_mark(&layout, r).map(|m| m.kind))
                .collect()
        };
        use Kind::*;

        // untracked: one unbroken bar
        let lm = LineMarks::new("", "", true);
        assert_eq!(kinds(&lm), [Some(Added); 5]);
        assert_eq!(lm.change_starts(&layout), [0]);

        // added 1-3, modified 5: the gap between added rows fills, the one before 5 doesn't
        let lm = LineMarks::new("@@ -0,0 +1,3 @@\n@@ -3 +5 @@\n", "", false);
        assert_eq!(
            kinds(&lm),
            [Some(Added), Some(Added), Some(Added), None, Some(Modified)]
        );

        // same kind, different stage: no bridge
        let lm = LineMarks::new("@@ -0,0 +1 @@\n@@ -0,0 +3 @@\n", "@@ -0,0 +3 @@\n", false);
        assert_eq!(kinds(&lm), [Some(Added), None, Some(Added), None, None]);

        // deletions mark a point, never a span
        let lm = LineMarks::new("@@ -2 +1,0 @@\n@@ -5 +3,0 @@\n", "", false);
        assert_eq!(kinds(&lm), [Some(Deleted), None, Some(Deleted), None, None]);
    }

    /// The changes' starts, read in one pass, are where [`LineMarks::row_mark`] changes, in notes and in
    /// files whose lines wrap.
    #[test]
    fn change_starts_are_the_row_marks() {
        let theme = crate::theme::Theme::builtin();
        let note = "# one\n\ntwo words\n\n| a | b |\n|---|---|\n| c | d |\n| e | f |\n\n- x\n- y\n\n\n```\ncode\n\nmore\n```\n\nend\n";
        let long = "word ".repeat(40);
        let code = format!("fn a() {{}}\n\n{long}\n{long}\n\n\nlet b;\n{long}\nlet c;\n");
        let docs = [
            crate::doc::parse(note),
            crate::doc::file::code(&code, None),
            crate::doc::parse(""),
        ];
        let diffs = [
            ("", ""),
            ("@@ -0,0 +1,3 @@\n@@ -3 +5 @@\n", ""),
            (
                "@@ -0,0 +3,5 @@\n@@ -9 +10 @@\n",
                "@@ -0,0 +4 @@\n@@ -9 +10 @@\n",
            ),
            ("@@ -2 +1,0 @@\n@@ -5 +3,0 @@\n@@ -9 +4,0 @@\n", ""),
            (
                "@@ -1 +0,0 @@\n@@ -3 +3 @@\n@@ -5 +3,0 @@\n@@ -8,2 +8 @@\n",
                "@@ -5 +3,0 @@\n",
            ),
        ];
        let mut found = 0;
        for (doc, width) in docs.iter().flat_map(|d| [1, 7, 20, 80].map(|w| (d, w))) {
            let params = crate::layout::LayoutParams {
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
            };
            let layout = crate::layout::layout(doc, &theme.glyphs, params);
            for (total, unstaged) in diffs {
                for untracked in [false, true] {
                    let lm = LineMarks::new(total, unstaged, untracked);
                    let marks: Vec<_> = (0..layout.row_count())
                        .map(|r| lm.row_mark(&layout, r))
                        .collect();
                    let starts: Vec<u32> = (0..layout.row_count())
                        .filter(|&r| {
                            let mark = marks[r as usize];
                            let above = r.checked_sub(1).and_then(|r| marks[r as usize]);
                            mark.is_some() && mark != above
                        })
                        .collect();
                    let what = format!("{total:?} {unstaged:?} {untracked} at {width}");
                    assert_eq!(lm.change_starts(&layout), starts, "{what}");
                    found += starts.len();
                }
            }
        }
        assert!(found > 50, "{found}");
    }

    #[test]
    fn untracked_marks_everything() {
        let lm = LineMarks::new("", "", true);
        assert!(!lm.is_empty());
        assert_eq!(
            lm.strongest(LineRange::line(3)).map(|m| m.kind),
            Some(Kind::Added)
        );
        assert!(LineMarks::new("", "", false).is_empty());
    }

    #[test]
    fn status_entries() {
        let tracked = |staged, unstaged| Status::Tracked { staged, unstaged };
        assert_eq!(status(""), tracked(false, false));
        assert_eq!(status("! note.md\n"), Status::Ignored);
        // a file in an ignored directory: git names the directory
        assert_eq!(status("! ./\n"), Status::Ignored);
        assert_eq!(status("? note.md\n"), Status::Untracked);
        let entry = |xy: &str| format!("1 {xy} N... 100644 100644 100644 0123 4567 note.md\n");
        assert_eq!(status(&entry(".M")), tracked(false, true));
        assert_eq!(status(&entry("M.")), tracked(true, false));
        assert_eq!(status(&entry("MM")), tracked(true, true));
        // intent to add: nothing staged, the whole file unstaged
        assert_eq!(status(&entry(".A")), tracked(false, true));
        assert_eq!(
            status("2 R. N... 100644 100644 100644 0123 0123 R100 new.md\told.md\n"),
            tracked(true, false)
        );
        assert_eq!(
            status("u UU N... 100644 100644 100644 100644 0 1 2 note.md\n"),
            tracked(true, true)
        );
        assert_eq!(status("# branch.oid (initial)\n"), tracked(false, false));
    }

    #[test]
    fn repositories_are_ruled_out_by_their_dot_git() {
        let dir = std::env::temp_dir().join(format!("ada-git-walk-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("repo/.git")).unwrap();
        std::fs::create_dir_all(dir.join("repo/a/b")).unwrap();
        std::fs::create_dir_all(dir.join("worktree")).unwrap();
        // a linked work tree or a submodule: `.git` is a file
        std::fs::write(dir.join("worktree/.git"), "gitdir: elsewhere\n").unwrap();
        std::fs::create_dir_all(dir.join("plain")).unwrap();
        let in_env = env::var_os("GIT_DIR").is_some() || env::var_os("GIT_WORK_TREE").is_some();
        assert!(maybe_in_repo(&dir.join("repo/a/b")));
        assert!(maybe_in_repo(&dir.join("repo")));
        assert!(maybe_in_repo(&dir.join("worktree")));
        assert_eq!(maybe_in_repo(&dir.join("plain")), in_env);
        #[cfg(unix)]
        {
            // git resolves the directory: a link into a repository is in it
            std::os::unix::fs::symlink(dir.join("repo/a"), dir.join("plain/link")).unwrap();
            assert!(maybe_in_repo(&dir.join("plain/link")));
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// A real repository: a staged edit, then an unstaged one on top.
    #[test]
    fn staged_and_unstaged_in_a_real_repo() {
        let dir = std::env::temp_dir().join(format!("ada-git-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let sh = |args: &[&str]| {
            Command::new("git")
                .arg("-C")
                .arg(&dir)
                .args([
                    "-c",
                    "user.name=t",
                    "-c",
                    "user.email=t@t",
                    "-c",
                    "commit.gpgsign=false",
                ])
                .args(args)
                .output()
                .is_ok_and(|o| o.status.success())
        };
        if !sh(&["init", "-q"]) {
            return; // no git here
        }
        let file = dir.join("note.md");
        // an ignored file gets no gutter, as git shows nothing for it
        std::fs::write(dir.join(".gitignore"), "/ignored.md\n/build/\n").unwrap();
        std::fs::create_dir_all(dir.join("build")).unwrap();
        std::fs::write(dir.join("ignored.md"), "x\n").unwrap();
        std::fs::write(dir.join("build/out.md"), "x\n").unwrap();
        assert_eq!(run(&dir.join("ignored.md")), None, "an ignored file");
        assert_eq!(
            run(&dir.join("build/out.md")),
            None,
            "a file in an ignored directory"
        );
        std::fs::write(dir.join("other.md"), "x\n").unwrap();
        assert_eq!(
            run(&dir.join("other.md")),
            Some(Diffs {
                total: String::new(),
                unstaged: String::new(),
                untracked: true
            })
        );
        std::fs::write(&file, "a\nb\nc\nd\n").unwrap();
        // a name git would read as a pattern matches only itself (brackets: Windows has no `*` in names)
        std::fs::write(dir.join("n[o]te.md"), "x\n").unwrap();
        assert!(sh(&["add", "--", "note.md", ":(literal)n[o]te.md"]));
        assert!(sh(&["commit", "-q", "-m", "init"]));
        let marks = |path: &Path| {
            let diffs = run(path).expect("in a repo");
            LineMarks::new(&diffs.total, &diffs.unstaged, diffs.untracked).marks
        };
        use Kind::*;
        use Stage::*;
        assert_eq!(
            run(&file),
            Some(Diffs {
                total: String::new(),
                unstaged: String::new(),
                untracked: false
            }),
            "no changes"
        );
        std::fs::write(&file, "a\nb\nc\nD\n").unwrap();
        assert_eq!(marks(&file), [(4, m(Unstaged, Modified))], "unstaged only");
        assert_eq!(marks(&dir.join("n[o]te.md")), [], "the pattern's own file");
        std::fs::write(&file, "a\nB\nc\nd\n").unwrap();
        assert!(sh(&["add", "note.md"]));
        assert_eq!(marks(&file), [(2, m(Staged, Modified))], "staged only");
        std::fs::write(&file, "a\nB\nc\nD\ne\n").unwrap();
        let diffs = run(&file).expect("in a repo");
        let lm = LineMarks::new(&diffs.total, &diffs.unstaged, diffs.untracked);
        assert_eq!(
            lm.marks,
            [
                (2, m(Staged, Modified)),
                (4, m(Unstaged, Modified)),
                (5, m(Unstaged, Added))
            ]
        );
        std::fs::remove_dir_all(&dir).unwrap();
        assert_eq!(run(Path::new("/")), None, "not a repository");
    }

    /// A real repository: a commit shown by its hash, whatever git's config says, and its change
    /// moved onto the working tree.
    #[test]
    fn a_commit_in_a_real_repo() {
        let dir = std::env::temp_dir().join(format!("ada-git-show-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("sub")).unwrap();
        let sh = |args: &[&str]| {
            let out = Command::new("git")
                .arg("-C")
                .arg(&dir)
                .args(["-c", "user.name=t", "-c", "user.email=t@t"])
                .args(["-c", "commit.gpgsign=false"])
                .args(args)
                .output();
            (out.ok().filter(|o| o.status.success()))
                .map(|o| String::from_utf8(o.stdout).unwrap().trim().to_owned())
        };
        if sh(&["init", "-q"]).is_none() {
            return; // no git here
        }
        let file = dir.join("sub/note.md");
        let commit = |text: &str| {
            std::fs::write(&file, text).unwrap();
            sh(&["add", "."]).unwrap();
            sh(&["commit", "-q", "-m", "change"]).unwrap();
            sh(&["rev-parse", "HEAD"]).unwrap()
        };
        commit("a\nb\nc\nd\n");
        let hash = commit("a\nB\nc\nd\ne\n");
        for (key, value) in [
            ("diff.relative", "true"),
            ("format.pretty", "oneline"),
            ("color.ui", "always"),
            ("diff.external", "false"),
        ] {
            sh(&["config", key, value]).unwrap();
        }
        let shown = show(Some(&file), &hash[..8]).unwrap();
        assert!(shown.starts_with(&format!("commit {hash}\n")), "{shown}");
        assert!(
            shown.contains("\ndiff --git a/sub/note.md b/sub/note.md\n"),
            "{shown}"
        );
        assert!(may_have_commits(Some(&file)));
        let top = top(Some(&file), &hash[..8]).unwrap();
        // both resolved: on Windows git writes `C:/…`, and `canonicalize` `\\?\C:\…`
        assert_eq!(
            fs::canonicalize(top).unwrap(),
            fs::canonicalize(&dir).unwrap()
        );

        assert_eq!(since(&file, &hash).as_deref(), Some(""));
        std::fs::write(&file, "new\na\nB\nc\nd\nE\n").unwrap();
        let moved = Moved::new(&since(&file, &hash).unwrap());
        assert_eq!((moved.line(2), moved.line(5)), (Ok(3), Err(6)));

        let blob = sh(&["rev-parse", "HEAD:sub/note.md"]).unwrap();
        assert_eq!(
            show(Some(&file), &blob),
            Err(format!("{blob} is a blob, not a commit"))
        );
        let none = "0123456789abcdef0123456789abcdef01234567";
        assert_eq!(
            show(Some(&file), none),
            Err(format!("the repository has no commit {none}"))
        );
        assert_eq!(since(&file, none), None);
        assert_eq!(since(&file, "--output=x"), None);
        assert_eq!(super::top(Some(&file), none), None);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
