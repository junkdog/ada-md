//! Protocol Buffers' schema language (proto2, proto3, editions) and its text format, one scanner
//! of ada's own (X-199), from a floor probe (the same files built with `ADA_PARSE_X199_SOL`): one
//! loop over a line's bytes, a byte's action one load from a table ([`ACT`]), a name read once,
//! what it is told by where it stands ([`Scan::want`], a byte) and looked up at most once
//! ([`WORDS`]), and frames only for what nests ([`Scan::frames`], four bits a level).
//!
//! The reading is protoc's own (its tokenizer and recursive descent parser): a keyword is one
//! only where a statement starts, so `message`, `option` and `to` are fields' names elsewhere; a
//! line's end means nothing, so what the last token left carries over it as it stands. An option's
//! `{ … }` is the text format, which is the same scan with a message's fields as its bottom frame
//! and `#` for its comments ([`Scan::text`]).
//!
//! Where bat's grammars have no reading or derail: `edition`, `export` and `local`, `import
//! option`, groups in messages, `reserved` in enums, `'…'` strings, negative and hexadecimal
//! numbers, an option's dotted name, an extension range's options, adjacent strings. `message`,
//! `service`, `rpc` and `oneof` are keywords as `enum` is, where bat scopes some as types; a
//! message's name where it's a field's type is a type, where bat's is a variable; what's declared
//! has scopes no reference has, for `o`.
//!
//! TensorFlow's here-documents in the text format (`description: <<END`) are strings.
//!
//! The `pattern` of protovalidate's and protoc-gen-validate's options is a regex
//! ([`crate::regex`], RE2).

#[cfg(test)]
mod tests;
mod text;

use crate::emit::{Rules, Run, Runs, Sink, Spans};
use crate::prim::{char_len, name_run};
use crate::regex;
use crate::words::{Words, text_len};
use crate::{Out, State};

/// The floor probe (X-199's `sol`): a word its table leaf or its place's, a path, an escape, an
/// option's parts and a regex not read.
const SOL: bool = option_env!("ADA_PARSE_X199_SOL").is_some();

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
    COMMENT = "comment.line.proto",
    COMMENT_MARK = "comment.line.proto punctuation.definition.comment.proto",
    BLOCK = "comment.block.proto",
    BLOCK_MARK = "comment.block.proto punctuation.definition.comment.proto",
    // a string's leaves, five a kind: its text, then `BEGIN`, `END`, `ESCAPE`, `INVALID` past it
    STR_DOUBLE = "string.quoted.double.proto",
    _DOUBLE_BEGIN = "string.quoted.double.proto punctuation.definition.string.begin.proto",
    _DOUBLE_END = "string.quoted.double.proto punctuation.definition.string.end.proto",
    _DOUBLE_ESCAPE = "string.quoted.double.proto constant.character.escape.proto",
    _DOUBLE_INVALID = "string.quoted.double.proto invalid.illegal.character.proto",
    STR_SINGLE = "string.quoted.single.proto",
    _SINGLE_BEGIN = "string.quoted.single.proto punctuation.definition.string.begin.proto",
    _SINGLE_END = "string.quoted.single.proto punctuation.definition.string.end.proto",
    _SINGLE_ESCAPE = "string.quoted.single.proto constant.character.escape.proto",
    _SINGLE_INVALID = "string.quoted.single.proto invalid.illegal.character.proto",
    // TensorFlow's here-documents in the text format
    HERE = "string.unquoted.heredoc.proto",
    HERE_BEGIN = "string.unquoted.heredoc.proto punctuation.definition.string.begin.proto",
    HERE_END = "string.unquoted.heredoc.proto punctuation.definition.string.end.proto",
    // keywords
    SYNTAX = "keyword.other.syntax.proto",
    PACKAGE = "keyword.other.namespace.proto",
    IMPORT = "keyword.other.import.proto",
    OPTION = "keyword.other.option.proto",
    RETURNS = "keyword.other.returns.proto",
    TO = "keyword.other.to.proto",
    MODIFIER = "storage.modifier.proto",
    EXTEND = "storage.modifier.extend.proto",
    MESSAGE = "storage.type.class.message.proto",
    GROUP = "storage.type.class.group.proto",
    ENUM = "storage.type.enum.proto",
    SERVICE = "storage.type.interface.service.proto",
    ONEOF = "storage.type.union.oneof.proto",
    RPC = "storage.type.function.rpc.proto",
    // types, literals and names
    SCALAR = "support.type.proto",
    MAP = "support.type.map.proto",
    // a message's or an enum's name where it's referred to
    TYPE_NAME = "entity.name.type.proto",
    NAMESPACE = "variable.namespace.proto",
    OPTION_NAME = "variable.annotation.proto",
    // a field's, an enum value's or a range's option that the language has
    OPTION_BUILTIN = "support.function.proto",
    KEY = "variable.other.member.proto",
    LANGUAGE = "constant.language.proto",
    ENUM_VALUE = "constant.other.enum.proto",
    INTEGER = "constant.numeric.integer.proto",
    HEX = "constant.numeric.integer.hexadecimal.proto",
    FLOAT = "constant.numeric.float.proto",
    // definitions, each a scope no reference has: `o` lists them, but for the package's
    PACKAGE_NAME = "entity.name.namespace.header.proto",
    MESSAGE_NAME = "entity.name.class.proto",
    ENUM_NAME = "entity.name.type.enum.proto",
    SERVICE_NAME = "entity.name.type.interface.proto",
    ONEOF_NAME = "entity.name.union.proto",
    RPC_NAME = "entity.name.function.rpc.proto",
    FIELD = "variable.other.member.declaration.proto",
    // operators and punctuation
    ASSIGN = "keyword.operator.assignment.proto",
    MINUS = "keyword.operator.arithmetic.proto",
    KEY_SEPARATOR = "punctuation.separator.key-value.proto",
    SEPARATOR = "punctuation.separator.proto",
    TERMINATOR = "punctuation.terminator.proto",
    ACCESSOR = "punctuation.accessor.proto",
    BLOCK_OPEN = "punctuation.definition.block.begin.proto",
    BLOCK_CLOSE = "punctuation.definition.block.end.proto",
    BRACKET = "punctuation.section.brackets.proto",
}

