//! HTTP messages, and the `.http` files of IntelliJ's HTTP client and VS Code's REST Client, by a
//! scanner of ada's own (X-200), from a floor probe (the same file built with `ADA_PARSE_X200_SOL`).
//!
//! **A line is the unit.** What a line is comes from where the message stands ([`Scan::at`]) and
//! the line's first byte ([`what`]): a request's line, a status line, a header, a blank one, a
//! body's. A request needs no version, a method is any word in capitals that a target comes
//! after, a message may be its headers alone or its URL alone, and a body may start without a
//! blank line before it, as documentation writes them all. A new request or a status line ends
//! the body before it: a fence often holds a request and its response.
//!
//! **Bodies** are JSON's, XML's, HTML's, JavaScript's, CSS's, a form's or a multipart's by their
//! `Content-Type`, or by their first line where no header says ([`sniff`]); any other is plain. A
//! multipart's parts are headers and a body again. JSON's and XML's lines go to their scanners as
//! blocks of their own ([`block_runs`]); the others' a line at a time, so that a block and its lines
//! agree on what of their state is kept.
//!
//! **The clients' dialect:** `###` between requests, comments and their directives (`# @name`),
//! `@name = value`, `{{name}}` anywhere, a body's lines among them ([`Scan::islands`]), requests
//! over lines, files read and written (`< file`, `>> file`, `<> file`), `import` and `run`, and
//! the scripts before and after a request (`< {% … %}`, `> {% … %}`), on TypeScript's scanner, which
//! reads JavaScript the same. They end at the first `%}`, as IntelliJ's do.
//!
//! **Kinds.** This scan's leaves from 0, each other language's from a base of its own ([`GUESTS`]).
//!
//! **State.** Where the message stands, its body's type and two flags in `withs`' last two bytes,
//! which no body's scanner leaves set in practice; one that does (a script nested 27 levels deep at a
//! line's end) starts afresh on the next line. The body's scanner's state is the rest.

use crate::emit::{Guest, Rules, Run, Runs, Side, Sink, Spans};
use crate::prim::find_in;
use crate::{Lang, Out, Span, State};

#[cfg(test)]
mod tests;

/// The floor probe (X-200's `sol`): lines, names, separators and bodies; no parameter, escape,
/// placeholder or variable read.
const SOL: bool = option_env!("ADA_PARSE_X200_SOL").is_some();

// ---- the kinds ----

macro_rules! leaves {
    ($($name:ident = $scopes:literal,)*) => {
        crate::strs! {
            /// The leaves: a token's scopes under `text.http-request-response`.
            static LEAVES = [$($scopes),*]
        }
        leaves!(@ids 0; $($name)*);
    };
    (@ids $n:expr; $name:ident $($rest:ident)*) => {
        const $name: u16 = $n;
        leaves!(@ids $n + 1; $($rest)*);
    };
    (@ids $n:expr;) => {};
}

leaves! {
    METHOD = "keyword.operator.word.http-request-response",
    VERSION = "constant.language.protocol-version.http-request-response",
    SLASH = "punctuation.separator.path.directory.http-request-response",
    QUERY = "punctuation.separator.sequence.querystring.http-request-response",
    KEY = "variable.parameter.http-request-response",
    AND = "keyword.operator.querystring.and.http-request-response",
    EQUALS = "keyword.operator.querystring.equals.http-request-response",
    VALUE = "string.unquoted.value.http-request-response",
    ESCAPE = "constant.character.escape.url.html",
    ESCAPE_MARK = "constant.character.escape.url.html punctuation.definition.escape.html",
    // a status, its class after its number's scope, so that a theme's log levels color it
    S_NUMBER = "constant.numeric.value.http-request-response",
    S_INFO = "constant.numeric.value.http-request-response markup.info.log",
    S_WARNING = "constant.numeric.value.http-request-response markup.warning.log",
    S_ERROR = "constant.numeric.value.http-request-response markup.error.log",
    REASON = "string.unquoted.http-request-response",
    HEADER = "keyword.other.http-header.key.http-request-response",
    COLON = "punctuation.separator.key-value.http-request-response",
    TEXT = "string.unquoted.http-header.value.http-request-response",
    COMMA = "string.unquoted.http-header.value.http-request-response punctuation.separator.mapping.key-value.http-request-response",
    PARAM = "string.unquoted.http-header.value.http-request-response variable.parameter.http-request-response",
    ASSIGN = "string.unquoted.http-header.value.http-request-response keyword.operator.assignment.http-request-response",
    NUMBER = "constant.numeric.value.http-request-response",
    BOUNDARY = "punctuation.separator.mapping.http-request-response",
    // `{id}`, `<id>`, `:id` in documentation; `{{name}}` in the clients' files
    PLACEHOLDER = "constant.other.placeholder.http-request-response",
    VARIABLE = "constant.other.placeholder.variable.http-request-response",
    COMMENT = "comment.line.http-request-response",
    COMMENT_MARK = "comment.line.http-request-response punctuation.definition.comment.http-request-response",
    // what `###` names, a request's title
    TITLE = "comment.line.http-request-response entity.name.section.http-request-response",
    DIRECTIVE = "comment.line.http-request-response keyword.other.directive.http-request-response",
    // what `# @name` names
    NAMED = "comment.line.http-request-response entity.name.label.http-request-response",
    VAR_MARK = "punctuation.definition.variable.http-request-response",
    VAR_NAME = "entity.name.variable.http-request-response",
    VAR_ASSIGN = "keyword.operator.assignment.http-request-response",
    VAR_VALUE = "string.unquoted.http-request-response",
    REDIRECT = "keyword.operator.redirection.http-request-response",
    PATH = "string.unquoted.path.http-request-response",
    IMPORT = "keyword.control.import.http-request-response",
    SCRIPT_BEGIN = "punctuation.section.embedded.begin.http-request-response",
    SCRIPT_END = "punctuation.section.embedded.end.http-request-response",
}

/// The other languages' first kinds here; each one's lie below the next one's, but TypeScript's bit
/// at `0x8000`, under XML's.
const JSON: u16 = 0x80;
const GRAPHQL: u16 = 0x0c00;
const TS: u16 = 0x1000;
const HTML: u16 = 0x2000;
const CSS: u16 = 0x5000;
const XML: u16 = 0xa000;
/// Each language's first kind, the last first, so that a kind's is the first at or below it.
const GUESTS: [(u16, Lang); 7] = [
    (XML, Lang::Xml),
    (0x9000, Lang::TypeScript),
    (CSS, Lang::Css),
    (HTML, Lang::Html),
    (TS, Lang::TypeScript),
    (GRAPHQL, Lang::GraphQL),
    (JSON, Lang::Json),
];
const _: () = assert!(
    LEAVES.len() <= JSON as usize
        && crate::json::KINDS.len() <= (GRAPHQL - JSON) as usize
        && crate::graphql::KINDS <= (TS - GRAPHQL) as usize
        && crate::typescript::KINDS_END <= HTML - TS
        && crate::html::KINDS_END <= CSS - HTML
        && crate::css::own::KINDS_END <= 0x9000 - CSS
        && crate::typescript::KINDS_END <= XML - 0x9000
);

