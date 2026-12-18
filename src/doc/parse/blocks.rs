//! Stage 2: the note's lines into flat block records, with a stack of open containers. Link
//! definitions and footnote labels are collected on the way.

use std::collections::{HashMap, HashSet};

use foldhash::fast::FixedState;

use super::index::Index;
use super::scan;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum K {
    /// Lines `line..=end`; `a` its first [`Seg`], or [`PLAIN`].
    Para,
    /// `x` its level, its text `a..b`.
    Atx,
    /// `x` its level, its text as a paragraph's, the underline on line `end`.
    Setext,
    /// Indented code: `a` its first segment.
    Code,
    /// Fenced code: `a` as a paragraph's, of the lines inside; `b` its info in [`Blocks::infos`];
    /// `x` 1 when it has a closing fence, on line `end`.
    Fence,
    /// `a` as a paragraph's.
    Html,
    Rule,
    /// Its header on `line`, the delimiter row after it; `a` as a paragraph's.
    Table,
    /// `x` GitHub's alert kind, from 1; 0 for none; `b` how many blocks it holds, about. The containers'
    /// `end` is written as they close.
    Quote,
    QuoteEnd,
    /// `a` its first number, `b` odd when ordered, and twice its items; `x` 1 when loose.
    List,
    ListEnd,
    /// `x` its task's character, 0 for none; `b` how many blocks it holds, about.
    Item,
    ItemEnd,
    /// Its label `a..b`.
    Foot,
    FootEnd,
}

/// [`Rec::a`] of a block whose lines are the source's, whole.
pub const PLAIN: u32 = u32::MAX;

/// What [`Pass::paragraph`] may make of a task's text: its records' `a` is a [`Seg`].
const TEXT: [K; 3] = [K::Para, K::Setext, K::Table];

/// A block, or the end of a container. Lines are from 0.
#[derive(Clone, Copy, Debug)]
pub struct Rec {
    pub kind: K,
    pub x: u8,
    pub line: u32,
    pub end: u32,
    pub a: u32,
    pub b: u32,
}

/// A line's text inside a container: its start, and its end with the spaces a split tab leaves
/// before it in the top two bits. A paragraph's, a heading's and a table's have none, and start past
/// their blanks: stage 3 reads both numbers as they are.
#[derive(Clone, Copy, Debug)]
pub struct Seg(pub u32, pub u32);

impl Seg {
    fn new(start: usize, end: usize, pad: usize) -> Self {
        Seg(start as u32, end as u32 | (pad as u32) << 30)
    }
    pub fn end(self) -> u32 {
        self.1 & ((1 << 30) - 1)
    }
    pub fn pad(self) -> usize {
        (self.1 >> 30) as usize
    }
}

#[derive(Clone, Debug)]
pub struct Def {
    pub dest: Box<str>,
    pub title: Box<str>,
}

/// What stage 2 makes of a note.
pub struct Blocks {
    pub recs: Vec<Rec>,
    pub segs: Vec<Seg>,
    /// Each fence's info string, its start and end.
    pub infos: Vec<(u32, u32)>,
    pub defs: HashMap<Box<str>, Def, FixedState>,
    /// The footnotes' labels, as [`scan::label_key`] has them.
    pub notes: HashSet<Box<str>, FixedState>,
    /// How many top-level blocks there are, about: a record may make none, or several.
    pub top: usize,
}

/// The most quotes and lists open in each other; a marker past them is text. Layout, search and
/// selection walk the blocks recursively, and 10,000 `>` (10 KB) overflowed the main thread's
/// stack (F-012); and each line is matched against every container open. 100 levels take 200
/// columns of bars before any text; markdown-it stops at 100 too (`maxNesting`).
pub const MAX_NESTING: u32 = 100;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Kind {
    Quote,
    List,
    Item,
    Foot,
}

#[derive(Clone, Copy)]
struct Cont {
    kind: Kind,
    ch: u8,
    indent: u32,
    rec: u32,
}

