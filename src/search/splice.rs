//! A search kept across a reload that parsed only what changed (SRCH-008): the units of the blocks
//! replaced are cut out of the search map and the new blocks' put in their place, only those are
//! matched again, and only their matches projected. What's kept moves as the IR's ids and the
//! layout's rows did ([`crate::layout::splice`]).
//!
//! Held to a map built, matched and projected whole by the `reparse` fuzz target and
//! `doc::reparse`'s tests; architecture §6, "Kept across a reload".

use std::ops::Range;

use regex::Regex;

use super::{
    Cells, MAX_MATCHES, Match, Projection, SearchMap, Texts, Unit, UnitKind, cells, collect,
};
use crate::doc::{Doc, Spliced};
use crate::layout::{Cut, Layout, put, reserve};
use crate::theme::Glyphs;

/// What a [`SearchMap::splice`] replaced: of the units in text, of the TeX behind math and of the
/// links' hidden text, the old ones and how many took their place, each in the old map's indices.
#[derive(Debug)]
pub struct NewUnits {
    cuts: [Cut; 3],
    /// The new units, in the same order, a `\n` after each.
    units: SearchMap,
}

impl SearchMap {
    /// The map of a document before the reparse `s` made it `doc`, made the one
    /// [`SearchMap::build`] makes of `doc`, by reading only the new blocks.
    pub fn splice(&mut self, doc: &Doc, glyphs: &Glyphs, s: &Spliced) -> NewUnits {
        let (from, to, by) = (s.from, s.to, s.after);
        let mut texts = Texts::new(from.units..to.units.wrapping_add(by.units));
        let blocks = &doc.blocks[s.blocks.start..][..s.new];
        collect(blocks, doc, glyphs, &mut texts);
        let links = from.links as usize..to.links.wrapping_add(by.links) as usize;
        let new = SearchMap::of(texts, doc, links);

        // the old units replaced, by what they show on
        let (old_tex, old_hidden) = self.sections();
        let (tex, hidden) = new.sections();
        let shows_on = |u: &Unit| match u.kind {
            UnitKind::Visible => 0,
            UnitKind::Behind { unit, .. } => unit,
            UnitKind::Hidden { owner } => owner,
        };
        let held = |section: Range<usize>, ids: Range<u32>| {
            let units = &self.units[section.clone()];
            let at = |id| (section.start + units.partition_point(|u| shows_on(u) < id)) as u32;
            at(ids.start)..at(ids.end)
        };
        let cuts = [
            Cut {
                old: from.units..to.units,
                new: tex as u32,
            },
            Cut {
                old: held(old_tex..old_hidden, from.units..to.units),
                new: (hidden - tex) as u32,
            },
            Cut {
                old: held(old_hidden..self.units.len(), from.links..to.links),
                new: (new.units.len() - hidden) as u32,
            },
        ];
        // what the units kept show on moved with the IR's ids; those replaced go below
        let past = |n: u32, end: u32, by: u32| if n >= end { n.wrapping_add(by) } else { n };
        for u in &mut self.units[old_tex..] {
            match &mut u.kind {
                UnitKind::Visible => {}
                UnitKind::Behind { unit, .. } => *unit = past(*unit, to.units, by.units),
                UnitKind::Hidden { owner } => *owner = past(*owner, to.links, by.links),
            }
        }

        // a `\n` after the last unit too, so each takes the bytes up to the next one's. From the
        // last cut back: the first moves most of the text, the others little
        if !self.units.is_empty() {
            self.text.push('\n');
        }
        let start_in = |map: &SearchMap, i: usize| {
            (map.units.get(i)).map_or(map.text.len(), |u| u.start as usize)
        };
        let mut end = new.units.len();
        for cut in cuts.iter().rev() {
            let part = end - cut.new as usize..end;
            end = part.start;
            let units = cut.old.start as usize..cut.old.end as usize;
            let text = start_in(self, units.start)..start_in(self, units.end);
            let new_text = start_in(&new, part.start)..start_in(&new, part.end);
            let moved = |u: &Unit, by: u32| Unit {
                start: u.start.wrapping_add(by),
                end: u.end.wrapping_add(by),
                kind: u.kind,
            };
            let into = (text.start as u32).wrapping_sub(new_text.start as u32);
            let on = (new_text.len() as u32).wrapping_sub(text.len() as u32);
            let after = units.start + part.len();
            reserve(&mut self.text, new_text.len(), &text);
            self.text.replace_range(text, &new.text[new_text]);
            put(
                &mut self.units,
                units,
                new.units[part].iter().map(|u| moved(u, into)),
            );
            if on != 0 {
                for u in &mut self.units[after..] {
                    *u = moved(u, on);
                }
            }
        }
        self.text.pop();
        NewUnits { cuts, units: new }
    }

    /// Where the TeX behind math starts in the units, and where links' hidden text does.
    fn sections(&self) -> (usize, usize) {
        let tex = (self.units).partition_point(|u| u.kind == UnitKind::Visible);
        let hidden = (self.units).partition_point(|u| !matches!(u.kind, UnitKind::Hidden { .. }));
        (tex, hidden)
    }
}

