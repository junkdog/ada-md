//! AWK (`.awk`, `#!…awk -f`), one scanner of ada's own (X-243), from a floor probe (the same file
//! built with `ADA_PARSE_X243_SOL`): one loop over a line's bytes, a byte's action one load from a
//! table ([`ACT`]), a name read once and looked up once ([`WORDS`]), what the last token leaves in
//! a byte ([`Scan::prev`]), and no frames: no color needs one.
//!
//! The reading is gawk's tokenizer's (`awkgram.y`'s `yylex`, with what POSIX and the one true awk
//! share), not bat's grammar. **A `/` is a division after a value and opens a regex anywhere
//! else**; a value is a name, a number, a string, a regex, `)` or `]`, and `++` and `--` leave what
//! stood before them. A line's end ends that, but after a `\`. A regex ends at the first `/` outside
//! a bracket expression; a string and a regex go on past a line's end only over a `\`. A `#` opens
//! a comment wherever a token could start. A name right before a `(` is a call, a builtin one
//! wherever its `(` stands. Regexes are read on [`crate::regex`] in awk's dialect: a `/…/`, and
//! the string after `~` and `!~` or first in `sub`, `gsub` and `gensub`; the format of `printf` and
//! `sprintf` has its conversions.
//!
//! Between lines a program is seven bits ([`STATE`]), so that a shell can carry the one in its
//! quotes in a level of its stack.

#[cfg(test)]
mod tests;

use crate::emit::{Rules, Run, Runs, Sink, Spans};
use crate::prim::{WORD, char_len, find_in, name_run, stops};
use crate::regex;
use crate::words::{Words, text_len};
use crate::{Out, State};

/// The floor probe (X-243's `sol`): words, calls, variables, fields, strings and regexes whole,
/// integers, operators, comments; no escape, conversion, regex's inside, fraction, function's
/// header or `@`.
const SOL: bool = option_env!("ADA_PARSE_X243_SOL").is_some();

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
    (@ids $n:expr;) => {
        const LEAF_COUNT: u16 = $n;
    };
}

leaves! {
    COMMENT = "comment.line.number-sign.awk",
    COMMENT_MARK = "comment.line.number-sign.awk punctuation.definition.comment.awk",
    // `BEGIN`, `END`, `BEGINFILE`, `ENDFILE`
    PATTERN = "constant.language.awk",
    CONTROL = "keyword.control.awk",
    // `print`, `printf`, `getline`, `delete`
    COMMAND = "keyword.other.command.awk",
    // `@include`, `@load`, `@namespace`
    DIRECTIVE = "keyword.control.import.awk",
    FUNCTION_KW = "storage.type.function.awk",
    // a function's name where it's defined; ada's `o` lists it, and no call
    FUNCTION = "entity.name.function.definition.awk",
    CALL = "entity.name.function.awk",
    BUILTIN = "support.function.awk",
    PARAMETER = "variable.parameter.function.awk",
    VAR = "variable.other.readwrite.awk",
    // awk's own variables, and a field (`$1`)
    LANG_VAR = "variable.language.awk",
    FIELD_MARK = "variable.language.awk punctuation.definition.variable.awk",
    NUMBER = "constant.numeric.awk",
    ARITHMETIC = "keyword.operator.arithmetic.awk",
    ASSIGN = "keyword.operator.assignment.awk",
    COMPARISON = "keyword.operator.comparison.awk",
    LOGICAL = "keyword.operator.logical.awk",
    TERNARY = "keyword.operator.ternary.awk",
    // `>>`, `|`, `|&`; a `>` is a comparison's, as its color is the same
    REDIRECT = "keyword.operator.redirection.awk",
    // an indirect call's `@`, a strongly typed regex's
    INDIRECT = "keyword.operator.indirect.awk",
    // `_"…"`'s, a string to be translated
    TRANSLATED = "storage.type.string.awk",
    SEPARATOR = "punctuation.separator.parameters.awk",
    TERMINATOR = "punctuation.terminator.statement.awk",
    GROUP_BEGIN = "punctuation.section.group.begin.awk",
    GROUP_END = "punctuation.section.group.end.awk",
    BLOCK_BEGIN = "punctuation.section.block.begin.awk",
    BLOCK_END = "punctuation.section.block.end.awk",
    INDEX_BEGIN = "punctuation.section.brackets.begin.awk",
    INDEX_END = "punctuation.section.brackets.end.awk",
    CONTINUATION = "punctuation.separator.continuation.line.awk",
    DQ = "string.quoted.double.awk",
    DQ_BEGIN = "string.quoted.double.awk punctuation.definition.string.begin.awk",
    DQ_END = "string.quoted.double.awk punctuation.definition.string.end.awk",
    ESCAPE = "string.quoted.double.awk constant.character.escape.awk",
    // `printf`'s `%-10s`
    CONVERSION = "string.quoted.double.awk constant.other.placeholder.awk",
    DQ_CONTINUATION = "string.quoted.double.awk punctuation.separator.continuation.line.awk",
    RE = "string.regexp.awk",
    RE_BEGIN = "string.regexp.awk punctuation.definition.string.begin.awk",
    RE_END = "string.regexp.awk punctuation.definition.string.end.awk",
    RE_CONTINUATION = "string.regexp.awk punctuation.separator.continuation.line.awk",
}

/// A regex's kinds in a `/…/`, then in a `"…"` string.
const RE_BASE: u16 = 64;
const RE_STR_BASE: u16 = RE_BASE + regex::KINDS as u16;
const _: () = assert!(LEAF_COUNT <= RE_BASE);

/// How many kinds AWK has: a host's room for them.
#[allow(dead_code)]
pub(crate) const KINDS_END: u16 = RE_STR_BASE + regex::KINDS as u16;

/// The scopes under the language's base a kind carries, outermost first.
pub fn scopes(kind: u16) -> Vec<&'static str> {
    if kind >= RE_BASE {
        let (text, base) = if kind >= RE_STR_BASE {
            ("string.quoted.double.awk", RE_STR_BASE)
        } else {
            ("string.regexp.awk", RE_BASE)
        };
        let mut v = vec![text];
        v.extend(regex::scopes(kind - base));
        return v;
    }
    LEAVES.get(usize::from(kind)).map_or_else(Vec::new, |l| {
        l.split(' ').filter(|s| !s.is_empty()).collect()
    })
}

