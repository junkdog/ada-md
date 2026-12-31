//! Java's words: every keyword, soft keyword and type word in one table, each with its leaf and what it does
//! ([`info`]).

use super::*;
use crate::words::{Words, text_len};

// A word's action, over its leaf ([`action`]): below `W_SPECIAL` the leaf written and the action the token
// before for what follows ([`Scan::prev`]); from it on [`Scan::special`]'s.
pub(super) const W_SPECIAL: u8 = 32;
/// `class`, `interface`: a type's declaration, or a class literal's after a `.`.
pub(super) const W_CLASS: u8 = 32;
pub(super) const W_ENUM: u8 = 33;
pub(super) const W_NEW: u8 = 34;
pub(super) const W_CASE: u8 = 35;
/// `default`: a switch's, a member's modifier, an annotation's element's value.
pub(super) const W_DEFAULT: u8 = 36;
pub(super) const W_INSTANCEOF: u8 = 37;
pub(super) const W_SUPER: u8 = 38;
pub(super) const W_EXTENDS: u8 = 39;
pub(super) const W_IMPLEMENTS: u8 = 40;
pub(super) const W_THROWS: u8 = 41;
pub(super) const W_PACKAGE: u8 = 42;
pub(super) const W_IMPORT: u8 = 43;
pub(super) const W_SYNCHRONIZED: u8 = 44;
/// `var`, before a name only.
pub(super) const W_VAR: u8 = 45;
/// `URL`, `URI`, `UUID`: types, though all capitals.
pub(super) const W_TYPE: u8 = 46;
pub(super) const W_ASSERT: u8 = 47;
/// The words from here on are names but where Java reads them as keywords ([`Scan::soft`]).
pub(super) const W_SOFT: u8 = 48;
pub(super) const W_RECORD: u8 = 48;
pub(super) const W_SEALED: u8 = 49;
/// `non-sealed`'s first word.
pub(super) const W_NON: u8 = 50;
pub(super) const W_YIELD: u8 = 51;
pub(super) const W_WHEN: u8 = 52;
pub(super) const W_PERMITS: u8 = 53;
pub(super) const W_MODULE: u8 = 54;
pub(super) const W_OPEN: u8 = 55;

const fn w(leaf: u16, act: u8) -> u16 {
    assert!(leaf < 256);
    leaf | (act as u16) << 8
}

