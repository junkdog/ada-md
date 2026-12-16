//! A [whole file](crate::doc::CodeBlock::whole_file)'s rows (LAY-016): a file of code, a log, a
//! man page. Its rows are its lines, so a layout keeps only where each row's text starts, and
//! shares the file's text. What a row draws around it (the margin, the columns left of the code,
//! the mark of a wrapped line, the blanks out to the edge) and the stretch of its line a search
//! finds are the same for every row but for the text, so they're made when a row is read:
//! [`Layout::spans`], [`Layout::seg`]. Copied out, they were twice the file again: an 80 MB
//! log's layout took ~170 MB.
//!
//! A line whose characters aren't all shown as they are (tabs, control characters, NBSPs) is
//! copied as shown into [`Layout::text`], with a `\n` after it, and its rows read it there.

use std::ops::Range;

use super::code::{Columns, chunks, expand_tabs, expand_tabs_in};
use super::wrap::{NBSP, text_width};
use super::{Builder, Layout, NO_LINK, Row, RowKind, SearchSeg, Span, push_spaced, seek};
use crate::doc::{CodeBlock, CodeLink, InlineStyle, LineRange, LinkId, UnitId};
use crate::text::Text;
use crate::theme::StyleKey;

/// Where the text of a row of code is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Place {
    /// In the row's spans: a block in a note.
    Spans,
    /// In the file's text, from byte [`Row::first_span`] on.
    File,
    /// In [`Layout::text`], from byte [`Row::first_span`] on: a line not shown as it is written.
    Copy,
}

/// What a whole file's rows have in common, and the few that are exceptions.
#[derive(Debug)]
pub struct FileRows {
    /// The file's text, shared with its document.
    text: Text,
    /// The search unit of line 0.
    first_unit: UnitId,
    wraps: bool,
    /// Columns before the block: the page's margin.
    margin: u16,
    /// Columns of the block left of a line.
    lead: u16,
    /// The columns a line gets, where lines don't wrap.
    inner: u16,
    /// Where the block ends.
    end: u16,
    /// A wrapped line's mark, as shown, and its columns.
    mark: String,
    mark_width: u16,
    /// As many blanks as a row has columns.
    blanks: String,
    /// The rows without text, which have no search segment: on the screen only.
    empty: Vec<u32>,
    /// The last row of each line with an NBSP, and where in the line it ends: an NBSP is shown
    /// as a blank, a byte shorter, so the text shown doesn't say. On the screen only.
    ends: Vec<(u32, u32)>,
}

/// A piece of a row's text, and the text after it as far as it goes (the layout's, a line's), so
/// that a short piece can be copied at a fixed size.
#[derive(Clone, Copy, Debug)]
pub struct Cut<'a> {
    pub text: &'a str,
    /// From the piece's start on.
    pub rest: &'a [u8],
}

