//! GraphQL's documents, executable (operations, fragments) and type system (schemas, their
//! extensions) alike, one scanner of ada's own (X-209), from a floor probe (the same files built
//! with `ADA_PARSE_X209_SOL`): one loop over a line's bytes, a byte's action one load from a
//! table ([`ACT`]), a name read once, what it is told by where it stands ([`Scan::want`], a
//! byte, and the frame it's in) and looked up at most once ([`WORDS`]), and frames only for what
//! nests ([`Scan::frames`], four bits a level).
//!
//! The reading is the specification's (its October 2021 edition and the working draft) and
//! graphql-js' parser's: no word is reserved, so `type`, `query` and `on` are a field's names in
//! a selection, a keyword only where a definition starts; a line's end and a comma mean nothing,
//! so what the last token left carries over them as it stands.
//!
//! Where bat's grammar has no reading or derails: `extend`, `repeatable`, fragment spreads and
//! inline fragments (`...`), `implements` lists without `&`, `VARIABLE_DEFINITION`, descriptions
//! before operations and variables, `\u{…}` escapes. A field's alias is the alias, the field after
//! it the field (bat colors the field as an argument); what's declared has scopes no reference
//! has, for `o`.

pub(crate) mod hosted;
#[cfg(test)]
mod tests;
mod text;

use crate::emit::{Rules, Run, Runs, Sink, Spans};
use crate::prim::{char_len, name_run};
use crate::words::{Words, text_len};
use crate::{Out, State};

