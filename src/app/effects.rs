//! The effect runner: executes [`Cmd`]s and turns their results into messages. This and the
//! input thread are the only places that touch the outside world.

use std::ffi::{OsStr, OsString};
use std::fs;
use std::io::{self, Read};
use std::mem;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Sender};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use ada_tlv::utf16::{self, Decoder};

use super::load;
use super::{Cmd, Computed, Msg};
use crate::config;
use crate::doc::{Vault, embed};
use crate::filetype::FileType;
use crate::git;
use crate::hexview::{self, Told};
use crate::highlight::{self, Request};
use crate::images::{self, mtime_of};
use crate::links::{BuiltinResolver, LocalTarget, Resolver};
use crate::source::{Derived, Source};
use crate::stdin::{Chunk, Chunks, Utf16};
use crate::text::{Tail, Text};
use crate::utf8;

pub struct Effects {
    /// stdin, served for the path `-`: what was read of it at startup, then its lines as
    /// [`Effects::read_rest`]'s thread reads them and a load or a take takes them (PGR-008,
    /// FEAT-027). The loader shares it.
    stdin: Stdin,
    /// The rest of stdin, read on a thread once the workers start.
    rest: Option<StdinRest>,
    /// The highlight worker's queue; without a worker, highlighting runs inline.
    highlight: Option<Sender<Request>>,
    /// Shared with the loader, which resolves a note's embeds with it (OBS-007).
    resolver: Arc<dyn Resolver + Send + Sync>,
    /// The folder of its worktree git pages from (`$GIT_PREFIX`), whose diff's paths on stdin
    /// may be from there (FEAT-031).
    git_prefix: Option<PathBuf>,
    /// Where git runs post their results; without it, git runs inline.
    git: Option<Sender<Msg>>,
    /// Where a document's links, resolved on a thread of their own, post; without it, they're
    /// resolved inline. A vault's first alias lookup reads every note's front matter (RLD-001).
    links: Option<Sender<Msg>>,
    /// The terminal's image support, as the probe found it (or, replaying live, `Msg::Graphics`
    /// gave it). Without it, images are encoded as half-blocks.
    encoder: Option<images::Encoder>,
    /// The image worker's queue; without a worker, images are decoded inline.
    images: Option<Sender<images::Job>>,
    /// Where the image worker, started once the probe has answered, posts its results.
    image_results: Option<Sender<Msg>>,
    /// Where the loader posts documents, and its watcher the changes to the file on screen;
    /// without it, documents are read inline and parsed in `update`, and nothing is watched.
    loads: Option<Sender<Msg>>,
    /// The loader's queue, from the first watch or navigation on.
    loader: Option<Sender<load::Job>>,
    /// The file watched, and which file its name held then (FEAT-027): a followed file whose name
    /// holds another since, rotated, is read again whole rather than on from its end.
    watched: Option<(PathBuf, Option<FileId>)>,
}

impl Effects {
    pub fn new(stdin: Option<Text>) -> Self {
        Self {
            stdin: Arc::new(Mutex::new(Feed {
                text: stdin,
                ..Feed::default()
            })),
            rest: None,
            highlight: None,
            resolver: Arc::new(BuiltinResolver),
            git_prefix: None,
            git: None,
            links: None,
            encoder: None,
            images: None,
            image_results: None,
            loads: None,
            loader: None,
            watched: None,
        }
    }

    /// Read `rest`, the rest of stdin after what the viewer shows, once the workers start: its
    /// first frame doesn't wait for a long input (PGR-008), nor for one that hasn't ended
    /// (FEAT-027). As bytes arrive, `StdinGrew` says so, once until a load of `-` takes them
    /// (`stdin_for`); and once more when it ends.
    pub fn read_rest(&mut self, rest: StdinRest) {
        self.rest = Some(rest);
    }

    /// Resolve links with `resolver` in place of the built-in rules.
    pub fn set_resolver(&mut self, resolver: impl Resolver + Send + Sync + 'static) {
        self.resolver = Arc::new(resolver);
    }

    /// Git pages from `prefix`, a folder of its worktree, its `$GIT_PREFIX` (FEAT-031): a diff
    /// on stdin may name its paths from there.
    pub fn set_git_prefix(&mut self, prefix: PathBuf) {
        self.git_prefix = Some(prefix);
    }

    /// Encode images with `encoder`: on a worker, once [`Effects::spawn_workers`] has run.
    pub fn set_encoder(&mut self, encoder: images::Encoder) {
        if let Some(tx) = &self.image_results {
            self.images = Some(images::spawn_worker(encoder, tx.clone()));
        }
        self.encoder = Some(encoder);
    }

    fn encoder(&mut self) -> &images::Encoder {
        self.encoder.get_or_insert_with(images::Encoder::halfblocks)
    }

    /// Start the worker threads, which post their results to `tx`.
    pub fn spawn_workers(&mut self, tx: &Sender<Msg>) {
        self.highlight = Some(highlight::spawn_worker(tx.clone()));
        self.git = Some(tx.clone());
        self.links = Some(tx.clone());
        self.image_results = Some(tx.clone());
        if let Some(encoder) = self.encoder.take() {
            self.set_encoder(encoder);
        }
        self.loads = Some(tx.clone());
        if let Some(rest) = self.rest.take() {
            let (stdin, tx) = (Arc::clone(&self.stdin), tx.clone());
            thread::spawn(move || feed(rest, &stdin, &tx));
        }
    }

    /// Queue `job` for the loader, started on the first; the job back when there is none to take
    /// it. One that panicked is replaced at the next job, so the file is watched again from the
    /// next load on.
    fn hand_over(&mut self, job: load::Job) -> Option<load::Job> {
        let Some(tx) = &self.loads else {
            return Some(job);
        };
        let loader = self.loader.get_or_insert_with(|| {
            let (stdin, resolver) = (Arc::clone(&self.stdin), Arc::clone(&self.resolver));
            load::spawn_worker(stdin, resolver, tx.clone())
        });
        let mpsc::SendError(job) = loader.send(job).err()?;
        self.loader = None;
        Some(job)
    }

