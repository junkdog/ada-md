//! ASN.1's DER and BER: tags, lengths, and the values of the universal types.

use crate::{Error, Item, Reader, Tree, What, Why, check_depth};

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
    pub const EXTERNAL: u32 = 8;
    pub const REAL: u32 = 9;
    pub const ENUMERATED: u32 = 10;
    pub const EMBEDDED_PDV: u32 = 11;
    pub const UTF8_STRING: u32 = 12;
    pub const RELATIVE_OID: u32 = 13;
    pub const TIME: u32 = 14;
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
    pub const CHARACTER_STRING: u32 = 29;
    pub const BMP_STRING: u32 = 30;
    pub const DATE: u32 = 31;
    pub const TIME_OF_DAY: u32 = 32;
    pub const DATE_TIME: u32 = 33;
    pub const DURATION: u32 = 34;
    pub const OID_IRI: u32 = 35;
    pub const RELATIVE_OID_IRI: u32 = 36;
}
use universal::*;

impl Tag {
    /// The number of a universal type, else `None`.
    pub fn universal(self) -> Option<u32> {
        (self.class == Class::Universal).then_some(self.number)
    }

    /// A universal type's name in ASN.1.
    pub fn name(self) -> Option<&'static str> {
        const NAMES: [&str; 37] = [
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
            "DATE",
            "TIME-OF-DAY",
            "DATE-TIME",
            "DURATION",
            "OID-IRI",
            "RELATIVE-OID-IRI",
        ];
        let name = NAMES.get(self.universal()? as usize)?;
        (!name.is_empty()).then_some(name)
    }
}

/// The items of `input`, one after another to its end.
pub(crate) fn read(input: &[u8]) -> Tree {
    Reader::new(input, false).all(Reader::asn1)
}

/// Whether `input` is one item whose values are what their tags say.
pub(crate) fn is_one(input: &[u8]) -> bool {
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
        // BER may write it in more bytes than it needs, zeros first (X.690 §8.1.3.5)
        0x81..=0xfe => {
            let mut n = 0_u64;
            for _ in 0..length & 0x7f {
                let b = byte()?;
                if n > u64::MAX >> 8 {
                    return Err(error(Why::Invalid));
                }
                n = n << 8 | u64::from(b);
            }
            Some(n)
        }
        _ => return Err(error(Why::Invalid)),
    };
    // at most 1 + 5 bytes of tag, and 1 + 126 of length
    let len = (next - at) as u8;
    let of_length = match length {
        0x81..=0xfe => 1 + (length & 0x7f),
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
        if self.strict && tag.constructed && !holds_items(tag) && !in_parts(tag) {
            return Err(Error {
                at,
                why: Why::Invalid,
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
            return Ok(end);
        }
        let bytes = &input[content..end];
        if self.strict && !plausible(tag, bytes) {
            return Err(Error {
                at,
                why: Why::Invalid,
            });
        }
        match (tag.universal(), bytes) {
            // types that hardly anything has alone in a string, and other bytes read as
            (Some(OCTET_STRING), [first, _, ..]) if RARE.contains(&(*first).into()) => {}
            // a universal type's item, whose value must be one of that type
            (Some(OCTET_STRING), [0..=0x1f | 0x30 | 0x31, _, ..]) => {
                self.embedded(i, content..end, 1, Reader::asn1);
            }
            // `[APPLICATION n]` or `[n]` around others, as Kerberos' and GSS-API's messages are, or a string in
            // parts: such a tag says little of what it holds, so there must be some of it
            (Some(OCTET_STRING), [0x20..=0x3f | 0x60..=0x7f | 0xa0..=0xbf, _, ..]) => {
                self.embedded(i, content..end, 3, Reader::asn1);
            }
            // a key's; an elliptic curve's point, `04` and its coordinates, would read as an item now and then
            (Some(BIT_STRING), [0, 0x30, ..]) => {
                self.embedded(i, content + 1..end, 1, Reader::asn1);
            }
            _ => {}
        }
        Ok(end)
    }

    fn asn1_children(&mut self, of: usize, mut at: usize, end: usize) -> Result<(), Error> {
        while at < end {
            at = self.asn1_child(of, at, end)?;
        }
        Ok(())
    }

    /// The item at `at` of the container at `of`.
    fn asn1_child(&mut self, of: usize, at: usize, end: usize) -> Result<usize, Error> {
        let Item { what, depth, .. } = self.items[of];
        let child = self.items.len();
        // counted before it's read: a broken one shows too
        self.items[of].children += 1;
        let next = self.asn1(at, end, depth + 1)?;
        match (what, self.items[child].what) {
            (What::Asn1(tag), What::Asn1(part)) if self.strict && !may_hold(tag, part) => {
                Err(Error {
                    at,
                    why: Why::Invalid,
                })
            }
            _ => Ok(next),
        }
    }

    /// The items of the container at `of`, of an indefinite length: past its end mark.
    fn asn1_until_mark(&mut self, of: usize, mut at: usize, end: usize) -> Result<usize, Error> {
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
            at = self.asn1_child(of, at, end)?;
        }
    }
}