/// The floor probe (X-209's `sol`): a word its place's leaf, no built-in told apart, no alias
/// looked for, no escape read.
const SOL: bool = option_env!("ADA_PARSE_X209_SOL").is_some();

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
    COMMENT = "comment.line.graphql",
    COMMENT_MARK = "comment.line.graphql punctuation.definition.comment.graphql",
    // a string's leaves, five a kind: its text, then `BEGIN`, `END`, `ESCAPE`, `INVALID` past it;
    // a description's, then a value's, each `"…"` and `"""…"""`
    DESC = "string.quoted.double.graphql",
    _DESC_BEGIN = "string.quoted.double.graphql string.quoted.double.begin.graphql",
    _DESC_END = "string.quoted.double.graphql string.quoted.double.end.graphql",
    _DESC_ESCAPE = "string.quoted.double.graphql constant.character.escape.graphql",
    _DESC_INVALID = "string.quoted.double.graphql invalid.illegal.escape.graphql",
    DESC_BLOCK = "string.quoted.multiline.graphql",
    _DESC_BLOCK_BEGIN = "string.quoted.multiline.graphql string.quoted.multiline.begin.graphql",
    _DESC_BLOCK_END = "string.quoted.multiline.graphql string.quoted.multiline.end.graphql",
    _DESC_BLOCK_ESCAPE = "string.quoted.multiline.graphql constant.character.escape.graphql",
    _DESC_BLOCK_INVALID = "string.quoted.multiline.graphql invalid.illegal.escape.graphql",
    STR = "string.quoted.double.graphql",
    _STR_BEGIN = "string.quoted.double.graphql punctuation.definition.string.begin.graphql",
    _STR_END = "string.quoted.double.graphql punctuation.definition.string.end.graphql",
    _STR_ESCAPE = "string.quoted.double.graphql constant.character.escape.graphql",
    _STR_INVALID = "string.quoted.double.graphql invalid.illegal.escape.graphql",
    STR_BLOCK = "string.quoted.triple.graphql",
    _STR_BLOCK_BEGIN = "string.quoted.triple.graphql punctuation.definition.string.begin.graphql",
    _STR_BLOCK_END = "string.quoted.triple.graphql punctuation.definition.string.end.graphql",
    _STR_BLOCK_ESCAPE = "string.quoted.triple.graphql constant.character.escape.graphql",
    _STR_BLOCK_INVALID = "string.quoted.triple.graphql invalid.illegal.escape.graphql",
    // keywords
    QUERY = "keyword.declaration.query.graphql",
    MUTATION = "keyword.declaration.mutation.graphql",
    SUBSCRIPTION = "keyword.declaration.subscription.graphql",
    FRAGMENT = "keyword.declaration.fragment.graphql",
    SCHEMA = "keyword.declaration.schema.graphql",
    SCALAR = "keyword.declaration.scalar.graphql",
    TYPE = "keyword.declaration.type.graphql",
    INTERFACE = "keyword.declaration.type.interface.graphql",
    UNION = "keyword.declaration.type.union.graphql",
    ENUM = "keyword.declaration.type.enum.graphql",
    INPUT = "keyword.declaration.type.input.graphql",
    DIRECTIVE = "keyword.declaration.directive.graphql",
    EXTEND = "keyword.declaration.extend.graphql",
    IMPLEMENTS = "keyword.declaration.implements.graphql",
    REPEATABLE = "keyword.other.repeatable.graphql",
    // `on` before a type or a directive's locations, `query` and its kin in a schema's `{ … }`
    OTHER = "keyword.other.graphql",
    // what's declared, each a scope `o` reads
    QUERY_NAME = "entity.name.query.graphql",
    MUTATION_NAME = "entity.name.mutation.graphql",
    SUBSCRIPTION_NAME = "entity.name.subscription.graphql",
    FRAGMENT_NAME = "entity.name.fragment.graphql",
    SCALAR_NAME = "entity.name.type.scalar.graphql",
    OBJECT_NAME = "entity.name.type.object.graphql",
    INTERFACE_NAME = "entity.name.type.interface.graphql",
    UNION_NAME = "entity.name.type.union.graphql",
    ENUM_NAME = "entity.name.type.enum.graphql",
    INPUT_NAME = "entity.name.type.input.graphql",
    DIRECTIVE_NAME = "entity.name.definition.graphql",
    FIELD_DEF = "entity.name.field.definition.graphql",
    ENUM_VALUE_DEF = "entity.name.constant.graphql",
    // a selection's
    FIELD = "entity.name.field.graphql",
    ALIAS = "entity.name.field.alias.graphql",
    SPREAD_NAME = "variable.function.fragment.graphql",
    // an argument's, an input field's, a variable's where it's declared
    PARAM = "variable.parameter.graphql",
    // an input object's field, an argument's kin: bat's mapping key, which no theme colors, as one
    KEY = "meta.mapping.key.graphql variable.parameter.graphql",
    VAR_MARK = "punctuation.definition.variable.graphql",
    VAR = "variable.other.graphql",
    ANNOTATION_MARK = "punctuation.definition.annotation.graphql",
    ANNOTATION = "variable.function.annotation.graphql",
    ANNOTATION_BUILTIN = "variable.function.annotation.graphql support.function.graphql",
    TYPE_NAME = "variable.type.graphql",
    TYPE_BUILTIN = "variable.type.graphql support.type.graphql",
    LIST_TYPE = "storage.modifier.list.graphql",
    REQUIRED = "storage.modifier.required.graphql",
    LOCATION = "constant.language.graphql",
    NULL = "constant.language.null.graphql",
    TRUE = "constant.language.boolean.true.graphql",
    FALSE = "constant.language.boolean.false.graphql",
    ENUM_VALUE = "constant.other.graphql",
    INTEGER = "constant.numeric.integer.graphql",
    FLOAT = "constant.numeric.float.graphql",
    // operators and punctuation
    OPERATOR = "keyword.operator.graphql",
    SPREAD = "keyword.operator.spread.graphql",
    KEY_VALUE = "punctuation.separator.key-value.graphql",
    TYPE_SEPARATOR = "punctuation.separator.type.graphql",
    SEPARATOR = "punctuation.separator.sequence.graphql",
    BLOCK_BEGIN = "punctuation.section.block.begin.graphql",
    BLOCK_END = "punctuation.section.block.end.graphql",
    GROUP_BEGIN = "punctuation.section.group.begin.graphql",
    GROUP_END = "punctuation.section.group.end.graphql",
    LIST_BEGIN = "punctuation.section.sequence.begin.graphql",
    LIST_END = "punctuation.section.sequence.end.graphql",
    OBJECT_BEGIN = "punctuation.section.mapping.begin.graphql",
    OBJECT_END = "punctuation.section.mapping.end.graphql",
}

/// The kinds a language's other scanners may embed GraphQL with: every leaf's id.
pub const KINDS: usize = LEAVES.len();

/// The scopes under the language's base a kind carries, outermost first.
pub fn scopes(kind: u16) -> Vec<&'static str> {
    LEAVES.get(usize::from(kind)).map_or_else(Vec::new, |l| {
        l.split(' ').filter(|s| !s.is_empty()).collect()
    })
}

// A byte's action ([`ACT`]).
const A_OTHER: u8 = 0;
const A_SPACE: u8 = 1;
const A_NAME: u8 = 2;
/// A digit, or `-`.
const A_NUMBER: u8 = 3;
const A_QUOTE: u8 = 4;
const A_HASH: u8 = 5;
const A_COMMA: u8 = 6;
const A_COLON: u8 = 7;
const A_EQUALS: u8 = 8;
const A_BANG: u8 = 9;
const A_DOLLAR: u8 = 10;
const A_AT: u8 = 11;
const A_DOT: u8 = 12;
const A_BAR: u8 = 13;
const A_AMP: u8 = 14;
const A_LBRACE: u8 = 15;
const A_RBRACE: u8 = 16;
const A_LPAREN: u8 = 17;
const A_RPAREN: u8 = 18;
const A_LBRACKET: u8 = 19;
const A_RBRACKET: u8 = 20;
/// A byte past ASCII: none outside strings and comments but a byte order mark, so a character of
/// its own.
const A_WIDE: u8 = 21;

