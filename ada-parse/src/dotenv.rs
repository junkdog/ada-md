//! `.env` files by a scanner on the line-format engine: bat's `DotENV` compiled by hand. A line
//! that starts with `#` is a comment; any other is `main`'s tokens (a name before its `=`,
//! `export`, a constant after the `=`, a number, a comment, the strings) from its first byte, as
//! bat's grammar reads them, but where `.env`'s readers read otherwise (X-116): `export` only as
//! the line's first word, in lowercase, before a blank (`export A=1`), `true`, `false` and `null`
//! only as whole words, a number only as the whole of its token (`1.5x` none), a quote after a word
//! its text (X-235: `APP_NAME=Bob's App`). A `"` or `'` string at a value's start runs on across
//! lines, and is all the state there is; one elsewhere ends with its line.
//!
//! `main` tests its patterns at a byte where one can start, in the grammar's order, where
//! syntect asks every pattern for its leftmost match; the bytes none can start at are passed in
//! one step ([`CLASS`]). Names' `\x{7f}-\x{ff}` is any byte past ASCII here, and `\w` ASCII
//! plus those.

use crate::emit::{Push, Runs, Sink};
use crate::line_format::{Cursor, Format, find, leads};
use crate::matcher::{Atom, Line, atoms, is_space};
use crate::prim::stops;
use crate::{Out, State};

atoms! {
    INTERPOLATED = "string.interpolated.env",
    TEMPLATE_END = "keyword.other.template.end.env",
    VARIABLE_MARK = "punctuation.definition.variable.env",
    VARIABLE_S = "variable.other.env",
    DOUBLE = "string.quoted.double.env",
    STR_END = "punctuation.definition.string.end",
    SINGLE = "string.quoted.single.env",
    ESCAPE = "constant.character.escape.env",
    TEMPLATE_BEGIN = "keyword.other.template.begin.env",
    COMMENT = "comment.line.number-sign.env",
    COMMENT_MARK = "punctuation.definition.comment.env",
    STR_BEGIN = "punctuation.definition.string.begin.env",
    ASSIGNMENT = "keyword.operator.assignment.env",
    KEYWORD = "keyword.other.env",
    CONSTANT = "constant.language.env",
    NUMERIC = "constant.numeric.env",
}

const COMMENT: u16 = 1;
const COMMENT_MARK: u16 = 2;
const ASSIGNMENT: u16 = 3;
const NAME: u16 = 4;
const EXPORT: u16 = 5;
const CONSTANT: u16 = 6;
const NUMBER: u16 = 7;
const DOUBLE: u16 = 8;
const DOUBLE_BEGIN: u16 = 9;
const DOUBLE_END: u16 = 10;
const ESCAPE: u16 = 11;
const VARIABLE_MARK: u16 = 12;
const VARIABLE: u16 = 13;
const TEMPLATE_BEGIN: u16 = 14;
const TEMPLATE_END: u16 = 15;
const SINGLE: u16 = 16;
const SINGLE_BEGIN: u16 = 17;
const SINGLE_END: u16 = 18;

/// Each kind's scopes under `source.env`, by kind; kind 0 is none.
const KIND_LISTS: [&[Atom]; 19] = [
    &[],
    &[s::COMMENT],
    &[s::COMMENT, s::COMMENT_MARK],
    &[s::ASSIGNMENT],
    &[s::VARIABLE_S],
    &[s::KEYWORD],
    &[s::CONSTANT],
    &[s::NUMERIC],
    &[s::DOUBLE],
    &[s::DOUBLE, s::STR_BEGIN],
    &[s::DOUBLE, s::STR_END],
    &[s::DOUBLE, s::ESCAPE],
    &[s::DOUBLE, s::VARIABLE_MARK, s::VARIABLE_S],
    &[s::DOUBLE, s::VARIABLE_S],
    &[s::DOUBLE, s::INTERPOLATED, s::TEMPLATE_BEGIN],
    &[s::DOUBLE, s::INTERPOLATED, s::TEMPLATE_END],
    &[s::SINGLE],
    &[s::SINGLE, s::STR_BEGIN],
    &[s::SINGLE, s::STR_END],
];

crate::strs!(static KINDS = KIND_LISTS of ATOMS);

