//! Stage 1: one pass over the note, for its line starts and bitmaps of its markup bytes.
//!
//! Every byte is put in its class by two table lookups, of its high and its low four bits, 16 or 32 bytes
//! at a time: with AVX2 or SSSE3 where the CPU has them, with NEON on ARM, else a byte at a time from
//! a table of all 256. They differ only in how 64 bytes become [`Masks`]; what is made of those
//! ([`pass`]) is the same code.

/// Which of 64 bytes are markup.
#[derive(Clone, Copy, Default)]
pub struct Word {
    /// A bit for each byte that may start inline markup: `` \ * _ ~ $ ` < [ ] & `` and the first
    /// `=` of a run of two or more.
    pub any: u64,
    /// The backticks of those, so that a code span's end is the next bit.
    pub ticks: u64,
    /// The pipes, which only a table's rows are read by.
    pub pipes: u64,
}

/// What the pass finds.
pub struct Index {
    /// The byte offset of each line's start, then the text's length.
    pub starts: Vec<u32>,
    /// A word for each 64 bytes, and two of zeros past the text.
    pub marks: Vec<Word>,
    /// Where the `^`s are: few notes have many, and only block ids are found by them.
    pub carets: Vec<u32>,
    /// Whether the text holds a `\r`.
    pub returns: bool,
}

impl Index {
    pub fn lines(&self) -> usize {
        self.starts.len() - 1
    }
}

/// The classes a byte can be in, a bit each, and the bytes of each: in one when the entry of [`HI`] for
/// its high four bits and the entry of [`LO`] for its low four share the bit.
const CLASSES: [(u8, &[u8]); 8] = [
    (1, b"$&*"),
    (2, b"<"),
    (4, b"[\\]_"),
    (TICK, b"`"),
    (16, b"~"),
    (PIPE, b"|"),
    (CARET, b"^"),
    (RETURN, b"\r"),
];
const TICK: u8 = 8;
const PIPE: u8 = 32;
const CARET: u8 = 64;
const RETURN: u8 = 128;
/// What [`Word::any`] holds.
const MARKUP: u8 = 1 | 2 | 4 | TICK | 16;

/// [`CLASSES`] by four bits of their bytes, twice over, as AVX2's shuffle looks up each half apart.
const fn nibbles(high: bool) -> [u8; 32] {
    let mut t = [0u8; 32];
    let mut i = 0;
    while i < CLASSES.len() {
        let (class, bytes) = CLASSES[i];
        let mut j = 0;
        while j < bytes.len() {
            let n = if high { bytes[j] >> 4 } else { bytes[j] & 15 } as usize;
            t[n] |= class;
            t[n + 16] |= class;
            j += 1;
        }
        i += 1;
    }
    t
}

const LO: [u8; 32] = nibbles(false);
const HI: [u8; 32] = nibbles(true);

/// Every byte's class: what the two tables say of it.
static CLASS: [u8; 256] = {
    let mut t = [0u8; 256];
    let mut c = 0;
    while c < 256 {
        t[c] = LO[c & 15] & HI[c >> 4];
        c += 1;
    }
    t
};

/// What 64 bytes hold, a bit a byte.
struct Masks {
    markup: u64,
    lines: u64,
    equals: u64,
    ticks: u64,
    pipes: u64,
    carets: u64,
    returns: u64,
}

pub fn index(text: &str) -> Index {
    let b = text.as_bytes();
    let mut ix = Index {
        starts: Vec::with_capacity(b.len() / 24 + 80),
        marks: Vec::with_capacity(b.len() / 64 + 3),
        carets: Vec::new(),
        returns: false,
    };
    ix.starts.push(0);
    fastest(b, &mut ix);
    ix.marks.push(Word::default());
    ix.marks.push(Word::default());
    // a final newline starts no line; the last entry is the text's end either way
    if ix.starts.last().is_none_or(|&s| s as usize != b.len()) || ix.starts.len() == 1 {
        ix.starts.push(b.len() as u32);
    }
    ix
}

/// [`pass`] with the widest steps the CPU has.
#[cfg(target_arch = "x86_64")]
fn fastest(b: &[u8], ix: &mut Index) {
    if is_x86_feature_detected!("avx2")
        && is_x86_feature_detected!("bmi1")
        && is_x86_feature_detected!("popcnt")
    {
        // SAFETY: the CPU has every feature it enables
        unsafe { x86::avx2(b, ix) }
    } else if is_x86_feature_detected!("ssse3") {
        // SAFETY: as above
        unsafe { x86::ssse3(b, ix) }
    } else {
        by_table(b, ix);
    }
}

#[cfg(all(target_arch = "aarch64", target_endian = "little"))]
fn fastest(b: &[u8], ix: &mut Index) {
    neon::pass(b, ix);
}

