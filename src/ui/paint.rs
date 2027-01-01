//! Rows → styled pieces, shared by the viewport and `--print`. Code rows are where paint does
//! real work: syntax colors are overlaid on the code span, and in no-wrap mode the span is a
//! window into its line, shifted by the shared offset (ADR-20).

use std::cell::Cell;

use crate::geom::Rect;
use crate::grid::Grid;
use crate::style::Style;
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

use crate::app::LinkState;
use crate::doc::{CodeId, InlineStyle};
use crate::highlight::{self, Highlights, Lexed, LineLexer, LineSpans, Rule, Run, Unpacked, Words};
pub use crate::layout::file::Cut;
use crate::layout::wrap::{NBSP, graphemes};
use crate::layout::{Layout, LineCol, ReadRow, RowKind, Span};
use crate::theme::{StyleKey, Theme};

/// A laid-out span's style.
pub fn span_style(theme: &Theme, span: &Span) -> Style {
    // Images and footnote references have their own link-like styles.
    let link =
        span.link().is_some() && !matches!(span.key, StyleKey::Image | StyleKey::FootnoteRef);
    theme.span_style(span.key, span.inline, link)
}

/// What a row is painted into: any `FnMut(&str, Style)`, which gets every piece in its style.
/// Print's own keeps the pen each look and each syntax rule comes to, so it asks for a style
/// only the first time (PRN-009): `span` and `run` say what the style depends on.
pub trait Emit {
    fn text(&mut self, text: &str, style: Style);

    /// A laid-out span, on a table's stripe or not: in a document whose links aren't known to be
    /// broken, `style` is the same for every span of its key, markup, link or none, and stripe.
    #[inline(always)]
    fn span(&mut self, piece: Cut, _: &Span, _striped: bool, style: impl FnOnce() -> Style) {
        self.text(piece.text, style());
    }

    /// A piece of code that takes `rule`, on the code's own style: with nothing under it, so that
    /// `style` is the same for every run of the rule.
    #[inline(always)]
    fn run(&mut self, piece: Cut, _: Rule, style: impl FnOnce() -> Style) {
        self.text(piece.text, style());
    }
}

impl<F: FnMut(&str, Style)> Emit for F {
    #[inline(always)]
    fn text(&mut self, text: &str, style: Style) {
        self(text, style);
    }
}

/// Everything paint reads besides the rows themselves.
pub struct Painter<'a> {
    pub theme: &'a Theme,
    pub layout: &'a Layout,
    pub highlights: &'a Highlights,
    /// What lexes the lines of a whole file that `highlights` has none of (HL-014).
    pub lexer: Option<&'a LineLexer>,
    /// The shared horizontal offset of code in no-wrap mode.
    pub code_x: LineCol,
    /// Where each link leads, so broken ones look it; empty when unknown.
    pub links: &'a [LinkState],
}

thread_local! {
    /// Where a large code block's line is unpacked to be read (HL-013), kept from row to row:
    /// allocated anew for each, a frame of a log took 12% longer, and the rows of a wrapped line
    /// unpacked it each.
    static UNPACKED: Cell<Unpacked> = const { Cell::new(Unpacked::EMPTY) };

    /// A log's lines lexed last (HL-014), kept from frame to frame. Apart from [`UNPACKED`], whose
    /// every row it would move with: a print of code took 1.4% more instructions.
    static LEXED: Cell<Option<Box<Lexed>>> = const { Cell::new(None) };
}

