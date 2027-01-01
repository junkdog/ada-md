//! A [whole file](crate::doc::CodeBlock::whole_file)'s rows: a file of code, a log, a man page.
//! Its rows are its lines, or pieces of them, so its layout keeps none of them (LAY-018): it shares
//! the file's text, and where each row starts and ends follows from that and the columns. Every
//! `MARK_LINES` lines or `MARK_BYTES` bytes, a row's `Start` is kept, and a row is read by stepping
//! to it from the last one before it: a few dozen rows at most. Reading rows in order, a [`Reader`]
//! steps from one to the next.
//!
//! What a row draws around its text (the margin, the columns left of the code, the mark of a
//! wrapped line, the blanks out to the edge) and the stretch of its line a search finds are the same
//! for every row but for the text, and are made with it (LAY-016). A row of a line whose characters
//! aren't all shown as they are (tabs, control characters) is written out as shown when it's read.
//! An NBSP stays one, which paint shows as a space: the highlighting counts its two bytes (LAY-025).
//!
//! Kept a row at a time, an 80 MB log's rows took 25.5 MiB, and every tabbed line a copy.

use std::borrow::Cow;
use std::ops::Range;

use super::code::{Columns, TAB_STOP, expand_tabs, expand_tabs_in, needs_expanding};
use super::wrap::{alone, grapheme, text_width};
use super::{
    Builder, Layout, LineCol, NO_LINK, Row, RowKind, SearchSeg, Span, WindowCol, line_cols,
    push_spaced, seek,
};
use crate::doc::{CodeBlock, CodeId, CodeLink, InlineStyle, LineRange, LinkId, UnitId};
use crate::text::Text;
use crate::theme::StyleKey;

/// Lines from one kept [`Start`] to the next, about: it's the first line's, or the first row's of a
/// long line, this far from the last or [`MARK_BYTES`] from it. Few in a test, whose texts are short.
const MARK_LINES: u32 = if cfg!(test) { 3 } else { 16 };
/// Bytes from one kept [`Start`] to the next, likewise.
const MARK_BYTES: u32 = if cfg!(test) { 24 } else { 2048 };

/// The text whose rows are counted at a time by each of several threads, where there are two such
/// pieces or more: 35 µs of a log's, 300 of a Makefile's.
const PIECE: usize = if cfg!(test) { 40 } else { 512 << 10 };

/// What a whole file's rows are told from.
#[derive(Debug)]
pub struct FileRows {
    /// The file's text, shared with its document.
    text: Text,
    /// Its length without the `\n` that ends its last line.
    len: usize,
    block: CodeId,
    /// The source line of line 0.
    first_line: u32,
    /// The search unit of line 0.
    first_unit: UnitId,
    wraps: bool,
    /// Columns before the block: the page's margin.
    margin: u16,
    /// Columns of the block left of a line.
    lead: u16,
    /// The columns a line gets: where it wraps, its first row's.
    inner: u16,
    /// A wrapped line's later rows'.
    rest: u16,
    /// Where the block ends.
    end: u16,
    /// A wrapped line's mark, as shown, and its columns.
    mark: String,
    mark_width: u16,
    /// As many blanks as a row has columns.
    blanks: String,
    /// Row starts, in order, the first row's first.
    marks: Vec<Start>,
    /// Past the last row: how many rows there are, lines, and rows without text.
    past: Start,
}

/// Where a row starts.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Start {
    row: u32,
    /// Its line, from 0.
    line: u32,
    /// The byte of the file it starts at. A tab shown on two rows starts the second too.
    at: u32,
    /// The byte of its line, as shown, it starts at.
    from: u32,
    /// The rows before it without text, which have no search segment.
    empty: u32,
    /// The columns of its line before it, past the last tab stop: a tab it starts with, the rest of
    /// one or not, shows as the blanks to the next.
    col: u8,
}

impl Start {
    const FIRST: Start = Start {
        row: 0,
        line: 0,
        at: 0,
        from: 0,
        empty: 0,
        col: 0,
    };

    /// The search segments on the rows before it.
    fn segs(&self) -> u32 {
        self.row - self.empty
    }
}

/// A row: where it starts, and where the next does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FileRow {
    start: Start,
    next: Start,
    /// The byte of its line, as shown, it ends at.
    to: u32,
    /// Whether its text is shown as it's written.
    as_written: bool,
    /// Whether it's the last there is.
    last: bool,
}

impl FileRow {
    /// Whether the row after it goes on with its line.
    fn goes_on(&self) -> bool {
        self.next.line == self.start.line
    }

    fn is_empty(&self) -> bool {
        self.to == self.start.from
    }
}

