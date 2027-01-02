//! Values that are almost JSON, found in text and written out (ACT-036): what Rust's `{:?}`, Python's `repr`,
//! JavaScript's console and Java's and Kotlin's `toString` print, and object literals:
//! `Bowl { size: 3, of: "steel" }`, `{'size': 3}`, `Bowl(size=3)`, `Bowl@1b6d3586[size=3]`.
//!
//! No grammar is read, as each language has its own, only brackets that pair up, strings and commas (`read`).
//! What proves a value is what `json` has no need of: that it starts with a key and what follows it, `key: value`
//! or `key=value`, and mostly goes on so. Written out it has line breaks and indents of its own, and every other
//! character as it was: what an unquoted value means is anyone's guess.

use std::borrow::Cow;
use std::ops::Range;

use ada_parse::Lang;

use crate::encoded::is_word;
use crate::json::{self, Error, MAX_PRETTY};

/// Brackets inside one another past this many aren't read, as JSON's.
const MAX_DEPTH: usize = 128;

/// The fewest keys in a value, those of what it holds among them: one alone is read as it is.
const MIN_KEYS: usize = 2;

/// The shortest value, in bytes: a shorter one is read at a glance.
const MIN_LEN: usize = 40;

/// The longest list, call or tuple without a key in it that stays on its line, in bytes that aren't blanks.
const MAX_LINE: usize = 80;

/// The longest name before a bracket, `core::time::Duration`.
const MAX_NAME: usize = 128;

/// What a comma or a bracket is, in the order they are written.
#[derive(Clone, Copy, Debug)]
enum Mark {
    /// Opens the group of this index.
    Open(usize),
    /// Ends an entry; whether the next is one of its own, not the rest of an unquoted value (`Thu, 01 Jan`).
    Comma(bool),
    Close,
}

/// What a pair of brackets holds.
#[derive(Clone, Copy, Debug)]
struct Group {
    open: usize,
    /// How long it is without the blanks between its tokens, which writing it out changes.
    len: usize,
    entries: usize,
    /// Whether its first entry has a key.
    keyed: bool,
    /// Whether that key has a `=` after it.
    has_equals: bool,
    /// How many of its entries have one.
    keys: usize,
    /// How many keys there are in it, at any depth.
    all_keys: usize,
}

/// A value read: its marks, and its groups in the order they open.
struct Tree {
    marks: Vec<(usize, Mark)>,
    groups: Vec<Group>,
    end: usize,
    /// Whether its double quotes are escaped, as it is in a string itself.
    escaped: bool,
}

/// Why no value was read: how far it was looked for.
struct Stopped(usize);

struct Reader<'a> {
    b: &'a [u8],
    /// Whether double quotes are written `\"`, once there was one.
    escaped: Option<bool>,
    /// How many blanks there were so far, but for those in strings.
    blanks: usize,
    /// Where the search for a `'`'s other ended without one, and for a backtick's: any before has none either.
    alone_to: [usize; 2],
}

fn is_blank(c: u8) -> bool {
    matches!(c, b' ' | b'\t' | b'\n' | b'\r')
}

/// Whether `b`, what is after a `;`, goes on as a header's value does: `text/html; charset=utf-8`.
fn is_parameter(b: &[u8]) -> bool {
    let b = b.strip_prefix(b" ").unwrap_or(b);
    let name = b
        .iter()
        .take_while(|c| c.is_ascii_alphanumeric() || **c == b'-');
    let name = name.count();
    name > 0 && matches!(b[name..], [b'=', c, ..] if !is_blank(c) && c != b'=')
}

/// How many of `b`'s bytes from `at` on are blanks.
fn blanks(b: &[u8], at: usize) -> usize {
    b[at..].iter().take_while(|&&c| is_blank(c)).count()
}

/// How many backslashes are before `b[at]`, from `from` on.
fn backslashes(b: &[u8], from: usize, at: usize) -> usize {
    let before = b[from..at].iter().rev();
    before.take_while(|&&c| c == b'\\').count()
}

