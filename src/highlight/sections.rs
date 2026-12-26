//! A diff read from the file its lines are in, not from its first line (HL-026): a `diff --git` line
//! starts all over but for a few things carried past it ([`Carried`]), which a pass that lexes nothing
//! finds ([`Diff::skim`]). The viewer lexes what the screen shows from the file's section it's in
//! ([`Sections`]), so a big diff's end has its colors with the frame that shows it; a print lexes its
//! pieces on the threads that paint them ([`DiffPieces`]).

use std::collections::VecDeque;
use std::sync::{Arc, Mutex, OnceLock, PoisonError};

use super::diff::{self, Carried, Diff, LOOKS, SECTION};
use super::{CodeSpans, LineRuns, Lines, Run, SyntaxTheme};
use crate::layout::block_needs_expanding;
use crate::text::Text;

/// The bytes from one kept [`Start`] to the next at least: small files next to each other are one
/// part, as a screen shows several.
const SHORTEST: usize = if cfg!(test) { 100 } else { 4 << 10 };

/// The bytes of a file's section lexed as they're shown: the end of a longer one's would take a frame
/// too long to come to, ~10 ms a megabyte. The lines past them are the worker's to highlight, with the
/// whole diff, once one is on screen: a data file's, a binary patch's, in one section of a thousand.
const LONGEST: usize = if cfg!(test) { 3000 } else { 1 << 20 };

/// The parts kept, those shown last: a screen of short lines has a few.
const PARTS: usize = if cfg!(test) { 2 } else { 8 };

/// The lines lexed at a time at least, past the one asked for: a screen is asked for a line at a time.
const AHEAD: usize = if cfg!(test) { 3 } else { 64 };

/// The lines skimmed at a time.
const SKIMMED: usize = if cfg!(test) { 5 } else { 1024 };

/// A line the diff is read from.
#[derive(Clone, Copy, Debug)]
struct Start {
    line: u32,
    at: usize,
    /// `None` for the diff's first line.
    carried: Option<Carried>,
    /// How many lines from it on aren't far ([`Sections::is_far`]), once one was asked for.
    near: Option<u32>,
}

/// A whole diff's lines, each part of it lexed from its [`Start`] as far as it's shown.
pub(super) struct Sections {
    text: Text,
    /// Those found so far, in order, the diff's first line first.
    starts: Vec<Start>,
    /// Finds them: it has read the lines before `line`, which starts at byte `next`, `None` at the
    /// diff's end.
    skim: Diff,
    line: u32,
    next: Option<usize>,
    /// The parts lexed last, the last shown at the back.
    parts: VecDeque<Part>,
    buf: String,
    /// A [`SECTION`] line at most [`LONGEST`] bytes before the diff's end, with none further than that
    /// from the one before it; `None` when there is a longer part, whose last lines are
    /// [far](Self::is_far).
    reached: Option<usize>,
}

/// The lines from a [`Start`] on, lexed as far as they were shown.
struct Part {
    line: u32,
    /// Has read the lines `runs` holds; those after them start at byte `next`.
    diff: Diff,
    runs: LineRuns,
    next: usize,
    /// Whether it has a control character ([`block_needs_expanding`]).
    expand: bool,
}

/// The bytes of `text`'s lines: without the newline that ends the last.
fn lines_of(text: &str) -> &str {
    Lines::new(text).0.unwrap_or_default()
}

/// [`Sections::reached`] of `text`, looked for from the one at `from` on, or from the diff's start.
fn reach(text: &str, mut from: usize) -> Option<usize> {
    let b = text.as_bytes();
    let start = memchr::memmem::FinderRev::new(b"\ndiff --");
    while b.len() - from > LONGEST {
        // the last one within reach, found from its end: a few KB are looked through of a megabyte
        from += start.rfind(&b[from..from + LONGEST])? + 1;
    }
    Some(from)
}

impl Sections {
    /// The parts of `text`, a diff.
    pub(super) fn of(text: &Text, theme: &SyntaxTheme) -> Self {
        Self {
            text: text.clone(),
            starts: vec![Start {
                line: 0,
                at: 0,
                carried: None,
                near: None,
            }],
            skim: Diff::new(theme, Vec::new()),
            line: 0,
            next: (!lines_of(text).is_empty()).then_some(0),
            parts: VecDeque::new(),
            buf: String::new(),
            reached: reach(text, 0),
        }
    }

