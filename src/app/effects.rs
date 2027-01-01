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
use std::time::{Duration, Instant, SystemTime};

use ada_tlv::utf16::{self, Decoder};

use super::follow::{Compared, Shed};
use super::load;
use super::spares::Spares;
use super::{Cmd, Computed, ImageFile, Msg};
use crate::config;
use crate::doc::{Vault, embed};
use crate::encoded::{self, Holds};
use crate::filetype::FileType;
use crate::git;
use crate::hexview::{self, Told};
use crate::highlight::{self, Request};
use crate::images::{self, Probe, mtime_of};
use crate::links::{BuiltinResolver, GitPrefix, LocalTarget, Resolver};
use crate::piped::UnpackedImages;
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
    /// Where the workers, started as they're first needed, post their results; without it,
    /// everything runs inline, documents are parsed in `update`, and nothing is watched.
    results: Option<Sender<Msg>>,
    /// The highlight worker's queue, from the first block on.
    highlight: Option<Sender<Request>>,
    /// The threads git and the lookups of a document's links run on: a vault's first alias lookup
    /// reads every note's front matter (RLD-001).
    spares: Spares,
    /// Shared with the loader, which resolves a note's embeds with it (OBS-007).
    resolver: Arc<dyn Resolver + Send + Sync>,
    /// The folder of its worktree git pages from (`$GIT_PREFIX`), whose diff's paths on stdin
    /// may be from there (FEAT-031).
    git_prefix: Option<Arc<Prefixed>>,
    /// The terminal's image support, as the probe found it (or, replaying live, `Msg::Graphics`
    /// gave it). Without it, images are encoded as half-blocks.
    encoder: Option<images::Encoder>,
    /// The image worker's queue, once the probe has answered; without a worker, images are decoded
    /// inline.
    images: Option<Sender<images::Job>>,
    /// The files of the images viewed out of a text (ACT-040).
    unpacked: Arc<UnpackedImages>,
    /// The loader's queue, from the first watch or navigation on. Its watcher posts the changes to
    /// the file on screen.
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
            results: None,
            highlight: None,
            spares: Spares::default(),
            resolver: Arc::new(BuiltinResolver),
            git_prefix: None,
            encoder: None,
            images: None,
            unpacked: Arc::default(),
            loader: None,
            watched: None,
        }
    }

    /// Remove the files written for the images unpacked: ada ends without dropping this.
    pub fn close(&self) {
        self.unpacked.close();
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
        self.git_prefix = Some(Arc::new(Prefixed::new(Path::new(""), prefix)));
    }

    /// Encode images with `encoder`: on a worker, once [`Effects::spawn_workers`] has run.
    pub fn set_encoder(&mut self, encoder: images::Encoder) {
        if let Some(tx) = &self.results {
            self.images = Some(images::spawn_worker(encoder, tx.clone()));
        }
        self.encoder = Some(encoder);
    }

    fn encoder(&mut self) -> &images::Encoder {
        self.encoder.get_or_insert_with(images::Encoder::halfblocks)
    }

    /// Have worker threads post their results to `tx` from now on. Only what has work already
    /// starts here: stdin's reader, and the image worker where the encoder is known. The others
    /// start with their first job, so a note without code has no highlight worker (INIT-006).
    pub fn spawn_workers(&mut self, tx: &Sender<Msg>) {
        self.results = Some(tx.clone());
        if let Some(encoder) = self.encoder.take() {
            self.set_encoder(encoder);
        }
        if let Some(rest) = self.rest.take() {
            let (stdin, tx) = (Arc::clone(&self.stdin), tx.clone());
            thread::spawn(move || feed(rest, &stdin, &tx));
        }
    }

    /// Queue `job` for the loader, started on the first; the job back when there is none to take
    /// it. One that panicked is replaced at the next job, so the file is watched again from the
    /// next load on.
    fn hand_over(&mut self, job: load::Job) -> Option<load::Job> {
        let Some(tx) = &self.results else {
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
                if let (Some(tx), Some(warning)) = (&self.results, loaded.warning) {
                    let _ = tx.send(warning);
                }
                Some(loaded.msg)
            }
            Cmd::Highlight(job) => match &self.results {
                Some(tx) if job.first.is_none() => {
                    let worker =
                        (self.highlight).get_or_insert_with(|| highlight::spawn_worker(tx.clone()));
                    match worker.send(Request::Job(job)) {
                        Err(mpsc::SendError(Request::Job(job))) => Some(job.run()),
                        _ => None,
                    }
                }
                _ => Some(job.run()),
            },
            // a worker not started yet has nothing to drop: its first job says what's wanted
            Cmd::HighlightOnly(epoch) => {
                if let Some(worker) = &self.highlight {
                    let _ = worker.send(Request::Only(epoch));
                }
                None
            }
            Cmd::ResolveLinks {
                doc_gen,
                mut from,
                mut targets,
                commit,
            } => {
                let resolver = Arc::clone(&self.resolver);
                // told in the order asked, which the threads the answers are made on may not keep
                let paged = (self.git_prefix.as_ref())
                    .filter(|_| commit.is_none() && targets.iter().any(GitPrefix::takes))
                    .map(Arc::clone);
                if let Some(paged) = &paged {
                    paged.ask(doc_gen, from, &targets);
                }
                self.aside(move || {
                    if let Some(commit) = commit {
                        from_top_of(&commit, &mut targets);
                    } else if let Some(paged) = paged {
                        (from, targets) = paged.read(doc_gen, from, targets);
                    }
                    Some(Msg::LinksResolved {
                        doc_gen,
                        from,
                        resolved: (targets.iter())
                            .map(|(source, t)| resolver.resolve(source, t))
                            .collect(),
                    })
                })
            }
            Cmd::OpenWithSystem(target) => {
                open_with_system(&target).err().map(|e| Msg::OpenFailed {
                    target: target.to_string_lossy().into_owned(),
                    error: e.to_string(),
                })
            }
            Cmd::RunGit { doc_gen, path } => self.aside(move || {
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
            } => self.aside(move || {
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
            Cmd::FindDecodable(look) => self.aside(move || Some(look.run())),
            Cmd::UnpackImage { asked, name, text } => {
                let files = Arc::clone(&self.unpacked);
                self.aside(move || {
                    Some(match unpack_image(&text, &files) {
                        Ok(file) => Msg::ImageUnpacked {
                            asked,
                            name,
                            path: file.path,
                            mtime: file.mtime,
                            w: file.px.0,
                            h: file.px.1,
                        },
                        Err(error) => Msg::OpenFailed {
                            target: name,
                            error,
                        },
                    })
                })
            }
            Cmd::Watch {
                path,
                mtime,
                embeds,
                followed,
            } => {
                self.watched = Some((path.clone(), file_id(&path)));
                self.hand_over(load::Job::Watch(path, mtime, embeds, followed));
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
            Cmd::TakeStdin { shed } => Some(take_stdin(&self.stdin, shed, self.results.as_ref())),
            Cmd::ReadOn { path, text } => {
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
                let load::Job::ReadOn(path, text) =
                    self.hand_over(load::Job::ReadOn(path, text))?
                else {
                    return None;
                };
                let (msg, more) = read_on(&path, &text, &mut None);
                if more && let Some(tx) = &self.results {
                    let _ = tx.send(more_of(path));
                }
                Some(msg)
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

    /// Run `job`, which may take long, off the UI thread, on a thread kept for the next (RLD-006);
    /// here where there's nowhere to post what it answers.
    fn aside(&self, job: impl FnOnce() -> Option<Msg> + Send + 'static) -> Option<Msg> {
        let Some(tx) = self.results.clone() else {
            return job();
        };
        self.spares.run(move || {
            if let Some(msg) = job() {
                let _ = tx.send(msg);
            }
        });
        None
    }
}

/// The file, among `files`, of the image that `text` holds encoded.
fn unpack_image(text: &str, files: &UnpackedImages) -> Result<ImageFile, String> {
    let decoded = encoded::decode(text).ok_or("not encoded")?;
    let Holds::Image(ext) = decoded.holds else {
        return Err("not an image".to_owned());
    };
    let path = files.file_of(&decoded.bytes, ext)?;
    match images::probe(&path) {
        Probe::Image { w, h, mtime } => Ok(ImageFile {
            path,
            mtime,
            px: (w, h),
        }),
        Probe::Failed(why) => Err(why),
    }
}

type Targets = Vec<(PathBuf, LocalTarget)>;

/// The paths of the diff git pages from a folder (FEAT-031), which say together whether they are from
/// it, a batch at a time as the diff grows (PGR-015).
struct Prefixed {
    dir: PathBuf,
    prefix: PathBuf,
    /// Those asked for and not counted yet, by document, with the first's number.
    asked: Mutex<Vec<(u64, Option<u32>, Targets)>>,
    counted: Mutex<Counted>,
}

/// The paths of one document counted so far, as written.
struct Counted {
    doc_gen: u64,
    targets: Targets,
    votes: GitPrefix,
    /// What they said last.
    from_folder: bool,
}

impl Prefixed {
    fn new(dir: &Path, prefix: PathBuf) -> Self {
        let counted = Mutex::new(Counted {
            doc_gen: 0,
            targets: Vec::new(),
            votes: GitPrefix::new(dir, &prefix),
            from_folder: false,
        });
        Self {
            dir: dir.to_path_buf(),
            prefix,
            asked: Mutex::default(),
            counted,
        }
    }

    /// `targets` of the document `doc_gen` are asked for: all of them, or those from `from` on.
    fn ask(&self, doc_gen: u64, from: Option<u32>, targets: &Targets) {
        let mut asked = self.asked.lock().unwrap_or_else(PoisonError::into_inner);
        asked.push((doc_gen, from, targets.clone()));
    }

    /// `targets`, asked for so, from where the paths say they are; all of the document's when that
    /// is no longer where those before them were read from.
    fn read(&self, doc_gen: u64, from: Option<u32>, targets: Targets) -> (Option<u32>, Targets) {
        let mut counted = self.counted.lock().unwrap_or_else(PoisonError::into_inner);
        let counted = &mut *counted;
        let asked = mem::take(&mut *self.asked.lock().unwrap_or_else(PoisonError::into_inner));
        let mut turned = false;
        for (doc_gen, from, targets) in asked {
            if from.is_none() || doc_gen != counted.doc_gen {
                *counted = Counted {
                    doc_gen,
                    targets: Vec::new(),
                    votes: GitPrefix::new(&self.dir, &self.prefix),
                    from_folder: false,
                };
                turned = false;
            }
            let from_folder = counted.votes.count(&targets);
            turned |= from_folder != counted.from_folder && !counted.targets.is_empty();
            counted.from_folder = from_folder;
            counted.targets.extend(targets);
        }
        let ours = doc_gen == counted.doc_gen;
        let (from, mut targets) = match turned && ours {
            true => (None, counted.targets.clone()),
            false => (from, targets),
        };
        if ours && counted.from_folder {
            counted.votes.put_on(&mut targets);
        }
        (from, targets)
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
    /// The text is without its escapes, and so are the lines taken onto it (PGR-015).
    strips: bool,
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
/// When more is left, `StdinGrew` is posted to `tx` for it, behind what's queued. The text is
/// `shed`'s from here on, unless a load has taken more of it than the document that shed it has: that
/// is read again whole, and sheds it then.
pub(crate) fn take_stdin(stdin: &Stdin, shed: Option<Shed>, tx: Option<&Sender<Msg>>) -> Msg {
    let mut feed = lock(stdin);
    if let Some(Shed { of, text }) = shed
        && !feed.replaced
        && feed.text.as_ref().is_some_and(|t| t.len() == of)
    {
        (feed.text, feed.strips) = (Some(text), true);
    }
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

/// How far a followed file was read on ([`read_on`]), and what it was then.
#[derive(Debug)]
pub(crate) struct ReadTo {
    path: PathBuf,
    /// How long the text read is, and where in the file it ends.
    text: u64,
    at: u64,
    len: u64,
    modified: Option<SystemTime>,
    compared: Compared,
}

/// The whole lines a followed file grew by past `text`, what ada holds of it (FEAT-027), [`TAKE`] at
/// most but for a line longer than that: `Appended`, and whether more is left. A byte order mark at
/// the file's start isn't in its text, so the text's end is that much further on in the file (PAR-029),
/// and where bytes that aren't UTF-8 were replaced it is elsewhere again ([`replaced_end`]).
///
/// A file that no longer holds `text` is read again whole, as `tail -F` reads it: `Appended` from
/// `u64::MAX`, which no document's text is. It is shorter, or was written in place (RLD-010): of one
/// that grew, the last bytes of `text` are compared ([`Compared`]), and of one as long as when it was read
/// `to` but written since, all of them. [`Effects::run`] tells one replaced under its name by its
/// inode. Text in UTF-16 is read whole each time.
pub(crate) fn read_on(path: &Path, text: &Text, to: &mut Option<ReadTo>) -> (Msg, bool) {
    let from = text.len() as u64;
    let appended = |from, more: String| Msg::Appended {
        path: Source::File(path.to_owned()),
        from,
        more: Tail {
            text: more.into(),
            from: 0,
        },
    };
    let was = to.take();
    let read = (|| {
        let mut file = fs::File::open(path)?;
        let meta = file.metadata()?;
        let (len, modified) = (meta.len(), meta.modified().ok());
        let mut start = Vec::new();
        (&mut file)
            .take(utf16::SAMPLE as u64)
            .read_to_end(&mut start)?;
        if Decoder::of(&start).is_some() {
            return Ok(None);
        }
        let mark = utf8::mark_len(&start) as u64;
        let was = was.filter(|was| was.path == path && was.text == from);
        let mut at = was.as_ref().map_or(mark + from, |was| was.at);
        // the next take of what it grew by, or told of twice
        let same = (was.as_ref())
            .is_some_and(|was| was.len == len && modified.is_some() && was.modified == modified);
        let mut compared = was.as_ref().map(|was| was.compared).unwrap_or_default();
        if !same {
            let grew = was.as_ref().map_or(at, |was| was.len) != len;
            let back = if grew { compared.next() } else { from };
            let last = from.min(back);
            let holds = match at.checked_sub(last).filter(|_| at <= len) {
                Some(start) => {
                    io::Seek::seek(&mut file, io::SeekFrom::Start(start))?;
                    goes_on_with(&mut file, &text.as_bytes()[(from - last) as usize..])?
                }
                None => false,
            };
            if !holds {
                let known = was.map(|was| was.at);
                let end = match grew || known.is_none() {
                    true => replaced_end(&mut file, text, mark, known, back)?,
                    false => None,
                };
                match end {
                    Some(end) => at = end,
                    None => return Ok(None),
                }
            }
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
        let lines = utf8::lossy(bytes);
        *to = Some(ReadTo {
            path: path.to_owned(),
            text: from + lines.len() as u64,
            at: at + whole as u64,
            len,
            modified,
            compared,
        });
        Ok::<_, io::Error>(Some((lines, more)))
    })();
    match read {
        Ok(Some((lines, more))) => (appended(from, lines), more),
        Ok(None) => (appended(u64::MAX, String::new()), false),
        // gone for a moment, as a file is while it's replaced: the next change reads it
        Err(_) => (appended(from, String::new()), false),
    }
}

/// Whether `held` is what `file` holds next, read a buffer at a time.
fn goes_on_with(file: &mut fs::File, mut held: &[u8]) -> io::Result<bool> {
    let mut buf = vec![0; held.len().min(256 << 10)];
    while !held.is_empty() {
        let most = held.len().min(buf.len());
        let n = match file.read(&mut buf[..most]) {
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            n => n?,
        };
        let (next, rest) = held.split_at(n);
        // at its end, it was cut short meanwhile
        if n == 0 || buf[..n] != *next {
            return Ok(false);
        }
        held = rest;
    }
    Ok(true)
}

/// Where `text` ends in `file`, which has bytes that aren't UTF-8: the text has a character of three
/// bytes for each run of those, and as many lines as the file up to there. They are counted from the
/// file's start once, until `known`. `None` for text without such characters, or whose last `back`
/// bytes in the file, past its byte order mark of `mark` bytes, read as other text now.
fn replaced_end(
    file: &mut fs::File,
    text: &str,
    mark: u64,
    known: Option<u64>,
    back: u64,
) -> io::Result<Option<u64>> {
    if memchr::memmem::find(text.as_bytes(), "\u{fffd}".as_bytes()).is_none() {
        return Ok(None);
    }
    let end = match known {
        Some(end) => end,
        None => {
            let mut lines = memchr::memchr_iter(b'\n', text.as_bytes()).count();
            let mut buf = vec![0; 256 << 10];
            let mut end = 0;
            io::Seek::seek(file, io::SeekFrom::Start(0))?;
            while lines > 0 {
                let n = match file.read(&mut buf) {
                    Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                    n => n?,
                };
                if n == 0 {
                    return Ok(None);
                }
                let mut ends = memchr::memchr_iter(b'\n', &buf[..n]);
                match ends.nth(lines - 1) {
                    Some(last) => {
                        end += last as u64 + 1;
                        break;
                    }
                    None => {
                        lines -= memchr::memchr_iter(b'\n', &buf[..n]).count();
                        end += n as u64;
                    }
                }
            }
            end
        }
    };
    let start = end.saturating_sub(back).max(mark);
    io::Seek::seek(file, io::SeekFrom::Start(start))?;
    let mut bytes = Vec::new();
    file.take(end.saturating_sub(start))
        .read_to_end(&mut bytes)?;
    if start + bytes.len() as u64 != end {
        return Ok(None);
    }
    if start == mark {
        return Ok((utf8::lossy(bytes) == *text).then_some(end));
    }
    // from a line's start, as it may start inside a character
    let line = memchr::memchr(b'\n', &bytes).map_or(bytes.len(), |nl| nl + 1);
    let held = utf8::lossy(bytes.split_off(line));
    Ok((!held.is_empty() && text.ends_with(&held)).then_some(end))
}

/// What asks for the rest of what `path` grew by, posted behind the lines read of it.
pub(crate) fn more_of(path: PathBuf) -> Msg {
    Msg::FileChanged { path, mtime: None }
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
    let mut push = |lines: &str| match feed.strips {
        // whole lines: a sequence doesn't run past one
        true => text.push_str(&crate::stdin::strip(lines)),
        false => text.push_str(lines),
    };
    match utf8::str(lines) {
        Some(lines) => push(lines),
        None => push(&crate::stdin::text(lines.to_vec())),
    }
    feed.start += whole;
    if feed.start * 2 >= feed.pending.len() {
        feed.pending.drain(..feed.start);
        feed.start = 0;
        // read far ahead of the takes, a long pipe's bytes were all there at once: their room goes
        // as they do (PGR-015)
        let room = 2 * feed.pending.len();
        feed.pending.shrink_to(room);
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
/// `bytes` from line `line` on, which it shows; the lines before that are read however long they
/// are, or it would show the file's top instead (PRN-022).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Head {
    pub lines: usize,
    /// From 1, as 0 is.
    pub line: usize,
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
    // and an image's name says nothing where `-l` names a type
    let is_named = |t: &FileType| as_view || forced.is_some() && *t == FileType::Image;
    let filetype = FileType::by_path(&path).filter(|t| !is_named(t));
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
    fault_in(&mut bytes);
    read_capped(file, &mut bytes)?;
    let bytes = utf8::from_utf16(bytes);
    // three bytes for two of Chinese
    if bytes.len() as u64 > MAX_DOC_BYTES {
        return Err(too_large());
    }
    Ok(bytes)
}

/// Have the kernel map all the room of `bytes`, which a file as large is read into next, at once:
/// malloc maps a large buffer fresh, and the read would fault its pages in one by one, 493 of a 2 MB
/// note's, before its first frame (INIT-014). Nothing for a small one, from the heap, nor where the
/// kernel can't (Linux before 5.14).
#[cfg(all(target_os = "linux", not(miri)))]
fn fault_in(bytes: &mut Vec<u8>) {
    use rustix::mm::{Advice, madvise};

    /// A page is as large at most, whatever the system.
    const PAGE: usize = 64 << 10;
    let room = bytes.spare_capacity_mut();
    if room.len() < 8 * PAGE {
        return;
    }
    let start = room.as_ptr().align_offset(PAGE);
    let len = room.len().saturating_sub(start) / PAGE * PAGE;
    if let Some(pages) = room.get_mut(start..).filter(|_| len > 0) {
        // SAFETY: the `len` bytes from `pages` on are this buffer's own room, in whole pages, and
        // populating them changes none of what they hold.
        let _ = unsafe { madvise(pages.as_mut_ptr().cast(), len, Advice::LinuxPopulateWrite) };
    }
}

#[cfg(not(all(target_os = "linux", not(miri))))]
fn fault_in(_: &mut Vec<u8>) {}

/// Read `input` onto `bytes`, what was read of it before, as far as `head` goes, at most to [`MAX_DOC_BYTES`], for
/// [`cut_to_head`] to cut; whether it ended there.
pub fn read_head(input: &mut dyn Read, bytes: &mut Vec<u8>, head: Head) -> io::Result<bool> {
    // the line ends before its line, how far they are counted, and where it starts once it's in
    let (mut left, mut counted) = (head.line.saturating_sub(1), 0);
    let mut start = None;
    loop {
        if start.is_none() {
            start = start_of_line(&bytes[counted..], &mut left).map(|at| counted + at);
            counted = bytes.len();
        }
        let end = start.unwrap_or(bytes.len()) as u64 + head.bytes as u64;
        let want = end.min(MAX_DOC_BYTES).saturating_sub(bytes.len() as u64);
        if want == 0 {
            return Ok(false);
        }
        if (input.take(want).read_to_end(bytes)? as u64) < want {
            return Ok(true);
        }
    }
}

/// Where the line after `left` line ends starts in `bytes`; where they have fewer, `left` is how many more it is
/// after.
fn start_of_line(bytes: &[u8], left: &mut usize) -> Option<usize> {
    if *left == 0 {
        return Some(0);
    }
    for end in memchr::memchr_iter(b'\n', bytes) {
        *left -= 1;
        if *left == 0 {
            return Some(end + 1);
        }
    }
    None
}

/// The start of a file as far as `head` goes ([`read_head`]), or as many bytes as tell whether it shows as a
/// view, and whether it does ([`hexview::takes_start`]). Text in UTF-16 comes in UTF-8.
fn read_start(path: &Path, head: Head, forced: Option<FileType>) -> io::Result<(Vec<u8>, bool)> {
    let mut bytes = Vec::new();
    let mut file = fs::File::open(path)?;
    (&mut file)
        .take(head.bytes as u64)
        .read_to_end(&mut bytes)?;
    if let Some(decoder) = Decoder::of(&bytes) {
        let mut text = Utf16::new(io::Cursor::new(bytes).chain(file), decoder);
        let mut bytes = Vec::new();
        let ended = read_head(&mut text, &mut bytes, head)?;
        // how long the rest of it is there is no telling
        let size = ended.then_some(bytes.len() as u64);
        let takes = hexview::takes_start(path, &mut bytes, &mut text, size, forced)?;
        return Ok((bytes, takes));
    }
    let ended = read_head(&mut file, &mut bytes, head)?;
    let read = bytes.len() as u64;
    let size = match ended {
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

/// Cut text read as far as `head` goes, or further to tell what it is, to its first `head.lines` lines, or else
/// to its last whole character.
pub fn cut_to_head(bytes: &mut Vec<u8>, head: Head) {
    let mut left = head.line.saturating_sub(1);
    let start = start_of_line(bytes, &mut left).unwrap_or(bytes.len());
    bytes.truncate(start.saturating_add(head.bytes));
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
    use super::super::follow::COMPARED;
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
            followed: false,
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
        effects.results = Some(tx);
        let cmd = Cmd::ResolveLinks {
            doc_gen: 3,
            from: None,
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
                from: None,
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
        let read = |text| lines_past(&path, text, &mut None);
        assert_eq!(read(""), (0, "one\ntwo\n".into()));
        assert_eq!(read("one\n"), (4, "two\n".into()));
        let waits = read("one\ntwo\n");
        assert_eq!(waits, (8, String::new()), "a line not ended yet waits");
        assert_eq!(read("one\ntwo\nthree\nfour\n"), AGAIN, "truncated");
        let _ = fs::remove_dir_all(&dir);
    }

    /// What [`read_on`] says of a file to read again whole.
    const AGAIN: (u64, String) = (u64::MAX, String::new());

    /// The lines [`read_on`] reads of `path` past `text`, and where they go.
    fn lines_past(path: &Path, text: &str, to: &mut Option<ReadTo>) -> (u64, String) {
        match read_on(path, &text.into(), to).0 {
            Msg::Appended { from, more, .. } => (from, more.more().to_owned()),
            other => panic!("{other:?}"),
        }
    }

    /// RLD-010: a followed file written in place, as `cat >` and some editors do, is read again
    /// whole when it no longer holds the text ada has, whatever its size.
    #[test]
    fn a_followed_file_written_in_place_is_read_again() {
        let dir = std::env::temp_dir().join(format!("ada-in-place-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("app.log");
        let text = "one\ntwo\n";
        for (now, read) in [
            ("zero\none\ntwo\n", AGAIN),
            ("one\nTWO\n", AGAIN),
            ("ONE\ntwo\nthree\n", AGAIN),
            ("one\n", AGAIN),
            // the same, written again
            (text, (8, String::new())),
            ("one\ntwo\nthree\n", (8, "three\n".into())),
        ] {
            fs::write(&path, now).unwrap();
            assert_eq!(lines_past(&path, text, &mut None), read, "{now:?}");
        }
        let _ = fs::remove_dir_all(&dir);
    }

    /// RLD-010: of a long file that grew, only the last [`COMPARED`] bytes are compared; written to
    /// without growing, it is compared whole, but not when nothing was written since it was read.
    #[test]
    fn a_long_followed_file_is_compared_whole_when_it_didnt_grow() {
        let dir = std::env::temp_dir().join(format!("ada-long-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("app.log");
        let text = "some words\n".repeat(COMPARED as usize / 11 + 1000);
        let mut edited = text.clone().into_bytes();
        // a clock whose ticks a test can't fall between
        let write = |bytes: &[u8], at: u64| {
            fs::write(&path, bytes).unwrap();
            let file = fs::File::options().write(true).open(&path).unwrap();
            file.set_modified(SystemTime::UNIX_EPOCH + Duration::from_secs(at))
                .unwrap();
        };
        let nothing = (text.len() as u64, String::new());
        let mut to = None;
        write(&edited, 1);
        assert_eq!(lines_past(&path, &text, &mut to), nothing);
        // touched
        write(&edited, 2);
        assert_eq!(lines_past(&path, &text, &mut to), nothing);
        // its first line, at the same time and then later
        edited[0] = b'S';
        write(&edited, 2);
        assert_eq!(lines_past(&path, &text, &mut to), nothing);
        write(&edited, 3);
        assert_eq!(lines_past(&path, &text, &mut to), AGAIN);
        // and grown
        edited.extend(b"more\n");
        write(&edited, 4);
        let more = (text.len() as u64, "more\n".to_owned());
        assert_eq!(lines_past(&path, &text, &mut to), more);
        // in what is compared
        let near = text.len() - COMPARED as usize;
        edited[near] ^= 1;
        write(&edited, 5);
        assert_eq!(lines_past(&path, &text, &mut to), AGAIN);
        let _ = fs::remove_dir_all(&dir);
    }

    /// RLD-010: a followed file with bytes that aren't UTF-8, each three in the text, is read on from
    /// where its text ends in the file, and is read again whole when written in place.
    #[test]
    fn a_followed_file_with_bytes_replaced_is_read_on() {
        let dir = std::env::temp_dir().join(format!("ada-replaced-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("app.log");
        let long = b"some words\n".repeat(COMPARED as usize / 11 + 1000);
        // Latin-1: at the start of a long file, in what is compared of it, and in a short one
        for (mark, head, tail) in [
            (&b""[..], &b"caf\xe9 \xe9\xe8\n"[..], &long[..]),
            (b"", &long, b"caf\xe9\nplain\n"),
            (b"\xef\xbb\xbf", b"caf\xe9\n\n", b"plain\n"),
        ] {
            let body = [head, tail].concat();
            let mut file = [mark, &body].concat();
            let mut text = String::from_utf8_lossy(&body).into_owned();
            let mut to = None;
            // the second time from where the first was read to
            for more in [&b"na\xefve\n"[..], b"more\n"] {
                file.extend(more);
                fs::write(&path, &file).unwrap();
                let lines = String::from_utf8_lossy(more).into_owned();
                let read = lines_past(&path, &text, &mut to);
                assert_eq!(read, (text.len() as u64, lines.clone()));
                text.push_str(&lines);
            }
            // in its last line, with more after
            let last = file.len() - 2;
            file[last] = b'E';
            file.extend(b"and more\n");
            fs::write(&path, &file).unwrap();
            assert_eq!(lines_past(&path, &text, &mut to), AGAIN);
            assert_eq!(lines_past(&path, &text, &mut None), AGAIN);
        }
        let _ = fs::remove_dir_all(&dir);
    }

    /// RLD-010: what a file grew by is read on the loader, a take at a time, each behind the one before.
    #[test]
    fn a_followed_file_is_read_on_by_the_loader() {
        let dir = std::env::temp_dir().join(format!("ada-loader-on-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("app.log");
        let line = "some words\n";
        fs::write(&path, line.repeat(TAKE / line.len() + 10)).unwrap();
        let (tx, rx) = mpsc::channel();
        let mut effects = Effects::new(None);
        effects.results = Some(tx);
        let text = Text::from(line);
        let cmd = Cmd::ReadOn {
            path: path.clone(),
            text,
        };
        assert!(effects.run(cmd).is_none());
        let next = || rx.recv_timeout(Duration::from_secs(20)).unwrap();
        let Msg::Appended { from, more, .. } = next() else {
            panic!("no `Appended`");
        };
        assert_eq!(from, line.len() as u64);
        assert_eq!(more.more().len(), TAKE / line.len() * line.len());
        assert_eq!(next(), more_of(path));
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
        let Msg::Appended { from, more, .. } = take_stdin(&stdin, None, None) else {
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

    /// PGR-015: a colored diff that grows is held once, without its escapes, and reads as it does
    /// loaded whole.
    #[test]
    fn a_growing_colored_diff_sheds_its_escapes() {
        use super::super::{Config, Size, State, update};
        use crate::doc::BlockKind;
        use crate::theme::Theme;
        let file = |n: u32| {
            format!(
                "\x1b[1mdiff --git a/f{n}.rs b/f{n}.rs\x1b[m\n\x1b[1m--- a/f{n}.rs\x1b[m\n\
                 \x1b[1m+++ b/f{n}.rs\x1b[m\n\x1b[36m@@ -1 +{n} @@\x1b[m\n\x1b[31m-é\x1b[m\n\
                 \x1b[32m+\x1b[m\x1b[32mb\x1b[m\n"
            )
        };
        let load = |text: Text| {
            let mut state = State::new(Theme::builtin(), Config::default());
            state.config.language = Some(("-".into(), FileType::DIFF));
            let size = Size { w: 80, h: 20 };
            update(&mut state, Msg::Init { size });
            let msg = Msg::DocLoaded {
                path: "-".into(),
                mtime: None,
                text,
                vault: Vault::None,
                embeds: Default::default(),
                doc: Computed(None),
            };
            update(&mut state, msg);
            state
        };
        let text: Text = file(1).into();
        let stdin = Stdin::default();
        lock(&stdin).text = Some(text.clone());
        let mut state = load(text);
        let mut raw = file(1);
        for n in 2..6 {
            raw.push_str(&file(n));
            lock(&stdin).pending.extend(file(n).bytes());
            let cmds = update(&mut state, Msg::StdinGrew { ended: false });
            let [Cmd::TakeStdin { shed }] = &cmds[..] else {
                panic!("{cmds:?}");
            };
            assert_eq!(shed.is_some(), n == 2, "once");
            let taken = take_stdin(&stdin, shed.clone(), None);
            let cmds = update(&mut state, taken);
            assert!(!cmds.iter().any(|c| matches!(c, Cmd::LoadDoc { .. })));
        }
        let whole = load(raw.as_str().into());
        let (grown, whole) = (state.doc.unwrap(), whole.doc.unwrap());
        assert_eq!(*grown.text, *crate::stdin::strip(&raw));
        let Some(BlockKind::Code(code)) = grown.doc.blocks.first().map(|b| &b.kind) else {
            panic!("a diff is code");
        };
        assert_eq!(code.text.as_ptr(), grown.text.as_ptr(), "held once");
        let held = lock(&stdin).text.clone().unwrap();
        assert_eq!(held.as_ptr(), grown.text.as_ptr(), "by the reader too");
        assert_eq!(grown.doc.line_starts, whole.doc.line_starts);
        let links = |links| format!("{links:?}");
        assert_eq!(links(&grown.doc.links), links(&whole.doc.links));
        assert_eq!(grown.doc.code_links, whole.doc.code_links);
        // a load took more than the document that sheds has: read again whole
        let shed = Shed {
            of: 3,
            text: "x\n".into(),
        };
        let Msg::Appended { from, .. } = take_stdin(&stdin, Some(shed), None) else {
            panic!("no `Appended`");
        };
        assert_eq!(from, held.len() as u64);
    }

    /// FEAT-031 as a diff grows (PGR-015): its paths are from where all of them so far say, and when
    /// that turns, those before are read again; a batch read ahead of an earlier one counts both.
    #[test]
    fn a_growing_diffs_paths_say_together_where_they_are_from() {
        let dir = std::env::temp_dir().join(format!("ada-prefixed-{}", std::process::id()));
        fs::create_dir_all(dir.join("sub")).unwrap();
        for file in ["top.rs", "sub/a.rs", "sub/b.rs", "sub/c.rs"] {
            fs::write(dir.join(file), "x").unwrap();
        }
        let paths = |names: &[&str]| -> Targets {
            let exact = |n: &&str| ("-".into(), LocalTarget::Exact((*n).into()));
            names.iter().map(exact).collect()
        };
        // joined as the system writes a path: `sub\a.rs` on Windows
        let in_sub = |names: &[&str]| -> Targets {
            let joined = |n: &&str| Path::new("sub").join(n).to_string_lossy().into_owned();
            let exact = |n| ("-".into(), LocalTarget::Exact(joined(n)));
            names.iter().map(exact).collect()
        };
        let paged = Prefixed::new(&dir, "sub".into());
        let batches = [
            (None, paths(&["top.rs"])),
            (Some(1), paths(&["a.rs"])),
            (Some(2), paths(&["b.rs"])),
            (Some(3), paths(&["c.rs"])),
        ];
        let read = |i: usize| paged.read(1, batches[i].0, batches[i].1.clone());
        for (from, targets) in &batches[..2] {
            paged.ask(1, *from, targets);
        }
        assert_eq!(read(1), (Some(1), paths(&["a.rs"])), "a tie: from the top");
        assert_eq!(read(0), (None, paths(&["top.rs"])));
        paged.ask(1, batches[2].0, &batches[2].1);
        let all = in_sub(&["top.rs", "a.rs", "b.rs"]);
        assert_eq!(read(2), (None, all), "turned: all of them");
        paged.ask(1, batches[3].0, &batches[3].1);
        assert_eq!(read(3), (Some(3), in_sub(&["c.rs"])));
        // another document starts over
        paged.ask(2, None, &batches[0].1);
        let other = paged.read(2, None, batches[0].1.clone());
        assert_eq!(other, (None, paths(&["top.rs"])));
        fs::remove_dir_all(&dir).unwrap();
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
        assert_eq!(feed.pending.capacity(), 0, "no room is kept");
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
            line: 0,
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
        let from = |line, lines, bytes| Head { lines, line, bytes };
        let head = |lines, bytes| from(0, lines, bytes);
        assert_eq!(text(&log, head(2, 100)), "one\ntwo\n");
        assert_eq!(text(&log, head(9, 100)), "one\ntwo\nthree\n");
        assert_eq!(text(&log, head(9, 6)), "one\ntw");
        // from a line on, whatever is before it
        assert_eq!(text(&log, from(1, 9, 2)), "on");
        assert_eq!(text(&log, from(3, 9, 2)), "one\ntwo\nth");
        assert_eq!(text(&log, from(2, 2, 9)), "one\ntwo\n");
        assert_eq!(text(&log, from(7, 9, 1)), "one\ntwo\nthree\n");
        // cut on a whole character
        fs::write(&log, "ab✓").unwrap();
        assert_eq!(text(&log, head(9, 4)), "ab");
        // a note is read whole
        let note = dir.join("a.md");
        fs::write(&note, "one\ntwo\n\n[x]: y\n").unwrap();
        assert_eq!(text(&note, head(1, 1)), "one\ntwo\n\n[x]: y\n");
        fs::remove_dir_all(&dir).unwrap();
    }

    /// ACT-037: an SVG is read as its text, and so is a file named as any other image where `-l` names a type;
    /// else that isn't read.
    #[test]
    fn an_svg_is_text() {
        let svg = "<svg>\n<g/></svg>\n";
        let forced = FileType::named("svg");
        for (ext, forced, reads) in [
            ("svg", None, svg),
            ("svg", forced, svg),
            ("png", forced, svg),
            ("png", None, ""),
        ] {
            let name = format!("ada-text-{}.{ext}", std::process::id());
            let path = std::env::temp_dir().join(name);
            fs::write(&path, svg).unwrap();
            let head = Some(Head {
                lines: 9,
                line: 0,
                bytes: 99,
            });
            for head in [None, head] {
                let source = path.clone().into();
                let Msg::DocLoaded { text, .. } = load_doc_head(source, None, head, forced).msg
                else {
                    panic!("not loaded");
                };
                assert_eq!(&*text, reads);
            }
            fs::remove_file(&path).unwrap();
        }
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
        let from = |line, lines, bytes| Some(Head { lines, line, bytes });
        let head = |lines, bytes| from(0, lines, bytes);
        assert_eq!(load(&log, from(2, 9, 2), None), "one é 🦀\ntw");
        assert_eq!(load(&log, head(2, 1000), None), "one é 🦀\ntwo\n");
        // inside a character of its UTF-8
        assert_eq!(load(&log, head(9, 9), None), "one é ");
        assert!(hexview::is_view(&load(&log, None, FileType::named("hex"))));
        // followed, it's read again whole
        assert_eq!(lines_past(&log, &words, &mut None), AGAIN);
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
        let line = 0;
        let head = |lines, bytes| Some(Head { lines, line, bytes });
        assert_eq!(load(&log, head(1, 100), None), "one\n");
        assert!(hexview::is_view(&load(&log, None, FileType::named("hex"))));
        let read = |text| lines_past(&log, text, &mut None);
        assert_eq!(read("one\n"), (4, "two\n".into()));
        let waits = read("one\ntwo\n");
        assert_eq!(waits, (8, String::new()), "a line not ended yet waits");
        // shorter than the text and its mark, by a byte
        assert_eq!(read("one\ntwo\nthr\n"), AGAIN, "truncated");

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
                line: 0,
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
