//! The document viewport and the status bar. [`view`] is pure: it reads [`State`] and writes the
//! frame, touching only the rows on screen (ADR-05).

mod help;
mod outline;
mod paint;
mod picker;
mod save;
mod settings;

use std::ops::Range;

use crate::geom::Rect;
use crate::grid::Grid;
use crate::style::{Color, Modifier, Style};
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

use crate::app::{Document, ImageView, Input, Picking, Row, State};
use crate::git::{self, LineMarks};
use crate::images::{self, Entry};
use crate::layout::wrap::cut;
use crate::layout::{Hit, Layout, RowKind};
use crate::theme::{StyleKey, Theme};
use ada_hex::view::Bytes;

pub use help::max_scroll as help_max_scroll;
pub use paint::{Cut, Emit, Painter, span_style};
pub use picker::hit as picker_hit;
pub use settings::hit as settings_hit;

/// Paint the frame on `buf`, which is blank, as [`Screen::draw`](crate::grid::Screen::draw) hands
/// it over.
pub fn view(state: &State, buf: &mut Grid) {
    let area = buf.area();
    buf.fill(state.theme.style(StyleKey::Text));
    if area.height == 0 {
        return;
    }
    let doc_area = Rect {
        height: area.height - 1,
        ..area
    };
    let status_area = Rect {
        y: area.bottom() - 1,
        height: 1,
        ..area
    };
    // A kitty image is sent once, with the first cell it paints; a popup would paint over that
    // cell and lose it, and every later frame would show placeholders of an image the terminal
    // never had (IMG-011). Sixel would draw over the popup. So images wait for it to close, in
    // the image view as in a document.
    let popup = state.outline.is_some()
        || state.help.is_some()
        || state.save.is_some()
        || state.settings.is_some()
        || state.picker.is_some();
    if let Some(view) = &state.view {
        if !popup {
            image_view(buf, doc_area, state, view);
        }
    } else if let Some(doc) = &state.doc {
        let layout = &doc.layout;
        let painter = Painter {
            theme: &state.theme,
            layout,
            highlights: &state.highlights,
            lexer: state.lexer.as_ref(),
            code_x: state.code_x,
            links: &doc.links,
        };
        buf.set_scroll(doc_area, state.scroll);
        let lines = screen_rows(layout, state.scroll, doc_area);
        // the rows start right of the line numbers, and every column in them is relative to that
        let numbers = layout.numbers.min(doc_area.width);
        let rows_area = Rect {
            x: doc_area.x + numbers,
            width: doc_area.width - numbers,
            ..doc_area
        };
        // the grid is blank, and the text style is already over it
        let mut reader = layout.reader();
        for &(y, r) in &lines {
            if r < layout.row_count() {
                let row = reader.read(r);
                if numbers > 0 {
                    let mut x = doc_area.x;
                    painter.number(&row, &mut |text: &str, style| {
                        (x, _) = buf.set_stringn(x, y, text, usize::from(numbers), style);
                    });
                }
                painter.row_into(buf, rows_area.x, y, rows_area.right(), &row);
            }
        }
        overlays(buf, rows_area, state, doc, &lines);
        gutter(buf, rows_area, state, doc, &lines);
        picker::overlay(buf, rows_area, state, &lines);
        if !popup {
            block_images(buf, rows_area, state, doc);
        }
    }
    // the theme list opens over the settings
    settings::draw(buf, doc_area, state);
    if state.outline.is_some() {
        outline::draw(buf, doc_area, state);
    }
    picker::draw(buf, doc_area, state);
    help::draw(buf, doc_area, state);
    save::draw(buf, doc_area, state);
    status_bar(buf, status_area, state);
}

/// Which layout row each screen line of `area` shows: the rows from `scroll`, with the sticky
/// header of a table straddling the top drawn over the first lines.
fn screen_rows(layout: &Layout, scroll: u32, area: Rect) -> Vec<(u16, u32)> {
    let mut lines: Vec<(u16, u32)> = (area.y..area.bottom())
        .zip(scroll..layout.row_count())
        .collect();
    if let Some(header) = sticky_header(layout, scroll, u32::from(area.height)) {
        for (line, r) in lines.iter_mut().zip(header) {
            line.1 = r;
        }
    }
    lines
}

