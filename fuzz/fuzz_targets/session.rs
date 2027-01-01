//! Fuzz round 2 (plan P7): a whole session, scripted by the input. The input is a document
//! (`[len_lo, len_hi, ..len bytes]`), then bytes `arbitrary` turns into a terminal size, config,
//! and up to 64 intents. Commands run against a stub world: links resolve to the scratch file they
//! name, mostly, or to fuzz-chosen ones, git answers with fuzzed hunks, image probes report fuzzed
//! sizes, and every result waits in a queue until the script delivers it, so results can arrive
//! late, out of order, or after the document they were for is gone. Intents arrive directly or as
//! keys and mouse events through the default keymap (a drag selects text, and presses an op or a
//! few apart count as double and triple clicks), and `T` lists two extra themes with wide, empty
//! and ASCII glyphs. The document is markdown, code, config, a diff, plain text or an image, as its
//! name says, and links lead to code files at a `#L42` line. One read from `-` is typed by that
//! name, as `-l` types a pipe, and grows as stdin would, a few lines at a time when the script
//! says stdin grew, until it says stdin ended (FEAT-027). `S` and the settings popup (`F2`, `,`)
//! read a fuzzed config file, answered at once as the interactive loop does. The picker (`a`, a right
//! click) hears through the keymap what it has open, and what it views must be made from the text it
//! was picked in (ACT-002), but for a commit (ACT-005), which the stub world makes up; encoded bytes
//! (ACT-007) are shown as `ada-hex` writes their view, by its library. A document whose first byte is NUL
//! is one of that code's ([`marked`]): the view of the bytes after it, a log with them in base64, hex and
//! PEM, or a text that says it is a view. `ADA_FUZZ_VIEW=1` takes no other (`cover.zsh`'s `session:view`).
//! The config
//! file is never written: what `S` would write, and what the
//! popup's `s` writes, must read back with nothing left to save. Every step is painted, and the rows
//! kept on quit replay to the last frame. Nothing may panic. A `Graphics` intent sets the image encoder too, as the interactive loop does, so images
//! are drawn for kitty, sixel and iTerm2 as well as in half-blocks: a kitty placeholder must show
//! its image's row and column, by its diacritics or its left neighbor's, in the color of an image
//! the terminal was sent (CS-6). Drawn for those three, the scratch images nearly always decode, so
//! the check has placeholders to look at (F-11), and once the script runs out, links, probes and
//! decodes are answered as the real world would; `ADA_FUZZ_REACH=1` prints how far each input got.
//!
//! ```zsh
//! cargo +nightly fuzz run -s none -a session -- -dict=fuzz/markdown.dict -max_len=16384
//! # the share of a corpus that paints kitty placeholders
//! ADA_FUZZ_REACH=1 fuzz/target/x86_64-unknown-linux-gnu/release/session corpus/session/* 2>&1 |
//!     grep -c '^reach .*placed=[1-9]'
//! ```

#![no_main]

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::fs;
use std::io;
use std::num::NonZeroU16;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

use ada::app::{
    self, Cmd, Computed, Config, Cursor, Dir, Effects, Keymap, Msg, ScrollBy, Size, State,
};
use ada::config;
use ada::encoded::{self, Holds};
use ada::geom::Size as Cells;
use ada::grid::{Carry, Grid, Screen};
use ada::highlight;
use ada::images::{Encoder, Probe, Proto, Wire};
use ada::kitty;
use ada::layout::{LineNumbers, TableMode};
use ada::links::{LocalTarget, Resolved};
use ada::select::CopyOn;
use ada::source::{Action, Source};
use ada::style::{Color, Kind, Modifier};
use ada::text::Tail;
use ada::theme::Theme;
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEvent, MouseEventKind};
use libfuzzer_sys::arbitrary::{self, Arbitrary, Result, Unstructured};
use libfuzzer_sys::{Corpus, fuzz_target};
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

const MAX_OPS: usize = 64;

#[derive(Arbitrary, Debug)]
enum Op {
    Resize {
        w: u16,
        h: u8,
    },
    Graphics {
        proto: u8,
        w: u8,
        h: u8,
    },
    Rows(i16),
    HalfPage(bool),
    Page(bool),
    Top,
    Bottom,
    JumpHeading(bool),
    ToggleTableMode,
    SortOpen,
    SortTable(bool),
    ToggleCodeWrap,
    ToggleLineNumbers,
    ScrollCodeX(i16),
    FocusLink(bool),
    Follow,
    Back,
    Forward,
    OpenOutline,
    OpenLinks,
    OutlineFilter(Short, u8),
    OutlineMove(i8),
    OutlinePick,
    OutlineClose,
    SearchOpen,
    SearchInput(Short, u8),
    SearchSubmit,
    SearchCancel,
    SearchNext(bool),
    JumpChange(bool),
    Reload,
    OpenThemes,
    ThemesTone(bool),
    Help,
    HelpScroll(i16),
    HelpClose,
    Edit,
    Yank,
    Open(u8),
    /// A key press, through the default keymap.
    Key {
        code: u8,
        mods: u8,
    },
    FileChanged {
        other: bool,
        mtime: Option<u8>,
    },
    /// More bytes on stdin, or its end (FEAT-027): `Cmd::TakeStdin` for a document read from
    /// `-` that grows, else it's read again whole.
    StdinGrew {
        ended: bool,
    },
    /// Deliver the pending result at this index (mod the queue's length).
    Deliver(u8),
    DeliverAll,
    /// Drop the oldest pending result, as if the worker lost it.
    Drop,
    SaveConfig,
    SaveConfirm,
    SaveCancel,
    ToggleThemeBg,
    Click {
        col: u8,
        row: u8,
    },
    /// A mouse event, through the default keymap: presses, releases, drags and the wheel.
    Mouse {
        kind: u8,
        col: u8,
        row: u8,
    },
    ToggleMouse,
    OpenSettings,
    SettingsMove(i8),
    SettingsFlip,
    SettingsStep(bool),
    SettingsDigit(u8),
    SettingsErase,
    SettingsClick {
        col: u8,
        row: u8,
    },
    SettingsKeep,
    SettingsSave,
    SettingsCancel,
    /// The left button pressed, directly: `count` 2 and 3 select a word and a unit.
    Press {
        col: u8,
        row: u8,
        count: u8,
    },
    Drag {
        col: u8,
        row: u8,
    },
    Release,
    /// `Esc`: clears a selection, or quits.
    Cancel,
}

/// A string of at most 24 chars, so search patterns and filters stay cheap.
#[derive(Debug)]
struct Short(String);

impl<'a> Arbitrary<'a> for Short {
    fn arbitrary(u: &mut Unstructured<'a>) -> Result<Self> {
        let s: &str = u.arbitrary()?;
        Ok(Short(s.chars().take(24).collect()))
    }
}

/// Files in the scratch directory that links can resolve to: notes, images, a corrupt image,
/// and paths that don't exist.
struct World {
    dir: PathBuf,
    files: Vec<PathBuf>,
}

fn world() -> &'static World {
    static WORLD: OnceLock<World> = OnceLock::new();
    WORLD.get_or_init(|| {
        let dir = std::env::temp_dir().join(format!("ada-fuzz-{}", std::process::id()));
        fs::create_dir_all(&dir).expect("scratch dir");
        let write = |name: &str, bytes: &[u8]| {
            let path = dir.join(name);
            fs::write(&path, bytes).expect("scratch file");
            path
        };
        let png = |w, h| {
            let img = image::RgbImage::from_fn(w, h, |x, y| image::Rgb([x as u8, y as u8, 99]));
            let mut out = std::io::Cursor::new(Vec::new());
            img.write_to(&mut out, image::ImageFormat::Png)
                .expect("png");
            out.into_inner()
        };
        let jpeg = {
            let img = image::RgbImage::from_fn(40, 3, |x, _| image::Rgb([x as u8, 0, 0]));
            let mut out = std::io::Cursor::new(Vec::new());
            img.write_to(&mut out, image::ImageFormat::Jpeg)
                .expect("jpeg");
            out.into_inner()
        };
        let rust: String = (1..=40)
            .map(|i| format!("fn f{i}() {{ /* {} */ }}\n", "日x".repeat(i % 7 * 9)))
            .collect();
        let files = vec![
            write(
                "a.md",
                b"# A\n\nback to [fuzz](fuzz.md), [[b]] and [code](c.rs#L3-L5)\n",
            ),
            write("b.md", b"## B\n\n![i](img.png)\n\n| x |\n|---|\n| y |\n"),
            write("img.png", &png(3, 2)),
            write("tall.png", &png(1, 64)),
            write("wide.jpg", &jpeg),
            write("broken.png", b"\x89PNG\r\n\x1a\nnot really"),
            dir.join("missing.png"),
            dir.join("missing.md"),
            dir.join("fuzz.md"),
            write("c.rs", rust.as_bytes()),
            write(
                "conf.toml",
                b"[a]\nb = \"[x](a.md)\" # c\n\n[[d]]\ne = [1, 2]\n",
            ),
            write("notes.txt", b"plain\ttext, [not](a.md) a link\n"),
            write("run", b"#!/usr/bin/env python3\nprint('ada')\n"),
            write("blob.dat", b"ELF\0\0\x01"),
        ];
        World { dir, files }
    })
}

