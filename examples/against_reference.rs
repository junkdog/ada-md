//! ada's markdown parser against the one before it, pulldown-cmark's events built into the same IR
//! (`doc::reference`, PAR-025): every note read by both, and where they differ, the note cut down to what still
//! does. Needs the `reference` feature:
//!
//! ```text
//! cargo run --release --features reference --example against_reference -- MODE [--obsidian] [--all] …
//!     files LIST       the files LIST names, one a line
//!     spec FILE…       the examples of CommonMark's or pulldown-cmark's spec files
//!     made N [SEED]    N notes made of markup put together at random
//! ```
//!
//! `files` and `made` also check that a first screen's document, gone on with, is the whole one's. A
//! difference is printed once for each note it cuts down to, the commonest first; `--all` prints every note
//! that differs. Panics count apart. The process's exit says whether any was found.

use std::collections::HashMap;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};

use ada::doc::{self, Block, BlockKind, Dialect, Doc, Inlines, RunKind, reference};
use ada::text::Text;

/// What differs between the two readings of `text`, each as [`dump`] has it; `Err` for a panic of
/// ada's.
fn differs(text: &str, dialect: Dialect) -> Result<Option<(String, String)>, ()> {
    let own = catch_unwind(|| doc::parse_as(text, dialect)).map_err(|_| ())?;
    // a panic the parser caught shows the note as plain text
    let plain = |d: &Doc| matches!(d.blocks.first().map(|b| &b.kind), Some(BlockKind::Code(c)) if c.whole_file);
    let theirs = reference::parse_as(text, dialect);
    if plain(&own) && !plain(&theirs) {
        return Err(());
    }
    let (own, theirs) = (reference::compared(own), reference::compared(theirs));
    let (a, b) = (format!("{own:?}"), format!("{theirs:?}"));
    if a == b {
        return Ok(None);
    }
    Ok(Some((dump(&own), dump(&theirs))))
}

/// `doc` as lines of text, for a difference to be read.
fn dump(doc: &Doc) -> String {
    fn inlines(doc: &Doc, i: &Inlines) -> String {
        let runs = doc.runs(i).iter().map(|r| {
            let link = r.link().map_or(String::new(), |l| {
                let l = &doc.links[l as usize];
                format!("→{:?}{:?}{:?}", l.kind, l.dest, l.size)
            });
            let kind = match r.kind() {
                RunKind::Text => String::new(),
                RunKind::Math(m) => format!("Math{:?}", doc.math[m as usize].of(&doc.text)),
                kind => format!("{kind:?}"),
            };
            let style = r.style.bits();
            format!("{kind}{:?}/{style:x}@{}{link}", doc.run_text(r), r.src_line)
        });
        format!("u{} {}", i.unit, runs.collect::<Vec<_>>().join(" "))
    }
    fn blocks(doc: &Doc, all: &[Block], pad: &str, out: &mut String) {
        for b in all {
            let inner = format!("{pad}  ");
            let what = match &b.kind {
                BlockKind::Heading {
                    level, inlines: i, ..
                } => format!("h{level} {}", inlines(doc, i)),
                BlockKind::Paragraph(i) => format!("p {}", inlines(doc, i)),
                BlockKind::Math(i) => format!("math {}", inlines(doc, i)),
                BlockKind::Quote { callout, .. } => match callout {
                    Some(c) => format!(
                        "callout {:?} {:?} {}",
                        c.kind,
                        c.fold,
                        inlines(doc, &c.title)
                    ),
                    None => "quote".into(),
                },
                BlockKind::List(l) => format!("list {:?} tight={}", l.start, l.tight),
                BlockKind::Table(t) => {
                    let cells = t.cells.iter().map(|c| inlines(doc, c));
                    format!(
                        "table {:?} {}",
                        t.aligns,
                        cells.collect::<Vec<_>>().join(" | ")
                    )
                }
                BlockKind::Code(c) => {
                    format!(
                        "code {:?} {:?} line {} unit {}",
                        c.lang, &*c.text, c.first_line, c.first_unit
                    )
                }
                BlockKind::Image { link, alt, unit } => {
                    format!("image u{unit} {alt:?} {:?}", doc.links[*link as usize].dest)
                }
                other => format!("{other:?}"),
            };
            out.push_str(&format!("{pad}{}-{} {what}\n", b.src.start, b.src.end));
            match &b.kind {
                BlockKind::Quote { blocks: all, .. } => blocks(doc, all, &inner, out),
                BlockKind::List(l) => {
                    for item in &l.items {
                        out.push_str(&format!("{pad} item {:?} {}\n", item.task, item.src.start));
                        blocks(doc, &item.blocks, &inner, out);
                    }
                }
                _ => {}
            }
        }
    }
    let mut out = String::new();
    blocks(doc, &doc.blocks, "", &mut out);
    for f in &doc.footnotes {
        out.push_str(&format!(
            "[^{}] {} {:?} {:?}\n",
            f.label, f.number, f.anchor, f.src
        ));
        blocks(doc, &f.blocks, "  ", &mut out);
    }
    for l in &doc.links {
        out.push_str(&format!(
            "link {:?} {:?} {:?} line {}\n",
            l.kind, l.dest, l.title, l.src_line
        ));
    }
    for a in &doc.anchors {
        out.push_str(&format!("anchor {a:?}\n"));
    }
    out.push_str(&format!("{:?}\n", doc.line_starts));
    out
}

