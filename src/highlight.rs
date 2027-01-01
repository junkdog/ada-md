//! Syntax highlighting (ADR-07, ADR-40, ADR-43): ada's own lexers (ada-parse), run on a worker
//! thread so the first paint never waits for them. A language none of them covers shows plain:
//! ada still names it, by bat's syntax set's names, extensions and first lines (`assets/`), but
//! has no grammar for it, since syntect left the binary in 1.1 (ADR-43). A log's lines, JSON's, a
//! diff's, and those of the few other files lexed a line by itself, are lexed as the viewer paints
//! them ([`LineLexer`]).
//!
//! Results are color-free. A lexer's kinds carry bat's scopes, and the theme's `[syntax]` table
//! gives each the rule `i` syntect would have (`selector`), so a highlighted line is a list of
//! `(end byte, rule)` runs, and paint resolves each rule against the ada theme (ADR-03).
//! Results are cached by [`key`], a hash of the language and the code.

// `highlight` and `MAX_LINE` are `examples/parity.rs`'s, which includes the module by path
mod ansi;
pub(crate) mod blame;
mod by_line;
mod diff;
#[cfg(test)]
#[allow(dead_code)]
mod reference;
mod runs;
mod sections;
mod selector;

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet, VecDeque};
use std::hash::{BuildHasherDefault, DefaultHasher, Hash, Hasher};
use std::mem;
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::thread;
use std::time::Duration;

pub use by_line::{Lexed, LineLexer};
pub use sections::{DiffPiece, DiffPieces};

use crate::style::Style;
use runs::{Flat, LineRuns, OpenLine};
use selector::Selectors;

use crate::app::{Computed, Msg};
use crate::doc::{CodeBlock, CodeId};
use crate::hexview;
use crate::layout::{block_needs_expanding, expand_block, expand_tabs, expand_tabs_in};
use crate::text::Text;
use crate::theme::Str;
use ada_parse::{FirstLine, Lang};

/// The bytes of highlighting kept before [`Highlights::over_budget`] asks for the blocks no
/// document holds to go, at the least (PGR-013). The tests keep 16 KiB, so that a few small
/// files pass it.
const BUDGET: usize = if cfg!(test) { 16 << 10 } else { 8 << 20 };

/// Code a print highlights on each thread of its own (HL-008): the blocks are highlighted while
/// the rest is laid out, and up to this much a thread they're done before the layout is. At
/// 1 MiB a thread, 256 KiB of code in a note outlasted its layout (wall +8.5%); 16 KiB, sized
/// for syntect (PRN-01), gave XL's 156 KB eight threads for under a millisecond of lexing. The
/// tests keep 16 KiB, to put several threads on a few KB of code.
const CODE_PER_THREAD: usize = if cfg!(test) { 16 * 1024 } else { 256 * 1024 };

/// Lines highlighted so far, by every thread. When it stands still for [`STALL`] while a block
/// is being highlighted, a lexer is stuck on a line (F-06): syntect's parser could loop forever
/// on a non-consuming push (syntect#656) until 1.1 (ADR-43). ada's own lexers are linear by
/// construction and fuzzed; the watch stays for a bug in one.
static LINES: AtomicU64 = AtomicU64::new(0);

/// How long a lexer may take on one line before its block is given up as plain. Real lines take
/// microseconds; the slowest of syntect's grammars (O-37) took about a second. Under Miri 2
/// minutes: a line, or a lexer's first use, takes long enough there that the tests' 300 ms, and
/// then 10 s, gave blocks up as plain (the tests wait for a block [`STALL`] and 20 s).
const STALL: Duration = Duration::from_millis(if cfg!(miri) {
    120_000
} else if cfg!(test) {
    300
} else {
    2000
});

/// Languages that are deliberately plain.
fn is_plain(lang: &str) -> bool {
    ["text", "txt", "plain", "plaintext", "none"]
        .iter()
        .any(|p| lang.eq_ignore_ascii_case(p))
}

pub use ada_parse::ALIASES;

/// A language ada names: one a lexer of its own highlights, or another of bat's syntax set,
/// which shows plain (ADR-43).
#[derive(Clone, Copy, Debug)]
pub enum Syntax {
    Own(Lang),
    /// The set's syntax of this name, which no lexer of ada's covers.
    Named(&'static str),
}

impl Syntax {
    /// The syntax's name, as syntect names it (`Rust`, `JSON`).
    pub fn name(self) -> &'static str {
        match self {
            Syntax::Own(lang) => lang.name(),
            Syntax::Named(name) => name,
        }
    }

    /// The name ada gives a whole file in it: [`Syntax::name`], but a Lisp dialect's own
    /// ([`Lang::label`]), which leads back to the dialect where `Lisp` would not.
    pub fn label(self) -> &'static str {
        match self {
            Syntax::Own(lang) => lang.label(),
            Syntax::Named(name) => name,
        }
    }

    /// The set's syntax named `name`, or the lexer that stands in for it.
    fn named(name: &'static str) -> Self {
        Lang::from_name(name).map_or(Syntax::Named(name), Syntax::Own)
    }
}

thread_local! {
    /// Fence tokens this thread looked up lately, as written, and what [`find_syntax`] found
    /// for each. A document's blocks name a few languages over and over, and the search
    /// through the aliases, extensions and names took a 7-line block 9% of its instructions
    /// in C#, 37% in `.env` (X-036).
    static FOUND: RefCell<Vec<(Box<str>, Option<Syntax>)>> = const { RefCell::new(Vec::new()) };
}

/// Tokens kept in [`FOUND`]; past that it starts over.
const FOUND_MAX: usize = 16;

/// The syntax for a fence language, with the aliases the vault needs.
pub fn find_syntax(lang: &str) -> Option<Syntax> {
    let found = |found: &Vec<(Box<str>, Option<Syntax>)>| {
        found.iter().find(|(t, _)| **t == *lang).map(|&(_, s)| s)
    };
    if let Some(syntax) = FOUND.try_with(|f| found(&f.borrow())).ok().flatten() {
        return syntax;
    }
    let syntax = search_syntax(lang);
    let _ = FOUND.try_with(|f| {
        let mut f = f.borrow_mut();
        if f.len() >= FOUND_MAX {
            f.clear();
        }
        f.push((lang.into(), syntax));
    });
    syntax
}

/// [`find_syntax`]'s search, without the cache.
fn search_syntax(lang: &str) -> Option<Syntax> {
    if is_plain(lang) {
        return None;
    }
    if let Some(lang) = Lang::from_token(lang) {
        return Some(Syntax::Own(lang));
    }
    names::find(lang).map(Syntax::named)
}

/// The language of a whole file, by its name alone: the name itself (`Makefile`, `.zshrc`,
/// `Cargo.lock`), then its extension; failing both, as bat, the name without a suffix bat
/// ignores (`Makefile.in`, `x.pl.orig`: [`Lang::strip_ignored_suffix`], X-145). `None` when
/// that says nothing, or says plain text. A `.conf` goes by its directories too
/// ([`Lang::conf_by_path`]).
pub fn file_language(path: &Path) -> Option<&'static str> {
    named_language(path).unwrap_or_else(|| {
        let name = path.file_name()?.to_str()?;
        file_language(&path.with_file_name(Lang::strip_ignored_suffix(name)?))
    })
}

/// [`file_language`] before a suffix comes off: `Some(None)` when the name or its extension
/// says plain text, `None` when they say nothing (for ada-parse's languages the suffix is off
/// already: [`Lang::from_file_name`]).
pub(crate) fn named_language(path: &Path) -> Option<Option<&'static str>> {
    let name = path.file_name().and_then(|n| n.to_str());
    // the set gives nginx every `.conf`, and a file named `conf` (HL-022)
    if name.is_some_and(|n| n.eq_ignore_ascii_case("conf")) {
        return None;
    }
    if name.is_some_and(Lang::is_conf) {
        let lang = Lang::conf_by_path(&path.to_string_lossy()).map(Lang::label);
        // a whole name of the set's first: `resolv.conf`
        return Some(lang.or_else(|| name.and_then(names::by_extension).map(names::label)));
    }
    if let Some(lang) = name.and_then(Lang::from_file_name) {
        return Some(Some(lang.label()));
    }
    let by_name = name.and_then(names::by_extension).map(names::label);
    let by_ext = || {
        let ext = path.extension()?.to_str()?;
        if is_plain(ext) || Lang::is_tag_only(ext) {
            return None;
        }
        match Lang::from_token(ext) {
            Some(lang) => Some(lang.label()),
            None => names::find(ext).map(names::label),
        }
    };
    let found = by_name.or_else(by_ext)?;
    Some(Some(found).filter(|&n| n != "Plain Text"))
}

/// The language a file's first line declares: a `#!` line, `<?xml`, a vim modeline, as bat's
/// set's first-line regexes read it. ada-parse's table decides those it can, and the `regex`
/// crate the rest (`names::first_line_matches`).
pub fn first_line_language(line: &str) -> Option<&'static str> {
    match Lang::first_line_asking(line, &mut names::first_line_matches) {
        FirstLine::Lang(lang) => Some(lang.label()),
        // an HTML document's doctype, whose regex the set's Svelte has too, after HTML's
        FirstLine::Syntax("Svelte") => Some(Lang::Html.label()),
        FirstLine::Syntax(name) => language(Syntax::named(name)),
        FirstLine::None | FirstLine::Ask => None,
    }
}

fn language(syntax: Syntax) -> Option<&'static str> {
    Some(syntax.label()).filter(|&n| n != "Plain Text")
}

/// bat's syntax set by name, extension and first line, as `cargo xtask names` lists it from
/// two-face's (`assets/`): syntect's lookups, without syntect (ADR-43).
pub(crate) mod names {
    use std::sync::OnceLock;

    use ada_parse::Lang;
    use regex::Regex;

    /// A line a syntax, in the set's order: its name, then its extensions, tab-separated.
    pub(crate) static LIST: &str = include_str!("../assets/syntax-names.txt");

    /// The set's first-line regexes, `(syntax, regex)` in its order, as the `regex` crate reads
    /// them.
    pub(crate) const FIRST_LINES: &[(&str, &str)] = &include!("../assets/syntax-first-lines.rs");
    ada_parse::strs!(static REGEXES = ada_parse::strs::seconds::<{ FIRST_LINES.len() }>(FIRST_LINES));

    /// [`FIRST_LINES`]' regexes, each compiled the first time it's asked about: `None` for one
    /// the `regex` crate refuses.
    static COMPILED: [OnceLock<Option<Regex>>; FIRST_LINES.len()] =
        [const { OnceLock::new() }; FIRST_LINES.len()];

    /// Whether the set's `i`th first-line regex matches `line`, for `Lang::first_line_asking`:
    /// `None` for XML's and Dockerfile's, whose lookarounds and back-reference the `regex`
    /// crate refuses and ada-parse's table decides itself.
    pub fn first_line_matches(i: usize, line: &str) -> Option<bool> {
        let regex = REGEXES.get(i)?;
        let compiled = COMPILED[i].get_or_init(|| Regex::new(regex).ok());
        compiled.as_ref().map(|r| r.is_match(line))
    }

    /// The syntaxes as syntect searches them, the last first: each name and its extensions.
    fn syntaxes() -> impl Iterator<Item = (&'static str, std::str::Split<'static, char>)> {
        LIST.lines().rev().map(|line| {
            let mut fields = line.split('\t');
            (fields.next().unwrap_or_default(), fields)
        })
    }

    /// `find_syntax_by_extension`'s syntax: its name.
    pub fn by_extension(ext: &str) -> Option<&'static str> {
        syntaxes()
            .find_map(|(name, mut exts)| exts.any(|e| e.eq_ignore_ascii_case(ext)).then_some(name))
    }

    /// `find_syntax_by_token`'s: by extension, then by name ignoring ASCII case.
    fn by_token(token: &str) -> Option<&'static str> {
        by_extension(token).or_else(|| {
            syntaxes()
                .map(|(name, _)| name)
                .find(|name| name.eq_ignore_ascii_case(token))
        })
    }

    /// The name of the set's syntax for a fence language that isn't plain and that ada-parse's
    /// table doesn't cover: the syntax's own name (`Ruby`, as a whole file's language is
    /// given), then the token, through ada's aliases.
    pub fn find(lang: &str) -> Option<&'static str> {
        if let Some((name, _)) = syntaxes().find(|&(name, _)| name == lang) {
            return Some(name);
        }
        // each compared ignoring ASCII case, as an alias is
        by_token(Lang::alias(lang).unwrap_or(lang))
    }

    /// The name ada gives a file in the syntax named `name`: [`super::Syntax::label`].
    pub fn label(name: &'static str) -> &'static str {
        Lang::from_name(name).map_or(name, Lang::label)
    }
}

/// The cache key of a code block, or `None` when it has no language worth highlighting.
pub fn key(code: &CodeBlock) -> Option<u64> {
    key_of(code.lang.as_deref(), code.hash)
}

/// [`key`] of a code block in `lang` whose text hashes to `hash`.
pub fn key_of(lang: Option<&str>, hash: u64) -> Option<u64> {
    let lang = lang.filter(|l| !is_plain(l))?;
    let mut h = DefaultHasher::new();
    lang.hash(&mut h);
    hash.hash(&mut h);
    Some(h.finish())
}

/// The theme's `[syntax]` rules as scope selectors: rule `i` is the `i`th; text no rule
/// matches takes [`Rule::NONE`].
#[derive(Debug, PartialEq, Eq)]
pub struct SyntaxTheme {
    selectors: Selectors,
    /// The rules' selectors as the theme writes them, for what checks ada against syntect.
    scopes: Vec<Str>,
    /// A hash of the rules' scope selectors: spans from another set of rules mean other rules.
    pub id: u64,
}

impl SyntaxTheme {
    /// A compiled theme's selectors stay in the binary's text: theirs are read, not copied
    /// (PRN-011).
    pub fn new(rules: &[(Str, Style)]) -> Self {
        let mut h = DefaultHasher::new();
        for (scope, _) in rules {
            scope.hash(&mut h);
        }
        let scopes: Vec<Str> = rules
            .iter()
            .take(usize::from(Rule::NONE))
            .map(|(scope, _)| scope.clone())
            .collect();
        Self {
            selectors: Selectors::new(&scopes),
            scopes,
            id: h.finish(),
        }
    }

    /// The rules' selectors as the theme writes them, rule `i` the `i`th: what syntect's
    /// reference theme is built from in ada's checks against it.
    #[doc(hidden)]
    pub fn scopes(&self) -> impl Iterator<Item = &str> {
        self.scopes.iter().map(|s| &**s)
    }

    /// The rule a scope stack takes, its outermost scope first, as `selector` picks it.
    pub fn rule(&self, stack: &[&str]) -> Rule {
        self.selectors.rule(stack)
    }
}

/// An index into the theme's `[syntax]` rules, and a highlighted run: bytes up to `end` of the
/// tab-expanded line take `rule`. ada-parse's, which its lexers write (X-068).
pub use ada_parse::{Rule, Run};

/// `rule`'s style among the theme's `rules`; none for [`Rule::NONE`].
pub fn rule_style(rule: Rule, rules: &[(Str, Style)]) -> Option<Style> {
    rules.get(usize::from(rule.0)).map(|(_, s)| *s)
}

/// A run's style: its rule's among the theme's `rules`, or its entry in the block's own
/// `palette` ([`CodeSpans::palette`], FEAT-022).
pub fn run_style(rule: Rule, rules: &[(Str, Style)], palette: &[Style]) -> Option<Style> {
    rule_style(rule, rules).or_else(|| ansi::palette_style(rule, palette))
}

/// The language of text that shows in its own colors (FEAT-022): piped output whose SGR
/// sequences ada reads instead of lexing it (`git log --format='%C(…)'`, `ls --color`). Its
/// block's text is without them, and its highlighting reads them from the input
/// ([`CodeBlock::colors`]).
pub const ANSI: &str = "ANSI";

pub use ansi::{AnsiPen, OwnColors, keeps_own_colors, shown as ansi_shown};

/// The highlighting, keyed `key`, of `colored`, a piece of whole lines of a longer text in its own
/// colors, whose first line starts with `pen` (PRN-014): [`highlight`]'s for those lines of the whole
/// text, but with a palette of their own.
pub fn ansi_piece(key: u64, colored: &str, pen: AnsiPen, theme: &SyntaxTheme) -> CodeSpans {
    let engine = Engine::Ansi(Box::new(ansi::Ansi::from(pen)));
    let mut h = Highlighter::resume(key, None, engine, colored, theme);
    while h.step(usize::MAX) {}
    h.finish()
}

/// The background a diff's changed line is drawn on, under its language's colors (X-174), and
/// the stronger one under the words it changed (FEAT-023). Both are a line's first runs, in rules no
/// theme has: the tint an empty run, then the changed words' runs from the line's start, the
/// bytes up to each one's end changed or not ([`LineSpans::words`]). [`LineSpans::runs`] leaves
/// them out.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Tint {
    /// A line the new file has and the old one hasn't (`+`).
    Inserted,
    /// A line the old file has and the new one hasn't (`-`).
    Deleted,
}

impl Tint {
    /// The rules of the runs that carry a tint, below [`Rule::UNSET`].
    const INSERTED: u16 = Rule::UNSET - 1;
    const DELETED: u16 = Rule::UNSET - 2;
    /// A changed line's words runs: bytes its pair has too, words inserted, words deleted.
    const SAME: u16 = Rule::UNSET - 3;
    const WORDS_INSERTED: u16 = Rule::UNSET - 4;
    const WORDS_DELETED: u16 = Rule::UNSET - 5;

    /// Whether `rule` is a tint's or a words run's, not a highlighting rule.
    fn marks(rule: Rule) -> bool {
        (Self::WORDS_DELETED..Rule::UNSET).contains(&rule.0)
    }
}

/// A diff's changed line's words runs (FEAT-023): from the line's start, the bytes up to each run's
/// end are words its pair line hasn't, or not. Past the last run, none are.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Words<'a>(&'a [Run]);

impl Words<'_> {
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// The line's end's mark, past its text (PGR-005: a `\r` its pair line hasn't, CRLF to LF):
    /// where the line ends, and the tint whose words style the cell after it takes. A last run
    /// ending at `u32::MAX`, which starts at the line's end.
    pub fn end(&self) -> Option<(u32, Tint)> {
        let (last, rest) = self.0.split_last()?;
        let tint = match (last.end, last.rule.0) {
            (u32::MAX, Tint::WORDS_INSERTED) => Tint::Inserted,
            (u32::MAX, Tint::WORDS_DELETED) => Tint::Deleted,
            _ => return None,
        };
        Some((rest.last().map_or(0, |r| r.end), tint))
    }

    /// Emit `text`, bytes `at..` of its line, in `style`, its changed words patched with their
    /// tint's `words` style.
    pub fn paint(
        self,
        text: &str,
        at: u32,
        style: Style,
        words: impl Fn(Tint) -> Style,
        emit: &mut impl FnMut(&str, Style),
    ) {
        if self.0.is_empty() {
            return emit(text, style);
        }
        let end = at + text.len() as u32;
        let (mut pos, mut start) = (at, 0);
        for run in self.0 {
            let (a, b) = (start.max(pos), run.end.min(end));
            start = run.end;
            let tint = match run.rule.0 {
                Tint::WORDS_INSERTED => Tint::Inserted,
                Tint::WORDS_DELETED => Tint::Deleted,
                _ => continue,
            };
            if a >= b {
                if start >= end {
                    break;
                }
                continue;
            }
            let at = at as usize;
            let (Some(gap), Some(piece)) = (
                text.get(pos as usize - at..a as usize - at),
                text.get(a as usize - at..b as usize - at),
            ) else {
                break;
            };
            if !gap.is_empty() {
                emit(gap, style);
            }
            emit(piece, style.patch(words(tint)));
            pos = b;
        }
        if pos < end {
            emit(&text[(pos - at) as usize..], style);
        }
    }
}

/// The fewest lines a link of a grown block's highlighting holds but its newest (FEAT-027):
/// a line's lookup walks a link for each this many lines before it, at most.
const LINK: usize = 16 * 1024;

/// The highlighting of one code block. Empty when the language isn't known.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CodeSpans {
    pub key: u64,
    /// The [`SyntaxTheme::id`] the rules come from.
    pub rules: u64,
    /// Only the first lines, while the worker is still on the rest (O-05).
    pub partial: bool,
    /// Its lines from line `first` on: those before are `earlier`'s.
    lines: LineRuns,
    /// A grown block's (FEAT-027): its highlighting before it grew, which holds its first
    /// lines, so that growing copies none of them. A link shorter than [`LINK`] lines is joined
    /// into the next ([`CodeSpans::grown`]), so the chain is a link for each `LINK` lines at
    /// most, which a line's lookup walks from the newest.
    earlier: Option<Arc<CodeSpans>>,
    first: u32,
    /// The styles of runs past the theme's rules: text in its own colors (FEAT-022). A grown
    /// block's are the earlier lines' and more.
    palette: Vec<Style>,
    /// A view's lines, in place of `lines`: each is read when it's asked for (HL-018).
    view: Option<Box<hexview::Runs>>,
}

impl CodeSpans {
    /// The highlighting of `text` when it's a view in a view's block; a fence may name the language
    /// too, of text that is none and shows plain.
    fn of_view(key: u64, lang: &str, text: &Text, theme: &SyntaxTheme) -> Option<Self> {
        (lang == hexview::LANG && hexview::is_view(text)).then(|| Self {
            key,
            rules: theme.id,
            view: Some(Box::new(hexview::Runs::new(text, theme))),
            ..Self::default()
        })
    }

    /// The block's own styles, which [`run_style`] looks its runs' rules up in.
    pub fn palette(&self) -> &[Style] {
        &self.palette
    }

    /// Whether line `n` is highlighted: a partial result's first lines only.
    pub fn covers(&self, n: u32) -> bool {
        n < self.line_count()
    }

    /// All line `n`'s runs, wherever in the chain they are, in `buf` where they're packed
    /// ([`LineRuns::line`]) or a view's.
    fn all_runs<'a>(&'a self, n: u32, buf: &'a mut Vec<Run>) -> Option<&'a [Run]> {
        self.read(n, buf).map(|(runs, _)| runs)
    }

    /// [`CodeSpans::all_runs`], and whether they were unpacked or read into `buf`.
    fn read<'a>(&'a self, n: u32, buf: &'a mut Vec<Run>) -> Option<(&'a [Run], bool)> {
        if let Some(view) = &self.view {
            let runs = view.line(n)?;
            buf.clear();
            runs.for_each(|(end, rule)| runs::push(buf, 0, end, rule));
            return Some((buf, true));
        }
        let mut spans = self;
        while n < spans.first {
            spans = spans.earlier.as_deref()?;
        }
        spans.lines.read((n - spans.first) as usize, buf)
    }

    /// Line `n`'s highlighting, read through `buf`: a large block's lines are kept packed
    /// (HL-013) and unpacked there, in place of what it holds.
    pub fn line_spans<'a>(&'a self, n: u32, buf: &'a mut Vec<Run>) -> LineSpans<'a> {
        LineSpans::new(self.all_runs(n, buf).unwrap_or_default())
    }

    /// [`CodeSpans::line_spans`] through `last`, which keeps the line it unpacked: the rows of a
    /// wrapped line read it once, where each unpacked it again (print of a 300 KB Rust file
    /// +6.6% instructions).
    pub fn line_spans_in<'a>(&'a self, n: u32, last: &'a mut Unpacked) -> LineSpans<'a> {
        // what a line's runs are follows from these: the block's text and language, the theme
        let at = Some((self.key, self.rules, n));
        if last.line == at {
            return LineSpans::new(&last.runs);
        }
        last.line = None;
        let read = self.read(n, &mut last.runs);
        let (runs, unpacked) = read.unwrap_or_default();
        if unpacked {
            last.line = at;
        }
        LineSpans::new(runs)
    }

    /// How many lines are highlighted.
    pub fn line_count(&self) -> u32 {
        match &self.view {
            Some(view) => view.line_count(),
            None => self.first + self.lines.len() as u32,
        }
    }

    /// About the bytes its own lines and styles take on the heap; a grown block's earlier
    /// links are their own spans' (PGR-013).
    fn heap_bytes(&self) -> usize {
        let view = self.view.as_ref().map_or(0, |v| v.heap_bytes());
        self.lines.heap_bytes() + self.palette.capacity() * size_of::<Style>() + view
    }

    /// Spans of a block that grew (FEAT-027): `lines`, those it grew by, after `earlier`'s.
    /// An earlier link shorter than [`LINK`] lines is joined into them, so that a block grown a
    /// line at a time copies a link's open lines at most each time ([`LineRuns`]), and one
    /// grown a batch at a time copies none.
    fn grown(mut self, earlier: Arc<CodeSpans>) -> Self {
        let mut earlier = Some(earlier);
        while let Some(prev) = earlier.take() {
            // the first link, a block highlighted whole, is never copied
            if prev.lines.len() >= LINK || prev.earlier.is_none() || prev.partial {
                earlier = Some(prev);
                break;
            }
            let mut lines = prev.lines.clone();
            lines.append(std::mem::take(&mut self.lines));
            self.lines = lines;
            self.first = prev.first;
            earlier = prev.earlier.clone();
        }
        self.first = earlier.as_ref().map_or(0, |e| e.line_count());
        self.earlier = earlier;
        self
    }

    /// A block's spans from its lines' runs, as something other than ada's lexers found them:
    /// syntect, in ada's checks against it.
    #[doc(hidden)]
    pub fn from_lines(rules: u64, lines: impl IntoIterator<Item = Vec<Run>>) -> Self {
        let mut runs = LineRuns::default();
        for line in lines {
            let mut open = runs.open_line();
            for run in line {
                open.push(run.end, run.rule);
            }
            open.end();
        }
        Self {
            key: 0,
            rules,
            lines: runs.done(),
            ..Self::default()
        }
    }

    /// A block left plain, as a whole.
    fn plain(key: u64, rules: u64) -> Self {
        Self {
            key,
            rules,
            ..Self::default()
        }
    }
}

