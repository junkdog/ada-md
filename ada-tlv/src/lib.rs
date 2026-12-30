#![doc = include_str!("../README.md")]

// The crate's documentation is the README; these notes are for its maintainers.
//
// One [`Reader`] walks both formats, as each can hold the other's items: a certificate in a COSE header's
// byte string. A string is tried as an item once, and its items dropped when it isn't one, so nested
// strings that nearly are items take time in their length, not twice it a level (`fuzz_targets/view.rs`).

use std::fmt;
use std::ops::Range;

pub mod asn1;
pub mod base64;
pub mod cbor;
pub mod hex;
pub mod pem;
pub mod utf16;

/// How deep items are read: an item deeper than this is an error.
pub const MAX_DEPTH: u16 = 64;

/// `text` without the byte order mark it may start with, which Windows' editors write.
pub fn without_bom(text: &[u8]) -> &[u8] {
    text.strip_prefix("\u{feff}".as_bytes()).unwrap_or(text)
}

/// One item: a tag, a length and a value, and where they are in the input.
#[derive(Clone, Debug, PartialEq)]
pub struct Item {
    /// Its first byte.
    pub start: usize,
    /// The bytes of its tag: ASN.1's identifier octets, CBOR's initial byte.
    pub tag: u8,
    /// The bytes before its content, the tag's among them.
    pub header: u8,
    /// The bytes of its content, its children's among them: those there are, when the input is cut.
    pub len: usize,
    /// The bytes that end it after its content, of an indefinite length: ASN.1's two, CBOR's one.
    pub trailer: u8,
    pub depth: u16,
    /// How many items it holds, one level down: a CBOR map's keys and values each count.
    pub children: u32,
    pub what: What,
}

impl Item {
    pub fn content(&self) -> Range<usize> {
        let at = self.start + usize::from(self.header);
        at..at + self.len
    }

    /// Past its last byte.
    pub fn end(&self) -> usize {
        self.content().end + usize::from(self.trailer)
    }
}

/// What an item is.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum What {
    Asn1(asn1::Tag),
    Cbor(cbor::Head),
}

/// What was read of an input: its items in the order they are written, a container before what it
/// holds, and why reading stopped, if it did before the end.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Tree {
    pub items: Vec<Item>,
    pub error: Option<Error>,
}

/// Why an input can't be read on, and where.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Error {
    pub at: usize,
    pub why: Why,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Why {
    /// The input ends inside an item's tag or length, or before the items it says it holds.
    Cut,
    /// An item says it is this many bytes longer than what holds it.
    Past(u64),
    /// A tag or a length that is none.
    Invalid,
    /// An end mark with nothing to end.
    Stray,
    /// Deeper than [`MAX_DEPTH`].
    Deep,
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let at = self.at;
        match self.why {
            Why::Cut => write!(f, "ends inside the item at offset {at}"),
            Why::Past(1) => write!(f, "the item at offset {at} is 1 byte longer than there is"),
            Why::Past(n) => write!(
                f,
                "the item at offset {at} is {n} bytes longer than there is"
            ),
            Why::Invalid => write!(f, "no item at offset {at}"),
            Why::Stray => write!(f, "an end mark at offset {at} ends nothing"),
            Why::Deep => write!(f, "nested over {MAX_DEPTH} levels at offset {at}"),
        }
    }
}

impl std::error::Error for Error {}

/// The formats read.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Format {
    Asn1,
    Cbor,
}

impl Format {
    /// What `input`, all of it, surely is: CBOR that says so (tag 55799), an ASN.1 `SEQUENCE` as long as the
    /// input, or one CBOR array, map or tagged item. Told from other input by its first bytes nearly
    /// always, whatever its length.
    pub fn detect(input: &[u8]) -> Option<Format> {
        match *input {
            [0xd9, 0xd9, 0xf7, ..] => Some(Format::Cbor),
            // a length in more bytes than one is no text's: `0`, then a byte no character starts with
            [0x30, 0x81..=0x84, ..] => {
                let header = asn1::header(input, 0).ok()?;
                (header.end() == Some(input.len())).then_some(Format::Asn1)
            }
            [0x30, ..] => asn1::is_one(input).then_some(Format::Asn1),
            // an array's, a map's or a tag's
            [0x81..=0xdb, _, _, ..] => cbor::is_one(input).then_some(Format::Cbor),
            _ => None,
        }
    }

