//! What stage 3 writes: the document's lists, as far as they are read.

use std::collections::HashMap;

use foldhash::fast::FixedState;

use crate::doc::text::added;
use crate::doc::{
    Footnote, FootnoteId, InlineStyle, LineRange, LinkRef, Run, RunKind, TextRange, tex,
};

/// The inline part of the document being written. A run's text is a range of the note, or of what was
/// added past it.
pub struct Out<'a> {
    pub note: &'a str,
    pub added: String,
    pub runs: Vec<Run>,
    pub links: Vec<LinkRef>,
    pub math: Vec<TextRange>,
    pub footnotes: Vec<Footnote>,
    pub ids: HashMap<Box<str>, FootnoteId, FixedState>,
    /// The footnotes referred to, in order.
    pub order: Vec<FootnoteId>,
    /// How many more bytes of definitions links may copy.
    pub expansion: usize,
}

/// A run's text, style and kind, its line and link still to be given.
pub type Shown = (TextRange, InlineStyle, RunKind);

impl Out<'_> {
    pub fn add(&mut self, text: &str) -> TextRange {
        added(&mut self.added, text)
    }

    /// What `range` says.
    #[inline(always)]
    pub fn of(&self, range: TextRange) -> &str {
        let (from, to) = (range.start as usize, range.end as usize);
        match range.is_added() {
            false => &self.note[from..to],
            true => {
                let bit = TextRange::ADDED as usize;
                &self.added[from - bit..to - bit]
            }
        }
    }

    /// The footnote of `label`, whose key ([`super::scan::label_key`]) is `key`.
    pub fn footnote(&mut self, label: &str, key: String) -> FootnoteId {
        if let Some(&id) = self.ids.get(&*key) {
            return id;
        }
        let id = self.footnotes.len() as FootnoteId;
        self.footnotes.push(Footnote {
            label: label.into(),
            number: 0,
            anchor: None,
            blocks: Vec::new(),
            src: LineRange::NONE,
        });
        self.ids.insert(key.into(), id);
        id
    }

    /// Math typeset as `shown`, `tex` searched behind it (OBS-003).
    pub fn typeset(&mut self, shown: &str, tex: &str) -> Shown {
        let id = self.math.len() as u32;
        let range = self.add(tex);
        self.math.push(range);
        (self.add(shown), InlineStyle::NONE, RunKind::Math(id))
    }

    /// Display math where no block can go: typeset when it is one row, else its TeX as code on one line.
    pub fn display_inline(&mut self, tex: &str) -> Shown {
        if let Some([row]) = tex::display(tex).as_deref() {
            return self.typeset(&row.text, tex);
        }
        let flat = tex.trim().replace('\n', " ");
        (self.add(&flat), InlineStyle::CODE, RunKind::Text)
    }
}