/// What the tests read of a line, with no buffer to hand over.
#[cfg(test)]
impl CodeSpans {
    /// All line `n`'s runs, its marks' too.
    fn runs(&self, n: u32) -> Option<Vec<Run>> {
        self.all_runs(n, &mut Vec::new()).map(<[Run]>::to_vec)
    }

    pub(crate) fn line(&self, n: u32) -> Vec<Run> {
        self.line_spans(n, &mut Vec::new()).runs().to_vec()
    }

    fn fill(&self, n: u32) -> Option<crate::style::Color> {
        self.line_spans(n, &mut Vec::new()).fill(&self.palette)
    }

    fn tint(&self, n: u32) -> Option<Tint> {
        self.line_spans(n, &mut Vec::new()).tint()
    }

    /// Of a block too small to be packed, whose words are read where they lie.
    fn words(&self, n: u32) -> Words<'_> {
        LineSpans::new(self.lines.open_runs(n as usize)).words()
    }
}

/// The line a reader unpacked last ([`CodeSpans::line_spans_in`]).
#[derive(Debug, Default)]
pub struct Unpacked {
    /// The block's key and rules, and the line's number, while `runs` hold its runs.
    line: Option<(u64, u64, u32)>,
    runs: Vec<Run>,
}

impl Unpacked {
    pub const EMPTY: Self = Self {
        line: None,
        runs: Vec::new(),
    };
}

/// A line's highlighting ([`CodeSpans::line_spans`]); the default is a plain line's.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct LineSpans<'a> {
    /// The tint and words runs before its highlighting ([`Tint`]).
    marks: &'a [Run],
    runs: &'a [Run],
    /// The palette entry its row is filled with past its text.
    fill: Option<Rule>,
}

impl<'a> LineSpans<'a> {
    /// What `runs`, all a line's, hold.
    fn new(runs: &'a [Run]) -> Self {
        let marked = runs.iter().take_while(|r| Tint::marks(r.rule)).count();
        let (marks, runs) = runs.split_at(marked);
        match runs.split_last_chunk() {
            Some((runs, [fill, color])) if fill.rule.0 == ansi::FILL => Self {
                marks,
                runs,
                fill: Some(color.rule),
            },
            _ => Self {
                marks,
                runs,
                fill: None,
            },
        }
    }

    /// Its syntax runs; none when the line is plain.
    pub fn runs(self) -> &'a [Run] {
        self.runs
    }

    /// The background its row takes past its text, text in its own colors' (PGR-007: an
    /// `ESC [ K` with a background set), by the block's [`CodeSpans::palette`].
    pub fn fill(self, palette: &[Style]) -> Option<crate::style::Color> {
        ansi::palette_style(self.fill?, palette)?.bg
    }

    /// Its tint, if it's a diff's changed line (X-174).
    pub fn tint(self) -> Option<Tint> {
        match self.marks.first()?.rule.0 {
            Tint::INSERTED => Some(Tint::Inserted),
            Tint::DELETED => Some(Tint::Deleted),
            _ => None,
        }
    }

    /// Its changed words, if it's a diff's changed line paired with another (FEAT-023).
    pub fn words(self) -> Words<'a> {
        Words(&self.marks[usize::from(self.tint().is_some())..])
    }
}

/// A thread's vectors for highlighting a block, which the next block on the thread starts
/// from: grown from empty, a 7-line block's spans, runs and line ends took ~10 reallocations,
/// a ninth of its instructions in C# and JSON, and `shrink` copied the runs once more (X-036).
/// Only small ones are kept, so a thread holds 64 KB of them at most.
struct BlockScratch {
    spans: Vec<ada_parse::Span>,
    lines: LineRuns,
    /// The block's lines, when tabs expand them ([`expand_block`]).
    buf: String,
}

/// The most of each vector [`BlockScratch`] keeps between blocks, by length.
const SPANS_KEPT: usize = 1024;
const RUNS_KEPT: usize = 4096;
const ENDS_KEPT: usize = 4096;
const BUF_KEPT: usize = 4096;

thread_local! {
    static SCRATCH: Cell<BlockScratch> = const { Cell::new(BlockScratch::EMPTY) };
}

impl BlockScratch {
    const EMPTY: Self = Self {
        spans: Vec::new(),
        lines: LineRuns::EMPTY,
        buf: String::new(),
    };

    /// The thread's scratch, empty; a fresh one while another block on the thread holds it.
    fn take() -> Self {
        SCRATCH
            .try_with(|s| s.replace(Self::EMPTY))
            .unwrap_or(Self::EMPTY)
    }

    /// Hand the vectors back to the thread for its next block, those that grew large dropped.
    fn put(mut self) {
        // `.clear()` would keep the memory this frees; clippy before 1.101 doesn't know the lint
        #[allow(unknown_lints, clippy::new_instead_of_clear)]
        fn keep<T>(v: &mut Vec<T>, most: usize) {
            if v.capacity() > most {
                *v = Vec::new();
            } else {
                v.clear();
            }
        }
        keep(&mut self.spans, SPANS_KEPT);
        // without the chunks of a block stopped before its end
        let mut open = std::mem::take(&mut self.lines).open;
        keep(&mut open.runs, RUNS_KEPT);
        keep(&mut open.ends, ENDS_KEPT);
        self.lines.open = open;
        if self.buf.capacity() > BUF_KEPT {
            self.buf = String::new();
        } else {
            self.buf.clear();
        }
        let _ = SCRATCH.try_with(|s| s.set(self));
    }
}

/// Wait on `rx` for as long as the lexers get somewhere: `None` once no line was highlighted
/// for [`STALL`], or the sender is gone.
fn recv_watched<T>(rx: &Receiver<T>) -> Option<T> {
    let mut seen = LINES.load(Ordering::Relaxed);
    loop {
        match rx.recv_timeout(STALL) {
            Ok(t) => return Some(t),
            Err(RecvTimeoutError::Disconnected) => return None,
            Err(RecvTimeoutError::Timeout) => {
                let now = LINES.load(Ordering::Relaxed);
                if now == seen {
                    return None;
                }
                seen = now;
            }
        }
    }
}

/// Highlight a code block's text. Deterministic, so replays recompute it (ADR-19). A view's
/// highlighting holds the view, copied here, as this isn't handed the block's own.
pub fn highlight(key: u64, lang: &str, text: &str, theme: &SyntaxTheme) -> CodeSpans {
    if let Some(own) = own_of(lang, text)
        && own != Lang::Diff
        && lang != ANSI
        && blame::of_name(lang).is_none()
    {
        return highlight_own(key, own, text, theme);
    }
    if lang == hexview::LANG
        && let Some(spans) = CodeSpans::of_view(key, lang, &text.into(), theme)
    {
        return spans;
    }
    let mut h = Highlighter::new(key, lang, text, theme);
    while h.step(usize::MAX) {}
    h.finish()
}

/// [`highlight`] for a block an ada-parse lexer reads alone (not a diff's, blame's or text in
/// its own colors): lexed whole into the thread's scratch, with no [`Highlighter`] to step.
/// A small file paid ~250 instructions a call for one (HL-010): its engines' moves (two
/// `memcpy`s), their variants matched and dropped, and `ParseRules::cached` out of line, 3–10%
/// of a `.gitignore`'s or `.env`'s highlighting.
fn highlight_own(key: u64, lang: Lang, text: &str, theme: &SyntaxTheme) -> CodeSpans {
    let BlockScratch {
        mut spans,
        mut lines,
        mut buf,
    } = BlockScratch::take();
    let mut rules = ParseRules::cached(lang, theme.id);
    if let Some(rest) = Lines::new(text).0 {
        let scratch = (&mut spans, &mut buf, block_needs_expanding(text));
        let mut state = ada_parse::State::default();
        parse_lines(
            &mut rules,
            rest,
            usize::MAX,
            &mut state,
            scratch,
            theme,
            &mut lines,
        );
    }
    rules.keep();
    let done = CodeSpans {
        key,
        rules: theme.id,
        partial: false,
        earlier: None,
        view: None,
        first: 0,
        palette: Vec::new(),
        lines: lines.done(),
    };
    BlockScratch { spans, lines, buf }.put();
    done
}

/// Up to `n` of `text`'s lines, a block's in an ada-parse language, highlighted into `out`
/// after the lines before them left `state`, a batch of lines at a time: where the lines left
/// start, `None` once the block is done. The stall watch counts lines; an ada-parse lexer never
/// stalls, so they're counted a batch at a time, a call a batch, not with an atomic add a line
/// (HL-004; the loop is ada-parse's since X-086). Inline in both callers, as it was in
/// `step` before [`highlight_own`] (HL-010).
#[inline(always)]
fn parse_lines<'t>(
    rules: &mut ParseRules,
    mut text: &'t str,
    n: usize,
    state: &mut ada_parse::State,
    (spans, buf, expand): (&mut Vec<ada_parse::Span>, &mut String, bool),
    theme: &SyntaxTheme,
    out: &mut LineRuns,
) -> Option<&'t str> {
    const BATCH: usize = 1024;
    let mut left = n;
    loop {
        let (max, done) = (left.min(BATCH), out.len());
        let next = rules.lines_resolving(text, max, state, (spans, buf, expand), theme, out);
        LINES.fetch_add((out.len() - done) as u64, Ordering::Relaxed);
        left -= max;
        match next {
            Some(p) if left > 0 => text = &text[p..],
            next => return next.map(|p| &text[p..]),
        }
    }
}

/// Highlight only a code block's first `lines` lines, as a partial result did (O-05).
pub fn highlight_first(
    key: u64,
    lang: &str,
    text: &Text,
    theme: &SyntaxTheme,
    lines: u32,
) -> CodeSpans {
    if let Some(mut spans) = CodeSpans::of_view(key, lang, text, theme) {
        spans.view = spans.view.map(|view| Box::new(view.first(lines)));
        spans.partial = true;
        return spans;
    }
    let mut h = Highlighter::new(key, lang, text, theme);
    h.step(lines as usize);
    h.partial()
}

/// The lexer of ada's own that highlights a block in `lang`, if one does: a header's fence
/// (```` ```h ````) by its text, as a `.h` file (X-134); a header template's (```` ```h.in ````)
/// too (X-140); an assembly fence's (```` ```asm ````) architecture (X-171). Those tokens are
/// told by their length first, since every block asks (HL-010).
fn own_of(lang: &str, text: &str) -> Option<Lang> {
    if !matches!(lang.len(), 1 | 3 | 4 | 8) {
        own(lang)
    } else if lang.eq_ignore_ascii_case("h") {
        Some(Lang::for_header(text.as_bytes()))
    } else if lang.eq_ignore_ascii_case("h.in") {
        Some(Lang::for_header_template(text.as_bytes()))
    } else if lang.eq_ignore_ascii_case("asm") || lang.eq_ignore_ascii_case("assembly") {
        Some(Lang::for_assembly(text.as_bytes(), Lang::X86Asm))
    } else {
        own(lang)
    }
}

/// The lexer of ada's own that highlights a language, if one does (ADR-40).
pub(crate) fn own(lang: &str) -> Option<Lang> {
    match find_syntax(lang)? {
        Syntax::Own(lang) => Some(lang),
        Syntax::Named(_) => None,
    }
}

/// A kind's place in [`ParseRules`] before its rule is resolved. No theme has this many rules.
const UNSET: Rule = Rule(Rule::UNSET);

/// The kinds' rules resolved so far, by language and theme (`SyntaxTheme::id`), for the next
/// block in them to start from: resolving takes a selector match for each kind, a sixth of a
/// YAML corpus's time when each block did it anew (HL-004, on syntect's matcher).
/// Shared, not copied, by the blocks that start from it: a table runs to the language's
/// highest kind (C#'s and Python's embedded regexes and SQL put theirs past 30,000), and
/// copying it cost a C# block ~66,000 instructions, as many as lexing 40 of its lines (X-022).
static RESOLVED: Mutex<Vec<Resolved>> = Mutex::new(Vec::new());

/// A language's and a theme's (`SyntaxTheme::id`) rules by kind in [`RESOLVED`].
type Resolved = (Lang, u64, Arc<[Rule]>);

/// Languages times themes kept in [`RESOLVED`]; past that it starts over. Room for every language
/// in two themes: with less than one's, `cargo throughput`, which reads them all in a process,
/// resolved some of them again each round, others when a language was added.
const RESOLVED_MAX: usize = 2 * Lang::ALL.len();

/// The theme's rule for each kind of an ada-parse language (ADR-40), as `selector` picks it
/// for the kind's scopes, each the first time a span has it. All of a language's kinds aren't known
/// up front but for a few (`Lang::kind_count`): a crontab's and an SSH config's are bash's too, and
/// resolved by that count they were none, so that a big one printed plain (HL-025).
pub struct ParseRules {
    lang: Lang,
    /// By `Span::kind`; [`UNSET`] until resolved, and past the end for a kind not met yet.
    /// [`RESOLVED`]'s table until this block resolves a kind of its own, then a copy.
    rules: Arc<[Rule]>,
    /// [`RESOLVED`]'s table when this block started from it: if it's still the cache's when
    /// the block ends, nothing was resolved meanwhile and `rules` holds all of it.
    start: Arc<[Rule]>,
    /// The theme, and whether `rules` has rules [`RESOLVED`] lacks.
    theme: u64,
    fresh: bool,
    /// Other languages' rules for their text in this one's (X-189: a markdown fence's code,
    /// `ada_parse::Rules::guest`), each from [`RESOLVED`] and kept there with this one's.
    guests: Vec<ParseRules>,
}

impl ParseRules {
    /// No rule yet: each is resolved when a span first has its kind.
    fn lazy(lang: Lang, theme: u64) -> Self {
        Self {
            lang,
            rules: Arc::new([]),
            start: Arc::new([]),
            theme,
            fresh: false,
            guests: Vec::new(),
        }
    }

    /// The rules earlier blocks in `lang` and the theme resolved, the rest resolved as met.
    fn cached(lang: Lang, theme: u64) -> Self {
        let cache = RESOLVED.lock().unwrap_or_else(PoisonError::into_inner);
        // the cache's table, not `lazy`'s two empty ones made and dropped: an allocation and
        // a free each, ~180 instructions a block (X-036)
        match cache.iter().find(|(l, t, _)| *l == lang && *t == theme) {
            Some((_, _, r)) => Self {
                lang,
                rules: Arc::clone(r),
                start: Arc::clone(r),
                theme,
                fresh: false,
                guests: Vec::new(),
            },
            None => Self::lazy(lang, theme),
        }
    }

    /// Hand the rules this block resolved to the blocks after it ([`RESOLVED`]), its guests'
    /// too.
    fn keep(&mut self) {
        for g in &mut self.guests {
            g.keep();
        }
        if !std::mem::take(&mut self.fresh) {
            return;
        }
        // without the unresolved tail `resolve_into`'s doubling left
        let used = self
            .rules
            .iter()
            .rposition(|&r| r != UNSET)
            .map_or(0, |i| i + 1);
        let mine: Arc<[Rule]> = if used == self.rules.len() {
            Arc::clone(&self.rules)
        } else {
            self.rules[..used].into()
        };
        let mut cache = RESOLVED.lock().unwrap_or_else(PoisonError::into_inner);
        let (lang, theme) = (self.lang, self.theme);
        let kept = match cache.iter_mut().find(|(l, t, _)| *l == lang && *t == theme) {
            // the table this block started from: it has all the cache's rules and more
            Some((_, _, r)) if Arc::ptr_eq(r, &self.start) => {
                *r = mine;
                Arc::clone(r)
            }
            Some((_, _, r)) => {
                // what another block resolved meanwhile, joined with this one's
                let mut joined = mine.to_vec();
                if joined.len() < r.len() {
                    joined.resize(r.len(), UNSET);
                }
                for (m, theirs) in joined.iter_mut().zip(r.iter()) {
                    if *m == UNSET {
                        *m = *theirs;
                    }
                }
                *r = joined.into();
                Arc::clone(r)
            }
            None => {
                if cache.len() >= RESOLVED_MAX {
                    cache.clear();
                }
                cache.push((lang, theme, Arc::clone(&mine)));
                mine
            }
        };
        self.start = kept;
    }

    fn resolve(&self, kind: u16, theme: &SyntaxTheme) -> Rule {
        let mut stack = vec![self.lang.base()];
        stack.extend(self.lang.scopes(kind));
        let rule = theme.rule(&stack);
        debug_assert_ne!(rule, UNSET);
        rule
    }

    /// Resolve `kind`'s rule into `rules`, the first time a span has it.
    #[cold]
    #[inline(never)]
    fn resolve_into(&mut self, kind: u16, theme: &SyntaxTheme) -> Rule {
        let (k, len) = (usize::from(kind), self.rules.len());
        let rule = self.resolve(kind, theme);
        match Arc::get_mut(&mut self.rules) {
            Some(rules) if k < len => rules[k] = rule,
            _ => {
                // the shared table copied, once a block, or the table grown: doubled, as a `Vec`
                // grows, so a block meeting kinds far apart copies it a few times at most
                let mut rules = self.rules.to_vec();
                if k >= len {
                    rules.resize((2 * len).max(k + 1), UNSET);
                }
                rules[k] = rule;
                self.rules = rules.into();
            }
        }
        self.fresh = true;
        rule
    }

    /// The runs of one line whose spans don't depend on the lines before it, pushed to `runs`;
    /// `spans` and `buf` (the line when tabs expand it) are scratch space. For lines handed out
    /// one at a time (`lines_on`, [`LineLexer`]).
    #[inline(never)]
    fn line(
        &mut self,
        line: &str,
        (spans, buf): (&mut Vec<ada_parse::Span>, &mut String),
        theme: &SyntaxTheme,
        runs: &mut Vec<Run>,
    ) {
        let (lang, line) = (self.lang, expand_tabs_in(line, buf));
        let state = &mut ada_parse::State::default();
        let rules = &mut Resolving { rules: self, theme };
        ada_parse::lex_runs(lang, line, state, spans, rules, runs);
    }

    /// Highlight up to `max` of `text`'s lines into `out`, after the lines before them left
    /// `state`; returns where the lines left start, `None` once `text` is done (as
    /// [`ada_parse::lex_lines`]). The lines are expanded only when `expand`, their block's
    /// text holding a control character, into `buf` ([`lex_block`]); `spans` and `buf` are
    /// scratch space.
    fn lines_resolving(
        &mut self,
        text: &str,
        max: usize,
        state: &mut ada_parse::State,
        scratch: (&mut Vec<ada_parse::Span>, &mut String, bool),
        theme: &SyntaxTheme,
        out: &mut LineRuns,
    ) -> Option<usize> {
        let lang = self.lang;
        // the rule looked up once a span, resolved in the same pass when it's new (HL-004)
        let rules = &mut Resolving { rules: self, theme };
        lex_block(lang, text, max, state, scratch, rules, out)
    }
}

/// [`ada_parse::lex_lines_runs`] on up to `max` of `text`'s lines into `out`: where the lines
/// left start in `text`, `None` once it's done. When `expand`, the block's text holding a
/// control character, the lines are expanded into `buf` first, a pass over the block
/// ([`expand_block`], X-088), and lexed from there: expanded a line at a time (ada-parse's
/// `prep`), each line's length-dependent loops missed their exits. ada-parse's `prep` stays,
/// `None` here: taken out of its line loop, Rust, Kotlin and Lua ran 0.5–1.7% slower in the
/// default layout (placement; their lines have no tabs).
fn lex_block(
    lang: Lang,
    text: &str,
    max: usize,
    state: &mut ada_parse::State,
    (spans, buf, expand): (&mut Vec<ada_parse::Span>, &mut String, bool),
    rules: &mut dyn ada_parse::Rules,
    out: &mut LineRuns,
) -> Option<usize> {
    let Flat { runs, ends } = &mut out.open;
    if !expand {
        return ada_parse::lex_lines_runs(
            lang,
            text,
            max,
            state,
            (spans, buf),
            None,
            rules,
            runs,
            ends,
        );
    }
    if max == 0 {
        return Some(0);
    }
    let next = expand_block(text, max, buf);
    let done = ada_parse::lex_lines_runs(
        lang,
        buf,
        usize::MAX,
        state,
        (spans, &mut String::new()),
        None,
        rules,
        runs,
        ends,
    );
    debug_assert!(done.is_none(), "every expanded line lexed");
    next
}

/// Where a line's runs end, as [`Flat::ends`] holds it.
#[inline(always)]
fn run_count(n: usize) -> u32 {
    // a run is a byte or more of the text, so this takes a block of over 4 GiB
    u32::try_from(n).expect("a block of under 2³² runs")
}

/// A block's rules, each resolved into its table the first time a span has its kind.
struct Resolving<'a> {
    rules: &'a mut ParseRules,
    theme: &'a SyntaxTheme,
}

impl ada_parse::Rules for Resolving<'_> {
    fn table(&self) -> &[Rule] {
        &self.rules.rules
    }

    fn resolve(&mut self, kind: u16) -> Rule {
        self.rules.resolve_into(kind, self.theme)
    }

    fn guest(&mut self, lang: Lang, f: &mut dyn FnMut(&mut dyn ada_parse::Rules)) -> bool {
        let guests = &mut self.rules.guests;
        let i = match guests.iter().position(|g| g.lang == lang) {
            Some(i) => i,
            None => {
                guests.push(ParseRules::cached(lang, self.theme.id));
                guests.len() - 1
            }
        };
        f(&mut Resolving {
            rules: &mut guests[i],
            theme: self.theme,
        });
        true
    }
}

/// How a file printed a piece at a time is highlighted (O-52): not at all, or by one of ada's
/// own lexers. Every file streams since syntect's languages went plain (ADR-43).
pub enum Lexer {
    Plain,
    /// An ada-parse language whose lines don't depend on each other (`Lang::line_by_line`),
    /// or JSON: each piece is highlighted on the thread that paints it.
    Parse(Lang),
    /// Any other ada-parse language, whose state carries from line to line (PRN-003), or
    /// `git blame`'s lines (FEAT-026): one [`Carrier`] highlights the pieces in order, and the
    /// threads that paint them get them highlighted, but for a diff's, which they highlight
    /// themselves ([`DiffPieces`]).
    Carry(Carry),
}

/// What a [`Carrier`] reads: an ada-parse language, or `git blame`'s lines whose text is in one
/// (`blame::of_name`; `None` for a file in no language ada lexes).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Carry {
    Lang(Lang),
    Blame(Option<Lang>),
}

