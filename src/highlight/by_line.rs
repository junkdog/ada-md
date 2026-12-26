//! A whole file whose lines are lexed each by itself (`Lang::line_by_line`: a log, an INI file, a
//! crontab), highlighted in the viewer as its rows are painted (HL-014). A line's runs follow from
//! its text alone, and a screen of them takes microseconds, so the worker isn't asked, and only the
//! last lines painted are kept: the colors are there with the first frame, at a big log's end too,
//! where the worker got only after all the lines before it, and as a followed one grows.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use ada_parse::Lang;

use super::{ANSI, LineSpans, ParseRules, Run, SyntaxTheme, blame, own};
use crate::doc::{BlockKind, CodeBlock, Doc};

/// The lines whose runs are kept, each in the place its number gives it: a screen of them, which
/// the next frame mostly shows again. Lexed anew, a frame of a log took 15% more instructions, and one
/// with a line of a megabyte ~1.5 ms more.
const LINES: usize = if cfg!(test) { 4 } else { 128 };

/// The runs kept at most, but for one line's that has more: past it the other lines' go.
const RUNS: usize = if cfg!(test) { 64 } else { 4 << 20 };

/// The runs a place has room for and keeps it, when its line is another's: a long line's room goes.
const LONG: usize = 4096;

/// The bytes a file's lines have on average from which the worker highlights it, as any other: a
/// screen of them takes a frame too long to lex, 100 ms at a megabyte each.
const LONG_LINES: usize = 4096;

/// Lexes the lines of the whole file on screen as they're painted.
pub struct LineLexer {
    /// Its own among all there were: it tells its lines from another file's, and from this one's
    /// under another theme or before a reload. A file that grows by whole lines keeps its lexer.
    id: u64,
    /// Each resolved the first time a line has its kind.
    rules: Mutex<ParseRules>,
    theme: Arc<SyntaxTheme>,
}

impl LineLexer {
    /// The lexer of `doc`'s lines, if it's a whole file whose lines are lexed each by itself, and
    /// they aren't very long.
    pub fn of(doc: &Doc, theme: &Arc<SyntaxTheme>) -> Option<Self> {
        static IDS: AtomicU64 = AtomicU64::new(0);
        let lang = match doc.blocks.first().map(|b| &b.kind) {
            Some(BlockKind::Code(code))
                if code.text.len() / LONG_LINES <= doc.unit_count as usize =>
            {
                lang_of(code)?
            }
            _ => return None,
        };
        Some(Self {
            id: IDS.fetch_add(1, Ordering::Relaxed),
            rules: Mutex::new(ParseRules::cached(lang, theme.id)),
            theme: Arc::clone(theme),
        })
    }

    /// Line `n`'s highlighting, as [`super::highlight`] has it, read through `lexed`, which keeps
    /// it. `text` finds the line, when it isn't kept.
    pub fn line_spans<'a, 't>(
        &self,
        n: u32,
        text: impl FnOnce() -> Option<&'t str>,
        lexed: &'a mut Lexed,
    ) -> LineSpans<'a> {
        let (at, place) = (Some((self.id, n)), n as usize % LINES);
        if lexed.lines[place].at != at {
            let Some(text) = text() else {
                return LineSpans::default();
            };
            let line = &mut lexed.lines[place];
            line.at = at;
            lexed.runs -= line.runs.len();
            match line.runs.capacity() > LONG {
                true => line.runs = Vec::new(),
                false => line.runs.clear(),
            }
            let mut rules = self.rules.lock().unwrap_or_else(PoisonError::into_inner);
            let scratch = (&mut lexed.spans, &mut lexed.buf);
            rules.line(text, scratch, &self.theme, &mut line.runs);
            rules.keep();
            lexed.runs += line.runs.len();
            if lexed.runs > RUNS {
                lexed.keep_only(place);
            }
        }
        LineSpans::new(&lexed.lines[place].runs)
    }
}

/// The language of `code`'s lines, if each is lexed by itself: a diff's aren't, which are read in
/// their file's language (X-174), nor `git blame`'s (FEAT-026).
fn lang_of(code: &CodeBlock) -> Option<Lang> {
    let name = code.lang.as_deref()?;
    let alone =
        code.whole_file && code.diagram.is_none() && name != ANSI && blame::of_name(name).is_none();
    own(name).filter(|&lang| alone && lang.line_by_line() && lang != Lang::Diff)
}

/// The lines lexed last, and what lexing one uses again.
#[derive(Debug)]
pub struct Lexed {
    lines: [Line; LINES],
    /// How many runs `lines` hold.
    runs: usize,
    spans: Vec<ada_parse::Span>,
    /// The line, when tabs expand it.
    buf: String,
}

/// A line's runs.
#[derive(Debug, Default)]
struct Line {
    /// Its [`LineLexer::id`] and its number; none before a line was lexed here.
    at: Option<(u64, u32)>,
    runs: Vec<Run>,
}

