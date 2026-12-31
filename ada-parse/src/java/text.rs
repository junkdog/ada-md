//! Java's text: strings and text blocks with their escapes, characters, comments, numbers, and the SQL and regexes in
//! strings ([`crate::sql`], [`crate::regex`]).

use super::*;
use crate::trim_end;

/// Where a `\` escape at `p` ends: `\u0041` (any number of `u`s), `\101`, else the `\` and the character after it.
fn escape_end(b: &[u8], p: usize) -> usize {
    match b.get(p + 1) {
        Some(b'u') => {
            let mut q = p + 2;
            while b.get(q) == Some(&b'u') {
                q += 1;
            }
            let hex = b
                .get(q..q + 4)
                .is_some_and(|h| h.iter().all(u8::is_ascii_hexdigit));
            if hex { q + 4 } else { p + 2 }
        }
        Some(&c @ b'0'..=b'7') => {
            // three digits only up to `\377`
            let max = if c <= b'3' { 3 } else { 2 };
            let mut q = p + 2;
            while q < p + 1 + max && matches!(b.get(q), Some(b'0'..=b'7')) {
                q += 1;
            }
            q
        }
        Some(&c) => p + 1 + char_len(c),
        None => p + 1,
    }
    .min(b.len())
}

/// Whether a text block's `"""` ends it at `p`, a quote.
fn block_end(b: &[u8], p: usize) -> bool {
    crate::has_at(b, p, b"\"\"\"")
}

/// Where the string SQL is in ends, from `p` inside it: its quotes, or the line's end.
fn string_end(b: &[u8], mut p: usize, block: bool) -> usize {
    let n = b.len();
    loop {
        p = find_in(b, p, n, *b"\"\\");
        if p >= n {
            return n;
        }
        if b[p] == b'\\' {
            p += 2;
        } else if !block || block_end(b, p) {
            return p;
        } else {
            p += 1;
        }
    }
}

/// The bytes a string's own patterns start on around an embedded language: its end and its escapes.
static YIELDS: [bool; 256] = crate::prim::stops(b"\"\\");

/// Whether the string whose quote opens at `p` is a regex: right after `Pattern.compile(`, `.matches(`,
/// `.replaceAll(`, `.replaceFirst(` or `.split(` (their first argument), or `regexp =` (Bean Validation's
/// `@Pattern(regexp = …)`).
fn regex_string(b: &[u8], p: usize) -> bool {
    let q = trim_end(b, 0, p);
    if q == 0 {
        return false;
    }
    let w = trim_end(b, 0, q - 1);
    // the name's last byte first: most calls end in none of these
    let name: &[u8] = match (b[q - 1], w.checked_sub(1).map(|i| b[i])) {
        (b'(', Some(b'e')) => b"Pattern.compile",
        (b'(', Some(b's')) => b".matches",
        (b'(', Some(b'l')) => b".replaceAll",
        (b'(', Some(b't')) if w >= 6 && b[w - 6] == b'.' => b".split",
        (b'(', Some(b't')) => b".replaceFirst",
        (b'=', Some(b'p')) => b"regexp",
        _ => return false,
    };
    b[..w].ends_with(name)
        && (name[0] == b'.' || w == name.len() || !crate::prim::is_word(b, w - name.len() - 1))
}

impl<K: Sink> Scan<'_, '_, K> {
    /// A `"` at `p`: a string or a text block, its text SQL's or a regex's where the call, annotation or marker around
    /// it says so.
    #[inline(always)]
    pub(super) fn dquote(&mut self, p: usize) -> usize {
        let b = self.b;
        let block = b.get(p + 1) == Some(&b'"') && b.get(p + 2) == Some(&b'"');
        let (n, kind) = if block { (3, TB_BEGIN) } else { (1, DQ_BEGIN) };
        self.put_hot(p, p + n, kind);
        self.prev = P_VALUE;
        if !SOL
            && (p >= self.mark
                || self.meta != 0
                || self.top() == F_SQLCALL
                || p > 0 && matches!(b[p - 1], b'(' | b' '))
            && let Some(e) = self.embedded(p, p + n, block)
        {
            return e;
        }
        self.string(p + n, block)
    }

    /// The text from `s` of the string at `p`, where it is SQL's or a regex's.
    #[inline(never)]
    fn embedded(&mut self, p: usize, s: usize, block: bool) -> Option<usize> {
        let top = self.top();
        let sql = matches!(top, F_SQLCALL | F_ANNOT_SQL)
            || top == F_INIT && self.under(1) == F_ANNOT_SQL
            || p >= self.mark && self.marked_at(p);
        if sql {
            self.mark = NONE;
            self.ctx = sql::MAIN;
            return Some(self.sql_text(s, block));
        }
        (!block && regex_string(self.b, p)).then(|| self.regex_text(s))
    }

