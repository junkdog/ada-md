//! Zig, and ZON, on a scanner of ada's own (X-173), from a floor probe (the same files built with
//! `ADA_PARSE_X173_SOL`): one loop over a line's bytes, a byte's action one load from a table
//! ([`ACT`]), a name read once and looked up once in one table of every word ([`WORDS`]), the
//! previous significant token in a byte ([`Scan::prev`]), and frames only for what nests
//! ([`Scan::frames`], five bits a level): what a `{` opened (a block, a literal, a container's
//! body, an error set) and what a `(` did (a condition, parameters, a type's arguments, a call
//! that takes a format string or SQL). Zig's tokens never run past a line and a line's end means
//! nothing to its grammar, so the scan has no mode, and what the last token left carries over the
//! line's end as it stands.
//!
//! Zig's reading where bat's grammar has none or derails: a `"…"` or `'…'` ends with its line
//! (bat runs an open one on to the file's end); operators by Zig's longest match (`=>`, `++`,
//! `*|`, `<<|=`); a type wherever the grammar has one ([`Scan::ty`]: after a parameter's, a
//! field's or a declaration's `:`, after the parameters), the primitive types everywhere (bat's
//! `u8` is plain as an argument); `callconv`, `addrspace` as modifiers; a container's head past
//! `extern` and `packed`; a field told from a label by the frame it stands in; `//!` a
//! documentation comment and `////` none; `_` a name, not a number; `.x` an enum literal only
//! where an operand starts. `async`, `await`, `usingnamespace` (gone from the language) and
//! `bitpack` (new in it) are keywords only where they stand as one.
//!
//! A format string's placeholders are read in the strings that `std.fmt`'s and `std.log`'s calls
//! take, and in any string that arguments (`, .{`) follow; SQL ([`crate::sql`]) in a SQLite's or
//! PostgreSQL's driver's calls, where the string starts as a statement.

#[cfg(test)]
mod tests;
mod text;

use crate::emit::{Rules, Run, Runs, Sink, Spans};
use crate::prim::{char_len, name_run};
use crate::sql;
use crate::words::{Words, text_len};
use crate::{Out, State};

/// The floor probe (X-173's `sol`): every word its table leaf, a call and a capitalized name
/// their own, no type position, field, label, literal, placeholder or SQL read.
const SOL: bool = option_env!("ADA_PARSE_X173_SOL").is_some();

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
    COMMENT = "comment.line.zig",
    DOC = "comment.line.documentation.zig",
    // a string's leaves, four a kind: its text, then `ESCAPE`, `INVALID` and `PLACEHOLDER` past it
    STR_DOUBLE = "string.quoted.double.zig",
    _DOUBLE_ESCAPE = "string.quoted.double.zig constant.character.escape.zig",
    _DOUBLE_INVALID = "string.quoted.double.zig invalid.illegal.character.zig",
    _DOUBLE_PLACEHOLDER = "string.quoted.double.zig constant.other.placeholder.zig",
    STR_SINGLE = "string.quoted.single.zig",
    _SINGLE_ESCAPE = "string.quoted.single.zig constant.character.escape.zig",
    _SINGLE_INVALID = "string.quoted.single.zig invalid.illegal.character.zig",
    STR_LINE = "string.quoted.other.zig",
    _LINE_ESCAPE = "string.quoted.other.zig constant.character.escape.zig",
    _LINE_INVALID = "string.quoted.other.zig invalid.illegal.character.zig",
    _LINE_PLACEHOLDER = "string.quoted.other.zig constant.other.placeholder.zig",
    // keywords
    CONTROL = "keyword.control.zig",
    CONDITIONAL = "keyword.control.conditional.zig",
    ASYNC = "keyword.control.async.zig",
    IMPORT = "keyword.control.import.zig",
    USING = "keyword.other.usingnamespace.zig",
    WORD_OP = "keyword.operator.word.zig",
    MODIFIER = "storage.modifier.zig",
    FN = "storage.type.function.zig",
    STRUCT = "storage.type.struct.zig",
    ENUM = "storage.type.enum.zig",
    UNION = "storage.type.union.zig",
    ERROR = "storage.type.error.zig",
    TEST = "storage.type.test.zig",
    // types, literals and names
    TYPE = "storage.type.zig",
    LANGUAGE = "constant.language.zig",
    ENUM_LITERAL = "constant.language.enum.zig",
    INTEGER = "constant.numeric.integer.zig",
    HEX = "constant.numeric.integer.hexadecimal.zig",
    OCTAL = "constant.numeric.integer.octal.zig",
    BINARY = "constant.numeric.integer.binary.zig",
    FLOAT = "constant.numeric.float.zig",
    HEX_FLOAT = "constant.numeric.float.hexadecimal.zig",
    SUPPORT = "support.function.zig",
    CALL = "variable.function.zig",
    VARIABLE = "variable.zig",
    CONSTANT = "variable.constant.zig",
    MEMBER = "variable.other.member.zig",
    PARAM = "variable.parameter.zig",
    // a capitalized name where it's referred to
    TYPE_NAME = "entity.name.type.zig",
    ERROR_NAME = "entity.name.error.zig",
    LABEL = "entity.name.label.zig",
    // definitions, each a scope no reference has: `o` lists them
    FN_NAME = "entity.name.function.zig",
    ALIAS_NAME = "entity.name.type.alias.zig",
    STRUCT_NAME = "entity.name.struct.zig",
    ENUM_NAME = "entity.name.enum.zig",
    UNION_NAME = "entity.name.union.zig",
    ERROR_SET_NAME = "entity.name.error.set.zig",
    FIELD = "variable.other.member.declaration.zig",
    // operators and punctuation
    ASSIGN = "keyword.operator.assignment.zig",
    ARITH = "keyword.operator.arithmetic.zig",
    LOGICAL = "keyword.operator.logical.zig",
    BITWISE = "keyword.operator.bitwise.zig",
    OTHER_OP = "keyword.operator.other.zig",
    SEPARATOR = "punctuation.separator.zig",
    TERMINATOR = "punctuation.terminator.zig",
    ACCESSOR = "punctuation.accessor.zig",
    PAREN_OPEN = "punctuation.section.parens.begin.zig",
    PAREN_CLOSE = "punctuation.section.parens.end.zig",
    BRACE_OPEN = "punctuation.section.braces.begin.zig",
    BRACE_CLOSE = "punctuation.section.braces.end.zig",
}

