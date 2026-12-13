//! The image path (F-08): a file of any bytes decoded upright and box-filtered to the size it's
//! shown at (`pixels::decode_to`), then sent to kitty as a PNG of those pixels
//! (`kitty::transmit`). ada decodes whatever PNG, JPEG or GIF an fzf preview lands on, so:
//!   - nothing may panic, and a lying header (a huge IHDR, SOF or logical screen, a truncated IDAT or
//!     LZW stream, an interlaced PNG or GIF frame near `MAX_WHOLE`) must cost bounded memory and
//!     time (`-rss_limit_mb`, `-timeout`)
//!   - the output is the size asked for, no larger than the image, turned by its EXIF orientation
//!   - for an 8-bit source, every output pixel is the rounded mean of its box over a whole decode
//!     by `image` (16-bit samples differ: `image` scales them, png's `normalize_to_color8` strips
//!     them), shrunk as stored and then turned, as ada does
//!   - a GIF is its first frame on its logical screen, transparent around it, as `image` composes it;
//!     where gif decodes the frame one way read whole and another a row at a time (a malformed LZW
//!     stream, IMG-008 and IMG-009), the reference is the frame's rows on the screen as ada reads
//!     them, composed the same way
//!   - kitty's payload, base64 and PNG decoded back, is the pixels
//!   - encoded for each protocol, its rows as a host's text (`Encoded::rows`, FEAT-037) are the
//!     rows asked for, each its columns wide, with the sequences each protocol writes after them,
//!     and the cells a grid is painted with
//!
//! The first three bytes pick the size: a box the image is fitted into (as print and the TUI ask),
//! or a size of its own, possibly past the image's; the rest is the file.
//!
//! ```zsh
//! cargo +nightly fuzz run -s none -a images -- -dict=fuzz/images.dict -max_len=65536
//! ```

#![no_main]

use std::io::Cursor;
use std::ops::Range;
use std::path::PathBuf;
use std::sync::OnceLock;

use ada::geom::{Rect, Size};
use ada::grid::Grid;
use ada::images::{self, Encoder, ImageKey, Probe, Proto};
use ada::kitty::{self, Payload};
use ada::pixels;
use ada::stdin;
use image::metadata::Orientation;
use image::{DynamicImage, ImageDecoder, ImageFormat, ImageReader};
use libfuzzer_sys::fuzz_target;
use unicode_width::UnicodeWidthChar;

/// Where each input is written: `decode_to` reads a path. In `/dev/shm`, so it stays in memory.
fn scratch() -> &'static PathBuf {
    static PATH: OnceLock<PathBuf> = OnceLock::new();
    PATH.get_or_init(|| {
        let dir = if std::path::Path::new("/dev/shm").is_dir() {
            PathBuf::from("/dev/shm")
        } else {
            std::env::temp_dir()
        };
        dir.join(format!("ada-fuzz-images-{}", std::process::id()))
    })
}

fn upright(px: (u32, u32), o: Orientation) -> (u32, u32) {
    match o {
        Orientation::Rotate90
        | Orientation::Rotate270
        | Orientation::Rotate90FlipH
        | Orientation::Rotate270FlipH => (px.1, px.0),
        _ => px,
    }
}

/// `src` (`channels` of 1–4, 8-bit) shrunk to `dst` by the plain box mean `Shrink` computes: box
/// edges at `x * src / dst`, rounded halves up; gray spread over RGB, alpha kept.
fn naive(src: (u32, u32), dst: (u32, u32), channels: usize, px: &[u8]) -> Vec<u8> {
    let at = |x: u32, y: u32, c: usize| {
        u64::from(px[(y as usize * src.0 as usize + x as usize) * channels + c])
    };
    let mut out = Vec::new();
    for y in 0..dst.1 {
        let ys = (u64::from(y) * u64::from(src.1) / u64::from(dst.1)) as u32
            ..(u64::from(y + 1) * u64::from(src.1) / u64::from(dst.1)) as u32;
        for x in 0..dst.0 {
            let xs = (u64::from(x) * u64::from(src.0) / u64::from(dst.0)) as u32
                ..(u64::from(x + 1) * u64::from(src.0) / u64::from(dst.0)) as u32;
            let n = (xs.len() * ys.len()) as u64;
            let mean = |c| {
                let mut s = 0;
                for y in ys.clone() {
                    for x in xs.clone() {
                        s += at(x, y, c);
                    }
                }
                ((s + n / 2) / n) as u8
            };
            match channels {
                1 => out.extend([mean(0); 3]),
                2 => out.extend([mean(0), mean(0), mean(0), mean(1)]),
                _ => out.extend((0..channels).map(mean)),
            }
        }
    }
    out
}

