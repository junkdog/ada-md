//! The names of ASN.1's object identifiers and of CBOR's tags.

use std::cmp::Ordering;

// OIDS and NAMES, the identifiers' DER values and their names, each in one piece in the values' order; STARTS,
// where an entry starts in both, one past the last too; LONGEST, the longest value's length; LINES, where
// every STRIDEth line of ENTERPRISES starts
include!(concat!(env!("OUT_DIR"), "/oids.rs"));

/// The organizations with IANA's private enterprise numbers, number `n`'s on line `n`; empty for one without a
/// name.
static ENTERPRISES: &str = include_str!("../assets/enterprises.txt");

/// 1.3.6.1.4.1, which the enterprise numbers are under.
const ENTERPRISE: &[u8] = &[0x2b, 6, 1, 4, 1];

/// The name of the object identifier with the DER value `oid`.
pub fn oid(oid: &[u8]) -> Option<&'static str> {
    named(oid).or_else(|| enterprise(oid))
}

/// The name of the nearest identifier above `oid` that has one: who gave it its number, or what for. None when
/// that says only how numbers are handed out.
pub fn above(oid: &[u8]) -> Option<&'static str> {
    // nothing longer has a name, and a file's identifier may be a megabyte long
    let mut rest = &oid[..oid.len().min(LONGEST + 1)];
    loop {
        // an arc ends at the first byte without the high bit
        let end = rest.split_last()?.1.iter().rposition(|b| b & 0x80 == 0)?;
        rest = &rest[..=end];
        if hands_out(rest) {
            return None;
        }
        if let Some(name) = self::oid(rest) {
            return Some(name);
        }
    }
}

/// Whether what is under `oid` has only its place in common: `iso`'s members, a country, `enterprise`.
fn hands_out(oid: &[u8]) -> bool {
    let arcs = oid.iter().filter(|b| **b & 0x80 == 0).count();
    match oid {
        // 1.3.6 to 1.3.6.1 and its parts (`mgmt`, `private`)
        [0x2b, 6, ..] => arcs <= 4 || oid == ENTERPRISE,
        // the countries of 1.2 and 2.16
        [0x2a | 0x60, ..] if arcs == 2 => true,
        // 2.16.840.1, organizations in the US
        [0x60, 0x86, 0x48, 1] => true,
        // the first two arcs are one number
        _ => arcs <= 1,
    }
}

/// The name one of the lists has for `oid`.
fn named(oid: &[u8]) -> Option<&'static str> {
    let value = |i: usize| &OIDS[STARTS[i].0 as usize..STARTS[i + 1].0 as usize];
    let (mut low, mut high) = (0, STARTS.len() - 1);
    while low < high {
        let mid = low.midpoint(high);
        match value(mid).cmp(oid) {
            Ordering::Less => low = mid + 1,
            Ordering::Greater => high = mid,
            Ordering::Equal => {
                return Some(&NAMES[STARTS[mid].1 as usize..STARTS[mid + 1].1 as usize]);
            }
        }
    }
    None
}

/// The organization whose private enterprise number `oid` is.
fn enterprise(oid: &[u8]) -> Option<&'static str> {
    let (last, more) = oid.strip_prefix(ENTERPRISE)?.split_last()?;
    if last & 0x80 != 0 || more.len() > 3 || more.iter().any(|b| b & 0x80 == 0) {
        return None;
    }
    let n = (more.iter().chain([last])).fold(0, |n, b| n << 7 | usize::from(b & 0x7f));
    let start = *LINES.get(n / STRIDE)?;
    let name = ENTERPRISES[start as usize..].lines().nth(n % STRIDE)?;
    (!name.is_empty()).then_some(name)
}

