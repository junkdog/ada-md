//! Layout (architecture §3): `Doc` + [`LayoutParams`] → rows of [`StyleKey`]'d spans. Every row
//! carries the source lines it renders (ADR-02); colors are resolved later, at paint (ADR-03).

mod code;
mod diagram;
pub mod file;
mod sideways;
mod splice;
mod table;
pub mod wrap;

pub(crate) use code::expanded_cols;
pub use code::{
    TAB_STOP, block_needs_expanding, expand_block, expand_tabs, expand_tabs_in, expand_tabs_onto,
    needs_expanding,
};

#[cfg(test)]
mod tests;

use std::borrow::Cow;
use std::mem;
use std::ops::Range;
use std::sync::OnceLock;

use crate::geom::Size;
use unicode_width::UnicodeWidthStr;

use crate::doc::{
    AnchorId, Block, BlockKind, Callout, CodeBlock, CodeId, Doc, Embed, InlineStyle, Inlines,
    LineRange, LinkId, List, Properties, Run, Table, TableId, UnitId,
};
use crate::images;
use crate::theme::{Glyphs, StyleKey};
use file::FileRows;
pub use file::{ReadRow, Reader};
pub use sideways::{LineCol, Sideways, WindowCol, line_cols, unshifted};
pub use splice::{Cut, splice};
pub(crate) use splice::{put, reserve};
use table::ColMeasure;
pub use table::Sort;
pub(crate) use table::has_second;
use wrap::{Line, NBSP, PAD, Seg, Wrapped, text_width};

/// How tables render; `t` cycles it for the whole session (ADR-11, plan Q12).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum TableMode {
    /// A grid when the words fit, otherwise record cards.
    #[default]
    Auto,
    /// Always a grid, breaking words if it must.
    Grid,
    /// Always record cards.
    Records,
}

impl TableMode {
    pub fn next(self) -> Self {
        match self {
            TableMode::Auto => TableMode::Grid,
            TableMode::Grid => TableMode::Records,
            TableMode::Records => TableMode::Auto,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            TableMode::Auto => "auto",
            TableMode::Grid => "grid",
            TableMode::Records => "records",
        }
    }
}

/// Which files number their rows by source line, left of the margin; `#` toggles them for the
/// kind of file shown. Each mode covers the ones before it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub enum LineNumbers {
    #[default]
    Off,
    /// Code and text files, whose rows map to their lines one to one.
    Code,
    /// Markdown too.
    All,
}

impl LineNumbers {
    pub fn parse(name: &str) -> Option<Self> {
        match name {
            "off" => Some(LineNumbers::Off),
            "code" => Some(LineNumbers::Code),
            "all" => Some(LineNumbers::All),
            _ => None,
        }
    }

    /// As the config file and `-n` spell it: the inverse of [`LineNumbers::parse`].
    pub fn spelling(self) -> &'static str {
        match self {
            LineNumbers::Off => "off",
            LineNumbers::Code => "code",
            LineNumbers::All => "all",
        }
    }

    /// Show or hide the numbers of the kind of file shown, keeping the other kind as it is.
    pub fn toggle(self, code: bool) -> Self {
        match (code, self) {
            (true, LineNumbers::Off) => LineNumbers::Code,
            (true, _) => LineNumbers::Off,
            (false, LineNumbers::All) => LineNumbers::Code,
            (false, _) => LineNumbers::All,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            LineNumbers::Off => "off",
            LineNumbers::Code => "code files",
            LineNumbers::All => "all files",
        }
    }
}

/// How a note's properties show (ADR-46): `p` hides them or shows them again for the session,
/// and `[markdown] properties` says how they start.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum PropertiesMode {
    /// A compact block of key and value rows.
    #[default]
    Show,
    Hide,
    /// The front matter as written, highlighted as YAML or TOML.
    Source,
}

impl PropertiesMode {
    pub const NAMES: &[&str] = &["show", "hide", "source"];

    pub fn parse(name: &str) -> Option<Self> {
        match name {
            "show" => Some(PropertiesMode::Show),
            "hide" => Some(PropertiesMode::Hide),
            "source" => Some(PropertiesMode::Source),
            _ => None,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            PropertiesMode::Show => "show",
            PropertiesMode::Hide => "hide",
            PropertiesMode::Source => "source",
        }
    }

    /// `p`: shown properties hidden, hidden ones shown as `shown` (the config's) shows them, as
    /// rows when that hides them too.
    pub fn toggle(self, shown: Self) -> Self {
        match (self, shown) {
            (PropertiesMode::Hide, PropertiesMode::Hide) => PropertiesMode::Show,
            (PropertiesMode::Hide, shown) => shown,
            _ => PropertiesMode::Hide,
        }
    }

    /// Whether `p` shows as written, its source laid out as code: in `source` mode, and in
    /// `show` when ada couldn't read it. Only then is its YAML worth highlighting (PRN-006).
    pub fn as_written(self, p: &Properties) -> bool {
        match self {
            PropertiesMode::Source => true,
            PropertiesMode::Show => !p.read,
            PropertiesMode::Hide => false,
        }
    }
}

/// The most property rows shown before a row saying how many more there are; one more than this
/// shows whole, as the row saying so would take its place.
pub const MAX_PROPERTIES: usize = 6;

/// The most rows a property's value takes: past them, its first rows, then one saying how many
/// more lines it has. A list of hundreds of links (a playlist's tracks) took a thousand rows.
pub const MAX_VALUE_ROWS: usize = 3;

/// Everything a layout depends on besides the Doc. Colors are deliberately absent.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LayoutParams {
    /// The terminal width. Tables may use all of it.
    pub width: u16,
    /// Prose wraps at `min(width, max_width)`.
    pub max_width: Option<u16>,
    pub table_mode: TableMode,
    pub properties: PropertiesMode,
    pub code_wrap: bool,
    /// Code blocks name their language on their top row: the TUI's do, a print's don't. A
    /// [whole file](crate::doc::CodeBlock::whole_file) has no such row in either.
    pub code_labels: bool,
    /// A file of code printed on the terminal's background, which is its page: no margin, and
    /// its block takes no columns of its own but a wrapped line's mark. A man page is laid out
    /// so in the viewer too, as `man` filled it to the terminal's width (X-188).
    pub bare: bool,
    /// Rows are numbered unless `Off`: [`FileType::params`](crate::filetype::FileType::params)
    /// turns the mode off for the files it doesn't cover.
    pub line_numbers: LineNumbers,
    pub glyphs_gen: u64,
    /// Block images render as images when set; otherwise as a `🖼 alt (path)` line.
    pub images: Option<ImageFit>,
}

/// How block images are sized (architecture §9).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ImageFit {
    /// The font's cell size in pixels.
    pub cell: Size,
    /// The most rows one image may take.
    pub max_rows: u16,
    /// The rows the document has on screen.
    pub screen_rows: u16,
}

impl ImageFit {
    /// On a screen of `screen_rows`, 60 % of which an image may take.
    pub fn on(cell: Size, screen_rows: u16) -> Self {
        ImageFit {
            cell,
            max_rows: (u32::from(screen_rows) * 3 / 5).max(1) as u16,
            screen_rows,
        }
    }
}

impl LayoutParams {
    pub fn prose_width(&self) -> u16 {
        self.max_width.map_or(self.width, |m| m.min(self.width))
    }
}

/// A styled slice of [`Layout::text`], from `start` to where the next span starts (the text's end
/// for the last): spans cover the text in order, without gaps, so they don't keep their ends
/// (MEM-010: 20 bytes to 12, XL's TUI held 212k of them). A span with no bytes and a width is
/// that many blanks, which readers get from [`BLANKS`] (LAY-022: code's padding, tables' and
/// indents were a quarter of XL's layout text).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Span {
    pub start: u32,
    /// The [`LinkId`], or [`NO_LINK`].
    link: u32,
    pub width: u16,
    pub key: StyleKey,
    pub inline: InlineStyle,
}

/// [`Span`]'s link for none: an `Option<LinkId>` took 8 of its bytes.
const NO_LINK: u32 = u32::MAX;

/// The most columns one [`Span`] of blanks without bytes takes: [`BLANKS`] holds as many, and the
/// 32 more a reader may copy past a piece's end ([`file::Cut::rest`]).
const MOST_BLANKS: u16 = 1024;

/// Blanks without bytes as a reader gets them (LAY-022): `BLANKS[..width]`.
pub static BLANKS: &str = {
    const B: [u8; MOST_BLANKS as usize + 32] = [b' '; MOST_BLANKS as usize + 32];
    match str::from_utf8(&B) {
        Ok(s) => s,
        Err(_) => panic!("spaces are ASCII"),
    }
};

/// Blanks this many bytes or more go into a span of their own without bytes even where they'd
/// join the span before them, or the text after them could join theirs: a span's size (LAY-022).
const BLANKS_SPLIT: u16 = size_of::<Span>() as u16;

// MEM-010: XL's layout holds 212k spans and 39k rows, so a field added here is a regression to
// measure first.
const _: () = assert!(size_of::<Span>() == 12 && size_of::<Row>() == 28);

impl Span {
    pub fn link(&self) -> Option<LinkId> {
        (self.link != NO_LINK).then_some(self.link)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RowKind {
    Text,
    Blank,
    /// Borders, rules, code-block padding.
    Decor,
    /// A row of code: the block's [`CodeId`], the line within the block, and the byte offset in
    /// the (tab-expanded) line where this row's piece of it starts.
    Code {
        block: CodeId,
        line: u32,
        from: u32,
    },
    /// A row reserved for [`Layout::images`]`[slot]`, which paint draws over it.
    Image {
        slot: u32,
    },
    /// A row of a drawn mermaid diagram (ADR-35): its code block's [`CodeId`], and the column
    /// the diagram starts at. The spans from there on are the whole line, which paint shows
    /// through the block's window.
    Diagram {
        block: CodeId,
        x: u16,
    },
    /// A [`RowKind::Text`] row of a table whose columns `from..to` take the alternate table-row
    /// background: in the kind, which had the room, rather than a field of [`Row`]'s (MEM-010).
    Striped {
        from: u16,
        to: u16,
    },
}

#[derive(Clone, Copy, Debug)]
pub struct Row {
    /// Its first span in [`Layout::spans`]: a row's spans run to the next row's first, the last
    /// row's to the end, so it doesn't keep its end (MEM-019). Read them with [`Layout::spans`].
    /// 0 in a whole file's row, which has none ([`mod@file`]).
    pub first_span: u32,
    /// The source lines this row renders; `LineRange::NONE` for decoration.
    pub src: LineRange,
    pub kind: RowKind,
}

impl Row {
    /// Columns painted with the alternate table-row background.
    pub fn stripe(&self) -> Option<Range<u16>> {
        match self.kind {
            RowKind::Striped { from, to } => Some(from..to),
            _ => None,
        }
    }
}

/// A link's cells on one row, for keyboard focus (and a future mouse).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Hit {
    pub row: u32,
    pub cols: Range<LineCol>,
    pub link: LinkId,
    /// The row before ends inside the word this one starts with (a break after `-` or `/`, or
    /// in a word too long for the line), so the link's text has no space there.
    pub joined: bool,
    /// In a line of code that doesn't wrap (FEAT-029), the column its block's window starts at:
    /// `cols` are where the link is with the line unshifted, and [`Layout::hit_cols`] where it
    /// shows.
    pub window: Option<WindowCol>,
}

const _: () = assert!(size_of::<Hit>() == 20);

/// Where a stretch of a search unit's text renders: bytes `start..end` of the unit, starting at
/// column `col` of its row (ADR-12). In no-wrap code, `col` is where the code's window starts,
/// and paint shifts by the horizontal offset. Its row isn't kept here but in
/// [`Layout::row_segs`] (MEM-019: 20 bytes to 16, XL's layout holds 79k of them): read it with
/// [`Layout::seg_row`]. A whole file's aren't kept at all, but made as they're read
/// ([`Layout::seg`], LAY-016).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SearchSeg {
    pub unit: UnitId,
    pub start: u32,
    pub end: u32,
    pub col: LineCol,
}

const _: () = assert!(size_of::<SearchSeg>() == 16);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HeadingRow {
    pub row: u32,
    pub level: u8,
    pub anchor: AnchorId,
}

/// What paint needs to know about a code block.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CodeInfo {
    /// The highlight cache key; `None` for plain code.
    pub key: Option<u64>,
    /// The key of the block before it grew (FEAT-027), with the bytes of its highlighting's
    /// text then: paint takes that key's highlighting for the lines it had until the key's own
    /// comes, and the highlighter goes on from it.
    pub was: Option<(u64, u32)>,
    /// The longest line, in columns.
    pub width: LineCol,
    /// Columns the code gets on each row.
    pub window: u16,
}

impl CodeInfo {
    /// The furthest the shared horizontal offset can shift this block.
    pub fn max_x(&self) -> LineCol {
        self.width.saturating_sub(self.window.into())
    }
}

/// Where a block image goes: `size` cells from column `x` of `row` on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ImageSlot {
    pub link: LinkId,
    pub row: u32,
    pub x: u16,
    /// Columns × rows.
    pub size: Size,
}

impl ImageSlot {
    /// Whether any of its rows is in `rows`.
    pub fn overlaps(&self, rows: Range<u32>) -> bool {
        self.row < rows.end && self.row + u32::from(self.size.height) > rows.start
    }
}

/// Where a table renders, grid or cards.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TableRows {
    pub table: TableId,
    pub rows: Range<u32>,
}

/// A grid table's rows, for the sticky header.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GridRows {
    /// The header row(s) and the separator under them.
    pub header: Range<u32>,
    /// One past the last body row.
    pub end: u32,
}

/// A table's rows in their sorted order, as indices into [`Table::rows`].
#[derive(Clone, Debug, PartialEq, Eq)]
struct Sorted {
    sort: Sort,
    order: Vec<u32>,
}