/// A place on a line, with what a tab partly consumed still owes. Its methods are inlined and keep it in
/// registers; what is too long for that works on a copy. Put in memory by its fields and read back
/// by twos, as a copy is, each line waited for it several times.
#[derive(Clone, Copy)]
struct Cur {
    p: usize,
    end: usize,
    /// Where tab stops count from: the line's start, then past its last tab.
    tab: usize,
    owed: usize,
}

struct Pass<'a> {
    text: &'a str,
    b: &'a [u8],
    starts: &'a [u32],
    n: usize,
    stack: Vec<Cont>,
    /// How many quotes are open, and the columns the items and notes open ask for together.
    quotes: u32,
    deep: u32,
    /// How many quotes and lists are open, up to [`MAX_NESTING`].
    nesting: u32,
    /// The line that ended the last block, its containers matched: the next [`Pass::line`]'s.
    ahead: (usize, Cur, usize),
    blank: bool,
    begun: Option<usize>,
    out: Blocks,
    joined: String,
    /// The task items whose line's text after the status was link definitions, all of it.
    defined: Vec<u32>,
}

/// What a line's first byte may start besides a paragraph: 0 nothing, so a paragraph goes on.
static STARTS: [bool; 256] = {
    let mut t = [false; 256];
    let set = b" \t\n\r\x0b\x0c*-_+#`~>=<[|:0123456789";
    let mut i = 0;
    while i < set.len() {
        t[set[i] as usize] = true;
        i += 1;
    }
    t
};

/// The records of `text`, whose index is `ix`, from byte `front` on, where a line starts.
pub fn blocks(text: &str, ix: &Index, front: usize) -> Blocks {
    let len = text.len() - front;
    let mut p = Pass {
        text,
        b: text.as_bytes(),
        starts: &ix.starts,
        n: if text.is_empty() { 0 } else { ix.lines() },
        stack: Vec::with_capacity(16),
        quotes: 0,
        deep: 0,
        nesting: 0,
        ahead: (
            usize::MAX,
            Cur {
                p: 0,
                end: 0,
                tab: 0,
                owed: 0,
            },
            0,
        ),
        blank: false,
        begun: None,
        out: Blocks {
            recs: Vec::with_capacity(len / 128 + 16),
            segs: Vec::with_capacity(len / 256 + 16),
            infos: Vec::new(),
            defs: HashMap::default(),
            notes: HashSet::default(),
            top: 0,
        },
        joined: String::new(),
        defined: Vec::new(),
    };
    let mut i = ix.starts.partition_point(|&s| (s as usize) < front);
    while i < p.n {
        i = p.line(i);
    }
    while !p.stack.is_empty() {
        p.pop(p.n);
    }
    if !p.out.defs.is_empty() {
        p.labels_before_statuses();
    }
    p.out
}

impl Cur {
    #[inline(always)]
    fn byte(&self, b: &[u8]) -> u8 {
        if self.p < self.end { b[self.p] } else { b'\n' }
    }

    /// Up to `n` columns of blanks taken; how many.
    #[inline(always)]
    fn upto(&mut self, b: &[u8], n: usize) -> usize {
        if self.owed == 0 && (self.p >= self.end || !matches!(b[self.p], b' ' | b'\t')) {
            return 0;
        }
        let mut c = *self;
        let n = c.taken(b, n);
        *self = c;
        n
    }

    #[inline(never)]
    fn taken(&mut self, b: &[u8], n: usize) -> usize {
        let take = self.owed.min(n);
        self.owed -= take;
        let mut left = n - take;
        while left > 0 && self.p < self.end {
            match b[self.p] {
                b' ' => {
                    self.p += 1;
                    left -= 1;
                }
                b'\t' => {
                    let wide = 4 - (self.p - self.tab) % 4;
                    self.p += 1;
                    self.tab = self.p;
                    let take = wide.min(left);
                    left -= take;
                    self.owed = wide - take;
                }
                _ => break,
            }
        }
        n - left
    }

    #[inline(always)]
    fn all(&mut self, b: &[u8]) {
        self.owed = 0;
        while self.p < self.end && matches!(b[self.p], b' ' | b'\t') {
            self.p += 1;
        }
    }

    #[inline(always)]
    fn at_end(&self) -> bool {
        self.p >= self.end
    }