impl Reader<'_> {
    /// Where the string that a quote at `at` opens ends, its backslash before it if it has one. None where it
    /// opens none, as an apostrophe; an error where no value goes on.
    fn string(&mut self, at: usize) -> Result<Option<usize>, Stopped> {
        let escaped = self.b[at] == b'\\';
        let from = at + 1 + usize::from(escaped);
        match self.b[from - 1] {
            b'"' if *self.escaped.get_or_insert(escaped) != escaped => Err(Stopped(at)),
            b'"' => {
                let mut i = from;
                while let Some(n) = memchr::memchr2(b'"', b'\n', &self.b[i..]) {
                    i += n + 1;
                    let slashes = backslashes(self.b, from, i - 1);
                    match (self.b[i - 1], escaped) {
                        (b'\n', _) => return Err(Stopped(i)),
                        (_, false) if slashes.is_multiple_of(2) => return Ok(Some(i)),
                        // `\"`, and after a backslash of the string's own `\\\\\"`
                        (_, true) if slashes % 4 == 1 => return Ok(Some(i)),
                        // the end of the string that the value is in
                        (_, true) if slashes.is_multiple_of(2) => return Err(Stopped(i)),
                        _ => {}
                    }
                }
                Err(Stopped(self.b.len()))
            }
            quote => Ok(self.single(quote, at)),
        }
    }

    /// [`string`](Reader::string) of a `'` or a backtick, which may be an apostrophe or a lifetime's.
    fn single(&mut self, quote: u8, at: usize) -> Option<usize> {
        let b = self.b;
        // `b'…'`
        let word = b[..at].iter().rev().take(3).take_while(|&&c| is_word(c));
        let (mut prefix, mut is_prefix) = (0, true);
        for c in word {
            prefix += 1;
            is_prefix &= b"bBrRuUfF".contains(c);
        }
        let alone = &mut self.alone_to[usize::from(quote == b'`')];
        if prefix > 2 || !is_prefix || at < *alone {
            return None;
        }
        let mut i = at + 1;
        while let Some(n) = memchr::memchr2(quote, b'\n', &b[i..]) {
            i += n + 1;
            if b[i - 1] == b'\n' {
                break;
            }
            let goes_on = b.get(i).is_some_and(|&c| is_word(c));
            if !goes_on && backslashes(b, at + 1, i - 1).is_multiple_of(2) {
                return Some(i);
            }
        }
        *alone = match b.get(i - 1) {
            Some(b'\n') if i > at + 1 => i,
            _ => b.len(),
        };
        None
    }

    /// Where the value of the entry that starts at `at` does, if a key is before it.
    fn after_key(&mut self, at: usize) -> Result<Option<usize>, Stopped> {
        #[derive(PartialEq)]
        enum Key {
            Word,
            Number,
            String,
            /// Ruby's `:size`.
            Symbol,
        }
        let b = self.b;
        let is_key =
            |&&c: &&u8| is_word(c) || !c.is_ascii() || matches!(c, b'-' | b'.' | b'$' | b'@');
        let word = |from: usize| from + b[from..].iter().take_while(is_key).count();
        let (key, end) = match b.get(at..) {
            Some([b'"' | b'\'' | b'`', ..] | [b'\\', b'"', ..]) => match self.string(at)? {
                Some(end) => (Key::String, end),
                None => return Ok(None),
            },
            Some([b':', c, ..]) if is_word(*c) => (Key::Symbol, word(at + 1)),
            Some([b'0'..=b'9', ..] | [b'-', b'0'..=b'9', ..]) => (Key::Number, word(at)),
            Some([c, ..]) if is_key(&c) && !matches!(c, b'-' | b'.') => (Key::Word, word(at)),
            _ => return Ok(None),
        };
        let sign = end + blanks(b, end);
        let len = match &b[sign..] {
            // a word's is an arm of a `match`, or a function
            [b'=', b'>', ..] if key != Key::Word => 2,
            [b'=', b'=' | b'~' | b'>', ..] => 0,
            [b'=', ..] if key != Key::Symbol => 1,
            // a path, an assignment, a URL
            [b':', b':' | b'=', ..] | [b':', b'/', b'/', ..] => 0,
            // nothing after it, told by the bracket past any blanks: written out it has a line of its own. A `}`
            // ends an entry without a value, the others mostly a slice (`x[1:]`)
            [b':', rest @ ..] if matches!(rest.get(blanks(rest, 0)), Some(b'}' | b')' | b']')) => {
                usize::from(rest[blanks(rest, 0)] == b'}' && key != Key::Symbol)
            }
            [b':', b',', ..] => 0,
            // `12:30`
            [b':', c, ..] if key == Key::Number && !is_blank(*c) => 0,
            [b':', ..] if key != Key::Symbol => 1,
            _ => 0,
        };
        if len == 0 {
            return Ok(None);
        }
        self.blanks += sign - end;
        Ok(Some(sign + len))
    }
}