impl Painter<'_> {
    /// Row `r`'s spans, each with the layout's text from its own on: of a layout that keeps them.
    fn cuts(&self, r: usize) -> impl Iterator<Item = (Cut<'_>, &Span)> {
        self.layout.kept_cuts(r)
    }

    /// Paint rows starting at `scroll` into `area`.
    pub fn rows(&self, buf: &mut Grid, area: Rect, scroll: u32) {
        let rows = scroll..self.layout.row_count();
        let mut reader = self.layout.reader();
        for (y, r) in (area.y..area.bottom()).zip(rows) {
            self.row_into(buf, area.x, y, area.right(), &reader.read(r));
        }
    }

    /// Paint `row` on line `y`, from `x` up to `right`.
    pub fn row_into(&self, buf: &mut Grid, mut x: u16, y: u16, right: u16, row: &ReadRow) {
        self.row(row, &mut |text: &str, style| {
            if x < right {
                (x, _) = buf.set_stringn(x, y, text, usize::from(right - x), style);
            }
        });
    }

    /// Row `row`'s line number, right-aligned in the [`Layout::numbers`] columns with a space
    /// after it, or blanks.
    pub fn number(&self, row: &ReadRow, emit: &mut impl Emit) {
        let width = usize::from(self.layout.numbers);
        if width == 0 {
            return;
        }
        match self.layout.line_number(row) {
            Some(n) => {
                let style = self.theme.style(StyleKey::LineNumber);
                emit.text(&format!("{n:>w$} ", w = width - 1), style);
            }
            None => spaces(width, self.theme.style(StyleKey::Text), emit),
        }
    }

    /// A row's styled pieces, left to right. Their widths add up to the row's.
    pub fn row(&self, read: &ReadRow, emit: &mut impl Emit) {
        let (row, r) = (&read.row, read.r as usize);
        if let RowKind::Diagram { block, x } = row.kind {
            self.diagram_row(r, block, x, emit);
            return;
        }
        let RowKind::Code { block, line, from } = row.kind else {
            let Some(stripe) = &row.stripe() else {
                for (piece, span) in self.cuts(r) {
                    emit.span(piece, span, false, || self.style(span));
                }
                return;
            };
            let mut col = 0;
            for (piece, span) in self.cuts(r) {
                let end = col + span.width;
                if col >= stripe.start && end <= stripe.end && col < end {
                    emit.span(piece, span, true, || {
                        on_stripe(self.theme, self.style(span))
                    });
                } else if col >= stripe.end || end <= stripe.start {
                    emit.span(piece, span, false, || self.style(span));
                } else {
                    let style = self.style(span);
                    let striped = on_stripe(self.theme, style);
                    stripe_piece(piece.text, col, stripe, style, striped, emit);
                }
                col = end;
            }
            return;
        };
        let info = self.layout.code.get(block as usize).copied();
        // a block that grew shows its last highlighting for the lines it had (FEAT-027)
        let highlighted = info.and_then(|i| {
            let get = |k: Option<u64>| {
                let spans = k.and_then(|k| self.highlights.get(k));
                spans.filter(|s| s.covers(line))
            };
            get(i.key).or_else(|| get(i.was.map(|(k, _)| k)))
        });
        let (mut buf, mut lexed) = (UNPACKED.take(), None);
        let line_spans = (self.lexer)
            .and_then(|lexer| lex_line(lexer, read, line, &mut lexed))
            .or_else(|| highlighted.map(|s| s.line_spans_in(line, &mut buf)))
            .unwrap_or_default();
        // text in its own colors' styles (FEAT-022)
        let palette = highlighted.map_or(&[][..], |s| s.palette());
        // a diff's changed line, its code box on its tint (X-174), its changed words on theirs
        // (FEAT-023)
        let (runs, words) = (line_spans.runs(), line_spans.words());
        let mut tint = (line_spans.tint()).map_or(Style::new(), |t| self.theme.tint(t));
        // text in its own colors: the background its `ESC [ K` filled the row with (PGR-007)
        if let Some(bg) = line_spans.fill(palette) {
            tint.bg = Some(bg);
        }
        let boxed = |key: StyleKey| {
            matches!(
                key,
                StyleKey::CodeBlock | StyleKey::CodeText | StyleKey::CodeWrapMark
            )
        };
        // a whole file's are made here, a block's in a note kept
        let shown = read.shown();
        let made = shown.as_ref().and_then(|shown| read.spans(shown));
        let kept: Vec<_> = match &made {
            Some(_) => Vec::new(),
            None => self.cuts(r).map(|(cut, span)| (cut, *span)).collect(),
        };
        let spans = made.as_deref().unwrap_or(&kept);
        let code = spans.iter().position(|(_, s)| s.key == StyleKey::CodeText);
        let hl = LineHl {
            runs,
            words,
            palette,
            // its runs' styles are their rules' alone: no tint, no colors of the text's own
            plain: tint == Style::new()
                && palette.is_empty()
                && code.is_some_and(|i| {
                    let span = &spans[i].1;
                    span.inline == InlineStyle::NONE && span.link().is_none()
                }),
        };

        let wrap = self.layout.params.code_wrap;
        let mut x = 0;
        let mut clipped = [false; 2];
        if let (false, Some(i), Some(info)) = (wrap, code, info) {
            x = self.code_x.min(info.max_x());
            let width = spans[i].0.text.width();
            clipped = [
                x > 0 && width > 0,
                width > x as usize + usize::from(info.window),
            ];
        }

        let g = &self.theme.glyphs;
        for (i, (piece, span)) in spans.iter().enumerate() {
            let piece = *piece;
            let mut style = span_style(self.theme, span);
            if boxed(span.key) {
                style = style.patch(tint);
            }
            if Some(i) == code {
                if wrap {
                    overlay(piece, from, hl, style, self.theme, emit);
                } else {
                    let window = Window {
                        x,
                        width: span.width,
                    };
                    window.paint(piece.text, hl, style, self.theme, emit);
                }
            } else if let Some(c) = code.filter(|&c| {
                wrap && c + 1 == i && span.key == StyleKey::CodeBlock && span.width > 0
            }) && let Some((end, t)) = words.end()
                && end == from + spans[c].0.text.len() as u32
            {
                // a changed line end, on the cell after the text of its last row (PGR-005)
                emit.text(" ", style.patch(self.theme.emph(t)));
                spaces(usize::from(span.width) - 1, style, emit);
            } else if clipped[0] && Some(i + 1) == code {
                self.mark(&g.code_clip[0], span.width, style, tint, emit);
            } else if clipped[1] && code.is_some_and(|c| c + 1 == i) {
                self.mark(&g.code_clip[1], span.width, style, tint, emit);
            } else {
                emit.text(piece.text, style);
            }
        }
        UNPACKED.set(buf);
        if lexed.is_some() {
            LEXED.set(lexed);
        }
    }

    /// A diagram row (ADR-35): what's left of column `start` as it is, the diagram through its
    /// block's window at the shared offset, with the clip marks on a clipped edge's column.
    fn diagram_row(&self, r: usize, block: CodeId, start: u16, emit: &mut impl Emit) {
        let info = self
            .layout
            .code
            .get(block as usize)
            .copied()
            .unwrap_or_default();
        let x = self.code_x.min(info.max_x()) as usize;
        let window = usize::from(info.window);
        let mut col = 0;
        let mut shown: Vec<(String, Style)> = Vec::new();
        for (text, span) in self.layout.spans(r) {
            let style = self.style(&span);
            let at = col;
            // a span's width stops at what it holds, where a wide diagram's text goes on (LAY-028)
            col += match span.width {
                u16::MAX => text.width(),
                width => usize::from(width),
            };
            if at < usize::from(start) {
                emit.text(&text, style);
                continue;
            }
            let local = at - usize::from(start);
            let (lead, piece, trail) = slice(&text, local, x, x + window);
            for part in [" ".repeat(lead), piece.to_owned(), " ".repeat(trail)] {
                if !part.is_empty() {
                    shown.push((part, style));
                }
            }
        }
        let width = col.saturating_sub(usize::from(start));
        let g = &self.theme.glyphs;
        let mark = self.theme.style(StyleKey::CodeWrapMark);
        if x > 0 && width > x && drop_column(&mut shown, true) {
            shown.insert(0, (g.code_clip[0].to_string(), mark));
        }
        if width > x + window && drop_column(&mut shown, false) {
            shown.push((g.code_clip[1].to_string(), mark));
        }
        for (text, style) in &shown {
            emit.text(text, *style);
        }
    }

    /// A span's style, with broken links styled as such.
    fn style(&self, span: &Span) -> Style {
        let broken = span
            .link()
            .and_then(|l| self.links.get(l as usize))
            .is_some_and(|s| matches!(s, LinkState::Broken(_)));
        if broken {
            let t = self.theme;
            t.span_style(span.key, span.inline, false)
                .patch(t.styles[StyleKey::LinkBroken as usize])
        } else {
            span_style(self.theme, span)
        }
    }

    /// A clip mark, padded to the `width` of the span it replaces, on a changed line's `tint`.
    fn mark(&self, glyph: &str, width: u16, pad: Style, tint: Style, emit: &mut impl Emit) {
        emit.text(glyph, self.theme.style(StyleKey::CodeWrapMark).patch(tint));
        spaces(usize::from(width).saturating_sub(glyph.width()), pad, emit);
    }
}

