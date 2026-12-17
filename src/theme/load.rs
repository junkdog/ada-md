//! Theme TOML → [`Theme`], walked by hand from `DeTable` without serde (ADR-08). Spans make errors
//! precise; unknown keys are warnings so newer themes still load in older ada.

use std::borrow::Cow;
use std::fs;
use std::ops::Range;
use std::path::PathBuf;

use crate::style::{Color, Modifier, Style};
use toml::de::{DeTable, DeValue};

use super::{DiagramLines, Str, StyleKey, TableBorder, Theme, compiled};
use crate::doc::{CalloutKind, Task};
use crate::toml_walk::{self, Cx, Value, entry};

/// Built-in themes, `(name, toml)`. The first one is the default.
pub const BUILTIN: &[(&str, &str)] = &[
    ("gruvbox-dark", include_str!("builtin/gruvbox-dark.toml")),
    ("gruvbox-light", include_str!("builtin/gruvbox-light.toml")),
    (
        "catppuccin-mocha",
        include_str!("builtin/catppuccin-mocha.toml"),
    ),
    (
        "catppuccin-macchiato",
        include_str!("builtin/catppuccin-macchiato.toml"),
    ),
    (
        "catppuccin-frappe",
        include_str!("builtin/catppuccin-frappe.toml"),
    ),
    (
        "catppuccin-latte",
        include_str!("builtin/catppuccin-latte.toml"),
    ),
    (
        "tokyonight-night",
        include_str!("builtin/tokyonight-night.toml"),
    ),
    (
        "tokyonight-storm",
        include_str!("builtin/tokyonight-storm.toml"),
    ),
    (
        "tokyonight-moon",
        include_str!("builtin/tokyonight-moon.toml"),
    ),
    (
        "tokyonight-day",
        include_str!("builtin/tokyonight-day.toml"),
    ),
    ("rose-pine", include_str!("builtin/rose-pine.toml")),
    (
        "rose-pine-moon",
        include_str!("builtin/rose-pine-moon.toml"),
    ),
    (
        "rose-pine-dawn",
        include_str!("builtin/rose-pine-dawn.toml"),
    ),
    ("dracula", include_str!("builtin/dracula.toml")),
];

const MAX_EXTENDS_DEPTH: u32 = 8;

/// Resolve `--theme NAME`: a path, then `$XDG_CONFIG_HOME/ada/themes/NAME.toml`, then the
/// built-ins. Returns the theme and any warnings.
/// The theme is named after how it was asked for: `T` and the status line show that name.
pub fn load(name: Option<&str>) -> Result<(Theme, Vec<String>), String> {
    let mut warnings = Vec::new();
    let name = name.unwrap_or(BUILTIN[0].0);
    let mut theme = resolve(name, &mut warnings, 0)?;
    theme.name = lookup_name(name);
    theme.path = is_path(name).then(|| name.to_owned());
    Ok((theme, warnings))
}

/// Whether a theme is asked for by its path rather than by name.
fn is_path(name: &str) -> bool {
    name.ends_with(".toml") || name.contains('/')
}

/// `--theme ~/x/mine.toml` is the theme `mine`.
fn lookup_name(name: &str) -> String {
    if is_path(name) {
        let path = std::path::Path::new(name);
        return path
            .file_stem()
            .map_or_else(|| name.to_owned(), |s| s.to_string_lossy().into_owned());
    }
    name.to_owned()
}

/// The user's themes directory by name, for `T`: every theme in it but `current`, which `T`
/// lists as it is. Themes that don't load are left out, with a warning. The built-ins join them
/// when `T` first opens ([`Theme::with_builtins`]), so startup parses none of them (O-42).
pub fn load_user(current: &Theme) -> (Vec<Theme>, Vec<String>) {
    let mut warnings = Vec::new();
    let mut themes = Vec::new();
    let Some(entries) = themes_dir().and_then(|dir| fs::read_dir(dir).ok()) else {
        return (themes, warnings);
    };
    let mut names: Vec<String> = entries
        .filter_map(Result::ok)
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|e| e == "toml"))
        .filter_map(|p| Some(p.file_stem()?.to_string_lossy().into_owned()))
        .filter(|n| *n != current.name)
        .collect();
    names.sort();
    for name in names {
        let mut w = Vec::new();
        match resolve(&name, &mut w, 0) {
            Ok(mut theme) => {
                theme.name = name;
                themes.push(theme);
            }
            Err(e) => warnings.push(e),
        }
    }
    (themes, warnings)
}

