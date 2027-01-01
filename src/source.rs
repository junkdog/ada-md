//! What a document is read from (ADR-53): a file, stdin, or a span of another document's text that
//! an action makes a document of. The viewer names a document by its source, not by a path: the
//! history, the cache, the loader and the messages that carry a document take one, and what only a
//! file has (the watch, the git gutter, a vault, embeds, following a file) asks [`Source::file`].
//!
//! The code that reads paths (file types, link resolution, embeds, printing) still takes one,
//! [`Source::as_path`], in which stdin is `-`, as on the command line.

use std::borrow::Cow;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use ada_parse::Lang;

use crate::filetype::FileType;
use crate::{code, encoded, git, hexview, json, object, stdin, xml};

/// Stdin's name where a path stands for it: on the command line, in a recording, and for the
/// code that takes a path.
const STDIN: &str = "-";

/// How many times over a document may be made from another. What makes, names and drops a source
/// goes a call deeper for each, so a recording that says a great many would overflow the stack
/// (SEC-005); nobody comes near it by hand.
pub const MAX_STEPS: usize = 64;

/// What a document is read from.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Source {
    File(PathBuf),
    Stdin,
    /// Made from a span of another document: read only, and made again rather than read.
    Derived(Arc<Derived>),
}

/// A document made by `action` from the `span` of `from`'s text. Never a copy of what it was made
/// from: whoever makes it again takes the origin's text as it is by then ([`Derived::derive`]).
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Derived {
    pub from: Source,
    pub span: Span,
    pub action: Action,
}

/// A part of a document's text as it is held (`Document::text`), never as it shows.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Span {
    /// All of it.
    Whole,
    /// Bytes `range`, the first on line `line`, which hash to `hash`: other bytes there say that the
    /// document has changed since.
    Bytes {
        range: Range<u64>,
        line: u32,
        hash: u64,
    },
}

/// What makes a document of a span.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Action {
    /// JSON written out a key or a value a line, or the JSON a string holds escaped (ACT-003).
    Json,
    /// A value that is almost JSON, as Rust, Python, JavaScript and Java print theirs, written out the same way
    /// (ACT-036).
    Object,
    /// XML written out an element a line, or the XML a string holds escaped (ACT-037).
    Xml,
    /// Minified JavaScript broken into lines (ACT-038). Nothing in the text says what it is, so the action does.
    Script,
    /// CSS, the same way.
    Style,
    /// The commit a hash names, as `git show` writes it (ACT-005).
    Show,
    /// The bytes that base64, hex or PEM writes, as `ada-hex` shows them (ACT-007); inflated, as text is, when
    /// they are compressed (ACT-034).
    Bytes,
    /// The text that base64 or hex writes, JSON and XML pretty-printed (ACT-007), or that a string's escapes
    /// (ACT-033) or a URL's do, a query a parameter a line (ACT-035).
    Text,
    /// A JSON web token's header and payload, pretty-printed (ACT-007).
    Token,
}

impl Action {
    const ALL: [Action; 9] = [
        Action::Json,
        Action::Object,
        Action::Xml,
        Action::Script,
        Action::Style,
        Action::Show,
        Action::Bytes,
        Action::Text,
        Action::Token,
    ];

