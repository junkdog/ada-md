//! Sorts by a number, for lists that are short or rarely sorted. Each type a slice is sorted as, and each key it's
//! sorted by, has the compiler write the whole sort again, 7 to 9 KB of it; the sorts here share one (BIN-010).
//! They keep a number and an index an item, so a large list on a hot path is better sorted in place.

use std::ops::Range;

/// Sort `items` by `key`, equal ones in the order they're in.
pub fn by_key<T>(items: &mut [T], key: impl FnMut(&T) -> u64) {
    // std's sorts pairs of the key and an index, one type whatever `T` is
    items.sort_by_cached_key(key);
}

/// A key of two numbers, the first before the second. One past 32 bits counts as the largest of them.
pub fn pair(a: usize, b: usize) -> u64 {
    u64::from(cut(a)) << 32 | u64::from(cut(b))
}

/// A range's key by where it starts, the longest first of those that start together.
pub fn outer_first(range: &Range<usize>) -> u64 {
    u64::from(cut(range.start)) << 32 | u64::from(!cut(range.end))
}

/// A float's key, in [`f64::total_cmp`]'s order.
pub fn float(n: f64) -> u64 {
    let bits = n.to_bits();
    // a negative one's bits grow away from zero
    if n.is_sign_negative() {
        !bits
    } else {
        bits | 1 << 63
    }
}

fn cut(n: usize) -> u32 {
    u32::try_from(n).unwrap_or(u32::MAX)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn equal_keys_keep_their_order() {
        let mut items: Vec<(u32, usize)> = (0..200).map(|i| (i * 7 % 5, i as usize)).collect();
        let mut stable = items.clone();
        stable.sort_by_key(|i| i.0);
        by_key(&mut items, |i| u64::from(i.0));
        assert_eq!(items, stable);
    }

    #[test]
    fn keys_order_as_what_they_stand_for() {
        let ends = [0, 1, 2, 7, u32::MAX as usize - 1, u32::MAX as usize];
        let pairs: Vec<_> = ends
            .iter()
            .flat_map(|&a| ends.iter().map(move |&b| (a, b)))
            .collect();
        for &(a, b) in &pairs {
            for &(c, d) in &pairs {
                assert_eq!(pair(a, b).cmp(&pair(c, d)), (a, b).cmp(&(c, d)));
                assert_eq!(
                    outer_first(&(a..b)).cmp(&outer_first(&(c..d))),
                    a.cmp(&c).then(d.cmp(&b))
                );
            }
        }
        let floats = [
            f64::NEG_INFINITY,
            -2.5,
            -f64::MIN_POSITIVE,
            -0.0,
            0.0,
            1e-300,
            1.0,
            2.5,
            f64::INFINITY,
            f64::NAN,
            -f64::NAN,
        ];
        for a in floats {
            for b in floats {
                assert_eq!(float(a).cmp(&float(b)), a.total_cmp(&b), "{a} {b}");
            }
        }
    }
}
