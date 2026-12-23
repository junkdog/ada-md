//! Fish's scripts, one scanner of ada's own (X-210), from a floor probe (the same file built with
//! `ADA_PARSE_X210_SOL`): one loop over a line's bytes, a byte's action one load from a table
//! ([`ACT`]), what a word is told by where it stands ([`Scan::want`], a byte) and, at a
//! command's place only, looked up once ([`WORDS`]); frames only for what nests across a word
//! ([`Scan::frames`], four bits a level): command substitutions, brace expansions, a variable's
//! index, `{ … }` blocks.
//!
//! The reading is fish's own (4.x's tokenizer and parser), not bash's: a word is one token however
//! many quotes, variables and substitutions it holds, `#` opens a comment only where a token
//! starts, `&` before a word's byte is that byte's, `(…)` and `"…$(…)…"` nest statements in a word,
//! braces and a slice hold their spaces, and keywords are keywords only where a command stands.

mod pattern;
#[cfg(test)]
mod tests;

use crate::emit::{Rules, Run, Runs, Sink, Spans};
use crate::prim::{char_len, find_in, name_run};
use crate::words::{Words, text_len};
use crate::{Out, State};
use pattern::{RE_BASE, S_SUB};

/// The floor probe (X-210's `sol`): a word its place's leaf, an option one kind, no escape,
/// number, file descriptor, glob or slice read, no function's name, no `for`'s `in`, no test's
/// brackets, no assignment.
const SOL: bool = option_env!("ADA_PARSE_X210_SOL").is_some();

macro_rules! leaves {
    ($($name:ident = $scopes:literal,)*) => {
        crate::strs! {
            /// The leaves: a token's scopes.
            static LEAVES = ["", $($scopes),*]
        }
        leaves!(@ids 1u16; $($name)*);
    };
    (@ids $n:expr; $name:ident $($rest:ident)*) => {
        const $name: u16 = $n;
        leaves!(@ids $n + 1; $($rest)*);
    };
    (@ids $n:expr;) => {};
}

leaves! {
    COMMENT = "comment.line.fish",
    COMMENT_MARK = "comment.line.fish punctuation.definition.comment.fish",
    SQ = "string.quoted.single.fish",
    SQ_BEGIN = "string.quoted.single.fish punctuation.definition.string.begin.fish",
    SQ_END = "string.quoted.single.fish punctuation.definition.string.end.fish",
    SQ_ESCAPE = "string.quoted.single.fish constant.character.escape.fish",
    DQ = "string.quoted.double.fish",
    DQ_BEGIN = "string.quoted.double.fish punctuation.definition.string.begin.fish",
    DQ_END = "string.quoted.double.fish punctuation.definition.string.end.fish",
    DQ_ESCAPE = "string.quoted.double.fish constant.character.escape.fish",
    // a command's place
    COMMAND = "variable.function.fish",
    KEYWORD = "keyword.control.conditional.fish",
    OP_WORD = "keyword.operator.word.fish",
    NOT = "keyword.operator.word.not.fish",
    BANG = "keyword.operator.word.bang.fish",
    // `command`, `builtin`, `exec`, `time`: a command follows
    DECORATOR = "support.function.fish",
    TEST_BEGIN = "support.function.test.begin.fish",
    TEST_END = "support.function.test.end.fish",
    FUNCTION_NAME = "entity.name.function.fish",
    // an assignment's name before a command (`NAME=value cmd`)
    ASSIGNED = "variable.parameter.fish",
    ASSIGN = "keyword.operator.assignment.fish",
    // an argument's
    OPTION = "variable.parameter.fish",
    SHORT_MARK = "variable.parameter.fish punctuation.definition.option.short.fish",
    LONG_MARK = "variable.parameter.fish punctuation.definition.option.long.begin.fish",
    LONG_SEPARATOR = "variable.parameter.fish punctuation.definition.option.long.separator.fish",
    OPTIONS_END = "variable.parameter.fish punctuation.definition.option.end.fish",
    NUMBER = "constant.numeric.fish",
    // a word's pieces
    VAR_MARK = "variable.other.fish punctuation.definition.variable.fish",
    VAR = "variable.other.fish",
    // the `$` of `$(`
    SUB_MARK = "punctuation.definition.variable.fish",
    ESCAPE = "constant.character.escape.fish",
    LINE_CONTINUATION = "constant.character.escape.newline.fish",
    PAREN_BEGIN = "punctuation.section.parens.begin.fish",
    PAREN_END = "punctuation.section.parens.end.fish",
    BRACKET_BEGIN = "punctuation.section.brackets.begin.fish",
    BRACKET_END = "punctuation.section.brackets.end.fish",
    BRACE_BEGIN = "punctuation.section.braces.begin.fish",
    BRACE_END = "punctuation.section.braces.end.fish",
    BRACE_SEPARATOR = "punctuation.section.braces.separator.fish",
    RANGE = "keyword.operator.range.fish",
    TILDE = "keyword.operator.tilde.fish",
    STAR = "keyword.operator.single-star.fish",
    DOUBLE_STAR = "keyword.operator.double-star.fish",
    // between commands
    CONTROL = "keyword.operator.control.fish",
    PIPE = "keyword.operator.pipe.fish",
    WRITE = "keyword.operator.redirect.write.truncate.fish",
    APPEND = "keyword.operator.redirect.write.append.fish",
    READ = "keyword.operator.redirect.read.fish",
    DEREF = "keyword.operator.redirect.dereference.fish",
    CLOBBER = "keyword.operator.redirect.clobber-test.fish",
    FD = "constant.numeric.file-descriptor.fish",
    BLOCK_BEGIN = "punctuation.section.block.begin.fish",
    BLOCK_END = "punctuation.section.block.end.fish",
}

/// The kinds a language's other scanners may embed Fish with: every leaf's id, then a regex's in
/// each quote ([`pattern`]).
#[allow(dead_code)]
pub const KINDS: usize = RE_BASE as usize + 2 * crate::regex::KINDS;

