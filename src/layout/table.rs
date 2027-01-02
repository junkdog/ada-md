//! Tables (ADR-11, architecture §4). Columns are measured once per Doc, by the first layout, from
//! the cells it flattens to wrap them ([`Cells`]), then distributed per width the way CSS
//! automatic table layout does it ([`distribute`]). A grid that
//! can't fit without breaking words becomes one card per row in `auto` mode; `t` forces either.
//! `s` sorts the body rows by a column ([`order`]); the layout lays them out in that order.

use std::borrow::Cow;
use std::cmp::Ordering;

use ada_parse::strs;
use unicode_width::UnicodeWidthStr;

use super::wrap::{self, Wrapped};
use super::{Builder, GridRows, RowKind, TableMode, TableRows};
use crate::doc::{Align, Doc, LineRange, Table, TableRow};
use crate::geom;
use crate::order;
use crate::theme::{Glyphs, StyleKey, TableBorder};

/// A table's border glyphs: every one a column wide (LAY-004: drawn at that width, unmeasured),
/// but `card`, two.
struct Border {
    top: [&'static str; 3],
    sep: [&'static str; 3],
    bottom: [&'static str; 3],
    horiz: &'static str,
    vert: &'static str,
    card: &'static str,
}

const ROUNDED: Border = Border {
    top: ["╭", "┬", "╮"],
    sep: ["├", "┼", "┤"],
    bottom: ["╰", "┴", "╯"],
    horiz: "─",
    vert: "│",
    card: "╭─",
};

const ASCII: Border = Border {
    top: ["+", "+", "+"],
    sep: ["+", "+", "+"],
    bottom: ["+", "+", "+"],
    horiz: "-",
    vert: "|",
    card: "+-",
};

/// Words wider than this may be hard-broken rather than turn a whole table into records, so one
/// long URL or hash can't hold a table hostage (ADR-11).
pub const MIN_CAP: u16 = 24;

/// A column's width-independent measurements, in cells, without padding.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ColMeasure {
    /// The widest unbreakable word.
    pub min: u16,
    /// The widest word between spaces, unbroken at `-` and `/` too.
    pub whole: u16,
    /// The widest cell laid out on one line.
    pub max: u16,
    /// The header cell laid out on one line: the key column of the record cards.
    pub header: u16,
    /// The lines the header takes at `header` cells and wider: more than one with a `<br>`.
    pub header_lines: u16,
    /// The widest body cell laid out on one line: what the column grows toward before its
    /// header's width counts (FEAT-019).
    pub body: u16,
}

/// Measure every column of `t`. Inline styles don't change widths; inline code counts its padding.
#[cfg(test)]
pub fn measure(t: &Table, doc: &Doc, glyphs: &Glyphs) -> Vec<ColMeasure> {
    let mut cells = Cells::default();
    cells.flatten(t, StyleKey::Text, (doc, None), glyphs);
    cells.measure(t.column_count())
}

/// A table's cells flattened once, for both its measure and its wraps (LAY-003): the header's
/// as row 0, then the body's in source order, each row's up to the column count.
#[derive(Debug, Default)]
pub(super) struct Cells {
    flat: wrap::Flat,
    /// Where each row's cells start in `flat`, and where the last row's end.
    rows: Vec<u32>,
}

impl Cells {
    /// Flatten `t`'s cells, the header's in [`StyleKey::TableHeader`] and the body's in `key`;
    /// `marks`, the document's, spare its runs a scan.
    fn flatten(
        &mut self,
        t: &Table,
        key: StyleKey,
        (doc, marks): (&Doc, Option<&wrap::Marks>),
        glyphs: &Glyphs,
    ) {
        self.flat.clear();
        self.rows.clear();
        let n = t.column_count();
        for (r, row) in std::iter::once(&t.header).chain(&t.rows).enumerate() {
            self.rows.push(self.flat.len() as u32);
            let key = if r == 0 { StyleKey::TableHeader } else { key };
            for cell in t.cells(row).iter().take(n) {
                (self.flat).push(doc.runs(cell), cell.unit, key, (doc, marks), glyphs);
            }
        }
        self.rows.push(self.flat.len() as u32);
        self.flat.seal();
    }

    /// Row `r`'s cells, as indices into `flat`.
    fn row(&self, r: usize) -> std::ops::Range<usize> {
        self.rows[r] as usize..self.rows[r + 1] as usize
    }

    /// The `n` columns' measurements.
    fn measure(&self, n: usize) -> Vec<ColMeasure> {
        let mut cols = vec![ColMeasure::default(); n];
        // the header apart, so the body's loop, every cell of the table, stays as lean as it was
        for (col, i) in cols.iter_mut().zip(self.row(0)) {
            let (min, whole, max) = self.flat.measure(i);
            (col.min, col.whole, col.header) = (min, whole, max);
            col.header_lines = self.flat.hard_lines(i);
        }
        for r in 1..self.rows.len() - 1 {
            for (col, i) in cols.iter_mut().zip(self.row(r)) {
                let (min, whole, max) = self.flat.measure(i);
                col.min = col.min.max(min);
                col.whole = col.whole.max(whole);
                col.body = col.body.max(max);
            }
        }
        for col in &mut cols {
            col.max = col.header.max(col.body).max(1);
            col.min = col.min.clamp(1, col.max);
            col.whole = col.whole.clamp(col.min, col.max);
        }
        cols
    }
}

/// Content widths for `cols` sharing `avail` cells, or `None` for records.
///
/// 1. Everything fits on one line: each column gets `max`.
/// 2. Every word fits whole: each column starts at `whole`, and the rest goes to the body first
///    ([`body_first`]), shared in proportion to what each column's body asks beyond that, as in
///    CSS automatic table layout.
/// 3. Every word fits, broken after `-` and `/` where it must: the same from `min` (FEAT-015).
/// 4. Every word up to [`MIN_CAP`] fits: the same from `min` capped, hard-breaking only the words
///    that are longer than what their column ends up with.
/// 5. Otherwise `auto` gives up on the grid, while a forced grid shrinks in proportion to the
///    capped `min`, down to two cells a column (one would split wide characters).
///
/// `lines` wraps the cells, for the steps that count lines rather than cells.
pub(super) fn distribute(
    cols: &[ColMeasure],
    avail: u16,
    mode: TableMode,
    lines: &mut dyn Lines,
) -> Option<Vec<u16>> {
    let avail = u32::from(avail);
    let total = |f: fn(&ColMeasure) -> u16| cols.iter().map(|c| u32::from(f(c))).sum::<u32>();
    let max: fn(&ColMeasure) -> u16 = |c| c.max;
    let capped: fn(&ColMeasure) -> u16 = |c| c.min.min(MIN_CAP);
    if total(max) <= avail {
        return Some(cols.iter().map(max).collect());
    }
    let froms: [fn(&ColMeasure) -> u16; 3] = [|c| c.whole, |c| c.min, capped];
    if let Some(from) = froms.into_iter().find(|&from| total(from) <= avail) {
        return Some(body_first(cols, avail, from, lines));
    }
    let forced: fn(&ColMeasure) -> u16 = |c| c.max.min(2);
    (mode == TableMode::Grid && total(forced) <= avail).then(|| grow(cols, avail, forced, capped))
}

/// How many lines a table's cells take at a width, wrapped as the grid wraps them.
pub(super) trait Lines {
    /// Column `col`'s header at `width`.
    fn header(&mut self, col: usize, width: u16) -> usize;
    /// Whether any of column `col`'s body cells takes more lines at `to` than at `from`.
    fn body_grows(&mut self, col: usize, from: u16, to: u16) -> bool;
}

/// From `from`, grow each column toward its body's one-line width before its header's (FEAT-019):
/// a header line is paid once, a body line in every row, so the header's widest word sets the
/// floor and the rest of its width only takes what the body leaves, or what costs the body no
/// line ([`fewer_header_lines`]). When every body cell fits on one line, the headers get as little
/// more as lays them in the fewest lines; room that saves no header line stays unused, as when
/// the whole table fits.
fn body_first(
    cols: &[ColMeasure],
    avail: u32,
    from: fn(&ColMeasure) -> u16,
    lines: &mut dyn Lines,
) -> Vec<u16> {
    let body = |c: &ColMeasure| from(c).max(c.body);
    let widths: Vec<u16> = cols.iter().map(body).collect();
    if sum(&widths) > avail {
        let widths = grow(cols, avail, from, body);
        return fewer_header_lines(cols, widths, avail, from, lines);
    }
    let at = header_lines(lines, &widths);
    // one line a header is every column at `max`, which step 1 found too wide
    for h in 2..at.iter().copied().max().unwrap_or(1) {
        if floor(cols, &widths, h) > avail {
            continue;
        }
        match header_fit(cols, &widths, &at, h, lines) {
            Some(fit) if sum(&fit) <= avail => return fit,
            _ => {}
        }
    }
    widths
}

/// `widths` with the header row a line or more shorter, when the columns that make room for it
/// lay out no body cell in more lines: from one line fewer on, until one costs a body line or the
/// row can't be that short (a header with a line break in it).
fn fewer_header_lines(
    cols: &[ColMeasure],
    widths: Vec<u16>,
    avail: u32,
    from: fn(&ColMeasure) -> u16,
    lines: &mut dyn Lines,
) -> Vec<u16> {
    let mut best = None;
    let floors: Vec<u16> = cols.iter().map(from).collect();
    let at = header_lines(lines, &widths);
    for h in (1..at.iter().copied().max().unwrap_or(1)).rev() {
        // a shorter row needs wider headers still
        if floor(cols, &floors, h) > avail {
            break;
        }
        let Some(mut fit) = header_fit(cols, &widths, &at, h, lines) else {
            break;
        };
        // the columns whose headers fit in `h` lines already make the room, shared body first
        let gives: Vec<usize> = (0..cols.len()).filter(|&i| fit[i] == widths[i]).collect();
        let takes = sum(&fit) - gives.iter().map(|&i| u32::from(fit[i])).sum::<u32>();
        let givers: Vec<ColMeasure> = gives.iter().map(|&i| cols[i]).collect();
        let floor: u32 = givers.iter().map(|c| u32::from(from(c))).sum();
        let Some(left) = avail.checked_sub(takes).filter(|&left| left >= floor) else {
            break;
        };
        let body = |c: &ColMeasure| from(c).max(c.body);
        for (&i, w) in gives.iter().zip(grow(&givers, left, from, body)) {
            fit[i] = w;
        }
        let costs =
            (gives.iter()).any(|&i| fit[i] < widths[i] && lines.body_grows(i, widths[i], fit[i]));
        // the headers that grew fit `h` lines by `header_fit`; those that shrank are checked here
        if costs || (gives.iter()).any(|&i| fit[i] < widths[i] && lines.header(i, fit[i]) > h) {
            break;
        }
        best = Some(fit);
    }
    best.unwrap_or(widths)
}

/// Each column of `widths` as narrow as lays its header in `h` lines, and no narrower than it is,
/// or none when a header has more lines than `h` at any width (its `<br>`s).
fn header_fit(
    cols: &[ColMeasure],
    widths: &[u16],
    at: &[usize],
    h: usize,
    lines: &mut dyn Lines,
) -> Option<Vec<u16>> {
    if cols.iter().any(|c| usize::from(c.header_lines) > h) {
        return None;
    }
    let fit = (widths.iter().zip(cols).zip(at).enumerate())
        .map(|(i, ((&w, c), &n))| match n <= h {
            true => w,
            // its one-line width lays it in its hard lines, `h` or fewer
            false => {
                let lo = w.saturating_add(1).max(header_floor(c, h));
                narrowest(lo, c.header.max(lo), |w| lines.header(i, w) <= h)
            }
        })
        .collect();
    Some(fit)
}

/// What the columns take at least, each at `widths` and wide enough for its header to fit `h`
/// lines, by [`header_floor`]: no wrap needed to rule an `h` out.
fn floor(cols: &[ColMeasure], widths: &[u16], h: usize) -> u32 {
    (cols.iter().zip(widths))
        .map(|(c, &w)| u32::from(w.max(header_floor(c, h))))
        .sum()
}

/// No narrower width lays `c`'s header in `h` lines: they hold `h` times their width, and the
/// `h − 1` spaces they break at.
fn header_floor(c: &ColMeasure, h: usize) -> u16 {
    let h = u32::try_from(h).unwrap_or(u32::MAX).max(1);
    let floor = (u32::from(c.header) + 1).saturating_sub(h).div_ceil(h);
    u16::try_from(floor).unwrap_or(u16::MAX)
}

/// The lines each header takes at `widths`.
fn header_lines(lines: &mut dyn Lines, widths: &[u16]) -> Vec<usize> {
    (widths.iter().enumerate())
        .map(|(i, &w)| lines.header(i, w))
        .collect()
}

fn sum(widths: &[u16]) -> u32 {
    widths.iter().map(|&w| u32::from(w)).sum()
}

/// The narrowest width in `lo..=hi` that `fits`, taking `hi` to fit.
fn narrowest(mut lo: u16, mut hi: u16, mut fits: impl FnMut(u16) -> bool) -> u16 {
    while lo < hi {
        let mid = lo + (hi - lo) / 2;
        match fits(mid) {
            true => hi = mid,
            false => lo = mid + 1,
        }
    }
    hi
}

/// Start every column at `from` and share what is left of `avail` in proportion to `to − from`.
fn grow(
    cols: &[ColMeasure],
    avail: u32,
    from: impl Fn(&ColMeasure) -> u16,
    to: impl Fn(&ColMeasure) -> u16,
) -> Vec<u16> {
    let base: u32 = cols.iter().map(|c| u32::from(from(c))).sum();
    let weights: Vec<u32> = cols
        .iter()
        .map(|c| u32::from(to(c).saturating_sub(from(c))))
        .collect();
    let extra = share(avail.saturating_sub(base), &weights);
    cols.iter().zip(extra).map(|(c, e)| from(c) + e).collect()
}

/// Split `total` in proportion to `weights` by largest remainder: the parts sum to `total`, and
/// none exceeds its weight while `total` is below the sum of the weights.
fn share(total: u32, weights: &[u32]) -> Vec<u16> {
    let sum: u64 = weights.iter().map(|&w| u64::from(w)).sum();
    if sum == 0 {
        return vec![0; weights.len()];
    }
    let total = u64::from(total);
    let mut parts: Vec<u64> = weights
        .iter()
        .map(|&w| total * u64::from(w) / sum)
        .collect();
    let mut left = total - parts.iter().sum::<u64>();
    let mut order: Vec<usize> = (0..weights.len()).collect();
    // the largest first
    order::by_key(&mut order, |&i| !(total * u64::from(weights[i]) % sum));
    for &i in order.iter().cycle() {
        if left == 0 {
            break;
        }
        parts[i] += 1;
        left -= 1;
    }
    parts
        .into_iter()
        .map(|p| p.min(u64::from(u16::MAX)) as u16)
        .collect()
}

/// How a table's body rows are sorted.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Sort {
    /// The column, from 0.
    pub col: u16,
    /// By the second value of its `a → b` cells rather than the first.
    pub second: bool,
    pub desc: bool,
}

/// The body rows of `t` sorted by `sort.col`, as indices into `t.rows`: by each cell's [`Key`],
/// with blank cells last either way, and rows that compare equal in source order. The totals a
/// table ends in ([`totals`]) stay there.
pub fn order(doc: &Doc, t: &Table, sort: Sort) -> Vec<u32> {
    let rows = t.rows.len() - totals(doc, t);
    let cells: Vec<String> = (t.rows[..rows].iter())
        .map(|r| cell_text(doc, t, r, usize::from(sort.col)))
        .collect();
    let read: Vec<&str> = (cells.iter())
        .map(|c| match second(c) {
            Some(second) if sort.second => second,
            _ => c,
        })
        .collect();
    let keys = keys(&read);
    let mut order: Vec<u32> = (0..rows as u32).collect();
    order.sort_by(|&a, &b| keys[a as usize].compare(&keys[b as usize], sort.desc));
    order.extend(rows as u32..t.rows.len() as u32);
    order
}

fn cell_text(doc: &Doc, t: &Table, row: &TableRow, col: usize) -> String {
    (t.cells(row).get(col))
        .map(|c| doc.plain_text(c).trim().to_owned())
        .unwrap_or_default()
}

/// How many rows at the end of `t` sum up the ones above: their first cell that isn't empty is
/// `Total`, `Average` or the like.
fn totals(doc: &Doc, t: &Table) -> usize {
    let sums_up = |row: &&TableRow| {
        (0..t.cells(row).len())
            .map(|col| cell_text(doc, t, row, col))
            .find(|c| !c.is_empty())
            .is_some_and(|c| total(&c))
    };
    let n = t.rows.iter().rev().take_while(sums_up).count();
    if n < t.rows.len() { n } else { 0 }
}

/// Whether a row named `s` sums up others: `Total`, `Grand total:`, `Average`, and `Total cost`
/// too, as a last row named so is a sum far more often than not.
fn total(s: &str) -> bool {
    const NAMES: &str = "totals,grand total,subtotal,sum,overall,all,average,avg,mean,median";
    let s = s.trim_start_matches(|c: char| !c.is_alphanumeric());
    past(s, "total").is_some_and(|rest| !rest.starts_with(in_word))
        || (NAMES.split(',')).any(|name| past(s, name).is_some_and(ends_name))
}

/// How many of a column's rows say whether it is of `a → b` cells.
const SECOND_ROWS: usize = 64;

/// Whether column `col` of `t` can be sorted by its cells' second value: most of its cells that
/// aren't blank are `a → b`, with a value on either side. The first [`SECOND_ROWS`] rows say so
/// for the rest, as this is asked each time the column list is drawn.
pub fn has_second(doc: &Doc, t: &Table, col: usize) -> bool {
    let cells: Vec<String> = (t.rows.iter().take(SECOND_ROWS))
        .map(|r| cell_text(doc, t, r, col))
        .filter(|c| !blank(c))
        .collect();
    let pairs: Vec<(&str, &str)> = (cells.iter())
        .filter_map(|c| Some((c.as_str(), second(c)?)))
        .collect();
    if pairs.len() * 2 <= cells.len() {
        return false;
    }
    let (first, second): (Vec<&str>, Vec<&str>) = pairs.into_iter().unzip();
    let value = |k: &Key<'_>| matches!(k, Key::Value(..));
    let both = (keys(&first).iter().zip(&keys(&second)))
        .filter(|(a, b)| value(a) && value(b))
        .count();
    both * 2 > cells.len()
}

/// What follows the first arrow of `a → b`.
fn second(s: &str) -> Option<&str> {
    let (a, b) = s.split_once('→').or_else(|| s.split_once("->"))?;
    let (a, b) = (a.trim(), b.trim());
    (!a.is_empty() && !b.is_empty()).then_some(b)
}

/// The [`Key`] of each of a column's cells, read in the column's [`Style`]. A column with more
/// different texts than values is all text: `3D printer` and `64-bit` are names there, not
/// amounts. A text that repeats (`none`, `skipped`) says no more than once that it is one.
fn keys<'a>(cells: &[&'a str]) -> Vec<Key<'a>> {
    let style = Style::of(cells);
    let mut keys: Vec<Key<'a>> = cells.iter().map(|c| Key::of(c, style)).collect();
    let values = (keys.iter())
        .filter(|k| matches!(k, Key::Value(..)))
        .count();
    let mut texts: Vec<&str> = (keys.iter())
        .filter_map(|k| match k {
            Key::Text(s) => Some(*s),
            _ => None,
        })
        .collect();
    texts.sort_unstable();
    texts.dedup();
    if texts.len() > values {
        for (key, cell) in keys.iter_mut().zip(cells) {
            if matches!(key, Key::Value(..)) {
                *key = Key::Text(cell);
            }
        }
    }
    keys
}

