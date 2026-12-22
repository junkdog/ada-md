//! ASN.1's DER and BER: tags, lengths, and the values of the universal types.

use crate::{Error, Reader, Tree, What, Why, check_depth};

/// An item's tag.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Tag {
    pub class: Class,
    pub number: u32,
    /// Whether its content is items.
    pub constructed: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Class {
    Universal,
    Application,
    Context,
    Private,
}

/// The universal types' numbers that are read as more than bytes.
pub mod universal {
    pub const BOOLEAN: u32 = 1;
    pub const INTEGER: u32 = 2;
    pub const BIT_STRING: u32 = 3;
    pub const OCTET_STRING: u32 = 4;
    pub const NULL: u32 = 5;
    pub const OBJECT_IDENTIFIER: u32 = 6;
    pub const OBJECT_DESCRIPTOR: u32 = 7;
    pub const ENUMERATED: u32 = 10;
    pub const UTF8_STRING: u32 = 12;
    pub const RELATIVE_OID: u32 = 13;
    pub const SEQUENCE: u32 = 16;
    pub const SET: u32 = 17;
    pub const NUMERIC_STRING: u32 = 18;
    pub const PRINTABLE_STRING: u32 = 19;
    pub const T61_STRING: u32 = 20;
    pub const VIDEOTEX_STRING: u32 = 21;
    pub const IA5_STRING: u32 = 22;
    pub const UTC_TIME: u32 = 23;
    pub const GENERALIZED_TIME: u32 = 24;
    pub const GRAPHIC_STRING: u32 = 25;
    pub const VISIBLE_STRING: u32 = 26;
    pub const GENERAL_STRING: u32 = 27;
    pub const UNIVERSAL_STRING: u32 = 28;
    pub const BMP_STRING: u32 = 30;
}
use universal::*;

impl Tag {
    /// The number of a universal type, else `None`.
    pub fn universal(self) -> Option<u32> {
        (self.class == Class::Universal).then_some(self.number)
    }

    /// A universal type's name in ASN.1.
    pub fn name(self) -> Option<&'static str> {
        const NAMES: [&str; 31] = [
            "",
            "BOOLEAN",
            "INTEGER",
            "BIT STRING",
            "OCTET STRING",
            "NULL",
            "OBJECT IDENTIFIER",
            "ObjectDescriptor",
            "EXTERNAL",
            "REAL",
            "ENUMERATED",
            "EMBEDDED PDV",
            "UTF8String",
            "RELATIVE-OID",
            "TIME",
            "",
            "SEQUENCE",
            "SET",
            "NumericString",
            "PrintableString",
            "T61String",
            "VideotexString",
            "IA5String",
            "UTCTime",
            "GeneralizedTime",
            "GraphicString",
            "VisibleString",
            "GeneralString",
            "UniversalString",
            "CHARACTER STRING",
            "BMPString",
        ];
        let name = NAMES.get(self.universal()? as usize)?;
        (!name.is_empty()).then_some(name)
    }
}

/// The items of `input`, one after another to its end.
pub fn read(input: &[u8]) -> Tree {
    Reader::new(input, false).all(Reader::asn1)
}

/// Whether `input` is one item whose values are what their tags say.
pub fn is_one(input: &[u8]) -> bool {
    Reader::new(input, true).reads_one(Reader::asn1)
}

/// Whether `input` starts with a `SEQUENCE` that was cut short, or that other bytes come after: three items
/// of it at least are whole, their values what their tags say.
pub(crate) fn starts(input: &[u8]) -> bool {
    const ENOUGH: usize = 3;
    if input.first() != Some(&0x30) {
        return false;
    }
    let mut reader = Reader::new(input, true);
    let (mut at, mut depth, mut whole) = (0, 0, 0);
    while at < input.len() && whole < ENOUGH {
        let before = reader.items.len();
        match reader.asn1(at, input.len(), depth) {
            // the first one: what comes after it is none of its items
            Ok(_) if depth == 0 => return reader.items.len() >= ENOUGH,
            Ok(end) => {
                whole += reader.items.len() - before;
                at = end;
            }
            // the input ends in this one: on with what it holds
            Err(Error {
                at: cut,
                why: Why::Past(_),
            }) if cut == at => {
                let item = &reader.items[before];
                if !matches!(item.what, What::Asn1(tag) if tag.constructed) {
                    return false;
                }
                (at, depth) = (item.content().start, depth + 1);
            }
            Err(_) => return false,
        }
    }
    whole >= ENOUGH
}