/// The scopes under `text.http-request-response` a kind carries, outermost first.
pub fn scopes(kind: u16) -> Vec<&'static str> {
    match GUESTS.iter().find(|g| kind >= g.0) {
        Some(&(base, lang)) => {
            let base = if lang == Lang::TypeScript { TS } else { base };
            let mut v = vec![lang.base()];
            v.extend(lang.scopes(kind - base));
            v
        }
        None => LEAVES
            .get(usize::from(kind))
            .map_or_else(Vec::new, |l| l.split(' ').collect()),
    }
}

// ---- where a message stands ----

/// Before a message: its first line comes.
const W_START: u8 = 0;
/// After a request's line, whose target may go on, indented.
const W_TARGET: u8 = 1;
/// Among a message's headers, whose last may go on, indented.
const W_HEAD: u8 = 2;
/// After the headers' blank line: the body's first line comes.
const W_GAP: u8 = 3;
/// A body of no language.
const W_TEXT: u8 = 4;
const W_FORM: u8 = 5;
/// A GraphQL query on GraphQL's scanner (X-209); its variables, JSON, after a blank line.
const W_GRAPHQL: u8 = 6;
/// A script before a request (`< {%`), and one after (`> {%`).
const W_BEFORE: u8 = 7;
const W_AFTER: u8 = 8;
// a body in another language: the first two a block at a time
const W_JSON: u8 = 9;
const W_XML: u8 = 10;
const W_HTML: u8 = 11;
const W_JS: u8 = 12;
const W_CSS: u8 = 13;

// What a message's headers say its body is.
/// Nothing: its first line tells.
const T_NONE: u8 = 0;
const T_JSON: u8 = 1;
const T_XML: u8 = 2;
const T_HTML: u8 = 3;
const T_JS: u8 = 4;
const T_CSS: u8 = 5;
const T_FORM: u8 = 6;
const T_MULTIPART: u8 = 7;
const T_GRAPHQL: u8 = 8;
/// A message in a message.
const T_HTTP: u8 = 9;
/// Text, or a type ada has no scanner for.
const T_OTHER: u8 = 10;

/// In a multipart's body: a line that starts with `--` is a boundary.
const F_PARTS: u8 = 1;
/// The line before was blank ([`W_GRAPHQL`]).
const F_BLANK: u8 = 2;

/// Where the state's two bytes stand in `withs`.
const OWN: usize = 12;

/// The language a body stands in, and its kinds' base.
#[inline(always)]
fn guest(at: u8) -> (Lang, u16) {
    match at {
        W_JSON => (Lang::Json, JSON),
        W_XML => (Lang::Xml, XML),
        W_HTML => (Lang::Html, HTML),
        W_CSS => (Lang::Css, CSS),
        W_GRAPHQL => (Lang::GraphQL, GRAPHQL),
        _ => (Lang::TypeScript, TS),
    }
}

#[inline(always)]
fn blank(c: u8) -> bool {
    matches!(c, b' ' | b'\t' | b'\r')
}

#[inline(always)]
fn skip_blanks(b: &[u8], mut p: usize) -> usize {
    while p < b.len() && blank(b[p]) {
        p += 1;
    }
    p
}

/// Where `b`'s text from `p` ends, the blanks after it left out.
#[inline(always)]
fn trimmed(b: &[u8], p: usize) -> usize {
    let mut e = b.len();
    while e > p && blank(b[e - 1]) {
        e -= 1;
    }
    e
}

// The bytes' classes.
/// A header's name's (RFC 9110's `tchar`).
const C_TOKEN: u8 = 1;
/// A parameter's name's in a header's value.
const C_WORD: u8 = 2;
/// Starts a line that may not be its body's ([`what`]).
const C_LINE: u8 = 4;
/// A variable's name's.
const C_NAME: u8 = 8;
/// A target's bytes that mean nothing of their own in its path, and in its query.
const C_PATH: u8 = 16;
const C_QUERY: u8 = 32;

static CLS: [u8; 256] = {
    let mut t = [0; 256];
    let mut i = 0;
    while i < 256 {
        let c = i as u8;
        let alnum = c.is_ascii_alphanumeric();
        if alnum
            || matches!(c, b'!'..=b'\'' | b'*' | b'+' | b'-' | b'.' | b'^'..=b'`' | b'|' | b'~')
                && c != b'"'
        {
            t[i] |= C_TOKEN;
        }
        if alnum || matches!(c, b'_' | b'-' | b'*') {
            t[i] |= C_WORD;
        }
        if matches!(c, b'A'..=b'Z' | b'#' | b'-' | b'<' | b'>' | b'@' | b'=') {
            t[i] |= C_LINE;
        }
        if alnum || matches!(c, b'_' | b'-' | b'.' | b'$') || c >= 0x80 {
            t[i] |= C_NAME;
        }
        if !matches!(c, b'/' | b'?' | b'%' | b'{' | b'<' | b'#') {
            t[i] |= C_PATH;
        }
        if !matches!(c, b'&' | b'=' | b'%' | b'{' | b'<' | b'#') {
            t[i] |= C_QUERY;
        }
        i += 1;
    }
    t
};

#[inline(always)]
fn run(b: &[u8], mut p: usize, e: usize, class: u8) -> usize {
    while p < e && CLS[usize::from(b[p])] & class != 0 {
        p += 1;
    }
    p
}

// ---- what a line is ----

/// A line that isn't its body's, or the body before's; what comes after a mark is from its second
/// field on.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum What {
    /// A body's line, a header, or a line of nothing known.
    Other,
    /// `###`.
    Separator,
    /// `#` or `//`, so many bytes.
    Comment(usize),
    /// `HTTP/1.1 200 OK`.
    Status,
    /// `200 OK`.
    Code,
    /// A request: where its method ends.
    Request(usize),
    /// A multipart's `--…`.
    Boundary,
    /// `< file`, `> file`, …: where the mark ends.
    File(usize),
    /// `< {%`, `> {%`: where the mark ends.
    Script(usize),
    /// `@name = …`: where the name ends.
    Variable(usize),
    /// A web socket's `===` between messages.
    Message,
    /// `import file`, `run file`: where the word ends.
    Import(usize),
}