#[cfg(not(any(
    target_arch = "x86_64",
    all(target_arch = "aarch64", target_endian = "little")
)))]
fn fastest(b: &[u8], ix: &mut Index) {
    by_table(b, ix);
}

/// [`pass`] a byte at a time.
#[cfg(any(test, not(all(target_arch = "aarch64", target_endian = "little"))))]
fn by_table(b: &[u8], ix: &mut Index) {
    pass(b, ix, |chunk| {
        // eight classes' bits gathered at once: a byte's are spread over eight words
        let mut m = Masks {
            markup: 0,
            lines: 0,
            equals: 0,
            ticks: 0,
            pipes: 0,
            carets: 0,
            returns: 0,
        };
        for (i, &c) in chunk.iter().enumerate() {
            let class = CLASS[c as usize];
            let bit = |is: bool| u64::from(is) << i;
            m.markup |= bit(class & MARKUP != 0);
            m.lines |= bit(c == b'\n');
            m.equals |= bit(c == b'=');
            m.ticks |= bit(class & TICK != 0);
            m.pipes |= bit(class & PIPE != 0);
            m.carets |= bit(class & CARET != 0);
            m.returns |= bit(class & RETURN != 0);
        }
        m
    });
}

/// The marks of a text too short to be worth an [`index`] (a table cell rewritten).
pub fn marks_of(b: &[u8], out: &mut Vec<Word>) {
    out.clear();
    out.resize(b.len() / 64 + 2, Word::default());
    for (i, &c) in b.iter().enumerate() {
        let pair = c == b'=' && b.get(i + 1) == Some(&b'=') && (i == 0 || b[i - 1] != b'=');
        let (word, bit) = (&mut out[i / 64], 1 << (i % 64));
        let class = CLASS[c as usize];
        if class & MARKUP != 0 || pair {
            word.any |= bit;
        }
        if class & TICK != 0 {
            word.ticks |= bit;
        }
        if class & PIPE != 0 {
            word.pipes |= bit;
        }
    }
}

/// The index of `b`, 64 bytes at a time through `masks`. Inlined into each caller, so that it's compiled
/// for the features that one enables.
#[inline(always)]
fn pass(b: &[u8], ix: &mut Index, masks: impl Fn(&[u8; 64]) -> Masks) {
    let (chunks, rest) = b.as_chunks::<64>();
    let mut tail = [0u8; 64];
    tail[..rest.len()].copy_from_slice(rest);
    let last = (!rest.is_empty()).then_some(&tail);
    // the last chunk's final `=`, when it starts a run
    let (mut open, mut held) = (false, false);
    let mut returns = 0;
    for (k, chunk) in chunks.iter().chain(last).enumerate() {
        let Masks {
            markup: mut any,
            mut lines,
            equals: e,
            ticks,
            pipes,
            mut carets,
            returns: r,
        } = masks(chunk);
        returns |= r;
        if e != 0 || held {
            if held
                && e & 1 != 0
                && open
                && let Some(last) = ix.marks.last_mut()
            {
                last.any |= 1 << 63;
            }
            any |= e & (e >> 1) & !(e << 1 | u64::from(held));
            // whether the chunk's last `=` starts its run: the byte before it isn't one
            open = e >> 62 == 2;
            held = e >> 63 != 0;
        }
        ix.marks.push(Word { any, ticks, pipes });
        ix.starts.reserve(64);
        let base = (k * 64) as u32;
        // four are written whatever there is, so that the usual none to four take no branch
        let (len, n) = (ix.starts.len(), lines.count_ones() as usize);
        // SAFETY: 64 more were just reserved, and the first `n` of those written are lines' starts
        unsafe {
            let to = ix.starts.as_mut_ptr().add(len);
            for i in 0..4 {
                *to.add(i) = base.wrapping_add(1 + lines.trailing_zeros());
                lines &= lines.wrapping_sub(1);
            }
            for i in 4..n {
                *to.add(i) = base + 1 + lines.trailing_zeros();
                lines &= lines - 1;
            }
            ix.starts.set_len(len + n);
        }
        while carets != 0 {
            ix.carets.push(base + carets.trailing_zeros());
            carets &= carets - 1;
        }
    }
    ix.returns = returns != 0;
}

#[cfg(target_arch = "x86_64")]
mod x86 {
    use std::arch::x86_64::*;

    use super::{HI, Index, LO, MARKUP, Masks, pass};