/// Block images over the rows reserved for them: the image once it has been encoded, a frame
/// until then. Rows outside the viewport are clipped, so scrolling costs no image work.
fn block_images(buf: &mut Grid, area: Rect, state: &State, doc: &Document) {
    let scroll = state.scroll;
    let on_screen = scroll..scroll + u32::from(area.height);
    for slot in doc
        .layout
        .images
        .iter()
        .filter(|s| s.overlaps(on_screen.clone()))
    {
        let y = i64::from(slot.row) - i64::from(scroll);
        let file = doc.images.get(slot.link as usize).and_then(Option::as_ref);
        let entry = file.and_then(|f| state.images.get(&f.key(slot.size)));
        let at = (slot.x, y as i32);
        match entry {
            Some(Entry::Ready(image)) => images::render(image, buf, area, at.0, at.1),
            Some(Entry::Failed(why)) => frame(buf, area, &state.theme, at, slot.size, why),
            _ => frame(buf, area, &state.theme, at, slot.size, ""),
        }
    }
}

/// The full-screen image view: the image centered in the document's area.
fn image_view(buf: &mut Grid, area: Rect, state: &State, view: &ImageView) {
    let Some(key) = state.view_key() else {
        return;
    };
    let entry = state.images.get(&key);
    let size = match entry {
        Some(Entry::Ready(image)) => image.size(),
        _ => key.size,
    };
    let x = area.width.saturating_sub(size.width) / 2;
    let y = i32::from(area.height.saturating_sub(size.height) / 2);
    match entry {
        Some(Entry::Ready(image)) => images::render(image, buf, area, x, y),
        Some(Entry::Failed(why)) => frame(buf, area, &state.theme, (x, y), size, why),
        _ => {
            let file = view.file.path.file_name().unwrap_or_default();
            let label = match &view.name {
                Some(name) => name.into(),
                None => file.to_string_lossy(),
            };
            frame(buf, area, &state.theme, (x, y), size, &label);
        }
    }
}

/// A frame where an image will be, with `label` in the middle, clipped to `area`.
fn frame(
    buf: &mut Grid,
    area: Rect,
    theme: &Theme,
    at: (u16, i32),
    size: crate::geom::Size,
    label: &str,
) {
    let (w, h) = (usize::from(size.width), i32::from(size.height));
    let x = area.x.saturating_add(at.0);
    if w < 2 || x >= area.right() {
        return;
    }
    let style = theme.style(StyleKey::ImageFrame);
    let inner = w - 2;
    let label = elide_end(label, inner.saturating_sub(2));
    let middle = (h - 1) / 2;
    for r in 0..h {
        let y = at.1 + r;
        if y < 0 || y >= i32::from(area.height) {
            continue;
        }
        let text = match r {
            _ if h == 1 => "─".repeat(w),
            0 => format!("┌{}┐", "─".repeat(inner)),
            r if r == h - 1 => format!("└{}┘", "─".repeat(inner)),
            r if r == middle && !label.is_empty() => {
                let pad = inner - label.width();
                let left = pad / 2;
                format!("│{}{label}{}│", " ".repeat(left), " ".repeat(pad - left))
            }
            _ => format!("│{}│", " ".repeat(inner)),
        };
        let max = usize::from(area.right() - x);
        buf.set_stringn(x, area.y + y as u16, &text, max, style);
    }
}

/// The git gutter, in the left margin column, so it costs no width and no relayout.
fn gutter(buf: &mut Grid, area: Rect, state: &State, doc: &Document, lines: &[(u16, u32)]) {
    let Some(marks) = doc.marks.as_ref().filter(|m| !m.is_empty()) else {
        return;
    };
    if doc.layout.margin == 0 || area.width == 0 {
        return;
    }
    let theme = &state.theme;
    for &(y, r) in lines {
        if let Some(mark) = marks.row_mark(&doc.layout, r) {
            let i = mark.index();
            let glyph = &theme.glyphs.gutter[i];
            if !glyph.is_empty() {
                buf.set_stringn(area.x, y, glyph, 1, theme.style(StyleKey::gutter(i)));
            }
        }
    }
}

