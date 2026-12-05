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

use std::alloc::{self, Layout};
use std::borrow::Borrow;
use std::fmt;
use std::hash::{Hash, Hasher};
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

/// Room to grow in: `cap` bytes, the first `end` of them written, and UTF-8. A string read
/// whole is a buffer with no room, its bytes `kept`'s.
struct Buf {
    ptr: NonNull<u8>,
    cap: usize,
    /// The furthest any text of the buffer was grown to. Bytes before it are never written
    /// again; a text that grows claims the bytes past it by moving it on.
    end: AtomicUsize,
    kept: Option<Arc<str>>,
}

// SAFETY: a `Buf` is bytes in an allocation of its own. Bytes before `end` are only read, and a
// text writes past `end` only after it moved `end` past them, which one text alone can do for
// any one stretch of bytes.
unsafe impl Send for Buf {}
unsafe impl Sync for Buf {}

impl Buf {
    /// A buffer of `cap` bytes, holding `parts` one after the other.
    fn with(cap: usize, parts: &[&str]) -> Self {
        let len: usize = parts.iter().map(|p| p.len()).sum();
        let cap = cap.max(len).max(1);
        let layout = Layout::array::<u8>(cap).expect("a text under isize::MAX bytes");
        // SAFETY: `layout` isn't zero-sized, as `cap` is 1 at least
        let ptr = NonNull::new(unsafe { alloc::alloc(layout) })
            .unwrap_or_else(|| alloc::handle_alloc_error(layout));
        let mut at = 0;
        for part in parts {
            // SAFETY: the parts add up to `len`, which `cap` holds, and the new allocation
            // overlaps none of them
            unsafe {
                std::ptr::copy_nonoverlapping(part.as_ptr(), ptr.as_ptr().add(at), part.len());
            }
            at += part.len();
        }
        Buf {
            ptr,
            cap,
            end: AtomicUsize::new(len),
            kept: None,
        }
    }

    /// A buffer with no room, of `text`'s bytes.
    fn of(text: Arc<str>) -> Self {
        Buf {
            // an empty string's pointer dangles, but isn't null
            ptr: NonNull::from(text.as_bytes()).cast(),
            cap: text.len(),
            end: AtomicUsize::new(text.len()),
            kept: Some(text),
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
        if self.kept.is_some() {
            return;
        }
        let layout = Layout::array::<u8>(self.cap).expect("allocated with this layout");
        // SAFETY: allocated in `Buf::with` with this layout
        unsafe { alloc::dealloc(self.ptr.as_ptr(), layout) }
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
        // a kept string's buffer has no room
        if buf.cap - len >= more.len()
            && buf
                .end
                .compare_exchange(len, len + more.len(), Ordering::AcqRel, Ordering::Acquire)
                .is_ok()
        {
            // SAFETY: moving `end` from this text's length past `more` made those bytes this
            // text's alone: no text reads past its own length, which is `end` at most, and no
            // other can move `end` from where this one put it back over them; `cap` holds them,
            // and a buffer with room is its own allocation, no kept string's
            unsafe {
                let at = buf.ptr.as_ptr().add(len);
                std::ptr::copy_nonoverlapping(more.as_ptr(), at, more.len());
            }
            self.len += more.len();
            return;
        }
        let len = len + more.len();
        let buf = Buf::with((2 * len).max(MIN_ROOM), &[self.as_str(), more]);
        *self = Text {
            buf: Arc::new(buf),
            len,
        };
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
        Text::from(Arc::<str>::from(""))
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

impl From<Arc<str>> for Text {
    fn from(text: Arc<str>) -> Self {
        let len = text.len();
        Text {
            buf: Arc::new(Buf::of(text)),
            len,
        }
    }
}

impl From<&str> for Text {
    fn from(text: &str) -> Self {
        Text::from(Arc::<str>::from(text))
    }
}

impl From<String> for Text {
    fn from(text: String) -> Self {
        Text::from(Arc::<str>::from(text))
    }
}

impl From<&Text> for Arc<str> {
    fn from(text: &Text) -> Self {
        match &text.buf.kept {
            Some(kept) if kept.len() == text.len => Arc::clone(kept),
            _ => Arc::from(text.as_str()),
        }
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

    fn buf_of(text: &Text) -> Option<*const Buf> {
        text.buf.kept.is_none().then_some(Arc::as_ptr(&text.buf))
    }

    #[test]
    fn grows_in_place_and_keeps_what_was_read() {
        let mut text = Text::from("one\n");
        text.push_str("two\n");
        let first = buf_of(&text);
        assert!(first.is_some(), "a fixed text moves into a buffer");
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
        let mut copies = 0;
        let mut last = None;
        for _ in 0..10_000 {
            text.push_str(line);
            if buf_of(&text) != last {
                copies += 1;
                last = buf_of(&text);
            }
        }
        assert_eq!(text.len(), 10_000 * line.len());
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
        assert_eq!(Arc::<str>::from(&text).as_ref(), "grün ✜ ünïcode\n");
    }

    #[test]
    fn a_string_read_whole_is_kept_not_copied() {
        let read: Arc<str> = "read\n".into();
        let text = Text::from(Arc::clone(&read));
        assert!(std::ptr::eq(text.as_ptr(), read.as_ptr()));
        assert!(Arc::ptr_eq(&Arc::<str>::from(&text), &read));
        assert_eq!(size_of::<Text>(), size_of::<Arc<str>>());
        assert_eq!(size_of::<Option<Text>>(), size_of::<Text>());
        assert_eq!(&*Text::default(), "");
    }
}
