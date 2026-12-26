//! Whole views, as a terminal without colors shows them, and what holds of any input's.

use ada_tlv::base64;

use crate::ansi::Ansi;
use crate::view::{self, To, Writer};
use crate::{As, Input, show};

fn plain(name: &str, input: &[u8], wanted: Option<As>) -> String {
    let mut out = Vec::new();
    show(name, input, wanted, &mut Ansi::new(&mut out, false)).unwrap();
    String::from_utf8(out).unwrap()
}

/// A name, as a certificate has them: SEQUENCE { SET { SEQUENCE { commonName, UTF8String "ada" } } }.
const NAME: &[u8] = &[
    0x30, 0x0e, 0x31, 0x0c, 0x30, 0x0a, 0x06, 0x03, 0x55, 0x04, 0x03, 0x0c, 0x03, b'a', b'd', b'a',
];

/// RFC 9052's appendix C.2.1: a COSE_Sign1 with one ECDSA signature.
const SIGN1: &str = "\
d28443a10126a10442313154546869732069732074686520636f6e74656e742e58408eb33e4ca31d1c465ab05aac34cc\
6b23d58fef5c083106c4d25a91aef0b0117e2af9a291aa32e14ab834dc56ed2a223444547e01f11d3b0916e5a4c345ca\
cb36";

#[test]
fn a_der_name() {
    assert_eq!(
        plain("name.der", NAME, None),
        "\
name.der  ASN.1  16 bytes

offset  length  item
     0  2+14    SEQUENCE  1 item
     2  2+12      SET  1 item
     4  2+10        SEQUENCE  2 items
     6  2+3           OBJECT IDENTIFIER  2.5.4.3  commonName
    11  2+3           UTF8String  \"ada\"

Bytes
00000000  30 0e 31 0c 30 0a 06 03  55 04 03 0c 03 61 64 61  0.1.0...U....ada
"
    );
}

#[test]
fn an_identifier_without_a_name_shows_whose_it_is() {
    // 0.9.2342.19200300.100.1.5, 1.3.6.1.4.1.311.99999 and 2.999.1
    let oids = "301d060a0992268993f22c640105060a2b060104018237868d1f0603883701";
    let text = plain("oids.txt", oids.as_bytes(), As::named("asn1"));
    let shown = [
        "OBJECT IDENTIFIER  0.9.2342.19200300.100.1.5  favoriteDrink\n",
        "OBJECT IDENTIFIER  1.3.6.1.4.1.311.99999  under Microsoft\n",
        "OBJECT IDENTIFIER  2.999.1\n",
    ];
    for line in shown {
        assert!(text.contains(line), "{line}{text}");
    }
}

#[test]
fn a_cose_message_in_hex_text() {
    assert_eq!(
        plain("sign1.txt", SIGN1.as_bytes(), None),
        "\
sign1.txt  CBOR in hex  98 bytes

offset  length  item
     0  1+97    tag 18  COSE_Sign1
     1  1+96      array  4 items
     2  1+3         protected: bytes  3 bytes
     3  1+2           map  1 pair
     5  1+0             alg (1): -7  ES256
     6  1+4         unprotected: map  1 pair
     8  1+2           kid (4): h'3131'
    11  1+20        payload: h'546869732069732074686520636f6e74656e742e'
    32  2+64        signature: h'8eb33e4ca31d1c465ab05aac34cc6b23d58fef5c083106c4d25a91aef0b0117e…'  64 bytes

Bytes
00000000  d2 84 43 a1 01 26 a1 04  42 31 31 54 54 68 69 73  ..C..&..B11TThis
00000010  20 69 73 20 74 68 65 20  63 6f 6e 74 65 6e 74 2e   is the content.
00000020  58 40 8e b3 3e 4c a3 1d  1c 46 5a b0 5a ac 34 cc  X@..>L...FZ.Z.4.
00000030  6b 23 d5 8f ef 5c 08 31  06 c4 d2 5a 91 ae f0 b0  k#...\\.1...Z....
00000040  11 7e 2a f9 a2 91 aa 32  e1 4a b8 34 dc 56 ed 2a  .~*....2.J.4.V.*
00000050  22 34 44 54 7e 01 f1 1d  3b 09 16 e5 a4 c3 45 ca  \"4DT~...;.....E.
00000060  cb 36                                             .6
"
    );
}