fn theme() -> Theme {
    static THEME: OnceLock<Theme> = OnceLock::new();
    THEME.get_or_init(Theme::builtin).clone()
}

/// Themes whose glyphs and `[syntax]` differ from the built-ins', so `T` lays out and
/// highlights again: wide and multi-cell glyphs with a wide margin, and empty ones with none.
fn extra_themes() -> &'static [Theme] {
    const WIDE: &str = r#"
extends = "gruvbox-dark"
[document]
margin = 7
[heading]
1 = { prefix = "🦀🦀 ", suffix = " 日本" }
2 = { prefix = "" }
[glyphs]
bullets = ["★", "→→", "日"]
quote_bar = "┃日 "
rule = "═"
table_border = "ascii"
task = ["✅ ", "⬜⬜ "]
wrap_mark = "⏎"
code_clip = ["◀◀", "▶"]
sort_mark = ["⬆⬆", "日"]
image = "🖼🖼 "
[syntax]
"keyword" = { fg = "blue", bold = true }
"string" = { fg = "red", underline = true }
"keyword.control.flow" = { fg = "aqua" }   # a new selector: only selectors trigger a re-highlight
"#;
    const EMPTY: &str = r#"
extends = "gruvbox-light"
[document]
margin = 0
[glyphs]
bullets = [""]
quote_bar = ""
table_border = "none"
task = ["", ""]
code_clip = ["", ""]
sort_mark = ["", ""]
image = ""
[syntax]
"comment" = { fg = "green" }
"#;
    static THEMES: OnceLock<Vec<Theme>> = OnceLock::new();
    THEMES.get_or_init(|| {
        [("fuzz-wide", WIDE), ("fuzz-empty", EMPTY)]
            .into_iter()
            .map(|(name, text)| {
                let mut theme = ada::theme::load_str(name, text, &mut Vec::new(), 0)
                    .unwrap_or_else(|e| panic!("{name}: {e}"));
                theme.name = name.into();
                theme
            })
            .collect()
    })
}

/// A key the keymap might care about: printable ASCII, or a named key.
fn key(code: u8, mods: u8) -> KeyEvent {
    const NAMED: [KeyCode; 15] = [
        KeyCode::Enter,
        KeyCode::Esc,
        KeyCode::Tab,
        KeyCode::BackTab,
        KeyCode::Backspace,
        KeyCode::Delete,
        KeyCode::Up,
        KeyCode::Down,
        KeyCode::Left,
        KeyCode::Right,
        KeyCode::PageUp,
        KeyCode::PageDown,
        KeyCode::Home,
        KeyCode::End,
        KeyCode::F(1),
    ];
    let code = match code {
        0x20..=0x7e => KeyCode::Char(char::from(code)),
        // a blank longer than a byte (FEAT-039)
        0xa0 => KeyCode::Char('\u{a0}'),
        _ => NAMED[usize::from(code) % NAMED.len()],
    };
    // mostly plain keys; ctrl, alt and shift now and then
    let mods = match mods >> 5 {
        0 => KeyModifiers::from_bits_truncate(mods),
        _ => KeyModifiers::NONE,
    };
    KeyEvent::new(code, mods)
}

/// A mouse event at a cell: mostly the left button and the wheel, which the keymap maps.
fn mouse(kind: u8, col: u8, row: u8) -> MouseEvent {
    const KINDS: [MouseEventKind; 9] = [
        MouseEventKind::Down(MouseButton::Left),
        MouseEventKind::Up(MouseButton::Left),
        MouseEventKind::Drag(MouseButton::Left),
        MouseEventKind::ScrollDown,
        MouseEventKind::ScrollUp,
        MouseEventKind::ScrollLeft,
        MouseEventKind::ScrollRight,
        MouseEventKind::Down(MouseButton::Right),
        // in place of a move, which maps to nothing: with the press before it, a pan
        MouseEventKind::Drag(MouseButton::Right),
    ];
    MouseEvent {
        kind: KINDS[usize::from(kind) % KINDS.len()],
        column: u16::from(col),
        row: u16::from(row),
        modifiers: KeyModifiers::NONE,
    }
}

fn size(w: u16, h: u8) -> Size {
    Size {
        w: w % 400 + 1,
        h: u16::from(h % 96) + 1,
    }
}

/// Whether `line` is a hunk header of more than 65,535 lines, or starts like one.
fn too_many_lines(line: &str) -> bool {
    let count = |n: &str| {
        (n.chars().map_while(|c| c.to_digit(10)))
            .fold(0u32, |n, digit| n.saturating_mul(10).saturating_add(digit))
    };
    line.starts_with("@@ ") && (line.split(',').skip(1)).any(|n| count(n) > u32::from(u16::MAX))
}

/// Unified diff text: mostly `-U0` hunk headers, sometimes junk. Line numbers can be extreme;
/// counts stay within what a real file could produce, as each counted line becomes a mark: a line
/// of junk that counts more is left out (F-027), looked for once the pieces are put together.
fn diff(u: &mut Unstructured) -> Result<Arc<str>> {
    let mut out = String::new();
    for _ in 0..u.int_in_range(0..=6)? {
        let start = |u: &mut Unstructured| -> Result<u32> {
            Ok(match u.int_in_range(0..=7)? {
                0 => u32::MAX - u32::from(u.arbitrary::<u8>()?),
                1 => 0,
                _ => u32::from(u.arbitrary::<u16>()?),
            })
        };
        let count = |u: &mut Unstructured| -> Result<u32> { Ok(u32::from(u.arbitrary::<u8>()?)) };
        let (a, b, c, d) = (start(u)?, count(u)?, start(u)?, count(u)?);
        match u.int_in_range(0..=5)? {
            0 => out.push_str(&format!("@@ -{a} +{c} @@\n")),
            1 => out.push_str(&format!("@@ -{a},{b} +{c} @@ ctx\n")),
            2 => out.push_str(&u.arbitrary::<Short>()?.0),
            _ => out.push_str(&format!("@@ -{a},{b} +{c},{d} @@\n")),
        }
    }
    if out.lines().any(too_many_lines) {
        out = (out.split_inclusive('\n').filter(|l| !too_many_lines(l))).collect();
    }
    Ok(out.into())
}

/// `Msg::Appended` for `path`, read on past `from` bytes: a few whole lines, none now and then.
fn appended(u: &mut Unstructured, path: Source, from: u64) -> Result<Msg> {
    let from = match u.int_in_range(0..=15)? {
        0 => u64::MAX,
        1 => u64::from(u.arbitrary::<u16>()?),
        _ => from,
    };
    let mut more = String::new();
    for _ in 0..u.int_in_range(0..=4)? {
        more.push_str(&u.arbitrary::<Short>()?.0);
        more.push('\n');
    }
    Ok(Msg::Appended {
        path,
        from,
        more: Tail {
            text: more.into(),
            from: 0,
        },
    })
}

/// Whether `cmd` loads a document made from another.
fn made(cmd: &Cmd) -> bool {
    // a commit (ACT-005) is git's to show and bytes (ACT-007) ada-hex's, which the stub world answers for
    let Cmd::LoadDoc { source, .. } = cmd else {
        return false;
    };
    source.derived().is_some() && !shown(source)
}

/// Whether `source` is what a program shows, a commit or bytes, or made from one.
fn shown(source: &Source) -> bool {
    let run = |action| matches!(action, Action::Show | Action::Bytes);
    (source.derived()).is_some_and(|d| run(d.action) || shown(&d.from))
}

