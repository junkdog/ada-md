//! R's scanner's tests (X-172): its readings, each departure from bat's grammar among them, the
//! state across lines, a block against its lines, linear time on long lines.

use super::*;
use crate::Lang;
use crate::tests::{assert_linear, marked};

/// Each line of `text` lexed alone from the state the one before left: its spans (checked in
/// order, on the line) and the state after it.
fn lines(text: &str) -> Vec<(Vec<crate::Span>, State)> {
    let mut state = State::default();
    let mut out = Vec::new();
    for l in text.lines() {
        let mut spans = Vec::new();
        line(l.as_bytes(), &mut state, &mut Out::new(&mut spans));
        let mut at = 0;
        for s in &spans {
            assert!(
                s.start as usize >= at && s.end >= s.start && s.end as usize <= l.len(),
                "{l:?}: {spans:?}"
            );
            at = s.end as usize;
        }
        out.push((spans, state));
    }
    out
}

fn of(lines: &[&str]) -> Vec<(String, String)> {
    marked(Lang::R, lines)
        .into_iter()
        .map(|(t, s)| (t.to_owned(), s.to_owned()))
        .collect()
}

#[track_caller]
fn has(lines: &[&str], text: &str, scopes: &str) {
    let got = of(lines);
    assert!(
        got.iter().any(|(t, s)| t == text && s == scopes),
        "{text:?} as {scopes:?} in {got:#?}"
    );
}

/// No span of a scope holding `scope` in `lines`.
#[track_caller]
fn none(lines: &[&str], scope: &str) {
    let got = of(lines);
    assert!(
        !got.iter().any(|(_, s)| s.contains(scope)),
        "no {scope:?} in {got:#?}"
    );
}

/// `text` is plain: no span is it.
#[track_caller]
fn plain(lines: &[&str], text: &str) {
    let got = of(lines);
    assert!(
        !got.iter().any(|(t, _)| t == text),
        "{text:?} plain in {got:#?}"
    );
}

const DQ: &str = "string.quoted.double.r";
const SQ: &str = "string.quoted.single.r";
const DEFINED: &str = "entity.name.function.r";
const CALLED: &str = "variable.function.r";
const OWN: &str = "support.function.r";
const NAMED: &str = "variable.parameter.r";

#[test]
fn words() {
    let l = ["if (a) b else for (i in 1:2) { next; break }"];
    has(&l, "if", "keyword.control.conditional.if.r");
    has(&l, "else", "keyword.control.conditional.else.r");
    has(&l, "for", "keyword.control.loop.for.r");
    has(&l, "in", "keyword.operator.word.r");
    has(&l, "next", "keyword.control.flow.continue.r");
    has(&l, "break", "keyword.control.flow.break.r");
    has(
        &["repeat return(1)"],
        "return",
        "keyword.control.flow.return.r",
    );
    // `return` is a function's name where it isn't called
    plain(&["f <- return"], "return");
    has(&["NA_character_"], "NA_character_", "constant.language.r");
    has(&["c(...)"], "...", "keyword.other.r");
    has(&["letters"], "letters", "support.constant.misc.r");
    has(&["list(1)"], "list", "storage.type.r");
    plain(&["list"], "list");
    // reserved words are ones whatever follows
    has(&["if", "(a) b"], "if", "keyword.control.conditional.if.r");
    // a member is none
    has(&["x$list(1)"], "list", CALLED);
    has(&["x@c(1)"], "c", CALLED);
    plain(&["x$TRUE"], "TRUE");
    // nor over a line's end
    has(&["x$", "  list(1)"], "list", CALLED);
}