fn resolve(name: &str, warnings: &mut Vec<String>, depth: u32) -> Result<Theme, String> {
    if depth > MAX_EXTENDS_DEPTH {
        return Err(format!("theme \"{name}\": the `extends` chain is too deep"));
    }
    let (file, text) = find(name)?;
    // a dark built-in is compiled in, its TOML parsed only by the test that checks it (PRN-008)
    let compiled = file.strip_prefix("builtin:").and_then(match depth {
        0 => compiled::whole,
        _ => compiled::base,
    });
    match compiled {
        Some(theme) => Ok(theme),
        None => load_str(&file, &text, warnings, depth),
    }
}

/// A built-in theme by its name in [`BUILTIN`] and its TOML, as [`load`] gives it.
pub(crate) fn builtin(name: &str, text: &str) -> Theme {
    compiled::whole(name).unwrap_or_else(|| {
        load_str(&format!("builtin:{name}"), text, &mut Vec::new(), 0)
            .expect("the built-in themes are valid")
    })
}

fn find(name: &str) -> Result<(String, Cow<'static, str>), String> {
    let read = |path: PathBuf| {
        fs::read_to_string(&path)
            .map(|text| (path.display().to_string(), Cow::Owned(text)))
            .map_err(|e| format!("{}: {e}", path.display()))
    };
    if is_path(name) {
        return read(PathBuf::from(name));
    }
    if let Some(dir) = themes_dir() {
        let path = dir.join(format!("{name}.toml"));
        if path.is_file() {
            return read(path);
        }
    }
    BUILTIN
        .iter()
        .find(|(n, _)| *n == name)
        .map(|(n, text)| (format!("builtin:{n}"), Cow::Borrowed(*text)))
        .ok_or_else(|| format!("unknown theme \"{name}\""))
}

pub(crate) fn themes_dir() -> Option<PathBuf> {
    Some(toml_walk::config_dir()?.join("themes"))
}

/// Load a theme from TOML text. `file` names it in messages; `depth` guards `extends` cycles.
pub fn load_str(
    file: &str,
    text: &str,
    warnings: &mut Vec<String>,
    depth: u32,
) -> Result<Theme, String> {
    let mut theme = of_text(file, text, warnings, depth)?;
    if depth == 0 {
        theme.derive();
    }
    Ok(theme)
}

/// [`load_str`] without the passes a whole theme takes ([`Theme::derive`]): what an `extends`
/// builds on, and what a compiled built-in holds.
pub(crate) fn of_text(
    file: &str,
    text: &str,
    warnings: &mut Vec<String>,
    depth: u32,
) -> Result<Theme, String> {
    let root = toml_walk::parse(file, text)?;
    let root = root.get_ref();
    let mut cx = Cx {
        file,
        text,
        warnings,
    };
    let mut theme = match entry(root, "extends") {
        Some(base) => {
            let base = cx.string(base)?;
            resolve(base, cx.warnings, depth + 1)?
        }
        None => Theme::empty(),
    };
    apply(&mut theme, root, &mut cx)?;
    Ok(theme)
}

