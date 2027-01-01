//! The message architecture (ADR-19, architecture §10). Every input is a [`Msg`];
//! [`update`] is the only place state changes and performs no I/O. Effects are [`Cmd`]s that the
//! effect runner executes, feeding results back as messages.

mod decodable;
mod diffs;
mod effects;
mod find;
mod follow;
mod handoff;
mod imaging;
mod input;
mod keymap;
mod load;
mod manpage;
mod nav;
mod picker;
mod run;
mod save;
mod selecting;
mod settings;
mod sort;
mod spares;
mod symbols;
mod watch;

use std::ffi::OsString;
use std::mem;
use std::path::PathBuf;
use std::sync::Arc;

use crate::config::{DiagramStyle, LiveReload, Underline};
use crate::doc::{
    BlockKind, CodeBlock, CodeId, Dialect, Doc, Embeds, Flavor, LineRange, LinkId, LinkKind, Rest,
    Spliced, UnitId, Vault,
};
use crate::filetype::{FileType, Typing};
use crate::git::{self, LineMarks};
use crate::grid::Carry;
use crate::highlight::{self, CodeSpans, Epoch, Grown, Highlights, Job, LineLexer, SyntaxTheme};
use crate::images::{self, Encoded, Graphics, ImageCache, ImageKey, ImageMode, Probe, Proto, Wire};
use crate::layout::{
    self, ImageFit, Layout, LayoutParams, LineCol, LineNumbers, Measure, PropertiesMode, RowKind,
    TableMode,
};
use crate::links::{LocalTarget, Resolved};
use crate::search::{NewUnits, SearchMap};
use crate::select::{self, CopyOn, Selection};
use crate::source::Source;
use crate::text::{Tail, Text};
use crate::theme::{Glyphs, Theme};

pub use decodable::{AT_ONCE, Decodable, Found, Look};
pub(crate) use effects::size_past;
pub use effects::{
    Effects, Head, Load, MAX_DOC_BYTES, Shown, StdinRest, cut_to_head, editor_command, load_doc,
    load_doc_head, osc52, read_capped, read_head,
};
pub use find::{Listing, Outline, OutlineEntry, Prompt, Search};
pub(crate) use follow::Compared;
pub use follow::Shed;
pub use imaging::{ImageFile, ImageView};
pub use input::{Cursor, Input};
pub use keymap::{Action, Bindings, Key, KeySeq, Keymap};
pub use load::{Discarded, Prepare, Prepared, prepare};
use nav::{Entry, Nav};
pub use nav::{LinkState, READING};
pub use picker::{Choice, Menu, Picker, Picking, Target};
pub use run::{PAD_BELOW, arenas, one_arena, padded_top, run_tui};
pub(crate) use run::{draw_frame, init_terminal, restore_terminal, wait_for_key};
pub use save::Saving;
use settings::{Change, ConfigUse};
pub use settings::{Hit, MIN_WIDTH, NextStart, Row, SettingsPopup, Value};
pub use watch::Watcher;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Size {
    pub w: u16,
    pub h: u16,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Dir {
    Next,
    Prev,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ScrollBy {
    Rows(i32),
    HalfPage(Dir),
    Page(Dir),
    Top,
    Bottom,
}

/// Columns per `←`/`→` press.
pub const CODE_X_STEP: i16 = 8;

/// The result of a pure computation done off-thread. Recordings keep only the marker, and replay
/// recomputes the value from state when it reaches `update` without one (ADR-19).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Computed<T>(pub Option<T>);

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Msg {
    // terminal and session
    Init {
        size: Size,
    },
    /// The terminal can show images: its protocol, its font's cell size in pixels, how kitty
    /// images reach it, and what it does with the others in rows that move. Sent after `Init`
    /// when images are on.
    Graphics {
        proto: Proto,
        cell: Size,
        wire: Wire,
        carry: Carry,
    },
    Resize {
        size: Size,
    },
    Open {
        path: PathBuf,
    },
    // user intents, produced by the keymap; keys never reach update
    Scroll {
        by: ScrollBy,
    },
    JumpHeading {
        dir: Dir,
    },
    ToggleTableMode,
    /// `s`: the outline, listing the columns of the first table on screen to sort it by.
    SortOpen,
    /// In the column list: the columns of the next or previous table on screen instead.
    SortTable {
        dir: Dir,
    },
    ToggleCodeWrap,
    /// `p`: show or hide a note's properties (ADR-46).
    ToggleProperties,
    /// `#`: show or hide line numbers for the kind of file shown.
    ToggleLineNumbers,
    /// `B`: the theme's background, or the terminal's.
    ToggleThemeBg,
    /// `M`: capture the mouse, or leave it to the terminal's selection.
    ToggleMouse,
    /// Shift every code block sideways, in no-wrap mode.
    ScrollCodeX {
        by: i16,
    },
    FocusLink {
        dir: Dir,
    },
    Follow,
    /// `F`: the bottom, staying there as the input grows (FEAT-027); again, stop.
    Tail,
    /// A left click on the screen's cell `col`, `row`, released where it was pressed: the link
    /// drawn there is followed, as `Enter` follows the focused one, or else the picker's menu opens
    /// for the JSON, encoded data or commit there (ACT-002).
    Click {
        col: u16,
        row: u16,
    },
    /// The left button pressed on the screen's cell `col`, `row` (ADR-38): a drag from here
    /// selects text. `count` is 2 or 3 for the second or third press in quick succession on the
    /// cell, which selects the word there, or the whole paragraph, code line or cell.
    Press {
        col: u16,
        row: u16,
        count: u8,
    },
    /// The left button dragged to the screen's cell `col`, `row`: the selection runs from the
    /// press to here.
    Drag {
        col: u16,
        row: u16,
    },
    /// The left button let go after a drag or a double or triple press: with
    /// `copy_on = "select"`, the selection is copied.
    Release,
    /// `Esc`: clear the selection, or quit when there is none.
    Cancel,
    Back,
    /// `Shift-Backspace`: back past the places in this file, to the last one in another.
    BackFile,
    Forward,
    OpenOutline,
    /// `l`: the outline, listing the links.
    OpenLinks,
    OutlineFilter {
        text: String,
        cursor: Cursor,
    },
    OutlineMove {
        by: i32,
    },
    OutlinePick,
    OutlineClose,
    SearchOpen,
    /// The whole pattern typed so far, and where the cursor is in it.
    SearchInput {
        pattern: String,
        cursor: Cursor,
    },
    SearchSubmit,
    SearchCancel,
    SearchNext {
        dir: Dir,
    },
    /// `]c` / `[c`: the next or previous run of changed rows.
    JumpChange {
        dir: Dir,
    },
    /// Read the file again, keeping the place, and refresh the gutter.
    Reload,
    /// `T`: the outline, listing the themes.
    OpenThemes,
    /// In the theme list: the dark themes (`Prev`, `←`) or the light ones (`Next`, `→`).
    ThemesTone {
        dir: Dir,
    },
    /// `?`: the help overlay, which lists the keys.
    Help,
    HelpScroll {
        by: i32,
    },
    HelpClose,
    /// `e`: hand the file to `$VISUAL` / `$EDITOR` at the current line (ADR-18).
    Edit,
    /// `y`: copy the selection, or else the focused link's target, or the code block on screen,
    /// through OSC 52.
    Yank,
    /// `a`: label the JSON and the commits' hashes on screen to pick from, or with text selected,
    /// open the menu of what can be done with what is in it (ACT-002, ACT-005).
    PickOpen,
    /// In the labels: a letter of one, which opens its menu once it's whole.
    PickType {
        letter: char,
    },
    /// In the labels: `Backspace`, taking back a letter typed.
    PickErase,
    /// In the picker's menu: select another action.
    PickMove {
        by: i32,
    },
    /// In the picker, a left click on the screen's cell `col`, `row`: the action or the target
    /// there, and anywhere else, close it.
    PickClick {
        col: u16,
        row: u16,
    },
    /// In the picker's menu, `Enter`: do the selected action.
    PickDo,
    /// `Esc` in the picker.
    PickClose,
    /// `S`: offer to save the settings in effect to the config file, listing what changes.
    SaveConfig,
    /// In the save box: write the file.
    SaveConfirm,
    /// In the save box: close it, writing nothing.
    SaveCancel,
    /// `F2`, `,`: the settings popup, each option with its value, changed in place.
    OpenSettings,
    /// In the settings: focus another row.
    SettingsMove {
        by: i32,
    },
    /// In the settings, `Space`/`Enter`: flip the focused switch, take its next choice, or open
    /// the theme list.
    SettingsFlip,
    /// In the settings, `←`/`→`: a switch off or on, the previous or the next choice.
    SettingsStep {
        dir: Dir,
    },
    /// In the settings: a digit typed into the prose width.
    SettingsDigit {
        digit: u8,
    },
    /// In the settings: `Backspace` in the prose width.
    SettingsErase,
    /// A left click in the settings, on the screen's cell `col`, `row`.
    SettingsClick {
        col: u16,
        row: u16,
    },
    /// `a`: close the settings, keeping the changes for the session.
    SettingsKeep,
    /// `s`: close the settings, keeping the changes and saving them to the config file.
    SettingsSave,
    /// `Esc`: close the settings, putting back the settings they opened with.
    SettingsCancel,
    /// `C-z`, in every mode: give the terminal back and stop, as a shell's job control does,
    /// until `fg` (unix).
    Suspend,
    Quit,
    // world → app: the payload is recorded, because these read the outside world
    DocLoaded {
        path: Source,
        /// Milliseconds since the epoch, when known.
        mtime: Option<u64>,
        text: Text,
        /// The Obsidian vault the file is in, if any, which with the `flavor` setting decides how
        /// a note is read (ADR-45).
        vault: Vault,
        /// The notes its embeds name, and theirs, read with it to be transcluded (OBS-007).
        embeds: Embeds,
        /// The document parsed and laid out by the loader (O-32); recorded as a marker only.
        doc: Computed<Prepared>,
    },
    DocFailed {
        path: Source,
        error: String,
    },
    /// The local targets of a document's links, in the order `Cmd::ResolveLinks` asked.
    LinksResolved {
        doc_gen: u64,
        /// The first of them among the document's, for those a growing one added: none for all.
        from: Option<u32>,
        resolved: Vec<Resolved>,
    },
    /// Handing a file or URL to the system's opener failed.
    OpenFailed {
        target: String,
        error: String,
    },
    /// `git diff HEAD` and `git diff` of a document's file (ADR-06). Only sent inside a
    /// repository; `untracked` means the file isn't in the index, and the diffs are empty.
    GitDiff {
        doc_gen: u64,
        untracked: bool,
        total: Arc<str>,
        unstaged: Arc<str>,
    },
    /// The diff from a document's file as `commit` left it to the working tree's (ACT-004); not
    /// `known`, and empty, when git doesn't know the commit.
    GitSince {
        doc_gen: u64,
        commit: String,
        known: bool,
        diff: Arc<str>,
    },
    /// A hash in a document may name a commit (ACT-005): it, or the working directory, is in a
    /// repository. Not sent when neither is.
    InRepo {
        doc_gen: u64,
    },
    /// The headers of a document's images, in the order `Cmd::ProbeImages` asked.
    ImagesProbed {
        doc_gen: u64,
        probes: Vec<Probe>,
    },
    /// The image `Cmd::UnpackImage` asked for is in a file, `w`×`h` pixels upright (ACT-040). `OpenFailed` when it
    /// isn't.
    ImageUnpacked {
        asked: u64,
        name: String,
        path: PathBuf,
        mtime: Option<u64>,
        w: u32,
        h: u32,
    },
    /// The editor `Cmd::SpawnEditor` started has exited; `-1` when a signal ended it.
    EditorExited {
        status: i32,
    },
    /// The watched file's modification time or its size changed (ADR-26, RLD-013).
    FileChanged {
        path: PathBuf,
        mtime: Option<u64>,
    },
    /// Stdin has more to read since it was last read, or has `ended` (PGR-008, FEAT-027).
    StdinGrew {
        ended: bool,
    },
    /// `more`, whole lines read of `path` past the `from` bytes read of it before (FEAT-027).
    Appended {
        path: Source,
        from: u64,
        more: Tail,
    },
    /// The config file, read for `S`: a missing one reads as the file ada would write.
    ConfigRead {
        path: PathBuf,
        text: Arc<str>,
    },
    /// `Cmd::WriteConfig` wrote the config file.
    ConfigWritten {
        path: PathBuf,
    },
    /// Reading or writing the config file failed.
    ConfigFailed {
        error: String,
    },
    // pure computation done off-thread: recorded as a marker only
    Highlighted {
        doc_gen: u64,
        block: CodeId,
        /// For the block's first lines only, while the worker goes on (O-05): how many.
        lines: Option<u32>,
        spans: Computed<Arc<CodeSpans>>,
    },
    /// An image decoded and encoded for the terminal, `size` cells big. Replay can't recompute
    /// it, as image bytes aren't recorded, so a replayed image stays a placeholder.
    ImageReady {
        path: PathBuf,
        mtime: Option<u64>,
        size: Size,
        image: Computed<Result<Encoded, String>>,
    },
    /// What the units of a [`Look`] have that can be decoded (ACT-042). A replay finds it before each
    /// frame.
    DecodableFound {
        doc_gen: u64,
        asked: u64,
        found: Computed<Vec<(UnitId, Found)>>,
    },
}

impl Msg {
    /// Messages that carry results from the outside world. `--replay-live` skips them and
    /// re-executes the commands that produced them instead.
    pub fn is_world(&self) -> bool {
        matches!(
            self,
            Msg::DocLoaded { .. }
                | Msg::DocFailed { .. }
                | Msg::LinksResolved { .. }
                | Msg::OpenFailed { .. }
                | Msg::GitDiff { .. }
                | Msg::GitSince { .. }
                | Msg::InRepo { .. }
                | Msg::ImagesProbed { .. }
                | Msg::ImageUnpacked { .. }
                | Msg::EditorExited { .. }
                | Msg::FileChanged { .. }
                | Msg::StdinGrew { .. }
                | Msg::Appended { .. }
                | Msg::ConfigRead { .. }
                | Msg::ConfigWritten { .. }
                | Msg::ConfigFailed { .. }
        )
    }

    /// Messages that commands produce: world results, and computed ones. `--replay-live` skips
    /// them, since its re-executed commands produce them again.
    pub fn is_result(&self) -> bool {
        self.is_world()
            || matches!(
                self,
                Msg::Highlighted { .. } | Msg::ImageReady { .. } | Msg::DecodableFound { .. }
            )
    }

    /// Messages after which the terminal's input isn't ada's until the main loop says so: the
    /// editor's while it runs, the shell's while ada is suspended.
    pub fn hands_over_terminal(&self) -> bool {
        matches!(self, Msg::Edit | Msg::Suspend)
    }

    /// Messages that would start a load, or that `update` turns away while a navigation waits
    /// for its document, or a cached one shown again for its file's check (RLD-007): the
    /// interactive loop holds them until it has arrived (O-32).
    pub fn waits_for_load(&self) -> bool {
        matches!(
            self,
            Msg::Open { .. }
                | Msg::Follow
                | Msg::Back
                | Msg::BackFile
                | Msg::Forward
                | Msg::Reload
                | Msg::FileChanged { .. }
                | Msg::StdinGrew { .. }
                | Msg::Appended { .. }
                | Msg::EditorExited { .. }
        )
    }

    /// Changes in the settings popup that may open the theme list: the input thread waits to
    /// hear whether they did, to hand it the keys.
    pub fn may_list_themes(&self) -> bool {
        matches!(
            self,
            Msg::SettingsFlip | Msg::SettingsStep { .. } | Msg::SettingsClick { .. }
        )
    }

    /// The picker's messages (ACT-002), and a click, which may open its menu: the input thread waits
    /// to hear what each left open, to read the next key for it.
    pub fn picks(&self) -> bool {
        matches!(
            self,
            Msg::Click { .. }
                | Msg::PickOpen
                | Msg::PickType { .. }
                | Msg::PickErase
                | Msg::PickMove { .. }
                | Msg::PickClick { .. }
                | Msg::PickDo
                | Msg::PickClose
        )
    }

    /// Messages that leave the image view open: results, and the terminal's own.
    fn keeps_view(&self) -> bool {
        self.is_result()
            || matches!(
                self,
                Msg::Init { .. }
                    | Msg::Graphics { .. }
                    | Msg::Resize { .. }
                    | Msg::Open { .. }
                    | Msg::Suspend
            )
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Cmd {
    /// Read a document. A navigation's goes to the effect runner's loader, which also parses it
    /// and lays it out for `prepare`, off the UI thread, while the document on screen answers
    /// (O-32); a reload's it parses only, laid out as installed (MEM-020), and so the one that
    /// checks a cached document already on screen (RLD-007). The first, with nothing on screen to
    /// answer, is read at once: the UI thread `wait`s.
    LoadDoc {
        source: Source,
        prepare: Box<Prepare>,
        wait: bool,
    },
    Highlight(Job),
    /// Highlighting is wanted only for this document and these rules from now on: the worker
    /// drops other jobs, and stops the one running if it's another's (O-05).
    HighlightOnly(Epoch),
    /// Find the files a document's links name, each relative to the file it's in: the
    /// document's, or a note transcluded into it (OBS-007). Those of a `commit` shown (ACT-005)
    /// are relative to the top of the worktree it's in. A document that grew asks for those its new
    /// lines name first, numbered `from` that one on (PGR-015); any other for all, without it.
    ResolveLinks {
        doc_gen: u64,
        from: Option<u32>,
        targets: Vec<(PathBuf, LocalTarget)>,
        commit: Option<String>,
    },
    /// Hand a file or URL to the desktop's opener: `xdg-open`, `open` on macOS, `ShellExecuteW`
    /// on Windows.
    OpenWithSystem(OsString),
    /// Diff a document's file against the index and `HEAD`, off the UI thread.
    RunGit {
        doc_gen: u64,
        path: PathBuf,
    },
    /// Diff a document's file against what `commit` left it as, off the UI thread (ACT-004).
    GitSince {
        doc_gen: u64,
        path: PathBuf,
        commit: String,
    },
    /// Look for a repository that a hash in a document may be from (ACT-005): that of `file`, the
    /// one it is or is made from, or the working directory's.
    FindRepo {
        doc_gen: u64,
        file: Option<PathBuf>,
    },
    /// Read the headers of the images a document's links lead to.
    ProbeImages {
        doc_gen: u64,
        paths: Vec<PathBuf>,
    },
    DecodeImage(images::Job),
    /// Look for what can be decoded in lines too long for the UI thread (ACT-042).
    FindDecodable(Look),
    /// Write the image that `text` holds, in base64 or hex, to a file of its own, off the UI thread (ACT-040).
    /// `asked` says at which of the user's intents, and `name` what it's called.
    UnpackImage {
        asked: u64,
        name: String,
        text: String,
    },
    /// Run the editor on `file` at `line`, in the foreground, with the terminal handed over.
    SpawnEditor {
        file: PathBuf,
        line: u32,
    },
    /// Put text on the system clipboard through the terminal (OSC 52).
    Osc52(String),
    /// Capture the mouse, or give it back to the terminal.
    Mouse(bool),
    /// Watch `path` for changes, through inotify or by polling its modification time (ADR-26),
    /// and by polling, `embeds`, the notes it transcludes (OBS-007). Replaces the files watched
    /// before. The loader sets it (RLD-008). A `followed` file shows sooner while it is
    /// written to without a pause (RLD-011).
    Watch {
        path: PathBuf,
        mtime: Option<u64>,
        embeds: Vec<(PathBuf, Option<u64>)>,
        followed: bool,
    },
    /// Stop watching, with live reload turned off.
    Unwatch,
    /// Free what a navigation let go of, on the loader (O-034).
    Discard(Discarded),
    /// Take the whole lines read of stdin since it was last read (FEAT-027): `Appended`. With `shed`,
    /// its text is without its escapes from then on.
    TakeStdin {
        shed: Option<Shed>,
    },
    /// Read the whole lines a followed file grew by past `text`, the document's (FEAT-027), on the
    /// loader: `Appended`, from `u64::MAX` when the file no longer holds that text (RLD-010) or its
    /// name holds another file now.
    ReadOn {
        path: PathBuf,
        text: Text,
    },
    /// Read the config file, for `S` to compare the settings in effect with.
    ReadConfig(PathBuf),
    /// Write the config file. Only the interactive loop does: a replay never touches it.
    WriteConfig {
        path: PathBuf,
        text: String,
    },
    /// Stop the process group with the terminal handed back, and take it again on `SIGCONT`.
    Suspend,
    Quit,
}

impl Cmd {
    /// Commands no frame shows anything of: the interactive loop runs them once the frame is out,
    /// so none waits for a thread to start or wake (INIT-006). Among them any a load asks for that
    /// the effect runner answers at once: a message ahead of a large document's first frame has all
    /// of it laid out first (LAY-014), which `FindRepo`'s answer did in every repository, 2 → 8 ms
    /// for a 2 MB note.
    pub(super) fn waits_for_frame(&self) -> bool {
        matches!(
            self,
            Cmd::FindRepo { .. }
                | Cmd::ResolveLinks { .. }
                | Cmd::RunGit { .. }
                | Cmd::GitSince { .. }
                | Cmd::Watch { .. }
                | Cmd::Unwatch
                | Cmd::Discard(_)
        )
    }
}

/// Settings fixed for the session: the command line over the config file.
#[derive(Clone, Debug)]
pub struct Config {
    pub max_width: Option<u16>,
    /// Scroll to this source line on the first load.
    pub start_line: Option<u32>,
    /// Whether to query the terminal for image support. Only the TUI reads it.
    pub images: ImageMode,
    /// What a change to the file on disk does: reload, mark it, or nothing. The settings popup
    /// changes it for the session.
    pub live_reload: LiveReload,
    /// Leave the last frame on the screen on quit.
    pub keep_screen: bool,
    /// Whether the theme draws its own background, or leaves the terminal's.
    pub theme_bg: bool,
    /// Capture the mouse to start with: the wheel scrolls, and a click follows a link or opens the
    /// picker's menu.
    pub mouse: bool,
    /// When a selection is copied: on `y`, or as it's made.
    pub copy_on: CopyOn,
    /// The table layout, code wrapping and line numbers to start with.
    pub table_mode: TableMode,
    pub code_wrap: bool,
    pub line_numbers: LineNumbers,
    /// How a note's properties start: `[markdown] properties` (ADR-46).
    pub properties: PropertiesMode,
    pub keys: Bindings,
    /// The config file, for the help to point at.
    pub file: Option<PathBuf>,
    /// The type `-l` gives the file ada opened, over what its name and contents say. Files
    /// reached by a link are typed as usual. The path is as typed until [`Msg::Open`] opens it.
    pub language: Option<(PathBuf, FileType)>,
    /// Which markdown notes are read as: `--flavor` over `[markdown] flavor` (ADR-45).
    pub flavor: Flavor,
    /// `-f`: start at the end, following the input as it grows (FEAT-027).
    pub follow: bool,
    /// How diagrams' lines are drawn, over each theme's (DG-015). The settings popup changes it
    /// for the session.
    pub diagram_lines: DiagramStyle,
    /// What can be decoded that is underlined (ACT-042). The settings popup changes it for the
    /// session.
    pub underline: Underline,
}

impl Config {
    /// The type `-l` forces on `source`, if any, or the one of what makes it from another document
    /// (ADR-53), if it's always the same.
    pub fn forced_type(&self, source: &Source) -> Option<FileType> {
        if let Some(derived) = source.derived() {
            return derived.action.filetype();
        }
        self.language
            .as_ref()
            .filter(|(p, _)| p == source.as_path())
            .map(|&(_, t)| t)
    }
}

impl Default for Config {
    fn default() -> Self {
        Self {
            max_width: None,
            start_line: None,
            theme_bg: true,
            mouse: true,
            copy_on: CopyOn::Yank,
            images: ImageMode::default(),
            live_reload: LiveReload::Auto,
            keep_screen: true,
            table_mode: TableMode::Auto,
            code_wrap: true,
            line_numbers: LineNumbers::Off,
            properties: PropertiesMode::Show,
            keys: Bindings::default(),
            file: None,
            language: None,
            flavor: Flavor::Auto,
            follow: false,
            diagram_lines: DiagramStyle::Theme,
            underline: Underline::Off,
        }
    }
}

/// A document laid out head first is this many bytes or more (LAY-014). A smaller one lays out in
/// a few tenths of a millisecond at most (S's 12 KB in ~0.05), and head first only split what
/// came for its first frame, the code's colors and the terminal's answer, into frames of their
/// own: S's first paint +2% of its instructions, a frame's.
const HEAD_FROM: usize = 64 << 10;

/// One loaded document with its layouts: the current one and, unless the document is big, the
/// previous one, so toggling back and forth during a resize drag stays cheap (MEM-031). A
/// reload's document comes from the loader parsed only, and is laid out as it's installed
/// (MEM-020).
pub struct Document {
    pub source: Source,
    /// Markdown, an image, or code: what the file holds decides how it's parsed and laid out.
    pub filetype: FileType,
    /// How it was read, if markdown (ADR-45).
    pub dialect: Dialect,
    /// The file's [`mtime_of`](crate::images::mtime_of) when it was read.
    pub mtime: Option<u64>,
    /// The text as read, which grows in place as a growing input is followed (FEAT-027).
    pub text: Text,
    /// The notes its embeds name, as the load read them (OBS-007): transcluded in `doc`, and
    /// watched with the file.
    pub embeds: Embeds,
    pub doc: Doc,
    /// What is left to read of a note parsed to its first screen (PAR-027): `doc` is its head, laid
    /// out head first, until [`Document::read_rest`].
    rest: Option<Rest>,
    measure: Measure,
    pub layout: Layout,
    /// The layout before this one, which a resize back swaps in. Never a big document's
    /// ([`nav::BIG`]).
    prev: Option<Layout>,
    /// False while `layout` is an empty one: the loader parsed a reload's document only, which
    /// `install` lays out in the buffers of the layout it replaces (MEM-020), or a cached document
    /// gave its layout up (MEM-038).
    laid_out: bool,
    pub generation: u64,
    /// Where each link leads, indexed by [`LinkId`].
    pub links: Vec<LinkState>,
    /// The searchable text, built once the search prompt opens ([`State::ready_search`]) or on the
    /// first search or selection.
    search_map: Option<SearchMap>,
    /// The git gutter; `None` outside a repository, or until git answers.
    pub marks: Option<LineMarks>,
    /// What the commit over it in the diff it was followed from changed in it (ACT-004): what the
    /// gutter shows in place of the uncommitted changes.
    change: Option<Arc<git::Change>>,
    /// There is a repository that a hash in it may name a commit of (ACT-005).
    in_repo: bool,
    /// What can be decoded in the rows drawn so far, when that is underlined (ACT-042).
    pub decodable: Decodable,
    /// The image files links lead to, indexed by [`LinkId`], once their headers are read.
    pub images: Vec<Option<ImageFile>>,
    /// Which of its files, its own and those it transcludes, changed on disk since they were read,
    /// with `live_reload = "notify"` (FEAT-014): the status bar marks it until it is read again.
    pub changed: Vec<PathBuf>,
    /// A diff's files and commits, read on the first `n` or `o`.
    diff_files: std::sync::OnceLock<Vec<diffs::DiffFile>>,
    /// A man page's sections and subsections, read on the first `o` (X-188).
    chapters: std::sync::OnceLock<Vec<manpage::Chapter>>,
    /// A source file's definitions, read on the first `o` (FEAT-034).
    symbols: std::sync::OnceLock<Vec<symbols::Symbol>>,
    /// A diff's reading of its paths and hunks as links (FEAT-029, FEAT-030), which goes on as
    /// it grows: one ada colors, or one in git's colors (FEAT-032).
    paths: Option<diffs::PathScan>,
    /// The keys a whole file's block had as it grew (FEAT-027), oldest first, with the bytes of
    /// its highlighting's text then: those since the one it shows meanwhile
    /// ([`layout::CodeInfo::was`]), whose highlighting hadn't come when the block grew again.
    grew: Vec<(u64, u32)>,
    /// How piped text without a type of `-l`'s was typed, to type it again as it grows (PGR-013).
    typing: Option<Typing>,
    /// Its type no longer changes and `text` is what it shows, as stdin's reader now gives it
    /// ([`Document::shed_escapes`]).
    shed: bool,
    /// The targets of its links, once it grew by some.
    targets: Option<nav::Targets>,
}

/// What a load read beside a document's text: the file's modification time, the Obsidian vault
/// it's in (ADR-45), and the notes its embeds name (OBS-007).
type Loaded = (Option<u64>, Vault, Embeds);

/// How a document is read: the type `-l` forces, the markdown's dialect (ADR-45), the notes its
/// embeds name (OBS-007), and the rows its first frame needs when it's laid out head first
/// ([`State::head_rows`]), which a note is parsed to first (PAR-027).
type Read = (Option<FileType>, Dialect, Embeds, Option<u32>);

/// The lines a note is parsed to for each row its first frame needs (PAR-027): a paragraph's lines
/// join into fewer rows, blank ones and comments into none. Where they still give too few rows the
/// note is read whole before its frame; a line more costs the frame ~65 ns (XL's).
const LINES_A_ROW: u32 = 4;

/// What [`Document::append`] did with the lines a document grew by.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Growth {
    /// Nothing: it must be read again whole.
    Not,
    /// Laid them out after the rows it had.
    After,
    /// Took them and laid out the whole document again, as when its line numbers grew a digit.
    LaidOutAgain,
}

impl Document {
    /// Whether the document is `text`, with `embeds`, read in `dialect`: what a load of the same
    /// file finds, if it needn't be parsed again.
    fn reads(&self, text: &str, embeds: &Embeds, dialect: Dialect) -> bool {
        *self.text == *text && self.embeds == *embeds && self.dialect == dialect
    }

    fn new(
        source: Source,
        mtime: Option<u64>,
        text: Text,
        glyphs: &Glyphs,
        params: LayoutParams,
        generation: u64,
        read: Read,
    ) -> Self {
        let head = read.3;
        let mut doc = Self::parsed(source, mtime, text, glyphs, params, generation, read);
        doc.lay_out_parsed(glyphs, params, None, head);
        doc
    }

    /// [`Document::new`] without its layout, which [`Document::lay_out_parsed`] makes: with a head
    /// to lay out, a note is parsed to its first screen only (PAR-027).
    fn parsed(
        source: Source,
        mtime: Option<u64>,
        text: Text,
        glyphs: &Glyphs,
        params: LayoutParams,
        generation: u64,
        (forced, dialect, embeds, head): Read,
    ) -> Self {
        let path = source.as_path();
        // stdin typed by its text, typed again as it grows (PGR-013)
        let sniffed = forced.is_none() && source.is_stdin() && !crate::hexview::is_view(&text);
        let typing = sniffed.then(|| Typing::of(path, &text));
        let filetype = match (&typing, source.derived()) {
            (Some(typing), _) => typing.filetype(),
            // the path is its origin's, which says nothing of it
            (None, Some(derived)) if forced.is_none() => derived.action.type_of(&text),
            _ => FileType::read_as(forced, path, &text),
        };
        let doc = match head {
            Some(rows) => {
                let lines = rows.saturating_mul(LINES_A_ROW);
                filetype.parse_head(path, &text, dialect, &embeds, lines)
            }
            None => (filetype.parse_shared(path, &text, dialect, &embeds), None),
        };
        let read = (filetype, dialect, embeds, doc);
        let mut doc = Self::with_doc(source, mtime, text, glyphs, params, generation, read);
        doc.typing = typing;
        doc
    }

    /// [`Document::parsed`], its IR `doc` made already, with what is left to read of it: `text` as a
    /// file of `filetype` reads in `dialect`, with `embeds`.
    fn with_doc(
        source: Source,
        mtime: Option<u64>,
        text: Text,
        glyphs: &Glyphs,
        params: LayoutParams,
        generation: u64,
        (filetype, dialect, embeds, (mut doc, rest)): (
            FileType,
            Dialect,
            Embeds,
            (Doc, Option<Rest>),
        ),
    ) -> Self {
        // a diff kept in git's colors (a word diff, FEAT-032) too, its block's text the input
        // without its escapes: any colored input is read, as a growing one may become a diff
        // and the scan makes links of a diff's shapes only
        let paths = matches!(filetype, FileType::DIFF | FileType::ANSI).then(|| {
            let mut scan = diffs::PathScan::default();
            if let Some(BlockKind::Code(code)) = doc.blocks.first().map(|b| &b.kind) {
                let found = scan.scan(&code.text);
                diffs::add_links(&mut doc, found);
            }
            scan
        });
        let measure = match rest {
            Some(_) => Measure::of_head(&doc, glyphs),
            None => Measure::new(&doc, glyphs),
        };
        let layout = Layout::empty(filetype.params(params));
        let links = nav::initial_links(&doc, rest.is_none());
        let images = vec![None; doc.links.len()];
        Self {
            source,
            filetype,
            dialect,
            mtime,
            text,
            embeds,
            doc,
            rest,
            measure,
            layout,
            prev: None,
            laid_out: false,
            generation,
            links,
            search_map: None,
            marks: None,
            change: None,
            in_repo: false,
            decodable: Decodable::default(),
            images,
            changed: Vec::new(),
            diff_files: std::sync::OnceLock::new(),
            chapters: std::sync::OnceLock::new(),
            symbols: std::sync::OnceLock::new(),
            paths,
            grew: Vec::new(),
            typing: None,
            shed: false,
            targets: None,
        }
    }

    /// Append `more`, whole lines read past the text (FEAT-027), when the document is a file of
    /// text or code that grows in place: its block takes them, laid out after its rows; `whole`
    /// is the text with them, when the reader made it already. [`Growth::Not`], and nothing
    /// changes, when it must be read again whole instead: markdown, a diagram, a text that doesn't
    /// end a line, an empty one.
    fn append(&mut self, more: &str, whole: Option<Text>, glyphs: &Glyphs) -> Growth {
        if !matches!(self.filetype, FileType::Text { .. }) {
            return Growth::Not;
        }
        let Some(BlockKind::Code(code)) = self.doc.blocks.first().map(|b| &b.kind) else {
            return Growth::Not;
        };
        let (from, at) = (self.doc.unit_count, code.text.len());
        let was = (
            code.highlight_text().len() as u32,
            self.layout.code.first().and_then(|info| info.key),
        );
        // a block that shares the text takes it grown, rather than growing a copy
        let same = |t: &Text| t.as_ptr() == self.text.as_ptr() && t.len() == self.text.len();
        let shares = (same(&code.text), code.colors.as_ref().is_some_and(same));
        let colored = (self.filetype == FileType::ANSI).then_some(more);
        let shown = match colored {
            Some(more) => highlight::ansi_shown(more),
            None => self.filetype.shown_text(self.source.as_path(), more),
        };
        let mut text = self.text.clone();
        match whole {
            Some(whole) => text = whole,
            None => text.push_str(more),
        }
        let shared = crate::doc::file::Shared {
            text: shares.0.then(|| text.clone()),
            colors: shares.1.then(|| text.clone()),
        };
        if !crate::doc::file::append(&mut self.doc, (&shown, colored), &shared) {
            return Growth::Not;
        }
        self.text = text;
        if let Some(found) = self.paths.as_mut().map(|scan| scan.scan(&shown)) {
            self.links_found(found);
        }
        self.prev = None;
        self.decodable.grew();
        // the searchable text takes the lines too, if it's built (SRCH-004)
        if !(self.search_map.as_mut()).is_some_and(|map| map.grow(&self.doc)) {
            self.search_map = None;
        }
        self.diff_files = std::sync::OnceLock::new();
        self.chapters = std::sync::OnceLock::new();
        self.symbols = std::sync::OnceLock::new();
        let after = layout::append_lines(
            &mut self.layout,
            &self.doc,
            &self.measure,
            glyphs,
            (from, at),
        );
        if !after {
            self.lay_out_again(glyphs, self.layout.params);
        }
        // what it was highlighted as stays until the new key's comes
        let (at, key) = was;
        self.grew.extend(key.map(|key| (key, at)));
        match after {
            true => Growth::After,
            false => Growth::LaidOutAgain,
        }
    }

    /// Take the links a diff's lines added to it found (FEAT-029): new ones wait for the
    /// resolver; those whose first hunk came lead to its line.
    fn links_found(&mut self, found: diffs::Found) {
        for (link, at) in diffs::add_links(&mut self.doc, found) {
            if let Some(LinkState::Doc { frag, .. }) = self.links.get_mut(link as usize) {
                *frag = Some(format!("L{at}"));
            }
        }
        let n = self.doc.links.len();
        self.links.resize(n, LinkState::Pending);
        self.images.resize(n, None);
    }

    /// Whether `link` shows as a link: a diff's path or hunk does only once it leads to a file
    /// (FEAT-029, FEAT-030), every other link always.
    pub fn shows(&self, link: LinkId) -> bool {
        match self.doc.links.get(link as usize).map(|l| l.kind) {
            Some(LinkKind::Path) => matches!(
                self.links.get(link as usize),
                Some(LinkState::Doc { .. } | LinkState::File(_))
            ),
            _ => true,
        }
    }

    /// The newest key a grown block had whose highlighting is `done` becomes the one it shows
    /// meanwhile, and the older ones' highlighting goes (FEAT-027). The keys it drops.
    fn promote(&mut self, done: impl Fn(u64) -> bool) -> Vec<u64> {
        let Some(info) = self.layout.code.first_mut() else {
            return Vec::new();
        };
        let mut gone = Vec::new();
        if info.key.is_some_and(&done) {
            gone.extend(info.was.take().map(|(k, _)| k));
            gone.extend(self.grew.drain(..).map(|(k, _)| k));
            return gone;
        }
        if let Some(i) = self.grew.iter().rposition(|&(k, _)| done(k)) {
            gone.extend(info.was.map(|(k, _)| k));
            gone.extend(self.grew[..i].iter().map(|&(k, _)| k));
            info.was = Some(self.grew[i]);
            self.grew.drain(..=i);
        }
        gone
    }

    /// The keys of the highlighting it may show: its laid-out blocks', with what a grown one
    /// shows until its own comes and those it had meanwhile (FEAT-027).
    fn code_keys(&self) -> impl Iterator<Item = u64> + '_ {
        let code = self.layout.code.iter();
        code.flat_map(|i| i.key.into_iter().chain(i.was.map(|(k, _)| k)))
            .chain(self.grew.iter().map(|&(k, _)| k))
    }

    /// Whether it is a diff, whose files `n`/`N` and `o` go between (X-174): one ada colors, or
    /// git output in its own colors (a word diff, a plain `git log`) with a commit or a file in
    /// it (PGR-001, PGR-004).
    pub fn is_diff(&self) -> bool {
        match self.filetype {
            FileType::DIFF => true,
            FileType::ANSI => !self.diff_files().is_empty(),
            _ => false,
        }
    }

    /// The text a file that isn't a note shows, its block's: stdin's without its escapes and
    /// what was struck over, not read out of `text` again (PGR-016). Empty for a note.
    fn shown(&self) -> &str {
        match self.doc.blocks.first().map(|b| &b.kind) {
            Some(BlockKind::Code(code)) if code.whole_file => &code.text,
            _ => "",
        }
    }

    /// A diff's files and commits, read on its first `n` or `o`; none for any other document.
    pub(super) fn diff_files(&self) -> &[diffs::DiffFile] {
        match self.filetype {
            FileType::DIFF | FileType::ANSI => {
                self.diff_files.get_or_init(|| diffs::files(self.shown()))
            }
            _ => &[],
        }
    }

    /// Whether it is a view of a file that isn't text, whose items `o` lists (ACT-006).
    pub fn is_view(&self) -> bool {
        self.doc.view.is_some()
    }

    /// Whether it is a man page, whose sections `o` lists (X-188).
    pub fn is_man_page(&self) -> bool {
        self.filetype == FileType::MANPAGE
    }

    /// A man page's sections and subsections; none for any other document.
    pub(super) fn chapters(&self) -> &[manpage::Chapter] {
        if !self.is_man_page() {
            return &[];
        }
        self.chapters
            .get_or_init(|| manpage::chapters(self.shown()))
    }

    /// The language of a source file whose definitions `o` lists (FEAT-034): code in one of
    /// ada's own lexers, but not a diff or a man page, whose `o` lists their own.
    fn source_lang(&self) -> Option<ada_parse::Lang> {
        match self.filetype {
            FileType::Text { lang: Some(name) } => {
                ada_parse::Lang::from_name(name).filter(|&l| symbols::lists(l))
            }
            _ => None,
        }
    }

    /// Whether it is a source file, whose definitions `o` lists (FEAT-034).
    pub fn is_source(&self) -> bool {
        self.source_lang().is_some()
    }

    /// A source file's definitions; none for any other document, nor, unread, for one in a
    /// language that names none (HL-015).
    pub(super) fn symbols(&self) -> &[symbols::Symbol] {
        match self.source_lang().filter(|&l| symbols::names_any(l)) {
            Some(lang) => self
                .symbols
                .get_or_init(|| symbols::symbols(lang, self.shown())),
            None => &[],
        }
    }

    /// The searchable text, built if it isn't yet.
    pub fn search_map(&mut self) -> &SearchMap {
        self.search_view().0
    }

    /// The searchable text and the layout to project matches onto.
    fn search_view(&mut self) -> (&SearchMap, &Layout) {
        let map = self
            .search_map
            .get_or_insert_with(|| SearchMap::build(&self.doc));
        (map, &self.layout)
    }

    /// What a selection is measured against, the searchable text built if it isn't yet.
    fn select_view(&mut self, code_x: LineCol) -> select::View<'_> {
        let map = self
            .search_map
            .get_or_insert_with(|| SearchMap::build(&self.doc));
        select::View {
            doc: &self.doc,
            map,
            layout: &self.layout,
            code_x,
        }
    }

    /// What a selection is measured against, once the searchable text is built.
    pub fn built_select_view(&self, code_x: LineCol) -> Option<select::View<'_>> {
        Some(select::View {
            doc: &self.doc,
            map: self.search_map.as_ref()?,
            layout: &self.layout,
            code_x,
        })
    }

    /// Whether following `link` can't work.
    pub fn is_broken(&self, link: LinkId) -> bool {
        matches!(self.links.get(link as usize), Some(LinkState::Broken(_)))
    }

    fn relayout(&mut self, glyphs: &Glyphs, params: LayoutParams) {
        let params = self.filetype.params(params);
        if self.layout.params == params {
            return;
        }
        // The images' fit shapes no row until an image is measured, so the probe's answer after the
        // first paint (O-06) keeps the rows: laying out again cost XL 38 ms and 16 MiB there.
        let images = LayoutParams {
            images: params.images,
            ..self.layout.params
        };
        if images == params && !self.measure.has_images() {
            self.layout.params = params;
            return;
        }
        self.decodable.laid_out_again();
        let was = self.was();
        if let Some(prev) = &mut self.prev
            && prev.params == params
        {
            mem::swap(&mut self.layout, prev);
            self.keep_was(was);
            return;
        }
        // prepared head first for a screen that changed before it came
        self.read_rest(glyphs);
        if self.measure.glyphs_gen != params.glyphs_gen {
            self.measure.remeasure(&self.doc, glyphs);
        }
        if self.text.len() >= nav::BIG {
            // two of a 2 MB note's layouts, 9 MiB each, were its session's peak (MEM-031): a
            // resize back lays out again, in a few ms
            self.lay_out_again(glyphs, params);
            return;
        }
        let next = self.lay_out(glyphs, params);
        let last = mem::replace(&mut self.layout, next);
        self.keep_was(was);
        self.prev = Some(last).filter(|l| !l.is_partial());
    }

    /// What a block that grew shows until its new key's highlighting comes ([`layout::CodeInfo::was`]).
    fn was(&self) -> Option<(u64, u32)> {
        self.layout.code.first().and_then(|info| info.was)
    }

    /// Have a layout made in place of the one that had `was` show that meanwhile too: without it the
    /// block is plain until all of it is highlighted from its first line again (PGR-015).
    fn keep_was(&mut self, was: Option<(u64, u32)>) {
        if let (Some(_), Some(info)) = (was, self.layout.code.first_mut()) {
            info.was = was;
        }
    }

    /// What heads the outline and the heading path ([`Doc::title`]): no title while a heading of the
    /// first level is left to read (PAR-027).
    pub fn title(&self) -> Option<&str> {
        (self.doc.title()).filter(|_| !self.rest.as_ref().is_some_and(Rest::has_h1))
    }

    /// Read the rest of a note parsed to its first screen (PAR-027): its layout goes on from the
    /// blocks it has, its links lead where the whole note has them lead. Whether the rows laid out
    /// now show otherwise: a link to a heading the note lacks, which the head alone couldn't tell,
    /// or all of it as plain text, where the parser panicked.
    fn read_rest(&mut self, glyphs: &Glyphs) -> bool {
        let Some(rest) = self.rest.take() else {
            return false;
        };
        let went_on = rest.finish(&mut self.doc);
        let links = nav::initial_links(&self.doc, true);
        let was = mem::replace(&mut self.links, links);
        self.images = vec![None; self.doc.links.len()];
        if !went_on {
            self.measure = Measure::new(&self.doc, glyphs);
            self.relayout_now(glyphs, self.layout.params);
            return true;
        }
        self.measure.read_on(&self.doc);
        let was_broken = |l: LinkId| matches!(was.get(l as usize), Some(LinkState::Broken(_)));
        (self.layout.hits.iter()).any(|h| self.is_broken(h.link) && !was_broken(h.link))
    }

    /// Lay out a document parsed without its layout ([`Document::parsed`]), in the buffers of
    /// `spare`, a layout no longer needed, when there is one. With `head`, only up to the block
    /// that takes the rows past it, for the first frame (LAY-014): [`Document::lay_out_rest`]
    /// lays out the rest.
    fn lay_out_parsed(
        &mut self,
        glyphs: &Glyphs,
        params: LayoutParams,
        spare: Option<Layout>,
        head: Option<u32>,
    ) {
        let params = self.filetype.params(params);
        self.decodable.laid_out_again();
        if self.measure.glyphs_gen != params.glyphs_gen {
            self.measure.remeasure(&self.doc, glyphs);
        }
        self.prev = spare;
        self.layout = match head {
            Some(rows) => {
                let spare = self.prev.take().unwrap_or_else(|| Layout::empty(params));
                let head =
                    layout::relayout_head(&self.doc, &self.measure, glyphs, params, spare, rows);
                if self.rest.is_some() && !head.is_partial() {
                    // the lines read gave too few rows (PAR-027): all of them, then
                    self.read_rest(glyphs);
                    layout::relayout_head(&self.doc, &self.measure, glyphs, params, head, rows)
                } else {
                    head
                }
            }
            None => {
                self.read_rest(glyphs);
                self.lay_out(glyphs, params)
            }
        };
        self.laid_out = true;
    }

    /// Lay out a document [reparsed](State::reparsed) from `old` by laying out only the blocks
    /// `s` replaced, in `old`'s layout, taken (RLD-004); answers with the rows they took. `None`,
    /// and `old` keeps its layout, where it was laid out for another screen or other glyphs, its
    /// images' sizes or a sorted table shaped its rows, neither known for this one yet, or
    /// [`layout::splice`] declines: then it's laid out as any reload is.
    fn splice_layout(
        &mut self,
        old: &mut Document,
        glyphs: &Glyphs,
        params: LayoutParams,
        s: &Spliced,
    ) -> Option<layout::Cut> {
        let params = self.filetype.params(params);
        let measure = &old.measure;
        if !old.laid_out
            || old.layout.params != params
            || [measure.glyphs_gen, self.measure.glyphs_gen] != [params.glyphs_gen; 2]
            || measure.has_images()
            || measure.has_sorts()
        {
            return None;
        }
        let mut layout = old.take_layout();
        let Some(rows) = layout::splice(&mut layout, &self.doc, &self.measure, glyphs, s) else {
            old.layout = layout;
            return None;
        };
        self.measure.keep_tables(&mut old.measure, s);
        self.layout = layout;
        self.laid_out = true;
        #[cfg(test)]
        tests::SPLICED.set(tests::SPLICED.get() + 1);
        Some(rows)
    }

    /// Lay out the rest of a layout laid out head first ([`Document::lay_out_parsed`]), or with
    /// `weight`, a slice of it that heavy ([`layout::lay_out_more`]); whether there was any. The
    /// document has been read whole ([`Document::read_rest`]).
    fn lay_out_more(&mut self, glyphs: &Glyphs, weight: Option<u64>) -> bool {
        debug_assert!(self.rest.is_none(), "laid out past what is read");
        if !self.layout.is_partial() {
            return false;
        }
        layout::lay_out_more(&mut self.layout, &self.doc, &self.measure, glyphs, weight);
        true
    }

    /// Give up the layout, for a reload's document to be laid out in its buffers (MEM-020); the
    /// spare layout and the searchable text go first. Nothing may read the layout after this.
    fn take_layout(&mut self) -> Layout {
        self.release_caches();
        let empty = Layout::empty(self.layout.params);
        mem::replace(&mut self.layout, empty)
    }

    /// Keep only what was parsed of a cached document (MEM-038), until [`Document::come_back`]:
    /// its layout and searchable text, to free.
    fn give_up_layout(&mut self) -> (Layout, Option<Layout>, Option<SearchMap>) {
        self.laid_out = false;
        let spare = (self.prev.take(), self.search_map.take());
        (self.take_layout(), spare.0, spare.1)
    }

    /// Lay out a cached document for the screen as it is now: afresh, if it gave its layout up
    /// ([`Document::give_up_layout`]), with `head` only to its first frame's rows (LAY-014).
    fn come_back(&mut self, glyphs: &Glyphs, params: LayoutParams, head: Option<u32>) {
        if self.laid_out {
            self.relayout(glyphs, params);
        } else {
            self.lay_out_parsed(glyphs, params, None, head);
        }
    }

    /// Lay out again after the measurements changed, dropping the previous layout.
    fn relayout_now(&mut self, glyphs: &Glyphs, params: LayoutParams) {
        self.read_rest(glyphs);
        let params = self.filetype.params(params);
        self.lay_out_again(glyphs, params);
    }

    /// Lay out again in the layout's own buffers, so there are never two (MEM-031); the previous
    /// layout is dropped first.
    fn lay_out_again(&mut self, glyphs: &Glyphs, params: LayoutParams) {
        self.decodable.laid_out_again();
        self.prev = None;
        let was = self.was();
        let own = mem::replace(&mut self.layout, Layout::empty(params));
        self.layout = layout::relayout(&self.doc, &self.measure, glyphs, params, own);
        self.keep_was(was);
    }

    /// Drop what the document a reload brings builds for itself (O-36): the spare layout and the
    /// searchable text. Until it arrives, a resize lays out again, and a search builds the map
    /// again. A reload that may keep the searchable text leaves it ([`State::reload`]).
    fn release_caches(&mut self) {
        self.prev = None;
        self.search_map = None;
    }

    /// A new layout, in the buffers of the previous one when there is one.
    fn lay_out(&mut self, glyphs: &Glyphs, params: LayoutParams) -> Layout {
        let (doc, measure) = (&self.doc, &self.measure);
        match self.prev.take() {
            Some(spare) => layout::relayout(doc, measure, glyphs, params, spare),
            None => layout::layout_measured(doc, measure, glyphs, params),
        }
    }
}