    /// Run one command. Quick ones answer right away; slow ones go to a worker, which posts
    /// its result to the message channel.
    pub fn run(&mut self, cmd: Cmd) -> Option<Msg> {
        match cmd {
            Cmd::LoadDoc {
                source,
                prepare,
                wait,
            } => {
                // with nothing on screen there is nothing to answer meanwhile: read it here
                let job = load::Job::Load(source, prepare);
                let job = if wait { Some(job) } else { self.hand_over(job) };
                let Some(load::Job::Load(source, how)) = job else {
                    return None;
                };
                let loaded = load_with(source, &how, &self.stdin, &*self.resolver);
                // taken once the document is
                if let (Some(tx), Some(warning)) = (&self.loads, loaded.warning) {
                    let _ = tx.send(warning);
                }
                Some(loaded.msg)
            }
            Cmd::Highlight(job) => match &self.highlight {
                Some(worker) if job.first.is_none() => match worker.send(Request::Job(job)) {
                    Err(mpsc::SendError(Request::Job(job))) => Some(job.run()),
                    _ => None,
                },
                _ => Some(job.run()),
            },
            Cmd::HighlightOnly(epoch) => {
                if let Some(worker) = &self.highlight {
                    let _ = worker.send(Request::Only(epoch));
                }
                None
            }
            Cmd::ResolveLinks {
                doc_gen,
                targets,
                commit,
            } => {
                let (resolver, prefix) = (Arc::clone(&self.resolver), self.git_prefix.clone());
                let resolve = move || {
                    let mut targets = targets;
                    if let Some(commit) = commit {
                        from_top_of(&commit, &mut targets);
                    } else if let Some(prefix) = &prefix {
                        crate::links::from_git_prefix(&mut targets, Path::new(""), prefix);
                    }
                    Msg::LinksResolved {
                        doc_gen,
                        resolved: (targets.iter())
                            .map(|(source, t)| resolver.resolve(source, t))
                            .collect(),
                    }
                };
                match &self.links {
                    Some(tx) => {
                        let tx = tx.clone();
                        thread::spawn(move || tx.send(resolve()));
                        None
                    }
                    None => Some(resolve()),
                }
            }
            Cmd::OpenWithSystem(target) => {
                open_with_system(&target).err().map(|e| Msg::OpenFailed {
                    target: target.to_string_lossy().into_owned(),
                    error: e.to_string(),
                })
            }
            Cmd::RunGit { doc_gen, path } => self.run_git(move || {
                git::run(&path).map(|d| Msg::GitDiff {
                    doc_gen,
                    untracked: d.untracked,
                    total: d.total.into(),
                    unstaged: d.unstaged.into(),
                })
            }),
            Cmd::GitSince {
                doc_gen,
                path,
                commit,
            } => self.run_git(move || {
                let diff = git::since(&path, &commit);
                Some(Msg::GitSince {
                    doc_gen,
                    commit,
                    known: diff.is_some(),
                    diff: diff.unwrap_or_default().into(),
                })
            }),
            // a few `stat`s: a thread for them would take longer to start
            Cmd::FindRepo { doc_gen, file } => {
                git::may_have_commits(file.as_deref()).then_some(Msg::InRepo { doc_gen })
            }
            Cmd::ProbeImages { doc_gen, paths } => Some(Msg::ImagesProbed {
                doc_gen,
                probes: paths.iter().map(|p| images::probe(p)).collect(),
            }),
            Cmd::DecodeImage(job) => {
                let job = match &self.images {
                    Some(worker) => worker.send(job).err()?.0,
                    None => job,
                };
                Some(job.run(self.encoder()))
            }
            Cmd::Watch {
                path,
                mtime,
                embeds,
            } => {
                self.watched = Some((path.clone(), file_id(&path)));
                self.hand_over(load::Job::Watch(path, mtime, embeds));
                None
            }
            Cmd::Unwatch => {
                self.hand_over(load::Job::Unwatch);
                None
            }
            // without a loader, freed here
            Cmd::Discard(discarded) => {
                self.hand_over(load::Job::Discard(discarded));
                None
            }
            Cmd::TakeStdin => Some(take_stdin(&self.stdin, self.loads.as_ref())),
            Cmd::ReadOn { path, from } => {
                let was = (self.watched.as_ref()).and_then(|(p, id)| (*p == path).then_some(*id));
                let now = file_id(&path);
                // rotated: another file under the name, read again whole
                if was
                    .flatten()
                    .is_some_and(|was| now.is_some_and(|now| now != was))
                {
                    self.watched = Some((path.clone(), now));
                    return Some(Msg::Appended {
                        path: Source::File(path),
                        from: u64::MAX,
                        more: Tail::default(),
                    });
                }
                Some(read_on(&path, from, self.loads.as_ref()))
            }
            Cmd::ReadConfig(path) => Some(match config::read(&path) {
                Ok(text) => Msg::ConfigRead {
                    path,
                    text: text.into(),
                },
                Err(e) => Msg::ConfigFailed {
                    error: format!("can't read {}: {e}", path.display()),
                },
            }),
            // The terminal's: the interactive loop runs them, and a replay never does.
            Cmd::SpawnEditor { .. }
            | Cmd::Osc52(_)
            | Cmd::Mouse(_)
            | Cmd::WriteConfig { .. }
            | Cmd::Suspend
            | Cmd::Quit => None,
        }
    }

    /// Run git for the gutter, off the UI thread once the workers have started.
    fn run_git(&self, diff: impl FnOnce() -> Option<Msg> + Send + 'static) -> Option<Msg> {
        let Some(tx) = self.git.clone() else {
            return diff();
        };
        thread::spawn(move || diff().map(|msg| tx.send(msg)));
        None
    }
}

/// The paths of `commit`'s diff, shown from a hash (ACT-005), from the top of the worktree it's in:
/// the hash's own folder may have a file of the same name. They stay as they are where git
/// doesn't say.
fn from_top_of(commit: &str, targets: &mut [(PathBuf, LocalTarget)]) {
    let file = (targets.first()).map(|(source, _)| source.clone());
    let Some(top) = git::top(file.as_deref(), commit) else {
        return;
    };
    for (source, target) in targets {
        if let LocalTarget::Exact(path) = target {
            *path = top.join(&*path).to_string_lossy().into_owned();
            *source = PathBuf::new();
        }
    }
}

/// Hand a file or URL to the desktop's opener, detached from the terminal.
#[cfg(not(windows))]
fn open_with_system(target: &OsStr) -> std::io::Result<()> {
    use std::process::{Command, Stdio};

    let opener = if cfg!(target_os = "macos") {
        "open"
    } else {
        "xdg-open"
    };
    let mut child = Command::new(opener)
        .arg(target)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()?;
    // Reap it whenever it exits, so it doesn't linger as a zombie.
    thread::spawn(move || child.wait());
    Ok(())
}

/// Hand a file or URL to the shell's opener, `ShellExecuteW`, on a thread of its own: it can
/// take a moment, and the handler it starts may need COM. Like `xdg-open`'s exit status, its
/// result goes unread.
#[cfg(windows)]
fn open_with_system(target: &OsStr) -> std::io::Result<()> {
    use std::os::windows::ffi::OsStrExt;
    use std::ptr::{null, null_mut};
    use windows_sys::Win32::System::Com::{
        COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE, CoInitializeEx, CoUninitialize,
    };
    use windows_sys::Win32::UI::Shell::ShellExecuteW;
    use windows_sys::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;

    // a file in Windows' separators: a link's `img/a.png` joins its note's `C:\notes` as is
    let file = Path::new(target).is_absolute();
    let (slash, backslash) = (u16::from(b'/'), u16::from(b'\\'));
    let target: Vec<u16> = target
        .encode_wide()
        .map(|c| if file && c == slash { backslash } else { c })
        .chain([0])
        .collect();
    thread::Builder::new().name("open".into()).spawn(move || {
        let com = (COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE) as u32;
        // SAFETY: `target` is NUL-terminated UTF-16 that outlives the call, the other pointers
        // may be null (the default verb, no parameters, no directory), and COM is released
        // only when this thread's initialization succeeded.
        unsafe {
            let init = CoInitializeEx(null(), com);
            ShellExecuteW(
                null_mut(),
                null(),
                target.as_ptr(),
                null(),
                null(),
                SW_SHOWNORMAL,
            );
            if init >= 0 {
                CoUninitialize();
            }
        }
    })?;
    Ok(())
}

/// Stdin, shared by the UI thread's effects, the loader and the thread reading its rest.
pub(crate) type Stdin = Arc<Mutex<Feed>>;

/// Stdin as the documents read it, and the bytes read past that (FEAT-027).
#[derive(Debug, Default)]
pub(crate) struct Feed {
    /// What a load of `-` reads: the input's whole lines taken so far, as text.
    text: Option<Text>,
    /// Bytes read since, not taken yet: those from `start` on. A take moves `start` past its
    /// lines rather than moving the bytes after them, which a fast pipe's takes did over and
    /// over, until half the bytes are taken.
    pending: Vec<u8>,
    start: usize,
    /// The input has ended, or reached [`MAX_DOC_BYTES`], or failed: what was read stands.
    ended: bool,
    /// A `StdinGrew` is on its way that no load has answered yet.
    told: bool,
    /// The text isn't the one a document has with more after it, but another since: a view, which
    /// is read again whole (ACT-024).
    replaced: bool,
}

impl Feed {
    /// The bytes read and not taken yet.
    fn waiting(&self) -> &[u8] {
        &self.pending[self.start..]
    }

    /// Post `StdinGrew` to `tx`, unless one is on its way.
    fn tell(&mut self, tx: &Sender<Msg>) {
        if !mem::replace(&mut self.told, true) {
            let _ = tx.send(Msg::StdinGrew { ended: false });
        }
    }
}

fn lock(stdin: &Stdin) -> MutexGuard<'_, Feed> {
    stdin.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The rest of stdin, after what the viewer shows of it at first.
pub struct StdinRest {
    pub input: Chunks,
    pub shown: Shown,
    /// The type `-l` gives it.
    pub forced: Option<FileType>,
}

