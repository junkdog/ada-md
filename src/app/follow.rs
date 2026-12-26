//! Following a growing input (FEAT-027, ADR-49): a pipe that hasn't ended shows its lines as
//! they arrive, and a file of text or code takes the lines read past its end in place, laid out
//! after its rows and highlighted on from where its lexer stopped (a log's, JSON's and a diff's lines
//! as they're painted, HL-014, HL-026), so an update costs what it adds. A pipe typed by its text is
//! typed again as it grows, only where its type can change
//! ([`Typing::grows`](crate::filetype::Typing::grows), PGR-013). Markdown, a file whose type its
//! name doesn't tell, and a pipe whose lines change its type are read again whole. So is a file
//! that no longer holds what was read of it: cut short, replaced, or written in place (RLD-010).

use std::path::Path;
use std::time::{Duration, Instant};

use super::{Cmd, Document, Growth, Msg, State};
use crate::doc::BlockKind;
use crate::filetype::FileType;
use crate::source::Source;
use crate::text::{Tail, Text};

/// Text this long or longer keeps the type it was read as, as stdin's first frame types it
/// (PGR-008); shorter text read without a type of its name's or `-l`'s is typed again as it
/// grows, so that a pipe's first lines don't decide its type alone: a pipe's by its
/// [`Typing`](crate::filetype::Typing), a file's whole.
pub(super) const TYPED: usize = 1 << 20;

/// How many of the last bytes read of a followed file are looked at again when it grows, to tell
/// one written in place from one appended to (RLD-010). An edit further up in a longer file is
/// missed until the file is written to without growing, which compares it whole.
pub(crate) const COMPARED: u64 = 4 << 20;

/// How many are at a growth within [`COMPARE_EVERY`] of the last look at [`COMPARED`]: those took
/// ~0.8 ms of CPU, several times what a few lines more of a busy log do.
const COMPARED_BETWEEN: u64 = 64 << 10;

const COMPARE_EVERY: Duration = Duration::from_secs(1);

/// When [`COMPARED`] bytes of a followed file were last looked at.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Compared(Option<Instant>);

impl Compared {
    /// How many bytes to look at now that the file grew.
    pub(crate) fn next(&mut self) -> u64 {
        if self.0.is_some_and(|at| at.elapsed() < COMPARE_EVERY) {
            return COMPARED_BETWEEN;
        }
        self.0 = Some(Instant::now());
        COMPARED
    }
}

impl Document {
    /// Whether lines read past its end are appended in place ([`Document::append`]), rather
    /// than the whole read again: one whole file's block, of a type that won't change, or a
    /// pipe's, typed again as it grows ([`State::appended`]).
    pub(super) fn grows(&self, forced: Option<FileType>) -> bool {
        let typed = forced.is_some()
            || self.shed
            || self.typing.is_some()
            || FileType::by_path(self.source.as_path()).is_some()
            || self.text.len() >= TYPED;
        let block = match self.doc.blocks.first().map(|b| &b.kind) {
            Some(BlockKind::Code(code)) => code.whole_file && code.diagram.is_none(),
            _ => false,
        };
        typed
            && block
            // what its file grows by isn't what the view does
            && !self.is_view()
            && self.doc.blocks.len() == 1
            && matches!(self.filetype, FileType::Text { .. })
            && self.text.ends_with('\n')
    }

    /// Hold a pipe that [grows](Document::grows) as it shows, once its type no longer changes, and
    /// have its reader do the same from here on (PGR-015): a 49 MB colored diff was held twice over,
    /// as read and without its escapes. Not one that shows by them: text in its own colors, and a man
    /// page, whose struck-over characters go another way than escapes do.
    fn shed_escapes(&mut self, forced: Option<FileType>) -> Option<Shed> {
        let typed = forced.is_some() || self.text.len() >= TYPED;
        let shows = !matches!(self.filetype, FileType::ANSI | FileType::MANPAGE);
        if self.shed || !typed || !shows {
            return None;
        }
        let Some(BlockKind::Code(code)) = self.doc.blocks.first().map(|b| &b.kind) else {
            return None;
        };
        let of = self.text.len();
        self.text = code.text.clone();
        (self.shed, self.typing) = (true, None);
        let text = self.text.clone();
        Some(Shed { of, text })
    }
}

/// The text of a pipe without its escapes, in place of the `of` bytes read of it: what its reader
/// goes on from ([`Cmd::TakeStdin`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Shed {
    pub(super) of: usize,
    pub text: Text,
}

impl Msg {
    /// Messages after which a view following the input stays on its end: what the input, the
    /// terminal and the workers bring. After any other, a view moved off the end stops
    /// following.
    pub(super) fn keeps_following(&self) -> bool {
        self.is_world()
            || matches!(
                self,
                Msg::Highlighted { .. }
                    | Msg::ImageReady { .. }
                    | Msg::Init { .. }
                    | Msg::Graphics { .. }
                    | Msg::Resize { .. }
            )
    }
}

