#![doc = include_str!("../README.md")]

// ada's own highlighting for the most used languages (ADR-40); every other language bat's set
// names prints plain (ADR-43). The crate's documentation is the README; these notes are for its
// maintainers.
//
// The public API (REL-025) is `lex`, `Span`, `State` and `Lang` with its lookups, `name`, `base`,
// `scopes` and `line_by_line`, and follows semver at ada's version: an addition is fine in any
// release, a break needs ada 2.0, `cargo semver-checks` gates it. Everything else that is `pub` is
// `#[doc(hidden)]`: ada-md's, which pins this exact version, so it may change in any release.
// What `lex` gives (the kinds, the spans) and which names the lookups know are behavior, not API.
//
// The [language table](Lang) names the languages ada highlights, from a fence's token, a file's
// name or its first line. `lex` highlights a line of one: it gives the line's `Span`s, each a
// kind of the language, and `Lang::scopes` gives the scopes each kind carries, bat's scopes for
// the same text, so that themes written for bat's grammars apply.
//
// The lexers are scanners of ada's own, speed first (ADR-40): one pass over a line's bytes,
// a fixed set of kinds carrying bat's scopes for the common case, syntect a guideline.
// Diff is a line lexer, each line on its own; INI, Java properties, `.env`, Git's own files
// (ignore, attributes, mailmap and link files), fstab, `known_hosts`, OpenSSH's configs, crontabs
// and pkg-config's `.pc` files share the line-format engine (`line_format.rs`); logs (O-043) and
// JSON (O-048) came from ada; Dockerfile's scanner is bat's grammar compiled by hand, and XML's
// of ada's own design; YAML's and TOML's read their formats as bat's grammars do on well-formed
// text (TOML's as TOML 1.1 where bat's doesn't). bash's scanner is ada's own (X-093); Makefile's
// is too (X-097), its recipes and other shell on bash's (X-094). Each is held by checks of ada's
// own, not by syntect (X-116): its unit tests, `tests/readings.rs`' snapshots of its readings,
// and the `tokens` fuzz target's invariants.

mod asm;
mod awk;
mod bash;
mod batch;
mod cc;
mod clike;
mod crontab;
mod cs;
mod css;
mod dart;
mod diff;
mod dockerfile;
mod dotenv;
mod emit;
mod fish;
mod fstab;
// the matchers and context ids its scanner shares, from the port it replaced
mod git;
mod git_config;
mod go;
mod graphql;
mod header;
mod heredoc;
mod html;
mod http;
mod ini;
mod java;
mod javascript;
mod jq;
mod json;
mod known_hosts;
mod kotlin;
mod lang;
// the frame under INI, Java properties and `.env`
mod cmake;
mod cmake_cache;
mod elixir;
mod groovy;
mod guest;
mod haskell;
mod line_format;
mod lisp;
mod logs;
mod lua;
mod man;
mod markdown;
mod matcher;
mod nginx;
mod nix;
mod perl;
mod php;
mod pkgconfig;
mod powershell;
mod prim;
mod properties;
mod proto;
mod python;
mod r;
mod regex;
mod ruby;
mod rust;
mod scala;
mod sfc;
mod sql;
mod ssh;
mod ssh_config;
mod stack;
// public for ada's own tables, not the API
#[doc(hidden)]
pub mod strs;
mod swift;
mod terraform;
// the matchers and context ids its scanner shares, from the port it replaced
mod toml;
mod toml_scan;
mod typescript;
mod words;
// the matchers and context ids its scanner shares, from the port it replaced
mod xml;
mod xml_scan;
// the matchers its scanner shares, from the port it replaced
mod yaml;
mod yaml_scan;
mod zig;

use std::mem::MaybeUninit;

use emit::Sink as _;
// ada-md's, not the API (REL-025)
#[doc(hidden)]
pub use emit::{Rule, Rules, Run};
pub use lang::Lang;
// ada-md's, not the API (REL-025)
#[doc(hidden)]
pub use lang::{ALIASES, FirstLine, IGNORED_SUFFIXES, first_line_syntaxes};
// a man page's headings, for ada's outline, and whether a text is one (X-188)
#[doc(hidden)]
pub use man::{Section as ManSection, is_page as is_man_page, sections as man_sections};
// a diff's files and hunks, for ada's lines in their file's language (X-174, X-176)
#[doc(hidden)]
pub use diff::{
    Header as DiffHeader, Hunk as DiffHunk, combined as diff_combined_hunk,
    context_section as diff_context_range, header as diff_header, hunk as diff_hunk,
};
use lisp::Dialect;

/// Bytes `start..end` of a line are kind `kind` of the line's language, whose scopes
/// [`Lang::scopes`] gives.
///
/// A `kind` is opaque: it means something only through [`Lang::scopes`] of the same language,
/// in the same version of this crate. Which kinds a language has, and what they're numbered,
/// changes whenever its lexer does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct Span {
    /// The span's first byte in the line.
    pub start: u32,
    /// The byte past the span's last one.
    pub end: u32,
    /// The span's kind, its scopes by [`Lang::scopes`].
    pub kind: u16,
}

/// What one line of a language leaves the next: an open string, an array or table still open.
/// Small and `Copy`, so a line's highlighting can start on any thread from the state before it.
/// A new block starts from `State::default()`.
///
/// A scanner keeps a stack of its contexts here, up to 14 levels (twice that
/// with the bytes beside them); nested deeper, the bottom ones are dropped. Others keep a word
/// of their own.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct State {
    levels: [u8; matcher::KEPT],
    /// A byte a level beside `levels`, for the scanners that keep one.
    withs: [u8; matcher::KEPT],
    depth: u8,
    /// A scanner's bits beside its stack ([`State::flags`]).
    arg: u16,
    /// Markdown's own, beside a fence's language's state in all the rest (X-222): no other
    /// language sets a byte here.
    host: [u8; 8],
}

impl State {
    /// A scanner's state kept as a word of its own, 0 at a block's start, in the bytes a stack
    /// would take.
    fn word(&self) -> u64 {
        let mut b = [0; 8];
        b.copy_from_slice(&self.levels[..8]);
        u64::from_le_bytes(b)
    }

    fn set_word(&mut self, word: u64) {
        self.levels[..8].copy_from_slice(&word.to_le_bytes());
    }

    /// A scanner's bits beside its stack: Java's SQL marker waiting for its string (phase 4).
    fn flags(&self) -> u16 {
        self.arg
    }

    fn set_flags(&mut self, flags: u16) {
        self.arg = flags;
    }

    /// The state a block of `lang` starts from where it isn't a file's first line, as a diff's
    /// hunk further down: markdown reads no front matter there.
    #[doc(hidden)]
    pub fn past_first_line(lang: Lang) -> State {
        let mut state = State::default();
        if lang == Lang::Markdown {
            state.host[0] = markdown::STARTED;
        }
        state
    }
}

/// Lex one `line`, without its newline, into `spans` (cleared first), after the lines before
/// it left `state`; `state` is left as this line leaves it. The spans come in order, don't
/// overlap, aren't empty, and start and end on characters of the line; bytes no span covers
/// are plain.
// one copy, called from each place that highlights; never inlined into those (ADR-40's size
// discipline)
#[inline(never)]
pub fn lex(lang: Lang, line: &str, state: &mut State, spans: &mut Vec<Span>) {
    scanner::<true>(lang)(line, state, spans);
}

/// As [`lex`], but the line's runs by theme rule pushed to `runs`, as a highlighter builds them
/// from its spans: a span's rule is `rules`' for its kind, a gap between spans is
/// [`Rule::NONE`]'s, a run joins the one before where their rules are the same, a line where no
/// rule is met has no runs, and one where one is ends at the line's end. `spans` is scratch
/// space. Rust's scan writes the runs itself (X-068), as the line-format engine's do (X-069),
/// JSON's, TOML's and XML's (X-072), X-074's carried scans (Java's, C#'s, Kotlin's,
/// TypeScript's, Python's, the Lisp engine's, Clojure's), X-075's (Go's, Lua's, SCSS's,
/// bash's), HTML's (X-076, its embeds' spans read into them), Makefile's (X-095, a shell
/// region's laid spans read into them) and Diff's (X-163); any other language's spans (SQL's,
/// whose run writes ran slower in ada in X-075 and X-076) are read into them.
#[doc(hidden)]
#[inline(never)]
pub fn lex_runs(
    lang: Lang,
    line: &str,
    state: &mut State,
    spans: &mut Vec<Span>,
    rules: &mut dyn Rules,
    runs: &mut Vec<Run>,
) {
    if let Some((_, scan)) = carried_runs(lang) {
        spans.clear();
        return scan(line.as_bytes(), state, &mut Out::new(spans), rules, runs);
    }
    if let Some(lines) = run_lines(lang) {
        // the block's loop on the one line, the scan's one copy (X-050)
        spans.clear();
        lines(
            line,
            1,
            state,
            (spans, &mut String::new()),
            None,
            rules,
            runs,
            None,
        );
        return;
    }
    scanner::<false>(lang)(line, state, spans);
    emit::runs_of(line.len(), spans, &mut emit::Table::new(rules), runs);
}