/// What the viewer shows of stdin at first.
pub enum Shown {
    /// Its whole lines, as text: the bytes read `past` them, and all the bytes read, when more of them
    /// may tell that it is a view ([`hexview::tell`]).
    Text {
        past: Vec<u8>,
        unsure: Option<Vec<u8>>,
    },
    /// The view of all the bytes read.
    View(Vec<u8>),
}

/// Read the rest of stdin into `stdin`'s feed, posting `StdinGrew` to `tx` when bytes arrive and
/// nothing told of them yet, and when it ends.
fn feed(rest: StdinRest, stdin: &Stdin, tx: &Sender<Msg>) {
    let StdinRest {
        mut input,
        shown,
        forced,
    } = rest;
    let read = match shown {
        Shown::Text { past, unsure } => feed_text(&mut input, past, unsure, forced, stdin, tx),
        Shown::View(read) => Some(read),
    };
    if let Some(read) = read {
        feed_view(&mut input, read, forced, stdin, tx);
    }
    lock(stdin).ended = true;
    let _ = tx.send(Msg::StdinGrew { ended: true });
}

/// [`feed`] of text: until its end, or until what comes tells that it is a view (ACT-024), which it
/// puts in the text's place. Then the bytes read, all of those the view is of.
fn feed_text(
    input: &mut Chunks,
    past: Vec<u8>,
    mut unsure: Option<Vec<u8>>,
    forced: Option<FileType>,
    stdin: &Stdin,
    tx: &Sender<Msg>,
) -> Option<Vec<u8>> {
    {
        let mut feed = lock(stdin);
        feed.pending = past;
        if !feed.pending.is_empty() {
            feed.tell(tx);
        }
    }
    loop {
        let mut bytes = match input.next(None) {
            Ok(Chunk::Bytes(bytes)) => bytes,
            Ok(_) => Vec::new(),
            // failing, what was read stands
            Err(_) => return None,
        };
        let ended = bytes.is_empty();
        if let Some(mut read) = unsure.take() {
            read.extend_from_slice(&bytes);
            match hexview::tell(&read, ended, forced) {
                Told::View => match hexview::show_read(&read, forced) {
                    Ok(view) => {
                        show(view.text, stdin, tx);
                        return view.whole.then_some(read);
                    }
                    // it stays text
                    Err(error) => fail(error, tx),
                },
                Told::Unsure => unsure = Some(read),
                Told::Text => {}
            }
        }
        if ended {
            return None;
        }
        let mut feed = lock(stdin);
        let had = feed.text.as_ref().map_or(0, |t| t.len()) + feed.waiting().len();
        // past the cap, what was read stands
        let room = (MAX_DOC_BYTES as usize).saturating_sub(had);
        let over = bytes.len() > room;
        bytes.truncate(room);
        match feed.waiting().is_empty() {
            true => (feed.pending, feed.start) = (bytes, 0),
            false => feed.pending.extend_from_slice(&bytes),
        }
        feed.tell(tx);
        if over {
            return None;
        }
    }
}

/// The least time between two views of a pipe that goes on, whatever time they take to make.
const VIEW_EVERY: Duration = Duration::from_millis(250);

/// [`feed`] of a view, which shows all of the bytes `read`: made again of all that came, a fifth of the
/// time at most, until the input ends or there is more than shows.
fn feed_view(
    input: &mut Chunks,
    mut read: Vec<u8>,
    forced: Option<FileType>,
    stdin: &Stdin,
    tx: &Sender<Msg>,
) {
    let mut due = Instant::now() + VIEW_EVERY;
    // past what is shown, always
    let mut enough = hexview::ENOUGH.max(2 * read.len());
    let (mut grew, mut ended) = (false, false);
    while !ended {
        while !ended && read.len() < enough {
            let wait = grew.then(|| due.saturating_duration_since(Instant::now()));
            match input.next(wait) {
                Ok(Chunk::Bytes(bytes)) => {
                    read.extend_from_slice(&bytes);
                    grew = true;
                }
                Ok(Chunk::Paused) => break,
                // failing, what was read stands
                Ok(Chunk::Ended) | Err(_) => ended = true,
            }
        }
        if !mem::take(&mut grew) {
            continue;
        }
        let from = Instant::now();
        match hexview::show_read(&read, forced) {
            Ok(view) => {
                show(view.text, stdin, tx);
                if !view.whole {
                    return;
                }
            }
            // the last one stands
            Err(error) => return fail(error, tx),
        }
        due = Instant::now() + VIEW_EVERY.max(4 * from.elapsed());
        enough = enough.max(2 * read.len());
    }
}

/// Put `view` in the place of stdin's text.
fn show(view: String, stdin: &Stdin, tx: &Sender<Msg>) {
    let mut feed = lock(stdin);
    feed.text = Some(view.into());
    (feed.pending, feed.start) = (Vec::new(), 0);
    feed.replaced = true;
    feed.tell(tx);
}

/// Say why there is no view of stdin.
fn fail(error: String, tx: &Sender<Msg>) {
    let path = Source::Stdin;
    let _ = tx.send(Msg::DocFailed { path, error });
}

/// What a load of `source` reads for stdin: stdin's text with the whole lines read since taken
/// onto it ([`take_stdin`]); for a file, nothing.
pub(crate) fn stdin_for(stdin: &Stdin, source: &Source) -> Option<Text> {
    if !source.is_stdin() {
        return None;
    }
    let mut feed = lock(stdin);
    feed.replaced = false;
    take(&mut feed, usize::MAX);
    feed.text.clone()
}

/// The most of stdin one `Appended` takes (FEAT-027): its lines are laid out on the UI thread,
/// ~2 ms a MB, so a fast pipe's goes a frame's worth at a time, the screen drawn and keys read
/// in between, rather than read whole again on the loader's thread, which lexed and laid out
/// a pipe twice over as it outgrew each read.
const TAKE: usize = 4 << 20;

/// Take the whole lines read of stdin since it was last read, or all of it once it has ended,
/// onto its text (FEAT-027), [`TAKE`] at most: `Appended` with them, even when there were none.
/// When more is left, `StdinGrew` is posted to `tx` for it, behind what's queued.
pub(crate) fn take_stdin(stdin: &Stdin, tx: Option<&Sender<Msg>>) -> Msg {
    let mut feed = lock(stdin);
    // no document's text, so it is read again whole, by a load that answers what was told
    if feed.replaced {
        return Msg::Appended {
            path: Source::Stdin,
            from: u64::MAX,
            more: Tail::default(),
        };
    }
    let from = feed.text.as_ref().map_or(0, |t| t.len());
    if take(&mut feed, TAKE)
        && let Some(tx) = tx
    {
        feed.told = true;
        let _ = tx.send(Msg::StdinGrew { ended: false });
    }
    Msg::Appended {
        path: Source::Stdin,
        from: from as u64,
        more: Tail {
            text: feed.text.clone().unwrap_or_default(),
            from,
        },
    }
}

/// Which file a name holds: its device and inode. `None` where ada doesn't tell (Windows), or
/// for a name that holds none.
type FileId = (u64, u64);

fn file_id(path: &Path) -> Option<FileId> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        fs::metadata(path).ok().map(|m| (m.dev(), m.ino()))
    }
    #[cfg(not(unix))]
    {
        let _ = path;
        None
    }
}

