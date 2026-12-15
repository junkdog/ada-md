//! Arbitrary bytes as a note and an edit of it → the note reparsed only where it changed
//! (RLD-004) must read as the edited note parsed whole: the same IR, but for where text no run
//! holds sits and how plain text is split into runs (`doc::canonical`), and the same print at two
//! widths. Where the reparse declines, the note's IR must be left as it was. The note's layout on
//! two screens, spliced as its IR was (`layout::splice`), must be the one the edited IR lays out
//! to, and left as it was where the splice declines.
//!
//! The bytes: the dialect (the low bit, Obsidian's), where the edit starts (two bytes, little
//! endian, wrapped to the note), how many bytes it takes out, how many it puts in, those bytes,
//! then the note.
//!
//! ```zsh
//! cargo +nightly fuzz run reparse -- -max_total_time=600 -dict=fuzz/markdown.dict
//! ```

#![no_main]

use ada::doc::{self, Dialect, Doc};
use ada::geom::Size;
use ada::layout::{self, ImageFit, Layout, LayoutParams, LineNumbers, Measure};
use ada::theme::{Glyphs, Theme};
use libfuzzer_sys::fuzz_target;

fn params(width: u16) -> LayoutParams {
    LayoutParams {
        width,
        max_width: None,
        table_mode: Default::default(),
        code_wrap: true,
        code_labels: true,
        bare: false,
        line_numbers: Default::default(),
        glyphs_gen: 0,
        properties: Default::default(),
        images: None,
    }
}

/// The screens laid out: narrow, and wide with line numbers and every link's image measured.
fn screens() -> [LayoutParams; 2] {
    let images = ImageFit {
        cell: Size::new(10, 20),
        max_rows: 6,
        screen_rows: 16,
    };
    let wide = LayoutParams {
        line_numbers: LineNumbers::All,
        images: Some(images),
        ..params(80)
    };
    [params(20), wide]
}

/// `doc` laid out on the screen `params`, each link's image 400×300 where it shows images.
fn laid_out(doc: &Doc, glyphs: &Glyphs, params: LayoutParams) -> (Measure, Layout) {
    let mut measure = Measure::new(doc, glyphs);
    if params.images.is_some() {
        for link in 0..doc.links.len() {
            measure.set_image(link as u32, Some((400, 300)));
        }
    }
    let layout = layout::layout_measured(doc, &measure, glyphs, params);
    (measure, layout)
}

/// `at` moved back to a char boundary of `text`.
fn boundary(text: &str, mut at: usize) -> usize {
    at = at.min(text.len());
    while !text.is_char_boundary(at) {
        at -= 1;
    }
    at
}

fuzz_target!(|data: &[u8]| {
    let [how, lo, hi, take, put, rest @ ..] = data else {
        return;
    };
    let put = usize::from(*put % 32).min(rest.len());
    let (ins, note) = rest.split_at(put);
    let old = String::from_utf8_lossy(note);
    let ins = String::from_utf8_lossy(ins);
    let at = boundary(
        &old,
        usize::from(u16::from_le_bytes([*lo, *hi])) % (old.len() + 1),
    );
    let to = boundary(&old, at + usize::from(*take % 64)).max(at);
    let new = format!("{}{ins}{}", &old[..at], &old[to..]);
    let dialect = match how & 1 {
        0 => Dialect::CommonMark,
        _ => Dialect::Obsidian {
            line_breaks: how & 2 != 0,
        },
    };

    let theme = Theme::builtin();
    let mut got = doc::parse_as(&old, dialect);
    let layouts = screens().map(|p| laid_out(&got, &theme.glyphs, p).1);
    let Some(spliced) = doc::reparse(&mut got, &old, &new, dialect) else {
        let was = doc::parse_as(&old, dialect);
        same(
            &format!("{got:#?}"),
            &format!("{was:#?}"),
            "left as it was",
            &old,
            &new,
        );
        return;
    };
    for mut layout in layouts {
        let was = format!("{layout:#?}");
        let (measure, want) = laid_out(&got, &theme.glyphs, layout.params);
        let at = layout.params.width;
        let (want, what) =
            match layout::splice(&mut layout, &got, &measure, &theme.glyphs, &spliced) {
                true => (
                    format!("{want:#?}"),
                    format!("the layout at {at}, spliced,"),
                ),
                false => (was, format!("the layout at {at}, not spliced,")),
            };
        same(&format!("{layout:#?}"), &want, &what, &old, &new);
    }
    let mut want = doc::parse_as(&new, dialect);
    for width in [20, 80] {
        let shown = |d: &Doc| ada::print::render(d, &theme, params(width), Default::default());
        same(
            &shown(&got),
            &shown(&want),
            &format!("printed at {width}"),
            &old,
            &new,
        );
    }
    doc::canonical(&mut got);
    doc::canonical(&mut want);
    same(
        &format!("{got:#?}"),
        &format!("{want:#?}"),
        "the IR",
        &old,
        &new,
    );
});

/// Panics where `got` isn't `want`, with the lines around their first difference.
fn same(got: &str, want: &str, what: &str, old: &str, new: &str) {
    if got == want {
        return;
    }
    let (g, w): (Vec<_>, Vec<_>) = (got.lines().collect(), want.lines().collect());
    let at = (g.iter().zip(&w))
        .position(|(a, b)| a != b)
        .unwrap_or(g.len().min(w.len()));
    let around = |l: &[&str]| l[at.saturating_sub(16)..(at + 8).min(l.len())].join("\n");
    panic!(
        "{what} differs\n{old:?}\n→ {new:?}\nreparsed:\n{}\nwhole:\n{}",
        around(&g),
        around(&w)
    );
}
