//! R on a scanner of ada's own (X-172), from a floor probe (the same files built with
//! `ADA_PARSE_X172_SOL`): one loop over a line's bytes, a byte's action one load from a table
//! ([`ACT`]), a name (`.` and any character past ASCII among its letters) read sixteen bytes a
//! step and looked up once in one table of every word ([`WORDS`]), and frames only for what nests
//! ([`Scan::frames`], six bits a level): braces, parentheses, `[` and `[[`, a call's arguments,
//! a function's parameters and the value of one, and the arguments of a call that takes a regex,
//! SQL or a guest's code. What a name is hangs on the byte after it (`(` a call, `=` in arguments a
//! parameter, `<- function` a definition) and on the token before it only for a member (`$`,
//! `@`), a namespace's (`::`) and a pipe's call ([`Scan::prev`]). A string open at a line's end
//! goes on ([`Scan::mode`]), raw or not, as R's do. Kinds are bat's leaves.
//!
//! R's reading where bat's grammar has none or derails: raw strings (`r"---(…)---"`: bat ends
//! one at its first `"` and reads the file inside out from there); every `%op%` (bat knows a
//! dozen; `%||%` two `%` and a logical); `\(x)` a function; `|>` and `=>` one operator each; `1e5L`,
//! `0x1.8p3` numbers; escapes whole (`\x41`, `\U{1F600}`); a name past ASCII; a definition
//! under a quoted name (`"names<-.foo" <- function`); a backticked name called; arguments' names in
//! `[` as in `(`; a function only of R's own packages `support.function`, not another's of its
//! name (`dplyr::filter(`); roxygen's tags only at a line's start, indented blocks too (R6's);
//! a `####` rule no section. Regexes in base's calls ([`crate::regex`], TRE's dialect, Perl's
//! with `perl = TRUE`, none with `fixed = TRUE`) and stringr's and stringi's (ICU's), SQL in
//! DBI's, sqldf's and dbplyr's ([`crate::sql`]).
//!
//! Guests (X-197): C++ in Rcpp's and inline's calls, HTML in shiny's, rvest's and xml2's,
//! JavaScript in htmlwidgets' and shinyjs' and `tags$script(`, CSS in `tags$style(` and SCSS in
//! `sass(`, each on its own scanner, on the run sink by its own rules ([`crate::guest`]), R's
//! escapes written among its lexemes; on the span sink, or where the rules keep no guest's, R's
//! string, the guest lexed for its state alone. While a guest's string is open at a line's end
//! the state is the guest's, R's own fields one word in bytes no guest's lines set
//! ([`Scan::save_guest`]): a string deeper than seven frames stays R's, and a guest's line that
//! does set one of them loses the guest's state (each line then lexed from a fresh one to the
//! string's end).

#[cfg(test)]
mod tests;
mod text;
mod words;

use crate::emit::{Rules, Run, Runs, Sink, Spans};
use crate::regex;
use crate::sql;
use crate::words::{Words, text_len};
use crate::{Out, State};

/// The floor probe (X-172's `sol`): every word its table leaf, calls, parameters and strings
/// with their escapes; no definition, section, roxygen tag, regex or SQL read.
const SOL: bool = option_env!("ADA_PARSE_X172_SOL").is_some();

/// The leaves: a token's scopes.
const LEAF_LIST: [&str; 69] = [
    "",
    // comments
    "comment.line.number-sign.r",
    "comment.line.number-sign.r punctuation.definition.comment.r",
    "comment.line.number-sign.r entity.name.section.r",
    "comment.line.roxygen.r",
    "comment.line.roxygen.r punctuation.definition.comment.r",
    "comment.line.roxygen.r keyword.other.r",
    "comment.line.roxygen.r variable.parameter.r",
    // strings, four a quote ([`str_leaf`]): the text, its opening, its closing, an escape
    "string.quoted.single.r",
    "string.quoted.single.r punctuation.definition.string.begin.r",
    "string.quoted.single.r punctuation.definition.string.end.r",
    "string.quoted.single.r constant.character.escape.r",
    "string.quoted.double.r",
    "string.quoted.double.r punctuation.definition.string.begin.r",
    "string.quoted.double.r punctuation.definition.string.end.r",
    "string.quoted.double.r constant.character.escape.r",
    // literals
    "constant.language.r",
    "support.constant.misc.r",
    "constant.numeric.float.decimal.r",
    "constant.numeric.float.hexadecimal.r",
    "constant.numeric.integer.decimal.r",
    "constant.numeric.integer.hexadecimal.r",
    "constant.numeric.imaginary.decimal.r",
    "constant.numeric.imaginary.hexadecimal.r",
    "constant.numeric.float.decimal.r punctuation.separator.decimal.r",
    "constant.numeric.float.hexadecimal.r punctuation.definition.numeric.hexadecimal.r",
    "constant.numeric.integer.decimal.r storage.type.numeric.r",
    // keywords
    "keyword.control.conditional.if.r",
    "keyword.control.conditional.else.r",
    "keyword.control.loop.for.r",
    "keyword.control.loop.while.r",
    "keyword.control.loop.repeat.r",
    "keyword.control.flow.break.r",
    "keyword.control.flow.continue.r",
    "keyword.control.flow.return.r",
    "keyword.operator.word.r",
    "storage.type.function.r",
    // names
    "storage.type.r",
    "support.function.r",
    "variable.function.r",
    "variable.parameter.r",
    "entity.name.function.r",
    // operators
    "keyword.operator.assignment.r",
    "keyword.operator.logical.r",
    "keyword.operator.arithmetic.r",
    "keyword.operator.other.r",
    "keyword.other.r",
    "keyword.accessor.dollar.r",
    // punctuation
    "punctuation.accessor.colons.r",
    "punctuation.terminator.semicolon.r",
    "punctuation.separator.arguments.r",
    "punctuation.separator.parameters.r",
    "punctuation.section.arguments.begin.r",
    "punctuation.section.arguments.end.r",
    "punctuation.section.parameters.begin.r",
    "punctuation.section.parameters.end.r",
    "punctuation.section.parens.begin.r",
    "punctuation.section.parens.end.r",
    "punctuation.section.brackets.single.begin.r",
    "punctuation.section.brackets.single.end.r",
    "punctuation.section.brackets.double.begin.r",
    "punctuation.section.brackets.double.end.r",
    "punctuation.section.braces.begin.r",
    "punctuation.section.braces.end.r",
    // a quoted name that a function is assigned to
    "string.quoted.single.r entity.name.function.r",
    "string.quoted.double.r entity.name.function.r",
    // the rest of R's numbers' punctuation
    "constant.numeric.integer.hexadecimal.r punctuation.definition.numeric.hexadecimal.r",
    "constant.numeric.integer.hexadecimal.r storage.type.numeric.r",
    "constant.numeric.imaginary.decimal.r storage.type.numeric.r",
];

crate::strs!(static LEAVES = LEAF_LIST);

