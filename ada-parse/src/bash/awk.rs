//! awk programs in the shell's quotes (X-243): the `'…'` that is an `awk` command's program, over
//! as many lines as it has, read on AWK's scanner ([`crate::awk::hosted`]) in place of a string.
//!
//! - **Which commands:** `awk`, `gawk`, `mawk`, `nawk` and `goawk`, by a path too, and a name that
//!   expands to one by how it's spelled (`$AWK`, `"${GAWK:-gawk}"`). Not an awk that is another
//!   command's argument (`command awk`, `busybox awk`): its program stays a string.
//! - **Which word:** the first that is no option nor an option's value ([`O_AWK_VALUE`]); after
//!   `-f` there is none. A `"…"` program is a string of the shell's, as its expansions are.
//! - **A word goes on past its quotes** (`'… '"$x"' …'`, `'… '\''…'`, `{'print $1'}`): the parts between
//!   are the shell's ([`AWK_GAP`]), and the program goes on at the next `'`, what stood between
//!   a value to it ([`crate::awk::spliced`]) or, in a string or a regex, a piece of that.
//!
//! The program's state is seven bits, in a [`DATA`] level under its frame, so an awk in a `$(…)`,
//! a function or another host's shell needs nothing more.

use super::{
    ARG_STOP, ARGS, AWK, AWK_BRACED, AWK_GAP, AWK_KINDS, BARGS, BT, COMMAND, DATA, JQ, JQ_GAP,
    O_AWK, O_AWK_VALUE, OPTION, SQ, Scan, WORD, X_STR, find_in, is_space, jq, k,
};
use crate::emit::{Sink, Spans};

/// The arguments of an awk before its program; from here on, the contexts [`Scan::awk_word`]
/// reads a word in.
pub(super) const FIRST: u8 = BARGS + O_AWK;
const VALUE: u8 = BARGS + O_AWK_VALUE;

#[cold]
#[inline(never)]
fn is_awk(name: &[u8]) -> bool {
    let from = name.iter().rposition(|&c| c == b'/').map_or(0, |i| i + 1);
    matches!(
        &name[from..],
        b"awk" | b"gawk" | b"mawk" | b"nawk" | b"goawk"
    )
}

/// The arguments' context after the command's name `b[p..q]` (not empty), an awk's or a jq's
/// ([`super::jq`]) its own: a compare at each command's name.
#[inline(always)]
pub(super) fn args_of(b: &[u8], p: usize, q: usize) -> u8 {
    match b[q - 1] {
        b'k' if is_awk(&b[p..q]) => FIRST,
        b'q' if jq::is_jq(&b[p..q]) => jq::FIRST,
        _ => ARGS,
    }
}

/// As [`args_of`] after a name with quotes or expansions in it, which ends at `q`: an awk's
/// where its last letters are `awk`, in either case, as a word or after a letter of [`is_awk`]'s,
/// a jq's as [`jq::ends_in_jq`] has it.
pub(super) fn args_after(b: &[u8], q: usize) -> u8 {
    let mut w = &b[..q];
    for c in *b"\"}\"" {
        w = w.strip_suffix(&[c]).unwrap_or(w);
    }
    if jq::ends_in_jq(w) {
        return jq::FIRST;
    }
    let Some((name, awk)) = w.split_last_chunk::<3>() else {
        return ARGS;
    };
    let starts = match name.last() {
        Some(c) => !c.is_ascii_alphanumeric() || matches!(c | 0x20, b'g' | b'm' | b'n'),
        None => true,
    };
    if starts && awk.eq_ignore_ascii_case(b"awk") {
        FIRST
    } else {
        ARGS
    }
}

/// Whether `word` starts with an array's elements, `"${opts[@]}"` or `"$@"`: options, not a
/// program.
pub(super) fn is_array(word: &[u8]) -> bool {
    word.starts_with(b"\"$@\"")
        || word.strip_prefix(b"\"${").is_some_and(|w| {
            let e = w.iter().take_while(|&&c| WORD[usize::from(c)]).count();
            e > 0 && w[e..].starts_with(b"[@]")
        })
}

