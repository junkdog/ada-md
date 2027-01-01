//! Catches what makes ada slower or larger, in seconds: the instructions and the peak heap of the
//! keys, frames, loads and prints a change once made cheap, against `bench/regress.tsv` (BEN-027).
//!
//! ```zsh
//! cargo regress                 # every cell; exits 1 when one is over its limit
//! cargo regress diff view       # the cells whose name has one of the words
//! cargo regress --save [WORD…]  # what they take now becomes the baseline
//! ```
//!
//! Counts, not times: they hold while other jobs run, so no quiet machine is needed, and a few
//! percent show in one run. What they can't show, a cache miss, a wait or the work of several
//! CPUs (it keeps to one, for its counts to repeat), is B2's to find (`bench/b2`), as are a print's
//! peak and how ada fares beside other viewers. The inputs are made here, so the counts hang on
//! nothing but the code, the compiler and the CPU's features; the baseline names the latter two.
//! Instructions need Linux and `perf_event_paranoid` ≤ 2; without them only the heap is read.
//!
//! A change made for speed or memory adds the cell that would have shown its loss, where none does
//! yet: the smallest input that shows it, a few tens of ms at most, for the whole run to stay at
//! seconds.

use std::alloc::{GlobalAlloc, Layout as Mem, System};
use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::path::Path;
use std::process::ExitCode;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};
use std::time::Instant;
use std::{env, fs, hint, io};

use ada::app::{AT_ONCE, Cmd, Computed, Config, Cursor, Dir, Msg, ScrollBy, Size, State, update};
use ada::config::Underline;
use ada::geom::{Rect, Size as Cells};
use ada::grid::{Carry, Grid, Screen};
use ada::images::{self, Encoded, Encoder, ImageKey, Proto};
use ada::layout::{LayoutParams, LineNumbers};
use ada::links::Resolved;
use ada::sixel::{Dither, Indexed, MAX_COLORS};
use ada::style::Color;
use ada::text::{Tail, Text};
use ada::theme::Theme;
use ada::{filetype::FileType, hexview, print, ui};
use counter::{Counter, made_on};
use image::{DynamicImage, Rgb, RgbImage};

#[path = "common/counter.rs"]
mod counter;

/// Each cell runs this often, and its fewest instructions and bytes count: a hash map's seed and an
/// interrupt move a run by a little.
const ROUNDS: usize = 5;
/// Over the baseline by this share and by this much is a regression.
const LIMIT: f64 = 0.05;
const FEWEST: u64 = 2_000;
const LEAST: u64 = 4 << 10;

const BASELINE: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/bench/regress.tsv");

/// The system's allocator, counting.
struct Counting;
static LIVE: AtomicUsize = AtomicUsize::new(0);
static PEAK: AtomicUsize = AtomicUsize::new(0);

impl Counting {
    fn grew(n: usize) {
        PEAK.fetch_max(LIVE.fetch_add(n, Relaxed) + n, Relaxed);
    }
}

// SAFETY: every call is passed on to `System` as it came
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, l: Mem) -> *mut u8 {
        Self::grew(l.size());
        unsafe { System.alloc(l) }
    }
    unsafe fn alloc_zeroed(&self, l: Mem) -> *mut u8 {
        Self::grew(l.size());
        unsafe { System.alloc_zeroed(l) }
    }
    unsafe fn dealloc(&self, p: *mut u8, l: Mem) {
        LIVE.fetch_sub(l.size(), Relaxed);
        unsafe { System.dealloc(p, l) }
    }
    unsafe fn realloc(&self, p: *mut u8, l: Mem, n: usize) -> *mut u8 {
        LIVE.fetch_sub(l.size(), Relaxed);
        Self::grew(n);
        unsafe { System.realloc(p, l, n) }
    }
}

#[global_allocator]
static ALLOC: Counting = Counting;

/// What a cell takes: instructions, where they can be counted, and the bytes its heap grew by at
/// its peak, where that repeats.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Cost {
    instructions: Option<u64>,
    peak: Option<u64>,
}

impl Cost {
    /// The least of both.
    fn min(self, other: Cost) -> Cost {
        let least = |a: Option<u64>, b: Option<u64>| a.into_iter().chain(b).min();
        Cost {
            instructions: least(self.instructions, other.instructions),
            peak: least(self.peak, other.peak),
        }
    }
}

struct Bench {
    counter: Option<Counter>,
    words: Vec<String>,
    /// Whether the heap's peak counts: not a print's, which highlights on a second thread even on
    /// one CPU, and whose peak hangs on how far that is ahead (407 or 839 KiB, the same diff).
    heap: bool,
    cells: Vec<(String, Cost)>,
}

impl Bench {
    fn takes(&self, name: &str) -> bool {
        self.words.is_empty() || self.words.iter().any(|w| name.contains(w.as_str()))
    }

    /// Run `run` as the cell `name`, if it's wanted; `ready` before each round isn't counted.
    fn cell<S>(
        &mut self,
        name: &str,
        on: &mut S,
        ready: impl FnMut(&mut S),
        run: impl FnMut(&mut S),
    ) {
        self.rounds(ROUNDS, name, on, ready, run);
    }

    /// Run `run`, what a process does once and keeps, as the cell `name`: before any cell that needs it.
    fn first(&mut self, name: &str, mut run: impl FnMut()) {
        self.rounds(1, name, &mut (), |()| (), |()| run());
    }