/// The scopes under the language's base a kind carries, outermost first.
pub fn scopes(kind: u16) -> Vec<&'static str> {
    if kind >= RE_BASE {
        let i = (kind - RE_BASE) / crate::regex::KINDS as u16;
        if i >= 2 {
            return Vec::new();
        }
        let mut out = scopes(if i == 1 { DQ } else { SQ });
        out.extend(crate::regex::scopes(
            (kind - RE_BASE) % crate::regex::KINDS as u16,
        ));
        return out;
    }
    LEAVES.get(usize::from(kind)).map_or_else(Vec::new, |l| {
        l.split(' ').filter(|s| !s.is_empty()).collect()
    })
}

// A byte's action ([`ACT`]). Below `A_SOFT`, a word's plain byte; from `A_DELIM`, where a word ends
// (but in a brace expansion or a slice, which hold them).
const A_WORD: u8 = 0;
const A_DIGIT: u8 = 1;
const A_DASH: u8 = 2;
/// A comment where a token starts, else a word's byte.
const A_HASH: u8 = 3;
const A_TILDE: u8 = 4;
const A_BANG: u8 = 5;
const A_LBRACKET: u8 = 6;
const A_EQUALS: u8 = 7;
const A_SOFT: u8 = 8;
const A_COMMA: u8 = 8;
const A_RBRACKET: u8 = 9;
const A_STAR: u8 = 10;
const A_SQUOTE: u8 = 11;
const A_DQUOTE: u8 = 12;
const A_DOLLAR: u8 = 13;
const A_BACKSLASH: u8 = 14;
const A_LPAREN: u8 = 15;
const A_LBRACE: u8 = 16;
const A_RBRACE: u8 = 17;
/// `&`: a word's byte before another, else a job's end, `&&`, `&>` or `&|`.
const A_AMP: u8 = 18;
const A_DELIM: u8 = 19;
const A_SPACE: u8 = 19;
const A_RPAREN: u8 = 20;
const A_SEMI: u8 = 21;
const A_BAR: u8 = 22;
const A_LT: u8 = 23;
const A_GT: u8 = 24;

static ACT: [u8; 256] = {
    let mut t = [A_WORD; 256];
    let mut c = 0;
    while c < 128 {
        let b = c as u8;
        t[c] = match b {
            b' ' | b'\t' | b'\r' | 0x0b | 0x0c => A_SPACE,
            b'0'..=b'9' => A_DIGIT,
            b'-' => A_DASH,
            b'#' => A_HASH,
            b'~' => A_TILDE,
            b'!' => A_BANG,
            b'[' => A_LBRACKET,
            b'=' => A_EQUALS,
            b',' => A_COMMA,
            b']' => A_RBRACKET,
            b'*' => A_STAR,
            b'\'' => A_SQUOTE,
            b'"' => A_DQUOTE,
            b'$' => A_DOLLAR,
            b'\\' => A_BACKSLASH,
            b'(' => A_LPAREN,
            b'{' => A_LBRACE,
            b'}' => A_RBRACE,
            b'&' => A_AMP,
            b')' => A_RPAREN,
            b';' => A_SEMI,
            b'|' => A_BAR,
            b'<' => A_LT,
            b'>' => A_GT,
            _ => A_WORD,
        };
        c += 1;
    }
    t
};

/// Whether `c` (the line's end as `\n`) goes on a word after a `&`, as fish's tokenizer has it.
#[inline(always)]
fn string_byte(c: u8) -> bool {
    !matches!(
        c,
        0 | b' ' | b'\t' | b'\n' | b'\r' | b';' | b'|' | b'<' | b'>' | b'&'
    )
}

// The frames, four bits a level in [`Scan::frames`]. 0 is the script's, or a level lost past the
// sixteen.
/// A brace expansion's `{ … }` in a word.
const F_BRACE: u8 = 1;
/// A variable's slice, `$name[ … ]`.
const F_INDEX: u8 = 2;
/// A `{ … }` block where a command stands (fish 4.1).
const F_BLOCK: u8 = 3;
/// A command substitution, `( … )` or `$( … )`: four kinds, the statement it interrupts' test bit
/// and options' end bit in the low two.
const F_SUB: u8 = 4;
/// A command substitution in a `"…"` string, which goes on after its `)`.
const F_DQ_SUB: u8 = 8;
/// A command substitution in an assignment's value (`NAME=(…) cmd`): a command's place after
/// the word; no test or `--` stands before a command.
const F_SET_SUB: u8 = 12;
/// [`F_SET_SUB`]'s in a `"…"` string.
const F_SET_DQ_SUB: u8 = 13;
/// The bits of a level.
const FW: u32 = 4;

// What the next word is ([`Scan::want`]).
/// A command's place: a statement's start, after `;`, `|`, `&&`, `and`, `if`, `(`…
const W_CMD: u8 = 0;
/// An argument.
const W_ARG: u8 = 1;
/// A function's name, after `function`.
const W_FUNCTION: u8 = 2;
/// A loop's variable, after `for`.
const W_FOR: u8 = 3;
/// `in`, after a loop's variable.
const W_IN: u8 = 4;
/// A redirection's target.
const W_TARGET: u8 = 5;

// What a line's start goes on with ([`Scan::mode`]).
const M_CODE: u8 = 0;
/// A `'…'` string.
const M_SQ: u8 = 1;
/// A `"…"` string.
const M_DQ: u8 = 2;

// What a word at a command's place is ([`WORDS`], [`INFO`]): its leaf in the low byte, then the
// next `want`, then its flags.
const NEXT: u32 = 8;
/// Only after a loop's variable: `in`.
const ONLY_IN: u32 = 1 << 16;
/// `[`: a test, closed by a `]` word.
const TEST: u32 = 1 << 18;
/// `case`: its patterns are no options.
const PATTERNS: u32 = 1 << 19;
// Where fish's parser takes a keyword for a command of that name (`ast.rs`' statement): before
// `-h` or `--help` (`begin --help`, `and -h`)…
const HELP: u32 = 1 << 20;
/// … before any word starting with `-` (`command -v`, `not -x`)…
const DASH: u32 = 1 << 21;
/// … and with no word after it (`while ;`, `echo (function)`).
const NAKED: u32 = 1 << 22;
/// Any of them: the next word is looked at.
const PEEK: u32 = HELP | DASH | NAKED;
/// `string`: a command whose `match` and `replace` may take a regex ([`pattern`]).
const STRING: u32 = 1 << 23;

const fn word(leaf: u16, next: u8) -> u32 {
    leaf as u32 | (next as u32) << NEXT
}