const LIST: &[(&[u8], u16)] = &[
    (b"true", w(LANGUAGE, P_NAME)),
    (b"false", w(LANGUAGE, P_NAME)),
    (b"null", w(LANGUAGE, P_NAME)),
    (b"this", w(VAR_LANGUAGE, P_NAME)),
    (b"super", w(VAR_LANGUAGE, W_SUPER)),
    (b"public", w(MODIFIER, P_MOD)),
    (b"private", w(MODIFIER, P_MOD)),
    (b"protected", w(MODIFIER, P_MOD)),
    (b"static", w(MODIFIER, P_MOD)),
    (b"final", w(MODIFIER, P_MOD)),
    (b"native", w(MODIFIER, P_MOD)),
    (b"strictfp", w(MODIFIER, P_MOD)),
    (b"abstract", w(MODIFIER, P_MOD)),
    (b"transient", w(MODIFIER, P_MOD)),
    (b"volatile", w(MODIFIER, P_MOD)),
    (b"synchronized", w(MODIFIER, W_SYNCHRONIZED)),
    (b"default", w(MODIFIER, W_DEFAULT)),
    (b"boolean", w(PRIMITIVE, P_TYPE)),
    (b"byte", w(PRIMITIVE, P_TYPE)),
    (b"char", w(PRIMITIVE, P_TYPE)),
    (b"short", w(PRIMITIVE, P_TYPE)),
    (b"int", w(PRIMITIVE, P_TYPE)),
    (b"float", w(PRIMITIVE, P_TYPE)),
    (b"long", w(PRIMITIVE, P_TYPE)),
    (b"double", w(PRIMITIVE, P_TYPE)),
    (b"void", w(VOID, P_TYPE)),
    (b"var", w(VAR, W_VAR)),
    (b"goto", w(ILLEGAL_KEYWORD, P_OP)),
    (b"const", w(ILLEGAL_KEYWORD, P_OP)),
    (b"catch", w(CATCH_KW, P_CATCH)),
    (b"try", w(TRY_KW, P_FOR)),
    (b"for", w(FOR_KW, P_FOR)),
    (b"assert", w(ASSERT_KW, W_ASSERT)),
    (b"finally", w(FINALLY_KW, P_START)),
    (b"break", w(BREAK_KW, P_NAME)),
    (b"continue", w(CONTINUE_KW, P_NAME)),
    (b"return", w(RETURN_KW, P_OP)),
    (b"throw", w(THROW_KW, P_OP)),
    (b"if", w(IF_KW, P_COND)),
    (b"else", w(ELSE_KW, P_START)),
    (b"switch", w(SWITCH_KW, P_COND)),
    (b"do", w(DO_KW, P_START)),
    (b"while", w(WHILE_KW, P_COND)),
    (b"case", w(CASE_KW, W_CASE)),
    (b"instanceof", w(INSTANCEOF, W_INSTANCEOF)),
    (b"new", w(NEW, W_NEW)),
    (b"class", w(STORAGE_TYPE, W_CLASS)),
    (b"interface", w(STORAGE_TYPE, W_CLASS)),
    (b"enum", w(STORAGE_TYPE, W_ENUM)),
    (b"extends", w(EXTENDS_KW, W_EXTENDS)),
    (b"implements", w(IMPLEMENTS_KW, W_IMPLEMENTS)),
    (b"throws", w(THROWS_KW, W_THROWS)),
    (b"package", w(PACKAGE_KW, W_PACKAGE)),
    (b"import", w(IMPORT_KW, W_IMPORT)),
    (b"URL", w(CLASS, W_TYPE)),
    (b"URI", w(CLASS, W_TYPE)),
    (b"UUID", w(CLASS, W_TYPE)),
    (b"record", w(STORAGE_TYPE, W_RECORD)),
    (b"sealed", w(MODIFIER, W_SEALED)),
    (b"non", w(MODIFIER, W_NON)),
    (b"yield", w(YIELD_KW, W_YIELD)),
    (b"when", w(WHEN_KW, W_WHEN)),
    (b"permits", w(PERMITS_KW, W_PERMITS)),
    (b"module", w(STORAGE_TYPE, W_MODULE)),
    (b"open", w(MODIFIER, W_OPEN)),
];

const N: usize = LIST.len();
const TEXT: [&[u8]; N] = {
    let mut t: [&[u8]; N] = [b""; N];
    let mut i = 0;
    while i < N {
        t[i] = LIST[i].0;
        i += 1;
    }
    t
};
static WORDS: Words<256, N, { text_len(&TEXT) }> = Words::new(&TEXT);
/// A word's leaf and action by its id; 0 for none.
static INFO: [u16; N + 1] = {
    let mut t = [0u16; N + 1];
    let mut i = 0;
    while i < N {
        t[i + 1] = LIST[i].1;
        i += 1;
    }
    t
};

/// What word `w` is, 0 for a name.
#[inline(always)]
pub(super) fn info(w: &[u8]) -> u16 {
    WORDS.value(w, &INFO)
}

/// A word's leaf.
#[inline(always)]
pub(super) fn leaf(w: u16) -> u16 {
    w & 0xff
}

/// A word's action.
#[inline(always)]
pub(super) fn action(w: u16) -> u8 {
    (w >> 8) as u8
}

/// Whether `w` is a keyword wherever it stands: no name, no soft one.
#[inline(always)]
pub(super) fn reserved(w: u16) -> bool {
    w != 0 && !matches!(action(w), W_VAR | W_TYPE | W_SOFT..)
}