// The leaves by name, in the order of `LEAVES`.
const COMMENT: u16 = 1;
const COMMENT_MARK: u16 = 2;
const SECTION: u16 = 3;
const ROXY: u16 = 4;
const ROXY_MARK: u16 = 5;
const ROXY_TAG: u16 = 6;
const ROXY_PARAM: u16 = 7;
/// A string's leaves: four a quote ([`str_leaf`]), its text, then these after it.
const STR: u16 = 8;
const BEGIN: u16 = 1;
const END: u16 = 2;
const ESCAPE: u16 = 3;
const LANGUAGE: u16 = 16;
const MISC: u16 = 17;
const FLOAT: u16 = 18;
const FLOAT_HEX: u16 = 19;
const INT: u16 = 20;
const INT_HEX: u16 = 21;
const IMAG: u16 = 22;
const IMAG_HEX: u16 = 23;
const DECIMAL: u16 = 24;
const HEX_MARK: u16 = 25;
const INT_SUFFIX: u16 = 26;
const IF: u16 = 27;
const ELSE: u16 = 28;
const FOR: u16 = 29;
const WHILE: u16 = 30;
const REPEAT: u16 = 31;
const BREAK: u16 = 32;
const NEXT: u16 = 33;
const RETURN: u16 = 34;
const IN: u16 = 35;
const FUNCTION: u16 = 36;
const STORAGE: u16 = 37;
const SUPPORT: u16 = 38;
const CALL: u16 = 39;
const PARAM: u16 = 40;
const DEF: u16 = 41;
const ASSIGN: u16 = 42;
const LOGICAL: u16 = 43;
const ARITH: u16 = 44;
const OP_OTHER: u16 = 45;
const OTHER: u16 = 46;
const DOLLAR: u16 = 47;
const COLONS: u16 = 48;
const SEMI: u16 = 49;
const COMMA_ARG: u16 = 50;
const COMMA_PARAM: u16 = 51;
const ARGS_BEGIN: u16 = 52;
const ARGS_END: u16 = 53;
const PARAMS_BEGIN: u16 = 54;
const PARAMS_END: u16 = 55;
const PAREN_BEGIN: u16 = 56;
const PAREN_END: u16 = 57;
const BRACKET_BEGIN: u16 = 58;
const BRACKET_END: u16 = 59;
const DBRACKET_BEGIN: u16 = 60;
const DBRACKET_END: u16 = 61;
const BRACE_BEGIN: u16 = 62;
const BRACE_END: u16 = 63;
/// A quoted name defined: this and, under `"`, the next.
const STR_DEF: u16 = 64;
const INT_HEX_MARK: u16 = 66;
const INT_HEX_SUFFIX: u16 = 67;
const IMAG_SUFFIX: u16 = 68;

/// The text leaf of a string, `dq` one in `"`.
#[inline(always)]
const fn str_leaf(dq: bool) -> u16 {
    STR + 4 * dq as u16
}

/// A regex's kinds in a string in `'`, then in `"`; then SQL's.
const RE_BASE: u16 = 72;
const _: () = assert!(LEAVES.len() <= RE_BASE as usize);
const SQL_BASE: u16 = RE_BASE + 2 * regex::KINDS as u16;

/// The scopes under `source.r` a kind carries, outermost first.
pub fn scopes(kind: u16) -> Vec<&'static str> {
    type Inner = fn(u16) -> Vec<&'static str>;
    let (base, kinds, inner): (u16, u16, Inner) = if kind >= SQL_BASE {
        (SQL_BASE, sql::KINDS as u16, sql::scopes)
    } else if kind >= RE_BASE {
        (RE_BASE, regex::KINDS as u16, regex::scopes)
    } else {
        return LEAVES.get(usize::from(kind)).map_or_else(Vec::new, |l| {
            l.split(' ').filter(|s| !s.is_empty()).collect()
        });
    };
    let i = (kind - base) / kinds;
    if i >= 2 {
        return Vec::new();
    }
    let mut out = scopes(str_leaf(i == 1));
    out.extend(inner((kind - base) % kinds));
    out
}

// A byte's action ([`ACT`]).
const A_OTHER: u8 = 0;
const A_SPACE: u8 = 1;
/// A letter, `_`, or a byte past ASCII (a letter, as R reads one in a UTF-8 locale).
const A_NAME: u8 = 2;
const A_DIGIT: u8 = 3;
const A_QUOTE: u8 = 4;
const A_DOT: u8 = 5;
const A_HASH: u8 = 6;
const A_TICK: u8 = 7;
/// `+-*/^<>=!&|~?:`: an operator.
const A_OP: u8 = 8;
const A_LPAREN: u8 = 9;
const A_RPAREN: u8 = 10;
const A_LBRACE: u8 = 11;
const A_RBRACE: u8 = 12;
const A_LBRACKET: u8 = 13;
const A_RBRACKET: u8 = 14;
const A_COMMA: u8 = 15;
const A_SEMI: u8 = 16;
/// `$`, `@`: a member after it.
const A_MEMBER: u8 = 17;
const A_PERCENT: u8 = 18;
/// `\`: a function's, before its `(`.
const A_LAMBDA: u8 = 19;

static ACT: [u8; 256] = {
    let mut t = [A_NAME; 256];
    let mut c = 0;
    while c < 128 {
        let b = c as u8;
        t[c] = match b {
            b' ' | b'\t' | b'\r' | 0x0b | 0x0c => A_SPACE,
            b'a'..=b'z' | b'A'..=b'Z' | b'_' => A_NAME,
            b'0'..=b'9' => A_DIGIT,
            b'"' | b'\'' => A_QUOTE,
            b'.' => A_DOT,
            b'#' => A_HASH,
            b'`' => A_TICK,
            b'+' | b'-' | b'*' | b'/' | b'^' | b'<' | b'>' | b'=' | b'!' | b'&' | b'|' | b'~'
            | b'?' | b':' => A_OP,
            b'(' => A_LPAREN,
            b')' => A_RPAREN,
            b'{' => A_LBRACE,
            b'}' => A_RBRACE,
            b'[' => A_LBRACKET,
            b']' => A_RBRACKET,
            b',' => A_COMMA,
            b';' => A_SEMI,
            b'$' | b'@' => A_MEMBER,
            b'%' => A_PERCENT,
            b'\\' => A_LAMBDA,
            _ => A_OTHER,
        };
        c += 1;
    }
    t
};

// The frames, six bits a level in [`Scan::frames`]; 0 is none (the top level, or a level lost
// past [`LEVELS`]).
/// `{` … `}`.
const F_BRACE: u8 = 1;
/// `(` … `)` that isn't a call's.
const F_PAREN: u8 = 2;
/// A function's parameters, where a name is one.
const F_FUNC: u8 = 3;
/// A function's parameters, in one's default value: code to the next `,`.
const F_FUNC_VALUE: u8 = 4;
/// `[` … `]`.
const F_BRACKET: u8 = 5;
/// `[[` … `]]`.
const F_DBRACKET: u8 = 6;
/// A call's arguments.
const F_CALL: u8 = 7;
/// From here the arguments of a call that takes a regex, SQL or a guest's code: what its
/// strings are (`E_*` less one), times [`ARGS`], and which of the arguments hold it.
const F_EMBED: u8 = 8;
const ARGS: u8 = 5;
/// This argument holds it.
const ON: u8 = 0;
/// The one after this argument does.
const AFTER: u8 = 1;
/// None but one named for it (`pattern =`).
const OFF: u8 = 2;
/// Every one does: `sql("a", "b")`, and `paste0("^", x)` in an argument that does.
const ALL: u8 = 3;
/// Every one but this, a named one (`collapse = `), or the value after a name that does
/// (`c("pattern" = "replacement")`).
const ALL_BUT: u8 = 4;
/// The bits of a level.
const FW: u32 = 6;
const FMASK: u128 = (1 << FW) - 1;
/// The levels [`Scan::frames`] holds.
const LEVELS: u8 = 21;