#[test]
fn definitions() {
    for d in [
        "f <- function(x) x",
        "f = function (x) x",
        "f <<- function(x) x",
        "f <- \\(x) x",
    ] {
        has(&[d], "f", DEFINED);
        has(&[d], "x", NAMED);
    }
    has(&["`[.a b` <- function(x) x"], "`[.a b`", DEFINED);
    has(
        &["\"names<-.foo\" <- function(x, value) x"],
        "names<-.foo",
        &format!("{DQ} {DEFINED}"),
    );
    has(&["'a' = function(x) x"], "a", &format!("{SQ} {DEFINED}"));
    none(&["f <- functional(x)"], DEFINED);
    none(&["f <- functions"], DEFINED);
    none(&["f == function(x) x"], DEFINED);
    none(&["self$f <- function(x) x"], DEFINED);
    // an argument's name, not a definition
    let l = ["g(f = function(x) x, \"h\" = function(y) y)"];
    has(&l, "f", NAMED);
    has(&["{", "f = function(x) x"], "f", DEFINED);
    has(&["(\\(x) x)"], "\\", "storage.type.function.r");
}

#[test]
fn parameters_and_arguments() {
    let l = ["f <- function(x, y = c(a, b = 2), ..., `z z`,", "  w) x"];
    for p in ["x", "y", "b", "...", "`z z`", "w"] {
        has(&l, p, NAMED);
    }
    plain(&l, "a");
    has(&l, ")", "punctuation.section.parameters.end.r");
    has(&["f(a = 1)"], "a", NAMED);
    plain(&["f(a == 1)"], "a");
    plain(&["f(x |> a => g(a))"], "a");
    plain(&["(a = 1)"], "a");
    plain(&["{ a = 1 }"], "a");
    // arguments in brackets, as R's grammar has them
    has(&["x[i, drop = FALSE]"], "drop", NAMED);
    has(&["x[[i, exact = TRUE]]"], "exact", NAMED);
    // a call of a call
    has(&["f(x)(y = 2)"], "y", NAMED);
    has(&["l[[1]](y = 2)"], "y", NAMED);
    // brackets in brackets
    let l = ["a[b[1]]", "a[[b[1]]]"];
    has(&l[1..], "]]", "punctuation.section.brackets.double.end.r");
    none(&l[..1], "double");
}

#[test]
fn calls() {
    has(&["foo.bar (1)"], "foo.bar", CALLED);
    has(&["été(1)"], "été", CALLED);
    has(&["`a b`(1)"], "`a b`", CALLED);
    has(&["nchar(x)"], "nchar", OWN);
    plain(&["nchar"], "nchar");
    has(&["my_nchar(x)"], "my_nchar", CALLED);
    // another package's function of a name R has too
    has(&["dplyr::filter(x)"], "filter", CALLED);
    has(&["stats::filter(x)"], "filter", OWN);
    has(&["base:::c(x)"], ":::", "punctuation.accessor.colons.r");
    plain(&["dplyr::filter(x)"], "dplyr");
}

#[test]
fn operators() {
    for (op, scope) in [
        ("%%", "arithmetic"),
        ("%/%", "arithmetic"),
        ("%*%", "arithmetic"),
        ("%in%", "other"),
        ("%||%", "other"),
        ("%my op%", "other"),
        ("%>%", "other"),
        ("|>", "other"),
        ("=>", "other"),
        (":=", "other"),
        ("**", "arithmetic"),
        ("->>", "assignment"),
        ("<<-", "assignment"),
        ("||", "logical"),
        (">=", "logical"),
        ("!=", "logical"),
    ] {
        has(
            &[&format!("a {op} b")],
            op,
            &format!("keyword.operator.{scope}.r"),
        );
    }
    has(&["y ~ x"], "~", "keyword.other.r");
    has(&["?help"], "?", "keyword.other.r");
    has(&["a<--1"], "<-", "keyword.operator.assignment.r");
    plain(&["a % b"], "%");
}