static ACT: [u8; 256] = {
    let mut t = [A_WIDE; 256];
    let mut c = 0;
    while c < 128 {
        let b = c as u8;
        t[c] = match b {
            b' ' | b'\t' | b'\r' | 0x0b | 0x0c => A_SPACE,
            b'a'..=b'z' | b'A'..=b'Z' | b'_' => A_NAME,
            b'0'..=b'9' | b'-' => A_NUMBER,
            b'"' => A_QUOTE,
            b'#' => A_HASH,
            b',' => A_COMMA,
            b':' => A_COLON,
            b'=' => A_EQUALS,
            b'!' => A_BANG,
            b'$' => A_DOLLAR,
            b'@' => A_AT,
            b'.' => A_DOT,
            b'|' => A_BAR,
            b'&' => A_AMP,
            b'{' => A_LBRACE,
            b'}' => A_RBRACE,
            b'(' => A_LPAREN,
            b')' => A_RPAREN,
            b'[' => A_LBRACKET,
            b']' => A_RBRACKET,
            _ => A_OTHER,
        };
        c += 1;
    }
    t
};

// The frames, four bits a level in [`Scan::frames`]. 0 is the document's, or a level lost past
// the sixteen.
const F_DOC: u8 = 0;
/// A selection set's `{ … }`: fields, spreads, inline fragments.
const F_SELECTION: u8 = 1;
/// An object's or an interface's fields' `{ … }`.
const F_FIELDS: u8 = 2;
/// An input object's fields' `{ … }`: input values.
const F_INPUT: u8 = 3;
/// An enum's values' `{ … }`.
const F_ENUM: u8 = 4;
/// A schema's root operation types' `{ … }`.
const F_SCHEMA: u8 = 5;
/// An object value's `{ … }`.
const F_OBJECT: u8 = 6;
/// A field's or a directive's arguments' `( … )`.
const F_ARGS: u8 = 7;
/// A field's or a directive's arguments' definition's `( … )`: input values.
const F_ARGDEFS: u8 = 8;
/// An operation's variables' `( … )`.
const F_VARDEFS: u8 = 9;
/// A list value's `[ … ]`.
const F_LIST: u8 = 10;
/// A list type's `[ … ]`.
const F_LISTTYPE: u8 = 11;
/// The bits of a level.
const FW: u32 = 4;

/// Whether a `}` closes a frame of `kind`.
#[inline(always)]
const fn is_brace(kind: u8) -> bool {
    matches!(kind, F_SELECTION..=F_OBJECT)
}

// What the next name is ([`Scan::want`], five bits of [`State::arg`]).
/// What starts the frame's next item: a definition's keyword, a field, an argument's name, a
/// value in a list.
const W_START: u8 = 0;
/// A type: after a definition's `:`, `on`, `implements`, `&`, a union's `=` and `|`.
const W_TYPE: u8 = 1;
/// After a type's name or its `]`: in a document an `implements` list's next type, without its
/// `&`.
const W_AFTER_TYPE: u8 = 2;
/// A value, after an argument's `:` or a default's `=`.
const W_VALUE: u8 = 3;
// What a definition's keyword declares, then an operation's name (bits of `DECLARED`).
const W_SCALAR: u8 = 4;
const W_OBJECT: u8 = 5;
const W_INTERFACE: u8 = 6;
const W_UNION: u8 = 7;
const W_ENUM: u8 = 8;
const W_INPUT: u8 = 9;
const W_QUERY: u8 = 10;
const W_MUTATION: u8 = 11;
const W_SUBSCRIPTION: u8 = 12;
/// What `fragment` declares.
const W_FRAGMENT: u8 = 13;
/// `on`, after a fragment's name.
const W_ON: u8 = 14;
/// After `...`: `on`, or a fragment's name.
const W_SPREAD: u8 = 15;
/// After a definition's name, its variables or arguments: `implements`, `repeatable`, a
/// directive's `on`.
const W_HEAD: u8 = 16;
/// After `directive`: its `@name`.
const W_DIRECTIVE: u8 = 17;
/// A directive's location, after its `on` or a `|`.
const W_LOCATION: u8 = 18;
/// After a location: a `|` or the next definition.
const W_LOCATED: u8 = 19;
/// A field's name, after its alias' `:`.
const W_ALIASED: u8 = 20;
/// After a directive's or a fragment spread's name: its `(` opens arguments.
const W_ANNOTATED: u8 = 21;