/// The highlighting of line `line`, which `read` is a row of, by `lexer`, through [`LEXED`]'s lines,
/// taken into `lexed`; `None` for one the worker highlights. Out of line: only the viewer's logs,
/// JSON and diffs have a lexer.
#[inline(never)]
fn lex_line<'a>(
    lexer: &LineLexer,
    read: &ReadRow,
    line: u32,
    lexed: &'a mut Option<Box<Lexed>>,
) -> Option<LineSpans<'a>> {
    let lexed = lexed.insert(LEXED.take().unwrap_or_default());
    lexer.line_spans(line, || read.line(), lexed)
}

/// `style` on a table's stripe. One with a background of its own, like inline code's, keeps it.
fn on_stripe(theme: &Theme, style: Style) -> Style {
    if style.bg == theme.styles[StyleKey::Text as usize].bg {
        style.patch(theme.styles[StyleKey::TableRowAlt as usize])
    } else {
        style
    }
}

/// Emit `text`, which starts at column `col`, in `style`, the part in `stripe` in `striped`.
fn stripe_piece(
    text: &str,
    col: u16,
    stripe: &std::ops::Range<u16>,
    style: Style,
    striped: Style,
    emit: &mut impl Emit,
) {
    let mut start = 0;
    let mut inside = col >= stripe.start && col < stripe.end;
    let mut c = col;
    for (i, _, cols) in graphemes(text) {
        let now = c >= stripe.start && c < stripe.end;
        if now != inside {
            let piece = &text[start..i];
            emit.text(piece, if inside { striped } else { style });
            start = i;
            inside = now;
        }
        c = c.saturating_add(cols as u16);
    }
    emit.text(&text[start..], if inside { striped } else { style });
}