/// A regex's kinds in a `"…"` string, then in a `'…'` one.
const RE_DOUBLE: u16 = 128;
const RE_SINGLE: u16 = RE_DOUBLE + regex::KINDS as u16;
const _: () = assert!(LEAVES.len() <= RE_DOUBLE as usize);

/// The scopes under the language's base a kind carries, outermost first.
pub fn scopes(kind: u16) -> Vec<&'static str> {
    if kind >= RE_DOUBLE {
        let (text, base) = if kind < RE_SINGLE {
            (STR_DOUBLE, RE_DOUBLE)
        } else {
            (STR_SINGLE, RE_SINGLE)
        };
        if usize::from(kind - base) >= regex::KINDS {
            return Vec::new();
        }
        let mut out = scopes(text);
        out.extend(regex::scopes(kind - base));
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
/// `"` or `'`.
const A_QUOTE: u8 = 4;
const A_SLASH: u8 = 5;
const A_HASH: u8 = 6;
const A_EQUALS: u8 = 7;
const A_COLON: u8 = 8;
const A_SEMI: u8 = 9;
const A_COMMA: u8 = 10;
const A_DOT: u8 = 11;
const A_MINUS: u8 = 12;
const A_LBRACE: u8 = 13;
const A_RBRACE: u8 = 14;
const A_LBRACKET: u8 = 15;
const A_RBRACKET: u8 = 16;
const A_LPAREN: u8 = 17;
const A_RPAREN: u8 = 18;
const A_LESS: u8 = 19;
const A_GREATER: u8 = 20;
/// A byte past ASCII: none outside strings and comments, so a character of its own.
const A_WIDE: u8 = 21;

static ACT: [u8; 256] = {
    let mut t = [A_WIDE; 256];
    let mut c = 0;
    while c < 128 {
        let b = c as u8;
        t[c] = match b {
            b' ' | b'\t' | b'\r' | 0x0b | 0x0c => A_SPACE,
            b'a'..=b'z' | b'A'..=b'Z' | b'_' => A_NAME,
            b'0'..=b'9' => A_DIGIT,
            b'"' | b'\'' => A_QUOTE,
            b'/' => A_SLASH,
            b'#' => A_HASH,
            b'=' => A_EQUALS,
            b':' => A_COLON,
            b';' => A_SEMI,
            b',' => A_COMMA,
            b'.' => A_DOT,
            b'-' => A_MINUS,
            b'{' => A_LBRACE,
            b'}' => A_RBRACE,
            b'[' => A_LBRACKET,
            b']' => A_RBRACKET,
            b'(' => A_LPAREN,
            b')' => A_RPAREN,
            b'<' => A_LESS,
            b'>' => A_GREATER,
            _ => A_OTHER,
        };
        c += 1;
    }
    t
};

// The frames, four bits a level in [`Scan::frames`]. 0 is the file's: a schema's, or the text
// format's fields ([`Scan::texts`]), or a level lost past the sixteen.
const F_FILE: u8 = 0;
/// A message's body, a group's, an extension's, a oneof's: fields.
const F_MESSAGE: u8 = 1;
const F_ENUM: u8 = 2;
const F_SERVICE: u8 = 3;
/// An `rpc`'s `{ … }`: options.
const F_METHOD: u8 = 4;
/// A text format message's `{ … }`.
const F_TEXT: u8 = 5;
/// A text format message's `< … >`.
const F_ANGLE: u8 = 6;
/// A text format list's `[ … ]`.
const F_LIST: u8 = 7;
/// A field's, an enum value's or an extension range's `[ … ]`: options.
const F_OPTIONS: u8 = 8;
/// An `rpc`'s `( … )`: a type.
const F_PARAMS: u8 = 9;
/// An option name's `( … )`: an extension's name.
const F_EXTENSION: u8 = 10;
/// A map type's `< … >`.
const F_MAP: u8 = 11;
/// The bits of a level.
const FW: u32 = 4;

/// Whether a `}` closes a frame of `kind`.
#[inline(always)]
const fn is_brace(kind: u8) -> bool {
    matches!(kind, F_MESSAGE..=F_TEXT)
}

// What the next name is ([`Scan::want`], four bits of [`State::arg`]).
/// A statement's first word, or a text format field's name.
const W_START: u8 = 0;
/// A type: a field's after its label, a map's, a method's, what `extend` extends.
const W_TYPE: u8 = 1;
/// A field's name, after its type.
const W_FIELD: u8 = 2;
/// What `message` or `group` declares.
const W_MESSAGE: u8 = 3;
const W_ENUM: u8 = 4;
const W_SERVICE: u8 = 5;
const W_ONEOF: u8 = 6;
const W_RPC: u8 = 7;
/// An option's name, or the next part of one.
const W_OPTION: u8 = 8;
/// A value, after `=` or `:`.
const W_VALUE: u8 = 9;
/// What `reserved` or `extensions` lists: numbers, `to`, `max`, names.
const W_RANGE: u8 = 10;
const W_PACKAGE: u8 = 11;
/// `public`, `weak`, `option` before an import's string.
const W_IMPORT: u8 = 12;
/// `returns`, after a method's name and its parameters.
const W_RETURNS: u8 = 13;
/// Nothing: a name's or a value's end.
const W_NONE: u8 = 14;

// What a word is ([`WORDS`], [`INFO`]): its leaf in the low byte, then what follows it (the
// next `want`, and the frame the next `{` opens), then where it is one: a bit for each frame it
// starts a statement or a type in, and the places below.
const NEXT: u32 = 8;
const HEAD: u32 = 12;
/// A word that is one only by what follows it ([`Scan::asked`]).
const ASK: u32 = 1 << 15;
const AT: u32 = 16;
/// The places past the frames': a schema's value, the text format's, a range.
const AT_VALUE: u32 = 12;
const AT_TEXT_VALUE: u32 = 13;
const AT_RANGE: u32 = 14;
const AT_RETURNS: u32 = 15;

const fn word(leaf: u16, next: u8, head: u8, places: &[u32]) -> u32 {
    let mut w = leaf as u32 | (next as u32) << NEXT | (head as u32) << HEAD;
    let mut i = 0;
    while i < places.len() {
        w |= 1 << (AT + places[i]);
        i += 1;
    }
    w
}

const IN_FILE: u32 = F_FILE as u32;
const IN_MESSAGE: u32 = F_MESSAGE as u32;
const IN_ENUM: u32 = F_ENUM as u32;
const IN_SERVICE: u32 = F_SERVICE as u32;
const IN_METHOD: u32 = F_METHOD as u32;
const IN_PARAMS: u32 = F_PARAMS as u32;
const IN_MAP: u32 = F_MAP as u32;
const IN_OPTIONS: u32 = F_OPTIONS as u32;

const fn scalar() -> u32 {
    word(SCALAR, W_FIELD, 0, &[IN_MESSAGE, IN_PARAMS, IN_MAP])
}

const fn value(text_only: bool) -> u32 {
    if text_only {
        word(LANGUAGE, W_NONE, 0, &[AT_TEXT_VALUE])
    } else {
        word(LANGUAGE, W_NONE, 0, &[AT_VALUE, AT_TEXT_VALUE])
    }
}

/// One of the language's own options, in `[ … ]`.
const fn builtin() -> u32 {
    word(OPTION_BUILTIN, W_OPTION, 0, &[IN_OPTIONS])
}

/// The words, each with what it is.
const WORD_LIST: &[(&[u8], u32)] = &[
    (b"syntax", word(SYNTAX, W_NONE, 0, &[IN_FILE])),
    (b"edition", word(SYNTAX, W_NONE, 0, &[IN_FILE])),
    (b"package", word(PACKAGE, W_PACKAGE, 0, &[IN_FILE])),
    (b"import", word(IMPORT, W_IMPORT, 0, &[IN_FILE])),
    (
        b"option",
        word(
            OPTION,
            W_OPTION,
            0,
            &[IN_FILE, IN_MESSAGE, IN_ENUM, IN_SERVICE, IN_METHOD],
        ),
    ),
    (
        b"message",
        word(MESSAGE, W_MESSAGE, F_MESSAGE, &[IN_FILE, IN_MESSAGE]),
    ),
    (b"enum", word(ENUM, W_ENUM, F_ENUM, &[IN_FILE, IN_MESSAGE])),
    (b"service", word(SERVICE, W_SERVICE, F_SERVICE, &[IN_FILE])),
    (
        b"extend",
        word(EXTEND, W_TYPE, F_MESSAGE, &[IN_FILE, IN_MESSAGE]),
    ),
    (
        b"export",
        ASK | word(MODIFIER, W_START, 0, &[IN_FILE, IN_MESSAGE]),
    ),
    (
        b"local",
        ASK | word(MODIFIER, W_START, 0, &[IN_FILE, IN_MESSAGE]),
    ),
    (b"oneof", word(ONEOF, W_ONEOF, F_MESSAGE, &[IN_MESSAGE])),
    (b"group", word(GROUP, W_MESSAGE, F_MESSAGE, &[IN_MESSAGE])),
    (b"optional", word(MODIFIER, W_TYPE, 0, &[IN_MESSAGE])),
    (b"required", word(MODIFIER, W_TYPE, 0, &[IN_MESSAGE])),
    (b"repeated", word(MODIFIER, W_TYPE, 0, &[IN_MESSAGE])),
    (
        b"reserved",
        word(MODIFIER, W_RANGE, 0, &[IN_MESSAGE, IN_ENUM]),
    ),
    (b"extensions", word(MODIFIER, W_RANGE, 0, &[IN_MESSAGE])),
    (b"rpc", word(RPC, W_RPC, F_METHOD, &[IN_SERVICE])),
    // a method's parameter; before `rpc`, a service's statement of its own
    (
        b"stream",
        word(MODIFIER, W_TYPE, F_METHOD, &[IN_PARAMS, IN_SERVICE]),
    ),
    (b"map", ASK | word(MAP, W_NONE, 0, &[IN_MESSAGE])),
    (b"double", scalar()),
    (b"float", scalar()),
    (b"int32", scalar()),
    (b"int64", scalar()),
    (b"uint32", scalar()),
    (b"uint64", scalar()),
    (b"sint32", scalar()),
    (b"sint64", scalar()),
    (b"fixed32", scalar()),
    (b"fixed64", scalar()),
    (b"sfixed32", scalar()),
    (b"sfixed64", scalar()),
    (b"bool", scalar()),
    (b"string", scalar()),
    (b"bytes", scalar()),
    (b"returns", word(RETURNS, W_NONE, 0, &[AT_RETURNS])),
    (b"to", word(TO, W_RANGE, 0, &[AT_RANGE])),
    (b"max", word(LANGUAGE, W_RANGE, 0, &[AT_RANGE])),
    (b"true", value(false)),
    (b"false", value(false)),
    (b"inf", value(false)),
    (b"nan", value(false)),
    (b"True", value(true)),
    (b"False", value(true)),
    (b"t", value(true)),
    (b"f", value(true)),
    (b"infinity", value(true)),
    (b"Infinity", value(true)),
    (b"INF", value(true)),
    (b"NaN", value(true)),
    (b"NAN", value(true)),
    // `FieldOptions`', `EnumValueOptions`' and `ExtensionRangeOptions`' fields, and the two that
    // are none's
    (b"default", builtin()),
    (b"json_name", builtin()),
    (b"ctype", builtin()),
    (b"packed", builtin()),
    (b"jstype", builtin()),
    (b"lazy", builtin()),
    (b"unverified_lazy", builtin()),
    (b"deprecated", builtin()),
    (b"weak", builtin()),
    (b"debug_redact", builtin()),
    (b"retention", builtin()),
    (b"targets", builtin()),
    (b"edition_defaults", builtin()),
    (b"features", builtin()),
    (b"feature_support", builtin()),
    (b"declaration", builtin()),
    (b"verification", builtin()),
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
static WORDS: Words<256, N, { text_len(&WORD_TEXT) }> = Words::new(&WORD_TEXT);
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

/// What the name a declaration's keyword asks for is, by [`Scan::want`].
static DECLARED: [u16; 16] = {
    let mut t = [0; 16];
    t[W_FIELD as usize] = FIELD;
    t[W_MESSAGE as usize] = MESSAGE_NAME;
    t[W_ENUM as usize] = ENUM_NAME;
    t[W_SERVICE as usize] = SERVICE_NAME;
    t[W_ONEOF as usize] = ONEOF_NAME;
    t[W_RPC as usize] = RPC_NAME;
    t
};

// What a line's start goes on with ([`Scan::mode`]).
const M_CODE: u8 = 0;
/// A `/* … */` comment.
const M_COMMENT: u8 = 1;
/// A here-document ([`Scan::here`]).
const M_HERE: u8 = 2;

// Where an option's value stands ([`Scan::rule`]).
const R_NONE: u8 = 0;
/// In an option of protovalidate's or protoc-gen-validate's.
const R_RULES: u8 = 1;
/// As [`R_RULES`], after its `pattern`: the next string is a regex.
const R_PATTERN: u8 = 2;

/// Lex `b`, a line of a schema without its `\n`, from `state`.
#[inline(never)]
pub fn line(b: &[u8], state: &mut State, out: &mut Out) {
    line_on::<_, false>(b, state, out, Spans::new(), false);
}

/// [`line()`] for the text format.
#[inline(never)]
pub fn line_text(b: &[u8], state: &mut State, out: &mut Out) {
    line_on::<_, false>(b, state, out, Spans::new(), true);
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
    let mut k = line_on::<_, true>(b, state, out, Runs::new(rules, runs), false);
    k.end_line(b.len());
}

/// [`line_text`]'s runs by theme rule pushed to `runs`.
#[inline(never)]
pub fn line_runs_text(
    b: &[u8],
    state: &mut State,
    out: &mut Out,
    rules: &mut dyn Rules,
    runs: &mut Vec<Run>,
) {
    let mut k = line_on::<_, true>(b, state, out, Runs::new(rules, runs), true);
    k.end_line(b.len());
}

#[inline(always)]
fn line_on<K: Sink, const SHARED: bool>(
    b: &[u8],
    state: &mut State,
    out: &mut Out,
    k: K,
    text: bool,
) -> K {
    let mut s = Scan::new(b, out, k, text);
    s.load(state);
    s.k.open(s.out, b.len() / 4 + 16);
    s.lex_line::<SHARED>();
    s.k.close(s.out);
    *state = s.state();
    s.k
}

/// A block of a schema on one scan opened from `state` ([`crate::Carry`]).
pub fn block(
    state: &mut State,
    spans: &mut Vec<crate::Span>,
    pass: &mut dyn FnMut(&mut dyn crate::Carry) -> Option<usize>,
) -> Option<usize> {
    block_on(state, spans, pass, false)
}

/// [`block`] for the text format.
pub fn block_text(
    state: &mut State,
    spans: &mut Vec<crate::Span>,
    pass: &mut dyn FnMut(&mut dyn crate::Carry) -> Option<usize>,
) -> Option<usize> {
    block_on(state, spans, pass, true)
}

fn block_on(
    state: &mut State,
    spans: &mut Vec<crate::Span>,
    pass: &mut dyn FnMut(&mut dyn crate::Carry) -> Option<usize>,
    text: bool,
) -> Option<usize> {
    let mut out = Out::new(spans);
    let mut s = Scan::new(b"", &mut out, Spans::new(), text);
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
    block_runs_on(state, spans, rules, runs, lines, false)
}

/// [`block_text`]'s runs by theme rule pushed to `runs`.
pub fn block_runs_text(
    state: &mut State,
    spans: &mut Vec<crate::Span>,
    rules: &mut dyn Rules,
    runs: &mut Vec<Run>,
    lines: &mut crate::RunLines,
) -> Option<usize> {
    block_runs_on(state, spans, rules, runs, lines, true)
}

#[inline(never)]
fn block_runs_on(
    state: &mut State,
    spans: &mut Vec<crate::Span>,
    rules: &mut dyn Rules,
    runs: &mut Vec<Run>,
    lines: &mut crate::RunLines,
    text: bool,
) -> Option<usize> {
    let mut out = Out::new(spans);
    let mut s = Scan::new(b"", &mut out, Runs::new(rules, runs), text);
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
    /// What each open frame is ([`F_MESSAGE`]…), four bits a level, the innermost lowest; past
    /// sixteen the outer ones are lost. No kind is 0, so no depth is kept.
    frames: u64,
    /// What the next name is ([`W_START`]…).
    want: u8,
    /// The frame the next `{` opens where it isn't a value's, by the keyword before it, or 0.
    head: u8,
    /// What the line starts in ([`M_CODE`]…).
    mode: u8,
    /// The word that ends the here-document open ([`M_HERE`]), its bytes from the lowest; up to
    /// six, which [`State`] has room for.
    here: u64,
    /// Whether the scan stands in a validation rule's option ([`R_NONE`]…).
    rule: u8,
    /// Whether the file is the text format's.
    text: bool,
    /// The frames whose names are the text format's fields, a bit each: [`F_TEXT`], [`F_ANGLE`],
    /// and in a text format file the file's.
    texts: u16,
    k: K,
    out: &'b mut Out<'c>,
}

/// The byte at `p`, `\n` at the line's end.
#[inline(always)]
fn at(b: &[u8], p: usize) -> u8 {
    b.get(p).copied().unwrap_or(b'\n')
}

/// The first byte at or past `p` that isn't a blank, or the line's end.
#[inline(always)]
fn skip_blanks(b: &[u8], mut p: usize) -> usize {
    while p < b.len() && matches!(b[p], b' ' | b'\t') {
        p += 1;
    }
    p
}

/// Whether `c` starts a name.
#[inline(always)]
const fn is_name_start(c: u8) -> bool {
    c.is_ascii_alphabetic() || c == b'_'
}

impl<'b, 'c, K: Sink> Scan<'b, 'c, K> {
    #[inline(always)]
    fn new(b: &'b [u8], out: &'b mut Out<'c>, k: K, text: bool) -> Self {
        Scan {
            b,
            frames: 0,
            want: W_START,
            head: 0,
            mode: M_CODE,
            here: 0,
            rule: R_NONE,
            text,
            texts: 1 << F_TEXT | 1 << F_ANGLE | text as u16,
            k,
            out,
        }
    }

    /// The scan's fields from `state`: the frames in its first eight levels, the small fields
    /// in [`State::arg`].
    #[inline(always)]
    fn load(&mut self, state: &State) {
        let mut w = [0u8; 8];
        w.copy_from_slice(&state.levels[..8]);
        self.frames = u64::from_le_bytes(w);
        let a = state.arg;
        self.want = (a & 0xf) as u8;
        self.head = (a >> 4 & 7) as u8;
        self.mode = (a >> 7 & 3) as u8;
        self.rule = (a >> 9 & 3) as u8;
        if self.mode == M_HERE {
            w = [0; 8];
            w[..6].copy_from_slice(&state.levels[8..]);
            self.here = u64::from_le_bytes(w);
        }
    }

    /// The state the scan's last line left: every field as it is, so a block lexes as its lines
    /// do one at a time.
    #[inline(always)]
    fn state(&self) -> State {
        let mut s = State::default();
        s.levels[..8].copy_from_slice(&self.frames.to_le_bytes());
        s.arg = u16::from(self.want)
            | u16::from(self.head) << 4
            | u16::from(self.mode) << 7
            | u16::from(self.rule) << 9;
        if self.mode == M_HERE {
            s.levels[8..].copy_from_slice(&self.here.to_le_bytes()[..6]);
        }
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

    /// What opened the innermost frame, 0 for the file.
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

    /// Whether the names in the innermost frame are the text format's fields.
    #[inline(always)]
    fn in_text(&self) -> bool {
        self.texts >> self.top() & 1 != 0
    }

    /// A value ends: in the text format the next field may start, its separator optional.
    #[inline(always)]
    fn after_value(&mut self) {
        if self.want != W_RANGE {
            self.want = if self.in_text() { W_START } else { W_NONE };
        }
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

    /// [`Scan::code`] out of line: on the run sink, one copy that both languages' line API and
    /// blocks share; on the span sink, which ada doesn't hold, inlined.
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
        if self.mode != M_CODE {
            p = if self.mode == M_COMMENT {
                self.block_comment(0)
            } else {
                self.here_line()
            };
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
                A_NAME => self.name(p),
                A_DIGIT => self.number(p, p),
                A_QUOTE => self.string(p),
                A_SLASH => match at(b, p + 1) {
                    b'/' if !self.text => self.line_comment(p, 2),
                    b'*' if !self.text => {
                        self.put(p, p + 2, BLOCK_MARK);
                        self.block_comment(p + 2)
                    }
                    _ => p + 1,
                },
                A_HASH if self.text => self.line_comment(p, 1),
                A_EQUALS => {
                    self.put_hot(p, p + 1, ASSIGN);
                    if self.want != W_RANGE {
                        self.want = W_VALUE;
                    }
                    p + 1
                }
                A_COLON => {
                    self.put_hot(p, p + 1, KEY_SEPARATOR);
                    self.want = W_VALUE;
                    p + 1
                }
                A_SEMI => self.semicolon(p),
                A_COMMA => self.comma(p),
                A_DOT => {
                    if self.want == W_VALUE && at(b, p + 1).is_ascii_digit() {
                        self.number(p, p)
                    } else {
                        self.put(p, p + 1, ACCESSOR);
                        if self.want == W_FIELD {
                            // a type's name goes on, past a line's end
                            self.want = W_TYPE;
                        }
                        p + 1
                    }
                }
                A_MINUS => self.minus(p),
                A_LBRACE => self.lbrace(p),
                A_RBRACE => self.rbrace(p),
                A_LBRACKET => self.lbracket(p),
                A_RBRACKET => self.rbracket(p),
                A_LPAREN => {
                    self.put_hot(p, p + 1, BRACKET);
                    if self.want == W_OPTION {
                        self.push(F_EXTENSION);
                    } else {
                        self.push(F_PARAMS);
                        self.want = W_TYPE;
                    }
                    p + 1
                }
                A_RPAREN => self.rparen(p),
                A_LESS if self.text && self.want == W_VALUE && at(b, p + 1) == b'<' => {
                    self.here_document(p)
                }
                A_LESS => {
                    self.put(p, p + 1, BRACKET);
                    if self.want == W_VALUE || self.in_text() {
                        self.push(F_ANGLE);
                        self.want = W_START;
                    } else {
                        self.push(F_MAP);
                        self.want = W_TYPE;
                    }
                    p + 1
                }
                A_GREATER => self.greater(p),
                A_WIDE => p + char_len(c).min(n - p),
                _ => p + 1,
            };
            debug_assert!(p > from, "the code loop stood at {from}");
        }
    }

    /// A comment at `p`, its mark `mark` bytes, to the line's end.
    #[inline(always)]
    fn line_comment(&mut self, p: usize, mark: usize) -> usize {
        let n = self.b.len();
        self.put_hot(p, p + mark, COMMENT_MARK);
        self.put_hot(p + mark, n, COMMENT);
        n
    }

    /// `;` at `p`: a statement's end, what it left open but its block dropped; in the text
    /// format a field's.
    #[inline(always)]
    fn semicolon(&mut self, p: usize) -> usize {
        self.put_hot(p, p + 1, TERMINATOR);
        while self.top() >= F_LIST {
            self.pop();
        }
        if !self.in_text() {
            self.head = 0;
            self.rule = R_NONE;
        }
        self.want = W_START;
        p + 1
    }

    /// `,` at `p`: what starts after it by the frame it's in.
    #[inline(always)]
    fn comma(&mut self, p: usize) -> usize {
        self.put_hot(p, p + 1, SEPARATOR);
        match self.top() {
            F_OPTIONS => {
                self.want = W_OPTION;
                self.rule = R_NONE;
            }
            F_LIST => self.want = W_VALUE,
            F_MAP => self.want = W_TYPE,
            _ => {
                if self.in_text() {
                    self.want = W_START;
                }
            }
        }
        p + 1
    }

    /// `-` at `p`: a negative number's, `-inf`'s.
    #[inline(always)]
    fn minus(&mut self, p: usize) -> usize {
        let c = at(self.b, p + 1);
        if c.is_ascii_digit() || (c == b'.' && at(self.b, p + 2).is_ascii_digit()) {
            return self.number(p, p + 1);
        }
        if self.want == W_VALUE && is_name_start(c) {
            let e = name_run(self.b, p + 1);
            let w = self.word(p + 1, e);
            if w & self.value_place() != 0 {
                self.put(p, e, LANGUAGE);
                self.after_value();
                return e;
            }
        }
        self.put(p, p + 1, MINUS);
        p + 1
    }

    /// `{` at `p`: a message of the text format where a value stands, else the body of what the
    /// statement declares.
    #[inline(always)]
    fn lbrace(&mut self, p: usize) -> usize {
        self.put_hot(p, p + 1, BLOCK_OPEN);
        if self.want == W_VALUE || self.in_text() {
            self.push(F_TEXT);
        } else {
            while self.top() >= F_ANGLE {
                self.pop();
            }
            self.push(if self.head != 0 { self.head } else { F_MESSAGE });
            self.head = 0;
            self.rule = R_NONE;
        }
        self.want = W_START;
        p + 1
    }

    /// `}` at `p`: the innermost brace closed, what was left open in it dropped; a stray one
    /// nothing.
    #[inline(always)]
    fn rbrace(&mut self, p: usize) -> usize {
        self.put_hot(p, p + 1, BLOCK_CLOSE);
        while self.top() >= F_ANGLE {
            self.pop();
        }
        let kind = self.top();
        if is_brace(kind) {
            self.pop();
        }
        self.want = if kind != F_TEXT || self.in_text() {
            W_START
        } else {
            W_NONE
        };
        p + 1
    }

    /// `[` at `p`: a list where a value stands or after a text format field's name, an
    /// extension's or a type's name where one starts, else options.
    #[inline(always)]
    fn lbracket(&mut self, p: usize) -> usize {
        self.put_hot(p, p + 1, BRACKET);
        let text = self.in_text();
        if text && self.want == W_START {
            return self.extension_key(p + 1);
        }
        if text || self.want == W_VALUE {
            self.push(F_LIST);
            self.want = W_VALUE;
        } else {
            self.push(F_OPTIONS);
            self.want = W_OPTION;
        }
        p + 1
    }

    /// `]` at `p`: a list's or the options', what was left open in it dropped.
    #[inline(always)]
    fn rbracket(&mut self, p: usize) -> usize {
        self.put_hot(p, p + 1, BRACKET);
        while self.top() > F_OPTIONS {
            self.pop();
        }
        match self.top() {
            F_LIST => {
                self.pop();
                self.after_value();
            }
            F_OPTIONS => {
                self.pop();
                self.rule = R_NONE;
                self.want = W_NONE;
            }
            _ => self.want = W_NONE,
        }
        p + 1
    }

    /// `)` at `p`: an option's name goes on after its extension's, `returns` after a method's
    /// parameters.
    #[inline(always)]
    fn rparen(&mut self, p: usize) -> usize {
        self.put_hot(p, p + 1, BRACKET);
        match self.top() {
            F_EXTENSION => {
                self.pop();
                self.want = W_OPTION;
            }
            F_PARAMS => {
                self.pop();
                self.want = W_RETURNS;
            }
            _ => {}
        }
        p + 1
    }

    /// `>` at `p`: a map type's, or a text format message's.
    #[inline(always)]
    fn greater(&mut self, p: usize) -> usize {
        self.put(p, p + 1, BRACKET);
        match self.top() {
            F_MAP => {
                self.pop();
                self.want = W_FIELD;
            }
            F_ANGLE => {
                self.pop();
                self.want = W_NONE;
                self.after_value();
            }
            _ => {}
        }
        p + 1
    }

    /// What `b[s..e]` is, 0 for a word of none.
    #[inline(always)]
    fn word(&self, s: usize, e: usize) -> u32 {
        WORDS.value(&self.b[s..e], &INFO)
    }

    /// The bit of a word that is a value where the scan stands.
    #[inline(always)]
    fn value_place(&self) -> u32 {
        // a list's values are its message's, the text format's
        if self.in_text() || self.top() == F_LIST {
            1 << (AT + AT_TEXT_VALUE)
        } else {
            1 << (AT + AT_VALUE)
        }
    }

    /// A name at `p`, by what stands there.
    #[inline(always)]
    fn name(&mut self, p: usize) -> usize {
        let b = self.b;
        let e = name_run(b, p + 1);
        match self.want {
            W_START if self.in_text() => {
                self.put_hot(p, e, KEY);
                self.want = W_NONE;
                if self.rule != R_NONE {
                    self.ruled(p, e);
                }
            }
            W_START | W_TYPE => return self.statement(p, e),
            W_FIELD => {
                self.put_hot(p, e, FIELD);
                self.want = W_NONE;
            }
            W_MESSAGE..=W_RPC => {
                self.put_hot(p, e, DECLARED[usize::from(self.want & 0xf)]);
                self.want = if self.want == W_RPC {
                    W_RETURNS
                } else {
                    W_NONE
                };
            }
            W_OPTION => self.option_name(p, e),
            W_VALUE => {
                let w = self.word(p, e);
                let kind = if w & self.value_place() != 0 {
                    LANGUAGE
                } else {
                    ENUM_VALUE
                };
                self.put_hot(p, e, kind);
                self.after_value();
            }
            W_RANGE => {
                let w = self.word(p, e);
                let kind = if w & 1 << (AT + AT_RANGE) != 0 {
                    (w & 0xff) as u16
                } else {
                    KEY
                };
                self.put(p, e, kind);
            }
            W_PACKAGE => {
                let mut e = e;
                while at(b, e) == b'.' && is_name_start(at(b, e + 1)) {
                    e = name_run(b, e + 1);
                }
                self.put(p, e, PACKAGE_NAME);
                return e;
            }
            W_IMPORT => self.put(p, e, MODIFIER),
            W_RETURNS if self.word(p, e) & 1 << (AT + AT_RETURNS) != 0 => {
                self.put(p, e, RETURNS);
            }
            W_NONE if !self.in_text() => {
                // no name may stand here: what was open was left without its `;`
                self.want = W_START;
                return self.statement(p, e);
            }
            _ => {}
        }
        e
    }

    /// A word `b[p..e]` where a statement or a type starts: a keyword of the frame it's in, a
    /// scalar type, else an enum's value, or a type's name.
    #[inline(always)]
    fn statement(&mut self, p: usize, e: usize) -> usize {
        let top = self.top();
        let w = self.word(p, e);
        if w & 1 << (AT + u32::from(top)) != 0 && (w & ASK == 0 || self.asked(p, e)) {
            self.put_hot(p, e, (w & 0xff) as u16);
            self.want = (w >> NEXT & 0xf) as u8;
            let head = (w >> HEAD & 7) as u8;
            if head != 0 {
                self.head = head;
            }
            return e;
        }
        if self.want == W_START && top != F_MESSAGE {
            self.want = W_NONE;
            if top == F_ENUM {
                self.put_hot(p, e, ENUM_VALUE);
            }
            return e;
        }
        self.want = W_FIELD;
        if SOL || at(self.b, e) != b'.' {
            self.put_hot(p, e, TYPE_NAME);
            return e;
        }
        self.type_path(p, e)
    }

    /// Whether a word that other names may be is the keyword: `map` before its `<`, `export` and
    /// `local` before what they modify (a type's name before edition 2024).
    #[cold]
    #[inline(never)]
    fn asked(&self, p: usize, e: usize) -> bool {
        let q = skip_blanks(self.b, e);
        if self.b[p] == b'm' {
            return at(self.b, q) == b'<';
        }
        matches!(
            &self.b[q..name_run(self.b, q)],
            b"message" | b"enum" | b"service" | b"extend"
        )
    }

    /// A type's dotted name from its first part `b[p..e]`: its package's parts, then from the
    /// first capitalized one, or the last, the type's and those it's nested in.
    #[inline(never)]
    fn type_path(&mut self, mut p: usize, mut e: usize) -> usize {
        let b = self.b;
        let mut types = false;
        loop {
            types |= b[p].is_ascii_uppercase();
            let more = at(b, e) == b'.' && is_name_start(at(b, e + 1));
            // a `.` at the line's end: the name goes on
            let last = !more && at(b, e) != b'.';
            self.put(p, e, if types || last { TYPE_NAME } else { NAMESPACE });
            if !more {
                return e;
            }
            self.put(e, e + 1, ACCESSOR);
            p = e + 1;
            e = name_run(b, p);
        }
    }

    /// A part `b[p..e]` of an option's name: in `( … )` an extension's, its package's parts
    /// before it.
    #[inline(always)]
    fn option_name(&mut self, p: usize, e: usize) {
        if !SOL {
            if self.top() == F_EXTENSION {
                return self.extension_part(p, e);
            }
            if self.rule != R_NONE {
                self.ruled(p, e);
            }
            if self.top() == F_OPTIONS {
                let builtin = self.word(p, e) & 1 << (AT + IN_OPTIONS) != 0;
                self.put(p, e, if builtin { OPTION_BUILTIN } else { OPTION_NAME });
                return;
            }
        }
        self.put_hot(p, e, OPTION_NAME);
    }

    /// A part `b[p..e]` of an extension's name in an option's: `validate`, protovalidate's and
    /// protoc-gen-validate's package, makes it a rule's.
    #[inline(never)]
    fn extension_part(&mut self, p: usize, e: usize) {
        let package = at(self.b, e) == b'.';
        if package && &self.b[p..e] == b"validate" {
            self.rule = R_RULES;
        }
        self.put(p, e, if package { NAMESPACE } else { OPTION_NAME });
    }

    /// A rule's part `b[p..e]` in a validation option: `pattern`'s value is a regex.
    #[cold]
    #[inline(never)]
    fn ruled(&mut self, p: usize, e: usize) {
        self.rule = if &self.b[p..e] == b"pattern" {
            R_PATTERN
        } else {
            R_RULES
        };
    }

    /// The text format's `[ … ]` name from `p`, past its `[`: an extension's
    /// (`[foo.bar.ext]`), or a type's after its URL's prefix (`[type.googleapis.com/foo.Bar]`).
    /// Its `]` is the code loop's.
    #[cold]
    #[inline(never)]
    fn extension_key(&mut self, mut p: usize) -> usize {
        let b = self.b;
        self.want = W_NONE;
        let mut url = false;
        p = skip_blanks(b, p);
        loop {
            let e = name_run(b, p);
            let c = at(b, e);
            let more = matches!(c, b'.' | b'/' | b'-' | b'%');
            let kind = match (more, url) {
                (true, _) => NAMESPACE,
                (_, true) => TYPE_NAME,
                _ => KEY,
            };
            self.put(p, e, kind);
            if !more {
                return e;
            }
            url |= c == b'/';
            self.put(e, e + 1, ACCESSOR);
            p = e + 1;
        }
    }
}