/// `text`, a line of `lang`, lexed from `state` for the state it leaves alone, its runs
/// dropped: a guest's line on a sink that doesn't write its runs, so that both sinks leave the
/// same state (X-189's fences, X-191's Perl here-documents and POD regions). On the run copy, as
/// the run sink lexes it, so a host holds no span copy of its guests.
pub(crate) fn lex_state(lang: Lang, text: &str, state: &mut State) {
    /// Rules that color nothing.
    struct Plain;

    impl Rules for Plain {
        fn table(&self) -> &[Rule] {
            &[]
        }

        fn resolve(&mut self, _: u16) -> Rule {
            Rule(Rule::NONE)
        }
    }

    std::thread_local! {
        static SCRATCH: std::cell::RefCell<(Vec<Span>, Vec<Run>)> =
            const { std::cell::RefCell::new((Vec::new(), Vec::new())) };
    }
    let (mut spans, mut runs) = SCRATCH.with(|c| std::mem::take(&mut *c.borrow_mut()));
    lex_runs(lang, text, state, &mut spans, &mut Plain, &mut runs);
    runs.clear();
    SCRATCH.with(|c| *c.borrow_mut() = (spans, runs));
}

/// Lex up to `max` of `text`'s lines from `state`, each as [`lex`] lexes it, calling `each`
/// after each with the line and its spans. A line ends at a `\n`, a `\r` before it dropped;
/// `prep` may write a line's replacement into `buf` and return true, and the replacement is
/// lexed and handed to `each` in its place. Returns where the lines left start, or `None` once
/// `text`'s last line (one without a `\n`) is done. The language's scanner is found once a
/// call, not once a line (HL-006).
#[doc(hidden)]
#[inline]
pub fn lex_lines(
    lang: Lang,
    text: &str,
    max: usize,
    state: &mut State,
    (spans, buf): (&mut Vec<Span>, &mut String),
    prep: impl FnMut(&str, &mut String) -> bool,
    each: impl FnMut(&str, &[Span]),
) -> Option<usize> {
    let (mut prep, mut each) = (prep, each);
    if let Some(block) = carried::<true>(lang) {
        // a carried scanner's: one scan across the lines, through one loop (X-067)
        return block(state, spans, &mut |c| {
            split_lines(text, max, buf, &mut prep, |l| each(l, c.next(l.as_bytes())))
        });
    }
    let scan = scanner::<true>(lang);
    split_lines(text, max, buf, prep, |l| {
        scan(l, state, spans);
        each(l, spans);
    })
}

/// A line's replacement before it's lexed, as [`lex_lines`]' `prep`: written into the buffer,
/// true when it was. A plain function, so that a carried scan's loop is compiled with the scan
/// (X-086).
#[doc(hidden)]
pub type Prep = fn(&str, &mut String) -> bool;

/// As [`lex_lines`], but each line's runs by theme rule pushed to `runs`, as [`lex_runs`]
/// pushes them, and where the line's runs end (`runs`' length) pushed to `ends`; a line is
/// replaced by `prep`'s where it has one.
#[doc(hidden)]
#[allow(clippy::too_many_arguments)]
pub fn lex_lines_runs(
    lang: Lang,
    text: &str,
    max: usize,
    state: &mut State,
    (spans, buf): (&mut Vec<Span>, &mut String),
    prep: Option<Prep>,
    rules: &mut dyn Rules,
    runs: &mut Vec<Run>,
    ends: &mut Vec<u32>,
) -> Option<usize> {
    if let Some((block, _)) = carried_runs(lang) {
        // a carried scan writing the runs (X-068, X-074), the loop compiled with it (X-086)
        let mut lines = RunLines {
            text,
            max,
            buf,
            prep,
            ends,
        };
        return block(state, spans, rules, runs, &mut lines);
    }
    if let Some(lines) = run_lines(lang) {
        // a run scanner's line inline in a loop of its own (X-050)
        return lines(
            text,
            max,
            state,
            (spans, buf),
            prep,
            rules,
            runs,
            Some(ends),
        );
    }
    if let Some(block) = carried::<false>(lang) {
        let mut t = emit::Table::new(rules);
        return block(state, spans, &mut |c| {
            split_lines(text, max, buf, prepped(prep), |l| {
                ends.push(run_count(emit::runs_of(
                    l.len(),
                    c.next(l.as_bytes()),
                    &mut t,
                    runs,
                )));
            })
        });
    }
    let scan = scanner::<false>(lang);
    lines_scanned(
        scan,
        text,
        max,
        state,
        (spans, buf),
        prep,
        rules,
        runs,
        ends,
    )
}

// [`lex_lines_runs`]' paths whose loops would be inline in it each a function of their own
// (X-073): each on its own registers, so that a path added or changed doesn't move another's
// per-line code (+7 instructions a line on YAML's when Makefile joined `carried`'s table)

/// A run scanner's line ([`run_lines`]' languages) as its block's loop inlines it ([`lines_run`]),
/// the scan's one copy.
pub(crate) trait LineScan {
    fn scan(b: &[u8], state: &mut State, out: &mut Out, k: &mut emit::Runs);
}

/// [`lex_lines_runs`] on a run scanner: a line at a time on one run sink, opened once a block
/// (X-069), the scan's line inline in the loop (X-050): called through a table of line functions
/// a line, its state's word went through memory and its registers were saved and restored
/// each line (`.env` −4.1% instructions, +6.7 / +6.2% in ada). With no `ends`, [`lex_runs`]'
/// one line: `text` lexed whole, as it is, so that the scan has one copy, this one.
#[inline(never)]
#[allow(clippy::too_many_arguments)]
fn lines_run<S: LineScan>(
    text: &str,
    max: usize,
    state: &mut State,
    (spans, buf): (&mut Vec<Span>, &mut String),
    prep: Option<Prep>,
    rules: &mut dyn Rules,
    runs: &mut Vec<Run>,
    mut ends: Option<&mut Vec<u32>>,
) -> Option<usize> {
    let mut k = emit::Runs::new(rules, runs);
    let mut out = Out::new(spans);
    let one = ends.is_none();
    let mut prep = prepped(prep);
    let mut nl = Newlines::new(text.as_bytes());
    let mut p = 0;
    for _ in 0..max {
        // split_lines' loop, but for the one line
        let e = if one { text.len() } else { nl.next() };
        let line = if one { text } else { line_to(text, p, e) };
        let l = if prep(line, buf) { buf.as_str() } else { line };
        k.start_line();
        S::scan(l.as_bytes(), state, &mut out, &mut k);
        let n = k.end_line(l.len());
        if let Some(ends) = ends.as_deref_mut() {
            ends.push(run_count(n));
        }
        if e == text.len() {
            return None;
        }
        p = e + 1;
    }
    Some(p)
}

/// [`lines_run`] as [`run_lines`] hands it out.
type RunLinesOf = fn(
    &str,
    usize,
    &mut State,
    (&mut Vec<Span>, &mut String),
    Option<Prep>,
    &mut dyn Rules,
    &mut Vec<Run>,
    Option<&mut Vec<u32>>,
) -> Option<usize>;

/// `lang`'s block on a scan that writes runs a line at a time, its line inline in the loop
/// (X-050), for [`lex_runs`]' one line too: the line-format engine's (X-069), JSON's, TOML's and
/// XML's (X-072; YAML's ran 1–2% slower in ada, X-072), Dockerfile's (X-074), Makefile's (X-095;
/// X-075's SQL and log lexer ran slower in ada, and X-076's SQL again, on its own and lent its
/// hosts' run sink: the span read it saved, a tight loop, cost less than a table lookup a token),
/// Diff's (X-163: X-074's, a table call a line, ran 3–4% slower in ada, its span API 10% slower
/// alone; inline here, +49% with its scan by first byte). The carried scans' runs come from
/// [`carried_runs`] (Rust's, X-068, X-073; X-074's).
#[inline(always)]
fn run_lines(lang: Lang) -> Option<RunLinesOf> {
    Some(match lang {
        Lang::Ini => lines_run::<ini::RunLine>,
        Lang::Properties => lines_run::<properties::RunLine>,
        Lang::DotEnv => lines_run::<dotenv::RunLine>,
        Lang::GitIgnore => lines_run::<git::IgnoreLine>,
        Lang::GitAttributes => lines_run::<git::AttributesLine>,
        Lang::GitMailmap => lines_run::<git::MailmapLine>,
        Lang::GitLink => lines_run::<git::LinkLine>,
        Lang::GitConfig => lines_run::<git_config::RunLine>,
        Lang::Fstab => lines_run::<fstab::RunLine>,
        Lang::PkgConfig => lines_run::<pkgconfig::RunLine>,
        Lang::CMakeCache => lines_run::<cmake_cache::RunLine>,
        Lang::KnownHosts => lines_run::<known_hosts::RunLine>,
        Lang::SshConfig => lines_run::<ssh_config::RunLine>,
        Lang::SshdConfig => lines_run::<ssh_config::SshdRunLine>,
        Lang::Crontab => lines_run::<crontab::RunLine>,
        Lang::Nginx => lines_run::<nginx::RunLine>,
        Lang::Json => lines_run::<json::RunLine>,
        Lang::Toml => lines_run::<toml_scan::RunLine>,
        Lang::Xml => lines_run::<xml_scan::RunLine>,
        Lang::Dockerfile => lines_run::<dockerfile::RunLine>,
        Lang::Makefile => lines_run::<bash::MakeRunLine>,
        Lang::Diff => lines_run::<diff::RunLine>,
        Lang::Manpage => lines_run::<man::RunLine>,
        Lang::Markdown => lines_run::<markdown::RunLine>,
        _ => return None,
    })
}

