//! Snapshot and invariant tests over `tests/fixtures/` (architecture §13).

use std::fs;
use std::path::{Path, PathBuf};

use crate::geom::Size;

use super::{
    Extent, ImageFit, Layout, LayoutParams, LineNumbers, Measure, PropertiesMode, RowKind, Sort,
    TableMode, lay_out_more, lay_out_more_cut, lay_out_rest, layout, layout_marked,
    layout_measured, layout_print, relayout, relayout_cut, relayout_head, relayout_lines,
    text_width,
};
use crate::doc::{AnchorKind, BlockKind, Dialect, Task, parse, parse_as};
use crate::theme::{Glyphs, TableBorder, Theme};

fn fixtures() -> Vec<(String, String)> {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures");
    let mut paths: Vec<PathBuf> = fs::read_dir(dir)
        .expect("tests/fixtures")
        .map(|e| e.expect("dir entry").path())
        .filter(|p| p.extension().is_some_and(|e| e == "md"))
        .collect();
    paths.sort();
    paths
        .into_iter()
        .map(|p| {
            let name = p.file_stem().unwrap().to_string_lossy().into_owned();
            (name, fs::read_to_string(&p).expect("fixture"))
        })
        .collect()
}

const MODES: [TableMode; 3] = [TableMode::Auto, TableMode::Grid, TableMode::Records];

/// The sweeps below run a share of their cases under Miri, which takes from ten minutes to hours
/// for them all.
const THIN: bool = cfg!(miri);

fn params(width: u16) -> LayoutParams {
    LayoutParams {
        width,
        max_width: None,
        table_mode: TableMode::Auto,
        code_wrap: true,
        code_labels: true,
        bare: false,
        line_numbers: Default::default(),
        glyphs_gen: 0,
        properties: Default::default(),
        images: None,
    }
}

fn render(layout: &Layout) -> String {
    let mut out = String::new();
    for (i, row) in layout.rows_from(0).enumerate() {
        let src = if row.src.is_none() {
            "     ".to_owned()
        } else if row.src.start == row.src.end {
            format!("{:>5}", row.src.start)
        } else {
            format!("{:>2}-{:<2}", row.src.start, row.src.end)
        };
        out.push_str(&format!("{src}│{}\n", layout.row_text(i).trim_end()));
    }
    out
}

/// A layout built in another one's buffers is the layout built from scratch.
#[test]
fn relayout_in_spare_buffers_matches_a_fresh_layout() {
    let theme = Theme::builtin();
    let fixtures = fixtures();
    // Each layout reuses the buffers of a different document's, at another width.
    let mut spare = layout(&parse("# spare\n\n[a](b) `c`\n"), &theme.glyphs, params(30));
    for (name, md) in &fixtures {
        let doc = parse(md);
        let measure = Measure::new(&doc, &theme.glyphs);
        for width in [24, 80] {
            let fresh = layout_measured(&doc, &measure, &theme.glyphs, params(width));
            let reused = relayout(&doc, &measure, &theme.glyphs, params(width), spare);
            assert_eq!(
                format!("{fresh:?}"),
                format!("{reused:?}"),
                "{name} at {width}"
            );
            spare = reused;
        }
    }
}

/// Laid out head first, then the rest (LAY-014), whole or a slice at a time, every fixture's
/// layout is the one laid out whole, wherever the head stops, and the head's rows are the
/// whole's first: the frame drawn from the head is the whole's.
#[test]
fn a_head_and_its_rest_are_the_whole_layout() {
    let theme = Theme::builtin();
    let g = &theme.glyphs;
    let mut spare = layout(&parse("# spare\n\n[a](b) `c`\n"), g, params(30));
    let mut stopped = 0;
    for (f, (name, md)) in fixtures().iter().enumerate() {
        let doc = parse(md);
        let measure = Measure::new(&doc, g);
        let widths = [(24, false), (80, false), (80, true), (140, false)];
        for (k, &(width, numbers)) in widths.iter().enumerate() {
            // thinned (THIN): one width a fixture, another in the next
            if THIN && k != f % widths.len() {
                continue;
            }
            let p = LayoutParams {
                line_numbers: if numbers {
                    LineNumbers::All
                } else {
                    LineNumbers::Off
                },
                ..params(width)
            };
            let whole = layout_measured(&doc, &measure, g, p);
            let n = whole.row_count();
            let mut heads = match THIN {
                true => vec![1, n / 2],
                false => vec![0, 1, 5, n / 3, n / 2, n],
            };
            heads.dedup();
            for rows in heads {
                let mut head = relayout_head(&doc, &measure, g, p, spare, rows);
                let at = format!("{name} at {width}, head {rows}");
                if head.is_partial() {
                    stopped += 1;
                    assert!(head.row_count() > rows, "{at}");
                    let shown = (0..head.rows.len()).map(|r| head.row_text(r));
                    let want = (0..head.rows.len()).map(|r| whole.row_text(r));
                    assert!(shown.eq(want), "{at}");
                    let same = format!("{:?}", &whole.rows[..head.rows.len()]);
                    assert_eq!(format!("{:?}", head.rows), same, "{at}");
                }
                lay_out_rest(&mut head, &doc, &measure, g);
                assert!(!head.is_partial(), "{at}");
                assert_eq!(format!("{head:?}"), format!("{whole:?}"), "{at}");
                // the rest a slice at a time, as the event loop lays it out: a block, or a few
                let mut sliced = relayout_head(&doc, &measure, g, p, head, rows);
                let mut slices = 0;
                while sliced.is_partial() {
                    let weight = slices % 4 * 300;
                    lay_out_more(&mut sliced, &doc, &measure, g, Some(weight));
                    slices += 1;
                }
                assert_eq!(format!("{sliced:?}"), format!("{whole:?}"), "{at}, sliced");
                spare = sliced;
            }
        }
    }
    let least = if THIN { 8 } else { 100 };
    assert!(stopped > least, "heads that stopped early: {stopped}");
}

/// Cut into pieces laid out on threads of their own and stitched (LAY-015), wherever the cuts
/// fall, every fixture's layout is the one laid out on one thread: on screen and in print, its
/// images shown, the whole and a head's rest.
#[test]
fn a_layout_cut_into_pieces_is_the_whole_layout() {
    let theme = Theme::builtin();
    let g = &theme.glyphs;
    let mut cut = 0;
    // thinned (THIN): every 11th cut alone, and one width a fixture, another in the next
    let step = if THIN { 11 } else { 1 };
    for (f, (name, md)) in fixtures().iter().enumerate() {
        let doc = parse(md);
        let mut measure = Measure::new(&doc, g);
        for link in 0..doc.links.len() {
            measure.set_image(link as u32, Some((400, 300)));
        }
        let n = doc.blocks.len();
        let mut sets: Vec<Vec<usize>> = (2..n).step_by(step).map(|i| vec![i]).collect();
        sets.push((2..n).collect());
        sets.push((2..n).step_by(3).collect());
        sets.push((2..n).filter(|i| i % 2 == 1).collect());
        sets.retain(|s| !s.is_empty());
        let images = Some(ImageFit {
            cell: Size::new(10, 20),
            max_rows: 6,
            screen_rows: 16,
        });
        let widths = [(24, false, None), (80, true, images), (140, false, None)];
        for (k, &(width, numbers, images)) in widths.iter().enumerate() {
            if THIN && k != f % widths.len() {
                continue;
            }
            let p = LayoutParams {
                line_numbers: if numbers {
                    LineNumbers::All
                } else {
                    LineNumbers::Off
                },
                images,
                ..params(width)
            };
            let whole = format!("{:?}", layout_measured(&doc, &measure, g, p));
            let print = format!("{:?}", layout_print(&doc, &measure, g, p, false));
            let marked = format!("{:?}", layout_marked(&doc, &measure, g, p));
            assert_eq!(marked, whole, "{name} at {width}, marked print");
            for cuts in &sets {
                let at = format!("{name} at {width}, cut at {cuts:?}");
                let spare = Layout::empty(p);
                let pieces = relayout_cut(&doc, &measure, g, p, spare, cuts);
                assert_eq!(format!("{pieces:?}"), whole, "{at}");
                let lines = doc.line_count();
                let spare = Layout::empty(p);
                let extent = Extent::Cut(cuts, n);
                let printed = relayout_lines(&doc, &measure, g, p, spare, lines, false, extent);
                assert_eq!(format!("{printed:?}"), print, "{at}, printed");
                // a head that stops before the first cut, its rest in pieces: in a slice to the
                // last cut, then the rest, when there are two cuts after it
                let mut head = relayout_head(&doc, &measure, g, p, pieces, 0);
                if let Some(from) = head.rest {
                    let after: Vec<usize> = cuts.iter().copied().filter(|&c| c > from).collect();
                    if let [before @ .., last] = &after[..]
                        && !before.is_empty()
                    {
                        lay_out_more_cut(&mut head, &doc, &measure, g, before, *last);
                        assert_eq!(head.rest, Some(*last), "{at}, a slice");
                        lay_out_more_cut(&mut head, &doc, &measure, g, &[], n);
                    } else {
                        lay_out_more_cut(&mut head, &doc, &measure, g, &after, n);
                    }
                    assert!(!head.is_partial(), "{at}");
                    assert_eq!(format!("{head:?}"), whole, "{at}, head first");
                }
                cut += 1;
            }
        }
    }
    let least = if THIN { 20 } else { 100 };
    assert!(cut > least, "layouts cut: {cut}");
}