/// What the name a declaration's keyword asks for is, by [`Scan::want`].
static DECLARED: [u16; 32] = {
    let mut t = [0; 32];
    t[W_SCALAR as usize] = SCALAR_NAME;
    t[W_OBJECT as usize] = OBJECT_NAME;
    t[W_INTERFACE as usize] = INTERFACE_NAME;
    t[W_UNION as usize] = UNION_NAME;
    t[W_ENUM as usize] = ENUM_NAME;
    t[W_INPUT as usize] = INPUT_NAME;
    t[W_QUERY as usize] = QUERY_NAME;
    t[W_MUTATION as usize] = MUTATION_NAME;
    t[W_SUBSCRIPTION as usize] = SUBSCRIPTION_NAME;
    t
};

// What a word is ([`WORDS`], [`INFO`]): its leaf in the low byte, then the next `want`, then the
// frame the next `{` or `(` opens, then where it is one, a bit a place.
const NEXT: u32 = 8;
const HEAD: u32 = 13;
const AT: u32 = 17;
/// A definition's first word.
const AT_DOC: u32 = 0;
/// After a definition's name: `implements`, `repeatable`, `on`.
const AT_HEAD: u32 = 1;
/// A value: `true`, `false`, `null`.
const AT_VALUE: u32 = 2;
/// A type the specification defines.
const AT_TYPE: u32 = 3;
/// A directive the specification defines.
const AT_ANNOTATION: u32 = 4;
/// A directive's location.
const AT_LOCATION: u32 = 5;
/// In a schema's `{ … }`.
const AT_SCHEMA: u32 = 6;
/// `on`, after a fragment's name or `...`.
const AT_ON: u32 = 7;

const fn word(leaf: u16, next: u8, head: u8, places: &[u32]) -> u32 {
    let mut w = leaf as u32 | (next as u32) << NEXT | (head as u32) << HEAD;
    let mut i = 0;
    while i < places.len() {
        w |= 1 << (AT + places[i]);
        i += 1;
    }
    w
}

const fn place(leaf: u16, at: u32) -> u32 {
    word(leaf, W_START, 0, &[at])
}

const fn location() -> u32 {
    place(LOCATION, AT_LOCATION)
}