/// [`lex_lines_runs`] on a line's scanner, its spans read into runs.
#[inline(never)]
#[allow(clippy::too_many_arguments)]
fn lines_scanned(
    scan: Scanner,
    text: &str,
    max: usize,
    state: &mut State,
    (spans, buf): (&mut Vec<Span>, &mut String),
    prep: Option<Prep>,
    rules: &mut dyn Rules,
    runs: &mut Vec<Run>,
    ends: &mut Vec<u32>,
) -> Option<usize> {
    let mut t = emit::Table::new(rules);
    split_lines(text, max, buf, prepped(prep), |l| {
        scan(l, state, spans);
        ends.push(run_count(emit::runs_of(l.len(), spans, &mut t, runs)));
    })
}

/// [`lex_lines_runs`]' `prep` as [`split_lines`] takes it: a line without one is lexed as it is.
#[inline(always)]
fn prepped(prep: Option<Prep>) -> impl FnMut(&str, &mut String) -> bool {
    move |l, buf| prep.is_some_and(|p| p(l, buf))
}

/// Where a line's runs end, as [`lex_lines_runs`] pushes it to `ends`.
#[inline(always)]
fn run_count(n: usize) -> u32 {
    // a run is a byte or more of the text, so this takes a block of over 4 GiB
    u32::try_from(n).expect("a block of under 2³² runs")
}

/// A block's lines as a carried scan writing runs lexes them ([`lex_lines_runs`]): up to `max`
/// of `text`'s lines, each `prep`'d, where its runs end pushed to `ends`. The loop is compiled
/// with each scan ([`RunLines::pass`], X-086), so a line is no table call and the scan's `next`
/// is inline in it; the loop was in the caller's crate, the scan called a line through
/// [`CarryRuns`]' table (X-073).
pub(crate) struct RunLines<'t, 'a> {
    text: &'t str,
    max: usize,
    buf: &'a mut String,
    prep: Option<Prep>,
    ends: &'a mut Vec<u32>,
}

impl RunLines<'_, '_> {
    /// The lines lexed on `c`, a scan opened for the block: where the lines left start, as
    /// [`lex_lines`] returns it.
    #[inline(always)]
    pub(crate) fn pass(&mut self, c: &mut impl CarryRuns) -> Option<usize> {
        let ends = &mut *self.ends;
        split_lines(self.text, self.max, self.buf, prepped(self.prep), |l| {
            ends.push(run_count(c.next(l.as_bytes())));
        })
    }
}

/// A block's lines as a host of other languages' whole lines takes them (X-198: a `.vue` file's
/// `<script>`): a stretch on the host's scan, then one on another scanner's own block.
impl<'t> RunLines<'t, '_> {
    /// [`RunLines::pass`] to the line after which `done` says the next ones are another scan's:
    /// where the lines left start.
    #[inline(always)]
    pub(crate) fn pass_until<C: CarryRuns>(
        &mut self,
        c: &mut C,
        done: impl Fn(&C) -> bool,
    ) -> Option<usize> {
        let mut nl = Newlines::new(self.text.as_bytes());
        let mut prep = prepped(self.prep);
        let mut p = 0;
        for _ in 0..self.max {
            let e = nl.next();
            let line = line_to(self.text, p, e);
            let l = if prep(line, self.buf) {
                self.buf.as_str()
            } else {
                line
            };
            self.ends.push(run_count(c.next(l.as_bytes())));
            if e == self.text.len() {
                return None;
            }
            p = e + 1;
            if done(c) {
                break;
            }
        }
        Some(p)
    }

    /// [`RunLines::pass_until`] for a host whose stretches are a few lines (X-200: a message's
    /// headers between two bodies): each line's end looked for from its start, where
    /// [`Newlines`] finds 2 KB of them ahead, dropped at the stretch's end (11% of HTTP's
    /// cycles in ada).
    #[inline(always)]
    pub(crate) fn pass_few<C: CarryRuns>(
        &mut self,
        c: &mut C,
        done: impl Fn(&C) -> bool,
    ) -> Option<usize> {
        let mut prep = prepped(self.prep);
        let n = self.text.len();
        let mut p = 0;
        for _ in 0..self.max {
            let e = prim::find_in(self.text.as_bytes(), p, n, *b"\n");
            let line = line_to(self.text, p, e);
            let l = if prep(line, self.buf) {
                self.buf.as_str()
            } else {
                line
            };
            self.ends.push(run_count(c.next(l.as_bytes())));
            if e == n {
                return None;
            }
            p = e + 1;
            if done(c) {
                break;
            }
        }
        Some(p)
    }

    /// The text the lines are of.
    pub(crate) fn text(&self) -> &'t str {
        self.text
    }

    /// The lines lexed on `lang`'s run scanner ([`run_lines`]): JSON's or XML's, an HTTP message's
    /// body's (X-200).
    pub(crate) fn run_lines(
        &mut self,
        lang: Lang,
        state: &mut State,
        spans: &mut Vec<Span>,
        rules: &mut dyn Rules,
        runs: &mut Vec<Run>,
    ) -> Option<usize> {
        let lines = match lang {
            Lang::Json => lines_run::<json::RunLine>,
            _ => lines_run::<xml_scan::RunLine>,
        };
        lines(
            self.text,
            self.max,
            state,
            (spans, &mut *self.buf),
            self.prep,
            rules,
            runs,
            Some(&mut *self.ends),
        )
    }

    /// How many lines are left to lex.
    pub(crate) fn left(&self) -> usize {
        self.max
    }

    /// The lines of `at..to` of the text alone (`to` a line's end), up to as many as are left to
    /// lex, handed to `f` as a block of their own; where the lines left start in the text, `None`
    /// once those lines are done.
    pub(crate) fn part(
        &mut self,
        (at, to): (usize, usize),
        f: impl FnOnce(&mut RunLines) -> Option<usize>,
    ) -> Option<usize> {
        let before = self.ends.len();
        let mut part = RunLines {
            text: &self.text[at..to],
            max: self.max,
            buf: &mut *self.buf,
            prep: self.prep,
            ends: &mut *self.ends,
        };
        let rest = f(&mut part);
        self.max -= self.ends.len() - before;
        rest.map(|p| at + p)
    }
}

/// [`lex_lines`]' loop: each of up to `max` lines split, `prep`'d and handed to `lex`.
#[inline(always)]
fn split_lines(
    text: &str,
    max: usize,
    buf: &mut String,
    mut prep: impl FnMut(&str, &mut String) -> bool,
    mut lex: impl FnMut(&str),
) -> Option<usize> {
    let mut nl = Newlines::new(text.as_bytes());
    let mut p = 0;
    for _ in 0..max {
        let e = nl.next();
        let line = line_to(text, p, e);
        lex(if prep(line, buf) { buf.as_str() } else { line });
        if e == text.len() {
            return None;
        }
        p = e + 1;
    }
    Some(p)
}

/// A scanner's scan kept across a block's lines (X-067, HL-006's stage B in X-066's shape): its
/// stack and what a line hands the next stay where they are, a line resets only what a line
/// starts with, and a [`State`] is read once at the block's start and made once at its end.
/// Each line ends as a state's save and load would leave it (past the levels a state holds, the
/// bottom ones dropped), so a block lexes as its lines do one at a time.
pub(crate) trait Carry {
    /// `b`, the block's next line, lexed on the scan as [`lex`] lexes it after the lines
    /// before: its spans.
    fn next(&mut self, b: &[u8]) -> &[Span];
}

/// A carried scanner's block: its scan opened from the state on the spans' vector, handed to
/// the loop (compiled in the caller's crate; the scanner's code is in this one, called through
/// [`Carry`]'s table), and the state left as the last line leaves it.
type Block = fn(
    &mut State,
    &mut Vec<Span>,
    &mut dyn FnMut(&mut dyn Carry) -> Option<usize>,
) -> Option<usize>;