/// The theme in effect for `designed`: on its own background or the terminal's (`bg`), its
/// diagram lines as `diagram_lines` says.
fn shown(designed: &Theme, bg: bool, diagram_lines: DiagramStyle) -> Theme {
    let mut theme = designed.with_bg(bg);
    diagram_lines.apply(&mut theme);
    theme
}

pub struct State {
    /// The theme in effect: `designed`, on the terminal's background when
    /// [`theme_bg`](Self::theme_bg) is off, its diagram lines as the config's
    /// [`diagram_lines`](Config::diagram_lines) says.
    pub theme: Theme,
    /// The theme as it was loaded, with its own background.
    designed: Theme,
    /// Whether the theme draws its own background (`B`).
    pub theme_bg: bool,
    /// Whether the mouse is captured (`M`).
    pub mouse: bool,
    /// The themes `T` lists, the current one among them. Until `T` first opens, only the user's
    /// own: the built-ins are parsed then (O-42).
    pub themes: Vec<Theme>,
    themes_listed: bool,
    pub config: Config,
    pub size: Size,
    pub doc: Option<Document>,
    /// The first visible row.
    pub scroll: u32,
    pub table_mode: TableMode,
    pub code_wrap: bool,
    pub line_numbers: LineNumbers,
    /// How a note's properties show (`p`).
    pub properties: PropertiesMode,
    /// The shared horizontal offset of code blocks in no-wrap mode (ADR-20).
    pub code_x: LineCol,
    pub highlights: Highlights,
    /// What lexes the lines of `doc` as they're painted, when it's a whole file whose lines are
    /// lexed each by itself, a log (HL-014), or from a line a little before it, a diff (HL-026): the
    /// worker isn't asked for its highlighting, and `highlights` has none. Made anew with the
    /// document and the `[syntax]` rules.
    pub lexer: Option<LineLexer>,
    /// The theme's `[syntax]` table, for the highlighter.
    syntax: Arc<SyntaxTheme>,
    pub status: Option<String>,
    pub quit: bool,
    glyphs_gen: u64,
    generation: u64,
    /// The focused link, if any (architecture §7, "Focus").
    pub focus: Option<LinkId>,
    /// The source lines of the heading, footnote or line a jump landed on, marked until the next
    /// key, click or scroll. Lines, not rows, so a relayout can't move the mark.
    pub landed: Option<LineRange>,
    /// The bytes of the item a link of a view led to (ACT-006), marked as long.
    pub landed_bytes: Option<ada_hex::view::Bytes>,
    /// The line a commit's diff led to, as the commit left the file, until git says where it is now
    /// (ACT-004), or the user moves on.
    landing: Option<u32>,
    /// How many things the user has done: what one of them asked for may come after the next (ACT-040).
    intents: u64,
    /// The definition last picked from `o` (FEAT-036), while the view stays where it led.
    picked: Option<find::Picked>,
    /// Following the input (FEAT-027): the view stays on the end as lines arrive.
    pub following: bool,
    /// Lines that arrived below since the view left the end, which the status bar counts.
    pub below: u32,
    /// Stdin has ended, as one read whole before the viewer starts has: `G` no longer follows it.
    pub stdin_ended: bool,
    /// Stdin grew while a load was under way, which may have read it before (ACT-024): asked for
    /// again once that is in.
    stdin_waits: bool,
    /// The file `-f` or `F` follows: what it grows by is read on from its end, not read again.
    follow_file: Option<PathBuf>,
    back: Vec<Entry>,
    forward: Vec<Entry>,
    /// Recently visited documents, most recent last, without the current one; one big one at
    /// most, and only the last two laid out (`nav::stash`).
    cache: Vec<Document>,
    /// A navigation waiting for its document to load, or a cached document shown again whose file
    /// is being read to check it.
    nav: Option<Nav>,
    pub search: Option<Search>,
    /// The search prompt, while it is open.
    pub prompt: Option<Prompt>,
    pub outline: Option<Outline>,
    /// The terminal's image support; `None` shows images as text.
    pub graphics: Option<Graphics>,
    pub images: ImageCache,
    /// The full-screen image view, while it is open.
    pub view: Option<ImageView>,
    /// The help overlay's scroll offset, while it is open.
    pub help: Option<u16>,
    /// The box `S` opens, asking whether to save the config, while it is open.
    pub save: Option<Saving>,
    /// The settings popup, while it is open.
    pub settings: Option<SettingsPopup>,
    /// What the config file is being read for.
    config_for: Option<ConfigUse>,
    /// The options read only at start, as they'll be saved for the next one.
    pub next_start: NextStart,
    /// Text selected with the mouse (ADR-38), or a value the picker made a view of (ACT-039).
    pub selection: Option<Selection>,
    /// The picker selected it: the next `a` labels again, and a click opens the menu for another.
    by_picker: bool,
    /// The press a drag selects from, while the button is down.
    drag: Option<selecting::Drag>,
    /// The last press cleared a selection: the click it makes opens no menu.
    deselected: bool,
    /// The targets on screen labeled to pick from, or the menu for what was picked (ACT-002), while
    /// it is open.
    pub picker: Option<Picker>,
    /// Whether a document is laid out head first (LAY-014), and a note parsed so (PAR-027): the rows
    /// its first frame needs, the rest once that frame is drawn; and a search's matches found on
    /// its screen first, the rest after its frame (SRCH-012). The event loop's, which draws it;
    /// `update` alone reads, lays out and searches whole.
    head_first: bool,
    /// The rest of a document showed that the frame drawn of its head shows otherwise
    /// ([`Document::read_rest`]), `update` found the rest of a search whose frame showed only
    /// its screen's matches (SRCH-012), the file of a cached document on screen had changed
    /// (RLD-007), or a link or the gutter shows otherwise by an answer that came (RLD-006): the
    /// event loop draws another.
    redraw: bool,
}

impl State {
    pub fn new(theme: Theme, config: Config) -> Self {
        let shown = shown(&theme, config.theme_bg, config.diagram_lines);
        let glyphs_gen = shown.glyphs.generation();
        let syntax = Arc::new(SyntaxTheme::new(&theme.syntax));
        let next_start = NextStart {
            images: config.images,
        };
        let following = config.follow;
        Self {
            // `main` adds the user's themes, and the first `T` the built-ins
            themes: Vec::new(),
            themes_listed: false,
            theme: shown,
            designed: theme,
            theme_bg: config.theme_bg,
            mouse: config.mouse,
            size: Size { w: 80, h: 24 },
            doc: None,
            scroll: 0,
            table_mode: config.table_mode,
            code_wrap: config.code_wrap,
            line_numbers: config.line_numbers,
            properties: config.properties,
            config,
            code_x: 0,
            highlights: Highlights::default(),
            lexer: None,
            syntax,
            status: None,
            quit: false,
            glyphs_gen,
            generation: 0,
            focus: None,
            landed: None,
            landed_bytes: None,
            landing: None,
            intents: 0,
            picked: None,
            following,
            below: 0,
            stdin_ended: false,
            stdin_waits: false,
            follow_file: None,
            back: Vec::new(),
            forward: Vec::new(),
            cache: Vec::new(),
            nav: None,
            search: None,
            prompt: None,
            outline: None,
            graphics: None,
            images: ImageCache::default(),
            view: None,
            help: None,
            save: None,
            settings: None,
            config_for: None,
            next_start,
            selection: None,
            by_picker: false,
            drag: None,
            deselected: false,
            picker: None,
            head_first: false,
            redraw: false,
        }
    }

    /// The rows the first frame of a document of `bytes` needs, when it's laid out head first
    /// (LAY-014): the screen's, and the screen below, which images are decoded ahead for. Whole
    /// while a search goes on, whose matches are projected over all of it, or the view follows
    /// the input, whose frame is the end; and under [`HEAD_FROM`].
    fn head_rows(&self, bytes: usize) -> Option<u32> {
        let whole = self.search.is_some() || self.following || bytes < HEAD_FROM;
        (self.head_first && !whole).then(|| 2 * self.viewport_height())
    }

    /// Whether the document on screen is laid out head first, its rest still to come.
    pub(super) fn layout_partial(&self) -> bool {
        self.doc.as_ref().is_some_and(|d| d.layout.is_partial())
    }

    /// Read and lay out the rest of a document laid out head first (LAY-014, PAR-027), and ask for
    /// what it holds: where its links lead, and its code blocks' highlighting, which
    /// [`State::highlight_all`] couldn't key without it.
    pub(super) fn lay_out_rest(&mut self) -> Vec<Cmd> {
        self.lay_out_more(None)
    }

    /// Whether the document on screen is a note parsed to its first screen, its rest still to read.
    pub(super) fn unread(&self) -> bool {
        self.doc.as_ref().is_some_and(|d| d.rest.is_some())
    }

    /// Read the rest of a note parsed to its first screen (PAR-027), and ask where its links lead.
    pub(super) fn read_rest(&mut self) -> Option<Cmd> {
        let doc = self.doc.as_mut().filter(|d| d.rest.is_some())?;
        self.redraw |= doc.read_rest(&self.theme.glyphs);
        nav::resolve_cmd(doc)
    }

    /// [`State::lay_out_rest`] a slice of `weight` at a time ([`layout::lay_out_more`]), once the rest
    /// of a note is read ([`State::read_rest`]): the highlighting is asked for once the last is laid
    /// out.
    pub(super) fn lay_out_more(&mut self, weight: Option<u64>) -> Vec<Cmd> {
        let mut cmds: Vec<Cmd> = self.read_rest().into_iter().collect();
        let Some(doc) = &mut self.doc else {
            return cmds;
        };
        if doc.lay_out_more(&self.theme.glyphs, weight) && !doc.layout.is_partial() {
            cmds.extend(self.highlight_rest());
        }
        cmds
    }

    /// Whether the frame drawn of a document's head, or of a search's first matches, is to be drawn
    /// again, the rest read or found, or that of a cached document, its file changed, or of links or
    /// a gutter that show otherwise since: once.
    pub(super) fn take_redraw(&mut self) -> bool {
        mem::take(&mut self.redraw)
    }

    /// Whether `msg` may change what the screen shows: any message but a block's highlighting
    /// that no code on the screen shows, which the worker sends for every block, mostly off it,
    /// and those that ask for a frame themselves when they changed something
    /// ([`State::take_redraw`]): the read that checks a cached document already on screen
    /// (RLD-007), and what the links lead to and git's changes, which come for every reload and
    /// mostly say what they did before (RLD-006).
    /// A frame that changes nothing costs as much to build: on L, 2–9 of them a first paint.
    pub(super) fn may_show(&self, msg: &Msg) -> bool {
        if let (Msg::DocLoaded { path, .. }, Some(nav)) = (msg, &self.nav)
            && nav.checks(path)
        {
            return false;
        }
        // only `a` asks for the repository
        if let Msg::InRepo { .. } | Msg::LinksResolved { .. } | Msg::GitDiff { .. } = msg {
            return false;
        }
        // asks for a frame when it has something to underline there
        if let Msg::DecodableFound { .. } = msg {
            return false;
        }
        let (Msg::Highlighted { spans, .. }, Some(doc)) = (msg, &self.doc) else {
            return true;
        };
        // a replay's marker carries none, and asks for the block again
        let Some(key) = spans.0.as_ref().map(|s| s.key) else {
            return true;
        };
        // a block that grew shows its last highlighting meanwhile (FEAT-027)
        let shows = |b: CodeId| {
            (doc.layout.code.get(b as usize))
                .is_some_and(|i| i.key == Some(key) || i.was.is_some_and(|(k, _)| k == key))
        };
        self.visible_code().into_iter().any(shows)
    }

    /// Rows available to the document; the bottom row is the status bar.
    pub fn viewport_height(&self) -> u32 {
        u32::from(self.size.h.saturating_sub(1))
    }

    pub fn params(&self) -> LayoutParams {
        LayoutParams {
            width: self.size.w,
            max_width: self.config.max_width,
            table_mode: self.table_mode,
            properties: self.properties,
            code_wrap: self.code_wrap,
            code_labels: true,
            bare: false,
            line_numbers: self.line_numbers,
            glyphs_gen: self.glyphs_gen,
            images: (self.graphics).map(|g| ImageFit::on(g.cell, self.viewport_height() as u16)),
        }
    }

    pub fn max_scroll(&self) -> u32 {
        self.doc.as_ref().map_or(0, |d| {
            d.layout.row_count().saturating_sub(self.viewport_height())
        })
    }

    fn relayout(&mut self) {
        let params = self.params();
        let Some(doc) = &mut self.doc else {
            return;
        };
        // the top stays the top: anchored to its first line, a note whose properties `p` shows
        // again kept its body's first line there, and the properties above the screen
        let anchor = ScrollAnchor::capture(&doc.layout, self.scroll).filter(|_| self.scroll > 0);
        doc.relayout(&self.theme.glyphs, params);
        self.scroll = anchor.map_or(0, |a| a.restore(&doc.layout));
        self.scroll = self.scroll.min(self.max_scroll());
        self.reproject();
        self.pick_again();
    }

    /// The markdown note on screen, `source`, made `text`'s by parsing only the blocks around what
    /// changed, in place (RLD-004), with the answers its local links had (RLD-002); parsed only,
    /// not laid out, with what [`Document::splice_layout`] needs to lay it out. The searchable text
    /// it had, if built, is kept but for those blocks' ([`SearchMap::splice`], SRCH-008), with what
    /// [`State::rematch_new`] needs to match only them. `None` where it isn't the same note read the
    /// same way, or the change can't be parsed alone: then `text` is parsed whole. A note with embeds
    /// is always parsed whole, and so is one piped in with a terminal's escapes.
    fn reparsed(
        &mut self,
        source: &Source,
        mtime: Option<u64>,
        text: &Text,
        (dialect, embeds): (Dialect, &Embeds),
    ) -> Option<(Document, (Spliced, Option<NewUnits>))> {
        let forced = self.config.forced_type(source);
        let path = source.as_path();
        let old = (self.doc.as_mut()).filter(|d| {
            d.source == *source
                && d.dialect == dialect
                && d.filetype == FileType::Markdown
                && d.embeds.is_empty()
                && embeds.is_empty()
        })?;
        if FileType::read_as(forced, path, text) != FileType::Markdown {
            return None;
        }
        // stdin with escapes, whose IR is of the text without them
        let as_read = |t: &Text| FileType::Markdown.parses_as_read(path, t);
        if !as_read(&old.text) || !as_read(text) {
            return None;
        }
        // before its IR becomes the new one's
        let answers = old.link_answers();
        let mut doc = mem::take(&mut old.doc);
        let Some(spliced) = crate::doc::reparse(&mut doc, &old.text, text, dialect) else {
            old.doc = doc;
            return None;
        };
        let mut map = old.search_map.take();
        let units = (map.as_mut()).map(|m| m.splice(&doc, &spliced));
        let read = (FileType::Markdown, dialect, embeds.clone(), (doc, None));
        let (glyphs, params) = (&self.theme.glyphs, self.params());
        let (source, text) = (source.clone(), text.clone());
        let mut new = Document::with_doc(source, mtime, text, glyphs, params, 0, read);
        new.keep_answers(answers);
        new.search_map = map;
        #[cfg(test)]
        tests::REPARSED.set(tests::REPARSED.get() + 1);
        Some((new, (spliced, units)))
    }

    /// Make a loaded document current, reusing the cached one when its text is unchanged, or
    /// the one the loader prepared, and stash the previous one; its gutter shows `change`, or the
    /// uncommitted changes. Returns the commands a fresh document needs.
    fn install(
        &mut self,
        source: Source,
        (mtime, vault, embeds): Loaded,
        text: Text,
        prepared: Option<Prepared>,
        change: Option<Arc<git::Change>>,
    ) -> Vec<Cmd> {
        let params = self.params();
        let head = self.head_rows(text.len());
        let dialect = self.config.flavor.dialect(vault);
        // the keys of the version a reload replaces, whose layout the new one may take
        let replaced: Option<highlight::Keys> = (self.doc.as_ref())
            .filter(|d| d.source == source)
            .map(|d| d.code_keys().collect());
        let cached = self
            .cache
            .iter()
            .position(|d| d.source == source && d.reads(&text, &embeds, dialect))
            .map(|i| self.cache.remove(i));
        let mut cmds = Vec::new();
        // the searchable text's new units and the layout's new rows, where a reload kept the rest
        let mut kept = (None, None);
        let mut doc = match cached {
            Some(mut doc) => {
                doc.mtime = mtime;
                doc.come_back(&self.theme.glyphs, params, head);
                doc
            }
            None => {
                self.generation += 1;
                let prepared = (prepared.and_then(Prepared::take)).filter(|d| d.dialect == dialect);
                // a load the loader didn't parse: a reload only where it changed (RLD-004), its
                // layout below too, else whole, here; laid out below as the loader's parsed reload
                // is, in the buffers of the layout it replaces
                let (prepared, spliced) = match prepared {
                    None => self
                        .reparsed(&source, mtime, &text, (dialect, &embeds))
                        .unzip(),
                    prepared => (prepared, None),
                };
                let (spliced, units) = spliced.unzip();
                kept.0 = units.flatten();
                let glyphs = &self.theme.glyphs;
                // a note read again keeps its tables' sorts and its links' answers, which takes all
                // of it (PAR-027)
                let again = self.doc.as_ref().is_some_and(|d| d.source == source);
                let prepared = prepared.unwrap_or_else(|| {
                    let forced = self.config.forced_type(&source);
                    let read = (forced, dialect, embeds, head.filter(|_| !again));
                    Document::parsed(source, mtime, text, glyphs, params, self.generation, read)
                });
                let mut doc = match prepared {
                    // laid out for the screen as it was: the width or the glyphs may have
                    // changed since
                    mut doc if doc.laid_out => {
                        doc.generation = self.generation;
                        doc.relayout(glyphs, params);
                        // head first (PAR-027), and a search begun since matches all of it
                        if head.is_none() {
                            doc.read_rest(glyphs);
                            doc.lay_out_more(glyphs, None);
                        }
                        doc
                    }
                    // parsed only: laid out here, a reload only where it was reparsed (RLD-004),
                    // else in the buffers of the layout it replaces, so a reload never holds two
                    // (MEM-020), sorted first as that one
                    mut doc => {
                        doc.generation = self.generation;
                        let mut old = self.doc.as_mut().filter(|d| d.source == doc.source);
                        if let (Some(old), Some(s)) = (&mut old, &spliced) {
                            kept.1 = doc.splice_layout(old, glyphs, params, s);
                        }
                        if kept.1.is_none() {
                            let spare = old.map(|old| {
                                doc.set_sorts(|t| old.measure.sort(t));
                                old.take_layout()
                            });
                            doc.lay_out_parsed(glyphs, params, spare, head);
                        }
                        doc
                    }
                };
                if let Some(old) = self.doc.as_ref().filter(|d| d.source == doc.source) {
                    doc.keep_sorts(old, glyphs, params);
                    doc.keep_links(old);
                    doc.decodable.replaces(&old.decodable);
                }
                // a note's links all at once, once they're read ([`State::lay_out_more`])
                if doc.rest.is_none() {
                    cmds.extend(nav::resolve_cmd(&doc));
                }
                doc
            }
        };
        doc.set_change(change);
        // an item's bytes may be others now, or gone (ACT-027)
        self.landed_bytes = None;
        cmds.extend(self.show(doc, replaced, kept));
        cmds
    }

    /// Make the cached document `at` current as it is, whole, before its file is read
    /// ([`NavOp::Check`](nav::NavOp::Check)), and stash the previous one; its gutter shows `change`,
    /// as [`State::install`]'s. Returns the commands it needs.
    fn show_cached(&mut self, at: usize, change: Option<Arc<git::Change>>) -> Vec<Cmd> {
        let mut doc = self.cache.remove(at);
        doc.set_change(change);
        doc.come_back(&self.theme.glyphs, self.params(), None);
        self.show(doc, None, (None, None))
    }

    /// Put `doc`, laid out, on screen at its top, and stash the document it takes the place of
    /// unless it's the same file, whose highlighting's keys are `replaced`. `kept` says what a
    /// reload kept of the searchable text and the layout.
    fn show(
        &mut self,
        doc: Document,
        replaced: Option<highlight::Keys>,
        kept: (Option<NewUnits>, Option<layout::Cut>),
    ) -> Vec<Cmd> {
        let mut discard = None;
        if let Some(old) = self.doc.replace(doc)
            && self.doc.as_ref().is_some_and(|d| d.source != old.source)
        {
            discard = self.stash(old);
            // another document: what followed the last stays behind with it (FEAT-027)
            self.following = false;
            self.below = 0;
        }
        if let Some(keys) = replaced {
            self.drop_highlights(keys);
        }
        self.trim_highlights();
        self.focus = None;
        self.clear_selection();
        self.picker = None;
        self.scroll = 0;
        match kept {
            (Some(units), rows) => self.rematch_new(&units, rows),
            _ => self.rematch_loaded(),
        }
        let mut cmds = self.highlight_all();
        cmds.extend(self.image_jobs());
        cmds.extend(self.git_cmd());
        cmds.extend(self.repo_cmd());
        cmds.extend(self.watch_cmd());
        cmds.extend(discard);
        cmds
    }

    /// Refresh the current document's gutter.
    fn git_cmd(&self) -> Option<Cmd> {
        self.doc.as_ref()?.git_cmd()
    }

    /// Ask whether a hash in the current document may name a commit, unless that's known: an image
    /// has none.
    fn repo_cmd(&self) -> Option<Cmd> {
        // and a view's hex digits are bytes
        let none = |d: &Document| d.filetype == FileType::Image || d.is_view();
        let doc = (self.doc.as_ref()).filter(|d| !d.in_repo && !none(d))?;
        Some(Cmd::FindRepo {
            doc_gen: doc.generation,
            file: doc.source.origin().0.file().map(PathBuf::from),
        })
    }

    /// The current or a cached document, by its generation.
    fn doc_by_gen(&self, doc_gen: u64) -> Option<&Document> {
        self.doc
            .iter()
            .chain(self.cache.iter())
            .find(|d| d.generation == doc_gen)
    }

    fn doc_by_gen_mut(&mut self, doc_gen: u64) -> Option<&mut Document> {
        self.doc
            .iter_mut()
            .chain(self.cache.iter_mut())
            .find(|d| d.generation == doc_gen)
    }

    fn git_diff(&mut self, doc_gen: u64, total: &str, unstaged: &str, untracked: bool) {
        let on_screen = (self.doc.as_ref()).is_some_and(|d| d.generation == doc_gen);
        // one that shows a commit's change asked for this before it was followed from its diff
        let doc = (self.doc_by_gen_mut(doc_gen)).filter(|d| d.change.is_none());
        let Some(doc) = doc else {
            return;
        };
        let marks = LineMarks::new(total, unstaged, untracked);
        // a file without changes has the gutter it had before git answered
        let same = match &doc.marks {
            Some(was) => *was == marks,
            None => marks.is_empty(),
        };
        doc.marks = Some(marks);
        self.redraw |= on_screen && !same;
    }

    fn jump_change(&mut self, dir: Dir) {
        let Some(doc) = &self.doc else {
            return;
        };
        let Some(marks) = &doc.marks else {
            self.status = Some("no git changes to jump to".into());
            return;
        };
        let starts = marks.change_starts(&doc.layout);
        let target = match dir {
            Dir::Next => starts.iter().find(|&&r| r > self.scroll),
            Dir::Prev => starts.iter().rev().find(|&&r| r < self.scroll),
        };
        match target {
            Some(&row) => self.scroll = row.min(self.max_scroll()),
            None if starts.is_empty() => self.status = Some("no changes".into()),
            None => {
                self.status = Some(match dir {
                    Dir::Next => "no more changes below".into(),
                    Dir::Prev => "no more changes above".into(),
                });
            }
        }
    }

    /// In a diff, n and N before any search (X-174, as delta's `navigate`): to the next or the
    /// previous file's header, or commit's in `git log -p`. False when the document isn't a diff.
    pub(super) fn jump_file(&mut self, dir: Dir) -> bool {
        let Some(doc) = self.doc.as_ref().filter(|d| d.is_diff()) else {
            return false;
        };
        let files = doc.diff_files();
        let row = |f: &diffs::DiffFile| doc.layout.row_for_line(f.line);
        // near the end, the files past the last screen are on it: no jump moves to them
        let max = self.max_scroll();
        // sought, as they come by row: a long `git log -p` has thousands of them (PGR-017)
        let target = match dir {
            Dir::Next => {
                let passed = |f: &_| row(f).is_some_and(|r| r.min(max) <= self.scroll);
                files.get(files.partition_point(passed))
            }
            Dir::Prev => {
                let above = |f: &_| row(f).is_some_and(|r| r < self.scroll);
                files[..files.partition_point(above)].last()
            }
        };
        match target.and_then(row) {
            Some(row) => self.scroll = row.min(max),
            None if files.is_empty() => self.status = Some("no files to jump to".into()),
            None => {
                self.status = Some(match dir {
                    Dir::Next => "no more files below".into(),
                    Dir::Prev => "no more files above".into(),
                });
            }
        }
        true
    }

