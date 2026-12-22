//! The file of a piped image (ADR-30): ada's images are read from files, so one on stdin is written to
//! one of its own, which is gone when ada is (ACT-023). Dropping it removes it, and so does a signal that ends
//! ada, as closing its terminal does; what an ada that was killed left, the next piped image removes.

use std::path::{Path, PathBuf};
use std::{env, fs, io};

#[cfg(unix)]
use signal_hook::consts::{SIGHUP, SIGINT, SIGTERM};
#[cfg(unix)]
use signal_hook::iterator::Signals;

use crate::images;

/// A file of the image that was piped, alone in a directory only its owner reads, both removed on drop.
#[derive(Debug)]
pub struct PipedImage {
    dir: PathBuf,
    path: PathBuf,
}

impl PipedImage {
    /// Write `bytes`, an image of extension `ext` by its magic bytes, once its header shows it is
    /// one: what isn't is an error, and nothing is written. The directory is under
    /// `$XDG_RUNTIME_DIR`, a tmpfs cleared at logout, else the temporary directory.
    pub fn new(bytes: &[u8], ext: &str) -> Result<PipedImage, String> {
        images::header_of(bytes)
            .map_err(|e| format!("stdin: starts as a {ext} but its header fails: {e}"))?;
        let base = env::var_os("XDG_RUNTIME_DIR")
            .map(PathBuf::from)
            .filter(|dir| dir.is_absolute() && dir.is_dir())
            .unwrap_or_else(env::temp_dir);
        #[cfg(unix)]
        sweep(&base);
        // caught from before there is a directory, so that no signal finds one it would leave
        #[cfg(unix)]
        let signals = Signals::new([SIGHUP, SIGINT, SIGTERM]);
        let image = PipedImage::write(&base, bytes, ext)?;
        #[cfg(unix)]
        if let Ok(signals) = signals {
            image.remove_on(signals);
        }
        Ok(image)
    }

    /// Where the image is.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Write `bytes` as `stdin.ext` in a directory of its own under `base`.
    fn write(base: &Path, bytes: &[u8], ext: &str) -> Result<PipedImage, String> {
        #[cfg_attr(not(unix), allow(unused_mut))]
        let mut builder = fs::DirBuilder::new();
        #[cfg(unix)]
        std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
        let pid = std::process::id();
        // a directory left by an ada of the same pid that didn't get to remove it is passed over
        let dir = (0..100)
            .map(|n| base.join(format!("ada-{pid}-{n}")))
            .find_map(|dir| match builder.create(&dir) {
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => None,
                created => Some(created.map(|()| dir)),
            })
            .unwrap_or_else(|| Err(io::ErrorKind::AlreadyExists.into()))
            .map_err(|e| format!("stdin: {}: {e}", base.display()))?;
        let image = PipedImage {
            path: dir.join(format!("stdin.{ext}")),
            dir,
        };
        fs::write(&image.path, bytes)
            .map_err(|e| format!("stdin: {}: {e}", image.path.display()))?;
        Ok(image)
    }

    /// Remove it on the first of `signals`, which then ends ada as it would have.
    #[cfg(unix)]
    fn remove_on(&self, mut signals: Signals) {
        let dir = self.dir.clone();
        std::thread::spawn(move || {
            if let Some(signal) = signals.forever().next() {
                let _ = fs::remove_dir_all(dir);
                let _ = signal_hook::low_level::emulate_default_handler(signal);
            }
        });
    }
}

impl Drop for PipedImage {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.dir);
    }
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

    #[test]
    fn a_piped_image_is_removed_on_drop() {
        let base = env::temp_dir().join(format!("ada-piped-{}", std::process::id()));
        fs::create_dir_all(&base).unwrap();
        let image = PipedImage::write(&base, b"GIF89a", "gif").unwrap();
        assert_eq!(fs::read(image.path()).unwrap(), b"GIF89a");
        assert!(image.path().ends_with("stdin.gif"));
        // a second one beside it, as after an ada of the same pid
        let second = PipedImage::write(&base, b"GIF87a", "gif").unwrap();
        assert_ne!(second.path(), image.path());
        drop((image, second));
        assert_eq!(fs::read_dir(&base).unwrap().count(), 0);
        fs::remove_dir_all(&base).unwrap();
    }

    #[test]
    fn what_starts_as_an_image_only_is_refused() {
        let e = PipedImage::new(b"\x89PNG\r\n\x1a\nno header", "png").unwrap_err();
        assert!(e.starts_with("stdin: starts as a png but its header fails"));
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
