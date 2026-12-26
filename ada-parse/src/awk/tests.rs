//! AWK's scanner's tests (X-243): its readings, each departure from bat's grammar among them, the
//! state across lines, a block against its lines, linear time on long lines.

use super::*;
use crate::Lang;
use crate::tests::{assert_linear, marked};

/// Each line of `text` lexed alone from the state the one before left: its spans (checked in
/// order, on the line, on whole characters) and the state after it.
fn lines(text: &str) -> Vec<(Vec<crate::Span>, State)> {
    let mut state = State::default();
    let mut out = Vec::new();
    for l in text.lines() {
        let mut spans = Vec::new();
        line(l.as_bytes(), &mut state, &mut Out::new(&mut spans));
        let mut at = 0;
        for s in &spans {
            assert!(
                s.start as usize >= at && s.end > s.start && s.end as usize <= l.len(),
                "{l:?}: {spans:?}"
            );
            assert!(
                l.is_char_boundary(s.start as usize) && l.is_char_boundary(s.end as usize),
                "{l:?}: a character split, {spans:?}"
            );
            at = s.end as usize;
        }
        assert_eq!(
            state.arg & !u16::from(STATE),
            0,
            "{l:?}: past the seven bits"
        );
        out.push((spans, state));
    }
    out
}

/// The tokens' texts and scopes, `.awk` left off each scope.
fn of(lines: &[&str]) -> Vec<(String, String)> {
    marked(Lang::Awk, lines)
        .into_iter()
        .map(|(t, s)| (t.to_owned(), s.replace(".awk", "")))
        .collect()
}

/// Every `text` in `lines` is of `scopes`, and there is one.
#[track_caller]
fn has(lines: &[&str], text: &str, scopes: &str) {
    let got = of(lines);
    assert!(
        got.iter().any(|(t, s)| t == text && s == scopes),
        "{text:?} as {scopes:?} in {got:#?}"
    );
    assert!(
        got.iter().all(|(t, s)| t != text || s == scopes),
        "every {text:?} as {scopes:?} in {got:#?}"
    );
}

/// `lines` hold no token whose scopes start with `scope`.
#[track_caller]
fn none(lines: &[&str], scope: &str) {
    let got = of(lines);
    assert!(
        got.iter().all(|(_, s)| !s.starts_with(scope)),
        "no {scope:?} in {got:#?}"
    );
}

const VAR: &str = "variable.other.readwrite";
const LANG_VAR: &str = "variable.language";
const CALL: &str = "entity.name.function";
const FUNCTION: &str = "entity.name.function.definition";
const BUILTIN: &str = "support.function";
const CONTROL: &str = "keyword.control";
const PARAMETER: &str = "variable.parameter.function";
const NUMBER: &str = "constant.numeric";
const ARITHMETIC: &str = "keyword.operator.arithmetic";
const ASSIGN: &str = "keyword.operator.assignment";
const DQ: &str = "string.quoted.double";
const ESCAPE: &str = "string.quoted.double constant.character.escape";
const CONVERSION: &str = "string.quoted.double constant.other.placeholder";
const RE: &str = "string.regexp";
const COMMENT: &str = "comment.line.number-sign";

#[test]
fn a_slash_divides_a_value_and_opens_a_regex_elsewhere() {
    for l in [
        "{ x = a / b / c }",
        "{ x = $1/b/c }",
        "{ x = f(1) / b / c }",
        "{ x = a[1] / b / c }",
        "{ x = i++ / b / c }",
        "{ x = NF /b/ c }",
        "{ x = length / b / c }",
        "{ x = \"4\" / b / c }",
        "{ x = 1.5 / b / c }",
    ] {
        none(&[l], RE);
        has(&[l], "/", ARITHMETIC);
    }
    for l in [
        "/b/ { x }",
        "NR == 1, /b/",
        "$1 ~ /b/",
        "!/b/",
        "{ if (/b/) x }",
        "x || /b/",
        "{ return /b/ }",
        "{ split(s, a, /b/) }",
        "{ x = /b/ ? 1 : 2 }",
        "{ x } /b/",
        "x; /b/",
        "{ print /b/ }",
    ] {
        has(&[l], "b", RE);
    }
    has(&["{ x /= 2 }"], "/=", ASSIGN);
    // `/=/` where an operand is next
    has(&["$0 ~ /=/"], "=", RE);
    has(&["/=a/"], "=a", RE);
}

