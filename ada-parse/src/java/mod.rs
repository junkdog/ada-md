//! Java on a scanner of ada's own (X-251), from a floor probe (the same files built with `ADA_PARSE_X251_SOL`), in
//! place of bat's `Java` and `Javadoc` compiled by hand and its code's frames on the C family's core: one loop over a
//! line's bytes, a byte's action one load from a table ([`ACT`]), a name read sixteen bytes a step and looked up once
//! ([`words`]), punctuation one `match`, tokens straight to the sink.
//!
//! What a name is comes from where it stands, in two bytes beside the frames: the token before ([`Scan::prev`]) and,
//! where the name isn't code's, what is expected there ([`Scan::head`]: a member's type, the name it declares, a
//! parameter, a base, a label's constant…), each token setting them for the next. The frames ([`Scan::frames`], five
//! bits a level) say what each open bracket opened; what stands after one closes comes from its kind and the frame it
//! closes into, so nothing is kept a level. Three lookaheads only, each bounded: a `<` after a name of one capital or
//! all capitals ([`targs_end`]; after any other type's name it opens arguments), a `(` where an operand starts
//! ([`lambda_ahead`]), and the byte after a name. A package's path in code is found at its type's name and its
//! names written then ([`Scan::package_path`]).
//!
//! Kinds are bat's leaves, `meta.annotation` (the one meta scope a theme keys on) a bit beside them, an embedded
//! regex's or SQL's kinds in windows of their own ([`scopes`]).
//!
//! **Java's readings where bat's grammar has none** (X-233's, kept): records, `sealed` types, a switch's arrows,
//! patterns, guards and `yield`, `///` comments, a file's methods without a class, module imports, types declared in a
//! block. `record`, `sealed`, `yield`, `when`, `permits` and `module` stay names where Java has them so. **And X-251's:**
//! an enum's constants and a class's fields wherever their line starts, a name in capitals before a name a type
//! (`DTO dto`), Javadoc's tags bat has none of, `List<String>` in Javadoc text and no HTML tag ([`doc`]).
//!
//! **Broken code repairs itself:** a `;` drops the brackets its statement left open, a `}` what its brace holds; a stray
//! closer is marked, and what follows it reads as alone.

mod doc;
mod names;
mod text;
mod words;

#[cfg(test)]
mod tests;

use crate::emit::{Mark, Rules, Run, Runs, Sink, Spans};
use crate::prim::{char_len, find_in, name_run};
use crate::regex;
use crate::sql;
use crate::{Out, State};

/// The floor probe (X-251's `sol`): every word its leaf, every bracket a frame; no declaration, parameter, type
/// argument, annotation's arguments, label, SQL or regex read, Javadoc its text.
const SOL: bool = option_env!("ADA_PARSE_X251_SOL").is_some();

/// Bits of a kind past its leaf: the HTML string or comment that holds it in Javadoc.
const WRAP: u16 = 1 << 8;
/// In Javadoc's text.
const W_JD: u16 = WRAP;
const W_DQ: u16 = 2 * WRAP;
const W_SQ: u16 = 3 * WRAP;
const W_UNQ: u16 = 4 * WRAP;
const W_HCOMMENT: u16 = 5 * WRAP;
const W_ATTR: u16 = 6 * WRAP;
/// In a regex in a string: the leaf is the regex's kind.
const W_RE: u16 = 7 * WRAP;
const _: () = assert!(regex::KINDS <= WRAP as usize);
/// SQL in a `"…"` string, then in a text block: the leaf is SQL's kind.
const W_SQL: u16 = 8 * WRAP;
const W_SQL_TB: u16 = 9 * WRAP;
const _: () = assert!(sql::KINDS <= WRAP as usize);
/// In an annotation (`meta.annotation`).
const ANNOT: u16 = 16 * WRAP;

macro_rules! leaves {
    ($($name:ident = $s:literal,)*) => {
        crate::strs! {
            /// The leaves: a token's scopes, under what [`WRAP`] adds.
            static LEAVES = [$($s,)*]
        }
        #[allow(non_camel_case_types, clippy::upper_case_acronyms)]
        #[repr(u16)]
        enum Leaf { $($name,)* }
        $(const $name: u16 = Leaf::$name as u16;)*
    };
}

