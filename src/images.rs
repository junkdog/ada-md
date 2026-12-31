//! Images (ADR-09, architecture §9), all of them ada's own: kitty and half-blocks as print draws
//! them ([`kitty`], [`pixels::HalfBlock`]; CS-1 of the clean-slate plan), the terminal's query
//! ([`probe`](mod@crate::probe), CS-2), and sixel and iTerm2 ([`sixel`], [`iterm`]; CS-3).
//!
//! The terminal is queried once at startup, and answers on the input thread while the text paints
//! (O-06); its protocol, font cell size and how kitty images go (in shared memory where it reads
//! them, IMG-002) reach `update` as `Msg::Graphics`, and start the image worker. Reading an
//! image's header touches the filesystem, so it is a world effect (`Cmd::ProbeImages`) whose
//! result is recorded. Decoding and encoding run on a worker
//! (`Cmd::DecodeImage`) and are cached by `(path, mtime, cells)`. Hermetic replay has no image
//! bytes to recompute them from, so replayed images stay placeholders.

use std::collections::{HashMap, VecDeque};
use std::fmt;
use std::fs;
use std::io::{BufRead, Cursor, Seek, Write};
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::mpsc::{self, Sender};
use std::thread;
use std::time::{Instant, UNIX_EPOCH};

use crate::geom::{Rect, Size};
use crate::style::{Color, Kind, Style};
use image::metadata::Orientation;
use image::{ImageDecoder, ImageReader};

use crate::grid::{Carry, Grid};
use crate::pixels::{self, HalfBlock};
use crate::sixel::{self, Dither};
use crate::{filetype, guard, iterm, kitty, probe};

use crate::app::{self, Computed, Msg};

/// Encoded images kept before the oldest are dropped.
const CACHE_CAP: usize = 48;

/// A terminal graphics protocol.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Proto {
    Kitty,
    Sixel,
    Iterm2,
    Halfblocks,
}

impl Proto {
    pub const ALL: [Proto; 4] = [Proto::Kitty, Proto::Sixel, Proto::Iterm2, Proto::Halfblocks];

    pub fn name(self) -> &'static str {
        match self {
            Proto::Kitty => "kitty",
            Proto::Sixel => "sixel",
            Proto::Iterm2 => "iterm2",
            Proto::Halfblocks => "halfblocks",
        }
    }

    pub fn parse(name: &str) -> Option<Proto> {
        Proto::ALL.into_iter().find(|p| p.name() == name)
    }
}

/// How kitty images reach the terminal: in the output, or in shared memory (IMG-002), which the
/// probe offers when the terminal reads its shared memory query.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Wire {
    /// A PNG, base64 in the escape sequence.
    #[default]
    Stream,
    /// The pixels in a shared memory object the escape names ([`kitty::transmit_shm`]).
    Shm,
}

impl Wire {
    pub fn name(self) -> &'static str {
        match self {
            Wire::Stream => "stream",
            Wire::Shm => "shm",
        }
    }

    pub fn parse(name: &str) -> Option<Wire> {
        [Wire::Stream, Wire::Shm]
            .into_iter()
            .find(|w| w.name() == name)
    }
}

/// Whether to show images: `--no-images`, `--image-protocol P`, or what the terminal supports.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ImageMode {
    Off,
    #[default]
    Auto,
    Force(Proto),
}

/// What `update` knows about the terminal's images.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Graphics {
    pub proto: Proto,
    /// The font's cell size in pixels.
    pub cell: Size,
    /// How kitty images go.
    pub wire: Wire,
    /// What it does with a sixel or iTerm2 image in rows that move.
    pub carry: Carry,
}

impl Graphics {
    /// The message that tells `update`.
    pub fn msg(self) -> Msg {
        Msg::Graphics {
            proto: self.proto,
            cell: app::Size {
                w: self.cell.width,
                h: self.cell.height,
            },
            wire: self.wire,
            carry: self.carry,
        }
    }
}

/// What the environment decides before the terminal is asked anything.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Plan {
    /// Write [`query`] and read the replies.
    pub ask: bool,
    /// The protocol, whatever the terminal says: the cell size is still asked for.
    pub forced: Option<Proto>,
}

/// How to find the terminal's image support: `None` when images are off. Inside tmux, half-blocks
/// without asking: kitty graphics don't work there (plan Q10), sixel and iTerm2 reach the terminal
/// only through tmux's passthrough, which misplaces them and loses them on tmux's redraws
/// (KNOWN_ISSUES.md), and a detached tmux answers no query (O-20).
pub fn plan(mode: ImageMode, env: impl Fn(&str) -> Option<String>) -> Option<Plan> {
    let forced = match mode {
        ImageMode::Off => return None,
        ImageMode::Auto => None,
        ImageMode::Force(p) => Some(p),
    };
    let tmux = env("TMUX").is_some_and(|v| !v.is_empty())
        || env("TERM").is_some_and(|t| t.starts_with("tmux"))
        || env("TERM_PROGRAM").is_some_and(|t| t == "tmux");
    Some(if tmux {
        Plan {
            ask: false,
            forced: Some(forced.unwrap_or(Proto::Halfblocks)),
        }
    } else {
        Plan {
            ask: cfg!(any(unix, windows)),
            forced,
        }
    })
}

/// The terminal's image support, from what it `found` to say, with ratatui-image 11.1's rules:
/// kitty, then sixel, then iTerm2 from the environment, else half-blocks. WezTerm and Konsole
/// answer kitty's query but draw no Unicode placeholders, and Konsole's sixel is buggy
/// (ratatui-image's compatibility matrix), so neither is taken from them. The cell size comes
/// from `CSI 16t`, else `CSI 14t` over the terminal's `cells`, else `TIOCGWINSZ` (`winsize`);
/// with none of them, half-blocks at 10×20. Kitty images go in shared memory when the terminal
/// read the shared memory query.
pub fn decide(
    plan: Plan,
    found: &probe::Found,
    env: impl Fn(&str) -> Option<String>,
    cells: Size,
    winsize: Option<Size>,
) -> Graphics {
    let set = |name| env(name).is_some_and(|v| !v.is_empty());
    let area = |(w, h): (u16, u16)| {
        (cells.width > 0 && cells.height > 0).then(|| Size::new(w / cells.width, h / cells.height))
    };
    let cell = found
        .cell
        .map(|(w, h)| Size::new(w, h))
        .filter(|c| c.width > 0 && c.height > 0)
        .or_else(|| found.text_area.and_then(area))
        .filter(|c| c.width > 0 && c.height > 0)
        .or(winsize);
    let trusted = !set("WEZTERM_EXECUTABLE") && !set("KONSOLE_VERSION");
    let iterm2 = env("TERM_PROGRAM").is_some_and(|t| {
        [
            "iTerm",
            "WezTerm",
            "mintty",
            "vscode",
            "Tabby",
            "Hyper",
            "rio",
            "Bobcat",
            "WarpTerminal",
        ]
        .iter()
        .any(|name| t.contains(name))
    }) || env("LC_TERMINAL").is_some_and(|t| t.contains("iTerm"));
    let proto = plan.forced.unwrap_or(match cell {
        None => Proto::Halfblocks,
        Some(_) if trusted && found.kitty == Some(true) => Proto::Kitty,
        Some(_) if trusted && found.sixel() => Proto::Sixel,
        Some(_) if iterm2 => Proto::Iterm2,
        Some(_) => Proto::Halfblocks,
    });
    let wire = if proto == Proto::Kitty && found.kitty_shm == Some(true) {
        Wire::Shm
    } else {
        Wire::Stream
    };
    Graphics {
        proto,
        cell: cell.unwrap_or(Size::new(10, 20)),
        wire,
        carry: carry(found.version.as_deref().unwrap_or_default()),
    }
}

/// What the terminal that calls itself `version` does with a sixel or iTerm2 image's pixels when
/// their rows move (O-029). Only the terminals that were looked at, by pixel (xterm 415, WezTerm
/// 20260716, foot 1.29), move them; the name comes from the terminal, not the environment, which
/// ssh leaves behind. xterm.js, VS Code's, calls itself `xterm.js(…)`, and isn't one of them.
fn carry(version: &str) -> Carry {
    if version.starts_with("XTerm(") || version.starts_with("WezTerm ") {
        Carry::Yes
    } else if version.starts_with("foot(") {
        Carry::Inside
    } else {
        Carry::No
    }
}

/// What the probe writes: the shared memory query where ada makes one ([`kitty::shm_query`]),
/// then [`probe::QUERY`]. Once the replies are in, [`kitty::shm_query_done`].
pub fn query() -> Vec<u8> {
    let mut q = kitty::shm_query().unwrap_or_default();
    q.extend_from_slice(probe::QUERY);
    q
}

