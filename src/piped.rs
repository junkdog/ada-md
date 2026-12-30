//! The files of images that ada has as bytes alone (ADR-30): ada's images are read from files, so one on stdin
//! (ACT-023), or one that base64 or hex writes (ACT-040), is written to one of its own, which is gone when ada
//! is. Dropping its directory removes it, and so does a signal that ends ada, as closing its terminal does; what
//! an ada that was killed left, the next one to make such a directory removes.

use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::{env, fs, io};

#[cfg(unix)]
use signal_hook::consts::{SIGHUP, SIGINT, SIGTERM};
#[cfg(unix)]
use signal_hook::iterator::Signals;

use crate::images;

/// The directories there are, which a signal that ends ada removes. Held while one is made or written in, so that
/// no signal finds one it would leave.
static MADE: Mutex<Vec<PathBuf>> = Mutex::new(Vec::new());

fn lock<T>(of: &Mutex<T>) -> MutexGuard<'_, T> {
    of.lock().unwrap_or_else(PoisonError::into_inner)
}

/// A directory for images' files that only its owner reads, removed with all in it on drop.
#[derive(Debug)]
struct ImageDir(PathBuf);

impl ImageDir {
    /// One under `$XDG_RUNTIME_DIR`, a tmpfs cleared at logout, else the temporary directory.
    fn new() -> Result<ImageDir, String> {
        let base = env::var_os("XDG_RUNTIME_DIR")
            .map(PathBuf::from)
            .filter(|dir| dir.is_absolute() && dir.is_dir())
            .unwrap_or_else(env::temp_dir);
        #[cfg(unix)]
        {
            sweep(&base);
            remove_on_signal();
        }
        ImageDir::under(&base)
    }

    fn under(base: &Path) -> Result<ImageDir, String> {
        #[cfg_attr(not(unix), allow(unused_mut))]
        let mut builder = fs::DirBuilder::new();
        #[cfg(unix)]
        std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
        let pid = std::process::id();
        let mut made = lock(&MADE);
        // a directory left by an ada of the same pid that didn't get to remove it is passed over
        let dir = (0..100)
            .map(|n| base.join(format!("ada-{pid}-{n}")))
            .find_map(|dir| match builder.create(&dir) {
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => None,
                created => Some(created.map(|()| dir)),
            })
            .unwrap_or_else(|| Err(io::ErrorKind::AlreadyExists.into()))
            .map_err(|e| format!("{}: {e}", base.display()))?;
        made.push(dir.clone());
        Ok(ImageDir(dir))
    }

    /// Write `bytes` as `name` in it, and nothing if that fails.
    fn write(&self, name: &str, bytes: &[u8]) -> Result<PathBuf, String> {
        let path = self.0.join(name);
        let _made = lock(&MADE);
        fs::write(&path, bytes).map_err(|e| {
            let _ = fs::remove_file(&path);
            format!("{}: {e}", path.display())
        })?;
        Ok(path)
    }
}

impl Drop for ImageDir {
    fn drop(&mut self) {
        let mut made = lock(&MADE);
        let _ = fs::remove_dir_all(&self.0);
        made.retain(|dir| *dir != self.0);
    }
}

/// A file of the image that was piped, removed on drop.
#[derive(Debug)]
pub struct PipedImage {
    path: PathBuf,
    _dir: ImageDir,
}

impl PipedImage {
    /// Write `bytes`, an image of extension `ext` by its magic bytes, once its header shows it is
    /// one: what isn't is an error, and nothing is written.
    pub fn new(bytes: &[u8], ext: &str) -> Result<PipedImage, String> {
        images::header_of(bytes)
            .map_err(|e| format!("stdin: starts as a {ext} but its header fails: {e}"))?;
        (ImageDir::new())
            .and_then(|dir| PipedImage::write(dir, bytes, ext))
            .map_err(|e| format!("stdin: {e}"))
    }