/// The methods a target of any form comes after: HTTP's, and the protocols IntelliJ's client and
/// httpyac name as one.
fn known(method: &[u8]) -> bool {
    const KNOWN: [&[u8]; 19] = [
        b"GET",
        b"HEAD",
        b"POST",
        b"PUT",
        b"DELETE",
        b"CONNECT",
        b"OPTIONS",
        b"TRACE",
        b"PATCH",
        b"GRAPHQL",
        b"GRPC",
        b"WEBSOCKET",
        b"RSOCKET",
        b"SSE",
        b"MQTT",
        b"AMQP",
        b"KAFKA",
        b"NATS",
        b"REDIS",
    ];
    KNOWN.iter().any(|k| crate::same(k, method))
}

/// Where the version at the end of a request's line starts (`HTTP/1.1`), past the blank before it.
#[inline(always)]
fn version(b: &[u8], from: usize, e: usize) -> Option<usize> {
    let mut s = e;
    while s > from && !blank(b[s - 1]) && e - s < 10 {
        s -= 1;
    }
    (s > from && blank(b[s - 1]) && crate::has_at(&b[..e], s, b"HTTP/") && e > s + 5).then_some(s)
}

/// Where the target `p..n` of a request's line ends, and where its version starts (`n` without one).
#[inline(always)]
fn cut_version(b: &[u8], p: usize, n: usize) -> (usize, usize) {
    match version(b, p, n) {
        Some(v) => (trimmed(&b[..v], p), v),
        None => (n, n),
    }
}

/// Where the method of a request's line at `p` ends. In a body (`strict`) the target must look like
/// one.
fn request(b: &[u8], p: usize, strict: bool) -> Option<usize> {
    let mut e = p;
    while e < b.len() && (b[e].is_ascii_uppercase() || b[e] == b'-' && e > p) {
        e += 1;
    }
    if e < p + 3 {
        // `Get https://…`
        return if strict { None } else { lowercase(b, p) };
    }
    let t = skip_blanks(b, e);
    if t == b.len() {
        // documentation's method alone
        return (!strict && known(&b[p..e])).then_some(e);
    }
    if t == e {
        return None;
    }
    let target = match b[t] {
        b'/' | b'{' => true,
        b'*' => t + 1 == b.len() || blank(b[t + 1]),
        // a URL, `host.example:8080/path` after a method of its own only
        _ => crate::has_at(b, run(b, t, b.len(), C_WORD), b"://"),
    };
    let known = known(&b[p..e]);
    let ok = if strict {
        target && known || version(b, t, trimmed(b, t)).is_some()
    } else {
        target || known || version(b, t, trimmed(b, t)).is_some()
    };
    ok.then_some(e)
}

/// Where a method not in capitals ends (`Get`, `get`), a target that is surely one after it.
#[cold]
#[inline(never)]
fn lowercase(b: &[u8], p: usize) -> Option<usize> {
    let e = b[p..].iter().position(|c| !c.is_ascii_alphabetic())? + p;
    let t = skip_blanks(b, e);
    let target = matches!(b.get(t), Some(b'/' | b'{'))
        || crate::has_at(b, run(b, t, b.len(), C_WORD), b"://");
    let method = e - p < 8 && known(&b[p..e].to_ascii_uppercase());
    (method && target && t > e).then_some(e)
}

/// What the line `b` is from `p`, its first byte that isn't blank, for a message at `at`, its body's
/// `kind` and `flags`.
#[inline(never)]
fn what(b: &[u8], p: usize, (at, kind, flags): (u8, u8, u8)) -> What {
    let next = |i: usize| b.get(p + i).copied();
    // before a body, or where nothing says what it is
    let open = at <= W_HEAD || at == W_GAP && kind == T_NONE;
    // a body that may hold anything at a line's start
    let free = matches!(at, W_XML | W_HTML | W_JS | W_CSS) || kind == T_OTHER && at >= W_GAP;
    match b[p] {
        b'#' if next(1) == Some(b'#') && next(2) == Some(b'#') => What::Separator,
        b'#' if !free => What::Comment(1),
        b'/' if next(1) == Some(b'/') && !free && at != W_JSON => What::Comment(2),
        b'H' if crate::has_at(b, p, b"HTTP/") && next(5).is_some_and(|c| c.is_ascii_digit()) => {
            let mut e = p + 6;
            while e < b.len() && !blank(b[e]) {
                e += 1;
            }
            let s = skip_blanks(b, e);
            match b.get(s) {
                Some(c) if c.is_ascii_digit() => What::Status,
                None if open => What::Status,
                _ => What::Other,
            }
        }
        // no JSON starts with one
        b'A'..=b'Z' => request(b, p, !open && at != W_JSON).map_or(What::Other, What::Request),
        // `get https://…`
        b'a'..=b'z' if open && let Some(e) = lowercase(b, p) => What::Request(e),
        b'0'..=b'9' if open => {
            let digits = b[p..].iter().take_while(|c| c.is_ascii_digit()).count();
            let s = skip_blanks(b, p + 3);
            let reason = b.get(s).is_some_and(u8::is_ascii_uppercase) && s > p + 3;
            if digits == 3 && b[p] < b'6' && reason {
                What::Code
            } else {
                What::Other
            }
        }
        b'-' if next(1) == Some(b'-') && next(2).is_some_and(|c| c != b'>' && !blank(c)) => {
            // one word, not a command's options over lines, nor a rule of dashes
            let word = &b[p..trimmed(b, p)];
            let word = !word.iter().any(|&c| blank(c)) && word.iter().any(|&c| c != b'-');
            let parts = flags & F_PARTS != 0 || at <= W_GAP && matches!(kind, T_NONE | T_MULTIPART);
            if word && parts {
                What::Boundary
            } else {
                What::Other
            }
        }
        c @ (b'<' | b'>') => {
            let mut e = p + 1;
            if c == b'<' {
                match next(1) {
                    Some(b'>') => e += 1,
                    // `<@ file`, `<@latin1 file`
                    Some(b'@') => e = run(b, e + 1, b.len(), C_WORD),
                    _ => {}
                }
            } else if next(1) == Some(b'>') {
                e += 1 + usize::from(next(2) == Some(b'!'));
            }
            let s = skip_blanks(b, e);
            if crate::has_at(b, s, b"{%") {
                return What::Script(e);
            }
            if s == e || s >= b.len() {
                return What::Other;
            }
            if free && !matches!(b[s], b'.' | b'/') {
                What::Other
            } else {
                What::File(e)
            }
        }
        b'@' if !free => {
            let e = run(b, p + 1, b.len(), C_NAME);
            if e > p + 1 && b.get(skip_blanks(b, e)) == Some(&b'=') {
                What::Variable(e)
            } else {
                What::Other
            }
        }
        b'=' if next(1) == Some(b'=') && next(2) == Some(b'=') && at >= W_GAP && !free => {
            What::Message
        }
        b'i' | b'r' if at == W_START => {
            let w: &[u8] = if b[p] == b'i' { b"import" } else { b"run" };
            if crate::has_at(b, p, w) && b.get(p + w.len()).copied().is_some_and(blank) {
                What::Import(p + w.len())
            } else {
                What::Other
            }
        }
        _ => What::Other,
    }
}