/// The words a command's place may hold, each with what it is.
const WORD_LIST: &[(&[u8], u32)] = &[
    (b"if", word(KEYWORD, W_CMD) | HELP | NAKED),
    (b"else", word(KEYWORD, W_CMD)),
    (b"while", word(KEYWORD, W_CMD) | HELP | NAKED),
    (b"begin", word(KEYWORD, W_CMD) | HELP),
    (b"end", word(KEYWORD, W_ARG)),
    (b"function", word(KEYWORD, W_FUNCTION) | HELP | NAKED),
    (b"for", word(KEYWORD, W_FOR) | DASH | NAKED),
    (b"in", word(KEYWORD, W_ARG) | ONLY_IN),
    (b"switch", word(KEYWORD, W_ARG) | HELP | NAKED),
    (b"case", word(KEYWORD, W_ARG) | PATTERNS),
    // builtins to fish, control flow to bat's grammar and the themes
    (b"return", word(KEYWORD, W_ARG)),
    (b"break", word(KEYWORD, W_ARG)),
    (b"continue", word(KEYWORD, W_ARG)),
    (b"and", word(OP_WORD, W_CMD) | HELP),
    (b"or", word(OP_WORD, W_CMD) | HELP),
    (b"not", word(NOT, W_CMD) | DASH | NAKED),
    (b"!", word(BANG, W_CMD) | DASH | NAKED),
    (b"command", word(DECORATOR, W_CMD) | DASH | NAKED),
    (b"builtin", word(DECORATOR, W_CMD) | DASH | NAKED),
    (b"exec", word(DECORATOR, W_CMD) | DASH | NAKED),
    (b"time", word(DECORATOR, W_CMD)),
    (b"[", word(TEST_BEGIN, W_ARG) | TEST),
    (b"string", word(COMMAND, W_ARG) | STRING),
];

const N: usize = WORD_LIST.len();
static WORD_TEXT: [&[u8]; N] = {
    let mut t: [&[u8]; N] = [b""; N];
    let mut i = 0;
    while i < N {
        t[i] = WORD_LIST[i].0;
        i += 1;
    }
    t
};
static WORDS: Words<64, N, { text_len(&WORD_TEXT) }> = Words::new(&WORD_TEXT);
/// What a word is by its id; 0 for none.
static INFO: [u32; N + 1] = {
    let mut t = [0u32; N + 1];
    let mut i = 0;
    while i < N {
        t[i + 1] = WORD_LIST[i].1;
        i += 1;
    }
    t
};

/// Lex `b`, a line of Fish without its `\n`, from `state`.
#[inline(never)]
pub fn line(b: &[u8], state: &mut State, out: &mut Out) {
    line_on::<_, false>(b, state, out, Spans::new());
}

/// [`line()`]'s runs by theme rule pushed to `runs`.
#[inline(never)]
pub fn line_runs(
    b: &[u8],
    state: &mut State,
    out: &mut Out,
    rules: &mut dyn Rules,
    runs: &mut Vec<Run>,
) {
    let mut k = line_on::<_, true>(b, state, out, Runs::new(rules, runs));
    k.end_line(b.len());
}

#[inline(always)]
fn line_on<K: Sink, const SHARED: bool>(b: &[u8], state: &mut State, out: &mut Out, k: K) -> K {
    let mut s = Scan::new(b, out, k);
    s.load(state);
    s.k.open(s.out, b.len() / 4 + 16);
    s.lex_line::<SHARED>();
    s.k.close(s.out);
    *state = s.state();
    s.k
}

/// A block on one scan opened from `state` ([`crate::Carry`]).
pub fn block(
    state: &mut State,
    spans: &mut Vec<crate::Span>,
    pass: &mut dyn FnMut(&mut dyn crate::Carry) -> Option<usize>,
) -> Option<usize> {
    let mut out = Out::new(spans);
    let mut s = Scan::new(b"", &mut out, Spans::new());
    s.load(state);
    s.out.0.clear();
    s.k.open(s.out, 64);
    let rest = pass(&mut s);
    *state = s.state();
    rest
}

/// [`block`]'s runs by theme rule pushed to `runs` ([`crate::CarryRuns`]).
#[inline(never)]
pub fn block_runs(
    state: &mut State,
    spans: &mut Vec<crate::Span>,
    rules: &mut dyn Rules,
    runs: &mut Vec<Run>,
    lines: &mut crate::RunLines,
) -> Option<usize> {
    let mut out = Out::new(spans);
    let mut s = Scan::new(b"", &mut out, Runs::new(rules, runs));
    s.load(state);
    s.out.0.clear();
    s.k.open(s.out, 64);
    let rest = lines.pass(&mut s);
    *state = s.state();
    rest
}

impl crate::Carry for Scan<'_, '_, Spans> {
    fn next(&mut self, b: &[u8]) -> &[crate::Span] {
        // SAFETY: the line is set back to an empty one before `b`'s borrow ends
        self.carry::<false>(unsafe { crate::line_for(b) });
        self.out.0
    }
}

impl crate::CarryRuns for Scan<'_, '_, Runs<'_>> {
    fn next(&mut self, b: &[u8]) -> usize {
        // SAFETY: as above
        self.carry::<true>(unsafe { crate::line_for(b) });
        self.k.end_line(b.len())
    }
}

struct Scan<'b, 'c, K: Sink> {
    b: &'b [u8],
    /// What each open frame is ([`F_BRACE`]…), four bits a level, the innermost lowest; past
    /// sixteen the outer ones are lost. No kind is 0, so no depth is kept.
    frames: u64,
    /// What the next word is ([`W_CMD`]…).
    want: u8,
    /// What the line starts in ([`M_CODE`]…).
    mode: u8,
    /// In a `[ … ]` test: a `]` word closes it.
    test: bool,
    /// Past a `--`: no argument is an option.
    end_options: bool,
    /// The line ends in a `\`, so its statement goes on; kept, as the next line's
    /// [`Scan::was_continued`].
    continued: bool,
    /// The last line ended in a `\`: a line of only a comment goes on with it, as fish's tokenizer
    /// skips a comment after an escaped line's end.
    was_continued: bool,
    /// In an assignment's value before a command: a substitution opened is [`F_SET_SUB`]'s (the
    /// word's own, not kept).
    assigning: bool,
    /// What the statement's `string` has read ([`pattern::S_SUB`]…), 0 for none.
    stage: u8,
    k: K,
    out: &'b mut Out<'c>,
}