pub(crate) struct Header {
    tag: Tag,
    start: usize,
    /// The bytes of the tag, and of the tag and the length.
    tag_len: u8,
    len: u8,
    /// `None` for an indefinite length.
    content: Option<u64>,
}

impl Header {
    /// Past the item's last byte, if its length says.
    pub(crate) fn end(&self) -> Option<usize> {
        let content = usize::try_from(self.content?).ok()?;
        content.checked_add(self.start + usize::from(self.len))
    }
}

/// The tag and length at `at` of `input`.
pub(crate) fn header(input: &[u8], at: usize) -> Result<Header, Error> {
    let error = |why| Error { at, why };
    let mut next = at;
    let mut byte = || {
        let b = input.get(next).copied().ok_or(error(Why::Cut));
        next += 1;
        b
    };
    let first = byte()?;
    let mut number = u32::from(first & 0x1f);
    if number == 0x1f {
        number = 0;
        loop {
            let b = byte()?;
            // seven bits a byte, no leading zeros
            if number > u32::MAX >> 7 || (number == 0 && b == 0x80) {
                return Err(error(Why::Invalid));
            }
            number = number << 7 | u32::from(b & 0x7f);
            if b & 0x80 == 0 {
                break;
            }
        }
    }
    let tag = Tag {
        class: match first >> 6 {
            0 => Class::Universal,
            1 => Class::Application,
            2 => Class::Context,
            _ => Class::Private,
        },
        number,
        constructed: first & 0x20 != 0,
    };
    let length = byte()?;
    let content = match length {
        0..=0x7f => Some(u64::from(length)),
        0x80 if tag.constructed => None,
        0x81..=0x88 => {
            let mut n = 0;
            for _ in 0..length & 0x7f {
                n = n << 8 | u64::from(byte()?);
            }
            Some(n)
        }
        _ => return Err(error(Why::Invalid)),
    };
    // at most 1 + 5 bytes of tag, and 1 + 8 of length
    let len = (next - at) as u8;
    let of_length = match length {
        0x81..=0x88 => 1 + (length & 0x7f),
        _ => 1,
    };
    Ok(Header {
        tag,
        start: at,
        tag_len: len - of_length,
        len,
        content,
    })
}