/// SQL's kinds in a `"…"` string, then in a `\\` line.
const SQL_BASE: u16 = 64;
const _: () = assert!(LEAVES.len() <= SQL_BASE as usize);

/// The scopes under `source.zig` a kind carries, outermost first.
pub fn scopes(kind: u16) -> Vec<&'static str> {
    if kind >= SQL_BASE {
        let text = match (kind - SQL_BASE) / sql::KINDS as u16 {
            0 => STR_DOUBLE,
            1 => STR_LINE,
            _ => return Vec::new(),
        };
        let mut out = scopes(text);
        out.extend(sql::scopes((kind - SQL_BASE) % sql::KINDS as u16));
        return out;
    }
    LEAVES.get(usize::from(kind)).map_or_else(Vec::new, |l| {
        l.split(' ').filter(|s| !s.is_empty()).collect()
    })
}

// A byte's action ([`ACT`]).
const A_OTHER: u8 = 0;
const A_SPACE: u8 = 1;
const A_NAME: u8 = 2;
const A_DIGIT: u8 = 3;
const A_QUOTE: u8 = 4;
const A_CHAR: u8 = 5;
const A_BACKSLASH: u8 = 6;
const A_SLASH: u8 = 7;
const A_DOT: u8 = 8;
/// `+-*%&|^<>=!~?`: an operator.
const A_OP: u8 = 9;
const A_LPAREN: u8 = 10;
const A_RPAREN: u8 = 11;
const A_LBRACE: u8 = 12;
const A_RBRACE: u8 = 13;
const A_LBRACKET: u8 = 14;
const A_RBRACKET: u8 = 15;
const A_COMMA: u8 = 16;
const A_SEMI: u8 = 17;
const A_COLON: u8 = 18;
const A_AT: u8 = 19;
/// A byte past ASCII: none outside Zig's strings and comments, so a character of its own.
const A_WIDE: u8 = 20;

static ACT: [u8; 256] = {
    let mut t = [A_WIDE; 256];
    let mut c = 0;
    while c < 128 {
        let b = c as u8;
        t[c] = match b {
            b' ' | b'\t' | b'\r' | 0x0b | 0x0c => A_SPACE,
            b'a'..=b'z' | b'A'..=b'Z' | b'_' => A_NAME,
            b'0'..=b'9' => A_DIGIT,
            b'"' => A_QUOTE,
            b'\'' => A_CHAR,
            b'\\' => A_BACKSLASH,
            b'/' => A_SLASH,
            b'.' => A_DOT,
            b'+' | b'-' | b'*' | b'%' | b'&' | b'|' | b'^' | b'<' | b'>' | b'=' | b'!' | b'~'
            | b'?' => A_OP,
            b'(' => A_LPAREN,
            b')' => A_RPAREN,
            b'{' => A_LBRACE,
            b'}' => A_RBRACE,
            b'[' => A_LBRACKET,
            b']' => A_RBRACKET,
            b',' => A_COMMA,
            b';' => A_SEMI,
            b':' => A_COLON,
            b'@' => A_AT,
            _ => A_OTHER,
        };
        c += 1;
    }
    t
};

// What a word is ([`WORDS`], [`INFO`]): its leaf in the low byte, what it does in the next bits.
const W_ACTION: u16 = 0x1f << 8;
/// A keyword an operand or a block follows.
const W_OP: u16 = 1 << 8;
/// A modifier before a declaration, a parameter or a loop: what may follow it is what might
/// have stood in its place.
const W_KEEP: u16 = 2 << 8;
/// `const`: a declaration's where a statement starts, else a pointer's.
const W_CONST: u16 = 3 << 8;
const W_VAR: u16 = 4 << 8;
/// `if`, `while`, `for`, `switch`: the `(` after it a condition's.
const W_COND: u16 = 5 << 8;
/// `break`, `continue`: a `:` after it a label's.
const W_BREAK: u16 = 6 << 8;
const W_FN: u16 = 7 << 8;
/// `struct`, `opaque`: the next `{` opens a container's body.
const W_STRUCT: u16 = 8 << 8;
/// `enum`, `union`: as [`W_STRUCT`], a name alone in it a field too.
const W_ENUM: u16 = 9 << 8;
const W_ERROR: u16 = 10 << 8;
const W_TEST: u16 = 11 << 8;
/// `unreachable`: a value.
const W_VALUE: u16 = 12 << 8;
/// `async`, `await`, `usingnamespace`, `bitpack`: a keyword before another word, a name
/// elsewhere (`io.async(`, `future.await(io)`).
const W_SOFT: u16 = 13 << 8;
/// The last action of a keyword; a name's follow ([`Scan::ident`] reads the word).
const W_KEYWORDS: u16 = W_SOFT;
/// A call that takes a format string (`print(`, `allocPrint(`).
const W_FMT: u16 = 14 << 8;
/// One only after a `.` (`log.err(`).
const W_FMT_DOT: u16 = 15 << 8;
/// A SQL driver's method, after a `.` (`db.exec(`).
const W_SQL_DOT: u16 = 16 << 8;
/// SQLite's or libpq's function (`sqlite3_exec(`).
const W_SQL: u16 = 17 << 8;