/// The byte at `p`, `\n` at the line's end.
#[inline(always)]
fn at(b: &[u8], p: usize) -> u8 {
    b.get(p).copied().unwrap_or(b'\n')
}

/// Where the run of a word's plain bytes from `p` ends.
#[inline(always)]
fn plain_end(b: &[u8], mut p: usize) -> usize {
    while p < b.len() && ACT[usize::from(b[p])] < A_SOFT {
        p += 1;
    }
    p
}

/// Whether a word ends at `e`: the line's end, a delimiter, or a `&` before no word's byte.
#[inline(always)]
fn ends_word(b: &[u8], e: usize) -> bool {
    let c = at(b, e);
    c == b'\n' || ACT[usize::from(c)] >= A_DELIM || c == b'&' && !string_byte(at(b, e + 1))
}

/// Whether `w` is a number as bat's grammar reads one: a sign, digits (`_` among them), a point
/// and more, an exponent; or hexadecimal's `0x`.
fn is_number(w: &[u8]) -> bool {
    let mut i = usize::from(matches!(w.first(), Some(b'+' | b'-')));
    let digits = |i: &mut usize, hex: bool| {
        let s = *i;
        while *i < w.len()
            && (w[*i].is_ascii_digit()
                || w[*i] == b'_' && *i > s
                || hex && w[*i].is_ascii_hexdigit())
        {
            *i += 1;
        }
        *i > s
    };
    let hex = w.get(i) == Some(&b'0') && matches!(w.get(i + 1), Some(b'x' | b'X'));
    if hex {
        i += 2;
        if w.get(i) == Some(&b'_') {
            i += 1;
        }
    }
    let int = digits(&mut i, hex);
    let mut frac = false;
    if w.get(i) == Some(&b'.') {
        i += 1;
        frac = digits(&mut i, hex) || int;
    }
    if !(int || frac) {
        return false;
    }
    if !hex && matches!(w.get(i), Some(b'e' | b'E')) {
        i += 1;
        if !digits(&mut i, false) {
            return false;
        }
    }
    i == w.len()
}

impl<'b, 'c, K: Sink> Scan<'b, 'c, K> {
    #[inline(always)]
    fn new(b: &'b [u8], out: &'b mut Out<'c>, k: K) -> Self {
        Scan {
            b,
            frames: 0,
            want: W_CMD,
            mode: M_CODE,
            test: false,
            end_options: false,
            continued: false,
            was_continued: false,
            assigning: false,
            stage: 0,
            k,
            out,
        }
    }

    /// The scan's fields from `state`: the frames in its first eight levels, the small fields
    /// in [`State::arg`].
    #[inline(always)]
    fn load(&mut self, state: &State) {
        self.frames = state.word();
        let a = state.arg;
        self.want = (a & 7) as u8;
        self.mode = (a >> 3 & 3) as u8;
        self.test = a & 1 << 5 != 0;
        self.end_options = a & 1 << 6 != 0;
        self.continued = a & 1 << 7 != 0;
        self.stage = (a >> 8 & 3) as u8;
    }

    /// The state the scan's last line left: every field as it is, so a block lexes as its lines
    /// do one at a time.
    #[inline(always)]
    fn state(&self) -> State {
        let mut s = State::default();
        s.set_word(self.frames);
        s.arg = u16::from(self.want)
            | u16::from(self.mode) << 3
            | u16::from(self.test) << 5
            | u16::from(self.end_options) << 6
            | u16::from(self.continued) << 7
            | u16::from(self.stage) << 8;
        s
    }

    /// `b`, a block's next line, lexed on this scan, its sink closed; the scan's line an empty
    /// one again after.
    #[inline(always)]
    fn carry<const SHARED: bool>(&mut self, b: &'b [u8]) {
        self.k.start_line();
        self.b = b;
        self.lex_line::<SHARED>();
        self.k.close(self.out);
        self.b = b"";
    }

    /// A write: one call on the run sink.
    #[inline(always)]
    fn put(&mut self, s: usize, e: usize, kind: u16) {
        self.k.merge_call(&mut self.out, s, e, kind);
    }

    /// A write inlined, for the common tokens.
    #[inline(always)]
    fn put_hot(&mut self, s: usize, e: usize, kind: u16) {
        self.k.merge(&mut self.out, s, e, kind);
    }

    /// What opened the innermost frame, 0 for the script.
    #[inline(always)]
    fn top(&self) -> u8 {
        self.frames as u8 & 0xf
    }

    #[inline(always)]
    fn push(&mut self, kind: u8) {
        self.frames = self.frames << FW | u64::from(kind);
    }

    #[inline(always)]
    fn pop(&mut self) {
        self.frames >>= FW;
    }

    /// A statement starts: a command's place, no test, options again.
    #[inline(always)]
    fn statement(&mut self) {
        self.want = W_CMD;
        self.test = false;
        self.end_options = false;
        self.stage = 0;
    }

    /// Whether the innermost frame holds a word's delimiters: a brace expansion, a slice.
    #[inline(always)]
    fn in_word_frame(&self) -> bool {
        matches!(self.top(), F_BRACE | F_INDEX)
    }

    /// The line; its code out of line where `SHARED` ([`Scan::code_shared`]).
    #[inline(always)]
    fn lex_line<const SHARED: bool>(&mut self) {
        self.was_continued = self.continued;
        self.continued = false;
        if SHARED {
            self.code_shared();
        } else {
            self.code();
        }
        // a line's end ends the statement, but in a string, a word's frame or after a `\`
        if self.mode == M_CODE && !self.continued && !self.in_word_frame() {
            self.statement();
        }
    }

    /// The line's code out of line: on the run sink, one copy the line API and blocks share; on
    /// the span sink, which ada doesn't hold, inlined in the line API.
    #[inline(never)]
    fn code_shared(&mut self) {
        self.code();
    }