/// `ada-hex`'s view of `bytes`, read as `format`, its name of it.
fn view_of(name: &str, bytes: &[u8], format: &str) -> String {
    let mut out = Vec::new();
    let wanted = ada_hex::As::named(format);
    ada_hex::show(
        name,
        bytes,
        wanted,
        &mut ada_hex::view::Writer::new(&mut out),
    )
    .expect("memory");
    String::from_utf8(out).expect("a view is text")
}

/// The view `cmd` asks for of the bytes encoded in a document held (ACT-007), made as `Derived::derive`
/// makes it but for running the program.
fn encoded_view(cmd: &Cmd) -> Option<String> {
    let Cmd::LoadDoc {
        source, prepare, ..
    } = cmd
    else {
        return None;
    };
    let made = source.derived().filter(|d| d.action == Action::Bytes)?;
    let (_, text) = (prepare.origin.as_ref()).filter(|(from, _)| *from == made.from)?;
    let decoded = ada::encoded::decode(&made.span_text(text).ok()?)?;
    Some(view_of("bytes", &decoded.bytes, decoded.holds.format()))
}

/// The document of an input that starts with a NUL, which no text does: its next byte says which, and the
/// rest, 2 KiB at most as a view is many times its bytes, is what it holds.
fn marked(doc: &[u8]) -> Option<String> {
    let [0, kind, bytes @ ..] = doc else {
        return None;
    };
    let bytes = &bytes[..bytes.len().min(2 << 10)];
    Some(match kind % 8 {
        0..=3 => {
            let format = ["", "asn1", "cbor", "hex"][usize::from(kind >> 3) % 4];
            view_of("fuzz.der", bytes, format)
        }
        4 | 5 => {
            let base64 = base64(bytes);
            let hex: String = bytes.iter().map(|b| format!("{b:02x}")).collect();
            format!(
                "12:00 INFO body={base64} done\n12:01 {{\"key\": \"{hex}\", \"n\": 1}}\n\
                 -----BEGIN X-----\n{base64}\n-----END X-----\n12:02 \"-----BEGIN X-----\\n{base64}\\n\
                 -----END X-----\\n\"\n"
            )
        }
        // the bytes as text, encoded or not, and as a view's
        6 => String::from_utf8_lossy(bytes).into_owned(),
        _ => format!("{}{}", ada_hex::view::MAGIC, String::from_utf8_lossy(bytes)),
    })
}

fn base64(bytes: &[u8]) -> String {
    const LETTERS: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::new();
    for three in bytes.chunks(3) {
        let n = (0..3).fold(0, |n, i| {
            n << 8 | u32::from(three.get(i).copied().unwrap_or(0))
        });
        for i in 0..4 {
            out.push(match i <= three.len() {
                true => char::from(LETTERS[(n >> (18 - 6 * i)) as usize & 63]),
                false => '=',
            });
        }
    }
    out
}

/// `ADA_FUZZ_VIEW=1`: only [`marked`] documents, on a corpus of their own.
fn views_only() -> bool {
    static ONLY: OnceLock<bool> = OnceLock::new();
    *ONLY.get_or_init(|| std::env::var_os("ADA_FUZZ_VIEW").is_some())
}

