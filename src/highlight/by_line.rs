//! A whole file whose lines are lexed each by itself (`Lang::line_by_line`: a log, an fstab, a
//! crontab), highlighted in the viewer as its rows are painted (HL-014). A line's runs follow from
//! its text alone, and a screen of them takes microseconds, so the worker isn't asked, and only the
//! last lines painted are kept: the colors are there with the first frame, at a big log's end too,
//! where the worker got only after all the lines before it, and as a followed one grows.
//!
//! So is JSON without a `/* */` comment, the one thing its lines leave the next, INI without an
//! indented line, the only kind that reads by the lines before it, and a diff, whose lines are
//! lexed from the file's section they're in ([`Sections`], HL-026).

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use ada_parse::Lang;

use super::sections::Sections;
use super::{ANSI, LineSpans, ParseRules, Run, SyntaxTheme, blame, lines_alone, own};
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
    /// under another theme or before a reload. A file that grows by whole lines keeps it, but for a
    /// diff, whose last lines may read otherwise by those after them ([`LineLexer::grow`]).
    id: u64,
    lines: Lines,
    theme: Arc<SyntaxTheme>,
}

/// What a line's runs follow from.
enum Lines {
    /// The line alone. The rules are each resolved the first time a line has its kind.
    Alone(Mutex<ParseRules>),
    /// JSON's or INI's, alone as the text has it so far ([`lines_alone`]): its first bytes, this
    /// many.
    ByText(Mutex<ParseRules>, Lang, usize),
    /// A diff's: the lines of its file before it too.
    Diff(Box<Mutex<Sections>>),
}

/// An id no lexer had.
fn next_id() -> u64 {
    static IDS: AtomicU64 = AtomicU64::new(0);
    IDS.fetch_add(1, Ordering::Relaxed)
}

impl LineLexer {
    /// The lexer of `doc`'s lines, if it's a whole file whose lines are lexed each by itself, or a
    /// diff, and they aren't very long.
    pub fn of(doc: &Doc, theme: &Arc<SyntaxTheme>) -> Option<Self> {
        let code = match doc.blocks.first().map(|b| &b.kind) {
            Some(BlockKind::Code(code))
                if code.text.len() / LONG_LINES <= doc.unit_count as usize =>
            {
                code
            }
            _ => return None,
        };
        let rules = |lang| Mutex::new(ParseRules::cached(lang, theme.id));
        let lines = match lang_of(code)? {
            Lang::Diff => Lines::Diff(Box::new(Mutex::new(Sections::of(&code.text, theme)))),
            lang if !lines_alone(lang, &code.text) => return None,
            lang if lang.line_by_line() => Lines::Alone(rules(lang)),
            lang => Lines::ByText(rules(lang), lang, code.text.len()),
        };
        Some(Self {
            id: next_id(),
            lines,
            theme: Arc::clone(theme),
        })
    }

    /// `doc`, whose lexer this is, grew by whole lines. False when the worker has to highlight it
    /// now, all of it: JSON's first comment came, or INI's first indented line, or a diff has a
    /// file that is very long.
    pub fn grow(&mut self, doc: &Doc) -> bool {
        let Some(BlockKind::Code(code)) = doc.blocks.first().map(|b| &b.kind) else {
            return false;
        };
        match &mut self.lines {
            Lines::Alone(_) => true,
            // from the line break the text before ended with, which an indented line comes after
            Lines::ByText(_, lang, read) => {
                let from = std::mem::replace(read, code.text.len()).saturating_sub(1);
                let new = code.text.get(from..);
                new.is_some_and(|new| lines_alone(*lang, new))
            }
            Lines::Diff(sections) => {
                self.id = next_id();
                let sections = sections.get_mut().unwrap_or_else(PoisonError::into_inner);
                sections.grow(&code.text, &self.theme)
            }
        }
    }

    /// Whether any of `lines` is one the worker has to highlight: far into a very long file of a
    /// diff.
    pub fn any_far(&self, mut lines: impl Iterator<Item = u32>) -> bool {
        match &self.lines {
            Lines::Alone(_) | Lines::ByText(..) => false,
            Lines::Diff(sections) => {
                let mut sections = sections.lock().unwrap_or_else(PoisonError::into_inner);
                sections.has_far() && lines.any(|n| sections.is_far(n, &self.theme))
            }
        }
    }