/// Laid out and painted a piece at a time (LAY-015), wherever the cuts fall, every fixture prints
/// as it does whole: its code's colors, line numbers and all, and cut at any row.
#[test]
fn a_print_cut_into_pieces_is_the_whole_print() {
    use crate::print::{Options, render, render_cut};
    let theme = Theme::builtin();
    let mut cut = 0;
    // thinned (THIN): every fifth cut alone, and one width a fixture, another in the next
    let step = if THIN { 5 } else { 1 };
    for (f, (name, md)) in fixtures().iter().enumerate() {
        let doc = parse(md);
        let n = doc.blocks.len();
        let mut sets: Vec<Vec<usize>> = (2..n).step_by(step).map(|i| vec![i]).collect();
        sets.push((2..n).collect());
        sets.push((2..n).step_by(3).collect());
        // one piece, and none: the whole on this thread
        sets.push(Vec::new());
        let widths = [
            (24, LineNumbers::Off),
            (80, LineNumbers::All),
            (140, LineNumbers::Off),
        ];
        for (k, &(width, line_numbers)) in widths.iter().enumerate() {
            if THIN && k != f % widths.len() {
                continue;
            }
            let p = LayoutParams {
                line_numbers,
                ..params(width)
            };
            let whole = render(&doc, &theme, p, Options::default());
            let rows = whole.lines().count();
            for (i, cuts) in sets.iter().enumerate() {
                let at = format!("{name} at {width}, cut at {cuts:?}");
                let pieces = render_cut(&doc, &theme, p, Options::default(), cuts);
                assert!(pieces.as_ref() == Some(&whole), "{at}");
                // the first rows alone, another number of them for each set of cuts
                let first = i * 7 % (rows + 2);
                let opts = Options {
                    rows: Some(first),
                    ..Options::default()
                };
                let head = render_cut(&doc, &theme, p, opts, cuts);
                assert!(
                    head == Some(render(&doc, &theme, p, opts)),
                    "{at}, {first} of {rows} rows"
                );
                cut += 1;
            }
        }
    }
    let least = if THIN { 20 } else { 100 };
    assert!(cut > least, "prints cut: {cut}");
}

/// No rows of a note from a line of it, cut into pieces: only those above the line's row, none from the
/// first line, whichever piece the line lands in (fuzz round 21).
#[test]
fn a_print_of_no_rows_in_pieces_is_the_whole_print() {
    use crate::print::{Options, render, render_cut};
    let theme = Theme::builtin();
    let md = "# a\n\nb\n\n- c\n- d\n\n```\ne\n```\n\nf\n";
    let doc = parse(md);
    let cuts: Vec<usize> = (2..doc.blocks.len()).collect();
    let mut cut = 0;
    for line in 0..=doc.line_count() {
        let opts = Options {
            align: Some(line),
            rows: Some(0),
            ..Options::default()
        };
        let whole = render(&doc, &theme, params(40), opts);
        if let Some(pieces) = render_cut(&doc, &theme, params(40), opts, &cuts) {
            assert_eq!(pieces, whole, "line {line}");
            cut += 1;
        }
    }
    assert!(cut > 4, "prints cut: {cut}");
}

/// A preview, `--line` and `--match` and all, is the first rows of the print that lays out the whole note:
/// laid out only as far as they go (PRN-010), in pieces, and of a note read only to a line, its rest
/// printed after where it has too few rows (PRN-013).
#[test]
fn a_preview_is_the_first_rows_of_the_whole_print() {
    use std::io::Write;

    use crate::doc::parse_head;
    use crate::git::LineMarks;
    use crate::print::{Options, Past, render, render_cut, write, write_head};
    use crate::search::compile;
    let theme = Theme::builtin();
    let g = &theme.glyphs;
    // a letter in most rows, one in few, and what links and math hide
    let patterns = ["e", "th", "http|frac|md"].map(|p| compile(p).unwrap());
    let (mut cut, mut headed, mut short) = (0, 0, 0);
    let (step, few) = if THIN { (23, 3) } else { (1, usize::MAX) };
    let marks = LineMarks::new(
        "@@ -3,2 +3,4 @@\n@@ -9,2 +11,0 @@\n@@ -20 +20 @@\n",
        "",
        false,
    );
    // the definitions of footnotes first, which show last, and blank lines and comments, which don't
    let footnotes = "[^a]: one\n\n    two\n\na[^b]\n\n<!-- x\n\ny -->\n\n\n\nb[^a]\n\n[^b]: three\n\n\
        - c\n\n  d\n\n\n";
    // and a `\r` alone, which ends lines of code past its block's last and the note's
    let returns = "a\n\n```\nx\ry\rz\n1\r2\r3\r4\r5\r6\n```\n\nb\n\nc\n\n```\n\r\r\r\r\r\rd\n```\n";
    let mut notes = vec![
        ("footnotes".to_owned(), footnotes.to_owned()),
        ("returns".to_owned(), returns.to_owned()),
    ];
    notes.extend(fixtures());
    for (name, md) in notes.iter().take(few) {
        let doc = parse(md);
        let n = doc.blocks.len();
        let text = md.as_str().into();
        for (width, line_numbers) in [(30, LineNumbers::Off), (100, LineNumbers::All)] {
            let p = LayoutParams {
                line_numbers,
                ..params(width)
            };
            let laid_out = layout(&doc, g, p);
            for (i, line) in (0..doc.line_count() + 8).step_by(step).enumerate() {
                let align = (i % 5 != 0).then_some(line);
                let matches = patterns.get(i % 4);
                // none at times, at a line too
                let rows = i * 7 % 40 * usize::from(i % 6 != 0);
                let gutter = (i % 3 == 2).then_some(&marks);
                let whole = Options {
                    align,
                    matches,
                    gutter,
                    ..Options::default()
                };
                let opts = Options {
                    rows: Some(rows),
                    ..whole
                };
                let at = format!(
                    "{name} at {width}, line {align:?}, {rows} rows, match {}",
                    i % 4
                );
                // the rows are counted from the one the line lands on, which is output line `line`
                let landed = align.filter(|&l| laid_out.row_for_line(l).is_some());
                let most = rows + landed.map_or(0, |l| (l as usize).saturating_sub(1));
                let want: String = render(&doc, &theme, p, whole)
                    .split_inclusive('\n')
                    .take(most)
                    .collect();
                assert!(render(&doc, &theme, p, opts) == want, "{at}");
                // pieces have no gutter
                let cuts: Vec<usize> = (2..n).step_by(i % 4 + 1).collect();
                if gutter.is_none()
                    && let Some(pieces) = render_cut(&doc, &theme, p, opts, &cuts)
                {
                    assert!(pieces == want, "{at}, in pieces");
                    cut += 1;
                }
                // read to a line before those rows' end, and past it
                for lines in [line / 2, line + 2 * rows as u32] {
                    let (mut head, rest) = parse_head(&text, Dialect::CommonMark, lines);
                    let Some(rest) = rest else { continue };
                    let mut out = Vec::new();
                    if let Some(lines) = write_head(&head, &theme, p, opts, &mut out).unwrap() {
                        assert_eq!(out.iter().filter(|&&b| b == b'\n').count(), lines, "{at}");
                        rest.finish(&mut head);
                        let mut past = Past {
                            lines,
                            to: &mut out,
                        };
                        write(&head, &theme, p, opts, &mut past).unwrap();
                        past.flush().unwrap();
                        short += 1;
                    }
                    assert!(out == want.as_bytes(), "{at}, read to line {lines}");
                    headed += 1;
                }
            }
        }
    }
    let least = if THIN { (3, 3, 1) } else { (300, 500, 200) };
    assert!(
        cut > least.0 && headed > least.1 && short > least.2,
        "in pieces {cut}, of a head {headed}, too few rows {short}"
    );
}

