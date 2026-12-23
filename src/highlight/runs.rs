//! A block's highlighted runs, line by line, as they're written and as they're kept.
//!
//! The lexers write a line's [`Run`]s, 8 bytes each, to the end of one vector, its **open** lines
//! ([`Flat`]). Once those hold [`CHUNK`] runs they're **sealed** ([`LineRuns::seal`]): packed at
//! 2 bytes a run ([`pack`]) into a [`Chunk`] of their own, and the vector starts over. So a block
//! of any size is lexed into the same few pages, and what it keeps is a quarter of what it wrote
//! (HL-013: an 80 MB log's 54 MiB were a vector grown by doubling and copied for each partial
//! result). Chunks are shared, so a copy of the lines so far copies only the open ones (HL-003).
//!
//! Only the viewer's highlight worker seals ([`Highlighter::sealing`](super::Highlighter)): it
//! keeps a block's highlighting and posts its first lines. A print drops a block's soon after
//! painting it, so its lines stay as written. A block of fewer runs than a chunk, nearly every one
//! in a note, is never packed either: its lines are read where they lie. A packed line is unpacked
//! into its reader's buffer ([`CodeSpans::line_spans_in`](super::CodeSpans::line_spans_in)).
//!
//! A view's runs aren't kept here at all: its lines say them ([`hexview::Runs`](crate::hexview::Runs)).

use std::sync::Arc;

use super::{Rule, Run};

/// The runs a chunk closes at, at the end of a line.
pub(super) const CHUNK: usize = 4096;

/// A line of more runs is a chunk of its own, kept as it was written: each row of it that's
/// painted finds its first run by bisection, where a packed one is unpacked from its start.
const LONG_LINE: usize = 1024;

/// Open lines with one of more runs than this are kept as they are, whole: its runs would be
/// there twice while they were copied out (a one-line 3.75 MB JSON has 906,077, 7 MiB).
const HUGE_LINE: usize = 1 << 16;

/// Lines' runs end to end: line `n`'s are `runs[ends[n - 1]..ends[n]]`, from the first run for
/// line 0. One heap block for all of them, not one a line (HL-002).
#[derive(Clone, Debug, Default)]
pub(super) struct Flat {
    pub(super) runs: Vec<Run>,
    pub(super) ends: Vec<u32>,
}

impl Flat {
    pub(super) const EMPTY: Self = Self {
        runs: Vec::new(),
        ends: Vec::new(),
    };

    /// Where line `n`'s runs start: where the line before it ended.
    fn start(&self, n: usize) -> usize {
        n.checked_sub(1).map_or(0, |p| self.ends[p] as usize)
    }

    fn line(&self, n: usize) -> Option<&[Run]> {
        let end = *self.ends.get(n)? as usize;
        Some(&self.runs[self.start(n)..end])
    }

    pub(super) fn clear(&mut self) {
        self.runs.clear();
        self.ends.clear();
    }

    /// A copy of lines `from..to`.
    fn part(&self, from: usize, to: usize) -> Self {
        let start = self.start(from);
        Self {
            runs: self.runs[start..self.start(to)].to_vec(),
            ends: self.ends[from..to]
                .iter()
                .map(|e| e - start as u32)
                .collect(),
        }
    }

    /// Drop the first `lines` lines.
    fn drop_front(&mut self, lines: usize) {
        let start = self.start(lines);
        self.runs.drain(..start);
        self.ends.drain(..lines);
        for e in &mut self.ends {
            *e -= start as u32;
        }
    }

    /// Give back what the vectors grew by beyond their length.
    fn shrink(mut self) -> Self {
        self.runs.shrink_to_fit();
        self.ends.shrink_to_fit();
        self
    }
}

/// Sealed lines.
#[derive(Clone, Debug)]
struct Chunk {
    /// The block's line its first is.
    first: u32,
    lines: u32,
    held: Held,
}

#[derive(Clone, Debug)]
enum Held {
    /// [`pack`]'s.
    Packed(Arc<[Pair]>),
    /// As they were written: a long line, or lines [`pack`] has no code for.
    Flat(Arc<Flat>),
}