/// Ask the terminal and wait for its answer, for a tool that reads nothing else meanwhile (the TUI
/// reads the answer on its input thread instead). Call it in raw mode. `None` when images are off.
pub fn detect(mode: ImageMode) -> Option<Graphics> {
    let env = |name: &str| std::env::var(name).ok();
    let plan = plan(mode, env)?;
    let found = if plan.ask {
        let mut out = std::io::stdout();
        let sent = out.write_all(&query()).and_then(|()| out.flush());
        let found = sent.map(|()| probe::read(Instant::now() + probe::WAIT, |_| true));
        kitty::shm_query_done();
        found.ok()?
    } else {
        probe::Found::default()
    };
    let (w, h) = crossterm::terminal::size().unwrap_or((0, 0));
    Some(decide(plan, &found, env, Size::new(w, h), winsize_cell()))
}

/// What encodes images for the terminal: its protocol, the font's cell size, and how kitty
/// images go.
#[derive(Clone, Copy, Debug)]
pub struct Encoder {
    proto: Proto,
    cell: Size,
    wire: Wire,
}

impl Encoder {
    pub fn new(proto: Proto, cell: Size) -> Encoder {
        let cell = Size::new(cell.width.max(1), cell.height.max(1));
        Encoder {
            proto,
            cell,
            wire: Wire::Stream,
        }
    }

    /// Kitty images go by `wire`. Shared memory is Linux's only: elsewhere they're streamed.
    pub fn wire(self, wire: Wire) -> Encoder {
        let wire = if cfg!(target_os = "linux") {
            wire
        } else {
            Wire::Stream
        };
        Encoder { wire, ..self }
    }

    /// Half-blocks at 10×20, for a terminal that wasn't asked.
    pub fn halfblocks() -> Encoder {
        Encoder::new(Proto::Halfblocks, Size::new(10, 20))
    }
}

/// The protocol for printed images, from the environment alone: under fzf, which owns the
/// terminal, there is no asking it. Kitty (and Ghostty) get unicode placeholders, everything else
/// half-blocks, and inside tmux half-blocks only, as in the TUI. Printing has no sixel or iTerm2:
/// forcing one prints half-blocks.
pub fn print_proto(mode: ImageMode, env: impl Fn(&str) -> Option<String>) -> Option<Proto> {
    let set = |name| env(name).is_some_and(|v| !v.is_empty());
    let proto = match mode {
        ImageMode::Off => return None,
        ImageMode::Force(p) => p,
        ImageMode::Auto if set("TMUX") => Proto::Halfblocks,
        ImageMode::Auto => {
            let term = env("TERM").unwrap_or_default();
            let kitty = set("KITTY_WINDOW_ID") || term == "xterm-kitty";
            let ghostty = set("GHOSTTY_RESOURCES_DIR") || term == "xterm-ghostty";
            if kitty || ghostty {
                Proto::Kitty
            } else {
                Proto::Halfblocks
            }
        }
    };
    Some(match proto {
        Proto::Kitty => Proto::Kitty,
        _ => Proto::Halfblocks,
    })
}

/// The font's cell size, from the terminal's size in cells and pixels (`TIOCGWINSZ` on
/// `/dev/tty`, as `kitten icat` reads it), or 10×20 when it reports no pixels.
pub fn cell_size() -> Size {
    winsize_cell().unwrap_or(Size::new(10, 20))
}

/// The font's cell size by `TIOCGWINSZ`, if the terminal reports pixels.
pub fn winsize_cell() -> Option<Size> {
    crossterm::terminal::window_size()
        .ok()
        .filter(|s| s.columns > 0 && s.rows > 0 && s.width > 0 && s.height > 0)
        .map(|s| Size::new((s.width / s.columns).max(1), (s.height / s.rows).max(1)))
}

/// What reading an image's header found.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Probe {
    /// The size in pixels, upright (EXIF orientation applied), and the file's [`mtime_of`].
    Image {
        w: u32,
        h: u32,
        mtime: Option<u64>,
    },
    Failed(String),
}

/// Read an image's header: cheap, as nothing is decoded.
pub fn probe(path: &Path) -> Probe {
    // the time first: a file written meanwhile has a newer one at the next probe
    let mtime = mtime_of(path);
    match reader(path).and_then(header) {
        Ok((w, h)) => Probe::Image { w, h, mtime },
        Err(e) => Probe::Failed(e),
    }
}

/// The upright size of the image `bytes` hold, from its header: a piped image is checked by it
/// before it's written anywhere.
pub fn header_of(bytes: &[u8]) -> Result<(u32, u32), String> {
    ImageReader::new(Cursor::new(bytes))
        .with_guessed_format()
        .map_err(|e| e.to_string())
        .and_then(header)
}

/// The extension of the image that `bytes` are, all of one (ACT-040): they start as it does, its header reads, and
/// its end is there. Base64 is often wrapped at 76 letters, and the first line alone has a PNG's whole header.
pub fn whole_ext(bytes: &[u8]) -> Option<&'static str> {
    let ext = filetype::image_ext(bytes)?;
    let ends = match ext {
        "png" => bytes.ends_with(b"\0\0\0\0IEND\xaeB`\x82"),
        // a spinner's maker wrote `nul`s after it, and its last block ends in one
        "gif" => {
            let nuls = bytes.iter().rev().take_while(|&&b| b == 0).count();
            bytes.ends_with(b";") || bytes[..bytes.len() - nuls].ends_with(b"\0;")
        }
        _ => jpeg_ends(bytes),
    };
    // F-05: another's code, on bytes nobody vouches for
    let reads = || guard::catch(|| header_of(bytes).is_ok()) == Some(true);
    (ends && reads()).then_some(ext)
}

/// Whether the JPEG `bytes` start as has its end mark. A phone writes its own data after that, and the image's
/// metadata may hold a small JPEG with a mark of its own, so it is come to a segment at a time.
fn jpeg_ends(bytes: &[u8]) -> bool {
    let ends = || {
        // past the mark that starts it
        let mut at = 2;
        loop {
            // a segment starts here, or a scan's data goes on up to the next mark
            at += memchr::memchr(0xff, bytes.get(at..)?)?;
            at += bytes[at..].iter().take_while(|&&b| b == 0xff).count();
            let mark = *bytes.get(at)?;
            at += 1;
            match mark {
                0xd9 => return Some(()),
                // an `ff` of the data, and marks with nothing after them
                0 | 1 | 0xd0..=0xd8 => {}
                _ => at += usize::from(u16::from_be_bytes(*bytes.get(at..)?.first_chunk()?)),
            }
        }
    };
    ends().is_some()
}

/// The upright size `reader`'s header gives, which has to be some pixels.
fn header<R: BufRead + Seek>(reader: ImageReader<R>) -> Result<(u32, u32), String> {
    let mut decoder = reader.into_decoder().map_err(|e| e.to_string())?;
    let (w, h) = decoder.dimensions();
    if w == 0 || h == 0 {
        return Err("the image is empty".into());
    }
    let turned = matches!(
        decoder.orientation().unwrap_or(Orientation::NoTransforms),
        Orientation::Rotate90
            | Orientation::Rotate270
            | Orientation::Rotate90FlipH
            | Orientation::Rotate270FlipH
    );
    Ok(if turned { (h, w) } else { (w, h) })
}

/// A file's modification time, to the nanosecond, with its size mixed in: a number that says
/// whether the file was written since, and nothing else (RLD-013). The size tells writes apart
/// where the filesystem's clock doesn't: it may tick every few milliseconds, or every second or two.
pub fn mtime_of(path: &Path) -> Option<u64> {
    // odd, so that two sizes never come to the same
    const SPREAD: u64 = 0x9e37_79b9_7f4a_7c15;
    let meta = fs::metadata(path).ok()?;
    let since = meta.modified().ok()?.duration_since(UNIX_EPOCH).ok()?;
    let mixed = (since.as_nanos() as u64).wrapping_add(meta.len().wrapping_mul(SPREAD));
    // a recording's integers are `i64`s
    Some(mixed & i64::MAX as u64)
}

fn reader(path: &Path) -> Result<ImageReader<std::io::BufReader<fs::File>>, String> {
    ImageReader::open(path)
        .and_then(ImageReader::with_guessed_format)
        .map_err(|e| e.to_string())
}

/// The cells an image of `px` pixels takes: its natural size at the font's `cell` size, scaled
/// down to fit `max` cells if it must, keeping its aspect ratio.
pub fn fit(px: (u32, u32), cell: Size, max: Size) -> Size {
    let cols = f64::from(px.0) / f64::from(cell.width.max(1));
    let rows = f64::from(px.1) / f64::from(cell.height.max(1));
    let scale = (f64::from(max.width) / cols)
        .min(f64::from(max.height) / rows)
        .min(1.0);
    // a hair under, so that an exact fit doesn't round up past it
    let cells = |n: f64, max: u16| ((n * scale - 1e-9).ceil() as u16).clamp(1, max.max(1));
    Size::new(cells(cols, max.width), cells(rows, max.height))
}

/// An encoded image: the cache key, and what a decode job produces.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct ImageKey {
    pub path: PathBuf,
    pub mtime: Option<u64>,
    /// Columns × rows.
    pub size: Size,
}