/// The part of `text`, which starts at column `at`, inside columns `from..to`: blanks for a wide
/// character cut by the left edge, the text, blanks for one cut by the right.
fn slice(text: &str, at: usize, from: usize, to: usize) -> (usize, &str, usize) {
    // most are inside whole, told by their bytes, as no text takes more columns than it has
    if at >= from && at + text.len() <= to {
        return (0, text, 0);
    }
    let mut col = at;
    let (mut start, mut end) = (None, text.len());
    let (mut lead, mut trail) = (0, 0);
    for (i, _, w) in graphemes(text) {
        if col + w > to {
            end = i;
            trail = to.saturating_sub(col).min(w);
            break;
        }
        if start.is_none() {
            if col < from {
                lead = (col + w).saturating_sub(from);
                col += w;
                continue;
            }
            start = Some(i);
        }
        col += w;
    }
    let start = start.unwrap_or(end);
    (lead, &text[start..end.max(start)], trail)
}

/// Drop the first (`left`) or last column of `pieces`, a wide character there becoming a blank.
/// `false` when there is nothing to drop.
fn drop_column(pieces: &mut Vec<(String, Style)>, left: bool) -> bool {
    while let Some(i) = if left {
        (!pieces.is_empty()).then_some(0)
    } else {
        pieces.len().checked_sub(1)
    } {
        let text = &mut pieces[i].0;
        let c = if left {
            text.chars().next()
        } else {
            text.chars().next_back()
        };
        let Some(c) = c else {
            pieces.remove(i);
            continue;
        };
        if left {
            text.drain(..c.len_utf8());
        } else {
            text.pop();
        }
        if c.width().unwrap_or(0) == 2 {
            if left {
                text.insert(0, ' ');
            } else {
                text.push(' ');
            }
        }
        if text.is_empty() {
            pieces.remove(i);
        }
        return true;
    }
    false
}