/// A block's lines' runs.
#[derive(Clone, Debug, Default)]
pub(super) struct LineRuns {
    chunks: Vec<Chunk>,
    /// How many lines the chunks hold.
    sealed: u32,
    /// The lines after the chunks', which the lexers write to.
    pub(super) open: Flat,
}

/// The same lines, however they're kept.
impl PartialEq for LineRuns {
    fn eq(&self, other: &Self) -> bool {
        let (mut a, mut b) = (Vec::new(), Vec::new());
        self.len() == other.len()
            && (0..self.len()).all(|n| self.line(n, &mut a) == other.line(n, &mut b))
    }
}

impl Eq for LineRuns {}

impl LineRuns {
    pub(super) const EMPTY: Self = Self {
        chunks: Vec::new(),
        sealed: 0,
        open: Flat::EMPTY,
    };

    pub(super) fn len(&self) -> usize {
        self.sealed as usize + self.open.ends.len()
    }

    /// About the bytes its lines take on the heap, which [`Highlights`](super::Highlights) weighs
    /// a block by (PGR-013): a chunk shared with a copy counts in each.
    pub(super) fn heap_bytes(&self) -> usize {
        let flat =
            |f: &Flat| f.runs.capacity() * size_of::<Run>() + f.ends.capacity() * size_of::<u32>();
        let chunks = self.chunks.iter().map(|c| match &c.held {
            Held::Packed(pairs) => pairs.len() * size_of::<Pair>(),
            Held::Flat(f) => flat(f),
        });
        self.chunks.capacity() * size_of::<Chunk>() + chunks.sum::<usize>() + flat(&self.open)
    }

    /// Line `n`'s runs, in `buf` where they're packed.
    pub(super) fn line<'a>(&'a self, n: usize, buf: &'a mut Vec<Run>) -> Option<&'a [Run]> {
        self.read(n, buf).map(|(runs, _)| runs)
    }