impl State {
    /// After a message: a view that follows the input stays on its end when the message came
    /// from outside (`comes`), and stops following when the user moved it off. Lines counted
    /// below go once the end is on screen. The picker's labels hold it still (ACT-002).
    pub(super) fn keep_following(&mut self, comes: bool) {
        if self.doc.is_none() || self.picker.is_some() {
            return;
        }
        let end = self.max_scroll();
        if self.following {
            match comes {
                true => self.scroll = end,
                false => self.following = self.scroll >= end,
            }
        }
        if self.scroll >= end {
            self.below = 0;
        }
    }

    /// Whether the document on screen can still grow: stdin before it ends, or the file
    /// followed.
    pub(super) fn live(&self) -> bool {
        self.doc
            .as_ref()
            .is_some_and(|d| match d.source.is_stdin() {
                true => !self.stdin_ended,
                false => self.follows(d),
            })
    }

    /// Whether `doc` is the file `-f` or `F` follows.
    pub(super) fn follows(&self, doc: &Document) -> bool {
        doc.source
            .file()
            .is_some_and(|f| self.follow_file.as_deref() == Some(f))
    }

    /// `F`: the bottom, following the input from there; a file is followed from now on, read
    /// on as it grows. Again, stop following.
    pub(super) fn tail(&mut self) -> Vec<Cmd> {
        self.status = None;
        let Some(doc) = &self.doc else {
            return Vec::new();
        };
        if self.following {
            self.following = false;
            self.status = Some("stopped following".into());
            return Vec::new();
        }
        let mut cmds = Vec::new();
        if let Some(file) = doc.source.file()
            && !self.follows(doc)
        {
            self.follow_file = Some(file.to_path_buf());
            cmds.extend(self.watch_cmd());
        }
        if doc.source.is_stdin() && self.stdin_ended {
            self.status = Some("stdin has ended".into());
        }
        self.following = true;
        self.scroll = self.max_scroll();
        cmds.extend(self.visible_jobs());
        cmds
    }

    /// The followed file changed on disk: read on from its end when its document grows in
    /// place, else read it again whole. `None` for any other file.
    pub(super) fn followed_changed(&mut self, path: &Path) -> Option<Vec<Cmd>> {
        let doc = self
            .doc
            .as_ref()
            .filter(|d| d.source.file() == Some(path) && self.follows(d))?;
        if self.nav.is_some() {
            return Some(Vec::new());
        }
        if doc.grows(self.config.forced_type(&doc.source)) {
            return Some(vec![Cmd::ReadOn {
                path: path.to_owned(),
                text: doc.text.clone(),
            }]);
        }
        Some(self.read_whole())
    }

    /// Stdin has more to read, or has `ended` (PGR-008): the document on screen takes the lines
    /// read since, in place when it grows, else is read again with them, keeping its place, as
    /// `r` reads a file. Elsewhere, stdin's document is read with all that came when it's next
    /// shown.
    pub(super) fn stdin_grew(&mut self, ended: bool) -> Vec<Cmd> {
        if ended && self.status.as_deref() == Some(super::READING) {
            self.status = None;
        }
        self.stdin_ended |= ended;
        if self.nav.is_some() {
            self.stdin_waits = true;
            return Vec::new();
        }
        let Some(doc) = self.doc.as_mut().filter(|d| d.source.is_stdin()) else {
            return Vec::new();
        };
        let forced = self.config.forced_type(&doc.source);
        if doc.grows(forced) {
            let shed = doc.shed_escapes(forced);
            return vec![Cmd::TakeStdin { shed }];
        }
        self.read_whole()
    }

    /// A load is in, or failed: stdin on screen takes what it grew by meanwhile, which nothing else
    /// tells of until that is taken.
    pub(super) fn stdin_waited(&mut self) -> Vec<Cmd> {
        let shown = self.doc.as_ref().is_some_and(|d| d.source.is_stdin());
        if self.nav.is_some() || !shown || !std::mem::take(&mut self.stdin_waits) {
            return Vec::new();
        }
        self.stdin_grew(false)
    }