/// The scopes under `source.env` a kind carries, outermost first.
pub fn scopes(kind: u16) -> Vec<&'static str> {
    KINDS.get(usize::from(kind)).map_or_else(Vec::new, |k| {
        k.split(' ').filter(|s| !s.is_empty()).collect()
    })
}

/// The context open at the scan's place, as the line leaves it: `main` (0, its text without a
/// scope), a `"` string, a `${…}` or `{…}` in one, a `'` string.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Ctx {
    Main = 0,
    Double = 1,
    Interpolation = 2,
    Single = 3,
}

/// Lex `b`, a line without its `\n`, from `state`.
#[inline(never)]
pub fn line(b: &[u8], state: &mut State, out: &mut Out) {
    crate::line_format::line::<DotEnv, _>(b, state, out, &mut Push);
}

/// [`line()`]'s lexemes written to `k`, a run sink (X-069).
/// Inline in a block's loop, [`crate::lex_runs`]' line too (X-050).
pub(crate) struct RunLine;

impl crate::LineScan for RunLine {
    #[inline(always)]
    fn scan(b: &[u8], state: &mut State, out: &mut Out, k: &mut Runs) {
        crate::line_format::line::<DotEnv, _>(b, state, out, k);
    }
}

struct DotEnv;

impl Format for DotEnv {
    // `(#).*(?m:$)\n?`, the blanks before it `main`'s
    const LEAD: [u8; 256] = leads(b"#", b"");
    const COMMENT_TEXT: u16 = COMMENT;
    const COMMENT_MARK: u16 = COMMENT_MARK;
    const COMMENT_BLANKS: bool = false;

    #[inline(always)]
    fn resume<K: Sink>(c: &mut Cursor<K>, open: u64) -> u64 {
        let ctx = match open {
            1 => Ctx::Double,
            2 => Ctx::Interpolation,
            _ => Ctx::Single,
        };
        scan(c, 0, ctx)
    }

    /// `main` from the blank before `p`, where `\s?(true|false|null)` can start: none of
    /// `main`'s patterns starts at a blank that another blank follows.
    #[inline(always)]
    fn entry<K: Sink>(c: &mut Cursor<K>, p: usize) -> u64 {
        scan(c, p.saturating_sub(1), Ctx::Main)
    }
}

/// Each byte's class in `main`: a word's ([`WORD`]: `\w`, ASCII's word bytes and any byte past
/// ASCII, as Oniguruma's Unicode `\w` takes letters), one no pattern starts at ([`SKIP`]: all
/// but `\w`, `\s`, `=`, `#`, the quotes and `.`, a number's start after a word), or another.
static CLASS: [u8; 256] = {
    let keep = stops(b"=#\"'. \t\n\x0b\x0c\r");
    let mut t = [0; 256];
    let mut c = 0;
    while c < 256 {
        let b = c as u8;
        t[c] = if b.is_ascii_alphanumeric() || b == b'_' || b >= 0x80 {
            WORD
        } else if keep[c] {
            0
        } else {
            SKIP
        };
        c += 1;
    }
    t
};
const WORD: u8 = 1;
const SKIP: u8 = 2;

/// `\w` at a byte ([`CLASS`]).
#[inline(always)]
fn is_word(c: u8) -> bool {
    CLASS[usize::from(c)] == WORD
}

