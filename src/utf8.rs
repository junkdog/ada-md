//! Whether bytes read are UTF-8 (INIT-008). Every document's are checked once as it loads, and
//! std's check goes a byte at a time through whatever isn't ASCII. This one looks up each pair of
//! neighboring bytes in three tables, 16 or 32 at a time: "Validating UTF-8 In Less Than One
//! Instruction Per Byte" (Keiser and Lemire, 2021). With AVX2 or SSSE3 where the CPU has them, with
//! NEON on ARM, else std's. They differ only in the few operations of `Vector`; the check
//! (`check`) is the same code.
//!
//! It only says whether: where the bytes go wrong is left to std, for the rare text that does.

/// Whether `b` is UTF-8.
#[cfg(target_arch = "x86_64")]
pub fn valid(b: &[u8]) -> bool {
    if is_x86_feature_detected!("avx2") {
        // SAFETY: the CPU has the feature it enables
        unsafe { x86::avx2(b) }
    } else if is_x86_feature_detected!("ssse3") {
        // SAFETY: as above
        unsafe { x86::ssse3(b) }
    } else {
        std::str::from_utf8(b).is_ok()
    }
}

/// Whether `b` is UTF-8.
#[cfg(all(target_arch = "aarch64", target_endian = "little"))]
pub fn valid(b: &[u8]) -> bool {
    neon::valid(b)
}

/// Whether `b` is UTF-8.
#[cfg(not(any(
    target_arch = "x86_64",
    all(target_arch = "aarch64", target_endian = "little")
)))]
pub fn valid(b: &[u8]) -> bool {
    std::str::from_utf8(b).is_ok()
}

/// `b` as text, when it's UTF-8.
pub fn str(b: &[u8]) -> Option<&str> {
    // SAFETY: just checked
    valid(b).then(|| unsafe { std::str::from_utf8_unchecked(b) })
}

/// `bytes` as text, in the same allocation, or back as they were when they aren't UTF-8.
pub fn string(bytes: Vec<u8>) -> Result<String, Vec<u8>> {
    match valid(&bytes) {
        // SAFETY: just checked
        true => Ok(unsafe { String::from_utf8_unchecked(bytes) }),
        false => Err(bytes),
    }
}

/// `bytes` as text, in the same allocation; copied only when some aren't UTF-8, which are
/// replaced as [`String::from_utf8_lossy`] does.
pub fn lossy(bytes: Vec<u8>) -> String {
    string(bytes).unwrap_or_else(|bytes| String::from_utf8_lossy(&bytes).into_owned())
}

/// `bytes`, all of an input, in UTF-8 when they are text in UTF-16 with its mark, as Windows' tools write it
/// (ACT-028); any others as they are.
pub fn from_utf16(bytes: Vec<u8>) -> Vec<u8> {
    ada_tlv::utf16::decode(&bytes).map_or(bytes, String::into_bytes)
}

/// How many bytes the byte order mark takes that an input starting with `start` has, as Windows' editors
/// write it: 3, or 0 without one. A document's text leaves it out (PAR-029), so what is at `n` in the text is
/// at `n` and these in the file.
pub fn mark_len(start: &[u8]) -> usize {
    start.len() - ada_tlv::without_bom(start).len()
}

/// `bytes`, an input from its start, without its byte order mark, in the same allocation. For what is shown as
/// text: a view is one of all the bytes.
pub fn unmarked(mut bytes: Vec<u8>) -> Vec<u8> {
    bytes.drain(..mark_len(&bytes));
    bytes
}

/// What's wrong with a pair of neighboring bytes, a bit for each way. A pair is wrong in a way when
/// the entries of all three tables, for the first byte's high and low four bits and the second's
/// high four, have its bit.
#[cfg_attr(
    not(any(target_arch = "x86_64", target_arch = "aarch64")),
    allow(dead_code)
)]
mod wrong {
    /// A character's first byte, then no continuation.
    const SHORT: u8 = 1;
    /// ASCII, then a continuation.
    const LONG: u8 = 2;
    /// Three bytes for what fits two (`E0 80..9F`).
    const OVER3: u8 = 4;
    /// Past U+10FFFF (`F4 90..`, `F5..`).
    const LARGE: u8 = 8;
    /// A surrogate (`ED A0..BF`).
    const SURROGATE: u8 = 16;
    /// Two bytes for ASCII (`C0`, `C1`).
    const OVER2: u8 = 32;
    /// Four bytes for what fits three (`F0 80..8F`), or `F5..` before `80..8F`.
    const OVER4: u8 = 64;
    /// Two continuations: right only as a third or a fourth byte, so this bit is held against
    /// where those belong.
    const TWO: u8 = 128;
    /// Ways the first byte's low four bits say nothing of.
    const ANY: u8 = SHORT | LONG | TWO;