impl Carry {
    /// A diff, which a streamed print's reader needn't lex ([`DiffPieces`]).
    pub const DIFF: Self = Self::Lang(Lang::Diff);
}

impl Lexer {
    /// The lexer for a file in `lang`: plain for none, or one no lexer of ada's covers.
    pub fn new(lang: Option<&str>) -> Self {
        if let Some(code) = lang.and_then(blame::of_name) {
            return Lexer::Carry(Carry::Blame(code));
        }
        match lang.and_then(own) {
            None => Lexer::Plain,
            Some(l) if streams(l) => Lexer::Parse(l),
            Some(l) => Lexer::Carry(Carry::Lang(l)),
        }
    }

    /// Highlight `code`'s lines as [`highlight`] would, after the lines before it left
    /// `state` (JSON's open `/* */`; a line-by-line language's is always the default). Also
    /// returns the state its last line leaves. `None` when the block is plain. Not for
    /// [`Lexer::Carry`], whose pieces a [`Carrier`] highlights.
    pub fn highlight(
        &self,
        code: &CodeBlock,
        theme: &SyntaxTheme,
        mut state: ada_parse::State,
    ) -> (Option<CodeSpans>, ada_parse::State) {
        let Some(key) = key(code) else {
            return (None, state);
        };
        let mut rules = match self {
            Lexer::Plain => return (None, state),
            Lexer::Carry(_) => unreachable!("a carried piece comes highlighted"),
            Lexer::Parse(lang) => ParseRules::cached(*lang, theme.id),
        };
        let mut scratch = BlockScratch::take();
        let BlockScratch { spans, lines, buf } = &mut scratch;
        // the lines as `CodeBlock::lines` splits them, which `Lines` and `lex_lines` share
        if let Some(text) = Lines::new(&code.text).0 {
            let expand = block_needs_expanding(text);
            let scratch = (spans, buf, expand);
            rules.lines_resolving(text, usize::MAX, &mut state, scratch, theme, lines);
        }
        rules.keep();
        let spans = CodeSpans {
            key,
            rules: theme.id,
            partial: false,
            earlier: None,
            view: None,
            first: 0,
            lines: lines.done(),
            palette: Vec::new(),
        };
        scratch.put();
        (Some(spans), state)
    }

    /// The state `text`'s lines leave, after the lines before them left `state`, as
    /// [`Lexer::highlight`] would find: only JSON's carries anything, a `/* */` comment open.
    /// A comment opens only on a line with `/*` in it and closes only on one with `*/`, so
    /// only the next such line is scanned, and the text between is skipped.
    pub fn state_after(&self, text: &str, mut state: ada_parse::State) -> ada_parse::State {
        if !matches!(self, Lexer::Parse(Lang::Json)) {
            return state;
        }
        let (mut spans, mut runs) = (Vec::new(), Vec::new());
        let mut rest = text;
        // both marks hold a `*`, which JSON hardly has otherwise
        let mark = |rest: &str, comment: bool| {
            let b = rest.as_bytes();
            let mut from = 0;
            while let Some(i) = rest[from..].find('*').map(|i| from + i) {
                let found = if comment {
                    b.get(i + 1) == Some(&b'/')
                } else {
                    i > 0 && b[i - 1] == b'/'
                };
                if found {
                    return Some(i);
                }
                from = i + 1;
            }
            None
        };
        // JSON's state is a comment open, or the default
        while let Some(at) = mark(rest, state != ada_parse::State::default()) {
            let start = rest[..at].rfind('\n').map_or(0, |i| i + 1);
            let end = rest[at..].find('\n').map_or(rest.len(), |i| at + i);
            let line = &rest[start..end];
            let line = line.strip_suffix('\r').unwrap_or(line);
            // on the run API, as every other line is: a call to `lex` would link the span scans
            // of the languages whose scans write runs (JSON's among them) beside them (X-072)
            runs.clear();
            ada_parse::lex_runs(
                Lang::Json,
                &expand_tabs(line),
                &mut state,
                &mut spans,
                &mut Plain,
                &mut runs,
            );
            rest = rest.get(end + 1..).unwrap_or_default();
        }
        state
    }
}

/// A theme with no rules, for a scan run only for the state it leaves.
struct Plain;

impl ada_parse::Rules for Plain {
    fn table(&self) -> &[ada_parse::Rule] {
        &[]
    }

    fn resolve(&mut self, _: u16) -> ada_parse::Rule {
        ada_parse::Rule(ada_parse::Rule::NONE)
    }
}

/// Whether a streamed print highlights `lang`'s pieces on the threads that paint them: its
/// lines don't depend on each other, or it is JSON, whose one state (a `/* */` open) the reader
/// finds without lexing every line. Any other ada-parse language is a [`Lexer::Carry`], and so
/// is a diff, whose lines are read in their file's language (X-174).
fn streams(lang: Lang) -> bool {
    lang == Lang::Json || (lang.line_by_line() && lang != Lang::Diff)
}

/// Highlights the pieces of a file printed a piece at a time in a [`Lexer::Carry`] language (or
/// `git blame`'s lines), in order, carrying the lexer's state from each piece to the next
/// (PRN-003). Its pieces' lines get [`highlight`]'s spans for the whole file: a line's spans
/// depend only on the line and the state before it, and a piece's flag for tab expansion leaves
/// a line without a control character as it is, as the whole block's does.
pub struct Carrier<'a> {
    /// The lexer, `None` once dropped.
    carried: Option<Carried>,
    theme: &'a SyntaxTheme,
    /// The piece's runs, kept from piece to piece: [`LineRuns::done`] copies them out.
    lines: LineRuns,
    buf: String,
}

/// What a [`Carrier`] carries from piece to piece.
enum Carried {
    Parse(ParseRules, ada_parse::State, Vec<ada_parse::Span>),
    /// A diff's reading: its file's language and both sides' states (X-174).
    Diff(Box<diff::Diff>),
    /// `git blame`'s: its text's state and the line before's commit (FEAT-026).
    Blame(Box<blame::Blame>),
}

impl<'a> Carrier<'a> {
    pub fn new(carry: Carry, theme: &'a SyntaxTheme) -> Self {
        let carried = match carry {
            Carry::Blame(code) => {
                Carried::Blame(Box::new(blame::Blame::new(code, theme, Vec::new())))
            }
            Carry::Lang(Lang::Diff) => Carried::Diff(Box::new(diff::Diff::new(theme, Vec::new()))),
            Carry::Lang(lang) => Carried::Parse(
                ParseRules::cached(lang, theme.id),
                ada_parse::State::default(),
                Vec::new(),
            ),
        };
        Self {
            carried: Some(carried),
            theme,
            lines: LineRuns::default(),
            buf: String::new(),
        }
    }

    /// Highlight the next piece, `text`, whose block has the cache key `key`. `ahead` is what
    /// the reader holds of the text after it, in pieces of whole lines, the last one's newline
    /// missing only at the input's end: a diff's change block is read ahead in it (FEAT-023), so it
    /// must be [`Carrier::enough_ahead`] unless it runs to the end.
    pub fn highlight(&mut self, key: u64, text: &str, ahead: &[&str]) -> CodeSpans {
        let expand = block_needs_expanding(text);
        let mut lines = std::mem::take(&mut self.lines);
        // a blank line alone is one: a man page's piece may show no more (PRN-014)
        if let Some(text) = Lines::more(text).0 {
            match &mut self.carried {
                Some(Carried::Parse(rules, state, spans)) => {
                    rules.lines_resolving(
                        text,
                        usize::MAX,
                        state,
                        (spans, &mut self.buf, expand),
                        self.theme,
                        &mut lines,
                    );
                }
                Some(Carried::Diff(diff)) => {
                    let buf = (&mut self.buf, expand);
                    diff.lines(text, usize::MAX, buf, ahead, self.theme, &mut lines);
                }
                Some(Carried::Blame(blame)) => {
                    let buf = (&mut self.buf, expand);
                    blame.lines(text, usize::MAX, buf, self.theme, &mut lines);
                }
                None => {}
            }
        }
        let spans = CodeSpans {
            key,
            rules: self.theme.id,
            partial: false,
            earlier: None,
            view: None,
            first: 0,
            lines: lines.done(),
            palette: Vec::new(),
        };
        self.lines = lines;
        spans
    }
}

impl Carrier<'_> {
    /// Whether `lines` lines of `bytes` past a diff's piece are as far as [`Carrier::highlight`]
    /// reads (FEAT-023).
    pub fn enough_ahead(lines: usize, bytes: usize) -> bool {
        diff::enough_ahead(lines, bytes)
    }
}

impl Drop for Carrier<'_> {
    fn drop(&mut self) {
        match self.carried.take() {
            Some(Carried::Parse(mut rules, ..)) => rules.keep(),
            Some(Carried::Diff(diff)) => {
                diff.done();
            }
            Some(Carried::Blame(blame)) => {
                blame.done();
            }
            None => {}
        }
    }
}

/// What highlights a block's lines.
enum Engine {
    /// Also whether the block's text has a control character, which `expand_tabs` changes.
    Parse(ParseRules, ada_parse::State, Vec<ada_parse::Span>, bool),
    /// A diff, its lines in their file's language (X-174); also whether to expand.
    Diff(Box<diff::Diff>, bool),
    /// `git blame`'s lines, their text in its file's language (FEAT-026); also whether to
    /// expand.
    Blame(Box<blame::Blame>, bool),
    /// Text in its own colors, read from its SGR sequences (FEAT-022).
    Ansi(Box<ansi::Ansi>),
    /// A lexer stuck on a line, for the stall watch's tests (F-06).
    #[cfg(test)]
    Stuck,
}

/// The lines of a code block, split as [`crate::doc::code_lines`] splits them.
#[derive(Clone, Copy)]
struct Lines<'a>(Option<&'a str>);

impl<'a> Lines<'a> {
    fn new(text: &'a str) -> Self {
        Self(Some(text.strip_suffix('\n').unwrap_or(text)).filter(|t| !t.is_empty()))
    }

    /// The lines of `more`, which follows lines already read, as [`crate::doc::more_lines`]
    /// splits them.
    fn more(more: &'a str) -> Self {
        Self((!more.is_empty()).then(|| more.strip_suffix('\n').unwrap_or(more)))
    }
}

impl<'a> Lines<'a> {
    /// The next line with its `\r`, if it has one: a diff's words tell CRLF from LF (PGR-005).
    fn next_raw(&mut self) -> Option<&'a str> {
        let rest = self.0?;
        // the memchr crate's search, vectorized: `split_once`'s was a fifth of a Diff corpus's
        // time in ada (HL-004)
        let (line, tail) = match memchr::memchr(b'\n', rest.as_bytes()) {
            Some(i) => (&rest[..i], Some(&rest[i + 1..])),
            None => (rest, None),
        };
        self.0 = tail;
        Some(line)
    }
}

impl<'a> Iterator for Lines<'a> {
    type Item = &'a str;

    fn next(&mut self) -> Option<&'a str> {
        let line = self.next_raw()?;
        Some(line.strip_suffix('\r').unwrap_or(line))
    }
}

/// Highlights a block a few lines at a time, carrying the lexer's state from one step to the
/// next, so the worker can post the first lines early and stop between steps (O-05).
pub struct Highlighter<'a> {
    key: u64,
    rules: u64,
    theme: &'a SyntaxTheme,
    /// `None` for a block that shows plain.
    state: Option<Engine>,
    rest: Lines<'a>,
    lines: LineRuns,
    buf: String,
    /// A grown block's highlighting before it grew, which its lines come after (FEAT-027).
    earlier: Option<Arc<CodeSpans>>,
    /// Whether each step seals what it highlighted ([`Highlighter::sealing`]).
    seals: bool,
}

impl<'a> Highlighter<'a> {
    pub fn new(key: u64, lang: &str, text: &'a str, theme: &'a SyntaxTheme) -> Self {
        let BlockScratch { spans, lines, buf } = BlockScratch::take();
        let own = own_of(lang, text);
        // `git blame`'s lines (FEAT-026), and the language of their text
        let blamed = blame::of_name(lang);
        let state = match own {
            #[cfg(test)]
            _ if lang == tests::STUCK => Some(Engine::Stuck),
            _ if lang == ANSI => Some(Engine::Ansi(Box::default())),
            _ if blamed.is_some() => Some(Engine::Blame(
                Box::new(blame::Blame::new(blamed.flatten(), theme, spans)),
                block_needs_expanding(text),
            )),
            Some(Lang::Diff) => Some(Engine::Diff(
                Box::new(diff::Diff::new(theme, spans)),
                block_needs_expanding(text),
            )),
            Some(lang) => Some(Engine::Parse(
                ParseRules::cached(lang, theme.id),
                ada_parse::State::default(),
                spans,
                block_needs_expanding(text),
            )),
            None => None,
        };
        Self {
            key,
            rules: theme.id,
            state,
            theme,
            // text in its own colors: a last line of escapes alone shows as none (PGR-008)
            rest: Lines::new(if lang == ANSI {
                ansi::lines_of(text)
            } else {
                text
            }),
            lines,
            buf,
            earlier: None,
            seals: false,
        }
    }

    /// Highlight up to `n` more lines. False once the block is done.
    pub fn step(&mut self, n: usize) -> bool {
        let Some(state) = &mut self.state else {
            return false;
        };
        let out = &mut self.lines;
        match state {
            Engine::Parse(rules, state, spans, expand) => {
                let Some(text) = self.rest.0 else {
                    return false;
                };
                let scratch = (spans, &mut self.buf, *expand);
                self.rest = Lines(parse_lines(rules, text, n, state, scratch, self.theme, out));
            }
            Engine::Diff(diff, expand) => {
                // as `parse_lines`, a batch at a time
                const BATCH: usize = 1024;
                let Some(mut text) = self.rest.0 else {
                    return false;
                };
                let mut left = n;
                loop {
                    let (max, done) = (left.min(BATCH), out.len());
                    let buf = (&mut self.buf, *expand);
                    let next = diff.lines(text, max, buf, &[], self.theme, out);
                    LINES.fetch_add((out.len() - done) as u64, Ordering::Relaxed);
                    left -= max;
                    match next {
                        Some(p) if left > 0 => text = &text[p..],
                        next => {
                            self.rest = Lines(next.map(|p| &text[p..]));
                            break;
                        }
                    }
                }
            }
            Engine::Blame(blame, expand) => {
                // as `Diff`'s
                const BATCH: usize = 1024;
                let Some(mut text) = self.rest.0 else {
                    return false;
                };
                let mut left = n;
                loop {
                    let (max, done) = (left.min(BATCH), out.len());
                    let buf = (&mut self.buf, *expand);
                    let next = blame.lines(text, max, buf, self.theme, out);
                    LINES.fetch_add((out.len() - done) as u64, Ordering::Relaxed);
                    left -= max;
                    match next {
                        Some(p) if left > 0 => text = &text[p..],
                        next => {
                            self.rest = Lines(next.map(|p| &text[p..]));
                            break;
                        }
                    }
                }
            }
            Engine::Ansi(ansi) => {
                // as `parse_lines`, a batch at a time: a print steps its whole text in one call,
                // and the stall watch gave up one that took over `STALL` (HL-020)
                const BATCH: usize = 1024;
                let mut left = n;
                while left > 0 && self.rest.0.is_some() {
                    let (max, done) = (left.min(BATCH), out.len());
                    for line in self.rest.by_ref().take(max) {
                        ansi.line(line, out.open_line());
                    }
                    LINES.fetch_add((out.len() - done) as u64, Ordering::Relaxed);
                    left -= max;
                }
            }
            #[cfg(test)]
            Engine::Stuck => loop {
                thread::park();
            },
        }
        if self.seals {
            self.lines.seal();
        }
        self.rest.0.is_some()
    }

    /// Seal the lines a chunk at a time as they're highlighted ([`LineRuns::seal`], HL-013): for
    /// the viewer's worker, which keeps a block's highlighting and posts its first lines, a step
    /// of `STEP` lines at a time. A print drops a block's soon after painting it, and packing and
    /// unpacking its lines cost a 300 KB Rust file's +6.6% instructions for 0.2 MiB.
    fn sealing(mut self) -> Self {
        self.seals = true;
        self
    }

    /// The block's own styles so far: text in its own colors' (FEAT-022).
    fn palette(&self) -> Vec<Style> {
        match &self.state {
            Some(Engine::Ansi(ansi)) => ansi.palette().to_vec(),
            _ => Vec::new(),
        }
    }

    /// How many lines are done.
    pub fn line_count(&self) -> u32 {
        self.lines.len() as u32
    }

    /// The lines done so far, as a partial result: all but the last few are shared with it, not
    /// copied (HL-003).
    pub fn partial(&self) -> CodeSpans {
        CodeSpans {
            key: self.key,
            rules: self.rules,
            partial: true,
            earlier: None,
            view: None,
            first: 0,
            lines: self.lines.clone(),
            palette: self.palette(),
        }
    }

    pub fn finish(mut self) -> CodeSpans {
        let spans = CodeSpans {
            key: self.key,
            rules: self.rules,
            partial: false,
            earlier: None,
            view: None,
            first: 0,
            palette: self.palette(),
            lines: self.lines.done(),
        };
        match self.earlier.take() {
            Some(earlier) => spans.grown(earlier),
            None => spans,
        }
    }

    /// [`Highlighter::finish`], keeping the lexer as the block's last line left it, for
    /// [`Highlighter::resume`] to go on from when the block grows (FEAT-027).
    fn finish_keeping(mut self) -> (CodeSpans, Option<Engine>) {
        let palette = self.palette();
        let lines = self.lines.done();
        let engine = self.state.take();
        let spans = CodeSpans {
            key: self.key,
            rules: self.rules,
            partial: false,
            earlier: None,
            view: None,
            first: 0,
            palette,
            lines,
        };
        let spans = match self.earlier.take() {
            Some(earlier) => spans.grown(earlier),
            None => spans,
        };
        (spans, engine)
    }

    /// Go on highlighting a block that grew (FEAT-027), as key `key`: `base` is its
    /// highlighting before, which `engine` finished with, and `more` the lines it grew by;
    /// without a base, `more` is a block of its own, as `--print --follow` prints each batch.
    fn resume(
        key: u64,
        base: Option<&Arc<CodeSpans>>,
        mut engine: Engine,
        more: &'a str,
        theme: &'a SyntaxTheme,
    ) -> Self {
        let expand = block_needs_expanding(more);
        let ansi = match &mut engine {
            Engine::Parse(.., e) | Engine::Diff(_, e) | Engine::Blame(_, e) => {
                *e |= expand;
                false
            }
            Engine::Ansi(_) => true,
            #[cfg(test)]
            Engine::Stuck => false,
        };
        Self {
            key,
            rules: theme.id,
            theme,
            state: Some(engine),
            rest: Lines::more(if ansi { ansi::lines_of(more) } else { more }),
            lines: LineRuns::default(),
            buf: String::new(),
            earlier: base.cloned(),
            seals: false,
        }
    }

    /// Highlight `text`, which follows text whose highlighting `kept` finished, or else is the
    /// first (FEAT-027): its spans, keyed `key`, and the lexer as its last line left it.
    pub fn carried(
        key: u64,
        lang: &str,
        text: &str,
        kept: Option<Kept>,
        theme: &SyntaxTheme,
    ) -> (CodeSpans, Option<Kept>) {
        let mut h = match kept {
            Some(Kept(engine)) => Highlighter::resume(key, None, engine, text, theme),
            None => Highlighter::new(key, lang, text, theme),
        };
        while h.step(usize::MAX) {}
        let (spans, engine) = h.finish_keeping();
        (spans, engine.map(Kept))
    }
}

impl Drop for Highlighter<'_> {
    fn drop(&mut self) {
        let spans = match self.state.take() {
            Some(Engine::Parse(mut rules, _, spans, _)) => {
                rules.keep();
                spans
            }
            Some(Engine::Diff(diff, _)) => diff.done(),
            Some(Engine::Blame(blame, _)) => blame.done(),
            _ => Vec::new(),
        };
        BlockScratch {
            spans,
            lines: std::mem::take(&mut self.lines),
            buf: std::mem::take(&mut self.buf),
        }
        .put();
    }
}

/// Blocks this big are highlighted on several threads in print mode (O-04).
const PARALLEL_BYTES: usize = 1 << 20;
const PARALLEL_LINES: usize = 20_000;
/// Lines a thread at least when a block is cut by its lines: below it, the line-at-a-time path
/// costs more than the block lexer saves on one thread (huge.json's one line: 671 M
/// instructions against `highlight`'s 627 M, experiment 91).
const LINES_PER_THREAD: usize = 1024;

/// Whether no line of `text`, in `lang`, depends on the ones before it, so that each can be lexed
/// by itself: any text's in some languages (`Lang::line_by_line`), JSON's without a `/* */`
/// comment, which can run over lines, and INI's without an indented line, which can go on with
/// the value of the key above it (X-235). A diff's do depend, on its headers and hunks (X-174).
fn lines_alone(lang: Lang, text: &str) -> bool {
    match lang {
        Lang::Diff => false,
        Lang::Json => memchr::memmem::find(text.as_bytes(), b"/*").is_none(),
        Lang::Ini => {
            let b = text.as_bytes();
            !memchr::memchr_iter(b'\n', b).any(|at| match b.get(at + 1) {
                Some(b' ' | b'\t' | 0x0b | 0x0c) => true,
                Some(b'\r') => b.get(at + 2).is_some_and(|&c| c != b'\n'),
                _ => false,
            })
        }
        _ => lang.line_by_line(),
    }
}

/// [`highlight`] for print mode (O-04): a block of 1 MiB or 20,000 lines and up whose lines
/// don't depend on each other (`lines_alone`) is cut into a chunk of lines per thread, 1,024
/// (`LINES_PER_THREAD`) at least. Any other block goes on one thread: ada's lexers run at hundreds
/// of MB/s, and the chunks that guessed a state and met the true one were syntect's, gone with it
/// (ADR-43). The result is [`highlight`]'s, a view's sharing `text`.
pub fn highlight_parallel(key: u64, lang: &str, text: &Text, theme: &SyntaxTheme) -> CodeSpans {
    let Some(own) = own(lang) else {
        let view = CodeSpans::of_view(key, lang, text, theme);
        return view.unwrap_or_else(|| highlight(key, lang, text, theme));
    };
    let lines = newlines(text);
    if text.len() < PARALLEL_BYTES && lines < PARALLEL_LINES {
        return highlight(key, lang, text, theme);
    }
    // a thread a `LINES_PER_THREAD` of lines: a block of a few long lines (a one-line 3.75 MB
    // JSON) goes through `highlight`'s block lexer on one thread, not line by line (HL-008)
    let threads = crate::cores().min(lines / LINES_PER_THREAD);
    if threads < 2 {
        return highlight(key, lang, text, theme);
    }
    if lines_alone(own, text) {
        lines_on(key, own, text, theme, threads)
    } else {
        highlight(key, lang, text, theme)
    }
}

/// A block whose lines are each lexed by itself ([`lines_alone`]), on `threads` threads, each
/// taking a chunk of its lines as it comes.
fn lines_on(key: u64, lang: Lang, text: &str, theme: &SyntaxTheme, threads: usize) -> CodeSpans {
    let all: Vec<&str> = Lines::new(text).collect();
    let chunks: Vec<LineRuns> = thread::scope(|s| {
        let handles: Vec<_> = all
            .chunks(all.len().div_ceil(threads))
            .map(|chunk| {
                s.spawn(move || {
                    let mut rules = ParseRules::cached(lang, theme.id);
                    let (mut spans, mut buf) = (Vec::new(), String::new());
                    let mut lines = LineRuns::default();
                    lines.open.ends.reserve_exact(chunk.len());
                    // the watch in print mode sees progress (F-06)
                    for part in chunk.chunks(4096) {
                        for line in part {
                            let Flat { runs, ends } = &mut lines.open;
                            rules.line(line, (&mut spans, &mut buf), theme, runs);
                            ends.push(run_count(runs.len()));
                        }
                        LINES.fetch_add(part.len() as u64, Ordering::Relaxed);
                    }
                    rules.keep();
                    lines
                })
            })
            .collect();
        handles
            .into_iter()
            .map(|h| h.join().expect("highlight thread"))
            .collect()
    });
    // a print's, so its lines are kept as written, never sealed (`Highlighter::sealing`)
    let mut lines = LineRuns::default();
    let runs = chunks.iter().map(|c| c.open.runs.len()).sum();
    lines.open.runs.reserve_exact(runs);
    lines.open.ends.reserve_exact(all.len());
    for chunk in chunks {
        lines.append(chunk);
    }
    CodeSpans {
        key,
        rules: theme.id,
        partial: false,
        earlier: None,
        view: None,
        first: 0,
        lines: lines.done(),
        palette: Vec::new(),
    }
}