/// The width-independent work behind a layout, done once per Doc and glyph set (architecture §1,
/// "Measure"), so that a resize or a table-mode toggle only redistributes.
#[derive(Debug, Default)]
pub struct Measure {
    pub glyphs_gen: u64,
    /// Column measurements, indexed by [`Table::id`]: taken by the first layout that reaches the
    /// table, from the cells it flattens to wrap them (LAY-003).
    tables: Vec<OnceLock<Box<[ColMeasure]>>>,
    /// Image sizes in pixels, indexed by [`LinkId`]; known once their headers have been read.
    images: Vec<Option<(u32, u32)>>,
    /// The order of sorted tables' rows, indexed by [`Table::id`]; `None` keeps the source order.
    sorts: Vec<Option<Sorted>>,
    /// Where the inline text holds a byte to clean (LAY-006).
    marks: wrap::Marks,
}

impl Measure {
    pub fn new(doc: &Doc, glyphs: &Glyphs) -> Self {
        Self {
            glyphs_gen: glyphs.generation(),
            tables: (0..doc.table_count).map(|_| OnceLock::new()).collect(),
            images: vec![None; doc.links.len()],
            sorts: vec![None; doc.table_count as usize],
            marks: wrap::Marks::new(doc),
        }
    }

    /// [`Measure::new`] of a note's head, its text whole but the rest of its blocks not read yet
    /// (PAR-027): [`Measure::read_on`] once they are. The head's few rows are scanned for what is to be
    /// cleaned, not the whole note for them.
    pub fn of_head(doc: &Doc, glyphs: &Glyphs) -> Self {
        Self {
            glyphs_gen: glyphs.generation(),
            marks: wrap::Marks::unread(doc),
            ..Self::default()
        }
        .sized(doc)
    }

    /// The rest of a document measured by its head, read: what was measured stays.
    pub fn read_on(&mut self, doc: &Doc) {
        *self = std::mem::take(self).sized(doc);
        self.marks = wrap::Marks::new(doc);
    }

    /// A place for each of `doc`'s tables and links, those past the ones it has unmeasured.
    fn sized(mut self, doc: &Doc) -> Self {
        let tables = doc.table_count as usize;
        self.tables.resize_with(tables, OnceLock::new);
        self.sorts.resize(tables, None);
        self.images.resize(doc.links.len(), None);
        self
    }

    /// Some image's size is known.
    pub fn has_images(&self) -> bool {
        self.images.iter().any(Option::is_some)
    }

    /// Some table is sorted.
    pub fn has_sorts(&self) -> bool {
        self.sorts.iter().any(Option::is_some)
    }

    /// Measure again for new glyphs, keeping the image sizes and the sorted tables.
    pub fn remeasure(&mut self, doc: &Doc, glyphs: &Glyphs) {
        let images = std::mem::take(&mut self.images);
        let sorts = std::mem::take(&mut self.sorts);
        *self = Self {
            images,
            sorts,
            ..Self::new(doc, glyphs)
        };
    }

    /// How table `t` is sorted, if it is.
    pub fn sort(&self, t: TableId) -> Option<Sort> {
        self.sorted(t).map(|s| s.sort)
    }

    fn sorted(&self, t: TableId) -> Option<&Sorted> {
        self.sorts.get(t as usize)?.as_ref()
    }

    /// Sort `table`'s rows, or put them back in source order. A column the table doesn't have
    /// leaves it in source order.
    pub fn set_sort(&mut self, doc: &Doc, table: &Table, sort: Option<Sort>) {
        let Some(slot) = self.sorts.get_mut(table.id as usize) else {
            return;
        };
        *slot = sort
            .filter(|s| usize::from(s.col) < table.column_count())
            .map(|sort| Sorted {
                sort,
                order: table::order(doc, table, sort),
            });
    }

    /// Record the pixel size of the image `link` shows.
    pub fn set_image(&mut self, link: LinkId, px: Option<(u32, u32)>) {
        if let Some(slot) = self.images.get_mut(link as usize) {
            *slot = px;
        }
    }
}

#[derive(Debug)]
pub struct Layout {
    pub params: LayoutParams,
    /// Columns left of everything else for line numbers, a space after them included; 0 without.
    /// Row columns start after them, as if the terminal were that much narrower.
    pub numbers: u16,
    /// Blank columns on each side; the git gutter draws in the left one.
    pub margin: u16,
    /// The arena all spans point into.
    pub text: String,
    pub spans: Vec<Span>,
    /// A whole file's rows (LAY-016, LAY-018): set when the document is one, and the layout then
    /// keeps no text, spans, rows or search segments, which are told from the file's text.
    file: Option<FileRows>,
    /// Where the last span ends: the text's length once laid out. While a line is laid out, the
    /// text can run ahead of it ([`Builder::emit_line`] copies a run of segs before their spans).
    spans_end: u32,
    /// The rows, but a whole file's: read them with [`Layout::row`], [`Layout::rows_from`] or a
    /// [`Reader`].
    rows: Vec<Row>,
    /// Top-level block index → its rows.
    pub block_rows: Vec<Range<u32>>,
    /// Anchor → first row (`u32::MAX` if it didn't render, or is a block id's, which
    /// [`Layout::block_row`] finds when a link is followed).
    pub anchor_rows: Vec<u32>,
    pub headings: Vec<HeadingRow>,
    /// The links' cells, by row: [`Layout::hits_on`] finds some rows'.
    pub hits: Vec<Hit>,
    /// Search units → rows and columns, in screen order: by row, then column. Read them with
    /// [`Layout::seg`], which has a whole file's too.
    search: Vec<SearchSeg>,
    /// Row `r`'s segments in [`Layout::search`] start at `row_segs[r]`, and run to the next
    /// row's start: one past the last row, the segments' end. Empty where `search` is (print).
    row_segs: Vec<u32>,
    /// Grid tables with body rows, in row order.
    pub grids: Vec<GridRows>,
    /// Every table, in row order.
    pub tables: Vec<TableRows>,
    /// Code blocks, indexed by [`CodeId`].
    pub code: Vec<CodeInfo>,
    /// Block images shown as images, in row order.
    pub images: Vec<ImageSlot>,
    /// The first top-level block not laid out yet, when the layout was laid out head first
    /// ([`relayout_head`], LAY-014): [`lay_out_rest`] lays out the rest.
    rest: Option<usize>,
}

impl Layout {
    /// A layout with nothing in it, as a spare for [`relayout`].
    pub fn empty(params: LayoutParams) -> Self {
        Self {
            params,
            numbers: 0,
            margin: 0,
            text: String::new(),
            spans: Vec::new(),
            file: None,
            spans_end: 0,
            rows: Vec::new(),
            block_rows: Vec::new(),
            anchor_rows: Vec::new(),
            headings: Vec::new(),
            hits: Vec::new(),
            search: Vec::new(),
            row_segs: Vec::new(),
            grids: Vec::new(),
            tables: Vec::new(),
            code: Vec::new(),
            images: Vec::new(),
            rest: None,
        }
    }

    pub fn row_count(&self) -> u32 {
        match &self.file {
            Some(file) => file.row_count(),
            None => self.rows.len() as u32,
        }
    }

    /// Row `r`, if there is one.
    pub fn get_row(&self, r: u32) -> Option<Row> {
        match &self.file {
            Some(file) => file.get(r),
            None => self.rows.get(r as usize).copied(),
        }
    }

    /// Row `r`, which there is.
    pub fn row(&self, r: u32) -> Row {
        self.get_row(r).expect("a row of the layout")
    }

    /// The rows from `r` on.
    pub fn rows_from(&self, r: u32) -> impl Iterator<Item = Row> + '_ {
        let mut reader = self.reader();
        (r..self.row_count()).map(move |r| reader.read(r).row)
    }

    /// Whether only the head is laid out ([`relayout_head`]): what reads past it, or the
    /// whole, waits for [`lay_out_rest`].
    pub fn is_partial(&self) -> bool {
        self.rest.is_some()
    }

    /// The links' cells on the rows `rows`, sought in [`Layout::hits`].
    pub fn hits_on(&self, rows: Range<u32>) -> &[Hit] {
        let from = self.hits.partition_point(|h| h.row < rows.start);
        let hits = &self.hits[from..];
        &hits[..hits.partition_point(|h| h.row < rows.end)]
    }

    /// The columns `hit` shows in, the code shifted `code_x` columns sideways: a link in a line
    /// of code that doesn't wrap moves with it, cut at its block's window, empty when out of it.
    pub fn hit_cols(&self, hit: &Hit, code_x: LineCol) -> Range<u16> {
        let kind = || self.get_row(hit.row).map(|r| r.kind);
        self.shown_cols(&hit.cols, hit.window, code_x, kind)
    }

    /// The columns of the screen that `cols` of a row show in: with a `window`, those of a block
    /// that shows through it at the offset `code_x`, its row's `kind` read only then.
    pub fn shown_cols(
        &self,
        cols: &Range<LineCol>,
        window: Option<WindowCol>,
        code_x: LineCol,
        kind: impl FnOnce() -> Option<RowKind>,
    ) -> Range<u16> {
        match window.and_then(|start| self.sideways(kind()?, start, code_x)) {
            Some(sideways) => sideways.shown(cols),
            None => unshifted(cols),
        }
    }

    /// How the block a row of `kind` is of shows, its window from column `start` on, at the offset
    /// `code_x`; `None` on a row of neither code nor a diagram.
    pub fn sideways(&self, kind: RowKind, start: WindowCol, code_x: LineCol) -> Option<Sideways> {
        let (RowKind::Code { block, .. } | RowKind::Diagram { block, .. }) = kind else {
            return None;
        };
        let info = self.code.get(block as usize).copied().unwrap_or_default();
        Some(Sideways::new(start, info, code_x))
    }

    /// Row `r`'s spans, as indices into [`Layout::spans`]: none of a whole file's, which keeps none.
    pub fn row_spans(&self, r: usize) -> Range<usize> {
        if self.is_file() {
            return 0..0;
        }
        let first = self.rows[r].first_span as usize;
        let end = self
            .rows
            .get(r + 1)
            .map_or(self.spans.len(), |n| n.first_span as usize);
        first..end
    }

    /// Row `r`'s spans with their text.
    pub fn spans(&self, r: usize) -> impl Iterator<Item = (Cow<'_, str>, Span)> {
        let mut made = Vec::new();
        if self.is_file() {
            let row = self.reader().read(r as u32);
            if let Some(shown) = row.shown()
                && let Some(spans) = row.spans(&shown)
            {
                made.extend((spans.iter()).map(|(p, s)| (Cow::Owned(p.text.to_owned()), *s)));
            }
        }
        let kept = self.kept_spans(r);
        made.into_iter()
            .chain(kept.map(|(text, s)| (Cow::Borrowed(text), *s)))
    }

    /// [`Layout::spans`] of a layout that keeps them, any but a whole file's.
    pub fn kept_spans<'a>(&'a self, r: usize) -> impl Iterator<Item = (&'a str, &'a Span)> + 'a {
        self.kept_cuts(r).map(|(cut, s)| (cut.text, s))
    }

    /// [`Layout::kept_spans`] with the text after each span's start, for a fixed-size copy: a
    /// span of blanks without bytes reads as [`BLANKS`].
    pub fn kept_cuts<'a>(
        &'a self,
        r: usize,
    ) -> impl Iterator<Item = (file::Cut<'a>, &'a Span)> + 'a {
        let Range { start: first, end } = self.row_spans(r);
        self.spans[first..end]
            .iter()
            .enumerate()
            .map(move |(k, s)| {
                let start = s.start as usize;
                let end = (self.spans.get(first + k + 1))
                    .map_or(self.text.len(), |next| next.start as usize);
                let cut = match end == start {
                    true => file::Cut {
                        text: &BLANKS[..usize::from(s.width)],
                        rest: BLANKS.as_bytes(),
                    },
                    false => file::Cut {
                        text: &self.text[start..end],
                        rest: &self.text.as_bytes()[start..],
                    },
                };
                (cut, s)
            })
    }

    /// A row's text, without styles.
    pub fn row_text(&self, row: usize) -> String {
        self.spans(row).map(|(t, _)| t).collect()
    }

    /// The first row that renders `line`, or failing that the first row after it.
    pub fn row_for_line(&self, line: u32) -> Option<u32> {
        if self.is_file() {
            return self.file_row_for_line(line);
        }
        self.rows
            .iter()
            .position(|r| r.src.contains(line))
            .or_else(|| self.rows.iter().position(|r| r.src.start > line))
            .map(|r| r as u32)
    }

    /// The first row of the block whose first search unit is `unit`, which an Obsidian `^id`
    /// names (OBS-009); failing that (a table whose first cell is empty), the first row showing a
    /// later unit. Sought when a link to it is followed, not at every layout: from the search
    /// segments ([`Layout::segs`]), so on screen only.
    pub fn block_row(&self, unit: UnitId) -> Option<u32> {
        // the units of a whole file come in its rows' order
        let of = self.unit_segs(unit);
        let exact = self.segs(of.clone()).find(|(_, s)| s.unit == unit);
        exact
            .or_else(|| {
                let from = if self.is_file() { of.start } else { 0 };
                (self.segs(from..self.seg_count())).find(|(_, s)| s.unit > unit)
            })
            .map(|(i, _)| self.seg_row(i))
    }

    /// Whether it ends at `part`'s rows, before `doc`'s blocks do ([`layout_part`]).
    pub fn is_cut(&self, doc: &Doc, part: Part) -> bool {
        self.rest.is_some_and(|rest| rest < part.blocks(doc))
    }

    /// Its search segments' units counted from the first of them on: the range they were in.
    pub(crate) fn count_units(&mut self) -> Range<UnitId> {
        let units = || self.search.iter().map(|s| s.unit);
        let (Some(first), Some(last)) = (units().min(), units().max()) else {
            return 0..0;
        };
        self.search.iter_mut().for_each(|s| s.unit -= first);
        first..last + 1
    }

    /// How many search segments there are.
    pub fn seg_count(&self) -> usize {
        match &self.file {
            Some(file) => file.seg_count() as usize,
            None => self.search.len(),
        }
    }

    /// Search segment `i`, counted in screen order: by row, then column.
    pub fn seg(&self, i: usize) -> SearchSeg {
        match &self.file {
            Some(file) => {
                let row = self.reader().read(file.seg_row(i));
                row.seg().expect("a row with a segment")
            }
            None => self.search[i],
        }
    }

    /// Segments `range`, each with its index: a run of them is quicker than [`Layout::seg`] of
    /// each.
    pub fn segs(&self, range: Range<usize>) -> impl Iterator<Item = (usize, SearchSeg)> + '_ {
        let (kept, rows) = match &self.file {
            Some(_) if range.is_empty() => (0..0, 0..0),
            Some(file) => (0..0, file.seg_row(range.start)..file.row_count()),
            None => (range.clone(), 0..0),
        };
        let mut reader = self.reader();
        let made = rows.filter_map(move |r| reader.read(r).seg());
        let all = self.search[kept].iter().copied().chain(made);
        range.zip(all)
    }

    /// Segments that hold all of unit `unit`'s: those on its rows in a whole file, where they're
    /// easily told, and every one in another layout.
    pub fn unit_segs(&self, unit: UnitId) -> Range<usize> {
        if self.is_file() {
            self.row_segs(self.file_unit_rows(unit))
        } else {
            0..self.search.len()
        }
    }

    /// The row search segment `i` is on.
    pub fn seg_row(&self, i: usize) -> u32 {
        if let Some(file) = &self.file {
            return file.seg_row(i);
        }
        // the last row starting at or before it: rows without segments start where the next does
        (self.row_segs.partition_point(|&first| first as usize <= i) as u32).saturating_sub(1)
    }

    /// [`Layout::seg_row`], looked for from row `from` on when segment `i` is on it or after it,
    /// in doubling steps and then by halves. A search's matches come in order, so their segments'
    /// rows mostly do too, a few rows apart: halving the whole map for each, projecting 18k
    /// matches on XL took 18% longer (MEM-019).
    pub fn seg_row_from(&self, i: usize, from: u32) -> u32 {
        if let Some(file) = &self.file {
            return file.seg_row(i);
        }
        let past = seek(&self.row_segs, from as usize, |&first| first as usize <= i);
        (past as u32).saturating_sub(1)
    }

    /// The search segments on `rows`.
    pub fn row_segs(&self, rows: Range<u32>) -> Range<usize> {
        if let Some(file) = &self.file {
            let at = |r| file.segs_before(r) as usize;
            let start = at(rows.start);
            return start..at(rows.end).max(start);
        }
        let at = |r: u32| {
            (self.row_segs.get(r as usize)).map_or(self.search.len(), |&first| first as usize)
        };
        let start = at(rows.start);
        start..at(rows.end).max(start)
    }

    /// Note that the next segment, `self.search.len()`, goes on `row`: the rows up to it that
    /// have no start yet start there. Segments come in screen order.
    fn seg_on(&mut self, row: u32) {
        debug_assert!(
            self.row_segs.len() <= row as usize + 1,
            "a segment on row {row}, above the last segment's row"
        );
        let next = self.search.len() as u32;
        let to = row as usize + 1;
        if self.row_segs.len() < to {
            self.row_segs.resize(to, next);
        }
    }

    /// End [`Layout::row_segs`] past the last row, once laid out with its search segments.
    fn end_segs(&mut self) {
        if self.is_file() {
            return;
        }
        let end = self.search.len() as u32;
        self.row_segs.resize(self.rows.len() + 1, end);
    }

    /// The line number `row` shows: the first source line it renders, unless the row before
    /// starts on the same line (a wrapped line, a paragraph's later rows).
    pub fn line_number(&self, row: &ReadRow) -> Option<u32> {
        let start = row.row.src.start;
        let goes_on = row.later().unwrap_or_else(|| {
            (row.r.checked_sub(1)).is_some_and(|r| self.rows[r as usize].src.start == start)
        });
        (start != 0 && !goes_on).then_some(start)
    }

    /// The contiguous rows around row `r` whose source starts at the same line.
    pub fn line_rows(&self, r: u32) -> Range<u32> {
        let row = self.row(r);
        if let (true, RowKind::Code { line, .. }) = (self.is_file(), row.kind) {
            return self.file_line_rows(line);
        }
        let (before, after) = self.rows.split_at(r as usize);
        let same = |other: &&Row| other.src.start == row.src.start;
        let start = r - before.iter().rev().take_while(same).count() as u32;
        start..r + after.iter().take_while(same).count() as u32
    }
}

