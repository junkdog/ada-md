//! Stage 3's inlines: a block's lines into runs, from set bit to set bit of the marks. The runs are
//! the working state: an opener is the front of the text run after it until its closer comes, and what
//! isn't that simple gets runs of its own for the block's end to pair.
//!
//! Every look ahead is bounded, so that a block takes time in its length whatever it holds: by the
//! spec's own limits, by what an earlier one found ([`Scratch::no_ticks`] and its like), and past those
//! by the block's [`Scratch::fuel`], which what finds nothing is paid from.

use std::ops::Range;

use memchr::memmem;

use super::blocks::{Blocks, Seg};
use super::index::Word;
use super::out::Out;
use super::punct::punct;
use super::scan::{self, Closer, Tag};
use crate::doc::{ImageSize, InlineStyle, LinkId, LinkKind, LinkRef, Run, RunKind, TextRange, tex};
use crate::links;

/// The text a block's inlines are read from: the note, or a piece of it rewritten (a cell with an
/// escaped pipe) that stands at `base` of the document's text.
#[derive(Clone, Copy)]
pub struct Source<'a> {
    pub text: &'a str,
    pub marks: &'a [Word],
    pub base: u32,
}

/// Characters that may open or close emphasis. While a block's pair as they are read, one that waits
/// for its closer is the front of the run at `run`, text and all; once they don't
/// ([`Inline::settle`]), each has a run of its own there.
#[derive(Clone, Copy)]
struct Delim {
    run: u32,
    ch: u8,
    open: bool,
    close: bool,
    /// Its characters left, and how many it had.
    n: u32,
    of: u32,
}

/// A `[` (or `![`) that may open a link, or the first of a `[[`.
#[derive(Clone, Copy)]
struct Bracket {
    run: u32,
    /// Past its `[`.
    p: u32,
    line: u32,
    /// How many links and delimiters there were before it.
    links: u32,
    delims: u32,
    image: bool,
}

/// Brackets open, innermost last. A link holds no other, so one that closes makes text of those around
/// it but for images: all but images below `dead`, rather than a mark on each, which a line of many
/// links after many `[` paid for each time.
#[derive(Default)]
struct Brackets {
    open: Vec<Bracket>,
    dead: usize,
}

impl Brackets {
    /// The innermost, closed, and whether it may still be a link.
    fn pop(&mut self) -> Option<(Bracket, bool)> {
        let top = self.open.pop()?;
        let at = self.open.len();
        let live = top.image || at >= self.dead;
        self.dead = self.dead.min(at);
        Some((top, live))
    }

    /// Those from byte `p` of the text on are closed with what held them.
    fn back_to(&mut self, p: u32) {
        while self.open.last().is_some_and(|b| b.p >= p) {
            self.open.pop();
        }
        self.dead = self.dead.min(self.open.len());
    }

    fn clear(&mut self) {
        self.open.clear();
        self.dead = 0;
    }
}

/// Display math found in a paragraph. The `i`th's place is the run of kind [`Display::place`]: runs move
/// while a block is read, so where that is isn't known before its end.
pub struct Display {
    pub tex: String,
    /// Its lines.
    pub from: u32,
    pub to: u32,
}

impl Display {
    pub fn place(i: usize) -> RunKind {
        RunKind::Math(u32::MAX - i as u32)
    }
}

/// Where a block's display math goes.
#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub enum Displays {
    /// With the text: a heading or a cell holds no block.
    #[default]
    Inline,
    /// On lines of its own, in a paragraph.
    Apart,
    /// The same, in a tight item's text, but for one that starts it.
    PastText,
}

#[derive(Default)]
pub struct Scratch {
    pub math: Displays,
    pub displays: Vec<Display>,
    /// Whether a `==` was met: the block may hold a highlight.
    pub lit: bool,
    /// Where code and math are in the note, for what asks ([`super::code_of`]).
    pub code: Option<Vec<Range<usize>>>,
    delims: Vec<Delim>,
    /// The block's emphasis waits for its end, or a link's.
    late: bool,
    brackets: Brackets,
    wikis: Brackets,
    /// The openers an emphasis may still close, and what was paired ([`Inline::emphasis`]).
    waiting: Vec<u32>,
    pairs: Vec<(u32, u32, InlineStyle)>,
    /// Where each of the block's links opened, from [`Inline::read`]'s first on; and whether one was added
    /// after a link inside it.
    opened: Vec<u32>,
    unordered: bool,
    joined: String,
    /// The lengths of backtick runs, under 63, that close nothing from where the block is read on.
    no_ticks: u64,
    /// The same for [`Closer`]s of inline HTML, a bit each.
    no_html: u8,
    /// No inline math opened before these closes: what opens on a backtick apart.
    no_math: [usize; 2],
    /// The bytes look aheads that find nothing may still read in this block.
    fuel: usize,
}

pub struct Inline<'a, 's, 'n> {
    pub src: Source<'a>,
    /// Each line's text, blanks before it off, its line end too.
    pub lines: &'a [Seg],
    /// The first line's number, from 1.
    pub first: u32,
    pub blocks: &'a Blocks,
    /// What a line's end without two blanks or a `\` shows as.
    pub soft: RunKind,
    pub out: &'s mut Out<'n>,
    pub s: &'s mut Scratch,
}

/// A place in a block: a line of it, and a byte of the text on the line.
type At = (usize, usize);

/// The first bit from `p` on of the words `of` picks; `end` or past it when none is before `end`.
#[inline(always)]
pub fn next(marks: &[Word], p: usize, end: usize, of: impl Fn(&Word) -> u64) -> usize {
    // the 64 bytes from `p` on: most gaps are shorter, and a word's end is nowhere in particular
    let (mut w, s) = (p / 64, p % 64);
    let mut bits = of(&marks[w]) >> s | of(&marks[w + 1]) << 1 << (63 - s);
    if bits != 0 {
        return p + bits.trailing_zeros() as usize;
    }
    // the next word again, for its bits past those 64
    loop {
        w += 1;
        if w * 64 >= end {
            return end;
        }
        bits = of(&marks[w]);
        if bits != 0 {
            return w * 64 + bits.trailing_zeros() as usize;
        }
    }
}

