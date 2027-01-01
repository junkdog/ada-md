//! A diff's lines in the language of the file they're from (X-174). ada-parse's Diff lexer reads
//! a line alone; this reads a diff as `patch` does. A header names the file: `---` the old one,
//! `+++` the new one, which a rename may give another language (PGR-006). In a hunk, whose
//! header says how many of the old file's lines and the new one's it holds, a line is the old
//! file's (`-`), the new one's (`+`) or both's (context) by its first byte alone. Each side is
//! lexed in its file's language from a state of its own, both from a fresh one at each hunk (a
//! hunk starts mid-file, where a comment or a string may be open); a context line shows in the
//! new file's. A hunk header's section text is the new file's, from a fresh state too. A hunk
//! that counts more lines than it has (a patch edited by hand) ends at the next file's `---`,
//! `+++` and `@@`.
//!
//! A changed line keeps the diff's mark, its text the language's colors, and carries a tint
//! ([`Tint`]) for the painter to draw across it; a file named in a language with no lexer
//! (`notes.txt`) is tinted, its text plain. A file that isn't named reads as Diff's lexer reads
//! it, but a hunk's lines are still its lines: a removed `--- x` or an added `+++ x` is no file
//! header.
//!
//! A change block, a hunk's removed lines and the added ones after them, is read ahead at its
//! first line, and its lines' changed words found ([`words`], FEAT-023): they carry a stronger
//! tint, even where the file's language has no lexer. Only a block of at most [`BLOCK_LINES`]
//! lines and [`BLOCK_BYTES`] is, so that a streamed print's reader, which holds that much past
//! a piece ([`enough_ahead`]), reads it as the whole one does. Its lines are compared as the
//! diff has them, tabs and a `\r` too, and an added line's whitespace errors (blanks at its end,
//! spaces before a tab in its indentation) are on the deleted words' tint, as git colors them
//! (PGR-005).
//!
//! A diff without hunk headers (a ```` ```diff ```` fence, a pasted snippet) reads its changed
//! lines as a hunk's of no counts ([`Diff::loose`], PGR-005), until a header of git's shows.
//!
//! A word diff's hunks (`git diff --word-diff`, piped, PGR-020) have no marks: a line is both
//! files', but for the words between `[-` and `-]`, the old one's, and `{+` and `+}`, the new
//! one's ([`Changed`]). Each side's text is lexed without the other's words, and the changed
//! words are on their tint, a line that is one on the line's ([`Diff::word_line`]). A hunk is one
//! when a line of it starts with none of a diff's marks and it has such words
//! ([`Diff::is_worded`]).
//!
//! A context diff's hunks (`diff -c`, X-176) and a merge's combined ones (`diff --cc`) are read
//! as `patch` and git read them ([`Other`]): a context hunk's old file's lines, then its new
//! one's, each section counted from its range and its mark two bytes wide (`! `, `- `, `+ `,
//! two spaces of context), its context lines on their section's side alone; a combined hunk's
//! mark a column for each parent, its lines the result's (`+` in a column, or context) or a
//! parent's alone (`-`), the result's side the new file's. Their changed lines are tinted, but
//! their words aren't compared: a context hunk's changed lines are sections apart, and a combined
//! hunk's are against more than one file.
//!
//! A commit's header in `git log -p` or `git show`, its `commit <hash>` line and the `Author:`,
//! `Date:` lines after it, is styled quietly ([`Preamble`]), so it doesn't draw the eye from the
//! code: the hash and its refs in color, the labels, punctuation, email and date dimmed, the
//! author and the message plain; `--pretty=raw`'s fields, `--left-right`'s mark and `-m`'s
//! `(from <hash>)` too (PGR-006). An annotated tag's header in `git show`, `tag <name>` and
//! `Tagger:`, `Date:` after it, is styled alike, its name a ref's, and its message plain to its
//! commit's header, a signature's `-----BEGIN PGP SIGNATURE-----` too (PGR-004). A
//! `format-patch` mail's, `From <hash>` and its `From:`, `Subject:` after it, is styled alike,
//! its message and diffstat plain to its first diff, and its `-- ` signature after its last hunk
//! plain to the next mail (PGR-006).
//!
//! A `diff --git` line, a merge's `diff --cc` too ([`SECTION`]), ends any hunk and any header, and
//! names its files anew: of what was read before it, only [`Carried`] tells how the lines from it on
//! read. So a long diff is read from any such line ([`Diff::restart`]), by the viewer where the
//! screen is and by a print on several threads (HL-026, `sections`), once a pass that lexes nothing
//! ([`Diff::skim`]) has found what is carried there.

mod words;

use ada_parse::{DiffHeader, Lang, Rule, Run, Span, State};

use super::{LineRuns, Lines, OpenLine, ParseRules, Plain, Resolving, SyntaxTheme, Tint};
use crate::layout::expand_tabs_in;
use crate::{filetype, sniff};

/// What a line starts with that a diff can be read from ([`Diff::restart`]).
pub(super) const SECTION: &str = "diff --";

/// How many lines past a line its reading looks at most: a change block's ([`BLOCK_LINES`]), and a
/// file's headers after a hunk's.
pub(super) const LOOKS: usize = BLOCK_LINES + 2;

/// What a diff's lines leave the ones from a [`SECTION`] line on, all else starting over there:
/// [`Diff`]'s fields of these names.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct Carried {
    c_family: Option<Lang>,
    asm: Option<Lang>,
    mail: bool,
    worded: bool,
}

/// The most lines a change block's words are compared in, counting from its first line to the
/// line after it, `\ No newline` lines too.
const BLOCK_LINES: usize = 64;

/// The most bytes a change block's words are compared in, its lines' as [`BLOCK_LINES`] counts
/// them, a byte for each newline and none for a `\r` before it.
const BLOCK_BYTES: usize = 16 << 10;

/// Whether `lines` lines of `bytes` past a streamed diff's piece are enough to read a change
/// block that starts in it as the whole diff reads it (FEAT-023): a block read past either limit has
/// no changed words, and a line's bytes are at most twice what [`BLOCK_BYTES`] counts of it.
pub(crate) fn enough_ahead(lines: usize, bytes: usize) -> bool {
    lines > BLOCK_LINES || bytes > 2 * (BLOCK_BYTES + 1)
}

/// The lines after a diff's line: those left of the text being highlighted, then those of the
/// text after it that a streamed print's reader holds, each piece of it whole lines, the last
/// one's newline missing only at the end of the input.
#[derive(Clone, Copy)]
pub(super) struct Ahead<'a> {
    rest: Lines<'a>,
    more: &'a [&'a str],
}

impl<'a> Ahead<'a> {
    /// The next line with its `\r`, if it has one ([`Lines::next_raw`]).
    fn next_raw(&mut self) -> Option<&'a str> {
        loop {
            if let Some(line) = self.rest.next_raw() {
                return Some(line);
            }
            let (piece, more) = self.more.split_first()?;
            self.more = more;
            self.rest = Lines(match piece.strip_suffix('\n') {
                Some(lines) => Some(lines),
                None => Some(*piece).filter(|p| !p.is_empty()),
            });
        }
    }
}

impl<'a> Iterator for Ahead<'a> {
    type Item = &'a str;

    fn next(&mut self) -> Option<&'a str> {
        let line = self.next_raw()?;
        Some(line.strip_suffix('\r').unwrap_or(line))
    }
}

/// A hunk's line: the side whose state it's lexed on, its mark's, and how wide its mark is.
#[derive(Clone, Copy)]
struct Body {
    /// [`Side::Both`]'s is lexed on both sides and shows in the new file's language.
    side: Side,
    /// A changed line's mark's rules and its text's, an index into [`Diff::marks`]: `+`, `-` or
    /// `!`; `None` for a context line.
    mark: Option<usize>,
    /// The mark's bytes: 1, a context diff's 2, a combined diff's a parent each, a word diff's 0.
    width: u32,
}

impl Body {
    /// A word diff's line, both files' but for its changed words ([`Changed`]).
    const WORDS: Body = Body {
        side: Side::Both,
        mark: None,
        width: 0,
    };
}

/// [`Diff::marks`]' `!`, a context diff's changed line's.
const CHANGED: usize = 2;

/// A hunk of another format than unified's being read (X-176); a unified hunk's counts are
/// [`Diff::left`].
#[derive(Clone, Copy, PartialEq, Eq)]
enum Other {
    /// A context diff's `***************`: its `*** a,b ****` range next.
    Stars,
    /// A context diff's old file's lines (`  `, `- `, `! `), how many its range has left; its new
    /// file's `--- c,d ----` range ends them, the section left out when it has no change.
    Old(u32),
    /// Its new file's (`  `, `+ `, `! `), how many are left.
    New(u32),
    /// A combined diff's, the result's lines left; each parent's are [`Diff::parents`].
    Combined(u32),
    /// A word diff's, not counted, as a blank line in it may be either side's or both's: the
    /// next header ends it ([`ends_words`]).
    Words,
}

/// Which file a hunk's line is from.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Side {
    /// The new file's, `+`.
    New,
    /// The old file's, `-`.
    Old,
    /// Both's, a context line.
    Both,
}

const NONE: Rule = Rule(Rule::NONE);

/// A commit header's rules, resolved from scopes under `source.diff` whose last scope names a
/// kind every theme styles: dimmed, the hash's, a ref's. `git blame`'s fields' too (FEAT-026).
pub(super) struct Preamble {
    pub(super) dim: Rule,
    pub(super) hash: Rule,
    git_ref: Rule,
}

impl Preamble {
    pub(super) fn new(theme: &SyntaxTheme) -> Self {
        let rule = |scope| theme.rule(&["source.diff", "meta.header.commit.diff", scope]);
        Preamble {
            dim: rule("comment.other.commit.diff"),
            hash: rule("constant.other.hash.diff"),
            git_ref: rule("entity.name.tag.ref.diff"),
        }
    }
}