// A byte's action ([`ACT`]).
/// Nothing awk knows outside a string: plain.
const A_OTHER: u8 = 0;
const A_BLANK: u8 = 1;
const A_NAME: u8 = 2;
const A_DIGIT: u8 = 3;
const A_DOT: u8 = 4;
const A_QUOTE: u8 = 5;
const A_SLASH: u8 = 6;
const A_DOLLAR: u8 = 7;
const A_LPAREN: u8 = 8;
const A_RPAREN: u8 = 9;
const A_LBRACK: u8 = 10;
const A_RBRACK: u8 = 11;
const A_LBRACE: u8 = 12;
const A_RBRACE: u8 = 13;
const A_COMMA: u8 = 14;
const A_SEMI: u8 = 15;
const A_OP: u8 = 16;
const A_HASH: u8 = 17;
const A_BACKSLASH: u8 = 18;
const A_AT: u8 = 19;

static ACT: [u8; 256] = {
    let mut t = [A_OTHER; 256];
    let mut c = 0;
    while c < 128 {
        let b = c as u8;
        t[c] = match b {
            b' ' | b'\t' | b'\r' | 0x0b | 0x0c => A_BLANK,
            b'a'..=b'z' | b'A'..=b'Z' | b'_' => A_NAME,
            b'0'..=b'9' => A_DIGIT,
            b'.' => A_DOT,
            b'"' => A_QUOTE,
            b'/' => A_SLASH,
            b'$' => A_DOLLAR,
            b'(' => A_LPAREN,
            b')' => A_RPAREN,
            b'[' => A_LBRACK,
            b']' => A_RBRACK,
            b'{' => A_LBRACE,
            b'}' => A_RBRACE,
            b',' => A_COMMA,
            b';' => A_SEMI,
            b'=' | b'+' | b'-' | b'*' | b'%' | b'^' | b'!' | b'<' | b'>' | b'~' | b'&' | b'|'
            | b'?' | b':' => A_OP,
            b'#' => A_HASH,
            b'\\' => A_BACKSLASH,
            b'@' => A_AT,
            _ => A_OTHER,
        };
        c += 1;
    }
    t
};

// What the last token leaves ([`Scan::prev`]), two bits.
/// An operand is next: a `/` opens a regex.
const P_OPERAND: u8 = 0;
/// As [`P_OPERAND`], and a string there is a regex: after `~`, `!~`, `sub`'s, `gsub`'s and
/// `gensub`'s `(`.
const P_REGEX: u8 = 1;
/// As [`P_OPERAND`], and a string there is a format: after `printf`, `sprintf`'s `(`.
const P_FORMAT: u8 = 2;
/// A value: a `/` divides it.
const P_VALUE: u8 = 3;

// What a line starts in ([`Scan::mode`]), two bits.
const M_CODE: u8 = 0;
const M_STRING: u8 = 1;
/// A `printf` format.
const M_FORMAT: u8 = 2;
const M_REGEX: u8 = 3;

// The state's bits: the mode, then in code `prev` and whether a function's parameters are open,
// in a regex its own state's.
const MODE: u8 = 3;
const PREV_AT: u32 = 2;
const PARAMS: u8 = 1 << 4;
const RE_AT: u32 = 2;
/// A regex's groups open and its bracket expression: awk's dialect has no more.
const RE_STATE: u8 = regex::DEPTH | regex::SET;
/// The bits a program's state between lines takes: a host's level has the top one free.
pub(crate) const STATE: u8 = 0x7f;
const _: () = assert!(RE_STATE << RE_AT | MODE == STATE);

// What a word is ([`WORDS`], [`INFO`]): its leaf in the low byte, `prev` after it in the next,
// then where it is one.
const NEXT: u32 = 8;
/// A builtin function: only before a `(`, blanks allowed (gawk's are names elsewhere).
const IF_CALL: u32 = 1 << 16;
/// `function`, `func`: a header follows.
const IS_FUNCTION: u32 = 1 << 17;
/// `case`: only before a constant.
const IF_CONSTANT: u32 = 1 << 18;
/// `default`: only before a `:`.
const IF_COLON: u32 = 1 << 19;
const CONDITIONS: u32 = IF_CALL | IS_FUNCTION | IF_CONSTANT | IF_COLON;

const fn word(leaf: u16, next: u8, at: u32) -> u32 {
    leaf as u32 | (next as u32) << NEXT | at
}

