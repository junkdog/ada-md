//! Which matches a search keeps where there are more than [`MAX_MATCHES`] (SRCH-015): those around
//! the screen it starts from, not the text's first. A quarter of them before it at least, where it
//! has as many, so `N` and a page up have some too; the rest from it on.
//!
//! The visible units, the TeX behind math and links' hidden text each keep their own around the
//! screen: the last two come after all the visible units in the text, far from what they show on.
//!
//! Only for a pattern that [stays in a line](super::stays_in_line), whose matches in some of the
//! units can be told alone.

use std::ops::Range;

use super::{MAX_MATCHES, Match, Regex, SearchMap, Unit, UnitKind};
use crate::doc::{LinkId, UnitId};
use crate::layout::Layout;

/// The bytes searched at a time going back from the screen: the matches nearest it are the last of
/// a piece, so each is searched to its end, and has fewer than are kept.
const PIECE: usize = MAX_MATCHES / 2;

/// The units that have all of their matches among those kept, of each kind: visible, TeX, hidden.
pub type Kept = [Range<UnitId>; 3];

/// The matches of a pattern around a row, as far as they are found.
#[derive(Debug)]
pub struct Around {
    parts: [Part; 3],
    /// The part searched now.
    at: usize,
}

impl Around {
    /// None found yet, of those around row `row` of `layout`.
    pub fn new(map: &SearchMap, layout: &Layout, row: u32) -> Self {
        let segs = layout.row_segs(row..layout.row_count());
        let near = (!segs.is_empty()).then(|| layout.seg(segs.start).unit);
        let link = layout.hits.partition_point(|h| h.row < row);
        let link = layout.hits.get(link).map(|h| h.link);
        Self::at(map, near, link)
    }

    /// None found yet, of those around visible unit `near` and link `link`; past them all for `None`.
    fn at(map: &SearchMap, near: Option<UnitId>, link: Option<LinkId>) -> Self {
        let (tex, hidden) = match &map.file {
            Some(lines) => (lines.len(), lines.len()),
            None => map.sections(),
        };
        let [text, math, links] = [
            0..tex as UnitId,
            tex as UnitId..hidden as UnitId,
            hidden as UnitId..map.unit_count(),
        ];
        // the first of `part`, all of which show on something, that shows on `on` or past it
        let first = |part: &Range<UnitId>, on: Option<u32>| {
            let shows_on = |u: &Unit| match u.kind {
                UnitKind::Visible => 0,
                UnitKind::Behind { unit, .. } => unit,
                UnitKind::Hidden { owner } => owner,
            };
            let units = map.units.get(part.start as usize..part.end as usize);
            on.zip(units).map_or(part.end, |(on, units)| {
                part.start + units.partition_point(|u| shows_on(u) < on) as UnitId
            })
        };
        let near_math = first(&math, near);
        let near_link = first(&links, link);
        let near = near.unwrap_or(text.end);
        Self {
            parts: [
                Part::new(text, near, MAX_MATCHES),
                Part::new(math, near_math, MAX_MATCHES),
                Part::new(links, near_link, MAX_MATCHES),
            ],
            at: 0,
        }
    }

    /// Search more units, `bytes` of them or all those after the screen at once; true once every
    /// match that is kept is found.
    pub fn step(&mut self, map: &SearchMap, re: &Regex, bytes: Option<usize>) -> bool {
        if let Some(part) = self.parts.get_mut(self.at) {
            part.step(map, re, bytes);
        }
        while let Some(part) = self.parts.get(self.at) {
            if !part.is_done() {
                return false;
            }
            self.at += 1;
            // what the parts before leave, or a quarter of them all
            let found: usize = self.parts[..self.at].iter().map(Part::kept).sum();
            if let Some(next) = self.parts.get_mut(self.at) {
                next.limit = MAX_MATCHES.saturating_sub(found).max(MAX_MATCHES / 4);
            }
        }
        true
    }

    /// The matches kept, in text order, and where some were left out, the units that have all of
    /// theirs.
    pub fn finish(self) -> (Vec<Match>, Option<Kept>) {
        let all = self.parts.each_ref().map(|p| p.units.clone());
        let mut matches = Vec::new();
        let kept = self.parts.map(|part| part.finish(&mut matches));
        (matches, (kept != all).then_some(kept))
    }
}

/// The matches in units of one kind.
#[derive(Debug)]
struct Part {
    units: Range<UnitId>,
    /// How many are kept.
    limit: usize,
    /// Those from the screen on.
    ahead: Vec<Match>,
    /// Those before it, a piece of the text each, the nearest first.
    behind: Vec<Vec<Match>>,
    /// How many `behind` holds.
    before: usize,
    /// The units searched.
    done: Range<UnitId>,
    /// The first unit from which on every match before the screen was found: a piece of one unit
    /// may have more than are kept.
    whole_from: UnitId,
}

impl Part {
    fn new(units: Range<UnitId>, near: UnitId, limit: usize) -> Self {
        Self {
            units,
            limit,
            ahead: Vec::new(),
            behind: Vec::new(),
            before: 0,
            done: near..near,
            whole_from: near,
        }
    }

    /// How many of the matches before the screen are kept, given those after it.
    fn room(&self) -> usize {
        (self.limit / 4).max(self.limit.saturating_sub(self.ahead.len()))
    }

    /// How many are kept of those found.
    fn kept(&self) -> usize {
        (self.ahead.len() + self.before).min(self.limit)
    }

    fn ahead_done(&self) -> bool {
        self.done.end >= self.units.end || self.ahead.len() >= self.limit
    }

