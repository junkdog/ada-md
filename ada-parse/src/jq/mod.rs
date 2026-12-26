//! jq (`.jq`, `#!…jq -f`), one scanner of ada's own (X-244), from a floor probe (the same file
//! built with `ADA_PARSE_X244_SOL`): one loop over a line's bytes, a byte's action one load from a
//! table ([`ACT`]), a name read once and looked up at most once ([`WORDS`]), what the next token is
//! where that isn't any ([`Scan::want`]), and frames, two bits a level ([`Scan::frames`]).
//!
//! The reading is jq's own lexer's and parser's (`lexer.l`, `parser.y`, 1.8), not bat's grammar.
//! **A string's `\(…)` is code** to the `)` that closes it, with strings in it, to any depth and
//! over lines; a string runs over lines too. A line's end is a blank, so what a name is
//! (a function's after `def`, an object's key) carries over it. A `.name` is one token whatever the
//! name; a key may be any word (`{if: 1}`). A comment goes on past a line that ends in an odd
//! number of `\`s, as Tcl's do. Regexes are read on [`crate::regex`], Oniguruma's as jq has it
//! (Perl's syntax): the string first in `test`, `match`, `capture`, `scan`, `splits`, `sub` and
//! `gsub`, and in a `split` of two arguments.
//!
//! Between lines a program is a word of frames and eleven bits; a shell carries the one in its
//! quotes in [`BITS`], eight frames deep.

#[cfg(test)]
mod tests;

use crate::emit::{Rules, Run, Runs, Sink, Spans};
use crate::prim::{char_len, find_in, name_run, stops};
use crate::regex;
use crate::words::{Words, text_len};
use crate::{Out, State};

/// The floor probe (X-244's `sol`): words, fields, variables, strings and their `\(…)`, integers,
/// operators, frames, comments; no key, definition's header, escape, regex, fraction or format.
const SOL: bool = option_env!("ADA_PARSE_X244_SOL").is_some();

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
    COMMENT = "comment.line.jq",
    COMMENT_MARK = "comment.line.jq punctuation.definition.comment.jq",
    CONDITIONAL = "keyword.control.conditional.jq",
    // `reduce`, `foreach`, `label`, `break`
    FLOW = "keyword.control.flow.jq",
    // `try`, `catch`
    EXCEPTION = "keyword.control.exception.jq",
    // `import`, `include`, `module`
    IMPORT = "keyword.control.import.jq",
    AS = "keyword.context.resource.jq",
    DEF = "keyword.other.function_def.jq",
    // a function's name where it's defined, which ada's `o` lists
    FUNCTION = "entity.name.function.jq",
    PARAMETER = "variable.parameter.jq",
    // a module's name, `import "a" as name`
    NAMESPACE = "variable.other.namespace.jq",
    CALL = "variable.function.jq",
    BUILTIN = "support.function.builtin.jq",
    NULL = "constant.language.null.jq",
    BOOLEAN = "constant.language.boolean.jq",
    FORMAT = "constant.language.format.jq",
    KEY = "entity.name.other.key.jq",
    VAR = "variable.other.readwrite.jq",
    VAR_MARK = "variable.other.readwrite.jq punctuation.definition.variable.jq",
    // `$ENV`, `$ARGS`, `$__loc__`, `$__prog_args`
    LANG_VAR = "variable.language.jq",
    LANG_VAR_MARK = "variable.language.jq punctuation.definition.variable.jq",
    NUMBER = "constant.numeric.jq",
    DOT = "punctuation.accessor.dot.jq",
    PIPE = "keyword.operator.jq",
    // `and`, `or`, `//`, `?//`
    LOGICAL = "keyword.operator.logical.jq",
    ASSIGN = "keyword.operator.assignment.jq",
    COMPARISON = "keyword.operator.comparison.jq",
    ARITHMETIC = "keyword.operator.arithmetic.jq",
    // `?`, a `try` without a `catch`
    OPTIONAL = "keyword.operator.optional.jq",
    SEPARATOR = "punctuation.separator.sequence.jq",
    COLON = "punctuation.separator.mapping.key-value.jq",
    TERMINATOR = "punctuation.terminator.jq",
    PAREN_BEGIN = "punctuation.section.parens.begin.jq",
    PAREN_END = "punctuation.section.parens.end.jq",
    BRACKET_BEGIN = "punctuation.section.brackets.begin.jq",
    BRACKET_END = "punctuation.section.brackets.end.jq",
    BRACE_BEGIN = "punctuation.section.braces.begin.jq",
    BRACE_END = "punctuation.section.braces.end.jq",
    DQ = "string.quoted.double.jq",
    DQ_BEGIN = "string.quoted.double.jq punctuation.definition.string.begin.jq",
    DQ_END = "string.quoted.double.jq punctuation.definition.string.end.jq",
    ESCAPE = "string.quoted.double.jq constant.character.escape.jq",
    INTERP_BEGIN = "string.quoted.double.jq constant.character.escape.begin_interp.jq",
    INTERP_END = "string.quoted.double.jq constant.character.escape.end_interp.jq",
}