/// As [`Carry`], a scan writing a line's runs by theme rule ([`emit::Runs`], X-068): Rust's
/// (X-073), X-074's and X-075's ([`carried_runs`]), each a line of [`RunLines::pass`]' loop,
/// compiled with the scan (X-086).
pub(crate) trait CarryRuns {
    /// `b`, the block's next line, lexed on the scan as [`lex_runs`] lexes it after the lines
    /// before, its runs pushed: where they end.
    fn next(&mut self, b: &[u8]) -> usize;
}

/// A carried scanner's block on a run sink ([`CarryRuns`]), as [`Block`] on the spans: the runs
/// pushed to the vector by the rules, its lines' loop compiled with the scan ([`RunLines`]).
type RunBlock =
    fn(&mut State, &mut Vec<Span>, &mut dyn Rules, &mut Vec<Run>, &mut RunLines) -> Option<usize>;

/// A carried scanner's line on a run sink, as [`lex_runs`] calls it.
type LineRuns = fn(&[u8], &mut State, &mut Out, &mut dyn Rules, &mut Vec<Run>);

/// `lang`'s block and line on a carried scan that writes runs: Rust's (X-068, X-073), X-074's
/// (Java's, C#'s, Kotlin's, TypeScript's and TSX's, Python's, the Lisp engine's and Clojure's),
/// X-075's (Go's, Lua's, SCSS's, bash's: since X-094 its one copy of the scan, which its span
/// API and Makefile's recipes read back as spans; SQL's span copy stays in ada for its hosts', so
/// its runs are read from its spans, and PowerShell's ran no faster), X-057's (C++'s and C's),
/// and CSS's since X-125 (its scanner of ada's own; HTML's embeds call its span copy on HTML's
/// sink).
#[inline(always)]
fn carried_runs(lang: Lang) -> Option<(RunBlock, LineRuns)> {
    Some(match lang {
        Lang::Rust => (rust::block_runs, rust::line_runs),
        Lang::Java => (java::block_runs, java::line_runs),
        Lang::CSharp => (cs::block_runs, cs::line_runs),
        Lang::Kotlin => (kotlin::block_runs, kotlin::line_runs),
        Lang::TypeScript => (typescript::block_runs, typescript::line_runs),
        Lang::TypeScriptReact => (typescript::block_runs_tsx, typescript::line_runs_tsx),
        Lang::Python => (python::block_runs, python::line_runs),
        Lang::Lisp => (lisp::block_runs_common, lisp::line_runs_common),
        Lang::EmacsLisp => (lisp::block_runs_emacs, lisp::line_runs_emacs),
        Lang::Scheme => (lisp::block_runs_scheme, lisp::line_runs_scheme),
        Lang::Racket => (lisp::block_runs_racket, lisp::line_runs_racket),
        Lang::Clojure => (lisp::clojure::block_runs, lisp::clojure::line_runs),
        Lang::Go => (go::block_runs, go::line_runs),
        Lang::X86Asm => (asm::block_runs, asm::line_runs),
        Lang::ArmAsm => (asm::block_runs_arm, asm::line_runs_arm),
        Lang::RiscvAsm => (asm::block_runs_riscv, asm::line_runs_riscv),
        Lang::MipsAsm => (asm::block_runs_mips, asm::line_runs_mips),
        Lang::Z80Asm => (asm::block_runs_z80, asm::line_runs_z80),
        Lang::Mos6502Asm => (asm::block_runs_6502, asm::line_runs_6502),
        Lang::M68kAsm => (asm::block_runs_68k, asm::line_runs_68k),
        Lang::Lua => (lua::block_runs, lua::line_runs),
        Lang::Php => (php::block_runs, php::line_runs),
        Lang::Swift => (swift::block_runs, swift::line_runs),
        Lang::CMake => (cmake::block_runs, cmake::line_runs),
        Lang::Terraform => (terraform::block_runs, terraform::line_runs),
        Lang::Nix => (nix::block_runs, nix::line_runs),
        Lang::Scala => (scala::block_runs, scala::line_runs),
        Lang::Groovy => (groovy::block_runs, groovy::line_runs),
        Lang::Dart => (dart::block_runs, dart::line_runs),
        Lang::Perl => (perl::block_runs, perl::line_runs),
        Lang::R => (r::block_runs, r::line_runs),
        Lang::Zig => (zig::block_runs, zig::line_runs),
        Lang::Protobuf => (proto::block_runs, proto::line_runs),
        Lang::TextProto => (proto::block_runs_text, proto::line_runs_text),
        Lang::Vue => (sfc::block_runs_vue, sfc::line_runs_vue),
        Lang::Svelte => (sfc::block_runs_svelte, sfc::line_runs_svelte),
        Lang::Http => (http::block_runs, http::line_runs),
        Lang::GraphQL => (graphql::block_runs, graphql::line_runs),
        Lang::Fish => (fish::block_runs, fish::line_runs),
        Lang::Batch => (batch::block_runs, batch::line_runs),
        Lang::Awk => (awk::block_runs, awk::line_runs),
        Lang::Jq => (jq::block_runs, jq::line_runs),
        Lang::Haskell => (haskell::block_runs, haskell::line_runs),
        Lang::LiterateHaskell => (haskell::lhs::block_runs, haskell::lhs::line_runs),
        Lang::Elixir => (elixir::block_runs, elixir::line_runs),
        Lang::Ruby => (ruby::block_runs, ruby::line_runs),
        Lang::Scss => (css::own::scss_block_runs, css::own::scss_line_runs),
        Lang::Css => (css::own::block_runs, css::own::line_runs),
        Lang::Bash => (bash::block_runs, bash::line_runs),
        Lang::Cpp => (cc::block_runs, cc::line_runs),
        Lang::C => (cc::block_runs_c, cc::line_runs_c),
        Lang::ObjC => (cc::block_runs_objc, cc::line_runs_objc),
        Lang::ObjCpp => (cc::block_runs_objcpp, cc::line_runs_objcpp),
        Lang::JavaScript => (javascript::block_runs, javascript::line_runs),
        Lang::Html => (html::block_runs, html::line_runs),
        _ => return None,
    })
}

/// `lang`'s block on a carried scan, where it has one. Without `SPANS`, the run API's table,
/// the languages whose scans write runs are none, as in [`scanner`]: XML's runs are a line at a
/// time on [`run_lines`]' path, all its lines hand on being a word.
#[inline(always)]
fn carried<const SPANS: bool>(lang: Lang) -> Option<Block> {
    Some(match lang {
        Lang::Rust if SPANS => rust::block,
        Lang::Kotlin if SPANS => kotlin::block,
        Lang::Java if SPANS => java::block,
        Lang::Python if SPANS => python::block,
        Lang::Go if SPANS => go::block,
        Lang::X86Asm if SPANS => asm::block,
        Lang::ArmAsm if SPANS => asm::block_arm,
        Lang::RiscvAsm if SPANS => asm::block_riscv,
        Lang::MipsAsm if SPANS => asm::block_mips,
        Lang::Z80Asm if SPANS => asm::block_z80,
        Lang::Mos6502Asm if SPANS => asm::block_6502,
        Lang::M68kAsm if SPANS => asm::block_68k,
        Lang::CSharp if SPANS => cs::block,
        Lang::TypeScript if SPANS => typescript::block,
        Lang::TypeScriptReact if SPANS => typescript::block_tsx,
        Lang::JavaScript if SPANS => javascript::block,
        Lang::Cpp if SPANS => cc::block,
        Lang::C if SPANS => cc::block_c,
        Lang::ObjC if SPANS => cc::block_objc,
        Lang::ObjCpp if SPANS => cc::block_objcpp,
        Lang::Bash if SPANS => bash::block,
        Lang::Lua if SPANS => lua::block,
        Lang::Php if SPANS => php::block,
        Lang::Swift if SPANS => swift::block,
        Lang::CMake if SPANS => cmake::block,
        Lang::Terraform if SPANS => terraform::block,
        Lang::Nix if SPANS => nix::block,
        Lang::Scala if SPANS => scala::block,
        Lang::Groovy if SPANS => groovy::block,
        Lang::Dart if SPANS => dart::block,
        Lang::Perl if SPANS => perl::block,
        Lang::R if SPANS => r::block,
        Lang::Zig if SPANS => zig::block,
        Lang::Protobuf if SPANS => proto::block,
        Lang::TextProto if SPANS => proto::block_text,
        Lang::Vue if SPANS => sfc::block_vue,
        Lang::Svelte if SPANS => sfc::block_svelte,
        Lang::Http if SPANS => http::block,
        Lang::GraphQL if SPANS => graphql::block,
        Lang::Fish if SPANS => fish::block,
        Lang::Batch if SPANS => batch::block,
        Lang::Awk if SPANS => awk::block,
        Lang::Jq if SPANS => jq::block,
        Lang::Haskell if SPANS => haskell::block,
        Lang::LiterateHaskell if SPANS => haskell::lhs::block,
        Lang::Elixir if SPANS => elixir::block,
        Lang::Ruby if SPANS => ruby::block,
        Lang::PowerShell => powershell::block,
        Lang::Css if SPANS => css::own::block,
        Lang::Scss if SPANS => css::own::scss_block,
        Lang::Html if SPANS => html::block,
        Lang::Xml if SPANS => xml_scan::block,
        Lang::Lisp if SPANS => lisp::block_common,
        Lang::EmacsLisp if SPANS => lisp::block_emacs,
        Lang::Scheme if SPANS => lisp::block_scheme,
        Lang::Racket if SPANS => lisp::block_racket,
        Lang::Clojure if SPANS => lisp::clojure::block,
        _ => return None,
    })
}