impl Default for Lexed {
    fn default() -> Self {
        Self {
            lines: std::array::from_fn(|_| Line::default()),
            runs: 0,
            spans: Vec::new(),
            buf: String::new(),
        }
    }
}

impl Lexed {
    /// Let go of every line but the one at `place`, and of what lexing them took.
    #[cold]
    fn keep_only(&mut self, place: usize) {
        let line = std::mem::take(&mut self.lines[place]);
        *self = Self::default();
        self.runs = line.runs.len();
        self.lines[place] = line;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::highlight::highlight;
    use crate::theme::Theme;

    fn file(text: &str, lang: &'static str) -> Doc {
        crate::doc::file::code(text, Some(lang))
    }

    /// Lines of every kind a file has: long ones, with tabs and control characters, empty, CRLF.
    fn text() -> String {
        let long = "2026-12-05 12:00:00 ERROR \"a b\" 10.0.0.1 took 12ms key=value ".repeat(4);
        format!(
            "2026-12-05T12:00:00Z INFO started pid=12\n\n[section]\nkey = value ; note\n\
             \ta\ttab\t0x1f \"quoted\"\r\n{long}\n# a comment \u{1b}[1m é\n*/5 * * * * root /bin/true\n\
             {long}{long}\nHost *.example.org\n  Port 22"
        )
    }

    #[test]
    fn lines_lexed_alone_read_as_the_whole_files() {
        let theme = Arc::new(SyntaxTheme::new(&Theme::builtin().syntax));
        let text = text();
        let mut last = Lexed::default();
        for lang in [
            "log",
            "ini",
            "fstab",
            "ssh_config",
            "sshd_config",
            "crontab",
        ] {
            let lexer = LineLexer::of(&file(&text, lang), &theme).expect(lang);
            let whole = highlight(1, lang, &text, &theme);
            let lines: Vec<&str> = crate::doc::code_lines(&text).collect();
            assert_eq!(lines.len() as u32, whole.line_count());
            assert!(
                (0..whole.line_count()).any(|n| !whole.line(n).is_empty()),
                "{lang}"
            );
            // there and back: a line again, long ones kept and let go of
            let there = 0..lines.len();
            for n in there.clone().chain(there.rev()) {
                let line = || Some(lines[n]);
                let spans = lexer.line_spans(n as u32, line, &mut last);
                assert_eq!(spans.runs(), whole.line(n as u32), "{lang}, line {n}");
            }
        }
    }

    #[test]
    fn only_whole_files_of_such_lines_have_one() {
        let theme = Arc::new(SyntaxTheme::new(&Theme::builtin().syntax));
        for lang in ["diff", "json", "rust", ANSI, "nosuchlanguage"] {
            assert!(
                LineLexer::of(&file("a = 1\n", lang), &theme).is_none(),
                "{lang}"
            );
        }
        // a screen of such lines is the worker's to lex
        let long = "2026-12-05 INFO a=1 ".repeat(LONG_LINES / 5);
        assert!(LineLexer::of(&file(&long, "log"), &theme).is_none());
        let few = format!("{long}{}", "\nINFO".repeat(5));
        assert!(LineLexer::of(&file(&few, "log"), &theme).is_some());
        let note = crate::doc::parse("```log\n2026-12-05 INFO a\n```\n");
        assert!(LineLexer::of(&note, &theme).is_none());
    }

    #[test]
    fn lines_lexed_last_are_kept() {
        let theme = Arc::new(SyntaxTheme::new(&Theme::builtin().syntax));
        let long = "2026-12-05 INFO a=1 ".repeat(5);
        let lexer = LineLexer::of(&file("a\n", "log"), &theme).unwrap();
        let last = &mut Lexed::default();
        let lex = |last: &mut Lexed, n, line: &str| {
            let spans = lexer.line_spans(n, || Some(line), last);
            spans.runs().to_vec()
        };
        let kept = |last: &mut Lexed, n| {
            let spans = lexer.line_spans(n, || None, last);
            spans.runs().to_vec()
        };
        let runs = lex(last, 0, &long);
        let short = lex(last, 1, "INFO");
        assert!(!runs.is_empty() && !short.is_empty());
        assert_eq!((kept(last, 0), kept(last, 1)), (runs.clone(), short));
        // until another line takes its place
        lex(last, LINES as u32, "INFO");
        assert!(kept(last, 0).is_empty());
        // or one has too many runs
        let longer = lex(last, 2, &long.repeat(RUNS / runs.len() + 1));
        assert!(longer.len() > RUNS);
        assert!(kept(last, 1).is_empty());
        assert_eq!(kept(last, 2), longer);
        // another file's lexer, or this one's in another theme, has its own
        let other = LineLexer::of(&file("a\n", "log"), &theme).unwrap();
        assert!(other.line_spans(2, || None, last).runs().is_empty());
    }
}