    /// `more`, whole lines of `source` read past the `from` bytes before them: appended to the
    /// document on screen when it is `source`'s and grows, else that document is read again. A
    /// document that isn't on screen reads them when it's next shown.
    pub(super) fn appended(&mut self, source: &Source, from: u64, tail: &Tail) -> Vec<Cmd> {
        let mut more = tail.more();
        if self.nav.is_some() {
            self.stdin_waits |= source.is_stdin();
            return Vec::new();
        }
        let glyphs = &self.theme.glyphs;
        let Some(doc) = self.doc.as_mut().filter(|d| d.source == *source) else {
            return Vec::new();
        };
        // a file changed twice before the loader read it on once: the lines it read the first time
        // are in, and the second time it read those and what came after
        let len = doc.text.len() as u64;
        if from < len {
            let since = &doc.text.as_bytes()[from as usize..];
            match more.as_bytes().starts_with(since) {
                true => more = &more[since.len()..],
                false => return self.read_whole(),
            }
        }
        // one that no longer holds the document's text is read again whole
        if from > len {
            return self.read_whole();
        }
        if more.is_empty() {
            return Vec::new();
        }
        // a pipe typed by its text, read again whole when its lines change its type (PGR-013)
        let at = doc.text.len();
        if at < TYPED
            && let Some(typing) = &mut doc.typing
        {
            let stays = match tail.whole(at) {
                Some(whole) => typing.grows(doc.source.as_path(), whole, at),
                None => {
                    let whole = format!("{}{more}", doc.text);
                    typing.grows(doc.source.as_path(), &whole, at)
                }
            };
            if !stays {
                return self.read_whole();
            }
        }
        let (lines, links) = (doc.doc.unit_count, doc.doc.links.len());
        let anchor = super::ScrollAnchor::capture(&doc.layout, self.scroll);
        let rows = doc.layout.row_count();
        let whole = tail.whole(doc.text.len()).cloned();
        let grown = doc.append(more, whole, glyphs);
        if grown == Growth::Not {
            return self.read_whole();
        }
        if !self.following {
            self.below += doc.doc.unit_count - lines;
        }
        // rows laid out again (the line numbers grew a digit) keep the place by its line
        if doc.layout.row_count() < rows
            || (doc.layout.get_row(rows)).is_some_and(|r| r.src.start == 0)
        {
            self.scroll = anchor.map_or(0, |a| a.restore(&doc.layout));
        }
        let moved = grown == Growth::LaidOutAgain;
        // JSON whose first comment came, or a diff with a very long file, is the worker's from here on
        self.lexer.take_if(|lexer| !lexer.grow(&doc.doc));
        // a log's lines are lexed as they're painted, and wait for no highlighting (HL-014)
        let (highlights, by_line) = (&mut self.highlights, self.lexer.is_some());
        let done = |k| by_line || highlights.get(k).is_some_and(|s| !s.partial);
        for key in doc.promote(done) {
            highlights.remove(key);
        }
        // a diff's new paths and hunks (FEAT-029, FEAT-030)
        let resolve = (doc.doc.links.len() > links)
            .then(|| doc.resolve_grown(links))
            .flatten();
        self.rematch_grown(lines, grown);
        if moved {
            self.pick_again();
        }
        let mut cmds = self.highlight_grown();
        cmds.extend(resolve);
        cmds
    }

    /// The job for the grown block on screen, unless one for it is under way: its result asks
    /// for the next ([`State::highlighted`]), so that the worker never lexes it twice at once.
    pub(super) fn highlight_grown(&mut self) -> Vec<Cmd> {
        let Some(doc) = self.doc.as_ref().filter(|_| self.lexer.is_none()) else {
            return Vec::new();
        };
        let Some(info) = doc.layout.code.first().copied() else {
            return Vec::new();
        };
        let Some(key) = info
            .key
            .filter(|_| info.was.is_some() || !doc.grew.is_empty())
        else {
            return Vec::new();
        };
        if !self.highlights.wants(key) || self.awaits_earlier(doc) {
            return Vec::new();
        }
        self.highlights.request(key);
        self.highlights.urge(key);
        self.job(doc, 0, key, true).into_iter().collect()
    }

    /// Whether `doc`'s block, one that grew, is being highlighted as it was before: asked for as it is
    /// now meanwhile, it would be lexed from its first line (PGR-015).
    pub(super) fn awaits_earlier(&self, doc: &Document) -> bool {
        let earlier = doc.grew.iter().copied().chain(doc.was());
        earlier
            .into_iter()
            .any(|(k, _)| self.highlights.is_pending(k))
    }
}

#[cfg(test)]
mod tests {
    use super::super::{Computed, Config, Dir, ScrollBy, Size, update};
    use super::*;
    use crate::config::LiveReload;
    use crate::doc::Vault;
    use crate::theme::Theme;

    fn log(lines: std::ops::Range<u32>) -> String {
        lines
            .map(|n| format!("2026-12-05T12:00:00Z INFO line {n}\n"))
            .collect()
    }

    /// A state showing `text` as `path`, typed a log, on a 80×20 screen.
    fn showing(path: &str, text: &str, config: Config) -> State {
        showing_as("log", path, text, config)
    }

    /// [`showing`], typed as a file in `lang`.
    fn showing_as(lang: &'static str, path: &str, text: &str, config: Config) -> State {
        let typed = FileType::Text { lang: Some(lang) };
        let mut state = State::new(
            Theme::builtin(),
            Config {
                language: Some((path.into(), typed)),
                ..config
            },
        );
        update(
            &mut state,
            Msg::Init {
                size: Size { w: 80, h: 20 },
            },
        );
        update(
            &mut state,
            Msg::DocLoaded {
                path: path.into(),
                mtime: None,
                text: text.into(),
                vault: Vault::None,
                embeds: Default::default(),
                doc: Computed(None),
            },
        );
        state
    }

    /// Run the highlighting `cmds` ask for, and what its results ask for, until nothing more is.
    fn settle(state: &mut State, mut cmds: Vec<Cmd>) {
        while let Some(cmd) = cmds.pop() {
            if let Cmd::Highlight(job) = cmd {
                cmds.extend(update(state, job.run()));
            }
        }
    }