/// [`plan`](super::plan) cuts a large note into pieces that shrink as they go, none over the most
/// a piece weighs, none before block 2 nor under the least piece but the last, and none past the
/// range's end; a light range and a small note go on one thread.
// Not under Miri: its 2 MB note's parse takes it past half an hour, the counts below are that note's,
// and `plan` itself is arithmetic, no `unsafe`; the parse's scans have tests of their own there
#[test]
#[cfg_attr(miri, ignore)]
fn a_large_note_is_planned_in_shrinking_pieces() {
    let para = "word ".repeat(200);
    let md: String = (0..2000).map(|i| format!("# h{i}\n\n{para}\n\n")).collect();
    let doc = parse(&md);
    let n = doc.blocks.len();
    let plan_of = |doc, range, cores| super::plan(doc, range, super::PIECE_WEIGHT, || cores);
    let one = plan_of(&doc, 0..n, 1);
    assert!(one.threads == 1 && one.cuts.is_empty(), "one core: {one:?}");
    let plan = plan_of(&doc, 0..n, 4);
    assert_eq!(plan.threads, 4);
    let cuts = &plan.cuts;
    let mut sizes: Vec<usize> = cuts.windows(2).map(|w| w[1] - w[0]).collect();
    sizes.insert(0, cuts[0]);
    // a heading and its paragraph weigh ~1,200: the most a piece weighs is ~27 of them, the least
    // ~14
    assert!(sizes.windows(2).all(|w| w[1] <= w[0] + 1), "{sizes:?}");
    assert!(sizes.iter().all(|&s| (26..=58).contains(&s)), "{sizes:?}");
    assert!(sizes[0] >= 52, "{sizes:?}");
    assert!(n - cuts[cuts.len() - 1] < 60, "{cuts:?} of {n}");
    // 1,200 blocks, ~720K: two threads
    let slice = plan_of(&doc, 400..1600, 4);
    assert_eq!(slice.threads, 2, "{slice:?}");
    assert!(
        slice.cuts.iter().all(|c| (401..1600).contains(c)),
        "{slice:?}"
    );
    assert!((450..=460).contains(&slice.cuts[0]), "{slice:?}");
    let rest = plan_of(&doc, n - 3..n, 8);
    assert!(rest.threads == 1 && rest.cuts.is_empty(), "light: {rest:?}");
    let small = parse("# a\n\nb\n\nc\n\nd\n");
    let unasked = || -> usize { panic!("a small note asks for the cores (INIT-012)") };
    let small = super::plan(&small, 0..small.blocks.len(), super::PIECE_WEIGHT, unasked);
    assert!(small.threads == 1 && small.cuts.is_empty());
}

/// Print's layout is the screen's without the search segments and link hits (MEM-05).
#[test]
fn print_layout_is_the_screen_layout_without_search_and_hits() {
    let theme = Theme::builtin();
    for (name, md) in &fixtures() {
        let doc = parse(md);
        let measure = Measure::new(&doc, &theme.glyphs);
        for width in [24, 80] {
            let mut screen = layout_measured(&doc, &measure, &theme.glyphs, params(width));
            let print = layout_print(&doc, &measure, &theme.glyphs, params(width), false);
            assert!(print.search.is_empty() && print.hits.is_empty(), "{name}");
            assert!(print.row_segs.is_empty(), "{name}");
            // as `hits_on` seeks them
            assert!(screen.hits.is_sorted_by_key(|h| h.row), "{name}");
            screen.search.clear();
            screen.row_segs.clear();
            screen.hits.clear();
            assert_eq!(
                format!("{screen:?}"),
                format!("{print:?}"),
                "{name} at {width}"
            );
        }
    }
}

/// The forced table modes, at the widths where they differ from `auto`.
#[test]
fn table_mode_snapshots() {
    let theme = Theme::builtin();
    let text =
        fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/tables.md"))
            .expect("fixture");
    let doc = parse(&text);
    for (mode, width) in [(TableMode::Grid, 40), (TableMode::Records, 80)] {
        let l = layout(
            &doc,
            &theme.glyphs,
            LayoutParams {
                table_mode: mode,
                ..params(width)
            },
        );
        insta::assert_snapshot!(format!("tables-{}@{width}", mode.name()), render(&l));
    }
}

/// Code in no-wrap mode: one row per line, in a fixed window that paint slices.
#[test]
fn code_nowrap_snapshot() {
    let theme = Theme::builtin();
    let text =
        fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/code.md"))
            .expect("fixture");
    let doc = parse(&text);
    let l = layout(
        &doc,
        &theme.glyphs,
        LayoutParams {
            code_wrap: false,
            ..params(40)
        },
    );
    insta::assert_snapshot!("code-nowrap@40", render(&l));
    let long = l
        .code
        .iter()
        .find(|c| c.width > c.window.into())
        .expect("the rust block has a long line");
    assert_eq!(long.window, 40 - 2 * 2 - 2);
    assert!(long.max_x() > 0);
    assert!(l.code.iter().all(|c| c.window == long.window));
}

#[test]
fn code_rows_know_their_byte_offsets() {
    let theme = Theme::builtin();
    let doc = parse("```rust\nlet x = \"abcdefghijklmnopqrstuvwxyz\";\n```\n");
    let l = layout(&doc, &theme.glyphs, params(20));
    let rows: Vec<_> = l
        .rows
        .iter()
        .enumerate()
        .filter_map(|(i, r)| match r.kind {
            RowKind::Code { line, from, .. } => Some((line, from, i)),
            _ => None,
        })
        .collect();
    let mut joined = String::new();
    for &(line, from, i) in &rows {
        assert_eq!(line, 0);
        assert_eq!(from as usize, joined.len());
        let code: String = l
            .spans(i)
            .filter(|(_, s)| s.key == crate::theme::StyleKey::CodeText)
            .map(|(t, _)| t)
            .collect();
        joined.push_str(&code);
    }
    assert!(rows.len() > 1);
    assert_eq!(joined, "let x = \"abcdefghijklmnopqrstuvwxyz\";");
}

/// A file of code is its lines alone, viewed or printed; a fenced block in a note keeps its
/// label and bottom rows.
#[test]
fn a_whole_file_has_no_frame() {
    let theme = Theme::builtin();
    let text = "fn main() {\n    run();\n}\n";
    let file = crate::doc::file::code(text, Some("Rust"));
    let kinds = |doc: &crate::doc::Doc, labels| {
        let params = LayoutParams {
            code_labels: labels,
            ..params(40)
        };
        let l = layout(doc, &theme.glyphs, params);
        let kinds: Vec<_> = (l.rows_from(0))
            .map(|r| matches!(r.kind, RowKind::Code { .. }))
            .collect();
        (kinds, l.row_text(0).trim().to_owned())
    };
    let (rows, first) = kinds(&file, true);
    assert_eq!(rows, [true; 3]);
    assert_eq!(first, "fn main() {");
    assert_eq!(kinds(&file, false).0, [true; 3]);
    let note = parse(&format!("```rust\n{text}```\n"));
    let (rows, label) = kinds(&note, true);
    assert_eq!(rows, [false, true, true, true, false]);
    assert_eq!(label, "rust");
}

#[test]
fn fixture_snapshots() {
    let theme = Theme::builtin();
    for (name, text) in fixtures() {
        let doc = parse(&text);
        for width in [40, 80, 135] {
            let l = layout(&doc, &theme.glyphs, params(width));
            insta::assert_snapshot!(format!("{name}@{width}"), render(&l));
        }
    }
}

/// Every row that renders content maps to source, mapping is monotonic outside the footnote
/// section, and no row is wider than the terminal.
#[test]
fn mapping_and_width_invariants() {
    let theme = Theme::builtin();
    let mut combos = Vec::new();
    for width in [12, 20, 40, 80, 135, 200] {
        for table_mode in MODES {
            for code_wrap in [true, false] {
                combos.push((width, table_mode, code_wrap));
            }
        }
    }
    // thinned (THIN): every 13th of the 36, from another one in each fixture, so the fixtures share
    // them out
    let step = if THIN { 13 } else { 1 };
    for (f, (name, text)) in fixtures().into_iter().enumerate() {
        let doc = parse(&text);
        let footnotes = doc
            .blocks
            .iter()
            .position(|b| matches!(b.kind, BlockKind::FootnoteDefs));
        let map = crate::search::SearchMap::build(&doc);
        let from = f % step;
        for &(width, table_mode, code_wrap) in combos.iter().skip(from).step_by(step) {
            let p = LayoutParams {
                table_mode,
                code_wrap,
                ..params(width)
            };
            let l = layout(&doc, &theme.glyphs, p);
            let what = format!("{name}@{width} {table_mode:?} wrap={code_wrap}");
            check_invariants(&l, footnotes, &what);
            check_search_segs(&l, &map, &what);
        }
    }
}

/// Every search segment shows exactly its stretch of the unit's text, where it says it does.
pub(crate) fn check_search_segs(l: &Layout, map: &crate::search::SearchMap, what: &str) {
    let mut last = 0;
    for (i, seg) in l.segs(0..l.seg_count()) {
        assert_eq!(l.seg(i), seg, "{what}: segment {i}");
        let r = l.seg_row(i);
        assert!(
            r >= last,
            "{what}: segment {i} on row {r}, after row {last}'s"
        );
        assert!(
            l.row_segs(r..r + 1).contains(&i),
            "{what}: row {r} without segment {i}"
        );
        for from in [0, last, r, r + 1] {
            assert_eq!(
                l.seg_row_from(i, from),
                r,
                "{what}: segment {i} from row {from}"
            );
        }
        last = r;
        let row = l.row(r);
        if !l.params.code_wrap && matches!(row.kind, RowKind::Code { .. }) {
            continue;
        }
        let unit = map.unit_text(seg.unit);
        let Some(expected) = unit.get(seg.start as usize..seg.end as usize) else {
            panic!("{what}: {seg:?} is outside its unit {unit:?}");
        };
        let expected = expected.replace(super::wrap::NBSP, " ");
        let width = unicode_width::UnicodeWidthStr::width(expected.as_str());
        // Columns as layout counts them: string widths, which treat emoji sequences as one.
        // Code keeps its NBSPs, which paint shows as spaces (LAY-025).
        let text = l.row_text(r as usize).replace(super::wrap::NBSP, " ");
        let col = |i: usize| unicode_width::UnicodeWidthStr::width(&text[..i]);
        let mut bounds = (0..=text.len()).filter(|&i| text.is_char_boundary(i));
        let start = seg.col as usize;
        let a = bounds.clone().find(|&i| col(i) >= start);
        // zero-width characters such as joiners belong to what precedes them
        let b = bounds.rfind(|&i| col(i) <= start + width);
        let (Some(a), Some(b)) = (a, b) else {
            panic!("{what}: {seg:?} runs past row {text:?}");
        };
        assert_eq!(&text[a..b], expected, "{what}: {seg:?} in row {text:?}");
    }
}

