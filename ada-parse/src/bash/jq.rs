//! jq filters in the shell's quotes (X-244), by the way awk's programs went ([`super::awk`]): the
//! `'…'` that is a `jq` command's filter, over as many lines as it has, read on jq's scanner
//! ([`crate::jq::hosted`]) in place of a string.
//!
//! - **Which commands:** `jq`, `gojq` and `jaq`, by a path too, and a name that expands to one by
//!   how it's spelled (`$JQ`, `"${JQ:-jq}"`). Not `yq`, whose filters are another language's in
//!   the commoner of the two, nor another command's `--jq` (`gh`'s).
//! - **Which word:** the first that is no option nor an option's value (`--arg` takes two); after
//!   `-f`, alone or among other letters, there is none. A `"…"` filter is a string of the shell's.
//! - **A word goes on past its quotes** (`'.a == "'"$x"'"'`) as an awk's does
//!   ([`Scan::program_gap`]).
//!
//! The filter's state is [`crate::jq::BITS`], in [`LEVELS`] [`DATA`] levels under its frame.

use super::awk::is_array;
use super::{
    ARGS, BARGS, COMMAND, DATA, JQ, JQ_KINDS, O_JQ, O_JQ_VALUE, O_JQ_VALUES, OPTION, SQ, Scan,
    WORD, find_in, is_space, k,
};
use crate::emit::Sink;

/// The arguments of a jq before its filter.
pub(super) const FIRST: u8 = BARGS + O_JQ;
const VALUE: u8 = BARGS + O_JQ_VALUE;
const VALUES: u8 = BARGS + O_JQ_VALUES;

/// The levels a filter's state takes, seven bits each.
const LEVELS: usize = 4;
const _: () = assert!(crate::jq::BITS as usize <= 7 * LEVELS);

/// Whether the command named `name` is a jq.
#[cold]
#[inline(never)]
pub(super) fn is_jq(name: &[u8]) -> bool {
    let from = name.iter().rposition(|&c| c == b'/').map_or(0, |i| i + 1);
    matches!(&name[from..], b"jq" | b"gojq" | b"jaq")
}

/// Whether a name with quotes or expansions in it, its quotes and braces off its end, is a jq's
/// by its last letters, in either case: `jq` or `jaq` as a word, or `gojq`.
pub(super) fn ends_in_jq(name: &[u8]) -> bool {
    let from = name
        .iter()
        .rposition(|c| !c.is_ascii_alphanumeric())
        .map_or(0, |i| i + 1);
    [&b"jq"[..], b"gojq", b"jaq"]
        .iter()
        .any(|w| name[from..].eq_ignore_ascii_case(w))
}

/// How many words an option's value takes, `None` where the filter is a file's.
fn long_values(name: &[u8]) -> Option<u8> {
    match name {
        b"from-file" => None,
        b"arg" | b"argjson" | b"slurpfile" | b"rawfile" | b"argfile" => Some(2),
        b"indent" | b"library-path" | b"from" | b"to" => Some(1),
        _ => Some(0),
    }
}

/// As [`long_values`] for letters after one `-`: `-f` anywhere among them is a file's, `-L`
/// takes the word after it, or what is left of its own.
fn short_values(name: &[u8]) -> Option<u8> {
    match name.iter().position(|c| matches!(c, b'f' | b'L')) {
        None => Some(0),
        Some(i) if name[i] == b'f' => None,
        Some(i) => Some(u8::from(i + 1 == name.len())),
    }
}

impl<K: Sink> Scan<'_, '_, K> {
    /// The commonest jq, named at `p..q`, on the fast loop: its filter its first word but for
    /// letters after a `-`, closed on the line. `None`, with nothing written, for any other.
    #[inline(never)]
    pub(super) fn fast_jq(&mut self, p: usize, q: usize) -> Option<(usize, u8, u8)> {
        let b = self.b;
        // past a blank run and a word of letters after a `-`, if that is what `s` is at
        let option = |s: usize| {
            let mut m = s;
            while m < b.len() && is_space(b[m]) {
                m += 1;
            }
            if m == s || b.get(m) != Some(&b'-') {
                return (m, None);
            }
            let mut e = m + 1;
            while e < b.len() && b[e].is_ascii_alphabetic() {
                e += 1;
            }
            let is = b.get(e).is_some_and(|&c| is_space(c))
                && short_values(&b[m + 1..e]) == Some(0)
                && e > m + 1;
            (m, is.then_some(e))
        };
        let mut s = q;
        let s = loop {
            match option(s) {
                (_, Some(e)) => s = e,
                (m, None) if m > s && b.get(m) == Some(&b'\'') => break m,
                _ => return None,
            }
        };
        let e = find_in(b, s + 1, b.len(), *b"'");
        if e >= b.len() || !self.word_ends(e + 1) {
            return None;
        }
        self.put(p, q, COMMAND);
        let mut at = q;
        while let (m, Some(e)) = option(at) {
            self.put(at, m + 1, k::OPTION_MARK);
            self.put(m + 1, e, k::OPTION);
            at = e;
        }
        self.put(s, s + 1, k::STR_BEGIN);
        let mut st = 0;
        self.jq_text(s + 1, e, false, &mut st);
        Some((self.put(e, e + 1, k::STR_END), ARGS, 0))
    }

