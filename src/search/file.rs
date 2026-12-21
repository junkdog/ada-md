//! The searchable text of a [whole file](crate::doc::CodeBlock::whole_file) (SRCH-006): a file of
//! code, a log, a man page. Its units are its lines, so it is searched in the text its document
//! holds, with only where each line starts beside it. A line not shown as it is written (tabs,
//! other control characters) is searched as shown, in a copy; the `\r` of a line that ends in
//! `\r\n` isn't in its line, and no pattern [compiled](super::compile) here takes it for `.`.
//!
//! Copied out whole, as a note's units are, an 80 MB log took 160 MB more on its first search.
//!
//! Held to the units of the same text in a note's block by `layout::tests`.

use std::ops::Range;

use super::splice::stays_in_line;
use super::{MAX_MATCHES, Match, Regex, SearchMap, UnitKind};
use crate::doc::{BlockKind, CodeBlock, Doc, UnitId, line_starts};
use crate::layout::{block_needs_expanding, expand_tabs_onto, needs_expanding, seek};
use crate::text::Text;

/// A whole file's lines, the search's units.
#[derive(Debug, PartialEq, Eq)]
pub(super) struct Lines {
    /// The file's text, shared with its document.
    text: Text,
    /// Where each line starts in it.
    starts: Vec<u32>,
    /// The lines not shown as they are written, as shown, a `\n` after each.
    copied: String,
    /// Those lines, in order.
    copies: Vec<Copied>,
}

/// A line of [`Lines::copied`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Copied {
    line: UnitId,
    /// Where it starts there.
    start: u32,
}

/// The block of a document that is a whole file, unless it shows as a diagram.
fn whole_file(doc: &Doc) -> Option<&CodeBlock> {
    match &doc.blocks.first()?.kind {
        BlockKind::Code(code) if code.whole_file && code.diagram.is_none() => Some(code),
        _ => None,
    }
}

impl Lines {
    /// The lines of `doc`, if it is a whole file.
    pub fn of(doc: &Doc) -> Option<Self> {
        let code = whole_file(doc)?;
        let lines = doc.unit_count as usize;
        let mut starts = match doc.line_starts.get(..lines) {
            Some(starts) => starts.to_vec(),
            // a piece of a longer file has none (`doc::file::code_piece`)
            None => line_starts(&code.text),
        };
        // a text without lines starts one
        starts.truncate(lines);
        let mut of = Lines {
            text: code.text.clone(),
            starts,
            copied: String::new(),
            copies: Vec::new(),
        };
        of.copy_from(0);
        Some(of)
    }

    /// Take the lines `doc`, whose lines these are, [grew](crate::doc::file::append) by; false
    /// when it's no whole file.
    pub fn grow(&mut self, doc: &Doc) -> bool {
        let first = self.starts.len();
        let (Some(code), Some(new)) = (
            whole_file(doc),
            doc.line_starts.get(first..doc.unit_count as usize),
        ) else {
            return false;
        };
        self.text = code.text.clone();
        self.starts.extend_from_slice(new);
        self.copy_from(first);
        true
    }

    /// Copy the lines from `first` on that aren't shown as they are written.
    fn copy_from(&mut self, first: usize) {
        let Some(&from) = self.starts.get(first) else {
            return;
        };
        let rest = self.text.len() - from as usize;
        if !block_needs_expanding(&self.text[from as usize..]) {
            return;
        }
        for line in first..self.starts.len() {
            let written = written(&self.text, &self.starts, line);
            if !needs_expanding(written) {
                continue;
            }
            if self.copied.is_empty() {
                // for all of them up front, as a layout takes it: what isn't filled isn't touched
                self.copied.reserve(rest + rest / 4);
            }
            self.copies.push(Copied {
                line: line as UnitId,
                start: self.copied.len() as u32,
            });
            expand_tabs_onto(written, &mut self.copied);
            self.copied.push('\n');
        }
    }

    pub fn len(&self) -> usize {
        self.starts.len()
    }