pub(crate) fn check_invariants(l: &Layout, footnote_block: Option<usize>, what: &str) {
    let rows = l.row_count() as usize;
    let end = footnote_block.map_or(rows, |b| l.block_rows[b].start as usize);
    let mut last = 0;
    for (i, row) in l.rows_from(0).enumerate() {
        let text = l.row_text(i);
        let width: u16 = l.spans(i).map(|(_, s)| s.width).sum();
        // A no-wrap code span is a window onto its whole line, so only its width is fixed.
        let window = !l.params.code_wrap && matches!(row.kind, RowKind::Code { .. });
        if !window {
            assert_eq!(
                usize::from(width),
                unicode_width::UnicodeWidthStr::width(text.as_str()),
                "{what} row {i}: span widths disagree with the text"
            );
        }
        // A diagram row holds its whole line; paint shows the block's window of it.
        if let RowKind::Diagram { block, x } = row.kind {
            let info = l.code[block as usize];
            assert!(
                l.params.width < 20 || x.saturating_add(info.window) <= l.params.width,
                "{what} row {i}: a {}-column window from column {x}",
                info.window
            );
        } else if l.params.width >= 20 {
            assert!(
                width <= l.params.width,
                "{what} row {i} is {width} wide: {text:?}"
            );
        }
        if matches!(row.kind, RowKind::Code { .. })
            || (matches!(row.kind, RowKind::Text | RowKind::Striped { .. })
                && !text.trim().is_empty())
        {
            assert!(!row.src.is_none(), "{what} row {i} has no source: {text:?}");
        }
        if i < end && !row.src.is_none() {
            assert!(
                row.src.start >= last,
                "{what} row {i} goes back from line {last} to {}: {text:?}",
                row.src.start
            );
            last = row.src.start;
        }
    }
}

#[test]
fn max_width_limits_prose_but_not_tables() {
    let theme = Theme::builtin();
    let text = "word ".repeat(40)
        + "\n\n| a | b |\n|---|---|\n| "
        + &"x".repeat(60)
        + " | "
        + &"y".repeat(40)
        + " |\n";
    let doc = parse(&text);
    let l = layout(
        &doc,
        &theme.glyphs,
        LayoutParams {
            max_width: Some(60),
            ..params(140)
        },
    );
    let widest = |range: std::ops::Range<u32>| {
        range
            .map(|r| l.row_text(r as usize).trim_end().chars().count())
            .max()
            .unwrap_or(0)
    };
    assert!(widest(l.block_rows[0].clone()) <= 58);
    assert!(widest(l.block_rows[1].clone()) > 100);
}

#[test]
fn grid_rows_cover_header_and_body() {
    let theme = Theme::builtin();
    let doc = parse("text\n\n| a | b |\n|---|---|\n| 1 | 2 |\n| 3 | 4 |\n\n| only |\n|---|\n");
    let l = layout(&doc, &theme.glyphs, params(80));
    assert_eq!(
        l.grids.len(),
        1,
        "a header-only table has nothing to scroll"
    );
    let g = &l.grids[0];
    let header: Vec<_> = g.header.clone().map(|r| l.row_text(r as usize)).collect();
    assert_eq!(header.len(), 2);
    assert!(header[0].contains("│ a │ b │"));
    assert!(header[1].contains("├───┼───┤"));
    assert!(l.row_text(g.end as usize - 1).contains("│ 3 │ 4 │"));
    assert!(l.row_text(g.end as usize).contains("╰───┴───╯"));
}

/// A bordered grid draws the sort mark on the rule under its header; without a border, and on
/// cards, it sits in the padding after the header. Either way a one-cell mark leaves the table as
/// wide as it was.
#[test]
fn sort_marks_sit_on_the_rule_or_in_the_header_padding() {
    let rows = |md: &str, glyphs: &Glyphs, sort: Option<Sort>, table_mode| {
        let doc = parse(md);
        let mut measure = Measure::new(&doc, glyphs);
        measure.set_sort(&doc, doc.tables()[0], sort);
        let p = LayoutParams {
            table_mode,
            ..params(40)
        };
        let l = layout_measured(&doc, &measure, glyphs, p);
        let row = |r| l.row_text(r).trim().to_owned();
        (0..l.rows.len()).map(row).collect::<Vec<_>>()
    };
    let md = "| Name | Size |\n|---|--:|\n| beta | 10 |\n| alpha | 9 |\n";
    let by_size = Some(Sort {
        col: 1,
        second: false,
        desc: true,
    });
    let by_name = Some(Sort {
        col: 0,
        second: false,
        desc: false,
    });
    let mut glyphs = Theme::builtin().glyphs;
    let unsorted = rows(md, &glyphs, None, TableMode::Grid);
    assert_eq!(unsorted[1..3], ["│ Name  │ Size │", "├───────┼──────┤"]);
    // at the right end of its column's stretch of the rule, the header row untouched
    assert_eq!(
        rows(md, &glyphs, by_size, TableMode::Grid)[1..3],
        ["│ Name  │ Size │", "├───────┼────▼─┤"]
    );
    assert_eq!(
        rows(md, &glyphs, by_name, TableMode::Grid)[1..3],
        ["│ Name  │ Size │", "├─────▲─┼──────┤"]
    );
    // a header alone has it on the bottom edge
    let alone = "| Name | Size |\n|---|--:|\n";
    assert_eq!(
        rows(alone, &glyphs, by_size, TableMode::Grid)[1..3],
        ["│ Name │ Size │", "╰──────┴────▼─╯"]
    );
    // cards have no rule under the header
    let cards = rows(md, &glyphs, by_name, TableMode::Records);
    assert!(cards.contains(&"│ Name▲ alpha".to_owned()), "{cards:#?}");
    assert!(cards.contains(&"│ Size  9".to_owned()), "{cards:#?}");

    glyphs.table_border = TableBorder::Ascii;
    assert_eq!(
        rows(md, &glyphs, by_size, TableMode::Grid)[1..3],
        ["| Name  | Size |", "+-------+----▼-+"]
    );

    // snug when the header fills its column, a space off it when there's room
    glyphs.table_border = TableBorder::None;
    assert_eq!(rows(md, &glyphs, None, TableMode::Grid)[0], "Name   Size");
    assert_eq!(
        rows(md, &glyphs, by_size, TableMode::Grid)[0],
        "Name   Size▼"
    );
    assert_eq!(
        rows(md, &glyphs, by_name, TableMode::Grid)[0],
        "Name ▲ Size"
    );

    // a wider mark comes out of the slack when the column has some, and widens it otherwise
    glyphs.sort_mark = ["↑↑".into(), "↓↓".into()];
    assert_eq!(
        rows(md, &glyphs, by_size, TableMode::Grid)[0],
        "Name   Size↓↓"
    );
    assert_eq!(
        rows(md, &glyphs, by_name, TableMode::Grid)[0],
        "Name↑↑ Size"
    );
    let cards = rows(md, &glyphs, by_name, TableMode::Records);
    assert!(cards.contains(&"1.".to_owned()), "{cards:#?}");
    assert!(cards.contains(&"Name↑↑ alpha".to_owned()), "{cards:#?}");
    assert!(cards.contains(&"Size   9".to_owned()), "{cards:#?}");

    // on the rule it gives up the cell clear of the junction before it widens anything
    glyphs.table_border = TableBorder::Rounded;
    assert_eq!(
        rows(md, &glyphs, by_size, TableMode::Grid)[1..3],
        ["│ Name  │ Size │", "├───────┼───↓↓─┤"]
    );
    glyphs.sort_mark = ["↑↑↑↑↑↑".into(), "↓↓↓↓↓↓".into()];
    assert_eq!(
        rows(md, &glyphs, by_size, TableMode::Grid)[1..3],
        ["│ Name  │ Size │", "├───────┼↓↓↓↓↓↓┤"]
    );
    // and goes without it when it's wider than the stretch
    glyphs.sort_mark = ["↑↑↑↑↑↑↑".into(), "↓↓↓↓↓↓↓".into()];
    assert_eq!(
        rows(md, &glyphs, by_size, TableMode::Grid)[1..3],
        unsorted[1..3]
    );
}