// memchr's count is SIMD: a byte at a time took ~4.7 instructions a byte, 25 M on a 5 MB JSON
// (HL-008)
fn newlines(text: &str) -> usize {
    memchr::memchr_iter(b'\n', text.as_bytes()).count()
}

/// Highlighting results, and the blocks waiting for them. Results are kept by their block's
/// key, so a document read again, or come back to, finds its unchanged blocks' at once. A
/// reload drops those that only the version it replaced held (HL-017). Those of the documents
/// dropped from the history, and a result that comes after its version went, go once the results
/// weigh more than a budget ([`Highlights::over_budget`], [`Highlights::retain`], PGR-013).
#[derive(Debug, Default)]
pub struct Highlights {
    done: HashMap<u64, Arc<CodeSpans>, Keyed>,
    pending: HashSet<u64, Keyed>,
    /// Pending blocks already re-requested ahead of the queue.
    urged: HashSet<u64, Keyed>,
    /// About the bytes `done`'s results take ([`CodeSpans::heap_bytes`]).
    bytes: usize,
    /// What `bytes` may reach before the blocks no document holds go: twice what was left the
    /// last time, [`BUDGET`] at the least.
    budget: usize,
}

/// [`Highlights`]' keys ([`key`]) are hashes already, as uniform as SipHash makes them: each is
/// its own hash, not hashed again. A scroll looks up every visible block (PRN-006's `wants`), and
/// SipHash each time cost a page scroll's frame +3–4% (TRM-006).
type Keyed = BuildHasherDefault<KeyHash>;

/// A set of blocks' keys ([`key`]).
pub(crate) type Keys = HashSet<u64, Keyed>;

/// The [`Hasher`] of a [`Keyed`] map: a `u64` key as it is.
#[derive(Debug, Default)]
pub(crate) struct KeyHash(u64);

impl Hasher for KeyHash {
    fn finish(&self) -> u64 {
        self.0
    }

    fn write_u64(&mut self, key: u64) {
        self.0 = key;
    }

    /// Only a `u64` is ever written; any other bytes folded in, should one be.
    fn write(&mut self, bytes: &[u8]) {
        for &b in bytes {
            self.0 = self.0.rotate_left(8) ^ u64::from(b);
        }
    }
}

impl Highlights {
    pub fn get(&self, key: u64) -> Option<&CodeSpans> {
        self.done.get(&key).map(|s| &**s)
    }

    pub fn get_arc(&self, key: u64) -> Option<Arc<CodeSpans>> {
        self.done.get(&key).cloned()
    }

    /// Drop `key`'s highlighting: a grown block's before it grew, once a later one is here
    /// (FEAT-027), or that of a block a reload changed (HL-017).
    pub fn remove(&mut self, key: u64) {
        if let Some(gone) = self.done.remove(&key) {
            self.bytes = self.bytes.saturating_sub(gone.heap_bytes());
        }
    }

    /// Keep `key`'s highlighting, in place of any it had.
    fn put(&mut self, key: u64, spans: Arc<CodeSpans>) {
        self.bytes += spans.heap_bytes();
        if let Some(was) = self.done.insert(key, spans) {
            self.bytes = self.bytes.saturating_sub(was.heap_bytes());
        }
    }

    /// Whether the results weigh more than the budget: time to keep only those of blocks a
    /// document still holds ([`Highlights::retain`]).
    pub fn over_budget(&self) -> bool {
        self.bytes > self.budget.max(BUDGET)
    }

    /// Keep only the results of the blocks whose keys `live` holds (PGR-013), and allow twice
    /// what's left before [`Highlights::over_budget`] asks again.
    pub fn retain(&mut self, live: impl Fn(u64) -> bool) {
        self.done.retain(|&key, _| live(key));
        self.bytes = self.done.values().map(|s| s.heap_bytes()).sum();
        self.budget = 2 * self.bytes;
    }

    /// How many blocks' results are kept.
    #[cfg(test)]
    pub fn kept(&self) -> usize {
        self.done.len()
    }

    pub fn is_pending(&self, key: u64) -> bool {
        self.pending.contains(&key)
    }

    /// Whether `key` still needs a job: nothing, or only the first lines, came back for it, and
    /// none is under way.
    pub fn wants(&self, key: u64) -> bool {
        !self.pending.contains(&key) && self.done.get(&key).is_none_or(|s| s.partial)
    }

    /// Forget the jobs under way: the worker drops them when another document or theme comes
    /// along (O-05), so they're asked for again on the way back.
    pub fn forget_pending(&mut self) {
        self.pending.clear();
        self.urged.clear();
    }

    pub fn request(&mut self, key: u64) {
        self.pending.insert(key);
    }

    /// Mark a pending block as moved to the front of the queue; false if it already was.
    pub fn urge(&mut self, key: u64) -> bool {
        self.pending.contains(&key) && self.urged.insert(key)
    }

    pub fn insert(&mut self, spans: Arc<CodeSpans>) {
        if spans.partial {
            // the first lines, unless the whole block is already here
            if self.done.get(&spans.key).is_none_or(|s| s.partial) {
                self.put(spans.key, spans);
            }
            return;
        }
        self.pending.remove(&spans.key);
        self.urged.remove(&spans.key);
        self.put(spans.key, spans);
    }

    /// Highlight every block of a document before returning: [`Highlighting`], waited for at once.
    pub fn compute_all(blocks: &[&CodeBlock], theme: &Arc<SyntaxTheme>) -> Self {
        Highlighting::start(blocks, theme).finish()
    }
}

/// A block to highlight: its key, its language and its text.
type ToHighlight = (u64, Box<str>, Text);

/// A document's code being highlighted for a print, on threads of its own: started, then waited for
/// ([`finish`](Self::finish)) once the thread that prints has laid out the rest.
///
/// There is a thread for each `CODE_PER_THREAD` of code up to one a core, each taking the next block
/// as it's done with one. When no line gets done for `STALL` while they're waited for, the blocks
/// taken and not done are left plain, and their threads left to them, while new ones take the rest
/// (F-06). On one malloc arena those threads wait on its lock: give the process an arena a thread
/// first ([`print::start`](crate::print::start)).
pub struct Highlighting {
    theme: Arc<SyntaxTheme>,
    jobs: Arc<Vec<ToHighlight>>,
    /// The next of the jobs to take.
    next: Arc<AtomicUsize>,
    made: Receiver<CodeSpans>,
}

impl Highlighting {
    /// Start on `blocks`, the same text in the same language once.
    pub fn start(blocks: &[&CodeBlock], theme: &Arc<SyntaxTheme>) -> Self {
        let mut jobs: Vec<ToHighlight> = Vec::new();
        for code in blocks {
            let (Some(key), Some(lang)) = (key(code), &code.lang) else {
                continue;
            };
            if !jobs.iter().any(|t| t.0 == key) {
                jobs.push((key, lang.clone(), code.highlight_text().clone()));
            }
        }
        Self::on_threads(jobs, Arc::clone(theme))
    }

    fn on_threads(jobs: Vec<ToHighlight>, theme: Arc<SyntaxTheme>) -> Self {
        let code: usize = jobs.iter().map(|t| t.2.len()).sum();
        let threads = crate::threads_for(jobs.len().min(1 + code / CODE_PER_THREAD));
        let jobs = Arc::new(jobs);
        let next = Arc::new(AtomicUsize::new(0));
        let (tx, made) = mpsc::channel();
        for _ in 0..threads {
            let (jobs, next, tx, rules) = (
                Arc::clone(&jobs),
                Arc::clone(&next),
                tx.clone(),
                Arc::clone(&theme),
            );
            thread::spawn(move || {
                while let Some((key, lang, text)) = jobs.get(next.fetch_add(1, Ordering::Relaxed)) {
                    let spans = highlight_parallel(*key, lang, text, &rules);
                    if tx.send(spans).is_err() {
                        return;
                    }
                }
            });
        }
        Self {
            theme,
            jobs,
            next,
            made,
        }
    }

    /// Wait for every block.
    pub fn finish(self) -> Highlights {
        let mut out = Highlights::default();
        self.each(&mut |spans| {
            out.put(spans.key, spans);
            true
        });
        out
    }

    /// Wait for the blocks of `keys` alone, those a print shows of a note (PRN-010).
    pub fn finish_those(self, keys: impl Iterator<Item = u64>) -> Highlights {
        let mut out = Highlights::default();
        let mut left: HashSet<u64, Keyed> = keys.collect();
        left.retain(|key| self.jobs.iter().any(|job| job.0 == *key));
        if !left.is_empty() {
            self.each(&mut |spans| {
                left.remove(&spans.key);
                out.put(spans.key, spans);
                !left.is_empty()
            });
        }
        out
    }

    /// Each block's highlighting given to `took` as it's done, in no order, until `took` says to
    /// stop.
    fn each(mut self, took: &mut dyn FnMut(Arc<CodeSpans>) -> bool) {
        let mut done: HashSet<u64, Keyed> = HashSet::default();
        loop {
            for _ in 0..self.jobs.len() {
                let Some(spans) = recv_watched(&self.made) else {
                    break;
                };
                done.insert(spans.key);
                if !took(Arc::new(spans)) {
                    // the threads end at their next block
                    return;
                }
            }
            // what the stuck threads took goes plain; they take no more
            let taken = self.next.swap(self.jobs.len(), Ordering::Relaxed);
            let mut left = Vec::new();
            for (i, job) in self.jobs.iter().enumerate() {
                if done.contains(&job.0) {
                    continue;
                }
                if i < taken {
                    if !took(Arc::new(CodeSpans::plain(job.0, self.theme.id))) {
                        return;
                    }
                } else {
                    left.push(job.clone());
                }
            }
            if left.is_empty() {
                return;
            }
            self = Self::on_threads(left, self.theme);
        }
    }
}

/// A document's highlighting as it comes, for a print whose pieces are painted while it's made
/// (LAY-015): a piece waits for its own blocks' alone.
#[derive(Default)]
pub struct Arriving {
    /// What came, and whether no more will.
    come: Mutex<(Highlights, bool)>,
    changed: Condvar,
    /// Nobody waits for the rest.
    stopped: AtomicBool,
}

impl Arriving {
    fn lock(&self) -> MutexGuard<'_, (Highlights, bool)> {
        self.come.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Highlight `blocks` as [`Highlights::compute_all`] does, each there to [take](Self::take) once
    /// it's done. However it ends, by a panic too, nothing waits for it after.
    pub fn compute(&self, blocks: &[&CodeBlock], theme: &Arc<SyntaxTheme>) {
        struct Ended<'a>(&'a Arriving);
        impl Drop for Ended<'_> {
            fn drop(&mut self) {
                self.0.lock().1 = true;
                self.0.changed.notify_all();
            }
        }
        let _ended = Ended(self);
        Highlighting::start(blocks, theme).each(&mut |spans| {
            self.lock().0.put(spans.key, spans);
            self.changed.notify_all();
            !self.stopped.load(Ordering::Relaxed)
        });
    }

    /// The highlighting of `keys`, waited for: without those [`compute`](Self::compute) ended
    /// without, which paint plain.
    pub fn take(&self, keys: impl Iterator<Item = u64>) -> Highlights {
        let mut out = Highlights::default();
        for key in keys {
            let mut come = self.lock();
            let spans = loop {
                match come.0.get_arc(key) {
                    None if !come.1 => {
                        come = (self.changed.wait(come)).unwrap_or_else(PoisonError::into_inner);
                    }
                    spans => break spans,
                }
            };
            if let Some(spans) = spans {
                out.put(key, spans);
            }
        }
        out
    }

    /// No more is wanted: [`compute`](Self::compute) ends at the next block done.
    pub fn stop(&self) {
        self.stopped.store(true, Ordering::Relaxed);
    }
}

/// One block for the worker.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Job {
    pub doc_gen: u64,
    pub block: CodeId,
    pub key: u64,
    pub lang: Box<str>,
    pub text: Text,
    pub theme: Arc<SyntaxTheme>,
    /// Visible blocks go to the front of the queue.
    pub urgent: bool,
    /// Only the first lines, as a replayed partial result had them (O-05). Replays run these
    /// inline; the worker never gets one.
    pub first: Option<u32>,
    /// A whole file's block (FEAT-027): the worker keeps its lexer when it's done, and a block
    /// that grew goes on from where `base` ended, if it kept that one's.
    pub grows: Option<Grown>,
}

/// What a block that grows was highlighted as before (FEAT-027).
#[derive(Clone, Debug, Default)]
pub struct Grown {
    /// The block's highlighting when it ended, complete, and the bytes of its text then.
    pub base: Option<(Arc<CodeSpans>, usize)>,
}

impl PartialEq for Grown {
    fn eq(&self, other: &Self) -> bool {
        match (&self.base, &other.base) {
            (Some((a, n)), Some((b, m))) => Arc::ptr_eq(a, b) && n == m,
            (a, b) => a.is_none() && b.is_none(),
        }
    }
}

impl Eq for Grown {}

impl Job {
    pub fn run(&self) -> Msg {
        let spans = match self.first {
            Some(n) => highlight_first(self.key, &self.lang, &self.text, &self.theme, n),
            None => self.of_view().unwrap_or_else(|| {
                // as the worker's, a step at a time and sealed
                let h = Highlighter::new(self.key, &self.lang, &self.text, &self.theme);
                let mut h = h.sealing();
                while h.step(STEP) {}
                h.finish()
            }),
        };
        self.done(self.first, spans)
    }

    /// The whole result at once, when the block is a view's.
    fn of_view(&self) -> Option<CodeSpans> {
        CodeSpans::of_view(self.key, &self.lang, &self.text, &self.theme)
    }

    /// What tells the app of `spans`, of the block's first `lines` lines or of all.
    fn done(&self, lines: Option<u32>, spans: CodeSpans) -> Msg {
        Msg::Highlighted {
            doc_gen: self.doc_gen,
            block: self.block,
            lines,
            spans: Computed(Some(Arc::new(spans))),
        }
    }

    /// The document and rules the job is for.
    fn epoch(&self) -> Epoch {
        Epoch {
            doc_gen: self.doc_gen,
            rules: self.theme.id,
        }
    }
}

/// A document generation and a set of `[syntax]` rules: the jobs worth finishing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Epoch {
    pub doc_gen: u64,
    pub rules: u64,
}

/// What the worker is asked.
#[derive(Debug)]
pub enum Request {
    Job(Job),
    /// Only jobs for this epoch are wanted from now on: drop the rest, and stop the one
    /// running if it isn't (O-05).
    Only(Epoch),
}

/// Lines highlighted between two looks at the queue.
const STEP: usize = 256;

/// A lexer as the last line it read left it (FEAT-027), to go on from with
/// [`Highlighter::carried`].
pub struct Kept(Engine);

/// The whole files' lexers the worker keeps (FEAT-027): the block on screen's, and one more.
const KEPT: usize = 2;

/// Start the highlight worker. It works through its queue, urgent jobs first, posting each
/// result to `tx`. A block goes
/// `STEP` lines at a time: in between, the worker takes new requests, and stops the block when
/// another document or theme came along. A long block posts its first lines when 256, 512,
/// 1,024 … are done, so the top shows highlighted long before the rest (O-05).
///
/// A watcher thread, started with the first block, stands by while one is highlighted. When a
/// lexer gets stuck on a line (F-06; syntect could, until 1.1), it posts the block as plain and
/// starts a new worker on the same queue; the stuck thread is left to spin, since a thread can't
/// be stopped from outside, and quits if it ever gets free. While the worker is idle, so is the
/// watcher.
pub fn spawn_worker(tx: Sender<Msg>) -> Sender<Request> {
    let (requests, rx) = mpsc::channel::<Request>();
    let shared = Arc::new(Worker {
        inbox: Mutex::new((rx, Queue::default())),
        kept: Mutex::new(VecDeque::new()),
        busy: Mutex::new(Busy::default()),
        changed: Condvar::new(),
        tx,
    });
    thread::spawn(move || shared.work(0));
    requests
}

/// The worker's state, shared by the worker that runs and the watcher that stands in for it.
struct Worker {
    /// The requests and the queue, held only between two steps of a block.
    inbox: Mutex<(Receiver<Request>, Queue)>,
    /// The lexers of the last whole files' blocks, as their last lines left them, by the block's
    /// key and its rules' id (FEAT-027): the next job for a block that grew goes on from one.
    kept: Mutex<VecDeque<(u64, u64, Engine)>>,
    busy: Mutex<Busy>,
    changed: Condvar,
    tx: Sender<Msg>,
}

/// What the worker is on.
#[derive(Default)]
struct Busy {
    /// The block being highlighted, by the worker of which generation, numbered by `started`.
    job: Option<(Job, u64)>,
    started: u64,
    /// The worker of this generation is the one that counts; an older one got stuck.
    generation: u64,
    /// The watcher runs: from the first block that takes watching on.
    watched: bool,
    /// The app is gone.
    done: bool,
}

impl Worker {
    fn busy(&self) -> MutexGuard<'_, Busy> {
        self.busy.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Mark the worker of generation `generation` on `job`, or done with it. False when that
    /// worker is no longer the one that counts.
    fn set_job(&self, generation: u64, job: Option<&Job>) -> bool {
        let mut busy = self.busy();
        if busy.generation != generation {
            return false;
        }
        busy.started += u64::from(job.is_some());
        busy.job = job.map(|j| (j.clone(), busy.started));
        self.changed.notify_all();
        true
    }

    fn post(&self, generation: u64, msg: Msg) -> bool {
        self.busy().generation == generation && self.tx.send(msg).is_ok()
    }

    fn kept(&self) -> MutexGuard<'_, VecDeque<(u64, u64, Engine)>> {
        self.kept.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The highlighter for `job`: one that goes on from the lexer kept for its base, when the
    /// block grew from that, else a new one from its first line.
    fn highlighter<'j>(&self, job: &'j Job) -> (Highlighter<'j>, bool) {
        let base = job.grows.as_ref().and_then(|g| g.base.as_ref());
        if let Some((base, at)) = base.filter(|(b, _)| !b.partial && b.rules == job.theme.id) {
            let mut kept = self.kept();
            let found = kept
                .iter()
                .position(|&(key, rules, _)| (key, rules) == (base.key, base.rules));
            if let (Some(i), Some(more)) = (found, job.text.get(*at..))
                && let Some((.., engine)) = kept.remove(i)
            {
                let h = Highlighter::resume(job.key, Some(base), engine, more, &job.theme);
                return (h.sealing(), true);
            }
        }
        let h = Highlighter::new(job.key, &job.lang, &job.text, &job.theme);
        (h.sealing(), false)
    }

    /// Keep `engine`, the lexer `key`'s block finished with under the rules `rules`, in place of
    /// the block's own from before a theme switch (HL-019), else of the oldest kept.
    fn keep(&self, key: u64, rules: u64, engine: Engine) {
        let mut kept = self.kept();
        kept.retain(|k| k.0 != key);
        if kept.len() >= KEPT {
            kept.pop_front();
        }
        kept.push_back((key, rules, engine));
    }

    /// Start the watcher, unless it runs.
    fn watched(self: &Arc<Self>) {
        if !mem::replace(&mut self.busy().watched, true) {
            let shared = Arc::clone(self);
            thread::spawn(move || shared.watch());
        }
    }

    /// The worker of generation `generation`.
    fn work(self: Arc<Self>, generation: u64) {
        loop {
            let job = {
                let mut inbox = self.inbox.lock().unwrap_or_else(PoisonError::into_inner);
                let (rx, queue) = &mut *inbox;
                let mut batch = Vec::new();
                if queue.jobs.is_empty() {
                    let Ok(request) = rx.recv() else {
                        self.busy().done = true;
                        self.changed.notify_all();
                        return;
                    };
                    batch.push(request);
                }
                batch.extend(rx.try_iter());
                queue.add(batch);
                queue.jobs.pop_front()
            };
            let Some(job) = job else {
                continue;
            };
            // nothing to step through, nor to watch: no lexer reads it
            if let Some(spans) = job.of_view() {
                if !self.post(generation, job.done(None, spans)) {
                    return;
                }
                continue;
            }
            if !self.set_job(generation, Some(&job)) {
                return;
            }
            self.watched();
            let (mut h, resumed) = self.highlighter(&job);
            // a block that grew shows its last highlighting meanwhile: no first lines posted
            let mut post_at = if resumed { u32::MAX } else { STEP as u32 };
            let mut stopped = false;
            while h.step(STEP) {
                let mut inbox = self.inbox.lock().unwrap_or_else(PoisonError::into_inner);
                if self.busy().generation != generation {
                    return;
                }
                let (rx, queue) = &mut *inbox;
                queue.add(rx.try_iter().collect());
                if queue.epoch != Some(job.epoch()) {
                    stopped = true;
                    break;
                }
                drop(inbox);
                if h.line_count() >= post_at {
                    post_at = h.line_count() * 2;
                    let msg = job.done(Some(h.line_count()), h.partial());
                    if !self.post(generation, msg) {
                        return;
                    }
                }
            }
            if !self.set_job(generation, None) {
                return;
            }
            if stopped {
                continue;
            }
            let spans = match job.grows {
                Some(_) => {
                    let (spans, engine) = h.finish_keeping();
                    if let Some(engine) = engine {
                        self.keep(job.key, job.theme.id, engine);
                    }
                    spans
                }
                None => h.finish(),
            };
            if !self.post(generation, job.done(None, spans)) {
                return;
            }
        }
    }

    /// Stand by while a block is highlighted: if no line gets done for [`STALL`], post the
    /// block as plain and start a worker of the next generation.
    fn watch(self: Arc<Self>) {
        let mut busy = self.busy();
        loop {
            busy = self
                .changed
                .wait_while(busy, |b| b.job.is_none() && !b.done)
                .unwrap_or_else(PoisonError::into_inner);
            if busy.done {
                return;
            }
            let started = busy.started;
            let seen = LINES.load(Ordering::Relaxed);
            let (guard, wait) = self
                .changed
                .wait_timeout_while(busy, STALL, |b| {
                    b.job.as_ref().is_some_and(|j| j.1 == started) && !b.done
                })
                .unwrap_or_else(PoisonError::into_inner);
            busy = guard;
            if !wait.timed_out() || LINES.load(Ordering::Relaxed) != seen {
                continue;
            }
            let Some((job, _)) = busy.job.take() else {
                continue;
            };
            busy.generation += 1;
            let generation = busy.generation;
            let msg = job.done(None, CodeSpans::plain(job.key, job.theme.id));
            if self.tx.send(msg).is_err() {
                return;
            }
            let next = Arc::clone(&self);
            thread::spawn(move || next.work(generation));
        }
    }
}

/// The worker's queue, and the epoch its jobs are for.
#[derive(Debug, Default)]
struct Queue {
    jobs: VecDeque<Job>,
    epoch: Option<Epoch>,
}