    fn rounds<S>(
        &mut self,
        rounds: usize,
        name: &str,
        on: &mut S,
        mut ready: impl FnMut(&mut S),
        mut run: impl FnMut(&mut S),
    ) {
        if !self.takes(name) {
            return;
        }
        let mut best: Option<Cost> = None;
        for _ in 0..rounds {
            ready(on);
            let live = LIVE.load(Relaxed);
            PEAK.store(live, Relaxed);
            let from = self.counter.as_ref().map(Counter::read);
            run(on);
            let to = self.counter.as_ref().map(Counter::read);
            let cost = Cost {
                peak: (self.heap).then(|| (PEAK.load(Relaxed) - live) as u64),
                instructions: from.zip(to).map(|(from, to)| to - from),
            };
            best = Some(best.map_or(cost, |b| b.min(cost)));
        }
        self.cells.extend(best.map(|cost| (name.to_owned(), cost)));
    }
}

/// The viewer without its terminal: a message's `update`, then its frame.
struct Viewer {
    state: State,
    screen: Screen<io::Sink>,
}

const SIZE: Size = Size { w: 120, h: 40 };

impl Viewer {
    fn new() -> Self {
        let mut state = State::new(Theme::builtin(), Config::default());
        update(&mut state, Msg::Init { size: SIZE });
        let screen = Screen::new(io::sink(), Cells::new(SIZE.w, SIZE.h));
        Self { state, screen }
    }

    fn key(&mut self, msg: Msg) -> Vec<Cmd> {
        let cmds = update(&mut self.state, msg);
        let state = &self.state;
        self.screen.draw(|g| ui::view(state, g)).expect("a frame");
        cmds
    }

    /// `text` loaded as the file `path`, and its frame.
    fn load(&mut self, path: &str, text: &Text) -> Vec<Cmd> {
        self.key(Msg::DocLoaded {
            path: path.into(),
            mtime: None,
            text: text.clone(),
            vault: ada::doc::Vault::None,
            embeds: Default::default(),
            doc: Computed(None),
        })
    }

    /// `text` open as the file `path`, its code highlighted and its links resolved.
    fn on(path: &str, text: &Text) -> Self {
        let mut v = Self::new();
        let cmds = v.load(path, text);
        v.settle(cmds);
        v
    }

    fn settle(&mut self, cmds: Vec<Cmd>) {
        for cmd in cmds {
            let msg = match cmd {
                Cmd::Highlight(job) => job.run(),
                Cmd::ResolveLinks {
                    doc_gen,
                    from,
                    targets,
                    ..
                } => {
                    let found = |i| Resolved::Found(format!("n{i}.md").into());
                    Msg::LinksResolved {
                        doc_gen,
                        from,
                        resolved: (0..targets.len()).map(found).collect(),
                    }
                }
                _ => continue,
            };
            self.key(msg);
        }
    }

    /// To the middle of the document, nothing open or focused.
    fn middle(&mut self) {
        self.state.focus = None;
        self.state.search = None;
        self.state.outline = None;
        self.state.scroll = self.state.max_scroll() / 2;
        self.key(Msg::HelpClose);
    }
}

fn scroll(rows: i32) -> Msg {
    Msg::Scroll {
        by: ScrollBy::Rows(rows),
    }
}

fn search(pattern: &str) -> Msg {
    Msg::SearchInput {
        pattern: pattern.into(),
        cursor: Cursor::END,
    }
}

fn filter(text: &str) -> Msg {
    Msg::OutlineFilter {
        text: text.into(),
        cursor: Cursor::END,
    }
}

const NEXT: Dir = Dir::Next;

/// `n` words of a small vocabulary, the same for the same `seed`.
fn words(seed: usize, n: usize) -> String {
    const WORDS: [&str; 16] = [
        "the", "layout", "of", "a", "row", "keeps", "its", "spans", "and", "text", "as", "they",
        "were", "measured", "in", "columns",
    ];
    let mut at = seed.wrapping_mul(2_654_435_761) | 1;
    let mut word = || {
        at = at.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1);
        WORDS[at >> 40 & 15]
    };
    let mut out = word().to_owned();
    for _ in 1..n {
        out.push(' ');
        out.push_str(word());
    }
    out
}

/// A note of `sections`, ~1.5 KB each: prose with marks and links, a list, a table and code.
fn note(sections: usize) -> String {
    let mut s = String::from("# A note\n\n");
    for i in 0..sections {
        let w = |k: usize, n| words(i * 31 + k, n);
        write!(
            s,
            "## Section {i} on {}\n\n{} **{}** `{}` {} [{}](n{}.md#part) {}.\n\n- {}\n- {}\n  - {}\n\n\
             | {} | {} |\n|---|---:|\n| {} | {i} |\n| {} | {} |\n\n```rust\nfn f{i}(x: u32) -> u32 {{\n    \
             // {}\n    x + {i}\n}}\n```\n\n{}\n\n",
            w(0, 3), w(1, 40), w(2, 3), w(3, 2), w(4, 20), w(5, 3), i % 50, w(6, 30), w(7, 12),
            w(8, 18), w(9, 9), w(10, 2), w(11, 1), w(12, 6), w(13, 4), i * 7, w(14, 7), w(15, 60),
        )
        .expect("a string");
    }
    s
}

/// `git log -p` of `commits`, two files each.
fn log_p(commits: usize) -> String {
    let mut s = String::new();
    for i in 0..commits {
        let subject = words(i, 6);
        write!(
            s,
            "commit {:040x}\nAuthor: A <a@b.c>\nDate:   Tue Dec 23 10:00:00 2026 +0100\n\n    {subject}\n\n",
            i as u128 * 0x9e37_79b9_7f4a_7c15 + 1
        )
        .expect("a string");
        for f in 0..2 {
            let path = format!("src/m{}/f{}.rs", i % 40, i * 2 + f);
            write!(
                s,
                "diff --git a/{path} b/{path}\nindex 1234567..89abcde 100644\n--- a/{path}\n+++ b/{path}\n\
                 @@ -{0},5 +{0},5 @@ fn f() {{\n let a = {i};\n-let b = \"{1}\";\n+let b = \"{2}\";\n \
                 let c = a + b;\n }}\n",
                i + 10,
                words(i + f, 5),
                words(i + f + 1, 5),
            )
            .expect("a string");
        }
    }
    s
}