    /// The screen, cell by cell.
    fn shown(state: &State) -> String {
        let mut grid = crate::grid::Grid::empty(crate::geom::Rect::new(0, 0, 80, 20));
        crate::ui::view(state, &mut grid);
        format!("{grid:?}")
    }

    /// `more` appended to the document on screen, as the stdin reader posts it: a tail of the
    /// whole text.
    fn append(state: &mut State, path: &str, more: &str) -> Vec<Cmd> {
        let mut text = state.doc.as_ref().unwrap().text.clone();
        let from = text.len();
        text.push_str(more);
        let more = Tail { text, from };
        update(
            state,
            Msg::Appended {
                path: path.into(),
                from: from as u64,
                more,
            },
        )
    }

    fn is_load(cmds: &[Cmd]) -> bool {
        cmds.iter().any(|c| matches!(c, Cmd::LoadDoc { .. }))
    }

    #[test]
    fn a_pipe_that_grows_takes_its_lines_in_place() {
        let mut state = showing("-", &log(0..100), Config::default());
        let rows = state.doc.as_ref().unwrap().layout.row_count();
        assert_eq!(
            update(&mut state, Msg::StdinGrew { ended: false }),
            [Cmd::TakeStdin {
                shed: Some(Shed {
                    of: log(0..100).len(),
                    text: log(0..100).into()
                })
            }]
        );
        assert_eq!(
            update(&mut state, Msg::StdinGrew { ended: false }),
            [Cmd::TakeStdin { shed: None }],
            "once"
        );
        let generation = state.doc.as_ref().unwrap().generation;
        let cmds = append(&mut state, "-", &log(100..130));
        assert!(!is_load(&cmds), "appended, not read again");
        let doc = state.doc.as_ref().unwrap();
        assert_eq!(doc.generation, generation);
        assert_eq!(doc.layout.row_count(), rows + 30);
        assert_eq!(&*doc.text, log(0..130));
        assert_eq!(doc.doc.unit_count, 130);
        // its lines are lexed as they're painted
        assert!(cmds.is_empty());
        // not following: the view stays, the lines counted below
        assert_eq!((state.scroll, state.following, state.below), (0, false, 30));
    }

    /// A blank line that comes by itself is a line: the rows, line numbers and colors after it are
    /// those of the text read at once.
    #[test]
    fn a_blank_line_alone_is_a_line() {
        let config = || Config {
            line_numbers: crate::layout::LineNumbers::Code,
            ..Config::default()
        };
        let batches = [&log(0..3), "\n", &log(3..5), "\n", "\n", &log(5..6)];
        // lexed as it's painted, and by the worker, whose lexer goes on from the last lines
        for lang in ["log", "Rust"] {
            // a job is asked for as the file is loaded, by `showing_as` in vain
            let settled = |text: &str| {
                let mut state = showing_as(lang, "-", text, config());
                state.highlights.forget_pending();
                let cmds = state.visible_jobs();
                assert_eq!(cmds.is_empty(), lang == "log");
                settle(&mut state, cmds);
                state
            };
            let mut state = settled(batches[0]);
            for more in &batches[1..] {
                let cmds = append(&mut state, "-", more);
                assert!(!is_load(&cmds), "appended, not read again");
                settle(&mut state, cmds);
            }
            let whole = settled(&batches.concat());
            let (a, b) = (state.doc.as_ref().unwrap(), whole.doc.as_ref().unwrap());
            assert_eq!(a.doc.unit_count, 9);
            assert_eq!(a.doc.unit_count, b.doc.unit_count);
            assert_eq!(a.doc.line_starts, b.doc.line_starts);
            state.below = 0;
            assert_eq!(shown(&state), shown(&whole), "{lang}");
        }
    }