/// The stub world's answer to a command, if it has one. `drawn`: the encoder draws images for a
/// terminal's protocol, kitty, sixel or iTerm2.
fn answer(
    cmd: Cmd,
    u: &mut Unstructured,
    doc: &Arc<str>,
    effects: &mut Effects,
    drawn: bool,
) -> Result<Option<Msg>> {
    let world = world();
    Ok(match cmd {
        // a document made from another (ADR-53) is made as the loader makes it, from the text held or
        // the scratch file: any other text isn't what its action writes
        cmd @ Cmd::LoadDoc { .. } if made(&cmd) && !u.ratio(1, 8)? => {
            let Cmd::LoadDoc { prepare, .. } = &cmd else {
                unreachable!("matched above");
            };
            let how = prepare.clone();
            let msg = effects.run(cmd);
            match u.arbitrary()? {
                true => msg.map(|msg| app::prepare(msg, &how)),
                false => msg,
            }
        }
        cmd @ Cmd::LoadDoc { .. } => {
            let view = encoded_view(&cmd).map(Arc::from);
            let doc = view.as_ref().unwrap_or(doc);
            let Cmd::LoadDoc {
                source: path,
                prepare,
                ..
            } = cmd
            else {
                unreachable!("matched above");
            };
            let msg = match u.int_in_range(0..=7)? {
                0 => Msg::DocFailed {
                    path,
                    error: "fuzz".into(),
                },
                1 => {
                    let text = fs::read_to_string(path.as_path()).unwrap_or_default();
                    Msg::DocLoaded {
                        path,
                        mtime: u.arbitrary()?,
                        text: text.into(),
                        vault: ada::doc::Vault::None,
                        embeds: Default::default(),
                        doc: Computed(None),
                    }
                }
                2 => {
                    let cut = u.int_in_range(0..=doc.len())?;
                    let cut = (0..=cut)
                        .rev()
                        .find(|&i| doc.is_char_boundary(i))
                        .unwrap_or(0);
                    Msg::DocLoaded {
                        path,
                        mtime: u.arbitrary()?,
                        text: doc[cut..].into(),
                        vault: ada::doc::Vault::None,
                        embeds: Default::default(),
                        doc: Computed(None),
                    }
                }
                _ => Msg::DocLoaded {
                    path,
                    mtime: u.arbitrary()?,
                    text: (&**doc).into(),
                    vault: ada::doc::Vault::None,
                    embeds: Default::default(),
                    doc: Computed(None),
                },
            };
            // a navigation's, now and then as the loader posts it: parsed for the screen as it
            // was when the load began (O-32)
            Some(match u.arbitrary()? {
                true => app::prepare(msg, &prepare),
                false => msg,
            })
        }
        // now and then the marker a replay carries, which `update` asks for again
        Cmd::Highlight(job) if u.ratio(1, 8)? => Some(Msg::Highlighted {
            doc_gen: job.doc_gen,
            block: job.block,
            lines: match u.arbitrary()? {
                true => Some(u.int_in_range(0..=600)?),
                false => None,
            },
            spans: Computed(None),
        }),
        // now and then only the first lines, as the worker posts them for a long block, and
        // never the rest, as when it stops for another document (O-05)
        Cmd::Highlight(job) if u.ratio(1, 8)? => {
            let n = u.int_in_range(0..=600)?;
            let spans = highlight::highlight_first(job.key, &job.lang, &job.text, &job.theme, n);
            Some(Msg::Highlighted {
                doc_gen: job.doc_gen,
                block: job.block,
                lines: Some(n),
                spans: Computed(Some(Arc::new(spans))),
            })
        }
        // a replayed marker's job keeps its length
        Cmd::Highlight(job) => Some(job.run()),
        Cmd::ResolveLinks {
            doc_gen,
            from,
            targets,
            ..
        } => {
            let mut resolved = Vec::with_capacity(targets.len());
            for (_, target) in &targets {
                // a path naming a world file finds it, mostly, so the dictionary's
                // `![i](img.png)` shows that image (F-11); else any file, or none. Here and in
                // the probes and decodes, an exhausted input (`int_in_range` gives its start)
                // picks what the real world answers: `settle` delivers after the script ends
                let named = match target {
                    // a diff's path (FEAT-029) names a file as a path does
                    LocalTarget::Path(path) | LocalTarget::Exact(path) => world
                        .files
                        .iter()
                        .find(|f| f.file_name() == Path::new(path).file_name()),
                    LocalTarget::Wiki(_) => None,
                };
                resolved.push(match named {
                    Some(file) if u.ratio(3, 4)? => Resolved::Found(file.clone()),
                    _ => match u.int_in_range(0..=world.files.len())? {
                        0 => Resolved::Broken("fuzz".into()),
                        i => Resolved::Found(world.files[i - 1].clone()),
                    },
                });
            }
            // now and then, the wrong number of answers
            match u.int_in_range(0..=15)? {
                0 => {
                    resolved.pop();
                }
                1 => resolved.push(Resolved::Found(world.files[2].clone())),
                _ => {}
            }
            Some(Msg::LinksResolved {
                doc_gen,
                from,
                resolved,
            })
        }
        Cmd::OpenWithSystem(target) => u.arbitrary::<bool>()?.then(|| Msg::OpenFailed {
            target: target.to_string_lossy().into_owned(),
            error: "fuzz".into(),
        }),
        Cmd::RunGit { doc_gen, .. } => Some(Msg::GitDiff {
            doc_gen,
            untracked: u.ratio(1, 8)?,
            total: diff(u)?,
            unstaged: diff(u)?,
        }),
        Cmd::GitSince {
            doc_gen, commit, ..
        } => Some(Msg::GitSince {
            doc_gen,
            commit,
            known: u.ratio(7, 8)?,
            diff: diff(u)?,
        }),
        Cmd::FindRepo { doc_gen, .. } => Some(Msg::InRepo { doc_gen }),
        Cmd::ProbeImages { doc_gen, paths } => {
            let mut probes = Vec::with_capacity(paths.len());
            for path in &paths {
                probes.push(match u.int_in_range(0..=5)? {
                    3 => Probe::Failed("fuzz".into()),
                    4 => Probe::Image {
                        w: u.arbitrary()?,
                        h: u.arbitrary()?,
                        mtime: u.arbitrary()?,
                    },
                    5 => Probe::Image {
                        w: u32::from(u.arbitrary::<u16>()?),
                        h: u32::from(u.arbitrary::<u8>()?),
                        mtime: None,
                    },
                    _ => ada::images::probe(path),
                });
            }
            Some(Msg::ImagesProbed { doc_gen, probes })
        }
        // the lines too long for the UI thread (ACT-042), looked in now; what is asked of it may be old by then
        Cmd::FindDecodable(look) => Some(look.run()),
        // one of the world's images in place of the file ada would write (ACT-040), now and then as asked for
        // before the user's last intent, which it isn't shown after
        Cmd::UnpackImage { asked, name, text } => {
            let holds = encoded::decode(&text).map(|decoded| decoded.holds);
            assert!(
                matches!(holds, Some(Holds::Image(_))),
                "{holds:?}: {text:?}"
            );
            let path = match u.int_in_range(0..=7)? {
                7 => None,
                i => Some(world.files[2 + i % 3].clone()),
            };
            let late = !u.ratio(7, 8)?;
            Some(match path.map(|path| (ada::images::probe(&path), path)) {
                Some((Probe::Image { w, h, mtime }, path)) => Msg::ImageUnpacked {
                    asked: asked - u64::from(late),
                    name,
                    path,
                    mtime,
                    w,
                    h,
                },
                _ => Msg::OpenFailed {
                    target: name,
                    error: "fuzz".into(),
                },
            })
        }
        Cmd::DecodeImage(job) => {
            // real decodes only for the small files; others fail as the worker would report.
            // Drawn for a terminal, nearly always: only a real decode paints a kitty placeholder
            // or a sixel or iTerm2 image, the frame oracle's to check (F-11)
            let key = &job.key;
            let cells = u32::from(key.size.width) * u32::from(key.size.height);
            let real = match drawn {
                true => u.ratio(7, 8)?,
                false => u.ratio(1, 2)?,
            };
            if key.path.starts_with(&world.dir) && cells <= 4096 && real {
                effects.run(Cmd::DecodeImage(job))
            } else {
                Some(Msg::ImageReady {
                    path: key.path.clone(),
                    mtime: key.mtime,
                    size: Size {
                        w: key.size.width,
                        h: key.size.height,
                    },
                    image: Computed(Some(Err("fuzz".into()))),
                })
            }
        }
        Cmd::SpawnEditor { .. } => Some(Msg::EditorExited {
            status: i32::from(u.arbitrary::<i8>()?),
        }),
        Cmd::Osc52(text) => {
            // FEAT-041: no more than terminals take
            assert!(text.len() <= ada::select::MAX_COPY, "{} bytes", text.len());
            let _ = app::osc52(&text, u.arbitrary()?);
            None
        }
        // the file as ada writes it, set to other values, empty, or the document's text
        Cmd::ReadConfig(path) => Some(match u.int_in_range(0..=5)? {
            0 => Msg::ConfigFailed {
                error: "fuzz".into(),
            },
            1 => Msg::ConfigRead {
                path,
                text: doc.clone(),
            },
            2 => Msg::ConfigRead {
                path,
                text: "".into(),
            },
            3 => Msg::ConfigRead {
                path,
                text: "theme = \"dracula\"\ntables = \"grid\"\ncode_wrap = false\n\
                       line_numbers = \"all\"\nmax_width = 70\nimages = false\n\
                       image_protocol = \"sixel\"\nlive_reload = false\nkeep_screen = false\n\n\
                       [keys]\nquit = \"x\"\n"
                    .into(),
            },
            _ => Msg::ConfigRead {
                path,
                text: config::default_text().into(),
            },
        }),
        Cmd::WriteConfig { path, .. } => Some(match u.arbitrary()? {
            true => Msg::ConfigWritten { path },
            false => Msg::ConfigFailed {
                error: "fuzz".into(),
            },
        }),
        // a followed pipe's or file's next lines (FEAT-027): read on from the end of the text the
        // command holds (a pipe's from the first document's, which a first batch meets), now and
        // then a file rotated or rewritten (`u64::MAX`) or read from elsewhere, which read the
        // whole again. A pipe that sheds its escapes goes on from the end of the text without them
        // (PGR-015)
        Cmd::TakeStdin { shed } => {
            let from = shed.map_or(doc.len(), |s| s.text.len());
            Some(appended(u, "-".into(), from as u64)?)
        }
        Cmd::ReadOn { path, text } => Some(appended(u, path.into(), text.len() as u64)?),
        Cmd::Watch { .. }
        | Cmd::Unwatch
        | Cmd::Discard(_)
        | Cmd::HighlightOnly(_)
        | Cmd::Mouse(_)
        | Cmd::Suspend
        | Cmd::Quit => None,
    })
}

/// `ADA_FUZZ_TRACE=1` prints every message and every frame's bytes, to follow a failing input.
fn trace() -> bool {
    static TRACE: OnceLock<bool> = OnceLock::new();
    *TRACE.get_or_init(|| std::env::var_os("ADA_FUZZ_TRACE").is_some())
}

/// The screen's writer: the terminal model reads what it wrote.
struct Tap(Rc<RefCell<Vec<u8>>>);