    /// Where the image is.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Write `bytes` as `stdin.ext` in `dir`.
    fn write(dir: ImageDir, bytes: &[u8], ext: &str) -> Result<PipedImage, String> {
        let path = dir.write(&format!("stdin.{ext}"), bytes)?;
        Ok(PipedImage { path, _dir: dir })
    }
}

/// The files of the images viewed out of a text (ACT-040), in one directory made for the first. They stay until
/// ada ends, as the system's viewer may not have read one yet when its view closes.
#[derive(Debug, Default)]
pub struct UnpackedImages(Mutex<Unpacked>);

#[derive(Debug, Default)]
struct Unpacked {
    dir: Option<ImageDir>,
    /// ada ends: no more are written.
    closed: bool,
}

impl UnpackedImages {
    /// The file of `bytes`, an image of extension `ext`, named by their hash: one viewed twice is written once.
    pub fn file_of(&self, bytes: &[u8], ext: &str) -> Result<PathBuf, String> {
        self.file_in(bytes, ext, ImageDir::new)
    }

    fn file_in(
        &self,
        bytes: &[u8],
        ext: &str,
        make: impl FnOnce() -> Result<ImageDir, String>,
    ) -> Result<PathBuf, String> {
        let mut files = lock(&self.0);
        if files.closed {
            return Err("ada is ending".to_owned());
        }
        let dir = match files.dir.take() {
            Some(dir) => dir,
            None => make()?,
        };
        let dir = files.dir.insert(dir);
        let hash = crate::doc::bytes_hash(bytes);
        let name = format!("image-{hash:016x}.{ext}");
        let path = dir.0.join(&name);
        match path.is_file() {
            true => Ok(path),
            false => dir.write(&name, bytes),
        }
    }

    /// Remove them all, and write no more: ada ends without dropping what it holds.
    pub fn close(&self) {
        let mut files = lock(&self.0);
        files.closed = true;
        files.dir = None;
    }
}

/// Remove the directories there are on the first signal that ends ada, which then ends it as it would have. One
/// thread waits for it, from the first directory on.
#[cfg(unix)]
fn remove_on_signal() {
    static WAITS: std::sync::Once = std::sync::Once::new();
    WAITS.call_once(|| {
        let Ok(mut signals) = Signals::new([SIGHUP, SIGINT, SIGTERM]) else {
            return;
        };
        std::thread::spawn(move || {
            if let Some(signal) = signals.forever().next() {
                let made = lock(&MADE);
                for dir in &*made {
                    let _ = fs::remove_dir_all(dir);
                }
                let _ = signal_hook::low_level::emulate_default_handler(signal);
            }
        });
    });
}

/// Remove the directories under `base` whose ada is gone without having removed them.
#[cfg(unix)]
fn sweep(base: &Path) {
    use rustix::io::Errno;
    use rustix::process::{Pid, test_kill_process};
    let gone = |pid| test_kill_process(pid) == Err(Errno::SRCH);
    for entry in fs::read_dir(base).into_iter().flatten().flatten() {
        let owner = entry.file_name().to_str().and_then(owner);
        if owner.and_then(Pid::from_raw).is_some_and(gone) {
            let _ = fs::remove_dir_all(entry.path());
        }
    }
}