/// Where a commit's header is being read, an annotated tag's or a mail's.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Header {
    /// The `Author:`, `Date:` lines after `commit <hash>` (`author`, `tree`, `parent` in
    /// `--pretty=raw`), `Tagger:` after `tag <name>`, or a mail's `From:`, `Subject:` after
    /// `From <hash>`.
    Fields(Kind),
    /// The message, after the fields' blank line: plain, indented.
    Message,
    /// Text at the margin, plain until the next header: a tag's message and its signature, a
    /// mail's message and its diffstat, a mail's signature after its last hunk (`-- `).
    Plain,
}

/// Whose header's fields are being read.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Commit,
    Tag,
    Mail,
}

/// The file a side of a diff's hunks is from, as its headers name it.
#[derive(Clone, Copy, PartialEq, Eq)]
enum File {
    /// No header names one: a hunk's lines read as Diff's lexer reads them.
    Unnamed,
    /// One in no language ada lexes (`notes.txt`): its text plain, on the tint. A script's, until
    /// a hunk from its top shows its `#!` ([`Diff::script`]).
    Plain,
    /// A `.i`: plain until a hunk's lines are 68k's ([`Lang::for_include`]; the Amiga's and the
    /// Atari ST's includes, not SWIG's or `gcc -E`'s), then that (X-186).
    Include,
    /// One in a language ada lexes: an index into `langs`.
    Lang(usize),
}

/// What a file's hunks are asked that its name may have wrong (HL-022).
#[derive(Clone, Copy, PartialEq, Eq)]
enum Asks {
    Nothing,
    /// A script's `#!` line, in a hunk from its top: a file in no language ada lexes, and one whose
    /// name only looks like an extension (`env`, `x.cgi`; [`filetype::goes_by_its_script`]).
    Script,
    /// Whether a `.inc` ends its lines as C does, in a diff of the C family's files.
    Include,
}

impl Asks {
    /// What the file `path`, `file` by its name, is asked.
    fn of(path: &str, file: File) -> Asks {
        match file {
            File::Plain => return Asks::Script,
            File::Lang(_) => {}
            File::Unnamed | File::Include => return Asks::Nothing,
        }
        // most names end in a dot and a few letters: only one that may be asked is read as a name
        let b = path.as_bytes();
        let ext = match b.iter().rposition(|c| matches!(c, b'.' | b'/')) {
            Some(i) if b[i] == b'.' => b.len() - i - 1,
            _ => return Asks::Script,
        };
        if ext != 3 {
            return Asks::Nothing;
        }
        let name = path.rsplit('/').next().unwrap_or(path);
        match () {
            () if filetype::goes_by_its_script(name) => Asks::Script,
            () if filetype::is_inc(name) => Asks::Include,
            () => Asks::Nothing,
        }
    }
}

/// A diff's reading carried from line to line.
pub(super) struct Diff {
    /// Diff's own rules.
    diff: ParseRules,
    /// The rules of the files' languages, each added when a header first names one.
    langs: Vec<ParseRules>,
    /// The new file's and the old one's ([`Side`]'s order): a rename may change the language.
    files: [File; 2],
    /// What their hunks' lines may say past their names, the same way.
    asks: [Asks; 2],
    /// The paths the headers since the last hunk name, the old file's and the new one's, their
    /// languages not looked up yet: a file's headers name it at the first hunk, once.
    named: Option<(Option<String>, Option<String>)>,
    /// The C family's language of the last such file the diff named (`.c`, `.cpp`, `.m`, `.mm`):
    /// a `.h`'s, which can't be read ahead for (X-134 reads a header's text).
    c_family: Option<Lang>,
    /// The architecture of the last assembly file's hunk (`.s`, `.S`, `.asm`): the next file's
    /// first, where its path doesn't say (X-180).
    asm: Option<Lang>,
    /// The old file's lines and the new one's that the hunk has left; `None` outside a hunk.
    left: Option<(u32, u32)>,
    /// A context diff's hunk or a combined diff's, being read in place of `left`.
    other: Option<Other>,
    /// A combined hunk's parents' lines left.
    parents: Vec<u32>,
    /// Whether the line before was a context diff's old file's `*** path`: the `--- path` after
    /// it names the new file.
    context_file: bool,
    old: State,
    new: State,
    /// `+`'s, `-`'s and `!`'s rules, the mark's and the text's, as Diff's lexer gives them.
    marks: [(Rule, Rule); 3],
    spans: Vec<Span>,
    /// A line's runs as Diff's lexer gives them, before they're laid into the block's: a hunk
    /// line's text is lexed in place, at the block's end (X-175).
    runs: Vec<Run>,
    /// The old side's runs of a context line, which only its state is wanted from.
    spare: Vec<Run>,
    /// The change block the line before was in: whether its added lines have begun.
    block: Option<bool>,
    /// The commit header being read, until a line that's no part of one.
    header: Option<Header>,
    preamble: Preamble,
    /// The block's lines' changed words, and the next line's place among them.
    words: words::Words,
    /// The vector a block's lines are read into, empty between blocks.
    block_lines: Vec<&'static str>,
    next: usize,
    /// An added line's whitespace errors, and its words runs where it has any.
    errors: Vec<(u32, u32)>,
    pieces: Vec<(u32, u32, u16)>,
    /// Whether no header of git's has shown yet (`diff`, `index`, `@@`, a commit's, a mail's):
    /// changed lines outside a hunk are read as a hunk's ([`Diff::loose`]).
    unhunked: bool,
    /// Whether a mail's header has shown (`From <hash>`): a `-- ` after its hunks starts its
    /// signature.
    mail: bool,
    /// Whether a hunk before was a word diff's: git writes all of its output as one.
    worded: bool,
}

impl Diff {
    pub(super) fn new(theme: &SyntaxTheme, spans: Vec<Span>) -> Self {
        let mut d = Diff {
            diff: ParseRules::cached(Lang::Diff, theme.id),
            langs: Vec::new(),
            files: [File::Unnamed; 2],
            asks: [Asks::Nothing; 2],
            named: None,
            c_family: None,
            asm: None,
            left: None,
            other: None,
            parents: Vec::new(),
            context_file: false,
            old: State::default(),
            new: State::default(),
            marks: [(NONE, NONE); 3],
            spans,
            runs: Vec::new(),
            spare: Vec::new(),
            block: None,
            header: None,
            preamble: Preamble::new(theme),
            words: words::Words::default(),
            block_lines: Vec::new(),
            next: 0,
            errors: Vec::new(),
            pieces: Vec::new(),
            unhunked: true,
            mail: false,
            worded: false,
        };
        // the marks' rules as Diff's lexer has them, read from a changed line of each side
        for (i, line) in ["+x", "-x", "!x"].into_iter().enumerate() {
            d.diff_runs(line, theme);
            d.marks[i] = (rule_at(&d.runs, 0), rule_at(&d.runs, 1));
        }
        d
    }

    /// Hand the rules resolved to the blocks after this one, and the spans' vector back.
    pub(super) fn done(mut self) -> Vec<Span> {
        self.keep();
        self.spans
    }

    /// Hand the rules resolved so far to other blocks.
    pub(super) fn keep(&mut self) {
        self.diff.keep();
        for rules in &mut self.langs {
            rules.keep();
        }
    }

    /// What the lines read so far leave those from a [`SECTION`] line on.
    pub(super) fn carried(&self) -> Carried {
        Carried {
            c_family: self.c_family,
            asm: self.asm,
            mail: self.mail,
            worded: self.worded,
        }
    }

    /// Read from another line on: a [`SECTION`] line, where the lines before it left `carried`, or
    /// the diff's first, with `None`.
    pub(super) fn restart(&mut self, carried: Option<Carried>, theme: &SyntaxTheme) {
        let Carried {
            c_family,
            asm,
            mail,
            worded,
        } = carried.unwrap_or_default();
        (self.c_family, self.asm) = (c_family, asm);
        (self.mail, self.worded) = (mail, worded);
        self.unhunked = carried.is_none();
        // the rules anew, with those other blocks resolved since
        self.keep();
        self.langs.clear();
        self.diff = ParseRules::cached(Lang::Diff, theme.id);
        self.files = [File::Unnamed; 2];
        self.asks = [Asks::Nothing; 2];
        self.named = None;
        (self.left, self.other, self.block) = (None, None, None);
        self.context_file = false;
        self.header = None;
        (self.old, self.new) = (State::default(), State::default());
        self.words.block(&[], 0);
        self.next = 0;
    }

    /// Read up to `max` of `text`'s lines, after the lines before them, for what they leave the ones
    /// after them alone: nothing is lexed, and a hunk's lines are only counted. `section` is told of
    /// each [`SECTION`] line: which of `text`'s it is, where it starts, and what is carried there.
    /// Where the lines left start, `None` once `text` is done; `more` is the text after it, as
    /// [`Diff::lines`] has it.
    pub(super) fn skim(
        &mut self,
        text: &str,
        max: usize,
        more: &[&str],
        theme: &SyntaxTheme,
        section: &mut dyn FnMut(usize, usize, Carried),
    ) -> Option<usize> {
        // a line expanded, and a header's runs, which nobody reads
        let (mut buf, mut out) = (String::new(), LineRuns::default());
        let mut nl = ada_parse::Newlines::new(text.as_bytes());
        let mut at = 0;
        for n in 0..max {
            let e = nl.next();
            let (own, next) = (&text[at..e], (e < text.len()).then_some(e + 1));
            if !self.counts(own) && !self.idles(own) {
                if own.starts_with(SECTION) {
                    section(n, at, self.carried());
                }
                let rest = Lines(next.map(|n| &text[n..]));
                let line = expand_tabs_in(own.strip_suffix('\r').unwrap_or(own), &mut buf);
                self.line::<false>((line, own), &Ahead { rest, more }, theme, &mut out);
                out.open.clear();
            }
            at = next?;
        }
        Some(at)
    }