/// A GIF's first frame read a row at a time (`fill_buffer`, as ada reads it, so a frame is never
/// held whole) and composed on its logical screen as `image` composes it (transparent around
/// it, cut at the screen's edges); `None` where that read gives what the whole read
/// (`read_into_buffer`, `image`'s) gives, or fails. Only the frame's rows on the screen are read
/// by rows, as ada stops there. The two reads differ on some malformed LZW streams: one that runs
/// on past the frame's last pixel without an end code (IMG-008, fuzz round 14), or split into
/// sub-blocks of a byte or two (round 16, from mid-frame on, the row read failing further down):
/// gif 0.14.2's own quirk, the whole read the right one. An interlaced frame ada reads whole.
fn gif_rows_on_screen(file: &[u8]) -> Option<DynamicImage> {
    let decoder = || {
        let mut options = gif::DecodeOptions::new();
        options.set_color_output(gif::ColorOutput::RGBA);
        options.read_info(Cursor::new(file)).ok()
    };
    let mut rows = decoder()?;
    let (sw, sh) = (u32::from(rows.width()), u32::from(rows.height()));
    let frame = rows.next_frame_info().ok()??;
    let (left, top) = (u32::from(frame.left), u32::from(frame.top));
    let (fw, fh) = (usize::from(frame.width), usize::from(frame.height));
    // `image`'s whole decode, which this only runs after, bounds the frame (4 MP)
    if frame.interlaced || fw == 0 || fw * fh > 4 << 20 {
        return None;
    }
    // the rows ada reads: a frame's rows past the screen's bottom are cut, so never read
    let shown = fh.min(sh.saturating_sub(top) as usize);
    if shown == 0 {
        return None;
    }
    let mut by_rows = vec![0; fw * shown * 4];
    for row in by_rows.chunks_mut(fw * 4) {
        if !rows.fill_buffer(row).ok()? {
            return None;
        }
    }
    let mut whole = decoder()?;
    whole.next_frame_info().ok()??;
    let mut at_once = vec![0; fw * fh * 4];
    whole.read_into_buffer(&mut at_once).ok()?;
    if by_rows == at_once[..by_rows.len()] {
        return None;
    }
    let frame = image::RgbaImage::from_raw(fw as u32, shown as u32, by_rows)?;
    Some(DynamicImage::ImageRgba8(image::RgbaImage::from_fn(
        sw,
        sh,
        |x, y| {
            let (fx, fy) = (x.wrapping_sub(left), y.wrapping_sub(top));
            if (fx as usize) < fw && (fy as usize) < shown {
                *frame.get_pixel(fx, fy)
            } else {
                image::Rgba([0; 4])
            }
        },
    )))
}

/// What kitty would decode from a transmission: the base64 of every chunk, joined, as a PNG.
fn received(stream: &[u8]) -> DynamicImage {
    let text = std::str::from_utf8(stream).expect("kitty's commands are ASCII");
    let mut b64 = String::new();
    for cmd in text.split("\x1b_G").skip(1) {
        let body = cmd.strip_suffix("\x1b\\").expect("a command ends with ST");
        let (_, data) = body.split_once(';').expect("a chunk has a payload");
        b64.push_str(data);
    }
    let png = decode64(&b64);
    image::load_from_memory_with_format(&png, ImageFormat::Png).expect("kitty's payload is a PNG")
}

fn decode64(s: &str) -> Vec<u8> {
    let val = |c: u8| match c {
        b'A'..=b'Z' => c - b'A',
        b'a'..=b'z' => c - b'a' + 26,
        b'0'..=b'9' => c - b'0' + 52,
        b'+' => 62,
        b'/' => 63,
        _ => panic!("not base64: {c}"),
    };
    let mut out = Vec::new();
    for quad in s.as_bytes().chunks(4) {
        let n = quad.iter().take_while(|&&c| c != b'=').count();
        let mut acc = 0u32;
        for (i, &c) in quad[..n].iter().enumerate() {
            acc |= u32::from(val(c)) << (18 - 6 * i);
        }
        out.extend(&acc.to_be_bytes()[1..n.max(1)]);
    }
    out
}

