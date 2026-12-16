//! What a document's runs say (PAR-025, MEM-029): the note as it was read, which holds nearly all of it as
//! written, and beside it what the note doesn't: entities, code spans over a line's end, typeset math,
//! a transcluded note's text. A run's [`TextRange`] is of one or the other, told by its top bit, so
//! a range of the one says nothing of how long the other is, and a reload moves each alone.

use crate::text::Text;

/// A run's text: bytes `start..end` of its document's [`DocText`], of the note or, with
/// [`TextRange::ADDED`] set in both, of what was added to it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct TextRange {
    pub start: u32,
    pub end: u32,
}

impl TextRange {
    /// The bit of both ends of a range of the text added.
    pub const ADDED: u32 = 1 << 31;

    /// This range of `text`, the document's [`super::Doc::text`].
    #[inline(always)]
    pub fn of(self, text: &DocText) -> &str {
        let (start, end) = (self.start as usize, self.end as usize);
        match self.is_added() {
            false => &text.note[start..end],
            true => {
                let bit = Self::ADDED as usize;
                &text.added[start - bit..end - bit]
            }
        }
    }

    pub fn len(self) -> usize {
        (self.end - self.start) as usize
    }

    pub fn is_empty(self) -> bool {
        self.start == self.end
    }

    /// Whether it is of the text added, not of the note.
    #[inline(always)]
    pub fn is_added(self) -> bool {
        self.start & Self::ADDED != 0
    }
}

/// A document's text: the note, shared with whoever else holds it, and what was added to it.
#[derive(Clone, Debug, Default)]
pub struct DocText {
    pub note: Text,
    pub added: String,
}

impl DocText {
    /// `text` added: its range.
    pub fn add(&mut self, text: &str) -> TextRange {
        added(&mut self.added, text)
    }
}

/// `text` put at the end of `to`, a document's text added: its range.
pub(super) fn added(to: &mut String, text: &str) -> TextRange {
    let start = to.len();
    to.push_str(text);
    // past this a range would have no room for its bit: the note shows as plain (F-05)
    assert!(
        to.len() < TextRange::ADDED as usize,
        "added text under 2 GiB"
    );
    TextRange {
        start: start as u32 | TextRange::ADDED,
        end: to.len() as u32 | TextRange::ADDED,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_range_is_of_the_note_or_of_what_was_added() {
        let note = Text::from("a &amp; b");
        let mut text = DocText {
            note: note.clone(),
            added: String::new(),
        };
        let amp = text.add("&");
        let more = text.add("é");
        assert_eq!((amp.of(&text), more.of(&text)), ("&", "é"));
        assert!(amp.is_added() && amp.len() == 1 && more.len() == 2);
        let a = TextRange { start: 0, end: 2 };
        assert_eq!(a.of(&text), "a ");
        assert!(!a.is_added());
        // the note isn't copied
        assert!(std::ptr::eq(text.note.as_ptr(), note.as_ptr()));
        assert!(text.add("").is_empty());
    }
}