/// The words, each with what it is.
const WORD_LIST: &[(&[u8], u32)] = &[
    (
        b"query",
        word(QUERY, W_QUERY, F_SELECTION, &[AT_DOC, AT_SCHEMA]),
    ),
    (
        b"mutation",
        word(MUTATION, W_MUTATION, F_SELECTION, &[AT_DOC, AT_SCHEMA]),
    ),
    (
        b"subscription",
        word(
            SUBSCRIPTION,
            W_SUBSCRIPTION,
            F_SELECTION,
            &[AT_DOC, AT_SCHEMA],
        ),
    ),
    (
        b"fragment",
        word(FRAGMENT, W_FRAGMENT, F_SELECTION, &[AT_DOC]),
    ),
    (b"schema", word(SCHEMA, W_HEAD, F_SCHEMA, &[AT_DOC])),
    (b"scalar", word(SCALAR, W_SCALAR, 0, &[AT_DOC])),
    (b"type", word(TYPE, W_OBJECT, F_FIELDS, &[AT_DOC])),
    (
        b"interface",
        word(INTERFACE, W_INTERFACE, F_FIELDS, &[AT_DOC]),
    ),
    (b"union", word(UNION, W_UNION, 0, &[AT_DOC])),
    (b"enum", word(ENUM, W_ENUM, F_ENUM, &[AT_DOC])),
    (b"input", word(INPUT, W_INPUT, F_INPUT, &[AT_DOC])),
    (
        b"directive",
        word(DIRECTIVE, W_DIRECTIVE, F_ARGDEFS, &[AT_DOC]),
    ),
    (b"extend", word(EXTEND, W_START, 0, &[AT_DOC])),
    (b"implements", word(IMPLEMENTS, W_TYPE, 0, &[AT_HEAD])),
    (b"repeatable", word(REPEATABLE, W_HEAD, 0, &[AT_HEAD])),
    (b"on", word(OTHER, W_LOCATION, 0, &[AT_HEAD, AT_ON])),
    (b"true", place(TRUE, AT_VALUE)),
    (b"false", place(FALSE, AT_VALUE)),
    (b"null", place(NULL, AT_VALUE)),
    (b"Int", place(TYPE_BUILTIN, AT_TYPE)),
    (b"Float", place(TYPE_BUILTIN, AT_TYPE)),
    (b"String", place(TYPE_BUILTIN, AT_TYPE)),
    (b"Boolean", place(TYPE_BUILTIN, AT_TYPE)),
    (b"ID", place(TYPE_BUILTIN, AT_TYPE)),
    // the specification's, then incremental delivery's (graphql-js 17)
    (b"skip", place(ANNOTATION_BUILTIN, AT_ANNOTATION)),
    (b"include", place(ANNOTATION_BUILTIN, AT_ANNOTATION)),
    (b"deprecated", place(ANNOTATION_BUILTIN, AT_ANNOTATION)),
    (b"specifiedBy", place(ANNOTATION_BUILTIN, AT_ANNOTATION)),
    (b"oneOf", place(ANNOTATION_BUILTIN, AT_ANNOTATION)),
    (b"defer", place(ANNOTATION_BUILTIN, AT_ANNOTATION)),
    (b"stream", place(ANNOTATION_BUILTIN, AT_ANNOTATION)),
    (b"QUERY", location()),
    (b"MUTATION", location()),
    (b"SUBSCRIPTION", location()),
    (b"FIELD", location()),
    (b"FRAGMENT_DEFINITION", location()),
    (b"FRAGMENT_SPREAD", location()),
    (b"INLINE_FRAGMENT", location()),
    (b"VARIABLE_DEFINITION", location()),
    (b"SCHEMA", location()),
    (b"SCALAR", location()),
    (b"OBJECT", location()),
    (b"FIELD_DEFINITION", location()),
    (b"ARGUMENT_DEFINITION", location()),
    (b"INTERFACE", location()),
    (b"UNION", location()),
    (b"ENUM", location()),
    (b"ENUM_VALUE", location()),
    (b"INPUT_OBJECT", location()),
    (b"INPUT_FIELD_DEFINITION", location()),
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

// What a line's start goes on with ([`Scan::mode`]).
const M_CODE: u8 = 0;
/// A description's `"""…"""`.
const M_DESC_BLOCK: u8 = 1;
/// A value's `"""…"""`.
const M_STR_BLOCK: u8 = 2;
/// A value's `"…"` cut at a host's stop, its text going on after it ([`hosted`]).
const M_STR_CUT: u8 = 3;

/// Lex `b`, a line of GraphQL without its `\n`, from `state`.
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
    /// What each open frame is ([`F_SELECTION`]…), four bits a level, the innermost lowest; past
    /// sixteen the outer ones are lost. No kind is 0, so no depth is kept.
    frames: u64,
    /// What the next name is ([`W_START`]…).
    want: u8,
    /// The frame the next `{` (or `(`, a directive's) opens in a document, by the keyword before
    /// it, or 0: an operation's selection set.
    head: u8,
    /// What the line starts in ([`M_CODE`]…).
    mode: u8,
    /// In another language's template ([`hosted`]): [`hosted::HOST_KIND`], its bits set on each
    /// kind.
    host: u16,
    /// In a template: the line ends at a stop of the host's, not its end, so a `"…"` string open
    /// there goes on after it.
    cut: bool,
    k: K,
    out: &'b mut Out<'c>,
}

/// The byte at `p`, `\n` at the line's end.
#[inline(always)]
fn at(b: &[u8], p: usize) -> u8 {
    b.get(p).copied().unwrap_or(b'\n')
}