/// The first of `items` that isn't `before`, where those that are come first: looked for from
/// `near` on when it's there or after it, 1, 2, 4… items on until one isn't, then halving the last
/// such step; anywhere, when it isn't.
pub(crate) fn seek<T>(items: &[T], near: usize, before: impl Fn(&T) -> bool) -> usize {
    let Some(ahead) = items
        .get(near)
        .filter(|t| before(t))
        .map(|_| &items[near + 1..])
    else {
        return match near.checked_sub(1).and_then(|i| items.get(i)) {
            Some(last) if before(last) => near,
            _ => items.partition_point(before),
        };
    };
    let (mut lo, mut step) = (0, 1);
    while lo + step <= ahead.len() && before(&ahead[lo + step - 1]) {
        lo += step;
        step *= 2;
    }
    let window = &ahead[lo..ahead.len().min(lo + step)];
    near + 1 + lo + window.partition_point(before)
}

/// Lay out a document, measuring it first. Use [`layout_measured`] to reuse a [`Measure`].
pub fn layout(doc: &Doc, glyphs: &Glyphs, params: LayoutParams) -> Layout {
    layout_measured(doc, &Measure::new(doc, glyphs), glyphs, params)
}

/// Lay out a document measured with the same glyphs.
pub fn layout_measured(
    doc: &Doc,
    measure: &Measure,
    glyphs: &Glyphs,
    params: LayoutParams,
) -> Layout {
    relayout(doc, measure, glyphs, params, Layout::empty(params))
}

/// Lay out a document measured with the same glyphs, reusing the buffers of `spare`, a layout
/// that is no longer needed.
pub fn relayout(
    doc: &Doc,
    measure: &Measure,
    glyphs: &Glyphs,
    params: LayoutParams,
    spare: Layout,
) -> Layout {
    relayout_lines(
        doc,
        measure,
        glyphs,
        params,
        spare,
        doc.line_count(),
        true,
        Extent::Whole,
    )
}

/// [`relayout`] with the top-level blocks cut into pieces laid out on threads of their own at
/// `cuts`, whatever their size: the layout is [`relayout`]'s (LAY-015). For the tests and the
/// `render` fuzz target, which hold it to the whole.
#[doc(hidden)]
pub fn relayout_cut(
    doc: &Doc,
    measure: &Measure,
    glyphs: &Glyphs,
    params: LayoutParams,
    spare: Layout,
    cuts: &[usize],
) -> Layout {
    let (lines, cut) = (doc.line_count(), Extent::Cut(cuts, doc.blocks.len()));
    relayout_lines(doc, measure, glyphs, params, spare, lines, true, cut)
}

/// [`relayout`] up to the top-level block that takes the rows past `rows` (LAY-014): what a
/// frame at the top needs, so it can be drawn before the rest, which [`lay_out_rest`] lays out.
/// A top-level block's rows depend only on the block, the params, the measure and the glyphs,
/// so the rows laid out in two steps are the rows laid out in one. `doc` may be a note's head,
/// and the rest of it read before the rest of its layout (PAR-027).
pub fn relayout_head(
    doc: &Doc,
    measure: &Measure,
    glyphs: &Glyphs,
    params: LayoutParams,
    spare: Layout,
    rows: u32,
) -> Layout {
    let lines = doc.line_count();
    let head = Extent::Head(rows);
    relayout_lines(doc, measure, glyphs, params, spare, lines, true, head)
}

/// Lay out the rest of a layout [`relayout_head`] laid out the head of, after its rows, as
/// [`relayout`] would have. Nothing to do for a whole one.
pub fn lay_out_rest(layout: &mut Layout, doc: &Doc, measure: &Measure, glyphs: &Glyphs) {
    lay_out_more(layout, doc, measure, glyphs, None);
}

/// [`lay_out_more`] to block `to`, cut into pieces at `cuts`, as [`relayout_cut`] cuts the whole:
/// a slice of the rest, or all of it.
#[doc(hidden)]
pub fn lay_out_more_cut(
    layout: &mut Layout,
    doc: &Doc,
    measure: &Measure,
    glyphs: &Glyphs,
    cuts: &[usize],
    to: usize,
) {
    lay_out_from(layout, doc, measure, glyphs, Extent::Cut(cuts, to));
}

/// [`lay_out_rest`] a slice at a time: with `weight`, only the blocks up to the one whose weight
/// passes it (one at least; a block's weight is about its source bytes, a table's twice), the rest
/// left for the next call; on threads of their own when they're heavy enough (LAY-015), which a
/// slice by rows couldn't be cut for.
pub fn lay_out_more(
    layout: &mut Layout,
    doc: &Doc,
    measure: &Measure,
    glyphs: &Glyphs,
    weight: Option<u64>,
) {
    let extent = match (weight, layout.rest) {
        (Some(weight), Some(from)) => Extent::To(slice_end(doc, from, weight)),
        _ => Extent::Whole,
    };
    lay_out_from(layout, doc, measure, glyphs, extent);
}

/// The block past those from `from` on whose [`weight`] passes `weight`, one at least.
fn slice_end(doc: &Doc, from: usize, weight: u64) -> usize {
    let (mut sum, mut at) = (0, block_start(doc, from));
    for i in from..doc.blocks.len() {
        let next = block_start(doc, i + 1);
        sum += self::weight(&doc.blocks[i], next.saturating_sub(at) as u64);
        if sum > weight {
            return i + 1;
        }
        at = next;
    }
    doc.blocks.len()
}

/// [`lay_out_more`] to `extent`: with a head, to the block whose rows pass that many in all.
fn lay_out_from(
    layout: &mut Layout,
    doc: &Doc,
    measure: &Measure,
    glyphs: &Glyphs,
    extent: Extent<'_>,
) {
    let Some(from) = layout.rest.take() else {
        return;
    };
    let mut out = mem::replace(layout, Layout::empty(layout.params));
    // a head laid out before the rest was read has room for the head's alone (PAR-027)
    out.anchor_rows.resize(doc.anchors.len(), u32::MAX);
    (out.code).resize(doc.code_count as usize, CodeInfo::default());
    out.block_rows.reserve(doc.blocks.len() - from);
    let mut b = Builder::new(doc, measure, glyphs, out, true);
    b.out.rest = lay_out_extent(&mut b, from, extent);
    b.out.end_segs();
    *layout = b.out;
}

/// How far [`relayout_lines`] and [`lay_out_from`] lay out, and on how many threads.
#[derive(Clone, Copy)]
enum Extent<'c> {
    /// Up to the top-level block whose rows pass this many (LAY-014), on this thread.
    Head(u32),
    /// To the end, in pieces on as many threads as [`plan`] chooses (LAY-015).
    Whole,
    /// To this block, as [`Extent::Whole`] lays out to the end.
    To(usize),
    /// To a block, cut into pieces at these blocks however small, on up to three threads.
    Cut(&'c [usize], usize),
    /// To the end, on this thread: a print's that needs its whole layout, or is too small to cut. A
    /// large note's is painted from its [`Pieces`] instead, never stitched: stitched, print XL
    /// peaked 4.3 MiB higher, as each of print's threads has a malloc arena of its own.
    Alone,
    /// As [`Extent::Alone`], for a print that reads the rows in order, the [`Reader`] an iterator: a
    /// whole file's aren't counted first ([`Builder::counts`]), and [`Layout::row_count`] says 0.
    InOrder,
    /// As far as a print shows of a note, on this thread (PRN-010).
    Part(Part),
}

/// The part of a note a print shows (PRN-010).
#[derive(Clone, Copy, Debug, Default)]
pub struct Part {
    /// Whether the document is only the note's head ([`crate::doc::parse_head`]): its footnotes, which
    /// come last and may be renumbered by what is left to read, aren't laid out.
    pub head: bool,
    /// The source line the print is aligned to, which no footnote holds: they show at the end, wherever
    /// they're defined.
    pub line: Option<u32>,
    /// The most rows shown from the one `line` lands on, or from the first; all without it.
    pub rows: Option<usize>,
    /// Whether matches are projected on the rows, which takes their search segments and links' hits.
    pub marked: bool,
}

impl Part {
    /// How many of `doc`'s top-level blocks may show.
    fn blocks(&self, doc: &Doc) -> usize {
        let footnotes =
            (doc.blocks.last()).is_some_and(|b| matches!(b.kind, BlockKind::FootnoteDefs));
        doc.blocks.len() - usize::from(self.head && footnotes)
    }
}

/// Lay out the top-level blocks from `from` on to `extent`: the first block left, if any is.
fn lay_out_extent(b: &mut Builder<'_>, from: usize, extent: Extent<'_>) -> Option<usize> {
    let len = b.doc.blocks.len();
    let (to, plan) = match extent {
        Extent::Head(rows) => return lay_out_blocks(b, from, len, Some(rows)),
        Extent::Alone | Extent::InOrder => return lay_out_blocks(b, from, len, None),
        Extent::Part(part) => return lay_out_part(b, part),
        Extent::Whole => (len, plan(b.doc, from..len, PIECE_WEIGHT, crate::cores)),
        Extent::To(to) => (to, plan(b.doc, from..to, PIECE_WEIGHT, crate::cores)),
        Extent::Cut(cuts, to) => {
            let threads = (cuts.len() + 1).min(3);
            (
                to,
                Plan {
                    threads,
                    cuts: cuts.to_vec(),
                },
            )
        }
    };
    lay_out_split(b, from..to, &plan);
    (to < len).then_some(to)
}