/// The bytes of the item a view's link led to (ACT-006), among its digits and its characters: the
/// content tinted as a line a jump lands on is, and what is around it, its tag, its length and its
/// end mark, as selected text.
fn landed_bytes(
    buf: &mut Grid,
    area: Rect,
    state: &State,
    doc: &Document,
    lines: &[(u16, u32)],
    bytes: &Bytes,
) {
    let (theme, layout) = (&state.theme, &doc.layout);
    let Some(shown) = doc.doc.view.as_ref().and_then(|v| v.bytes) else {
        return;
    };
    let content = theme.style(StyleKey::Landed).bg;
    let around = theme.style(StyleKey::Selection).bg.or(content);
    let (from, [to, end]) = (bytes.content_start(), bytes.ends());
    let parts = [
        (bytes.start..from, around),
        (from..to, content),
        (to..end, around),
    ];
    let mut reader = layout.reader();
    for &(y, r) in lines {
        if r >= layout.row_count() {
            continue;
        }
        let read = reader.read(r);
        let (RowKind::Code { line, .. }, Some(seg)) = (read.row.kind, read.seg()) else {
            continue;
        };
        for (part, tint) in &parts {
            let columns = shown.columns(line, part.clone());
            for (start, end) in columns.into_iter().flatten() {
                // on this row of the line, whose text is a column a byte
                let (start, end) = (start.max(seg.start), end.min(seg.end));
                let Some(tint) = tint.filter(|_| start < end) else {
                    continue;
                };
                let col = |at: u32| seg.col.saturating_add((at - seg.start) as u16);
                let hit = Hit {
                    row: r,
                    cols: col(start)..col(end),
                    link: 0,
                    joined: false,
                    window: (!layout.params.code_wrap).then_some(seg.col),
                };
                let cols = layout.hit_cols(&hit, state.code_x);
                let x = area.x.saturating_add(cols.start);
                let right = area.x.saturating_add(cols.end).min(area.right());
                if x < right {
                    buf.set_style(Rect::new(x, y, right - x, 1), Style::new().bg(tint));
                }
            }
        }
    }
}

