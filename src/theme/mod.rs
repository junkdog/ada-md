//! Themes (ADR-03, ADR-08). Layout emits semantic [`StyleKey`]s and paint resolves them here, so a
//! color-only theme switch needs no relayout. Glyphs change widths, so they are a layout input.

mod compiled;
mod load;

use std::borrow::Cow;
use std::hash::{DefaultHasher, Hash, Hasher};

use crate::style::{Color, Kind, Modifier, Style};

use crate::doc::{CalloutKind, InlineStyle, Task};
use crate::highlight::{SyntaxTheme, Tint, rule_style};

pub use load::{BUILTIN, load, load_str, load_user};

macro_rules! style_keys {
    ($($variant:ident => $path:literal,)*) => {
        /// A semantic style slot. Resolving one is an array index.
        #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
        pub enum StyleKey { $($variant,)* }

        impl StyleKey {
            pub const ALL: &[StyleKey] = &[$(StyleKey::$variant,)*];
            pub const COUNT: usize = StyleKey::ALL.len();

            /// Where the style lives in the theme TOML, e.g. `inline.emph`.
            pub const fn path(self) -> &'static str {
                match self { $(StyleKey::$variant => $path,)* }
            }
        }
    };
}

style_keys! {
    Text => "document",
    H1 => "heading.1",
    H2 => "heading.2",
    H3 => "heading.3",
    H4 => "heading.4",
    H5 => "heading.5",
    H6 => "heading.6",
    Emph => "inline.emph",
    Strong => "inline.strong",
    Strike => "inline.strike",
    Highlight => "inline.highlight",
    Tag => "inline.tag",
    CodeInline => "inline.code",
    Link => "inline.link",
    LinkFocused => "inline.link_focused",
    LinkBroken => "inline.link_broken",
    Decodable => "inline.decodable",
    Image => "inline.image",
    FootnoteRef => "inline.footnote_ref",
    Quote => "block.quote",
    QuoteBar => "block.quote_bar",
    CalloutNote => "block.callout_note",
    CalloutTip => "block.callout_tip",
    CalloutImportant => "block.callout_important",
    CalloutWarning => "block.callout_warning",
    CalloutCaution => "block.callout_caution",
    CalloutSuccess => "block.callout_success",
    CalloutQuote => "block.callout_quote",
    CodeBlock => "block.code",
    CodeText => "block.code_text",
    CodeLabel => "block.code_label",
    CodeWrapMark => "block.code_wrap_mark",
    CodeInserted => "block.code_inserted",
    CodeDeleted => "block.code_deleted",
    CodeInsertedEmph => "block.code_inserted_emph",
    CodeDeletedEmph => "block.code_deleted_emph",
    ListBullet => "block.list_bullet",
    ListNumber => "block.list_number",
    TaskDone => "block.task_done",
    TaskOpen => "block.task_open",
    TaskActive => "block.task_active",
    TaskImportant => "block.task_important",
    TaskOther => "block.task_other",
    Rule => "block.rule",
    TableBorder => "block.table_border",
    TableHeader => "block.table_header",
    TableRowAlt => "block.table_row_alt",
    FootnoteLabel => "block.footnote_label",
    Html => "block.html",
    PropertyKey => "block.property_key",
    PropertyValue => "block.property_value",
    ImageFrame => "block.image_frame",
    DiagramLine => "block.diagram_line",
    DiagramActor => "block.diagram_actor",
    DiagramLabel => "block.diagram_label",
    DiagramNote => "block.diagram_note",
    DiagramFrame => "block.diagram_frame",
    DiagramNumber => "block.diagram_number",
    DiagramBar => "block.diagram_bar",
    DiagramActive => "block.diagram_active",
    DiagramDone => "block.diagram_done",
    DiagramCrit => "block.diagram_crit",
    DiagramGrid => "block.diagram_grid",
    DiagramType => "block.diagram_type",
    DiagramParam => "block.diagram_param",
    DiagramStatic => "block.diagram_static",
    DiagramAbstract => "block.diagram_abstract",
    GutterUnstagedAdded => "gutter.unstaged.added",
    GutterUnstagedModified => "gutter.unstaged.modified",
    GutterUnstagedDeleted => "gutter.unstaged.deleted",
    GutterStagedAdded => "gutter.staged.added",
    GutterStagedModified => "gutter.staged.modified",
    GutterStagedDeleted => "gutter.staged.deleted",
    LineNumber => "ui.line_number",
    StatusBar => "ui.status_bar",
    StatusFile => "ui.status_file",
    StatusHeading => "ui.status_heading",
    StatusPos => "ui.status_pos",
    StatusMessage => "ui.status_message",
    StatusLink => "ui.status_link",
    StatusChanged => "ui.status_changed",
    SearchMatch => "ui.search_match",
    SearchMatchHidden => "ui.search_match_hidden",
    SearchCurrent => "ui.search_current",
    Prompt => "ui.prompt",
    PromptError => "ui.prompt_error",
    Popup => "ui.popup",
    PopupBorder => "ui.popup_border",
    PopupTitle => "ui.popup_title",
    PopupSelected => "ui.popup_selected",
    SettingsLabel => "ui.settings.label",
    SettingsFocus => "ui.settings.focus",
    SettingsField => "ui.settings.field",
    SettingsSwitchOn => "ui.settings.switch_on",
    SettingsSwitchOff => "ui.settings.switch_off",
    SettingsChoice => "ui.settings.choice",
    SettingsChanged => "ui.settings.changed",
    SortTable => "ui.sort_table",
    Selection => "ui.selection",
    Landed => "ui.landed",
}