/// A Rust file of `n` functions with their comments.
fn code(n: usize) -> String {
    let mut s = String::new();
    for i in 0..n {
        write!(
            s,
            "/// {}.\npub fn f{i}(x: &str, n: usize) -> Option<usize> {{\n    let at = x.find(\"{}\")?;\n    \
             if at > {i} {{ return None; }}\n    Some(at + n * 0x{i:x}) // {}\n}}\n\n",
            words(i, 9),
            words(i + 1, 2),
            words(i + 2, 4)
        )
        .expect("a string");
    }
    s
}

fn log(lines: usize) -> String {
    let line = |i: usize| {
        let level = ["INFO", "WARN", "DEBUG", "ERROR"][i * 7 % 4];
        format!(
            "2026-12-23T10:{:02}:{:02}.{:03}Z {level} worker[{}]: {} id={i}\n",
            i / 60 % 60,
            i % 60,
            i % 1000,
            i % 16,
            words(i, 8)
        )
    };
    (0..lines).map(line).collect()
}

/// CBOR: an array of `n` records, a map of four each.
fn records(n: u32) -> Vec<u8> {
    let mut out = vec![0x9a];
    out.extend(n.to_be_bytes());
    for i in 0..n {
        out.extend(b"\xa4\x62id\x1a");
        out.extend((i + 100_000).to_be_bytes());
        out.extend(b"\x64name\x69sensor-");
        out.extend(format!("{:02}", i % 100).bytes());
        out.extend(b"\x64temp\xfa");
        out.extend((20.0 + (i % 77) as f32 / 8.0).to_be_bytes());
        out.extend(b"\x62ok\xf5");
    }
    out
}

/// Piped code told by its lines, whose signals compile once a run (PRN-021): the first cell, as any
/// sniff before it would have compiled them.
fn sniffs(b: &mut Bench) {
    let text = code(40);
    b.first("piped code, 8 KB: its type", || {
        let filetype = FileType::of(Path::new("-"), &text);
        assert_eq!(filetype, FileType::Text { lang: Some("Rust") });
    });
}

fn notes(b: &mut Bench) {
    let small: Text = note(10).into();
    b.cell(
        "note, 12 KB: open",
        &mut (),
        |()| (),
        |()| {
            Viewer::new().load("a.md", &small);
        },
    );
    let text = note(820);
    let edited: Text = text
        .replacen("Section 400 on", "Section 400, edited, on", 1)
        .into();
    let text: Text = text.into();
    b.cell(
        "note, 1 MB: open",
        &mut (),
        |()| (),
        |()| {
            Viewer::new().load("a.md", &text);
        },
    );
    let v = &mut Viewer::on("a.md", &text);
    b.cell("note, 1 MB: a page", v, Viewer::middle, |v| {
        v.key(Msg::Scroll {
            by: ScrollBy::Page(NEXT),
        });
    });
    let size = |w| Msg::Resize {
        size: Size { w, h: SIZE.h },
    };
    // by two other widths, as the layout before the last is kept
    let narrow = |v: &mut Viewer| {
        v.key(size(90));
        v.key(size(100));
    };
    b.cell("note, 1 MB: resize", v, narrow, |v| {
        v.key(size(SIZE.w));
    });
    v.key(size(SIZE.w));
    let searching = |v: &mut Viewer| {
        v.middle();
        v.key(Msg::SearchOpen);
        v.key(search("measure"));
    };
    b.cell("note, 1 MB: search", v, searching, |v| {
        v.key(search("measured"));
    });
    v.key(Msg::SearchCancel);
    let listing = |v: &mut Viewer| {
        v.middle();
        v.key(Msg::OpenOutline);
    };
    b.cell("note, 1 MB: a move in o", v, listing, |v| {
        v.key(Msg::OutlineMove { by: 1 });
    });
    b.cell("note, 1 MB: l", v, Viewer::middle, |v| {
        v.key(Msg::OpenLinks);
    });
    // one line changed (RLD-004), then as it was
    let as_was = |v: &mut Viewer| {
        v.middle();
        v.load("a.md", &text);
    };
    b.cell("note, 1 MB: reload", v, as_was, |v| {
        v.load("a.md", &edited);
    });
    // a link followed, and back (RLD-007)
    let mut v = Viewer::on("a.md", &small);
    v.key(Msg::FocusLink { dir: NEXT });
    let followed = v.key(Msg::Follow);
    assert!(!followed.is_empty(), "the link leads to a note");
    let next: Text = note(9).into();
    v.load("n0.md", &next);
    let on = |v: &Viewer, path: &str| {
        let doc = v.state.doc.as_ref().expect("a document");
        assert_eq!(doc.source, path.into());
    };
    on(&v, "n0.md");
    b.cell(
        "note, 12 KB: back and forward",
        &mut v,
        |_| (),
        |v| {
            v.key(Msg::Back);
            on(v, "a.md");
            v.load("a.md", &small);
            v.key(Msg::Forward);
            v.load("n0.md", &next);
        },
    );
}

/// A note of 15,000 links (TRM-008).
fn hub(b: &mut Bench) {
    let text: String = (0..15_000)
        .map(|i| format!("- [note {i}](n{i}.md)\n"))
        .collect();
    let v = &mut Viewer::on("hub.md", &text.into());
    b.cell("hub, 15,000 links: Tab", v, Viewer::middle, |v| {
        v.key(Msg::FocusLink { dir: NEXT });
    });
    let focused = |v: &mut Viewer| {
        v.middle();
        v.key(Msg::FocusLink { dir: NEXT });
        assert!(v.state.visible_focus().is_some());
    };
    b.cell("hub, 15,000 links: a line, one focused", v, focused, |v| {
        v.key(scroll(-1));
    });
}