/// What a cell sorts by. Cells sort in groups, in the order of the variants, and of [`Dim`]
/// within values; the direction only applies within a group, so text in a column of numbers
/// stays after them either way, as blanks do.
#[derive(Debug, PartialEq)]
enum Key<'a> {
    /// A value, then the text after it naturally (`12 cores`, `20 MB of text`).
    Value(Dim, f64, &'a str),
    /// Anything else, compared naturally: runs of digits by value, the rest ignoring case,
    /// so `v1.9` < `v1.10`.
    Text(&'a str),
    /// Empty, or a placeholder such as `-`, `?` or `n/a`.
    Blank,
}

/// What a [`Key::Value`] measures.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Dim {
    /// A word of the column's [`Scale`], by its rank.
    Rank,
    /// A number, perhaps with a currency or percent sign, or `k`/`M`.
    Plain,
    /// A size, in bytes.
    Size,
    /// A duration, in seconds.
    Time,
    /// A time of day, in seconds from midnight.
    Clock,
    /// A date, perhaps with a time of day, in seconds.
    Date,
}

impl<'a> Key<'a> {
    fn of(s: &'a str, style: Style) -> Self {
        if blank(s) {
            return Key::Blank;
        }
        // before a scale: `May, 2023` is one, not just a month
        if let Some((t, rest)) = date(s, style) {
            return Key::Value(Dim::Date, t, rest);
        }
        if let Some((rank, rest)) = style.scale.and_then(|scale| scale.rank(s)) {
            return Key::Value(Dim::Rank, rank, rest);
        }
        if let Some((t, rest)) = clock(s).filter(|(_, rest)| !goes_on(rest)) {
            return Key::Value(Dim::Clock, t, rest.trim());
        }
        match quantity(s, style) {
            Some((dim, n, rest)) => Key::Value(dim, n, rest),
            None => Key::Text(s),
        }
    }

    fn group(&self) -> (u8, Option<Dim>) {
        match self {
            Key::Value(dim, ..) => (0, Some(*dim)),
            Key::Text(_) => (1, None),
            Key::Blank => (2, None),
        }
    }

    fn compare(&self, other: &Self, desc: bool) -> Ordering {
        let within = match (self, other) {
            (Key::Value(da, x, ra), Key::Value(db, y, rb)) if da == db => {
                x.total_cmp(y).then_with(|| natural(ra, rb))
            }
            (Key::Text(a), Key::Text(b)) => natural(a, b),
            _ => return self.group().cmp(&other.group()),
        };
        if desc { within.reverse() } else { within }
    }
}

/// How a column writes its numbers and dates, and the words it ranks by, going by all of its
/// cells.
#[derive(Clone, Copy, Debug, Default)]
struct Style {
    /// `1.234,5` rather than `1,234.5`.
    decimal_comma: bool,
    /// `14/10/2026` rather than `10/14/2026`.
    day_first: bool,
    /// `2026-10` and `2026` are dates, as some cell is a whole one.
    dates: bool,
    /// `1990s` is a decade, not seconds.
    decades: bool,
    scale: Option<Scale>,
}

impl Style {
    fn of(cells: &[&str]) -> Self {
        let mut style = Style::marks(cells);
        style.dates = (cells.iter()).any(|c| ymd(weekday(c), style).is_some_and(|d| d.0 != 0));
        style.decades = decades(cells, style);
        style.scale = Scale::of(cells, style);
        style
    }

    /// A decimal comma when some cell has one (`3,5`, `1.234,5`, `1.234.567`) and none has a
    /// decimal point; day first when some date can't be month first (`14/10/2026`) and none
    /// can't be day first.
    fn marks(cells: &[&str]) -> Self {
        let (mut comma, mut point, mut day, mut month) = (false, false, false, false);
        for c in cells {
            if let Some(([a, b, _], sep, _)) = triple(c)
                && sep != '.'
                && a.len() <= 2
            {
                let (a, b) = (a.parse().unwrap_or(0u32), b.parse().unwrap_or(0u32));
                day |= a > 12;
                month |= b > 12;
                continue;
            }
            let Some(i) = c.find(|ch: char| ch.is_ascii_digit()) else {
                continue;
            };
            let run = &c[i..];
            let end = run
                .find(|ch: char| !(ch.is_ascii_digit() || ch == '.' || ch == ','))
                .unwrap_or(run.len());
            let run = run[..end].trim_end_matches(['.', ',']);
            let after = |at: usize| run.len() - at - 1;
            match (run.rfind('.'), run.rfind(',')) {
                (Some(p), Some(q)) if q > p => comma = true,
                (Some(_), Some(_)) => point = true,
                (None, Some(q)) if run.matches(',').count() == 1 && after(q) != 3 => comma = true,
                (Some(p), None) if run.matches('.').count() == 1 => point |= after(p) != 3,
                (Some(_), None) => comma |= run.split('.').skip(1).all(|g| g.len() == 3),
                _ => {}
            }
        }
        Style {
            decimal_comma: comma && !point,
            day_first: day && !month,
            ..Style::default()
        }
    }
}

