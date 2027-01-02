//! The picker (ACT-002): `a` labels the JSON, what is almost JSON (ACT-036) and the encoded data (ACT-007) on
//! screen, XML (ACT-037) and text written with escapes too (ACT-033, ACT-035), and in a repository the commits'
//! hashes (ACT-005); a label opens the menu of what can be done with it, and a click off the links opens the menu
//! for what is under it. With text selected, `a` opens the menu for what is in the selection. Minified JavaScript
//! and CSS (ACT-038), a file or a fence of it, has one label for all of it, and so has XML on a few long lines; XML
//! in HTML has none.
//!
//! All are looked for in the search units on screen (ADR-12), not in the rows, so a value that wraps
//! over many of them or runs out of sight sideways is found whole; a block of PEM, a unit a line, in
//! the document's text; and code by its block. What is picked is a span of that text as it is held ([`Source::Derived`],
//! ADR-53): one that shows otherwise than it is written there (a table cell's `\|`, a paragraph's
//! value broken over two lines, unless it's PEM) isn't offered.

use std::borrow::Cow;
use std::iter::from_fn;
use std::ops::Range;
use std::sync::Arc;

use ada_parse::Lang;

use super::{Cmd, Document, State};
use crate::code;
use crate::doc::{BlockKind, CodeBlock, CodeId, LineRange, UnitId};
use crate::encoded::{self, Form, Holds, Room};
use crate::filetype::FileType;
use crate::git;
use crate::highlight::{Syntax, find_syntax};
use crate::json::{self, Found};
use crate::layout::RowKind;
use crate::object;
use crate::order;
use crate::select::{self, Selection, cut_copy};
use crate::source::{Action, Derived, MAX_STEPS, Source, Span};
use crate::stdin::Strip;
use crate::xml;

/// The most text a key press looks for targets in: a longer line is left out.
const MAX_READ: usize = 8 << 20;

/// How far off the screen a block of PEM is looked for, either way.
const MAX_PEM: usize = 1 << 20;

/// The letters of the labels: the home row, then the others for a screen of more than 81.
const LETTERS: &[u8; 26] = b"asdfghjklqwertyuiopzxcvbnm";
const HOME: usize = 9;

/// The targets on screen labeled, or once one is picked, that with its menu.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Picker {
    pub targets: Vec<Target>,
    /// The letters typed of a label.
    pub typed: String,
    pub menu: Option<Menu>,
}

/// JSON or almost, XML, a commit's hash or encoded data on screen that can be picked.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Target {
    pub label: String,
    /// Where it shows: rows of the layout, and columns counted from where rows start.
    pub cells: Vec<(u32, Range<u16>)>,
    /// Its document, and its place in the text of it.
    from: Source,
    span: Span,
    /// The search unit it's in and its bytes there; none for a block of PEM over several, for code and for dense
    /// XML, nor for what was found in a selection.
    unit: Option<(UnitId, Range<u32>)>,
    is: Is,
}

/// What a target may be: a whole hash is bytes in hex too. The likelier first.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Is {
    what: What,
    or: Option<What>,
}

impl Is {
    /// It in a text that has `by` bytes more before it.
    fn after(mut self, by: usize) -> Is {
        for what in std::iter::once(&mut self.what).chain(&mut self.or) {
            let range = match what {
                What::Json(found) => &mut found.range,
                What::Xml(found) => &mut found.range,
                What::Object(range) | What::Commit { range, .. } | What::Code { range, .. } => {
                    range
                }
                What::Encoded(found) => &mut found.range,
            };
            *range = range.start + by..range.end + by;
        }
        self
    }
}

impl From<What> for Is {
    fn from(what: What) -> Is {
        Is { what, or: None }
    }
}

/// What a target is, and where in its unit's text.
#[derive(Clone, Debug, PartialEq, Eq)]
enum What {
    Json(Found),
    /// Almost JSON.
    Object(Range<usize>),
    Xml(xml::Found),
    Commit {
        range: Range<usize>,
        hash: String,
    },
    Encoded(encoded::Found),
    /// Minified code: JavaScript, or CSS. Where in its block's text.
    Code {
        lang: Lang,
        range: Range<usize>,
    },
}

impl What {
    fn range(&self) -> &Range<usize> {
        match self {
            What::Json(found) => &found.range,
            What::Xml(found) => &found.range,
            What::Object(range) | What::Commit { range, .. } | What::Code { range, .. } => range,
            What::Encoded(found) => &found.range,
        }
    }

    /// `JSON · 12 KB`, `object · 80 B`, `commit 9d552f3`, `base64 · CBOR, 340 B`, `base64 of gzip · JSON, 2 KB`.
    fn title(&self) -> String {
        match self {
            What::Json(found) => {
                let what = match found.escaped {
                    true => "JSON in a string",
                    false => "JSON",
                };
                format!("{what} · {}", size(found.range.len()))
            }
            What::Object(range) => format!("object · {}", size(range.len())),
            What::Xml(found) => {
                let what = match found.escaped {
                    true => "XML in a string",
                    false => "XML",
                };
                format!("{what} · {}", size(found.range.len()))
            }
            What::Code { range, .. } => format!("{} · {}", self.name(), size(range.len())),
            What::Commit { hash, .. } => format!("commit {}", git::short(hash)),
            What::Encoded(found) if found.form == Form::String => {
                format!("text in a string · {}", size(found.len))
            }
            What::Encoded(found) => {
                let holds = match found.form {
                    Form::Jwt => "",
                    _ => found.holds.name(),
                };
                let comma = if holds.is_empty() { "" } else { ", " };
                let form = match found.form {
                    Form::Base64 if found.twice => "base64 of base64",
                    Form::Percent => "percent-encoded",
                    form => form.name(),
                };
                let (of, packed) = match found.packed {
                    Some(packed) => (" of ", packed.name()),
                    None => ("", ""),
                };
                format!("{form}{of}{packed} · {holds}{comma}{}", size(found.len))
            }
        }
    }

    /// What can be done with it, the view first: an image's needs a terminal that shows them.
    fn acts(&self) -> &'static [Act] {
        match self {
            // minified as written already
            What::Json(found) if found.compact && !found.escaped => {
                &[Act::View, Act::Copy, Act::CopyPretty]
            }
            What::Json(_) => &[Act::View, Act::Copy, Act::CopyPretty, Act::CopyMinified],
            What::Object(_) => &[Act::ViewObject, Act::Copy, Act::CopyPretty],
            What::Xml(_) => &[Act::ViewXml, Act::Copy, Act::CopyPretty],
            What::Code {
                lang: Lang::Css, ..
            } => &[Act::ViewStyle, Act::Copy, Act::CopyPretty],
            What::Code { .. } => &[Act::ViewScript, Act::Copy, Act::CopyPretty],
            What::Commit { .. } => &[Act::Show, Act::CopyHash],
            What::Encoded(found) => match (found.form, found.holds) {
                (Form::Jwt, _) => &[Act::ViewToken, Act::CopyToken, Act::Copy],
                // text is what was written, whose bytes say no more
                (Form::String | Form::Percent, Holds::Json | Holds::Xml) => {
                    &[Act::ViewText, Act::CopyText, Act::CopyPretty, Act::Copy]
                }
                (Form::String | Form::Percent, _) | (_, Holds::Query) => {
                    &[Act::ViewText, Act::CopyText, Act::Copy]
                }
                (_, Holds::Asn1) => &[Act::ViewAsn1, Act::Copy],
                (_, Holds::Cbor) => &[Act::ViewCbor, Act::Copy],
                (_, Holds::Image(_)) => &[Act::ViewImage, Act::ViewBytes, Act::Copy],
                (_, Holds::Pem) => &[Act::ViewAsn1, Act::ViewText, Act::CopyText, Act::Copy],
                (_, Holds::Json | Holds::Xml) => &[
                    Act::ViewText,
                    Act::CopyText,
                    Act::CopyPretty,
                    Act::ViewBytes,
                    Act::Copy,
                ],
                (_, Holds::Text) => &[Act::ViewText, Act::CopyText, Act::ViewBytes, Act::Copy],
                (_, Holds::Bytes) => &[Act::ViewBytes, Act::Copy],
            },
        }
    }

    /// What makes a document of it.
    fn action(&self) -> Action {
        let made = self.acts().iter().find_map(|act| act.action());
        made.unwrap_or(Action::Json)
    }

    /// What the bytes that it writes are called.
    fn holds(&self) -> &'static str {
        match self {
            What::Json(_)
            | What::Object(_)
            | What::Xml(_)
            | What::Commit { .. }
            | What::Code { .. } => "",
            What::Encoded(found) => found.holds.name(),
        }
    }

    /// What a copy of it as written is called.
    fn name(&self) -> &'static str {
        match self {
            What::Json(_) => "JSON",
            What::Object(_) => "object",
            What::Xml(_) => "XML",
            What::Code {
                lang: Lang::Css, ..
            } => "CSS",
            What::Code { .. } => "JavaScript",
            What::Commit { .. } => "hash",
            What::Encoded(found) => found.form.name(),
        }
    }
}

/// `hashes` and `encoded`, each in order, in one: a whole hash is both, and is bytes first only when
/// they hold something. One that is a part of encoded data is no hash.
fn either(hashes: impl Iterator<Item = What>, encoded: Vec<encoded::Found>) -> Vec<Is> {
    let mut hashes = hashes.peekable();
    let mut found = Vec::new();
    for bytes in encoded {
        let (start, end) = (bytes.range.start, bytes.range.end);
        found.extend(from_fn(|| hashes.next_if(|h| h.range().end <= start)).map(Is::from));
        let told = bytes.is_told();
        let same = hashes.next_if(|h| *h.range() == bytes.range);
        let bytes = What::Encoded(bytes);
        found.push(match same {
            Some(hash) if told => Is {
                what: bytes,
                or: Some(hash),
            },
            Some(hash) => Is {
                what: hash,
                or: Some(bytes),
            },
            None => bytes.into(),
        });
        while hashes.next_if(|h| h.range().start < end).is_some() {}
    }
    found.extend(hashes.map(Is::from));
    found
}

/// The words of `text` that may be commits' hashes. A word of digits alone, or of letters alone, is
/// a number or a word unless it's a whole hash or follows `commit `, and one that a `-` or a `#`
/// joins to another is a part of an id or a color, and Java's `Bowl@1b6d3586[` has an object's. But
/// `v1.2-3-g9d552f3` is `git describe`'s, and ends with a hash.
fn hashes(text: &str) -> impl Iterator<Item = What> + '_ {
    let b = text.as_bytes();
    encoded::words(text).filter_map(move |mut range| {
        let described = b[range.start] == b'g' && is_after_count(&b[..range.start]);
        range.start += usize::from(described);
        let hash = text.get(range.clone()).filter(|w| git::is_hash(w))?;
        let (before, after) = (&b[..range.start], &b[range.end..]);
        let joined = match (before, after) {
            ([.., b'#'], _) => true,
            ([.., c, b'-'], _) if encoded::is_word(*c) => true,
            (_, [b'-', c, ..]) if encoded::is_word(*c) => true,
            ([.., c, b'@'], [b'[' | b'{', ..]) if encoded::is_word(*c) => true,
            _ => false,
        };
        let digits = hash.bytes().filter(u8::is_ascii_digit).count();
        let mixed = (1..hash.len()).contains(&digits);
        let named = hash.len() == 40 || before.ends_with(b"commit ");
        (described || !joined && (mixed || named)).then(|| What::Commit {
            hash: hash.to_owned(),
            range,
        })
    })
}

/// Whether `before` ends with the commits since a tag, as `git describe` counts them: `v1.2-3-`.
fn is_after_count(before: &[u8]) -> bool {
    let Some(count) = before.strip_suffix(b"-") else {
        return false;
    };
    // no history has more, and a long number is read once
    let digits = count.iter().rev().take(10);
    let digits = digits.take_while(|c| c.is_ascii_digit()).count();
    digits > 0 && matches!(count[..count.len() - digits], [.., c, b'-'] if c != b'-')
}

/// What can be done with what was picked.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Menu {
    /// By target, the innermost first.
    pub choices: Vec<Choice>,
    pub selected: usize,
    /// The screen's cell it opened for.
    pub at: (u16, u16),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Choice {
    /// An index into [`Picker::targets`].
    pub target: usize,
    act: Act,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Act {
    View,
    ViewObject,
    ViewXml,
    ViewScript,
    ViewStyle,
    Copy,
    CopyPretty,
    CopyMinified,
    Show,
    CopyHash,
    ViewAsn1,
    ViewCbor,
    ViewImage,
    ViewBytes,
    ViewText,
    CopyText,
    ViewToken,
    CopyToken,
}

impl Act {
    /// What makes the document it shows; none for a copy, nor for an image, which has a view of its own.
    fn action(self) -> Option<Action> {
        match self {
            Act::View => Some(Action::Json),
            Act::ViewObject => Some(Action::Object),
            Act::ViewXml => Some(Action::Xml),
            Act::ViewScript => Some(Action::Script),
            Act::ViewStyle => Some(Action::Style),
            Act::Show => Some(Action::Show),
            Act::ViewAsn1 | Act::ViewCbor | Act::ViewBytes => Some(Action::Bytes),
            Act::ViewText => Some(Action::Text),
            Act::ViewToken => Some(Action::Token),
            Act::ViewImage
            | Act::Copy
            | Act::CopyPretty
            | Act::CopyMinified
            | Act::CopyHash
            | Act::CopyText
            | Act::CopyToken => None,
        }
    }
}

impl Choice {
    pub fn label(self) -> &'static str {
        match self.act {
            Act::View | Act::ViewObject | Act::ViewXml | Act::ViewScript | Act::ViewStyle => {
                "view pretty-printed"
            }
            Act::Copy => "copy as written",
            Act::CopyPretty => "copy pretty-printed",
            Act::CopyMinified => "copy minified",
            Act::Show => "show the commit",
            Act::CopyHash => "copy the hash",
            Act::ViewAsn1 => "view as ASN.1",
            Act::ViewCbor => "view as CBOR",
            Act::ViewImage => "view the image",
            Act::ViewBytes => "view the bytes",
            Act::ViewText => "view decoded",
            Act::CopyText => "copy decoded",
            Act::ViewToken => "view its header and payload",
            Act::CopyToken => "copy its header and payload",
        }
    }
}

/// What the picker has open: what the keys are for.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Picking {
    #[default]
    Closed,
    Labels,
    Menu,
}

impl Target {
    /// What it is, or may be: `commit 9d552f3 · hex · 20 B`.
    pub fn title(&self) -> String {
        let title = self.is.what.title();
        match &self.is.or {
            Some(or) => format!("{title} · {}", or.title()),
            None => title,
        }
    }

    /// What can be done with it, the likeliest first. One that may be two things is copied as
    /// written once.
    fn acts(&self) -> impl Iterator<Item = Act> + '_ {
        let or = self.is.or.iter().flat_map(What::acts);
        let or = or.filter(|act| !matches!(act, Act::Copy | Act::CopyHash));
        self.is.what.acts().iter().chain(or).copied()
    }

    /// The document `action` makes of it.
    fn made(&self, action: Action) -> Derived {
        Derived {
            from: self.from.clone(),
            span: self.span.clone(),
            action,
        }
    }

    /// Whether it shows on column `col` of row `row`.
    fn is_at(&self, row: u32, col: u16) -> bool {
        self.cells
            .iter()
            .any(|(r, c)| *r == row && c.contains(&col))
    }
}

/// A length as the status line says it. The tenths of a MB are counted in integers: a float's `Display`, which
/// nothing else in ada needs, is 16 KB of the binary.
pub(super) fn size(bytes: usize) -> String {
    match bytes {
        0..1024 => format!("{bytes} B"),
        1024..0x10_0000 => format!("{} KB", bytes.div_ceil(1024)),
        _ => {
            let (whole, rest) = (bytes >> 20, bytes & 0xf_ffff);
            let tenths = (rest * 10 + (1 << 19)) >> 20;
            format!("{}.{} MB", whole + tenths / 10, tenths % 10)
        }
    }
}

/// `n` labels, none the start of another: a letter each, or two.
fn labels(n: usize) -> impl Iterator<Item = String> {
    let letters = match n {
        0..=81 => &LETTERS[..HOME],
        _ => &LETTERS[..],
    };
    let one = letters.iter().map(|&a| char::from(a).to_string());
    let two = (letters.iter()).flat_map(move |&a| {
        (letters.iter()).map(move |&b| String::from_iter([char::from(a), char::from(b)]))
    });
    let (one, two) = match n <= HOME {
        true => (Some(one), None),
        false => (None, Some(two)),
    };
    (one.into_iter().flatten())
        .chain(two.into_iter().flatten())
        .take(n)
}

/// The most targets [`labels`] tells apart.
const MOST: usize = LETTERS.len() * LETTERS.len();

/// Lines of a document's text as it is held, to find in them what shows.
struct Written<'a> {
    text: &'a str,
    /// Their bytes of it.
    bytes: Range<usize>,
    lines: LineRange,
    plain: Plain<'a>,
}

/// A part of a document's text as it shows: without a terminal's escapes and the `\r` of a line's end.
pub(super) struct Plain<'a> {
    pub(super) text: Cow<'a, str>,
    /// Where each byte of `text` is in the part, when something was dropped from it.
    at: Vec<u32>,
}

impl<'a> Plain<'a> {
    pub(super) fn of(raw: &'a str) -> Option<Self> {
        if memchr::memchr2(0x1b, b'\r', raw.as_bytes()).is_none() {
            return Some(Plain {
                text: Cow::Borrowed(raw),
                at: Vec::new(),
            });
        }
        let (at, plain) = kept(raw).map(|(i, c)| (i as u32, c)).unzip();
        Some(Plain {
            text: Cow::Owned(String::from_utf8(plain).ok()?),
            at,
        })
    }

    /// Where bytes `range` of it, one or more, are in the part.
    fn held(&self, range: Range<usize>) -> Range<usize> {
        match self.text {
            Cow::Borrowed(_) => range,
            Cow::Owned(_) => self.at[range.start] as usize..self.at[range.end - 1] as usize + 1,
        }
    }

    /// Where it has byte `held` of the part, or the first kept after that.
    fn shown(&self, held: usize) -> usize {
        match self.text {
            Cow::Borrowed(_) => held,
            Cow::Owned(_) => self.at.partition_point(|&at| (at as usize) < held),
        }
    }
}

/// The bytes of `raw` that show, and where they are in it.
fn kept(raw: &str) -> impl Iterator<Item = (usize, u8)> + '_ {
    let (b, mut strip) = (raw.as_bytes(), Strip::default());
    (b.iter().copied().enumerate())
        .filter(move |&(i, c)| strip.byte(c) && !(c == b'\r' && b.get(i + 1) == Some(&b'\n')))
}