#[rustfmt::skip]
leaves! {
    PLAIN = "",
    LINE_TEXT = "comment.line.double-slash.java",
    LINE_MARK = "comment.line.double-slash.java punctuation.definition.comment.java",
    BLOCK_TEXT = "comment.block.java",
    BLOCK_MARK = "comment.block.java punctuation.definition.comment.java",
    EMPTY_COMMENT = "comment.block.empty.java punctuation.definition.comment.java",
    ILLEGAL_KEYWORD = "invalid.illegal.keyword.java",
    DQ = "string.quoted.double.java",
    DQ_BEGIN = "string.quoted.double.java punctuation.definition.string.begin.java",
    DQ_END = "string.quoted.double.java punctuation.definition.string.end.java",
    DQ_ESCAPE = "string.quoted.double.java constant.character.escape.java",
    TB = "string.quoted.triple.java",
    TB_BEGIN = "string.quoted.triple.java punctuation.definition.string.begin.java",
    TB_END = "string.quoted.triple.java punctuation.definition.string.end.java",
    TB_ESCAPE = "string.quoted.triple.java constant.character.escape.java",
    SQ = "string.quoted.single.java",
    SQ_BEGIN = "string.quoted.single.java punctuation.definition.string.begin.java",
    SQ_END = "string.quoted.single.java punctuation.definition.string.end.java",
    SQ_ESCAPE = "string.quoted.single.java constant.character.escape.java",
    LANGUAGE = "constant.language.java",
    VAR_LANGUAGE = "variable.language.java",
    HEX_FLOAT = "constant.numeric.float.hexadecimal.java",
    HEX_FLOAT_PREFIX = "constant.numeric.float.hexadecimal.java punctuation.definition.numeric.hexadecimal.java",
    HEX_FLOAT_DOT = "constant.numeric.float.hexadecimal.java punctuation.separator.decimal.java",
    FLOAT = "constant.numeric.float.decimal.java",
    FLOAT_DOT = "constant.numeric.float.decimal.java punctuation.separator.decimal.java",
    FLOAT_SUFFIX = "constant.numeric.float.decimal.java storage.type.numeric.java",
    BIN = "constant.numeric.integer.binary.java",
    BIN_PREFIX = "constant.numeric.integer.binary.java punctuation.definition.numeric.binary.java",
    BIN_SUFFIX = "constant.numeric.integer.binary.java storage.type.numeric.java",
    HEX = "constant.numeric.integer.hexadecimal.java",
    HEX_PREFIX = "constant.numeric.integer.hexadecimal.java punctuation.definition.numeric.hexadecimal.java",
    HEX_SUFFIX = "constant.numeric.integer.hexadecimal.java storage.type.numeric.java",
    OCT = "constant.numeric.integer.octal.java",
    OCT_INVALID = "constant.numeric.integer.octal.java invalid.illegal.numeric.java",
    OCT_PREFIX = "constant.numeric.integer.octal.java punctuation.definition.numeric.octal.java",
    OCT_SUFFIX = "constant.numeric.integer.octal.java storage.type.numeric.java",
    DEC = "constant.numeric.integer.decimal.java",
    DEC_SUFFIX = "constant.numeric.integer.decimal.java storage.type.numeric.java",
    ASSIGN = "keyword.operator.assignment.java",
    TERNARY = "keyword.operator.ternary.java",
    INSTANCEOF = "keyword.operator.word.instanceof.java",
    BITSHIFT = "keyword.operator.bitshift.java",
    COMPARISON = "keyword.operator.comparison.java",
    INCDEC = "keyword.operator.increment-decrement.java",
    ARITH = "keyword.operator.arithmetic.java",
    LOGICAL = "keyword.operator.logical.java",
    BITWISE = "keyword.operator.bitwise.java",
    WILDCARD = "keyword.operator.wildcard.java",
    ASTERISK = "keyword.operator.wildcard.asterisk.java",
    BOUNDS_AND = "keyword.operator.multiple-bounds.java",
    VARIADIC = "keyword.operator.variadic.java",
    DOT = "punctuation.accessor.dot.java",
    DOUBLE_COLON = "punctuation.accessor.double-colon.java",
    COMMA = "punctuation.separator.comma.java",
    TERMINATOR = "punctuation.terminator.java",
    PAREN_BEGIN = "punctuation.section.parens.begin.java",
    PAREN_END = "punctuation.section.parens.end.java",
    BRACKET_BEGIN = "punctuation.section.brackets.begin.java",
    BRACKET_END = "punctuation.section.brackets.end.java",
    BRACE_BEGIN = "punctuation.section.braces.begin.java",
    BRACE_END = "punctuation.section.braces.end.java",
    BLOCK_BEGIN = "punctuation.section.block.begin.java",
    BLOCK_END = "punctuation.section.block.end.java",
    GENERIC_BEGIN = "punctuation.definition.generic.begin.java",
    GENERIC_END = "punctuation.definition.generic.end.java",
    DIAMOND = "punctuation.definition.generic.diamond.java",
    BAR = "punctuation.separator.bar.java",
    EXPR_SEP = "punctuation.separator.expressions.java",
    ANNOT_MARK = "punctuation.definition.annotation.java",
    MODIFIER = "storage.modifier.java",
    ARRAY_MOD = "storage.modifier.array.java",
    PRIMITIVE = "storage.type.primitive.java",
    VOID = "storage.type.void.java",
    STORAGE_TYPE = "storage.type.java",
    STORAGE_TYPE_MARK = "storage.type.java punctuation.definition.type.java",
    VAR = "storage.type.var.java",
    ARROW = "storage.type.function.anonymous.java",
    NEW = "keyword.other.storage.new.java",
    CATCH_KW = "keyword.control.exception.catch.java",
    FINALLY_KW = "keyword.control.exception.finally.java",
    TRY_KW = "keyword.control.exception.try.java",
    ASSERT_KW = "keyword.control.flow.assert.java",
    BREAK_KW = "keyword.control.flow.break.java",
    CONTINUE_KW = "keyword.control.flow.continue.java",
    RETURN_KW = "keyword.control.flow.return.java",
    THROW_KW = "keyword.control.flow.throw.java",
    IF_KW = "keyword.control.conditional.if.java",
    ELSE_KW = "keyword.control.conditional.else.java",
    SWITCH_KW = "keyword.control.conditional.switch.java",
    CASE_KW = "keyword.control.conditional.case.java",
    DEFAULT_KW = "keyword.control.conditional.default.java",
    DO_KW = "keyword.control.loop.do-while.java",
    FOR_KW = "keyword.control.loop.for.java",
    WHILE_KW = "keyword.control.loop.while.java",
    IMPORT_KW = "keyword.control.import.java",
    STATIC_KW = "keyword.control.import.static.java",
    PACKAGE_KW = "keyword.other.package.java",
    EXTENDS_KW = "keyword.declaration.extends.java",
    IMPLEMENTS_KW = "keyword.declaration.implements.java",
    SUPER_KW = "keyword.declaration.super.java",
    THROWS_KW = "keyword.declaration.throws.java",
    DEFAULT_DECL = "keyword.declaration.default.java",
    EXPORTS_KW = "keyword.other.module.exports.java",
    OPENS_KW = "keyword.other.module.opens.java",
    REQUIRES_KW = "keyword.other.module.requires.java",
    USES_KW = "keyword.other.module.uses.java",
    PROVIDES_KW = "keyword.other.module.provides.java",
    TO_KW = "keyword.other.module.to.java",
    WITH_KW = "keyword.other.module.with.java",
    TRANSITIVE_KW = "keyword.other.module.transitive.java",
    FUNCTION_CALL = "variable.function.java",
    FUNCTION_REF = "variable.function.reference.java",
    PARAMETER = "variable.parameter.java",
    TYPE_PARAMETER = "variable.parameter.type.java",
    ANNOTATION = "variable.annotation.java",
    ANNOTATION_PKG = "variable.annotation.package.java",
    CLASS = "support.class.java",
    IMPORT_CLASS = "support.class.import.java",
    PACKAGE = "support.type.package.java",
    IMPORT_FUNCTION = "support.function.import.java",
    CONSTANT = "constant.other.java",
    IMPORT_CONSTANT = "constant.other.import.java",
    ENUM_NAME = "constant.other.enum.java",
    ENTITY_CLASS = "entity.name.class.java",
    ENTITY_FUNCTION = "entity.name.function.java",
    ENTITY_CTOR = "entity.name.function.constructor.java",
    NAMESPACE = "entity.name.namespace.java",
    NAMESPACE_DOT = "entity.name.namespace.java punctuation.accessor.dot.java",
    INHERITED = "entity.other.inherited-class.java",
    INHERITED_PKG = "entity.other.inherited-class.package.java",
    MODULE_NAME = "entity.name.module.java",
    SUPPORT_MODULE = "support.type.module.java",
    STRAY_TERMINATOR = "invalid.illegal.stray-terminator-end",
    STRAY_BRACE = "invalid.illegal.stray-brace-end",
    STRAY_PAREN = "invalid.illegal.stray-parens-end",
    // Javadoc's, under `W_JD` but the comment's ends
    JD_BEGIN = "comment.block.documentation.javadoc punctuation.definition.comment.begin.javadoc",
    JD_END = "comment.block.documentation.javadoc punctuation.definition.comment.end.javadoc",
    JD_STAR = "punctuation.definition.comment.javadoc",
    TAG_PARAM = "keyword.other.documentation.param.javadoc",
    TAG_PARAM_AT = "keyword.other.documentation.param.javadoc punctuation.definition.keyword.javadoc",
    TAG_SEE = "keyword.other.documentation.see.javadoc",
    TAG_SEE_AT = "keyword.other.documentation.see.javadoc punctuation.definition.keyword.javadoc",
    TAG_THROWS = "keyword.other.documentation.throws.javadoc",
    TAG_THROWS_AT = "keyword.other.documentation.throws.javadoc punctuation.definition.keyword.javadoc",
    TAG_DOC = "keyword.other.documentation.javadoc",
    TAG_DOC_AT = "keyword.other.documentation.javadoc punctuation.definition.keyword.javadoc",
    TAG_CODE = "keyword.other.documentation.code-or-literal.javadoc",
    TAG_CODE_AT = "keyword.other.documentation.code-or-literal.javadoc punctuation.definition.keyword.javadoc",
    TAG_LINK = "keyword.other.documentation.link.javadoc",
    TAG_LINK_AT = "keyword.other.documentation.link.javadoc punctuation.definition.keyword.javadoc",
    TAG_VALUE = "keyword.other.documentation.value.javadoc",
    TAG_VALUE_AT = "keyword.other.documentation.value.javadoc punctuation.definition.keyword.javadoc",
    INLINE_BEGIN = "punctuation.section.inline-tag.begin.javadoc",
    INLINE_END = "punctuation.section.inline-tag.end.javadoc",
    JD_PARAM = "variable.parameter.javadoc",
    RAW = "markup.raw.javadoc",
    LINK = "markup.underline.link.javadoc",
    // HTML's, under `W_JD` or a string's or a comment's wrap
    TAG_OPEN = "punctuation.definition.tag.begin.html",
    TAG_CLOSE = "punctuation.definition.tag.end.html",
    NAME = "entity.name.tag.html",
    KEY_VALUE = "punctuation.separator.key-value.html",
    STR_BEGIN = "punctuation.definition.string.begin.html",
    STR_END = "punctuation.definition.string.end.html",
    HCOMMENT_BEGIN = "punctuation.definition.comment.begin.html",
    HCOMMENT_END = "punctuation.definition.comment.end.html",
    ENTITY = "constant.character.entity.html",
    // a field's name where it's declared (FEAT-035), which bat leaves plain and reads a
    // constant's as `entity.name.constant`: the declaration's scope outermost, so that every
    // theme colors it as bat does (`variable` is the text's color in all 14, and a constant's
    // own scope, the deepest, still wins), and ada's outline lists it as a field
    FIELD_NAME = "variable.other.member.declaration.java",
    FIELD_CONSTANT = "variable.other.member.declaration.java entity.name.constant.java",
    // words since bat's grammar (X-233)
    YIELD_KW = "keyword.control.flow.yield.java",
    WHEN_KW = "keyword.control.conditional.when.java",
    PERMITS_KW = "keyword.declaration.permits.java",
    IMPORT_MODULE_KW = "keyword.control.import.module.java",}