/// Words that have an order of their own, in a column of them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Scale {
    /// Those of an entry of [`SCALES`].
    Words(u8),
    Months,
    Weekdays,
}

/// Scales of words, lowest first, the words of a rank apart by commas. Sizes in capitals are
/// taken in capitals only.
const SCALE_LIST: [&str; 10] = [
    "none<info,informational<very low,lowest,minimal<low<medium,med,moderate,mid,normal<high\
     <very high,highest<critical,urgent",
    "XXS<XS<S<M<L<XL<XXL<XXXL",
    "tiny<small<medium<large<huge,extra large",
    "trivial<easy<medium,moderate<hard,difficult<very hard",
    "info,informational<trivial<minor<moderate<major<critical<blocker",
    "trace,verbose<debug<info,information,informational<notice<warn,warning<error,err,severe\
     <critical,crit,fatal<alert<emergency,emerg,panic",
    "hourly<daily<weekly<monthly<quarterly<yearly,annually,annual",
    "never<rarely,rare<sometimes,occasionally<often,frequently<always",
    "poor,bad<fair,ok,okay,average<good<very good,great<excellent",
    "beginner<intermediate<advanced<expert",
];
strs!(static SCALES = SCALE_LIST);

impl Scale {
    /// The scale that at least three in four of the cells that aren't blank are on, at two ranks
    /// or more. Dates aren't on one: `May, 2023`, `Tue, Oct 14`.
    fn of(cells: &[&str], style: Style) -> Option<Scale> {
        let cells: Vec<&str> = (cells.iter().copied()).filter(|c| !blank(c)).collect();
        let word = |c: &&&str| {
            let first = c.chars().find(|c| c.is_alphanumeric());
            first.is_some_and(char::is_alphabetic) && date(c, style).is_none()
        };
        let words: Vec<&str> = cells.iter().filter(word).copied().collect();
        // how many may be off the scale: most columns are off them all, and say so early
        let spare = cells.len() / 4;
        let others = cells.len() - words.len();
        if others > spare {
            return None;
        }
        (0..SCALE_LIST.len() as u8)
            .map(Scale::Words)
            .chain([Scale::Months, Scale::Weekdays])
            .filter_map(|scale| {
                let (mut off, mut first, mut differ) = (others, None, false);
                for c in &words {
                    match scale.rank(c) {
                        Some((rank, _)) => differ |= *first.get_or_insert(rank) != rank,
                        None => off += 1,
                    }
                    if off > spare {
                        return None;
                    }
                }
                differ.then_some((cells.len() - off, scale))
            })
            .max_by_key(|&(n, _)| n)
            .map(|(_, scale)| scale)
    }

    /// The rank of the word `s` starts with, perhaps after a symbol (`🔴 High`), and what follows
    /// it, which can't be another word (`High volume`). A range is halfway (`S–M`, `low to
    /// medium`), but of months and days, which go by the first.
    fn rank(self, s: &str) -> Option<(f64, &str)> {
        // `ℹ` is a letter to Unicode
        let s = s.trim_start_matches(|c: char| !c.is_alphanumeric() || c == 'ℹ');
        let (rank, rest) = self.word(s)?;
        let to = rest.trim_start();
        let range = ["–", "—", "-", "/", "to "]
            .iter()
            .find_map(|sep| self.word(to.strip_prefix(sep)?.trim_start()))
            .filter(|(_, rest)| ends_name(rest));
        match (range, self) {
            (Some((high, rest)), Scale::Words(_)) => Some(((rank + high) / 2.0, rest.trim())),
            (Some(_), _) => Some((rank, to)),
            (None, _) => ends_name(rest).then_some((rank, to)),
        }
    }

    /// The rank of the word `s` starts with, and what follows it.
    fn word(self, s: &str) -> Option<(f64, &str)> {
        match self {
            Scale::Words(i) => (SCALES[usize::from(i)].split('<').enumerate())
                .flat_map(|(rank, words)| words.split(',').map(move |w| (rank, w)))
                .find_map(|(rank, word)| {
                    let rest = past(s, word)?;
                    let exact =
                        !word.starts_with(|c: char| c.is_ascii_uppercase()) || s.starts_with(word);
                    // `warning` isn't `warn`, but may be a word further on
                    (exact && !rest.starts_with(in_word)).then_some((rank as f64, rest))
                }),
            Scale::Months => month(s).map(|(m, rest)| (f64::from(m), rest)),
            Scale::Weekdays => name(s, &WEEKDAYS).map(|(d, rest)| (d as f64, rest)),
        }
        .filter(|(_, rest)| !rest.starts_with(in_word))
    }
}

/// `s` past `word`, in any case, when it starts with it.
fn past<'a>(s: &'a str, word: &str) -> Option<&'a str> {
    let (lead, rest) = s.split_at_checked(word.len())?;
    lead.eq_ignore_ascii_case(word).then_some(rest)
}

/// Whether a word that `c` follows goes on in it. Chinese and Japanese put no space before their
/// next word, so theirs don't: `6500K以上` is a `K`.
fn in_word(c: char) -> bool {
    c == '_' || c.is_alphanumeric() && c < '\u{2e80}'
}

/// Whether a name ends where `rest` follows it: at a mark (`High (x)`, `S, two days`), not at
/// another word (`High volume`) or a part of its own (`High-volume`).
fn ends_name(rest: &str) -> bool {
    let next = rest.strip_prefix('-').unwrap_or(rest.trim_start());
    !next.starts_with(in_word)
}

/// Whether the number, date or time that `rest` follows goes on in it, as a version or an
/// address does: a letter or digit, or a `.`, `,` or `:` and then one.
fn goes_on(rest: &str) -> bool {
    more_digits(rest) || rest.starts_with(in_word)
}

/// As [`goes_on`], for a number, which a unit may follow at once: `5ms`, `2, 15`, `1. Foo`, but
/// not `1.2.3` or `0.1.x`.
fn more_digits(rest: &str) -> bool {
    let next = rest.strip_prefix(['.', ',', ':']);
    rest.starts_with(|c: char| c.is_ascii_digit()) || next.is_some_and(|s| s.starts_with(in_word))
}

/// Whether the cells that read as seconds are decades (`1990s`): all of them could be.
fn decades(cells: &[&str], style: Style) -> bool {
    let mut any = false;
    for c in cells.iter().filter(|c| !blank(c)) {
        if leading_number(c, style).is_some_and(|(n, rest)| decade(n, rest).is_some()) {
            any = true;
        } else if matches!(signed(c, style), Some((Dim::Time, ..))) {
            return false;
        }
    }
    any
}

/// What follows the `s` of a decade.
fn decade(n: f64, rest: &str) -> Option<&str> {
    let rest = rest.strip_prefix('s')?;
    ((1000.0..2100.0).contains(&n) && n % 10.0 == 0.0 && !rest.starts_with(in_word)).then_some(rest)
}

/// Empty, dashes, or a placeholder such as `?`, `n/a` or `TBD`.
fn blank(s: &str) -> bool {
    s.chars()
        .all(|c| matches!(c, '-' | '–' | '—' | '?' | '…' | ' '))
        || ["n/a", "na", "tbd", "tba"]
            .iter()
            .any(|p| s.eq_ignore_ascii_case(p))
}

/// The value of a cell that starts with a number: perhaps signed, approximate (`~5`, `<1`,
/// `>= 0.9`, `up to 5`), in money (`$3`, `US$3`, `(1,234)` as a negative, `85 €`), a percentage,
/// `1.2k` or hex; or a size (`1.5 GiB`); or a duration, perhaps of several parts (`1m 30s`). Then
/// the text after it (`20 MB of text`). The first number of a range or a change has the unit it
/// ends in (`120 → 71 ms`). A number with no unit known is a plain one, with all that follows it.
fn quantity(s: &str, style: Style) -> Option<(Dim, f64, &str)> {
    if let Some(inner) = s.strip_prefix('(').and_then(|s| s.strip_suffix(')')) {
        return match signed(inner, style)? {
            (Dim::Plain, n, "") => Some((Dim::Plain, -n, "")),
            _ => None,
        };
    }
    signed(s, style)
}

fn signed(s: &str, style: Style) -> Option<(Dim, f64, &str)> {
    let s = (["up to ", "about "].iter())
        .find_map(|p| past(s, p))
        .unwrap_or(s);
    let s = s
        .trim_start_matches(['~', '≈', '<', '>', '≤', '≥', '='])
        .trim_start();
    if let Some((n, rest)) = hex(s) {
        return Some((Dim::Plain, n, rest.trim_start()));
    }
    let (neg, s) = sign(s);
    let s = currency(s);
    let (neg, s) = match neg {
        false => sign(s),
        true => (true, s),
    };
    let (n, rest) = leading_number(s, style)?;
    // more of a number than it reads as: a version, an address
    if more_digits(rest) {
        return None;
    }
    let (dim, n, rest) = if let Some(rest) = decade(n, rest).filter(|_| style.decades) {
        (Dim::Plain, n, rest)
    } else if let Some((dim, scale, rest)) = unit(rest, style) {
        match dim {
            Dim::Time => {
                let (more, rest) = more_time(rest, style);
                (dim, n * scale + more, rest)
            }
            _ => (dim, n * scale, rest),
        }
    } else if let Some((dim, scale)) = range_unit(rest, style) {
        (dim, n * scale, rest)
    } else {
        (Dim::Plain, n, rest)
    };
    Some((dim, if neg { -n } else { n }, rest.trim_start()))
}

/// The unit that `s`, what follows a number, starts with, up to the end of the word: what it
/// measures, what one of it is, and what follows it. A `+` may come first (`5+ years`).
fn unit(s: &str, style: Style) -> Option<(Dim, f64, &str)> {
    let s = s.strip_prefix('+').unwrap_or(s).trim_start();
    for (sign, scale) in [('%', 1.0), ('‰', 0.1)] {
        if let Some(rest) = s.strip_prefix(sign) {
            return Some((Dim::Plain, scale, rest));
        }
    }
    let (word, rest) = split_word(s);
    let (dim, scale) = match word {
        "k" | "K" => (Dim::Plain, 1e3),
        "M" => (Dim::Plain, 1e6),
        "bn" => (Dim::Plain, 1e9),
        _ => match bytes(word) {
            Some(b) => (Dim::Size, b),
            None => (Dim::Time, seconds(word)?),
        },
    };
    // `5 m2` isn't minutes, `1h30m` is hours
    let ends = !rest.starts_with(char::is_numeric)
        || dim == Dim::Time && more_time(rest, style).1.len() < rest.len();
    ends.then_some((dim, scale, rest))
}

/// The unit a range or a change ends in, for the number `rest` follows, which has none of its
/// own: `120 → 71 ms`, `5–10 MB`, `2 to 3 days`.
fn range_unit(mut rest: &str, style: Style) -> Option<(Dim, f64)> {
    const MARKS: [&str; 10] = ["–", "—", "→", "->", "-", "/", "±", "..", "to ", "or "];
    loop {
        let next = rest.trim_start();
        let next = MARKS.iter().find_map(|m| next.strip_prefix(m))?;
        let next = next.trim_start_matches([' ', '~', '≈', '<', '>', '≤', '≥', '+', '-', '−']);
        (_, rest) = leading_number(currency(next), style)?;
        if let Some((dim, scale, _)) = unit(rest, style) {
            return Some((dim, scale));
        }
    }
}

/// `0x1F`, `0xFFFF_0000`: up to 64 bits.
fn hex(s: &str) -> Option<(f64, &str)> {
    let s = past(s, "0x")?;
    let end = s
        .find(|c: char| !(c.is_ascii_hexdigit() || c == '_'))
        .unwrap_or(s.len());
    let (digits, rest) = s.split_at(end);
    let n = u64::from_str_radix(&digits.replace('_', ""), 16).ok()?;
    Some((n as f64, rest))
}

fn sign(s: &str) -> (bool, &str) {
    match s.strip_prefix(['-', '−']) {
        Some(rest) => (true, rest.trim_start()),
        None => (false, s.strip_prefix('+').unwrap_or(s)),
    }
}

/// `s` past a currency sign it starts with, perhaps after up to three capitals (`US$`, `R$`).
fn currency(s: &str) -> &str {
    let caps = s.find(|c: char| !c.is_ascii_uppercase()).unwrap_or(s.len());
    let rest = &s[caps..];
    match rest.chars().next() {
        Some(c) if caps <= 3 && is_currency(c) => rest[c.len_utf8()..].trim_start(),
        _ => s,
    }
}

