//! Makes the table of object identifiers' names of `assets/dumpasn1.cfg`: each one's DER value and its name,
//! in the values' order.

use std::collections::BTreeMap;
use std::fmt::Write;
use std::path::Path;
use std::{env, fs};

const FILE: &str = "assets/dumpasn1.cfg";

fn main() {
    println!("cargo::rerun-if-changed={FILE}");
    println!("cargo::rerun-if-changed=build.rs");
    let text = fs::read_to_string(FILE).expect("the names of object identifiers");
    let mut names: BTreeMap<Vec<u8>, &str> = BTreeMap::new();
    let mut oid = None;
    for line in text.lines() {
        // `OID = 2 5 4 3`, then `Description = commonName` among other lines
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        match key.trim() {
            "OID" if !line.starts_with('#') => oid = value_of(value),
            "Description" => {
                if let Some(oid) = oid.take() {
                    names.entry(oid).or_insert(value.trim());
                }
            }
            _ => {}
        }
    }
    assert!(names.len() > 2800, "{} names in {FILE}", names.len());
    let mut out = format!("static NAMES: [(&[u8], &str); {}] = [\n", names.len());
    for (oid, name) in names {
        writeln!(out, "(&{oid:?}, {name:?}),").expect("written to a string");
    }
    out.push_str("];\n");
    let dir = env::var_os("OUT_DIR").expect("cargo's");
    fs::write(Path::new(&dir).join("oids.rs"), out).expect("the table written");
}

/// The DER value of the object identifier with `arcs`, numbers with spaces between them.
fn value_of(arcs: &str) -> Option<Vec<u8>> {
    let mut arcs = arcs.split_whitespace().map(|a| a.parse::<u128>().ok());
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
