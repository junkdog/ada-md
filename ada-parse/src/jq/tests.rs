//! jq's scanner's tests (X-244): its readings, each departure from bat's grammar among them, the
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
        assert_eq!(state.arg >> SMALL, 0, "{l:?}: past the small bits");
        out.push((spans, state));
    }
    out
}

/// The tokens' texts and scopes, `.jq` left off each scope.
fn of(lines: &[&str]) -> Vec<(String, String)> {
    marked(Lang::Jq, lines)
        .into_iter()
        .map(|(t, s)| (t.to_owned(), s.replace(".jq", "")))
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
        "no {scope} in {got:#?}"
    );
}

const VARIABLE: &str = "variable.other.readwrite";
const BUILTIN_: &str = "support.function.builtin";
const CALL_: &str = "variable.function";
const KEY_: &str = "entity.name.other.key";
const STRING: &str = "string.quoted.double";
const QUANTIFIER: &str = "string.quoted.double keyword.operator.quantifier.regexp";

#[test]
fn words() {
    has(
        &["if . then 1 elif . then 2 else 3 end"],
        "elif",
        "keyword.control.conditional",
    );
    has(
        &["reduce .[] as $x (0; . + $x)"],
        "reduce",
        "keyword.control.flow",
    );
    has(
        &["reduce .[] as $x (0; . + $x)"],
        "as",
        "keyword.context.resource",
    );
    has(
        &["try error(\"x\") catch ."],
        "catch",
        "keyword.control.exception",
    );
    has(
        &["label $out | break $out"],
        "break",
        "keyword.control.flow",
    );
    has(&[". and true or false"], "and", "keyword.operator.logical");
    has(&[". and true or null"], "null", "constant.language.null");
    has(&["map(select(.a)) | length"], "select", BUILTIN_);
    has(&["until(. > 3; . + 1)"], "until", BUILTIN_);
    has(&["f | lib::sub::g(1)"], "f", CALL_);
    has(&["f | lib::sub::g(1)"], "lib::sub::g", CALL_);
    has(&["arrays::f, if::g(1)"], "arrays::f", CALL_);
    has(&["arrays::f, if::g(1)"], "if::g", CALL_);
    has(&["@base64d, @foo"], "@base64d", "constant.language.format");
    // a word longer than any, and one that starts as one
    has(&["mapped, input_line_numbers_and_more"], "mapped", CALL_);
}

/// A `.name` is one token, whatever the name.
#[test]
fn fields_are_plain() {
    for f in [
        ".if", ".length", ".a.map", ".and", ".end.def", "..", ".null?", ".a1_b",
    ] {
        let got = of(&[f]);
        assert!(
            got.iter()
                .all(|(_, s)| s.starts_with("punctuation.accessor")
                    || s == "keyword.operator.optional"),
            "{f}: {got:?}"
        );
    }
    has(&[".\"a b\".c"], "a b", STRING);
    has(&[".5 + 1."], ".5", "constant.numeric");
    has(&[".5 + 1."], "1.", "constant.numeric");
    has(&["1.5e-3, 1E9"], "1.5e-3", "constant.numeric");
    has(&["1.5e-3, 1E9"], "1E9", "constant.numeric");
    // `1.` then a name: an exponent needs its digits
    has(&["1.e"], "1.", "constant.numeric");
}

#[test]
fn definitions() {
    let l = ["def f(a; $b): a + $b;", "def length: 1;"];
    has(&l, "f", "entity.name.function");
    has(&l, "length", "entity.name.function");
    has(&l[..1], "$b", "variable.parameter");
    has(&["def f(a; $b): 1;"], "a", "variable.parameter");
    // over lines, with comments
    let l = [
        "def",
        "  f # a comment",
        "  (a; # (it's)",
        "   $b)",
        "  : a;",
    ];
    has(&l, "f", "entity.name.function");
    has(&l, "$b", "variable.parameter");
    has(&l[4..], "a", CALL_);
    let got = of(&l);
    assert_eq!(got.last().unwrap().1, "punctuation.terminator");
    assert!(got.contains(&("a".into(), CALL_.into())), "{got:#?}");
    let l = ["def a::b(c::d; $e::f): 1;"];
    has(&l, "a::b", "entity.name.function");
    has(&l, "c::d", "variable.parameter");
    has(&l, "$e::f", "variable.parameter");
    // a name that is no definition's after one without parameters
    has(&["def f: g(1); f"], "g", CALL_);
}

#[test]
fn variables() {
    has(&["$a | $lib::b"], "lib::b", VARIABLE);
    has(
        &["$ENV.HOME, $__loc__, $ARGS.named"],
        "ENV",
        "variable.language",
    );
    has(
        &["$ENV.HOME, $__loc__, $ARGS.named"],
        "__loc__",
        "variable.language",
    );
    has(&["$ENVY"], "ENVY", VARIABLE);
    has(&["$if"], "if", VARIABLE);
}