fn is_currency(c: char) -> bool {
    matches!(c, '$' | '¢' | '£' | '¤' | '¥' | '฿') || ('\u{20a0}'..='\u{20cf}').contains(&c)
}

/// The further parts of a duration `rest` starts with (`30s` after `1m `), in seconds, and what
/// follows them.
fn more_time(mut rest: &str, style: Style) -> (f64, &str) {
    let mut total = 0.0;
    while let Some((n, s)) = leading_number(rest.trim_start(), style) {
        let (word, tail) = split_word(s.trim_start());
        let Some(unit) = seconds(word) else {
            break;
        };
        total += n * unit;
        rest = tail;
    }
    (total, rest)
}

/// The letters `s` starts with, and what follows them.
fn split_word(s: &str) -> (&str, &str) {
    let end = s.find(|c: char| !(c.is_alphabetic() && in_word(c)));
    s.split_at(end.unwrap_or(s.len()))
}

/// Seconds in a time unit.
fn seconds(unit: &str) -> Option<f64> {
    Some(match unit {
        "ns" => 1e-9,
        "us" | "µs" | "μs" => 1e-6,
        "ms" => 1e-3,
        "s" | "sec" | "secs" | "second" | "seconds" => 1.0,
        "m" | "min" | "mins" | "minute" | "minutes" => 60.0,
        "h" | "hr" | "hrs" | "hour" | "hours" => 3600.0,
        "d" | "day" | "days" => 86400.0,
        "w" | "wk" | "wks" | "week" | "weeks" => 7.0 * 86400.0,
        "mo" | "month" | "months" => 30.436875 * 86400.0,
        "y" | "yr" | "yrs" | "year" | "years" => 365.2425 * 86400.0,
        _ => return None,
    })
}

/// Bytes in a size unit: `B`, `kB`, `MB` and on in thousands, `KiB`, `MiB` and on in 1024s.
/// Bits are taken for bytes (`Mb`), which only matters when a column mixes the two.
fn bytes(unit: &str) -> Option<f64> {
    if matches!(unit, "B" | "byte" | "bytes") {
        return Some(1.0);
    }
    let prefix = unit.strip_suffix(['B', 'b'])?;
    let (prefix, base) = match prefix.strip_suffix('i') {
        Some(p) => (p, 1024f64),
        None => (prefix, 1000f64),
    };
    let power = match prefix {
        "k" | "K" => 1,
        "m" | "M" => 2,
        "g" | "G" => 3,
        "t" | "T" => 4,
        "p" | "P" => 5,
        "e" | "E" => 6,
        _ => return None,
    };
    Some(base.powi(power))
}

/// The number `s` starts with, and what follows it: digits, perhaps in groups (`1,024`,
/// `1'024`, `1 024`, `1_024`, `1.024` with a decimal comma, `1,00,000`), a fraction after the
/// column's decimal mark, and an exponent.
fn leading_number(s: &str, style: Style) -> Option<(f64, &str)> {
    let (mark, group) = match style.decimal_comma {
        true => (',', '.'),
        false => ('.', ','),
    };
    let (int, mut rest) = split_digits(s);
    let mut digits = int.to_owned();
    while !int.is_empty()
        && let Some(sep) = rest.chars().next()
    {
        let (run, tail) = split_digits(&rest[sep.len_utf8()..]);
        let grouped = match sep {
            '_' => !run.is_empty(),
            ',' if sep == group => matches!(run.len(), 2 | 3),
            '\'' | '’' | ' ' | '\u{a0}' | '\u{2009}' | '\u{202f}' => run.len() == 3,
            _ => sep == group && run.len() == 3,
        };
        if !grouped {
            break;
        }
        digits.push_str(run);
        rest = tail;
    }
    if let Some((frac, tail)) = rest.strip_prefix(mark).map(split_digits)
        && !frac.is_empty()
    {
        digits.push('.');
        digits.push_str(frac);
        rest = tail;
    }
    if digits.is_empty() {
        return None;
    }
    if let Some(e) = rest.strip_prefix(['e', 'E']) {
        let (sign, e) = match e.strip_prefix(['+', '-']) {
            Some(tail) => (&e[..1], tail),
            None => ("", e),
        };
        let (exp, tail) = split_digits(e);
        if !exp.is_empty() {
            digits.push('e');
            digits.push_str(sign);
            digits.push_str(exp);
            rest = tail;
        }
    }
    let n: f64 = digits.parse().ok().filter(|n: &f64| n.is_finite())?;
    Some((n, rest))
}

/// A date, perhaps with a time of day and `Z`/`UTC`, as seconds, and any text after it:
/// `2026-10-14`, `2026/10/14`, `14.10.2026`, `10/14/2026` or `14/10/26` as `style` says,
/// `14 Oct 2026`, `14-Oct-2026`, `Oct 14, 2026`, `October 14th`, `Oct 2026`, each perhaps after a
/// weekday (`Tue, `); beside such dates `2026-10` and `2026` too. Without a year, the date sorts
/// before any that has one, and takes no text after it (`May 5 tasks`).
fn date(s: &str, style: Style) -> Option<(f64, &str)> {
    let s = weekday(s);
    let (y, m, d, rest) = ymd(s, style).or_else(|| match style.dates {
        true => year_month(s),
        false => None,
    })?;
    let time = rest.trim_start_matches([',', ' ']);
    let time = time.strip_prefix('T').unwrap_or(time);
    let zone = |rest: &str| matches!(rest.trim(), "" | "Z" | "UTC" | "GMT");
    let (secs, rest) = clock(time)
        .filter(|(_, rest)| zone(rest) || !rest.starts_with(char::is_alphanumeric))
        .unwrap_or((0.0, rest));
    let rest = if zone(rest) { "" } else { rest };
    (rest.is_empty() || y != 0 && !goes_on(rest))
        .then(|| (days(y, m, d) as f64 * 86400.0 + secs, rest.trim_start()))
}

type Ymd<'a> = (i64, u32, u32, &'a str);

/// The date `s` starts with, and what follows it; the year is 0 when it has none.
fn ymd(s: &str, style: Style) -> Option<Ymd<'_>> {
    numeric_date(s, style)
        .or_else(|| day_month(s))
        .or_else(|| month_day(s))
}

/// `2026-10`, or a cell that is all year (`2026`): the first day of it.
fn year_month(s: &str) -> Option<Ymd<'_>> {
    let (y, rest) = year(s).filter(|(y, _)| (1900..2100).contains(y))?;
    if rest.is_empty() {
        return Some((y, 1, 1, rest));
    }
    let (m, rest) = split_digits(rest.strip_prefix('-')?);
    (m.len() == 2).then_some((y, day_or_month(m, 12)?, 1, rest))
}

fn numeric_date(s: &str, style: Style) -> Option<Ymd<'_>> {
    let ([a, b, c], sep, rest) = triple(s)?;
    let (y, m, d) = match (a.len(), c.len()) {
        (4, _) => (a, b, c),
        (1 | 2, 2 | 4) if c.len() == 4 || sep == '/' => match sep == '.' || style.day_first {
            true => (c, b, a),
            false => (c, a, b),
        },
        _ => return None,
    };
    let (m, d) = (day_or_month(m, 12)?, day_or_month(d, 31)?);
    let y = match (y.len(), y.parse::<i64>().ok()?) {
        (2, y) if y < 70 => 2000 + y,
        (2, y) => 1900 + y,
        (_, y) => y,
    };
    Some((y, m, d, rest))
}

/// `a-b-c`, `a/b/c` or `a.b.c`: three runs of digits between the same separator, and what
/// follows them.
fn triple(s: &str) -> Option<([&str; 3], char, &str)> {
    let (a, rest) = split_digits(s);
    let sep = rest
        .chars()
        .next()
        .filter(|c| matches!(c, '-' | '/' | '.'))?;
    let (b, rest) = split_digits(&rest[1..]);
    let (c, rest) = split_digits(rest.strip_prefix(sep)?);
    [a, b, c]
        .iter()
        .all(|p| !p.is_empty())
        .then_some(([a, b, c], sep, rest))
}

fn day_or_month(s: &str, max: u32) -> Option<u32> {
    (s.len() <= 2)
        .then(|| s.parse().ok())
        .flatten()
        .filter(|n| (1..=max).contains(n))
}

/// `14 Oct 2026`, `14th October`, `14-Oct-2026`, `14. Oct`.
fn day_month(s: &str) -> Option<Ymd<'_>> {
    let (d, rest) = day(s)?;
    let (m, rest) = month(rest.trim_start_matches([' ', '-']))?;
    let rest = rest.trim_start_matches([' ', ',', '-']);
    Some(match year(rest) {
        Some((y, rest)) => (y, m, d, rest),
        None => (0, m, d, rest),
    })
}

/// `Oct 14, 2026`, `October 14th`, `Oct 2026`.
fn month_day(s: &str) -> Option<Ymd<'_>> {
    let (m, rest) = month(s)?;
    let rest = rest.trim_start_matches([' ', ',', '-']);
    if let Some((y, rest)) = year(rest) {
        return Some((y, m, 1, rest));
    }
    let (d, rest) = day(rest)?;
    let rest = rest.trim_start_matches([' ', ',']);
    Some(match year(rest) {
        Some((y, rest)) => (y, m, d, rest),
        None => (0, m, d, rest),
    })
}

/// A day of the month, perhaps as an ordinal (`14th`) or with a dot (`14.`).
fn day(s: &str) -> Option<(u32, &str)> {
    let (d, rest) = split_digits(s);
    let d = day_or_month(d, 31)?;
    let rest = match rest.get(..2) {
        Some(o)
            if ["st", "nd", "rd", "th"]
                .iter()
                .any(|x| o.eq_ignore_ascii_case(x)) =>
        {
            &rest[2..]
        }
        _ => rest,
    };
    Some((d, rest.strip_prefix('.').unwrap_or(rest)))
}

fn year(s: &str) -> Option<(i64, &str)> {
    let (y, rest) = split_digits(s);
    Some((y.parse().ok().filter(|_| y.len() == 4)?, rest))
}

const MONTHS: [&str; 12] = [
    "january",
    "february",
    "march",
    "april",
    "may",
    "june",
    "july",
    "august",
    "september",
    "october",
    "november",
    "december",
];

const WEEKDAYS: [&str; 7] = [
    "monday",
    "tuesday",
    "wednesday",
    "thursday",
    "friday",
    "saturday",
    "sunday",
];

/// A month from 1, by its English name or the first three or more letters of it (`Sept.`).
fn month(s: &str) -> Option<(u32, &str)> {
    let (i, rest) = name(s, &MONTHS)?;
    Some((i as u32 + 1, rest.strip_prefix('.').unwrap_or(rest)))
}

/// `s` past a weekday it starts with (`Tue, `, `Tuesday `), when something follows.
fn weekday(s: &str) -> &str {
    match name(s, &WEEKDAYS) {
        Some((_, rest)) => match rest.trim_start_matches(['.', ',']).trim_start() {
            "" => s,
            rest => rest,
        },
        None => s,
    }
}

/// Which of `names` the word `s` starts with is, or the first three or more letters of.
fn name<'a>(s: &'a str, names: &[&str]) -> Option<(usize, &'a str)> {
    let end = s
        .find(|c: char| !c.is_ascii_alphabetic())
        .unwrap_or(s.len());
    let (word, rest) = s.split_at(end);
    let i = names.iter().position(|n| {
        word.len() >= 3 && n.len() >= word.len() && n[..word.len()].eq_ignore_ascii_case(word)
    })?;
    Some((i, rest))
}

/// A time of day, in seconds from midnight, and what follows it: `9:30`, `21:05:10`,
/// `9:30 pm`, `9 a.m.`. Without minutes it needs the `am`/`pm`.
fn clock(s: &str) -> Option<(f64, &str)> {
    let (h, mut rest) = split_digits(s);
    let h: u32 = (1..=2).contains(&h.len()).then(|| h.parse().ok())??;
    let mut secs = 0;
    let mut parts = 0;
    for scale in [60, 1] {
        let Some((n, tail)) = rest.strip_prefix(':').map(split_digits) else {
            break;
        };
        let n: u32 = (n.len() == 2).then(|| n.parse().ok())??;
        if n >= 60 {
            return None;
        }
        secs += n * scale;
        parts += 1;
        rest = tail;
    }
    let h = match meridiem(rest.trim_start()) {
        Some((pm, tail)) if (1..=12).contains(&h) => {
            rest = tail;
            h % 12 + if pm { 12 } else { 0 }
        }
        Some(_) => return None,
        None if parts == 0 || h > 24 => return None,
        None => h,
    };
    Some((f64::from(h * 3600 + secs), rest))
}