/// `git log -p`, 2,300 commits of two files each (PGR-017).
fn diffs(b: &mut Bench) {
    let text: Text = log_p(2_300).into();
    b.cell(
        "diff, 1.5 MB: open",
        &mut (),
        |()| (),
        |()| {
            Viewer::new().load("a.diff", &text);
        },
    );
    // its lines are lexed as they're painted, and the worker isn't asked (HL-026)
    no_jobs("a.diff", &text);
    let end = |v: &mut Option<Viewer>| {
        v.as_mut().expect("a viewer").key(Msg::Scroll {
            by: ScrollBy::Bottom,
        });
    };
    // the first time, all of it is looked through for what its last files' lines are read by
    let fresh = |v: &mut Option<Viewer>| *v = Some(Viewer::on("a.diff", &text));
    b.cell("diff, 1.5 MB: the end, first", &mut None, fresh, end);
    let v = &mut Viewer::on("a.diff", &text);
    paging(b, "diff, 1.5 MB", v);
    // the first reads the files
    v.key(Msg::SearchNext { dir: NEXT });
    b.cell("diff, 1.5 MB: n", v, Viewer::middle, |v| {
        let from = v.state.scroll;
        v.key(Msg::SearchNext { dir: NEXT });
        assert!(v.state.scroll > from);
    });
    let listing = |v: &mut Viewer| {
        v.middle();
        v.key(Msg::OpenOutline);
    };
    b.cell("diff, 1.5 MB: a move in o", v, listing, |v| {
        v.key(Msg::OutlineMove { by: 1 });
    });
    b.cell("diff, 1.5 MB: a filter in o", v, listing, |v| {
        v.key(filter("src m7"));
    });
    // a pipe that grows (PGR-013)
    let more: Text = log_p(2).into();
    let piped = |v: &mut Option<Viewer>| *v = Some(Viewer::on("-", &text));
    b.cell("diff, 1.5 MB: 20 lines more", &mut None, piped, |v| {
        let v = v.as_mut().expect("a viewer");
        v.key(Msg::Appended {
            path: "-".into(),
            from: text.len() as u64,
            more: Tail {
                text: more.clone(),
                from: 0,
            },
        });
        let grown = v.state.doc.as_ref().expect("a document").text.len();
        assert_eq!(grown, text.len() + more.len());
    });
    // the next ones, where their links lead too: the files the lines before them name aren't looked for
    // again (PGR-015)
    let grow = |v: &mut Viewer, more: &str| {
        let from = v.state.doc.as_ref().expect("a document").text.len() as u64;
        let more = Tail {
            text: more.into(),
            from: 0,
        };
        let mut cmds = v.key(Msg::Appended {
            path: "-".into(),
            from,
            more,
        });
        cmds.retain(|c| matches!(c, Cmd::ResolveLinks { .. }));
        assert_eq!(cmds.len(), 1, "a file named first");
        v.settle(cmds);
    };
    let new = |dir: &str| log_p(2).replace("src/", dir);
    let grown = |v: &mut Option<Viewer>| {
        let mut piped = Viewer::on("-", &text);
        grow(&mut piped, &new("one/"));
        *v = Some(piped);
    };
    let more = new("two/");
    b.cell(
        "diff, 1.5 MB: 20 more, their links",
        &mut None,
        grown,
        |v| {
            grow(v.as_mut().expect("a viewer"), &more);
        },
    );
}

/// Sequence diagrams: one of 400 messages, drawn, and one too big for its name, shown as its source
/// without a canvas for it first (SEC-002).
fn diagrams(b: &mut Bench) {
    let sequence = |name: &str, messages: usize| -> Text {
        let mut s = format!("```mermaid\nsequenceDiagram\nparticipant A as {name}\n");
        for i in 0..messages {
            let (from, to) = [("A", "B"), ("B", "C"), ("C", "A")][i % 3];
            writeln!(s, "{from}->>{to}: {}", words(i, 4)).expect("a string");
        }
        s.push_str("```\n");
        s.into()
    };
    let drawn = sequence("Ada", 400);
    let too_big = sequence(&"a".repeat(20_000), 400);
    for (name, text) in [("drawn", &drawn), ("too big", &too_big)] {
        b.cell(
            &format!("diagram of 400 messages, {name}: open"),
            &mut (),
            |()| (),
            |()| {
                Viewer::new().load("a.md", text);
            },
        );
    }
}