    /// Line `n`'s highlighting, as [`super::highlight`] has it, read through `lexed`, which keeps
    /// it; `None` when it's [far](Self::any_far). `text` finds the line, when it isn't kept.
    pub fn line_spans<'a, 't>(
        &self,
        n: u32,
        text: impl FnOnce() -> Option<&'t str>,
        lexed: &'a mut Lexed,
    ) -> Option<LineSpans<'a>> {
        let (at, place) = (Some((self.id, n)), n as usize % LINES);
        if lexed.lines[place].at != at {
            // a diff's are read from the diff
            let alone = match &self.lines {
                Lines::Alone(rules) | Lines::ByText(rules, ..) => {
                    let Some(text) = text() else {
                        return Some(LineSpans::default());
                    };
                    Ok((rules, text))
                }
                Lines::Diff(sections) => {
                    let mut sections = sections.lock().unwrap_or_else(PoisonError::into_inner);
                    if sections.is_far(n, &self.theme) {
                        return None;
                    }
                    Err(sections)
                }
            };
            let line = &mut lexed.lines[place];
            line.at = at;
            lexed.runs -= line.runs.len();
            match line.runs.capacity() > LONG {
                true => line.runs = Vec::new(),
                false => line.runs.clear(),
            }
            match alone {
                Ok((rules, text)) => {
                    let mut rules = rules.lock().unwrap_or_else(PoisonError::into_inner);
                    let scratch = (&mut lexed.spans, &mut lexed.buf);
                    rules.line(text, scratch, &self.theme, &mut line.runs);
                    rules.keep();
                }
                Err(mut sections) => sections.line(n, &self.theme, &mut line.runs),
            }
            lexed.runs += line.runs.len();
            if lexed.runs > RUNS {
                lexed.keep_only(place);
            }
        }
        Some(LineSpans::new(&lexed.lines[place].runs))
    }
}

/// The language of `code`'s lines, if each is lexed by itself, or it's a diff, JSON or INI, whose
/// text may say otherwise ([`lines_alone`]): `git blame`'s aren't (FEAT-026).
fn lang_of(code: &CodeBlock) -> Option<Lang> {
    let name = code.lang.as_deref()?;
    let alone =
        code.whole_file && code.diagram.is_none() && name != ANSI && blame::of_name(name).is_none();
    own(name)
        .filter(|&lang| alone && (lang.line_by_line() || matches!(lang, Lang::Json | Lang::Ini)))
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
            "json",
        ] {
            // an indented line of INI isn't lexed by itself
            let text = match lang {
                "ini" => text.replace("\n\t", "\n").replace("\n  ", "\n"),
                _ => text.clone(),
            };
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
                let spans = lexer.line_spans(n as u32, line, &mut last).unwrap();
                assert_eq!(spans.runs(), whole.line(n as u32), "{lang}, line {n}");
            }
        }
    }

    #[test]
    fn only_whole_files_of_such_lines_have_one() {
        let theme = Arc::new(SyntaxTheme::new(&Theme::builtin().syntax));
        for lang in ["rust", ANSI, "nosuchlanguage"] {
            assert!(
                LineLexer::of(&file("a = 1\n", lang), &theme).is_none(),
                "{lang}"
            );
        }
        // JSON until a comment can run over its lines
        let json = |text: &str| LineLexer::of(&file(text, "json"), &theme);
        assert!(json("{ \"a\": 1, /* b\n */ \"c\": 2 }\n").is_none());
        let mut lexer = json("{ \"a\": 1, // b\n").expect("no comment over lines");
        assert!(lexer.grow(&file("{ \"a\": 1, // b\n\"c\": 2,\n", "json")));
        assert!(!lexer.grow(&file("{ \"a\": 1, // b\n\"c\": 2,\n/* d */\n", "json")));
        // INI until an indented line can go on with a key's value (X-235)
        let ini = |text: &str| LineLexer::of(&file(text, "ini"), &theme);
        assert!(ini("[a]\ndeps =\n    b>=1\n").is_none());
        let mut lexer = ini("[a]\r\n\r\ndeps =\n").expect("no indented line");
        assert!(lexer.grow(&file("[a]\r\n\r\ndeps =\nc = 1\n", "ini")));
        assert!(!lexer.grow(&file("[a]\r\n\r\ndeps =\nc = 1\n  b>=1\n", "ini")));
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
            let spans = lexer.line_spans(n, || Some(line), last).unwrap();
            spans.runs().to_vec()
        };
        let kept = |last: &mut Lexed, n| {
            let spans = lexer.line_spans(n, || None, last).unwrap();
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
        let spans = other.line_spans(2, || None, last).unwrap();
        assert!(spans.runs().is_empty());
    }
}