fn spaces(n: usize, style: Style, emit: &mut impl Emit) {
    if n > 0 {
        emit.text(&" ".repeat(n), style);
    }
}

/// A line's highlighting as painting reads it.
#[derive(Clone, Copy, Default)]
struct LineHl<'a> {
    /// Its syntax runs.
    runs: &'a [Run],
    /// Its changed words.
    words: Words<'a>,
    /// The styles of runs in its own colors (FEAT-022).
    palette: &'a [Style],
    /// Whether a run's style is its rule's on the code's own, as [`Emit::run`] wants it.
    plain: bool,
}

/// Emit `piece`, which starts at byte `from` of its line, with the line's syntax runs on top, and
/// its changed words' background on those. Its [`NBSP`]s show as spaces, written as they're
/// emitted: a space is a byte shorter, and the runs count the line's own bytes (LAY-025).
fn overlay(
    piece: Cut,
    from: u32,
    hl: LineHl<'_>,
    base: Style,
    theme: &Theme,
    emit: &mut impl Emit,
) {
    // 0xa0 ends NBSP's encoding (and others')
    if memchr::memchr(0xa0, piece.text.as_bytes()).is_some() {
        let mut emit = |text: &str, style| emit.text(text, style);
        overlay_spaced(piece, from, hl, base, theme, &mut emit);
    } else {
        overlay_runs(piece, from, hl, base, theme, emit);
    }
}

/// [`overlay`] of a piece that may hold an [`NBSP`]. Out of line, and one copy for every [`Emit`]:
/// few rows do.
#[inline(never)]
fn overlay_spaced(
    piece: Cut,
    from: u32,
    hl: LineHl<'_>,
    base: Style,
    theme: &Theme,
    emit: &mut dyn FnMut(&str, Style),
) {
    let mut spaced = |text: &str, style: Style| match text.contains(NBSP) {
        true => emit(&text.replace(NBSP, " "), style),
        false => emit(text, style),
    };
    overlay_runs(piece, from, hl, base, theme, &mut spaced);
}

/// [`overlay`], the text as it is.
fn overlay_runs(
    piece: Cut,
    from: u32,
    hl: LineHl<'_>,
    base: Style,
    theme: &Theme,
    emit: &mut impl Emit,
) {
    let style = |rule| {
        highlight::run_style(rule, &theme.syntax, hl.palette).map_or(base, |s| base.patch(s))
    };
    if !hl.words.is_empty() {
        let emph = |t| theme.emph(t);
        over_runs(piece, from, hl.runs, &mut |piece, at, rule| {
            let mut emit = |text: &str, style| emit.text(text, style);
            (hl.words).paint(piece.text, at as u32, style(rule), emph, &mut emit);
        });
    } else if hl.plain {
        over_runs(piece, from, hl.runs, &mut |piece, _, rule| {
            emit.run(piece, rule, || style(rule));
        });
    } else {
        over_runs(piece, from, hl.runs, &mut |piece, _, rule| {
            emit.text(piece.text, style(rule));
        });
    }
}