    /// Whether `own`, a line as the diff has it, is a counted hunk's by its first bytes, whatever
    /// follows it: its count is taken then, as [`Diff::body`] takes it.
    #[inline]
    fn counts(&mut self, own: &str) -> bool {
        let (Some((old, new)), None) = (&mut self.left, self.other) else {
            return false;
        };
        let (from_old, from_new) = match own.as_bytes() {
            [b'+', ..] => (0, 1),
            // `--- ` may be the next file's header
            [b'-', b'-', ..] => return false,
            [b'-', ..] => (1, 0),
            [b' ', ..] | [] => (1, 1),
            _ => return false,
        };
        if (*old, *new) == LOOSE || *old < from_old || *new < from_new {
            return false;
        }
        (*old, *new) = (*old - from_old, *new - from_new);
        if (*old, *new) == (0, 0) {
            self.left = None;
        }
        true
    }

    /// Whether `own`, a line outside a hunk, leaves the lines after it nothing by its first bytes: a
    /// file's `index` and mode lines, a commit's message. The rest are a header's, or may be.
    #[inline]
    fn idles(&mut self, own: &str) -> bool {
        if self.left.is_some() || self.other.is_some() || self.unhunked {
            return false;
        }
        let first = own.as_bytes().first();
        let idles = match self.header {
            None => !matches!(
                first,
                Some(b'd' | b'@' | b'-' | b'+' | b'*' | b'I' | b'c' | b't' | b'F')
            ),
            Some(Header::Message) => own.is_empty() || own.starts_with("    "),
            Some(Header::Plain) => !matches!(first, Some(b'd' | b'I' | b'c' | b't' | b'F')),
            Some(Header::Fields(_)) => false,
        };
        // it follows a context diff's `*** path` no more
        self.context_file &= !idles;
        idles
    }

    /// Highlight up to `max` of `text`'s lines into `out`, after the lines before them: where
    /// the lines left start, `None` once `text` is done (as [`ada_parse::lex_lines`]). When
    /// `expand`, the lines are expanded into `buf` first ([`super::lex_block`]). `more` is the
    /// text after `text` that a streamed print's reader holds ([`Ahead`]).
    pub(super) fn lines(
        &mut self,
        text: &str,
        max: usize,
        (buf, expand): (&mut String, bool),
        more: &[&str],
        theme: &SyntaxTheme,
        out: &mut LineRuns,
    ) -> Option<usize> {
        if !expand {
            return self.split(text, None, max, more, theme, out);
        }
        if max == 0 {
            return Some(0);
        }
        let next = super::expand_block(text, max, buf);
        let done = self.split(buf, Some(text), usize::MAX, more, theme, out);
        debug_assert!(done.is_none(), "every expanded line highlighted");
        next
    }

    /// [`Diff::lines`] on lines as they are, or expanded from `raw`'s, which a block is read
    /// ahead in.
    fn split(
        &mut self,
        text: &str,
        raw: Option<&str>,
        max: usize,
        more: &[&str],
        theme: &SyntaxTheme,
        out: &mut LineRuns,
    ) -> Option<usize> {
        // each text's `\n`s found 64 bytes a step, ahead of its lines, as ada-parse splits a
        // block's (X-087): a search from each line's start cost a call and a missed exit a line,
        // twice in an expanded block (X-175)
        let mut nl = ada_parse::Newlines::new(text.as_bytes());
        // the raw text, its `\n`s, and where its next line starts: `None` past its last
        let mut raw = raw.map(|r| (r, ada_parse::Newlines::new(r.as_bytes()), Some(0)));
        let mut at = 0;
        for _ in 0..max {
            let e = nl.next();
            let (line, next) = (&text[at..e], (e < text.len()).then_some(e + 1));
            // the line as the diff has it, its tabs and `\r`, which its words are told by
            let (own, rest) = match &mut raw {
                Some((r, raw_nl, start)) => match *start {
                    Some(p) => {
                        let (r, re) = (*r, raw_nl.next());
                        *start = (re < r.len()).then_some(re + 1);
                        (&r[p..re], Lines(start.map(|s| &r[s..])))
                    }
                    None => (line, Lines(None)),
                },
                None => (line, Lines(next.map(|n| &text[n..]))),
            };
            let line = line.strip_suffix('\r').unwrap_or(line);
            // by reference: copied in, its fields' four stores were read back as two 16-byte
            // loads at each line's start, which no store forwards (X-175)
            let ahead = Ahead { rest, more };
            self.line::<true>((line, own), &ahead, theme, out);
            at = next?;
        }
        Some(at)
    }

    /// Highlight `line` into `out`, from the lines before it alone, but for a change block's
    /// first line, which reads the block's lines after it in `ahead`: a streamed diff reads as
    /// the whole one does. `own` is the line as the diff has it, before tabs are expanded and
    /// its `\r` dropped. Without `SHOWN` it's read for what it leaves the lines after it alone
    /// ([`Diff::skim`]), and `out` gets a header's line at most.
    fn line<const SHOWN: bool>(
        &mut self,
        (line, own): (&str, &str),
        ahead: &Ahead<'_>,
        theme: &SyntaxTheme,
        out: &mut LineRuns,
    ) {
        let context_file = std::mem::take(&mut self.context_file);
        if self.unhunked {
            self.loose(line, ahead, theme);
        }
        let (left, unified) = (self.left, self.other.is_none());
        if let Some(body) = self.body(line, ahead) {
            if !SHOWN {
                return;
            }
            if unified {
                self.block(own, body.side, left, ahead);
            }
            if body.width == 0 && self.word_line(line, theme, out) {
                return;
            }
            return self.body_line((line, own), body, theme, out);
        }
        // `\ No newline at end of file` is between a block's lines
        if !line.starts_with('\\') {
            self.block = None;
        }
        let mut next = *ahead;
        if self.header_line(line, next.next(), out) {
            self.unhunked = false;
            return;
        }
        if let Some(hunk) = ada_parse::diff_hunk(line) {
            self.start::<SHOWN>(theme);
            if SHOWN {
                self.mid_file(line);
                if self.asks.contains(&Asks::Script) {
                    self.script(line, (hunk.old, hunk.new), *ahead, theme);
                }
            }
            self.assembly((None, (hunk.old, hunk.new), *ahead), theme);
            if (self.worded || starts_bare(*ahead)) && self.is_worded(None, *ahead) {
                (self.other, self.worded) = (Some(Other::Words), true);
            } else {
                self.left = (hunk.old > 0 || hunk.new > 0).then_some((hunk.old, hunk.new));
            }
            if !SHOWN {
                return;
            }
            let (s, e) = hunk.section;
            return self.hunk_line(line, line, (s as u32, e as u32), theme, out);
        }
        if let Some(hunk) = ada_parse::diff_combined_hunk(line, &mut self.parents) {
            self.start::<SHOWN>(theme);
            if SHOWN {
                self.mid_file(line);
            }
            let lines = hunk.new > 0 || self.parents.iter().any(|&n| n > 0);
            self.other = lines.then_some(Other::Combined(hunk.new));
            if !SHOWN {
                return;
            }
            let (s, e) = hunk.section;
            return self.hunk_line(line, line, (s as u32, e as u32), theme, out);
        }
        if let Some(section) = context_hunk(line) {
            self.start::<SHOWN>(theme);
            self.other = Some(Other::Stars);
            if !SHOWN {
                return;
            }
            return self.hunk_line(line, &line[..STARS.len()], section, theme, out);
        }
        // a path from the line as the diff has it: expanded, the tab before a timestamp would be
        // spaces, which a name can have
        let raw = own.strip_suffix('\r').unwrap_or(own);
        if let Some(header) = ada_parse::diff_header(raw) {
            if matches!(header, DiffHeader::Diff(_) | DiffHeader::Index(_)) {
                self.unhunked = false;
            }
            let header = match header {
                DiffHeader::From(p) if context_file && line.starts_with("--- ") => {
                    DiffHeader::To(p)
                }
                DiffHeader::From(_) if line.starts_with("*** ") => {
                    self.context_file = true;
                    header
                }
                header => header,
            };
            self.name(header);
        }
        if !SHOWN {
            return;
        }
        self.diff_runs(line, theme);
        let mut open = out.open_line();
        for r in &self.runs {
            open.push(r.end, r.rule);
        }
        open.end();
    }

    /// A hunk starts, of any format: the files its headers named looked up, both sides' states
    /// fresh, no change block's words. Without `SHOWN` only files that may tell of the next ones are.
    fn start<const SHOWN: bool>(&mut self, theme: &SyntaxTheme) {
        self.unhunked = false;
        if !SHOWN
            && let Some((old, new)) = &self.named
            && old.iter().chain(new).all(|p| leaves_nothing(p))
        {
            self.named = None;
            self.files = [File::Unnamed; 2];
            self.asks = [Asks::Nothing; 2];
        }
        self.resolve(theme);
        (self.left, self.other) = (None, None);
        (self.old, self.new) = (State::default(), State::default());
        if self.block.take().is_some() || !self.words.line(self.next).is_empty() {
            self.words.block(&[], 0);
        }
    }

    /// The sides of the hunk `header` starts past their file's first line start as such lines do
    /// ([`State::past_first_line`]): a note's `---` there opens no front matter (PGR-019).
    fn mid_file(&mut self, header: &str) {
        for (side, state) in [(Side::Old, &mut self.old), (Side::New, &mut self.new)] {
            let File::Lang(i) = self.files[side as usize] else {
                continue;
            };
            // markdown's alone differs, so only its hunks' headers are read again (PGR-022)
            let past = State::past_first_line(self.langs[i].lang);
            if past != State::default() && !from_top(header, side) {
                *state = past;
            }
        }
    }