    /// The diff grew by whole lines to `text`: what was read of its last lines, where the ones after
    /// them may tell, is read again. False when a part is longer than [`LONGEST`]: the worker, which
    /// goes on from the last lines it read, would read the whole for each growth, asked by this.
    pub(super) fn grow(&mut self, text: &Text, theme: &SyntaxTheme) -> bool {
        self.reached = self.reached.and_then(|from| reach(text, from));
        if self.reached.is_none() {
            return false;
        }
        // no line before this byte is read by one that wasn't there
        let had = lines_of(&self.text).as_bytes();
        let last = memchr::memrchr_iter(b'\n', had).nth(LOOKS);
        let told = |at: usize| last.is_some_and(|i| at <= i + 1);
        let expand = text
            .get(self.text.len()..)
            .is_none_or(block_needs_expanding);
        self.text = text.clone();
        if !self.next.is_some_and(told) {
            let known = self.starts.partition_point(|s| told(s.at)).max(1);
            self.starts.truncate(known);
            let last = self.starts[known - 1];
            self.skim.restart(last.carried, theme);
            (self.line, self.next) = (last.line, Some(last.at));
        }
        self.parts.retain(|p| told(p.next));
        for part in &mut self.parts {
            part.expand |= expand;
        }
        true
    }

    /// The start of the part line `n` is in, the next one's found too, unless it's the last.
    fn part_of(&mut self, n: u32, theme: &SyntaxTheme) -> usize {
        while self.starts.last().is_some_and(|s| s.line <= n) && self.skim(theme) {}
        self.starts.partition_point(|s| s.line <= n) - 1
    }

    /// Whether any line is [far](Self::is_far).
    pub(super) fn has_far(&self) -> bool {
        self.reached.is_none()
    }

    /// Whether line `n` is more than [`LONGEST`] bytes into its part.
    pub(super) fn is_far(&mut self, n: u32, theme: &SyntaxTheme) -> bool {
        if !self.has_far() {
            return false;
        }
        let i = self.part_of(n, theme);
        let start = self.starts[i];
        let near = start.near.unwrap_or_else(|| {
            let b = lines_of(&self.text).as_bytes();
            let end = self.starts.get(i + 1).map_or(b.len(), |e| e.at);
            match b[start.at..end].get(..LONGEST) {
                Some(near) => memchr::memchr_iter(b'\n', near).count() as u32,
                None => u32::MAX,
            }
        });
        self.starts[i].near = Some(near);
        n - start.line >= near
    }

    /// Line `n`'s runs onto the end of `out`, as [`super::highlight`] has them for the whole diff;
    /// none past its last. For one that isn't [far](Self::is_far).
    pub(super) fn line(&mut self, n: u32, theme: &SyntaxTheme, out: &mut Vec<Run>) {
        // the part it's in ends at the next one's start, or at the diff's end
        let i = self.part_of(n, theme);
        let (start, end) = (self.starts[i], self.starts.get(i + 1).copied());
        let text = lines_of(&self.text);
        let text = &text[..end.map_or(text.len(), |e| e.at)];
        let part = match self.parts.iter().position(|p| p.line == start.line) {
            Some(i) => self.parts.remove(i),
            None => None,
        };
        let mut part = part.unwrap_or_else(|| {
            let old = (self.parts.len() >= PARTS).then(|| self.parts.pop_front());
            let mut diff = match old.flatten() {
                Some(old) => old.diff,
                None => Diff::new(theme, Vec::new()),
            };
            diff.restart(start.carried, theme);
            Part {
                line: start.line,
                diff,
                runs: LineRuns::default(),
                next: start.at,
                expand: block_needs_expanding(&text[start.at..]),
            }
        });
        let at = (n - start.line) as usize;
        if at >= part.runs.len() && part.next < text.len() {
            let left = end.map_or(usize::MAX, |e| (e.line - start.line) as usize);
            let max = (at + 1 + AHEAD).min(left) - part.runs.len();
            // the lines past them too, which the last ones are read by
            let rest = &lines_of(&self.text)[part.next..];
            let last = memchr::memchr_iter(b'\n', rest.as_bytes()).nth(max - 1);
            let (lines, after) = last.map_or((rest, ""), |i| (&rest[..i], &rest[i + 1..]));
            let buf = (&mut self.buf, part.expand);
            let diff = &mut part.diff;
            diff.lines(lines, usize::MAX, buf, &[after], theme, &mut part.runs);
            part.next = last.map_or(text.len(), |i| part.next + i + 1);
            part.runs.seal();
            part.diff.keep();
        }
        let mut unpacked = Vec::new();
        out.extend_from_slice(part.runs.line(at, &mut unpacked).unwrap_or_default());
        self.parts.push_back(part);
    }