/// The types that are read inside an item in a string, but not as all of it.
const RARE: [u32; 7] = [
    OBJECT_DESCRIPTOR,
    REAL,
    TIME,
    VIDEOTEX_STRING,
    GRAPHIC_STRING,
    GENERAL_STRING,
    // and those after it, whose tags start with the same byte
    DATE,
];

/// Whether a constructed `tag` holds items of any type.
fn holds_items(tag: Tag) -> bool {
    let types = [SEQUENCE, SET, EXTERNAL, EMBEDDED_PDV, CHARACTER_STRING];
    tag.universal().is_none_or(|n| types.contains(&n))
}

/// Whether `tag` is a string's or a time's, which BER may write in parts, constructed (X.690 §8.6, §8.7 and
/// §8.23).
fn in_parts(tag: Tag) -> bool {
    tag.universal().is_some_and(|n| {
        matches!(
            n,
            BIT_STRING | OCTET_STRING | OBJECT_DESCRIPTOR | UTF8_STRING
        ) || (NUMERIC_STRING..=BMP_STRING).contains(&n) && n != CHARACTER_STRING
    })
}

/// Whether a constructed `tag` may hold an item of the tag `part`: a string in parts holds strings of its own
/// type or, but for a `BIT STRING`, `OCTET STRING`s.
fn may_hold(tag: Tag, part: Tag) -> bool {
    let of = part.universal();
    let octets = of == Some(OCTET_STRING) && tag.universal() != Some(BIT_STRING);
    !in_parts(tag) || octets || of == tag.universal()
}

/// Whether `bytes` may be the value of a primitive `tag`.
fn plausible(tag: Tag, bytes: &[u8]) -> bool {
    let Some(number) = tag.universal() else {
        return matches!(tag.class, Class::Context | Class::Application);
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
        TIME | DATE..=DURATION => !bytes.is_empty() && ascii(),
        OID_IRI | RELATIVE_OID_IRI => !bytes.is_empty() && std::str::from_utf8(bytes).is_ok(),
        // any alphabet, by escapes and shifts, or UTF-8, as Windows writes Kerberos' names
        OBJECT_DESCRIPTOR | VIDEOTEX_STRING | GRAPHIC_STRING | GENERAL_STRING => {
            let control = |b: u8| b.is_ascii_control();
            let used = |b| matches!(b, b'\t' | b'\r' | b'\n' | 0x0e | 0x0f | 0x1b);
            bytes.iter().all(|&b| !control(b) || used(b))
        }
        REAL => real(bytes),
        UTC_TIME => time(bytes, false).is_some(),
        GENERALIZED_TIME => is_general_time(bytes),
        BMP_STRING => bytes.len().is_multiple_of(2),
        UNIVERSAL_STRING => bytes.len().is_multiple_of(4),
        _ => false,
    }
}

/// What breaks BER's rules in an item of a universal type, `tag`, whose content is `bytes`: a form that the type
/// doesn't have, or a value that is none of its. Not all that may: any printable characters pass in a
/// `PrintableString`, as many certificates have a `*` or an `@` in one.
pub fn broken(tag: Tag, bytes: &[u8]) -> Option<&'static str> {
    // a type there is
    tag.name()?;
    if tag.constructed {
        return (!holds_items(tag) && !in_parts(tag)).then_some("constructed");
    }
    let is_value = match tag.number {
        SEQUENCE | SET | EXTERNAL | EMBEDDED_PDV | CHARACTER_STRING => {
            return Some("not constructed");
        }
        // control characters too
        IA5_STRING => bytes.is_ascii(),
        NUMERIC_STRING | PRINTABLE_STRING | VISIBLE_STRING => {
            bytes.iter().all(|b| matches!(b, b' '..=b'~'))
        }
        // any alphabet, by escapes
        OBJECT_DESCRIPTOR | VIDEOTEX_STRING | GRAPHIC_STRING | GENERAL_STRING => true,
        // arcs of any size
        OBJECT_IDENTIFIER | RELATIVE_OID => {
            let ends = |b: &u8| b & 0x80 == 0;
            let mut arcs = bytes.split_inclusive(ends);
            bytes.last().is_some_and(ends) && arcs.all(|arc| arc[0] != 0x80)
        }
        _ => plausible(tag, bytes),
    };
    (!is_value).then_some("no valid value")
}

