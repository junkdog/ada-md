//! What a file holds, and so how ada shows it: markdown it renders, an image it shows, and code
//! or other text it shows whole, as one highlighted block (see [`doc::file`]).

use std::borrow::Cow;
use std::path::Path;

use crate::doc::{self, Dialect, Doc, Embeds};
use crate::highlight;
use crate::layout::{LayoutParams, LineNumbers};
use crate::text::Text;
use crate::{links, sniff, xml};

/// The language of a header named `name` by its `text`: C, C++, Objective-C or Objective-C++
/// for a `.h` (X-134; bat's set names every `.h` Objective-C); a C or a C++ CMake template for
/// a `.h` header's (`config.h.in`, `x.h.cmake`, X-140); `None` for any other name. As bat, a
/// suffix it ignores comes off first where the name is neither (`x.h.orig`, X-145).
pub(crate) fn header_by_text(name: &str, text: &str) -> Option<ada_parse::Lang> {
    use ada_parse::Lang;
    if Lang::is_header(name) {
        return Some(Lang::for_header(text.as_bytes()));
    }
    if Lang::header_template(name).is_some() {
        let (stem, _) = name.rsplit_once('.')?;
        return Lang::is_header(stem).then(|| Lang::for_header_template(text.as_bytes()));
    }
    header_by_text(Lang::strip_ignored_suffix(name)?, text)
}

/// The language of an assembly file at `path` by its `text` (X-171): x86's or ARM's for a
/// `.s`, `.S` or `.asm` (bat's set names `.s` ARM's, though most are GAS's x86-64), where the
/// text doesn't say its directory's (`arch/x86/`, X-180), else its name's; a `.i` 68k's where
/// its text says, else `None` ([`ada_parse::Lang::for_include`], X-186); `None` for any other
/// name. As bat, a suffix it ignores comes off first where the name is neither.
pub(crate) fn assembly_by_text(path: &Path, text: &str) -> Option<ada_parse::Lang> {
    use ada_parse::Lang;
    fn by_name(name: &str) -> Option<Lang> {
        Lang::assembly_by_text(name).or_else(|| by_name(Lang::strip_ignored_suffix(name)?))
    }
    let file = path.file_name()?.to_str()?;
    if Lang::is_include(file) {
        // the Amiga's and the Atari ST's includes 68k's by their text, SWIG's and `gcc -E`'s
        // `.i` plain (X-186)
        return Lang::for_include(text.as_bytes());
    }
    let name = by_name(file)?;
    let dir = path.to_str().and_then(Lang::assembly_by_dir);
    Some(Lang::for_assembly(text.as_bytes(), dir.unwrap_or(name)))
}

/// The language of the script at `path` by the `#!` line its `text` starts with, where its name
/// only looks like an extension (HL-022, [`goes_by_its_script`]): the set names `build` NAnt's and
/// `env` dotenv's, and a `.cgi` Ruby's. `None` for any other name, or without a `#!` line that
/// names a language.
pub(crate) fn script_by_text(path: &Path, text: &str) -> Option<&'static str> {
    let named = goes_by_its_script(path.file_name()?.to_str()?);
    (named && text.starts_with("#!"))
        .then(|| sniff::script(text.lines().next()?))
        .flatten()
}

/// Whether a file named `name` is of its `#!` line's language before its name's: one without a
/// dot, or a `.cgi`.
pub(crate) fn goes_by_its_script(name: &str) -> bool {
    (name.rsplit_once('.')).is_none_or(|(_, ext)| ext.eq_ignore_ascii_case("cgi"))
}

/// The language of the `.inc` at `path` by its `text`, where that isn't assembly
/// ([`sniff::sniff_include`], HL-022); `None` for assembly, which [`assembly_by_text`] reads, and
/// for any other name. As bat, a suffix it ignores comes off first.
fn include_by_text(path: &Path, text: &str) -> Option<ada_parse::Lang> {
    use ada_parse::Lang;
    let mut name = path.file_name()?.to_str()?;
    while !is_inc(name) {
        name = Lang::strip_ignored_suffix(name)?;
    }
    // NASM's preprocessor decides x86's by itself
    let votes = Lang::assembly_votes(text.as_bytes())?;
    let by_dir = path.to_str().and_then(Lang::assembly_by_dir);
    sniff::sniff_include(text, votes != [0; 7] || by_dir.is_some())
}

/// Whether `name` is a `.inc`'s that bat's set takes for assembly: not a makefile's part
/// (`Makefile.inc`).
pub(crate) fn is_inc(name: &str) -> bool {
    let inc = name.rsplit_once('.');
    inc.is_some_and(|(_, ext)| ext.eq_ignore_ascii_case("inc"))
        && ada_parse::Lang::assembly_by_text(name).is_some()
}

/// The type of the `.conf` or `.config` at `path` by its `text`, where neither its name nor its
/// directories say (HL-022): a configuration format's its lines show ([`sniff::sniff_conf`]), else
/// plain. `None` for any other name. As bat, a suffix it ignores comes off first
/// (`x.conf.dpkg-dist`).
pub(crate) fn conf_by_text(path: &Path, text: &str) -> Option<FileType> {
    use ada_parse::Lang;
    let is_config = |name: &str| {
        (name.rsplit_once('.'))
            .is_some_and(|(stem, ext)| !stem.is_empty() && ext.eq_ignore_ascii_case("config"))
    };
    let mut name = path.file_name()?.to_str()?;
    while !Lang::is_conf(name) && !is_config(name) {
        name = Lang::strip_ignored_suffix(name)?;
    }
    if highlight::file_language(&path.with_file_name(name)).is_some() {
        return None;
    }
    let lang = sniff::sniff_conf(text);
    Some(FileType::Text { lang })
}

/// Text files no syntax claims, shown plain rather than handed to the system's opener. A `.conf`
/// is asked by its text first ([`conf_by_text`]).
const PLAIN: &[&str] = &["txt", "text", "log", "out", "conf", "cfg", "env", "list"];

/// Mermaid files, by extension or as `-l` names them: drawn like a mermaid block (ADR-35).
const MERMAID: &[&str] = &["mmd", "mermaid"];