    /// The format files with the extension `ext` hold, when they aren't PEM.
    pub fn by_extension(ext: &str) -> Option<Format> {
        const ASN1: [&str; 14] = [
            "der", "cer", "crt", "crl", "csr", "p10", "p7b", "p7c", "p7m", "p7s", "p8", "p12",
            "pfx", "ber",
        ];
        const CBOR: [&str; 3] = ["cbor", "cose", "cwt"];
        let any = |of: &[&str]| of.iter().any(|e| ext.eq_ignore_ascii_case(e));
        match () {
            () if any(&ASN1) => Some(Format::Asn1),
            () if any(&CBOR) => Some(Format::Cbor),
            () => None,
        }
    }

    /// What a file surely holds, by its bytes, `input`: what [`Format::detect`] tells, but for text, unless its
    /// `extension` says the same. Prose reads as CBOR now and then: `È p` starts as a tag of an array does.
    pub fn sure(extension: Option<&str>, input: &[u8]) -> Option<Format> {
        let named = extension.and_then(Format::by_extension);
        Format::detect(input).filter(|&told| named == Some(told) || !is_text(input))
    }

    /// What a file holds, when it isn't text: what it [surely](Format::sure) does, or else what its `extension`
    /// says, or DER that was cut short or has other bytes after it.
    pub fn of_file(extension: Option<&str>, input: &[u8]) -> Option<Format> {
        Format::sure(extension, input).or_else(|| {
            let named = extension.and_then(Format::by_extension);
            let starts = || asn1::starts(input).then_some(Format::Asn1);
            named.or_else(starts).filter(|_| !is_text(input))
        })
    }

    /// What a file that starts with `start` holds, as [`Format::of_file`] would tell by all of it, as far as
    /// they say: `size` is the file's, when it is known. Unless `start` is all of it, CBOR and DER are what
    /// goes on at its end and may end with the file, and text may be cut inside a character.
    pub fn of_start(extension: Option<&str>, start: &[u8], size: Option<u64>) -> Option<Format> {
        if size == Some(start.len() as u64) {
            return Format::of_file(extension, start);
        }
        let named = extension.and_then(Format::by_extension);
        let told = match *start {
            [0xd9, 0xd9, 0xf7, ..] => Some(Format::Cbor),
            [0x30, 0x81..=0x84, ..] => {
                let end = asn1::header(start, 0).ok().and_then(|h| h.end());
                let whole = end.is_some_and(|end| size == Some(end as u64));
                whole.then_some(Format::Asn1)
            }
            _ => Format::may_be_cbor(start, size).then_some(Format::Cbor),
        };
        // read only for a start that would be something else: nearly every file's is text
        let is_text = || is_text(whole_chars(start));
        told.filter(|_| named == told || !is_text()).or_else(|| {
            let starts = || asn1::starts(start).then_some(Format::Asn1);
            named.or_else(starts).filter(|_| !is_text())
        })
    }

    /// Whether a file of `size` bytes, when that is known, that `start` is only the first bytes of may be the
    /// one array, map or tagged item that [`Format::detect`] tells.
    pub fn may_be_cbor(start: &[u8], size: Option<u64>) -> bool {
        /// What is taken for the most to come of a file of any size: four letters or blanks of a text, read
        /// as a string's length, say more.
        const LONGEST: u64 = 0x1fff_ffff;
        let left = size.map_or(LONGEST, |size| size.saturating_sub(start.len() as u64));
        matches!(start, [0x81..=0xdb, ..])
            && cbor::lacks(start).is_some_and(|lacks| (1..=left).contains(&lacks))
    }

    /// Whether `input` is one whole item, each value in it what its tag says.
    pub fn is_one(self, input: &[u8]) -> bool {
        match self {
            Format::Asn1 => asn1::is_one(input),
            Format::Cbor => cbor::is_one(input),
        }
    }

    /// The items of `input`, one after another to its end.
    pub fn read(self, input: &[u8]) -> Tree {
        match self {
            Format::Asn1 => asn1::read(input),
            Format::Cbor => cbor::read(input),
        }
    }
}