/// The pid of the ada whose directory `name` is, if it is one's: `ada-PID-N`.
#[cfg(unix)]
fn owner(name: &str) -> Option<i32> {
    let (pid, n) = name.strip_prefix("ada-")?.split_once('-')?;
    let number = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
    (number(pid) && number(n)).then(|| pid.parse().ok())?
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A directory of the test's own to make others under.
    fn base(name: &str) -> PathBuf {
        let base = env::temp_dir().join(format!("ada-{name}-{}", std::process::id()));
        fs::create_dir_all(&base).unwrap();
        base
    }

    #[test]
    fn a_piped_image_is_removed_on_drop() {
        let base = base("piped");
        let piped = |bytes: &[u8]| {
            let dir = ImageDir::under(&base).unwrap();
            PipedImage::write(dir, bytes, "gif").unwrap()
        };
        let image = piped(b"GIF89a");
        assert_eq!(fs::read(image.path()).unwrap(), b"GIF89a");
        assert!(image.path().ends_with("stdin.gif"));
        // a second one beside it, as after an ada of the same pid
        let second = piped(b"GIF87a");
        assert_ne!(second.path(), image.path());
        // a signal would remove both
        let listed = |image: &PipedImage| lock(&MADE).contains(&image._dir.0);
        assert!(listed(&image) && listed(&second));
        drop((image, second));
        assert_eq!(fs::read_dir(&base).unwrap().count(), 0);
        assert!(!lock(&MADE).iter().any(|dir| dir.starts_with(&base)));
        fs::remove_dir_all(&base).unwrap();
    }

    #[test]
    fn what_starts_as_an_image_only_is_refused() {
        let e = PipedImage::new(b"\x89PNG\r\n\x1a\nno header", "png").unwrap_err();
        assert!(e.starts_with("stdin: starts as a png but its header fails"));
    }

    /// ACT-040: the images of a session are in one directory, each once, until it ends.
    #[test]
    fn unpacked_images_share_a_directory() {
        let base = base("unpacked");
        let images = UnpackedImages::default();
        let file = |bytes: &[u8], ext| images.file_in(bytes, ext, || ImageDir::under(&base));
        let one = file(b"GIF89a one", "gif").unwrap();
        let two = file(b"\x89PNG two", "png").unwrap();
        assert_eq!(fs::read(&one).unwrap(), b"GIF89a one");
        assert_eq!(fs::read(&two).unwrap(), b"\x89PNG two");
        assert_eq!(one.parent(), two.parent());
        // the same one again isn't written: a decoded image is kept by its file's time
        let written = fs::metadata(&one).unwrap().modified().unwrap();
        assert_eq!(file(b"GIF89a one", "gif").as_ref(), Ok(&one));
        assert_eq!(fs::metadata(&one).unwrap().modified().unwrap(), written);
        assert_eq!(fs::read_dir(one.parent().unwrap()).unwrap().count(), 2);

        images.close();
        assert_eq!(fs::read_dir(&base).unwrap().count(), 0);
        assert!(file(b"GIF89a late", "gif").is_err());
        assert_eq!(fs::read_dir(&base).unwrap().count(), 0);
        fs::remove_dir_all(&base).unwrap();
    }

    /// One that can't be made is asked for again with the next image.
    #[test]
    fn an_unpacked_image_that_fails_says_why() {
        let base = base("unwritable");
        let images = UnpackedImages::default();
        let gone = base.join("gone");
        let e = images.file_in(b"GIF89a", "gif", || ImageDir::under(&gone));
        assert!(e.unwrap_err().starts_with(&gone.display().to_string()));
        assert!(
            images
                .file_in(b"GIF89a", "gif", || ImageDir::under(&base))
                .is_ok()
        );
        drop(images);
        assert_eq!(fs::read_dir(&base).unwrap().count(), 0);
        fs::remove_dir_all(&base).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn a_sweep_removes_what_the_dead_left() {
        assert_eq!(owner("ada-12-0"), Some(12));
        for other in ["ada-12", "ada-zsh-12", "ada-12-x", "ada--1", "bat-12-0"] {
            assert_eq!(owner(other), None, "{other}");
        }
        // a pid that was a process's, and is no longer
        let mut child = std::process::Command::new("true").spawn().unwrap();
        child.wait().unwrap();
        let base = env::temp_dir().join(format!("ada-sweep-{}", std::process::id()));
        let left = base.join(format!("ada-{}-0", child.id()));
        let (own, other) = (
            base.join(format!("ada-{}-0", std::process::id())),
            base.join("ada-zsh-1"),
        );
        for dir in [&left, &own, &other] {
            fs::create_dir_all(dir).unwrap();
            fs::write(dir.join("stdin.png"), "x").unwrap();
        }
        sweep(&base);
        assert!(!left.exists() && own.exists() && other.exists());
        fs::remove_dir_all(&base).unwrap();
    }
}
