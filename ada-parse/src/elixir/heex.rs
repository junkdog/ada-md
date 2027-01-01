//! HEEx, a `~H` sigil's text (ada's; bat's is a string): HTML on HTML's scanner, its `{…}` and
//! `<%= … %>` islands Elixir on this one. HTML's scanner lexes a copy of the template's text on
//! the line with each island blanked, so its contexts run across an island as across blanks, as
//! PHP's do (X-099); a function component's or a slot's name (`<.link`, `<:item`, `</.form`) is a
//! tag's to it. A small reader of the template's own ([`R_TEXT`]…) finds the islands: a `{` in
//! text or in a tag is one, in a quoted attribute value or a comment it's text.
//!
//! **State.** A line that ends in the template's text keeps HTML's state, with this scanner's
//! frames below the sigil (four levels), the sigil's kind and the reader's in the last withs
//! ([`Scan::state`]); a line that ends inside an island keeps this scanner's state, and HTML's
//! below the island (three levels, no embed) and the reader's in withs 9 to 12.

use super::*;
use crate::emit::Side;
use crate::prim::find_in;

/// The reader's states: the template's text, a tag's inside, a quoted attribute value's, a
/// comment's.
pub(super) const R_TEXT: u8 = 0;
pub(super) const R_TAG: u8 = 1;
const R_DQ: u8 = 2;
const R_SQ: u8 = 3;
const R_COMMENT: u8 = 4;
/// Inside an EEx comment, `<%#` to its `%>`, and HEEx's, `<%!--` to its `--%>`, across lines.
const R_EEXC: u8 = 5;
const R_EEXC_DASH: u8 = 6;
/// A `<style>`'s or a `<script>`'s text, to its closing tag.
const R_RAW: u8 = 7;
/// On [`R_TAG`], [`R_DQ`], [`R_SQ`]: the tag is a `<style>`'s or a `<script>`'s.
const RAW: u8 = 8;

/// What a template keeps while a line has one.
pub(super) struct Heex {
    /// HTML's state where the template's text stands (at the line's end once [`Heex::line`]).
    pub(super) html: State,
    /// The reader's state where the template's text stands.
    pub(super) r: u8,
    /// HTML's lexemes of the line's pass, on the scan's sink's side ([`Side`]: runs by
    /// Elixir's rules on the run sink, X-161).
    side: Side,
    /// The copy of the template's text on the line HTML's scanner lexes, kept for the next
    /// line's.
    buf: Vec<u8>,
    /// The line's islands the pass found, each where it starts and the reader's state there;
    /// the reader's state where the pass ended.
    marks: Vec<(usize, u8)>,
    r_end: u8,
    /// Whether the pass ran for this line.
    pub(super) line: bool,
    /// Where the text the pass read ends.
    end: usize,
    /// How much the line's templates have read ahead ([`Scan::heex_room`]).
    pub(super) read: usize,
    /// The template whose island this one stands in, as far as the line has read it: put back
    /// where this one closes, so what the line read of it isn't read again (X-260).
    pub(super) outer: Option<Box<Heex>>,
}

/// How many times its length a line's templates may read ahead: each one nested in another's
/// island reads the rest of the line.
const READS: usize = 8;

impl Heex {
    pub(super) fn new() -> Self {
        Heex {
            html: State::default(),
            r: R_TEXT,
            side: Side::default(),
            buf: Vec::new(),
            marks: Vec::new(),
            r_end: R_TEXT,
            line: false,
            end: 0,
            read: 0,
            outer: None,
        }
    }

    /// Ready for a line's start: no more than a store where the line before had no template.
    #[inline(always)]
    pub(super) fn start_line(&mut self) {
        self.line = false;
        if self.read > 0 {
            self.end_line();
        }
    }

    #[cold]
    #[inline(never)]
    fn end_line(&mut self) {
        self.read = 0;
        self.outer = None;
    }
}