#[test]
fn an_untagged_message_a_key_and_claims() {
    let tree = |hex: &str| {
        let text = plain("a.cbor", hex.as_bytes(), None);
        let rows = text
            .split_once("length  item\n")
            .unwrap()
            .1
            .split("\n\n")
            .next()
            .unwrap();
        let rows = rows.lines().map(|l| l[16..].to_owned());
        rows.collect::<Vec<_>>()
    };
    // without the tag, and its unprotected header empty: ES256, HMAC 256/256 and no algorithm
    for (message, last) in [
        ("8443a10126a0f640", "  signature: h''"),
        ("8443a10105a0f640", "  tag: h''"),
        ("8440a0f640", "  signature or tag: h''"),
        ("8441a0a0f640", "  signature or tag: h''"),
    ] {
        let untagged = tree(message);
        assert!(
            untagged[1].starts_with("  protected: "),
            "{message} {untagged:#?}"
        );
        assert_eq!(
            untagged[untagged.len() - 3..],
            ["  unprotected: map  0 pairs", "  payload: null", last]
        );
    }
    // {1: 2, 3: -7, -1: 1, -2: h'0102'}
    let key = tree("a401020326200121420102");
    let shown = [
        "  kty (1): 2  EC2",
        "  alg (3): -7  ES256",
        "  crv (-1): 1  P-256",
        "  x (-2): h'0102'",
    ];
    assert_eq!(key[1..], shown);
    // a map of numbers alone is no key
    assert_eq!(tree("a10102")[1..], ["  1: 2"]);
    // 61(18([h'', {}, h'{1: "a", 4: 1363896240}', h'']))
    let token = tree("d83dd28440a04aa2016161041a514b67b040");
    assert!(
        token.contains(&"          iss (1): \"a\"".to_owned()),
        "{token:#?}"
    );
    let expires = "          exp (4): 1363896240  2013-03-21T20:04:00Z";
    assert!(token.contains(&expires.to_owned()), "{token:#?}");
    // {[1]: 2, 1(0): 3}: keys that hold items have lines of their own
    let keys = tree("a2810102c10003");
    assert_eq!(keys[1..4], ["  array  1 item", "    1", "  2"]);
    assert_eq!(
        keys[4..],
        [
            "  tag 1  seconds since 1970",
            "    0  1970-01-01T00:00:00Z",
            "  3"
        ]
    );
}

#[test]
fn pem_blocks_are_parts_of_the_bytes() {
    let block = "-----BEGIN CERTIFICATE-----\nMAMCAQU=\n-----END CERTIFICATE-----\n";
    let text = plain("two.pem", block.repeat(2).as_bytes(), None);
    assert_eq!(
        text,
        "\
two.pem  ASN.1 in PEM  10 bytes

offset  length  item
                CERTIFICATE
     0  2+3       SEQUENCE  1 item
     2  2+1         INTEGER  5
                CERTIFICATE
     5  2+3       SEQUENCE  1 item
     7  2+1         INTEGER  5

Bytes
00000000  30 03 02 01 05 30 03 02  01 05                    0....0....
"
    );
    // the same in base64 once more
    let twice =
        "LS0tLS1CRUdJTiBDRVJUSUZJQ0FURS0tLS0tCk1BTUNBUVU9Ci0tLS0tRU5EIENFUlRJRklDQVRFLS0tLS0K";
    let text = plain("tls.crt", twice.as_bytes(), None);
    assert!(
        text.starts_with("tls.crt  ASN.1 in PEM in base64  5 bytes\n"),
        "{text}"
    );
    // asked for as it is
    let text = plain("two.pem", block.as_bytes(), As::named("hex"));
    assert!(text.contains("00000000  2d 2d 2d 2d 2d 42"), "{text}");
}

/// The view of `text` above its bytes, without the places.
fn rows(text: &str, wanted: Option<As>) -> Vec<String> {
    let text = plain("a.pem", text.as_bytes(), wanted);
    let rows = text.split("\n\nBytes\n").next().unwrap().lines();
    let rows = rows.filter(|l| !l.is_empty() && !l.starts_with("offset"));
    rows.map(|l| {
        l.get(16..)
            .filter(|_| l.starts_with(' '))
            .unwrap_or(l)
            .to_owned()
    })
    .collect()
}

#[test]
fn a_block_that_is_no_der_is_hex_under_its_label() {
    let block = |label: &str, body: &str| {
        format!("-----BEGIN {label}-----\n{body}\n-----END {label}-----\n")
    };
    let signature = block("SSH SIGNATURE", "U1NIU0lHAAAAAQ==");
    assert_eq!(
        plain("a.sig", signature.as_bytes(), None),
        "\
a.sig  PEM  10 bytes

offset  length  item
                SSH SIGNATURE  not ASN.1, 10 bytes

Bytes
00000000  53 53 48 53 49 47 00 00  00 01                    SSHSIG....
"
    );
    // beside one that is, and an identifier alone
    let key = block("RSA PRIVATE KEY", "Proc-Type: 4,ENCRYPTED\n\nMAMCAQU=");
    let curve = block("EC PARAMETERS", "BggqhkjOPQMBBw==");
    assert_eq!(
        rows(&(key + &curve), None),
        [
            "a.pem  ASN.1 in PEM  15 bytes",
            "RSA PRIVATE KEY  encrypted, 5 bytes",
            "EC PARAMETERS",
            "  OBJECT IDENTIFIER  1.2.840.10045.3.1.7  prime256v1",
        ]
    );
    // any item, when ASN.1 is asked for: an INTEGER
    let number = block("X", "AgEF");
    assert_eq!(rows(&number, None)[1], "X  not ASN.1, 3 bytes");
    assert_eq!(rows(&number, As::named("asn1"))[2], "  INTEGER  5");
    assert_eq!(
        rows(&signature, As::named("asn1"))[1],
        "SSH SIGNATURE  not ASN.1, 10 bytes"
    );
}