/// The views `-l` names (ACT-006).
const VIEWS: &[(&str, FileType)] = &[
    ("asn1", FileType::ASN1),
    ("der", FileType::ASN1),
    ("pem", FileType::ASN1),
    ("cbor", FileType::CBOR),
    ("cose", FileType::CBOR),
    ("cwt", FileType::CWT),
    ("hex", FileType::HEX),
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FileType {
    Markdown,
    Image,
    /// Code in a language, as a syntax names it (`Rust`, `TOML`), or plain text.
    Text {
        lang: Option<&'static str>,
    },
}

impl FileType {
    /// A mermaid file: one code block in mermaid, drawn when ada draws its kind.
    pub const MERMAID: FileType = FileType::Text {
        lang: Some(crate::diagram::LANG),
    };

    /// A man page as `man` shows it (X-188): its bold and underline, struck over or as escapes,
    /// read without them, the page highlighted as ada reads it.
    pub const MANPAGE: FileType = FileType::Text {
        lang: Some("Manpage"),
    };

    /// A diff ada colors itself (X-174): a git patch, unified, context or combined.
    pub const DIFF: FileType = FileType::Text { lang: Some("Diff") };

    /// Text in its own colors (FEAT-022): colored stdin that isn't a diff ada colors itself, or
    /// any text `-l ansi` names.
    pub const ANSI: FileType = FileType::Text {
        lang: Some(highlight::ANSI),
    };

    /// A file that isn't text, as `ada-hex` shows it ([`crate::hexview`], ACT-006).
    pub const VIEW: FileType = FileType::Text {
        lang: Some(crate::hexview::LANG),
    };

    /// What `-l asn1`, `-l cbor`, `-l cwt` and `-l hex` ask for: the file as a [`FileType::VIEW`]
    /// of that format, or of its bytes alone.
    const ASN1: FileType = FileType::Text {
        lang: Some("ASN.1"),
    };
    const CBOR: FileType = FileType::Text { lang: Some("CBOR") };
    const CWT: FileType = FileType::Text { lang: Some("CWT") };
    const HEX: FileType = FileType::Text { lang: Some("Hex") };

    /// The format of the view `-l` asks for with this type, by `ada-hex`'s name of it; none for a
    /// type ada shows itself.
    pub fn view_format(self) -> Option<&'static str> {
        match self {
            FileType::ASN1 => Some("asn1"),
            FileType::CBOR => Some("cbor"),
            FileType::CWT => Some("cwt"),
            FileType::HEX => Some("hex"),
            _ => None,
        }
    }

    /// The type of the document `path`, holding `text`: a view, whatever the file's name says,
    /// unless `-l` names a type that isn't one; else the type `forced` by `-l`, or what the file
    /// holds.
    pub fn read_as(forced: Option<FileType>, path: &Path, text: &str) -> FileType {
        let as_view = forced.is_none_or(|t| t.view_format().is_some());
        match forced {
            _ if as_view && crate::hexview::is_view(text) => FileType::VIEW,
            Some(forced) => forced,
            None => FileType::of(path, text),
        }
    }

    /// The type of `text`, decoded from another document's (ACT-007): what it is told by, never
    /// markdown, which text is taken for by too little.
    pub fn of_decoded(text: &str) -> FileType {
        let lang = match sniff::sniff(text) {
            Some(FileType::Text { lang }) => lang,
            _ => None,
        };
        // a page is XML too, when all its tags close
        let html = ada_parse::Lang::Html.label();
        let is_xml = lang != Some(html) && xml::is_value(text);
        FileType::Text {
            lang: is_xml.then(|| ada_parse::Lang::Xml.label()).or(lang),
        }
    }

    /// What the path alone says, or `None` when only the contents can tell, as for stdin (`-`).
    pub fn by_path(path: &Path) -> Option<FileType> {
        if path.as_os_str() == "-" {
            return None;
        }
        if links::is_markdown(path) {
            return Some(FileType::Markdown);
        }
        // an SVG is text, which ada shows as it can't draw one; in a note it's an image all the same
        let is_svg = || {
            path.extension()
                .is_some_and(|e| e.eq_ignore_ascii_case("svg"))
        };
        if links::is_image(path) && !is_svg() {
            return Some(FileType::Image);
        }
        // cargo's config, named so before `config.toml` (X-179): TOML, which only its path tells
        // from a Git config of the same sections (`[alias]`, `[http]`)
        if path.file_name().is_some_and(|n| n == "config")
            && path
                .parent()
                .and_then(Path::file_name)
                .is_some_and(|d| d == ".cargo")
        {
            return Some(FileType::Text {
                lang: Some(ada_parse::Lang::Toml.label()),
            });
        }
        let ext = path.extension().and_then(|e| e.to_str());
        if ext.is_some_and(is_mermaid) {
            return Some(FileType::MERMAID);
        }
        let named = highlight::named_language(path);
        if let Some(Some(lang)) = named {
            // markdown that only its language's table names (`README.md.orig`, X-189) still renders
            return Some(if lang == "Markdown" {
                FileType::Markdown
            } else {
                FileType::Text { lang: Some(lang) }
            });
        }
        let plain = ext.is_some_and(|e| PLAIN.iter().any(|p| e.eq_ignore_ascii_case(p)));
        if plain {
            return Some(FileType::Text { lang: None });
        }
        if named.is_some() {
            return None;
        }
        // as bat: a name nothing claims, without a suffix it ignores (`README.md.orig`,
        // `notes.txt.bak`, `Makefile.in`, X-145)
        let name = path.file_name()?.to_str()?;
        let rest = ada_parse::Lang::strip_ignored_suffix(name)?;
        FileType::by_path(&path.with_file_name(rest))
    }

    /// What a file holds, by its path and then its contents. A script whose name has no dot, or is
    /// a `.cgi`, goes by its `#!` line before its name (`script_by_text`). Stdin and a file with no
    /// extension are [sniffed](sniff::sniff); a `.conf` or `.config` is asked which configuration
    /// format it has, where its path doesn't say ([`sniff::sniff_conf`]), a `.inc` whether it's
    /// assembly (`sniff::sniff_include`), and a file of an extension no syntax knows goes only by
    /// its first line. What none of these tells is plain text, kept line for line, but for a file
    /// with no extension and a line of a note's (`sniff::may_be_a_note`): `README`, `LICENSE` and
    /// the like are read as markdown, `/etc/services` isn't (HL-024). Colored stdin is asked,
    /// without its escapes, only what would drop its colors ([`sniff::sniff_colored`], PGR-014),
    /// and keeps them unless it reads surely as markdown (PGR-018) or as a diff whose colors say no
    /// more than its marks ([`highlight::keeps_own_colors`], FEAT-022). `man`'s text struck over
    /// itself (bold, underlined) without colors too (PGR-007); `man`'s page, in either form, is
    /// highlighted as a man page (X-188).
    pub fn of(path: &Path, text: &str) -> FileType {
        match is_stdin(path) {
            true => Typing::of(path, text).filetype,
            false => FileType::of_plain(path, text),
        }
    }

    /// [`FileType::of`] text that shows as it is.
    fn of_plain(path: &Path, text: &str) -> FileType {
        let name = path.file_name().and_then(|n| n.to_str());
        if let Some(lang) = script_by_text(path, text) {
            return FileType::Text { lang: Some(lang) };
        }
        if let Some(lang) = name
            .and_then(|n| header_by_text(n, text))
            .or_else(|| include_by_text(path, text))
            .or_else(|| assembly_by_text(path, text))
        {
            return FileType::Text {
                lang: Some(lang.label()),
            };
        }
        if let Some(t) = conf_by_text(path, text).or_else(|| FileType::by_path(path)) {
            return t;
        }
        let stdin = is_stdin(path);
        let guess = if stdin || path.extension().is_none() {
            sniff::sniff(text)
        } else {
            sniff::by_first_line(text)
        };
        match guess {
            Some(t) => t,
            None if !stdin && path.extension().is_none() && sniff::may_be_a_note(text) => {
                FileType::Markdown
            }
            None => FileType::Text { lang: None },
        }
    }

    /// The type `-l NAME` asks for: `md` or `markdown`, a plain-text name (`txt`, `text`),
    /// `mmd` or `mermaid`, or a syntax by its name or an extension (`Rust`, `rs`, `yaml`).
    pub fn named(name: &str) -> Option<FileType> {
        if name.eq_ignore_ascii_case("ansi") {
            return Some(FileType::ANSI);
        }
        if let Some((_, view)) = (VIEWS.iter()).find(|(n, _)| name.eq_ignore_ascii_case(n)) {
            return Some(*view);
        }
        if ["txt", "text", "plain"]
            .iter()
            .any(|p| name.eq_ignore_ascii_case(p))
        {
            return Some(FileType::Text { lang: None });
        }
        if is_mermaid(name) {
            return Some(FileType::MERMAID);
        }
        let syntax = highlight::find_syntax(name)?;
        Some(match syntax.label() {
            "Markdown" | "MultiMarkdown" => FileType::Markdown,
            "Plain Text" => FileType::Text { lang: None },
            lang => FileType::Text { lang: Some(lang) },
        })
    }

    /// Whether following a link to a file of this type opens it in ada. Images open in the
    /// full-screen view instead, and files of no known type, and SVGs, in the system's opener.
    pub fn opens_in_ada(path: &Path) -> bool {
        let by_path = FileType::by_path(path);
        !links::is_image(path)
            && matches!(by_path, Some(FileType::Markdown | FileType::Text { .. }))
    }

    /// The file `path`, holding `text`, as a document; markdown read in `dialect` (ADR-45).
    pub fn parse(&self, path: &Path, text: &str, dialect: Dialect) -> Doc {
        self.parse_with(path, text, dialect, &Embeds::default())
    }

    /// [`FileType::parse`], a note transcluding the notes its embeds name from `embeds`, as its
    /// load read them (OBS-007).
    pub fn parse_with(&self, path: &Path, text: &str, dialect: Dialect, embeds: &Embeds) -> Doc {
        self.parse_shared(path, &text.into(), dialect, embeds)
    }

    /// [`FileType::parse_with`] of `text`, which the document shares when the file shows as it is,
    /// rather than holding a copy: a whole file's block (FEAT-027), a note's runs (PAR-025).
    pub fn parse_shared(&self, path: &Path, text: &Text, dialect: Dialect, embeds: &Embeds) -> Doc {
        if *self == FileType::ANSI {
            return doc::file::colored_of(text);
        }
        if *self == FileType::VIEW {
            return crate::hexview::doc(text);
        }
        let shown = match self.shown_text(path, text) {
            Cow::Borrowed(_) => text.clone(),
            Cow::Owned(shown) => shown.into(),
        };
        match self {
            FileType::Markdown => doc::parse_with(&shown, dialect, path, embeds),
            FileType::Text { lang } => doc::file::code_of(shown, *lang),
            FileType::Image => {
                let name = path.file_name().unwrap_or_default().to_string_lossy();
                doc::file::image(&name)
            }
        }
    }

    /// [`FileType::parse_shared`] as far as line `lines` at least, and what is left to go on with: a
    /// note's first screen before the rest of it (PAR-027). `None` left, and all of it read, for any other
    /// file, a note with embeds, and one [`doc::parse_head`] can't stop in.
    pub fn parse_head(
        &self,
        path: &Path,
        text: &Text,
        dialect: Dialect,
        embeds: &Embeds,
        lines: u32,
    ) -> (Doc, Option<doc::Rest>) {
        if *self != FileType::Markdown || !embeds.is_empty() || is_stdin(path) {
            return (self.parse_shared(path, text, dialect, embeds), None);
        }
        doc::parse_head(text, dialect, lines)
    }

    /// The text `path`'s document of this type shows, of `text` as read: stdin without its
    /// escapes, unless it is in its own colors (FEAT-022), a man page without its characters
    /// struck over too (X-188); a file as it is.
    pub fn shown_text<'a>(&self, path: &Path, text: &'a str) -> Cow<'a, str> {
        if is_stdin(path) && *self == FileType::MANPAGE {
            highlight::ansi_shown(text)
        } else if is_stdin(path) && *self != FileType::ANSI {
            crate::stdin::strip(text)
        } else {
            Cow::Borrowed(text)
        }
    }

    /// Whether `path`'s document of this type is parsed from `text` as read, nothing dropped from
    /// it: else the places its IR holds aren't `text`'s, and a change to it can't be parsed alone.
    pub fn parses_as_read(&self, path: &Path, text: &str) -> bool {
        matches!(self.shown_text(path, text), Cow::Borrowed(_))
    }

    /// How a document of this type is laid out. Code isn't prose: it takes the terminal's
    /// whole width. An image takes the whole screen, but for its caption. Line numbers come out
    /// `Off` or not by whether the mode covers the file, and the same for every mode that does,
    /// so that toggling them for the other kind of file doesn't relayout this one.
    pub fn params(&self, mut params: LayoutParams) -> LayoutParams {
        let numbers = &mut params.line_numbers;
        match self {
            FileType::Markdown => {
                if *numbers < LineNumbers::All {
                    *numbers = LineNumbers::Off;
                }
            }
            FileType::Text { .. } => {
                params.max_width = None;
                *numbers = (*numbers).min(LineNumbers::Code);
                // `man` filled its page to the terminal's width (one column short of it), so
                // the viewer takes no columns of its own either, or every full line wraps (X-188)
                if *self == FileType::MANPAGE {
                    params.bare = true;
                }
                // a view's lines have no numbers in its file, and sixteen bytes of it fit in 80
                // columns without them (ACT-006)
                if *self == FileType::VIEW {
                    (params.bare, *numbers) = (true, LineNumbers::Off);
                }
            }
            FileType::Image => {
                *numbers = LineNumbers::Off;
                params.max_width = None;
                if let Some(fit) = &mut params.images {
                    fit.max_rows = fit.screen_rows.saturating_sub(1).max(1);
                }
            }
        }
        params
    }
}

