//! The effect runner: executes [`Cmd`]s and turns their results into messages. This and the
//! input thread are the only places that touch the outside world.

use std::ffi::{OsStr, OsString};
use std::fs;
use std::io::{self, Read};
use std::path::Path;
use std::sync::mpsc::{self, Sender};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread;

use super::load;
use super::watch::Watcher;
use super::{Cmd, Computed, Msg};
use crate::config;
use crate::doc::{Vault, embed};
use crate::filetype::{self, FileType};
use crate::git;
use crate::highlight::{self, Request};
use crate::images::{self, mtime_of};
use crate::links::{BuiltinResolver, Resolver};

pub struct Effects {
    /// stdin, served for the path `-`: what was read of it at startup, then all of it once
    /// [`Effects::read_rest`]'s thread has read the rest (PGR-008). The loader shares it.
    stdin: Stdin,
    /// The rest of stdin, and the bytes read of it before, read on a thread once the workers
    /// start.
    rest: Option<(Box<dyn Read + Send>, Vec<u8>)>,
    /// The highlight worker's queue; without a worker, highlighting runs inline.
    highlight: Option<Sender<Request>>,
    /// Shared with the loader, which resolves a note's embeds with it (OBS-007).
    resolver: Arc<dyn Resolver + Send + Sync>,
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
    /// The live-reload watcher; without it, nothing is watched.
    watcher: Option<Watcher>,
    /// Where the loader posts documents; without it, documents are read inline and parsed in
    /// `update`.
    loads: Option<Sender<Msg>>,
    /// The loader's queue, from the first navigation on.
    loader: Option<Sender<load::Job>>,
}

impl Effects {
    pub fn new(stdin: Option<Arc<str>>) -> Self {
        Self {
            stdin: Arc::new(Mutex::new(stdin)),
            rest: None,
            highlight: None,
            resolver: Arc::new(BuiltinResolver),
            git: None,
            links: None,
            encoder: None,
            images: None,
            image_results: None,
            watcher: None,
            loads: None,
            loader: None,
        }
    }

    /// Read `rest`, the rest of stdin after the bytes `read` of it, once the workers start: the
    /// viewer shows what was read meanwhile, its first frame not waiting for a long input
    /// (PGR-008). When it's read, stdin is all of it, and `FileChanged` for `-` says so.
    pub fn read_rest(&mut self, rest: Box<dyn Read + Send>, read: Vec<u8>) {
        self.rest = Some((rest, read));
    }

    /// Resolve links with `resolver` in place of the built-in rules.
    pub fn set_resolver(&mut self, resolver: impl Resolver + Send + Sync + 'static) {
        self.resolver = Arc::new(resolver);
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
        self.watcher = Some(Watcher::new(tx.clone()));
        self.loads = Some(tx.clone());
        if let Some((rest, mut bytes)) = self.rest.take() {
            let (stdin, tx) = (Arc::clone(&self.stdin), tx.clone());
            thread::spawn(move || {
                // past the cap, or failing, what was read stands
                let _ = read_capped(rest, &mut bytes);
                let text: Arc<str> = crate::stdin::text(bytes).into();
                *stdin.lock().unwrap_or_else(PoisonError::into_inner) = Some(text);
                let _ = tx.send(Msg::FileChanged {
                    path: "-".into(),
                    mtime: None,
                });
            });
        }
    }

    /// What stdin holds so far.
    fn stdin(&self) -> Option<Arc<str>> {
        stdin_of(&self.stdin)
    }