    /// A commit header's `line`, an annotated tag's or a mail's, styled quietly, or a mail's
    /// signature, plain: false when it's no part of one. `next` is the line after it.
    fn header_line(&mut self, line: &str, next: Option<&str>, out: &mut LineRuns) -> bool {
        if let Some((mark, hash)) = commit_line(line) {
            self.header = Some(Header::Fields(Kind::Commit));
            let p = &self.preamble;
            let mut open = Runs::new(out.open_line());
            open.to(6, p.dim);
            // `--left-right`'s `<` or `>`, `--boundary`'s `-`, `--cherry-mark`'s `=` or `+`
            let at = 7 + mark;
            open.to(at as u32, NONE);
            open.to((at + hash.len()) as u32, p.hash);
            refs(&mut open, p, line, at + hash.len());
            open.end();
            return true;
        }
        // `git show` of an annotated tag: `tag <name>`, then `Tagger:`
        if let Some(name) = line.strip_prefix("tag ")
            && !name.contains(' ')
            && next.is_some_and(|n| n.starts_with("Tagger: "))
        {
            self.header = Some(Header::Fields(Kind::Tag));
            let p = &self.preamble;
            let mut open = Runs::new(out.open_line());
            open.to(3, p.dim);
            open.to(4, NONE);
            open.to(line.len() as u32, p.git_ref);
            open.end();
            return true;
        }
        // a `format-patch` mail's mbox line, `From <hash> <date>`
        if let Some(hash) = mbox_from(line) {
            self.header = Some(Header::Fields(Kind::Mail));
            self.mail = true;
            let p = &self.preamble;
            let mut open = Runs::new(out.open_line());
            open.to(4, p.dim);
            open.to(5, NONE);
            open.to(5 + hash.len() as u32, p.hash);
            open.to(line.len() as u32, p.dim);
            open.end();
            return true;
        }
        // a mail's signature after its last hunk: `-- `, then git's version
        if self.mail && self.left.is_none() && line == "-- " {
            self.header = Some(Header::Plain);
            out.open_line().end();
            return true;
        }
        match (self.header, line) {
            (None, _) => return false,
            // the fields' blank line, then the message
            (Some(Header::Fields(Kind::Commit)), "") => self.header = Some(Header::Message),
            (Some(Header::Fields(_)), "") => self.header = Some(Header::Plain),
            (Some(Header::Message), l) if l.is_empty() || l.starts_with("    ") => {}
            (Some(Header::Plain), l) if !l.starts_with("diff ") && !l.starts_with("Index: ") => {}
            (Some(Header::Fields(kind)), l) if self.field(kind, l, out) => return true,
            _ => {
                self.header = None;
                return false;
            }
        }
        out.open_line().end();
        true
    }

    /// A header's `Label: value` line, its label dimmed; a raw commit's `label value`
    /// (`--pretty=raw`), or a line that goes on the one before it (a mail's long `Subject:`, a raw
    /// commit's signature): false when it's none of them.
    fn field(&self, kind: Kind, line: &str, out: &mut LineRuns) -> bool {
        let p = &self.preamble;
        let len = line.len() as u32;
        if line.starts_with([' ', '\t']) {
            let mut open = Runs::new(out.open_line());
            open.to(len, if kind == Kind::Mail { NONE } else { p.dim });
            open.end();
            return true;
        }
        if kind == Kind::Commit
            && let Some((label, value)) = line.split_once(' ')
            && matches!(
                label,
                "tree" | "parent" | "author" | "committer" | "encoding" | "gpgsig" | "mergetag"
            )
        {
            let at = label.len() as u32 + 1;
            let mut open = Runs::new(out.open_line());
            open.to(at, p.dim);
            match label {
                "tree" | "parent" => open.to(len, p.hash),
                // `Name <email> 1700000000 +0100`: the email and the time dimmed
                "author" | "committer" => {
                    if let Some(lt) = value.rfind('<') {
                        open.to(at + lt as u32, NONE);
                    }
                    open.to(len, p.dim);
                }
                _ => open.to(len, p.dim),
            }
            open.end();
            return true;
        }
        let Some((label, value)) = line.split_once(':').filter(|(l, _)| {
            !l.is_empty() && l.bytes().all(|b| b.is_ascii_alphabetic() || b == b'-')
        }) else {
            return false;
        };
        let at = label.len() as u32 + 1;
        let mut open = Runs::new(out.open_line());
        open.to(at, p.dim);
        match label {
            // `Name <email>`: the email dimmed
            "Author" | "Commit" | "Tagger" | "From" => {
                if let Some(lt) = value.rfind('<') {
                    open.to(at + lt as u32, NONE);
                }
                open.to(len, p.dim);
            }
            "Merge" => {
                let mut end = at;
                for word in value.split(' ') {
                    open.to(end, NONE);
                    end += word.len() as u32;
                    open.to(end, p.hash);
                    end += 1;
                }
            }
            // `Date:`, and `AuthorDate:`, `CommitDate:` in `--format=fuller`
            _ if label.ends_with("Date") => open.to(len, p.dim),
            // a mail's `Subject:` and its message are its text
            "Subject" => open.to(len, NONE),
            _ if kind == Kind::Mail => open.to(len, p.dim),
            _ => open.to(len, NONE),
        }
        open.end();
        true
    }

    /// A diff with no hunk headers (a ```` ```diff ```` fence, a pasted snippet), until a header of
    /// git's shows (PGR-005): a `-` or `+` line outside a hunk starts one of no counts
    /// ([`LOOSE`]), which a line neither changed nor context ends, or a file's `---` and `+++`
    /// headers.
    fn loose(&mut self, line: &str, ahead: &Ahead<'_>, theme: &SyntaxTheme) {
        match self.left {
            Some(LOOSE) => {
                if file_follows(line, *ahead, true) {
                    self.left = None;
                }
            }
            None if matches!(line.as_bytes().first(), Some(b'-' | b'+'))
                && !line.starts_with("---")
                && !line.starts_with("+++") =>
            {
                self.resolve(theme);
                self.assembly((Some(line), LOOSE, *ahead), theme);
                self.left = Some(LOOSE);
                (self.old, self.new) = (State::default(), State::default());
            }
            _ => {}
        }
    }

    /// Which side a hunk's `line` is from, its count taken: `None` outside a hunk, and for a
    /// line that ends it early (a hunk's lines miscounted, as a patch edited by hand has them:
    /// a line neither side has room for, or a file's `---`, `+++` and `@@`, PGR-006). `ahead`
    /// are the lines after it.
    // since `Diff::line` has two copies, it's inlined only when told to: a call cost 23 instructions
    // a line (PGR-022)
    #[inline(always)]
    fn body(&mut self, line: &str, ahead: &Ahead<'_>) -> Option<Body> {
        if let Some(other) = self.other {
            return self.other_body(other, line);
        }
        let loose = self.left == Some(LOOSE);
        let (old, new) = self.left.as_mut()?;
        let side = match line.as_bytes().first() {
            Some(b'+') if *new > 0 => {
                *new -= 1;
                Side::New
            }
            Some(b'-') if *old > 0 && !(!loose && file_follows(line, *ahead, false)) => {
                *old -= 1;
                Side::Old
            }
            // an empty context line, as some tools write one
            Some(b' ') | None if *old > 0 && *new > 0 => {
                *old -= 1;
                *new -= 1;
                Side::Both
            }
            // `\ No newline at end of file`, after either side's last line: Diff's, the hunk
            // going on
            Some(b'\\') => return None,
            first => {
                self.left = None;
                // a word diff whose hunk started with a list's `- item`, say
                let bare = !matches!(first, None | Some(b' ' | b'+' | b'-'));
                if loose || !bare || !self.is_worded(Some(line), *ahead) {
                    return None;
                }
                (self.other, self.worded) = (Some(Other::Words), true);
                return Some(Body::WORDS);
            }
        };
        if loose {
            // a loose hunk's lines aren't counted
            self.left = Some(LOOSE);
        } else if (*old, *new) == (0, 0) {
            self.left = None;
        }
        let mark = (side != Side::Both).then_some(side as usize);
        Some(Body {
            side,
            mark,
            width: 1,
        })
    }

    /// [`Diff::body`] in a context diff's hunk or a combined diff's: `None` for its ranges (a
    /// context hunk's old section's `*** a,b ****` and its new one's `--- c,d ----`) and its
    /// `\ No newline at end of file`, the hunk going on, and for a line that ends it.
    fn other_body(&mut self, other: Other, line: &str) -> Option<Body> {
        let b = line.as_bytes();
        let (side, left) = match other {
            Other::Stars => {
                // a range of none still has its new section's range after it
                self.other = match ada_parse::diff_context_range(line) {
                    Some((false, n)) => Some(Other::Old(n)),
                    _ => None,
                };
                return None;
            }
            Other::Combined(new) => return self.combined_body(new, line),
            Other::Words => {
                if ends_words(line) {
                    self.other = None;
                    return None;
                }
                return (!line.starts_with("\\ ")).then_some(Body::WORDS);
            }
            Other::Old(left) => {
                if let Some((true, n)) = ada_parse::diff_context_range(line) {
                    self.other = (n > 0).then_some(Other::New(n));
                    return None;
                }
                (Side::Old, left)
            }
            Other::New(left) => (Side::New, left),
        };
        if b.first() == Some(&b'\\') {
            return None;
        }
        // `!` changed, `-` removed in the old section and `+` added in the new one, a blank
        // context; a mark's second byte a space, a tab with `-T`, or none at a line's end
        let mark = match (b.first(), b.get(1)) {
            // an empty context line, as `--suppress-blank-empty` writes one
            (None, _) => Some(None),
            (Some(&m), None | Some(b' ' | b'\t')) => match m {
                b' ' => Some(None),
                b'!' => Some(Some(CHANGED)),
                b'-' if side == Side::Old => Some(Some(side as usize)),
                b'+' if side == Side::New => Some(Some(side as usize)),
                _ => None,
            },
            _ => None,
        };
        let Some(mark) = mark.filter(|_| left > 0) else {
            self.other = None;
            return None;
        };
        self.other = match side {
            Side::Old => Some(Other::Old(left - 1)),
            _ => (left > 1).then_some(Other::New(left - 1)),
        };
        Some(Body {
            side,
            mark,
            width: 2,
        })
    }