/// Where the island whose `{` is at `q - 1` ends on the line (past its `}`), or `end`: braces
/// balanced, but for `\{` and `\}`, whatever strings and comments they stand in, as LiveView's
/// tokenizer finds it. Quotes paired here went wrong in `{"#{if a, do: "#fff"}"}` (X-231).
fn island_end(b: &[u8], mut q: usize, end: usize) -> usize {
    let mut depth = 1u32;
    while q < end {
        match b[q] {
            b'{' => depth += 1,
            b'}' => {
                depth -= 1;
                if depth == 0 {
                    return q + 1;
                }
            }
            b'\\' if matches!(b.get(q + 1), Some(b'{' | b'}')) => q += 1,
            _ => {}
        }
        q += 1;
    }
    end
}

/// Where the EEx tag whose text starts at `q` ends on the line (past its `%>`), or `end`.
fn eex_end(b: &[u8], q: usize, end: usize) -> usize {
    find_end(b, q, end, b"%>").unwrap_or(end)
}

/// Where `mark` first ends in `b[q..end]`, if it's there.
fn find_end(b: &[u8], q: usize, end: usize, mark: &[u8]) -> Option<usize> {
    b.get(q..end)?
        .windows(mark.len())
        .position(|w| w == mark)
        .map(|i| q + i + mark.len())
}

/// Where the EEx tag at `s` (its `<%`) ends on the line: a HEEx comment's past its `--%>`,
/// another's past its `%>`; `end` where it doesn't.
fn tag_end(b: &[u8], s: usize, end: usize) -> usize {
    if b[s..].starts_with(b"<%!--") {
        return find_end(b, s + 5, end, b"--%>").unwrap_or(end);
    }
    eex_end(b, s + 2, end)
}

/// The template's reader from `q` in state `r` to the next island's start (`{` or `<%`), or
/// `end`; the state there. A `<style>`'s or a `<script>`'s text has no islands (HEEx's): its tag
/// carries [`RAW`], and its text is [`R_RAW`] to its closing tag. Each state looks only for the
/// bytes that can end it, sixteen a step.
fn reader(b: &[u8], mut q: usize, end: usize, mut r: u8) -> (usize, u8) {
    while q < end {
        let raw = r & RAW;
        match r & !RAW {
            R_TEXT => {
                q = find_in(b, q, end, *b"{<");
                if q >= end {
                    break;
                }
                if b[q] == b'{' || b.get(q + 1) == Some(&b'%') {
                    return (q, r);
                }
                if b[q..].starts_with(b"<!--") {
                    r = R_COMMENT;
                    q += 4;
                    continue;
                }
                if b.get(q + 1)
                    .is_some_and(|&d| d.is_ascii_alphabetic() || matches!(d, b'/' | b'.' | b':'))
                {
                    r = if raw_tag(b, q + 1) {
                        R_TAG | RAW
                    } else {
                        R_TAG
                    };
                }
            }
            R_TAG => {
                q = find_in(b, q, end, *b"{<\"'>");
                if q >= end {
                    break;
                }
                match b[q] {
                    b'{' => return (q, r),
                    b'<' if b.get(q + 1) == Some(&b'%') => return (q, r),
                    b'"' => r = R_DQ | raw,
                    b'\'' => r = R_SQ | raw,
                    b'>' => {
                        r = if raw != 0 && (q == 0 || b[q - 1] != b'/') {
                            R_RAW
                        } else {
                            R_TEXT
                        };
                    }
                    _ => {}
                }
            }
            R_DQ | R_SQ => {
                let c = if r & !RAW == R_DQ { b'"' } else { b'\'' };
                q = find_in(b, q, end, [c]);
                if q >= end {
                    break;
                }
                r = R_TAG | raw;
            }
            R_COMMENT => {
                q = find_in(b, q, end, *b"-");
                if q >= end {
                    break;
                }
                if b[q..].starts_with(b"-->") {
                    r = R_TEXT;
                    q += 3;
                    continue;
                }
            }
            R_RAW => {
                q = find_in(b, q, end, *b"<");
                if q >= end {
                    break;
                }
                if b.get(q + 1) == Some(&b'/') && raw_tag(b, q + 2) {
                    r = R_TAG;
                }
            }
            _ => return (end, r),
        }
        q += 1;
    }
    (end, r)
}

