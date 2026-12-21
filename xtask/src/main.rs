//! ada's build tasks, run through cargo's aliases (.cargo/config.toml).
//!
//! `cargo ordered [CARGO_ARGS...]`: `cargo build --release CARGO_ARGS` with the hot code first in
//! `.text` (MEM-02, MEM-08): the binary the release ships and the benches measure. A plain build
//! isn't ordered: `bench/order/order.txt`'s names are demangled, and the linker needs the build's
//! own. So the build links with a map, `place` maps order.txt onto the map's names, and the build
//! links again with them (`ADA_SYMBOL_ORDER`, build.rs). The order doesn't change a name, so the
//! next run links with the last one's and links once more only if it no longer fits: after a code
//! change. Where lld links, the constants a run reads go first in the same way, by
//! `bench/order/rodata.txt` (`rodata`, MEM-030). The files go in CARGO_TARGET_DIR (default:
//! target)/order/TARGET (`--target`'s, or `host`). Exits 1 when the build fails, 2 when it built
//! but matched under 90% of order.txt's names (`bench/order/trace.zsh` says how many are left after
//! a large change); on a target lld or ld64 doesn't link (build.rs) the build has no map, and goes
//! unordered.
//!
//! `cargo xtask demangle`: symbol names on stdin, one per line, to the same lines as order.txt
//! keeps them (`symbols::demangle`); `bench/order/symbols.py` reads names through it.
//!
//! `cargo xtask lackey`: a valgrind lackey trace on stdin to the 16-byte lines it touched
//! (`lackey::filter`), for `bench/order/lackey.zsh`.
//!
//! `cargo xtask rodata MAP EXE`: the binary's sections of constants, with the keys rodata.txt keeps
//! them by, for `bench/order/symbols.py`.
//!
//! `cargo xtask names [--check]`: the names, extensions and first-line regexes of bat's syntax
//! set in `assets/`, from two-face's (`names`, ADR-43); `--check` only compares.
//!
//! `cargo xtask oids DIR`: `ada-hex`'s names of object identifiers beside `dumpasn1.cfg`'s, from the
//! registries' files in DIR (`oids`, ACT-009).
//!
//! `cargo xtask size`: ada-parse's bytes in the release binary, by module: code by the line
//! tables, data by symbol (`size`, ADR-40).
//!
//! `cargo xtask cover [--covered CONTROL]... CONTROL...`: the inputs that reach all of a corpus's
//! features, from the merge control files of `fuzz/cover.zsh`'s replay, best first; with
//! `--covered`, those of the rest that add to the covered ones'; with `--new`, a smoke's new inputs
//! that may add to them, by the features files its workers wrote (`cover`, F-020).

mod cover;
mod lackey;
mod names;
mod oids;
mod rodata;
mod size;
mod symbols;

use std::env;
use std::ffi::OsString;
use std::fs;
use std::io::{self, BufRead, BufWriter, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};

fn main() -> ExitCode {
    let mut args = env::args().skip(1);
    let done = match args.next().as_deref() {
        Some("ordered") => ordered(&args.collect::<Vec<_>>()),
        Some("demangle") => demangle()
            .map(|()| ExitCode::SUCCESS)
            .map_err(|e| e.to_string()),
        Some("names") => {
            let root = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
            names::run(root, args.any(|a| a == "--check"))
        }
        Some("oids") => match &args.collect::<Vec<_>>()[..] {
            [dir] => {
                let root = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
                oids::run(root, Path::new(dir))
            }
            _ => Err("usage: cargo xtask oids DIR".into()),
        },
        Some("rodata") => list_rodata(&args.collect::<Vec<_>>()),
        Some("cover") => cover::run(&args.collect::<Vec<_>>()),
        Some("size") => size::run(Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap()),
        Some("lackey") => lackey::filter(io::stdin().lock(), BufWriter::new(io::stdout().lock()))
            .map(|()| ExitCode::SUCCESS)
            .map_err(|e| e.to_string()),
        _ => Err(
            "usage: cargo ordered [CARGO_ARGS...] | cargo xtask demangle < NAMES | cargo xtask lackey < LOG | cargo xtask rodata MAP EXE | cargo xtask names [--check] | cargo xtask oids DIR | cargo xtask size | cargo xtask cover [--covered CONTROL]... (CONTROL... | --new INPUTS FEATURES...)"
                .into(),
        ),
    };
    done.unwrap_or_else(|e| {
        eprintln!("{e}");
        ExitCode::FAILURE
    })
}