/// Where a jump landed, search matches, the focused link, the borders and header of the table the
/// column list is for, and the selection, patched over the painted rows (ADR-03).
fn overlays(buf: &mut Grid, area: Rect, state: &State, doc: &Document, lines: &[(u16, u32)]) {
    let theme = &state.theme;
    let layout = &doc.layout;
    let patch = |buf: &mut Grid, y: u16, cols: Range<u16>, key: StyleKey| {
        let x = area.x.saturating_add(cols.start);
        let right = area.x.saturating_add(cols.end).min(area.right());
        if x < right {
            let rect = Rect::new(x, y, right - x, 1);
            buf.set_style(rect, theme.styles[key as usize]);
        }
    };
    // where a jump landed: its rows on the page's background, and a code line on its block's,
    // under everything else, so a heading's bar or inline code keeps its own
    if let (Some(src), Some(tint)) = (state.landed, theme.style(StyleKey::Landed).bg) {
        let page = theme.style(StyleKey::Text).bg.unwrap_or(Color::RESET);
        let block = theme.style(StyleKey::CodeBlock).bg.unwrap_or(Color::RESET);
        for &(y, r) in lines {
            let Some(row) = layout.get_row(r).filter(|row| row.src == src) else {
                continue;
            };
            let line = Rect::new(area.x, y, area.width, 1);
            buf.recolor_bg(line, page, tint);
            if matches!(row.kind, RowKind::Code { .. }) {
                buf.recolor_bg(line, block, tint);
            }
        }
    }
    if let Some(bytes) = &state.landed_bytes {
        landed_bytes(buf, area, state, doc, lines, bytes);
    }
    // a link in code's lines, a diff's path or hunk (FEAT-029, FEAT-030), takes the link's look
    // once it leads to a file, over git's colors too (FEAT-032), and is no link until then; a
    // view's, on nearly all of its text, keep the colors of what they're on (ACT-006)
    if !doc.doc.code_links.is_empty() && !doc.is_view() {
        for &(y, r) in lines {
            let hits = layout.hits_on(r..r + 1);
            // looked up once a row: a whole file's row is told from its text (LAY-018)
            if hits.is_empty() || !matches!(layout.row(r).kind, RowKind::Code { .. }) {
                continue;
            }
            for hit in hits {
                if doc.shows(hit.link) {
                    patch(buf, y, layout.hit_cols(hit, state.code_x), StyleKey::Link);
                }
            }
        }
    }
    if let Some(search) = &state.search {
        for &(y, r) in lines {
            // looked up once a row, though a long line may have thousands of matches on it
            let mut kind = None;
            for cells in search.projection.on_rows(r..r + 1) {
                let key = if Some(cells.at) == search.current {
                    StyleKey::SearchCurrent
                } else if cells.hidden {
                    StyleKey::SearchMatchHidden
                } else {
                    StyleKey::SearchMatch
                };
                let cols = match (
                    cells.window,
                    *kind.get_or_insert_with(|| layout.row(r).kind),
                ) {
                    (Some(start), RowKind::Code { block, .. } | RowKind::Diagram { block, .. }) => {
                        let info = layout.code.get(block as usize).copied().unwrap_or_default();
                        let x = state.code_x.min(info.max_x());
                        let end = start + info.window;
                        let shift = |c: u16| c.saturating_sub(x).clamp(start, end);
                        shift(cells.cols.start)..shift(cells.cols.end)
                    }
                    _ => cells.cols.clone(),
                };
                patch(buf, y, cols, key);
            }
        }
    }
    if let Some(focus) = state.visible_focus() {
        for &(y, r) in lines {
            let hits = layout.hits_on(r..r + 1).iter();
            for hit in hits.filter(|h| h.link == focus) {
                patch(
                    buf,
                    y,
                    layout.hit_cols(hit, state.code_x),
                    StyleKey::LinkFocused,
                );
            }
        }
    }
    // so it's plain which table the column list sorts
    if let Some(table) = state
        .sorting()
        .and_then(|t| layout.tables.iter().find(|r| r.table == t))
    {
        for &(y, r) in lines.iter().filter(|(_, r)| table.rows.contains(r)) {
            let mut x = 0;
            for (_, span) in layout.spans(r as usize) {
                let cols = x..x + span.width;
                x = cols.end;
                if matches!(span.key, StyleKey::TableBorder | StyleKey::TableHeader) {
                    patch(buf, y, cols, StyleKey::SortTable);
                }
            }
        }
    }
    // the selection over everything; a theme without the slot shows it in reverse
    if let Some(sel) = &state.selection
        && let Some(view) = doc.built_select_view(state.code_x)
    {
        let picked = view.pick(sel);
        let style = match theme.styles[StyleKey::Selection as usize] {
            s if s == Style::default() => Style::new().add_modifier(Modifier::REVERSED),
            s => s,
        };
        for &(y, r) in lines {
            for (_, cols) in view.cells(&picked, r..r + 1) {
                let x = area.x.saturating_add(cols.start);
                let right = area.x.saturating_add(cols.end).min(area.right());
                if x < right {
                    buf.set_style(Rect::new(x, y, right - x, 1), style);
                }
            }
        }
    }
}

/// The header rows of the grid table straddling the top of a `height`-row viewport: its header
/// has scrolled off while body rows are still on screen below where the header will be drawn.
pub fn sticky_header(layout: &Layout, scroll: u32, height: u32) -> Option<Range<u32>> {
    let i = layout
        .grids
        .partition_point(|g| g.header.start < scroll)
        .checked_sub(1)?;
    let grid = &layout.grids[i];
    let len = grid.header.len() as u32;
    (scroll + len < grid.end && height > 2 * len).then(|| grid.header.clone())
}

/// Styled pieces of text, written left to right.
type Pieces = Vec<(String, Style)>;

/// Write `pieces` from `x`, within `max` columns. Returns where they end.
fn put(buf: &mut Grid, x: u16, y: u16, max: usize, pieces: &Pieces) -> u16 {
    let mut x = x;
    let end = x.saturating_add(max as u16);
    for (text, style) in pieces {
        if x >= end {
            break;
        }
        (x, _) = buf.set_stringn(x, y, text, usize::from(end - x), *style);
    }
    x
}

/// A popup's frame: `rect` cleared to the popup style inside a rounded border. Returns the
/// border's style.
fn popup_frame(buf: &mut Grid, rect: Rect, theme: &Theme) -> Style {
    for y in rect.top()..rect.bottom() {
        for x in rect.left()..rect.right() {
            buf[(x, y)].reset();
        }
    }
    buf.set_style(rect, theme.style(StyleKey::Popup));

    let border = theme.style(StyleKey::PopupBorder);
    let inner = usize::from(rect.width - 2);
    let (top, bottom) = (rect.top(), rect.bottom() - 1);
    buf.set_string(rect.x, top, format!("╭{}╮", "─".repeat(inner)), border);
    buf.set_string(rect.x, bottom, format!("╰{}╯", "─".repeat(inner)), border);
    for y in top + 1..bottom {
        buf.set_string(rect.x, y, "│", border);
        buf.set_string(rect.right() - 1, y, "│", border);
    }
    border
}