/// The whole lines a followed file grew by past the first `from` bytes of its text (FEAT-027), [`TAKE`] at
/// most but for a line longer than that: `Appended`. When more is left, `FileChanged` is posted
/// to `tx` for it, behind what's queued. A byte order mark at the file's start isn't in its text, so
/// `from` is that much further on in the file (PAR-029). A file shorter than that was truncated or replaced:
/// `Appended` from `u64::MAX`, which no document's text is, reads it again whole, as `tail -F`
/// reads it; [`Effects::run`] tells a replaced one as long or longer by its inode. So does one in UTF-16,
/// whose text is as long as none of its bytes.
pub(crate) fn read_on(path: &Path, from: u64, tx: Option<&Sender<Msg>>) -> Msg {
    let appended = |from, more: String| Msg::Appended {
        path: Source::File(path.to_owned()),
        from,
        more: Tail {
            text: more.into(),
            from: 0,
        },
    };
    let read = (|| {
        let mut file = fs::File::open(path)?;
        let len = file.metadata()?.len();
        let mut start = Vec::new();
        (&mut file)
            .take(utf16::SAMPLE as u64)
            .read_to_end(&mut start)?;
        let at = from + utf8::mark_len(&start) as u64;
        if len < at || Decoder::of(&start).is_some() {
            return Ok(None);
        }
        io::Seek::seek(&mut file, io::SeekFrom::Start(at))?;
        let left = (len - at).min(MAX_DOC_BYTES.saturating_sub(at));
        let mut bytes = Vec::new();
        (&mut file)
            .take(left.min(TAKE as u64))
            .read_to_end(&mut bytes)?;
        // a line longer than a take is read whole
        if !bytes.contains(&b'\n') && (bytes.len() as u64) < left {
            (&mut file)
                .take(left - bytes.len() as u64)
                .read_to_end(&mut bytes)?;
        }
        let whole = memchr::memrchr(b'\n', &bytes).map_or(0, |nl| nl + 1);
        let more =
            left > whole as u64 && bytes[whole..].contains(&b'\n') || (bytes.len() as u64) < left;
        bytes.truncate(whole);
        Ok::<_, io::Error>(Some((bytes, more)))
    })();
    match read {
        Ok(Some((bytes, more))) => {
            if more && let Some(tx) = tx {
                let _ = tx.send(Msg::FileChanged {
                    path: path.to_owned(),
                    mtime: None,
                });
            }
            appended(from, utf8::lossy(bytes))
        }
        Ok(None) => appended(u64::MAX, String::new()),
        // gone for a moment, as a file is while it's replaced: the next change reads it
        Err(_) => appended(from, String::new()),
    }
}

/// Take [`take_stdin`]'s lines onto the feed's text, `max` bytes of them at most but for a line
/// longer than that: whether whole lines are left.
fn take(feed: &mut Feed, max: usize) -> bool {
    feed.told = false;
    let last = |bytes: &[u8]| memchr::memrchr(b'\n', bytes).map(|nl| nl + 1);
    let first = |bytes: &[u8]| memchr::memchr(b'\n', bytes).map(|nl| nl + 1);
    let pending = feed.waiting();
    let whole = match pending.len() <= max {
        true if feed.ended => pending.len(),
        true => last(pending).unwrap_or(0),
        false => last(&pending[..max])
            .or_else(|| first(pending))
            .unwrap_or(if feed.ended { pending.len() } else { 0 }),
    };
    if whole == 0 {
        return false;
    }
    let lines = &feed.pending[feed.start..feed.start + whole];
    // a newline never falls inside a character, nor inside an escape that it would end; in the
    // room past the text, so that a document that shows it takes the longer text uncopied
    let text = feed.text.get_or_insert_default();
    // the input's start, without its byte order mark (PAR-029)
    let lines = match text.is_empty() {
        true => &lines[utf8::mark_len(lines)..],
        false => lines,
    };
    match utf8::str(lines) {
        Some(lines) => text.push_str(lines),
        None => text.push_str(&crate::stdin::text(lines.to_vec())),
    }
    feed.start += whole;
    if feed.start * 2 >= feed.pending.len() {
        feed.pending.drain(..feed.start);
        feed.start = 0;
    }
    let left = feed.waiting();
    !left.is_empty() && (feed.ended || memchr::memchr(b'\n', left).is_some())
}

/// Read `source` as `how` says, or make it from the document it's from (ADR-53): `DocLoaded` or
/// `DocFailed`.
pub(crate) fn load_with(
    source: Source,
    how: &load::Prepare,
    stdin: &Stdin,
    resolver: &dyn Resolver,
) -> Load {
    let Some(derived) = source.derived() else {
        let text = stdin_for(stdin, &source);
        return load_doc(source, text.as_ref(), resolver, how.forced);
    };
    Load::from(match derive(derived, how.origin.as_ref(), stdin) {
        Ok(text) => Msg::DocLoaded {
            path: source,
            mtime: None,
            text: text.into(),
            vault: Vault::None,
            embeds: Default::default(),
            doc: Computed(None),
        },
        Err(error) => Msg::DocFailed {
            path: source,
            error,
        },
    })
}

/// The text of `derived`, made from its origin's: what the viewer `held` of it, or else what the
/// file holds now, what is read of stdin so far, or that of the document it is made from in turn.
fn derive(
    derived: &Derived,
    held: Option<&(Source, Text)>,
    stdin: &Stdin,
) -> Result<String, String> {
    let origin = match (held, &derived.from) {
        (Some((source, text)), from) if source == from => text.clone(),
        (_, Source::File(path)) => match read_whole(path) {
            Ok(bytes) => utf8::lossy(utf8::unmarked(bytes)).into(),
            Err(e) => return Err(format!("{}: {e}", path.display())),
        },
        // as the documents have it: what came since waits for stdin's own to take it
        (_, Source::Stdin) => lock(stdin).text.clone().unwrap_or_default(),
        (_, Source::Derived(from)) => derive(from, held, stdin)?.into(),
    };
    derived.derive(&origin)
}

/// Read a document: `DocLoaded` with its text, or `DocFailed`. An image has no text, and that of a
/// file that isn't text, or that `-l`'s type, `forced`, asks a view of, is its view (ACT-006). A
/// note comes with the notes its embeds name, found by `resolver`, to be transcluded (OBS-007).
pub fn load_doc(
    source: Source,
    stdin: Option<&Text>,
    resolver: &dyn Resolver,
    forced: Option<FileType>,
) -> Load {
    let Load { msg, warning } = load_doc_head(source, stdin, None, forced);
    let msg = match msg {
        Msg::DocLoaded {
            path,
            mtime,
            text,
            vault,
            doc,
            ..
        } => {
            let embeds = match path.file().map(|f| (f, FileType::by_path(f))) {
                Some((file, Some(FileType::Markdown))) if !hexview::is_view(&text) => {
                    embed::gather(file, &text, resolver)
                }
                _ => Default::default(),
            };
            Msg::DocLoaded {
                path,
                mtime,
                text,
                vault,
                embeds,
                doc,
            }
        }
        msg => msg,
    };
    Load { msg, warning }
}

/// What a load came to: `DocLoaded` or `DocFailed`.
#[derive(Debug)]
pub struct Load {
    pub msg: Msg,
    /// The `DocFailed` to post after a `DocLoaded`: what failed of it, when it shows all the same. A text that
    /// `ada-hex` should have shown is one (ACT-026).
    pub warning: Option<Msg>,
}

impl From<Msg> for Load {
    fn from(msg: Msg) -> Load {
        Load { msg, warning: None }
    }
}

/// How much of a code or text file a preview reads: its first `lines` lines, and no more than
/// `bytes` of them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Head {
    pub lines: usize,
    pub bytes: usize,
}

