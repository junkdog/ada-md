//! R's text: strings (cooked and raw, a regex's or SQL's text in them), comments (sections,
//! roxygen's), numbers.

use super::{
    ALL, BEGIN, COMMENT, COMMENT_MARK, DECIMAL, E_CPP, E_CSS, E_GUEST, E_HTML, E_ICU, E_JS, E_PCRE,
    E_SQL, E_TRE, END, ESCAPE, F_EMBED, FLOAT, FLOAT_HEX, GUEST, HEX_MARK, IMAG, IMAG_HEX,
    IMAG_SUFFIX, INT, INT_HEX, INT_HEX_MARK, INT_HEX_SUFFIX, INT_SUFFIX, M_CODE, M_STR, NO_GUEST,
    ON, P_NONE, RE_BASE, ROXY, ROXY_MARK, ROXY_PARAM, ROXY_TAG, SECTION, SOL, SQL_BASE, STR_DEF,
    Scan, defines, embed_of, is_name_byte, name_run, skip_blanks, str_leaf,
};
use crate::State;
use crate::emit::{Side, Sink};
use crate::prim::{char_len, find_in, stops};
use crate::regex;
use crate::sql;

// A string's kind (`sk`): its quote, raw or not and the bracket a raw one closes with, what its
// text is.
/// `"` (else `'`).
const K_DQ: u8 = 1;
/// `r"(…)"`: no escape, closed by its bracket, its dashes and its quote.
const K_RAW: u8 = 2;
/// A raw string's bracket, [`CLOSERS`]' index, from this bit.
const K_BRACKET: u32 = 2;
/// `super::E_*`, from this bit.
const K_EMBED: u32 = 4;
/// The bits below it: R's own.
const K_HOST: u8 = (1 << K_EMBED) - 1;

/// What closes a raw string opened by `(`, `[`, `{` or `|` (R's tokenizer takes the bar too).
const CLOSERS: [u8; 4] = *b")]}|";

/// The quote of a string of kind `sk`.
#[inline(always)]
const fn quote_of(sk: u8) -> u8 {
    if sk & K_DQ != 0 { b'"' } else { b'\'' }
}

/// The text leaf of a string of kind `sk`.
#[inline(always)]
const fn leaf_of(sk: u8) -> u16 {
    str_leaf(sk & K_DQ != 0)
}

/// The kind of a guest's string as [`Scan::save_guest`] keeps it, 7 bits: its quote, raw or not,
/// its bracket, and which guest's.
pub(super) const fn guest_kind_bits(sk: u8) -> u8 {
    sk & K_HOST | ((sk >> K_EMBED) - E_GUEST) << K_EMBED
}

/// [`guest_kind_bits`]' string's kind, of the word's bits from there.
pub(super) const fn guest_kind(bits: u8) -> u8 {
    (bits & 0x7f) + (E_GUEST << K_EMBED)
}

/// The language of a guest's code `e`.
fn guest_lang(e: u8) -> crate::Lang {
    match e {
        E_CPP => crate::Lang::Cpp,
        E_HTML => crate::Lang::Html,
        E_JS => crate::Lang::JavaScript,
        E_CSS => crate::Lang::Css,
        _ => crate::Lang::Scss,
    }
}

/// How many of at most `most` bytes from `p` are `ok`.
#[inline(always)]
fn count(b: &[u8], p: usize, most: usize, ok: fn(&u8) -> bool) -> usize {
    b[p.min(b.len())..]
        .iter()
        .take(most)
        .take_while(|&c| ok(c))
        .count()
}

/// Where R's escape at `q` (a `\`) ends: `\x` and one or two hex digits, `\u` and one to four,
/// `\U` and one to eight, bare or in braces, one to three octal digits, else the `\` and the
/// character after it.
fn escape_end(b: &[u8], q: usize) -> usize {
    let Some(&c) = b.get(q + 1) else {
        return q + 1;
    };
    let most = match c {
        b'0'..=b'7' => return q + 1 + count(b, q + 1, 3, |c| matches!(c, b'0'..=b'7')),
        b'x' => 2,
        b'u' => 4,
        b'U' => 8,
        _ => return (q + 1 + char_len(c)).min(b.len()),
    };
    let brace = usize::from(c != b'x' && b.get(q + 2) == Some(&b'{'));
    let k = count(b, q + 2 + brace, most, u8::is_ascii_hexdigit);
    let e = q + 2 + brace + k;
    if k == 0 || (brace == 1 && b.get(e) != Some(&b'}')) {
        return q + 2;
    }
    e + brace
}