/// A whole file's row as spans, made where it's read.
pub struct FileSpans<'a> {
    spans: [(Cut<'a>, Span); 5],
    len: usize,
}

impl<'a> FileSpans<'a> {
    fn new() -> Self {
        let none = Cut {
            text: "",
            rest: &[],
        };
        FileSpans {
            spans: [(none, span(0, StyleKey::Text)); 5],
            len: 0,
        }
    }

    /// The first `len` bytes of `from`, `width` columns wide, in style `key`: in the last span
    /// when that has the same style, both then being blanks.
    fn push(&mut self, from: &'a str, len: usize, width: u16, key: StyleKey) {
        if len == 0 {
            return;
        }
        if let Some((cut, last)) = self.len.checked_sub(1).map(|i| &mut self.spans[i])
            && last.key == key
        {
            last.width = last.width.saturating_add(width);
            cut.text = &from[..cut.text.len() + len];
            return;
        }
        let cut = Cut {
            text: &from[..len],
            rest: from.as_bytes(),
        };
        self.spans[self.len] = (cut, span(width, key));
        self.len += 1;
    }
}

impl<'a> std::ops::Deref for FileSpans<'a> {
    type Target = [(Cut<'a>, Span)];

    fn deref(&self) -> &Self::Target {
        &self.spans[..self.len]
    }
}

fn span(width: u16, key: StyleKey) -> Span {
    Span {
        start: 0,
        link: NO_LINK,
        width,
        key,
        inline: InlineStyle::NONE,
    }
}

/// A whole file's row, taken apart.
#[derive(Clone, Copy)]
struct FileRow<'a> {
    /// Its text, with what follows it.
    cut: Cut<'a>,
    line: u32,
    /// Where in its line, as shown, the text starts.
    from: u32,
    /// Whether the row after it goes on with its line.
    goes_on: bool,
}

impl Layout {
    /// Whether the layout is a whole file's, its rows' text and segments not kept.
    pub fn is_file(&self) -> bool {
        self.file.is_some()
    }

    /// Row `r` of a whole file; none of another layout's.
    fn file_row(&self, r: usize) -> Option<FileRow<'_>> {
        let file = self.file.as_ref()?;
        let row = self.rows.get(r)?;
        let RowKind::Code {
            line, from, place, ..
        } = row.kind
        else {
            return None;
        };
        let text = match place {
            Place::Spans => return None,
            Place::File => &*file.text,
            Place::Copy => &*self.text,
        };
        let start = row.first_span as usize;
        let next = self.rows.get(r + 1).and_then(|n| match n.kind {
            RowKind::Code { line, place, .. } => Some((n.first_span as usize, line, place)),
            _ => None,
        });
        let (end, goes_on) = match next {
            Some((at, l, _)) if l == line => (at, true),
            // the `\n` before the next line
            Some((at, _, p)) if p == place => (at - 1, false),
            _ => {
                let rest = &text.as_bytes()[start..];
                let len = memchr::memchr(b'\n', rest).unwrap_or(rest.len());
                (start + len, false)
            }
        };
        let mut shown = &text[start..end];
        if !goes_on && place == Place::File {
            // any other `\r` is a control character, and its line a copy
            shown = shown.strip_suffix('\r').unwrap_or(shown);
        }
        let rest = &text.as_bytes()[start..];
        Some(FileRow {
            cut: Cut { text: shown, rest },
            line,
            from,
            goes_on,
        })
    }

    /// Row `r` of a whole file as spans, as a block of code in a note has them: the margin, the
    /// columns left of the code or a wrapped line's mark, the code, and blanks to the edge. None
    /// of another layout's.
    pub fn file_spans<'a>(&'a self, r: usize) -> Option<FileSpans<'a>> {
        let file = self.file.as_ref()?;
        let row = self.file_row(r)?;
        let mut out = FileSpans::new();
        // `blanks` is as long as a row, which no run of them passes
        let blank = |out: &mut FileSpans<'a>, n: u16, key| {
            out.push(&file.blanks, usize::from(n), n, key);
        };
        blank(&mut out, file.margin, StyleKey::Text);
        if row.from == 0 {
            blank(&mut out, file.lead, StyleKey::CodeBlock);
        } else {
            let mark = &file.mark;
            out.push(mark, mark.len(), file.mark_width, StyleKey::CodeWrapMark);
            let left = file.lead.saturating_sub(file.mark_width);
            blank(&mut out, left, StyleKey::CodeBlock);
        }
        let mut col = file.col(row.from > 0);
        if !row.cut.text.is_empty() {
            let width = if file.wraps {
                text_width(row.cut.text) as u16
            } else {
                // the whole line, in a span `inner` columns wide that paint slices
                file.inner
            };
            let at = out.len;
            out.spans[at] = (row.cut, span(width, StyleKey::CodeText));
            out.len += 1;
            col = col.saturating_add(width);
        }
        blank(&mut out, file.end.saturating_sub(col), StyleKey::CodeBlock);
        Some(out)
    }

    /// Row `r`'s search segment, of a whole file; none of a row without text, or of another
    /// layout's.
    pub fn file_seg(&self, r: usize) -> Option<SearchSeg> {
        let file = self.file.as_ref()?;
        let row = self.file_row(r)?;
        if row.cut.text.is_empty() {
            return None;
        }
        let shown = row.from + row.cut.text.len() as u32;
        let end = match self.rows.get(r + 1).map(|n| n.kind) {
            Some(RowKind::Code { from, .. }) if row.goes_on => from,
            _ if file.ends.is_empty() => shown,
            _ => (file.ends.binary_search_by_key(&(r as u32), |e| e.0))
                .map_or(shown, |i| file.ends[i].1),
        };
        Some(SearchSeg {
            unit: file.first_unit + row.line,
            start: row.from,
            end,
            col: file.col(row.from > 0),
        })
    }

    /// The rows of a whole file that show search unit `unit`, looked for from row `near` on when
    /// it's on that or after it, as [`Layout::seg_row_from`] looks.
    pub fn file_unit_rows(&self, unit: UnitId, near: u32) -> Range<u32> {
        let Some(line) = (self.file.as_ref()).and_then(|f| unit.checked_sub(f.first_unit)) else {
            return 0..0;
        };
        let line_of = |row: &Row| match row.kind {
            RowKind::Code { line, .. } => line,
            _ => 0,
        };
        let first = seek(&self.rows, near as usize, |row| line_of(row) < line);
        let rows = seek(&self.rows, first, |row| line_of(row) <= line);
        first as u32..rows as u32
    }

    /// The rows of one line of a whole file, `rows`, from the one that shows byte `at` of it on:
    /// looked for from row `near` on when it's on that or after it.
    pub fn file_rows_from(&self, rows: Range<u32>, at: u32, near: u32) -> Range<u32> {
        let of = &self.rows[rows.start as usize..rows.end as usize];
        let past = seek(
            of,
            near.saturating_sub(rows.start) as usize,
            |row| matches!(row.kind, RowKind::Code { from, .. } if from <= at),
        );
        rows.start + (past as u32).saturating_sub(1)..rows.end
    }
}