/// The value whose bracket is at `text[at]`: all up to the one that closes it. With `keyed` only one whose first
/// entry has a key.
fn read(text: &str, at: usize, keyed: bool) -> Result<Tree, Stopped> {
    let b = text.as_bytes();
    let mut r = Reader {
        b,
        escaped: None,
        blanks: 0,
        alone_to: [0; 2],
    };
    let (mut marks, mut groups) = (Vec::new(), Vec::<Group>::new());
    let mut open: Vec<usize> = Vec::new();
    let mut i = at;
    loop {
        let Some(&c) = b.get(i) else {
            return Err(Stopped(i));
        };
        let after_blank =
            i > at && (is_blank(b[i - 1]) || matches!(b[i - 1], b',' | b'{' | b'[' | b'('));
        let starts_entry = match c {
            b'{' | b'[' | b'(' => {
                if open.len() == MAX_DEPTH {
                    return Err(Stopped(i));
                }
                marks.push((i, Mark::Open(groups.len())));
                open.push(groups.len());
                groups.push(Group {
                    open: i,
                    // until it closes, the blanks before it
                    len: r.blanks,
                    entries: 0,
                    keyed: false,
                    has_equals: false,
                    keys: 0,
                    all_keys: 0,
                });
                true
            }
            b'}' | b']' | b')' => {
                let Some(group) = open.pop().map(|g| &mut groups[g]) else {
                    return Err(Stopped(i));
                };
                if !matches!(
                    (b[group.open], c),
                    (b'{', b'}') | (b'[', b']') | (b'(', b')')
                ) {
                    return Err(Stopped(i));
                }
                group.len = i + 1 - group.open - (r.blanks - group.len);
                let keys = group.all_keys;
                marks.push((i, Mark::Close));
                match open.last() {
                    Some(&around) => groups[around].all_keys += keys,
                    None => {
                        return Ok(Tree {
                            marks,
                            groups,
                            end: i + 1,
                            escaped: r.escaped == Some(true),
                        });
                    }
                }
                false
            }
            b',' => {
                marks.push((i, Mark::Comma(true)));
                true
            }
            b'"' | b'\'' | b'`' | b'\\' if c != b'\\' || b.get(i + 1) == Some(&b'"') => {
                if let Some(end) = r.string(i)? {
                    i = end;
                    continue;
                }
                false
            }
            // code, whose statements aren't entries
            b';' if !is_parameter(&b[i + 1..]) => return Err(Stopped(i)),
            // a comment, which may have brackets and commas of its own
            b'/' if matches!(b.get(i + 1), Some(b'/' | b'*')) && after_blank => {
                return Err(Stopped(i));
            }
            b'#' if after_blank && b.get(i + 1).is_some_and(|&c| is_blank(c)) => {
                return Err(Stopped(i));
            }
            _ => {
                r.blanks += usize::from(is_blank(c));
                false
            }
        };
        i += 1;
        let Some(&group) = open.last().filter(|_| starts_entry) else {
            continue;
        };
        let before = blanks(b, i);
        r.blanks += before;
        i += before;
        if matches!(b.get(i), None | Some(b'}' | b']' | b')')) {
            continue;
        }
        let value = r.after_key(i)?;
        if keyed && marks.len() == 1 && value.is_none() {
            return Err(Stopped(i));
        }
        let group = &mut groups[group];
        group.entries += 1;
        if group.entries == 1 {
            group.keyed = value.is_some();
            group.has_equals = value.is_some_and(|v| b[v - 1] == b'=');
        }
        group.keys += usize::from(value.is_some());
        group.all_keys += usize::from(value.is_some());
        // Rust's `..` and JavaScript's `... 3 more items` stand by themselves
        let own = !group.keyed || value.is_some() || b[i..].starts_with(b"..");
        if let Some((_, Mark::Comma(breaks))) = marks.last_mut() {
            *breaks = own;
        }
        i = value.unwrap_or(i);
    }
}

/// How long the `@1b6d3586` is that `b` starts with, an object's hash as Java writes it after its type; 0 without.
fn hash_len(b: &[u8]) -> usize {
    let is_digit = |c: &&u8| matches!(c, b'0'..=b'9' | b'a'..=b'f');
    match b {
        [b'@', digits @ ..] => match digits.iter().take(9).take_while(is_digit).count() {
            n @ 1..=8 => 1 + n,
            _ => 0,
        },
        _ => 0,
    }
}