/// The words with a reading: gawk's `tokentab`, and the variables awk and gawk set or read.
#[rustfmt::skip]
const WORD_LIST: &[(&[u8], u32)] = &[
    (b"BEGIN", word(PATTERN, P_OPERAND, 0)),
    (b"END", word(PATTERN, P_OPERAND, 0)),
    (b"BEGINFILE", word(PATTERN, P_OPERAND, 0)),
    (b"ENDFILE", word(PATTERN, P_OPERAND, 0)),
    (b"function", word(FUNCTION_KW, P_OPERAND, IS_FUNCTION)),
    (b"func", word(FUNCTION_KW, P_OPERAND, IS_FUNCTION)),
    (b"break", word(CONTROL, P_OPERAND, 0)),
    (b"continue", word(CONTROL, P_OPERAND, 0)),
    (b"do", word(CONTROL, P_OPERAND, 0)),
    (b"else", word(CONTROL, P_OPERAND, 0)),
    (b"exit", word(CONTROL, P_OPERAND, 0)),
    (b"for", word(CONTROL, P_OPERAND, 0)),
    (b"if", word(CONTROL, P_OPERAND, 0)),
    (b"next", word(CONTROL, P_OPERAND, 0)),
    (b"nextfile", word(CONTROL, P_OPERAND, 0)),
    (b"return", word(CONTROL, P_OPERAND, 0)),
    (b"while", word(CONTROL, P_OPERAND, 0)),
    (b"switch", word(CONTROL, P_OPERAND, IF_CALL)),
    (b"case", word(CONTROL, P_OPERAND, IF_CONSTANT)),
    (b"default", word(CONTROL, P_OPERAND, IF_COLON)),
    (b"in", word(COMPARISON, P_OPERAND, 0)),
    (b"print", word(COMMAND, P_OPERAND, 0)),
    (b"printf", word(COMMAND, P_FORMAT, 0)),
    (b"getline", word(COMMAND, P_OPERAND, 0)),
    (b"delete", word(COMMAND, P_OPERAND, 0)),
    // `length` alone is `length($0)`
    (b"length", word(BUILTIN, P_VALUE, 0)),
    (b"sub", word(BUILTIN, P_REGEX, IF_CALL)),
    (b"gsub", word(BUILTIN, P_REGEX, IF_CALL)),
    (b"gensub", word(BUILTIN, P_REGEX, IF_CALL)),
    (b"sprintf", word(BUILTIN, P_FORMAT, IF_CALL)),
    (b"atan2", word(BUILTIN, P_OPERAND, IF_CALL)),
    (b"close", word(BUILTIN, P_OPERAND, IF_CALL)),
    (b"cos", word(BUILTIN, P_OPERAND, IF_CALL)),
    (b"exp", word(BUILTIN, P_OPERAND, IF_CALL)),
    (b"fflush", word(BUILTIN, P_OPERAND, IF_CALL)),
    (b"index", word(BUILTIN, P_OPERAND, IF_CALL)),
    (b"int", word(BUILTIN, P_OPERAND, IF_CALL)),
    (b"log", word(BUILTIN, P_OPERAND, IF_CALL)),
    (b"match", word(BUILTIN, P_OPERAND, IF_CALL)),
    (b"rand", word(BUILTIN, P_OPERAND, IF_CALL)),
    (b"sin", word(BUILTIN, P_OPERAND, IF_CALL)),
    (b"split", word(BUILTIN, P_OPERAND, IF_CALL)),
    (b"sqrt", word(BUILTIN, P_OPERAND, IF_CALL)),
    (b"srand", word(BUILTIN, P_OPERAND, IF_CALL)),
    (b"substr", word(BUILTIN, P_OPERAND, IF_CALL)),
    (b"system", word(BUILTIN, P_OPERAND, IF_CALL)),
    (b"tolower", word(BUILTIN, P_OPERAND, IF_CALL)),
    (b"toupper", word(BUILTIN, P_OPERAND, IF_CALL)),
    (b"and", word(BUILTIN, P_OPERAND, IF_CALL)),
    (b"asort", word(BUILTIN, P_OPERAND, IF_CALL)),
    (b"asorti", word(BUILTIN, P_OPERAND, IF_CALL)),
    (b"bindtextdomain", word(BUILTIN, P_OPERAND, IF_CALL)),
    (b"compl", word(BUILTIN, P_OPERAND, IF_CALL)),
    (b"dcgettext", word(BUILTIN, P_OPERAND, IF_CALL)),
    (b"dcngettext", word(BUILTIN, P_OPERAND, IF_CALL)),
    (b"intdiv0", word(BUILTIN, P_OPERAND, IF_CALL)),
    (b"isarray", word(BUILTIN, P_OPERAND, IF_CALL)),
    (b"lshift", word(BUILTIN, P_OPERAND, IF_CALL)),
    (b"mkbool", word(BUILTIN, P_OPERAND, IF_CALL)),
    (b"mktime", word(BUILTIN, P_OPERAND, IF_CALL)),
    (b"or", word(BUILTIN, P_OPERAND, IF_CALL)),
    (b"patsplit", word(BUILTIN, P_OPERAND, IF_CALL)),
    (b"rshift", word(BUILTIN, P_OPERAND, IF_CALL)),
    (b"strftime", word(BUILTIN, P_OPERAND, IF_CALL)),
    (b"strtonum", word(BUILTIN, P_OPERAND, IF_CALL)),
    (b"systime", word(BUILTIN, P_OPERAND, IF_CALL)),
    (b"typeof", word(BUILTIN, P_OPERAND, IF_CALL)),
    (b"xor", word(BUILTIN, P_OPERAND, IF_CALL)),
    (b"ARGC", word(LANG_VAR, P_VALUE, 0)),
    (b"ARGIND", word(LANG_VAR, P_VALUE, 0)),
    (b"ARGV", word(LANG_VAR, P_VALUE, 0)),
    (b"BINMODE", word(LANG_VAR, P_VALUE, 0)),
    (b"CONVFMT", word(LANG_VAR, P_VALUE, 0)),
    (b"ENVIRON", word(LANG_VAR, P_VALUE, 0)),
    (b"ERRNO", word(LANG_VAR, P_VALUE, 0)),
    (b"FIELDWIDTHS", word(LANG_VAR, P_VALUE, 0)),
    (b"FILENAME", word(LANG_VAR, P_VALUE, 0)),
    (b"FNR", word(LANG_VAR, P_VALUE, 0)),
    (b"FPAT", word(LANG_VAR, P_VALUE, 0)),
    (b"FS", word(LANG_VAR, P_VALUE, 0)),
    (b"FUNCTAB", word(LANG_VAR, P_VALUE, 0)),
    (b"IGNORECASE", word(LANG_VAR, P_VALUE, 0)),
    (b"LINT", word(LANG_VAR, P_VALUE, 0)),
    (b"NF", word(LANG_VAR, P_VALUE, 0)),
    (b"NR", word(LANG_VAR, P_VALUE, 0)),
    (b"OFMT", word(LANG_VAR, P_VALUE, 0)),
    (b"OFS", word(LANG_VAR, P_VALUE, 0)),
    (b"ORS", word(LANG_VAR, P_VALUE, 0)),
    (b"PREC", word(LANG_VAR, P_VALUE, 0)),
    (b"PROCINFO", word(LANG_VAR, P_VALUE, 0)),
    (b"RLENGTH", word(LANG_VAR, P_VALUE, 0)),
    (b"ROUNDMODE", word(LANG_VAR, P_VALUE, 0)),
    (b"RS", word(LANG_VAR, P_VALUE, 0)),
    (b"RSTART", word(LANG_VAR, P_VALUE, 0)),
    (b"RT", word(LANG_VAR, P_VALUE, 0)),
    (b"SUBSEP", word(LANG_VAR, P_VALUE, 0)),
    (b"SYMTAB", word(LANG_VAR, P_VALUE, 0)),
    (b"TEXTDOMAIN", word(LANG_VAR, P_VALUE, 0)),
];