/// The scopes under `source.java` a kind carries, outermost first.
pub fn scopes(kind: u16) -> Vec<&'static str> {
    let mut out = Vec::new();
    if kind & ANNOT != 0 {
        out.push("meta.annotation.java");
    }
    let wrap = (kind & (ANNOT - WRAP)) / WRAP;
    if wrap * WRAP == W_RE {
        out.push("string.quoted.double.java");
        out.extend(regex::scopes(kind % WRAP));
        return out;
    }
    if wrap * WRAP == W_SQL || wrap * WRAP == W_SQL_TB {
        let k = kind % WRAP;
        if usize::from(k) >= sql::KINDS {
            return Vec::new();
        }
        out.push(if wrap * WRAP == W_SQL {
            "string.quoted.double.java"
        } else {
            "string.quoted.triple.java"
        });
        out.extend(sql::scopes(k));
        return out;
    }
    if wrap != 0 {
        out.extend(["comment.block.documentation.javadoc", "text.html.javadoc"]);
        out.extend(match wrap * WRAP {
            W_DQ => Some("string.quoted.double.html"),
            W_SQ => Some("string.quoted.single.html"),
            W_UNQ => Some("string.unquoted.html"),
            W_HCOMMENT => Some("comment.block.html"),
            W_ATTR => Some("entity.other.attribute-name.html"),
            _ => None,
        });
    }
    if let Some(leaf) = LEAVES.get(usize::from(kind % WRAP)) {
        out.extend(leaf.split(' ').filter(|s| !s.is_empty()));
    }
    out
}

// A byte's action ([`ACT`]).
const A_OTHER: u8 = 0;
const A_SPACE: u8 = 1;
const A_NAME: u8 = 2;
const A_DIGIT: u8 = 3;
const A_DQUOTE: u8 = 4;
const A_SQUOTE: u8 = 5;
const A_SLASH: u8 = 6;
/// `=-+!*%&|^~>`: an operator.
const A_OP: u8 = 7;
const A_LPAREN: u8 = 8;
const A_RPAREN: u8 = 9;
const A_LBRACE: u8 = 10;
const A_RBRACE: u8 = 11;
const A_LBRACKET: u8 = 12;
const A_RBRACKET: u8 = 13;
const A_COMMA: u8 = 14;
const A_SEMI: u8 = 15;
const A_AT: u8 = 16;
const A_DOT: u8 = 17;
const A_COLON: u8 = 18;
const A_QUEST: u8 = 19;
const A_LT: u8 = 20;
/// A byte past ASCII: a name's character, or another.
const A_WIDE: u8 = 21;

static ACT: [u8; 256] = {
    let mut t = [A_WIDE; 256];
    let mut c = 0;
    while c < 128 {
        t[c] = match c as u8 {
            b' ' | b'\t' | b'\r' | 0x0b | 0x0c => A_SPACE,
            b'a'..=b'z' | b'A'..=b'Z' | b'_' | b'$' => A_NAME,
            b'0'..=b'9' => A_DIGIT,
            b'"' => A_DQUOTE,
            b'\'' => A_SQUOTE,
            b'/' => A_SLASH,
            b'=' | b'-' | b'+' | b'!' | b'*' | b'%' | b'&' | b'|' | b'^' | b'~' | b'>' => A_OP,
            b'(' => A_LPAREN,
            b')' => A_RPAREN,
            b'{' => A_LBRACE,
            b'}' => A_RBRACE,
            b'[' => A_LBRACKET,
            b']' => A_RBRACKET,
            b',' => A_COMMA,
            b';' => A_SEMI,
            b'@' => A_AT,
            b'.' => A_DOT,
            b':' => A_COLON,
            b'?' => A_QUEST,
            b'<' => A_LT,
            _ => A_OTHER,
        };
        c += 1;
    }
    t
};

// The frames, five bits a level in [`Scan::frames`]; 0 is none (the top level, or a level lost past [`LEVELS`]).
/// A class's, an interface's or a record's body, an enum's past its constants.
const F_CLASS: u8 = 1;
/// An enum's body, in its constants.
const F_ENUM: u8 = 2;
/// An anonymous class's body.
const F_ANON: u8 = 3;
/// `{ … }` of statements.
const F_BLOCK: u8 = 4;
/// The same in a field's value: a lambda's body, a switch's.
const F_VBLOCK: u8 = 5;
/// An array's values, in an annotation too.
const F_INIT: u8 = 6;
/// `module-info.java`'s body.
const F_MODULE: u8 = 7;
/// `( … )` of code: a group's, a call's.
const F_PAREN: u8 = 8;
/// A call's whose first argument is SQL ([`sql::jvm_call`]), to its first `,`.
const F_SQLCALL: u8 = 9;
/// A constructor's arguments, after `new`: a class's body may follow.
const F_NEW: u8 = 10;
/// `for`'s and `try`'s: `;` stands in it.
const F_FOR: u8 = 11;
/// An enum constant's arguments.
const F_EARGS: u8 = 12;
/// A method's parameters, a record's components, a `catch`'s, a lambda's, a record pattern's parts.
const F_PARAMS: u8 = 13;
const F_RPARAMS: u8 = 14;
const F_CPARAMS: u8 = 15;
const F_LPARAMS: u8 = 16;
const F_PATTERN: u8 = 17;
/// An array's length after `new`, `[ … ]`; an index inside one.
const F_DIM: u8 = 18;
const F_BRACKET: u8 = 19;
/// A type's arguments, `<` … `>`: after a type, after `new` and its type, before a call's name.
const F_TARGS: u8 = 20;
const F_TNEW: u8 = 21;
const F_TCALL: u8 = 22;
/// A declaration's type parameters.
const F_TPARAMS: u8 = 23;
/// An annotation's arguments; one's whose `value` is SQL ([`sql::jvm_annotation`]); an argument of its that isn't.
const F_ANNOT: u8 = 24;
const F_ANNOT_SQL: u8 = 25;
const F_ANNOT_ARG: u8 = 26;
/// An annotation's element's `default` value, to its `;`.
const F_DEFAULT: u8 = 27;