    /// [`Diff::body`] in a combined diff's hunk, the result's lines `new` left: a line's mark, a
    /// column for each parent, says which files have it, as git writes it. A line with a `-` is
    /// the parents' whose column is `-`, not the result's; any other the result's, and the
    /// parents' whose column is a space (`+` where that parent hasn't it). A line of the result
    /// shows on the new side, a parent's alone on the old one.
    fn combined_body(&mut self, mut new: u32, line: &str) -> Option<Body> {
        let b = line.as_bytes();
        if b.first() == Some(&b'\\') {
            return None;
        }
        let n = self.parents.len();
        // an empty line an empty context line, as some tools write one
        let marks = match b.get(..n) {
            Some(m) if m.iter().all(|c| b" +-".contains(c)) => m,
            None if b.is_empty() => &[][..],
            _ => {
                self.other = None;
                return None;
            }
        };
        let (plus, minus) = (marks.contains(&b'+'), marks.contains(&b'-'));
        let parents = |i: usize| match marks.get(i) {
            Some(&c) if minus => c == b'-',
            c => c != Some(&b'+'),
        };
        let fits = !(plus && minus)
            && (minus || new > 0)
            && (0..n).all(|i| !parents(i) || self.parents[i] > 0);
        if !fits {
            self.other = None;
            return None;
        }
        if !minus {
            new -= 1;
        }
        for (i, count) in self.parents.iter_mut().enumerate().take(n) {
            if parents(i) {
                *count -= 1;
            }
        }
        let done = new == 0 && self.parents.iter().all(|&n| n == 0);
        self.other = (!done).then_some(Other::Combined(new));
        let (side, mark) = match (plus, minus) {
            (_, true) => (Side::Old, Some(Side::Old as usize)),
            (true, _) => (Side::New, Some(Side::New as usize)),
            _ => (Side::Both, None),
        };
        Some(Body {
            side,
            mark,
            width: n as u32,
        })
    }

    /// Where a hunk's line, `own` as the diff has it, of `side`, the hunk's counts `left` before
    /// it, is in a change block: at a block's first line, the block is read in `ahead` and its
    /// words found.
    fn block(&mut self, own: &str, side: Side, left: Option<(u32, u32)>, ahead: &Ahead<'_>) {
        match (side, self.block) {
            (Side::Both, _) => self.block = None,
            (Side::Old, Some(false)) | (Side::New, Some(_)) => {
                self.next += 1;
                self.block = Some(side == Side::New);
            }
            (Side::Old | Side::New, _) => {
                self.block = Some(side == Side::New);
                self.next = 0;
                // a block whose first line is added, or whose hunk adds no more lines, is one
                // side's alone: no pairs
                let mut lines = recycle(std::mem::take(&mut self.block_lines));
                let read = match (side, left) {
                    (Side::Old, Some((_, new))) if new > 0 => {
                        read_block(own, left, *ahead, &mut lines)
                    }
                    _ => None,
                };
                match read {
                    Some(old) => self.words.block(&lines, old),
                    None => self.words.block(&[], 0),
                }
                self.block_lines = recycle(lines);
            }
        }
    }

    /// A hunk's line: its mark and its text in the file's language, or as Diff's lexer has a
    /// changed line (context plain) when there is none. A changed line's words runs come first:
    /// its changed words, an added line's whitespace errors on a deleted word's tint, as git
    /// colors them red, and its end's mark ([`words::END`]). `own` is the line as the diff has
    /// it.
    fn body_line(
        &mut self,
        (line, own): (&str, &str),
        Body { side, mark, width }: Body,
        theme: &SyntaxTheme,
        out: &mut LineRuns,
    ) {
        let mut open = out.open_line();
        let len = line.len() as u32;
        // the mark's end: a line can be shorter than a mark's width (`!` alone)
        let marked = width.min(len);
        if mark.is_some() {
            let tint = match side {
                Side::New => Tint::INSERTED,
                _ => Tint::DELETED,
            };
            if self.files[side as usize] != File::Unnamed {
                open.push(0, Rule(tint));
            }
            let words = match side {
                Side::New => Tint::WORDS_INSERTED,
                _ => Tint::WORDS_DELETED,
            };
            let changed = self.words.line(self.next);
            self.errors.clear();
            if side == Side::New {
                words::whitespace_errors(own, width as usize, &mut self.errors);
            }
            if self.errors.is_empty() {
                for &(a, b) in changed {
                    open.push(a, Rule(Tint::SAME));
                    open.push(b, Rule(words));
                }
            } else {
                // the changed words but where an error is, and the errors, in order
                let pieces = &mut self.pieces;
                pieces.clear();
                for &(mut a, b) in changed {
                    for &(x, y) in &self.errors {
                        if x < b && y > a {
                            if x > a {
                                pieces.push((a, x, words));
                            }
                            a = y;
                        }
                    }
                    if b > a {
                        pieces.push((a, b, words));
                    }
                }
                let errors = self
                    .errors
                    .iter()
                    .map(|&(a, b)| (a, b, Tint::WORDS_DELETED));
                pieces.extend(errors);
                pieces.sort_unstable_by_key(|m| m.0);
                for &(a, b, rule) in pieces.iter() {
                    open.push(a, Rule(Tint::SAME));
                    open.push(b, Rule(rule));
                }
            }
        }
        // the side the line shows on, its language's: a context line's the new file's
        let lexed = match side {
            Side::Old => Side::Old,
            _ => Side::New,
        };
        if self.files[lexed as usize] == File::Unnamed {
            if let Some(m) = mark {
                let (mark, text) = self.marks[m];
                open.push(marked, mark);
                if len > marked {
                    open.push(len, text);
                }
            }
            return open.end();
        }
        // the mark is ASCII, or the line is shorter than it
        let text = line.get(marked as usize..).unwrap_or_default();
        // a changed line's mark, then its text's runs lexed in place after it, their ends moved
        // past the mark: not lexed apart and copied over (X-175)
        if let Some(m) = mark {
            open.push(marked, self.marks[m].0);
        }
        let from = open.runs.len();
        // the new side's state before a context line, which its old side starts from when the
        // sides' states are the same
        let before = match side {
            Side::Both => self.new,
            _ => State::default(),
        };
        self.lex(lexed, text, theme, Some(open.runs));
        if side == Side::Both {
            // the old side, from where it is: the new side's state when they're the same
            match self.files {
                [File::Lang(i), File::Lang(j)] if i == j && self.old == before => {
                    self.old = self.new;
                }
                _ => self.lex(Side::Old, text, theme, None),
            }
        }
        let runs = &mut open.runs[from..];
        for r in runs.iter_mut() {
            r.end += marked;
        }
        // a context line's mark plain, joined to its text's first run where that's plain too;
        // a changed line's joined where its first run is the mark's rule (as `OpenLine::push`)
        if let Some(&first) = runs.first() {
            let prev = match mark {
                Some(_) => open.runs[from - 1].rule,
                None => NONE,
            };
            match (mark, first.rule == prev) {
                (Some(_), true) => {
                    open.runs[from - 1].end = first.end;
                    open.runs.remove(from);
                }
                (None, false) if marked > 0 => open.runs.insert(
                    from,
                    Run {
                        end: marked,
                        rule: NONE,
                    },
                ),
                _ => {}
            }
        }
        open.end();
    }

    /// Whether the hunk whose lines are `ahead`, or are left from `first` on, is a word diff's
    /// (PGR-020): one of its lines starts with none of a diff's marks, before any that starts with
    /// `+` or `-`, or a hunk before was one, and it has changed words. Read as far as a streamed
    /// print holds it, as [`hunk_text`]. Out of line: a hunk of any other diff's is told by
    /// [`starts_bare`].
    #[cold]
    #[inline(never)]
    fn is_worded(&self, first: Option<&str>, ahead: Ahead<'_>) -> bool {
        // a line with no mark, in the output of a word diff
        if self.worded && first.is_some_and(|line| !ends_words(line)) {
            return true;
        }
        let mut lines = first
            .into_iter()
            .chain(ahead)
            .scan((0, 0), |(lines, bytes), line| {
                *lines += 1;
                *bytes += line.len() + 1;
                let held = *lines <= BLOCK_LINES - 2 && *bytes <= BLOCK_BYTES;
                (held && !ends_words(line)).then_some(line)
            });
        let bare = |line: &str| match line.as_bytes().first() {
            Some(b'+' | b'-') => Some(false),
            Some(b' ' | b'\\') | None => None,
            Some(_) => Some(true),
        };
        (self.worded || lines.clone().find_map(bare) == Some(true))
            && lines.any(|line| Changed::of(line).next().is_some())
    }

