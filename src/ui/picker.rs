//! The picker (ACT-002): the labels over the targets on screen, the rest dimmed, and the menu of what
//! can be done with the one picked, under where it starts, with the target it is for lit.

use std::ops::Range;

use crate::app::{Menu, Picker, State, Target};
use crate::geom::{Rect, cells};
use crate::grid::Grid;
use crate::order;
use crate::style::{Modifier, Style};
use crate::theme::{StyleKey, Theme};
use unicode_width::UnicodeWidthStr;

use super::{elide_end, popup_frame};

/// The targets on screen, in `area`, the rows' (right of the line numbers): `lines` says which layout
/// row each screen line shows.
pub fn overlay(buf: &mut Grid, area: Rect, state: &State, lines: &[(u16, u32)]) {
    let Some(picker) = &state.picker else {
        return;
    };
    let theme = &state.theme;
    if let Some(menu) = &picker.menu {
        let picked = menu.choices.get(menu.selected).map(|c| c.target);
        if let Some(target) = picked.and_then(|t| picker.targets.get(t)) {
            let style = lit(theme, StyleKey::Selection);
            for (y, cols) in on_lines(target, lines) {
                patch(buf, area, y, cols, style);
            }
        }
        return;
    }
    // those the letters typed may still lead to stay as they are, under their labels
    let left = |t: &&Target| t.label.starts_with(&picker.typed);
    dim(buf, area, picker.targets.iter().filter(left), lines);
    let style = lit(theme, StyleKey::SearchCurrent).add_modifier(Modifier::BOLD);
    for target in picker.targets.iter().filter(left) {
        if let Some((y, cols)) = on_lines(target, lines).next() {
            let label = &target.label[picker.typed.len()..];
            let x = area.x.saturating_add(cols.start);
            let x = x.min(area.right().saturating_sub(label.len() as u16));
            if x >= area.x && x < area.right() {
                buf.set_stringn(x, y, label, usize::from(area.right() - x), style);
            }
        }
    }
}

/// The style of `key`, or reversed in a theme without it, as the selection is.
fn lit(theme: &Theme, key: StyleKey) -> Style {
    match theme.styles[key as usize] {
        s if s == Style::default() => Style::new().add_modifier(Modifier::REVERSED),
        s => s,
    }
}

/// The screen lines `target` shows on, each with its columns.
fn on_lines<'a>(
    target: &'a Target,
    lines: &'a [(u16, u32)],
) -> impl Iterator<Item = (u16, Range<u16>)> + 'a {
    target.cells.iter().filter_map(|(row, cols)| {
        let (y, _) = lines.iter().find(|(_, r)| r == row)?;
        Some((*y, cols.clone()))
    })
}

fn patch(buf: &mut Grid, area: Rect, y: u16, cols: Range<u16>, style: Style) {
    let x = area.x.saturating_add(cols.start);
    let right = area.x.saturating_add(cols.end).min(area.right());
    if x < right {
        buf.set_style(Rect::new(x, y, right - x, 1), style);
    }
}

/// Dim `area` but for the cells `targets` show on.
fn dim<'a>(
    buf: &mut Grid,
    area: Rect,
    targets: impl Iterator<Item = &'a Target>,
    lines: &[(u16, u32)],
) {
    let mut kept: Vec<(u16, Range<u16>)> = targets.flat_map(|t| on_lines(t, lines)).collect();
    order::by_key(&mut kept, |(y, cols)| {
        order::pair(usize::from(*y), usize::from(cols.start))
    });
    let style = Style::new().add_modifier(Modifier::DIM);
    let mut kept = kept.into_iter().peekable();
    for y in area.y..area.bottom() {
        let mut from = 0;
        while let Some((_, cols)) = kept.next_if(|(at, _)| *at == y) {
            patch(buf, area, y, from..cols.start, style);
            from = from.max(cols.end);
        }
        patch(buf, area, y, from..area.width, style);
    }
}

/// A line of the menu: what a target is, or what can be done with it, an index into
/// [`Menu::choices`].
enum Line {
    Title(String),
    Choice(usize),
}

fn menu_lines(picker: &Picker, menu: &Menu) -> Vec<Line> {
    let mut lines = Vec::new();
    let mut last = None;
    for (i, choice) in menu.choices.iter().enumerate() {
        if last.replace(choice.target) != Some(choice.target)
            && let Some(target) = picker.targets.get(choice.target)
        {
            lines.push(Line::Title(target.title()));
        }
        lines.push(Line::Choice(i));
    }
    lines
}

/// Where the menu is, and its lines on screen: under the cell it opened for, or above it where
/// there is no room.
fn frame(state: &State, area: Rect) -> Option<(Rect, Vec<Line>)> {
    let picker = state.picker.as_ref()?;
    let menu = picker.menu.as_ref()?;
    let mut lines = menu_lines(picker, menu);
    let widest = lines.iter().map(|line| match line {
        Line::Title(title) => title.width() + 2,
        Line::Choice(i) => menu.choices[*i].label().width() + 3,
    });
    let width = cells(widest.max()? + 2).min(area.width);
    let height = cells(lines.len() + 2).min(area.height);
    if width < 8 || height < 3 {
        return None;
    }
    let under = area.y + menu.at.1 + 1;
    let y = match under + height <= area.bottom() {
        true => under,
        false => (menu.at.1.checked_sub(height)).map_or(area.bottom() - height, |y| area.y + y),
    };
    let rect = Rect {
        x: menu.at.0.min(area.right() - width).max(area.x),
        y,
        width,
        height,
    };
    // the selected one stays in view
    let shown = usize::from(height - 2);
    let at = lines
        .iter()
        .position(|l| matches!(l, Line::Choice(i) if *i == menu.selected));
    lines.drain(..at.map_or(0, |at| (at + 1).saturating_sub(shown)));
    lines.truncate(shown);
    Some((rect, lines))
}

pub fn draw(buf: &mut Grid, area: Rect, state: &State) {
    let Some((rect, lines)) = frame(state, area) else {
        return;
    };
    let Some(menu) = state.picker.as_ref().and_then(|p| p.menu.as_ref()) else {
        return;
    };
    let theme = &state.theme;
    popup_frame(buf, rect, theme);
    let inner = usize::from(rect.width - 2);
    for (y, line) in (rect.y + 1..rect.bottom() - 1).zip(lines) {
        let (text, key) = match line {
            Line::Title(title) => (format!(" {title}"), StyleKey::PopupTitle),
            Line::Choice(i) => {
                let key = match i == menu.selected {
                    true => StyleKey::PopupSelected,
                    false => StyleKey::Popup,
                };
                (format!("  {}", menu.choices[i].label()), key)
            }
        };
        let text = elide_end(&text, inner);
        buf.set_stringn(
            rect.x + 1,
            y,
            format!("{text:<inner$}"),
            inner,
            theme.style(key),
        );
    }
}

/// What the screen's cell `col`, `row` shows of the menu: an action, or its frame or a title; or
/// `None`, off it.
pub fn hit(state: &State, col: u16, row: u16) -> Option<Option<usize>> {
    let area = Rect::new(0, 0, state.size.w, state.size.h.saturating_sub(1));
    let (rect, lines) = frame(state, area)?;
    if !(rect.x..rect.right()).contains(&col) || !(rect.y..rect.bottom()).contains(&row) {
        return None;
    }
    let inside = col > rect.x && col + 1 < rect.right();
    let line = (row - rect.y).checked_sub(1).filter(|_| inside);
    Some(match line.and_then(|i| lines.get(usize::from(i))) {
        Some(Line::Choice(i)) => Some(*i),
        _ => None,
    })
}
