//! CBOR (RFC 8949): its items' heads, and byte strings that hold CBOR or a certificate.

use crate::{Error, Item, MAX_DEPTH, Reader, Tree, What, Why, check_depth};

/// What an item's head says it is. A length or a count is `None` when it is indefinite.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Head {
    Uint(u64),
    /// The number `-1 - n`.
    Nint(u64),
    Bytes(Option<u64>),
    Text(Option<u64>),
    Array(Option<u64>),
    /// Of this many keys, each with a value.
    Map(Option<u64>),
    Tag(u64),
    /// `false`, `true`, `null` and `undefined` are 20 to 23.
    Simple(u8),
    Float(f64),
}

/// The tag of a byte string that holds CBOR.
const ENCODED: u64 = 24;

/// Whether a byte string under `tag` is a value itself, which holds no item (IANA's CBOR tags): a bignum, a
/// UUID, a MAC or an IP address, a typed array of numbers (RFC 8746), an object identifier (RFC 9090).
fn is_value(tag: u64) -> bool {
    matches!(tag, 2 | 3 | 37 | 48 | 52 | 54 | 64..=87 | 110..=112 | 260 | 261)
}

/// The items of `input`, one after another to its end (a CBOR sequence, RFC 8742).
pub(crate) fn read(input: &[u8]) -> Tree {
    Reader::new(input, false).all(Reader::cbor)
}

/// Whether `input` is one item, its text UTF-8.
pub(crate) fn is_one(input: &[u8]) -> bool {
    lacks(input) == Some(0)
}

/// How many bytes at least `input` lacks of the one item it starts, its text UTF-8: none when it is all of it.
/// `None` when it starts none, or goes on after one. Keeps no items, so it takes no memory by the input's length.
pub(crate) fn lacks(input: &[u8]) -> Option<u64> {
    // the containers around the item at `at`, under them the input, which holds one
    let mut open = vec![Open::Items(1)];
    let mut at = 0;
    loop {
        // one more than the depth of the item at `at`
        let around = open.len();
        let Some(top) = open.last_mut() else {
            return (at == input.len()).then_some(0);
        };
        if *top == Open::Items(0) {
            open.pop();
            continue;
        }
        // each item to come takes a byte at least, and so does an end mark
        let rest = |open: &[Open]| {
            let least = open.iter().map(|of| match *of {
                Open::Items(n) => n,
                Open::Marked { .. } | Open::Parts { .. } => 1,
            });
            least.fold(0, u64::saturating_add)
        };
        if at == input.len() {
            return Some(rest(&open));
        }
        if input[at] == BREAK {
            match *top {
                // a key without its value
                Open::Items(_) | Open::Marked { odd: true, .. } => return None,
                Open::Marked { .. } | Open::Parts { .. } => {}
            }
            open.pop();
            at += 1;
            continue;
        }
        if around > usize::from(MAX_DEPTH) {
            return None;
        }
        let (item, header) = match head(input, at) {
            Ok(read) => read,
            Err(Error { why: Why::Cut, .. }) => return Some(rest(&open)),
            Err(_) => return None,
        };
        at += usize::from(header);
        match top {
            Open::Items(n) => *n -= 1,
            Open::Marked { map, odd } => *odd = *map && !*odd,
            Open::Parts { text } => match item {
                Head::Text(Some(_)) if *text => {}
                Head::Bytes(Some(_)) if !*text => {}
                _ => return None,
            },
        }
        match item {
            Head::Uint(_) | Head::Nint(_) | Head::Simple(_) | Head::Float(_) => {}
            Head::Bytes(Some(n)) | Head::Text(Some(n)) => {
                let left = &input[at..];
                let len = usize::try_from(n).map_or(left.len(), |n| n.min(left.len()));
                let past = n - len as u64;
                if matches!(item, Head::Text(_))
                    && let Err(e) = std::str::from_utf8(&left[..len])
                    // cut inside a character
                    && (past == 0 || e.error_len().is_some())
                {
                    return None;
                }
                if past > 0 {
                    return Some(past.saturating_add(rest(&open)));
                }
                at += len;
            }
            Head::Bytes(None) => open.push(Open::Parts { text: false }),
            Head::Text(None) => open.push(Open::Parts { text: true }),
            Head::Array(Some(n)) => open.push(Open::Items(n)),
            Head::Map(Some(n)) => open.push(Open::Items(n.saturating_mul(2))),
            Head::Array(None) => open.push(Open::Marked {
                map: false,
                odd: false,
            }),
            Head::Map(None) => open.push(Open::Marked {
                map: true,
                odd: false,
            }),
            Head::Tag(_) => open.push(Open::Items(1)),
        }
    }
}