#[test]
fn numbers() {
    let l = ["1e5L; 0x1FL; 0x1.8p3; 2i; .5; 1.5e-3; 7."];
    has(&l, "1e5", "constant.numeric.integer.decimal.r");
    has(
        &l,
        "L",
        "constant.numeric.integer.decimal.r storage.type.numeric.r",
    );
    has(&l, "1F", "constant.numeric.integer.hexadecimal.r");
    has(&l, "1.8p3", "constant.numeric.float.hexadecimal.r");
    has(&l, "2", "constant.numeric.imaginary.decimal.r");
    has(&l, "5e-3", "constant.numeric.float.decimal.r");
    has(&l, "7", "constant.numeric.float.decimal.r");
    has(&["1:10"], "10", "constant.numeric.float.decimal.r");
    plain(&["..1"], "1");
    plain(&["x1"], "1");
}

#[test]
fn strings() {
    let esc = format!("{DQ} constant.character.escape.r");
    let l = [r#""a\tb \x41 \u00e9 \U{1F600} \101 \" d""#];
    for e in ["\\t", "\\x41", "\\u00e9", "\\U{1F600}", "\\101", "\\\""] {
        has(&l, e, &esc);
    }
    // a string goes on over a line's end
    let l = ["x <- \"a", "# b", "c\"; y"];
    has(&l, "# b", DQ);
    plain(&l, "y");
    // raw strings: no escape, a quote in them, any bracket, dashes
    let l = [r#"r"(a\b"c)"; R'--[d]-']--'; r"{e}""#];
    has(&l, "a\\b\"c", DQ);
    has(&l, "d]-'", SQ);
    has(&l, "e", DQ);
    has(
        &l,
        "]--'",
        &format!("{SQ} punctuation.definition.string.end.r"),
    );
    has(&[r##"r"-|a|"b|-""##], "a|\"b", DQ);
    let l = ["r\"-(a", ")\" b", "c)-\" + 1"];
    has(&l, ")\" b", DQ);
    has(&l, "1", "constant.numeric.float.decimal.r");
    // `r` before a string that isn't raw
    has(&["r\"a\""], "a", DQ);
}

#[test]
fn comments() {
    let mark = "comment.line.number-sign.r punctuation.definition.comment.r";
    has(&["## a"], "##", mark);
    let title = "comment.line.number-sign.r entity.name.section.r";
    has(&["# Load data ----"], "Load data", title);
    has(&["  ## B ===== "], "B", title);
    // a rule is no section, nor a comment after code
    none(&["# ----------", "##########", "# - ----"], "section");
    none(&["x # a ----"], "section");
    let tag = "comment.line.roxygen.r keyword.other.r";
    let named = "comment.line.roxygen.r variable.parameter.r";
    let l = ["#' @param x,`y z` , ... The @value of a@b.c"];
    has(&l, "@param", tag);
    for p in ["x", "`y z`", "..."] {
        has(&l, p, named);
    }
    has(&l, " The @value of a@b.c", "comment.line.roxygen.r");
    // an indented block's, R6's methods'
    has(&["    #' @description a"], "@description", tag);
    none(&["x #' @param y"], "roxygen");
    has(&["#' @export"], "@export", tag);
    has(&["#' @ a"], " @ a", "comment.line.roxygen.r");
}

const ANCHOR: &str = "keyword.control.anchor.regexp";
const GROUP: &str = "punctuation.definition.group";

#[test]
fn regexes() {
    for l in [
        "grepl(\"^a\", x)",
        "gsub(pattern = \"^a\", \"b\", x)",
        "gsub(x = y, \"^a\", \"b\")",
        "strsplit(x, \"^a\")",
        "strsplit(x, split = \"^a\")",
        "list.files(d, \"^a\")",
        "list.files(pattern = \"^a\")",
        "ls(pattern = \"^a\")",
        "str_detect(x, \"^a\")",
        "stringr::str_detect(x, \"^a\")",
        "x |> str_detect(\"^a\")",
        "x %>% stringr::str_detect(\"^a\")",
        "str_replace_all(x, c(\"^a\" = \"b\"))",
        "str_detect(x, regex(\"^a\", ignore_case = TRUE))",
        "sub(paste0(\"^a\", b), \"c\", x)",
        "grepl(r\"(^a)\", x)",
        "grepl(\"^a\", x, perl = TRUE)",
    ] {
        has(&[l], "^", &format!("{DQ} {ANCHOR}"));
    }
    // the pipe's call on the next line
    has(
        &["x %>%", "  str_remove(\"^a\")"],
        "^",
        &format!("{DQ} {ANCHOR}"),
    );
    for l in [
        "grepl(\"^a\", x, fixed = TRUE)",
        "gsub(\"a\", \"^b\", x)",
        "grepl(x = \"^a\", p)",
        "strsplit(\"^a\", b)",
        "ls(\"^a\")",
        "str_detect(\"^a\", b)",
        "str_detect(x, fixed(\"^a\"))",
        "str_replace_all(x, c(\"a\" = \"^b\"))",
        "sub(paste(\"a\", collapse = \"^\"), \"c\", x)",
        "sub(x[\"^a\"], \"c\", x)",
        "x$sub(\"^a\")",
        "f(\"^a\")",
    ] {
        none(&[l], "regexp");
    }
    // TRE's groups, its class's `\` a character, its `\d`
    let l = ["grepl(\"(?:a)(?i)\\\\d[\\\\w]\", x)"];
    has(&l, "?:", &format!("{DQ} {GROUP}.no-capture.regexp"));
    has(
        &l,
        "?i",
        &format!("{DQ} keyword.other.option-toggle.regexp"),
    );
    has(
        &l,
        "\\\\d",
        &format!("{DQ} constant.other.character-class.escape.backslash.regexp"),
    );
    has(
        &l,
        "\\\\w",
        &format!("{DQ} constant.other.character-class.set.regexp"),
    );
    // Perl's lookbehind, and the string's own escape
    let l = ["gsub(\"(?<=a)\\t\", \"\", x, perl = TRUE)"];
    has(&l, "\\t", &format!("{DQ} constant.character.escape.r"));
    // another call's flag is its own
    has(
        &["grepl(\"^a\", sub(\"b\", \"\", x, fixed = TRUE))"],
        "^",
        &format!("{DQ} {ANCHOR}"),
    );
}

#[test]
fn sql_in_calls() {
    let select = format!("{DQ} keyword.other.DML.sql");
    for l in [
        "dbGetQuery(con, \"SELECT 1\")",
        "DBI::dbGetQuery(con, \"SELECT 1\")",
        "dbExecute(conn = con, \"SELECT 1\")",
        "dbGetQuery(con, statement = \"SELECT 1\")",
        "dbGetQuery(con, paste0(\"SELECT 1\", x))",
        "con |> dbGetQuery(\"SELECT 1\")",
        "sqldf(\"SELECT 1\")",
        "sql(\"SELECT 1\")",
        "dbGetQuery(con, r\"(SELECT 1)\")",
    ] {
        has(&[l], "SELECT", &select);
    }
    none(&["dbGetQuery(\"SELECT 1\", con)"], "sql");
    none(&["dbGetQuery(con, q, params = \"SELECT 1\")"], "sql");
    none(&["f(\"SELECT 1\")"], "sql");
    // over lines, a line comment ended with its line
    let l = [
        "dbGetQuery(con, \"",
        "  -- a",
        "  SELECT 1",
        "\"); \"SELECT\"",
    ];
    has(&l, "SELECT", &select);
    has(&l, "SELECT", DQ);
}

/// A string's, a name's or an escape's opener alone at a line's end, and the lines after it (the
/// guide's mistake 33).
#[test]
fn openers_at_a_lines_end() {
    for t in [
        "'",
        "\"",
        "r\"",
        "r\"-",
        "r\"(",
        "r\"-(",
        "\\",
        "\"\\",
        "\"\\x",
        "\"\\U{",
        "`",
        "`\\",
        "%",
        "#",
        "#'",
        "#' @",
        "#' @param",
        "#' @param `",
        "#' @param x,",
        "$",
        "@",
        ":",
        "::",
        "x::",
        "x$",
        "<",
        "<<",
        "-",
        "|",
        "0x",
        "1e",
        "1e+",
        "0x1p",
        ".",
        "..",
        "}",
        ")",
        "]",
        "]]",
        "f(",
        "grepl(",
        "grepl(\"",
        "grepl(\"\\",
        "grepl(\"\\\\",
        "grepl(\"[",
        "sql(\"",
        "sql(r\"(",
        "sql('\\",
        "f <-",
        "f <- \\",
        "\"f\" =",
        "é",
        "\"é",
    ] {
        lines(&format!("{t}\nx = 1;\n{t}"));
        lines(&format!("{t}é\né\"{t}"));
    }
}

/// Every kind of frame, deeper than the state keeps, then closed.
const OPEN: [&str; 12] = [
    "f(",
    "(",
    "x[",
    "x[[",
    "{",
    "function(",
    "function(a = ",
    "grepl(",
    "strsplit(x, perl = TRUE, ",
    "str_detect(x, ",
    "dbGetQuery(a, ",
    "sql(paste0(",
];

/// A block lexes as its lines do one at a time, past every field's cap: frames deeper than the
/// state keeps, strings open over lines (raw, SQL's, a regex's), more dashes than a raw string's
/// count holds, a pipe and a `$` at a line's end.
#[test]
fn a_block_lexes_as_its_lines() {
    let mut text = String::new();
    for i in 0..60 {
        text.push_str(OPEN[i % OPEN.len()]);
        text.push('\n');
    }
    for _ in 0..70 {
        text.push_str("}\n)]\n]], a = 'x', \"^b\"\n");
    }
    text.push_str("x %>%\n  str_detect('^a[\nb]')\ny$\n  list(1)\n");
    text.push_str("dbGetQuery(con, \"SELECT -- a\n /* b\n c */ 'd\n' \\\" FROM\")\n");
    text.push_str("sql(r\"--(SELECT '\n)\" ' -- x\nFROM)--\")\ngrepl(r'[(a|[b\nc])]', x)\n");
    let dashes = "-".repeat(300);
    text.push_str(&format!("r\"{dashes}(a\n){dashes}\"\nb"));
    let one = lines(&text);
    let mut state = State::default();
    let mut all = Vec::new();
    let mut v = Vec::new();
    block(&mut state, &mut v, &mut |c| {
        for l in text.lines() {
            all.push(c.next(l.as_bytes()).to_vec());
        }
        None
    });
    assert_eq!(all, one.iter().map(|(s, _)| s.clone()).collect::<Vec<_>>());
    assert_eq!(state, one.last().unwrap().1);
    assert!(one.iter().any(|(_, s)| s.depth > LEVELS));
    assert!(one.iter().any(|(_, s)| s.arg == u16::from(M_STR)));
    assert!(one.iter().any(|(_, s)| s.withs[5] == PIPE));
    assert!(one.iter().any(|(_, s)| s.withs[5] == P_MEMBER));
}

/// Each construct repeated on one long line lexes in linear time (the guide's mistake 17).
#[test]
#[cfg_attr(miri, ignore)]
fn long_lines_are_linear() {
    for unit in [
        "a, ",
        "f(a, ",
        "f(a = ",
        "x[[",
        "x[",
        "]",
        "{)",
        "a <- ",
        "a ",
        "% ",
        "%a",
        "`a",
        "'a' = ",
        "'\\",
        "r'(a",
        "r'(a)-",
        "grepl(",
        "grepl('(a[",
        "grepl(p = ",
        "gsub('a', ",
        "sql('SELECT ",
        "sql('a' ",
        "paste0('a', ",
        "#",
        "# a -",
        "#' @param a, ",
        "1.",
        "x::",
        "x$",
        "\\(",
    ] {
        let (short, long) = (unit.repeat(2_000), unit.repeat(8_000));
        assert_linear(unit, || drop(lines(&short)), || drop(lines(&long)));
    }
}