impl io::Write for Tap {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.0.borrow_mut().extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// Styles that show on a blank, as ada's encoder counts them: on any other blank, only the
/// background shows, and the encoder may leave the rest of the pen as it was.
const VISIBLE_ON_BLANK: Modifier = Modifier::REVERSED
    .union(Modifier::UNDERLINED)
    .union(Modifier::SLOW_BLINK)
    .union(Modifier::RAPID_BLINK)
    .union(Modifier::CROSSED_OUT);

/// A vt100 terminal of `h` rows and `w` columns; [`size`] makes both at least 1.
fn term(h: u16, w: u16) -> vt100::Parser {
    vt100::Parser::new(dim(h), dim(w), 0)
}

fn dim(n: u16) -> NonZeroU16 {
    NonZeroU16::new(n).expect("terminal size")
}

/// The terminal's color for one of ada's: named colors are the first 16 indexes.
fn term_color(c: Color) -> vt100::Color {
    match c.kind() {
        Kind::Reset => vt100::Color::Default,
        Kind::Indexed(i) => vt100::Color::Idx(i),
        Kind::Rgb(r, g, b) => vt100::Color::Rgb(r, g, b),
    }
}

/// The columns ada gives a grapheme (`grid::cell_width`): its width, plus one for each
/// halfwidth voiced mark.
fn cell_width(g: &str) -> usize {
    g.width()
        + g.chars()
            .filter(|c| matches!(c, '\u{FF9E}' | '\u{FF9F}'))
            .count()
}

/// What vt100 is given in place of grapheme `g`, so that it lays the grapheme out as ada does.
/// vt100 measures a code point at a time, and attaches a zero-width one to the cell before,
/// so a grapheme of several code points (an emoji sequence, a prepended mark) takes the wrong
/// columns; and it drops U+FFFD, which terminals draw (and fuzzed documents are full of). Such
/// a grapheme becomes one private-use character, or one wide CJK one, of ada's width.
fn stand_in(g: &str) -> &str {
    let mut chars = g.chars();
    match (chars.next(), chars.next()) {
        (Some(c), None) if c != '\u{fffd}' && c.width() == Some(cell_width(g)) => g,
        _ => match cell_width(g) {
            0 => "",
            1 => "\u{e000}",
            _ => "\u{4e00}",
        },
    }
}

/// A frame's bytes as vt100 is given them: escape sequences and control characters as they
/// are, and each symbol written by its [`stand_in`]. The symbols are the new frame's, at the
/// cursor, which follows ada's moves (`CUP`, `CUF`, `CHA`, CR, LF, and the margins and line
/// moves of a scroll), as the text alone can't say where one cell ends: `"` and `🏽` from two
/// cells read as one grapheme. Text that isn't what the grid holds there goes a grapheme at a
/// time, and vt100 then shows the difference. `rows` gets the rows the bytes touch, all of
/// them when lines move or the screen clears.
fn for_vt100(bytes: &[u8], grid: &Grid, rows: &mut [bool]) -> Vec<u8> {
    let touch = |rows: &mut [bool], y: u16| {
        if let Some(r) = rows.get_mut(usize::from(y)) {
            *r = true;
        }
    };
    let area = grid.area();
    let mut out = Vec::with_capacity(bytes.len());
    let (mut x, mut y) = (0u16, 0u16);
    let mut saved = (0u16, 0u16);
    let mut i = 0;
    while i < bytes.len() {
        let end = match bytes[i] {
            0x1b => match bytes.get(i + 1) {
                // CSI: parameters up to a final byte
                Some(b'[') => {
                    let end = (i + 2..bytes.len())
                        .find(|&j| (0x40..=0x7e).contains(&bytes[j]))
                        .map_or(bytes.len(), |j| j + 1);
                    let params = std::str::from_utf8(&bytes[i + 2..end - 1]).unwrap_or("");
                    let mut n = params
                        .split(';')
                        .map(|p| p.parse::<u16>().unwrap_or(1).max(1));
                    match bytes[end - 1] {
                        b'H' => {
                            y = n.next().unwrap_or(1) - 1;
                            x = n.next().unwrap_or(1) - 1;
                        }
                        b'A' => y = y.saturating_sub(n.next().unwrap_or(1)),
                        b'C' => x = x.saturating_add(n.next().unwrap_or(1)),
                        b'G' => x = n.next().unwrap_or(1) - 1,
                        b'r' => (x, y) = (0, 0),
                        b'L' | b'M' => {
                            x = 0;
                            rows.fill(true);
                        }
                        b'J' => rows.fill(true),
                        b'K' | b'X' => touch(rows, y),
                        _ => {}
                    }
                    end
                }
                // a string (DCS, APC, OSC, PM, SOS): up to BEL or ST
                Some(b'P' | b'_' | b']' | b'^' | b'X') => (i + 2..bytes.len())
                    .find(|&j| bytes[j] == 0x07 || bytes[j..].starts_with(b"\x1b\\"))
                    .map_or(bytes.len(), |j| j + if bytes[j] == 0x07 { 1 } else { 2 }),
                // DECSC and DECRC, around the images `keep` writes
                Some(b'7') => {
                    saved = (x, y);
                    i + 2
                }
                Some(b'8') => {
                    (x, y) = saved;
                    i + 2
                }
                _ => (i + 2).min(bytes.len()),
            },
            b'\r' => {
                x = 0;
                i + 1
            }
            b'\n' => {
                y = y.saturating_add(1);
                i + 1
            }
            b if b < 0x20 || b == 0x7f => i + 1,
            _ => {
                let end = (i..bytes.len())
                    .find(|&j| bytes[j] < 0x20 || bytes[j] == 0x7f)
                    .unwrap_or(bytes.len());
                let mut text = std::str::from_utf8(&bytes[i..end]).expect("ada writes UTF-8");
                touch(rows, y);
                while !text.is_empty() {
                    // a kitty placeholder goes as it is, with the diacritics that number it
                    let image = x < area.width && y < area.height && grid[(x, y)].is_image();
                    let n = if image { numbered(text) } else { 0 };
                    if n > 0 {
                        out.extend_from_slice(&text.as_bytes()[..n]);
                        text = &text[n..];
                        x = x.saturating_add(1);
                        continue;
                    }
                    let here = (x < area.width && y < area.height)
                        .then(|| (grid.symbol((x, y)), grid[(x, y)].width()))
                        .filter(|(s, _)| !s.is_empty() && text.starts_with(s));
                    let (symbol, width) = here.unwrap_or_else(|| {
                        let g = text.graphemes(true).next().unwrap_or(text);
                        (g, cell_width(g) as u16)
                    });
                    out.extend_from_slice(stand_in(symbol).as_bytes());
                    text = &text[symbol.len()..];
                    x = x.saturating_add(width.max(1));
                }
                i = end;
                continue;
            }
        };
        out.extend_from_slice(&bytes[i..end]);
        i = end;
    }
    out
}

/// Kitty's row and column diacritics, each to the number it stands for.
fn diacritics() -> &'static HashMap<char, u16> {
    static MAP: OnceLock<HashMap<char, u16>> = OnceLock::new();
    MAP.get_or_init(|| {
        (0..kitty::MAX_CELLS)
            .map(|n| (kitty::placeholder(n, 0)[1], n))
            .collect()
    })
}

/// The bytes of the kitty placeholder `text` starts with and the diacritics after it, if it
/// starts with one; else 0.
fn numbered(text: &str) -> usize {
    let mut chars = text.chars();
    if chars.next() != Some(kitty::PLACEHOLDER) {
        return 0;
    }
    let marks: usize = chars
        .take_while(|c| diacritics().contains_key(c))
        .take(2)
        .map(char::len_utf8)
        .sum();
    kitty::PLACEHOLDER.len_utf8() + marks
}

/// Add the ids of the kitty images `bytes` transmits to `sent`.
fn transmitted(bytes: &[u8], sent: &mut HashSet<u32>) {
    let mut at = 0;
    while let Some(i) = bytes[at..].windows(3).position(|w| w == b"\x1b_G") {
        let start = at + i + 3;
        let end = bytes[start..]
            .iter()
            .position(|&b| b == b';' || b == 0x1b)
            .map_or(bytes.len(), |j| start + j);
        let keys = String::from_utf8_lossy(&bytes[start..end]);
        sent.extend(
            keys.split(',')
                .filter_map(|kv| kv.strip_prefix("i=")?.parse::<u32>().ok()),
        );
        at = end;
    }
}

/// The row and column a kitty placeholder in the terminal names, and its color: by its
/// diacritics, or, with none, as the next column of `left`'s image when that's the same color.
fn placed_at(
    seen: &vt100::Cell,
    left: Option<(vt100::Color, (u16, u16))>,
) -> Option<(vt100::Color, (u16, u16))> {
    let mut chars = seen.contents().chars();
    if chars.next() != Some(kitty::PLACEHOLDER) {
        return None;
    }
    let marks: Vec<u16> = chars
        .map(|c| diacritics().get(&c).copied().unwrap_or(u16::MAX))
        .collect();
    let color = seen.fgcolor();
    let at = match marks[..] {
        [row, col] => (row, col),
        [] => match left {
            Some((c, (row, col))) if c == color => (row, col + 1),
            _ => (u16::MAX, u16::MAX),
        },
        _ => (u16::MAX, u16::MAX),
    };
    Some((color, at))
}