/// The matches of `re`, compiled from `pattern`, in a map [spliced](SearchMap::splice), from those
/// it had before and the new units': what [`SearchMap::find`] finds, and which of `old` were
/// replaced. `None` where only that can tell: a pattern that may match across units, or more
/// matches than are kept.
pub fn rematch(
    re: &Regex,
    pattern: &str,
    old: &[Match],
    new: &NewUnits,
) -> Option<(Vec<Match>, [Cut; 3])> {
    if old.len() >= MAX_MATCHES || !stays_in_line(pattern) {
        return None;
    }
    let found = new.units.find(re);
    let mut all = Vec::with_capacity(old.len() + found.len());
    let mut cuts = [const { Cut { old: 0..0, new: 0 } }; 3];
    let moved = |m: &Match, by: u32| Match {
        unit: m.unit.wrapping_add(by),
        ..*m
    };
    // how many of `old` and `found` are taken, the new units before this cut's, and how far the
    // units kept have moved
    let (mut kept, mut taken, mut units, mut by) = (0, 0, 0u32, 0u32);
    for (cut, replaced) in new.cuts.iter().zip(&mut cuts) {
        let start = old.partition_point(|m| m.unit < cut.old.start);
        let end = old.partition_point(|m| m.unit < cut.old.end);
        all.extend(old[kept..start].iter().map(|m| moved(m, by)));
        let into = cut.old.start.wrapping_add(by).wrapping_sub(units);
        units += cut.new;
        let last = found.partition_point(|m| m.unit < units);
        all.extend(found[taken..last].iter().map(|m| moved(m, into)));
        *replaced = Cut {
            old: start as u32..end as u32,
            new: (last - taken) as u32,
        };
        (kept, taken, by) = (end, last, by.wrapping_add(cut.by()));
    }
    all.extend(old[kept..].iter().map(|m| moved(m, by)));
    (all.len() < MAX_MATCHES).then_some((all, cuts))
}

/// Whether `pattern`'s matches are surely within a line, and the same whatever the lines around
/// it hold, so a unit can be matched alone: nothing in it may match a `\n` or looks for the
/// text's ends. Told from what it's written with, so some that would do are turned down: flags,
/// `^` (also a class of all but some), `$`, and every escape but words', digits' and punctuation.
pub(super) fn stays_in_line(pattern: &str) -> bool {
    let mut chars = pattern.chars().peekable();
    while let Some(c) = chars.next() {
        let ok = match c {
            '\\' => (chars.next())
                .is_some_and(|c| matches!(c, 'b' | 'B' | 'w' | 'd') || c.is_ascii_punctuation()),
            // `(?s)`, and the classes by name, `[[:space:]]`
            '(' => chars.peek() != Some(&'?'),
            '[' => chars.peek() != Some(&':'),
            '^' | '$' => false,
            c => !c.is_control(),
        };
        if !ok {
            return false;
        }
    }
    true
}

impl Projection {
    /// This projection, of the matches before a [`rematch`] made them `matches` by `cuts`, onto a
    /// layout before [`crate::layout::splice`] made it `layout` by `rows`, made theirs:
    /// [`Projection::new`]'s, with only the new matches looked for.
    pub fn splice(
        self,
        map: &SearchMap,
        (matches, cuts): (&[Match], &[Cut; 3]),
        (layout, rows): (&Layout, &Cut),
    ) -> Self {
        // the new matches, and how far the old ones after each cut moved
        let mut by = [0u32; 3];
        let mut on = 0u32;
        let mut k = 0;
        let new = cuts.clone().map(|cut| {
            let start = cut.old.start.wrapping_add(on);
            on = on.wrapping_add(cut.by());
            by[k] = on;
            k += 1;
            start..start + cut.new
        });
        let moved = |at: u32| {
            let past = cuts.iter().rposition(|c| at >= c.old.end);
            at.wrapping_add(past.map_or(0, |k| by[k]))
        };
        let fresh = cells(map, matches, &new, layout);
        let start = self.cells.partition_point(|c| c.row < rows.old.start);
        let end = self.cells.partition_point(|c| c.row < rows.old.end);
        let mut all = Vec::with_capacity(start + fresh.len() + self.cells.len() - end);
        let kept = |c: &Cells, by: u32| Cells {
            row: c.row.wrapping_add(by),
            at: moved(c.at),
            ..c.clone()
        };
        all.extend(self.cells[..start].iter().map(|c| kept(c, 0)));
        all.extend(fresh);
        all.extend(self.cells[end..].iter().map(|c| kept(c, rows.by())));
        Self::of(all, matches.len())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn patterns_that_stay_in_a_line() {
        for p in [
            "the", "a.*b", r"\bfoo\b", r"\w+ \d", "[a-z]+x?", r"a\.b|c", "(ab)+", "é",
        ] {
            assert!(stays_in_line(p), "{p}");
        }
        let across = [
            r"a\sb",
            r"\n",
            r"\W",
            r"\D",
            "[^a]",
            "^a",
            "a$",
            "(?s)a.b",
            r"\x0a",
            "[[:space:]]",
            r"\Aa",
            r"a\z",
            "a\nb",
            "[\t-a]",
            r"(\c?s)a.b",
            r"\",
        ];
        for p in across {
            assert!(!stays_in_line(p), "{p}");
        }
    }
}
