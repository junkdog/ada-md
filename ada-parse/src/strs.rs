//! Tables of strings without a pointer (INIT-005). A `&str` in a static is an address, and in a
//! position-independent binary the loader writes every address before `main`: a page of the data
//! copied and written for each 256 strings, at every start, whatever the run then reads. ada-parse's
//! tables of scopes and names were a third of what ada's start wrote. Here a list's strings are one
//! text and where each ends, built when compiled, so that a table is read-only data no start touches:
//!
//! ```text
//! const LEAF_LIST: [&str; 2] = ["comment.line", "comment.line punctuation.definition.comment"];
//! strs!(static LEAVES = LEAF_LIST);
//! ```
//!
//! The list is a `const` read only while compiling, so it isn't in the binary. A lookup is two loads
//! and a slice; a table of words to look up by their bytes is `words::Words`.

use std::cmp::Ordering;
use std::ops::Index;

/// `N` strings, `LEN` bytes in all (under 64 KB): [`strs!`](crate::strs!) makes one.
pub struct Strs<const N: usize, const LEN: usize> {
    /// Where each string ends in [`Strs::text`], and the next one starts.
    ends: [u16; N],
    text: [u8; LEN],
}

/// How many bytes the strings of `list` hold: a [`Strs`]' `LEN`.
pub const fn len_of(list: &[&str]) -> usize {
    let (mut n, mut i) = (0, 0);
    while i < list.len() {
        n += list[i].len();
        i += 1;
    }
    n
}

/// As [`len_of`] for lists joined by spaces ([`Strs::joined`]).
pub const fn len_joined(lists: &[&[&str]]) -> usize {
    let (mut n, mut i) = (0, 0);
    while i < lists.len() {
        n += len_of(lists[i]) + lists[i].len().saturating_sub(1);
        i += 1;
    }
    n
}

/// As [`len_joined`] for lists of indices into `names` ([`Strs::named`]).
pub const fn len_named(lists: &[&[u8]], names: &[&str]) -> usize {
    let (mut n, mut i) = (0, 0);
    while i < lists.len() {
        let mut k = 0;
        while k < lists[i].len() {
            n += names[lists[i][k] as usize].len() + (k > 0) as usize;
            k += 1;
        }
        i += 1;
    }
    n
}

/// The first strings of `pairs`, for a table of its own.
pub const fn firsts<const N: usize>(pairs: &[(&'static str, &'static str)]) -> [&'static str; N] {
    assert!(pairs.len() == N);
    let mut list = [""; N];
    let mut i = 0;
    while i < N {
        list[i] = pairs[i].0;
        i += 1;
    }
    list
}

/// The second strings of `pairs`.
pub const fn seconds<const N: usize>(pairs: &[(&'static str, &'static str)]) -> [&'static str; N] {
    assert!(pairs.len() == N);
    let mut list = [""; N];
    let mut i = 0;
    while i < N {
        list[i] = pairs[i].1;
        i += 1;
    }
    list
}