/// Whether `s` starts with `pm` rather than `am` (or `p.m.`, any case), and what follows.
fn meridiem(s: &str) -> Option<(bool, &str)> {
    ["am", "a.m.", "pm", "p.m."].iter().find_map(|m| {
        let rest = s.get(m.len()..)?;
        (s[..m.len()].eq_ignore_ascii_case(m) && !rest.starts_with(char::is_alphabetic))
            .then(|| (m.starts_with('p'), rest))
    })
}

/// Days from 1970-01-01 to a date in the proleptic Gregorian calendar.
fn days(y: i64, m: u32, d: u32) -> i64 {
    let (m, d) = (i64::from(m), i64::from(d));
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

fn natural(a: &str, b: &str) -> Ordering {
    let (mut a, mut b) = (a, b);
    loop {
        match (a.chars().next(), b.chars().next()) {
            (None, None) => return Ordering::Equal,
            (None, Some(_)) => return Ordering::Less,
            (Some(_), None) => return Ordering::Greater,
            (Some(x), Some(y)) if x.is_ascii_digit() && y.is_ascii_digit() => {
                let (da, ra) = split_digits(a);
                let (db, rb) = split_digits(b);
                let (za, zb) = (da.trim_start_matches('0'), db.trim_start_matches('0'));
                let by_value = za.len().cmp(&zb.len()).then_with(|| za.cmp(zb));
                if by_value != Ordering::Equal {
                    return by_value;
                }
                (a, b) = (ra, rb);
            }
            (Some(x), Some(y)) => {
                let by_char = x.to_lowercase().cmp(y.to_lowercase());
                if by_char != Ordering::Equal {
                    return by_char;
                }
                (a, b) = (&a[x.len_utf8()..], &b[y.len_utf8()..]);
            }
        }
    }
}

fn split_digits(s: &str) -> (&str, &str) {
    s.split_at(s.find(|c: char| !c.is_ascii_digit()).unwrap_or(s.len()))
}

pub(super) fn layout(b: &mut Builder<'_>, t: &Table) {
    if t.column_count() == 0 {
        return;
    }
    let mut flat = std::mem::take(&mut b.flat);
    flat.flatten(t, b.text_key, (b.doc, Some(&b.measure.marks)), b.g);
    let n = t.column_count();
    let measured = b.measure.tables.get(t.id as usize);
    let mut cols: Cow<'_, [ColMeasure]> =
        match measured.map(|m| m.get_or_init(|| flat.measure(n).into())) {
            Some(m) if m.len() == n => Cow::Borrowed(m),
            _ => Cow::Owned(flat.measure(n)),
        };
    let sorted = b.measure.sorted(t.id);
    let glyph = sorted
        .map(|s| b.g.sort_mark[usize::from(s.sort.desc)].clone())
        .filter(|m| !m.is_empty());
    let mark = sorted.zip(glyph.as_deref()).map(|(s, glyph)| Mark {
        col: usize::from(s.sort.col),
        glyph,
        extra: (glyph.width() as u16).saturating_sub(1),
    });
    let border = match b.g.table_border {
        TableBorder::Rounded => Some(&ROUNDED),
        TableBorder::Ascii => Some(&ASCII),
        TableBorder::None => None,
    };
    // a mark wider than the padding it sits in widens its column by the rest; a bordered grid
    // draws it on the rule under the header instead, and cards make room as they wrap the key
    if let Some(m) = mark.filter(|m| m.extra > 0)
        && border.is_none()
        && let Some(col) = cols.to_mut().get_mut(m.col)
    {
        col.header = col.header.saturating_add(m.extra);
        col.max = col.max.max(col.header);
        col.min = col.min.saturating_add(m.extra).min(col.max);
        col.whole = col.whole.saturating_add(m.extra).clamp(col.min, col.max);
    }
    // each body row with its row in `flat`
    let rows: Vec<(usize, &TableRow)> = match sorted {
        Some(s) => s
            .order
            .iter()
            .filter_map(|&i| Some((i as usize + 1, t.rows.get(i as usize)?)))
            .collect(),
        None => t.rows.iter().enumerate().map(|(i, r)| (i + 1, r)).collect(),
    };
    let header = Header {
        row: &t.header,
        mark,
    };
    // Padding of one cell on each side of a column, plus the vertical borders; saturating, as
    // 32,768 columns pass u16::MAX (F-012).
    let n = geom::cells(cols.len());
    let chrome = n
        .saturating_mul(2)
        .saturating_add(border.map_or(0, |_| n.saturating_add(1)));
    let avail = b.table_avail().saturating_sub(chrome);
    let mode = match b.params.table_mode {
        // There is nothing to put on a card without body rows.
        _ if t.rows.is_empty() => TableMode::Grid,
        mode => mode,
    };
    // `grid` wraps the header short of the mark in its padding
    let padded = header.mark.filter(|_| border.is_none());
    let mut probe = Probe::new(&flat, &cols, padded);
    let widths = match mode {
        TableMode::Records => None,
        mode => distribute(&cols, avail, mode, &mut probe),
    };
    let start = b.out.row_count();
    match widths {
        Some(widths) => grid(b, &flat, t, &header, &rows, &widths, border),
        None => records(b, &flat, &header, &rows, &cols, border),
    }
    b.out.tables.push(TableRows {
        table: t.id,
        rows: start..b.out.row_count(),
    });
    b.flat = flat;
}

/// [`Lines`] from counting the lines a table's cells wrap to ([`wrap::Flat::lines`]).
struct Probe<'a> {
    flat: &'a Cells,
    cols: &'a [ColMeasure],
    /// The sort mark the header wraps short of.
    mark: Option<Mark<'a>>,
}

impl<'a> Probe<'a> {
    fn new(flat: &'a Cells, cols: &'a [ColMeasure], mark: Option<Mark<'a>>) -> Self {
        Probe { flat, cols, mark }
    }

    /// Cell `col` of row `r` at `width`, or none when the row is short of it: counted, not
    /// wrapped (LAY-005).
    fn lines(&self, r: usize, col: usize, width: u16) -> usize {
        (self.flat.row(r).nth(col)).map_or(0, |i| self.flat.flat.lines(i, width))
    }

    /// Column `col`'s header at `width`, short of the mark in its padding.
    fn header_at(&self, col: usize, width: u16) -> usize {
        let width = match self.mark {
            Some(m) if m.col == col => width.saturating_sub(m.extra).max(1),
            _ => width,
        };
        self.lines(0, col, width).max(1)
    }
}

impl Lines for Probe<'_> {
    fn header(&mut self, col: usize, width: u16) -> usize {
        // most probes are at a width the header fits: its lines are measured
        match self.cols.get(col) {
            Some(c) if width >= c.header => usize::from(c.header_lines.max(1)),
            _ => self.header_at(col, width),
        }
    }

    fn body_grows(&mut self, col: usize, from: u16, to: u16) -> bool {
        let flat = self.flat;
        // a cell no longer than `to` lays its hard lines whole there, as at `from`
        let fits =
            |r: usize| (flat.row(r).nth(col)).is_none_or(|i| flat.flat.bytes(i) <= usize::from(to));
        // narrower first: a cell on one line there is no taller than at `from`
        (1..flat.rows.len() - 1).any(|r| {
            !fits(r)
                && match self.lines(r, col, to) {
                    0 | 1 => false,
                    n => n > self.lines(r, col, from),
                }
        })
    }
}

/// The header row, and the sort mark of the column the table is sorted by.
struct Header<'a> {
    row: &'a TableRow,
    mark: Option<Mark<'a>>,
}

impl Header<'_> {
    /// The marked cell wraps short of its width by the mark's `extra`.
    fn cells(&self, b: &mut Builder<'_>, flat: &Cells, widths: &[u16]) -> Vec<Wrapped> {
        let mut widths = widths.to_vec();
        if let Some(m) = self.mark
            && let Some(w) = widths.get_mut(m.col)
        {
            *w = w.saturating_sub(m.extra).max(1);
        }
        cells(b, flat, 0, &widths)
    }
}

/// The sort mark sits on the rule under the header of a bordered grid, and otherwise in the
/// padding after the last line of its header, so a mark one cell wide leaves the column as wide
/// as it was; what's wider than that is `extra`.
#[derive(Clone, Copy)]
struct Mark<'a> {
    col: usize,
    glyph: &'a str,
    extra: u16,
}

impl Mark<'_> {
    /// `pad` cells of padding after the header's text, the mark in them: a space off the text
    /// when there's room for one, and `keep` cells clear after it.
    fn pad(self, b: &mut Builder<'_>, pad: u16, keep: u16) {
        let width = self.extra + 1;
        let gap = u16::from(pad.saturating_sub(keep) > width);
        b.spaces(gap, StyleKey::Text);
        b.text(self.glyph, StyleKey::TableHeader);
        b.spaces(pad.saturating_sub(gap + width), StyleKey::Text);
    }
}

/// Row `r` of `flat`'s cells wrapped, in buffers from [`Builder::cells`]; [`done`] hands them
/// back.
fn cells(b: &mut Builder<'_>, flat: &Cells, r: usize, widths: &[u16]) -> Vec<Wrapped> {
    let mut out = Vec::with_capacity(widths.len());
    let mut row = flat.row(r);
    for &w in widths {
        let mut into = b.cells.pop().unwrap_or_default();
        match row.next() {
            Some(i) => flat.flat.wrap(i, &mut into, w),
            None => into.reset(None),
        }
        out.push(into);
    }
    out
}

/// Keep `cells`' buffers for the next row's (LAY-01: a fresh one per cell was 15% of XL's layout).
fn done(b: &mut Builder<'_>, cells: Vec<Wrapped>) {
    b.cells.extend(cells);
}

fn grid(
    b: &mut Builder<'_>,
    flat: &Cells,
    t: &Table,
    header: &Header<'_>,
    rows: &[(usize, &TableRow)],
    widths: &[u16],
    border: Option<&Border>,
) {
    if let Some(bd) = border {
        border_row(b, widths, bd.top, bd.horiz, None);
    }
    let header_start = b.out.row_count();
    // a border draws the sort mark on the rule under the header, the header's padding otherwise
    let (padded, ruled) = match border {
        Some(_) => (None, header.mark),
        None => (header.mark, None),
    };
    let head = Header {
        row: header.row,
        mark: padded,
    }
    .cells(b, flat, widths);
    grid_row(b, header.row, &head, widths, &t.aligns, border, padded);
    done(b, head);
    if let Some(bd) = border
        && !rows.is_empty()
    {
        border_row(b, widths, bd.sep, bd.horiz, ruled);
    }
    let header = header_start..b.out.row_count();
    for (i, &(r, row)) in rows.iter().enumerate() {
        let cells = cells(b, flat, r, widths);
        b.striped = i % 2 == 1;
        grid_row(b, row, &cells, widths, &t.aligns, border, None);
        done(b, cells);
        b.striped = false;
    }
    if !rows.is_empty() {
        b.out.grids.push(GridRows {
            header,
            end: b.out.row_count(),
        });
    }
    if let Some(bd) = border {
        // a header alone has its sort mark on the bottom edge
        let mark = ruled.filter(|_| rows.is_empty());
        border_row(b, widths, bd.bottom, bd.horiz, mark);
    }
}

/// `mark` sits at the right end of its column's stretch of the rule, a `horiz` clear of the
/// junction when there's room for one; the rule goes without it when it's wider than the stretch.
fn border_row(
    b: &mut Builder<'_>,
    widths: &[u16],
    [left, mid, right]: [&str; 3],
    horiz: &str,
    mark: Option<Mark<'_>>,
) {
    b.begin_row();
    b.glyph(left, 1, StyleKey::TableBorder);
    for (i, &w) in widths.iter().enumerate() {
        if i > 0 {
            b.glyph(mid, 1, StyleKey::TableBorder);
        }
        let span = w + 2;
        match mark.filter(|m| m.col == i && m.extra < span) {
            Some(m) => {
                let width = m.extra + 1;
                let tail = u16::from(width < span);
                let lead = span - width - tail;
                b.repeat(horiz, 1, lead, StyleKey::TableBorder);
                b.text(m.glyph, StyleKey::TableHeader);
                b.repeat(horiz, 1, tail, StyleKey::TableBorder);
            }
            None => b.repeat(horiz, 1, span, StyleKey::TableBorder),
        }
    }
    b.glyph(right, 1, StyleKey::TableBorder);
    b.end_row(LineRange::NONE, RowKind::Decor);
}