impl<K: Sink> Scan<'_, '_, K> {
    /// Whether a word that has come to `e` ends there.
    #[inline(always)]
    pub(super) fn word_ends(&self, e: usize) -> bool {
        match self.b.get(e) {
            None | Some(b';' | b'|' | b'&' | b')' | b'<' | b'>') => true,
            Some(b'`') => self.fl & BT != 0,
            Some(&c) => is_space(c),
        }
    }

    /// The command named at `p..q` on the fast loop, its last letter an awk's or a jq's: its
    /// program read with it where it is one, any other as the loop has it.
    #[cold]
    #[inline(never)]
    pub(super) fn fast_program(&mut self, p: usize, q: usize) -> Option<(usize, u8, u8)> {
        match args_of(self.b, p, q) {
            FIRST => self.fast_awk(p, q),
            jq::FIRST => self.fast_jq(p, q),
            _ => Some((self.put(p, q, COMMAND), ARGS, 0)),
        }
    }

    /// The commonest awk, named at `p..q`, on the fast loop: its program its first word, closed
    /// on the line. `None`, with nothing written, for any other.
    #[inline(never)]
    pub(super) fn fast_awk(&mut self, p: usize, q: usize) -> Option<(usize, u8, u8)> {
        let b = self.b;
        let mut s = q;
        while s < b.len() && is_space(b[s]) {
            s += 1;
        }
        if s == q || b.get(s) != Some(&b'\'') {
            return None;
        }
        let e = find_in(b, s + 1, b.len(), *b"'");
        if e >= b.len() || !self.word_ends(e + 1) {
            return None;
        }
        self.put(p, q, COMMAND);
        self.put(s, s + 1, k::STR_BEGIN);
        let mut st = 0;
        self.awk_text(s + 1, e, false, &mut st);
        Some((self.put(e, e + 1, k::STR_END), ARGS, 0))
    }

    /// The word at `e`, after the blanks from `p`, of an awk whose program hasn't come yet
    /// ([`FIRST`], [`VALUE`]): where the line goes on; `None` where the arguments' own reading
    /// takes it.
    #[inline(never)]
    pub(super) fn awk_word(&mut self, p: usize, e: usize) -> Option<usize> {
        let b = self.b;
        let on = (e > p).then_some(e);
        match b[e] {
            // the command's end, a redirection, a comment, a line that goes on
            b'#' | b';' | b'|' | b'&' | b')' | b'`' | b'<' | b'>' => None,
            b'\\' if e + 1 == b.len() => None,
            _ if self.cur == VALUE => {
                self.set(e, FIRST);
                on
            }
            b'\'' => {
                self.put(e, e + 1, k::STR_BEGIN);
                self.set(e + 1, ARGS);
                self.push(e + 1, DATA);
                self.push(e + 1, AWK);
                Some(e + 1)
            }
            // `{'print $1'}`: the shell's braces, the program's
            b'{' if b.get(e + 1) == Some(&b'\'') => {
                self.set(e, ARGS);
                self.push(e, DATA);
                self.push(e, AWK_GAP | AWK_BRACED);
                Some(e)
            }
            b'-' => self.awk_option(p, e),
            // options in a variable, or a program: the next `'…'` says
            b'$' => None,
            b'"' if is_array(&b[e..]) => None,
            _ => {
                self.set(e, ARGS);
                on
            }
        }
    }

    /// An awk's option at `e`, after the blanks from `p`.
    fn awk_option(&mut self, p: usize, e: usize) -> Option<usize> {
        let b = self.b;
        let n = b.len();
        let long = b.get(e + 1) == Some(&b'-');
        let s = e + 1 + usize::from(long);
        let mut q = s;
        while q < n && (WORD[usize::from(b[q])] || b[q] == b'-') {
            q += 1;
        }
        let alone = q >= n || is_space(b[q]);
        let name = &b[s..q];
        if name.is_empty() && long && alone {
            // `--`: the program is next
            return Some(self.put(p, q, k::END_OF_OPTIONS));
        }
        let (file, value) = if long {
            (
                matches!(name, b"file" | b"exec"),
                matches!(name, b"assign" | b"field-separator" | b"include" | b"load"),
            )
        } else {
            (
                matches!(name.first(), Some(b'f' | b'E')),
                matches!(name, b"F" | b"v" | b"i" | b"l"),
            )
        };
        if file || name.is_empty() {
            // the program is a file's; a `-` alone is a word
            self.set(p, ARGS);
            return self.dash(p, e).or((e > p).then_some(e));
        }
        self.put(p, s, k::OPTION_MARK);
        if value && alone {
            self.put(s, q, k::OPTION);
            self.set(q, VALUE);
            return Some(q);
        }
        self.push(s, OPTION);
        Some(s)
    }