#[test]
fn operators() {
    for (o, s) in [
        ("//", "keyword.operator.logical"),
        ("?//", "keyword.operator.logical"),
        ("//=", "keyword.operator.assignment"),
        ("|=", "keyword.operator.assignment"),
        ("%=", "keyword.operator.assignment"),
        ("=", "keyword.operator.assignment"),
        ("==", "keyword.operator.comparison"),
        ("!=", "keyword.operator.comparison"),
        ("<=", "keyword.operator.comparison"),
        ("%", "keyword.operator.arithmetic"),
        ("-", "keyword.operator.arithmetic"),
        ("|", "keyword.operator"),
        (",", "punctuation.separator.sequence"),
        ("?", "keyword.operator.optional"),
    ] {
        has(&[&format!("$a {o} $b")], o, s);
    }
}

/// An object's keys are any words, to their `:` or `,`, and no name in a value is one.
#[test]
fn keys() {
    let l = ["{if: 1, map, $x, \"b\": f, (g): h, @json \"c\": 3, a: [i, j], k: {l: m}}"];
    for k in ["if", "map", "a", "k", "l"] {
        has(&l, k, KEY_);
    }
    for c in ["f", "g", "h", "i", "j", "m"] {
        has(&l, c, CALL_);
    }
    has(&l, "x", VARIABLE);
    // over lines, past comments, and in a pattern
    let l = ["{", "  # keys", "  a:", "    f,", "  b", "  : 1", "} | g"];
    has(&l, "a", KEY_);
    has(&l, "b", KEY_);
    has(&l, "f", CALL_);
    has(&l, "g", CALL_);
    has(&[". as {a: $x, b: [$y]} | f"], "b", KEY_);
    // a comma in a call or an array in a value
    has(&["{a: f(1, g), b: [1, h]}"], "g", CALL_);
    has(&["{a: f(1, g), b: [1, h]}"], "h", CALL_);
    has(&["{a::b: 1}"], "a::b", KEY_);
    // outside an object
    none(&["[a, b] | (c, d), e"], KEY_);
}

/// A string's `\(…)` is code, to its own `)`.
#[test]
fn interpolations() {
    let l = ["\"a \\(f(1) + \"b \\(g) c\") d\" | h"];
    has(&l, "f", CALL_);
    has(&l, "g", CALL_);
    has(&l, "h", CALL_);
    has(&l, "a ", STRING);
    has(&l, " c", STRING);
    has(&l, " d", STRING);
    has(
        &l,
        "\\(",
        "string.quoted.double constant.character.escape.begin_interp",
    );
    // with brackets, braces and strings that hold a `)`
    let l = ["\"\\({a: [\")\"], b: (1)}.a) x\", f"];
    has(&l, "a", KEY_);
    has(&l, " x", STRING);
    has(&l, "f", CALL_);
    // over lines
    let l = ["\"a \\(", "  f(\")", "\") ", ") b", " c\" | g"];
    has(&l, "f", CALL_);
    has(&l, " b", STRING);
    has(&l, " c", STRING);
    has(&l, "g", CALL_);
    // a stray `)` closes nothing
    has(&["f) | \"a\\(1)b\""], "b", STRING);
}

#[test]
fn strings() {
    let escape = "string.quoted.double constant.character.escape";
    for e in ["\\n", "\\\"", "\\\\", "\\/", "\\u00e9"] {
        has(&[&format!("\"a{e}b\"")], e, escape);
    }
    // none of jq's
    none(&["\"a\\qb\\u12\""], escape);
    has(&["\"a\\qb\\u12\" | f"], "f", CALL_);
    // a string takes its lines' ends, a `\` there too
    has(&["\"a", "b # c", "d\" | f"], "b # c", STRING);
    has(&["\"a", "b # c", "d\" | f"], "f", CALL_);
    has(&["\"a\\", "\" | f"], "f", CALL_);
    has(&["\"\" | f"], "f", CALL_);
    has(&["\"é\\é\" | f"], "f", CALL_);
}

/// A `\` at a comment's end carries it over the line's, as jq 1.7.1 and Tcl have it.
#[test]
fn comments() {
    let comment = "comment.line";
    has(&["f # it's \"a\"", "g"], " it's \"a\"", comment);
    has(&["f # it's \"a\"", "g"], "g", CALL_);
    has(&["# a \\", "f"], "f", comment);
    has(&["# a \\\\", "f"], "f", CALL_);
    has(&["# a \\\\\\", "f \\", "g", "h"], "g", comment);
    has(&["# a \\\\\\", "f \\", "g", "h"], "h", CALL_);
    has(&["#\\", "f"], "f", comment);
    // the shell's way to start one
    let l = ["#!/bin/sh", "# \\", "exec jq -f \"$0\" \"$@\"", ".a | f"];
    has(&l, "exec jq -f \"$0\" \"$@\"", comment);
    has(&l, "f", CALL_);
}