    /// The first load, or one that isn't a navigation: no history.
    fn load(
        &mut self,
        source: Source,
        loaded: Loaded,
        text: Text,
        prepared: Option<Prepared>,
    ) -> Vec<Cmd> {
        // `-f` follows the file opened, read on as it grows
        if self.config.follow
            && self.doc.is_none()
            && let Some(path) = source.file()
        {
            self.follow_file = Some(path.to_path_buf());
        }
        let mut cmds = self.install(source, loaded, text, prepared, None);
        if let Some(line) = self.config.start_line.take() {
            cmds.extend(self.lay_out_rest());
            if let Some(doc) = &self.doc {
                self.scroll = doc.layout.row_for_line(line).unwrap_or(0);
            }
        }
        self.scroll = self.scroll.min(self.max_scroll());
        cmds
    }

    /// The code blocks on screen, in row order.
    fn visible_code(&self) -> Vec<CodeId> {
        let Some(doc) = &self.doc else {
            return Vec::new();
        };
        let mut ids: Vec<CodeId> = Vec::new();
        let rows = doc.layout.rows_from(self.scroll);
        for row in rows.take(self.viewport_height() as usize) {
            if let RowKind::Code { block, .. } = row.kind
                && ids.last() != Some(&block)
                && !ids.contains(&block)
            {
                ids.push(block);
            }
        }
        ids
    }

    fn job(&self, doc: &Document, block: CodeId, key: u64, urgent: bool) -> Option<Cmd> {
        let code = doc.doc.code_blocks().into_iter().nth(block as usize)?;
        Some(Cmd::Highlight(Job {
            doc_gen: doc.generation,
            block,
            key,
            lang: code.lang.clone()?,
            text: code.highlight_text().clone(),
            theme: self.syntax.clone(),
            urgent,
            first: None,
            grows: self.grows(doc, code, block),
        }))
    }

    /// For a whole file's block, which may grow (FEAT-027): what it was highlighted as before
    /// it last grew, if that's here, for the worker to go on from.
    fn grows(&self, doc: &Document, code: &CodeBlock, block: CodeId) -> Option<Grown> {
        if !code.whole_file {
            return None;
        }
        let was = doc.layout.code.get(block as usize).and_then(|i| i.was);
        let base = was
            .and_then(|(key, at)| Some((self.highlights.get_arc(key)?, at as usize)))
            .filter(|(spans, _)| !spans.partial);
        Some(Grown { base })
    }

    /// Drop the highlighting of `keys`, those of the version a reload replaced, but for the
    /// blocks the new version or a document kept to go back to holds (HL-017). A 300 KB source
    /// file's takes 90 KB a version: 60 saves beside ada kept 5.3 MiB of them.
    fn drop_highlights(&mut self, mut keys: highlight::Keys) {
        for doc in self.doc.iter().chain(&self.cache) {
            // most reloads change no code: the new version holds them all
            if keys.is_empty() {
                return;
            }
            for key in doc.code_keys() {
                keys.remove(&key);
            }
            // a layout laid out head first has the keys of its head's blocks only (LAY-014), and a
            // cached document that gave its layout up has none (MEM-038)
            if doc.layout.is_partial() || !doc.laid_out {
                for key in doc.doc.code_blocks().into_iter().filter_map(highlight::key) {
                    keys.remove(&key);
                }
            }
        }
        for key in keys {
            self.highlights.remove(key);
        }
    }

    /// Once the highlighting kept weighs more than its budget, keep only that of the blocks a
    /// document holds, the current one or one kept to go back to, what a grown block shows until
    /// its own comes too (PGR-013): that of the documents dropped from the history goes, and any
    /// that came after a reload replaced its version ([`State::drop_highlights`] takes the rest).
    /// Asked after every result and load, so only the question is inline: the sweep's code stays
    /// out of a session's hot pages.
    #[inline]
    fn trim_highlights(&mut self) {
        if self.highlights.over_budget() {
            self.keep_live_highlights();
        }
    }

    #[cold]
    #[inline(never)]
    fn keep_live_highlights(&mut self) {
        let mut live = highlight::Keys::default();
        for doc in self.doc.iter().chain(&self.cache) {
            live.extend(doc.doc.code_blocks().into_iter().filter_map(highlight::key));
            live.extend(doc.code_keys());
        }
        self.highlights.retain(|key| live.contains(&key));
    }

    /// Whether what's on screen is the worker's to highlight: not when [`State::lexer`] lexes all of
    /// it as it's painted.
    fn worker_highlights(&self) -> bool {
        let (Some(doc), Some(lexer)) = (&self.doc, &self.lexer) else {
            return true;
        };
        let rows = doc.layout.rows_from(self.scroll);
        let rows = rows.take(self.viewport_height() as usize);
        lexer.any_far(rows.filter_map(|row| match row.kind {
            RowKind::Code { line, .. } => Some(line),
            _ => None,
        }))
    }

    /// Jobs for every block not highlighted yet: the visible ones first, at the front of the
    /// worker's queue. Jobs for another document or theme are dropped. None for a file whose lines
    /// are lexed as they're painted ([`State::lexer`]), here on told from the document.
    fn highlight_all(&mut self) -> Vec<Cmd> {
        self.lexer = (self.doc.as_ref()).and_then(|d| LineLexer::of(&d.doc, &self.syntax));
        let Some(doc) = &self.doc else {
            return Vec::new();
        };
        self.highlights.forget_pending();
        let mut cmds = vec![Cmd::HighlightOnly(Epoch {
            doc_gen: doc.generation,
            rules: self.syntax.id,
        })];
        let visible = self.visible_code();
        let rest = (0..doc.doc.code_count).filter(|b| !visible.contains(b));
        let order = (visible.iter().map(|&b| (b, true))).chain(rest.map(|b| (b, false)));
        cmds.extend(self.highlight_jobs(order));
        cmds
    }

    /// Jobs for the blocks the rest of a layout laid out head first holds (LAY-014), once it's
    /// laid out: the head's were asked for already.
    fn highlight_rest(&mut self) -> Vec<Cmd> {
        let count = self.doc.as_ref().map_or(0, |d| d.doc.code_count);
        self.highlight_jobs((0..count).map(|b| (b, false)))
    }

    /// Jobs for the blocks of `order` not highlighted or asked for yet, in its order; each
    /// block's flag says whether it's urgent.
    fn highlight_jobs(&mut self, order: impl Iterator<Item = (CodeId, bool)>) -> Vec<Cmd> {
        let Some(doc) = self.doc.as_ref().filter(|_| self.worker_highlights()) else {
            return Vec::new();
        };
        let blocks = doc.doc.code_blocks();
        let mut cmds = Vec::new();
        for (block, urgent) in order {
            // the layout's key: a block it didn't lay out has none, as front matter shown as
            // rows and an embedded note's (PRN-006), or one past a head laid out first
            // (LAY-014); `highlight_visible` asks once one shows
            let key = doc.layout.code.get(block as usize).and_then(|c| c.key);
            let (Some(code), Some(key)) = (blocks.get(block as usize), key) else {
                continue;
            };
            let Some(lang) = &code.lang else {
                continue;
            };
            if !self.highlights.wants(key) {
                continue;
            }
            self.highlights.request(key);
            if urgent {
                self.highlights.urge(key);
            }
            cmds.push(Cmd::Highlight(Job {
                doc_gen: doc.generation,
                block,
                key,
                lang: lang.clone(),
                text: code.highlight_text().clone(),
                theme: self.syntax.clone(),
                urgent,
                first: None,
                grows: self.grows(doc, code, block),
            }));
        }
        cmds
    }

    /// Work for what is on screen now: highlighting, and decoding images.
    fn visible_jobs(&mut self) -> Vec<Cmd> {
        let mut cmds = self.highlight_visible();
        cmds.extend(self.image_jobs());
        cmds
    }

    /// Move blocks that scrolled into view to the front of the worker's queue, and ask for one
    /// never asked for: front matter that `p` or the settings show as written (PRN-006), a diff once
    /// lines far into a very long file of it show (HL-026).
    fn highlight_visible(&mut self) -> Vec<Cmd> {
        let Some(doc) = self.doc.as_ref().filter(|_| self.worker_highlights()) else {
            return Vec::new();
        };
        let mut cmds = Vec::new();
        for block in self.visible_code() {
            let Some(key) = doc.layout.code.get(block as usize).and_then(|c| c.key) else {
                continue;
            };
            if self.highlights.wants(key) {
                // one that grew goes on from its earlier lines, once they're done
                if self.awaits_earlier(doc) {
                    continue;
                }
                self.highlights.request(key);
            }
            if self.highlights.urge(key) {
                cmds.extend(self.job(doc, block, key, true));
            }
        }
        cmds
    }

    /// Keep a block's highlighting. A replay's marker carries none: it asks for the block
    /// again, as it was then, and the replay runs that job inline (ADR-19).
    fn highlighted(
        &mut self,
        doc_gen: u64,
        block: CodeId,
        lines: Option<u32>,
        spans: Option<Arc<CodeSpans>>,
    ) -> Option<Cmd> {
        match spans {
            // a result for the theme before the last switch has the wrong rules
            Some(spans) if spans.rules != self.syntax.id => None,
            Some(spans) => {
                let done = !spans.partial;
                self.highlights.insert(spans);
                self.trim_highlights();
                // a grown block's: what it shows meanwhile moves on, and its next job goes
                if done && let Some(doc) = &mut self.doc {
                    let highlights = &mut self.highlights;
                    for key in doc.promote(|k| highlights.get(k).is_some_and(|s| !s.partial)) {
                        highlights.remove(key);
                    }
                    return self.highlight_grown().into_iter().next();
                }
                None
            }
            // a replay: highlight again, if the block is still around
            None => {
                let doc = self.doc.as_ref().filter(|d| d.generation == doc_gen)?;
                let blocks = doc.doc.code_blocks();
                let code = blocks.get(block as usize)?;
                let key = highlight::key(code)?;
                // a recording from before a log's lines were lexed as they're painted: not asked for
                if self.lexer.is_some() && !self.highlights.is_pending(key) {
                    return None;
                }
                Some(Cmd::Highlight(Job {
                    doc_gen,
                    block,
                    key,
                    lang: code.lang.clone()?,
                    text: code.highlight_text().clone(),
                    theme: self.syntax.clone(),
                    urgent: true,
                    first: lines,
                    grows: None,
                }))
            }
        }
    }

    /// Shift no-wrap code and diagrams sideways. Diagrams can't wrap, so they scroll with `w`
    /// on too (ADR-35).
    fn scroll_code_x(&mut self, by: i16) {
        let mut blocks = self.visible_diagrams();
        if !self.code_wrap {
            blocks.extend(self.visible_code());
        }
        let Some(doc) = &self.doc else {
            return;
        };
        let max = blocks
            .iter()
            .filter_map(|&b| doc.layout.code.get(b as usize))
            .map(layout::CodeInfo::max_x)
            .max();
        match max {
            None | Some(0) if self.code_wrap => {
                self.status = Some("code wraps: press w to scroll it sideways".to_owned());
            }
            Some(max) => {
                let x = self.code_x.min(max).saturating_add_signed(by.into());
                self.code_x = x.min(max);
            }
            None => {}
        }
    }

    /// The diagrams with a row on screen.
    fn visible_diagrams(&self) -> Vec<CodeId> {
        let Some(doc) = &self.doc else {
            return Vec::new();
        };
        let rows = doc.layout.rows_from(self.scroll);
        let mut ids: Vec<CodeId> = rows
            .take(self.viewport_height() as usize)
            .filter_map(|row| match row.kind {
                RowKind::Diagram { block, .. } => Some(block),
                _ => None,
            })
            .collect();
        ids.dedup();
        ids
    }

    fn scroll_by(&mut self, by: ScrollBy) {
        let page = self.viewport_height().max(1) as i64;
        let delta = match by {
            ScrollBy::Rows(n) => i64::from(n),
            ScrollBy::HalfPage(dir) => dir.sign() * (page / 2).max(1),
            ScrollBy::Page(dir) => dir.sign() * page,
            ScrollBy::Top => i64::MIN / 2,
            ScrollBy::Bottom => i64::MAX / 2,
        };
        let target = (i64::from(self.scroll) + delta).clamp(0, i64::from(self.max_scroll()));
        self.scroll = target as u32;
    }

    /// Add the built-ins to the themes `T` lists, the first time it opens: parsed at every start,
    /// twice over, they cost it ~1.8 ms (O-42).
    fn list_themes(&mut self) {
        if !self.themes_listed {
            self.themes = Theme::with_builtins(&self.designed, mem::take(&mut self.themes));
            self.themes_listed = true;
        }
    }

    /// Switch to the theme named `name`, unless it's on already.
    fn switch_theme(&mut self, name: &str) -> Vec<Cmd> {
        if self.theme.name == name {
            return Vec::new();
        }
        match self.themes.iter().find(|t| t.name == name) {
            Some(theme) => self.set_theme(theme.clone()),
            None => Vec::new(),
        }
    }

    /// Switch themes. Colors resolve at paint, so only new glyphs lay the documents out again,
    /// and only new `[syntax]` rules highlight the code again (architecture §5).
    /// `theme` is as designed; `theme_bg` decides its background here.
    fn set_theme(&mut self, theme: Theme) -> Vec<Cmd> {
        let same_rules = self
            .theme
            .syntax
            .iter()
            .map(|(scope, _)| scope)
            .eq(theme.syntax.iter().map(|(scope, _)| scope));
        self.theme = shown(&theme, self.theme_bg, self.config.diagram_lines);
        let glyphs_gen = self.theme.glyphs.generation();
        self.designed = theme;
        let mut cmds = Vec::new();
        if !same_rules {
            self.syntax = Arc::new(SyntaxTheme::new(&self.theme.syntax));
            self.highlights = Highlights::default();
            cmds.extend(self.highlight_all());
        }
        if glyphs_gen != self.glyphs_gen {
            self.glyphs_gen = glyphs_gen;
            // the searchable text holds none, so the matches and the selection stay as they are
            self.relayout();
        }
        cmds.extend(self.visible_jobs());
        cmds
    }

    fn jump_heading(&mut self, dir: Dir) {
        let Some(doc) = &self.doc else {
            return;
        };
        let rows = doc.layout.headings.iter().map(|h| h.row);
        let target = match dir {
            Dir::Next => rows.filter(|&r| r > self.scroll).min(),
            Dir::Prev => rows.filter(|&r| r < self.scroll).max(),
        };
        if let Some(row) = target {
            self.scroll = row.min(self.max_scroll());
        }
    }
}

impl Dir {
    fn sign(self) -> i64 {
        match self {
            Dir::Next => 1,
            Dir::Prev => -1,
        }
    }
}

/// Scroll position in terms of the source (architecture §3, "Resize"): the source line of the
/// first visible row, and how far into that line's rows the viewport starts.
#[derive(Clone, Debug, PartialEq, Eq)]
struct ScrollAnchor {
    line: u32,
    /// Rows into the group of rows that start at `line`.
    nth: u32,
    of: u32,
    /// Decorative rows between the viewport top and the group.
    lead: u32,
}

impl ScrollAnchor {
    fn capture(layout: &Layout, scroll: u32) -> Option<Self> {
        let mut rows = (scroll..).zip(layout.rows_from(scroll));
        let (first, row) = rows.find(|(_, row)| !row.src.is_none())?;
        let group = layout.line_rows(first);
        Some(Self {
            line: row.src.start,
            nth: scroll.saturating_sub(group.start),
            of: group.len() as u32,
            lead: first - scroll,
        })
    }

    fn restore(&self, layout: &Layout) -> u32 {
        let Some(row) = layout.row_for_line(self.line) else {
            return layout.row_count();
        };
        let line = layout.row(row).src.start;
        let group = layout.line_rows(row);
        let nth = if line == self.line && self.of > 0 {
            (u64::from(self.nth) * group.len() as u64 / u64::from(self.of)) as u32
        } else {
            0
        };
        (group.start + nth).saturating_sub(self.lead)
    }
}

/// The only place state changes. Deterministic: no clock, environment or filesystem.
pub fn update(state: &mut State, msg: Msg) -> Vec<Cmd> {
    // a search whose frame showed only its screen's matches (SRCH-012) is found whole before
    // anything reads it, unless a newer pattern takes its place; its counter and where it lands
    // take a frame, though `msg` may take none
    if !matches!(msg, Msg::SearchInput { .. }) && state.search_partial() {
        state.redraw |= state.search_more(None);
    }
    let comes = msg.keeps_following();
    let mut cmds = update_msg(state, msg);
    state.keep_following(comes);
    state.keep_matches_near();
    cmds.extend(state.keep_decodable());
    cmds
}

fn update_msg(state: &mut State, msg: Msg) -> Vec<Cmd> {
    // a jump's mark lasts until the next thing the user does, so no timer wakes an idle ada
    if !msg.keeps_view() {
        state.landed = None;
        state.landed_bytes = None;
        state.landing = None;
        state.intents += 1;
    }
    // The image view takes the keys that close it, and `Enter`; any other intent closes it and
    // goes ahead, so the keymap's idea of the mode stays right.
    if state.view.is_some() {
        match &msg {
            Msg::Quit | Msg::Cancel | Msg::Back | Msg::BackFile => {
                state.view = None;
                state.status = None;
                return state.visible_jobs();
            }
            Msg::Follow => return state.view_external(),
            // a click closes the view, and follows nothing behind it; nothing there to select
            Msg::Click { .. } => {
                state.view = None;
                return state.visible_jobs();
            }
            Msg::Press { .. } | Msg::Drag { .. } | Msg::Release => return Vec::new(),
            m if m.keeps_view() => {}
            _ => state.view = None,
        }
    }
    // the picker takes its own; whatever else the user does closes it
    if state.picker.is_some() && !msg.picks() && !msg.keeps_view() {
        state.picker = None;
    }
    match msg {
        Msg::Init { size } | Msg::Resize { size } => {
            state.size = size;
            state.relayout();
            state.visible_jobs()
        }
        Msg::Graphics {
            proto,
            cell,
            wire,
            carry,
        } => {
            let cell = crate::geom::Size::new(cell.w.max(1), cell.h.max(1));
            let graphics = Graphics {
                proto,
                cell,
                wire,
                carry,
            };
            let first = state.graphics.replace(graphics).is_none();
            state.relayout();
            let mut cmds = state.visible_jobs();
            if first {
                cmds.extend(state.probe_cmds());
            }
            cmds
        }
        Msg::Open { path } => {
            let opened = crate::links::normalize(&path);
            // `-l` names the file as it was typed, `./a.txt` (FEAT-040)
            if let Some((typed, _)) = &mut state.config.language
                && *typed == path
            {
                typed.clone_from(&opened);
            }
            vec![state.load_cmd(Source::of(opened), true)]
        }
        Msg::DocLoaded {
            path,
            mtime,
            text,
            vault,
            embeds,
            doc,
        } => {
            let mut cmds = match state.nav.take() {
                Some(nav) if nav.source == path => {
                    state.arrive(nav, (mtime, vault, embeds), text, doc.0)
                }
                _ => state.load(path, (mtime, vault, embeds), text, doc.0),
            };
            cmds.extend(state.stdin_waited());
            cmds
        }
        Msg::DocFailed { path, error } => {
            // a load of stdin never fails: what does is its reader's view, a load still coming
            let failed = |n: &Nav| n.source == path && !path.is_stdin();
            if state.nav.as_ref().is_some_and(failed) {
                state.nav = None;
            }
            state.status = Some(match path.derived() {
                // it names what is wrong itself: the span, or the file it's in
                Some(_) => error,
                // the pipe, whose errors name what failed
                None if path.is_stdin() => error,
                None => format!("{}: {error}", path.as_path().display()),
            });
            state.stdin_waited()
        }
        Msg::LinksResolved {
            doc_gen,
            from,
            resolved,
        } => {
            state.links_resolved(doc_gen, from, &resolved);
            state.probe_cmd(doc_gen).into_iter().collect()
        }
        Msg::ImagesProbed { doc_gen, probes } => {
            state.images_probed(doc_gen, &probes);
            state.visible_jobs()
        }
        Msg::ImageUnpacked {
            asked,
            name,
            path,
            mtime,
            w,
            h,
        } => {
            let px = (w, h);
            state.image_unpacked(asked, name, ImageFile { path, mtime, px })
        }
        Msg::ImageReady {
            path,
            mtime,
            size,
            image,
        } => {
            let size = crate::geom::Size::new(size.w, size.h);
            state.image_ready(ImageKey { path, mtime, size }, image.0);
            Vec::new()
        }
        Msg::GitDiff {
            doc_gen,
            untracked,
            total,
            unstaged,
        } => {
            state.git_diff(doc_gen, &total, &unstaged, untracked);
            Vec::new()
        }
        Msg::GitSince {
            doc_gen,
            commit,
            known,
            diff,
        } => {
            let mut cmds = state.git_since(doc_gen, &commit, known, &diff);
            cmds.extend(state.visible_jobs());
            cmds
        }
        Msg::InRepo { doc_gen } => {
            state.repo_found(doc_gen);
            Vec::new()
        }
        Msg::DecodableFound {
            doc_gen,
            asked,
            found,
        } => {
            let cmd = state.decodable_found(doc_gen, asked, found.0);
            cmd.into_iter().collect()
        }
        Msg::JumpChange { dir } => {
            state.status = None;
            state.jump_change(dir);
            state.visible_jobs()
        }
        Msg::Reload => {
            state.status = None;
            state.reload()
        }
        Msg::FileChanged { path, mtime } => state.file_changed(&path, mtime),
        Msg::StdinGrew { ended } => state.stdin_grew(ended),
        Msg::Tail => state.tail(),
        Msg::Appended { path, from, more } => state.appended(&path, from, &more),
        Msg::Edit => {
            state.status = None;
            state.edit()
        }
        Msg::EditorExited { status } => state.editor_exited(status),
        Msg::Yank => {
            state.status = None;
            state.yank()
        }
        Msg::PickOpen => {
            state.status = None;
            state.pick_open();
            Vec::new()
        }
        Msg::PickType { letter } => {
            state.pick_type(letter);
            Vec::new()
        }
        Msg::PickErase => {
            state.pick_erase();
            Vec::new()
        }
        Msg::PickMove { by } => {
            state.pick_move(by);
            Vec::new()
        }
        Msg::PickClick { col, row } => state.pick_click(col, row),
        Msg::PickDo => state.pick_do(),
        Msg::PickClose => state.pick_close(),
        Msg::Help => {
            state.status = None;
            let cmds = state.outline_close();
            state.help = Some(0);
            cmds
        }
        Msg::HelpScroll { by } => {
            let max = i64::from(crate::ui::help_max_scroll(state));
            if let Some(help) = &mut state.help {
                *help = (i64::from(*help) + i64::from(by)).clamp(0, max) as u16;
            }
            Vec::new()
        }
        Msg::HelpClose => {
            state.help = None;
            state.visible_jobs()
        }
        Msg::SaveConfig => {
            state.status = None;
            state.save_config()
        }
        Msg::ConfigRead { path, text } => match state.config_for.take() {
            Some(ConfigUse::Marks) => {
                state.settings_file(&path.display().to_string(), &text);
                Vec::new()
            }
            Some(ConfigUse::Save) => state.save_now(path, &text),
            Some(ConfigUse::SaveBox) | None => {
                state.config_read(path, &text);
                Vec::new()
            }
        },
        Msg::SaveConfirm => state.save_confirm(),
        Msg::SaveCancel => {
            state.save = None;
            state.visible_jobs()
        }
        Msg::ConfigWritten { path } => {
            state.status = Some(format!("saved {}", path.display()));
            Vec::new()
        }
        Msg::ConfigFailed { error } => {
            state.config_for = None;
            state.status = Some(error);
            Vec::new()
        }
        Msg::OpenSettings => state.open_settings(),
        Msg::SettingsMove { by } => {
            state.settings_move(by);
            Vec::new()
        }
        Msg::SettingsFlip => state.settings_change(Change::Flip),
        Msg::SettingsStep { dir } => state.settings_change(Change::Step(dir)),
        Msg::SettingsDigit { digit } => state.settings_width(Some(digit)),
        Msg::SettingsErase => state.settings_width(None),
        Msg::SettingsClick { col, row } => state.settings_click(col, row),
        Msg::SettingsKeep => state.settings_keep(),
        Msg::SettingsSave => state.settings_save(),
        Msg::SettingsCancel => state.settings_cancel(),
        Msg::OpenFailed { target, error } => {
            state.status = Some(format!("can't open {target}: {error}"));
            Vec::new()
        }
        Msg::FocusLink { dir } => {
            state.status = None;
            state.focus_link(dir);
            state.visible_jobs()
        }
        Msg::Follow => {
            state.status = None;
            let mut cmds = state.follow();
            cmds.extend(state.visible_jobs());
            cmds
        }
        Msg::Click { col, row } => {
            let mut cmds = state.click(col, row);
            cmds.extend(state.visible_jobs());
            cmds
        }
        Msg::Press { col, row, count } => {
            state.press(col, row, count);
            Vec::new()
        }
        Msg::Drag { col, row } => {
            state.drag_to(col, row);
            Vec::new()
        }
        Msg::Release => state.release(),
        Msg::Cancel => state.cancel(),
        Msg::Back => {
            state.status = None;
            let mut cmds = state.go_back();
            cmds.extend(state.visible_jobs());
            cmds
        }
        Msg::BackFile => {
            state.status = None;
            let mut cmds = state.go_back_file();
            cmds.extend(state.visible_jobs());
            cmds
        }
        Msg::Forward => {
            state.status = None;
            let mut cmds = state.go_forward();
            cmds.extend(state.visible_jobs());
            cmds
        }
        Msg::OpenOutline => {
            state.status = None;
            state.open_outline(Listing::Headings)
        }
        Msg::OpenLinks => {
            state.status = None;
            state.open_outline(Listing::Links)
        }
        Msg::OpenThemes => {
            state.status = None;
            state.list_themes();
            state.open_outline(Listing::Themes)
        }
        Msg::ThemesTone { dir } => state.themes_tone(dir),
        Msg::OutlineFilter { text, cursor } => {
            state.outline_filter(Input::new(text, cursor));
            state.preview_theme()
        }
        Msg::OutlineMove { by } => {
            state.outline_move(by);
            state.preview_theme()
        }
        Msg::OutlinePick => state.outline_pick(),
        Msg::OutlineClose => state.outline_close(),
        Msg::SearchOpen => {
            state.status = None;
            state.search_open()
        }
        Msg::SearchInput { pattern, cursor } => {
            state.search_input(Input::new(pattern, cursor));
            state.visible_jobs()
        }
        Msg::SearchSubmit => {
            state.search_submit();
            state.visible_jobs()
        }
        Msg::SearchCancel => {
            state.search_cancel();
            state.visible_jobs()
        }
        Msg::SearchNext { dir } => {
            state.status = None;
            state.search_next(dir);
            state.visible_jobs()
        }
        Msg::Scroll { by } => {
            state.status = None;
            state.scroll_by(by);
            // `G` follows an input that still grows (FEAT-027)
            if by == ScrollBy::Bottom && state.live() {
                state.following = true;
            }
            state.follow_drag();
            state.visible_jobs()
        }
        Msg::JumpHeading { dir } => {
            state.status = None;
            state.jump_heading(dir);
            state.visible_jobs()
        }
        Msg::ToggleTableMode => state.set_table_mode(state.table_mode.next()),
        Msg::SortOpen => {
            state.status = None;
            state.sort_open()
        }
        Msg::SortTable { dir } => {
            state.sort_table(dir);
            Vec::new()
        }
        Msg::ToggleCodeWrap => state.set_code_wrap(!state.code_wrap),
        Msg::ToggleProperties => state.toggle_properties(),
        Msg::ToggleThemeBg => state.set_theme_bg(!state.theme_bg),
        Msg::ToggleMouse => state.set_mouse(!state.mouse),
        Msg::ToggleLineNumbers => state.toggle_line_numbers(),
        Msg::ScrollCodeX { by } => {
            state.status = None;
            state.scroll_code_x(by);
            state.follow_drag();
            Vec::new()
        }
        Msg::Highlighted {
            doc_gen,
            block,
            lines,
            spans,
        } => state
            .highlighted(doc_gen, block, lines, spans.0)
            .into_iter()
            .collect(),
        Msg::Suspend => vec![Cmd::Suspend],
        Msg::Quit => {
            state.quit = true;
            vec![Cmd::Quit]
        }
    }
}

/// The file a lone `LoadDoc` among `cmds` reads.
#[cfg(test)]
fn only_load(cmds: &[Cmd]) -> Option<&str> {
    match cmds {
        [Cmd::LoadDoc { source, .. }] => source.as_path().to_str(),
        _ => None,
    }
}

/// The file read last, to check the cached document `cmds` show (RLD-007).
#[cfg(test)]
fn check_of(cmds: &[Cmd]) -> Option<&str> {
    match cmds {
        [rest @ .., load] if rest.iter().all(|c| !matches!(c, Cmd::LoadDoc { .. })) => {
            only_load(std::slice::from_ref(load))
        }
        _ => None,
    }
}

/// What the loader posts for a navigation's `LoadDoc`, the last of `cmds`, when the file holds
/// `text`.
#[cfg(test)]
fn loader_answer(cmds: &[Cmd], text: &str) -> Msg {
    let [
        ..,
        Cmd::LoadDoc {
            source,
            prepare: how,
            ..
        },
    ] = cmds
    else {
        panic!("no navigation's load in {cmds:?}");
    };
    let loaded = Msg::DocLoaded {
        path: source.clone(),
        mtime: None,
        text: text.into(),
        vault: Vault::None,
        embeds: Default::default(),
        doc: Computed(None),
    };
    prepare(loaded, how)
}

#[cfg(test)]
mod tests {
    use super::*;

    thread_local! {
        /// How many reloads [`State::reparsed`] parsed only where they changed (RLD-004).
        pub(super) static REPARSED: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
        /// How many of them [`Document::splice_layout`] laid out only there too.
        pub(super) static SPLICED: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
        /// And how many of those [`State::rematch_new`] matched and projected only there (SRCH-008).
        pub(super) static PROJECTED: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
    }

    fn loaded(text: &str, w: u16, h: u16) -> State {
        let mut state = State::new(Theme::builtin(), Config::default());
        update(
            &mut state,
            Msg::Init {
                size: Size { w, h },
            },
        );
        update(
            &mut state,
            Msg::DocLoaded {
                path: "t.md".into(),
                mtime: None,
                text: text.into(),
                vault: Vault::None,
                embeds: Default::default(),
                doc: Computed(None),
            },
        );
        state
    }

    /// Front matter shown as rows isn't highlighted; shown as written, it is, asked for once it
    /// shows (PRN-006).
    #[test]
    fn properties_are_highlighted_only_as_written() {
        let jobs = |cmds: &[Cmd]| {
            (cmds.iter())
                .filter_map(|c| match c {
                    Cmd::Highlight(job) => Some(job.lang.to_string()),
                    _ => None,
                })
                .collect::<Vec<_>>()
        };
        let mut state = State::new(Theme::builtin(), Config::default());
        update(
            &mut state,
            Msg::Init {
                size: Size { w: 60, h: 20 },
            },
        );
        let cmds = update(
            &mut state,
            Msg::DocLoaded {
                path: "t.md".into(),
                mtime: None,
                text: "---\ntags: [a]\n---\n# Note\n\n```sh\nls\n```\n".into(),
                vault: Vault::None,
                embeds: Default::default(),
                doc: Computed(None),
            },
        );
        assert_eq!(jobs(&cmds), ["sh"]);
        state.config.properties = PropertiesMode::Source;
        update(&mut state, Msg::ToggleProperties);
        let cmds = update(&mut state, Msg::ToggleProperties);
        assert_eq!(state.properties, PropertiesMode::Source);
        assert_eq!(jobs(&cmds), ["yaml"]);
        // asked for once: hidden and shown again, it's pending or done
        update(&mut state, Msg::ToggleProperties);
        let cmds = update(&mut state, Msg::ToggleProperties);
        assert_eq!(jobs(&cmds), Vec::<String>::new());
    }

    /// `p` hides a note's properties and shows them again, as the config shows them; with the
    /// config hiding them, as rows. A title heads the heading path of a note without an H1.
    #[test]
    fn p_hides_and_shows_properties() {
        let md = format!("---\ntitle: The title\ntags: [a]\n---\n{}", sample());
        let mut state = loaded(&md, 60, 20);
        let rows = |state: &State| state.doc.as_ref().unwrap().layout.row_count();
        let shown = rows(&state);
        update(&mut state, Msg::ToggleProperties);
        assert_eq!(state.properties, PropertiesMode::Hide);
        // two rows and the blank one under them
        assert_eq!(rows(&state), shown - 3);
        assert_eq!(state.status.as_deref(), Some("properties: hidden"));
        update(&mut state, Msg::ToggleProperties);
        assert_eq!(
            (state.properties, rows(&state)),
            (PropertiesMode::Show, shown)
        );
        // shown again from the top, they're on screen, not above it
        assert_eq!(state.scroll, 0);
        let layout = &state.doc.as_ref().unwrap().layout;
        assert_eq!(layout.row_text(0).trim(), "title  The title");
        // scrolled into the note past them, the view keeps its line as they come and go (shown
        // from a view at the top once hidden, they show at the top)
        update(
            &mut state,
            Msg::Scroll {
                by: ScrollBy::Rows(10),
            },
        );
        let line = top_line(&state);
        update(&mut state, Msg::ToggleProperties);
        assert_eq!(top_line(&state), line);
        update(&mut state, Msg::ToggleProperties);
        assert_eq!(top_line(&state), line);
        state.config.properties = PropertiesMode::Source;
        update(&mut state, Msg::ToggleProperties);
        update(&mut state, Msg::ToggleProperties);
        assert_eq!(state.properties, PropertiesMode::Source);
        let doc = state.doc.as_ref().unwrap();
        assert_eq!(crate::ui::heading_path(doc, 0), ["The title"]);
        let first = doc.layout.headings[0].row;
        assert_eq!(
            crate::ui::heading_path(doc, first),
            ["The title", "Heading 1"]
        );
    }

    fn top_line(state: &State) -> u32 {
        let layout = &state.doc.as_ref().unwrap().layout;
        (layout.rows_from(state.scroll))
            .find(|r| !r.src.is_none())
            .unwrap()
            .src
            .start
    }

    fn sample() -> String {
        (1..=60)
            .map(|i| format!("## Heading {i}\n\nparagraph {i} with enough words to wrap at narrow widths, and then some more words.\n"))
            .collect::<Vec<_>>()
            .join("\n")
    }

    #[test]
    fn a_note_in_an_obsidian_vault_reads_as_obsidians() {
        let load = |state: &mut State, vault| {
            update(
                state,
                Msg::DocLoaded {
                    path: "t.md".into(),
                    mtime: None,
                    text: "a\nb\n".into(),
                    vault,
                    embeds: Default::default(),
                    doc: Computed(None),
                },
            );
            state.doc.as_ref().unwrap().dialect
        };
        let shown = Dialect::Obsidian { line_breaks: true };
        let mut state = loaded("x", 40, 10);
        assert_eq!(load(&mut state, Vault::None), Dialect::CommonMark);
        assert_eq!(load(&mut state, Vault::Obsidian), shown);
        let strict = Dialect::Obsidian { line_breaks: false };
        assert_eq!(load(&mut state, Vault::ObsidianStrict), strict);
        let config = Config {
            flavor: Flavor::CommonMark,
            ..Config::default()
        };
        let mut state = State::new(Theme::builtin(), config);
        assert_eq!(load(&mut state, Vault::Obsidian), Dialect::CommonMark);
    }

    #[test]
    fn scrolling_clamps() {
        let mut state = loaded(&sample(), 80, 20);
        update(
            &mut state,
            Msg::Scroll {
                by: ScrollBy::Rows(-5),
            },
        );
        assert_eq!(state.scroll, 0);
        update(
            &mut state,
            Msg::Scroll {
                by: ScrollBy::Bottom,
            },
        );
        assert_eq!(state.scroll, state.max_scroll());
        update(
            &mut state,
            Msg::Scroll {
                by: ScrollBy::Page(Dir::Prev),
            },
        );
        assert_eq!(state.scroll, state.max_scroll() - 19);
        update(&mut state, Msg::Scroll { by: ScrollBy::Top });
        assert_eq!(state.scroll, 0);
    }

    #[test]
    fn resize_keeps_the_top_source_line() {
        let mut state = loaded(&sample(), 100, 20);
        update(
            &mut state,
            Msg::Scroll {
                by: ScrollBy::Rows(57),
            },
        );
        let line = top_line(&state);
        for w in [40, 63, 120, 100] {
            update(
                &mut state,
                Msg::Resize {
                    size: Size { w, h: 20 },
                },
            );
            assert_eq!(top_line(&state), line, "width {w}");
        }
    }

    #[test]
    fn previous_layout_is_reused() {
        let mut state = loaded(&sample(), 100, 20);
        update(
            &mut state,
            Msg::Resize {
                size: Size { w: 50, h: 20 },
            },
        );
        let ptr = |s: &State| s.doc.as_ref().unwrap().layout.spans.as_ptr();
        let narrow = ptr(&state);
        update(
            &mut state,
            Msg::Resize {
                size: Size { w: 100, h: 20 },
            },
        );
        update(
            &mut state,
            Msg::Resize {
                size: Size { w: 50, h: 20 },
            },
        );
        assert_eq!(ptr(&state), narrow);
    }