    /// The line's code.
    #[inline(always)]
    fn code(&mut self) {
        let b = self.b;
        let n = b.len();
        let mut p = 0;
        // what the last line left open: a string, a word's brace expansion or slice
        if self.mode != M_CODE {
            p = self.quoted_rest(0);
        } else if self.in_word_frame() {
            self.want = W_ARG;
            p = self.rest_out(0, 0);
        }
        while p < n {
            let c = b[p];
            let from = p;
            p = match ACT[usize::from(c)] {
                A_SPACE => {
                    let mut e = p + 1;
                    while e < n && ACT[usize::from(b[e])] == A_SPACE {
                        e += 1;
                    }
                    e
                }
                A_SEMI => {
                    self.put_hot(p, p + 1, CONTROL);
                    self.statement();
                    p + 1
                }
                A_HASH => {
                    self.put_hot(p, p + 1, COMMENT_MARK);
                    if n > p + 1 {
                        self.put_hot(p + 1, n, COMMENT);
                    }
                    if self.was_continued && b[..p].iter().all(|&c| ACT[usize::from(c)] == A_SPACE)
                    {
                        // a comment line in a continued statement: it goes on past it
                        self.continued = true;
                    }
                    n
                }
                A_BAR => {
                    let e = p + 1 + usize::from(matches!(at(b, p + 1), b'|' | b'&'));
                    let kind = if at(b, p + 1) == b'|' { CONTROL } else { PIPE };
                    self.put_hot(p, e, kind);
                    self.statement();
                    e
                }
                // what isn't an operator there is a word, the loop's one call of it
                A_AMP if let Some(e) = self.amp(p) => e,
                A_LT | A_GT => self.redirect(p, p),
                A_DIGIT if !SOL && let Some(e) = self.digits(p) => e,
                A_BACKSLASH if p + 1 == n => {
                    // a line's continuation where a token starts: the next word stands where
                    // this one would have (`| \`, `and \`)
                    if !SOL {
                        self.put(p, n, LINE_CONTINUATION);
                    }
                    self.continued = true;
                    n
                }
                A_RPAREN => self.rparen(p),
                A_RBRACE => self.rbrace(p),
                A_LBRACE if !SOL && self.want == W_CMD => {
                    self.put(p, p + 1, BLOCK_BEGIN);
                    self.push(F_BLOCK);
                    self.statement();
                    p + 1
                }
                _ => self.word(p),
            };
            debug_assert!(p > from, "the code loop stood at {from}");
        }
    }

    /// `&` at `p`: `&&`, `&>` (and `&>>`, `&>?`), `&|`, else a job's end; `None` before a word's
    /// byte, whose word it starts.
    #[inline(always)]
    fn amp(&mut self, p: usize) -> Option<usize> {
        let b = self.b;
        Some(match at(b, p + 1) {
            b'&' => {
                self.put(p, p + 2, CONTROL);
                self.statement();
                p + 2
            }
            b'|' => {
                self.put(p, p + 2, PIPE);
                self.statement();
                p + 2
            }
            b'>' => self.redirect(p, p + 1),
            c if string_byte(c) => return None,
            _ => {
                self.put(p, p + 1, CONTROL);
                self.statement();
                p + 1
            }
        })
    }

    /// A word of digits at `p` before a `>` or `<`: a redirection's file descriptor; `None` for a
    /// word.
    #[inline(always)]
    fn digits(&mut self, p: usize) -> Option<usize> {
        let b = self.b;
        let mut e = p + 1;
        while at(b, e).is_ascii_digit() {
            e += 1;
        }
        if matches!(at(b, e), b'>' | b'<') {
            self.put(p, e, FD);
            return Some(self.redirect(p, e));
        }
        None
    }

    /// A redirection or a pipe at `p` whose `>` or `<` is at `q`: `>`, `>>`, `>|`, `>&N`, `>?`,
    /// `<`, `<&N`, `<?`, `&>` (`p` its `&`).
    #[inline(never)]
    fn redirect(&mut self, p: usize, q: usize) -> usize {
        let b = self.b;
        let mut e = q + 1;
        if b[q] == b'>' {
            let append = at(b, e) == b'>';
            e += usize::from(append);
            if at(b, e) == b'|' && b[p] != b'&' {
                // `>|`, `2>|`: a pipe of that descriptor
                self.put(q, e + 1, PIPE);
                self.statement();
                return e + 1;
            }
            // `&>`'s `&` is the operator's; a descriptor before it was written as one
            let s = if b[p] == b'&' { p } else { q };
            self.put(s, e, if append { APPEND } else { WRITE });
        } else {
            self.put(q, e, READ);
        }
        match at(b, e) {
            b'&' if b[p] != b'&' => {
                self.put(e, e + 1, DEREF);
                let s = e + 1;
                let mut f = s;
                while at(b, f).is_ascii_digit() || at(b, f) == b'-' && f == s {
                    f += 1;
                }
                if f > s {
                    self.put(s, f, FD);
                }
                return f;
            }
            b'?' => {
                self.put(e, e + 1, CLOBBER);
                e += 1;
            }
            _ => {}
        }
        if self.want != W_CMD {
            self.want = W_TARGET;
        }
        e
    }

    /// `)` at `p`: a command substitution closed, the word it stood in going on after it (its
    /// string, where it was a `"…"` string's); a stray one is a word's byte.
    #[inline(always)]
    fn rparen(&mut self, p: usize) -> usize {
        // in a brace expansion or a slice, fish's error: they end here
        while self.in_word_frame() {
            self.pop();
        }
        let top = self.top();
        if top < F_SUB {
            // a stray `)`
            return p + 1;
        }
        self.put_hot(p, p + 1, PAREN_END);
        self.pop();
        // what the substitution's statement read of a `string` isn't the outer one's
        self.stage = 0;
        let set = top >= F_SET_SUB;
        self.test = !set && top & 1 != 0;
        self.end_options = !set && top & 2 != 0;
        self.want = W_ARG;
        // a `"…"` string's: `F_DQ_SUB` with its two bits, or an assignment's
        let e = if top & !3 == F_DQ_SUB || top == F_SET_DQ_SUB {
            self.mode = M_DQ;
            self.quoted_rest(p + 1)
        } else if !SOL && at(self.b, p + 1) == b'[' {
            // a slice of the substitution's output, `(cmd)[2..-1]`
            self.put(p + 1, p + 2, BRACKET_BEGIN);
            self.push(F_INDEX);
            self.rest_out(p + 2, 0)
        } else if !ends_word(self.b, p + 1) || self.in_word_frame() {
            self.rest_out(p + 1, 0)
        } else {
            p + 1
        };
        if set && self.want == W_ARG && self.mode == M_CODE {
            // an assignment's value ended: its command stands next
            self.want = W_CMD;
        }
        e
    }

