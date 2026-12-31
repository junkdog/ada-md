//! Rust's byte classes: one table lookup a byte ([`CLASS`]), the runs of blanks and of a name on it. What was the C
//! family's lexical core (X-015): Rust's is the last scanner on it since Java's left for one of its own (X-251).

/// A blank: `\s` as far as ASCII goes.
pub const SPACE: u8 = 1;
/// `\w` in ASCII: a letter, a digit, `_`.
pub const WORD: u8 = 2;
/// A byte past ASCII.
pub const HIGH: u8 = 8;
pub const UPPER: u8 = 32;
pub const LOWER: u8 = 64;

/// Each byte's classes.
pub static CLASS: [u8; 256] = {
    let mut t = [0; 256];
    let mut c = 0;
    while c < 256 {
        let b = c as u8;
        t[c] = if b >= 0x80 {
            HIGH
        } else if b.is_ascii_uppercase() {
            WORD | UPPER
        } else if b.is_ascii_lowercase() {
            WORD | LOWER
        } else if b.is_ascii_digit() || b == b'_' {
            WORD
        } else if matches!(b, b' ' | b'\t' | b'\n' | b'\x0b' | b'\x0c' | b'\r') {
            SPACE
        } else {
            0
        };
        c += 1;
    }
    t
};

/// Where the blanks at `p` end.
#[inline(always)]
pub fn skip_blanks(b: &[u8], mut p: usize) -> usize {
    while p < b.len() && CLASS[usize::from(b[p])] & SPACE != 0 {
        p += 1;
    }
    p
}

/// Where the run from `p` of bytes whose classes meet `take` ends: a name in a language whose every byte past ASCII is
/// a letter (Rust's `\w`: `WORD | HIGH`), read a byte at a time on the table (X-054: no wider read gained).
#[inline(always)]
pub fn class_run(b: &[u8], mut p: usize, take: u8) -> usize {
    while p < b.len() && CLASS[usize::from(b[p])] & take != 0 {
        p += 1;
    }
    p
}
