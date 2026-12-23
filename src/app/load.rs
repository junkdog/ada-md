//! Loading a document off the UI thread (O-32): the loader reads the file, parses it and lays it
//! out at the width the screen had when the load began, then posts it with its text. Meanwhile
//! the document on screen keeps answering keys and resizes. A large one that opens at its top is laid
//! out only as far as its first frame's rows, and a note parsed so (PAR-027): the rest is read and laid
//! out on the UI thread once that frame is drawn. A reload of the document on screen is
//! parsed only: `update` lays it out as it installs it, in the buffers of the layout it replaces,
//! so a reload holds one layout, not two (MEM-020); the screen waits for that layout, not for the
//! parse, and for a large note at the top only for the rows of its first frame, the rest laid
//! out once that's drawn (LAY-014). So is a cached document that back or forward has put on
//! screen, whose file is read to check it (RLD-007). A recording keeps only the text, so a replayed load parses in
//! `update`, as a load does without a loader (ADR-19).
//!
//! The loader also does what else a navigation leaves the UI thread to wait for: it sets the
//! watch on the file on screen (RLD-008), and frees what the history let go of (O-034). And it reads a
//! followed file on, comparing what ada holds of it with the file first (RLD-010).

use std::any::Any;
use std::fmt;
use std::iter;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::mpsc::{self, Sender};
use std::thread;
use std::time::Instant;

use super::effects::{Stdin, load_with, more_of, read_on};
use super::watch::{Files, Watcher, rest_after};
use super::{Cmd, Computed, Document, HEAD_FROM, Msg, State};
use crate::doc::{Embeds, Flavor};
use crate::filetype::FileType;
use crate::layout::{LayoutParams, Sort};
use crate::links::Resolver;
use crate::source::Source;
use crate::text::Text;
use crate::theme::Glyphs;

/// What the loader needs to prepare a document the way `update` would install it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Prepare {
    pub params: LayoutParams,
    pub glyphs: Glyphs,
    /// How the document on screen sorts its tables, by table, when it's the same file: a reload
    /// keeps them.
    pub sorts: Vec<Option<Sort>>,
    /// The text ada holds for the file already, on screen or cached, with the notes its embeds
    /// name. If the file and those still read the same, `update` has its document, and nothing is
    /// parsed.
    pub known: Option<(Text, Embeds)>,
    /// For a document made from another (ADR-53): the nearest of those it's made from that ada
    /// holds, on screen or cached, with its text. None for `r`, which makes it again from what the
    /// file it's from in the end holds now.
    pub origin: Option<(Source, Text)>,
    /// The type `-l` gives the file, or the one of what makes a document from another.
    pub forced: Option<FileType>,
    /// Which markdown a note is read as, with the vault the load finds (ADR-45).
    pub flavor: Flavor,
    /// Whether the loader lays it out too: not when it reloads the document on screen, whose
    /// layout's buffers it's laid out in when installed (MEM-020).
    pub lay_out: bool,
    /// The rows of its first frame, when it's a document opened at its top: one of 64 KiB or more
    /// is laid out, and a note parsed, as far as they take (`State::head_rows`, LAY-014, PAR-027),
    /// and the rest once that frame is drawn.
    pub head: Option<u32>,
    /// The document on screen is this one, a markdown note of 64 KiB or more (`REPARSE_FROM`)
    /// without embeds: a reload whose text [`crate::doc::may_reparse`] from the known one isn't
    /// parsed here, but where only the blocks around the change are, as it's installed (RLD-004).
    pub reparse: bool,
}

/// A reload of a markdown note this many bytes or more parses only the blocks around what changed
/// (RLD-004), as `update` installs it. A smaller one's whole parse on the loader takes a few tenths
/// of a millisecond at most, and should the blocks fail to parse alone, the UI thread's whole parse
/// would be as small.
const REPARSE_FROM: usize = 64 << 10;

/// A document the loader parsed, and laid out unless it's a reload, moved into the state when its
/// `DocLoaded` arrives.
#[derive(Clone)]
pub struct Prepared(Arc<Document>);

impl Prepared {
    /// The document, unless the message was cloned meanwhile.
    pub(super) fn take(self) -> Option<Document> {
        Arc::into_inner(self.0)
    }
}

impl fmt::Debug for Prepared {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Prepared({})", self.0.source.name())
    }
}

impl PartialEq for Prepared {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}

impl Eq for Prepared {}

/// A loaded `msg` with its document prepared, unless ada has the text already.
pub fn prepare(msg: Msg, how: &Prepare) -> Msg {
    let Msg::DocLoaded {
        path,
        mtime,
        text,
        vault,
        embeds,
        ..
    } = msg
    else {
        return msg;
    };
    let known = (how.known.as_ref()).is_some_and(|(t, e)| **t == *text && *e == embeds);
    // left to `update`, which parses only what changed (RLD-004); not stdin with escapes, which it
    // would parse whole
    let as_read = |t: &Text| FileType::Markdown.parses_as_read(path.as_path(), t);
    let reparse = how.reparse
        && embeds.is_empty()
        && (how.known.as_ref()).is_some_and(|(t, _)| {
            crate::doc::may_reparse(t, &text, how.flavor.dialect(vault))
                && as_read(t)
                && as_read(&text)
        });
    let doc = (!known && !reparse).then(|| {
        let (glyphs, params) = (&how.glyphs, how.params);
        let head = how.head.filter(|_| how.lay_out && text.len() >= HEAD_FROM);
        let read = (how.forced, how.flavor.dialect(vault), embeds.clone(), head);
        let (p, t) = (path.clone(), text.clone());
        if !how.lay_out {
            let mut doc = Document::parsed(p, mtime, t, glyphs, params, 0, read);
            doc.set_sorts(|t| how.sorts.get(t as usize).copied().flatten());
            return Prepared(Arc::new(doc));
        }
        let mut doc = Document::new(p, mtime, t, glyphs, params, 0, read);
        if doc.set_sorts(|t| how.sorts.get(t as usize).copied().flatten()) {
            doc.relayout_now(glyphs, params);
        }
        Prepared(Arc::new(doc))
    });
    Msg::DocLoaded {
        path,
        mtime,
        text,
        vault,
        embeds,
        doc: Computed(doc),
    }
}