    /// A word diff's `line`, if it has changed words: its text in the file's language, each side's
    /// lexed without the other's words, the changed words on their tint and their brackets in the
    /// marks' rules. A line all of which is one is an added or a removed one, on the line's tint.
    #[cold]
    #[inline(never)]
    fn word_line(&mut self, line: &str, theme: &SyntaxTheme, out: &mut LineRuns) -> bool {
        let changed: Vec<_> = Changed::of(line).collect();
        if changed.is_empty() {
            return false;
        }
        let whole = match changed[..] {
            [(0, to, side)] if to == line.len() => Some(side),
            _ => None,
        };
        // each side's text, in [`Side`]'s order
        let mut texts = [String::new(), String::new()];
        let mut at = 0;
        for &(from, to, side) in &changed {
            for text in &mut texts {
                text.push_str(&line[at..from]);
            }
            texts[side as usize].push_str(&line[from + 2..to - 2]);
            at = to;
        }
        for text in &mut texts {
            text.push_str(&line[at..]);
        }
        let mut sides = [Laid::default(), Laid::default()];
        for side in [Side::New, Side::Old] {
            // an added line is no line of the old file, not a blank one
            if whole.is_none_or(|s| s == side) {
                let i = side as usize;
                self.lex(side, &texts[i], theme, Some(&mut sides[i].runs));
            }
        }
        let mut open = out.open_line();
        match whole {
            Some(Side::New) => open.push(0, Rule(Tint::INSERTED)),
            Some(_) => open.push(0, Rule(Tint::DELETED)),
            // painting walks a line's words for each of its runs, so a long line has none, as a
            // change block past `BLOCK_BYTES` has none
            None if line.len() > BLOCK_BYTES => {}
            None => {
                let mut at = 0;
                for &(from, to, side) in &changed {
                    if from > at {
                        open.push(from as u32, Rule(Tint::SAME));
                    }
                    let words = match side {
                        Side::New => Tint::WORDS_INSERTED,
                        _ => Tint::WORDS_DELETED,
                    };
                    open.push(to as u32, Rule(words));
                    at = to;
                }
            }
        }
        let [new, old] = &mut sides;
        let mut at = 0;
        for &(from, to, side) in &changed {
            new.lay(&mut open, from - at, at);
            old.skip(from - at);
            let (mark, _) = self.marks[side as usize];
            open.push(from as u32 + 2, mark);
            let text = to - from - 4;
            match side {
                Side::New => new.lay(&mut open, text, from + 2),
                _ => old.lay(&mut open, text, from + 2),
            }
            open.push(to as u32, mark);
            at = to;
        }
        new.lay(&mut open, line.len() - at, at);
        open.end();
        true
    }

    /// Lex `text`, a hunk line's after its mark, on `side`'s state in its file's language:
    /// its runs at `shown`'s end, else for the state alone (a context line's old side). Nothing
    /// for a file in no language ada lexes.
    fn lex(&mut self, side: Side, text: &str, theme: &SyntaxTheme, shown: Option<&mut Vec<Run>>) {
        let File::Lang(i) = self.files[side as usize] else {
            return;
        };
        let rules = &mut self.langs[i];
        let lang = rules.lang;
        let state = match side {
            Side::Old => &mut self.old,
            _ => &mut self.new,
        };
        if let Some(runs) = shown {
            let resolving = &mut Resolving { rules, theme };
            ada_parse::lex_runs(lang, text, state, &mut self.spans, resolving, runs);
        } else {
            self.spare.clear();
            ada_parse::lex_runs(
                lang,
                text,
                state,
                &mut self.spans,
                &mut Plain,
                &mut self.spare,
            );
        }
    }

    /// A hunk header, as Diff's lexer has its start `diff` (the whole line, or a context hunk's
    /// stars) but its section text, bytes `section`, in the file's language from a fresh state.
    fn hunk_line(
        &mut self,
        line: &str,
        diff: &str,
        (s, e): (u32, u32),
        theme: &SyntaxTheme,
        out: &mut LineRuns,
    ) {
        self.diff_runs(diff, theme);
        let mut open = out.open_line();
        let section = match self.files[Side::New as usize] {
            File::Lang(i) if s < e => {
                let rules = &mut self.langs[i];
                let (lang, text) = (rules.lang, &line[s as usize..e as usize]);
                self.spare.clear();
                let resolving = &mut Resolving { rules, theme };
                let state = &mut State::default();
                ada_parse::lex_runs(
                    lang,
                    text,
                    state,
                    &mut self.spans,
                    resolving,
                    &mut self.spare,
                );
                !self.spare.is_empty()
            }
            _ => false,
        };
        if !section {
            for r in &self.runs {
                open.push(r.end, r.rule);
            }
            return open.end();
        }
        clipped(&mut open, &self.runs, 0, s);
        for r in &self.spare {
            open.push(r.end + s, r.rule);
        }
        // a context hunk's runs end at its stars
        if e < line.len() as u32 {
            clipped(&mut open, &self.runs, e, line.len() as u32);
        }
        open.end();
    }

    /// The file a header names, its language looked up at the first hunk: a new file's section
    /// (`diff …`) forgets the one before, a combined diff's names none. `---` names the old file
    /// and `+++` the new one, which a rename to another extension tells apart (PGR-006).
    fn name(&mut self, header: DiffHeader<'_>) {
        let (old, new) = match header {
            DiffHeader::Diff(path) => {
                self.files = [File::Unnamed; 2];
                self.asks = [Asks::Nothing; 2];
                self.named = path.map(|p| (Some(p.to_owned()), Some(p.to_owned())));
                return;
            }
            // a file added or deleted: the other side's name stands
            DiffHeader::From(None) | DiffHeader::To(None) => return,
            DiffHeader::From(Some(p)) => (Some(p), None),
            DiffHeader::To(Some(p)) => (None, Some(p)),
            DiffHeader::Index(p) => (Some(p), Some(p)),
        };
        let named = self.named.get_or_insert_default();
        for (side, path) in [(&mut named.0, old), (&mut named.1, new)] {
            if let Some(p) = path {
                let name = side.get_or_insert_default();
                name.clear();
                name.push_str(p);
            }
        }
    }

    /// The files the headers since the last hunk named, their languages looked up: a side not
    /// named takes the other's.
    fn resolve(&mut self, theme: &SyntaxTheme) {
        let Some((old, new)) = self.named.take() else {
            return;
        };
        let (old, new) = (
            old.as_deref().or(new.as_deref()),
            new.as_deref().or(old.as_deref()),
        );
        let old_file = old.map_or(File::Unnamed, |p| self.language(p, theme));
        let old_asks = old.map_or(Asks::Nothing, |p| Asks::of(p, old_file));
        let (new_file, new_asks) = match new {
            Some(p) if new != old => {
                let file = self.language(p, theme);
                (file, Asks::of(p, file))
            }
            _ => (old_file, old_asks),
        };
        self.files = [new_file, old_file];
        self.asks = [new_asks, old_asks];
    }

    /// The language of the file at `path`: an index into `langs`, the language's rules added
    /// when it's new; [`File::Plain`] for one in no language ada lexes. An assembly file's
    /// architecture is, until its hunks' lines say ([`Diff::assembly`]), its path's directory's
    /// (`arch/x86/`, `aarch64/`), else the last such file's, else its name's (X-180).
    fn language(&mut self, path: &str, theme: &SyntaxTheme) -> File {
        let name = path.rsplit('/').next().unwrap_or(path);
        if Lang::is_include(name) {
            return File::Include;
        }
        let lang = match assembly(name) {
            Some(by_name) => Lang::assembly_by_dir(path).or(self.asm).unwrap_or(by_name),
            None => match language(path, self.c_family) {
                Some(lang) => lang,
                None => return File::Plain,
            },
        };
        if matches!(lang, Lang::C | Lang::Cpp | Lang::ObjC | Lang::ObjCpp) {
            self.c_family = Some(lang);
        }
        File::Lang(self.rules(lang, theme))
    }

    /// `lang`'s index into `langs`, its rules added when it's new.
    fn rules(&mut self, lang: Lang, theme: &SyntaxTheme) -> usize {
        match self.langs.iter().position(|r| r.lang == lang) {
            Some(i) => i,
            None => {
                self.langs.push(ParseRules::cached(lang, theme.id));
                self.langs.len() - 1
            }
        }
    }

    /// At the hunk `header` starts, of `counts` lines, a script's language by its `#!` line, where
    /// its name says none or only looks like an extension ([`Asks::Script`]) and the hunk is from the
    /// file's top (PGR-020); the file's hunks after it keep it. Each side by its own first line, by
    /// the other's where that's past what a streamed print holds, as [`hunk_text`].
    #[cold]
    #[inline(never)]
    fn script(&mut self, header: &str, counts: (u32, u32), ahead: Ahead<'_>, theme: &SyntaxTheme) {
        let asked = [Side::New, Side::Old]
            .map(|side| self.asks[side as usize] == Asks::Script && from_top(header, side));
        if asked == [false; 2] {
            return;
        }
        // each side's first line's language, once it's read: a side with no lines has none
        let mut firsts = [
            (counts.1 == 0).then_some(None),
            (counts.0 == 0).then_some(None),
        ];
        let mut bytes = 0;
        for line in ahead.take(BLOCK_LINES - 2) {
            bytes += line.len() + 1;
            if bytes > BLOCK_BYTES {
                break;
            }
            let (sides, text): (&[Side], _) = match line.as_bytes().first() {
                Some(b'+') => (&[Side::New], &line[1..]),
                Some(b'-') => (&[Side::Old], &line[1..]),
                Some(b' ') => (&[Side::New, Side::Old], &line[1..]),
                Some(b'\\') => continue,
                // a word diff's line, or an empty one
                _ => (&[Side::New, Side::Old], line),
            };
            for &side in sides {
                firsts[side as usize].get_or_insert_with(|| super::own(sniff::script(text)?));
            }
            if firsts.iter().all(Option::is_some) {
                break;
            }
        }
        for (i, asked) in asked.into_iter().enumerate() {
            let lang = firsts[i].unwrap_or(firsts[1 - i].flatten());
            if let Some(lang) = lang.filter(|_| asked) {
                self.files[i] = File::Lang(self.rules(lang, theme));
            }
        }
    }