/// Where the text of a cooked string in `quote` from `p` ends on the line, past its escapes: its
/// quote's place (`true`), or the line's end (`false`).
fn string_end(b: &[u8], mut p: usize, quote: u8) -> (usize, bool) {
    let n = b.len();
    loop {
        let q = find_in(b, p, n, [quote, b'\\']);
        if q >= n {
            return (n, false);
        }
        if b[q] == quote {
            return (q, true);
        }
        p = escape_end(b, q);
    }
}

/// Which engine reads the regex of a base call whose `(` is at `q`: TRE, Perl's where an
/// argument of its own says `perl = TRUE`, `None` with `fixed = TRUE`. Only what the line holds
/// is read, and no more than a call's worth of it.
pub(super) fn engine(b: &[u8], q: usize) -> Option<u8> {
    let n = b.len().min(q + 512);
    let b = &b[..n];
    let mut e = E_TRE;
    let mut depth = 0u32;
    let mut p = q;
    while p < n {
        match b[p] {
            b'(' | b'[' | b'{' => depth += 1,
            b')' | b']' | b'}' => {
                depth -= 1;
                if depth == 0 {
                    break;
                }
            }
            c @ (b'"' | b'\'' | b'`') => {
                p = string_end(b, p + 1, c).0;
            }
            b'#' => break,
            b'p' | b'f' if depth == 1 && !is_name_byte(b[p - 1]) => {
                let w = name_run(b, p);
                let v = skip_blanks(b, w);
                let perl = &b[p..w] == b"perl";
                if (perl || &b[p..w] == b"fixed") && b.get(v) == Some(&b'=') {
                    let v = skip_blanks(b, v + 1);
                    if matches!(&b[v..name_run(b, v)], b"TRUE" | b"T") {
                        if !perl {
                            return None;
                        }
                        e = E_PCRE;
                    }
                }
                p = w;
                continue;
            }
            _ => {}
        }
        p += 1;
    }
    Some(e)
}

/// The bytes a cooked string's own patterns start on inside its text: its escapes'.
static COOKED: [bool; 256] = stops(b"\\");
/// None: a raw string's.
static RAW: [bool; 256] = stops(b"");

impl<K: Sink> Scan<'_, '_, K> {
    /// What a string opened where the scan stands holds, by the call whose argument it is:
    /// its bits of the string's kind.
    #[inline(always)]
    fn embed_here(&self) -> u8 {
        let f = self.top();
        if f < F_EMBED || SOL {
            return 0;
        }
        let (e, args) = embed_of(f);
        if matches!(args, ON | ALL) {
            e << K_EMBED
        } else {
            0
        }
    }

    /// A cooked string at `p`, its quote.
    #[inline(always)]
    pub(super) fn string(&mut self, p: usize, q: usize) -> usize {
        let sk = (u8::from(self.b[q] == b'"') * K_DQ) | self.embed_here();
        self.prev = P_NONE;
        self.put_hot(p, q + 1, leaf_of(sk) + BEGIN);
        self.ctx = 0;
        if sk >> K_EMBED != 0 {
            return self.embedded_body(sk, q + 1);
        }
        self.body(sk, q + 1, true)
    }

    /// A raw string at `p`, its `r` or `R` before a quote: `None` where no bracket opens it.
    #[cold]
    #[inline(never)]
    pub(super) fn raw_string(&mut self, p: usize) -> Option<usize> {
        let b = self.b;
        if SOL {
            return None;
        }
        let dashes = count(b, p + 2, usize::MAX, |&c| c == b'-');
        let o = p + 2 + dashes;
        let bracket = match b.get(o)? {
            b'(' => 0,
            b'[' => 1,
            b'{' => 2,
            b'|' => 3,
            _ => return None,
        };
        let quote = u8::from(b[p + 1] == b'"') * K_DQ;
        let sk = quote | K_RAW | (bracket << K_BRACKET) | self.embed_here();
        self.prev = P_NONE;
        self.ctx = 0;
        self.dashes = dashes.min(255) as u8;
        self.put(p, o + 1, leaf_of(sk) + BEGIN);
        Some(self.raw_body(sk, o + 1))
    }