/// The line from `p` in `ctx`, the cursor where the spans so far end: what it leaves open.
/// One copy, for a line's entry and a line in a string alike.
#[inline(never)]
fn scan<K: Sink>(c: &mut Cursor<K>, mut p: usize, mut ctx: Ctx) -> u64 {
    let b = c.b;
    let l = Line { b };
    let nl = b.len();
    // whether the string open, or the last one, may run on past the line
    let mut runs_on = true;
    while p < nl {
        match ctx {
            Ctx::Main => {
                while p < nl && CLASS[usize::from(b[p])] == SKIP {
                    p += 1;
                }
                if p == nl {
                    break;
                }
                match main_at(&l, p, c) {
                    Step::To(e) => p = e,
                    Step::Open(e, open, whole) => {
                        p = e;
                        ctx = open;
                        runs_on = whole;
                    }
                }
            }
            Ctx::Double => {
                // to the next byte a pattern can start at
                p = find(b, p, *b"\"${\\");
                if p == nl {
                    break;
                }
                match b[p] {
                    b'"' => {
                        c.tok(Some(DOUBLE), p, p + 1, DOUBLE_END);
                        p += 1;
                        ctx = Ctx::Main;
                    }
                    b'{' => {
                        c.tok(Some(DOUBLE), p, p + 1, TEMPLATE_BEGIN);
                        p += 1;
                        ctx = Ctx::Interpolation;
                    }
                    b'$' if l.at(p + 1) == Some(b'{') => {
                        c.tok(Some(DOUBLE), p, p + 2, TEMPLATE_BEGIN);
                        p += 2;
                        ctx = Ctx::Interpolation;
                    }
                    b'$' => {
                        // `(\$+)(NAME*?\b)`
                        let q = l.run(p, |c| c == b'$');
                        match name_at(&l, q) {
                            Ok(e) => {
                                c.tok(Some(DOUBLE), p, q, VARIABLE_MARK);
                                c.tok(Some(DOUBLE), q, e, VARIABLE);
                                p = e;
                            }
                            // of a run that names nothing, only its last `$` can open a `${`: read
                            // again from each, the run was quadratic (X-237)
                            Err(_) => p = (q - 1).max(p + 1),
                        }
                    }
                    // `\\[nrt\\\$\"\']`
                    _ if l.is(p + 1, |c| b"nrt\\$\"'".contains(&c)) => {
                        c.tok(Some(DOUBLE), p, p + 2, ESCAPE);
                        p += 2;
                    }
                    _ => p += 1,
                }
            }
            Ctx::Interpolation => {
                if b[p] == b'}' {
                    c.tok(Some(DOUBLE), p, p + 1, TEMPLATE_END);
                    p += 1;
                    ctx = Ctx::Double;
                    continue;
                }
                // `(\$+)?([a-zA-Z_\x{7f}-\x{ff}][a-zA-Z0-9_\x{7f}-\x{ff}]*?\b)`
                let q = l.run(p, |c| c == b'$');
                match name_at(&l, q) {
                    Ok(e) => {
                        if q > p {
                            c.tok(Some(DOUBLE), p, q, VARIABLE_MARK);
                        }
                        c.tok(Some(DOUBLE), q, e, VARIABLE);
                        p = e;
                    }
                    // no name from any `$` of the run, nor from inside what was read
                    Err(e) => p = e.max(p + 1),
                }
            }
            Ctx::Single => {
                let q = find(b, p, *b"'");
                if q == nl {
                    p = nl;
                } else {
                    c.tok(Some(SINGLE), q, q + 1, SINGLE_END);
                    p = q + 1;
                    ctx = Ctx::Main;
                }
            }
        }
    }
    let text = match ctx {
        Ctx::Main => None,
        Ctx::Double | Ctx::Interpolation => Some(DOUBLE),
        Ctx::Single => Some(SINGLE),
    };
    c.text(text, nl);
    if runs_on { ctx as u64 } else { 0 }
}

/// What a step in `main` did: moved on to a place, or opened a string there.
enum Step {
    To(usize),
    /// The string's context, and whether it may run on across lines.
    Open(usize, Ctx, bool),
}

/// `\w` at `i`, the `\n` not.
fn word(l: &Line, i: usize) -> bool {
    l.is(i, |c| is_word(c) && c != b'\n')
}

/// `\b` at `i`.
fn boundary(l: &Line, i: usize) -> bool {
    (i > 0 && word(l, i - 1)) != word(l, i)
}

/// `[a-zA-Z_\x{7f}-\x{ff}]`
fn is_name_start(c: u8) -> bool {
    c.is_ascii_alphabetic() || c == b'_' || c >= 0x7f
}

/// `[a-zA-Z0-9_\x{7f}-\x{ff}]`
fn is_name(c: u8) -> bool {
    is_name_start(c) || c.is_ascii_digit()
}

/// `NAME*?\b` at `q`: the shortest run of name characters that a `\b` follows, where it ends; else
/// how far was read, from where no name starts before it either.
fn name_at(l: &Line, q: usize) -> Result<usize, usize> {
    if !l.is(q, is_name_start) {
        return Err(q);
    }
    let mut e = q + 1;
    loop {
        if boundary(l, e) {
            return Ok(e);
        }
        if !l.is(e, is_name) {
            return Err(e);
        }
        e += 1;
    }
}