/// An image encoded for the terminal, ready to paint.
#[derive(Clone)]
pub struct Encoded(Arc<Image>);

enum Image {
    /// Sent to the terminal once, by the first frame that paints it; its cells are placeholders.
    Kitty {
        size: Size,
        transmit: Transmit,
        /// A frame has carried the transmission.
        sent: AtomicBool,
    },
    /// Row by row.
    Halfblocks { size: Size, cells: Box<[HalfBlock]> },
    /// Mapped to its palette once; any run of its rows is written as one sixel image from their
    /// first cell.
    Sixel {
        id: Color,
        size: Size,
        /// The font's cell size in pixels.
        cell: Size,
        pixels: Box<sixel::Indexed>,
    },
    /// A PNG a row, each written from the row's first cell.
    Iterm2 {
        id: Color,
        size: Size,
        rows: Box<[Box<str>]>,
    },
}

/// What transmits a kitty image to the terminal. The first frame that paints the image sends it,
/// but the main screen has an image store of its own, which a frame kept on quit has to send it
/// to again.
pub struct Transmit {
    /// The image's id: its placeholders' foreground color.
    pub color: u32,
    how: How,
}

enum How {
    /// The escape sequences, the PNG in them.
    Stream(Box<str>),
    /// The pixels, put in a new shared memory object for each send: the terminal unlinks the one
    /// it reads. Held instead of a stream's sequence, about the same size on a photo.
    Shm {
        pixels: image::DynamicImage,
        size: Size,
    },
}

impl Transmit {
    /// The escape sequence that sends the image. In shared memory, each call makes the object
    /// the sequence names; should that fail, the pixels go in the sequence, as a PNG.
    pub fn seq(&self) -> String {
        match &self.how {
            How::Stream(seq) => seq.to_string(),
            How::Shm { pixels, size } => {
                let mut seq = String::new();
                #[cfg(target_os = "linux")]
                if kitty::transmit_shm(&mut seq, self.color, pixels, size.width, size.height)
                    .is_ok()
                {
                    return seq;
                }
                let payload = kitty::Payload::Pixels(pixels);
                let mut out = Vec::new();
                let sent = kitty::transmit(&mut out, self.color, &payload, size.width, size.height);
                if sent.is_ok() {
                    seq = String::from_utf8(out).unwrap_or_default();
                }
                seq
            }
        }
    }
}

impl fmt::Debug for Transmit {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let how = match &self.how {
            How::Stream(seq) => format!("stream of {} bytes", seq.len()),
            How::Shm { pixels, .. } => format!("shm of {} bytes", pixels.as_bytes().len()),
        };
        write!(f, "Transmit({:06x}, {how})", self.color)
    }
}

impl Encoded {
    pub fn size(&self) -> Size {
        match &*self.0 {
            Image::Kitty { size, .. }
            | Image::Halfblocks { size, .. }
            | Image::Sixel { size, .. }
            | Image::Iterm2 { size, .. } => *size,
        }
    }

    pub fn transmit(&self) -> Option<&Transmit> {
        match &*self.0 {
            Image::Kitty { transmit, .. } => Some(transmit),
            _ => None,
        }
    }
}

impl fmt::Debug for Encoded {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let size = self.size();
        write!(f, "Encoded({}x{})", size.width, size.height)
    }
}

impl PartialEq for Encoded {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}

impl Eq for Encoded {}

/// Kitty images encoded so far, which number the next one's id.
static KITTY_IMAGES: AtomicU32 = AtomicU32::new(0);

/// A new sixel or iTerm2 image's id, which tells its cells from another's between two frames: a
/// color, as it takes the place of the cell's foreground.
fn new_cover_id() -> Color {
    static COVERS: AtomicU32 = AtomicU32::new(0);
    let [_, r, g, b] = COVERS.fetch_add(1, Ordering::Relaxed).to_be_bytes();
    Color::rgb(r, g, b)
}

/// Decode an image and encode it for the terminal, fitted to `key.size` cells. It's decoded
/// straight to the pixels those cells hold ([`pixels::decode`]), so there is nothing left to
/// resize. Kitty and half-blocks are drawn as print draws them, but for kitty images in shared
/// memory, whose pixels are kept for the paint to put in an object. A sixel image is mapped to its
/// palette here and written by the frame's encoder (`Encoded::draw`), which knows which rows the
/// terminal lacks; iTerm2's rows are all encoded here.
pub fn encode(encoder: &Encoder, key: &ImageKey) -> Result<Encoded, String> {
    let font = encoder.cell;
    let (cols, rows) = (key.size.width, key.size.height);
    let max = (
        u32::from(cols) * u32::from(font.width),
        u32::from(rows) * u32::from(font.height),
    );
    let image = match encoder.proto {
        Proto::Kitty => {
            let (cols, rows) = (cols.min(kitty::MAX_CELLS), rows.min(kitty::MAX_CELLS));
            let max = (
                u32::from(cols) * u32::from(font.width),
                u32::from(rows) * u32::from(font.height),
            );
            let px = match probe(&key.path) {
                Probe::Image { w, h, .. } => (w, h),
                Probe::Failed(why) => return Err(why),
            };
            let pixels = kitty::pixels(&key.path, px, max)?;
            let id = kitty::image_id(KITTY_IMAGES.fetch_add(1, Ordering::Relaxed), false);
            let size = Size::new(cols, rows);
            let how = match pixels {
                // A PNG that fits goes as the file in either wire. Decoded for shared memory, fit.png
                // showed 4.5 ms sooner but cost ada 5.3 ms more CPU and its pixels 1.2 MB (IMG-005)
                Some(pixels) if encoder.wire == Wire::Shm => How::Shm { pixels, size },
                pixels => {
                    let payload = match &pixels {
                        Some(image) => kitty::Payload::Pixels(image),
                        None => kitty::Payload::Png(&key.path),
                    };
                    let mut seq = Vec::new();
                    kitty::transmit(&mut seq, id, &payload, cols, rows)
                        .map_err(|e| e.to_string())?;
                    How::Stream(String::from_utf8(seq).map_err(|e| e.to_string())?.into())
                }
            };
            Image::Kitty {
                size,
                transmit: Transmit { color: id, how },
                sent: AtomicBool::new(false),
            }
        }
        Proto::Halfblocks => {
            let image = pixels::decode_to(&key.path, |_| (u32::from(cols), 2 * u32::from(rows)))?;
            let cells = (0..u32::from(rows))
                .flat_map(|y| (0..u32::from(cols)).map(move |x| (x, y)))
                .map(|at| HalfBlock::of(&image, (cols, rows), at))
                .collect();
            Image::Halfblocks {
                size: key.size,
                cells,
            }
        }
        Proto::Sixel => {
            // undithered: the best match to the source, and the fastest (the plan's Q1)
            let image = pixels::decode(&key.path, max)?;
            let pixels = sixel::Indexed::new(&image, sixel::MAX_COLORS, Dither::None);
            // the bands from its top, so that its first frame only joins them; one cut at the
            // screen's top writes its own
            pixels.prepare();
            Image::Sixel {
                id: new_cover_id(),
                size: key.size,
                cell: Size::new(font.width, font.height),
                pixels: Box::new(pixels),
            }
        }
        Proto::Iterm2 => {
            let image = pixels::decode(&key.path, max)?;
            let cell = (u32::from(font.width), u32::from(font.height));
            Image::Iterm2 {
                id: new_cover_id(),
                size: key.size,
                rows: iterm::rows(&image, cell, cols, rows)
                    .map_err(|e| e.to_string())?
                    .into(),
            }
        }
    };
    Ok(Encoded(Arc::new(image)))
}

/// A decode job for the image worker.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Job {
    pub key: ImageKey,
    /// On screen: goes to the front of the queue.
    pub urgent: bool,
}

impl Job {
    pub fn run(&self, encoder: &Encoder) -> Msg {
        let ImageKey { path, mtime, size } = self.key.clone();
        Msg::ImageReady {
            path,
            mtime,
            size: app::Size {
                w: size.width,
                h: size.height,
            },
            image: Computed(Some(encode(encoder, &self.key))),
        }
    }
}