#[test]
fn a_lines_end_ends_a_value() {
    has(&["x = a", "/b/ { y }"], "b", RE);
    // but after a `\`
    none(&["{ x = a \\", "  / b / c }"], RE);
    has(&["{ x = a \\", "  / b / c }"], "/", ARITHMETIC);
    has(&["{ x = a ~ \\", "  /b/ }"], "b", RE);
    has(
        &["{ x = a \\"],
        "\\",
        "punctuation.separator.continuation.line",
    );
}

#[test]
fn a_regex_ends_outside_its_brackets() {
    for l in [
        "/a[/]b/ { x }",
        "{ gsub(/[^/]*$/, \"\"); x }",
        "/[]/]/ { x }",
        "/[^]/]/ { x }",
        "/[[:alpha:]/]/ { x }",
        r"/[\]/]/ { x }",
    ] {
        has(&[l], "x", VAR);
        let marks = of(&[l]);
        let marks = marks
            .iter()
            .filter(|(_, s)| s.starts_with("string.regexp punctuation.definition.string"));
        assert_eq!(marks.count(), 2, "{l}");
    }
}

#[test]
fn a_bracket_nothing_closes_is_a_character() {
    // the one true awk's reading, where gawk's would leave the line open
    let l = ["/a[/ { x = 1 }"];
    has(&l, "x", VAR);
    has(&l, "1", NUMBER);
}

#[test]
fn regexes_are_awks() {
    let l = [r"/^[[:alpha:]_\]]+(a|b){2}\.\/\y$/"];
    has(&l, "^", "string.regexp keyword.control.anchor.regexp");
    has(
        &l,
        "[:alpha:]",
        "string.regexp constant.other.character-class.set.regexp constant.other.character-class.posix.regexp",
    );
    has(
        &l,
        r"\]",
        "string.regexp constant.other.character-class.set.regexp constant.character.escape.backslash.regexp",
    );
    has(&l, "|", "string.regexp keyword.operator.or.regexp");
    has(
        &l,
        r"\/",
        "string.regexp constant.character.escape.backslash.regexp",
    );
    has(&l, r"\y", "string.regexp keyword.control.anchor.regexp");
}

