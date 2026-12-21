//! The names of ASN.1's object identifiers and of CBOR's tags.

include!(concat!(env!("OUT_DIR"), "/oids.rs"));

/// The name of the object identifier with the DER value `oid`.
pub fn oid(oid: &[u8]) -> Option<&'static str> {
    let i = NAMES.binary_search_by(|(o, _)| (*o).cmp(oid)).ok()?;
    Some(NAMES[i].1)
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
        30 => "rational number",
        32 => "URI",
        33 => "base64url",
        34 => "base64",
        36 => "MIME message",
        37 => "UUID",
        61 => "CWT",
        63 => "encoded CBOR sequence",
        96 => "COSE_Encrypt",
        97 => "COSE_Mac",
        98 => "COSE_Sign",
        100 => "days since 1970",
        258 => "set",
        1004 => "date",
        55799 => "self-described CBOR",
        55800 => "self-described CBOR sequence",
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    #[test]
    fn identifiers_have_names() {
        assert_eq!(super::oid(&[0x55, 4, 3]), Some("commonName"));
        let es256 = [0x2a, 0x86, 0x48, 0xce, 0x3d, 4, 3, 2];
        assert_eq!(super::oid(&es256), Some("ecdsaWithSHA256"));
        assert_eq!(super::oid(&[0x55, 4, 3, 99]), None);
        assert!(super::NAMES.is_sorted_by_key(|(oid, _)| oid));
        // each is the value ada-tlv reads back
        for (oid, name) in &super::NAMES {
            assert!(ada_tlv::asn1::oid(oid).is_some(), "{name}: {oid:?}");
        }
    }
}