/// A sixel image of 640×480 pixels, 24 rows of cells: its first paint and what the worker writes for
/// it, then a scroll past it a row at a time, whose cuts write the bands they show once (IMG-014).
fn images(b: &mut Bench) {
    const CELL: u32 = 20;
    let source = DynamicImage::ImageRgb8(RgbImage::from_fn(640, 480, |x, y| {
        let wave = (x * y / 97) as u8 & 63;
        Rgb([(x / 3) as u8, (y / 2) as u8, wave * 4])
    }));
    let new = || Indexed::new(&source, MAX_COLORS, Dither::None);
    let mut out = Vec::with_capacity(4 << 20);
    let mut shown = |image: &Indexed, row: u32| {
        out.clear();
        image.encode(row * CELL..480, 640, &mut out);
        hint::black_box(&out);
    };
    let image = &mut new();
    b.cell(
        "sixel image, 640×480: shown",
        image,
        |image| *image = new(),
        |image| {
            image.prepare();
            shown(image, 0);
        },
    );
    let ready = |image: &mut Indexed| {
        *image = new();
        image.prepare();
    };
    b.cell(
        "sixel image, 640×480: scrolled past",
        image,
        ready,
        |image| {
            for row in 1..480 / CELL {
                shown(image, row);
            }
        },
    );
    // a kitty image of 24 rows and 64 columns, scrolled past a line at a time: its placeholders move
    // with their rows, and only the row that comes in is written (O-029)
    let kitty = |screen: &mut Screen<io::Sink>, top: u16| {
        let paint = |g: &mut Grid| {
            g.set_scroll(Rect::new(0, 0, SIZE.w, SIZE.h - 1), u32::from(top));
            for (y, row) in (0..SIZE.h - 1).zip(top..24) {
                for x in 0..64 {
                    g.placeholder((x, y), (row, x), Color::rgb(0, 0, 9));
                }
            }
        };
        screen.draw(paint).expect("a frame");
    };
    let screen = &mut Screen::new(io::sink(), Cells::new(SIZE.w, SIZE.h));
    b.cell(
        "kitty image, 24 rows: scrolled past",
        screen,
        |screen| kitty(screen, 0),
        |screen| {
            for top in 1..24 {
                kitty(screen, top);
            }
        },
    );
    // the sixel image again, its rows scrolled in from under the screen a line at a time in a terminal
    // that moves its pixels with them: each frame writes the row that came in, once (O-029)
    let path = env::temp_dir().join(format!("ada-regress-{}.png", std::process::id()));
    source.save(&path).expect("a PNG");
    let key = ImageKey {
        path: path.clone(),
        mtime: None,
        size: Cells::new(64, 24),
    };
    let encoder = Encoder::new(Proto::Sixel, Cells::new(10, CELL as u16));
    let new = || images::encode(&encoder, &key).expect("an image");
    let sixel = |screen: &mut Screen<io::Sink>, image: &Encoded, top: u16| {
        let list = Rect::new(0, 0, SIZE.w, SIZE.h - 1);
        let paint = |g: &mut Grid| {
            g.set_scroll(list, u32::from(top));
            images::render(image, g, list, 0, i32::from(list.height) - i32::from(top));
        };
        screen.draw(paint).expect("a frame");
    };
    screen.set_carry(Carry::Yes);
    b.cell(
        "sixel image, 24 rows: scrolled in",
        &mut (screen, new()),
        |(screen, image)| {
            *image = new();
            sixel(screen, image, 0);
        },
        |(screen, image)| {
            for top in 1..=24 {
                sixel(screen, image, top);
            }
        },
    );
    fs::remove_file(&path).expect("the PNG");
}

/// The highlighting a load of `text` as `path` asks for.
fn jobs_of(path: &str, text: &Text) -> Vec<Cmd> {
    let mut cmds = Viewer::new().load(path, text);
    cmds.retain(|c| matches!(c, Cmd::Highlight(_)));
    assert!(!cmds.is_empty(), "{path} has nothing to highlight");
    cmds
}

fn run(cmd: Cmd) {
    if let Cmd::Highlight(job) = cmd {
        hint::black_box(job.run());
    }
}

/// A source file.
fn sources(b: &mut Bench) {
    let text: Text = code(1_380).into();
    b.cell(
        "code, 300 KB: open",
        &mut (),
        |()| (),
        |()| {
            Viewer::new().load("a.rs", &text);
        },
    );
    b.cell(
        "code, 300 KB: highlight",
        &mut Vec::new(),
        |jobs| {
            *jobs = jobs_of("a.rs", &text);
        },
        |jobs| {
            jobs.drain(..).for_each(run);
        },
    );
    // the first `o` lexes the file for its definitions (FEAT-034)
    let fresh = |v: &mut Option<Viewer>| *v = Some(Viewer::on("a.rs", &text));
    b.cell("code, 300 KB: o", &mut None, fresh, |v| {
        v.as_mut().expect("a viewer").key(Msg::OpenOutline);
    });
    // every tenth line changed (LAY-026)
    let hunks: String = (1..900)
        .map(|i| format!("@@ -{0} +{0} @@\n-a\n+b\n", i * 10))
        .collect();
    let v = &mut Viewer::on("a.rs", &text);
    let diff: Arc<str> = hunks.into();
    v.key(Msg::GitDiff {
        doc_gen: v.state.doc.as_ref().expect("a document").generation,
        untracked: false,
        total: diff.clone(),
        unstaged: diff,
    });
    b.cell("code, 300 KB: the next change", v, Viewer::middle, |v| {
        let from = v.state.scroll;
        v.key(Msg::JumpChange { dir: NEXT });
        assert!(v.state.scroll > from);
    });
}

fn logs(b: &mut Bench) {
    let text: Text = log(22_400).into();
    b.cell(
        "log, 2 MB: open",
        &mut (),
        |()| (),
        |()| {
            Viewer::new().load("a.log", &text);
        },
    );
    // its lines are lexed as they're painted, and the worker isn't asked (HL-014)
    no_jobs("a.log", &text);
    let v = &mut Viewer::on("a.log", &text);
    paging(b, "log, 2 MB", v);
    let searching = |v: &mut Viewer| {
        v.middle();
        v.key(Msg::SearchOpen);
        v.key(search("ERRO"));
    };
    b.cell("log, 2 MB: search", v, searching, |v| {
        v.key(search("ERROR"));
    });
    v.key(Msg::SearchCancel);
    // it names no definition, and isn't lexed for any (HL-015)
    let fresh = |v: &mut Option<Viewer>| *v = Some(Viewer::on("a.log", &text));
    b.cell("log, 2 MB: o", &mut None, fresh, |v| {
        v.as_mut().expect("a viewer").key(Msg::OpenOutline);
    });
    b.cell("log, 2 MB: the end", v, Viewer::middle, |v| {
        v.key(Msg::Scroll {
            by: ScrollBy::Bottom,
        });
    });
    // each of its lines is sought from the last one (FEAT-049)
    let selecting = |v: &mut Viewer| {
        v.key(Msg::Scroll { by: ScrollBy::Top });
        let (col, row) = (0, 0);
        v.key(Msg::Press { col, row, count: 1 });
        v.key(Msg::Drag { col: 1, row: 1 });
        v.key(Msg::Scroll {
            by: ScrollBy::Bottom,
        });
        v.key(Msg::Drag { col: 9, row: 9 });
        v.key(Msg::Release);
    };
    b.cell("log, 2 MB: copy it", v, selecting, |v| {
        v.key(Msg::Yank);
    });
}