#[test]
fn strings_that_are_regexes() {
    for l in [
        r#"$1 ~ "^a+$""#,
        r#"$1 !~ "^a+$""#,
        r#"{ sub("^a+$", "+") }"#,
        r#"{ gsub ("^a+$", "+") }"#,
        r#"{ x = gensub("^a+$", "+", "g") }"#,
    ] {
        has(
            &[l],
            "^",
            "string.quoted.double keyword.control.anchor.regexp",
        );
    }
    // the string's escapes first: `\\.` is `\.`, `\"` a quote, `\t` a tab
    let l = [r#"$0 ~ "\\.\"x\t[a\\]]""#];
    has(
        &l,
        r"\\.",
        "string.quoted.double constant.character.escape.backslash.regexp",
    );
    has(&l, "\\\"", ESCAPE);
    has(&l, r"\t", ESCAPE);
    // not the ones that aren't: `sub`'s replacement, an argument of another
    has(&[r#"{ sub(/a/, "^b") }"#], "^b", DQ);
    has(&[r#"{ x = index("^b", "c") }"#], "^b", DQ);
    // one its line doesn't close is a string
    has(&[r#"$0 ~ "^b"#], "^b", DQ);
}

#[test]
fn formats() {
    let l = [r#"{ printf "%-10s|%5.2f %d of %%.\n", a, b }"#];
    for c in ["%-10s", "%5.2f", "%d", "%%"] {
        has(&l, c, CONVERSION);
    }
    has(&l, r"\n", ESCAPE);
    has(&[r#"{ printf("%*d", w, x) }"#], "%*d", CONVERSION);
    has(&[r#"{ x = sprintf("%2$s", a) }"#], "%2$s", CONVERSION);
    // no conversion, and no format
    has(&[r#"{ printf "50%" }"#], "50%", DQ);
    has(&[r#"{ print "%s" }"#], "%s", DQ);
    has(&[r#"{ printf "%s", "%d" }"#], "%d", DQ);
    has(&[r#"{ x = sprintf(f, "%d") }"#], "%d", DQ);
}

#[test]
fn strings_and_their_escapes() {
    let l = [r#"{ x = "a\tb\"c\\ \052 \x41 \u263A\." }"#];
    for e in [r"\t", "\\\"", r"\\", r"\052", r"\x41", r"\u263A"] {
        has(&l, e, ESCAPE);
    }
    // gawk takes `\.` for a `.`
    has(&l, r"\.", DQ);
    has(&[r#"{ x = _"text" }"#], "_", "storage.type.string");
    // a `'` and a `#` in one
    has(&["{ x = \"it's # one\" }"], "it's # one", DQ);
    // one goes on past its line only over a `\`
    let two = ["{ x = \"one \\", "two\"; y = 1 }"];
    has(&two, "two", DQ);
    has(&two, "y", VAR);
    has(&["{ x = \"one", "y = 1 }"], "y", VAR);
    let two = ["{ printf \"%d \\", "%s\", a }"];
    has(&two, "%s", CONVERSION);
    let two = ["$0 ~ /ab[c\\", "d]e/ { x }"];
    has(
        &two,
        "d",
        "string.regexp constant.other.character-class.set.regexp",
    );
    has(&two, "x", VAR);
}

#[test]
fn comments() {
    for l in [
        "x # it's /a/",
        "x# it's /a/",
        "{# it's /a/",
        "f(a,# it's /a/",
    ] {
        has(&[l], " it's /a/", COMMENT);
    }
    has(&["#{ x"], "{ x", COMMENT);
    none(&["/#/ { x }"], COMMENT);
}

#[test]
fn names() {
    let l = ["function max(a, b,   i) { return a > b ? a : max(b) }"];
    has(&l[..1], "function", "storage.type.function");
    has(&["function max(a) {"], "max", FUNCTION);
    has(&["function max(a) {"], "a", PARAMETER);
    has(&["{ x = max(b) }"], "max", CALL);
    has(&["{ x = max(b) }"], "b", VAR);
    // gawk takes a `(` after a blank for a group: a variable joined to it
    has(&["{ x = max (b) }"], "max", VAR);
    has(&["{ x = length (b) }"], "length", BUILTIN);
    has(&["{ x = length }"], "length", BUILTIN);
    has(&["{ x = substr($0, 2) }"], "substr", BUILTIN);
    has(&["{ x = $NF }"], "NF", LANG_VAR);
    has(&["{ x = $12 }"], "$12", LANG_VAR);
    has(&["{ x = $i }"], "i", VAR);
    has(&["{ x = $(i) }"], "i", VAR);
    has(&["BEGIN { x }"], "BEGIN", "constant.language");
    // a parameter list over lines, a comment in it
    let two = ["function f(a, # one", "    b)", "{ c }"];
    has(&two, "b", PARAMETER);
    has(&two, "c", VAR);
    // gawk's words are names where they aren't its
    has(&["{ or = and + 1; case = 2; default++ }"], "or", VAR);
    has(&["{ or = and + 1; case = 2; default++ }"], "and", VAR);
    has(&["{ or = and + 1; case = 2; default++ }"], "case", VAR);
    has(&["{ or = and + 1; case = 2; default++ }"], "default", VAR);
    let l = ["{ switch (x) { case /a/: b; case \"c\": d; default: e } }"];
    for w in ["switch", "case", "default"] {
        has(&l, w, CONTROL);
    }
}

#[test]
fn gawks_own() {
    has(
        &["@include \"lib.awk\""],
        "@include",
        "keyword.control.import",
    );
    has(
        &["@namespace \"a\""],
        "@namespace",
        "keyword.control.import",
    );
    has(&["{ x = @f(1) }"], "@", "keyword.operator.indirect");
    has(&["{ x = @/a/ }"], "a", RE);
    has(&["{ x = lib::f(1) + lib::v }"], "lib::f", CALL);
    has(&["{ x = lib::f(1) + lib::v }"], "lib::v", VAR);
    has(&["{ x = a ? b:c }"], "b", VAR);
}

#[test]
fn numbers_and_operators() {
    for n in ["12", "1.5", ".5", "1e3", "1.5e-3", "0x1F", "1."] {
        has(&[&format!("{{ x = {n} }}")], n, NUMBER);
    }
    // no digit after it: a name
    has(&["{ x = 1e }"], "e", VAR);
    for o in ["**", "^", "%", "+", "++"] {
        has(&[&format!("{{ x {o} y }}")], o, ARITHMETIC);
    }
    for o in ["**=", "^=", "%=", "+=", "-=", "*=", "="] {
        has(&[&format!("{{ x {o} y }}")], o, ASSIGN);
    }
    for o in ["==", "!=", "<=", ">=", "<", ">", "~", "!~", "in"] {
        has(
            &[&format!("{{ x {o} y }}")],
            o,
            "keyword.operator.comparison",
        );
    }
    for o in [">>", "|", "|&"] {
        has(
            &[&format!("{{ print x {o} y }}")],
            o,
            "keyword.operator.redirection",
        );
    }
}

/// Texts that leave every mode and every field open at a line's end, in every order.
fn driver() -> String {
    let pieces = [
        "function f(a,",
        "b)",
        "{ x = \"open \\",
        "still\" / 2",
        "{ printf \"%d open \\",
        "%s\", a / b",
        "$0 ~ /a((([b\\",
        "c])))/ / 2",
        "$0 ~ \\",
        "\"^a\"",
        "{ y = a \\",
        "/ b / c",
        "{ gsub( \\",
        "\"a|b\", \"\")",
        "/[é/ é \"é\\é",
        "# c \\",
        "/a\\\\",
        "\\",
        "func",
        "@",
        "x[/",
        "",
    ];
    let mut t = String::new();
    for (i, a) in pieces.iter().enumerate() {
        for b in &pieces[i % 3..] {
            t.push_str(a);
            t.push('\n');
            t.push_str(b);
            t.push('\n');
        }
    }
    t
}

#[test]
fn a_block_lexes_as_its_lines() {
    let text = driver();
    let one = lines(&text);
    let (mut spans, mut state) = (Vec::new(), State::default());
    let mut got = Vec::new();
    block(&mut state, &mut spans, &mut |c| {
        for l in text.lines() {
            got.push(c.next(l.as_bytes()).to_vec());
        }
        None
    });
    for (i, l) in text.lines().enumerate() {
        assert_eq!(got[i], one[i].0, "line {}: {l:?}", i + 1);
    }
    assert_eq!(state, one.last().unwrap().1);
}

#[test]
#[cfg_attr(miri, ignore)]
fn long_lines_lex_in_linear_time() {
    for piece in [
        "/",
        "/[",
        "/[a",
        "[/",
        "/\\",
        "\"",
        "\\",
        "\"\\",
        "x /a",
        "$0 ~ \"[",
        "$0 ~ \"\\\\",
        "/[[:",
        "/[^]",
        "printf \"%",
        "printf \"%1",
        "%",
        "a::",
        "_\"",
        "f(",
        "function f(",
        "@",
        "case ",
        "sub (",
        "1.",
        "0x",
        "/(",
        "/a{1",
        "é",
        "~\"a",
        "/]",
        "[[:a",
    ] {
        for head in [
            "",
            "x = ",
            "/",
            "$0 ~ /[",
            "printf \"",
            "$0 ~ \"",
            "function f(",
        ] {
            let lex = |n: usize| {
                let l = format!("{head}{}", piece.repeat(n));
                move || {
                    let mut spans = Vec::new();
                    line(
                        l.as_bytes(),
                        &mut State::default(),
                        &mut Out::new(&mut spans),
                    );
                    std::hint::black_box(&spans);
                }
            };
            assert_linear(&format!("{head:?} {piece:?}"), lex(2_000), lex(8_000));
        }
    }
}