    /// A string's rest at a line's start ([`M_STR`]).
    #[cold]
    #[inline(never)]
    pub(super) fn string_rest(&mut self) -> usize {
        let sk = self.sk;
        self.mode = M_CODE;
        self.sk = 0;
        if sk & K_RAW != 0 {
            self.raw_body(sk, 0)
        } else if sk >> K_EMBED != 0 {
            self.embedded_body(sk, 0)
        } else {
            self.body(sk, 0, false)
        }
    }

    /// A string of kind `sk` that the line ends in: it goes on.
    #[inline(always)]
    fn open_at_end(&mut self, sk: u8) -> usize {
        self.mode = M_STR;
        self.sk = sk;
        self.b.len()
    }

    /// A cooked string's text from `p`: its escapes, to its quote; `fresh` one opened right
    /// before `p`, which may be a name a function is assigned to.
    #[inline(always)]
    fn body(&mut self, sk: u8, p: usize, fresh: bool) -> usize {
        let b = self.b;
        let n = b.len();
        let text = leaf_of(sk);
        let quote = quote_of(sk);
        let mut at = p;
        loop {
            let q = find_in(b, at, n, [quote, b'\\']);
            if q >= n {
                self.put_hot(at, n, text);
                return self.open_at_end(sk);
            }
            if b[q] == quote {
                let a = skip_blanks(b, q + 1);
                let name = fresh
                    && !SOL
                    && at == p
                    && q > p
                    && matches!(b.get(a), Some(b'<' | b'='))
                    && defines(b, a);
                let kind = if name {
                    STR_DEF + u16::from(sk & K_DQ)
                } else {
                    text
                };
                self.put_hot(at, q, kind);
                self.put_hot(q, q + 1, text + END);
                return q + 1;
            }
            let e = escape_end(b, q);
            self.put_hot(at, q, text);
            self.put(q, e, text + ESCAPE);
            at = e;
        }
    }

    /// A raw string's text from `p`, to its bracket, [`Scan::dashes`] dashes and quote.
    fn raw_body(&mut self, sk: u8, p: usize) -> usize {
        let b = self.b;
        let n = b.len();
        let text = leaf_of(sk);
        let close = CLOSERS[usize::from(sk >> K_BRACKET & 3)];
        let dashes = usize::from(self.dashes);
        let mut q = p;
        let end = loop {
            q = find_in(b, q, n, [close]);
            if q >= n {
                break n;
            }
            let d = count(b, q + 1, dashes, |&c| c == b'-');
            if d == dashes && b.get(q + 1 + d) == Some(&quote_of(sk)) {
                break q;
            }
            q += 1;
        };
        let sk = self.guest_kept(sk, p, end, end < n);
        self.embedded_text(sk, p, end);
        if end >= n {
            return self.line_end(sk);
        }
        let e = end + 2 + dashes;
        self.put(end, e, text + END);
        self.ctx = 0;
        self.guest = NO_GUEST;
        self.dashes = 0;
        e
    }

    /// A cooked SQL, regex or guest's string's text from `p`, to its quote.
    #[cold]
    #[inline(never)]
    fn embedded_body(&mut self, sk: u8, p: usize) -> usize {
        let (end, closed) = string_end(self.b, p, quote_of(sk));
        let sk = self.guest_kept(sk, p, end, closed);
        self.embedded_text(sk, p, end);
        if !closed {
            return self.line_end(sk);
        }
        self.put(end, end + 1, leaf_of(sk) + END);
        self.ctx = 0;
        self.guest = NO_GUEST;
        end + 1
    }

    /// A string's text `b[p..end]`, as what it holds.
    fn embedded_text(&mut self, sk: u8, p: usize, end: usize) {
        match sk >> K_EMBED {
            0 if sk & K_RAW != 0 => self.put(p, end, leaf_of(sk)),
            E_SQL => self.sql_text(sk, p, end),
            0 | E_GUEST.. => self.guest_text(sk, p, end),
            e => self.regex_text(sk, e, p, end),
        }
    }

    /// The kind of the string of kind `sk` whose text on the line is `b[p..end]`, `closed` there
    /// or not: where a call takes a guest's code and the string opens here, the guest's if it
    /// goes on over lines (and R's fields fit beside the guest's state) or looks like code, else
    /// R's own: a path, a URL, a class's name.
    fn guest_kept(&mut self, sk: u8, p: usize, end: usize, closed: bool) -> u8 {
        let e = sk >> K_EMBED;
        if e < E_GUEST || self.guest != NO_GUEST {
            return sk;
        }
        let its = if closed {
            self.b[p..end]
                .iter()
                .any(|&c| c == b'<' || (e != E_HTML && matches!(c, b'(' | b'{' | b';')))
        } else {
            self.guest_fits()
        };
        if !its {
            return sk & K_HOST;
        }
        self.guest = GUEST;
        self.gst = State::default();
        sk
    }