fn grid_row(
    b: &mut Builder<'_>,
    row: &TableRow,
    cells: &[Wrapped],
    widths: &[u16],
    aligns: &[Align],
    border: Option<&Border>,
    mark: Option<Mark<'_>>,
) {
    let height = cells
        .iter()
        .map(|c| c.lines.len())
        .max()
        .unwrap_or(0)
        .max(1);
    for k in 0..height {
        b.begin_row();
        if let Some(bd) = border {
            b.glyph(bd.vert, 1, StyleKey::TableBorder);
        }
        let start = b.col;
        for (c, cell) in cells.iter().enumerate() {
            if c > 0
                && let Some(bd) = border
            {
                b.glyph(bd.vert, 1, StyleKey::TableBorder);
            }
            let line = cell.lines.get(k);
            let mark = mark.filter(|m| m.col == c);
            let extra = mark.map_or(0, |m| m.extra);
            let slack = widths[c]
                .saturating_sub(extra)
                .saturating_sub(line.map_or(0, |l| l.width));
            let (left, right) = match aligns.get(c) {
                Some(Align::Center) => (slack / 2, slack - slack / 2),
                Some(Align::Right) => (slack, 0),
                _ => (0, slack),
            };
            b.spaces(1 + left, StyleKey::Text);
            if let Some(line) = line {
                b.emit_line(cell, line);
            }
            let pad = 1 + right + extra;
            match mark {
                Some(m) if k == cell.lines.len().saturating_sub(1) => m.pad(b, pad, 0),
                // the next cell's text joins them when no border comes between
                _ if border.is_none() && c + 1 < cells.len() => b.spaces(pad, StyleKey::Text),
                _ => b.blanks(pad, StyleKey::Text),
            }
        }
        if b.striped {
            b.stripe = Some(start..b.col);
        }
        if let Some(bd) = border {
            b.glyph(bd.vert, 1, StyleKey::TableBorder);
        }
        b.end_row(row.src, RowKind::Text);
    }
}