/// [`layout_measured`] for print, which reads only the rows: without the search segments and
/// [`Layout::hits`], which only the TUI's search and link focus read (MEM-05: 2–3% of a print's
/// instructions; XL's map is 1.6 MiB, though it sat in heap the peak held anyway). On this thread
/// alone: a large note prints from its [`Pieces`] (LAY-015), unless it shows images or git's marks. With
/// `in_order`, the rows are only read in order, and a whole file's aren't counted: they're read from
/// the first on, the [`Reader`] an iterator, and [`Layout::row_count`] says 0.
pub fn layout_print(
    doc: &Doc,
    measure: &Measure,
    glyphs: &Glyphs,
    params: LayoutParams,
    in_order: bool,
) -> Layout {
    let spare = Layout::empty(params);
    let lines = doc.line_count();
    let extent = match in_order {
        true => Extent::InOrder,
        false => Extent::Alone,
    };
    relayout_lines(doc, measure, glyphs, params, spare, lines, false, extent)
}

/// [`layout_measured`] for a print with marks, which projects its matches through the search
/// segments: on this thread, as [`layout_print`].
pub fn layout_marked(
    doc: &Doc,
    measure: &Measure,
    glyphs: &Glyphs,
    params: LayoutParams,
) -> Layout {
    let spare = Layout::empty(params);
    let lines = doc.line_count();
    relayout_lines(
        doc,
        measure,
        glyphs,
        params,
        spare,
        lines,
        true,
        Extent::Alone,
    )
}

/// [`layout_print`], or [`layout_marked`] where `part` says so, of the blocks of a note that `part` shows,
/// and on to one that renders source past them, which the git gutter reads (PRN-010). A part that ends
/// before the blocks do leaves the first of the others in what [`Layout::is_cut`] tells.
pub fn layout_part(
    doc: &Doc,
    measure: &Measure,
    glyphs: &Glyphs,
    params: LayoutParams,
    part: Part,
) -> Layout {
    let (spare, lines) = (Layout::empty(params), doc.line_count());
    let extent = Extent::Part(part);
    relayout_lines(
        doc,
        measure,
        glyphs,
        params,
        spare,
        lines,
        part.marked,
        extent,
    )
}

/// [`layout_print`] for a piece of a longer file printed a piece at a time (O-52), its rows read in
/// order: its line numbers take the width the whole file's `lines` need, as they do in the other
/// pieces.
pub fn relayout_piece(
    doc: &Doc,
    glyphs: &Glyphs,
    params: LayoutParams,
    lines: u32,
    spare: Layout,
) -> Layout {
    relayout_lines(
        doc,
        &Measure::new(doc, glyphs),
        glyphs,
        params,
        spare,
        lines,
        false,
        Extent::InOrder,
    )
}

/// A large note's layout for print, a piece of its top-level blocks at a time (LAY-015): each thread
/// lays a piece out alone and paints it, so the whole layout never exists. A piece's rows are the
/// rows [`layout_print`] gives its blocks, but for what they name by place (their spans, their
/// text), which counts from the piece's start.
pub struct Pieces<'a> {
    doc: &'a Doc,
    measure: Measure,
    glyphs: &'a Glyphs,
    params: LayoutParams,
    /// The first block of each piece, and the end.
    bounds: Vec<usize>,
    /// The piece [`Part::line`] lands in, when there's one: it holds the last block that starts at the
    /// line or before it, and the next, whose first row it lands on where the line renders none.
    home: Option<usize>,
    /// [`Part::marked`].
    marked: bool,
    threads: usize,
}

/// What a thread keeps from one of its [`Pieces`] to the next: the last one's layout, whose buffers
/// the next takes, and its builder's.
#[derive(Default)]
pub struct PieceRoom {
    layout: Option<Layout>,
    kept: Kept,
}

impl<'a> Pieces<'a> {
    /// The pieces to lay `part` of `doc` out in, or `None` for one small enough for one thread. Its
    /// rows aren't counted: the print stops at them.
    pub fn plan(
        doc: &'a Doc,
        glyphs: &'a Glyphs,
        params: LayoutParams,
        part: Part,
    ) -> Option<Self> {
        let blocks = part.blocks(doc);
        // a block weighs its bytes twice at most: most notes are told by their size
        let most = 2 * block_start(doc, blocks) as u64 + 96 * blocks as u64;
        if most < 2 * PRINT_WEIGHT {
            return None;
        }
        let plan = plan(doc, 0..blocks, PRINT_WEIGHT, crate::cores);
        (plan.threads > 1).then(|| Self::of(doc, glyphs, params, part, plan))
    }

    /// Cut at `cuts`, however small the pieces, for up to three threads: for the tests and the
    /// fuzzer, as [`relayout_cut`].
    #[doc(hidden)]
    pub fn cut(
        doc: &'a Doc,
        glyphs: &'a Glyphs,
        params: LayoutParams,
        part: Part,
        cuts: &[usize],
    ) -> Self {
        let blocks = part.blocks(doc);
        let plan = Plan {
            threads: (cuts.len() + 1).min(3),
            cuts: cuts.iter().copied().filter(|&c| c < blocks).collect(),
        };
        Self::of(doc, glyphs, params, part, plan)
    }

    fn of(
        doc: &'a Doc,
        glyphs: &'a Glyphs,
        params: LayoutParams,
        part: Part,
        Plan { threads, mut cuts }: Plan,
    ) -> Self {
        let blocks = part.blocks(doc);
        let home = part.line.map(|line| {
            // the footnotes' block, the last, has no lines of its own
            let shown = &doc.blocks[..blocks];
            let own = match shown.split_last() {
                Some((last, own)) if last.src.is_none() => own,
                _ => shown,
            };
            own.partition_point(|b| b.src.start <= line)
                .saturating_sub(1)
        });
        if let Some(home) = home {
            cuts.retain(|&c| c != home + 1);
        }
        let mut bounds = Vec::with_capacity(cuts.len() + 2);
        bounds.push(0);
        bounds.extend_from_slice(&cuts);
        bounds.push(blocks);
        debug_assert!(
            bounds.is_sorted() && cuts.first().is_none_or(|&c| c >= 2),
            "cuts {cuts:?} of {blocks}",
        );
        Pieces {
            doc,
            // a short head's rows are scanned as they come, not the whole note for them
            measure: match part.head && block_start(doc, blocks) < doc.text.note.len() / 2 {
                true => Measure::of_head(doc, glyphs),
                false => Measure::new(doc, glyphs),
            },
            glyphs,
            params,
            home: home.map(|h| bounds[1..bounds.len() - 1].partition_point(|&b| b <= h)),
            bounds,
            marked: part.marked,
            threads,
        }
    }

    /// How many pieces there are, one at least.
    pub fn count(&self) -> usize {
        self.bounds.len() - 1
    }

    /// The threads to lay them out on, the caller's included.
    pub fn threads(&self) -> usize {
        self.threads
    }

    /// The piece the print's line lands in, if it's aligned to one: none before it holds a row for the
    /// line, nor does one after it when this one does.
    pub fn home(&self) -> Option<usize> {
        self.home
    }

    /// The top-level blocks of piece `k`.
    pub fn blocks(&self, k: usize) -> Range<usize> {
        self.bounds[k]..self.bounds[k + 1]
    }

    /// Lay out piece `k`, in what `room` holds of the thread's last.
    pub fn lay_out<'r>(&self, k: usize, room: &'r mut PieceRoom) -> &'r mut Layout {
        let blocks = self.blocks(k);
        let (numbers, margin) = columns(self.doc.line_count(), self.glyphs, self.params);
        let out = Layout::piece(
            (self.params, numbers, margin),
            self.doc,
            block_bytes(self.doc, blocks.clone()),
            self.marked,
            room.layout.take(),
        );
        let kept = mem::take(&mut room.kept);
        let (doc, marked) = (self.doc, self.marked);
        let mut b = Builder::with(doc, &self.measure, self.glyphs, out, marked, kept);
        lay_out_blocks(&mut b, blocks.start, blocks.end, None);
        if marked {
            b.out.end_segs();
        }
        room.kept = b.keep(true);
        room.layout.insert(b.out)
    }
}

/// The columns line numbers take in a document of `lines` lines, and the margin's beside them.
fn columns(lines: u32, glyphs: &Glyphs, params: LayoutParams) -> (u16, u16) {
    let numbers = number_width(lines, params);
    // the width beside the numbers, which the margin's room is measured in
    let inner = LayoutParams {
        width: params.width - numbers,
        ..params
    };
    let roomy = inner.prose_width() >= 24 && !params.bare;
    (numbers, if roomy { glyphs.margin } else { 0 })
}

/// `screen`: also record what only the TUI reads ([`Builder::screen`]). `extent`: how far, a head's
/// rest left to [`lay_out_rest`], and on how many threads.
#[allow(clippy::too_many_arguments)]
fn relayout_lines(
    doc: &Doc,
    measure: &Measure,
    glyphs: &Glyphs,
    params: LayoutParams,
    spare: Layout,
    lines: u32,
    screen: bool,
    extent: Extent<'_>,
) -> Layout {
    let (numbers, margin) = columns(lines, glyphs, params);
    let Layout {
        mut text,
        mut spans,
        mut rows,
        mut block_rows,
        mut anchor_rows,
        mut headings,
        mut hits,
        mut search,
        mut row_segs,
        mut grids,
        mut tables,
        mut code,
        mut images,
        file,
        ..
    } = spare;
    text.clear();
    // A layout's text is 1.0–3.2× its source (median 1.4 over the vault's notes past 20 KB): room
    // for twice that up front, so it seldom grows. Grown by doubling, its capacity landed anywhere
    // up to twice its length, set by how the first bytes came, and a large text held both copies
    // while it moved (XL's print +2.7 MiB at O-24, which copies a line at a time). The room it
    // doesn't fill is never touched, so it isn't resident. The source is the last line's start. A
    // whole file's layout keeps no text, spans or rows ([`file`]), and takes no room; but a mermaid
    // file's drawn diagram has them as a note's does.
    let whole = match doc.blocks.first().map(|b| &b.kind) {
        Some(BlockKind::Code(code)) => code.whole_file && code.diagram.is_none(),
        _ => false,
    };
    let source = doc.line_starts.last().map_or(0, |&s| s as usize);
    let text_room = if whole { 0 } else { 2 * source };
    // freed first, as `room` does
    #[allow(unknown_lints, clippy::new_instead_of_clear)]
    if text.capacity() < text_room - text_room / 8 {
        text = String::new();
        text.reserve(text_room);
    }
    spans.clear();
    rows.clear();
    search.clear();
    // The spans, rows and search segments get room up front too (O-035): grown by doubling, each
    // step left the last copy in glibc's heap as a hole, XL's layout 15 MiB of them, and the
    // TUI's peak rose by them. A note's by its source, past the 90th percentile over the vault's
    // notes past 20 KB (per byte: spans 0.084, 0.123 at the 90th; rows 0.015, 0.020; segments
    // 0.036, 0.047). A spare's buffers keep their room when it's near enough ([`room`]).
    let doc_lines = doc.line_count() as usize;
    let (span_room, row_room, seg_room) = match whole {
        true => (0, 0, 0),
        false => (source / 8, (source / 48).max(doc_lines), source / 20),
    };
    room(&mut spans, span_room);
    room(&mut rows, row_room);
    row_segs.clear();
    if screen {
        room(&mut search, seg_room);
        if !whole {
            room(&mut row_segs, row_room + 1);
        }
    }
    block_rows.clear();
    room(&mut block_rows, doc.blocks.len());
    anchor_rows.clear();
    anchor_rows.resize(doc.anchors.len(), u32::MAX);
    headings.clear();
    hits.clear();
    grids.clear();
    tables.clear();
    code.clear();
    code.resize(doc.code_count as usize, CodeInfo::default());
    images.clear();
    let out = Layout {
        params,
        numbers,
        margin,
        text,
        spans,
        // its buffer, for the next whole file's (`file::layout_from`)
        file: file.filter(|_| whole).map(FileRows::emptied),
        spans_end: 0,
        rows,
        block_rows,
        anchor_rows,
        headings,
        hits,
        search,
        row_segs,
        grids,
        tables,
        code,
        images,
        rest: None,
    };
    let mut b = Builder::new(doc, measure, glyphs, out, screen);
    b.counts = !matches!(extent, Extent::InOrder);
    b.out.rest = lay_out_extent(&mut b, 0, extent);
    if screen {
        b.out.end_segs();
    }
    b.out
}

/// The weight a thread is taken for (LAY-015), in [`weight`]'s units, about a byte of prose's
/// time each: below two of them, a layout stays on one thread. Each thread's pieces are copies of
/// their rows until they're stitched, so a note on threads peaks higher: L's resize took 0.15 →
/// 0.13 ms on two, for +0.86 MiB at its peak (+9.5%) and +26% CPU on its reload.
pub(crate) const PIECE_WEIGHT: u64 = 256 << 10;

/// [`PIECE_WEIGHT`] for a print's [`Pieces`], painted where they're laid out and never stitched, so
/// threads pay sooner: L's print −11% at this, its CPU −5%. At a quarter of it, M's −8% for +8% CPU
/// and +0.2 to +0.4 MiB.
const PRINT_WEIGHT: u64 = 128 << 10;

/// A top-level block's layout time, about, in a byte of prose's: its source bytes, a table's
/// twice and a code block's 5/4 (xl.md's per byte, 2.8 to 3.0 ns prose and lists, 3.9 code, 5.9
/// tables), and 96 for the block itself (a heading's 8.3 ns a byte).
fn weight(block: &Block, bytes: u64) -> u64 {
    let quarters = match block.kind {
        BlockKind::Table(_) => 8,
        BlockKind::Code(_) => 5,
        _ => 4,
    };
    bytes * quarters / 4 + 96
}