    fn is_done(&self) -> bool {
        self.ahead_done() && (self.done.start <= self.units.start || self.before >= self.room())
    }

    fn step(&mut self, map: &SearchMap, re: &Regex, bytes: Option<usize>) {
        if !self.ahead_done() {
            let end = self.units.end;
            let to = bytes.map_or(end, |b| map.units_past(self.done.end, b).min(end));
            map.find_units(re, self.done.end..to, &mut self.ahead);
            self.done.end = to;
        } else if !self.is_done() {
            let from = map
                .units_before(self.done.start, PIECE)
                .max(self.units.start);
            let mut found = Vec::new();
            map.find_units(re, from..self.done.start, &mut found);
            if found.len() < MAX_MATCHES {
                self.whole_from = from;
            }
            self.done.start = from;
            self.before += found.len();
            self.behind.push(found);
        }
    }

    /// Put the matches kept after `out`'s; the units that have all of theirs.
    fn finish(mut self, out: &mut Vec<Match>) -> Range<UnitId> {
        let mut kept = self.whole_from..self.units.end;
        let mut over = self.before.saturating_sub(self.room());
        let room = self.limit - (self.before - over);
        // at the limit, matches after the last one were left out unseen
        let full = self.ahead.len() >= self.limit;
        if full || self.done.end < self.units.end || self.ahead.len() > room {
            self.ahead.truncate(room);
            // the last one's unit may have more
            kept.end = self.ahead.last().map_or(self.whole_from, |m| m.unit);
        }
        if out.is_empty() && self.behind.is_empty() {
            *out = self.ahead;
            return kept;
        }
        out.reserve(self.before - over + self.ahead.len());
        let cut = over > 0;
        let start = out.len();
        for piece in self.behind.iter().rev() {
            let skipped = over.min(piece.len());
            over -= skipped;
            out.extend_from_slice(&piece[skipped..]);
        }
        if cut && let Some(first) = out.get(start) {
            kept.start = kept.start.max(first.unit + 1);
        }
        out.append(&mut self.ahead);
        kept.end = kept.end.max(kept.start);
        kept
    }
}

/// Put `near`, matches in text order, among `matches`, those that aren't there yet.
pub fn merge(matches: &mut Vec<Match>, near: &[Match]) {
    let key = |m: &Match| (m.unit, m.start);
    let had = matches.len();
    for m in near {
        if matches[..had].binary_search_by_key(&key(m), key).is_err() {
            matches.push(*m);
        }
    }
    if matches.len() > had {
        matches.sort_by_key(key);
    }
}

#[cfg(test)]
mod tests {
    use super::super::compile;
    use super::*;
    use crate::doc::{file, parse};

    /// Those kept are the ones around the unit asked for, one after the other in the text, and
    /// every one there is where they are few enough; the units said to have all of theirs do. In a
    /// note and in a whole file, a slice at a time or at once.
    #[test]
    fn the_matches_around_a_unit_are_kept() {
        let re = compile("x").unwrap();
        for lines in [40, MAX_MATCHES / 5] {
            let text = "x\tx x x x x x x x x\n\n".repeat(lines);
            for doc in [parse(&text), file::code(&text, None)] {
                let map = SearchMap::build(&doc);
                let mut all = Vec::new();
                for unit in 0..map.unit_count() {
                    map.find_units(&re, unit..unit + 1, &mut all);
                    if all.len() >= MAX_MATCHES {
                        // past what one call keeps
                        break;
                    }
                }
                let units = map.unit_count();
                // each unit has the same ten matches, or, a file's blank line, none
                let step = units / lines as UnitId;
                for near in [0, units / 3, units / 2, units - step, units] {
                    let near = near - near % step;
                    for bytes in [None, Some(PIECE / 3)] {
                        let mut around = Around::at(&map, Some(near), None);
                        while !around.step(&map, &re, bytes) {}
                        let (found, kept) = around.finish();
                        let what = format!("{lines} lines, {units} units, near {near}, {bytes:?}");
                        if lines == 40 {
                            assert_eq!((found, kept), (all.clone(), None), "{what}");
                            continue;
                        }
                        let [kept, ..] = kept.expect(&what);
                        assert_eq!(found.len(), MAX_MATCHES, "{what}");
                        let before = found.partition_point(|m| m.unit < near);
                        let ahead = (units - near) / step * 10;
                        let want = ((MAX_MATCHES / 4)
                            .max(MAX_MATCHES.saturating_sub(ahead as usize)))
                        .min((near / step * 10) as usize);
                        assert_eq!(before, want, "{what}");
                        // one after the other: ten a line, but where the first and last are cut
                        let first = found[0].unit;
                        for unit in
                            (first + step..found[found.len() - 1].unit).step_by(step as usize)
                        {
                            let n = found.partition_point(|m| m.unit <= unit)
                                - found.partition_point(|m| m.unit < unit);
                            assert_eq!(n, 10, "{what}: unit {unit}");
                        }
                        assert!(kept.start <= near && near <= kept.end, "{what}: {kept:?}");
                        assert!(
                            kept.start <= first + 1 && kept.start + step >= first,
                            "{what}"
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn matches_are_merged_in_text_order() {
        let at = |unit, start| Match {
            unit,
            start,
            end: start + 1,
        };
        let mut matches = vec![at(3, 0), at(3, 5), at(4, 1)];
        merge(&mut matches, &[at(1, 2), at(3, 5), at(9, 0)]);
        assert_eq!(matches, [at(1, 2), at(3, 0), at(3, 5), at(4, 1), at(9, 0)]);
    }
}