/// What a body is by its first line, `b` from `p`, where no header says.
#[inline(never)]
fn sniff(b: &[u8], p: usize) -> u8 {
    let next = b.get(skip_blanks(b, p + 1)).copied();
    match b[p] {
        // not documentation's `{body}`, `[content]`
        b'{' if next.is_none_or(|c| matches!(c, b'"' | b'}' | b'{' | b'/' | b'.')) => W_JSON,
        b'[' if next
            .is_none_or(|c| matches!(c, b'"' | b']' | b'{' | b'[' | b'-' | b'0'..=b'9')) =>
        {
            W_JSON
        }
        b'<' => {
            let s = p + 1;
            let mut e = s;
            while e < b.len() && (b[e].is_ascii_alphanumeric() || matches!(b[e], b'!' | b'?')) {
                e += 1;
            }
            if e == s {
                return W_TEXT;
            }
            if b.get(e) == Some(&b':') {
                return W_XML;
            }
            let html: [&[u8]; 14] = [
                b"html",
                b"!doctype",
                b"head",
                b"body",
                b"div",
                b"p",
                b"h1",
                b"title",
                b"script",
                b"style",
                b"form",
                b"a",
                b"span",
                b"ul",
            ];
            if html.iter().any(|w| b[s..e].eq_ignore_ascii_case(w)) {
                W_HTML
            } else {
                W_XML
            }
        }
        _ => {
            let e = run(b, p, b.len(), C_NAME);
            let word = e > p && b.get(e) == Some(&b'=');
            let spaced = b[p..trimmed(b, p)].iter().any(|&c| blank(c));
            if word && !spaced { W_FORM } else { W_TEXT }
        }
    }
}

/// What a `Content-Type`'s value says a body is.
#[inline(never)]
fn content_type(v: &[u8]) -> u8 {
    let v = v.strip_prefix(b"\"").unwrap_or(v);
    let e = v
        .iter()
        .position(|&c| blank(c) || matches!(c, b';' | b'"' | b','))
        .unwrap_or(v.len());
    let v = &v[..e];
    if v.contains(&b'{') {
        return T_NONE;
    }
    // the first that the type has in it
    const TYPES: [(&[u8], u8); 11] = [
        (b"json", T_JSON),
        (b"html", T_HTML),
        (b"xml", T_XML),
        (b"urlencoded", T_FORM),
        (b"multipart/", T_MULTIPART),
        (b"javascript", T_JS),
        (b"ecmascript", T_JS),
        (b"graphql", T_GRAPHQL),
        (b"text/css", T_CSS),
        (b"application/http", T_HTTP),
        (b"message/http", T_HTTP),
    ];
    let has = |w: &[u8]| v.windows(w.len()).any(|x| x.eq_ignore_ascii_case(w));
    TYPES.iter().find(|t| has(t.0)).map_or(T_OTHER, |t| t.1)
}

/// Where the placeholder at `p` ends: `{{name}}`, `{id}`, `<id>`; a variable's (`true`) is in two
/// braces.
#[inline(never)]
fn placeholder(b: &[u8], p: usize, e: usize) -> Option<(usize, bool)> {
    if SOL {
        return None;
    }
    if b[p] == b'{' && p + 1 < e && b[p + 1] == b'{' {
        let mut q = p + 2;
        loop {
            q = find_in(b, q, e, *b"{}");
            if q + 1 >= e || b[q] == b'{' {
                return None;
            }
            if b[q + 1] == b'}' {
                return Some((q + 2, true));
            }
            q += 1;
        }
    }
    let close = if b[p] == b'{' { b'}' } else { b'>' };
    let mut q = p + 1;
    while q < e && (CLS[usize::from(b[q])] & C_NAME != 0 || matches!(b[q], b' ' | b'|')) {
        q += 1;
    }
    (q < e && b[q] == close && q > p + 1).then_some((q + 1, false))
}

/// Where the next `{{…}}` in `b` from `p` is.
#[inline(always)]
fn variable(b: &[u8], mut p: usize) -> Option<(usize, usize)> {
    if SOL {
        return None;
    }
    let n = b.len();
    loop {
        p = find_in(b, p, n, *b"{");
        if p + 1 >= n {
            return None;
        }
        if b[p + 1] != b'{' {
            p += 1;
            continue;
        }
        match placeholder(b, p, n) {
            Some((e, true)) => return Some((p, e)),
            _ => p += 1,
        }
    }
}

// ---- the entry points ----

/// Lex `b`, a line without its `\n`, from `state`.
#[inline(never)]
pub fn line(b: &[u8], state: &mut State, out: &mut Out) {
    let mut s = Scan::new(b, out, Spans::new());
    s.load(state);
    s.k.open(s.out, b.len() / 4 + 16);
    s.lex_line();
    s.k.close(s.out);
    *state = s.state();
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
    let mut s = Scan::new(b, out, Runs::new(rules, runs));
    s.load(state);
    s.lex_shared();
    *state = s.state();
    s.k.end_line(b.len());
}

/// A block on one scan opened from `state` ([`crate::Carry`]).
pub fn block(
    state: &mut State,
    spans: &mut Vec<Span>,
    pass: &mut dyn FnMut(&mut dyn crate::Carry) -> Option<usize>,
) -> Option<usize> {
    let mut out = Out::new(spans);
    out.0.clear();
    let mut s = Scan::new(b"", &mut out, Spans::new());
    s.load(state);
    let rest = pass(&mut s);
    *state = s.state();
    rest
}

/// A block's runs by theme rule pushed to `runs`: a JSON or an XML body's lines as a block of that
/// language's scanner, up to one that isn't its own or holds a `{{name}}`; the others on this scan.
#[inline(never)]
pub fn block_runs(
    state: &mut State,
    spans: &mut Vec<Span>,
    rules: &mut dyn Rules,
    runs: &mut Vec<Run>,
    lines: &mut crate::RunLines,
) -> Option<usize> {
    let text = lines.text();
    let b = text.as_bytes();
    let mut at = 0;
    if lines.left() == 0 {
        // no lines asked for, where a stretch is one at least
        return Some(at);
    }
    loop {
        let w = state.withs[OWN] & 15;
        if matches!(w, W_JSON | W_XML) {
            let to = stretch(b, at, lines.left(), state);
            if to > at {
                let (lang, base) = guest(w);
                let rest = lines.part((at, to - 1), |l| {
                    l.run_lines(lang, state, spans, &mut Guest { rules, base }, runs)
                });
                if rest.is_some() || to > b.len() {
                    return rest;
                }
                at = to;
                if lines.left() == 0 {
                    return Some(at);
                }
            }
        }
        let rest = lines.part((at, b.len()), |l| {
            let mut out = Out::new(spans);
            out.0.clear();
            let mut s = Scan::new(b"", &mut out, Runs::new(rules, runs));
            s.load(state);
            let rest = l.pass_few(&mut s, |s| matches!(s.at, W_JSON | W_XML));
            *state = s.state();
            rest
        });
        at = rest?;
        if lines.left() == 0 {
            return Some(at);
        }
    }
}

