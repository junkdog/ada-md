//! ada: a terminal markdown viewer. The pipeline is Source → [`doc`] → [`layout`] → paint
//! ([`ui`], [`print`](mod@print)); interaction goes through the message architecture in [`app`].
//!
//! **This library is ada's internals, not an API.** It is public so that ada's own binaries,
//! examples and tools can reach its modules; it follows no semver and changes in any release. A
//! crate that uses it anyway pins an exact version (`ada-md = "=X.Y.Z"`), so that each bump is a
//! deliberate change. The stable library is [ada-parse](https://docs.rs/ada-parse), ada's
//! lexers, whose API follows semver.

pub mod app;
pub mod cli;
pub mod code;
pub mod completions;
pub mod config;
pub mod crew;
pub mod diagram;
pub mod doc;
pub mod encoded;
pub mod filetype;
pub mod geom;
pub mod git;
pub mod grid;
pub mod guard;
pub mod hexview;
pub mod highlight;
pub mod images;
pub mod iterm;
pub mod json;
pub mod kitty;
pub mod layout;
pub mod links;
pub mod object;
mod order;
pub mod pager;
pub mod piped;
pub mod pixels;
pub mod print;
pub mod probe;
pub mod record;
pub mod search;
pub mod select;
pub mod sixel;
pub mod sniff;
pub mod source;
pub mod stdin;
pub mod style;
pub mod text;
pub mod theme;
mod toml_walk;
pub mod ui;
pub mod utf8;
pub mod xml;

/// The most cores ada works on.
pub const MOST_CORES: usize = 8;

/// The cores to work on, [`MOST_CORES`] at most. Read once a process: `available_parallelism` opens
/// and reads the cgroup's CPU quota files, 10 µs warm, which was 39% of a small note's print
/// (PRN-007), and 30 µs in a new process: [`threads_for`] where there may be work for one thread
/// alone.
pub fn cores() -> usize {
    static CORES: std::sync::OnceLock<usize> = std::sync::OnceLock::new();
    *CORES
        .get_or_init(|| std::thread::available_parallelism().map_or(1, |n| n.get().min(MOST_CORES)))
}

/// The threads to work on `parts` pieces of work: one each, up to a core each. The cores are read
/// only for two or more, so a small note's print never reads them (PRN-011).
pub fn threads_for(parts: usize) -> usize {
    match parts {
        0 | 1 => parts,
        _ => cores().min(parts),
    }
}