    #[test]
    fn table_mode_cycles_and_keeps_the_top_line() {
        let mut md = sample();
        md.push_str("\n| Module | Description |\n|---|---|\n");
        for i in 0..30 {
            md.push_str(&format!(
                "| module-{i} | a description long enough to need wrapping in a narrow column {i} |\n"
            ));
        }
        md.push_str("\nafter the table\n");
        let mut state = loaded(&md, 60, 20);
        update(
            &mut state,
            Msg::Scroll {
                by: ScrollBy::Bottom,
            },
        );
        update(
            &mut state,
            Msg::Scroll {
                by: ScrollBy::Rows(-12),
            },
        );
        let line = top_line(&state);
        let rows = |s: &State| s.doc.as_ref().unwrap().layout.row_count();
        let mut counts = vec![rows(&state)];
        for expected in ["grid", "records", "auto"] {
            update(&mut state, Msg::ToggleTableMode);
            assert_eq!(
                state.status.as_deref(),
                Some(&*format!("tables: {expected}"))
            );
            assert_eq!(top_line(&state), line, "after switching to {expected}");
            counts.push(rows(&state));
        }
        assert_eq!(state.table_mode, TableMode::Auto);
        assert_eq!(counts[0], counts[3]);
        assert!(
            counts[2] > counts[1],
            "records take more rows than a grid: {counts:?}"
        );
    }

    #[test]
    fn heading_jumps() {
        let mut state = loaded(&sample(), 100, 20);
        update(&mut state, Msg::JumpHeading { dir: Dir::Next });
        let first = state.scroll;
        assert!(first > 0);
        update(&mut state, Msg::JumpHeading { dir: Dir::Next });
        assert!(state.scroll > first);
        update(&mut state, Msg::JumpHeading { dir: Dir::Prev });
        assert_eq!(state.scroll, first);
    }

    fn code_doc() -> String {
        let mut md = String::from("```rust\nfn main() {}\n```\n\n");
        md.push_str(&sample());
        md.push_str("\n```ts\nconst x = 1;\n```\n\n```text\nplain\n```\n\n");
        md.push_str("```rust\nfn main() {}\n```\n\n```kotlin\nval long = \"");
        md.push_str(&"x".repeat(120));
        md.push_str("\"\n```\n");
        md
    }

    fn jobs(cmds: &[Cmd]) -> Vec<(CodeId, bool)> {
        cmds.iter()
            .filter_map(|c| match c {
                Cmd::Highlight(job) => Some((job.block, job.urgent)),
                _ => None,
            })
            .collect()
    }

    fn load_cmds(state: &mut State, text: String) -> Vec<Cmd> {
        update(
            state,
            Msg::DocLoaded {
                path: "t.md".into(),
                mtime: None,
                text: text.into(),
                vault: Vault::None,
                embeds: Default::default(),
                doc: Computed(None),
            },
        )
    }

    #[test]
    fn highlighting_starts_with_the_visible_blocks() {
        let mut state = loaded("", 80, 10);
        let cmds = load_cmds(&mut state, code_doc());
        // block 2 is `text`; block 3 has the same key as block 0
        assert_eq!(jobs(&cmds), [(0, true), (1, false), (4, false)]);

        // scrolling blocks into view moves them to the front, once each
        let mut urged = jobs(&update(
            &mut state,
            Msg::Scroll {
                by: ScrollBy::Bottom,
            },
        ));
        for _ in 0..30 {
            urged.extend(jobs(&update(
                &mut state,
                Msg::Scroll {
                    by: ScrollBy::Rows(-1),
                },
            )));
        }
        urged.sort_unstable();
        assert_eq!(urged, [(1, true), (4, true)]);

        // results clear the pending state
        let Some(Cmd::Highlight(job)) = cmds_for(&state, 1) else {
            panic!("block 1 is still pending");
        };
        update(&mut state, job.run());
        assert!(state.highlights.get(job.key).is_some());
        assert!(!state.highlights.is_pending(job.key));
    }

    /// Load `path` as `text` and run the highlighting it asks for, whose keys come back.
    fn load_highlighted(state: &mut State, path: &str, text: &str) -> Vec<u64> {
        let cmds = update(
            state,
            Msg::DocLoaded {
                path: path.into(),
                mtime: None,
                text: text.into(),
                vault: Vault::None,
                embeds: Default::default(),
                doc: Computed(None),
            },
        );
        let mut asked = Vec::new();
        for cmd in cmds {
            if let Cmd::Highlight(job) = cmd {
                asked.push(job.key);
                update(state, job.run());
            }
        }
        asked
    }

    /// HL-017: a reload drops the highlighting only the version it replaced held, at once, and
    /// keeps that of the blocks it left alone and of the documents to go back to.
    #[test]
    fn a_reload_drops_the_highlighting_only_the_last_version_held() {
        let mut state = loaded("", 80, 10);
        let note = code_doc();
        let notes = load_highlighted(&mut state, "t.md", &note);
        assert_eq!(state.highlights.kept(), notes.len());
        // a file of code, small enough that forty versions pass no budget
        for n in 0..40 {
            let asked = load_highlighted(&mut state, "a.rs", &format!("let x = {n};\n"));
            let key = state.doc.as_ref().unwrap().layout.code[0].key.unwrap();
            assert_eq!(asked, [key]);
            assert!(state.highlights.get(key).is_some_and(|s| !s.partial));
            assert!(notes.iter().all(|&k| state.highlights.get(k).is_some()));
            assert_eq!(state.highlights.kept(), notes.len() + 1, "version {n}");
        }
        // back to a version it was: highlighted again
        assert_eq!(
            load_highlighted(&mut state, "a.rs", "let x = 3;\n").len(),
            1
        );

        // a note with one block changed: that block alone, whether the layout is spliced or not
        for n in 0..3 {
            let edited = format!("{note}\n```rust\nlet y = {n};\n```\n");
            let asked = load_highlighted(&mut state, "t.md", &edited);
            assert_eq!(asked.len(), 1, "edit {n}");
            assert!(notes.iter().all(|&k| state.highlights.get(k).is_some()));
            // the note's, its last block's, and the file's to go back to
            assert_eq!(state.highlights.kept(), notes.len() + 2, "edit {n}");
        }
    }

    /// MEM-038: a document to go back to that gave its layout up keeps its highlighting too.
    #[test]
    fn a_reload_keeps_the_highlighting_of_a_document_without_its_layout() {
        let mut state = loaded("", 80, 10);
        let held = load_highlighted(&mut state, "0.md", &code_doc());
        assert!(!held.is_empty());
        for n in 1..4 {
            load_highlighted(&mut state, &format!("{n}.md"), "# No code\n");
        }
        assert!(load_highlighted(&mut state, "a.md", &code_doc()).is_empty());
        let first = state.cache.iter().find(|d| d.source == "0.md".into());
        assert!(!first.unwrap().laid_out);
        load_highlighted(&mut state, "a.md", "# No code now\n");
        assert!(held.iter().all(|&k| state.highlights.get(k).is_some()));
    }

    /// PGR-013: many files of code opened in turn keep the highlighting of those to go back to,
    /// not of every one.
    #[test]
    fn a_long_session_keeps_only_the_highlighting_a_document_holds() {
        let mut state = loaded("", 80, 10);
        let code: String = (0..300).map(|n| format!("let x{n} = \"{n}\";\n")).collect();
        for n in 0..60 {
            let text = format!("// file {n}\n{code}");
            let asked = load_highlighted(&mut state, &format!("{n}.rs"), &text);
            assert_eq!(asked.len(), 1);
        }
        let held: Vec<u64> = (state.doc.iter().chain(&state.cache))
            .flat_map(|d| d.doc.code_blocks().into_iter().filter_map(highlight::key))
            .collect();
        assert_eq!(held.len(), 16);
        assert!(held.iter().all(|&k| state.highlights.get(k).is_some()));
        // the budget lets them reach twice what a sweep left
        assert!(
            state.highlights.kept() <= 2 * held.len() + 1,
            "{}",
            state.highlights.kept()
        );
    }

    /// The pending job for `block`, recreated the way a fresh load would.
    fn cmds_for(state: &State, block: CodeId) -> Option<Cmd> {
        let doc = state.doc.as_ref()?;
        let key = doc.layout.code[block as usize].key?;
        state.job(doc, block, key, false)
    }

    /// Apply `msg`, then run the jobs it asks for inline, as a replay does.
    fn replay_step(state: &mut State, msg: Msg) {
        for cmd in update(state, msg) {
            let Cmd::Highlight(job) = cmd else {
                panic!("a marker asks only for highlighting: {cmd:?}");
            };
            assert!(update(state, job.run()).is_empty());
        }
    }

    #[test]
    fn replayed_highlights_are_recomputed() {
        let mut state = loaded("", 80, 10);
        load_cmds(&mut state, code_doc());
        let key = state.doc.as_ref().unwrap().layout.code[1].key.unwrap();
        let replayed = |doc_gen| Msg::Highlighted {
            doc_gen,
            block: 1,
            lines: None,
            spans: Computed(None),
        };
        assert!(
            update(&mut state, replayed(7)).is_empty(),
            "another document's block"
        );
        let doc_gen = state.generation;
        let cmds = update(&mut state, replayed(doc_gen));
        assert!(
            state.highlights.get(key).is_none(),
            "update leaves the work to the job"
        );
        assert!(
            matches!(&cmds[..], [Cmd::Highlight(job)] if job.key == key && job.first.is_none())
        );
        replay_step(&mut state, replayed(doc_gen));
        let spans = state.highlights.get(key).expect("recomputed");
        assert!(!spans.partial && !spans.line(0).is_empty());
    }

    /// A partial result's marker replays as that many lines (O-05).
    #[test]
    fn replayed_partial_highlights_keep_their_length() {
        let mut state = loaded("", 80, 10);
        load_cmds(&mut state, code_doc());
        let key = state.doc.as_ref().unwrap().layout.code[1].key.unwrap();
        let doc_gen = state.generation;
        replay_step(
            &mut state,
            Msg::Highlighted {
                doc_gen,
                block: 1,
                lines: Some(1),
                spans: Computed(None),
            },
        );
        let spans = state.highlights.get(key).expect("recomputed");
        assert!(spans.partial && spans.line_count() == 1);
    }

    /// Every switch of document or theme tells the worker which jobs are still wanted.
    #[test]
    fn loads_and_theme_switches_name_the_wanted_jobs() {
        let mut state = loaded("", 80, 10);
        let cmds = load_cmds(&mut state, code_doc());
        let only = |state: &State| {
            Cmd::HighlightOnly(Epoch {
                doc_gen: state.generation,
                rules: state.syntax.id,
            })
        };
        assert_eq!(cmds.first(), Some(&only(&state)));
        let other = Theme::builtins()
            .into_iter()
            .find(|t| SyntaxTheme::new(&t.syntax).id != state.syntax.id)
            .expect("a theme with other [syntax] rules");
        let cmds = state.set_theme(other);
        assert_eq!(cmds.first(), Some(&only(&state)));
    }

    #[test]
    fn b_trades_the_themes_background_for_the_terminals_across_switches() {
        let mut state = loaded(&code_doc(), 80, 10);
        let bg = |s: &State| s.theme.style(crate::theme::StyleKey::Text).bg;
        let code = |s: &State| s.theme.style(crate::theme::StyleKey::CodeBlock).bg;
        let (designed, code_bg) = (bg(&state), code(&state));
        assert!(state.theme_bg && designed.is_some());
        let (layout, rules) = (
            state.doc.as_ref().unwrap().layout.row_count(),
            state.syntax.id,
        );

        // only a repaint: the same layout and highlighting, and code keeps its background
        update(&mut state, Msg::ToggleThemeBg);
        assert!(!state.theme_bg);
        assert_eq!(bg(&state), None);
        assert_eq!(code(&state), code_bg);
        assert_eq!(state.status.as_deref(), Some("background: the terminal's"));
        assert_eq!(state.doc.as_ref().unwrap().layout.row_count(), layout);
        assert_eq!(state.syntax.id, rules);

        // a theme picked meanwhile comes without its background, and still counts as light
        update(&mut state, Msg::OpenThemes);
        update(&mut state, Msg::ThemesTone { dir: Dir::Next });
        update(&mut state, Msg::OutlinePick);
        assert_eq!(state.theme.name, "gruvbox-light");
        assert_eq!(bg(&state), None);
        update(&mut state, Msg::OpenThemes);
        assert!(state.outline.as_ref().unwrap().light);
        update(&mut state, Msg::OutlineClose);

        update(&mut state, Msg::ToggleThemeBg);
        assert!(state.theme_bg);
        assert!(bg(&state).is_some_and(|b| Some(b) != designed));
        assert!(state.active_settings().theme_bg);
    }

    /// Diagrams can't wrap, so they scroll sideways with code wrap on (ADR-35).
    #[test]
    fn diagrams_scroll_sideways_with_wrap_on() {
        let labels: String = (0..6)
            .map(|i| format!("P{i}->>P{}: message {i}\n", i + 1))
            .collect();
        let md = format!("```mermaid\nsequenceDiagram\n{labels}```\n");
        let mut state = loaded(&md, 40, 20);
        assert!(state.code_wrap);
        let max = state.doc.as_ref().unwrap().layout.code[0].max_x();
        assert!(max > 8, "the diagram is wider than the text: {max}");
        update(&mut state, Msg::ScrollCodeX { by: 8 });
        assert_eq!(state.code_x, 8);
        assert!(state.status.is_none());
    }

    #[test]
    fn code_scrolls_sideways_only_without_wrapping() {
        let mut state = loaded(&code_doc(), 60, 10);
        update(
            &mut state,
            Msg::Scroll {
                by: ScrollBy::Bottom,
            },
        );
        update(&mut state, Msg::ScrollCodeX { by: 8 });
        assert_eq!(state.code_x, 0);
        assert!(state.status.as_deref().unwrap().contains("press w"));

        update(&mut state, Msg::Scroll { by: ScrollBy::Top });
        update(
            &mut state,
            Msg::Scroll {
                by: ScrollBy::Rows(57),
            },
        );
        let line = top_line(&state);
        update(&mut state, Msg::ToggleCodeWrap);
        assert!(!state.code_wrap);
        assert_eq!(top_line(&state), line);
        update(
            &mut state,
            Msg::Scroll {
                by: ScrollBy::Bottom,
            },
        );
        let max = state.doc.as_ref().unwrap().layout.code[4].max_x();
        assert!(max > 8);
        update(&mut state, Msg::ScrollCodeX { by: 8 });
        assert_eq!(state.code_x, 8);
        for _ in 0..40 {
            update(&mut state, Msg::ScrollCodeX { by: 8 });
        }
        assert_eq!(state.code_x, max);
        update(&mut state, Msg::ScrollCodeX { by: -100 });
        assert_eq!(state.code_x, 0);

        // with no code on screen, the offset stays put
        update(&mut state, Msg::ScrollCodeX { by: 8 });
        update(&mut state, Msg::Scroll { by: ScrollBy::Top });
        update(
            &mut state,
            Msg::Scroll {
                by: ScrollBy::Rows(5),
            },
        );
        update(&mut state, Msg::ScrollCodeX { by: 8 });
        assert_eq!(state.code_x, 8);
    }

    #[test]
    fn start_line_applies_to_the_first_load() {
        let mut state = State::new(
            Theme::builtin(),
            Config {
                start_line: Some(41),
                ..Config::default()
            },
        );
        update(
            &mut state,
            Msg::Init {
                size: Size { w: 80, h: 20 },
            },
        );
        let msg = Msg::DocLoaded {
            path: "t.md".into(),
            mtime: None,
            text: sample().into(),
            vault: Vault::None,
            embeds: Default::default(),
            doc: Computed(None),
        };
        update(&mut state, msg.clone());
        assert_eq!(top_line(&state), 41);
        update(&mut state, msg);
        assert_eq!(state.scroll, 0);
    }

    // --- P4: links, history, search, outline -------------------------------------------------

    fn load_at(state: &mut State, path: &str, text: &str) -> Vec<Cmd> {
        update(
            state,
            Msg::DocLoaded {
                path: path.into(),
                mtime: None,
                text: text.into(),
                vault: Vault::None,
                embeds: Default::default(),
                doc: Computed(None),
            },
        )
    }

    /// The answers for all of a document's local targets.
    fn links_in(doc_gen: u64, resolved: Vec<Resolved>) -> Msg {
        Msg::LinksResolved {
            doc_gen,
            from: None,
            resolved,
        }
    }

    fn linked() -> String {
        let mut md = String::from("# A\n\nsee [b](b.md#part-two) and [[gone]] and [x](#later)\n\n");
        md.push_str(&sample());
        md.push_str("\n## Later\n\nthe end, with <https://example.com>\n");
        md
    }

    fn b_doc() -> String {
        let mut md = String::from("# B\n\n");
        md.push_str(&sample());
        md.push_str("\n## Part two\n\nback to [a](a.md)\n");
        md
    }

    /// `a.md` loaded and its links resolved: `b.md` exists, `gone.md` doesn't.
    fn walker() -> State {
        let mut state = loaded("", 80, 20);
        let cmds = load_at(&mut state, "a.md", &linked());
        let Some(Cmd::ResolveLinks {
            doc_gen, targets, ..
        }) = cmds
            .iter()
            .find(|c| matches!(c, Cmd::ResolveLinks { .. }))
            .cloned()
        else {
            panic!("no ResolveLinks in {cmds:?}");
        };
        assert_eq!(
            targets,
            [
                ("a.md".into(), LocalTarget::Path("b.md".into())),
                ("a.md".into(), LocalTarget::Wiki("gone".into()))
            ]
        );
        update(
            &mut state,
            Msg::LinksResolved {
                doc_gen,
                from: None,
                resolved: vec![
                    Resolved::Found("b.md".into()),
                    Resolved::Broken("no such file: gone.md".into()),
                ],
            },
        );
        state
    }

    fn focused_dest(state: &State) -> Option<String> {
        let doc = state.doc.as_ref()?;
        Some(doc.doc.links[state.focus? as usize].dest.to_string())
    }

    fn path(state: &State) -> &str {
        state
            .doc
            .as_ref()
            .unwrap()
            .source
            .as_path()
            .to_str()
            .unwrap()
    }

    /// RLD-006: the resolver's and git's answers, which every reload asks for, take a frame only
    /// where the document on screen shows otherwise with them.
    #[test]
    fn answers_that_say_the_same_take_no_frame() {
        let mut state = walker();
        assert!(state.take_redraw(), "a broken link shows as one");
        let found = |path: &str| Resolved::Found(path.into());
        let gone = || Resolved::Broken("no such file: gone.md".into());
        let drawn = |state: &mut State, msg: Msg| {
            assert!(!state.may_show(&msg), "it asks for its frame itself");
            update(state, msg);
            state.take_redraw()
        };
        let links =
            |state: &State, resolved: [Resolved; 2]| links_in(state.generation, resolved.into());
        let git = |state: &State, total: &str, untracked: bool| Msg::GitDiff {
            doc_gen: state.generation,
            untracked,
            total: total.into(),
            unstaged: "".into(),
        };
        let msg = links(&state, [found("b.md"), gone()]);
        assert!(!drawn(&mut state, msg), "as before");
        let msg = links(&state, [found("sub/b.md"), gone()]);
        assert!(!drawn(&mut state, msg), "a link that works shows the same");
        let msg = links(&state, [found("sub/b.md"), found("gone.md")]);
        assert!(drawn(&mut state, msg), "no longer broken");

        let msg = git(&state, "", false);
        assert!(!drawn(&mut state, msg), "no changes");
        let msg = git(&state, "@@ -0,0 +1 @@\n+# A\n", false);
        assert!(drawn(&mut state, msg.clone()));
        assert!(!drawn(&mut state, msg), "the same ones");
        let msg = git(&state, "", true);
        assert!(drawn(&mut state, msg));

        // the document left meanwhile
        let left = links(&state, [gone(), gone()]);
        load_at(&mut state, "b.md", "# B\n");
        state.take_redraw();
        assert!(!drawn(&mut state, left));

        // a diff's path shows as a link once it leads to a file
        load_at(&mut state, "-", &paged_diff());
        state.take_redraw();
        let msg = links(&state, [found("src/x.rs"), gone()]);
        assert!(drawn(&mut state, msg));
    }

    /// RLD-002: a reload starts each link to a target the old document had where the
    /// resolver's answer left it, so its frame shows them as they were; a new target waits,
    /// and the resolver is asked again for every one, to correct a file that came or went.
    #[test]
    fn a_reload_keeps_its_links_answers_until_the_resolvers() {
        let mut state = walker();
        let edited = format!("{}\nand [c](c.md) too\n", linked());
        let cmds = load_at(&mut state, "a.md", &edited);
        let doc = state.doc.as_ref().unwrap();
        let state_of = |dest: &str| {
            let id = doc.doc.links.iter().position(|l| *l.dest == *dest);
            &doc.links[id.unwrap_or_else(|| panic!("no link to {dest}"))]
        };
        assert_eq!(
            *state_of("b.md#part-two"),
            LinkState::Doc {
                path: "b.md".into(),
                frag: Some("part-two".into())
            }
        );
        assert_eq!(
            *state_of("gone"),
            LinkState::Broken("no such file: gone.md".into())
        );
        assert_eq!(*state_of("c.md"), LinkState::Pending);
        let asked = cmds.iter().find_map(|c| match c {
            Cmd::ResolveLinks { targets, .. } => Some(targets.len()),
            _ => None,
        });
        assert_eq!(asked, Some(3));

        // another file of the same name starts from nothing
        let cmds = load_at(&mut state, "sub/a.md", &edited);
        assert!(cmds.iter().any(|c| matches!(c, Cmd::ResolveLinks { .. })));
        let doc = state.doc.as_ref().unwrap();
        let pending = doc
            .links
            .iter()
            .filter(|s| **s == LinkState::Pending)
            .count();
        assert_eq!(pending, 3);
    }

    #[test]
    fn tab_cycles_links_from_the_top_of_the_viewport() {
        let mut state = walker();
        let tab = |s: &mut State, dir| update(s, Msg::FocusLink { dir });
        tab(&mut state, Dir::Next);
        assert_eq!(focused_dest(&state).as_deref(), Some("b.md#part-two"));
        assert_eq!(state.focus_text().as_deref(), Some("b.md#part-two"));
        tab(&mut state, Dir::Next);
        assert_eq!(focused_dest(&state).as_deref(), Some("gone"));
        assert!(state.focus_text().unwrap().contains("✗ no such file"));
        tab(&mut state, Dir::Next);
        tab(&mut state, Dir::Next);
        // the autolink at the end: scrolled into view
        assert_eq!(focused_dest(&state).as_deref(), Some("https://example.com"));
        assert_eq!(state.scroll, state.max_scroll());
        tab(&mut state, Dir::Next);
        assert_eq!(focused_dest(&state).as_deref(), Some("b.md#part-two"));
        assert_eq!(state.scroll, 2, "scrolled just enough to show it");
        assert!(state.status.as_deref().unwrap().contains("wrapped"));
        tab(&mut state, Dir::Prev);
        assert_eq!(focused_dest(&state).as_deref(), Some("https://example.com"));

        // with the focus scrolled away, Tab starts again from the top of the viewport
        update(&mut state, Msg::Scroll { by: ScrollBy::Top });
        tab(&mut state, Dir::Next);
        assert_eq!(focused_dest(&state).as_deref(), Some("b.md#part-two"));
    }

    /// The screen cell of `link`'s first cell, as the view draws it from `state.scroll`.
    fn cell_of(state: &State, link: LinkId) -> (u16, u16) {
        let layout = &state.doc.as_ref().unwrap().layout;
        let hit = layout.hits.iter().find(|h| h.link == link).unwrap();
        let row = hit.row.checked_sub(state.scroll).expect("on screen");
        (layout.numbers + hit.cols.start as u16, row as u16)
    }

    #[test]
    fn a_click_follows_the_link_under_it() {
        let mut state = walker();
        let click = |s: &mut State, (col, row)| update(s, Msg::Click { col, row });

        // `[x](#later)`, link 2: a jump within the document, which Back undoes
        let at = cell_of(&state, 2);
        click(&mut state, at);
        assert!(
            state.scroll > 0 && top_line(&state) > 120,
            "landed on Later"
        );
        update(&mut state, Msg::Back);
        assert_eq!(state.scroll, 0);

        // `[b](b.md#part-two)`, link 0: a load, with the link focused
        let (col, row) = cell_of(&state, 0);
        let cmds = click(&mut state, (col, row));
        assert_eq!(only_load(&cmds), Some("b.md"));
        assert_eq!(focused_dest(&state).as_deref(), Some("b.md#part-two"));
        // a click meanwhile does nothing: the screen is about to change under it
        assert!(only_load(&click(&mut state, (col, row))).is_none());
        load_at(&mut state, "b.md", &b_doc());
        assert_eq!(path(&state), "b.md");
        update(&mut state, Msg::Back);
        load_at(&mut state, "a.md", &linked());

        // the cell after the link's text, the status bar, and a cell off the screen: nothing
        let (col, row) = cell_of(&state, 0);
        let before = (state.scroll, state.focus);
        for at in [(col + 1, row), (col, 19), (col, 400)] {
            assert!(click(&mut state, at).is_empty(), "{at:?}");
            assert_eq!((state.scroll, state.focus), before, "{at:?}");
        }
        // nor one over a popup
        update(&mut state, Msg::OpenOutline);
        assert!(only_load(&click(&mut state, (col, row))).is_none());
        update(&mut state, Msg::OutlineClose);

        // line numbers move the link right
        update(&mut state, Msg::ToggleLineNumbers);
        let layout = &state.doc.as_ref().unwrap().layout;
        assert!(layout.numbers > 0, "line numbers on for markdown");
        assert!(
            click(&mut state, (col, row)).is_empty(),
            "left of the link now"
        );
        let at = cell_of(&state, 0);
        assert_eq!(only_load(&click(&mut state, at)), Some("b.md"));
    }

    /// A link in a table's sticky header follows from where the header is drawn, at the top.
    #[test]
    fn a_click_on_a_sticky_header_follows_its_link() {
        let mut md = String::from("# T\n\n| [name](#t) | value |\n|---|---|\n");
        for i in 0..40 {
            md.push_str(&format!("| row {i} | {i} |\n"));
        }
        let mut state = loaded(&md, 60, 12);
        let (col, row) = cell_of(&state, 0);
        update(
            &mut state,
            Msg::Scroll {
                by: ScrollBy::Rows(10),
            },
        );
        let layout = &state.doc.as_ref().unwrap().layout;
        let header = crate::ui::sticky_header(layout, 10, 11).expect("the header sticks");
        // drawn from the top of the screen, as many rows down as it is into the header
        let row = row - header.start as u16;
        assert!(state.link_at(col, row + 10).is_none(), "scrolled away");
        update(&mut state, Msg::Click { col, row });
        assert_eq!(state.scroll, 0, "followed #t to the top");
        assert_eq!(state.back.len(), 1);
    }

    /// The rows a table's sticky header covers aren't on screen: a link there isn't focused by
    /// `Tab`, and picked from the link list, it's scrolled out from under the header.
    #[test]
    fn a_link_under_a_sticky_header_is_not_on_screen() {
        let mut md = String::from("# T\n\n| name | value |\n|---|---|\n");
        for i in 0..40 {
            md.push_str(&format!("| [r{i}x](#t) | {i} |\n"));
        }
        let mut state = loaded(&md, 60, 12);
        update(
            &mut state,
            Msg::Scroll {
                by: ScrollBy::Rows(10),
            },
        );
        let layout = &state.doc.as_ref().unwrap().layout;
        let header = crate::ui::sticky_header(layout, 10, 11).expect("the header sticks");
        let covered = layout
            .hits
            .iter()
            .find(|h| h.row == 10)
            .expect("a link in the first row under the header");
        let (row, link) = (covered.row, covered.link);
        assert!(!state.visible(row), "drawn over by the header");
        assert!(state.visible(10 + header.len() as u32), "the row below it");

        update(&mut state, Msg::FocusLink { dir: Dir::Next });
        let focus = state.visible_focus().expect("a link on screen is focused");
        assert_ne!(focus, link);
        assert_eq!(state.scroll, 10, "it was on screen already");

        update(&mut state, Msg::OpenLinks);
        update(
            &mut state,
            Msg::OutlineFilter {
                text: format!("r{link}x"),
                cursor: Cursor::END,
            },
        );
        update(&mut state, Msg::OutlinePick);
        assert_eq!(state.visible_focus(), Some(link), "scrolled into view");
        assert!(state.visible(row));
    }

    #[test]
    fn m_toggles_the_mouse_and_s_saves_it() {
        let mut state = loaded(&sample(), 80, 20);
        assert!(state.mouse, "on by default");
        assert_eq!(update(&mut state, Msg::ToggleMouse), [Cmd::Mouse(false)]);
        assert!(
            state
                .status
                .as_deref()
                .unwrap()
                .contains("terminal selects")
        );
        assert!(!state.active_settings().mouse);
        assert_eq!(update(&mut state, Msg::ToggleMouse), [Cmd::Mouse(true)]);
        assert!(state.active_settings().mouse);
    }

    #[test]
    fn a_jump_marks_where_it_landed_until_the_next_key() {
        let mut state = walker();
        let line_of = |md: &str, line: &str| md.lines().position(|l| l == line).unwrap() as u32 + 1;
        let later = line_of(&linked(), "## Later");
        let marked = |state: &State| state.landed.map(|l| (l.start, l.end));

        // `[x](#later)`, within the document; painted across the row on the page's background
        let at = cell_of(&state, 2);
        update(
            &mut state,
            Msg::Click {
                col: at.0,
                row: at.1,
            },
        );
        assert_eq!(marked(&state), Some((later, later)));
        let mut grid = crate::grid::Grid::empty(crate::geom::Rect::new(0, 0, 80, 20));
        crate::ui::view(&state, &mut grid);
        let layout = &state.doc.as_ref().unwrap().layout;
        let y = |src: u32| {
            let mut rows = layout.rows_from(0);
            let row = rows.position(|r| r.src.start == src).unwrap() as u32;
            (row - state.scroll) as u16
        };
        let style = |key| state.theme.style(key).bg.unwrap();
        assert_eq!(
            grid[(79, y(later))].bg(),
            style(crate::theme::StyleKey::Landed)
        );
        assert_eq!(
            grid[(79, y(later) + 1)].bg(),
            style(crate::theme::StyleKey::Text)
        );

        // the next key takes it away
        update(&mut state, Msg::Scroll { by: ScrollBy::Top });
        assert_eq!(state.landed, None);

        // a heading picked from the outline
        update(&mut state, Msg::OpenOutline);
        let text = "later".to_owned();
        update(
            &mut state,
            Msg::OutlineFilter {
                text,
                cursor: Cursor::END,
            },
        );
        update(&mut state, Msg::OutlinePick);
        assert_eq!(marked(&state), Some((later, later)));

        // a link picked from the links list is focused, not jumped to: no mark
        update(&mut state, Msg::Scroll { by: ScrollBy::Top });
        update(&mut state, Msg::OpenLinks);
        update(&mut state, Msg::OutlinePick);
        assert_eq!(state.landed, None);

        // into another document, marked once it has arrived; Back returns to a place, unmarked
        update(&mut state, Msg::Follow);
        assert_eq!(state.landed, None);
        load_at(&mut state, "b.md", &b_doc());
        let part_two = line_of(&b_doc(), "## Part two");
        assert_eq!(marked(&state), Some((part_two, part_two)));
        update(&mut state, Msg::Back);
        load_at(&mut state, "a.md", &linked());
        assert_eq!(state.landed, None);
    }

    /// A code line is marked on its block's background, which covers all but the margins.
    #[test]
    fn a_landed_code_line_is_tinted_on_its_block() {
        let mut state = loaded("", 80, 20);
        load_at(&mut state, "c.rs", "fn a() {}\nfn b() {}\n");
        let layout = &state.doc.as_ref().unwrap().layout;
        let row = |line| layout.row_for_line(line).unwrap();
        let (b, a, x) = (row(2), row(1), layout.margin + 1);
        state.land(b);
        let mut grid = crate::grid::Grid::empty(crate::geom::Rect::new(0, 0, 80, 20));
        crate::ui::view(&state, &mut grid);
        let bg = |key| state.theme.style(key).bg.unwrap();
        let landed = bg(crate::theme::StyleKey::Landed);
        assert_eq!(grid[(x, (b - state.scroll) as u16)].bg(), landed);
        assert_eq!(
            grid[(x, (a - state.scroll) as u16)].bg(),
            bg(crate::theme::StyleKey::CodeBlock)
        );
    }

    #[test]
    fn follow_and_come_back() {
        let mut state = walker();
        update(
            &mut state,
            Msg::Scroll {
                by: ScrollBy::Rows(1),
            },
        );
        update(&mut state, Msg::FocusLink { dir: Dir::Next });
        let a_gen = state.doc.as_ref().unwrap().generation;
        let cmds = update(&mut state, Msg::Follow);
        assert_eq!(only_load(&cmds), Some("b.md"));
        assert_eq!(path(&state), "a.md", "nothing changes until b.md arrives");

        load_at(&mut state, "b.md", &b_doc());
        assert_eq!(path(&state), "b.md");
        assert!(top_line(&state) >= 120, "landed on #part-two");
        assert_eq!(state.focus, None);

        assert_eq!(check_of(&update(&mut state, Msg::Back)), Some("a.md"));
        let cmds = load_at(&mut state, "a.md", &linked());
        assert!(
            !cmds.iter().any(|c| matches!(c, Cmd::ResolveLinks { .. })),
            "the cached document is reused"
        );
        let doc = state.doc.as_ref().unwrap();
        assert_eq!(doc.generation, a_gen);
        assert_eq!(state.scroll, 1);
        assert_eq!(focused_dest(&state).as_deref(), Some("b.md#part-two"));

        assert_eq!(check_of(&update(&mut state, Msg::Forward)), Some("b.md"));
        load_at(&mut state, "b.md", &b_doc());
        assert!(top_line(&state) >= 120);
        update(&mut state, Msg::Forward);
        assert_eq!(state.status.as_deref(), Some("nothing to go forward to"));
    }

    /// `Shift-Backspace` goes back past the places in the file on screen, to the last place in
    /// another; `L` walks through the places passed again, as single steps back would have left
    /// them.
    #[test]
    fn back_file_passes_the_places_in_this_file() {
        let mut state = walker();
        update(
            &mut state,
            Msg::Scroll {
                by: ScrollBy::Rows(1),
            },
        );
        update(&mut state, Msg::FocusLink { dir: Dir::Next });
        assert_eq!(only_load(&update(&mut state, Msg::Follow)), Some("b.md"));
        load_at(&mut state, "b.md", &b_doc());
        let landed = state.scroll;
        state.jump_local(5);
        state.jump_local(9);
        assert_eq!(state.back.len(), 3);

        assert_eq!(check_of(&update(&mut state, Msg::BackFile)), Some("a.md"));
        assert_eq!(path(&state), "a.md", "cached, so shown before it's read");
        assert_eq!((state.back.len(), state.forward.len()), (0, 3));
        load_at(&mut state, "a.md", &linked());
        assert_eq!(state.scroll, 1);
        assert_eq!(focused_dest(&state).as_deref(), Some("b.md#part-two"));
        assert!(state.back.is_empty());

        assert_eq!(check_of(&update(&mut state, Msg::Forward)), Some("b.md"));
        load_at(&mut state, "b.md", &b_doc());
        assert_eq!(state.scroll, landed);
        update(&mut state, Msg::Forward);
        assert_eq!(state.scroll, 5);
        update(&mut state, Msg::Forward);
        assert_eq!(state.scroll, 9);
        update(&mut state, Msg::Forward);
        assert_eq!(state.status.as_deref(), Some("nothing to go forward to"));
    }

    #[test]
    fn back_file_with_no_other_file_behind() {
        let mut state = walker();
        update(&mut state, Msg::BackFile);
        assert_eq!(state.status.as_deref(), Some("nothing to go back to"));
        state.jump_local(5);
        assert!(update(&mut state, Msg::BackFile).is_empty());
        assert_eq!(state.status.as_deref(), Some("no other file to go back to"));
        assert_eq!(
            (state.scroll, state.back.len()),
            (5, 1),
            "the place is kept"
        );
    }

    /// A diff on stdin, as git pages it: `src/x.rs`, which is there, and `gone.rs`, which isn't.
    /// Its links: 0 `src/x.rs`, its hunks 1 `+12,2` and 2 `+31`, 3 `gone.rs` and its hunk 4.
    fn paged_diff() -> String {
        "diff --git a/src/x.rs b/src/x.rs\n--- a/src/x.rs\n+++ b/src/x.rs\n@@ -10,2 +12,2 @@\n\
         -a\n+b\n c\n@@ -30 +31 @@\n-p\n+q\ndiff --git a/gone.rs b/gone.rs\n--- a/gone.rs\n\
         +++ b/gone.rs\n@@ -1 +1 @@\n-x\n+y\n"
            .to_owned()
    }

    /// The diff loaded and its paths resolved.
    fn paged() -> State {
        let mut state = loaded("", 80, 20);
        let cmds = load_at(&mut state, "-", &paged_diff());
        assert_eq!(state.doc.as_ref().unwrap().filetype, FileType::DIFF);
        let Some(Cmd::ResolveLinks {
            doc_gen, targets, ..
        }) = cmds
            .iter()
            .find(|c| matches!(c, Cmd::ResolveLinks { .. }))
            .cloned()
        else {
            panic!("no ResolveLinks in {cmds:?}");
        };
        assert_eq!(
            targets,
            [
                ("-".into(), LocalTarget::Exact("src/x.rs".into())),
                ("-".into(), LocalTarget::Exact("gone.rs".into()))
            ]
        );
        // waiting for the resolver, a path is no link yet
        update(&mut state, Msg::FocusLink { dir: Dir::Next });
        assert_eq!(state.status.as_deref(), Some("no links"));
        update(
            &mut state,
            Msg::LinksResolved {
                doc_gen,
                from: None,
                resolved: vec![
                    Resolved::Found("src/x.rs".into()),
                    Resolved::Broken("no such file: gone.rs".into()),
                ],
            },
        );
        state.status = None;
        state
    }