/// Where the name of a type before the bracket at `text[at]` starts, looked for from `from` on: `Bowl(`,
/// `cat::Bowl {`, `cat.Bowl@1b6d3586[`.
fn name(text: &str, from: usize, at: usize) -> Option<usize> {
    let b = &text.as_bytes()[..at];
    let end = match b {
        [.., c, b' '] if text.as_bytes()[at] == b'{' && is_word(*c) => at - 1,
        _ => at,
    };
    let is_hash = |&i: &usize| i + hash_len(&b[i..end]) == end;
    let end = (end.saturating_sub(9)..end).find(is_hash).unwrap_or(end);
    let is_name = |&&c: &&u8| is_word(c) || matches!(c, b'.' | b':' | b'$');
    let from = from.max(end.saturating_sub(MAX_NAME)).min(end);
    let run = end - b[from..end].iter().rev().take_while(is_name).count();
    // `state:Bowl` is a name and its value
    let is_alone =
        |&i: &usize| b[i] == b':' && b.get(i + 1) != Some(&b':') && !b[run..i].ends_with(b":");
    let mut start = (run..end).rev().find(is_alone).map_or(run, |i| i + 1);
    start += b[start..end].iter().take_while(|&&c| !is_word(c)).count();
    let last = (start..end)
        .rev()
        .find(|&i| !is_word(b[i]))
        .map_or(start, |i| i + 1);
    let is_type = b[last..end].first().is_some_and(u8::is_ascii_uppercase);
    // TeX's
    (is_type && b[..start].last() != Some(&b'\\')).then_some(start)
}

/// Where the first value in the list at `text[at]` has its bracket, a name before it or none.
fn first_in(b: &[u8], at: usize) -> Option<usize> {
    let from = at + 1 + blanks(b, at + 1);
    let is_name = |&&c: &&u8| is_word(c) || matches!(c, b'.' | b':' | b'$');
    let end = from + b[from..].iter().take(MAX_NAME).take_while(is_name).count();
    let bracket = match &b[end..] {
        [b' ', b'{', ..] if end > from => end + 1,
        rest if end > from => end + hash_len(rest),
        _ => end,
    };
    // JUnit's `[a.Test.[engine:b]/[class:a.Test]]` is no list of them
    let is_named = end == from || is_word(b[end - 1]);
    (is_named && matches!(b.get(bracket), Some(b'{' | b'(' | b'['))).then_some(bracket)
}

/// The value whose bracket is at `text[at]`, with its name, looked for from `from` on; and how far it was read
/// to tell. One of fewer than `shortest` bytes is none.
fn value(text: &str, from: usize, at: usize, shortest: usize) -> (Option<Range<usize>>, usize) {
    let b = text.as_bytes();
    let name = name(text, from, at);
    let first = match b[at] {
        b'{' => None,
        b'[' if name.is_none() => match first_in(b, at) {
            Some(first) => Some(first),
            None => return (None, at + 1),
        },
        _ if name.is_none() => return (None, at + 1),
        _ => None,
    };
    let tree = match read(text, at, first.is_none()) {
        Ok(tree) => tree,
        Err(Stopped(to)) => return (None, to),
    };
    let proof = match first {
        Some(first) => tree.groups.get(1).filter(|group| group.open == first),
        None => tree.groups.first(),
    };
    let is_proof = |group: &Group| {
        // `Bowl(size: u32)` declares one
        let declares = b[group.open] == b'(' && !group.has_equals;
        group.keyed && group.keys * 2 >= group.entries && !declares
    };
    let range = name.unwrap_or(at)..tree.end;
    let is_value = proof.is_some_and(is_proof)
        && tree.groups[0].all_keys >= MIN_KEYS
        && range.len() >= shortest;
    (is_value.then_some(range), tree.end)
}

/// The values in `text` that are almost JSON, in order and none inside another, by their bytes. What is JSON,
/// `json` as [`json::find`] finds it there, is none; with `nested`, those in its strings are found.
pub fn find(text: &str, json: &[json::Found], nested: bool) -> Vec<Range<usize>> {
    find_from(text, json, nested, MIN_LEN)
}

/// [`find`], of values of `shortest` bytes or more.
fn find_from(text: &str, json: &[json::Found], nested: bool, shortest: usize) -> Vec<Range<usize>> {
    let b = text.as_bytes();
    let (mut found, mut json) = (Vec::new(), json.iter().peekable());
    // as `json::find` has it
    let mut left = 4 * text.len() + 4096;
    let mut at = 0;
    while let Some(i) = memchr::memchr3(b'{', b'[', b'(', &b[at..]).map(|i| at + i) {
        while json.next_if(|j| j.range.end <= i).is_some() {}
        if let Some(j) = json.peek().filter(|j| j.range.start <= i) {
            let strings = nested.then(|| json::strings(text, j)).into_iter().flatten();
            for string in strings {
                let inside = find_from(&text[string.clone()], &[], false, shortest);
                let inside = inside.into_iter();
                found.extend(inside.map(|r| string.start + r.start..string.start + r.end));
            }
            at = j.range.end;
            continue;
        }
        let (value, to) = value(text, at, i, shortest);
        at = value.as_ref().map_or(i + 1, |v| v.end);
        found.extend(value);
        match left.checked_sub(to - i) {
            Some(rest) => left = rest,
            None => break,
        }
    }
    found
}