/// The strings a regex function takes, in Oniguruma's syntax through the string's escapes.
#[test]
fn regexes() {
    for f in ["test", "match", "capture", "scan", "splits", "sub", "gsub"] {
        has(&[&format!("{f}(\"a+\")")], "+", QUANTIFIER);
    }
    has(
        &["test(\"^\\\\d{2}$\")"],
        "\\\\d",
        "string.quoted.double constant.other.character-class.escape.backslash.regexp",
    );
    has(
        &["capture(\"(?<year>[0-9]+)\")"],
        "year",
        "string.quoted.double entity.name.other.group.regexp",
    );
    // the pieces of one put together, and only its own argument
    has(&["test(\"a+\" + $x + \"b+\"; \"x+\")"], "x+", STRING);
    let got = of(&["test(\"a+\" + $x + \"b+\")"]);
    assert_eq!(
        got.iter().filter(|(_, s)| s == QUANTIFIER).count(),
        2,
        "{got:#?}"
    );
    has(&["sub(\"a+\"; \"b+\")"], "b+", STRING);
    // no other string in the call
    for l in [
        "test(.a, \"b+\")",
        "test(f(\"b+\"))",
        "[\"b+\"] | test",
        "test | \"b+\"",
        "test(.\"b+\")",
    ] {
        has(&[l], "b+", STRING);
    }
    // `split` takes one only with its flags
    has(&["split(\"a+\")"], "a+", STRING);
    has(&["split(\"a+\" ; null)"], "+", QUANTIFIER);
    has(&["split(\"a\\\"+\"; null)"], "+", QUANTIFIER);
    // over a `\(…)`, its group open, and over lines
    let l = ["test(\"(a+\\(f(\"c+\"))b+)$\") | g"];
    let got = of(&l);
    assert_eq!(
        got.iter().filter(|(_, s)| s == QUANTIFIER).count(),
        2,
        "{got:#?}"
    );
    assert!(
        got.contains(&(
            ")".into(),
            "string.quoted.double punctuation.definition.group.end.regexp".into()
        )),
        "{got:#?}"
    );
    has(&l, "c+", STRING);
    has(&l, "g", CALL_);
    let l = ["test(\"(?x)", "  (a+", "  )+\"; \"g+\") | g"];
    assert_eq!(of(&l).iter().filter(|(_, s)| s == QUANTIFIER).count(), 2);
    has(&l, "g+", STRING);
    has(&l, "g", CALL_);
    // on the next line
    has(&["test(", "  \"a+\"", ")"], "+", QUANTIFIER);
}

#[test]
fn modules() {
    let l = [
        "module {name: \"m\"};",
        "import \"a\" as lib;",
        "import \"d\" as paths;",
        "import \"b\" as $data;",
        "include \"c\" {search: \"./\"};",
    ];
    has(&l, "lib", "variable.other.namespace");
    has(&l, "paths", "variable.other.namespace");
    has(&l, "data", VARIABLE);
    has(&l, "include", "keyword.control.import");
    has(&l, "search", KEY_);
}

/// What follows each form, on its line and on the next, reads as it does alone.
#[test]
fn nothing_runs_past_its_end() {
    const AFTER: &str = "{zq: zq} | \"z\\(zq)\" # zq";
    let want = of(&[AFTER]);
    for form in [
        "\"a\\\"b\" |",
        "\"\\(\"\\(1)\")\" |",
        "# it's \"",
        "{a: 1, \"b\\(2)\": {c: 3}} |",
        "def f($a; b): 1;",
        "def f: 1;",
        "def f(a): \"\\(a)\";",
        "test(\"[\") |",
        "test(\"\\\\\") |",
        "test(\"(\\(1)\") |",
        "split(\"\\\\\") |",
        "@json \"x\\([1, 2])\" |",
        "try error catch . |",
        "[.[] | {a, $b, \"c\"}] |",
        ". as [$a, {b: $c}] ?// $a |",
        "$__loc__ |",
        "1e |",
        ".. |",
        ".a.\"b\"[1:2]? // 3 |",
        "import \"a\" as b;",
        "é ! & ' |",
    ] {
        let mut l: Vec<&str> = form.split('\n').collect();
        l.push(AFTER);
        let got = of(&l);
        assert_eq!(got[got.len() - want.len()..], want[..], "{form}");
    }
}

