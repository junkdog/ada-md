//! Another language's text among a host's own lexemes, a line of it at a time: Perl's
//! here-documents and POD regions (X-191), R's strings (X-197). The guest lexes its text with
//! what's the host's in it blanked, on its run copy by its own rules ([`Sink::side_guest`]), and
//! the host writes its runs range by range around its own lexemes ([`Sink::side_write`]). A guest
//! whose kinds have a place among the host's (an HTTP body's JSON, X-200) is lexed on both sinks
//! ([`Guest::lex_among`]).

use crate::emit::{Side, Sink};
use crate::{Lang, Out, Span, State};

/// The scratch a guest's line is lexed with, a thread's, taken by the line ([`take`]), so a
/// host's scan, made at every line, holds no field to drop or allocate.
#[derive(Default)]
pub(crate) struct Guest {
    pub(crate) side: Side,
    /// The text as the guest reads it: what isn't its own blanked.
    buf: Vec<u8>,
    /// The host's own lexemes in the text (escapes, interpolated variables), by the line's
    /// bytes, in order.
    pub(crate) isl: Vec<(u32, u32)>,
}

std::thread_local! {
    static GUEST: std::cell::RefCell<Guest> = std::cell::RefCell::new(Guest::default());
}

/// The thread's scratch, no lexeme of a host's in it; [`Guest::put_back`] after.
#[inline(never)]
pub(crate) fn take() -> Guest {
    let mut g = GUEST.with(|c| std::mem::take(&mut *c.borrow_mut()));
    g.isl.clear();
    g
}

impl Guest {
    #[inline(never)]
    pub(crate) fn put_back(self) {
        GUEST.with(|c| *c.borrow_mut() = self);
    }

    /// `b[at..]`, a line's text in `lang`, lexed from `st` with [`Guest::isl`] blanked; on the
    /// run sink its runs into [`Guest::side`], to be written from `at` on, and `true`. On a span
    /// sink, or where the rules keep no guest's, lexed for its state alone, and `false`: the
    /// host's reading of the text stands, and both sinks leave the same state.
    #[inline(never)]
    pub(crate) fn lex<K: Sink>(
        &mut self,
        k: &mut K,
        spans: &mut Vec<Span>,
        lang: Lang,
        (b, at): (&[u8], usize),
        st: &mut State,
    ) -> bool {
        let text = if self.isl.is_empty() {
            &b[at..]
        } else {
            self.mask(b, at);
            &self.buf
        };
        // SAFETY: the line came from a `&str`, `at` is on one of its characters, and only whole
        // characters are blanked
        let text = unsafe { std::str::from_utf8_unchecked(text) };
        let kept = K::RUNS
            && k.side_guest(&mut self.side, at, lang, &mut |rules, runs| {
                crate::lex_runs(lang, text, st, spans, rules, runs);
            });
        if !kept {
            crate::lex_state(lang, text, st);
        }
        kept
    }

    /// `b`, a line's text in `lang`, whose kinds are the host's from `base` on, lexed from `st`
    /// with [`Guest::isl`] blanked into [`Guest::side`], on either sink, on a span sink by `spans`.
    #[inline(never)]
    pub(crate) fn lex_among<K: Sink>(
        &mut self,
        k: &mut K,
        (lang, base): (Lang, u16),
        b: &[u8],
        st: &mut State,
        spans: fn(Lang, &[u8], &mut State, &mut Out),
    ) {
        self.mask(b, 0);
        let buf = &self.buf;
        k.side_lex(
            &mut self.side,
            (base, Side::NO_GAP),
            st,
            |st, out| spans(lang, buf, st, out),
            |st, out, rules, runs| {
                // SAFETY: as in [`Guest::lex`]
                let text = unsafe { std::str::from_utf8_unchecked(buf) };
                crate::lex_runs(lang, text, st, out.0, rules, runs);
            },
        );
    }

    /// `b[at..]` as the guest reads it, into the buffer: of each of the host's lexemes, an
    /// escape of a punctuation byte the byte it makes (`\"` a blank and `"`, `\\` a blank and
    /// `\`), the rest blank, so the guest's contexts run across them.
    fn mask(&mut self, b: &[u8], at: usize) {
        let buf = &mut self.buf;
        buf.clear();
        buf.extend_from_slice(&b[at..]);
        for &(q, e) in &self.isl {
            let (q, e) = (q as usize - at, e as usize - at);
            if buf[q] == b'\\' && e == q + 2 && buf[q + 1].is_ascii_punctuation() {
                buf[q] = b' ';
            } else {
                buf[q..e].fill(b' ');
            }
        }
    }
}