/// After the file name once the file changed on disk: ascii, so every font has it.
const CHANGED_MARK: &str = "* ";

fn status_bar(buf: &mut Grid, area: Rect, state: &State) {
    let theme = &state.theme;
    buf.set_style(area, theme.style(StyleKey::StatusBar));
    let width = usize::from(area.width);

    let mut right = String::new();
    if let Some(search) = &state.search {
        right.push_str(&format!(" {} ", search.counter()));
    }
    // lines that came in below while the view was elsewhere (FEAT-027)
    if state.below > 0 && state.view.is_none() {
        right.push_str(&format!(" +{} ↓ ", state.below));
    }
    let position = match (&state.view, &state.doc) {
        (Some(view), _) => format!("{}×{}", view.file.px.0, view.file.px.1),
        (None, Some(_)) => position(state),
        (None, None) => String::new(),
    };
    let pos_text = format!(" {position} ");
    let pos_width = (right.width() + pos_text.width()).min(width) as u16;
    let pos_x = area.right().saturating_sub(pos_width);
    put(
        buf,
        pos_x,
        area.y,
        usize::from(pos_width),
        &vec![
            (right, theme.style(StyleKey::StatusMessage)),
            (pos_text, theme.style(StyleKey::StatusPos)),
        ],
    );

    if let Some(prompt) = &state.prompt {
        let room = usize::from(pos_x - area.x);
        let style = theme.style(StyleKey::Prompt);
        let mut pieces = vec![("/".to_owned(), style)];
        pieces.extend(field(&prompt.input, room.saturating_sub(1), style));
        if let Some(e) = &prompt.error {
            pieces.push((format!("  {e}"), theme.style(StyleKey::PromptError)));
        }
        put(buf, area.x, area.y, room, &pieces);
        return;
    }

    let name = match (&state.view, &state.doc) {
        (Some(view), _) => match &view.name {
            Some(name) => name.clone(),
            None => view.file.path.display().to_string(),
        },
        (None, Some(doc)) => doc.source.name().into_owned(),
        (None, None) => String::new(),
    };
    let name = format!(" {} ", elide_start(&name, width / 2));
    let mut pieces = vec![(name, theme.style(StyleKey::StatusFile))];
    // changed on disk since it was read, with `live_reload = "notify"` (FEAT-014)
    if state.view.is_none() && (state.doc.as_ref()).is_some_and(|d| !d.changed.is_empty()) {
        pieces.push((
            CHANGED_MARK.to_owned(),
            theme.style(StyleKey::StatusChanged),
        ));
    }
    // whose change the gutter shows, when it's a commit's (ACT-004)
    let marks = state.doc.as_ref().and_then(|d| d.marks.as_ref());
    if state.view.is_none()
        && let Some(commit) = marks.and_then(LineMarks::commit)
    {
        pieces.push((
            format!("{}'s change ", git::short(commit)),
            theme.style(StyleKey::StatusFile),
        ));
    }
    let x = put(buf, area.x, area.y, usize::from(pos_x - area.x), &pieces);
    let room = usize::from(pos_x.saturating_sub(x)).saturating_sub(2);
    if room > 0 {
        put(buf, x + 1, area.y, room, &status_text(state, room));
    }
}