/// Start the image worker. Jobs on screen jump the queue; the rest run in order.
pub fn spawn_worker(encoder: Encoder, tx: Sender<Msg>) -> Sender<Job> {
    let (jobs_tx, jobs) = mpsc::channel::<Job>();
    thread::spawn(move || {
        let mut queue: VecDeque<Job> = VecDeque::new();
        loop {
            if queue.is_empty() {
                let Ok(job) = jobs.recv() else {
                    return;
                };
                queue.push_back(job);
            }
            for job in jobs.try_iter() {
                queue.retain(|j| j.key != job.key);
                if job.urgent {
                    queue.push_front(job);
                } else {
                    queue.push_back(job);
                }
            }
            let Some(job) = queue.pop_front() else {
                continue;
            };
            if tx.send(job.run(&encoder)).is_err() {
                return;
            }
        }
    });
    jobs_tx
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Entry {
    /// A job is on its way.
    Pending,
    Ready(Encoded),
    /// Why not, on one line ([`one_line`]).
    Failed(String),
}

/// Why an image failed, as one line to show in its place: a decoder's message can hold line
/// breaks (zune-jpeg's "Not enough bytes …" ends in one), which in a print were an extra line
/// (fuzz round 16). Each run of whitespace and control characters is one space, trimmed.
pub fn one_line(why: &str) -> String {
    let mut line = String::with_capacity(why.len());
    for word in why.split(|c: char| c.is_whitespace() || c.is_control()) {
        if !word.is_empty() {
            if !line.is_empty() {
                line.push(' ');
            }
            line.push_str(word);
        }
    }
    line
}

/// Encoded images, by key. The least recently requested go first once it holds `CACHE_CAP`.
#[derive(Debug, Default)]
pub struct ImageCache {
    map: HashMap<ImageKey, Entry>,
    /// Least recently requested first.
    order: VecDeque<ImageKey>,
}

impl ImageCache {
    pub fn get(&self, key: &ImageKey) -> Option<&Entry> {
        self.map.get(key)
    }

    /// The kitty images' transmissions.
    pub fn transmits(&self) -> impl Iterator<Item = &Transmit> {
        self.map.values().filter_map(|e| match e {
            Entry::Ready(image) => image.transmit(),
            _ => None,
        })
    }

    /// Whether `key` needs a decode job, marking it pending if so. Images on screen are
    /// requested again as the view changes, which keeps them from being dropped.
    pub fn request(&mut self, key: &ImageKey) -> bool {
        if self.map.contains_key(key) {
            if let Some(i) = self.order.iter().position(|k| k == key)
                && let Some(k) = self.order.remove(i)
            {
                self.order.push_back(k);
            }
            return false;
        }
        self.put(key.clone(), Entry::Pending);
        true
    }

    pub fn insert(&mut self, key: ImageKey, result: Result<Encoded, String>) {
        let entry = match result {
            Ok(image) => Entry::Ready(image),
            Err(e) => Entry::Failed(one_line(&e)),
        };
        self.put(key, entry);
    }

    fn put(&mut self, key: ImageKey, entry: Entry) {
        if self.map.insert(key.clone(), entry).is_none() {
            self.order.push_back(key);
        }
        while self.order.len() > CACHE_CAP {
            if let Some(old) = self.order.pop_front() {
                self.map.remove(&old);
            }
        }
    }
}

/// An image's rows as text, for a host that paints rows of text rather than ada's [`Grid`]
/// (FEAT-037): what [`Encoded::rows`] gives.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Rows {
    /// Each row's text, the first row asked for first: `cols` cells, SGR-styled, ending with no
    /// style left on and no newline. Kitty's placeholders in the image's id color, half-blocks,
    /// or blanks where a sixel or iTerm2 image goes.
    pub text: Vec<String>,
    /// Escape sequences to write once the rows are, each with the cursor on the first cell of
    /// its row (the image's row, not an index into `text`), in order: kitty's transmission the
    /// first time the image is shown, a sixel image of the rows shown (erasing its cells first),
    /// iTerm2's image a row. A sixel or iTerm2 image moves the cursor its own way, so the host
    /// puts it back after, and writes the image again whenever its rows are written again or
    /// the rows shown change.
    pub seqs: Vec<(u16, String)>,
}

/// What painting rows of an image takes, the same for [`render`]'s grid and [`Encoded::rows`]'
/// text, in the order the cells and sequences are to be written.
enum Part<'a> {
    /// Row `row`'s placeholders, the first `cols` columns, in the image's id color.
    Placeholders { row: u16, color: Color },
    /// Row `row`'s half-blocks, the first `cols` columns.
    Halfblocks { row: u16, cells: &'a [HalfBlock] },
    /// The kitty image's transmission, before the placeholder at row `row`'s first column.
    Transmit { row: u16, color: Color, seq: String },
    /// Rows drawn over by the sequences [`Encoded::draw`] writes for them.
    Cover { rows: Range<u16> },
}

impl Encoded {
    /// Rows `rows` of the image, its first `cols` columns, as text and the sequences to write
    /// after it (FEAT-037). The same parts [`render`] paints into a grid, so asking for them
    /// marks a kitty image sent, as painting does.
    pub fn rows(&self, rows: Range<u16>, cols: u16) -> Rows {
        let size = self.size();
        let rows = rows.start.min(size.height)..rows.end.min(size.height);
        let cols = cols.min(size.width);
        let mut text: Vec<String> = rows
            .clone()
            .map(|_| " ".repeat(usize::from(cols)))
            .collect();
        let mut seqs = Vec::new();
        let at = |row: u16| usize::from(row - rows.start);
        self.parts(rows.clone(), cols, |part| match part {
            Part::Placeholders { row, color } => {
                let line = &mut text[at(row)];
                line.clear();
                let id = match color.kind() {
                    Kind::Rgb(r, g, b) => Some((r, g, b)),
                    _ => None,
                };
                sgr(line, id, None);
                let mut cells = String::new();
                kitty::placeholders(row, cols, &mut cells);
                line.push_str(&cells);
                line.push_str("\x1b[0m");
            }
            Part::Halfblocks { row, cells } => {
                let line = &mut text[at(row)];
                line.clear();
                let mut pen = (None, None);
                for cell in cells {
                    let (symbol, fg, bg) = cell.cell();
                    let next = (fg, bg);
                    if next != pen {
                        sgr(line, next.0, next.1);
                        pen = next;
                    }
                    line.push_str(symbol);
                }
                if pen != (None, None) {
                    line.push_str("\x1b[0m");
                }
            }
            Part::Transmit { row, seq, .. } => seqs.push((row, seq)),
            Part::Cover { rows } => {
                let strip = if self.joins() { rows.len() } else { 1 };
                for row in rows.clone().step_by(strip.max(1)) {
                    let mut seq = Vec::new();
                    self.draw(row..rows.end.min(row + strip as u16), cols, &mut seq);
                    seqs.push((row, String::from_utf8(seq).unwrap_or_default()));
                }
            }
        });
        Rows { text, seqs }
    }

