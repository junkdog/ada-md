//! Makes the table of object identifiers' names from the lists in `assets/`: each one's DER value and its
//! name, in the values' order, and where the lines of `enterprises.txt` start. `dumpasn1.cfg` is Peter
//! Gutmann's, `cargo xtask oids` makes the others.

use std::collections::BTreeMap;
use std::fmt::Write;
use std::path::Path;
use std::{env, fs};

/// The lists, the first to name an identifier winning, after `RIGHT`.
const DUMPASN1: &str = "assets/dumpasn1.cfg";
const LISTS: [&str; 3] = [
    "assets/iana.txt",
    "assets/openssl.txt",
    "assets/openldap.txt",
];
/// Line `n` is the organization with the private enterprise number `n`.
const ENTERPRISES: &str = "assets/enterprises.txt";

/// The right names of identifiers that `dumpasn1.cfg`, kept as its author has it, names wrongly, and where
/// they are from.
const RIGHT: [(&str, &str); 10] = [
    // OpenSSL's: the file has the two the other way round
    ("1.2.410.200004.1.5", "seedCFB"),
    ("1.2.410.200004.1.6", "seedOFB"),
    // IANA's: the file has the name of the one before it
    ("1.2.840.113549.1.9.16.0.8", "id-mod-ets-eSigPolicy-97"),
    // RFC 5126
    ("1.2.840.113549.1.9.16.5.1", "id-spq-ets-uri"),
    // RFC 4211: `utf8Pairs` is the one under it
    ("1.3.6.1.5.5.7.5.2", "id-regInfo"),
    // RFC 5755: `wlanSSID` is 7
    ("1.3.6.1.5.5.7.10.6", "id-aca-encAttrs"),
    // RFC 3739: `personalData` is 1.3.6.1.5.5.7.9
    ("1.3.6.1.5.5.7.11", "id-qcs"),
    // RFC 4387
    ("1.3.6.1.5.5.7.48.7", "id-ad-http-crls"),
    // X.520
    ("2.5.4.28", "preferredDeliveryMethod"),
    // RFC 4523
    ("2.5.6.16", "certificationAuthority"),
];

/// A place in `enterprises.txt` is kept for every so many lines.
const STRIDE: usize = 64;

/// The spellings in identifiers that ada's names have the US way.
const US: [(&str, &str); 5] = [
    ("avourite", "avorite"),
    ("ehaviour", "ehavior"),
    ("abelled", "abeled"),
    ("uthorised", "uthorized"),
    ("ormalised", "ormalized"),
];

type Names = BTreeMap<Vec<u8>, String>;

fn main() {
    println!("cargo::rerun-if-changed=build.rs");
    let read = |file: &str| {
        println!("cargo::rerun-if-changed={file}");
        fs::read_to_string(file).unwrap_or_else(|e| panic!("{file}: {e}"))
    };
    let mut names = Names::new();
    for (oid, name) in RIGHT {
        add(&mut names, value_of(oid.split('.')).expect(oid), name);
    }
    dumpasn1(&read(DUMPASN1), &mut names);
    assert!(names.len() > 2800, "{} names in {DUMPASN1}", names.len());
    for file in LISTS {
        for line in read(file).lines() {
            let (oid, name) = line.split_once(' ').expect("an identifier and its name");
            let oid = value_of(oid.split('.')).unwrap_or_else(|| panic!("{file}: {line}"));
            add(&mut names, oid, name);
        }
    }

    // the values and the names each in one piece, and where an entry's start in both: a slice an entry
    // would take twice the names' own size, and a relocation each
    let (mut oids, mut text, mut starts) = (Vec::new(), String::new(), String::new());
    let count = names.len();
    let longest = names.keys().map(Vec::len).max().unwrap_or(0);
    for (oid, name) in names {
        write!(starts, "({}, {}), ", oids.len(), text.len()).expect("written to a string");
        oids.extend(oid);
        text.push_str(&name);
    }
    write!(starts, "({}, {})", oids.len(), text.len()).expect("written to a string");

    let enterprises = read(ENTERPRISES);
    let mut at = 0;
    let mut lines = Vec::new();
    for (n, line) in enterprises.split_inclusive('\n').enumerate() {
        if n % STRIDE == 0 {
            lines.push(at);
        }
        at += line.len();
    }

    let out = format!(
        "static OIDS: &[u8] = &{oids:?};\n\
         static NAMES: &str = {text:?};\n\
         static STARTS: [(u32, u32); {}] = [{starts}];\n\
         const LONGEST: usize = {longest};\n\
         const STRIDE: usize = {STRIDE};\n\
         static LINES: [u32; {}] = {lines:?};\n",
        count + 1,
        lines.len(),
    );
    let dir = env::var_os("OUT_DIR").expect("cargo's");
    fs::write(Path::new(&dir).join("oids.rs"), out).expect("the table written");
}

/// `dumpasn1.cfg`'s: `OID = 2 5 4 3`, then `Description = commonName` among other lines.
fn dumpasn1(text: &str, names: &mut Names) {
    let mut oid = None;
    for line in text.lines() {
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        match key.trim() {
            "OID" if !line.starts_with('#') => oid = value_of(value.split_whitespace()),
            "Description" => {
                // `?` where the file has none
                if let Some(oid) = oid.take()
                    && value.trim() != "?"
                {
                    add(names, oid, value.trim());
                }
            }
            _ => {}
        }
    }
}

/// Name `oid`, unless it has a name.
fn add(names: &mut Names, oid: Vec<u8>, name: &str) {
    names.entry(oid).or_insert_with(|| {
        (US.iter()).fold(name.to_owned(), |name, (from, to)| name.replace(from, to))
    });
}

/// The DER value of the object identifier with `arcs`.
fn value_of<'a>(arcs: impl Iterator<Item = &'a str>) -> Option<Vec<u8>> {
    let mut arcs = arcs.map(|a| a.parse::<u128>().ok());
    let (first, second) = (arcs.next()??, arcs.next()??);
    let mut out = Vec::new();
    for arc in std::iter::once(Some(first * 40 + second)).chain(arcs) {
        let arc = arc?;
        let sevens = (128 - arc.leading_zeros()).div_ceil(7).max(1);
        for i in (0..sevens).rev() {
            let more = if i > 0 { 0x80 } else { 0 };
            out.push((arc >> (7 * i)) as u8 & 0x7f | more);
        }
    }
    Some(out)
}
