//! What a document is read from (ADR-53): a file or stdin. The viewer names a document by its
//! source, not by a path: the history, the cache, the loader and the messages that carry a
//! document take one, and what only a file has (the watch, the git gutter, `e`, a vault, embeds,
//! following a file) asks [`Source::file`].
//!
//! The code that reads paths (file types, link resolution, embeds, printing) still takes one,
//! [`Source::as_path`], in which stdin is `-`, as on the command line.

use std::borrow::Cow;
use std::path::{Path, PathBuf};

/// Stdin's name where a path stands for it: on the command line, in a recording, and for the
/// code that takes a path.
const STDIN: &str = "-";

/// What a document is read from.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Source {
    File(PathBuf),
    Stdin,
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

    /// The file, unless it's stdin.
    pub fn file(&self) -> Option<&Path> {
        match self {
            Source::File(path) => Some(path),
            Source::Stdin => None,
        }
    }

    pub fn is_stdin(&self) -> bool {
        *self == Source::Stdin
    }

    /// The path the code that takes one reads: the file's, or `-` for stdin, whose links resolve
    /// from the working directory and whose type is sniffed.
    pub fn as_path(&self) -> &Path {
        match self {
            Source::File(path) => path,
            Source::Stdin => Path::new(STDIN),
        }
    }

    /// Its name in the status line.
    pub fn name(&self) -> Cow<'_, str> {
        match self {
            Source::File(path) => path.to_string_lossy(),
            Source::Stdin => Cow::Borrowed("stdin"),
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
    }
}