/// The terminal shows what the grid holds, cell by cell: what the diff left out was already
/// there, and what the encoder wrote, scroll moves included, lands where it should (F-04). A
/// blank is compared by what shows of it, a grapheme by its [`stand_in`]. Image cells, and
/// graphemes no or several columns wide, are left out, but a kitty placeholder must name its
/// row and column in the image, in the color of an image the terminal was `sent`. With `rows`,
/// only the rows it marks. Returns the placeholders it checked.
fn shows(term: &vt100::Screen, grid: &Grid, rows: Option<&[bool]>, sent: &HashSet<u32>) -> u32 {
    let area = grid.area();
    assert_eq!(term.size(), (dim(area.height), dim(area.width)));
    let mut placed = 0;
    for y in 0..area.height {
        if rows.is_some_and(|r| !r[usize::from(y)]) {
            continue;
        }
        let mut x = 0;
        let mut left = None;
        while x < area.width {
            let cell = &grid[(x, y)];
            let width = cell.width().max(1);
            let seen = term.cell(y, x).expect("cell in the terminal");
            let here = placed_at(seen, left);
            if let Some(at) = cell.placed() {
                placed += 1;
                let Kind::Rgb(r, g, b) = cell.fg().kind() else {
                    panic!("placeholder ({x}, {y}) in {:?}", cell.fg());
                };
                let id = u32::from_be_bytes([0, r, g, b]);
                assert_eq!(
                    here,
                    Some((vt100::Color::Rgb(r, g, b), at)),
                    "placeholder ({x}, {y}) of {}×{}: the grid's, then the terminal's ({:?})",
                    area.width,
                    area.height,
                    seen.contents(),
                );
                assert!(
                    sent.contains(&id),
                    "placeholder ({x}, {y}): image {id} never sent"
                );
                // and the image is numbered as it's laid out: the cell left of it, and the one
                // above, if the same image's, are its previous column and row
                let near = |x: u16, y: u16| Some(&grid[(x, y)]).filter(|c| c.fg() == cell.fg());
                if at.1 > 0
                    && let Some(left) = x.checked_sub(1).and_then(|l| near(l, y))
                    && let Some(was) = left.placed()
                {
                    assert_eq!(was, (at.0, at.1 - 1), "placeholder ({x}, {y}) and its left");
                }
                if at.0 > 0
                    && let Some(up) = y.checked_sub(1).and_then(|u| near(x, u))
                    && let Some(was) = up.placed()
                {
                    assert_eq!(was, (at.0 - 1, at.1), "placeholder ({x}, {y}) and above");
                }
            }
            left = here;
            let symbol = match grid.symbol((x, y)) {
                // ASCII
                s if s.len() == 1 => s,
                s => stand_in(s),
            };
            if !symbol.is_empty() && width <= 2 && !cell.is_image() {
                let m = cell.modifier();
                let blank = symbol == " " && !m.intersects(VISIBLE_ON_BLANK);
                let mut styles = [
                    Modifier::BOLD,
                    Modifier::DIM,
                    Modifier::ITALIC,
                    Modifier::UNDERLINED,
                    Modifier::REVERSED,
                ]
                .map(|s| m.contains(s));
                // bold and dim together (text that keeps its own colors, `ESC [ 1 ; 2 m`), as
                // xterm, VTE and kitty show them: vt100 holds one intensity, ECMA-48's, so `1`
                // and `2` replace each other there, and the encoder sends dim before bold so that
                // such a terminal shows bold, in every frame
                if m.contains(Modifier::BOLD | Modifier::DIM) {
                    styles[1] = false;
                }
                let want = (
                    symbol,
                    term_color(cell.bg()),
                    (!blank).then(|| (term_color(cell.fg()), styles)),
                );
                let styles = [
                    seen.bold(),
                    seen.dim(),
                    seen.italic(),
                    seen.underline(),
                    seen.inverse(),
                ];
                let got = (
                    if seen.has_contents() {
                        seen.contents()
                    } else {
                        " "
                    },
                    seen.bgcolor(),
                    (!blank).then(|| (seen.fgcolor(), styles)),
                );
                assert_eq!(
                    want,
                    got,
                    "cell ({x}, {y}) of {}×{}: the grid's, then the terminal's; their rows:\n{:?}\n{:?}",
                    area.width,
                    area.height,
                    (0..area.width)
                        .map(|x| stand_in(grid.symbol((x, y))))
                        .collect::<String>(),
                    term.contents_between(y, 0, y, area.width),
                );
            }
            x += width;
        }
    }
    placed
}

/// `ADA_FUZZ_REACH=1` prints, as each input ends, how far it got into the TUI's images, to
/// measure what share of a corpus the frame oracle checks placeholders on (F-11).
fn reach() -> bool {
    static REACH: OnceLock<bool> = OnceLock::new();
    *REACH.get_or_init(|| std::env::var_os("ADA_FUZZ_REACH").is_some())
}

/// How far a session got: the images it asked the probe and the decoder for, the ones that
/// arrived decoded, and the kitty placeholders [`shows`] checked; the encoded bytes picked to be
/// viewed (ACT-007), the values that are almost JSON (ACT-036), the XML (ACT-037) and the minified code (ACT-038), the
/// images unpacked to be shown and those that were (ACT-040), and the messages after which an item's bytes were tinted
/// (ACT-006).
#[derive(Default)]
struct Reach {
    picked: u32,
    objects: u32,
    xml: u32,
    code: u32,
    unpacked: u32,
    viewed: u32,
    tinted: u32,
    probes: u32,
    decodes: u32,
    ready: u32,
    placed: u32,
}

struct Session<'a> {
    state: State,
    keymap: Keymap,
    effects: Effects,
    pending: Vec<Msg>,
    doc: Arc<str>,
    screen: Screen<Tap>,
    /// What the screen wrote since the last frame was checked.
    out: Rc<RefCell<Vec<u8>>>,
    term: vt100::Parser,
    /// The kitty images sent to `term`.
    sent: HashSet<u32>,
    paints: u32,
    /// The protocol the last `Graphics` named.
    proto: Option<Proto>,
    reach: Reach,
    /// When the keymap sees the next mouse event: a step on each op, so presses an op or a
    /// few apart count as double and triple clicks.
    now: Instant,
    u: Unstructured<'a>,
}

impl Drop for Session<'_> {
    fn drop(&mut self) {
        if reach() {
            let Reach {
                probes,
                decodes,
                ready,
                placed,
                picked,
                objects,
                xml,
                code,
                unpacked,
                viewed,
                tinted,
            } = self.reach;
            let proto = self.proto.map_or("none", Proto::name);
            eprintln!(
                "reach {proto} probes={probes} decodes={decodes} ready={ready} placed={placed} \
                 picked={picked} objects={objects} xml={xml} code={code} unpacked={unpacked} viewed={viewed} \
                 tinted={tinted}"
            );
        }
    }
}