    /// `}` at `p`: a block's end, a brace expansion's in a word, else a stray one.
    #[inline(always)]
    fn rbrace(&mut self, p: usize) -> usize {
        match self.top() {
            F_BLOCK => {
                self.put(p, p + 1, BLOCK_END);
                self.pop();
                self.want = W_ARG;
                p + 1
            }
            F_BRACE => self.rest_out(p, 0),
            _ => p + 1,
        }
    }

    /// What `b[s..e]` is at a command's place, 0 for a word of none.
    #[inline(always)]
    fn keyword(&self, s: usize, e: usize) -> u32 {
        WORDS.value(&self.b[s..e], &INFO)
    }

    /// A word at `p`, by what stands there.
    #[inline(always)]
    fn word(&mut self, p: usize) -> usize {
        let b = self.b;
        let want = self.want;
        self.want = W_ARG;
        let role = match want {
            W_CMD => {
                let e = plain_end(b, p);
                if e > p && ends_word(b, e) {
                    let w = self.keyword(p, e);
                    if w != 0
                        && w & ONLY_IN == 0
                        && (SOL || w & PEEK == 0 || !self.as_command(w, e))
                    {
                        self.put_hot(p, e, (w & 0xff) as u16);
                        self.want = (w >> NEXT & 7) as u8;
                        if !SOL && w & (TEST | PATTERNS | STRING) != 0 {
                            self.test = w & TEST != 0;
                            self.end_options = w & PATTERNS != 0;
                            if w & STRING != 0 {
                                self.stage = S_SUB;
                            }
                        }
                        return e;
                    }
                }
                if !SOL {
                    let q = name_run(b, p);
                    if q > p && at(b, q) == b'=' {
                        // `NAME=value` before a command
                        self.put(p, q, ASSIGNED);
                        self.put(q, q + 1, ASSIGN);
                        self.assigning = true;
                        let e = self.rest_out(q + 1, 0);
                        if self.assigning {
                            // no substitution: the command still stands next
                            self.assigning = false;
                            if self.mode == M_CODE {
                                self.want = W_CMD;
                            }
                        }
                        return e;
                    }
                }
                COMMAND
            }
            W_ARG
                if !SOL
                    && self.stage != 0
                    && let Some(e) = self.string_arg(p) =>
            {
                return e;
            }
            W_ARG => match b[p] {
                b'-' if !self.end_options => {
                    if SOL {
                        OPTION
                    } else {
                        return self.option(p);
                    }
                }
                b']' if !SOL && self.test && ends_word(b, p + 1) => {
                    self.put(p, p + 1, TEST_END);
                    self.test = false;
                    return p + 1;
                }
                b'0'..=b'9' | b'+' | b'-' | b'.' if !SOL => {
                    let e = plain_end(b, p);
                    if ends_word(b, e) && is_number(&b[p..e]) {
                        self.put_hot(p, e, NUMBER);
                        return e;
                    }
                    0
                }
                _ => 0,
            },
            W_FUNCTION if !SOL => FUNCTION_NAME,
            W_FOR => {
                self.want = W_IN;
                0
            }
            W_IN => {
                let e = plain_end(b, p);
                if !SOL && &b[p..e] == b"in" && ends_word(b, e) {
                    // the loop's values: no options, as bat reads them
                    self.put(p, e, KEYWORD);
                    self.end_options = true;
                    return e;
                }
                0
            }
            _ => 0,
        };
        // a home directory's `~`, then the word: one inlined call of its reader
        let tilde = !SOL && b[p] == b'~';
        if tilde {
            self.put(p, p + 1, TILDE);
        }
        self.rest(p + usize::from(tilde), role)
    }

    /// Whether a keyword of flags `w` ending at `e` is a command of its name by the word after it
    /// ([`HELP`], [`DASH`], [`NAKED`]): `command -v`, `begin --help`, `while ;`.
    #[inline(never)]
    fn as_command(&self, w: u32, mut e: usize) -> bool {
        let b = self.b;
        while matches!(at(b, e), b' ' | b'\t') {
            e += 1;
        }
        match at(b, e) {
            // a statement's end, the line's, a substitution's, a comment's
            b'\n' | b';' | b')' | b'#' => w & NAKED != 0,
            b'-' if w & DASH != 0 => true,
            b'-' if w & HELP != 0 => {
                let f = plain_end(b, e);
                ends_word(b, f) && matches!(&b[e..f], b"-h" | b"--help")
            }
            _ => false,
        }
    }

    /// An option at `p` (its `-`): `-x`, `--name`, `--name=value`, or `--`, after which no
    /// argument is one.
    #[inline(never)]
    fn option(&mut self, p: usize) -> usize {
        let b = self.b;
        if at(b, p + 1) == b'-' {
            if ends_word(b, p + 2) {
                self.put(p, p + 2, OPTIONS_END);
                self.end_options = true;
                return p + 2;
            }
            self.put(p, p + 2, LONG_MARK);
            let e = plain_end(b, p + 2);
            if let Some(i) = b[p + 2..e].iter().position(|&c| c == b'=') {
                // the value is an argument's: plain, or a number
                let q = p + 2 + i;
                self.put(p + 2, q, OPTION);
                self.put(q, q + 1, LONG_SEPARATOR);
                if e > q + 1 && ends_word(b, e) && is_number(&b[q + 1..e]) {
                    self.put(q + 1, e, NUMBER);
                    return e;
                }
                return self.rest_out(q + 1, 0);
            }
            return self.rest_out(p + 2, OPTION);
        }
        if ends_word(b, p + 1) {
            // a lone `-`, stdin's name
            return p + 1;
        }
        self.put(p, p + 1, SHORT_MARK);
        self.rest_out(p + 1, OPTION)
    }

    /// [`Scan::rest`] out of line, for every caller but [`Scan::word`]'s one: one copy of the
    /// word's reader beside the hot path's (each inlined call was 8 KB).
    #[inline(never)]
    fn rest_out(&mut self, p: usize, role: u16) -> usize {
        self.rest(p, role)
    }

