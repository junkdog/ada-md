//! GraphQL's text: numbers, strings (`"…"` and `"""…"""`, a description's or a value's, their
//! escapes).

use super::{
    DESC, DESC_BLOCK, FLOAT, INTEGER, M_CODE, M_DESC_BLOCK, M_STR_BLOCK, M_STR_CUT, SOL, STR,
    STR_BLOCK, Scan, at,
};
use crate::emit::Sink;
use crate::prim::{char_len, find_in, name_run};

// A string's leaves past its text's.
const BEGIN: u16 = 1;
const END: u16 = 2;
const ESCAPE: u16 = 3;
const INVALID: u16 = 4;

/// Where the escape at `q` (a `\`) ends, and whether GraphQL has it: `\u` and four hexadecimal
/// digits or `{`, one or more and `}`, or one of `"\/bfnrt`; another is the `\` and the character
/// after it.
fn escape(b: &[u8], q: usize) -> (usize, bool) {
    let Some(&c) = b.get(q + 1) else {
        return (b.len(), false);
    };
    match c {
        b'"' | b'\\' | b'/' | b'b' | b'f' | b'n' | b'r' | b't' => return (q + 2, true),
        b'u' => {
            let hex = |p: usize| b.get(p).is_some_and(u8::is_ascii_hexdigit);
            if at(b, q + 2) == b'{' {
                let mut e = q + 3;
                while hex(e) {
                    e += 1;
                }
                if e > q + 3 && at(b, e) == b'}' {
                    return (e + 1, true);
                }
            } else if (q + 2..q + 6).all(hex) {
                return (q + 6, true);
            }
        }
        _ => {}
    }
    (q + 1 + char_len(c).min(b.len() - q - 1), false)
}

impl<K: Sink> Scan<'_, '_, K> {
    /// A number at `p`, or its `-`: an integer, or a float with a fraction or an exponent; a name
    /// run into it is its own, as graphql-js' error has it. A `-` before no digit is nothing.
    #[inline(always)]
    pub(super) fn number(&mut self, p: usize) -> usize {
        let b = self.b;
        let mut e = p + usize::from(b[p] == b'-');
        let digits = e;
        while e < b.len() && b[e].is_ascii_digit() {
            e += 1;
        }
        if e == digits {
            return p + 1;
        }
        self.after_value();
        let c = at(b, e);
        if !(c.is_ascii_alphabetic() || c == b'.' || c == b'_') {
            self.put_hot(p, e, INTEGER);
            return e;
        }
        self.long_number(p, e)
    }

    /// A number at `p` whose first digits end at `e`, with a point or an exponent, or a name run
    /// into it.
    #[inline(never)]
    fn long_number(&mut self, p: usize, mut e: usize) -> usize {
        let b = self.b;
        let mut float = false;
        if at(b, e) == b'.' && at(b, e + 1).is_ascii_digit() {
            float = true;
            e += 1;
            while at(b, e).is_ascii_digit() {
                e += 1;
            }
        }
        if matches!(at(b, e), b'e' | b'E') {
            let s = e + 1 + usize::from(matches!(at(b, e + 1), b'-' | b'+'));
            if at(b, s).is_ascii_digit() {
                float = true;
                e = s;
                while at(b, e).is_ascii_digit() {
                    e += 1;
                }
            }
        }
        let end = name_run(b, e);
        self.put(p, end, if float { FLOAT } else { INTEGER });
        end
    }

    /// A string at `p`: a description's where no value stands, else a value's; a `"…"` one to
    /// its quote or the line's end, where GraphQL ends an open one, a `"""…"""` one across lines.
    #[inline(always)]
    pub(super) fn string(&mut self, p: usize) -> usize {
        let b = self.b;
        let n = b.len();
        let value = self.at_value();
        if value {
            self.after_value();
        }
        if b.get(p + 1..p + 3) == Some(b"\"\"") {
            return self.block_string(p, value);
        }
        let text = if value { STR } else { DESC };
        self.put_hot(p, p + 1, text + BEGIN);
        let q = if SOL {
            find_in(b, p + 1, n, *b"\"")
        } else {
            find_in(b, p + 1, n, *b"\"\\")
        };
        if q < n && b[q] == b'"' {
            self.put_hot(p + 1, q, text);
            self.put_hot(q, q + 1, text + END);
            return q + 1;
        }
        self.string_escapes(p + 1, q, text)
    }

    /// A `"…"` string's text from `p` with an escape, the first at `q`, or open at the line's end.
    #[inline(never)]
    fn string_escapes(&mut self, p: usize, mut q: usize, text: u16) -> usize {
        let b = self.b;
        let n = b.len();
        let mut from = p;
        while q < n {
            if b[q] == b'"' {
                self.put(from, q, text);
                self.put(q, q + 1, text + END);
                return q + 1;
            }
            let (e, known) = escape(b, q);
            self.put(from, q, text);
            self.put(q, e, text + if known { ESCAPE } else { INVALID });
            from = e;
            q = find_in(b, e, n, *b"\"\\");
        }
        self.put(from, n, text);
        if self.cut {
            // a host's stop, not the line's end: the string goes on after it
            self.mode = M_STR_CUT;
        }
        n
    }

    /// A value's `"…"` string's text from `p`, the stretch after a host's stop that cut it
    /// ([`super::M_STR_CUT`]).
    #[cold]
    #[inline(never)]
    pub(super) fn string_rest(&mut self, p: usize) -> usize {
        self.mode = M_CODE;
        let q = find_in(self.b, p, self.b.len(), *b"\"\\");
        self.string_escapes(p, q, STR)
    }

    /// A `"""` at `p`: a block string, a value's or a description's, to its end or the line's.
    #[inline(never)]
    fn block_string(&mut self, p: usize, value: bool) -> usize {
        let text = if value { STR_BLOCK } else { DESC_BLOCK };
        self.put(p, p + 3, text + BEGIN);
        self.mode = if value { M_STR_BLOCK } else { M_DESC_BLOCK };
        self.block_text(p + 3, text)
    }

    /// The line's start in an open block string ([`Scan::mode`]).
    #[inline(never)]
    pub(super) fn block_string_line(&mut self, p: usize) -> usize {
        let text = if self.mode == M_STR_BLOCK {
            STR_BLOCK
        } else {
            DESC_BLOCK
        };
        self.block_text(p, text)
    }

    /// A block string's text from `p`, to its `"""` (which ends the mode) or the line's end; its
    /// one escape, `\"""`.
    fn block_text(&mut self, p: usize, text: u16) -> usize {
        let b = self.b;
        let n = b.len();
        let mut from = p;
        let mut q = p;
        loop {
            q = find_in(b, q, n, *b"\"\\");
            if q >= n {
                self.put(from, n, text);
                return n;
            }
            if b[q] == b'\\' {
                if !SOL && b.get(q + 1..q + 4) == Some(b"\"\"\"") {
                    self.put(from, q, text);
                    self.put(q, q + 4, text + ESCAPE);
                    from = q + 4;
                    q = from;
                } else {
                    q += 1;
                }
                continue;
            }
            if b.get(q..q + 3) == Some(b"\"\"\"") {
                self.put(from, q, text);
                self.put(q, q + 3, text + END);
                self.mode = M_CODE;
                return q + 3;
            }
            q += 1;
        }
    }
}
