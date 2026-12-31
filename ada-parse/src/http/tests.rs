//! The HTTP scanner's tests (X-200): what each line of a message reads as, where a body starts and
//! ends and whose it is, the clients' dialect, the state across lines, a block against its lines,
//! linear time on long lines.

use super::*;
use crate::tests::marked;

/// The tokens of `lines`, each its text and its last scope without this language's suffix.
fn tokens<'a>(lines: &[&'a str]) -> Vec<(&'a str, String)> {
    marked(Lang::Http, lines)
        .into_iter()
        .map(|(t, s)| {
            let last = s.rsplit(' ').next().unwrap_or("");
            let last = last.strip_suffix(".http-request-response").unwrap_or(last);
            (t, last.to_owned())
        })
        .collect()
}

/// Every `text` in `lines` has `scope` as its last, and there is one.
#[track_caller]
fn has(lines: &[&str], text: &str, scope: &str) {
    let got = tokens(lines);
    assert!(
        got.iter().any(|(t, s)| *t == text && s == scope),
        "{text:?} as {scope:?} in {got:#?}"
    );
    assert!(
        got.iter().all(|(t, s)| *t != text || s == scope),
        "every {text:?} as {scope:?} in {got:#?}"
    );
}

/// No token of `lines` is `text`.
#[track_caller]
fn plain(lines: &[&str], text: &str) {
    let got = tokens(lines);
    assert!(got.iter().all(|(t, _)| *t != text), "{text:?} in {got:#?}");
}

const M: &str = "keyword.operator.word";
const V: &str = "constant.language.protocol-version";
const H: &str = "keyword.other.http-header.key";
const T: &str = "string.unquoted.http-header.value";
const SLASH_S: &str = "punctuation.separator.path.directory";
const PLACE: &str = "constant.other.placeholder";
const VAR: &str = "constant.other.placeholder.variable";
const KEY_S: &str = "variable.parameter";
const VALUE_S: &str = "string.unquoted.value";
const JSON_KEY: &str = "string.quoted.double.json";
const CONST_TS: &str = "storage.type.ts";

#[test]
fn request_lines() {
    has(&["GET /a/b HTTP/1.1"], "GET", M);
    has(&["GET /a/b HTTP/1.1"], "HTTP/1.1", V);
    has(&["GET /a/b HTTP/1.1"], "/", SLASH_S);
    // without a version, with blanks in it, by another method, indented, behind a byte order mark
    has(&["GET https://x.y/a?b=c d&e=f"], "c d", VALUE_S);
    has(&["PROPFIND /a HTTP/1.1"], "PROPFIND", M);
    has(&["LIST {{host}}/a"], "LIST", M);
    has(&["DUBBO dubbo://localhost:1"], "DUBBO", M);
    has(&["GET localhost:9999"], "GET", M);
    has(&["RSOCKET localhost:7000/a"], "RSOCKET", M);
    has(&["  GET /a"], "GET", M);
    has(&["\u{feff}GET /a"], "GET", M);
    has(&["POST"], "POST", M);
    has(&["Get https://x.y"], "Get", M);
    has(&["get {{host}}/a"], "get", M);
    plain(&["get a life"], "get");
    plain(&["NOTE this is prose"], "NOTE");
    // a URL alone, a path alone
    has(&["https://x.y/a?b=c"], "b", KEY_S);
    has(&["/a/b?b=c HTTP/1.1"], "HTTP/1.1", V);
    has(&["{{host}}/a"], "{{host}}", VAR);
}

#[test]
fn targets() {
    let l = ["GET {{host}}/{id}/<name>/:kind?a=%2Fb&c={{d}}&e={f}#g HTTP/2"];
    has(&l, "{{host}}", VAR);
    has(&l, "{{d}}", VAR);
    has(&l, "{id}", PLACE);
    has(&l, "<name>", PLACE);
    has(&l, ":kind", PLACE);
    has(&l, "{f}", PLACE);
    has(&l, "%", "punctuation.definition.escape.html");
    has(&l, "2F", "constant.character.escape.url.html");
    has(&l, "b", VALUE_S);
    has(&l, "HTTP/2", V);
    plain(&l, "#g");
    // a port is none, nor what holds a quote
    plain(&["GET http://localhost:8080/a"], ":8080");
    plain(&["GET /a{\"b\"}"], "{\"b\"}");
}