impl Queue {
    /// Take a batch of requests. A job for another epoch than the queue's starts a new one, as
    /// `Only` does, and drops the jobs queued for the old. Then urgent jobs go to the front, in
    /// their batch order, and replace any queued copies; the rest go to the back, unless
    /// already queued.
    fn add(&mut self, batch: Vec<Request>) {
        let mut jobs = Vec::new();
        for request in batch {
            let epoch = match &request {
                Request::Job(job) => job.epoch(),
                Request::Only(epoch) => *epoch,
            };
            if self.epoch != Some(epoch) {
                self.epoch = Some(epoch);
                self.jobs.retain(|j| j.epoch() == epoch);
                jobs.retain(|j: &Job| j.epoch() == epoch);
            }
            if let Request::Job(job) = request {
                jobs.push(job);
            }
        }
        let (urgent, rest): (Vec<_>, Vec<_>) = jobs.into_iter().partition(|j| j.urgent);
        for job in rest {
            if !self.jobs.iter().any(|j| j.key == job.key) {
                self.jobs.push_back(job);
            }
        }
        for job in urgent.into_iter().rev() {
            self.jobs.retain(|j| j.key != job.key);
            self.jobs.push_front(job);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme::Theme;

    /// How long a test waits for the worker's next post: a stuck block's comes after [`STALL`].
    const WAIT: Duration = STALL.saturating_add(Duration::from_secs(20));

    /// The language of a block whose lexer gets stuck on its first line ([`Engine::Stuck`]),
    /// as syntect's parser did on the Scala line `:s| < @@@` (syntect#656). The stuck thread
    /// stays parked until the tests end.
    pub(super) const STUCK: &str = "stuck-for-tests";

    #[test]
    fn vault_languages_resolve() {
        for lang in [
            "typescript",
            "ts",
            "sh",
            "zsh",
            "bash",
            "kotlin",
            "kt",
            "rust",
            "json",
            "jsonl",
            "java",
            "toml",
            "python",
            "ini",
            "TypeScript",
        ] {
            assert!(find_syntax(lang).is_some(), "{lang}");
        }
        for lang in ["text", "TXT", "mermaid", "ebnf"] {
            assert!(find_syntax(lang).is_none(), "{lang}");
        }
    }

    /// The cache by fence token answers as the search does, for tokens new to it and again,
    /// past the point where it starts over (X-036).
    #[test]
    fn find_syntax_cached_as_searched() {
        let tokens = "rust Rust json env dotenv ts TypeScript zsh text mermaid ruby Ruby kt cs c# \
                      gitattributes fstab ini yaml toml";
        for _ in 0..2 {
            for t in tokens.split_whitespace() {
                assert_eq!(
                    find_syntax(t).map(Syntax::name),
                    search_syntax(t).map(Syntax::name),
                    "{t}"
                );
            }
        }
    }

    /// A block highlighted on a thread whose scratch a larger block left holds no more than
    /// its own runs, the same ones a fresh thread gives, and what grew past the scratch's
    /// limit is dropped, not kept (X-036).
    #[test]
    fn scratch_leaves_blocks_as_fresh_ones() {
        let theme = SyntaxTheme::new(&Theme::builtin().syntax);
        let small = "fn main() {\n    let x = 1; // one\n}\n";
        let fresh = thread::scope(|s| s.spawn(|| highlight(1, "rust", small, &theme)).join())
            .expect("thread");
        let big = "let a = [1, \"two\", 3.0];\n".repeat(2000);
        thread::scope(|s| {
            s.spawn(|| {
                let first = highlight(1, "rust", small, &theme);
                let large = highlight(2, "rust", &big, &theme);
                let open = &large.lines.open;
                assert!(open.runs.len() > RUNS_KEPT);
                assert_eq!(open.runs.len(), open.runs.capacity());
                let kept = SCRATCH.replace(BlockScratch::EMPTY);
                assert_eq!(kept.lines.len(), 0);
                assert!(kept.lines.open.runs.capacity() <= RUNS_KEPT);
                SCRATCH.set(kept);
                let again = highlight(1, "rust", small, &theme);
                for spans in [&first, &again] {
                    assert_eq!(spans, &fresh);
                    let open = &spans.lines.open;
                    assert_eq!(open.runs.capacity(), open.runs.len());
                    assert_eq!(open.ends.capacity(), open.ends.len());
                }
            });
        });
    }

    /// `find_syntax` as it was before ada-parse (ADR-40): on the whole set.
    fn find_in_full(lang: &str) -> Option<&'static str> {
        let set = reference::syntaxes();
        if is_plain(lang) {
            return None;
        }
        let lower = lang.to_ascii_lowercase();
        let token = ALIASES
            .iter()
            .find(|&&(alias, _)| alias == lower)
            .map_or(lower.as_str(), |&(_, token)| token);
        let found = set.find_syntax_by_name(lang);
        found
            .or_else(|| set.find_syntax_by_token(token))
            .map(|s| &*s.name)
    }

    /// `file_language` as it was before ada-parse: on the whole set.
    fn file_in_full(path: &str) -> Option<&'static str> {
        let path = Path::new(path);
        let name = path.file_name().and_then(|n| n.to_str());
        let by_name = name.and_then(|n| reference::syntaxes().find_syntax_by_extension(n));
        let by_ext = || find_in_full(path.extension()?.to_str()?);
        by_name.map(|s| &*s.name).or_else(by_ext)
    }

