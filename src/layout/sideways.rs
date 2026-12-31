//! Lines wider than the screen (ADR-20, ADR-35): code that doesn't wrap and diagrams, shown through
//! a window that the shared horizontal offset moves along them. A column of such a line may be past
//! what the screen's `u16`s hold (LAY-028), so it's a [`LineCol`], and [`Sideways`] is the one place
//! that turns it into the screen's and back.

use std::num::NonZeroU16;
use std::ops::Range;

use super::CodeInfo;

/// A column of a row as laid out, before the horizontal offset: a line's may be any number of
/// columns past the screen's edge. The screen's own columns are `u16`.
pub type LineCol = u32;

/// A count of columns as a [`LineCol`], saturating.
pub fn line_cols(n: usize) -> LineCol {
    LineCol::try_from(n).unwrap_or(LineCol::MAX)
}

/// The column of the screen a block's window starts at, for what lies in one. Kept as one more, so
/// that an `Option` of it takes two bytes: there's one for every link and every match.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WindowCol(NonZeroU16);

impl WindowCol {
    pub fn new(col: LineCol) -> Self {
        let kept = u16::try_from(col.saturating_add(1)).unwrap_or(u16::MAX);
        Self(NonZeroU16::new(kept).unwrap_or(NonZeroU16::MAX))
    }

    pub fn get(self) -> u16 {
        self.0.get() - 1
    }
}

/// How a block's lines show in its window.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Sideways {
    /// The screen's columns the window takes, `start..end`.
    start: u16,
    end: u16,
    /// How far the lines are shifted left.
    x: LineCol,
}

impl Sideways {
    /// The lines of the block `info` is of, its window from column `start` on, at the shared offset
    /// `code_x`, which may be past the block's own end.
    pub fn new(start: WindowCol, info: CodeInfo, code_x: LineCol) -> Self {
        let start = start.get();
        Self {
            start,
            end: start.saturating_add(info.window),
            x: code_x.min(info.max_x()),
        }
    }

    /// The screen's columns that `cols` of a line show in, cut at the window: empty when out of it.
    pub fn shown(self, cols: &Range<LineCol>) -> Range<u16> {
        // between two `u16`s, so it is one
        let col = |c: LineCol| {
            let c = c.saturating_sub(self.x);
            c.clamp(self.start.into(), self.end.into()) as u16
        };
        col(cols.start)..col(cols.end)
    }

    /// The column of the line under the screen's column `col`: left of the window nothing is shifted.
    pub fn line_col(self, col: u16) -> LineCol {
        let shift = if col >= self.start { self.x } else { 0 };
        LineCol::from(col).saturating_add(shift)
    }

    /// The columns of a line that show.
    pub fn in_window(self) -> Range<LineCol> {
        let col = |c: u16| LineCol::from(c).saturating_add(self.x);
        col(self.start)..col(self.end)
    }
}

/// The screen's columns `cols` of a row that isn't shifted show in: those past the last are off
/// any screen.
pub fn unshifted(cols: &Range<LineCol>) -> Range<u16> {
    let col = |c: LineCol| u16::try_from(c).unwrap_or(u16::MAX);
    col(cols.start)..col(cols.end)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn info(width: LineCol, window: u16) -> CodeInfo {
        CodeInfo {
            width,
            window,
            ..CodeInfo::default()
        }
    }

    #[test]
    fn columns_turn_into_the_screens_and_back() {
        let at = |code_x| Sideways::new(WindowCol::new(2), info(140_000, 40), code_x);
        assert_eq!(at(0).shown(&(4..9)), 4..9);
        assert_eq!(at(0).shown(&(40..50)), 40..42, "cut at the window's end");
        assert_eq!(at(10).shown(&(4..14)), 2..4, "and at its start");
        assert!(at(0).shown(&(70_000..70_005)).is_empty());
        assert_eq!(at(69_990).shown(&(70_000..70_005)), 10..15);
        assert_eq!(at(69_990).in_window(), 69_992..70_032);
        assert_eq!(
            (at(69_990).line_col(10), at(69_990).line_col(1)),
            (70_000, 1)
        );
        // the offset is shared: past this block's end, it's at its end
        assert_eq!(at(LineCol::MAX), at(140_000 - 40));
    }

    #[test]
    fn a_window_column_takes_two_bytes() {
        assert_eq!(size_of::<Option<WindowCol>>(), 2);
        for col in [0, 1, 80, u16::MAX - 1] {
            assert_eq!(WindowCol::new(col.into()).get(), col);
        }
        assert_eq!(WindowCol::new(LineCol::MAX).get(), u16::MAX - 1);
    }
}