/// `span`, a value [found](find) in a text, two columns a level and a key a line, with a newline at its end. A list
/// or a call that has no key in it stays on its line when it's short. One whose quotes are escaped is from a string,
/// and is written as the string says it.
pub fn pretty(span: &str) -> Result<String, Error> {
    pretty_to(span, false, MAX_PRETTY)
}

/// [`pretty`] of a value that is in a string (`json::is_in_string`), which its own quotes don't show: Python's are
/// `'`, and Java writes none (ACT-044).
pub fn pretty_in_string(span: &str) -> Result<String, Error> {
    pretty_to(span, true, MAX_PRETTY)
}

fn pretty_to(span: &str, in_string: bool, max: usize) -> Result<String, Error> {
    let span = span.trim();
    let whole = |text: &str| {
        let at = memchr::memchr3(b'{', b'[', b'(', text.as_bytes())?;
        read(text, at, false)
            .ok()
            .filter(|tree| tree.end == text.len())
    };
    let tree = whole(span).ok_or(Error::NotJson)?;
    if tree.escaped || in_string && span.contains('\\') {
        let quoted = format!("\"{span}\"");
        let is_string = json::string_end(&quoted, 0) == Some(quoted.len());
        let said = is_string.then(|| json::unescape(&quoted)).flatten();
        if let Some(said) = said
            && let Some(tree) = whole(&said)
        {
            return write(&said, &tree, max);
        }
    }
    write(span, &tree, max)
}

/// `text` with each run of blanks that has a line's end in it as one.
fn on_a_line(text: &str) -> Cow<'_, str> {
    if memchr::memchr(b'\n', text.as_bytes()).is_none() {
        return Cow::Borrowed(text);
    }
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(end) = memchr::memchr(b'\n', rest.as_bytes()) {
        out.push_str(rest[..end].trim_end_matches([' ', '\t', '\r']));
        out.push(' ');
        rest = &rest[end + blanks(rest.as_bytes(), end)..];
    }
    out.push_str(rest);
    Cow::Owned(out)
}

fn write(text: &str, tree: &Tree, max: usize) -> Result<String, Error> {
    const BLANKS: [char; 4] = [' ', '\t', '\n', '\r'];
    let b = text.as_bytes();
    let mut out = String::with_capacity(text.len().min(max));
    // whether each group that is open has its entries on lines of their own
    let mut open: Vec<bool> = Vec::new();
    let mut depth = 0;
    let (mut from, mut line_starts) = (0, false);
    let line = |out: &mut String, depth: usize| {
        out.push('\n');
        out.extend(std::iter::repeat_n("  ", depth));
    };
    for &(at, mark) in &tree.marks {
        let mut part = &text[from..at];
        if line_starts {
            part = part.trim_start_matches(BLANKS);
        }
        let on_lines = open.last() == Some(&true);
        let closes = matches!(mark, Mark::Close) && on_lines;
        if closes {
            part = part.trim_end_matches(BLANKS);
        }
        if line_starts && !(closes && part.is_empty()) {
            line(&mut out, depth);
        }
        // a bracket's own line has none before it to start
        line_starts = false;
        out.push_str(&on_a_line(part));
        match mark {
            Mark::Open(group) => {
                let g = &tree.groups[group];
                // `Some(Bowl { … })`
                let hugs = b[at] == b'(' && g.entries == 1 && !g.keyed;
                // JavaScript's `[Function: f]`
                let says = b[at] == b'[' && g.entries == 1 && g.keyed && g.all_keys == 1;
                let long = g.all_keys > 0 && !says || g.len > MAX_LINE;
                let on_lines = g.entries > 0 && !hugs && (group == 0 || long);
                open.push(on_lines);
                depth += usize::from(on_lines);
                line_starts = on_lines;
            }
            Mark::Comma(breaks) => line_starts = on_lines && breaks,
            Mark::Close => {
                open.pop();
                if closes {
                    depth -= 1;
                    line(&mut out, depth);
                }
            }
        }
        out.push(char::from(b[at]));
        from = at + 1;
        if out.len() > max {
            return Err(Error::TooLong);
        }
    }
    out.push('\n');
    Ok(out)
}

