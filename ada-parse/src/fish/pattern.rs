//! Regexes in fish's `string match -r` and `string replace -r` (X-210): the statement's stage
//! ([`Scan::stage`]) follows `string`, its subcommand and its options, and the first argument
//! that isn't an option, where it is a quoted word, is read on [`crate::regex`] in PCRE2's
//! dialect (Perl's), the quote's own escapes (`\'`; `\"`, `\$`) taken first. A `"…"` pattern
//! holding a `$` (a variable, a substitution) stays a string.

use super::{
    DQ, DQ_BEGIN, DQ_END, DQ_ESCAPE, M_DQ, M_SQ, SQ, SQ_BEGIN, SQ_END, SQ_ESCAPE, Scan, W_ARG,
    ends_word, plain_end,
};
use crate::emit::Sink;
use crate::prim::{char_len, stops};
use crate::regex;

// What the statement's `string` has read ([`Scan::stage`]).
/// After `string`: its subcommand.
pub(super) const S_SUB: u8 = 1;
/// After `match` or `replace`: options, then the pattern.
pub(super) const S_PATTERN: u8 = 2;
/// [`S_PATTERN`]'s with `-r` or `--regex` read.
pub(super) const S_REGEX: u8 = 3;

/// A regex's kinds in a `'…'` string, then in a `"…"` one.
pub(super) const RE_BASE: u16 = 64;
const _: () = assert!(super::LEAVES.len() <= RE_BASE as usize);

/// The bytes a quote's own patterns start on inside a pattern: its escapes'.
static COOKED: [bool; 256] = stops(b"\\");

/// Where a `'…'` string's escape at `p` (a `\`) ends: `\'`'s; `p` where the `\` is the regex's.
fn single_escape(b: &[u8], p: usize) -> usize {
    if b.get(p + 1) == Some(&b'\'') {
        p + 2
    } else {
        p
    }
}

/// Where a `"…"` string's escape at `p` ends: `\"`'s, `\$`'s; `p` where the `\` is the regex's.
fn double_escape(b: &[u8], p: usize) -> usize {
    if matches!(b.get(p + 1), Some(b'"' | b'$')) {
        p + 2
    } else {
        p
    }
}

impl<K: Sink> Scan<'_, '_, K> {
    /// An argument of a `string` statement at `p`: the subcommand, an option (`-r` among a short
    /// one's letters, `--regex`), or the pattern, read here where it's a regex's. `None` where the
    /// argument is read as any other.
    #[inline(never)]
    pub(super) fn string_arg(&mut self, p: usize) -> Option<usize> {
        let b = self.b;
        let e = plain_end(b, p);
        if self.stage == S_SUB {
            self.stage = if ends_word(b, e) && matches!(&b[p..e], b"match" | b"replace") {
                S_PATTERN
            } else {
                0
            };
            return None;
        }
        if b[p] == b'-' && !self.end_options {
            let regex = if b.get(p + 1) == Some(&b'-') {
                &b[p..e] == b"--regex"
            } else {
                b[p + 1..e].contains(&b'r')
            };
            if regex {
                self.stage = S_REGEX;
            }
            return None;
        }
        let regex = self.stage == S_REGEX;
        self.stage = 0;
        if regex && matches!(b[p], b'\'' | b'"') {
            return Some(self.pattern(p));
        }
        None
    }

    /// A pattern at `p`, a quoted word: its string's text a regex, to its quote or the line's
    /// end (where the string goes on as a string); a `"…"` one holding a `$` a string.
    fn pattern(&mut self, p: usize) -> usize {
        let b = self.b;
        let n = b.len();
        let quote = b[p];
        let dq = quote == b'"';
        let mut q = p + 1;
        let end = loop {
            if q >= n {
                break n;
            }
            match b[q] {
                b'\\' => q += 2,
                b'$' if dq => return self.rest_out(p, 0),
                c if c == quote => break q,
                _ => q += 1,
            }
        };
        let (begin, close) = if dq {
            (DQ_BEGIN, DQ_END)
        } else {
            (SQ_BEGIN, SQ_END)
        };
        self.put(p, p + 1, begin);
        self.regex_text(dq, p + 1, end);
        if end >= n {
            self.mode = if dq { M_DQ } else { M_SQ };
            return n;
        }
        self.put(end, end + 1, close);
        if ends_word(b, end + 1) {
            return end + 1;
        }
        self.want = W_ARG;
        self.rest_out(end + 1, 0)
    }

    /// A pattern's text `b[p..end]` ([`crate::regex`], PCRE2's), the quote's own escapes among it.
    fn regex_text(&mut self, dq: bool, p: usize, end: usize) {
        let b = self.b;
        let line = &b[..end];
        let (text, escape) = if dq { (DQ, DQ_ESCAPE) } else { (SQ, SQ_ESCAPE) };
        let own: fn(&[u8], usize) -> usize = if dq { double_escape } else { single_escape };
        let embed = regex::Embed {
            dialect: regex::Dialect::Perl,
            cooked: true,
            yields: &COOKED,
            stop: |_, _, _| false,
            arg: 0,
            escape: own,
            top_only: false,
            continues: false,
            base: RE_BASE + u16::from(dq) * regex::KINDS as u16,
            text,
        };
        let mut at = p;
        let mut q = p;
        let mut st = 0;
        while q < end {
            let e = own(line, q);
            if b[q] == b'\\' && e > q {
                if q > at {
                    self.put(at, q, text);
                }
                self.put(q, e, escape);
                (q, at) = (e, e);
                continue;
            }
            self.k.close(self.out);
            let r = regex::embedded(line, q, st, &embed, &mut at, self.out);
            self.k.reopen(self.out, 16);
            let Some((e, s)) = r else {
                break;
            };
            st = s;
            q = if e > q { e } else { q + char_len(b[q]) };
        }
        if end > at {
            self.put(at, end, text);
        }
    }
}