/// How piped text was typed ([`FileType::of`]), kept to type it again as it grows by whole lines
/// without reading it all again (PGR-013): only the sniffers' sample, the first 8 KiB of the
/// text as it shows, and a git patch's first file decide its type, and colored text's colors,
/// [`highlight::OwnColors`], are read on from where they were.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Typing {
    filetype: FileType,
    /// The type of the text as it shows, without its escapes.
    plain: FileType,
    /// Whether it has escapes or characters struck over (`overstrike`), so is sniffed as it
    /// shows.
    escaped: bool,
    overstrike: bool,
    /// The bytes of the text as it shows.
    shown: usize,
    /// Whether colored text is surely a note ([`sniff::surely_markdown`]), so renders (PGR-018).
    note: bool,
    colors: highlight::OwnColors,
}

impl Typing {
    /// Piped `text`'s type, and how it was read. Colored text is only asked whether it's a diff,
    /// a man page or a note ([`sniff::sniff_colored`]), the types that drop its colors; any
    /// other is held as [`FileType::ANSI`] in `plain` (PGR-014).
    pub fn of(path: &Path, text: &str) -> Typing {
        let bytes = text.as_bytes();
        let overstrike = crate::stdin::has_overstrike(bytes);
        let escaped = overstrike || crate::stdin::has_escape(bytes);
        // as it shows: no escape, and no character struck over another
        let shown = match (escaped, overstrike) {
            (false, _) => Cow::Borrowed(text),
            (true, true) => highlight::ansi_shown(text),
            (true, false) => crate::stdin::strip(text),
        };
        let mut colors = highlight::OwnColors::default();
        if escaped {
            // its colors' diff lines are read after, once its type is known
            colors.read(text, false);
        }
        let plain = match colors.colored() && is_stdin(path) {
            true => sniff::sniff_colored(&shown).unwrap_or(FileType::ANSI),
            false => FileType::of_plain(path, &shown),
        };
        let note = escaped && plain == FileType::Markdown && sniff::surely_markdown(&shown);
        let mut typing = Typing {
            filetype: plain,
            plain,
            escaped,
            overstrike,
            shown: shown.len(),
            note,
            colors,
        };
        typing.read_colors(text);
        typing
    }

    pub fn filetype(&self) -> FileType {
        self.filetype
    }

    /// Whether `text`, the text typed so far with whole lines from `from` on after it, is still
    /// of its type; the lines are read as part of it. Read again whole where they may change
    /// it: while the sniffers' sample isn't full, once they bring the first escapes or
    /// characters struck over, or a file's `diff --git` to text that isn't a diff, which may
    /// make a log's commits a patch.
    pub fn grows(&mut self, path: &Path, text: &str, from: usize) -> bool {
        let more = &text.as_bytes()[from..];
        let overstrike = crate::stdin::has_overstrike(more);
        let escaped = overstrike || crate::stdin::has_escape(more);
        if self.shown <= sniff::SAMPLE
            || (escaped && !self.escaped)
            || (overstrike && !self.overstrike)
        {
            return self.again(path, text);
        }
        let more = &text[from..];
        let shown = match (self.escaped, self.overstrike) {
            (false, _) => Cow::Borrowed(more),
            (true, true) => highlight::ansi_shown(more),
            (true, false) => crate::stdin::strip(more),
        };
        if self.plain != FileType::DIFF && shown.lines().any(|l| l.starts_with("diff --")) {
            return self.again(path, text);
        }
        self.shown += shown.len();
        let was = self.filetype;
        self.read_colors(text);
        self.filetype == was
    }