// What a string's text is, [`text`]'s kinds' bits 4 to 6; 0 for text.
const E_SQL: u8 = 1;
/// TRE's, base R's own: POSIX's extended with Perl's groups and classes.
const E_TRE: u8 = 2;
/// PCRE's, under `perl = TRUE`.
const E_PCRE: u8 = 3;
/// ICU's, stringr's and stringi's.
const E_ICU: u8 = 4;
/// From here a guest's code (X-197), [`text`]'s `guest_lang`.
const E_GUEST: u8 = E_CPP;
const E_CPP: u8 = 5;
const E_HTML: u8 = 6;
const E_JS: u8 = 7;
const E_CSS: u8 = 8;
const E_SCSS: u8 = 9;

/// The frame of a call whose strings are `e`, the arguments that hold it `args`.
const fn embed_frame(e: u8, args: u8) -> u8 {
    F_EMBED + (e - 1) * ARGS + args
}
const _: () = assert!((embed_frame(E_SCSS, ALL_BUT) as u128) < 1 << FW);

/// What an embed's frame `f` makes of its strings ([`E_SQL`]…), and which arguments hold it.
#[inline(always)]
const fn embed_of(f: u8) -> (u8, u8) {
    ((f - F_EMBED) / ARGS + 1, (f - F_EMBED) % ARGS)
}

// What a word is ([`SPECIAL`], [`INFO`]): its leaf in the low byte, an action in the high.
const W_ACTION: u16 = 0xff00;
/// A reserved word: its leaf wherever it stands.
const W_KEYWORD: u16 = 1 << 8;
/// `function`: its parameters in the `(` after it.
const W_FUNCTION: u16 = 2 << 8;
/// A constant: its leaf but as an argument's name.
const W_CONST: u16 = 3 << 8;
/// `return`: a keyword where called, its `(` a parenthesis.
const W_RETURN: u16 = 4 << 8;
/// A call that puts its strings together: in an argument that holds a regex or SQL, they're it.
const W_COMPOSE: u16 = 5 << 8;
/// From here a call that takes a regex or SQL: its frame past this.
const W_EMBED: u16 = 0x80 << 8;

/// A word whose call takes `e`, in the arguments `args`.
const fn takes(e: u8, args: u8) -> u16 {
    W_EMBED | (embed_frame(e, args) as u16) << 8
}
const TRE_FIRST: u16 = takes(E_TRE, ON) | SUPPORT;
const TRE_SECOND: u16 = takes(E_TRE, AFTER) | SUPPORT;
const ICU: u16 = takes(E_ICU, AFTER);
const SQL_SECOND: u16 = takes(E_SQL, AFTER);
const SQL_ALL: u16 = takes(E_SQL, ALL);

/// The words with an action or a leaf of their own, each with what it is; a call's word with no
/// leaf is a call's like any other. The rest are [`words::BUILTINS`].
const SPECIAL: &[(&[u8], u16)] = &[
    (b"if", W_KEYWORD | IF),
    (b"else", W_KEYWORD | ELSE),
    (b"for", W_KEYWORD | FOR),
    (b"while", W_KEYWORD | WHILE),
    (b"repeat", W_KEYWORD | REPEAT),
    (b"break", W_KEYWORD | BREAK),
    (b"next", W_KEYWORD | NEXT),
    (b"in", W_KEYWORD | IN),
    (b"function", W_FUNCTION | FUNCTION),
    (b"return", W_RETURN | RETURN),
    (b"TRUE", W_CONST | LANGUAGE),
    (b"FALSE", W_CONST | LANGUAGE),
    (b"NULL", W_CONST | LANGUAGE),
    (b"NA", W_CONST | LANGUAGE),
    (b"NA_integer_", W_CONST | LANGUAGE),
    (b"NA_real_", W_CONST | LANGUAGE),
    (b"NA_complex_", W_CONST | LANGUAGE),
    (b"NA_character_", W_CONST | LANGUAGE),
    (b"Inf", W_CONST | LANGUAGE),
    (b"NaN", W_CONST | LANGUAGE),
    (b"pi", W_CONST | MISC),
    (b"letters", W_CONST | MISC),
    (b"LETTERS", W_CONST | MISC),
    (b"month.abb", W_CONST | MISC),
    (b"month.name", W_CONST | MISC),
    (b"...", W_CONST | OTHER),
    // the vectors' constructors
    (b"character", STORAGE),
    (b"complex", STORAGE),
    (b"double", STORAGE),
    (b"expression", STORAGE),
    (b"integer", STORAGE),
    (b"list", STORAGE),
    (b"logical", STORAGE),
    (b"numeric", STORAGE),
    (b"single", STORAGE),
    (b"raw", STORAGE),
    // strings put together
    (b"paste", W_COMPOSE | SUPPORT),
    (b"paste0", W_COMPOSE | SUPPORT),
    (b"sprintf", W_COMPOSE | SUPPORT),
    (b"gettextf", W_COMPOSE | SUPPORT),
    (b"c", W_COMPOSE | SUPPORT),
    (b"str_c", W_COMPOSE),
    (b"str_glue", W_COMPOSE),
    (b"glue", W_COMPOSE),
    // base's regexes
    (b"grep", TRE_FIRST),
    (b"grepl", TRE_FIRST),
    (b"sub", TRE_FIRST),
    (b"gsub", TRE_FIRST),
    (b"regexpr", TRE_FIRST),
    (b"gregexpr", TRE_FIRST),
    (b"regexec", TRE_FIRST),
    (b"gregexec", TRE_FIRST),
    (b"strsplit", TRE_SECOND),
    (b"list.files", TRE_SECOND),
    (b"dir", TRE_SECOND),
    (b"ls", takes(E_TRE, OFF) | SUPPORT),
    // testthat's and tidyselect's, base's engine
    (b"expect_match", takes(E_TRE, AFTER)),
    (b"expect_no_match", takes(E_TRE, AFTER)),
    (b"matches", takes(E_TRE, ON)),
    // stringr's and stringi's
    (b"regex", takes(E_ICU, ON)),
    (b"str_count", ICU),
    (b"str_detect", ICU),
    (b"str_ends", ICU),
    (b"str_extract", ICU),
    (b"str_extract_all", ICU),
    (b"str_locate", ICU),
    (b"str_locate_all", ICU),
    (b"str_match", ICU),
    (b"str_match_all", ICU),
    (b"str_remove", ICU),
    (b"str_remove_all", ICU),
    (b"str_replace", ICU),
    (b"str_replace_all", ICU),
    (b"str_split", ICU),
    (b"str_split_1", ICU),
    (b"str_split_fixed", ICU),
    (b"str_split_i", ICU),
    (b"str_starts", ICU),
    (b"str_subset", ICU),
    (b"str_view", ICU),
    (b"str_view_all", ICU),
    (b"str_which", ICU),
    (b"stri_count_regex", ICU),
    (b"stri_detect_regex", ICU),
    (b"stri_extract_all_regex", ICU),
    (b"stri_extract_first_regex", ICU),
    (b"stri_extract_last_regex", ICU),
    (b"stri_locate_all_regex", ICU),
    (b"stri_locate_first_regex", ICU),
    (b"stri_match_all_regex", ICU),
    (b"stri_match_first_regex", ICU),
    (b"stri_replace_all_regex", ICU),
    (b"stri_replace_first_regex", ICU),
    (b"stri_split_regex", ICU),
    (b"stri_subset_regex", ICU),
    // DBI's, and what's built on it: RODBC's, bigrquery's, DatabaseConnector's
    (b"dbExecute", SQL_SECOND),
    (b"dbGetQuery", SQL_SECOND),
    (b"dbGetQueryArrow", SQL_SECOND),
    (b"dbSendQuery", SQL_SECOND),
    (b"dbSendQueryArrow", SQL_SECOND),
    (b"dbSendStatement", SQL_SECOND),
    (b"dbSendUpdate", SQL_SECOND),
    (b"sqlQuery", SQL_SECOND),
    (b"bq_dataset_query", SQL_SECOND),
    (b"bq_project_query", SQL_SECOND),
    (b"executeSql", SQL_SECOND),
    (b"querySql", SQL_SECOND),
    (b"lowLevelExecuteSql", SQL_SECOND),
    (b"lowLevelQuerySql", SQL_SECOND),
    (b"renderTranslateExecuteSql", SQL_SECOND),
    (b"renderTranslateQuerySql", SQL_SECOND),
    (b"glue_data_sql", SQL_SECOND),
    (b"sqldf", takes(E_SQL, ON)),
    (b"build_sql", SQL_ALL),
    (b"glue_sql", SQL_ALL),
    (b"sql", SQL_ALL),
    (b"SQL", SQL_ALL),
    // Rcpp's and inline's
    (b"cppFunction", takes(E_CPP, ON)),
    (b"evalCpp", takes(E_CPP, ON)),
    (b"sourceCpp", takes(E_CPP, OFF)),
    (b"cfunction", takes(E_CPP, AFTER)),
    (b"cxxfunction", takes(E_CPP, AFTER)),
    // shiny's, rvest's and xml2's
    (b"HTML", takes(E_HTML, ALL)),
    (b"minimal_html", takes(E_HTML, ON)),
    (b"read_html", takes(E_HTML, ON)),
    // htmlwidgets' and shinyjs'
    (b"JS", takes(E_JS, ALL)),
    (b"onRender", takes(E_JS, AFTER)),
    (b"runjs", takes(E_JS, ON)),
    (b"extendShinyjs", takes(E_JS, OFF)),
    (b"inlineCSS", takes(E_CSS, ON)),
    // sass's and bslib's
    (b"sass", takes(E_SCSS, ON)),
    (b"bs_add_rules", takes(E_SCSS, AFTER)),
];