    /// By the first byte's high four bits.
    pub const FIRST_HIGH: [u8; 16] = {
        let mut t = [LONG; 16];
        let mut i = 8;
        while i < 12 {
            t[i] = TWO;
            i += 1;
        }
        t[0xc] = SHORT | OVER2;
        t[0xd] = SHORT;
        t[0xe] = SHORT | OVER3 | SURROGATE;
        t[0xf] = SHORT | LARGE | OVER4;
        t
    };
    /// By the first byte's low four bits.
    pub const FIRST_LOW: [u8; 16] = {
        let mut t = [ANY | LARGE | OVER4; 16];
        t[0] = ANY | OVER3 | OVER2 | OVER4;
        t[1] = ANY | OVER2;
        t[2] = ANY;
        t[3] = ANY;
        t[4] = ANY | LARGE;
        t[0xd] |= SURROGATE;
        t
    };
    /// By the second byte's high four bits.
    pub const SECOND_HIGH: [u8; 16] = {
        let mut t = [SHORT; 16];
        let continued = LONG | OVER2 | TWO;
        t[8] = continued | OVER3 | OVER4;
        t[9] = continued | OVER3 | LARGE;
        t[0xa] = continued | SURROGATE | LARGE;
        t[0xb] = continued | SURROGATE | LARGE;
        t
    };
}

/// 16 or 32 bytes at once, as [`check`] needs them.
///
/// SAFETY, of every function: the CPU has the features the implementation's intrinsics need.
/// Each is inlined, so that it's compiled for those its caller enables.
#[cfg(any(
    target_arch = "x86_64",
    all(target_arch = "aarch64", target_endian = "little")
))]
trait Vector: Copy {
    /// Vectors in 64 bytes.
    const IN_64: usize;
    /// The `i`th vector of `chunk`.
    unsafe fn load(chunk: &[u8; 64], i: usize) -> Self;
    unsafe fn splat(byte: u8) -> Self;
    /// `table` for each 16 bytes [`Vector::look_up`] looks up.
    unsafe fn table(table: &[u8; 16]) -> Self;
    /// `self`'s bytes, each under 16, as entries of the table.
    unsafe fn look_up(self, table: Self) -> Self;
    unsafe fn or(self, other: Self) -> Self;
    unsafe fn and(self, other: Self) -> Self;
    unsafe fn xor(self, other: Self) -> Self;
    /// Each byte's high four bits.
    unsafe fn high(self) -> Self;
    /// Each byte less `n`, or 0.
    unsafe fn less(self, n: u8) -> Self;
    /// The bytes one, two and three before each of `self`'s, which follow `before`'s.
    unsafe fn earlier(self, before: Self) -> [Self; 3];
    unsafe fn is_ascii(self) -> bool;
    unsafe fn is_zero(self) -> bool;
}

/// Whether `b` is UTF-8.
///
/// SAFETY: [`Vector`]'s.
#[cfg(any(
    target_arch = "x86_64",
    all(target_arch = "aarch64", target_endian = "little")
))]
#[inline(always)]
unsafe fn check<V: Vector>(b: &[u8]) -> bool {
    // SAFETY: the caller's
    unsafe {
        let first_high = V::table(&wrong::FIRST_HIGH);
        let first_low = V::table(&wrong::FIRST_LOW);
        let second_high = V::table(&wrong::SECOND_HIGH);
        let (low, top) = (V::splat(0x0f), V::splat(0x80));
        let mut errors = V::splat(0);
        let (chunks, rest) = b.as_chunks::<64>();
        // the rest and a zero at least, which shows a character cut short at the end
        let mut tail = [0u8; 64];
        tail[..rest.len()].copy_from_slice(rest);
        // the vector before, and whether its chunk may have left a character open
        let (mut before, mut open) = (V::splat(0), false);
        for chunk in chunks.iter().chain([&tail]) {
            let mut all = V::load(chunk, 0);
            for i in 1..V::IN_64 {
                all = all.or(V::load(chunk, i));
            }
            let ascii = all.is_ascii();
            if ascii && !open {
                before = V::load(chunk, V::IN_64 - 1);
                continue;
            }
            for i in 0..V::IN_64 {
                let v = V::load(chunk, i);
                let [one, two, three] = v.earlier(before);
                let pair = (one.high().look_up(first_high))
                    .and(one.and(low).look_up(first_low))
                    .and(v.high().look_up(second_high));
                // the top bit where a third byte belongs (two after `E0..`) or a fourth (three
                // after `F0..`), as `pair`'s `TWO` has it where there is one
                let due = two.less(0xe0 - 0x80).or(three.less(0xf0 - 0x80)).and(top);
                errors = errors.or(pair.xor(due));
                before = v;
            }
            open = !ascii;
        }
        errors.is_zero()
    }
}