    /// Type `text` whole again: whether it's of the same type.
    fn again(&mut self, path: &Path, text: &str) -> bool {
        let was = self.filetype;
        *self = Typing::of(path, text);
        self.filetype == was
    }

    /// Read on in colored text's colors: it keeps them but for a man page, a note, or a diff
    /// whose colors say no more than its marks ([`highlight::keeps_own_colors`]). Markdown with a
    /// sure sign renders, its escapes dropped (PGR-018): a terminal log pasted deep in it doesn't
    /// make it text, while `git log --graph --oneline`, a list to the sniffers, keeps its colors.
    fn read_colors(&mut self, text: &str) {
        if !self.escaped || self.plain == FileType::MANPAGE || self.note {
            return;
        }
        let diff = self.plain == FileType::DIFF;
        self.colors.read(text, diff);
        self.filetype = match self.colors.keeps(diff) {
            true => FileType::ANSI,
            false => self.plain,
        };
    }
}

/// What `-l` completes to: every name [`FileType::named`] takes for a language, an extension or
/// a file name of one word (`rs`, `yml`, `Makefile`), with the syntax it names. Names with
/// spaces or shell punctuation are left out; `-l` still takes them.
pub fn language_names() -> Vec<(String, &'static str)> {
    let mut names = vec![
        ("md".to_owned(), "Markdown"),
        ("txt".to_owned(), "Plain Text"),
        // text in the colors its escapes give it (FEAT-022)
        ("ansi".to_owned(), "ANSI"),
    ];
    names.extend(VIEWS.iter().filter_map(|&(name, view)| match view {
        FileType::Text { lang } => Some((name.to_owned(), lang?)),
        _ => None,
    }));
    names.extend(MERMAID.iter().map(|&m| (m.to_owned(), "Mermaid")));
    // bat's syntaxes, a line each: the name, then its extensions (ADR-43)
    for line in highlight::names::LIST.lines() {
        let mut fields = line.split('\t');
        let name = fields.next().unwrap_or_default();
        for ext in fields {
            let word = ext
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || "_+-.".contains(c));
            // the name must lead back to this syntax: an extension two of them claim goes to one
            let named = || match FileType::named(ext) {
                Some(FileType::Markdown) => name == "Markdown",
                Some(FileType::Text { lang }) => lang == Some(name),
                _ => false,
            };
            if word && !ext.starts_with('.') && named() {
                names.push((ext.to_owned(), name));
            }
        }
    }
    names.sort();
    names.dedup_by(|a, b| a.0 == b.0);
    names
}

/// Whether `path` is stdin's, `-`.
fn is_stdin(path: &Path) -> bool {
    path.as_os_str() == "-"
}

fn is_mermaid(name: &str) -> bool {
    MERMAID.iter().any(|m| name.eq_ignore_ascii_case(m))
}

/// How many bytes [`is_binary`] looks at.
pub const BINARY_SAMPLE: usize = 8192;

/// Whether `bytes` look like a binary file: a NUL among the first 8 KiB, as git and grep judge. By memchr, as every
/// start asks it: byte by byte it was 5% of the instructions of a small note's print.
pub fn is_binary(bytes: &[u8]) -> bool {
    memchr::memchr(0, &bytes[..bytes.len().min(BINARY_SAMPLE)]).is_some()
}

/// How many bytes [`image_ext`] looks at.
pub const IMAGE_MAGIC: usize = 8;

/// The extension of the image `bytes` start as, by its magic bytes: PNG's signature, a JPEG's
/// start of image or a GIF's header, the formats ada decodes. Stdin has no name to tell it by.
pub fn image_ext(bytes: &[u8]) -> Option<&'static str> {
    if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        Some("png")
    } else if bytes.starts_with(&[0xff, 0xd8, 0xff]) {
        Some("jpg")
    } else if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
        Some("gif")
    } else {
        None
    }
}