/// `b` as a scan's line for one [`Carry::next`], which sets the scan's line back to an empty
/// one before it returns.
///
/// # Safety
///
/// The scan holding the slice drops it before `b`'s borrow ends.
#[inline(always)]
unsafe fn line_for<'b>(b: &[u8]) -> &'b [u8] {
    // SAFETY: the caller's
    unsafe { &*std::ptr::from_ref(b) }
}

/// The line of `text` from `p` (0 or just past a `\n`) to `e` (the next `\n`, or `text`'s
/// end), a `\r` before its `\n` dropped.
#[inline(always)]
fn line_to(text: &str, p: usize, e: usize) -> &str {
    debug_assert!(p <= e && e <= text.len());
    // SAFETY: `p` is 0 or just past a `\n`, and `e` at a `\n` or the end, `p <= e`
    // ([`Newlines::next`]): a `\n` is a character of its own, so both ends are on characters
    // of `text`
    let line = unsafe { text.get_unchecked(p..e) };
    line.strip_suffix('\r').unwrap_or(line)
}

/// A refill stops once more than this many `\n`s are held.
const NL_FULL: usize = 128;
/// How many `\n`s [`Newlines`] holds: past [`NL_FULL`], a step adding up to 64.
const NL_HELD: usize = NL_FULL + 64;
/// The 64-byte steps a refill takes at most: a fixed count on ordinary text, so its loop's exit
/// predicts.
const NL_STEPS: usize = 32;

/// A block's `\n`s, found 64 bytes a step a stretch ahead of its lines ([`split_lines`], X-087):
/// a line's end is the next one taken from the buffer. A search a line from the line's start
/// ended on a branch whose step count the line's length set, missed on most lines (35–40% of
/// Rust's per-line cycles and misses). Hidden public for ada's diff reading, which splits its
/// lines itself (X-175).
#[doc(hidden)]
pub struct Newlines<'t> {
    b: &'t [u8],
    /// Where the search has reached: every `\n` before it is held or taken.
    at: usize,
    /// Where the held `\n`s' offsets count from.
    base: usize,
    /// The `\n`s found, `ends[taken..held]` not yet taken, at `base` plus each.
    ends: [MaybeUninit<u32>; NL_HELD],
    taken: usize,
    held: usize,
}

impl<'t> Newlines<'t> {
    #[inline(always)]
    pub fn new(b: &'t [u8]) -> Self {
        Newlines {
            b,
            at: 0,
            base: 0,
            ends: [MaybeUninit::uninit(); NL_HELD],
            taken: 0,
            held: 0,
        }
    }

    /// The next `\n` past the last one taken, or `b`'s end past the last.
    #[inline(always)]
    #[allow(clippy::should_implement_trait)]
    pub fn next(&mut self) -> usize {
        if self.taken == self.held && !self.refill() {
            return self.b.len();
        }
        // SAFETY: `taken < held`, and `refill` wrote `ends[..held]`
        let e = unsafe { self.ends.get_unchecked(self.taken).assume_init() };
        self.taken += 1;
        self.base + e as usize
    }

    /// The next stretch's `\n`s held, up to [`NL_STEPS`] steps or past [`NL_FULL`] found: false at
    /// `b`'s end with none left.
    #[inline(never)]
    fn refill(&mut self) -> bool {
        let b = self.b;
        loop {
            if self.at >= b.len() {
                return false;
            }
            let base = self.at;
            let mut at = base;
            let mut held = 0;
            // the steps that read 64 of `b`'s bytes, a fixed count but where `\n`s crowd
            let full = ((b.len() - at) / 64).min(NL_STEPS);
            let mut steps = 0;
            while steps < full && held <= NL_FULL {
                // SAFETY: `at + 64 <= b.len()`, from `full`
                let c = unsafe { &*b.as_ptr().add(at).cast::<[u8; 64]>() };
                // an offset under `NL_STEPS * 64`
                held = self.hold(prim::newlines64(c), (at - base) as u32, held);
                at += 64;
                steps += 1;
            }
            if steps == full && full < NL_STEPS && held <= NL_FULL && at < b.len() {
                // the tail, under 64 bytes, on a copy
                let mut c = [0; 64];
                c[..b.len() - at].copy_from_slice(&b[at..]);
                held = self.hold(prim::newlines64(&c), (at - base) as u32, held);
                at = b.len();
            }
            (self.at, self.base, self.taken, self.held) = (at, base, 0, held);
            if held != 0 {
                return true;
            }
        }
    }

    /// A step's `\n`s, `m` and their count `n`, held past the `held` already, at `off` from
    /// the base: how many are held now.
    #[inline(always)]
    fn hold(&mut self, (m, n): (u64, usize), off: u32, held: usize) -> usize {
        // four written whatever the count (most steps hold up to four: 94–98% of the code
        // lists'), so the loop's exit doesn't depend on it (simdjson's flattening); garbage past
        // `n` is overwritten or never read, so the bit or-ed in only spares `trailing_zeros`
        // its zero case
        let mut m = m;
        let mut w = held;
        for _ in 0..4 {
            self.ends[w] = MaybeUninit::new(off + (m | 1 << 63).trailing_zeros());
            m &= m.wrapping_sub(1);
            w += 1;
        }
        while m != 0 {
            self.ends[w] = MaybeUninit::new(off + m.trailing_zeros());
            m &= m - 1;
            w += 1;
        }
        held + n
    }
}

/// One line's lexer, as [`lex`] calls it.
type Scanner = fn(&str, &mut State, &mut Vec<Span>);