/// Bits a level, and the levels [`Scan::frames`] holds.
const FBITS: u32 = 5;
const LEVELS: u32 = 25;
const FMASK: u128 = (1 << FBITS) - 1;
/// The frames' bits: a level pushed past them is dropped at the push, as [`State`] would.
const KEPT: u128 = (1 << (FBITS * LEVELS)) - 1;

// What a frame is, in bits ([`FRAME`]).
/// Closed by `}`.
const FB_BRACE: u8 = 1;
/// Holds a class's members.
const FB_MEMBERS: u8 = 2;
/// Closed by `)`.
const FB_PAREN: u8 = 4;
/// A type's arguments or parameters.
const FB_TYPE: u8 = 8;
/// An annotation's arguments or value.
const FB_ANNOT: u8 = 16;
static FRAME: [u8; 32] = {
    let mut t = [0; 32];
    t[F_CLASS as usize] = FB_BRACE | FB_MEMBERS;
    t[F_ENUM as usize] = FB_BRACE | FB_MEMBERS;
    t[F_ANON as usize] = FB_BRACE | FB_MEMBERS;
    t[F_BLOCK as usize] = FB_BRACE;
    t[F_VBLOCK as usize] = FB_BRACE;
    t[F_INIT as usize] = FB_BRACE;
    t[F_MODULE as usize] = FB_BRACE;
    let mut f = F_PAREN;
    while f <= F_PATTERN {
        t[f as usize] = FB_PAREN;
        f += 1;
    }
    let mut f = F_TARGS;
    while f <= F_TPARAMS {
        t[f as usize] = FB_TYPE;
        f += 1;
    }
    t[F_ANNOT as usize] = FB_PAREN | FB_ANNOT;
    t[F_ANNOT_SQL as usize] = FB_PAREN | FB_ANNOT;
    t[F_ANNOT_ARG as usize] = FB_PAREN | FB_ANNOT;
    t[F_DEFAULT as usize] = FB_ANNOT;
    t
};

// What the line before left open ([`Scan::mode`]).
const M_CODE: u8 = 0;
const M_COMMENT: u8 = 1;
/// Javadoc, what is open in it in [`Scan::doc`].
const M_DOC: u8 = 2;
/// A text block; one of SQL, SQL's context in [`Scan::ctx`].
const M_TB: u8 = 3;
const M_TB_SQL: u8 = 4;
// [`State::arg`]'s bits beside the mode.
/// A SQL marker (`@Language("SQL")`, `// language=SQL`) waits for its string.
const MARKED: u16 = 1 << 3;
/// [`Scan::is_enum`].
const ENUM_HEAD: u16 = 1 << 4;
/// [`Scan::fence`].
const FENCE: u16 = 1 << 5;

// The token before ([`Scan::prev`]). An operand starts after those up to `P_ARROW`, and after `P_VALUE` where a cast
// closed ([`Scan::lparen`]).
/// A statement's or a member's start: after `;`, `{`, `}`.
const P_START: u8 = 0;
/// A modifier, an annotation.
const P_MOD: u8 = 1;
/// An operator, `(`, `,`, `return`.
const P_OP: u8 = 2;
/// `=`.
const P_ASSIGN: u8 = 3;
/// `->`.
const P_ARROW: u8 = 4;
/// `)`, `]`, a literal, an expression's `}`.
const P_VALUE: u8 = 5;
/// A name, or a word that stands as one.
const P_NAME: u8 = 6;
/// A type's name, a primitive, a type's arguments' `>`.
const P_TYPE: u8 = 7;
const P_DOT: u8 = 8;
/// A called method's name ([`Scan::callee`]).
const P_CALL: u8 = 9;
/// A declared method's name.
const P_METHOD: u8 = 10;
/// `if`, `while`, `switch`: a condition's `(` next.
const P_COND: u8 = 11;
/// `for`, `try`.
const P_FOR: u8 = 12;
const P_CATCH: u8 = 13;
/// The type after `new`.
const P_NEWTYPE: u8 = 14;
/// A constructor's arguments' `)`: an anonymous class's body may follow.
const P_ANON: u8 = 15;
/// An array's length's `]` after `new`: its values may follow.
const P_DIM: u8 = 16;
/// An enum's constant's name.
const P_CONSTANT: u8 = 17;
/// A record pattern's type.
const P_PATTERN: u8 = 18;

// What the next name is ([`Scan::head`]), where it isn't code's.
/// Code: a statement, an expression.
const H_CODE: u8 = 0;
/// A member's start: modifiers, its type, a constructor.
const H_MEMBER: u8 = 1;
/// After a member's type: the name it declares.
const H_DECL: u8 = 2;
/// After a field's name.
const H_FIELD: u8 = 3;
/// After a method's parameters: `throws`, `default`, its body.
const H_SIG: u8 = 4;
const H_THROWS: u8 = 5;
/// After `class` and its like: the type's name; then its header; after `extends` and `implements`; after `permits`.
const H_ENTITY: u8 = 6;
const H_HEAD: u8 = 7;
const H_BASE: u8 = 8;
const H_PERMITS: u8 = 9;
/// An enum's constant.
const H_ENUM: u8 = 10;
/// A parameter's start: its type; then its name.
const H_PARAM: u8 = 11;
const H_PNAME: u8 = 12;
/// After `new`, `instanceof`: a type.
const H_NEW: u8 = 13;
const H_INSTANCEOF: u8 = 14;
/// In a `case`'s label; past its `when`.
const H_LABEL: u8 = 15;
const H_GUARD: u8 = 16;
/// After `::`.
const H_REF: u8 = 17;
/// In an annotation's arguments.
const H_ANNOT: u8 = 18;
/// In a method's type parameters outside a class ([`F_TPARAMS`] over code).
const H_GENERIC: u8 = 19;
/// After `module`: its name; then in its body: a directive's word, a package's name, a module's, a type.
const H_MODULE: u8 = 20;
const H_DIRECTIVE: u8 = 21;
const H_MPACKAGE: u8 = 22;
const H_MNAME: u8 = 23;
const H_MTYPE: u8 = 24;
/// Code in an `assert`, whose `:` separates.
const H_ASSERT: u8 = 25;

/// What a name is after a statement or a member ends in a frame.
static HEAD: [u8; 32] = {
    let mut t = [H_CODE; 32];
    t[F_CLASS as usize] = H_MEMBER;
    t[F_ANON as usize] = H_MEMBER;
    t[F_ENUM as usize] = H_ENUM;
    t[F_MODULE as usize] = H_DIRECTIVE;
    t
};

/// No place on the line ([`Scan::path`], [`Scan::callee`]).
const NONE: usize = usize::MAX;
/// How far [`targs_end`] looks.
const LOOK: usize = 512;

// Where [`State::withs`] keeps the scan's bytes past the frames' (which take the levels' 14 bytes and two here).
const W_PREV: usize = 2;
const W_HEAD: usize = 3;
const W_OUTER: usize = 4;
const W_CTX: usize = 5;
const W_NOTE: usize = 6;
const W_NOTE_HEAD: usize = 7;
const W_DOC: usize = 8;
const W_BRACES: usize = 9;
const W_INLINE: usize = 10;

/// Lex `b`, a line of Java without its `\n`, from `state`.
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