impl FileRows {
    /// No rows yet, of `code` laid out in `columns`.
    fn new(b: &Builder<'_>, code: &CodeBlock, columns: &Columns) -> Self {
        let mut mark = String::new();
        push_spaced(&mut mark, &b.g.wrap_mark);
        let (margin, lead) = (b.prefix_width, columns.lead);
        let end = margin.saturating_add(columns.avail);
        FileRows {
            text: code.text.clone(),
            first_unit: code.first_unit,
            wraps: b.params.code_wrap,
            margin,
            lead,
            inner: columns.inner,
            end,
            mark_width: text_width(&mark) as u16,
            mark,
            blanks: " ".repeat(usize::from(end.max(margin.saturating_add(lead)))),
            empty: Vec::new(),
            ends: Vec::new(),
        }
    }

    /// The column a row's text starts at: a wrapped line's `later` rows start after its mark.
    fn col(&self, later: bool) -> u16 {
        self.margin
            + match later {
                true => self.lead.max(self.mark_width),
                false => self.lead,
            }
    }

    /// The rows before `row` without a segment.
    fn empty_before(&self, row: u32) -> usize {
        self.empty.partition_point(|&r| r < row)
    }

    /// The segments on the rows before `row`, of `rows` rows.
    pub(super) fn segs_before(&self, row: u32, rows: usize) -> usize {
        let row = (row as usize).min(rows);
        row - self.empty_before(row as u32)
    }

    /// The row of segment `i`: the one with `i` rows with text before it.
    pub(super) fn seg_row(&self, i: usize) -> u32 {
        // `empty[k] - k` is the rows with text before the `k`th without, which never falls
        let (mut lo, mut hi) = (0, self.empty.len());
        while lo < hi {
            let mid = lo + (hi - lo) / 2;
            match self.empty[mid] as usize - mid <= i {
                true => lo = mid + 1,
                false => hi = mid,
            }
        }
        (i + lo) as u32
    }
}

/// Whether every byte of `line` is printable ASCII: a column a byte, shown as it is.
fn is_plain(line: &[u8]) -> bool {
    // 32 bytes a step with no exit inside, which vectorizes
    let odd = |b: u8| b.wrapping_sub(0x20) > 0x7e - 0x20;
    let (chunks, rest) = line.as_chunks::<32>();
    !chunks
        .iter()
        .any(|c| c.iter().fold(false, |m, &b| m | odd(b)))
        && !rest.iter().fold(false, |m, &b| m | odd(b))
}

