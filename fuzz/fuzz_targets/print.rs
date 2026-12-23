//! `--print` as `main` runs it (ADR-15): a document read from stdin or a file, its type
//! sniffed or forced by `-l`, cut to a preview's head, laid out and written as SGR text, with
//! line numbers, code wrapped or cut, `--line` alignment and its mark, a bound on the rows,
//! `--match`'s matches, the git gutter from made-up hunks, and block images drawn with kitty
//! placeholders or half-blocks. Links lead to fixed images (PNG of each color
//! type, JPEG, truncated, not an image at all, missing) or to one file whose bytes the input
//! holds, with sizes true or not, as a file changed since its probe. Text in its own colors
//! (FEAT-022: colored stdin that isn't a diff, or `-l ansi`) has its runs, read from its SGR
//! sequences, checked against the lines it shows. With images on, half the inputs print again
//! as a host that draws the images itself would (`render_reserved`, FEAT-037): the same lines,
//! but the images' rows, blank up to each image and where they say. With no gutter and no images,
//! the print cut into pieces on threads, as a large note's is, is the same; and a note's preview of a
//! few rows is the first of the whole print's, however far the note was read for it (PRN-013).
//! Nothing may panic.
//!
//! ```zsh
//! cargo +nightly fuzz run -s none -a print -- -dict=fuzz/markdown.dict -max_len=16384
//! ```

#![no_main]

use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use ada::app::{Head, cut_to_head};
use ada::doc::{self, Dialect};
use ada::filetype::{self, FileType};
use ada::geom::Size;
use ada::git::LineMarks;
use ada::highlight::{self, SyntaxTheme};
use ada::images::Proto;
use ada::layout::{ImageFit, LayoutParams, LineNumbers, TableMode, expand_tabs};
use ada::print::{self, Options, Pictures};
use ada::search;
use ada::theme::Theme;
use image::{DynamicImage, ImageFormat};
use libfuzzer_sys::arbitrary::{self, Arbitrary, Unstructured};
use libfuzzer_sys::fuzz_target;
use unicode_width::UnicodeWidthChar;

/// `main`'s `PREVIEW_ROWS`.
const PREVIEW_ROWS: usize = 2000;

#[derive(Arbitrary, Debug)]
struct Setup {
    width: u8,
    max_width: Option<u8>,
    /// `--line`.
    line: Option<u16>,
    /// `--height`, or fzf's pane.
    preview: Option<u8>,
    /// Where the text comes from: `-`, a name with no extension, or one with.
    name: u8,
    /// `-l`, as an index into [`FORCED`].
    forced: u8,
    /// The low bits pick the line numbers; the top bit turns `--code-wrap` off.
    line_numbers: u8,
    table_mode: u8,
    /// Images on, by protocol: kitty or half-blocks.
    images: Option<bool>,
    reuse_ids: bool,
    /// The font's cell in pixels, the low bits; the width's top bit prints as a host would too.
    cell: (u8, u8),
    /// The fixture each link leads to, cycled.
    picks: Vec<u8>,
    /// Sizes each image claims, cycled; the true one where there's none.
    lies: Vec<(u16, u16)>,
    /// Bytes of the one image the input holds.
    image_len: u16,
    /// `--match`, compiled as the search compiles it; most fail to.
    pattern: Option<String>,
    /// `--gutter`: hunks as `(line, lines, how)`, added, deleted or modified by `how % 3`, in the
    /// unstaged diff too when its top bit is set; and whether the file is untracked.
    gutter: Option<(Vec<Hunk>, bool)>,
}

const NAMES: [&str; 8] = [
    "-",
    "-",
    "fuzz.mmd",
    "NOTES",
    "fuzz.md",
    "fuzz.txt",
    "fuzz.rs",
    "fuzz.json",
];

const FORCED: [&str; 12] = [
    "", "", "ansi", "mmd", "md", "txt", "rs", "yaml", "diff", "log", "toml", "html",
];