/// Whether a tag's name at `q` is `style` or `script` (ASCII case aside), a raw text's.
fn raw_tag(b: &[u8], q: usize) -> bool {
    let w = |name: &[u8]| {
        b.len() >= q + name.len()
            && b[q..q + name.len()].eq_ignore_ascii_case(name)
            && !b
                .get(q + name.len())
                .is_some_and(|c| c.is_ascii_alphanumeric() || *c == b'-')
    };
    w(b"style") || w(b"script")
}

/// Where a single-line `~H` sigil's text from `p` ends: its closing delimiter (a `\` taking the
/// character after it), or the line's end.
fn sigil_end(b: &[u8], mut p: usize, closer: u8) -> usize {
    while p < b.len() {
        if b[p] == b'\\' {
            p += 2;
            continue;
        }
        if b[p] == closer {
            return p;
        }
        p += 1;
    }
    b.len()
}

thread_local! {
    /// A template's box a line API's scan left, for the next line's: a box and its vectors
    /// made once, not a line.
    static SPARE: std::cell::Cell<Option<Box<Heex>>> = const { std::cell::Cell::new(None) };
}

impl<K: Sink> Scan<'_, '_, K> {
    /// The template's box, made where a line first needs it (or the spare one).
    #[inline(always)]
    pub(super) fn heex(&mut self) -> &mut Heex {
        self.heex.get_or_insert_with(|| {
            SPARE
                .with(std::cell::Cell::take)
                .unwrap_or_else(|| Box::new(Heex::new()))
        })
    }

    /// The template's box kept for the next line's scan.
    #[cold]
    #[inline(never)]
    pub(super) fn spare_heex(&mut self) {
        if let Some(mut h) = self.heex.take() {
            h.start_line();
            SPARE.with(|s| s.set(Some(h)));
        }
    }

    /// Whether the line has room for one more template ([`READS`]): a `~H` past it is a raw
    /// sigil's text, as a line of `{~H` read its rest for each (X-260).
    #[cold]
    #[inline(never)]
    pub(super) fn heex_room(&self) -> bool {
        self.heex
            .as_ref()
            .is_none_or(|h| h.read <= READS * self.b.len())
    }

    /// A `~H` sigil opened: a template, HTML's and the reader's state fresh. One in another's
    /// island keeps that one ([`Heex::outer`]).
    #[cold]
    #[inline(never)]
    pub(super) fn heex_open(&mut self) {
        if self.in_template()
            && let Some(outer) = self.heex.take()
        {
            let mut h = Box::new(Heex::new());
            // (never 0 with one kept: [`Heex::start_line`])
            h.read = outer.read + 1;
            h.outer = Some(outer);
            self.heex = Some(h);
            return;
        }
        let h = self.heex();
        h.html = State::default();
        h.r = R_TEXT;
        h.line = false;
    }

    /// A template's closing delimiter at `q`: the one whose island it stands in goes on as the
    /// line read it.
    fn heex_close(&mut self, q: usize, sk: u8) -> usize {
        let h = self.heex();
        let read = h.read;
        if let Some(mut outer) = h.outer.take() {
            outer.read = read;
            self.heex = Some(outer);
        }
        self.str_close(q, sk)
    }

    /// A template's text from `p` of kind `sk`: HTML's spans to the next island (its opener
    /// written, its frame pushed: code to its end), the sigil's end, or the line's end (the
    /// template goes on).
    #[cold]
    #[inline(never)]
    pub(super) fn heex_text(&mut self, mut p: usize, sk: u8) -> usize {
        // a loop: a line of 60,000 comments was as many calls deep, past the stack (X-231)
        loop {
            let (e, more) = self.heex_piece(p, sk);
            if !more {
                return e;
            }
            p = e;
        }
    }