/// Where the lines from `at` that are their body's scanner's own alone end: the start of the first
/// that isn't, at most `max` on, one past the text's end where there is none.
#[inline(always)]
fn stretch(b: &[u8], at: usize, max: usize, state: &State) -> usize {
    let own = (
        state.withs[OWN] & 15,
        state.withs[OWN] >> 4,
        state.withs[OWN + 1],
    );
    let n = b.len();
    let (mut line, mut p) = (at, at);
    let mut left = max;
    loop {
        if line < n && CLS[usize::from(b[line])] & C_LINE != 0 {
            let e = find_in(b, line, n, *b"\n");
            if what(
                b[line..e].strip_suffix(b"\r").unwrap_or(&b[line..e]),
                0,
                own,
            ) != What::Other
            {
                return line;
            }
        }
        loop {
            p = find_in(b, p, n, *b"\n{");
            if p >= n {
                return n + 1;
            }
            if b[p] == b'\n' {
                break;
            }
            if b.get(p + 1) == Some(&b'{') && !SOL {
                return line;
            }
            p += 1;
        }
        p += 1;
        line = p;
        left -= 1;
        if left == 0 {
            return line;
        }
    }
}

impl crate::Carry for Scan<'_, '_, Spans> {
    fn next(&mut self, b: &[u8]) -> &[Span] {
        self.out.0.clear();
        self.k.open(self.out, b.len() / 4 + 16);
        // SAFETY: the line is set back to an empty one before `b`'s borrow ends
        self.b = unsafe { crate::line_for(b) };
        self.lex_line();
        self.b = b"";
        self.k.close(self.out);
        self.out.0
    }
}

impl crate::CarryRuns for Scan<'_, '_, Runs<'_>> {
    fn next(&mut self, b: &[u8]) -> usize {
        self.k.start_line();
        // SAFETY: as above
        self.b = unsafe { crate::line_for(b) };
        self.lex_shared();
        self.b = b"";
        self.k.end_line(b.len())
    }
}

// ---- the scan ----

struct Scan<'b, 'c, K: Sink> {
    b: &'b [u8],
    out: &'b mut Out<'c>,
    k: K,
    /// Where the message stands ([`W_START`] on).
    at: u8,
    /// What its headers say its body is ([`T_NONE`] on).
    kind: u8,
    flags: u8,
    /// The state of the body's or the script's scanner.
    st: State,
}

impl<'b, 'c, K: Sink> Scan<'b, 'c, K> {
    #[inline(always)]
    fn new(b: &'b [u8], out: &'b mut Out<'c>, k: K) -> Self {
        Scan {
            b,
            out,
            k,
            at: W_START,
            kind: T_NONE,
            flags: 0,
            st: State::default(),
        }
    }

    #[inline(always)]
    fn load(&mut self, state: &State) {
        let own = state.withs[OWN];
        (self.at, self.kind, self.flags) = (own & 15, own >> 4, state.withs[OWN + 1]);
        self.st = *state;
        (self.st.withs[OWN], self.st.withs[OWN + 1]) = (0, 0);
    }

    #[inline(always)]
    fn state(&self) -> State {
        let mut s = self.st;
        s.withs[OWN] = self.at | self.kind << 4;
        s.withs[OWN + 1] = self.flags;
        s
    }

    /// Bytes `s..e` are `kind`.
    #[inline(always)]
    fn put(&mut self, s: usize, e: usize, kind: u16) {
        self.k.merge(&mut self.out, s, e, kind);
    }

    /// [`Scan::put`] as a call, on the paths that run seldom.
    #[inline(always)]
    fn put_far(&mut self, s: usize, e: usize, kind: u16) {
        self.k.merge_call(&mut self.out, s, e, kind);
    }

    // ---- a line ----

    /// [`Scan::lex_line`] out of line, for the run sink's two entries: ada holds one copy.
    #[inline(never)]
    fn lex_shared(&mut self) {
        self.lex_line();
    }

    #[inline(always)]
    fn lex_line(&mut self) {
        match self.at {
            W_START..=W_HEAD => self.head(),
            W_BEFORE | W_AFTER => self.script(0),
            _ => self.body(),
        }
    }

    /// A line before a body: a message's first, a header, or the blank one after them.
    #[inline(always)]
    fn head(&mut self) {
        let b = self.b;
        let mut p = skip_blanks(b, 0);
        if self.at == W_START && p < b.len() && b[p] == 0xef && b[p..].starts_with(b"\xef\xbb\xbf")
        {
            // Visual Studio's byte order mark
            p = skip_blanks(b, p + 3);
        }
        if p == b.len() {
            if self.at != W_START {
                self.at = W_GAP;
            }
            return;
        }
        // the commonest: a header
        let e = run(b, p, b.len(), C_TOKEN);
        if b.get(e) == Some(&b':') && e > p && b[p] != b'#' && !crate::has_at(b, e, b"://") {
            return self.header(p, e, e);
        }
        self.head_other(p, e);
    }

    /// A line before a body that is no plain header, from `p`; a name's bytes end at `e`.
    #[inline(never)]
    fn head_other(&mut self, p: usize, e: usize) {
        let b = self.b;
        let c = b[p];
        // a request's target over lines, a header's value over lines
        if self.at == W_TARGET && (p > 0 && c != b'#' && c != b'{' || matches!(c, b'?' | b'&')) {
            let n = trimmed(b, p);
            let (end, v) = cut_version(b, p, n);
            // `&key=value`, `key=value&`
            let pairs = c != b'/' && b[p..end].contains(&b'=') && !b[p..end].contains(&b'?');
            self.target(p, end, pairs || matches!(c, b'?' | b'&'));
            return self.put(v, n, VERSION);
        }
        if self.at == W_HEAD && p > 0 {
            return self.value(p);
        }
        match what(b, p, (self.at, self.kind, self.flags)) {
            What::Other => {}
            w => return self.special(w, p),
        }
        match c {
            // HTTP/2's `:method: GET`, its `:method = GET` in the RFCs' text
            b':' => {
                let e = run(b, p + 1, b.len(), C_WORD);
                let s = skip_blanks(b, e);
                if e > p + 1 && matches!(b.get(s), Some(b':' | b'=')) {
                    self.header_far(p, e, s);
                }
            }
            b'h' if crate::has_at(b, p, b"http") && (crate::has_at(b, e, b"://")) => self.url(p),
            b'/' if self.at == W_START => self.url(p),
            b'{' | b'<' => {
                // `{{host}}/path`, `{{name}}: value`, `<name>: value`
                if let Some((e, variable)) = placeholder(b, p, b.len()) {
                    let s = skip_blanks(b, e);
                    if b.get(s) == Some(&b':') && !crate::has_at(b, s, b"://") {
                        self.put(p, e, if variable { VARIABLE } else { PLACEHOLDER });
                        self.put(s, s + 1, COLON);
                        self.at = W_HEAD;
                        return self.value(skip_blanks(b, s + 1));
                    }
                    if self.at == W_START && s == e && e < b.len() {
                        return self.url(p);
                    }
                }
                self.unspaced_body(p);
            }
            b'[' => self.unspaced_body(p),
            _ => {
                let s = skip_blanks(b, e);
                if e > p && b.get(s) == Some(&b':') {
                    self.header_far(p, e, s);
                } else if self.kind == T_FORM && self.at == W_HEAD {
                    self.unspaced_body(p);
                }
            }
        }
    }