fuzz_target!(|data: &[u8]| {
    let [a, b, flags, file @ ..] = data else {
        return;
    };
    let fit = flags & 1 == 0;
    let (a, b) = (u32::from(*a), u32::from(*b));
    std::fs::write(scratch(), file).expect("scratch file");
    let _ = pixels::is_plain_png(scratch());
    // a piped image's header reads as the same bytes' file does
    let probed = match images::probe(scratch()) {
        Probe::Image { w, h, .. } => Some((w, h)),
        Probe::Failed(_) => None,
    };
    assert_eq!(
        images::header_of(file).ok(),
        probed,
        "piped and probed headers disagree"
    );
    let mut asked = None;
    let decoded = pixels::decode_to(scratch(), |px| {
        // fitted into a box, as print and the TUI ask; or a size of its own, past the image's too
        let size = if fit {
            pixels::fitted(px, (1 + a * 8, 1 + b * 8))
        } else {
            (1 + a * 2, 1 + b * 2)
        };
        asked = Some((px, size));
        size
    });
    let Ok(out) = decoded else {
        return;
    };
    let (px, size) = asked.expect("decode_to asks for a size before it decodes");
    let want = (size.0.clamp(1, px.0.max(1)), size.1.clamp(1, px.1.max(1)));
    assert_eq!((out.width(), out.height()), want, "{px:?} asked {size:?}");
    assert!(matches!(
        out,
        DynamicImage::ImageRgb8(_) | DynamicImage::ImageRgba8(_)
    ));

    // the same file decoded whole by `image`, shrunk naively as stored, then turned. A whole decode and a naive
    // mean take ~10 s on a lying 65,498-wide header, so the reference runs up to 4 MP, where it costs little and
    // the fuzzer keeps its pace; ada's own decode above is still run, and bounded, at any size
    let reader = || {
        ImageReader::new(Cursor::new(file))
            .with_guessed_format()
            .ok()
    };
    let small = reader()
        .and_then(|r| r.into_dimensions().ok())
        .is_some_and(|(w, h)| u64::from(w) * u64::from(h) <= 4 << 20);
    let whole = reader()
        .filter(|_| small)
        .and_then(|r| r.into_decoder().ok())
        .and_then(|mut d| {
            let o = d.orientation().unwrap_or(Orientation::NoTransforms);
            DynamicImage::from_decoder(d).ok().map(|img| (img, o))
        });
    if let Some((img, o)) = whole {
        let img = match img {
            DynamicImage::ImageLuma8(_)
            | DynamicImage::ImageLumaA8(_)
            | DynamicImage::ImageRgb8(_)
            | DynamicImage::ImageRgba8(_) => Some(img),
            // ada's JPEG path turns the rest to 8-bit RGB(A) as `image` does; its PNG path strips
            // 16-bit samples where `image` scales them, so those don't compare
            other if image::guess_format(file).ok() != Some(ImageFormat::Png) => {
                Some(if other.color().has_alpha() {
                    DynamicImage::ImageRgba8(other.to_rgba8())
                } else {
                    DynamicImage::ImageRgb8(other.to_rgb8())
                })
            }
            _ => None,
        };
        // a GIF frame gif decodes one way read whole (`image`) and another a row at a time (ada):
        // the frame's rows on the screen as ada reads them, composed as `image` composes it, are the
        // reference
        let img = match img {
            Some(_) if image::guess_format(file).ok() == Some(ImageFormat::Gif) => {
                gif_rows_on_screen(file).or(img)
            }
            img => img,
        };
        if let Some(img) = img {
            let stored = (img.width(), img.height());
            assert_eq!(upright(stored, o), px, "ada and image disagree on the size");
            let dst = upright(want, o);
            let channels = usize::from(img.color().channel_count());
            let shrunk = naive(stored, dst, channels, img.as_bytes());
            let mut reference = if channels.is_multiple_of(2) {
                DynamicImage::ImageRgba8(
                    image::RgbaImage::from_raw(dst.0, dst.1, shrunk).expect("sized"),
                )
            } else {
                DynamicImage::ImageRgb8(
                    image::RgbImage::from_raw(dst.0, dst.1, shrunk).expect("sized"),
                )
            };
            reference.apply_orientation(o);
            assert!(
                reference.as_bytes() == out.as_bytes(),
                "{stored:?} {o:?} → {want:?}, {channels} channels: pixels differ from the naive box mean"
            );
        }
    }

    // kitty's PNG, decoded back, is the pixels
    let mut stream = Vec::new();
    kitty::transmit(
        &mut stream,
        1 + u32::from(*flags),
        &Payload::Pixels(&out),
        10,
        5,
    )
    .expect("transmit");
    let back = received(&stream);
    let back = if out.color().has_alpha() {
        DynamicImage::ImageRgba8(back.to_rgba8())
    } else {
        DynamicImage::ImageRgb8(back.to_rgb8())
    };
    assert!(
        back.as_bytes() == out.as_bytes(),
        "kitty's PNG doesn't decode to the pixels sent"
    );

    // a host's rows of text (FEAT-037), for an image the reference could decode too
    if small {
        host_rows(data[0], data[1], *flags);
    }
});