    /// [`Scan::heex_text`] to the next island or comment; whether the template's text goes on
    /// from there, past a comment.
    fn heex_piece(&mut self, p: usize, sk: u8) -> (usize, bool) {
        let b = self.b;
        let n = b.len();
        let heredoc = sk & HEREDOC != 0;
        let h = self.heex();
        let end = if heredoc {
            n
        } else if h.line && p <= h.end {
            // past an island: found when the text was opened, not looked for from each island's
            // end again (X-237)
            h.end
        } else {
            // (an island ran past the end the pass read to: the text after it is read anew)
            h.line = false;
            sigil_end(b, p, CLOSER[usize::from(sk & 7)])
        };
        let mut p = p;
        let r = self.heex().r;
        if matches!(r, R_EEXC | R_EEXC_DASH) {
            // an EEx comment from a line before
            let mark: &[u8] = if r == R_EEXC { b"%>" } else { b"--%>" };
            let Some(e) = find_end(b, p, end, mark) else {
                self.put(p, end, COMMENT);
                if end < n {
                    return (self.heex_close(end, sk), false);
                }
                self.mode = M_STRING;
                self.suspend(sk);
                return (n, false);
            };
            self.put(p, e, COMMENT);
            self.heex().r = R_TEXT;
            p = e;
        }
        if !self.heex().line {
            self.html_pass(p, end);
        }
        // the pass's next island from `p`, and the reader's state there
        let h = self.heex();
        let (q, r) = match h.marks.get(h.marks.partition_point(|m| m.0 < p)) {
            Some(&m) => m,
            None => (end, h.r_end),
        };
        h.r = r;
        self.write_html(p, q);
        if q < end {
            return self.island_open(q, sk);
        }
        if end < n {
            return (self.heex_close(end, sk), false);
        }
        self.mode = M_STRING;
        self.suspend(sk);
        (n, false)
    }

    /// An island at `q` (`{`, `<%=`, `<%`, `<%#`): its opener, and code to its end; an EEx
    /// comment to its `%>` here, the template's text after it (`true`).
    fn island_open(&mut self, q: usize, sk: u8) -> (usize, bool) {
        let b = self.b;
        if b[q] == b'{' {
            self.put(q, q + 1, EMBED_BEGIN);
            self.suspend(sk);
            self.push(F_ISLAND);
            return (q + 1, false);
        }
        // `<%`: an EEx or a HEEx comment to its end, across lines
        let dash = b[q..].starts_with(b"<%!--");
        if dash || b.get(q + 2) == Some(&b'#') {
            let (from, mark): (usize, &[u8]) = if dash {
                (q + 5, b"--%>")
            } else {
                (q + 3, b"%>")
            };
            let Some(e) = find_end(b, from, b.len(), mark) else {
                self.put(q, b.len(), COMMENT);
                self.heex().r = if dash { R_EEXC_DASH } else { R_EEXC };
                self.mode = M_STRING;
                self.suspend(sk);
                return (b.len(), false);
            };
            self.put(q, e, COMMENT);
            return (e, true);
        }
        let e = if b.get(q + 2) == Some(&b'=') {
            q + 3
        } else {
            q + 2
        };
        self.put(q, e, EMBED_BEGIN);
        self.suspend(sk);
        self.push(F_EEX);
        (e, false)
    }

    /// The `}` at `p` closing an island: the template goes on.
    #[cold]
    #[inline(never)]
    pub(super) fn island_close(&mut self, p: usize, len: usize) -> usize {
        self.pop();
        self.carried &= !BRACES_MASK;
        self.put(p, p + len, EMBED_END);
        let sk = self.resume();
        if sk & KIND != K_HEEX {
            // a template lost past the strings kept: code goes on
            return p + len;
        }
        self.heex_text(p + len, sk)
    }