impl StyleKey {
    pub fn heading(level: u8) -> StyleKey {
        match level {
            1 => StyleKey::H1,
            2 => StyleKey::H2,
            3 => StyleKey::H3,
            4 => StyleKey::H4,
            5 => StyleKey::H5,
            _ => StyleKey::H6,
        }
    }

    /// A callout's title style: one per color Obsidian gives its kinds (blue, cyan, green,
    /// orange, red, purple and gray), GitHub's five keeping theirs.
    pub fn callout(kind: CalloutKind) -> StyleKey {
        match kind {
            CalloutKind::Note | CalloutKind::Info | CalloutKind::Todo => StyleKey::CalloutNote,
            CalloutKind::Abstract | CalloutKind::Tip => StyleKey::CalloutTip,
            CalloutKind::Success => StyleKey::CalloutSuccess,
            CalloutKind::Question | CalloutKind::Warning => StyleKey::CalloutWarning,
            CalloutKind::Failure
            | CalloutKind::Danger
            | CalloutKind::Bug
            | CalloutKind::Caution => StyleKey::CalloutCaution,
            CalloutKind::Example | CalloutKind::Important => StyleKey::CalloutImportant,
            CalloutKind::Quote => StyleKey::CalloutQuote,
        }
    }

    /// The key this one refines, so that themes may leave it out: one load from [`PARENTS`],
    /// as [`Theme::style`] asks twice a span (PAR-022).
    #[inline(always)]
    fn parent(self) -> Option<StyleKey> {
        PARENTS[self as usize]
    }

    /// [`StyleKey::parent`]'s table, made at compile time.
    const fn parent_of(self) -> Option<StyleKey> {
        match self {
            StyleKey::CodeText => Some(StyleKey::CodeBlock),
            // a note's properties, dim: its keys as raw HTML is, its values as a quote's text
            StyleKey::PropertyKey => Some(StyleKey::Html),
            StyleKey::PropertyValue => Some(StyleKey::Quote),
            StyleKey::ImageFrame => Some(StyleKey::TableBorder),
            StyleKey::DiagramLine => Some(StyleKey::TableBorder),
            StyleKey::DiagramActor => Some(StyleKey::TableHeader),
            StyleKey::DiagramLabel => Some(StyleKey::Text),
            StyleKey::DiagramNote => Some(StyleKey::Quote),
            StyleKey::DiagramFrame => Some(StyleKey::CodeLabel),
            StyleKey::DiagramNumber => Some(StyleKey::ListNumber),
            StyleKey::CalloutSuccess => Some(StyleKey::CalloutTip),
            // Obsidian's task statuses (OBS-012): in progress as a warning, important as a
            // caution, the rest as a note, each callout's color
            StyleKey::TaskActive => Some(StyleKey::CalloutWarning),
            StyleKey::TaskImportant => Some(StyleKey::CalloutCaution),
            StyleKey::TaskOther => Some(StyleKey::CalloutNote),
            StyleKey::CalloutQuote => Some(StyleKey::Quote),
            StyleKey::DiagramBar => Some(StyleKey::CalloutNote),
            StyleKey::DiagramActive => Some(StyleKey::CalloutWarning),
            StyleKey::DiagramDone => Some(StyleKey::CalloutSuccess),
            StyleKey::DiagramCrit => Some(StyleKey::CalloutCaution),
            StyleKey::DiagramGrid => Some(StyleKey::TableBorder),
            StyleKey::DiagramType
            | StyleKey::DiagramParam
            | StyleKey::DiagramStatic
            | StyleKey::DiagramAbstract => Some(StyleKey::DiagramLabel),
            StyleKey::SettingsLabel
            | StyleKey::SettingsFocus
            | StyleKey::SettingsField
            | StyleKey::SettingsChanged => Some(StyleKey::Popup),
            StyleKey::SettingsSwitchOn | StyleKey::SettingsSwitchOff | StyleKey::SettingsChoice => {
                Some(StyleKey::SettingsField)
            }
            // the mark sits on the file name
            StyleKey::StatusChanged => Some(StyleKey::StatusFile),
            // only its background is used, so a theme without it tints with this one's
            StyleKey::Landed => Some(StyleKey::SearchMatchHidden),
            _ => None,
        }
    }

    /// The gutter style for a mark index (see [`crate::git::Mark::index`]).
    pub fn gutter(index: usize) -> StyleKey {
        StyleKey::ALL[StyleKey::GutterUnstagedAdded as usize + index.min(5)]
    }

    fn heading_level(self) -> Option<usize> {
        let level = self as usize;
        (StyleKey::H1 as usize..=StyleKey::H6 as usize)
            .contains(&level)
            .then(|| level - StyleKey::H1 as usize)
    }

    fn gutter_index(self) -> Option<usize> {
        let i = self as usize;
        (StyleKey::GutterUnstagedAdded as usize..=StyleKey::GutterStagedDeleted as usize)
            .contains(&i)
            .then(|| i - StyleKey::GutterUnstagedAdded as usize)
    }
}

/// Each key's parent, by [`StyleKey::parent_of`].
static PARENTS: [Option<StyleKey>; StyleKey::COUNT] = {
    let mut parents = [None; StyleKey::COUNT];
    let mut i = 0;
    while i < StyleKey::COUNT {
        parents[i] = StyleKey::ALL[i].parent_of();
        i += 1;
    }
    parents
};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum TableBorder {
    Rounded,
    Ascii,
    None,
}

/// How a diagram's lines are drawn (DG-015); `table_border = "ascii"` draws ASCII over either.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum DiagramLines {
    /// What connects heavy (lifelines, messages, edges), boxes and frames light.
    #[default]
    Weighted,
    /// Every line light; an active lifeline and a thick edge heavy.
    Uniform,
}