const N: usize = SPECIAL.len() + words::BUILTINS.len();
static WORD_TEXT: [&[u8]; N] = {
    let mut t: [&[u8]; N] = [b""; N];
    let mut i = 0;
    while i < N {
        t[i] = if i < SPECIAL.len() {
            SPECIAL[i].0
        } else {
            words::BUILTINS[i - SPECIAL.len()]
        };
        i += 1;
    }
    t
};
static WORDS: Words<4096, N, { text_len(&WORD_TEXT) }> = Words::new(&WORD_TEXT);
/// A word's kind and action by its id; 0 for none.
static INFO: [u16; N + 1] = {
    let mut t = [SUPPORT; N + 1];
    t[0] = 0;
    let mut i = 0;
    while i < SPECIAL.len() {
        t[i + 1] = SPECIAL[i].1;
        i += 1;
    }
    t
};

// What the previous significant token was ([`Scan::prev`]): its kind, and [`PIPE`].
/// Nothing a name or a `(` asks about.
const P_NONE: u8 = 0;
/// `)`, `]`: a `(` after it calls what it closed.
const P_CLOSE: u8 = 1;
/// `$`, `@`: a member's name follows.
const P_MEMBER: u8 = 2;
/// `::` after a package that isn't R's own: its function follows.
const P_OTHERS: u8 = 3;
const P_KIND: u8 = 7;
/// A pipe: the call after it has its first argument from it. Kept over `pkg::`.
const PIPE: u8 = 8;

// What a line starts in ([`Scan::mode`]).
const M_CODE: u8 = 0;
/// A string ([`Scan::sk`] its kind).
const M_STR: u8 = 1;

// A guest's string open at a line's end (X-197): the state is the guest's, R's own fields one
// word of 56 bits (little-endian) in `levels[8..14]` and `withs[7]`, which neither the guests'
// lines set (X-189's footprint census, `x189/foot.txt`: C++'s take `withs[10..14]`, where Perl's
// word is; JavaScript's the levels past eight, 4% of whole files' lines) nor markdown keeps of a
// fence's state.
/// The word's first six bytes, in `levels` from here.
const G_FROM: usize = 8;
/// Its last, in `withs`.
const G_TOP: usize = 7;
/// The layout's mark, the last byte's top bit, which R's own never sets.
const G_ON: u8 = 0x80;
/// The frames a guest's string keeps, from bit 0.
const G_LEVELS: u8 = 7;
const G_DEPTH: u32 = FW * G_LEVELS as u32;
/// A raw string's dashes, up to three.
const G_DASHES: u32 = G_DEPTH + 3;
/// The string's kind, 7 bits ([`text::guest_kind_bits`]).
const G_KIND: u32 = G_DASHES + 2;
/// [`LOST`].
const G_LOST: u64 = 1 << (G_KIND + 7);
const _: () = assert!(G_KIND + 8 == 55);

// [`Scan::guest`].
const NO_GUEST: u8 = 0;
const GUEST: u8 = 1;
/// The guest's state lost: its lines each lexed from a fresh one to the string's end.
const LOST: u8 = 2;

/// Lex `b`, a line of R without its `\n`, from `state`.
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
    s.save(state);
    s.k
}