/// The least weight of a piece past the first ones ([`plan`]): smaller, each piece's own costs
/// (its buffers, its stitch) would show.
const LEAST_PIECE: u64 = 16 << 10;

/// The most weight of a piece: a piece is a second copy of its rows until it's stitched, and XL's
/// pieces an eighth of it each held the session's peak 5 MiB over a layout alone (+1.7 at 64K).
const MOST_PIECE: u64 = 32 << 10;

/// How [`lay_out_split`] lays out the top-level blocks from a block on.
#[derive(Debug, PartialEq, Eq)]
struct Plan {
    /// The threads, this one included.
    threads: usize,
    /// The first block of each piece after the first, in order.
    cuts: Vec<usize>,
}

/// How to lay out top-level blocks `range` (LAY-015): on a thread for each `each` of their
/// [`weight`], up to `cores`, one when they're lighter than two of it; in pieces that
/// shrink as they go, each about a half of an even share of what is left, down to
/// [`LEAST_PIECE`], so the threads that claim them in order end about together however far a
/// piece's weight is off its time, or a thread starts late. No cut before block 2, whose gap row
/// depends on block 0's rows. The cores are asked for only by a range heavy enough for two: the
/// first look at them opens the cgroup's files, in a small note's first frame (INIT-012).
fn plan(doc: &Doc, range: Range<usize>, each: u64, cores: impl FnOnce() -> usize) -> Plan {
    let (blocks, from) = (&doc.blocks[..range.end], range.start);
    let one = Plan {
        threads: 1,
        cuts: Vec::new(),
    };
    if blocks.len() < from.max(2) + 1 {
        return one;
    }
    // the weight before each block, from `from` on
    let mut weights = Vec::with_capacity(blocks.len() - from + 1);
    let (mut total, mut last) = (0u64, block_start(doc, from));
    weights.push(0);
    for (i, block) in blocks.iter().enumerate().skip(from) {
        let next = block_start(doc, i + 1);
        total += weight(block, next.saturating_sub(last) as u64);
        weights.push(total);
        last = next;
    }
    let threads = match total / each {
        0 | 1 => return one,
        parts => parts.min(cores() as u64),
    };
    if threads < 2 {
        return one;
    }
    let (mut cuts, mut done) = (Vec::new(), 0);
    loop {
        let size = ((total - done) / (2 * threads)).clamp(LEAST_PIECE, MOST_PIECE);
        let target = done + size;
        let i = from + weights.partition_point(|&w| w < target);
        let i = i
            .max(from + 1)
            .max(2)
            .max(cuts.last().map_or(0, |&c| c + 1));
        if target >= total || i >= blocks.len() {
            break;
        }
        cuts.push(i);
        done = weights[i - from];
    }
    let threads = threads.min(cuts.len() as u64 + 1) as usize;
    Plan { threads, cuts }
}

/// Lay out top-level blocks `range` after the rows `b` has, in the pieces `plan` cuts them into,
/// on its threads (LAY-015). This thread lays out the first piece in `b`, then each thread claims
/// the next piece no thread has, in order, and lays it out alone; this one stitches the pieces
/// onto `b`'s in order as they come, between pieces of its own. A top-level block's rows depend
/// only on the block, the params, the measure and the glyphs (LAY-014), so the rows laid out in
/// pieces are the rows laid out in one. A piece stitched goes back to a pool whose buffers the
/// next piece claimed is laid out in, and each thread hands its builder's buffers on from piece
/// to piece ([`Kept`]): allocated anew, the threads waited on each other at malloc's one arena
/// (L's resize 5 context switches a layout to 26, +23% CPU). The threads are the
/// [crew](crate::crew)'s, kept for the process: three started for each layout took 45 µs of CPU,
/// L's resize +14%.
fn lay_out_split(b: &mut Builder<'_>, range: Range<usize>, plan: &Plan) {
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::{Mutex, PoisonError};
    let (doc, Range { start: from, end }) = (b.doc, range);
    let Some(&first) = plan.cuts.first() else {
        lay_out_blocks(b, from, end, None);
        return;
    };
    let cuts = &plan.cuts;
    debug_assert!(
        cuts.is_sorted() && first > from && first >= 2 && cuts[cuts.len() - 1] < end,
        "cuts {cuts:?} of {from}..{end}"
    );
    let (measure, glyphs, screen) = (b.measure, b.g, b.screen);
    let shape = (b.out.params, b.out.numbers, b.out.margin);
    // piece k (1 to n) is blocks cuts[k - 1] to cuts[k], the last to the end
    let n = cuts.len();
    let next = AtomicUsize::new(1);
    let claim = || Some(next.fetch_add(1, Ordering::Relaxed)).filter(|&k| k <= n);
    let pool = Mutex::new(Vec::<Layout>::new());
    let pooled = || pool.lock().unwrap_or_else(PoisonError::into_inner);
    let lay_out = |k: usize, kept: &mut Kept| {
        let blocks = cuts[k - 1]..cuts.get(k).copied().unwrap_or(end);
        let bytes = block_bytes(doc, blocks.clone());
        let out = Layout::piece(shape, doc, bytes, screen, pooled().pop());
        let mut p = Builder::with(doc, measure, glyphs, out, screen, mem::take(kept));
        lay_out_blocks(&mut p, blocks.start, blocks.end, None);
        *kept = p.keep(true);
        p.out
    };
    // piece k's slot, once it's laid out: `None` when the helper at it panicked (std's channel
    // was 20 KB of the binary)
    let slots = Mutex::new(
        (0..=n)
            .map(|_| None)
            .collect::<Vec<Option<Option<Layout>>>>(),
    );
    let slot = || slots.lock().unwrap_or_else(PoisonError::into_inner);
    let filled = std::sync::Condvar::new();
    let fill = |k: usize, piece: Option<Layout>| {
        slot()[k] = Some(piece);
        filled.notify_one();
    };
    let help = || {
        /// Fills its piece's slot with `None` when the thread panics on it.
        struct Claimed<'f>(&'f (dyn Fn(usize, Option<Layout>) + Sync), usize);
        impl Drop for Claimed<'_> {
            fn drop(&mut self) {
                (self.0)(self.1, None);
            }
        }
        let mut kept = Kept::default();
        while let Some(k) = claim() {
            let claimed = Claimed(&fill, k);
            let piece = lay_out(k, &mut kept);
            mem::forget(claimed);
            fill(k, Some(piece));
        }
    };
    crate::crew::with_help(plan.threads - 1, &help, || {
        lay_out_blocks(b, from, first, None);
        let mut kept = b.keep(false);
        let mut at = 1;
        while at <= n {
            let done = slot()[at].take();
            if let Some(piece) = done {
                // a piece a helper panicked on is laid out here, and the panic comes after
                let piece = piece.unwrap_or_else(|| lay_out(at, &mut kept));
                b.out.append(&piece);
                let mut pool = pooled();
                if pool.len() < plan.threads {
                    pool.push(piece);
                }
                drop(pool);
                at += 1;
            } else if let Some(k) = claim() {
                let piece = lay_out(k, &mut kept);
                slot()[k] = Some(Some(piece));
            } else {
                // a helper has it
                let mut s = slot();
                while s[at].is_none() {
                    s = filled.wait(s).unwrap_or_else(PoisonError::into_inner);
                }
            }
        }
        b.take_back(kept);
    });
    if cfg!(debug_assertions) {
        b.rows_end = b.out.spans.len() as u32;
    }
}

/// Where top-level block `i` starts in the source, about: its first line's start, or a block
/// without lines' (the footnotes) the next block's, the last line's past them.
fn block_start(doc: &Doc, i: usize) -> usize {
    let lines = &doc.line_starts;
    let line = doc
        .blocks
        .get(i..)
        .unwrap_or_default()
        .iter()
        .find_map(|b| b.src.start.checked_sub(1));
    let at = line.map_or(lines.last(), |l| lines.get(l as usize));
    at.copied().unwrap_or(0) as usize
}

/// The source bytes of top-level blocks `range`, about.
fn block_bytes(doc: &Doc, range: Range<usize>) -> usize {
    block_start(doc, range.end).saturating_sub(block_start(doc, range.start))
}

impl Layout {
    /// An empty layout for a piece (LAY-015) of about `bytes` of `doc`'s source, in the buffers
    /// of `spare`, a piece stitched already, if there is one: its params, line numbers' and
    /// margin's columns those of the layout it's stitched onto, with room as [`relayout_lines`]
    /// gives.
    fn piece(
        (params, numbers, margin): (LayoutParams, u16, u16),
        doc: &Doc,
        bytes: usize,
        screen: bool,
        spare: Option<Layout>,
    ) -> Layout {
        let mut out = spare.unwrap_or_else(|| Layout::empty(params));
        (out.params, out.numbers, out.margin) = (params, numbers, margin);
        (out.spans_end, out.rest, out.file) = (0, None, None);
        out.text.clear();
        if out.text.capacity() < 2 * bytes - bytes / 4 {
            // as `room` does
            out.text = String::with_capacity(2 * bytes);
        }
        out.spans.clear();
        room(&mut out.spans, bytes / 8);
        out.rows.clear();
        room(&mut out.rows, bytes / 48);
        out.search.clear();
        out.row_segs.clear();
        if screen {
            room(&mut out.search, bytes / 20);
            room(&mut out.row_segs, bytes / 48 + 1);
        }
        out.block_rows.clear();
        out.anchor_rows.clear();
        out.anchor_rows.resize(doc.anchors.len(), u32::MAX);
        out.headings.clear();
        out.hits.clear();
        out.grids.clear();
        out.tables.clear();
        out.code.clear();
        out.code
            .resize(doc.code_count as usize, CodeInfo::default());
        out.images.clear();
        out
    }

    /// Append `piece`, a layout of the top-level blocks after this one's laid out alone (LAY-015):
    /// its rows after these, everything that names a row, a span, a byte of the text, a search
    /// segment or an image slot moved past this one's.
    fn append(&mut self, piece: &Layout) {
        debug_assert!(self.rest.is_none() && piece.rest.is_none());
        debug_assert!(
            !self.is_file() && !piece.is_file(),
            "a whole file in pieces"
        );
        let text = self.text.len() as u32;
        let spans = self.spans.len() as u32;
        let rows = self.rows.len() as u32;
        let segs = self.search.len() as u32;
        let slots = self.images.len() as u32;
        self.text.push_str(&piece.text);
        self.spans_end = self.text.len() as u32;
        (self.spans).extend(piece.spans.iter().map(|s| Span {
            start: s.start + text,
            ..*s
        }));
        self.rows.extend(piece.rows.iter().map(|r| Row {
            first_span: r.first_span + spans,
            kind: match r.kind {
                RowKind::Image { slot } => RowKind::Image { slot: slot + slots },
                kind => kind,
            },
            ..*r
        }));
        let row = |r: &Range<u32>| r.start + rows..r.end + rows;
        (self.block_rows).extend(piece.block_rows.iter().map(row));
        for (at, &r) in self.anchor_rows.iter_mut().zip(&piece.anchor_rows) {
            if r != u32::MAX {
                *at = r + rows;
            }
        }
        (self.headings).extend(piece.headings.iter().map(|h| HeadingRow {
            row: h.row + rows,
            ..*h
        }));
        self.hits.extend(piece.hits.iter().map(|h| Hit {
            row: h.row + rows,
            ..h.clone()
        }));
        if !piece.row_segs.is_empty() {
            // the rows after the last with a segment start where the piece's first does
            self.row_segs.resize(rows as usize, segs);
            (self.row_segs).extend(piece.row_segs.iter().map(|&s| s + segs));
        }
        self.search.extend_from_slice(&piece.search);
        (self.grids).extend(piece.grids.iter().map(|g| GridRows {
            header: row(&g.header),
            end: g.end + rows,
        }));
        (self.tables).extend(piece.tables.iter().map(|t| TableRows {
            table: t.table,
            rows: row(&t.rows),
        }));
        for (at, c) in self.code.iter_mut().zip(&piece.code) {
            if *c != CodeInfo::default() {
                *at = *c;
            }
        }
        (self.images).extend(piece.images.iter().map(|i| ImageSlot {
            row: i.row + rows,
            ..*i
        }));
    }
}

/// Whether a blank row comes before top-level block `i`: before all but the first, and the second
/// where the first is properties that took no rows (hidden, or none to show). Block 1's looks at
/// the first of `b`'s [`Layout::block_rows`], which must be block 0's.
fn gap_before(b: &Builder<'_>, i: usize) -> bool {
    match i {
        0 => false,
        1 => {
            let hidden = matches!(b.doc.blocks[0].kind, BlockKind::Properties(_));
            !(hidden && b.out.block_rows[0].is_empty())
        }
        _ => true,
    }
}

/// Lay out the document's top-level blocks from block `from` to block `to`, after the rows `b`
/// has. With `head`, stop once the rows pass it: the first block left, if any is.
fn lay_out_blocks(b: &mut Builder<'_>, from: usize, to: usize, head: Option<u32>) -> Option<usize> {
    let doc = b.doc;
    for (i, block) in doc.blocks[..to].iter().enumerate().skip(from) {
        if head.is_some_and(|rows| b.out.row_count() > rows) {
            return Some(i);
        }
        if gap_before(b, i) {
            b.blank_row();
        }
        let first = b.out.row_count();
        b.block(block);
        b.out.block_rows.push(first..b.out.row_count());
    }
    debug_assert_eq!(
        b.out.spans_end as usize,
        b.out.text.len(),
        "text past the last span"
    );
    None
}