impl DiagramLines {
    pub const ALL: [DiagramLines; 2] = [DiagramLines::Weighted, DiagramLines::Uniform];

    /// Its name in a theme's `[glyphs]` and in the settings.
    pub fn name(self) -> &'static str {
        match self {
            DiagramLines::Weighted => "weighted",
            DiagramLines::Uniform => "uniform",
        }
    }
}

/// Everything in a theme that changes widths, and therefore layout.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Glyphs {
    /// Columns of blank space left and right of the document.
    pub margin: u16,
    /// `(prefix, suffix)` per heading level.
    pub heading: [(Str, Str); 6],
    /// Padding on each side of inline code.
    pub code_pad: u16,
    pub bullets: Vec<Str>,
    pub quote_bar: Str,
    pub rule: Str,
    pub table_border: TableBorder,
    pub diagram_lines: DiagramLines,
    /// `[done, open]` task boxes.
    pub task: [Str; 2],
    /// The boxes of Obsidian's task statuses (OBS-012), by [`Task::STATUSES`]' order.
    pub task_status: [Str; Task::STATUSES.len()],
    pub wrap_mark: Str,
    /// `[left, right]` marks for code clipped at the edges in no-wrap mode.
    pub code_clip: [Str; 2],
    /// `[ascending, descending]` marks on the header of the column a table is sorted by.
    pub sort_mark: [Str; 2],
    pub image: Str,
    /// Before an embedded note or file, shown as a link to it (`![[note]]`).
    pub embed: Str,
    /// Before a callout's title, by [`CalloutKind`] (OBS-002): an emoji, in its own colors.
    pub callout: [Str; CalloutKind::ALL.len()],
    /// `[open, folded]` after the title of a callout that folds.
    pub fold: [Str; 2],
    /// Gutter marks, in the order of the `Gutter*` style keys.
    pub gutter: [Str; 6],
}

impl Default for Glyphs {
    fn default() -> Self {
        Self {
            margin: 2,
            heading: Default::default(),
            code_pad: 0,
            bullets: vec!["•".into()],
            quote_bar: "│ ".into(),
            rule: "─".into(),
            table_border: TableBorder::Rounded,
            diagram_lines: DiagramLines::Weighted,
            task: ["[x] ".into(), "[ ] ".into()],
            task_status: Task::STATUSES.map(|c| default_task_status(c).into()),
            wrap_mark: "↪".into(),
            code_clip: ["‹".into(), "›".into()],
            sort_mark: ["▲".into(), "▼".into()],
            image: "🖼 ".into(),
            embed: "↳ ".into(),
            callout: CalloutKind::ALL.map(|k| default_callout_icon(k).into()),
            fold: ["▾".into(), "▸".into()],
            gutter: Default::default(),
        }
    }
}

/// The box of a task status (OBS-012): a mark one column wide in the brackets, as `[✓]` is, so
/// every task's text starts in one column; Minimal's marks where a text symbol has one.
fn default_task_status(status: char) -> &'static str {
    match status {
        '/' => "[◐] ",
        '-' => "[–] ",
        '>' => "[→] ",
        '<' => "[←] ",
        '*' => "[★] ",
        '!' => "[!] ",
        '?' => "[?] ",
        _ => "[ ] ",
    }
}

impl Glyphs {
    /// A task's box, and its style.
    pub fn task_box(&self, task: Task) -> (&str, StyleKey) {
        match task {
            Task::Done => (&self.task[0], StyleKey::TaskDone),
            Task::Open => (&self.task[1], StyleKey::TaskOpen),
            Task::Status(c) => {
                let at = Task::STATUSES.iter().position(|&s| s == c).unwrap_or(0);
                let key = match c {
                    '/' => StyleKey::TaskActive,
                    '!' => StyleKey::TaskImportant,
                    '-' => StyleKey::TaskOpen,
                    _ => StyleKey::TaskOther,
                };
                (&self.task_status[at], key)
            }
        }
    }
}

/// A callout's icon: an emoji, two columns wide, after Obsidian's (Lucide) icons and GitHub's for its
/// own two. Emoji in their presentation form: a symbol with a text form (`⚠`, `ℹ`, `☑`) takes U+FE0F,
/// since terminals draw the bare one narrow and badly.
fn default_callout_icon(kind: CalloutKind) -> &'static str {
    match kind {
        CalloutKind::Note => "📝",
        CalloutKind::Abstract => "📋",
        CalloutKind::Info => "ℹ\u{fe0f}",
        CalloutKind::Todo => "☑\u{fe0f}",
        CalloutKind::Tip => "🔥",
        CalloutKind::Success => "✅",
        CalloutKind::Question => "❓",
        CalloutKind::Warning => "⚠\u{fe0f}",
        CalloutKind::Failure => "❌",
        CalloutKind::Danger => "⚡",
        CalloutKind::Bug => "🐛",
        CalloutKind::Example => "📑",
        CalloutKind::Quote => "💬",
        CalloutKind::Important => "❗",
        CalloutKind::Caution => "🛑",
    }
}

impl Glyphs {
    /// Changes only when glyphs differ; part of `LayoutParams`.
    pub fn generation(&self) -> u64 {
        let mut h = DefaultHasher::new();
        self.hash(&mut h);
        h.finish()
    }
}

/// How far a diff tint goes from the code's background to its diff color (X-174).
const TINT: f32 = 0.15;

/// How far a diff's changed words' tint goes (FEAT-023).
const EMPH: f32 = 0.25;