    /// FEAT-029: a diff's path that leads to a file is a link, followed as a wiki link is, and
    /// `Back` returns to the diff; one that doesn't is no link, and isn't marked broken.
    #[test]
    fn a_diffs_paths_open_their_files_and_back_returns() {
        let mut state = paged();
        // on the path's cells, the code wrapped or shifted sideways
        let glyphs = state.theme.glyphs.clone();
        let doc = state.doc.as_mut().unwrap();
        let shown = |layout: &Layout, code_x: LineCol| {
            let hit = layout.hits.iter().find(|h| h.link == 0).unwrap();
            // the row's cells, ascii: a span's text cut or padded to its width
            let mut row = String::new();
            for (t, span) in layout.spans(hit.row as usize) {
                let w = usize::from(span.width);
                row.push_str(&format!("{t:w$}"));
            }
            let cols = layout.hit_cols(hit, code_x);
            let x = match hit.window {
                Some(_) => code_x.min(layout.code[0].max_x()) as usize,
                None => 0,
            };
            row[cols.start as usize + x..cols.end as usize + x].to_owned()
        };
        assert_eq!(shown(&doc.layout, 0), "src/x.rs");
        let params = doc.layout.params;
        let narrow = LayoutParams {
            code_wrap: false,
            width: 20,
            ..params
        };
        doc.relayout(&glyphs, narrow);
        assert!(doc.layout.hits[0].window.is_some());
        assert_eq!(shown(&doc.layout, 0), "", "past the window");
        assert_eq!(shown(&doc.layout, 10), "src/", "half in it");
        assert_eq!(
            shown(&doc.layout, 99),
            "src/x.rs",
            "shifted as far as it goes"
        );
        // focused, a link out of the window comes into it
        state.code_x = 0;
        update(&mut state, Msg::FocusLink { dir: Dir::Next });
        let doc = state.doc.as_mut().unwrap();
        assert_eq!(shown(&doc.layout, state.code_x), "src/x.rs");
        state.focus = None;
        state.code_x = 0;
        doc.relayout(&glyphs, params);
        assert!(
            doc.layout.hits.iter().any(|h| h.link == 3),
            "laid out, not shown"
        );
        assert!((0..3).all(|l| doc.shows(l)) && !doc.shows(3) && !doc.shows(4));

        // the file's path and its hunks (FEAT-030) are the stops and the entries `l` lists; the
        // missing file's are none
        let mut stops = Vec::new();
        for _ in 0..4 {
            update(&mut state, Msg::FocusLink { dir: Dir::Next });
            stops.extend(state.focus);
        }
        assert_eq!(stops, [0, 1, 2, 0]);
        let entries = super::find::link_entries(state.doc.as_ref().unwrap());
        let listed: Vec<&str> = entries.iter().map(|e| &*e.text).collect();
        assert_eq!(listed, ["src/x.rs#L12", "src/x.rs#L12", "src/x.rs#L31"]);

        let cmds = update(&mut state, Msg::Follow);
        assert_eq!(only_load(&cmds), Some("src/x.rs"));
        let rust: String = (1..=40).map(|n| format!("let x{n} = {n};\n")).collect();
        load_at(&mut state, "src/x.rs", &rust);
        assert_eq!(path(&state), "src/x.rs");
        assert_eq!(
            state.landed,
            Some(LineRange::line(12)),
            "landed on the hunk's line"
        );

        assert_eq!(check_of(&update(&mut state, Msg::Back)), Some("-"));
        load_at(&mut state, "-", &paged_diff());
        assert_eq!(path(&state), "-");
        assert_eq!(focused_dest(&state).as_deref(), Some("src/x.rs#L12"));
    }

    /// ACT-004: a file followed from a commit's diff has that commit's change in its gutter, on the
    /// lines where the working tree has it, and lands where the hunk's line is now. Back and forward
    /// keep it; the file opened any other way has the usual gutter.
    #[test]
    fn a_commits_file_has_its_change_in_the_gutter() {
        const HASH: &str = "9d552f3f8e79af05d0e9846ce0d836152878b047";
        let log = format!("commit {HASH}\n\n    fix\n\n{}", paged_diff());
        let rust: String = (1..=60).map(|n| format!("let x{n} = {n};\n")).collect();
        let since = |state: &State, commit: &str, known: bool, diff: &str| Msg::GitSince {
            doc_gen: state.doc.as_ref().unwrap().generation,
            commit: commit.into(),
            known,
            diff: diff.into(),
        };
        let asked = |cmds: &[Cmd]| {
            cmds.iter().find_map(|c| match c {
                Cmd::GitSince { path, commit, .. } => Some((path.clone(), commit.clone())),
                _ => None,
            })
        };
        let usual = |cmds: &[Cmd]| cmds.iter().any(|c| matches!(c, Cmd::RunGit { .. }));
        let rows = |state: &State| state.doc.as_ref().unwrap().marks.as_ref().map(mark_lines);
        let commit = |state: &State| {
            let marks = state.doc.as_ref().unwrap().marks.as_ref();
            marks.and_then(|m| m.commit().map(str::to_owned))
        };

        let mut state = loaded("", 80, 20);
        load_at(&mut state, "-", &log);
        let doc_gen = state.generation;
        let found = Resolved::Found("src/x.rs".into());
        let resolved = vec![found, Resolved::Broken("gone".into())];
        update(&mut state, links_in(doc_gen, resolved));
        // the second hunk, `-30 +31`
        for _ in 0..3 {
            update(&mut state, Msg::FocusLink { dir: Dir::Next });
        }
        update(&mut state, Msg::Follow);
        let cmds = load_at(&mut state, "src/x.rs", &rust);
        assert_eq!(asked(&cmds), Some(("src/x.rs".into(), HASH.into())));
        assert!(!usual(&cmds));
        assert_eq!(state.landed, Some(LineRange::line(31)));
        // ten lines came in above it since, and the first hunk's line was edited
        let moved = "@@ -12 +12 @@\n-b\n+B\n@@ -20,0 +21,10 @@\n+more\n";
        // an answer about another commit is nothing to it, nor is the usual one, asked for before
        let msg = since(&state, "0123abc", true, "");
        update(&mut state, msg);
        git_diff(&mut state, "@@ -1 +1 @@\n", "");
        assert_eq!(rows(&state), None);
        let msg = since(&state, HASH, true, moved);
        update(&mut state, msg);
        assert_eq!(rows(&state), Some(vec![41]));
        assert_eq!(commit(&state).as_deref(), Some(HASH));
        assert_eq!(state.landed, Some(LineRange::line(41)));
        assert_eq!(state.scroll, 40 - 7);
        let mut grid = crate::grid::Grid::empty(crate::geom::Rect::new(0, 0, 80, 20));
        crate::ui::view(&state, &mut grid);
        let status: String = (0..80).map(|x| grid.symbol((x, 19))).collect();
        assert!(
            status.starts_with(" src/x.rs 9d552f3's change "),
            "{status}"
        );

        // once the user has moved, an answer leaves the place alone
        update(&mut state, Msg::Scroll { by: ScrollBy::Top });
        let msg = since(&state, HASH, true, "");
        update(&mut state, msg);
        assert_eq!((state.scroll, rows(&state)), (0, Some(vec![12, 31])));

        // a reload keeps it, and so do back and forward
        update(&mut state, Msg::Reload);
        let cmds = load_at(&mut state, "src/x.rs", &format!("{rust}// more\n"));
        assert!(asked(&cmds).is_some());
        update(&mut state, Msg::Back);
        load_at(&mut state, "-", &log);
        let cmds = update(&mut state, Msg::Forward);
        assert!(asked(&cmds).is_some() && !usual(&cmds));
        load_at(&mut state, "src/x.rs", &format!("{rust}// more\n"));

        // where git doesn't know the commit the gutter is the usual one
        let msg = since(&state, HASH, false, "");
        assert!(usual(&update(&mut state, msg)));
        git_diff(&mut state, "@@ -5 +5 @@\n", "");
        assert_eq!((rows(&state), commit(&state)), (Some(vec![5]), None));

        // opened any other way it has the usual one, the cached document too
        update(&mut state, Msg::Back);
        load_at(&mut state, "-", &log);
        update(&mut state, Msg::Follow);
        assert!(asked(&load_at(&mut state, "src/x.rs", &rust)).is_some());
        load_at(&mut state, "n.md", "[x](src/x.rs)\n");
        let (doc_gen, found) = (state.generation, Resolved::Found("src/x.rs".into()));
        let resolved = vec![found];
        update(&mut state, links_in(doc_gen, resolved));
        update(&mut state, Msg::FocusLink { dir: Dir::Next });
        update(&mut state, Msg::Follow);
        let cmds = load_at(&mut state, "src/x.rs", &rust);
        assert!(asked(&cmds).is_none() && usual(&cmds));
    }

    /// The hunk's line is past the end of a file cut short since: where it was is told once git
    /// has.
    #[test]
    fn a_commits_line_past_the_files_end_is_moved_too() {
        let log = format!("commit 0123abcd\n\n    fix\n\n{}", paged_diff());
        for (known, diff, lands) in [
            (true, "@@ -5,40 +4,0 @@\n", Some(LineRange::line(4))),
            (true, "", None),
        ] {
            let mut state = loaded("", 80, 20);
            load_at(&mut state, "-", &log);
            let doc_gen = state.generation;
            let found = Resolved::Found("src/x.rs".into());
            let resolved = vec![found, Resolved::Broken("gone".into())];
            update(&mut state, links_in(doc_gen, resolved));
            update(&mut state, Msg::FocusLink { dir: Dir::Next });
            update(&mut state, Msg::Follow);
            load_at(&mut state, "src/x.rs", "a();\nb();\nc();\nd();\n");
            assert_eq!((state.landed, state.status.take()), (None, None));
            let since = Msg::GitSince {
                doc_gen: state.generation,
                commit: "0123abcd".into(),
                known,
                diff: diff.into(),
            };
            update(&mut state, since);
            assert_eq!(state.landed, lands);
            assert_eq!(state.status.is_some(), lands.is_none());
        }
    }

    /// The lines of a file of code that `marks` mark.
    fn mark_lines(marks: &LineMarks) -> Vec<u32> {
        let text: String = (0..80).map(|_| "x\n").collect();
        let state = {
            let mut state = loaded("", 80, 20);
            load_at(&mut state, "m.rs", &text);
            state
        };
        let layout = &state.doc.as_ref().unwrap().layout;
        (0..layout.row_count())
            .filter(|&r| marks.row_mark(layout, r).is_some())
            .map(|r| layout.row(r).src.start)
            .collect()
    }

    /// FEAT-029: a growing diff's new paths are links after the ones it had, and one whose
    /// first hunk comes later learns its line, its answer kept.
    #[test]
    fn a_growing_diffs_paths_go_on() {
        let mut state = paged();
        let glyphs = state.theme.glyphs.clone();
        let doc = state.doc.as_mut().unwrap();
        let more = "diff --git a/src/y.rs b/src/y.rs\n--- a/src/y.rs\n+++ b/src/y.rs\n";
        assert_eq!(doc.append(more, None, &glyphs), Growth::After);
        assert_eq!(doc.doc.links.len(), 6);
        assert_eq!(doc.links[5], LinkState::Pending);
        assert!(doc.layout.hits.iter().any(|h| h.link == 5 && h.row == 16));
        let more = "@@ -1 +5 @@\n-a\n+b\n";
        assert_eq!(doc.append(more, None, &glyphs), Growth::After);
        assert_eq!(&*doc.doc.links[5].dest, "src/y.rs#L5");
        // its hunk (FEAT-030), with the line it starts on
        assert_eq!(doc.doc.links.len(), 7);
        assert_eq!(&*doc.doc.links[6].dest, "src/y.rs#L5");
        assert!(doc.layout.hits.iter().any(|h| h.link == 6 && h.row == 19));

        // a document that only grows keeps its targets in order: an answer for fewer is for
        // the links it had, and leaves the new one waiting
        let doc_gen = doc.generation;
        let cmd = nav::resolve_cmd(doc);
        let Some(Cmd::ResolveLinks { targets, .. }) = cmd else {
            panic!("{cmd:?}");
        };
        assert_eq!(targets[2].1, LocalTarget::Exact("src/y.rs".into()));
        update(
            &mut state,
            Msg::LinksResolved {
                doc_gen,
                from: None,
                resolved: vec![
                    Resolved::Found("src/x.rs".into()),
                    Resolved::Broken("no such file: gone.rs".into()),
                ],
            },
        );
        let doc = state.doc.as_ref().unwrap();
        assert_eq!(doc.links[5..], [LinkState::Pending, LinkState::Pending]);
        update(
            &mut state,
            Msg::LinksResolved {
                doc_gen,
                from: None,
                resolved: vec![
                    Resolved::Found("src/x.rs".into()),
                    Resolved::Broken("no such file: gone.rs".into()),
                    Resolved::Found("src/y.rs".into()),
                ],
            },
        );
        let doc = state.doc.as_ref().unwrap();
        let y = LinkState::Doc {
            path: "src/y.rs".into(),
            frag: Some("L5".into()),
        };
        assert_eq!(doc.links[5..], [y.clone(), y]);
    }

    /// PGR-015: a growing diff asks only for the files its new lines name first. Its links to one it
    /// asked for before take that answer, whether it came before them or comes after.
    #[test]
    fn a_growing_diff_asks_for_each_file_once() {
        let mut state = paged();
        let file = |path: &str| {
            format!(
                "diff --git a/{path} b/{path}\n--- a/{path}\n+++ b/{path}\n@@ -1 +5 @@\n-a\n+b\n"
            )
        };
        let mut text = paged_diff();
        let mut grow = |state: &mut State, more: &str| {
            let from = text.len();
            text.push_str(more);
            let msg = Msg::Appended {
                path: "-".into(),
                from: from as u64,
                more: Tail {
                    text: text.as_str().into(),
                    from,
                },
            };
            let mut asked = resolves(update(state, msg)).into_iter().map(|c| match c {
                Cmd::ResolveLinks { from, targets, .. } => {
                    let names = targets.iter().map(|(_, t)| t.name().to_owned());
                    (from, names.collect::<Vec<_>>())
                }
                c => panic!("{c:?}"),
            });
            (asked.next(), asked.next().is_none())
        };
        let answer = |state: &mut State, from: u32, path: &str| {
            let doc_gen = state.doc.as_ref().unwrap().generation;
            let resolved = vec![Resolved::Found(path.into())];
            let from = Some(from);
            update(
                state,
                Msg::LinksResolved {
                    doc_gen,
                    from,
                    resolved,
                },
            );
        };
        let leads = |state: &State| -> Vec<String> {
            let links = &state.doc.as_ref().unwrap().links[5..];
            let to = |l: &LinkState| match l {
                LinkState::Doc { path, .. } => path.to_string_lossy().into_owned(),
                LinkState::Broken(_) => "broken".into(),
                LinkState::Pending => "waits".into(),
                l => panic!("{l:?}"),
            };
            links.iter().map(to).collect()
        };
        // `src/x.rs` and `gone.rs` were asked for as it was loaded
        let more = [file("src/x.rs"), file("y.rs"), file("gone.rs")].concat();
        let asked = Some((Some(2), vec!["y.rs".to_owned()]));
        assert_eq!(grow(&mut state, &more), (asked, true));
        let x = ["src/x.rs", "src/x.rs"];
        let gone = ["broken", "broken"];
        assert_eq!(leads(&state), [x, ["waits", "waits"], gone].concat());
        let asked = Some((Some(3), vec!["z.rs".to_owned()]));
        let more = [file("y.rs"), file("z.rs")].concat();
        assert_eq!(grow(&mut state, &more), (asked, true));
        assert_eq!(grow(&mut state, &file("z.rs")), (None, true));
        // the answers come in any order
        answer(&mut state, 3, "z.rs");
        answer(&mut state, 2, "y.rs");
        let (y, z) = (["y.rs", "y.rs"], ["z.rs", "z.rs"]);
        assert_eq!(leads(&state), [x, y, gone, y, z, z].concat());
    }

    /// PGR-015: an image a diff names is known, for `Enter` to show, without a new layout: no row of
    /// it shows an image.
    #[test]
    fn an_image_a_diff_names_shapes_no_row() {
        let mut state = loaded("", 80, 20);
        let graphics = Msg::Graphics {
            proto: Proto::Halfblocks,
            cell: Size { w: 10, h: 20 },
            wire: Wire::Stream,
            carry: Carry::No,
        };
        update(&mut state, graphics);
        let diff = "diff --git a/cat.png b/cat.png\nindex 1..2 100644\nBinary files differ\n";
        load_at(&mut state, "-", diff);
        let doc_gen = state.generation;
        let cmds = update(
            &mut state,
            links_in(doc_gen, vec![Resolved::Found("cat.png".into())]),
        );
        let paths = vec!["cat.png".into()];
        assert_eq!(cmds, [Cmd::ProbeImages { doc_gen, paths }]);
        let probe = Probe::Image {
            w: 400,
            h: 300,
            mtime: None,
        };
        let probes = vec![probe];
        update(&mut state, Msg::ImagesProbed { doc_gen, probes });
        let doc = state.doc.as_ref().unwrap();
        assert_eq!(doc.images[0].as_ref().map(|f| f.px), Some((400, 300)));
        assert!(!doc.measure.has_images());
        assert!(state.probe_cmd(doc_gen).is_none(), "read once");
    }

    /// FEAT-032: a word diff, kept in git's colors, has its paths and hunks as links too, read
    /// in its text without the escapes.
    #[test]
    fn a_word_diff_in_gits_colors_has_links() {
        let mut state = loaded("", 80, 20);
        let words = "\x1b[1mdiff --git a/src/x.rs b/src/x.rs\x1b[m\n\x1b[1m--- a/src/x.rs\x1b[m\n\
                     \x1b[1m+++ b/src/x.rs\x1b[m\n\x1b[36m@@ -10,2 +12,2 @@\x1b[m\n\
                     fn \x1b[31m[-a-]\x1b[m\x1b[32m{+b+}\x1b[m()\n";
        let cmds = load_at(&mut state, "-", words);
        let doc = state.doc.as_ref().unwrap();
        assert_eq!(doc.filetype, FileType::ANSI);
        let targets = cmds.iter().find_map(|c| match c {
            Cmd::ResolveLinks { targets, .. } => Some(targets.clone()),
            _ => None,
        });
        assert_eq!(
            targets,
            Some(vec![("-".into(), LocalTarget::Exact("src/x.rs".into()))])
        );
        let Some(BlockKind::Code(code)) = doc.doc.blocks.first().map(|b| &b.kind) else {
            panic!("no code block");
        };
        let lines: Vec<&str> = crate::doc::code_lines(&code.text).collect();
        let linked: Vec<&str> = (doc.doc.code_links.iter())
            .map(|l| &lines[l.line as usize][l.start as usize..l.end as usize])
            .collect();
        assert_eq!(linked, ["src/x.rs", "+12,2"]);
    }

    /// FEAT-030: a diff's hunk is a link to its file at the line it starts on, the nearest
    /// stop from inside it; `Back` returns to it.
    #[test]
    fn a_diffs_hunks_open_their_files_at_their_lines() {
        let mut state = paged();
        // from inside the second hunk, its first line at the top, `S-Tab` goes back to its header
        state.scroll = 8;
        update(&mut state, Msg::FocusLink { dir: Dir::Prev });
        assert_eq!(state.focus, Some(2));
        let cmds = update(&mut state, Msg::Follow);
        assert_eq!(only_load(&cmds), Some("src/x.rs"));
        let rust: String = (1..=40).map(|n| format!("let x{n} = {n};\n")).collect();
        load_at(&mut state, "src/x.rs", &rust);
        assert_eq!(state.landed, Some(LineRange::line(31)));
        assert_eq!(check_of(&update(&mut state, Msg::Back)), Some("-"));
        load_at(&mut state, "-", &paged_diff());
        assert_eq!(state.focus, Some(2));
    }

    /// `a.md`, its first link focused, one row down, with `b.md` followed from it.
    fn followed() -> State {
        let mut state = walker();
        let by = ScrollBy::Rows(1);
        update(&mut state, Msg::Scroll { by });
        update(&mut state, Msg::FocusLink { dir: Dir::Next });
        update(&mut state, Msg::Follow);
        load_at(&mut state, "b.md", &b_doc());
        state
    }

    /// RLD-007: back and forward show a cached document at the key, history and all, and read its
    /// file behind it: the same text says and changes nothing, nor asks for a frame.
    #[test]
    fn a_cached_document_comes_back_before_its_file_is_read() {
        let mut state = followed();
        // the frame `a.md`'s broken link asked for (RLD-006)
        assert!(state.take_redraw());
        for (key, to, text, stacks) in [
            (Msg::Back, "a.md", linked(), (0, 1)),
            (Msg::Forward, "b.md", b_doc(), (1, 0)),
            (Msg::BackFile, "a.md", linked(), (0, 1)),
        ] {
            let cmds = update(&mut state, key);
            assert_eq!(check_of(&cmds), Some(to));
            assert_eq!(path(&state), to);
            assert_eq!((state.back.len(), state.forward.len()), stacks);
            assert!(cmds.iter().any(|c| matches!(c, Cmd::Watch { .. })));
            // another step waits for the check, in the event loop
            assert!(state.loading());

            let (scroll, focus) = (state.scroll, state.focus);
            let msg = loader_answer(&cmds, &text);
            assert!(!is_prepared(&msg) && !state.may_show(&msg));
            assert!(update(&mut state, msg).is_empty(), "{to}");
            assert!(!state.loading() && !state.take_redraw());
            assert_eq!((state.scroll, state.focus), (scroll, focus));
            assert_eq!(state.status, None);
        }
        assert_eq!(state.scroll, 1);
        assert_eq!(focused_dest(&state).as_deref(), Some("b.md#part-two"));

        // written meanwhile with the same text: watched from its new time
        let cmds = update(&mut state, Msg::Forward);
        let mut msg = loader_answer(&cmds, &b_doc());
        if let Msg::DocLoaded { mtime, .. } = &mut msg {
            *mtime = Some(7);
        }
        let cmds = update(&mut state, msg);
        assert!(matches!(&cmds[..], [Cmd::Watch { mtime: Some(7), .. }]));
    }

    /// RLD-007: a cached document whose file changed arrives as a reload does, at the place it has
    /// by then; one whose file is gone stays, with the error.
    #[test]
    fn a_cached_document_whose_file_changed_is_read_again() {
        let mut state = followed();
        let cmds = update(&mut state, Msg::Back);
        let by = ScrollBy::Rows(30);
        update(&mut state, Msg::Scroll { by });
        let line = top_line(&state);
        let edited = linked().replacen("paragraph 1 ", "paragraph one ", 1);
        let msg = loader_answer(&cmds, &edited);
        assert!(!state.may_show(&msg), "it asks for its frame itself");
        let cmds = update(&mut state, msg);
        assert!(cmds.iter().any(|c| matches!(c, Cmd::ResolveLinks { .. })));
        assert!(state.take_redraw());
        assert_eq!(state.status.as_deref(), Some("reloaded"));
        assert_eq!(*state.doc.as_ref().unwrap().text, *edited);
        assert_eq!(top_line(&state), line);
        assert_eq!((state.back.len(), state.forward.len()), (0, 1));

        update(&mut state, Msg::Forward);
        let gone = Msg::DocFailed {
            path: "b.md".into(),
            error: "gone".into(),
        };
        assert!(state.may_show(&gone));
        update(&mut state, gone);
        assert_eq!(path(&state), "b.md");
        assert_eq!(state.status.as_deref(), Some("b.md: gone"));
        assert!(!state.loading());
        assert_eq!((state.back.len(), state.forward.len()), (1, 0));
    }

    /// MEM-038: only the last two documents left stay laid out, and searchable while a search is
    /// on; an older one comes back laid out for the screen as it is by then, matched, where it was.
    #[test]
    fn the_cache_keeps_two_layouts() {
        let mut state = loaded("", 80, 20);
        let text = |n: usize| format!("# Note {n}\n\n{}\n{}", sample(), code_doc());
        load_at(&mut state, "0.md", &text(0));
        search(&mut state, "paragraph");
        update(&mut state, Msg::SearchSubmit);
        let matches = state.search.as_ref().unwrap().matches.len();
        assert!(matches > 0);
        for n in 1..6 {
            // each a step in the history, as a followed link's is
            state.scroll = 20;
            state.jump_local(0);
            load_at(&mut state, &format!("{n}.md"), &text(n));
        }
        let kept = |state: &State| -> Vec<(String, bool, bool)> {
            (state.cache.iter().filter(|d| d.source != "t.md".into()))
                .map(|d| {
                    let whole = d.layout.row_count() > 0;
                    assert_eq!(whole, d.laid_out);
                    (d.source.name().into_owned(), whole, d.search_map.is_some())
                })
                .collect()
        };
        let want = [
            ("0.md", false),
            ("1.md", false),
            ("2.md", false),
            ("3.md", true),
            ("4.md", true),
        ];
        let want = want.map(|(p, whole)| (p.to_owned(), whole, whole));
        assert_eq!(kept(&state), want);

        // the probe of an image's header doesn't lay one out
        let hidden = state.cache.iter().find(|d| !d.laid_out).unwrap().generation;
        state.images_probed(hidden, &[]);
        assert!(!state.doc_by_gen(hidden).unwrap().laid_out);

        update(
            &mut state,
            Msg::Resize {
                size: Size { w: 60, h: 20 },
            },
        );
        for n in (0..5).rev() {
            let cmds = update(&mut state, Msg::Back);
            assert_eq!(path(&state), format!("{n}.md"));
            let doc = state.doc.as_ref().unwrap();
            let want = layout::layout_measured(
                &doc.doc,
                &doc.measure,
                &state.theme.glyphs,
                doc.layout.params,
            );
            assert_eq!(doc.layout.params.width, 60);
            assert_eq!(format!("{:?}", doc.layout), format!("{want:?}"), "{n}.md");
            assert!(state.scroll > 0);
            assert_eq!(state.search.as_ref().unwrap().matches.len(), matches);
            update(&mut state, loader_answer(&cmds, &text(n)));
            assert_eq!(state.status, None);
        }
        let whole = kept(&state).iter().filter(|(_, whole, _)| *whole).count();
        assert_eq!(whole, 2);
    }

    #[test]
    fn a_changed_document_is_parsed_again() {
        let mut state = walker();
        update(&mut state, Msg::FocusLink { dir: Dir::Next });
        update(&mut state, Msg::Follow);
        load_at(&mut state, "b.md", &b_doc());
        update(&mut state, Msg::Back);
        let cmds = load_at(&mut state, "a.md", &format!("{}\nmore\n", linked()));
        assert!(cmds.iter().any(|c| matches!(c, Cmd::ResolveLinks { .. })));
    }

    #[test]
    fn failed_navigation_leaves_history_alone() {
        let mut state = walker();
        update(&mut state, Msg::FocusLink { dir: Dir::Next });
        update(&mut state, Msg::Follow);
        update(
            &mut state,
            Msg::DocFailed {
                path: "b.md".into(),
                error: "gone".into(),
            },
        );
        assert_eq!(path(&state), "a.md");
        update(&mut state, Msg::Back);
        assert_eq!(state.status.as_deref(), Some("nothing to go back to"));
    }

    #[test]
    fn anchors_broken_links_and_external_ones() {
        let mut state = walker();
        for _ in 0..3 {
            update(&mut state, Msg::FocusLink { dir: Dir::Next });
        }
        assert_eq!(focused_dest(&state).as_deref(), Some("#later"));
        assert!(update(&mut state, Msg::Follow).is_empty());
        let row = state.scroll;
        assert!(row > 0, "jumped to ## Later");
        update(&mut state, Msg::Back);
        assert_eq!(state.scroll, 0);
        assert_eq!(focused_dest(&state).as_deref(), Some("#later"));

        update(&mut state, Msg::FocusLink { dir: Dir::Prev });
        update(&mut state, Msg::Follow);
        assert_eq!(
            state.status.as_deref(),
            Some("broken link: no such file: gone.md")
        );

        update(
            &mut state,
            Msg::Scroll {
                by: ScrollBy::Bottom,
            },
        );
        update(&mut state, Msg::FocusLink { dir: Dir::Prev });
        assert_eq!(
            update(&mut state, Msg::Follow),
            [Cmd::OpenWithSystem("https://example.com".into())]
        );

        update(&mut state, Msg::Scroll { by: ScrollBy::Top });
        update(
            &mut state,
            Msg::Scroll {
                by: ScrollBy::Rows(30),
            },
        );
        update(&mut state, Msg::Follow);
        assert!(
            state
                .status
                .as_deref()
                .unwrap()
                .starts_with("no link focused")
        );
    }

    fn search(state: &mut State, pattern: &str) {
        update(state, Msg::SearchOpen);
        update(
            state,
            Msg::SearchInput {
                pattern: pattern.into(),
                cursor: Cursor::END,
            },
        );
    }

    fn counter(state: &State) -> String {
        state
            .search
            .as_ref()
            .map(Search::counter)
            .unwrap_or_default()
    }

    #[test]
    fn incremental_search_and_cancel() {
        let mut state = loaded(&sample(), 80, 20);
        search(&mut state, "paragraph 4");
        // paragraph 4, then 40..=49
        assert_eq!(counter(&state), "1/11");
        search(&mut state, "paragraph 5");
        update(
            &mut state,
            Msg::SearchInput {
                pattern: "paragraph 50".into(),
                cursor: Cursor::END,
            },
        );
        assert_eq!(counter(&state), "1/1");
        assert!(state.scroll > 0, "scrolled to the match");
        update(&mut state, Msg::SearchCancel);
        assert_eq!(state.scroll, 0);
        assert_eq!(counter(&state), "1/11", "the previous search is back");

        search(&mut state, "paragraph (");
        assert!(state.prompt.as_ref().unwrap().error.is_some());
        assert_eq!(
            counter(&state),
            "",
            "no search while the prompt shows an error"
        );
    }

    #[test]
    fn matches_in_a_wide_diagram_scroll_it_sideways() {
        let names = [
            "Alpha", "Bravo", "Charlie", "Delta", "Echo", "Foxtrot", "Golf", "Omega",
        ];
        let mut md = String::from("# Wide\n\n```mermaid\nsequenceDiagram\n");
        for pair in names.windows(2) {
            md += &format!("    {} ->> {}: hello\n", pair[0], pair[1]);
        }
        md += "```\n";
        let mut state = loaded(&md, 40, 20);
        let info = state.doc.as_ref().unwrap().layout.code[0];
        assert!(info.max_x() > 0, "it scrolls: {info:?}");
        search(&mut state, "Omega");
        assert_eq!(counter(&state), "1/1");
        assert!(state.code_x > 0, "Omega is off to the right");
        let x = state.code_x;
        search(&mut state, "Alpha");
        assert_eq!(state.code_x, 0, "back from {x}");
    }

    /// Where the view draws `needle`, if it does: the column and row of its first cell, and that
    /// cell's background.
    fn drawn(state: &State, needle: &str) -> Option<(u16, u16, crate::style::Color)> {
        let (w, h) = (state.size.w, state.size.h);
        let mut grid = crate::grid::Grid::empty(crate::geom::Rect::new(0, 0, w, h));
        crate::ui::view(state, &mut grid);
        (0..h).find_map(|y| {
            let row: String = (0..w).map(|x| grid.symbol((x, y))).collect();
            let x = row[..row.find(needle)?].chars().count() as u16;
            Some((x, y, grid[(x, y)].bg()))
        })
    }

    /// A line's columns past what 16 bits hold scroll into view, and what is on them is found,
    /// drawn and picked there as anywhere (LAY-028). It stopped at 65,535.
    #[test]
    fn a_line_past_65535_columns_scrolls_to_its_end() {
        use crate::theme::StyleKey;
        for words in [14_000, 28_000] {
            let text = format!("let a = 1;\n{}Omega\n", "word ".repeat(words));
            let mut state = loaded("", 80, 10);
            load_at(&mut state, "wide.rs", &text);
            update(&mut state, Msg::ToggleCodeWrap);
            let max = state.doc.as_ref().unwrap().layout.code[0].max_x();
            assert!(max > words as LineCol * 5 - 80, "{max}");

            // scrolled there
            for _ in 0..5 {
                update(&mut state, Msg::ScrollCodeX { by: i16::MAX });
            }
            assert_eq!(state.code_x, max);
            let (col, row, _) = drawn(&state, "Omega").expect("the line's end");
            update(&mut state, Msg::ScrollCodeX { by: -8 });
            assert_eq!(state.code_x, max - 8);
            assert_eq!(drawn(&state, "Omega"), None);
            let bg = |key| state.theme.style(key).bg.unwrap();
            let (current, selected) = (bg(StyleKey::SearchCurrent), bg(StyleKey::Selection));

            // found there from the line's start
            state.code_x = 0;
            search(&mut state, "Omega");
            assert_eq!(counter(&state), "1/1");
            assert_eq!(drawn(&state, "Omega").unwrap().2, current);
            update(&mut state, Msg::SearchCancel);

            // and selected there
            state.code_x = max;
            let count = 1;
            update(&mut state, Msg::Press { col, row, count });
            update(&mut state, Msg::Drag { col: col + 3, row });
            update(&mut state, Msg::Release);
            assert_eq!(drawn(&state, "Omega"), Some((col, row, selected)));
            let cmds = update(&mut state, Msg::Yank);
            let copied = cmds.iter().find_map(|c| match c {
                Cmd::Osc52(text) => Some(text.as_str()),
                _ => None,
            });
            assert_eq!(copied, Some("Omeg"));
        }
    }

    /// A link that starts past 65,535 columns comes into its window when it's focused, and is
    /// under a click there (LAY-028).
    #[test]
    fn a_link_past_65535_columns_is_focused_and_clicked() {
        let path = format!("src/{}.rs", "x".repeat(70_000));
        let diff = format!(
            "diff --git a/{path} b/{path}\n--- a/{path}\n+++ b/{path}\n@@ -1 +1 @@\n-a\n+b\n"
        );
        let mut state = loaded("", 80, 10);
        let cmds = load_at(&mut state, "-", &diff);
        let doc_gen = cmds.iter().find_map(|c| match c {
            Cmd::ResolveLinks { doc_gen, .. } => Some(*doc_gen),
            _ => None,
        });
        let found = vec![Resolved::Found(path.clone().into())];
        update(&mut state, links_in(doc_gen.unwrap(), found));
        update(&mut state, Msg::ToggleCodeWrap);
        let hit = state.doc.as_ref().unwrap().layout.hits[0].clone();
        assert!(hit.cols.start > 70_000, "{hit:?}");
        assert_eq!(hit.cols.len(), path.len());

        update(&mut state, Msg::FocusLink { dir: Dir::Next });
        assert_eq!(state.visible_focus(), Some(hit.link));
        let (col, row, _) = drawn(&state, "src/xxx").expect("the path's start");
        assert_eq!(state.link_at(col, row), Some(hit.link));
    }

    /// A diagram more than 65,535 columns wide scrolls to its end, where its last label is found
    /// (LAY-028).
    #[test]
    fn a_diagram_past_65535_columns_scrolls_to_its_end() {
        let wide = "x".repeat(80_000);
        let md = format!(
            "```mermaid\nsequenceDiagram\nparticipant A as {wide}\nparticipant Beta\n\
             participant Omega\nBeta ->> Omega: hello\n```\n"
        );
        let mut state = loaded(&md, 80, 20);
        let info = state.doc.as_ref().unwrap().layout.code[0];
        assert!(info.width > 70_000, "{info:?}");
        search(&mut state, "hello");
        assert_eq!(counter(&state), "1/1");
        let current = state.theme.style(crate::theme::StyleKey::SearchCurrent).bg;
        assert_eq!(drawn(&state, "hello").map(|(.., bg)| bg), current);
        update(&mut state, Msg::SearchCancel);
        for _ in 0..5 {
            update(&mut state, Msg::ScrollCodeX { by: i16::MAX });
        }
        assert_eq!(state.code_x, info.max_x());
        assert!(drawn(&state, "Omega").is_some());
    }

    #[test]
    fn n_steps_through_matches_and_survives_resize() {
        let mut state = loaded(&sample(), 80, 20);
        search(&mut state, "heading 1\\b");
        update(&mut state, Msg::SearchSubmit);
        assert_eq!(counter(&state), "1/1");
        search(&mut state, "Heading 1");
        update(&mut state, Msg::SearchSubmit);
        // 1, 10..=19
        assert_eq!(counter(&state), "1/11");
        update(&mut state, Msg::SearchNext { dir: Dir::Next });
        update(&mut state, Msg::SearchNext { dir: Dir::Next });
        assert_eq!(counter(&state), "3/11");
        update(
            &mut state,
            Msg::Resize {
                size: Size { w: 41, h: 20 },
            },
        );
        assert_eq!(counter(&state), "3/11");
        update(&mut state, Msg::SearchNext { dir: Dir::Prev });
        update(&mut state, Msg::SearchNext { dir: Dir::Prev });
        update(&mut state, Msg::SearchNext { dir: Dir::Prev });
        assert_eq!(counter(&state), "11/11");
        assert!(state.status.as_deref().unwrap().contains("wrapped"));

        // an empty pattern repeats the last search
        update(&mut state, Msg::Scroll { by: ScrollBy::Top });
        update(&mut state, Msg::SearchOpen);
        update(&mut state, Msg::SearchSubmit);
        assert_eq!(counter(&state), "1/11");
    }

    #[test]
    fn hidden_matches_explain_themselves() {
        let mut state = walker();
        search(&mut state, "part-t");
        assert_eq!(counter(&state), "1/1");
        let (kind, text, range) = state.hidden_match().expect("a hidden match");
        assert_eq!(
            (kind, text, &text[range]),
            ("link", "b.md#part-two", "part-t")
        );
        search(&mut state, "see");
        assert_eq!(state.hidden_match(), None);
    }

    /// A match in typeset math's TeX says what it matched in (OBS-003).
    #[test]
    fn tex_behind_math_explains_itself() {
        let mut state = loaded("if $\\alpha \\le 1$ then\n", 80, 20);
        search(&mut state, "alpha");
        assert_eq!(counter(&state), "1/1");
        let (kind, text, range) = state.hidden_match().expect("a hidden match");
        assert_eq!(
            (kind, text, &text[range]),
            ("tex", "\\alpha \\le 1", "alpha")
        );
    }

    #[test]
    fn search_follows_navigation() {
        let mut state = walker();
        search(&mut state, "part two");
        update(&mut state, Msg::SearchSubmit);
        assert_eq!(counter(&state), "0");
        update(&mut state, Msg::FocusLink { dir: Dir::Next });
        update(&mut state, Msg::Follow);
        load_at(&mut state, "b.md", &b_doc());
        assert_eq!(state.search.as_ref().unwrap().projection.order.len(), 1);
    }