/// What the format of [`image_ext`]'s `ext` is called.
pub fn image_name(ext: &str) -> &'static str {
    match ext {
        "png" => "PNG",
        "gif" => "GIF",
        _ => "JPEG",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn by_path(path: &str) -> Option<FileType> {
        FileType::by_path(Path::new(path))
    }

    fn lang(lang: &'static str) -> Option<FileType> {
        Some(FileType::Text { lang: Some(lang) })
    }

    #[test]
    fn headers_by_their_text() {
        let of = |text: &str| FileType::of(Path::new("dir/a.h"), text);
        assert_eq!(of("int f(void);\n"), lang("C").unwrap());
        assert_eq!(of("namespace a { class B; }\n"), lang("C++").unwrap());
        assert_eq!(
            of("@interface A : NSObject\n@end\n"),
            lang("Objective-C").unwrap()
        );
        assert_eq!(
            of("@class A;\nclass B {};\n"),
            lang("Objective-C++").unwrap()
        );
        // by its name alone, bat's set's: Objective-C
        assert_eq!(by_path("a.h"), lang("Objective-C"));
        assert_eq!(by_path("a.m"), lang("Objective-C"));
        assert_eq!(by_path("a.mm"), lang("Objective-C++"));
        // a header's CMake template (X-140): `.h`'s C's or C++'s by its text, the others C++'s
        let tpl = |name: &str, text: &str| FileType::of(Path::new(name), text);
        assert_eq!(
            tpl("config.h.in", "#cmakedefine X\n"),
            lang("CMake C Header").unwrap()
        );
        assert_eq!(
            tpl("llvm-config.h.cmake", "#cmakedefine X\nnamespace a {}\n"),
            lang("CMake C++ Header").unwrap()
        );
        assert_eq!(
            tpl("version.hpp.in", "#define V @V@\n"),
            lang("CMake C++ Header").unwrap()
        );
        assert_eq!(by_path("config.h.in"), lang("CMake C Header"));
        // a C source's template is C's (X-144), its text not asked
        assert_eq!(
            tpl("x.c.in", "namespace a {}\n"),
            lang("CMake C Header").unwrap()
        );
        // a suffix bat ignores off, then the text (X-145)
        assert_eq!(of("int f(void);\n"), tpl("a.h.orig", "int f(void);\n"));
        assert_eq!(
            tpl("a.h~", "namespace a { class B; }\n"),
            lang("C++").unwrap()
        );
        assert_eq!(
            tpl("config.h.in.bak", "#cmakedefine X\nnamespace a {}\n"),
            lang("CMake C++ Header").unwrap()
        );
    }

    /// An assembly file's architecture by its text (X-171), where that doesn't say its
    /// directory's, else its name's (X-180).
    #[test]
    fn assembly_by_its_text_then_its_directory() {
        let of = |path: &str, text: &str| FileType::of(Path::new(path), text);
        let (x86, arm) = (lang("x86_64 Assembly"), lang("ARM Assembly"));
        assert_eq!(Some(of("a.S", "\tmovq\t%rax, %rbx\n")), x86);
        assert_eq!(Some(of("a.asm", "\tldr\tx0, [x1]\n")), arm);
        let none = "#include <sysdep.h>\nENTRY (f)\n";
        assert_eq!(Some(of("a.S", none)), arm);
        assert_eq!(Some(of("sysdeps/x86_64/a.S", none)), x86);
        assert_eq!(Some(of("src/arm/64/a.asm", none)), arm);
        assert_eq!(Some(of("arch/x86/a.S.orig", none)), x86);
        // the file's own name is no directory
        assert_eq!(ada_parse::Lang::assembly_by_dir("x86"), None);
        // a `.i` 68k's where its text says, else plain: SWIG's, `gcc -E`'s (X-186)
        let m68k = lang("68k Assembly");
        assert_eq!(
            Some(of("exec/types.i", "\tSTRUCTURE\tLN,0\n\tLABEL\tLN_SIZE\n")),
            m68k
        );
        assert_eq!(Some(of("exec_lib.i", "_LVOOpen\tEQU\t-30\n")), m68k);
        let plain = Some(FileType::Text { lang: None });
        assert_eq!(
            Some(of("example.i", "%module example\n%include \"x.h\"\n")),
            plain
        );
        assert_eq!(Some(of("a.i", "# 1 \"a.c\"\nextern int f(void);\n")), plain);
    }

    /// A name with a suffix bat ignores is named by the rest, as bat names it, and the rest
    /// renders or shows as it would (X-145).
    #[test]
    fn suffixes_bat_ignores() {
        assert_eq!(by_path("Config.cmake.in"), lang("CMake"));
        assert_eq!(by_path("FooConfig.cmake.in"), lang("CMake"));
        assert_eq!(by_path("CMakeLists.txt.in"), lang("CMake"));
        assert_eq!(by_path("Makefile.in"), lang("Makefile"));
        assert_eq!(by_path("GNUmakefile.in"), lang("Makefile"));
        assert_eq!(by_path("setup.py.in"), lang("Python"));
        assert_eq!(by_path("x.py.in.bak"), lang("Python"));
        assert_eq!(by_path("main.rs.orig"), lang("Rust"));
        assert_eq!(by_path("app.conf.dpkg-dist"), by_path("app.conf"));
        assert_eq!(by_path("x.pl.rpmnew"), lang("Perl"));
        assert_eq!(by_path("README.md.orig"), Some(FileType::Markdown));
        assert_eq!(
            by_path("notes.txt.bak"),
            Some(FileType::Text { lang: None })
        );
        assert_eq!(by_path("pic.png~"), Some(FileType::Image));
        assert_eq!(by_path("x.in"), None);
        assert_eq!(by_path(".in"), None);
        assert_eq!(by_path("x.IN"), None);
        // the set's whole names first: `Makefile.in` is Makefile's own, `known_hosts.old`
        // Known Hosts'
        assert_eq!(by_path("known_hosts.old"), lang("Known Hosts"));
        // another language's `configure_file` template named for CMake: the language
        // (X-144), where ada lexes it
        assert_eq!(by_path("SDLEntryTestActivity.java.cmake"), lang("Java"));
        assert_eq!(by_path("AndroidManifest.xml.cmake"), lang("XML"));
        assert_eq!(
            by_path("prefix.sh.cmake"),
            lang("Bourne Again Shell (bash)")
        );
        assert_eq!(by_path("local.properties.cmake"), lang("Java Properties"));
        // pkg-config's templates pkg-config's (X-146)
        assert_eq!(by_path("protobuf.pc.cmake"), lang("pkg-config"));
        assert_eq!(by_path("zlib.pc.in"), lang("pkg-config"));
        assert_eq!(by_path("zlib.pc"), lang("pkg-config"));
        // Fish's since X-210
        assert_eq!(by_path("prefix.sh.fish.cmake"), lang("Fish"));
        assert_eq!(by_path("conda.fish.in"), lang("Fish"));
        assert_eq!(by_path("arm.toolchain.cmake"), lang("CMake"));
        assert_eq!(by_path("lists.in.cmake"), lang("CMake"));
        assert_eq!(by_path("x.cmake.cmake"), lang("CMake"));
        assert_eq!(by_path("foo.pc.cmake.in"), lang("pkg-config"));
        assert_eq!(by_path("foo.java.cmake.in"), lang("Java"));
    }

    #[test]
    fn by_name_and_extension() {
        assert_eq!(by_path("-"), None);
        assert_eq!(by_path("notes/a.MD"), Some(FileType::Markdown));
        assert_eq!(by_path("pic.jpeg"), Some(FileType::Image));
        // text opened by its name, but an image where a note links to it
        for svg in ["pic.svg", "a/PIC.SVG"] {
            assert_eq!(by_path(svg), lang("XML"));
            assert!(!FileType::opens_in_ada(Path::new(svg)));
        }
        assert_eq!(by_path("src/main.rs"), lang("Rust"));
        assert_eq!(by_path("Cargo.toml"), lang("TOML"));
        assert_eq!(by_path("Cargo.lock"), lang("TOML"));
        assert_eq!(by_path("a/Makefile"), lang("Makefile"));
        assert_eq!(by_path(".zshrc"), lang("Bourne Again Shell (bash)"));
        assert_eq!(by_path("App.kt"), lang("Kotlin"));
        assert_eq!(by_path("ci.yml"), lang("YAML"));
        assert_eq!(by_path("notes.txt"), Some(FileType::Text { lang: None }));
        assert_eq!(by_path("flow.mmd"), Some(FileType::MERMAID));
        assert_eq!(by_path("docs/flow.Mermaid"), Some(FileType::MERMAID));
        assert_eq!(by_path("data.bin"), None);
        assert_eq!(by_path("README"), None);
    }

    #[test]
    fn by_first_line() {
        let of = |path: &str, text: &str| FileType::of(Path::new(path), text);
        assert_eq!(
            of("bin/run", "#!/usr/bin/env python3\nprint()\n"),
            FileType::Text {
                lang: Some("Python")
            }
        );
        assert_eq!(of("README", "# ada\n"), FileType::Markdown);
        assert_eq!(of("x.unknown", "hello\n"), FileType::Text { lang: None });
        assert_eq!(
            of("main.rs", "#!/bin/sh\n"),
            FileType::Text { lang: Some("Rust") }
        );
        // cargo's config by its old name, which git's could be (X-179)
        let cargo = "[alias]\nb = \"build\"\n[http]\nproxy = \"host:3128\"\n";
        assert_eq!(
            of("/home/a/.cargo/config", cargo),
            FileType::Text { lang: Some("TOML") }
        );
        assert_eq!(
            of("/home/a/.gitconfig.local", cargo),
            FileType::Text {
                lang: Some("Git Config")
            }
        );
    }

    /// X-239: names no table had, each typed whole: a makefile's part isn't assembly, a rotated
    /// log no man page, an `.mdx` renders, and a script named like an extension goes by its text.
    #[test]
    fn names_no_table_had() {
        let of = |path: &str, text: &str| Some(FileType::of(Path::new(path), text));
        assert_eq!(of("Makefile.inc", "a: b\n\tmov c\n"), lang("Makefile"));
        assert_eq!(of("x.log.1", "2026-12-23 INFO a\n"), lang("log"));
        assert_eq!(of("x.log.1.orig", "2026-12-23 INFO a\n"), lang("log"));
        assert_eq!(of("a.csproj", "<Project/>\n"), lang("XML"));
        assert_eq!(of("a.mdx", "# a\n"), Some(FileType::Markdown));
        assert_eq!(
            of("mill", "#!/bin/sh\necho\n"),
            lang("Bourne Again Shell (bash)")
        );
        assert_eq!(
            of("Dockerfile.txt", "a\n"),
            Some(FileType::Text { lang: None })
        );
    }

    /// HL-022: a `.conf` by its path where that says, else by its text, else plain.
    #[test]
    fn confs() {
        let of = |path: &str, text: &str| Some(FileType::of(Path::new(path), text));
        let plain = Some(FileType::Text { lang: None });
        let nginx = lang("nginx");
        let site = "server {\n  listen 80;\n  server_name a.b;\n}\n";
        // the path's
        assert_eq!(of("nginx.conf", ""), nginx);
        assert_eq!(of("/etc/nginx/conf.d/a.conf", ""), nginx);
        assert_eq!(of("/etc/nginx/conf.d/a.conf.bak", ""), nginx);
        assert_eq!(
            of("/etc/ssh/sshd_config.d/20-a.conf", ""),
            lang("SSHD Config")
        );
        assert_eq!(of("/etc/resolv.conf", "# x\n"), lang("resolv"));
        // the text's
        assert_eq!(of("deploy/site.conf", site), nginx);
        assert_eq!(of("deploy/site.conf.orig", site), nginx);
        assert_eq!(of("a.conf", "[a]\nb = /c\n"), lang("INI"));
        assert_eq!(of("a.conf", "<?xml version=\"1.0\"?>\n<a/>\n"), lang("XML"));
        assert_eq!(
            of("a.conf", "#!/hint/bash\nA=(b)\n"),
            lang("Bourne Again Shell (bash)")
        );
        // neither: plain, never a note nor code by its lines' weight
        let tmux = "# Prefix\n\n# don't use C-b\nset -g prefix C-a\n";
        assert_eq!(of(".tmux.conf", tmux), plain);
        assert_eq!(
            of("a.conf", "# A title\n\nSome prose, a sentence.\n"),
            plain
        );
        assert_eq!(of("a.conf", "A := b\nC := d\nall: x\n"), plain);
        assert_eq!(by_path("a.conf"), plain);
        assert_eq!(by_path("/etc/nginx/a.conf"), nginx);
        assert!(FileType::opens_in_ada(Path::new("a.conf")));
        // a file named `conf` is one of no extension
        assert_eq!(by_path("conf"), None);
        // a `.config` by its text too
        assert_eq!(
            of("web.config", "<?xml version=\"1.0\"?>\n<a/>\n"),
            lang("XML")
        );
        assert_eq!(of("site.config", "[a]\nb = /c\n"), lang("INI"));
        assert_eq!(of("site.config.orig", "a: b\nc:\n  - d\n"), lang("YAML"));
        assert_eq!(of("a.config", "%% x\n[{kernel, []}].\n"), plain);
    }

    /// HL-022: a script by its interpreter, whatever its arguments and its name look like.
    #[test]
    fn scripts_by_their_interpreter() {
        let of = |path: &str, text: &str| Some(FileType::of(Path::new(path), text));
        let bash = lang("Bourne Again Shell (bash)");
        let strict = "#!/usr/bin/env -S bash -euo pipefail\necho\n";
        for path in ["-", "run", "build", "env", "sbt", "help"] {
            assert_eq!(of(path, strict), bash, "{path}");
        }
        assert_eq!(of("run", "#!/opt/ls/bin/python3 -u\n"), lang("Python"));
        // the words after a program no table knows
        assert_eq!(
            of("run", "#!/usr/bin/env -S uv run --script\n"),
            lang("Python")
        );
        assert_eq!(of("x.cgi", "#!/usr/bin/perl -w\n"), lang("Perl"));
        // a version at its end (HL-028)
        for (program, name) in [
            ("ruby3.2", "ruby"),
            ("perl5.36", "perl"),
            ("node20", "node"),
            ("bash5", "bash"),
            ("ksh93", "ksh"),
            ("python3.11", "python"),
            ("lua5.4", "lua"),
        ] {
            let script = |program: &str| of("run", &format!("#!/usr/bin/{program}\nx\n"));
            assert_eq!(script(program), script(name), "{program}");
            assert_ne!(script(program), lang("Plain Text"));
            assert_ne!(script(program), Some(FileType::Text { lang: None }));
        }
        // without a `#!` line, or with one that says nothing, by the name
        assert_eq!(of("x.cgi", "puts 1\n"), lang("Ruby"));
        assert_eq!(of("env", "A=b\n"), lang("DotENV"));
        assert_eq!(of("Makefile", "#!/usr/bin/nope\na: b\n"), lang("Makefile"));
        // another extension stands
        assert_eq!(of("x.rs", strict), lang("Rust"));
    }

    /// HL-022: a `.inc` is assembly unless its text is another language's.
    #[test]
    fn includes_by_their_text() {
        let of = |path: &str, text: &str| Some(FileType::of(Path::new(path), text));
        let x86 = lang("x86_64 Assembly");
        let cpp = "namespace bssl {\nstatic int add(const Big *x0, Big *x1) {\n  if (x0 == nullptr) {\n    \
                   return 0;\n  }\n  std::vector<int> v;\n  return v.size();\n}\n}  // namespace\n";
        assert_eq!(of("bn.cc.inc", cpp), lang("C++"));
        assert_eq!(of("bn.cc.inc.orig", cpp), lang("C++"));
        let table = "0x01, 0x02, 0x03,\n0x04, 0x05, 0x06,\n0x07, 0x08, 0x09,\n";
        assert_eq!(of("zetas.inc", table), lang("C"));
        assert_eq!(of("a.inc", "<?php\n$a = 1;\n"), lang("PHP"));
        // assembly, with C's comments and directives too, and tables of `equ`s, which say nothing
        assert_eq!(of("a.inc", "%macro f 1\n  mov eax, %1\n%endmacro\n"), x86);
        assert_eq!(
            of(
                "asmmacros.inc",
                "// Licensed to a foundation.\n#include \"x.h\"\n#define C_FUNC(name) name\n\
                 .macro LEAF Name\n    stp x29, x30, [sp, #-16]!\n    ldr x0, [x1]\n.endm\n"
            ),
            lang("ARM Assembly")
        );
        assert_eq!(of("fcntl.inc", "O_RDONLY = $01\nO_WRONLY = $02\n"), x86);
        assert_eq!(of("Makefile.inc", "a: b\n\tcc -c a.c;\n"), lang("Makefile"));
    }

    /// HL-024: a file without an extension that nothing claims is a note only where a line of it is.
    #[test]
    fn columns_without_an_extension_are_no_note() {
        let of = |path: &str, text: &str| FileType::of(Path::new(path), text);
        let plain = FileType::Text { lang: None };
        let services = "# Full data: /usr/share/iana-etc/port-numbers.iana\n\n\
                        tcpmux              1/tcp\ntcpmux              1/udp\nrje 5/tcp\n";
        assert_eq!(of("/etc/services", services), plain);
        let pam = "#%PAM-1.0\n\nauth       required   pam_faillock.so preauth\n";
        assert_eq!(of("/etc/pam.d/system-auth", pam), plain);
        // prose, as far in as a paragraph may be, a list, and a file that is still empty
        for text in [
            "Ada is a cat.\n",
            "\n                     Apache License\n\n   Licensed under the Apache License, Version 2.0\n",
            "- one\n",
            "",
            // a heading underlined, and a script without capitals (HL-028)
            "Installation\n------------\n\nmake install\n",
            "هذا برنامج.\n",
        ] {
            assert_eq!(of("LICENSE", text), FileType::Markdown, "{text:?}");
        }
        // a table's header, under which every column has its dashes
        assert_eq!(of("x", "name  size\n----------\na  1\n"), plain);
        assert_eq!(of("x", "    A sentence in a block of code.\n"), plain);
    }

    #[test]
    fn stdin_and_extensionless_files_by_contents() {
        let of = |path: &str, text: &str| FileType::of(Path::new(path), text);
        let json = FileType::Text { lang: Some("JSON") };
        assert_eq!(of("-", "{\"a\": 1}\n"), json);
        assert_eq!(of("out", "{\"a\": 1}\n"), json);
        assert_eq!(
            of("x.unknown", "{\"a\": 1}\n"),
            FileType::Text { lang: None }
        );
        assert_eq!(of("-", "# ada\n\nA viewer.\n"), FileType::Markdown);
        // nothing stands out: stdin stays line for line, a README is still markdown
        assert_eq!(of("-", "Ada is a cat.\n"), FileType::Text { lang: None });
        // `git log --oneline`, whose subjects look like a Makefile's rules (HL-028)
        let log = "93f397a perf(bench): keep rules\n7eb3d20 perf(parse): write state\n3482949 fix: read\n".repeat(9);
        assert_eq!(of("-", &log), FileType::Text { lang: None });
        assert_eq!(of("README", "Ada is a cat.\n"), FileType::Markdown);
        // but help output saved to a file is text (HL-023), and an unknown extension's first
        // line has to be borne out
        let help = "Usage: foo [OPTIONS]\n\nOptions:\n  -h, --help  Print help\n";
        assert_eq!(of("out", help), FileType::Text { lang: None });
        assert_eq!(
            of("x.unknown", "From the beginning, it was small.\n"),
            FileType::Text { lang: None }
        );
        // a diagram, its front matter not a note's
        let flow = "---\ntitle: Flow\n---\nflowchart LR\n  A --> B\n";
        assert_eq!(of("-", flow), FileType::MERMAID);
        assert_eq!(of("flow", flow), FileType::MERMAID);
    }

    #[test]
    fn a_mermaid_file_draws_its_diagram() {
        let doc = FileType::MERMAID.parse(
            Path::new("flow.mmd"),
            "graph TD\n  A --> B\n",
            Dialect::CommonMark,
        );
        let [block] = &doc.blocks[..] else {
            panic!("{:?}", doc.blocks);
        };
        let doc::BlockKind::Code(code) = &block.kind else {
            panic!("{block:?}");
        };
        assert!(code.diagram.is_some());
        let er = FileType::MERMAID.parse(
            Path::new("er.mmd"),
            "erDiagram\n  A ||--o{ B : has\n",
            Dialect::CommonMark,
        );
        assert!(matches!(&er.blocks[0].kind, doc::BlockKind::Code(c) if c.diagram.is_none()));
    }

    #[test]
    fn images_by_magic_bytes() {
        assert_eq!(image_ext(b"\x89PNG\r\n\x1a\n\0\0\0\x0dIHDR"), Some("png"));
        assert_eq!(image_ext(b"\xff\xd8\xff\xe0\0\x10JFIF\0"), Some("jpg"));
        assert_eq!(image_ext(b"\xff\xd8\xff\xe1\0\x18Exif\0\0"), Some("jpg"));
        assert_eq!(image_ext(b"GIF89a\x01\0\x01\0"), Some("gif"));
        assert_eq!(image_ext(b"GIF87a"), Some("gif"));
        // cut before the signature ends, or mangled by a newline conversion
        assert_eq!(image_ext(b"\x89PNG\r\n"), None);
        assert_eq!(image_ext(b"\x89PNG\n\x1a\n"), None);
        assert_eq!(image_ext(b"GIF88a"), None);
        assert_eq!(image_ext(b""), None);
    }

    #[test]
    fn languages_by_name() {
        let named = FileType::named;
        assert_eq!(named("md"), Some(FileType::Markdown));
        assert_eq!(named("Markdown"), Some(FileType::Markdown));
        assert_eq!(named("txt"), Some(FileType::Text { lang: None }));
        assert_eq!(named("rs"), lang("Rust"));
        assert_eq!(named("Rust"), lang("Rust"));
        assert_eq!(named("yaml"), lang("YAML"));
        assert_eq!(named("zsh"), lang("Bourne Again Shell (bash)"));
        assert_eq!(named("diff"), lang("Diff"));
        assert_eq!(named("mmd"), Some(FileType::MERMAID));
        assert_eq!(named("Mermaid"), Some(FileType::MERMAID));
        assert_eq!(named("nope"), None);
    }

    #[test]
    fn every_completed_language_is_taken() {
        let names = language_names();
        for want in [
            "md", "txt", "rs", "json", "yaml", "yml", "toml", "diff", "log", "zsh", "mmd",
            "mermaid",
        ] {
            assert!(names.iter().any(|(n, _)| n == want), "{want}");
        }
        for (name, syntax) in &names {
            assert!(FileType::named(name).is_some(), "{name} ({syntax})");
        }
    }

    #[test]
    fn links_open_text_in_ada() {
        let opens = |p: &str| FileType::opens_in_ada(Path::new(p));
        assert!(opens("note.md"));
        assert!(opens("src/lib.rs"));
        assert!(opens("build.log"));
        assert!(opens("App.csproj"));
        // a tag that names a language but no file's extension (X-239)
        assert!(!opens("app.sqlite"));
        assert!(!opens("pic.png"));
        assert!(!opens("report.pdf"));
        assert!(!opens("plain"));
    }

    #[test]
    fn line_numbers_resolve_to_off_or_one_mode_per_kind_of_file() {
        let numbers = |ft: FileType, mode| {
            let params = LayoutParams {
                width: 80,
                max_width: None,
                table_mode: Default::default(),
                code_wrap: true,
                code_labels: true,
                bare: false,
                line_numbers: mode,
                glyphs_gen: 0,
                properties: Default::default(),
                images: None,
            };
            ft.params(params).line_numbers
        };
        let code = || FileType::Text { lang: None };
        use LineNumbers::{All, Code, Off};
        assert_eq!(
            [Off, Code, All].map(|m| numbers(code(), m)),
            [Off, Code, Code]
        );
        let md = [Off, Code, All].map(|m| numbers(FileType::Markdown, m));
        assert_eq!(md, [Off, Off, All]);
        assert_eq!(numbers(FileType::Image, All), Off);
    }

    #[test]
    fn colored_stdin_keeps_its_colors_but_a_diff() {
        let stdin = Path::new("-");
        // `git lg`: its own colors, its text without the escapes
        let log = "* \x1b[38;5;208mabc1234\x1b[m -\x1b[38;5;214m (HEAD -> main)\x1b[m feat: x\n";
        let ft = FileType::of(stdin, log);
        assert_eq!(ft, FileType::ANSI);
        let doc = ft.parse(stdin, log, Dialect::CommonMark);
        let code = doc.code_blocks()[0];
        assert_eq!(&*code.text, "* abc1234 - (HEAD -> main) feat: x\n");
        assert_eq!(code.highlight_text().as_ref(), log);
        // a colored diff: ada's colors, its escapes gone
        let diff = "\x1b[1mdiff --git a/x.rs b/x.rs\x1b[m\n\x1b[1m--- a/x.rs\x1b[m\n\
                    \x1b[1m+++ b/x.rs\x1b[m\n\x1b[36m@@ -1 +1 @@\x1b[m\n\x1b[31m-a\x1b[m\n\
                    \x1b[32m+b\x1b[m\n";
        let ft = FileType::of(stdin, diff);
        assert_eq!(ft, FileType::Text { lang: Some("Diff") });
        let doc = ft.parse(stdin, diff, Dialect::CommonMark);
        assert!(
            doc.code_blocks()[0]
                .text
                .starts_with("diff --git a/x.rs b/x.rs\n--- a/x.rs")
        );
        assert_eq!(doc.code_blocks()[0].colors, None);
        // `-l` names a type: `ansi` keeps them, another drops them
        assert_eq!(FileType::named("ansi"), Some(FileType::ANSI));
        let named = FileType::named("txt")
            .unwrap()
            .parse(stdin, log, Dialect::CommonMark);
        assert_eq!(
            &*named.code_blocks()[0].text,
            "* abc1234 - (HEAD -> main) feat: x\n"
        );
        // a file is shown as it is
        let file = Path::new("x.log");
        assert_ne!(FileType::of(file, log), FileType::ANSI);
        assert_eq!(FileType::of(file, log).shown_text(file, log), log);
        // PGR-007: `man` with `GROFF_NO_SGR`, bold and underline struck over, no escapes
        let man = "N\x08NA\x08AM\x08ME\x08E\n       _\x08l_\x08s - list\n";
        assert_eq!(FileType::of(stdin, man), FileType::ANSI);
        let doc = FileType::ANSI.parse(stdin, man, Dialect::CommonMark);
        assert_eq!(&*doc.code_blocks()[0].text, "NAME\n       ls - list\n");
    }

    /// PGR-013: piped text typed as it grows, a few lines at a time, is of the type it would be
    /// typed whole as at each step, the steps where its type changes found.
    #[test]
    fn piped_text_is_typed_as_it_grows() {
        let stdin = Path::new("-");
        // the types `text` reads as, fed `lines` at a time, each checked against the text whole
        let grown = |text: &str, lines: usize| {
            let all: Vec<&str> = text.split_inclusive('\n').collect();
            let mut whole = all[..lines].concat();
            let mut typing = Typing::of(stdin, &whole);
            let mut seen = vec![typing.filetype()];
            for batch in all[lines..].chunks(lines) {
                let from = whole.len();
                whole.push_str(&batch.concat());
                let want = FileType::of(stdin, &whole);
                let was = *seen.last().unwrap();
                let stays = typing.grows(stdin, &whole, from);
                assert_eq!(stays, want == was, "{lines} a batch, at {from}: {want:?}");
                match stays {
                    true => assert_eq!(typing.filetype(), want),
                    false => {
                        typing = Typing::of(stdin, &whole);
                        seen.push(want);
                    }
                }
            }
            seen
        };
        let message: String = (0..400)
            .map(|n| format!("    line {n} of the message\n"))
            .collect();
        let hunk = "--- a/x.rs\n+++ b/x.rs\n@@ -1,2 +1,2 @@\n ctx\n-old\n+new\n";
        let patch = format!(
            "commit 0123456789abcdef0123456789abcdef01234567\nAuthor: A <a@b>\n\n{message}\n\
             diff --git a/x.rs b/x.rs\n{hunk}"
        );
        // its colors: git's, then words in theirs past the sniffers' sample
        let paint = |text: &str| {
            text.lines()
                .map(|l| match l.as_bytes().first() {
                    Some(b'-') => format!("\x1b[31m{l}\x1b[m\n"),
                    Some(b'+') => format!("\x1b[32m{l}\x1b[m\n"),
                    Some(b'@' | b'c' | b'd') => format!("\x1b[36m{l}\x1b[m\n"),
                    _ => format!("{l}\n"),
                })
                .collect::<String>()
        };
        let hunks = format!("diff --git a/x.rs b/x.rs\n{}", hunk.repeat(300));
        let words = format!(
            "{}\x1b[36m@@ -1 +1 @@\x1b[m\nlet x = \x1b[31m1\x1b[m\x1b[32m2\x1b[m;\n",
            paint(&hunks)
        );
        let resets = format!("{}{}", "text\x1b[m\n".repeat(3000), "\x1b[33mtext\x1b[m\n");
        let plain_then = |tail: &str| format!("{message}{message}{tail}");
        let diff = FileType::DIFF;
        let cases = [
            (patch.clone(), diff),
            (paint(&patch), diff),
            (words, FileType::ANSI),
            (resets, FileType::ANSI),
            (plain_then("a \x1b[1mbold\x1b[m word\n"), FileType::ANSI),
            (plain_then("N\x08NA\x08AM\x08ME\x08E\n"), FileType::ANSI),
        ];
        for (text, last) in &cases {
            for lines in [1, 3, 10] {
                let seen = grown(text, lines);
                assert!(seen.len() > 1, "a change found: {seen:?}");
                assert_eq!(seen.last(), Some(last), "{lines} a batch: {seen:?}");
            }
        }
        // a plain log stays a log
        let log: String = (0..2000)
            .map(|n| format!("2026-12-05T12:00:{:02}Z INFO line {n}\n", n % 60))
            .collect();
        let typed = FileType::of(stdin, &log);
        assert_eq!(typed, lang(ada_parse::Lang::Log.label()).unwrap());
        assert_eq!(grown(&log, 7), [typed]);
    }

    /// PGR-018: a piped note with colored lines deep inside (a terminal log pasted in it)
    /// renders as markdown, its escapes dropped, whole or as it grows; colored text that
    /// isn't surely a note keeps its colors, a list of lines alone too.
    #[test]
    fn a_piped_note_with_colored_lines_stays_markdown() {
        let stdin = Path::new("-");
        let prose: String = (0..300)
            .map(|n| format!("A paragraph, number {n}, of the note.\n\n"))
            .collect();
        let log = "```\n\x1b[31merror\x1b[0m: frame #0 \x1b[33m0x1234\x1b[0m\n```\n";
        let note = format!("# Notes\n\n{prose}## Backtrace\n\n{log}");
        assert_eq!(FileType::of(stdin, &note), FileType::Markdown);
        let doc = FileType::Markdown.parse(stdin, &note, Dialect::CommonMark);
        let code = doc.code_blocks()[0];
        assert_eq!(&*code.text, "error: frame #0 0x1234\n");
        // grown past the sniffers' sample, the colored lines last
        let head = format!("# Notes\n\n{prose}");
        let mut typing = Typing::of(stdin, &head);
        assert_eq!(typing.filetype(), FileType::Markdown);
        assert!(typing.grows(stdin, &note, head.len()));
        assert_eq!(typing.filetype(), FileType::Markdown);
        // a colored listing is no note
        let ls = "\x1b[01;34msrc\x1b[0m\n\x1b[01;32mrun.zsh\x1b[0m\nREADME.md\n";
        assert_eq!(FileType::of(stdin, ls), FileType::ANSI);
        // `git log --graph --oneline`: a list to the sniffers, plain, but no sure sign
        let graph: String = (0..5)
            .map(|n| format!("* \x1b[33mabc123{n}\x1b[m feat: change {n}\n"))
            .collect();
        assert_eq!(
            FileType::of(stdin, &crate::stdin::strip(&graph)),
            FileType::Markdown
        );
        assert_eq!(FileType::of(stdin, &graph), FileType::ANSI);
    }

    /// X-188: `man`'s page, struck over (`GROFF_NO_SGR`) or in SGR escapes, is a man page shown
    /// without its marks; as plain text too, and `-l man` names it.
    #[test]
    fn man_pages_from_man() {
        let stdin = Path::new("-");
        let title = "LS(1)                 User Commands                 LS(1)\n\n";
        let plain = format!("{title}NAME\n     ls - list\n");
        let struck = format!("{title}N\x08NA\x08AM\x08ME\x08E\n     _\x08l_\x08s - list\n");
        let sgr = format!("{title}\x1b[1mNAME\x1b[0m\n     \x1b[4mls\x1b[24m - list\n");
        for text in [&plain, &struck, &sgr] {
            assert_eq!(FileType::of(stdin, text), FileType::MANPAGE, "{text:?}");
            let doc = FileType::MANPAGE.parse(stdin, text, Dialect::CommonMark);
            assert_eq!(&*doc.code_blocks()[0].text, plain, "{text:?}");
        }
        assert_eq!(FileType::named("man"), Some(FileType::MANPAGE));
        assert_eq!(FileType::of(Path::new("ls.man"), &plain), FileType::MANPAGE);
    }

    #[test]
    fn colored_text_prints_in_its_colors() {
        let stdin = Path::new("-");
        let log = "\x1b[38;5;208mabc\x1b[m x \x1b[1;38;2;1;2;3mbold\x1b[22m rgb\x1b[m\n";
        let doc = FileType::ANSI.parse(stdin, log, Dialect::CommonMark);
        let params = LayoutParams {
            width: 80,
            max_width: None,
            table_mode: Default::default(),
            code_wrap: true,
            code_labels: false,
            bare: true,
            line_numbers: LineNumbers::Off,
            glyphs_gen: 0,
            properties: Default::default(),
            images: None,
        };
        let theme = crate::theme::Theme::builtin()
            .with_bg(false)
            .without_code_bg();
        let out = crate::print::render(
            &doc,
            &theme,
            FileType::ANSI.params(params),
            crate::print::Options::default(),
        );
        assert!(out.contains("38;5;208mabc"), "{out:?}");
        assert!(out.contains("1;38;2;1;2;3mbold"), "{out:?}");
        assert!(out.contains("22m rgb"), "{out:?}");
        assert_eq!(crate::stdin::strip(&out).trim_end(), "abc x bold rgb");
    }

    #[test]
    fn binaries_have_nul_bytes() {
        assert!(is_binary(b"\x89PNG\r\n\x1a\n\0\0"));
        assert!(!is_binary("plain ✓ text".as_bytes()));
        assert!(!is_binary(b""));
        // only the sample is looked at, to its last byte
        let mut long = vec![b'a'; BINARY_SAMPLE + 1];
        long[BINARY_SAMPLE] = 0;
        assert!(!is_binary(&long));
        long[BINARY_SAMPLE - 1] = 0;
        assert!(is_binary(&long));
    }
}