    /// [`LineRuns::line`], and whether the runs were unpacked into `buf`.
    pub(super) fn read<'a>(&'a self, n: usize, buf: &'a mut Vec<Run>) -> Option<(&'a [Run], bool)> {
        if let Some(n) = n.checked_sub(self.sealed as usize) {
            return self.open.line(n).map(|runs| (runs, false));
        }
        let after = self.chunks.partition_point(|c| c.first as usize <= n);
        let chunk = self.chunks.get(after.checked_sub(1)?)?;
        let n = n - chunk.first as usize;
        match &chunk.held {
            Held::Flat(flat) => flat.line(n).map(|runs| (runs, false)),
            Held::Packed(pairs) => {
                unpack(pairs, chunk.lines as usize, n, buf);
                Some((buf, true))
            }
        }
    }

    /// How many chunks are sealed.
    #[cfg(test)]
    pub(super) fn chunks_len(&self) -> usize {
        self.chunks.len()
    }

    /// Line `n`'s runs, of a block with no line sealed.
    #[cfg(test)]
    pub(super) fn open_runs(&self, n: usize) -> &[Run] {
        assert!(self.chunks.is_empty(), "a block with sealed lines");
        self.open.line(n).unwrap_or_default()
    }

    /// A new line after the last, to push runs to until it ends.
    pub(super) fn open_line(&mut self) -> OpenLine<'_> {
        OpenLine {
            open: self.open.runs.len(),
            runs: &mut self.open.runs,
            ends: &mut self.open.ends,
        }
    }

    /// Seal the open lines a chunk at a time, once they fill one; those past the last full chunk
    /// stay open. Called between lines, as often as they may have grown by a chunk.
    #[inline]
    pub(super) fn seal(&mut self) {
        if self.open.runs.len() >= CHUNK {
            self.seal_lines(false);
        }
    }

    /// [`LineRuns::seal`], the lines past the last full chunk too when `all`.
    #[inline(never)]
    fn seal_lines(&mut self, all: bool) {
        let mut open = std::mem::take(&mut self.open);
        let (mut from, mut start, mut prev) = (0, 0, 0);
        let mut longest = 0;
        for &end in &open.ends {
            longest = longest.max(end as usize - prev);
            prev = end as usize;
        }
        if longest > HUGE_LINE {
            return self.keep(open.ends.len(), Held::Flat(Arc::new(open.shrink())));
        }
        let mut pairs = Vec::with_capacity(open.ends.len() + CHUNK + LONG_LINE);
        prev = 0;
        for i in 0..open.ends.len() {
            let end = open.ends[i] as usize;
            if end - prev > LONG_LINE {
                if from < i {
                    self.seal_part(&open, from, i, &mut pairs);
                }
                self.keep(1, Held::Flat(Arc::new(open.part(i, i + 1))));
                (from, start) = (i + 1, end);
            } else if end - start >= CHUNK {
                self.seal_part(&open, from, i + 1, &mut pairs);
                (from, start) = (i + 1, end);
            }
            prev = end;
        }
        if all && from < open.ends.len() {
            self.seal_part(&open, from, open.ends.len(), &mut pairs);
            open.clear();
        } else {
            open.drop_front(from);
        }
        self.open = open;
    }

    /// Lines `from..to` of `open` as a chunk, packed where they can be, `pairs` scratch space.
    fn seal_part(&mut self, open: &Flat, from: usize, to: usize, pairs: &mut Vec<Pair>) {
        let held = if pack(open, from, to, pairs) {
            Held::Packed(pairs.as_slice().into())
        } else {
            Held::Flat(Arc::new(open.part(from, to)))
        };
        self.keep(to - from, held);
    }

    fn keep(&mut self, lines: usize, held: Held) {
        let lines = u32::try_from(lines).expect("a block of under 2³² lines");
        self.chunks.push(Chunk {
            first: self.sealed,
            lines,
            held,
        });
        self.sealed += lines;
    }

    /// Append `other`'s lines.
    pub(super) fn append(&mut self, other: Self) {
        if self.len() == 0 {
            *self = other;
            return;
        }
        if other.chunks.is_empty() {
            let base = self.open.runs.len();
            self.open.runs.extend_from_slice(&other.open.runs);
            let ends = other.open.ends.iter().map(|&e| e as usize + base);
            self.open.ends.extend(ends.map(super::run_count));
            return self.seal();
        }
        if !self.open.ends.is_empty() {
            self.seal_lines(true);
        }
        for chunk in other.chunks {
            self.keep(chunk.lines as usize, chunk.held);
        }
        self.open = other.open;
    }

    /// The lines as a finished block keeps them, at their size, leaving these empty. Those of a
    /// block no chunk was sealed of are copied out of the vectors, which
    /// [`BlockScratch`](super::BlockScratch) keeps for the next block, or moved when they're
    /// larger than it keeps.
    pub(super) fn done(&mut self) -> Self {
        if !self.chunks.is_empty() {
            if !self.open.ends.is_empty() {
                self.seal_lines(true);
            }
            let mut chunks = std::mem::take(&mut self.chunks);
            chunks.shrink_to_fit();
            return Self {
                chunks,
                sealed: std::mem::take(&mut self.sealed),
                open: Flat::EMPTY,
            };
        }
        let open = &mut self.open;
        let large =
            open.runs.capacity() > super::RUNS_KEPT || open.ends.capacity() > super::ENDS_KEPT;
        let done = if large {
            std::mem::take(open).shrink()
        } else {
            let done = Flat {
                runs: open.runs.as_slice().to_vec(),
                ends: open.ends.as_slice().to_vec(),
            };
            open.clear();
            done
        };
        Self {
            chunks: Vec::new(),
            sealed: 0,
            open: done,
        }
    }
}

/// A line of [`LineRuns`] being written: its runs are those from `open` on. Where the line
/// starts is read once, not for each run from `ends` through `&mut LineRuns`, which highlighted
/// the one-line 3.75 MB JSON (906,077 runs) ~10% slower than the box per line had.
pub(super) struct OpenLine<'a> {
    pub(super) runs: &'a mut Vec<Run>,
    ends: &'a mut Vec<u32>,
    open: usize,
}

/// Add a run to the line whose runs are those of `runs` from `open` on, or stretch its last run when
/// the rule is the same.
#[inline]
pub(super) fn push(runs: &mut Vec<Run>, open: usize, end: u32, rule: Rule) {
    let n = runs.len();
    if n > open && runs[n - 1].rule == rule {
        runs[n - 1].end = end;
    } else {
        runs.push(Run { end, rule });
    }
}