#[test]
fn a_broken_block_says_why() {
    let good = "-----BEGIN X-----\nMAMCAQU=\n-----END X-----\n";
    let bad = good.replace("AQU=", "\nAQ*=");
    let shown = ["X", "  SEQUENCE  1 item", "    INTEGER  5"];
    let broken = |bad: &str, why: &[&str]| {
        let rows = rows(&format!("{good}{bad}{good}"), None);
        assert_eq!(rows[1..4], shown);
        assert_eq!(rows[4..rows.len() - 3], *why);
        assert_eq!(rows[rows.len() - 3..], shown);
    };
    // as far as it goes, to the item it is cut in, and why once
    let start = [
        "X",
        "  SEQUENCE  1 item",
        "    INTEGER",
        "✗ line 6 isn't base64",
    ];
    broken(&bad, &start);
    broken(
        "-----BEGIN X-----\nMAMCAQU=\n",
        &[&shown[..], &["✗ no line ends the block"]].concat(),
    );
    broken(
        "-----BEGIN X-----\nMAMCAQU=\n-----END Y-----\n",
        &[&shown[..], &["✗ line 6 isn't the block's END line"]].concat(),
    );
    broken(
        "-----BEGIN X-----\n*\n-----END X-----\n",
        &["X", "✗ line 5 isn't base64"],
    );
    // alone, with no bytes to show
    assert_eq!(
        plain("a.pem", b"-----BEGIN X-----\n*\n", None),
        "a.pem  PEM  0 bytes\n\noffset  length  item\n                X\n                \
         ✗ no line ends the block\n"
    );
    // a line of some other text
    let text = plain("a.txt", b"write\n-----BEGIN X-----\nand so on\n", None);
    assert!(text.starts_with("a.txt  34 bytes\n"), "{text}");
}

#[test]
fn a_byte_order_mark_hides_nothing() {
    let block = "-----BEGIN X-----\nMAMCAQU=\n-----END X-----\n";
    for text in [
        block.to_owned(),
        block.repeat(2),
        "MAMCAQU=".into(),
        "3003020105".into(),
    ] {
        let marked = plain("a", format!("\u{feff}{text}").as_bytes(), None);
        assert_eq!(marked, plain("a", text.as_bytes(), None));
        assert!(marked.contains("INTEGER  5"), "{marked}");
    }
}

/// The view `text` as its bytes themselves have it, whose title doesn't say how they were written.
fn unwritten(text: &str) -> String {
    let (title, rest) = text.split_once('\n').unwrap();
    let title = title.replace(" in hex", "").replace(" in base64", "");
    format!("{title}\n{rest}")
}

/// ACT-028: what Windows' tools write.
#[test]
fn utf_16_hides_nothing() {
    let block = "-----BEGIN X-----\r\nMAMCAQU=\r\n-----END X-----\r\n";
    let utf16 = |text: &str, unit: fn(u16) -> [u8; 2]| -> Vec<u8> {
        let marked = format!("\u{feff}{text}");
        marked.encode_utf16().flat_map(unit).collect()
    };
    for text in [block, "MAMCAQU=", "3003020105"] {
        for unit in [u16::to_le_bytes, u16::to_be_bytes] {
            let view = plain("a", &utf16(text, unit), None);
            assert_eq!(view, plain("a", text.as_bytes(), None));
            assert!(view.contains("INTEGER  5"), "{view}");
        }
    }
    // any other text, and one that hex is asked of, are bytes
    let words = utf16("some words", u16::to_le_bytes);
    for (bytes, wanted) in [
        (&words, None),
        (&utf16(block, u16::to_le_bytes), Some(As::Hex)),
    ] {
        let view = plain("a", bytes, wanted);
        let start = format!("a  {} bytes\n\n00000000  ff fe ", bytes.len());
        assert!(view.starts_with(&start), "{view}");
    }
    // one of as many characters as a text of a byte each may have
    let long = format!("{}{block}", "x\n".repeat(crate::TREE_MAX / 2 - block.len()));
    let view = plain("a", &utf16(&long, u16::to_le_bytes), None);
    assert!(view.starts_with("a  ASN.1 in PEM  5 bytes\n"));
}