/// The longest of [`WORD_LIST`]'s.
const LONGEST: usize = 14;
const N: usize = WORD_LIST.len();
const WORD_TEXT: [&[u8]; N] = {
    let mut t: [&[u8]; N] = [b""; N];
    let mut i = 0;
    while i < N {
        t[i] = WORD_LIST[i].0;
        assert!(t[i].len() >= 2 && t[i].len() <= LONGEST);
        i += 1;
    }
    t
};
static WORDS: Words<256, N, { text_len(&WORD_TEXT) }> = Words::new(&WORD_TEXT);
/// What a word is by its id; a name's for none.
static INFO: [u32; N + 1] = {
    let mut t = [0; N + 1];
    let mut i = 0;
    while i < N {
        t[i + 1] = WORD_LIST[i].1;
        i += 1;
    }
    t
};

/// The byte at `p`, `\n` at the line's end.
#[inline(always)]
fn at(b: &[u8], p: usize) -> u8 {
    b.get(p).copied().unwrap_or(b'\n')
}

/// The first byte from `p` that isn't a blank, and where: `\n` at the line's end.
#[inline(always)]
fn after_blanks(b: &[u8], mut p: usize) -> (usize, u8) {
    while p < b.len() && ACT[usize::from(b[p])] == A_BLANK {
        p += 1;
    }
    (p, at(b, p))
}

/// Where the run of a name's bytes from `p` ends.
#[inline(always)]
fn word_end(b: &[u8], mut p: usize) -> usize {
    while p < b.len() && WORD[usize::from(b[p])] {
        p += 1;
    }
    p
}

/// Where the run of digits from `p` ends.
#[inline(always)]
fn digits_end(b: &[u8], mut p: usize) -> usize {
    while p < b.len() && b[p].is_ascii_digit() {
        p += 1;
    }
    p
}

/// Where a string's escape at `p` (a `\` with a byte after it) ends; `p` where gawk reads none
/// there (a `\.` is a `.`, with a warning).
fn escape_end(b: &[u8], p: usize) -> usize {
    let run = |s: usize, most: usize, is: fn(&u8) -> bool| {
        let mut e = s;
        while e < (s + most).min(b.len()) && is(&b[e]) {
            e += 1;
        }
        e
    };
    match at(b, p + 1) {
        b'"' | b'\\' | b'/' | b'a' | b'b' | b'f' | b'n' | b'r' | b't' | b'v' => p + 2,
        b'0'..=b'7' => run(p + 1, 3, |c| matches!(c, b'0'..=b'7')),
        b'x' if at(b, p + 2).is_ascii_hexdigit() => run(p + 2, 2, u8::is_ascii_hexdigit),
        b'u' if at(b, p + 2).is_ascii_hexdigit() => run(p + 2, 8, u8::is_ascii_hexdigit),
        _ => p,
    }
}

/// Where `printf`'s conversion at `p` (a `%`) ends: `%s`, `%-10.3f`, `%*d`, `%2$s`, `%%`; `None`
/// where none is one.
fn conversion_end(b: &[u8], p: usize) -> Option<usize> {
    let mut e = p + 1;
    while matches!(
        at(b, e),
        b'0'..=b'9' | b'-' | b'+' | b' ' | b'#' | b'\'' | b'*' | b'.' | b'$'
    ) {
        e += 1;
    }
    // C's lengths, which awk passes over
    while matches!(at(b, e), b'h' | b'l' | b'L') {
        e += 1;
    }
    matches!(
        at(b, e),
        b'%' | b'a'
            | b'A'
            | b'c'
            | b'd'
            | b'e'
            | b'E'
            | b'f'
            | b'F'
            | b'g'
            | b'G'
            | b'i'
            | b'o'
            | b's'
            | b'u'
            | b'x'
            | b'X'
    )
    .then_some(e + 1)
}

/// The bytes a string's own escapes start on in a regex.
static COOKED: [bool; 256] = stops(b"\\");
/// None: a `/…/`'s end is found first.
static NEVER: [bool; 256] = [false; 256];

/// A string's escape in a regex, read before the regex is ([`regex::Embed::escape`]): `\"`,
/// `\/`, `\n`…; `p` where the `\` is the regex's (`"\."`).
fn regex_escape(b: &[u8], p: usize) -> usize {
    escape_end(b, p)
}

/// Lex `b`, a line of a program without its `\n`, from `state`.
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
    s.load(state.arg as u8);
    s.k.open(s.out, b.len() / 3 + 16);
    s.lex_line::<SHARED>(0);
    s.k.close(s.out);
    *state = State {
        arg: u16::from(s.state()),
        ..State::default()
    };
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
    s.load(state.arg as u8);
    s.out.0.clear();
    s.k.open(s.out, 64);
    let rest = pass(&mut s);
    state.arg = u16::from(s.state());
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
    s.load(state.arg as u8);
    s.out.0.clear();
    s.k.open(s.out, 64);
    let rest = lines.pass(&mut s);
    state.arg = u16::from(s.state());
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

/// A program's text in a shell's quotes, `b` from `p` to its end, lexed from `st`, a program's
/// seven bits ([`STATE`]; 0 where one starts), which it leaves there: `b` ends where the line does
/// (`eol`), or at the quote that closes the string. The writes go to `k`, by AWK's kinds.
#[inline(never)]
pub(crate) fn hosted<K: Sink>(
    b: &[u8],
    p: usize,
    eol: bool,
    st: &mut u8,
    out: &mut Out,
    k: K,
) -> K {
    let mut s = Scan::new(b, out, k);
    s.eol = eol;
    s.load(*st);
    s.k.open(s.out, (b.len() - p) / 3 + 16);
    s.lex_line::<true>(p);
    s.k.close(s.out);
    *st = s.state();
    s.k
}