    /// Where the comment at `p` ends on a line with a template: at the `}` or `%>` that ends the
    /// island it stands in, else at the line's end. LiveView finds an island's `}` by counting
    /// braces before Elixir reads the code, a comment's too (`{# render inside }`), over lines
    /// ([`BRACES_MASK`]); EEx ends a tag at the first `%>`. An island whose template is lost past
    /// the strings kept ends no comment: [`Scan::heex`] is no sign of one, as a block keeps it
    /// where a line's state doesn't.
    #[cold]
    #[inline(never)]
    pub(super) fn island_comment(&mut self, p: usize) -> usize {
        let b = self.b;
        let n = b.len();
        if !self.in_template() {
            return n;
        }
        let levels = self.depth.min(LEVELS);
        let mut nested = false;
        for i in 0..levels {
            match self.frame(i) {
                // as far down as `percent_close` looks
                F_EEX if i < 6 => return find_end(b, p, n, b"%>").map_or(n, |e| e - 2),
                // code's own braces are open: a `}` in the comment isn't the island's
                F_ISLAND if nested => return n,
                F_ISLAND => {
                    let mut open = (self.carried & BRACES_MASK) >> ARG_BRACES;
                    let mut q = p;
                    while q < n {
                        match b[q] {
                            b'\\' if matches!(b.get(q + 1), Some(b'{' | b'}')) => q += 1,
                            b'{' => open = open.saturating_add(1),
                            b'}' if open == 0 => return q,
                            b'}' => open -= 1,
                            _ => {}
                        }
                        q += 1;
                    }
                    self.carried = self.carried & !BRACES_MASK | open.min(15) << ARG_BRACES;
                    return n;
                }
                F_TUPLE | F_INTERP => nested = true,
                _ => {}
            }
        }
        n
    }

    /// `%` at `p`: an EEx tag's `%>` closing its island, the frames left open in it dropped; a
    /// plain `%` elsewhere.
    #[inline(always)]
    pub(super) fn percent(&mut self, p: usize) -> usize {
        if self.b.get(p + 1) == Some(&b'>') && self.depth > 0 {
            return self.percent_close(p);
        }
        p + 1
    }

    #[cold]
    #[inline(never)]
    fn percent_close(&mut self, p: usize) -> usize {
        let levels = self.depth.min(LEVELS);
        let mut i = 0;
        while i < levels.min(6) {
            if self.frame(i) == F_EEX {
                for _ in 0..i {
                    self.pop();
                }
                return self.island_close(p, 2);
            }
            i += 1;
        }
        p + 1
    }

    /// The line from `p` to `end` through HTML's scanner, from [`Heex::html`], on a copy of that
    /// text alone (a line of many sigils was copied and lexed whole for each, X-237) with each
    /// island blanked, and a component's or a slot's name a tag's. Its lexemes onto
    /// [`Heex::side`], HTML's state to the line's end.
    fn html_pass(&mut self, p: usize, end: usize) {
        let b = self.b;
        let mut buf = std::mem::take(&mut self.heex().buf);
        buf.clear();
        buf.extend_from_slice(b.get(p..end).unwrap_or_default());
        let mut marks = std::mem::take(&mut self.heex().marks);
        marks.clear();
        let mut r = self.heex().r;
        let mut q = p;
        while q < end {
            let (s, r2) = reader(b, q, end, r);
            // `<.link`, `</.link`, `<:item`: a name HTML's scanner takes for a tag's
            let mut i = find_in(b, q, s, *b"<");
            while i < s {
                let j = if b.get(i + 1) == Some(&b'/') {
                    i + 2
                } else {
                    i + 1
                };
                if j < end && matches!(b[j], b'.' | b':') {
                    buf[j - p] = b'x';
                }
                i = find_in(b, i + 1, s, *b"<");
            }
            r = r2;
            if s >= end {
                break;
            }
            marks.push((s, r));
            let e = if b[s] == b'{' {
                island_end(b, s + 1, end)
            } else {
                tag_end(b, s, end)
            };
            let island = &mut buf[s - p..e - p];
            island.fill(b' ');
            if r & !RAW == R_TAG && b[..s].trim_ascii_end().ends_with(b"=") {
                // an attribute's value: a quoted one of the island's width to HTML's scanner
                // (its last byte a character's own: an island left open to the line's end may
                // end inside one)
                if e - s >= 2 && b[e - 1] < 0x80 {
                    island[0] = b'"';
                    island[e - s - 1] = b'"';
                } else {
                    island[0] = b'x';
                }
            }
            q = e;
        }
        let Some(h) = self.heex.as_mut() else {
            return;
        };
        h.marks = marks;
        h.r_end = r;
        self.k.side_lex(
            &mut h.side,
            (HTML_KIND, Side::NO_GAP),
            &mut h.html,
            |st, out| crate::html::line(&buf, st, out),
            |st, out, rules, runs| crate::html::line_runs(&buf, st, out, rules, runs),
        );
        h.side.shift(p);
        h.buf = buf;
        h.line = true;
        h.end = end;
        h.read += end - p;
    }