    /// A cooked string's text `b[p..end]`, its escapes found, or where a guest's string is open
    /// ([`Scan::guest`], X-197), raw or not, the guest's: on the run sink its runs by its own
    /// rules ([`crate::guest`]), R's escapes written among them; on the span sink, or where the
    /// rules keep no guest's, R's reading, the guest lexed for its state alone.
    #[cold]
    #[inline(never)]
    fn guest_text(&mut self, sk: u8, p: usize, end: usize) {
        let b = &self.b[..end];
        let text = leaf_of(sk);
        let mut g = crate::guest::take();
        let m = self.k.mark(self.out);
        let mut at = p;
        loop {
            // a raw string has none
            let q = if sk & K_RAW == 0 {
                find_in(b, at, end, *b"\\")
            } else {
                end
            };
            if q >= end {
                break;
            }
            let e = escape_end(b, q);
            self.put(at, q, text);
            self.put(q, e, text + ESCAPE);
            g.isl.push((q as u32, e as u32));
            at = e;
        }
        self.put(at, end, text);
        if self.guest != NO_GUEST {
            let mut st = self.gst;
            let lang = guest_lang(sk >> K_EMBED);
            if g.lex(&mut self.k, self.out.0, lang, (b, p), &mut st) {
                self.k.undo(self.out, m);
                let mut at = p;
                for i in 0..g.isl.len() {
                    let (q, e) = (g.isl[i].0 as usize, g.isl[i].1 as usize);
                    self.k
                        .side_write(&mut self.out, &mut g.side, at, q, 0, Side::NO_GAP);
                    self.put(q, e, text + ESCAPE);
                    at = e;
                }
                self.k
                    .side_write(&mut self.out, &mut g.side, at, end, 0, Side::NO_GAP);
            }
            self.guest_after(st);
        }
        g.put_back();
    }

    /// The line's end in a raw or an embedded string of kind `sk`: it goes on, a SQL line
    /// comment in it ended.
    fn line_end(&mut self, sk: u8) -> usize {
        let b = self.b;
        let n = b.len();
        if sk >> K_EMBED == E_SQL {
            let host = sql_host(sk);
            self.sql.at = n;
            self.k.close(self.out);
            let r = sql::embedded(b, n, self.ctx, &host, &mut self.sql, self.out);
            self.k.reopen(self.out, 16);
            if let Some((_, ctx)) = r {
                self.ctx = ctx;
            }
            if matches!(self.ctx, sql::DASHES | sql::HASHES) {
                self.ctx = sql::MAIN;
            }
        }
        self.open_at_end(sk)
    }

    /// R's own escape at `q` in a string of kind `sk` whose text ends at `end`, the text before
    /// it from `at` written with it: where it ends; `None` where there's none (in a regex, `\\`
    /// is the regex's `\`).
    fn own_escape(&mut self, sk: u8, at: usize, q: usize, end: usize) -> Option<usize> {
        let b = self.b;
        let regex = sk >> K_EMBED != E_SQL;
        if sk & K_RAW != 0 || b[q] != b'\\' || (regex && b.get(q + 1) == Some(&b'\\')) {
            return None;
        }
        let e = escape_end(b, q).min(end);
        self.put(at, q, leaf_of(sk));
        self.put(q, e, leaf_of(sk) + ESCAPE);
        Some(e)
    }

    /// A regex's text `b[p..end]` ([`crate::regex`], `e`'s dialect), the string's own escapes
    /// among it.
    fn regex_text(&mut self, sk: u8, e: u8, p: usize, end: usize) {
        let b = self.b;
        let line = &b[..end];
        let text = leaf_of(sk);
        let cooked = sk & K_RAW == 0;
        let embed = regex::Embed {
            dialect: match e {
                E_PCRE => regex::Dialect::Perl,
                // ICU's syntax is what Swift's is built on
                E_ICU => regex::Dialect::Swift,
                _ => regex::Dialect::Tre,
            },
            cooked,
            yields: if cooked { &COOKED } else { &RAW },
            stop: |_, _, _| false,
            arg: 0,
            escape: escape_end,
            top_only: false,
            continues: false,
            base: RE_BASE + u16::from(sk & K_DQ) * regex::KINDS as u16,
            text,
        };
        let mut at = p;
        let mut q = p;
        while q < end {
            if let Some(e) = self.own_escape(sk, at, q, end) {
                (q, at) = (e, e);
                continue;
            }
            self.k.close(self.out);
            let r = regex::embedded(line, q, self.ctx, &embed, &mut at, self.out);
            self.k.reopen(self.out, 16);
            let Some((e, st)) = r else {
                break;
            };
            self.ctx = st;
            q = if e > q { e } else { q + char_len(b[q]) };
        }
        self.put(at, end, text);
    }