    /// Whether the SQL marker still holds at `p`; it's dropped if not.
    #[cold]
    fn marked_at(&mut self, p: usize) -> bool {
        let holds = sql::marker_holds(self.b, self.mark, p);
        if !holds {
            self.mark = NONE;
        }
        holds
    }

    /// Whether the call whose `(` is at `p` takes SQL first ([`sql::jvm_call`]).
    pub(super) fn sql_call(&self, p: usize) -> bool {
        self.callee < p && sql::jvm_call(self.b, self.callee, trim_end(self.b, self.callee, p))
    }

    /// A string's text from `p` and its escapes, to its end quote or the line's end: a `"…"` one ends there, a text
    /// block goes on ([`M_TB`]).
    #[inline(always)]
    pub(super) fn string(&mut self, mut p: usize, block: bool) -> usize {
        let b = self.b;
        let n = b.len();
        let (text, escape, end) = if block {
            (TB, TB_ESCAPE, TB_END)
        } else {
            (DQ, DQ_ESCAPE, DQ_END)
        };
        self.mode = M_CODE;
        loop {
            let mut q = find_in(b, p, n, *b"\"\\");
            while block && q < n && b[q] == b'"' && !block_end(b, q) {
                q = find_in(b, q + 1, n, *b"\"\\");
            }
            self.put_hot(p, q.min(n), text);
            if q >= n {
                if block {
                    self.mode = M_TB;
                }
                return n;
            }
            if b[q] == b'"' {
                let k = if block { 3 } else { 1 };
                self.put_hot(q, q + k, end);
                return q + k;
            }
            p = escape_end(b, q);
            self.put(q, p, escape);
        }
    }

    /// A regex's string from `p` ([`crate::regex`], Java's dialect): the string's own patterns first (its end, an escape
    /// but `\\`, which is the regex's), the regex's between, to the string's end or the line's.
    #[cold]
    #[inline(never)]
    fn regex_text(&mut self, p: usize) -> usize {
        let b = self.b;
        let n = b.len();
        let text = DQ | self.meta;
        let host = regex::Embed {
            dialect: regex::Dialect::Java,
            cooked: true,
            yields: &YIELDS,
            stop: |b, p, _| b[p] == b'"',
            arg: 0,
            escape: regex::java_escape,
            top_only: false,
            continues: false,
            base: W_RE | self.meta,
            text,
        };
        let (mut at, mut q, mut state) = (p, p, 0);
        while q < n {
            let c = b[q];
            if c == b'"' {
                self.put(at, q, DQ);
                self.put(q, q + 1, DQ_END);
                return q + 1;
            }
            if c == b'\\' && b.get(q + 1) != Some(&b'\\') {
                let e = escape_end(b, q);
                self.put(at, q, DQ);
                self.put(q, e, DQ_ESCAPE);
                (q, at) = (e, e);
                continue;
            }
            self.k.close(self.out);
            let r = regex::embedded(b, q, state, &host, &mut at, self.out);
            self.k.reopen(self.out, 16);
            let Some((e, st)) = r else {
                break;
            };
            state = st;
            q = if e > q { e } else { q + char_len(c) };
        }
        self.put(at, n, DQ);
        n
    }