impl OpenLine<'_> {
    /// Add a run, or stretch the line's last run when the rule is the same.
    pub(super) fn push(&mut self, end: u32, rule: Rule) {
        push(self.runs, self.open, end, rule);
    }

    pub(super) fn end(self) {
        self.ends.push(super::run_count(self.runs.len()));
    }
}

/// Two bytes of a packed chunk. First one a line: where its runs end, a `u16` count of the pairs
/// after these. Then each line's runs, one a pair: its length, from where the run before it ended,
/// and its rule's [`code`]. A [`PREFIX`] pair before a run changes where it ends.
type Pair = [u8; 2];

/// The code of a pair that comes before a run's: its first byte is how many times 256 bytes the
/// run is longer by; or [`RESTART`] or [`TO_END`]. No run has the rule it would be
/// ([`Rule::UNSET`]).
const PREFIX: u8 = 0xfe;

/// The run ends where it would from the line's start: a diff's highlighting after its changed
/// words, which start there too ([`Tint`](super::Tint)).
const RESTART: u8 = 0;

/// The run ends at `u32::MAX`, as the mark of a changed line end does
/// ([`Words::end`](super::Words::end)).
const TO_END: u8 = 0xff;

/// The first code of a palette's rules, those of text in its own colors, after a theme's, and of
/// the highest rules ([`Rule::NONE`] and those ada marks lines with).
const PALETTE_CODE: u8 = 0xc0;
const HIGH_CODE: u8 = 0xf0;

/// `rule` in a byte, if it has one: a theme's first 192, a palette's first 48, the highest 16.
#[inline(always)]
fn code(rule: Rule) -> Option<u8> {
    const PALETTE: u16 = super::ansi::PALETTE;
    const PALETTES: u16 = (HIGH_CODE - PALETTE_CODE) as u16;
    match rule.0 {
        r if r < PALETTE_CODE as u16 => Some(r as u8),
        r if r >= 0xff00 | HIGH_CODE as u16 && r != Rule::UNSET => Some(r as u8),
        r if (PALETTE..PALETTE + PALETTES).contains(&r) => Some((r - PALETTE) as u8 + PALETTE_CODE),
        _ => None,
    }
}

/// Each [`code`]'s rule.
const RULES: [Rule; 256] = {
    let mut rules = [Rule(Rule::NONE); 256];
    let mut c = 0;
    while c < 256 {
        rules[c] = Rule(if c < PALETTE_CODE as usize {
            c as u16
        } else if c < HIGH_CODE as usize {
            super::ansi::PALETTE + c as u16 - PALETTE_CODE as u16
        } else {
            0xff00 | c as u16
        });
        c += 1;
    }
    rules
};

/// Pack lines `from..to` of `flat` into `out`, in place of what it holds: false when a rule has no
/// [`code`], or a run is 65,280 bytes or longer.
fn pack(flat: &Flat, from: usize, to: usize, out: &mut Vec<Pair>) -> bool {
    out.clear();
    out.resize(to - from, [0; 2]);
    let mut start = flat.start(from);
    for (i, &end) in flat.ends[from..to].iter().enumerate() {
        let end = end as usize;
        let runs = &flat.runs[start..end];
        if !pack_plain(runs, out) && !pack_any(runs, out) {
            return false;
        }
        start = end;
        let Ok(pairs) = u16::try_from(out.len() - (to - from)) else {
            return false;
        };
        out[i] = pairs.to_le_bytes();
    }
    true
}

/// Pack a line's runs onto `out` where each takes one pair and its rule's [`code`] is its low byte,
/// as nearly every line's do; else leave `out` as it was, and false. Every run is packed before any
/// is looked at: a theme's rules and none alternate, which a branch a run can't foresee.
#[inline(always)]
fn pack_plain(runs: &[Run], out: &mut Vec<Pair>) -> bool {
    const HIGH: u16 = 0x100 - HIGH_CODE as u16;
    let from = out.len();
    let (mut at, mut other) = (0u32, false);
    out.extend(runs.iter().map(
        |&Run {
             end,
             rule: Rule(rule),
         }| {
            let len = end.wrapping_sub(at);
            at = end;
            // the highest rules wrapped around to below a theme's
            other |= (len > 0xff)
                | (rule.wrapping_add(HIGH) >= HIGH + PALETTE_CODE as u16)
                | (rule == Rule::UNSET);
            [len as u8, rule as u8]
        },
    ));
    if other {
        out.truncate(from);
    }
    !other
}