/// The scratch file encoded for a protocol, as rows of text (`Encoded::rows`, FEAT-037): every
/// row asked for inside the image, each its columns wide; kitty's transmission with the first
/// rows asked for and never again, a sixel image from the first row's cell, an iTerm2 PNG a row
/// when no column is cut; the same cells a grid is painted with, where the text holds them
/// (kitty's placeholders, half-blocks), and blanks elsewhere.
fn host_rows(a: u8, b: u8, flags: u8) {
    let proto = Proto::ALL[usize::from(flags >> 1) % Proto::ALL.len()];
    let cell = Size::new(2 + u16::from(flags >> 3), 4 + u16::from(flags >> 3) * 2);
    let key = ImageKey {
        path: scratch().clone(),
        mtime: None,
        size: Size::new(1 + u16::from(a % 24), 1 + u16::from(b % 12)),
    };
    let Ok(image) = images::encode(&Encoder::new(proto, cell), &key) else {
        return;
    };
    let size = image.size();
    assert!(
        size.width <= key.size.width && size.height <= key.size.height,
        "{proto:?}: encoded at {size:?} for {:?}",
        key.size
    );
    // a cut first, part of its rows and columns, unless both bytes ask for all of it
    let (start, end) = (u16::from(a >> 5), u16::from(b >> 4));
    let (rows, cols) = match a & 0x10 {
        0 => (0..u16::MAX, u16::MAX),
        _ => (start..start + end, 1 + u16::from(b & 7)),
    };
    let shown = rows.start.min(size.height)..rows.end.min(size.height);
    let shown_cols = cols.min(size.width);
    let first = image.rows(rows.clone(), cols);
    check_rows(proto, &first, shown.clone(), shown_cols, size);
    let sent = |r: &images::Rows| r.seqs.iter().any(|s| s.1.starts_with("\x1b_Ga=T"));
    if proto == Proto::Kitty {
        let asked = !shown.is_empty() && shown_cols > 0;
        assert_eq!(sent(&first), asked, "kitty sent: {:?}", first.seqs);
    }
    // all of it, then painted into a grid
    let all = image.rows(0..size.height, size.width);
    check_rows(proto, &all, 0..size.height, size.width, size);
    if proto == Proto::Kitty {
        assert!(
            !sent(&all) || !sent(&first),
            "kitty sent twice: {:?}",
            all.seqs
        );
    }
    let area = Rect::new(0, 0, size.width, size.height);
    let mut grid = Grid::empty(area);
    images::render(&image, &mut grid, area, 0, 0);
    if matches!(proto, Proto::Kitty | Proto::Halfblocks) {
        for (y, text) in all.text.iter().enumerate() {
            let cells: String = (0..size.width)
                .map(|x| grid.symbol((x, y as u16)))
                .collect();
            let mut plain = stdin::strip(text).into_owned();
            if proto == Proto::Kitty {
                // every cell numbered by its row's and column's diacritics; the grid keeps those
                // beside the placeholder, so its symbol is the placeholder alone
                let mut want = String::new();
                kitty::placeholders(y as u16, size.width, &mut want);
                assert_eq!(plain, want, "kitty row {y}: placeholders");
                plain.retain(|c| c == kitty::PLACEHOLDER);
            }
            assert_eq!(plain, cells, "{proto:?} row {y}: text and grid differ");
        }
    }
}

fn check_rows(proto: Proto, got: &images::Rows, rows: Range<u16>, cols: u16, size: Size) {
    let n = if cols == 0 { 0 } else { rows.len() };
    assert_eq!(
        got.text.len(),
        rows.len(),
        "{proto:?} {rows:?}×{cols} of {size:?}"
    );
    for (text, y) in got.text.iter().zip(rows.clone()) {
        let plain = stdin::strip(text);
        let width: usize = plain.chars().map(|c| c.width().unwrap_or(0)).sum();
        assert_eq!(width, usize::from(cols), "{proto:?} row {y}: {text:?}");
        if matches!(proto, Proto::Sixel | Proto::Iterm2) {
            assert!(
                plain.chars().all(|c| c == ' '),
                "{proto:?} row {y}: {text:?}"
            );
        }
    }
    for (row, seq) in &got.seqs {
        assert!(
            rows.contains(row),
            "{proto:?}: a sequence at row {row} of {rows:?}"
        );
        assert!(!seq.is_empty(), "{proto:?}: an empty sequence at row {row}");
    }
    let at: Vec<u16> = got.seqs.iter().map(|s| s.0).collect();
    match proto {
        Proto::Sixel if n > 0 => assert_eq!(at, [rows.start], "sixel's {rows:?}×{cols}"),
        Proto::Iterm2 if n > 0 && cols == size.width => {
            assert_eq!(at, rows.clone().collect::<Vec<_>>(), "iTerm2's {rows:?}")
        }
        Proto::Iterm2 => assert!(
            at.is_empty(),
            "iTerm2's {rows:?}×{cols} of {size:?}: {at:?}"
        ),
        Proto::Halfblocks => assert!(at.is_empty(), "half-blocks send nothing: {at:?}"),
        _ => assert!(n > 0 || at.is_empty(), "nothing shown, {at:?} sent"),
    }
}