/// Whether `b` holds `word`, a lowercase word of letters, at `i` in any case: a letter's two
/// cases differ in bit 5 alone, and no other byte sets it to one of them.
#[inline(always)]
fn folded<const N: usize>(b: &[u8], i: usize, word: &[u8; N]) -> bool {
    b.get(i..i + N).is_some_and(|w| {
        let mut d = 0;
        for k in 0..N {
            d |= (w[k] | 0x20) ^ word[k];
        }
        d == 0
    })
}

/// `true|false|null`, in any case, at `i`: where it ends.
fn constant_word(b: &[u8], i: usize) -> Option<usize> {
    let ok = match b.get(i)? | 0x20 {
        b't' => folded(b, i, b"true").then_some(4),
        b'f' => folded(b, i, b"false").then_some(5),
        b'n' => folded(b, i, b"null").then_some(4),
        _ => None,
    };
    ok.map(|n| i + n)
}

/// Whether a value starts at `p`, where alone a quote opens a string that may run on across lines, as
/// `.env`'s readers take one (X-235): past the line's name, `export` before it or not, and its `=`,
/// or a `:` and a blank. A quote elsewhere is a shell's (`echo "$A"` in an `.envrc`): a string where
/// it closes on the line, and text after a word (`APP_NAME=Bob's App`), where bat's grammar opens a
/// string over the lines after it.
#[inline(never)]
fn starts_value(b: &[u8], p: usize) -> bool {
    let back = |mut i: usize, f: fn(u8) -> bool| {
        while i > 0 && f(b[i - 1]) {
            i -= 1;
        }
        i
    };
    let s = back(p, is_space);
    if s == 0 || !(b[s - 1] == b'=' || b[s - 1] == b':' && s < p) {
        return false;
    }
    let e = back(s - 1, is_space);
    let n = back(e, |c| is_word(c) || matches!(c, b'.' | b'-'));
    let k = back(n, is_space);
    n < e && (k == 0 || k < n && b[..k].ends_with(b"export") && back(k - 6, is_space) == 0)
}

/// `main`'s patterns at `p`, in the grammar's order (a comment, the strings, `=`, a name, `export`,
/// a constant, a number); past a word none of them takes, to its end.
#[inline]
fn main_at<K: Sink>(l: &Line, p: usize, o: &mut Cursor<K>) -> Step {
    let b = l.b;
    let c = b[p];
    match c {
        // `(#).*(?m:$)\n?`
        b'#' => {
            o.tok(None, p, p + 1, COMMENT_MARK);
            o.tok(None, p + 1, b.len(), COMMENT);
            return Step::To(b.len());
        }
        b'"' | b'\'' => {
            let whole = starts_value(b, p);
            if !whole && (p > 0 && is_word(b[p - 1]) || find(b, p + 1, [c]) == b.len()) {
                return Step::To(p + 1);
            }
            let (begin, ctx) = if c == b'"' {
                (DOUBLE_BEGIN, Ctx::Double)
            } else {
                (SINGLE_BEGIN, Ctx::Single)
            };
            o.tok(None, p, p + 1, begin);
            return Step::Open(p + 1, ctx, whole);
        }
        _ => {}
    }
    // `(?<=[\w])\s?=`
    if p > 0 && is_word(b[p - 1]) {
        if c == b'=' {
            o.tok(None, p, p + 1, ASSIGNMENT);
            return Step::To(p + 1);
        }
        if is_space(c) && b.get(p + 1) == Some(&b'=') {
            o.tok(None, p, p + 2, ASSIGNMENT);
            return Step::To(p + 2);
        }
    }
    let after_eq = p > 0 && b[p - 1] == b'=';
    if is_word(c) {
        // `([\w]+)(?=\s?\=)`
        let mut e = p + 1;
        while e < b.len() && is_word(b[e]) {
            e += 1;
        }
        if b.get(e) == Some(&b'=') || (e < b.len() && is_space(b[e]) && b.get(e + 1) == Some(&b'='))
        {
            o.tok(None, p, e, NAME);
            return Step::To(e);
        }
        // `export` as a shell reads `export A=1` (X-116): the line's first word, in lowercase, a
        // blank after it; elsewhere, in another case and inside a word (bat's `myexport`), text
        if &b[p..e] == b"export" && b[..p].iter().all(|&c| is_space(c)) && l.is(e, is_space) {
            o.tok(None, p, e, EXPORT);
            return Step::To(e);
        }
        // `(?i)(?<=\=)\s?(true|false|null)`, a whole word (X-116: bat's `TRUEx` the constant
        // `TRUE`)
        if after_eq && let Some(end) = constant_word(b, p).filter(|&end| end == e) {
            o.tok(None, p, end, CONSTANT);
            return Step::To(end);
        }
        // a number's first byte in a word is a digit
        if c.is_ascii_digit()
            && let Some(end) = number_at(l, p)
        {
            o.tok(None, p, end, NUMBER);
            return Step::To(end);
        }
        return Step::To(e);
    }
    if is_space(c) {
        if after_eq && let Some(end) = constant_word(b, p + 1).filter(|&end| !word(l, end)) {
            o.tok(None, p, end, CONSTANT);
            return Step::To(end);
        }
    } else if c == b'.'
        && let Some(end) = number_at(l, p)
    {
        o.tok(None, p, end, NUMBER);
        return Step::To(end);
    }
    Step::To(p + 1)
}