/// Whether a document stopped at a few places and gone on with is the whole one.
fn heads_wrong(text: &str, dialect: Dialect) -> bool {
    let text = Text::from(text);
    let whole = format!("{:?}", doc::parse_text(&text, dialect));
    [0, 1, 3, 20, 100].into_iter().any(|lines| {
        let (mut head, rest) = doc::parse_head(&text, dialect, lines);
        if let Some(rest) = rest {
            rest.finish(&mut head);
        }
        format!("{head:?}") != whole
    })
}

/// `text` cut down while it still is `wrong`: by halves of its lines, then line by line, then by
/// characters.
fn shrunk(text: &str, wrong: impl Fn(&str) -> bool) -> String {
    let mut now = text.to_owned();
    let mut tries = 0;
    for by_line in [true, false] {
        loop {
            let parts: Vec<String> = match by_line {
                true => now.split_inclusive('\n').map(str::to_owned).collect(),
                false => now.chars().map(String::from).collect(),
            };
            if !by_line && parts.len() > 400 {
                break;
            }
            let before = now.len();
            let mut kept = parts;
            let mut size = kept.len().div_ceil(2);
            while size > 0 {
                let mut at = 0;
                while at < kept.len() && tries < 6000 {
                    let end = (at + size).min(kept.len());
                    let less: String = kept[..at].iter().chain(&kept[end..]).cloned().collect();
                    tries += 1;
                    match wrong(&less) {
                        true => drop(kept.drain(at..end)),
                        false => at = end,
                    }
                }
                size /= 2;
            }
            now = kept.concat();
            if now.len() == before {
                break;
            }
        }
    }
    now
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
enum Wrong {
    Differs,
    Panics,
    Head,
}

fn wrong(text: &str, dialect: Dialect) -> Option<Wrong> {
    match differs(text, dialect) {
        Err(()) => Some(Wrong::Panics),
        Ok(Some(_)) => Some(Wrong::Differs),
        Ok(None) => None,
    }
}

/// The lines around where `a` and `b` part, a few of each.
fn parting(a: &str, b: &str) -> String {
    let (a, b): (Vec<&str>, Vec<&str>) = (a.lines().collect(), b.lines().collect());
    let at = a.iter().zip(&b).take_while(|(a, b)| a == b).count();
    let some = |v: &[&str]| -> String {
        let lines = v.iter().skip(at).take(2);
        lines
            .map(|l| format!("      {}\n", l.chars().take(300).collect::<String>()))
            .collect()
    };
    format!("    ada:\n{}    pulldown-cmark:\n{}", some(&a), some(&b))
}

/// Every note of `notes`, by name, checked on 16 threads; what is wrong, cut down, with how many notes and
/// one's name.
fn check(
    count: usize,
    note: impl Fn(usize) -> Option<(String, String)> + Sync,
    dialect: Dialect,
    (heads, all): (bool, bool),
) -> bool {
    let next = AtomicUsize::new(0);
    let read = AtomicUsize::new(0);
    let found = Mutex::new(HashMap::<(Wrong, String), (usize, String)>::new());
    std::thread::scope(|s| {
        for _ in 0..16 {
            s.spawn(|| {
                loop {
                    let i = next.fetch_add(1, Ordering::Relaxed);
                    if i >= count {
                        break;
                    }
                    let Some((name, text)) = note(i) else {
                        continue;
                    };
                    read.fetch_add(1, Ordering::Relaxed);
                    let what = wrong(&text, dialect)
                        .or_else(|| (heads && heads_wrong(&text, dialect)).then_some(Wrong::Head));
                    let Some(what) = what else { continue };
                    if all {
                        println!("{what:?} {name}");
                        continue;
                    }
                    let small = shrunk(&text, |t| match what {
                        Wrong::Head => heads_wrong(t, dialect),
                        _ => wrong(t, dialect) == Some(what),
                    });
                    let mut found = found.lock().unwrap();
                    let e = found.entry((what, small)).or_insert((0, name));
                    e.0 += 1;
                }
            });
        }
    });
    let mut found: Vec<_> = found.into_inner().unwrap().into_iter().collect();
    found.sort_by_key(|((_, text), (n, _))| (std::cmp::Reverse(*n), text.len()));
    let notes: usize = found.iter().map(|(_, (n, _))| n).sum();
    let most = std::env::var("MOST").map_or(60, |n| n.parse().expect("a number"));
    for ((what, text), (n, name)) in found.iter().take(most) {
        println!("{n} {what:?} {text:?}  ({name})");
        if *what == Wrong::Differs
            && let Ok(Some((a, b))) = differs(text, dialect)
        {
            print!("{}", parting(&a, &b));
        }
    }
    println!(
        "{} notes, {notes} wrong, {} after cutting them down",
        read.load(Ordering::Relaxed),
        found.len()
    );
    notes == 0
}

/// The examples of a spec file: what is between a line of 32 backticks and `example`, and a line of `.`.
fn examples(spec: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut open: Option<String> = None;
    for line in spec.lines() {
        match &mut open {
            None if line.starts_with("````````") && line.contains("example") => {
                open = Some(String::new());
            }
            Some(_) if line == "." => out.extend(open.take()),
            Some(text) => {
                text.push_str(&line.replace('→', "\t"));
                text.push('\n');
            }
            None => {}
        }
    }
    out
}

/// A note of markup put together at random, dense with what meets what; the `i`th of `seed`.
fn made(seed: u64, i: usize) -> String {
    const PIECES: [&str; 92] = [
        "*",
        "**",
        "***",
        "_",
        "__",
        "~~",
        "~",
        "==",
        "`",
        "``",
        "`",
        "*",
        "**",
        "[",
        "]",
        "](u)",
        "[[",
        "]]",
        "|",
        "\\",
        "\\*",
        "&amp;",
        "<b>",
        "<http://a.b>",
        "$",
        "$$",
        "!",
        "![",
        "^id",
        "[x]",
        "[^1]",
        "a",
        "b",
        "word",
        "two words",
        "é",
        "—",
        ".",
        ",",
        "(",
        ")",
        " ",
        " ",
        " ",
        " ",
        " ",
        "  \n",
        "\n",
        "\n",
        "\n",
        "\n\n",
        "\n\n",
        "\n- ",
        "\n  - ",
        "\n  ",
        "\n    ",
        "\n> ",
        "\n>> ",
        "\n1. ",
        "\n# ",
        "\n| a | b |\n|---|---|\n| ",
        "\n```\n",
        "\n[1]: /u\n\n",
        "\n[^1]: note\n",
        "[1]",
        "[a][1]",
        "\t",
        "\n\t",
        "> ",
        "- ",
        "\n---\n",
        "\n===\n",
        "<!--",
        "-->",
        "</b>",
        "<a href=\"x\">",
        "\"",
        "'",
        "](u \"t\")",
        "\n[!note] ",
        "\n> [!tip]\n",
        "\n- [ ] ",
        "#tag",
        "\n#",
        "5",
        "{",
        "}",
        "\r\n",
        "%%",
        "\n<div>\n",
        "\n* ",
        "\n2) ",
    ];
    let mut s = seed ^ (i as u64 + 1).wrapping_mul(0x9E37_79B9_7F4A_7C15);
    let mut random = |n: usize| {
        s ^= s << 13;
        s ^= s >> 7;
        s ^= s << 17;
        (s >> 20) as usize % n
    };
    let long = random(10) == 0;
    let len = 2 + random(if long { 300 } else { 40 });
    // some notes use few of the pieces, so that those meet each other often
    let few = 2 + random(PIECES.len() - 1);
    let picks: Vec<&str> = (0..few).map(|_| PIECES[random(PIECES.len())]).collect();
    (0..len).map(|_| picks[random(picks.len())]).collect()
}

fn main() {
    let mut args: Vec<String> = std::env::args().skip(1).collect();
    let mut flag = |name: &str| {
        let had = args.len();
        args.retain(|a| a != name);
        args.len() < had
    };
    let dialect = match flag("--obsidian") {
        true => Dialect::Obsidian { line_breaks: true },
        false => Dialect::CommonMark,
    };
    let all = flag("--all");
    std::panic::set_hook(Box::new(|p| {
        if std::env::var_os("SAY").is_some() {
            eprintln!("{p}");
        }
    }));
    let read = |p: &str| std::fs::read(p).map(|b| String::from_utf8_lossy(&b).into_owned());
    let ok = match args.first().map(String::as_str) {
        Some("files") => {
            let list = read(&args[1]).expect("a list of files");
            let paths: Vec<&str> = list.lines().collect();
            let note = |i: usize| Some((paths[i].to_owned(), read(paths[i]).ok()?));
            check(paths.len(), note, dialect, (true, all))
        }
        Some("spec") => {
            let mut ok = true;
            for path in &args[1..] {
                let examples = examples(&read(path).expect(path));
                println!("{path}");
                let note = |i: usize| Some((format!("example {}", i + 1), examples[i].clone()));
                ok &= check(examples.len(), note, dialect, (true, all));
            }
            ok
        }
        Some("made") => {
            let count = args[1].parse().expect("how many notes");
            let seed = args.get(2).map_or(1, |s| s.parse().expect("a seed"));
            let note = |i: usize| Some((format!("made {i}"), made(seed, i)));
            check(count, note, dialect, (true, all))
        }
        // both readings of one file, for a look
        Some("show") => {
            let text = read(&args[1]).expect("a file");
            match AssertUnwindSafe(differs(&text, dialect)).0 {
                Ok(Some((a, b))) => print!("{}", parting(&a, &b)),
                Ok(None) => println!("the same"),
                Err(()) => println!("ada's panics"),
            }
            true
        }
        _ => {
            eprintln!(
                "files LIST | spec FILE… | made N [SEED] | show FILE, with --obsidian or --all"
            );
            false
        }
    };
    std::process::exit(i32::from(!ok));
}