/// `list`'s words as strings: each is UTF-8, or the table doesn't build.
pub const fn texts<const N: usize>(words: &[&'static [u8]]) -> [&'static str; N] {
    assert!(words.len() == N);
    let mut list = [""; N];
    let mut i = 0;
    while i < N {
        list[i] = match std::str::from_utf8(words[i]) {
            Ok(s) => s,
            Err(_) => panic!("a word that isn't UTF-8"),
        };
        i += 1;
    }
    list
}

impl<const N: usize, const LEN: usize> Strs<N, LEN> {
    const EMPTY: Self = {
        assert!(LEN <= u16::MAX as usize);
        Strs {
            ends: [0; N],
            text: [0; LEN],
        }
    };

    /// `list`'s strings.
    pub const fn new(list: &[&str]) -> Self {
        assert!(list.len() == N);
        let mut t = Self::EMPTY;
        let (mut at, mut i) = (0, 0);
        while i < N {
            at = t.put(at, list[i]);
            t.ends[i] = at as u16;
            i += 1;
        }
        assert!(at == LEN);
        t
    }

    /// Each list's strings as one, a space between them.
    pub const fn joined(lists: &[&[&str]]) -> Self {
        assert!(lists.len() == N);
        let mut t = Self::EMPTY;
        let (mut at, mut i) = (0, 0);
        while i < N {
            let mut k = 0;
            while k < lists[i].len() {
                if k > 0 {
                    at = t.put(at, " ");
                }
                at = t.put(at, lists[i][k]);
                k += 1;
            }
            t.ends[i] = at as u16;
            i += 1;
        }
        assert!(at == LEN);
        t
    }

    /// As [`Strs::joined`], for lists of indices into `names`.
    pub const fn named(lists: &[&[u8]], names: &[&str]) -> Self {
        assert!(lists.len() == N);
        let mut t = Self::EMPTY;
        let (mut at, mut i) = (0, 0);
        while i < N {
            let mut k = 0;
            while k < lists[i].len() {
                if k > 0 {
                    at = t.put(at, " ");
                }
                at = t.put(at, names[lists[i][k] as usize]);
                k += 1;
            }
            t.ends[i] = at as u16;
            i += 1;
        }
        assert!(at == LEN);
        t
    }

    /// `s` written at `at`; where it ends.
    const fn put(&mut self, at: usize, s: &str) -> usize {
        let s = s.as_bytes();
        let mut k = 0;
        while k < s.len() {
            self.text[at + k] = s[k];
            k += 1;
        }
        at + s.len()
    }

    /// How many strings there are.
    #[inline(always)]
    #[allow(clippy::len_without_is_empty)] // no table is empty
    pub const fn len(&self) -> usize {
        N
    }

    /// String `i`, as [`slice::get`] gives a slice's.
    #[inline]
    pub fn get(&self, i: usize) -> Option<&str> {
        let end = usize::from(*self.ends.get(i)?);
        let start = if i == 0 {
            0
        } else {
            usize::from(self.ends[i - 1])
        };
        // SAFETY: the constructors wrote a whole `&str` (or several and the spaces between) at
        // `start..end`, within `text`, and nothing writes after them
        Some(unsafe { std::str::from_utf8_unchecked(self.text.get_unchecked(start..end)) })
    }

    /// Where `s` is among the strings, for a list in their order.
    pub fn search(&self, s: &str) -> Option<usize> {
        let (mut lo, mut hi) = (0, N);
        while lo < hi {
            let mid = usize::midpoint(lo, hi);
            match self[mid].cmp(s) {
                Ordering::Equal => return Some(mid),
                Ordering::Less => lo = mid + 1,
                Ordering::Greater => hi = mid,
            }
        }
        None
    }

    /// Whether `w` is one of the strings.
    pub fn has(&self, w: &[u8]) -> bool {
        self.iter().any(|s| s.as_bytes() == w)
    }

    /// Whether `w` is one of the strings, ignoring ASCII case.
    pub fn has_ci(&self, w: &[u8]) -> bool {
        self.iter().any(|s| s.as_bytes().eq_ignore_ascii_case(w))
    }

    /// The strings' bytes, in the list's order.
    #[inline]
    pub fn words(&self) -> impl Iterator<Item = &[u8]> {
        self.iter().map(str::as_bytes)
    }

    /// The strings, in the list's order.
    #[inline]
    pub fn iter(&self) -> impl Iterator<Item = &str> {
        let mut start = 0;
        self.ends.iter().map(move |&end| {
            let s = start..usize::from(end);
            start = s.end;
            // SAFETY: as in `get`
            unsafe { std::str::from_utf8_unchecked(self.text.get_unchecked(s)) }
        })
    }
}

impl<const N: usize, const LEN: usize> Index<usize> for Strs<N, LEN> {
    type Output = str;

    #[inline]
    fn index(&self, i: usize) -> &str {
        self.get(i).expect("a string of the table")
    }
}

/// `strs!(static NAME = LIST)`: the `const` list's strings as a [`Strs`]. `joined LISTS`: each of its
/// lists as one string, spaces between; `LISTS of NAMES`: the same for lists of indices into `NAMES`;
/// `bytes WORDS`: a list of byte strings.
#[macro_export]
#[doc(hidden)]
macro_rules! strs {
    ($(#[$m:meta])* $vis:vis static $name:ident = joined $lists:expr) => {
        $(#[$m])*
        $vis static $name: $crate::strs::Strs<
            { $lists.len() },
            { $crate::strs::len_joined(&$lists) },
        > = $crate::strs::Strs::joined(&$lists);
    };
    ($(#[$m:meta])* $vis:vis static $name:ident = bytes $words:ident) => {
        $crate::strs! {
            $(#[$m])*
            $vis static $name = $crate::strs::texts::<{ $words.len() }>(&$words)
        }
    };
    ($(#[$m:meta])* $vis:vis static $name:ident = $lists:ident of $names:expr) => {
        $(#[$m])*
        $vis static $name: $crate::strs::Strs<
            { $lists.len() },
            { $crate::strs::len_named(&$lists, &$names) },
        > = $crate::strs::Strs::named(&$lists, &$names);
    };
    ($(#[$m:meta])* $vis:vis static $name:ident = $list:expr) => {
        $(#[$m])*
        $vis static $name: $crate::strs::Strs<
            { $list.len() },
            { $crate::strs::len_of(&$list) },
        > = $crate::strs::Strs::new(&$list);
    };
}

#[cfg(test)]
mod tests {
    const LIST: [&str; 5] = ["", "a", "α β", "", "last"];
    const LISTS: [&[&str]; 4] = [&["a", "b c"], &[], &["δ"], &["", "x"]];
    const PICKS: [&[u8]; 3] = [&[4, 1], &[], &[2]];
    strs!(static PLAIN = LIST);
    strs!(static JOINED = joined LISTS);
    strs!(static NAMED = PICKS of LIST);

    #[test]
    fn a_table_holds_its_lists_strings() {
        assert_eq!(PLAIN.len(), LIST.len());
        for (i, s) in LIST.iter().enumerate() {
            assert_eq!(PLAIN.get(i), Some(*s));
            assert_eq!(&PLAIN[i], *s);
        }
        assert_eq!(PLAIN.get(LIST.len()), None);
        assert!(PLAIN.iter().eq(LIST));
    }

    const WORDS: &[&[u8]] = &[b"if", b"else", b""];
    strs!(static BYTES = bytes WORDS);

    #[test]
    fn a_table_of_byte_strings() {
        assert!(BYTES.words().eq(WORDS.iter().copied()));
        assert!(BYTES.has(b"else") && BYTES.has(b""));
        assert!(!BYTES.has(b"Else") && !BYTES.has(b"els"));
        assert!(BYTES.has_ci(b"eLSE") && !BYTES.has_ci(b"ife"));
    }

    const SORTED: [&str; 5] = ["", "Z", "a", "ab", "ω"];
    strs!(static ORDERED = SORTED);

    #[test]
    fn a_sorted_table_is_searched() {
        for (i, s) in SORTED.iter().enumerate() {
            assert_eq!(ORDERED.search(s), Some(i));
        }
        for s in ["A", "aa", "abc", "b", "ωω"] {
            assert_eq!(ORDERED.search(s), None, "{s}");
        }
    }

    #[test]
    fn joined_lists_are_one_string_each() {
        for (i, l) in LISTS.iter().enumerate() {
            assert_eq!(JOINED[i], l.join(" "));
        }
        assert!(NAMED.iter().eq(["last a", "", "α β"]));
    }
}
