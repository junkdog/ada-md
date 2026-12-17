//! The constants a typical run reads, placed together (MEM-030): `bench/order/rodata.txt`'s input
//! sections of `.rodata`, found in a build and written as a linker script for its second link. The
//! symbol order can't place them: most have no symbol, LLVM's `.Lanon` constants and a function's
//! jump tables. Each has a section of its own though, and lld takes a script that adds an output
//! section to its default layout (`INSERT`). lld only: ld64 has no names for them.
//!
//! A section's name changes with the code around it, so rodata.txt keeps a key for each
//! (`Section::key`).

use crate::symbols::{Input, demangle, lld_inputs};
use std::collections::{HashMap, HashSet};
use std::fmt::Write as _;
use std::fs;
use std::path::Path;

/// The output section the script adds, before `.gcc_except_table`: next to the tables ld.so reads
/// at every start, in the pages that come with them.
const HOT: &str = ".rodata.hot";

/// An input section of `.rodata` or `.rodata.hot`.
pub struct Section {
    pub addr: u64,
    pub size: u64,
    /// as the linker has it: `.rodata..Lanon.a7e5….12`
    name: String,
    /// as rodata.txt has it: the name demangled without hashes (`.rodata.ada::render::DRAW`), or
    /// for a constant without one, a hash of its bytes (`.rodata..Lanon.52ab…`)
    pub key: String,
}

/// rodata.txt's sections as a build has them.
pub struct Placement {
    /// the sections, by rodata.txt's order
    pub names: Vec<String>,
    /// how many of rodata.txt's keys the build has
    pub found: usize,
    /// how many keys rodata.txt has
    pub total: usize,
}

/// The sections of the binary `exe` that lld mapped in `map`, by address; none for ld64's map.
pub fn sections(map: &Path, exe: &Path) -> Result<Vec<Section>, String> {
    let read = |path: &Path| fs::read(path).map_err(|e| format!("{}: {e}", path.display()));
    let (map, exe) = (read(map)?, read(exe)?);
    let loads = loads(&exe).unwrap_or_default();
    let mut found = Vec::new();
    for Input {
        addr,
        size,
        out,
        name,
    } in lld_inputs(&map)?
    {
        if size == 0 || !(out == ".rodata" || out == HOT) {
            continue;
        }
        let bytes = loads
            .iter()
            .find(|l| (l.addr..l.addr + l.size).contains(&addr))
            .and_then(|l| {
                let at = usize::try_from(l.offset + (addr - l.addr)).ok()?;
                exe.get(at..at.checked_add(usize::try_from(size).ok()?)?)
            })
            .ok_or_else(|| format!("{name} at {addr:#x} isn't in the binary: not the map's?"))?;
        let key = key(&name, bytes);
        found.push(Section {
            addr,
            size,
            name,
            key,
        });
    }
    found.sort_by_key(|s| s.addr);
    Ok(found)
}

/// rodata.txt's keys as the build has them.
pub fn place(map: &Path, exe: &Path, order: &Path) -> Result<Placement, String> {
    let order = fs::read_to_string(order).map_err(|e| format!("{}: {e}", order.display()))?;
    Ok(place_in(&sections(map, exe)?, &order))
}

fn place_in(sections: &[Section], order: &str) -> Placement {
    let mut by_key: HashMap<&str, Vec<&str>> = HashMap::new();
    for s in sections {
        by_key.entry(&s.key).or_default().push(&s.name);
    }
    // by name, not address: the second link moves them, and must place them the same
    for names in by_key.values_mut() {
        names.sort_unstable();
    }
    let keys: Vec<&str> = order.lines().filter(|l| !l.is_empty()).collect();
    let mut seen = HashSet::new();
    let names = keys
        .iter()
        .filter_map(|k| by_key.get(k))
        .flatten()
        .filter(|name| seen.insert(**name))
        .map(|name| (*name).to_owned())
        .collect();
    Placement {
        names,
        found: keys.iter().filter(|k| by_key.contains_key(**k)).count(),
        total: keys.len(),
    }
}

/// The linker script that puts `names` in `.rodata.hot`, in their order; empty for none.
pub fn script(names: &[String]) -> String {
    if names.is_empty() {
        return String::new();
    }
    let mut script = format!("SECTIONS {{\n  {HOT} : {{\n");
    for name in names {
        let _ = writeln!(script, "    *({name})");
    }
    script.push_str("  }\n} INSERT BEFORE .gcc_except_table;\n");
    script
}

