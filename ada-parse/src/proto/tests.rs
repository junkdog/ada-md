//! Protocol Buffers' scanner's tests (X-199): its readings, each departure from bat's grammars
//! among them, the state across lines, a block against its lines, linear time on long lines.

use super::*;
use crate::Lang;
use crate::tests::marked;

/// Each line of `text` lexed alone from the state the one before left: its spans (checked in
/// order, on the line) and the state after it.
fn lines(text: &str, text_format: bool) -> Vec<(Vec<crate::Span>, State)> {
    let mut state = State::default();
    let mut out = Vec::new();
    for l in text.lines() {
        let mut spans = Vec::new();
        let lex = if text_format { line_text } else { line };
        lex(l.as_bytes(), &mut state, &mut Out::new(&mut spans));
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

/// The tokens' texts and scopes, `.proto` left off each scope.
fn of(lang: Lang, lines: &[&str]) -> Vec<(String, String)> {
    marked(lang, lines)
        .into_iter()
        .map(|(t, s)| (t.to_owned(), s.replace(".proto", "")))
        .collect()
}

#[track_caller]
fn has_in(lang: Lang, lines: &[&str], text: &str, scopes: &str) {
    let got = of(lang, lines);
    assert!(
        got.iter().any(|(t, s)| t == text && s == scopes),
        "{text:?} as {scopes:?} in {got:#?}"
    );
    assert!(
        got.iter().all(|(t, s)| t != text || s == scopes),
        "every {text:?} as {scopes:?} in {got:#?}"
    );
}

/// Every `text` in the schema's `lines` is of `scopes`, and there is one.
#[track_caller]
fn has(lines: &[&str], text: &str, scopes: &str) {
    has_in(Lang::Protobuf, lines, text, scopes);
}

/// [`has`] for the text format.
#[track_caller]
fn has_text(lines: &[&str], text: &str, scopes: &str) {
    has_in(Lang::TextProto, lines, text, scopes);
}

const FIELD: &str = "variable.other.member.declaration";
const KEY: &str = "variable.other.member";
const TYPE: &str = "entity.name.type";
const SCALAR: &str = "support.type";
const OPTION: &str = "variable.annotation";
const NAMESPACE: &str = "variable.namespace";
const VALUE: &str = "constant.other.enum";
const LANGUAGE: &str = "constant.language";
const MODIFIER: &str = "storage.modifier";
const INTEGER: &str = "constant.numeric.integer";
const FLOAT: &str = "constant.numeric.float";
const DQ: &str = "string.quoted.double";
const SQ: &str = "string.quoted.single";

#[test]
fn a_files_head() {
    let t = &[
        "edition = \"2023\";",
        "package foo.bar.v1;",
        "import public \"a.proto\";",
        "import option 'b.proto';",
    ];
    has(t, "edition", "keyword.other.syntax");
    has(t, "2023", DQ);
    let quotes: Vec<_> = of(Lang::Protobuf, &t[..1])
        .into_iter()
        .filter(|(t, _)| t == "\"")
        .map(|(_, s)| s)
        .collect();
    let mark = format!("{DQ} punctuation.definition.string");
    assert_eq!(quotes, [format!("{mark}.begin"), format!("{mark}.end")]);
    has(t, "foo.bar.v1", "entity.name.namespace.header");
    has(t, "public", MODIFIER);
    has(t, "option", MODIFIER);
    has(t, "b.proto", SQ);
}

/// A keyword is one only where a statement starts.
#[test]
fn keywords_by_place() {
    let t = &[
        "message M {",
        "  string message = 1;",
        "  optional int32 reserved = 2;",
        "  repeated M to = 3;",
        "  bool rpc = 4; enum = 5;",
        "}",
    ];
    has(t, "to", FIELD);
    has(t, "reserved", FIELD);
    has(t, "rpc", FIELD);
    let got = of(Lang::Protobuf, t);
    let message: Vec<_> = got.iter().filter(|(t, _)| t == "message").collect();
    assert_eq!(message[0].1, "storage.type.class.message");
    assert_eq!(message[1].1, FIELD);
}

/// A type's own name, its package's before it; a scalar's only whole.
#[test]
fn types() {
    let t = &[
        "message M {",
        "  .google.protobuf.Any a = 1;",
        "  stringValue b = 2;",
        "  map<string, foo.Outer.Inner> c = 3;",
        "  map d = 4;",
        "  export e = 5;",
        "  sfixed64 f = 6;",
        "}",
    ];
    has(t, "google", NAMESPACE);
    has(t, "protobuf", NAMESPACE);
    has(t, "Any", TYPE);
    has(t, "stringValue", TYPE);
    has(t, "string", SCALAR);
    has(t, "foo", NAMESPACE);
    has(t, "Outer", TYPE);
    has(t, "Inner", TYPE);
    has(t, "export", TYPE);
    has(t, "sfixed64", SCALAR);
    for f in ["a", "b", "c", "d", "e", "f"] {
        has(t, f, FIELD);
    }
}

/// A type's name broken at either side of a `.`, as Google Ads' schemas have it.
#[test]
fn types_over_lines() {
    let t = &[
        "message M {",
        "  google.ads.OuterEnum",
        "      .Inner name = 1;",
        "  google.ads.",
        "      Other",
        "      next = 2;",
        "}",
    ];
    has(t, "google", NAMESPACE);
    has(t, "ads", NAMESPACE);
    for ty in ["OuterEnum", "Inner", "Other"] {
        has(t, ty, TYPE);
    }
    has(t, "name", FIELD);
    has(t, "next", FIELD);
}

#[test]
fn definitions() {
    let t = &[
        "export message M {",
        "  local enum E { reserved 4, 5 to max; RED = 0; LOW = -1; ALL = 0xfF; }",
        "  oneof pick { string a = 1; group G = 2 { int32 b = 1; } }",
        "  optional group H = 3 [lazy = true] { int32 c = 1; }",
        "}",
        "extend foo.Bar { bool x = 1; }",
        "service S { rpc Get (stream M) returns (.foo.Bar) { option o = 1; } rpc Put(A)",
        "  returns (B); }",
    ];
    has(t, "export", MODIFIER);
    has(t, "local", MODIFIER);
    has(t, "reserved", MODIFIER);
    has(t, "to", "keyword.other.to");
    has(t, "max", LANGUAGE);
    for v in ["RED", "LOW", "ALL"] {
        has(t, v, VALUE);
    }
    has(t, "-1", INTEGER);
    has(t, "0xfF", "constant.numeric.integer.hexadecimal");
    has(t, "E", "entity.name.type.enum");
    has(t, "pick", "entity.name.union");
    has(t, "G", "entity.name.class");
    has(t, "H", "entity.name.class");
    has(t, "lazy", "support.function");
    has(t, "Bar", TYPE);
    has(t, "x", FIELD);
    has(t, "S", "entity.name.type.interface");
    has(t, "Get", "entity.name.function.rpc");
    has(t, "Put", "entity.name.function.rpc");
    has(t, "stream", MODIFIER);
    has(t, "returns", "keyword.other.returns");
    has(t, "o", OPTION);
}

/// A statement left without its `;` ends where the next one starts.
#[test]
fn unfinished_statements() {
    let t = &[
        "option a = \"open",
        "message M {",
        "  ...",
        "  int32 b = 1",
        "  optional int32 c = 2",
        "  enum E { RED = 0 BLUE = 1 }",
        "}",
    ];
    has(t, "M", "entity.name.class");
    has(t, "int32", SCALAR);
    has(t, "c", FIELD);
    has(t, "E", "entity.name.type.enum");
    has(t, "BLUE", VALUE);
}

/// `reserved`'s and `extensions`' lists, over lines, with names and options.
#[test]
fn ranges() {
    let t = &[
        "message M {",
        "  reserved foo,",
        "    bar;",
        "  reserved \"a\", 'b';",
        "  extensions 4 to 10, 100 to max [declaration = {",
        "    full_name: \".x.y\" type: \"int32\" repeated: true }, verification = DECLARATION];",
        "  int32 z = 1;",
        "}",
    ];
    has(t, "foo", KEY);
    has(t, "bar", KEY);
    has(t, "declaration", "support.function");
    has(t, "full_name", KEY);
    has(t, "repeated", KEY);
    has(t, "true", LANGUAGE);
    has(t, "verification", "support.function");
    has(t, "DECLARATION", VALUE);
    has(t, "z", FIELD);
}

/// An option's dotted name, an extension's in it, and its value, the text format in `{ … }`.
#[test]
fn options() {
    let t = &[
        "option features.(pb.cpp).string_type = VIEW;",
        "option (google.api.http) = { get: \"/v1\" additional_bindings { post: \"/v2\" body: \"*\" }",
        "  // a comment",
        "  list: [1, -2.5e3, True, RED], ang < k: -inf >; [foo.ext]: 1 [t.com/a.B] { q: 'x' } };",
        "option java_multiple_files = true;",
        "message M { int32 a = 1 [(x).y = \"s\", default = -inf]; }",
    ];
    has(t, "features", OPTION);
    has(t, "pb", NAMESPACE);
    has(t, "cpp", OPTION);
    has(t, "string_type", OPTION);
    has(t, "VIEW", VALUE);
    has(t, "google", NAMESPACE);
    has(t, "http", OPTION);
    for k in [
        "get",
        "additional_bindings",
        "post",
        "body",
        "list",
        "ang",
        "k",
        "ext",
        "q",
    ] {
        has(t, k, KEY);
    }
    has(t, " a comment", "comment.line");
    has(t, "-2.5e3", FLOAT);
    has(t, "True", LANGUAGE);
    has(t, "RED", VALUE);
    has(t, "-inf", LANGUAGE);
    has(t, "com", NAMESPACE);
    has(t, "B", TYPE);
    has(t, "java_multiple_files", OPTION);
    has(t, "default", "support.function");
}

#[test]
fn strings() {
    let t = &[
        r#"option a = "\n.\x41.\101.\u00e9.\U0001f600.\q.\"" 'it\'s' "open"#,
        "x",
    ];
    for e in [r"\n", r"\x41", r"\101", r"\u00e9", r"\U0001f600", r#"\""#] {
        has(t, e, &format!("{DQ} constant.character.escape"));
    }
    has(t, r"\q", &format!("{DQ} invalid.illegal.character"));
    has(t, r"\'", &format!("{SQ} constant.character.escape"));
    has(t, "open", DQ);
}

#[test]
fn comments() {
    let t = &[
        "/* a",
        " * b */ message M {} // c",
        "/**/ enum E {} /* * / */",
    ];
    has(t, " a", "comment.block");
    has(t, " * b ", "comment.block");
    has(t, " c", "comment.line");
    has(t, " * / ", "comment.block");
    has(t, "//", "comment.line punctuation.definition.comment");
    has(t, "*/", "comment.block punctuation.definition.comment");
    // `/**/`, one mark after the other
    has(t, "/**/", "comment.block punctuation.definition.comment");
    has(t, "E", "entity.name.type.enum");
}

/// `pattern` in a validation rule is a regex, in another option a string.
#[test]
fn patterns() {
    let t = &[
        "message M {",
        "  string a = 1 [(buf.validate.field).string.pattern = \"^[a-z]\\\\d+$\"];",
        "  string b = 2 [(validate.rules).string = {",
        "    min_len: 1, pattern: '(x|y)*' }, (o) = { pattern: \"p/*\" }];",
        "  option (google.api.resource) = { pattern: \"projects/{project}\" };",
        "}",
    ];
    has(t, "^", &format!("{DQ} keyword.control.anchor.regexp"));
    has(
        t,
        "\\\\d",
        &format!("{DQ} constant.other.character-class.escape.backslash.regexp"),
    );
    has(t, "|", &format!("{SQ} keyword.operator.or.regexp"));
    has(t, "p/*", DQ);
    has(t, "projects/{project}", DQ);
}

#[test]
fn the_text_format() {
    let t = &[
        "# proto-file: a.proto",
        "name: \"a\" 'b'",
        "  \"c\" next: 1",
        "message: RED value: true v: 1.5f w: 10f o: 0x1F p: .5 n: -3",
        "msg { option: 1; enum: 2, } ang: < w: 3 >",
        "list: [1, \"s\"] ms [{ d: 1 }, < e: 2 >] after: nan",
        "[foo.bar.ext]: 5 [ type.googleapis.com/foo.Bar ] { x: t }",
        "http://x",
    ];
    has_text(t, " proto-file: a.proto", "comment.line");
    for k in [
        "name", "next", "message", "value", "option", "enum", "ang", "w", "list", "ms", "d", "e",
        "after", "ext", "x",
    ] {
        has_text(&t[..7], k, KEY);
    }
    has_text(t, "RED", VALUE);
    has_text(t, "true", LANGUAGE);
    has_text(t, "1.5f", FLOAT);
    has_text(t, "10f", FLOAT);
    has_text(t, ".5", FLOAT);
    has_text(t, "-3", INTEGER);
    has_text(t, "nan", LANGUAGE);
    has_text(t, "t", LANGUAGE);
    has_text(t, "foo", NAMESPACE);
    has_text(t, "googleapis", NAMESPACE);
    has_text(t, "Bar", TYPE);
    assert!(
        of(Lang::TextProto, &t[7..])
            .iter()
            .all(|(_, s)| !s.starts_with("comment"))
    );
}

/// TensorFlow's `<<END`: its lines a string to the word at a line's start.
#[test]
fn here_documents() {
    let t = &[
        "op {",
        "  description: <<END",
        "a: 1 \"b",
        " END",
        "ENDING",
        "END",
        "  c: <<LONGWORD",
        "}",
    ];
    has_text(t, "a: 1 \"b", "string.unquoted.heredoc");
    has_text(t, " END", "string.unquoted.heredoc");
    has_text(t, "ENDING", "string.unquoted.heredoc");
    has_text(
        t,
        "END",
        "string.unquoted.heredoc punctuation.definition.string.end",
    );
    has_text(t, "c", KEY);
    has_text(t, "LONGWORD", VALUE);
}

/// An opener alone, at a line's end.
#[test]
fn openers_at_a_lines_end() {
    for t in [
        "\"",
        "'",
        "\"\\",
        "'\\x",
        "\"\\u",
        "\"\\U",
        "/",
        "/*",
        "/* *",
        "//",
        "#",
        "[",
        "[a",
        "[a/",
        "[.",
        "<",
        "(",
        "{",
        "-",
        "-.",
        "-a",
        ".",
        "0x",
        "0",
        "1.",
        "1e",
        "1e-",
        "option",
        "option (",
        "option (validate",
        "option (validate.x).pattern =",
        "export",
        "map",
        "rpc",
        "a:",
        "a: [",
        "é",
        "`",
        "a: \"é",
        "a: \"\\é",
        "a: <<",
        "a: <<END",
        "a: <<é",
    ] {
        for text in [false, true] {
            lines(&format!("{t}\nx = 1;\n{t}\n{t}\nmessage M {{ {t}"), text);
        }
    }
}

/// Every frame kind past the levels the state keeps, then closed; each field's values at a
/// line's end. A block lexes as its lines do one at a time.
#[test]
fn a_block_lexes_as_its_lines() {
    let mut text = String::from(
        "syntax\n=\n\"proto3\"\n;\npackage\na;\nimport\n\"b\";\nmessage\nM\n{\nreserved\n1\nto\nmax;\n\
         enum\nE\n{\nA\n=\n1\n[\nx\n=\n2\n]\n;\n}\noneof\no\n{\na.b\nc\n=\n1;\n}\n}\nservice\nS\n{\nrpc\n\
         R\n(\nstream\nA\n)\nreturns\n(\nB\n)\n{\noption\n(validate.a).b\n=\n{\npattern\n:\n\"a+\" }\n;\n}\n}\n/*\n*\n*/\n",
    );
    let open = [
        "message M {",
        "a = {",
        "a <",
        "a: [",
        "b = 1 [",
        "rpc R (",
        "option (",
        "map<",
        "x = {",
        "service S {",
        "enum E {",
        "group G = 1 {",
        "rpc X(A) returns (B) {",
        "extend A {",
        "/*",
        "*/",
    ];
    for i in 0..90 {
        text.push_str(open[i * 7 % open.len()]);
        text.push_str("\nk: v, \"a\\n\" 1.5 -inf\n");
    }
    for _ in 0..40 {
        text.push_str("}\n)\nT\n]\nV >\n; } }\n");
    }
    text.push_str("option (a.validate.b) = { pattern: \n\"^a\"\n pattern: }\nx: <<ENDING\na\n");
    for text_format in [false, true] {
        let one = lines(&text, text_format);
        let mut state = State::default();
        let mut all = Vec::new();
        let mut v = Vec::new();
        let run = if text_format { block_text } else { block };
        run(&mut state, &mut v, &mut |c| {
            for l in text.lines() {
                all.push(c.next(l.as_bytes()).to_vec());
            }
            None
        });
        assert_eq!(all, one.iter().map(|(s, _)| s.clone()).collect::<Vec<_>>());
        assert_eq!(state, one.last().unwrap().1);
        assert!(
            one.iter().any(|(_, s)| s.levels[7] & 0xf0 != 0),
            "the levels full"
        );
        if !text_format {
            for want in W_START..=W_NONE {
                assert!(
                    one.iter().any(|(_, s)| s.arg & 0xf == u16::from(want)),
                    "a line ends wanting {want}"
                );
            }
            assert!(
                one.iter()
                    .any(|(_, s)| s.arg >> 7 & 3 == u16::from(M_COMMENT)),
                "an open comment"
            );
            for rule in [R_RULES, R_PATTERN] {
                assert!(
                    one.iter().any(|(_, s)| s.arg >> 9 == u16::from(rule)),
                    "rule {rule}"
                );
            }
        } else {
            assert_eq!(&state.levels[8..], b"ENDING", "the here-document's word");
        }
    }
}

/// Each construct repeated on one long line lexes in linear time (the guide's mistake 17).
#[test]
#[cfg_attr(miri, ignore)]
fn long_lines_are_linear() {
    for unit in [
        "a.b.",
        "A.b ",
        "a a = 1;",
        "{",
        "}",
        "({[<",
        "[",
        "]",
        ")",
        "<",
        ">",
        "; {",
        "export ",
        "export \t",
        "map ",
        "map\t",
        "/* ",
        "/**/",
        "/* *",
        "*",
        "\"\\\"",
        "\"a\" ",
        "'",
        "[a.b/",
        "[a/]",
        "option (validate.",
        "option (validate.a).pattern = \"(\" ",
        "a: \"[\\\\",
        "1.",
        "1e-",
        "-",
        "-a",
        "0x",
        "reserved a, ",
        "message ",
        "message M {",
        "rpc R (A) ",
        "é",
        "a:",
        "a: [",
        "option a = { b < c: [",
        "a: <<",
        "a: <<A ",
    ] {
        let (short, long) = (unit.repeat(2000), unit.repeat(8000));
        for text in [false, true] {
            crate::tests::assert_linear(
                unit,
                || drop(lines(&short, text)),
                || drop(lines(&long, text)),
            );
        }
    }
}