/// A block of R on one scan opened from `state` ([`crate::Carry`]).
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
    s.save(state);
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
    s.save(state);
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
    /// What each open frame is ([`F_BRACE`]…), six bits a level, the innermost lowest; past
    /// [`LEVELS`] the outer ones are lost.
    frames: u128,
    /// How many frames are open, up to 255.
    depth: u8,
    /// What the line starts in ([`M_CODE`], [`M_STR`]).
    mode: u8,
    /// An open string's kind ([`text`]'s `K_*`).
    sk: u8,
    /// An open raw string's dashes.
    dashes: u8,
    /// A SQL string's context, or a regex's state, between its lines.
    ctx: u8,
    /// The previous significant token ([`P_NONE`]…); over a line's end only a member's `$` and
    /// a pipe.
    prev: u8,
    /// Whether the open string is a guest's code (its kind's `E_*` which one's): [`NO_GUEST`],
    /// [`GUEST`] or [`LOST`].
    guest: u8,
    /// The guest's state at the line's start, where one is open.
    gst: State,
    // The line's own, reset at its start:
    /// The frame the `(` after the last name opens, 0 for none.
    call: u8,
    /// What SQL's scan keeps between the host's turns on a line.
    sql: sql::Embedded,
    k: K,
    out: &'b mut Out<'c>,
}

/// Whether `c` is one of a name's bytes, `[A-Za-z0-9._]` or past ASCII.
#[inline(always)]
const fn is_name_byte(c: u8) -> bool {
    c.is_ascii_alphanumeric() || c == b'_' || c == b'.' || c >= 0x80
}

/// Where the run of a name's bytes from `from` ends: sixteen bytes a step on x86-64 (SSE2's
/// compares, the line's last step read again from its end less sixteen: Scala's, X-137), a byte
/// a step elsewhere.
#[inline(always)]
fn name_run(b: &[u8], from: usize) -> usize {
    let n = b.len();
    #[cfg(target_arch = "x86_64")]
    if n >= 16 && from < n {
        use std::arch::x86_64::*;
        // SAFETY: SSE2 is part of x86-64; every load reads `b[q..q + 16]` with `q + 16 <= n`
        unsafe {
            let misses = |q: usize| {
                let w = _mm_loadu_si128(b.as_ptr().add(q).cast());
                // a letter: `(c | 0x20) - 'a' < 26`, unsigned, as a signed compare biased by 128
                let l = _mm_add_epi8(
                    _mm_or_si128(w, _mm_set1_epi8(0x20)),
                    _mm_set1_epi8((128u8.wrapping_sub(b'a')) as i8),
                );
                let alpha = _mm_cmplt_epi8(l, _mm_set1_epi8((128 + 26) as u8 as i8));
                let d = _mm_add_epi8(w, _mm_set1_epi8((128u8.wrapping_sub(b'0')) as i8));
                let digit = _mm_cmplt_epi8(d, _mm_set1_epi8((128 + 10) as u8 as i8));
                let mark = _mm_or_si128(
                    _mm_cmpeq_epi8(w, _mm_set1_epi8(b'_' as i8)),
                    _mm_cmpeq_epi8(w, _mm_set1_epi8(b'.' as i8)),
                );
                // `w`'s own sign bits: the bytes past ASCII
                let m = _mm_or_si128(_mm_or_si128(alpha, digit), _mm_or_si128(mark, w));
                !(_mm_movemask_epi8(m) as u32) & 0xffff
            };
            let mut i = from;
            while i + 16 <= n {
                let m = misses(i);
                if m != 0 {
                    return i + m.trailing_zeros() as usize;
                }
                i += 16;
            }
            if i == n {
                return n;
            }
            let q = n - 16;
            let m = misses(q) >> (i - q);
            return if m != 0 {
                i + m.trailing_zeros() as usize
            } else {
                n
            };
        }
    }
    let mut e = from;
    while e < n && is_name_byte(b[e]) {
        e += 1;
    }
    e
}

/// The first byte at or past `p` that isn't a space or a tab, or the line's end.
#[inline(always)]
fn skip_blanks(b: &[u8], mut p: usize) -> usize {
    while p < b.len() && matches!(b[p], b' ' | b'\t') {
        p += 1;
    }
    p
}

/// Whether the assignment at `q` (`<-`, `<<-` or `=`) gives a function: `function` or `\(`
/// right after it on the line.
fn defines(b: &[u8], q: usize) -> bool {
    let at = |i: usize| b.get(q + i).copied().unwrap_or(b'\n');
    let n = match (at(0), at(1), at(2)) {
        (b'<', b'-', _) => 2,
        (b'<', b'<', b'-') => 3,
        (b'=', c, _) if !matches!(c, b'=' | b'>') => 1,
        _ => return false,
    };
    let v = skip_blanks(b, q + n);
    match b.get(v) {
        Some(b'f') => {
            b[v..].starts_with(b"function") && !b.get(v + 8).is_some_and(|&c| is_name_byte(c))
        }
        Some(b'\\') => b.get(skip_blanks(b, v + 1)) == Some(&b'('),
        _ => false,
    }
}

/// Whether `name` is one of the packages [`words::BUILTINS`] are from.
fn is_own_package(name: &[u8]) -> bool {
    matches!(
        name,
        b"base" | b"stats" | b"utils" | b"methods" | b"graphics" | b"grDevices"
    )
}

impl<'b, 'c, K: Sink> Scan<'b, 'c, K> {
    #[inline(always)]
    fn new(b: &'b [u8], out: &'b mut Out<'c>, k: K) -> Self {
        Scan {
            b,
            frames: 0,
            depth: 0,
            mode: M_CODE,
            sk: 0,
            dashes: 0,
            ctx: 0,
            prev: P_NONE,
            guest: NO_GUEST,
            gst: State::default(),
            call: 0,
            sql: sql::Embedded {
                is_end: usize::MAX,
                at: 0,
            },
            k,
            out,
        }
    }

    /// The scan's fields from `state`: the frames in its levels and the first two withs, the
    /// rest a byte each in the next four, the mode in [`State::arg`].
    #[inline(always)]
    fn load(&mut self, state: &State) {
        if state.withs[G_TOP] & G_ON != 0 {
            return self.load_guest(state);
        }
        let mut w = [0u8; 16];
        w[..14].copy_from_slice(&state.levels);
        w[14] = state.withs[0];
        w[15] = state.withs[1];
        self.frames = u128::from_le_bytes(w);
        self.depth = state.depth;
        self.ctx = state.withs[2];
        self.sk = state.withs[3];
        self.dashes = state.withs[4];
        self.prev = state.withs[5];
        self.mode = (state.arg & 1) as u8;
    }

    /// The state the scan's last line left, written to `s`: every field as it is, so a block
    /// lexes as its lines do one at a time.
    #[inline(always)]
    fn save(&self, s: &mut State) {
        if self.guest != NO_GUEST {
            return self.save_guest(s);
        }
        let w = self.frames.to_le_bytes();
        *s = State::default();
        s.levels.copy_from_slice(&w[..14]);
        s.withs[0] = w[14];
        s.withs[1] = w[15];
        s.withs[2] = self.ctx;
        s.withs[3] = self.sk;
        s.withs[4] = self.dashes;
        s.withs[5] = self.prev;
        s.depth = self.depth;
        s.arg = u16::from(self.mode);
    }