/// What stands for the section in any build. Merged constants (`.rodata.cst16`, `.rodata.str1.1`)
/// are one section a kind, by its name.
fn key(name: &str, bytes: &[u8]) -> String {
    const ANON: &str = ".rodata..Lanon.";
    if name.starts_with(ANON) {
        return format!("{ANON}{:016x}", fnv1a(bytes));
    }
    for prefix in [".rodata..Lswitch.table.", ".rodata.unlikely.", ".rodata."] {
        if let Some(symbol) = name.strip_prefix(prefix) {
            return format!("{prefix}{}", demangle(symbol));
        }
    }
    name.to_owned()
}

/// FNV-1a, 64 bits: std's hasher may change with the toolchain, and rodata.txt outlives one.
fn fnv1a(bytes: &[u8]) -> u64 {
    bytes.iter().fold(0xcbf2_9ce4_8422_2325, |h, &b| {
        (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3)
    })
}

/// A `PT_LOAD` segment: where it is mapped, where it is in the file and its size there.
struct Load {
    addr: u64,
    offset: u64,
    size: u64,
}

/// The segments of a little-endian ELF64 binary: every target lld orders is one.
fn loads(exe: &[u8]) -> Option<Vec<Load>> {
    let u16_at = |at: usize| Some(u16::from_le_bytes(exe.get(at..at + 2)?.try_into().ok()?));
    let u64_at = |at: usize| Some(u64::from_le_bytes(exe.get(at..at + 8)?.try_into().ok()?));
    if !exe.starts_with(b"\x7fELF\x02\x01") {
        return None;
    }
    let (start, size, count) = (
        usize::try_from(u64_at(0x20)?).ok()?,
        u16_at(0x36)?,
        u16_at(0x38)?,
    );
    let mut loads = Vec::new();
    for i in 0..usize::from(count) {
        let at = start.checked_add(i * usize::from(size))?;
        // p_type, a u32: PT_LOAD is 1
        if exe.get(at..at + 4)? == [1, 0, 0, 0] {
            loads.push(Load {
                offset: u64_at(at + 0x08)?,
                addr: u64_at(at + 0x10)?,
                size: u64_at(at + 0x20)?,
            });
        }
    }
    Some(loads)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn section(addr: u64, name: &str, bytes: &[u8]) -> Section {
        Section {
            addr,
            size: bytes.len() as u64,
            name: name.into(),
            key: key(name, bytes),
        }
    }

    #[test]
    fn keys_hold_across_builds() {
        assert_eq!(
            key(".rodata._RNvCs1a2b3c_3ada4DRAW", b"x"),
            ".rodata.ada::DRAW"
        );
        assert_eq!(
            key(
                ".rodata..Lswitch.table._RNvCs1a2b3c_3ada4draw.llvm.12",
                b"x"
            ),
            key(
                ".rodata..Lswitch.table._RNvCs9z8y7x_3ada4draw.llvm.12",
                b"y"
            ),
        );
        // an unnamed constant is its bytes
        let anon = key(".rodata..Lanon.a7e5.1", b"a constant");
        assert_eq!(anon, key(".rodata..Lanon.69f1.22", b"a constant"));
        assert_ne!(anon, key(".rodata..Lanon.a7e5.1", b"another"));
        assert_eq!(key(".rodata.cst16", b"x"), ".rodata.cst16");
        // FNV-1a's published value for "a"
        assert_eq!(fnv1a(b"a"), 0xaf63_dc4c_8601_ec8c);
    }

    #[test]
    fn places_in_the_orders_order() {
        let built = [
            section(0x10, ".rodata..Lanon.a.1", b"one"),
            section(0x20, ".rodata._RNvCs1a2b3c_3ada4DRAW", b"draw"),
            section(0x30, ".rodata..Lanon.a.2", b"two"),
            // LLVM merges equal constants in a module, not across them
            section(0x40, ".rodata..Lanon.b.1", b"one"),
        ];
        let order = format!("{}\n.rodata.gone\n{}\n", built[1].key, built[0].key);
        let placed = place_in(&built, &order);
        assert_eq!(
            placed.names,
            [
                ".rodata._RNvCs1a2b3c_3ada4DRAW",
                ".rodata..Lanon.a.1",
                ".rodata..Lanon.b.1"
            ]
        );
        assert_eq!((placed.found, placed.total), (2, 3));
        assert_eq!(
            script(&placed.names[..1]),
            "SECTIONS {\n  .rodata.hot : {\n    *(.rodata._RNvCs1a2b3c_3ada4DRAW)\n  }\n} INSERT BEFORE .gcc_except_table;\n"
        );
        assert_eq!(script(&[]), "");
    }
}