/// The words, each with what it is.
const WORD_LIST: &[(&[u8], u16)] = &[
    (b"return", W_OP | CONTROL),
    (b"defer", W_OP | CONTROL),
    (b"errdefer", W_OP | CONTROL),
    (b"asm", W_OP | CONTROL),
    (b"for", W_COND | CONTROL),
    (b"while", W_COND | CONTROL),
    (b"break", W_BREAK | CONTROL),
    (b"continue", W_BREAK | CONTROL),
    (b"unreachable", W_VALUE | CONTROL),
    (b"if", W_COND | CONDITIONAL),
    (b"switch", W_COND | CONDITIONAL),
    (b"else", W_OP | CONDITIONAL),
    (b"try", W_OP | CONDITIONAL),
    (b"catch", W_OP | CONDITIONAL),
    (b"orelse", W_OP | CONDITIONAL),
    (b"suspend", W_OP | ASYNC),
    (b"resume", W_OP | ASYNC),
    (b"nosuspend", W_OP | ASYNC),
    (b"async", W_SOFT | ASYNC),
    (b"await", W_SOFT | ASYNC),
    (b"usingnamespace", W_SOFT | USING),
    (b"and", W_OP | WORD_OP),
    (b"or", W_OP | WORD_OP),
    (b"const", W_CONST | MODIFIER),
    (b"var", W_VAR | MODIFIER),
    (b"pub", W_KEEP | MODIFIER),
    (b"inline", W_KEEP | MODIFIER),
    (b"noinline", W_KEEP | MODIFIER),
    (b"extern", W_KEEP | MODIFIER),
    (b"export", W_KEEP | MODIFIER),
    (b"comptime", W_KEEP | MODIFIER),
    (b"threadlocal", W_KEEP | MODIFIER),
    (b"noalias", W_KEEP | MODIFIER),
    (b"packed", W_KEEP | MODIFIER),
    (b"bitpack", W_SOFT | MODIFIER),
    (b"volatile", W_OP | MODIFIER),
    (b"allowzero", W_OP | MODIFIER),
    (b"align", W_OP | MODIFIER),
    (b"addrspace", W_OP | MODIFIER),
    (b"callconv", W_OP | MODIFIER),
    (b"linksection", W_OP | MODIFIER),
    (b"fn", W_FN | FN),
    (b"struct", W_STRUCT | STRUCT),
    (b"opaque", W_STRUCT | TYPE),
    (b"enum", W_ENUM | ENUM),
    (b"union", W_ENUM | UNION),
    (b"error", W_ERROR | ERROR),
    (b"test", W_TEST | TEST),
    // the primitive types and values: names, so a field or a member may have one of them
    (b"anyframe", TYPE),
    (b"anytype", TYPE),
    (b"anyerror", TYPE),
    (b"anyopaque", TYPE),
    (b"bool", TYPE),
    (b"comptime_float", TYPE),
    (b"comptime_int", TYPE),
    (b"f16", TYPE),
    (b"f32", TYPE),
    (b"f64", TYPE),
    (b"f80", TYPE),
    (b"f128", TYPE),
    (b"isize", TYPE),
    (b"usize", TYPE),
    (b"noreturn", TYPE),
    (b"type", TYPE),
    (b"void", TYPE),
    (b"c_char", TYPE),
    (b"c_short", TYPE),
    (b"c_ushort", TYPE),
    (b"c_int", TYPE),
    (b"c_uint", TYPE),
    (b"c_long", TYPE),
    (b"c_ulong", TYPE),
    (b"c_longlong", TYPE),
    (b"c_ulonglong", TYPE),
    (b"c_longdouble", TYPE),
    (b"true", LANGUAGE),
    (b"false", LANGUAGE),
    (b"null", LANGUAGE),
    (b"undefined", LANGUAGE),
    // the builtins that bring in other files
    (b"@import", IMPORT),
    (b"@embedFile", IMPORT),
    (b"@cImport", IMPORT),
    (b"@cInclude", IMPORT),
    (b"@cDefine", IMPORT),
    (b"@cUndef", IMPORT),
    // `std.fmt`'s, `std.Io.Writer`'s and `std.debug`'s calls that take a format string
    (b"print", W_FMT),
    (b"printSentinel", W_FMT),
    (b"allocPrint", W_FMT),
    (b"allocPrintZ", W_FMT),
    (b"allocPrintSentinel", W_FMT),
    (b"bufPrint", W_FMT),
    (b"bufPrintZ", W_FMT),
    (b"bufPrintSentinel", W_FMT),
    (b"comptimePrint", W_FMT),
    (b"expectFmt", W_FMT),
    (b"fatal", W_FMT),
    (b"panic", W_FMT),
    (b"format", W_FMT_DOT),
    // `std.log`'s
    (b"err", W_FMT_DOT),
    (b"warn", W_FMT_DOT),
    (b"info", W_FMT_DOT),
    (b"debug", W_FMT_DOT),
    // zig-sqlite's, zqlite's, pg.zig's and fridge's methods
    (b"exec", W_SQL_DOT),
    (b"execAll", W_SQL_DOT),
    (b"execAlloc", W_SQL_DOT),
    (b"execDynamic", W_SQL_DOT),
    (b"execMulti", W_SQL_DOT),
    (b"execNoArgs", W_SQL_DOT),
    (b"execOpts", W_SQL_DOT),
    (b"execSql", W_SQL_DOT),
    (b"prepare", W_SQL_DOT),
    (b"prepareDynamic", W_SQL_DOT),
    (b"prepareWithDiags", W_SQL_DOT),
    (b"query", W_SQL_DOT),
    (b"queryOpts", W_SQL_DOT),
    (b"raw", W_SQL_DOT),
    (b"row", W_SQL_DOT),
    (b"rowOpts", W_SQL_DOT),
    (b"rowUnsafe", W_SQL_DOT),
    (b"rowUnsafeOpts", W_SQL_DOT),
    (b"rows", W_SQL_DOT),
    (b"one", W_SQL_DOT),
    (b"oneAlloc", W_SQL_DOT),
    (b"oneDynamic", W_SQL_DOT),
    // the C libraries'
    (b"sqlite3_exec", W_SQL),
    (b"sqlite3_prepare", W_SQL),
    (b"sqlite3_prepare_v2", W_SQL),
    (b"sqlite3_prepare_v3", W_SQL),
    (b"PQexec", W_SQL),
    (b"PQexecParams", W_SQL),
    (b"PQprepare", W_SQL),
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
static WORDS: Words<512, N, { text_len(&WORD_TEXT) }> = Words::new(&WORD_TEXT);
/// A word's leaf and action by its id; 0 for none.
static INFO: [u16; N + 1] = {
    let mut t = [0u16; N + 1];
    let mut i = 0;
    while i < N {
        t[i + 1] = WORD_LIST[i].1;
        i += 1;
    }
    t
};

// The frames, five bits a level in [`Scan::frames`]: what opened it, and [`F_TYPE`]. 0 is none
// (the file's level, a container's too, or a level lost past [`LEVELS`]).
/// `{` … `}` of statements, or of a switch's prongs.
const F_BLOCK: u8 = 1;
/// `.{` … `}`, `T{` … `}`: a literal.
const F_INIT: u8 = 2;
/// A struct's or an opaque's body.
const F_STRUCT: u8 = 3;
/// An enum's or a union's body.
const F_ENUM: u8 = 4;
/// `error{` … `}`.
const F_ERRORS: u8 = 5;
/// `(` … `)`.
const F_PAREN: u8 = 6;
/// An `if`'s, a loop's or a `switch`'s: an operand follows it.
const F_COND: u8 = 7;
/// A function's or a function type's parameters.
const F_PARAMS: u8 = 8;
/// The arguments of a type's call (`x: ArrayList(u8)`).
const F_TYPE_ARGS: u8 = 9;
/// The arguments of a call that takes a format string.
const F_FMT: u8 = 10;
/// The arguments of a SQL driver's call ([`Scan::sqls`] the argument's state).
const F_SQL: u8 = 11;
/// `[` … `]`.
const F_BRACKET: u8 = 12;
/// What opened a frame, without its [`F_TYPE`].
const F_KIND: u8 = 0xf;
/// The frame was opened in a type, which goes on where it closes (`[4]u8`, `align(4) T`).
const F_TYPE: u8 = 16;
/// The bits of a level.
const FW: u32 = 5;
const FMASK: u128 = (1 << FW) - 1;
/// The levels [`Scan::frames`] holds.
const LEVELS: u8 = 25;

/// Whether a frame of `kind` is closed by `)`.
#[inline(always)]
const fn is_paren(kind: u8) -> bool {
    matches!(kind, F_PAREN..=F_SQL)
}

/// Whether a frame of `kind` is closed by `}`.
#[inline(always)]
const fn is_brace(kind: u8) -> bool {
    matches!(kind, F_BLOCK..=F_ERRORS)
}

// What the previous significant token was ([`Scan::prev`], four bits of [`State::arg`]).
/// A statement's, a prong's or a container's member's start.
const P_START: u8 = 0;
/// An operator, `(`, `[`, a keyword: an operand may start.
const P_OP: u8 = 1;
/// A value's or a type's end: a name, a literal, `)`, `]`.
const P_VALUE: u8 = 2;
/// A value's `.`: its member's name follows.
const P_DOT: u8 = 3;
/// `const`, `var`: the declared name follows.
const P_DECL: u8 = 4;
/// A declared variable's, a field's or a parameter's name: a `:` after it starts its type.
const P_NAMED: u8 = 5;
/// A parameter's start.
const P_PARAM: u8 = 6;
/// `fn`.
const P_FN: u8 = 7;
/// A function's name.
const P_FN_NAME: u8 = 8;
/// `break`, `continue`.
const P_BREAK: u8 = 9;
/// A `break`'s or a `continue`'s `:`.
const P_LABEL: u8 = 10;
/// `if`, `while`, `for`, `switch`.
const P_COND: u8 = 11;
/// A `:` that starts no type: a label's, a loop's continue expression's.
const P_COLON: u8 = 12;
/// `error` before a `.`.
const P_ERROR: u8 = 13;
/// `error.`, and where an error set's name starts.
const P_ERROR_NAME: u8 = 14;
/// A `.` where an operand starts, before a `{`.
const P_LITERAL: u8 = 15;

// Whether the scan stands in a type ([`Scan::ty`]).
const T_NONE: u8 = 0;
/// In a type: every name in it is one, with the namespaces before it.
const T_TYPE: u8 = 1;
/// In a type's call's arguments: the capitalized names and the calls are types.
const T_ARGS: u8 = 2;

// What a SQL call's argument is ([`Scan::sqls`]).
/// Not read yet.
const S_NEW: u8 = 0;
/// SQL: its first string starts as a statement.
const S_SQL: u8 = 1;
const S_OTHER: u8 = 2;

/// Lex `b`, a line of Zig without its `\n`, from `state`.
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

/// A block of Zig on one scan opened from `state` ([`crate::Carry`]).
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
    /// What each open frame is ([`F_BLOCK`]…), five bits a level, the innermost lowest; past
    /// [`LEVELS`] the outer ones are lost.
    frames: u128,
    /// How many frames are open, up to 255.
    depth: u8,
    /// The previous significant token ([`P_START`]…).
    prev: u8,
    /// Whether the scan stands in a type ([`T_NONE`]…).
    ty: u8,
    /// The frame the next `{` opens, where a word before it said so: a container's, an error
    /// set's, a test's block; 0 for none.
    head: u8,
    /// The innermost SQL call's argument ([`S_NEW`]…).
    sqls: u8,
    /// SQL's context between the `\\` lines of one string.
    ctx: u8,
    /// What the `(` right after the last name opens ([`F_FMT`], [`F_SQL`]), or 0: never set
    /// past it.
    call: u8,
    /// What SQL's scan keeps between the host's turns on a line.
    sql: sql::Embedded,
    k: K,
    out: &'b mut Out<'c>,
}

