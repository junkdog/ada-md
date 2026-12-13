//! Zig's text: strings (`"…"`, `'…'`, `\\` lines; their escapes, a format string's placeholders,
//! SQL's text), comments, numbers.

use super::{
    BINARY, COMMENT, DOC, F_FMT, F_SQL, FLOAT, HEX, HEX_FLOAT, INTEGER, OCTAL, P_START, P_VALUE,
    S_NEW, S_OTHER, S_SQL, SOL, SQL_BASE, STR_DOUBLE, STR_LINE, STR_SINGLE, Scan, at, skip_blanks,
};
use crate::emit::Sink;
use crate::prim::{char_len, find_in};
use crate::sql;

// A string's leaves past its text's.
const ESCAPE: u16 = 1;
const INVALID: u16 = 2;
const PLACEHOLDER: u16 = 3;

/// Where a quoted name's or a string's `"` at `q` closes: past its closing quote, or the
/// line's end.
pub(super) fn quoted_end(b: &[u8], q: usize) -> usize {
    (close(b, q + 1) + 1).min(b.len())
}

/// Where the closing `"` of the text from `p` stands, past its escapes, or the line's end.
fn close(b: &[u8], mut p: usize) -> usize {
    let n = b.len();
    loop {
        let q = find_in(b, p, n, *b"\"\\");
        if q >= n {
            return n;
        }
        if b[q] == b'"' {
            return q;
        }
        p = escape(b, q).0;
    }
}

/// Where the escape at `q` (a `\`) ends, and whether Zig has it: `\n`, `\r`, `\t`, `\\`, `\'`,
/// `\"`, `\xHH` and `\u{H…}`; another is the `\` and the character after it.
fn escape(b: &[u8], q: usize) -> (usize, bool) {
    let n = b.len();
    let hex = |i: usize| b.get(i).is_some_and(u8::is_ascii_hexdigit);
    let Some(&c) = b.get(q + 1) else {
        return (n, false);
    };
    match c {
        b'n' | b'r' | b't' | b'\\' | b'\'' | b'"' => (q + 2, true),
        b'x' if hex(q + 2) && hex(q + 3) => (q + 4, true),
        b'u' if at(b, q + 2) == b'{' && hex(q + 3) => {
            let mut e = q + 4;
            while e < q + 11 && hex(e) {
                e += 1;
            }
            if at(b, e) == b'}' {
                (e + 1, true)
            } else {
                (q + 2, false)
            }
        }
        _ => (q + 1 + char_len(c).min(n - q - 1), false),
    }
}

/// Where a format string's placeholder at `p` (a `{`) ends, or `None` where none is there: the
/// argument (`0`, `[name]`) and the specifier (`d`, `s`, `any`, `?x`, a type's own) with no blank
/// in them, then `:` and the options (fill, alignment, width, precision).
fn placeholder(b: &[u8], p: usize, end: usize) -> Option<usize> {
    let mut q = p + 1;
    while q < end
        && (b[q].is_ascii_alphanumeric()
            || matches!(b[q], b'_' | b'?' | b'!' | b'*' | b'.' | b'[' | b']'))
    {
        q += 1;
    }
    if q < end && b[q] == b':' {
        q += 1;
        while q < end && !matches!(b[q], b'{' | b'}' | b'"' | b'\\') {
            q += 1;
        }
    }
    (q < end && b[q] == b'}').then_some(q + 1)
}

/// Whether `b[p..]` starts as a SQL statement does.
fn starts_sql(b: &[u8], p: usize) -> bool {
    const HEADS: [&[u8]; 28] = [
        b"select",
        b"insert",
        b"update",
        b"delete",
        b"create",
        b"drop",
        b"alter",
        b"pragma",
        b"begin",
        b"commit",
        b"rollback",
        b"with",
        b"replace",
        b"truncate",
        b"savepoint",
        b"release",
        b"vacuum",
        b"attach",
        b"detach",
        b"explain",
        b"copy",
        b"grant",
        b"revoke",
        b"set",
        b"merge",
        b"listen",
        b"notify",
        b"reindex",
    ];
    let p = skip_blanks(b, p);
    let mut e = p;
    while e < b.len() && e < p + 10 && b[e].is_ascii_alphabetic() {
        e += 1;
    }
    let word = &b[p..e];
    // a statement's keyword alone, or with a blank or a `;` after it (`"query.sql"` is no query)
    matches!(at(b, e), b' ' | b'\t' | b';' | b'"' | b'\\' | b'\n')
        && HEADS.iter().any(|h| word.eq_ignore_ascii_case(h))
}