impl Reader<'_> {
    pub(crate) fn asn1(&mut self, at: usize, end: usize, depth: u16) -> Result<usize, Error> {
        check_depth(at, depth)?;
        let input = self.input;
        let header = header(&input[..end], at)?;
        let tag = header.tag;
        if tag.universal() == Some(0) {
            return Err(Error {
                at,
                why: Why::Stray,
            });
        }
        let content = at + usize::from(header.len);
        let left = end - content;
        let past = header.content.and_then(|n| n.checked_sub(left as u64));
        let len = match header.content {
            Some(n) => usize::try_from(n).map_or(left, |n| n.min(left)),
            None => left,
        };
        let i = self.items.len();
        self.push(
            at,
            (header.tag_len, header.len),
            len,
            depth,
            What::Asn1(tag),
        );
        if let Some(n @ 1..) = past {
            // what there is of it
            if tag.constructed && !self.strict {
                let _ = self.asn1_children(i, content, end);
            }
            return Err(Error {
                at,
                why: Why::Past(n),
            });
        }
        if header.content.is_none() {
            return match self.asn1_until_mark(i, content, end) {
                Ok(end) => Ok(end),
                Err(e) => {
                    self.stopped(i);
                    Err(e)
                }
            };
        }
        let end = content + len;
        if tag.constructed {
            self.asn1_children(i, content, end)?;
            return match self.strict && !holds_items(tag) {
                true => Err(Error {
                    at,
                    why: Why::Invalid,
                }),
                false => Ok(end),
            };
        }
        let bytes = &input[content..end];
        if self.strict && !plausible(tag, bytes) {
            return Err(Error {
                at,
                why: Why::Invalid,
            });
        }
        match tag.universal() {
            Some(OCTET_STRING) if bytes.len() >= 2 && bytes[0] & 0xc0 == 0 => {
                self.embedded(i, content..end, Reader::asn1);
            }
            // a key's; an elliptic curve's point, `04` and its coordinates, would read as an item now and then
            Some(BIT_STRING) if bytes.starts_with(&[0, 0x30]) => {
                self.embedded(i, content + 1..end, Reader::asn1);
            }
            _ => {}
        }
        Ok(end)
    }

    fn asn1_children(&mut self, of: usize, mut at: usize, end: usize) -> Result<(), Error> {
        let depth = self.items[of].depth + 1;
        while at < end {
            // counted before it's read: a broken one shows too
            self.items[of].children += 1;
            at = self.asn1(at, end, depth)?;
        }
        Ok(())
    }

    /// The items of the container at `of`, of an indefinite length: past its end mark.
    fn asn1_until_mark(&mut self, of: usize, mut at: usize, end: usize) -> Result<usize, Error> {
        let depth = self.items[of].depth + 1;
        loop {
            if self.input[at..end].starts_with(&[0, 0]) {
                let item = &mut self.items[of];
                (item.len, item.trailer) = (at - item.content().start, 2);
                return Ok(at + 2);
            }
            if at == end {
                let at = self.items[of].start;
                return Err(Error { at, why: Why::Cut });
            }
            self.items[of].children += 1;
            at = self.asn1(at, end, depth)?;
        }
    }
}

/// Whether a tag may be constructed, but for a string in parts.
fn holds_items(tag: Tag) -> bool {
    tag.universal().is_none_or(|n| n == SEQUENCE || n == SET)
}

/// Whether `bytes` may be the value of a primitive `tag`.
fn plausible(tag: Tag, bytes: &[u8]) -> bool {
    let Some(number) = tag.universal() else {
        return tag.class == Class::Context;
    };
    let ascii = || {
        bytes
            .iter()
            .all(|&b| matches!(b, b' '..=b'~' | b'\t' | b'\r' | b'\n'))
    };
    match number {
        BOOLEAN => bytes.len() == 1,
        INTEGER | ENUMERATED => match *bytes {
            [] => false,
            [0, b, ..] => b & 0x80 != 0,
            [0xff, b, ..] => b & 0x80 == 0,
            _ => true,
        },
        BIT_STRING => match *bytes {
            [] => false,
            [unused] => unused == 0,
            [unused, ..] => unused < 8,
        },
        OCTET_STRING | T61_STRING => true,
        NULL => bytes.is_empty(),
        OBJECT_IDENTIFIER => oid(bytes).is_some(),
        RELATIVE_OID => relative_oid(bytes).is_some(),
        UTF8_STRING => std::str::from_utf8(bytes).is_ok(),
        NUMERIC_STRING | PRINTABLE_STRING | IA5_STRING | VISIBLE_STRING => ascii(),
        UTC_TIME => time(bytes, false).is_some(),
        GENERALIZED_TIME => time(bytes, true).is_some(),
        BMP_STRING => bytes.len().is_multiple_of(2),
        UNIVERSAL_STRING => bytes.len().is_multiple_of(4),
        _ => false,
    }
}