/// `a` a fraction `t` of the way over `b`, when both are RGB.
fn mix(a: Color, b: Color, t: f32) -> Option<Color> {
    let (Kind::Rgb(ar, ag, ab), Kind::Rgb(br, bg, bb)) = (a.kind(), b.kind()) else {
        return None;
    };
    let m = |a: u8, b: u8| (f32::from(b) + (f32::from(a) - f32::from(b)) * t).round() as u8;
    Some(Color::rgb(m(ar, br), m(ag, bg), m(ab, bb)))
}

/// A theme's text: in the binary where it's a built-in's, else read from its TOML. A start copied
/// some 150 of them for the theme, as many again for the print's (PRN-011).
pub type Str = Cow<'static, str>;

#[derive(Clone, Debug)]
pub struct Theme {
    pub name: String,
    /// The path it was asked for by, as given (`--theme ~/x/mine.toml`), so saving the config
    /// writes that and not the name, which wouldn't load; `None` for a built-in or a theme in
    /// `themes/`, asked for by name.
    pub path: Option<String>,
    /// The colors its TOML names, for that of a theme that `extends` it: a compiled theme loaded for
    /// itself has none.
    pub palette: Vec<(Str, Color)>,
    pub styles: [Style; StyleKey::COUNT],
    pub glyphs: Glyphs,
    /// TextMate scope selector → style; [`crate::highlight::SyntaxTheme`] matches the selectors
    /// as syntect did (ADR-07, ADR-43).
    pub syntax: Vec<(Str, Style)>,
}

/// The styles whose backgrounds are a diff's tints, in the order of [`Theme::tints`].
const TINTED: [StyleKey; 4] = [
    StyleKey::CodeInserted,
    StyleKey::CodeInsertedEmph,
    StyleKey::CodeDeleted,
    StyleKey::CodeDeletedEmph,
];

impl Theme {
    pub fn empty() -> Self {
        let mut styles = [Style::new(); StyleKey::COUNT];
        // UML's: static members underlined, abstract ones italic, whatever a theme's colors
        styles[StyleKey::DiagramStatic as usize] = Style::new().add_modifier(Modifier::UNDERLINED);
        styles[StyleKey::DiagramAbstract as usize] = Style::new().add_modifier(Modifier::ITALIC);
        // its text's own colors stay, whatever it is in (ACT-042)
        styles[StyleKey::Decodable as usize] = Style::new().add_modifier(Modifier::UNDERLINED);
        Self {
            name: String::new(),
            path: None,
            palette: Vec::new(),
            styles,
            glyphs: Glyphs::default(),
            syntax: Vec::new(),
        }
    }

    /// The built-in default theme.
    pub fn builtin() -> Self {
        let (name, text) = BUILTIN[0];
        load::builtin(name, text)
    }

    /// Every built-in theme, the default first.
    pub fn builtins() -> Vec<Theme> {
        BUILTIN
            .iter()
            .map(|(name, text)| load::builtin(name, text))
            .collect()
    }

    /// Every theme `T` lists: the built-ins, then `others` (the user's, from [`load_user`]),
    /// with `current` among them. A theme named like a built-in takes its place.
    pub fn with_builtins(current: &Theme, others: Vec<Theme>) -> Vec<Theme> {
        let mut themes = Theme::builtins();
        let mut rest = Vec::new();
        for theme in others {
            match themes.iter_mut().find(|t| t.name == theme.name) {
                Some(slot) => *slot = theme,
                None => rest.push(theme),
            }
        }
        themes.extend(rest);
        match themes.iter_mut().find(|t| t.name == current.name) {
            Some(slot) => *slot = current.clone(),
            None => themes.insert(0, current.clone()),
        }
        themes
    }

    /// A theme for a light background: its document background is light or, when it leaves
    /// the terminal's, its text is dark. A theme with neither in RGB counts as dark.
    pub fn is_light(&self) -> bool {
        // relative luminance, roughly; light above the middle gray
        let light = |c: Option<Color>| match c.map(Color::kind) {
            Some(Kind::Rgb(r, g, b)) => {
                Some(299 * u32::from(r) + 587 * u32::from(g) + 114 * u32::from(b) > 128_000)
            }
            _ => None,
        };
        let text = self.styles[StyleKey::Text as usize];
        light(text.bg)
            .or_else(|| light(text.fg).map(|fg| !fg))
            .unwrap_or(false)
    }

    /// The theme with its own background, or (`theme_bg = false`) on the terminal's: the
    /// document background goes, and with it every style's background that repeats it, so the
    /// margins, the gutter and the blanks show the terminal's. Backgrounds that set something
    /// apart (code, heading bars, stripes, the status bar, popups, matches) stay. Resolved
    /// when the theme loads, so paint is as ever.
    pub fn with_bg(&self, own: bool) -> Theme {
        let mut theme = self.clone();
        if own {
            return theme;
        }
        let text = StyleKey::Text as usize;
        let Some(bg) = theme.styles[text].bg.take() else {
            return theme;
        };
        for &key in StyleKey::ALL {
            if theme.styles[key as usize].bg != Some(bg) {
                continue;
            }
            // a parent with a background of its own would show through: reset to the terminal's
            let parent = key.parent().and_then(|p| self.styles[p as usize].bg);
            theme.styles[key as usize].bg = parent.filter(|&p| p != bg).map(|_| Color::RESET);
        }
        theme
    }

    /// The theme for printing a file of code: the file is one code block, which in a print is
    /// the page, so its background goes as the document's does ([`Theme::with_bg`]), and with
    /// it every code style's that repeats it. A note's code blocks keep theirs.
    pub fn without_code_bg(&self) -> Theme {
        let mut theme = self.clone();
        let Some(bg) = theme.styles[StyleKey::CodeBlock as usize].bg else {
            return theme;
        };
        for key in [
            StyleKey::CodeBlock,
            StyleKey::CodeText,
            StyleKey::CodeLabel,
            StyleKey::CodeWrapMark,
        ] {
            let style = &mut theme.styles[key as usize];
            if style.bg == Some(bg) {
                style.bg = None;
            }
        }
        theme
    }