    /// A word's rest from `p`, its plain bytes `role`'s (0: none): quotes, variables, escapes,
    /// substitutions, brace expansions and slices, to where the word ends. Inlined only in
    /// [`Scan::word`]; other callers take [`Scan::rest_out`].
    #[inline(always)]
    fn rest(&mut self, mut p: usize, role: u16) -> usize {
        let b = self.b;
        let n = b.len();
        loop {
            let s = p;
            while p < n && ACT[usize::from(b[p])] < A_SOFT {
                p += 1;
            }
            if p > s {
                if !SOL && self.top() == F_INDEX {
                    self.slice_text(s, p);
                } else if role != 0 {
                    self.put_hot(s, p, role);
                }
            }
            if p >= n {
                return n;
            }
            let c = b[p];
            p = match ACT[usize::from(c)] {
                A_SQUOTE => self.single(p),
                A_DQUOTE => self.double(p),
                A_DOLLAR => self.dollar(p),
                A_BACKSLASH => self.escape(p, role),
                A_LPAREN => {
                    self.put_hot(p, p + 1, PAREN_BEGIN);
                    self.sub(F_SUB);
                    return p + 1;
                }
                A_LBRACE if at(b, p + 1) == b'}' => {
                    // `{}` is itself, as `find -exec`'s
                    if role != 0 {
                        self.put(p, p + 2, role);
                    }
                    p + 2
                }
                A_LBRACE => {
                    self.put(p, p + 1, BRACE_BEGIN);
                    self.push(F_BRACE);
                    p + 1
                }
                A_RBRACE => match self.top() {
                    F_BRACE => {
                        self.put(p, p + 1, BRACE_END);
                        self.pop();
                        p + 1
                    }
                    F_INDEX => p + 1,
                    _ => return p,
                },
                A_COMMA => {
                    if self.top() == F_BRACE {
                        self.put(p, p + 1, BRACE_SEPARATOR);
                    } else if role != 0 {
                        self.put(p, p + 1, role);
                    }
                    p + 1
                }
                A_RBRACKET => {
                    if self.top() == F_INDEX {
                        self.put(p, p + 1, BRACKET_END);
                        if at(b, p + 1) == b'[' {
                            // a slice of the slice, `$x[1][2]`
                            self.put(p + 1, p + 2, BRACKET_BEGIN);
                            p + 2
                        } else {
                            self.pop();
                            p + 1
                        }
                    } else {
                        if role != 0 {
                            self.put(p, p + 1, role);
                        }
                        p + 1
                    }
                }
                A_STAR => {
                    let e = p + 1 + usize::from(at(b, p + 1) == b'*');
                    if !SOL {
                        self.put(p, e, if e > p + 1 { DOUBLE_STAR } else { STAR });
                    } else if role != 0 {
                        self.put(p, e, role);
                    }
                    e
                }
                A_RPAREN => return p,
                A_AMP if string_byte(at(b, p + 1)) || self.in_word_frame() => {
                    if role != 0 {
                        self.put(p, p + 1, role);
                    }
                    p + 1
                }
                _ if self.in_word_frame() => p + 1,
                _ => return p,
            };
            if self.mode != M_CODE || self.want == W_CMD {
                // a string open at the line's end, or a substitution opened (`$(`, or in a
                // string): its statement is the code loop's
                return p;
            }
        }
    }

    /// A command substitution opened, of `kind` ([`F_SUB`], [`F_DQ_SUB`]): what the statement it
    /// interrupts keeps rides in the frame.
    #[inline(always)]
    fn sub(&mut self, kind: u8) {
        if self.assigning {
            self.assigning = false;
            self.push(if kind == F_SUB {
                F_SET_SUB
            } else {
                F_SET_DQ_SUB
            });
        } else {
            self.push(kind | u8::from(self.test) | u8::from(self.end_options) << 1);
        }
        self.statement();
    }

    /// A slice's text `b[s..e]`: its numbers and `..` ranges, in a `"…"` string its variables.
    #[inline(never)]
    fn slice_text(&mut self, s: usize, e: usize) {
        let b = self.b;
        let mut p = s;
        while p < e {
            let c = b[p];
            if c == b'$' {
                let mut q = p + 1;
                while q < e && b[q] == b'$' {
                    q += 1;
                }
                let f = name_run(&b[..e], q);
                if f > q {
                    self.put(p, q, VAR_MARK);
                    self.put(q, f, VAR);
                }
                p = f.max(p + 1);
            } else if c.is_ascii_digit() || c == b'-' && p + 1 < e && b[p + 1].is_ascii_digit() {
                let mut q = p + 1;
                while q < e && b[q].is_ascii_digit() {
                    q += 1;
                }
                self.put(p, q, NUMBER);
                p = q;
            } else if c == b'.' && p + 1 < e && b[p + 1] == b'.' {
                self.put(p, p + 2, RANGE);
                p += 2;
            } else {
                p += 1;
            }
        }
    }

    /// `$` at `p`: a variable (`$name`, `$$name`, its slice opened), a substitution's `$(`, else a
    /// `$` of nothing.
    #[inline(always)]
    fn dollar(&mut self, p: usize) -> usize {
        let b = self.b;
        let mut q = p + 1;
        while at(b, q) == b'$' {
            q += 1;
        }
        let e = name_run(b, q);
        if e > q {
            self.put_hot(p, q, VAR_MARK);
            self.put_hot(q, e, VAR);
            if !SOL && at(b, e) == b'[' {
                self.put(e, e + 1, BRACKET_BEGIN);
                self.push(F_INDEX);
                return e + 1;
            }
            return e;
        }
        if q == p + 1 && at(b, q) == b'(' {
            self.put(p, p + 1, SUB_MARK);
            self.put(q, q + 1, PAREN_BEGIN);
            self.sub(F_SUB);
            return q + 1;
        }
        // of a run that names nothing, only its last `$` can open a `$(`: read again from each,
        // the run was quadratic (X-237)
        (q - 1).max(p + 1)
    }

