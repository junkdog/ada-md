//! What is found in a block's runs once they are whole: Obsidian's highlights, in every dialect, and its
//! tags, in its own. Both read the text as it shows.

use std::borrow::Cow;
use std::ops::Range;

use super::build::is_break;
use super::out::Out;
use crate::doc::{InlineStyle, Run, RunKind, TextRange};

/// A `==` in a text run that may open or close a highlight (OBS-005), and which it does once
/// paired.
struct Delim {
    /// Its run, from the block's first.
    run: usize,
    /// Where it is, as the runs' ranges have it.
    at: u32,
    open: bool,
    close: bool,
    side: Option<Side>,
}

#[derive(Clone, Copy)]
enum Side {
    Open,
    Close,
}

impl Out<'_> {
    /// Whether `run` shows nothing but blanks.
    pub fn is_blank(&self, run: &Run) -> bool {
        match run.kind() {
            RunKind::Text => self.of(run.text).trim().is_empty(),
            RunKind::SoftBreak | RunKind::HardBreak => true,
            RunKind::Math(_)
            | RunKind::InlineImage(_)
            | RunKind::Embed(_)
            | RunKind::FootnoteRef(_) => false,
        }
    }

    /// Whether the character at the start of `range` was escaped: it starts a run of its own, after the
    /// `\`, which nothing else that ends a run ends in.
    fn escaped(&self, range: TextRange) -> bool {
        !range.is_added()
            && (range.start.checked_sub(1))
                .is_some_and(|i| self.note.as_bytes()[i as usize] == b'\\')
    }

    /// Obsidian's highlights (OBS-005), in every dialect (ADR-45: `==` means nothing else), in the runs
    /// from `start` on, a block's: each `==` that pairs is taken out of its run, and the runs between a
    /// pair are highlighted, across emphasis, links and breaks. A `==` pairs as GFM's `~~` does: two
    /// `=` exactly, outside code, opening where it's left-flanking and closing where it's
    /// right-flanking, with the nearest open one before it (so `a == b` and `x==y` alone stay as
    /// written). Its neighbors are the text as shown, with a break as a space and code, an image or a
    /// footnote reference as punctuation. The color emoji after a `==` (`==🔴…==`) stays, as text.
    #[cold]
    #[inline(never)]
    pub fn highlight(&mut self, start: usize) {
        let runs = &self.runs[start..];
        let mut delims: Vec<Delim> = Vec::new();
        for (i, run) in runs.iter().enumerate() {
            if !run.is_text() || run.style.contains(InlineStyle::CODE) {
                continue;
            }
            let s = self.of(run.text);
            // an escaped `=` is none of a `==`'s
            let mut at = usize::from(s.starts_with('=') && self.escaped(run.text));
            while let Some(found) = memchr::memchr(b'=', &s.as_bytes()[at..]) {
                let p = at + found;
                at = p + s[p..].bytes().take_while(|&c| c == b'=').count();
                if at - p != 2 {
                    continue;
                }
                let before = (s[..p].chars().next_back())
                    .unwrap_or_else(|| self.edge(i.checked_sub(1).map(|i| &runs[i]), true));
                let after =
                    (s[at..].chars().next()).unwrap_or_else(|| self.edge(runs.get(i + 1), false));
                let (open, close) = flanking(before, after);
                if open || close {
                    delims.push(Delim {
                        run: i,
                        at: run.text.start + p as u32,
                        open,
                        close,
                        side: None,
                    });
                }
            }
        }
        let mut openers: Vec<usize> = Vec::new();
        let mut paired = false;
        for d in 0..delims.len() {
            if delims[d].close
                && let Some(o) = openers.pop()
            {
                delims[o].side = Some(Side::Open);
                delims[d].side = Some(Side::Close);
                paired = true;
            } else if delims[d].open {
                openers.push(d);
            }
        }
        if !paired {
            return;
        }
        let old = self.runs.split_off(start);
        let mut depth = 0u32;
        let mut delims = delims
            .iter()
            .filter_map(|d| Some((d.run, d.at, d.side?)))
            .peekable();
        let lit = |depth: u32| match depth {
            0 => InlineStyle::NONE,
            _ => InlineStyle::HIGHLIGHT,
        };
        for (i, mut run) in old.into_iter().enumerate() {
            let mut from = run.text.start;
            let mut split = false;
            while let Some((_, at, side)) = delims.next_if(|d| d.0 == i) {
                self.push_part(run, from..at, lit(depth));
                depth = match side {
                    Side::Open => depth + 1,
                    Side::Close => depth - 1,
                };
                from = at + 2;
                split = true;
            }
            if split {
                self.push_part(run, from..run.text.end, lit(depth));
            } else {
                run.style = run.style | lit(depth);
                self.runs.push(run);
            }
        }
    }

    /// The character `run` shows at its end (`last`) or start, for a `==` next to it: a break as a
    /// space, as the block's edge (`None`) is; code, an image, an embed or a footnote reference as
    /// the punctuation around it in the source.
    fn edge(&self, run: Option<&Run>, last: bool) -> char {
        match run {
            Some(r) if r.is_text() && !r.style.contains(InlineStyle::CODE) => {
                let t = self.of(r.text);
                match last {
                    true => t.chars().next_back(),
                    false => t.chars().next(),
                }
                .unwrap_or(' ')
            }
            Some(r) if !is_break(r) => '`',
            _ => ' ',
        }
    }

    /// The part `range` of text run `run`, with `style` added to its own; none if empty.
    fn push_part(&mut self, run: Run, range: Range<u32>, style: InlineStyle) {
        if !range.is_empty() {
            self.runs.push(Run {
                text: TextRange {
                    start: range.start,
                    end: range.end,
                },
                style: run.style | style,
                ..run
            });
        }
    }

    /// Obsidian's tags (OBS-006), in its dialect only (ADR-45: a `#include` or a hashtag in a
    /// README isn't one), in the runs from `start` on, a block's: a `#` at the block's start or after a
    /// space or a break, then [`is_tag_char`]s, at least one of them not a digit (`#12` is no tag, nor
    /// `C#`). Not in code or a link (a URL's `#` follows no space anyway), nor escaped (`\#include`),
    /// nor the keycap emoji `#️⃣`. Its text is styled `TAG`, the `#` too, across text runs of one style
    /// (`#my\_tag` comes as two).
    #[inline(always)]
    pub fn tags(&mut self, start: usize) {
        let held =
            |r: &Run| taggable(r) && memchr::memchr(b'#', self.of(r.text).as_bytes()).is_some();
        if self.runs[start..].iter().any(held) {
            self.tag(start);
        }
    }

    #[cold]
    #[inline(never)]
    fn tag(&mut self, start: usize) {
        let old = self.runs.split_off(start);
        let mut i = 0;
        while i < old.len() {
            if !taggable(&old[i]) {
                self.runs.push(old[i]);
                i += 1;
                continue;
            }
            // a stretch of text runs of one style, read whole
            let more = (old[i + 1..].iter()).take_while(|r| taggable(r) && r.style == old[i].style);
            let runs = &old[i..i + 1 + more.count()];
            let text: Cow<'_, str> = match runs {
                [run] => self.of(run.text).into(),
                _ => runs.iter().map(|r| self.of(r.text)).collect(),
            };
            let before = match i.checked_sub(1).map(|p| &old[p]) {
                None => ' ',
                Some(r) if is_break(r) => ' ',
                Some(r) => self.of(r.text).chars().next_back().unwrap_or('.'),
            };
            // where a run starts with a character escaped: in order, as a stretch may have thousands
            let mut from = 0;
            let starts = runs.iter().filter_map(|r| {
                let at = from;
                from += r.text.len();
                self.escaped(r.text).then_some(at)
            });
            let starts: Vec<usize> = starts.collect();
            let escaped = |at: usize| starts.binary_search(&at).is_ok();
            let tags = tags_of(&text, before, escaped);
            let mut tags = tags.into_iter().peekable();
            let mut from = 0;
            for &run in runs {
                // places in the stretch are moved to the run's range
                let to = from + run.text.len();
                let place = |at: usize| run.text.start + (at - from) as u32;
                let mut at = from;
                while let Some(tag) = tags.peek().filter(|t| t.start < to).cloned() {
                    let part = tag.start.max(at)..tag.end.min(to);
                    self.push_part(run, place(at)..place(part.start), InlineStyle::NONE);
                    self.push_part(run, place(part.start)..place(part.end), InlineStyle::TAG);
                    at = part.end;
                    if tag.end > to {
                        break;
                    }
                    tags.next();
                }
                self.push_part(run, place(at)..run.text.end, InlineStyle::NONE);
                from = to;
            }
            i += runs.len();
        }
    }
}