/// The middle of the status line: a message, a match in hidden text, the focused link, or the
/// heading path, in that order of precedence.
fn status_text(state: &State, room: usize) -> Pieces {
    let theme = &state.theme;
    if let Some(msg) = &state.status {
        return vec![(elide_start(msg, room), theme.style(StyleKey::StatusMessage))];
    }
    if state.help.is_some() {
        let hint = "any other key closes the help";
        return vec![(elide_end(hint, room), theme.style(StyleKey::StatusHeading))];
    }
    if let (Some(popup), None) = (&state.settings, &state.outline) {
        let hint = match popup.focused() {
            Row::Theme => "Enter lists the themes, previewing each",
            Row::Width => "type the width in columns; none is the terminal's",
            _ => "↑↓ move · Space or ←→ change",
        };
        return vec![(elide_end(hint, room), theme.style(StyleKey::StatusHeading))];
    }
    let hint = match state.picking() {
        Picking::Closed => None,
        Picking::Labels => Some("type a label · Esc closes"),
        Picking::Menu => Some("↑↓ move · Enter picks · Esc closes"),
    };
    if let Some(hint) = hint {
        return vec![(elide_end(hint, room), theme.style(StyleKey::StatusHeading))];
    }
    if state.view.is_some() {
        let hint = "Esc closes · Enter opens it in the system viewer";
        return vec![(elide_end(hint, room), theme.style(StyleKey::StatusHeading))];
    }
    if let Some((kind, text, range)) = state.hidden_match() {
        let label = format!("{kind} → ");
        let base = theme.style(StyleKey::StatusLink);
        let hit = base.patch(theme.styles[StyleKey::SearchCurrent as usize]);
        let [before, matched, after] =
            elide_around(text, range, room.saturating_sub(label.width()));
        return vec![(label, base), (before, base), (matched, hit), (after, base)];
    }
    if let Some(target) = state.focus_text() {
        let text = format!("→ {target}");
        return vec![(elide_start(&text, room), theme.style(StyleKey::StatusLink))];
    }
    match &state.doc {
        Some(doc) => {
            let path = heading_path(doc, state.scroll).join(" › ");
            vec![(
                elide_start(&path, room),
                theme.style(StyleKey::StatusHeading),
            )]
        }
        None => Vec::new(),
    }
}

/// `text` split around `range` and elided to `max` columns, keeping the match in view.
fn elide_around(text: &str, range: Range<usize>, max: usize) -> [String; 3] {
    let (Some(before), Some(matched), Some(after)) = (
        text.get(..range.start),
        text.get(range.clone()),
        text.get(range.end..),
    ) else {
        return [elide_start(text, max), String::new(), String::new()];
    };
    if text.width() <= max {
        return [before.to_owned(), matched.to_owned(), after.to_owned()];
    }
    let matched = elide_end(matched, max);
    let left = max.saturating_sub(matched.width());
    let before_room = (left / 2).max(left.saturating_sub(after.width()));
    let before = elide_start(before, before_room);
    let after = elide_end(after, left.saturating_sub(before.width()));
    [before, matched, after]
}

/// Keep the start of `s` within `max` columns.
fn elide_end(s: &str, max: usize) -> String {
    if s.width() <= max {
        return s.to_owned();
    }
    if max == 0 {
        return String::new();
    }
    format!("{}…", cut(s, max - 1))
}

/// `Top`, `Bot`, `All` or a percentage, like less and vim.
fn position(state: &State) -> String {
    let rows = state.doc.as_ref().map_or(0, |d| d.layout.row_count());
    let max = state.max_scroll();
    // following the input as it grows (FEAT-027), as `tail -f`
    if state.following {
        "Tail".to_owned()
    } else if rows <= state.viewport_height() {
        "All".to_owned()
    } else if state.scroll == 0 {
        "Top".to_owned()
    } else if state.scroll >= max {
        "Bot".to_owned()
    } else {
        let seen = u64::from(state.scroll + state.viewport_height());
        format!("{}%", seen * 100 / u64::from(rows))
    }
}

/// The headings enclosing row `top`, outermost first.
pub fn heading_path(doc: &Document, top: u32) -> Vec<&str> {
    // a note without an H1 is headed by its properties' title (ADR-46)
    let title = doc.title();
    let mut stack: Vec<(u8, u32)> = Vec::new();
    for h in doc.layout.headings.iter().take_while(|h| h.row <= top) {
        while stack.last().is_some_and(|&(level, _)| level >= h.level) {
            stack.pop();
        }
        stack.push((h.level, h.anchor));
    }
    let headings = stack
        .iter()
        .filter_map(|&(_, a)| doc.doc.anchors.get(a as usize))
        .map(|a| &*a.text);
    title.into_iter().chain(headings).collect()
}