/// A block of Java on one scan opened from `state` ([`crate::Carry`]).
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
    /// What each open frame is ([`F_CLASS`]…), [`FBITS`] a level, the innermost lowest; past [`LEVELS`] the outer
    /// ones are lost.
    frames: u128,
    /// How many frames are open, up to 255.
    depth: u8,
    /// What the line starts in ([`M_CODE`]…).
    mode: u8,
    /// The token before ([`P_START`]…).
    prev: u8,
    /// What the next name is ([`H_CODE`]…).
    head: u8,
    /// What [`Scan::head`] is again after a bracket of code closes: [`H_CODE`], but in a label or an annotation.
    outer: u8,
    /// A text block's SQL context.
    ctx: u8,
    /// In an annotation's arguments, the depth its frame opened at (0 outside), and the head it interrupts.
    note: u8,
    note_head: u8,
    /// What is open in Javadoc ([`doc::D_TEXT`]…), the braces open in its `{@code …}`, its open inline tags.
    doc: u8,
    braces: u8,
    inline: u8,
    /// The type whose header or name this is is an enum.
    is_enum: bool,
    /// The last line was a `///` one in a fence of code.
    fence: bool,
    /// A SQL marker waits for its string past the line ([`MARKED`]).
    marked: bool,
    /// [`ANNOT`] in an annotation's arguments: in every kind written there.
    meta: u16,
    // The line's own, reset at its start:
    /// Where the last name that may start a package's path starts, and where the sink's writing stood then
    /// ([`Scan::package_path`]).
    path: usize,
    path_mark: Mark,
    /// Where the last called method's name starts.
    callee: usize,
    /// Where a SQL marker's string may open from: the next string at or past it is SQL, unless a `;`, `,`, `)`, `{`
    /// or `}` comes between ([`sql::marker_holds`]).
    mark: usize,
    k: K,
    out: &'b mut Out<'c>,
}

impl<'b, 'c, K: Sink> Scan<'b, 'c, K> {
    #[inline(always)]
    fn new(b: &'b [u8], out: &'b mut Out<'c>, k: K) -> Self {
        Scan {
            b,
            frames: 0,
            depth: 0,
            mode: M_CODE,
            prev: P_START,
            head: H_CODE,
            outer: H_CODE,
            ctx: 0,
            note: 0,
            note_head: H_CODE,
            doc: 0,
            braces: 0,
            inline: 0,
            is_enum: false,
            fence: false,
            marked: false,
            meta: 0,
            path: NONE,
            path_mark: Mark::NONE,
            callee: NONE,
            mark: NONE,
            k,
            out,
        }
    }

    /// The scan's fields from `state`: the frames in its levels and the first two withs, the rest a byte each in the
    /// withs, the mode and the flags in [`State::arg`].
    #[inline(always)]
    fn load(&mut self, state: &State) {
        let mut w = [0u8; 16];
        w[..14].copy_from_slice(&state.levels);
        w[14] = state.withs[0];
        w[15] = state.withs[1];
        self.frames = u128::from_le_bytes(w);
        self.depth = state.depth;
        self.prev = state.withs[W_PREV];
        self.head = state.withs[W_HEAD];
        self.outer = state.withs[W_OUTER];
        self.ctx = state.withs[W_CTX];
        self.note = state.withs[W_NOTE];
        self.note_head = state.withs[W_NOTE_HEAD];
        self.doc = state.withs[W_DOC];
        self.braces = state.withs[W_BRACES];
        self.inline = state.withs[W_INLINE];
        self.meta = if self.note != 0 { ANNOT } else { 0 };
        self.mode = (state.arg & 7) as u8;
        self.marked = state.arg & MARKED != 0;
        self.is_enum = state.arg & ENUM_HEAD != 0;
        self.fence = state.arg & FENCE != 0;
    }

    /// The state the scan's last line left: every field as it is, so a block lexes as its lines do one at a time.
    #[inline(always)]
    fn state(&self) -> State {
        let w = self.frames.to_le_bytes();
        let mut s = State::default();
        s.levels.copy_from_slice(&w[..14]);
        s.withs[0] = w[14];
        s.withs[1] = w[15];
        s.withs[W_PREV] = self.prev;
        s.withs[W_HEAD] = self.head;
        s.withs[W_OUTER] = self.outer;
        s.withs[W_CTX] = self.ctx;
        s.withs[W_NOTE] = self.note;
        s.withs[W_NOTE_HEAD] = self.note_head;
        s.withs[W_DOC] = self.doc;
        s.withs[W_BRACES] = self.braces;
        s.withs[W_INLINE] = self.inline;
        s.depth = self.depth;
        s.arg = u16::from(self.mode)
            | if self.marked { MARKED } else { 0 }
            | if self.is_enum { ENUM_HEAD } else { 0 }
            | if self.fence { FENCE } else { 0 };
        s
    }