/// The bytes a string's own patterns start on inside SQL: a `"…"` one's, and none of a `\\`
/// line's.
static YIELDS: [[bool; 256]; 2] = {
    let mut t = [[false; 256]; 2];
    t[0][b'"' as usize] = true;
    t[0][b'\\' as usize] = true;
    t
};

/// Where the digits, letters and `_`s from `p` end, as Zig's tokenizer reads a number's; a sign
/// after an exponent's letter with them, and the exponent's letter by the base.
fn digits(b: &[u8], mut p: usize, hex: bool) -> (usize, bool) {
    let mut exponent = false;
    while p < b.len() {
        match b[p] {
            b'e' | b'E' if !hex => exponent = true,
            b'p' | b'P' if hex => exponent = true,
            b'0'..=b'9' | b'a'..=b'z' | b'A'..=b'Z' | b'_' => {
                p += 1;
                continue;
            }
            _ => break,
        }
        p += 1;
        if matches!(at(b, p), b'+' | b'-') {
            p += 1;
        }
    }
    (p, exponent)
}

impl<K: Sink> Scan<'_, '_, K> {
    /// A number at `p`, its kind by its prefix and its point: `0..` is a `0` and a range.
    #[inline(always)]
    pub(super) fn number(&mut self, p: usize) -> usize {
        let b = self.b;
        self.prev = P_VALUE;
        let c1 = at(b, p + 1);
        if !(c1.is_ascii_alphanumeric() || matches!(c1, b'.' | b'_')) {
            self.put_hot(p, p + 1, INTEGER);
            return p + 1;
        }
        self.long_number(p, c1)
    }

    /// A number of more than one byte at `p`, `c1` its second.
    #[inline(never)]
    fn long_number(&mut self, p: usize, c1: u8) -> usize {
        let b = self.b;
        let kind = match (b[p], c1) {
            (b'0', b'x') => HEX,
            (b'0', b'o') => OCTAL,
            (b'0', b'b') => BINARY,
            _ => INTEGER,
        };
        let hex = kind == HEX;
        let (mut e, mut float) = digits(b, p + 1, hex || matches!(kind, OCTAL | BINARY));
        if matches!(kind, HEX | INTEGER) && at(b, e) == b'.' {
            let c = at(b, e + 1);
            if if hex {
                c.is_ascii_hexdigit()
            } else {
                c.is_ascii_digit()
            } {
                e = digits(b, e + 1, hex).0;
                float = true;
            }
        }
        let kind = match (float, kind) {
            (true, HEX) => HEX_FLOAT,
            (true, INTEGER) => FLOAT,
            _ => kind,
        };
        self.put(p, e, kind);
        e
    }

    /// A comment at `p`, to the line's end: `///` and `//!` document, `////` doesn't.
    #[inline(always)]
    pub(super) fn comment(&mut self, p: usize) -> usize {
        let b = self.b;
        let n = b.len();
        let doc = match at(b, p + 2) {
            b'!' => true,
            b'/' => at(b, p + 3) != b'/',
            _ => false,
        };
        self.put(p, n, if doc { DOC } else { COMMENT });
        n
    }

    /// What follows a string: a value, or, after `extern "c"`, still the declaration's start.
    #[inline(always)]
    fn after_string(&mut self) {
        if self.prev != P_START || self.top() == super::F_BLOCK {
            self.prev = P_VALUE;
        }
    }