    /// HL-014, HL-026: a log's lines, JSON's and a diff's are lexed as they're painted. The worker is
    /// asked for nothing, and the screen is the one its highlighting of the whole file gives: at the
    /// end, as the file grows, wrapped, without wrapping, and in another theme.
    #[test]
    fn a_log_shows_the_workers_colors_without_it() {
        let no_job = |cmds: Vec<Cmd>| {
            assert!(!cmds.iter().any(|c| matches!(c, Cmd::Highlight(_))));
        };
        // the screen with the worker's highlighting in place of the lexer's
        fn by_worker(state: &mut State) -> String {
            let lexer = state.lexer.take().expect("a lexer");
            let cmds = state.visible_jobs();
            assert!(!cmds.is_empty());
            settle(state, cmds);
            let screen = shown(state);
            state.highlights = Default::default();
            state.lexer = Some(lexer);
            screen
        }
        let long = "12:00:00 ERROR \"a b\" 10.0.0.1 took 12ms é key=value ".repeat(5);
        let odd = format!("\ta\t0x1f \"quoted\"\r\n\n{long}\n\u{1b}[1m WARN 7\n{long}\r\n");
        let json = |n: std::ops::Range<u32>| -> String {
            let line = |i| format!("{{ \"a\": {i}, \"b\": [\"é\\n\", true, null] }}, // c\n");
            n.map(line).collect()
        };
        // files of a hunk each, in languages where the end of one says how a header after it reads
        let diff = |n: std::ops::Range<u32>| -> String {
            let file = |i| {
                let ext = ["cpp", "h", "rs", "py"][i as usize % 4];
                format!(
                    "diff --git a/{i}.{ext} b/{i}.{ext}\n--- a/{i}.{ext}\n+++ b/{i}.{ext}\n\
                     @@ -{i},3 +{i},3 @@ class X\n class A {{ /*\n-\tlet x = \"a b\";\n+\tlet x = \"a c\";\r\n */ }}\n"
                )
            };
            n.map(file).collect()
        };
        // a hunk cut in its changed lines, and the rest of it
        let hunk = "diff --git a/z.rs b/z.rs\n--- a/z.rs\n+++ b/z.rs\n@@ -1,3 +1,3 @@\n fn a() {\n-let b = 1;\n";
        for (lang, first, mores) in [
            (
                "log",
                format!("{}{odd}", log(0..50)),
                [log(50..60), "\n".into(), odd.clone(), log(60..200)],
            ),
            (
                "JSON",
                format!("{}{odd}", json(0..50)),
                [json(50..60), "\n".into(), odd.clone(), json(60..200)],
            ),
            (
                "Diff",
                diff(0..12),
                [
                    diff(12..15),
                    hunk.into(),
                    "+let b = 2;\n }\n".into(),
                    diff(15..60),
                ],
            ),
        ] {
            let mut state = showing_as(lang, "-", &first, Config::default());
            let plain = {
                let lexer = state.lexer.take();
                let screen = shown(&state);
                state.lexer = lexer;
                screen
            };
            assert_ne!(shown(&state), plain, "colored with the first frame");
            assert_eq!(shown(&state), by_worker(&mut state));
            let bottom = || Msg::Scroll {
                by: ScrollBy::Bottom,
            };
            let up = || Msg::Scroll {
                by: ScrollBy::Rows(-3),
            };
            let theme = Msg::ThemesTone { dir: Dir::Next };
            for msg in [bottom(), up(), Msg::ToggleCodeWrap, bottom(), theme] {
                no_job(update(&mut state, msg.clone()));
                assert_eq!(shown(&state), by_worker(&mut state), "{lang}: {msg:?}");
            }
            for more in &mores {
                no_job(append(&mut state, "-", more));
                assert!(state.doc.as_ref().unwrap().grew.is_empty());
                no_job(update(&mut state, bottom()));
                assert_eq!(shown(&state), by_worker(&mut state), "{lang}: {more:?}");
            }
        }
    }

    /// HL-026: JSON whose first `/* */` comes as it grows is the worker's from then on, and shows
    /// what the same text read at once does.
    #[test]
    fn json_with_a_comment_is_the_workers() {
        let text = "{ \"a\": 1 },\n".repeat(5);
        let mut state = showing_as("JSON", "-", &text, Config::default());
        assert!(state.lexer.is_some());
        let mut read = text;
        for more in [
            "/* { \"b\": 2,\n",
            "\"c\" */ \"d\": 3 }\n",
            "{ \"e\": 4 }\n",
        ] {
            let cmds = append(&mut state, "-", more);
            assert!(state.lexer.is_none());
            assert!(cmds.iter().any(|c| matches!(c, Cmd::Highlight(_))));
            settle(&mut state, cmds);
            read += more;
            let mut whole = showing_as("JSON", "-", &read, Config::default());
            whole.highlights.forget_pending();
            let cmds = whole.visible_jobs();
            settle(&mut whole, cmds);
            state.below = 0;
            assert_eq!(shown(&state), shown(&whole), "{more:?}");
        }
    }

