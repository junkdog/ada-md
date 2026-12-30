//! `--print --follow` of a pipe, to its end.
#![cfg(not(miri))]

use std::io::Write;
use std::process::{Command, Stdio};

/// What ada prints of `input`, followed on stdin or printed whole.
fn printed(input: &[u8], follow: bool) -> String {
    let mut ada = Command::new(env!("CARGO_BIN_EXE_ada"));
    ada.args(["--print", "--no-images", "-l", "txt"])
        .args(follow.then_some("--follow"))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped());
    let mut ada = ada.spawn().unwrap();
    ada.stdin.take().unwrap().write_all(input).unwrap();
    let out = ada.wait_with_output().unwrap();
    assert!(out.status.success());
    String::from_utf8(out.stdout).unwrap()
}

/// UTF-16 cut inside a character ends in the character for one that can't be read, as it does printed
/// whole.
#[test]
fn utf_16_cut_inside_a_character() {
    // `ab`, then a byte alone, or the first half of a pair, or neither
    for (cut, ends) in [
        (&b"c"[..], "ab\u{fffd}"),
        (b"\x3e\xd8", "ab\u{fffd}"),
        (b"", "ab"),
    ] {
        let input = [&b"\xff\xfea\0b\0"[..], cut].concat();
        let whole = printed(&input, false);
        assert!(whole.contains(ends), "{whole:?}");
        let followed = printed(&input, true);
        assert!(followed.contains(ends), "{followed:?}");
        assert_eq!(followed.contains('\u{fffd}'), !cut.is_empty());
    }
}