/// FEAT-019 with a mark wider than its padding: the header wraps short of the mark, at the floor
/// the mark widens, so the body keeps the room.
#[test]
fn a_wrapping_header_keeps_its_sort_mark() {
    let md = "| Fuzz target name | Crashes found | Notes |\n|---|---|---|\n\
              | layout | 0 | Ran for six hours on twelve cores. Nothing new turned up in the table code. |\n\
              | session | 3 | The replay target found a slow path in search. It was fixed the next day. |\n";
    let doc = parse(md);
    let mut glyphs = Theme::builtin().glyphs;
    glyphs.table_border = TableBorder::None;
    glyphs.sort_mark = ["↑↑".into(), "↓↓".into()];
    let mut measure = Measure::new(&doc, &glyphs);
    let sort = Sort {
        col: 1,
        second: false,
        desc: true,
    };
    measure.set_sort(&doc, doc.tables()[0], Some(sort));
    let l = layout_measured(&doc, &measure, &glyphs, params(60));
    let rows: Vec<String> = (0..l.rows.len())
        .map(|r| l.row_text(r).trim().to_owned())
        .collect();
    // `Crashes` at its floor, 7 and the mark's extra cell; `Fuzz target` on one line, as `Notes`
    // takes three lines a row either way
    assert_eq!(
        rows[..3],
        [
            "Fuzz target  Crashes   Notes",
            "name         found ↓↓",
            "session      3         The replay target found a slow",
        ]
    );
    assert_eq!(rows.len(), 8, "{rows:#?}");
}

/// Every other body row is striped, on every terminal row it takes, inside the outer borders.
#[test]
fn alternate_rows_are_striped() {
    let theme = Theme::builtin();
    let md = "| k | v |\n|---|---|\n| a | one |\n| b | two words that wrap |\n| c | three |\n";
    let doc = parse(md);
    let striped = |l: &Layout| -> Vec<String> {
        l.rows
            .iter()
            .enumerate()
            .filter_map(|(i, r)| {
                let cols = r.stripe()?;
                let text: String = l
                    .row_text(i)
                    .chars()
                    .skip(cols.start as usize)
                    .take((cols.end - cols.start) as usize)
                    .collect();
                Some(text)
            })
            .collect()
    };
    let grid = layout(&doc, &theme.glyphs, params(20));
    assert_eq!(striped(&grid), [" b │ two words    ", "   │ that wrap    "]);
    let records = layout(
        &doc,
        &theme.glyphs,
        LayoutParams {
            table_mode: TableMode::Records,
            ..params(30)
        },
    );
    let rows = striped(&records);
    assert_eq!(rows.len(), 2, "the second card's fields: {rows:?}");
    assert!(rows[0].starts_with(" k  b"), "{rows:?}");
}

#[test]
fn cells_keep_links_and_styles_when_wrapped() {
    let theme = Theme::builtin();
    let doc = parse(
        "| k | v |\n|---|---|\n| x | see [the long link text](a.md) and **bold words here** |\n",
    );
    let l = layout(
        &doc,
        &theme.glyphs,
        LayoutParams {
            table_mode: TableMode::Grid,
            ..params(30)
        },
    );
    let linked: String = l
        .hits
        .iter()
        .map(|h| {
            let row = l.row_text(h.row as usize);
            row.chars()
                .skip(h.cols.start as usize)
                .take((h.cols.end - h.cols.start) as usize)
                .collect::<String>()
        })
        .collect::<Vec<_>>()
        .join(" ");
    assert_eq!(linked, "the long link text");
    let bold: Vec<_> = (0..l.rows.len())
        .flat_map(|r| l.spans(r))
        .filter(|(_, s)| s.inline.contains(crate::doc::InlineStyle::STRONG))
        .map(|(t, _)| t.trim().to_owned())
        .collect();
    assert_eq!(bold.join(" "), "bold words here");
}

#[test]
fn hits_cover_link_text() {
    let theme = Theme::builtin();
    let doc = parse("see [the docs](x.md) and [[wiki]]\n");
    let l = layout(&doc, &theme.glyphs, params(80));
    let texts: Vec<_> = l
        .hits
        .iter()
        .map(|h| {
            let row = l.row_text(h.row as usize);
            row.chars()
                .skip(h.cols.start as usize)
                .take((h.cols.end - h.cols.start) as usize)
                .collect::<String>()
        })
        .collect();
    assert_eq!(texts, ["the docs", "wiki"]);
}

/// A key cut to its column stays in it when an emoji takes more columns beside U+FE0F than
/// alone: cut by the characters' own widths it came out wider, and its padding underflowed
/// (fuzz, `render`, 2026-11-22).
#[test]
fn a_key_with_emoji_presentation_is_cut_to_its_column() {
    let theme = Theme::builtin();
    let doc = parse("---\n\"🎙\u{fe0f}🎙\u{fe0f}ab\": x\n---\n");
    for width in 4..20 {
        let l = layout(&doc, &theme.glyphs, params(width));
        assert!(l.row_count() > 0);
    }
    let text = render(&layout(&doc, &theme.glyphs, params(12)));
    // the column is 4: the first emoji's 2, then one of the second's, then `…`
    assert!(text.contains("🎙\u{fe0f}🎙…  x"), "{text}");
}

/// A note's properties (ADR-46): rows of a key and its value, the rest counted; hidden, they
/// leave no gap; as source, the front matter as written.
#[test]
fn properties_show_hide_and_show_as_written() {
    let theme = Theme::builtin();
    let mut md = String::from("---\ntitle: T\ntags: [a, b]\n");
    for i in 0..8 {
        md.push_str(&format!("k{i}: v{i}\n"));
    }
    md.push_str("---\n# Body\n");
    let doc = parse(&md);
    let shown = |properties| {
        let p = LayoutParams {
            properties,
            ..params(40)
        };
        render(&layout(&doc, &theme.glyphs, p))
    };
    assert_eq!(
        shown(PropertiesMode::Show),
        "    2│  title  T
    3│  tags   #a #b
    4│  k0     v0
    5│  k1     v1
    6│  k2     v2
    7│  k3     v3
 8-11│  +4 more
     │
   13│   Body
"
    );
    assert_eq!(shown(PropertiesMode::Hide), "   13│   Body\n");
    let source = shown(PropertiesMode::Source);
    assert!(source.contains("│   title: T"), "{source}");
    assert!(source.ends_with("     │\n   13│   Body\n"), "{source}");
    // seven rows show whole: the row counting one more would take one's place
    let doc = parse("---\na: 1\nb: 2\nc: 3\nd: 4\ne: 5\nf: 6\ng: 7\n---\n");
    let l = layout(&doc, &theme.glyphs, params(40));
    assert_eq!(l.row_count(), 7);
    // a value wraps under itself, and a long key is cut to a third of the width
    let doc =
        parse("---\nshort: one two three four five six seven\nwhat a long key this is: x\n---\n");
    let l = layout(&doc, &theme.glyphs, params(40));
    let rows: Vec<String> = (0..l.rows.len())
        .map(|r| l.row_text(r).trim_end().to_owned())
        .collect();
    assert_eq!(
        rows,
        [
            "  short         one two three four",
            "                five six seven",
            "  what a long…  x",
        ]
    );
    // a value takes three rows at most, the third saying how many more lines it has
    let items: Vec<String> = (0..40).map(|i| format!("item{i}")).collect();
    let doc = parse(&format!("---\nlist: [{}]\n---\n", items.join(", ")));
    let l = layout(&doc, &theme.glyphs, params(40));
    assert_eq!(
        render(&l),
        "    2│  list  item0, item1, item2, item3,
    2│        item4, item5, item6, item7,
    2│        +10 more lines
"
    );
}

#[test]
fn anchors_map_to_rows() {
    let theme = Theme::builtin();
    let doc = parse("# One\n\ntext\n\n## Two\n\nnote[^n]\n\n[^n]: the note\n");
    let l = layout(&doc, &theme.glyphs, params(80));
    let rows: Vec<String> = l
        .anchor_rows
        .iter()
        .map(|&r| l.row_text(r as usize).trim().to_owned())
        .collect();
    assert_eq!(rows, ["One", "## Two", "[1] the note"]);
}

#[test]
fn block_ids_map_to_their_blocks_rows() {
    let theme = Theme::builtin();
    let md = "# One\n\ntext ^para\n\n- a\n- b ^item\n\n| | x |\n|---|---|\n| y | z |\n\n^table\n";
    let doc = parse_as(md, Dialect::Obsidian { line_breaks: false });
    let l = layout(&doc, &theme.glyphs, params(80));
    let rows: Vec<String> = (doc.anchors.iter())
        .map(|a| match a.kind {
            AnchorKind::Block { unit, .. } => l.block_row(unit),
            _ => None,
        })
        .map(|r| r.map_or(String::new(), |r| l.row_text(r as usize).trim().to_owned()))
        .collect();
    // a table whose first cell is empty: its first row with text
    assert_eq!(rows[1..3], ["text", "• b"]);
    assert!(rows[3].contains('x'), "{}", rows[3]);
}