/// Lay out the top-level blocks `part` shows, and on to one that renders source past its rows: the
/// first block left, if any is.
fn lay_out_part(b: &mut Builder<'_>, part: Part) -> Option<usize> {
    let (doc, to) = (b.doc, part.blocks(b.doc));
    // the row the line lands on, and the rows looked at for it
    let (mut landed, mut looked) = (part.line.is_none().then_some(0), 0);
    // the rows looked at for one past the end that renders source
    let mut past = 0;
    for (i, block) in doc.blocks[..to].iter().enumerate() {
        let rows = &b.out.rows;
        // no block from here on holds the line, as they come in its order
        if let Some(line) = part.line
            && landed.is_none()
            && block.src.start > line
        {
            landed = match looked {
                0 => b.out.row_for_line(line).map(|r| r as usize),
                _ => (rows[looked..].iter())
                    .position(|r| r.src.start > line)
                    .map(|r| looked + r),
            };
            looked = rows.len();
        }
        if let (Some(landed), Some(most)) = (landed, part.rows) {
            past = past.max(landed.saturating_add(most));
            if (rows.get(past..)).is_some_and(|rows| rows.iter().any(|r| !r.src.is_none())) {
                return Some(i);
            }
            past = past.max(rows.len());
        }
        lay_out_blocks(b, i, i + 1, None);
    }
    (to < doc.blocks.len()).then_some(to)
}

/// Lay out what [`crate::doc::file::append`] added to a document that is one whole-file code
/// block (FEAT-027): the rows of its lines from line `from` (0-based), which starts at byte `at`
/// of its text, after the rows `layout` has, as [`relayout`] lays them out, on the screen. False,
/// and nothing changes, when the rows before them would change too: the line numbers grew a
/// digit, or the document is no such block.
pub fn append_lines(
    layout: &mut Layout,
    doc: &Doc,
    measure: &Measure,
    glyphs: &Glyphs,
    (from, at): (u32, usize),
) -> bool {
    let params = layout.params;
    let [
        Block {
            kind: BlockKind::Code(code),
            ..
        },
    ] = &doc.blocks[..]
    else {
        return false;
    };
    if !code.whole_file
        || !layout.is_file()
        || code.diagram.is_some()
        || number_width(doc.line_count(), params) != layout.numbers
        || layout.block_rows.len() != 1
    {
        return false;
    }
    let out = mem::replace(layout, Layout::empty(params));
    let mut b = Builder::new(doc, measure, glyphs, out, true);
    let columns = code::Columns::of(&b);
    code::layout_file(&mut b, code, (from, at), &columns);
    b.out.block_rows[0].end = b.out.row_count();
    b.out.end_segs();
    *layout = b.out;
    true
}

/// The buffers a [`Builder`] reuses from block to block, handed on to the next builder of the same
/// thread: a layout's pieces (LAY-015) took them each anew, grown from nothing, and the threads
/// waited on each other at malloc's one arena.
#[derive(Default)]
struct Kept {
    spare: Vec<Prefix>,
    scratch: Wrapped,
    wraps: wrap::Scratch,
    cells: Vec<Wrapped>,
    flat: table::Cells,
}

impl<'a> Builder<'a> {
    /// A builder that goes on from `out`, its numbers and margin set: the columns left of them
    /// are taken from the width.
    fn new(
        doc: &'a Doc,
        measure: &'a Measure,
        glyphs: &'a Glyphs,
        out: Layout,
        screen: bool,
    ) -> Self {
        Self::with(doc, measure, glyphs, out, screen, Kept::default())
    }

    /// The buffers to hand on to another builder, which [`Builder::take_back`] takes back; with
    /// `prefixes`, the prefixes pushed too, of a builder done with.
    fn keep(&mut self, prefixes: bool) -> Kept {
        let mut spare = mem::take(&mut self.spare);
        if prefixes {
            spare.append(&mut self.prefixes);
        }
        Kept {
            spare,
            scratch: mem::take(&mut self.scratch),
            wraps: mem::take(&mut self.wraps),
            cells: mem::take(&mut self.cells),
            flat: mem::take(&mut self.flat),
        }
    }

    fn take_back(&mut self, kept: Kept) {
        (self.spare, self.scratch, self.wraps) = (kept.spare, kept.scratch, kept.wraps);
        (self.cells, self.flat) = (kept.cells, kept.flat);
    }

    /// [`Builder::new`] in the buffers another builder [kept](Builder::keep).
    fn with(
        doc: &'a Doc,
        measure: &'a Measure,
        glyphs: &'a Glyphs,
        out: Layout,
        screen: bool,
        kept: Kept,
    ) -> Self {
        let Kept {
            spare,
            scratch,
            wraps,
            cells,
            flat,
        } = kept;
        let (params, margin) = (out.params, out.margin);
        let out_spans = out.spans.len() as u32;
        // the rows lay out beside the numbers; `out.params` keeps the width asked for, which is
        // what relayouts compare
        let inner = LayoutParams {
            width: params.width - out.numbers,
            ..params
        };
        let mut b = Builder {
            doc,
            measure,
            g: glyphs,
            params: inner,
            out,
            screen,
            counts: true,
            prefixes: Vec::new(),
            spare,
            prefix_width: 0,
            right_margin: margin,
            text_key: StyleKey::Text,
            list_depth: 0,
            pin: None,
            row_start: 0,
            rows_end: out_spans,
            col: 0,
            search_col: 0,
            stripe: None,
            striped: false,
            scratch,
            wraps,
            cells,
            flat,
        };
        if margin > 0 {
            b.push_prefix(&" ".repeat(margin as usize), StyleKey::Text);
        }
        b
    }
}

/// Room for `n` items in `v`, emptied, which may be a spare layout's buffer: kept when it holds
/// 7/8 of that already, else freed first and `n` taken as a fresh layout takes it. `reserve` on a
/// buffer that holds less grows it by doubling, so a reload a few bytes longer than the text laid
/// out in its spare doubled XL's text and spans, 3.85 → 7.70 and 2.89 → 5.78 MiB (MEM-020); the
/// room is an estimate with slack, and a layout that runs past it grows as a fresh one does.
// `.clear()` would keep the memory this frees; clippy before 1.101 doesn't know the lint
#[allow(unknown_lints, clippy::new_instead_of_clear)]
fn room<T>(v: &mut Vec<T>, n: usize) {
    debug_assert!(v.is_empty());
    if v.capacity() < n - n / 8 {
        *v = Vec::new();
        v.reserve(n);
    }
}

/// The columns line numbers take: the last line's digits and a space, when they're on and leave
/// the document as much room as the margin needs.
fn number_width(lines: u32, params: LayoutParams) -> u16 {
    if params.line_numbers == LineNumbers::Off {
        return 0;
    }
    let width = lines.max(1).ilog10() as u16 + 2;
    if params.width >= width + 24 { width } else { 0 }
}

/// `text` in at most `width` columns (but for a `…` in fewer than one), cut with `…` when it's
/// wider. Measured as [`text_width`] measures the whole: a character's own width can be less
/// than it takes beside the next (an emoji, then U+FE0F), and a key cut by those widths came
/// out wider than its column, which underflowed its padding (fuzz, 2026-11-22).
fn fit(text: &str, width: usize) -> String {
    if text_width(text) <= width {
        return text.to_owned();
    }
    let mut out = String::new();
    for c in text.chars() {
        out.push(c);
        if text_width(&out) + 1 > width {
            out.pop();
            break;
        }
    }
    out.push('…');
    out
}

/// The part of an image block's alt text that renders: its search unit's text.
pub fn image_alt(alt: &str) -> &str {
    alt.trim()
}

/// Indentation pushed by a container: a bullet, a quote bar, a heading prefix. Its texts hold
/// what [`push_span`] would write, NBSPs as spaces, so each row copies them unchecked (LAY-002).
struct Prefix {
    /// Shown on the container's first row.
    first: String,
    /// Shown on every later row; as wide as `first`.
    rest: String,
    key: StyleKey,
    width: u16,
    used: bool,
}

struct Builder<'a> {
    doc: &'a Doc,
    measure: &'a Measure,
    g: &'a Glyphs,
    params: LayoutParams,
    out: Layout,
    /// Whether to record [`Layout::search`] and [`Layout::hits`]: not for print (MEM-05).
    screen: bool,
    /// Whether to count a whole file's rows: not where they're read in order, which finds the end
    /// as it comes to it ([`Extent::InOrder`], LAY-018).
    counts: bool,
    prefixes: Vec<Prefix>,
    /// Prefixes popped, kept for [`Builder::push_prefix_of`] to write over: each quote's bar,
    /// item's bullet and callout's icon took three allocations, and quotes' layout spent 7% of
    /// its instructions in `str::replace` (LAY-010).
    spare: Vec<Prefix>,
    prefix_width: u16,
    right_margin: u16,
    /// The base style of prose: `Text`, or `Quote` inside a block quote.
    text_key: StyleKey,
    list_depth: usize,
    /// The source lines of the embed being laid out (OBS-007): every row of a note transcluded
    /// is its embed's line, for the gutter, line numbers, `e` and a reload's anchor alike.
    pin: Option<LineRange>,
    /// Where the row being built starts in `out.spans`.
    row_start: u32,
    /// Where the last row's spans end, checked and kept up in debug builds only: a row's spans
    /// run to the next row's first ([`Row::first_span`]), so none may come between two rows.
    rows_end: u32,
    /// The column the next span lands in.
    col: u16,
    /// The column where the last search segment ends.
    search_col: u16,
    /// The stripe of the row being built.
    stripe: Option<Range<u16>>,
    /// Whether the table row being built is striped.
    striped: bool,
    /// The last paragraph's wrap, whose buffers the next one reuses.
    scratch: Wrapped,
    /// What the last paragraph's [`wrap::wrap`] kept between flattening and packing (its source
    /// lines, and the masks of its fast path, LAY-007), their buffers the next one's.
    wraps: wrap::Scratch,
    /// Table cells' wraps done with, whose buffers the next row's reuse.
    cells: Vec<Wrapped>,
    /// The table being laid out's cells, flattened (LAY-003); its buffers are the next table's.
    flat: table::Cells,
}

/// A span's style: key, inline markup, link.
type Look = (StyleKey, InlineStyle, Option<LinkId>);

fn push_span(out: &mut Layout, row_start: u32, col: &mut u16, text: &str, width: u16, look: Look) {
    if text.is_empty() {
        return;
    }
    let start = out.text.len() as u32;
    push_spaced(&mut out.text, text);
    let end = out.text.len() as u32;
    push_range(out, row_start, col, start..end, width, look);
}

/// `text` written to the end of `out`, its NBSPs as spaces: a span's text, a prefix's.
fn push_spaced(out: &mut String, text: &str) {
    // 0xa0 ends NBSP's encoding (and others'); most texts don't have it, and memchr is quick
    if text.as_bytes().contains(&0xa0) {
        out.extend(text.chars().map(|c| if c == NBSP { ' ' } else { c }));
    } else {
        out.push_str(text);
    }
}

/// [`push_span`] of `text` in style `key`, which holds no [`NBSP`]: copied unchecked.
fn push_text(
    out: &mut Layout,
    row_start: u32,
    col: &mut u16,
    text: &str,
    width: u16,
    key: StyleKey,
) {
    if text.is_empty() {
        return;
    }
    debug_assert!(!text.contains(NBSP));
    let start = out.text.len() as u32;
    out.text.push_str(text);
    let end = out.text.len() as u32;
    push_range(
        out,
        row_start,
        col,
        start..end,
        width,
        (key, InlineStyle::NONE, None),
    );
}

/// Append the bytes `segs` of `w` cover, one run of them that follow each other in its buffer,
/// with their [`PAD`]s as spaces: as many bytes, so their offsets hold. Copied whole, then every
/// pad in the copy turned into a space in place, a loop that vectorizes (LAY-006; the copy was
/// split at each pad of the pieces' decorations before, and at each `memchr` hit before LAY-002).
/// Only ada's decorations hold a pad: [`clean_char`](wrap::clean_char) makes the source's control
/// characters spaces.
fn push_padded(out: &mut String, w: &Wrapped, segs: &[Seg]) {
    let (Some(first), Some(last)) = (segs.first(), segs.last()) else {
        return;
    };
    let at = out.len();
    out.push_str(&w.buf[first.start as usize..last.end as usize]);
    // SAFETY: a PAD and a space are each one byte of ASCII, so the text stays UTF-8
    let copy = unsafe { &mut out.as_mut_vec()[at..] };
    for b in copy {
        *b = if *b == PAD as u8 { b' ' } else { *b };
    }
}

/// A span over `start..end` of [`Layout::text`], already there, which starts where the last span
/// ends; merged into the row's last span when that one has the same look and bytes (one without
/// is blanks, [`push_blanks`]).
fn push_range(
    out: &mut Layout,
    row_start: u32,
    col: &mut u16,
    Range { start, end }: Range<u32>,
    width: u16,
    look: Look,
) {
    let (key, inline, link) = look;
    let link = link.unwrap_or(NO_LINK);
    *col = col.saturating_add(width);
    // the spans keep only their starts (MEM-010), so a gap would show in the span before it
    debug_assert_eq!(start, out.spans_end, "a gap between spans");
    debug_assert!(
        start < end || width == 0,
        "blanks without bytes in push_range"
    );
    out.spans_end = end;
    if out.spans.len() as u32 > row_start
        && let Some(last) = out.spans.last_mut()
        && (last.key, last.inline, last.link) == (key, inline, link)
        && last.start < start
    {
        last.width = last.width.saturating_add(width);
        return;
    }
    out.spans.push(Span {
        start,
        link,
        width,
        key,
        inline,
    });
}

/// `text`, prefix `p`'s on this row: an indent or a bullet's hanging one as [`push_blanks`]'
/// blanks, `more` as there.
fn push_prefix_text(
    out: &mut Layout,
    row_start: u32,
    col: &mut u16,
    text: &str,
    p: &Prefix,
    more: bool,
) {
    match text.bytes().all(|b| b == b' ') {
        true => push_blanks(out, row_start, col, p.width, p.key, more),
        false => push_text(out, row_start, col, text, p.width, p.key),
    }
}