    /// The background a diff's changed line is drawn on, under its language's colors (X-174):
    /// `block.code_inserted`'s or `block.code_deleted`'s, only their background.
    pub fn tint(&self, tint: Tint) -> Style {
        let key = match tint {
            Tint::Inserted => StyleKey::CodeInserted,
            Tint::Deleted => StyleKey::CodeDeleted,
        };
        self.background(key)
    }

    /// The background of the words a diff's changed line changed (FEAT-023):
    /// `block.code_inserted_emph`'s or `block.code_deleted_emph`'s, only their background.
    pub fn emph(&self, tint: Tint) -> Style {
        let key = match tint {
            Tint::Inserted => StyleKey::CodeInsertedEmph,
            Tint::Deleted => StyleKey::CodeDeletedEmph,
        };
        self.background(key)
    }

    fn background(&self, key: StyleKey) -> Style {
        Style {
            bg: self.styles[key as usize].bg,
            ..Style::new()
        }
    }

    /// The passes a theme takes as a whole, the one it extends under it (X-174): what it leaves
    /// unset of the diff tints and the marks.
    pub(crate) fn derive(&mut self) {
        self.derive_with(self.tints());
    }

    /// [`derive`](Self::derive), the theme's [`tints`](Self::tints) known: a compiled theme's are
    /// in its data.
    fn derive_with(&mut self, tints: [Option<Color>; 4]) {
        for (key, tint) in TINTED.into_iter().zip(tints) {
            let bg = &mut self.styles[key as usize].bg;
            *bg = bg.or(tint);
        }
        self.derive_marks();
    }

    /// The diff tints for the styles of [`TINTED`] a theme leaves unset (X-174, FEAT-023): its
    /// `markup.inserted`'s and `markup.deleted`'s color [`TINT`] of the way over the code's
    /// background, so a changed line reads as changed and the language's colors stay legible on it,
    /// and [`EMPH`] of the way for the words it changed. None where either color isn't RGB, for a
    /// terminal's palette can't be mixed.
    fn tints(&self) -> [Option<Color>; 4] {
        let bg = self.style(StyleKey::CodeBlock).bg;
        let rules = SyntaxTheme::new(&self.syntax);
        let mixed = |change: &str, t: f32| {
            let rule = rules.rule(&["source.diff", change]);
            let fg = rule_style(rule, &self.syntax).and_then(|s| s.fg);
            fg.zip(bg).and_then(|(fg, bg)| mix(fg, bg, t))
        };
        let (inserted, deleted) = ("markup.inserted.diff", "markup.deleted.diff");
        [
            mixed(inserted, TINT),
            mixed(inserted, EMPH),
            mixed(deleted, TINT),
            mixed(deleted, EMPH),
        ]
    }

    /// The marks a theme leaves unset, which a theme from before them (1.1's, a user's without
    /// `extends`) doesn't know: an `==highlight==`, whose `==` go, reversed, and a `#tag` as the
    /// theme's inline code, a pill. Inline marks patch their own key, not their parents', so
    /// these can't come from [`StyleKey::parent`].
    fn derive_marks(&mut self) {
        let unset = |s: &Style| *s == Style::new();
        if unset(&self.styles[StyleKey::Highlight as usize]) {
            self.styles[StyleKey::Highlight as usize] =
                Style::new().add_modifier(Modifier::REVERSED);
        }
        if unset(&self.styles[StyleKey::Tag as usize]) {
            self.styles[StyleKey::Tag as usize] = self.styles[StyleKey::CodeInline as usize];
        }
    }

    /// A key's style on top of its parent's, theirs on top of theirs, and so on to the document
    /// style. Inlined always: a call a span cost print and the TUI's paint as much as the
    /// parent chain it saved (PAR-022).
    #[inline(always)]
    pub fn style(&self, key: StyleKey) -> Style {
        // most keys have no parent, and most parents none of their own: both paths inline into
        // every span's style (PRN-008), so code's text (`CodeText` on `CodeBlock`) patches its
        // parent as v1.1.0 did; a call a span cost fences' print +3% (PAR-022). Longer chains
        // go out of line.
        let text = self.styles[StyleKey::Text as usize];
        let base = match key.parent() {
            None => text,
            Some(parent) => match parent.parent() {
                None => text.patch(self.styles[parent as usize]),
                Some(_) => self.parents_style(parent),
            },
        };
        base.patch(self.styles[key as usize])
    }

    /// [`Theme::style`] of a key that is another's parent, and has a parent of its own.
    #[inline(never)]
    fn parents_style(&self, key: StyleKey) -> Style {
        self.style(key)
    }

