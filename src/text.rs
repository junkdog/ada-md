//! Text that grows at its end without being copied each time (FEAT-027). A document that follows
//! a growing input holds its text several times over: as read, as shown, as a highlight job
//! reads it. With `Arc<str>` each batch of lines read meant copying all of it, three times, so
//! that a 200 MB log took ~0.4 ms a MB a copy for every line that came in.
//!
//! A [`Text`] is a length into a buffer that has room past it. Its bytes up to the furthest any
//! text of the buffer was grown to are written once and never again; each text reads only up to
//! its own length. Growing writes past that furthest end, so no text reads what is being
//! written, and a text whose end isn't the furthest (another grew past it first) copies, as one
//! that runs out of room does: into a buffer twice as long, so that copies add up to twice the
//! text at most. The room a buffer doesn't fill is never touched, and so isn't resident.
//!
//! A [`String`] becomes a text in its own allocation, whatever room it has left being the
//! text's, so that a file is read once into the bytes every holder of it shares (MEM-028).

use std::borrow::Borrow;
use std::fmt;
use std::hash::{Hash, Hasher};
use std::mem::ManuallyDrop;
use std::ops::Deref;
use std::ptr::NonNull;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

/// Text shared by its holders: the first `len` bytes of a buffer, as long as a `&str` and an
/// `Arc<str>`, so that a code block holding two is no bigger.
#[derive(Clone)]
pub struct Text {
    buf: Arc<Buf>,
    len: usize,
}

/// Room to grow in: a `Vec<u8>`'s allocation of `cap` bytes, the first `end` of them written, and
/// UTF-8.
struct Buf {
    ptr: NonNull<u8>,
    cap: usize,
    /// The furthest any text of the buffer was grown to. Bytes before it are never written
    /// again; a text that grows claims the bytes past it by moving it on.
    end: AtomicUsize,
}

// SAFETY: a `Buf` is bytes in an allocation of its own. Bytes before `end` are only read, and a
// text writes past `end` only after it moved `end` past them, which one text alone can do for
// any one stretch of bytes.
unsafe impl Send for Buf {}
unsafe impl Sync for Buf {}

impl Buf {
    /// `text`'s allocation, with whatever room it has.
    fn of(text: String) -> Self {
        let mut bytes = ManuallyDrop::new(text.into_bytes());
        Buf {
            // the `Vec`'s own pointer, as a slice's may not be written past its length through
            ptr: NonNull::new(bytes.as_mut_ptr()).expect("a Vec's pointer is never null"),
            cap: bytes.capacity(),
            end: AtomicUsize::new(bytes.len()),
        }
    }

    /// The first `len` bytes, as text.
    ///
    /// SAFETY: `len` is the length of a text of this buffer: no more than `end`, and on a
    /// character's boundary.
    unsafe fn str(&self, len: usize) -> &str {
        // SAFETY: the caller's; the bytes before `end` are written, UTF-8, and not written again
        unsafe { std::str::from_utf8_unchecked(std::slice::from_raw_parts(self.ptr.as_ptr(), len)) }
    }
}

impl Drop for Buf {
    fn drop(&mut self) {
        // SAFETY: `Buf::of` took the pointer and the capacity from a `Vec<u8>` it didn't drop
        drop(unsafe { Vec::from_raw_parts(self.ptr.as_ptr(), 0, self.cap) });
    }
}

/// The least room a text that grows starts with.
const MIN_ROOM: usize = 4096;

impl Text {
    pub fn as_str(&self) -> &str {
        // SAFETY: a text's length is one its buffer's end was at or past, on the boundary of a
        // `&str` written there
        unsafe { self.buf.str(self.len) }
    }

    /// Append `more`: in the room past the text, when it is the furthest its buffer was grown
    /// to and the room holds `more`, else in a new buffer twice as long as the text with it.
    pub fn push_str(&mut self, more: &str) {
        if more.is_empty() {
            return;
        }
        let (buf, len) = (&self.buf, self.len);
        if buf.cap - len >= more.len()
            && buf
                .end
                .compare_exchange(len, len + more.len(), Ordering::AcqRel, Ordering::Acquire)
                .is_ok()
        {
            // SAFETY: moving `end` from this text's length past `more` made those bytes this
            // text's alone: no text reads past its own length, which is `end` at most, and no
            // other can move `end` from where this one put it back over them; `cap` holds them
            unsafe {
                let at = buf.ptr.as_ptr().add(len);
                std::ptr::copy_nonoverlapping(more.as_ptr(), at, more.len());
            }
            self.len += more.len();
            return;
        }
        let mut text = String::with_capacity((2 * (len + more.len())).max(MIN_ROOM));
        text.push_str(self);
        text.push_str(more);
        *self = Text::from(text);
    }
}

/// Text read past a document's end (FEAT-027): `text` from byte `from` on, `text` before it the
/// document's text when the reader made it. A recording keeps those bytes alone, and reads them
/// back as a text of their own.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Tail {
    pub text: Text,
    pub from: usize,
}

impl Tail {
    /// The text read past the document's end.
    pub fn more(&self) -> &str {
        &self.text[self.from..]
    }