/// The first byte at or past `p` that isn't a blank, or the line's end.
#[inline(always)]
fn skip_blanks(b: &[u8], mut p: usize) -> usize {
    while p < b.len() && matches!(b[p], b' ' | b'\t') {
        p += 1;
    }
    p
}

/// The byte at `p`, `\n` at the line's end.
#[inline(always)]
fn at(b: &[u8], p: usize) -> u8 {
    b.get(p).copied().unwrap_or(b'\n')
}

/// Whether `c` starts a name.
#[inline(always)]
const fn is_name_start(c: u8) -> bool {
    c.is_ascii_alphabetic() || c == b'_'
}

/// Whether `name` is an integer type's: `u8`, `i32`, any width.
#[inline(always)]
fn is_int_type(name: &[u8]) -> bool {
    matches!(name[0], b'i' | b'u') && name.len() > 1 && name[1..].iter().all(u8::is_ascii_digit)
}

/// Whether a capitalized name is a constant's by its look: two letters or more and none small,
/// or a `_` in it (`IID_IUnknown`), which Zig's types have none of.
#[inline(always)]
fn is_constant(name: &[u8]) -> bool {
    name.len() > 1 && (!name.iter().any(u8::is_ascii_lowercase) || name.contains(&b'_'))
}

/// Where the members after the name that ends at `e` end (`std.mem.Allocator` from `std`), and
/// where the last one starts.
#[inline(always)]
fn path_end(b: &[u8], p: usize, mut e: usize) -> (usize, usize) {
    let mut last = p;
    while at(b, e) == b'.' && is_name_start(at(b, e + 1)) {
        last = e + 1;
        e = name_run(b, last);
    }
    (last, e)
}