    /// The first line past `from` that starts `bytes` or more after it, or the line count.
    pub fn line_past(&self, from: usize, bytes: usize) -> usize {
        let Some(&start) = self.starts.get(from) else {
            return self.starts.len();
        };
        let to = start as usize + bytes;
        from + 1 + self.starts[from + 1..].partition_point(|&s| (s as usize) < to)
    }

    /// The first of the lines before `until` that take `bytes` at most, or the one before it alone.
    pub fn line_before(&self, until: usize, bytes: usize) -> usize {
        let last = until.saturating_sub(1);
        let end = (self.starts.get(until)).map_or(self.text.len(), |&s| s as usize);
        let before = &self.starts[..last.min(self.starts.len())];
        before.partition_point(|&s| s as usize + bytes < end)
    }

    /// Line `line` as shown.
    pub fn line(&self, line: UnitId) -> &str {
        match self.copies.binary_search_by_key(&line, |c| c.line) {
            Ok(i) => &self.copied[self.copies[i].start as usize..self.copy_end(i)],
            Err(_) if (line as usize) < self.starts.len() => {
                written(&self.text, &self.starts, line as usize)
            }
            Err(_) => "",
        }
    }

    /// Where copy `i` ends, before its `\n`.
    fn copy_end(&self, i: usize) -> usize {
        (self.copies.get(i + 1)).map_or(self.copied.len(), |c| c.start as usize) - 1
    }

    /// Every match of `re` in the lines from `first` on, put after those in the lines before them,
    /// `out`, [`MAX_MATCHES`] in all. False, and `out` is left as it was, where matches in some of
    /// the lines can't be told alone: the pattern may match across them.
    pub fn find_from(&self, re: &Regex, first: UnitId, out: &mut Vec<Match>) -> bool {
        let alone = stays_in_line(re.as_str());
        if !alone && first > 0 {
            return false;
        }
        if !alone && out.len() < MAX_MATCHES {
            let text: &str = &self.text;
            let text = text.strip_suffix('\n').unwrap_or(text);
            if !self.copies.is_empty() || memchr::memchr(b'\r', text.as_bytes()).is_some() {
                *out = self.as_units().find(re);
                return true;
            }
        }
        self.find_lines(re, first..self.starts.len() as UnitId, out);
        true
    }

    /// Every match of `re` in lines `lines`, put after `out`'s, [`MAX_MATCHES`] in all: a pattern
    /// that [stays in a line](stays_in_line), or one in a file whose text is what shows, matched
    /// in all its lines.
    pub fn find_lines(&self, re: &Regex, lines: Range<UnitId>, out: &mut Vec<Match>) {
        let first = lines.start;
        let Some(&from) = self.starts.get(first as usize) else {
            return;
        };
        if out.len() >= MAX_MATCHES || lines.is_empty() {
            return;
        }
        let text: &str = &self.text;
        let text = text.strip_suffix('\n').unwrap_or(text);
        // up to the next line's `\n`, which no pattern matched here takes
        let text = match self.starts.get(lines.end as usize) {
            Some(&next) => &text[..next as usize - 1],
            None => text,
        };

        // the copied lines' matches, and the text's but for those lines', both in order
        let skipped = self.copies.partition_point(|c| c.line < first);
        let to = self.copies.partition_point(|c| c.line < lines.end);
        let copies = &self.copies[skipped..to];
        let at_copy =
            |i: usize| (self.copies.get(i)).map_or(self.copied.len(), |c| c.start as usize);
        let (base, past) = (at_copy(skipped), at_copy(to));
        let mut at = 0;
        let in_copies = re.find_iter(&self.copied[base..past]).filter_map(|m| {
            if m.is_empty() {
                return None;
            }
            let start = (base + m.start()) as u32;
            at = seek(copies, at, |c| c.start <= start) - 1;
            let end = (base + m.end()).min(self.copy_end(skipped + at)) as u32;
            let copy = copies[at];
            (start < end).then(|| Match {
                unit: copy.line,
                start: start - copy.start,
                end: end - copy.start,
            })
        });
        let (mut line, mut near) = (first as usize, 0);
        let in_text = re.find_iter(&text[from as usize..]).filter_map(|m| {
            if m.is_empty() {
                return None;
            }
            let start = from + m.start() as u32;
            line = seek(&self.starts, line, |&s| s <= start) - 1;
            near = seek(copies, near, |c| (c.line as usize) < line);
            if (copies.get(near)).is_some_and(|c| c.line as usize == line) {
                return None;
            }
            let at = self.starts[line];
            let end = at + written(text, &self.starts, line).len() as u32;
            let end = end.min(from + m.end() as u32);
            (start < end).then(|| Match {
                unit: line as UnitId,
                start: start - at,
                end: end - at,
            })
        });
        let mut in_copies = in_copies.peekable();
        for m in in_text {
            while let Some(copied) = in_copies.next_if(|c| c.unit < m.unit) {
                out.push(copied);
            }
            out.push(m);
            if out.len() >= MAX_MATCHES {
                out.truncate(MAX_MATCHES);
                return;
            }
        }
        out.extend(in_copies.take(MAX_MATCHES - out.len()));
    }