/// `n` blanks in style `key`, in a span without bytes (LAY-022) but where bytes take less: after a
/// span of the same look with bytes, which they join, and, when `more` (text of their look may
/// come next, which can't join a span without bytes), as a span of their own; neither from
/// [`BLANKS_SPLIT`] on.
fn push_blanks(out: &mut Layout, row_start: u32, col: &mut u16, n: u16, key: StyleKey, more: bool) {
    const SPACES: &str = "                                                                ";
    if n == 0 {
        return;
    }
    let look = (key, InlineStyle::NONE, NO_LINK);
    let start = out.spans_end;
    let last = (out.spans.len() as u32 > row_start)
        .then(|| out.spans.last_mut())
        .flatten()
        .filter(|s| (s.key, s.inline, s.link) == look);
    let bytes = match &last {
        Some(s) => s.start < start && n < BLANKS_SPLIT,
        None => more && n < BLANKS_SPLIT,
    };
    if bytes {
        debug_assert!(usize::from(n) <= SPACES.len() && out.text.len() == start as usize);
        out.text.push_str(&SPACES[..usize::from(n)]);
        let end = out.text.len() as u32;
        push_range(
            out,
            row_start,
            col,
            start..end,
            n,
            (key, InlineStyle::NONE, None),
        );
        return;
    }
    *col = col.saturating_add(n);
    let mut left = n;
    if let Some(s) = last.filter(|s| s.start == start) {
        let k = left.min(MOST_BLANKS - s.width.min(MOST_BLANKS));
        s.width += k;
        left -= k;
    }
    while left > 0 {
        let k = left.min(MOST_BLANKS);
        out.spans.push(Span {
            start,
            link: NO_LINK,
            width: k,
            key,
            inline: InlineStyle::NONE,
        });
        left -= k;
    }
}