    /// A SQL string's text from `p` ([`crate::sql`], in context [`Scan::ctx`]): the string's end and its escapes first,
    /// SQL's between, the line cut at the string's end so that no SQL token runs past it; at the line's end a text block
    /// goes on ([`M_TB_SQL`]).
    #[cold]
    #[inline(never)]
    pub(super) fn sql_text(&mut self, p: usize, block: bool) -> usize {
        let b = self.b;
        let n = b.len();
        let (text, escape, base) = if block {
            (TB, TB_ESCAPE, W_SQL_TB)
        } else {
            (DQ, DQ_ESCAPE, W_SQL)
        };
        let host = sql::Embed {
            yields: &YIELDS,
            base: base | self.meta,
            text: text | self.meta,
        };
        let mut keep = sql::Embedded {
            is_end: usize::MAX,
            at: 0,
        };
        let end = string_end(b, p, block);
        let line = &b[..end];
        let mut q = p;
        while q < end {
            let c = b[q];
            if c == b'\\' {
                let e = escape_end(b, q).min(end);
                self.put(q, e, escape);
                q = e;
                continue;
            }
            keep.at = q;
            self.k.close(self.out);
            let r = sql::embedded(line, q, self.ctx, &host, &mut keep, self.out);
            self.k.reopen(self.out, 16);
            let Some((e, ctx)) = r else {
                break;
            };
            self.ctx = ctx;
            let mut e = e.min(end);
            if e <= q {
                // no progress: the character is the string's text
                e = (q + char_len(c)).min(end);
            }
            if keep.at < e {
                self.put(keep.at.max(q), e, text);
            }
            q = e;
        }
        self.mode = M_CODE;
        if end < n {
            let (k, kind) = if block { (3, TB_END) } else { (1, DQ_END) };
            self.put(end, end + k, kind);
            self.ctx = 0;
            return end + k;
        }
        if block {
            // SQL's turn at the line's end, where its line comments end
            keep.at = n;
            self.k.close(self.out);
            let r = sql::embedded(b, n, self.ctx, &host, &mut keep, self.out);
            self.k.reopen(self.out, 16);
            if let Some((_, ctx)) = r {
                self.ctx = ctx;
            }
            if matches!(self.ctx, sql::DASHES | sql::HASHES) {
                self.ctx = sql::MAIN;
            }
            self.mode = M_TB_SQL;
        } else {
            self.ctx = 0;
        }
        n
    }

    /// A character at `p` (`'`): to its closing `'` past escapes, or the line's end.
    #[inline(never)]
    pub(super) fn char_literal(&mut self, p: usize) -> usize {
        let b = self.b;
        let n = b.len();
        self.put(p, p + 1, SQ_BEGIN);
        self.prev = P_VALUE;
        let mut at = p + 1;
        loop {
            let q = find_in(b, at, n, *b"'\\");
            self.put(at, q.min(n), SQ);
            if q >= n {
                return n;
            }
            if b[q] == b'\'' {
                self.put(q, q + 1, SQ_END);
                return q + 1;
            }
            at = escape_end(b, q);
            self.put(q, at, SQ_ESCAPE);
        }
    }

    /// `//` at `p`: a comment to the line's end; `// language=SQL` marks the next string.
    #[inline(always)]
    pub(super) fn line_comment(&mut self, p: usize) -> usize {
        let b = self.b;
        let n = b.len();
        self.put_hot(p, p + 2, LINE_MARK);
        self.put_hot(p + 2, n, LINE_TEXT);
        if !SOL && sql::marker_comment(b, p + 2) {
            self.mark = n;
        }
        n
    }

    /// `/*` at `p`: Javadoc, or a comment; `/* language=SQL */` marks the next string.
    #[inline(never)]
    pub(super) fn comment_open(&mut self, p: usize) -> usize {
        let b = self.b;
        if b.get(p + 2) == Some(&b'*') {
            if b.get(p + 3) == Some(&b'/') {
                self.put(p, p + 4, EMPTY_COMMENT);
                return p + 4;
            }
            return self.javadoc_open(p);
        }
        if !SOL && sql::marker_comment(b, p + 2) {
            self.mark = b[p + 2..]
                .windows(2)
                .position(|w| w == b"*/")
                .map_or(b.len(), |i| p + 4 + i);
        }
        self.put(p, p + 2, BLOCK_MARK);
        self.comment(p + 2)
    }

    /// A comment's text from `p`: where the code goes on, or the line's end ([`M_COMMENT`]).
    pub(super) fn comment(&mut self, p: usize) -> usize {
        let b = self.b;
        let n = b.len();
        let mut q = p;
        loop {
            q = find_in(b, q, n, *b"*");
            if q >= n {
                self.put(p, n, BLOCK_TEXT);
                self.mode = M_COMMENT;
                return n;
            }
            if b.get(q + 1) == Some(&b'/') {
                self.put(p, q, BLOCK_TEXT);
                self.put(q, q + 2, BLOCK_MARK);
                self.mode = M_CODE;
                return q + 2;
            }
            q += 1;
        }
    }

    /// A number at `p` (a digit, or `.` before one).
    #[inline(always)]
    pub(super) fn number(&mut self, p: usize) -> usize {
        let b = self.b;
        self.prev = P_VALUE;
        // most are a digit or two
        let mut e = p + usize::from(b[p] != b'.');
        while e < b.len() && b[e].is_ascii_digit() {
            e += 1;
        }
        let more = b
            .get(e)
            .is_some_and(|&c| c == b'.' || matches!(ACT[usize::from(c)], A_NAME));
        if more || b[p] == b'.' || b[p] == b'0' && e > p + 1 {
            return self.number_rest(p);
        }
        self.put_hot(p, e, DEC);
        e
    }