/// A piece of a row's text, and the text after it as far as it goes (the layout's, a line's), so
/// that a short piece can be copied at a fixed size.
#[derive(Clone, Copy, Debug)]
pub struct Cut<'a> {
    pub text: &'a str,
    /// From the piece's start on.
    pub rest: &'a [u8],
}

/// A whole file's row's text, as shown.
pub struct Shown<'a> {
    /// The file's text from the row's on, or the row's written out, with blanks after it.
    from: Cow<'a, str>,
    len: usize,
}

impl Shown<'_> {
    pub fn text(&self) -> &str {
        &self.from[..self.len]
    }

    fn cut(&self) -> Cut<'_> {
        Cut {
            text: self.text(),
            rest: self.from.as_bytes(),
        }
    }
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

/// A row of any layout, read: a whole file's with what it's told from.
#[derive(Clone, Copy)]
pub struct ReadRow<'a> {
    /// Its number.
    pub r: u32,
    pub row: Row,
    file: Option<(&'a FileRows, FileRow)>,
}

impl<'a> ReadRow<'a> {
    /// A whole file's row's text, as shown; none of another layout's.
    pub fn shown(&self) -> Option<Shown<'a>> {
        self.file.map(|(file, row)| file.shown(&row))
    }

    /// A whole file's row as spans, as a block of code in a note has them: the margin, the columns
    /// left of the code or a wrapped line's mark, the code, `shown`, and blanks to the edge. None of
    /// another layout's.
    pub fn spans<'s>(&self, shown: &'s Shown<'a>) -> Option<FileSpans<'s>>
    where
        'a: 's,
    {
        self.file.map(|(file, row)| file.spans(&row, shown))
    }

    /// The search segment of a whole file's row; none of one without text, or of another layout's.
    pub fn seg(&self) -> Option<SearchSeg> {
        self.file.and_then(|(file, row)| file.seg(&row))
    }

    /// The whole line a whole file's row is of, as written, without its line end; none of another
    /// layout's.
    pub fn line(&self) -> Option<&'a str> {
        self.file.map(|(file, row)| file.line(&row))
    }

    /// Whether it's a later row of a whole file's line; none of another layout's.
    pub fn later(&self) -> Option<bool> {
        self.file.map(|(_, row)| row.start.from > 0)
    }
}

/// Reads a layout's rows, each from the one read last when it's a little after it: a whole file's
/// are told from one another ([`FileRows`]), and any other layout's looked up. As an iterator, the
/// rows after the one read last, or from the first on: the only way to read those of a whole file
/// that weren't counted ([`layout_print`](super::layout_print)'s `in_order`).
pub struct Reader<'a> {
    layout: &'a Layout,
    walk: Option<Walk<'a>>,
    /// The row after the one read last.
    next: u32,
}

impl<'a> Reader<'a> {
    /// Row `r`, which the layout has.
    pub fn read(&mut self, r: u32) -> ReadRow<'a> {
        self.next = r + 1;
        let Some(file) = &self.layout.file else {
            let row = self.layout.rows[r as usize];
            return ReadRow { r, row, file: None };
        };
        let walk = self.walk.get_or_insert_with(|| Walk::new(file));
        walk.go_to_row(r);
        walk.read()
    }
}

impl<'a> Iterator for Reader<'a> {
    type Item = ReadRow<'a>;

    fn next(&mut self) -> Option<ReadRow<'a>> {
        let Some(file) = &self.layout.file else {
            let r = self.next;
            let row = *self.layout.rows.get(r as usize)?;
            self.next += 1;
            return Some(ReadRow { r, row, file: None });
        };
        match &mut self.walk {
            Some(walk) if walk.row.last => None,
            Some(walk) => {
                walk.step();
                Some(walk.read())
            }
            None if file.marks.is_empty() => None,
            walk => Some(walk.insert(Walk::new(file)).read()),
        }
    }
}

/// A whole file's rows in order.
pub struct Walk<'a> {
    file: &'a FileRows,
    row: FileRow,
    /// The first kept start after the row.
    mark: usize,
}

impl<'a> Walk<'a> {
    /// From the first row of `file`, which has one.
    fn new(file: &'a FileRows) -> Self {
        Walk {
            file,
            row: file.read(Start::FIRST),
            mark: 1,
        }
    }

    /// Go on to the first row whose end `before` isn't true of, from the last kept start it's true
    /// of: from this row on when that's before it.
    fn seek(&mut self, before: impl Fn(&Start) -> bool) {
        let marks = &self.file.marks;
        if !before(&self.row.start) {
            *self = Walk::new(self.file);
        }
        if marks.get(self.mark).is_some_and(&before) {
            self.mark = seek(marks, self.mark, &before);
            self.row = self.file.read(marks[self.mark - 1]);
        }
        while self.row.next.row < self.file.past.row && before(&self.row.next) {
            self.step();
        }
    }