    /// Its name in a recording.
    pub fn name(self) -> &'static str {
        match self {
            Action::Json => "json",
            Action::Object => "object",
            Action::Xml => "xml",
            Action::Script => "script",
            Action::Style => "style",
            Action::Show => "show",
            Action::Bytes => "bytes",
            Action::Text => "text",
            Action::Token => "token",
        }
    }

    pub fn from_name(name: &str) -> Option<Action> {
        (Action::ALL.into_iter()).find(|action| action.name() == name)
    }

    /// What it reads and makes, in the status line.
    fn label(self) -> &'static str {
        match self {
            Action::Json => "JSON",
            Action::Object => "object",
            Action::Xml => "XML",
            Action::Script => "JavaScript",
            Action::Style => "CSS",
            Action::Show => "commit",
            Action::Bytes => "bytes",
            Action::Text => "text",
            Action::Token => "JWT",
        }
    }

    /// Whether it breaks code into lines.
    pub fn is_code(self) -> bool {
        matches!(self, Action::Script | Action::Style)
    }

    /// The type of the documents it makes; none where their text says it ([`Action::type_of`]).
    pub fn filetype(self) -> Option<FileType> {
        let code = |lang: Lang| {
            Some(FileType::Text {
                lang: Some(lang.label()),
            })
        };
        match self {
            Action::Json | Action::Token => code(Lang::Json),
            Action::Xml => code(Lang::Xml),
            Action::Script => code(Lang::JavaScript),
            Action::Style => code(Lang::Css),
            Action::Show => Some(FileType::DIFF),
            Action::Bytes => Some(FileType::VIEW),
            Action::Object | Action::Text => None,
        }
    }

    /// The type of `text`, a document it made.
    pub fn type_of(self, text: &str) -> FileType {
        self.filetype().unwrap_or_else(|| match self {
            Action::Object => FileType::Text {
                lang: Some(object::lang(text).label()),
            },
            _ => FileType::of_decoded(text),
        })
    }

    /// The document `name` it makes of `span`, whose escapes are gone, from `file` or, without one,
    /// from stdin; `in_string` says whether it was in a string there. Showing a commit runs git, and
    /// showing bytes `ada-hex`.
    fn run(
        self,
        name: &str,
        span: &str,
        in_string: bool,
        file: Option<&Path>,
    ) -> Result<String, String> {
        let unwritten = |e| match e {
            json::Error::NotJson => format!("not {}", self.label()),
            json::Error::TooLong => format!("over {} MB written out", json::MAX_PRETTY >> 20),
        };
        let decoded = || encoded::decode(span).ok_or_else(|| "not encoded".to_owned());
        match self {
            Action::Json => json::pretty(span).map_err(unwritten),
            Action::Object if in_string => object::pretty_in_string(span).map_err(unwritten),
            Action::Object => object::pretty(span).map_err(unwritten),
            Action::Xml => xml::pretty(span).map_err(unwritten),
            Action::Script => code::pretty(Lang::JavaScript, span).map_err(unwritten),
            Action::Style => code::pretty(Lang::Css, span).map_err(unwritten),
            Action::Show => git::show(file, span),
            Action::Bytes => {
                let decoded = decoded()?;
                let format = decoded.holds.format();
                hexview::show_bytes(name, &decoded.bytes, format)
            }
            Action::Text | Action::Token => decoded()?.pretty().map_err(unwritten),
        }
    }
}

impl Span {
    /// Bytes `range` of `text`, the first on line `line`.
    pub fn of(text: &str, range: Range<usize>, line: u32) -> Span {
        Span::Bytes {
            range: range.start as u64..range.end as u64,
            line,
            hash: crate::doc::content_hash(&text[range]),
        }
    }

    /// The line it starts on.
    pub fn line(&self) -> u32 {
        match self {
            Span::Whole => 1,
            Span::Bytes { line, .. } => *line,
        }
    }

    /// The span's text in `text`, its document's, if it is still there.
    pub fn read<'a>(&self, text: &'a str) -> Option<&'a str> {
        match self {
            Span::Whole => Some(text),
            Span::Bytes { range, hash, .. } => text
                .get(usize::try_from(range.start).ok()?..usize::try_from(range.end).ok()?)
                .filter(|span| crate::doc::content_hash(span) == *hash),
        }
    }
}