/// [`load_doc`], reading only the `head` of a file that isn't markdown. A note is read whole: a
/// link's reference definition or a footnote can come after everything that uses it. A file
/// that is or may be markdown comes with the Obsidian vault it's in (ADR-45).
pub fn load_doc_head(
    source: Source,
    stdin: Option<&Text>,
    head: Option<Head>,
    forced: Option<FileType>,
) -> Load {
    let path = match source {
        Source::File(path) => path,
        Source::Stdin => {
            return Load::from(Msg::DocLoaded {
                path: Source::Stdin,
                mtime: None,
                text: stdin.cloned().unwrap_or_default(),
                vault: Vault::None,
                embeds: Default::default(),
                doc: Computed(None),
            });
        }
        // made by `load_with`, for the viewer alone
        Source::Derived(_) => {
            return Load::from(Msg::DocFailed {
                path: source,
                error: "made from another document, not read".into(),
            });
        }
    };
    // The time first: a write landing while we read leaves a newer time for the watcher.
    let mtime = mtime_of(&path);
    // a view asked for by `-l` is one of the file's bytes, an image's and a note's too
    let as_view = forced.is_some_and(|t| t.view_format().is_some());
    let filetype = FileType::by_path(&path).filter(|_| !as_view);
    let of_text = !matches!(filetype, Some(FileType::Image | FileType::Markdown));
    let loaded = |path, text, vault| Msg::DocLoaded {
        path: Source::File(path),
        mtime,
        text,
        vault,
        embeds: Default::default(),
        doc: Computed(None),
    };
    let failed = |path, error| Msg::DocFailed {
        path: Source::File(path),
        error,
    };
    let view = |path: &Path| hexview::show(path, forced, head.map(|h| h.lines));
    if of_text && hexview::takes_large(&path, forced) {
        return Load::from(match view(&path) {
            Ok(text) => loaded(path, text.into(), Vault::None),
            Err(error) => failed(path, error),
        });
    }
    let head = head.filter(|_| of_text);
    // The bytes read, and whether they show as a view. An image is read by the image worker; its
    // document is only its name.
    let read = match (&filetype, head) {
        (Some(FileType::Image), _) => fs::metadata(&path).map(|_| (Vec::new(), false)),
        (_, None) => read_whole(&path).map(|bytes| {
            let takes = |f: fn(&Path, &[u8], _) -> bool| f(&path, &bytes, forced);
            let takes = takes(hexview::takes) || takes(hexview::takes_text);
            (bytes, takes)
        }),
        (_, Some(head)) => read_start(&path, head, forced),
    };
    let (mut bytes, takes) = match read {
        Ok(read) => read,
        Err(e) => return failed(path, e.to_string()).into(),
    };
    let mut warning = None;
    if takes {
        match view(&path) {
            Ok(text) => return loaded(path, text.into(), Vault::None).into(),
            // text, which shows as it is without `ada-hex` too (ACT-026)
            Err(error) if hexview::is_written(&path, &bytes, forced) => {
                warning = Some(failed(path.clone(), error));
            }
            Err(error) => return failed(path, error).into(),
        }
    }
    if let Some(head) = head {
        // more may have been read to tell what it is
        bytes.truncate(head.bytes);
        cut_to_head(&mut bytes, head);
    }
    // only its name or only its text says it's markdown
    let vault = match filetype {
        Some(FileType::Markdown) | None => Vault::of(&path),
        Some(_) => Vault::None,
    };
    // the bytes read, where they were read to (MEM-028)
    let text = utf8::lossy(utf8::unmarked(bytes));
    let msg = loaded(path, text.into(), vault);
    Load { msg, warning }
}

/// The most bytes of a document ada reads, 4 GiB less one: its byte offsets are `u32`s, which
/// a longer text would wrap (PAR-001). Parsing even this much would take minutes and tens of GB.
pub const MAX_DOC_BYTES: u64 = u32::MAX as u64;

/// The error for a document over [`MAX_DOC_BYTES`].
pub fn too_large() -> io::Error {
    io::Error::new(
        io::ErrorKind::FileTooLarge,
        "4 GiB or more: ada reads documents under 4 GiB",
    )
}

/// Read the rest of `input` onto `bytes`, or fail with `FileTooLarge` once they pass
/// [`MAX_DOC_BYTES`], having read at most one byte past it.
pub fn read_capped(input: impl Read, bytes: &mut Vec<u8>) -> io::Result<()> {
    read_capped_at(input, bytes, MAX_DOC_BYTES)
}

/// [`read_capped`] at `cap`.
fn read_capped_at(input: impl Read, bytes: &mut Vec<u8>, cap: u64) -> io::Result<()> {
    let left = cap.saturating_sub(bytes.len() as u64);
    input.take(left + 1).read_to_end(bytes)?;
    if bytes.len() as u64 > cap {
        return Err(too_large());
    }
    Ok(())
}

/// A whole file, refused at once by its size when that is over [`MAX_DOC_BYTES`]; a file whose
/// size tells nothing, as a pipe's, is refused once it reads past it. Text in UTF-16 comes in UTF-8.
fn read_whole(path: &Path) -> io::Result<Vec<u8>> {
    let file = fs::File::open(path)?;
    let size = file.metadata().map_or(0, |m| m.len());
    if size > MAX_DOC_BYTES {
        return Err(too_large());
    }
    let mut bytes = Vec::with_capacity(size as usize);
    read_capped(file, &mut bytes)?;
    let bytes = utf8::from_utf16(bytes);
    // three bytes for two of Chinese
    if bytes.len() as u64 > MAX_DOC_BYTES {
        return Err(too_large());
    }
    Ok(bytes)
}

/// The first `head.bytes` of a file, at most [`MAX_DOC_BYTES`], for [`cut_to_head`] to cut, or as many as tell
/// whether it shows as a view, and whether it does ([`hexview::takes_start`]). Text in UTF-16 comes in UTF-8.
fn read_start(path: &Path, head: Head, forced: Option<FileType>) -> io::Result<(Vec<u8>, bool)> {
    let mut bytes = Vec::new();
    let mut file = fs::File::open(path)?;
    let most = (head.bytes as u64).min(MAX_DOC_BYTES);
    (&mut file).take(most).read_to_end(&mut bytes)?;
    if let Some(decoder) = Decoder::of(&bytes) {
        let mut text = Utf16::new(io::Cursor::new(bytes).chain(file), decoder);
        let mut bytes = Vec::new();
        (&mut text).take(most).read_to_end(&mut bytes)?;
        // how long the rest of it is there is no telling
        let size = Some(bytes.len() as u64).filter(|&read| read < most);
        let takes = hexview::takes_start(path, &mut bytes, &mut text, size, forced)?;
        return Ok((bytes, takes));
    }
    let read = bytes.len() as u64;
    let size = match read < most {
        true => Some(read),
        false => size_past(&file, read),
    };
    let takes = hexview::takes_start(path, &mut bytes, &mut file, size, forced)?;
    Ok((bytes, takes))
}

/// The size of `file`, `read` bytes of which were read; `None` where the system says less, as it does of
/// `/proc`'s.
pub(crate) fn size_past(file: &fs::File, read: u64) -> Option<u64> {
    let meta = file.metadata().ok()?;
    Some(meta.len()).filter(|&size| meta.is_file() && size >= read)
}

/// Cut text read up to `head.bytes` to its first `head.lines` lines, or else to its last whole
/// character.
pub fn cut_to_head(bytes: &mut Vec<u8>, head: Head) {
    if let Some((end, _)) = bytes
        .iter()
        .enumerate()
        .filter(|&(_, &b)| b == b'\n')
        .nth(head.lines.saturating_sub(1))
    {
        bytes.truncate(end + 1);
    } else if let Err(e) = std::str::from_utf8(bytes)
        && e.error_len().is_none()
    {
        bytes.truncate(e.valid_up_to());
    }
}

/// Split an editor setting the way a shell would: words, `'single'` and `"double"` quotes,
/// and backslash escapes, so `EDITOR="code --wait"` works (ADR-18). On Windows a backslash is
/// a path's separator, not an escape.
fn shell_words(s: &str) -> Vec<String> {
    let mut words = Vec::new();
    let mut word: Option<String> = None;
    let mut chars = s.chars();
    let mut quote = None;
    while let Some(c) = chars.next() {
        match (quote, c) {
            (None, c) if c.is_whitespace() => words.extend(word.take()),
            (None, '\'' | '"') => {
                quote = Some(c);
                word.get_or_insert_default();
            }
            (Some(q), c) if c == q => quote = None,
            (None | Some('"'), '\\') if !cfg!(windows) => {
                if let Some(next) = chars.next() {
                    word.get_or_insert_default().push(next);
                }
            }
            (_, c) => word.get_or_insert_default().push(c),
        }
    }
    words.extend(word);
    words
}