    /// Look for starts in the next [`SKIMMED`] lines: false at the diff's end.
    fn skim(&mut self, theme: &SyntaxTheme) -> bool {
        let Some(from) = self.next else {
            return false;
        };
        let (starts, line) = (&mut self.starts, self.line);
        let text = &lines_of(&self.text)[from..];
        let next = self
            .skim
            .skim(text, SKIMMED, &[], theme, &mut |n, at, carried| {
                let last = starts.last().map_or(0, |s| s.at);
                if from + at >= last + SHORTEST {
                    starts.push(Start {
                        line: line + n as u32,
                        at: from + at,
                        carried: Some(carried),
                        near: None,
                    });
                }
            });
        self.next = next.map(|p| from + p);
        self.line += SKIMMED as u32;
        true
    }
}

/// A streamed print's diff, cut into pieces each highlighted on the thread that paints it: one that
/// starts at a file's `diff --git` line by itself, any other once the one before it is.
pub struct DiffPieces<'a> {
    /// Has read the pieces so far.
    skim: Diff,
    /// What the next piece is read from.
    from: From,
    theme: &'a SyntaxTheme,
}

/// What a piece of a diff is read from.
enum From {
    /// Its own first line, the diff's (`None`) or a section's.
    Start(Option<Carried>),
    /// The lines before it, as the piece before it was read.
    Before(Arc<Handed>),
}

/// What read a piece, once it's done; none when its thread panicked.
type Handed = OnceLock<Mutex<Option<Box<Diff>>>>;

/// Hands what read a piece to the one after it, which goes on with its last file, or nothing when it's
/// dropped before.
struct Next(Arc<Handed>);

impl Next {
    fn hand(&self, diff: Option<Box<Diff>>) {
        let _ = self.0.set(Mutex::new(diff));
    }
}

impl Drop for Next {
    fn drop(&mut self) {
        self.hand(None);
    }
}

/// How a piece of a diff is highlighted ([`DiffPieces::next`]).
pub struct DiffPiece {
    from: From,
    /// The piece that waits for this one.
    to: Option<Next>,
    /// The lines after it, as many as its last ones are read by.
    ahead: String,
}

impl<'a> DiffPieces<'a> {
    pub fn new(theme: &'a SyntaxTheme) -> Self {
        Self {
            skim: Diff::new(theme, Vec::new()),
            from: From::Start(None),
            theme,
        }
    }

    /// Where a piece of `text`, whole lines, is best cut: after the newline before its last section,
    /// `None` when it has none past its first line.
    pub fn cut(text: &[u8]) -> Option<usize> {
        memchr::memmem::rfind(text, b"\ndiff --").filter(|&i| i > 0)
    }

    /// How the next piece, `text`, is highlighted. `ahead` is the text after it, as
    /// [`Carrier::highlight`](super::Carrier::highlight) has it, none at the diff's end.
    pub fn next(&mut self, text: &str, ahead: &[&str]) -> DiffPiece {
        if let Some(text) = Lines::new(text).0 {
            let skim = &mut self.skim;
            skim.skim(text, usize::MAX, ahead, self.theme, &mut |_, _, _| ());
        }
        let (from, to, ahead) = match ahead.iter().find(|a| !a.is_empty()) {
            None => (From::Start(None), None, String::new()),
            // nothing before a section's line is read by it
            Some(a) if a.starts_with(SECTION) => {
                let carried = self.skim.carried();
                (From::Start(Some(carried)), None, String::new())
            }
            Some(_) => {
                let handed = Arc::<Handed>::default();
                let to = Next(Arc::clone(&handed));
                (From::Before(handed), Some(to), first_lines(ahead))
            }
        };
        DiffPiece {
            from: std::mem::replace(&mut self.from, from),
            to,
            ahead,
        }
    }
}

/// The first lines of `pieces`, whole lines each but the last, as many as a line before them is read
/// by.
fn first_lines(pieces: &[&str]) -> String {
    let (mut out, mut lines) = (String::new(), 0);
    for line in pieces.iter().flat_map(|p| p.split_inclusive('\n')) {
        out.push_str(line);
        lines += 1;
        if diff::enough_ahead(lines, out.len()) {
            break;
        }
    }
    out
}

