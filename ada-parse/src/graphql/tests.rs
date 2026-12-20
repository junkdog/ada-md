//! GraphQL's scanner's tests (X-209): its readings, each departure from bat's grammar among them,
//! the state across lines, a block against its lines, linear time on long lines.

use super::*;
use crate::Lang;
use crate::tests::marked;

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

/// The tokens' texts and scopes, `.graphql` left off each scope.
fn of(lines: &[&str]) -> Vec<(String, String)> {
    marked(Lang::GraphQL, lines)
        .into_iter()
        .map(|(t, s)| (t.to_owned(), s.replace(".graphql", "")))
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

/// `text` in `lines` has no token.
#[track_caller]
fn plain(lines: &[&str], text: &str) {
    let got = of(lines);
    assert!(
        got.iter().all(|(t, _)| t != text),
        "{text:?} plain in {got:#?}"
    );
}

const FIELD: &str = "entity.name.field";
const FIELD_DEF: &str = "entity.name.field.definition";
const PARAM: &str = "variable.parameter";
const TYPE: &str = "variable.type";
const TYPE_BUILTIN: &str = "variable.type support.type";
const ENUM_VALUE: &str = "constant.other";
const STR: &str = "string.quoted.double";
const OTHER: &str = "keyword.other";

#[test]
fn operations() {
    let t = &[
        "query Hero($episode: Episode = JEDI, $withFriends: Boolean!) {",
        "  hero(episode: $episode) {",
        "    name",
        "    friends @include(if: $withFriends) { name }",
        "  }",
        "}",
        "mutation M { a }",
        "subscription S { b }",
    ];
    has(t, "query", "keyword.declaration.query");
    has(t, "Hero", "entity.name.query");
    has(t, "M", "entity.name.mutation");
    has(t, "S", "entity.name.subscription");
    has(&t[..1], "episode", PARAM);
    has(t, "Episode", TYPE);
    has(t, "Boolean", TYPE_BUILTIN);
    has(t, "JEDI", ENUM_VALUE);
    has(&t[..1], "withFriends", PARAM);
    has(t, "hero", FIELD);
    has(t, "name", FIELD);
    has(t, "friends", FIELD);
    has(
        t,
        "include",
        "variable.function.annotation support.function",
    );
    has(t, "if", PARAM);
    has(t, "!", "storage.modifier.required");
    let vars: Vec<_> = of(&t[..2])
        .into_iter()
        .filter(|(t, _)| t == "episode")
        .map(|(_, s)| s)
        .collect();
    assert_eq!(vars, [PARAM, PARAM, "variable.other"]);
}

/// No word is reserved: a definition's keyword is a field's name in a selection.
#[test]
fn keywords_by_place() {
    let t = &[
        "{ type query fragment on input { enum } }",
        "query { schema }",
    ];
    for w in ["type", "fragment", "on", "input", "enum", "schema"] {
        has(t, w, FIELD);
    }
    has(&t[..1], "query", FIELD);
    has(&t[1..], "query", "keyword.declaration.query");
    has(&["{ on: a }"], "on", "entity.name.field.alias");
}

#[test]
fn aliases_and_fragments() {
    let t = &[
        "{",
        "  smallPic: profilePic(size: 64)",
        "  ...UserParts",
        "  ... on Droid { primaryFunction }",
        "  ... @include(if: $x) { a }",
        "}",
        "fragment UserParts on User @x { id }",
    ];
    has(t, "smallPic", "entity.name.field.alias");
    has(t, "profilePic", FIELD);
    has(t, "...", "keyword.operator.spread");
    has(&t[6..], "UserParts", "entity.name.fragment");
    has(&t[..3], "UserParts", "variable.function.fragment");
    has(t, "on", OTHER);
    has(t, "Droid", TYPE);
    has(t, "User", TYPE);
    has(t, "primaryFunction", FIELD);
    has(t, "fragment", "keyword.declaration.fragment");
}

#[test]
fn values() {
    let t = &[
        "{ f(a: 1, b: -2.5e3, c: \"s\", d: true, e: null, f: [1, RED], g: {x: 1, y: {z: false}}) }",
    ];
    has(t, "1", "constant.numeric.integer");
    has(t, "-2.5e3", "constant.numeric.float");
    has(t, "true", "constant.language.boolean.true");
    has(t, "null", "constant.language.null");
    has(t, "false", "constant.language.boolean.false");
    has(t, "RED", ENUM_VALUE);
    has(t, "x", "meta.mapping.key variable.parameter");
    has(t, "z", "meta.mapping.key variable.parameter");
    has(t, "s", STR);
    has(t, "[", "punctuation.section.sequence.begin");
    let braces: Vec<_> = of(t)
        .into_iter()
        .filter(|(t, _)| t == "{")
        .map(|(_, s)| s)
        .collect();
    assert_eq!(
        braces,
        [
            "punctuation.section.block.begin",
            "punctuation.section.mapping.begin",
            "punctuation.section.mapping.begin"
        ]
    );
}

#[test]
fn type_definitions() {
    let t = &[
        "\"\"\"",
        "A character.",
        "\"\"\"",
        "type Human implements Character & Node @key(fields: \"uid\") {",
        "  \"its id\"",
        "  id: ID!",
        "  friends(first: Int = 10, after: String): [Character!]! @deprecated(reason: \"no\")",
        "}",
        "interface Character implements Node { id: ID! }",
        "input ReviewInput { stars: Int! = 5 commentary: String }",
        "enum Episode { NEWHOPE EMPIRE @deprecated JEDI }",
        "union SearchResult = | Human | Droid",
        "scalar DateTime @specifiedBy(url: \"https://x\")",
        "schema { query: Query mutation: Mutation }",
    ];
    has(t, "type", "keyword.declaration.type");
    has(&t[3..4], "Human", "entity.name.type.object");
    has(&t[11..12], "Human", TYPE);
    has(t, "implements", "keyword.declaration.implements");
    has(&t[8..9], "Character", "entity.name.type.interface");
    has(&t[3..4], "Character", TYPE);
    has(t, "&", "keyword.operator");
    has(t, "key", "variable.function.annotation");
    has(t, "fields", PARAM);
    has(t, "id", FIELD_DEF);
    has(t, "friends", FIELD_DEF);
    has(t, "first", PARAM);
    has(t, "10", "constant.numeric.integer");
    has(t, "[", "storage.modifier.list");
    has(
        t,
        "deprecated",
        "variable.function.annotation support.function",
    );
    has(t, "ReviewInput", "entity.name.type.input");
    has(t, "stars", PARAM);
    has(t, "commentary", PARAM);
    has(t, "Episode", "entity.name.type.enum");
    has(t, "NEWHOPE", "entity.name.constant");
    has(t, "JEDI", "entity.name.constant");
    has(t, "SearchResult", "entity.name.type.union");
    has(t, "Droid", TYPE);
    has(t, "DateTime", "entity.name.type.scalar");
    has(
        t,
        "specifiedBy",
        "variable.function.annotation support.function",
    );
    has(t, "schema", "keyword.declaration.schema");
    has(t, "query", OTHER);
    has(t, "Query", TYPE);
    has(t, "A character.", "string.quoted.multiline");
    has(t, "its id", STR);
    let q: Vec<_> = of(&t[4..5])
        .into_iter()
        .filter(|(x, _)| x == "\"")
        .map(|(_, s)| s)
        .collect();
    assert_eq!(
        q,
        [
            "string.quoted.double string.quoted.double.begin",
            "string.quoted.double string.quoted.double.end"
        ]
    );
    has(t, "no", STR);
}

/// What bat's grammar has no reading for: `extend`, `repeatable`, `VARIABLE_DEFINITION`, an
/// `implements` list without `&`, descriptions before operations.
#[test]
fn what_bat_has_not() {
    let t = &[
        "extend type Query @a { b: Int }",
        "extend schema @link(url: \"x\")",
        "directive @auth(requires: Role = ADMIN) repeatable on OBJECT | FIELD_DEFINITION",
        "  | VARIABLE_DEFINITION",
        "type A implements B, C { x: Int }",
        "\"what it does\"",
        "query Q { a }",
    ];
    has(t, "extend", "keyword.declaration.extend");
    has(&t[..1], "Query", "entity.name.type.object");
    has(t, "directive", "keyword.declaration.directive");
    has(t, "auth", "entity.name.definition");
    has(t, "requires", PARAM);
    has(t, "Role", TYPE);
    has(t, "ADMIN", ENUM_VALUE);
    has(t, "repeatable", "keyword.other.repeatable");
    has(&t[2..3], "on", OTHER);
    has(t, "OBJECT", "constant.language");
    has(t, "VARIABLE_DEFINITION", "constant.language");
    has(t, "B", TYPE);
    has(t, "C", TYPE);
    has(&t[4..5], "x", FIELD_DEF);
    has(t, "what it does", STR);
    has(t, "Q", "entity.name.query");
}

/// Documentation's snippets: a selection set without its braces, an elision.
#[test]
fn snippets() {
    let t = &[
        "...",
        "interface Character { name: String }",
        "search(query: $q, first: 10) {",
        "  nodes { id }",
        "}",
        "prose words here",
    ];
    has(t, "interface", "keyword.declaration.type.interface");
    has(t, "Character", "entity.name.type.interface");
    has(t, "search", FIELD);
    has(t, "query", PARAM);
    has(t, "nodes", FIELD);
    plain(t, "...");
    plain(t, "prose");
    plain(t, "words");
}

/// Variables declared one after another, each after the last one's type.
#[test]
fn variables() {
    let t = &[
        "query Q(",
        "  $a: Int",
        "  $b: [String!]! = [\"x\"]",
        "  $c: Boolean @x",
        "  $d: ID",
        ") { f(a: $a) }",
    ];
    for v in ["b", "c", "d"] {
        has(t, v, PARAM);
    }
    let a: Vec<_> = of(t)
        .into_iter()
        .filter(|(x, _)| x == "a")
        .map(|(_, s)| s)
        .collect();
    assert_eq!(a, [PARAM, PARAM, "variable.other"]);
}

/// A definition left unfinished ends where the next one starts.
#[test]
fn unfinished_definitions() {
    let t = &[
        "scalar Date",
        "type A implements B",
        "union U = X | Y",
        "directive @d on FIELD",
        "type Z { a: Int }",
    ];
    has(t, "Date", "entity.name.type.scalar");
    has(t, "A", "entity.name.type.object");
    has(t, "Y", TYPE);
    has(t, "FIELD", "constant.language");
    has(t, "Z", "entity.name.type.object");
    let types: Vec<_> = of(t)
        .into_iter()
        .filter(|(t, _)| t == "type")
        .map(|(_, s)| s)
        .collect();
    assert_eq!(types, ["keyword.declaration.type"; 2]);
}

#[test]
fn strings() {
    let t = &[
        "{ f(a: \"x\\n a\\u00e9 b\\u{1F600} c\\q d\\u12\") }",
        "{ f(a: \"\"\"a \\\"\"\" b\"\"\") }",
        "{ f(a: \"open) }",
    ];
    has(t, "\\n", "string.quoted.double constant.character.escape");
    has(
        t,
        "\\u00e9",
        "string.quoted.double constant.character.escape",
    );
    has(
        t,
        "\\u{1F600}",
        "string.quoted.double constant.character.escape",
    );
    has(t, "\\q", "string.quoted.double invalid.illegal.escape");
    has(t, "\\u", "string.quoted.double invalid.illegal.escape");
    has(
        t,
        "\\\"\"\"",
        "string.quoted.triple constant.character.escape",
    );
    let q: Vec<_> = of(&t[1..2])
        .into_iter()
        .filter(|(x, _)| x == "\"\"\"")
        .map(|(_, s)| s)
        .collect();
    assert_eq!(
        q,
        [
            "string.quoted.triple punctuation.definition.string.begin",
            "string.quoted.triple punctuation.definition.string.end"
        ]
    );
    has(t, "open) }", STR);
}

#[test]
fn comments_and_commas() {
    let t = &["# a \"comment\", { not code", "{ a, b } # after"];
    has(t, "#", "comment.line punctuation.definition.comment");
    has(t, " a \"comment\", { not code", "comment.line");
    has(t, ",", "punctuation.separator.sequence");
    has(t, " after", "comment.line");
}

/// A block string, a selection set, arguments over lines: each line from what the last left.
#[test]
fn across_lines() {
    let t = &[
        "type T {",
        "  \"\"\"",
        "  a { b }",
        "  \"\"\"",
        "  f(",
        "    x:",
        "      Int",
        "  ): String",
        "}",
        "query",
        "  Named",
        "  {",
        "    alias",
        "      : field",
        "  }",
    ];
    has(t, "  a { b }", "string.quoted.multiline");
    has(t, "f", FIELD_DEF);
    has(t, "x", PARAM);
    has(t, "Int", TYPE_BUILTIN);
    has(t, "String", TYPE_BUILTIN);
    has(t, "Named", "entity.name.query");
    has(t, "field", FIELD);
    let l = lines(&t.join("\n"));
    assert_eq!(l.last().unwrap().1, State::default());
}

/// An opener alone at a line's end, and a lone character that starts a token.
#[test]
fn openers_at_a_lines_end() {
    for s in [
        "\"",
        "\"\"\"",
        "\\",
        "#",
        "$",
        "@",
        ".",
        "..",
        "-",
        "1e",
        "1.",
        "\"\\",
        "\"\\u",
        "\"\\u{",
        "{ f(a: [",
        "query Q(",
        "type T implements",
        "directive @",
    ] {
        lines(&format!("{s}\n{s} x\n{s}"));
    }
}

/// A block lexes as its lines do one at a time, with every frame and mode past what a line keeps.
#[test]
fn a_block_lexes_as_its_lines() {
    let deep = "{ a(b: [[[{c: [[[{d: [[[{e: [[[1".to_owned();
    let text = [
        "type T @a(b: {c: [1]}) {",
        "  \"\"\"",
        "  doc",
        "  \"\"\" f(a: Int = 1): [[String!]]!",
        "}",
        deep.as_str(),
        "]]]}]]]}]]]}]]]) }",
        "query Q($a: Int = 1) { ... on X { y } ...F }",
        "directive @d repeatable on",
        "  | FIELD",
        "union U =",
        "  | A",
        "{ f(a: \"\"\"",
        "x",
        "\"\"\") }",
    ]
    .join("\n");
    let one: Vec<_> = lines(&text);
    let mut state = State::default();
    let mut spans = Vec::new();
    let mut i = 0;
    let ls: Vec<&str> = text.lines().collect();
    block(&mut state, &mut spans, &mut |c| {
        for (k, l) in ls.iter().enumerate() {
            let got = c.next(l.as_bytes()).to_vec();
            assert_eq!(got, one[k].0, "line {k}: {l:?}");
            i += 1;
        }
        None
    });
    assert_eq!(i, ls.len());
    assert_eq!(state, one.last().unwrap().1);
}

/// Long lines of each construct lex in linear time.
#[test]
#[cfg_attr(miri, ignore)]
fn long_lines_are_linear() {
    for unit in [
        "a ",
        "a: b(c: 1) ",
        "\"x\\n\" ",
        "\"\"\"",
        "\"\\",
        "... on A ",
        "...",
        "{",
        "(",
        "[",
        "@a(b: [1]) ",
        "# ",
        "-",
        "1e",
        "type A implements B & C ",
        "| X ",
        "\"\"\" \\\"\"\" ",
    ] {
        let short = unit.repeat(4_000);
        let long = unit.repeat(16_000);
        let (mut a, mut b) = (Vec::new(), Vec::new());
        let run = |s: &str, spans: &mut Vec<crate::Span>| {
            let mut state = State::default();
            spans.clear();
            line(s.as_bytes(), &mut state, &mut Out::new(spans));
        };
        crate::tests::assert_linear(unit, || run(&short, &mut a), || run(&long, &mut b));
    }
}