    /// Go on to the next row, which there is.
    fn step(&mut self) {
        self.row = self.file.read(self.row.next);
        let marks = &self.file.marks;
        self.mark += usize::from(
            marks
                .get(self.mark)
                .is_some_and(|m| m.row <= self.row.start.row),
        );
    }

    fn read(&self) -> ReadRow<'a> {
        ReadRow {
            r: self.row.start.row,
            row: self.file.row(&self.row.start),
            file: Some((self.file, self.row)),
        }
    }

    fn go_to_row(&mut self, r: u32) {
        debug_assert!(r < self.file.past.row, "row {r} of {}", self.file.past.row);
        if r != self.row.start.row {
            self.seek(|s| s.row <= r);
        }
    }

    /// Go to the row that shows byte `at` of unit `unit`, as shown: the last row of its line that
    /// starts on it or before it.
    pub fn go_to_byte(&mut self, unit: UnitId, at: u32) {
        let line = unit.saturating_sub(self.file.first_unit);
        self.seek(|s| (s.line, s.from) <= (line, at));
    }

    /// Go on to the next row of the same line, if there is one.
    pub fn go_on(&mut self) -> bool {
        let more = self.row.goes_on();
        if more {
            self.step();
        }
        more
    }

    /// The row's number and search segment; none of one without text.
    pub fn seg(&self) -> Option<(u32, SearchSeg)> {
        let seg = self.file.seg(&self.row)?;
        Some((self.row.start.row, seg))
    }
}

impl Layout {
    /// Whether the layout is a whole file's, its rows not kept.
    pub fn is_file(&self) -> bool {
        self.file.is_some()
    }

    /// A reader of its rows.
    pub fn reader(&self) -> Reader<'_> {
        Reader {
            layout: self,
            walk: None,
            next: 0,
        }
    }

    /// A whole file's rows from the first on, if it has any; none of another layout's.
    pub fn file_walk(&self) -> Option<Walk<'_>> {
        let file = self.file.as_ref().filter(|f| f.past.row > 0)?;
        Some(Walk::new(file))
    }

    /// The rows of a whole file that show search unit `unit`.
    pub fn file_unit_rows(&self, unit: UnitId) -> Range<u32> {
        let line = (self.file.as_ref()).and_then(|f| unit.checked_sub(f.first_unit));
        line.map_or(0..0, |line| self.file_line_rows(line))
    }

    /// The rows of line `line`, from 0, of a whole file.
    pub(super) fn file_line_rows(&self, line: u32) -> Range<u32> {
        let Some(file) = &self.file else {
            return 0..0;
        };
        if line >= file.past.line {
            return file.past.row..file.past.row;
        }
        file.find(|s| (s.line, s.from) <= (line, 0)).row..file.after(|s| s.line <= line).row
    }

    /// The rows of the source lines from `line` on that a whole file has, as
    /// [`Layout::row_for_line`] looks for them.
    pub(super) fn file_row_for_line(&self, line: u32) -> Option<u32> {
        let file = self.file.as_ref()?;
        let line = line.saturating_sub(file.first_line);
        (line < file.past.line).then(|| self.file_line_rows(line).start)
    }
}

impl FileRows {
    /// No rows yet, of `code` laid out in `columns`.
    fn new(b: &Builder<'_>, code: &CodeBlock, columns: &Columns, marks: Vec<Start>) -> Self {
        let mut mark = String::new();
        push_spaced(&mut mark, &b.g.wrap_mark);
        let (margin, lead) = (b.prefix_width, columns.lead);
        let end = margin.saturating_add(columns.avail);
        FileRows {
            text: code.text.clone(),
            len: 0,
            block: code.id,
            first_line: code.first_line,
            first_unit: code.first_unit,
            wraps: b.params.code_wrap,
            margin,
            lead,
            inner: columns.inner.max(1),
            rest: columns.rest.max(1),
            end,
            mark_width: text_width(&mark) as u16,
            mark,
            blanks: " ".repeat(usize::from(end.max(margin.saturating_add(lead)))),
            marks,
            past: Start::FIRST,
        }
    }

    /// Without its rows and its text, which may be another file's by now: the buffer is left, for
    /// the next layout's.
    pub(super) fn emptied(mut self) -> Self {
        self.marks.clear();
        self.past = Start::FIRST;
        self.text = Text::default();
        self.len = 0;
        self
    }