    /// SQL's text `b[p..end]` ([`crate::sql`], in context [`Scan::ctx`]), the string's own
    /// escapes among it.
    fn sql_text(&mut self, sk: u8, p: usize, end: usize) {
        let b = self.b;
        let line = &b[..end];
        let text = leaf_of(sk);
        let host = sql_host(sk);
        self.sql.is_end = usize::MAX;
        let mut q = p;
        while q < end {
            if let Some(e) = self.own_escape(sk, q, q, end) {
                q = e;
                continue;
            }
            self.sql.at = q;
            self.k.close(self.out);
            let r = sql::embedded(line, q, self.ctx, &host, &mut self.sql, self.out);
            self.k.reopen(self.out, 16);
            let Some((e, ctx)) = r else {
                self.put(self.sql.at.max(q), end, text);
                break;
            };
            self.ctx = ctx;
            let e = e.min(end);
            if self.sql.at < e {
                self.put(self.sql.at, e, text);
            }
            if e > q {
                q = e;
            } else {
                // no progress: the character is the string's text
                let e = (q + char_len(b[q])).min(end);
                self.put(q, e, text);
                q = e;
            }
        }
    }

    /// `#` at `p`: a comment to the line's end; a section's title where it has the line alone and
    /// ends in four or more `-`, `=` or `#` (RStudio's rule), roxygen's where it starts `#'`.
    #[inline(always)]
    pub(super) fn comment(&mut self, p: usize) -> usize {
        let b = self.b;
        let n = b.len();
        if b.get(p + 1) == Some(&b'\'') && skip_blanks(b, 0) == p {
            self.roxygen(p);
            return n;
        }
        let mut e = p + 1;
        while e < n && b[e] == b'#' {
            e += 1;
        }
        self.put_hot(p, e, COMMENT_MARK);
        if !SOL
            && n >= e + 5
            && matches!(b[n - 1], b'-' | b'=' | b'#' | b' ' | b'\t' | b'\r')
            && let Some((s, t)) = section(b, p, e)
        {
            self.put(e, s, COMMENT);
            self.put(s, t, SECTION);
            self.put(t, n, COMMENT);
            return n;
        }
        self.put_hot(e, n, COMMENT);
        n
    }

    /// A `#'` line from `p`: roxygen's text, its tag where the text starts with one, the names
    /// `@param`, `@field` and `@slot` document (`@param x,y`).
    #[inline(never)]
    fn roxygen(&mut self, p: usize) {
        let b = self.b;
        let n = b.len();
        self.put(p, p + 2, ROXY_MARK);
        let t = skip_blanks(b, p + 2);
        let e = t + 1 + count(b, t + 1, usize::MAX, u8::is_ascii_alphanumeric);
        if SOL || b.get(t) != Some(&b'@') || e == t + 1 {
            self.put(p + 2, n, ROXY);
            return;
        }
        self.put(p + 2, t, ROXY);
        self.put(t, e, ROXY_TAG);
        let mut at = e;
        if matches!(&b[t + 1..e], b"param" | b"field" | b"slot") {
            loop {
                let s = skip_blanks(b, at);
                let f = match b.get(s) {
                    Some(b'`') => {
                        let c = find_in(b, s + 1, n, *b"`");
                        if c >= n {
                            break;
                        }
                        c + 1
                    }
                    Some(&c) if is_name_byte(c) => name_run(b, s + 1),
                    _ => break,
                };
                self.put(at, s, ROXY);
                self.put(s, f, ROXY_PARAM);
                at = f;
                let c = skip_blanks(b, f);
                if b.get(c) != Some(&b',') {
                    break;
                }
                self.put(at, c + 1, ROXY);
                at = c + 1;
            }
        }
        self.put(at, n, ROXY);
    }