/// One card per body row: `header  value` pairs with a hanging indent. The key column is as wide
/// as the widest header, capped at a third of the width.
fn records(
    b: &mut Builder<'_>,
    flat: &Cells,
    header: &Header<'_>,
    rows: &[(usize, &TableRow)],
    cols: &[ColMeasure],
    border: Option<&Border>,
) {
    let avail = b.avail();
    let bar = border.map_or("", |bd| bd.vert);
    let bar_width = if bar.is_empty() { 0 } else { 2 };
    let key_width = cols
        .iter()
        .map(|c| c.header)
        .max()
        .unwrap_or(0)
        .min(avail / 3)
        .max(1);
    let value_width = avail.saturating_sub(bar_width + key_width + 2).max(1);
    let keys = header.cells(b, flat, &vec![key_width; cols.len()]);
    let value_widths = vec![value_width; cols.len()];
    for (i, &(r, row)) in rows.iter().enumerate() {
        b.begin_row();
        match border {
            Some(bd) => {
                b.text(&format!("{} {} ", bd.card, i + 1), StyleKey::TableBorder);
                b.fill_with(bd.horiz, avail, StyleKey::TableBorder);
            }
            None => b.text(&format!("{}.", i + 1), StyleKey::TableBorder),
        }
        b.end_row(row.src, RowKind::Decor);
        let values = cells(b, flat, r, &value_widths);
        for (c, (key, value)) in keys.iter().zip(&values).enumerate() {
            let mark = header.mark.filter(|m| m.col == c);
            let height = key.lines.len().max(value.lines.len()).max(1);
            for k in 0..height {
                b.begin_row();
                if !bar.is_empty() {
                    b.glyph(bar, 1, StyleKey::TableBorder);
                    b.spaces(1, StyleKey::Text);
                }
                let used = match key.lines.get(k) {
                    Some(line) => {
                        b.emit_line(key, line);
                        line.width
                    }
                    None => 0,
                };
                let pad = key_width.saturating_sub(used) + 2;
                match mark {
                    // one space kept before the value
                    Some(m) if k == key.lines.len().saturating_sub(1) => m.pad(b, pad, 1),
                    _ => b.spaces(pad, StyleKey::Text),
                }
                if let Some(line) = value.lines.get(k) {
                    b.emit_line(value, line);
                }
                if i % 2 == 1 {
                    let start = b.prefix_width + bar_width.min(1);
                    b.stripe = Some(start..b.prefix_width.saturating_add(avail));
                }
                b.end_row(row.src, RowKind::Text);
            }
        }
        done(b, values);
    }
    done(b, keys);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::doc::{BlockKind, parse};

    fn col(min: u16, max: u16) -> ColMeasure {
        ColMeasure {
            min,
            whole: min,
            max,
            header: 0,
            header_lines: 1,
            body: max,
        }
    }

    /// Lines by cells alone: a header `header` cells wide takes `⌈header / width⌉` lines, and no
    /// body cell grows.
    struct Cut<'a>(&'a [ColMeasure]);

    impl Lines for Cut<'_> {
        fn header(&mut self, col: usize, width: u16) -> usize {
            usize::from(self.0[col].header.max(1).div_ceil(width.max(1)))
        }

        fn body_grows(&mut self, _: usize, _: u16, _: u16) -> bool {
            false
        }
    }

    fn cut(cols: &[ColMeasure], avail: u16, mode: TableMode) -> Option<Vec<u16>> {
        distribute(cols, avail, mode, &mut Cut(cols))
    }

    fn glyphs() -> Glyphs {
        Glyphs {
            code_pad: 1,
            ..Glyphs::default()
        }
    }

    fn table(doc: &Doc) -> &Table {
        let BlockKind::Table(t) = &doc.blocks[0].kind else {
            panic!("not a table")
        };
        t
    }

    fn measured(md: &str) -> Vec<ColMeasure> {
        let doc = parse(md);
        measure(table(&doc), &doc, &glyphs())
    }

    /// The first table of `md` distributed over `avail` cells, its cells wrapped as layout wraps
    /// them.
    fn widths(md: &str, avail: u16) -> Option<Vec<u16>> {
        let doc = parse(md);
        let t = table(&doc);
        let mut flat = Cells::default();
        flat.flatten(t, StyleKey::Text, (&doc, None), &glyphs());
        let cols = flat.measure(t.column_count());
        let mut probe = Probe::new(&flat, &cols, None);
        distribute(&cols, avail, TableMode::Auto, &mut probe)
    }

    /// LAY-004: the borders are drawn at these widths, unmeasured.
    #[test]
    fn border_glyphs_are_a_column_wide() {
        for bd in [&ROUNDED, &ASCII] {
            for g in bd.top.iter().chain(&bd.sep).chain(&bd.bottom) {
                assert_eq!(g.width(), 1, "{g}");
            }
            assert_eq!(
                (bd.horiz.width(), bd.vert.width(), bd.card.width()),
                (1, 1, 2)
            );
        }
    }

    #[test]
    fn measures_words_lines_and_headers() {
        let cols = measured(
            "| Name | Notes |\n|---|---|\n| `x` | see ../a-b/c.md now |\n| y | line<br>longer line |\n",
        );
        let tuples: Vec<_> = cols
            .iter()
            .map(|c| (c.min, c.whole, c.max, c.header, c.body))
            .collect();
        // `x` is 3 wide with its padding, and the path can break after every `/` and `-`.
        assert_eq!(tuples, [(4, 4, 4, 4, 3), (6, 11, 19, 5, 19)]);
        // a header's lines at its width, as `wrap` lays them out
        for (header, lines) in [
            ("a b", 1),
            ("a<br>b", 2),
            ("a<br>b<br>", 2),
            ("<br>a", 2),
            ("a<br><br>b", 3),
            ("", 1),
        ] {
            let md = format!("| {header} | k |\n|---|---|\n| x | y |\n");
            let doc = parse(&md);
            let t = table(&doc);
            let mut flat = Cells::default();
            flat.flatten(t, StyleKey::Text, (&doc, None), &glyphs());
            let cols = flat.measure(t.column_count());
            let i = flat.row(0).start;
            let mut wrapped = Wrapped::default();
            flat.flat.wrap(i, &mut wrapped, cols[0].header.max(1));
            assert_eq!(cols[0].header_lines, lines, "{header:?}");
            assert_eq!(wrapped.lines.len(), usize::from(lines), "{header:?}");
        }
    }

    /// LAY-005: the probe counts a cell's lines in place, as many as its wrap lays out, at every
    /// width: hard breaks, wide characters, words across style changes (a variation selector in
    /// a style of its own among them), code padding, words longer than the line.
    #[test]
    fn counted_lines_are_the_wraps() {
        let cells = [
            "",
            "a",
            "a b",
            "the quick brown fox jumps over the lazy dog",
            "see ../30-resources/ratatui/README.md now",
            "line<br>longer line<br>",
            "<br>a<br><br>b",
            "`x` and `longer code` here",
            "**bold**tail and *em*phasis _x_",
            "日本語 テキスト 한국어",
            "\u{2764}**\u{fe0f}**x \u{2764}\u{fe0f}",
            "e\u{301}**\u{301}**e",
            "com.example.billing.InvoiceReconciliationService",
            "AbstractSingletonProxyFactoryBean v2Beta MAX_POOL_SIZE",
            "a\u{a0}b c [link](u) ![img](p) x",
            "averyveryveryverylongwordwithoutanybreaks then short",
            "  spaced   out  ",
        ];
        let row: String = cells.iter().map(|c| format!("| {c} ")).collect();
        let md = format!("{row}|\n|{}\n{row}|\n", "---|".repeat(cells.len()));
        let doc = parse(&md);
        let t = table(&doc);
        let mut flat = Cells::default();
        flat.flatten(t, StyleKey::Text, (&doc, None), &glyphs());
        for r in 0..2 {
            for i in flat.row(r) {
                for width in 1..60 {
                    let mut wrapped = Wrapped::default();
                    flat.flat.wrap(i, &mut wrapped, width);
                    assert_eq!(
                        flat.flat.lines(i, width),
                        wrapped.lines.len(),
                        "cell {i} at {width}"
                    );
                }
            }
        }
    }

    /// FEAT-015: a date, a version or a flag isn't broken after its `-` while the prose column
    /// can give up the room.
    #[test]
    fn whole_words_before_breaks_after_hyphens() {
        let md = "| Date | Version | Change |\n|---|---|---|\n\
             | 2026-10-27 | 1.0.0-rc.1 | First release candidate, with the gutter, search and sorting |\n";
        let cols = measured(md);
        let tuples: Vec<_> = cols.iter().map(|c| (c.min, c.whole, c.max)).collect();
        assert_eq!(tuples, [(5, 10, 10), (7, 10, 10), (10, 10, 60)]);
        // Shared from `min` by `max − min`, the date would get 5 + 48·5/58, 9.
        assert_eq!(widths(md, 70), Some(vec![10, 10, 50]));
        // No room for every word whole: the breaks after `-` and `/` come back.
        assert_eq!(widths(md, 28), Some(vec![6, 7, 15]));
    }

    /// FEAT-019: the issue's table. A header wraps rather than take room from a column whose
    /// rows wrap, as an extra header line is paid once and a body line in every row.
    const FUZZ_ROUNDS: &str = "| Round | Fuzz target name | Crashes found | Notes |\n|---|---|---|---|\n\
        | 12 | layout | 0 | Ran for six hours on twelve cores. Nothing new turned up in the table code. |\n\
        | 13 | session | 0 | The replay target found a slow path in search. It was fixed the next day and rerun. |\n\
        | 14 | layout | 0 | A longer run after the grid change, with the new seeds from the corpus. Clean. |\n";

    #[test]
    fn headers_wrap_before_the_rows_do() {
        let cols = measured(FUZZ_ROUNDS);
        let body: Vec<_> = cols.iter().map(|c| (c.whole, c.body, c.max)).collect();
        assert_eq!(body, [(5, 2, 5), (7, 7, 16), (7, 1, 13), (7, 83, 83)]);
        // `Fuzz target` on one line would take 4 cells from `Notes`, which then wraps more:
        // `Crashes found` and `Fuzz target name` wrap instead, at their widest words.
        assert_eq!(widths(FUZZ_ROUNDS, 63), Some(vec![5, 7, 7, 44]));
    }

    /// FEAT-019: room that costs the rows no line goes to a header line.
    #[test]
    fn a_header_line_that_costs_no_body_line() {
        // `Notes` takes two lines a row at 51 cells as at 55: `Fuzz target` and `Crashes found`
        // fit on one line each, and `Fuzz target name` too.
        assert_eq!(widths(FUZZ_ROUNDS, 83), Some(vec![5, 16, 13, 49]));
    }

    /// FEAT-019: with every body cell on one line, the headers get only what saves a line.
    #[test]
    fn headers_take_only_what_saves_a_line() {
        let md = "| Fuzz target name | Crashes found |\n|---|---|\n| x | 0 |\n";
        // In two lines, `Fuzz target` / `name` and `Crashes` / `found`; shared by `max − whole`,
        // 10 and 10 would have left `Fuzz` / `target` / `name` on three.
        assert_eq!(widths(md, 20), Some(vec![11, 7]));
        assert_eq!(widths(md, 28), Some(vec![11, 7]));
        assert_eq!(widths(md, 29), Some(vec![16, 13]));
    }

    /// FEAT-019: a header with a line break takes two lines at any width, so no other header is
    /// widened to one line at the body's expense.
    #[test]
    fn a_header_that_cant_be_one_line_sets_the_height() {
        let md = "| Fuzz target name | Crashes<br>found | Notes |\n|---|---|---|\n\
            | layout | 0 | Ran for six hours on twelve cores. Nothing new turned up in the table code. |\n\
            | session | 3 | The replay target found a slow path in search. It was fixed the next day. |\n";
        // two header lines: `Fuzz target` / `name`; at 86 `Notes` would keep its two lines a row
        // at 63, but `Fuzz target name` in 16 saves no line beside `Crashes` / `found`
        assert_eq!(widths(md, 86), Some(vec![11, 7, 68]));
        assert_eq!(widths(md, 80), Some(vec![11, 7, 62]));
    }

    #[test]
    fn long_words_break_only_when_they_must() {
        let url = "https://example.com/".to_owned() + &"x".repeat(40);
        let cols = measured(&format!(
            "| link | notes |\n|---|---|\n| {url} | a few words of text |\n"
        ));
        assert_eq!((cols[0].min, cols[0].max), (40, 60));
        // Room for the whole URL: it isn't broken.
        assert_eq!(cut(&cols, 50, TableMode::Auto), Some(vec![43, 7]));
        // No room: the URL breaks rather than turning the table into records.
        assert_eq!(cut(&cols, 30, TableMode::Auto), Some(vec![25, 5]));
        assert_eq!(cut(&cols, 28, TableMode::Auto), None);
    }

    #[test]
    fn natural_widths_when_everything_fits() {
        let cols = [col(3, 10), col(5, 20)];
        assert_eq!(cut(&cols, 30, TableMode::Auto), Some(vec![10, 20]));
        assert_eq!(cut(&cols, 99, TableMode::Auto), Some(vec![10, 20]));
    }

    #[test]
    fn remainder_shared_by_max_minus_min() {
        let cols = [col(4, 4), col(2, 12), col(2, 32)];
        // Σmin = 8, 12 left over, shared 10 : 30 → 3 and 9.
        assert_eq!(cut(&cols, 20, TableMode::Auto), Some(vec![4, 5, 11]));
    }

    #[test]
    fn auto_gives_up_and_grid_shrinks() {
        let cols = [col(10, 20), col(20, 40)];
        assert_eq!(cut(&cols, 24, TableMode::Auto), None);
        assert_eq!(cut(&cols, 24, TableMode::Grid), Some(vec![8, 16]));
        assert_eq!(cut(&cols, 3, TableMode::Grid), None);
    }

    /// Architecture §13: widths sum to at most `avail`, no column falls below `whole` when every
    /// word fits whole, and none below `min` (capped, when the words don't all fit) unless the
    /// grid is forced. Body first (FEAT-019): no column is wider than its floor and its body but
    /// for a header line, one cell less would make the header row taller.
    #[test]
    fn distribution_properties() {
        let mut seed = 0x2545_f491_4f6c_dd1du64;
        let mut next = |n: u64| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            seed % n
        };
        // Miri takes over half an hour for them all
        let tables = if cfg!(miri) { 150 } else { 5000 };
        for _ in 0..tables {
            let cols: Vec<_> = (0..1 + next(8))
                .map(|_| {
                    let min = 1 + next(40) as u16;
                    let max = min + next(60) as u16;
                    // `max` is the header's one-line width or the body's
                    let other = next(u64::from(max) + 1) as u16;
                    let (header, body) = match next(2) {
                        0 => (max, other),
                        _ => (other, max),
                    };
                    ColMeasure {
                        whole: min + next(u64::from(max - min) + 1) as u16,
                        header,
                        body,
                        ..col(min, max)
                    }
                })
                .collect();
            let avail = next(200) as u16;
            for mode in [TableMode::Auto, TableMode::Grid] {
                let sum = |f: fn(&ColMeasure) -> u16| -> u32 {
                    cols.iter().map(|c| u32::from(f(c))).sum()
                };
                let whole_fits = sum(|c| c.whole) <= u32::from(avail);
                let fits = sum(|c| c.min) <= u32::from(avail);
                let capped_fits = sum(|c| c.min.min(MIN_CAP)) <= u32::from(avail);
                let Some(widths) = cut(&cols, avail, mode) else {
                    assert!(!capped_fits, "{cols:?} gave up at {avail}");
                    continue;
                };
                let total: u32 = widths.iter().map(|&w| u32::from(w)).sum();
                assert!(
                    total <= u32::from(avail),
                    "{cols:?} → {widths:?} at {avail}"
                );
                for (&w, c) in widths.iter().zip(&cols) {
                    let what = format!("{cols:?} → {widths:?} at {avail}");
                    assert!(w <= c.max, "{what}");
                    assert!(!whole_fits || w >= c.whole, "{what}");
                    assert!(!fits || w >= c.min, "{what}");
                    assert!(!capped_fits || w >= c.min.min(MIN_CAP), "{what}");
                }
                let mut cut = Cut(&cols);
                let h = header_lines(&mut cut, &widths)
                    .into_iter()
                    .max()
                    .unwrap_or(1);
                let floor = |c: &ColMeasure| match () {
                    _ if whole_fits => c.whole,
                    _ if fits => c.min,
                    _ => c.min.min(MIN_CAP),
                };
                for (i, (&w, c)) in widths.iter().zip(&cols).enumerate() {
                    if capped_fits && w > floor(c).max(c.body) {
                        let what = format!("{cols:?} → {widths:?} at {avail}, column {i}");
                        assert!(cut.header(i, w - 1) > h, "{what}");
                    }
                }
            }
        }
    }

    /// `a` against `b`, ascending, in a column of the two.
    fn compare_cells(a: &str, b: &str) -> Ordering {
        let keys = keys(&[a, b]);
        keys[0].compare(&keys[1], false)
    }

    /// A column's cells, sorted ascending.
    fn sorted<'a>(cells: &[&'a str]) -> Vec<&'a str> {
        sorted_by(cells, false)
    }

    fn sorted_by<'a>(cells: &[&'a str], desc: bool) -> Vec<&'a str> {
        let keys = keys(cells);
        let mut order: Vec<usize> = (0..cells.len()).collect();
        order.sort_by(|&a, &b| keys[a].compare(&keys[b], desc));
        order.into_iter().map(|i| cells[i]).collect()
    }

    /// Each column, given in ascending order, sorts so from the reverse of it.
    fn assert_sorted(columns: &[&[&str]]) {
        for &column in columns {
            let reversed: Vec<&str> = column.iter().rev().copied().collect();
            assert_eq!(sorted(&reversed), column);
        }
    }

    #[test]
    fn cells_compare_as_numbers_or_naturally() {
        use Ordering::{Equal, Greater, Less};
        let cases = [
            ("2", "10", Less),
            ("1,024", "999", Greater),
            ("-1.5", "0.25", Less),
            ("−3", "-2", Less),
            ("$30", "$4", Greater),
            ("12 %", "9%", Greater),
            ("v1.9", "v1.10", Less),
            ("item 007", "item 7", Equal),
            ("apple", "Banana", Less),
            ("Äpfel", "äpfel", Equal),
            ("abc", "ab", Greater),
            ("10 MB", "9 MB", Greater),
            ("1.2.3", "1.10.0", Less),
            ("12345678901234567890123", "99", Greater),
            ("1e3", "999", Greater),
            ("2024-01-15", "2024-01-09", Greater),
            // durations, in any unit, with or without a space
            ("12ms", "12 ms", Equal),
            ("900 ms", "1.2s", Less),
            ("1.5 s", "1500ms", Equal),
            ("250us", "1 ms", Less),
            ("800 µs", "900μs", Less),
            ("999 ns", "1us", Less),
            ("1m 30s", "90 s", Equal),
            ("1h2m", "61 min", Greater),
            ("2 days", "47 h", Greater),
            ("-5ms", "1ns", Less),
            // a plain number before a duration; an unknown unit by its number, then as text
            ("12ms", "12", Greater),
            ("5 parsecs", "4 parsecs", Greater),
            ("3 ms ago", "20 ms ago", Less),
            ("5 parsecs", "5 lightyears", Greater),
            // thousands in groups, money, approximations, accounting negatives
            ("1'024", "999", Greater),
            ("1’000’000", "999 999", Greater),
            ("1 000 000", "2 000", Greater),
            ("1\u{202f}000", "999", Greater),
            ("(1,234)", "-5", Less),
            ("~5", "<4", Greater),
            ("US$ 30", "€4", Greater),
            ("85 €", "310 €", Less),
            ("1.5k", "999", Greater),
            ("2M", "1500k", Greater),
            ("3‰", "1%", Less),
            // sizes
            ("1.5 GB", "300 MB", Greater),
            ("1 KiB", "1000 B", Greater),
            ("1 MiB", "1.05 MB", Less),
            ("1 GiB", "1000 MiB", Greater),
            ("2 TiB", "2048 GiB", Equal),
            ("512 MiB", "1.5 GiB", Less),
            ("2 bytes", "1kB", Less),
            // durations in weeks, months, years
            ("2 weeks", "13 days", Greater),
            ("1 mo", "4 w", Greater),
            ("1y", "11 months", Greater),
            // dates, in any of their formats
            ("14 Oct 2026", "3 Nov 2025", Greater),
            ("Oct 14, 2026", "Nov 3, 2025", Greater),
            ("October 14th 2026", "2026-10-14", Equal),
            ("14-Oct-2026", "Tue, 14 Oct 2026", Equal),
            ("Sept 2026", "2026-09-01", Equal),
            ("14.10.2026", "2026/10/13", Greater),
            ("10/14/2026", "2026-10-14", Equal),
            ("2026-10-14T09:30Z", "2026-10-14 13:05", Less),
            ("Oct 14, 2026 9:30 PM", "2026-10-14 21:30", Equal),
            ("Oct 14", "Jan 2, 1999", Less),
            // times of day
            ("9:30 PM", "10:15 AM", Greater),
            ("12am", "1 a.m.", Less),
            ("21:05:10", "9:30 pm", Less),
            // text that only looks like a date or a number
            ("May 5 tasks", "April showers", Greater),
            ("10.0.0.2", "10.0.0.10", Less),
            ("3.12.10", "3.9.18", Greater),
        ];
        for (a, b, expected) in cases {
            assert_eq!(compare_cells(a, b), expected, "{a} vs {b}");
            assert_eq!(compare_cells(b, a), expected.reverse(), "{b} vs {a}");
        }
    }

    #[test]
    fn a_column_says_how_it_writes_numbers_and_dates() {
        // a decimal comma, once a cell can't be read any other way
        assert_eq!(
            sorted(&["1.234,5", "3,5", "1.000"]),
            ["3,5", "1.000", "1.234,5"]
        );
        assert_eq!(sorted(&["0,25", "0,3"]), ["0,25", "0,3"]);
        // or a point, and grouping commas, by default
        assert_eq!(
            sorted(&["1,234", "3.5", "1,000"]),
            ["3.5", "1,000", "1,234"]
        );
        // day first once a date can't be month first, month first by default
        assert_eq!(
            sorted(&["01/02/2026", "13/01/2026"]),
            ["13/01/2026", "01/02/2026"]
        );
        assert_eq!(
            sorted(&["01/13/2026", "01/02/2026"]),
            ["01/02/2026", "01/13/2026"]
        );
    }

    #[test]
    fn mixed_columns_sort_in_groups_with_text_and_blanks_last() {
        let cells = [
            "n/a", "b", "2 s", "", "3", "500 ms", "a", "-", "Oct 2026", "10",
        ];
        assert_eq!(
            sorted(&cells),
            [
                "3", "10", "500 ms", "2 s", "Oct 2026", "a", "b", "n/a", "", "-"
            ]
        );
        assert_eq!(
            sorted_by(&cells, true),
            [
                "10", "3", "2 s", "500 ms", "Oct 2026", "b", "a", "n/a", "", "-"
            ]
        );
    }

    #[test]
    fn keys_compare_in_a_total_order() {
        let values = [
            "2 s",
            "3",
            "500 ms",
            "10",
            "1 min",
            "n/a",
            "45",
            "7 ms",
            "1 MB",
            "x",
            "9:30",
            "2026-10-14",
            "1.2.3",
            "3 cores",
            "-",
            "1e3",
            "Oct 14",
            "20 MB of text",
            "120 → 71 ms",
            "2026-10",
            "2026-10-14, late",
            "9:30 to 10",
            "0x1F",
            "1990s",
            "2, 15",
        ];
        let words = [
            "low",
            "High (x)",
            "S",
            "medium",
            "low–high",
            "low, 2",
            "4",
            "3 ms",
            "none",
            "-",
            "medium",
            "critical",
            "2 of 3",
            "high",
        ];
        for keys in [keys(&values), keys(&words)] {
            total_order(&keys);
        }
    }

    /// Any cells at all sort: `sort_by` may panic on an order that isn't total.
    #[test]
    fn columns_of_random_cells_sort_in_a_total_order() {
        const PARTS: [&str; 48] = [
            " ",
            " ",
            " ",
            "-",
            "–",
            "→",
            "->",
            "/",
            ".",
            ",",
            ":",
            "(",
            ")",
            "+",
            "~",
            ">= ",
            "$",
            "€",
            "%",
            "‰",
            "k",
            "M",
            "ms",
            "s",
            "h",
            "min",
            "GB",
            "KiB",
            "0x",
            "1",
            "2",
            "10",
            "30",
            "1990",
            "2026",
            "2026-10-14",
            "14/10/2026",
            "9:30",
            "PM",
            "Oct",
            "May",
            "Tue",
            "low",
            "high",
            "S",
            "to ",
            "²",
            "以上",
        ];
        let mut seed = 0x9e37_79b9_7f4a_7c15u64;
        let mut next = |n: usize| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            (seed % n as u64) as usize
        };
        let columns = if cfg!(miri) { 20 } else { 4000 };
        for _ in 0..columns {
            // from a few parts a column, so its cells are of a kind often enough
            let parts: Vec<&str> = (0..2 + next(8)).map(|_| PARTS[next(PARTS.len())]).collect();
            let cells: Vec<String> = (0..2 + next(10))
                .map(|_| (0..next(6)).map(|_| parts[next(parts.len())]).collect())
                .collect();
            let cells: Vec<&str> = cells.iter().map(|c| c.trim()).collect();
            total_order(&keys(&cells));
            cells.iter().filter_map(|c| second(c)).for_each(|c| {
                keys(&[c]);
            });
        }
    }

    fn total_order(keys: &[Key<'_>]) {
        for desc in [false, true] {
            let cmp = |a: &Key<'_>, b: &Key<'_>| a.compare(b, desc);
            for a in keys {
                for b in keys {
                    assert_eq!(cmp(a, b), cmp(b, a).reverse(), "{a:?} vs {b:?}");
                    for c in keys {
                        if cmp(a, b).is_le() && cmp(b, c).is_le() {
                            assert!(cmp(a, c).is_le(), "{a:?} <= {b:?} <= {c:?}");
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn a_unit_counts_with_text_after_it() {
        assert_sorted(&[
            &["900 KB (zip)", "20 MB of text", "1.5 GB (est.)", "3 GB"],
            &["900 stars", "1.2k stars", "15k stars", "2 M stars"],
            &["300 KB/s", "3 MB/s", "1 GB/s"],
            &["10 min", "12 h, sliding", "30 days"],
            &["6 months", "5+ years"],
            &["80 min", "1h30m of it", "1h 40m, late"],
            // the unit a range or a change ends in
            &["800 → 650 µs", "120 → 71 ms", "1.2 → 0.9 s"],
            &["10-15 min", "1–2 h", "2 to 3 days"],
            &["~600–900 ms", "~10–15 s", "~60 s (after a fix)"],
            &["$900", "$5–$10k", "$10k–50k"],
            // a mark after the number, not more of it
            &["1", "2, 15", "3", "4, 7", "5"],
            &["1. Foo", "2: bar", "10. Baz"],
            &["0.1.x", "0.2.0 – 0.2.3", "0.10.x"],
            &["4000K-5000K", "5000K-6500K", "6500K以上"],
            // not minutes: a plain number, before any time
            &["5 m2", "20 m²", "1 s"],
        ]);
    }

    #[test]
    fn a_decade_is_a_year_unless_the_column_has_other_durations() {
        assert_sorted(&[
            &["1968", "1990s", "1995", "2000s (early)", "2024"],
            &["5 ms", "30 s", "1200s", "1 h"],
        ]);
    }

    #[test]
    fn scales_of_words_sort_in_their_order() {
        assert_sorted(&[
            &["Low", "Medium", "High", "Critical"],
            &["very low", "low", "med", "very high"],
            &["🟢 Low", "🟡 Medium", "🔴 High"],
            &["XS", "S", "M", "L", "XL"],
            &["S", "S, two days", "S–M", "S to M, each", "M", "L / XL"],
            &["easy", "medium", "hard"],
            &["minor", "major", "blocker"],
            &["daily", "weekly", "monthly"],
            &["Mon", "Tue–Thu", "Wednesday", "Sunday (late)"],
            &["January", "Feb.", "March", "Dec"],
            &["debug", "info", "warn", "error"],
            &["TRACE", "DEBUG", "INFO", "WARN", "ERROR", "FATAL"],
            &[
                "debug", "info", "notice", "warning", "err", "crit", "alert", "emerg",
            ],
            &["ℹ️ Info", "⚠️ Warning", "❌ Error (x)", "Critical"],
            // a word that starts with a lower rank's, or with another of its own
            &["lowest", "low", "high", "highest"],
            &["informational", "low", "medium", "high"],
            &["bad", "okay", "good", "great"],
            // one in four may be something else, and goes after
            &["low", "medium", "high", "it depends"],
            &["low", "high", "-"],
            // dates, not months or weekdays
            &["Oct 2021", "December, 2022", "May, 2023", "May, 2024"],
            &["Tue, Oct 13", "Mon, Oct 19"],
        ]);
        // sizes are in capitals, and a word of a longer text isn't on a scale
        assert_eq!(sorted(&["s", "m", "l"]), ["l", "m", "s"]);
        assert_eq!(
            sorted(&["Low effort", "High volume", "Medium-term"]),
            ["High volume", "Low effort", "Medium-term"]
        );
    }

    #[test]
    fn a_mostly_text_column_sorts_as_text() {
        let names = ["Zebra", "64-bit", "Apple", "3D printer", "Mango"];
        assert_eq!(
            sorted_by(&names, true),
            ["Zebra", "Mango", "Apple", "64-bit", "3D printer"]
        );
        // as many values as text, one that repeats counted once: values first
        assert_eq!(sorted_by(&["a", "3", "4", "b"], true), ["4", "3", "b", "a"]);
        assert_eq!(
            sorted_by(&["none", "900 µs", "none", "none", "1.2 ms"], true),
            ["1.2 ms", "900 µs", "none", "none", "none"]
        );
    }

    #[test]
    fn dates_times_hex_and_bounds_sort_with_text_after() {
        assert_sorted(&[
            &[
                "2026-10-15/17",
                "2026-10-16",
                "2026-10-20 (x)",
                "2026-10-21",
            ],
            &["2026-10-20 9:30, late", "2026-10-20 10:00"],
            &["2025", "2025-07-09", "2026-01 to 10", "2026-02-06"],
            &["10:00 AM – 11 AM", "1 PM", "9:00 PM – 10 PM"],
            &[
                "0x9",
                "0xF",
                "0x10",
                "0x1F (max)",
                "0xFFFF_0000",
                "0xFFFFFFF0U",
            ],
            &["0.5", ">= 0.84", ">= 0.9", "up to 2"],
        ]);
    }

    #[test]
    fn rows_that_sum_up_the_others_stay_last() {
        let rows = |md: &str, col, desc| {
            let doc = parse(md);
            let second = false;
            order(&doc, doc.tables()[0], Sort { col, second, desc })
        };
        let table = "| k | n |\n|---|---|\n| a | 1 |\n| z | 3 |\n| b | 2 |\n";
        for last in [
            "| **Total** | 6 |",
            "| Total cost | 6 |",
            "| Sum (3) | 6 |",
            "| | average |",
        ] {
            let table = format!("{table}{last}\n");
            assert_eq!(rows(&table, 1, true), [1, 2, 0, 3], "{last}");
            assert_eq!(rows(&table, 0, false), [0, 2, 1, 3], "{last}");
            assert_eq!(rows(&table, 0, true), [1, 2, 0, 3], "{last}");
        }
        let two = format!("{table}| Total | 6 |\n| Mean | 2 |\n");
        assert_eq!(rows(&two, 1, true), [1, 2, 0, 3, 4]);
        // not a sum: a name that starts so, a total elsewhere, nothing but totals
        let name = format!("{table}| All Saints | 6 |\n");
        assert_eq!(rows(&name, 1, true), [3, 1, 2, 0]);
        let above = format!("{table}| Total | 6 |\n| c | 4 |\n");
        assert_eq!(rows(&above, 1, true), [3, 4, 1, 2, 0]);
        let all = "| k | n |\n|---|---|\n| sum | 1 |\n| mean | 3 |\n";
        assert_eq!(rows(all, 1, true), [1, 0]);
    }

    #[test]
    fn a_column_of_changes_sorts_by_its_second_value() {
        let doc = parse(
            "| a | b |\n|---|---|\n| 8 → 6 ms | x → y |\n| 9 ms → 700 µs | z |\n| 7 ms | z |\n| 5 → 8 ms | z |\n",
        );
        let t = doc.tables()[0];
        assert!(has_second(&doc, t, 0));
        assert!(!has_second(&doc, t, 1), "one row of four, and text");
        let by = |second| {
            let desc = false;
            order(
                &doc,
                t,
                Sort {
                    col: 0,
                    second,
                    desc,
                },
            )
        };
        assert_eq!(by(false), [3, 2, 0, 1]);
        // a cell without an arrow goes by the value it has
        assert_eq!(by(true), [1, 0, 2, 3]);
    }

    #[test]
    fn rows_sort_both_ways_with_blanks_last() {
        let doc = parse(
            "| k | n |\n|---|---|\n| a | 10 |\n| b |  |\n| c | 2 |\n| d | 2 |\n| e |\n| f | 33 |\n",
        );
        let BlockKind::Table(t) = &doc.blocks[0].kind else {
            panic!("not a table")
        };
        let by = |col, desc| {
            let second = false;
            order(&doc, t, Sort { col, second, desc })
        };
        // ties (c, d) and blanks (b, e) keep their source order either way
        assert_eq!(by(1, false), [2, 3, 0, 5, 1, 4]);
        assert_eq!(by(1, true), [5, 0, 2, 3, 1, 4]);
        // a column past the row's cells is blank
        assert_eq!(by(7, true), [0, 1, 2, 3, 4, 5]);
    }

    #[test]
    fn shares_sum_exactly() {
        assert_eq!(share(10, &[1, 1, 1]), [4, 3, 3]);
        assert_eq!(share(0, &[5, 5]), [0, 0]);
        assert_eq!(share(7, &[0, 0]), [0, 0]);
        assert_eq!(share(5, &[0, 3, 7]), [0, 2, 3]);
    }
}