impl Builder<'_> {
    /// Prose columns available after the prefixes.
    fn avail(&self) -> u16 {
        self.params
            .prose_width()
            .saturating_sub(self.prefix_width + self.right_margin)
            .max(1)
    }

    /// Table columns: tables may grow past the prose width up to the terminal (plan Q3).
    fn table_avail(&self) -> u16 {
        self.params
            .width
            .saturating_sub(self.prefix_width + self.right_margin)
            .max(1)
    }

    fn push_prefix(&mut self, first: &str, key: StyleKey) {
        self.push_prefix_of(&[first], key);
    }

    /// A prefix of `parts` written one after the other, in a prefix popped before if there is
    /// one: its strings are written over, not allocated again (LAY-010).
    fn push_prefix_of(&mut self, parts: &[&str], key: StyleKey) {
        let mut p = self.spare.pop().unwrap_or_else(|| Prefix {
            first: String::new(),
            rest: String::new(),
            key,
            width: 0,
            used: false,
        });
        p.first.clear();
        let mut width = 0;
        for part in parts {
            width += part.width() as u16;
            push_spaced(&mut p.first, part);
        }
        p.rest.clear();
        p.rest.extend(std::iter::repeat_n(' ', usize::from(width)));
        (p.key, p.width, p.used) = (key, width, false);
        self.prefixes.push(p);
        self.prefix_width += width;
    }

    /// A prefix that repeats on every row, like a quote bar.
    fn push_bar(&mut self, bar: &str, key: StyleKey) {
        self.push_prefix(bar, key);
        if let Some(p) = self.prefixes.last_mut() {
            p.rest.clear();
            push_spaced(&mut p.rest, bar);
        }
    }

    fn pop_prefix(&mut self) {
        if let Some(p) = self.prefixes.pop() {
            self.prefix_width -= p.width;
            self.spare.push(p);
        }
    }

    fn begin_row(&mut self) {
        self.row_start = self.out.spans.len() as u32;
        debug_assert_eq!(self.row_start, self.rows_end, "spans outside a row");
        self.col = 0;
        let Builder {
            prefixes,
            out,
            col,
            row_start,
            text_key,
            ..
        } = self;
        for i in 0..prefixes.len() {
            // the next prefix, or the prose after the last, joins an indent of its style while
            // it's bytes
            let next = prefixes.get(i + 1).map_or(*text_key, |n| n.key);
            let p = &mut prefixes[i];
            let text = if p.used { &p.rest } else { &p.first };
            push_prefix_text(out, *row_start, col, text, p, p.key == next);
            p.used = true;
        }
    }

    fn end_row(&mut self, src: LineRange, kind: RowKind) {
        let kind = match (self.stripe.take(), kind) {
            (Some(cols), RowKind::Text) => RowKind::Striped {
                from: cols.start,
                to: cols.end,
            },
            (stripe, kind) => {
                debug_assert!(stripe.is_none(), "a stripe on a {kind:?} row");
                kind
            }
        };
        self.out.rows.push(Row {
            first_span: self.row_start,
            src: self.pin.unwrap_or(src),
            kind,
        });
        if cfg!(debug_assertions) {
            self.rows_end = self.out.spans.len() as u32;
        }
    }

    fn blank_row(&mut self) {
        self.row_start = self.out.spans.len() as u32;
        debug_assert_eq!(self.row_start, self.rows_end, "spans outside a row");
        self.col = 0;
        let Builder {
            prefixes,
            out,
            col,
            row_start,
            ..
        } = self;
        for (i, p) in prefixes.iter().enumerate() {
            let more = prefixes.get(i + 1).is_some_and(|n| n.key == p.key);
            push_prefix_text(out, *row_start, col, &p.rest, p, more);
        }
        self.end_row(LineRange::NONE, RowKind::Blank);
    }

    fn text(&mut self, text: &str, key: StyleKey) {
        let width = text_width(text) as u16;
        push_span(
            &mut self.out,
            self.row_start,
            &mut self.col,
            text,
            width,
            (key, InlineStyle::NONE, None),
        );
    }

    /// `text`, a line of code's or a piece of it, in a span `width` columns wide. Its [`NBSP`]s
    /// stay, for paint to show as spaces: the highlighting's runs count their two bytes (LAY-025).
    fn code(&mut self, text: &str, width: u16) {
        if text.is_empty() {
            return;
        }
        let start = self.out.text.len() as u32;
        self.out.text.push_str(text);
        let end = self.out.text.len() as u32;
        push_range(
            &mut self.out,
            self.row_start,
            &mut self.col,
            start..end,
            width,
            (StyleKey::CodeText, InlineStyle::NONE, None),
        );
    }

    /// Pad the row with blanks up to `width` columns past the prefixes: [`Builder::blanks`].
    fn fill(&mut self, width: u16, key: StyleKey) {
        let target = self.prefix_width.saturating_add(width);
        self.blanks(target.saturating_sub(self.col), key);
    }

    /// `n` blanks that text of style `key` may follow, which joins them while they're bytes:
    /// [`push_blanks`]'s, without building them (LAY-01: a table's cells are padded on every row)
    /// or looking for an NBSP in them (LAY-004).
    fn spaces(&mut self, n: u16, key: StyleKey) {
        push_blanks(&mut self.out, self.row_start, &mut self.col, n, key, true);
    }

    /// `n` blanks that end what's in style `key` on the row: a row's edge, padding before a
    /// border or text of another style. A span without bytes, but short after text of the
    /// same look ([`push_blanks`]).
    fn blanks(&mut self, n: u16, key: StyleKey) {
        push_blanks(&mut self.out, self.row_start, &mut self.col, n, key, false);
    }

    /// `text`, `width` columns wide and without an [`NBSP`]: a glyph of ada's own, whose width is
    /// known (LAY-004: a table measured every border it drew).
    fn glyph(&mut self, text: &str, width: u16, key: StyleKey) {
        debug_assert!(!text.contains(NBSP) && text_width(text) == usize::from(width));
        let start = self.out.text.len() as u32;
        self.out.text.push_str(text);
        let end = self.out.text.len() as u32;
        let look = (key, InlineStyle::NONE, None);
        push_range(
            &mut self.out,
            self.row_start,
            &mut self.col,
            start..end,
            width,
            look,
        );
    }

    /// `glyph`, `width` columns wide, `n` times, written into the text as it goes (LAY-004).
    fn repeat(&mut self, glyph: &str, width: u16, n: u16, key: StyleKey) {
        if n == 0 || glyph.is_empty() {
            return;
        }
        // 0xa0 ends NBSP's encoding, as in `push_span`
        if glyph.as_bytes().contains(&0xa0) {
            self.text(&glyph.repeat(usize::from(n)), key);
            return;
        }
        let text = &mut self.out.text;
        let (start, len, count) = (text.len(), glyph.len(), usize::from(n));
        text.reserve(len * count);
        text.push_str(glyph);
        // doubling: a copy a power of two, not a copy a glyph
        let mut have = 1;
        while have < count {
            let k = have.min(count - have);
            text.extend_from_within(start..start + k * len);
            have += k;
        }
        let (start, end) = (start as u32, text.len() as u32);
        let look = (key, InlineStyle::NONE, None);
        let width = width.saturating_mul(n);
        push_range(
            &mut self.out,
            self.row_start,
            &mut self.col,
            start..end,
            width,
            look,
        );
    }

    /// Repeat `glyph` up to `width` columns past the prefixes.
    fn fill_with(&mut self, glyph: &str, width: u16, key: StyleKey) {
        let target = self.prefix_width.saturating_add(width);
        let gw = text_width(glyph) as u16;
        if self.col < target {
            self.repeat(glyph, gw, (target - self.col) / gw.max(1), key);
        }
    }

    fn emit_line(&mut self, w: &Wrapped, line: &Line) {
        let segs = w.line_segs(line);
        // Segs that follow each other in the buffer are copied into the text in one go, and
        // their spans are ranges of that copy (O-24): `copied` segs so far, and the last copy's
        // start in the text and in the buffer. A run of spaces between words keeps only its
        // first, so a line can take more than one copy. A buffer with an NBSP of the source's,
        // shorter as a space, takes the copy a seg at a time.
        let (mut copied, mut to, mut from_buf) = (0, 0, 0);
        for (i, seg) in segs.iter().enumerate() {
            let piece = &w.pieces[seg.piece as usize];
            let from = self.col;
            if let Some(unit) = w.unit.filter(|_| self.screen) {
                let (a, b) = (seg.start.max(piece.body_start), seg.end.min(piece.body_end));
                if a < b {
                    // the body's columns: an ASCII seg's are its bytes' (LAY-006)
                    let width = |x: u32, y: u32| match seg.ascii {
                        true => (y - x) as u16,
                        false => text_width(&w.buf[x as usize..y as usize]) as u16,
                    };
                    let (col, end) = if (a, b) == (seg.start, seg.end) {
                        (from, from + seg.width)
                    } else {
                        let col = from + width(seg.start, a);
                        (col, col + width(a, b))
                    };
                    let at = |x: u32| piece.unit_off + (x - piece.body_start);
                    self.search_seg(unit, at(a)..at(b), col..end);
                }
            }
            let look = (piece.key, piece.inline, piece.link);
            if w.nbsp {
                let text = w.seg_text(seg);
                let text = match w.pads {
                    true => &text.replace(PAD, " "),
                    false => text,
                };
                push_span(
                    &mut self.out,
                    self.row_start,
                    &mut self.col,
                    text,
                    seg.width,
                    look,
                );
            } else {
                if i == copied {
                    let mut end = i + 1;
                    while end < segs.len() && segs[end].start == segs[end - 1].end {
                        end += 1;
                    }
                    (to, from_buf) = (self.out.text.len() as u32, seg.start);
                    match w.pads {
                        true => push_padded(&mut self.out.text, w, &segs[i..end]),
                        false => {
                            let text = &w.buf[seg.start as usize..segs[end - 1].end as usize];
                            self.out.text.push_str(text);
                        }
                    }
                    copied = end;
                }
                let start = to + (seg.start - from_buf);
                let range = start..start + (seg.end - seg.start);
                push_range(
                    &mut self.out,
                    self.row_start,
                    &mut self.col,
                    range,
                    seg.width,
                    look,
                );
            }
            if let Some(link) = piece.link {
                // no bytes between the line before and this one: the break was inside a word
                let joined = i == 0
                    && (line.segs.start as usize)
                        .checked_sub(1)
                        .is_some_and(|before| w.segs[before].end == seg.start);
                self.hit(from, self.col, link, joined);
            }
        }
    }

    fn emit_lines(&mut self, w: &Wrapped) {
        for line in &w.lines {
            self.begin_row();
            self.emit_line(w, line);
            self.end_row(line.src, RowKind::Text);
        }
    }

    /// Record that bytes `range` of `unit` render on the current row in columns `cols`.
    fn search_seg(&mut self, unit: UnitId, range: Range<u32>, cols: Range<u16>) {
        if !self.screen {
            return;
        }
        let row = self.out.row_count();
        // the last segment is on this row when the row has a start, and segments from it
        let on_row = (self.out.row_segs.len() == row as usize + 1)
            .then(|| self.out.row_segs[row as usize] as usize)
            .is_some_and(|first| first < self.out.search.len());
        if on_row
            && let Some(last) = self.out.search.last_mut()
            && (last.unit, last.end) == (unit, range.start)
            && self.search_col == cols.start
        {
            last.end = range.end;
        } else {
            self.out.seg_on(row);
            self.out.search.push(SearchSeg {
                unit,
                start: range.start,
                end: range.end,
                col: cols.start.into(),
            });
        }
        self.search_col = cols.end;
    }

    /// A link's cells in a row of code (FEAT-029): in one that doesn't wrap, `window` is the
    /// column its block's window starts at.
    fn code_hit(
        &mut self,
        row: u32,
        cols: Range<LineCol>,
        link: LinkId,
        joined: bool,
        window: Option<WindowCol>,
    ) {
        if !self.screen || cols.is_empty() {
            return;
        }
        self.out.hits.push(Hit {
            row,
            cols,
            link,
            joined,
            window,
        });
    }

    fn hit(&mut self, from: u16, to: u16, link: LinkId, joined: bool) {
        if !self.screen {
            return;
        }
        let row = self.out.row_count();
        let (from, to) = (LineCol::from(from), LineCol::from(to));
        if let Some(h) = self.out.hits.last_mut()
            && h.row == row
            && h.link == link
            && h.cols.end == from
        {
            h.cols.end = to;
            return;
        }
        self.out.hits.push(Hit {
            row,
            cols: from..to,
            link,
            joined,
            window: None,
        });
    }

    fn blocks(&mut self, blocks: &[Block], tight: bool) {
        for (i, block) in blocks.iter().enumerate() {
            if i > 0 && !tight {
                self.blank_row();
            }
            self.block(block);
        }
    }

    fn block(&mut self, block: &Block) {
        // one call of `code::layout`, a properties block's source through it too: a second took it
        // out of line, and fenced code's layout +3.4% in instructions
        let code = match &block.kind {
            BlockKind::Code(code) => code,
            BlockKind::Properties(p) => match self.properties(p) {
                Some(source) => source,
                None => return,
            },
            _ => return self.other_block(block),
        };
        code::layout(self, code, block.src);
    }

    fn other_block(&mut self, block: &Block) {
        match &block.kind {
            BlockKind::Heading {
                level,
                inlines,
                anchor,
            } => self.heading(*level, inlines, *anchor),
            BlockKind::Paragraph(inlines) => {
                self.paragraph(self.doc.runs(inlines), inlines.unit, self.text_key, None);
            }
            BlockKind::Math(inlines) => self.math(inlines),
            BlockKind::List(list) => self.list(list),
            BlockKind::Quote { callout, blocks } => {
                self.quote(callout.as_ref(), blocks, block.src);
            }
            BlockKind::Code(_) | BlockKind::Properties(_) => {}
            BlockKind::Table(table) => table::layout(self, table),
            BlockKind::Image { link, alt, unit } => self.image(*link, alt, *unit, block.src),
            BlockKind::Rule => self.rule(block.src),
            BlockKind::Html(html) => self.html(html, block.src),
            BlockKind::FootnoteDefs => self.footnotes(),
            BlockKind::Embed(e) => self.embed(e, block.src),
        }
    }

    /// A note's properties (ADR-46): a compact block of dim `key  value` rows, without borders,
    /// the keys in a column as wide as the widest (at most a third of the prose width, longer
    /// ones cut), each value wrapped under itself; past [`MAX_PROPERTIES`], a row says how many
    /// more. `source` mode, and a block ada couldn't read, show the front matter as written: the
    /// code block returned, which [`Builder::block`] lays out.
    fn properties<'p>(&mut self, p: &'p Properties) -> Option<&'p CodeBlock> {
        match self.params.properties {
            PropertiesMode::Hide => return None,
            mode if mode.as_written(p) => return Some(&p.source),
            _ => {}
        }
        let shown = match p.rows.len() {
            n if n <= MAX_PROPERTIES + 1 => n,
            _ => MAX_PROPERTIES,
        };
        let keys: Vec<String> = p.rows[..shown]
            .iter()
            .map(|r| wrap::clean(&r.key))
            .collect();
        let cap = usize::from(self.avail() / 3).max(4);
        let width = keys
            .iter()
            .map(|k| text_width(k))
            .max()
            .unwrap_or(0)
            .min(cap);
        for (row, key) in p.rows[..shown].iter().zip(keys) {
            let mut key = fit(&key, width);
            let pad = width.saturating_sub(text_width(&key));
            key.extend(std::iter::repeat_n(' ', pad + 2));
            self.push_prefix(&key, StyleKey::PropertyKey);
            let runs = self.doc.runs(&row.value);
            if runs.is_empty() {
                self.begin_row();
                self.end_row(row.src, RowKind::Text);
            } else {
                self.property_value(runs, row.value.unit);
            }
            self.pop_prefix();
        }
        if let [first, .., last] | [first @ last] = &p.rows[shown..] {
            let more = format!("+{} more", p.rows.len() - shown);
            let more = fit(&more, usize::from(self.avail()));
            self.begin_row();
            self.text(&more, StyleKey::PropertyKey);
            self.end_row(LineRange::new(first.src.start, last.src.end), RowKind::Text);
        }
        None
    }

    /// A property's value, wrapped under itself in at most [`MAX_VALUE_ROWS`] rows.
    fn property_value(&mut self, runs: &[Run], unit: UnitId) {
        let avail = self.avail();
        let into = std::mem::take(&mut self.scratch).recycle(Some(unit));
        let doc = (self.doc, Some(&self.measure.marks));
        let key = StyleKey::PropertyValue;
        let mut w = wrap::wrap(into, &mut self.wraps, runs, key, avail, doc, self.g, None);
        let all = w.lines.len();
        let shown = match all {
            n if n <= MAX_VALUE_ROWS => n,
            _ => MAX_VALUE_ROWS - 1,
        };
        let cut = (w.lines[shown..].iter()).fold(LineRange::NONE, |r, l| r.union(l.src));
        // through `emit_lines`, as a paragraph's: a second caller of `emit_line` took it out of
        // line, and fenced code's layout +3.4% in instructions
        w.lines.truncate(shown);
        self.emit_lines(&w);
        if shown < all {
            let more = format!("+{} more lines", all - shown);
            let more = fit(&more, usize::from(avail));
            self.begin_row();
            self.text(&more, StyleKey::PropertyKey);
            self.end_row(cut, RowKind::Text);
        }
        self.scratch = w;
    }

    fn paragraph(&mut self, runs: &[Run], unit: UnitId, key: StyleKey, suffix: Option<&str>) {
        let avail = self.avail();
        let into = std::mem::take(&mut self.scratch).recycle(Some(unit));
        let doc = (self.doc, Some(&self.measure.marks));
        let w = wrap::wrap(into, &mut self.wraps, runs, key, avail, doc, self.g, suffix);
        self.emit_lines(&w);
        self.scratch = w;
    }

    /// Display math typeset (OBS-003): its rows set as a block in the middle of the prose width,
    /// their alignment kept; a row wider than that wraps as a paragraph's line does.
    fn math(&mut self, inlines: &Inlines) {
        let runs = self.doc.runs(inlines);
        let widest = (runs.iter())
            .map(|r| text_width(self.doc.run_text(r)))
            .max()
            .unwrap_or(0);
        let indent = usize::from(self.avail()).saturating_sub(widest) / 2;
        if indent > 0 {
            self.push_prefix(&" ".repeat(indent), self.text_key);
        }
        self.paragraph(runs, inlines.unit, self.text_key, None);
        if indent > 0 {
            self.pop_prefix();
        }
    }

    fn heading(&mut self, level: u8, inlines: &Inlines, anchor: AnchorId) {
        let row = self.out.row_count();
        if let Some(slot) = self.out.anchor_rows.get_mut(anchor as usize) {
            *slot = row;
        }
        // a transcluded note's headings are its own: not the outline's, nor the heading path's
        if self.pin.is_none() {
            self.out.headings.push(HeadingRow { row, level, anchor });
        }
        let key = StyleKey::heading(level);
        let g = self.g;
        let (prefix, suffix) = &g.heading[usize::from(level.clamp(1, 6) - 1)];
        self.push_prefix(prefix, key);
        self.paragraph(self.doc.runs(inlines), inlines.unit, key, Some(suffix));
        self.pop_prefix();
    }

    fn list(&mut self, list: &List) {
        let g = self.g;
        let depth = self.list_depth;
        self.list_depth += 1;
        let last = list
            .start
            .map(|s| u64::from(s).saturating_add(list.items.len().saturating_sub(1) as u64));
        let num_width = last.map_or(0, |n| n.to_string().len());
        for (i, item) in list.items.iter().enumerate() {
            if i > 0 && !list.tight {
                self.blank_row();
            }
            let (marker, key) = match (item.task, list.start) {
                (Some(task), _) => {
                    let (glyph, key) = g.task_box(task);
                    (glyph.to_owned(), key)
                }
                (None, Some(start)) => (
                    format!(
                        "{:>num_width$}. ",
                        u64::from(start).saturating_add(i as u64)
                    ),
                    StyleKey::ListNumber,
                ),
                (None, None) => (
                    format!("{} ", g.bullets[depth % g.bullets.len()]),
                    StyleKey::ListBullet,
                ),
            };
            self.push_prefix(&marker, key);
            if item.blocks.is_empty() {
                self.begin_row();
                self.end_row(item.src, RowKind::Text);
            } else {
                self.blocks(&item.blocks, list.tight);
            }
            self.pop_prefix();
        }
        self.list_depth -= 1;
    }

    fn quote(&mut self, callout: Option<&Callout>, blocks: &[Block], src: LineRange) {
        let g = self.g;
        self.push_bar(&g.quote_bar, StyleKey::QuoteBar);
        let saved = std::mem::replace(&mut self.text_key, StyleKey::Quote);
        if let Some(callout) = callout {
            self.callout_title(callout);
        }
        self.blocks(blocks, false);
        if blocks.is_empty() && callout.is_none() {
            self.begin_row();
            self.end_row(src, RowKind::Text);
        }
        self.text_key = saved;
        self.pop_prefix();
    }

    /// A note transcluded (OBS-007): behind a quote's bar, the embed's link to it (`↳ note`),
    /// then its blocks, without its properties, in the prose's style around it. Its rows are the
    /// embed's source lines ([`Builder::pin`]), the outermost embed's when they nest.
    fn embed(&mut self, e: &Embed, src: LineRange) {
        let g = self.g;
        let outer = self.pin.is_none();
        if outer {
            self.pin = Some(src);
        }
        self.push_bar(&g.quote_bar, StyleKey::QuoteBar);
        let runs = self.doc.runs(&e.title);
        self.paragraph(runs, e.title.unit, self.text_key, None);
        let blocks = match e.blocks.first().map(|b| &b.kind) {
            Some(BlockKind::Properties(_)) => &e.blocks[1..],
            _ => &e.blocks[..],
        };
        self.blocks(blocks, false);
        self.pop_prefix();
        if outer {
            self.pin = None;
        }
    }

    /// A callout's title (OBS-002): its kind's icon, then the title in the kind's color, wrapped
    /// under itself, and the fold mark of one that folds, open as the callout is shown.
    fn callout_title(&mut self, callout: &Callout) {
        let g = self.g;
        let key = StyleKey::callout(callout.kind);
        let icon = &g.callout[callout.kind as usize];
        let fold = callout.fold.map(|_| format!(" {}", g.fold[0]));
        match icon.is_empty() {
            true => self.push_prefix("", key),
            false => self.push_prefix_of(&[icon, " "], key),
        }
        let runs = self.doc.runs(&callout.title);
        self.paragraph(runs, callout.title.unit, key, fold.as_deref());
        self.pop_prefix();
    }

    /// A block image: reserved rows and a caption when its size is known and the terminal can
    /// show images, otherwise a `🖼 alt (path)` line. Obsidian's size for it (`|100`, OBS-008)
    /// caps its pixels, as the terminal's cells measure them.
    fn image(&mut self, link: LinkId, alt: &str, unit: UnitId, src: LineRange) {
        let link_ref = self.doc.links.get(link as usize);
        let dest = link_ref.map_or("", |l| &l.dest);
        let alt = image_alt(alt);
        let px = self.measure.images.get(link as usize).copied().flatten();
        let px = px.map(|px| link_ref.map_or(px, |l| l.size.cap(px)));
        let shown = match (self.params.images, px) {
            (Some(fit), Some(px)) => {
                let max = Size::new(self.avail(), fit.max_rows);
                let size = images::fit(px, fit.cell, max);
                let slot = self.out.images.len() as u32;
                self.out.images.push(ImageSlot {
                    link,
                    row: self.out.row_count(),
                    x: self.prefix_width,
                    size,
                });
                for _ in 0..size.height {
                    self.begin_row();
                    self.end_row(src, RowKind::Image { slot });
                }
                true
            }
            _ => false,
        };
        // Under the image, the caption names it: the alt text, or the path when there is none.
        let dest = match alt {
            "" => format!("({dest})"),
            _ if shown => String::new(),
            _ => format!(" ({dest})"),
        };
        let parts = [&self.g.image[..], alt, &dest];
        let mut w = wrap::wrap_unit(parts, unit, StyleKey::Image, src.start, self.avail());
        for piece in &mut w.pieces {
            piece.link = Some(link);
        }
        self.emit_lines(&w);
    }

    fn rule(&mut self, src: LineRange) {
        let g = self.g;
        let avail = self.avail();
        self.begin_row();
        self.fill_with(&g.rule, avail, StyleKey::Rule);
        self.end_row(src, RowKind::Decor);
    }

    fn html(&mut self, html: &str, src: LineRange) {
        for (i, line) in html.lines().enumerate() {
            let w = wrap::wrap_plain(line, StyleKey::Html, src.start + i as u32, self.avail());
            self.emit_lines(&w);
        }
    }

    fn footnotes(&mut self) {
        let doc = self.doc;
        self.rule(LineRange::NONE);
        let mut notes: Vec<_> = doc
            .footnotes
            .iter()
            .filter(|f| f.anchor.is_some())
            .collect();
        notes.sort_by_key(|f| f.number);
        let label_width = notes
            .iter()
            .map(|f| format!("[{}] ", f.number).len())
            .max()
            .unwrap_or(0);
        for note in notes {
            if let Some(slot) = note
                .anchor
                .and_then(|a| self.out.anchor_rows.get_mut(a as usize))
            {
                *slot = self.out.rows.len() as u32;
            }
            let label = format!("{:<label_width$}", format!("[{}] ", note.number));
            self.push_prefix(&label, StyleKey::FootnoteLabel);
            if note.blocks.is_empty() {
                self.begin_row();
                self.end_row(note.src, RowKind::Text);
            } else {
                self.blocks(&note.blocks, true);
            }
            self.pop_prefix();
        }
    }
}