    pub(super) fn row_count(&self) -> u32 {
        self.past.row
    }

    /// The rows with text.
    pub(super) fn seg_count(&self) -> u32 {
        self.past.segs()
    }

    /// The last row start `before` is true of, the first at least.
    fn find(&self, before: impl Fn(&Start) -> bool) -> Start {
        let marks = &self.marks;
        let mut start = match marks.partition_point(&before).checked_sub(1) {
            Some(i) => marks[i],
            None => return Start::FIRST,
        };
        while start.row < self.past.row {
            let next = self.read(start).next;
            if next.row >= self.past.row || !before(&next) {
                break;
            }
            start = next;
        }
        start
    }

    /// The first row start `before` isn't true of, or past the last row.
    fn after(&self, before: impl Fn(&Start) -> bool) -> Start {
        let start = self.find(&before);
        match start.row < self.past.row && before(&start) {
            true => self.read(start).next,
            false => start,
        }
    }

    /// Row `r` as any layout's is, if there is one: told from where it starts, stepping only over
    /// the rows before it from the last kept start. Reading row `r` itself would go through all of
    /// a line that doesn't wrap, once for each match on it that's painted.
    pub(super) fn get(&self, r: u32) -> Option<Row> {
        if r >= self.past.row {
            return None;
        }
        let marks = &self.marks;
        let mut start = match marks.partition_point(|s| s.row <= r).checked_sub(1) {
            Some(i) => marks[i],
            None => Start::FIRST,
        };
        while start.row < r {
            start = self.read(start).next;
        }
        Some(self.row(&start))
    }

    /// The row that starts at `start` as any layout's is.
    fn row(&self, start: &Start) -> Row {
        Row {
            first_span: 0,
            src: LineRange::line(self.first_line + start.line),
            kind: RowKind::Code {
                block: self.block,
                line: start.line,
                from: start.from,
            },
        }
    }

    /// The search segments on the rows before `row`.
    pub(super) fn segs_before(&self, row: u32) -> u32 {
        match row < self.past.row {
            true => self.find(|s| s.row <= row).segs(),
            false => self.past.segs(),
        }
    }

    /// The row of segment `i`: the one with `i` rows with text before it.
    pub(super) fn seg_row(&self, i: usize) -> u32 {
        // of the rows with `i` before them, the last: those before it have no text
        self.find(|s| s.segs() as usize <= i).row
    }

    /// The text its lines are told from.
    fn lines(&self) -> &str {
        &self.text[..self.len]
    }

    /// The line `row` is of, as [`crate::doc::code_lines`] splits them.
    fn line(&self, row: &FileRow) -> &str {
        let (text, at) = (self.lines(), row.start.at as usize);
        let (before, after) = text.as_bytes().split_at(at);
        let from = memchr::memrchr(b'\n', before).map_or(0, |i| i + 1);
        let to = memchr::memchr(b'\n', after).map_or(text.len(), |i| at + i);
        let line = &text[from..to];
        line.strip_suffix('\r').unwrap_or(line)
    }

    /// The row that starts at `start`.
    fn read(&self, start: Start) -> FileRow {
        let room = match (self.wraps, start.from) {
            (false, _) => None,
            (true, 0) => Some(usize::from(self.inner)),
            (true, _) => Some(usize::from(self.rest)),
        };
        step((&self.text, self.len), start, room)
    }

    /// The column a row's text starts at: a wrapped line's `later` rows start after its mark.
    fn col(&self, later: bool) -> u16 {
        self.margin
            + match later {
                true => self.lead.max(self.mark_width),
                false => self.lead,
            }
    }