    /// A body with no blank line before it.
    fn unspaced_body(&mut self, p: usize) {
        let at = if self.kind == T_FORM {
            W_FORM
        } else {
            sniff(self.b, p)
        };
        if at != W_TEXT {
            self.open_body(at);
            self.body_line();
        }
    }

    /// A body's line, or the one that ends it.
    #[inline(never)]
    fn body(&mut self) {
        let b = self.b;
        let Some(&c) = b.first() else {
            if self.at == W_GRAPHQL {
                self.flags |= F_BLANK;
            }
            return self.body_line();
        };
        if self.at == W_GAP {
            return self.gap();
        }
        if CLS[usize::from(c)] & C_LINE != 0 {
            let w = what(b, 0, (self.at, self.kind, self.flags));
            if w != What::Other {
                return self.special(w, 0);
            }
        }
        if self.at == W_GRAPHQL && c == b'{' && self.flags & F_BLANK != 0 {
            self.open_body(W_JSON);
        }
        self.flags &= !F_BLANK;
        self.body_line();
    }

    /// The line after the headers' blank one, or after a script.
    #[inline(never)]
    fn gap(&mut self) {
        let b = self.b;
        let p = skip_blanks(b, 0);
        if p == b.len() {
            return;
        }
        let w = what(b, p, (self.at, self.kind, self.flags));
        if w != What::Other {
            return self.special(w, p);
        }
        let at = match self.kind {
            T_NONE => {
                // headers after a blank line: another group of them
                let e = run(b, p, b.len(), C_TOKEN);
                let name = b[p].is_ascii_uppercase() || b[p..e].contains(&b'-');
                if name && crate::has_at(b, e, b": ") {
                    self.at = W_HEAD;
                    return self.header_far(p, e, e);
                }
                sniff(b, p)
            }
            T_JSON => W_JSON,
            T_XML => W_XML,
            T_HTML => W_HTML,
            T_JS => W_JS,
            T_CSS => W_CSS,
            // JSON sent as a form
            T_FORM if sniff(b, p) == W_JSON => W_JSON,
            T_FORM => W_FORM,
            T_GRAPHQL => W_GRAPHQL,
            T_MULTIPART => {
                // text before its first part
                self.flags |= F_PARTS;
                W_TEXT
            }
            T_HTTP => {
                (self.at, self.kind) = (W_START, T_NONE);
                return self.head();
            }
            _ => W_TEXT,
        };
        self.flags &= !F_BLANK;
        self.open_body(at);
        self.body_line();
    }

    fn open_body(&mut self, at: u8) {
        (self.at, self.st) = (at, State::default());
    }

    /// The line as its body's.
    #[inline(always)]
    fn body_line(&mut self) {
        match self.at {
            W_JSON.. => self.guest_line(0, self.b.len()),
            W_FORM => {
                let n = trimmed(self.b, 0);
                self.query(skip_blanks(self.b, 0), n);
            }
            W_GRAPHQL => self.guest_line(0, self.b.len()),
            W_TEXT => {
                let mut p = 0;
                while let Some((s, e)) = variable(self.b, p) {
                    self.put_far(s, e, VARIABLE);
                    p = e;
                }
            }
            _ => {}
        }
    }

    // ---- the other languages ----

    /// The line's `from..to` on the scanner of its body's or script's language.
    #[inline(never)]
    fn guest_line(&mut self, from: usize, to: usize) {
        if matches!(self.at, W_JSON | W_XML)
            && let Some(first) = variable(self.b, from)
        {
            return self.islands(first);
        }
        let (lang, base) = guest(self.at);
        let b = &self.b[from..to];
        let (st, out) = (&mut self.st, &mut *self.out);
        if K::RUNS {
            self.k.host(from, base, &mut |rules, runs| {
                crate::lex_runs(lang, text(b), st, out.0, rules, runs);
            });
        } else {
            self.k.close(out);
            if from == 0 {
                guest_spans(lang, b, st, out);
                for s in out.0.iter_mut() {
                    s.kind += base;
                }
            } else {
                let mut own = Vec::new();
                guest_spans(lang, b, st, &mut Out::new(&mut own));
                out.0.extend(own.iter().map(|s| Span {
                    start: s.start + from as u32,
                    end: s.end + from as u32,
                    kind: s.kind + base,
                }));
            }
            self.k.reopen(out, 16);
        }
        if self.st.withs[OWN] | self.st.withs[OWN + 1] != 0 {
            // deeper than the state keeps beside this scan's bytes
            self.st = State::default();
        }
    }

    /// A body's line with `{{name}}`s in it, the first at `at`: its scanner reads blanks there.
    #[cold]
    #[inline(never)]
    fn islands(&mut self, mut at: (usize, usize)) {
        let b = self.b;
        let (lang, base) = guest(self.at);
        let mut g = crate::guest::take();
        loop {
            g.isl.push((at.0 as u32, at.1 as u32));
            match variable(b, at.1) {
                Some(next) => at = next,
                None => break,
            }
        }
        g.lex_among(&mut self.k, (lang, base), b, &mut self.st, guest_spans);
        let mut p = 0;
        for i in 0..g.isl.len() {
            let (s, e) = (g.isl[i].0 as usize, g.isl[i].1 as usize);
            self.k
                .side_write(&mut self.out, &mut g.side, p, s, base, Side::NO_GAP);
            self.put_far(s, e, VARIABLE);
            p = e;
        }
        self.k
            .side_write(&mut self.out, &mut g.side, p, b.len(), base, Side::NO_GAP);
        g.put_back();
    }

    /// A script's text from `p`, to its `%}`.
    #[inline(never)]
    fn script(&mut self, p: usize) {
        let b = self.b;
        let n = b.len();
        let mut e = p;
        loop {
            e = find_in(b, e, n, *b"%");
            if e >= n || b.get(e + 1) == Some(&b'}') {
                break;
            }
            e += 1;
        }
        if e > p || p == 0 && e == n {
            self.guest_line(p, e);
        }
        if e < n {
            self.put_far(e, e + 2, SCRIPT_END);
            self.st = State::default();
            self.kind = T_NONE;
            self.at = if self.at == W_BEFORE { W_START } else { W_GAP };
        }
    }