#[cfg(target_arch = "x86_64")]
mod x86 {
    use std::arch::x86_64::*;

    use super::{Vector, check};

    #[target_feature(enable = "avx2")]
    pub fn avx2(b: &[u8]) -> bool {
        // SAFETY: AVX2 is enabled here
        unsafe { check::<__m256i>(b) }
    }

    #[target_feature(enable = "ssse3")]
    pub fn ssse3(b: &[u8]) -> bool {
        // SAFETY: SSSE3 is enabled here
        unsafe { check::<__m128i>(b) }
    }

    // SAFETY, of both: the caller's CPU has the features, and `load` reads inside its 64 bytes, as
    // the slice's bounds check holds it to
    impl Vector for __m256i {
        const IN_64: usize = 2;

        #[inline(always)]
        unsafe fn load(chunk: &[u8; 64], i: usize) -> Self {
            unsafe { _mm256_loadu_si256(chunk.as_chunks::<32>().0[i].as_ptr().cast()) }
        }

        #[inline(always)]
        unsafe fn splat(byte: u8) -> Self {
            unsafe { _mm256_set1_epi8(byte as i8) }
        }

        #[inline(always)]
        unsafe fn table(table: &[u8; 16]) -> Self {
            unsafe { _mm256_broadcastsi128_si256(_mm_loadu_si128(table.as_ptr().cast())) }
        }

        #[inline(always)]
        unsafe fn look_up(self, table: Self) -> Self {
            unsafe { _mm256_shuffle_epi8(table, self) }
        }

        #[inline(always)]
        unsafe fn or(self, other: Self) -> Self {
            unsafe { _mm256_or_si256(self, other) }
        }

        #[inline(always)]
        unsafe fn and(self, other: Self) -> Self {
            unsafe { _mm256_and_si256(self, other) }
        }

        #[inline(always)]
        unsafe fn xor(self, other: Self) -> Self {
            unsafe { _mm256_xor_si256(self, other) }
        }

        #[inline(always)]
        unsafe fn high(self) -> Self {
            unsafe { _mm256_and_si256(_mm256_srli_epi16::<4>(self), _mm256_set1_epi8(0x0f)) }
        }

        #[inline(always)]
        unsafe fn less(self, n: u8) -> Self {
            unsafe { _mm256_subs_epu8(self, _mm256_set1_epi8(n as i8)) }
        }

        #[inline(always)]
        unsafe fn earlier(self, before: Self) -> [Self; 3] {
            unsafe {
                // the shift goes by halves of 16: this is the 16 bytes before each
                let joined = _mm256_permute2x128_si256::<0x21>(before, self);
                [
                    _mm256_alignr_epi8::<15>(self, joined),
                    _mm256_alignr_epi8::<14>(self, joined),
                    _mm256_alignr_epi8::<13>(self, joined),
                ]
            }
        }

        #[inline(always)]
        unsafe fn is_ascii(self) -> bool {
            unsafe { _mm256_movemask_epi8(self) == 0 }
        }

        #[inline(always)]
        unsafe fn is_zero(self) -> bool {
            unsafe { _mm256_testz_si256(self, self) == 1 }
        }
    }

    impl Vector for __m128i {
        const IN_64: usize = 4;

        #[inline(always)]
        unsafe fn load(chunk: &[u8; 64], i: usize) -> Self {
            unsafe { _mm_loadu_si128(chunk.as_chunks::<16>().0[i].as_ptr().cast()) }
        }

        #[inline(always)]
        unsafe fn splat(byte: u8) -> Self {
            unsafe { _mm_set1_epi8(byte as i8) }
        }

        #[inline(always)]
        unsafe fn table(table: &[u8; 16]) -> Self {
            unsafe { _mm_loadu_si128(table.as_ptr().cast()) }
        }

