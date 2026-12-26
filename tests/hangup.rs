//! ada in a terminal that goes away while SIGHUP, which would end it, is ignored: it ends all the
//! same, and doesn't keep a core busy for good (FEAT-043).
#![cfg(all(target_os = "linux", not(miri)))]

use std::fs::File;
use std::io::{self, Read};
use std::os::fd::FromRawFd;
use std::os::unix::process::CommandExt;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};
use std::{fs, ptr, thread};

/// A terminal of 80 by 24: its master, and the side a program has.
fn open_pty() -> (File, File) {
    let (mut master, mut slave) = (-1, -1);
    let size = libc::winsize {
        ws_row: 24,
        ws_col: 80,
        ws_xpixel: 0,
        ws_ypixel: 0,
    };
    // SAFETY: the pointers outlive the call, which takes null for the name and the modes; both
    // descriptors are new and owned by the files alone
    unsafe {
        let opened = libc::openpty(&mut master, &mut slave, ptr::null_mut(), ptr::null(), &size);
        assert_eq!(opened, 0, "{}", io::Error::last_os_error());
        for fd in [master, slave] {
            libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC);
        }
        (File::from_raw_fd(master), File::from_raw_fd(slave))
    }
}

/// ada with `args` as its session's leader in the terminal `slave`, SIGHUP ignored.
fn spawn(slave: File, args: &[&str]) -> Child {
    let mut ada = Command::new(env!("CARGO_BIN_EXE_ada"));
    ada.args(args)
        .stdin(slave.try_clone().unwrap())
        .stdout(slave)
        .stderr(Stdio::piped());
    // SAFETY: only calls that are safe between fork and exec
    unsafe {
        ada.pre_exec(|| {
            libc::signal(libc::SIGHUP, libc::SIG_IGN);
            if libc::setsid() < 0 || libc::ioctl(0, libc::TIOCSCTTY, 0) < 0 {
                return Err(io::Error::last_os_error());
            }
            Ok(())
        });
    }
    ada.spawn().unwrap()
}

/// Read `master` until `text` is on it.
fn wait_for(master: &mut File, text: &str) {
    let (mut seen, mut buf) = (Vec::new(), [0; 4096]);
    while !String::from_utf8_lossy(&seen).contains(text) {
        let n = master.read(&mut buf).unwrap();
        seen.extend_from_slice(&buf[..n]);
    }
}

/// How ada ended, and what it said; killed if it hasn't within 20 s.
fn ended(mut ada: Child) -> (Option<i32>, String) {
    let start = Instant::now();
    let status = loop {
        if let Some(status) = ada.try_wait().unwrap() {
            break status;
        }
        if start.elapsed() > Duration::from_secs(20) {
            ada.kill().unwrap();
            ada.wait().unwrap();
            panic!("ada goes on without its terminal");
        }
        thread::sleep(Duration::from_millis(10));
    };
    let mut said = String::new();
    ada.stderr.unwrap().read_to_string(&mut said).unwrap();
    (status.code(), said)
}

#[test]
fn ada_ends_with_its_terminal() {
    let dir = std::env::temp_dir().join(format!("ada-hangup-{}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    let (note, rec) = (dir.join("note.md"), dir.join("note.rec"));
    fs::write(&note, "# Heading\n\nsentinel\n").unwrap();
    let (note, rec) = (note.to_str().unwrap(), rec.to_str().unwrap());

    let (mut master, slave) = open_pty();
    let ada = spawn(slave, &["--record", rec, note]);
    wait_for(&mut master, "sentinel");
    drop(master);
    let (code, said) = ended(ada);
    assert_eq!(code, Some(2), "{said}");
    assert!(said.contains("ada: terminal: hung up"), "{said}");

    // and a replay that waits for a key
    let (mut master, slave) = open_pty();
    let ada = spawn(slave, &["--replay", rec, "--replay-fast"]);
    wait_for(&mut master, "sentinel");
    // past its last frame, to where it waits
    thread::sleep(Duration::from_millis(200));
    drop(master);
    ended(ada);
    fs::remove_dir_all(&dir).unwrap();
}