fn apply(theme: &mut Theme, root: &DeTable<'_>, cx: &mut Cx<'_>) -> Result<(), String> {
    // The palette comes first: every color below may refer to it.
    if let Some(palette) = entry(root, "palette") {
        for (k, v) in cx.table(palette)? {
            let color = color(cx, &theme.palette, v)?;
            let name = k.get_ref().as_ref();
            match theme.palette.iter_mut().find(|(n, _)| n == name) {
                Some(slot) => slot.1 = color,
                None => theme.palette.push((name.to_owned().into(), color)),
            }
        }
    }
    for (k, v) in root {
        match k.get_ref().as_ref() {
            "name" => theme.name = cx.string(v)?.to_owned(),
            "extends" | "palette" => {}
            "glyphs" => glyphs(theme, v, cx)?,
            "syntax" => syntax(theme, v, cx)?,
            section @ ("document" | "heading" | "inline" | "block" | "gutter" | "ui") => {
                styles(theme, section, v, cx)?;
            }
            other => cx.warn(k.span(), format_args!("unknown key \"{other}\"")),
        }
    }
    Ok(())
}

fn styles(theme: &mut Theme, path: &str, v: &Value<'_>, cx: &mut Cx<'_>) -> Result<(), String> {
    if let Some(&key) = StyleKey::ALL.iter().find(|k| k.path() == path) {
        return style_entry(theme, key, v, cx);
    }
    for (k, v) in cx.table(v)? {
        let sub = format!("{path}.{}", k.get_ref());
        let nested = format!("{sub}.");
        if StyleKey::ALL
            .iter()
            .any(|key| key.path() == sub || key.path().starts_with(&nested))
        {
            styles(theme, &sub, v, cx)?;
        } else {
            cx.warn(k.span(), format_args!("unknown style \"{sub}\""));
        }
    }
    Ok(())
}

fn style_entry(
    theme: &mut Theme,
    key: StyleKey,
    v: &Value<'_>,
    cx: &mut Cx<'_>,
) -> Result<(), String> {
    let (style, extras) = parse_style(&theme.palette, v, cx)?;
    let slot = &mut theme.styles[key as usize];
    *slot = slot.patch(style);
    for (name, span, value) in extras {
        let g = &mut theme.glyphs;
        match (name, key.heading_level(), key.gutter_index()) {
            ("margin", ..) if key == StyleKey::Text => g.margin = cx.u16(value)?,
            ("prefix", Some(level), _) => g.heading[level].0 = text(cx, value)?,
            ("suffix", Some(level), _) => g.heading[level].1 = text(cx, value)?,
            ("pad", ..) if key == StyleKey::CodeInline => g.code_pad = cx.u16(value)?,
            ("glyph", _, Some(i)) => g.gutter[i] = cx.glyph(value)?.into(),
            _ => cx.warn(
                span,
                format_args!("unknown field \"{name}\" in {}", key.path()),
            ),
        }
    }
    Ok(())
}