    /// A `"…"` string at `p`, to its quote or the line's end, where Zig ends an open one.
    #[inline(always)]
    pub(super) fn string(&mut self, p: usize) -> usize {
        let b = self.b;
        let n = b.len();
        self.after_string();
        if !SOL && self.top() == F_SQL && self.takes_sql(p + 1) {
            self.ctx = sql::MAIN;
            self.put(p, p + 1, STR_DOUBLE);
            let end = close(b, p + 1);
            self.sql_text(p + 1, end, 0);
            self.ctx = sql::MAIN;
            let e = (end + 1).min(n);
            self.put(end, e, STR_DOUBLE);
            return e;
        }
        let q = if SOL {
            find_in(b, p + 1, n, *b"\"\\")
        } else {
            find_in(b, p + 1, n, *b"\"\\{}")
        };
        if q < n && b[q] == b'"' {
            self.put_hot(p, q + 1, STR_DOUBLE);
            return q + 1;
        }
        self.string_tokens(p, q)
    }

    /// A `"…"` string at `p` with an escape or a brace, the first at `q`.
    #[inline(never)]
    fn string_tokens(&mut self, p: usize, mut q: usize) -> usize {
        let b = self.b;
        let n = b.len();
        let mut at_ = p;
        // whether the string is a format's, asked at its first brace
        let mut format = None;
        while q < n {
            let c = b[q];
            let next = match c {
                b'"' => {
                    self.put(at_, q + 1, STR_DOUBLE);
                    return q + 1;
                }
                b'\\' => {
                    let (e, known) = escape(b, q);
                    self.put(at_, q, STR_DOUBLE);
                    self.put(q, e, STR_DOUBLE + if known { ESCAPE } else { INVALID });
                    at_ = e;
                    e
                }
                _ => {
                    let top = self.top();
                    if *format.get_or_insert_with(|| top == F_FMT || takes_arguments(b, q)) {
                        match self.brace(q, n, at_, STR_DOUBLE) {
                            Some(e) => {
                                at_ = e;
                                e
                            }
                            None => q + 1,
                        }
                    } else {
                        q + 1
                    }
                }
            };
            q = if format == Some(false) {
                find_in(b, next, n, *b"\"\\")
            } else {
                find_in(b, next, n, *b"\"\\{}")
            };
        }
        self.put(at_, n, STR_DOUBLE);
        n
    }

    /// A format string's brace at `q`, the text before it from `from` (of kind `text`): a
    /// placeholder, or a doubled one; where it ends.
    fn brace(&mut self, q: usize, end: usize, from: usize, text: u16) -> Option<usize> {
        let b = self.b;
        let (e, kind) = if q + 1 < end && b[q + 1] == b[q] {
            (q + 2, ESCAPE)
        } else if b[q] == b'{' {
            (placeholder(b, q, end)?, PLACEHOLDER)
        } else {
            return None;
        };
        self.put(from, q, text);
        self.put(q, e, text + kind);
        Some(e)
    }

    /// A character at `p`: `'a'`, `'\n'`, `'\u{1F600}'`, to its quote or the line's end.
    #[inline(always)]
    pub(super) fn character(&mut self, p: usize) -> usize {
        let b = self.b;
        self.prev = P_VALUE;
        if at(b, p + 2) == b'\'' && !matches!(b[p + 1], b'\\' | b'\'') && b[p + 1] < 0x80 {
            self.put_hot(p, p + 3, STR_SINGLE);
            return p + 3;
        }
        self.long_character(p)
    }

    /// A character literal at `p` that is more than one byte between its quotes.
    #[inline(never)]
    fn long_character(&mut self, p: usize) -> usize {
        let b = self.b;
        let n = b.len();
        let (mut from, mut q) = (p, p + 1);
        loop {
            q = find_in(b, q, n, *b"'\\");
            if q >= n {
                self.put(from, n, STR_SINGLE);
                return n;
            }
            if b[q] == b'\'' {
                self.put(from, q + 1, STR_SINGLE);
                return q + 1;
            }
            let (e, known) = escape(b, q);
            self.put(from, q, STR_SINGLE);
            self.put(q, e, STR_SINGLE + if known { ESCAPE } else { INVALID });
            (from, q) = (e, e);
        }
    }