#[test]
fn a_target_over_lines() {
    let l = [
        "GET https://x.y",
        "    /api",
        "    ?a=1",
        "    &b=2",
        "    c=3&",
        "    d=4 HTTP/1.1",
        "Accept: */*",
    ];
    for k in ["a", "b", "c", "d"] {
        has(&l, k, KEY_S);
    }
    has(&l, "4", VALUE_S);
    has(&l, "HTTP/1.1", V);
    has(&l, "Accept", H);
    has(&["GET /a", "&b=c"], "b", KEY_S);
}

#[test]
fn statuses() {
    for (l, code, scope) in [
        ("HTTP/1.1 200 OK", "200", "markup.info.log"),
        ("HTTP/1.1 304 Not Modified", "304", "markup.info.log"),
        ("HTTP/2 404 Not Found", "404", "markup.warning.log"),
        ("HTTP/3 503", "503", "markup.error.log"),
        ("201 Created", "201", "markup.info.log"),
    ] {
        has(&[l], code, scope);
        has(&[l, "Vary: a"], "Vary", H);
    }
    has(&["HTTP/1.1 404 Not Found"], "Not Found", "string.unquoted");
    plain(&["2001 Created"], "2001");
    plain(&["200 things"], "200");
}

#[test]
fn headers() {
    let l = ["Set-Cookie: a=b; Max-Age=12; d=\"x;y=z\", e"];
    has(&l, "Set-Cookie", H);
    has(&l, "Max-Age", KEY_S);
    has(&l, "12", "constant.numeric.value");
    has(&l, "\"x;y=z\"", T);
    has(&l, ",", "punctuation.separator.mapping.key-value");
    has(&["Content-Length: 12"], "12", "constant.numeric.value");
    // a date's comma, and base64's padding
    has(&["Date: Wed, 21 Oct 2015"], "Wed, 21 Oct 2015", T);
    has(&["Authorization: Basic dXNlcg=="], "Basic dXNlcg==", T);
    has(&["Authorization: Basic dXNlcg="], "Basic dXNlcg=", T);
    has(&["Authorization: Bearer {{t}}"], "{{t}}", VAR);
    has(&["Authorization: Bearer <token>"], "<token>", PLACE);
    has(&["{{name}}: value"], "{{name}}", VAR);
    has(&["{{name}}: value"], "value", T);
    has(&[":status: 200"], ":status", H);
    has(&[":method = GET"], ":method", H);
    // a link is no placeholder
    has(&["Link: <https://x.y/>; rel=a"], "<https://x.y/>", T);
    // a value over lines
    has(&["A: b", "  c"], "c", T);
    has(&["GET /a", "  B: c"], "B", H);
}

#[test]
fn bodies_by_their_type() {
    for (ty, body, text, scope) in [
        ("application/json", "{\"a\": 1}", "a", JSON_KEY),
        ("application/problem+json; x=y", "{\"a\": 1}", "a", JSON_KEY),
        ("\"application/json\"", "{\"a\": 1}", "a", JSON_KEY),
        (
            "text/xml",
            "<html/>",
            "html",
            "entity.name.tag.localname.xml",
        ),
        (
            "text/html",
            "<b>a</b>",
            "b",
            "entity.name.tag.inline.any.html",
        ),
        ("text/javascript", "const a", "const", CONST_TS),
        (
            "text/css",
            "a { color: red }",
            "color",
            "support.type.property-name.css",
        ),
        ("application/x-www-form-urlencoded", "a b=c", "a b", KEY_S),
        ("application/http", "GET /a HTTP/1.1", "GET", M),
        // the first line tells
        ("{{type}}", "{\"a\": 1}", "a", JSON_KEY),
    ] {
        let t = format!("Content-Type: {ty}");
        has(&["POST /", &t, "", body], text, scope);
        let t = t.to_lowercase();
        has(&["POST /", &t, "", body], text, scope);
    }
    plain(
        &["POST /", "Content-Type: text/plain", "", "{\"a\": 1}"],
        "a",
    );
    plain(&["POST /", "Content-Type: text/markdown", "", "# a"], "#");
}