#[test]
fn a_named_format_reads_what_a_text_writes() {
    let title = |text: &str| text.lines().next().unwrap().to_owned();
    let cbor = As::named("cbor");
    // the digits are CBOR items too, "2844" and -20 the first of them
    let told = plain("a", SIGN1.as_bytes(), None);
    assert_eq!(plain("a", SIGN1.as_bytes(), cbor), told);
    assert_eq!(plain("a", SIGN1.to_uppercase().as_bytes(), cbor), told);
    // {1: 2, 3: 4} in base64
    let map = plain("a", b"\xa2\x01\x02\x03\x04", cbor);
    let written = plain("a", b"ogECAwQ=\n", cbor);
    assert_eq!(title(&written), "a  CBOR in base64  5 bytes");
    assert_eq!(unwritten(&written), map);
    // cut, it says so of the bytes, not of their digits
    let cut = plain("a", &SIGN1.as_bytes()[..60], cbor);
    assert_eq!(title(&cut), "a  CBOR in hex  30 bytes");
    assert!(cut.contains("tag 18  COSE_Sign1"), "{cut}");
    assert!(cut.contains("✗ "), "{cut}");
    let whole = plain("a", NAME, As::named("asn1"));
    let digits: String = NAME.iter().map(|b| format!("{b:02x}")).collect();
    let written = plain("a", digits.as_bytes(), As::named("asn1"));
    assert_eq!(unwritten(&written), whole);
    // between two bytes and inside one, whose digits would do as base64
    for text in [
        "300e310c300a0603550403",
        "300e310c300a06035504030\n",
        "30-0e-31-0c-30-0a-06-03-55-04-03-0",
        "30-0e-31-0c-30-0a-06-03-55-04-03-",
        // and inside what opens one (ACT-031)
        r"300e310c300a0603550403\x",
        r"300e310c300a0603550403\\",
        r"\x30\x0e\x31\x0c\x30\x0a\x06\x03\x55\x04\x03\x0",
        r"\\x30\\x0e\\x31\\x0c\\x30\\x0a\\x06\\x03\\x55\\x04\\x03\\",
        "0x30,0x0e,0x31,0x0c,0x30,0x0a,0x06,0x03,0x55,0x04,0x03,0x",
        "0x30 0x0e 0x31 0x0c 0x30 0x0a 0x06 0x03 0x55 0x04 0x03 0x\n",
        "0X30 0X0E 0X31 0X0C 0X30 0X0A 0X06 0X03 0X55 0X04 0X03 0X0",
        "MA4xDDAKBgNVBAM=",
        "MA4xDDAKBgNVBAM",
    ] {
        let cut = plain("a", text.as_bytes(), As::named("asn1"));
        let itself = plain("a", &NAME[..11], As::named("asn1"));
        assert_eq!(unwritten(&cut), itself, "{text}");
        assert!(cut.contains("commonName"), "{cut}");
        assert!(cut.contains("✗ "), "{cut}");
    }
    // one item whose bytes are all base64's letters is itself: the text string "hello"
    let text = plain("a", b"ehello", cbor);
    assert!(text.contains("\"hello\""), "{text}");
    // so are a block's, with no padding: it's a block still
    let block = "-----BEGIN X-----\nMAYCAQUCAQYA\n-----END X-----\n";
    assert!(base64::decode(block.as_bytes()).is_some());
    assert_eq!(rows(block, As::named("asn1"))[1], "X");
}

#[test]
fn a_cut_file_says_where() {
    let text = plain("cut.der", &NAME[..13], None);
    let error = "✗ the item at offset 0 is 3 bytes longer than there is\n";
    assert!(text.contains(error), "{text}");
    assert!(text.contains("commonName"), "{text}");
    // nothing known, and nothing at all
    let text = plain("x.bin", b"\x7fELF\0\0 \xff", None);
    assert_eq!(
        text,
        "x.bin  8 bytes\n\n00000000  7f 45 4c 46 00 00 20 ff                           .ELF.. .\n"
    );
    assert_eq!(plain("x.der", b"", None), "x.der  0 bytes\n\n");
}

