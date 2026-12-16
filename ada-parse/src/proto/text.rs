//! Protocol Buffers' text: strings (`"…"`, `'…'`; their escapes, a validation rule's regex),
//! here-documents, block comments, numbers.

use super::{
    ACCESSOR, BLOCK, BLOCK_MARK, FLOAT, HERE, HERE_BEGIN, HERE_END, HEX, INTEGER, M_CODE,
    M_COMMENT, M_HERE, R_PATTERN, RE_DOUBLE, RE_SINGLE, SOL, STR_DOUBLE, STR_SINGLE, Scan, at,
    skip_blanks,
};
use crate::emit::Sink;
use crate::prim::{char_len, find_in, name_run};
use crate::regex;

// A string's leaves past its text's.
const BEGIN: u16 = 1;
const END: u16 = 2;
const ESCAPE: u16 = 3;
const INVALID: u16 = 4;

/// Where the escape at `q` (a `\`) ends, and whether protoc has it: a letter's or a mark's, one
/// to three octal digits, `\x` and one or two hexadecimal ones, `\u` and four, `\U` and eight;
/// another is the `\` and the character after it.
fn escape(b: &[u8], q: usize) -> (usize, bool) {
    let Some(&c) = b.get(q + 1) else {
        return (b.len(), false);
    };
    // past up to `most` digits of `base` from `p`, if there are `least`
    let digits = |p: usize, base: u32, least: usize, most: usize| {
        let k = b[p..]
            .iter()
            .take(most)
            .take_while(|&&c| char::from(c).is_digit(base))
            .count();
        (k >= least).then_some(p + k)
    };
    let end = match c {
        b'a' | b'b' | b'f' | b'n' | b'r' | b't' | b'v' | b'\\' | b'?' | b'\'' | b'"' => Some(q + 2),
        b'0'..=b'7' => digits(q + 1, 8, 1, 3),
        b'x' | b'X' => digits(q + 2, 16, 1, 2),
        b'u' => digits(q + 2, 16, 4, 4),
        b'U' => digits(q + 2, 16, 8, 8),
        _ => None,
    };
    match end {
        Some(e) => (e, true),
        None => (q + 1 + char_len(c).min(b.len() - q - 1), false),
    }
}

/// The bytes a string's own patterns start on inside a regex: a `"…"` one's, then a `'…'` one's.
static YIELDS: [[bool; 256]; 2] = {
    let mut t = [[false; 256]; 2];
    t[0][b'"' as usize] = true;
    t[0][b'\\' as usize] = true;
    t[1][b'\'' as usize] = true;
    t[1][b'\\' as usize] = true;
    t
};

/// A regex in a `"…"` string, then in a `'…'` one.
static REGEXES: [regex::Embed<'static>; 2] = [
    regex::Embed {
        dialect: regex::Dialect::Re2,
        cooked: true,
        yields: &YIELDS[0],
        stop: |b, p, _| b[p] == b'"',
        arg: 0,
        escape: |b, p| escape(b, p).0,
        top_only: false,
        continues: false,
        base: RE_DOUBLE,
        text: STR_DOUBLE,
    },
    regex::Embed {
        dialect: regex::Dialect::Re2,
        cooked: true,
        yields: &YIELDS[1],
        stop: |b, p, _| b[p] == b'\'',
        arg: 0,
        escape: |b, p| escape(b, p).0,
        top_only: false,
        continues: false,
        base: RE_SINGLE,
        text: STR_SINGLE,
    },
];

impl<K: Sink> Scan<'_, '_, K> {
    /// A number at `p`, its sign before it from `from`.
    #[inline(always)]
    pub(super) fn number(&mut self, from: usize, p: usize) -> usize {
        let b = self.b;
        self.after_value();
        let mut e = p;
        while e < b.len() && b[e].is_ascii_digit() {
            e += 1;
        }
        let c = at(b, e);
        if !(c.is_ascii_alphabetic() || matches!(c, b'.' | b'_')) {
            self.put_hot(from, e, INTEGER);
            return e;
        }
        self.long_number(from, p, e)
    }

    /// A number at `p` whose first digits end at `e`: hexadecimal, or with a point, an exponent
    /// or the text format's `f`; letters run into it are its own, as protoc's error has them.
    #[inline(never)]
    fn long_number(&mut self, from: usize, p: usize, mut e: usize) -> usize {
        let b = self.b;
        if e == p + 1 && b[p] == b'0' && matches!(at(b, e), b'x' | b'X') {
            e = name_run(b, e);
            self.put(from, e, HEX);
            return e;
        }
        let mut float = false;
        if at(b, e) == b'.' {
            float = true;
            e += 1;
            while at(b, e).is_ascii_digit() {
                e += 1;
            }
        }
        if matches!(at(b, e), b'e' | b'E') {
            float = true;
            e += 1 + usize::from(matches!(at(b, e + 1), b'-' | b'+'));
        }
        let end = name_run(b, e);
        float |= end == e + 1 && matches!(b[e], b'f' | b'F');
        self.put(from, end, if float { FLOAT } else { INTEGER });
        end
    }