/// What a navigation let go of, freed on the loader (O-034): documents, layouts and searchable
/// texts. A 2 MB note's take ~1 ms, which the frame it leaves for would wait for.
#[derive(Clone)]
pub struct Discarded(Arc<Vec<Discard>>);

/// One of them, whatever it is.
pub(super) type Discard = Box<dyn Any + Send + Sync>;

impl Discarded {
    /// The command that frees `discards`, if there are any.
    pub(super) fn cmd(discards: Vec<Discard>) -> Option<Cmd> {
        (!discards.is_empty()).then(|| Cmd::Discard(Self(Arc::new(discards))))
    }
}

impl fmt::Debug for Discarded {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Discarded({})", self.0.len())
    }
}

impl PartialEq for Discarded {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}

impl Eq for Discarded {}

/// What the loader is asked to do.
pub enum Job {
    /// Load a document, prepared so.
    Load(Source, Box<Prepare>),
    /// Watch a file, with the time of its text on screen, the notes it transcludes, and whether
    /// it's followed ([`Watcher::watch`]).
    Watch(PathBuf, Option<u64>, Files, bool),
    Unwatch,
    Discard(Discarded),
    /// Read a followed file on from the text ada holds of it ([`read_on`]).
    ReadOn(PathBuf, Text),
}

/// Start the loader: it reads, parses and lays out each document it's sent (a reload parsed
/// only, [`Prepare::lay_out`]), in order, and posts its `DocLoaded` or `DocFailed` to `tx`, and
/// what failed of one that loaded ([`Load::warning`](super::effects::Load)). It
/// finds the notes a note embeds with `resolver`. Between loads it moves the watch, whose
/// `FileChanged` goes to `tx` too, but after a reload not before the file has rested
/// (RLD-012), reads a followed file on, which posts `Appended`, and frees
/// what's discarded.
pub fn spawn_worker(
    stdin: Stdin,
    resolver: Arc<dyn Resolver + Send + Sync>,
    tx: Sender<Msg>,
) -> Sender<Job> {
    let (jobs, rx) = mpsc::channel::<Job>();
    thread::spawn(move || {
        let mut watcher = Watcher::new(tx.clone());
        let mut read_to = None;
        // when the reload began that the next watch comes after
        let mut reloading: Option<Instant> = None;
        for job in rx {
            match job {
                Job::Load(source, how) => {
                    reloading = (!how.lay_out).then(Instant::now);
                    let loaded = load_with(source, &how, &stdin, &*resolver);
                    for msg in iter::once(prepare(loaded.msg, &how)).chain(loaded.warning) {
                        if tx.send(msg).is_err() {
                            return;
                        }
                    }
                }
                Job::Watch(path, mtime, embeds, followed) => {
                    // laid out and installed too by now, as `update` asks for the watch after that
                    let took = reloading.take().map(|from| from.elapsed());
                    let rest = rest_after(took.unwrap_or_default());
                    watcher.watch(path, mtime, embeds, followed, rest);
                }
                Job::Unwatch => watcher.unwatch(),
                Job::Discard(discarded) => drop(discarded),
                Job::ReadOn(path, text) => {
                    let (msg, more) = read_on(&path, &text, &mut read_to);
                    let more = more.then(|| more_of(path));
                    for msg in iter::once(msg).chain(more) {
                        if tx.send(msg).is_err() {
                            return;
                        }
                    }
                }
            }
        }
    });
    jobs
}

impl State {
    /// Load `source`, prepared for the screen as it is now, and where it opens at its `top`, for
    /// the frame there first; with nothing on screen, at once.
    pub(super) fn load_cmd(&self, source: Source, top: bool) -> Cmd {
        let known = self
            .doc
            .iter()
            .chain(&self.cache)
            .find(|d| d.source == source)
            .map(|d| (d.text.clone(), d.embeds.clone()));
        let on_screen = self.doc.as_ref().filter(|d| d.source == source);
        let mut origin = None;
        let mut made = source.derived().filter(|_| on_screen.is_none());
        while let (None, Some(derived)) = (&origin, made) {
            origin = (self.doc.iter().chain(&self.cache))
                .find(|d| d.source == derived.from)
                .map(|d| (d.source.clone(), d.text.clone()));
            made = derived.from.derived();
        }
        let sorts = on_screen.map(Document::sorts).unwrap_or_default();
        let prepare = Prepare {
            params: self.params(),
            glyphs: self.theme.glyphs.clone(),
            sorts,
            known,
            origin,
            forced: self.config.forced_type(&source),
            flavor: self.config.flavor,
            lay_out: on_screen.is_none(),
            head: self.head_rows(usize::MAX).filter(|_| top),
            reparse: on_screen.is_some_and(|d| {
                d.filetype == FileType::Markdown
                    && d.embeds.is_empty()
                    && d.text.len() >= REPARSE_FROM
            }),
        };
        Cmd::LoadDoc {
            source,
            prepare: Box::new(prepare),
            wait: self.doc.is_none(),
        }
    }

    /// Whether a navigation waits for its document. In the interactive loop, what would start
    /// another load waits too (O-32).
    pub fn loading(&self) -> bool {
        self.nav.is_some()
    }
}