/// The arcs of an object identifier's value.
fn arcs(bytes: &[u8]) -> Option<Vec<u128>> {
    let (mut arcs, mut arc, mut open) = (Vec::new(), 0_u128, false);
    for &b in bytes {
        // no leading zeros, and no arc over 128 bits: a UUID's (2.25) is as long
        if (!open && b == 0x80) || arc > u128::MAX >> 7 {
            return None;
        }
        arc = arc << 7 | u128::from(b & 0x7f);
        open = b & 0x80 != 0;
        if !open {
            arcs.push(arc);
            arc = 0;
        }
    }
    (!open && !arcs.is_empty()).then_some(arcs)
}

fn dotted(arcs: impl IntoIterator<Item = u128>) -> String {
    let arcs: Vec<String> = arcs.into_iter().map(|a| a.to_string()).collect();
    arcs.join(".")
}

/// An `OBJECT IDENTIFIER`'s value, dotted: `2.5.4.3`.
pub fn oid(bytes: &[u8]) -> Option<String> {
    let arcs = arcs(bytes)?;
    // the first two arcs are one number: 40 times the first, which is 0 to 2, and the second
    let top = (arcs[0] / 40).min(2);
    let first = [top, arcs[0] - 40 * top];
    Some(dotted(first.into_iter().chain(arcs[1..].iter().copied())))
}

/// A `RELATIVE-OID`'s value, dotted.
pub fn relative_oid(bytes: &[u8]) -> Option<String> {
    arcs(bytes).map(dotted)
}

/// An `INTEGER`'s value, when it fits.
pub fn integer(bytes: &[u8]) -> Option<i64> {
    let first = *bytes.first()?;
    if bytes.len() > 8 {
        return None;
    }
    let sign = if first & 0x80 != 0 { -1 } else { 0 };
    Some(bytes.iter().fold(sign, |n, &b| n << 8 | i64::from(b)))
}

/// A `UTCTime`'s value or, `general`, a `GeneralizedTime`'s, as ISO 8601 writes it:
/// `2026-12-21T23:12:00Z`. A `UTCTime`'s two digits of a year are 1950 to 2049 (RFC 5280).
pub fn time(bytes: &[u8], general: bool) -> Option<String> {
    let text = std::str::from_utf8(bytes).ok()?;
    let digits = text.bytes().take_while(u8::is_ascii_digit).count();
    let (date, rest) = text.split_at(digits);
    let (year, date) = match general {
        true => (date.get(..4)?.to_owned(), &date[4..]),
        false => {
            let year = date.get(..2)?;
            let century = if year < "50" { "20" } else { "19" };
            (format!("{century}{year}"), &date[2..])
        }
    };
    let two = |i: usize, most: &str, least: &str| {
        let n = date.get(2 * i..2 * i + 2)?;
        (least <= n && n <= most).then_some(n)
    };
    let (month, day, hour) = (
        two(0, "12", "01")?,
        two(1, "31", "01")?,
        two(2, "23", "00")?,
    );
    // the seconds may be left out, and in a GeneralizedTime the minutes
    let (minute, second) = match date.len() {
        10 => (two(3, "59", "00")?, two(4, "60", "00")?),
        8 => (two(3, "59", "00")?, "00"),
        6 if general => ("00", "00"),
        _ => return None,
    };
    let (fraction, zone) = match rest.strip_prefix(['.', ',']) {
        Some(more) if general => {
            let digits = more.bytes().take_while(u8::is_ascii_digit).count();
            (digits > 0).then(|| more.split_at(digits))?
        }
        Some(_) => return None,
        None => ("", rest),
    };
    // of the last unit written (X.680 §46.2): of an hour in `2026122123.5`
    let written = match (fraction, date.len()) {
        ("", _) => format!("{minute}:{second}"),
        (_, 10) => format!("{minute}:{second}.{fraction}"),
        (_, 8) => format!("{minute}:{}", scaled(fraction, 60)?),
        _ => scaled(fraction, 3600)?,
    };
    let zone = match zone.as_bytes() {
        b"Z" => "Z".to_owned(),
        // local time
        b"" if general => String::new(),
        [sign @ (b'+' | b'-'), h1, h2, m1, m2]
            if [h1, h2, m1, m2].iter().all(|b| b.is_ascii_digit()) =>
        {
            let c = |b: &u8| char::from(*b);
            format!("{}{}{}:{}{}", c(sign), c(h1), c(h2), c(m1), c(m2))
        }
        _ => return None,
    };
    Some(format!("{year}-{month}-{day}T{hour}:{written}{zone}"))
}