fn taggable(r: &Run) -> bool {
    r.is_text() && r.link().is_none() && !r.style.contains(InlineStyle::CODE)
}

/// The tags in `s`, after a character `before`; `escaped` says whether the `#` at a place was.
fn tags_of(s: &str, mut before: char, escaped: impl Fn(usize) -> bool) -> Vec<Range<usize>> {
    let mut tags = Vec::new();
    let mut chars = s.char_indices().peekable();
    while let Some((at, c)) = chars.next() {
        // `#️⃣` is the keycap emoji, no tag
        let keycap = matches!(chars.peek(), Some((_, '\u{FE0F}' | '\u{20E3}')));
        if c != '#' || !before.is_whitespace() || keycap || escaped(at) {
            before = c;
            continue;
        }
        let mut end = at + 1;
        let mut named = false;
        while let Some((p, c)) = chars.next_if(|&(_, c)| is_tag_char(c)) {
            named |= !c.is_ascii_digit();
            end = p + c.len_utf8();
            before = c;
        }
        if end == at + 1 {
            before = c;
        }
        if named {
            tags.push(at..end);
        }
    }
    tags
}

/// Whether `c` may be in an Obsidian tag's name: anything but a space, ASCII punctuation other
/// than `-`, `_` and `/`, and Unicode's general and supplemental punctuation, as Obsidian reads
/// tags; past Obsidian, CJK punctuation and the full-width forms of ASCII's end a tag too, so
/// `#读书，` is `#读书`. Letters of any script, digits and emoji are in.
fn is_tag_char(c: char) -> bool {
    let punct = |c: char| c.is_ascii_punctuation() && !matches!(c, '-' | '_' | '/');
    let full_width = (c as u32).checked_sub(0xFEE0).and_then(char::from_u32);
    !(c.is_whitespace()
        || punct(c)
        || ('\u{2000}'..='\u{206F}').contains(&c)
        || ('\u{2E00}'..='\u{2E7F}').contains(&c)
        || matches!(c, '\u{3001}'..='\u{3003}' | '\u{3008}'..='\u{3011}' | '\u{3014}'..='\u{301F}')
        || matches!(
            c,
            '\u{3030}' | '\u{303D}' | '\u{30FB}' | '\u{FF5F}'..='\u{FF65}'
        )
        || (('\u{FF01}'..='\u{FF5E}').contains(&c) && full_width.is_some_and(punct)))
}

/// Whether a delimiter run between `before` and `after` is left-flanking (may open) and
/// right-flanking (may close), as CommonMark has it.
fn flanking(before: char, after: char) -> (bool, bool) {
    let punct = |c: char| c.is_ascii_punctuation();
    let left = !after.is_whitespace() && (!punct(after) || before.is_whitespace() || punct(before));
    let right =
        !before.is_whitespace() && (!punct(before) || after.is_whitespace() || punct(after));
    (left, right)
}