#[test]
fn a_text_is_no_item_and_der_that_goes_on_is() {
    let title = |name: &str, input: &[u8], wanted| {
        let text = plain(name, input, wanted);
        text.lines().next().unwrap().to_owned()
    };
    // ACT-018: CBOR to its bytes, a tag of an array
    let text =
        "È possibile richiedere un pagamento per il trasferimento fisico di una\n".as_bytes();
    assert_eq!(title("a.txt", text, None), "a.txt  72 bytes");
    for (name, wanted) in [("a.cbor", None), ("a.txt", As::named("cbor"))] {
        assert_eq!(title(name, text, wanted), format!("{name}  CBOR  72 bytes"));
    }
    // without a name that says so: a line end after it, and the start of it
    let ended = plain("name", &[NAME, b"\n"].concat(), None);
    assert!(ended.starts_with("name  ASN.1  17 bytes\n"), "{ended}");
    assert!(ended.contains("commonName"), "{ended}");
    assert!(
        ended.contains("✗ ends inside the item at offset 16"),
        "{ended}"
    );
    let two = [&[0x30, 0x40][..], NAME, NAME].concat();
    let cut = plain("name", &two, None);
    assert!(cut.starts_with("name  ASN.1  34 bytes\n"), "{cut}");
    assert!(
        cut.contains("✗ the item at offset 0 is 32 bytes longer"),
        "{cut}"
    );
}

/// The value column of `der`'s items.
fn values(der: &[u8]) -> Vec<String> {
    let text = plain("a.der", der, As::named("asn1"));
    let rows = text.split("\n\nBytes\n").next().unwrap().lines().skip(3);
    rows.map(|l| l[16..].trim_start().to_owned()).collect()
}