impl Derived {
    /// The span as it shows, without a terminal's escapes, of `text`, the origin's; or why it isn't
    /// there.
    pub fn span_text<'a>(&self, text: &'a str) -> Result<Cow<'a, str>, String> {
        let span = self.span.read(text).ok_or_else(|| {
            format!(
                "{} changed since: the {} at line {} isn't there",
                self.from.short_name(),
                self.action.label(),
                self.span.line()
            )
        })?;
        Ok(stdin::strip(span))
    }

    /// Whether the span, which is still there, is in a string of `text`, the origin's.
    pub(crate) fn is_in_string(&self, text: &str) -> bool {
        match &self.span {
            Span::Whole => false,
            Span::Bytes { range, .. } => {
                json::is_in_string(text, &(range.start as usize..range.end as usize))
            }
        }
    }

    /// The document's text, made from `text`, the origin's; or why it can't be.
    pub fn derive(&self, text: &str) -> Result<String, String> {
        let (span, name) = (self.span_text(text)?, self.name());
        let in_string = self.action == Action::Object && self.is_in_string(text);
        self.action
            .run(&name, &span, in_string, self.from.origin().0.file())
            .map_err(|why| format!("{name}: {why}"))
    }

    /// `JSON · app.log:1203`: what it is, and where it's from.
    fn name(&self) -> String {
        self.called(self.action.label())
    }

    /// Its name with `label` as what it is.
    pub(crate) fn called(&self, label: &str) -> String {
        let from = self.from.short_name();
        match self.span {
            Span::Whole => format!("{label} · {from}"),
            Span::Bytes { line, .. } => format!("{label} · {from}:{line}"),
        }
    }
}

impl Source {
    /// The source `path` names: stdin for `-`, else the file.
    pub fn of(path: impl Into<PathBuf>) -> Source {
        let path = path.into();
        match path.as_os_str() == STDIN {
            true => Source::Stdin,
            false => Source::File(path),
        }
    }

    /// The file, unless it's stdin or made from another document.
    pub fn file(&self) -> Option<&Path> {
        match self {
            Source::File(path) => Some(path),
            Source::Stdin | Source::Derived(_) => None,
        }
    }

    pub fn is_stdin(&self) -> bool {
        *self == Source::Stdin
    }

    /// What it was made from, if it's made from another document.
    pub fn derived(&self) -> Option<&Derived> {
        match self {
            Source::Derived(derived) => Some(derived),
            Source::File(_) | Source::Stdin => None,
        }
    }

    /// The file or stdin that it is, or that it was made from in the end, with the line there that
    /// what it was made from starts on.
    pub fn origin(&self) -> (&Source, Option<u32>) {
        let (mut source, mut line) = (self, None);
        while let Source::Derived(derived) = source {
            (source, line) = (&derived.from, Some(derived.span.line()));
        }
        (source, line)
    }

    /// How many times over it's made from another document: at most [`MAX_STEPS`].
    pub fn steps(&self) -> usize {
        std::iter::successors(self.derived(), |d| d.from.derived()).count()
    }

    /// The path the code that takes one reads: the file's, or `-` for stdin, whose links resolve
    /// from the working directory and whose type is sniffed. One made from a file has the file's, and
    /// one made from stdin an empty one: its text isn't a pipe's, with escapes to drop.
    pub fn as_path(&self) -> &Path {
        match self {
            Source::File(path) => path,
            Source::Stdin => Path::new(STDIN),
            Source::Derived(_) => self.origin().0.file().unwrap_or(Path::new("")),
        }
    }

    /// Its name in the status line.
    pub fn name(&self) -> Cow<'_, str> {
        match self {
            Source::File(path) => path.to_string_lossy(),
            Source::Stdin => Cow::Borrowed("stdin"),
            Source::Derived(derived) => Cow::Owned(derived.name()),
        }
    }

    /// [`Source::name`] with a file's name alone, where what is made from it goes before it.
    fn short_name(&self) -> Cow<'_, str> {
        match self {
            Source::File(path) => path.file_name().unwrap_or_default().to_string_lossy(),
            _ => self.name(),
        }
    }
}

/// [`Source::of`].
impl From<&str> for Source {
    fn from(path: &str) -> Source {
        Source::of(path)
    }
}

