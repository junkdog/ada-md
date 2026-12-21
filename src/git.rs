//! The git gutter (ADR-06, architecture §8). Two diffs whose `+` side is the working tree, so
//! their line numbers agree: `git diff HEAD` (every change) and `git diff` (the unstaged ones).
//! A line marked by the unstaged diff is unstaged; one only the total diff marks is staged.
//!
//! [`run`] reads the outside world and runs in the effect runner; its raw diff text is the
//! recorded payload (ADR-19). Turning it into [`LineMarks`] is pure and happens in `update`.

use std::env;
use std::ffi::OsStr;
use std::fs;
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

/// `@@ -a,b +c,d @@`: `b` old lines at `a` became `d` new lines at `c`. A missing count is 1.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Hunk {
    old: u32,
    new_start: u32,
    new: u32,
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
        |((_, old), (new_start, new))| Hunk {
            old,
            new_start,
            new,
        },
    )
}

/// The working-tree lines a `-U0` diff marks, by line, unsorted.
fn diff_marks(diff: &str) -> Vec<(u32, Kind)> {
    let mut out = Vec::new();
    for line in diff.lines().filter(|l| l.starts_with("@@ ")) {
        let Some(h) = hunk_header().parse(line).result else {
            continue;
        };
        let lines = |from: u32, n: u32| (from..from.saturating_add(n)).map(move |l| (l, from));
        if h.old == 0 {
            out.extend(lines(h.new_start, h.new).map(|(l, _)| (l, Kind::Added)));
        } else if h.new == 0 {
            // deleted after line `new_start`; before the first line when that is 0
            out.push((h.new_start.max(1), Kind::Deleted));
        } else {
            let modified = h.old.min(h.new);
            out.extend(lines(h.new_start, modified).map(|(l, _)| (l, Kind::Modified)));
            let extra = h.new - modified;
            out.extend(
                lines(h.new_start.saturating_add(modified), extra).map(|(l, _)| (l, Kind::Added)),
            );
        }
    }
    out
}

/// Which source lines changed, and how.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct LineMarks {
    /// One mark per line, sorted by line.
    marks: Vec<(u32, Mark)>,
    /// The file isn't tracked: every line is new.
    untracked: bool,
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
        // the strongest mark of each line: unstaged wins, as the newest edit
        marks.sort_unstable_by_key(|&(line, mark)| (line, std::cmp::Reverse(mark)));
        marks.dedup_by_key(|&mut (line, _)| line);
        Self { marks, untracked }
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
        if self.untracked {
            return self.strongest(src);
        }
        // This row owns the deletions after its first line, up to the next row's first line.
        let next = rows.find(|s| !s.is_none()).map_or(u32::MAX, |s| s.start);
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

    /// The rows where a run of changed rows starts, in order.
    pub fn change_starts(&self, layout: &Layout) -> Vec<u32> {
        let mut starts = Vec::new();
        let mut prev = None;
        for r in 0..layout.row_count() {
            let mark = self.row_mark(layout, r);
            if mark.is_some() && mark != prev {
                starts.push(r);
            }
            prev = mark;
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

fn git(dir: &Path, args: &[&OsStr]) -> Option<String> {
    let out = Command::new(git_program())
        .arg("-C")
        .arg(dir)
        .args(args)
        .env("GIT_OPTIONAL_LOCKS", "0")
        // the file's name is a path, never a pattern: `*` or a leading `:` match only themselves
        .env("GIT_LITERAL_PATHSPECS", "1")
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .ok()?;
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

/// The diffs for `path`. One `git status` says which of them can show anything, and only those
/// run, two at once when both do; outside every repository nothing runs (INIT-011). `None`
/// outside a work tree, and for a file git ignores: git shows nothing for one, so neither does
/// the gutter (an ignored note isn't a new one).
pub fn run(path: &Path) -> Option<Diffs> {
    let dir = match path.parent() {
        Some(p) if !p.as_os_str().is_empty() => p,
        _ => Path::new("."),
    };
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
    let diff = [
        os("diff"),
        os("--no-color"),
        os("--no-ext-diff"),
        os("--no-textconv"),
        os("-U0"),
    ];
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
                old: 3,
                new_start: 12,
                new: 0
            })
        );
        assert_eq!(
            h("@@ -5 +7 @@"),
            Some(Hunk {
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
        // a name git would read as a pattern matches only itself
        std::fs::write(dir.join("n*.md"), "x\n").unwrap();
        assert!(sh(&["add", "--", "note.md", ":(literal)n*.md"]));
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
        assert_eq!(marks(&dir.join("n*.md")), [], "the pattern's own file");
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
}