/// Where lines of a document's text begin in it as it is held.
pub(super) struct Starts<'a> {
    pub(super) text: &'a str,
    lines: LineRange,
    /// Each line's first byte, and that of the line after them if there is one.
    at: Cow<'a, [u32]>,
}

impl<'a> Starts<'a> {
    /// Those of lines `lines` of `doc`. A colored pipe's are counted from its first line, so they are
    /// found once for all that is on screen.
    pub(super) fn of(doc: &'a Document, lines: LineRange) -> Option<Self> {
        let text: &str = &doc.text;
        let shown = match doc.doc.blocks.first().map(|b| &b.kind) {
            Some(BlockKind::Code(code)) if code.whole_file => &code.text,
            _ => &doc.doc.text.note,
        };
        let first = lines.start.checked_sub(1)? as usize;
        let count = (lines.end - lines.start) as usize + 2;
        // the lines are of the text without its escapes, which has as many
        let at = if shown.as_ptr() == text.as_ptr() {
            let starts = doc.doc.line_starts.get(first..)?;
            Cow::Borrowed(&starts[..count.min(starts.len())])
        } else {
            let ends = memchr::memchr_iter(b'\n', text.as_bytes()).map(|i| i as u32 + 1);
            let starts = std::iter::once(0).chain(ends);
            Cow::Owned(starts.skip(first).take(count).collect())
        };
        Some(Starts { text, lines, at })
    }

    /// The bytes of lines `lines`, some of these.
    pub(super) fn bytes(&self, lines: LineRange) -> Option<Range<usize>> {
        let first = lines.start.checked_sub(self.lines.start)? as usize;
        let start = *self.at.get(first)? as usize;
        let after = self.at.get(first + (lines.end - lines.start) as usize + 1);
        Some(start..after.map_or(self.text.len(), |&s| s as usize))
    }
}

/// A block of PEM over several lines, some of them on screen: a unit has one of its lines, or a paragraph
/// all of them, blanks between.
pub(super) struct PemBlock {
    pub(super) lines: LineRange,
    /// It as it shows.
    text: String,
    target: Target,
}

impl PemBlock {
    /// Where `text`, a unit's on `lines` of the document, has the block's line there. The first may have a
    /// name before it, and the last a quote after.
    pub(super) fn line_in(&self, text: &str, lines: LineRange) -> Option<Range<usize>> {
        if lines.start != lines.end || !self.lines.contains(lines.start) {
            return None;
        }
        let line = self
            .text
            .lines()
            .nth((lines.start - self.lines.start) as usize)?;
        let line = Some(line.trim()).filter(|line| !line.is_empty())?;
        let start = text.find(line)?;
        Some(start..start + line.len())
    }

    /// Whether it is `pem`, whose lines may have other blanks between them.
    pub(super) fn is(&self, pem: &str) -> bool {
        let letters = |text| str::split_ascii_whitespace(text).flat_map(str::bytes);
        letters(&self.text).eq(letters(pem))
    }
}

/// The blocks of PEM over several of `doc`'s lines that those of `starts`, on screen, have some of.
/// One whose lines are written with something before them, a quote's or a diff's, is none.
pub(super) fn pem_blocks(doc: &Document, starts: &Starts) -> Vec<PemBlock> {
    let (text, lines) = (starts.text, starts.lines);
    let Some(shown) = starts.bytes(lines) else {
        return Vec::new();
    };
    let before = text.floor_char_boundary(shown.start.saturating_sub(MAX_PEM));
    let to = text.ceil_char_boundary(shown.end.saturating_add(MAX_PEM).min(text.len()));
    let part = &text[before..to];
    // most text has none; a color may be on either side of the word, as `grep` has it
    let begins = memchr::memmem::find(part.as_bytes(), b"BEGIN");
    let Some(plain) = begins.and_then(|_| Plain::of(part)) else {
        return Vec::new();
    };
    let [start, end] = [shown.start, shown.end].map(|at| plain.shown(at - before));
    // the one that the first line is in began before it
    let begin = memchr::memmem::rfind(&plain.text.as_bytes()[..start], b"-----BEGIN ");
    let from = begin.unwrap_or(start);
    let newlines =
        |range: Range<usize>| memchr::memchr_iter(b'\n', &text.as_bytes()[range]).count() as u32;
    (encoded::pem_blocks(&plain.text[from..]))
        .map(|found| (from + found.range.start..from + found.range.end, found))
        .take_while(|(range, _)| range.start < end)
        .filter(|(range, _)| range.end > start)
        .filter_map(|(range, found)| {
            let held = plain.held(range.clone());
            let held = before + held.start..before + held.end;
            let first = match held.start < shown.start {
                true => lines.start - newlines(held.start..shown.start),
                false => lines.start + newlines(shown.start..held.start),
            };
            let last = first + newlines(held.clone());
            let span = Span::of(text, held, first);
            (last > first).then(|| PemBlock {
                lines: LineRange::new(first, last),
                text: plain.text[range].to_owned(),
                target: Target::new(doc, span, What::Encoded(found).into()),
            })
        })
        .collect()
}

/// The code block that segment `i` of `view` shows a line of, and its language, if that is one that may be broken
/// into lines, XML too (ACT-037, ACT-038). None of a view of code, which is.
fn code_at<'a>(doc: &'a Document, view: &select::View, i: usize) -> Option<(&'a CodeBlock, Lang)> {
    let RowKind::Code { block, .. } = view.layout.get_row(view.layout.seg_row(i))?.kind else {
        return None;
    };
    code_of(doc, block)
}

fn code_of(doc: &Document, block: CodeId) -> Option<(&CodeBlock, Lang)> {
    broken_in(doc, block_of(doc, block)?)
}

/// `code` and its language, if that is one that `doc` may have broken into lines.
fn broken_in<'a>(doc: &Document, code: &'a CodeBlock) -> Option<(&'a CodeBlock, Lang)> {
    if doc.is_view() || doc.source.derived().is_some_and(|d| d.action.is_code()) {
        return None;
    }
    let lang = lang_of(code).filter(|lang| code::is_broken(*lang) || *lang == Lang::Xml)?;
    Some((code, lang))
}

fn block_of(doc: &Document, block: CodeId) -> Option<&CodeBlock> {
    doc.doc.code_blocks().into_iter().nth(block as usize)
}

/// The language of `code`, if ada has a lexer of its own for that.
fn lang_of(code: &CodeBlock) -> Option<Lang> {
    match find_syntax(code.lang.as_deref()?)? {
        Syntax::Own(lang) => Some(lang),
        Syntax::Named(_) => None,
    }
}

/// Whether `code` is HTML, a file's or a fence's: labels on its elements would be all over it (ACT-037).
pub(super) fn is_html(code: &CodeBlock) -> bool {
    lang_of(code) == Some(Lang::Html)
}

/// Minified code, or dense XML, with some of its lines on screen, each a unit.
pub(super) struct Dense<'a> {
    pub(super) units: Range<UnitId>,
    target: Target,
    /// XML's root: on one line, after a prolog's, it is found there by itself too.
    root: Option<&'a str>,
}

/// Those of `doc` that `seen`, the segments of `view` on screen, have some of.
fn dense_code<'a>(
    doc: &'a Document,
    view: &select::View,
    seen: &[(usize, Range<u32>)],
) -> Vec<Dense<'a>> {
    let mut blocks: Vec<CodeId> = Vec::new();
    for &(i, _) in seen {
        if let Some(RowKind::Code { block, .. }) =
            (view.layout.get_row(view.layout.seg_row(i))).map(|row| row.kind)
            && !blocks.contains(&block)
        {
            blocks.push(block);
        }
    }
    let blocks = blocks.into_iter().filter_map(|block| block_of(doc, block));
    blocks.filter_map(|code| dense_in(doc, code)).collect()
}

/// `code`, a block of `doc`, if it is minified code or dense XML. One whose lines are written with something
/// before them, a quote's or a list's, is none, but for one of a single line.
pub(super) fn dense_in<'a>(doc: &'a Document, code: &'a CodeBlock) -> Option<Dense<'a>> {
    let (code, lang) = broken_in(doc, code)?;
    let text: &str = &code.text;
    let root = match lang {
        // read whole for it
        Lang::Xml if text.len() > MAX_READ => return None,
        Lang::Xml => Some(&text[xml::dense(text)?]),
        _ if code::is_dense(lang, text) => None,
        _ => return None,
    };
    let lines = code.lines().count() as u32;
    let (span, len) = match code.whole_file {
        true => (Span::Whole, text.len()),
        false => {
            let lines = LineRange::new(code.first_line, code.first_line + lines - 1);
            let starts = Starts::of(doc, lines)?;
            let text = text.strip_suffix('\n').unwrap_or(text);
            (Written::of(&starts, lines)?.find(text, 0)?.0, text.len())
        }
    };
    let range = 0..len;
    let what = match lang {
        Lang::Xml => What::Xml(xml::Found {
            range,
            escaped: false,
        }),
        _ => What::Code { lang, range },
    };
    Some(Dense {
        units: code.first_unit..code.first_unit + lines,
        target: Target::new(doc, span, what.into()),
        root,
    })
}

/// The target of the one of `blocks` that `is`, found as `text`, if it's PEM.
fn pem_in(blocks: &[PemBlock], is: &Is, text: &str) -> Option<Target> {
    let is_pem = matches!(&is.what, What::Encoded(found) if found.form == Form::Pem);
    let block = blocks.iter().find(|b| is_pem && b.is(text))?;
    Some(block.target.clone())
}

impl<'a> Written<'a> {
    /// Lines `lines` of the text, some of those of `starts`.
    fn of(starts: &Starts<'a>, lines: LineRange) -> Option<Self> {
        let text = starts.text;
        let bytes = starts.bytes(lines)?;
        let plain = Plain::of(text.get(bytes.clone())?)?;
        Some(Written {
            text,
            bytes,
            lines,
            plain,
        })
    }

    /// Where `json` is in the lines, looked for from byte `from` of them as they show: its span of
    /// the text, and where to look for the next.
    fn find(&self, json: &str, from: usize) -> Option<(Span, usize)> {
        let rest = self.plain.text.as_bytes().get(from..)?;
        let start = from + memchr::memmem::find(rest, json.as_bytes())?;
        let end = start + json.len();
        let held = self.plain.held(start..end);
        let range = self.bytes.start + held.start..self.bytes.start + held.end;
        // mostly one line, which may be long and hold many values
        let above = match self.lines.start == self.lines.end {
            true => 0,
            false => {
                let above = &self.text.as_bytes()[self.bytes.start..range.start];
                memchr::memchr_iter(b'\n', above).count() as u32
            }
        };
        let span = Span::of(self.text, range, self.lines.start + above);
        Some((span, end))
    }
}

impl Target {
    fn new(doc: &Document, span: Span, is: Is) -> Self {
        Target {
            label: String::new(),
            cells: Vec::new(),
            from: doc.source.clone(),
            span,
            unit: None,
            is,
        }
    }

    /// The selection of all of it, off the screen too, in `text`, its document's, which `view` shows.
    fn selection(&self, view: &select::View, text: &str) -> Option<Selection> {
        let row = self.cells.first()?.0;
        if let Some((unit, range)) = &self.unit {
            return Some(view.between((*unit, range.start), (*unit, range.end), row));
        }
        let is_code = matches!(self.is.what, What::Code { .. } | What::Xml(_));
        // a whole file's is nothing to find again
        if is_code && self.span == Span::Whole {
            return None;
        }
        // code, dense XML or a block of PEM, a unit a line: from its first to its last, but for what is beside a
        // PEM's there
        let unit_of = |line: u32| {
            let row = view.layout.row_for_line(line)?;
            let seg = view.layout.row_segs(row..row + 1).next()?;
            let unit = view.layout.seg(seg).unit;
            Some((unit, view.map.unit_text(unit)))
        };
        let first = self.span.line();
        let newlines = memchr::memchr_iter(b'\n', self.span.read(text)?.as_bytes()).count();
        let (from, begin) = unit_of(first)?;
        let (to, end) = unit_of(first + newlines as u32)?;
        if is_code {
            return Some(view.between((from, 0), (to, end.len() as u32), row));
        }
        let start = begin.find("-----BEGIN ")? as u32;
        let end = end.rfind("-----")? as u32 + 5;
        Some(view.between((from, start), (to, end), row))
    }
}

/// What a document is that says what may be picked in its text.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Kind {
    is_view: bool,
    is_diff: bool,
    in_repo: bool,
}

impl Kind {
    pub(super) fn of(doc: &Document) -> Kind {
        Kind {
            is_view: doc.is_view(),
            is_diff: doc.filetype == FileType::DIFF,
            in_repo: doc.in_repo,
        }
    }

    /// Whether `text`, some of it, has only JSON to pick: a diff's `index` line has its files' hashes, no commit's,
    /// and a view's lines are bytes in hex.
    fn is_plain(self, text: &str) -> bool {
        self.is_view || self.is_diff && text.starts_with("index ")
    }
}

/// Where `text`, some of a document of `kind`, has what is underlined (ACT-042), in order, one that has another
/// first, and whether each is PEM. With `all`, that is what `a` labels, none in another; else what can be decoded,
/// inside other values too, as a click offers it there: encoded data that is told, text written with escapes, and
/// JSON and XML escaped in a string. `is_markup` as [`For::MarkupLabels`].
pub(super) fn underlined(
    kind: Kind,
    text: &str,
    all: bool,
    is_markup: bool,
    room: &Room,
) -> Vec<(Range<usize>, bool)> {
    let is_pem = |found: &encoded::Found| found.form == Form::Pem;
    if all {
        let why = match is_markup {
            true => For::MarkupLabels,
            false => For::Labels,
        };
        let targets = targets_in(kind, text, why, room).into_iter();
        let of = targets.map(|is| {
            let is_pem = matches!(&is.what, What::Encoded(found) if is_pem(found));
            (is.what.range().clone(), is_pem)
        });
        return of.collect();
    }
    if kind.is_plain(text) {
        return Vec::new();
    }
    let json = json::find(text);
    let xml = match is_markup {
        true => Vec::new(),
        false => xml::find(text),
    };
    // a string between two others, from the one's last quote to the next's first, runs over a value's end
    let runs_over = |of: &Range<usize>| {
        let over = |r: &Range<usize>| {
            r.start < of.end
                && (r.start < of.start && r.end < of.end || of.start < r.start && of.end < r.end)
        };
        let json = json[json.partition_point(|j| j.range.end <= of.start)..].iter();
        let xml = xml[xml.partition_point(|x| x.range.end <= of.start)..].iter();
        (json.take_while(|j| j.range.start < of.end)).any(|j| over(&j.range))
            || (xml.take_while(|x| x.range.start < of.end)).any(|x| over(&x.range))
    };
    let mut found: Vec<(Range<usize>, bool)> = Vec::new();
    for json in &json {
        match json.escaped {
            true => found.push((json.range.clone(), false)),
            false => {
                let within = json::escaped_in(text, json).into_iter();
                found.extend(within.map(|j| (j.range, false)));
            }
        }
    }
    found.extend((xml.iter().filter(|x| x.escaped)).map(|x| (x.range.clone(), false)));
    let texts = encoded::texts(text, room).into_iter();
    found.extend(
        texts
            .filter(|t| !runs_over(&t.range))
            .map(|t| (t.range, false)),
    );
    let told = encoded::find(text, room).into_iter();
    let told = told.filter(|bytes| bytes.is_told() || is_pem(bytes));
    found.extend(told.map(|bytes| (bytes.range.clone(), is_pem(&bytes))));
    order::by_key(&mut found, |(range, _)| order::outer_first(range));
    found
}

/// What a text is looked in for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum For {
    Labels,
    /// Those of markup, a line of which is mostly XML: none for that, but for what is in it.
    MarkupLabels,
    Selection,
    /// All that is there, those inside another too.
    Click,
}

/// What may have others in it: the JSON in `text`, what is almost JSON, its XML, its strings of several lines and
/// what is percent-encoded, in order, one that has another first. For a click all of them, else only those in no
/// other.
fn around(text: &str, why: For, room: &Room) -> Vec<What> {
    let nested = why == For::Click;
    let json = json::find(text);
    let objects = object::find(text, &json, nested);
    let xml = match why {
        For::MarkupLabels => Vec::new(),
        _ => xml::find(text),
    };
    let texts = encoded::texts(text, room);
    let mut found: Vec<_> = json.into_iter().map(What::Json).collect();
    if objects.is_empty() && xml.is_empty() && texts.is_empty() {
        return found;
    }
    found.extend(objects.into_iter().map(What::Object));
    found.extend(xml.into_iter().map(What::Xml));
    found.extend(texts.into_iter().map(What::Encoded));
    order::by_key(&mut found, |what| order::outer_first(what.range()));
    if nested {
        return found;
    }
    let mut out: Vec<What> = Vec::with_capacity(found.len());
    for what in found {
        match out.last() {
            Some(last) if what.range().start < last.range().end => {
                // over its end: a string between two others, from the one's last quote to the next's first
                let over = what.range().end > last.range().end;
                let is_sure = |what: &What| matches!(what, What::Json(_) | What::Xml(_));
                if over && is_sure(&what) && !is_sure(last) {
                    out.pop();
                    out.push(what);
                }
            }
            _ => out.push(what),
        }
    }
    out
}

/// What can be picked in `text`, some of a document of `kind`, in its order: JSON and almost, XML, encoded data, and
/// in a repository commits' hashes. One inside a value of those or a text with escapes comes after it for a
/// click, else not at all: its label would be inside another. `room` is for what is compressed.
fn targets_in(kind: Kind, text: &str, why: For, room: &Room) -> Vec<Is> {
    if kind.is_plain(text) {
        let json = json::find(text).into_iter().map(What::Json);
        return json.map(Is::from).collect();
    }
    let around = around(text, why, room);
    // their ends are no part of a word, so what is beside one is found the same without it
    let others = |range: Range<usize>| {
        let (part, start) = (&text[range.clone()], range.start);
        let hashes = kind.in_repo.then(|| hashes(part)).into_iter().flatten();
        let found = either(hashes, encoded::find(part, room)).into_iter();
        found.map(move |is| is.after(start))
    };
    let mut found = Vec::new();
    if why == For::Click {
        let mut others = others(0..text.len()).peekable();
        for what in around {
            let start = what.range().start;
            found.extend(from_fn(|| others.next_if(|o| o.what.range().start < start)));
            found.push(what.into());
        }
        found.extend(others);
        return found;
    }
    // what is in one, often most of a long line, isn't looked in
    let mut from = 0;
    for what in around {
        let Range { start, end } = *what.range();
        found.extend(others(from..start));
        found.push(what.into());
        from = end;
    }
    found.extend(others(from..text.len()));
    found
}