/// The kind of a declared name by what its `=`, at `p`, assigns: a container past `extern` and
/// `packed`, an error set, or 0.
fn container(b: &[u8], p: usize) -> u16 {
    let mut p = skip_blanks(b, p + 1);
    loop {
        if !matches!(at(b, p), b's' | b'e' | b'u' | b'o' | b'p' | b'b') {
            return 0;
        }
        let e = name_run(b, p);
        match &b[p..e] {
            b"extern" | b"packed" | b"bitpack" => p = skip_blanks(b, e),
            b"struct" => return STRUCT_NAME,
            b"opaque" => return ALIAS_NAME,
            b"enum" => return ENUM_NAME,
            b"union" => return UNION_NAME,
            b"error" if at(b, skip_blanks(b, e)) == b'{' => return ERROR_SET_NAME,
            _ => return 0,
        }
    }
}

/// Whether the `=` at `p` gives `name` what is defined elsewhere, so `o` doesn't list it: a file
/// (`@import(…)`), `@This()`, or a member of the same name (`std.mem.Allocator`).
fn brings_in(b: &[u8], name: &[u8], p: usize) -> bool {
    let mut p = skip_blanks(b, p + 1);
    if at(b, p) == b'@' {
        return matches!(&b[p..name_run(b, p + 1)], b"@import" | b"@This");
    }
    let mut member = false;
    loop {
        let e = name_run(b, p);
        match at(b, e) {
            b'.' if e > p => p = e + 1,
            b';' => return member && &b[p..e] == name,
            _ => return false,
        }
        member = true;
    }
}

/// Whether what follows a name's `:` at `p` is what a label names: a block, a loop, a `switch`.
fn labels(b: &[u8], p: usize) -> bool {
    let q = skip_blanks(b, p + 1);
    at(b, q) == b'{'
        || matches!(
            &b[q..name_run(b, q)],
            b"while" | b"for" | b"switch" | b"inline"
        )
}

impl<'b, 'c, K: Sink> Scan<'b, 'c, K> {
    #[inline(always)]
    fn new(b: &'b [u8], out: &'b mut Out<'c>, k: K) -> Self {
        Scan {
            b,
            frames: 0,
            depth: 0,
            prev: P_START,
            ty: T_NONE,
            head: 0,
            sqls: S_NEW,
            ctx: 0,
            call: 0,
            sql: sql::Embedded {
                is_end: usize::MAX,
                at: 0,
            },
            k,
            out,
        }
    }

    /// The scan's fields from `state`: the frames in its levels and the first two withs, SQL's
    /// context in the next, the small fields in [`State::arg`].
    #[inline(always)]
    fn load(&mut self, state: &State) {
        let mut w = [0u8; 16];
        w[..14].copy_from_slice(&state.levels);
        w[14] = state.withs[0];
        w[15] = state.withs[1];
        self.frames = u128::from_le_bytes(w);
        self.depth = state.depth;
        self.ctx = state.withs[2];
        let a = state.arg;
        self.prev = (a & 0xf) as u8;
        self.ty = (a >> 4 & 3) as u8;
        self.sqls = (a >> 6 & 3) as u8;
        self.head = (a >> 8 & 7) as u8;
    }