#[test]
fn task_statuses_draw_their_own_boxes() {
    let theme = Theme::builtin();
    let md = "- [ ] open\n- [x] done\n- [/] doing\n- [-] dropped\n- [>] moved\n- [<] planned\n\
              - [!] urgent\n- [?] unsure\n- [*] starred\n";
    let doc = parse(md);
    let l = layout(&doc, &theme.glyphs, params(80));
    let rows: Vec<String> = (0..l.rows.len())
        .map(|r| l.row_text(r).trim().to_owned())
        .collect();
    assert_eq!(
        rows,
        [
            "[ ] open",
            "[✓] done",
            "[◐] doing",
            "[–] dropped",
            "[→] moved",
            "[←] planned",
            "[!] urgent",
            "[?] unsure",
            "[★] starred"
        ]
    );
    // every box as wide as GFM's, so the tasks' text lines up
    for c in Task::STATUSES {
        let (glyph, _) = theme.glyphs.task_box(Task::Status(c));
        assert_eq!(
            text_width(glyph),
            text_width(&theme.glyphs.task[1]),
            "{glyph}"
        );
    }
}

/// The invariants over a real corpus: `ADA_CORPUS=~/opt/birb-vault cargo test -- --ignored`.
#[test]
#[ignore = "needs ADA_CORPUS"]
fn corpus_invariants() {
    let root = PathBuf::from(std::env::var_os("ADA_CORPUS").expect("ADA_CORPUS"));
    let mut stack = vec![root];
    let mut notes = 0;
    let theme = Theme::builtin();
    while let Some(dir) = stack.pop() {
        for entry in fs::read_dir(&dir).expect("readable corpus").flatten() {
            let path = entry.path();
            if path
                .file_name()
                .is_some_and(|n| n.to_string_lossy().starts_with('.'))
            {
                continue;
            }
            if path.is_dir() {
                stack.push(path);
            } else if path.extension().is_some_and(|e| e == "md")
                && let Ok(text) = fs::read_to_string(&path)
            {
                let doc = parse(&text);
                let footnotes = doc
                    .blocks
                    .iter()
                    .position(|b| matches!(b.kind, BlockKind::FootnoteDefs));
                let map = crate::search::SearchMap::build(&doc);
                for width in [40, 80, 135] {
                    for (table_mode, code_wrap) in
                        MODES.iter().flat_map(|&m| [(m, true), (m, false)])
                    {
                        let p = LayoutParams {
                            table_mode,
                            code_wrap,
                            ..params(width)
                        };
                        let l = layout(&doc, &theme.glyphs, p);
                        let what =
                            format!("{}@{width} {table_mode:?} wrap={code_wrap}", path.display());
                        check_invariants(&l, footnotes, &what);
                        check_search_segs(&l, &map, &what);
                    }
                }
                notes += 1;
            }
        }
    }
    assert!(notes > 0);
}

/// Of any height, one that `--height` says too.
#[test]
fn an_image_takes_60_percent_of_the_screen() {
    for (screen, most) in [(0, 1), (10, 6), (21_846, 13_107), (u16::MAX, 39_321)] {
        assert_eq!(ImageFit::on(Size::new(10, 20), screen).max_rows, most);
    }
}

#[test]
fn block_images_reserve_rows_once_their_size_is_known() {
    let theme = Theme::builtin();
    let doc = parse("intro\n\n![a cat](cat.png)\n\n> ![](deep/dog.jpg)\n\n![gone](x.png)\n");
    let mut measure = Measure::new(&doc, &theme.glyphs);
    measure.set_image(0, Some((400, 300)));
    measure.set_image(1, Some((4000, 1000)));
    let p = LayoutParams {
        images: Some(ImageFit {
            cell: Size::new(10, 20),
            max_rows: 10,
            screen_rows: 16,
        }),
        ..params(60)
    };
    let l = layout_measured(&doc, &measure, &theme.glyphs, p);
    check_invariants(&l, None, "images");
    insta::assert_snapshot!(render(&l));

    // 40×15 cells, cut to 10 rows; the quoted one is cut to the 54 columns inside the bar
    let slots: Vec<_> = l.images.iter().map(|s| (s.link, s.x, s.size)).collect();
    assert_eq!(slots, [(0, 2, Size::new(27, 10)), (1, 4, Size::new(54, 7))]);
    let cat = l.images[0].row as usize;
    assert!(
        l.rows[cat..cat + 10]
            .iter()
            .all(|r| r.kind == RowKind::Image { slot: 0 })
    );
    assert_eq!(l.row_text(cat + 10).trim(), "🖼 a cat");
    assert_eq!(
        l.hits.iter().filter(|h| h.link == 0).count(),
        1,
        "the caption is the link"
    );

    // without images, or before their headers are read, they are lines of text
    let text = layout(&doc, &theme.glyphs, params(60));
    assert!(text.images.is_empty());
    assert!(text.row_text(2).contains("🖼 a cat (cat.png)"));
}

/// Obsidian's `|100` caps an image's pixels before it's fit to cells, and never enlarges it
/// (OBS-008).
#[test]
fn obsidians_image_sizes_cap_block_images() {
    let theme = Theme::builtin();
    let doc = parse("![[cat.png|100]]\n\n![dog|60x30](dog.png)\n\n![[ant.png|4000]]\n");
    let mut measure = Measure::new(&doc, &theme.glyphs);
    for link in 0..3 {
        measure.set_image(link, Some((400, 300)));
    }
    let p = LayoutParams {
        images: Some(ImageFit {
            cell: Size::new(10, 20),
            max_rows: 10,
            screen_rows: 16,
        }),
        ..params(60)
    };
    let l = layout_measured(&doc, &measure, &theme.glyphs, p);
    check_invariants(&l, None, "images");
    // 100×75 pixels, 10×4 cells; 40×30, 4×2; 400×300 as without a size, cut to 10 rows
    let sizes: Vec<_> = l.images.iter().map(|s| s.size).collect();
    assert_eq!(
        sizes,
        [Size::new(10, 4), Size::new(4, 2), Size::new(27, 10)]
    );
    // no caption from the size: the alt text, or the target as for `![[cat.png]]`
    let captions: Vec<_> = (0..l.rows.len())
        .map(|r| l.row_text(r))
        .filter(|t| t.contains('🖼'))
        .map(|t| t.trim().to_owned())
        .collect();
    assert_eq!(captions, ["🖼 cat.png", "🖼 dog", "🖼 ant.png"]);
}

/// Line numbers take columns of their own, left of the margin, and number each line on its
/// first row only.
#[test]
fn line_numbers_take_columns_and_number_first_rows() {
    let theme = Theme::builtin();
    let text: String = (1..=12)
        .map(|i| format!("let x{i} = {}0;\n", "1 + ".repeat(i * 3)))
        .collect();
    let doc = crate::doc::file::code(&text, Some("Rust"));
    let numbered = |width| LayoutParams {
        line_numbers: LineNumbers::Code,
        ..params(width)
    };
    let l = layout(&doc, &theme.glyphs, numbered(40));
    let plain = layout(&doc, &theme.glyphs, params(40));
    assert_eq!((l.numbers, plain.numbers), (3, 0), "two digits and a space");
    assert_eq!(l.params.width, 40, "relayouts compare the width asked for");
    assert!(l.row_count() > plain.row_count(), "the rows have less room");
    for i in 0..l.row_count() as usize {
        let width: u16 = l.spans(i).map(|(_, s)| s.width).sum();
        assert!(width <= 40 - 3, "row {i} is {width} wide");
    }
    let shown: Vec<u32> = (0..l.row_count())
        .filter_map(|r| l.line_number(&l.reader().read(r)))
        .collect();
    assert_eq!(shown, (1..=12).collect::<Vec<_>>());

    // the document keeps the room the margin needs
    assert_eq!(layout(&doc, &theme.glyphs, numbered(26)).numbers, 0);
    assert_eq!(layout(&doc, &theme.glyphs, numbered(27)).numbers, 3);
}

/// ada's pads and the source's NBSPs show as spaces, and a pad never reaches the layout's text:
/// a line is copied in one go, a run of spaces between words in more than one, and a paragraph
/// with an NBSP a seg at a time (O-24).
#[test]
fn pads_and_nbsps_show_as_spaces() {
    let theme = Theme::builtin();
    let md = "# Head `h`\n\nsee `x`  then\u{a0}`y` ok\n\nplain `a`  b  c\n\n| k `v` |\n|---|\n| `w`  z |\n";
    let l = layout(&parse(md), &theme.glyphs, params(40));
    let rows: Vec<_> = (0..l.row_count() as usize).map(|i| l.row_text(i)).collect();
    assert_eq!(
        rows,
        [
            "   Head  h  ",
            "  ",
            "  see  x  then  y  ok",
            "  ",
            "  plain  a  b c",
            "  ",
            "  ╭───────╮",
            "  │ k  v  │",
            "  ├───────┤",
            "  │  w  z │",
            "  ╰───────╯",
        ]
    );
    assert!(!l.text.contains(super::wrap::PAD), "{:?}", l.text);
    for (i, row) in rows.iter().enumerate() {
        let width: u16 = l.spans(i).map(|(_, s)| s.width).sum();
        assert_eq!(usize::from(width), super::wrap::text_width(row), "{row:?}");
    }
}