    /// A line in a guest's string from `state` ([`G_ON`]): R's fields from its word, the guest's
    /// state the rest.
    #[cold]
    #[inline(never)]
    fn load_guest(&mut self, state: &State) {
        let mut w = [0u8; 8];
        w[..6].copy_from_slice(&state.levels[G_FROM..]);
        w[6] = state.withs[G_TOP];
        let v = u64::from_le_bytes(w);
        self.frames = u128::from(v & ((1 << G_DEPTH) - 1));
        self.depth = (v >> G_DEPTH & 7) as u8;
        self.dashes = (v >> G_DASHES & 3) as u8;
        self.sk = text::guest_kind((v >> G_KIND) as u8);
        self.mode = M_STR;
        self.guest = if v & G_LOST != 0 { LOST } else { GUEST };
        self.gst = *state;
        self.gst.levels[G_FROM..].fill(0);
        self.gst.withs[G_TOP] = 0;
    }

    /// The state a line that ends in a guest's string leaves: the guest's, R's fields in its
    /// word.
    #[cold]
    #[inline(never)]
    fn save_guest(&self, s: &mut State) {
        *s = self.gst;
        let v = self.frames as u64
            | u64::from(self.depth) << G_DEPTH
            | u64::from(self.dashes) << G_DASHES
            | u64::from(text::guest_kind_bits(self.sk)) << G_KIND
            | if self.guest == LOST { G_LOST } else { 0 };
        let w = v.to_le_bytes();
        s.levels[G_FROM..].copy_from_slice(&w[..6]);
        s.withs[G_TOP] = w[6] | G_ON;
    }

    /// Whether R's fields fit beside a guest's state.
    fn guest_fits(&self) -> bool {
        self.depth <= G_LEVELS && self.dashes <= 3
    }