    #[target_feature(enable = "avx2,bmi1,popcnt")]
    pub fn avx2(b: &[u8], ix: &mut Index) {
        // SAFETY: both tables are 32 bytes
        let (lo, hi) = unsafe {
            (
                _mm256_loadu_si256(LO.as_ptr().cast()),
                _mm256_loadu_si256(HI.as_ptr().cast()),
            )
        };
        let nibble = _mm256_set1_epi8(0x0f);
        let markup = _mm256_set1_epi8(MARKUP as i8);
        let zero = _mm256_setzero_si256();
        let nl = _mm256_set1_epi8(b'\n' as i8);
        let eq = _mm256_set1_epi8(b'=' as i8);
        // markup, newlines, equals signs, then a class each: its bit moved to the top of its byte
        let half = |v: __m256i| -> [u64; 7] {
            let l = _mm256_shuffle_epi8(lo, _mm256_and_si256(v, nibble));
            let h = _mm256_shuffle_epi8(hi, _mm256_and_si256(_mm256_srli_epi16(v, 4), nibble));
            let class = _mm256_and_si256(l, h);
            let none = _mm256_cmpeq_epi8(_mm256_and_si256(class, markup), zero);
            let bits = |v| u64::from(_mm256_movemask_epi8(v) as u32);
            [
                u64::from(!_mm256_movemask_epi8(none) as u32),
                bits(_mm256_cmpeq_epi8(v, nl)),
                bits(_mm256_cmpeq_epi8(v, eq)),
                bits(_mm256_slli_epi16(class, 4)),
                bits(_mm256_slli_epi16(class, 2)),
                bits(_mm256_slli_epi16(class, 1)),
                bits(class),
            ]
        };
        pass(b, ix, |chunk| {
            // SAFETY: both loads are inside the 64 bytes
            let (a, z) = unsafe {
                (
                    _mm256_loadu_si256(chunk.as_ptr().cast()),
                    _mm256_loadu_si256(chunk.as_ptr().add(32).cast()),
                )
            };
            let (a, z) = (half(a), half(z));
            whole(std::array::from_fn(|i| a[i] | z[i] << 32))
        });
    }

    #[target_feature(enable = "ssse3")]
    pub fn ssse3(b: &[u8], ix: &mut Index) {
        // SAFETY: 16 bytes of each table, which hold 32
        let (lo, hi) = unsafe {
            (
                _mm_loadu_si128(LO.as_ptr().cast()),
                _mm_loadu_si128(HI.as_ptr().cast()),
            )
        };
        let nibble = _mm_set1_epi8(0x0f);
        let markup = _mm_set1_epi8(MARKUP as i8);
        let zero = _mm_setzero_si128();
        let nl = _mm_set1_epi8(b'\n' as i8);
        let eq = _mm_set1_epi8(b'=' as i8);
        // as `avx2`'s, of 16 bytes
        let quarter = |v: __m128i| -> [u64; 7] {
            let l = _mm_shuffle_epi8(lo, _mm_and_si128(v, nibble));
            let h = _mm_shuffle_epi8(hi, _mm_and_si128(_mm_srli_epi16(v, 4), nibble));
            let class = _mm_and_si128(l, h);
            let none = _mm_cmpeq_epi8(_mm_and_si128(class, markup), zero);
            let bits = |v| _mm_movemask_epi8(v) as u64;
            [
                bits(none) ^ 0xffff,
                bits(_mm_cmpeq_epi8(v, nl)),
                bits(_mm_cmpeq_epi8(v, eq)),
                bits(_mm_slli_epi16(class, 4)),
                bits(_mm_slli_epi16(class, 2)),
                bits(_mm_slli_epi16(class, 1)),
                bits(class),
            ]
        };
        pass(b, ix, |chunk| {
            let mut all = [0; 7];
            for (i, part) in chunk.as_chunks::<16>().0.iter().enumerate() {
                // SAFETY: the part is 16 bytes
                let v = unsafe { _mm_loadu_si128(part.as_ptr().cast()) };
                let q = quarter(v);
                for (all, q) in all.iter_mut().zip(q) {
                    *all |= q << (16 * i);
                }
            }
            whole(all)
        });
    }

    #[inline(always)]
    fn whole([markup, lines, equals, ticks, pipes, carets, returns]: [u64; 7]) -> Masks {
        Masks {
            markup,
            lines,
            equals,
            ticks,
            pipes,
            carets,
            returns,
        }
    }
}

#[cfg(all(target_arch = "aarch64", target_endian = "little"))]
mod neon {
    use std::arch::aarch64::*;

    use super::{CARET, HI, Index, LO, MARKUP, Masks, PIPE, RETURN, TICK};