/// A regex's kinds, in a `"…"` string.
const RE_BASE: u16 = 64;
const _: () = assert!(LEAF_COUNT <= RE_BASE);

/// How many kinds jq has: a host's room for them.
#[allow(dead_code)]
pub(crate) const KINDS_END: u16 = RE_BASE + regex::KINDS as u16;

/// The scopes under the language's base a kind carries, outermost first.
pub fn scopes(kind: u16) -> Vec<&'static str> {
    if kind >= RE_BASE {
        let mut v = vec!["string.quoted.double.jq"];
        v.extend(regex::scopes(kind - RE_BASE));
        return v;
    }
    LEAVES.get(usize::from(kind)).map_or_else(Vec::new, |l| {
        l.split(' ').filter(|s| !s.is_empty()).collect()
    })
}

// A byte's action ([`ACT`]).
/// Nothing jq knows outside a string: plain.
const A_OTHER: u8 = 0;
const A_BLANK: u8 = 1;
const A_NAME: u8 = 2;
const A_DIGIT: u8 = 3;
const A_DOT: u8 = 4;
const A_QUOTE: u8 = 5;
const A_DOLLAR: u8 = 6;
const A_LPAREN: u8 = 7;
const A_RPAREN: u8 = 8;
const A_LBRACK: u8 = 9;
const A_RBRACK: u8 = 10;
const A_LBRACE: u8 = 11;
const A_RBRACE: u8 = 12;
const A_COMMA: u8 = 13;
const A_SEMI: u8 = 14;
const A_COLON: u8 = 15;
const A_PIPE: u8 = 16;
const A_OP: u8 = 17;
const A_HASH: u8 = 18;
const A_AT: u8 = 19;

static ACT: [u8; 256] = {
    let mut t = [A_OTHER; 256];
    let mut c = 0;
    while c < 128 {
        let b = c as u8;
        t[c] = match b {
            b' ' | b'\t' | b'\r' => A_BLANK,
            b'a'..=b'z' | b'A'..=b'Z' | b'_' => A_NAME,
            b'0'..=b'9' => A_DIGIT,
            b'.' => A_DOT,
            b'"' => A_QUOTE,
            b'$' => A_DOLLAR,
            b'(' => A_LPAREN,
            b')' => A_RPAREN,
            b'[' => A_LBRACK,
            b']' => A_RBRACK,
            b'{' => A_LBRACE,
            b'}' => A_RBRACE,
            b',' => A_COMMA,
            b';' => A_SEMI,
            b':' => A_COLON,
            b'|' => A_PIPE,
            b'=' | b'+' | b'-' | b'*' | b'/' | b'%' | b'!' | b'<' | b'>' | b'?' => A_OP,
            b'#' => A_HASH,
            b'@' => A_AT,
            _ => A_OTHER,
        };
        c += 1;
    }
    t
};

// What the next token is ([`Scan::want`]), three bits. A line's end leaves it, as a blank does.
/// Any: a word is a keyword or a call.
const W_ANY: u8 = 0;
/// An object's key.
const W_KEY: u8 = 1;
/// A function's name, after `def`.
const W_DEF: u8 = 2;
/// After that name: a `(` opens its parameters.
const W_HEAD: u8 = 3;
/// A parameter, to the `)`.
const W_PARAM: u8 = 4;
/// After `as`: a module's name where no variable or pattern stands.
const W_AS: u8 = 5;
/// After a regex function's name: a string is a regex, through its `(`, variables and `+`.
const W_REGEX: u8 = 6;
/// As [`W_REGEX`] after `split`, whose string is one only with a second argument.
const W_SPLIT: u8 = 7;

// What a line starts in ([`Scan::mode`]), two bits.
const M_CODE: u8 = 0;
const M_STRING: u8 = 1;
const M_REGEX: u8 = 2;
/// A comment the last line's `\` carries on.
const M_COMMENT: u8 = 3;

// The frames, two bits a level in [`Scan::frames`], the innermost lowest; 0 is the program's.
/// `(` or `[`: no color tells them apart.
const F_NEST: u8 = 1;
const F_OBJECT: u8 = 2;
/// A string's `\(`, whose `)` goes on with the string.
const F_INTERP: u8 = 3;
const FW: u32 = 2;