/// A container [`lacks`] is in.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Open {
    /// So many more items.
    Items(u64),
    /// Items up to an end mark: a map's `odd` ones are keys whose value is to come.
    Marked { map: bool, odd: bool },
    /// The parts of a string, up to an end mark.
    Parts { text: bool },
}

/// The byte that ends an item of an indefinite length.
const BREAK: u8 = 0xff;

/// The head at `at` of `input`, and its bytes.
fn head(input: &[u8], at: usize) -> Result<(Head, u8), Error> {
    let error = |why| Error { at, why };
    let first = *input.get(at).ok_or(error(Why::Cut))?;
    let (major, info) = (first >> 5, first & 0x1f);
    let more = match info {
        0..=23 | 31 => 0,
        24..=27 => 1 << (info - 24),
        _ => return Err(error(Why::Invalid)),
    };
    let bytes = input.get(at + 1..at + 1 + more).ok_or(error(Why::Cut))?;
    let n = match more {
        0 => u64::from(info),
        _ => bytes.iter().fold(0, |n, &b| n << 8 | u64::from(b)),
    };
    let sized = (info != 31).then_some(n);
    let head = match (major, info) {
        (7, 31) => return Err(error(Why::Stray)),
        (0 | 1 | 6, 31) => return Err(error(Why::Invalid)),
        (0, _) => Head::Uint(n),
        (1, _) => Head::Nint(n),
        (2, _) => Head::Bytes(sized),
        (3, _) => Head::Text(sized),
        (4, _) => Head::Array(sized),
        (5, _) => Head::Map(sized),
        (6, _) => Head::Tag(n),
        (_, 25) => Head::Float(half(n as u16)),
        (_, 26) => Head::Float(f32::from_bits(n as u32).into()),
        (_, 27) => Head::Float(f64::from_bits(n)),
        // a value one byte could hold isn't written in two
        (_, 24) if n < 32 => return Err(error(Why::Invalid)),
        _ => Head::Simple(n as u8),
    };
    Ok((head, 1 + more as u8))
}

/// A half-precision float's value.
fn half(bits: u16) -> f64 {
    let (exponent, fraction) = (i32::from(bits >> 10 & 0x1f), f64::from(bits & 0x3ff));
    let size = match exponent {
        0 => fraction * 2_f64.powi(-24),
        31 if fraction == 0.0 => f64::INFINITY,
        31 => f64::NAN,
        _ => (fraction + 1024.0) * 2_f64.powi(exponent - 25),
    };
    if bits & 0x8000 != 0 { -size } else { size }
}