/// [`Source::of`].
impl From<PathBuf> for Source {
    fn from(path: PathBuf) -> Source {
        Source::of(path)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // no larger for the sources made from others
    const _: () = assert!(size_of::<Source>() == size_of::<PathBuf>());

    #[test]
    fn stdin_is_the_path_dash() {
        assert_eq!(Source::of("-"), Source::Stdin);
        assert_eq!(Source::Stdin.as_path(), Path::new("-"));
        assert_eq!(Source::Stdin.file(), None);
        assert_eq!(Source::Stdin.name(), "stdin");
        let note = Source::of("notes/a.md");
        assert_eq!(note, Source::File("notes/a.md".into()));
        assert_eq!(note.file(), Some(Path::new("notes/a.md")));
        assert_eq!(note.as_path(), Path::new("notes/a.md"));
        assert_eq!(note.name(), "notes/a.md");
        assert_eq!(note.origin(), (&note, None));
    }

    /// The JSON `needle` of `text`, `from`'s, on `line`.
    fn json(from: Source, text: &str, needle: &str, line: u32) -> Derived {
        let at = text.find(needle).unwrap();
        Derived {
            from,
            span: Span::of(text, at..at + needle.len(), line),
            action: Action::Json,
        }
    }

    #[test]
    fn a_derived_source_is_made_from_its_origin_as_it_is() {
        let log = "one\ntwo {\"a\":\"{\\\"b\\\":[1,2]}\"}\n";
        let first = json(
            "logs/app.log".into(),
            log,
            "{\"a\":\"{\\\"b\\\":[1,2]}\"}",
            2,
        );
        let pretty = first.derive(log).unwrap();
        assert_eq!(pretty, "{\n  \"a\": \"{\\\"b\\\":[1,2]}\"\n}\n");
        // what comes after its span changes nothing
        assert_eq!(first.derive(&format!("{log}three\n")).unwrap(), pretty);
        assert_eq!(
            first.derive(&log.replace("one", "zero")).unwrap_err(),
            "app.log changed since: the JSON at line 2 isn't there"
        );
        assert!(first.derive("").is_err());

        let source = Source::Derived(Arc::new(first));
        assert_eq!(source.name(), "JSON · app.log:2");
        assert_eq!((source.file(), source.is_stdin()), (None, false));
        assert_eq!(source.as_path(), Path::new("logs/app.log"));
        // one made from it is from the same place in the file
        let second = json(source, &pretty, "\"{\\\"b\\\":[1,2]}\"", 2);
        assert_eq!(
            second.derive(&pretty).unwrap(),
            "{\n  \"b\": [\n    1,\n    2\n  ]\n}\n"
        );
        let second = Source::Derived(Arc::new(second));
        assert_eq!(second.origin(), (&"logs/app.log".into(), Some(2)));
        assert_eq!(second.name(), "JSON · JSON · app.log:2:2");
        assert_eq!((second.steps(), Source::Stdin.steps()), (2, 0));
    }

    /// A value in a string is written as the string says it, from the JSON and from a view of that, a line a key.
    #[test]
    fn an_object_in_a_string() {
        let value = r"Bowl(path='C:\\cats', size=3)";
        let (written, said) = (
            "Bowl(\n  path='C:\\\\cats',\n  size=3\n)\n",
            "Bowl(\n  path='C:\\cats',\n  size=3\n)\n",
        );
        for (text, is) in [
            (format!("{{\"n\":1,\"msg\":\"got {value} ok\"}}"), said),
            (
                format!("{{\n  \"n\": \"\\\"\",\n  \"msg\": \"{value}\"\n}}\n"),
                said,
            ),
            (format!("12:00 \"a\" {value} \"b\""), written),
            (format!("\"\n{value}\n\""), written),
            (value.to_owned(), written),
        ] {
            let at = text.find(value).unwrap();
            let made = Derived {
                from: "app.log".into(),
                span: Span::of(&text, at..at + value.len(), 1),
                action: Action::Object,
            };
            assert_eq!(made.derive(&text).unwrap(), is, "{text}");
        }
    }

    #[test]
    fn a_colored_pipes_escapes_are_dropped() {
        let text = "x {\"a\":\x1b[32m1\x1b[0m}\n";
        let made = json(Source::Stdin, text, "{\"a\":\x1b[32m1\x1b[0m}", 1);
        assert_eq!(made.derive(text).unwrap(), "{\n  \"a\": 1\n}\n");
        let made = Source::Derived(Arc::new(made));
        assert_eq!(
            (made.name().as_ref(), made.as_path()),
            ("JSON · stdin:1", Path::new(""))
        );
    }
}