// The state's bits beside the frames ([`Scan::small`]).
const WANT_AT: u32 = 2;
const RE_INTERP_AT: u32 = 5;
const RE_AT: u32 = 6;
/// Perl's regexes' state jq's keep: the groups open and a class.
const RE_STATE: u8 = regex::DEPTH | regex::SET;
const SMALL: u32 = 11;
const _: () = assert!((RE_STATE as u32) << RE_AT < 1 << SMALL);

/// The bits a program's state takes in a shell ([`hosted`]): the small fields and the eight
/// innermost frames.
pub(crate) const BITS: u32 = SMALL + 8 * FW;

// What a word is ([`WORDS`], [`INFO`]): its leaf in the low byte, what is next in the high one.
const NEXT: u32 = 8;

const fn word(leaf: u16, next: u8) -> u16 {
    leaf | (next as u16) << NEXT
}

/// jq's keywords and constants with what each has next, and the functions that take a regex.
const KEYWORDS: &[(&[u8], u16)] = &[
    (b"def", word(DEF, W_DEF)),
    (b"if", word(CONDITIONAL, W_ANY)),
    (b"then", word(CONDITIONAL, W_ANY)),
    (b"elif", word(CONDITIONAL, W_ANY)),
    (b"else", word(CONDITIONAL, W_ANY)),
    (b"end", word(CONDITIONAL, W_ANY)),
    (b"reduce", word(FLOW, W_ANY)),
    (b"foreach", word(FLOW, W_ANY)),
    (b"label", word(FLOW, W_ANY)),
    (b"break", word(FLOW, W_ANY)),
    (b"try", word(EXCEPTION, W_ANY)),
    (b"catch", word(EXCEPTION, W_ANY)),
    (b"import", word(IMPORT, W_ANY)),
    (b"include", word(IMPORT, W_ANY)),
    (b"module", word(IMPORT, W_ANY)),
    (b"as", word(AS, W_AS)),
    (b"and", word(LOGICAL, W_ANY)),
    (b"or", word(LOGICAL, W_ANY)),
    (b"null", word(NULL, W_ANY)),
    (b"true", word(BOOLEAN, W_ANY)),
    (b"false", word(BOOLEAN, W_ANY)),
    (b"test", word(BUILTIN, W_REGEX)),
    (b"match", word(BUILTIN, W_REGEX)),
    (b"capture", word(BUILTIN, W_REGEX)),
    (b"scan", word(BUILTIN, W_REGEX)),
    (b"splits", word(BUILTIN, W_REGEX)),
    (b"sub", word(BUILTIN, W_REGEX)),
    (b"gsub", word(BUILTIN, W_REGEX)),
    (b"split", word(BUILTIN, W_SPLIT)),
];

/// The functions jq defines itself: 1.8's `builtins` less the regexes' above, and four that older
/// versions had (`leaf_paths`, `pow10`, `recurse_down`, `scalars_or_empty`).
#[rustfmt::skip]
const BUILTINS: &[&[u8]] = &[
    b"IN", b"INDEX", b"JOIN", b"abs", b"acos", b"acosh", b"add", b"all", b"any",
    b"arrays", b"ascii_downcase", b"ascii_upcase", b"asin", b"asinh", b"atan", b"atan2",
    b"atanh", b"booleans", b"bsearch", b"builtins", b"cbrt", b"ceil", b"combinations", b"contains",
    b"copysign", b"cos", b"cosh", b"debug", b"del", b"delpaths",
    b"drem", b"empty", b"endswith", b"env", b"erf", b"erfc", b"error", b"exp", b"exp10", b"exp2",
    b"explode", b"expm1", b"fabs", b"fdim", b"finites", b"first", b"flatten", b"floor", b"fma",
    b"fmax", b"fmin", b"fmod", b"format", b"frexp", b"from_entries", b"fromdate",
    b"fromdateiso8601", b"fromjson", b"fromstream", b"gamma", b"get_jq_origin",
    b"get_prog_origin", b"get_search_list", b"getpath", b"gmtime", b"group_by", b"halt",
    b"halt_error", b"has", b"have_decnum", b"have_literal_numbers", b"hypot", b"implode", b"in",
    b"index", b"indices", b"infinite", b"input", b"input_filename", b"input_line_number",
    b"inputs", b"inside", b"isempty", b"isfinite", b"isinfinite", b"isnan", b"isnormal",
    b"iterables", b"j0", b"j1", b"jn", b"join", b"keys", b"keys_unsorted", b"last",
    b"ldexp", b"leaf_paths", b"length", b"lgamma", b"lgamma_r", b"limit", b"localtime", b"log",
    b"log10", b"log1p", b"log2", b"logb", b"ltrim", b"ltrimstr", b"map", b"map_values", b"max",
    b"max_by", b"min", b"min_by", b"mktime", b"modf", b"modulemeta", b"nan", b"nearbyint",
    b"nextafter", b"nexttoward", b"normals", b"not", b"now", b"nth", b"nulls", b"numbers",
    b"objects", b"path", b"paths", b"pick", b"pow", b"pow10", b"range", b"recurse",
    b"recurse_down", b"remainder", b"repeat", b"reverse", b"rindex", b"rint", b"round", b"rtrim",
    b"rtrimstr", b"scalars", b"scalars_or_empty", b"scalb", b"scalbln", b"select", b"setpath",
    b"significand", b"sin", b"sinh", b"skip", b"sort", b"sort_by", b"sqrt", b"startswith",
    b"stderr", b"strflocaltime", b"strftime", b"strings", b"strptime", b"tan", b"tanh",
    b"tgamma", b"to_entries", b"toboolean", b"todate", b"todateiso8601", b"tojson",
    b"tonumber", b"tostream", b"tostring", b"transpose", b"trim", b"trimstr", b"trunc",
    b"truncate_stream", b"type", b"unique", b"unique_by", b"until", b"utf8bytelength", b"values",
    b"walk", b"while", b"with_entries", b"y0", b"y1", b"yn",
];