/// Whether `bytes` may be a `REAL`'s value (X.690 §8.5).
fn real(bytes: &[u8]) -> bool {
    match *bytes {
        [] => true,
        // infinities, not a number and minus zero
        [0x40..=0x43] => true,
        // decimal, in one of three forms (ISO 6093): blanks, then a number as Rust reads one, its mark a
        // comma or a dot
        [1..=3, ref digits @ ..] => {
            let written = |b: &u8| b.is_ascii_digit() || b" +-.,Ee".contains(b);
            let number = std::str::from_utf8(digits).unwrap_or_default();
            let number = number.trim_start_matches(' ').replace(',', ".");
            digits.iter().all(written) && number.parse::<f64>().is_ok()
        }
        // binary, in base 2, 8 or 16: an exponent of a length the first byte or the second says, then a number
        [first @ 0x80..=0xff, ref rest @ ..] if first & 0x30 != 0x30 => {
            let exponent = match (first & 3, rest) {
                (3, [0, ..] | []) => return false,
                (3, &[n, ..]) => 1 + usize::from(n),
                (n, _) => 1 + usize::from(n),
            };
            rest.len() > exponent
        }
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
    let month = two(0, "12", "01")?;
    let last = match month {
        "02" if is_leap(year.parse().ok()?) => "29",
        "02" => "28",
        "04" | "06" | "09" | "11" => "30",
        _ => "31",
    };
    let (day, hour) = (two(1, last, "01")?, two(2, "23", "00")?);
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
    let zone = match zone {
        "Z" => "Z".to_owned(),
        // local time
        "" if general => String::new(),
        _ => {
            let (sign, offset) = zone.split_at_checked(1)?;
            let digits = offset.len() == 4 && offset.bytes().all(|b| b.is_ascii_digit());
            let (hours, minutes) = offset.split_at_checked(2).filter(|_| digits)?;
            let is_offset = matches!(sign, "+" | "-") && hours <= "23" && minutes <= "59";
            is_offset.then(|| format!("{sign}{hours}:{minutes}"))?
        }
    };
    Some(format!("{year}-{month}-{day}T{hour}:{written}{zone}"))
}

fn is_leap(year: u32) -> bool {
    year.is_multiple_of(4) && !year.is_multiple_of(100) || year.is_multiple_of(400)
}

/// The most digits of a fraction that [`scaled`] reads.
const SCALED: usize = 30;

/// Whether `bytes` are a `GeneralizedTime`, one of a fraction with more digits than [`time`] scales too.
fn is_general_time(bytes: &[u8]) -> bool {
    let mark = bytes.iter().position(|b| b".,".contains(b));
    let from = mark.map_or(bytes.len(), |i| i + 1);
    let digits = bytes[from..].iter().take_while(|b| b.is_ascii_digit());
    let (digits, end) = bytes[from..].split_at(digits.count());
    let digits = &digits[..digits.len().min(SCALED)];
    time(&[&bytes[..from], digits, end].concat(), true).is_some()
}

/// The decimal `fraction` of `unit` seconds, an hour's or a minute's: `30:00` of `5` and an hour, `30` of a
/// minute, with what is left of a second after them. `None` for one of more digits than any clock's.
fn scaled(fraction: &str, unit: u128) -> Option<String> {
    let digits = fraction.len();
    if digits > SCALED {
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

    /// How many items an `OCTET STRING` of `content` is read as holding.
    fn held(content: &[u8]) -> usize {
        let string = [&[4, content.len() as u8][..], content].concat();
        let tree = read(&string);
        assert_eq!(tree.error, None, "{content:02x?}");
        tree.items.len() - 1
    }

    #[test]
    fn a_leaf_of_any_type_hides_nothing() {
        // ACT-019: a SEQUENCE of a leaf of each type
        let leaves: [(u8, &[u8]); 16] = [
            (7, b"text"),
            (9, b""),
            (9, b"\x40"),
            (9, b"\x031.5E0"),
            (9, &[0x80, 0xff, 3]),
            (9, &[0x83, 1, 0xff, 3]),
            (14, b"2026-12-22"),
            (0x15, b"text"),
            (0x19, b"\x1b(Btext"),
            (0x1b, b"EXAMPLE.COM"),
            (0x1b, "Å".as_bytes()),
            (0x41, &[1, 2]),
            (0x5f, &[]),
            (31, b"2026-12-22"),
            (34, b"P1DT2H"),
            (35, "/ISO/Registre/é".as_bytes()),
        ];
        for (tag, value) in leaves {
            // tags from 31 on are written in one byte more
            let tag: &[u8] = match tag {
                0x5f => &[0x5f, 31],
                31..=36 => &[0x1f, tag],
                _ => &[tag],
            };
            let leaf = [tag, &[value.len() as u8], value].concat();
            let sequence = [&[0x30, leaf.len() as u8][..], &leaf].concat();
            assert_eq!(held(&sequence), 2, "{sequence:02x?}");
            // alone, it's as often other bytes
            assert_eq!(held(&leaf), 0, "{leaf:02x?}");
        }
        for (tag, value) in [
            (9, &[0x40, 1][..]),
            (9, &[0xb0, 1, 1]),
            (9, &[0x80, 1]),
            (9, &[0x83, 0, 1]),
            (9, &[0x83]),
            (9, &[1]),
            (14, b""),
            (0x1b, &[1, 2]),
            (8, &[1]),
            (0xc1, &[1]),
        ] {
            let leaf = [&[tag, value.len() as u8][..], value].concat();
            let sequence = [&[0x30, leaf.len() as u8][..], &leaf].concat();
            assert_eq!(held(&sequence), 0, "{sequence:02x?}");
        }
        // SNMP's version, community and a GetRequest with a TimeTicks
        let snmp = [
            0x30, 23, 2, 1, 0, 4, 1, b'p', 0xa0, 15, 2, 1, 1, 0x30, 10, 0x30, 8, 6, 2, 0x2b, 6,
            0x43, 2, 1, 2,
        ];
        assert!(is_one(&snmp));
    }

    #[test]
    fn what_may_be_constructed() {
        // an EXTERNAL, and an INTEGER, of either form of length
        assert_eq!(held(&[0x30, 5, 0x28, 3, 2, 1, 5]), 3);
        assert_eq!(held(&[0x30, 5, 0x22, 3, 2, 1, 5]), 0);
        assert_eq!(held(&[0x30, 7, 0x22, 0x80, 2, 1, 5, 0, 0]), 0);
        // an OCTET STRING in parts, of either form; its parts are strings, and a BIT STRING's its own
        assert_eq!(held(&[0x30, 5, 0x24, 3, 4, 1, 5]), 3);
        assert_eq!(held(&[0x30, 7, 0x24, 0x80, 4, 1, 5, 0, 0]), 3);
        assert_eq!(held(&[0x30, 5, 0x2c, 3, 0x0c, 1, b'a']), 3);
        assert_eq!(held(&[0x30, 5, 0x24, 3, 2, 1, 5]), 0);
        assert_eq!(held(&[0x30, 7, 0x24, 0x80, 2, 1, 5, 0, 0]), 0);
        assert_eq!(held(&[0x30, 5, 0x23, 3, 3, 1, 0]), 3);
        assert_eq!(held(&[0x30, 5, 0x23, 3, 4, 1, 0]), 0);
        // the file's own items show, whatever they are
        assert_eq!(read(&[0x22, 3, 2, 1, 5]).items.len(), 2);
    }

    #[test]
    fn strings_that_start_with_another_class() {
        // [APPLICATION 0] { OBJECT IDENTIFIER, NULL }, as GSS-API's tokens are, and [1] { SEQUENCE { NULL } }
        assert_eq!(held(&[0x60, 6, 6, 2, 0x2b, 6, 5, 0]), 3);
        assert_eq!(held(&[0xa1, 4, 0x30, 2, 5, 0]), 3);
        // a string in parts, alone in a string
        assert_eq!(held(&[0x24, 6, 4, 1, 5, 4, 1, 6]), 3);
        assert_eq!(held(&[0x24, 0]), 0);
        // too little to say so, and a primitive one
        assert_eq!(held(&[0xa1, 2, 5, 0]), 0);
        assert_eq!(held(&[0x81, 2, 5, 0]), 0);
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
        // in more bytes than it takes, zeros first, and one that takes nine
        let long = |length: &[u8]| {
            let item = [&[4, 0x80 | length.len() as u8], length, b"ab"].concat();
            shape(&item)
        };
        let (items, error) = long(&[0, 0, 0, 0, 0, 0, 0, 0, 2]);
        assert_eq!((&*items[0], error), ("0:0+11+2 OCTET STRING", None));
        let most = [&[0; 125][..], &[2]].concat();
        assert_eq!(long(&most).0, ["0:0+128+2 OCTET STRING"]);
        assert_eq!(long(&[1; 9]).1.unwrap().why, Why::Invalid);
        assert_eq!(shape(&[4, 0xff, 0]).1.unwrap().why, Why::Invalid);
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

    /// ACT-028: what breaks the rules is told.
    #[test]
    fn what_breaks_the_rules() {
        let of = |item: &[u8]| {
            let tree = read(item);
            let What::Asn1(tag) = tree.items[0].what else {
                panic!("{item:02x?}");
            };
            broken(tag, &item[tree.items[0].content()])
        };
        // the last a CHARACTER STRING
        for item in [&[0x10, 3, 2, 1, 5][..], &[0x11, 0], &[0x1d, 0]] {
            assert_eq!(of(item), Some("not constructed"), "{item:02x?}");
        }
        assert_eq!(of(&[0x22, 3, 2, 1, 5]), Some("constructed"));
        for item in [
            &[1, 2, 0, 0][..],
            &[2, 0],
            &[2, 2, 0, 1],
            &[3, 0],
            &[3, 2, 8, 0],
            &[5, 1, 0],
            &[6, 1, 0x80],
            &[0x0c, 1, 0xff],
            &[0x12, 1, 0xff],
            &[0x16, 1, 0x80],
            &[0x1e, 1, 0],
            b"\x17\x0d260231120000Z",
            b"\x17\x11261221231200+0160",
            &[0x1f, 31, 0],
            // a REAL in decimal without a digit, with two signs or two marks
            b"\x09\x02\x01+",
            b"\x09\x04\x01+-1",
            b"\x09\x06\x021.2.3",
            // a time longer than any, and none
            &[&[0x18, 41][..], &[b'A'; 41]].concat(),
        ] {
            assert_eq!(of(item), Some("no valid value"), "{item:02x?}");
        }
        for item in [
            &[0x30, 0][..],
            &[0x24, 3, 4, 1, 5],
            &[2, 2, 0, 0x80],
            // `*.a` as names have it, a NUL in an IA5String, another class, and no type
            b"\x13\x03*.a",
            &[0x16, 1, 0],
            &[0x82, 0],
            &[0x0f, 1, 0],
            b"\x1f\x1f\x0a2026-12-22",
            // a REAL as each of the three forms has it (ISO 6093)
            b"\x09\x04\x01 42",
            b"\x09\x05\x02-1,5",
            b"\x09\x07\x0315.E-1",
            // a fraction of an hour of more digits than any clock's
            &[&[0x18, 52][..], b"2026122123.", &[b'9'; 40], b"Z"].concat(),
        ] {
            assert_eq!(of(item), None, "{item:02x?}");
        }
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
        // one too long to scale is a time all the same
        assert!(is_general_time(long(31).as_bytes()) && !is_general_time(&[b'9'; 41]));
        for bad in [
            "",
            "261321231200Z",
            "260229120000Z",
            "260431120000Z",
            "26122123120Z",
            "é",
            "261221231200",
            "20",
            "261221231200+0160",
            "261221231200-2400",
        ] {
            assert_eq!(utc(bad), None, "{bad:?}");
        }
        assert_eq!(utc("240229120000Z").unwrap(), "2024-02-29T12:00:00Z");
        assert_eq!(general("2000022912Z").unwrap(), "2000-02-29T12:00:00Z");
        for bad in [
            "",
            "202",
            "20261221231200.Z",
            "20261221231200Zé",
            "20260231120000Z",
            "2100022912Z",
        ] {
            assert_eq!(general(bad), None, "{bad:?}");
        }
    }
}