/// How many delimiters wait for their closers before a block's emphasis is left for its end.
const WAITING: usize = 16;

/// A block's fuel: this, and [`FUEL_PER_BYTE`] for each of its bytes. Far past what a note that means
/// something needs, and little enough that a megabyte of `$1$1…` takes a fraction of a second.
const FUEL: usize = 64 << 10;
const FUEL_PER_BYTE: usize = 64;

/// What a byte of an image's alt text put together of several runs takes of the fuel.
const COPIED: usize = 16;

/// The longest label of a link or footnote, as CommonMark has it.
const LABEL: usize = 999;

/// A paragraph's lines from a place on, a newline between them.
#[derive(Clone, Copy)]
struct Walk<'a> {
    b: &'a [u8],
    lines: &'a [Seg],
    k: usize,
    p: usize,
}

impl scan::Read for Walk<'_> {
    fn byte(&self) -> Option<u8> {
        match self.p < self.lines[self.k].1 as usize {
            true => Some(self.b[self.p]),
            false => (self.k + 1 < self.lines.len()).then_some(b'\n'),
        }
    }
    fn step(&mut self) {
        if self.p < self.lines[self.k].1 as usize {
            self.p += 1;
        } else {
            self.k += 1;
            self.p = self.lines[self.k].0 as usize;
        }
    }
}