/// A program's bits where its quotes close and open again around what the shell puts there
/// (`'"$x"'`): in its code, a value.
pub(crate) fn spliced(st: u8) -> u8 {
    if st & MODE == M_CODE {
        st | P_VALUE << PREV_AT
    } else {
        st
    }
}

struct Scan<'b, 'c, K: Sink> {
    b: &'b [u8],
    /// What the last token leaves ([`P_OPERAND`]…).
    prev: u8,
    /// What the line's text is in ([`M_CODE`]…).
    mode: u8,
    /// A function's parameters are open.
    params: bool,
    /// A regex's state, open over a line's end.
    re: u8,
    /// `b` ends where its line does, not at a host's quote; the line's.
    eol: bool,
    /// The line ends in a `\`; the line's.
    continued: bool,
    /// A `[` that no `]` closes stands on the line: a regex's `/` is looked for without bracket
    /// expressions from there on; the line's.
    unclosed: bool,
    /// No `/` that could end a regex stands past here; the line's.
    slashes_end: usize,
    k: K,
    out: &'b mut Out<'c>,
}

impl<'b, 'c, K: Sink> Scan<'b, 'c, K> {
    #[inline(always)]
    fn new(b: &'b [u8], out: &'b mut Out<'c>, k: K) -> Self {
        Scan {
            b,
            prev: P_OPERAND,
            mode: M_CODE,
            params: false,
            re: 0,
            eol: true,
            continued: false,
            unclosed: false,
            slashes_end: usize::MAX,
            k,
            out,
        }
    }

    /// The fields a line starts from, of the state's bits.
    #[inline(always)]
    fn load(&mut self, st: u8) {
        self.mode = st & MODE;
        if self.mode == M_REGEX {
            self.re = st >> RE_AT & RE_STATE;
        } else {
            self.prev = st >> PREV_AT & 3;
            self.params = st & PARAMS != 0;
        }
    }

    /// The state the scan's last line left ([`STATE`]). [`Scan::end`] cleared what isn't in it.
    #[inline(always)]
    fn state(&self) -> u8 {
        if self.mode == M_REGEX {
            M_REGEX | (self.re & RE_STATE) << RE_AT
        } else {
            self.mode | self.prev << PREV_AT | if self.params { PARAMS } else { 0 }
        }
    }