/// Keep the end of `s`, which is the interesting part of a path, within `max` columns.
/// A text field in `room` columns, in `style`, its cursor a block over the character under it
/// (a blank at the end), so the text keeps its spacing: a bar between characters reads as a
/// space. When the cursor would pass the right edge, the start gives way to an `…` (FEAT-018).
/// Past the cursor, the caller cuts.
fn field(input: &Input, room: usize, style: Style) -> Pieces {
    let (before, after) = input.split();
    let at = after.graphemes(true).next().unwrap_or(" ");
    let rest = after.get(at.len()..).unwrap_or("");
    let before = elide_start(before, room.saturating_sub(at.width().max(1)));
    vec![
        (before, style),
        (at.to_owned(), style.add_modifier(Modifier::REVERSED)),
        (rest.to_owned(), style),
    ]
}

fn elide_start(s: &str, max: usize) -> String {
    if s.width() <= max {
        return s.to_owned();
    }
    if max == 0 {
        return String::new();
    }
    let mut used = 1;
    let mut start = s.len();
    for (i, c) in s.char_indices().rev() {
        used += c.width().unwrap_or(0);
        if used > max {
            break;
        }
        start = i;
    }
    format!("…{}", &s[start..])
}

#[cfg(test)]
mod tests {
    use super::*;

    use crate::layout::{self, LayoutParams};
    use crate::theme::Theme;

    #[test]
    fn sticky_header_while_the_body_is_on_screen() {
        let mut md = String::from("intro\n\n| a | b |\n|---|---|\n");
        for i in 0..20 {
            md.push_str(&format!("| {i} | x |\n"));
        }
        let doc = crate::doc::parse(&md);
        let params = LayoutParams {
            width: 40,
            max_width: None,
            table_mode: Default::default(),
            code_wrap: true,
            code_labels: true,
            bare: false,
            line_numbers: Default::default(),
            glyphs_gen: 0,
            properties: Default::default(),
            images: None,
        };
        let l = layout::layout(&doc, &Theme::builtin().glyphs, params);
        // intro, blank, top border, header (row 3), separator, 20 body rows (5..25), bottom border.
        let g = &l.grids[0];
        assert_eq!((g.header.clone(), g.end), (3..5, 25));
        let sticky = |scroll| sticky_header(&l, scroll, 10);
        assert_eq!(sticky(0), None);
        assert_eq!(sticky(3), None, "the header is on screen");
        assert_eq!(sticky(4), Some(3..5));
        assert_eq!(sticky(22), Some(3..5), "one body row left under the header");
        assert_eq!(sticky(23), None);
        assert_eq!(sticky_header(&l, 10, 4), None, "the viewport is too short");
    }

    /// A sequence diagram's participants stay on screen like a table's header (ADR-35).
    #[test]
    fn sequence_participants_are_a_sticky_header() {
        let mut md = String::from("intro\n\n```mermaid\nsequenceDiagram\n");
        for i in 0..20 {
            md.push_str(&format!("A->>B: message {i}\n"));
        }
        md.push_str("```\n");
        let doc = crate::doc::parse(&md);
        let params = LayoutParams {
            width: 40,
            max_width: None,
            table_mode: Default::default(),
            code_wrap: true,
            code_labels: true,
            bare: false,
            line_numbers: Default::default(),
            glyphs_gen: 0,
            properties: Default::default(),
            images: None,
        };
        let l = layout::layout(&doc, &Theme::builtin().glyphs, params);
        // intro, blank, then the boxes (rows 2..5) over 20 messages of two rows each
        let g = &l.grids[0];
        assert_eq!(g.header, 2..5);
        let sticky = |scroll| sticky_header(&l, scroll, 10);
        assert_eq!(sticky(2), None, "the participants are on screen");
        assert_eq!(sticky(20), Some(2..5));
        assert_eq!(sticky(g.end - 3), None, "past the diagram");
    }