/// A made-up hunk: `(line, lines, how)`.
type Hunk = (u16, u8, u8);

/// The scratch directory, and each fixture with its true size.
type Fixtures = (PathBuf, Vec<(PathBuf, (u32, u32))>);

/// The fixture images, written once a process, with their true sizes; the last is the input's.
fn fixtures() -> &'static Fixtures {
    static FIXTURES: OnceLock<Fixtures> = OnceLock::new();
    FIXTURES.get_or_init(|| {
        let dir = std::env::temp_dir().join(format!("ada-fuzz-print-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("scratch dir");
        let mut files = Vec::new();
        let mut save = |name: &str, image: DynamicImage, format| {
            let path = dir.join(name);
            image.save_with_format(&path, format).expect("fixture");
            files.push((path, (image.width(), image.height())));
        };
        let gradient = |w, h| {
            image::RgbaImage::from_fn(w, h, |x, y| {
                image::Rgba([(x * 7) as u8, (y * 11) as u8, (x ^ y) as u8, (x * y) as u8])
            })
        };
        let rgb =
            |w, h| DynamicImage::ImageRgb8(DynamicImage::ImageRgba8(gradient(w, h)).to_rgb8());
        let rgba = DynamicImage::ImageRgba8(gradient(7, 9));
        save("rgb.png", rgb(40, 20), ImageFormat::Png);
        save("rgba.png", rgba.clone(), ImageFormat::Png);
        save(
            "gray.png",
            DynamicImage::ImageLuma8(rgba.to_luma8()),
            ImageFormat::Png,
        );
        save(
            "graya.png",
            DynamicImage::ImageLumaA8(rgba.to_luma_alpha8()),
            ImageFormat::Png,
        );
        save(
            "rgb16.png",
            DynamicImage::ImageRgb16(rgba.to_rgb16()),
            ImageFormat::Png,
        );
        save("dot.png", rgb(1, 1), ImageFormat::Png);
        save("photo.jpg", rgb(33, 17), ImageFormat::Jpeg);
        save(
            "gray.jpg",
            DynamicImage::ImageLuma8(rgba.to_luma8()),
            ImageFormat::Jpeg,
        );
        let png = std::fs::read(&files[0].0).expect("fixture");
        let cut = dir.join("cut.png");
        std::fs::write(&cut, &png[..png.len() / 2]).expect("fixture");
        files.push((cut, (40, 20)));
        let text = dir.join("text.png");
        std::fs::write(&text, "not an image").expect("fixture");
        files.push((text, (3, 3)));
        files.push((dir.join("gone.png"), (8, 8)));
        files.push((dir.join("input.img"), (16, 16)));
        (dir, files)
    })
}

fuzz_target!(|data: &[u8]| {
    let mut u = Unstructured::new(data);
    let Ok(setup) = Setup::arbitrary(&mut u) else {
        return;
    };
    let Ok(image) = u.bytes(usize::from(setup.image_len).min(u.len())) else {
        return;
    };
    let mut bytes = u.take_rest().to_vec();
    let (_, fixtures) = fixtures();
    let width = u16::from(setup.width).max(1);
    let path = Path::new(NAMES[usize::from(setup.name) % NAMES.len()]);
    let forced = Some(FORCED[usize::from(setup.forced) % FORCED.len()])
        .filter(|name| !name.is_empty())
        .and_then(FileType::named);
    let preview = setup.preview.map(|h| u16::from(h).max(1));
    let rows = preview.map(|h| usize::from(h).max(PREVIEW_ROWS));

    // `print_doc`'s read: the head of what isn't markdown, then no binary unless forced
    let head = rows
        .filter(|_| forced != Some(FileType::Markdown))
        .map(|rows| {
            let lines = setup.line.map_or(0, usize::from) + rows;
            Head {
                lines,
                bytes: (lines * (usize::from(width) + 1) * 4).max(1 << 16),
            }
        });
    if let Some(head) = head {
        bytes.truncate(head.bytes);
        let sniffed = || FileType::of(path, &String::from_utf8_lossy(&bytes));
        let markdown = if path == Path::new("-") {
            forced.unwrap_or_else(sniffed) == FileType::Markdown
        } else {
            FileType::by_path(path) == Some(FileType::Markdown)
        };
        if !markdown {
            cut_to_head(&mut bytes, head);
        }
    }
    if forced.is_none() && filetype::is_binary(&bytes) {
        return;
    }
    let text = String::from_utf8_lossy(&bytes);
    let theme = Theme::builtin();
    let proto = setup.images.map(|kitty| {
        if kitty {
            Proto::Kitty
        } else {
            Proto::Halfblocks
        }
    });
    let cell = Size {
        width: u16::from(setup.cell.0 % 32).max(1),
        height: u16::from(setup.cell.1 % 64).max(1),
    };
    let height = preview.unwrap_or(24);
    let mut params = LayoutParams {
        width,
        max_width: setup.max_width.map(u16::from),
        table_mode: [TableMode::Auto, TableMode::Grid, TableMode::Records]
            [usize::from(setup.table_mode) % 3],
        code_wrap: setup.line_numbers & 0x80 == 0,
        // a print's code blocks name no language; the TUI's do
        code_labels: setup.table_mode & 0x80 != 0,
        bare: false,
        line_numbers: [LineNumbers::Off, LineNumbers::Code, LineNumbers::All]
            [usize::from(setup.line_numbers) % 3],
        glyphs_gen: theme.glyphs.generation(),
        properties: Default::default(),
        images: proto.map(|_| ImageFit {
            cell,
            max_rows: (height * 3 / 5).max(1),
            screen_rows: height,
        }),
    };
    let filetype = forced.unwrap_or_else(|| FileType::of(path, &text));
    // a file of code printed on the terminal's background, as `ada -p` prints one
    params.bare = setup.table_mode & 0x40 != 0 && matches!(filetype, FileType::Text { .. });
    // Obsidian's markdown on a bit of its own (ADR-45)
    let dialect = match setup.table_mode & 0x20 {
        0 => Dialect::CommonMark,
        _ => Dialect::Obsidian { line_breaks: true },
    };
    let doc = filetype.parse(path, &text, dialect);

    let pictures = proto.map(|proto| {
        if image.is_empty() {
            let _ = std::fs::remove_file(&fixtures[fixtures.len() - 1].0);
        } else {
            std::fs::write(&fixtures[fixtures.len() - 1].0, image).expect("input image");
        }
        let files = (0..doc.links.len())
            .map(|i| {
                let pick = setup.picks.get(i % setup.picks.len().max(1)).copied()?;
                let (path, px) = fixtures.get(usize::from(pick) % (fixtures.len() + 1))?;
                let lie = setup.lies.get(i % setup.lies.len().max(1));
                let px = lie.map_or(*px, |&(w, h)| (u32::from(w), u32::from(h)));
                Some((path.clone(), px))
            })
            .collect();
        Pictures {
            proto,
            cell,
            files,
            reuse_ids: setup.reuse_ids,
        }
    });
    let matches = (setup.pattern.as_deref()).and_then(|p| search::compile(p).ok());
    let gutter = setup.gutter.as_ref().map(|(hunks, untracked)| {
        let (mut total, mut unstaged) = (String::new(), String::new());
        for &(line, lines, how) in hunks {
            let hunk = match how % 3 {
                0 => format!("@@ -{line},0 +{line},{lines} @@\n"),
                1 => format!("@@ -{line},{lines} +{line},0 @@\n"),
                _ => format!("@@ -{line},{lines} +{line},{lines} @@\n"),
            };
            total.push_str(&hunk);
            if how & 0x80 != 0 {
                unstaged.push_str(&hunk);
            }
        }
        LineMarks::new(&total, &unstaged, *untracked)
    });
    let opts = Options {
        align: setup.line.map(u32::from),
        rows,
        images: pictures.as_ref(),
        matches: matches.as_ref(),
        gutter: gutter.as_ref(),
    };
    let trace = std::env::var_os("ADA_FUZZ_TRACE").is_some();
    if trace {
        eprintln!(
            "{setup:#?}\n{filetype:?} at {path:?}, {} bytes of text, {} links, image {:02x?}",
            text.len(),
            doc.links.len(),
            &image[..image.len().min(32)]
        );
        eprintln!("{:#?}", pictures.as_ref().map(|p| &p.files));
    }
    if let Some(dump) = std::env::var_os("ADA_FUZZ_DUMP") {
        std::fs::write(dump, text.as_bytes()).expect("dump");
    }
    if filetype == FileType::ANSI {
        colored_runs(&doc, &theme);
    }
    let start = std::time::Instant::now();
    let out = print::render(&doc, &theme, filetype.params(params), opts);
    if trace {
        eprintln!(
            "{} bytes out, {} lines, in {:?}",
            out.len(),
            out.lines().count(),
            start.elapsed()
        );
    }
    // the output is written as UTF-8 in pieces: none may split a character
    assert!(
        !out.contains('\u{FFFD}') || text.contains('\u{FFFD}'),
        "the output has bytes that aren't UTF-8"
    );
    // a large note's print (LAY-015), which has no gutter nor images: a piece at a time, cut every
    // few blocks from block 2 on
    let within = (matches.as_ref()).is_none_or(|re| search::stays_in_line(re.as_str()));
    let every = usize::from(setup.cell.1 % 5) + 1;
    let cuts: Vec<usize> = (2..doc.blocks.len()).step_by(every).collect();
    let params = filetype.params(params);
    let in_pieces = |opts: Options, whole: &str| {
        if within
            && opts.gutter.is_none()
            && opts.images.is_none()
            && let Some(cut) = print::render_cut(&doc, &theme, params, opts, &cuts)
        {
            assert!(cut == whole, "a print in pieces cut at {cuts:?} differs");
        }
    };
    in_pieces(opts, &out);
    // a preview of a note, of fewer rows than `main`'s (PRN-010): the first of the whole print's, and the
    // same read only to a line, the rest after where it has too few rows (PRN-013)
    if filetype == FileType::Markdown && pictures.is_none() {
        let few = usize::from(setup.preview.unwrap_or(setup.width) % 48);
        let line = opts.align.map_or(0, |l| (l as usize).saturating_sub(1));
        let whole = Options { rows: None, ..opts };
        let opts = Options {
            rows: Some(few),
            ..opts
        };
        let all = print::render(&doc, &theme, params, whole);
        let preview = print::render(&doc, &theme, params, opts);
        let lines = |s: &str| s.bytes().filter(|&b| b == b'\n').count();
        let (shown, total) = (lines(&preview), lines(&all));
        assert!(
            all.starts_with(&preview),
            "a preview differs from the print"
        );
        // counted from the row `--line` lands on, if it lands
        assert!(
            shown == few.min(total) || shown == (few + line).min(total),
            "{shown} rows of {total} for {few} from line {line}"
        );
        in_pieces(opts, &preview);
        let to = u32::from(setup.cell.0) + opts.align.unwrap_or(0) / 2;
        let shared = filetype.shown_text(path, &text).into_owned().into();
        if within && let (mut head, Some(rest)) = doc::parse_head(&shared, dialect, to) {
            let mut out = Vec::new();
            let wrote = print::write_head(&head, &theme, params, opts, &mut out);
            if let Some(lines) = wrote.expect("writing to a Vec") {
                rest.finish(&mut head);
                let mut past = print::Past {
                    lines,
                    to: &mut out,
                };
                print::write(&head, &theme, params, opts, &mut past).expect("writing to a Vec");
            }
            assert!(
                out == preview.as_bytes(),
                "a preview read to line {to} differs"
            );
        }
    }
    // a host's print (FEAT-037): the images' rows left blank, on the top bit of the cell's width
    if let Some(pictures) = &pictures
        && setup.cell.0 & 0x80 != 0
    {
        let (kept, reserved) = print::render_reserved(&doc, &theme, params, opts);
        if trace {
            eprintln!("{reserved:#?}");
        }
        reserved_rows(&text, &out, &kept, &reserved, pictures, &opts);
    }
});

/// [`print::render_reserved`]'s output is the print's, line for line, but on the images' rows,
/// which it leaves blank up to each image's column and ends there; no image is drawn or sent.
/// Each image is one of the document's, at its file's path, its rows those its size holds: all
/// of them unless `--line` or a row budget cut it, on lines the output has.
fn reserved_rows(
    text: &str,
    drawn: &str,
    kept: &str,
    reserved: &[print::Reserved],
    pictures: &Pictures,
    opts: &Options,
) {
    for drawing in ["\x1b_G", "\u{10EEEE}"] {
        assert!(
            text.contains(drawing) || !kept.contains(drawing),
            "{drawing:?} in a print with the images left out"
        );
    }
    let drawn: Vec<&str> = drawn.lines().collect();
    let lines: Vec<&str> = kept.lines().collect();
    assert_eq!(lines.len(), drawn.len(), "a line for each the print has");
    let cut = opts.align.is_some() || opts.rows.is_some();
    for r in reserved {
        let file = pictures.files.get(r.link as usize).and_then(Option::as_ref);
        assert_eq!(file.map(|f| &f.0), Some(&r.path), "{r:?}");
        assert!(
            r.rows.start < r.rows.end && r.rows.end <= r.size.height,
            "rows {:?} of {:?}",
            r.rows,
            r.size
        );
        assert!(
            cut || r.rows == (0..r.size.height),
            "{r:?} cut with no --line or row budget"
        );
        let shown = r.line..r.line + r.rows.len();
        assert!(shown.end <= lines.len(), "{r:?} past {} lines", lines.len());
        for l in &lines[shown] {
            let width: usize = ada::stdin::strip(l)
                .chars()
                .map(|c| c.width().unwrap_or(0))
                .sum();
            assert_eq!(width, usize::from(r.x), "{l:?} for {r:?}");
        }
    }
    let on_image = |i: usize| {
        reserved
            .iter()
            .any(|r| (r.line..r.line + r.rows.len()).contains(&i))
    };
    for (i, (l, d)) in lines.iter().zip(&drawn).enumerate() {
        assert!(on_image(i) || l == d, "line {i}: {l:?} drawn {d:?}");
    }
}

/// Text in its own colors (FEAT-022): its highlighting, read from the input's SGR sequences, has
/// a line of runs for each line the document shows, each run on that line as tabs expand it,
/// after the one before, and ending on a character, its style the block's own.
fn colored_runs(doc: &ada::doc::Doc, theme: &Theme) {
    let code = doc.code_blocks()[0];
    let syntax = SyntaxTheme::new(&theme.syntax);
    let spans = highlight::highlight(1, highlight::ANSI, code.highlight_text(), &syntax);
    let lines: Vec<_> = code.lines().map(expand_tabs).collect();
    assert_eq!(
        spans.line_count() as usize,
        lines.len(),
        "a line of runs a line"
    );
    for (n, line) in lines.iter().enumerate() {
        let mut start = 0;
        let mut buf = Vec::new();
        let runs = spans.line_spans(n as u32, &mut buf).runs();
        for run in runs {
            let end = run.end as usize;
            assert!(
                start < end && end <= line.len() && line.is_char_boundary(end),
                "line {n} {line:?}: {runs:?}"
            );
            assert!(
                run.rule.0 == u16::MAX
                    || highlight::run_style(run.rule, &theme.syntax, spans.palette()).is_some(),
                "line {n}: {run:?} has no style"
            );
            start = end;
        }
    }
}