    /// `\` at `p` outside quotes: an escape (`\x41`, `\u00e9`, `\n`, `\ `…), or at the line's end
    /// the statement going on on the next.
    #[inline(never)]
    fn escape(&mut self, p: usize, role: u16) -> usize {
        let b = self.b;
        let n = b.len();
        if p + 1 >= n {
            if !SOL {
                self.put(p, n, LINE_CONTINUATION);
            }
            self.continued = true;
            return n;
        }
        let c = b[p + 1];
        let hex = |from: usize, max: usize| {
            let mut e = from;
            while e < n && e - from < max && b[e].is_ascii_hexdigit() {
                e += 1;
            }
            e
        };
        let e = match c {
            b'x' | b'X' => hex(p + 2, 2).max(p + 2),
            b'u' => hex(p + 2, 4).max(p + 2),
            b'U' => hex(p + 2, 8).max(p + 2),
            // a control character's: the character after `c`, which may be past ASCII
            b'c' if p + 2 < n => p + 2 + char_len(b[p + 2]).min(n - p - 2),
            b'0'..=b'7' => {
                let mut e = p + 2;
                while e < n && e - p < 4 && matches!(b[e], b'0'..=b'7') {
                    e += 1;
                }
                e
            }
            _ => p + 1 + char_len(c).min(n - p - 1),
        };
        if !SOL {
            self.put(p, e, ESCAPE);
        } else if role != 0 {
            self.put(p, e, role);
        }
        e
    }

    /// A `'…'` string at `p` (its quote).
    #[inline(always)]
    fn single(&mut self, p: usize) -> usize {
        self.put_hot(p, p + 1, SQ_BEGIN);
        self.mode = M_SQ;
        self.single_rest(p + 1)
    }

    /// A `'…'` string's text from `p`, to its quote or the line's end: `\'` and `\\` its escapes.
    #[inline(always)]
    fn single_rest(&mut self, mut p: usize) -> usize {
        let b = self.b;
        let n = b.len();
        loop {
            let e = find_in(b, p, n, *b"'\\");
            if e > p {
                self.put_hot(p, e, SQ);
            }
            if e >= n {
                return n;
            }
            if b[e] == b'\'' {
                self.put_hot(e, e + 1, SQ_END);
                self.mode = M_CODE;
                return e + 1;
            }
            // `\`
            match at(b, e + 1) {
                b'\'' | b'\\' if !SOL => {
                    self.put(e, e + 2, SQ_ESCAPE);
                    p = e + 2;
                }
                b'\n' => {
                    self.put(e, n, SQ);
                    return n;
                }
                c => {
                    let q = e + 1 + char_len(c).min(n - e - 1);
                    self.put(e, q, SQ);
                    p = q;
                }
            }
        }
    }

    /// A `"…"` string at `p` (its quote).
    #[inline(always)]
    fn double(&mut self, p: usize) -> usize {
        self.put_hot(p, p + 1, DQ_BEGIN);
        self.mode = M_DQ;
        self.double_rest(p + 1)
    }

    /// A `"…"` string's text from `p`, to its quote, a `$(` or the line's end: `$name` its
    /// variables, `\"`, `\$`, `\\` and a `\` at the line's end its escapes.
    #[inline(always)]
    fn double_rest(&mut self, mut p: usize) -> usize {
        let b = self.b;
        let n = b.len();
        loop {
            let e = find_in(b, p, n, *b"\"\\$");
            if e > p {
                self.put_hot(p, e, DQ);
            }
            if e >= n {
                return n;
            }
            match b[e] {
                b'"' => {
                    self.put_hot(e, e + 1, DQ_END);
                    self.mode = M_CODE;
                    return e + 1;
                }
                b'\\' => match at(b, e + 1) {
                    b'"' | b'$' | b'\\' if !SOL => {
                        self.put(e, e + 2, DQ_ESCAPE);
                        p = e + 2;
                    }
                    b'\n' => {
                        self.put(e, n, if SOL { DQ } else { DQ_ESCAPE });
                        return n;
                    }
                    c => {
                        let q = e + 1 + char_len(c).min(n - e - 1);
                        self.put(e, q, DQ);
                        p = q;
                    }
                },
                _ => {
                    // `$`
                    let q = e + 1;
                    let f = name_run(b, q);
                    if f > q {
                        self.put_hot(e, q, VAR_MARK);
                        self.put_hot(q, f, VAR);
                        p = if SOL { f } else { self.double_slice(f) };
                    } else if at(b, q) == b'(' {
                        self.put(e, q, SUB_MARK);
                        self.put(q, q + 1, PAREN_BEGIN);
                        self.mode = M_CODE;
                        self.sub(F_DQ_SUB);
                        return q + 1;
                    } else if at(b, q) == b'$' {
                        // `$$name`
                        let mut r = q;
                        while at(b, r) == b'$' {
                            r += 1;
                        }
                        let f = name_run(b, r);
                        if f > r {
                            self.put(e, r, VAR_MARK);
                            self.put(r, f, VAR);
                            p = if SOL { f } else { self.double_slice(f) };
                        } else {
                            self.put(e, r, DQ);
                            p = r;
                        }
                    } else {
                        self.put(e, q, DQ);
                        p = q;
                    }
                }
            }
        }
    }

    /// A variable's slice in a `"…"` string at `p`, if a `[` stands there and its `]` on the line
    /// with no quote or `(` before it: its numbers, ranges and variables; where it reads no slice,
    /// `p`.
    #[inline(never)]
    fn double_slice(&mut self, mut p: usize) -> usize {
        let b = self.b;
        // `[…]`, then a slice of the slice
        while at(b, p) == b'[' {
            let e = find_in(b, p + 1, b.len(), *b"]\"(");
            if at(b, e) != b']' {
                return p;
            }
            self.put(p, p + 1, BRACKET_BEGIN);
            self.slice_text(p + 1, e);
            self.put(e, e + 1, BRACKET_END);
            p = e + 1;
        }
        p
    }

    /// A string's rest at a line's start, or after a `"…"` string's substitution closed: the string
    /// to its quote, then the word it stands in.
    #[inline(never)]
    fn quoted_rest(&mut self, p: usize) -> usize {
        let e = if self.mode == M_SQ {
            self.single_rest(p)
        } else {
            self.double_rest(p)
        };
        if self.mode != M_CODE
            || self.want == W_CMD
            || ends_word(self.b, e) && !self.in_word_frame()
        {
            return e;
        }
        self.want = W_ARG;
        self.rest_out(e, 0)
    }
}