impl Session<'_> {
    /// Apply `msg`; queue the stub world's answers to its commands.
    fn send(&mut self, msg: Msg) {
        if trace() {
            eprintln!("msg {msg:?}");
        }
        // the encoder follows the probe's answer, as in the interactive loop
        if let Msg::Graphics { proto, cell, .. } = msg {
            self.effects
                .set_encoder(Encoder::new(proto, Cells::new(cell.w, cell.h)));
            self.proto = Some(proto);
        }
        if let Msg::ImageReady {
            image: Computed(Some(Ok(_))),
            ..
        } = &msg
        {
            self.reach.ready += 1;
        }
        let saving = msg == Msg::SaveConfig;
        let opens = matches!(msg, Msg::ConfigRead { .. });
        let listing = msg.may_list_themes();
        let (picks, picked) = (msg.picks(), msg == Msg::PickDo);
        let unpacked = matches!(msg, Msg::ImageUnpacked { .. });
        let boxed = self.state.save.clone();
        let mut read = Vec::new();
        let cmds = app::update(&mut self.state, msg);
        // the input thread hears what the picker has open
        if picks {
            self.keymap.picking(self.state.picking());
        }
        // what the picker offers can be made from the text it was picked in (ACT-002)
        for cmd in cmds.iter().filter(|cmd| picked && made(cmd)) {
            let msg = self.effects.run(cmd.clone());
            assert!(
                matches!(msg, Some(Msg::DocLoaded { .. })),
                "picked: {msg:?}"
            );
        }
        // and the bytes it offers are there, read again from their place
        for cmd in cmds.iter().filter(|_| picked) {
            let Cmd::LoadDoc {
                source, prepare, ..
            } = cmd
            else {
                continue;
            };
            let is = |action| source.derived().is_some_and(|d| d.action == action);
            let bytes = is(Action::Bytes);
            self.reach.objects += u32::from(is(Action::Object));
            self.reach.xml += u32::from(is(Action::Xml));
            self.reach.code += u32::from(is(Action::Script) || is(Action::Style));
            assert!(
                !bytes || prepare.origin.is_none() || encoded_view(cmd).is_some(),
                "picked: {source:?}"
            );
            self.reach.picked += u32::from(bytes);
        }
        self.reach.tinted += u32::from(self.state.landed_bytes.is_some());
        self.reach.viewed += u32::from(unpacked && self.state.view.is_some());
        // the input thread hears whether a change in the settings opened the theme list, or a click
        // closed them
        if listing {
            let (list, open) = (self.state.outline.is_some(), self.state.settings.is_some());
            self.keymap.settings_changed(list, open);
        }
        // what `s` in the settings writes, on reading the file, reads back with nothing left to
        // save
        for cmd in cmds.iter().filter(|_| opens) {
            if let Cmd::WriteConfig { text, .. } = cmd {
                let again = config::save("c.toml", text, &self.state.active_settings());
                assert_eq!(again.map(|s| s.changes), Ok(Vec::new()), "writing:\n{text}");
            }
        }
        // what the box would write reads back with nothing left to save. Only a box this read
        // opened: an older one can be stale, since a direct intent gets past the box the keymap
        // would hold the keys for (and the settings' `s` reads the file with it open, writing at
        // once)
        if opens
            && self.state.status.is_none()
            && self.state.save != boxed
            && let Some(box_) = &self.state.save
        {
            let text = &box_.save.text;
            let again = config::save("c.toml", text, &self.state.active_settings());
            assert_eq!(again.map(|s| s.changes), Ok(Vec::new()), "saving:\n{text}");
        }
        let drawn = matches!(
            self.proto,
            Some(Proto::Kitty | Proto::Sixel | Proto::Iterm2)
        );
        for cmd in cmds {
            match &cmd {
                Cmd::ProbeImages { paths, .. } => self.reach.probes += paths.len() as u32,
                Cmd::DecodeImage(_) => self.reach.decodes += 1,
                Cmd::UnpackImage { .. } => self.reach.unpacked += 1,
                _ => {}
            }
            let inline = matches!(cmd, Cmd::ReadConfig(_));
            match answer(cmd, &mut self.u, &self.doc, &mut self.effects, drawn) {
                // the interactive loop reads the config file inline
                Ok(Some(msg)) if inline => read.push(msg),
                Ok(Some(msg)) => self.pending.push(msg),
                Ok(None) => {}
                // out of input: the world goes quiet
                Err(_) => {}
            }
        }
        self.paint();
        // the interactive loop's look at what can be decoded in the frame just out (ACT-042), little of it here
        // for another thread to have some too
        if self.state.config.underline != config::Underline::Off {
            if let Some(Cmd::FindDecodable(look)) = self.state.find_decodable(256) {
                self.pending.push(look.run());
            }
            self.paint();
        }
        for msg in read {
            self.send(msg);
        }
        // and the input thread hears whether the box opened
        if saving && self.state.save.is_none() {
            self.keymap.no_confirm();
        }
    }

    /// Paint, diff against the last frame and encode: since the grid replaced ratatui's buffer,
    /// the diff and the encoder are ada's code too. The bytes go to a vt100 terminal, which
    /// must then show the frame (F-04).
    fn paint(&mut self) {
        let Size { w, h } = self.state.size;
        if self.screen.size() != Cells::new(w, h) {
            self.screen.resize(Cells::new(w, h));
            self.term.screen_mut().set_size(dim(h), dim(w));
        }
        let state = &self.state;
        self.screen
            .set_carry(state.graphics.map(|g| g.carry).unwrap_or_default());
        self.screen
            .draw(|grid| ada::ui::view(state, grid))
            .expect("tap");
        let bytes = std::mem::take(&mut *self.out.borrow_mut());
        if trace() {
            eprintln!("frame {}", bytes.escape_ascii());
        }
        // the rows this frame touched, and every row now and then: a changed row the diff left
        // out entirely stays wrong until it's checked
        let mut rows = vec![false; usize::from(h)];
        transmitted(&bytes, &mut self.sent);
        self.term
            .process(&for_vt100(&bytes, self.screen.shown(), &mut rows));
        self.paints += 1;
        let all = self.paints.is_multiple_of(8);
        self.reach.placed += shows(
            self.term.screen(),
            self.screen.shown(),
            (!all).then_some(&rows[..]),
            &self.sent,
        );
    }

    /// On quit, the rows `keep_screen` leaves in the terminal, all but the status bar's at most,
    /// written as lines from the top of a blank one, show as the last frame did.
    fn kept(&mut self) {
        let Size { w, h } = self.state.size;
        let rows = h.saturating_sub(1);
        self.screen.keep(rows).expect("tap");
        let bytes = std::mem::take(&mut *self.out.borrow_mut());
        if trace() {
            eprintln!("kept {}", bytes.escape_ascii());
        }
        let mut term = term(h, w);
        term.process(&for_vt100(&bytes, self.screen.shown(), &mut []));
        // the interactive loop sends the cache's kitty images to the main screen first
        // (`keep_screen`)
        let mut sent: HashSet<u32> = self.state.images.transmits().map(|t| t.color).collect();
        transmitted(&bytes, &mut sent);
        let mut check = vec![true; usize::from(h)];
        check[usize::from(rows)..].fill(false);
        self.reach.placed += shows(term.screen(), self.screen.shown(), Some(&check), &sent);
    }

    fn deliver(&mut self, i: usize) {
        if !self.pending.is_empty() {
            let msg = self.pending.remove(i % self.pending.len());
            self.send(msg);
        }
    }

    /// Deliver everything, including what the deliveries ask for, a bounded number of times.
    fn settle(&mut self) {
        for _ in 0..256 {
            if self.pending.is_empty() {
                break;
            }
            self.deliver(0);
        }
    }

    fn intent(&mut self, op: Op) -> Option<Msg> {
        let dir = |next| if next { Dir::Next } else { Dir::Prev };
        Some(match op {
            Op::Resize { w, h } => Msg::Resize { size: size(w, h) },
            Op::Graphics { proto, w, h } => Msg::Graphics {
                proto: Proto::ALL[usize::from(proto) % Proto::ALL.len()],
                cell: Size {
                    w: u16::from(w),
                    h: u16::from(h),
                },
                // never shared memory: no terminal reads (and unlinks) the objects
                wire: Wire::Stream,
                // from the bits the protocol leaves, so saved inputs decode as before
                carry: Carry::ALL[usize::from(proto) / Proto::ALL.len() % Carry::ALL.len()],
            },
            Op::Rows(n) => Msg::Scroll {
                by: ScrollBy::Rows(i32::from(n)),
            },
            Op::HalfPage(next) => Msg::Scroll {
                by: ScrollBy::HalfPage(dir(next)),
            },
            Op::Page(next) => Msg::Scroll {
                by: ScrollBy::Page(dir(next)),
            },
            Op::Top => Msg::Scroll { by: ScrollBy::Top },
            Op::Bottom => Msg::Scroll {
                by: ScrollBy::Bottom,
            },
            Op::JumpHeading(next) => Msg::JumpHeading { dir: dir(next) },
            Op::ToggleTableMode => Msg::ToggleTableMode,
            Op::SortOpen => Msg::SortOpen,
            Op::SortTable(next) => Msg::SortTable { dir: dir(next) },
            Op::ToggleCodeWrap => Msg::ToggleCodeWrap,
            Op::ToggleLineNumbers => Msg::ToggleLineNumbers,
            Op::ScrollCodeX(by) => Msg::ScrollCodeX { by },
            Op::FocusLink(next) => Msg::FocusLink { dir: dir(next) },
            Op::Follow => Msg::Follow,
            Op::Back => Msg::Back,
            Op::Forward => Msg::Forward,
            Op::OpenOutline => Msg::OpenOutline,
            Op::OpenLinks => Msg::OpenLinks,
            Op::OutlineFilter(text, cursor) => Msg::OutlineFilter {
                text: text.0,
                cursor: Cursor(u32::from(cursor)),
            },
            Op::OutlineMove(by) => Msg::OutlineMove { by: i32::from(by) },
            Op::OutlinePick => Msg::OutlinePick,
            Op::OutlineClose => Msg::OutlineClose,
            Op::SearchOpen => Msg::SearchOpen,
            Op::SearchInput(pattern, cursor) => Msg::SearchInput {
                pattern: pattern.0,
                cursor: Cursor(u32::from(cursor)),
            },
            Op::SearchSubmit => Msg::SearchSubmit,
            Op::SearchCancel => Msg::SearchCancel,
            Op::SearchNext(next) => Msg::SearchNext { dir: dir(next) },
            Op::JumpChange(next) => Msg::JumpChange { dir: dir(next) },
            Op::Reload => Msg::Reload,
            Op::OpenThemes => Msg::OpenThemes,
            Op::ThemesTone(next) => Msg::ThemesTone { dir: dir(next) },
            Op::Help => Msg::Help,
            Op::HelpScroll(by) => Msg::HelpScroll { by: i32::from(by) },
            Op::HelpClose => Msg::HelpClose,
            Op::Edit => Msg::Edit,
            Op::Yank => Msg::Yank,
            Op::SaveConfig => Msg::SaveConfig,
            Op::SaveConfirm => Msg::SaveConfirm,
            Op::SaveCancel => Msg::SaveCancel,
            Op::ToggleThemeBg => Msg::ToggleThemeBg,
            Op::Click { col, row } => Msg::Click {
                col: u16::from(col),
                row: u16::from(row),
            },
            Op::Mouse { kind, col, row } => {
                return self.keymap.mouse(mouse(kind, col, row), self.now);
            }
            Op::ToggleMouse => Msg::ToggleMouse,
            Op::OpenSettings => Msg::OpenSettings,
            Op::SettingsMove(by) => Msg::SettingsMove { by: i32::from(by) },
            Op::SettingsFlip => Msg::SettingsFlip,
            Op::SettingsStep(next) => Msg::SettingsStep { dir: dir(next) },
            Op::SettingsDigit(digit) => Msg::SettingsDigit { digit },
            Op::SettingsErase => Msg::SettingsErase,
            Op::SettingsClick { col, row } => Msg::SettingsClick {
                col: u16::from(col),
                row: u16::from(row),
            },
            Op::SettingsKeep => Msg::SettingsKeep,
            Op::SettingsSave => Msg::SettingsSave,
            Op::SettingsCancel => Msg::SettingsCancel,
            Op::Press { col, row, count } => Msg::Press {
                col: u16::from(col),
                row: u16::from(row),
                count: count % 4,
            },
            Op::Drag { col, row } => Msg::Drag {
                col: u16::from(col),
                row: u16::from(row),
            },
            Op::Release => Msg::Release,
            Op::Cancel => Msg::Cancel,
            Op::Open(i) => {
                let files = &world().files;
                Msg::Open {
                    path: files[usize::from(i) % files.len()].clone(),
                }
            }
            Op::Key { code, mods } => return self.keymap.map(key(code, mods)),
            Op::FileChanged { other, mtime } => {
                let path = match (&self.state.doc, other) {
                    (Some(doc), false) => doc.source.as_path().to_path_buf(),
                    _ => world().files[0].clone(),
                };
                Msg::FileChanged {
                    path,
                    mtime: mtime.map(u64::from),
                }
            }
            Op::StdinGrew { ended } => Msg::StdinGrew { ended },
            Op::Deliver(i) => {
                self.deliver(usize::from(i));
                return None;
            }
            Op::DeliverAll => {
                self.settle();
                return None;
            }
            Op::Drop => {
                if !self.pending.is_empty() {
                    self.pending.remove(0);
                }
                return None;
            }
        })
    }
}