/// [`overlay`]'s syntax runs, each piece emitted with its byte in the line and its rule,
/// [`Rule::NONE`] between runs.
#[inline(always)]
fn over_runs(
    Cut { text, rest }: Cut,
    from: u32,
    runs: &[Run],
    emit: &mut impl FnMut(Cut, usize, Rule),
) {
    let from = from as usize;
    let end = from + text.len();
    let cut = |a: usize, b: usize| {
        let text = text.get(a - from..b - from)?;
        let rest = &rest[a - from..];
        Some(Cut { text, rest })
    };
    let mut pos = from;
    // a row of a long line starts deep in its runs (O-48)
    let first = runs.partition_point(|r| r.end as usize <= from);
    let mut run_start = first.checked_sub(1).map_or(0, |i| runs[i].end as usize);
    for run in &runs[first..] {
        let (a, b) = (run_start.max(pos), (run.end as usize).min(end));
        run_start = run.end as usize;
        if a >= b {
            if run_start >= end {
                break;
            }
            continue;
        }
        let Some(piece) = cut(a, b) else {
            break;
        };
        if pos < a {
            let Some(gap) = cut(pos, a) else {
                break;
            };
            emit(gap, pos, Rule(Rule::NONE));
        }
        emit(piece, a, run.rule);
        pos = b;
    }
    if pos < end
        && let Some(piece) = cut(pos, end)
    {
        emit(piece, pos, Rule(Rule::NONE));
    }
}

/// The columns of a no-wrap code line that are on screen.
struct Window {
    x: LineCol,
    width: u16,
}