/// JSON a record a line, lexed as a log is (HL-026).
fn json(b: &mut Bench) {
    let mut text = String::new();
    for i in 0..18_000 {
        let name = words(i, 3);
        writeln!(
            text,
            "{{\"id\": {i}, \"name\": \"{name}\", \"tags\": [\"a\", null], \"score\": {i}.5e3, \"ok\": true}}"
        )
        .expect("a string");
    }
    let text: Text = text.into();
    b.cell(
        "JSON, 2 MB: open",
        &mut (),
        |()| (),
        |()| {
            Viewer::new().load("a.json", &text);
        },
    );
    no_jobs("a.json", &text);
    paging(b, "JSON, 2 MB", &mut Viewer::on("a.json", &text));
}

/// The worker has nothing to highlight of `text`: its lines are lexed as they're painted.
fn no_jobs(path: &str, text: &Text) {
    let mut cmds = Viewer::new().load(path, text);
    cmds.retain(|c| matches!(c, Cmd::Highlight(_)));
    assert!(cmds.is_empty(), "{path} is lexed whole");
}

/// To lines of `v` not shown before, which are lexed for the frame, and to one such.
fn paging(b: &mut Bench, name: &str, v: &mut Viewer) {
    let mut from = 0;
    let mut elsewhere = |v: &mut Viewer| {
        v.middle();
        from += 200;
        v.key(scroll(from));
    };
    b.cell(&format!("{name}: a page down"), v, &mut elsewhere, |v| {
        v.key(scroll(39));
    });
    b.cell(&format!("{name}: a line down"), v, &mut elsewhere, |v| {
        v.key(scroll(1));
    });
}

/// What can be decoded underlined (ACT-042): the event loop's look at the lines that came into view, once their
/// frame is out, and the frame that shows it. A line's looks at that one line.
fn underlined(b: &mut Bench) {
    // base64 of JSON on every fifth line
    let token = "eyJ1c2VyIjoiYWRhIiwicm9sZXMiOlsiYWRtaW4iLCJjYXQiXSwiZXhwIjoxNzk4NzAwMDAwfQ==";
    let mut encoded = String::new();
    for (i, line) in log(20_000).lines().enumerate() {
        encoded.push_str(line);
        if i % 5 == 0 {
            write!(encoded, " token={token}").expect("a string");
        }
        encoded.push('\n');
    }
    for (name, path, text) in [
        ("log, 2 MB, underlined", "a.log", encoded),
        ("note, 1 MB, underlined", "a.md", note(1_000)),
    ] {
        let v = &mut Viewer::on(path, &text.into());
        v.state.config.underline = Underline::Encoded;
        let look = |v: &mut Viewer| {
            assert!(v.state.find_decodable(AT_ONCE).is_none(), "looked at here");
            let state = &v.state;
            v.screen.draw(|g| ui::view(state, g)).expect("a frame");
        };
        let mut from = 0;
        let mut elsewhere = |v: &mut Viewer| {
            v.middle();
            from += 200;
            v.key(scroll(from));
            look(v);
        };
        for (what, rows) in [("a page down", 39), ("a line down", 1)] {
            b.cell(&format!("{name}: {what}"), v, &mut elsewhere, |v| {
                v.key(scroll(rows));
                look(v);
            });
        }
    }
}

/// `ada-hex`'s view of CBOR (ACT-006).
fn views(b: &mut Bench) {
    // what each start asks of a file before anything else; a note's answer is `is_binary`'s
    let text = note(10);
    b.cell(
        "note, 12 KB: whether it's a view",
        &mut (),
        |()| (),
        |()| {
            let view = hexview::takes(Path::new("a.md"), text.as_bytes(), None);
            assert!(!hint::black_box(view), "a note");
        },
    );
    let bytes = records(4_000);
    let show = || {
        let mut out = Vec::new();
        let mut sink = ada_hex::view::Writer::new(&mut out);
        ada_hex::show("a.cbor", &bytes[..], None, &mut sink).expect("a view");
        drop(sink);
        out
    };
    b.cell(
        "view of 4,000 records: written",
        &mut (),
        |()| (),
        |()| {
            hint::black_box(show());
        },
    );
    let text: Text = String::from_utf8(show()).expect("a view is text").into();
    b.cell(
        "view of 4,000 records: open",
        &mut (),
        |()| (),
        |()| {
            Viewer::new().load("a.cbor", &text);
        },
    );
    let v = &mut Viewer::on("a.cbor", &text);
    assert!(v.state.doc.as_ref().expect("a document").is_view());
    b.cell("view of 4,000 records: Tab", v, Viewer::middle, |v| {
        v.key(Msg::FocusLink { dir: NEXT });
    });
    let focused = |v: &mut Viewer| {
        v.middle();
        v.key(Msg::FocusLink { dir: NEXT });
    };
    b.cell(
        "view of 4,000 records: a line, one focused",
        v,
        focused,
        |v| {
            v.key(scroll(-1));
        },
    );
    let listing = |v: &mut Viewer| {
        v.middle();
        v.key(Msg::OpenOutline);
    };
    b.cell("view of 4,000 records: a move in o", v, listing, |v| {
        v.key(Msg::OutlineMove { by: 1 });
    });
    b.cell("view of 4,000 records: l", v, Viewer::middle, |v| {
        v.key(Msg::OpenLinks);
    });
}