/// Every field of the state driven, past its cap too, so that a block (a scan carried over its
/// lines) and its lines one at a time can't part.
const DRIVEN: &str = "def\nf\n(a;\n$b\n)\n: test(\n\"(a[\n]\\(\n\"\\(\nsub(\"x\\(\n1\n)y\"; \n{a:\n\
                      1,\nb\n:\n\"c\n\\(\n{\n\"d\\(1)\n\"\n:\n[2\n]\n}\n)\"\n}\n)\n)\"\n)[)(+\n\"\n)\n;\n\
                      # c \\\nd \\\\\\\ne\n. as\n[$a]\n| import \"x\" as\ny; split(\n\"a\n\" \n; 1)\n\
                      \"\\(\"\\(\"\\(\"\\(\"\\(\"\\(\"\\(\"\\(\"\\(\"\\(\"\\(\n1)\")\")\")\")\")\")\")\")\n\
                      [[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[{a:\n1}]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]\n\
                      {a:{a:{a:{a:{a:{a:{a:{a:{a:{a:{a:{a:{a:{a:{a:{a:{a:{a:{a:{a:{a:{a:{a:{a:{a:{a:{a:{a:\n\
                      {a:{a:{a:{a:{a:{a:\n1,\nb}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}, c";

#[test]
fn a_block_is_its_lines() {
    let alone = lines(DRIVEN);
    let mut state = State::default();
    let mut spans = Vec::new();
    let mut got = Vec::new();
    let end = block(&mut state, &mut spans, &mut |c| {
        for l in DRIVEN.lines() {
            got.push(c.next(l.as_bytes()).to_vec());
        }
        None
    });
    assert_eq!(end, None);
    for (i, (l, (s, _))) in DRIVEN.lines().zip(&alone).enumerate() {
        assert_eq!(&got[i], s, "line {i}: {l:?}");
    }
    assert_eq!(state, alone.last().unwrap().1);
}

/// A shell's piece of a program reads as the program's line does, its state in [`BITS`], and what
/// is spliced in is a value or a piece of the string it stands in.
#[test]
fn a_hosted_program() {
    let lex = |pieces: &[(&str, bool)]| {
        let mut st = 0;
        let mut all = Vec::new();
        for (i, &(t, eol)) in pieces.iter().enumerate() {
            let mut spans = Vec::new();
            hosted(
                t.as_bytes(),
                0,
                eol,
                &mut st,
                &mut Out::new(&mut spans),
                Spans::new(),
            );
            assert_eq!(st >> BITS, 0);
            all.extend(spans.iter().map(|s| {
                (
                    t[s.start as usize..s.end as usize].to_owned(),
                    scopes(s.kind).join(" "),
                )
            }));
            if !eol && i + 1 < pieces.len() {
                st = spliced(st);
            }
        }
        all
    };
    let whole: Vec<_> = marked(Lang::Jq, &["{a: \"b\\(", "f)c\", d}"])
        .into_iter()
        .map(|(t, s)| (t.to_owned(), s.to_owned()))
        .collect();
    assert_eq!(lex(&[("{a: \"b\\(", true), ("f)c\", d}", true)]), whole);
    // `{'"$k"': f, b}`, `"a'"$x"'b"`
    let got = lex(&[("{", false), (": f, b}", true)]);
    assert!(
        got.contains(&("f".into(), "variable.function.jq".into())),
        "{got:?}"
    );
    assert!(
        got.contains(&("b".into(), "entity.name.other.key.jq".into())),
        "{got:?}"
    );
    let got = lex(&[("\"a", false), ("b\" | f", true)]);
    assert!(
        got.contains(&("b".into(), "string.quoted.double.jq".into())),
        "{got:?}"
    );
    assert!(
        got.contains(&("f".into(), "variable.function.jq".into())),
        "{got:?}"
    );
    // a comment goes on past a quote, not past its line
    let got = lex(&[("# it", false), ("s f", true), ("g", true)]);
    assert!(
        got.contains(&("s f".into(), "comment.line.jq".into())),
        "{got:?}"
    );
    assert!(
        got.contains(&("g".into(), "variable.function.jq".into())),
        "{got:?}"
    );
}

#[test]
#[cfg_attr(miri, ignore)]
fn long_lines_are_linear() {
    for piece in [
        "\"",
        "\"\\(",
        "\"a\\(1)",
        "test(\"",
        "test(\"[",
        "test(\"(\\(",
        "split(\"a\" ",
        "split(\"",
        "{a:",
        "[",
        ")",
        "}",
        "#\\",
        "\\",
        "a::",
        "$a::",
        "$",
        "@",
        ".",
        "..",
        "?",
        "/",
        "def ",
        "def f(",
        "def f(a;",
        "as ",
        "1e",
        "é",
        "\\u",
        "test(\"\\u",
        "test(\"\\\\",
        "test(\"(?<a",
        "test(\"a{1",
        "\"\" ",
        "test(\"\")",
    ] {
        let lex = |n: usize| {
            let l = piece.repeat(n);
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
        assert_linear(&format!("{piece:?}"), lex(2_000), lex(8_000));
    }
}