#[test]
fn bodies_by_their_first_line() {
    has(&["HTTP/1.1 200 OK", "", "", "{", "\"a\": 1"], "a", JSON_KEY);
    has(
        &["HTTP/1.1 200 OK", "", "[1, 2]"],
        "1",
        "constant.numeric.integer.decimal.json",
    );
    has(
        &["GET /", "", "<!doctype html>"],
        "doctype",
        "keyword.declaration.doctype.html",
    );
    has(
        &["GET /", "", "<a:b/>"],
        "b",
        "entity.name.tag.localname.xml",
    );
    has(&["GET /", "", "a=b&c=d"], "c", KEY_S);
    // no blank line before it
    has(&["POST /a", "{\"a\": 1}"], "a", JSON_KEY);
    has(&["POST /a", "B: c", "{", "  \"a\": 1", "}"], "a", JSON_KEY);
    has(
        &[
            "POST /a",
            "Content-Type: application/x-www-form-urlencoded",
            "",
            "{\"a\": 1}",
        ],
        "a",
        JSON_KEY,
    );
    // no message at all
    has(&["{\"a\": 1}"], "a", JSON_KEY);
    // what documentation writes for a body
    plain(&["GET /", "", "[content here]"], "[");
    plain(&["GET /", "", "{body}"], "{");
    plain(&["GET /", "", "a line = of text"], "a");
    // another group of headers
    has(&["GET /", "", "Accept-Encoding: b"], "Accept-Encoding", H);
}

#[test]
fn a_message_after_a_body() {
    let body = ["POST / HTTP/1.1", "", "{", "}"];
    let after = |l: &'static str| [&body[..], &[l, "X-A: b"]].concat();
    has(&after("HTTP/1.1 200 OK"), "X-A", H);
    has(&after("GET /a"), "GET", M);
    has(&after("GET https://x.y"), "X-A", H);
    has(&after("PURGE /a HTTP/1.1"), "PURGE", M);
    has(&after("GRPC localhost:9000/a.B/c"), "GRPC", M);
    has(&after("###"), "X-A", H);
    // a body's own text in capitals
    let text = ["HTTP/1.1 200 OK", "", "Some text", "GET a life", "X-A: b"];
    plain(&text, "GET");
    plain(&text, "X-A");
}

#[test]
fn multiparts() {
    let l = [
        "POST / HTTP/1.1",
        "Content-Type: multipart/form-data; boundary=b",
        "",
        "--b",
        "Content-Disposition: form-data; name=\"a\"",
        "Content-Type: application/json",
        "",
        "{\"k\": 1}",
        "--b",
        "Content-Disposition: form-data; name=\"c\"",
        "",
        "< ./file.png",
        "--b",
        "Content-Type: application/http",
        "",
        "PATCH /x HTTP/1.1",
        "",
        "--b--",
        "HTTP/1.1 200 OK",
    ];
    has(&l, "--b", "punctuation.separator.mapping");
    has(&l, "--b--", "punctuation.separator.mapping");
    has(&l, "Content-Disposition", H);
    has(&l, "k", JSON_KEY);
    has(&l, "./file.png", "string.unquoted.path");
    has(&l, "PATCH", M);
    has(&l, "200", "markup.info.log");
    // not documentation's command, nor a rule
    plain(&["curl -X POST \\", "--data 'a'"], "--data 'a'");
    plain(&["GET /a", "", "---"], "---");
    // without one, a line of the body's
    has(
        &["POST /", "Content-Type: text/html", "", "<!-- a", "--b"],
        "--b",
        "comment.block.html",
    );
}

