//! Arbitrary bytes → parse → layout at an arbitrary size → paint, with a relayout at a second
//! size, the table, code and properties toggles, and a search (plan P7). Nothing may panic.
//! Every note the bytes embed is their own first 128 bytes, transcluded two notes deep (OBS-007).
//! Then the bytes as a note laid out head first and its rest (LAY-014), at the last params and as
//! many rows as `h`, the rest whole and a slice of `w2 % 8` rows at a time, must be the layout laid
//! out whole; and so must the note parsed to its first `h % 64` lines, laid out, and read on (PAR-027).
//!
//! ```zsh
//! cargo +nightly fuzz run render -- -max_total_time=600
//! ```

#![no_main]

use ada::app::{Computed, Config, Cursor, Effects, Msg, ScrollBy, Size, State};
use ada::doc::Dialect::CommonMark;
use ada::doc::embed::{self, Note};
use ada::doc::{Embeds, Vault};
use ada::layout;
use ada::record::{Entry, replay_headless};
use ada::theme::Theme;
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    let [w, h, w2, rest @ ..] = data else {
        return;
    };
    let size = |w: u8, h: u8| Size {
        w: u16::from(w).max(1),
        h: u16::from(h % 64).max(1),
    };
    let text = String::from_utf8_lossy(rest);
    let mut head = text.len().min(128);
    while !text.is_char_boundary(head) {
        head -= 1;
    }
    let head: ada::text::Text = text[..head].into();
    let notes = embed::targets(&text).into_iter().flat_map(|target| {
        [("fuzz.md", "n0.md"), ("n0.md", "n1.md")].map(|(from, path)| Note {
            from: from.into(),
            target: target.clone(),
            path: path.into(),
            mtime: None,
            text: head.clone(),
        })
    });
    let embeds = Embeds(notes.collect::<Vec<_>>().into());
    let msgs = [
        Msg::Init { size: size(*w, *h) },
        Msg::DocLoaded {
            path: "fuzz.md".into(),
            mtime: None,
            text: text.as_ref().into(),
            // `h`'s top bit, which its size leaves, reads the note as in an Obsidian vault
            vault: if h & 0x80 != 0 {
                Vault::Obsidian
            } else {
                Vault::None
            },
            embeds,
            doc: Computed(None),
        },
        Msg::Scroll {
            by: ScrollBy::Rows(i32::from(*h)),
        },
        Msg::Resize {
            size: size(*w2, *h),
        },
        Msg::ToggleTableMode,
        Msg::ToggleCodeWrap,
        Msg::ToggleLineNumbers,
        // a note's properties hidden, then searched with them hidden
        Msg::ToggleProperties,
        Msg::SearchOpen,
        Msg::SearchInput {
            pattern: "[a-z]+".into(),
            cursor: Cursor::END,
        },
        Msg::SearchSubmit,
        Msg::Scroll {
            by: ScrollBy::Bottom,
        },
    ];
    let entries: Vec<Entry> = msgs
        .into_iter()
        .map(|msg| Entry { at_ms: 0, msg })
        .collect();
    let mut state = State::new(Theme::builtin(), Config::default());
    replay_headless(&entries, &mut state, &mut Effects::new(None), false).expect("headless");

    let doc = ada::doc::parse(&text);
    let (glyphs, params) = (&state.theme.glyphs, state.params());
    let measure = layout::Measure::new(&doc, glyphs);
    let whole = layout::layout_measured(&doc, &measure, glyphs, params);
    let whole = format!("{whole:?}");
    let spare = layout::Layout::empty(params);
    let mut head = layout::relayout_head(&doc, &measure, glyphs, params, spare, u32::from(*h));
    layout::lay_out_rest(&mut head, &doc, &measure, glyphs);
    assert_eq!(format!("{head:?}"), whole, "head first");
    let mut sliced = layout::relayout_head(&doc, &measure, glyphs, params, head, u32::from(*h));
    while sliced.is_partial() {
        let weight = u64::from(w2 % 8) * 200;
        layout::lay_out_more(&mut sliced, &doc, &measure, glyphs, Some(weight));
    }
    assert_eq!(
        format!("{sliced:?}"),
        whole,
        "head first, a slice at a time"
    );
    // read to a first screen, laid out, then read on (PAR-027), as the viewer opens a large note: the
    // head's rows are the whole's first
    let (mut doc, rest) =
        ada::doc::parse_head(&text.as_ref().into(), CommonMark, u32::from(h % 64));
    if let Some(rest) = rest {
        let mut measure = layout::Measure::of_head(&doc, glyphs);
        let rows = u32::from(h % 32);
        let mut head = layout::relayout_head(&doc, &measure, glyphs, params, sliced, rows);
        let shown: Vec<String> = (0..head.row_count() as usize)
            .map(|r| head.row_text(r))
            .collect();
        let partial = head.is_partial();
        rest.finish(&mut doc);
        measure.read_on(&doc);
        if partial {
            layout::lay_out_rest(&mut head, &doc, &measure, glyphs);
            assert!(
                shown
                    .iter()
                    .enumerate()
                    .all(|(r, t)| head.row_text(r) == *t)
            );
        } else {
            head = layout::relayout(&doc, &measure, glyphs, params, head);
        }
        assert_eq!(format!("{head:?}"), whole, "read to a first screen");
        sliced = head;
    }
    // in pieces laid out on the crew and stitched (LAY-015): every few blocks from block 2
    let n = doc.blocks.len();
    let cuts: Vec<usize> = (2..n).step_by(usize::from(*w2 % 5) + 1).collect();
    let pieces = layout::relayout_cut(&doc, &measure, glyphs, params, sliced, &cuts);
    assert_eq!(format!("{pieces:?}"), whole, "in pieces");
});