    /// `b`, a block's next line, lexed on this scan, its sink closed; the scan's line an empty
    /// one again after.
    #[inline(always)]
    fn carry<const SHARED: bool>(&mut self, b: &'b [u8]) {
        self.k.start_line();
        self.b = b;
        self.lex_line::<SHARED>(0);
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

    /// The line from `p`; its code out of line where `SHARED` ([`Scan::code_shared`]).
    #[inline(always)]
    fn lex_line<const SHARED: bool>(&mut self, p: usize) {
        self.continued = false;
        self.unclosed = false;
        self.slashes_end = usize::MAX;
        let p = if self.mode != M_CODE || self.params {
            self.resume(p)
        } else {
            p
        };
        if SHARED {
            self.code_shared(p);
        } else {
            self.code(p);
        }
        // a line's end ends the statement, or stands where one goes on with an operand (after
        // `,`, `{`, `&&`, `else`…), but after a `\`; a string or a regex in `mode` is past one
        if self.mode != M_CODE || !self.continued && self.eol {
            self.prev = P_OPERAND;
        }
    }

    /// The line's code out of line: on the run sink, one copy the line API, blocks and hosts
    /// share; on the span sink, which ada doesn't hold, inlined in the line API.
    #[inline(never)]
    fn code_shared(&mut self, p: usize) {
        self.code(p);
    }

    /// What the last line left open read on from `p`: where its code starts.
    #[cold]
    #[inline(never)]
    fn resume(&mut self, p: usize) -> usize {
        match self.mode {
            M_STRING => self.string_rest(p, false),
            M_FORMAT => self.string_rest(p, true),
            M_REGEX => {
                let set = self.re & regex::SET != 0;
                match self.regex_end(p, set) {
                    Some(e) => self.regex_close(p, e),
                    None => self.regex_open(p),
                }
            }
            _ => self.parameters(p),
        }
    }

    /// The code from `p`.
    #[inline(always)]
    fn code(&mut self, mut p: usize) {
        let b = self.b;
        let n = b.len();
        while p < n {
            let from = p;
            p = match ACT[usize::from(b[p])] {
                A_BLANK => {
                    let mut e = p + 1;
                    while e < n && ACT[usize::from(b[e])] == A_BLANK {
                        e += 1;
                    }
                    e
                }
                A_NAME => self.name(p),
                A_DIGIT => {
                    let e = digits_end(b, p + 1);
                    let e = if !SOL && matches!(at(b, e), b'.' | b'e' | b'E' | b'x' | b'X') {
                        self.number_end(p)
                    } else {
                        e
                    };
                    self.put_hot(p, e, NUMBER);
                    self.prev = P_VALUE;
                    e
                }
                A_QUOTE => self.string(p),
                A_SLASH if self.prev != P_VALUE => self.regex(p),
                A_DOLLAR => {
                    let e = digits_end(b, p + 1);
                    if e > p + 1 {
                        self.put_hot(p, e, LANG_VAR);
                        self.prev = P_VALUE;
                    } else {
                        self.put_hot(p, e, FIELD_MARK);
                        self.prev = P_OPERAND;
                    }
                    e
                }
                A_LPAREN => {
                    self.put_hot(p, p + 1, GROUP_BEGIN);
                    // `gsub("…"`, `printf("…"`: the string's reading goes on; a value's is over
                    if self.prev == P_VALUE {
                        self.prev = P_OPERAND;
                    }
                    p + 1
                }
                A_RPAREN => self.closer(p, GROUP_END),
                A_RBRACK => self.closer(p, INDEX_END),
                A_LBRACK => self.opener(p, INDEX_BEGIN),
                A_LBRACE => self.opener(p, BLOCK_BEGIN),
                A_RBRACE => self.opener(p, BLOCK_END),
                A_COMMA => self.opener(p, SEPARATOR),
                A_SEMI => self.opener(p, TERMINATOR),
                A_OP | A_SLASH => self.operator(p),
                A_HASH => {
                    self.comment(p);
                    n
                }
                A_BACKSLASH if p + 1 == n && self.eol => {
                    self.put(p, n, CONTINUATION);
                    self.continued = true;
                    n
                }
                A_DOT if at(b, p + 1).is_ascii_digit() => {
                    let e = if SOL { p + 1 } else { self.number_end(p) };
                    self.put(p, e, NUMBER);
                    self.prev = P_VALUE;
                    e
                }
                A_AT if !SOL => self.at_sign(p),
                _ => p + 1,
            };
            debug_assert!(p > from, "the code loop stood at {from}");
        }
    }

    /// A one-byte token at `p` an operand follows.
    #[inline(always)]
    fn opener(&mut self, p: usize, kind: u16) -> usize {
        self.put_hot(p, p + 1, kind);
        self.prev = P_OPERAND;
        p + 1
    }

    /// A one-byte token at `p` that ends a value.
    #[inline(always)]
    fn closer(&mut self, p: usize, kind: u16) -> usize {
        self.put_hot(p, p + 1, kind);
        self.prev = P_VALUE;
        p + 1
    }

    #[inline(always)]
    fn comment(&mut self, p: usize) {
        self.put(p, p + 1, COMMENT_MARK);
        if p + 1 < self.b.len() {
            self.put(p + 1, self.b.len(), COMMENT);
        }
    }

    /// A name at `p`: a word of awk's, a call or a variable.
    #[inline(always)]
    fn name(&mut self, p: usize) -> usize {
        let b = self.b;
        let e = name_run(b, p + 1);
        if e - p >= 2 && e - p <= LONGEST {
            let w = WORDS.value(&b[p..e], &INFO);
            if w != 0 {
                if SOL || w & CONDITIONS == 0 || w & IF_CALL != 0 && at(b, e) == b'(' {
                    self.put_hot(p, e, (w & 0xff) as u16);
                    self.prev = (w >> NEXT) as u8;
                    return e;
                }
                if let Some(e) = self.word_if(p, e, w) {
                    return e;
                }
            }
        }
        let c = at(b, e);
        if !SOL && (c == b':' || c == b'"') {
            return self.name_rare(p, e);
        }
        self.put_hot(p, e, if c == b'(' { CALL } else { VAR });
        self.prev = P_VALUE;
        e
    }

    /// A word at `p..e` that is one only where its `w` says: where it ends, `None` for a name.
    #[inline(never)]
    fn word_if(&mut self, p: usize, e: usize, w: u32) -> Option<usize> {
        let b = self.b;
        let (q, c) = after_blanks(b, e);
        let is = if w & IF_CALL != 0 {
            c == b'('
        } else if w & IF_COLON != 0 {
            c == b':'
        } else if w & IF_CONSTANT != 0 {
            matches!(c, b'"' | b'/' | b'@' | b'.' | b'0'..=b'9' | b'+' | b'-')
                && !matches!(at(b, q + 1), b'=' | b'+' | b'-')
        } else {
            matches!(ACT[usize::from(c)], A_NAME)
        };
        if !is {
            return None;
        }
        self.put(p, e, (w & 0xff) as u16);
        self.prev = (w >> NEXT) as u8;
        if w & IS_FUNCTION == 0 {
            return Some(e);
        }
        // a function's header: its name, its parameters
        let f = self.qualified_end(word_end(b, q));
        self.put(q, f, FUNCTION);
        let (q, c) = after_blanks(b, f);
        if c != b'(' {
            return Some(f);
        }
        self.put(q, q + 1, GROUP_BEGIN);
        self.params = true;
        Some(self.parameters(q + 1))
    }

    /// Where a name whose first part ends at `e` ends: gawk's `space::name`.
    fn qualified_end(&self, e: usize) -> usize {
        let b = self.b;
        if at(b, e) == b':' && at(b, e + 1) == b':' && ACT[usize::from(at(b, e + 2))] == A_NAME {
            word_end(b, e + 2)
        } else {
            e
        }
    }

    /// A name at `p..e` before a `:` or a `"`: gawk's `space::name`, its `_"…"`, or a name as any
    /// other.
    #[inline(never)]
    fn name_rare(&mut self, p: usize, e: usize) -> usize {
        let b = self.b;
        if e == p + 1 && b[p] == b'_' && at(b, e) == b'"' {
            self.put(p, e, TRANSLATED);
            return e;
        }
        let e = self.qualified_end(e);
        let kind = match at(b, e) {
            // gawk's own functions by their space
            b'(' if b[p..e]
                .strip_prefix(b"awk::")
                .is_some_and(|w| WORDS.value(w, &INFO) & IF_CALL != 0) =>
            {
                BUILTIN
            }
            b'(' => CALL,
            _ => VAR,
        };
        self.put(p, e, kind);
        self.prev = P_VALUE;
        e
    }

    /// A function's parameters from `p`, to their `)` or the line's end.
    #[inline(never)]
    fn parameters(&mut self, mut p: usize) -> usize {
        let b = self.b;
        let n = b.len();
        while p < n {
            p = match ACT[usize::from(b[p])] {
                A_NAME => {
                    let e = word_end(b, p);
                    self.put(p, e, PARAMETER);
                    e
                }
                A_COMMA => self.opener(p, SEPARATOR),
                A_HASH => {
                    self.comment(p);
                    n
                }
                A_RPAREN => {
                    self.put(p, p + 1, GROUP_END);
                    self.params = false;
                    self.prev = P_OPERAND;
                    return p + 1;
                }
                // no `)` to them: the body
                A_LBRACE => {
                    self.params = false;
                    return p;
                }
                _ => p + 1,
            };
        }
        n
    }

    /// Where the number at `p` (a digit, or a `.` and one) ends, as gawk reads it: hexadecimal's
    /// `0x`, else a fraction and an exponent.
    #[inline(never)]
    fn number_end(&self, p: usize) -> usize {
        let b = self.b;
        if b[p] == b'0' && at(b, p + 1) | 0x20 == b'x' && at(b, p + 2).is_ascii_hexdigit() {
            let mut e = p + 3;
            while at(b, e).is_ascii_hexdigit() {
                e += 1;
            }
            return e;
        }
        let mut e = digits_end(b, p);
        if at(b, e) == b'.' {
            e = digits_end(b, e + 1);
        }
        if at(b, e) | 0x20 == b'e' {
            let s = e + 1 + usize::from(matches!(at(b, e + 1), b'+' | b'-'));
            if at(b, s).is_ascii_digit() {
                e = digits_end(b, s);
            }
        }
        e
    }

    /// `@` at `p`: a directive, a strongly typed regex's or an indirect call's.
    #[inline(never)]
    fn at_sign(&mut self, p: usize) -> usize {
        let b = self.b;
        let e = word_end(b, p + 1);
        self.prev = P_OPERAND;
        if matches!(
            &b[p + 1..e],
            b"include" | b"load" | b"namespace" | b"nsinclude"
        ) {
            self.put(p, e, DIRECTIVE);
            return e;
        }
        if e > p + 1 || at(b, e) == b'/' {
            self.put(p, p + 1, INDIRECT);
        }
        p + 1
    }

    /// An operator at `p`.
    #[inline(always)]
    fn operator(&mut self, p: usize) -> usize {
        let b = self.b;
        let c = b[p];
        let d = at(b, p + 1);
        let mut prev = P_OPERAND;
        let (len, kind) = match c {
            b'=' if d == b'=' => (2, COMPARISON),
            b'=' => (1, ASSIGN),
            b'+' | b'-' if d == c => {
                // `x++ / 2`, `++x`: what stood before it stands
                prev = self.prev;
                (2, ARITHMETIC)
            }
            b'*' if d == b'*' => {
                if at(b, p + 2) == b'=' {
                    (3, ASSIGN)
                } else {
                    (2, ARITHMETIC)
                }
            }
            b'+' | b'-' | b'*' | b'/' | b'%' | b'^' => {
                if d == b'=' {
                    (2, ASSIGN)
                } else {
                    (1, ARITHMETIC)
                }
            }
            b'~' => {
                prev = P_REGEX;
                (1, COMPARISON)
            }
            b'!' if d == b'~' => {
                prev = P_REGEX;
                (2, COMPARISON)
            }
            b'!' | b'<' | b'>' if d == b'=' => (2, COMPARISON),
            b'!' => (1, LOGICAL),
            b'>' if d == b'>' => (2, REDIRECT),
            b'<' | b'>' => (1, COMPARISON),
            b'&' if d == b'&' => (2, LOGICAL),
            b'|' if d == b'|' => (2, LOGICAL),
            b'|' if d == b'&' => (2, REDIRECT),
            b'|' => (1, REDIRECT),
            b'?' | b':' => (1, TERNARY),
            // `&` alone is no token of awk's
            _ => return p + 1,
        };
        self.put_hot(p, p + len, kind);
        self.prev = prev;
        p + len
    }

    /// A string at `p`, by what stands before it: a regex, a format or neither.
    #[inline(always)]
    fn string(&mut self, p: usize) -> usize {
        let b = self.b;
        self.put_hot(p, p + 1, DQ_BEGIN);
        if self.prev == P_REGEX && !SOL {
            if let Some(e) = self.string_regex(p + 1) {
                return e;
            }
        } else if self.prev != P_FORMAT || SOL {
            // the common one: closed on its line, no escape in it
            let e = find_in(b, p + 1, b.len(), *b"\"\\");
            if at(b, e) == b'"' {
                self.put_hot(p + 1, e, DQ);
                self.put_hot(e, e + 1, DQ_END);
                self.prev = P_VALUE;
                return e + 1;
            }
        }
        self.string_rest(p + 1, self.prev == P_FORMAT)
    }

    /// A string's text from `s`, to its quote or the line's end; a format's (`fmt`) with its
    /// conversions.
    #[inline(never)]
    fn string_rest(&mut self, s: usize, fmt: bool) -> usize {
        let b = self.b;
        let n = b.len();
        let mut from = s;
        let mut p = s;
        self.mode = M_CODE;
        self.prev = P_VALUE;
        loop {
            p = if fmt && !SOL {
                find_in(b, p, n, *b"\"\\%")
            } else {
                find_in(b, p, n, *b"\"\\")
            };
            if p >= n {
                self.put(from, n, DQ);
                // awk's strings end on their line; a host's quote may cut one
                if !self.eol {
                    self.mode = if fmt { M_FORMAT } else { M_STRING };
                }
                return n;
            }
            let (e, kind) = match b[p] {
                b'"' => {
                    self.put(from, p, DQ);
                    self.put(p, p + 1, DQ_END);
                    return p + 1;
                }
                b'%' => match conversion_end(b, p) {
                    Some(e) => (e, CONVERSION),
                    None => {
                        p += 1;
                        continue;
                    }
                },
                _ if p + 1 == n => {
                    self.put(from, p, DQ);
                    self.put(p, n, DQ_CONTINUATION);
                    self.mode = if fmt { M_FORMAT } else { M_STRING };
                    return n;
                }
                _ => {
                    let e = escape_end(b, p);
                    if e == p || SOL {
                        p += 1 + char_len(b[p + 1]);
                        continue;
                    }
                    (e, ESCAPE)
                }
            };
            self.put(from, p, DQ);
            self.put(p, e, kind);
            p = e;
            from = e;
        }
    }

    /// A string whose text, from `s`, is a regex, if it closes on its line: past its quote.
    #[inline(never)]
    fn string_regex(&mut self, s: usize) -> Option<usize> {
        let b = self.b;
        let n = b.len();
        let mut e = s;
        loop {
            e = find_in(b, e, n, *b"\"\\");
            if e >= n {
                return None;
            }
            if b[e] == b'"' {
                break;
            }
            e += 2;
        }
        let line = &b[..e];
        let embed = regex::Embed {
            dialect: regex::Dialect::Awk,
            cooked: true,
            yields: &COOKED,
            stop: |_, _, _| false,
            arg: 0,
            escape: regex_escape,
            top_only: false,
            continues: false,
            base: RE_STR_BASE,
            text: DQ,
        };
        let (mut at, mut q, mut st) = (s, s, 0);
        while q < e {
            // the string's own escape, but a `\\`, which is the regex's `\`
            let r = regex_escape(line, q);
            if b[q] == b'\\' && r > q && b[q + 1] != b'\\' {
                self.put(at, q, DQ);
                self.put(q, r, ESCAPE);
                (q, at) = (r, r);
                continue;
            }
            self.k.close(self.out);
            let r = regex::embedded(line, q, st, &embed, &mut at, self.out);
            self.k.reopen(self.out, b.len() / 3 + 16);
            let Some((r, t)) = r else {
                break;
            };
            st = t;
            q = if r > q { r } else { q + char_len(b[q]) };
        }
        self.put(at, e, DQ);
        self.put(e, e + 1, DQ_END);
        self.prev = P_VALUE;
        Some(e + 1)
    }

    /// `/` at `p` where an operand is next: a regex, or on a line that can't end one an operator.
    #[inline(always)]
    fn regex(&mut self, p: usize) -> usize {
        match self.regex_end(p + 1, false) {
            Some(e) => {
                self.put_hot(p, p + 1, RE_BEGIN);
                self.re = 0;
                self.regex_close(p + 1, e)
            }
            None if !self.eol || self.cut(p + 1) => {
                self.put(p, p + 1, RE_BEGIN);
                self.re = 0;
                self.regex_open(p + 1)
            }
            None => self.operator(p),
        }
    }

    /// Whether the line's text from `s` ends in a `\` that takes its newline, not one escaped.
    fn cut(&self, s: usize) -> bool {
        let text = &self.b[s.min(self.b.len())..];
        text.iter().rev().take_while(|&&c| c == b'\\').count() % 2 == 1
    }

    /// Where the `/` that ends a regex whose text goes on from `s` stands, in a bracket
    /// expression there where `set`: a `/` in one is a character, but on a line where that
    /// leaves the regex open, as the one true awk reads no brackets there.
    #[inline(always)]
    fn regex_end(&mut self, s: usize, set: bool) -> Option<usize> {
        let b = self.b;
        let n = b.len();
        if s >= self.slashes_end {
            return None;
        }
        let mut p = s;
        let mut set = set;
        // the text up to the first bracket expression, the commonest one's whole
        while !self.unclosed {
            if set {
                match self.set_end(p) {
                    Some(e) => p = e,
                    None => break,
                }
                set = false;
            }
            p = find_in(b, p, n, *b"/\\[");
            match at(b, p) {
                b'/' => return Some(p),
                b'\\' => p += 2,
                b'[' => {
                    p += 1;
                    if at(b, p) == b'^' {
                        p += 1;
                    }
                    if at(b, p) == b']' {
                        p += 1;
                    }
                    set = true;
                }
                _ => {
                    self.slashes_end = s;
                    return None;
                }
            }
            if p >= n && !set {
                self.slashes_end = s;
                return None;
            }
        }
        self.unclosed = true;
        p = s;
        loop {
            p = find_in(b, p, n, *b"/\\");
            if p >= n {
                self.slashes_end = s;
                return None;
            }
            if b[p] == b'/' {
                return Some(p);
            }
            p += 2;
        }
    }

    /// Where a bracket expression whose text goes on from `p` ends, past its `]`; `[:alpha:]` in
    /// it a class, not its end.
    fn set_end(&self, mut p: usize) -> Option<usize> {
        let b = self.b;
        let n = b.len();
        loop {
            p = find_in(b, p, n, *b"]\\[");
            match at(b, p) {
                b']' => return Some(p + 1),
                b'\\' => p += 2,
                b'[' if at(b, p + 1) == b':' => {
                    let e = find_in(b, p + 2, n, *b":]");
                    p = if at(b, e) == b':' && at(b, e + 1) == b']' {
                        e + 2
                    } else {
                        p + 1
                    };
                }
                b'[' => p += 1,
                _ => return None,
            }
        }
    }

    /// A regex's text `b[s..e]`, its `/` at `e`.
    #[inline(always)]
    fn regex_close(&mut self, s: usize, e: usize) -> usize {
        self.regex_text(s, e);
        self.put_hot(e, e + 1, RE_END);
        self.mode = M_CODE;
        self.prev = P_VALUE;
        self.re = 0;
        e + 1
    }

    /// A regex's text from `s` that a `\` at the line's end, or a host's quote, leaves open.
    #[cold]
    #[inline(never)]
    fn regex_open(&mut self, s: usize) -> usize {
        let n = self.b.len();
        let cut = self.eol && self.cut(s);
        if cut {
            self.regex_text(s, n - 1);
            self.put(n - 1, n, RE_CONTINUATION);
        } else {
            self.regex_text(s, n);
        }
        // one that a line's end cuts without a `\` is over there, as gawk has it
        self.mode = if cut || !self.eol { M_REGEX } else { M_CODE };
        n
    }

    /// `b[s..e]`, a regex's text ([`crate::regex`], awk's dialect), from [`Scan::re`] on.
    #[inline(never)]
    fn regex_text(&mut self, s: usize, e: usize) {
        if SOL {
            return self.put(s, e, RE);
        }
        let embed = regex::Embed {
            dialect: regex::Dialect::Awk,
            cooked: false,
            yields: &NEVER,
            stop: |_, _, _| false,
            arg: 0,
            escape: |_, p| p,
            top_only: false,
            continues: false,
            base: RE_BASE,
            text: RE,
        };
        let mut at = s;
        if s < e {
            self.k.close(self.out);
            let r = regex::embedded(&self.b[..e], s, self.re, &embed, &mut at, self.out);
            self.k.reopen(self.out, self.b.len() / 3 + 16);
            if let Some((_, st)) = r {
                self.re = st & RE_STATE;
            }
        }
        self.put(at, e, RE);
    }
}