    #[inline(always)]
    fn blank(&self, b: &[u8]) -> bool {
        b[self.p..self.end].iter().all(|&c| scan::ws(c))
    }
}

/// How many spaces lead from `p`; none where a tab follows them, or sixteen or the text's last
/// bytes are too few to tell.
#[inline(always)]
fn leading(b: &[u8], p: usize) -> Option<usize> {
    let bytes = b.get(p..)?.first_chunk::<16>()?;
    // the bytes that aren't spaces are the ones this leaves set: the first tells how many are
    let other = u128::from_le_bytes(*bytes) ^ u128::from_le_bytes([b' '; 16]);
    let n = (other.trailing_zeros() / 8) as usize;
    (n < 16 && bytes[n] != b'\t').then_some(n)
}

/// A list marker: its character, number, and the indent its item's lines need.
struct Marker {
    ch: u8,
    number: u32,
    indent: usize,
}

impl Pass<'_> {
    /// A task's status that is a link's label too, `- [/] so` where a `[/]: …` is, is the link: known only
    /// once every definition is. The text after it starts at its `[` again. Not where that text was
    /// link definitions (`- [/] [/]: u`): read as text after a link, it would define none, so the
    /// status stays.
    fn labels_before_statuses(&mut self) {
        for i in 1..self.out.recs.len() {
            let [item, text] = [i - 1, i].map(|i| self.out.recs[i]);
            let status = item.kind == K::Item && !matches!(item.x, 0 | b' ' | b'x');
            if !status
                || self.defined.contains(&(i as u32 - 1))
                || !self.out.defs.contains_key(&*char::from(item.x).to_string())
            {
                continue;
            }
            self.out.recs[i - 1].x = 0;
            // the record after the item is its text's only where that starts on its line
            if text.line == item.line && TEXT.contains(&text.kind) && text.a != PLAIN {
                let start = &mut self.out.segs[text.a as usize].0;
                while self.b[*start as usize] != b']' {
                    *start -= 1;
                }
                *start -= 2;
            }
        }
    }

    /// A line's end, before its newline.
    #[inline(always)]
    fn end(&self, i: usize) -> usize {
        let s = self.starts[i] as usize;
        let mut e = self.starts[i + 1] as usize;
        if e > s && self.b[e - 1] == b'\n' {
            e -= 1;
        }
        if e > s && self.b[e - 1] == b'\r' {
            e -= 1;
        }
        e
    }

    #[inline(always)]
    fn cur(&self, i: usize) -> Cur {
        let p = self.starts[i] as usize;
        Cur {
            p,
            end: self.end(i),
            tab: p,
            owed: 0,
        }
    }

    fn rec(&mut self, kind: K, x: u8, line: usize, end: usize, a: u32, b: u32) {
        if !matches!(kind, K::QuoteEnd | K::ListEnd | K::ItemEnd | K::FootEnd) {
            match self.stack.last() {
                Some(c) if c.kind != Kind::Foot => {
                    // a list's count stands above its bit for being ordered
                    let step = 1 + u32::from(c.kind == Kind::List);
                    self.out.recs[c.rec as usize].b += step;
                }
                Some(_) => {}
                None => self.out.top += 1,
            }
        }
        let recs = &mut self.out.recs;
        recs.reserve(1);
        // SAFETY: there is room for one more, and every field of it is written
        unsafe {
            let at = recs.as_mut_ptr().add(recs.len());
            (&raw mut (*at).kind).write(kind);
            (&raw mut (*at).x).write(x);
            (&raw mut (*at).line).write(line as u32);
            (&raw mut (*at).end).write(end as u32);
            (&raw mut (*at).a).write(a);
            (&raw mut (*at).b).write(b);
            recs.set_len(recs.len() + 1);
        }
    }

    fn push(&mut self, kind: Kind, ch: u8, indent: usize) {
        self.quotes += u32::from(kind == Kind::Quote);
        self.nesting += u32::from(matches!(kind, Kind::Quote | Kind::List));
        self.deep += indent as u32;
        self.stack.push(Cont {
            kind,
            ch,
            indent: indent as u32,
            rec: self.out.recs.len() as u32 - 1,
        });
    }

    /// Close the innermost container, its last line the one before `line`.
    fn pop(&mut self, line: usize) {
        let c = self.stack.pop().expect("a container is open");
        if c.kind == Kind::Item {
            // an item still empty is the innermost, so it is this one
            self.begun = None;
        }
        self.quotes -= u32::from(c.kind == Kind::Quote);
        self.nesting -= u32::from(matches!(c.kind, Kind::Quote | Kind::List));
        self.deep -= c.indent;
        let rec = &mut self.out.recs[c.rec as usize];
        rec.end = rec.line.max((line as u32).saturating_sub(1));
        let (from, end) = (rec.line as usize, rec.end as usize);
        let kind = match c.kind {
            Kind::Quote => K::QuoteEnd,
            Kind::List => K::ListEnd,
            Kind::Item => K::ItemEnd,
            Kind::Foot => K::FootEnd,
        };
        self.rec(kind, 0, from, end, c.rec, 0);
    }

    fn last(&self) -> Option<Kind> {
        self.stack.last().map(|c| c.kind)
    }

    fn loosen(&mut self, depth: usize) {
        let list = self.stack.len().checked_sub(depth).map(|i| &self.stack[i]);
        if let Some(c) = list
            && c.kind == Kind::List
        {
            self.out.recs[c.rec as usize].x = 1;
        }
    }

    /// How many of the open containers the line goes on in, `c` moved past their markers. Where none
    /// is a quote and no tab leads the line, its spaces are counted once and set against the
    /// columns the containers ask for.
    #[inline(always)]
    fn containers(&self, c: &mut Cur) -> usize {
        if self.quotes == 0
            && let Some(spaces) = leading(self.b, c.p)
        {
            let (deep, left) = (self.deep as usize, c.end - c.p);
            if spaces >= deep || spaces >= left {
                c.p += deep.min(left);
                return self.stack.len();
            }
            let mut had = spaces;
            for (i, cont) in self.stack.iter().enumerate() {
                let want = cont.indent as usize;
                if had < want {
                    return i;
                }
                had -= want;
                c.p += want;
            }
            return self.stack.len();
        }
        let mut copy = *c;
        let on = self.walked(&mut copy);
        *c = copy;
        on
    }

    #[inline(never)]
    fn walked(&self, c: &mut Cur) -> usize {
        for (i, cont) in self.stack.iter().enumerate() {
            let save = *c;
            let ok = match cont.kind {
                Kind::List => true,
                Kind::Quote => {
                    c.upto(self.b, 3);
                    self.quote_marker(c)
                }
                Kind::Item => {
                    let want = cont.indent as usize;
                    c.upto(self.b, want) == want || c.at_end()
                }
                Kind::Foot => c.upto(self.b, 4) == 4 || c.at_end(),
            };
            if !ok {
                *c = save;
                return i;
            }
        }
        self.stack.len()
    }

    #[inline(always)]
    fn quote_marker(&self, c: &mut Cur) -> bool {
        let ok = c.byte(self.b) == b'>';
        if ok {
            c.p += 1;
            c.upto(self.b, 1);
        }
        ok
    }

    fn finish_begun(&mut self) {
        if let Some(line) = self.begun.take()
            && self.blank
            && self.last() == Some(Kind::Item)
        {
            self.pop(line + 1);
        }
    }

    fn finish_list(&mut self, line: usize) {
        self.finish_begun();
        if self.last() == Some(Kind::List) {
            self.pop(line);
        }
        if self.blank {
            self.loosen(2);
            self.blank = false;
        }
    }

    fn list(&mut self, m: &Marker, line: usize) {
        self.finish_begun();
        if let Some(c) = self.stack.last()
            && c.kind == Kind::List
            && c.ch == m.ch
        {
            if self.blank {
                self.loosen(1);
                self.blank = false;
            }
            return;
        }
        // also where it nests: a blank line before it loosens the list its item is in
        self.finish_list(line);
        let ordered = u32::from(matches!(m.ch, b'.' | b')'));
        self.rec(K::List, 0, line, line, m.number, ordered);
        self.push(Kind::List, m.ch, 0);
        self.blank = false;
    }

    /// A list marker at `c`, after `indent` columns, `c` moved past it and its blanks.
    #[inline(always)]
    fn marker(&self, c: &mut Cur, indent: usize) -> Option<Marker> {
        let b = self.b;
        let ch = c.byte(b);
        let save = *c;
        let (mut m, width) = match ch {
            b'-' | b'+' | b'*' => {
                if scan::rule(&b[c.p..c.end]) {
                    return None;
                }
                c.p += 1;
                (
                    Marker {
                        ch,
                        number: 0,
                        indent: 0,
                    },
                    2,
                )
            }
            b'0'..=b'9' => {
                let digits = b[c.p..c.end]
                    .iter()
                    .take(10)
                    .take_while(|d| d.is_ascii_digit());
                let digits = digits.count();
                let ch = *b[c.p..c.end].get(digits)?;
                if digits > 9 || !matches!(ch, b'.' | b')') {
                    return None;
                }
                let number = b[c.p..c.p + digits]
                    .iter()
                    .fold(0, |n, d| n * 10 + u32::from(d - b'0'));
                c.p += digits + 1;
                (
                    Marker {
                        ch,
                        number,
                        indent: 0,
                    },
                    digits + 2,
                )
            }
            _ => return None,
        };
        if c.upto(b, 1) == 0 && !c.at_end() {
            *c = save;
            return None;
        }
        m.indent = indent + width;
        if !c.blank(b) {
            let save = *c;
            match c.upto(b, 4) {
                4 => *c = save,
                more => m.indent += more,
            }
        }
        Some(m)
    }

    /// The line `i`, and those its block takes: the next line to read.
    fn line(&mut self, mut i: usize) -> usize {
        let b = self.b;
        let mut c;
        if self.ahead.0 == i {
            c = self.ahead.1;
            while self.stack.len() > self.ahead.2 {
                self.pop(i);
            }
        } else {
            c = self.cur(i);
            if !self.stack.is_empty() {
                let on = self.containers(&mut c);
                while self.stack.len() > on {
                    self.pop(i);
                }
            }
        }
        loop {
            let save = c;
            let indent = c.upto(b, 4);
            if indent >= 4 {
                c = save;
                break;
            }
            match c.byte(b) {
                b'[' if b.get(c.p + 1) == Some(&b'^') => {
                    let Some((label, after)) = scan::footnote(b, c.p, c.end) else {
                        c = save;
                        break;
                    };
                    self.finish_list(i);
                    if self.last() == Some(Kind::Foot) {
                        self.pop(i);
                    }
                    let text = &self.text[label.0..label.1];
                    self.out.notes.insert(scan::label_key(text).into());
                    self.rec(K::Foot, 0, i, i, label.0 as u32, label.1 as u32);
                    self.push(Kind::Foot, 0, 4);
                    c.p = after;
                    c.tab = after;
                    c.owed = 0;
                }
                b'-' | b'+' | b'*' | b'0'..=b'9' => {
                    // a list past the limit isn't opened: its markers are text
                    let full = self.nesting == MAX_NESTING && self.last() != Some(Kind::List);
                    let marker = if full {
                        None
                    } else {
                        self.marker(&mut c, indent)
                    };
                    let Some(m) = marker else {
                        c = save;
                        break;
                    };
                    self.list(&m, i);
                    self.rec(K::Item, 0, i, i, 0, 0);
                    self.push(Kind::Item, 0, m.indent);
                    if c.blank(b) {
                        self.begun = Some(i);
                        return i + 1;
                    }
                    if let Some((task, after)) = scan::task(b, c_at(&c, b), c.end) {
                        let item = self.out.recs.len() - 1;
                        self.out.recs[item].x = task;
                        c.p = after;
                        c.all(b);
                        if c.at_end() {
                            self.begun = Some(i);
                            return i + 1;
                        }
                        let first = self.out.recs.len();
                        let next = self.paragraph(i, c.p);
                        let text = self.out.recs[first..]
                            .iter()
                            .any(|r| r.line as usize == i && TEXT.contains(&r.kind));
                        if !text {
                            self.defined.push(item as u32);
                        }
                        return next;
                    }
                }
                b'>' if self.nesting < MAX_NESTING => {
                    self.quote_marker(&mut c);
                    let kind = scan::alert(&b[c.p..c.end]);
                    self.finish_list(i);
                    self.rec(K::Quote, kind, i, i, 0, 0);
                    self.push(Kind::Quote, 0, 0);
                    if kind != 0 {
                        if i + 1 == self.n {
                            return i + 1;
                        }
                        let mut next = self.cur(i + 1);
                        let on = self.containers(&mut next);
                        let within = on == self.stack.len();
                        if next.upto(b, 4) < 4 && self.interrupts(i + 1, &next, within) {
                            return i + 1;
                        }
                        next.all(b);
                        (c, i) = (next, i + 1);
                        break;
                    }
                }
                _ => {
                    c = save;
                    break;
                }
            }
        }

        if c.blank(b) {
            match self.last() {
                Some(Kind::Quote) => {}
                Some(Kind::Item) if self.begun.is_some() => {
                    self.blank = true;
                    if let Some(item) = self.stack.last_mut() {
                        self.deep -= std::mem::take(&mut item.indent);
                    }
                }
                _ => self.blank = true,
            }
            return i + 1;
        }
        let whole = c;
        if c.upto(b, 4) == 4 {
            self.finish_list(i);
            return self.indented(i, c);
        }
        let s = &b[c.p..c.end];
        match s[0] {
            b'<' => {
                if let Some(end) = scan::html_block(s, true) {
                    self.finish_list(i);
                    return self.html(i, whole, end);
                }
            }
            b'*' | b'-' | b'_' if scan::rule(s) => {
                self.finish_list(i);
                self.rec(K::Rule, 0, i, i, 0, 0);
                return i + 1;
            }
            b'#' => {
                if let Some(level) = scan::atx(s) {
                    self.finish_list(i);
                    let (from, to) = scan::atx_text(b, c.p + level, c.end);
                    self.rec(K::Atx, level as u8, i, i, from as u32, to as u32);
                    return i + 1;
                }
            }
            b'`' | b'~' => {
                if let Some(n) = scan::fence(s) {
                    self.finish_list(i);
                    return self.fenced(i, c, n);
                }
            }
            _ => {}
        }
        self.paragraph(i, c.p)
    }

    /// Whether the line at `c` (line `i`, its containers and up to three blanks taken) ends a
    /// paragraph; `within` when every open container goes on.
    fn interrupts(&self, i: usize, c: &Cur, within: bool) -> bool {
        self.breaks(c, within, false) || c.byte(self.b) == b'|' && self.table(i, c.p).is_some()
    }

    fn breaks(&self, c: &Cur, within: bool, table: bool) -> bool {
        let b = self.b;
        let s = &b[c.p..c.end];
        let Some(&first) = s.first() else {
            return true;
        };
        match first {
            b'*' | b'-' | b'_' if scan::rule(s) => true,
            b'*' | b'-' | b'+' => {
                s.get(1).is_none_or(|&c| matches!(c, b' ' | b'\t'))
                    && (!within || table || !scan::blank(&s[1..]))
            }
            b'0'..=b'9' => {
                let digits = s.iter().take(10).take_while(|d| d.is_ascii_digit()).count();
                digits < 10
                    && matches!(s.get(digits), Some(b'.' | b')'))
                    && s.get(digits + 1).is_none_or(|&c| matches!(c, b' ' | b'\t'))
                    && (!within
                        || table
                        || s[..digits]
                            .iter()
                            .fold(0u64, |n, d| n * 10 + u64::from(d - b'0'))
                            == 1
                            && !scan::blank(&s[digits + 1..]))
            }
            b'#' => scan::atx(s).is_some(),
            b'`' | b'~' => scan::fence(s).is_some(),
            b'>' => true,
            b'<' => scan::html_block(s, false).is_some(),
            b'[' => scan::footnote(b, c.p, c.end).is_some(),
            _ => false,
        }
    }

    /// The delimiter row under a table's header at `p` on line `i`.
    fn table(&self, i: usize, p: usize) -> Option<()> {
        if i + 1 >= self.n {
            return None;
        }
        let mut c = self.cur(i + 1);
        if self.containers(&mut c) != self.stack.len() {
            return None;
        }
        let cols = scan::delimiters(&self.b[c.p..c.end])?;
        (scan::header_cols(&self.b[p..self.end(i)])? == cols).then_some(())
    }

    /// The paragraph from `p` on line `i`, or the table or heading it turns out to be.
    fn paragraph(&mut self, i: usize, p: usize) -> usize {
        self.finish_list(i);
        let b = self.b;
        let nested = !self.stack.is_empty();
        let first = self.out.segs.len();
        if nested {
            self.out.segs.push(Seg::new(p, self.end(i), 0));
        }
        let at = |nested: bool| if nested { first as u32 } else { PLAIN };
        let mut j = i + 1;
        while j < self.n {
            let s = self.starts[j] as usize;
            if !nested && !STARTS[b[s] as usize] {
                j += 1;
                continue;
            }
            // so it does inside containers, and whether the line is in them or not: one that isn't
            // goes on as a lazy line, so there is nothing to match
            if nested
                && let Some(spaces) = leading(b, s)
                && !STARTS[b[s + spaces] as usize]
            {
                self.out.segs.push(Seg::new(s + spaces, self.end(j), 0));
                j += 1;
                continue;
            }
            let mut c = self.cur(j);
            let on = self.containers(&mut c);
            let within = on == self.stack.len();
            let begins = c;
            let mut probe = c;
            if probe.upto(b, 4) < 4 {
                let byte = probe.byte(b);
                if within {
                    if j == i + 1
                        && matches!(byte, b'|' | b'-' | b':')
                        && self.table(i, p).is_some()
                    {
                        return self.rows(i, at(nested), nested);
                    }
                    if let Some(level) = scan::setext(&b[probe.p..probe.end]) {
                        let (line, seg) = self.strip(i, j, at(nested), p);
                        if line < j {
                            self.rec(K::Setext, level, line, j, seg, 0);
                            return j + 1;
                        }
                        // nothing but definitions above it: a paragraph of its own
                        return self.paragraph(j, probe.p);
                    }
                }
                if self.interrupts(j, &probe, within) {
                    self.ahead = (j, begins, on);
                    break;
                }
            }
            c.all(b);
            if c.at_end() {
                self.ahead = (j, begins, on);
                break;
            }
            if nested {
                self.out.segs.push(Seg::new(c.p, c.end, 0));
            }
            j += 1;
        }
        let (line, seg) = self.strip(i, j, at(nested), p);
        if line < j {
            self.rec(K::Para, 0, line, j - 1, seg, 0);
        }
        j
    }

    /// The paragraph of lines `i..j`, its link definitions taken off its front: the first line
    /// left (`j` for none) and its segment.
    fn strip(&mut self, i: usize, j: usize, seg: u32, p: usize) -> (usize, u32) {
        if self.b[p] != b'[' {
            return (i, seg);
        }
        self.joined.clear();
        for k in i..j {
            let (s, e) = match seg {
                PLAIN => (self.starts[k] as usize, self.end(k)),
                _ => {
                    let s = self.out.segs[seg as usize + k - i];
                    (s.0 as usize, s.end() as usize)
                }
            };
            let line = &self.text[s..e];
            self.joined.push_str(line.trim_start_matches([' ', '\t']));
            self.joined.push('\n');
        }
        let mut at = 0;
        while let Some((key, def, after)) = scan::definition(&self.joined, at) {
            self.out.defs.entry(key.into()).or_insert(def);
            at = after;
        }
        let taken = memchr::memchr_iter(b'\n', &self.joined.as_bytes()[..at]).count();
        let seg = match seg {
            PLAIN => PLAIN,
            s => s + taken as u32,
        };
        (i + taken, seg)
    }

    /// A table whose header is line `i`: its rows up to a line that isn't one.
    fn rows(&mut self, i: usize, seg: u32, nested: bool) -> usize {
        let b = self.b;
        let mut j = i + 1;
        while j < self.n {
            let mut c = self.cur(j);
            let on = self.containers(&mut c);
            let begins = c;
            if on != self.stack.len() {
                self.ahead = (j, begins, on);
                break;
            }
            c.all(b);
            // a pipe alone is no row, as GitHub has it
            let alone = b[c.p..c.end].trim_ascii() == b"|";
            if j > i + 1 && (alone || self.breaks(&c, true, true)) {
                self.ahead = (j, begins, on);
                break;
            }
            if nested {
                self.out.segs.push(Seg::new(c.p, c.end, 0));
            }
            j += 1;
        }
        self.rec(K::Table, 0, i, j - 1, seg, 0);
        j
    }

    fn fenced(&mut self, i: usize, c: Cur, n: usize) -> usize {
        let b = self.b;
        let ch = b[c.p];
        let indent = c.p - self.starts[i] as usize;
        let (mut s, mut e) = (c.p + n, c.end);
        while s < e && scan::ws(b[s]) {
            s += 1;
        }
        while e > s && scan::ws(b[e - 1]) {
            e -= 1;
        }
        let info = self.out.infos.len() as u32;
        self.out.infos.push((s as u32, e as u32));
        let mut j = i + 1;
        if self.stack.is_empty() && indent == 0 {
            while j < self.n {
                let s = self.starts[j] as usize;
                if (b[s] == ch || b[s] == b' ') && scan::closes_fence(&b[s..self.end(j)], ch, n) {
                    self.rec(K::Fence, 1, i, j, PLAIN, info);
                    return j + 1;
                }
                j += 1;
            }
            self.rec(K::Fence, 0, i, self.n - 1, PLAIN, info);
            return self.n;
        }
        // the fence's own indent, past its containers'
        let indent = {
            let mut p = c.p;
            while p > 0 && b[p - 1] == b' ' && c.p - p < 3 {
                p -= 1;
            }
            let mut own = self.cur(i);
            self.containers(&mut own);
            if own.p <= c.p && own.p >= p {
                c.p - own.p
            } else {
                0
            }
        };
        let seg = self.out.segs.len() as u32;
        while j < self.n {
            let mut c = self.cur(j);
            if self.containers(&mut c) != self.stack.len() {
                break;
            }
            // closed by a fence up to three columns in, whatever the first was indented by
            let mut at = c;
            if at.upto(b, 4) < 4 && scan::closes_fence(&b[at.p..at.end], ch, n) {
                self.rec(K::Fence, 1, i, j, seg, info);
                return j + 1;
            }
            c.upto(b, indent);
            self.out.segs.push(Seg::new(c.p, c.end, c.owed));
            j += 1;
        }
        self.rec(K::Fence, 0, i, j - 1, seg, info);
        j
    }

    fn indented(&mut self, i: usize, c: Cur) -> usize {
        let seg = self.out.segs.len();
        self.out.segs.push(Seg::new(c.p, c.end, c.owed));
        self.blank = false;
        let (mut j, mut last) = (i + 1, i);
        while j < self.n {
            let mut c = self.cur(j);
            if self.containers(&mut c) != self.stack.len() || c.upto(self.b, 4) < 4 && !c.at_end() {
                break;
            }
            self.out.segs.push(Seg::new(c.p, c.end, c.owed));
            if !c.blank(self.b) {
                last = j;
            }
            j += 1;
        }
        self.blank = last + 1 < j;
        self.out.segs.truncate(seg + last + 1 - i);
        self.rec(K::Code, 0, i, last, seg as u32, 0);
        j
    }

    fn html(&mut self, i: usize, c: Cur, until: scan::Until) -> usize {
        let b = self.b;
        let nested = !self.stack.is_empty();
        let seg = self.out.segs.len() as u32;
        let mut c = c;
        let mut j = i;
        loop {
            if nested {
                self.out.segs.push(Seg::new(c.p, c.end, c.owed));
            }
            j += 1;
            if until.in_line(&b[c.p..c.end]) || j == self.n {
                break;
            }
            c = self.cur(j);
            if self.containers(&mut c) != self.stack.len() || until.blank() && c.blank(b) {
                break;
            }
        }
        self.rec(K::Html, 0, i, j - 1, if nested { seg } else { PLAIN }, 0);
        j
    }
}

/// `c`'s place with the blanks before a task's `[` counted.
fn c_at(c: &Cur, b: &[u8]) -> usize {
    let mut c = *c;
    c.upto(b, 3);
    c.p
}