#[test]
fn values_are_shown_as_they_are() {
    // ACT-020
    let one = |tag: u8, value: &[u8]| {
        let der = [&[tag, value.len() as u8][..], value].concat();
        values(&der).remove(0)
    };
    assert_eq!(
        one(0x18, b"2026122123.5Z"),
        "GeneralizedTime  2026-12-21T23:30:00Z"
    );
    // more digits than are scaled: as written
    let long = format!("2026122123.{}Z", "3".repeat(31));
    assert_eq!(
        one(0x18, long.as_bytes()),
        format!("GeneralizedTime  \"{long}\"")
    );
    assert_eq!(
        one(2, &[0xff, 0, 0, 0, 0, 0, 0, 0, 0]),
        "INTEGER  negative, 72 bits  ff0000000000000000"
    );
    assert_eq!(
        one(2, &[0, 0xff, 0, 0, 0, 0, 0, 0, 0]),
        "INTEGER  64 bits  ff00000000000000"
    );
    for (tag, name) in [
        (0x07, "ObjectDescriptor"),
        (0x15, "VideotexString"),
        (0x19, "GraphicString"),
        (0x1b, "GeneralString"),
    ] {
        assert_eq!(one(tag, b"EXAMPLE.COM"), format!("{name}  \"EXAMPLE.COM\""));
    }
    assert_eq!(one(0x1b, &[0xff, 1]), "GeneralString  ff01");
    // a quote, a backslash and an `n`, and a line end
    assert_eq!(one(0x0c, b"a\"  b\\n\n"), r#"UTF8String  "a\"  b\\n\n""#);
}

/// ACT-028: a form or a value that breaks the rules says so.
#[test]
fn what_breaks_the_rules_is_marked() {
    for (der, shown) in [
        (
            &[0x10, 3, 2, 1, 5][..],
            "SEQUENCE  3 bytes  020105  ✗ not constructed",
        ),
        (&[0x22, 3, 2, 1, 5], "INTEGER  1 item  ✗ constructed"),
        (
            b"\x18\x0f20260231120000Z",
            "GeneralizedTime  \"20260231120000Z\"  ✗ no valid value",
        ),
        (&[2, 0], "INTEGER  ✗ no valid value"),
        (b"\x1f\x1f\x0a2026-12-22", "DATE  \"2026-12-22\""),
        (b"\x1f\x23\x04/ISO", "OID-IRI  \"/ISO\""),
    ] {
        assert_eq!(values(der)[0], shown, "{der:02x?}");
    }
    // one that is cut may have been right
    let cut = values(&[0x30, 5, 2, 3, 0]);
    assert_eq!(cut[..2], ["SEQUENCE  1 item", "INTEGER  0"]);
}

#[test]
fn an_ip_address_is_no_text() {
    // Extension { id, critical?, OCTET STRING { SEQUENCE { [2] "ab", [7] 50.51.52.53, [7] ::1 } } }
    let names = [
        &[
            0x30, 28, 0x82, 2, b'a', b'b', 0x87, 4, 50, 51, 52, 53, 0x87, 16,
        ][..],
        &[0; 15],
        &[1],
    ]
    .concat();
    let extension = |id: u8, critical: &[u8]| {
        let inside = [&[6, 3, 0x55, 0x1d, id][..], critical, &[4, 30], &names].concat();
        [&[0x30, inside.len() as u8][..], &inside].concat()
    };
    let shown = |der: &[u8]| values(der).split_off(values(der).len() - 3);
    let addresses = [
        "[2]  2 bytes  \"ab\"",
        "[7]  4 bytes  50.51.52.53",
        "[7]  16 bytes  ::1",
    ];
    let critical = &[1, 1, 0xff][..];
    assert_eq!(shown(&extension(0x11, &[])), addresses);
    assert_eq!(shown(&extension(0x11, critical)), addresses);
    assert_eq!(shown(&extension(0x12, &[])), addresses);
    // nothing says that it's one: its bytes, though they are all letters
    let unsaid = [addresses[0], "[7]  4 bytes  32333435"];
    assert_eq!(shown(&extension(0x13, &[]))[..2], unsaid);
    assert_eq!(shown(&names)[..2], unsaid);
}

#[test]
fn a_kerberos_name_opens() {
    // ACT-019: a PKINIT certificate's subjectAltName, made by openssl
    let hex = "30330603551d11042c302aa02806062b0601050202a01e301ca0081b0645582e434f4d\
               a110300ea003020101a10730051b03616461";
    let shown = values(&ada_tlv::hex::decode(hex.as_bytes()).unwrap());
    let inside = [
        "SEQUENCE  1 item",
        "[0]  2 items",
        "OBJECT IDENTIFIER  1.3.6.1.5.2.2  under kerberosV5",
        "[0]  1 item",
        "SEQUENCE  2 items",
        "[0]  1 item",
        "GeneralString  \"EX.COM\"",
        "[1]  1 item",
        "SEQUENCE  2 items",
        "[0]  1 item",
        "INTEGER  1",
        "[1]  1 item",
        "SEQUENCE  1 item",
        "GeneralString  \"ada\"",
    ];
    assert_eq!(shown[3..], inside);
}

#[test]
fn a_bignum_and_an_address_are_no_arrays() {
    // ACT-019: 2(h'820102') and 52(h'83010203')
    let rows = |hex: &str| rows(hex, As::named("cbor")).split_off(1);
    assert_eq!(
        rows("c243820102"),
        ["tag 2  unsigned bignum", "  h'820102'"]
    );
    assert_eq!(
        rows("d8344483010203"),
        ["tag 52  IPv4 address", "  h'83010203'"]
    );
    // an identifier's bytes are none either: 111(h'883701')
    assert_eq!(
        rows("d86f43883701"),
        ["tag 111  object identifier", "  h'883701'  2.999.1"]
    );
}

/// The rows of CBOR in hex, and whether each of `shown` is among them, in this order.
fn cbor_rows(hex: &str, wanted: &str, shown: &[&str]) -> Vec<String> {
    let rows = rows(hex, As::named(wanted)).split_off(1);
    let mut left = rows.iter().map(|row| row.trim_start());
    for line in shown {
        assert!(left.any(|row| row == *line), "{hex}: {line} in {rows:#?}");
    }
    rows
}

#[test]
fn a_signature_is_no_ciphertext() {
    // ACT-021: 19([h'{1: -7}', {}, h'0102'])
    assert_eq!(
        cbor_rows("d38343a10126a0420102", "cbor", &[]),
        [
            "tag 19  COSE_Countersignature",
            "  array  3 items",
            "    protected: bytes  3 bytes",
            "      map  1 pair",
            "        alg (1): -7  ES256",
            "    unprotected: map  0 pairs",
            "    signature: h'0102'",
        ]
    );
    let shown: [(&str, &[&str]); 9] = [
        // without a tag: by itself, and one that is encrypted
        ("8343a10126a0420102", &["signature: h'0102'"]),
        ("8343a10101a0420102", &["ciphertext: h'0102'"]),
        // COSE_Sign, COSE_Encrypt with a recipient of a shared key, and COSE_Mac
        (
            "8440a0420102818343a10126a0420304",
            &[
                "payload: h'0102'",
                "signatures: array  1 item",
                "signature: h'0304'",
            ],
        ),
        (
            "8443a10101a0420102818340a20125044231314103",
            &[
                "ciphertext: h'0102'",
                "recipients: array  1 item",
                "alg (1): -6  direct",
                "ciphertext: h'03'",
            ],
        ),
        (
            "8543a10105a0420102420304818340a1012540",
            &[
                "payload: h'0102'",
                "tag: h'0304'",
                "recipients: array  1 item",
            ],
        ),
        // a header's countersignature, and two of them
        (
            "8443a10126a1078340a04105f64102",
            &[
                "counter signature (7): array  3 items",
                "signature: h'05'",
                "payload: null",
                "signature: h'02'",
            ],
        ),
        (
            "8443a10126a10b828340a041058340a04106f64102",
            &[
                "Countersignature version 2 (11): array  2 items",
                "signature: h'05'",
                "signature: h'06'",
                "signature: h'02'",
            ],
        ),
        // cut before its signature, and before its recipients
        ("8443a10126a043010203", &["payload: h'010203'"]),
        ("8443a10101a043010203", &["ciphertext: h'010203'"]),
    ];
    for (hex, shown) in shown {
        cbor_rows(hex, "cbor", shown);
    }
    // what fits no kind has no names: a number where the ciphertext is, a text for a signature, a list of
    // what aren't messages, and a signature by an algorithm that encrypts
    for hex in [
        "8340a005",
        "8440a0f66161",
        "8440a0f68101",
        "8443a10101a0f64101",
    ] {
        let rows = cbor_rows(hex, "cbor", &[]);
        assert!(rows.iter().all(|row| !row.contains(": h'")), "{rows:#?}");
        assert!(!rows[1].contains("protected"), "{rows:#?}");
    }
}

#[test]
fn claims_have_names_without_tag_61() {
    let exp = "exp (4): 1363896240  2013-03-21T20:04:00Z";
    // {1: "a", 4: 1363896240}, and with 1363896240.5
    let claims = "a2016161041a514b67b0";
    let shown: [(&str, String, &[&str]); 5] = [
        // a COSE_Sign1's payload, with its tag and without
        (
            "cbor",
            format!("d28440a04a{claims}40"),
            &["iss (1): \"a\"", exp],
        ),
        (
            "cbor",
            format!("8440a04a{claims}40"),
            &["iss (1): \"a\"", exp],
        ),
        (
            "cbor",
            "d28440a04ea201616104fb41d452d9ec20000040".into(),
            &["exp (4): 1363896240.5  2013-03-21T20:04:00Z"],
        ),
        // a header's kccs, always claims, whose cnf holds a key
        (
            "cbor",
            "8440a10ea108a101a301022001214101f640".into(),
            &[
                "kccs (14): map  1 pair",
                "cnf (8): map  1 pair",
                "COSE_Key (1): map  3 pairs",
                "kty (1): 2  EC2",
            ],
        ),
        // RFC 8392's appendix A.1, by itself
        (
            "cbor",
            "a70175636f61703a2f2f61732e6578616d706c652e636f6d02656572696b77037818636f61703a2f2f6c\
             696768742e6578616d706c652e636f6d041a5612aeb0051a5610d9f0061a5610d9f007420b71"
                .into(),
            &[
                "iss (1): \"coap://as.example.com\"",
                "exp (4): 1444064944  2015-10-05T17:09:04Z",
                "cti (7): h'0b71'",
            ],
        ),
    ];
    for (wanted, hex, shown) in shown {
        cbor_rows(&hex, wanted, shown);
    }
    // a header's kcwt, whose claims need no more than their place
    cbor_rows("8440a10d8440a043a1010240f640", "cbor", &["iss (1): 2"]);
    // a name and a time are any record's, and so are SenML's labels, unless they are said to be claims
    for hex in [claims, "a400616e016156036173061a514b67b0"] {
        let rows = cbor_rows(hex, "cbor", &[]);
        assert!(!rows.iter().any(|row| row.contains(" (")), "{rows:#?}");
    }
    cbor_rows(claims, "cwt", &["iss (1): \"a\"", exp]);
    cbor_rows("8440a043a1010240", "cwt", &["iss (1): 2"]);
    // a payload with a claim's label and another type
    let rows = cbor_rows("d28440a049a20102041a514b67b040", "cbor", &[]);
    assert!(!rows.iter().any(|row| row.contains("exp")), "{rows:#?}");
}

#[test]
fn keys_and_tags_by_name() {
    // a recipient's ephemeral key
    cbor_rows(
        "8443a10101a0f6818344a1013818a120a301022001214201024103",
        "cbor",
        &[
            "alg (1): -25  ECDH-ES + HKDF-256",
            "ephemeral key (-1): map  3 pairs",
            "kty (1): 2  EC2",
        ],
    );
    // an RSA key with a third prime
    cbor_rows(
        "a30103204201022881a129420305",
        "cbor",
        &[
            "n (-1): h'0102'",
            "other (-9): array  1 item",
            "r_i (-10): h'0305'",
        ],
    );
    // 100(19716) and 111(h'550403')
    assert_eq!(
        cbor_rows("d864194d04", "cbor", &[]),
        ["tag 100  days since 1970", "  19716  2023-12-25"]
    );
    assert_eq!(
        cbor_rows("d86f43550403", "cbor", &[])[1],
        "  h'550403'  2.5.4.3  commonName"
    );
}

#[test]
fn a_long_file_is_hex_alone() {
    let mut long = vec![0x30, 0x84, 0, 0x50, 0, 0];
    long.resize(6 + 0x50_0000, 7);
    let text = plain("long.der", &long, None);
    assert!(text.starts_with("long.der  hex alone, over 1 MB\n\n00000000  30 84 00 50"));
    assert_eq!(text.lines().count(), 2 + long.len().div_ceil(16));
    // ACT-028: its size, where that is known, and where it starts
    let title = |size, skipped, wanted| {
        let of = Input {
            name: "long",
            skipped,
            size,
        };
        let mut out = Vec::new();
        show(of, &long[..], wanted, &mut Ansi::new(&mut out, false)).unwrap();
        let text = String::from_utf8(out).unwrap();
        let lines: Vec<&str> = text.lines().take(3).collect();
        (lines[0].to_owned(), lines[2][..8].to_owned())
    };
    let shown = |title: &str, offset: &str| (title.to_owned(), offset.to_owned());
    let (size, hex) = (Some(long.len() as u64), Some(As::Hex));
    assert_eq!(
        title(size, 0, None),
        shown("long  5,242,886 bytes, hex alone over 1 MB", "00000000")
    );
    assert_eq!(
        title(size, 0x1005, hex),
        shown("long  5,242,886 bytes, from offset 0x1005", "00001005")
    );
    assert_eq!(title(None, 0, hex), shown("long  over 1 MB", "00000000"));
    // one that says less than there is, as `/proc`'s files do
    let unsaid = "long  hex alone, over 1 MB";
    assert_eq!(title(Some(0), 0, None), shown(unsaid, "00000000"));
}

#[test]
fn an_item_that_holds_pem_shows_whole() {
    // {"c": a bundle}, whose second block starts a line of its own
    let block = "-----BEGIN X-----\nMAMCAQU=\n-----END X-----\n";
    let bundle = block.repeat(2);
    let mut input = vec![0xa1, 0x61, b'c', 0x78, bundle.len() as u8];
    input.extend(bundle.bytes());
    for wanted in ["", "cbor"].map(As::named) {
        let text = plain("bundle", &input, wanted);
        assert!(text.starts_with("bundle  CBOR  "), "{text}");
    }
    // the bundle by itself is its blocks
    let text = plain("bundle", bundle.as_bytes(), None);
    assert!(
        text.starts_with("bundle  ASN.1 in PEM  10 bytes\n"),
        "{text}"
    );
}

/// The view of `input` reads back: its links lead to lines and bytes that are there, and back.
fn check(name: &str, input: &[u8], wanted: Option<As>) {
    let mut out = Vec::new();
    show(name, input, wanted, &mut Writer::new(&mut out)).unwrap();
    let text = String::from_utf8(out).unwrap();
    let header = view::header(&text).unwrap();
    let lines: Vec<&str> = text[header.len..].split_terminator('\n').collect();
    for (i, line) in lines.iter().enumerate() {
        let fields = view::fields(line);
        assert!(!fields.text.contains(char::is_control), "{line:?}");
        for link in fields.links() {
            match link.to {
                To::Line(to) => {
                    // a byte's, to the line of its item, which leads back
                    let g = header.bytes.unwrap();
                    let at = u64::from(i as u32 - g.line) * 16;
                    let back = view::fields(lines[to as usize])
                        .links()
                        .any(|l| match l.to {
                            To::Bytes(b) => (at..at + 16).contains(&b.start),
                            To::Line(_) => false,
                        });
                    assert!(back, "{line:?} to {:?}", lines[to as usize]);
                }
                To::Bytes(bytes) => {
                    let g = header.bytes.unwrap();
                    let line = g.line_of(bytes.start) as usize;
                    assert!(line < lines.len(), "{bytes:?} of {input:02x?}");
                    let last = g.line_of(bytes.ends()[1].saturating_sub(1).max(bytes.start));
                    assert!((last as usize) < lines.len(), "{bytes:?} of {input:02x?}");
                }
            }
        }
    }
}

#[test]
fn any_input_has_a_view_whose_links_lead_somewhere() {
    let mut seed = 0x2545_f491_4f6c_dd1d_u64;
    let mut next = || {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        seed
    };
    let hex = ada_tlv::hex::decode(SIGN1.as_bytes()).unwrap();
    let pem =
        b"-----BEGIN X-----\nMAMCAQU=\n-----END X-----\n-----BEGIN Y-----\nU1NI\n-----END Y-----\n";
    for (name, whole) in [("a.der", NAME), ("a.cbor", &hex[..]), ("a.pem", pem)] {
        for wanted in ["asn1", "cbor", "cwt", "hex", ""].map(As::named) {
            check(name, whole, wanted);
            for _ in 0..3000 {
                let mut input = whole.to_vec();
                for _ in 0..1 + next() % 4 {
                    let at = next() as usize % input.len();
                    match next() % 3 {
                        0 => input[at] = next() as u8,
                        1 => input.truncate(at.max(1)),
                        _ => input.insert(at, (next() % 256) as u8),
                    }
                }
                check(name, &input, wanted);
            }
        }
    }
}