    /// Java's other numbers: `0x1FL`, `0b1`, `017`, `1_000`, `1.5e-3f`, `.5`, `0x1.8p3`; what no number has after one
    /// is a name's.
    #[inline(never)]
    fn number_rest(&mut self, p: usize) -> usize {
        let b = self.b;
        let n = b.len();
        let run = |mut i: usize, ok: fn(&u8) -> bool| {
            while i < n && (ok(&b[i]) || b[i] == b'_') {
                i += 1;
            }
            i
        };
        let base = b.get(p + 1).map_or(0, |c| c | 0x20);
        if b[p] == b'0' && matches!(base, b'x' | b'b') {
            let hex = base == b'x';
            let digit: fn(&u8) -> bool = if hex {
                u8::is_ascii_hexdigit
            } else {
                |c| matches!(c, b'0' | b'1')
            };
            let mut e = run(p + 2, digit);
            let dot = hex
                && b.get(e) == Some(&b'.')
                && b.get(e + 1)
                    .is_some_and(|c| digit(c) || matches!(c, b'p' | b'P'));
            if dot || hex && matches!(b.get(e), Some(b'p' | b'P')) {
                self.put(p, p + 2, HEX_FLOAT_PREFIX);
                self.put(p + 2, e, HEX_FLOAT);
                if dot {
                    self.put(e, e + 1, HEX_FLOAT_DOT);
                    let f = run(e + 1, digit);
                    self.put(e + 1, f, HEX_FLOAT);
                    e = f;
                }
                let x = self.exponent(e, b'p');
                self.put(e, x, HEX_FLOAT);
                return self.suffix(x, b"fFdD", HEX_FLOAT);
            }
            let (prefix, kind, suffix) = if hex {
                (HEX_PREFIX, HEX, HEX_SUFFIX)
            } else {
                (BIN_PREFIX, BIN, BIN_SUFFIX)
            };
            self.put(p, p + 2, prefix);
            self.put(p + 2, e, kind);
            return self.suffix(e, b"lL", suffix);
        }
        let mut e = run(p, u8::is_ascii_digit);
        let dot = b.get(e) == Some(&b'.')
            && !b.get(e + 1).is_some_and(|&c| {
                c == b'.'
                    || c == b'_'
                    || c.is_ascii_alphabetic() && !matches!(c | 0x20, b'e' | b'f' | b'd')
            });
        let float = dot || matches!(b.get(e), Some(b'e' | b'E' | b'f' | b'F' | b'd' | b'D'));
        if float {
            self.put(p, e, FLOAT);
            if dot {
                self.put(e, e + 1, FLOAT_DOT);
                let f = run(e + 1, u8::is_ascii_digit);
                self.put(e + 1, f, FLOAT);
                e = f;
            }
            let x = self.exponent(e, b'e');
            self.put(e, x, FLOAT);
            return self.suffix(x, b"fFdD", FLOAT_SUFFIX);
        }
        if b[p] == b'0' && e > p + 1 {
            self.put(p, p + 1, OCT_PREFIX);
            let mut q = p + 1;
            while q < e && !matches!(b[q], b'8' | b'9') {
                q += 1;
            }
            self.put(p + 1, q, OCT);
            self.put(q, e, OCT_INVALID);
            return self.suffix(e, b"lL", OCT_SUFFIX);
        }
        self.put(p, e, DEC);
        self.suffix(e, b"lL", DEC_SUFFIX)
    }

    /// Where an exponent at `e` (`mark` in either case, a sign, digits) ends; `e` for none.
    fn exponent(&self, e: usize, mark: u8) -> usize {
        let b = self.b;
        if b.get(e).is_none_or(|c| c | 0x20 != mark) {
            return e;
        }
        let s = e + 1 + usize::from(matches!(b.get(e + 1), Some(b'+' | b'-')));
        let mut q = s;
        while b.get(q).is_some_and(|c| c.is_ascii_digit() || *c == b'_') {
            q += 1;
        }
        if q == s { e } else { q }
    }

    /// A number's suffix at `e`, one of `set`, as `kind`: where the number ends.
    fn suffix(&mut self, e: usize, set: &[u8], kind: u16) -> usize {
        if self.b.get(e).is_some_and(|c| set.contains(c)) {
            self.put(e, e + 1, kind);
            return e + 1;
        }
        e
    }
}