impl Window {
    /// Paint the visible part of `line`, padded to the window's width. A wide character cut by
    /// either edge shows as spaces.
    fn paint(&self, line: &str, hl: LineHl<'_>, base: Style, theme: &Theme, emit: &mut impl Emit) {
        let (x, width) = (self.x as usize, usize::from(self.width));
        let mut col = 0;
        let mut start = None;
        let mut end = line.len();
        let mut cut = 0;
        // the columns of what shows
        let mut cols = 0;
        for (i, _, cw) in graphemes(line) {
            if start.is_none() {
                if col < x {
                    cut = (col + cw).saturating_sub(x);
                    col += cw;
                    continue;
                }
                start = Some(i);
            }
            if col + cw > x + width {
                end = i;
                break;
            }
            (col, cols) = (col + cw, cols + cw);
        }
        let start = start.unwrap_or(line.len());
        let cut = cut.min(width);
        spaces(cut, base, emit);
        let shown = &line[start..end];
        let piece = Cut {
            text: shown,
            rest: &line.as_bytes()[start..],
        };
        overlay(piece, start as u32, hl, base, theme, emit);
        let mut rest = width.saturating_sub(cut + cols);
        // a changed line end, on the cell after the text (PGR-005)
        if let Some((_, t)) = hl.words.end()
            && end == line.len()
            && col >= x
            && rest > 0
        {
            emit.text(" ", base.patch(theme.emph(t)));
            rest -= 1;
        }
        spaces(rest, base, emit);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::highlight::Rule;

    fn overlaid(text: &str, from: u32, runs: &[Run]) -> Vec<String> {
        let mut out = Vec::new();
        let theme = Theme::builtin();
        let piece = Cut {
            text,
            rest: text.as_bytes(),
        };
        let hl = LineHl {
            runs,
            ..LineHl::default()
        };
        overlay(piece, from, hl, Style::new(), &theme, &mut |t: &str, _| {
            out.push(t.to_owned());
        });
        out
    }

    #[test]
    fn stripes_split_pieces_at_their_edges() {
        let bg = Style::new().bg(crate::style::Color::RED);
        let mut out = Vec::new();
        stripe_piece(
            "ab日cd",
            3,
            &(4..7),
            Style::new(),
            bg,
            &mut |t: &str, s| {
                out.push((t.to_owned(), s == bg));
            },
        );
        // columns: a=3 b=4 日=5-6 c=7 d=8
        let expected = [("a", false), ("b日", true), ("cd", false)];
        assert_eq!(out, expected.map(|(t, b)| (t.to_owned(), b)));
    }

    #[test]
    fn overlay_splits_at_runs() {
        let runs = [
            Run {
                end: 3,
                rule: Rule(0),
            },
            Run {
                end: 6,
                rule: Rule(Rule::NONE),
            },
            Run {
                end: 9,
                rule: Rule(1),
            },
        ];
        assert_eq!(overlaid("cdefgh", 2, &runs), ["c", "def", "gh"]);
        assert_eq!(overlaid("abc", 0, &[]), ["abc"]);
    }

    #[test]
    fn slices_cut_wide_characters_at_both_edges() {
        assert_eq!(slice("abcdef", 0, 2, 4), (0, "cd", 0));
        assert_eq!(
            slice("abcdef", 3, 2, 5),
            (0, "ab", 0),
            "a span starting inside"
        );
        assert_eq!(slice("ab", 0, 5, 9), (0, "", 0), "left of the window");
        assert_eq!(slice("ab", 9, 0, 5), (0, "", 0), "right of it");
        // 日 spans columns 2-3
        assert_eq!(slice("ab日c", 0, 3, 6), (1, "c", 0));
        assert_eq!(slice("ab日c", 0, 0, 3), (0, "ab", 1));
    }

    fn dropped(pieces: &[&str], left: bool) -> (bool, Vec<String>) {
        let mut v: Vec<_> = pieces
            .iter()
            .map(|p| (p.to_string(), Style::new()))
            .collect();
        let done = drop_column(&mut v, left);
        (done, v.into_iter().map(|(t, _)| t).collect())
    }

    #[test]
    fn dropping_a_column_for_a_clip_mark() {
        assert_eq!(
            dropped(&["ab", "cd"], true),
            (true, vec!["b".into(), "cd".into()])
        );
        assert_eq!(dropped(&["ab", "c"], false), (true, vec!["ab".into()]));
        assert_eq!(dropped(&["日x"], true), (true, vec![" x".into()]));
        assert_eq!(dropped(&[], false), (false, vec![]));
    }

    #[test]
    fn diagram_rows_show_through_the_window() {
        use crate::layout::{LayoutParams, layout};
        let md =
            "```mermaid\nsequenceDiagram\nAlpha->>Bravo: a fairly long message label here\n```\n";
        let doc = crate::doc::parse(md);
        let theme = Theme::builtin();
        let params = LayoutParams {
            width: 30,
            max_width: None,
            table_mode: Default::default(),
            code_wrap: true,
            code_labels: true,
            bare: false,
            line_numbers: Default::default(),
            glyphs_gen: theme.glyphs.generation(),
            properties: Default::default(),
            images: None,
        };
        let l = layout(&doc, &theme.glyphs, params);
        let paint = |code_x: LineCol| -> Vec<String> {
            let p = Painter {
                theme: &theme,
                layout: &l,
                highlights: &Highlights::default(),
                lexer: None,
                code_x,
                links: &[],
            };
            (0..l.row_count())
                .filter(|&r| matches!(l.row(r).kind, RowKind::Diagram { .. }))
                .map(|r| {
                    let mut s = String::new();
                    p.row(&l.reader().read(r), &mut |t: &str, _| s.push_str(t));
                    s
                })
                .collect()
        };
        let info = l.code[0];
        assert!(info.max_x() > 0, "{info:?}");
        for x in [0, 3, info.max_x(), 999] {
            for row in paint(x) {
                assert!(row.width() <= 30, "x={x}: {row:?}");
            }
        }
        let first = paint(0);
        assert!(
            first[0].ends_with('›') && !first[0].contains('‹'),
            "{first:?}"
        );
        let last = paint(info.max_x());
        assert!(last[0].contains('‹') && !last[0].ends_with('›'), "{last:?}");
    }

    fn window(line: &str, x: LineCol, width: u16) -> String {
        let mut out = String::new();
        let theme = Theme::builtin();
        let window = Window { x, width };
        window.paint(
            line,
            LineHl::default(),
            Style::new(),
            &theme,
            &mut |t: &str, _| {
                out.push_str(t);
            },
        );
        out
    }

    #[test]
    fn windows_slice_by_columns() {
        assert_eq!(window("abcdefgh", 0, 4), "abcd");
        assert_eq!(window("abcdefgh", 3, 4), "defg");
        assert_eq!(window("abcdefgh", 6, 4), "gh  ");
        assert_eq!(window("ab", 5, 3), "   ");
        // 日 spans columns 2-3, 本 4-5
        assert_eq!(window("ab日本c", 3, 3), " 本");
        assert_eq!(window("ab日本c", 0, 3), "ab ");
        assert_eq!(window("ab日本c", 1, 4), "b日 ");
    }
}