fn ordered(args: &[String]) -> Result<ExitCode, String> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
    let target_dir =
        env::var_os("CARGO_TARGET_DIR").map_or_else(|| root.join("target"), PathBuf::from);
    let target = target(args);
    let work = target_dir.join("order").join(target.unwrap_or("host"));
    fs::create_dir_all(&work).map_err(|e| format!("{}: {e}", work.display()))?;
    let (order, script, map) = (
        work.join("ada.order"),
        work.join("ada.ld"),
        work.join("ada.map"),
    );
    let exe = target
        .map_or_else(|| target_dir.clone(), |t| target_dir.join(t))
        .join("release/ada");
    let (order_txt, rodata_txt) = (
        root.join("bench/order/order.txt"),
        root.join("bench/order/rodata.txt"),
    );

    // a build cargo finds fresh doesn't link: the last link's map is still the binary's
    let build = || -> Result<Option<(symbols::Placement, rodata::Placement)>, String> {
        let status = Command::new(env::var_os("CARGO").unwrap_or_else(|| OsString::from("cargo")))
            .args(["build", "--release", "--manifest-path"])
            .arg(root.join("Cargo.toml"))
            .args(args)
            .env("ADA_SYMBOL_ORDER", &order)
            .env("ADA_RODATA_ORDER", &script)
            .env("ADA_LINK_MAP", &map)
            .status()
            .map_err(|e| format!("cargo: {e}"))?;
        if !status.success() {
            return Err("symbol order: the build failed".into());
        }
        if !map.exists() {
            return Ok(None);
        }
        let functions = symbols::place(&map, &order_txt)?;
        Ok(Some((functions, rodata::place(&map, &exe, &rodata_txt)?)))
    };

    // links once more after each change to the files: a fresh build twice in all
    let mut links = 0;
    let (functions, constants) = loop {
        let Some((functions, constants)) = build()? else {
            println!("symbol order: not linked by lld or ld64 on this target, unordered");
            return Ok(ExitCode::SUCCESS);
        };
        let names: String = functions.names.iter().map(|n| format!("{n}\n")).collect();
        if !(changed(&order, &names)? | changed(&script, &rodata::script(&constants.names))?) {
            break (functions, constants);
        }
        links += 1;
        if links == 3 {
            return Err("symbol order: each link renames what the last one placed".into());
        }
    };
    let (found, total) = (functions.found, functions.total);
    println!(
        "symbol order: {found} of {total} names ({:.1}%), {} functions; {} of {} constants, {} sections",
        100.0 * found as f64 / total.max(1) as f64,
        functions.names.len(),
        constants.found,
        constants.total,
        constants.names.len()
    );
    Ok(if found as f64 >= 0.9 * total as f64 {
        ExitCode::SUCCESS
    } else {
        ExitCode::from(2)
    })
}

/// Writes `text` to `path` unless it holds it already; whether it had to.
fn changed(path: &Path, text: &str) -> Result<bool, String> {
    if fs::read_to_string(path).is_ok_and(|last| last == text) {
        return Ok(false);
    }
    fs::write(path, text).map_err(|e| format!("{}: {e}", path.display()))?;
    Ok(true)
}

/// `cargo xtask rodata MAP EXE`: a row per section of constants, `ADDR SIZE KEY`.
fn list_rodata(args: &[String]) -> Result<ExitCode, String> {
    let [map, exe] = args else {
        return Err("usage: cargo xtask rodata MAP EXE".into());
    };
    let mut out = BufWriter::new(io::stdout().lock());
    for s in rodata::sections(Path::new(map), Path::new(exe))? {
        writeln!(out, "{:x} {:x} {}", s.addr, s.size, s.key).map_err(|e| e.to_string())?;
    }
    out.flush().map_err(|e| e.to_string())?;
    Ok(ExitCode::SUCCESS)
}

/// The triple `--target` names, as `--target=T` or `--target T`.
fn target(args: &[String]) -> Option<&str> {
    args.iter()
        .find_map(|a| a.strip_prefix("--target="))
        .or_else(|| {
            args.windows(2)
                .find(|w| w[0] == "--target")
                .map(|w| w[1].as_str())
        })
}

fn demangle() -> io::Result<()> {
    let mut out = BufWriter::new(io::stdout().lock());
    for line in io::stdin().lock().lines() {
        writeln!(out, "{}", symbols::demangle(&line?))?;
    }
    out.flush()
}