    #[test]
    fn outline_filters_and_jumps() {
        let mut state = loaded(&sample(), 80, 20);
        update(
            &mut state,
            Msg::Scroll {
                by: ScrollBy::Rows(30),
            },
        );
        update(&mut state, Msg::OpenOutline);
        let selected = |s: &State| {
            s.outline_entries()[s.outline.as_ref().unwrap().selected]
                .text
                .to_string()
        };
        let current = selected(&state);
        assert!(current.starts_with("Heading "), "{current}");
        // every word, anywhere: 4, 14, 24, 34, 40..=49, 54
        update(
            &mut state,
            Msg::OutlineFilter {
                text: "heading 4".into(),
                cursor: Cursor::END,
            },
        );
        assert_eq!(state.outline_entries().len(), 15);
        update(&mut state, Msg::OutlineMove { by: 3 });
        assert_eq!(selected(&state), "Heading 34");
        update(
            &mut state,
            Msg::OutlineFilter {
                text: "heading 34".into(),
                cursor: Cursor::END,
            },
        );
        assert_eq!(
            selected(&state),
            "Heading 34",
            "the selection survives filtering"
        );
        update(&mut state, Msg::OutlinePick);
        assert!(state.outline.is_none());
        let heading = state.doc.as_ref().unwrap().layout.headings[33].row;
        assert_eq!(state.scroll, heading.min(state.max_scroll()));
        update(&mut state, Msg::Back);
        assert_eq!(state.scroll, 30);
    }

    #[test]
    fn the_built_in_themes_are_parsed_when_the_theme_list_first_opens() {
        let mut state = loaded("# Themes\n", 80, 20);
        assert!(state.themes.is_empty());
        update(&mut state, Msg::OpenThemes);
        let names: Vec<&str> = state.themes.iter().map(|t| t.name.as_str()).collect();
        assert_eq!(names.len(), crate::theme::BUILTIN.len());
        assert_eq!(names[0], "gruvbox-dark");
        update(&mut state, Msg::OutlineClose);
        update(&mut state, Msg::OpenThemes);
        assert_eq!(state.themes.len(), crate::theme::BUILTIN.len());
    }

    #[test]
    fn theme_list_previews_and_keeps_only_the_pick() {
        let mut state = loaded("# Themes\n", 80, 20);
        let name = |s: &State| s.theme.name.clone();
        let (dark, light) = ("gruvbox-dark".to_owned(), "gruvbox-light".to_owned());
        assert_eq!(name(&state), dark);

        // the selection is on show, and `Esc` puts the old theme back
        update(&mut state, Msg::OpenThemes);
        assert_eq!(state.outline_entries()[0].dest.as_deref(), Some("current"));
        update(&mut state, Msg::ThemesTone { dir: Dir::Next });
        assert_eq!(name(&state), light);
        update(&mut state, Msg::OutlineClose);
        assert_eq!(name(&state), dark);

        // a filter matching nothing shows the old theme, and so does picking nothing
        update(&mut state, Msg::OpenThemes);
        update(
            &mut state,
            Msg::OutlineFilter {
                text: "mocha".into(),
                cursor: Cursor::END,
            },
        );
        assert_eq!(name(&state), "catppuccin-mocha");
        update(
            &mut state,
            Msg::OutlineFilter {
                text: "nope".into(),
                cursor: Cursor::END,
            },
        );
        assert_eq!(name(&state), dark);
        update(&mut state, Msg::OutlinePick);
        assert_eq!(name(&state), dark);

        // the help closes the list without picking
        update(&mut state, Msg::OpenThemes);
        update(&mut state, Msg::OutlineMove { by: 1 });
        update(&mut state, Msg::Help);
        assert_eq!(name(&state), dark);
        update(&mut state, Msg::HelpClose);

        update(&mut state, Msg::OpenThemes);
        update(&mut state, Msg::ThemesTone { dir: Dir::Next });
        update(&mut state, Msg::OutlinePick);
        assert_eq!(name(&state), light);
        assert_eq!(state.status.as_deref(), Some("theme: gruvbox-light"));
        update(&mut state, Msg::OpenThemes);
        let current = &state.outline_entries()[state.outline.as_ref().unwrap().selected];
        assert_eq!(
            current.text, "gruvbox-light",
            "the list opens on the current theme"
        );
        assert!(
            state.outline.as_ref().unwrap().light,
            "among the light themes"
        );
    }

    #[test]
    fn theme_list_trades_dark_for_light_at_the_counterpart() {
        let mut state = loaded("# Themes\n", 80, 20);
        let name = |s: &State| s.theme.name.clone();
        let tone = |state: &mut State, dir| {
            update(state, Msg::ThemesTone { dir });
            name(state)
        };
        update(&mut state, Msg::OpenThemes);
        let listed = |s: &State| {
            s.outline_entries()
                .iter()
                .map(|e| e.text.to_string())
                .collect::<Vec<_>>()
        };
        assert!(!listed(&state).contains(&"gruvbox-light".to_owned()));
        assert_eq!(tone(&mut state, Dir::Prev), "gruvbox-dark", "already dark");

        // the counterpart shares the most words of the name; the first of equals wins
        update(
            &mut state,
            Msg::OutlineFilter {
                text: "moon".into(),
                cursor: Cursor::END,
            },
        );
        assert_eq!(name(&state), "tokyonight-moon");
        update(
            &mut state,
            Msg::OutlineFilter {
                text: String::new(),
                cursor: Cursor::END,
            },
        );
        update(&mut state, Msg::OutlineMove { by: 2 });
        assert_eq!(name(&state), "rose-pine-moon");
        assert_eq!(tone(&mut state, Dir::Next), "rose-pine-dawn");
        assert_eq!(
            listed(&state),
            [
                "gruvbox-light",
                "catppuccin-latte",
                "tokyonight-day",
                "rose-pine-dawn"
            ]
        );
        assert_eq!(tone(&mut state, Dir::Prev), "rose-pine");
        update(&mut state, Msg::OutlineMove { by: 2 });
        assert_eq!(name(&state), "dracula");
        assert_eq!(
            tone(&mut state, Dir::Next),
            "gruvbox-light",
            "no counterpart: the first"
        );

        // the filter stays, and `Esc` still puts the old theme back
        update(
            &mut state,
            Msg::OutlineFilter {
                text: "cat".into(),
                cursor: Cursor::END,
            },
        );
        assert_eq!(name(&state), "catppuccin-latte");
        assert_eq!(tone(&mut state, Dir::Prev), "catppuccin-mocha");
        assert_eq!(listed(&state).len(), 3);
        update(&mut state, Msg::OutlineClose);
        assert_eq!(name(&state), "gruvbox-dark");
    }

    #[test]
    fn link_list_filters_and_focuses() {
        let mut state = walker();
        update(&mut state, Msg::OpenLinks);
        let shown: Vec<_> = state
            .outline_entries()
            .iter()
            .map(|e| (e.text.to_string(), e.dest.clone(), e.broken))
            .collect();
        assert_eq!(
            shown,
            [
                ("b".into(), Some("b.md#part-two".into()), false),
                ("gone".into(), None, true),
                ("x".into(), Some("#later".into()), false),
                ("https://example.com".into(), None, false),
            ]
        );
        // the destination counts for the filter
        update(
            &mut state,
            Msg::OutlineFilter {
                text: "later".into(),
                cursor: Cursor::END,
            },
        );
        assert_eq!(state.outline_entries().len(), 1);
        update(
            &mut state,
            Msg::OutlineFilter {
                text: String::new(),
                cursor: Cursor::END,
            },
        );
        update(&mut state, Msg::OutlineMove { by: 3 });
        update(&mut state, Msg::OutlinePick);
        assert!(state.outline.is_none());
        assert_eq!(focused_dest(&state).as_deref(), Some("https://example.com"));
        assert!(state.scroll > 0, "scrolled to the last link");
        // reopening starts at the focused link; picking one on screen doesn't scroll
        update(&mut state, Msg::OpenLinks);
        assert_eq!(state.outline.as_ref().unwrap().selected, 3);
        let scroll = state.scroll;
        update(&mut state, Msg::OutlinePick);
        assert_eq!(state.scroll, scroll);
        update(&mut state, Msg::Back);
        assert_eq!(state.scroll, 0);
    }

    #[test]
    fn link_list_joins_a_link_wrapped_inside_a_word() {
        // narrow enough that the first link breaks after its hyphen, the second at its space
        let mut state = loaded(
            "see [oxasm-verification](v.md) and [two words](w.md)",
            18,
            10,
        );
        let layout = &state.doc.as_ref().unwrap().layout;
        assert!(layout.hits.iter().any(|h| h.joined), "{:?}", layout.hits);
        assert!(
            layout
                .hits
                .iter()
                .any(|h| h.link == 1 && h.row > 0 && !h.joined)
        );
        update(&mut state, Msg::OpenLinks);
        let shown: Vec<_> = state
            .outline_entries()
            .iter()
            .map(|e| (e.text.to_string(), e.dest.clone()))
            .collect();
        assert_eq!(
            shown,
            [
                ("oxasm-verification".into(), Some("v.md".into())),
                ("two words".into(), Some("w.md".into())),
            ]
        );
    }

    // --- P5: the git gutter and reload --------------------------------------------------------

    fn git_diff(state: &mut State, total: &str, unstaged: &str) {
        let doc_gen = state.doc.as_ref().unwrap().generation;
        update(
            state,
            Msg::GitDiff {
                doc_gen,
                untracked: false,
                total: total.into(),
                unstaged: unstaged.into(),
            },
        );
    }

    #[test]
    fn loads_ask_git_and_stdin_does_not() {
        let mut state = loaded("", 80, 20);
        let cmds = load_at(&mut state, "notes/a.md", "# a\n");
        assert!(cmds.contains(&Cmd::RunGit {
            doc_gen: state.generation,
            path: "notes/a.md".into()
        }));
        let cmds = load_at(&mut state, "-", "# a\n");
        assert!(!cmds.iter().any(|c| matches!(c, Cmd::RunGit { .. })));
    }

    /// X-174: in a diff, n and N go from file to file and commit to commit until a search is
    /// made; anywhere else they ask for one.
    #[test]
    fn n_jumps_between_a_diffs_files() {
        let file = |name: &str| {
            let body: String = (1..=30).map(|i| format!(" line {i}\n")).collect();
            format!(
                "diff --git a/{name} b/{name}\n--- a/{name}\n+++ b/{name}\n@@ -1,30 +1,30 @@\n{body}"
            )
        };
        let text = format!("commit 0123abcd\n\n{}{}", file("a.c"), file("b.c"));
        let mut state = loaded("x", 80, 10);
        update(
            &mut state,
            Msg::DocLoaded {
                path: "x.diff".into(),
                mtime: None,
                text: text.as_str().into(),
                vault: Vault::None,
                embeds: Default::default(),
                doc: Computed(None),
            },
        );
        let row = |line| {
            state
                .doc
                .as_ref()
                .unwrap()
                .layout
                .row_for_line(line)
                .unwrap()
        };
        let (commit, a, b) = (row(1), row(3), row(37));
        // the view starts at the commit
        assert_eq!(state.scroll, commit);
        update(&mut state, Msg::SearchNext { dir: Dir::Next });
        assert_eq!(state.scroll, a);
        update(&mut state, Msg::SearchNext { dir: Dir::Next });
        assert_eq!(state.scroll, b.min(state.max_scroll()));
        update(&mut state, Msg::SearchNext { dir: Dir::Next });
        assert_eq!(state.status.as_deref(), Some("no more files below"));
        update(&mut state, Msg::SearchNext { dir: Dir::Prev });
        assert_eq!(state.scroll, a);
        update(&mut state, Msg::SearchNext { dir: Dir::Prev });
        assert_eq!(state.scroll, commit);

        let mut note = loaded(&sample(), 80, 20);
        update(&mut note, Msg::SearchNext { dir: Dir::Next });
        assert_eq!(
            note.status.as_deref(),
            Some("no previous search: / starts one")
        );
    }

    /// PGR-004: a file past the last screen's top is on it: `n` goes to that screen once, then
    /// says there are no more, rather than standing still.
    #[test]
    fn n_near_a_diffs_end_says_no_more() {
        let body: String = (1..=30).map(|i| format!(" line {i}\n")).collect();
        let text = format!(
            "diff --git a/a b/a\n--- a/a\n+++ b/a\n@@ -1,30 +1,30 @@\n{body}\
             diff --git a/b b/b\n--- a/b\n+++ b/b\n@@ -1 +1 @@\n x\n"
        );
        let mut state = loaded("x", 80, 10);
        update(
            &mut state,
            Msg::DocLoaded {
                path: "x.diff".into(),
                mtime: None,
                text: text.as_str().into(),
                vault: Vault::None,
                embeds: Default::default(),
                doc: Computed(None),
            },
        );
        let max = state.max_scroll();
        assert!(state.doc.as_ref().unwrap().layout.row_for_line(35).unwrap() > max);
        update(&mut state, Msg::SearchNext { dir: Dir::Next });
        assert_eq!((state.scroll, state.status.as_deref()), (max, None));
        update(&mut state, Msg::SearchNext { dir: Dir::Next });
        assert_eq!(state.scroll, max);
        assert_eq!(state.status.as_deref(), Some("no more files below"));
    }

    /// PGR-017: from every row, `n`, `N` and `o` in a diff seek what a walk over all its files
    /// finds, its lines wrapped or not.
    #[test]
    fn a_diffs_files_are_sought_as_a_walk_finds_them() {
        let body: String = (1..=9)
            .map(|i| format!(" {}\n", "word ".repeat(i * 4)))
            .collect();
        let file = |i: u32| {
            format!("diff --git a/{i} b/{i}\n--- a/{i}\n+++ b/{i}\n@@ -1,9 +1,9 @@\n{body}")
        };
        let text: String = (0..5)
            .map(|i| {
                format!(
                    "commit {i}123abcd\n\n    Subject {i}\n\n{}{}",
                    file(i),
                    file(i + 9)
                )
            })
            .collect();
        let mut state = loaded("x", 40, 10);
        load_at(&mut state, "x.diff", &text);
        for wrap in [true, false] {
            assert_eq!(state.code_wrap, wrap);
            update(&mut state, Msg::OpenOutline);
            let entries = state.outline_entries();
            let rows: Vec<u32> = entries.iter().map(|e| state.entry_row(e)).collect();
            assert_eq!(rows.len(), 15);
            update(&mut state, Msg::OutlineClose);
            let max = state.max_scroll();
            for scroll in 0..=max {
                let next = rows.iter().map(|&r| r.min(max)).find(|&r| r > scroll);
                let prev = rows.iter().copied().rfind(|&r| r < scroll);
                for (dir, to) in [(Dir::Next, next), (Dir::Prev, prev)] {
                    state.scroll = scroll;
                    update(&mut state, Msg::SearchNext { dir });
                    assert_eq!(state.scroll, to.unwrap_or(scroll), "{dir:?} from {scroll}");
                    assert_eq!(state.status.is_some(), to.is_none());
                }
                state.scroll = scroll;
                update(&mut state, Msg::OpenOutline);
                let at = rows.iter().rposition(|&r| r <= scroll).unwrap_or(0);
                assert_eq!(
                    state.outline.as_ref().unwrap().selected,
                    at,
                    "from {scroll}"
                );
                update(&mut state, Msg::OutlineClose);
            }
            update(&mut state, Msg::ToggleCodeWrap);
        }
    }

    /// TRM-008: from every row, with any link focused or none, `Tab`, `S-Tab` and `l` seek what a
    /// walk over all links finds: beside each other in a table's cells they wrap in turns, and its
    /// header is pinned over some.
    #[test]
    fn links_are_sought_as_a_walk_finds_them() {
        let mut md =
            String::from("[top](#t)\n\n| [name of it](#a) | [value of it](#b) |\n|---|---|\n");
        for i in 0..8 {
            md.push_str(&format!(
                "| [one {i} of these](#c{i}) | [another {i} of them](#d{i}) |\n"
            ));
        }
        md.push_str(&"\ntext\n".repeat(9));
        md.push_str("\n[a link that wraps](#e) and [end](#f)\n");
        let mut state = loaded(&md, 24, 8);
        let hits = state.doc.as_ref().unwrap().layout.hits.clone();
        let mut stops: Vec<(u32, LinkId)> = Vec::new();
        for h in &hits {
            if stops.iter().all(|&(_, link)| link != h.link) {
                stops.push((h.row, h.link));
            }
        }
        let turns = |w: &[layout::Hit]| w[0].link == w[2].link && w[0].link != w[1].link;
        assert!(
            hits.windows(3).any(turns),
            "no links wrap in turns: {hits:?}"
        );
        let links = || std::iter::once(None).chain(stops.iter().map(|&(_, link)| Some(link)));
        let mut pinned = 0;
        for scroll in 0..=state.max_scroll() {
            for focus in links() {
                state.scroll = scroll;
                state.focus = focus;
                pinned += u32::from(state.pinned().is_some());
                let seen = |link| hits.iter().any(|h| h.link == link && state.visible(h.row));
                let current = focus.filter(|&link| seen(link));
                assert_eq!(state.visible_focus(), current, "{focus:?} from {scroll}");
                let at = current.and_then(|f| stops.iter().position(|&(_, link)| link == f));
                let bottom = scroll + state.viewport_height();
                let next = match at {
                    Some(i) => stops.get(i + 1),
                    None => stops.iter().find(|s| state.visible(s.0) || s.0 >= bottom),
                };
                let prev = match at {
                    Some(i) => stops[..i].last(),
                    None => stops.iter().rfind(|s| state.visible(s.0) || s.0 < scroll),
                };
                let next = next.unwrap_or(&stops[0]).1;
                let prev = prev.unwrap_or(&stops[stops.len() - 1]).1;
                let listed = at.or_else(|| stops.iter().position(|s| s.0 >= scroll));
                for (dir, to) in [(Dir::Next, next), (Dir::Prev, prev)] {
                    (state.scroll, state.focus) = (scroll, focus);
                    update(&mut state, Msg::FocusLink { dir });
                    assert_eq!(state.focus, Some(to), "{dir:?} of {focus:?} from {scroll}");
                    assert_eq!(state.visible_focus(), Some(to));
                }
                (state.scroll, state.focus) = (scroll, focus);
                update(&mut state, Msg::OpenLinks);
                let selected = state.outline.as_ref().unwrap().selected;
                assert_eq!(selected, listed.unwrap_or(stops.len() - 1), "from {scroll}");
                update(&mut state, Msg::OutlineClose);
            }
        }
        assert!(pinned > 0, "no header was pinned");
    }

    /// PGR-001, PGR-004: git output in its own colors, a word diff or a plain `git log`, goes
    /// from commit to commit and file to file as a diff ada colors does.
    #[test]
    fn n_jumps_in_git_output_in_its_own_colors() {
        let body: String = (1..=30).map(|i| format!("line {i}\n")).collect();
        let text = format!(
            "\x1b[33mcommit 0123abcd\x1b[m\n\n\x1b[1mdiff --git a/a b/a\x1b[m\n\
             \x1b[36m@@ -1,30 +1,30 @@\x1b[m\nx \x1b[31mold\x1b[m\x1b[32mnew\x1b[m\n{body}\
             \x1b[33mcommit 4567abcd\x1b[m\n{body}"
        );
        let mut state = loaded("x", 80, 10);
        update(
            &mut state,
            Msg::DocLoaded {
                path: "-".into(),
                mtime: None,
                text: text.as_str().into(),
                vault: Vault::None,
                embeds: Default::default(),
                doc: Computed(None),
            },
        );
        let doc = state.doc.as_ref().unwrap();
        assert_eq!(doc.filetype, FileType::ANSI);
        assert!(doc.is_diff());
        let (a, next) = (
            doc.layout.row_for_line(3).unwrap(),
            doc.layout.row_for_line(36).unwrap(),
        );
        update(&mut state, Msg::SearchNext { dir: Dir::Next });
        assert_eq!(state.scroll, a);
        update(&mut state, Msg::SearchNext { dir: Dir::Next });
        assert_eq!(state.scroll, next);
    }

    /// X-174: `o` in a diff lists its commits and files, each file with how it changed, and
    /// jumps to the one picked.
    #[test]
    fn outline_lists_a_diffs_files() {
        let body: String = (1..=30).map(|i| format!(" line {i}\n")).collect();
        let text = format!(
            "commit 0123abcd\nAuthor: A <a@b>\n\n    Subject\n\n\
             diff --git a/a.c b/a.c\n--- a/a.c\n+++ b/a.c\n@@ -1,30 +1,31 @@\n+new\n{body}\
             diff --git a/b.c b/b.c\nnew file mode 100644\n--- /dev/null\n+++ b/b.c\n@@ -0,0 +1 @@\n+x\n"
        );
        let mut state = loaded("x", 80, 10);
        update(
            &mut state,
            Msg::DocLoaded {
                path: "x.diff".into(),
                mtime: None,
                text: text.as_str().into(),
                vault: Vault::None,
                embeds: Default::default(),
                doc: Computed(None),
            },
        );
        update(&mut state, Msg::OpenOutline);
        let listed: Vec<_> = state
            .outline_entries()
            .iter()
            .map(|e| (e.level, e.text.to_string(), e.dest.clone()))
            .collect();
        assert_eq!(
            listed,
            [
                (1, "0123abc Subject".into(), None),
                (2, "a.c".into(), Some("+1".into())),
                (2, "b.c".into(), Some("added · +1".into())),
            ]
        );
        let b = state.entry_row(&state.outline_entries()[2]);
        update(&mut state, Msg::OutlineMove { by: 2 });
        update(&mut state, Msg::OutlinePick);
        assert_eq!(state.scroll, b.min(state.max_scroll()));
        assert!(state.outline.is_none());
    }

    /// X-188: `man` fills its page to one column short of the terminal's width, so the viewer
    /// lays it out without margins: no full line of it wraps, and it starts at the screen's edge.
    #[test]
    fn a_man_page_takes_the_whole_width() {
        let width = 40;
        let full = format!("     {}", "word ".repeat(7).trim_end());
        assert_eq!(full.len(), usize::from(width) - 1);
        let text = format!(
            "LS(1)        User Commands        LS(1)\n\nNAME\n{full}\n{full}\n\n\
             GNU coreutils 9.12   Oct 2026   LS(1)\n"
        );
        assert!(text.lines().all(|l| l.len() < usize::from(width)));
        let mut state = loaded("x", width, 10);
        update(
            &mut state,
            Msg::DocLoaded {
                path: "-".into(),
                mtime: None,
                text: text.as_str().into(),
                vault: Vault::None,
                embeds: Default::default(),
                doc: Computed(None),
            },
        );
        let doc = state.doc.as_ref().unwrap();
        assert!(doc.is_man_page());
        assert_eq!(doc.layout.margin, 0);
        assert_eq!(
            doc.layout.row_count(),
            text.lines().count() as u32,
            "{text}"
        );
        // and narrower than the page, a line wraps as before
        update(
            &mut state,
            Msg::Resize {
                size: Size { w: 30, h: 10 },
            },
        );
        let doc = state.doc.as_ref().unwrap();
        assert!(doc.layout.row_count() > text.lines().count() as u32);
    }

    /// X-188: `o` in a man page, piped from `man` with its bold struck over, lists its sections
    /// and subsections (not its title or footer), and jumps to the one picked.
    #[test]
    fn outline_lists_a_man_pages_sections() {
        let bold = |s: &str| s.chars().map(|c| format!("{c}\x08{c}")).collect::<String>();
        let body: String = (1..=30).map(|i| format!("     line {i}\n")).collect();
        let text = format!(
            "LS(1)          User Commands          LS(1)\n\n{}\n     ls - list\n\n{}\n{body}\n   \
             {}\n{body}\nGNU coreutils 9.12   October 2026   LS(1)\n",
            bold("NAME"),
            bold("DESCRIPTION"),
            bold("Exit status:"),
        );
        let mut state = loaded("x", 80, 10);
        update(
            &mut state,
            Msg::DocLoaded {
                path: "-".into(),
                mtime: None,
                text: text.as_str().into(),
                vault: Vault::None,
                embeds: Default::default(),
                doc: Computed(None),
            },
        );
        let doc = state.doc.as_ref().unwrap();
        assert_eq!(doc.filetype, FileType::MANPAGE);
        assert!(doc.is_man_page() && !doc.is_diff());
        update(&mut state, Msg::OpenOutline);
        let listed: Vec<_> = state
            .outline_entries()
            .iter()
            .map(|e| (e.level, e.text.to_string()))
            .collect();
        assert_eq!(
            listed,
            [
                (1, "NAME".into()),
                (1, "DESCRIPTION".into()),
                (2, "Exit status:".into()),
            ]
        );
        let sub = state.entry_row(&state.outline_entries()[2]);
        update(&mut state, Msg::OutlineMove { by: 2 });
        update(&mut state, Msg::OutlinePick);
        assert_eq!(state.scroll, sub.min(state.max_scroll()));
    }

    /// FEAT-034: `o` in a source file lists its definitions, nested, each with what it
    /// defines, filters by that too, and jumps to the one picked; a diff of the same code
    /// lists its files instead (`outline_lists_a_diffs_files`).
    #[test]
    fn outline_lists_a_source_files_definitions() {
        let body: String = (1..=30)
            .map(|i| format!("        let v{i} = {i};\n"))
            .collect();
        let text = format!(
            "struct Point {{\n    x: i32,\n}}\n\nimpl Point {{\n    fn new() -> Self {{\n{body}        \
             Point {{ x: 0 }}\n    }}\n}}\n\nfn main() {{}}\n"
        );
        let mut state = loaded("x", 80, 10);
        update(
            &mut state,
            Msg::DocLoaded {
                path: "x.rs".into(),
                mtime: None,
                text: text.as_str().into(),
                vault: Vault::None,
                embeds: Default::default(),
                doc: Computed(None),
            },
        );
        let doc = state.doc.as_ref().unwrap();
        assert!(doc.is_source() && !doc.is_diff() && !doc.is_man_page());
        update(&mut state, Msg::OpenOutline);
        let listed = |state: &State| -> Vec<(u8, String, Option<String>)> {
            state
                .outline_entries()
                .iter()
                .map(|e| {
                    (
                        e.level,
                        e.text.to_string(),
                        e.dest.as_deref().map(str::to_owned),
                    )
                })
                .collect()
        };
        assert_eq!(
            listed(&state),
            [
                (1, "Point".into(), Some("struct".into())),
                (2, "x".into(), Some("field".into())),
                (1, "Point".into(), Some("impl".into())),
                (2, "new".into(), Some("fn".into())),
                (1, "main".into(), Some("fn".into())),
            ]
        );
        let main = state.entry_row(&state.outline_entries()[4]);
        update(&mut state, Msg::OutlineMove { by: 4 });
        update(&mut state, Msg::OutlinePick);
        assert_eq!(state.scroll, main.min(state.max_scroll()));
        update(&mut state, Msg::OpenOutline);
        update(
            &mut state,
            Msg::OutlineFilter {
                text: "fn".into(),
                cursor: Cursor::END,
            },
        );
        assert_eq!(
            listed(&state),
            [
                (2, "new".into(), Some("fn".into())),
                (1, "main".into(), Some("fn".into())),
            ]
        );
    }

    /// A Rust file of `defs` functions, each with a doc comment of `docs(i)` lines and a body
    /// that makes it 20 lines long, and each function's line.
    fn documented(defs: u32, docs: impl Fn(u32) -> u32) -> (String, Vec<u32>) {
        let (mut text, mut lines) = (String::new(), Vec::new());
        for i in 0..defs {
            let n = docs(i);
            text.push_str(&format!("/// doc of f{i}\n").repeat(n as usize));
            lines.push(i * 20 + n + 1);
            text.push_str(&format!("fn f{i}() {{\n"));
            text.push_str(&"    ();\n".repeat(20 - n as usize - 3));
            text.push_str("}\n\n");
        }
        (text, lines)
    }

    fn pick_definition(state: &mut State, name: &str) {
        update(state, Msg::OpenOutline);
        let at = state.outline_entries().iter().position(|e| e.text == name);
        let by = at.unwrap() as i32 - state.outline.as_ref().unwrap().selected as i32;
        update(state, Msg::OutlineMove { by });
        update(state, Msg::OutlinePick);
    }

    /// The definition `o` opens on.
    fn opens_on(state: &mut State) -> String {
        update(state, Msg::OpenOutline);
        let at = state.outline.as_ref().unwrap().selected;
        let name = state.outline_entries()[at].text.to_string();
        update(state, Msg::OutlineClose);
        name
    }

    /// FEAT-036: a definition picked has 7 rows above it, or its whole doc comment, at most
    /// half the screen; it's the one marked, and `o` opens on it again.
    #[test]
    fn a_picked_definition_has_context_above() {
        // the viewport's 24 rows; f1 without a comment, f2's 3 lines, f3's 10, f4's 15
        let (text, lines) = documented(8, |i| [2, 0, 3, 10, 15, 0, 1, 0][i as usize]);
        let mut state = loaded("", 80, 25);
        load_at(&mut state, "x.rs", &format!("{text}fn last() {{}}\n"));
        for (i, above) in [(1, 7), (2, 7), (3, 10), (4, 11), (5, 7), (6, 7)] {
            let name = format!("f{i}");
            let line = lines[i];
            let layout = &state.doc.as_ref().unwrap().layout;
            let row = layout.row_for_line(line).unwrap();
            pick_definition(&mut state, &name);
            assert_eq!(row - state.scroll, above, "{name}");
            assert_eq!(state.landed, Some(LineRange::line(line)), "{name}");
            assert_eq!(opens_on(&mut state), name);
            // the view moved and back by other means: from where it is
            update(
                &mut state,
                Msg::Scroll {
                    by: ScrollBy::Rows(1),
                },
            );
            assert_eq!(opens_on(&mut state), name, "a row on");
        }

        // at the ends of the file, where the view stops short
        pick_definition(&mut state, "last");
        assert_eq!(state.scroll, state.max_scroll());
        assert_eq!(opens_on(&mut state), "last");
        pick_definition(&mut state, "f0");
        assert_eq!(state.scroll, 0);
        assert_eq!(opens_on(&mut state), "f0");

        // a short screen: no lower than its middle
        update(
            &mut state,
            Msg::Resize {
                size: Size { w: 80, h: 8 },
            },
        );
        for i in [2, 3, 4] {
            let layout = &state.doc.as_ref().unwrap().layout;
            let row = layout.row_for_line(lines[i]).unwrap();
            pick_definition(&mut state, &format!("f{i}"));
            assert_eq!(row - state.scroll, 3, "f{i}");
            assert_eq!(opens_on(&mut state), format!("f{i}"));
        }
    }

    /// Definitions close together lead to the file's top alike: `o` opens on the one picked, and
    /// before a pick on the first.
    #[test]
    fn the_definition_picked_near_the_top_is_the_one_o_opens_on() {
        let mut state = loaded("", 80, 20);
        let text = format!("struct A {{\n    x: i32,\n    y: i32,\n}}\n{}", rust_file());
        load_at(&mut state, "x.rs", &text);
        assert_eq!(opens_on(&mut state), "A");
        pick_definition(&mut state, "y");
        assert_eq!(state.scroll, 0);
        assert_eq!(opens_on(&mut state), "y");
        // another document's picks aren't this one's
        load_at(&mut state, "y.rs", &text);
        assert_eq!(opens_on(&mut state), "A");
    }

    /// A link to a line within the file it's in has the context too; one in a note, or to a
    /// line of text that isn't a source file's, leads to the top row.
    #[test]
    fn only_a_source_files_lines_have_context() {
        let mut state = loaded("", 80, 20);
        for (path, above) in [("b.rs", 7), ("b.txt", 0), ("b.md", 0)] {
            load_at(&mut state, "a.md", &format!("[x]({path}#L60)\n"));
            let doc_gen = state.generation;
            let resolved = vec![Resolved::Found(path.into())];
            update(&mut state, links_in(doc_gen, resolved));
            update(&mut state, Msg::FocusLink { dir: Dir::Next });
            update(&mut state, Msg::Follow);
            let text = match path {
                "b.rs" => rust_file(),
                _ => (1..=99).map(|i| format!("line {i}\n\n")).collect(),
            };
            load_at(&mut state, path, &text);
            let layout = &state.doc.as_ref().unwrap().layout;
            let row = layout.row_for_line(60).unwrap();
            assert_eq!(row - state.scroll, above, "{path}");
            assert_eq!(state.landed, Some(layout.row(row).src), "{path}");
        }
    }

    #[test]
    fn change_jumps() {
        let mut state = loaded(&sample(), 80, 20);
        update(&mut state, Msg::JumpChange { dir: Dir::Next });
        assert_eq!(state.status.as_deref(), Some("no git changes to jump to"));
        // a staged heading near the top, unstaged edits further down
        git_diff(
            &mut state,
            "@@ -1 +1 @@\n",
            "@@ -41 +41 @@\n@@ -101,0 +102,2 @@\n",
        );
        let doc = state.doc.as_ref().unwrap();
        let rows = |line| doc.layout.row_for_line(line).unwrap();
        let (a, b) = (rows(41), rows(102));
        update(&mut state, Msg::JumpChange { dir: Dir::Next });
        assert_eq!(state.scroll, a);
        update(&mut state, Msg::JumpChange { dir: Dir::Next });
        assert_eq!(state.scroll, b.min(state.max_scroll()));
        update(&mut state, Msg::JumpChange { dir: Dir::Prev });
        assert_eq!(state.scroll, a);
        update(&mut state, Msg::JumpChange { dir: Dir::Prev });
        assert_eq!(state.scroll, 0);
        update(&mut state, Msg::JumpChange { dir: Dir::Prev });
        assert_eq!(state.status.as_deref(), Some("no more changes above"));
    }

    #[test]
    fn reload_keeps_the_place_and_asks_git_again() {
        let mut state = loaded("", 80, 20);
        load_at(&mut state, "a.md", &sample());
        update(
            &mut state,
            Msg::Scroll {
                by: ScrollBy::Rows(40),
            },
        );
        let line = top_line(&state);
        let doc_gen = state.generation;

        // unchanged text: the same document, and only git runs
        assert_eq!(only_load(&update(&mut state, Msg::Reload)), Some("a.md"));
        let cmds = load_at(&mut state, "a.md", &sample());
        assert_eq!(
            cmds,
            [
                Cmd::RunGit {
                    doc_gen,
                    path: "a.md".into()
                },
                Cmd::Watch {
                    path: "a.md".into(),
                    mtime: None,
                    embeds: Vec::new(),
                    followed: false,
                }
            ]
        );
        assert_eq!(top_line(&state), line);
        assert_eq!(state.status.as_deref(), Some("reloaded"));

        // edited above the viewport: parsed again, anchored to the same source line number
        update(&mut state, Msg::Reload);
        let edited = format!("# New title\n\nNew intro.\n\n{}", sample());
        let cmds = load_at(&mut state, "a.md", &edited);
        assert!(cmds.iter().any(|c| matches!(c, Cmd::RunGit { .. })));
        assert!(state.generation > doc_gen);
        assert_eq!(top_line(&state), line);
        update(&mut state, Msg::Back);
        assert_eq!(
            state.status.as_deref(),
            Some("nothing to go back to"),
            "no history"
        );
    }

    /// PGR-008: the viewer shows what it read of stdin at first; markdown, as the rest comes,
    /// is read again where it is, without a "reloaded" (FEAT-027: text that grows in place takes
    /// the lines instead, `app::follow`'s tests).
    #[test]
    fn the_rest_of_stdin_keeps_the_place() {
        let mut state = loaded("", 80, 20);
        // markdown by its front matter, each line a paragraph
        let note = |lines| {
            let paragraphs = (1..=lines).map(|n| format!("line {n}\n\n"));
            format!("---\ntitle: x\n---\n{}", paragraphs.collect::<String>())
        };
        let head = note(200);
        load_at(&mut state, "-", &head);
        let filetype = state.doc.as_ref().map(|d| d.filetype);
        assert_eq!(filetype, Some(FileType::Markdown));
        update(
            &mut state,
            Msg::Scroll {
                by: ScrollBy::Rows(40),
            },
        );
        let line = top_line(&state);
        state.status = Some(READING.into());
        let cmds = update(&mut state, Msg::StdinGrew { ended: true });
        assert_eq!(only_load(&cmds), Some("-"));
        assert_eq!(state.status, None);
        let whole = note(5000);
        load_at(&mut state, "-", &whole);
        assert_eq!(top_line(&state), line);
        assert_eq!(state.status, None);
        assert_eq!(state.doc.as_ref().map(|d| d.text.len()), Some(whole.len()));
        // `r` still can't reload stdin
        update(&mut state, Msg::Reload);
        assert_eq!(state.status.as_deref(), Some("stdin can't be reloaded"));
    }

    // --- LAY-014: a document laid out head first ------------------------------------------------

    /// A note many screens long, past [`HEAD_FROM`], with code blocks all the way down.
    fn long_note() -> String {
        (1..=800)
            .map(|i| {
                format!(
                    "## Part {i}\n\nparagraph {i} with words enough to wrap at narrow widths, \
                     and more.\n\n```rust\nfn f{i}() {{}}\n```\n\n"
                )
            })
            .collect()
    }

    fn frame(state: &State) -> String {
        let area = crate::geom::Rect::new(0, 0, state.size.w, state.size.h);
        let mut grid = crate::grid::Grid::empty(area);
        crate::ui::view(state, &mut grid);
        format!("{grid:?}")
    }

    fn layout_of(state: &State) -> String {
        format!("{:?}", state.doc.as_ref().unwrap().layout)
    }