    // ---- the lines that are no body's ----

    #[inline(never)]
    fn special(&mut self, w: What, p: usize) {
        let b = self.b;
        let n = trimmed(b, p);
        match w {
            What::Other => {}
            What::Separator => {
                let mut e = p;
                while e < n && b[e] == b'#' {
                    e += 1;
                }
                self.put_far(p, e, COMMENT_MARK);
                let t = skip_blanks(b, e).min(n);
                self.put_far(t, n, if names(&b[t..n]) { TITLE } else { COMMENT });
                self.restart(W_START);
                self.flags = 0;
            }
            What::Comment(mark) => self.comment(p, p + mark, n),
            What::Status => {
                let mut e = p;
                while e < n && !blank(b[e]) {
                    e += 1;
                }
                self.put(p, e, VERSION);
                self.status(skip_blanks(b, e), n);
            }
            What::Code => self.status(p, n),
            What::Request(e) => {
                self.put(p, e, METHOD);
                self.restart(W_TARGET);
                if &b[p..e] == b"GRAPHQL" {
                    self.kind = T_GRAPHQL;
                }
                let t = skip_blanks(b, e).min(n);
                let (end, v) = cut_version(b, t, n);
                self.target(t, end, false);
                self.put(v, n, VERSION);
            }
            What::Boundary => {
                self.put_far(p, n, BOUNDARY);
                self.flags |= F_PARTS;
                let last = n > p + 4 && b[n - 2..n] == *b"--";
                self.restart(if last { W_GAP } else { W_HEAD });
            }
            What::File(e) => {
                self.put_far(p, e, REDIRECT);
                self.text(skip_blanks(b, e), n, PATH);
                if self.at != W_START {
                    self.restart(W_GAP);
                }
            }
            What::Script(e) => {
                self.put_far(p, e, REDIRECT);
                let s = skip_blanks(b, e);
                self.put_far(s, s + 2, SCRIPT_BEGIN);
                self.restart(if b[p] == b'<' { W_BEFORE } else { W_AFTER });
                self.script(s + 2);
            }
            What::Variable(e) => {
                self.put_far(p, p + 1, VAR_MARK);
                self.put_far(p + 1, e, VAR_NAME);
                let s = skip_blanks(b, e);
                self.put_far(s, s + 1, VAR_ASSIGN);
                self.text(skip_blanks(b, s + 1).min(n), n, VAR_VALUE);
                self.restart(W_START);
            }
            What::Message => {
                self.put_far(p, n, BOUNDARY);
                self.restart(W_GAP);
            }
            What::Import(e) => {
                self.put_far(p, e, IMPORT);
                self.text(skip_blanks(b, e), n, PATH);
            }
        }
    }

    /// A new message, or a new part of one, at `at`.
    #[inline(always)]
    fn restart(&mut self, at: u8) {
        (self.at, self.kind, self.st) = (at, T_NONE, State::default());
    }

    /// A comment at `p`, its text from `s` to `n`; a directive's word in it, and what `@name` names.
    fn comment(&mut self, p: usize, s: usize, n: usize) {
        let b = self.b;
        self.put_far(p, s, COMMENT_MARK);
        let d = skip_blanks(b, s).min(n);
        if SOL || b.get(d) != Some(&b'@') {
            return self.put_far(s, n, COMMENT);
        }
        let e = run(b, d + 1, n, C_NAME);
        self.put_far(s, d, COMMENT);
        self.put_far(d, e, DIRECTIVE);
        let name = crate::same(&b[d..e], b"@name");
        let mut v = skip_blanks(b, e).min(n);
        if name && b.get(v) == Some(&b'=') {
            v = skip_blanks(b, v + 1).min(n);
        }
        self.put_far(e, v, COMMENT);
        self.put_far(v, n, if name { NAMED } else { COMMENT });
    }

    /// A status from `p`, its code and its reason, to `n`.
    fn status(&mut self, p: usize, n: usize) {
        let b = self.b;
        let mut e = p;
        while e < n && b[e].is_ascii_digit() {
            e += 1;
        }
        let kind = match b.get(p) {
            _ if SOL => S_NUMBER,
            Some(b'1'..=b'3') => S_INFO,
            Some(b'4') => S_WARNING,
            Some(b'5') => S_ERROR,
            _ => S_NUMBER,
        };
        self.put(p, e, kind);
        self.put(skip_blanks(b, e).min(n), n, REASON);
        self.restart(W_HEAD);
    }

    /// A URL alone, a request's target.
    fn url(&mut self, p: usize) {
        let n = trimmed(self.b, p);
        let (e, v) = cut_version(self.b, p, n);
        self.restart(W_TARGET);
        self.target(p, e, false);
        self.put(v, n, VERSION);
    }

    /// `p..n` as `kind`, its `{{name}}`s apart.
    fn text(&mut self, mut p: usize, n: usize, kind: u16) {
        while let Some((s, e)) = variable(&self.b[..n], p) {
            self.put_far(p, s, kind);
            self.put_far(s, e, VARIABLE);
            p = e;
        }
        self.put_far(p, n, kind);
    }

    // ---- a target ----

    /// A request's target from `p` to `n`, from its path on or, with `query`, from its query.
    // one copy, as [`Scan::value`]
    #[inline(never)]
    fn target(&mut self, mut p: usize, n: usize, query: bool) {
        let b = self.b;
        if !query {
            while p < n {
                let s = p;
                p = run(b, p, n, C_PATH);
                if p >= n {
                    return;
                }
                match b[p] {
                    b'/' => {
                        self.put(p, p + 1, SLASH);
                        p += 1;
                        if p < n && b[p] == b':' && !SOL {
                            // `/users/:id`
                            let e = run(b, p + 1, n, C_WORD);
                            if e > p + 1 {
                                self.put_far(p, e, PLACEHOLDER);
                                p = e;
                            }
                        }
                    }
                    b'%' => p = self.escape(p, n),
                    b'{' | b'<' => p = self.placeholder(p, n, u16::MAX),
                    b'?' => break,
                    // a fragment
                    _ => return,
                }
                debug_assert!(p > s);
            }
        }
        if p < n && b[p] == b'?' {
            self.put(p, p + 1, QUERY);
            p += 1;
        }
        self.query(p, n);
    }

    /// `key=value&key=value` from `p` to `n`: a target's query, a form's line.
    #[inline(never)]
    fn query(&mut self, mut p: usize, n: usize) {
        let b = self.b;
        let mut kind = KEY;
        while p < n {
            let s = p;
            p = run(b, p, n, C_QUERY);
            self.put(s, p, kind);
            if p >= n {
                return;
            }
            match b[p] {
                b'&' => {
                    self.put(p, p + 1, AND);
                    (p, kind) = (p + 1, KEY);
                }
                b'=' if kind == KEY => {
                    self.put(p, p + 1, EQUALS);
                    (p, kind) = (p + 1, VALUE);
                }
                b'%' => p = self.escape(p, n),
                b'{' | b'<' => p = self.placeholder(p, n, kind),
                b'#' => return,
                _ => {
                    self.put(p, p + 1, kind);
                    p += 1;
                }
            }
        }
    }