    /// A program's text from `p` ([`AWK`]), to the quote that closes it or the line's end.
    #[inline(never)]
    pub(super) fn awk(&mut self, p: usize) -> usize {
        let b = self.b;
        let n = b.len();
        let d = self.depth - 1;
        if d == 0 || self.stack[d - 1] & DATA == 0 {
            // its state was under the levels a line keeps: a string
            self.set(p, SQ);
            return p;
        }
        let q = find_in(b, p, n, *b"'");
        let mut st = self.stack[d - 1] & !DATA;
        self.awk_text(p, q, q >= n, &mut st);
        if q < n && !self.word_ends(q + 1) {
            st = crate::awk::spliced(st);
        }
        self.stack[d - 1] = DATA | st;
        self.program_end(p, q)
    }

    /// The end of a program's text from `p`, an awk's or a jq's (the top): the line's, or the
    /// quote at `q`, past which the word ends or goes on ([`Scan::program_gap`]).
    #[inline(always)]
    pub(super) fn program_end(&mut self, p: usize, q: usize) -> usize {
        let n = self.b.len();
        if q >= n {
            return n.max(p);
        }
        self.put(q, q + 1, k::STR_END);
        if self.word_ends(q + 1) {
            self.program_done(q + 1);
        } else if self.cur == JQ {
            self.set(q + 1, JQ_GAP);
        } else {
            self.set(q + 1, AWK_GAP | self.cur & AWK_BRACED);
        }
        q + 1
    }

    /// A program's word ends at `p`: its frame popped, and its state's levels.
    #[inline(always)]
    fn program_done(&mut self, p: usize) {
        self.pop(p);
        while self.depth > 1 && self.cur & DATA != 0 {
            self.pop(p);
        }
    }

    /// The shell's part of a program's word, a token of it at `p` ([`AWK_GAP`], [`JQ_GAP`]).
    #[inline(never)]
    pub(super) fn program_gap(&mut self, p: usize) -> usize {
        let b = self.b;
        let jq = self.cur == JQ_GAP;
        let braced = if jq { 0 } else { self.cur & AWK_BRACED };
        if self.word_ends(p) || b[p] == b'}' && braced == 0 {
            self.program_done(p);
            return p;
        }
        match b[p] {
            b'\'' => {
                self.put(p, p + 1, k::STR_BEGIN);
                self.set(p + 1, if jq { JQ } else { AWK | braced });
                return p + 1;
            }
            b'\\' => return self.backslash(p),
            _ => {}
        }
        if let Some(e) = self.expand(p, X_STR) {
            return e;
        }
        let mut e = p + 1;
        while e < b.len() && !ARG_STOP[usize::from(b[e])] {
            e += 1;
        }
        e
    }

    /// A program's text `b[p..q]` written by AWK's kinds from [`AWK_KINDS`] on, `st` its state.
    fn awk_text(&mut self, p: usize, q: usize, eol: bool, st: &mut u8) {
        let text = &self.b[..q];
        if K::RUNS {
            let out = &mut *self.out;
            self.k.shifted(AWK_KINDS, |runs| {
                crate::awk::hosted(text, p, eol, st, out, runs)
            });
        } else {
            self.spans_of(AWK_KINDS, |out, k| {
                crate::awk::hosted(text, p, eol, st, out, k);
            });
        }
        // the blanks between its tokens are its own, not the text of what the shell is in
        self.at = q;
    }

    /// The spans `lex` writes, their kinds from `base` on, on the span sink: in a vector of their
    /// own first, so that none joins one of the shell's.
    pub(super) fn spans_of(&mut self, base: u16, lex: impl FnOnce(&mut crate::Out, Spans)) {
        self.k.close(self.out);
        let mut own = Vec::new();
        lex(&mut crate::Out::new(&mut own), Spans::new());
        self.out.0.extend(own.iter().map(|s| crate::Span {
            kind: s.kind + base,
            ..*s
        }));
        self.k.reopen(self.out, self.b.len() / 4 + 16);
    }
}