    /// The document's text with what was read past it, when the reader made it and the
    /// document's text is `len` bytes.
    pub fn whole(&self, len: usize) -> Option<&Text> {
        (self.from == len).then_some(&self.text)
    }
}

impl Default for Text {
    fn default() -> Self {
        Text::from(String::new())
    }
}

impl Deref for Text {
    type Target = str;

    fn deref(&self) -> &str {
        self.as_str()
    }
}

impl AsRef<str> for Text {
    fn as_ref(&self) -> &str {
        self
    }
}

impl Borrow<str> for Text {
    fn borrow(&self) -> &str {
        self
    }
}

/// In the string's own allocation.
impl From<String> for Text {
    fn from(text: String) -> Self {
        let len = text.len();
        Text {
            buf: Arc::new(Buf::of(text)),
            len,
        }
    }
}

impl From<&str> for Text {
    fn from(text: &str) -> Self {
        Text::from(String::from(text))
    }
}

impl PartialEq for Text {
    fn eq(&self, other: &Self) -> bool {
        self.as_str() == other.as_str()
    }
}

impl Eq for Text {}

impl PartialEq<str> for Text {
    fn eq(&self, other: &str) -> bool {
        self.as_str() == other
    }
}

impl Hash for Text {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.as_str().hash(state);
    }
}

impl fmt::Debug for Text {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Debug::fmt(self.as_str(), f)
    }
}

impl fmt::Display for Text {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(self.as_str(), f)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn buf_of(text: &Text) -> *const Buf {
        Arc::as_ptr(&text.buf)
    }

    #[test]
    fn grows_in_place_and_keeps_what_was_read() {
        let mut text = Text::from("one\n");
        let read = buf_of(&text);
        text.push_str("two\n");
        let first = buf_of(&text);
        assert_ne!(first, read, "a text with no room moves into a buffer");
        let before = text.clone();
        text.push_str("three\n");
        assert_eq!(buf_of(&text), first, "room left: no copy");
        assert_eq!(&*text, "one\ntwo\nthree\n");
        assert_eq!(
            &*before, "one\ntwo\n",
            "a text read before keeps its length"
        );
        text.push_str("");
        assert_eq!(&*text, "one\ntwo\nthree\n");
    }

    #[test]
    fn a_text_behind_the_furthest_end_copies() {
        let mut a = Text::from("x");
        a.push_str("y");
        let mut b = a.clone();
        a.push_str("a");
        b.push_str("b");
        assert_ne!(
            buf_of(&a),
            buf_of(&b),
            "b's end isn't the buffer's: it copies"
        );
        assert_eq!((&*a, &*b), ("xya", "xyb"));
        // and b, in a buffer of its own, grows there
        let own = buf_of(&b);
        b.push_str("c");
        assert_eq!((buf_of(&b), &*b), (own, "xybc"));
    }

    #[test]
    fn out_of_room_doubles() {
        let mut text = Text::default();
        let line = "0123456789abcdef\n";
        // Miri takes minutes for them all
        let lines = if cfg!(miri) { 500 } else { 10_000 };
        let mut copies = 0;
        let mut last = buf_of(&text);
        for _ in 0..lines {
            text.push_str(line);
            if buf_of(&text) != last {
                copies += 1;
                last = buf_of(&text);
            }
        }
        assert_eq!(text.len(), lines * line.len());
        assert!(text.lines().all(|l| l == "0123456789abcdef"));
        // twice the length each time: a handful of copies for 170 KB
        assert!(copies <= 8, "{copies} copies");
    }

    #[test]
    fn grows_while_other_threads_read() {
        let mut text = Text::from("");
        let mut readers = Vec::new();
        for i in 0..2000 {
            text.push_str(&format!("line {i}\n"));
            if i % 100 == 0 {
                let seen = text.clone();
                readers.push(std::thread::spawn(move || {
                    let n = seen.lines().count();
                    assert!(
                        seen.lines()
                            .enumerate()
                            .all(|(i, l)| l == format!("line {i}"))
                    );
                    n
                }));
            }
        }
        let counts: Vec<_> = readers.into_iter().map(|r| r.join().unwrap()).collect();
        assert_eq!(counts, (0..20).map(|k| k * 100 + 1).collect::<Vec<_>>());
    }

    #[test]
    fn utf8_stays_whole() {
        let mut text = Text::from("grün ");
        text.push_str("✜ ünïcode\n");
        assert_eq!(&*text, "grün ✜ ünïcode\n");
    }

    #[test]
    fn a_string_becomes_a_text_uncopied_and_grows_in_its_room() {
        let mut read = String::with_capacity(64);
        read.push_str("read\n");
        let at = read.as_ptr();
        let mut text = Text::from(read);
        assert_eq!(text.as_ptr(), at);
        let before = text.clone();
        text.push_str("on\n");
        assert_eq!(
            (text.as_ptr(), &*text, &*before),
            (at, "read\non\n", "read\n")
        );
        // past its room, a copy
        text.push_str(&"x".repeat(64));
        assert_ne!(text.as_ptr(), at);
        assert_eq!(&*before, "read\n");
        assert_eq!(size_of::<Text>(), size_of::<Arc<str>>());
        assert_eq!(size_of::<Option<Text>>(), size_of::<Text>());
        assert_eq!(&*Text::default(), "");
    }
}