    /// A `%2F` at `p`.
    #[inline(always)]
    fn escape(&mut self, p: usize, n: usize) -> usize {
        if SOL
            || p + 2 >= n
            || !self.b[p + 1].is_ascii_hexdigit()
            || !self.b[p + 2].is_ascii_hexdigit()
        {
            return p + 1;
        }
        self.put(p, p + 1, ESCAPE_MARK);
        self.put(p + 1, p + 3, ESCAPE);
        p + 3
    }

    /// A `{` or a `<` at `p`: a placeholder, or a byte of `kind` (none for [`u16::MAX`]).
    #[inline(never)]
    fn placeholder(&mut self, p: usize, n: usize, kind: u16) -> usize {
        match placeholder(self.b, p, n) {
            Some((e, variable)) => {
                self.put_far(p, e, if variable { VARIABLE } else { PLACEHOLDER });
                e
            }
            None => {
                if kind != u16::MAX {
                    self.put_far(p, p + 1, kind);
                }
                p + 1
            }
        }
    }

    // ---- headers ----

    /// A header named in `p..e`, its `:` (or HTTP/2's `=`) at `c`.
    #[inline(always)]
    fn header(&mut self, p: usize, e: usize, c: usize) {
        let b = self.b;
        self.put(p, e, HEADER);
        self.put(c, c + 1, COLON);
        self.at = W_HEAD;
        let v = skip_blanks(b, c + 1);
        match e - p {
            12 if b[p] | 0x20 == b'c' && b[p..e].eq_ignore_ascii_case(b"content-type") => {
                if self.kind != T_GRAPHQL {
                    self.kind = content_type(&b[v..]);
                }
            }
            14 if b[p] | 0x20 == b'x'
                && b[p..e].eq_ignore_ascii_case(b"x-request-type")
                && b[v..trimmed(b, v)].eq_ignore_ascii_case(b"graphql") =>
            {
                self.kind = T_GRAPHQL;
            }
            _ => {}
        }
        self.value(v);
    }

    /// [`Scan::header`] as a call, for the headers [`Scan::head`] doesn't know at once.
    #[inline(never)]
    fn header_far(&mut self, p: usize, e: usize, c: usize) {
        self.header(p, e, c);
    }

    /// A header's value from `p`: its separators, its parameters and their numbers, placeholders.
    // one copy for its callers: inlined in each, 20 KB more in ada
    #[inline(never)]
    fn value(&mut self, mut p: usize) {
        let b = self.b;
        let n = trimmed(b, p.min(b.len()));
        // the text not written yet, and where a parameter's name could start
        let mut from = p;
        let mut word = p;
        while p < n {
            p = run(b, p, n, C_WORD);
            if p >= n {
                break;
            }
            match b[p] {
                b' ' | b'\t' | b'(' => {
                    p += 1;
                    word = p;
                }
                b';' | b',' => {
                    // not the one in `Wed, 21 Oct 2015`
                    if b[p] == b';' || p != from + 3 || !is_day(&b[from..p]) {
                        self.put(from, p, TEXT);
                        self.put(p, p + 1, COMMA);
                        from = p + 1;
                    }
                    p += 1;
                    word = p;
                }
                // not the padding of `Basic dXNlcg==`
                b'=' if word < p
                    && !SOL
                    && b.get(p + 1).is_some_and(|&c| c != b'=' && !blank(c)) =>
                {
                    self.put(from, word, TEXT);
                    self.put(word, p, PARAM);
                    self.put(p, p + 1, ASSIGN);
                    p += 1;
                    from = p;
                    while p < n && b[p].is_ascii_digit() {
                        p += 1;
                    }
                    if p > from && (p == n || matches!(b[p], b';' | b',' | b' ')) {
                        self.put(from, p, NUMBER);
                        from = p;
                    }
                    word = usize::MAX;
                }
                b'"' if !SOL => {
                    p = string_end(b, p + 1, n);
                    word = usize::MAX;
                }
                b'{' | b'<' if !SOL => {
                    if let Some((e, variable)) = placeholder(b, p, n) {
                        self.put(from, p, TEXT);
                        self.put_far(p, e, if variable { VARIABLE } else { PLACEHOLDER });
                        (p, from) = (e, e);
                    } else {
                        p += 1;
                    }
                    word = usize::MAX;
                }
                _ => {
                    p += 1;
                    word = usize::MAX;
                }
            }
        }
        let digits = from < n && b[from..n].iter().all(u8::is_ascii_digit);
        self.put(from, n, if digits { NUMBER } else { TEXT });
    }
}

/// Whether what comes after a `###` names a request: a letter or a digit in it, not a rule of
/// dashes or of box characters (U+2000 to U+2FFF).
fn names(title: &[u8]) -> bool {
    title
        .iter()
        .any(|&c| c.is_ascii_alphanumeric() || c >= 0xc3 && c != 0xe2)
}

/// Whether `w` is a day's name, as a date starts.
fn is_day(w: &[u8]) -> bool {
    matches!(
        w,
        b"Mon" | b"Tue" | b"Wed" | b"Thu" | b"Fri" | b"Sat" | b"Sun"
    )
}

/// Past the quote that ends a header's string from `p`, or `n`.
fn string_end(b: &[u8], mut p: usize, n: usize) -> usize {
    loop {
        p = find_in(b, p, n, *b"\"\\");
        if p >= n {
            return n;
        }
        if b[p] == b'"' {
            return p + 1;
        }
        p += 2;
    }
}

/// `b`, a piece of a line cut at ASCII bytes or its ends, as the text it is.
#[inline(always)]
fn text(b: &[u8]) -> &str {
    // SAFETY: the line came from a `&str`, and is cut only before or after an ASCII byte
    unsafe { std::str::from_utf8_unchecked(b) }
}

/// `b` lexed as a line of `lang` into `out`, as spans by its own kinds.
fn guest_spans(lang: Lang, b: &[u8], st: &mut State, out: &mut Out) {
    match lang {
        Lang::Json => {
            let mut comment = st.word() != 0;
            crate::json::embedded(b, &mut comment, out);
            st.set_word(u64::from(comment));
        }
        Lang::Xml => crate::xml_scan::line(b, st, out),
        Lang::Html => crate::html::line(b, st, out),
        Lang::Css => crate::css::own::line(b, st, out),
        Lang::GraphQL => crate::graphql::line(b, st, out),
        _ => crate::typescript::line(b, false, st, out),
    }
}