/// A number at `p` as the whole of its token, a run of `\w` and `.` (X-116): `0x` and hex
/// digits, or digits with a `.` and digits after it or not, or `.` and digits, either with an
/// exponent; where it ends. A token that only starts as a number is none (`1.5x`, `1.2.3`, `0x1g`,
/// `1_000`, `a.5`), where bat's `\b`s took its first part (`1.` of `1.5x`).
fn number_at(l: &Line, p: usize) -> Option<usize> {
    let token = |c: u8| is_word(c) && c != b'\n' || c == b'.';
    if p > 0 && l.is(p - 1, token) {
        return None;
    }
    let digits = |i: usize| l.run(i, |c| c.is_ascii_digit());
    let end = if l.at(p) == Some(b'0') && l.is(p + 1, |c| c == b'x' || c == b'X') {
        let h = l.run(p + 2, |c| c.is_ascii_hexdigit());
        if h == p + 2 {
            return None;
        }
        h
    } else {
        let d0 = digits(p);
        let mut e = d0;
        if l.at(e) == Some(b'.') {
            e = digits(e + 1);
        }
        // a digit before the `.` or after it
        if e == p || (d0 == p && e == p + 1) {
            return None;
        }
        // `((e|E)(\+|-)?[0-9]+)?`
        if l.is(e, |c| c == b'e' || c == b'E') {
            let s = e + 1 + usize::from(l.is(e + 1, |c| c == b'+' || c == b'-'));
            let d = digits(s);
            if d > s {
                e = d;
            }
        }
        e
    };
    (!l.is(end, token)).then_some(end)
}

#[cfg(test)]
mod tests {
    use crate::Lang;

    /// What each token of `line` is, by its leaf scope (`-` for none), the plain text left out.
    fn leaves(line: &str) -> Vec<(&str, &str)> {
        crate::tests::marked(Lang::DotEnv, &[line])
            .into_iter()
            .map(|(t, s)| (t, s.rsplit(' ').next().unwrap_or("-")))
            .collect()
    }

    fn kind_of<'a>(got: &[(&'a str, &'a str)], text: &str) -> Option<&'a str> {
        got.iter().find(|(t, _)| *t == text).map(|&(_, s)| s)
    }

    /// `export` as a shell and `.env`'s readers take it (X-116): the line's first word, in
    /// lowercase, before a blank; inside a word, later on the line or in another case it's
    /// text, where bat's grammar took it anywhere (`myexportexport`, `reexport`, `EXPORTER`).
    #[test]
    fn export_starts_a_line() {
        for line in ["export A=1", "  export\tA=1"] {
            let got = leaves(line);
            assert_eq!(
                kind_of(&got, "export"),
                Some("keyword.other.env"),
                "{line:?}: {got:?}"
            );
        }
        for line in [
            "myexportexport=1 reexport",
            "A=1 export B",
            "EXPORT A=1",
            "exporter A=1",
            "x export y",
        ] {
            let got = leaves(line);
            assert!(
                got.iter().all(|(_, s)| *s != "keyword.other.env"),
                "{line:?}: {got:?}"
            );
        }
    }