    /// The state the scan's last line left: every field as it is, so a block lexes as its lines
    /// do one at a time.
    #[inline(always)]
    fn state(&self) -> State {
        let w = self.frames.to_le_bytes();
        let mut s = State::default();
        s.levels.copy_from_slice(&w[..14]);
        s.withs[0] = w[14];
        s.withs[1] = w[15];
        s.withs[2] = self.ctx;
        s.depth = self.depth;
        s.arg = u16::from(self.prev)
            | u16::from(self.ty) << 4
            | u16::from(self.sqls) << 6
            | u16::from(self.head) << 8;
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

    /// What opened the innermost frame, 0 for none.
    #[inline(always)]
    fn top(&self) -> u8 {
        self.frames as u8 & F_KIND
    }

    /// A frame of `kind` opened where the scan stands. The levels past [`LEVELS`] go, as
    /// [`State`] holds none of them.
    #[inline(always)]
    fn push(&mut self, kind: u8) {
        let f = if self.ty == T_NONE {
            kind
        } else {
            kind | F_TYPE
        };
        self.frames = (self.frames << FW | u128::from(f)) & ((1 << (FW * LEVELS as u32)) - 1);
        self.depth = self.depth.saturating_add(1);
    }

    /// The innermost frame closed: what opened it, and the type it was opened in gone on with.
    #[inline(always)]
    fn pop(&mut self) -> u8 {
        let f = (self.frames & FMASK) as u8;
        self.frames >>= FW;
        self.depth = self.depth.saturating_sub(1);
        self.ty = if f & F_TYPE != 0 { T_TYPE } else { T_NONE };
        f & F_KIND
    }

    /// The line; its code out of line where `SHARED` ([`Scan::code_shared`]).
    #[inline(always)]
    fn lex_line<const SHARED: bool>(&mut self) {
        if SHARED {
            self.code_shared();
        } else {
            self.code();
        }
    }

    /// [`Scan::code`] out of line: on the run sink, one copy that the line API and a block's
    /// lines share; on the span sink, which ada doesn't hold, inlined.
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
                A_NAME => self.name(p),
                A_DIGIT => self.number(p),
                A_QUOTE => self.string(p),
                A_CHAR => self.character(p),
                A_BACKSLASH => {
                    if at(b, p + 1) == b'\\' {
                        self.string_line(p)
                    } else {
                        p + 1
                    }
                }
                A_SLASH => match at(b, p + 1) {
                    b'/' => self.comment(p),
                    b'=' => self.op_token(p, 2, ASSIGN),
                    _ => self.op_token(p, 1, ARITH),
                },
                A_DOT => self.dot(p),
                A_OP => self.op(p),
                A_LPAREN => self.lparen(p),
                A_RPAREN => self.rparen(p),
                A_LBRACE => self.lbrace(p),
                A_RBRACE => self.rbrace(p),
                A_LBRACKET => {
                    self.push(F_BRACKET);
                    self.ty = T_NONE;
                    self.prev = P_OP;
                    p + 1
                }
                A_RBRACKET => self.rbracket(p),
                A_COMMA => self.comma(p),
                A_SEMI => {
                    self.put_hot(p, p + 1, TERMINATOR);
                    self.prev = P_START;
                    self.ty = T_NONE;
                    self.head = 0;
                    p + 1
                }
                A_COLON => {
                    self.put_hot(p, p + 1, SEPARATOR);
                    self.prev = match self.prev {
                        P_NAMED => {
                            self.ty = T_TYPE;
                            P_OP
                        }
                        P_BREAK => P_LABEL,
                        _ => P_COLON,
                    };
                    p + 1
                }
                A_AT => self.builtin(p),
                A_WIDE => p + char_len(c).min(n - p),
                _ => p + 1,
            };
            debug_assert!(p > from, "Zig's code loop stood at {from}");
        }
    }

    /// `n` bytes at `p` an operator of `kind`.
    #[inline(always)]
    fn op_token(&mut self, p: usize, n: usize, kind: u16) -> usize {
        self.put_hot(p, p + n, kind);
        self.prev = P_OP;
        p + n
    }

    /// An operator at `p`, by Zig's longest match: the wrapping (`+%`) and saturating (`+|`)
    /// ones and their assignments among them.
    #[inline(always)]
    fn op(&mut self, p: usize) -> usize {
        let b = self.b;
        let c = b[p];
        let c1 = at(b, p + 1);
        let (n, kind) = match c {
            b'=' => {
                let (n, kind) = match c1 {
                    b'=' => (2, LOGICAL),
                    b'>' => (2, OTHER_OP),
                    _ => (1, ASSIGN),
                };
                if kind != LOGICAL {
                    self.ty = T_NONE;
                }
                (n, kind)
            }
            b'!' => (1 + usize::from(c1 == b'='), LOGICAL),
            b'?' => (1, OTHER_OP),
            b'~' => (1, BITWISE),
            b'|' if c1 == b'|' => (2, OTHER_OP),
            b'-' if c1 == b'>' => (2, OTHER_OP),
            b'<' | b'>' if c1 == c => {
                let mut n = 2;
                if c == b'<' && at(b, p + 2) == b'|' {
                    n = 3;
                }
                if at(b, p + n) == b'=' {
                    (n + 1, ASSIGN)
                } else {
                    (n, BITWISE)
                }
            }
            b'<' | b'>' => (1 + usize::from(c1 == b'='), LOGICAL),
            b'&' | b'|' | b'^' if c1 == b'=' => (2, ASSIGN),
            b'&' | b'|' | b'^' => (1, BITWISE),
            // `+`, `-`, `*`, `%`
            _ => match c1 {
                b'=' => (2, ASSIGN),
                b'%' | b'|' if c != b'%' => {
                    if at(b, p + 2) == b'=' {
                        (3, ASSIGN)
                    } else {
                        (2, ARITH)
                    }
                }
                _ if c1 == c && matches!(c, b'+' | b'*') => (2, ARITH),
                _ => (1, ARITH),
            },
        };
        self.op_token(p, n, kind)
    }

    /// `.` at `p`: a range's dots, a pointer's `.*`, an optional's `.?`, a member's accessor, or,
    /// where an operand starts, a literal's: an enum's (`.foo`), a field's name in a struct's
    /// (`.x = 1`), a declaration's call (`.init(…)`), or `.{`.
    #[inline(always)]
    fn dot(&mut self, p: usize) -> usize {
        let b = self.b;
        let c1 = at(b, p + 1);
        let value = matches!(self.prev, P_VALUE | P_NAMED);
        match c1 {
            b'.' => {
                let n = 2 + usize::from(at(b, p + 2) == b'.');
                return self.op_token(p, n, OTHER_OP);
            }
            b'*' => {
                self.put_hot(p, p + 2, OTHER_OP);
                self.prev = P_VALUE;
                return p + 2;
            }
            b'?' if value => {
                self.put_hot(p, p + 2, OTHER_OP);
                self.prev = P_VALUE;
                return p + 2;
            }
            _ => {}
        }
        if SOL || value {
            self.prev = P_DOT;
            return p + 1;
        }
        if self.prev == P_ERROR {
            self.put_hot(p, p + 1, ACCESSOR);
            self.prev = P_ERROR_NAME;
            return p + 1;
        }
        self.literal(p, c1)
    }

    /// A `.` where an operand starts, `c1` after it ([`Scan::dot`]).
    #[inline(always)]
    fn literal(&mut self, p: usize, c1: u8) -> usize {
        let b = self.b;
        let e = if is_name_start(c1) {
            name_run(b, p + 1)
        } else if c1 == b'@' && at(b, p + 2) == b'"' {
            text::quoted_end(b, p + 2)
        } else {
            self.prev = P_LITERAL;
            return p + 1;
        };
        if at(b, e) == b'(' {
            self.put_hot(p + 1, e, CALL);
            self.prev = P_VALUE;
            return e;
        }
        let q = skip_blanks(b, e);
        if at(b, q) == b'=' && !matches!(at(b, q + 1), b'=' | b'>') {
            self.put_hot(p + 1, e, MEMBER);
        } else {
            self.put_hot(p, e, ENUM_LITERAL);
        }
        self.prev = P_VALUE;
        e
    }

    /// `,` at `p`: what starts after it by the frame it's in.
    #[inline(always)]
    fn comma(&mut self, p: usize) -> usize {
        self.put_hot(p, p + 1, SEPARATOR);
        (self.ty, self.prev) = match self.top() {
            F_PARAMS => (T_TYPE, P_PARAM),
            F_TYPE_ARGS => (T_ARGS, P_OP),
            F_ERRORS => (T_NONE, P_ERROR_NAME),
            F_SQL => {
                self.sqls = S_NEW;
                (T_NONE, P_OP)
            }
            0 | F_BLOCK | F_STRUCT | F_ENUM => (T_NONE, P_START),
            _ => (T_NONE, P_OP),
        };
        p + 1
    }

    /// `(` at `p`, what it opens by the token before it.
    #[inline(always)]
    fn lparen(&mut self, p: usize) -> usize {
        self.put_hot(p, p + 1, PAREN_OPEN);
        let mut prev = P_OP;
        let mut ty = T_NONE;
        let kind = if self.call != 0 {
            let f = self.call;
            self.call = 0;
            self.sqls = S_NEW;
            f
        } else {
            match self.prev {
                P_FN | P_FN_NAME => {
                    (prev, ty) = (P_PARAM, T_TYPE);
                    F_PARAMS
                }
                P_COND | P_COLON => F_COND,
                P_VALUE if self.ty != T_NONE => {
                    ty = T_ARGS;
                    F_TYPE_ARGS
                }
                _ => F_PAREN,
            }
        };
        self.push(kind);
        self.prev = prev;
        self.ty = ty;
        p + 1
    }

    /// `)` at `p`: a parenthesis's, with any bracket left open above it. A function's result
    /// type follows its parameters.
    #[inline(always)]
    fn rparen(&mut self, p: usize) -> usize {
        self.put_hot(p, p + 1, PAREN_CLOSE);
        self.prev = P_VALUE;
        while self.depth > 0 && self.top() == F_BRACKET {
            self.pop();
        }
        if !is_paren(self.top()) {
            return p + 1;
        }
        match self.pop() {
            F_COND => self.prev = P_OP,
            F_PARAMS => {
                self.prev = P_OP;
                self.ty = T_TYPE;
            }
            _ => {}
        }
        p + 1
    }

    /// `]` at `p`: a bracket's, with any parenthesis left open above it.
    #[inline(always)]
    fn rbracket(&mut self, p: usize) -> usize {
        self.prev = P_VALUE;
        while self.depth > 0 && is_paren(self.top()) {
            self.pop();
        }
        if self.top() == F_BRACKET {
            self.pop();
        }
        p + 1
    }

    /// `{` at `p`: a container's body where a word before it said so, a literal after a `.` or a
    /// type, a block elsewhere (a function's, past its result type).
    #[inline(always)]
    fn lbrace(&mut self, p: usize) -> usize {
        self.put_hot(p, p + 1, BRACE_OPEN);
        let (kind, prev) = if self.head != 0 {
            let f = self.head;
            self.head = 0;
            (f, if f == F_ERRORS { P_ERROR_NAME } else { P_START })
        } else if self.prev == P_LITERAL || (self.prev == P_VALUE && self.ty != T_TYPE) {
            (F_INIT, P_OP)
        } else {
            // a function's body ends the type before it
            self.ty = T_NONE;
            (F_BLOCK, P_START)
        };
        self.push(kind);
        self.ty = T_NONE;
        self.prev = prev;
        p + 1
    }

    /// `}` at `p`: the innermost brace closed, what was left open in it dropped; a stray one
    /// nothing.
    #[inline(always)]
    fn rbrace(&mut self, p: usize) -> usize {
        self.put_hot(p, p + 1, BRACE_CLOSE);
        if !is_brace(self.top()) {
            self.unwind_brace();
        }
        let kind = if is_brace(self.top()) { self.pop() } else { 0 };
        self.prev = if matches!(kind, 0 | F_BLOCK) {
            self.ty = T_NONE;
            P_START
        } else {
            P_VALUE
        };
        p + 1
    }

    /// The frames above the innermost brace dropped, if one is open.
    #[cold]
    fn unwind_brace(&mut self) {
        let mut i = 0;
        while i < LEVELS.min(self.depth) {
            let f = (self.frames >> (FW * u32::from(i))) as u8 & F_KIND;
            if is_brace(f) {
                for _ in 0..i {
                    self.pop();
                }
                return;
            }
            i += 1;
        }
    }

    /// `@` at `p`: a builtin's name, or a quoted one (`@"while"`).
    #[inline(always)]
    fn builtin(&mut self, p: usize) -> usize {
        let b = self.b;
        let c = at(b, p + 1);
        if c == b'"' {
            let e = text::quoted_end(b, p + 1);
            return self.ident(p, e, 0);
        }
        if !is_name_start(c) {
            return p + 1;
        }
        let e = name_run(b, p + 1);
        let w = WORDS.value(&b[p..e], &INFO);
        self.put_hot(p, e, if w != 0 { w } else { SUPPORT });
        self.prev = P_OP;
        e
    }

    /// A word at `p`: a keyword, or a name.
    #[inline(always)]
    fn name(&mut self, p: usize) -> usize {
        let b = self.b;
        let e = name_run(b, p + 1);
        let mut w = WORDS.value(&b[p..e], &INFO);
        if w == 0 {
            if is_int_type(&b[p..e]) {
                w = TYPE;
            }
        } else if w & W_ACTION != 0 && w & W_ACTION <= W_KEYWORDS {
            return self.keyword(p, e, w);
        }
        self.ident(p, e, w)
    }

    /// A keyword `b[p..e]`, `w` its info.
    #[inline(always)]
    fn keyword(&mut self, p: usize, e: usize, w: u16) -> usize {
        let action = w & W_ACTION;
        if action == W_SOFT && !self.soft(e) {
            return self.ident(p, e, 0);
        }
        self.put_hot(p, e, w & 0xff);
        self.prev = match action {
            W_KEEP | W_SOFT if matches!(self.prev, P_START | P_PARAM) => return e,
            W_CONST if self.prev == P_START => P_DECL,
            W_VAR => P_DECL,
            W_COND => P_COND,
            W_BREAK => P_BREAK,
            W_FN => P_FN,
            W_STRUCT => {
                self.head = F_STRUCT;
                P_OP
            }
            W_ENUM => {
                self.head = F_ENUM;
                P_OP
            }
            W_ERROR => match at(self.b, skip_blanks(self.b, e)) {
                b'.' => P_ERROR,
                b'{' => {
                    self.head = F_ERRORS;
                    P_OP
                }
                _ => P_VALUE,
            },
            W_TEST => {
                self.head = F_BLOCK;
                P_OP
            }
            W_VALUE => P_VALUE,
            _ => P_OP,
        };
        e
    }

    /// Whether a soft keyword that ends at `e` is one where it stands: not a member, and another
    /// word, a builtin or a block after it.
    #[cold]
    fn soft(&self, e: usize) -> bool {
        let q = skip_blanks(self.b, e);
        let c = at(self.b, q);
        !matches!(self.prev, P_DOT | P_DECL | P_FN)
            && q > e
            && (is_name_start(c) || matches!(c, b'@' | b'{'))
    }

    /// A name `b[p..e]`, `w` its info (a primitive's leaf, a call's embed), by where it stands.
    #[inline(always)]
    fn ident(&mut self, p: usize, e: usize, w: u16) -> usize {
        let b = self.b;
        let c = at(b, e);
        let prev = self.prev;
        self.prev = P_VALUE;
        if !SOL {
            if self.ty == T_TYPE && prev != P_PARAM {
                return self.type_path(p, e);
            }
            if !matches!(prev, P_OP | P_VALUE | P_DOT)
                || (c == b':' && prev == P_OP && self.top() != F_BRACKET)
            {
                if let Some(e) = self.placed(p, e, prev) {
                    return e;
                }
                if self.ty == T_TYPE {
                    return self.type_path(p, e);
                }
            }
            if self.ty == T_ARGS && c == b'.' {
                // a type in a namespace, not a value's member (`Vec(self.len, f32)`)
                let (last, e) = path_end(b, p, e);
                if b[last].is_ascii_uppercase() {
                    self.put_hot(p, e, TYPE);
                    return e;
                }
            }
        }
        if w & W_ACTION != 0 && c == b'(' && !SOL {
            self.call = match w & W_ACTION {
                W_FMT => F_FMT,
                W_FMT_DOT if prev == P_DOT => F_FMT,
                W_SQL => F_SQL,
                W_SQL_DOT if prev == P_DOT => F_SQL,
                _ => 0,
            };
        }
        let leaf = w & 0xff;
        let kind = if leaf != 0 && prev != P_DOT {
            leaf
        } else if c == b'(' {
            if self.ty == T_ARGS && b[p].is_ascii_uppercase() {
                TYPE
            } else {
                CALL
            }
        } else if b[p].is_ascii_uppercase() {
            if self.ty == T_ARGS {
                TYPE
            } else if c != b'{' && is_constant(&b[p..e]) {
                CONSTANT
            } else {
                TYPE_NAME
            }
        } else {
            VARIABLE
        };
        self.put_hot(p, e, kind);
        e
    }

    /// A type's name `b[p..e]` with the members after it: `std.mem.Allocator` whole, as bat
    /// has it.
    #[inline(always)]
    fn type_path(&mut self, p: usize, e: usize) -> usize {
        let (_, e) = path_end(self.b, p, e);
        self.put_hot(p, e, TYPE);
        e
    }

    /// A name `b[p..e]` whose kind hangs on the token before it, `prev`: a declared one, a
    /// parameter, a field, a label, an error. `None` for a name like any other.
    #[inline(always)]
    fn placed(&mut self, p: usize, e: usize, prev: u8) -> Option<usize> {
        let b = self.b;
        let (kind, next) = match prev {
            P_START | P_OP | P_COLON => {
                let q = skip_blanks(b, e);
                let c = at(b, q);
                let top = self.top();
                if c == b':' {
                    let holds = matches!(top, F_STRUCT | F_ENUM) || (top == 0 && !labels(b, q));
                    if prev == P_START && holds {
                        (FIELD, P_NAMED)
                    } else if q == e && top != F_BRACKET {
                        (LABEL, P_OP)
                    } else {
                        return None;
                    }
                } else if prev == P_START
                    && top == F_ENUM
                    && matches!(c, b',' | b'=' | b'}' | b'\n')
                    && (e > p + 1 || b[p] != b'_')
                {
                    (FIELD, P_VALUE)
                } else {
                    return None;
                }
            }
            P_DECL => (self.declared(p, e), P_NAMED),
            P_PARAM if at(b, skip_blanks(b, e)) == b':' => (PARAM, P_NAMED),
            P_FN => (FN_NAME, P_FN_NAME),
            P_LABEL => (LABEL, P_OP),
            P_ERROR_NAME => (ERROR_NAME, P_VALUE),
            _ => return None,
        };
        self.put_hot(p, e, kind);
        self.prev = next;
        Some(e)
    }

    /// The kind of a name `const` or `var` declares: by the container it's given, else by its
    /// look, a capitalized one a type's but where its own type says else (`const Max: u32`).
    #[inline(always)]
    fn declared(&self, p: usize, e: usize) -> u16 {
        let b = self.b;
        let q = skip_blanks(b, e);
        match at(b, q) {
            b'=' => {
                let kind = container(b, q);
                if kind != 0 {
                    return kind;
                }
            }
            b':' => {
                let t = skip_blanks(b, q + 1);
                if &b[t..name_run(b, t)] != b"type" {
                    return VARIABLE;
                }
            }
            _ => {}
        }
        if !b[p].is_ascii_uppercase() {
            VARIABLE
        } else if is_constant(&b[p..e]) {
            CONSTANT
        } else if brings_in(b, &b[p..e], q) {
            TYPE_NAME
        } else {
            ALIAS_NAME
        }
    }
}
