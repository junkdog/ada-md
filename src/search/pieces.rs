//! A long text searched by several threads (SRCH-013): cut where lines start, its pieces are
//! searched on the [crew](crate::crew) and their matches put one after the other. Only for a
//! pattern that [stays in a line](super::stays_in_line), whose matches in a piece are those it has
//! there in the whole text.

use std::sync::atomic::{AtomicUsize, Ordering};

use super::{Match, Regex};

/// The text a thread searches at a time, cut at the next line's start: ~0.08 ms of a log's for a
/// rare word.
pub(super) const PIECE: usize = if cfg!(test) { 64 } else { 512 << 10 };

/// The text from which on several threads search it: less is searched before they're all awake.
pub(super) const LEAST: usize = 4 * PIECE;

/// The threads that search for [plain text](Regex::is_plain) at most: it's found about as fast as
/// memory is read, and eight took 80 MB no sooner than four, at twice the CPU.
const PLAIN_THREADS: usize = 4;

/// How many threads search `bytes` of a text for `re`.
pub(super) fn threads(re: &Regex, bytes: usize) -> usize {
    match bytes < LEAST {
        true => 1,
        false if re.is_plain() => crate::cores().min(PLAIN_THREADS),
        false => crate::cores(),
    }
}

/// What `find` finds in each of the pieces 0 to `n`, in that order, on `threads` threads. Once the
/// pieces before one have `room` matches, it may be left out, empty: so a frequent pattern's search
/// ends where it would on one thread, but for the pieces the others are at.
pub(super) fn find(
    threads: usize,
    n: usize,
    room: usize,
    find: impl Fn(usize, &mut Vec<Match>) + Sync,
) -> Vec<Vec<Match>> {
    // how many each piece has, 0 until it's searched
    let counts: Vec<AtomicUsize> = (0..n).map(|_| AtomicUsize::new(0)).collect();
    crate::crew::pieces_on(threads, n, |k| {
        let mut out = Vec::new();
        // of those before it alone: one after it may be done sooner
        let before: usize = counts[..k].iter().map(|n| n.load(Ordering::Relaxed)).sum();
        if before < room {
            find(k, &mut out);
            counts[k].store(out.len(), Ordering::Relaxed);
        }
        out
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The pieces that make up the first `room` matches are all searched, whichever is done first.
    #[test]
    fn no_piece_before_enough_is_left_out() {
        for room in [1, 7, 30, 1000] {
            for _ in 0..20 {
                let found = find(4, 40, room, |k, out| {
                    std::thread::sleep(std::time::Duration::from_micros(40 * (k % 4) as u64));
                    let at = |start| Match {
                        unit: k as u32,
                        start,
                        end: start + 1,
                    };
                    out.extend((0..k as u32 % 5).map(at));
                });
                assert_eq!(found.len(), 40);
                let mut had = 0;
                for (k, piece) in found.iter().enumerate() {
                    if had >= room {
                        break;
                    }
                    assert_eq!(piece.len(), k % 5, "piece {k}, room for {room}");
                    had += piece.len();
                }
            }
        }
    }
}