    fn shown(&self, row: &FileRow) -> Shown<'_> {
        let len = (row.to - row.start.from) as usize;
        let written = &self.text[row.start.at as usize..];
        if row.as_written {
            return Shown {
                from: Cow::Borrowed(written),
                len,
            };
        }
        /// Past a short piece's end, so that it's copied as one of the file's is.
        const PAD: &str = "                                ";
        let mut out = String::with_capacity(len + PAD.len());
        // bytes read, bytes of the line shown so far, and the column there
        let (mut i, mut at, mut col) = (0, 0, usize::from(row.start.col));
        while at < len {
            // printable ASCII copied a run at a time
            let left = written.len().min(i + len - at);
            let run = alone(&written[i..], plain_run(&written.as_bytes()[i..left]));
            if run > 0 {
                out.push_str(&written[i..i + run]);
                (i, at, col) = (i + run, at + run, col + run);
                continue;
            }
            let Some(c) = written[i..].chars().next() else {
                break;
            };
            if c == '\t' {
                let blanks = (TAB_STOP - col % TAB_STOP).min(len - at);
                out.push_str(&PAD[..blanks]);
                (i, at, col) = (i + 1, at + blanks, col + blanks);
            } else if c.is_control() {
                out.push(' ');
                (i, at, col) = (i + c.len_utf8(), at + 1, col + 1);
            } else {
                let (bytes, cols) = grapheme(&written[i..]);
                out.push_str(&written[i..i + bytes]);
                (i, at, col) = (i + bytes, at + bytes, col + cols);
            }
        }
        let len = out.len();
        out.push_str(PAD);
        Shown {
            from: Cow::Owned(out),
            len,
        }
    }

    fn spans<'s>(&'s self, row: &FileRow, shown: &'s Shown<'_>) -> FileSpans<'s> {
        let mut out = FileSpans::new();
        // `blanks` is as long as a row, which no run of them passes
        let blank = |out: &mut FileSpans<'s>, n: u16, key| {
            out.push(&self.blanks, usize::from(n), n, key);
        };
        let later = row.start.from > 0;
        blank(&mut out, self.margin, StyleKey::Text);
        if later {
            let mark = &self.mark;
            out.push(mark, mark.len(), self.mark_width, StyleKey::CodeWrapMark);
            let left = self.lead.saturating_sub(self.mark_width);
            blank(&mut out, left, StyleKey::CodeBlock);
        } else {
            blank(&mut out, self.lead, StyleKey::CodeBlock);
        }
        let mut col = self.col(later);
        let cut = shown.cut();
        if !cut.text.is_empty() {
            let width = if self.wraps {
                text_width(cut.text) as u16
            } else {
                // the whole line, in a span `inner` columns wide that paint slices
                self.inner
            };
            let at = out.len;
            out.spans[at] = (cut, span(width, StyleKey::CodeText));
            out.len += 1;
            col = col.saturating_add(width);
        }
        blank(&mut out, self.end.saturating_sub(col), StyleKey::CodeBlock);
        out
    }

    fn seg(&self, row: &FileRow) -> Option<SearchSeg> {
        (!row.is_empty()).then(|| SearchSeg {
            unit: self.first_unit + row.start.line,
            start: row.start.from,
            end: row.to,
            col: self.col(row.start.from > 0).into(),
        })
    }
}

/// Whether a byte is printable ASCII: a column of its own, shown as it is.
fn printable(b: u8) -> bool {
    b.wrapping_sub(0x20) <= 0x7e - 0x20
}

/// Whether every byte of `line` is printable ASCII.
fn is_plain(line: &[u8]) -> bool {
    // 32 bytes a step with no exit inside, which vectorizes
    let (chunks, rest) = line.as_chunks::<32>();
    !chunks
        .iter()
        .any(|c| c.iter().fold(false, |m, &b| m | !printable(b)))
        && !rest.iter().fold(false, |m, &b| m | !printable(b))
}

/// How many bytes of printable ASCII `b` starts with.
fn plain_run(b: &[u8]) -> usize {
    let (chunks, _) = b.as_chunks::<32>();
    let plain = |c: &[u8; 32]| !c.iter().fold(false, |m, &b| m | !printable(b));
    let mut n = 32 * chunks.iter().take_while(|c| plain(c)).count();
    // then eight bytes a step, the first that isn't found by its bit: a short line's end, sought a
    // byte at a time, was most of reading its row
    const ONES: u64 = 0x0101_0101_0101_0101;
    let (words, _) = b[n..].as_chunks::<8>();
    for word in words {
        let x = u64::from_le_bytes(*word);
        // the high bit of each byte under 0x20, or over 0x7e: right up to the first such byte, as
        // only that one borrows from or carries into those after it
        let odd = (x.wrapping_sub(ONES * 0x20) | x.wrapping_add(ONES) | x) & (ONES * 0x80);
        if odd != 0 {
            return n + odd.trailing_zeros() as usize / 8;
        }
        n += 8;
    }
    n + b[n..].iter().take_while(|&&b| printable(b)).count()
}

/// How a line ends.
#[derive(Clone, Copy)]
struct End {
    /// The bytes that end it: a `\n`, with the `\r` before it, or the `\r` that ends the text.
    bytes: u32,
    /// Whether the text ends with it.
    last: bool,
}

/// How a line ends at the start of `b`, the rest of the text, if it does there.
fn line_end(b: &[u8]) -> Option<End> {
    let (bytes, last) = match b {
        [] => (0, true),
        [b'\r'] => (1, true),
        [b'\n', ..] => (1, false),
        [b'\r', b'\n', ..] => (2, false),
        _ => return None,
    };
    Some(End { bytes, last })
}