/// The language to show `text` as, a value [written out](pretty): the nearest to how it's written.
pub fn lang(text: &str) -> Lang {
    let text = text.trim_start_matches(['[', '\n', ' ']);
    let Some(at) = memchr::memchr3(b'{', b'[', b'(', text.as_bytes()) else {
        return Lang::JavaScript;
    };
    let entry = text[at + 1..].trim_start();
    match text.as_bytes()[at] {
        b'(' => Lang::Python,
        b'{' if entry.starts_with('\'') => Lang::Python,
        // Java's and Go's have none between
        b'{' if text[..at].ends_with(' ') => Lang::Rust,
        _ => Lang::JavaScript,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What is found in `text`, however short.
    fn found(text: &str) -> Vec<&str> {
        let found = find_from(text, &json::find(text), false, 0);
        found.into_iter().map(|r| &text[r]).collect()
    }

    /// What the one value in `text` is written as.
    fn shown(text: &str) -> String {
        let [one] = found(text)[..] else {
            panic!("{:?} in {text:?}", found(text));
        };
        pretty(one).unwrap()
    }

    #[test]
    fn rusts_debug() {
        let line = r#"got Config { bowl: "a, {b", at: [40, 40, 25], owner: Some(cat::Owner { name: "Ada", age: None }), t: 1.5s, .. } in 3 ms"#;
        assert_eq!(
            shown(line),
            "Config {\n  bowl: \"a, {b\",\n  at: [40, 40, 25],\n  owner: Some(cat::Owner {\n    name: \"Ada\",\n    \
             age: None\n  }),\n  t: 1.5s,\n  ..\n}\n"
        );
        assert_eq!(
            found("state=a::Bowl { x: 1, y: 'c' } next:Bowl { x: 1, y: '\"' }"),
            ["a::Bowl { x: 1, y: 'c' }", "Bowl { x: 1, y: '\"' }"]
        );
        // a list of them, and what is in a call
        let list = "[P { x: 1, y: 2 }, P { x: 3, y: 4 }]";
        assert_eq!(
            shown(&format!("[main] {list}")),
            "[\n  P {\n    x: 1,\n    y: 2\n  },\n  P {\n    x: 3,\n    y: 4\n  }\n]\n"
        );
        assert_eq!(found("Err(P { x: 1, y: 2 })"), ["P { x: 1, y: 2 }"]);
        // lifetimes are no quotes
        let line = "S { a: &'static str, b: &'static str }";
        assert_eq!(
            shown(line),
            "S {\n  a: &'static str,\n  b: &'static str\n}\n"
        );
    }

    #[test]
    fn pythons_and_javascripts() {
        let line = r#"resp {'id': 7, 'at': datetime.datetime(2026, 12, 30, 7, 0), 'who': "it's", 'say': 'a\'b', 'ok': None}"#;
        assert_eq!(
            shown(line),
            "{\n  'id': 7,\n  'at': datetime.datetime(2026, 12, 30, 7, 0),\n  'who': \"it's\",\n  'say': 'a\\'b',\n  'ok': None\n}\n"
        );
        assert_eq!(
            shown("x Bowl(size=3, tags=['a', 'b'], raw=b'\\x00') y"),
            "Bowl(\n  size=3,\n  tags=['a', 'b'],\n  raw=b'\\x00'\n)\n"
        );
        assert_eq!(
            shown("const c = {a:1,b:{c:[],d:{}},e:`x`,};"),
            "{\n  a:1,\n  b:{\n    c:[],\n    d:{}\n  },\n  e:`x`,\n}\n"
        );
        assert_eq!(
            shown("Map(2) { 'a' => 1, 'b' => [Function: f], ... 3 more items }"),
            "{\n  'a' => 1,\n  'b' => [Function: f],\n  ... 3 more items\n}\n"
        );
        // JSON but for what JSON hasn't
        assert_eq!(
            shown(r#"{"a": NaN, "b": 1}"#),
            "{\n  \"a\": NaN,\n  \"b\": 1\n}\n"
        );
    }

    /// Java's maps and records, whose strings have no quotes: a comma in one ends no entry.
    #[test]
    fn javas_to_string() {
        assert_eq!(
            shown("User{name='x', on=Thu, 01 Jan 2026, type=text/html;charset=utf-8}"),
            "User{\n  name='x',\n  on=Thu, 01 Jan 2026,\n  type=text/html;charset=utf-8\n}\n"
        );
        assert_eq!(found("a Point[x=1, y=O'Neil] b"), ["Point[x=1, y=O'Neil]"]);
        for whole in ["{user-id=3, a.b=}", "{type=[a/b; q=0.9, c/d], n=1}"] {
            assert_eq!(found(whole), [whole]);
        }
    }

    /// Kotlin's data classes, and Lombok's.
    #[test]
    fn kotlins_to_string() {
        assert_eq!(
            shown("got Bowl(name=O'Neil, on=Thu, 01 Jan 2026, by=Cat(name=Ada, away=false))"),
            "Bowl(\n  name=O'Neil,\n  on=Thu, 01 Jan 2026,\n  by=Cat(\n    name=Ada,\n    away=false\n  )\n)\n"
        );
        for whole in [
            "[Bowl(id=1, size=3), Bowl(id=2, size=4)]",
            "{ada=Bowl(id=1, size=3), neko=Bowl(id=2, size=4)}",
            "Cat.Bowl(super=Dish(id=7), size=3)",
        ] {
            assert_eq!(found(&format!("got {whole}")), [whole]);
        }
    }

    /// Commons Lang's `ToStringBuilder`, which has the object's hash after its type (ACT-041).
    #[test]
    fn a_type_with_its_objects_hash() {
        let bowl = "com.ada.Bowl@1b6d3586[size=3,by=com.ada.Cat@5e91993f[name=Ada,away=false]]";
        assert_eq!(
            shown(&format!("got {bowl}")),
            "com.ada.Bowl@1b6d3586[\n  size=3,\n  by=com.ada.Cat@5e91993f[\n    name=Ada,\n    away=false\n  ]\n]\n"
        );
        for whole in [
            "a.Cat$Bowl@7[x=1,y=2]",
            "Bowl@1b6d3586{x=1, y=2}",
            "[a.Bowl@1b[x=1,y=2], a.Bowl@2c[x=3,y=4]]",
        ] {
            assert_eq!(found(&format!("got {whole}")), [whole]);
        }
        // no type, no hash, one too long, none of its fields' names
        for none in [
            "ada@1b6d3586[x=1,y=2]",
            "@1b6d3586[x=1,y=2]",
            "Bowl@[x=1,y=2]",
            "Bowl@home[x=1,y=2]",
            "Bowl@1b6d35861[x=1,y=2]",
            "Bowl@1b6d3586[3,steel]",
        ] {
            assert_eq!(found(none), Vec::<&str>::new(), "{none}");
        }
    }

    #[test]
    fn what_is_none() {
        for none in [
            "",
            "{",
            "{}",
            "{a: 1}",
            "[main] (a, b) {x} [1, 2] {a, b}",
            "{'a', 'b'}",
            "{a: 1, b: 2",
            "{a: 1, b: 2]",
            "{a: \"1, b: 2}",
            // code
            "fn f(a: u32, b: u32) { a; b }",
            "f(a=1, b=2)",
            "Bowl(size: u32, of: Steel)",
            "[a.Test.[engine:b, class:a.Test]]",
            "[$A: ident $($B: ident)*, $C: ident]",
            "use a::{b::c, d::e};",
            "a { color: red; margin: 0 1px, 2px }",
            "{a=yield b(c,d);if(a){e=f},g=h}",
            "match x { A => 1, B => 2 }",
            "if a { b == c, d == e }",
            "{12:30, 12:45}",
            "{http://a.b, http://c.d}",
            "{a:, b:}",
            "\\Fig[width=3, height=4]",
            "{a: 1, // b\n c: 2}",
            // JSON is found as that
            r#"{"a":1,"b":2} "{\"a\":1,\"b\":2}" Bowl {"a":1,"b":2}"#,
        ] {
            assert_eq!(found(none), Vec::<&str>::new(), "{none}");
        }
        // one that is read at a glance
        let (short, long) = (
            "P { x: 1, y: 2 }",
            "Point { x: 1, y: 2, name: \"the bowl's\" }",
        );
        let text = format!("{short} {long}");
        let found = find(&text, &[], false).into_iter().map(|r| &text[r]);
        assert_eq!(found.collect::<Vec<_>>(), [long]);
    }

    /// In a string its quotes are escaped, and it is written as the string says it.
    #[test]
    fn in_a_string() {
        let line = r#"{"n":1,"msg":"got P { a: \"x \\\"y\\\" \\\\\", b: \"}\" } ok","j":"{\"a\":1,\"b\":2}"}"#;
        assert_eq!(found(line), Vec::<&str>::new());
        let nested = find_from(line, &json::find(line), true, 0);
        let value = r#"P { a: \"x \\\"y\\\" \\\\\", b: \"}\" }"#;
        assert_eq!(
            nested.iter().map(|r| &line[r.clone()]).collect::<Vec<_>>(),
            [value]
        );
        assert_eq!(
            pretty(value).unwrap(),
            "P {\n  a: \"x \\\"y\\\" \\\\\",\n  b: \"}\"\n}\n"
        );
        // the string's end is no part of one
        assert_eq!(found(r#""P { a: \"x\", b: " }"#), Vec::<&str>::new());
        // one with no `"` of its own is told by where it is
        let value = r"Bowl(path='C:\\cats', note='it\\nsays \u00e9')";
        assert_eq!(
            pretty_in_string(value).unwrap(),
            "Bowl(\n  path='C:\\cats',\n  note='it\\nsays é'\n)\n"
        );
        assert_eq!(
            pretty(value).unwrap(),
            "Bowl(\n  path='C:\\\\cats',\n  note='it\\\\nsays \\u00e9'\n)\n"
        );
        // not JSON's escapes, so no string of its
        let value = r"Bowl(a='\x1b', b=2)";
        assert_eq!(pretty_in_string(value), pretty(value));
    }

    /// Written over several lines, as in a selection, it is written the same; and again it is as it was.
    #[test]
    fn written_again() {
        for text in [
            "P {\n    a: [\n        1,\n        2,\n    ],\n    b: Some(\n        3,\n    ),\n}",
            "{a: {b: 1, c: [{d: 2}, 3]}, 'e' : \"  \" }",
            &format!("{{a: [1,\n{}2], b: 3}}", " ".repeat(MAX_LINE)),
            &format!("{{a: [{}], b: 3}}", vec!["12345"; 14].join(", ")),
        ] {
            let once = shown(text);
            assert_eq!(shown(&once), once, "{text}");
            let letters = |t: &str| t.replace([' ', '\n'], "");
            assert_eq!(letters(&once), letters(text));
        }
        // a last key with no value, whose bracket goes to a line of its own (fuzz round 22)
        for (text, is) in [
            ("{a:1,b:[2],c:}", "{\n  a:1,\n  b:[2],\n  c:\n}\n"),
            ("{a:1,b:2,c: }", "{\n  a:1,\n  b:2,\n  c:\n}\n"),
            ("{a:1,b:2,12:}", "{\n  a:1,\n  b:2,\n  12:\n}\n"),
            // no key in these, as a slice has none
            ("B(a=1,b=2,c:)", "B(\n  a=1,\n  b=2,c:\n)\n"),
            ("B[a=1,b=2,c: ]", "B[\n  a=1,\n  b=2,c:\n]\n"),
            (
                "{a:1,b:x[12:],c:y[d:]}",
                "{\n  a:1,\n  b:x[12:],\n  c:y[d:]\n}\n",
            ),
        ] {
            assert_eq!(shown(text), is, "{text}");
            assert_eq!(pretty(is).as_deref(), Ok(is), "{text}");
        }
        assert_eq!(pretty("x"), Err(Error::NotJson));
        assert_eq!(pretty("{a: 1} x"), Err(Error::NotJson));
    }

    #[test]
    fn a_language_to_show_it_as() {
        for (text, is) in [
            ("P { a: 1, b: 2 }", Lang::Rust),
            ("[P { a: 1, b: 2 }]", Lang::Rust),
            ("{'a': 1, 'b': 2}", Lang::Python),
            ("P(a=1, b=2)", Lang::Python),
            ("{a: 1, b: 2}", Lang::JavaScript),
            ("P{a=1, b=2}", Lang::JavaScript),
        ] {
            assert_eq!(lang(&shown(text)), is, "{text}");
        }
    }

    #[test]
    fn hostile_text_is_bounded() {
        let deep = |n: usize| format!("{}a: 1, b: 2{}", "{a: ".repeat(n), "}".repeat(n));
        // too deep: what is found is the part that isn't
        for (more, start) in [(0, 0), (1, 4)] {
            let text = deep(MAX_DEPTH + more);
            assert_eq!(find(&text, &[], false)[0].start, start);
        }
        assert_eq!(pretty_to(&deep(100), false, 1000), Err(Error::TooLong));
        // scaled to the build: CI's Windows runner takes over 20 s for all of it unoptimized
        let size = if cfg!(debug_assertions) {
            256 << 10
        } else {
            1 << 20
        };
        let start = std::time::Instant::now();
        for open in [
            "{",
            "{a:",
            "{a:1,",
            "{a:'",
            "{a:' ",
            "{a:`,",
            "[A(a=",
            "A[",
            "[{a:1,",
            "{a:\"",
            "{a:\\\"",
            "{a:\"\\",
            "A",
            "A::",
            "A@1b[",
            "[A@1b[a=",
            "{a:1,b:2}",
            "A{a:'\\",
        ] {
            let text = open.repeat(size / open.len());
            find(&text, &json::find(&text), false);
        }
        assert!(start.elapsed().as_secs() < 20, "{:?}", start.elapsed());
    }
}