    /// A reload of a large note parses only the blocks around what changed (RLD-004), and shows
    /// what a fresh load of the edited note shows, at the top and at the end, its links where
    /// they led; an edit that can't be parsed alone (a fence left open) is parsed whole.
    #[test]
    fn a_reload_parses_only_what_changed() {
        let note = linked() + &long_note();
        assert!(note.len() >= 64 << 10);
        let edits = [
            (note.replacen("# A\n", "# A changed\n", 1), 1),
            (
                note.replacen("paragraph 5 with", "paragraph five, with", 1),
                1,
            ),
            (note.replacen("## Part 9\n", "## Part 9\n\n```\n", 1), 0),
        ];
        for (edited, reparsed) in edits {
            let mut state = loaded("", 80, 20);
            load_at(&mut state, "a.md", &note);
            update(&mut state, Msg::Reload);
            REPARSED.set(0);
            load_at(&mut state, "a.md", &edited);
            assert_eq!(REPARSED.get(), reparsed);
            // the status line says `reloaded`
            state.status = None;
            let mut fresh = loaded("", 80, 20);
            load_at(&mut fresh, "a.md", &edited);
            assert_eq!(frame(&state), frame(&fresh));
            let links = |s: &State| format!("{:?}", s.doc.as_ref().unwrap().links);
            assert_eq!(links(&state), links(&fresh));
            for s in [&mut state, &mut fresh] {
                update(
                    s,
                    Msg::Scroll {
                        by: ScrollBy::Bottom,
                    },
                );
            }
            assert_eq!(frame(&state), frame(&fresh));
        }
    }

    /// A large note piped in as it's written, in a terminal's colors, shows what it would read at
    /// once. Its IR is of the text without the escapes, so it's parsed whole: parsed where it
    /// changed by the text as read, ada panicked inside a `✓` (fuzz, 2026-12-16). Without any, only
    /// what changed is parsed.
    #[test]
    fn a_colored_note_grows_on_stdin() {
        for (bold, reparsed) in [("\x1b[1mbold\x1b[0m", 0), ("bold", 1)] {
            let line = |i: u32| format!("{bold} {i} ✓✓✓✓✓✓✓✓✓✓✓✓✓✓✓✓✓✓✓✓\n\n");
            let note: String = (0..1000).map(line).collect();
            assert!(note.len() >= 64 << 10);
            let grown = format!("{note}more ✓\n\n{}", line(1000));
            let piped = || {
                let mut state = loaded("", 80, 20);
                state.config.language = Some(("-".into(), FileType::Markdown));
                state
            };
            let mut state = piped();
            load_at(&mut state, "-", &note);
            REPARSED.set(0);
            load_at(&mut state, "-", &grown);
            assert_eq!(REPARSED.get(), reparsed);
            let mut fresh = piped();
            load_at(&mut fresh, "-", &grown);
            assert_eq!(layout_of(&state), layout_of(&fresh));
        }
    }

    /// The searchable text is built once the prompt is open and nothing waits (SRCH-007), not
    /// before, nor for a document about to be replaced; and a search finds the same with it as when
    /// its first letter builds it.
    #[test]
    fn the_open_prompt_readies_the_searchable_text() {
        let built = |state: &State| state.doc.as_ref().unwrap().search_map.is_some();
        let mut state = loaded("", 80, 20);
        load_at(&mut state, "a.md", &long_note());
        state.ready_search();
        assert!(!built(&state), "no prompt");
        update(&mut state, Msg::Reload);
        update(&mut state, Msg::SearchOpen);
        state.ready_search();
        assert!(!built(&state), "a reload on its way");

        let mut found_by = [true, false].map(|ready| {
            let mut state = loaded("", 80, 20);
            load_at(&mut state, "a.md", &long_note());
            update(&mut state, Msg::SearchOpen);
            assert!(!built(&state), "the prompt's frame doesn't wait for it");
            if ready {
                state.ready_search();
                assert!(built(&state));
            }
            let (pattern, cursor) = ("words".into(), Cursor::END);
            update(&mut state, Msg::SearchInput { pattern, cursor });
            found(&state)
        });
        let [a, b] = &mut found_by;
        assert_eq!(a, b);
    }

    /// A search's first frame, in the event loop, shows the matches on its screen before the rest
    /// are found (SRCH-012): what a search of them all shows there, but for the counter, from the
    /// top, the middle and further down, near a match and far from any, on every fixture, a long
    /// note and a whole file, at two widths. Found whole, it is that search.
    #[test]
    fn a_search_found_on_its_screen_first_shows_what_a_whole_one_does() {
        let fixtures = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures");
        let mut notes: Vec<(String, String)> = std::fs::read_dir(fixtures)
            .unwrap()
            .map(|e| e.unwrap().path())
            .filter(|p| p.extension().is_some_and(|e| e == "md"))
            .map(|p| ("t.md".into(), std::fs::read_to_string(p).unwrap()))
            .collect();
        notes.sort();
        notes.push(("t.md".into(), linked() + &long_note()));
        let code: String = (0..3000)
            .map(|i| format!("let x{i} = \"a\tb\"; // {i}\n"))
            .collect();
        notes.push(("t.rs".into(), code));
        let screen = |state: &State| {
            let area = crate::geom::Rect::new(0, 0, state.size.w, state.size.h);
            let mut grid = crate::grid::Grid::empty(area);
            crate::ui::view(state, &mut grid);
            // the rows above the status bar's
            let all = format!("{grid:?}");
            let above = usize::from(state.size.w) * usize::from(state.size.h - 1);
            let cut = all
                .match_indices("Cell {")
                .nth(above)
                .map_or(all.len(), |(i, _)| i);
            all[..cut].to_owned()
        };
        let mut partial = 0;
        for (path, text) in &notes {
            for w in [40, 80] {
                let open = |head_first: bool, at: u32| {
                    let mut state = loaded("", w, 20);
                    load_at(&mut state, path, text);
                    let rows = state.doc.as_ref().unwrap().layout.row_count();
                    state.scroll = (rows * at / 3).min(state.max_scroll());
                    state.head_first = head_first;
                    update(&mut state, Msg::SearchOpen);
                    state
                };
                for pat in ["e", "the", "a.*b", r"\w+ \w+", "x29", "zqzq", r"a\sb"] {
                    for at in 0..3 {
                        let mut whole = open(false, at);
                        let mut head = open(true, at);
                        let (pattern, cursor) = (pat.to_owned(), Cursor::END);
                        let input = Msg::SearchInput { pattern, cursor };
                        update(&mut whole, input.clone());
                        update(&mut head, input);
                        let first = text.lines().next().unwrap_or_default();
                        let what = format!("{path} {first:?} /{pat}/ at {w}, from {at}/3");
                        // where it scrolled, the match picked and the cells on screen
                        let shows = |state: &State| {
                            let Some(s) = &state.search else {
                                return (state.scroll, None, Vec::new());
                            };
                            let rows = state.scroll..state.scroll + state.viewport_height();
                            let m = |at: u32| s.matches[at as usize];
                            let cells = (s.projection.on_rows(rows).iter())
                                .map(|c| (c.row, c.cols.clone(), c.hidden, m(c.at)))
                                .collect::<Vec<_>>();
                            (state.scroll, s.current.map(m), cells)
                        };
                        assert_eq!(shows(&head), shows(&whole), "{what}");
                        assert!(screen(&head) == screen(&whole), "{what}");
                        if head.search_partial() {
                            partial += 1;
                            assert_eq!(head.search.as_ref().unwrap().counter(), "…");
                        }
                        update(&mut head, Msg::SearchSubmit);
                        update(&mut whole, Msg::SearchSubmit);
                        assert!(!head.search_partial());
                        assert_eq!(found(&head), found(&whole), "{what}");
                        assert_eq!(
                            head.search.as_ref().unwrap().current,
                            whole.search.as_ref().unwrap().current,
                            "{what}"
                        );
                        assert_eq!(
                            (head.scroll, frame(&head)),
                            (whole.scroll, frame(&whole)),
                            "{what}"
                        );
                    }
                }
            }
        }
        assert!(
            partial > 100,
            "{partial} searches found on their screens first"
        );
    }

    /// From the notes under a diagram, whose labels its drawing shows further up, a search found on
    /// its screen first picks the match a whole one does, and scrolls to it: a label's match is
    /// where it shows first, in the drawing.
    #[test]
    fn a_search_from_a_diagrams_notes_picks_what_a_whole_one_does() {
        let fixture =
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/diagrams.md");
        let text = std::fs::read_to_string(fixture).unwrap();
        let mut from_notes = 0;
        for w in [40, 60, 80] {
            let open = |head_first: bool, scroll: u32| {
                let mut state = loaded("", w, 20);
                load_at(&mut state, "t.md", &text);
                state.scroll = scroll.min(state.max_scroll());
                state.head_first = head_first;
                update(&mut state, Msg::SearchOpen);
                state
            };
            let state = open(false, 0);
            let layout = &state.doc.as_ref().unwrap().layout;
            let drawn = |r: u32| matches!(layout.row(r).kind, RowKind::Diagram { .. });
            // the rows after each drawing: its notes, where it has some, and what follows
            let below = (1..layout.row_count())
                .filter(|&r| drawn(r - 1) && !drawn(r))
                .flat_map(|r| r..r + 6);
            for scroll in below.filter(|&r| r <= state.max_scroll()) {
                from_notes += u32::from(
                    layout.row(scroll).kind == RowKind::Text
                        && drawn(layout.line_rows(scroll).start),
                );
                for pat in ["Validate", "the", "e", "transfer", "funds", "a.*b", "zqzq"] {
                    let [whole, head] = [false, true].map(|head_first| {
                        let mut state = open(head_first, scroll);
                        let (pattern, cursor) = (pat.to_owned(), Cursor::END);
                        update(&mut state, Msg::SearchInput { pattern, cursor });
                        let search = state.search.as_ref().unwrap();
                        let current = search.current.map(|at| search.matches[at as usize]);
                        (state.scroll, current)
                    });
                    assert_eq!(head, whole, "/{pat}/ at {w}, from row {scroll}");
                }
            }
        }
        assert!(from_notes > 5, "{from_notes} rows of notes");
    }

    /// A search whose first frame showed only its screen's matches takes another once the rest are
    /// found, whatever message has them found: a block's highlighting off the screen, which takes
    /// none itself, left the counter at `…`.
    #[test]
    fn a_search_finished_by_a_message_takes_a_frame() {
        let mut state = loaded("", 80, 20);
        let last = (load_at(&mut state, "a.md", &long_note()).into_iter())
            .filter_map(|c| match c {
                Cmd::Highlight(job) => Some(job),
                _ => None,
            })
            .next_back()
            .unwrap()
            .run();
        update(&mut state, Msg::SearchOpen);
        state.head_first = true;
        let (pattern, cursor) = ("words".into(), Cursor::END);
        update(&mut state, Msg::SearchInput { pattern, cursor });
        assert!(state.search_partial() && !state.take_redraw());
        assert_eq!(counter(&state), "…");
        assert!(!state.may_show(&last), "off the screen");
        update(&mut state, last.clone());
        assert!(!state.search_partial());
        assert_ne!(counter(&state), "…");
        assert!(state.take_redraw());
        update(&mut state, last);
        assert!(!state.take_redraw(), "once");
    }

    /// Past the matches that are kept, those around the screen are (SRCH-015): wherever a search
    /// starts from, the view goes to, `n` and `N` lead or a reload comes back to, the screen shows
    /// every match on it, those in links' hidden text too. The first frame lands where the whole
    /// search does, and `n` and `N` wrap at the text's ends, not at those of the matches kept.
    #[test]
    fn past_the_matches_kept_those_near_the_screen_are_found() {
        let paragraphs = crate::search::MAX_MATCHES / 32;
        let note: String = (0..paragraphs)
            .map(|i| match i % 9 {
                0 => format!(
                    "[link {i}](e/e{i}e.md) {}[^{i}]\n\n[^{i}]: e\n\n",
                    "e ".repeat(40)
                ),
                _ => "e ".repeat(50) + "\n\n",
            })
            .collect();
        let code = "e ".repeat(50) + "\n";
        for (path, text) in [("t.md", note), ("t.txt", code.repeat(paragraphs))] {
            let re = crate::search::compile("e").unwrap();
            // the cells of the matches on screen, and those `search::head` finds there
            let shows_all = |state: &State, what: &str| {
                let doc = state.doc.as_ref().unwrap();
                let search = state.search.as_ref().unwrap();
                let rows = state.scroll..state.scroll + state.viewport_height();
                let map = doc.search_map.as_ref().unwrap();
                let (matches, shown) = crate::search::head(map, &re, &doc.layout, rows.clone());
                let cells = |p: &crate::search::Projection, m: &[crate::search::Match]| {
                    (p.on_rows(rows.clone()).iter())
                        .map(|c| (c.row, c.cols.clone(), c.hidden, m[c.at as usize]))
                        .collect::<Vec<_>>()
                };
                let want = cells(&shown, &matches);
                assert!(!want.is_empty(), "{path}, {what}");
                assert!(
                    cells(&search.projection, &search.matches) == want,
                    "{path}, {what}, at row {}",
                    state.scroll
                );
            };
            let picked = |state: &State| {
                let search = state.search.as_ref().unwrap();
                search.current.map(|at| search.matches[at as usize])
            };
            for at in 0..4 {
                let open = |head_first: bool| {
                    let mut state = loaded("", 80, 20);
                    load_at(&mut state, path, &text);
                    state.scroll = state.max_scroll() * at / 3;
                    state.head_first = head_first;
                    update(&mut state, Msg::SearchOpen);
                    let (pattern, cursor) = ("e".into(), Cursor::END);
                    update(&mut state, Msg::SearchInput { pattern, cursor });
                    state
                };
                let what = format!("from {at}/3");
                let (mut state, mut head) = (open(false), open(true));
                let from = state.scroll;
                assert_eq!(from, state.max_scroll() * at / 3, "it's on the screen");
                assert!(head.search_partial());
                shows_all(&state, &what);
                assert_eq!((head.scroll, picked(&head)), (from, picked(&state)));
                for state in [&mut state, &mut head] {
                    update(state, Msg::SearchSubmit);
                }
                assert!(found(&head) == found(&state), "{path}, {what}");
                assert_eq!((head.scroll, picked(&head)), (from, picked(&state)));

                // wherever the view goes, and on from there
                let max = state.max_scroll();
                for to in [max / 2, max, max / 5, 0, max - max / 7] {
                    state.scroll = to;
                    update(
                        &mut state,
                        Msg::Scroll {
                            by: ScrollBy::Rows(0),
                        },
                    );
                    shows_all(&state, &format!("{what}, scrolled to {to}"));
                    for dir in [Dir::Prev, Dir::Next, Dir::Next, Dir::Prev, Dir::Prev] {
                        update(&mut state, Msg::SearchNext { dir });
                        shows_all(&state, &format!("{what}, {dir:?} from {to}"));
                    }
                }

                // around the ends
                state.scroll = 0;
                update(
                    &mut state,
                    Msg::Scroll {
                        by: ScrollBy::Rows(0),
                    },
                );
                update(&mut state, Msg::SearchNext { dir: Dir::Next });
                let first = picked(&state).unwrap();
                // the note's in what its first link hides, on the link; the file's in its first line
                let map = state.doc.as_ref().unwrap().search_map.as_ref().unwrap();
                match map.kind(first.unit) {
                    Some(crate::search::UnitKind::Hidden { owner }) => {
                        assert_eq!((path, owner, first.start), ("t.md", 0, 0));
                    }
                    kind => {
                        assert_eq!((path, first.unit, first.start), ("t.txt", 0, 0), "{kind:?}");
                    }
                }
                state.status = None;
                update(&mut state, Msg::SearchNext { dir: Dir::Prev });
                assert!(state.status.is_some(), "wrapped");
                assert_eq!(state.scroll, state.max_scroll(), "{path}, {what}");
                shows_all(&state, "the end");
                state.status = None;
                update(&mut state, Msg::SearchNext { dir: Dir::Next });
                assert!(state.status.is_some(), "wrapped");
                assert_eq!((state.scroll, picked(&state)), (0, Some(first)));
                shows_all(&state, "the top");

                // a reload, from further down
                state.scroll = max / 2;
                update(
                    &mut state,
                    Msg::Scroll {
                        by: ScrollBy::Rows(0),
                    },
                );
                load_at(&mut state, path, &(text.clone() + "\nmore\n"));
                shows_all(&state, "read again");
                state.scroll = max / 2;
                update(
                    &mut state,
                    Msg::Resize {
                        size: Size { w: 60, h: 20 },
                    },
                );
                shows_all(&state, "resized");
            }
        }
    }

    /// The searchable text, the matches and where they show.
    fn found(state: &State) -> String {
        let search = state.search.as_ref().unwrap();
        let map = &state.doc.as_ref().unwrap().search_map;
        format!("{map:?} {:?} {:?}", search.matches, search.projection)
    }

    /// A search goes on across a reload that keeps its text (SRCH-008) where its matches can't be
    /// kept: a pattern that may match across lines, a screen resized while the file loads, and
    /// with the prompt open, which the search from before it comes back from.
    #[test]
    fn a_search_kept_across_a_reload_finds_what_a_fresh_one_does() {
        let note = linked() + &long_note();
        let edited = note.replacen("paragraph 5 with words", "words, five of words", 1);
        let fresh = |pattern: &str, w: u16| {
            let mut state = loaded("", w, 20);
            load_at(&mut state, "a.md", &edited);
            search(&mut state, pattern);
            found(&state)
        };
        let searched = |pattern: &str| {
            let mut state = loaded("", 80, 20);
            load_at(&mut state, "a.md", &note);
            search(&mut state, pattern);
            update(&mut state, Msg::SearchSubmit);
            PROJECTED.set(0);
            state
        };
        for (pattern, kept) in [("words", 1), (r"words\s", 0)] {
            let mut state = searched(pattern);
            let cmds = update(&mut state, Msg::Reload);
            assert!(state.doc.as_ref().unwrap().search_map.is_some());
            update(&mut state, loader_answer(&cmds, &edited));
            assert_eq!(PROJECTED.get(), kept, "{pattern}");
            assert_eq!(found(&state), fresh(pattern, 80));
        }

        let mut state = searched("words");
        let cmds = update(&mut state, Msg::Reload);
        let size = Size { w: 60, h: 20 };
        update(&mut state, Msg::Resize { size });
        update(&mut state, loader_answer(&cmds, &edited));
        assert_eq!(PROJECTED.get(), 1);
        assert_eq!(found(&state), fresh("words", 60));

        let mut state = searched("words");
        update(&mut state, Msg::SearchOpen);
        let cmds = update(&mut state, Msg::Reload);
        update(&mut state, loader_answer(&cmds, &edited));
        update(&mut state, Msg::SearchCancel);
        assert_eq!(found(&state), fresh("words", 80));
    }

    /// A reload parsed only where it changed is laid out only there too (RLD-004), at the top,
    /// further down, and with a search on, whose matches are the fresh load's: the layout is the
    /// one a fresh load lays out, whole at once. With a table sorted it's laid out whole.
    #[test]
    fn a_reload_lays_out_only_what_changed() {
        let note = linked() + &long_note();
        // a word in the first lines, lines put in further down, a block taken out, and a line
        // past the end
        let edits = [
            note.replacen("# A\n", "# A changed\n", 1),
            note.replacen("## Part 400\n", "## Part 400\n\nnew words\n\nand more\n", 1),
            note.replacen("```rust\nfn f9() {}\n```\n\n", "", 1),
            format!("{note}\nA last paragraph with words.\n"),
        ];
        let search = |state: &mut State| {
            search(state, "words");
            update(state, Msg::SearchSubmit);
        };
        for edited in &edits {
            for (rows, searched) in [(0, false), (700, false), (0, true), (700, true)] {
                let mut state = loaded("", 80, 20);
                state.head_first = true;
                load_at(&mut state, "a.md", &note);
                state.lay_out_rest();
                if searched {
                    search(&mut state);
                }
                let by = ScrollBy::Rows(rows);
                update(&mut state, Msg::Scroll { by });
                let line = top_line(&state);
                SPLICED.set(0);
                PROJECTED.set(0);
                let cmds = update(&mut state, Msg::Reload);
                update(&mut state, loader_answer(&cmds, edited));
                assert_eq!(SPLICED.get(), 1);
                assert_eq!(PROJECTED.get(), u32::from(searched));
                assert!(!state.layout_partial());
                assert_eq!(top_line(&state), line);

                let mut fresh = loaded("", 80, 20);
                load_at(&mut fresh, "a.md", edited);
                assert_eq!(layout_of(&state), layout_of(&fresh));
                if searched {
                    search(&mut fresh);
                    assert_eq!(found(&state), found(&fresh));
                }
                // and a reload back splices the spliced one
                let cmds = update(&mut state, Msg::Reload);
                update(&mut state, loader_answer(&cmds, &note));
                assert_eq!(SPLICED.get(), 2);
                let mut first = loaded("", 80, 20);
                load_at(&mut first, "a.md", &note);
                assert_eq!(layout_of(&state), layout_of(&first));
                if searched {
                    search(&mut first);
                    assert_eq!(found(&state), found(&first));
                }
            }
        }
        // sorted, its rows are its sort's
        let table = format!("| a | b |\n|---|---|\n| 2 | x |\n| 1 | y |\n\n{note}");
        let mut state = loaded("", 80, 20);
        load_at(&mut state, "a.md", &table);
        state.sort_column(0, 1);
        SPLICED.set(0);
        REPARSED.set(0);
        load_at(
            &mut state,
            "a.md",
            &table.replacen("# A\n", "# A changed\n", 1),
        );
        assert_eq!((REPARSED.get(), SPLICED.get()), (1, 0));
        let doc = state.doc.as_ref().unwrap();
        assert!(doc.measure.sort(0).is_some());
    }

    /// A markdown file followed (`-f`, FEAT-027) is read again whole as it grows, but parsed and
    /// laid out only at its end (RLD-004), where the view stays.
    #[test]
    fn a_followed_note_is_parsed_and_laid_out_at_its_end() {
        let mut note = long_note();
        let mut state = loaded("", 80, 20);
        load_at(&mut state, "a.md", &note);
        update(&mut state, Msg::Tail);
        REPARSED.set(0);
        SPLICED.set(0);
        for i in 1..=5 {
            note.push_str(&format!("Line {i} of words.\n\n"));
            let cmds = update(
                &mut state,
                Msg::FileChanged {
                    path: "a.md".into(),
                    mtime: Some(i),
                },
            );
            update(&mut state, loader_answer(&cmds, &note));
            assert_eq!((REPARSED.get(), SPLICED.get()), (i as u32, i as u32));
            assert_eq!(state.scroll, state.max_scroll());
        }
        let mut fresh = loaded("", 80, 20);
        load_at(&mut fresh, "a.md", &note);
        assert_eq!(layout_of(&state), layout_of(&fresh));
    }