    /// At a hunk's start, an assembly file's architecture by the hunk's lines, its own so far
    /// where they don't say: each hunk starts its lexers afresh, so a hunk's registers decide
    /// it and the hunks after it, read as far as a streamed print holds them (X-180); a `.i`'s
    /// language, 68k's once a hunk's lines say (X-186); a `.inc`'s the C family's where the diff
    /// has named a file of it and a hunk's lines end as its do (HL-022).
    fn assembly(&mut self, hunk: Hunk<'_>, theme: &SyntaxTheme) {
        let mut text = None;
        for side in 0..2 {
            if self.files[side] == File::Include {
                let text = text.get_or_insert_with(|| hunk_text(hunk));
                if let Some(lang) = Lang::for_include(text.as_bytes()) {
                    self.files[side] = File::Lang(self.rules(lang, theme));
                }
                continue;
            }
            let File::Lang(i) = self.files[side] else {
                continue;
            };
            let was = self.langs[i].lang;
            if !was.is_assembly() {
                continue;
            }
            let text = text.get_or_insert_with(|| hunk_text(hunk));
            // not by the sniffer, whose regexes cost more than the hunk
            if self.asks[side] == Asks::Include
                && let Some(lang) = self.c_family
                && sniff::c_ends(text).is_some_and(|e| e >= sniff::C_ENDS)
            {
                self.files[side] = File::Lang(self.rules(lang, theme));
                continue;
            }
            let lang = Lang::for_assembly(text.as_bytes(), was);
            self.asm = Some(lang);
            if lang != was {
                self.files[side] = File::Lang(self.rules(lang, theme));
            }
        }
    }

    /// `line`'s runs as Diff's lexer has them, into `runs`.
    fn diff_runs(&mut self, line: &str, theme: &SyntaxTheme) {
        self.runs.clear();
        let resolving = &mut Resolving {
            rules: &mut self.diff,
            theme,
        };
        let state = &mut State::default();
        ada_parse::lex_runs(
            Lang::Diff,
            line,
            state,
            &mut self.spans,
            resolving,
            &mut self.runs,
        );
    }
}

/// Read the change block `first` starts, the hunk's counts `left` before it, as [`Diff::body`]
/// will read its lines: its lines as the diff has them (tabs, a `\r` at the end) into `block`,
/// which is empty, and how many are removed lines; `None` when the block is past
/// [`BLOCK_LINES`] or [`BLOCK_BYTES`].
fn read_block<'a>(
    first: &'a str,
    left: Option<(u32, u32)>,
    ahead: Ahead<'a>,
    block: &mut Vec<&'a str>,
) -> Option<usize> {
    let (mut old, mut new) = left?;
    let (mut lines, mut bytes, mut removed) = (0, 0, 0);
    // `after` the lines after `line`
    let (mut line, mut after) = (first, ahead);
    loop {
        lines += 1;
        bytes += line.strip_suffix('\r').unwrap_or(line).len() + 1;
        if lines > BLOCK_LINES || bytes > BLOCK_BYTES {
            return None;
        }
        // a hunk's lines end at a file's headers, as [`Diff::body`] and [`Diff::loose`] end them
        if file_follows(line, after, left == Some(LOOSE)) {
            break;
        }
        let pushed = match line.as_bytes().first() {
            Some(b'+') if new > 0 => {
                new -= 1;
                true
            }
            Some(b'-') if old > 0 && removed == block.len() => {
                old -= 1;
                removed += 1;
                true
            }
            Some(b'\\') => false,
            _ => break,
        };
        if pushed {
            block.push(line);
            if (old, new) == (0, 0) {
                break;
            }
        }
        match after.next_raw() {
            Some(next) => line = next,
            None => break,
        }
    }
    Some(removed)
}

/// `v` emptied, as a vector of strings of another lifetime on the same allocation: a change
/// block's lines are read into one vector, kept from block to block.
fn recycle<'b>(mut v: Vec<&str>) -> Vec<&'b str> {
    v.clear();
    v.into_iter().map(|_| unreachable!("emptied")).collect()
}

/// The longest `+++` line [`file_follows`] takes for a header: past it, a streamed print may hold
/// only its start, and not the line after it (PGR-008's bounded read-ahead).
const HEADER_MAX: usize = 4 << 10;

/// Whether `line` is a file's `---` header, `after` the lines after it: a `+++` follows it, and,
/// unless the hunk is `loose`, an `@@` that. In a hunk that counts more lines than it has, a
/// patch edited by hand, the next file's headers end it (PGR-006).
fn file_follows(line: &str, mut after: Ahead<'_>, loose: bool) -> bool {
    line.starts_with("--- ")
        && after
            .next()
            .is_some_and(|n| n.starts_with("+++ ") && n.len() <= HEADER_MAX)
        && (loose || after.next().is_some_and(|n| n.starts_with("@@ ")))
}

/// Whether the lines of `side` in the hunk `header` starts (`@@ -a,b +c,d @@`, a combined diff's
/// first parent's for the old one) are from their file's first on.
fn from_top(header: &str, side: Side) -> bool {
    let sign = if side == Side::Old { b'-' } else { b'+' };
    // a byte at a time: the range is a few bytes in, and a split by a search cost ~300
    // instructions (PGR-022)
    let b = header.as_bytes();
    let Some(at) = b.windows(2).position(|w| w == [b' ', sign]) else {
        return true;
    };
    matches!(b[at + 2..], [b'0' | b'1'] | [b'0' | b'1', b',' | b' ', ..])
}

/// Whether a hunk whose lines are `ahead` has one that starts with none of a diff's marks before
/// any that starts with `+` or `-`: by the lines' first bytes alone, two or three lines of a hunk
/// as git writes one.
fn starts_bare(mut ahead: Ahead<'_>) -> bool {
    for _ in 0..BLOCK_LINES - 2 {
        let Some(line) = ahead.next_raw() else {
            return false;
        };
        match line.as_bytes().first() {
            Some(b'+' | b'-') => return false,
            Some(b' ' | b'\\' | b'\r') | None => {}
            Some(_) => return true,
        }
    }
    false
}

/// Whether `line` ends a word diff's hunk ([`Other::Words`]): the next hunk's or file's header, or
/// a commit's or a mail's.
fn ends_words(line: &str) -> bool {
    line.starts_with("@@ -")
        || line.starts_with("diff --")
        || commit_line(line).is_some()
        || mbox_from(line).is_some()
}

/// A word diff's changed words in a line, in order: where each starts and ends, `[-` and `-]` or
/// `{+` and `+}` in it, and the side it's of. git cuts words at blanks, so a bracket after one, at
/// the line's start or right after a changed word is taken before one inside a word (`a[-1]`),
/// which `--word-diff-regex` may write. One pass over the line, whatever is left open in it.
struct Changed<'a> {
    line: &'a [u8],
    at: usize,
}

impl<'a> Changed<'a> {
    fn of(line: &'a str) -> Self {
        Self {
            line: line.as_bytes(),
            at: 0,
        }
    }
}

impl Iterator for Changed<'_> {
    type Item = (usize, usize, Side);

    fn next(&mut self) -> Option<Self::Item> {
        let b = self.line;
        // the bracket open: where it starts, its mark, and whether it starts a word
        let mut open: Option<(usize, u8, bool)> = None;
        let mut i = self.at;
        while let Some(&[x, y]) = b.get(i..i + 2) {
            if matches!((x, y), (b'[', b'-') | (b'{', b'+')) {
                let starts = i == self.at || b[i - 1].is_ascii_whitespace();
                if starts || open.is_none_or(|(.., starts)| !starts) {
                    open = Some((i, y, starts));
                    i += 2;
                    continue;
                }
            }
            if let Some((from, mark, _)) = open
                && x == mark
                && y == if mark == b'-' { b']' } else { b'}' }
                && i > from + 2
            {
                // a changed word that ends in `+}` itself
                let mut to = i + 2;
                while b[to..].starts_with(&[x, y]) {
                    to += 2;
                }
                self.at = to;
                let side = if mark == b'-' { Side::Old } else { Side::New };
                return Some((from, to, side));
            }
            i += 1;
        }
        self.at = b.len();
        None
    }
}

/// A side's text's runs, laid into a line a piece at a time ([`Diff::word_line`]).
#[derive(Default)]
struct Laid {
    runs: Vec<Run>,
    /// The first run not wholly laid, and the text's bytes laid.
    next: usize,
    at: usize,
}

impl Laid {
    /// The next `len` bytes, plain past the runs, onto a line whose runs so far end at `to`.
    fn lay(&mut self, open: &mut OpenLine<'_>, len: usize, to: usize) {
        let end = self.at + len;
        while self.at < end {
            let run = self.runs.get(self.next);
            let stop = run.map_or(end, |r| end.min(r.end as usize));
            if stop > self.at {
                let rule = run.map_or(NONE, |r| r.rule);
                open.push((stop + len + to - end) as u32, rule);
                self.at = stop;
            }
            if self.at < end {
                self.next += 1;
            }
        }
    }

    /// The next `len` bytes, not laid.
    fn skip(&mut self, len: usize) {
        self.at += len;
        while self
            .runs
            .get(self.next)
            .is_some_and(|r| r.end as usize <= self.at)
        {
            self.next += 1;
        }
    }
}

/// A context diff's hunk's first line's start.
const STARS: &str = "***************";

/// Whether `line` starts a context diff's hunk, `***************`, and where its section text
/// is, as `diff -c -p` writes it (`*************** int main ()`).
fn context_hunk(line: &str) -> Option<(u32, u32)> {
    let rest = line.strip_prefix(STARS)?;
    if !rest.is_empty() && !rest.starts_with(' ') {
        return None;
    }
    let s = line.len() - rest.trim_start_matches(' ').len();
    let e = line.trim_end_matches(' ').len().max(s);
    Some((s as u32, e as u32))
}