/// The row of the first `len` bytes of `text`, a file's without its last `\n`, that starts at
/// `start`: as many graphemes as fit in `room` columns, one at least; the rest of the line with no
/// room given. Cut where [`chunks`](super::code) cuts the line as shown.
fn step((text, len): (&str, usize), start: Start, room: Option<usize>) -> FileRow {
    let b = &text.as_bytes()[start.at as usize..len];
    let row = |bytes: usize, shown: usize, cols: usize, as_written: bool, ends: Option<End>| {
        let to = start.from + shown as u32;
        let (row, at) = (start.row + 1, start.at + bytes as u32);
        let next = match ends {
            Some(end) => Start {
                row,
                line: start.line + 1,
                at: at + end.bytes,
                from: 0,
                empty: start.empty + u32::from(to == start.from),
                col: 0,
            },
            None => Start {
                row,
                at,
                from: to,
                col: ((usize::from(start.col) + cols) % TAB_STOP) as u8,
                ..start
            },
        };
        FileRow {
            start,
            next,
            to,
            as_written,
            last: ends.is_some_and(|end| end.last),
        }
    };
    // most rows are printable ASCII out to their end
    let Some(room) = room else {
        let n = plain_run(b);
        if let Some(end) = line_end(&b[n..]) {
            return row(n, n, n, true, Some(end));
        }
        return step_past_ascii(&text[..len], start, usize::MAX, n, row);
    };
    let n = plain_run(&b[..b.len().min(room + 1)]);
    if n > room {
        return row(room, room, room, true, None);
    }
    if let Some(end) = line_end(&b[n..]) {
        return row(n, n, n, true, Some(end));
    }
    step_past_ascii(&text[..len], start, room, n, row)
}

/// [`step`] past the row's first `n` bytes, printable ASCII that fits, a grapheme at a time.
#[inline(never)]
fn step_past_ascii(
    text: &str,
    start: Start,
    room: usize,
    n: usize,
    row: impl Fn(usize, usize, usize, bool, Option<End>) -> FileRow,
) -> FileRow {
    let rest = &text[start.at as usize..];
    let b = rest.as_bytes();
    let n = alone(rest, n);
    // bytes read, bytes shown and columns of them
    let (mut i, mut shown, mut used) = (n, n, n);
    let mut as_written = true;
    loop {
        if let Some(end) = line_end(&b[i..]) {
            return row(i, shown, used, as_written, Some(end));
        }
        let left = room.saturating_sub(used);
        let run = plain_run(&b[i..b.len().min(i.saturating_add(left))]);
        let run = alone(&rest[i..], run);
        if run > 0 {
            (i, shown, used) = (i + run, shown + run, used + run);
            continue;
        }
        let c = rest[i..].chars().next().expect("a character starts here");
        if c == '\t' {
            let blanks = TAB_STOP - (usize::from(start.col) + used) % TAB_STOP;
            let fit = match shown {
                0 => blanks.min(left.max(1)),
                _ => blanks.min(left),
            };
            as_written = false;
            (shown, used) = (shown + fit, used + fit);
            if fit < blanks {
                return row(i, shown, used, as_written, None);
            }
            i += 1;
            continue;
        }
        let (read, bytes, cols) = match c.is_control() {
            true => (c.len_utf8(), 1, 1),
            false => {
                let (len, cols) = grapheme(&rest[i..]);
                (len, len, cols)
            }
        };
        if used + cols > room && shown > 0 {
            return row(i, shown, used, as_written, None);
        }
        as_written &= !c.is_control();
        (i, shown, used) = (i + read, shown + bytes, used + cols);
    }
}

/// The columns of `line`, ASCII, as shown, and its bytes.
fn ascii_shown_len(line: &[u8]) -> usize {
    let (mut cols, mut from) = (0, 0);
    for tab in memchr::memchr_iter(b'\t', line) {
        cols += tab - from;
        cols += TAB_STOP - cols % TAB_STOP;
        from = tab + 1;
    }
    cols + line.len() - from
}