    #[test]
    fn the_table_being_sorted_takes_the_sort_table_color() {
        use crate::app::{Computed, Config, Dir, Msg, Size, update};

        let table = "| Name | Size |\n|---|--:|\n| beta | 10 |\n| alpha | 9 |\n";
        let mut state = State::new(Theme::builtin(), Config::default());
        update(
            &mut state,
            Msg::Init {
                size: Size { w: 60, h: 30 },
            },
        );
        let text = format!("{table}\ngap\n\n{table}");
        update(
            &mut state,
            Msg::DocLoaded {
                path: "t.md".into(),
                mtime: None,
                text: text.into(),
                vault: crate::doc::Vault::None,
                embeds: Default::default(),
                doc: Computed(None),
            },
        );
        let border = |state: &State| {
            let mut grid = Grid::empty(Rect::new(0, 0, 60, 30));
            view(state, &mut grid);
            // each table's top-left corner
            let corners: Vec<_> = (0..30)
                .flat_map(|y| (0..60).map(move |x| (x, y)))
                .filter(|&(x, y)| grid.symbol((x, y)) == "╭" && x < 5)
                .map(|(x, y)| grid[(x, y)].fg())
                .collect();
            corners
        };
        let theme = &state.theme;
        let (plain, lit) = (
            theme.styles[StyleKey::TableBorder as usize].fg.unwrap(),
            theme.styles[StyleKey::SortTable as usize].fg.unwrap(),
        );
        assert_eq!(border(&state), [plain, plain]);
        update(&mut state, Msg::SortOpen);
        assert_eq!(border(&state), [lit, plain]);
        update(&mut state, Msg::SortTable { dir: Dir::Next });
        assert_eq!(border(&state), [plain, lit]);
    }

    /// Past `u16::MAX` headings, or a heading that many columns wide, the popup's size saturates.
    #[test]
    fn the_outline_of_more_headings_than_u16_holds() {
        use crate::app::{Computed, Config, Msg, Size, update};

        let open = |text: String| {
            let mut state = State::new(Theme::builtin(), Config::default());
            update(
                &mut state,
                Msg::Init {
                    size: Size { w: 60, h: 30 },
                },
            );
            update(
                &mut state,
                Msg::DocLoaded {
                    path: "t.md".into(),
                    mtime: None,
                    text: text.into(),
                    vault: crate::doc::Vault::None,
                    embeds: Default::default(),
                    doc: Computed(None),
                },
            );
            update(&mut state, Msg::OpenOutline);
            let mut grid = Grid::empty(Rect::new(0, 0, 60, 30));
            view(&state, &mut grid);
            (0..30)
                .map(|y| (0..60).map(|x| grid.symbol((x, y))).collect::<String>())
                .collect::<Vec<_>>()
                .join("\n")
        };
        let many = "# h\n\n".repeat(usize::from(u16::MAX) - 2);
        assert!(open(many).contains(" outline 1/65533 "));
        let wide = format!("# {}\n", "x".repeat(usize::from(u16::MAX) - 3));
        assert!(open(wide).contains(" outline 1/1 "));
    }

    #[test]
    fn eliding() {
        assert_eq!(elide_start("abcdef", 6), "abcdef");
        assert_eq!(elide_start("abcdef", 4), "…def");
        assert_eq!(elide_start("abcdef", 0), "");
        assert_eq!(elide_end("abcdef", 4), "abc…");
        let around = |max| elide_around("../30-resources/ratatui/README.md", 24..30, max).join("|");
        assert_eq!(around(80), "../30-resources/ratatui/|README|.md");
        assert_eq!(around(16), "…tatui/|README|.md");
        assert_eq!(around(4), "|REA…|");
    }

    #[test]
    fn a_long_field_keeps_its_cursor_in_view() {
        let field = |text: &str, cursor, room| {
            let input = Input::new(text.into(), crate::app::Cursor(cursor));
            let style = Style::default();
            let pieces = field(&input, room, style);
            let block = style.add_modifier(Modifier::REVERSED);
            assert_eq!(
                pieces.iter().map(|p| p.1).collect::<Vec<_>>(),
                [style, block, style]
            );
            pieces
                .into_iter()
                .map(|p| p.0)
                .collect::<Vec<_>>()
                .join("|")
        };
        // the cursor on the character it is before, which keeps its column
        assert_eq!(field("abcdefgh", 3, 20), "abc|d|efgh");
        // the end in 6 columns: a blank to type into, and the start gives way
        assert_eq!(field("abcdefgh", 8, 6), "…efgh| |");
        // the start: the rest is the caller's to cut
        assert_eq!(field("abcdefgh", 0, 6), "|a|bcdefgh");
        assert_eq!(field("abcdefgh", 5, 4), "…de|f|gh");
        // a wide character under the cursor takes its two columns from the room
        assert_eq!(field("abcd漢", 4, 5), "…cd|漢|");
    }
}