/// The decimal `fraction` of `unit` seconds, an hour's or a minute's: `30:00` of `5` and an hour, `30` of a
/// minute, with what is left of a second after them. `None` for one of more digits than any clock's.
fn scaled(fraction: &str, unit: u128) -> Option<String> {
    let digits = fraction.len();
    if digits > 30 {
        return None;
    }
    let one = 10_u128.pow(digits as u32);
    let parts = fraction.parse::<u128>().ok()? * unit;
    let (seconds, rest) = (parts / one, parts % one);
    let mut out = match unit {
        3600 => format!("{:02}:{:02}", seconds / 60, seconds % 60),
        _ => format!("{seconds:02}"),
    };
    if rest > 0 {
        let rest = format!("{rest:0digits$}");
        out.push('.');
        out.push_str(rest.trim_end_matches('0'));
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Each item as `depth:start+header+len name`.
    fn shape(input: &[u8]) -> (Vec<String>, Option<Error>) {
        let tree = read(input);
        let items = tree.items.iter().map(|i| {
            let What::Asn1(tag) = i.what else {
                panic!("{i:?}");
            };
            let name = match tag.name() {
                Some(name) => name.to_owned(),
                None => format!("[{}]", tag.number),
            };
            format!("{}:{}+{}+{} {name}", i.depth, i.start, i.header, i.len)
        });
        (items.collect(), tree.error)
    }

    #[test]
    fn a_sequence_and_what_it_holds() {
        let der = [0x30, 10, 2, 1, 5, 0xa0, 3, 1, 1, 0xff, 5, 0];
        let (items, error) = shape(&der);
        assert_eq!(error, None);
        assert_eq!(
            items,
            [
                "0:0+2+10 SEQUENCE",
                "1:2+2+1 INTEGER",
                "1:5+2+3 [0]",
                "2:7+2+1 BOOLEAN",
                "1:10+2+0 NULL"
            ]
        );
        assert_eq!(read(&der).items[0].children, 3);
        assert!(is_one(&der));
    }

    #[test]
    fn strings_that_hold_an_item() {
        // an OCTET STRING of an OCTET STRING, as a key identifier is; of one of other bytes; a BIT STRING of a key
        let (items, _) = shape(&[
            4, 4, 4, 2, 0xaa, 0xbb, 4, 3, 1, 2, 3, 3, 6, 0, 0x30, 3, 2, 1, 9,
        ]);
        assert_eq!(
            items,
            [
                "0:0+2+4 OCTET STRING",
                "1:2+2+2 OCTET STRING",
                "0:6+2+3 OCTET STRING",
                "0:11+2+6 BIT STRING",
                "1:14+2+3 SEQUENCE",
                "2:16+2+1 INTEGER"
            ]
        );
    }

    #[test]
    fn indefinite_lengths() {
        let (items, error) = shape(&[0x30, 0x80, 0x24, 0x80, 4, 1, 7, 0, 0, 0, 0, 5, 0]);
        assert_eq!(error, None);
        assert_eq!(
            items,
            [
                "0:0+2+7 SEQUENCE",
                "1:2+2+3 OCTET STRING",
                "2:4+2+1 OCTET STRING",
                "0:11+2+0 NULL"
            ]
        );
    }

    #[test]
    fn a_cut_input_gives_what_there_is() {
        let (items, error) = shape(&[0x30, 0x82, 1, 0, 2, 1, 5, 4, 9, 1]);
        assert_eq!(
            items,
            [
                "0:0+4+6 SEQUENCE",
                "1:4+2+1 INTEGER",
                "1:7+2+1 OCTET STRING"
            ]
        );
        let why = Why::Past(250);
        assert_eq!(error, Some(Error { at: 0, why }));
        assert_eq!(
            error.unwrap().to_string(),
            "the item at offset 0 is 250 bytes longer than there is"
        );
        // no end mark, and one that ends nothing
        assert_eq!(shape(&[0x30, 0x80, 5, 0]).1.unwrap().why, Why::Cut);
        assert_eq!(shape(&[0, 0]).1.unwrap().why, Why::Stray);
        // a length of all there is, and no more
        let huge = [4, 0x88, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff];
        assert!(matches!(shape(&huge).1.unwrap().why, Why::Past(_)));
    }

    #[test]
    fn too_deep_is_an_error() {
        let deep = [0x30, 0x80].repeat(1000);
        let (items, error) = shape(&deep);
        assert_eq!(items.len(), 64);
        assert_eq!(error.unwrap().why, Why::Deep);
    }

    #[test]
    fn object_identifiers() {
        assert_eq!(oid(&[0x55, 4, 3]).unwrap(), "2.5.4.3");
        let rsa = [0x2a, 0x86, 0x48, 0x86, 0xf7, 0x0d, 1, 1, 11];
        assert_eq!(oid(&rsa).unwrap(), "1.2.840.113549.1.1.11");
        assert_eq!(oid(&[0x88, 0x37]).unwrap(), "2.999");
        assert_eq!(oid(&[0x2b]).unwrap(), "1.3");
        for bad in [&[][..], &[0x80, 1], &[0x2a, 0x86]] {
            assert_eq!(oid(bad), None, "{bad:?}");
        }
        assert_eq!(relative_oid(&[3, 0x81, 0]).unwrap(), "3.128");
    }

    #[test]
    fn numbers_and_times() {
        assert_eq!(integer(&[0xff]), Some(-1));
        assert_eq!(integer(&[0, 0x80]), Some(128));
        assert_eq!(integer(&[0x80, 0, 0, 0, 0, 0, 0, 0]), Some(i64::MIN));
        assert_eq!(integer(&[1; 9]), None);
        let utc = |s: &str| time(s.as_bytes(), false);
        assert_eq!(utc("261221231200Z").unwrap(), "2026-12-21T23:12:00Z");
        assert_eq!(utc("9912312359Z").unwrap(), "1999-12-31T23:59:00Z");
        assert_eq!(
            utc("261221231200+0100").unwrap(),
            "2026-12-21T23:12:00+01:00"
        );
        let general = |s: &str| time(s.as_bytes(), true);
        assert_eq!(general("20261221231200Z").unwrap(), "2026-12-21T23:12:00Z");
        assert_eq!(general("2026122123").unwrap(), "2026-12-21T23:00:00");
        assert_eq!(
            general("20261221231200.5Z").unwrap(),
            "2026-12-21T23:12:00.5Z"
        );
        // a fraction of an hour, and of a minute
        for (text, time) in [
            ("2026122123.5Z", "23:30:00Z"),
            ("2026122123,25", "23:15:00"),
            ("2026122123.0Z", "23:00:00Z"),
            ("2026122123.0001+0100", "23:00:00.36+01:00"),
            ("2026122123.99999Z", "23:59:59.964Z"),
            ("202612212312.5Z", "23:12:30Z"),
            ("202612212312.001Z", "23:12:00.06Z"),
            ("20261221231200,50Z", "23:12:00.50Z"),
        ] {
            assert_eq!(general(text).unwrap(), format!("2026-12-21T{time}"));
        }
        let long = |digits: usize| format!("2026122123.{}Z", "9".repeat(digits));
        assert!(general(&long(30)).is_some() && general(&long(31)).is_none());
        for bad in [
            "",
            "261321231200Z",
            "26122123120Z",
            "é",
            "261221231200",
            "20",
        ] {
            assert_eq!(utc(bad), None, "{bad:?}");
        }
        for bad in ["", "202", "20261221231200.Z", "20261221231200Zé"] {
            assert_eq!(general(bad), None, "{bad:?}");
        }
    }
}