type Extras<'v, 'i> = Vec<(&'v str, Range<usize>, &'v Value<'i>)>;

/// The style fields of a table, plus the fields that aren't style fields.
fn parse_style<'v, 'i>(
    palette: &[(Str, Color)],
    v: &'v Value<'i>,
    cx: &Cx<'_>,
) -> Result<(Style, Extras<'v, 'i>), String> {
    let mut style = Style::new();
    let mut extras = Vec::new();
    for (k, v) in cx.table(v)? {
        let name: &str = k.get_ref();
        style = match name {
            "fg" => style.fg(color(cx, palette, v)?),
            "bg" => style.bg(color(cx, palette, v)?),
            "underline_color" => style.underline_color(color(cx, palette, v)?),
            "bold" => modifier(style, Modifier::BOLD, cx.bool(v)?),
            "italic" => modifier(style, Modifier::ITALIC, cx.bool(v)?),
            "underline" => modifier(style, Modifier::UNDERLINED, cx.bool(v)?),
            "crossed_out" => modifier(style, Modifier::CROSSED_OUT, cx.bool(v)?),
            "dim" => modifier(style, Modifier::DIM, cx.bool(v)?),
            "reversed" => modifier(style, Modifier::REVERSED, cx.bool(v)?),
            _ => {
                extras.push((name, k.span(), v));
                style
            }
        };
    }
    Ok((style, extras))
}

fn modifier(style: Style, m: Modifier, on: bool) -> Style {
    if on {
        style.add_modifier(m)
    } else {
        style.remove_modifier(m)
    }
}

/// A string of the theme's own.
fn text(cx: &Cx<'_>, v: &Value<'_>) -> Result<Str, String> {
    Ok(cx.string(v)?.to_owned().into())
}

/// An array of them.
fn texts(cx: &Cx<'_>, v: &Value<'_>) -> Result<Vec<Str>, String> {
    Ok(cx.strings(v)?.into_iter().map(Str::Owned).collect())
}

fn glyphs(theme: &mut Theme, v: &Value<'_>, cx: &mut Cx<'_>) -> Result<(), String> {
    for (k, v) in cx.table(v)? {
        let g = &mut theme.glyphs;
        match k.get_ref().as_ref() {
            "bullets" => {
                let bullets = texts(cx, v)?;
                if bullets.is_empty() {
                    return Err(cx.at(v.span(), "bullets must not be empty"));
                }
                g.bullets = bullets;
            }
            "quote_bar" => g.quote_bar = text(cx, v)?,
            "rule" => g.rule = cx.glyph(v)?.into(),
            "table_border" => {
                g.table_border = match cx.string(v)? {
                    "rounded" => TableBorder::Rounded,
                    "ascii" => TableBorder::Ascii,
                    "none" => TableBorder::None,
                    other => {
                        return Err(cx.at(
                            v.span(),
                            format_args!(
                                "unknown table border \"{other}\" (rounded, ascii or none)"
                            ),
                        ));
                    }
                };
            }
            "diagram_lines" => {
                let name = cx.string(v)?;
                match DiagramLines::ALL.into_iter().find(|l| l.name() == name) {
                    Some(lines) => g.diagram_lines = lines,
                    None => {
                        return Err(cx.at(
                            v.span(),
                            format_args!("unknown diagram lines \"{name}\" (weighted or uniform)"),
                        ));
                    }
                }
            }
            "task" => match <[Str; 2]>::try_from(texts(cx, v)?) {
                Ok(task) => g.task = task,
                Err(_) => return Err(cx.at(v.span(), "task needs two glyphs: [done, open]")),
            },
            "wrap_mark" => g.wrap_mark = cx.glyph(v)?.into(),
            "code_clip" => match <[Str; 2]>::try_from(texts(cx, v)?) {
                Ok(clip) => g.code_clip = clip,
                Err(_) => return Err(cx.at(v.span(), "code_clip needs two glyphs: [left, right]")),
            },
            "sort_mark" => match <[Str; 2]>::try_from(texts(cx, v)?) {
                Ok(mark) => g.sort_mark = mark,
                Err(_) => return Err(cx.at(v.span(), "sort_mark needs two glyphs: [asc, desc]")),
            },
            "image" => g.image = text(cx, v)?,
            "embed" => g.embed = text(cx, v)?,
            "callout" => {
                for (k, v) in cx.table(v)? {
                    let name: &str = k.get_ref();
                    match CalloutKind::ALL.iter().position(|c| c.name() == name) {
                        // empty: no icon
                        Some(i) => g.callout[i] = text(cx, v)?,
                        None => cx.warn(k.span(), format_args!("unknown callout kind \"{name}\"")),
                    }
                }
            }
            // the box of each of Obsidian's task statuses (OBS-012), by the character in it
            "task_status" => {
                for (k, v) in cx.table(v)? {
                    let name: &str = k.get_ref();
                    let mut chars = name.chars();
                    let at = match (chars.next(), chars.next()) {
                        (Some(c), None) => Task::STATUSES.iter().position(|&s| s == c),
                        _ => None,
                    };
                    match at {
                        Some(i) => g.task_status[i] = text(cx, v)?,
                        None => cx.warn(k.span(), format_args!("unknown task status \"{name}\"")),
                    }
                }
            }
            "fold" => match <[Str; 2]>::try_from(texts(cx, v)?) {
                Ok(fold) => g.fold = fold,
                Err(_) => return Err(cx.at(v.span(), "fold needs two glyphs: [open, folded]")),
            },
            other => cx.warn(k.span(), format_args!("unknown glyph \"{other}\"")),
        }
    }
    Ok(())
}

fn syntax(theme: &mut Theme, v: &Value<'_>, cx: &mut Cx<'_>) -> Result<(), String> {
    for (k, v) in cx.table(v)? {
        let (style, extras) = parse_style(&theme.palette, v, cx)?;
        for (name, span, _) in extras {
            cx.warn(span, format_args!("unknown field \"{name}\" in syntax"));
        }
        let scope = k.get_ref().as_ref();
        match theme.syntax.iter_mut().find(|(s, _)| s == scope) {
            Some(slot) => slot.1 = slot.1.patch(style),
            None => theme.syntax.push((scope.to_owned().into(), style)),
        }
    }
    Ok(())
}

fn parse_color(s: &str, palette: &[(Str, Color)]) -> Option<Color> {
    if let Some(hex) = s.strip_prefix('#') {
        if !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
            return None;
        }
        let n = u32::from_str_radix(hex, 16).ok()?;
        return match hex.len() {
            6 => Some(Color::rgb((n >> 16) as u8, (n >> 8) as u8, n as u8)),
            3 => {
                let expand = |d: u32| (d * 17) as u8;
                Some(Color::rgb(
                    expand(n >> 8),
                    expand((n >> 4) & 0xf),
                    expand(n & 0xf),
                ))
            }
            _ => None,
        };
    }
    if let Some((_, c)) = palette.iter().find(|(name, _)| name == s) {
        return Some(*c);
    }
    match s {
        "default" | "reset" => Some(Color::RESET),
        _ => s.parse().ok(),
    }
}