impl DiffPiece {
    /// The highlighting of `text`, the piece's, keyed `key`: waits for the piece before it when it
    /// starts in the middle of a file's section. That one is being read by then, or waits itself:
    /// pieces are taken in order.
    pub fn highlight(self, key: u64, text: &str, theme: &SyntaxTheme) -> CodeSpans {
        let mut diff = match self.from {
            From::Start(carried) => {
                let mut diff = Box::new(Diff::new(theme, Vec::new()));
                diff.restart(carried, theme);
                diff
            }
            From::Before(before) => {
                let handed = before.wait().lock();
                match handed.unwrap_or_else(PoisonError::into_inner).take() {
                    Some(diff) => diff,
                    // the thread that read it panicked, and the print ends there
                    None => return CodeSpans::plain(key, theme.id),
                }
            }
        };
        let mut lines = LineRuns::default();
        if let Some(text) = Lines::new(text).0 {
            let buf = (&mut String::new(), block_needs_expanding(text));
            diff.lines(text, usize::MAX, buf, &[&self.ahead], theme, &mut lines);
        }
        diff.keep();
        if let Some(to) = &self.to {
            to.hand(Some(diff));
        }
        CodeSpans {
            key,
            rules: theme.id,
            lines: lines.done(),
            ..CodeSpans::default()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::highlight::highlight;
    use crate::theme::Theme;

    /// `git log -p` with all that a section leaves the next: headers in the C family's language, an
    /// assembly file's architecture, a mail's signature; files of one hunk and of many, short ones,
    /// change blocks up to a section's end, tabs, CRLF, control characters, a hunk that counts wrong.
    fn log() -> String {
        let mut s = String::from("a line first\n");
        for i in 0..24 {
            let commit = format!("{:040x}", i * 7919 + 1);
            match i {
                16 | 20 => {
                    s += &format!("From {commit} Mon Sep 17 00:00:00 2001\nSubject: x\n\ntext\n");
                }
                _ => {
                    s += &format!(
                        "commit {commit}\nAuthor: A <a@b.c>\n\n    diff --git subject\n\n"
                    );
                }
            }
            let path = [
                "a.cpp", "a.h", "b.rs", "x.s", "y.S", "c.c", "c.h", "n.txt", "run", "m.inc", "p.py",
            ][i % 11];
            s += &format!("diff --git a/{path} b/{path}\nindex 1..2 100644\n");
            if i % 9 == 4 {
                s += "old mode 100644\nnew mode 100755\n";
                continue;
            }
            s += &format!("--- a/{path}\n+++ b/{path}\n");
            for h in 0..i % 4 + 1 {
                let more = if i == 12 { 30 } else { h };
                s += &format!("@@ -{0},{1} +{0},{1} @@ int f()\n", h * 40 + 1, more + 4);
                s += "-class A { /* open\n+\tclass B { /* \"a\"\r\n mov r0, #1 ; x\n";
                for l in 0..more {
                    s += &format!(" def f{l}(self): return \"{h}\" // é\n");
                }
                s += "-    std::string a = \"b\";\u{1b}\n+    std::string  c = 'd';  \n */ ret\n";
                if i == 13 {
                    s += "-- item\n";
                }
            }
            if i % 5 == 3 {
                s += "-- \n2.43.0\n\n";
            }
        }
        s
    }

    /// A word diff, one of whose later hunks only the ones before it tell.
    fn words() -> String {
        let mut s = String::new();
        for i in 0..8 {
            s += &format!("diff --git a/w{i}.rs b/w{i}.rs\n--- a/w{i}.rs\n+++ b/w{i}.rs\n");
            s += "@@ -1,3 +1,3 @@\n";
            s += match i % 3 {
                0 => "fn a() {\nlet x = [-1-]{+2+};\n}\n",
                1 => "- item [-one-]{+two+}\n  text\n+ more\n",
                _ => " let y = {+a+};\n let z;\n }\n",
            };
        }
        s
    }

    fn theme() -> SyntaxTheme {
        SyntaxTheme::new(&Theme::builtin().syntax)
    }

    /// `text`'s lines by `sections` are the whole diff's.
    fn same(
        sections: &mut Sections,
        text: &str,
        order: impl Iterator<Item = u32>,
        st: &SyntaxTheme,
    ) {
        let whole = highlight(1, "Diff", text, st);
        for n in order {
            let mut runs = Vec::new();
            sections.line(n, st, &mut runs);
            let want = whole.runs(n).unwrap_or_default();
            assert_eq!(runs, want, "line {n}: {:?}", text.lines().nth(n as usize));
        }
    }

    #[test]
    fn sections_read_as_the_whole_diff() {
        let st = theme();
        for text in [log(), words(), log() + &words() + &log(), words() + &log()] {
            let shared: Text = text.as_str().into();
            let lines = text.lines().count() as u32;
            let fresh = || Sections::of(&shared, &st);
            let mut sections = fresh();
            assert!(!sections.has_far());
            same(&mut sections, &text, 0..lines + 2, &st);
            assert!(sections.starts.len() > 3, "{:?}", sections.starts);
            assert!(sections.parts.len() <= PARTS);
            // from the end, and here and there
            same(&mut fresh(), &text, (0..lines).rev(), &st);
            let jumps = (0..lines).map(|n| (n * 37) % lines);
            same(&mut fresh(), &text, jumps, &st);
        }
        let mut none = Sections::of(&"".into(), &st);
        same(&mut none, "", 0..2, &st);
    }

    /// An assembly file whose hunk doesn't say its architecture has the one's before it.
    #[test]
    fn an_assembly_file_reads_as_the_one_before() {
        let st = theme();
        let file = |name: &str, line: &str| {
            let head = format!("diff --git a/{name} b/{name}\n--- a/{name}\n+++ b/{name}\n");
            format!("{head}@@ -1 +1,2 @@\n {line}\n+{line}\n")
        };
        // x86's by its registers, then ARM's by its name, where `#` starts no comment
        let x86 = file("entry_64.S", "    movq %rsp, %rbp");
        let silent = file("ret.S", "    ret # done");
        let text = x86.clone() + &silent;
        let whole = highlight(1, "Diff", &text, &st);
        let alone = highlight(1, "Diff", &silent, &st);
        let before = x86.lines().count() as u32;
        assert!((0..alone.line_count()).any(|n| alone.runs(n) != whole.runs(before + n)));
        let mut sections = Sections::of(&text.as_str().into(), &st);
        same(&mut sections, &text, (0..whole.line_count()).rev(), &st);
        assert_eq!(sections.starts.len(), 2);
    }

    /// A diff that grows, by batches cut at any line, reads as the whole one does each time.
    #[test]
    fn sections_grow() {
        let st = theme();
        let text = log() + &words();
        let ends: Vec<usize> = memchr::memchr_iter(b'\n', text.as_bytes()).collect();
        for step in [1, 7, 90] {
            // a line at a time takes the whole diff's highlighting for each: only its first ones
            let ends = match step {
                1 => &ends[..ends.len().min(if cfg!(miri) { 20 } else { 150 })],
                _ => &ends[..],
            };
            let mut sections: Option<Sections> = None;
            for &end in ends.iter().step_by(step) {
                let now: Text = text[..=end].into();
                let sections = match &mut sections {
                    Some(s) => {
                        assert!(s.grow(&now, &st));
                        s
                    }
                    none => none.insert(Sections::of(&now, &st)),
                };
                let lines = now.lines().count() as u32;
                let shown = (lines.saturating_sub(80)..lines).chain(0..lines.min(5));
                same(sections, &now, shown, &st);
            }
        }
    }

    /// Lines past [`LONGEST`] bytes of a file's section are far, and none else are.
    #[test]
    fn the_end_of_a_long_section_is_far() {
        let st = theme();
        let long = format!(
            "diff --git a/x.rs b/x.rs\n--- a/x.rs\n+++ b/x.rs\n@@ -0,0 +1,900 @@\n{}",
            "+let a = 1;\n".repeat(2 * LONGEST / 12)
        );
        for (before, after) in [("", ""), ("", &*log()), (&*log(), ""), (&*log(), &*log())] {
            let text = format!("{before}{long}{after}");
            let mut sections = Sections::of(&text.as_str().into(), &st);
            assert!(sections.has_far());
            let (from, lines) = (before.lines().count(), text.lines().count());
            // a commit's header after its last line is its part's too
            let header = after.lines().take_while(|l| !l.starts_with(SECTION));
            let part = from..from + long.lines().count() + header.count();
            let whole = highlight(1, "Diff", &text, &st);
            let mut far = 0;
            for n in (0..lines).rev() {
                if sections.is_far(n as u32, &st) {
                    far += 1;
                    assert!(part.contains(&n), "line {n}");
                } else {
                    let mut runs = Vec::new();
                    sections.line(n as u32, &st, &mut runs);
                    assert_eq!(runs, whole.runs(n as u32).unwrap_or_default(), "line {n}");
                }
            }
            // those after the first `LONGEST` bytes, of it or of the few files it's one part with
            let past = (long.len() - LONGEST) / 12;
            assert!((past..=past + SHORTEST).contains(&far), "{far} of {past}");
        }
        let short = log();
        let mut sections = Sections::of(&short.as_str().into(), &st);
        assert!(!sections.grow(&(short + &long).as_str().into(), &st));
    }
}