/// The longest of the words.
const LONGEST: usize = 20;
const N: usize = KEYWORDS.len() + BUILTINS.len();
const WORD_TEXT: [&[u8]; N] = {
    let mut t: [&[u8]; N] = [b""; N];
    let mut i = 0;
    while i < N {
        t[i] = if i < KEYWORDS.len() {
            KEYWORDS[i].0
        } else {
            BUILTINS[i - KEYWORDS.len()]
        };
        assert!(t[i].len() >= 2 && t[i].len() <= LONGEST);
        i += 1;
    }
    t
};
static WORDS: Words<512, N, { text_len(&WORD_TEXT) }> = Words::new(&WORD_TEXT);
/// What a word is by its id; 0 for none.
static INFO: [u16; N + 1] = {
    let mut t = [word(BUILTIN, W_ANY); N + 1];
    t[0] = 0;
    let mut i = 0;
    while i < KEYWORDS.len() {
        t[i + 1] = KEYWORDS[i].1;
        i += 1;
    }
    t
};

/// The byte at `p`, `\n` at the line's end.
#[inline(always)]
fn at(b: &[u8], p: usize) -> u8 {
    b.get(p).copied().unwrap_or(b'\n')
}

/// Whether a name starts at `p`.
#[inline(always)]
fn starts_name(b: &[u8], p: usize) -> bool {
    ACT[usize::from(at(b, p))] == A_NAME
}

/// The first byte from `p` that isn't a blank, and where: `\n` at the line's end.
#[inline(always)]
fn after_blanks(b: &[u8], mut p: usize) -> (usize, u8) {
    while p < b.len() && ACT[usize::from(b[p])] == A_BLANK {
        p += 1;
    }
    (p, at(b, p))
}

/// Where the run of digits from `p` ends.
#[inline(always)]
fn digits_end(b: &[u8], mut p: usize) -> usize {
    while p < b.len() && b[p].is_ascii_digit() {
        p += 1;
    }
    p
}

/// Where a name whose first part ends at `e` ends: a module's `lib::f`, to any depth.
#[inline(always)]
fn qualified_end(b: &[u8], mut e: usize) -> usize {
    while at(b, e) == b':' && at(b, e + 1) == b':' && starts_name(b, e + 2) {
        e = name_run(b, e + 3);
    }
    e
}

/// Where a string's escape at `p` (a `\` with a byte after it) ends; `p` where jq has none there
/// (`\q` is an error).
fn escape_end(b: &[u8], p: usize) -> usize {
    match at(b, p + 1) {
        b'"' | b'\\' | b'/' | b'b' | b'f' | b'n' | b'r' | b't' => p + 2,
        b'u' if (2..6).all(|i| at(b, p + i).is_ascii_hexdigit()) => p + 6,
        _ => p,
    }
}

/// The bytes a string's own escapes start on in a regex.
static COOKED: [bool; 256] = stops(b"\\");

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
    s.load(state.word(), state.arg);
    s.k.open(s.out, b.len() / 3 + 16);
    s.lex_line::<SHARED>(0);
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
    s.load(state.word(), state.arg);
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
    s.load(state.word(), state.arg);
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

/// A program's text in a shell's quotes, `b` from `p` to its end, lexed from `st`, a program's
/// [`BITS`] (0 where one starts), which it leaves there: `b` ends where the line does (`eol`), or
/// at the quote that closes the string. The writes go to `k`, by jq's kinds.
#[inline(never)]
pub(crate) fn hosted<K: Sink>(
    b: &[u8],
    p: usize,
    eol: bool,
    st: &mut u32,
    out: &mut Out,
    k: K,
) -> K {
    let mut s = Scan::new(b, out, k);
    s.eol = eol;
    s.load(u64::from(*st >> SMALL), (*st & ((1 << SMALL) - 1)) as u16);
    s.k.open(s.out, (b.len() - p) / 3 + 16);
    s.lex_line::<true>(p);
    s.k.close(s.out);
    *st = (s.frames as u32) << SMALL & ((1 << BITS) - 1) | u32::from(s.small());
    s.k
}