    /// What a large document's load has run ahead of its frame answers later, on the channel: an
    /// answer at once would be a message queued before the frame, which lays out all of the document
    /// first. In a repository, where the look for one answers at once.
    #[test]
    fn nothing_ahead_of_a_heads_frame_answers_at_once() {
        let dir = std::env::temp_dir().join(format!("ada-ahead-{}", std::process::id()));
        std::fs::create_dir_all(dir.join(".git")).unwrap();
        let (tx, _rx) = std::sync::mpsc::channel();
        for (name, text) in [("a.md", long_note()), ("a.rs", "let x = 1;\n".repeat(9000))] {
            let file = dir.join(name);
            let mut state = loaded("", 80, 20);
            state.head_first = true;
            let cmds = load_at(&mut state, file.to_str().unwrap(), &text);
            let looks = |c: &Cmd| matches!(c, Cmd::FindRepo { .. });
            assert!(cmds.iter().any(|c| looks(c) && c.waits_for_frame()));
            let mut effects = Effects::new(None);
            effects.spawn_workers(&tx);
            for cmd in cmds.into_iter().filter(|c| !c.waits_for_frame()) {
                let what = format!("{cmd:?}");
                assert_eq!(effects.run(cmd), None, "{name}: {what}");
            }
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// The event loop lays out a document to its first frame, draws it, then lays out the rest:
    /// the frame is the whole layout's, and the rest asks for its blocks' highlighting after the
    /// head's, as one whole layout asks for them.
    #[test]
    fn a_head_first_load_draws_the_whole_layouts_frame() {
        let mut whole = loaded("", 80, 20);
        let want = jobs(&load_at(&mut whole, "a.md", &long_note()));
        let mut state = loaded("", 80, 20);
        state.head_first = true;
        let mut asked = jobs(&load_at(&mut state, "a.md", &long_note()));
        assert!(state.layout_partial());
        let rows = state.doc.as_ref().unwrap().layout.row_count();
        assert!(rows > 2 * state.viewport_height(), "{rows} rows");
        assert!(rows < whole.doc.as_ref().unwrap().layout.row_count() / 4);
        assert_eq!(frame(&state), frame(&whole));
        asked.extend(jobs(&state.lay_out_rest()));
        assert!(!state.layout_partial());
        assert_eq!(asked, want);
        assert_eq!(layout_of(&state), layout_of(&whole));
        assert_eq!(frame(&state), frame(&whole));
        assert!(state.lay_out_rest().is_empty(), "nothing left");
    }

    /// What a document is and shows, however it was read: its IR, where its links lead and its
    /// layout.
    fn all_of(state: &State) -> String {
        let doc = state.doc.as_ref().unwrap();
        assert_eq!(doc.images.len(), doc.doc.links.len());
        format!("{:?}\n{:?}\n{:?}", doc.doc, doc.links, doc.layout)
    }

    /// `text` loaded whole, and as the event loop loads it, before its rest is read; with the
    /// targets each asked the resolver for.
    fn whole_and_head(path: &str, text: &str) -> [(State, Vec<Cmd>); 2] {
        [false, true].map(|head_first| {
            let mut state = State::new(Theme::builtin(), Config::default());
            let size = Size { w: 80, h: 20 };
            update(&mut state, Msg::Init { size });
            state.head_first = head_first;
            let cmds = resolves(load_at(&mut state, path, text));
            (state, cmds)
        })
    }

    fn resolves(cmds: Vec<Cmd>) -> Vec<Cmd> {
        (cmds.into_iter())
            .filter(|c| matches!(c, Cmd::ResolveLinks { .. }))
            .collect()
    }

    /// PAR-027: a large note is parsed to its first screen, drawn, then read on: the frame is the
    /// whole note's, or another is asked for; and the document, its links and its layout end up
    /// the whole note's, whatever it starts with.
    #[test]
    fn a_note_parsed_to_its_first_screen_is_the_whole_note_once_read() {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures");
        let mut notes: Vec<String> = (std::fs::read_dir(dir).expect("tests/fixtures"))
            .map(|e| e.expect("dir entry").path())
            .filter(|p| p.extension().is_some_and(|e| e == "md"))
            .map(|p| std::fs::read_to_string(p).expect("fixture"))
            .collect();
        notes.push("a[^1] b[^late] [^1]\n\n[^1]: one[^late]\n\n[^late]: two".into());
        notes.push("see [far](#part-700), [gone](#nowhere) and [b](b.md)".into());
        // kilobytes the note doesn't hold as written, with control characters, which show as spaces
        // where the measure marks them (`Measure::read_on`)
        let pads = "a&#1;b&#9;c&nbsp;d ".repeat(3000);
        let mut heads = 0;
        for note in &notes {
            let text = format!(
                "{note}\n\n{}\n\n{pads}\n\n[last](c.md) and[^1]\n\n[^1]: n\n",
                long_note()
            );
            let [(whole, want), (mut state, mut asked)] = whole_and_head("a.md", &text);
            if state.unread() {
                heads += 1;
                assert!(state.layout_partial() && asked.is_empty());
                assert!(state.doc.as_ref().unwrap().doc.blocks.len() < 600);
            }
            let first = frame(&state);
            asked.extend(resolves(state.lay_out_rest()));
            assert!(state.take_redraw() || first == frame(&whole), "{note}");
            assert_eq!(asked, want);
            assert_eq!(all_of(&state), all_of(&whole), "{note}");
            assert_eq!(frame(&state), frame(&whole), "{note}");
        }
        assert!(heads > notes.len() / 2, "{heads} of {}", notes.len());
    }

    /// The head alone can't tell that a link's heading is in no part of the note: it's struck
    /// through once the rest is read, by a frame of its own. A link to a heading further down, or
    /// to a footnote defined there, shows as it will, and takes none.
    #[test]
    fn only_a_link_broken_by_the_rest_takes_another_frame() {
        for (link, redrawn) in [
            ("[far](#part-700)", false),
            ("a note[^n]", false),
            ("[empty]()", false),
            ("[gone](#nowhere)", true),
        ] {
            let text = format!("{link}\n\n{}\n\n[^n]: x\n", long_note());
            let [(whole, _), (mut state, _)] = whole_and_head("a.md", &text);
            assert!(state.unread());
            assert_eq!(frame(&state) != frame(&whole), redrawn, "{link}");
            state.lay_out_rest();
            assert_eq!(state.take_redraw(), redrawn, "{link}");
            assert!(!state.take_redraw(), "once");
            assert_eq!(frame(&state), frame(&whole), "{link}");
        }
    }

    /// A note's properties title it unless it has an H1, which may come after the first screen.
    #[test]
    fn a_title_waits_for_no_h1_below_the_first_screen() {
        for end in ["plain", "# Last", "Last\n====", "> - # Last", "## Last"] {
            let text = format!("---\ntitle: Kept\n---\n\n{}\n\n{end}\n", long_note());
            let [(whole, _), (mut state, _)] = whole_and_head("a.md", &text);
            assert!(state.unread());
            let shows = whole.doc.as_ref().unwrap().title().is_some();
            assert_eq!(shows, ["plain", "## Last"].contains(&end));
            assert_eq!(frame(&state), frame(&whole), "{end}");
            state.lay_out_rest();
            assert!(!state.take_redraw());
            assert_eq!(frame(&state), frame(&whole), "{end}");
        }
    }

    /// Read whole before its frame: a note whose first lines show too little for it, one with a
    /// comment in Obsidian's dialect, and one read again.
    #[test]
    fn a_note_that_cant_be_stopped_in_is_read_whole() {
        let hidden = "<!-- a comment -->\n\n".repeat(400) + &long_note();
        let [(whole, _), (state, _)] = whole_and_head("a.md", &hidden);
        assert!(!state.unread() && state.layout_partial());
        assert_eq!(frame(&state), frame(&whole));

        let mut state = state;
        state.lay_out_rest();
        load_at(&mut state, "a.md", &(long_note() + "\n[a]: b\n"));
        assert!(!state.unread() && state.layout_partial());

        let mut state = loaded("", 80, 20);
        state.head_first = true;
        state.config.flavor = Flavor::Obsidian;
        load_at(&mut state, "a.md", &(long_note() + "\n%%hidden%%\n"));
        assert!(!state.unread() && state.layout_partial());
        load_at(&mut state, "b.md", &long_note());
        assert!(state.unread());
    }

    /// Where the parser panics past the first screen, all of the note shows as plain text, as it
    /// does where it panics before.
    #[test]
    fn a_panic_past_the_first_screen_shows_the_note_as_plain() {
        let [_, (mut state, _)] = whole_and_head("a.md", &long_note());
        crate::doc::PANICS.set(true);
        state.lay_out_rest();
        crate::doc::PANICS.set(false);
        assert!(state.take_redraw() && !state.layout_partial());
        let doc = state.doc.as_ref().unwrap();
        assert!(matches!(&doc.doc.blocks[..], [b] if matches!(b.kind, BlockKind::Code(_))));
        assert_eq!(doc.layout.row_text(0).trim(), "## Part 1");
        assert!(state.max_scroll() > 2000);
    }

    /// A link without a `#frag` opens a large note at its top, which the loader prepares to its
    /// first screen; the screen may have changed, or a search begun, by the time it comes.
    #[test]
    fn a_followed_link_opens_on_the_first_screen() {
        let big = format!("[later](#part-700)\n\n{}", long_note());
        let follow = |head_first: bool, link: &str, then: &[Msg]| {
            let mut state = loaded("", 80, 20);
            state.head_first = head_first;
            load_at(&mut state, "a.md", link);
            let doc_gen = state.doc.as_ref().unwrap().generation;
            let resolved = vec![Resolved::Found("b.md".into())];
            update(&mut state, links_in(doc_gen, resolved));
            update(&mut state, Msg::FocusLink { dir: Dir::Next });
            let cmds = update(&mut state, Msg::Follow);
            for msg in then {
                update(&mut state, msg.clone());
            }
            update(&mut state, loader_answer(&cmds, &big));
            state
        };
        let size = Size { w: 50, h: 24 };
        let search = [
            Msg::SearchOpen,
            Msg::SearchInput {
                pattern: "paragraph 700".into(),
                cursor: Cursor::END,
            },
        ];
        let cases: [(&str, &[Msg], bool); 4] = [
            ("[b](b.md)", &[], true),
            ("[b](b.md#part-300)", &[], false),
            ("[b](b.md)", &[Msg::Resize { size }], false),
            ("[b](b.md)", &search, false),
        ];
        for (link, then, head) in cases {
            let whole = follow(false, link, then);
            let mut state = follow(true, link, then);
            assert_eq!(state.layout_partial(), head, "{link}");
            assert_eq!(state.unread(), head, "{link}");
            assert_eq!(state.scroll, whole.scroll);
            assert_eq!(frame(&state), frame(&whole), "{link}");
            state.lay_out_rest();
            assert_eq!(all_of(&state), all_of(&whole), "{link}");
            assert_eq!(frame(&state), frame(&whole), "{link}");
        }
    }

    /// A block's highlighting takes a frame only when code on the screen shows it: its own
    /// block's, or a twin's with the same text, whose key it shares; one below the screen changes
    /// nothing on it until the view gets there.
    #[test]
    fn only_highlighting_on_the_screen_takes_a_frame() {
        let code = |name: &str| format!("```rust\nfn {name}() {{}}\n```\n\n");
        let md = [code("top"), sample(), code("top"), code("below")].concat();
        let mut state = loaded("", 80, 20);
        let results: Vec<Msg> = (load_at(&mut state, "a.md", &md).into_iter())
            .filter_map(|c| match c {
                Cmd::Highlight(job) => Some(job.run()),
                _ => None,
            })
            .collect();
        let shows = |state: &State| {
            (results.iter())
                .map(|m| match m {
                    Msg::Highlighted { block, .. } => (*block, state.may_show(m)),
                    _ => unreachable!("{m:?}"),
                })
                .collect::<Vec<_>>()
        };
        // the twin's key is the first block's, asked for once
        assert_eq!(shows(&state), [(0, true), (2, false)]);
        assert!(state.may_show(&Msg::Scroll {
            by: ScrollBy::Rows(1)
        }));
        update(
            &mut state,
            Msg::Scroll {
                by: ScrollBy::Bottom,
            },
        );
        assert_eq!(shows(&state), [(0, true), (2, true)]);
    }

    /// Laid out head first: a reload at the top, from the loader or not; one further down, a
    /// start at `--line`, a load while a search goes on or the view follows the input, and a
    /// note under [`HEAD_FROM`], laid out whole, landing where they did.
    #[test]
    fn only_a_frame_at_the_top_is_laid_out_head_first() {
        let note = long_note();
        assert!(note.len() >= HEAD_FROM);
        let mut state = loaded("", 80, 20);
        state.head_first = true;
        load_at(&mut state, "a.md", &note[..HEAD_FROM / 2]);
        assert!(!state.layout_partial(), "a small note");
        load_at(&mut state, "a.md", &note);
        state.lay_out_rest();
        // a reload at the top, parsed by the loader and laid out in the buffers of the layout
        // it replaces (MEM-020), and one parsed here; the reference defined has both parsed whole,
        // so neither is spliced (RLD-004)
        let edited = format!("# New title\n\nNew intro.\n\n[a]: b\n\n{note}");
        let cmds = update(&mut state, Msg::Reload);
        update(&mut state, loader_answer(&cmds, &edited));
        assert!(state.layout_partial());
        assert_eq!(state.scroll, 0);
        state.lay_out_rest();
        update(&mut state, Msg::Reload);
        load_at(&mut state, "a.md", &note);
        assert!(state.layout_partial());
        state.lay_out_rest();
        // further down: anchored to the same source line, as before
        update(
            &mut state,
            Msg::Scroll {
                by: ScrollBy::Rows(100),
            },
        );
        let line = top_line(&state);
        let cmds = update(&mut state, Msg::Reload);
        update(&mut state, loader_answer(&cmds, &edited));
        assert!(!state.layout_partial());
        assert_eq!(top_line(&state), line);
        // `--line`
        let mut state = loaded("", 80, 20);
        state.head_first = true;
        state.config.start_line = Some(300);
        load_at(&mut state, "a.md", &note);
        assert!(!state.layout_partial());
        assert!(state.scroll > 0);
        // following the input, from the start
        let mut state = State::new(Theme::builtin(), Config::default());
        let size = Size { w: 80, h: 20 };
        update(&mut state, Msg::Init { size });
        state.head_first = true;
        state.following = true;
        load_at(&mut state, "a.md", &note);
        assert!(!state.layout_partial());
        assert_eq!(state.scroll, state.max_scroll());
    }

    // --- O-32: loading off the UI thread -------------------------------------------------------

    fn is_prepared(msg: &Msg) -> bool {
        matches!(
            msg,
            Msg::DocLoaded {
                doc: Computed(Some(_)),
                ..
            }
        )
    }

    #[test]
    fn a_prepared_document_is_the_one_update_would_parse() {
        let follow = || {
            let mut state = walker();
            update(&mut state, Msg::FocusLink { dir: Dir::Next });
            let cmds = update(&mut state, Msg::Follow);
            // the screen narrows while b.md loads
            update(
                &mut state,
                Msg::Resize {
                    size: Size { w: 50, h: 20 },
                },
            );
            (state, cmds)
        };
        let (mut inline, _) = follow();
        load_at(&mut inline, "b.md", &b_doc());
        let (mut state, cmds) = follow();
        let msg = loader_answer(&cmds, &b_doc());
        assert!(is_prepared(&msg));
        update(&mut state, msg);

        let (doc, want) = (state.doc.as_ref().unwrap(), inline.doc.as_ref().unwrap());
        assert_eq!(doc.layout.params.width, 50);
        assert_eq!(format!("{:?}", doc.layout), format!("{:?}", want.layout));
        assert_eq!(doc.generation, want.generation);
        assert_eq!(state.scroll, inline.scroll);
        assert!(top_line(&state) >= 120, "landed on #part-two");
        assert_eq!(
            update(&mut state, Msg::Back),
            update(&mut inline, Msg::Back)
        );
    }

    #[test]
    fn a_reload_lands_where_the_document_is_when_it_arrives() {
        let mut state = loaded("", 80, 20);
        load_at(&mut state, "a.md", &sample());
        let cmds = update(&mut state, Msg::Reload);
        // still on screen while it loads, and still scrolling
        update(
            &mut state,
            Msg::Scroll {
                by: ScrollBy::Rows(40),
            },
        );
        let line = top_line(&state);
        let edited = format!("# New title\n\nNew intro.\n\n{}", sample());
        update(&mut state, loader_answer(&cmds, &edited));
        assert_eq!(top_line(&state), line);
        assert_eq!(state.status.as_deref(), Some("reloaded"));
    }

    /// MEM-020: the loader parses a reload's document only, and it's laid out as it's installed,
    /// in the buffers of the layout it replaces, as a layout made fresh would be. A text a few
    /// bytes longer keeps their room: grown by `reserve`, it doubled.
    #[test]
    fn a_reload_is_laid_out_in_the_layout_it_replaces() {
        let mut state = loaded("", 80, 20);
        load_at(&mut state, "a.md", &sample());
        let old = &state.doc.as_ref().unwrap().layout;
        let at = old.text.as_ptr();
        let room = (old.text.capacity(), old.spans.capacity());
        let cmds = update(&mut state, Msg::Reload);
        let [Cmd::LoadDoc { prepare: how, .. }] = &cmds[..] else {
            panic!("no reload in {cmds:?}");
        };
        assert!(!how.lay_out);
        let edited = sample().replacen("paragraph 1 ", "paragraph one ", 1);
        update(&mut state, loader_answer(&cmds, &edited));

        let doc = state.doc.as_ref().unwrap();
        assert!(doc.laid_out && doc.prev.is_none());
        assert_eq!(doc.layout.text.as_ptr(), at, "in the old layout's buffers");
        let new = &doc.layout;
        let kept = (new.text.capacity(), new.spans.capacity());
        assert_eq!(kept, room);
        let mut fresh = loaded("", 80, 20);
        load_at(&mut fresh, "a.md", &edited);
        let want = &fresh.doc.as_ref().unwrap().layout;
        assert_eq!(format!("{:?}", doc.layout), format!("{want:?}"));

        // a document of another file is laid out by the loader, as before
        let cmds = update(
            &mut state,
            Msg::Open {
                path: "b.md".into(),
            },
        );
        let [Cmd::LoadDoc { prepare: how, .. }] = &cmds[..] else {
            panic!("no load in {cmds:?}");
        };
        assert!(how.lay_out);
    }

    /// FEAT-040: `-l` holds for the file ada opens, however its path is typed, and for no other.
    #[test]
    fn a_language_holds_for_a_path_as_typed() {
        for typed in [
            "a.txt",
            "./a.txt",
            "b/../a.txt",
            "../in/./a.txt",
            "/in/a.txt",
        ] {
            let mut state = loaded("", 80, 20);
            state.config.language = Some((typed.into(), FileType::Markdown));
            let mut forced = |path: &str| {
                let cmds = update(&mut state, Msg::Open { path: path.into() });
                let [Cmd::LoadDoc { prepare: how, .. }] = &cmds[..] else {
                    panic!("no load in {cmds:?}");
                };
                how.forced
            };
            assert_eq!(forced(typed), Some(FileType::Markdown), "{typed}");
            assert_eq!(forced("./other.txt"), None, "{typed}");
            // read again, by the path it was opened by
            let opened = crate::links::normalize(typed.as_ref());
            assert_eq!(forced(opened.to_str().unwrap()), Some(FileType::Markdown));
        }
    }

    /// O-36: while a reload loads, the old document drops the caches the new one builds anyway,
    /// and still answers keys and resizes. (A large note keeps a search's text: SRCH-008.)
    #[test]
    fn a_reload_releases_the_old_documents_caches() {
        let mut state = loaded("", 80, 20);
        load_at(&mut state, "a.md", &sample());
        search(&mut state, "paragraph 4");
        update(&mut state, Msg::SearchSubmit);
        for w in [60, 80] {
            update(
                &mut state,
                Msg::Resize {
                    size: Size { w, h: 20 },
                },
            );
        }
        let doc = state.doc.as_ref().unwrap();
        assert!(doc.prev.is_some() && doc.search_map.is_some());

        let cmds = update(&mut state, Msg::Reload);
        let doc = state.doc.as_ref().unwrap();
        assert!(doc.prev.is_none() && doc.search_map.is_none());
        update(&mut state, Msg::SearchNext { dir: Dir::Next });
        assert_eq!(counter(&state), "2/11");
        update(
            &mut state,
            Msg::Resize {
                size: Size { w: 60, h: 20 },
            },
        );
        assert_eq!(counter(&state), "2/11");
        assert_eq!(state.doc.as_ref().unwrap().layout.params.width, 60);

        let edited = format!("# New title\n\nNew intro.\n\n{}", sample());
        update(&mut state, loader_answer(&cmds, &edited));
        assert_eq!(state.search.as_ref().unwrap().matches.len(), 11);
    }

    /// MEM-031: a big document resized keeps no spare layout, and lays out in the buffers of the
    /// one it has what a fresh one would, there and back, the top line staying; a small one
    /// keeps its spare.
    #[test]
    fn a_big_document_keeps_no_spare_layout() {
        let big = sample().repeat(nav::BIG / sample().len() + 1);
        for (text, spare) in [(sample(), true), (big, false)] {
            let mut state = loaded(&text, 80, 20);
            let fresh = |state: &State| {
                let d = state.doc.as_ref().unwrap();
                let glyphs = &state.theme.glyphs;
                let want = layout::layout_measured(&d.doc, &d.measure, glyphs, d.layout.params);
                assert!(format!("{:?}", d.layout) == format!("{want:?}"));
            };
            let top = |state: &State| {
                let layout = &state.doc.as_ref().unwrap().layout;
                layout.row(state.scroll).src.start
            };
            state.scroll = state.max_scroll() / 2;
            let was = top(&state);
            for w in [60, 80, 33, 80] {
                let size = Size { w, h: 20 };
                update(&mut state, Msg::Resize { size });
                let doc = state.doc.as_ref().unwrap();
                assert_eq!(doc.layout.params.width, w);
                assert_eq!(doc.prev.is_some(), spare);
                assert_eq!(top(&state), was);
                fresh(&state);
            }
        }
    }

    /// MEM-018: the documents left behind keep neither their spare layout nor, with no search on,
    /// their searchable text, and of the big ones only the most recent stays.
    #[test]
    fn the_cache_keeps_one_big_document() {
        let mut state = loaded("", 80, 20);
        let resize = |state: &mut State| {
            for w in [60, 80] {
                update(
                    state,
                    Msg::Resize {
                        size: Size { w, h: 20 },
                    },
                );
            }
        };
        let cached = |state: &State, path: &str| -> (bool, bool) {
            let d = state
                .cache
                .iter()
                .find(|d| d.source == path.into())
                .unwrap();
            (d.prev.is_some(), d.search_map.is_some())
        };
        let big = format!("# Big\n\n{}\n", "word ".repeat(220_000));
        // the searchable text a selection built, with no search on
        load_at(&mut state, "small.md", &sample());
        resize(&mut state);
        state.doc.as_mut().unwrap().search_view();
        load_at(&mut state, "a.md", &big);
        assert_eq!(cached(&state, "small.md"), (false, false));

        // a search goes on: the next document's matches show, and this one's come back with it
        search(&mut state, "word");
        update(&mut state, Msg::SearchSubmit);
        resize(&mut state);
        load_at(&mut state, "b.md", &big);
        assert_eq!(cached(&state, "a.md"), (false, true));

        // b.md, big too, drops a.md when it's left; stdin stays, however big
        update(
            &mut state,
            Msg::DocLoaded {
                path: "-".into(),
                mtime: None,
                text: big.as_str().into(),
                vault: Vault::None,
                embeds: Default::default(),
                doc: Computed(None),
            },
        );
        load_at(&mut state, "c.md", &big);
        let paths = |state: &State| -> Vec<_> {
            state
                .cache
                .iter()
                .map(|d| d.source.as_path().to_string_lossy().into_owned())
                .collect()
        };
        assert_eq!(paths(&state), ["t.md", "small.md", "b.md", "-"]);
        load_at(&mut state, "d.md", "# D\n");
        assert_eq!(paths(&state), ["t.md", "small.md", "-", "c.md"]);
    }

    /// O-034: what the history lets go of a document of 64 KiB or more is handed on to be freed
    /// off the UI thread, a layout once, and a smaller one's is freed at once.
    #[test]
    fn the_cache_hands_on_what_it_lets_go_of() {
        let discarded = |cmds: &[Cmd]| -> Vec<String> {
            (cmds.iter().filter(|c| matches!(c, Cmd::Discard(_))))
                .map(|c| format!("{c:?}"))
                .collect()
        };
        let one = ["Discard(Discarded(1))"];
        let medium = sample().repeat(nav::FREED_OFF / sample().len() + 1);
        for (text, layouts) in [(sample(), &[][..]), (medium, &one[..])] {
            let mut state = loaded("", 80, 20);
            for (path, want) in [
                ("0.md", &[][..]),
                ("1.md", &[]),
                ("2.md", &[]),
                // 0.md's layout, then 1.md's
                ("3.md", layouts),
                ("4.md", layouts),
            ] {
                assert_eq!(discarded(&load_at(&mut state, path, &text)), want, "{path}");
            }
            let resized = Size { w: 60, h: 20 };
            update(&mut state, Msg::Resize { size: resized });
            // 4.md's spare layout and 2.md's, all at once
            let last = discarded(&load_at(&mut state, "5.md", &text));
            let both = ["Discard(Discarded(2))"];
            assert_eq!(last, if layouts.is_empty() { &[][..] } else { &both });
        }

        // a big one goes whole as another comes to the cache
        let big = sample().repeat(nav::BIG / sample().len() + 1);
        let mut state = loaded("", 80, 20);
        load_at(&mut state, "a.md", &big);
        assert!(discarded(&load_at(&mut state, "b.md", &big)).is_empty());
        assert_eq!(discarded(&load_at(&mut state, "c.md", "# C\n")), one);
    }

    #[test]
    fn the_loader_leaves_text_ada_has_to_update() {
        let mut state = walker();
        let cmds = update(&mut state, Msg::Reload);
        assert!(!is_prepared(&loader_answer(&cmds, &linked())), "on screen");
        load_at(&mut state, "a.md", &linked());

        update(&mut state, Msg::FocusLink { dir: Dir::Next });
        let cmds = update(&mut state, Msg::Follow);
        update(&mut state, loader_answer(&cmds, &b_doc()));
        let cmds = update(&mut state, Msg::Back);
        assert!(!is_prepared(&loader_answer(&cmds, &linked())), "cached");
        assert!(is_prepared(&loader_answer(&cmds, &b_doc())), "changed");
    }

    // --- P6: images ---------------------------------------------------------------------------

    use crate::images::{Entry, Job};

    fn pets_md() -> String {
        let mut md = String::from("# Pets\n\n![Ada](ada.png)\n\n");
        md.push_str(&sample());
        md.push_str("\nsee [the photo](neumann.jpeg) and [notes](n.md)\n");
        md
    }

    /// `p.md` loaded and its links resolved, in an 80×20 terminal that shows images when
    /// `graphics` is set. Returns the commands the links' resolution produced.
    fn pets(graphics: bool) -> (State, Vec<Cmd>) {
        let mut state = loaded("", 80, 20);
        if graphics {
            update(
                &mut state,
                Msg::Graphics {
                    proto: Proto::Halfblocks,
                    cell: Size { w: 10, h: 20 },
                    wire: Wire::Stream,
                    carry: Carry::No,
                },
            );
        }
        load_at(&mut state, "p.md", &pets_md());
        let doc_gen = state.generation;
        let resolved = ["ada.png", "neumann.jpeg", "n.md"]
            .map(|p| Resolved::Found(p.into()))
            .to_vec();
        let cmds = update(&mut state, links_in(doc_gen, resolved));
        (state, cmds)
    }

    fn decodes(cmds: &[Cmd]) -> Vec<(&str, (u16, u16), bool)> {
        cmds.iter()
            .filter_map(|c| match c {
                Cmd::DecodeImage(Job { key, urgent }) => Some((
                    key.path.to_str().unwrap(),
                    (key.size.width, key.size.height),
                    *urgent,
                )),
                _ => None,
            })
            .collect()
    }

    /// [`pets`] with the image headers read: Ada is 300×200, the photo 2000×3000.
    fn pets_probed() -> (State, Vec<Cmd>) {
        let (mut state, cmds) = pets(true);
        let doc_gen = state.generation;
        assert_eq!(
            cmds,
            [Cmd::ProbeImages {
                doc_gen,
                paths: vec!["ada.png".into(), "neumann.jpeg".into()]
            }]
        );
        let probes = vec![
            Probe::Image {
                w: 300,
                h: 200,
                mtime: Some(7),
            },
            Probe::Image {
                w: 2000,
                h: 3000,
                mtime: Some(8),
            },
        ];
        let cmds = update(&mut state, Msg::ImagesProbed { doc_gen, probes });
        (state, cmds)
    }

    #[test]
    fn block_images_are_sized_and_decoded_near_the_viewport() {
        let (mut state, cmds) = pets_probed();
        let slot = state.doc.as_ref().unwrap().layout.images[0];
        assert_eq!((slot.size.width, slot.size.height), (30, 10));
        assert_eq!(decodes(&cmds), [("ada.png", (30, 10), true)]);
        // asked once: scrolling doesn't ask again
        assert!(
            decodes(&update(
                &mut state,
                Msg::Scroll {
                    by: ScrollBy::Rows(1)
                }
            ))
            .is_empty()
        );

        let key = ImageKey {
            path: "ada.png".into(),
            mtime: Some(7),
            size: crate::geom::Size::new(30, 10),
        };
        assert_eq!(state.images.get(&key), Some(&Entry::Pending));
        let ready = |image| Msg::ImageReady {
            path: "ada.png".into(),
            mtime: Some(7),
            size: Size { w: 30, h: 10 },
            image: Computed(image),
        };
        // a replay has no image: the placeholder stays
        update(&mut state, ready(None));
        assert_eq!(state.images.get(&key), Some(&Entry::Pending));
        update(&mut state, ready(Some(Err("corrupt".into()))));
        assert_eq!(
            state.images.get(&key),
            Some(&Entry::Failed("corrupt".into()))
        );
    }

    #[test]
    fn the_image_view() {
        let (mut state, _) = pets_probed();
        update(
            &mut state,
            Msg::Scroll {
                by: ScrollBy::Bottom,
            },
        );
        update(&mut state, Msg::FocusLink { dir: Dir::Next });
        assert_eq!(focused_dest(&state).as_deref(), Some("neumann.jpeg"));
        let cmds = update(&mut state, Msg::Follow);
        assert!(state.view.is_some());
        // 200×150 cells, cut to the 19 rows above the status bar
        assert_eq!(decodes(&cmds), [("neumann.jpeg", (26, 19), true)]);

        // Enter again hands it to the system's viewer
        assert_eq!(
            update(&mut state, Msg::Follow),
            [Cmd::OpenWithSystem("neumann.jpeg".into())]
        );
        assert!(state.view.is_some());
        // q and Esc close the view, not ada
        update(&mut state, Msg::Quit);
        assert!(state.view.is_none() && !state.quit);

        // a resize keeps it open and fits it again; any other intent closes it and goes ahead
        update(&mut state, Msg::Follow);
        let cmds = update(
            &mut state,
            Msg::Resize {
                size: Size { w: 80, h: 41 },
            },
        );
        assert!(state.view.is_some());
        assert_eq!(decodes(&cmds), [("neumann.jpeg", (54, 40), true)]);
        let scroll = state.scroll;
        update(&mut state, Msg::Scroll { by: ScrollBy::Top });
        assert!(state.view.is_none());
        assert!(state.scroll < scroll);

        // a click closes it too, and follows nothing behind it
        update(&mut state, Msg::Follow);
        let scroll = state.scroll;
        update(&mut state, Msg::Click { col: 0, row: 0 });
        assert!(state.view.is_none() && state.nav.is_none());
        assert_eq!(state.scroll, scroll);
    }

    /// A popup over the image view holds its kitty image back, as it does a document's: painted
    /// under the popup, the image's one transmission was lost, and once the popup closed or no
    /// longer fit, the placeholders named an image the terminal never had (IMG-011).
    #[test]
    fn a_popup_over_the_image_view_holds_its_kitty_image_back() {
        use crate::grid::Grid;
        use crate::images::{Encoder, ImageKey, Proto};

        let (mut state, _) = pets_probed();
        update(
            &mut state,
            Msg::Scroll {
                by: ScrollBy::Bottom,
            },
        );
        update(&mut state, Msg::FocusLink { dir: Dir::Next });
        update(&mut state, Msg::Follow);
        let key = state.view_key().expect("the image view");
        let png = crate::images::tests::png("popup-view", 40, 60);
        let encoder = Encoder::new(Proto::Kitty, crate::geom::Size::new(10, 20));
        let image = crate::images::encode(
            &encoder,
            &ImageKey {
                path: png,
                ..key.clone()
            },
        )
        .expect("encoded");
        state.images.insert(key, Ok(image));

        let area = crate::geom::Rect::new(0, 0, state.size.w, state.size.h);
        let sends = |state: &State| {
            let mut grid = Grid::empty(area);
            crate::ui::view(state, &mut grid);
            let cells = (0..area.height).flat_map(|y| (0..area.width).map(move |x| (x, y)));
            let shown: Vec<_> = cells
                .filter(|&at| grid[at].is_image() || grid[at].placed().is_some())
                .map(|at| grid.symbol(at).starts_with("\x1b_G"))
                .collect();
            (shown.len(), shown.contains(&true))
        };
        // the help is open over the view (a document read as the view opens can find it so)
        state.help = Some(0);
        assert_eq!(sends(&state), (0, false), "no image under the popup");
        state.help = None;
        let (cells, sent) = sends(&state);
        assert!(
            cells > 0 && sent,
            "the first frame after it sends the image"
        );
    }

    #[test]
    fn without_graphics_images_are_text_and_open_externally() {
        let (mut state, cmds) = pets(false);
        assert!(cmds.is_empty(), "no headers to read");
        assert!(state.doc.as_ref().unwrap().layout.images.is_empty());
        update(
            &mut state,
            Msg::Scroll {
                by: ScrollBy::Bottom,
            },
        );
        update(&mut state, Msg::FocusLink { dir: Dir::Next });
        assert_eq!(
            update(&mut state, Msg::Follow),
            [Cmd::OpenWithSystem("neumann.jpeg".into())]
        );
        assert!(state.view.is_none());
    }

    /// The probe answers after the first paint (O-06), often after the document's links are
    /// resolved: its headers are read then, once.
    #[test]
    fn graphics_after_the_links_read_the_headers_then() {
        let (mut state, cmds) = pets(false);
        assert!(cmds.is_empty());
        let graphics = Msg::Graphics {
            proto: Proto::Halfblocks,
            cell: Size { w: 10, h: 20 },
            wire: Wire::Stream,
            carry: Carry::No,
        };
        let cmds = update(&mut state, graphics.clone());
        assert_eq!(
            cmds,
            [Cmd::ProbeImages {
                doc_gen: state.generation,
                paths: vec!["ada.png".into(), "neumann.jpeg".into()]
            }]
        );
        assert!(update(&mut state, graphics).is_empty());
    }

    /// Until an image is measured, the images' fit changes no row: the probe's answer keeps the
    /// layout it finds, and the headers' sizes lay it out again.
    #[test]
    fn graphics_keep_the_layout_until_an_image_is_measured() {
        let (mut state, _) = pets(false);
        let rows = state.doc.as_ref().unwrap().layout.row_count();
        let graphics = Msg::Graphics {
            proto: Proto::Halfblocks,
            cell: Size { w: 10, h: 20 },
            wire: Wire::Stream,
            carry: Carry::No,
        };
        update(&mut state, graphics);
        let doc = state.doc.as_ref().unwrap();
        assert!(doc.prev.is_none(), "laid out again");
        assert_eq!(doc.layout.params, state.params());
        assert_eq!(doc.layout.row_count(), rows);
        let doc_gen = state.generation;
        let probes = vec![
            Probe::Image {
                w: 300,
                h: 200,
                mtime: Some(7),
            },
            Probe::Failed("gone".into()),
        ];
        update(&mut state, Msg::ImagesProbed { doc_gen, probes });
        let doc = state.doc.as_ref().unwrap();
        assert_eq!(doc.layout.images.len(), 1);
        assert!(doc.layout.row_count() > rows);
        // measured: a height-only resize lays out again, for the images' fit
        update(
            &mut state,
            Msg::Resize {
                size: Size { w: 80, h: 30 },
            },
        );
        assert!(state.doc.as_ref().unwrap().prev.is_some());
    }

    // --- files that aren't markdown ------------------------------------------------------------

    fn rust_file() -> String {
        (1..=80)
            .map(|i| format!("fn f{i}() {{ /* {} */ }}\n", "x".repeat(i % 7 * 20)))
            .collect()
    }

    #[test]
    fn a_code_file_is_one_highlighted_block_as_wide_as_the_terminal() {
        let mut state = loaded("", 140, 20);
        state.config.max_width = Some(60);
        let cmds = load_at(&mut state, "src/lib.rs", &rust_file());
        let doc = state.doc.as_ref().unwrap();
        assert_eq!(doc.filetype, FileType::Text { lang: Some("Rust") });
        assert_eq!(doc.layout.params.max_width, None, "code isn't prose");
        let width = |r| {
            doc.layout
                .spans(r)
                .map(|(_, s)| u32::from(s.width))
                .sum::<u32>()
        };
        let widest = (0..doc.layout.row_count() as usize).map(width).max();
        assert!(widest.unwrap() > 60, "{widest:?}");
        let langs: Vec<&str> = cmds
            .iter()
            .filter_map(|c| match c {
                Cmd::Highlight(job) => Some(&*job.lang),
                _ => None,
            })
            .collect();
        assert_eq!(langs, ["Rust"]);
        assert!(cmds.iter().any(|c| matches!(c, Cmd::RunGit { .. })));

        // the source lines are the file's own, for the gutter, `e` and `--line`
        update(
            &mut state,
            Msg::Scroll {
                by: ScrollBy::Rows(30),
            },
        );
        let line = top_line(&state);
        assert!(line > 1);
        assert_eq!(
            update(&mut state, Msg::Edit),
            [Cmd::SpawnEditor {
                file: "src/lib.rs".into(),
                line
            }]
        );
    }

    #[test]
    fn hash_numbers_the_lines_of_the_kind_of_file_shown() {
        let md = "# A\n\ntext\n";
        let mut state = loaded(md, 80, 20);
        let numbers = |s: &State| s.doc.as_ref().unwrap().layout.numbers;
        load_at(&mut state, "src/lib.rs", &rust_file());
        assert_eq!(numbers(&state), 0);

        update(&mut state, Msg::ToggleLineNumbers);
        assert_eq!(state.line_numbers, LineNumbers::Code);
        assert_eq!(state.status.as_deref(), Some("line numbers: code files"));
        assert_eq!(numbers(&state), 3, "80 lines: two digits and a space");

        // markdown isn't numbered in this mode; `#` numbers it too, then only code again
        load_at(&mut state, "a.md", md);
        assert_eq!(numbers(&state), 0);
        update(&mut state, Msg::ToggleLineNumbers);
        assert_eq!(state.line_numbers, LineNumbers::All);
        assert_eq!(numbers(&state), 2);
        update(&mut state, Msg::ToggleLineNumbers);
        assert_eq!(state.line_numbers, LineNumbers::Code);
        assert_eq!(numbers(&state), 0);

        // the cached code file comes back numbered, and `#` there turns them off
        load_at(&mut state, "src/lib.rs", &rust_file());
        assert_eq!(numbers(&state), 3);
        update(&mut state, Msg::ToggleLineNumbers);
        assert_eq!(state.line_numbers, LineNumbers::Off);
        assert_eq!(numbers(&state), 0);
    }

    #[test]
    fn links_to_code_open_in_ada_at_a_line() {
        let mut state = loaded("", 80, 20);
        let md = "# A\n\nsee [lib](src/lib.rs#L40) and [the pdf](x.pdf)\n";
        let cmds = load_at(&mut state, "a.md", md);
        let doc_gen = state.generation;
        assert!(cmds.iter().any(|c| matches!(c, Cmd::ResolveLinks { .. })));
        let resolved = ["src/lib.rs", "x.pdf"]
            .map(|p| Resolved::Found(p.into()))
            .to_vec();
        update(&mut state, links_in(doc_gen, resolved));
        let links = &state.doc.as_ref().unwrap().links;
        assert!(matches!(&links[0], LinkState::Doc { frag: Some(f), .. } if f == "L40"));
        assert_eq!(links[1], LinkState::File("x.pdf".into()));

        update(&mut state, Msg::FocusLink { dir: Dir::Next });
        assert_eq!(
            only_load(&update(&mut state, Msg::Follow)),
            Some("src/lib.rs")
        );
        load_at(&mut state, "src/lib.rs", &rust_file());
        assert_eq!(path(&state), "src/lib.rs");
        // the line it's to, 7 rows down (FEAT-036)
        let layout = &state.doc.as_ref().unwrap().layout;
        assert_eq!(layout.row_for_line(40), Some(state.scroll + 7));
        assert_eq!(state.landed, Some(LineRange::line(40)));
        assert_eq!(state.status, None);
    }

    #[test]
    fn a_missing_line_says_so() {
        assert_eq!(nav::line_frag("L12-L20"), Some(12));
        assert_eq!(nav::line_frag("L0"), None);
        assert_eq!(nav::line_frag("Lists"), None);
        let mut state = loaded("", 80, 20);
        load_at(&mut state, "a.md", "[far](b.rs#L999)\n");
        let doc_gen = state.generation;
        let resolved = vec![Resolved::Found("b.rs".into())];
        update(&mut state, links_in(doc_gen, resolved));
        update(&mut state, Msg::FocusLink { dir: Dir::Next });
        update(&mut state, Msg::Follow);
        load_at(&mut state, "b.rs", &rust_file());
        assert_eq!(path(&state), "b.rs");
        assert_eq!(
            (state.scroll, state.status.as_deref()),
            (0, Some("no line 999"))
        );
    }

    #[test]
    fn an_image_file_fills_the_screen() {
        let mut state = loaded("", 80, 20);
        update(
            &mut state,
            Msg::Graphics {
                proto: Proto::Halfblocks,
                cell: Size { w: 10, h: 20 },
                wire: Wire::Stream,
                carry: Carry::No,
            },
        );
        let cmds = load_at(&mut state, "pics/cat.png", "");
        let doc_gen = state.generation;
        assert_eq!(state.doc.as_ref().unwrap().filetype, FileType::Image);
        assert!(!cmds.iter().any(|c| matches!(c, Cmd::RunGit { .. })));
        assert!(cmds.contains(&Cmd::ResolveLinks {
            doc_gen,
            from: None,
            targets: vec![("pics/cat.png".into(), LocalTarget::Path("cat.png".into()))],
            commit: None,
        }));
        let resolved = vec![Resolved::Found("pics/cat.png".into())];
        let cmds = update(&mut state, links_in(doc_gen, resolved));
        assert_eq!(
            cmds,
            [Cmd::ProbeImages {
                doc_gen,
                paths: vec!["pics/cat.png".into()]
            }]
        );
        let probes = vec![Probe::Image {
            w: 4000,
            h: 4000,
            mtime: Some(1),
        }];
        update(&mut state, Msg::ImagesProbed { doc_gen, probes });
        let slot = state.doc.as_ref().unwrap().layout.images[0];
        // 19 rows for the document, one of them the caption
        assert_eq!(slot.size.height, 18);
        update(&mut state, Msg::Edit);
        assert_eq!(state.status.as_deref(), Some("an image can't be edited"));
    }

    /// `ada-hex`'s view, or what says that it isn't installed: the file's either way.
    #[test]
    fn a_binary_file_loads_as_a_view() {
        let dir = std::env::temp_dir().join(format!("ada-binary-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("blob.rs");
        std::fs::write(&path, b"ELF\0\0\x01").unwrap();
        let load = |forced| {
            let resolver = &crate::links::BuiltinResolver;
            match load_doc(path.clone().into(), None, resolver, forced).msg {
                Msg::DocLoaded { text, .. } => text,
                other => panic!("{other:?}"),
            }
        };
        let text = load(None);
        assert!(text.contains("blob.rs"), "{text:?}");
        assert_eq!(FileType::read_as(None, &path, &text), FileType::VIEW);
        // unless `-l` names its type
        let forced = FileType::named("txt");
        assert_eq!(*load(forced), *"ELF\0\0\x01");
        assert_eq!(FileType::read_as(forced, &path, &text), forced.unwrap());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// A state showing the view of the file `cert.der`, `len` bytes after its first item.
    fn viewing(len: usize, size: Size) -> State {
        // SEQUENCE { INTEGER 5, OCTET STRING of `len` bytes }
        let mut der = vec![0x30, 0x82, 0, 0, 2, 1, 5, 4, 0x82, 0, 0];
        der.resize(11 + len, 0xff);
        der[2..4].copy_from_slice(&(7 + len as u16).to_be_bytes());
        der[9..11].copy_from_slice(&(len as u16).to_be_bytes());
        let mut state = State::new(Theme::builtin(), Config::default());
        update(&mut state, Msg::Init { size });
        update(
            &mut state,
            Msg::DocLoaded {
                path: "cert.der".into(),
                mtime: Some(1),
                text: crate::hexview::tests::view_of("cert.der", &der).into(),
                vault: crate::doc::Vault::None,
                embeds: Default::default(),
                doc: Computed(None),
            },
        );
        state
    }

    #[test]
    fn a_views_links_mark_an_items_bytes() {
        use crate::theme::StyleKey;
        let mut state = viewing(20, Size { w: 100, h: 30 });
        let doc = state.doc.as_ref().unwrap();
        assert!(doc.is_view() && !doc.is_source() && doc.git_cmd().is_none());
        // the INTEGER's line, whose bytes are on screen: marked where they are
        for _ in 0..2 {
            update(&mut state, Msg::FocusLink { dir: Dir::Next });
        }
        assert_eq!(state.focus_text().as_deref(), Some("bytes 4–6"));
        assert!(update(&mut state, Msg::Follow).is_empty());
        assert_eq!((state.scroll, state.focus.is_some()), (0, true));
        let mut grid = crate::grid::Grid::empty(crate::geom::Rect::new(0, 0, 100, 30));
        crate::ui::view(&state, &mut grid);
        // the bytes' first line is the view's ninth
        let layout = &state.doc.as_ref().unwrap().layout;
        let row = layout.row_for_line(9).unwrap();
        let (y, x) = (row as u16, layout.reader().read(row).seg().unwrap().col);
        let bg = |key| state.theme.style(key).bg.unwrap();
        let (around, content) = (bg(StyleKey::Selection), bg(StyleKey::Landed));
        // byte 4 is the fifth of the digits, from column 10 on, and of the characters, from 60 on
        let at = |col: u16| grid[(x as u16 + col, y)].bg();
        assert_eq!(
            [22, 25, 26, 28, 29].map(at),
            [around, around, around, content, content]
        );
        assert_eq!([64, 65, 66].map(at), [around, around, content]);
        assert!(
            ![21, 31, 63, 67]
                .map(at)
                .iter()
                .any(|&c| c == around || c == content)
        );
        // until the next key
        let by = ScrollBy::Rows(1);
        update(&mut state, Msg::Scroll { by });
        assert_eq!(state.landed_bytes, None);
    }

    #[test]
    fn a_view_far_from_its_bytes_jumps_there_and_back() {
        // seven rows, all above the bytes
        let mut state = viewing(4000, Size { w: 100, h: 8 });
        update(&mut state, Msg::FocusLink { dir: Dir::Next });
        update(&mut state, Msg::Follow);
        assert_eq!(
            state.landed_bytes.map(|b| (b.start, b.header)),
            Some((0, 4))
        );
        assert!(state.scroll > 0 && state.visible(8));
        update(&mut state, Msg::Back);
        assert_eq!((state.scroll, state.landed_bytes), (0, None));
        // from the last item that starts, back to its line in the tree
        let by = ScrollBy::Bottom;
        update(&mut state, Msg::Scroll { by });
        update(&mut state, Msg::FocusLink { dir: Dir::Prev });
        assert_eq!(state.focus_text().as_deref(), Some("its item"));
        let from = state.scroll;
        update(&mut state, Msg::Follow);
        let line = state.landed.unwrap().start as usize;
        let doc = state.doc.as_ref().unwrap();
        let shown = doc.doc.code_blocks()[0].lines().nth(line - 1).unwrap();
        assert!(shown.contains("OCTET STRING"), "{shown}");
        update(&mut state, Msg::Back);
        assert_eq!(state.scroll, from);
    }

    /// ACT-027: an item marked, then its file replaced by a shorter one.
    #[test]
    fn a_reload_takes_an_items_mark_away() {
        let size = Size { w: 100, h: 30 };
        let mut state = viewing(20, size);
        update(&mut state, Msg::FocusLink { dir: Dir::Next });
        update(&mut state, Msg::Follow);
        let loaded = |of: &State, mtime| Msg::DocLoaded {
            path: "cert.der".into(),
            mtime: Some(mtime),
            text: of.doc.as_ref().unwrap().text.clone(),
            vault: crate::doc::Vault::None,
            embeds: Default::default(),
            doc: Computed(None),
        };
        let changed = |mtime| Msg::FileChanged {
            path: "cert.der".into(),
            mtime: Some(mtime),
        };
        // written again as it was, it stays
        assert!(only_load(&update(&mut state, changed(2))).is_some());
        let same = loaded(&state, 2);
        update(&mut state, same);
        assert!(state.landed_bytes.is_some());
        assert!(only_load(&update(&mut state, changed(3))).is_some());
        assert!(state.landed_bytes.is_some());
        update(&mut state, loaded(&viewing(2, size), 3));
        assert_eq!(state.landed_bytes, None);
    }

    /// ACT-027: `y` on an item, and on the byte it starts at, copies its bytes.
    #[test]
    fn a_views_item_is_copied_as_hex() {
        let mut state = viewing(20, Size { w: 100, h: 30 });
        let mut copied = |dir, times| {
            for _ in 0..times {
                update(&mut state, Msg::FocusLink { dir });
            }
            match &update(&mut state, Msg::Yank)[..] {
                [Cmd::Osc52(text)] => (text.clone(), state.status.take().unwrap()),
                cmds => panic!("{cmds:?}"),
            }
        };
        let integer = ("02 01 05".to_owned(), "copied bytes 4–6 as hex".to_owned());
        assert_eq!(copied(Dir::Next, 2), integer);
        // over the rows' gaps and ends
        let string = format!("04 82 00 14{}", " ff".repeat(20));
        let status = "copied bytes 7–30 as hex".to_owned();
        assert_eq!(copied(Dir::Next, 1), (string, status));
        // the bytes that start the SEQUENCE and the INTEGER
        assert_eq!(copied(Dir::Next, 2), integer);

        // one longer than a copy may be is cut after a byte
        let mut state = viewing(30_000, Size { w: 100, h: 30 });
        update(&mut state, Msg::FocusLink { dir: Dir::Next });
        let cmds = update(&mut state, Msg::Yank);
        let [Cmd::Osc52(text)] = &cmds[..] else {
            panic!("{cmds:?}");
        };
        let bytes = text.split(' ').count();
        assert!(text.len() <= crate::select::MAX_COPY && text.split(' ').all(|b| b.len() == 2));
        let status = format!("copied bytes 0–30010 as hex, cut to {bytes} bytes");
        assert_eq!(state.status, Some(status));
    }

    #[test]
    fn a_views_outline_is_its_tree() {
        let mut state = viewing(20, Size { w: 100, h: 30 });
        update(&mut state, Msg::OpenOutline);
        let entries = state.outline_entries();
        let entries: Vec<_> = entries.iter().map(|e| (e.level, &*e.text)).collect();
        assert_eq!(entries[0], (1, "SEQUENCE  2 items"));
        assert_eq!(entries[1], (2, "INTEGER  5"));
        assert_eq!((entries.len(), entries[3]), (4, (1, "Bytes")));
        update(&mut state, Msg::OutlineClose);
        // `l`: the tree's links, each with the bytes it leads to, not the bytes' own
        update(&mut state, Msg::OpenLinks);
        let entries = state.outline_entries();
        let entries: Vec<_> = (entries.iter())
            .map(|e| (&*e.text, e.dest.as_deref().unwrap()))
            .collect();
        assert_eq!(entries[1], ("INTEGER  5", "bytes 4–6"));
        assert_eq!(entries.len(), 3);
    }

    /// Sixteen bytes a line fit in 80 columns, with the line numbers on too.
    #[test]
    fn a_views_lines_have_no_numbers_and_fit() {
        let mut state = viewing(4000, Size { w: 80, h: 30 });
        update(&mut state, Msg::ToggleLineNumbers);
        assert_ne!(state.line_numbers, LineNumbers::Off);
        let layout = &state.doc.as_ref().unwrap().layout;
        assert_eq!(layout.numbers, 0);
        // the bytes' lines, the first the view's ninth, take a row each
        let lines = state.doc.as_ref().unwrap().doc.line_count();
        let first = layout.row_for_line(9).unwrap();
        assert_eq!(layout.row_count() - first, lines - 8);
    }

    #[test]
    fn a_view_is_read_again_whole_and_edited_at_its_top() {
        let mut state = viewing(4000, Size { w: 100, h: 12 });
        assert!(!state.doc.as_ref().unwrap().grows(None));
        let by = ScrollBy::Bottom;
        update(&mut state, Msg::Scroll { by });
        let cmds = update(&mut state, Msg::Edit);
        assert!(
            matches!(&cmds[..], [Cmd::SpawnEditor { line: 1, .. }]),
            "{cmds:?}"
        );
    }
}