    /// Run one command. Quick ones answer right away; slow ones go to a worker, which posts
    /// its result to the message channel.
    pub fn run(&mut self, cmd: Cmd) -> Option<Msg> {
        match cmd {
            Cmd::LoadDoc {
                path,
                prepare,
                wait,
            } => {
                // with nothing on screen there is nothing to answer meanwhile: read it here
                let tx = match &self.loads {
                    Some(tx) if !wait => tx,
                    _ => return Some(load_doc(&path, self.stdin().as_ref(), &*self.resolver)),
                };
                let loader = self.loader.get_or_insert_with(|| {
                    let (stdin, resolver) = (Arc::clone(&self.stdin), Arc::clone(&self.resolver));
                    load::spawn_worker(stdin, resolver, tx.clone())
                });
                match loader.send((path, prepare)) {
                    Err(mpsc::SendError((path, _))) => {
                        Some(load_doc(&path, self.stdin().as_ref(), &*self.resolver))
                    }
                    Ok(()) => None,
                }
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
            Cmd::ResolveLinks { doc_gen, targets } => {
                let resolver = Arc::clone(&self.resolver);
                let resolve = move || Msg::LinksResolved {
                    doc_gen,
                    resolved: (targets.iter())
                        .map(|(source, t)| resolver.resolve(source, t))
                        .collect(),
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
            Cmd::RunGit { doc_gen, path } => {
                let diff = move || {
                    git::run(&path).map(|d| Msg::GitDiff {
                        doc_gen,
                        untracked: d.untracked,
                        total: d.total.into(),
                        unstaged: d.unstaged.into(),
                    })
                };
                match &self.git {
                    Some(tx) => {
                        let tx = tx.clone();
                        thread::spawn(move || diff().map(|msg| tx.send(msg)));
                        None
                    }
                    None => diff(),
                }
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
                if let Some(watcher) = &mut self.watcher {
                    watcher.watch(path, mtime, embeds);
                }
                None
            }
            Cmd::Unwatch => {
                if let Some(watcher) = &mut self.watcher {
                    watcher.unwatch();
                }
                None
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

/// Stdin's text, shared by the UI thread's effects, the loader and the thread reading its rest.
pub(crate) type Stdin = Arc<Mutex<Option<Arc<str>>>>;

/// What `stdin` holds so far.
pub(crate) fn stdin_of(stdin: &Stdin) -> Option<Arc<str>> {
    stdin.lock().unwrap_or_else(PoisonError::into_inner).clone()
}

/// Read a document: `DocLoaded` with its text, or `DocFailed`. An image has no text, and a
/// binary file fails. A note comes with the notes its embeds name, found by `resolver`, to be
/// transcluded (OBS-007).
pub fn load_doc(path: &Path, stdin: Option<&Arc<str>>, resolver: &dyn Resolver) -> Msg {
    match load_doc_head(path, stdin, None) {
        Msg::DocLoaded {
            path,
            mtime,
            text,
            vault,
            doc,
            ..
        } => {
            let embeds = match FileType::by_path(&path) {
                Some(FileType::Markdown) => embed::gather(&path, &text, resolver),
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
pub fn load_doc_head(path: &Path, stdin: Option<&Arc<str>>, head: Option<Head>) -> Msg {
    if path == Path::new("-") {
        return Msg::DocLoaded {
            path: path.to_owned(),
            mtime: None,
            text: stdin.cloned().unwrap_or_default(),
            vault: Vault::None,
            embeds: Default::default(),
            doc: Computed(None),
        };
    }
    // The time first: a write landing while we read leaves a newer time for the watcher.
    let mtime = mtime_of(path);
    let filetype = FileType::by_path(path);
    // An image is read by the image worker; its document is only its name.
    let read = match (&filetype, head) {
        (Some(FileType::Image), _) => fs::metadata(path).map(|_| Vec::new()),
        (Some(FileType::Markdown), _) | (_, None) => read_whole(path),
        (_, Some(head)) => read_head(path, head),
    };
    match read {
        Ok(bytes) if filetype != Some(FileType::Markdown) && filetype::is_binary(&bytes) => {
            Msg::DocFailed {
                path: path.to_owned(),
                error: "binary file".into(),
            }
        }
        Ok(bytes) => {
            let text = match String::from_utf8(bytes) {
                Ok(text) => text,
                Err(e) => String::from_utf8_lossy(e.as_bytes()).into_owned(),
            };
            // only its name or only its text says it's markdown
            let vault = match filetype {
                Some(FileType::Markdown) | None => Vault::of(path),
                Some(_) => Vault::None,
            };
            Msg::DocLoaded {
                path: path.to_owned(),
                mtime,
                text: text.into(),
                vault,
                embeds: Default::default(),
                doc: Computed(None),
            }
        }
        Err(e) => Msg::DocFailed {
            path: path.to_owned(),
            error: e.to_string(),
        },
    }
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
/// size tells nothing, as a pipe's, is refused once it reads past it.
fn read_whole(path: &Path) -> io::Result<Vec<u8>> {
    let file = fs::File::open(path)?;
    let size = file.metadata().map_or(0, |m| m.len());
    if size > MAX_DOC_BYTES {
        return Err(too_large());
    }
    let mut bytes = Vec::with_capacity(size as usize);
    read_capped(file, &mut bytes)?;
    Ok(bytes)
}

/// The first `head.lines` lines of a file, at most `head.bytes` of it and of
/// [`MAX_DOC_BYTES`], ending on a whole character.
fn read_head(path: &Path, head: Head) -> io::Result<Vec<u8>> {
    let mut bytes = Vec::new();
    fs::File::open(path)?
        .take((head.bytes as u64).min(MAX_DOC_BYTES))
        .read_to_end(&mut bytes)?;
    cut_to_head(&mut bytes, head);
    Ok(bytes)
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

    #[test]
    fn a_document_of_4_gib_or_more_is_refused() {
        // sparse: nothing is written, and the size alone refuses it, nothing read
        let dir = std::env::temp_dir().join(format!("ada-huge-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let error = |path: &Path, head| match load_doc_head(path, None, head) {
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
        let text = |path: &Path, head| match load_doc_head(path, None, Some(head)) {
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