    /// The parts of rows `rows` and the first `cols` columns, both inside the image, to `each`.
    fn parts(&self, rows: Range<u16>, cols: u16, mut each: impl FnMut(Part<'_>)) {
        if rows.is_empty() || cols == 0 {
            return;
        }
        match &*self.0 {
            Image::Kitty { transmit, sent, .. } => {
                let [_, r, g, b] = transmit.color.to_be_bytes();
                let color = Color::rgb(r, g, b);
                for row in rows.clone() {
                    each(Part::Placeholders { row, color });
                }
                // the first cell painted carries the transmission, the first time
                if !sent.swap(true, Ordering::Relaxed) {
                    let seq = transmit.seq();
                    each(Part::Transmit {
                        row: rows.start,
                        color,
                        seq,
                    });
                }
            }
            Image::Halfblocks { size, cells } => {
                for row in rows {
                    let line = &cells[usize::from(row) * usize::from(size.width)..];
                    let cells = &line[..usize::from(cols)];
                    each(Part::Halfblocks { row, cells });
                }
            }
            // a row cut on the right would need encoding again: such a row is left as it is, as
            // ratatui-image left it
            Image::Iterm2 { size, .. } if cols < size.width => {}
            Image::Sixel { .. } | Image::Iterm2 { .. } => each(Part::Cover { rows }),
        }
    }

    /// The id of a sixel or iTerm2 image, the color its cells hold in a grid.
    pub(crate) fn cover_id(&self) -> Color {
        match &*self.0 {
            Image::Sixel { id, .. } | Image::Iterm2 { id, .. } => *id,
            Image::Kitty { .. } | Image::Halfblocks { .. } => Color::RESET,
        }
    }

    /// Whether [`Encoded::draw`] takes a run of rows: sixel writes them as one image, iTerm2 as an
    /// image a row, each from its own first cell.
    pub(crate) fn joins(&self) -> bool {
        matches!(&*self.0, Image::Sixel { .. })
    }

    /// Append what draws rows `rows` of a sixel or iTerm2 image, its first `cols` columns, from the
    /// cursor on their first cell: their cells erased, then the image. One row, unless the image
    /// [`joins`](Encoded::joins) them.
    pub(crate) fn draw(&self, rows: Range<u16>, cols: u16, out: &mut Vec<u8>) {
        match &*self.0 {
            Image::Sixel { cell, pixels, .. } => {
                erase(out, cols, rows.len() as u16);
                let px = |n: u16, by: u16| u32::from(n) * u32::from(by);
                let (top, bottom) = (px(rows.start, cell.height), px(rows.end, cell.height));
                pixels.encode(top..bottom, px(cols, cell.width), out);
            }
            Image::Iterm2 { rows: seqs, .. } => {
                out.extend_from_slice(seqs[usize::from(rows.start)].as_bytes());
            }
            Image::Kitty { .. } | Image::Halfblocks { .. } => {}
        }
    }
}

/// The SGR sequence that sets the foreground `fg` and background `bg`, the default for `None`.
fn sgr(out: &mut String, fg: Option<pixels::Rgb>, bg: Option<pixels::Rgb>) {
    use std::fmt::Write as _;
    out.push_str("\x1b[");
    match fg {
        Some((r, g, b)) => _ = write!(out, "38;2;{r};{g};{b}"),
        None => out.push_str("39"),
    }
    match bg {
        Some((r, g, b)) => _ = write!(out, ";48;2;{r};{g};{b}m"),
        None => out.push_str(";49m"),
    }
}

/// Paint `image` with its top-left corner at column `x` and row `y` of `area`. Rows outside
/// `area` are clipped, so `y` may be negative.
pub fn render(image: &Encoded, grid: &mut Grid, area: Rect, x: u16, y: i32) {
    if x >= area.width {
        return;
    }
    let size = image.size();
    // the image's rows and columns inside the area, and its cell (0, 0) on the grid
    let rows = (-y).clamp(0, i32::from(size.height))
        ..(i32::from(area.height) - y).clamp(0, i32::from(size.height));
    let (rows, cols) = (
        rows.start as u16..rows.end as u16,
        size.width.min(area.width - x),
    );
    let at = |row: u16, col: u16| {
        let y = i32::from(area.y) + y + i32::from(row);
        (area.x + x + col, y as u16)
    };
    image.parts(rows, cols, |part| match part {
        Part::Placeholders { row, color } => {
            for col in 0..cols {
                grid.placeholder(at(row, col), (row, col), color);
            }
        }
        Part::Halfblocks { row, cells } => {
            let rgb = |c: Option<pixels::Rgb>| c.map(|(r, g, b)| Color::rgb(r, g, b));
            for (col, cell) in cells.iter().enumerate() {
                let (text, fg, bg) = cell.cell();
                let (x, y) = at(row, col as u16);
                let style = Style {
                    fg: rgb(fg),
                    bg: rgb(bg),
                    ..Style::new()
                };
                grid.set_stringn(x, y, text, 1, style);
            }
        }
        Part::Transmit {
            row,
            color,
            mut seq,
        } => {
            seq.extend(kitty::placeholder(row, 0));
            grid.image_cell(at(row, 0), &seq, color);
        }
        Part::Cover { rows } => {
            let (x, y) = at(rows.start, 0);
            let area = Rect::new(x, y, cols, rows.len() as u16);
            grid.cover(area, rows.start, image);
        }
    });
}

/// Erase `cols` × `rows` cells from the cursor and leave it where it was: what an image's
/// transparent pixels show, and what was drawn where it leaves no pixel. The last row moves
/// nowhere, so that an image on the screen's bottom row doesn't come back a row too far.
fn erase(out: &mut Vec<u8>, cols: u16, rows: u16) {
    for row in 0..rows {
        out.extend_from_slice(format!("\x1b[{cols}X").as_bytes());
        if row + 1 < rows {
            out.extend_from_slice(b"\x1b[B");
        }
    }
    if rows > 1 {
        out.extend_from_slice(format!("\x1b[{}A", rows - 1).as_bytes());
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use std::time::Duration;

    use super::*;
    use crate::grid::Screen;

    /// A `w`×`h` PNG in a fresh temporary directory.
    pub(crate) fn png(name: &str, w: u32, h: u32) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("ada-images-{}-{name}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join(format!("{name}.png"));
        let img =
            image::RgbImage::from_fn(w, h, |x, y| image::Rgb([(x * 7) as u8, (y * 5) as u8, 90]));
        img.save(&path).unwrap();
        path
    }

    /// A cell of the images [`sixels`] and [`iterms`] make, in pixels: no whole number of sixel
    /// bands, so a cut starts its own at each row.
    const CELL: Size = Size::new(2, 7);

    /// A sixel image of `cols` × `rows` cells, each of them its own, the last row cut short.
    pub(crate) fn sixels((cols, rows): (u16, u16), seed: u8) -> Encoded {
        let (w, h) = (cols * CELL.width, rows * CELL.height - 2);
        let image = image::RgbImage::from_fn(w.into(), h.into(), |x, y| {
            let (col, row) = (
                x / u32::from(CELL.width),
                y as u16 / CELL.height * 255 / rows,
            );
            let half = u8::from(y as u16 % CELL.height < 3);
            // in a byte for up to ten columns
            image::Rgb([row as u8, col as u8 * 25 + half * 12, seed.wrapping_mul(70)])
        });
        Encoded(Arc::new(Image::Sixel {
            id: new_cover_id(),
            size: Size::new(cols, rows),
            cell: CELL,
            pixels: Box::new(sixel::Indexed::new(
                &image.into(),
                sixel::MAX_COLORS,
                Dither::None,
            )),
        }))
    }

    /// An iTerm2 image of `cols` × `rows` cells, each row's sequence its name for a picture.
    pub(crate) fn iterms((cols, rows): (u16, u16), seed: u8) -> Encoded {
        let row = |r| format!("\x1b[{cols}X\x1b]1337;{cols};{seed}.{r}\x1b\\").into();
        Encoded(Arc::new(Image::Iterm2 {
            id: new_cover_id(),
            size: Size::new(cols, rows),
            rows: (0..rows).map(row).collect(),
        }))
    }

    /// What an image's sequence draws in each cell, row by row, and its columns: a sixel image of
    /// [`sixels`], decoded, or a row of [`iterms`].
    pub(crate) fn pixels(seq: &str) -> (usize, Vec<String>) {
        if let Some(row) = seq.strip_prefix("\x1b]1337;") {
            let (cols, name) = row
                .strip_suffix("\x1b\\")
                .and_then(|r| r.split_once(';'))
                .expect("a row of `iterms`");
            let cols = cols.parse().unwrap();
            return (cols, (0..cols).map(|c| format!("{name}.{c}")).collect());
        }
        let (w, h, px) = sixel::tests::decode(seq.as_bytes());
        let (cw, ch) = (usize::from(CELL.width), usize::from(CELL.height));
        let cell = |(row, col): (usize, usize)| {
            let ys = row * ch..((row + 1) * ch).min(h);
            let px: Vec<_> = ys
                .flat_map(|y| &px[y * w + col * cw..y * w + (col + 1) * cw])
                .collect();
            format!("{px:?}")
        };
        let cells = (0..h.div_ceil(ch)).flat_map(|row| (0..w / cw).map(move |col| (row, col)));
        (w / cw, cells.map(cell).collect())
    }

    /// An image of `w`×`h` pixels as a file of extension `ext` has it.
    pub(crate) fn bytes_of(ext: &str, w: u32, h: u32) -> Vec<u8> {
        let format = image::ImageFormat::from_extension(ext).unwrap();
        let img =
            image::RgbImage::from_fn(w, h, |x, y| image::Rgb([(x * 7) as u8, (y * 5) as u8, 90]));
        let mut out = Cursor::new(Vec::new());
        img.write_to(&mut out, format).unwrap();
        out.into_inner()
    }

    /// ACT-040: only all of an image is one.
    #[test]
    fn a_whole_image_is_told_from_a_part() {
        for ext in ["png", "jpg", "gif"] {
            let bytes = bytes_of(ext, 40, 30);
            assert_eq!(whole_ext(&bytes), Some(ext));
            for end in 0..bytes.len() {
                // a byte of a GIF's data may be its end mark
                let ends = ext == "gif" && bytes[..end].ends_with(b";");
                assert!(
                    ends || whole_ext(&bytes[..end]).is_none(),
                    "{ext} cut at {end}"
                );
            }
        }
        // the parts of one, but no header
        assert_eq!(whole_ext(b"\x89PNG\r\n\x1a\n\0\0\0\0IEND\xaeB`\x82"), None);
        assert_eq!(whole_ext(b"\xff\xd8\xff\xd9"), None);
        assert_eq!(whole_ext(b"GIF89a;"), None);
        assert_eq!(whole_ext(b"<svg></svg>"), None);
        assert_eq!(whole_ext(b""), None);
    }

    /// Loading spinners, often written in a stylesheet, have `nul`s after the end mark.
    #[test]
    fn a_gifs_end_may_have_nuls_after_it() {
        let bytes = bytes_of("gif", 40, 30);
        assert_eq!(whole_ext(&[&bytes, &[0; 9][..]].concat()), Some("gif"));
        assert_eq!(whole_ext(&[&bytes, &b"\0a"[..]].concat()), None);
        let cut = &bytes[..bytes.len() - 1];
        assert_eq!(whole_ext(cut), None);
        assert_eq!(whole_ext(&[cut, &[0; 9]].concat()), None);
    }

    /// A phone writes on after a JPEG's end mark, and a small JPEG in its metadata has one of its own.
    #[test]
    fn a_jpegs_end_is_its_own() {
        let bytes = bytes_of("jpg", 40, 30);
        assert_eq!(
            whole_ext(&[&bytes, &b"more\xff\xd8"[..]].concat()),
            Some("jpg")
        );
        let small = bytes_of("jpg", 8, 8);
        let len = (small.len() as u16 + 2).to_be_bytes();
        let with = [&bytes[..2], &[0xff, 0xe1], &len, &small, &bytes[2..]].concat();
        assert_eq!(whole_ext(&with), Some("jpg"));
        for end in 0..with.len() {
            assert_eq!(whole_ext(&with[..end]), None, "cut at {end}");
        }
        // marks may have more `ff` before them, and a segment that says it is shorter than its length ends
        assert!(jpeg_ends(b"\xff\xd8\xff\xff\xfe\0\x04ab\xff\xff\xff\xd9"));
        assert!(!jpeg_ends(b"\xff\xd8\xff\xfe\0\0\xff\xfe\0\0"));
    }

    /// An environment of `vars`.
    fn env(vars: &[(&str, &str)]) -> impl Fn(&str) -> Option<String> {
        let vars: Vec<(String, String)> = vars
            .iter()
            .map(|&(k, v)| (k.to_owned(), v.to_owned()))
            .collect();
        move |name| vars.iter().find(|(k, _)| k == name).map(|(_, v)| v.clone())
    }

    #[test]
    fn inside_tmux_half_blocks_without_asking() {
        let auto = ImageMode::Auto;
        let ask = Plan {
            ask: true,
            forced: None,
        };
        assert_eq!(plan(auto, env(&[("TERM", "xterm-kitty")])), Some(ask));
        assert_eq!(plan(auto, env(&[("TMUX", "")])), Some(ask));
        let half = Some(Plan {
            ask: false,
            forced: Some(Proto::Halfblocks),
        });
        assert_eq!(plan(auto, env(&[("TMUX", "/tmp/tmux-1000/d,1,0")])), half);
        assert_eq!(plan(auto, env(&[("TERM", "tmux-256color")])), half);
        assert_eq!(plan(auto, env(&[("TERM_PROGRAM", "tmux")])), half);
        // forced: asked for the cell size, but not inside tmux
        let force = ImageMode::Force(Proto::Sixel);
        assert_eq!(
            plan(force, env(&[])),
            Some(Plan {
                ask: true,
                forced: Some(Proto::Sixel)
            })
        );
        assert_eq!(
            plan(force, env(&[("TMUX", "x")])),
            Some(Plan {
                ask: false,
                forced: Some(Proto::Sixel)
            })
        );
        assert_eq!(plan(ImageMode::Off, env(&[])), None);
    }

    #[test]
    fn deciding_from_the_replies() {
        let ask = Plan {
            ask: true,
            forced: None,
        };
        let cells = Size::new(100, 40);
        let found = |kitty, attributes: &[u16], cell, text_area| probe::Found {
            kitty,
            kitty_shm: None,
            attributes: Some(attributes.to_vec()),
            cell,
            text_area,
            version: None,
        };
        let decide = |found: &probe::Found, vars: &[(&str, &str)], winsize| {
            let g = decide(ask, found, env(vars), cells, winsize);
            (g.proto, (g.cell.width, g.cell.height))
        };
        let kitty = found(Some(true), &[62, 4], Some((9, 18)), None);
        let sixel = found(None, &[65, 4], None, Some((1000, 800)));
        let neither = found(Some(false), &[62], Some((8, 16)), None);
        // kitty over sixel; the cell by 16t, else 14t over the cells, else TIOCGWINSZ
        assert_eq!(decide(&kitty, &[], None), (Proto::Kitty, (9, 18)));
        assert_eq!(decide(&sixel, &[], None), (Proto::Sixel, (10, 20)));
        let ioctl = Some(Size::new(7, 14));
        assert_eq!(
            decide(&found(None, &[4], None, None), &[], ioctl),
            (Proto::Sixel, (7, 14))
        );
        assert_eq!(decide(&neither, &[], None), (Proto::Halfblocks, (8, 16)));
        // no pixel size anywhere: half-blocks at 10×20, whatever was found
        assert_eq!(
            decide(&found(Some(true), &[4], None, None), &[], None),
            (Proto::Halfblocks, (10, 20))
        );
        // iTerm2 from the environment, after what the terminal said
        let wez = [("TERM_PROGRAM", "WezTerm")];
        assert_eq!(decide(&neither, &wez, None), (Proto::Iterm2, (8, 16)));
        assert_eq!(
            decide(&kitty, &[("LC_TERMINAL", "iTerm2")], None).0,
            Proto::Kitty
        );
        // WezTerm and Konsole: kitty and sixel aren't taken from them
        let wez = [("WEZTERM_EXECUTABLE", "/usr/bin/wezterm-gui"), wez[0]];
        assert_eq!(decide(&kitty, &wez, None).0, Proto::Iterm2);
        let konsole = [("KONSOLE_VERSION", "260802")];
        assert_eq!(decide(&kitty, &konsole, None).0, Proto::Halfblocks);
        assert_eq!(decide(&sixel, &konsole, None).0, Proto::Halfblocks);
        // no answer at all, as after the deadline
        assert_eq!(
            decide(&probe::Found::default(), &[], ioctl),
            (Proto::Halfblocks, (7, 14))
        );
        // forced: the protocol as given, the cell as found
        let forced = Plan {
            ask: true,
            forced: Some(Proto::Iterm2),
        };
        let g = super::decide(forced, &kitty, env(&[]), cells, None);
        assert_eq!((g.proto, g.cell), (Proto::Iterm2, Size::new(9, 18)));
        // kitty images in shared memory when the terminal read the shared memory query, and only
        // for kitty's protocol
        let wire =
            |found: &probe::Found, plan| super::decide(plan, found, env(&[]), cells, None).wire;
        let shm = |found: &probe::Found, ok| probe::Found {
            kitty_shm: ok,
            ..found.clone()
        };
        assert_eq!(wire(&kitty, ask), Wire::Stream);
        assert_eq!(wire(&shm(&kitty, Some(true)), ask), Wire::Shm);
        assert_eq!(wire(&shm(&kitty, Some(false)), ask), Wire::Stream);
        assert_eq!(wire(&shm(&kitty, Some(true)), forced), Wire::Stream);
        assert_eq!(wire(&shm(&sixel, Some(true)), ask), Wire::Stream);
        // images move with their rows in the terminals that were tried, by the name they give
        for (version, carry) in [
            (None, Carry::No),
            (Some("XTerm(415)"), Carry::Yes),
            (Some("WezTerm 20260716-abcdef"), Carry::Yes),
            (Some("foot(1.29.0)"), Carry::Inside),
            (Some("xterm.js(5.6.0)"), Carry::No),
            (Some("mintty 3.8.0"), Carry::No),
        ] {
            let found = probe::Found {
                version: version.map(str::to_owned),
                ..sixel.clone()
            };
            let g = super::decide(ask, &found, env(&[]), cells, None);
            assert_eq!(g.carry, carry, "{version:?}");
        }
    }

    /// In shared memory, a kitty image's transmission names an object holding its pixels, a new
    /// one each time it's sent, since the terminal unlinks the one it reads.
    #[cfg(target_os = "linux")]
    #[test]
    fn kitty_images_in_shared_memory() {
        let path = png("kitty-shm", 60, 40);
        let encoder = Encoder::new(Proto::Kitty, Size::new(10, 20)).wire(Wire::Shm);
        let key = ImageKey {
            path: path.clone(),
            mtime: None,
            size: Size::new(3, 1),
        };
        let image = encode(&encoder, &key).unwrap();
        let transmit = image.transmit().expect("kitty");
        let (first, again) = (transmit.seq(), transmit.seq());
        for seq in [&first, &again] {
            let (params, name) = seq
                .strip_prefix("\x1b_G")
                .and_then(|s| s.strip_suffix("\x1b\\"))
                .and_then(|s| s.split_once(';'))
                .unwrap();
            for p in [
                "a=T", "U=1", "q=2", "c=3", "r=1", "f=24", "s=30", "v=20", "t=s",
            ] {
                assert!(params.split(',').any(|kv| kv == p), "{p} in {params}");
            }
            let name = String::from_utf8(base64_decode(name)).unwrap();
            let file = format!("/dev/shm{name}");
            assert_eq!(fs::read(&file).unwrap().len(), 30 * 20 * 3);
            fs::remove_file(file).unwrap();
        }
        assert_ne!(first, again);
        fs::remove_dir_all(path.parent().unwrap()).unwrap();
    }

    // only `kitty_images_in_shared_memory`'s (Linux alone): elsewhere it's dead code, an error under `-D warnings`
    #[cfg(target_os = "linux")]
    fn base64_decode(s: &str) -> Vec<u8> {
        const ABC: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
        let bits: Vec<u32> = s
            .bytes()
            .filter(|&b| b != b'=')
            .map(|b| ABC.iter().position(|&c| c == b).unwrap() as u32)
            .collect();
        bits.chunks(4)
            .flat_map(|q| {
                let n = q
                    .iter()
                    .enumerate()
                    .fold(0, |n, (i, &v)| n | v << (18 - 6 * i));
                (0..q.len() - 1).map(move |i| (n >> (16 - 8 * i)) as u8)
            })
            .collect()
    }

    #[test]
    fn printed_images_take_their_protocol_from_the_environment() {
        let print = |mode, vars: &[(&str, &str)]| print_proto(mode, env(vars));
        let auto = ImageMode::Auto;
        assert_eq!(print(auto, &[("KITTY_WINDOW_ID", "3")]), Some(Proto::Kitty));
        assert_eq!(print(auto, &[("TERM", "xterm-kitty")]), Some(Proto::Kitty));
        assert_eq!(
            print(auto, &[("TERM", "xterm-ghostty")]),
            Some(Proto::Kitty)
        );
        assert_eq!(
            print(auto, &[("TERM", "xterm-256color")]),
            Some(Proto::Halfblocks)
        );
        let tmux = [
            ("KITTY_WINDOW_ID", "3"),
            ("TMUX", "/tmp/tmux-1000/default,1,0"),
        ];
        assert_eq!(print(auto, &tmux), Some(Proto::Halfblocks));
        assert_eq!(
            print(auto, &[("TMUX", ""), ("TERM", "xterm-kitty")]),
            Some(Proto::Kitty)
        );
        // forced, but print has only these two
        let force = ImageMode::Force;
        assert_eq!(print(force(Proto::Kitty), &tmux), Some(Proto::Kitty));
        assert_eq!(print(force(Proto::Sixel), &[]), Some(Proto::Halfblocks));
        assert_eq!(print(ImageMode::Off, &[("TERM", "xterm-kitty")]), None);
    }

    #[test]
    fn protocol_names_round_trip() {
        for p in Proto::ALL {
            assert_eq!(Proto::parse(p.name()), Some(p));
        }
        assert_eq!(Proto::parse("chafa"), None);
    }

    #[test]
    fn fitting() {
        let cell = Size::new(10, 20);
        let roomy = Size::new(200, 100);
        // natural size, rounded up to whole cells
        assert_eq!(fit((400, 300), cell, roomy), Size::new(40, 15));
        assert_eq!(fit((401, 301), cell, roomy), Size::new(41, 16));
        // too wide: scaled to the width, keeping the aspect ratio
        assert_eq!(
            fit((4000, 1000), cell, Size::new(100, 100)),
            Size::new(100, 13)
        );
        // too tall: scaled to the height
        assert_eq!(fit((300, 4000), cell, Size::new(100, 20)), Size::new(3, 20));
        // never less than a cell
        assert_eq!(fit((1, 1), cell, roomy), Size::new(1, 1));
        assert_eq!(fit((5000, 5000), cell, Size::new(0, 0)), Size::new(1, 1));
    }

    /// RLD-013: a write within the last one's millisecond shows, and so does one at the same time
    /// that changes the size; a file as it was doesn't.
    #[test]
    fn an_mtime_tells_writes_apart() {
        let path = std::env::temp_dir().join(format!("ada-mtime-{}", std::process::id()));
        let of = |text: &str, micros: u64| {
            fs::write(&path, text).unwrap();
            let time = UNIX_EPOCH + Duration::from_micros(1_760_535_362_123_000 + micros);
            let file = fs::File::options().write(true).open(&path).unwrap();
            file.set_modified(time).unwrap();
            mtime_of(&path).unwrap()
        };
        let first = of("a", 100);
        assert_eq!(of("b", 100), first);
        assert_ne!(of("b", 200), first);
        assert_ne!(of("ab", 100), first);
        assert!(i64::try_from(first).is_ok(), "a recording holds it");
        fs::remove_file(&path).unwrap();
        assert_eq!(mtime_of(&path), None);
    }

    #[test]
    fn probe_decode_and_paint() {
        let path = png("probe", 40, 60);
        assert_eq!(
            probe(&path),
            Probe::Image {
                w: 40,
                h: 60,
                mtime: mtime_of(&path)
            }
        );
        let Probe::Failed(why) = probe(&path.with_extension("gone")) else {
            panic!("probed a missing file");
        };
        assert!(!why.is_empty());
        let text = path.with_extension("txt");
        fs::write(&text, "not an image").unwrap();
        assert!(matches!(probe(&text), Probe::Failed(_)));
        // a piped image's header, read from its bytes: whole, cut short, or only a signature
        let bytes = fs::read(&path).unwrap();
        assert_eq!(header_of(&bytes), Ok((40, 60)));
        assert!(header_of(&bytes[..20]).is_err());
        assert!(header_of(b"\x89PNG\r\n\x1a\n").is_err());
        assert!(header_of(b"\xff\xd8\xff\xe0").is_err());

        let encoder = Encoder::halfblocks();
        let key = ImageKey {
            path: path.clone(),
            mtime: None,
            size: fit((40, 60), Size::new(10, 20), Size::new(80, 10)),
        };
        let Msg::ImageReady {
            image: Computed(Some(Ok(image))),
            ..
        } = (Job { key, urgent: true }).run(&encoder)
        else {
            panic!("no image");
        };
        assert_eq!(image.size(), Size::new(4, 3));

        // clipped at the top: only the bottom row lands in the area
        let area = Rect::new(0, 0, 10, 4);
        let mut grid = Grid::empty(area);
        render(&image, &mut grid, area, 2, -2);
        let painted = |y| (0..10).filter(|&x| grid.symbol((x, y)) != " ").count();
        assert_eq!((painted(0), painted(1)), (4, 0));
        fs::remove_dir_all(path.parent().unwrap()).unwrap();
    }

    /// The next frame `paint` draws, as written to the terminal.
    fn frame(screen: &mut Screen<Shared>, out: &Shared, paint: impl FnOnce(&mut Grid)) -> String {
        screen.draw(paint).unwrap();
        String::from_utf8(std::mem::take(&mut *out.0.borrow_mut())).unwrap()
    }

    #[derive(Clone, Default)]
    struct Shared(std::rc::Rc<std::cell::RefCell<Vec<u8>>>);

    impl std::io::Write for Shared {
        fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
            self.0.borrow_mut().extend_from_slice(buf);
            Ok(buf.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    fn placeholder(row: u16, col: u16) -> String {
        kitty::placeholder(row, col).iter().collect()
    }

    /// A kitty image is sent once, by the first frame that paints it, as print sends it: a PNG
    /// that fits goes as the file. Its cells are placeholders in the color that names it, numbered
    /// where kitty can't tell their row and column from the cell to the left, and clipped with
    /// their rows.
    #[test]
    fn kitty_images_are_sent_once_and_drawn_by_placeholders() {
        let path = png("kitty", 30, 40);
        let encoder = Encoder::new(Proto::Kitty, Size::new(10, 20));
        let key = ImageKey {
            path: path.clone(),
            mtime: None,
            size: Size::new(3, 2),
        };
        let image = encode(&encoder, &key).unwrap();
        let transmit = image.transmit().expect("kitty");
        let seq = transmit.seq();
        let params = seq
            .strip_prefix("\x1b_G")
            .unwrap()
            .split(';')
            .next()
            .unwrap();
        for p in ["a=T", "U=1", "q=2", "c=3", "r=2", "f=100"] {
            assert!(params.split(',').any(|kv| kv == p), "{p} in {params}");
        }
        assert!(params.contains(&format!("i={}", transmit.color)));
        let [_, r, g, b] = transmit.color.to_be_bytes();
        let color = format!("\x1b[38;2;{r};{g};{b}m");

        let (p, (r0, r1)) = ('\u{10EEEE}', (placeholder(0, 0), placeholder(1, 0)));
        let area = Rect::new(0, 0, 6, 2);
        let out = Shared::default();
        let mut screen = Screen::new(out.clone(), Size::new(6, 2));
        // the first frame: row 1 clipped off the bottom; the transmission in the first cell, which
        // moves the cursor its own way, then the next placed explicitly and numbered
        let first = frame(&mut screen, &out, |g| render(&image, g, area, 1, 1));
        assert_eq!(
            first.matches("\x1b_G").count(),
            seq.matches("\x1b_G").count()
        );
        let cells = format!("{seq}{r0}\x1b[2;3H{}{p}", placeholder(0, 1));
        assert!(
            first.contains(&format!("\x1b[2;2H{color}{cells}\x1b[0m")),
            "{first:?}"
        );
        // scrolled up a row: row 0 clipped off the top, row 1 moves up, and nothing is sent again
        let next = frame(&mut screen, &out, |g| render(&image, g, area, 1, -1));
        assert!(!next.contains("\x1b_G"), "{next:?}");
        assert!(
            next.contains(&format!("\x1b[1;2H{color}{r1}{p}{p}")),
            "{next:?}"
        );
        assert_eq!(cells_of(&next), 3);
        assert!(image.clone().transmit().is_some());
        let mut cache = ImageCache::default();
        cache.insert(key, Ok(image));
        assert_eq!(cache.transmits().count(), 1);
        fs::remove_dir_all(path.parent().unwrap()).unwrap();
    }

    /// A `px` PNG encoded for `proto` at `size` cells of 10×20.
    fn encoded(proto: Proto, name: &str, px: (u32, u32), size: Size) -> (PathBuf, Encoded) {
        let path = png(name, px.0, px.1);
        let key = ImageKey {
            path: path.clone(),
            mtime: None,
            size,
        };
        let encoder = Encoder::new(proto, Size::new(10, 20));
        (path, encode(&encoder, &key).unwrap())
    }

    /// A sixel image is the rows on screen, written from their first cell over the cells it
    /// erases first; in a terminal that may not move them, a scroll writes the rows it shows then,
    /// and a frame that shows the same rows writes nothing.
    #[test]
    fn sixel_images_are_the_rows_on_screen() {
        let (path, image) = encoded(Proto::Sixel, "sixel", (30, 40), Size::new(3, 2));
        assert_eq!(image.size(), Size::new(3, 2));
        let area = Rect::new(0, 0, 6, 3);
        let out = Shared::default();
        let mut screen = Screen::new(out.clone(), Size::new(6, 3));
        let first = frame(&mut screen, &out, |g| render(&image, g, area, 1, 1));
        let both = "\x1b[3X\x1b[B\x1b[3X\x1b[1A\x1bP9;1;0q\"1;1;30;40#";
        assert!(first.contains("\x1b[2;2H"), "{first:?}");
        assert!(first.contains(both), "{first:?}");
        assert_eq!(first.matches("\x1bP").count(), 1);
        let again = frame(&mut screen, &out, |g| render(&image, g, area, 1, 1));
        assert!(!again.contains("\x1bP"), "the same rows again: {again:?}");
        // scrolled up a row: the bottom row alone, 20 pixels high, at the top
        let next = frame(&mut screen, &out, |g| render(&image, g, area, 1, -1));
        assert!(next.contains("\x1b[1;2H"), "{next:?}");
        assert!(next.contains("\x1b[3X\x1bP9;1;0q\"1;1;30;20#"), "{next:?}");
        // the image's old cells on the second row are text again
        assert!(next.contains("\x1b[2;"), "{next:?}");
        // cut on the right: 20 pixels of its 30
        let cut = frame(&mut screen, &out, |g| render(&image, g, area, 4, 0));
        assert!(cut.contains("\x1bP9;1;0q\"1;1;20;40#"), "{cut:?}");
        fs::remove_dir_all(path.parent().unwrap()).unwrap();
    }

    /// An iTerm2 image is a PNG a row, each written from its row's first cell; a row cut on the
    /// right isn't drawn.
    #[test]
    fn iterm2_images_are_a_png_a_row() {
        let (path, image) = encoded(Proto::Iterm2, "iterm", (30, 40), Size::new(3, 2));
        let area = Rect::new(0, 0, 6, 3);
        let out = Shared::default();
        let mut screen = Screen::new(out.clone(), Size::new(6, 3));
        let osc = "\x1b[3X\x1b]1337;File=inline=1;";
        let first = frame(&mut screen, &out, |g| render(&image, g, area, 1, 1));
        assert_eq!(first.matches(osc).count(), 2, "{first:?}");
        let next = frame(&mut screen, &out, |g| render(&image, g, area, 1, -1));
        assert_eq!(next.matches(osc).count(), 1, "{next:?}");
        assert!(next.contains(&format!("\x1b[1;2H{osc}")), "{next:?}");
        let cut = frame(&mut screen, &out, |g| render(&image, g, area, 4, 0));
        assert!(!cut.contains("1337"), "{cut:?}");
        fs::remove_dir_all(path.parent().unwrap()).unwrap();
    }

    fn cells_of(frame: &str) -> usize {
        frame.matches('\u{10EEEE}').count()
    }

    /// An image's rows as text (FEAT-037), from the same parts the grid is painted from: kitty's
    /// placeholders in its color, sent the first time; half-blocks; blanks under a sixel image,
    /// written once for the rows shown; blanks under iTerm2's rows, a PNG each, none for a row cut.
    #[test]
    fn an_images_rows_as_text() {
        let size = Size::new(3, 2);
        let blanks = || vec!["   ".to_owned(); 2];

        let (path, image) = encoded(Proto::Kitty, "rows-kitty", (30, 40), size);
        let transmit = image.transmit().unwrap();
        let [_, r, g, b] = transmit.color.to_be_bytes();
        let row = |y: u16| {
            let mut cells = String::new();
            kitty::placeholders(y, 3, &mut cells);
            format!("\x1b[38;2;{r};{g};{b};49m{cells}\x1b[0m")
        };
        let first = image.rows(0..2, 3);
        assert_eq!(first.text, [row(0), row(1)]);
        assert_eq!(first.seqs.len(), 1);
        assert_eq!(first.seqs[0].0, 0);
        assert!(first.seqs[0].1.starts_with("\x1b_Ga=T"), "{:?}", first.seqs);
        // sent once: the next rows are text alone; rows past the image are left out
        let next = image.rows(1..5, 2);
        assert!(next.seqs.is_empty());
        assert_eq!(next.text.len(), 1);
        assert_eq!(next.text[0].matches('\u{10EEEE}').count(), 2);
        // painted into a grid after, it isn't sent again either
        let area = Rect::new(0, 0, 3, 2);
        let mut grid = Grid::empty(area);
        render(&image, &mut grid, area, 0, 0);
        assert!(!grid.symbol((0, 0)).contains("\x1b_G"));
        fs::remove_dir_all(path.parent().unwrap()).unwrap();

        let (path, image) = encoded(Proto::Halfblocks, "rows-half", (30, 40), size);
        let rows = image.rows(0..2, 3);
        assert!(rows.seqs.is_empty());
        let mut grid = Grid::empty(area);
        render(&image, &mut grid, area, 0, 0);
        for (y, text) in rows.text.iter().enumerate() {
            assert!(
                text.starts_with("\x1b[38;2;") && text.ends_with("\x1b[0m"),
                "{text:?}"
            );
            let symbols: String = (0..3).map(|x| grid.symbol((x, y as u16))).collect();
            assert_eq!(strip(text), symbols);
        }
        fs::remove_dir_all(path.parent().unwrap()).unwrap();

        let (path, image) = encoded(Proto::Sixel, "rows-sixel", (30, 40), size);
        let rows = image.rows(0..2, 3);
        assert_eq!(rows.text, blanks());
        let both = "\x1b[3X\x1b[B\x1b[3X\x1b[1A\x1bP9;1;0q\"1;1;30;40#";
        assert_eq!(rows.seqs.len(), 1);
        assert!(rows.seqs[0].1.starts_with(both), "{:?}", rows.seqs);
        // the bottom row alone, cut to two columns: from its own first cell, 20 by 20 pixels
        let cut = image.rows(1..2, 2);
        assert_eq!(cut.text, ["  "]);
        assert_eq!(cut.seqs[0].0, 1);
        assert!(
            cut.seqs[0].1.starts_with("\x1b[2X\x1bP9;1;0q\"1;1;20;20#"),
            "{cut:?}"
        );
        fs::remove_dir_all(path.parent().unwrap()).unwrap();

        let (path, image) = encoded(Proto::Iterm2, "rows-iterm", (30, 40), size);
        let rows = image.rows(0..2, 3);
        assert_eq!(rows.text, blanks());
        let at: Vec<u16> = rows.seqs.iter().map(|s| s.0).collect();
        assert_eq!(at, [0, 1]);
        assert!(
            rows.seqs
                .iter()
                .all(|s| s.1.contains("1337;File=inline=1;"))
        );
        let cut = image.rows(0..2, 2);
        assert_eq!((cut.text, cut.seqs), (vec!["  ".to_owned(); 2], vec![]));
        fs::remove_dir_all(path.parent().unwrap()).unwrap();
    }

    /// `text` without its SGR sequences.
    fn strip(text: &str) -> String {
        let mut out = String::new();
        let mut rest = text;
        while let Some(at) = rest.find("\x1b[") {
            out.push_str(&rest[..at]);
            let end = rest[at..].find('m').map_or(rest.len(), |m| at + m + 1);
            rest = &rest[end..];
        }
        out.push_str(rest);
        out
    }

    #[test]
    fn the_cache_drops_the_least_recently_requested() {
        let key = |n: u16| ImageKey {
            path: "a.png".into(),
            mtime: None,
            size: Size::new(n, 1),
        };
        let mut cache = ImageCache::default();
        assert!(cache.request(&key(0)));
        assert!(!cache.request(&key(0)));
        cache.insert(key(0), Err("bad".into()));
        assert_eq!(cache.get(&key(0)), Some(&Entry::Failed("bad".into())));
        for n in 1..CACHE_CAP as u16 {
            cache.request(&key(n));
        }
        // asked for again, so 1 is now the least recent
        assert!(!cache.request(&key(0)));
        cache.request(&key(CACHE_CAP as u16));
        assert_eq!(cache.get(&key(1)), None);
        assert_eq!(cache.get(&key(0)), Some(&Entry::Failed("bad".into())));
        assert_eq!(cache.get(&key(2)), Some(&Entry::Pending));
    }
}