/// `start`, the first bytes of a text, without the character it was cut in; any other bytes as they are.
pub fn whole_chars(start: &[u8]) -> &[u8] {
    match std::str::from_utf8(start) {
        Err(e) if e.error_len().is_none() => &start[..e.valid_up_to()],
        _ => start,
    }
}

/// Whether `input` is UTF-8 without control characters but those that text has.
fn is_text(input: &[u8]) -> bool {
    let control = |c: char| c.is_control() && !matches!(c, '\n' | '\r' | '\t');
    std::str::from_utf8(input).is_ok_and(|text| !text.contains(control))
}

/// Reads one item of a format from an offset, up to an end, at a depth: past its last byte.
type One<'a> = fn(&mut Reader<'a>, usize, usize, u16) -> Result<usize, Error>;

struct Reader<'a> {
    input: &'a [u8],
    items: Vec<Item>,
    /// Reading what a string holds: an item must hold what its tag says, as other bytes may read as
    /// items by chance.
    strict: bool,
}

impl<'a> Reader<'a> {
    fn new(input: &'a [u8], strict: bool) -> Self {
        Reader {
            input,
            items: Vec::new(),
            strict,
        }
    }

    fn all(mut self, one: One<'a>) -> Tree {
        let (mut at, end) = (0, self.input.len());
        let mut error = None;
        while at < end {
            match one(&mut self, at, end, 0) {
                Ok(end) => at = end,
                Err(e) => {
                    error = Some(e);
                    break;
                }
            }
        }
        Tree {
            items: self.items,
            error,
        }
    }

    /// Whether the input is one item.
    fn reads_one(mut self, one: One<'a>) -> bool {
        let end = self.input.len();
        one(&mut self, 0, end, 0) == Ok(end)
    }

    /// Read `content`, a string's at item `of`, as the one item it holds, if it does and that is of `least` items
    /// or more, itself among them: fewer are as often other bytes, where a format's first bytes say little.
    fn embedded(&mut self, of: usize, content: Range<usize>, least: usize, one: One<'a>) {
        let (before, strict) = (self.items.len(), self.strict);
        self.strict = true;
        let read = one(self, content.start, content.end, self.items[of].depth + 1);
        self.strict = strict;
        match read == Ok(content.end) && self.items.len() - before >= least {
            true => self.items[of].children = 1,
            false => self.items.truncate(before),
        }
    }

    /// Add an item whose content, of `len` bytes, is all that `end` leaves of it.
    fn push(&mut self, start: usize, (tag, header): (u8, u8), len: usize, depth: u16, what: What) {
        self.items.push(Item {
            start,
            tag,
            header,
            len,
            trailer: 0,
            depth,
            children: 0,
            what,
        });
    }

    /// The length of the container at `i` that reading stopped in: what was read of it.
    fn stopped(&mut self, i: usize) {
        // to the end of the last item it holds, which may end later than what that holds
        let inside = self.items[i].depth + 1;
        let last = self.items[i + 1..]
            .iter()
            .rfind(|item| item.depth == inside);
        let read = last.map_or(0, Item::end);
        let item = &mut self.items[i];
        // no end mark either: a map's may come before its last value
        (item.len, item.trailer) = (read.saturating_sub(item.content().start), 0);
    }
}