    /// The line's HTML in `p..q` written, the text between its tokens plain.
    fn write_html(&mut self, p: usize, q: usize) {
        if let Some(h) = self.heex.as_mut() {
            self.k
                .side_write(&mut self.out, &mut h.side, p, q, HTML_KIND, Side::NO_GAP);
        }
    }

    /// The state of a line that ends in a template's text: HTML's, with this scanner's frames
    /// below the sigil (four levels), its depth and the reader's state in with 12, the sigil's
    /// kind in with 13 (never 0: the layout's mark).
    #[cold]
    #[inline(never)]
    pub(super) fn state_heex(&self, sk: u8) -> State {
        let h = self.heex.as_ref();
        let mut s = h.map_or_else(State::default, |h| h.html);
        if s.withs[9..14] != [0; 5] {
            // HTML's embed reached the withs kept here: its state lost
            s = State::default();
        }
        let d = self.depth.min(4);
        let f = (self.frames & 0xffff) as u16 & ((1u32 << (4 * u32::from(d))) - 1) as u16;
        s.withs[10..12].copy_from_slice(&f.to_le_bytes());
        s.withs[12] = d | h.map_or(R_TEXT, |h| h.r) << 3;
        s.withs[13] = sk;
        s
    }

    /// [`Scan::load`] of a line that starts in a template's text ([`Scan::state_heex`]).
    #[cold]
    #[inline(never)]
    pub(super) fn load_heex(&mut self, state: &State) {
        let sk = state.withs[13];
        let d = state.withs[12] & 7;
        self.frames = u128::from(u16::from_le_bytes([state.withs[10], state.withs[11]]));
        self.depth = d;
        self.strs = u64::from(sk);
        self.ctx = 0;
        self.mode = M_STRING;
        self.carried = 0;
        let mut html = *state;
        html.withs[9..14].fill(0);
        let h = self.heex();
        h.html = html;
        h.r = state.withs[12] >> 3;
        h.line = false;
    }

    /// HTML's state below an island a line ends in, kept in withs 9 to 12 where it can be (its
    /// stack's top three levels, no embed): with 9 its mark, depth and the reader's state.
    #[cold]
    #[inline(never)]
    pub(super) fn html_below(&self, s: &mut State) {
        let Some(h) = self.heex.as_ref() else {
            return;
        };
        let html = &h.html;
        let k = usize::from(html.depth);
        // the reader's state below an island: a tag's (a raw element's too) or the text's
        let mut tag = 0x80 | (h.r & 1) << 3 | (h.r & RAW) << 1;
        if k <= 3 && html.arg == 0 && html.withs.iter().all(|&w| w == 0) {
            s.withs[10..10 + k].copy_from_slice(&html.levels[..k]);
            tag |= k as u8;
        }
        s.withs[9] = tag;
    }

    /// [`Scan::load`]'s HTML below an island ([`Scan::html_below`]).
    #[cold]
    #[inline(never)]
    pub(super) fn load_below(&mut self, state: &State) {
        let tag = state.withs[9];
        let k = usize::from(tag & 7);
        let mut html = State::default();
        html.levels[..k].copy_from_slice(&state.withs[10..10 + k]);
        html.depth = k as u8;
        let h = self.heex();
        h.html = html;
        h.r = (tag >> 3) & 1 | (tag >> 1) & RAW;
        h.line = false;
    }
}