    /// `b`, a block's next line, lexed on this scan, its sink closed; the scan's line an empty one again after.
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
        self.k.merge_call(&mut self.out, s, e, kind | self.meta);
    }

    /// A write inlined, for the common tokens.
    #[inline(always)]
    fn put_hot(&mut self, s: usize, e: usize, kind: u16) {
        self.k.merge(&mut self.out, s, e, kind | self.meta);
    }

    /// A token of `n` bytes at `p`, `prev` after it: where it ends.
    #[inline(always)]
    fn token(&mut self, p: usize, n: usize, kind: u16, prev: u8) -> usize {
        self.put_hot(p, p + n, kind);
        self.prev = prev;
        p + n
    }

    #[inline(always)]
    fn top(&self) -> u8 {
        (self.frames & FMASK) as u8
    }

    /// The frame `i` levels under the top.
    #[inline(always)]
    fn under(&self, i: u32) -> u8 {
        ((self.frames >> (FBITS * i)) & FMASK) as u8
    }

    /// Whether the top frame has one of `bits` ([`FRAME`]).
    #[inline(always)]
    fn in_frame(&self, bits: u8) -> bool {
        FRAME[usize::from(self.top())] & bits != 0
    }

    #[inline(always)]
    fn push(&mut self, f: u8) {
        self.frames = (self.frames << FBITS | u128::from(f)) & KEPT;
        self.depth = self.depth.saturating_add(1);
    }

    #[inline(always)]
    fn pop(&mut self) {
        if self.depth > 0 {
            self.frames >>= FBITS;
            self.depth -= 1;
        }
    }

    #[inline(always)]
    fn set_top(&mut self, f: u8) {
        if self.depth > 0 {
            self.frames = self.frames & !FMASK | u128::from(f);
        }
    }

    /// The line, from what the line before left: a mode's rest first; the loop out of line where `SHARED`
    /// ([`Scan::code_shared`]).
    #[inline(always)]
    fn lex_line<const SHARED: bool>(&mut self) {
        self.path = NONE;
        self.callee = NONE;
        self.mark = if self.marked { 0 } else { NONE };
        let b = self.b;
        let p = if self.mode == M_CODE {
            let p = indent(b);
            if p + 2 < b.len()
                && b[p] == b'/'
                && b[p + 1] == b'/'
                && b[p + 2] == b'/'
                && b.get(p + 3) != Some(&b'/')
            {
                self.doc_line(p);
                return;
            }
            p
        } else {
            self.resume()
        };
        self.fence = false;
        if SHARED {
            self.code_shared(p);
        } else {
            self.code(p);
        }
        if !SOL {
            self.marked = self.mark != NONE && sql::marker_holds(b, self.mark, b.len());
        }
    }

    /// What the line before left open, to where the code goes on or the line's end.
    #[inline(never)]
    fn resume(&mut self) -> usize {
        match self.mode {
            M_COMMENT => self.comment(0),
            M_DOC => self.javadoc(0),
            M_TB_SQL => self.sql_text(0, true),
            _ => self.string(0, true),
        }
    }

    /// [`Scan::code`] out of line: on the run sink, one copy that the line API and a block's lines share; on the span
    /// sink, which ada doesn't hold, inlined.
    #[inline(never)]
    fn code_shared(&mut self, p: usize) {
        self.code(p);
    }

    /// The code from `p` to the line's end.
    #[inline(always)]
    fn code(&mut self, mut p: usize) {
        let b = self.b;
        let n = b.len();
        while p < n {
            let c = b[p];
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
                A_DQUOTE => self.dquote(p),
                A_SQUOTE => self.char_literal(p),
                A_SLASH => match b.get(p + 1) {
                    Some(b'/') => self.line_comment(p),
                    Some(b'*') => self.comment_open(p),
                    Some(b'=') => self.token(p, 2, ASSIGN, P_OP),
                    _ => self.token(p, 1, ARITH, P_OP),
                },
                A_OP => self.op(p, c),
                A_LPAREN => self.lparen(p),
                A_RPAREN => self.rparen(p),
                A_LBRACE => self.lbrace(p),
                A_RBRACE => self.rbrace(p),
                A_LBRACKET => self.lbracket(p),
                A_RBRACKET => self.rbracket(p),
                A_COMMA => self.comma(p),
                A_SEMI => self.semi(p),
                A_AT => self.annotation(p),
                A_DOT => self.dot(p),
                A_COLON => self.colon(p),
                A_QUEST => {
                    let kind = if self.in_frame(FB_TYPE) {
                        WILDCARD
                    } else {
                        TERNARY
                    };
                    self.token(p, 1, kind, P_OP)
                }
                A_LT => self.lt(p),
                A_WIDE => {
                    if names::wide_start(b, p) {
                        self.name(p)
                    } else {
                        p + char_len(c)
                    }
                }
                _ => p + 1,
            };
        }
    }

    // brackets

    /// `(` at `p`: what it opens by the token before it.
    #[inline(always)]
    fn lparen(&mut self, p: usize) -> usize {
        self.put_hot(p, p + 1, PAREN_BEGIN);
        let f = if SOL {
            F_PAREN
        } else if self.prev == P_CALL && !self.sql_call(p) {
            self.head = H_CODE;
            F_PAREN
        } else {
            self.paren_frame(p)
        };
        self.push(f);
        self.prev = P_OP;
        p + 1
    }

    /// The frame a `(` at `p` opens, [`Scan::head`] set for what stands in it.
    #[inline(never)]
    fn paren_frame(&mut self, p: usize) -> u8 {
        let (f, head) = match self.prev {
            _ if self.head == H_HEAD => (F_RPARAMS, H_PARAM),
            P_CALL => (F_SQLCALL, H_CODE),
            P_METHOD => (F_PARAMS, H_PARAM),
            // a method's or a constructor's name on the line before
            P_NAME | P_TYPE if matches!(self.head, H_FIELD | H_DECL) => (F_PARAMS, H_PARAM),
            P_NEWTYPE => (F_NEW, H_CODE),
            P_FOR => (F_FOR, H_CODE),
            P_CATCH => (F_CPARAMS, H_PARAM),
            P_CONSTANT => (F_EARGS, H_CODE),
            P_PATTERN => (F_PATTERN, H_PARAM),
            // a record pattern's part that is one
            P_TYPE if self.head == H_PNAME => (F_PATTERN, H_PARAM),
            P_START..=P_VALUE if lambda_ahead(self.b, p) => (F_LPARAMS, H_PARAM),
            _ => (F_PAREN, H_CODE),
        };
        self.head = head;
        f
    }

    /// `)` at `p`.
    #[inline(always)]
    fn rparen(&mut self, p: usize) -> usize {
        let f = self.top();
        if f == F_PAREN {
            self.put_hot(p, p + 1, PAREN_END);
            self.pop();
            self.head = self.outer;
            self.prev = P_VALUE;
            return p + 1;
        }
        self.rparen_rest(p)
    }

    /// `)` at `p` where no parenthesis of code is on top: another kind's, one with brackets left open in it, a stray
    /// one.
    #[inline(never)]
    fn rparen_rest(&mut self, p: usize) -> usize {
        // what the parentheses left open
        let mut i = 0;
        while FRAME[usize::from(self.under(i))] & (FB_PAREN | FB_BRACE) == 0 && self.under(i) != 0 {
            i += 1;
        }
        let f = self.under(i);
        if FRAME[usize::from(f)] & FB_PAREN == 0 {
            // at the top level a part of a file may start in parentheses
            let kind = if f == 0 { PAREN_END } else { STRAY_PAREN };
            self.put(p, p + 1, kind);
            self.prev = P_VALUE;
            if f == 0 && u32::from(self.depth) > i {
                // one whose level is lost
                for _ in 0..=i {
                    self.pop();
                }
                self.head = self.outer;
                if self.note != 0 {
                    self.end_note();
                }
            }
            return p + 1;
        }
        self.put(p, p + 1, PAREN_END);
        for _ in 0..=i {
            self.pop();
        }
        let (head, prev) = match f {
            F_NEW => (self.outer, P_ANON),
            F_PARAMS => (H_SIG, P_VALUE),
            F_RPARAMS => (H_HEAD, P_VALUE),
            F_FOR | F_CPARAMS => (H_CODE, P_START),
            F_EARGS => (H_ENUM, P_CONSTANT),
            F_PATTERN if matches!(self.top(), F_PATTERN) => (H_PNAME, P_VALUE),
            F_ANNOT | F_ANNOT_SQL | F_ANNOT_ARG => {
                self.end_note();
                (self.head, P_MOD)
            }
            _ => (self.outer, P_VALUE),
        };
        (self.head, self.prev) = (head, prev);
        p + 1
    }

    /// After an annotation's arguments, or what held them, closed: the head and the kinds as they were before the
    /// outermost one, or its arguments' again.
    fn end_note(&mut self) {
        if self.depth < self.note {
            self.note = 0;
            self.meta = 0;
            self.outer = H_CODE;
            self.head = self.note_head;
        } else {
            self.head = H_ANNOT;
        }
    }

    /// `{` at `p`: what it opens by what stands before it.
    #[inline(always)]
    fn lbrace(&mut self, p: usize) -> usize {
        if SOL {
            self.push(F_BLOCK);
            return self.token(p, 1, BLOCK_BEGIN, P_START);
        }
        // a body's: a method's, a statement's
        if self.head == H_SIG
            || self.head == H_CODE
                && matches!(self.top(), 0 | F_BLOCK)
                && !matches!(self.prev, P_ANON | P_ASSIGN | P_DIM)
        {
            self.push(F_BLOCK);
            self.head = H_CODE;
            self.outer = H_CODE;
            return self.token(p, 1, BLOCK_BEGIN, P_START);
        }
        self.brace(p)
    }

    /// [`Scan::lbrace`] but the common bodies.
    #[inline(never)]
    fn brace(&mut self, p: usize) -> usize {
        let top = self.top();
        let (f, kind, head) = match self.head {
            H_HEAD | H_BASE | H_PERMITS | H_ENTITY if self.is_enum => (F_ENUM, BLOCK_BEGIN, H_ENUM),
            H_HEAD | H_BASE | H_PERMITS | H_ENTITY | H_ENUM => (F_CLASS, BLOCK_BEGIN, H_MEMBER),
            H_MODULE => (F_MODULE, BRACE_BEGIN, H_DIRECTIVE),
            H_ANNOT => (F_INIT, BRACE_BEGIN, H_ANNOT),
            _ => match self.prev {
                P_ANON => (F_ANON, BRACE_BEGIN, H_MEMBER),
                P_ASSIGN | P_DIM => (F_INIT, BRACE_BEGIN, H_CODE),
                P_OP if top == F_INIT => (F_INIT, BRACE_BEGIN, H_CODE),
                prev => {
                    // a lambda's or a switch's body in parentheses; else they were left open
                    if !matches!(prev, P_ARROW | P_VALUE)
                        && self.in_frame(FB_PAREN)
                        && indent(self.b) < p
                    {
                        self.repair();
                    }
                    let value = self.head == H_CODE && self.in_frame(FB_MEMBERS);
                    (if value { F_VBLOCK } else { F_BLOCK }, BLOCK_BEGIN, H_CODE)
                }
            },
        };
        self.push(f);
        self.head = head;
        if head != H_ANNOT {
            self.outer = H_CODE;
        }
        self.is_enum = false;
        self.token(p, 1, kind, if f == F_INIT { P_OP } else { P_START })
    }

    /// The brackets left open above the innermost brace dropped; whether any parentheses were.
    #[cold]
    #[inline(never)]
    fn repair(&mut self) -> bool {
        let mut parens = false;
        while !self.in_frame(FB_BRACE) && self.top() != 0 {
            parens |= self.in_frame(FB_PAREN) && self.top() != F_FOR;
            self.pop();
        }
        if self.note != 0 && self.depth < self.note {
            self.end_note();
        }
        self.outer = if self.note != 0 { H_ANNOT } else { H_CODE };
        parens
    }

    /// `}` at `p`: the innermost brace's.
    #[inline(always)]
    fn rbrace(&mut self, p: usize) -> usize {
        if self.top() == F_BLOCK {
            self.pop();
            self.outer = H_CODE;
            self.head = HEAD[usize::from(self.top())];
            return self.token(p, 1, BLOCK_END, P_START);
        }
        self.rbrace_rest(p)
    }

    /// `}` at `p` where no block of statements is on top.
    #[inline(never)]
    fn rbrace_rest(&mut self, p: usize) -> usize {
        if !self.in_frame(FB_BRACE) && self.top() != 0 {
            self.repair();
        }
        let f = self.top();
        if f == 0 && self.depth == 0 {
            (self.head, self.outer) = (H_CODE, H_CODE);
            return self.token(p, 1, STRAY_BRACE, P_START);
        }
        self.pop();
        self.is_enum = false;
        if self.note != 0 && self.depth < self.note {
            self.end_note();
        }
        match f {
            // an annotation's array whose level is lost
            0 if self.note != 0 => {
                self.head = H_ANNOT;
                self.token(p, 1, BRACE_END, P_VALUE)
            }
            F_ANON | F_INIT | F_MODULE => {
                self.head = self.outer;
                self.token(p, 1, BRACE_END, P_VALUE)
            }
            F_VBLOCK => {
                (self.head, self.outer) = (H_CODE, H_CODE);
                self.token(p, 1, BLOCK_END, P_VALUE)
            }
            _ => {
                self.outer = H_CODE;
                self.head = HEAD[usize::from(self.top())];
                self.token(p, 1, BLOCK_END, P_START)
            }
        }
    }

    /// `;` at `p`: the statement's or the member's end.
    #[inline(always)]
    fn semi(&mut self, p: usize) -> usize {
        let mut kind = TERMINATOR;
        let top = self.top();
        let open = FRAME[usize::from(top)] & FB_BRACE == 0 && top != 0 && top != F_FOR;
        if !SOL && (open || self.note != 0) {
            kind = self.semi_rest();
        }
        if self.top() == F_ENUM {
            self.set_top(F_CLASS);
        }
        self.outer = H_CODE;
        self.head = HEAD[usize::from(self.top())];
        self.token(p, 1, kind, P_START)
    }

    /// A `;`'s kind with brackets left open before it, which are dropped: a stray one's in parentheses.
    #[cold]
    #[inline(never)]
    fn semi_rest(&mut self) -> u16 {
        let annotation = self.drop_note();
        if self.repair() | annotation {
            STRAY_TERMINATOR
        } else {
            TERMINATOR
        }
    }

    /// An annotation's arguments still open dropped, with all that's open in them; whether any parentheses were.
    #[cold]
    fn drop_note(&mut self) -> bool {
        let mut parens = false;
        while self.note != 0 && self.depth >= self.note {
            parens |= self.in_frame(FB_PAREN);
            self.pop();
        }
        if self.note != 0 {
            self.end_note();
        }
        parens
    }

    /// `[` at `p`: an array type's `[]` one token, an array's length after `new`, an index plain.
    #[inline(always)]
    fn lbracket(&mut self, p: usize) -> usize {
        let b = self.b;
        if matches!(self.prev, P_NEWTYPE | P_DIM) {
            self.push(F_DIM);
            self.head = H_CODE;
            return self.token(p, 1, BRACKET_BEGIN, P_OP);
        }
        let q = blanks(b, p + 1);
        if b.get(q) == Some(&b']') {
            self.put(p, q + 1, ARRAY_MOD);
            return q + 1;
        }
        if matches!(self.top(), F_DIM | F_BRACKET) {
            self.push(F_BRACKET);
        }
        if self.meta != 0 {
            self.put(p, p + 1, PLAIN);
        }
        self.prev = P_OP;
        p + 1
    }

    #[inline(always)]
    fn rbracket(&mut self, p: usize) -> usize {
        match self.top() {
            F_DIM => {
                self.pop();
                self.head = self.outer;
                return self.token(p, 1, BRACKET_END, P_DIM);
            }
            F_BRACKET => self.pop(),
            _ => {}
        }
        if self.meta != 0 {
            self.put(p, p + 1, PLAIN);
        }
        self.prev = P_VALUE;
        p + 1
    }

    // separators and operators

    /// `,` at `p`: the next declarator, parameter, argument.
    #[inline(always)]
    fn comma(&mut self, p: usize) -> usize {
        self.put_hot(p, p + 1, COMMA);
        self.prev = P_OP;
        match self.head {
            _ if SOL => {}
            H_CODE => match self.top() {
                F_CLASS | F_ANON => self.head = H_DECL,
                F_SQLCALL => self.set_top(F_PAREN),
                _ => {}
            },
            // a type's arguments' in a parameter's type
            H_PNAME if !self.in_frame(FB_TYPE) => self.head = H_PARAM,
            H_FIELD => self.head = H_DECL,
            H_ANNOT if self.top() == F_ANNOT_ARG => self.set_top(F_ANNOT_SQL),
            // a type parameter's name next, as after their `<`
            H_MEMBER | H_HEAD | H_GENERIC if self.top() == F_TPARAMS => self.prev = P_MOD,
            _ => {}
        }
        p + 1
    }

    /// `.` at `p`: a member's, a number's, `...`.
    #[inline(always)]
    fn dot(&mut self, p: usize) -> usize {
        let b = self.b;
        match b.get(p + 1) {
            Some(b'.') if b.get(p + 2) == Some(&b'.') => {
                self.put(p, p + 3, VARIADIC);
                return p + 3;
            }
            Some(b'0'..=b'9') if !matches!(self.prev, P_NAME | P_TYPE | P_VALUE) => {
                return self.number(p);
            }
            _ => {}
        }
        if self.prev == P_NEWTYPE {
            self.head = H_NEW;
        }
        self.token(p, 1, DOT, P_DOT)
    }

    /// `:` at `p`: a label's end, `::`, a conditional's.
    #[inline(always)]
    fn colon(&mut self, p: usize) -> usize {
        if self.b.get(p + 1) == Some(&b':') {
            self.head = H_REF;
            return self.token(p, 2, DOUBLE_COLON, P_OP);
        }
        self.end_label();
        let kind = if self.outer == H_ASSERT {
            EXPR_SEP
        } else {
            TERNARY
        };
        self.token(p, 1, kind, P_OP)
    }

    /// The `:` or `->` that ends a `case`'s label, not one in its parentheses.
    #[inline(always)]
    fn end_label(&mut self) {
        if matches!(self.outer, H_LABEL | H_GUARD) && !self.in_frame(FB_PAREN) {
            (self.head, self.outer) = (H_CODE, H_CODE);
        }
    }

    /// `<` at `p`: a type's arguments or parameters, or an operator.
    #[inline(always)]
    fn lt(&mut self, p: usize) -> usize {
        if !SOL {
            let f = match self.prev {
                P_TYPE => F_TARGS,
                P_DOT => F_TCALL,
                P_NEWTYPE => F_TNEW,
                _ if self.head != H_CODE || self.prev == P_MOD => self.lt_head(),
                _ => 0,
            };
            if f != 0 {
                if f == F_TNEW && self.b.get(p + 1) == Some(&b'>') {
                    return self.token(p, 2, DIAMOND, P_NEWTYPE);
                }
                self.push(f);
                return self.token(
                    p,
                    1,
                    GENERIC_BEGIN,
                    if f == F_TPARAMS { P_MOD } else { P_OP },
                );
            }
        }
        match self.b.get(p + 1) {
            Some(b'<') if self.b.get(p + 2) == Some(&b'=') => self.token(p, 3, ASSIGN, P_OP),
            Some(b'<') => self.token(p, 2, BITSHIFT, P_OP),
            Some(b'=') => self.token(p, 2, COMPARISON, P_OP),
            _ => self.token(p, 1, COMPARISON, P_OP),
        }
    }

    /// The frame a `<` opens where a declaration's stands: its type parameters, a reference's arguments; 0 for an
    /// operator.
    #[inline(never)]
    fn lt_head(&mut self) -> u8 {
        match self.head {
            H_MEMBER | H_HEAD => F_TPARAMS,
            H_REF => F_TCALL,
            // a method's outside a class (a part of one)
            H_CODE => {
                self.head = H_GENERIC;
                F_TPARAMS
            }
            _ => 0,
        }
    }

    /// An operator at `p` (`=-+!*%&|^~>`), Java's longest.
    #[inline(always)]
    fn op(&mut self, p: usize, c: u8) -> usize {
        let b = self.b;
        let c1 = b.get(p + 1).copied().unwrap_or(0);
        let (n, kind) = match c {
            b'=' if c1 == b'=' => (2, COMPARISON),
            b'=' => {
                if self.head != H_CODE && self.in_frame(FB_MEMBERS) {
                    // a field's value
                    self.head = H_CODE;
                }
                return self.token(p, 1, ASSIGN, P_ASSIGN);
            }
            b'>' => {
                if !SOL && self.in_frame(FB_TYPE) {
                    return self.gt(p);
                }
                match c1 {
                    b'=' => (2, COMPARISON),
                    b'>' => {
                        let n = if b.get(p + 2) == Some(&b'>') { 3 } else { 2 };
                        if b.get(p + n) == Some(&b'=') {
                            (n + 1, ASSIGN)
                        } else {
                            (n, BITSHIFT)
                        }
                    }
                    _ => (1, COMPARISON),
                }
            }
            b'-' if c1 == b'>' => {
                self.end_label();
                return self.token(p, 2, ARROW, P_ARROW);
            }
            b'-' | b'+' if c1 == c => {
                // a postfix one leaves its operand's place
                self.put_hot(p, p + 2, INCDEC);
                return p + 2;
            }
            b'!' if c1 == b'=' => (2, COMPARISON),
            b'!' => (1, LOGICAL),
            _ if c1 == b'=' => (2, ASSIGN),
            b'&' | b'|' if c1 == c => (2, LOGICAL),
            b'&' if self.in_frame(FB_TYPE) => (1, BOUNDS_AND),
            b'|' if self.top() == F_CPARAMS => {
                self.head = H_PARAM;
                (1, BAR)
            }
            b'&' | b'|' | b'^' | b'~' => (1, BITWISE),
            _ => (1, ARITH),
        };
        self.token(p, n, kind, P_OP)
    }

    /// `>` at `p`: a type's arguments' or parameters' end.
    #[inline(always)]
    fn gt(&mut self, p: usize) -> usize {
        let f = self.top();
        self.pop();
        let prev = match f {
            F_TARGS => P_TYPE,
            F_TNEW => P_NEWTYPE,
            F_TCALL => P_DOT,
            _ => {
                if self.head == H_GENERIC {
                    self.head = H_CODE;
                }
                P_MOD
            }
        };
        self.token(p, 1, GENERIC_END, prev)
    }
}