/// Tell the rows of whole file `code`'s lines from line `first` (0-based) on, which starts at byte
/// `at` of its text: all of them from `(0, 0)`, else those the file grew by (FEAT-027), after its
/// rows so far. Answers with the widest line's columns, those before it among them. Where the rows
/// are only read in order ([`Builder::counts`]), they aren't counted, nor the widest line sought.
pub(super) fn layout_from(
    b: &mut Builder<'_>,
    code: &CodeBlock,
    (first, at): (u32, usize),
    columns: &Columns,
) -> usize {
    debug_assert!(b.pin.is_none(), "a whole file in an embed");
    let old = b.out.file.take();
    let mut widest = 0;
    let mut file = match old {
        Some(grown) if first > 0 => {
            widest = (b.out.code.get(code.id as usize)).map_or(0, |i| i.width as usize);
            grown
        }
        old => {
            let marks = old.map(|f| f.emptied().marks).unwrap_or_default();
            FileRows::new(b, code, columns, marks)
        }
    };
    let text: &str = &code.text;
    // its lines, as `code_lines` splits them
    let len = text.strip_suffix('\n').unwrap_or(text).len();
    (file.text, file.len) = (code.text.clone(), len);
    // a blank line alone is a line of a longer file's piece, and none of a file that is only it
    if len > 0 || (text == "\n" && b.doc.unit_count > 0) {
        let from = Start {
            line: first,
            at: at as u32,
            from: 0,
            col: 0,
            ..file.past
        };
        if b.counts {
            widest = widest.max(file.count_from(from));
        } else {
            file.marks.push(from);
        }
    }
    if b.screen {
        link_hits(b, &file, first);
    }
    b.out.file = Some(file);
    widest
}

/// The hits of the links on whole file `file`'s lines from line `first` on (FEAT-029).
fn link_hits(b: &mut Builder<'_>, file: &FileRows, first: u32) {
    let doc = b.doc;
    let mut links = &doc.code_links[doc.code_links.partition_point(|l| l.line < first)..];
    while let Some(line) = links.first().map(|l| l.line)
        && line < file.past.line
    {
        let mut at = file.find(|s| (s.line, s.from) <= (line, 0));
        let rest = &file.lines()[at.at as usize..];
        let end = memchr::memchr(b'\n', rest.as_bytes()).unwrap_or(rest.len());
        let raw = rest[..end].strip_suffix('\r').unwrap_or(&rest[..end]);
        let shown = expand_tabs(raw);
        let on_line = line_links(&mut links, line, raw, &shown);
        while at.line == line {
            let row = file.read(at);
            let (from, to) = (row.start.from as usize, row.to as usize);
            for (link, bytes) in &on_line {
                let (s, e) = (bytes.start.max(from), bytes.end.min(to));
                if s < e {
                    let col = LineCol::from(file.col(from > 0));
                    let at = |i| col.saturating_add(line_cols(text_width(&shown[from..i])));
                    let joined = s == from && from > 0;
                    let window = (!file.wraps).then(|| WindowCol::new(col));
                    b.code_hit(row.start.row, at(s)..at(e), *link, joined, window);
                }
            }
            at = row.next;
        }
    }
}

/// Rows counted: those of some lines of a file, from the first of them on.
struct Counted {
    marks: Vec<Start>,
    /// Past the last of them.
    past: Start,
    /// The widest line's columns.
    widest: usize,
}

impl Counted {
    /// Keep `start` when it's far enough from the last kept.
    fn keep(&mut self, start: Start) {
        let far = self
            .marks
            .last()
            .is_none_or(|m| start.line - m.line >= MARK_LINES || start.at - m.at >= MARK_BYTES);
        if far {
            self.marks.push(start);
        }
    }
}

impl FileRows {
    /// Count the rows of the lines from `from` on, after those counted: on the [crew](crate::crew)
    /// when there's enough text, a [`PIECE`] of it at a time, as where a line's rows start and end
    /// doesn't depend on the lines before it. Answers with the widest of them.
    fn count_from(&mut self, from: Start) -> usize {
        let mut marks = std::mem::take(&mut self.marks);
        // where each piece starts, and the end: on the first line start a piece's bytes past the last,
        // found in order, so that a line of megabytes is looked through once
        let end = self.len + 1;
        let mut cuts = vec![from.at as usize];
        if crate::cores() > 1 {
            let text = self.lines().as_bytes();
            while let Some(&last) = cuts.last()
                && last + 2 * PIECE <= self.len
            {
                let before = last + PIECE - 1;
                let next = memchr::memchr(b'\n', &text[before..]);
                cuts.push(next.map_or(end, |n| before + n + 1));
            }
        }
        if cuts.last() != Some(&end) {
            cuts.push(end);
        }
        if let [_, _] = cuts[..] {
            let counted = self.count(from, end, marks);
            (self.marks, self.past) = (counted.marks, counted.past);
            return counted.widest;
        }

        let counted = crate::crew::pieces(cuts.len() - 1, |k| {
            let start = Start {
                at: cuts[k] as u32,
                ..Start::FIRST
            };
            self.count(start, cuts[k + 1], Vec::new())
        });
        marks.reserve(counted.iter().map(|piece| piece.marks.len()).sum());
        let (mut past, mut widest) = (from, 0);
        for piece in counted {
            let after = |s: Start| Start {
                row: past.row + s.row,
                line: past.line + s.line,
                empty: past.empty + s.empty,
                ..s
            };
            marks.extend(piece.marks.into_iter().map(after));
            past = after(piece.past);
            widest = widest.max(piece.widest);
        }
        (self.marks, self.past) = (marks, past);
        widest
    }