/// `lang`'s lexer: its scanner behind the spans' [`Out`]. Without `SPANS`, the run API's table,
/// the languages whose scans write runs ([`carried_runs`]'; [`run_lines`]', X-069, X-072) are
/// none, so that a highlighter on runs doesn't carry their span scans.
#[inline(always)]
fn scanner<const SPANS: bool>(lang: Lang) -> Scanner {
    macro_rules! out {
        ($f:expr) => {
            |l: &str, s: &mut State, v: &mut Vec<Span>| {
                v.clear();
                $f(l.as_bytes(), s, &mut Out::new(v))
            }
        };
    }
    match lang {
        Lang::Ini
        | Lang::Properties
        | Lang::DotEnv
        | Lang::GitIgnore
        | Lang::GitAttributes
        | Lang::GitMailmap
        | Lang::GitLink
        | Lang::GitConfig
        | Lang::Fstab
        | Lang::PkgConfig
        | Lang::CMakeCache
        | Lang::KnownHosts
        | Lang::SshConfig
        | Lang::SshdConfig
        | Lang::Crontab
        | Lang::Nginx
            if !SPANS =>
        {
            |_, _, _| unreachable!("a line format's runs come from its own scan")
        }
        // the carried scans' runs come from their run copies (`carried_runs`, which both run
        // paths try first): their span arms dead there, said so, so the span copies stay out of
        // ada's binary however LLVM inlines (X-171: C's, C++'s, CSS's and JavaScript's came back
        // into it, +370 KB, when assembly's scans joined the tables)
        Lang::C
        | Lang::Cpp
        | Lang::ObjC
        | Lang::ObjCpp
        | Lang::Css
        | Lang::JavaScript
        | Lang::TypeScript
        | Lang::Lisp
        | Lang::EmacsLisp
        | Lang::Scheme
        | Lang::Racket
            if !SPANS =>
        {
            |_, _, _| unreachable!("a carried scan's runs come from its run copy")
        }
        Lang::Log => |l, _, v| logs::tokens(l, v),
        Lang::Json if !SPANS => |_, _, _| unreachable!("JSON's runs come from its own scan"),
        Lang::Json => |l, s, v| {
            // the only state a JSON line hands on: a `/* */` comment left open
            let mut comment = s.word() != 0;
            json::tokens(l, &mut comment, v);
            s.set_word(u64::from(comment));
        },
        Lang::Dockerfile if !SPANS => {
            |_, _, _| unreachable!("Dockerfile's runs come from its own scan")
        }
        Lang::Diff if !SPANS => |_, _, _| unreachable!("Diff's runs come from its own scan"),
        Lang::Diff => |l, _, v| {
            v.clear();
            diff::line(l.as_bytes(), &mut Out::new(v));
        },
        Lang::Manpage if !SPANS => {
            |_, _, _| unreachable!("a man page's runs come from its own scan")
        }
        Lang::Manpage => out!(man::line),
        Lang::Markdown if !SPANS => {
            |_, _, _| unreachable!("markdown's runs come from its own scan")
        }
        Lang::Markdown => out!(markdown::line),
        Lang::Ini => out!(ini::line),
        Lang::Toml if !SPANS => |_, _, _| unreachable!("TOML's runs come from its own scan"),
        Lang::Toml => out!(toml_scan::line),
        Lang::Yaml => out!(yaml_scan::line),
        Lang::Xml if !SPANS => |_, _, _| unreachable!("XML's runs come from its own scan"),
        Lang::Xml => out!(xml_scan::line),
        Lang::Rust if !SPANS => |_, _, _| unreachable!("Rust's runs come from its own scan"),
        Lang::Rust => out!(rust::line),
        Lang::Kotlin if !SPANS => |_, _, _| unreachable!("Kotlin's runs come from its own scan"),
        Lang::Kotlin => out!(kotlin::line),
        Lang::Java if !SPANS => |_, _, _| unreachable!("Java's runs come from its own scan"),
        Lang::Java => out!(java::line),
        Lang::Cpp => out!(cc::line),
        Lang::C => out!(cc::line_c),
        Lang::ObjC => out!(cc::line_objc),
        Lang::ObjCpp => out!(cc::line_objcpp),
        Lang::CMakeCHeader => out!(cc::line_cmake_c),
        Lang::CMakeCppHeader => out!(cc::line_cmake_cpp),
        Lang::CSharp if !SPANS => |_, _, _| unreachable!("C#'s runs come from its own scan"),
        Lang::CSharp => out!(cs::line),
        Lang::Go if !SPANS => |_, _, _| unreachable!("Go's runs come from its own scan"),
        Lang::Go => out!(go::line),
        Lang::X86Asm if !SPANS => |_, _, _| unreachable!("assembly's runs come from its own scan"),
        Lang::X86Asm => out!(asm::line),
        Lang::ArmAsm if !SPANS => |_, _, _| unreachable!("assembly's runs come from its own scan"),
        Lang::ArmAsm => out!(asm::line_arm),
        Lang::RiscvAsm if !SPANS => {
            |_, _, _| unreachable!("assembly's runs come from its own scan")
        }
        Lang::RiscvAsm => out!(asm::line_riscv),
        Lang::MipsAsm if !SPANS => |_, _, _| unreachable!("assembly's runs come from its own scan"),
        Lang::MipsAsm => out!(asm::line_mips),
        Lang::Z80Asm if !SPANS => |_, _, _| unreachable!("assembly's runs come from its own scan"),
        Lang::Z80Asm => out!(asm::line_z80),
        Lang::Mos6502Asm if !SPANS => {
            |_, _, _| unreachable!("assembly's runs come from its own scan")
        }
        Lang::Mos6502Asm => out!(asm::line_6502),
        Lang::M68kAsm if !SPANS => |_, _, _| unreachable!("assembly's runs come from its own scan"),
        Lang::M68kAsm => out!(asm::line_68k),
        Lang::Python if !SPANS => |_, _, _| unreachable!("Python's runs come from its own scan"),
        Lang::Python => out!(python::line),
        Lang::Lua if !SPANS => |_, _, _| unreachable!("Lua's runs come from its own scan"),
        Lang::Lua => out!(lua::line),
        Lang::Php if !SPANS => |_, _, _| unreachable!("PHP's runs come from its own scan"),
        Lang::Php => out!(php::line),
        Lang::Swift if !SPANS => |_, _, _| unreachable!("Swift's runs come from its own scan"),
        Lang::Swift => out!(swift::line),
        Lang::CMake if !SPANS => |_, _, _| unreachable!("CMake's runs come from its own scan"),
        Lang::CMake => out!(cmake::line),
        Lang::Terraform if !SPANS => {
            |_, _, _| unreachable!("Terraform's runs come from its own scan")
        }
        Lang::Terraform => out!(terraform::line),
        Lang::Nix if !SPANS => |_, _, _| unreachable!("Nix's runs come from its own scan"),
        Lang::Nix => out!(nix::line),
        Lang::Scala if !SPANS => |_, _, _| unreachable!("Scala's runs come from its own scan"),
        Lang::Scala => out!(scala::line),
        Lang::Groovy if !SPANS => |_, _, _| unreachable!("Groovy's runs come from its own scan"),
        Lang::Groovy => out!(groovy::line),
        Lang::Dart if !SPANS => |_, _, _| unreachable!("Dart's runs come from its own scan"),
        Lang::Dart => out!(dart::line),
        Lang::Perl if !SPANS => |_, _, _| unreachable!("Perl's runs come from its own scan"),
        Lang::Perl => out!(perl::line),
        Lang::R if !SPANS => |_, _, _| unreachable!("R's runs come from its own scan"),
        Lang::R => out!(r::line),
        Lang::Zig if !SPANS => |_, _, _| unreachable!("Zig's runs come from its own scan"),
        Lang::Zig => out!(zig::line),
        Lang::Protobuf | Lang::TextProto if !SPANS => {
            |_, _, _| unreachable!("Protocol Buffers' runs come from its own scan")
        }
        Lang::Protobuf => out!(proto::line),
        Lang::TextProto => out!(proto::line_text),
        Lang::Vue | Lang::Svelte if !SPANS => {
            |_, _, _| unreachable!("Vue's and Svelte's runs come from their own scan")
        }
        Lang::Vue => out!(sfc::line_vue),
        Lang::Svelte => out!(sfc::line_svelte),
        Lang::Http if !SPANS => |_, _, _| unreachable!("HTTP's runs come from its own scan"),
        Lang::Http => out!(http::line),
        Lang::GraphQL if !SPANS => |_, _, _| unreachable!("GraphQL's runs come from its own scan"),
        Lang::GraphQL => out!(graphql::line),
        Lang::Fish if !SPANS => |_, _, _| unreachable!("Fish's runs come from its own scan"),
        Lang::Fish => out!(fish::line),
        Lang::Batch if !SPANS => |_, _, _| unreachable!("Batch File's runs come from its own scan"),
        Lang::Batch => out!(batch::line),
        Lang::Awk if !SPANS => |_, _, _| unreachable!("AWK's runs come from its own scan"),
        Lang::Awk => out!(awk::line),
        Lang::Jq if !SPANS => |_, _, _| unreachable!("jq's runs come from its own scan"),
        Lang::Jq => out!(jq::line),
        Lang::Haskell if !SPANS => |_, _, _| unreachable!("Haskell's runs come from its own scan"),
        Lang::Haskell => out!(haskell::line),
        Lang::LiterateHaskell if !SPANS => {
            |_, _, _| unreachable!("Literate Haskell's runs come from its own scan")
        }
        Lang::LiterateHaskell => out!(haskell::lhs::line),
        Lang::Elixir if !SPANS => |_, _, _| unreachable!("Elixir's runs come from its own scan"),
        Lang::Elixir => out!(elixir::line),
        Lang::Ruby if !SPANS => |_, _, _| unreachable!("Ruby's runs come from its own scan"),
        Lang::Ruby => out!(ruby::line),
        Lang::Sql => out!(sql::line),
        Lang::PowerShell => out!(powershell::line),
        Lang::JavaScript => out!(javascript::line),
        Lang::TypeScript | Lang::TypeScriptReact if !SPANS => {
            |_, _, _| unreachable!("TypeScript's runs come from its own scan")
        }
        Lang::TypeScript => out!(|b, s, o| typescript::line(b, false, s, o)),
        Lang::TypeScriptReact => out!(|b, s, o| typescript::line(b, true, s, o)),
        Lang::Scss if !SPANS => |_, _, _| unreachable!("SCSS's runs come from its own scan"),
        Lang::Css => out!(css::own::line),
        Lang::Scss => out!(css::own::scss_line),
        Lang::Html if !SPANS => |_, _, _| unreachable!("HTML's runs come from its own scan"),
        Lang::Html => out!(html::line),
        Lang::Lisp | Lang::EmacsLisp | Lang::Scheme | Lang::Racket | Lang::Clojure if !SPANS => {
            |_, _, _| unreachable!("Lisp's and Clojure's runs come from their own scans")
        }
        Lang::Lisp => out!(|b, s, o| lisp::line(b, Dialect::Common, s, o)),
        Lang::EmacsLisp => out!(|b, s, o| lisp::line(b, Dialect::Emacs, s, o)),
        Lang::Scheme => out!(|b, s, o| lisp::line(b, Dialect::Scheme, s, o)),
        Lang::Racket => out!(|b, s, o| lisp::line(b, Dialect::Racket, s, o)),
        Lang::Clojure => out!(lisp::clojure::line),
        Lang::Bash if !SPANS => |_, _, _| unreachable!("bash's runs come from its own scan"),
        Lang::Bash => out!(bash::line),
        Lang::Makefile if !SPANS => {
            |_, _, _| unreachable!("Makefile's runs come from its own scan")
        }
        Lang::Makefile => out!(bash::make_line),
        Lang::DotEnv => out!(dotenv::line),
        Lang::GitIgnore => out!(git::ignore),
        Lang::GitAttributes => out!(git::attributes),
        Lang::GitMailmap => out!(git::mailmap),
        Lang::GitLink => out!(git::link),
        Lang::GitConfig => out!(git_config::line),
        Lang::Fstab => out!(fstab::line),
        Lang::PkgConfig => out!(pkgconfig::line),
        Lang::CMakeCache => out!(cmake_cache::line),
        Lang::KnownHosts => out!(known_hosts::line),
        Lang::SshConfig => out!(ssh_config::line),
        Lang::SshdConfig => out!(ssh_config::sshd_line),
        Lang::Crontab => out!(crontab::line),
        Lang::Nginx => out!(nginx::line),
        Lang::Dockerfile => out!(dockerfile::line),
        Lang::Properties => out!(properties::line),
    }
}