    /// [`file_in_full`], then, where it names nothing, the name without a suffix bat ignores:
    /// bat's reading of a file's name (X-145).
    fn file_in_bat(path: &str) -> Option<&'static str> {
        file_in_full(path).or_else(|| {
            let name = Path::new(path).file_name()?.to_str()?;
            file_in_bat(Lang::strip_ignored_suffix(name)?)
        })
    }

    /// Every name and extension the set knows and every alias, in its own case, lowercase and
    /// uppercase.
    fn words() -> Vec<String> {
        let mut words: Vec<String> = ALIASES
            .iter()
            .flat_map(|&(a, t)| [a.to_owned(), t.to_owned()])
            .collect();
        for s in reference::syntaxes().syntaxes() {
            words.push(s.name.clone());
            words.extend(s.file_extensions.iter().cloned());
        }
        for w in words.clone() {
            words.push(w.to_ascii_lowercase());
            words.push(w.to_ascii_uppercase());
        }
        words
    }

    /// ada-parse's table names a language only where syntect on the whole set names the same,
    /// and misses none of the ones it covers; and ada, the table first and the set's list of
    /// names after (ADR-43), names what the whole set names: as a fence's token, a file's whole
    /// name and its extension. These departures are by design: ada's JavaScript is Babel's
    /// grammar whatever the token, where the set gives Sublime's `JavaScript` for
    /// ```` ```JavaScript ```` (ADR-40); a CMake template of C or C++ is named by its whole name
    /// (`x.h.in`, `x.hpp.in`, `x.c.cmake`), where the set names only a file called `h.in` and
    /// bat names `x.h.in` by `x.h` (X-140, X-144); and another language's template named for
    /// CMake (`x.java.cmake`) is that language's, where the set says CMake (X-144); pkg-config's
    /// `.pc` and its templates (`x.pc.in`, `x.pc.cmake`) are pkg-config's, where the set says Perl
    /// (its `pc`) or CMake (X-146); RISC-V's, MIPS's, Z80's, 6502's and 68k's assembly are ada's
    /// own, by tokens (```` ```riscv ````, ```` ```z80 ````, ```` ```m68k ````) and names (`.z80`,
    /// `.a65`, `.x68`) the set has no syntax for (X-181, X-183); a Protocol Buffers text file
    /// with two extensions (`x.pb.txt`) is the text format's, where the set says plain text
    /// (X-199); a `.rest` file is HTTP's, IntelliJ's and VS Code's requests, where the set says
    /// reStructuredText, which ada shows plain (X-200); a `.conf` is nginx's by its name or
    /// directories alone, where the set gives nginx every one, which bat's own mappings take back
    /// (HL-022); a `.tfstate` is JSON, where the set has a syntax of its own for it, which ada
    /// shows plain, `BUILD` is Bazel's by its case, where the set says NAnt, any `.ru` is Ruby,
    /// where the set knows `config.ru` alone, and `sqlite` is a fence's tag but no file's
    /// extension (X-239). A file's name is read as bat reads it: the
    /// set's, then, where that names nothing, without a suffix bat ignores (`x.py.in`,
    /// `x.pyx.in`, X-145).
    #[test]
    fn the_language_table_agrees_with_the_set() {
        let covered = |name: Option<&str>| name.and_then(Lang::from_name);
        let departs = |file: Option<&str>, ours: Option<&str>, full: Option<&str>| {
            let template = [Lang::CMakeCHeader, Lang::CMakeCppHeader]
                .iter()
                .any(|l| ours == Some(l.name()));
            ours == Some(Lang::JavaScript.name()) && full == Some("JavaScript")
                || template && ours != full
                || ours == Some(Lang::PkgConfig.name()) && full != ours
                || [
                    Lang::RiscvAsm,
                    Lang::MipsAsm,
                    Lang::Z80Asm,
                    Lang::Mos6502Asm,
                    Lang::M68kAsm,
                ]
                .iter()
                .any(|l| ours == Some(l.name()))
                    && full != ours
                || full == Some("CMake") && file.and_then(Lang::configured_file).is_some()
                || ours == Some(Lang::TextProto.name()) && file.is_some() && full != ours
                || ours == Some(Lang::Http.name()) && file.is_some() && full != ours
                || full == Some(Lang::Nginx.name())
                    && file.is_some_and(|f| f.eq_ignore_ascii_case("conf") || Lang::is_conf(f))
                || full == Some("JSON (Terraform)") && ours == Some(Lang::Json.name())
                || file.is_some_and(|f| f == "BUILD" || f.ends_with(".BUILD"))
                || file.is_some_and(|f| {
                    let f = f.to_ascii_lowercase();
                    f.ends_with(".sqlite") || f.ends_with(".ru")
                })
        };
        let mut words = words();
        words.extend(["PowerShell", "powershell", "ps1", "PSM1", "psd1"].map(String::from));
        // X-144's and X-145's names, each also as `x.{w}`
        words.extend(
            [
                "java.cmake",
                "xml.cmake",
                "sh.cmake",
                "pc.cmake",
                "pc.in",
                "pc.cmake.in",
                "c.cmake",
                "py.in",
                "c.in",
                "cmake.in",
                "py.orig",
                "rs.in.bak",
                "pyx.in",
                "txt.in",
                "md.in",
            ]
            .map(String::from),
        );
        for w in words {
            let full = find_in_full(&w);
            let ours = Lang::from_token(&w).map(Lang::name);
            if departs(None, ours, full) {
                assert_eq!(find_syntax(&w).map(Syntax::name), ours, "token {w:?}");
            } else {
                match Lang::from_token(&w) {
                    Some(lang) => assert_eq!(full, Some(lang.name()), "token {w:?}"),
                    None => assert_eq!(covered(full), None, "token {w:?}: not in the table"),
                }
                assert_eq!(find_syntax(&w).map(Syntax::name), full, "token {w:?}");
            }
            for file in [w.clone(), format!("x.{w}")] {
                let full = file_in_bat(&file);
                let name = Path::new(&file).file_name().and_then(|n| n.to_str());
                let ours = name.and_then(Lang::from_file_name).map(Lang::name);
                if departs(name, ours, full) {
                    assert_eq!(file_language(Path::new(&file)), ours, "file {file:?}");
                    continue;
                }
                match name.and_then(Lang::from_file_name) {
                    Some(lang) => assert_eq!(full, Some(lang.name()), "file {file:?}"),
                    None => assert_eq!(covered(full), None, "file {file:?}: not in the table"),
                }
                // a Lisp dialect's file is named for it (`Lang::label`), where the set says `Lisp`
                let full = name
                    .and_then(Lang::from_file_name)
                    .map_or(full, |l| Some(l.label()))
                    .filter(|&n| n != "Plain Text");
                assert_eq!(file_language(Path::new(&file)), full, "file {file:?}");
            }
        }
    }

    /// A Scheme or Emacs Lisp file, or `-l` naming one, is read in its dialect: the name its
    /// file is given leads back to it, not to `Lisp`'s (Common Lisp's reading).
    #[test]
    fn a_lisp_dialects_file_keeps_its_dialect() {
        for (file, label, lang) in [
            ("x.scm", "Scheme", Lang::Scheme),
            ("x.sld", "Scheme", Lang::Scheme),
            ("init.el", "Emacs Lisp", Lang::EmacsLisp),
            ("x.lisp", "Lisp", Lang::Lisp),
            ("x.rkt", "Racket", Lang::Racket),
        ] {
            assert_eq!(file_language(Path::new(file)), Some(label), "{file}");
            assert!(
                matches!(find_syntax(label), Some(Syntax::Own(l)) if l == lang),
                "{file}"
            );
        }
        for (token, lang) in [("scheme", Lang::Scheme), ("elisp", Lang::EmacsLisp)] {
            let label = find_syntax(token).map(Syntax::label);
            assert!(
                matches!(label.and_then(find_syntax), Some(Syntax::Own(l)) if l == lang),
                "{token}"
            );
        }
    }

    /// The first lines ada-parse tells about are syntect's on the whole set: a language of its
    /// own, or no syntax at all; and ada's answer, with the `regex` crate on the set's regexes
    /// for the rest (ADR-43), is syntect's.
    fn first_lines_agree(lines: &[String]) -> (usize, usize) {
        let full = |l: &str| {
            let found = reference::syntaxes().find_syntax_by_first_line(l);
            found.map(|s| &*s.name).filter(|&n| n != "Plain Text")
        };
        // the set's Svelte has HTML's regex, and comes after it: ada takes a doctype for HTML's
        let ours =
            |name: Option<&'static str>| name.map(|n| if n == "Svelte" { "HTML" } else { n });
        let (mut claimed, mut asked) = (0, 0);
        for l in lines {
            let want = full(l);
            match Lang::first_line(l) {
                FirstLine::Lang(lang) => {
                    assert_eq!(want, Some(lang.name()), "{l:?}");
                    claimed += 1;
                }
                FirstLine::None => assert_eq!(want, None, "{l:?}"),
                FirstLine::Syntax(name) => panic!("{l:?}: {name} without asking"),
                FirstLine::Ask => asked += 1,
            }
            assert_eq!(first_line_language(l), ours(want), "{l:?}");
        }
        (claimed, asked)
    }

    #[test]
    fn first_lines_agree_with_the_set() {
        let interpreters = [
            "sh",
            "bash",
            "zsh",
            "dash",
            "ksh",
            "tcsh",
            "ash",
            "fish",
            "python",
            "python3",
            "python3.12",
            "python312",
            "python3x",
            "perl",
            "ruby",
            "node",
            "make",
            "php",
            "lua",
            "awk",
            "jq",
            "swift",
            "julia",
            "pip",
            "shell",
            "osascript",
            "dmd",
            "escript",
            "bun",
            "coffee",
            "crystal",
            "elixir",
            "iex",
            "lsc",
            "gojq",
        ];
        let paths = [
            "/bin/",
            "/usr/bin/env ",
            "/usr/bin/env -S ",
            "/opt/ls/",
            "/home/js/",
            "",
        ];
        let args = ["", " -e", " -f", " -x python", " # make", " # ruby"];
        let mut lines: Vec<String> = Vec::new();
        for i in interpreters {
            for p in paths {
                for a in args {
                    lines.push(format!("#!{p}{i}{a}"));
                    lines.push(format!("#! {p}{}{a}", i.to_ascii_uppercase()));
                }
            }
        }
        // a line each regex of the set matches, and lines close to them
        let samples = [
            "# -*- mode: shell-script -*-",
            "# -*- mode:shell-script; x: 1 -*-",
            "# -*- Mode: shell-script -*-",
            "# -*- makefile -*-",
            "#-*- GNUMakefile -*-",
            "# -*- mode: python -*-",
            "\u{feff}#!/bin/sh",
            "#!/bin/sh é",
            "#! /usr/bin/python3 # é",
            "#!/usr/bin/ma\u{212a}e",
            "# -*- \u{17f}hell-script -*-",
            "// -*- C++ -*-",
            "/* -*- Mode: C -*- */",
            "=== modified file 'x'",
            "==== //depot/a.c#3 - /home/a.c ====",
            "Index: src/x.rs",
            "--- a/x",
            "---",
            "--- %x",
            "*** 1,5 2026",
            "***",
            "12,15c12 ",
            "1. A list",
            "diff --git a/x b/x",
            "%% -*- erlang -*-",
            "[core]",
            "gitdir: ../.git",
            "  gitdir : x",
            "commit 0123456789abcdef",
            "commit message",
            "pick 0123456 msg",
            "f 0123abc x",
            "feat: 0123456",
            "<!DOCTYPE html>",
            "<!doctype HTML>",
            "<html lang=en>",
            "<p align=\"center\">",
            "This is pdfTeX, Version 3.14",
            "; -*- mode: lisp -*-",
            "format: complete",
            "Format:  Complete ",
            "<?php echo 1;",
            "<?phpx",
            "#!/usr/bin/php7",
            "# -*- perl -*-",
            "# -*- ruby -*-",
            "#!/usr/bin/jruby",
            "textile",
            "<?xml version=\"1.0\"?>",
            "<?xml",
            "<?xml\tversion=\"1.0\"?><é/>",
            "<soap:Envelope xmlns:soap=\"http://schemas.xmlsoap.org/soap/envelope/\">",
            "<!DOCTYPE note SYSTEM \"x.dtd\">",
            "%YAML 1.2",
            "# This is the CMakeCache file.",
            "FROM rust:1.95",
            "  arg VERSION=1",
            "from x import y",
            "\u{3000}FROM x",
            "FROM\u{3000}x",
            "Fro\u{1e3f} x",
            "From here on, text.",
            "// -*- Mode: GLSL -*-",
            "{% extends \"base.html\" %}",
            "syntax = \"proto3\";",
            "# -*- pip-requirements -*-",
            "#vim: set ft=requirements",
            "# Requirements",
            "GET /index.html HTTP/1.1",
            "HTTP/1.1 200 OK",
            "-----BEGIN RSA PRIVATE KEY-----",
            "// -*- Odin -*-",
            "# ada",
            "# Über",
            "{",
            "echo",
            "",
        ];
        for l in samples {
            lines.push(l.to_owned());
            lines.push(l.to_ascii_uppercase());
            lines.push(l.to_ascii_lowercase());
            lines.push(format!(" {l}"));
        }
        let (claimed, _) = first_lines_agree(&lines);
        assert!(claimed > 200, "the table claims {claimed} lines");
    }

    /// [`first_lines_agree_with_the_set`] on real files' first lines, a line each in the file
    /// `ADA_FIRST_LINES` names: e.g. `head -qn1` of every file under `/usr/bin` and a few
    /// checkouts.
    #[test]
    #[ignore]
    fn first_lines_of_real_files_agree() {
        let path = std::env::var("ADA_FIRST_LINES").expect("ADA_FIRST_LINES");
        let bytes = std::fs::read(path).unwrap();
        let text = String::from_utf8_lossy(&bytes);
        let lines: Vec<String> = text.lines().map(str::to_owned).collect();
        let (claimed, asked) = first_lines_agree(&lines);
        println!(
            "{} lines: {claimed} claimed, {asked} asked the regexes",
            lines.len()
        );
    }

    /// ada-parse's first-line table walks the set's first-line regexes in the set's order, and
    /// ada's list of them (`cargo xtask names`) is in the same: `first_line_asking` asks about
    /// a regex by its place.
    #[test]
    fn the_first_line_table_follows_the_set() {
        let set: Vec<&str> = reference::syntaxes()
            .syntaxes()
            .iter()
            .filter(|s| s.first_line_match.is_some())
            .map(|s| &*s.name)
            .collect();
        let table: Vec<&str> = ada_parse::first_line_syntaxes().collect();
        let listed: Vec<&str> = names::FIRST_LINES.iter().map(|&(name, _)| name).collect();
        assert_eq!(table, set, "ada-parse's first-line table");
        assert_eq!(listed, set, "run `cargo xtask names`");
    }

    /// The `regex` crate reads every first-line regex of the set but XML's and Dockerfile's,
    /// whose lookarounds and back-reference ada-parse's table decides itself.
    #[test]
    fn the_regex_crate_reads_the_first_line_regexes() {
        let refused: Vec<&str> = names::FIRST_LINES
            .iter()
            .filter(|(_, regex)| regex::Regex::new(regex).is_err())
            .map(|&(name, _)| name)
            .collect();
        assert_eq!(refused, ["XML", "Dockerfile"]);
        for name in refused {
            assert!(
                Lang::from_name(name).is_some(),
                "{name}: decided by the table"
            );
        }
    }

    /// Every first-line regex of the set: ada-parse's table holds a test for each. A new one,
    /// or a changed regex, needs a look at that table.
    #[test]
    fn the_first_line_regexes() {
        let regexes: Vec<String> = reference::syntaxes()
            .syntaxes()
            .iter()
            .filter_map(|s| Some(format!("{}: {}", s.name, s.first_line_match.as_ref()?)))
            .collect();
        insta::with_settings!({ snapshot_suffix => "onig" }, {
            insta::assert_snapshot!(regexes.join("\n"));
        });
    }

    /// A file's or a fence's language is named without syntect (ADR-43): the list `cargo
    /// xtask names` writes is the set's names and extensions, in its order.
    #[test]
    fn the_name_list_is_the_sets() {
        let mut from_set = String::new();
        for s in reference::syntaxes().syntaxes() {
            from_set.push_str(&s.name);
            for e in &s.file_extensions {
                from_set.push('\t');
                from_set.push_str(e);
            }
            from_set.push('\n');
        }
        assert!(from_set == names::LIST, "run `cargo xtask names`");
    }

    /// A literal's punctuation takes the literal's color in every built-in theme (HL-005): a
    /// number's `.` and `0x` (past tokyonight's `punctuation.separator` too), a Clojure
    /// keyword's `:`, a character's `?`, an entity's `&` and `;`; a Lisp keyword's `:` as the
    /// keyword (X-009). An escape's keeps its own, and so does `pkg:sym`'s accessor.
    #[test]
    fn a_literals_punctuation_reads_in_its_color() {
        // language, line, the punctuation's byte, a byte of the literal's body
        let whole = [
            ("python", "x = 2.5", 5, 4),
            ("python", "x = 0x1F", 4, 6),
            ("rust", "let x = 0x1F;", 8, 10),
            ("json", "[2.5]", 2, 1),
            ("clojure", "(f :keys)", 3, 4),
            ("elisp", "(f ?a)", 3, 4),
            // X-009: a keyword's `:`, `::` and Racket's `#:`
            ("lisp", "(f :keys ::k)", 3, 4),
            ("lisp", "(f :keys ::k)", 10, 11),
            ("racket", "(f #:kw 1)", 3, 5),
            ("html", "<p>&amp;</p>", 3, 4),
            ("html", "<p>&amp;</p>", 7, 4),
        ];
        let at = |spans: &CodeSpans, byte: u32| {
            let mut runs = spans.line(0).into_iter();
            runs.find(|r| r.end > byte).unwrap().rule
        };
        for theme in Theme::builtins() {
            let rules = SyntaxTheme::new(&theme.syntax);
            for (lang, line, punct, body) in whole {
                let spans = highlight(1, lang, line, &rules);
                let (p, b) = (at(&spans, punct), at(&spans, body));
                assert_eq!(
                    rule_style(p, &theme.syntax),
                    rule_style(b, &theme.syntax),
                    "{}: {lang} {line:?} byte {punct}: {:?} against {:?}",
                    theme.name,
                    theme.syntax.get(usize::from(p.0)),
                    theme.syntax.get(usize::from(b.0)),
                );
            }
            // `pkg:sym`'s `:` is an accessor, not a keyword's
            let spans = highlight(1, "lisp", "(cl:car x)", &rules);
            let rule = at(&spans, 3);
            assert!(
                theme.syntax[usize::from(rule.0)]
                    .0
                    .starts_with("punctuation"),
                "{}: {:?}",
                theme.name,
                theme.syntax[usize::from(rule.0)]
            );
            // Lisp's `~~`: the escape's `~` isn't the constant's
            let spans = highlight(1, "lisp", "(format t \"~~\")", &rules);
            let rule = at(&spans, 11);
            assert!(
                !theme.syntax[usize::from(rule.0)]
                    .0
                    .starts_with("constant.character punctuation"),
                "{}: {:?}",
                theme.name,
                theme.syntax[usize::from(rule.0)]
            );
        }
    }

    /// A Lisp list's parens color by depth (X-030), cycling through the six rules, an opener and
    /// its closer alike, across lines, a parameter list's and Scheme's `[…]` too, Clojure's
    /// vectors and maps; a theme without the rules colors them as `punctuation`, as bat's
    /// grammar does.
    #[test]
    fn lisp_parens_color_by_depth() {
        // seven deep across a line, so the seventh pair is the first's depth again
        let common = "(a (b (c\n(d (e (f (g)))))) (h))\n(defun f (x) (car x))\n";
        let scheme = "(a (b [c\n(d {e (f (g))})]) [h])\n(define (f x) [car x])\n";
        let clojure = "(a (b [c\n(d {:e (f (g))})]) #{h})\n(defn f [x] {:k (car x)})\n";
        let langs = [
            ("lisp", common),
            ("elisp", common),
            ("scheme", scheme),
            ("racket", scheme),
            ("clojure", clojure),
        ];
        for (lang, text) in langs {
            for theme in Theme::builtins() {
                let rules = SyntaxTheme::new(&theme.syntax);
                let spans = highlight(1, lang, text, &rules);
                let mut depth = 0usize;
                for (n, line) in text.lines().enumerate() {
                    for (i, c) in line.bytes().enumerate() {
                        let closes = matches!(c, b')' | b']' | b'}');
                        // Clojure's `#{` is its set's opener whole
                        let set = c == b'#' && line.as_bytes().get(i + 1) == Some(&b'{');
                        if !closes && !set && !matches!(c, b'(' | b'[' | b'{') {
                            continue;
                        }
                        if i > 0 && c == b'{' && line.as_bytes()[i - 1] == b'#' {
                            continue;
                        }
                        depth -= usize::from(closes);
                        let run = spans
                            .line(n as u32)
                            .into_iter()
                            .find(|r| r.end as usize > i)
                            .unwrap();
                        assert_eq!(
                            theme.syntax[usize::from(run.rule.0)].0,
                            LISP_DEPTHS[depth % 6],
                            "{}: {lang} line {n} byte {i}",
                            theme.name
                        );
                        depth += usize::from(!closes);
                    }
                }
                assert_eq!(depth, 0);
                // without the rules, plain punctuation
                let mut syntax = theme.syntax.clone();
                syntax.retain(|(scope, _)| !LISP_DEPTHS.contains(&&**scope));
                let spans = highlight(1, lang, text, &SyntaxTheme::new(&syntax));
                let rule = spans.line(0)[0].rule;
                assert_eq!(
                    syntax[usize::from(rule.0)].0,
                    "punctuation",
                    "{}",
                    theme.name
                );
            }
        }
    }

    /// The themes' rules that color a Lisp list's parens by depth (X-030).
    const LISP_DEPTHS: [&str; 6] = [
        "meta.depth-1 punctuation",
        "meta.depth-2 punctuation",
        "meta.depth-3 punctuation",
        "meta.depth-4 punctuation",
        "meta.depth-5 punctuation",
        "meta.depth-6 punctuation",
    ];

    /// ada's scope selectors pick syntect's rule (ADR-43), in every built-in theme: for every
    /// kind of every lexer with a fixed set of kinds, under its base scope, and for stacks made
    /// of the themes' own selectors' scopes, which reach the exclusions and the paths.
    #[test]
    fn selectors_pick_syntects_rules() {
        let mut stacks: Vec<Vec<&str>> = Vec::new();
        for lang in Lang::ALL {
            for kind in 0..lang.kind_count() {
                let mut stack = vec![lang.base()];
                stack.extend(lang.scopes(kind));
                stacks.push(stack);
            }
        }
        let themes = Theme::builtins();
        let words: Vec<&str> = themes
            .iter()
            .flat_map(|t| &t.syntax)
            .flat_map(|(sel, _)| sel.split([',', '|', ' ', '-']))
            .filter(|w| !w.is_empty())
            .collect();
        for (i, w) in words.iter().enumerate() {
            let next = words[(i * 7 + 3) % words.len()];
            stacks.push(vec!["source.rust", w, next]);
            stacks.push(vec!["text.html", next, "meta.block", w]);
        }
        let mut checked = 0;
        for theme in &themes {
            let ours = SyntaxTheme::new(&theme.syntax);
            let theirs = reference::theme(&ours);
            for stack in &stacks {
                let want = reference::rule(&theirs, stack);
                assert_eq!(ours.rule(stack), want, "{}: {stack:?}", theme.name);
                checked += 1;
            }
        }
        assert!(checked > 10_000, "{checked} stacks");
    }

    fn rule_names(theme: &Theme, spans: &CodeSpans, line: &str, n: u32) -> Vec<(String, String)> {
        let mut start = 0;
        spans
            .line(n)
            .iter()
            .map(|r| {
                // syntect's last run takes the line's `\n` too
                let end = (r.end as usize).min(line.len()).max(start);
                let text = line[start..end].to_owned();
                start = end;
                let rule = theme
                    .syntax
                    .get(usize::from(r.rule.0))
                    .map_or("-".to_owned(), |(s, _)| s.to_string());
                (text, rule)
            })
            .collect()
    }

    #[test]
    fn runs_name_the_theme_rules() {
        let theme = Theme::builtin();
        let st = SyntaxTheme::new(&theme.syntax);
        let text = "fn main() {\n\tlet s = \"hi\"; // greet\n}\n";
        let spans = highlight(1, "rust", text, &st);
        let line = expand_tabs("\tlet s = \"hi\"; // greet");
        let runs = rule_names(&theme, &spans, &line, 1);
        let find = |t: &str| runs.iter().find(|(x, _)| x.contains(t)).map(|(_, r)| &**r);
        assert_eq!(find("hi"), Some("string"));
        assert_eq!(find("greet"), Some("comment"));
        assert_eq!(find("//"), Some("punctuation.definition.comment"));
        assert_eq!(find("let"), Some("storage.type"));
        // runs cover the line exactly, with no newline
        assert_eq!(
            spans.line(1).last().map(|r| r.end as usize),
            Some(line.len())
        );
        assert!(
            line.starts_with("    let"),
            "tabs are expanded before highlighting"
        );
        assert_eq!(spans.line(3), &[]);
    }

    /// A line's runs past its first byte, a diff's mark, as runs of the text after it.
    fn past_mark(runs: &[Run]) -> Vec<Run> {
        runs.iter()
            .filter(|r| r.end > 1)
            .map(|r| Run {
                end: r.end - 1,
                rule: r.rule,
            })
            .collect()
    }

    /// X-174: a diff's lines in their file's language, each side from its own state, both
    /// fresh at each hunk; the section text the new file's; the changed lines tinted.
    #[test]
    fn a_diffs_lines_read_in_their_files_language() {
        let st = SyntaxTheme::new(&Theme::builtin().syntax);
        let text = "diff --git a/m.c b/m.c\n--- a/m.c\n+++ b/m.c\n\
                    @@ -1,2 +1,2 @@ int main(void)\n-/* gone\n+int x; // kept\n still */ int y;\n";
        let spans = highlight(1, "diff", text, &st);
        let c = |line: &str| highlight(1, "c", line, &st).line(0);
        let tints: Vec<_> = (0..7).map(|n| spans.tint(n)).collect();
        assert_eq!(
            tints,
            [
                None,
                None,
                None,
                None,
                Some(Tint::Deleted),
                Some(Tint::Inserted),
                None
            ]
        );
        // the old side opens a comment the new side never sees
        assert_eq!(past_mark(&spans.line(4)), c("/* gone"));
        assert_eq!(past_mark(&spans.line(5)), c("int x; // kept"));
        assert_eq!(past_mark(&spans.line(6)), c("still */ int y;"));
        // a context line's mark is plain
        assert_eq!(spans.line(6)[0].rule, Rule(Rule::NONE));
        // the mark keeps Diff's rule
        let diff_mark = |line: &str| highlight(1, "diff", line, &st).line(0)[0];
        assert_eq!(spans.line(4)[0], diff_mark("-x"));
        // the section text in C, the rest of the hunk header as Diff has it
        let section = text.lines().nth(3).unwrap().find("int").unwrap() as u32;
        let shifted: Vec<_> = (spans.line(3).into_iter())
            .filter(|r| r.end > section)
            .collect();
        let main = c("int main(void)");
        assert_eq!(shifted.len(), main.len());
        for (a, b) in shifted.iter().zip(&main) {
            assert_eq!((a.end - section, a.rule), (b.end, b.rule));
        }

        // `diff -u`'s timestamps after a tab, which the block's expanded tabs would make spaces
        // of: the name before it all the same (X-176)
        let text = "--- m.c\t2026-11-20 10:00:00\n+++ m.c\t2026-11-20 10:00:00\n@@ -1 +1 @@\n\
                    -int a;\n+int b;\n";
        let spans = highlight(1, "diff", text, &st);
        assert_eq!(past_mark(&spans.line(4)), c("int b;"));
    }

    /// X-174: a hunk's lines are its lines whatever they start with, the hunk's end where its
    /// counts run out; with no language for the file, its text plain on the tint (PGR-006).
    #[test]
    fn a_diffs_hunks_are_counted() {
        let st = SyntaxTheme::new(&Theme::builtin().syntax);
        let text = "--- a/notes.rst\n+++ b/notes.rst\n@@ -1,2 +1,2 @@\n--- a rule\n+++ a rule\n \
                    context\n+past the hunk\n";
        let spans = highlight(1, "diff", text, &st);
        let alone = |line: &str| highlight(1, "diff", line, &st).line(0);
        let tints: Vec<_> = (0..7).map(|n| spans.tint(n)).collect();
        let (del, ins) = (Some(Tint::Deleted), Some(Tint::Inserted));
        assert_eq!(tints, [None, None, None, del, ins, None, None]);
        // removed and added lines, not file headers: the mark Diff's, the text plain
        assert_eq!(spans.line(3), &alone("-x")[..1]);
        assert_eq!(spans.line(4), &alone("+x")[..1]);
        assert_eq!(spans.line(5), &[]);
        assert_eq!(spans.line(6), alone("+past the hunk").as_slice());

        // a side's missing last newline, noted mid-hunk, doesn't end it
        let text = "--- a/m.c\n+++ b/m.c\n@@ -1 +1 @@\n-int a;\n\\ No newline at end of file\n\
                    +int b;\n\\ No newline at end of file\n";
        let spans = highlight(1, "diff", text, &st);
        assert_eq!(spans.tint(5), Some(Tint::Inserted));
        assert_eq!(
            spans.line(4),
            alone("\\ No newline at end of file").as_slice()
        );
    }

    /// X-176: a context diff's hunk, its old file's section and then its new one's, each counted
    /// from its range, its mark two bytes wide; a context line on its section's side alone.
    #[test]
    fn a_context_diffs_sections_read_in_their_files_language() {
        let st = SyntaxTheme::new(&Theme::builtin().syntax);
        let text = "*** m.c\t2026-11-20 10:00:00\n--- m.c\t2026-11-20 10:00:00\n***************\n\
                    *** 1,3 ****\n  int a;\n! /* gone\n  int b;\n--- 1,3 ----\n  int a;\n\
                    ! int x; // kept\n  int b;\n***************\n*** 9 ****\n- int z;\n--- 8 ----\n\
                    - past the hunk\n";
        let spans = highlight(1, "diff", text, &st);
        let c = |text: &str, n: u32| highlight(1, "c", text, &st).line(n);
        let past = |runs: &[Run]| -> Vec<Run> {
            let runs = runs.iter().filter(|r| r.end > 2);
            runs.map(|r| Run {
                end: r.end - 2,
                rule: r.rule,
            })
            .collect()
        };
        let (del, ins) = (Some(Tint::Deleted), Some(Tint::Inserted));
        let tints: Vec<_> = (0..16).map(|n| spans.tint(n)).collect();
        assert_eq!(
            tints,
            [
                None, None, None, None, None, del, None, None, None, ins, None, None, None, del,
                None, None
            ]
        );
        // the old section's comment goes on in its context line; the new one never opens it
        assert_eq!(past(&spans.line(5)), c("/* gone", 0));
        assert_eq!(past(&spans.line(6)), c("/* gone\nint b;", 1));
        assert_eq!(past(&spans.line(9)), c("int x; // kept", 0));
        assert_eq!(past(&spans.line(10)), c("int b;", 0));
        // `!` keeps Diff's rule; a range and the stars too
        let diff = |line: &str| highlight(1, "diff", line, &st).line(0);
        assert_eq!(spans.line(9)[0].rule, diff("! x")[0].rule);
        assert_eq!(spans.line(2), diff("***************").as_slice());
        assert_eq!(spans.line(7), diff("--- 1,3 ----").as_slice());
        // a section with no change left out, and past the hunk Diff's line alone
        assert_eq!(past(&spans.line(13)), c("int z;", 0));
        assert_eq!(spans.line(15), diff("- past the hunk").as_slice());
        streams_as_whole(text, &st);

        // `*** ` names the old file and the `--- ` after it the new one; `-p`'s section text in
        // the new file's language
        let text = "*** m.py\n--- m.c\n*************** int main(void)\n*** 1 ****\n! # py\n\
                    --- 1 ----\n! x; // c\n";
        let spans = highlight(1, "diff", text, &st);
        let py = highlight(1, "python", "# py", &st).line(0);
        assert_eq!(past(&spans.line(4)), py);
        assert_eq!(past(&spans.line(6)), c("x; // c", 0));
        let section: Vec<_> = (spans.line(2).into_iter()).filter(|r| r.end > 16).collect();
        let main = c("int main(void)", 0);
        assert_eq!(section.len(), main.len());
        assert_eq!(
            section.last().map(|r| r.end - 16),
            main.last().map(|r| r.end)
        );
        streams_as_whole(text, &st);
    }

    /// X-176: a merge's combined diff, its mark a column a parent: the result's lines on the new
    /// side, a parent's alone on the old one, the hunk's end where every count runs out.
    #[test]
    fn a_combined_diffs_lines_read_by_the_results_side() {
        let st = SyntaxTheme::new(&Theme::builtin().syntax);
        let text = "diff --cc m.c\nindex 1111111,2222222..3333333\n\
                    @@@ -1,4 -1,2 +1,4 @@@ int main(void)\n  int a;\n- /* ours\n +int b; // theirs\n\
                    ++int c;\n  int d */;\n +past the hunk\n";
        let spans = highlight(1, "diff", text, &st);
        let c = |text: &str| highlight(1, "c", text, &st).line(0);
        let past = |runs: &[Run]| -> Vec<Run> {
            let runs = runs.iter().filter(|r| r.end > 2);
            runs.map(|r| Run {
                end: r.end - 2,
                rule: r.rule,
            })
            .collect()
        };
        let (del, ins) = (Some(Tint::Deleted), Some(Tint::Inserted));
        let tints: Vec<_> = (0..9).map(|n| spans.tint(n)).collect();
        assert_eq!(tints, [None, None, None, None, del, ins, ins, None, None]);
        // the first parent's comment is the old side's: the result's lines never see it
        assert_eq!(past(&spans.line(4)), c("/* ours"));
        assert_eq!(past(&spans.line(5)), c("int b; // theirs"));
        assert_eq!(past(&spans.line(7)), c("int d */;"));
        // the marks Diff's `-` and `+`, two columns wide; past the hunk, Diff's line alone
        let diff = |line: &str| highlight(1, "diff", line, &st).line(0);
        assert_eq!(spans.line(4)[0].rule, diff("-x")[0].rule);
        assert_eq!(spans.line(5)[0].rule, diff("+x")[0].rule);
        assert_eq!(spans.line(4)[0].end, 2);
        assert_eq!(spans.line(8), diff(" +past the hunk").as_slice());
        streams_as_whole(text, &st);
    }

    /// X-174: a diff printed a piece at a time reads as the whole does, its file and both sides'
    /// states carried from piece to piece.
    #[test]
    fn a_streamed_diff_reads_as_the_whole() {
        let st = SyntaxTheme::new(&Theme::builtin().syntax);
        let text = "--- a/m.py\n+++ b/m.py\n@@ -1,3 +1,3 @@\n-s = \"\"\"open\n+s = 1  # open\n \
                    still\"\"\" + 2\n x = 3\n";
        let whole = highlight(1, "diff", text, &st);
        assert_eq!(whole.tint(4), Some(Tint::Inserted));
        assert!(!whole.words(3).is_empty(), "a pair's changed words");
        let mut carrier = Carrier::new(Carry::Lang(Lang::Diff), &st);
        let lines: Vec<&str> = text.split_inclusive('\n').collect();
        let mut n = 0;
        for (a, b) in [(0, 4), (4, 5), (5, lines.len())] {
            let ahead = lines[b..].concat();
            let spans = carrier.highlight(1, &lines[a..b].concat(), &[&ahead]);
            for i in 0..(b - a) as u32 {
                assert_eq!(spans.line(i), whole.line(n), "line {n}");
                assert_eq!(spans.tint(i), whole.tint(n), "line {n}");
                assert_eq!(spans.words(i), whole.words(n), "line {n}");
                n += 1;
            }
        }
    }

    /// `text`, a diff, highlighted a piece at a time, cut at each of its lines in turn, reads as
    /// the whole does.
    fn streams_as_whole(text: &str, st: &SyntaxTheme) {
        let whole = highlight(1, "diff", text, st);
        let lines: Vec<&str> = text.split_inclusive('\n').collect();
        for cut in 1..lines.len() {
            let mut carrier = Carrier::new(Carry::Lang(Lang::Diff), st);
            let mut n = 0;
            for (a, b) in [(0, cut), (cut, lines.len())] {
                let ahead = lines[b..].concat();
                let spans = carrier.highlight(1, &lines[a..b].concat(), &[&ahead]);
                for i in 0..(b - a) as u32 {
                    assert_eq!(spans.line(i), whole.line(n), "cut {cut}, line {n}");
                    assert_eq!(spans.tint(i), whole.tint(n), "cut {cut}, line {n}");
                    assert_eq!(spans.words(i), whole.words(n), "cut {cut}, line {n}");
                    n += 1;
                }
            }
        }
    }

    /// PGR-006: a rename to another extension reads each side in its own file's language,
    /// a context line in the new one's; a file of no language ada lexes is tinted, its text
    /// plain; a markdown file's lines are markdown's (X-189).
    #[test]
    fn a_renames_sides_read_in_their_own_languages() {
        let st = SyntaxTheme::new(&Theme::builtin().syntax);
        let text = "diff --git a/m.py b/m.rs\nsimilarity index 80%\nrename from m.py\n\
                    rename to m.rs\n--- a/m.py\n+++ b/m.rs\n@@ -1,2 +1,2 @@\n-# gone\n\
                    +// kept\n let x = 1;\n";
        let spans = highlight(1, "diff", text, &st);
        let lang = |lang: &str, line: &str| highlight(1, lang, line, &st).line(0);
        assert_eq!(past_mark(&spans.line(7)), lang("python", "# gone"));
        assert_ne!(lang("python", "# gone"), lang("rust", "# gone"));
        assert_eq!(past_mark(&spans.line(8)), lang("rust", "// kept"));
        assert_eq!(past_mark(&spans.line(9)), lang("rust", "let x = 1;"));
        assert_eq!(spans.tint(7), Some(Tint::Deleted));
        streams_as_whole(text, &st);

        let text = "diff --git a/README.adoc b/README.adoc\n--- a/README.adoc\n+++ b/README.adoc\n\
                    @@ -1 +1 @@\n-# Old\n+# New\n";
        let spans = highlight(1, "diff", text, &st);
        let mark = |line: &str| highlight(1, "diff", line, &st).line(0)[0];
        assert_eq!(
            (spans.tint(4), spans.tint(5)),
            (Some(Tint::Deleted), Some(Tint::Inserted))
        );
        assert_eq!(spans.line(4), [mark("-x")]);
        assert_eq!(spans.line(5), [mark("+x")]);
        assert_eq!(changed(spans.words(5)), [(3, 6)]);

        let text = "diff --git a/README.md b/README.md\n--- a/README.md\n+++ b/README.md\n\
                    @@ -1,3 +1,3 @@\n # Title\n-**old**\n+*new*\n";
        let spans = highlight(1, "diff", text, &st);
        assert_eq!(past_mark(&spans.line(4)), lang("markdown", "# Title"));
        assert_eq!(past_mark(&spans.line(6)), lang("markdown", "*new*"));
        assert!(lang("markdown", "*new*").len() > 1, "markdown's colors");

        // a `---` below a note's first line opens no front matter (PGR-019)
        let hunk = |at: &str| {
            let text = format!(
                "diff --git a/n.md b/n.md\n--- a/n.md\n+++ b/n.md\n@@ {at} @@\n ---\n-**old**\n+*new*\n"
            );
            streams_as_whole(&text, &st);
            past_mark(&highlight(1, "diff", &text, &st).line(6))
        };
        assert_eq!(hunk("-4,2 +4,2"), lang("markdown", "*new*"));
        assert_ne!(hunk("-1,2 +1,2"), lang("markdown", "*new*"));
    }

    /// PGR-006: a hunk that counts more lines than it has (a patch edited by hand) ends at the
    /// next file's `---`, `+++` and `@@`, which name its language; a lone `---`, `+++` pair in
    /// a hunk is its lines.
    #[test]
    fn a_miscounted_hunk_ends_at_the_next_files_headers() {
        let st = SyntaxTheme::new(&Theme::builtin().syntax);
        let text = "--- a/x.c\n+++ b/x.c\n@@ -1,5 +1,5 @@\n-int a;\n+int b;\n--- a/y.rs\n\
                    +++ b/y.rs\n@@ -1 +1 @@\n-let x = 1;\n+let x = 2;\n";
        let spans = highlight(1, "diff", text, &st);
        let alone = |line: &str| highlight(1, "diff", line, &st).line(0);
        let rust = |line: &str| highlight(1, "rust", line, &st).line(0);
        assert_eq!(spans.line(5), alone("--- a/y.rs").as_slice());
        assert_eq!(spans.tint(5), None);
        assert_eq!(past_mark(&spans.line(9)), rust("let x = 2;"));
        assert_eq!(changed(spans.words(9)), [(9, 10)]);
        streams_as_whole(text, &st);
        // with no `@@` after them, they're the hunk's
        let text = "--- a/x.c\n+++ b/x.c\n@@ -1,2 +1,2 @@\n--- a/y.rs\n+++ b/y.rs\n";
        let spans = highlight(1, "diff", text, &st);
        assert_eq!(spans.tint(3), Some(Tint::Deleted));
        assert_eq!(spans.tint(4), Some(Tint::Inserted));
    }

    /// PGR-020: a script no name tells is read by its `#!` line in a hunk from its top, each side
    /// by its own, and so are the file's later hunks; not by a line that isn't its first.
    #[test]
    fn a_diffs_script_goes_by_its_first_line() {
        let st = SyntaxTheme::new(&Theme::builtin().syntax);
        let lang = |lang: &str, line: &str| highlight(1, lang, line, &st).line(0);
        let read = |hunks: &str| {
            let text = format!("diff --git a/run b/run\n--- a/run\n+++ b/run\n{hunks}");
            streams_as_whole(&text, &st);
            highlight(1, "diff", &text, &st)
        };
        let spans = read(
            "@@ -1,2 +1,2 @@\n #!/bin/sh\n-echo \"$a\"\n+echo \"$b\"\n@@ -9 +9 @@\n-if x; then\n+if y; then\n",
        );
        assert_eq!(past_mark(&spans.line(5)), lang("bash", "echo \"$a\""));
        assert_eq!(past_mark(&spans.line(9)), lang("bash", "if y; then"));
        assert!(lang("bash", "if y; then").len() > 1, "highlighted");

        let spans = read(
            "@@ -1,2 +1,2 @@\n-#!/bin/sh\n-if x; then # a\n+#!/usr/bin/env python3\n+import os # a\n",
        );
        assert_eq!(past_mark(&spans.line(5)), lang("bash", "if x; then # a"));
        assert_eq!(past_mark(&spans.line(7)), lang("python", "import os # a"));

        // a new file's, its old side `/dev/null`
        let spans = highlight(
            1,
            "diff",
            "diff --git a/run b/run\nnew file mode 100755\n--- /dev/null\n+++ b/run\n\
             @@ -0,0 +1,2 @@\n+#!/bin/bash\n+if y; then\n",
            &st,
        );
        assert_eq!(past_mark(&spans.line(6)), lang("bash", "if y; then"));

        for hunk in [
            "@@ -5,2 +5,2 @@\n #!/bin/sh\n-if x; then\n+if y; then\n",
            "@@ -1,2 +1,2 @@\n # x\n-#!/bin/sh\n+if y; then\n",
        ] {
            assert_eq!(past_mark(&read(hunk).line(6)), [], "{hunk}");
        }
    }

    /// HL-022: a script whose name looks like an extension goes by its `#!` line in a diff too, and a
    /// `.inc` is the C family's beside a file of it, where its lines end as C's do.
    #[test]
    fn a_diffs_names_that_mislead() {
        let st = SyntaxTheme::new(&Theme::builtin().syntax);
        let lang = |lang: &str, line: &str| highlight(1, lang, line, &st).line(0);
        let file = |name: &str, hunk: &str| {
            format!("diff --git a/{name} b/{name}\n--- a/{name}\n+++ b/{name}\n{hunk}")
        };
        let perl = "my $x = shift; # a";
        let hunk = format!("@@ -1,2 +1,2 @@\n #!/usr/bin/perl -w\n-1;\n+{perl}\n");
        let text = file("x.cgi", &hunk);
        streams_as_whole(&text, &st);
        let spans = highlight(1, "diff", &text, &st);
        assert_ne!(lang("perl", perl), lang("ruby", perl));
        assert_eq!(past_mark(&spans.line(6)), lang("perl", perl));
        // a hunk that isn't from the top doesn't say
        let text = file("x.cgi", &format!("@@ -9 +9 @@\n-1;\n+{perl}\n"));
        let spans = highlight(1, "diff", &text, &st);
        assert_eq!(past_mark(&spans.line(5)), lang("ruby", perl));

        let code = "  return x0;";
        let inc = file(
            "bn.cc.inc",
            &format!("@@ -9 +9 @@\n-  return 0;\n+{code}\n"),
        );
        let cc = file("bn.cc", "@@ -1 +1 @@\n-int a;\n+int b;\n");
        let text = format!("{cc}{inc}");
        streams_as_whole(&text, &st);
        let spans = highlight(1, "diff", &text, &st);
        assert_eq!(past_mark(&spans.line(11)), lang("cpp", code));
        assert_ne!(lang("cpp", code), lang("armasm", code));
        let mov = "    movq %rsp, %rbp";
        let asm = file("a.inc", &format!("@@ -9 +9 @@\n-    ret\n+{mov}\n"));
        let spans = highlight(1, "diff", &format!("{cc}{asm}"), &st);
        assert_eq!(past_mark(&spans.line(11)), lang("x86asm", mov));
    }

    /// PGR-020: a piped word diff's lines, which have no marks, read in their file's language, each
    /// side without the other's words; the words are on their tint, a whole line's on the line's.
    #[test]
    fn a_word_diffs_lines_read_in_their_files_language() {
        let st = SyntaxTheme::new(&Theme::builtin().syntax);
        let rust = |line: &str| highlight(1, "rust", line, &st).line(0);
        let head = "diff --git a/x.rs b/x.rs\n--- a/x.rs\n+++ b/x.rs\n@@ -1,6 +1,8 @@\n";
        let read = |hunks: &str| {
            let text = format!("{head}{hunks}");
            streams_as_whole(&text, &st);
            highlight(1, "diff", &text, &st)
        };
        let spans = read(
            "    let a[-1] = [-1;-]{+\"3\";+} // x\nfn a() {\n\n{+fn c() -> u32 { 1 }+}\n\
             [-/* gone-]\nlet y = 2;\n@@ -20 +22 @@\n    x[-(a)-]\ncommit 1234567\n",
        );
        assert_eq!(spans.line(5), rust("fn a() {"));
        assert_eq!(spans.line(6), []);
        let tints: Vec<_> = (4..10).map(|n| spans.tint(n)).collect();
        let (del, ins) = (Some(Tint::Deleted), Some(Tint::Inserted));
        assert_eq!(tints, [None, None, None, ins, del, None]);
        assert_eq!(changed(spans.words(4)), [(16, 22), (22, 30)]);
        assert!(spans.words(7).is_empty());
        // a word's rule is its own side's; the brackets the marks'
        let line = "    let a[-1] = [-1;-]{+\"3\";+} // x";
        let at = |n: u32, line: &str, piece: &str| {
            let byte = line.find(piece).unwrap() as u32;
            (spans.line(n).iter())
                .find(|r| r.end > byte)
                .map(|r| r.rule)
        };
        let in_rust = |line: &str, piece: &str| {
            let byte = line.find(piece).unwrap() as u32;
            rust(line).iter().find(|r| r.end > byte).map(|r| r.rule)
        };
        assert_eq!(
            at(4, line, "\"3\""),
            in_rust("    let x = \"3\"; // x", "\"3\"")
        );
        assert_eq!(at(4, line, "1;"), in_rust("    let x = 1; // x", "1;"));
        assert_eq!(at(4, line, "// x"), in_rust("    let x = 1; // x", "// x"));
        let mark = |line: &str| highlight(1, "diff", line, &st).line(0)[0].rule;
        assert_eq!(at(4, line, "[-1;"), Some(mark("-x")));
        assert_eq!(at(4, line, "{+"), Some(mark("+x")));
        // the old side's open comment stays its own
        assert_eq!(spans.line(9), rust("let y = 2;"));
        // the next hunk, all indented, is one too; a commit's line ends it
        assert_eq!(changed(spans.words(11)), [(5, 12)]);
        assert_eq!(
            spans.line(12),
            highlight(1, "diff", "commit 1234567", &st).line(0)
        );

        // a hunk that starts with a list's item, from its first line with no mark on
        let spans = read("- item\nfn a() {\n{+let x = 1;+}\n");
        assert_eq!(spans.line(5), rust("fn a() {"));
        assert_eq!(spans.tint(6), Some(Tint::Inserted));

        // a line too long to compare words in has its colors, not their tint: painting took 45 s
        // for a line of 100,000 of them
        let long = "[-a-]{+b+} ".repeat(1500);
        let spans = read(&format!("fn a() {{\n{{+x+}}\n{long}\n"));
        assert!(spans.words(6).is_empty());
        assert_eq!(spans.line(6)[0].rule, mark("-x"));

        // no word diff: a context line's text with brackets, and a hunk's lines miscounted
        let spans = read(" a [-b-] c\n-let x = 1;\n+let x = 2;\n d\n");
        assert_eq!(spans.tint(5), Some(Tint::Deleted));
        assert!(spans.words(4).is_empty());
        let spans = read("let x = 1;\nlet y = 2;\n");
        assert_eq!(spans.line(4), []);
    }

    /// PGR-006: a `format-patch` mail: its mbox line styled as a commit's, its fields quietly,
    /// its message and diffstat plain, `-`/`+` lines too, and its signature after the last
    /// hunk plain to the next mail.
    #[test]
    fn a_mails_message_and_signature_are_plain() {
        let st = SyntaxTheme::new(&Theme::builtin().syntax);
        let rule = |scope| st.rule(&["source.diff", "meta.header.commit.diff", scope]);
        let (dim, hash) = (
            rule("comment.other.commit.diff"),
            rule("constant.other.hash.diff"),
        );
        let none = Rule(Rule::NONE);
        let from = "From 1234567890abcdef1234567890abcdef12345678 Mon Sep 17 00:00:00 2001";
        let text = format!(
            "{from}\nFrom: A B <a@b>\nDate: Wed, 19 Nov 2026\nSubject: [PATCH] fix: x\n \
             and more\nMessage-Id: <x@y>\n\n- a list item\n+ another\n---\n x.c | 2 +-\n\n\
             diff --git a/x.c b/x.c\n--- a/x.c\n+++ b/x.c\n@@ -1 +1 @@\n-int a;\n+int b;\n\
             -- \n2.43.0\n\n{from}\n"
        );
        let spans = highlight(1, "diff", &text, &st);
        let runs = |n: u32| -> Vec<(u32, Rule)> {
            spans.line(n).iter().map(|r| (r.end, r.rule)).collect()
        };
        let len = from.len() as u32;
        assert_eq!(runs(0), [(4, dim), (5, none), (45, hash), (len, dim)]);
        assert_eq!(runs(1), [(5, dim), (10, none), (15, dim)]);
        assert_eq!(runs(3), [(8, dim), (23, none)]);
        assert_eq!(runs(4), [(9, none)]);
        assert_eq!(runs(5), [(17, dim)]);
        for n in [6, 7, 8, 9, 10, 11, 18, 19, 20] {
            assert!(runs(n).is_empty(), "line {n}: {:?}", runs(n));
        }
        let alone = |line: &str| highlight(1, "diff", line, &st).line(0);
        assert_eq!(spans.line(12), alone("diff --git a/x.c b/x.c").as_slice());
        assert_eq!(spans.tint(17), Some(Tint::Inserted));
        assert_eq!(runs(21), runs(0));
        streams_as_whole(&text, &st);
    }

    /// PGR-006: `--left-right`'s mark before a hash, `--parents`' and `-m`'s `(from …)`
    /// hashes, and `--pretty=raw`'s fields.
    #[test]
    fn commit_lines_of_every_form() {
        let st = SyntaxTheme::new(&Theme::builtin().syntax);
        let rule = |scope| st.rule(&["source.diff", "meta.header.commit.diff", scope]);
        let (dim, hash, git_ref) = (
            rule("comment.other.commit.diff"),
            rule("constant.other.hash.diff"),
            rule("entity.name.tag.ref.diff"),
        );
        let none = Rule(Rule::NONE);
        let text = "commit < 2116fec (from 1234567) (HEAD)\ntree 89abcde\nparent 1234567\n\
                    author A B <a@b> 1700000000 +0100\ngpgsig -----BEGIN\n x\n\n    msg\n\
                    commit 2116fec 1234567 89abcde\n";
        let spans = highlight(1, "diff", text, &st);
        let runs = |n: u32| -> Vec<(u32, Rule)> {
            spans.line(n).iter().map(|r| (r.end, r.rule)).collect()
        };
        assert_eq!(
            runs(0),
            [
                (6, dim),
                (9, none),
                (16, hash),
                (17, none),
                (22, dim),
                (23, none),
                (30, hash),
                (31, dim),
                (32, none),
                (33, dim),
                (37, git_ref),
                (38, dim),
            ]
        );
        assert_eq!(runs(1), [(5, dim), (12, hash)]);
        assert_eq!(runs(2), [(7, dim), (14, hash)]);
        assert_eq!(runs(3), [(7, dim), (11, none), (33, dim)]);
        assert_eq!(runs(4), [(17, dim)]);
        assert_eq!(runs(5), [(2, dim)]);
        assert!(runs(7).is_empty());
        assert_eq!(
            runs(8),
            [
                (6, dim),
                (7, none),
                (14, hash),
                (15, none),
                (22, hash),
                (23, none),
                (30, hash)
            ]
        );
    }

    /// A line's changed words as byte ranges of the line.
    fn changed(words: Words<'_>) -> Vec<(u32, u32)> {
        let mut start = 0;
        let mut out = Vec::new();
        for r in words.0 {
            if r.rule.0 != Tint::SAME {
                out.push((start, r.end));
            }
            start = r.end;
        }
        out
    }

    /// FEAT-023: a change block's removed and added lines paired with their likes, their changed
    /// words marked past their marks; a line like none of the others has none. Across a
    /// `\ No newline` line, and in a file of no known language too, tinted (PGR-006).
    /// A commit's header in `git log -p` is styled quietly: the hash and its refs in color,
    /// labels, punctuation, email and date dimmed, the author and the message plain; the diff
    /// after it reads as Diff's.
    #[test]
    fn a_commits_header_is_styled_quietly() {
        let st = SyntaxTheme::new(&Theme::builtin().syntax);
        let rule = |scope| st.rule(&["source.diff", "meta.header.commit.diff", scope]);
        let (dim, hash, git_ref) = (
            rule("comment.other.commit.diff"),
            rule("constant.other.hash.diff"),
            rule("entity.name.tag.ref.diff"),
        );
        assert!([dim, hash, git_ref].iter().all(|r| r.0 != Rule::NONE));
        let none = Rule(Rule::NONE);
        let text = "commit 2116fec (HEAD -> main, tag: v1)\nAuthor: A B <a@b>\nMerge: 1234567 89abcde\n\
                    Date:   Wed Nov 18\n\n    feat: a thing\n\ndiff --git a/x b/x\nAuthor: x\n";
        let spans = highlight(1, "diff", text, &st);
        let runs = |n: u32| -> Vec<(u32, Rule)> {
            spans.line(n).iter().map(|r| (r.end, r.rule)).collect()
        };
        assert_eq!(
            runs(0),
            [
                (6, dim),
                (7, none),
                (14, hash),
                (15, none),
                (16, dim),
                (20, git_ref),
                (21, none),
                (23, dim),
                (24, none),
                (28, git_ref),
                (29, dim),
                (30, none),
                (34, dim),
                (35, none),
                (37, git_ref),
                (38, dim),
            ]
        );
        assert_eq!(runs(1), [(7, dim), (12, none), (17, dim)]);
        assert_eq!(
            runs(2),
            [(6, dim), (7, none), (14, hash), (15, none), (22, hash)]
        );
        assert_eq!(runs(3), [(18, dim)]);
        for n in [4, 5, 6] {
            assert!(runs(n).is_empty(), "line {n}");
        }
        // past the header, Diff's lexer: `Author:` is no field
        let alone = |line: &str| highlight(1, "diff", line, &st).line(0);
        assert_eq!(spans.line(7), alone("diff --git a/x b/x"));
        assert_eq!(spans.line(8), alone("Author: x"));

        // PGR-004: an annotated tag's header, its message and signature plain to its commit
        let text = "tag v1.0\nTagger: A <a@b>\nDate:   today\n\n- not a change\n\
                    -----BEGIN PGP SIGNATURE-----\ncommit 2116fec\n";
        let spans = highlight(1, "diff", text, &st);
        let runs = |n: u32| -> Vec<(u32, Rule)> {
            spans.line(n).iter().map(|r| (r.end, r.rule)).collect()
        };
        assert_eq!(runs(0), [(3, dim), (4, none), (8, git_ref)]);
        assert_eq!(runs(1), [(7, dim), (10, none), (15, dim)]);
        for n in [3, 4, 5] {
            assert!(runs(n).is_empty(), "line {n}");
        }
        assert_eq!(runs(6), [(6, dim), (7, none), (14, hash)]);
        // a `tag` line without its `Tagger:` is Diff's
        assert_eq!(
            highlight(1, "diff", "tag v1.0\nx\n", &st).line(0),
            alone("tag v1.0")
        );
    }

    #[test]
    fn a_diffs_changed_words_are_marked() {
        let st = SyntaxTheme::new(&Theme::builtin().syntax);
        let text = "--- a/m.rs\n+++ b/m.rs\n@@ -1,3 +1,3 @@\n-let x = foo(a, b);\n\
                    -gone, all of it\n+let y = foo(a, c);\n+something else entirely!\n }\n";
        let spans = highlight(1, "diff", text, &st);
        assert_eq!(changed(spans.words(3)), [(5, 6), (16, 17)]);
        assert_eq!(changed(spans.words(5)), [(5, 6), (16, 17)]);
        for n in [0, 1, 2, 4, 6, 7] {
            assert!(spans.words(n).is_empty(), "line {n}");
        }
        // the words are past the highlighting's runs, which the line's are without them
        let bare = "--- a/m.rs\n+++ b/m.rs\n@@ -1 +1 @@\n+let y = foo(a, c);\n";
        let alone = highlight(1, "diff", bare, &st);
        assert_eq!(spans.line(5), alone.line(3));
        assert_eq!(spans.tint(5), Some(Tint::Inserted));

        let text = "--- a/m.c\n+++ b/m.c\n@@ -1 +1 @@\n-int a;\n\\ No newline at end of file\n\
                    +int b;\n\\ No newline at end of file\n";
        let spans = highlight(1, "diff", text, &st);
        assert_eq!(changed(spans.words(3)), [(5, 6)]);
        assert_eq!(changed(spans.words(5)), [(5, 6)]);

        let text = "--- a/x.unknown\n+++ b/x.unknown\n@@ -1 +1 @@\n-one two\n+one three\n";
        let spans = highlight(1, "diff", text, &st);
        assert_eq!(spans.tint(3), Some(Tint::Deleted));
        assert_eq!(changed(spans.words(3)), [(5, 8)]);
        assert_eq!(changed(spans.words(4)), [(5, 10)]);
    }

    /// PGR-005: a diff without `@@` (a fence, a pasted snippet) has its changed words, in its
    /// file's language when headers name one, until a header of git's shows.
    #[test]
    fn a_diff_without_hunk_headers_has_changed_words() {
        let st = SyntaxTheme::new(&Theme::builtin().syntax);
        let text = " fn f() {\n-    let x = foo(a, b);\n+    let y = foo(a, c);\n }\n";
        let spans = highlight(1, "diff", text, &st);
        assert_eq!(changed(spans.words(1)), [(9, 10), (20, 21)]);
        assert_eq!(changed(spans.words(2)), [(9, 10), (20, 21)]);
        assert_eq!(spans.tint(1), None, "no file, no tint");
        // a file's headers name its language; a second file's end the first's lines
        let text = "--- a/m.rs\n+++ b/m.rs\n-let x = 1;\n+let x = 2;\n--- a/n.rs\n+++ b/n.rs\n\
                    -let y = 1;\n+let y = 2;\n";
        let spans = highlight(1, "diff", text, &st);
        for n in [2, 3, 6, 7] {
            assert_eq!(changed(spans.words(n)), [(9, 10)], "line {n}");
        }
        assert_eq!(spans.tint(3), Some(Tint::Inserted));
        assert!(spans.words(4).is_empty() && spans.tint(4).is_none());
        // after a header of git's, changed lines outside a hunk are no hunk's
        let text = "diff --git a/m.rs b/m.rs\n-let x = 1;\n+let x = 2;\n";
        let spans = highlight(1, "diff", text, &st);
        assert!(spans.words(1).is_empty() && spans.words(2).is_empty());
    }

    /// PGR-005: an added line's whitespace errors on the deleted words' tint, as git colors
    /// them, beside its changed words; a removed line's are none.
    #[test]
    fn whitespace_errors_on_added_lines() {
        let st = SyntaxTheme::new(&Theme::builtin().syntax);
        let deleted = |words: Words<'_>| -> Vec<(u32, u32)> {
            let mut start = 0;
            let mut out = Vec::new();
            for r in words.0 {
                if r.rule.0 == Tint::WORDS_DELETED {
                    out.push((start, r.end));
                }
                start = r.end;
            }
            out
        };
        let text = "--- a/m.rs\n+++ b/m.rs\n@@ -1 +1,2 @@\n-let x = 1;  \n+let x = 2;  \n\
                    +  \tlet z = 3;\n";
        let spans = highlight(1, "diff", text, &st);
        assert_eq!(
            deleted(spans.words(3)),
            [(9, 10)],
            "a removed line's are none"
        );
        assert_eq!(changed(spans.words(4)), [(9, 10), (11, 13)]);
        assert_eq!(deleted(spans.words(4)), [(11, 13)]);
        assert_eq!(deleted(spans.words(5)), [(1, 3)]);
    }

    /// PGR-005: CRLF to LF marks the line's end, which `--color-only` draws on a cell after it.
    #[test]
    fn a_changed_line_end_is_marked() {
        let st = SyntaxTheme::new(&Theme::builtin().syntax);
        let text = "--- a/m.rs\n+++ b/m.rs\n@@ -1 +1 @@\n-let x = 1;\r\n+let x = 1;\n";
        let spans = highlight(1, "diff", text, &st);
        assert_eq!(spans.words(3).end(), Some((11, Tint::Deleted)));
        assert_eq!(spans.words(4).end(), None);
        let theme = Theme::builtin();
        let mut out = Vec::new();
        crate::print::write_color_only(text, Some("diff"), &theme, &mut out).unwrap();
        let out = String::from_utf8(out).unwrap();
        // the text without its SGR sequences
        let plain = |line: &str| {
            let mut s = String::new();
            let mut rest = line;
            while let Some(i) = rest.find('\x1b') {
                s += &rest[..i];
                rest = &rest[i + rest[i..].find('m').unwrap() + 1..];
            }
            s + rest
        };
        let lines: Vec<String> = out.lines().map(plain).collect();
        assert_eq!(lines.len(), 5);
        assert_eq!(lines[3], "-let x = 1; ", "the removed line's end, a cell");
        assert_eq!(lines[4], "+let x = 1;");
    }

    /// FEAT-023: a change block past `BLOCK_LINES` lines has no changed words, nor do its lines
    /// read alone after it.
    #[test]
    fn a_long_change_block_has_no_changed_words() {
        let st = SyntaxTheme::new(&Theme::builtin().syntax);
        let block = |n: usize| {
            let mut t = format!("--- a/m.rs\n+++ b/m.rs\n@@ -1,{n} +1,{n} @@\n");
            for i in 0..n {
                t += &format!("-let x{i} = {i};\n");
            }
            for i in 0..n {
                t += &format!("+let y{i} = {i};\n");
            }
            t
        };
        let spans = highlight(1, "diff", &block(20), &st);
        assert!((3..43).all(|n| !spans.words(n).is_empty()));
        let spans = highlight(1, "diff", &block(40), &st);
        assert!((3..83).all(|n| spans.words(n).is_empty()));
    }

    /// X-174: a diff's `.h` is in the language of the C family's file before it, never read
    /// ahead for, so a streamed diff reads as the whole; with none before it, C.
    #[test]
    fn a_diffs_header_takes_its_neighbors_language() {
        let st = SyntaxTheme::new(&Theme::builtin().syntax);
        let file =
            |name: &str| format!("--- a/{name}\n+++ b/{name}\n@@ -0,0 +1 @@\n+class A {{ }};\n");
        let text = format!("{}{}", file("a.cpp"), file("a.h"));
        let spans = highlight(1, "diff", &text, &st);
        let alone = |lang: &str| highlight(1, lang, "class A { };", &st).line(0);
        assert_ne!(alone("cpp"), alone("c"), "C++ and C tell `class` apart");
        assert_eq!(past_mark(&spans.line(7)), alone("cpp"));
        let spans = highlight(1, "diff", &file("a.h"), &st);
        assert_eq!(past_mark(&spans.line(3)), alone("c"));
    }

    /// HL-022: a `.conf` in a diff is nginx's by its path, else plain.
    #[test]
    fn a_diffs_conf_goes_by_its_path() {
        let st = SyntaxTheme::new(&Theme::builtin().syntax);
        let line = "    listen 80 default_server;";
        let alone = |lang: &str| highlight(1, lang, line, &st).line(0);
        assert_ne!(alone("nginx"), alone("txt"));
        for (path, lang) in [
            ("nginx.conf", "nginx"),
            ("nginx/a.conf", "nginx"),
            ("nginx/a.conf.orig", "nginx"),
            ("tmux.conf", "txt"),
        ] {
            let diff = format!("--- a/{path}\n+++ b/{path}\n@@ -1 +1,2 @@\n {line}\n+{line}\n");
            let spans = highlight(1, "diff", &diff, &st);
            assert_eq!(past_mark(&spans.line(3)), alone(lang), "{path}");
        }
    }

    /// X-180: a diff's `.S`, `.s` or `.asm` hunk is in the architecture its lines name, else the
    /// file's so far: its earlier hunks', else its path's directory's, else the last such
    /// file's, else its name's (bat's: `.S` ARM's).
    #[test]
    fn a_diffs_assembly_takes_its_hunks_architecture() {
        let st = SyntaxTheme::new(&Theme::builtin().syntax);
        let file = |name: &str, line: &str| {
            format!("--- a/{name}\n+++ b/{name}\n@@ -1 +1,2 @@\n {line}\n+{line}\n")
        };
        let att = "    movq %rsp, %rbp";
        let alone = |lang: &str, line: &str| highlight(1, lang, line, &st).line(0);
        assert_ne!(alone("x86asm", att), alone("armasm", att));
        let spans = highlight(1, "diff", &file("entry_64.S", att), &st);
        assert_eq!(past_mark(&spans.line(3)), alone("x86asm", att));
        assert_eq!(past_mark(&spans.line(4)), alone("x86asm", att));
        // no register in the next file's hunk: the last assembly file's architecture
        // `#` a comment on x86, after a blank; nothing on ARM
        let label = "    ret # done";
        assert_ne!(alone("x86asm", label), alone("armasm", label));
        let text = format!("{}{}", file("entry_64.S", att), file("ret.S", label));
        let spans = highlight(1, "diff", &text, &st);
        assert_eq!(past_mark(&spans.line(8)), alone("x86asm", label));
        let spans = highlight(1, "diff", &file("ret.S", label), &st);
        assert_eq!(past_mark(&spans.line(3)), alone("armasm", label));
        let a64 = "    stp x29, x30, [sp, #-16]!";
        let spans = highlight(1, "diff", &file("f.asm", a64), &st);
        assert_eq!(past_mark(&spans.line(3)), alone("armasm", a64));
        let spans = highlight(1, "diff", &file("arch/x86/lib/ret.S", label), &st);
        assert_eq!(past_mark(&spans.line(3)), alone("x86asm", label));
        // a later hunk's registers decide it, and the next's that don't
        let hunk = |at: u32, line: &str| format!("@@ -{at} +{at},2 @@\n {line}\n+{line}\n");
        let text = format!(
            "--- a/ret.S\n+++ b/ret.S\n{}{}{}",
            hunk(1, label),
            hunk(9, att),
            hunk(20, label)
        );
        let spans = highlight(1, "diff", &text, &st);
        assert_eq!(past_mark(&spans.line(3)), alone("armasm", label));
        assert_eq!(past_mark(&spans.line(6)), alone("x86asm", att));
        assert_eq!(past_mark(&spans.line(9)), alone("x86asm", label));
        // a `.i` plain until a hunk's lines are 68k's (X-186), then 68k's
        let ndk = "    STRUCTURE LN,0";
        let swig = "%module example";
        let text = format!(
            "--- a/types.i\n+++ b/types.i\n{}{}",
            hunk(1, swig),
            hunk(9, ndk)
        );
        let spans = highlight(1, "diff", &text, &st);
        assert!(past_mark(&spans.line(3)).is_empty());
        assert_eq!(past_mark(&spans.line(6)), alone("m68k", ndk));
        assert!(!alone("m68k", ndk).is_empty());
        let spans = highlight(1, "diff", &file("example.i", swig), &st);
        assert!(past_mark(&spans.line(3)).is_empty());
    }

    #[test]
    fn unknown_languages_are_plain() {
        let st = SyntaxTheme::new(&Theme::builtin().syntax);
        let spans = highlight(7, "mermaid", "graph TD\n", &st);
        assert_eq!(spans.key, 7);
        assert_eq!(spans.line(0), &[]);
    }

    #[test]
    fn keys_depend_on_language_and_content() {
        let doc = crate::doc::parse(
            "```rust\nx\n```\n\n```text\nx\n```\n\n```ts\nx\n```\n\n```\nx\n```\n",
        );
        let blocks = doc.code_blocks();
        let keys: Vec<_> = blocks.iter().map(|c| key(c)).collect();
        assert!(keys[0].is_some() && keys[2].is_some());
        assert_ne!(keys[0], keys[2]);
        assert_eq!((keys[1], keys[3]), (None, None));
    }

    fn job(theme: &Arc<SyntaxTheme>, doc_gen: u64, key: u64, urgent: bool) -> Job {
        Job {
            doc_gen,
            block: key as u32,
            key,
            lang: "rust".into(),
            text: "".into(),
            theme: theme.clone(),
            urgent,
            first: None,
            grows: None,
        }
    }

    fn keys(q: &Queue) -> Vec<u64> {
        q.jobs.iter().map(|j| j.key).collect()
    }

    #[test]
    fn urgent_jobs_jump_the_queue() {
        let theme = Arc::new(SyntaxTheme::new(&[]));
        let job = |key, urgent| Request::Job(job(&theme, 1, key, urgent));
        let mut q = Queue::default();
        q.add((0..4).map(|k| job(k, false)).collect());
        q.add(vec![job(1, false)]);
        q.add(vec![job(3, true), job(1, true), job(5, false)]);
        assert_eq!(keys(&q), [3, 1, 0, 2, 5]);
    }

    /// Another document's or theme's jobs drop the queued ones (O-05).
    #[test]
    fn a_new_epoch_drops_the_old_jobs() {
        let theme = Arc::new(SyntaxTheme::new(&[]));
        let other = Arc::new(SyntaxTheme::new(&[("comment".into(), Style::new())]));
        let mut q = Queue::default();
        q.add(
            (0..3)
                .map(|k| Request::Job(job(&theme, 1, k, false)))
                .collect(),
        );
        // the same document again, as a cached one comes back: kept
        q.add(vec![Request::Job(job(&theme, 1, 7, false))]);
        assert_eq!(keys(&q), [0, 1, 2, 7]);
        // another document with no code: only `Only` says so
        q.add(vec![Request::Only(Epoch {
            doc_gen: 2,
            rules: theme.id,
        })]);
        assert_eq!(keys(&q), Vec::<u64>::new());
        // a batch that switches mid-way keeps only the jobs after the switch
        q.add(vec![
            Request::Job(job(&theme, 2, 4, false)),
            Request::Job(job(&other, 2, 5, true)),
            Request::Job(job(&other, 2, 6, false)),
        ]);
        assert_eq!(keys(&q), [5, 6]);
        assert_eq!(
            q.epoch,
            Some(Epoch {
                doc_gen: 2,
                rules: other.id
            })
        );
    }

    /// The first lines stand in until the whole block comes, and leave the block wanted if the
    /// rest never does (O-05).
    #[test]
    fn partial_results_stand_in() {
        let theme = SyntaxTheme::new(&Theme::builtin().syntax);
        let text = "fn a() {}\n".repeat(10);
        let first = Arc::new(highlight_first(9, "rust", &text.as_str().into(), &theme, 4));
        let whole = Arc::new(highlight(9, "rust", &text, &theme));
        assert!(first.partial && first.line_count() == 4 && whole.line_count() == 10);
        let mut h = Highlights::default();
        h.request(9);
        h.insert(first.clone());
        assert!(h.is_pending(9) && !h.wants(9), "still under way");
        assert_eq!(h.get(9).map(CodeSpans::line_count), Some(4));
        // stopped for another document: wanted again, the first lines still shown
        h.forget_pending();
        assert!(h.wants(9));
        h.request(9);
        h.insert(whole.clone());
        assert!(!h.wants(9) && !h.is_pending(9));
        // a late partial doesn't replace the whole
        h.insert(first);
        assert_eq!(h.get(9), Some(&*whole));
    }

    /// A long block posts its first 256, 512, 1,024 … lines, then all of it; another document
    /// stops it, and the next document's block comes next (O-05).
    #[test]
    fn the_worker_posts_early_and_stops_for_another_document() {
        let theme = Arc::new(SyntaxTheme::new(&Theme::builtin().syntax));
        let (tx, rx) = mpsc::channel();
        let worker = spawn_worker(tx);
        let long = |doc_gen, lines: usize| Job {
            doc_gen,
            block: 0,
            key: doc_gen,
            lang: "rust".into(),
            text: "let x = 1; // n\n".repeat(lines).into(),
            theme: theme.clone(),
            urgent: true,
            first: None,
            grows: None,
        };
        worker.send(Request::Job(long(1, 1500))).unwrap();
        let mut posted = Vec::new();
        loop {
            let Msg::Highlighted { lines, spans, .. } = rx.recv_timeout(WAIT).unwrap() else {
                panic!("not a highlight");
            };
            let spans = spans.0.unwrap();
            assert_eq!(spans.partial, lines.is_some());
            posted.push(spans.line_count());
            if lines.is_none() {
                break;
            }
        }
        assert_eq!(posted, [256, 512, 1024, 1500]);

        // far too long to finish; the next document's block comes instead, once it runs
        worker.send(Request::Job(long(2, 1_000_000))).unwrap();
        let Ok(Msg::Highlighted { doc_gen: 2, .. }) = rx.recv_timeout(WAIT) else {
            panic!("the long block's first lines");
        };
        worker
            .send(Request::Only(Epoch {
                doc_gen: 3,
                rules: theme.id,
            }))
            .unwrap();
        worker.send(Request::Job(long(3, 10))).unwrap();
        let next_whole = loop {
            let Msg::Highlighted { doc_gen, lines, .. } = rx.recv_timeout(WAIT).unwrap() else {
                panic!("not a highlight");
            };
            if lines.is_none() {
                break doc_gen;
            }
            assert_eq!(
                doc_gen, 2,
                "only the stopped block's first lines come before"
            );
        };
        assert_eq!(next_whole, 3);
    }

    /// The parallel highlighting gives what one thread gives, however the block is cut. A diff
    /// is on one thread since X-174: its lines depend on its headers and hunks.
    #[test]
    fn parallel_highlighting_matches_one_thread() {
        let theme = Theme::builtin();
        let syntax = SyntaxTheme::new(&theme.syntax);
        let log =
            "2026-10-17 12:00:01 INFO started pid=42\n2026-10-17 12:00:02 ERROR failed: \"x\"\n";
        let json = "  {\"k\": [1, -2.5e3, true, \"s\\\"\"], \"open\": \"x\n  \"n\": null},\n";
        let ini = "[core]\n; note\neditor = \"vim\" ; the one\n";
        // their kinds are bash's too, not a list resolved up front (HL-025)
        let cron = "# note\n*/5 * * * * root test -f \"$HOME/x\" && true\n";
        let ssh = "Host box\n  Port 22\n  ProxyCommand ssh -W \"%h\" $USER\n";
        for (lang, unit, reps) in [
            ("log", log, 150),
            ("json", json, 150),
            ("ini", ini, 100),
            ("crontab", cron, 150),
            ("ssh_config", ssh, 100),
            ("sshd_config", ssh, 100),
        ] {
            let text = unit.repeat(reps);
            let one = highlight(1, lang, &text, &syntax);
            assert!(one.line_count() > 200, "{lang}: highlighted at all");
            for threads in 2..=5 {
                let many = match find_syntax(lang).unwrap() {
                    Syntax::Own(l) if lines_alone(l, &text) => {
                        lines_on(1, l, &text, &syntax, threads)
                    }
                    _ => panic!("{lang}: on one thread"),
                };
                assert!(many == one, "{lang} on {threads} threads");
            }
        }
    }

    /// A run never stretches into the line before it, and appended lines' ends are shifted to
    /// the runs already there (HL-002).
    #[test]
    fn line_runs_keep_their_lines_apart() {
        let (a, b) = (Rule(3), Rule(5));
        let mut lines = LineRuns::default();
        let mut line = lines.open_line();
        line.push(2, a);
        line.push(4, a);
        line.end();
        let mut line = lines.open_line();
        line.push(1, a);
        line.push(3, b);
        line.end();
        let none = Rule(Rule::NONE);
        lines.open_line().end();
        let mut line = lines.open_line();
        line.push(1, none);
        line.push(3, a);
        line.push(5, none);
        line.end();
        let run = |end, rule| Run { end, rule };
        let want = [
            vec![run(4, a)],
            vec![run(1, a), run(3, b)],
            vec![],
            vec![run(1, none), run(3, a), run(5, none)],
        ];
        let read = |lines: &LineRuns| -> Vec<Vec<Run>> {
            let line = |n| lines.line(n, &mut Vec::new()).unwrap().to_vec();
            (0..lines.len()).map(line).collect()
        };
        assert_eq!(read(&lines), want);
        assert_eq!(lines.line(4, &mut Vec::new()), None);

        let mut joined = LineRuns::default();
        let mut line = joined.open_line();
        line.push(9, b);
        line.end();
        joined.append(lines);
        let got = read(&joined);
        assert_eq!(got[0], [run(9, b)]);
        assert_eq!(got[1..], want);
    }

    /// A block a lexer gets stuck on prints plain, and the blocks after it still highlight
    /// (F-06).
    #[test]
    fn print_leaves_a_block_a_lexer_is_stuck_on_plain() {
        let theme = Arc::new(SyntaxTheme::new(&Theme::builtin().syntax));
        let doc = crate::doc::parse(&format!(
            "```{STUCK}\nx\n```\n\n```rust\nfn main() {{}}\n```\n"
        ));
        let blocks = doc.code_blocks();
        let all = Highlights::compute_all(&blocks, &theme);
        let [stuck, rust] = [0, 1].map(|i| all.get(key(blocks[i]).unwrap()).unwrap());
        assert_eq!(stuck.line_count(), 0);
        assert!(rust.line(0).len() > 1);
    }

    /// With code enough for several threads, the block a lexer gets stuck on prints plain, and
    /// every other block as one thread highlights it (F-06, PRN-01).
    #[test]
    fn print_on_several_threads_leaves_only_the_stuck_block_plain() {
        let theme = Arc::new(SyntaxTheme::new(&Theme::builtin().syntax));
        let mut text = format!("```rust\nfn first() {{}}\n```\n\n```{STUCK}\nx\n```\n\n");
        for i in 0..800 {
            let pad = "x".repeat(i % 90);
            text.push_str(&format!(
                "```rust\nfn f{i}() {{ let s = \"{pad}\"; }}\n```\n\n"
            ));
        }
        let doc = crate::doc::parse(&text);
        let blocks = doc.code_blocks();
        let code: usize = blocks.iter().map(|b| b.text.len()).sum();
        assert!(code > 2 * CODE_PER_THREAD);
        let all = Highlights::compute_all(&blocks, &theme);
        for (i, block) in blocks.iter().enumerate() {
            let key = key(block).unwrap();
            let spans = all.get(key).unwrap();
            if i == 1 {
                assert_eq!(spans.line_count(), 0);
            } else {
                assert!(
                    *spans == highlight(key, "rust", &block.text, &theme),
                    "block {i}"
                );
            }
        }
    }

    /// The worker posts a block a lexer gets stuck on as plain, and a new worker takes the next
    /// one (F-06).
    #[test]
    fn the_worker_gives_up_on_a_stuck_block_and_goes_on() {
        let theme = Arc::new(SyntaxTheme::new(&Theme::builtin().syntax));
        let (tx, rx) = mpsc::channel();
        let worker = spawn_worker(tx);
        let job = |block, lang: &str, text: &str| Job {
            doc_gen: 1,
            block,
            key: u64::from(block),
            lang: lang.into(),
            text: text.into(),
            theme: theme.clone(),
            urgent: false,
            first: None,
            grows: None,
        };
        worker.send(Request::Job(job(0, STUCK, "x\n"))).unwrap();
        worker
            .send(Request::Job(job(1, "rust", "fn main() {}\n")))
            .unwrap();
        let mut posted = Vec::new();
        while posted.len() < 2 {
            let Ok(Msg::Highlighted { block, spans, .. }) = rx.recv_timeout(WAIT) else {
                panic!("no highlight");
            };
            posted.push((block, spans.0.unwrap().line_count()));
        }
        assert_eq!(posted, [(0, 0), (1, 1)]);
    }

    /// HL-013: a large block on the worker's path, a step at a time and sealed, reads as it
    /// does highlighted whole, and so do its partial results' lines, read through the cache of
    /// the last line unpacked; a print's is never sealed. Each engine, a palette's and a diff's
    /// marks among them.
    #[test]
    fn sealed_blocks_read_as_whole_ones() {
        let theme = SyntaxTheme::new(&Theme::builtin().syntax);
        let diff = "diff --git a/x.rs b/x.rs\n--- a/x.rs\n+++ b/x.rs\n@@ -1,2 +1,2 @@\n\
                    -fn a() { let x = 1; }\n+fn b() { let x = 2; }\n";
        let cases = [
            (
                "rust",
                "fn a() { let x = \"s\"; } // c\n/* open\nstill */ x\n".repeat(900),
            ),
            (
                "log",
                "2026-12-05T12:00:00Z INFO GET /a 200 1.2ms\n".repeat(3000),
            ),
            ("Diff", diff.repeat(600)),
            (
                ANSI,
                "\x1b[31mred \x1b[1;38;5;208mbold\x1b[0m plain\x1b[42m\x1b[K\n".repeat(2000),
            ),
        ];
        for (lang, text) in &cases {
            let whole = highlight(1, lang, text, &theme);
            assert_eq!(
                whole.lines.chunks_len(),
                0,
                "{lang}: a print's isn't sealed"
            );
            let mut h = Highlighter::new(1, lang, text, &theme).sealing();
            let mut partials = Vec::new();
            while h.step(STEP) {
                partials.push(h.partial());
            }
            let sealed = h.finish();
            assert!(sealed.lines.chunks_len() > 1, "{lang}: sealed");
            assert_eq!(sealed, whole, "{lang}");
            let mut last = Unpacked::default();
            for spans in partials.iter().chain([&sealed]) {
                for n in 0..spans.line_count() {
                    let read = spans.line_spans_in(n, &mut last);
                    assert_eq!(
                        read,
                        whole.line_spans(n, &mut Vec::new()),
                        "{lang} line {n}"
                    );
                    // the same line again, from the cache
                    let again = spans.line_spans_in(n, &mut last);
                    assert_eq!(
                        again,
                        whole.line_spans(n, &mut Vec::new()),
                        "{lang} line {n}"
                    );
                }
            }
        }
    }

    /// FEAT-027: a block that grows is highlighted on from where its lexer stopped, and reads
    /// as the whole block highlighted at once: a comment, a pen or a diff's file carried over
    /// where it grew.
    #[test]
    fn a_grown_block_reads_as_the_whole() {
        let theme = SyntaxTheme::new(&Theme::builtin().syntax);
        let cases = [
            (
                "log",
                "2026-12-05T12:00:00Z INFO start\n",
                "2026-12-05T12:00:01Z WARN slow\n2026-12-05T12:00:02Z ERROR x\n",
            ),
            (
                "rust",
                "fn a() {}\n/* open\n",
                "still */ fn b() {}\nlet\tx = 1;\n",
            ),
            ("json", "{\"a\": 1, /* x\n", "y */ \"b\": [true]}\n"),
            (
                ANSI,
                "\x1b[31mred\nstill red\n",
                "\x1b[0mplain \x1b[1mbold\n\x1b[42mx\x1b[K\n",
            ),
            (
                "Diff",
                "diff --git a/x.rs b/x.rs\n--- a/x.rs\n+++ b/x.rs\n@@ -1 +1 @@\n-fn a() {}\n+fn b() {}\n",
                " ctx\n@@ -9 +9 @@\n-let x = 1;\n+let x = 2;\n",
            ),
        ];
        for (lang, first, more) in cases {
            let whole = format!("{first}{more}");
            let at_once = highlight(9, lang, &whole, &theme);
            let mut h = Highlighter::new(1, lang, first, &theme);
            while h.step(usize::MAX) {}
            let (base, engine) = h.finish_keeping();
            let base = Arc::new(base);
            let engine = engine.unwrap_or_else(|| panic!("{lang}: a lexer"));
            let mut h = Highlighter::resume(2, Some(&base), engine, more, &theme);
            while h.step(usize::MAX) {}
            let (grown, engine) = h.finish_keeping();
            assert_eq!(grown.line_count(), at_once.line_count(), "{lang}");
            // a blank line that comes by itself is one more
            let mut h = Highlighter::resume(3, None, engine.unwrap(), "\n", &theme);
            while h.step(usize::MAX) {}
            assert_eq!(h.finish().line_count(), 1, "{lang}");
            let lines = 0..at_once.line_count();
            assert!(
                lines.clone().any(|n| at_once.line(n).len() > 1),
                "{lang}: highlighted"
            );
            for n in 0..at_once.line_count() {
                assert_eq!(grown.runs(n), at_once.runs(n), "{lang} line {n}");
                assert_eq!(grown.fill(n), at_once.fill(n), "{lang} line {n}");
            }
            assert_eq!(grown.palette(), at_once.palette(), "{lang}");
        }
    }

    /// FEAT-027: a block that grows a line at a time chains its highlighting after the block
    /// highlighted whole, the lines since joined into one link until it's [`LINK`] long.
    #[test]
    fn a_block_grown_a_line_at_a_time_chains_a_few_links() {
        let theme = SyntaxTheme::new(&Theme::builtin().syntax);
        let line = |n: u32| format!("2026-12-05T12:00:00Z INFO line {n}\n");
        let mut whole = line(0);
        let mut h = Highlighter::new(0, "log", &whole, &theme);
        while h.step(usize::MAX) {}
        let (spans, mut engine) = h.finish_keeping();
        let mut spans = Arc::new(spans);
        for n in 1..1000 {
            let more = line(n);
            whole.push_str(&more);
            let mut h =
                Highlighter::resume(u64::from(n), Some(&spans), engine.unwrap(), &more, &theme);
            while h.step(usize::MAX) {}
            let (next, kept) = h.finish_keeping();
            (spans, engine) = (Arc::new(next), kept);
            let mut depth = 0;
            let mut link = Some(&*spans);
            while let Some(s) = link {
                depth += 1;
                link = s.earlier.as_deref();
            }
            assert_eq!(depth, 2, "line {n}");
        }
        let at_once = highlight(9, "log", &whole, &theme);
        assert_eq!(spans.line_count(), 1000);
        for n in 0..1000 {
            assert_eq!(spans.runs(n), at_once.runs(n), "line {n}");
        }
    }

    /// FEAT-027: the worker keeps a whole file's lexer, and a job for the block grown goes on
    /// from it: the lines before aren't lexed again, nor posted first.
    #[test]
    fn the_worker_goes_on_from_a_grown_blocks_lexer() {
        let theme = Arc::new(SyntaxTheme::new(&Theme::builtin().syntax));
        let (tx, rx) = mpsc::channel();
        let worker = spawn_worker(tx);
        let first = "fn a() {}\n/* open\n";
        let whole = format!("{first}still */ fn b() {{}}\n");
        let job = |key, text: &str, grows| Job {
            doc_gen: 1,
            block: 0,
            key,
            lang: "rust".into(),
            text: text.into(),
            theme: theme.clone(),
            urgent: true,
            first: None,
            grows: Some(grows),
        };
        let next = || match rx.recv_timeout(WAIT) {
            Ok(Msg::Highlighted { lines, spans, .. }) => (lines, spans.0.unwrap()),
            other => panic!("{other:?}"),
        };
        worker
            .send(Request::Job(job(1, first, Grown::default())))
            .unwrap();
        let (_, base) = next();
        let grows = Grown {
            base: Some((Arc::clone(&base), first.len())),
        };
        worker.send(Request::Job(job(2, &whole, grows))).unwrap();
        let (lines, grown) = next();
        assert_eq!(lines, None, "no first lines posted");
        assert!(
            grown
                .earlier
                .as_ref()
                .is_some_and(|e| Arc::ptr_eq(e, &base))
        );
        let at_once = highlight(9, "rust", &whole, &theme);
        for n in 0..at_once.line_count() {
            assert_eq!(grown.runs(n), at_once.runs(n), "line {n}");
        }
    }

    /// HL-019: a block highlighted again after a theme switch goes on, when it grows, from the
    /// new theme's lexer, not from the one kept under the theme before.
    #[test]
    fn a_grown_block_takes_the_new_themes_rules() {
        let theme = Arc::new(SyntaxTheme::new(&Theme::builtin().syntax));
        // the same rules in another order: each kind's index is another
        let mut turned = Theme::builtin().syntax.clone();
        turned.reverse();
        let other = Arc::new(SyntaxTheme::new(&turned));
        assert_ne!(theme.id, other.id);
        let (tx, rx) = mpsc::channel();
        let worker = spawn_worker(tx);
        let first = "fn a() {}\n/* open\n";
        let whole = format!("{first}still */ let x: u32 = 1;\n");
        let ask = |key, text: &str, theme: &Arc<SyntaxTheme>, base: Option<_>| {
            let job = Job {
                doc_gen: 1,
                block: 0,
                key,
                lang: "rust".into(),
                text: text.into(),
                theme: Arc::clone(theme),
                urgent: true,
                first: None,
                grows: Some(Grown {
                    base: base.map(|b| (b, first.len())),
                }),
            };
            worker.send(Request::Job(job)).unwrap();
            match rx.recv_timeout(WAIT) {
                Ok(Msg::Highlighted { spans, .. }) => spans.0.unwrap(),
                other => panic!("{other:?}"),
            }
        };
        let before = ask(1, first, &theme, None);
        let base = ask(1, first, &other, None);
        for (theme, base, resumed) in [(&other, base, true), (&theme, before, false)] {
            let grown = ask(2, &whole, theme, Some(Arc::clone(&base)));
            assert_eq!(grown.earlier.is_some(), resumed);
            let at_once = highlight(9, "rust", &whole, theme);
            assert!(at_once.line(2).len() > 1, "highlighted");
            for n in 0..at_once.line_count() {
                assert_eq!(grown.runs(n), at_once.runs(n), "line {n}");
            }
        }
    }
}