/// Depth `depth`, unless it's too deep.
fn check_depth(at: usize, depth: u16) -> Result<(), Error> {
    match depth < MAX_DEPTH {
        true => Ok(()),
        false => Err(Error { at, why: Why::Deep }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_are_told_by_their_first_bytes() {
        let detect = Format::detect;
        assert_eq!(detect(&[0xd9, 0xd9, 0xf7, 0x01]), Some(Format::Cbor));
        assert_eq!(detect(&[0x30, 3, 2, 1, 5]), Some(Format::Asn1));
        // as long as the input, or not one
        assert_eq!(detect(&[0x30, 3, 2, 1, 5, 0]), None);
        // the inside may be broken: it's shown as far as it goes
        let mut long = vec![0x30, 0x81, 0x80];
        long.resize(3 + 0x80, 0xff);
        assert_eq!(detect(&long), Some(Format::Asn1));
        // {1: -7}, [1, 2]
        assert_eq!(detect(&[0xa1, 0x01, 0x26]), Some(Format::Cbor));
        assert_eq!(detect(&[0x82, 0x01, 0x02]), Some(Format::Cbor));
        for text in [
            "0\n0123456789",
            "0",
            "",
            "# a note\n",
            "é, è",
            "«ab»",
            "Привет, мир\n",
        ] {
            assert_eq!(detect(text.as_bytes()), None, "{text:?}");
        }
        assert_eq!(Format::by_extension("CER"), Some(Format::Asn1));
        assert_eq!(Format::by_extension("cbor"), Some(Format::Cbor));
        assert_eq!(Format::by_extension("pem"), None);
        // one scalar, or a cut file, is only told by its name; text isn't
        assert_eq!(Format::of_file(None, &[0x18, 0x2a]), None);
        assert_eq!(
            Format::of_file(Some("cbor"), &[0x18, 0x2a]),
            Some(Format::Cbor)
        );
        assert_eq!(Format::of_file(Some("cer"), b"plain\r\n\twords"), None);
    }

    #[test]
    fn prose_is_no_item() {
        let phrase = "È possibile richiedere un pagamento per il trasferimento fisico di una\n";
        for text in [phrase, "Á\n"] {
            let input = text.as_bytes();
            // as bytes that were decoded, and in a file that says so, it's CBOR
            assert_eq!(Format::detect(input), Some(Format::Cbor), "{text:?}");
            assert_eq!(Format::sure(Some("cbor"), input), Some(Format::Cbor));
            for extension in [None, Some("txt"), Some("cer")] {
                assert_eq!(Format::of_file(extension, input), None, "{text:?}");
            }
        }
        // a message's protected header, {1: -7}, has a control character
        let message = [0xd2, 0x84, 0x43, 0xa1, 1, 0x26, 0xa0, 0x40, 0x40];
        assert_eq!(Format::of_file(None, &message), Some(Format::Cbor));
    }

    #[test]
    fn der_that_is_cut_or_goes_on() {
        // SEQUENCE { INTEGER 5, SEQUENCE { NULL, BOOLEAN true }, INTEGER 7 }
        let der = [0x30, 13, 2, 1, 5, 0x30, 5, 5, 0, 1, 1, 0xff, 2, 1, 7];
        let told = |input: &[u8]| Format::of_file(None, input);
        assert_eq!(told(&[&der[..], b"\n"].concat()), Some(Format::Asn1));
        assert_eq!(told(&[&der[..], &[0xff; 99]].concat()), Some(Format::Asn1));
        // cut, once three items of it are whole: the last ones may be inside one that isn't
        for end in 0..der.len() {
            let told = told(&der[..end]);
            assert_eq!(told.is_some(), end >= 12, "{end}");
        }
        // an item longer than what holds it isn't cut; two items may be anything
        let mut bad = [&der[..], b"\n"].concat();
        bad[6] = 9;
        assert_eq!(told(&bad), None);
        assert_eq!(told(&[0x30, 3, 2, 1, 5, 0xff]), None);
        // its name goes first
        let other = Format::of_file(Some("cbor"), &der[..12]);
        assert_eq!(other, Some(Format::Cbor));
    }

    /// ACT-025: a file told by its first bytes alone.
    #[test]
    fn a_start_isnt_the_whole() {
        // ["aaaa", …], 20 of them: never a control character, and no NUL
        let mut cbor = vec![0x94];
        for _ in 0..20 {
            cbor.extend(b"\x64aaaa");
        }
        let size = Some(cbor.len() as u64);
        for end in 1..cbor.len() {
            let start = &cbor[..end];
            for size in [size, None] {
                assert_eq!(Format::of_start(None, start, size), Some(Format::Cbor));
            }
            // too short a file for what it says it holds
            assert_eq!(Format::of_start(None, start, Some(end as u64)), None);
        }
        // one that goes on after it
        assert!(!Format::may_be_cbor(&cbor, None));
        // an array of 11 whose first item is a string of 0x206f_6620 bytes, ` of `
        let latin = b"\x8bz of words";
        assert!(!Format::may_be_cbor(latin, None) && !Format::may_be_cbor(latin, Some(1 << 20)));
        // text cut inside a character, in a file named as a certificate; and what is none
        let text = &"words é".as_bytes()[..7];
        for name in [None, Some("crt"), Some("cbor")] {
            assert_eq!(Format::of_start(name, text, None), None);
        }
        assert_eq!(
            Format::of_start(Some("crt"), b"\xff\xfe", None),
            Some(Format::Asn1)
        );
        // DER as long as the file is, whatever it holds; else by its first items
        let der = [0x30, 0x82, 1, 0, 0xff];
        let told = |size| Format::of_start(None, &der, size);
        assert_eq!(
            (told(Some(260)), told(Some(261))),
            (Some(Format::Asn1), None)
        );
        assert_eq!(told(None), None);
        let der = [0x30, 60, 2, 1, 5, 2, 1, 6, 2, 1, 7, 4];
        assert_eq!(Format::of_start(None, &der, None), Some(Format::Asn1));
        // a start that is all of the file, which few items tell too
        for (all, told) in [
            (&[0x82, 1, 2][..], Some(Format::Cbor)),
            (&[0x30, 3, 2, 1, 5], Some(Format::Asn1)),
            (b"words", None),
        ] {
            let size = Some(all.len() as u64);
            assert_eq!(Format::of_file(None, all), told);
            assert_eq!(Format::of_start(None, all, size), told, "{all:02x?}");
        }
    }

    #[test]
    fn nothing_panics_and_items_nest_in_order() {
        const LIKELY: [u8; 20] = [
            0x30, 0x04, 0x02, 0x01, 0x80, 0x00, 0x81, 0x82, 0xa0, 0x06, 0x9f, 0xff, 0x5f, 0x41,
            0xbf, 0xd8, 0x18, 0x43, 0x1f, 0x03,
        ];
        let read = |input: &[u8]| {
            for format in [Format::Asn1, Format::Cbor] {
                check(input, &format.read(input));
            }
        };
        // every input of up to two bytes, and of three and four that are tags and lengths
        read(&[]);
        for a in 0..=0xff {
            read(&[a]);
            (0..=0xff).for_each(|b| read(&[a, b]));
        }
        for n in 0..LIKELY.len().pow(4) {
            let four = [0, 1, 2, 3].map(|i| LIKELY[n / LIKELY.len().pow(i) % LIKELY.len()]);
            read(&four[..3]);
            read(&four);
        }
        // a small xorshift: longer ones
        let mut seed = 0x9e37_79b9_7f4a_7c15_u64;
        let mut next = || {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            seed
        };
        for _ in 0..200_000 {
            let len = (next() % 40) as usize;
            let input: Vec<u8> = (0..len)
                .map(|_| match next() {
                    r if r % 4 == 0 => (r >> 8) as u8,
                    r => LIKELY[(r >> 8) as usize % LIKELY.len()],
                })
                .collect();
            read(&input);
        }
    }

    /// What holds for the tree of any input: an item is inside what holds it, after its header and the items
    /// before it there, and what holds items says how many.
    fn check(input: &[u8], tree: &Tree) {
        /// An item that others may be in.
        struct Open<'a> {
            item: &'a Item,
            /// Where the next one in it may start.
            next: usize,
            held: u32,
        }
        let counted = |open: &Open| {
            let says = open.item.children;
            // one that reading stopped at may be no item
            let is_broken = tree.error.is_some() && says == open.held + 1;
            assert!(
                says == open.held || is_broken,
                "{:?} holds {} of {input:02x?}, {tree:?}",
                open.item,
                open.held
            );
        };
        let (mut open, mut top) = (Vec::<Open>::new(), 0);
        for item in &tree.items {
            let depth = usize::from(item.depth);
            assert!(depth <= open.len(), "{item:?} of {input:02x?}");
            open.drain(depth..).for_each(|open| counted(&open));
            let (next, end) = match open.last_mut() {
                Some(parent) => {
                    parent.held += 1;
                    (&mut parent.next, parent.item.content().end)
                }
                None => (&mut top, input.len()),
            };
            assert!(
                *next <= item.start && item.end() <= end,
                "{item:?} in {next}..{end} of {input:02x?}, {tree:?}"
            );
            *next = item.end();
            open.push(Open {
                item,
                next: item.content().start,
                held: 0,
            });
        }
        open.iter().for_each(counted);
        if tree.error.is_none() {
            let top = tree.items.iter().filter(|i| i.depth == 0);
            let read: usize = top.map(|i| i.end() - i.start).sum();
            assert_eq!(read, input.len());
        }
    }
}