impl Inline<'_, '_, '_> {
    #[inline(always)]
    fn push(&mut self, from: usize, to: usize, line: usize, style: InlineStyle, kind: RunKind) {
        let text = TextRange {
            start: from as u32 + self.src.base,
            end: to as u32 + self.src.base,
        };
        let run = Run::new(text, style, None, self.first + line as u32, kind);
        self.out.runs.push(run);
    }

    #[inline(always)]
    fn text(&mut self, from: usize, to: usize, line: usize) {
        if from < to {
            self.push(from, to, line, InlineStyle::NONE, RunKind::Text);
        }
    }

    /// A run of text the source doesn't hold.
    fn made(&mut self, text: &str, line: usize, style: InlineStyle, kind: RunKind) {
        let text = self.out.add(text);
        let run = Run::new(text, style, None, self.first + line as u32, kind);
        self.out.runs.push(run);
    }

    fn line_end(&self, k: usize) -> usize {
        self.lines[k].1 as usize
    }

    /// The bytes from `at` to the block's end, the markers of the containers between its lines too.
    fn left(&self, at: At) -> usize {
        self.line_end(self.lines.len() - 1).saturating_sub(at.1)
    }

    /// `bytes` read for nothing.
    fn burn(&mut self, bytes: usize) {
        self.s.fuel = self.s.fuel.saturating_sub(bytes);
    }

    /// The block's runs, pushed to [`Out::runs`].
    pub fn read(&mut self) {
        let b = self.src.text.as_bytes();
        let start = self.out.runs.len();
        let first_link = self.out.links.len();
        self.s.fuel = FUEL + FUEL_PER_BYTE * self.left((0, self.lines[0].0 as usize));
        self.s.no_ticks = 0;
        self.s.no_html = 0;
        self.s.no_math = [0; 2];
        // runs were left empty or in pieces
        let mut dirty = false;
        let lines = self.lines;
        let (mut k, mut t) = (0, lines[0].0 as usize);
        // an escaped byte: no `!` before a `[`, and no `\` at a line's end
        let mut escaped = usize::MAX;
        let mut p = t;
        loop {
            let end = lines[k].1 as usize;
            let m = match p < end {
                true => next(self.src.marks, p, end, |w| w.any),
                false => end,
            };
            if m >= end {
                // most lines end in neither a blank nor a backslash
                if end > t && b[end - 1] > b' ' && b[end - 1] != b'\\' {
                    self.text(t, end, k);
                    k += 1;
                    if k == lines.len() {
                        break;
                    }
                    self.push(end, end, k - 1, InlineStyle::NONE, self.soft);
                    (t, p) = (lines[k].0 as usize, lines[k].0 as usize);
                    continue;
                }
                let mut to = end;
                while to > t && scan::ws(b[to - 1]) {
                    to -= 1;
                }
                if k + 1 == lines.len() {
                    self.text(t, to, k);
                    break;
                }
                let slash = end > t && b[end - 1] == b'\\' && escaped != end - 1;
                let from = lines[k].0 as usize;
                let blanks = b[from..end].iter().rev().take(2);
                let kind = match slash || blanks.filter(|&&c| scan::ws(c)).count() == 2 {
                    true => RunKind::HardBreak,
                    false => self.soft,
                };
                self.text(t, to - usize::from(slash), k);
                self.push(end, end, k, InlineStyle::NONE, kind);
                k += 1;
                (t, p) = (lines[k].0 as usize, lines[k].0 as usize);
                continue;
            }
            match b[m] {
                b'`' => {
                    let n = run_of(b, m, end);
                    let Some((line, q)) = self.ticks((k, m + n), n) else {
                        p = m + n;
                        continue;
                    };
                    self.text(t, m, k);
                    self.code((k, m + n), (line, q));
                    (k, p) = (line, q + n);
                    t = p;
                }
                b'\\' => {
                    p = m + 1;
                    if p < end && b[p].is_ascii_punctuation() {
                        self.text(t, m, k);
                        (t, escaped, dirty) = (p, p, true);
                        p += 1;
                    }
                }
                ch @ (b'*' | b'_' | b'~') => {
                    let n = run_of(b, m, end);
                    p = m + n;
                    let (open, close) = self.flanks(ch, n, m, k);
                    if !open && !close || ch == b'~' && n > 2 {
                        continue;
                    }
                    if !self.s.late {
                        if close && let Some(o) = self.s.delims.last() {
                            if o.ch == ch && o.n == n as u32 && n <= 2 {
                                self.text(t, m, k);
                                self.pair();
                                t = p;
                                continue;
                            }
                            if self.s.delims.iter().any(|o| o.ch == ch) {
                                self.settle(&mut t, k);
                            }
                        }
                        if !self.s.late {
                            if !open {
                                continue;
                            }
                            if self.s.delims.len() < WAITING {
                                self.text(t, m, k);
                                self.wait(ch, n, (open, close));
                                t = m;
                                continue;
                            }
                            self.settle(&mut t, k);
                        }
                    }
                    self.text(t, m, k);
                    self.wait(ch, n, (open, close));
                    self.text(m, p, k);
                    (t, dirty) = (p, true);
                }
                b'=' => {
                    p = m + run_of(b, m, end);
                    self.s.lit = true;
                }
                b'<' => {
                    if let Some((n, email)) = scan::autolink(&b[m..end]) {
                        self.text(t, m, k);
                        p = m + n;
                        t = p;
                        let kind = match email {
                            true => LinkKind::Email,
                            false => LinkKind::Autolink,
                        };
                        let id = self.link(m, &self.src.text[m + 1..p - 1], "", kind, k);
                        self.push(m + 1, p - 1, k, InlineStyle::NONE, RunKind::Text);
                        self.set_link(self.out.runs.len() - 1, id);
                    } else if let Some((line, q)) = self.html((k, m)) {
                        self.text(t, m, k);
                        if let [_, b'b' | b'B', b'r' | b'R', c, ..] = b[m..]
                            && !c.is_ascii_alphanumeric()
                        {
                            self.push(m, m, k, InlineStyle::NONE, RunKind::HardBreak);
                        }
                        (k, p) = (line, q);
                        (t, dirty) = (p, true);
                    } else {
                        p = m + 1;
                    }
                }
                b'&' => {
                    p = m + 1;
                    let mut made = std::mem::take(&mut self.s.joined);
                    made.clear();
                    if let Some(n) = super::entities::read(&b[m..end], &mut made) {
                        self.text(t, m, k);
                        self.made(&made, k, InlineStyle::NONE, RunKind::Text);
                        p = m + n;
                        (t, dirty) = (p, true);
                    }
                    self.s.joined = made;
                }
                b'$' => match self.math((k, m)) {
                    Some((line, q)) => {
                        self.text(t, m, k);
                        self.typeset((k, m), (line, q), self.out.runs.len() > start);
                        (k, p) = (line, q);
                        t = p;
                    }
                    None => p = m + 1,
                },
                b'[' => {
                    let image = m > t && b[m - 1] == b'!' && escaped != m - 1;
                    let from = m - usize::from(image);
                    self.settle(&mut t, k);
                    self.text(t, from, k);
                    let opened = Bracket {
                        run: self.out.runs.len() as u32,
                        p: m as u32 + 1,
                        line: k as u32,
                        links: self.out.links.len() as u32,
                        delims: self.s.delims.len() as u32,
                        image,
                    };
                    if m + 1 < end && b[m + 1] == b'[' {
                        self.s.wikis.open.push(opened);
                    }
                    self.s.brackets.open.push(opened);
                    self.text(from, m + 1, k);
                    p = m + 1;
                    (t, dirty) = (p, true);
                }
                b']' => {
                    p = m + 1;
                    let top = self.s.brackets.pop();
                    if b[..end].get(p) == Some(&b']')
                        && let Some((wiki, true)) = self.s.wikis.pop()
                        && self.wiki(&wiki, (k, m), t)
                    {
                        self.s.brackets.back_to(wiki.p);
                        p = m + 2;
                        (t, dirty) = (p, true);
                        continue;
                    }
                    if let Some((top, true)) = top
                        && let Some((line, q)) = self.close(&top, (k, m), t)
                    {
                        self.s.brackets.back_to(top.p);
                        self.s.wikis.back_to(top.p);
                        (k, p) = (line, q);
                        (t, dirty) = (p, true);
                    }
                }
                _ => p = m + 1,
            }
        }
        if self.s.late {
            self.emphasis(0);
            self.s.late = false;
        } else if !self.s.delims.is_empty() {
            // what opened and never closed is text, in pieces
            self.s.delims.clear();
            dirty = true;
        }
        if dirty {
            self.sweep(start);
        }
        if std::mem::take(&mut self.s.unordered) {
            self.order(start, first_link);
        }
        self.s.opened.clear();
        self.s.brackets.clear();
        self.s.wikis.clear();
    }

    /// A delimiter of `n` `ch`s, its text the front of the next run pushed, waits for what pairs it.
    #[inline(always)]
    fn wait(&mut self, ch: u8, n: usize, (open, close): (bool, bool)) {
        self.s.delims.push(Delim {
            run: self.out.runs.len() as u32,
            ch,
            open,
            close,
            n: n as u32,
            of: n as u32,
        });
    }

    /// The last delimiter waiting and one of its kind and length just read: what is between is
    /// styled, and the opener taken off its front.
    #[inline(always)]
    fn pair(&mut self) {
        let Some(o) = self.s.delims.pop() else {
            return;
        };
        let style = match (o.ch, o.n) {
            (b'~', _) => InlineStyle::STRIKE,
            (_, 1) => InlineStyle::EMPH,
            _ => InlineStyle::STRONG,
        };
        let at = o.run as usize;
        for run in &mut self.out.runs[at..] {
            run.style = run.style | style;
        }
        let front = &mut self.out.runs[at].text;
        front.start += o.n;
        if front.is_empty() {
            self.out.runs.remove(at);
        }
    }

    /// Give each delimiter waiting a run of its own, the last one's maybe still to be written from
    /// `t`, and leave the block's emphasis for later: a bracket was met, or a closer that is not
    /// simply the last opener's.
    #[inline(never)]
    fn settle(&mut self, t: &mut usize, k: usize) {
        if std::mem::replace(&mut self.s.late, true) {
            return;
        }
        for i in (0..self.s.delims.len()).rev() {
            let Delim { run, n, .. } = self.s.delims[i];
            let at = run as usize;
            if at == self.out.runs.len() {
                self.text(*t, *t + n as usize, k);
                *t += n as usize;
                continue;
            }
            let mut front = self.out.runs[at];
            if front.text.end - front.text.start == n {
                continue;
            }
            self.out.runs[at].text.start += n;
            front.text.end = front.text.start + n;
            self.out.runs.insert(at, front);
            for later in &mut self.s.delims[i + 1..] {
                later.run += 1;
            }
        }
    }

    /// The run of `n` backticks that closes a code span from `at` on.
    fn ticks(&mut self, at: At, n: usize) -> Option<At> {
        let known = if n < 63 { 1u64 << n } else { 0 };
        if self.s.no_ticks & known != 0 || known == 0 && self.s.fuel == 0 {
            return None;
        }
        let b = self.src.text.as_bytes();
        let (mut k, mut p) = at;
        loop {
            let end = self.line_end(k);
            while p < end {
                p = next(self.src.marks, p, end, |w| w.ticks);
                if p >= end {
                    break;
                }
                let run = run_of(b, p, end);
                if run == n {
                    return Some((k, p));
                }
                p += run;
            }
            k += 1;
            if k == self.lines.len() {
                break;
            }
            p = self.lines[k].0 as usize;
        }
        self.s.no_ticks |= known;
        if known == 0 {
            self.burn(self.left(at));
        }
        None
    }

    fn code(&mut self, from: At, to: At) {
        let b = self.src.text.as_bytes();
        self.found_code(from.1, to.1);
        let strip = |s: &[u8]| {
            s.len() > 1 && s[0] == b' ' && s[s.len() - 1] == b' ' && s.iter().any(|&c| c != b' ')
        };
        if from.0 == to.0 {
            let (mut a, mut z) = (from.1, to.1);
            if b[a] == b' ' && strip(&b[a..z]) {
                (a, z) = (a + 1, z - 1);
            }
            self.push(a, z, from.0, InlineStyle::CODE, RunKind::Text);
            return;
        }
        let joined = self.join(from, to, " ");
        let text = match strip(joined.as_bytes()) {
            true => &joined[1..joined.len() - 1],
            false => &joined[..],
        };
        self.made(text, from.0, InlineStyle::CODE, RunKind::Text);
        self.s.joined = joined;
    }

    /// Bytes `from..to` are code or math, where that is asked. A cell rewritten is no part of the note.
    #[inline(always)]
    fn found_code(&mut self, from: usize, to: usize) {
        if let Some(code) = &mut self.s.code
            && self.src.base == 0
        {
            code.push(from..to);
        }
    }

    /// The text from `from` to `to`, its lines joined by `by`, in the scratch string (to be given
    /// back).
    fn join(&mut self, from: At, to: At, by: &str) -> String {
        let mut out = std::mem::take(&mut self.s.joined);
        out.clear();
        for k in from.0..=to.0 {
            let a = match k == from.0 {
                true => from.1,
                false => self.lines[k].0 as usize,
            };
            let z = match k == to.0 {
                true => to.1,
                false => self.line_end(k),
            };
            if k > from.0 {
                out.push_str(by);
            }
            out.push_str(&self.src.text[a..z]);
        }
        out
    }

    /// The TeX from `from` to `to`, in the scratch string (to be given back). Its lines keep what they are
    /// indented by past the least of them, as it shows as code where it isn't typeset.
    fn tex(&mut self, from: At, to: At) -> String {
        if from.0 == to.0 {
            return self.join(from, to, "\n");
        }
        let b = self.src.text.as_bytes();
        let indent = |k: usize| {
            let before = b[..self.lines[k].0 as usize].iter().rev();
            before.take_while(|&&c| matches!(c, b' ' | b'\t')).count()
        };
        let least = (from.0 + 1..=to.0).map(indent).min().unwrap_or(0);
        let mut out = std::mem::take(&mut self.s.joined);
        out.clear();
        out.push_str(&self.src.text[from.1..self.line_end(from.0)]);
        for k in from.0 + 1..=to.0 {
            let start = self.lines[k].0 as usize;
            let end = match k == to.0 {
                true => to.1,
                false => self.line_end(k),
            };
            out.push('\n');
            out.push_str(&self.src.text[start - (indent(k) - least)..end]);
        }
        out
    }

    /// Whether the `n` `ch`s at `m` may open and close emphasis.
    fn flanks(&self, ch: u8, n: usize, m: usize, k: usize) -> (bool, bool) {
        let (from, end, p) = (self.lines[k].0 as usize, self.line_end(k), m + n);
        let b = self.src.text.as_bytes();
        let before = match m > from {
            true if b[m - 1].is_ascii() => char::from(b[m - 1]),
            true => self.src.text[from..m].chars().next_back().unwrap_or(' '),
            false => ' ',
        };
        let after = match p < end {
            true if b[p].is_ascii() => char::from(b[p]),
            true => self.src.text[p..end].chars().next().unwrap_or(' '),
            false => ' ',
        };
        // letters on both sides, as most of `snake_case` is
        if ch == b'_' && before.is_ascii_alphanumeric() && after.is_ascii_alphanumeric() {
            return (false, false);
        }
        let (wb, wa) = (before.is_whitespace(), after.is_whitespace());
        let (pb, pa) = (punct(before), punct(after));
        let inside = ch == b'*' || ch == b'~' && n > 1;
        let open = !wa && (wb || pb || inside && (!pa || ch == b'~'));
        let close = !wb && (wa || pa || inside && !pb);
        (open, close)
    }

    /// Pair the delimiters from `bottom` on by the spec's rule, and drop them. The openers that may
    /// still be closed are a stack: a pair takes all between it off, and a closer that finds none
    /// leaves word of how far down it looked, so none is looked at more than a few times.
    fn emphasis(&mut self, bottom: usize) {
        let d = &mut self.s.delims;
        if d.len() < bottom + 2 {
            return d.truncate(bottom);
        }
        let (runs, waiting, pairs) = (&mut self.out.runs, &mut self.s.waiting, &mut self.s.pairs);
        waiting.clear();
        pairs.clear();
        // how much of the stack holds no opener for a closer of each kind
        let mut floor = [[0; 6]; 3];
        for c in bottom..d.len() {
            let mut closer = d[c];
            let kind = match closer.ch {
                b'*' => 0,
                b'_' => 1,
                _ => 2,
            };
            let slot = closer.of as usize % 3 + 3 * usize::from(closer.open);
            while closer.close && closer.n > 0 {
                let opener = (floor[kind][slot]..waiting.len()).rev().find(|&i| {
                    let o = &d[waiting[i] as usize];
                    o.ch == closer.ch
                        && match closer.ch {
                            b'~' => o.of == closer.of,
                            _ => {
                                !(o.close || closer.open)
                                    || !(o.of + closer.of).is_multiple_of(3)
                                    || closer.of.is_multiple_of(3)
                            }
                        }
                });
                let Some(at) = opener else {
                    floor[kind][slot] = waiting.len();
                    break;
                };
                let o = &mut d[waiting[at] as usize];
                let both = o.n.min(closer.n);
                let (take, style) = match closer.ch {
                    b'~' => (both, InlineStyle::STRIKE),
                    _ if both > 1 => (2, InlineStyle::STRONG),
                    _ => (1, InlineStyle::EMPH),
                };
                pairs.push((o.run + 1, closer.run, style));
                runs[o.run as usize].text.end -= take;
                runs[closer.run as usize].text.start += take;
                o.n -= take;
                closer.n -= take;
                waiting.truncate(at + usize::from(o.n > 0));
                for f in floor.as_flattened_mut() {
                    *f = waiting.len().min(*f);
                }
            }
            if closer.open && closer.n > 0 {
                d[c].n = closer.n;
                waiting.push(c as u32);
            }
        }
        d.truncate(bottom);
        style(runs, pairs);
    }

    /// Runs left empty go, and text in pieces becomes one run.
    fn sweep(&mut self, start: usize) {
        let runs = &mut self.out.runs;
        let mut to = start;
        for i in start..runs.len() {
            let r = runs[i];
            if r.is_text() {
                if r.text.is_empty() && !r.style.contains(InlineStyle::CODE) {
                    continue;
                }
                if to > start {
                    let last = &mut runs[to - 1];
                    if last.is_text()
                        && last.text.end == r.text.start
                        && (last.style, last.link(), last.src_line)
                            == (r.style, r.link(), r.src_line)
                    {
                        last.text.end = r.text.end;
                        continue;
                    }
                }
            }
            runs[to] = r;
            to += 1;
        }
        runs.truncate(to);
    }

    /// Where the inline HTML a `<` at `at` opens ends.
    fn html(&mut self, at: At) -> Option<At> {
        let b = self.src.text.as_bytes();
        let (k, m) = at;
        let line = &b[m..self.line_end(k)];
        if let Some((from, closer)) = scan::markup(line) {
            if closer == Closer::Nothing {
                return Some((k, m + from));
            }
            let known = 1 << closer as u8;
            if self.s.no_html & known != 0 {
                return None;
            }
            let mut from = m + from;
            for (i, l) in self.lines.iter().enumerate().skip(k) {
                let found = memmem::find(&b[from..l.1 as usize], closer.bytes());
                if let Some(n) = found {
                    return Some((i, from + n + closer.bytes().len()));
                }
                from = self.lines.get(i + 1).map_or(0, |l| l.0 as usize);
            }
            self.s.no_html |= known;
            return None;
        }
        match scan::tag(line) {
            Tag::Ends(rest) => Some((k, self.line_end(k) - rest.len())),
            Tag::Open if k + 1 < self.lines.len() => {
                let walk = Walk {
                    b,
                    lines: self.lines,
                    k,
                    p: m,
                };
                match scan::tag(walk) {
                    Tag::Ends(to) => Some((to.k, to.p)),
                    _ => None,
                }
            }
            _ => None,
        }
    }

    /// Where the math a `$` at `at` opens ends, past its last `$`. A `$` before a digit closes none,
    /// as pandoc has it, nor one after a backtick, unless the math opened on one.
    fn math(&mut self, at: At) -> Option<At> {
        let b = self.src.text.as_bytes();
        let (mut k, m) = at;
        let mut end = self.line_end(k);
        let display = b[..end].get(m + 1) == Some(&b'$');
        let mut p = m + 1 + usize::from(display);
        if !display && (p >= end || b[p].is_ascii_whitespace()) {
            return None;
        }
        let tick = b[..end].get(p) == Some(&b'`');
        if self.s.fuel == 0 || !display && m < self.s.no_math[usize::from(tick)] {
            return None;
        }
        let from = p;
        let (mut depth, mut braces) = (0, false);
        let found = 'found: loop {
            while p >= end {
                k += 1;
                let Some(line) = self.lines.get(k) else {
                    break 'found None;
                };
                (p, end) = (line.0 as usize, line.1 as usize);
            }
            match b[p] {
                b'\\' if p + 1 < end && b[p + 1].is_ascii_punctuation() => p += 1,
                b'{' => (depth, braces) = (depth + 1, true),
                b'}' => {
                    if depth == 0 {
                        break None;
                    }
                    depth -= 1;
                }
                b'$' if depth == 0 && display => {
                    break (b[..end].get(p + 1) == Some(&b'$')).then_some((k, p + 2));
                }
                b'$' if depth == 0 => {
                    let blank = p == self.lines[k].0 as usize || b[p - 1].is_ascii_whitespace();
                    if p == from || blank {
                        break None;
                    }
                    let after = b[..end].get(p + 1);
                    let wrong = after.is_some_and(u8::is_ascii_digit)
                        || b[p - 1] == b'`' && !tick && after != Some(&b'`');
                    if !wrong {
                        break Some((k, p + 1));
                    }
                }
                _ => {}
            }
            p += 1;
        };
        if found.is_none() {
            self.burn(p.saturating_sub(m));
            // what opens between here and there meets the same end, but for braces left out or in
            if !display && !braces {
                self.s.no_math[usize::from(tick)] = p;
            }
        }
        found
    }

    /// The math from `from` to `to`, its `$`s too, as a run; `begun` where the block has one before it.
    fn typeset(&mut self, from: At, to: At, begun: bool) {
        let b = self.src.text.as_bytes();
        self.found_code(from.1, to.1);
        let display = b[from.1 + 1] == b'$';
        let wide = 1 + usize::from(display);
        let tex = self.tex((from.0, from.1 + wide), (to.0, to.1 - wide));
        let apart = match self.s.math {
            Displays::Inline => false,
            Displays::Apart => true,
            Displays::PastText => begun,
        };
        if display && apart {
            let place = Display::place(self.s.displays.len());
            self.s.displays.push(Display {
                tex: tex.clone(),
                from: self.first + from.0 as u32,
                to: self.first + to.0 as u32,
            });
            self.push(from.1, from.1, from.0, InlineStyle::NONE, place);
        } else {
            let run = match display {
                true => self.out.display_inline(&tex),
                false => match tex::inline(&tex) {
                    Some(shown) => self.out.typeset(&shown, &tex),
                    None => (self.out.add(&tex), InlineStyle::CODE, RunKind::Text),
                },
            };
            let line = self.first + from.0 as u32;
            let run = Run::new(run.0, run.1, None, line, run.2);
            self.out.runs.push(run);
        }
        self.s.joined = tex;
    }

    /// The display math among the runs from `run` on, which a link or an image took, goes with the text
    /// there: no block is in either.
    fn in_text(&mut self, run: usize) {
        for i in run..self.out.runs.len() {
            let r = self.out.runs[i];
            let RunKind::Math(id) = r.kind() else {
                continue;
            };
            let Some(d) = self.s.displays.get((u32::MAX - id) as usize) else {
                continue;
            };
            let (text, style, kind) = self.out.display_inline(&d.tex);
            self.out.runs[i] = Run::new(text, r.style | style, r.link(), r.src_line, kind);
        }
    }

    /// Add a link that opened at byte `at` of the source.
    fn link(&mut self, at: usize, dest: &str, title: &str, kind: LinkKind, line: usize) -> LinkId {
        self.s.unordered |= self.s.opened.last().is_some_and(|&last| last > at as u32);
        self.s.opened.push(at as u32);
        self.out.links.push(LinkRef {
            dest: dest.into(),
            title: title.into(),
            kind,
            src_line: self.first + line as u32,
            size: ImageSize::NONE,
        });
        self.out.links.len() as LinkId - 1
    }

    /// The links from `first` on, and those the runs from `start` on hold, in the order they opened: a
    /// link is added where it closes, after the images in it.
    #[cold]
    fn order(&mut self, start: usize, first: usize) {
        let opened = &self.s.opened;
        let mut order: Vec<u32> = (0..opened.len() as u32).collect();
        order.sort_unstable_by_key(|&i| opened[i as usize]);
        let mut place = vec![0; order.len()];
        let mut old: Vec<_> = self.out.links.drain(first..).map(Some).collect();
        for (to, &from) in order.iter().enumerate() {
            place[from as usize] = (first + to) as LinkId;
            self.out.links.extend(old[from as usize].take());
        }
        let moved = |id: LinkId| match (id as usize).checked_sub(first) {
            Some(i) => place[i],
            None => id,
        };
        for r in &mut self.out.runs[start..] {
            let kind = match r.kind() {
                RunKind::InlineImage(id) => RunKind::InlineImage(moved(id)),
                RunKind::Embed(id) => RunKind::Embed(moved(id)),
                kind => kind,
            };
            *r = Run::new(r.text, r.style, r.link().map(moved), r.src_line, kind);
        }
    }

    fn set_link(&mut self, run: usize, id: LinkId) {
        let r = &mut self.out.runs[run];
        if r.link().is_none() {
            *r = Run::new(r.text, r.style, Some(id), r.src_line, r.kind());
        }
    }

    /// The links added since `open` go: what held them shows none of their text.
    fn drop_links(&mut self, open: &Bracket) {
        let gone = self.out.links.len() - open.links as usize;
        self.out.links.truncate(open.links as usize);
        self.s.opened.truncate(self.s.opened.len() - gone);
    }

    /// The wiki link from `open` to the `]]` at `at`, its text pending from `t`.
    fn wiki(&mut self, open: &Bracket, at: At, t: usize) -> bool {
        let text = self.src.text;
        let (k, m) = at;
        let from = open.p as usize + 1;
        let line = open.line as usize;
        if m <= from {
            return false;
        }
        // the first bar, and the name before it: one wrapped over a line's end is one all the same
        let bar = (line..=k).find_map(|l| {
            let s = if l == line {
                from
            } else {
                self.lines[l].0 as usize
            };
            let e = if l == k { m } else { self.line_end(l) };
            memchr::memchr(b'|', &text.as_bytes()[s..e]).map(|i| (l, s + i))
        });
        let to = bar.unwrap_or(at);
        let wrapped = to.0 > line;
        let name = match wrapped {
            true => self.join((line, from), to, " ").into(),
            false => std::borrow::Cow::Borrowed(&text[from..to.1]),
        };
        let name = name.as_ref();
        // nothing after the bar is no alias
        let bar = bar
            .map(|(_, p)| p)
            .filter(|&bar| !text[bar + 1..m].trim().is_empty());
        if name.is_empty() || wrapped && name.trim().is_empty() {
            return false;
        }
        let embed = open.image && !links::is_image(target_path(name));
        let kind = match open.image && !embed {
            true => LinkKind::Image,
            false => LinkKind::Wiki {
                aliased: bar.is_some(),
            },
        };
        let run = open.run as usize;
        match bar {
            None => {
                self.out.runs.truncate(run);
                self.s.delims.truncate(open.delims as usize);
                self.drop_links(open);
                match wrapped {
                    true => self.made(name, line, InlineStyle::NONE, RunKind::Text),
                    false => self.push(from, to.1, line, InlineStyle::NONE, RunKind::Text),
                }
            }
            Some(bar) => {
                self.text(t.max(bar + 1), m, k);
                let rest = bar as u32 + 1 + self.src.base;
                // up to the last run that starts at or before the bar: by those read from the text
                // here, as what was added (an entity) says nothing of where it stood
                let read = self.src.base..self.src.base + text.len() as u32;
                let runs = &self.out.runs[run..];
                let last = runs.iter().rposition(|r| {
                    read.contains(&r.text.start) && r.text.start < rest && !r.text.is_empty()
                });
                // which holds the bar, or ends with it
                let split = last.is_some_and(|i| runs[i].text.end > rest);
                let kept = last.map_or(0, |i| i + usize::from(!split));
                self.out.runs.drain(run..run + kept);
                if split {
                    self.out.runs[run].text.start = rest;
                }
                let (gone, kept) = (open.run + kept as u32, kept as u32);
                let d = open.delims as usize;
                let mut i = 0;
                self.s.delims.retain_mut(|delim| {
                    i += 1;
                    let inside = i > d;
                    let keep = !inside || delim.run >= gone;
                    if inside && keep {
                        delim.run -= kept;
                    }
                    keep
                });
                self.emphasis(d);
                self.in_text(run);
            }
        }
        let id = self.link(open.p as usize - 1, name, "", kind, line);
        if open.image {
            self.image(open, id, embed, bar.is_some());
        } else {
            for r in run..self.out.runs.len() {
                self.set_link(r, id);
            }
        }
        self.s.wikis.clear();
        self.disable();
        true
    }

    /// A link holds no other: those open around it are text.
    fn disable(&mut self) {
        self.s.brackets.dead = self.s.brackets.open.len();
        self.s.wikis.dead = self.s.wikis.open.len();
    }

    /// The runs from `open`'s on become one, an image's alt text or what an embed shows.
    fn image(&mut self, open: &Bracket, id: LinkId, embed: bool, aliased: bool) {
        let run = open.run as usize;
        let runs = &self.out.runs[run..];
        let shows = |r: &&Run| !r.text.is_empty() || !r.is_text();
        let mut shown = runs.iter().filter(shows);
        let mut text = match (shown.next(), shown.next()) {
            (None, _) => TextRange::default(),
            // an image in an image's alt text stands for its own
            (Some(r), None) if !matches!(r.kind(), RunKind::SoftBreak | RunKind::HardBreak) => {
                r.text
            }
            _ => {
                let alt: String = runs
                    .iter()
                    .filter(shows)
                    .map(|r| match r.kind() {
                        RunKind::SoftBreak | RunKind::HardBreak => " ",
                        _ => self.out.of(r.text),
                    })
                    .collect();
                // what is copied is kept, so it costs more than what is only read
                self.burn(COPIED * alt.len());
                self.out.add(&alt)
            }
        };
        self.out.runs.truncate(run);
        if !embed {
            let alt = self.out.of(text);
            let size = match alt.rfind('|') {
                Some(bar) => {
                    ImageSize::parse(&alt[bar + 1..]).map(|s| (s, alt[..bar].trim_end().len()))
                }
                None if aliased => ImageSize::parse(alt).map(|s| (s, 0)),
                None => None,
            };
            if let Some((size, rest)) = size {
                text.end = text.start + rest as u32;
                self.out.links[id as usize].size = size;
                if rest == 0 && aliased {
                    let dest = self.out.links[id as usize].dest.clone();
                    text = self.out.add(&dest);
                }
            }
        }
        let kind = match embed {
            true => RunKind::Embed(id),
            false => RunKind::InlineImage(id),
        };
        let line = self.first + open.line;
        let run = Run::new(text, InlineStyle::NONE, Some(id), line, kind);
        self.out.runs.push(run);
    }

    /// Blanks from `at`, with at most one line end.
    fn blanks(&self, at: At) -> At {
        let b = self.src.text.as_bytes();
        let (mut k, mut p) = at;
        loop {
            let end = self.line_end(k);
            while p < end && scan::ws(b[p]) {
                p += 1;
            }
            if p < end || k > at.0 || k + 1 == self.lines.len() {
                return (k, p);
            }
            k += 1;
            p = self.lines[k].0 as usize;
        }
    }

    /// The link or footnote reference from `open` to the `]` at `at`, its text pending from `t`:
    /// where it ends.
    fn close(&mut self, open: &Bracket, at: At, t: usize) -> Option<At> {
        // an image's alt text is copied out of those in it: each level of them costs its length
        if open.image && self.s.fuel == 0 {
            return None;
        }
        let b = self.src.text.as_bytes();
        let (k, m) = at;
        let after = b[..self.line_end(k)].get(m + 1).copied();
        if after == Some(b'(')
            && let Some((dest, title, to)) = self.target((k, m + 2))
        {
            self.linked(open, at, t, (&dest, &title), LinkKind::Inline);
            return Some(to);
        }
        let blocks = self.blocks;
        if blocks.defs.is_empty() && blocks.notes.is_empty() {
            return None;
        }
        let from = (open.line as usize, open.p as usize);
        // `[text][label]`, then `[label][]` and `[label]`; a `[^note]` after a label is a reference of its own
        let full = (after == Some(b'['))
            .then(|| self.label((k, m + 2)))
            .flatten()
            .filter(|(label, _)| label.len() < 2 || !label.starts_with('^'));
        let (label, to) = match full {
            Some((label, to)) if !label.is_empty() => (label, to),
            other => {
                let own = self.label(from).filter(|(_, to)| *to == (k, m + 1))?;
                (own.0, other.map_or((k, m + 1), |(_, to)| to))
            }
        };
        if let Some(note) = label.strip_prefix('^').filter(|note| !note.is_empty()) {
            let key = scan::label_key(note);
            if !blocks.notes.contains(&*key) {
                return None;
            }
            self.out.runs.truncate(open.run as usize);
            self.s.delims.truncate(open.delims as usize);
            if open.image {
                let bang = open.p as usize - 2;
                self.text(bang, bang + 1, open.line as usize);
            }
            let id = self.out.footnote(note, key);
            self.out.order.push(id);
            let line = open.line as usize;
            let link = self.link(open.p as usize, note, "", LinkKind::Footnote(id), line);
            self.push(
                from.1,
                from.1,
                line,
                InlineStyle::NONE,
                RunKind::FootnoteRef(id),
            );
            self.set_link(self.out.runs.len() - 1, link);
            self.s.brackets.clear();
            return Some((k, m + 1));
        }
        let def = blocks.defs.get(&*scan::label_key(&label))?;
        // a definition's text goes with each link to it: a long one used often would be a document
        // many times the note
        let spent = def.dest.len() + def.title.len();
        self.out.expansion = self.out.expansion.checked_sub(spent)?;
        self.linked(open, at, t, (&def.dest, &def.title), LinkKind::Reference);
        Some(to)
    }

    /// The label from `at` to its `]`, and past it.
    fn label(&self, at: At) -> Option<(String, At)> {
        let b = self.src.text.as_bytes();
        let (mut k, mut p) = at;
        let mut out = String::new();
        loop {
            let (from, end) = (p, self.line_end(k));
            while p < end {
                match b[p] {
                    b'[' => return None,
                    b']' => {
                        out.push_str(&self.src.text[from..p]);
                        return (out.len() <= LABEL).then_some((out, (k, p + 1)));
                    }
                    b'\\' if p + 1 < end && b[p + 1].is_ascii_punctuation() => p += 2,
                    _ => p += 1,
                }
                if out.len() + (p - from) > LABEL + 1 {
                    return None;
                }
            }
            out.push_str(&self.src.text[from..end]);
            out.push(' ');
            k += 1;
            p = self.lines.get(k)?.0 as usize;
        }
    }

    /// An inline link's destination and title from past its `(`, and where it ends.
    fn target(&mut self, at: At) -> Option<(String, String, At)> {
        let text = self.src.text;
        let b = text.as_bytes();
        let (k, p) = self.blanks(at);
        let ((from, to), q) = scan::destination(b, p, self.line_end(k))?;
        let dest = scan::unescape(&text[from..to]).into_owned();
        let (mut k, mut p) = self.blanks((k, q));
        let mut title = String::new();
        let here = b[..self.line_end(k)].get(p);
        if (k, p) != (at.0, q) && matches!(here, Some(b'"' | b'\'' | b'(')) {
            let to = self.title((k, p))?;
            let written = self.join((k, p + 1), (to.0, to.1 - 1), "\n");
            title = scan::unescape(&written).into_owned();
            self.s.joined = written;
            (k, p) = self.blanks(to);
        }
        (b[..self.line_end(k)].get(p) == Some(&b')')).then_some((dest, title, (k, p + 1)))
    }

    /// Where the title that opens at `at` ends, past what closes it.
    fn title(&mut self, at: At) -> Option<At> {
        if self.s.fuel == 0 {
            return None;
        }
        let b = self.src.text.as_bytes();
        let (mut k, mut p) = at;
        let close = match b[p] {
            b'(' => b')',
            quote => quote,
        };
        p += 1;
        loop {
            let end = self.line_end(k);
            while p < end {
                match b[p] {
                    c if c == close => return Some((k, p + 1)),
                    b'(' if close == b')' => return None,
                    b'\\' => p += 2,
                    _ => p += 1,
                }
            }
            k += 1;
            if k == self.lines.len() {
                self.burn(self.left(at));
                return None;
            }
            p = self.lines[k].0 as usize;
        }
    }

    /// The runs from `open` on, to the `]` at `at`, made a link's text or an image's alt text.
    fn linked(
        &mut self,
        open: &Bracket,
        at: At,
        t: usize,
        (dest, title): (&str, &str),
        kind: LinkKind,
    ) {
        self.text(t, at.1, at.0);
        self.emphasis(open.delims as usize);
        let run = open.run as usize;
        // the bracket's own text goes
        let bracket = &mut self.out.runs[run].text;
        bracket.end = bracket.start;
        self.in_text(run);
        let embed = open.image && embeds(dest);
        let kind = match open.image {
            true if !embed => LinkKind::Image,
            true => LinkKind::Inline,
            false => kind,
        };
        let from = open.p as usize - 1;
        let id = self.link(from, dest, title, kind, open.line as usize);
        if open.image {
            return self.image(open, id, embed, false);
        }
        for r in run..self.out.runs.len() {
            self.set_link(r, id);
        }
        self.disable();
    }
}