        #[inline(always)]
        unsafe fn look_up(self, table: Self) -> Self {
            unsafe { _mm_shuffle_epi8(table, self) }
        }

        #[inline(always)]
        unsafe fn or(self, other: Self) -> Self {
            unsafe { _mm_or_si128(self, other) }
        }

        #[inline(always)]
        unsafe fn and(self, other: Self) -> Self {
            unsafe { _mm_and_si128(self, other) }
        }

        #[inline(always)]
        unsafe fn xor(self, other: Self) -> Self {
            unsafe { _mm_xor_si128(self, other) }
        }

        #[inline(always)]
        unsafe fn high(self) -> Self {
            unsafe { _mm_and_si128(_mm_srli_epi16::<4>(self), _mm_set1_epi8(0x0f)) }
        }

        #[inline(always)]
        unsafe fn less(self, n: u8) -> Self {
            unsafe { _mm_subs_epu8(self, _mm_set1_epi8(n as i8)) }
        }

        #[inline(always)]
        unsafe fn earlier(self, before: Self) -> [Self; 3] {
            unsafe {
                [
                    _mm_alignr_epi8::<15>(self, before),
                    _mm_alignr_epi8::<14>(self, before),
                    _mm_alignr_epi8::<13>(self, before),
                ]
            }
        }

        #[inline(always)]
        unsafe fn is_ascii(self) -> bool {
            unsafe { _mm_movemask_epi8(self) == 0 }
        }

        #[inline(always)]
        unsafe fn is_zero(self) -> bool {
            unsafe { _mm_movemask_epi8(_mm_cmpeq_epi8(self, _mm_setzero_si128())) == 0xffff }
        }
    }
}

#[cfg(all(target_arch = "aarch64", target_endian = "little"))]
mod neon {
    use std::arch::aarch64::*;

    use super::{Vector, check};

    pub fn valid(b: &[u8]) -> bool {
        // SAFETY: NEON is in the target's baseline
        unsafe { check::<uint8x16_t>(b) }
    }

    // SAFETY: NEON is in the target's baseline, and `load` reads inside its 64 bytes, as the
    // slice's bounds check holds it to
    impl Vector for uint8x16_t {
        const IN_64: usize = 4;

        #[inline(always)]
        unsafe fn load(chunk: &[u8; 64], i: usize) -> Self {
            unsafe { vld1q_u8(chunk.as_chunks::<16>().0[i].as_ptr()) }
        }

        #[inline(always)]
        unsafe fn splat(byte: u8) -> Self {
            unsafe { vdupq_n_u8(byte) }
        }

        #[inline(always)]
        unsafe fn table(table: &[u8; 16]) -> Self {
            unsafe { vld1q_u8(table.as_ptr()) }
        }

        #[inline(always)]
        unsafe fn look_up(self, table: Self) -> Self {
            unsafe { vqtbl1q_u8(table, self) }
        }

        #[inline(always)]
        unsafe fn or(self, other: Self) -> Self {
            unsafe { vorrq_u8(self, other) }
        }

        #[inline(always)]
        unsafe fn and(self, other: Self) -> Self {
            unsafe { vandq_u8(self, other) }
        }

        #[inline(always)]
        unsafe fn xor(self, other: Self) -> Self {
            unsafe { veorq_u8(self, other) }
        }

        #[inline(always)]
        unsafe fn high(self) -> Self {
            unsafe { vshrq_n_u8::<4>(self) }
        }

        #[inline(always)]
        unsafe fn less(self, n: u8) -> Self {
            unsafe { vqsubq_u8(self, vdupq_n_u8(n)) }
        }

        #[inline(always)]
        unsafe fn earlier(self, before: Self) -> [Self; 3] {
            unsafe {
                [
                    vextq_u8::<15>(before, self),
                    vextq_u8::<14>(before, self),
                    vextq_u8::<13>(before, self),
                ]
            }
        }

        #[inline(always)]
        unsafe fn is_ascii(self) -> bool {
            unsafe { vmaxvq_u8(self) < 0x80 }
        }