    /// HL-026: of a diff with a very long file, the worker highlights what shows far into it, asked
    /// once it does, and all of it once the diff grows; the rest is lexed as it's painted.
    #[test]
    fn far_into_a_diffs_long_file_is_the_workers() {
        let jobs = |cmds: &[Cmd]| {
            let job = |c: &&Cmd| matches!(c, Cmd::Highlight(_));
            cmds.iter().filter(job).count()
        };
        let head = |f: &str| format!("diff --git a/{f} b/{f}\n--- a/{f}\n+++ b/{f}\n");
        let short = head("a.rs") + "@@ -1,2 +1,2 @@\n fn a() {}\n-let b = 1;\n+let b = 2;\n";
        let long = head("b.rs") + "@@ -0,0 +1,400 @@\n" + &"+let c = \"d\"; // e\n".repeat(400);
        let text = format!("{short}{long}{short}");
        let mut state = showing_as("Diff", "-", &text, Config::default());
        assert!(state.lexer.is_some());
        let plain = |state: &mut State| {
            let lexer = state.lexer.take();
            let highlights = std::mem::take(&mut state.highlights);
            let screen = shown(state);
            (state.lexer, state.highlights) = (lexer, highlights);
            screen
        };
        assert_ne!(
            shown(&state),
            plain(&mut state),
            "colored with the first frame"
        );
        let rows = |n| Msg::Scroll {
            by: ScrollBy::Rows(n),
        };
        let cmds = update(&mut state, rows(10));
        assert_eq!(jobs(&cmds), 0);
        let cmds = update(&mut state, rows(300));
        assert_eq!(jobs(&cmds), 1);
        assert_eq!(shown(&state), plain(&mut state), "until the worker's come");
        settle(&mut state, cmds);
        let far = shown(&state);
        assert_ne!(far, plain(&mut state));
        // asked once, and the same as the worker's for the whole
        assert_eq!(jobs(&update(&mut state, rows(1))), 0);
        assert_eq!(jobs(&update(&mut state, rows(-1))), 0);
        let lexer = state.lexer.take();
        assert_eq!(shown(&state), far);
        state.lexer = lexer;
        // it grows: the worker goes on from there
        let cmds = append(&mut state, "-", &short);
        assert!(state.lexer.is_none());
        assert_eq!(jobs(&cmds), 1);
        let meanwhile = shown(&state);
        assert_ne!(meanwhile, plain(&mut state), "its colors stay");
        settle(&mut state, cmds);
        assert_eq!(shown(&state), meanwhile);
    }

    /// PGR-015: a layout made anew while the input grows, for a resize or its line numbers, keeps what
    /// the block was highlighted as: its colors stay until the new ones come, and those go on from
    /// them rather than from its first line.
    #[test]
    fn a_grown_block_laid_out_again_keeps_its_colors() {
        let job = |cmds: Vec<Cmd>| {
            cmds.into_iter().find_map(|c| match c {
                Cmd::Highlight(job) => Some(job),
                _ => None,
            })
        };
        let based = |job: &crate::highlight::Job| job.grows.as_ref().unwrap().base.is_some();
        let resize = |w| Msg::Resize {
            size: Size { w, h: 20 },
        };
        let mut state = showing_as("Rust", "-", &log(0..50), Config::default());
        // the file's own, asked for as it was loaded
        let doc = state.doc.as_ref().unwrap();
        let key = doc.layout.code[0].key.unwrap();
        let first = job(state.job(doc, 0, key, true).into_iter().collect()).unwrap();
        update(&mut state, first.run());
        let next = job(append(&mut state, "-", &log(50..60))).expect("a job");
        assert!(based(&next));
        let was = state.doc.as_ref().unwrap().was();
        assert!(was.is_some());
        // laid out for another width, swapped back, and in its own buffers
        for msg in [resize(60), resize(80), Msg::ToggleLineNumbers] {
            update(&mut state, msg.clone());
            assert_eq!(state.doc.as_ref().unwrap().was(), was, "{msg:?}");
        }
        // more lines come before the job is done, and what shows is asked for: the one after it goes
        // on from it
        assert!(job(append(&mut state, "-", &log(60..70))).is_none());
        assert!(
            job(update(
                &mut state,
                Msg::Scroll {
                    by: ScrollBy::Rows(1)
                }
            ))
            .is_none()
        );
        assert!(job(state.visible_jobs()).is_none());
        let after = job(update(&mut state, next.run())).expect("the lines since");
        assert!(based(&after));
    }

    /// A search open while the input grows matches and projects only what came (SRCH-004), but for
    /// a pattern that may match across lines and rows laid out again: it finds what one made
    /// afterwards does, the match picked staying picked.
    #[test]
    fn a_search_goes_on_as_the_input_grows() {
        use super::super::tests::PROJECTED;
        use crate::layout::LineNumbers;
        let search = |state: &mut State, pattern: &str| {
            update(state, Msg::SearchOpen);
            let cursor = super::super::Cursor::END;
            let pattern = pattern.into();
            update(state, Msg::SearchInput { pattern, cursor });
            update(state, Msg::SearchSubmit);
        };
        let found = |state: &State| {
            let search = state.search.as_ref().unwrap();
            let map = &state.doc.as_ref().unwrap().search_map;
            format!("{map:?} {:?} {:?}", search.matches, search.projection)
        };
        let batches = [&log(0..95), "a\ttab, line\r\n", "\n", &log(95..120)];
        for (pattern, numbers, projected) in [
            ("line", LineNumbers::Off, 3),
            ("line", LineNumbers::Code, 2),
            (r"line\s", LineNumbers::Off, 0),
        ] {
            let config = || Config {
                line_numbers: numbers,
                ..Config::default()
            };
            let mut state = showing("-", batches[0], config());
            search(&mut state, pattern);
            update(&mut state, Msg::SearchNext { dir: Dir::Next });
            let current = state.search.as_ref().unwrap().current;
            assert_eq!(current, Some(1));
            PROJECTED.set(0);
            for more in &batches[1..] {
                let cmds = append(&mut state, "-", more);
                assert!(!is_load(&cmds), "appended, not read again");
            }
            assert_eq!(PROJECTED.get(), projected, "{pattern} {numbers:?}");
            assert_eq!(state.search.as_ref().unwrap().current, current);
            let mut whole = showing("-", &batches.concat(), config());
            search(&mut whole, pattern);
            assert_eq!(found(&state), found(&whole), "{pattern} {numbers:?}");
        }
    }