/// What a CBOR tag says of its item (IANA's registry).
pub fn tag(tag: u64) -> Option<&'static str> {
    Some(match tag {
        0 => "date and time",
        1 => "seconds since 1970",
        2 => "unsigned bignum",
        3 => "negative bignum",
        4 => "decimal fraction",
        5 => "bigfloat",
        16 => "COSE_Encrypt0",
        17 => "COSE_Mac0",
        18 => "COSE_Sign1",
        19 => "COSE_Countersignature",
        21 => "expected in base64url",
        22 => "expected in base64",
        23 => "expected in base16",
        24 => "encoded CBOR",
        25 => "reference to a string",
        28 => "shared value",
        29 => "reference to a shared value",
        30 => "rational number",
        32 => "URI",
        33 => "base64url",
        34 => "base64",
        35 => "regular expression",
        36 => "MIME message",
        37 => "UUID",
        38 => "text in a language",
        40 => "multi-dimensional array, by rows",
        41 => "homogeneous array",
        48 => "MAC address",
        52 => "IPv4 address",
        54 => "IPv6 address",
        61 => "CWT",
        63 => "encoded CBOR sequence",
        // RFC 8746's arrays of numbers in one byte string; 76 is reserved
        64 => "array of uint8",
        65 => "array of uint16, big-endian",
        66 => "array of uint32, big-endian",
        67 => "array of uint64, big-endian",
        68 => "array of uint8, clamped",
        69 => "array of uint16, little-endian",
        70 => "array of uint32, little-endian",
        71 => "array of uint64, little-endian",
        72 => "array of sint8",
        73 => "array of sint16, big-endian",
        74 => "array of sint32, big-endian",
        75 => "array of sint64, big-endian",
        77 => "array of sint16, little-endian",
        78 => "array of sint32, little-endian",
        79 => "array of sint64, little-endian",
        80 => "array of float16, big-endian",
        81 => "array of float32, big-endian",
        82 => "array of float64, big-endian",
        83 => "array of float128, big-endian",
        84 => "array of float16, little-endian",
        85 => "array of float32, little-endian",
        86 => "array of float64, little-endian",
        87 => "array of float128, little-endian",
        96 => "COSE_Encrypt",
        97 => "COSE_Mac",
        98 => "COSE_Sign",
        100 => "days since 1970",
        107 => "SUIT_Envelope",
        110 => "relative object identifier",
        111 => "object identifier",
        112 => "object identifier under 1.3.6.1.4.1",
        256 => "scope of references to strings",
        258 => "set",
        260 => "network address",
        261 => "network address and mask",
        1004 => "date",
        55799 => "self-described CBOR",
        55800 => "self-described CBOR sequence",
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The DER value of an identifier written with dots, its first arc 0 to 2.
    fn value(dotted: &str) -> Vec<u8> {
        let arcs: Vec<u64> = dotted.split('.').map(|a| a.parse().unwrap()).collect();
        let mut out = Vec::new();
        for arc in std::iter::once(arcs[0] * 40 + arcs[1]).chain(arcs[2..].iter().copied()) {
            let sevens = (64 - arc.leading_zeros()).div_ceil(7).max(1);
            for i in (0..sevens).rev() {
                out.push((arc >> (7 * i)) as u8 & 0x7f | if i > 0 { 0x80 } else { 0 });
            }
        }
        out
    }

    #[test]
    fn identifiers_have_names() {
        for (dotted, name) in [
            ("2.5.4.3", "commonName"),
            ("1.2.840.10045.4.3.2", "ecdsaWithSHA256"),
            // IANA's, in the US spelling
            ("0.9.2342.19200300.100.1.5", "favoriteDrink"),
            ("1.3.6.1.5.5.7.3.1", "serverAuth"),
            // OpenSSL's and OpenLDAP's
            ("1.2.156.10197.1.104.1", "sm4-ecb"),
            ("1.2.840.113556.1.4.221", "sAMAccountName"),
            // ones `dumpasn1.cfg` has wrong, and some beside them
            ("1.2.410.200004.1.4", "seedCBC"),
            ("1.2.410.200004.1.5", "seedCFB"),
            ("1.2.410.200004.1.6", "seedOFB"),
            ("1.2.840.113549.1.9.16.0.7", "id-mod-ets-eSigPolicy-88"),
            ("1.2.840.113549.1.9.16.0.8", "id-mod-ets-eSigPolicy-97"),
            ("1.3.6.1.5.5.7.5.2", "id-regInfo"),
            ("1.3.6.1.5.5.7.5.2.1", "utf8Pairs"),
            ("1.3.6.1.5.5.7.10.6", "id-aca-encAttrs"),
            ("1.3.6.1.5.5.7.10.7", "id-aca-wlanSSID"),
            ("1.3.6.1.5.5.7.9", "personalData"),
            ("1.3.6.1.5.5.7.11", "id-qcs"),
            ("2.5.4.28", "preferredDeliveryMethod"),
            // an enterprise number, its first and its last line of a stride
            ("1.3.6.1.4.1.311", "Microsoft"),
            ("1.3.6.1.4.1.63", "Apple Computer, Inc."),
            ("1.3.6.1.4.1.64", "Gandalf"),
        ] {
            assert_eq!(oid(&value(dotted)), Some(name), "{dotted}");
        }
        for dotted in [
            "2.5.4.3.99",
            "1.3.6.1.4.1.4294967295",
            "1.3.6.1.4.1.0",
            "2.999",
        ] {
            assert_eq!(oid(&value(dotted)), None, "{dotted}");
        }
        // each is the value ada-tlv reads back
        let mut last: &[u8] = &[];
        for pair in STARTS.windows(2) {
            let oid = &OIDS[pair[0].0 as usize..pair[1].0 as usize];
            let name = &NAMES[pair[0].1 as usize..pair[1].1 as usize];
            assert!(ada_tlv::asn1::oid(oid).is_some(), "{name}: {oid:?}");
            assert!(last < oid && !name.is_empty(), "{name}: {oid:?}");
            assert_eq!(super::oid(oid), Some(name));
            last = oid;
        }
    }

    #[test]
    fn the_nearest_name_above() {
        for (dotted, name) in [
            // the organization, and what it calls a part of its own
            ("1.3.6.1.4.1.63.1.2.3", "Apple Computer, Inc."),
            ("2.5.4.3.99", "commonName"),
            ("0.9.2342.19200300.100.1.999.1", "pilotAttributeType"),
        ] {
            assert_eq!(above(&value(dotted)), Some(name), "{dotted}");
        }
        // a country, a number no one has, what numbers are handed out under, and no more arcs
        for dotted in [
            "1.2.840.99999999.1",
            "2.16.840.1.99999999",
            "1.3.6.1.4.1.4294967295.1",
            "1.3.6.1.4.99",
            "1.3.6.99",
            "2.999.1",
            "2.999",
        ] {
            assert_eq!(above(&value(dotted)), None, "{dotted}");
        }
        // a megabyte of arcs takes no longer than a few
        let mut long = value("1.3.6.1.4.1.311");
        long.resize(1 << 20, 1);
        assert_eq!(above(&long), Some("Microsoft"));
        // no value at all, and one that ends in an arc
        assert_eq!(above(&[]), None);
        assert_eq!(above(&[0x2b, 0x86]), None);
        assert_eq!(oid(&[0x2b, 6, 1, 4, 1, 0x82]), None);
    }
}