    /// The guest's state after a line of its string, lost where the line set a byte of R's word.
    fn guest_after(&mut self, st: State) {
        if st.levels[G_FROM..].iter().any(|&c| c != 0) || st.withs[G_TOP] != 0 {
            self.guest = LOST;
        }
        self.gst = if self.guest == LOST {
            State::default()
        } else {
            st
        };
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

    #[inline(always)]
    fn top(&self) -> u8 {
        (self.frames & FMASK) as u8
    }

    #[inline(always)]
    fn set_top(&mut self, f: u8) {
        if self.depth > 0 {
            self.frames = self.frames & !FMASK | u128::from(f);
        }
    }

    #[inline(always)]
    fn push(&mut self, f: u8) {
        self.frames = self.frames << FW | u128::from(f);
        self.depth = self.depth.saturating_add(1);
    }

    #[inline(always)]
    fn pop(&mut self) {
        if self.depth > 0 {
            self.frames >>= FW;
            self.depth -= 1;
        }
    }

    /// The line, from what the line before left: a string's rest first; the loop out of line
    /// where `SHARED` ([`Scan::code_shared`]).
    #[inline(always)]
    fn lex_line<const SHARED: bool>(&mut self) {
        if !matches!(self.prev, P_MEMBER | PIPE) {
            self.prev = P_NONE;
        }
        self.call = 0;
        let p = if self.mode == M_STR {
            self.string_rest()
        } else {
            0
        };
        if SHARED {
            self.code_shared(p);
        } else {
            self.code(p);
        }
    }

    /// [`Scan::code`] out of line: on the run sink, one copy that the line API and a block's
    /// lines share; on the span sink, which ada doesn't hold, inlined.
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
            let from = p;
            p = match ACT[usize::from(c)] {
                A_SPACE => {
                    let mut e = p + 1;
                    while e < n && ACT[usize::from(b[e])] == A_SPACE {
                        e += 1;
                    }
                    e
                }
                a @ (A_NAME | A_DOT)
                    if a == A_NAME || !b.get(p + 1).is_some_and(u8::is_ascii_digit) =>
                {
                    self.name(p)
                }
                // a digit, or the `.` before one
                A_DIGIT | A_DOT => self.number(p),
                A_QUOTE => self.string(p, p),
                A_HASH => self.comment(p),
                A_TICK => self.ticked(p),
                A_OP => self.op(p),
                A_LPAREN => self.lparen(p),
                A_RPAREN => self.rparen(p),
                A_LBRACE => {
                    self.put_hot(p, p + 1, BRACE_BEGIN);
                    self.push(F_BRACE);
                    self.prev = P_NONE;
                    p + 1
                }
                A_RBRACE => self.rbrace(p),
                A_LBRACKET => {
                    self.prev = P_NONE;
                    if b.get(p + 1) == Some(&b'[') {
                        self.put_hot(p, p + 2, DBRACKET_BEGIN);
                        self.push(F_DBRACKET);
                        p + 2
                    } else {
                        self.put_hot(p, p + 1, BRACKET_BEGIN);
                        self.push(F_BRACKET);
                        p + 1
                    }
                }
                A_RBRACKET => self.rbracket(p),
                A_COMMA => self.comma(p),
                A_SEMI => {
                    self.put(p, p + 1, SEMI);
                    self.prev = P_NONE;
                    p + 1
                }
                A_MEMBER => {
                    if b.get(p + 1) == Some(&b's')
                        && let Some(e) = self.tag(p)
                    {
                        p = e;
                        continue;
                    }
                    self.put_hot(p, p + 1, if c == b'$' { DOLLAR } else { OTHER });
                    self.prev = P_MEMBER;
                    p + 1
                }
                A_PERCENT => self.percent(p),
                A_LAMBDA => self.lambda(p),
                _ => {
                    self.prev = P_NONE;
                    p + 1
                }
            };
            debug_assert!(p > from, "R's code loop stood at {from}");
        }
    }

    /// An operator at `p`, by R's longest match, in bat's leaves.
    #[inline(always)]
    fn op(&mut self, p: usize) -> usize {
        let b = self.b;
        let c = b[p];
        let at = |i: usize| b.get(p + i).copied().unwrap_or(b'\n');
        let c1 = at(1);
        let mut prev = P_NONE;
        let (n, kind) = match c {
            b'=' => {
                if c1 == b'=' {
                    (2, LOGICAL)
                } else if c1 == b'>' {
                    // the pipe's bind, `x |> y => f(y)`
                    (2, OP_OTHER)
                } else {
                    self.equals();
                    (1, ASSIGN)
                }
            }
            b'<' => match c1 {
                b'-' => (2, ASSIGN),
                b'<' if at(2) == b'-' => (3, ASSIGN),
                b'=' => (2, LOGICAL),
                _ => (1, LOGICAL),
            },
            b'-' => match c1 {
                b'>' if at(2) == b'>' => (3, ASSIGN),
                b'>' => (2, ASSIGN),
                _ => (1, ARITH),
            },
            b'>' | b'!' => (1 + usize::from(c1 == b'='), LOGICAL),
            b'&' => (1 + usize::from(c1 == b'&'), LOGICAL),
            b'|' => match c1 {
                b'>' => {
                    prev = PIPE;
                    (2, OP_OTHER)
                }
                b'|' => (2, LOGICAL),
                _ => (1, LOGICAL),
            },
            b':' => match c1 {
                b':' => return self.colons(p),
                b'=' => (2, OP_OTHER),
                _ => (1, OTHER),
            },
            b'*' => (1 + usize::from(c1 == b'*'), ARITH),
            b'~' | b'?' => (1, OTHER),
            // `+`, `/`, `^`
            _ => (1, ARITH),
        };
        self.put_hot(p, p + n, kind);
        self.prev = prev;
        p + n
    }

    /// An `=` in arguments: a parameter's default value after it, or what a name in
    /// `c("pattern" = "replacement")` stands for.
    #[inline(always)]
    fn equals(&mut self) {
        let f = self.top();
        if f == F_FUNC {
            self.set_top(F_FUNC_VALUE);
        } else if f >= F_EMBED && !SOL {
            let (e, args) = embed_of(f);
            if args == ALL {
                self.set_top(embed_frame(e, ALL_BUT));
            }
        }
    }

    /// `::` or `:::` at `p`, after a package's name ([`Scan::name`] has set what follows).
    #[inline(always)]
    fn colons(&mut self, p: usize) -> usize {
        let e = p + 2 + usize::from(self.b.get(p + 2) == Some(&b':'));
        self.put_hot(p, e, COLONS);
        e
    }

    /// `%` at `p`: an operator to the next `%` on the line, whatever its name.
    #[inline(never)]
    fn percent(&mut self, p: usize) -> usize {
        let b = self.b;
        let e = crate::prim::find_in(b, p + 1, b.len(), *b"%") + 1;
        if e > b.len() {
            self.prev = P_NONE;
            return p + 1;
        }
        let (kind, prev) = match &b[p + 1..e - 1] {
            b"" | b"/" | b"*" | b"o" | b"x" => (ARITH, P_NONE),
            b">" | b"<>" | b"T>" | b"!>" => (OP_OTHER, PIPE),
            _ => (OP_OTHER, P_NONE),
        };
        self.put(p, e, kind);
        self.prev = prev;
        e
    }

    /// `\` at `p`: a function's, its parameters after it.
    #[inline(never)]
    fn lambda(&mut self, p: usize) -> usize {
        self.prev = P_NONE;
        if self.b.get(skip_blanks(self.b, p + 1)) == Some(&b'(') {
            self.put(p, p + 1, FUNCTION);
            self.call = F_FUNC;
        }
        p + 1
    }

    /// `,` at `p`.
    #[inline(always)]
    fn comma(&mut self, p: usize) -> usize {
        self.prev = P_NONE;
        let f = self.top();
        let kind = match f {
            0 | F_BRACE | F_PAREN => return p + 1,
            F_FUNC | F_BRACKET | F_DBRACKET => COMMA_PARAM,
            F_FUNC_VALUE => {
                self.set_top(F_FUNC);
                COMMA_PARAM
            }
            F_CALL => COMMA_ARG,
            _ => {
                let (e, args) = embed_of(f);
                let next = match args {
                    AFTER => ON,
                    ON | OFF => OFF,
                    _ => ALL,
                };
                self.set_top(embed_frame(e, next));
                COMMA_ARG
            }
        };
        self.put_hot(p, p + 1, kind);
        p + 1
    }

    /// `(` at `p`: what the name before it opens, a call of what a `)` or `]` closed, or a
    /// parenthesis.
    #[inline(always)]
    fn lparen(&mut self, p: usize) -> usize {
        let f = if self.call != 0 {
            self.call
        } else if self.prev == P_CLOSE {
            F_CALL
        } else {
            F_PAREN
        };
        self.call = 0;
        self.prev = P_NONE;
        let kind = match f {
            F_PAREN => PAREN_BEGIN,
            F_FUNC => PARAMS_BEGIN,
            _ => ARGS_BEGIN,
        };
        self.put_hot(p, p + 1, kind);
        self.push(f);
        p + 1
    }

    /// `)` at `p`: the innermost parenthesis's, with any bracket left open above it.
    #[inline(always)]
    fn rparen(&mut self, p: usize) -> usize {
        self.prev = P_CLOSE;
        let mut f = self.top();
        if matches!(f, 0 | F_BRACE | F_BRACKET | F_DBRACKET) {
            f = self.unwind(|f| !matches!(f, F_BRACE | F_BRACKET | F_DBRACKET));
            if f == 0 {
                return p + 1;
            }
        }
        self.pop();
        let kind = match f {
            F_PAREN => PAREN_END,
            F_FUNC | F_FUNC_VALUE => PARAMS_END,
            _ => ARGS_END,
        };
        self.put_hot(p, p + 1, kind);
        p + 1
    }

    /// `]` at `p`: the innermost bracket's, with any parenthesis left open above it; `]]` a
    /// `[[`'s.
    #[inline(always)]
    fn rbracket(&mut self, p: usize) -> usize {
        self.prev = P_CLOSE;
        let mut f = self.top();
        if !matches!(f, F_BRACKET | F_DBRACKET) {
            f = self.unwind(|f| matches!(f, F_BRACKET | F_DBRACKET));
            if f == 0 {
                return p + 1;
            }
        }
        self.pop();
        if f == F_DBRACKET && self.b.get(p + 1) == Some(&b']') {
            self.put_hot(p, p + 2, DBRACKET_END);
            return p + 2;
        }
        self.put_hot(p, p + 1, BRACKET_END);
        p + 1
    }

    /// `}` at `p`: the innermost brace's, what it left open dropped; a stray one nothing.
    #[inline(always)]
    fn rbrace(&mut self, p: usize) -> usize {
        self.prev = P_NONE;
        if self.top() != F_BRACE && self.unwind_brace() == 0 {
            return p + 1;
        }
        self.pop();
        self.put_hot(p, p + 1, BRACE_END);
        p + 1
    }

    /// A closer whose frame isn't the innermost: the frames above the one it closes (`is`)
    /// dropped, where one is open inside the innermost brace; that frame, or 0 (and nothing
    /// dropped).
    #[cold]
    #[inline(never)]
    fn unwind(&mut self, is: fn(u8) -> bool) -> u8 {
        self.unwind_to(is, true)
    }

    /// [`Scan::unwind`] for a `}`.
    #[cold]
    #[inline(never)]
    fn unwind_brace(&mut self) -> u8 {
        self.unwind_to(|f| f == F_BRACE, false)
    }

    fn unwind_to(&mut self, is: fn(u8) -> bool, in_brace: bool) -> u8 {
        for i in 0..self.depth.min(LEVELS) {
            let f = ((self.frames >> (FW * u32::from(i))) & FMASK) as u8;
            if f != 0 && is(f) {
                for _ in 0..i {
                    self.pop();
                }
                return f;
            }
            if f == 0 || (in_brace && f == F_BRACE) {
                break;
            }
        }
        0
    }

    /// A word at `p`: a raw string's `r`, a keyword, a call, an argument's name, a definition,
    /// or a name.
    #[inline(always)]
    fn name(&mut self, p: usize) -> usize {
        let b = self.b;
        let e = name_run(b, p + 1);
        let c = b.get(e).copied().unwrap_or(b'\n');
        if e == p + 1
            && matches!(c, b'"' | b'\'')
            && matches!(b[p], b'r' | b'R')
            && let Some(s) = self.raw_string(p)
        {
            return s;
        }
        let prev = self.prev;
        self.prev = P_NONE;
        let w = if prev & P_KIND == P_MEMBER {
            0
        } else {
            WORDS.value(&b[p..e], &INFO)
        };
        if matches!(w & W_ACTION, W_KEYWORD | W_FUNCTION) {
            self.put_hot(p, e, w & 0xff);
            if w & W_ACTION == W_FUNCTION {
                self.call = F_FUNC;
            }
            return e;
        }
        let q = skip_blanks(b, e);
        let c = b.get(q).copied().unwrap_or(b'\n');
        let f = self.top();
        if f == F_FUNC {
            self.put_hot(p, e, PARAM);
            return e;
        }
        match c {
            b'(' => return self.call(p, e, q, w, prev),
            b'=' if !matches!(b.get(q + 1), Some(b'=' | b'>')) => {
                if f >= F_BRACKET && prev & P_KIND != P_MEMBER {
                    self.argument_name(p, e, f);
                    return e;
                }
                if !SOL && prev & P_KIND != P_MEMBER && defines(b, q) {
                    self.put(p, e, DEF);
                    return e;
                }
            }
            b'<' if !SOL && prev & P_KIND != P_MEMBER && defines(b, q) => {
                self.put(p, e, DEF);
                return e;
            }
            b':' if q == e && b.get(e + 1) == Some(&b':') => {
                // a package's name: what its `::` leads to, a pipe before it kept
                self.prev = prev & PIPE
                    | if is_own_package(&b[p..e]) {
                        P_NONE
                    } else {
                        P_OTHERS
                    };
                return e;
            }
            _ => {}
        }
        if w & W_ACTION == W_CONST {
            self.put_hot(p, e, w & 0xff);
        }
        e
    }

    /// The name `b[p..e]` (`w` its word) called by the `(` at `q`: its leaf, and the frame its
    /// `(` opens.
    #[inline(always)]
    fn call(&mut self, p: usize, e: usize, q: usize, w: u16, prev: u8) -> usize {
        let action = w & W_ACTION;
        let leaf = w & 0xff;
        self.call = F_CALL;
        if action != 0 && !SOL {
            self.call = self.call_frame(q, action, prev);
        }
        // another package's function of a name R has too is that package's
        let own = leaf != 0 && prev & P_KIND != P_OTHERS;
        self.put_hot(p, e, if own { leaf } else { CALL });
        e
    }

    /// The frame that the `(` at `q` of a word with an action opens: a parenthesis after
    /// `return`, a regex's, SQL's or a guest's arguments.
    #[inline(never)]
    fn call_frame(&self, q: usize, action: u16, prev: u8) -> u8 {
        match action {
            W_RETURN => F_PAREN,
            W_COMPOSE => {
                let f = self.top();
                if f < F_EMBED {
                    return F_CALL;
                }
                let (e, args) = embed_of(f);
                if matches!(args, ON | ALL) {
                    embed_frame(e, ALL)
                } else {
                    F_CALL
                }
            }
            W_EMBED.. => {
                let (mut e, mut args) = embed_of(((action ^ W_EMBED) >> 8) as u8);
                if e == E_TRE {
                    match text::engine(self.b, q) {
                        Some(x) => e = x,
                        None => return F_CALL,
                    }
                }
                if prev & PIPE != 0 && args == AFTER {
                    args = ON;
                }
                let f = self.top();
                if e >= E_GUEST && args == ALL && f >= F_EMBED {
                    // `HTML(` and `JS(` in a guest's argument (`tags$style(HTML("…"))`): its code
                    let (its, held) = embed_of(f);
                    if its >= E_GUEST && matches!(held, ON | ALL) {
                        e = its;
                    }
                }
                embed_frame(e, args)
            }
            _ => F_CALL,
        }
    }

    /// htmltools' `tags$style(` and `tags$script(`, their `$` at `p` and an `s` after it, which
    /// take CSS and JavaScript: written to their `(`; `None` for any other member.
    #[cold]
    #[inline(never)]
    fn tag(&mut self, p: usize) -> Option<usize> {
        let b = self.b;
        let e = name_run(b, p + 1);
        let lang = match &b[p + 1..e] {
            b"style" => E_CSS,
            b"script" => E_JS,
            _ => return None,
        };
        let from = p.checked_sub(4)?;
        if SOL
            || &b[from..p] != b"tags"
            || (from > 0 && is_name_byte(b[from - 1]))
            || b.get(skip_blanks(b, e)) != Some(&b'(')
        {
            return None;
        }
        self.put(p, p + 1, DOLLAR);
        self.put(p + 1, e, CALL);
        self.prev = P_NONE;
        self.call = embed_frame(lang, ALL);
        Some(e)
    }

    /// An argument's name `b[p..e]` in frame `f`.
    #[inline(always)]
    fn argument_name(&mut self, p: usize, e: usize, f: u8) {
        self.put_hot(p, e, PARAM);
        if f >= F_EMBED {
            self.named_argument(p, e, f);
        }
    }

    /// The argument named `b[p..e]` of a call that takes a regex, SQL or a guest's code: it, where
    /// it's named for that, or another, which leaves the arguments by place as they were.
    #[cold]
    #[inline(never)]
    fn named_argument(&mut self, p: usize, e: usize, f: u8) {
        let (kind, args) = embed_of(f);
        let name = &self.b[p..e];
        let its = match kind {
            E_SQL => matches!(name, b"statement" | b"sql" | b"query"),
            E_GUEST.. => {
                matches!(
                    name,
                    b"code"
                        | b"body"
                        | b"includes"
                        | b"html"
                        | b"jsCode"
                        | b"text"
                        | b"input"
                        | b"rules"
                ) || (kind == E_HTML && name == b"x")
            }
            _ => matches!(name, b"pattern" | b"split" | b"regexp" | b"regex"),
        };
        let args = match args {
            ALL | ALL_BUT => ALL_BUT,
            _ if its => ON,
            ON => AFTER,
            a => a,
        };
        self.set_top(embed_frame(kind, args));
    }

    /// A backticked name at `p`: as a name, whatever it holds; one the line doesn't close is
    /// plain to its end.
    #[inline(never)]
    fn ticked(&mut self, p: usize) -> usize {
        let b = self.b;
        let n = b.len();
        let mut e = p + 1;
        loop {
            e = crate::prim::find_in(b, e, n, *b"`\\");
            if e >= n {
                self.prev = P_NONE;
                return n;
            }
            if b[e] == b'`' {
                break;
            }
            e += 2;
            if e > n {
                self.prev = P_NONE;
                return n;
            }
        }
        e += 1;
        let prev = self.prev;
        self.prev = P_NONE;
        let q = skip_blanks(b, e);
        let c = b.get(q).copied().unwrap_or(b'\n');
        let f = self.top();
        let member = prev & P_KIND == P_MEMBER;
        if f == F_FUNC {
            self.put(p, e, PARAM);
        } else if c == b'(' {
            self.put(p, e, CALL);
            self.call = F_CALL;
        } else if c == b'='
            && !matches!(b.get(q + 1), Some(b'=' | b'>'))
            && f >= F_BRACKET
            && !member
        {
            self.argument_name(p, e, f);
        } else if matches!(c, b'=' | b'<') && !SOL && !member && defines(b, q) {
            self.put(p, e, DEF);
        }
        e
    }
}