    /// A string at `p`, to its quote or the line's end, where protoc ends an open one.
    #[inline(always)]
    pub(super) fn string(&mut self, p: usize) -> usize {
        let b = self.b;
        let n = b.len();
        self.after_value();
        let quote = b[p];
        let text = if quote == b'"' {
            STR_DOUBLE
        } else {
            STR_SINGLE
        };
        self.put_hot(p, p + 1, text + BEGIN);
        if !SOL && self.rule == R_PATTERN {
            return self.pattern(p + 1, quote, text);
        }
        let q = if SOL {
            find_in(b, p + 1, n, [quote])
        } else {
            find_in(b, p + 1, n, [quote, b'\\'])
        };
        if q < n && b[q] == quote {
            self.put_hot(p + 1, q, text);
            self.put_hot(q, q + 1, text + END);
            return q + 1;
        }
        self.string_escapes(p + 1, q, quote, text)
    }

    /// A string's text from `p` with an escape, the first at `q`, or open at the line's end.
    #[inline(never)]
    fn string_escapes(&mut self, p: usize, mut q: usize, quote: u8, text: u16) -> usize {
        let b = self.b;
        let n = b.len();
        let mut from = p;
        while q < n {
            if b[q] == quote {
                self.put(from, q, text);
                self.put(q, q + 1, text + END);
                return q + 1;
            }
            let (e, known) = escape(b, q);
            self.put(from, q, text);
            self.put(q, e, text + if known { ESCAPE } else { INVALID });
            from = e;
            q = find_in(b, e, n, [quote, b'\\']);
        }
        self.put(from, n, text);
        n
    }

    /// A regex's string from `p` ([`crate::regex`], RE2): the string's own patterns first (its
    /// end, an escape but `\\`, which is the regex's), the regex's between.
    #[cold]
    #[inline(never)]
    fn pattern(&mut self, p: usize, quote: u8, text: u16) -> usize {
        let b = self.b;
        let n = b.len();
        let embed = &REGEXES[usize::from(quote == b'\'')];
        let (mut from, mut q, mut ctx) = (p, p, 0);
        while q < n {
            let c = b[q];
            if c == quote {
                self.put(from, q, text);
                self.put(q, q + 1, text + END);
                return q + 1;
            }
            if c == b'\\' && b.get(q + 1) != Some(&b'\\') {
                let (e, known) = escape(b, q);
                self.put(from, q, text);
                self.put(q, e, text + if known { ESCAPE } else { INVALID });
                (q, from) = (e, e);
                continue;
            }
            self.k.close(self.out);
            let r = regex::embedded(b, q, ctx, embed, &mut from, self.out);
            self.k.reopen(self.out, 16);
            let Some((e, state)) = r else {
                break;
            };
            ctx = state;
            q = if e > q { e } else { q + char_len(c) };
        }
        self.put(from, n, text);
        n
    }

    /// A block comment's text from `p`, to its end or the line's, open to the next line's.
    #[inline(never)]
    pub(super) fn block_comment(&mut self, p: usize) -> usize {
        let b = self.b;
        let n = b.len();
        let mut q = p;
        loop {
            q = find_in(b, q, n, *b"*").min(n);
            if q == n {
                self.mode = M_COMMENT;
                self.put(p, n, BLOCK);
                return n;
            }
            if at(b, q + 1) == b'/' {
                self.mode = M_CODE;
                self.put(p, q, BLOCK);
                self.put(q, q + 2, BLOCK_MARK);
                return q + 2;
            }
            q += 1;
        }
    }

    /// TensorFlow's `<<END` at `p`, where a value stands in its text files (its `api_def`s'
    /// descriptions, made strings before the text format reads them): the lines from the next to
    /// the one that starts with the word are the value.
    #[cold]
    #[inline(never)]
    pub(super) fn here_document(&mut self, p: usize) -> usize {
        let b = self.b;
        let e = name_run(b, p + 2);
        if !(1..=6).contains(&(e - p - 2)) || skip_blanks(b, e) < b.len() {
            self.put(p, p + 2, ACCESSOR);
            return p + 2;
        }
        let mut w = [0; 8];
        w[..e - p - 2].copy_from_slice(&b[p + 2..e]);
        self.here = u64::from_le_bytes(w);
        self.mode = M_HERE;
        self.after_value();
        self.put(p, e, HERE_BEGIN);
        e
    }

    /// A here-document's line, or the word that ends it ([`Scan::here`]).
    #[cold]
    #[inline(never)]
    pub(super) fn here_line(&mut self) -> usize {
        let b = self.b;
        let w = self.here.to_le_bytes();
        let word = &w[..w.iter().position(|&c| c == 0).unwrap_or(w.len())];
        if name_run(b, 0) == word.len() && b.starts_with(word) {
            self.mode = M_CODE;
            self.put(0, word.len(), HERE_END);
            return word.len();
        }
        self.put(0, b.len(), HERE);
        b.len()
    }
}