    #[test]
    fn f_follows_the_end_and_scrolling_up_stops_it() {
        let mut state = showing("-", &log(0..100), Config::default());
        update(&mut state, Msg::Tail);
        let end = state.max_scroll();
        assert!(state.following && end > 0);
        assert_eq!(state.scroll, end);
        append(&mut state, "-", &log(100..110));
        assert_eq!(state.scroll, end + 10, "the view stays on the end");
        assert_eq!(state.below, 0);
        update(
            &mut state,
            Msg::Scroll {
                by: ScrollBy::Rows(-3),
            },
        );
        assert!(!state.following, "scrolled off the end");
        append(&mut state, "-", &log(110..115));
        assert_eq!((state.scroll, state.below), (end + 7, 5));
        // `G` follows again, while the pipe hasn't ended
        update(
            &mut state,
            Msg::Scroll {
                by: ScrollBy::Bottom,
            },
        );
        assert!(state.following);
        assert_eq!((state.scroll, state.below), (state.max_scroll(), 0));
        // `F` again stops
        update(&mut state, Msg::Tail);
        assert!(!state.following);
        // once it has ended, `G` is only the bottom
        update(&mut state, Msg::StdinGrew { ended: true });
        update(&mut state, Msg::Scroll { by: ScrollBy::Top });
        update(
            &mut state,
            Msg::Scroll {
                by: ScrollBy::Bottom,
            },
        );
        assert!(!state.following);
    }

    #[test]
    fn follow_starts_at_the_end() {
        let config = Config {
            follow: true,
            ..Config::default()
        };
        let state = showing("-", &log(0..100), config);
        assert!(state.following);
        assert_eq!(state.scroll, state.max_scroll());
    }

    /// PGR-013: a pipe without `-l` takes its lines in place from its first, read again whole
    /// only where they change its type: a log's commits become a patch at its first file.
    #[test]
    fn an_untyped_pipe_grows_in_place_till_its_type_changes() {
        let mut state = State::new(Theme::builtin(), Config::default());
        update(
            &mut state,
            Msg::Init {
                size: Size { w: 80, h: 20 },
            },
        );
        let message: String = (0..400)
            .map(|n| format!("    line {n} of the message\n"))
            .collect();
        let head = format!("commit 0123456789abcdef0123456789abcdef01234567\n\n{message}");
        update(
            &mut state,
            Msg::DocLoaded {
                path: "-".into(),
                mtime: None,
                text: head.as_str().into(),
                vault: Vault::None,
                embeds: Default::default(),
                doc: Computed(None),
            },
        );
        let filetype = |state: &State| state.doc.as_ref().unwrap().filetype;
        let was = filetype(&state);
        assert_ne!(was, FileType::DIFF);
        assert_eq!(
            update(&mut state, Msg::StdinGrew { ended: false }),
            [Cmd::TakeStdin { shed: None }]
        );
        let generation = state.doc.as_ref().unwrap().generation;
        assert!(!is_load(&append(&mut state, "-", "    more of it\n")));
        let doc = state.doc.as_ref().unwrap();
        assert_eq!((doc.generation, doc.filetype), (generation, was));
        assert_eq!(doc.doc.unit_count, 403);
        // the first file: a patch now, read again whole
        let diff = "diff --git a/x.rs b/x.rs\n--- a/x.rs\n+++ b/x.rs\n@@ -1 +1 @@\n-a\n+b\n";
        assert!(is_load(&append(&mut state, "-", diff)));
        let mut text = state.doc.as_ref().unwrap().text.to_string();
        text.push_str(diff);
        update(
            &mut state,
            Msg::DocLoaded {
                path: "-".into(),
                mtime: None,
                text: text.into(),
                vault: Vault::None,
                embeds: Default::default(),
                doc: Computed(None),
            },
        );
        assert_eq!(filetype(&state), FileType::DIFF);
        // and in place again after
        let generation = state.doc.as_ref().unwrap().generation;
        assert!(!is_load(&append(&mut state, "-", diff)));
        let doc = state.doc.as_ref().unwrap();
        assert_eq!((doc.generation, doc.filetype), (generation, FileType::DIFF));
    }

    #[test]
    fn markdown_input_is_read_again_whole() {
        let mut state = State::new(Theme::builtin(), Config::default());
        update(
            &mut state,
            Msg::Init {
                size: Size { w: 80, h: 20 },
            },
        );
        update(
            &mut state,
            Msg::DocLoaded {
                path: "-".into(),
                mtime: None,
                text: "---\ntitle: x\n---\n# Title\n\nsome text\n".into(),
                vault: Vault::None,
                embeds: Default::default(),
                doc: Computed(None),
            },
        );
        let filetype = state.doc.as_ref().map(|d| d.filetype);
        assert_eq!(filetype, Some(FileType::Markdown));
        assert!(is_load(&update(
            &mut state,
            Msg::StdinGrew { ended: false }
        )));
    }