/// A note transcluded (OBS-007): behind a bar, its link and its blocks, without its properties,
/// every row the embed's line; its headings aren't the outline's.
#[test]
fn an_embed_lays_out_the_note_on_its_line() {
    use crate::doc::{Embeds, embed::Note, parse_with};
    use crate::links::LocalTarget;

    let theme = Theme::builtin();
    let note = Note {
        from: "host.md".into(),
        target: LocalTarget::Wiki("other".into()),
        path: "other.md".into(),
        mtime: None,
        text: "---\ntags: x\n---\n# Other\n\nbody\n".into(),
    };
    let embeds = Embeds(vec![note].into());
    let md = "# Host\n\n![[other]]\n\nafter\n";
    let doc = parse_with(
        &md.into(),
        Dialect::CommonMark,
        Path::new("host.md"),
        &embeds,
    );
    let l = layout(&doc, &theme.glyphs, params(40));
    assert_eq!(
        render(&l),
        concat!(
            "    1│   Host\n",
            "     │\n",
            "    3│  │ ↳ other\n",
            "    3│  │  Other\n",
            "    3│  │\n",
            "    3│  │ body\n",
            "     │\n",
            "    5│  after\n",
        )
    );
    let outline: Vec<_> = l.headings.iter().map(|h| h.anchor).collect();
    assert_eq!(outline, [0]);
    // its heading's row is known, for a link to it
    assert_eq!(l.anchor_rows[1], 3);
}

/// What print highlights is what layout lays out as code (PRN-006): fenced code always, the
/// note's own front matter only as written (in `source` mode, or unreadable in `show`), an
/// embedded note's never.
#[test]
fn shown_code_is_the_code_laid_out() {
    use crate::doc::{Embeds, embed::Note, parse_with};
    use crate::highlight;
    use crate::links::LocalTarget;

    let theme = Theme::builtin();
    let note = Note {
        from: "host.md".into(),
        target: LocalTarget::Wiki("other".into()),
        path: "other.md".into(),
        mtime: None,
        text: "---\ntags: x\n---\n# Other\n\n```rust\nfn f() {}\n```\n".into(),
    };
    let embeds = Embeds(vec![note].into());
    for (front, read) in [("tags: [a]\n", true), ("just text\n", false)] {
        let md = format!("---\n{front}---\n# Host\n\n```sh\nls\n```\n\n![[other]]\n");
        let obsidian = Dialect::Obsidian { line_breaks: false };
        let doc = parse_with(&md.as_str().into(), obsidian, Path::new("host.md"), &embeds);
        assert_eq!(doc.properties().map(|p| p.read), Some(read));
        for mode in [
            PropertiesMode::Show,
            PropertiesMode::Hide,
            PropertiesMode::Source,
        ] {
            let p = LayoutParams {
                properties: mode,
                ..params(40)
            };
            let l = layout(&doc, &theme.glyphs, p);
            let laid_out: Vec<u32> = (0..l.code.len() as u32)
                .filter(|&id| l.code[id as usize].key.is_some())
                .collect();
            let mut shown: Vec<u32> = (doc.shown_code(|p| mode.as_written(p)).iter())
                .filter(|code| highlight::key(code).is_some())
                .map(|code| code.id)
                .collect();
            shown.sort_unstable();
            assert_eq!(shown, laid_out, "{mode:?}, read {read}");
            // the sh block, the embed's rust block, and the front matter only as written
            let own = mode == PropertiesMode::Source || (mode == PropertiesMode::Show && !read);
            assert_eq!(shown.len(), 2 + usize::from(own), "{mode:?}, read {read}");
        }
    }
}

/// LAY-016, LAY-018: a whole file's rows, told from its text and none of them kept, read as the same
/// lines do in a block of a note, which keeps them all: whatever the lines hold (tabs, other
/// control characters, NBSPs, wide and combining characters, CRLF, nothing), however they wrap,
/// and wherever the file was cut when it grew. A search finds the same in both, though the file's
/// reads its own text (SRCH-006).
#[test]
fn a_whole_files_rows_read_as_a_blocks() {
    use crate::search::{self, Projection, SearchMap};
    // the first six stay in a line, the others may match across lines
    const PATTERNS: [&str; 14] = [
        "[a-z0-9]+",
        r"\w+ \w+",
        ".",
        "a.",
        ".*d",
        r"\bword\b| +",
        "(?s)..+",
        r"\s+",
        "[^a]+",
        "(?m)^.|.$",
        r"\n.",
        r"d$",
        r"\r|\t",
        r"\Wa",
    ];
    let (mut alone, mut across) = (0, 0);
    let glyphs = Theme::builtin().glyphs;
    let pieces = [
        "a",
        "bc",
        " ",
        "\t",
        "\u{a0}",
        "à",
        "日",
        "e\u{301}",
        "\u{85}",
        "\u{1b}",
        "\r",
        "\r\n",
        "\n",
        "\n",
        "\n\n",
        "word and word",
        "0123456789abcdefghijklmnopqrstuvwxyz",
    ];
    let mut seed = 0x4c41_5931_u32;
    let mut next = |n: usize| {
        seed ^= seed << 13;
        seed ^= seed >> 17;
        seed ^= seed << 5;
        seed as usize % n
    };
    let all = |l: &Layout| l.segs(0..l.seg_count()).collect::<Vec<_>>();
    let compiled: Vec<_> = PATTERNS
        .iter()
        .map(|p| (*p, search::compile(p).unwrap()))
        .collect();
    let cases = if THIN { 60 } else { 3000 };
    for case in 0..cases {
        let text: String = (0..next(24)).map(|_| pieces[next(pieces.len())]).collect();
        let p = LayoutParams {
            code_wrap: next(3) > 0,
            bare: next(3) == 0,
            code_labels: false,
            ..params([1, 2, 5, 9, 24, 40, 90][next(7)])
        };
        let doc = crate::doc::file::code(&text, None);
        let mut block = crate::doc::file::code(&text, None);
        let BlockKind::Code(code) = &mut block.blocks[0].kind else {
            panic!("a code block");
        };
        code.whole_file = false;
        let what = format!("case {case}: {text:?} {p:?}");
        let (file, note) = (layout(&doc, &glyphs, p), layout(&block, &glyphs, p));
        assert!(file.is_file() && !note.is_file(), "{what}");
        assert!(file.spans.is_empty() && file.search.is_empty(), "{what}");
        assert!(file.rows.is_empty() && file.text.is_empty(), "{what}");
        // the block's rows between its top and bottom ones
        let rows = file.row_count() as usize;
        assert_eq!(rows + 2, note.rows.len(), "{what}");
        let shown = |(t, s): (std::borrow::Cow<str>, super::Span)| {
            (t.into_owned(), s.width, s.key, s.inline, s.link())
        };
        // read one from the other, and each on its own
        let in_order: Vec<_> = file.rows_from(0).collect();
        assert_eq!(in_order.len(), rows, "{what}");
        // a print reads them in order, and doesn't count them
        let print = layout_print(&doc, &Measure::new(&doc, &glyphs), &glyphs, p, true);
        assert_eq!(print.row_count(), 0, "{what}");
        for print in [&print, &file] {
            let read = print.reader().map(|r| {
                let text = r.shown().map(|s| s.text().to_owned());
                (r.r, r.row.src, r.row.kind, text)
            });
            let want = (0..).zip(&in_order).map(|(r, row)| {
                let spans = file.spans(r as usize);
                let text = spans.filter(|(_, s)| s.key == crate::theme::StyleKey::CodeText);
                let text: String = text.map(|(t, _)| t).collect();
                (r, row.src, row.kind, Some(text))
            });
            assert!(read.eq(want), "{what}");
        }
        let mut reader = file.reader();
        for _ in 0..rows.min(8) {
            let r = next(rows);
            assert_eq!(reader.read(r as u32).row.kind, in_order[r].kind, "{what}");
        }
        for r in 0..rows {
            let (a, b) = (&file.row(r as u32), &note.rows[r + 1]);
            assert_eq!((a.src, a.kind), (in_order[r].src, in_order[r].kind));
            let at = |k| match k {
                RowKind::Code { line, from, .. } => (line, from),
                k => panic!("{what}: {k:?}"),
            };
            assert_eq!((a.src, at(a.kind)), (b.src, at(b.kind)), "{what}: row {r}");
            let a: Vec<_> = file.spans(r).map(shown).collect();
            let b: Vec<_> = note.spans(r + 1).map(shown).collect();
            assert_eq!(a, b, "{what}: row {r}");
            let (a, b) = (r as u32, r as u32 + 1);
            assert_eq!(
                file.row_segs(a..a + 1),
                note.row_segs(b..b + 1),
                "{what}: row {r}"
            );
        }
        assert_eq!(all(&file), all(&note), "{what}");
        for (i, seg) in all(&file) {
            assert_eq!(file.seg(i), seg, "{what}");
            assert_eq!(file.seg_row(i) + 1, note.seg_row(i), "{what}");
            assert!(file.unit_segs(seg.unit).contains(&i), "{what}");
            let on = file.file_unit_rows(seg.unit);
            assert!(on.contains(&file.seg_row(i)), "{what}");
        }
        // the rows of each line, and the first of each source line and of those past the last
        for line in 0..doc.unit_count + 2 {
            let on: Vec<u32> = (0..rows as u32)
                .filter(|&r| in_order[r as usize].src.start == line + 1)
                .collect();
            assert_eq!(file.file_line_rows(line).collect::<Vec<_>>(), on, "{what}");
            let first = in_order.iter().position(|r| r.src.start > line);
            assert_eq!(
                file.row_for_line(line + 1),
                first.map(|r| r as u32),
                "{what}"
            );
            for &r in &on {
                assert_eq!(file.line_rows(r).collect::<Vec<_>>(), on, "{what}");
            }
        }
        assert_eq!(file.code, note.code, "{what}");

        // what a search finds, and what the mouse picks, a row further down in the block: the file
        // searched in its own text, the block in its lines copied out (SRCH-006)
        let map = SearchMap::build(&doc);
        let block_map = SearchMap::build(&block);
        assert!(map.text.is_empty() && map.units.is_empty(), "{what}");
        for unit in 0..doc.unit_count + 1 {
            assert_eq!(map.unit_text(unit), block_map.unit_text(unit), "{what}");
            assert_eq!(map.kind(unit), block_map.kind(unit), "{what}");
        }
        // thinned (THIN): one pattern a case, the next in the next
        let some = match THIN {
            true => &compiled[case % compiled.len()..][..1],
            false => &compiled[..],
        };
        for (pattern, re) in some {
            let matches = map.find(re);
            assert_eq!(matches, block_map.find(re), "{what} /{pattern}/");
            let mut found = Projection::new(&map, &matches, &file);
            found.cells.iter_mut().for_each(|c| c.row += 1);
            let in_block = Projection::new(&block_map, &matches, &note);
            assert_eq!(found, in_block, "{what} /{pattern}/");
        }
        let view = |doc, map, layout, code_x| crate::select::View {
            doc,
            map,
            layout,
            code_x,
        };
        for _ in 0..6 {
            let x = next(4) as super::LineCol * 3;
            let a = view(&doc, &map, &file, x);
            let b = view(&block, &block_map, &note, x);
            let rows = file.row_count().max(1) as usize;
            let (r, c, r2, c2) = (next(rows) as u32, next(45), next(rows) as u32, next(45));
            let (c, c2) = (c as u16, c2 as u16);
            let anchor = a.place(r, c, false);
            assert_eq!(anchor, b.place(r + 1, c, false), "{what}: {r}, {c}");
            assert_eq!(a.word(r, c), b.word(r + 1, c), "{what}: {r}, {c}");
            assert_eq!(a.unit(r, c), b.unit(r + 1, c), "{what}: {r}, {c}");
            let Some(anchor) = anchor else { continue };
            let head = a.head(anchor, r2, c2);
            assert_eq!(head, b.head(anchor, r2 + 1, c2), "{what}: {r2}, {c2}");
            let Some(head) = head else { continue };
            let sel = crate::select::Selection { anchor, head };
            let (p, q) = (a.pick(&sel), b.pick(&sel));
            assert_eq!(p.segs, q.segs, "{what}: {sel:?}");
            let mut cells = a.cells(&p, 0..file.row_count());
            cells.iter_mut().for_each(|c| c.0 += 1);
            assert_eq!(cells, b.cells(&q, 0..note.row_count()), "{what}: {sel:?}");
        }

        // grown from a cut after any of its lines
        let cuts: Vec<usize> = text.match_indices('\n').map(|(i, _)| i + 1).collect();
        let Some(&cut) = cuts.get(next(cuts.len().max(1))) else {
            continue;
        };
        let mut doc = crate::doc::file::code(&text[..cut], None);
        let measure = Measure::new(&doc, &glyphs);
        let mut grown = layout_measured(&doc, &measure, &glyphs, p);
        let from = doc.unit_count;
        // a search on before it grew (SRCH-004)
        let mut grown_map = SearchMap::build(&doc);
        let searches: Vec<_> = some
            .iter()
            .map(|(pattern, re)| {
                let matches = grown_map.find(re);
                let projection = Projection::new(&grown_map, &matches, &grown);
                (pattern, re, matches, projection)
            })
            .collect();
        let shared = crate::doc::file::Shared::default();
        if !crate::doc::file::append(&mut doc, (&text[cut..], None), &shared) {
            assert_eq!(from, 0, "{what}: cut at {cut}");
            continue;
        }
        assert_eq!(doc.unit_count, block.unit_count, "{what}: cut at {cut}");
        if cut < text.len() {
            assert!(super::append_lines(
                &mut grown,
                &doc,
                &measure,
                &glyphs,
                (from, cut)
            ));
        }
        assert_eq!(render(&grown), render(&file), "{what}: cut at {cut}");
        assert_eq!(all(&grown), all(&file), "{what}: cut at {cut}");
        assert!(grown_map.grow(&doc), "{what}: cut at {cut}");
        assert_eq!(grown_map, map, "{what}: cut at {cut}");
        for (pattern, re, mut matches, mut projection) in searches {
            let what = format!("{what}: cut at {cut} /{pattern}/");
            let before = matches.clone();
            if !grown_map.find_new(re, from, &mut matches) {
                assert_eq!(matches, before, "{what}");
                across += 1;
                continue;
            }
            alone += 1;
            assert_eq!(matches, map.find(re), "{what}");
            projection.grow(&grown_map, &matches, &grown);
            assert_eq!(projection, Projection::new(&map, &matches, &file), "{what}");
        }
    }
    // thinned (THIN), one pattern a case: each way taken at all
    let least = if THIN { 0 } else { 5000 };
    assert!(
        alone > least && across > least,
        "{alone} alone, {across} not"
    );
}