/// A loose hunk's counts ([`Diff::loose`]): more lines than any diff has.
const LOOSE: (u32, u32) = (u32::MAX, u32::MAX);

/// The hash of an mbox's `From <hash> <date>`, a `format-patch` mail's first line.
fn mbox_from(line: &str) -> Option<&str> {
    line.strip_prefix("From ")
        .and_then(|r| r.split(' ').next())
        .filter(|h| matches!(h.len(), 40 | 64) && is_hash(h))
}

/// A `commit <hash>` line's hash, and the length of the mark before it with its space: `<` or
/// `>` (`--left-right`), `-` (`--boundary`), `=` or `+` (`--cherry-mark`), `^`; 0 for none.
fn commit_line(line: &str) -> Option<(usize, &str)> {
    let rest = line.strip_prefix("commit ")?;
    let (mark, rest) = match rest.as_bytes() {
        [b'<' | b'>' | b'-' | b'=' | b'+' | b'^', b' ', ..] => (2, &rest[2..]),
        _ => (0, rest),
    };
    let hash = rest.split(' ').next()?;
    (hash.len() >= 7 && is_hash(hash)).then_some((mark, hash))
}

/// Whether `word` is all hex digits, as a hash is.
fn is_hash(word: &str) -> bool {
    !word.is_empty() && word.bytes().all(|b| b.is_ascii_hexdigit())
}

/// The language a diff's file `path` is in, among those ada-parse lexes, by its name as ada-parse
/// names a file. A `.h` (and its CMake template) is `c_family`'s, the C family's last file in the
/// diff, a header being mostly of its neighbors' language (X-134); with none, what X-134 reads
/// of no text. Not by its own text, as a file's: that lies past what a streamed print has read,
/// and a streamed diff must read as the whole one does.
fn language(path: &str, c_family: Option<Lang>) -> Option<Lang> {
    let name = path.rsplit('/').next()?;
    if let Some(alone) = filetype::header_by_text(name, "") {
        let cpp = matches!(c_family, Some(Lang::Cpp | Lang::ObjCpp));
        return Some(match alone {
            Lang::CMakeCHeader | Lang::CMakeCppHeader if cpp => Lang::CMakeCppHeader,
            Lang::CMakeCHeader | Lang::CMakeCppHeader => Lang::CMakeCHeader,
            alone => c_family.unwrap_or(alone),
        });
    }
    // a `.conf` by its directories too (HL-022), plain where they don't say: its text isn't asked
    let whole = Lang::strip_ignored_suffix(path).unwrap_or(path);
    if let Some(lang) = Lang::conf_by_path(whole) {
        return Some(lang);
    }
    // ada-parse's naming alone: only a language it lexes is wanted, and bat's set's lists cost
    // a search a file (X-174: three fifths of Diff's corpus's time)
    Lang::from_file_name(name)
        .or_else(|| Lang::strip_ignored_suffix(name).and_then(Lang::from_file_name))
}

/// Extensions most diffs' files have that name no assembly and none of the C family's languages.
const LEAVE_NOTHING: [&str; 26] = [
    "rs", "md", "toml", "json", "yaml", "yml", "txt", "js", "ts", "tsx", "jsx", "py", "go", "java",
    "kt", "rb", "php", "cs", "html", "css", "scss", "xml", "sh", "sql", "lock", "svg",
];

/// Whether the file at `path` tells nothing of the files after it in a diff ([`Carried`]), by its
/// extension alone: only the C family's and assembly do.
fn leaves_nothing(path: &str) -> bool {
    path.rsplit_once('.')
        .is_some_and(|(_, ext)| LEAVE_NOTHING.contains(&ext))
}

/// The architecture an assembly file's name gives (`.s`, `.S`, `.asm`; bat's), a suffix bat
/// ignores off first; `None` for any other name.
fn assembly(name: &str) -> Option<Lang> {
    Lang::assembly_by_text(name).or_else(|| Lang::strip_ignored_suffix(name).and_then(assembly))
}

/// A hunk, as an assembly file's architecture is read from it: its first line where that isn't
/// an `@@` (a loose hunk's, [`LOOSE`]), its counts, and the lines after the first or the `@@`.
type Hunk<'a> = (Option<&'a str>, (u32, u32), Ahead<'a>);

/// The text of a hunk's lines, their marks off: up to the hunk's end or a file's headers, within [`BLOCK_BYTES`] and two lines
/// short of [`BLOCK_LINES`] (a file's headers, which end it, are read past the last), so within
/// what a streamed print holds past any line, and it reads as the whole diff does.
fn hunk_text((mut first, (mut old, mut new), mut ahead): Hunk<'_>) -> String {
    let loose = (old, new) == LOOSE;
    let (mut text, mut lines, mut bytes) = (String::new(), 0, 0);
    while (old, new) != (0, 0) {
        let Some(line) = first.take().or_else(|| ahead.next_raw()) else {
            break;
        };
        let line = line.strip_suffix('\r').unwrap_or(line);
        lines += 1;
        bytes += line.len() + 1;
        if lines > BLOCK_LINES - 2 || bytes > BLOCK_BYTES || file_follows(line, ahead, loose) {
            break;
        }
        match line.as_bytes().first() {
            Some(b'+') if new > 0 => new -= 1,
            Some(b'-') if old > 0 => old -= 1,
            Some(b' ') | None if old > 0 && new > 0 => (old, new) = (old - 1, new - 1),
            Some(b'\\') => continue,
            _ => break,
        }
        text.push_str(line.get(1..).unwrap_or(""));
        text.push('\n');
    }
    text
}

/// A line's runs pushed in order, an empty one skipped.
pub(super) struct Runs<'a> {
    open: OpenLine<'a>,
    at: u32,
}

impl<'a> Runs<'a> {
    pub(super) fn new(open: OpenLine<'a>) -> Self {
        Runs { open, at: 0 }
    }

    /// The bytes up to `end` take `rule`.
    pub(super) fn to(&mut self, end: u32, rule: Rule) {
        if end > self.at {
            self.open.push(end, rule);
            self.at = end;
        }
    }

    pub(super) fn end(self) {
        self.open.end();
    }
}

/// A commit line's words after its hash, bytes `at..`: `--parents`' hashes, `-m`'s
/// ` (from <hash>)`, and refs ` (HEAD -> main, tag: v1.0)`, the hashes and refs in their color
/// and the rest dimmed (PGR-006: `from` is no ref).
fn refs(open: &mut Runs<'_>, p: &Preamble, line: &str, at: usize) {
    let mut end = at as u32;
    // in parentheses: whether they're `(from …)`'s
    let mut group = None;
    for word in line[at..].split(' ') {
        let start = end;
        end += word.len() as u32;
        if !word.is_empty() {
            let name = word.trim_start_matches('(');
            if name.len() < word.len() {
                group = Some(name == "from");
            }
            let lead = start + (word.len() - name.len()) as u32;
            let closes = name.ends_with(')');
            let name = name.trim_end_matches([',', ')']);
            let rule = match group {
                None if is_hash(name) => p.hash,
                Some(true) if name != "from" => p.hash,
                Some(true) => p.dim,
                _ if matches!(name, "->" | "tag:") => p.dim,
                _ => p.git_ref,
            };
            open.to(start, NONE);
            open.to(lead, p.dim);
            open.to(lead + name.len() as u32, rule);
            open.to(end, p.dim);
            if closes {
                group = None;
            }
        }
        end += 1;
    }
}

/// The rule `runs` give byte `at`, plain past them.
fn rule_at(runs: &[Run], at: u32) -> Rule {
    runs.iter().find(|r| r.end > at).map_or(NONE, |r| r.rule)
}

/// `runs`' rules over bytes `from..to`, onto a line whose runs so far end at `from`; plain where
/// they end before `to`.
fn clipped(open: &mut OpenLine<'_>, runs: &[Run], from: u32, to: u32) {
    let mut start = 0;
    for r in runs {
        if start >= to {
            return;
        }
        if r.end > from {
            open.push(r.end.min(to), r.rule);
        }
        start = r.end;
    }
    if start < to {
        open.push(to, NONE);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_hunk_is_from_the_top_by_its_range() {
        let sides = |header| [Side::Old, Side::New].map(|side| from_top(header, side));
        assert_eq!(sides("@@ -1,3 +1,4 @@ fn x"), [true, true]);
        assert_eq!(sides("@@ -0,0 +1 @@"), [true, true]);
        assert_eq!(sides("@@ -1 +12,2 @@"), [true, false]);
        assert_eq!(sides("@@ -10,3 +1,4 @@"), [false, true]);
        // the first parent's, and a section's ` -1` and ` +1` aren't read
        assert_eq!(sides("@@@ -7,2 -1,2 +9,3 @@@ a -1 +1"), [false, false]);
        // no range: a context diff's
        assert_eq!(sides("***************"), [true, true]);
    }

    #[test]
    fn only_the_c_familys_and_assembly_files_tell_of_the_next() {
        let tells = |path: &str| {
            let name = path.rsplit('/').next().unwrap();
            let family = [Lang::C, Lang::Cpp, Lang::ObjC, Lang::ObjCpp];
            Lang::is_include(name)
                || assembly(name).is_some()
                || filetype::is_inc(name)
                || language(path, None).is_some_and(|l| family.contains(&l) || l.is_assembly())
        };
        for ext in LEAVE_NOTHING {
            for path in ["a", "a.h", "a.s", "a.c", "arch/x86/a", "CMakeLists", ""] {
                let path = format!("{path}.{ext}");
                assert!(leaves_nothing(&path) && !tells(&path), "{path}");
            }
        }
        for path in ["a.h", "a.c", "a.S", "a.mm", "a.c.bak", "x.rs/a.c"] {
            assert!(!leaves_nothing(path) && tells(path), "{path}");
        }
    }
}