    /// ACT-024: what stdin grew by while it was read again whole, or another file was, is asked for
    /// once that is in, as its reader tells of no more until it is taken.
    #[test]
    fn stdin_that_grows_while_a_load_is_under_way_isnt_missed() {
        let note = "---\ntitle: x\n---\n# Title\n\nsome text\n";
        let loaded = |text: &str| Msg::DocLoaded {
            path: "-".into(),
            mtime: None,
            text: text.into(),
            vault: Vault::None,
            embeds: Default::default(),
            doc: Computed(None),
        };
        let mut state = State::new(Theme::builtin(), Config::default());
        let size = Size { w: 80, h: 20 };
        update(&mut state, Msg::Init { size });
        update(&mut state, loaded(note));
        let grew = |ended| Msg::StdinGrew { ended };
        assert!(is_load(&update(&mut state, grew(false))));
        // read before the last lines came
        assert!(update(&mut state, grew(true)).is_empty());
        assert!(is_load(&update(
            &mut state,
            loaded(&format!("{note}more\n"))
        )));
        // all of it, and nothing came meanwhile
        let whole = format!("{note}more\nand the last\n");
        assert!(!is_load(&update(&mut state, loaded(&whole))));
    }

    #[test]
    fn a_text_that_isnt_the_one_shown_is_read_again_whole() {
        let mut state = showing("-", &log(0..10), Config::default());
        let cmds = update(
            &mut state,
            Msg::Appended {
                path: "-".into(),
                from: 3,
                more: Tail {
                    text: Text::from("x\n"),
                    from: 0,
                },
            },
        );
        assert!(is_load(&cmds));
    }

    /// RLD-010: the loader may be asked for the same lines twice before it answers. The second time
    /// it reads them again, with what came since, which alone is appended.
    #[test]
    fn lines_read_twice_are_appended_once() {
        let mut state = showing("app.log", &log(0..10), Config::default());
        let from = log(0..10).len() as u64;
        let mut read = |more: String| {
            let msg = Msg::Appended {
                path: "app.log".into(),
                from,
                more: Tail {
                    text: more.into(),
                    from: 0,
                },
            };
            let loads = is_load(&update(&mut state, msg));
            (loads, state.doc.as_ref().unwrap().text.to_string())
        };
        assert_eq!(read(log(10..12)), (false, log(0..12)));
        assert_eq!(read(log(10..12)), (false, log(0..12)));
        assert_eq!(read(log(10..15)), (false, log(0..15)));
        // other lines, or fewer: written in place meanwhile
        assert!(read(log(20..30)).0);
    }

    /// RLD-010: a log that grows many times a second is looked at far back once a second.
    #[test]
    fn a_busy_file_is_compared_far_back_once_a_second() {
        let mut compared = Compared::default();
        assert_eq!(compared.next(), COMPARED);
        // set by hand, as a test may be held up for longer than a second
        compared.0 = Some(Instant::now() + Duration::from_secs(60));
        assert_eq!(compared.next(), COMPARED_BETWEEN);
        compared.0 = Instant::now().checked_sub(COMPARE_EVERY);
        assert_eq!(compared.next(), COMPARED);
    }

    #[test]
    fn a_followed_file_is_read_on_from_its_end() {
        let config = Config {
            follow: true,
            live_reload: LiveReload::Off,
            ..Config::default()
        };
        let text = log(0..50);
        let state = &mut showing("app.log", &text, config);
        assert_eq!(state.follow_file.as_deref(), Some(Path::new("app.log")));
        assert!(
            state.watch_cmd().is_some(),
            "watched, live reload off or not"
        );
        let changed = Msg::FileChanged {
            path: "app.log".into(),
            mtime: Some(7),
        };
        let read_on = Cmd::ReadOn {
            path: "app.log".into(),
            text: text.as_str().into(),
        };
        assert_eq!(update(state, changed.clone()), [read_on]);
        append(state, "app.log", &log(50..60));
        assert_eq!(state.doc.as_ref().unwrap().doc.unit_count, 60);
        assert_eq!(state.scroll, state.max_scroll(), "-f follows");
        // truncated or replaced: read again whole
        let cmds = update(
            state,
            Msg::Appended {
                path: "app.log".into(),
                from: u64::MAX,
                more: Tail::default(),
            },
        );
        assert!(is_load(&cmds));
    }

    #[test]
    fn f_follows_a_file_from_then_on() {
        let config = Config {
            live_reload: LiveReload::Off,
            ..Config::default()
        };
        let state = &mut showing("app.log", &log(0..50), config);
        assert!(state.watch_cmd().is_none());
        let cmds = update(state, Msg::Tail);
        assert!(
            cmds.iter()
                .any(|c| matches!(c, Cmd::Watch { followed: true, .. }))
        );
        assert!(state.following && state.live());
    }
}