/// Where the blanks at `p` end.
#[inline(always)]
fn blanks(b: &[u8], mut p: usize) -> usize {
    while p < b.len() && ACT[usize::from(b[p])] == A_SPACE {
        p += 1;
    }
    p
}

/// Where the line's indentation ends: eight spaces a step.
#[inline(always)]
fn indent(b: &[u8]) -> usize {
    let mut p = 0;
    while let Some(c) = b.get(p..p + 8) {
        if u64::from_le_bytes(c.try_into().unwrap_or([0; 8])) != u64::from_le_bytes(*b"        ") {
            break;
        }
        p += 8;
    }
    blanks(b, p)
}

/// Whether the `(` at `p`, where an operand starts, opens a lambda's parameters: only names, their types and
/// annotations to its `)`, and a `->` after it on the line. It ends at a nested `(`, so a line's searches are linear.
fn lambda_ahead(b: &[u8], p: usize) -> bool {
    let mut q = p + 1;
    while q < b.len() {
        match b[q] {
            b')' => {
                let r = blanks(b, q + 1);
                return b.get(r) == Some(&b'-') && b.get(r + 1) == Some(&b'>');
            }
            b',' | b'.' | b'<' | b'>' | b'[' | b']' | b'?' | b'&' | b'@' => {}
            c if matches!(ACT[usize::from(c)], A_NAME | A_DIGIT | A_SPACE | A_WIDE) => {}
            _ => return false,
        }
        q += 1;
    }
    false
}

/// Whether the `<` at `p`, after a name that may be a value's (`T`, `MAX`), opens a type's arguments: only a type's
/// bytes to the `>` that closes them, or to the line's end past a `,`, a `<` or a type's name.
#[cold]
#[inline(never)]
fn targs_end(b: &[u8], p: usize) -> bool {
    let end = b.len().min(p + LOOK);
    let mut open = 0u32;
    let mut q = p;
    // where the last name starts
    let mut name = p;
    while q < end {
        match b[q] {
            b'<' => open += 1,
            b'>' => {
                open -= 1;
                if open == 0 {
                    return true;
                }
            }
            b'&' if b.get(q + 1) == Some(&b'&') => return false,
            b',' | b'.' | b'[' | b']' | b'?' | b'&' | b'@' => {}
            c if matches!(ACT[usize::from(c)], A_NAME | A_WIDE) => {
                name = q;
                q = names::name_end(b, q);
                continue;
            }
            c if ACT[usize::from(c)] == A_SPACE => {}
            _ => return false,
        }
        q += 1;
    }
    let last = crate::trim_end(b, 0, end);
    matches!(b[last - 1], b',' | b'<') || !b[name].is_ascii_lowercase()
}