/// Style the runs between each of `pairs`, past their opener's and up to their closer's. A few are
/// styled one by one; many may all be around the same runs, which are then gone through once.
fn style(runs: &mut [Run], pairs: &[(u32, u32, InlineStyle)]) {
    if pairs.len() <= 16 {
        for &(from, to, style) in pairs {
            for run in &mut runs[from as usize..to as usize] {
                run.style = run.style | style;
            }
        }
        return;
    }
    const STYLES: [InlineStyle; 3] = [InlineStyle::EMPH, InlineStyle::STRONG, InlineStyle::STRIKE];
    let mut ends: Vec<(u32, bool, InlineStyle)> = (pairs.iter())
        .flat_map(|&(from, to, style)| [(from, true, style), (to, false, style)])
        .collect();
    ends.sort_unstable_by_key(|e| e.0);
    let mut open = [0u32; 3];
    let mut styled = InlineStyle::NONE;
    for (i, &(at, opens, style)) in ends.iter().enumerate() {
        for (n, _) in open.iter_mut().zip(STYLES).filter(|(_, s)| *s == style) {
            // a pair with nothing in it may close first
            *n = if opens {
                n.wrapping_add(1)
            } else {
                n.wrapping_sub(1)
            };
        }
        let Some(next) = ends.get(i + 1).map(|e| e.0).filter(|&next| next > at) else {
            continue;
        };
        styled = (open.iter().zip(STYLES))
            .filter(|(n, _)| **n > 0)
            .fold(InlineStyle::NONE, |all, (_, s)| all | s);
        for run in &mut runs[at as usize..next as usize] {
            run.style = run.style | styled;
        }
    }
    debug_assert!(open == [0; 3], "{open:?} {styled:?}");
}

#[inline]
fn run_of(b: &[u8], p: usize, end: usize) -> usize {
    let ch = b[p];
    let mut q = p + 1;
    while q < end && b[q] == ch {
        q += 1;
    }
    q - p
}

/// The path a link to `dest` names, its `#frag` off.
fn target_path(dest: &str) -> &std::path::Path {
    std::path::Path::new(dest.split('#').next().unwrap_or_default())
}

/// Whether the image `![](dest)` embeds a note or another file that isn't an image (OBS-007), shown as a
/// link: a local `note.md` or `file.pdf`. An image, a URL and a path of no other known kind stay
/// images. (A wiki embed, `![[note]]`, is one of anything but an image.)
fn embeds(dest: &str) -> bool {
    let path = target_path(dest);
    links::scheme(dest).is_none()
        && (links::is_markdown(path) || links::has_extension(path, &["pdf"]))
}