/// The command line that opens `file` at `line` in `editor` (a `$VISUAL` / `$EDITOR` value):
/// `+{line} {file}` for the editors that take it, `{file}:{line}` for helix, and just `{file}`
/// for the rest. Vim and its kin get `+{line}|normal! zt`: `line` is the first source line on
/// ada's screen, and a bare `+{line}` lands it partway down the window, so the editor would
/// show from lines above it. `vi` keeps the bare form, as nvi and busybox's have no `normal`.
/// `None` when the setting is blank.
pub fn editor_command(editor: &str, file: &Path, line: u32) -> Option<Vec<OsString>> {
    let mut argv: Vec<OsString> = shell_words(editor)
        .into_iter()
        .map(OsString::from)
        .collect();
    let program = Path::new(argv.first()?);
    // `nvim.exe` is nvim
    let program = if cfg!(windows) {
        program.file_stem()
    } else {
        program.file_name()
    }?
    .to_string_lossy();
    let plus = [
        "vi",
        "vim",
        "nvim",
        "gvim",
        "mvim",
        "view",
        "nano",
        "pico",
        "emacs",
        "emacsclient",
        "kak",
        "micro",
        "joe",
        "jed",
        "ne",
        "mg",
        "vis",
    ];
    if ["vim", "nvim", "gvim", "mvim", "view"].contains(&&*program) {
        argv.push(format!("+{line}|normal! zt").into());
        argv.push(file.into());
    } else if plus.contains(&&*program) {
        argv.push(format!("+{line}").into());
        argv.push(file.into());
    } else if program == "hx" || program == "helix" {
        let mut at = file.as_os_str().to_owned();
        at.push(format!(":{line}"));
        argv.push(at);
    } else {
        argv.push(file.into());
    }
    Some(argv)
}

/// The escape sequence that puts `text` on the clipboard (OSC 52). Inside tmux, the same again
/// wrapped for passthrough, for when tmux doesn't take OSC 52 itself.
pub fn osc52(text: &str, tmux: bool) -> String {
    let seq = format!("\x1b]52;c;{}\x07", base64(text.as_bytes()));
    if tmux {
        let wrapped = seq.replace('\x1b', "\x1b\x1b");
        format!("{seq}\x1bPtmux;{wrapped}\x1b\\")
    } else {
        seq
    }
}