    /// A quote opens a string that runs on across lines only at a value's start (X-235); one
    /// elsewhere is text after a word or unclosed, else a string that ends with its line.
    #[test]
    fn a_quote_later_in_a_value_is_text() {
        let after = "A=true";
        let next = |line: &str| {
            let m = crate::tests::marked(Lang::DotEnv, &[line, after]);
            let last = m.last().map(|&(t, s)| (t.to_owned(), s));
            last == Some(("true".to_owned(), "constant.language.env"))
        };
        let string = |line: &str| leaves(line).iter().any(|(_, s)| s.contains("string"));
        for line in [
            "APP_NAME=Bob's App",
            "A=it\"s",
            "A= Bob's and Al's",
            "A=x 'y",
            "don't",
        ] {
            assert!(!string(line) && next(line), "{line:?}: {:?}", leaves(line));
        }
        for line in ["echo \"$A\" 'b'", "A=-Dx=\"a b\"", "A=\"a\"'b'"] {
            assert!(string(line) && next(line), "{line:?}: {:?}", leaves(line));
        }
        // no `"` closes in the `${`: open at the end, but not past it
        assert!(next("A=x \"${b\" c"));
        for line in [
            "A=\"x",
            "A = 'x",
            "  export A-b.c=\"x",
            "A: 'x",
            "A=\"a ${b\" c",
        ] {
            assert!(string(line) && !next(line), "{line:?}: {:?}", leaves(line));
        }
    }

    /// Long lines lex in linear time: a run of `$` that names nothing is read once (X-237).
    #[test]
    #[cfg_attr(miri, ignore)]
    fn long_lines_are_linear() {
        for (head, unit) in [
            ("A=\"", "$"),
            ("A=\"${", "$"),
            ("A=\"${", "\x7f"),
            ("", "a='"),
            ("", " \""),
            ("", "= '"),
        ] {
            let [short, long] = [4_000, 16_000].map(|n| head.to_owned() + &unit.repeat(n));
            let (mut a, mut b) = (Vec::new(), Vec::new());
            let run = |s: &str, spans: &mut Vec<crate::Span>| {
                crate::lex(Lang::DotEnv, s, &mut crate::State::default(), spans);
            };
            crate::tests::assert_linear(unit, || run(&short, &mut a), || run(&long, &mut b));
        }
    }

    /// `true`, `false` and `null` after `=` only as whole words (X-116): `TRUEx` and `nullable`
    /// are text, where bat's grammar took their first letters.
    #[test]
    fn constants_are_whole_words() {
        for line in ["a=true", "b= False", "c=NULL # none"] {
            let got = leaves(line);
            assert!(
                got.iter().any(|(_, s)| *s == "constant.language.env"),
                "{line:?}: {got:?}"
            );
        }
        for line in ["z=TRUEx", "n=nullable", "f= falsey"] {
            let got = leaves(line);
            assert!(
                got.iter().all(|(_, s)| *s != "constant.language.env"),
                "{line:?}: {got:?}"
            );
        }
    }

    /// A number only as the whole of its token, a run of `\w` and `.` (X-116): `1.5x`, `1.2.3`,
    /// `0x1g`, `1_000`, `a.5`, `3E-2y` and `0x` hold none, where bat's `\b`s took their first
    /// part (`1.` of `1.5x`).
    #[test]
    fn numbers_are_whole_tokens() {
        for (line, number) in [
            ("N=0x1F", "0x1F"),
            ("F=1.5e+3", "1.5e+3"),
            ("G=.5", ".5"),
            ("H=1. 2", "1."),
            ("I=12e5", "12e5"),
            ("J=-1", "1"),
        ] {
            let got = leaves(line);
            assert_eq!(
                kind_of(&got, number),
                Some("constant.numeric.env"),
                "{line:?}: {got:?}"
            );
        }
        for line in [
            "a=1.5x", "b=1.2.3", "c=0x1g", "d=1_000", "e=a.5", "f=3E-2y", "g=0x", "h=1e", "i=1..2",
        ] {
            let got = leaves(line);
            assert!(
                got.iter().all(|(_, s)| *s != "constant.numeric.env"),
                "{line:?}: {got:?}"
            );
        }
    }
}