    /// The word at `e`, after the blanks from `p`, of a jq whose filter hasn't come yet
    /// ([`FIRST`] and on): where the line goes on; `None` where the arguments' own reading takes
    /// it.
    #[inline(never)]
    pub(super) fn jq_word(&mut self, p: usize, e: usize) -> Option<usize> {
        let b = self.b;
        let on = (e > p).then_some(e);
        match b[e] {
            // the command's end, a redirection, a comment, a line that goes on
            b'#' | b';' | b'|' | b'&' | b')' | b'`' => None,
            // (`<(…)` is a word)
            b'<' | b'>' if b.get(e + 1) != Some(&b'(') => None,
            b'\\' if e + 1 == b.len() => None,
            _ if self.cur == VALUES => {
                self.set(e, VALUE);
                on
            }
            _ if self.cur == VALUE => {
                self.set(e, FIRST);
                on
            }
            b'\'' => {
                self.put(e, e + 1, k::STR_BEGIN);
                self.set(e + 1, ARGS);
                for _ in 0..LEVELS {
                    self.push(e + 1, DATA);
                }
                self.push(e + 1, JQ);
                Some(e + 1)
            }
            b'-' => self.jq_option(p, e),
            // options in a variable, or a filter: the next `'…'` says
            b'$' => None,
            b'"' if is_array(&b[e..]) => None,
            _ => {
                self.set(e, ARGS);
                on
            }
        }
    }

    /// A jq's option at `e`, after the blanks from `p`.
    fn jq_option(&mut self, p: usize, e: usize) -> Option<usize> {
        let b = self.b;
        let n = b.len();
        let long = b.get(e + 1) == Some(&b'-');
        let s = e + 1 + usize::from(long);
        let mut q = s;
        while q < n && (WORD[usize::from(b[q])] || b[q] == b'-') {
            q += 1;
        }
        let name = &b[s..q];
        let alone = q >= n || is_space(b[q]);
        if name.is_empty() && long && alone {
            // `--`: the filter is next
            return Some(self.put(p, q, k::END_OF_OPTIONS));
        }
        let values = if long {
            long_values(name)
        } else {
            short_values(name)
        };
        let Some(values) = values.filter(|_| !name.is_empty()) else {
            // the filter is a file's; a `-` alone is a word
            self.set(p, ARGS);
            return self.dash(p, e).or((e > p).then_some(e));
        };
        self.put(p, s, k::OPTION_MARK);
        if values > 0 && alone {
            self.put(s, q, k::OPTION);
            self.set(q, if values == 2 { VALUES } else { VALUE });
            return Some(q);
        }
        self.push(s, OPTION);
        Some(s)
    }

    /// A filter's text from `p` ([`JQ`]), to the quote that closes it or the line's end.
    #[inline(never)]
    pub(super) fn jq(&mut self, p: usize) -> usize {
        let b = self.b;
        let n = b.len();
        let d = self.depth - 1;
        if d < LEVELS || self.stack[d - LEVELS..d].iter().any(|&c| c & DATA == 0) {
            // some of its state was under the levels a line keeps: a string
            self.set(p, SQ);
            return p;
        }
        let q = find_in(b, p, n, *b"'");
        let mut st = 0;
        for i in 0..LEVELS {
            st |= u32::from(self.stack[d - LEVELS + i] & !DATA) << (7 * i);
        }
        self.jq_text(p, q, q >= n, &mut st);
        if q < n && !self.word_ends(q + 1) {
            st = crate::jq::spliced(st);
        }
        for i in 0..LEVELS {
            self.stack[d - LEVELS + i] = DATA | (st >> (7 * i)) as u8;
        }
        self.program_end(p, q)
    }

    /// A filter's text `b[p..q]` written by jq's kinds from [`JQ_KINDS`] on, `st` its state.
    fn jq_text(&mut self, p: usize, q: usize, eol: bool, st: &mut u32) {
        let text = &self.b[..q];
        if K::RUNS {
            let out = &mut *self.out;
            self.k.shifted(JQ_KINDS, |runs| {
                crate::jq::hosted(text, p, eol, st, out, runs)
            });
        } else {
            self.spans_of(JQ_KINDS, |out, k| {
                crate::jq::hosted(text, p, eol, st, out, k);
            });
        }
        // the blanks between its tokens are its own, not the text of what the shell is in
        self.at = q;
    }
}