#[test]
fn the_clients_dialect() {
    let l = [
        "### Log in",
        "# @name login",
        "// @no-redirect",
        "# a comment",
        "@host = https://x.y/{{path}}",
        "import ./a.http",
        "run #login",
        "POST {{host}} HTTP/1.1",
        "# between headers",
        "Content-Type: application/json",
        "",
        "< ./body.json",
        "",
        ">>! ./out.json",
        "<> 2024.200.json",
        "> ./handler.js",
        "###",
        "GET /a",
    ];
    has(&l, "###", "punctuation.definition.comment");
    has(&l, "Log in", "entity.name.section");
    has(&l, "login", "entity.name.label");
    has(&l, "@no-redirect", "keyword.other.directive");
    has(&l, " a comment", "comment.line");
    has(&l, " between headers", "comment.line");
    has(&l, "host", "entity.name.variable");
    has(&l, "{{path}}", VAR);
    has(&l, "import", "keyword.control.import");
    has(&l, "#login", "string.unquoted.path");
    has(&l, "./body.json", "string.unquoted.path");
    has(&l, ">>!", "keyword.operator.redirection");
    has(&l, "<>", "keyword.operator.redirection");
    has(&l, "./handler.js", "string.unquoted.path");
    has(&l, "GET", M);
    has(
        &["GET /", "", "<@latin1 ./a.txt"],
        "<@latin1",
        "keyword.operator.redirection",
    );
}

/// A title has a letter or a digit in it; a rule is a comment.
#[test]
fn titles() {
    has(&["### ══ ──"], "══ ──", "comment.line");
    has(&["### ------"], "------", "comment.line");
    has(&["### 로그인"], "로그인", "entity.name.section");
}

/// A `{{name}}` in a body's string, for a value, for a key, in XML; the body's own around it.
#[test]
fn variables_in_bodies() {
    let l = [
        "POST /",
        "",
        "{",
        "  \"a\": {{b}}, \"{{c}}\": \"x{{ d.$.e }}y\",",
        "  \"f\": true",
        "}",
    ];
    for v in ["{{b}}", "{{c}}", "{{ d.$.e }}"] {
        has(&l, v, VAR);
    }
    has(&l, "a", JSON_KEY);
    has(&l, "x", JSON_KEY);
    has(&l, "y", JSON_KEY);
    has(&l, "true", "constant.language.json");
    let xml = [
        "POST /",
        "",
        "<?xml version=\"1.0\"?>",
        "<a b=\"{{c}}\">{{d}}</a>",
    ];
    has(&xml, "{{c}}", VAR);
    has(&xml, "{{d}}", VAR);
    has(&xml, "a", "entity.name.tag.localname.xml");
    has(&["POST /", "", "a={{b}}&c=d"], "{{b}}", VAR);
    has(&["POST /", "", "Hi {{b}}"], "{{b}}", VAR);
    // not closed, or empty braces
    plain(&["POST /", "", "Hi {{b"], "{{b");
}

#[test]
fn scripts() {
    let l = [
        "< {% const a = 1 %}",
        "GET /a",
        "",
        "> {%",
        "  const s: string = `x",
        "  ${b}`;",
        "%}",
        "",
        "HTTP/1.1 200 OK",
        "",
        "{\"k\": 1}",
    ];
    has(&l, "const", CONST_TS);
    has(&l, "string", "support.type.primitive.ts");
    has(&l, "{%", "punctuation.section.embedded.begin");
    has(&l, "%}", "punctuation.section.embedded.end");
    has(&l, "GET", M);
    has(&l, "200", "markup.info.log");
    has(&l, "k", JSON_KEY);
    // one a string holds ends it, as IntelliJ cuts it
    has(
        &["> {% a = '%}", "HTTP/1.1 200 OK"],
        "200",
        "markup.info.log",
    );
}