/// A program's bits where its quotes close and open again around what the shell puts there
/// (`'"$x"'`): in its code a value, or an object's key.
pub(crate) fn spliced(st: u32) -> u32 {
    if st & 3 == u32::from(M_CODE) {
        st & !(7 << WANT_AT)
    } else {
        st
    }
}

struct Scan<'b, 'c, K: Sink> {
    b: &'b [u8],
    /// What each open frame is ([`F_NEST`]…), two bits a level; past thirty-two the outer ones are
    /// lost. No kind is 0, so no depth is kept.
    frames: u64,
    /// What the next token is ([`W_ANY`]…).
    want: u8,
    /// What the line's text is in ([`M_CODE`]…).
    mode: u8,
    /// A regex's state, over its `\(…)`s and a line's end.
    re: u8,
    /// The innermost `\(` open stands in a regex. One in a string in that `\(…)` clears it: the
    /// regex's rest is a string's.
    re_interp: bool,
    /// `b` ends where its line does, not at a host's quote.
    eol: bool,
    k: K,
    out: &'b mut Out<'c>,
}

impl<'b, 'c, K: Sink> Scan<'b, 'c, K> {
    #[inline(always)]
    fn new(b: &'b [u8], out: &'b mut Out<'c>, k: K) -> Self {
        Scan {
            b,
            frames: 0,
            want: W_ANY,
            mode: M_CODE,
            re: 0,
            re_interp: false,
            eol: true,
            k,
            out,
        }
    }

    /// The scan's fields: the frames, and the rest as [`Scan::small`] has them.
    #[inline(always)]
    fn load(&mut self, frames: u64, small: u16) {
        self.frames = frames;
        self.mode = small as u8 & 3;
        self.want = (small >> WANT_AT) as u8 & 7;
        self.re_interp = small >> RE_INTERP_AT & 1 != 0;
        self.re = (small >> RE_AT) as u8 & RE_STATE;
    }

    #[inline(always)]
    fn small(&self) -> u16 {
        u16::from(self.mode)
            | u16::from(self.want) << WANT_AT
            | u16::from(self.re_interp) << RE_INTERP_AT
            | u16::from(self.re) << RE_AT
    }