/// `ada -p`, from the text on.
fn prints(b: &mut Bench) {
    let theme = Theme::builtin();
    let params = LayoutParams {
        width: 100,
        max_width: None,
        table_mode: Default::default(),
        code_wrap: true,
        code_labels: false,
        bare: true,
        line_numbers: LineNumbers::Off,
        glyphs_gen: theme.glyphs.generation(),
        properties: Default::default(),
        images: None,
    };
    let mut print = |name: &str, path: &str, text: &dyn Fn() -> String| {
        if !b.takes(name) {
            return;
        }
        let text: Text = text().into();
        let path = Path::new(path);
        b.cell(
            name,
            &mut (),
            |()| (),
            |()| {
                let filetype = FileType::of(path, &text);
                let doc =
                    filetype.parse_shared(path, &text, Default::default(), &Default::default());
                print::write(
                    &doc,
                    &theme,
                    params,
                    print::Options::default(),
                    &mut io::sink(),
                )
                .expect("a print");
            },
        );
    };
    print("print: a note, 12 KB", "a.md", &|| note(10));
    print("print: a note, 1 MB", "a.md", &|| note(820));
    print("print: code, 300 KB", "a.rs", &|| code(1_380));
    print("print: a diff, 300 KB", "a.diff", &|| log_p(460));
    // the host's string isn't read to its end again for each of the SQL's (X-254)
    print("print: an INSERT in PHP, 150 KB a line", "a.php", &|| {
        let rows = "('abcdef', 'ghi'), ".repeat(8_000);
        format!("<?php\n$db->exec(\"INSERT INTO t (a, b) VALUES {rows}('x', 'y')\");\n")
    });
    // a line cut by graphemes (LAY-029)
    print("print: a log with emoji, 300 KB", "a.log", &|| {
        let line = "2026-01-01 12:00:00 INFO ⚠️ 進捗 request served 👍🏽 in 12 ms from the cache of café 9\n";
        line.repeat(3_000)
    });
    // git's own colors (PGR-014)
    let colored = || {
        let color = |(i, l): (usize, &str)| format!("\x1b[{}m{l}\x1b[m\n", 31 + i % 6);
        log(3_400).lines().enumerate().map(color).collect()
    };
    print("print: colored text, 300 KB", "-", &colored);
    print("print: a man page, struck over, 300 KB", "-", &man_page);
    // both a piece at a time, as piped ones of 1 MiB and up print (PRN-014)
    let mut stream = |name: &str, filetype: FileType, text: &dyn Fn() -> String| {
        let FileType::Text { lang } = filetype else {
            unreachable!("a file of lines");
        };
        if !b.takes(name) {
            return;
        }
        let text = text();
        // as `print::stream::start` cuts them
        let limits = print::stream::Limits {
            piece: match filetype {
                FileType::ANSI => 64 << 10,
                _ => 128 << 10,
            },
            lines: 1024,
        };
        b.cell(
            name,
            &mut (),
            |()| (),
            |()| {
                let (bytes, out) = (text.as_bytes(), &mut io::sink());
                print::stream::write_bytes(bytes, lang, 0, limits, &theme, params, out)
                    .expect("a print");
            },
        );
    };
    stream(
        "print: colored text, 300 KB, streamed",
        FileType::ANSI,
        &colored,
    );
    stream(
        "print: a man page, 300 KB, streamed",
        FileType::MANPAGE,
        &man_page,
    );
    // fzf's previews of a note, as `main` reads them: only as far as the rows go (PRN-010, PRN-013)
    let mut preview = |name: &str, line: Option<u32>, pattern: Option<&str>| {
        if !b.takes(name) {
            return;
        }
        let text: Text = note(820).into();
        let matches = pattern.map(|p| ada::search::compile(p).expect("a pattern"));
        let opts = print::Options {
            align: line,
            rows: Some(2_000),
            matches: matches.as_ref(),
            ..Default::default()
        };
        b.cell(
            name,
            &mut (),
            |()| (),
            |()| {
                let lines = line.unwrap_or(0) + 4_000;
                let (doc, _rest) = ada::doc::parse_head(&text, Default::default(), lines);
                let short = print::write_head(&doc, &theme, params, opts, &mut io::sink());
                assert_eq!(short.expect("a print"), None, "a head of enough rows");
            },
        );
    };
    preview("print: a note, 1 MB, a preview", None, None);
    preview(
        "print: a note, 1 MB, a preview at line 2,000",
        Some(2_000),
        None,
    );
    preview(
        "print: a note, 1 MB, a preview at line 2,000, matches",
        Some(2_000),
        Some("measured"),
    );
}

/// A man page, its bold struck over, as `man` writes it for a pager.
fn man_page() -> String {
    let bold = |s: &str| {
        s.chars()
            .fold(String::new(), |o, c| o + &format!("{c}\x08{c}"))
    };
    let mut s = String::from("ADA(1)      User Commands      ADA(1)\n\n");
    for i in 0..900 {
        writeln!(
            s,
            "{}\n       {}\n       {} {}\n",
            bold(&format!("PART {i}")),
            words(i, 10),
            bold("--flag"),
            words(i + 1, 30)
        )
        .expect("a string");
    }
    s + "\nada 1.5      December 2026      ADA(1)\n"
}

/// `ada` as `MANPAGER` (PGR-016).
fn man_pages(b: &mut Bench) {
    let text: Text = man_page().into();
    b.cell(
        "man page, struck over, 300 KB: open",
        &mut (),
        |()| (),
        |()| {
            Viewer::new().load("-", &text);
        },
    );
    let fresh = |v: &mut Option<Viewer>| *v = Some(Viewer::on("-", &text));
    b.cell("man page, struck over, 300 KB: o", &mut None, fresh, |v| {
        let v = v.as_mut().expect("a viewer");
        v.key(Msg::OpenOutline);
        assert_eq!(v.state.outline_entries().len(), 900);
    });
}