#[test]
fn graphql() {
    let l = [
        "GRAPHQL https://x.y",
        "",
        "query A {",
        "  b",
        "}",
        "",
        "{\"k\": 1}",
    ];
    has(&l, "GRAPHQL", M);
    has(&l, "k", JSON_KEY);
    // the query on GraphQL's scanner (X-209)
    has(&l, "query", "keyword.declaration.query.graphql");
    has(&l, "A", "entity.name.query.graphql");
    has(&l, "b", "entity.name.field.graphql");
    let l = [
        "POST /",
        "Content-Type: application/json",
        "X-REQUEST-TYPE: GraphQL",
        "",
        "query {",
        "}",
        "",
        "{\"k\": 1}",
    ];
    has(&l, "k", JSON_KEY);
    has(&l, "query", "keyword.declaration.query.graphql");
}

#[test]
fn web_sockets() {
    let l = [
        "WEBSOCKET ws://x.y",
        "",
        "===",
        "{\"k\": 1}",
        "=== wait",
        "{\"k\": 2}",
    ];
    has(&l, "===", "punctuation.separator.mapping");
    has(&l, "k", JSON_KEY);
}

/// A text with every place a message stands in, each guest's state carried over lines, and more
/// levels open than a script's state keeps.
fn corners() -> String {
    let deep = "[(".repeat(20);
    let close = ")]".repeat(20);
    format!(
        "### a\n# @name b\n@c = {{{{d}}}}\nGET /\n  ?a=1\nB: c\n  d\n\n{{\n  \"a\": {{{{b}}}},\n  \
         \"c\": 1 /* x\n  */\n}}\n\nHTTP/1.1 200 OK\nContent-Type: text/xml\n\n<a b='\n' c=\"\
         {{{{d}}}}\"><!--\n--x\n--></a>\n\nGET /\nContent-Type: text/html\n\n<!doctype html>\n\
         <style>a {{ b: 'c\\\n  d' }}\n</style><script>\nlet a = `{deep}\n${{{deep}\n1{close}}}`;\n\
         </script>\n<p a='\n'>\n\n###\n< {{%\nlet a = `\n${{{deep}\n1{close}}}`;\n%}}\nPOST /\n\n\
         > {{%\nlet b = {deep}\n1{close};\n/* c\n*/ %}}\n>> d\n\nPOST /\nContent-Type: \
         multipart/mixed; boundary=b\n\nx\n--b\nContent-Type: text/css\n\na {{\n  b: c;\n}}\n--b\n\
         Content-Type: text/javascript\n\nlet a = {{\n  b: 1 }}\n--b\n\na=b&c=%2F\n--b\n\nplain \
         {{{{x}}}}\n--b--\n\nGRAPHQL /\n\nquery {{\n\n  a\n}}\n\n{{ \"a\": 1 }}\n===\n[\n  \"x\"]\n"
    )
}

/// A block lexes as its lines do one at a time, and leaves their state.
#[test]
fn a_block_lexes_as_its_lines() {
    let text = corners();
    let (mut state, mut spans, mut one) = (State::default(), Vec::new(), Vec::new());
    let mut places = [false; 14];
    for l in text.lines() {
        crate::lex(Lang::Http, l, &mut state, &mut spans);
        one.push(spans.clone());
        places[usize::from(state.withs[OWN] & 15)] = true;
    }
    assert_eq!(places, [true; 14], "every place a line can end in");
    let (mut st, mut v, mut all) = (State::default(), Vec::new(), Vec::new());
    block(&mut st, &mut v, &mut |c| {
        for l in text.lines() {
            all.push(c.next(l.as_bytes()).to_vec());
        }
        None
    });
    for ((l, a), b) in text.lines().zip(&all).zip(&one) {
        assert_eq!(a, b, "{l:?}");
    }
    assert_eq!(st, state);
}

