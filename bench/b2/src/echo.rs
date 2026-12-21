//! `b2 echo BYTES WORD`: the least a viewer can do, for the `typed` scenario's floor. One thread in raw mode shows
//! WORD, then answers each read of the tty with one write of BYTES bytes that changes the screen (a count beside
//! WORD); `q` quits. What a key costs it is the machine's: two wakes, a read, a write and the pty (BEN-026).

use std::io::{self, Read, Write};

/// One frame of `bytes` bytes (or as many as the word needs): a synchronized update on the first row, padded with
/// attribute resets, which draw nothing.
fn frame(bytes: usize, word: &str, count: u64) -> Vec<u8> {
    const END: &[u8] = b"\x1b[?2026l";
    let mut f = format!("\x1b[?2026h\x1b[H{word} {count:08}").into_bytes();
    while f.len() + END.len() + 3 <= bytes {
        f.extend_from_slice(b"\x1b[m");
    }
    f.extend_from_slice(END);
    f
}

pub fn cmd_echo(args: &[String]) -> io::Result<()> {
    let usage = || io::Error::other("usage: b2 echo BYTES WORD");
    let [bytes, word] = args else {
        return Err(usage());
    };
    let bytes: usize = bytes.parse().map_err(|_| usage())?;
    let mut was: libc::termios = unsafe { std::mem::zeroed() };
    if unsafe { libc::tcgetattr(0, &mut was) } != 0 {
        return Err(io::Error::last_os_error());
    }
    let mut raw = was;
    unsafe {
        libc::cfmakeraw(&mut raw);
        libc::tcsetattr(0, libc::TCSANOW, &raw);
    }
    // no newline in a frame, so std writes it once, at the flush
    let (mut tty_in, mut tty_out) = (io::stdin().lock(), io::stdout().lock());
    let mut key = [0u8; 64];
    let mut count = 0;
    let result = loop {
        let f = frame(bytes, word, count);
        if let Err(e) = tty_out.write_all(&f).and_then(|()| tty_out.flush()) {
            break Err(e);
        }
        match tty_in.read(&mut key) {
            Ok(0) => break Ok(()),
            Ok(n) if key[..n].contains(&b'q') => break Ok(()),
            Ok(_) => count += 1,
            Err(e) => break Err(e),
        }
    };
    unsafe { libc::tcsetattr(0, libc::TCSANOW, &was) };
    result
}