    /// The state the scan's last line left: every field as it is, so a block lexes as its lines
    /// do one at a time.
    #[inline(always)]
    fn state(&self) -> State {
        let mut s = State {
            arg: self.small(),
            ..State::default()
        };
        s.set_word(self.frames);
        s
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

    /// What opened the innermost frame, 0 for none.
    #[inline(always)]
    fn top(&self) -> u8 {
        self.frames as u8 & 3
    }

    /// A one-byte opener at `p`.
    #[inline(always)]
    fn opener(&mut self, p: usize, kind: u16, frame: u8, want: u8) -> usize {
        self.put_hot(p, p + 1, kind);
        self.frames = self.frames << FW | u64::from(frame);
        self.want = want;
        p + 1
    }

    /// A one-byte closer at `p`: its frame's end, if that is the innermost.
    #[inline(always)]
    fn closer(&mut self, p: usize, kind: u16, frame: u8) -> usize {
        self.put_hot(p, p + 1, kind);
        if self.top() == frame {
            self.frames >>= FW;
        }
        self.want = W_ANY;
        p + 1
    }

    /// The line from `p`; its code out of line where `SHARED` ([`Scan::code_shared`]).
    #[inline(always)]
    fn lex_line<const SHARED: bool>(&mut self, p: usize) {
        let p = if self.mode != M_CODE || self.want == W_PARAM {
            self.resume(p)
        } else {
            p
        };
        if SHARED {
            self.code_shared(p);
        } else {
            self.code(p);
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
            M_STRING => self.string_rest(p),
            M_REGEX => self.regex_rest(p),
            M_COMMENT => {
                self.comment(p, p);
                self.b.len()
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
                A_DOT => {
                    let c = at(b, p + 1);
                    if ACT[usize::from(c)] == A_NAME {
                        // `.name`, one token to jq: any word is a field's name
                        self.put_hot(p, p + 1, DOT);
                        name_run(b, p + 2)
                    } else {
                        self.dot(p, c)
                    }
                }
                A_QUOTE => self.string(p),
                A_DOLLAR => self.variable(p),
                A_DIGIT => {
                    let e = digits_end(b, p + 1);
                    let e = if !SOL && matches!(at(b, e), b'.' | b'e' | b'E') {
                        self.number_end(p)
                    } else {
                        e
                    };
                    self.put_hot(p, e, NUMBER);
                    self.want = W_ANY;
                    e
                }
                A_LPAREN => {
                    // `test(`: its string is a regex still
                    let want = self.want;
                    if want == W_HEAD && !SOL {
                        self.put(p, p + 1, PAREN_BEGIN);
                        self.want = W_PARAM;
                        self.parameters(p + 1)
                    } else {
                        let next = if want >= W_REGEX { want } else { W_ANY };
                        self.opener(p, PAREN_BEGIN, F_NEST, next)
                    }
                }
                A_RPAREN => {
                    if self.top() == F_INTERP {
                        self.interp_end(p)
                    } else {
                        self.closer(p, PAREN_END, F_NEST)
                    }
                }
                A_LBRACK => self.opener(p, BRACKET_BEGIN, F_NEST, W_ANY),
                A_RBRACK => self.closer(p, BRACKET_END, F_NEST),
                A_LBRACE => self.opener(p, BRACE_BEGIN, F_OBJECT, W_KEY),
                A_RBRACE => self.closer(p, BRACE_END, F_OBJECT),
                A_COMMA => {
                    self.put_hot(p, p + 1, SEPARATOR);
                    self.want = if self.top() == F_OBJECT { W_KEY } else { W_ANY };
                    p + 1
                }
                A_SEMI => self.punct(p, 1, TERMINATOR),
                A_COLON => self.punct(p, 1, COLON),
                A_PIPE => {
                    if at(b, p + 1) == b'=' {
                        self.punct(p, 2, ASSIGN)
                    } else {
                        self.punct(p, 1, PIPE)
                    }
                }
                A_OP => self.operator(p),
                A_HASH => {
                    self.put(p, p + 1, COMMENT_MARK);
                    self.comment(p, p + 1);
                    n
                }
                A_AT if !SOL => self.format(p),
                _ => p + 1,
            };
            debug_assert!(p > from, "the code loop stood at {from}");
        }
    }

    /// A token of `len` bytes at `p` that anything may follow.
    #[inline(always)]
    fn punct(&mut self, p: usize, len: usize, kind: u16) -> usize {
        self.put_hot(p, p + len, kind);
        self.want = W_ANY;
        p + len
    }

    /// A comment's text from `s` of the comment from `p`: it goes on past a `\` that takes the
    /// line's end, not one escaped, and past a host's quote.
    #[inline(always)]
    fn comment(&mut self, p: usize, s: usize) {
        let b = self.b;
        if s < b.len() {
            self.put(s, b.len(), COMMENT);
        }
        self.mode = M_CODE;
        if !self.eol || b.last() == Some(&b'\\') {
            let slashes = b[p..].iter().rev().take_while(|&&c| c == b'\\').count();
            if !self.eol || slashes % 2 == 1 {
                self.mode = M_COMMENT;
            }
        }
    }

    /// A `.` at `p` with no name after it but `c`.
    #[inline(never)]
    fn dot(&mut self, p: usize, c: u8) -> usize {
        match c {
            b'.' => self.punct(p, 2, DOT),
            b'0'..=b'9' if !SOL => {
                let e = self.number_end(p);
                self.punct(p, e - p, NUMBER)
            }
            // `."a field's name"`, `.[…]`, `.` alone
            _ => {
                self.put(p, p + 1, DOT);
                if c == b'"' {
                    self.want = W_ANY;
                }
                p + 1
            }
        }
    }

    /// A name at `p`: by where it stands, a word of jq's or a function's.
    #[inline(always)]
    fn name(&mut self, p: usize) -> usize {
        let b = self.b;
        let e = name_run(b, p + 1);
        let want = self.want;
        self.want = W_ANY;
        if want == W_KEY && !SOL {
            let e = qualified_end(b, e);
            self.put_hot(p, e, KEY);
            return e;
        }
        if (want == W_DEF || want == W_AS) && !SOL {
            return self.name_after(p, e, want);
        }
        if e - p >= 2 && e - p <= LONGEST {
            let w = WORDS.value(&b[p..e], &INFO);
            // `arrays::f` is a module's, whatever the module's name
            if w != 0 && !(at(b, e) == b':' && at(b, e + 1) == b':') {
                self.put_hot(p, e, w & 0xff);
                self.want = (w >> NEXT) as u8;
                return e;
            }
        }
        let e = qualified_end(b, e);
        self.put_hot(p, e, CALL);
        e
    }

    /// A name at `p..e` after `def` or `as`: any word is a function's or a module's there.
    #[inline(never)]
    fn name_after(&mut self, p: usize, e: usize, want: u8) -> usize {
        let e = qualified_end(self.b, e);
        if want == W_DEF {
            self.put(p, e, FUNCTION);
            self.want = W_HEAD;
        } else {
            self.put(p, e, NAMESPACE);
        }
        e
    }

    /// A function's parameters from `p`, to their `)` or the line's end.
    #[inline(never)]
    fn parameters(&mut self, mut p: usize) -> usize {
        let b = self.b;
        let n = b.len();
        while p < n {
            p = match ACT[usize::from(b[p])] {
                A_BLANK => p + 1,
                A_NAME | A_DOLLAR => {
                    let e = qualified_end(b, name_run(b, p + 1));
                    self.put(p, e, PARAMETER);
                    e
                }
                A_SEMI => {
                    self.put(p, p + 1, SEPARATOR);
                    p + 1
                }
                A_HASH => {
                    self.put(p, p + 1, COMMENT_MARK);
                    self.comment(p, p + 1);
                    n
                }
                A_RPAREN => return self.punct(p, 1, PAREN_END),
                // no `)` to them: the code goes on
                _ => {
                    self.want = W_ANY;
                    return p;
                }
            };
        }
        n
    }

    /// `$name` at `p`.
    #[inline(always)]
    fn variable(&mut self, p: usize) -> usize {
        let b = self.b;
        // `test($a + "…")`: the string is a regex still
        if self.want < W_REGEX {
            self.want = W_ANY;
        }
        if !starts_name(b, p + 1) {
            return p + 1;
        }
        let e = qualified_end(b, name_run(b, p + 2));
        let (mark, kind) = match b[p + 1] {
            b'E' | b'A' | b'_' if !SOL && is_own(&b[p + 1..e]) => (LANG_VAR_MARK, LANG_VAR),
            _ => (VAR_MARK, VAR),
        };
        self.put_hot(p, p + 1, mark);
        self.put_hot(p + 1, e, kind);
        e
    }

    /// `@base64` at `p`.
    #[inline(never)]
    fn format(&mut self, p: usize) -> usize {
        let e = name_run(self.b, p + 1);
        if e > p + 1 {
            self.put(p, e, FORMAT);
        }
        self.want = W_ANY;
        e
    }

    /// Where the number at `p` (a digit, or a `.` and one) ends: a fraction, whose digits may be
    /// none, and an exponent.
    #[inline(never)]
    fn number_end(&self, p: usize) -> usize {
        let b = self.b;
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

    /// An operator at `p`, the longest there.
    #[inline(always)]
    fn operator(&mut self, p: usize) -> usize {
        let b = self.b;
        let c = b[p];
        let d = at(b, p + 1);
        let (len, kind) = match c {
            b'=' if d == b'=' => (2, COMPARISON),
            b'=' => (1, ASSIGN),
            b'/' if d == b'/' => {
                if at(b, p + 2) == b'=' {
                    (3, ASSIGN)
                } else {
                    (2, LOGICAL)
                }
            }
            b'+' | b'-' | b'*' | b'/' | b'%' => {
                if d == b'=' {
                    (2, ASSIGN)
                } else {
                    if c == b'+' && self.want >= W_REGEX {
                        // `test("^" + $a + "$")`: all of it a regex
                        self.put(p, p + 1, ARITHMETIC);
                        return p + 1;
                    }
                    (1, ARITHMETIC)
                }
            }
            b'!' if d == b'=' => (2, COMPARISON),
            b'<' | b'>' => (1 + usize::from(d == b'='), COMPARISON),
            b'?' if d == b'/' && at(b, p + 2) == b'/' => (3, LOGICAL),
            b'?' => (1, OPTIONAL),
            // `!` alone is no token of jq's
            _ => {
                self.want = W_ANY;
                return p + 1;
            }
        };
        self.punct(p, len, kind)
    }

    /// A string at `p`, a regex or not by what stands before it.
    #[inline(always)]
    fn string(&mut self, p: usize) -> usize {
        let b = self.b;
        self.put_hot(p, p + 1, DQ_BEGIN);
        if self.want >= W_REGEX && !SOL && (self.want == W_REGEX || self.splits(p + 1)) {
            self.re = 0;
            return self.regex_rest(p + 1);
        }
        self.want = W_ANY;
        // the common one: closed on its line, no escape in it
        let e = find_in(b, p + 1, b.len(), *b"\"\\");
        if at(b, e) == b'"' {
            self.put_hot(p + 1, e, DQ);
            self.put_hot(e, e + 1, DQ_END);
            return e + 1;
        }
        self.string_rest(p + 1)
    }

    /// `\(` at `p`: code to its `)`.
    #[inline(always)]
    fn interp(&mut self, p: usize, regex: bool) -> usize {
        self.put_hot(p, p + 2, INTERP_BEGIN);
        self.frames = self.frames << FW | u64::from(F_INTERP);
        self.re_interp = regex;
        self.mode = M_CODE;
        self.want = W_ANY;
        p + 2
    }

    /// The `)` at `p` that closes a string's `\(`: the string goes on.
    #[inline(never)]
    fn interp_end(&mut self, p: usize) -> usize {
        self.put(p, p + 1, INTERP_END);
        self.frames >>= FW;
        self.want = W_ANY;
        if self.re_interp {
            self.re_interp = false;
            return self.regex_rest(p + 1);
        }
        self.string_rest(p + 1)
    }

    /// A string's text from `s`, to its quote, a `\(` or the line's end.
    #[inline(never)]
    fn string_rest(&mut self, s: usize) -> usize {
        let b = self.b;
        let n = b.len();
        let mut from = s;
        let mut p = s;
        self.mode = M_CODE;
        loop {
            p = find_in(b, p, n, *b"\"\\");
            match at(b, p) {
                b'"' => {
                    self.put(from, p, DQ);
                    self.put(p, p + 1, DQ_END);
                    return p + 1;
                }
                b'\\' if p + 1 < n => {
                    if b[p + 1] == b'(' {
                        self.put(from, p, DQ);
                        return self.interp(p, false);
                    }
                    let e = escape_end(b, p);
                    if e == p || SOL {
                        p += 1 + char_len(b[p + 1]);
                        continue;
                    }
                    self.put(from, p, DQ);
                    self.put(p, e, ESCAPE);
                    p = e;
                    from = e;
                }
                // a string takes the lines' ends in it
                _ => {
                    self.put(from, n, DQ);
                    self.mode = M_STRING;
                    return n;
                }
            }
        }
    }

    /// Whether the string whose text starts at `s` is `split`'s regex: a second argument follows
    /// it on its line.
    #[inline(never)]
    fn splits(&self, s: usize) -> bool {
        let b = self.b;
        let mut p = s;
        loop {
            p = find_in(b, p, b.len(), *b"\"\\");
            match at(b, p) {
                b'"' => return after_blanks(b, p + 1).1 == b';',
                b'\\' if at(b, p + 1) != b'(' => p += 2,
                _ => return false,
            }
        }
    }

    /// A regex's text from `s`, to its string's quote, a `\(` or the line's end.
    #[inline(never)]
    fn regex_rest(&mut self, s: usize) -> usize {
        let b = self.b;
        let n = b.len();
        self.mode = M_CODE;
        let mut e = s;
        loop {
            e = find_in(b, e, n, *b"\"\\");
            match at(b, e) {
                b'"' => {
                    self.regex_text(s, e);
                    self.put(e, e + 1, DQ_END);
                    // `"^" + $a`: its string's want stays
                    if self.want < W_REGEX {
                        self.want = W_ANY;
                    }
                    self.re = 0;
                    return e + 1;
                }
                b'\\' if e + 1 < n => {
                    if b[e + 1] == b'(' {
                        self.regex_text(s, e);
                        return self.interp(e, true);
                    }
                    e += 2;
                }
                _ => {
                    self.regex_text(s, n);
                    self.mode = M_REGEX;
                    return n;
                }
            }
        }
    }

    /// `b[s..e]`, a regex's text ([`crate::regex`], Perl's dialect), from [`Scan::re`] on, the
    /// string's own escapes in it.
    #[inline(never)]
    fn regex_text(&mut self, s: usize, e: usize) {
        let line = &self.b[..e];
        let embed = regex::Embed {
            dialect: regex::Dialect::Perl,
            cooked: true,
            yields: &COOKED,
            stop: |_, _, _| false,
            arg: 0,
            escape: escape_end,
            top_only: false,
            continues: false,
            base: RE_BASE,
            text: DQ,
        };
        let (mut at, mut q) = (s, s);
        while q < e {
            // the string's own escape, but a `\\`, which is the regex's `\`
            let r = escape_end(line, q);
            if line[q] == b'\\' && r > q && line[q + 1] != b'\\' {
                self.put(at, q, DQ);
                self.put(q, r, ESCAPE);
                (q, at) = (r, r);
                continue;
            }
            self.k.close(self.out);
            let r = regex::embedded(line, q, self.re, &embed, &mut at, self.out);
            self.k.reopen(self.out, self.b.len() / 3 + 16);
            let Some((r, t)) = r else {
                break;
            };
            self.re = t & RE_STATE;
            q = if r > q { r } else { q + char_len(line[q]) };
        }
        self.put(at, e, DQ);
    }
}

/// Whether `$name` is one jq sets itself.
fn is_own(name: &[u8]) -> bool {
    matches!(name, b"ENV" | b"ARGS" | b"__loc__" | b"__prog_args")
}