fn base64(bytes: &[u8]) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let b = [
            chunk[0],
            *chunk.get(1).unwrap_or(&0),
            *chunk.get(2).unwrap_or(&0),
        ];
        let n = u32::from(b[0]) << 16 | u32::from(b[1]) << 8 | u32::from(b[2]);
        for i in 0..4 {
            if i <= chunk.len() {
                out.push(char::from(ALPHABET[(n >> (18 - 6 * i) & 63) as usize]));
            } else {
                out.push('=');
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::links::{LocalTarget, Resolved};
    use crate::source::{Action, Span};

    /// The loop doesn't wait for the watch to be set (RLD-008), nor for what a navigation let go
    /// of to be freed (O-034): the loader does both, in the order they came. A write between the
    /// read and the watch is posted all the same. Without a loader, what's let go of is freed
    /// at once.
    #[test]
    fn the_loader_watches_and_frees() {
        struct Freed(Sender<thread::ThreadId>);
        impl Drop for Freed {
            fn drop(&mut self) {
                let _ = self.0.send(thread::current().id());
            }
        }
        let (freed, by) = mpsc::channel();
        let discard = || load::Discarded::cmd(vec![Box::new(Freed(freed.clone()))]).unwrap();
        let mut effects = Effects::new(None);
        assert!(effects.run(discard()).is_none());
        assert_eq!(by.try_recv(), Ok(thread::current().id()));

        let dir = std::env::temp_dir().join(format!("ada-loader-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("w.md");
        fs::write(&path, "a").unwrap();
        let (tx, rx) = mpsc::channel();
        effects.spawn_workers(&tx);
        let watch = Cmd::Watch {
            path: path.clone(),
            mtime: Some(1),
            embeds: Vec::new(),
        };
        assert!(effects.run(watch).is_none());
        assert!(effects.run(discard()).is_none());
        let soon = std::time::Duration::from_secs(10);
        let changed = |path: &Path| Msg::FileChanged {
            path: path.to_owned(),
            mtime: mtime_of(path),
        };
        assert_eq!(rx.recv_timeout(soon), Ok(changed(&path)), "written before");
        assert_ne!(by.recv_timeout(soon), Ok(thread::current().id()));
        // the watch is set by now, as what was freed came after it
        thread::sleep(std::time::Duration::from_millis(5));
        fs::write(&path, "b").unwrap();
        assert_eq!(rx.recv_timeout(soon), Ok(changed(&path)), "written after");
        fs::remove_dir_all(&dir).unwrap();
    }

    /// The loop doesn't wait for a document's links: a resolver that takes its time (a vault's
    /// aliases read cold) answers on a thread of its own (RLD-001).
    #[test]
    fn links_resolve_off_the_loop() {
        struct Slow(Mutex<mpsc::Receiver<()>>);
        impl Resolver for Slow {
            fn resolve(&self, _: &Path, _: &LocalTarget) -> Resolved {
                let _ = self.0.lock().unwrap().recv();
                Resolved::Found("b.md".into())
            }
        }
        let (go, wait) = mpsc::channel();
        let mut effects = Effects::new(None);
        effects.set_resolver(Slow(Mutex::new(wait)));
        let (tx, rx) = mpsc::channel();
        effects.links = Some(tx);
        let cmd = Cmd::ResolveLinks {
            doc_gen: 3,
            targets: vec![("a.md".into(), LocalTarget::Path("b.md".into()))],
            commit: None,
        };
        assert!(effects.run(cmd).is_none());
        go.send(()).unwrap();
        let msg = rx.recv_timeout(std::time::Duration::from_secs(10)).unwrap();
        assert_eq!(
            msg,
            Msg::LinksResolved {
                doc_gen: 3,
                resolved: vec![Resolved::Found("b.md".into())],
            }
        );
    }

    /// FEAT-027: a followed file is read on from where its text ends, whole lines only; one
    /// shorter than that was truncated or replaced, and is read again whole.
    #[test]
    fn a_followed_file_is_read_on_in_whole_lines() {
        let dir = std::env::temp_dir().join(format!("ada-read-on-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("app.log");
        fs::write(&path, "one\ntwo\nthr").unwrap();
        let read = |from| match read_on(&path, from, None) {
            Msg::Appended { from, more, .. } => (from, more.more().to_owned()),
            other => panic!("{other:?}"),
        };
        assert_eq!(read(0), (0, "one\ntwo\n".into()));
        assert_eq!(read(4), (4, "two\n".into()));
        assert_eq!(read(8), (8, String::new()), "a line not ended yet waits");
        assert_eq!(read(20), (u64::MAX, String::new()), "truncated");
        let _ = fs::remove_dir_all(&dir);
    }

    /// A pipe read by [`feed`] after `shown`, and what it is read into and told by.
    #[cfg(unix)]
    fn fed(shown: Shown, text: &str) -> (io::PipeWriter, Stdin, mpsc::Receiver<Msg>) {
        let (from, to) = io::pipe().unwrap();
        let rest = StdinRest {
            input: Chunks::spawn(Box::new(from)),
            shown,
            forced: None,
        };
        let stdin = Stdin::default();
        lock(&stdin).text = Some(text.into());
        let ((tx, rx), feeds) = (mpsc::channel(), Arc::clone(&stdin));
        thread::spawn(move || feed(rest, &feeds, &tx));
        (to, stdin, rx)
    }

    /// The next message of a [`fed`] pipe.
    #[cfg(unix)]
    fn next(rx: &mpsc::Receiver<Msg>) -> Msg {
        rx.recv_timeout(Duration::from_secs(20)).unwrap()
    }

    /// ACT-024: a pipe shown as text whose next bytes tell that it is binary becomes a view, which a take
    /// has read again whole, and which is made again of all that comes after, before the pipe ends.
    #[cfg(unix)]
    #[test]
    fn a_pipe_told_binary_late_becomes_a_view() {
        use std::io::Write;
        let start = b"%PDF-1.4\n%some";
        let shown = Shown::Text {
            past: b"%some".to_vec(),
            unsure: Some(start.to_vec()),
        };
        let (mut to, stdin, rx) = fed(shown, "%PDF-1.4\n");
        assert_eq!(next(&rx), Msg::StdinGrew { ended: false });
        let text = |stdin: &Stdin| stdin_for(stdin, &Source::Stdin).unwrap().to_string();
        // a line not ended isn't taken
        assert_eq!(text(&stdin), "%PDF-1.4\n");
        to.write_all(b" text\n").unwrap();
        assert_eq!(next(&rx), Msg::StdinGrew { ended: false });
        assert_eq!(text(&stdin), "%PDF-1.4\n%some text\n");
        to.write_all(b"\0\x01\0").unwrap();
        assert_eq!(next(&rx), Msg::StdinGrew { ended: false });
        let Msg::Appended { from, more, .. } = take_stdin(&stdin, None) else {
            panic!("no `Appended`");
        };
        assert_eq!((from, more.more()), (u64::MAX, ""));
        let view = text(&stdin);
        assert!(hexview::is_view(&view) && view.contains("23 bytes"));
        to.write_all(&[7; 77]).unwrap();
        assert_eq!(next(&rx), Msg::StdinGrew { ended: false });
        assert!(text(&stdin).contains("100 bytes"));
        drop(to);
        assert_eq!(next(&rx), Msg::StdinGrew { ended: true });
        assert!(text(&stdin).contains("100 bytes"));
    }

    /// ACT-024: what only the end tells, CBOR here, is a view then; and text stays text.
    #[cfg(unix)]
    #[test]
    fn a_pipe_is_told_by_its_end() {
        // ["aaa…", 5 of 22 letters]
        let mut cbor = vec![0x85];
        for _ in 0..5 {
            cbor.push(0x76);
            cbor.extend([b'a'; 22]);
        }
        for (read, is_view) in [(&cbor[..], true), (b"some words\n", false)] {
            let (first, rest) = read.split_at(5);
            let shown = Shown::Text {
                past: first.to_vec(),
                unsure: Some(first.to_vec()),
            };
            let (mut to, stdin, rx) = fed(shown, "");
            io::Write::write_all(&mut to, rest).unwrap();
            drop(to);
            while next(&rx) != (Msg::StdinGrew { ended: true }) {}
            let text = stdin_for(&stdin, &Source::Stdin).unwrap();
            assert_eq!(hexview::is_view(&text), is_view, "{text:?}");
            assert!(is_view || *text == *"some words\n");
        }
    }

    /// FEAT-027: a take holds `max` bytes of whole lines at most, the rest left for the next,
    /// which it says is there; the end of the input takes its last line too.
    #[test]
    fn stdin_is_taken_a_bounded_batch_of_lines_at_a_time() {
        let mut feed = Feed {
            pending: b"aaaa\nbbbb\ncc".to_vec(),
            ..Feed::default()
        };
        let text = |feed: &Feed| feed.text.as_deref().unwrap_or_default().to_owned();
        assert!(take(&mut feed, 7), "a whole line is left");
        assert_eq!(text(&feed), "aaaa\n");
        assert!(!take(&mut feed, 7), "a line not ended isn't");
        assert_eq!(text(&feed), "aaaa\nbbbb\n");
        // a line longer than a take is taken whole
        feed.pending.extend_from_slice(b"cccccccccc\nd\n");
        assert!(take(&mut feed, 4));
        assert_eq!(text(&feed), "aaaa\nbbbb\ncccccccccccc\n");
        feed.pending.extend_from_slice(b"e");
        feed.ended = true;
        assert!(!take(&mut feed, 100));
        assert_eq!(text(&feed), "aaaa\nbbbb\ncccccccccccc\nd\ne");
        assert!(feed.waiting().is_empty());
    }

    #[test]
    fn a_document_of_4_gib_or_more_is_refused() {
        // sparse: nothing is written, and the size alone refuses it, nothing read
        let dir = std::env::temp_dir().join(format!("ada-huge-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let load = |path: &Path, head| load_doc_head(path.to_owned().into(), None, head, None).msg;
        let error = |path: &Path, head| match load(path, head) {
            Msg::DocFailed { error, .. } => error,
            other => panic!("{other:?}"),
        };
        let note = dir.join("huge.md");
        fs::File::create(&note)
            .and_then(|f| f.set_len(MAX_DOC_BYTES + 1))
            .unwrap();
        assert_eq!(error(&note, None), too_large().to_string());
        // a note is read whole even for a preview
        let head = Head {
            lines: 10,
            bytes: 1 << 16,
        };
        assert_eq!(error(&note, Some(head)), too_large().to_string());
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_capped_read_takes_the_cap_and_fails_a_byte_past_it() {
        let read = |len: usize, read: &[u8]| {
            let mut bytes = read.to_vec();
            read_capped_at(&vec![b'a'; len][..], &mut bytes, 8).map(|()| bytes.len())
        };
        assert_eq!(read(8, b"").unwrap(), 8);
        assert_eq!(read(5, b"abc").unwrap(), 8);
        assert_eq!(read(0, b"").unwrap(), 0);
        let past = read(9, b"").unwrap_err();
        assert_eq!(past.kind(), io::ErrorKind::FileTooLarge);
        assert!(read(6, b"abc").is_err());
        // what was read before can be over the cap already
        assert!(read(0, b"0123456789").is_err());
    }

    #[test]
    fn a_preview_reads_the_head_of_a_text_file() {
        let dir = std::env::temp_dir().join(format!("ada-head-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let load = |path: &Path, head| load_doc_head(path.to_owned().into(), None, head, None).msg;
        let text = |path: &Path, head| match load(path, Some(head)) {
            Msg::DocLoaded { text, .. } => text.to_string(),
            other => panic!("{other:?}"),
        };
        let log = dir.join("a.log");
        fs::write(&log, "one\ntwo\nthree\n").unwrap();
        let head = |lines, bytes| Head { lines, bytes };
        assert_eq!(text(&log, head(2, 100)), "one\ntwo\n");
        assert_eq!(text(&log, head(9, 100)), "one\ntwo\nthree\n");
        assert_eq!(text(&log, head(9, 6)), "one\ntw");
        // cut on a whole character
        fs::write(&log, "ab✓").unwrap();
        assert_eq!(text(&log, head(9, 4)), "ab");
        // a note is read whole
        let note = dir.join("a.md");
        fs::write(&note, "one\ntwo\n\n[x]: y\n").unwrap();
        assert_eq!(text(&note, head(1, 1)), "one\ntwo\n\n[x]: y\n");
        fs::remove_dir_all(&dir).unwrap();
    }

    /// ACT-028: text in UTF-16 with its mark is text, whole, in a preview and as an origin; without one it's
    /// binary, and asked for as hex it's bytes.
    #[test]
    fn text_in_utf_16_loads_as_utf_8() {
        let dir = std::env::temp_dir().join(format!("ada-utf16-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let utf16 = |text: &str| -> Vec<u8> {
            let units = text.encode_utf16();
            units.flat_map(u16::to_le_bytes).collect()
        };
        let load = |path: &Path, head, forced| match load_doc_head(
            path.to_owned().into(),
            None,
            head,
            forced,
        )
        .msg
        {
            Msg::DocLoaded { text, .. } => text.to_string(),
            other => panic!("{other:?}"),
        };
        let words = "one é 🦀\ntwo\n".repeat(200);
        for name in ["a.log", "a.md", "a.csv", "a"] {
            let path = dir.join(name);
            fs::write(&path, utf16(&format!("\u{feff}{words}"))).unwrap();
            assert_eq!(load(&path, None, None), words, "{name}");
        }
        let log = dir.join("a.log");
        let head = |lines, bytes| Some(Head { lines, bytes });
        assert_eq!(load(&log, head(2, 1000), None), "one é 🦀\ntwo\n");
        // inside a character of its UTF-8
        assert_eq!(load(&log, head(9, 9), None), "one é ");
        assert!(hexview::is_view(&load(&log, None, FileType::named("hex"))));
        // followed, it's read again whole
        let Msg::Appended { from, .. } = read_on(&log, words.len() as u64, None) else {
            panic!("no `Appended`");
        };
        assert_eq!(from, u64::MAX);
        fs::write(&log, utf16(&words)).unwrap();
        for head in [None, head(2, 1000)] {
            assert!(hexview::is_view(&load(&log, head, None)));
        }
        // a large one isn't told as binary by its first bytes
        fs::write(&log, utf16(&format!("\u{feff}{}", words.repeat(400)))).unwrap();
        assert!(fs::metadata(&log).unwrap().len() > 1 << 20);
        assert!(!hexview::takes_large(&log, None));
        assert_eq!(load(&log, None, None).len(), words.len() * 400);
        fs::remove_dir_all(&dir).unwrap();
    }

    /// PAR-029: a byte order mark at a file's start isn't in its text, whole, in a preview, as an origin or
    /// embedded; a followed file is read on past it, and a view shows it.
    #[test]
    fn a_byte_order_mark_is_no_text() {
        let dir = std::env::temp_dir().join(format!("ada-bom-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let (note, host) = (dir.join("a.md"), dir.join("host.md"));
        // one that isn't at the start is text
        let text = "---\ntitle: a\n---\n# Title \u{feff}\n";
        fs::write(&note, format!("\u{feff}{text}")).unwrap();
        fs::write(&host, "\u{feff}![[a]]\n").unwrap();
        let load = |path: &Path, head, forced| {
            let load = load_doc_head(path.to_owned().into(), None, head, forced);
            match load.msg {
                Msg::DocLoaded { text, .. } => text.to_string(),
                other => panic!("{other:?}"),
            }
        };
        assert_eq!(load(&note, None, None), text);
        assert_eq!(load(&host, None, None), "![[a]]\n");
        let embeds = embed::gather(&host, "![[a]]\n", &BuiltinResolver);
        assert_eq!(&*embeds.0[0].text, text);

        let log = dir.join("a.log");
        fs::write(&log, "\u{feff}one\ntwo\nthr").unwrap();
        let head = |lines, bytes| Some(Head { lines, bytes });
        assert_eq!(load(&log, head(1, 100), None), "one\n");
        assert!(hexview::is_view(&load(&log, None, FileType::named("hex"))));
        let read = |from| match read_on(&log, from, None) {
            Msg::Appended { from, more, .. } => (from, more.more().to_owned()),
            other => panic!("{other:?}"),
        };
        assert_eq!(read(4), (4, "two\n".into()));
        assert_eq!(read(8), (8, String::new()), "a line not ended yet waits");
        // shorter than the text and its mark, by a byte
        assert_eq!(read(12), (u64::MAX, String::new()), "truncated");

        let json = dir.join("a.json");
        fs::write(&json, "\u{feff}{\"a\":1}\n").unwrap();
        let derived = Derived {
            from: json.into(),
            span: Span::of("{\"a\":1}\n", 0..7, 1),
            action: Action::Json,
        };
        let made = derive(&derived, None, &Stdin::default()).unwrap();
        assert_eq!(made.trim_end(), "{\n  \"a\": 1\n}");
        fs::remove_dir_all(&dir).unwrap();
    }

    /// PAR-029: nor is one at stdin's start, whose first line may come after the first frame.
    #[test]
    fn a_byte_order_mark_of_stdin_is_no_text() {
        let text = |feed: &Feed| feed.text.as_deref().unwrap_or_default().to_owned();
        let mut feed = Feed {
            pending: "\u{feff}on".into(),
            ..Feed::default()
        };
        take(&mut feed, usize::MAX);
        assert_eq!(text(&feed), "");
        feed.pending.extend("e\n\u{feff}two\n".bytes());
        take(&mut feed, usize::MAX);
        assert_eq!(text(&feed), "one\n\u{feff}two\n");
        // an input that is nothing else
        let mut feed = Feed {
            pending: "\u{feff}".into(),
            ended: true,
            ..Feed::default()
        };
        assert!(!take(&mut feed, usize::MAX));
        assert_eq!(text(&feed), "");
    }

    /// ACT-028: a binary file named as a note shows as one, and a note with a NUL in it as a note.
    #[test]
    fn a_binary_file_named_as_a_note_is_a_view() {
        let dir = std::env::temp_dir().join(format!("ada-no-note-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let note = dir.join("a.md");
        let host = dir.join("host.md");
        fs::write(&host, "![[a]]\n").unwrap();
        for (bytes, is_view) in [(&b"\x7fELF\0\xff\xfe"[..], true), (b"# a\0 note\n", false)] {
            fs::write(&note, bytes).unwrap();
            let head = Head {
                lines: 9,
                bytes: 100,
            };
            for head in [None, Some(head)] {
                let load = load_doc_head(note.clone().into(), None, head, None);
                let Msg::DocLoaded { text, .. } = load.msg else {
                    panic!("{load:?}");
                };
                assert_eq!(hexview::is_view(&text), is_view, "{text:?}");
            }
            // which another transcludes, or doesn't
            let text = fs::read_to_string(&host).unwrap();
            let embeds = embed::gather(&host, &text, &BuiltinResolver);
            assert_eq!(embeds.is_empty(), is_view);
        }
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn editors_get_the_line_the_way_they_take_it() {
        let cmd = |editor| {
            editor_command(editor, Path::new("notes/a b.md"), 42).map(|argv| {
                argv.iter()
                    .map(|a| a.to_string_lossy().into_owned())
                    .collect::<Vec<_>>()
            })
        };
        // vim's kin put the line at the window's top, as it is at ada's
        assert_eq!(
            cmd("nvim").unwrap(),
            ["nvim", "+42|normal! zt", "notes/a b.md"]
        );
        assert_eq!(
            cmd("/usr/bin/vim -u NONE").unwrap(),
            [
                "/usr/bin/vim",
                "-u",
                "NONE",
                "+42|normal! zt",
                "notes/a b.md"
            ]
        );
        assert_eq!(cmd("vi").unwrap(), ["vi", "+42", "notes/a b.md"]);
        assert_eq!(cmd("nano").unwrap(), ["nano", "+42", "notes/a b.md"]);
        assert_eq!(cmd("hx").unwrap(), ["hx", "notes/a b.md:42"]);
        assert_eq!(
            cmd("code --wait").unwrap(),
            ["code", "--wait", "notes/a b.md"]
        );
        assert_eq!(
            cmd("'/opt/My Editor/bin/edit' -w").unwrap(),
            ["/opt/My Editor/bin/edit", "-w", "notes/a b.md"]
        );
        assert_eq!(cmd("   "), None);
        #[cfg(windows)]
        assert_eq!(
            cmd(r#""C:\Program Files\Neovim\bin\nvim.exe" --clean"#).unwrap(),
            [
                r"C:\Program Files\Neovim\bin\nvim.exe",
                "--clean",
                "+42|normal! zt",
                "notes/a b.md"
            ]
        );
    }

    #[test]
    #[cfg(not(windows))]
    fn shell_words_quote_and_escape() {
        assert_eq!(
            shell_words(r#"a "b c" 'd "e"' f\ g "h\"i" '' x"#),
            ["a", "b c", "d \"e\"", "f g", "h\"i", "", "x"]
        );
    }

    #[test]
    #[cfg(windows)]
    fn shell_words_keep_backslashes_on_windows() {
        assert_eq!(
            shell_words(r#"C:\bin\ed.exe "C:\a b\c" 'd "e"' '' x"#),
            [r"C:\bin\ed.exe", r"C:\a b\c", "d \"e\"", "", "x"]
        );
    }

    #[test]
    fn base64_pads() {
        assert_eq!(base64(b""), "");
        assert_eq!(base64(b"f"), "Zg==");
        assert_eq!(base64(b"fo"), "Zm8=");
        assert_eq!(base64(b"foo"), "Zm9v");
        assert_eq!(base64("ada ✓".as_bytes()), "YWRhIOKckw==");
    }

    #[test]
    fn osc52_inside_tmux() {
        assert_eq!(osc52("hi", false), "\x1b]52;c;aGk=\x07");
        assert_eq!(
            osc52("hi", true),
            "\x1b]52;c;aGk=\x07\x1bPtmux;\x1b\x1b]52;c;aGk=\x07\x1b\\"
        );
    }
}