/// Pack a line's runs onto `out`; false when one has no code or is too long.
#[inline(never)]
fn pack_any(runs: &[Run], out: &mut Vec<Pair>) -> bool {
    let mut at = 0;
    for &Run { end, rule } in runs {
        let Some(code) = code(rule) else {
            return false;
        };
        if end < at {
            out.push([RESTART, PREFIX]);
            at = 0;
        }
        let len = end - at;
        if len > 0xff {
            if end == u32::MAX {
                out.push([TO_END, PREFIX]);
            } else if len < u32::from(TO_END) << 8 {
                out.push([(len >> 8) as u8, PREFIX]);
            } else {
                return false;
            }
        }
        out.push([len as u8, code]);
        at = end;
    }
    true
}

/// Line `n`'s runs of the `lines` that [`pack`] packed into `pairs`, into `out` in place of what
/// it holds.
fn unpack(pairs: &[Pair], lines: usize, n: usize, out: &mut Vec<Run>) {
    out.clear();
    let (ends, pairs) = pairs.split_at(lines);
    let end = |n: usize| usize::from(u16::from_le_bytes(ends[n]));
    let line = &pairs[n.checked_sub(1).map_or(0, end)..end(n)];
    out.reserve(line.len());
    let mut at = 0u32;
    for &[len, code] in line {
        if code != PREFIX {
            at = at.saturating_add(u32::from(len));
            out.push(Run {
                end: at,
                rule: RULES[usize::from(code)],
            });
        } else {
            at = match len {
                RESTART => 0,
                TO_END => u32::MAX,
                n => at + (u32::from(n) << 8),
            };
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::{Tint, ansi};
    use super::*;

    fn run(end: u32, rule: u16) -> Run {
        Run {
            end,
            rule: Rule(rule),
        }
    }

    /// A small generator (xorshift), so that a failing seed can be run again.
    struct Rng(u64);

    impl Rng {
        fn below(&mut self, n: u32) -> u32 {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            (self.0 >> 33) as u32 % n
        }

        /// A line as a lexer writes one: mostly short runs, now and then a long one, blank lines,
        /// and, with `odd`, what only a diff or a large palette has.
        fn line(&mut self, odd: bool) -> Vec<Run> {
            let mut end = 0;
            let runs = match self.below(40) {
                0..4 => 0,
                4 => LONG_LINE as u32 - 1 + self.below(4),
                _ => self.below(30),
            };
            (0..runs)
                .map(|_| {
                    end += match self.below(50) {
                        0 => 250 + self.below(12),
                        1 => self.below(0x1_0100),
                        _ => 1 + self.below(20),
                    };
                    let rule = match self.below(if odd { 60 } else { 8 }) {
                        0..7 => self.below(PALETTE_CODE.into()) as u16,
                        7 => Rule::NONE,
                        8 => {
                            end = 0;
                            Tint::SAME
                        }
                        9 => return run(u32::MAX, Tint::WORDS_DELETED),
                        10 => ansi::PALETTE + self.below(48) as u16,
                        11 => ansi::FILL,
                        // with no code, in about every other chunk
                        _ if self.below(8000) == 0 => 200,
                        _ => self.below(PALETTE_CODE.into()) as u16,
                    };
                    run(end, rule)
                })
                .collect()
        }
    }

    fn write(to: &mut LineRuns, line: &[Run]) {
        to.open.runs.extend_from_slice(line);
        to.open.ends.push(to.open.runs.len() as u32);
    }

    /// Every line reads as it was written, a buffer used again and again.
    fn check(lines: &LineRuns, want: &[Vec<Run>]) {
        assert_eq!(lines.len(), want.len());
        let mut buf = Vec::new();
        for (n, want) in want.iter().enumerate() {
            assert_eq!(lines.line(n, &mut buf), Some(&**want), "line {n}");
        }
        assert_eq!(lines.line(want.len(), &mut buf), None);
    }

    fn packed(lines: &LineRuns) -> usize {
        let packed = |c: &&Chunk| matches!(c.held, Held::Packed(_));
        lines.chunks.iter().filter(packed).count()
    }

    /// HL-013: lines sealed as they're written read as they were, however many are written
    /// between two looks, in copies made on the way too; appended to others' as well.
    #[test]
    fn sealed_lines_read_as_written() {
        for seed in 1..=12 {
            let mut rng = Rng(seed * 0x9e37_79b9);
            let (odd, step) = (seed % 3 == 0, [1, 7, 256, 5000][seed as usize % 4]);
            let want: Vec<_> = (0..3000).map(|_| rng.line(odd)).collect();
            let mut lines = LineRuns::default();
            let mut copies = Vec::new();
            for (i, part) in want.chunks(step).enumerate() {
                part.iter().for_each(|line| write(&mut lines, line));
                lines.seal();
                assert!(lines.open.runs.len() < CHUNK);
                if i.is_power_of_two() {
                    copies.push(lines.clone());
                }
            }
            check(&lines, &want);
            let done = lines.done();
            assert!(lines.len() == 0 && done.open.ends.is_empty());
            assert!(packed(&done) > 0, "seed {seed}");
            check(&done, &want);
            for copy in copies {
                check(&copy, &want[..copy.len()]);
                let mut grown = copy.clone();
                let mut rest = LineRuns::default();
                for line in &want[copy.len()..] {
                    write(&mut rest, line);
                    rest.seal();
                }
                grown.append(rest);
                assert!(grown == done);
                check(&grown, &want);
            }
        }
    }

    /// A chunk packs to two bytes a run and two a line, whatever marks, styles of their own and
    /// ends a line has; a rule or a length there's no code for leaves it as it was written.
    #[test]
    fn runs_pack_to_two_bytes() {
        let lines = |line: &[Run]| {
            let mut lines = LineRuns::default();
            for _ in 0..CHUNK {
                write(&mut lines, line);
            }
            lines.done();
            for _ in 0..CHUNK {
                write(&mut lines, line);
            }
            lines.seal();
            check(&lines, &vec![line.to_vec(); CHUNK]);
            let size = |c: &Chunk| match &c.held {
                Held::Packed(p) => Some(2 * p.len() / c.lines as usize),
                Held::Flat(_) => None,
            };
            size(&lines.chunks[0])
        };
        assert_eq!(lines(&[run(4, 0), run(259, Rule::NONE)]), Some(6));
        assert_eq!(lines(&[run(4, 191), run(260, 7)]), Some(8));
        let words = [
            run(0, Tint::INSERTED),
            run(9, Tint::SAME),
            run(u32::MAX, Tint::WORDS_INSERTED),
            run(1, 3),
            run(9, 4),
        ];
        assert_eq!(lines(&words), Some(16));
        let filled = [
            run(5, ansi::PALETTE + 47),
            run(5, ansi::FILL),
            run(5, ansi::PALETTE),
        ];
        assert_eq!(lines(&filled), Some(8));
        assert_eq!(lines(&[run(0xfeff, 1)]), Some(6));
        assert_eq!(lines(&[run(0xff00, 1)]), None);
        assert_eq!(lines(&[run(5, 192)]), None);
        assert_eq!(lines(&[run(5, ansi::PALETTE + 48)]), None);
        for rule in (0..=u16::MAX).map(Rule) {
            if let Some(code) = code(rule) {
                assert!(code != PREFIX && RULES[usize::from(code)] == rule);
            }
        }
    }

    /// Short lines pack around a long one, which is kept as it was written; a huge one takes its
    /// neighbors with it.
    #[test]
    fn long_lines_are_kept_as_written() {
        let long =
            |n: usize| -> Vec<Run> { (1..=n as u32).map(|e| run(e, e as u16 % 9)).collect() };
        for (n, chunks, pack) in [
            (LONG_LINE, 1, 1),
            (LONG_LINE + 1, 3, 2),
            (HUGE_LINE, 3, 2),
            (HUGE_LINE + 1, 1, 0),
        ] {
            let want = [vec![run(3, 1)], long(n), vec![], vec![run(2, 2), run(5, 1)]];
            let mut lines = LineRuns::default();
            want.iter().for_each(|line| write(&mut lines, line));
            lines.seal_lines(true);
            assert_eq!((lines.chunks.len(), packed(&lines)), (chunks, pack), "{n}");
            check(&lines, &want);
        }
    }
}