    /// [`super::pass`] with NEON, which every 64-bit ARM CPU ada is built for has.
    pub fn pass(b: &[u8], ix: &mut Index) {
        super::pass(b, ix, |chunk| {
            // SAFETY: NEON is in the target's baseline; the loads are of 16 bytes of the tables' 32
            // and of the 64 bytes
            unsafe {
                let (lo, hi) = (vld1q_u8(LO.as_ptr()), vld1q_u8(HI.as_ptr()));
                let p = chunk.as_ptr();
                let v = [0, 16, 32, 48].map(|at| vld1q_u8(p.add(at)));
                let class = v.map(|v| {
                    let l = vqtbl1q_u8(lo, vandq_u8(v, vdupq_n_u8(15)));
                    vandq_u8(l, vqtbl1q_u8(hi, vshrq_n_u8::<4>(v)))
                });
                let of = |bits: u8| gather(class.map(|c| vtstq_u8(c, vdupq_n_u8(bits))));
                let is = |byte: u8| gather(v.map(|v| vceqq_u8(v, vdupq_n_u8(byte))));
                Masks {
                    markup: of(MARKUP),
                    lines: is(b'\n'),
                    equals: is(b'='),
                    ticks: of(TICK),
                    pipes: of(PIPE),
                    carets: of(CARET),
                    returns: of(RETURN),
                }
            }
        });
    }

    /// A bit for each of the 64 bytes, all ones or all zeros: each keeps the bit of its place in its
    /// eight, and adding neighbors three times puts the eight in one byte.
    ///
    /// SAFETY: the CPU has NEON.
    #[inline(always)]
    unsafe fn gather(v: [uint8x16_t; 4]) -> u64 {
        // SAFETY: the caller's
        unsafe {
            let places = vreinterpretq_u8_u64(vdupq_n_u64(0x8040_2010_0804_0201));
            let [a, b, c, d] = v.map(|v| vandq_u8(v, places));
            let sum = vpaddq_u8(vpaddq_u8(a, b), vpaddq_u8(c, d));
            vgetq_lane_u64::<0>(vreinterpretq_u64_u8(vpaddq_u8(sum, sum)))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    type Pass = fn(&[u8], &mut Index);

    /// Every pass this CPU can take, by name.
    fn passes() -> Vec<(&'static str, Pass)> {
        #[allow(unused_mut, reason = "the x86 passes are added below")]
        let mut all: Vec<(&str, Pass)> = vec![("fastest", fastest), ("by_table", by_table)];
        #[cfg(target_arch = "x86_64")]
        {
            if is_x86_feature_detected!("avx2") && is_x86_feature_detected!("bmi1") {
                // SAFETY: the CPU has the features
                all.push(("avx2", |b, ix| unsafe { x86::avx2(b, ix) }));
            }
            if is_x86_feature_detected!("ssse3") {
                // SAFETY: as above
                all.push(("ssse3", |b, ix| unsafe { x86::ssse3(b, ix) }));
            }
        }
        all
    }

    #[test]
    fn every_pass_finds_what_a_byte_at_a_time_does() {
        let dense = b"a=\n*[ `\\&_~$<]x=|^\r\x8d\xdc".to_vec();
        let every: Vec<u8> = (0..=255).collect();
        let mut seed = 7u64;
        let mut next = |n: usize| {
            seed = seed
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            (seed >> 33) as usize % n
        };
        // Miri takes minutes for them all
        let step = if cfg!(miri) { 37 } else { 1 };
        for len in (0..400).step_by(step) {
            for alphabet in [&dense, &every, &b"=".to_vec(), &b"==\n".to_vec()] {
                let b: Vec<u8> = (0..len).map(|_| alphabet[next(alphabet.len())]).collect();
                let mut marks = Vec::new();
                marks_of(&b, &mut marks);
                let b = &b;
                let places = |c: u8| (0..len).filter(move |&i| b[i] == c).map(|i| i as u32);
                let starts: Vec<u32> = places(b'\n').map(|i| i + 1).collect();
                let carets: Vec<u32> = places(b'^').collect();
                for (name, pass) in passes() {
                    let mut ix = Index {
                        starts: Vec::new(),
                        marks: Vec::new(),
                        carets: Vec::new(),
                        returns: false,
                    };
                    pass(b, &mut ix);
                    let words = |w: &Word| (w.any, w.ticks, w.pipes);
                    for (i, (a, m)) in ix.marks.iter().zip(&marks).enumerate() {
                        assert_eq!(words(a), words(m), "{name}: word {i} of {b:?}");
                    }
                    assert_eq!(ix.starts, starts, "{name}: {b:?}");
                    assert_eq!(ix.carets, carets, "{name}: {b:?}");
                    assert_eq!(ix.returns, b.contains(&b'\r'), "{name}: {b:?}");
                }
            }
        }
    }

    #[test]
    fn lines_end_with_the_text() {
        let starts = |text: &str| index(text).starts;
        assert_eq!(starts(""), [0, 0]);
        assert_eq!(starts("a"), [0, 1]);
        assert_eq!(starts("a\n"), [0, 2]);
        assert_eq!(starts("a\n\nb"), [0, 2, 3, 4]);
        assert_eq!(starts("\n"), [0, 1]);
    }
}