        #[inline(always)]
        unsafe fn is_zero(self) -> bool {
            unsafe { vmaxvq_u8(self) == 0 }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    type Check = fn(&[u8]) -> bool;

    /// Every check this CPU can run, by name.
    fn checks() -> Vec<(&'static str, Check)> {
        #[allow(unused_mut, reason = "the x86 checks are added below")]
        let mut all: Vec<(&str, Check)> = vec![("valid", valid)];
        #[cfg(target_arch = "x86_64")]
        {
            if is_x86_feature_detected!("avx2") {
                // SAFETY: the CPU has the feature
                all.push(("avx2", |b| unsafe { x86::avx2(b) }));
            }
            if is_x86_feature_detected!("ssse3") {
                // SAFETY: as above
                all.push(("ssse3", |b| unsafe { x86::ssse3(b) }));
            }
        }
        all
    }

    /// Whether `b` is UTF-8, every check held to std's.
    fn agreed(checks: &[(&'static str, Check)], b: &[u8]) -> bool {
        let want = std::str::from_utf8(b).is_ok();
        for (name, check) in checks {
            assert_eq!(check(b), want, "{name}: {b:x?}");
        }
        want
    }

    /// Every lead byte and second byte, with what can follow, where a vector and a chunk end and
    /// inside them: each entry of the tables, and each way a character goes on over an edge.
    #[test]
    fn every_pair_is_read_as_std_reads_it() {
        let checks = checks();
        let (mut good, mut bad) = (0, 0);
        // Miri, here for the loads alone, takes a quarter of an hour for a twentieth of them
        let (ats, step): (&[usize], usize) = match cfg!(miri) {
            true => (&[14, 63], 397),
            false => (&[0, 5, 13, 14, 15, 16, 29, 30, 31, 32, 61, 62, 63, 64], 1),
        };
        let thirds = [
            &b""[..],
            b"a",
            b"\x80",
            b"\x80\x80",
            b"\xbf\xbf",
            b"\x80\x80\x80",
        ];
        for &at in ats {
            for pair in (0..=u16::MAX).step_by(step) {
                let [first, second] = pair.to_be_bytes();
                if first < 0x80 && second < 0x80 {
                    continue;
                }
                for third in thirds {
                    let mut b = [b'x'; 72];
                    b[at] = first;
                    b[at + 1] = second;
                    b[at + 2..at + 2 + third.len()].copy_from_slice(third);
                    // ended right after them, then with text past them
                    for len in [at + 2 + third.len(), 72] {
                        *(if agreed(&checks, &b[..len]) {
                            &mut good
                        } else {
                            &mut bad
                        }) += 1;
                    }
                }
            }
        }
        assert!(
            cfg!(miri) || good > 50 && bad > 50,
            "{good} good, {bad} bad"
        );
    }

    #[test]
    fn made_texts_are_read_as_std_reads_them() {
        let checks = checks();
        let pieces: [&[u8]; 16] = [
            b"a",
            b"plain text of some length, ",
            "é".as_bytes(),
            "—".as_bytes(),
            "漢字".as_bytes(),
            "🦀".as_bytes(),
            b"\n",
            b"                                                                  ",
            b"\x80",
            b"\xc3",
            b"\xe2\x80",
            b"\xf0\x9f\xa6",
            b"\xed\xa0\x80",
            b"\xc0\x80",
            b"\xf4\x90\x80\x80",
            b"\xff",
        ];
        let mut seed = 99u64;
        let mut random = move |n: usize| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            (seed >> 20) as usize % n
        };
        let runs = if cfg!(miri) { 150 } else { 200_000 };
        let (mut good, mut bad) = (0, 0);
        for _ in 0..runs {
            // half of them of the first eight alone, which are UTF-8
            let of = if random(2) == 0 { 8 } else { 16 };
            let b: Vec<u8> = (0..random(40))
                .flat_map(|_| pieces[random(of)])
                .copied()
                .collect();
            *(if agreed(&checks, &b) {
                &mut good
            } else {
                &mut bad
            }) += 1;
        }
        assert!(
            good > runs / 20 && bad > runs / 20,
            "{good} good, {bad} bad"
        );
    }

    #[test]
    fn text_stays_in_its_allocation() {
        let bytes = "grün ✜\n".repeat(40).into_bytes();
        let at = bytes.as_ptr();
        let text = lossy(bytes);
        assert_eq!(text.as_ptr(), at);
        assert_eq!(str(text.as_bytes()), Some(&*text));
        assert_eq!(string(b"a\xffb".to_vec()), Err(b"a\xffb".to_vec()));
        assert_eq!(lossy(b"a\xffb\xe2\x80".to_vec()), "a\u{fffd}b\u{fffd}");
        assert_eq!((str(b""), str(b"\x80")), (Some(""), None));
    }
}