/// The targets of `doc` that `seen`, the segments of `view` on screen, shows some of, in their
/// order, and whether some of the text was too long to look in. With `at`, a row and a column, only
/// what is there, the innermost first: a hash, the JSON in a string, the JSON around them.
fn seen_in(
    doc: &Document,
    view: &select::View,
    seen: &[(usize, Range<u32>)],
    at: Option<(u32, u16)>,
) -> (Vec<Target>, bool) {
    // each unit with its segments: a table's cells wrap side by side
    type Segs = Vec<(usize, Range<u32>)>;
    let mut units: Vec<(UnitId, Segs)> = Vec::new();
    for (i, range) in seen {
        let unit = view.layout.seg(*i).unit;
        match units.iter_mut().rev().find(|(u, _)| *u == unit) {
            Some((_, segs)) => segs.push((*i, range.clone())),
            None => units.push((unit, vec![(*i, range.clone())])),
        }
    }
    let (mut targets, mut left, mut skipped) = (Vec::<Target>::new(), MAX_READ, false);
    let room = Room::default();
    let row = |i: usize| view.layout.seg_row(i);
    let lines_of = |segs: &Segs| {
        (segs.iter())
            .filter_map(|&(i, _)| view.layout.get_row(row(i)))
            .fold(LineRange::NONE, |lines, r| lines.union(r.src))
    };
    let on_screen =
        (units.iter()).fold(LineRange::NONE, |all, (_, segs)| all.union(lines_of(segs)));
    let starts = Starts::of(doc, on_screen);
    let blocks = match &starts {
        Some(starts) if !doc.is_view() => pem_blocks(doc, starts),
        _ => Vec::new(),
    };
    let codes = dense_code(doc, view, seen);
    // whether a row is of an HTML file or fence, asked once for each on screen
    let mut asked: Option<(CodeId, bool)> = None;
    let mut is_markup = |row: u32| {
        let Some(RowKind::Code { block, .. }) = view.layout.get_row(row).map(|r| r.kind) else {
            return false;
        };
        match asked {
            Some((of, is)) if of == block => is,
            _ => {
                let is = block_of(doc, block).is_some_and(is_html);
                asked.insert((block, is)).1
            }
        }
    };
    // where each is among the targets, once one of its lines has come
    let mut placed = vec![None; blocks.len()];
    let mut placed_code = vec![None; codes.len()];
    for (unit, segs) in units {
        let text = view.map.unit_text(unit);
        let lines = lines_of(&segs);
        let cells = |range: &Range<usize>| -> Vec<(u32, Range<u16>)> {
            (segs.iter())
                .filter_map(|(i, on)| {
                    let (a, b) = (range.start as u32, range.end as u32);
                    view.stretch(*i, on.start.max(a)..on.end.min(b))
                })
                .collect()
        };
        let of_code = codes.iter().position(|c| c.units.contains(&unit));
        if let Some(c) = of_code {
            let shows = cells(&(0..text.len()));
            if !shows.is_empty() {
                let at = *placed_code[c].get_or_insert(targets.len());
                if at == targets.len() {
                    targets.push(codes[c].target.clone());
                }
                targets[at].cells.extend(shows);
            }
            // what is in it has labels in its view
            if at.is_none() {
                continue;
            }
        }
        // a note shown in this one has lines of its own, which say something else
        let line_of = |(i, b): (usize, &PemBlock)| Some((i, b.line_in(text, lines)?));
        let of_block = blocks.iter().enumerate().find_map(line_of);
        if let Some((b, line)) = &of_block {
            let shows = cells(line);
            if !shows.is_empty() {
                let at = *placed[*b].get_or_insert(targets.len());
                if at == targets.len() {
                    targets.push(blocks[*b].target.clone());
                }
                targets[at].cells.extend(shows);
            }
            // most often all there is
            if line.len() == text.trim().len() {
                continue;
            }
        }
        if at.is_some_and(|(r, _)| segs.iter().all(|&(i, _)| row(i) != r)) {
            continue;
        }
        let Some(rest) = left.checked_sub(text.len()) else {
            skipped = true;
            continue;
        };
        left = rest;
        let why = match (at, segs.first()) {
            (Some(_), _) => For::Click,
            (None, Some(&(i, _))) if is_markup(row(i)) => For::MarkupLabels,
            _ => For::Labels,
        };
        let mut found = targets_in(Kind::of(doc), text, why, &room);
        if let Some((_, line)) = &of_block {
            let is_beside = |r: &Range<usize>| r.end <= line.start || line.end <= r.start;
            found.retain(|is| is_beside(is.what.range()));
        }
        // the root, all of it on this line, is what the XML around it is
        if let Some(root) = of_code.and_then(|c| codes[c].root) {
            let is_root = |what: &What| matches!(what, What::Xml(xml) if text[xml.range.clone()].ends_with(root));
            found.retain(|is| !is_root(&is.what));
        }
        if found.is_empty() {
            continue;
        }
        let Some(written) = starts.as_ref().and_then(|s| Written::of(s, lines)) else {
            continue;
        };
        // only what shows is looked for in the text: a long line may hold a hundred thousand values. One
        // written there twice may be found where the first is, which says the same
        let shown = segs.iter().map(|(_, on)| on.start).min().unwrap_or(0) as usize
            ..segs.iter().map(|(_, on)| on.end).max().unwrap_or(0) as usize;
        let found = (found.into_iter())
            .take_while(|is| is.what.range().start < shown.end)
            .filter(|is| is.what.range().end > shown.start);
        let in_unit = |range: &Range<usize>| Some((unit, range.start as u32..range.end as u32));
        let (mut from, mut before) = (0, None);
        for is in found {
            let range = is.what.range().clone();
            let cells_of = cells(&range);
            if cells_of.is_empty() {
                continue;
            }
            // one that starts what the last is starts where that does
            if let Some((start, at)) = before
                && start == range.start
            {
                from = at;
            }
            let Some((span, end)) = written.find(&text[range.clone()], from) else {
                // a paragraph has a block's lines as one
                if let Some(target) = pem_in(&blocks, &is, &text[range.clone()]) {
                    targets.push(Target {
                        cells: cells_of,
                        unit: in_unit(&range),
                        ..target
                    });
                }
                continue;
            };
            // what a click is on may hold the next
            let next = match at {
                Some(_) => end - range.len() + 1,
                None => end,
            };
            before = Some((range.start, end - range.len()));
            let within = std::mem::replace(&mut from, next);
            let mut target = Target::new(doc, span, is);
            target.cells = cells_of;
            target.unit = in_unit(&range);
            if let Some((r, c)) = at {
                if !target.is_at(r, c) {
                    continue;
                }
                if let What::Json(json) = &target.is.what
                    && let Some(pos) = view.place(r, c, false)
                    && let Some(inner) = json::inside(text, json, pos.off as usize)
                    && let Some((span, _)) = written.find(&text[inner.range.clone()], within)
                {
                    let (cells, unit) = (cells(&inner.range), in_unit(&inner.range));
                    let inner = Target::new(doc, span, What::Json(inner).into());
                    targets.push(Target {
                        cells,
                        unit,
                        ..inner
                    });
                }
            }
            targets.push(target);
            if targets.len() >= MOST {
                return (targets, skipped);
            }
        }
    }
    if let Some((r, c)) = at {
        // a block of PEM, or code, is there by any of its lines
        targets.retain(|t| t.is_at(r, c));
        order::by_key(&mut targets, |t| t.is.what.range().len() as u64);
    }
    (targets, skipped)
}

impl State {
    /// What the picker has open.
    pub fn picking(&self) -> Picking {
        match &self.picker {
            None => Picking::Closed,
            Some(Picker { menu: None, .. }) => Picking::Labels,
            Some(Picker { menu: Some(_), .. }) => Picking::Menu,
        }
    }

    fn may_pick(&self) -> bool {
        let popup = self.outline.is_some()
            || self.help.is_some()
            || self.save.is_some()
            || self.settings.is_some()
            || self.view.is_some()
            || self.prompt.is_some();
        // a document back on screen can be picked from while its file is checked (RLD-007): one
        // that changed closes the picker as it comes
        let stays = |doc: &Document| self.nav.as_ref().is_none_or(|nav| nav.checks(&doc.source));
        !popup && self.doc.as_ref().is_some_and(stays)
    }

    /// The rows of the document drawn on screen: those of a pinned header, and those under it.
    pub(super) fn drawn_rows(&self) -> [Range<u32>; 2] {
        let bottom = self.scroll + self.viewport_height();
        let header = self.pinned().unwrap_or(0..0);
        let top = self.scroll + header.len() as u32;
        [header, top..bottom.min(self.scroll + self.rows_below())]
    }

    /// How many rows there are from the top of the screen on.
    fn rows_below(&self) -> u32 {
        let rows = self.doc.as_ref().map_or(0, |d| d.layout.row_count());
        rows.saturating_sub(self.scroll)
    }

    /// The layout's row and column drawn at the screen's cell `col`, `row`, if a row is.
    fn drawn_cell(&self, col: u16, row: u16) -> Option<(u32, u16)> {
        let drawn = self.viewport_height().min(self.rows_below());
        self.layout_cell(col, row)
            .filter(|_| u32::from(row) < drawn)
    }