    /// The style of a laid-out span: its key, then inline markup, then link styling.
    pub fn span_style(&self, key: StyleKey, inline: InlineStyle, link: bool) -> Style {
        let mut style = self.style(key);
        // most spans have no inline markup: one test, not one a flag (PAR-022, TRM-006)
        if inline == InlineStyle::NONE {
            return match link {
                true => style.patch(self.styles[StyleKey::Link as usize]),
                false => style,
            };
        }
        for (flag, key) in [
            (InlineStyle::CODE, StyleKey::CodeInline),
            (InlineStyle::EMPH, StyleKey::Emph),
            (InlineStyle::STRONG, StyleKey::Strong),
            (InlineStyle::STRIKE, StyleKey::Strike),
            (InlineStyle::HIGHLIGHT, StyleKey::Highlight),
            (InlineStyle::TAG, StyleKey::Tag),
            (InlineStyle::STATIC, StyleKey::DiagramStatic),
            (InlineStyle::ABSTRACT, StyleKey::DiagramAbstract),
        ] {
            if inline.contains(flag) {
                style = style.patch(self.styles[key as usize]);
            }
        }
        if link {
            style = style.patch(self.styles[StyleKey::Link as usize]);
        }
        style
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn with_builtins_lists_the_built_ins_then_the_users_with_the_current_one_in_its_place() {
        let named = |name: &str| Theme {
            name: name.into(),
            ..Theme::builtin()
        };
        let names = |themes: &[Theme]| themes.iter().map(|t| t.name.clone()).collect::<Vec<_>>();
        let builtins = names(&Theme::builtins());

        // a user theme named like a built-in takes its place; the others follow the built-ins
        let mine = Theme {
            palette: vec![("mine".into(), Color::RESET)],
            ..named("dracula")
        };
        let themes = Theme::with_builtins(&Theme::builtin(), vec![mine, named("zzz")]);
        assert_eq!(
            names(&themes),
            [&builtins[..], &["zzz".to_owned()]].concat()
        );
        let dracula = themes.iter().find(|t| t.name == "dracula").unwrap();
        assert_eq!(dracula.palette, [("mine".into(), Color::RESET)]);

        // a current theme from a path is listed first
        let themes = Theme::with_builtins(&named("mine"), Vec::new());
        assert_eq!(themes[0].name, "mine");
        assert_eq!(themes.len(), builtins.len() + 1);
    }

    #[test]
    fn builtins_are_light_or_dark_by_their_colors() {
        let light: Vec<String> = Theme::builtins()
            .into_iter()
            .filter(Theme::is_light)
            .map(|t| t.name)
            .collect();
        assert_eq!(
            light,
            [
                "gruvbox-light",
                "catppuccin-latte",
                "tokyonight-day",
                "rose-pine-dawn"
            ]
        );
    }

    #[test]
    fn every_builtin_has_a_background_the_toggle_takes_away() {
        for theme in Theme::builtins() {
            let bg = theme.styles[StyleKey::Text as usize].bg;
            assert!(bg.is_some(), "{} has no background", theme.name);
            assert_eq!(theme.with_bg(true).styles, theme.styles, "{}", theme.name);

            let off = theme.with_bg(false);
            assert_eq!(off.is_light(), theme.is_light(), "{}", theme.name);
            for &key in StyleKey::ALL {
                let (was, now) = (theme.style(key), off.style(key));
                assert_ne!(
                    now.bg,
                    bg,
                    "{}: {} keeps the background",
                    theme.name,
                    key.path()
                );
                // only the document's background goes
                if was.bg != bg {
                    assert_eq!(now, was, "{}: {}", theme.name, key.path());
                } else {
                    assert_eq!(
                        now,
                        Style { bg: None, ..was },
                        "{}: {}",
                        theme.name,
                        key.path()
                    );
                }
            }
        }
    }

    #[test]
    fn a_style_repeating_the_background_shows_the_terminals() {
        let bg = Color::rgb(1, 2, 3);
        let mut theme = Theme::empty();
        theme.styles[StyleKey::Text as usize].bg = Some(bg);
        theme.styles[StyleKey::Emph as usize].bg = Some(bg);
        theme.styles[StyleKey::CodeBlock as usize].bg = Some(Color::BLUE);
        theme.styles[StyleKey::CodeText as usize].bg = Some(bg);
        let off = theme.with_bg(false);
        assert_eq!(off.style(StyleKey::Text).bg, None);
        assert_eq!(off.style(StyleKey::Emph).bg, None);
        // over a parent of another color, the terminal's background is set outright
        assert_eq!(off.style(StyleKey::CodeText).bg, Some(Color::RESET));
        assert_eq!(off.style(StyleKey::CodeBlock).bg, Some(Color::BLUE));

        // a theme without a background is left as it is
        let plain = Theme::empty();
        assert_eq!(plain.with_bg(false).styles, plain.styles);
    }

    #[test]
    fn a_printed_code_file_drops_only_the_code_backgrounds() {
        let code = [
            StyleKey::CodeBlock,
            StyleKey::CodeText,
            StyleKey::CodeLabel,
            StyleKey::CodeWrapMark,
        ];
        for theme in Theme::builtins() {
            let theme = theme.with_bg(false);
            let off = theme.without_code_bg();
            for &key in StyleKey::ALL {
                let (was, now) = (theme.style(key), off.style(key));
                if code.contains(&key) {
                    assert_eq!(now.bg, None, "{}: {}", theme.name, key.path());
                    assert_eq!(now, Style { bg: None, ..was }, "{}", key.path());
                } else if key.parent().is_none_or(|p| !code.contains(&p)) {
                    assert_eq!(now, was, "{}: {}", theme.name, key.path());
                }
            }
        }
    }

    /// WCAG's contrast ratio between two colors, 1 to 21.
    fn contrast(a: Color, b: Color) -> f64 {
        let luminance = |c: Color| {
            let Kind::Rgb(r, g, b) = c.kind() else {
                panic!("{c:?} isn't RGB");
            };
            let lin = |v: u8| {
                let v = f64::from(v) / 255.0;
                if v <= 0.039_28 {
                    v / 12.92
                } else {
                    ((v + 0.055) / 1.055).powf(2.4)
                }
            };
            0.2126 * lin(r) + 0.7152 * lin(g) + 0.0722 * lin(b)
        };
        let (a, b) = (luminance(a), luminance(b));
        (a.max(b) + 0.05) / (a.min(b) + 0.05)
    }

    /// A diff's changed lines (X-174): every built-in tints both sides apart from each other
    /// and from the code's background, and every syntax color keeps at least two thirds of its
    /// contrast on them (0.68 the least at `TINT` 0.15: tokyonight-moon's comments). Their
    /// changed words (FEAT-023) on a stronger tint, which keeps half.
    #[test]
    fn diff_tints_keep_code_legible() {
        for theme in Theme::builtins() {
            let name = &theme.name;
            let code = theme.style(StyleKey::CodeBlock).bg.unwrap();
            let tints = [Tint::Inserted, Tint::Deleted].map(|t| theme.tint(t).bg.unwrap());
            assert_ne!(tints[0], tints[1], "{name}");
            let text = theme.style(StyleKey::CodeText).fg.unwrap();
            let fgs = theme
                .syntax
                .iter()
                .filter_map(|(sel, s)| Some((&**sel, s.fg?)));
            let fgs: Vec<_> = fgs.chain([("block.code_text", text)]).collect();
            for tint in tints {
                assert!(contrast(tint, code) > 1.1, "{name}: {tint:?} on {code:?}");
                for &(sel, fg) in &fgs {
                    let kept = contrast(fg, tint) / contrast(fg, code);
                    assert!(
                        kept > 2.0 / 3.0,
                        "{name}: {sel} keeps {kept:.2} on {tint:?}"
                    );
                }
            }
            // a changed line's changed words (FEAT-023): apart from its tint, and every syntax color
            // keeps half its contrast on them (0.51 the least at `EMPH` 0.25: tokyonight-moon's
            // annotations), their separation from the tint 1.10 the least (the light themes)
            for t in [Tint::Inserted, Tint::Deleted] {
                let (tint, emph) = (theme.tint(t).bg.unwrap(), theme.emph(t).bg.unwrap());
                assert!(contrast(emph, tint) > 1.08, "{name}: {emph:?} on {tint:?}");
                for &(sel, fg) in &fgs {
                    let kept = contrast(fg, emph) / contrast(fg, code);
                    assert!(kept > 0.5, "{name}: {sel} keeps {kept:.2} on {emph:?}");
                }
            }
        }
    }

    /// A theme's own diff tints stand, and one that extends another derives its tints from its
    /// own diff colors (X-174).
    #[test]
    fn diff_tints_a_theme_sets_or_extends() {
        let set = "[block]\ncode = { bg = \"#000000\" }\ncode_inserted = { bg = \"#010203\" }\n\
                   [syntax]\n\"markup.inserted\" = { fg = \"#00ff00\" }\n\"markup.deleted\" = { fg = \"#ff0000\" }\n";
        let theme = load_str("set", set, &mut Vec::new(), 0).unwrap();
        assert_eq!(theme.tint(Tint::Inserted).bg, Some(Color::rgb(1, 2, 3)));
        assert_eq!(theme.tint(Tint::Deleted).bg, Some(Color::rgb(38, 0, 0)));
        let extends =
            "extends = \"gruvbox-dark\"\n[syntax]\n\"markup.inserted\" = { fg = \"#ffffff\" }\n";
        let theme = load_str("extends", extends, &mut Vec::new(), 0).unwrap();
        let code = theme.style(StyleKey::CodeBlock).bg.unwrap();
        let white = mix(Color::rgb(255, 255, 255), code, TINT);
        assert_eq!(theme.tint(Tint::Inserted).bg, white);
        // a palette's colors can't be mixed: no tint
        let ansi = "[block]\ncode = { bg = \"black\" }\n[syntax]\n\"markup.inserted\" = { fg = \"green\" }\n";
        let theme = load_str("ansi", ansi, &mut Vec::new(), 0).unwrap();
        assert_eq!(theme.tint(Tint::Inserted), Style::new());
    }

    /// A theme that predates `==highlights==` and `#tags` still sets them apart from the text:
    /// the highlight reversed, the tag as inline code; one that sets them, or extends one that
    /// does, keeps its own.
    #[test]
    fn highlights_and_tags_show_in_a_theme_without_them() {
        let old = "[inline]\ncode = { fg = \"#ff0000\", bg = \"#202020\" }\n";
        let theme = load_str("old", old, &mut Vec::new(), 0).unwrap();
        let text = theme.span_style(StyleKey::Text, InlineStyle::NONE, false);
        let marked = theme.span_style(StyleKey::Text, InlineStyle::HIGHLIGHT, false);
        assert!(
            marked.add_modifier.contains(Modifier::REVERSED),
            "{marked:?}"
        );
        let tag = theme.span_style(StyleKey::Text, InlineStyle::TAG, false);
        assert_ne!(tag, text);
        assert_eq!(tag.bg, Some(Color::rgb(0x20, 0x20, 0x20)));
        for designed in Theme::builtins() {
            let h = designed.styles[StyleKey::Highlight as usize];
            assert!(
                !h.add_modifier.contains(Modifier::REVERSED),
                "{}",
                designed.name
            );
        }
        let extends = "extends = \"gruvbox-dark\"\n";
        let theme = load_str("extends", extends, &mut Vec::new(), 0).unwrap();
        let (_, own) = BUILTIN.iter().find(|(n, _)| *n == "gruvbox-dark").unwrap();
        let gruvbox = load_str("gruvbox-dark", own, &mut Vec::new(), 0).unwrap();
        assert_eq!(
            theme.styles[StyleKey::Tag as usize],
            gruvbox.styles[StyleKey::Tag as usize]
        );
        assert_ne!(
            gruvbox.styles[StyleKey::Tag as usize],
            gruvbox.styles[StyleKey::CodeInline as usize]
        );
    }

    /// The settings popup's slots, in every built-in with and without its background: values
    /// read on their field, labels and marks on the popup and on the focused row, and the field,
    /// the focused row and the popup tell apart.
    #[test]
    fn settings_slots_read_in_every_builtin() {
        for designed in Theme::builtins() {
            for theme in [designed.clone(), designed.with_bg(false)] {
                let name = &theme.name;
                let fg = |k| theme.style(k).fg.unwrap();
                let bg = |k| theme.style(k).bg.unwrap();
                let (popup, focus, field) = (
                    bg(StyleKey::Popup),
                    bg(StyleKey::SettingsFocus),
                    bg(StyleKey::SettingsField),
                );
                assert_eq!(bg(StyleKey::SettingsSwitchOn), field, "{name}");
                assert_eq!(bg(StyleKey::SettingsSwitchOff), field, "{name}");
                for (what, a, b) in [
                    ("field and popup", field, popup),
                    ("field and focus", field, focus),
                    ("focus and popup", focus, popup),
                ] {
                    assert!(contrast(a, b) > 1.05, "{name}: {what} {a:?} {b:?}");
                }
                for (what, key, on, min) in [
                    ("value", StyleKey::SettingsField, field, 4.5),
                    ("switch on", StyleKey::SettingsSwitchOn, field, 3.0),
                    ("switch off", StyleKey::SettingsSwitchOff, field, 1.8),
                    (
                        "choice",
                        StyleKey::SettingsChoice,
                        bg(StyleKey::SettingsChoice),
                        3.0,
                    ),
                    ("label", StyleKey::SettingsLabel, popup, 3.0),
                    // bold: WCAG asks 3 of bold text; tokyonight-day's own popup text is at 3.99
                    ("focused label", StyleKey::SettingsFocus, focus, 3.5),
                    ("mark", StyleKey::SettingsChanged, popup, 2.5),
                    ("focused mark", StyleKey::SettingsChanged, focus, 2.0),
                ] {
                    let ratio = contrast(fg(key), on);
                    assert!(ratio >= min, "{name}: {what} {ratio:.2} < {min}");
                }
                // on and off differ in lightness, not only in hue; the knob's side and the word
                // beside it say which, for eyes that tell neither
                let (on, off) = (
                    fg(StyleKey::SettingsSwitchOn),
                    fg(StyleKey::SettingsSwitchOff),
                );
                assert!(contrast(on, off) > 1.2, "{name}: on and off look alike");
            }
        }
    }

    /// The mark on a file changed on disk (FEAT-014) reads on the file name's background, and
    /// isn't the name's own color, in every built-in with and without its background.
    #[test]
    fn changed_mark_reads_on_the_file_name_in_every_builtin() {
        for designed in Theme::builtins() {
            for theme in [designed.clone(), designed.with_bg(false)] {
                let name = &theme.name;
                let (file, mark) = (
                    theme.style(StyleKey::StatusFile),
                    theme.style(StyleKey::StatusChanged),
                );
                assert_eq!(mark.bg, file.bg, "{name}: the mark sits on the file name");
                let ratio = contrast(mark.fg.unwrap(), file.bg.unwrap());
                assert!(ratio >= 3.0, "{name}: mark {ratio:.2} < 3");
                assert_ne!(mark.fg, file.fg, "{name}: the mark looks like the name");
            }
        }
    }

    /// Where a jump landed shows against the page and a code block's background, and what lands
    /// there still reads on it: text, headings, a footnote's label, a link. Each keeps WCAG's 4.5
    /// (text) or 3 (the rest), or, where the theme's own page gives it less (the light themes'
    /// headings), three quarters of that. The first heading level paints its own background,
    /// which the tint leaves alone.
    #[test]
    fn landing_tint_reads_in_every_builtin() {
        for theme in Theme::builtins() {
            let name = &theme.name;
            let page = theme.style(StyleKey::Text).bg.unwrap();
            let tint = theme.style(StyleKey::Landed).bg.unwrap();
            let shows = contrast(tint, page);
            assert!(shows >= 1.15, "{name}: the tint barely shows, {shows:.2}");
            // a code line is tinted on its block's background
            let block = theme.style(StyleKey::CodeBlock).bg.unwrap();
            let on_code = contrast(tint, block);
            assert!(
                on_code >= 1.15,
                "{name}: on code the tint barely shows, {on_code:.2}"
            );
            // an item's bytes in a view: its content in the tint, its header as selected (ACT-006)
            let header = theme.style(StyleKey::Selection).bg.unwrap();
            let apart = contrast(header, tint);
            assert!(apart >= 1.1, "{name}: header and content alike, {apart:.2}");
            assert!(contrast(header, block) >= 1.15, "{name}: the header's");
            for (key, min) in [
                (StyleKey::Text, 4.5),
                (StyleKey::H2, 3.0),
                (StyleKey::H3, 3.0),
                (StyleKey::FootnoteLabel, 3.0),
                (StyleKey::Link, 3.0),
            ] {
                let fg = theme.style(key).fg.unwrap();
                let (on_page, on_tint) = (contrast(fg, page), contrast(fg, tint));
                let min = f64::min(min, 0.75 * on_page);
                assert!(
                    on_tint >= min,
                    "{name}: {} {on_tint:.2} < {min:.2}",
                    key.path()
                );
            }
        }
    }

    #[test]
    fn style_paths_are_unique() {
        for (i, a) in StyleKey::ALL.iter().enumerate() {
            for b in &StyleKey::ALL[i + 1..] {
                assert_ne!(a.path(), b.path());
            }
        }
    }

    #[test]
    fn index_helpers() {
        assert_eq!(StyleKey::H3.heading_level(), Some(2));
        assert_eq!(StyleKey::Emph.heading_level(), None);
        assert_eq!(StyleKey::GutterStagedDeleted.gutter_index(), Some(5));
    }
}