fn color(cx: &Cx<'_>, palette: &[(Str, Color)], v: &Value<'_>) -> Result<Color, String> {
    match v.get_ref() {
        DeValue::String(s) => parse_color(s, palette)
            .ok_or_else(|| cx.at(v.span(), format_args!("unknown palette color \"{s}\""))),
        DeValue::Integer(_) => u8::try_from(cx.int(v)?)
            .map(Color::indexed)
            .map_err(|_| cx.at(v.span(), "color index must be 0–255")),
        _ => Err(cx.expected("a color", v)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builtins_load_without_warnings() {
        for (name, text) in BUILTIN {
            let mut warnings = Vec::new();
            let theme = load_str("builtin", text, &mut warnings, 0).unwrap();
            assert_eq!(warnings, Vec::<String>::new());
            assert_eq!(theme.name, *name);
        }
        let mut warnings = Vec::new();
        let theme = load_str("builtin", BUILTIN[0].1, &mut warnings, 0).unwrap();
        assert_eq!(theme.name, "gruvbox-dark");
        assert_eq!(theme.glyphs.heading[1].0, "## ");
        assert_eq!(theme.glyphs.code_pad, 1);
        assert_eq!(
            theme.styles[StyleKey::Emph as usize].fg,
            Some(Color::rgb(0xd5, 0xc4, 0xa1))
        );
        assert!(!theme.syntax.is_empty());
    }

    #[test]
    fn callout_icons_are_two_columns_wide_and_set_by_kind() {
        let defaults = super::super::Glyphs::default();
        for (name, text) in BUILTIN {
            let theme = load_str("builtin", text, &mut Vec::new(), 0).unwrap();
            assert_eq!(theme.glyphs.callout, defaults.callout, "{name}");
            assert_eq!(theme.glyphs.fold, defaults.fold, "{name}");
        }
        let width = |s: &str| unicode_width::UnicodeWidthStr::width(s);
        for icon in &defaults.callout {
            assert_eq!(width(icon), 2, "{icon}");
        }
        for mark in &defaults.fold {
            assert_eq!(width(mark), 1, "{mark}");
        }
        let text = "[glyphs]\nfold = [\">\", \"v\"]\n[glyphs.callout]\ntip = \"*\"\nbug = \"\"\nnope = \"x\"\n";
        let mut warnings = Vec::new();
        let theme = load_str("t.toml", text, &mut warnings, 0).unwrap();
        assert_eq!(warnings, ["t.toml:6:1: unknown callout kind \"nope\""]);
        let g = &theme.glyphs;
        assert_eq!(g.fold, [">", "v"]);
        assert_eq!(g.callout[CalloutKind::Tip as usize], "*");
        assert_eq!(g.callout[CalloutKind::Bug as usize], "");
        assert_eq!(g.callout[CalloutKind::Note as usize], "📝");
        assert_eq!(g.diagram_lines, DiagramLines::Weighted);
        // DG-015's two styles, by name
        let text = "[glyphs]\ndiagram_lines = \"uniform\"\n";
        let theme = load_str("t.toml", text, &mut warnings, 0).unwrap();
        assert_eq!(theme.glyphs.diagram_lines, DiagramLines::Uniform);
        let text = "[glyphs]\ndiagram_lines = \"bold\"\n";
        let err = load_str("t.toml", text, &mut warnings, 0).unwrap_err();
        assert!(err.contains("weighted or uniform"), "{err}");
    }

    #[test]
    fn a_theme_from_a_path_keeps_the_path() {
        let (theme, _) = load(Some("dracula")).unwrap();
        assert_eq!((theme.name.as_str(), theme.path), ("dracula", None));

        let dir = std::env::temp_dir().join(format!("ada-theme-path-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let file = dir.join("mine.toml");
        fs::write(&file, "extends = \"dracula\"\n").unwrap();
        let given = file.display().to_string();
        let (theme, _) = load(Some(&given)).unwrap();
        fs::remove_dir_all(&dir).unwrap();
        assert_eq!(theme.name, "mine");
        assert_eq!(theme.path.as_deref(), Some(given.as_str()));
    }

    #[test]
    fn errors_point_at_the_value() {
        let text = "[palette]\nfg = \"#ebdbb2\"\n\n[inline]\nemph = { fg = \"orang\" }\n";
        let err = load_str("t.toml", text, &mut Vec::new(), 0).unwrap_err();
        assert_eq!(err, "t.toml:5:15: unknown palette color \"orang\"");
    }

    #[test]
    fn unknown_keys_are_warnings() {
        let text = "shiny = true\n[inline]\nemph = { fg = \"#fff\", sparkle = 1 }\nnope = {}\n";
        let mut warnings = Vec::new();
        load_str("t.toml", text, &mut warnings, 0).unwrap();
        assert_eq!(
            warnings,
            [
                "t.toml:3:23: unknown field \"sparkle\" in inline.emph",
                "t.toml:4:1: unknown style \"inline.nope\"",
                "t.toml:1:1: unknown key \"shiny\"",
            ]
        );
    }

    #[test]
    fn extends_overrides_only_some_keys() {
        let text =
            "extends = \"gruvbox-dark\"\nname = \"mine\"\n[inline]\nemph = { fg = \"red\" }\n";
        let theme = load_str("t.toml", text, &mut Vec::new(), 0).unwrap();
        let emph = theme.styles[StyleKey::Emph as usize];
        assert_eq!(theme.name, "mine");
        assert_eq!(emph.fg, Some(Color::rgb(0xfb, 0x49, 0x34)));
        assert!(emph.add_modifier.contains(Modifier::ITALIC));
        assert_eq!(theme.glyphs.heading[1].0, "## ");
    }

    #[test]
    fn colors() {
        let palette = [("x".into(), Color::rgb(1, 2, 3))];
        assert_eq!(parse_color("x", &palette), Some(Color::rgb(1, 2, 3)));
        assert_eq!(
            parse_color("#abc", &palette),
            Some(Color::rgb(0xaa, 0xbb, 0xcc))
        );
        assert_eq!(parse_color("#+12345", &palette), None);
        assert_eq!(parse_color("default", &palette), Some(Color::RESET));
        assert_eq!(parse_color("blue", &palette), Some(Color::BLUE));
    }
}