    /// What the document on screen may hold to pick, for a message that there is none.
    fn pickable(&self) -> &'static str {
        match self.doc.as_ref().is_some_and(|d| d.in_repo) {
            true => "JSON, commit or encoded data",
            false => "JSON or encoded data",
        }
    }

    /// The targets on screen, or at a row and a column of the layout ([`seen_in`]).
    fn targets_on_screen(&mut self, at: Option<(u32, u16)>) -> (Vec<Target>, bool) {
        let rows = self.drawn_rows();
        let Some(doc) = &mut self.doc else {
            return (Vec::new(), false);
        };
        doc.search_map();
        let doc = &*doc;
        let Some(view) = doc.built_select_view(self.code_x) else {
            return (Vec::new(), false);
        };
        let seen: Vec<_> = rows.into_iter().flat_map(|r| view.on_screen(r)).collect();
        seen_in(doc, &view, &seen, at)
    }

    /// The JSON or almost, or the XML in the selection, the longest where there is more, or else the longest
    /// encoded data, or else the first hash, on the cells the selection shows on; but minified code before any of
    /// those in it. All of it, or all but a line around it, may be encoded data over several lines, which nothing
    /// else tells.
    fn target_selected(&self) -> Option<Target> {
        let (doc, sel) = (self.doc.as_ref()?, self.selection.as_ref()?);
        let view = doc.built_select_view(self.code_x)?;
        let picked = view.pick(sel);
        let (first, last) = (picked.segs.first()?.0, picked.segs.last()?.0);
        let text = view.copy(sel).text;
        if text.len() > MAX_READ {
            return None;
        }
        let mut found = targets_in(Kind::of(doc), &text, For::Selection, &Room::default());
        let body = encoded::body(&text).filter(|_| !doc.is_view());
        if let Some(body) = body
            && found.iter().all(|is| *is.what.range() != body.range)
        {
            found.push(What::Encoded(body).into());
        }
        // minified code, whatever is in it, unless that is all there is
        if let Some((block, lang)) = code_at(doc, &view, first)
            && code_at(doc, &view, last).is_some_and(|(code, _)| code.id == block.id)
            && code::is_dense(lang, &text)
        {
            let start = text.len() - text.trim_start().len();
            let range = start..text.trim_end().len();
            if found.iter().all(|is| *is.what.range() != range) {
                found = vec![What::Code { lang, range }.into()];
            }
        }
        // a hash's length says nothing: the first of them
        let rank = |is: &Is| match &is.what {
            What::Code { range, .. } => (3, range.len()),
            What::Json(_) | What::Object(_) | What::Xml(_) => (2, is.what.range().len()),
            What::Encoded(found) => (1, found.range.len()),
            What::Commit { .. } => (0, 0),
        };
        let is = found.into_iter().rev().max_by_key(rank)?;
        let line = |i: usize| view.layout.get_row(view.layout.seg_row(i)).map(|r| r.src);
        let lines = line(first)?.union(line(last)?);
        let starts = Starts::of(doc, lines)?;
        let picked_text = &text[is.what.range().clone()];
        let mut target = match Written::of(&starts, lines)?.find(picked_text, 0) {
            Some((span, _)) => Target::new(doc, span, is),
            None => pem_in(&pem_blocks(doc, &starts), &is, picked_text)?,
        };
        for rows in self.drawn_rows() {
            target.cells.extend(view.cells(&picked, rows));
        }
        Some(target)
    }

    /// The screen's cell a target first shows on.
    fn cell_of(&self, target: &Target) -> (u16, u16) {
        let (row, cols) = target.cells.first().cloned().unwrap_or((self.scroll, 0..0));
        let numbers = self.doc.as_ref().map_or(0, |d| d.layout.numbers);
        let y = match self.pinned() {
            Some(header) if header.contains(&row) => row - header.start,
            _ => row.saturating_sub(self.scroll),
        };
        (numbers.saturating_add(cols.start), y as u16)
    }

    /// Open the menu of `targets` at the screen's cell `at`.
    fn pick_menu(&mut self, targets: Vec<Target>, at: (u16, u16)) {
        let shows_images = self.graphics.is_some();
        let choices = (targets.iter().enumerate())
            .flat_map(|(target, t)| t.acts().map(move |act| Choice { target, act }))
            .filter(|choice| shows_images || choice.act != Act::ViewImage)
            .collect();
        self.picker = Some(Picker {
            targets,
            typed: String::new(),
            menu: Some(Menu {
                choices,
                selected: 0,
                at,
            }),
        });
    }

    /// Label the targets on screen; or say why there is none to.
    fn pick_labels(&mut self) {
        let (mut targets, skipped) = self.targets_on_screen(None);
        if targets.is_empty() {
            let what = self.pickable();
            self.status = Some(match skipped {
                true => format!("over {} on screen to look for {what} in", size(MAX_READ)),
                false => format!("no {what} on screen"),
            });
            return;
        }
        let labels = labels(targets.len());
        for (target, label) in targets.iter_mut().zip(labels) {
            target.label = label;
        }
        self.picker = Some(Picker {
            targets,
            typed: String::new(),
            menu: None,
        });
    }

    /// `a`: label the targets on screen, or open the menu for the one selected, unless the picker
    /// selected it itself: back from its view, the next one may be picked.
    pub(super) fn pick_open(&mut self) {
        self.picker = None;
        if !self.may_pick() {
            return;
        }
        if self.by_picker {
            self.clear_selection();
        }
        if self.selection.is_none() {
            return self.pick_labels();
        }
        match self.target_selected() {
            Some(target) => {
                let at = self.cell_of(&target);
                self.pick_menu(vec![target], at);
            }
            None => self.status = Some(format!("no {} in the selection", self.pickable())),
        }
    }

    /// A click off the links: the menu for what is there, the innermost first. Most clicks are on
    /// nothing to pick, and say nothing.
    pub(super) fn pick_at(&mut self, col: u16, row: u16) {
        if !self.may_pick() {
            return;
        }
        let Some(cell) = self.drawn_cell(col, row) else {
            return;
        };
        let targets = self.targets_on_screen(Some(cell)).0;
        if !targets.is_empty() {
            self.status = None;
            self.pick_menu(targets, (col, row));
        }
    }

    /// A letter of a label: the menu for its target, once whole. A letter no label goes on with is
    /// none.
    pub(super) fn pick_type(&mut self, letter: char) {
        let Some(picker) = self.picker.as_mut().filter(|p| p.menu.is_none()) else {
            return;
        };
        let typed = format!("{}{letter}", picker.typed);
        if let Some(i) = picker.targets.iter().position(|t| t.label == typed) {
            self.pick_target(i);
        } else if picker.targets.iter().any(|t| t.label.starts_with(&typed)) {
            picker.typed = typed;
        }
    }

    /// The menu for labeled target `i`.
    fn pick_target(&mut self, i: usize) {
        if let Some(mut picker) = self.picker.take() {
            let target = picker.targets.swap_remove(i);
            let at = self.cell_of(&target);
            self.pick_menu(vec![target], at);
        }
    }

    pub(super) fn pick_erase(&mut self) {
        if let Some(picker) = &mut self.picker {
            picker.typed.pop();
        }
    }

    pub(super) fn pick_move(&mut self, by: i32) {
        if let Some(menu) = self.picker.as_mut().and_then(|p| p.menu.as_mut()) {
            // a step past an end goes round, as the menu is short
            let n = menu.choices.len().max(1) as i64;
            menu.selected = (menu.selected as i64 + i64::from(by)).rem_euclid(n) as usize;
        }
    }

    /// A click in the picker: an action in the menu, or a target among the labels; anywhere else
    /// closes it.
    pub(super) fn pick_click(&mut self, col: u16, row: u16) -> Vec<Cmd> {
        let Some(picker) = &self.picker else {
            return Vec::new();
        };
        if picker.menu.is_none() {
            let on = (self.drawn_cell(col, row))
                .and_then(|(r, c)| picker.targets.iter().position(|t| t.is_at(r, c)));
            return match on {
                Some(i) => {
                    self.pick_target(i);
                    Vec::new()
                }
                None => self.pick_close(),
            };
        }
        match crate::ui::picker_hit(self, col, row) {
            Some(Some(choice)) => {
                if let Some(menu) = self.picker.as_mut().and_then(|p| p.menu.as_mut()) {
                    menu.selected = choice;
                }
                self.pick_do()
            }
            // its frame, or a title
            Some(None) => Vec::new(),
            None => self.pick_close(),
        }
    }

    /// `Esc`. A view that follows its input was held while the picker was open: back to the end.
    pub(super) fn pick_close(&mut self) -> Vec<Cmd> {
        self.picker = None;
        if !self.following {
            return Vec::new();
        }
        self.scroll = self.max_scroll();
        self.visible_jobs()
    }

    /// Select what is viewed as the menu had it `lit`, for when its view is come back from (ACT-039), unless the
    /// user has selected something.
    fn select_picked(&mut self, lit: Option<Selection>) {
        if self.selection.is_none() {
            self.selection = lit;
            self.by_picker = self.selection.is_some();
        }
    }

    /// `Enter` in the menu: do the selected action, which closes it.
    pub(super) fn pick_do(&mut self) -> Vec<Cmd> {
        let Some(picker) = &self.picker else {
            return Vec::new();
        };
        let Some((menu, doc)) = picker.menu.as_ref().zip(self.doc.as_ref()) else {
            return Vec::new();
        };
        let choice = menu.choices.get(menu.selected);
        let Some((act, target)) = choice.and_then(|c| Some((c.act, picker.targets.get(c.target)?)))
        else {
            return Vec::new();
        };
        let lit = || {
            let view = doc.built_select_view(self.code_x)?;
            target.selection(&view, &doc.text)
        };
        if act == Act::ViewImage {
            let made = target.made(target.is.what.action());
            let name = made.called(target.is.what.holds());
            let text = made.span_text(&doc.text).map(Cow::into_owned);
            let lit = lit();
            let mut cmds = self.pick_close();
            self.select_picked(lit);
            self.status = None;
            match text {
                Ok(text) => cmds.push(self.unpack_image(name, text)),
                Err(why) => self.status = Some(why),
            }
            return cmds;
        }
        if let Some(action) = act.action() {
            let source = Source::Derived(Arc::new(target.made(action)));
            let lit = lit();
            self.picker = None;
            // the document is being read again: what it says there may be gone
            if self.nav.is_some() {
                self.status = Some("still reading the document".into());
                return Vec::new();
            }
            // a recording of it wouldn't read
            if source.steps() > MAX_STEPS {
                self.status = Some("made from too many documents in turn".into());
                return Vec::new();
            }
            self.status = None;
            self.select_picked(lit);
            return self.view_derived(source);
        }
        let name = target.is.what.name();
        let made = target.made(target.is.what.action());
        let copied = made.span_text(&doc.text).and_then(|span| {
            let decoded = || encoded::decode(&span).ok_or(json::Error::NotJson);
            let pretty = || match target.is.what {
                What::Encoded(_) => decoded()?.pretty(),
                What::Object(_) if made.is_in_string(&doc.text) => object::pretty_in_string(&span),
                What::Object(_) => object::pretty(&span),
                What::Xml(_) => xml::pretty(&span),
                What::Code { lang, .. } => code::pretty(lang, &span),
                _ => json::pretty(&span),
            };
            // as it is: its JSON has an action of its own
            let text = || {
                let decoded = decoded()?;
                let text = decoded.text().ok_or(json::Error::NotJson)?;
                Ok(text.into_owned())
            };
            let (text, what) = match act {
                Act::CopyPretty => {
                    let what = match target.is.what {
                        What::Encoded(_) => target.is.what.holds(),
                        _ => name,
                    };
                    (pretty(), format!("the {what} pretty-printed"))
                }
                Act::CopyMinified => (json::minified(&span), "the JSON minified".to_owned()),
                Act::CopyText => (text(), format!("the {name} decoded")),
                Act::CopyToken => (pretty(), "the JWT's header and payload".to_owned()),
                // the views' are above
                _ => (Ok(span.into_owned()), format!("the {name} as written")),
            };
            text.map(|text| (text, what))
                .map_err(|_| "too long to write out".to_owned())
        });
        let mut cmds = self.pick_close();
        match copied {
            Ok((text, what)) => {
                let whole = text.len();
                let (text, cut) = cut_copy(text);
                let cut = match cut {
                    true => format!(", cut to {}", size(text.len())),
                    false => String::new(),
                };
                self.status = Some(match act {
                    Act::CopyHash => format!("copied {text}"),
                    _ => format!("copied {what}, {}{cut}", size(whole)),
                });
                cmds.push(Cmd::Osc52(text));
            }
            Err(why) => self.status = Some(why),
        }
        cmds
    }

    /// The document was laid out again under the picker: label what is on screen now. A menu, which
    /// was opened for a place that has moved, closes.
    pub(super) fn pick_again(&mut self) {
        if self.picker.take().is_some_and(|p| p.menu.is_none()) {
            self.pick_labels();
        }
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::*;
    use crate::app::{Computed, Config, Effects, Msg, ScrollBy, Size, loader_answer, update};
    use crate::encoded::packed::tests::{gzip_of, gzipped, to_base64};
    use crate::encoded::tests::{DER, JWT};
    use crate::filetype::FileType;
    use crate::geom::Rect;
    use crate::grid::Grid;
    use crate::style::Modifier;
    use crate::text::Tail;
    use crate::theme::Theme;

    fn doc_loaded(path: &str, text: &str) -> Msg {
        Msg::DocLoaded {
            path: path.into(),
            mtime: None,
            text: text.into(),
            vault: crate::doc::Vault::None,
            embeds: Default::default(),
            doc: Computed(None),
        }
    }

    fn loaded(path: &str, text: &str, w: u16, h: u16) -> State {
        let mut state = State::new(Theme::builtin(), Config::default());
        let size = Size { w, h };
        update(&mut state, Msg::Init { size });
        update(&mut state, doc_loaded(path, text));
        state
    }

    /// The spans of the text that are labeled, as they are held.
    fn labeled(state: &mut State) -> Vec<String> {
        update(state, Msg::PickOpen);
        let text = state.doc.as_ref().unwrap().text.clone();
        let targets = state.picker.iter().flat_map(|p| &p.targets);
        (targets.map(|t| t.span.read(&text).unwrap().to_owned())).collect()
    }

    fn typed(state: &mut State, letters: &str) -> Vec<Cmd> {
        (letters.chars())
            .flat_map(|letter| update(state, Msg::PickType { letter }))
            .collect()
    }

    fn frame(state: &State) -> Vec<String> {
        let (w, h) = (state.size.w, state.size.h);
        let mut grid = Grid::empty(Rect::new(0, 0, w, h));
        crate::ui::view(state, &mut grid);
        (0..h)
            .map(|y| (0..w).map(|x| grid.symbol((x, y))).collect::<String>())
            .collect()
    }

    /// The screen's cell of `needle`'s first character.
    fn cell(state: &State, needle: &str) -> (u16, u16) {
        let rows = frame(state);
        let at = (rows.iter().enumerate()).find_map(|(y, row)| Some((row.find(needle)?, y)));
        let (x, y) = at.unwrap_or_else(|| panic!("no {needle:?} in {rows:#?}"));
        (rows[y][..x].chars().count() as u16, y as u16)
    }

    /// A left click, its press included.
    fn click(state: &mut State, (col, row): (u16, u16)) {
        update(state, Msg::Press { col, row, count: 1 });
        update(state, Msg::Click { col, row });
    }

    fn copied(cmds: &[Cmd]) -> Option<&str> {
        cmds.iter().find_map(|c| match c {
            Cmd::Osc52(text) => Some(text.as_str()),
            _ => None,
        })
    }

    /// Do the action of the menu that starts with `what`.
    fn act(state: &mut State, what: &str) -> Vec<Cmd> {
        let menu = state.picker.as_ref().and_then(|p| p.menu.as_ref());
        let choices = &menu.expect("a menu").choices;
        let at = choices.iter().position(|c| c.label().starts_with(what));
        let by = at.unwrap_or_else(|| panic!("no {what} in {choices:?}")) as i32;
        update(state, Msg::PickMove { by });
        update(state, Msg::PickDo)
    }

    /// View the target labeled `label`, the loader answering with what it makes of the documents
    /// held.
    fn view(state: &mut State, label: &str) {
        update(state, Msg::PickOpen);
        typed(state, label);
        let cmds = act(state, "view");
        load(state, &cmds);
    }

    /// Answer `cmds`' load as the effect runner does.
    fn load(state: &mut State, cmds: &[Cmd]) {
        let mut effects = Effects::new(None);
        let load = cmds.iter().find(|c| matches!(c, Cmd::LoadDoc { .. }));
        let msg = effects.run(load.expect("a load").clone()).unwrap();
        update(state, msg);
    }

    fn shown(state: &State) -> (&str, String) {
        let doc = state.doc.as_ref().unwrap();
        (&doc.text, doc.source.name().into_owned())
    }

    const LOG: &str = "12:00 INFO [main] started\n\
        12:01 INFO [main] got {\"id\":7,\"tags\":[\"a\",\"b\"]} in 3 ms\n\
        12:02 INFO [main] body=\"{\\\"ok\\\":true}\" [1]\n";

    /// SEC-005: a view of a view ends where a recording of it still reads.
    #[test]
    fn views_of_views_come_to_an_end() {
        let mut state = loaded("a.log", LOG, 80, 12);
        let mut open_at = |steps: usize| {
            let source = (0..steps).fold(Source::of("a.log"), |from, _| {
                let (span, action) = (Span::Whole, Action::Json);
                Source::Derived(Arc::new(Derived { from, span, action }))
            });
            state.doc.as_mut().unwrap().source = source;
            update(&mut state, Msg::PickOpen);
            typed(&mut state, "a");
            let cmds = act(&mut state, "view");
            state.nav = None;
            let loads = cmds.iter().any(|c| matches!(c, Cmd::LoadDoc { .. }));
            (loads, state.status.take())
        };
        assert_eq!(open_at(MAX_STEPS - 1), (true, None));
        let why = "made from too many documents in turn".to_owned();
        assert_eq!(open_at(MAX_STEPS), (false, Some(why)));
    }

    #[test]
    fn a_log_lines_json_is_viewed_and_back() {
        let mut state = loaded("logs/app.log", LOG, 80, 12);
        assert_eq!(
            labeled(&mut state),
            ["{\"id\":7,\"tags\":[\"a\",\"b\"]}", "\"{\\\"ok\\\":true}\""]
        );
        assert_eq!(state.picking(), Picking::Labels);
        let screen = frame(&state);
        assert!(screen[1].contains("got a\"id\":7"), "{screen:#?}");
        assert!(screen[2].contains("body=s{"), "{screen:#?}");
        assert!(screen[11].contains("type a label"), "{screen:#?}");

        // a letter of no label changes nothing
        typed(&mut state, "l");
        assert_eq!(state.picking(), Picking::Labels);
        typed(&mut state, "a");
        assert_eq!(state.picking(), Picking::Menu);
        let screen = frame(&state).join("\n");
        for line in ["JSON · 25 B", "view pretty-printed", "copy as written"] {
            assert!(screen.contains(line), "{screen}");
        }
        // it is minified already
        assert!(!screen.contains("copy minified"), "{screen}");

        let cmds = update(&mut state, Msg::PickDo);
        assert_eq!(state.picking(), Picking::Closed);
        load(&mut state, &cmds);
        let pretty = "{\n  \"id\": 7,\n  \"tags\": [\n    \"a\",\n    \"b\"\n  ]\n}\n";
        assert_eq!(shown(&state), (pretty, "JSON · app.log:2".into()));
        let doc = state.doc.as_ref().unwrap();
        assert_eq!(doc.filetype, FileType::Text { lang: Some("JSON") });

        update(&mut state, Msg::Back);
        assert_eq!(shown(&state).0, LOG);
        // while its file is still being checked
        assert!(state.loading());
        assert_eq!(labeled(&mut state).len(), 2);
        update(&mut state, Msg::PickClose);
        update(&mut state, doc_loaded("logs/app.log", LOG));
        update(&mut state, Msg::Forward);
        assert_eq!(shown(&state).0, pretty);
    }

    /// ACT-036: what is almost JSON is one value, whatever is in it, and is viewed in the language it's nearest
    /// to; JSON beside it stays JSON.
    #[test]
    fn what_is_almost_json_is_viewed_and_copied() {
        let bowl = "Bowl { of: \"steel\", owner: Some(Cat { name: \"Ada\", id: 7 }), json: \"{\\\"a\\\":1}\" }";
        let dict = "{'bowl': 'steel', 'portions': [40, 40, 25], 'ok': None}";
        let text = format!("got {bowl} and {{\"a\":1}}\nresp {dict}\nP {{ x: 1, y: 2 }}\n");
        let mut state = loaded("app.log", &text, 160, 12);
        assert_eq!(labeled(&mut state), [bowl, "{\"a\":1}", dict]);
        update(&mut state, Msg::PickClose);

        view(&mut state, "a");
        let pretty = "Bowl {\n  of: \"steel\",\n  owner: Some(Cat {\n    name: \"Ada\",\n    id: 7\n  }),\n  \
                      json: \"{\\\"a\\\":1}\"\n}\n";
        assert_eq!(shown(&state), (pretty, "object · app.log:1".into()));
        let lang = |state: &State| state.doc.as_ref().unwrap().filetype;
        assert_eq!(lang(&state), FileType::Text { lang: Some("Rust") });
        let cmds = update(&mut state, Msg::Back);
        update(&mut state, loader_answer(&cmds, &text));
        assert_eq!(selected(&state).as_deref(), Some(bowl));

        update(&mut state, Msg::PickOpen);
        typed(&mut state, "d");
        assert_eq!(titles(&state), ["object · 55 B"]);
        let cmds = act(&mut state, "copy pretty");
        let pretty = "{\n  'bowl': 'steel',\n  'portions': [40, 40, 25],\n  'ok': None\n}\n";
        assert_eq!(copied(&cmds), Some(pretty));
        assert_eq!(
            state.status.as_deref(),
            Some("copied the object pretty-printed, 64 B")
        );

        // a click on the JSON in one offers that first
        let at = cell(&state, "\\\"a");
        click(&mut state, at);
        assert_eq!(titles(&state), ["JSON in a string · 11 B", "object · 80 B"]);
        update(&mut state, Msg::PickClose);

        // in a string of JSON it is found by a click, and where it's a line of its own
        let line = "{\"msg\":\"got Bowl { of: \\\"steel\\\", portions: [40, 40, 25] }\"}";
        let mut state = loaded("app.log", line, 160, 12);
        assert_eq!(labeled(&mut state), [line]);
        update(&mut state, Msg::PickClose);
        let at = cell(&state, "portions");
        click(&mut state, at);
        assert_eq!(titles(&state), ["object · 46 B", "JSON · 60 B"]);
        let cmds = act(&mut state, "view");
        load(&mut state, &cmds);
        let pretty = "Bowl {\n  of: \"steel\",\n  portions: [40, 40, 25]\n}\n";
        assert_eq!(shown(&state).0, pretty);
        // selected over several lines
        let mut state = loaded("n.rs", &format!("let b =\n{pretty}"), 80, 12);
        select(&mut state, "Bowl", "}");
        assert_eq!(titles(&state), ["object · 48 B"]);
    }

    /// An envelope with base64 in it, and as it is written out.
    const SOAP: &str = "<s:Envelope xmlns:s=\"http://x.y/s\"><s:Header/><s:Body>\
        <key>c29tZSB3b3JkcywgZW5jb2RlZA==</key></s:Body></s:Envelope>";
    const SOAP_LINES: &str = "<s:Envelope xmlns:s=\"http://x.y/s\">\n  <s:Header/>\n  <s:Body>\n    \
        <key>c29tZSB3b3JkcywgZW5jb2RlZA==</key>\n  </s:Body>\n</s:Envelope>\n";

    /// ACT-037: XML is one value, whatever is in it, and so is a string of JSON that is XML, for a click.
    #[test]
    fn xml_is_viewed_and_copied() {
        let string = SOAP.replace('"', "\\\"");
        let json = format!("{{\"n\":1,\"body\":\"{string}\"}}");
        let text = format!("sent List<Fed> {SOAP} ok\nmsg=\"{string}\"\n{json}\n");
        let mut state = loaded("app.log", &text, 200, 16);
        let quoted = format!("\"{string}\"");
        assert_eq!(labeled(&mut state), [SOAP, &quoted, &json]);
        let (xml, in_string) = (
            format!("XML · {} B", SOAP.len()),
            format!("XML in a string · {} B", quoted.len()),
        );
        assert_eq!(titles(&state)[..2], [&*xml, &*in_string]);
        update(&mut state, Msg::PickClose);

        view(&mut state, "a");
        assert_eq!(shown(&state), (SOAP_LINES, "XML · app.log:1".into()));
        let doc = state.doc.as_ref().unwrap();
        assert_eq!(doc.filetype, FileType::Text { lang: Some("XML") });
        // what is in it has a label there, and none of it is offered again
        assert_eq!(titles_labeled(&mut state), ["base64 · text, 19 B"]);
        update(&mut state, Msg::PickClose);
        let cmds = update(&mut state, Msg::Back);
        update(&mut state, loader_answer(&cmds, &text));
        assert_eq!(selected(&state).as_deref(), Some(SOAP));

        update(&mut state, Msg::PickOpen);
        typed(&mut state, "s");
        let cmds = act(&mut state, "copy pretty");
        assert_eq!(copied(&cmds), Some(SOAP_LINES));
        let size = SOAP_LINES.len();
        assert_eq!(
            state.status.take().unwrap(),
            format!("copied the XML pretty-printed, {size} B")
        );

        // the innermost first
        let at = cell(&state, "c29t");
        click(&mut state, at);
        assert_eq!(titles(&state), ["base64 · text, 19 B", &*xml]);
        update(&mut state, Msg::PickClose);
        let (_, row) = cell(&state, "{\"n\"");
        click(&mut state, (30, row));
        let around = format!("JSON · {} B", json.len());
        assert_eq!(titles(&state), [&*in_string, &*around]);
        let cmds = act(&mut state, "view");
        load(&mut state, &cmds);
        assert_eq!(shown(&state).0, SOAP_LINES);
    }

    /// A page is XML all over: only a click and a selection find it there, in a fence too, and what is in it keeps
    /// its label.
    #[test]
    fn xml_in_html_has_no_label() {
        let xml = format!("XML · {} B", SOAP.len());
        for (path, text) in [
            ("a.html", format!("{SOAP}\n")),
            ("a.md", format!("# A\n\n```html\n{SOAP}\n```\n")),
        ] {
            let mut state = loaded(path, &text, 160, 16);
            assert_eq!(titles_labeled(&mut state), ["base64 · text, 19 B"]);
            update(&mut state, Msg::PickClose);
            let at = cell(&state, "Header");
            click(&mut state, at);
            assert_eq!(titles(&state), [&*xml], "{path}");
            update(&mut state, Msg::PickClose);
            select(&mut state, "<s:Env", "</s:Envelope>");
            assert_eq!(titles(&state), [&*xml], "{path}");
        }
        // any other fence has one, and so has a file of XML; over several lines all of it is selected
        for (path, text) in [
            ("a.md", format!("```\n{SOAP}\n```\n\n```html\n<p>\n```\n")),
            ("a.xml", format!("{SOAP}\n")),
        ] {
            let mut state = loaded(path, &text, 160, 16);
            assert_eq!(titles_labeled(&mut state), [&*xml], "{path}");
        }
        let mut state = loaded("a.xml", SOAP_LINES, 160, 16);
        select(&mut state, "<s:Env", "</s:Envelope>");
        let size = SOAP_LINES.trim().len();
        assert_eq!(titles(&state), [format!("XML · {size} B")]);
    }

    /// A file or a fence of XML on a few long lines has one label for all of it, and what is in it has labels in the
    /// view.
    #[test]
    fn dense_xml_is_one_target() {
        let row = format!("<g>{}</g>", "<use x='1'/>".repeat(16));
        let key = "<key>c29tZSB3b3JkcywgZW5jb2RlZA==</key>";
        let xml = format!("<?xml version='1.0'?>\n<svg>{row}\n{key}{row}</svg>");
        let title = |len: usize| format!("XML · {len} B");
        let row_title = title(row.len());
        let pretty = "<?xml version='1.0'?>\n<svg>\n  <g>\n    <use x='1'/>\n";

        let text = format!("{xml}\n");
        let mut state = loaded("a.xml", &text, 240, 50);
        assert_eq!(labeled(&mut state), [&*text]);
        let whole = title(text.len());
        assert_eq!(titles(&state), [&*whole]);
        update(&mut state, Msg::PickClose);
        // the innermost first
        let at = cell(&state, "c29t");
        click(&mut state, at);
        assert_eq!(titles(&state), ["base64 · text, 19 B", &*whole]);
        update(&mut state, Msg::PickClose);
        let at = cell(&state, "<use");
        click(&mut state, at);
        assert_eq!(titles(&state), [&*row_title, &*whole]);
        update(&mut state, Msg::PickClose);

        view(&mut state, "a");
        assert_eq!(shown(&state).1, "XML · a.xml");
        assert!(shown(&state).0.starts_with(pretty), "{}", shown(&state).0);
        assert_eq!(titles_labeled(&mut state), ["base64 · text, 19 B"]);
        update(&mut state, Msg::PickClose);
        // nothing of the file is selected on the way back, which would be all of it
        update(&mut state, Msg::Back);
        assert_eq!(selected(&state), None);

        // a root on a line of its own is offered once
        let line = format!("<?xml version='1.0'?>\n<svg>{row}</svg>\n");
        let mut state = loaded("a.xml", &line, 240, 20);
        assert_eq!(titles_labeled(&mut state), [title(line.len())]);
        update(&mut state, Msg::PickClose);
        let at = cell(&state, "<svg>");
        click(&mut state, at);
        assert_eq!(titles(&state), [title(line.len())]);

        // in a fence, and selected back from its view; a quoted one, and one in HTML, are none
        let note = format!(
            "at {{\"id\":7,\"n\":[1]}}\n\n```svg\n{xml}\n```\n\n```html\n{xml}\n```\n\n> ```xml\n> {}\n> ```\n",
            xml.replace('\n', "\n> ")
        );
        let mut state = loaded("n.md", &note, 260, 40);
        let found = labeled(&mut state);
        assert_eq!(found[..2], ["{\"id\":7,\"n\":[1]}", &xml]);
        assert!(found[2..].iter().all(|t| *t != xml), "{found:?}");
        view(&mut state, "s");
        assert_eq!(shown(&state).1, "XML · n.md:4");
        update(&mut state, Msg::Back);
        assert_eq!(selected(&state).as_deref(), Some(&*xml));
    }

    /// What is encoded and holds XML shows it written out at once, and copies it so.
    #[test]
    fn encoded_xml_is_viewed_and_copied() {
        let base64 = to_base64(SOAP.as_bytes());
        let text = format!("SAMLResponse={}&RelayState=7\n", base64.replace('=', "%3D"));
        let mut state = loaded("app.log", &text, 200, 16);
        let title = format!("base64 · XML, {} B", SOAP.len());
        assert_eq!(titles_labeled(&mut state), [title]);
        typed(&mut state, "a");
        let cmds = act(&mut state, "copy pretty");
        assert_eq!(copied(&cmds), Some(SOAP_LINES));
        let status = state.status.take().unwrap();
        assert!(status.starts_with("copied the XML pretty"), "{status}");
        view(&mut state, "a");
        assert_eq!(shown(&state).0, SOAP_LINES);
        let doc = state.doc.as_ref().unwrap();
        assert_eq!(doc.filetype, FileType::Text { lang: Some("XML") });
    }

    /// Nothing of a derived document's is the file's: not its watch, its gutter or its check as it
    /// comes back. Picked again it is the one made before.
    #[test]
    fn a_derived_document_has_no_file() {
        let mut state = loaded("app.log", LOG, 80, 12);
        update(&mut state, Msg::PickOpen);
        typed(&mut state, "a");
        let cmds = act(&mut state, "view");
        let made = loader_answer(&cmds, "{\n  \"a\": 1\n}\n");
        let cmds = update(&mut state, made);
        let file = |c: &Cmd| matches!(c, Cmd::Watch { .. } | Cmd::RunGit { .. });
        assert!(!cmds.iter().any(file), "{cmds:?}");
        let generation = state.doc.as_ref().unwrap().generation;

        let back = update(&mut state, Msg::Back);
        // the log's own check
        assert!(back.iter().any(|c| matches!(c, Cmd::LoadDoc { .. })));
        update(&mut state, doc_loaded("app.log", LOG));
        let cmds = update(&mut state, Msg::Forward);
        assert!(!cmds.iter().any(|c| matches!(c, Cmd::LoadDoc { .. })));
        assert!(!state.loading());
        assert_eq!(state.doc.as_ref().unwrap().generation, generation);

        update(&mut state, Msg::Back);
        update(&mut state, doc_loaded("app.log", LOG));
        update(&mut state, Msg::PickOpen);
        typed(&mut state, "a");
        let cmds = act(&mut state, "view");
        assert!(!cmds.iter().any(|c| matches!(c, Cmd::LoadDoc { .. })));
        assert_eq!(state.doc.as_ref().unwrap().generation, generation);
        // it's in the history as a followed link is
        update(&mut state, Msg::Back);
        assert_eq!(shown(&state).0, LOG);
    }

    /// `e` edits the file at the line the JSON is on, from a view of a view too, and `r` makes the
    /// view again from what the file holds by then.
    #[test]
    fn e_edits_the_origin_and_r_makes_it_again() {
        let dir = std::env::temp_dir().join(format!("ada-picker-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("app.log");
        let log = "one\ntwo {\"a\":\"{\\\"b\\\":[1,2]}\"}\n";
        std::fs::write(&path, log).unwrap();
        let name = path.to_str().unwrap();
        let mut state = loaded(name, log, 60, 12);
        view(&mut state, "a");
        assert_eq!(shown(&state).1, "JSON · app.log:2");
        view(&mut state, "a");
        assert_eq!(
            shown(&state),
            (
                "{\n  \"b\": [\n    1,\n    2\n  ]\n}\n",
                "JSON · JSON · app.log:2:2".into()
            )
        );
        let edit = Cmd::SpawnEditor {
            file: path.clone(),
            line: 2,
        };
        assert_eq!(update(&mut state, Msg::Edit), [edit]);

        // what comes after it changes nothing
        std::fs::write(&path, format!("{log}three\n")).unwrap();
        let cmds = update(&mut state, Msg::Reload);
        load(&mut state, &cmds);
        assert_eq!(state.status.as_deref(), Some("reloaded"));
        std::fs::write(&path, format!("zero\n{log}")).unwrap();
        let cmds = update(&mut state, Msg::Reload);
        load(&mut state, &cmds);
        assert_eq!(
            state.status.as_deref(),
            Some("app.log changed since: the JSON at line 2 isn't there")
        );
        assert!(!state.loading());
        std::fs::remove_file(&path).unwrap();
        let cmds = update(&mut state, Msg::Reload);
        load(&mut state, &cmds);
        assert!(state.status.as_deref().unwrap().starts_with(name));
        std::fs::remove_dir(&dir).unwrap();

        let mut state = loaded("-", LOG, 60, 12);
        view(&mut state, "a");
        update(&mut state, Msg::Edit);
        assert_eq!(state.status.as_deref(), Some("stdin can't be edited"));
    }

    #[test]
    fn the_copies() {
        let line = "x \"{\\\"a\\\": [1, 2]}\" y\n";
        let mut state = loaded("a.log", line, 60, 12);
        let mut copy = |what: &str| {
            update(&mut state, Msg::PickOpen);
            typed(&mut state, "a");
            let cmds = act(&mut state, what);
            assert_eq!(state.picking(), Picking::Closed);
            (copied(&cmds).unwrap().to_owned(), state.status.take())
        };
        assert_eq!(copy("copy as").0, "\"{\\\"a\\\": [1, 2]}\"");
        assert_eq!(
            copy("copy pretty").0,
            "{\n  \"a\": [\n    1,\n    2\n  ]\n}\n"
        );
        let (text, status) = copy("copy minified");
        assert_eq!(text, "{\"a\":[1,2]}");
        assert_eq!(status.as_deref(), Some("copied the JSON minified, 11 B"));
    }

    /// A value that wraps over many rows, or runs out of sight sideways, is found whole, its label
    /// where it first shows.
    #[test]
    fn json_longer_than_the_screen() {
        let items: Vec<String> = (0..200).map(|i| format!("\"item {i}\"")).collect();
        let json = format!("[{}]", items.join(","));
        let text = format!("first\nsome words {json}\nlast\n");
        let mut state = loaded("a.log", &text, 40, 10);
        assert_eq!(labeled(&mut state), [json.as_str()]);
        assert_eq!(cell(&state, "words a"), (8, 1));
        update(&mut state, Msg::PickClose);
        // with its start and its end off the screen
        let by = ScrollBy::Rows(20);
        update(&mut state, Msg::Scroll { by });
        assert_eq!(labeled(&mut state), [json.as_str()]);
        update(&mut state, Msg::PickClose);
        update(&mut state, Msg::Scroll { by: ScrollBy::Top });
        update(&mut state, Msg::ToggleCodeWrap);
        update(&mut state, Msg::ScrollCodeX { by: 104 });
        assert_eq!(labeled(&mut state), [json.as_str()]);
        let target = &state.picker.as_ref().unwrap().targets[0];
        assert_eq!(target.cells.len(), 1);
        // and none once it is out of sight
        update(&mut state, Msg::PickClose);
        let text = format!("{{\"a\":1}} {}\n", "x ".repeat(200));
        let mut state = loaded("a.log", &text, 40, 10);
        update(&mut state, Msg::ToggleCodeWrap);
        assert_eq!(labeled(&mut state).len(), 1);
        update(&mut state, Msg::PickClose);
        update(&mut state, Msg::ScrollCodeX { by: 16 });
        assert_eq!(labeled(&mut state), Vec::<String>::new());
        assert_eq!(
            state.status.as_deref(),
            Some("no JSON or encoded data on screen")
        );
    }

    /// A long line of many values, its first bracket never closed, costs what shows of it: 8 MB took
    /// 6 s, each value's line counted from the line's start.
    #[test]
    fn a_long_line_of_many_values_is_quick() {
        // scaled to the build: CI's runners take over 2 s for all of it unoptimized
        let n = if cfg!(debug_assertions) {
            62_500
        } else {
            500_000
        };
        let text = format!("[{}\n", "{\"a\":1},".repeat(n));
        let colored = format!("\x1b[1m[\x1b[0m{}\n", "{\"a\":1},".repeat(n));
        let hashes = format!("{}\n", "9d552f3 ".repeat(2 * n));
        for (path, text) in [("a.log", text), ("-", colored), ("b.log", hashes)] {
            let mut state = loaded(path, &text, 80, 24);
            let doc_gen = state.doc.as_ref().unwrap().generation;
            update(&mut state, Msg::InRepo { doc_gen });
            update(
                &mut state,
                Msg::Scroll {
                    by: ScrollBy::Bottom,
                },
            );
            let start = std::time::Instant::now();
            assert!(labeled(&mut state).len() > 100);
            assert!(start.elapsed().as_secs() < 2, "{:?}", start.elapsed());
        }
    }

    /// What is beside JSON is found without looking in it, and is what looking in all of the line
    /// finds there.
    #[test]
    fn what_is_beside_json() {
        let json = format!("{{\"a\":\"{DER}\",\"b\":\"9d552f3\"}}");
        let line = format!(
            "é {DER}{json}9d552f3{json}{JWT} commit {json} 30:11:02:01:05:04:0c:ff {json}-9d552f3 \
             d75288fde2a0da850cd6834934cd9cba8cefc04d \"{{\\\"a\\\":1}}\"{DER}\n"
        );
        let mut state = loaded("a.log", &line, 80, 24);
        let doc_gen = state.doc.as_ref().unwrap().generation;
        update(&mut state, Msg::InRepo { doc_gen });
        let kind = Kind::of(state.doc.as_ref().unwrap());
        let beside = targets_in(kind, &line, For::Labels, &Room::default());
        let mut all = targets_in(kind, &line, For::Click, &Room::default());
        assert_eq!(all.len(), beside.len() + 8, "two in each of four values");
        let values: Vec<_> = json::find(&line).into_iter().map(|f| f.range).collect();
        all.retain(|is| {
            let range = is.what.range();
            let inside = |v: &Range<usize>| v.start < range.start && range.end < v.end;
            !values.iter().any(inside)
        });
        assert_eq!(all, beside);
    }

    /// A colored pipe's lines are found where they are held, the last without a line's end too.
    #[test]
    fn targets_far_down_a_colored_pipe() {
        let line = |i: usize| format!("\x1b[32m{i}\x1b[0m got {{\"n\":{i},\"m\":[]}}");
        let text = (1..=200).map(line).collect::<Vec<_>>().join("\n");
        let mut state = loaded("-", &text, 60, 11);
        let by = ScrollBy::Bottom;
        update(&mut state, Msg::Scroll { by });
        let found = labeled(&mut state);
        assert_eq!(found.last().unwrap(), "{\"n\":200,\"m\":[]}");
        let picker = state.picker.as_ref().unwrap();
        let lines: Vec<u32> = picker.targets.iter().map(|t| t.span.line()).collect();
        assert!(lines.len() > 5 && lines.is_sorted(), "{lines:?}");
        for (line, text) in lines.iter().zip(&found) {
            assert_eq!(*text, format!("{{\"n\":{line},\"m\":[]}}"));
        }
    }

    /// Tabs, a `\r\n`, and a pipe's escapes show otherwise than they are written: what is picked is
    /// where the text has it.
    #[test]
    fn spans_are_of_the_text_as_held() {
        let mut state = loaded("a.tsv.log", "a\tb\t{\"x\":1}\tc\r\nd\r\n", 60, 10);
        assert_eq!(labeled(&mut state), ["{\"x\":1}"]);

        let line = "\x1b[2m12:00\x1b[0m \x1b[32mINFO\x1b[0m";
        let json = "{\"x\":\x1b[33m1\x1b[0m,\"y\":\"é\"}";
        let text = format!("{line} up\n{line} \x1b[1m{json}\x1b[0m {{\"z\":2}}\n");
        let mut state = loaded("-", &text, 60, 10);
        assert_eq!(state.doc.as_ref().unwrap().filetype, FileType::ANSI);
        assert_eq!(labeled(&mut state), [json, "{\"z\":2}"]);
        typed(&mut state, "a");
        let cmds = act(&mut state, "copy as");
        assert_eq!(copied(&cmds), Some("{\"x\":1,\"y\":\"é\"}"));
    }

    /// In a note: in a paragraph, a code span, a block in a list and a table's cell, but not where
    /// the source says it otherwise.
    #[test]
    fn json_in_a_note() {
        let note = "# {\"h\":1}\n\nSome {\"p\": 1} and `{\"c\":1}` words\n\n\
            - item\n\n  ```\n  {\"b\":1}\n  ```\n\n\
            > ```json\n> {\"q\":1}\n> ```\n\n\
            | a | b |\n|---|---|\n| {\"t\":1} | {\"e\":\"\\|\"} |\n\n{\"two\":\n1}\n";
        let mut state = loaded("n.md", note, 60, 40);
        let found = labeled(&mut state);
        let keys: Vec<&str> = found.iter().map(|f| &f[2..3]).collect();
        assert_eq!(keys, ["h", "p", "c", "b", "q", "t"]);
        let picker = state.picker.as_ref().unwrap();
        let lines: Vec<u32> = picker.targets.iter().map(|t| t.span.line()).collect();
        assert_eq!(lines, [1, 3, 3, 8, 12, 17]);
        typed(&mut state, "d");
        let cmds = act(&mut state, "view");
        load(&mut state, &cmds);
        assert_eq!(shown(&state).1, "JSON · n.md:3");
    }

    #[test]
    fn a_click_opens_the_menu_there() {
        let line = "got {\"n\":1,\"body\":\"{\\\"a\\\":1}\"} ok\n";
        let mut state = loaded("a.log", line, 60, 20);
        let at = |state: &mut State, needle: &str| {
            let (col, row) = cell(state, needle);
            click(state, (col, row));
            let titles = titles(state);
            assert_eq!(state.picking() == Picking::Menu, !titles.is_empty());
            update(state, Msg::PickClose);
            titles
        };
        assert_eq!(at(&mut state, "\"n\""), ["JSON · 26 B"]);
        assert_eq!(
            at(&mut state, "a\\\""),
            ["JSON in a string · 11 B", "JSON · 26 B"]
        );
        assert_eq!(at(&mut state, "got"), Vec::<String>::new());
        assert_eq!(state.status, None, "a click on nothing says nothing");
        // under the document, and on the status bar
        for row in [5, 19, 40] {
            click(&mut state, (6, row));
            assert_eq!(state.picking(), Picking::Closed);
        }

        // a click takes an action, on a title nothing, and off the menu closes it
        let (col, row) = cell(&state, "a\\\"");
        click(&mut state, (col, row));
        let (x, y) = cell(&state, "JSON in a string");
        update(&mut state, Msg::PickClick { col: x, row: y });
        assert_eq!(state.picking(), Picking::Menu);
        let (x, y) = cell(&state, "copy minified");
        let cmds = update(&mut state, Msg::PickClick { col: x, row: y });
        assert_eq!(copied(&cmds), Some("{\"a\":1}"));
        click(&mut state, (col, row));
        update(&mut state, Msg::PickClick { col: 59, row: 18 });
        assert_eq!(state.picking(), Picking::Closed);
        // and on a labeled value opens its menu
        update(&mut state, Msg::PickOpen);
        update(&mut state, Msg::PickClick { col, row });
        assert_eq!(titles(&state), ["JSON · 26 B"]);
    }

    /// The other things a left click does come first: a double click selects a word, through the
    /// menu its first click opened; a click with text selected clears that; and one on a link
    /// follows it.
    #[test]
    fn a_click_that_selects_or_follows_leaves_no_menu() {
        let mut state = loaded("a.log", "got {\"name\":1} ok\n", 60, 20);
        let (col, row) = cell(&state, "name");
        click(&mut state, (col, row));
        assert_eq!(state.picking(), Picking::Menu);
        update(&mut state, Msg::Press { col, row, count: 2 });
        update(&mut state, Msg::Release);
        assert_eq!(state.picking(), Picking::Closed);
        let cmds = update(&mut state, Msg::Yank);
        assert_eq!(copied(&cmds), Some("name"));
        // `y` let go of the selection
        update(&mut state, Msg::Press { col, row, count: 2 });
        update(&mut state, Msg::Release);
        click(&mut state, (col, row));
        assert_eq!(
            (state.picking(), state.selection.is_none()),
            (Picking::Closed, true)
        );
        click(&mut state, (col, row));
        assert_eq!(state.picking(), Picking::Menu);

        let note = "# T\n\n[{\"a\":1}](#t) and {\"b\":1}\n";
        let mut state = loaded("n.md", note, 60, 20);
        let at = cell(&state, "{\"a\"");
        click(&mut state, at);
        assert_eq!(state.picking(), Picking::Closed);
        assert_eq!(state.back.len(), 1, "the link is followed");
        let at = cell(&state, "{\"b\"");
        click(&mut state, at);
        assert_eq!(titles(&state), ["JSON · 7 B"]);
    }

    /// Selected text covers what no unit holds: a value written over several lines.
    #[test]
    fn a_selection_is_looked_in() {
        for (path, end) in [("a.log", "\n"), ("b.log", "\r\n")] {
            let text = ["request: {", "  \"a\": 1", "} done", "next"].join(end);
            let mut state = loaded(path, &text, 60, 20);
            assert_eq!(labeled(&mut state), Vec::<String>::new());
            let select = |state: &mut State, from: (u16, u16), to: (u16, u16)| {
                let (col, row) = from;
                update(state, Msg::Press { col, row, count: 1 });
                update(
                    state,
                    Msg::Drag {
                        col: to.0,
                        row: to.1,
                    },
                );
                update(state, Msg::Release);
            };
            let (from, to) = (cell(&state, "request"), cell(&state, "done"));
            select(&mut state, from, to);
            update(&mut state, Msg::PickOpen);
            assert_eq!(state.picking(), Picking::Menu);
            let cmds = act(&mut state, "copy minified");
            assert_eq!(copied(&cmds), Some("{\"a\":1}"));
            // it is still selected
            update(&mut state, Msg::PickOpen);
            let cmds = act(&mut state, "view");
            load(&mut state, &cmds);
            assert_eq!(shown(&state).0, "{\n  \"a\": 1\n}\n");
            update(&mut state, Msg::Back);
            // the file, read to check the document that came back, says the same
            update(&mut state, doc_loaded(path, &text));
            let at = cell(&state, "next");
            select(&mut state, at, (at.0 + 2, at.1));
            update(&mut state, Msg::PickOpen);
            assert_eq!(
                state.status.as_deref(),
                Some("no JSON or encoded data in the selection")
            );
        }
    }

    /// Lines that come while the picker is open don't move what it labels; closed, the view is back
    /// at the end it follows.
    #[test]
    fn a_followed_input_holds_still() {
        let line = |i: usize| format!("{i} {{\"a\":{i}}}\n");
        let mut text: String = (0..30).map(line).collect();
        let mut state = loaded("-", &text, 40, 10);
        update(&mut state, Msg::Tail);
        let top = state.scroll;
        assert!(top > 0 && state.following);
        let mut more = |state: &mut State| {
            let from = text.len();
            text.push_str(&line(99));
            let appended = Msg::Appended {
                path: Source::Stdin,
                from: from as u64,
                more: Tail {
                    text: text.as_str().into(),
                    from,
                },
            };
            update(state, appended);
        };
        update(&mut state, Msg::PickOpen);
        more(&mut state);
        more(&mut state);
        assert_eq!((state.scroll, state.picking()), (top, Picking::Labels));
        update(&mut state, Msg::PickClose);
        assert_eq!((state.scroll, state.following), (top + 2, true));
        // viewing leaves the place it was picked at
        update(&mut state, Msg::PickOpen);
        more(&mut state);
        typed(&mut state, "a");
        let cmds = act(&mut state, "view");
        load(&mut state, &cmds);
        update(&mut state, Msg::Back);
        assert_eq!(state.scroll, top + 2);
    }

    #[test]
    fn a_size_is_said_in_bytes_kilobytes_and_tenths_of_a_megabyte() {
        const MB: usize = 1 << 20;
        for (bytes, said) in [
            (1023, "1023 B"),
            (1025, "2 KB"),
            (MB, "1.0 MB"),
            (MB + MB / 2, "1.5 MB"),
            (2 * MB - 1, "2.0 MB"),
            (83 * MB + MB / 4 + 1, "83.3 MB"),
        ] {
            assert_eq!(size(bytes), said);
        }
    }

    #[test]
    fn labels_tell_a_full_screen_apart() {
        for n in [1, 9, 10, 81, 82, MOST] {
            let mut all: Vec<String> = labels(n).collect();
            assert_eq!(all.len(), n);
            assert!(all.iter().all(|l| l.len() == all[0].len()));
            all.sort();
            all.dedup();
            assert_eq!(all.len(), n);
        }
        let text: String = (0..12).map(|i| format!("{{\"a\":{i}}}\n")).collect();
        let mut state = loaded("a.log", &text, 40, 20);
        labeled(&mut state);
        typed(&mut state, "s");
        // those it can still be keep a letter, the others none
        let screen = frame(&state);
        assert!(screen[0].contains("{\"a\":0}"), "{screen:#?}");
        assert!(screen[9].contains("a\"a\":9}"), "{screen:#?}");
        update(&mut state, Msg::PickErase);
        assert!(frame(&state)[0].contains("aaa\":0}"));
        typed(&mut state, "sd");
        let cmds = act(&mut state, "copy as");
        assert_eq!(copied(&cmds), Some("{\"a\":11}"));
    }

    /// The rest of the screen is dimmed, and whatever else happens leaves no picker behind that
    /// points at what isn't there.
    #[test]
    fn what_the_picker_covers_and_what_closes_it() {
        let mut state = loaded("app.log", LOG, 80, 12);
        update(&mut state, Msg::PickOpen);
        let mut grid = Grid::empty(Rect::new(0, 0, 80, 12));
        crate::ui::view(&state, &mut grid);
        let dimmed = |x: u16, y: u16| grid[(x, y)].modifier().contains(Modifier::DIM);
        let (x, y) = cell(&state, "\"id\"");
        assert!(dimmed(x - 4, y) && !dimmed(x, y) && dimmed(x, 0) && dimmed(x, 8));

        // laid out again, it labels what is on screen then
        let size = Size { w: 30, h: 12 };
        update(&mut state, Msg::Resize { size });
        assert_eq!(state.picking(), Picking::Labels);
        frame(&state);
        typed(&mut state, "a");
        let size = Size { w: 5, h: 2 };
        update(&mut state, Msg::Resize { size });
        assert_eq!(state.picking(), Picking::Closed);
        let size = Size { w: 80, h: 12 };
        update(&mut state, Msg::Resize { size });

        for msg in [
            Msg::Scroll { by: ScrollBy::Top },
            Msg::Help,
            Msg::HelpClose,
            Msg::Cancel,
        ] {
            update(&mut state, Msg::PickOpen);
            update(&mut state, msg);
            assert_eq!(state.picking(), Picking::Closed);
        }
        // with a popup open there is nothing to pick
        state.quit = false;
        update(&mut state, Msg::OpenOutline);
        update(&mut state, Msg::PickOpen);
        assert_eq!(state.picking(), Picking::Closed);
        update(&mut state, Msg::OutlineClose);
        // another text under it
        update(&mut state, Msg::PickOpen);
        update(&mut state, doc_loaded("app.log", "gone\n"));
        assert_eq!(state.picking(), Picking::Closed);
    }

    /// ACT-005: which words are hashes.
    #[test]
    fn hashes_are_words_of_their_own() {
        let full = "0123456789012345678901234567890123456789";
        for (text, found) in [
            ("fixed in 9d552f3.", vec!["9d552f3"]),
            (
                "`6bf8f4f`..28a0133b, (abc1234)",
                vec!["6bf8f4f", "28a0133b", "abc1234"],
            ),
            // a number or a word, but where it can only be a hash
            ("1234567 defaced 20261221", vec![]),
            ("commit 1234567", vec!["1234567"]),
            (full, vec![full]),
            // too short, too long, another case, a part of a longer word
            (
                "9d552f 0123456789abcdef0123456789abcdef012345678 9D552F3",
                vec![],
            ),
            ("x9d552f3 9d552f3_ 0x9d552f3", vec![]),
            // beside a mark or a script that isn't ASCII, which has no blanks between words (ACT-014)
            (
                "“9d552f3” 6bf8f4f… →28a0133—abc1234",
                vec!["9d552f3", "6bf8f4f", "28a0133", "abc1234"],
            ),
            ("提交9d552f3修复", vec!["9d552f3"]),
            // `git describe`'s names (ACT-014)
            (
                "v1.2-3-g9d552f3 v1.2-rc1-0-g6bf8f4f-dirty ada-1.4.0-12-g1234567.tar.gz",
                vec!["9d552f3", "6bf8f4f", "1234567"],
            ),
            (
                "g9d552f3 -g9d552f3 3-g9d552f3 v1-x3-g9d552f3 v1-3-9d552f3",
                vec![],
            ),
            // an id, a color, a file's name
            (
                "550e8400-e29b-41d4-a716-44665544000a #9d552f3a a-9d552f3.rs",
                vec![],
            ),
            ("- 9d552f3 - 6bf8f4f-", vec!["9d552f3", "6bf8f4f"]),
            // an object's of Java's, but not a version's (ACT-041)
            (
                "a.Bowl@1b6d3586[x=1] Bowl@5e91993f{x=1} actions/checkout@9d552f3 @6bf8f4f[1]",
                vec!["9d552f3", "6bf8f4f"],
            ),
            // after an escape, whose letter is none of it (ACT-012)
            (
                "\"fixes:\\n9d552f3\\t6bf8f4f\\r\\n28a0133\"",
                vec!["9d552f3", "6bf8f4f", "28a0133"],
            ),
            ("", vec![]),
        ] {
            let words: Vec<&str> = hashes(text).map(|w| &text[w.range().clone()]).collect();
            assert_eq!(words, found, "{text}");
        }
    }

    /// ACT-005: a hash in a repository is labeled beside the JSON, and its commit shown as a diff
    /// whose paths are links, from the top of the commit's worktree.
    #[test]
    fn a_hash_shows_its_commit() {
        let text = "9d552f3 got {\"id\":7,\"sha\":\"6bf8f4f\"}\nand 28a0133 too\n";
        let mut state = loaded("log/app.log", text, 80, 12);
        assert_eq!(labeled(&mut state).len(), 1, "in no repository");
        update(&mut state, Msg::PickClose);
        let doc_gen = state.doc.as_ref().unwrap().generation;
        update(&mut state, Msg::InRepo { doc_gen });
        assert_eq!(
            labeled(&mut state),
            ["9d552f3", "{\"id\":7,\"sha\":\"6bf8f4f\"}", "28a0133"]
        );
        typed(&mut state, "d");
        let screen = frame(&state).join("\n");
        for line in ["commit 28a0133", "show the commit", "copy the hash"] {
            assert!(screen.contains(line), "{screen}");
        }
        let cmds = act(&mut state, "copy");
        assert_eq!(copied(&cmds), Some("28a0133"));
        assert_eq!(state.status.as_deref(), Some("copied 28a0133"));

        update(&mut state, Msg::PickOpen);
        typed(&mut state, "a");
        let cmds = act(&mut state, "show");
        let diff = "commit 9d552f3f8e79\n\n    fix\n\ndiff --git a/log/x.rs b/log/x.rs\n\
            --- a/log/x.rs\n+++ b/log/x.rs\n@@ -1 +1 @@\n-a\n+b\n";
        let made = loader_answer(&cmds, diff);
        let cmds = update(&mut state, made);
        assert_eq!(shown(&state), (diff, "commit · app.log:1".into()));
        assert_eq!(state.doc.as_ref().unwrap().filetype, FileType::DIFF);
        let resolve = cmds.iter().find_map(|c| match c {
            Cmd::ResolveLinks { commit, .. } => Some(commit.clone()),
            _ => None,
        });
        assert_eq!(resolve, Some(Some("9d552f3f8e79".into())));
        let repo = cmds.iter().find_map(|c| match c {
            Cmd::FindRepo { file, .. } => Some(file.clone()),
            _ => None,
        });
        assert_eq!(repo, Some(Some("log/app.log".into())));
        update(&mut state, Msg::Back);
        assert_eq!(shown(&state).0, text);
    }

    /// A click on a hash inside JSON offers both, the hash first; a selection its first hash
    /// when it holds no JSON.
    #[test]
    fn a_hash_clicked_or_selected() {
        let text = "sha {\"id\":7,\"sha\":\"6bf8f4f\"} 6bf8f4f\nat 28a0133 too\n";
        let mut state = loaded("app.log", text, 80, 12);
        let doc_gen = state.doc.as_ref().unwrap().generation;
        update(&mut state, Msg::InRepo { doc_gen });
        for (needle, found) in [
            ("6bf8f4f\"", vec!["commit 6bf8f4f", "JSON · 24 B"]),
            ("id", vec!["JSON · 24 B"]),
            ("6bf8f4f ", vec!["commit 6bf8f4f"]),
            ("too", vec![]),
        ] {
            let at = cell(&state, needle);
            click(&mut state, at);
            assert_eq!(titles(&state), found, "{needle}");
            update(&mut state, Msg::PickClose);
        }
        let (col, row) = cell(&state, "at 28a");
        update(&mut state, Msg::Press { col, row, count: 1 });
        update(&mut state, Msg::Drag { col: col + 12, row });
        update(&mut state, Msg::Release);
        update(&mut state, Msg::PickOpen);
        assert_eq!(titles(&state), ["commit 28a0133"]);

        // the hashes of a diff's files are no commits'
        let diff = "commit 9d552f3\n\ndiff --git a/x b/x\nindex 6bf8f4f..28a0133 100644\n";
        let mut state = loaded("x.diff", diff, 80, 12);
        let doc_gen = state.doc.as_ref().unwrap().generation;
        update(&mut state, Msg::InRepo { doc_gen });
        assert_eq!(labeled(&mut state), ["9d552f3"]);
    }

    /// The titles of the picker's targets.
    fn titles(state: &State) -> Vec<String> {
        let picker = state.picker.as_ref();
        (picker.into_iter().flat_map(|p| &p.targets))
            .map(Target::title)
            .collect()
    }

    /// ACT-007: encoded data is labeled beside the JSON, and what it holds shown as a document.
    #[test]
    fn encoded_data_is_viewed_and_copied() {
        let xml = "PHNhbWw+PGlkPjc8L2lkPjwvc2FtbD4=";
        let json = "eyJhIjoxLCJiIjpbMSwyXX0=";
        let text = format!("got {xml} and {{\"b\":\"{json}\"}}\ntoken {JWT}\nid {json} {DER}\n");
        let mut state = loaded("app.log", &text, 160, 24);
        let nested = format!("{{\"b\":\"{json}\"}}");
        assert_eq!(labeled(&mut state), [xml, &nested, JWT, json, DER]);
        assert_eq!(
            titles(&state),
            [
                "base64 · XML, 23 B",
                "JSON · 32 B",
                "JWT · 61 B",
                "base64 · JSON, 17 B",
                "base64 · ASN.1, 19 B"
            ]
        );
        update(&mut state, Msg::PickClose);

        let mut shows = |label: &str| {
            view(&mut state, label);
            let doc = state.doc.as_ref().unwrap();
            let (made, name) = shown(&state);
            let out = (made.to_owned(), name, doc.filetype);
            update(&mut state, Msg::Back);
            update(&mut state, doc_loaded("app.log", &text));
            out
        };
        let json_type = FileType::Text { lang: Some("JSON") };
        let (decoded, name, filetype) = shows("a");
        assert_eq!(decoded, "<saml>\n  <id>7</id>\n</saml>\n");
        assert_eq!(name, "text · app.log:1");
        // not what its origin's name says
        assert_eq!(filetype, FileType::Text { lang: Some("XML") });
        let (decoded, name, filetype) = shows("d");
        assert!(decoded.starts_with("{\n  \"alg\": \"HS256\""), "{decoded}");
        assert_eq!((&*name, filetype), ("JWT · app.log:2", json_type));
        let (decoded, _, filetype) = shows("f");
        assert_eq!(
            decoded,
            "{\n  \"a\": 1,\n  \"b\": [\n    1,\n    2\n  ]\n}\n"
        );
        assert_eq!(filetype, json_type);

        let mut copies = |label: &str, what: &str| {
            update(&mut state, Msg::PickOpen);
            typed(&mut state, label);
            let cmds = act(&mut state, what);
            (
                copied(&cmds).unwrap().to_owned(),
                state.status.take().unwrap(),
            )
        };
        let (text, status) = copies("a", "copy decoded");
        assert_eq!(text, "<saml><id>7</id></saml>");
        assert_eq!(status, "copied the base64 decoded, 23 B");
        let (text, status) = copies("d", "copy its");
        assert!(text.contains("\"name\": \"Ada\""), "{text}");
        assert_eq!(
            status,
            format!("copied the JWT's header and payload, {} B", text.len())
        );
        let (text, status) = copies("g", "copy as");
        assert_eq!(
            (&*text, &*status),
            (DER, "copied the base64 as written, 28 B")
        );

        // inside JSON, where it's pointed at
        let at = cell(&state, json);
        click(&mut state, at);
        assert_eq!(titles(&state), ["base64 · JSON, 17 B", "JSON · 32 B"]);
    }

    /// ACT-034: what is compressed is shown and copied inflated, by its kind, and so is Helm's release, base64 twice
    /// over in a Kubernetes secret.
    #[test]
    fn compressed_data_is_viewed_and_copied() {
        let release = gzipped("{\"name\":\"feeder\",\"version\":3}");
        let twice = to_base64(release.as_bytes());
        let bytes = to_base64(&gzip_of(&[0xff; 40]));
        let text = format!("release: {twice}\nlog {}\nraw {bytes}\n", gzipped("a\nb\n"));
        let mut state = loaded("app.log", &text, 200, 24);
        labeled(&mut state);
        assert_eq!(
            titles(&state),
            [
                "base64 of base64 of gzip · JSON, 29 B",
                "base64 of gzip · text, 4 B",
                "base64 of gzip · 40 B",
            ]
        );
        typed(&mut state, "s");
        let cmds = act(&mut state, "copy decoded");
        assert_eq!(copied(&cmds), Some("a\nb\n"));
        assert_eq!(
            state.status.take().unwrap(),
            "copied the base64 decoded, 4 B"
        );

        labeled(&mut state);
        typed(&mut state, "a");
        let cmds = act(&mut state, "copy decoded");
        assert_eq!(copied(&cmds), Some("{\"name\":\"feeder\",\"version\":3}"));
        view(&mut state, "a");
        assert_eq!(
            shown(&state).0,
            "{\n  \"name\": \"feeder\",\n  \"version\": 3\n}\n"
        );
    }

    /// The labels of the open menu.
    fn choices(state: &State) -> Vec<&'static str> {
        let menu = state.picker.as_ref().and_then(|p| p.menu.as_ref());
        let choices = &menu.expect("a menu").choices;
        choices.iter().map(|choice| choice.label()).collect()
    }

    /// A note with an image in base64 on its third line, on a terminal that shows images.
    fn with_an_image() -> (State, String) {
        let photo = to_base64(&crate::images::tests::bytes_of("png", 40, 60));
        let text = format!("name: Ada\nage: 5\nphoto: {photo}\n");
        let mut state = loaded("pets/ada.yaml", &text, 80, 24);
        let graphics = Msg::Graphics {
            proto: crate::images::Proto::Halfblocks,
            cell: Size { w: 10, h: 20 },
            wire: Default::default(),
            carry: Default::default(),
        };
        update(&mut state, graphics);
        update(&mut state, Msg::PickOpen);
        typed(&mut state, "a");
        (state, photo)
    }

    /// ACT-040: an image is shown in the image view, which goes back to the text it is in.
    #[test]
    fn an_image_is_viewed_and_back() {
        let (mut state, photo) = with_an_image();
        let bytes = encoded::decode(&photo).unwrap().bytes.len();
        assert_eq!(titles(&state), [format!("base64 · PNG, {bytes} B")]);
        let all = ["view the image", "view the bytes", "copy as written"];
        assert_eq!(choices(&state), all);

        let mut effects = Effects::new(None);
        let mut cmds = update(&mut state, Msg::PickDo);
        assert_eq!(state.picking(), Picking::Closed);
        assert!(state.view.is_none(), "not before it is in its file");
        let asked = cmds.pop().expect("a command");
        let unpacked = effects.run(asked.clone()).expect("an answer");
        // the same one again has the same file
        assert_eq!(effects.run(asked).as_ref(), Some(&unpacked));
        let cmds = update(&mut state, unpacked);
        let view = state.view.clone().expect("the image view");
        assert_eq!(view.file.px, (40, 60));
        assert!(view.file.path.is_file());
        assert!(cmds.iter().any(|c| matches!(c, Cmd::DecodeImage(_))));
        // named for the text, until it is decoded and after
        let name = "PNG · ada.yaml:3";
        let screen = frame(&state);
        assert!(screen[23].starts_with(&format!(" {name} ")), "{screen:#?}");
        assert!(screen[23].contains("40×60"), "{screen:#?}");
        for cmd in cmds {
            update(&mut state, effects.run(cmd).expect("decoded"));
        }
        assert!(frame(&state).join("").contains('▀'));
        let external = update(&mut state, Msg::Follow);
        assert_eq!(
            external,
            [Cmd::OpenWithSystem(view.file.path.clone().into())]
        );

        // back in the text, the value selected as its menu had it, and the next `a` labels again
        update(&mut state, Msg::Back);
        assert!(state.view.is_none() && state.nav.is_none());
        assert_eq!(shown(&state).1, "pets/ada.yaml");
        assert_eq!(selected(&state).as_deref(), Some(&*photo));
        assert_eq!(labeled(&mut state), [photo]);
        // its file stays until ada ends, which drops nothing
        assert!(view.file.path.is_file());
        effects.close();
        assert!(!view.file.path.parent().unwrap().exists());
    }

    /// An answer that comes after the user has gone on is for nothing, and one that says why it can't shows.
    #[test]
    fn an_image_that_comes_late_or_not_at_all() {
        let answer = |state: &mut State, asked| {
            let msg = Msg::ImageUnpacked {
                asked,
                name: "PNG · ada.yaml:3".into(),
                path: "image.png".into(),
                mtime: None,
                w: 40,
                h: 60,
            };
            update(state, msg);
            state.view.take().is_some()
        };
        let ask = |state: &mut State| match update(state, Msg::PickDo).pop() {
            Some(Cmd::UnpackImage { asked, .. }) => asked,
            other => panic!("{other:?}"),
        };
        let (mut state, _) = with_an_image();
        let first = ask(&mut state);
        // the terminal's size is no doing of the user's
        let size = Size { w: 70, h: 20 };
        update(&mut state, Msg::Resize { size });
        assert!(answer(&mut state, first));
        let by = ScrollBy::Rows(1);
        update(&mut state, Msg::Scroll { by });
        assert!(!answer(&mut state, first));
        // nor is the first shown for the second
        update(&mut state, Msg::PickOpen);
        typed(&mut state, "a");
        let second = ask(&mut state);
        assert!(!answer(&mut state, first));
        assert!(answer(&mut state, second));

        let text = "bm90IGFuIGltYWdlIGF0IGFsbA==".to_owned();
        let cmd = state.unpack_image("PNG · ada.yaml:3".into(), text);
        let failed = Effects::new(None).run(cmd).unwrap();
        update(&mut state, failed);
        assert!(state.view.is_none());
        let why = "can't open PNG · ada.yaml:3: not an image";
        assert_eq!(state.status.as_deref(), Some(why));
    }

    /// Where the terminal shows no images, its bytes are what can be viewed; and all else there is does as it would.
    #[test]
    fn an_image_with_images_off() {
        let (mut state, photo) = with_an_image();
        let cmds = act(&mut state, "copy as");
        assert_eq!(copied(&cmds), Some(&*photo));
        update(&mut state, Msg::PickOpen);
        typed(&mut state, "a");
        let cmds = act(&mut state, "view the bytes");
        let made = cmds.iter().find_map(|c| match c {
            Cmd::LoadDoc { source, .. } => source.derived(),
            _ => None,
        });
        assert_eq!(made.map(|made| made.action), Some(Action::Bytes));

        let text = format!("photo: {photo}\n");
        let mut state = loaded("ada.yaml", &text, 80, 24);
        update(&mut state, Msg::PickOpen);
        typed(&mut state, "a");
        assert_eq!(choices(&state), ["view the bytes", "copy as written"]);
        let cmds = update(&mut state, Msg::PickDo);
        assert!(cmds.iter().any(|c| matches!(c, Cmd::LoadDoc { .. })));
    }

    /// ACT-012: a file as GitHub's contents API has it, base64 in lines with a written `\n` between them, is
    /// one target in the JSON, over the rows it wraps on, and all of it is shown and copied.
    #[test]
    fn base64_in_lines_in_a_json_string() {
        let lines = [
            "TUlUIExpY2Vuc2U6IHBlcm1pc3Npb24gaXMgaGVyZWJ5IGdyYW50ZWQsIGZy",
            "ZWUgb2YgY2hhcmdlLCB0byBhbnkgcGVyc29uIH5+fj4+Pj8/PyBvYnRhaW5p",
            "bmcgYSBjb3B5IG9mIHRoaXMgc29mdHdhcmUgYW5kIGl0cyBmaWxlcy4=",
        ];
        let content = lines.join("\\n");
        let text = format!("{{\"content\":\"{content}\\n\"}}\n");
        let mut state = loaded("app.log", &text, 80, 12);
        let at = cell(&state, "bmcgYSBj");
        click(&mut state, at);
        assert_eq!(titles(&state), ["base64 · text, 131 B", "JSON · 196 B"]);
        let cmds = act(&mut state, "copy decoded");
        let license = copied(&cmds).unwrap();
        assert!(license.starts_with("MIT License: ") && license.ends_with(" its files."));
        click(&mut state, at);
        let cmds = act(&mut state, "copy as");
        assert_eq!(copied(&cmds), Some(&*content));
    }

    /// ACT-033 and ACT-035: a string's lines and a query's parameters are shown a line each. What is in
    /// one has no label of its own, but is there for a click, and in the view.
    #[test]
    fn text_with_escapes_is_viewed_and_copied() {
        let trace = r#""Error: 9d552f3\n\tat a.B (b.js:1)\n\tat c.D (d.js:2)""#;
        let json = "eyJhIjoxLCJiIjpbMSwyXX0=";
        let query = format!("?q=%C3%A9%20x&state={}", json.replace('=', "%3D"));
        let text = format!("err={trace} on /cb{query}\n{{\"trace\":{trace}}}\n");
        let mut state = loaded("app.log", &text, 160, 24);
        let doc_gen = state.doc.as_ref().unwrap().generation;
        update(&mut state, Msg::InRepo { doc_gen });
        let object = format!("{{\"trace\":{trace}}}");
        assert_eq!(labeled(&mut state), [trace, &query, &object]);
        let in_string = "text in a string · 48 B";
        let in_query = "percent-encoded · query, 37 B";
        assert_eq!(titles(&state), [in_string, in_query, "JSON · 64 B"]);
        update(&mut state, Msg::PickClose);

        // the innermost first
        for (needle, titled) in [
            ("9d552f3", vec!["commit 9d552f3", in_string]),
            ("(b.js", vec![in_string]),
            ("eyJh", vec!["base64 · JSON, 17 B", in_query]),
        ] {
            let at = cell(&state, needle);
            click(&mut state, at);
            assert_eq!(titles(&state), titled, "{needle}");
            update(&mut state, Msg::PickClose);
        }
        // in JSON too
        let (_, row) = cell(&state, "{\"trace\"");
        click(&mut state, (30, row));
        assert_eq!(titles(&state), [in_string, "JSON · 64 B"]);
        let cmds = act(&mut state, "copy decoded");
        let lines = "Error: 9d552f3\n\tat a.B (b.js:1)\n\tat c.D (d.js:2)";
        assert_eq!(copied(&cmds), Some(lines));
        assert_eq!(
            state.status.take().unwrap(),
            "copied the string decoded, 48 B"
        );

        view(&mut state, "a");
        assert_eq!(shown(&state), (lines, "text · app.log:1".to_owned()));
        update(&mut state, Msg::Back);
        update(&mut state, doc_loaded("app.log", &text));
        view(&mut state, "s");
        let params = format!("q = é x\nstate = {json}\n");
        assert_eq!(shown(&state).0, params);
        // a parameter's value has a label there
        assert_eq!(labeled(&mut state), [json]);
    }

    /// Where two start at one place, each is found there, a second one like the first too.
    #[test]
    fn a_click_on_the_second_of_two_alike() {
        let query = "a=eyJhIjoxLCJiIjpbMSwyXX0%3D&b=%20x%20";
        let text = format!("{query} {query}\n");
        let mut state = loaded("app.log", &text, 160, 24);
        let (_, row) = cell(&state, "a=eyJ");
        click(&mut state, (query.len() as u16 + 8, row));
        let spans: Vec<_> = (state.picker.as_ref().unwrap().targets.iter())
            .map(|t| t.span.read(&text).unwrap())
            .collect();
        assert_eq!(spans, ["eyJhIjoxLCJiIjpbMSwyXX0%3D", query]);
    }

    /// ACT-007: bytes are `ada-hex`'s to show, whose view is a document as a file's is, but that `e`
    /// edits the file it is from.
    #[test]
    fn encoded_bytes_are_a_view() {
        let mut state = loaded("app.log", &format!("one\ncert {DER}\n"), 100, 24);
        update(&mut state, Msg::PickOpen);
        typed(&mut state, "a");
        let cmds = act(&mut state, "view as ASN.1");
        let bytes = encoded::decode(DER).unwrap().bytes;
        let text = crate::hexview::tests::view_of("bytes · app.log:2", &bytes);
        let made = loader_answer(&cmds, &text);
        update(&mut state, made);
        let doc = state.doc.as_ref().unwrap();
        assert!(doc.is_view() && doc.filetype == FileType::VIEW);
        assert_eq!(doc.source.name(), "bytes · app.log:2");
        let screen = frame(&state);
        assert!(
            screen[0].contains("bytes · app.log:2  ASN.1  19 bytes"),
            "{screen:#?}"
        );
        // its rows of hex are no targets
        assert_eq!(labeled(&mut state), Vec::<String>::new());
        let cmds = update(&mut state, Msg::Edit);
        let edit = Cmd::SpawnEditor {
            file: "app.log".into(),
            line: 2,
        };
        assert_eq!(cmds, [edit]);
    }

    /// ACT-010: base64 of PEM, as a Kubernetes secret has it, is a certificate first, then text.
    #[test]
    fn pem_in_base64_is_a_certificate_first() {
        let secret = include_str!("../../examples/encoded/secret.yaml");
        let mut state = loaded("secret.yaml", secret, 100, 40);
        let labels = labeled(&mut state);
        assert_eq!(labels.len(), 3, "{labels:?}");
        assert_eq!(titles(&state)[2], "base64 · PEM, 741 B");
        typed(&mut state, "d");
        let menu = state.picker.as_ref().unwrap().menu.as_ref().unwrap();
        let choices: Vec<_> = menu.choices.iter().map(|c| c.label()).collect();
        assert_eq!(
            choices,
            [
                "view as ASN.1",
                "view decoded",
                "copy decoded",
                "copy as written"
            ]
        );
        let cmds = act(&mut state, "copy decoded");
        let pem = include_str!("../../examples/encoded/cert.pem");
        assert_eq!(copied(&cmds), Some(pem));
    }

    /// ACT-007: a whole hash is a commit's in a repository, and twenty bytes anywhere.
    #[test]
    fn a_whole_hash_is_bytes_too() {
        let hash = "9d552f3f8e790123456789abcdef0123456789ab";
        // SEQUENCE { OCTET STRING of 16 bytes }
        let der = format!("30120410{}", "ab".repeat(16));
        let text = format!("commit {hash}\nid {der}\nat 9d552f3\n");
        let mut state = loaded("app.log", &text, 80, 12);
        assert_eq!(labeled(&mut state), [hash, &der]);
        assert_eq!(titles(&state), ["hex · 20 B", "hex · ASN.1, 20 B"]);
        update(&mut state, Msg::PickClose);
        let doc_gen = state.doc.as_ref().unwrap().generation;
        update(&mut state, Msg::InRepo { doc_gen });
        assert_eq!(labeled(&mut state), [hash, &der, "9d552f3"]);
        assert_eq!(
            titles(&state)[..2],
            [
                "commit 9d552f3 · hex · 20 B",
                "hex · ASN.1, 20 B · commit 3012041"
            ]
        );
        let mut choices = |label: &str| {
            update(&mut state, Msg::PickOpen);
            typed(&mut state, label);
            let menu = state.picker.as_ref().unwrap().menu.as_ref().unwrap();
            menu.choices.iter().map(|c| c.label()).collect::<Vec<_>>()
        };
        assert_eq!(
            choices("a"),
            ["show the commit", "copy the hash", "view the bytes"]
        );
        assert_eq!(
            choices("s"),
            ["view as ASN.1", "copy as written", "show the commit"]
        );
    }

    /// ACT-007: a block of PEM is one target over its lines, those off the screen too.
    #[test]
    fn a_block_of_pem_is_one_target() {
        let pem = |end: &str| {
            let (a, b) = DER.split_at(12);
            ["-----BEGIN X-----", a, b, "-----END X-----"].join(end)
        };
        for end in ["\n", "\r\n"] {
            let block = pem(end);
            let text = ["one", &block, "two", &block, "three"].join(end) + end;
            let mut state = loaded("a.log", &text, 60, 5);
            // the second is under the screen
            assert_eq!(labeled(&mut state), [&*block]);
            let target = &state.picker.as_ref().unwrap().targets[0];
            assert_eq!(
                (target.span.line(), target.title()),
                (2, "PEM · ASN.1, 19 B".into())
            );
            let rows: Vec<u32> = target.cells.iter().map(|(row, _)| *row).collect();
            assert_eq!(rows, [1, 2, 3]);
            update(&mut state, Msg::PickClose);
            // the first's last line, and the second whole or not
            let by = ScrollBy::Rows(4);
            update(&mut state, Msg::Scroll { by });
            assert_eq!(labeled(&mut state), [&*block, &*block]);
            let targets = &state.picker.as_ref().unwrap().targets;
            let lines: Vec<u32> = targets.iter().map(|t| t.span.line()).collect();
            assert_eq!(lines, [2, 7]);
            update(&mut state, Msg::PickClose);
            // a click on any of its lines
            let at = cell(&state, &DER[..12]);
            click(&mut state, at);
            assert_eq!(titles(&state), ["PEM · ASN.1, 19 B"]);
            let cmds = act(&mut state, "copy as");
            assert_eq!(copied(&cmds), Some(&*block));
        }
        // in a note's code, but not where its lines are written with a quote's marks
        let block = pem("\n");
        let note = format!(
            "text\n\n```\n{block}\n```\n\n> ```\n> {}\n> ```\n",
            block.replace('\n', "\n> ")
        );
        let mut state = loaded("n.md", &note, 60, 40);
        assert_eq!(labeled(&mut state), [&*block]);
        assert_eq!(state.picker.as_ref().unwrap().targets[0].span.line(), 4);
        // and in one line of JSON
        let line = format!("{{\"cert\":\"{}\"}}\n", pem("\\n"));
        let mut state = loaded("a.log", &line, 160, 10);
        let at = cell(&state, "BEGIN");
        click(&mut state, at);
        assert_eq!(titles(&state)[0], "PEM · ASN.1, 19 B");
    }

    /// A drag from the start of `from` to the end of `to`, and `a`.
    fn select(state: &mut State, from: &str, to: &str) {
        let (col, row) = cell(state, from);
        update(state, Msg::Press { col, row, count: 1 });
        let (col, row) = cell(state, to);
        let col = col + to.chars().count() as u16 - 1;
        update(state, Msg::Drag { col, row });
        update(state, Msg::Release);
        update(state, Msg::PickOpen);
    }

    /// Minified: over 200 bytes on a line, with an object of 67 bytes in it, and one of 41 in that.
    const DENSE: &str = "function feed(e){for(var t=0;t<e.length;t++){e[t].fill();log(e[t])}return e}\
        const cats={ada:{bowl:\"steel\",portion:40,lid:!1,of:\"tin\"},neko:{bowl:\"glass\"}};\
        function nap(e){return e.at(\"sofa\")}feed(cats);nap(cats.ada);nap(cats.neko);";

    /// ACT-038: a file of minified code has one label, and a view with a statement a line, which has none for all
    /// of it but for what is in it.
    #[test]
    fn minified_code_is_viewed_and_copied() {
        let text = format!("/*! MIT */\n{DENSE}\n//# sourceMappingURL=a.js.map\n");
        let mut state = loaded("js/app.min.js", &text, 80, 24);
        assert_eq!(labeled(&mut state), [&*text]);
        assert_eq!(titles(&state), [format!("JavaScript · {} B", text.len())]);
        // the label is on its first character
        assert!(frame(&state)[0].contains("a*! MIT"), "{:#?}", frame(&state));
        view(&mut state, "a");
        let (pretty, name) = shown(&state);
        assert_eq!(name, "JavaScript · app.min.js");
        assert!(
            pretty.starts_with("/*! MIT */\nfunction feed(e){\n  for(var t=0;t<e.length;t++){\n"),
            "{pretty}"
        );
        let doc = state.doc.as_ref().unwrap();
        assert_eq!(doc.filetype, FileType::of("a.js".as_ref(), ""));
        assert_eq!(titles_labeled(&mut state), ["object · 41 B"]);

        // nothing of the file is selected on the way back, which would be all of it
        update(&mut state, Msg::PickClose);
        update(&mut state, Msg::Back);
        assert_eq!(selected(&state), None);

        update(&mut state, doc_loaded("js/app.min.js", &text));
        labeled(&mut state);
        typed(&mut state, "a");
        let cmds = act(&mut state, "copy pretty-printed");
        assert!(
            copied(&cmds)
                .unwrap()
                .starts_with("/*! MIT */\nfunction feed(e){\n")
        );
        let status = state.status.as_deref().unwrap();
        assert!(
            status.starts_with("copied the JavaScript pretty-printed, "),
            "{status}"
        );

        // an object in it, by a click
        update(&mut state, Msg::PickClose);
        let at = cell(&state, "neko:");
        click(&mut state, at);
        let code = format!("JavaScript · {} B", text.len());
        assert_eq!(titles(&state), ["object · 67 B", &*code]);
    }

    fn titles_labeled(state: &mut State) -> Vec<String> {
        labeled(state);
        titles(state)
    }

    /// ACT-038: a string too long to break leaves a view that is as dense as what it's from.
    #[test]
    fn a_view_of_code_is_not_offered_again() {
        let data = format!("{DENSE}x=\"{}\"", "{;}, ".repeat(100));
        let mut state = loaded("app.min.js", &data, 80, 60);
        view(&mut state, "a");
        assert!(code::is_dense(Lang::JavaScript, shown(&state).0));
        assert_eq!(titles_labeled(&mut state), ["object · 41 B"]);
    }

    /// ACT-038: a fence of it is a target among the others of its note, and is selected back from its view.
    #[test]
    fn minified_code_in_a_note() {
        let css = "a{color:red;top:0}b>c{margin:0 auto;padding:1px}".repeat(5);
        let note = format!(
            "got {{\"id\":7,\"at\":[1,2]}}\n\n```css\n{css}\n```\n\n- item\n\n  ```js\n  {DENSE}\n  ```\n\n\
             > ```js\n> {DENSE}\n> {DENSE}\n> ```\n\n```js\nlet a = 1;\n```\n\n```text\n{DENSE}\n```\n"
        );
        let mut state = loaded("n.md", &note, 100, 60);
        // the quoted one has a `> ` in it, and the last is in no language: what is in them has labels
        let found = labeled(&mut state);
        assert_eq!(found[..3], ["{\"id\":7,\"at\":[1,2]}", &css, DENSE]);
        assert!(
            found[3..].iter().all(|t| t.starts_with("{ada:")),
            "{found:?}"
        );
        assert_eq!(titles(&state)[1], format!("CSS · {} B", css.len()));
        view(&mut state, "s");
        assert_eq!(shown(&state).1, "CSS · n.md:4");
        assert!(
            shown(&state)
                .0
                .starts_with("a{\n  color:red;\n  top:0\n}\n")
        );
        update(&mut state, Msg::Back);
        assert_eq!(selected(&state).as_deref(), Some(&*css));
    }

    /// ACT-038: in a file that isn't minified a long line has the labels of what is in it, and is code selected.
    #[test]
    fn a_line_of_minified_code_is_selected() {
        let above = "let count = 1;\n".repeat(20);
        let text = format!("{above}{DENSE}\nstop();\n");
        let mut state = loaded("app.js", &text, 100, 40);
        assert_eq!(titles_labeled(&mut state), ["object · 67 B"]);
        update(&mut state, Msg::PickClose);
        select(&mut state, "function feed", "nap(cats.neko);");
        assert_eq!(titles(&state), [format!("JavaScript · {} B", DENSE.len())]);
        let cmds = act(&mut state, "view");
        load(&mut state, &cmds);
        assert_eq!(shown(&state).1, "JavaScript · app.js:21");

        // an object alone is one, and in a log nothing says what the line is
        let mut state = loaded("app.js", &text, 100, 40);
        select(&mut state, "{ada:", "}};");
        assert_eq!(titles(&state), ["object · 67 B"]);
        let mut state = loaded("app.log", DENSE, 100, 40);
        select(&mut state, "function feed", "nap(cats.neko);");
        assert_eq!(titles(&state), ["object · 67 B"]);
    }

    /// ACT-015: a block of PEM is one target in a colored pipe, in a note without a fence, and in a program's
    /// source, a string a line; labeled, clicked and selected.
    #[test]
    fn a_block_of_pem_written_otherwise() {
        let (a, b) = DER.split_at(12);
        let lines = ["-----BEGIN X-----", a, b, "-----END X-----"];
        let colored = lines.map(|l| format!("\x1b[32m{l}\x1b[0m")).join("\n");
        // as `grep --color` has it
        let grep = lines
            .join("\n")
            .replace("BEGIN", "\x1b[1;31m\x1b[KBEGIN\x1b[m\x1b[K");
        let source = lines.join("\\n\"\n    \"");
        let joined = lines.join("\\n' +\n  '");
        for (path, before, block, after) in [
            ("-", "one\n\x1b[1mtwo\x1b[0m\n", &colored, "\nthree\n"),
            ("-", "\x1b[1mone\x1b[0m\ntwo\n", &grep, "\nthree\n"),
            ("n.md", "# A\n\n", &lines.join("\n"), "\n\nwords\n"),
            // a paragraph's words around it
            ("n.md", "# A\n\nit is\n", &lines.join("\n"), "\nthere\n"),
            ("n.md", "- it is\n\n  ", &lines.join("\n  "), "\n"),
            ("a.py", "x = 1\ny = (\n    \"", &source, "\\n\"\n)\n"),
            ("a.js", "let x = 1\nlet y = '", &joined, "'\n"),
        ] {
            let text = format!("{before}{block}{after}");
            // what a color starts or ends is no part of it
            let start = text.find("-----").unwrap();
            let held = &text[start..text.rfind("-----").unwrap() + 5];
            let line = 1 + text[..start].matches('\n').count() as u32;
            for width in [30, 80] {
                let mut state = loaded(path, &text, width, 14);
                assert_eq!(labeled(&mut state), [held], "{text:?}");
                let target = &state.picker.as_ref().unwrap().targets[0];
                assert_eq!(target.title(), "PEM · ASN.1, 19 B");
                assert_eq!(target.span.line(), line, "{text:?}");
                assert_eq!(target.cells[0].0 as u16, cell(&state, "BEGIN").1);
                update(&mut state, Msg::PickClose);

                let at = cell(&state, &a[4..]);
                click(&mut state, at);
                assert_eq!(titles(&state), ["PEM · ASN.1, 19 B"], "{text:?}");
                let cmds = act(&mut state, "copy as");
                let plain = crate::stdin::strip(held);
                assert_eq!(copied(&cmds), Some(&*plain));

                select(&mut state, "-----BEGIN", "END X-----");
                assert_eq!(titles(&state), ["PEM · ASN.1, 19 B"], "{text:?}");
                let target = &state.picker.as_ref().unwrap().targets[0];
                assert_eq!(target.span.read(&text), Some(held));
                let made = target.made(Action::Bytes).span_text(&text).unwrap();
                let bytes = encoded::decode(&made).unwrap().bytes;
                assert_eq!(bytes, encoded::decode(DER).unwrap().bytes);
            }
        }
        // what is beside a block's first line is there still
        let text = format!("{{\"a\":1}} {}\n", lines.join("\n"));
        let mut state = loaded("a.log", &text, 80, 14);
        assert_eq!(labeled(&mut state).len(), 2);
    }

    /// ACT-015: a paragraph's block is found whole with some of it off the screen, either way.
    #[test]
    fn a_paragraph_of_pem_longer_than_the_screen() {
        let pem = include_str!("../../examples/encoded/cert.pem").trim_end();
        let note = format!("# A\n\n{pem}\n\n{}", "words\n\n".repeat(20));
        let mut state = loaded("n.md", &note, 40, 8);
        for by in [0, 6, 3] {
            let by = ScrollBy::Rows(by);
            update(&mut state, Msg::Scroll { by });
            assert_eq!(labeled(&mut state), [pem], "at {}", state.scroll);
            update(&mut state, Msg::PickClose);
        }
    }

    /// ACT-015: base64 under its key is selected with it, and its JSON is copied as it is or pretty-printed.
    #[test]
    fn a_selection_with_a_values_key() {
        let json = ["eyJhIjoxLCJi", "IjpbMSwyXX0="];
        let text = format!("x: 1\nca: |\n  {}\n  {}\nnext: 2\n", json[0], json[1]);
        let mut state = loaded("a.yaml", &text, 60, 12);
        let held = json.join("\n  ");
        for (from, to) in [("ca:", json[1]), (json[0], json[1]), ("ca:", "next: 2")] {
            select(&mut state, from, to);
            assert_eq!(titles(&state), ["base64 · JSON, 17 B"], "{from} to {to}");
            let target = &state.picker.as_ref().unwrap().targets[0];
            assert_eq!(target.span.read(&text), Some(&*held));
            update(&mut state, Msg::PickClose);
        }
        select(&mut state, "ca:", json[1]);
        let cmds = act(&mut state, "copy decoded");
        assert_eq!(copied(&cmds), Some("{\"a\":1,\"b\":[1,2]}"));
        select(&mut state, "ca:", json[1]);
        let cmds = act(&mut state, "copy pretty");
        let pretty = "{\n  \"a\": 1,\n  \"b\": [\n    1,\n    2\n  ]\n}\n";
        assert_eq!(copied(&cmds), Some(pretty));
        assert!(
            (state.status.take()).is_some_and(|s| s.starts_with("copied the JSON pretty-printed"))
        );
    }

    /// ACT-007: base64 or hex over several lines is told only by a selection of it all.
    #[test]
    fn a_selection_of_encoded_lines() {
        let (a, b) = DER.split_at(12);
        for text in [
            format!("cert:\n{a}\n{b}\nnext\n"),
            "cert:\n30 11 02 01 05 04 0c ff\nff ff ff ff ff ff ff ff ff ff ff\nnext\n".into(),
        ] {
            let mut state = loaded("a.log", &text, 60, 12);
            let last = text.lines().nth(2).unwrap();
            let (col, row) = cell(&state, text.lines().nth(1).unwrap());
            update(&mut state, Msg::Press { col, row, count: 1 });
            let col = col + last.len() as u16 - 1;
            update(&mut state, Msg::Drag { col, row: row + 1 });
            update(&mut state, Msg::Release);
            update(&mut state, Msg::PickOpen);
            let title = titles(&state).concat();
            assert!(title.ends_with(" · ASN.1, 19 B"), "{title:?} of {text}");
            let target = &state.picker.as_ref().unwrap().targets[0];
            assert_eq!(target.span.read(&text), Some(&text[6..text.len() - 6]));
        }
    }

    /// `examples/unpack.md` has the labels it says, each under the title of its menu, and no others.
    #[test]
    fn the_examples_of_what_is_picked() {
        let text = include_str!("../../examples/unpack.md");
        let menus: Vec<&str> = (text.lines())
            .filter_map(|l| l.strip_prefix("**Menu:** `")?.strip_suffix('`'))
            .collect();
        let mut state = loaded("examples/unpack.md", text, 100, 1000);
        let doc_gen = state.doc.as_ref().unwrap().generation;
        update(&mut state, Msg::InRepo { doc_gen });
        update(&mut state, Msg::PickOpen);
        // a hash is cut there, as it would have a label too
        let found = titles(&state).into_iter();
        let found: Vec<_> = found.map(|t| t.replace("e373047", "e37…")).collect();
        assert_eq!(found, menus);
        update(&mut state, Msg::PickClose);

        // a value in the JSON, by a click
        let at = cell(&state, "eyJib3dsIjoic3RlZWwiLCJwb3J0aW9uIjo0MH0=");
        click(&mut state, at);
        let inside = ["base64 · JSON, 29 B", menus.last().unwrap()];
        assert_eq!(titles(&state), inside);
        update(&mut state, Msg::PickClose);

        // what has no label until it is selected
        let lines = &text[text.find("## Over several lines").unwrap()..];
        for (from, to, title) in [
            ("{", "}", "JSON · 33 B"),
            ("MFkw", "KEFA==", "base64 · ASN.1, 91 B"),
        ] {
            let mut state = loaded("n.md", lines, 100, 60);
            select(&mut state, from, to);
            assert_eq!(titles(&state), [title]);
        }
    }

    /// What is selected, as it copies.
    fn selected(state: &State) -> Option<String> {
        let view = state.doc.as_ref()?.built_select_view(state.code_x)?;
        Some(view.copy(state.selection.as_ref()?).text)
    }

    /// ACT-039: back from its view, a picked value is selected as its menu had it lit, and the next
    /// one is picked as if it weren't.
    #[test]
    fn a_picked_value_is_selected_back_from_its_view() {
        let json = "{\"id\":7,\"tags\":[\"a\",\"b\"]}";
        let mut state = loaded("app.log", LOG, 80, 12);
        view(&mut state, "a");
        assert_eq!(selected(&state), None);
        let cmds = update(&mut state, Msg::Back);
        assert_eq!(selected(&state).as_deref(), Some(json));
        // the file reads the same
        update(&mut state, loader_answer(&cmds, LOG));
        assert_eq!(selected(&state).as_deref(), Some(json));
        // a view the cache has is shown at once
        assert_eq!(labeled(&mut state).len(), 2);
        assert_eq!(state.selection, None);
        typed(&mut state, "a");
        update(&mut state, Msg::PickDo);
        assert_eq!(shown(&state).1, "JSON · app.log:2");
        let cmds = update(&mut state, Msg::Back);
        update(&mut state, loader_answer(&cmds, LOG));

        // a click goes to another, and `Esc` clears it before it quits
        let at = cell(&state, "ok");
        click(&mut state, at);
        assert_eq!(titles(&state), ["JSON in a string · 15 B"]);
        let cmds = update(&mut state, Msg::PickDo);
        load(&mut state, &cmds);
        let cmds = update(&mut state, Msg::Back);
        update(&mut state, loader_answer(&cmds, LOG));
        assert_eq!(selected(&state).as_deref(), Some(r#""{\"ok\":true}""#));
        assert!(update(&mut state, Msg::Cancel).is_empty());
        assert!(state.selection.is_none() && !state.quit);

        // a file that changed meanwhile may say something else there
        let mut state = loaded("app.log", LOG, 80, 12);
        view(&mut state, "a");
        let cmds = update(&mut state, Msg::Back);
        assert!(state.selection.is_some());
        update(&mut state, loader_answer(&cmds, &format!("new\n{LOG}")));
        assert_eq!(state.selection, None);
    }

    /// ACT-039: what the user selected is selected still, back from its view, and `a` is for it.
    #[test]
    fn a_selection_is_kept_back_from_a_view() {
        let mut state = loaded("app.log", LOG, 80, 12);
        select(&mut state, "got", "ms");
        let (was, menu) = (state.selection, titles(&state));
        assert!(was.is_some());
        let cmds = act(&mut state, "view");
        load(&mut state, &cmds);
        assert_eq!(state.selection, None);
        // at another width too
        let size = Size { w: 40, h: 12 };
        update(&mut state, Msg::Resize { size });
        let cmds = update(&mut state, Msg::Back);
        update(&mut state, loader_answer(&cmds, LOG));
        assert_eq!(state.selection, was);
        update(&mut state, Msg::PickOpen);
        assert_eq!(titles(&state), menu);
    }

    /// ACT-039: all of a value is selected, with some of it off the screen: a line that wraps, and a
    /// block of PEM in a log, a string a line and a paragraph.
    #[test]
    fn all_of_a_picked_value_is_selected() {
        let long = format!("{{\"a\":[{}1]}}", "1,".repeat(300));
        let pem = include_str!("../../examples/encoded/cert.pem").trim_end();
        let source = pem.replace('\n', "\\n\"\n  \"");
        for (path, text, held) in [
            ("a.log", format!("x\ngot {long} in 3 ms\n"), &long),
            ("a.log", format!("x\n{pem}\ny\n"), &pem.to_owned()),
            ("a.c", format!("x =\n  \"{source}\\n\";\n"), &source),
            (
                "n.md",
                format!("it is\n{pem}\nthere\n"),
                &pem.replace('\n', " "),
            ),
        ] {
            for down in [0, 4] {
                let mut state = loaded(path, &text, 40, 6);
                let by = ScrollBy::Rows(down);
                update(&mut state, Msg::Scroll { by });
                assert_eq!(labeled(&mut state).len(), 1, "{text}");
                typed(&mut state, "a");
                update(&mut state, Msg::PickDo);
                assert_eq!(selected(&state).as_ref(), Some(held), "{down} in {text}");
            }
        }
    }

    /// `S-Backspace` counts a view as another file, and one the cache has let go of is made again
    /// from the file.
    #[test]
    fn a_view_the_cache_let_go_of() {
        let mut state = loaded("app.log", LOG, 80, 12);
        view(&mut state, "a");
        update(&mut state, Msg::BackFile);
        assert_eq!(shown(&state).0, LOG);
        update(&mut state, doc_loaded("app.log", LOG));
        state.cache.clear();
        let cmds = update(&mut state, Msg::Forward);
        let Some(Cmd::LoadDoc {
            source, prepare, ..
        }) = cmds.first()
        else {
            panic!("no load in {cmds:?}");
        };
        assert_eq!(source.as_path(), Path::new("app.log"));
        let origin = prepare.origin.clone().map(|(source, _)| source);
        assert_eq!(origin, Some("app.log".into()));
        load(&mut state, &cmds);
        assert!(shown(&state).0.starts_with("{\n  \"id\": 7"));
    }
}