impl<'b, 'c, K: Sink> Scan<'b, 'c, K> {
    #[inline(always)]
    fn new(b: &'b [u8], out: &'b mut Out<'c>, k: K) -> Self {
        Scan {
            b,
            frames: 0,
            want: W_START,
            head: 0,
            mode: M_CODE,
            host: 0,
            cut: false,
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
        self.want = (a & 0x1f) as u8;
        self.head = (a >> 5 & 0xf) as u8;
        self.mode = (a >> 9 & 3) as u8;
    }

    /// The state the scan's last line left: every field as it is, so a block lexes as its lines
    /// do one at a time.
    #[inline(always)]
    fn state(&self) -> State {
        let mut s = State::default();
        s.set_word(self.frames);
        s.arg = u16::from(self.want) | u16::from(self.head) << 5 | u16::from(self.mode) << 9;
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
        let kind = kind | self.host;
        self.k.merge_call(&mut self.out, s, e, kind);
    }

    /// A write inlined, for the common tokens.
    #[inline(always)]
    fn put_hot(&mut self, s: usize, e: usize, kind: u16) {
        let kind = kind | self.host;
        self.k.merge(&mut self.out, s, e, kind);
    }

    /// What opened the innermost frame, 0 for the document.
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

    /// A value ends: the frame's next item may start.
    #[inline(always)]
    fn after_value(&mut self) {
        self.want = W_START;
    }

    /// Whether a value stands next: after `:` or `=`, or in a list.
    #[inline(always)]
    fn at_value(&self) -> bool {
        self.want == W_VALUE || self.top() == F_LIST
    }

    /// The line; its code out of line where `SHARED` ([`Scan::code_shared`]).
    #[inline(always)]
    fn lex_line<const SHARED: bool>(&mut self) {
        if SHARED {
            self.code_shared(0);
        } else {
            self.code();
        }
    }

    /// The line's code from `p` out of line: on the run sink, one copy that the line API, blocks
    /// and other languages' templates ([`hosted`]) share; on the span sink, which ada doesn't
    /// hold, inlined in the line API.
    #[inline(never)]
    fn code_shared(&mut self, p: usize) {
        self.code_at(p);
    }

    /// The line's code.
    #[inline(always)]
    fn code(&mut self) {
        self.code_at(0);
    }

    /// The line's code from `p`.
    #[inline(always)]
    fn code_at(&mut self, mut p: usize) {
        let b = self.b;
        let n = b.len();
        if self.mode != M_CODE {
            p = if self.mode == M_STR_CUT {
                self.string_rest(p)
            } else {
                self.block_string_line(p)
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
                A_NUMBER => self.number(p),
                A_QUOTE => self.string(p),
                A_HASH => {
                    self.put_hot(p, p + 1, COMMENT_MARK);
                    self.put_hot(p + 1, n, COMMENT);
                    n
                }
                A_COMMA => {
                    self.put_hot(p, p + 1, SEPARATOR);
                    p + 1
                }
                A_COLON => self.colon(p),
                A_EQUALS => {
                    self.put(p, p + 1, KEY_VALUE);
                    // a union's members in a document, else a default value
                    self.want = if self.top() == F_DOC { W_TYPE } else { W_VALUE };
                    p + 1
                }
                A_BANG => {
                    self.put_hot(p, p + 1, REQUIRED);
                    p + 1
                }
                A_DOLLAR => self.variable(p),
                A_AT => self.annotation(p),
                A_DOT => {
                    // a spread in a selection set; elsewhere an elision of documentation's
                    if b.get(p..p + 3) == Some(b"...") && self.top() == F_SELECTION {
                        self.put(p, p + 3, SPREAD);
                        self.want = W_SPREAD;
                        p + 3
                    } else {
                        p + 1
                    }
                }
                A_BAR => {
                    self.put(p, p + 1, OPERATOR);
                    self.want = if matches!(self.want, W_LOCATION | W_LOCATED) {
                        W_LOCATION
                    } else {
                        W_TYPE
                    };
                    p + 1
                }
                A_AMP => {
                    self.put(p, p + 1, OPERATOR);
                    self.want = W_TYPE;
                    p + 1
                }
                A_LBRACE => self.lbrace(p),
                A_RBRACE => self.rbrace(p),
                A_LPAREN => self.lparen(p),
                A_RPAREN => self.rparen(p),
                A_LBRACKET => self.lbracket(p),
                A_RBRACKET => self.rbracket(p),
                A_WIDE => p + char_len(c).min(n - p),
                _ => p + 1,
            };
            debug_assert!(p > from, "the code loop stood at {from}");
        }
    }

    /// `:` at `p`: an alias' in a selection, an argument's or an object field's before a value,
    /// else a definition's before a type.
    #[inline(always)]
    fn colon(&mut self, p: usize) -> usize {
        let (kind, want) = match self.top() {
            F_SELECTION => (KEY_VALUE, W_ALIASED),
            F_ARGS | F_OBJECT => (KEY_VALUE, W_VALUE),
            F_VARDEFS => (TYPE_SEPARATOR, W_TYPE),
            _ => (KEY_VALUE, W_TYPE),
        };
        self.put_hot(p, p + 1, kind);
        self.want = want;
        p + 1
    }

    /// `{` at `p`: an object where a value stands, else a selection set, or the body of what the
    /// definition declares.
    #[inline(always)]
    fn lbrace(&mut self, p: usize) -> usize {
        let top = self.top();
        if self.at_value() {
            self.put_hot(p, p + 1, OBJECT_BEGIN);
            self.push(F_OBJECT);
        } else {
            self.put_hot(p, p + 1, BLOCK_BEGIN);
            let kind = if top != F_DOC {
                F_SELECTION
            } else if is_brace(self.head) {
                self.head
            } else {
                F_SELECTION
            };
            self.head = 0;
            self.push(kind);
        }
        self.want = W_START;
        p + 1
    }

    /// `}` at `p`: the innermost brace closed, what was left open in it dropped; a stray one
    /// nothing.
    #[inline(always)]
    fn rbrace(&mut self, p: usize) -> usize {
        while self.top() > F_OBJECT {
            self.pop();
        }
        let kind = self.top();
        self.put_hot(
            p,
            p + 1,
            if kind == F_OBJECT {
                OBJECT_END
            } else {
                BLOCK_END
            },
        );
        if is_brace(kind) {
            self.pop();
        }
        self.want = W_START;
        p + 1
    }

    /// `(` at `p`: a directive's or a field's arguments, a field's or a directive's arguments'
    /// definition, an operation's variables.
    #[inline(always)]
    fn lparen(&mut self, p: usize) -> usize {
        self.put_hot(p, p + 1, GROUP_BEGIN);
        let kind = match self.top() {
            _ if self.want == W_ANNOTATED => F_ARGS,
            F_SELECTION => F_ARGS,
            F_DOC if self.head == F_ARGDEFS => F_ARGDEFS,
            F_DOC => F_VARDEFS,
            _ => F_ARGDEFS,
        };
        self.push(kind);
        self.want = W_START;
        p + 1
    }

    /// `)` at `p`: the innermost parenthesis closed, what was left open in it dropped.
    #[inline(always)]
    fn rparen(&mut self, p: usize) -> usize {
        self.put_hot(p, p + 1, GROUP_END);
        while self.top() >= F_LIST || self.top() == F_OBJECT {
            self.pop();
        }
        if matches!(self.top(), F_ARGS..=F_VARDEFS) {
            self.pop();
        }
        self.want = W_HEAD;
        p + 1
    }

    /// `[` at `p`: a list type where a type stands, else a list value.
    #[inline(always)]
    fn lbracket(&mut self, p: usize) -> usize {
        if self.want == W_TYPE {
            self.put_hot(p, p + 1, LIST_TYPE);
            self.push(F_LISTTYPE);
        } else {
            self.put_hot(p, p + 1, LIST_BEGIN);
            self.push(F_LIST);
            self.want = W_VALUE;
        }
        p + 1
    }

    /// `]` at `p`: the innermost bracket closed, what was left open in it dropped.
    #[inline(always)]
    fn rbracket(&mut self, p: usize) -> usize {
        while self.top() == F_OBJECT {
            self.pop();
        }
        match self.top() {
            F_LISTTYPE => {
                self.put_hot(p, p + 1, LIST_TYPE);
                self.pop();
                self.want = W_AFTER_TYPE;
            }
            F_LIST => {
                self.put_hot(p, p + 1, LIST_END);
                self.pop();
                self.after_value();
            }
            _ => self.put(p, p + 1, LIST_END),
        }
        p + 1
    }

    /// `$` at `p` and the name after it: a variable's declaration in an operation's variables, a
    /// value elsewhere.
    #[inline(always)]
    fn variable(&mut self, p: usize) -> usize {
        let e = name_run(self.b, p + 1);
        self.put(p, p + 1, VAR_MARK);
        if self.top() == F_VARDEFS && self.want != W_VALUE {
            self.put(p + 1, e, PARAM);
        } else {
            self.put(p + 1, e, VAR);
            self.after_value();
        }
        e
    }

    /// `@` at `p` and the name after it: a directive's, declared after `directive`.
    #[inline(always)]
    fn annotation(&mut self, p: usize) -> usize {
        let e = name_run(self.b, p + 1);
        self.put(p, p + 1, ANNOTATION_MARK);
        if self.want == W_DIRECTIVE {
            self.put(p + 1, e, DIRECTIVE_NAME);
            self.want = W_HEAD;
            return e;
        }
        let kind = if SOL || self.word(p + 1, e) & 1 << (AT + AT_ANNOTATION) == 0 {
            ANNOTATION
        } else {
            ANNOTATION_BUILTIN
        };
        self.put(p + 1, e, kind);
        self.want = W_ANNOTATED;
        e
    }

    /// What `b[s..e]` is, 0 for a word of none.
    #[inline(always)]
    fn word(&self, s: usize, e: usize) -> u32 {
        WORDS.value(&self.b[s..e], &INFO)
    }

    /// A name at `p`, by what stands there.
    #[inline(always)]
    fn name(&mut self, p: usize) -> usize {
        let e = name_run(self.b, p + 1);
        match self.want {
            W_START | W_ANNOTATED | W_LOCATED => self.item(p, e),
            W_VALUE => self.value(p, e),
            W_TYPE => self.type_name(p, e),
            W_SCALAR..=W_SUBSCRIPTION => {
                self.put_hot(p, e, DECLARED[usize::from(self.want & 0x1f)]);
                self.want = W_HEAD;
            }
            W_ALIASED => {
                self.put_hot(p, e, FIELD);
                self.want = W_START;
            }
            _ => {
                if !self.name_rare(p, e) {
                    self.item(p, e);
                }
            }
        }
        e
    }

    /// A name `b[p..e]` where a type stands: one the specification defines, or another.
    #[inline(always)]
    fn type_name(&mut self, p: usize, e: usize) {
        let kind = if SOL || self.word(p, e) & 1 << (AT + AT_TYPE) == 0 {
            TYPE_NAME
        } else {
            TYPE_BUILTIN
        };
        self.put_hot(p, e, kind);
        self.want = W_AFTER_TYPE;
    }

    /// A name `b[p..e]` where a value stands: `true`, `false`, `null`, else an enum's value.
    #[inline(always)]
    fn value(&mut self, p: usize, e: usize) {
        let w = self.word(p, e);
        let kind = if w & 1 << (AT + AT_VALUE) != 0 {
            (w & 0xff) as u16
        } else {
            ENUM_VALUE
        };
        self.put_hot(p, e, kind);
        self.after_value();
    }

    /// A name `b[p..e]` that starts the frame's next item.
    #[inline(always)]
    fn item(&mut self, p: usize, e: usize) {
        let kind = match self.top() {
            F_DOC => return self.definition(p, e),
            F_SELECTION => {
                if !SOL && self.aliased(e) {
                    ALIAS
                } else {
                    FIELD
                }
            }
            F_FIELDS => FIELD_DEF,
            F_INPUT | F_ARGDEFS | F_ARGS => PARAM,
            F_ENUM => ENUM_VALUE_DEF,
            F_OBJECT => KEY,
            F_LIST => return self.value(p, e),
            F_LISTTYPE => return self.type_name(p, e),
            F_SCHEMA if self.word(p, e) & 1 << (AT + AT_SCHEMA) != 0 => OTHER,
            _ => 0,
        };
        self.want = W_START;
        if kind != 0 {
            self.put_hot(p, e, kind);
        }
    }

    /// Whether the name ending at `e` is an alias: a `:` follows it on its line.
    #[inline(always)]
    fn aliased(&self, mut e: usize) -> bool {
        let b = self.b;
        while e < b.len() && matches!(b[e], b' ' | b'\t') {
            e += 1;
        }
        at(b, e) == b':'
    }

    /// A word `b[p..e]` where a definition starts: its keyword, else, before a `(` or a `{`, a
    /// field of a selection set documentation shows without its braces, else nothing GraphQL has.
    #[inline(always)]
    fn definition(&mut self, p: usize, e: usize) {
        let w = self.word(p, e);
        if w & 1 << (AT + AT_DOC) != 0 {
            self.put_hot(p, e, (w & 0xff) as u16);
            self.want = (w >> NEXT & 0x1f) as u8;
            self.head = (w >> HEAD & 0xf) as u8;
        } else {
            self.want = W_START;
            if !SOL {
                self.snippet(p, e);
            }
        }
    }

    /// A word `b[p..e]` that GraphQL has no definition for: a field where a `(` or a `{` follows
    /// it on its line, its `(` the arguments'.
    #[cold]
    #[inline(never)]
    fn snippet(&mut self, p: usize, mut e0: usize) {
        let b = self.b;
        let e = e0;
        while e0 < b.len() && matches!(b[e0], b' ' | b'\t') {
            e0 += 1;
        }
        if matches!(at(b, e0), b'(' | b'{') {
            self.put(p, e, FIELD);
            self.want = W_ANNOTATED;
            self.head = 0;
        }
    }

    /// A name `b[p..e]` after a fragment's head, a spread, a definition's name, `directive` or a
    /// location, a type in a document: whether it was one of those, else it starts an item (the
    /// caller's, so the item's reading is inlined once).
    #[inline(never)]
    fn name_rare(&mut self, p: usize, e: usize) -> bool {
        let w = self.word(p, e);
        match self.want {
            W_FRAGMENT if w & 1 << (AT + AT_ON) == 0 => {
                self.put(p, e, FRAGMENT_NAME);
                self.want = W_ON;
            }
            W_FRAGMENT | W_ON | W_SPREAD if w & 1 << (AT + AT_ON) != 0 => {
                self.put(p, e, OTHER);
                self.want = W_TYPE;
            }
            W_SPREAD => {
                self.put(p, e, SPREAD_NAME);
                self.want = W_ANNOTATED;
            }
            W_HEAD if self.top() == F_DOC && w & 1 << (AT + AT_HEAD) != 0 => {
                self.put(p, e, (w & 0xff) as u16);
                self.want = (w >> NEXT & 0x1f) as u8;
            }
            W_LOCATION if w & 1 << (AT + AT_LOCATION) != 0 => {
                self.put(p, e, LOCATION);
                self.want = W_LOCATED;
            }
            // an `implements` list's next type without its `&`, as graphql-js' legacy SDL has it
            W_AFTER_TYPE if self.top() == F_DOC && w & 1 << (AT + AT_DOC) == 0 => {
                self.type_name(p, e);
            }
            _ => return false,
        }
        true
    }
}