/// `bench/regress.tsv`: what it was made on, and each cell's cost.
fn read_baseline() -> (String, BTreeMap<String, Cost>) {
    let text = fs::read_to_string(BASELINE).unwrap_or_default();
    let on = text
        .lines()
        .find_map(|l| l.strip_prefix("# on "))
        .unwrap_or_default();
    let cost = |l: &str| {
        let mut fields = l.split('\t');
        let name = fields.next()?.to_owned();
        let instructions = fields.next()?.parse().ok();
        let peak = fields.next()?.parse().ok();
        Some((name, Cost { instructions, peak }))
    };
    (
        on.to_owned(),
        text.lines()
            .filter(|l| !l.starts_with('#'))
            .filter_map(cost)
            .collect(),
    )
}

fn save(cells: &BTreeMap<String, Cost>) -> io::Result<()> {
    let mut out = format!(
        "# What each cell of examples/regress.rs takes: its instructions and its heap's peak in bytes.\n\
         # Written by `cargo regress --save`.\n# on {}\n",
        made_on()
    );
    for (name, c) in cells {
        let (instructions, peak) = (or_dash(c.instructions), or_dash(c.peak));
        writeln!(out, "{name}\t{instructions}\t{peak}").expect("a string");
    }
    fs::write(BASELINE, out)
}

/// What wasn't counted is a dash.
fn or_dash(n: Option<impl ToString>) -> String {
    n.map_or("-".into(), |n| n.to_string())
}

/// How `now` stands against `was`: the share it changed by, and whether that is past the limit, up
/// (`Some(true)`) or down.
fn against(now: u64, was: u64, least: u64) -> (f64, Option<bool>) {
    let share = now as f64 / was.max(1) as f64 - 1.0;
    let far = share.abs() > LIMIT && now.abs_diff(was) > least;
    (share, far.then_some(now > was))
}

fn main() -> ExitCode {
    let mut words: Vec<String> = env::args().skip(1).collect();
    let saves = words.iter().any(|w| w == "--save");
    words.retain(|w| w != "--save");
    if let Some(flag) = words.iter().find(|w| w.starts_with('-')) {
        eprintln!("{flag}: unknown\nusage: cargo regress [--save] [WORD]...");
        return ExitCode::from(2);
    }
    counter::one_cpu();
    let start = Instant::now();
    let mut b = Bench {
        counter: Counter::new(),
        words,
        heap: true,
        cells: Vec::new(),
    };
    for group in [
        sniffs, notes, hub, diagrams, images, diffs, sources, logs, json, underlined, man_pages,
        views,
    ] {
        group(&mut b);
    }
    b.heap = false;
    prints(&mut b);
    let (on, mut baseline) = read_baseline();
    if b.counter.is_none() {
        println!("no instructions counted here (Linux, perf_event_paranoid ≤ 2): the heap alone\n");
    }
    if !baseline.is_empty() && on != made_on() {
        println!(
            "the baseline is from another setup: {on}\nthis one: {}\n",
            made_on()
        );
    }
    println!(
        "{:<44} {:>14} {:>8} {:>12} {:>8}",
        "cell", "instructions", "", "peak, KiB", ""
    );
    let (mut worse, mut better, mut new) = (0, 0, 0);
    for (name, now) in &b.cells {
        let was = baseline.get(name);
        let instructions = (now.instructions).zip(was.and_then(|w| w.instructions));
        let instructions = instructions.map(|(now, was)| against(now, was, FEWEST));
        let peak = now.peak.zip(was.and_then(|w| w.peak));
        let peak = peak.map(|(now, was)| against(now, was, LEAST));
        let sides = [instructions, peak];
        let up = sides.iter().flatten().any(|s| s.1 == Some(true));
        let down = sides.iter().flatten().any(|s| s.1 == Some(false));
        worse += u32::from(up);
        better += u32::from(down && !up);
        new += u32::from(was.is_none());
        let share =
            |s: Option<(f64, _)>| s.map_or(String::new(), |s| format!("{:+.1}%", s.0 * 100.0));
        let said = match (was, up, down) {
            (None, ..) => "new",
            (_, true, _) => "WORSE",
            (_, _, true) => "better",
            _ => "",
        };
        println!(
            "{name:<44} {:>14} {:>8} {:>12} {:>8}  {said}",
            or_dash(now.instructions),
            share(instructions),
            or_dash(now.peak.map(|n| format!("{:.1}", n as f64 / 1024.0))),
            share(peak),
        );
    }
    let gone: Vec<&String> = (baseline.keys())
        .filter(|name| b.takes(name) && !b.cells.iter().any(|(cell, _)| cell == *name))
        .collect();
    for name in &gone {
        println!("{name}: in the baseline, but no cell any more");
    }
    println!(
        "\n{} cells in {:.1} s: {worse} worse, {better} better, {new} new",
        b.cells.len(),
        start.elapsed().as_secs_f64()
    );
    if saves {
        if b.words.is_empty() {
            baseline.clear();
        }
        baseline.extend(b.cells);
        return match save(&baseline) {
            Ok(()) => {
                println!("saved in {BASELINE}");
                ExitCode::SUCCESS
            }
            Err(e) => {
                eprintln!("{BASELINE}: {e}");
                ExitCode::FAILURE
            }
        };
    }
    if better + new > 0 {
        println!("once it's meant to stay so: cargo regress --save");
    }
    match worse {
        0 => ExitCode::SUCCESS,
        _ => ExitCode::FAILURE,
    }
}