    /// A multiline string's line at `p` (its `\\`), to the line's end: no escape in it.
    #[inline(always)]
    pub(super) fn string_line(&mut self, p: usize) -> usize {
        let n = self.b.len();
        self.after_string();
        if !SOL && matches!(self.top(), F_FMT | F_SQL) {
            self.embedded_line(p);
        } else {
            self.put_hot(p, n, STR_LINE);
        }
        n
    }

    /// A `\\` line at `p` in a call that takes a format string or SQL.
    #[cold]
    #[inline(never)]
    fn embedded_line(&mut self, p: usize) {
        let b = self.b;
        let n = b.len();
        if self.top() == F_SQL {
            let fresh = self.sqls == S_NEW;
            if !self.takes_sql(p + 2) {
                self.put(p, n, STR_LINE);
                return;
            }
            if fresh {
                self.ctx = sql::MAIN;
            }
            self.put(p, p + 2, STR_LINE);
            self.sql_text(p + 2, n, 1);
            return;
        }
        let (mut from, mut q) = (p, p + 2);
        loop {
            q = find_in(b, q, n, *b"{}");
            if q >= n {
                break;
            }
            match self.brace(q, n, from, STR_LINE) {
                Some(e) => (from, q) = (e, e),
                None => q += 1,
            }
        }
        self.put(from, n, STR_LINE);
    }

    /// Whether a SQL call's string whose text starts at `p` is SQL: by how the argument's first
    /// one starts, a blank one asking the next.
    #[cold]
    fn takes_sql(&mut self, p: usize) -> bool {
        if self.sqls == S_NEW && skip_blanks(self.b, p) < self.b.len() {
            self.sqls = if starts_sql(self.b, p) {
                S_SQL
            } else {
                S_OTHER
            };
        }
        self.sqls == S_SQL
    }

    /// SQL's text `b[p..end]` ([`crate::sql`], from context [`Scan::ctx`]) in a `"…"` string
    /// (`kind` 0), its escapes the string's own, or a `\\` line (1), where a line comment ends
    /// with the line.
    #[cold]
    #[inline(never)]
    fn sql_text(&mut self, p: usize, end: usize, kind: usize) {
        let text = [STR_DOUBLE, STR_LINE][kind];
        let host = sql::Embed {
            yields: &YIELDS[kind],
            base: SQL_BASE + (kind * sql::KINDS) as u16,
            text,
        };
        // no token of SQL's runs past the string's end
        let b = &self.b[..end];
        self.sql.is_end = usize::MAX;
        let mut q = p;
        while q < end {
            let c = b[q];
            if kind == 0 && c == b'\\' {
                let (e, known) = escape(b, q);
                let e = e.min(end);
                self.put(q, e, text + if known { ESCAPE } else { INVALID });
                q = e;
                continue;
            }
            self.sql.at = q;
            self.k.close(self.out);
            let r = sql::embedded(b, q, self.ctx, &host, &mut self.sql, self.out);
            self.k.reopen(self.out, 16);
            let Some((e, ctx)) = r else {
                break;
            };
            self.ctx = ctx;
            let e = e.min(end);
            if self.sql.at < e {
                self.put(self.sql.at, e, text);
            }
            q = if e > q {
                e
            } else {
                // no progress: the character is the string's text
                let e = (q + char_len(c)).min(end);
                self.put(q, e, text);
                e
            };
        }
        if kind == 1 {
            // SQL's turn at the line's end, where its line comments end
            self.sql.at = end;
            self.k.close(self.out);
            let r = sql::embedded(b, end, self.ctx, &host, &mut self.sql, self.out);
            self.k.reopen(self.out, 16);
            if let Some((_, ctx)) = r {
                self.ctx = ctx;
            }
            if matches!(self.ctx, sql::DASHES | sql::HASHES) {
                self.ctx = sql::MAIN;
            }
        }
    }
}

/// Whether the string that holds `q` is followed by a tuple or a struct of arguments on its line
/// (`"…", .{`): a format string's, whatever the call.
fn takes_arguments(b: &[u8], q: usize) -> bool {
    let e = skip_blanks(b, close(b, q) + 1);
    if at(b, e) != b',' {
        return false;
    }
    let e = skip_blanks(b, e + 1);
    at(b, e) == b'.' && at(b, e + 1) == b'{'
}