/// Names the document can have. Its file type decides how it's parsed and laid out: markdown
/// mostly, then code and config in a few syntaxes, a diff (its files in the outline and n/N,
/// FEAT-021, FEAT-024), plain text, an image, a name only the first line explains (markdown
/// unless it's a `#!` line), and an extension nothing claims.
const DOC_NAMES: [&str; 12] = [
    "fuzz.md",
    "fuzz.md",
    "fuzz.md",
    "fuzz.diff",
    "fuzz.rs",
    "Cargo.toml",
    "ci.yml",
    "fuzz.py",
    "fuzz.txt",
    "fuzz",
    "fuzz.png",
    "fuzz.xyz",
];

fn doc_path(name: usize) -> PathBuf {
    world().dir.join(DOC_NAMES[name % DOC_NAMES.len()])
}

fuzz_target!(|data: &[u8]| -> Corpus {
    let [lo, hi, rest @ ..] = data else {
        return Corpus::Keep;
    };
    let len = usize::from(u16::from_le_bytes([*lo, *hi])).min(rest.len());
    let (doc, script) = rest.split_at(len);
    let doc: Arc<str> = match marked(doc) {
        Some(doc) => doc.into(),
        None if views_only() => return Corpus::Reject,
        None => String::from_utf8_lossy(doc).into(),
    };
    let mut u = Unstructured::new(script);

    let (w, h): (u16, u8) = u.arbitrary().unwrap_or((79, 23));
    let config = Config {
        max_width: u
            .arbitrary::<Option<u8>>()
            .unwrap_or_default()
            .map(u16::from),
        table_mode: match u.int_in_range(0..=2).unwrap_or(0) {
            0 => TableMode::Auto,
            1 => TableMode::Grid,
            _ => TableMode::Records,
        },
        code_wrap: u.arbitrary().unwrap_or(true),
        line_numbers: match u.int_in_range(0..=2).unwrap_or(0) {
            0 => LineNumbers::Off,
            1 => LineNumbers::Code,
            _ => LineNumbers::All,
        },
        start_line: u
            .arbitrary::<Option<u16>>()
            .unwrap_or_default()
            .map(u32::from),
        file: Some(world().dir.join("config.toml")),
        copy_on: match u.arbitrary().unwrap_or(false) {
            true => CopyOn::Select,
            false => CopyOn::Yank,
        },
        // a `FileChanged` reloads, or marks the file until `r` (FEAT-014)
        live_reload: match u.arbitrary().unwrap_or(false) {
            true => config::LiveReload::Notify,
            false => config::LiveReload::Auto,
        },
        // ACT-042, from the width, so saved inputs decode as before
        underline: match w % 4 {
            0 => config::Underline::Encoded,
            1 => config::Underline::All,
            _ => config::Underline::Off,
        },
        ..Config::default()
    };
    let graphics: Option<(u8, u8, u8)> = u.arbitrary().unwrap_or_default();
    let stdin = u.ratio(1, 16).unwrap_or(false);
    let name: usize = u.int_in_range(0..=DOC_NAMES.len() - 1).unwrap_or(0);
    // a pipe still open comes in whole lines (`effects::take`), so its text ends in a line break
    let doc: Arc<str> = match stdin && !doc.is_empty() && !doc.ends_with('\n') {
        true => format!("{doc}\n").into(),
        false => doc,
    };

    let mut state = State::new(theme(), config);
    // a pipe typed by the name's type, as `ada -l LANG` types one: a pipe of code or text then
    // grows in place, and `StdinGrew` takes its lines by `Cmd::TakeStdin` (an untyped pipe only
    // past 1 MiB, so round 16 never reached it). From the name the input already decodes, which a
    // pipe doesn't otherwise use, so saved inputs decode as before
    if stdin {
        state.config.language = ada::filetype::FileType::by_path(Path::new(DOC_NAMES[name]))
            .map(|t| (PathBuf::from("-"), t));
    }
    state.themes.extend_from_slice(extra_themes());
    let out = Rc::new(RefCell::new(Vec::new()));
    let screen = Screen::new(Tap(out.clone()), Cells::new(state.size.w, state.size.h));
    let term = term(state.size.h, state.size.w);
    let mut s = Session {
        state,
        keymap: Keymap::default(),
        effects: Effects::new(None),
        pending: Vec::new(),
        doc: doc.clone(),
        screen,
        out,
        term,
        sent: HashSet::new(),
        paints: 0,
        proto: None,
        reach: Reach::default(),
        now: Instant::now(),
        u,
    };

    s.send(Msg::Init { size: size(w, h) });
    if let Some((proto, w, h)) = graphics
        && let Some(msg) = s.intent(Op::Graphics { proto, w, h })
    {
        s.send(msg);
    }
    s.send(Msg::DocLoaded {
        path: match stdin {
            true => Source::Stdin,
            false => doc_path(name).into(),
        },
        mtime: Some(1),
        text: (&*doc).into(),
        vault: ada::doc::Vault::None,
        embeds: Default::default(),
        doc: Computed(None),
    });
    for _ in 0..MAX_OPS {
        if s.state.quit {
            s.kept();
            return Corpus::Keep;
        }
        // an exhausted `Unstructured` yields defaults forever, not errors
        if s.u.is_empty() {
            break;
        }
        let Ok(op) = s.u.arbitrary::<Op>() else {
            break;
        };
        s.now += Duration::from_millis(150);
        if let Some(msg) = s.intent(op) {
            s.send(msg);
        }
    }
    s.settle();
    s.reach.placed += shows(s.term.screen(), s.screen.shown(), None, &s.sent);
    s.kept();
    Corpus::Keep
});