impl Reader<'_> {
    pub(crate) fn cbor(&mut self, at: usize, end: usize, depth: u16) -> Result<usize, Error> {
        check_depth(at, depth)?;
        let (head, header) = head(&self.input[..end], at)?;
        let content = at + usize::from(header);
        let i = self.items.len();
        self.push(at, (1, header), 0, depth, What::Cbor(head));
        let read = match head {
            Head::Uint(_) | Head::Nint(_) | Head::Simple(_) | Head::Float(_) => return Ok(content),
            Head::Bytes(Some(n)) | Head::Text(Some(n)) => {
                let end = self.cbor_string(i, n, end)?;
                self.cbor_embedded(i);
                return Ok(end);
            }
            Head::Bytes(None) | Head::Text(None) => self.cbor_chunks(i, end),
            Head::Array(Some(n)) => self.cbor_children(i, Some(n), end),
            // twice a count past what the input could hold is still past it
            Head::Map(Some(n)) => self.cbor_children(i, Some(n.saturating_mul(2)), end),
            Head::Array(None) | Head::Map(None) => self.cbor_children(i, None, end),
            Head::Tag(_) => self.cbor_children(i, Some(1), end),
        };
        match read {
            Ok(to) => {
                let item = &mut self.items[i];
                item.len = to - content - usize::from(item.trailer);
            }
            Err(_) => self.stopped(i),
        }
        read
    }

    /// The string at item `i`, `n` bytes long.
    fn cbor_string(&mut self, i: usize, n: u64, end: usize) -> Result<usize, Error> {
        let Item { start, what, .. } = self.items[i];
        let content = self.items[i].content().start;
        let left = end - content;
        let len = usize::try_from(n).map_or(left, |n| n.min(left));
        self.items[i].len = len;
        if n > left as u64 {
            let why = Why::Past(n - left as u64);
            return Err(Error { at: start, why });
        }
        let end = content + len;
        let text = matches!(what, What::Cbor(Head::Text(_)));
        if text && self.strict && std::str::from_utf8(&self.input[content..end]).is_err() {
            return Err(Error {
                at: start,
                why: Why::Invalid,
            });
        }
        Ok(end)
    }

    /// What the string at item `i` holds, if it's one of bytes that are an item.
    fn cbor_embedded(&mut self, i: usize) {
        let Item { what, depth, .. } = self.items[i];
        if !matches!(what, What::Cbor(Head::Bytes(_))) {
            return;
        }
        let tag = match i.checked_sub(1).map(|before| &self.items[before]) {
            Some(of) if of.depth < depth => match of.what {
                What::Cbor(Head::Tag(tag)) => Some(tag),
                _ => None,
            },
            _ => None,
        };
        let content = self.items[i].content();
        match self.input[content.clone()] {
            [_, ..] if tag == Some(ENCODED) => self.embedded(i, content, 1, Reader::cbor),
            _ if tag.is_some_and(is_value) => {}
            // {1: -7}, COSE's protected header, is as short as a container worth showing is; a tag or an array of
            // one is as often a digest
            [0x81..=0xdb, _, _, ..] => self.embedded(i, content, 3, Reader::cbor),
            // a certificate (COSE's x5chain)
            [0x30, 0x81..=0x84, ..] => self.embedded(i, content, 1, Reader::asn1),
            _ => {}
        }
    }

    /// The parts of a string of an indefinite length, each a string of its kind and a definite one. A part isn't
    /// tried as an item: it's a piece of one, if it's of any.
    fn cbor_chunks(&mut self, of: usize, end: usize) -> Result<usize, Error> {
        let Item { what, depth, .. } = self.items[of];
        let mut at = self.items[of].content().start;
        loop {
            if self.at_break(of, at, end)? {
                return Ok(at + 1);
            }
            let (part, header) = head(&self.input[..end], at)?;
            let ((What::Cbor(Head::Bytes(_)), Head::Bytes(Some(n)))
            | (What::Cbor(Head::Text(_)), Head::Text(Some(n)))) = (what, part)
            else {
                return Err(Error {
                    at,
                    why: Why::Invalid,
                });
            };
            self.items[of].children = self.items[of].children.saturating_add(1);
            check_depth(at, depth + 1)?;
            let i = self.items.len();
            self.push(at, (1, header), 0, depth + 1, What::Cbor(part));
            at = self.cbor_string(i, n, end)?;
        }
    }

    /// The `n` items of the container at `of`, or those up to its end mark.
    fn cbor_children(&mut self, of: usize, n: Option<u64>, end: usize) -> Result<usize, Error> {
        let mut at = self.items[of].content().start;
        let mut read = 0;
        while n.is_none_or(|n| read < n) {
            if n.is_none() && self.at_break(of, at, end)? {
                // a key without its value
                if matches!(self.items[of].what, What::Cbor(Head::Map(_))) && read % 2 == 1 {
                    return Err(Error {
                        at,
                        why: Why::Stray,
                    });
                }
                return Ok(at + 1);
            }
            at = self.cbor_child(of, at, end)?;
            read += 1;
        }
        Ok(at)
    }

    fn cbor_child(&mut self, of: usize, at: usize, end: usize) -> Result<usize, Error> {
        let Item { start, depth, .. } = self.items[of];
        if at == end {
            return Err(Error {
                at: start,
                why: Why::Cut,
            });
        }
        self.items[of].children = self.items[of].children.saturating_add(1);
        self.cbor(at, end, depth + 1)
    }

    /// Whether the mark that ends the item at `of` is at `at`.
    fn at_break(&mut self, of: usize, at: usize, end: usize) -> Result<bool, Error> {
        match self.input[..end].get(at) {
            Some(&BREAK) => {
                self.items[of].trailer = 1;
                Ok(true)
            }
            Some(_) => Ok(false),
            None => Err(Error {
                at: self.items[of].start,
                why: Why::Cut,
            }),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn heads(input: &[u8]) -> Vec<(u16, Head)> {
        let tree = read(input);
        assert_eq!(tree.error, None, "{input:02x?}");
        tree.items
            .iter()
            .map(|i| match i.what {
                What::Cbor(head) => (i.depth, head),
                What::Asn1(_) => panic!("{i:?}"),
            })
            .collect()
    }

    /// RFC 8949, appendix A.
    #[test]
    fn the_rfcs_examples() {
        use Head::*;
        let one = |input: &[u8]| match heads(input)[..] {
            [(0, head)] => head,
            ref more => panic!("{more:?}"),
        };
        assert_eq!(one(&[0x17]), Uint(23));
        assert_eq!(one(&[0x19, 0x03, 0xe8]), Uint(1000));
        assert_eq!(
            one(&[0x1b, 255, 255, 255, 255, 255, 255, 255, 255]),
            Uint(u64::MAX)
        );
        assert_eq!(one(&[0x38, 0x63]), Nint(99));
        assert_eq!(one(&[0xf4]), Simple(20));
        assert_eq!(one(&[0xf8, 0xff]), Simple(255));
        assert_eq!(one(&[0x60]), Text(Some(0)));
        let floats: [(&[u8], f64); 9] = [
            (&[0xf9, 0x80, 0x00], -0.0),
            (&[0xf9, 0x3c, 0x00], 1.0),
            (&[0xf9, 0x3e, 0x00], 1.5),
            (&[0xf9, 0x7b, 0xff], 65504.0),
            (&[0xf9, 0x00, 0x01], 5.960464477539063e-8),
            (&[0xf9, 0x04, 0x00], 0.00006103515625),
            (&[0xf9, 0xfc, 0x00], f64::NEG_INFINITY),
            (&[0xfa, 0x47, 0xc3, 0x50, 0x00], 100000.0),
            (&[0xfb, 0x3f, 0xf1, 0x99, 0x99, 0x99, 0x99, 0x99, 0x9a], 1.1),
        ];
        for (bytes, value) in floats {
            assert_eq!(one(bytes), Float(value));
        }
        assert!(matches!(one(&[0xf9, 0x7e, 0x00]), Float(f) if f.is_nan()));
        // {"a": 1, "b": [2, 3]}
        assert_eq!(
            heads(&[0xa2, 0x61, 0x61, 0x01, 0x61, 0x62, 0x82, 0x02, 0x03]),
            [
                (0, Map(Some(2))),
                (1, Text(Some(1))),
                (1, Uint(1)),
                (1, Text(Some(1))),
                (1, Array(Some(2))),
                (2, Uint(2)),
                (2, Uint(3))
            ]
        );
        // (_ h'0102', h'030405'), [_ 1, [2, 3]]
        assert_eq!(
            heads(&[0x5f, 0x42, 1, 2, 0x43, 3, 4, 5, 0xff]),
            [(0, Bytes(None)), (1, Bytes(Some(2))), (1, Bytes(Some(3)))]
        );
        let tree = read(&[0x9f, 1, 0x82, 2, 3, 0xff]);
        assert_eq!((tree.items[0].len, tree.items[0].trailer), (4, 1));
        assert_eq!((tree.items[0].end(), tree.items[0].children), (6, 2));
    }

    #[test]
    fn byte_strings_that_hold_items() {
        use Head::*;
        // 24(h'01'), h'a10126', and h'0102' as it is
        assert_eq!(
            heads(&[0xd8, 0x18, 0x41, 0x01]),
            [(0, Tag(24)), (1, Bytes(Some(1))), (2, Uint(1))]
        );
        assert_eq!(
            heads(&[0x43, 0xa1, 0x01, 0x26]),
            [
                (0, Bytes(Some(3))),
                (1, Map(Some(1))),
                (2, Uint(1)),
                (2, Nint(6))
            ]
        );
        assert_eq!(heads(&[0x42, 1, 2]), [(0, Bytes(Some(2)))]);
        // a certificate's shape, a DER SEQUENCE of a string
        let mut der = vec![0x58, 0x83, 0x30, 0x81, 0x80, 0x04, 0x7e];
        der.resize(2 + 0x83, 0xff);
        let tree = read(&der);
        assert_eq!(tree.error, None);
        assert_eq!(tree.items.len(), 3);
        assert!(matches!(tree.items[1].what, What::Asn1(tag) if tag.constructed));
    }

    #[test]
    fn byte_strings_that_are_values() {
        // ACT-019: the bignum 8519938, IPv4's 131.1.2.3, a UUID's and an array's start, and a certificate's
        let items = |input: &[u8]| heads(input).len();
        for tag in [&[0xc2][..], &[0xc3], &[0xd8, 37], &[0xd8, 52], &[0xd8, 64]] {
            for bytes in [&[0x43, 0x82, 1, 2][..], &[0x44, 0x83, 1, 2, 3]] {
                assert_eq!(items(&[tag, bytes].concat()), 2, "{tag:02x?}");
            }
        }
        // any other tag, and none, are of an item
        assert_eq!(items(&[0xd5, 0x43, 0x82, 1, 2]), 5);
        assert_eq!(items(&[0x43, 0x82, 1, 2]), 4);
        // the item after one that is under a tag
        assert_eq!(items(&[0x82, 0xc2, 0x41, 1, 0x43, 0x82, 1, 2]), 7);
        // an array or a tag of one item, but for tag 24's
        assert_eq!(items(&[0x43, 0x81, 0x18, 0x2a]), 1);
        assert_eq!(items(&[0x43, 0xc1, 0x18, 0x2a]), 1);
        assert_eq!(items(&[0xd8, 24, 0x43, 0x81, 0x18, 0x2a]), 4);
        // a part of a string isn't tried
        assert_eq!(
            items(&[0x5f, 0x43, 0x82, 1, 2, 0x43, 0xa1, 1, 0x26, 0xff]),
            3
        );
    }

    #[test]
    fn what_is_no_item() {
        let why = |input: &[u8]| read(input).error.map(|e| (e.at, e.why));
        assert_eq!(why(&[0x1c]), Some((0, Why::Invalid)));
        assert_eq!(why(&[0xf8, 0x18]), Some((0, Why::Invalid)));
        assert_eq!(why(&[0xff]), Some((0, Why::Stray)));
        assert_eq!(why(&[0x82, 1]), Some((0, Why::Cut)));
        assert_eq!(why(&[0x44, 1]), Some((0, Why::Past(3))));
        assert_eq!(why(&[0xbf, 1, 0xff]), Some((2, Why::Stray)));
        // a string's part of another kind
        assert_eq!(why(&[0x5f, 0x61, 0x61, 0xff]), Some((1, Why::Invalid)));
        // as many items as 64 bits count
        let many = [0x9b, 255, 255, 255, 255, 255, 255, 255, 255, 1];
        assert_eq!(why(&many), Some((0, Why::Cut)));
        assert!(!is_one(&[0x61, 0xff]) && is_one(&[0x61, 0x61]));
    }

    /// ACT-025: what a cut start lacks.
    #[test]
    fn a_start_of_an_item() {
        // two strings of three: the last, and nothing said of its length
        assert_eq!(lacks(&[0x83, 0x61, 0x61, 0x61, 0x61]), Some(1));
        // a string's end, and the item after it
        assert_eq!(lacks(&[0x82, 0x65, 0x61]), Some(5));
        assert_eq!(lacks(&[0x82, 0x19, 1]), Some(2));
        // inside a character, or with one that is none
        assert_eq!(lacks(&[0x62, 0xc3]), Some(1));
        assert_eq!(lacks(&[0x62, 0xc3, 0x28]), None);
        assert_eq!(lacks(&[0x63, 0xff]), None);
        // an end mark to come, and one inside a pair
        assert_eq!(lacks(&[0x9f, 1]), Some(1));
        assert_eq!(lacks(&[0x81, 0xbf, 1, 2]), Some(1));
        assert_eq!(lacks(&[0xbf, 1, 0xff]), None);
        assert_eq!((lacks(&[0x5f, 0x41]), lacks(&[0x5f, 1])), (Some(2), None));
        // as many items as 64 bits count, and twice as many
        let many = [0xbb, 255, 255, 255, 255, 255, 255, 255, 255, 1];
        assert_eq!(lacks(&many), Some(u64::MAX - 1));
        // all of one, one that goes on, and none
        assert_eq!((lacks(&[0x80]), lacks(&[0x80, 1])), (Some(0), None));
        assert_eq!((lacks(&[]), lacks(&[0xff])), (Some(1), None));
        // as deep as items are read
        let deep = |n: usize| [vec![0x81; n], vec![1]].concat();
        assert_eq!((lacks(&deep(63)), lacks(&deep(64))), (Some(0), None));
    }

    /// `lacks` against the reader that keeps the items, on inputs of tags, lengths and end marks.
    #[test]
    fn a_start_is_told_as_the_items_are_read() {
        let mut seed = 0x9e37_79b9_7f4a_7c15_u64;
        let mut next = || {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            seed
        };
        const LIKELY: [u8; 16] = [
            0x81, 0x82, 0xa1, 0x9f, 0xbf, 0x5f, 0x7f, 0xff, 0x41, 0x61, 0x62, 0xc3, 0xa9, 0x01,
            0x19, 0xd8,
        ];
        let mut whole = 0;
        for _ in 0..200_000 {
            let len = (next() % 16) as usize;
            let input: Vec<u8> = (0..len)
                .map(|_| match next() {
                    r if r % 8 == 0 => (r >> 8) as u8,
                    r => LIKELY[(r >> 8) as usize % LIKELY.len()],
                })
                .collect();
            let read = Reader::new(&input, true).reads_one(Reader::cbor);
            assert_eq!(is_one(&input), read, "{input:02x?}");
            if !read {
                continue;
            }
            whole += 1;
            for end in 0..len {
                let left = (len - end) as u64;
                let lacks = lacks(&input[..end]);
                assert!(
                    lacks.is_some_and(|n| (1..=left).contains(&n)),
                    "{lacks:?}, {end} of {input:02x?}"
                );
            }
        }
        assert!(whole > 1000, "{whole}");
    }
}