/// FEAT-027: lines a whole file grew by lay out after its rows as the whole file lays out at
/// once: the same rows, spans and search segments, its block as wide. When the line numbers grow
/// a digit, the rows before change too, and the lines aren't appended.
#[test]
fn appended_lines_lay_out_as_the_whole_file() {
    let glyphs = Theme::builtin().glyphs;
    let first =
        "fn main() {\n\tlet x = 1; // a line long enough to wrap at forty columns and more\n";
    let more = "}\n\n// ünïcode ✜ and\ttabs, wide 漢字 too, and a long line to wrap again here\n";
    let cases = [
        (true, LineNumbers::Off, 40),
        (false, LineNumbers::Off, 40),
        (true, LineNumbers::Code, 60),
        (false, LineNumbers::Code, 30),
    ];
    for (code_wrap, line_numbers, width) in cases {
        let p = LayoutParams {
            code_wrap,
            line_numbers,
            code_labels: false,
            ..params(width)
        };
        let mut doc = crate::doc::file::code(first, Some("rust"));
        let measure = Measure::new(&doc, &glyphs);
        let mut grown = layout_measured(&doc, &measure, &glyphs, p);
        let (from, at) = (doc.unit_count, first.len());
        let shared = crate::doc::file::Shared::default();
        assert!(crate::doc::file::append(&mut doc, (more, None), &shared));
        assert!(super::append_lines(
            &mut grown,
            &doc,
            &measure,
            &glyphs,
            (from, at)
        ));
        let all = format!("{first}{more}");
        let whole_doc = crate::doc::file::code(&all, Some("rust"));
        assert_eq!(doc.line_starts, whole_doc.line_starts);
        assert_eq!(doc.unit_count, whole_doc.unit_count);
        assert_eq!(doc.blocks[0].src, whole_doc.blocks[0].src);
        let whole = layout(&whole_doc, &glyphs, p);
        let case = format!("wrap {code_wrap}, {line_numbers:?}, {width}");
        assert_eq!(render(&grown), render(&whole), "{case}");
        assert_eq!(grown.text, whole.text, "{case}");
        assert_eq!(grown.spans, whole.spans, "{case}");
        let segs = |l: &Layout| l.segs(0..l.seg_count()).collect::<Vec<_>>();
        assert_eq!(segs(&grown), segs(&whole), "{case}");
        assert_eq!(grown.block_rows, whole.block_rows, "{case}");
        assert_eq!(grown.row_count(), whole.row_count(), "{case}");
        for (r, (a, b)) in grown.rows_from(0).zip(whole.rows_from(0)).enumerate() {
            assert_eq!(a.kind, b.kind, "{case}");
            let spans: Vec<_> = grown.spans(r).collect();
            assert_eq!(spans, whole.spans(r).collect::<Vec<_>>(), "{case}");
        }
        let shape = |l: &Layout| (l.code[0].width, l.code[0].window, l.numbers, l.margin);
        assert_eq!(shape(&grown), shape(&whole), "{case}");
    }
    // nine lines and one more: the numbers grow a digit
    let p = LayoutParams {
        line_numbers: LineNumbers::Code,
        ..params(60)
    };
    let nine: String = (1..=9).map(|n| format!("line {n}\n")).collect();
    let mut doc = crate::doc::file::code(&nine, None);
    let measure = Measure::new(&doc, &glyphs);
    let mut grown = layout_measured(&doc, &measure, &glyphs, p);
    let (from, at) = (doc.unit_count, nine.len());
    let shared = crate::doc::file::Shared::default();
    assert!(crate::doc::file::append(
        &mut doc,
        ("line 10\n", None),
        &shared
    ));
    assert!(!super::append_lines(
        &mut grown,
        &doc,
        &measure,
        &glyphs,
        (from, at)
    ));
    assert_eq!(grown.row_count(), 9, "left as it was");
}