/// The runs of a block's lines, however many are asked for at a time, are the spans', and leave
/// their state.
#[test]
fn runs_are_the_spans() {
    let text = corners();
    let (mut state, mut spans, mut want) = (State::default(), Vec::new(), Vec::new());
    for l in text.split('\n') {
        crate::lex(Lang::Http, l, &mut state, &mut spans);
        let mut joined: Vec<(u32, u32, u16)> = Vec::new();
        for s in &spans {
            match joined.last_mut() {
                Some(j) if j.1 == s.start && j.2 == s.kind => j.1 = s.end,
                _ => joined.push((s.start, s.end, s.kind)),
            }
        }
        want.push(joined);
    }
    for max in [1, 2, 3, 7, usize::MAX] {
        for crlf in [false, true] {
            let text = if crlf {
                text.replace('\n', "\r\n")
            } else {
                text.clone()
            };
            let names = std::rc::Rc::default();
            let mut rules = crate::tests::Rec::new(Lang::Http, std::rc::Rc::clone(&names));
            let (mut st, mut got) = (State::default(), Vec::new());
            let mut at = Some(0);
            let mut none = false;
            while let Some(p) = at {
                // no lines asked for before each `max`: nothing read, the state as it was
                none = !none;
                let (mut runs, mut ends, mut buf) = (Vec::new(), vec![0u32], String::new());
                at = crate::lex_lines_runs(
                    Lang::Http,
                    &text[p..],
                    if none { 0 } else { max },
                    &mut st,
                    (&mut spans, &mut buf),
                    None,
                    &mut rules,
                    &mut runs,
                    &mut ends,
                )
                .map(|q| p + q);
                for w in ends.windows(2) {
                    let mut from = 0;
                    let mut line = Vec::new();
                    for r in &runs[w[0] as usize..w[1] as usize] {
                        if r.rule.0 != crate::Rule::NONE {
                            line.push((from, r.end, names.borrow()[usize::from(r.rule.0)].1));
                        }
                        from = r.end;
                    }
                    got.push(line);
                }
            }
            for ((l, a), b) in text.split('\n').zip(&got).zip(&want) {
                assert_eq!(a, b, "{l:?}, {max} at a time");
            }
            assert_eq!(got.len(), want.len());
            assert_eq!(st, state, "{max} at a time");
        }
    }
}

/// Each construct repeated on one long line lexes in linear time, at each place a line stands.
#[test]
#[cfg_attr(miri, ignore)]
fn long_lines_are_linear() {
    let heads: [&[&str]; 7] = [
        &[],
        &["GET /a"],
        &["A: b"],
        &["GET /", "", "x"],
        &["GET /", "", "{"],
        &["GET /", "", "a=b"],
        &["> {%"],
    ];
    for unit in [
        "a", "/", "/:a", "%", "%2F", "?", "&", "=", "a=b&", "{", "{{", "{{a", "{{a}", "{{a}}",
        "{a", "{a}", "<", "<a", "<a>", "<a ", "\"", "\"\\", "\\", ";", ",", "a=1;", "a=\"b\",",
        " ", " a", "GET ", "HTTP/", "#", "//", "@a", "@a = ", "--", "-", ">", "> ", "< ", "{%",
        "%}", ":", "a: ", "[", "1", "\u{e9}",
    ] {
        for before in ["", "GET /", "A: ", "@a = ", "# @name ", "/?", "  "] {
            for head in &heads {
                let run = |n: usize| {
                    let mut l = before.to_owned();
                    l.push_str(&unit.repeat(n / unit.len()));
                    l
                };
                let (short, long) = (run(4_000), run(16_000));
                let lex = |l: &str| {
                    let (mut st, mut spans) = (State::default(), Vec::new());
                    for h in *head {
                        crate::lex(Lang::Http, h, &mut st, &mut spans);
                    }
                    crate::lex(Lang::Http, l, &mut st, &mut spans);
                };
                crate::tests::assert_linear(
                    &format!("{unit:?} after {before:?}"),
                    || lex(&short),
                    || lex(&long),
                );
            }
        }
    }
}