/// A line's spans as a lexer pushes them; with `false`, [`Out::push_merged`] joins none (HTML's
/// embeds, which tell a token from a context's text by its span).
struct Out<'a>(&'a mut Vec<Span>, bool);

impl<'a> Out<'a> {
    fn new(spans: &'a mut Vec<Span>) -> Out<'a> {
        Out(spans, true)
    }

    /// Bytes `start..end` are `kind`; an empty stretch is skipped.
    fn push(&mut self, start: usize, end: usize, kind: u16) {
        if end > start {
            self.0.push(Span {
                start: start as u32,
                end: end as u32,
                kind,
            });
        }
    }

    /// As [`Out::push`], but a stretch right after one of the same kind joins it.
    fn push_merged(&mut self, start: usize, end: usize, kind: u16) {
        if let Some(last) = self.0.last_mut()
            && last.end as usize == start
            && last.kind == kind
            && self.1
        {
            last.end = end as u32;
            return;
        }
        self.push(start, end, kind);
    }
}

/// `\s` as far as ASCII goes.
fn is_space(b: u8) -> bool {
    matches!(b, b' ' | b'\t' | b'\n' | b'\x0b' | b'\x0c' | b'\r')
}

/// Whether `a` and `b` are equal, without a call to `memcmp` for a word or an operator: up to
/// 16 bytes, two loads a side that overlap in the middle; longer ones compare as slices.
#[inline(always)]
fn same(a: &[u8], b: &[u8]) -> bool {
    fn at<const N: usize>(s: &[u8], i: usize) -> [u8; N] {
        s[i..i + N].try_into().unwrap()
    }
    let n = a.len();
    if n != b.len() {
        return false;
    }
    match n {
        0 => true,
        1 => a[0] == b[0],
        2..4 => at::<2>(a, 0) == at::<2>(b, 0) && at::<2>(a, n - 2) == at::<2>(b, n - 2),
        4..8 => at::<4>(a, 0) == at::<4>(b, 0) && at::<4>(a, n - 4) == at::<4>(b, n - 4),
        8..=16 => at::<8>(a, 0) == at::<8>(b, 0) && at::<8>(a, n - 8) == at::<8>(b, n - 8),
        _ => a == b,
    }
}

/// Whether `b` has `s` at `i`, as [`same`] compares.
#[inline(always)]
fn has_at(b: &[u8], i: usize, s: &[u8]) -> bool {
    i <= b.len() && b.len() - i >= s.len() && same(&b[i..i + s.len()], s)
}

/// Whether `b` starts with `s`, as [`same`] compares.
#[inline(always)]
fn starts(b: &[u8], s: &[u8]) -> bool {
    has_at(b, 0, s)
}

/// Where the spaces at `at` in `b` end.
fn skip_spaces(b: &[u8], mut at: usize) -> usize {
    while at < b.len() && is_space(b[at]) {
        at += 1;
    }
    at
}

/// Where the spaces that end `b[..end]` start, not before `from`.
fn trim_end(b: &[u8], from: usize, mut end: usize) -> usize {
    while end > from && is_space(b[end - 1]) {
        end -= 1;
    }
    end
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::rc::Rc;

    use super::*;

    /// Holds a lexer to linear time by a ratio: `long`, four times `short`'s text, takes under
    /// eight times as long (linear is four, quadratic sixteen). The two are timed in turn, the
    /// least of each kept, and timed again while the ratio is over: a busy machine only ever adds
    /// to a sample (a preemption is ~3 ms), so a linear scan gets under in a few rounds and a
    /// quadratic one never does.
    pub fn assert_linear(what: &str, mut short: impl FnMut(), mut long: impl FnMut()) {
        use std::time::{Duration, Instant};
        // the rounds before a ratio is believed, so that one slow `short` can't hide a slow `long`
        const LEAST: u32 = 3;
        const MOST: u32 = 100;
        // a `short` under this is a call's fixed cost and the clock's
        const FLOOR: Duration = Duration::from_micros(20);
        let time = |run: &mut dyn FnMut()| {
            let start = Instant::now();
            run();
            start.elapsed()
        };
        let (mut a, mut b) = (Duration::MAX, Duration::MAX);
        for round in 1..=MOST {
            a = a.min(time(&mut short));
            b = b.min(time(&mut long));
            if round >= LEAST && b < 8 * a.max(FLOOR) {
                return;
            }
        }
        panic!("{what}: {a:?}, then {b:?} for four times the text (the least of {MOST})");
    }

    #[test]
    #[cfg_attr(miri, ignore)]
    #[should_panic(expected = "four times the text")]
    fn a_quadratic_scan_is_not_linear() {
        let scan = |n: u64| {
            for i in 0..n {
                for j in 0..i {
                    std::hint::black_box(j);
                }
            }
        };
        assert_linear("a scan", || scan(500), || scan(2000));
    }

    /// A theme that keeps every language's kinds apart, its guests' too: each kind its own rule,
    /// named by its language and kind.
    pub struct Rec {
        lang: Lang,
        table: Vec<Rule>,
        names: Rc<RefCell<Vec<(Lang, u16)>>>,
        guests: Vec<Rec>,
    }

    impl Rec {
        pub fn new(lang: Lang, names: Rc<RefCell<Vec<(Lang, u16)>>>) -> Self {
            Rec {
                lang,
                table: Vec::new(),
                names,
                guests: Vec::new(),
            }
        }
    }

    impl Rules for Rec {
        fn table(&self) -> &[Rule] {
            &self.table
        }

        fn resolve(&mut self, kind: u16) -> Rule {
            let mut names = self.names.borrow_mut();
            let id = names.len() as u16;
            names.push((self.lang, kind));
            let k = usize::from(kind);
            if k >= self.table.len() {
                self.table.resize(k + 1, Rule(Rule::UNSET));
            }
            self.table[k] = Rule(id);
            Rule(id)
        }

        fn guest(&mut self, lang: Lang, f: &mut dyn FnMut(&mut dyn Rules)) -> bool {
            let i = match self.guests.iter().position(|g| g.lang == lang) {
                Some(i) => i,
                None => {
                    self.guests.push(Rec::new(lang, Rc::clone(&self.names)));
                    self.guests.len() - 1
                }
            };
            f(&mut self.guests[i]);
            true
        }
    }

    /// `lines` of `lang` on the run path with a theme that keeps guests ([`Rec`]): each colored
    /// run's text, its language and its scopes' last. The span path is run beside it, and must
    /// leave the same state (X-189's fences, X-191's Perl bodies).
    pub fn guest_runs(lang: Lang, lines: &[&str]) -> Vec<(String, Lang, String)> {
        let names = Rc::new(RefCell::new(Vec::new()));
        let mut rec = Rec::new(lang, Rc::clone(&names));
        let (mut st, mut st2) = (State::default(), State::default());
        let (mut spans, mut runs) = (Vec::new(), Vec::new());
        let mut out = Vec::new();
        for l in lines {
            runs.clear();
            crate::lex_runs(lang, l, &mut st, &mut spans, &mut rec, &mut runs);
            crate::lex(lang, l, &mut st2, &mut spans);
            assert_eq!(st, st2, "{l:?}: the run and span paths' states");
            let mut at = 0;
            for r in &runs {
                let e = r.end as usize;
                assert!(e > at && e <= l.len(), "{l:?}: {runs:?}");
                if r.rule.0 != Rule::NONE {
                    let (lang, kind) = names.borrow()[usize::from(r.rule.0)];
                    let scopes = lang.scopes(kind);
                    let leaf = scopes
                        .last()
                        .and_then(|s| s.rsplit(' ').next())
                        .unwrap_or("");
                    out.push((l[at..e].to_owned(), lang, leaf.to_owned()));
                }
                at = e;
            }
        }
        out
    }

    /// The marked pieces of `lines` in `lang`, as `(text, scopes)`, after checking the spans'
    /// order.
    pub fn marked<'a>(lang: Lang, lines: &[&'a str]) -> Vec<(&'a str, &'static str)> {
        let (mut spans, mut state, mut out) = (Vec::new(), State::default(), Vec::new());
        for line in lines {
            lex(lang, line, &mut state, &mut spans);
            let mut last = 0;
            for s in &spans {
                assert!(s.start >= last && s.end > s.start, "{line}: {spans:?}");
                last = s.end;
            }
            assert!(last as usize <= line.len());
            out.extend(spans.iter().map(|s| {
                let text = &line[s.start as usize..s.end as usize];
                (text, &*lang.scopes(s.kind).join(" ").leak())
            }));
        }
        out
    }

    /// A GraphQL and a CSS template in a script read in every host of the script's language as in a
    /// file of its own (X-218): a host's window for a guest's kinds holds its templates' too.
    #[test]
    fn a_scripts_templates_in_every_host() {
        const SCRIPT: [&str; 7] = [
            "const Q = gql`query A($id: ID!, $s: String = \"x\") {",
            "  # a comment",
            "  user(id: $id) @include(if: true) { ...F, n: name, ${more} }",
            "}`;",
            "const C = css`",
            "  color: ${c}; &:hover { margin: 1px }",
            "`;",
        ];
        const HOSTS: [(Lang, &[&str], &[&str]); 14] = [
            (Lang::TypeScript, &[], &[]),
            (Lang::TypeScriptReact, &[], &[]),
            (Lang::Html, &["<script>"], &["</script>"]),
            (Lang::Php, &["<p>", "<script>"], &["</script>"]),
            (
                Lang::Elixir,
                &["~H\"\"\"", "<script>"],
                &["</script>", "\"\"\""],
            ),
            (Lang::Markdown, &["<script>"], &["</script>"]),
            (Lang::Vue, &["<script>"], &["</script>"]),
            (Lang::Vue, &["<script lang=\"ts\">"], &["</script>"]),
            (Lang::Vue, &["<script lang=\"tsx\">"], &["</script>"]),
            (Lang::Svelte, &["<script>"], &["</script>"]),
            (Lang::Svelte, &["<script lang=\"ts\">"], &["</script>"]),
            (Lang::Http, &["GET /a", "", "> {%"], &["%}"]),
            (
                Lang::Http,
                &["POST /a", "Content-Type: application/javascript", ""],
                &[],
            ),
            (
                Lang::Http,
                &["POST /a", "Content-Type: text/html", "", "<script>"],
                &["</script>"],
            ),
        ];
        // the templates' tokens, each with its scopes from its own language's on
        let spans = |lang, lines: &[&'static str]| -> Vec<(&str, &str)> {
            marked(lang, lines)
                .into_iter()
                .filter_map(|(t, s)| {
                    let at = s.find("source.graphql").or_else(|| s.find("source.css"))?;
                    Some((t, &s[at..]))
                })
                .collect()
        };
        let runs = |lang, lines: &[&str]| -> Vec<(String, String)> {
            guest_runs(lang, lines)
                .into_iter()
                .filter(|(_, _, s)| s.ends_with(".graphql") || s.ends_with(".css"))
                .map(|(t, _, s)| (t, s))
                .collect()
        };
        let (own, own_runs) = (
            spans(Lang::JavaScript, &SCRIPT),
            runs(Lang::JavaScript, &SCRIPT),
        );
        for t in [
            ("A", "source.graphql entity.name.query.graphql"),
            ("user", "source.graphql entity.name.field.graphql"),
            ("color", "source.css support.type.property-name.css"),
        ] {
            assert!(own.contains(&t), "{t:?} in {own:#?}");
        }
        for (lang, before, after) in HOSTS {
            let lines = [before, &SCRIPT, after].concat();
            assert_eq!(spans(lang, &lines), own, "{lang:?} {before:?}");
            assert_eq!(runs(lang, &lines), own_runs, "{lang:?} {before:?}, runs");
        }
    }

    /// [`Newlines`] gives each `\n` in turn, then the end: across its 64-byte steps, its
    /// refills (a long line, more than four `\n`s a step, more than [`NL_FULL`] a refill) and the
    /// tail.
    #[test]
    fn newlines_each_in_turn() {
        let mut texts: Vec<Vec<u8>> = vec![
            b"".to_vec(),
            b"\n".to_vec(),
            b"a".to_vec(),
            b"a\r\nb\n".to_vec(),
            vec![b'\n'; 1000],
            vec![b'x'; 5000],
        ];
        for len in [63, 64, 65, 127, 128, 129, 1023, 1024, 1025, 3000] {
            for every in [1, 2, 3, 7, 9, 36, 65, 700, 1100, 2048] {
                texts.push(
                    (0..len)
                        .map(|i| if i % every == every - 1 { b'\n' } else { b'a' })
                        .collect(),
                );
            }
        }
        let mut long = vec![b'a'; 2000];
        long.extend([b'\n'; 70]);
        long.extend(vec![b'b'; 1100]);
        long.push(b'\n');
        texts.push(long);
        for t in &texts {
            let want: Vec<usize> = (0..t.len())
                .filter(|&i| t[i] == b'\n')
                .chain([t.len()])
                .collect();
            let mut nl = Newlines::new(t);
            let got: Vec<usize> = (0..want.len()).map(|_| nl.next()).collect();
            assert_eq!(got, want, "{} bytes", t.len());
            assert_eq!(nl.next(), t.len(), "past the end");
        }
    }

    /// `lex_lines` lexes as `lex` does line by line in every language: the lines split at `\n`
    /// with a `\r` before it dropped, the state carried, `max` honored, and `prep`'s line lexed
    /// in place.
    #[test]
    fn lex_lines_matches_lex() {
        let text = "fn main() {\r\n    let s = r#\"raw\n\n\r\nstill\"#;\r\r\n\t// a tab\n}\n\nlast";
        let expand = |l: &str| l.replace('\t', "    ");
        // every language: the carried scanners' blocks (X-067) and the line-by-line ones
        for &lang in Lang::ALL {
            let (mut want, mut state, mut spans) = (Vec::new(), State::default(), Vec::new());
            for line in text.split('\n') {
                let line = expand(line.strip_suffix('\r').unwrap_or(line));
                lex(lang, &line, &mut state, &mut spans);
                want.push((line, spans.clone()));
            }
            let want_state = state;
            for max in [1, 2, 3, usize::MAX] {
                let (mut got, mut state) = (Vec::new(), State::default());
                let (mut spans, mut buf) = (Vec::new(), String::new());
                let mut rest = Some(text);
                let mut none = false;
                while let Some(t) = rest {
                    // no lines asked for before each `max`: nothing read, the state as it was
                    none = !none;
                    let max = if none { 0 } else { max };
                    let prep = |l: &str, buf: &mut String| {
                        l.contains('\t') && {
                            *buf = expand(l);
                            true
                        }
                    };
                    let each = |l: &str, s: &[Span]| got.push((l.to_owned(), s.to_vec()));
                    let next =
                        lex_lines(lang, t, max, &mut state, (&mut spans, &mut buf), prep, each);
                    rest = next.map(|p| &t[p..]);
                }
                assert_eq!(got, want, "{lang:?} max {max}");
                assert_eq!(state, want_state, "{lang:?} max {max}");
            }
        }
    }

    /// An HTML block whose first line starts inside an embed, in a string continued by a `\` at
    /// the line before's end, lexes as its lines do one at a time: the block's scan is opened
    /// from the state without lexing an empty line, which ends the continuation (X-080, from
    /// F-018's input).
    #[test]
    fn html_block_opens_inside_an_embed() {
        let text =
            "<style>\na { content: 'a\\\nb'; }\n</style>\n<script>\nlet s = 'a\\\nb';\n</script>";
        let (mut want, mut state, mut spans) = (Vec::new(), State::default(), Vec::new());
        for line in text.split('\n') {
            lex(Lang::Html, line, &mut state, &mut spans);
            want.push(spans.clone());
        }
        let want_state = state;
        for max in [1, 2, usize::MAX] {
            let (mut got, mut state, mut buf) = (Vec::new(), State::default(), String::new());
            let mut rest = Some(text);
            while let Some(t) = rest {
                let each = |_: &str, s: &[Span]| got.push(s.to_vec());
                let next = lex_lines(
                    Lang::Html,
                    t,
                    max,
                    &mut state,
                    (&mut spans, &mut buf),
                    |_, _| false,
                    each,
                );
                rest = next.map(|p| &t[p..]);
            }
            assert_eq!(got, want, "max {max}");
            assert_eq!(state, want_state, "max {max}");
        }
    }
}