/// The rows of whole file `code`'s lines from line `first` (0-based) on, which starts at byte
/// `at` of its text: all of them from `(0, 0)`, else those the file grew by (FEAT-027), after its
/// rows so far. Answers with the widest line's columns, those before it among them.
pub(super) fn layout_from(
    b: &mut Builder<'_>,
    code: &CodeBlock,
    (first, at): (u32, usize),
    columns: &Columns,
) -> usize {
    debug_assert!(b.pin.is_none(), "a whole file in an embed");
    let grown = b.out.file.take().filter(|_| first > 0);
    let mut widest = match &grown {
        Some(_) => (b.out.code.get(code.id as usize)).map_or(0, |i| usize::from(i.width)),
        None => 0,
    };
    let mut file = grown.unwrap_or_else(|| FileRows::new(b, code, columns));
    file.text = code.text.clone();

    let text: &str = &code.text;
    // its lines, as `code_lines` splits them
    let len = text.strip_suffix('\n').unwrap_or(text).len();
    let doc = b.doc;
    let mut links = &doc.code_links[doc.code_links.partition_point(|l| l.line < first)..];
    let (wraps, screen) = (b.params.code_wrap, b.screen);
    let (inner, rest) = (columns.inner.max(1), columns.rest.max(1));
    // a line that isn't shown as it's written, as it is shown
    let mut expanded = String::new();
    let (mut line, mut start) = (first, at);
    // a blank line alone is a line of a longer file's piece, and none of a file that is only it
    let blank = text == "\n" && doc.unit_count > 0;
    // past a `\n`, the last line may be empty
    while start < len || (start == len && (start > 0 || blank)) {
        let end = memchr::memchr(b'\n', &text.as_bytes()[start..len]).map_or(len, |n| start + n);
        let raw = &text[start..end];
        let raw = raw.strip_suffix('\r').unwrap_or(raw);
        let plain = is_plain(raw.as_bytes());
        let shown = match plain {
            true => raw,
            false => expand_tabs_in(raw, &mut expanded),
        };
        let nbsp = !plain && shown.contains(NBSP);
        let copied = nbsp || !std::ptr::eq(shown, raw);
        if copied && b.out.text.is_empty() {
            // room for the file's rest, which stays untouched where it isn't needed
            let left = len - start;
            room(&mut b.out.text, left + left / 4);
        }
        let on_line = match links.first() {
            Some(l) if l.line <= line => line_links(&mut links, line, raw, shown),
            _ => Vec::new(),
        };
        let src = LineRange::line(code.first_line + line);
        let mut row = |from: usize, to: usize| {
            let piece = &shown[from..to];
            for (link, bytes) in &on_line {
                let (s, e) = (bytes.start.max(from), bytes.end.min(to));
                if s < e {
                    let col = file.col(from > 0);
                    let at = |i: usize| col.saturating_add(text_width(&piece[..i - from]) as u16);
                    let joined = s == from && from > 0;
                    b.code_hit(at(s)..at(e), *link, joined, (!wraps).then_some(col));
                }
            }
            let (place, at) = match copied {
                true => (Place::Copy, b.out.text.len()),
                false => (Place::File, start + from),
            };
            if copied {
                push_spaced(&mut b.out.text, piece);
            }
            b.out.rows.push(Row {
                first_span: at as u32,
                src,
                kind: RowKind::Code {
                    block: code.id,
                    line,
                    from: from as u32,
                    place,
                },
            });
        };
        let (inner, rest) = (usize::from(inner), usize::from(rest));
        if !wraps || shown.len() <= inner {
            row(0, shown.len());
        } else if shown.is_ascii() {
            row(0, inner);
            let mut from = inner;
            while from < shown.len() {
                let to = (from + rest).min(shown.len());
                row(from, to);
                from = to;
            }
        } else {
            let mut from = 0;
            for piece in chunks(shown, inner as u16, rest as u16) {
                row(from, from + piece.len());
                from += piece.len();
            }
        }
        if screen {
            let last = b.out.rows.len() as u32 - 1;
            if shown.is_empty() {
                file.empty.push(last);
            } else if nbsp {
                file.ends.push((last, shown.len() as u32));
            }
        }
        if copied {
            b.out.text.push('\n');
        }
        widest = widest.max(match plain {
            true => raw.len(),
            false => text_width(shown),
        });
        line += 1;
        if end == len {
            break;
        }
        start = end + 1;
    }
    b.out.spans_end = b.out.text.len() as u32;
    b.out.file = Some(file);
    widest
}

/// The links on line `line`, taken off `links`, whose first is on it or before it: their bytes in
/// `shown`, the line `raw` as shown.
fn line_links(
    links: &mut &[CodeLink],
    line: u32,
    raw: &str,
    shown: &str,
) -> Vec<(LinkId, Range<usize>)> {
    let mut out = Vec::new();
    while let Some((l, rest)) = links.split_first()
        && l.line <= line
    {
        *links = rest;
        if l.line == line
            && let Some(bytes) = expanded(raw, shown, l.start as usize..l.end as usize)
        {
            out.push((l.link, bytes));
        }
    }
    out
}

/// Bytes `bytes` of `raw`, a line as read, in `line`, the line with its tabs expanded: where the
/// expanded text before them ends, as tab stops count from the line's start.
fn expanded(raw: &str, line: &str, bytes: Range<usize>) -> Option<Range<usize>> {
    raw.get(bytes.clone())?;
    // a line with nothing to expand is the line as read
    if line.as_ptr() == raw.as_ptr() {
        return Some(bytes);
    }
    let at = |i: usize| expand_tabs(&raw[..i]).len();
    let range = at(bytes.start)..at(bytes.end);
    line.get(range.clone()).map(|_| range)
}

/// Room for `n` bytes in `text`, empty, as the layout's other buffers take theirs.
fn room(text: &mut String, n: usize) {
    if text.capacity() < n - n / 8 {
        *text = String::new();
        text.reserve(n);
    }
}