    /// Every line as shown, as a note's units are: for a pattern that may match across lines, in a
    /// file where the text between them isn't what shows.
    fn as_units(&self) -> SearchMap {
        let mut map = SearchMap::default();
        (map.text).reserve(self.text.len() + self.copied.len() + 1);
        map.units.reserve(self.starts.len());
        // the next copy, walked beside the lines
        let mut next = 0;
        for line in 0..self.starts.len() {
            let shown = match self.copies.get(next) {
                Some(c) if c.line as usize == line => {
                    next += 1;
                    &self.copied[c.start as usize..self.copy_end(next - 1)]
                }
                _ => written(&self.text, &self.starts, line),
            };
            map.push(shown, UnitKind::Visible);
        }
        map.text.pop();
        map
    }
}

/// Line `line` of `text`, whose lines start at `starts`, as it is written.
fn written<'a>(text: &'a str, starts: &[u32], line: usize) -> &'a str {
    let start = starts[line] as usize;
    let line = match starts.get(line + 1) {
        Some(&next) => &text[start..next as usize - 1],
        None => {
            let rest = &text[start..];
            rest.strip_suffix('\n').unwrap_or(rest)
        }
    };
    line.strip_suffix('\r').unwrap_or(line)
}

#[cfg(test)]
mod tests {
    use super::super::compile;
    use super::*;
    use crate::doc::file::{Shared, append, code};

    /// At [`MAX_MATCHES`] the first matches are kept, a copied line's among them, and a file that
    /// grows past it adds none.
    #[test]
    fn the_first_matches_are_kept() {
        let re = compile("x").unwrap();
        // every third line is copied
        let line = |i: usize| match i % 3 {
            0 => "\tx x\n",
            _ => "x x\n",
        };
        let lines = MAX_MATCHES / 2 - 2;
        let text: String = (0..lines).map(line).collect();
        let mut doc = code(&text, None);
        let mut map = Lines::of(&doc).unwrap();
        let mut found = Vec::new();
        assert!(map.find_from(&re, 0, &mut found));
        assert_eq!(found.len(), MAX_MATCHES - 4);
        assert_eq!(found, map.as_units().find(&re));

        let more: String = (lines..lines + 9).map(line).collect();
        assert!(append(&mut doc, (&more, None), &Shared::default()));
        assert!(map.grow(&doc));
        assert!(map.find_from(&re, lines as UnitId, &mut found));
        assert_eq!(found.len(), MAX_MATCHES);
        assert_eq!(found, map.as_units().find(&re));
        assert!(map.find_from(&re, lines as UnitId + 5, &mut found));
        assert_eq!(found.len(), MAX_MATCHES);

        // copied lines alone, past it
        let map = Lines::of(&code(&"\tx x\n".repeat(lines + 9), None)).unwrap();
        found.clear();
        assert!(map.find_from(&re, 0, &mut found));
        assert_eq!(found.len(), MAX_MATCHES);
        assert_eq!(found, map.as_units().find(&re));
    }
}