    /// A number at `p` (a digit, or the `.` before one): decimal or hex, with a fraction and an
    /// exponent, `L` an integer's and `i` an imaginary one's.
    #[inline(always)]
    pub(super) fn number(&mut self, p: usize) -> usize {
        let b = self.b;
        self.prev = P_NONE;
        if b[p] == b'0'
            && matches!(b.get(p + 1), Some(b'x' | b'X'))
            && b.get(p + 2).is_some_and(u8::is_ascii_hexdigit)
        {
            return self.hex(p);
        }
        let digits = |mut e: usize| {
            while e < b.len() && b[e].is_ascii_digit() {
                e += 1;
            }
            e
        };
        let dot = digits(p);
        let mut e = dot;
        if b.get(dot) == Some(&b'.') {
            e = digits(dot + 1);
        }
        e = exponent(b, e, b'e');
        let (kind, suffix) = match b.get(e) {
            Some(b'L') => (INT, INT_SUFFIX),
            Some(b'i') => (IMAG, IMAG_SUFFIX),
            _ => (FLOAT, 0),
        };
        if b.get(dot) == Some(&b'.') {
            self.put(p, dot, kind);
            self.put(dot, dot + 1, DECIMAL);
            self.put(dot + 1, e, kind);
        } else {
            self.put_hot(p, e, kind);
        }
        if suffix != 0 {
            self.put(e, e + 1, suffix);
            e += 1;
        }
        e
    }

    /// A hex number at `p`, its `0x`.
    #[cold]
    #[inline(never)]
    fn hex(&mut self, p: usize) -> usize {
        let b = self.b;
        let digits = |e: usize| e + count(b, e, usize::MAX, u8::is_ascii_hexdigit);
        let mut e = digits(p + 2);
        if b.get(e) == Some(&b'.') {
            e = digits(e + 1);
        }
        e = exponent(b, e, b'p');
        let (mark, kind, suffix) = match b.get(e) {
            Some(b'L') => (INT_HEX_MARK, INT_HEX, INT_HEX_SUFFIX),
            Some(b'i') => (HEX_MARK, IMAG_HEX, IMAG_SUFFIX),
            _ => (HEX_MARK, FLOAT_HEX, 0),
        };
        self.put(p, p + 2, mark);
        self.put(p + 2, e, kind);
        if suffix != 0 {
            self.put(e, e + 1, suffix);
            e += 1;
        }
        e
    }
}

/// What the SQL scanner is given of a string of kind `sk`.
fn sql_host(sk: u8) -> sql::Embed<'static> {
    sql::Embed {
        yields: if sk & K_RAW == 0 { &COOKED } else { &RAW },
        base: SQL_BASE + u16::from(sk & K_DQ) * sql::KINDS as u16,
        text: leaf_of(sk),
    }
}

/// Where a number's exponent at `e` ends (`mark` its letter, in either case), `e` where it has
/// none.
#[inline(always)]
fn exponent(b: &[u8], e: usize, mark: u8) -> usize {
    if b.get(e).is_none_or(|c| c | 0x20 != mark) {
        return e;
    }
    let d = e + 1 + usize::from(matches!(b.get(e + 1), Some(b'+' | b'-')));
    let k = count(b, d, usize::MAX, u8::is_ascii_digit);
    if k == 0 { e } else { d + k }
}

/// The title of the section that the comment at `p`, its text from `e`, names, where it's the
/// line's first token and its text ends in four or more of one of `-`, `=`, `#`: a rule alone has
/// none.
#[cold]
#[inline(never)]
fn section(b: &[u8], p: usize, e: usize) -> Option<(usize, usize)> {
    if skip_blanks(b, 0) != p {
        return None;
    }
    let blank = |c: u8| matches!(c, b' ' | b'\t' | b'\r');
    let back = |mut t: usize, ok: &dyn Fn(u8) -> bool| {
        while t > e && ok(b[t - 1]) {
            t -= 1;
        }
        t
    };
    let end = back(b.len(), &blank);
    if end == e {
        return None;
    }
    let mark = b[end - 1];
    let rule = back(end, &|c| c == mark);
    if !matches!(mark, b'-' | b'=' | b'#') || end - rule < 4 {
        return None;
    }
    let s = skip_blanks(b, e);
    let t = back(rule, &blank);
    (s < t
        && b[s..t]
            .iter()
            .any(|&c| c.is_ascii_alphanumeric() || c >= 0x80))
    .then_some((s, t))
}