    /// Count the rows of the lines that start at `start` and before byte `to`, the starts kept put
    /// after `marks`.
    fn count(&self, mut start: Start, to: usize, marks: Vec<Start>) -> Counted {
        let text = self.lines();
        let (inner, rest) = (usize::from(self.inner), usize::from(self.rest));
        // a line past ASCII that isn't shown as it's written, as it is shown
        let mut expanded = String::new();
        let mut out = Counted {
            marks,
            past: start,
            widest: 0,
        };
        // past a `\n`, the last line may be empty
        while (start.at as usize) < to {
            let from = start.at as usize;
            let line = &text[from..];
            let len = memchr::memchr(b'\n', line.as_bytes()).unwrap_or(line.len());
            let raw = line[..len].strip_suffix('\r').unwrap_or(&line[..len]);
            out.keep(start);

            // its columns as shown, and its bytes, as many in ASCII
            let plain = is_plain(raw.as_bytes());
            let ascii = plain || raw.is_ascii();
            let (wide, bytes) = if plain {
                (raw.len(), raw.len())
            } else if ascii {
                let cols = ascii_shown_len(raw.as_bytes());
                (cols, cols)
            } else {
                let shown = expand_tabs_in(raw, &mut expanded);
                (text_width(shown), shown.len())
            };
            out.widest = out.widest.max(wide);

            // one row, or rows a column a byte, or those its characters make
            let one = !self.wraps || bytes <= inner;
            if !one && plain {
                let rows = (bytes - inner).div_ceil(rest);
                // a kept start every so many of its rows
                let every = (MARK_BYTES as usize).div_ceil(rest);
                for k in (every..=rows).step_by(every) {
                    let from = inner + (k - 1) * rest;
                    out.marks.push(Start {
                        row: start.row + k as u32,
                        at: start.at + from as u32,
                        from: from as u32,
                        col: (from % TAB_STOP) as u8,
                        ..start
                    });
                }
                start.row += rows as u32;
            } else if !one && ascii && raw.len() < MARK_BYTES as usize {
                start.row += (bytes - inner).div_ceil(rest) as u32;
            } else if !one {
                loop {
                    let next = self.read(start).next;
                    if next.line > start.line {
                        break;
                    }
                    start = next;
                    out.keep(start);
                }
            }
            start = Start {
                row: start.row + 1,
                line: start.line + 1,
                at: (from + len) as u32 + 1,
                from: 0,
                empty: start.empty + u32::from(bytes == 0),
                col: 0,
            };
        }
        out.past = start;
        out
    }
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
    if !needs_expanding(raw) {
        return Some(bytes);
    }
    let at = |i: usize| expand_tabs(&raw[..i]).len();
    let range = at(bytes.start)..at(bytes.end);
    line.get(range.clone()).map(|_| range)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The run ends at the first byte that isn't printable ASCII, whatever it is, wherever it falls
    /// against the 32- and 8-byte steps, and whatever comes after it.
    #[test]
    fn plain_runs_end_at_the_first_odd_byte() {
        let odds: Vec<u8> = (0..=255).filter(|&b| !printable(b)).collect();
        for len in 0..80 {
            let plain: Vec<u8> = (0..len).map(|i| b' ' + (i * 7 % 95) as u8).collect();
            assert_eq!(plain_run(&plain), len);
            for at in 0..len {
                // Miri takes over half an hour for them all: four odd bytes at each place, another
                // four at the next, so every one of them still falls on many places
                let some: Vec<u8> = match cfg!(miri) {
                    true => (0..4)
                        .map(|j| odds[(at * 7 + len * 3 + j * 41) % odds.len()])
                        .collect(),
                    false => odds.clone(),
                };
                for odd in some {
                    let mut b = plain.clone();
                    b[at] = odd;
                    assert_eq!(plain_run(&b), at, "{odd:#x} at {at} of {len}");
                    if let Some(next) = b.get_mut(at + 1) {
                        *next = 0xff;
                        assert_eq!(plain_run(&b), at, "{odd:#x} at {at} of {len}");
                    }
                }
            }
        }
    }
}
