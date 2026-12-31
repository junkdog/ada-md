//! INI files, in place of bat's `INI`, on the line-format engine: a line is a comment, a
//! `[section]`, or a `key = value` declaration, whose key and value may be quoted and which may
//! end in a `;` or `#` comment. The state is the last key's indent, for the lines that go on with
//! its value.
//!
//! Not bat's: an unquoted value's comment starts at a `;` or `#` after a blank, as INI's readers
//! take an inline comment (Python's `configparser`, inih), where bat's grammar ends the value at
//! its first `;` and knows no `#` after a value. `MimeType=a;b;` and `color = #fff` are values.
//!
//! Nor these, as `configparser` reads them (X-235): a line indented past its key's goes on with
//! the key's value, over blank lines and comments, so `    requests>=2.0` under `setup.cfg`'s
//! `install_requires =` is no key; and in `key: value` the `:` ends the key.

use crate::emit::{Push, Runs, Sink};
use crate::line_format::{self, BLANK, Cursor, Format, blanks, find, leads, trim};
use crate::prim::WORD;
use crate::{Out, State};

const COMMENT: u16 = 0;
const COMMENT_MARK: u16 = 1;
const SECTION: u16 = 2;
const SECTION_MARK: u16 = 3;
const SECTION_NAME: u16 = 4;
const SECTION_COMMENT: u16 = 5;
const DECLARATION: u16 = 6;
const PROPERTY: u16 = 7;
const KEY_QUOTE: u16 = 8;
const KEY: u16 = 9;
const EQUALS: u16 = 10;
const VALUE_QUOTE: u16 = 11;
const VALUE: u16 = 12;
const COMMENT_AFTER: u16 = 13;

crate::strs!(pub static KINDS = KIND_LIST);
/// Each kind's scopes under `source.ini`, as bat's grammar names them (a `#` comment takes its
/// `;` comment's).
const KIND_LIST: &[&str] = &[
    "comment.line.semicolon.ini",
    "comment.line.semicolon.ini punctuation.definition.comment.ini",
    "meta.tag.section.ini",
    "meta.tag.section.ini punctuation.definition.section.ini",
    "meta.tag.section.ini entity.section.ini",
    "meta.tag.section.ini comment.definition.section.ini",
    "meta.declaration.ini",
    "meta.declaration.ini meta.property.ini",
    "meta.declaration.ini meta.property.ini punctuation.definition.quote.ini",
    "meta.declaration.ini meta.property.ini keyword.name.ini",
    "meta.declaration.ini meta.property.ini punctuation.definition.equals.ini",
    "meta.declaration.ini meta.value.ini punctuation.definition.quote.ini",
    "meta.declaration.ini meta.value.ini string.name.value.ini",
    "meta.declaration.ini comment.declarationline.semicolon.ini",
];

/// Lex `b`, a line without its `\n`: a comment, a section, or else a declaration.
#[inline(never)]
pub fn line(b: &[u8], state: &mut State, out: &mut Out) {
    crate::line_format::line::<Ini, _>(b, state, out, &mut Push);
}

/// [`line()`]'s lexemes written to `k`, a run sink (X-069).
/// Inline in a block's loop, [`crate::lex_runs`]' line too (X-050).
pub(crate) struct RunLine;

impl crate::LineScan for RunLine {
    #[inline(always)]
    fn scan(b: &[u8], state: &mut State, out: &mut Out, k: &mut Runs) {
        crate::line_format::line::<Ini, _>(b, state, out, k);
    }
}

struct Ini;

impl Format for Ini {
    // `^\s*(;|#).*$` and `^\s*(\[)…`
    const LEAD: [u8; 256] = leads(b";#", b"[");
    const COMMENT_TEXT: u16 = COMMENT;
    const COMMENT_MARK: u16 = COMMENT_MARK;
    const COMMENT_BLANKS: bool = true;

    // most lines come after a key's: one reader for all
    const RESUMES_ALL: bool = true;

    /// Any line, `key` the last key's [`open`] or 0: one indented further than the key is its
    /// value's, unless it is a comment or a whole `[section]`. Blank lines and comments leave the
    /// value open.
    #[inline(always)]
    fn resume<K: Sink>(c: &mut Cursor<K>, key: u64) -> u64 {
        let b = c.b;
        let p = blanks(b, 0);
        if p == b.len() {
            Self::blank(c);
            return key;
        }
        let lead = Self::LEAD[usize::from(b[p])];
        if lead == line_format::COMMENT {
            c.comment::<Self>(p);
            return key;
        }
        if lead == line_format::SECTION
            && let Some(left) = Self::section(c, p)
        {
            return left;
        }
        if key == 0 || open(p) <= key {
            return Self::entry(c, p);
        }
        // a `;` is the value's here, even after a blank: `foo ; python_version < "3.8"`
        let mut comment = find(b, p, *b"#");
        while comment < b.len() && !BLANK[usize::from(b[comment - 1])] {
            comment = find(b, comment + 1, *b"#");
        }
        c.put(p, DECLARATION);
        c.put(trim(b, p, comment), VALUE);
        c.put(comment, DECLARATION);
        c.put(b.len(), COMMENT_AFTER);
        key
    }

    /// The third pattern's text is its blanks.
    #[inline(always)]
    fn blank<K: Sink>(c: &mut Cursor<K>) {
        c.put(c.len(), DECLARATION);
    }

    /// `^\s*(\[)(.*?)(\])\s*([;#].*)?$`: the name ends at the first `]` that only spaces and a
    /// comment follow.
    #[inline(always)]
    fn section<K: Sink>(c: &mut Cursor<K>, start: usize) -> Option<u64> {
        let b = c.b;
        let mut close = start + 1;
        let comment = loop {
            close = find(b, close, *b"]");
            if close == b.len() {
                return None;
            }
            if let Some(comment) = ends(b, close + 1) {
                break comment;
            }
            close += 1;
        };
        c.put(start, SECTION);
        c.put(start + 1, SECTION_MARK);
        c.put(close, SECTION_NAME);
        c.put(close + 1, SECTION_MARK);
        c.put(comment, SECTION);
        c.put(b.len(), SECTION_COMMENT);
        Some(0)
    }

    /// `^(\s*(["']?)(.+?)(\2)\s*(=))?\s*((["']?)(.*?)(\7))\s*([;#].*)?$`, an unquoted value
    /// running to its comment ([`unquoted_end`]). A key leaves its value open ([`open`]).
    #[inline(always)]
    fn entry<K: Sink>(c: &mut Cursor<K>, start: usize) -> u64 {
        let b = c.b;
        let mut value = 0;
        let mut left = 0;
        if let Some((key, quoted, equals)) = key(b, start) {
            left = open(start);
            let quote = usize::from(quoted);
            c.put(key.0 - quote, PROPERTY);
            c.put(key.0, KEY_QUOTE);
            c.put(key.1, KEY);
            c.put(key.1 + quote, KEY_QUOTE);
            c.put(equals, PROPERTY);
            c.put(equals + 1, EQUALS);
            value = equals + 1;
        }
        let value = blanks(b, value);
        c.put(value, DECLARATION);
        let comment = match quoted_value(b, value) {
            Some(close) => {
                c.put(value + 1, VALUE_QUOTE);
                c.put(close, VALUE);
                c.put(close + 1, VALUE_QUOTE);
                ends(b, close + 1).unwrap_or(b.len())
            }
            None => {
                let comment = unquoted_end(b, value);
                c.put(trim(b, value, comment), VALUE);
                comment
            }
        };
        c.put(comment, DECLARATION);
        c.put(b.len(), COMMENT_AFTER);
        left
    }
}

/// What a key indented by `indent` blanks leaves open: one more than them, 0 being nothing, in the
/// one byte a host keeps of the state (Nix's).
#[inline(always)]
fn open(indent: usize) -> u64 {
    (indent as u64 + 1).min(255)
}

/// A quoted value's closing quote, when the value at `value` starts with one and a quote of
/// its kind is followed by spaces and a comment alone.
fn quoted_value(b: &[u8], value: usize) -> Option<usize> {
    let q = *b.get(value).filter(|&&q| q == b'"' || q == b'\'')?;
    let mut close = value + 1;
    loop {
        close = find(b, close, [q]);
        if close == b.len() {
            return None;
        }
        if ends(b, close + 1).is_some() {
            return Some(close);
        }
        close += 1;
    }
}

/// Where an unquoted value starting at `value` ends: at a `;` or `#` after a blank, which starts
/// a comment, or at the line's end. A mark inside the text is the value's (`a;b;`, `F#f00`), and
/// so is a `#` that opens it (`= #fff`, a color); a `;` that opens it after a blank is a comment.
fn unquoted_end(b: &[u8], value: usize) -> usize {
    let mut p = value;
    loop {
        p = find(b, p, *b";#");
        if p == b.len() || p > 0 && BLANK[usize::from(b[p - 1])] && (p > value || b[p] == b';') {
            return p;
        }
        p += 1;
    }
}

/// Where the comment starts when only spaces and a `;` or `#` comment follow `at`,
/// `\s*([;#].*)?$`, or
/// the line's end when only spaces do; `None` when something else does.
fn ends(b: &[u8], at: usize) -> Option<usize> {
    let at = blanks(b, at);
    (at == b.len() || b[at] == b';' || b[at] == b'#').then_some(at)
}

/// A declaration's key, `\s*(["']?)(.+?)(\2)\s*(=)`, the spaces before it ending at `start`:
/// the key's text, whether it's quoted, and where its `=` is, or its `:` ([`colon`]).
fn key(b: &[u8], start: usize) -> Option<((usize, usize), bool, usize)> {
    let len = b.len();
    if let Some(&q) = b.get(start).filter(|&&q| q == b'"' || q == b'\'') {
        let mut close = start + 2;
        while close < len {
            close = find(b, close, [q]);
            if close < len && b.get(blanks(b, close + 1)) == Some(&b'=') {
                return Some(((start + 1, close), true, blanks(b, close + 1)));
            }
            close += 1;
        }
    }
    // `.+?` takes a byte at least, and stops before the spaces ahead of the first `=`
    let mut equals = find(b, start + 1, *b"=:");
    if equals < len && b[equals] == b':' && !colon(b, start, equals) {
        equals = find(b, equals + 1, *b"=");
    }
    if equals < len {
        return Some(((start, trim(b, start + 1, equals)), false, equals));
    }
    // a key of one space, given back by `\s*`, before an `=` that starts the text
    (start > 0 && b.get(start) == Some(&b'=')).then(|| ((start - 1, start), false, start))
}

/// Whether the `:` at `at` ends the key that starts at `start`: a name (`[\w.-]+`) before it, and
/// a blank or the line's end after it, so `a::b = c` and `http://x` have none.
#[inline(always)]
fn colon(b: &[u8], start: usize, at: usize) -> bool {
    b.get(at + 1).is_none_or(|&x| BLANK[usize::from(x)])
        && b[start..trim(b, start, at)]
            .iter()
            .all(|&x| WORD[usize::from(x)] || x == b'.' || x == b'-')
}

#[cfg(test)]
mod tests {
    use crate::Lang;
    use crate::tests::marked;

    fn kinds(line: &str) -> Vec<(&str, &'static str)> {
        marked(Lang::Ini, &[line])
            .into_iter()
            .map(|(t, s)| (t, s.rsplit(' ').next().unwrap()))
            .collect()
    }

    #[test]
    fn comments_and_sections() {
        assert_eq!(
            kinds("  ; note"),
            [
                ("  ", "comment.line.semicolon.ini"),
                (";", "punctuation.definition.comment.ini"),
                (" note", "comment.line.semicolon.ini"),
            ]
        );
        assert_eq!(
            kinds("[a]b] ; c"),
            [
                ("[", "punctuation.definition.section.ini"),
                ("a]b", "entity.section.ini"),
                ("]", "punctuation.definition.section.ini"),
                (" ", "meta.tag.section.ini"),
                ("; c", "comment.definition.section.ini"),
            ]
        );
    }

    #[test]
    fn declarations() {
        assert_eq!(
            kinds(" key x = value ; c"),
            [
                (" ", "meta.property.ini"),
                ("key x", "keyword.name.ini"),
                (" ", "meta.property.ini"),
                ("=", "punctuation.definition.equals.ini"),
                (" ", "meta.declaration.ini"),
                ("value", "string.name.value.ini"),
                (" ", "meta.declaration.ini"),
                ("; c", "comment.declarationline.semicolon.ini"),
            ]
        );
        assert_eq!(
            kinds(r#""a=b"="c;d""#),
            [
                ("\"", "punctuation.definition.quote.ini"),
                ("a=b", "keyword.name.ini"),
                ("\"", "punctuation.definition.quote.ini"),
                ("=", "punctuation.definition.equals.ini"),
                ("\"", "punctuation.definition.quote.ini"),
                ("c;d", "string.name.value.ini"),
                ("\"", "punctuation.definition.quote.ini"),
            ]
        );
        assert_eq!(kinds("bare"), [("bare", "string.name.value.ini")]);
        assert_eq!(
            kinds("bare ;c"),
            [
                ("bare", "string.name.value.ini"),
                (" ", "meta.declaration.ini"),
                (";c", "comment.declarationline.semicolon.ini"),
            ]
        );
        assert_eq!(kinds(""), []);
        assert_eq!(
            kinds("  = x"),
            [
                (" ", "meta.property.ini"),
                (" ", "keyword.name.ini"),
                ("=", "punctuation.definition.equals.ini"),
                (" ", "meta.declaration.ini"),
                ("x", "string.name.value.ini"),
            ]
        );
    }

    /// The lines of `text`, each one's tokens as `text·leaf`, blanks left out and a leaf's first
    /// word alone.
    fn lines(text: &str) -> Vec<String> {
        let mut state = crate::State::default();
        let mut spans = Vec::new();
        text.lines()
            .map(|l| {
                crate::lex(Lang::Ini, l, &mut state, &mut spans);
                spans
                    .iter()
                    .map(|s| (&l[s.start as usize..s.end as usize], s.kind))
                    .filter(|(t, _)| !t.trim().is_empty())
                    .map(|(t, kind)| {
                        let leaf = Lang::Ini.scopes(kind).last().copied().unwrap();
                        format!("{t}·{}", leaf.split('.').next().unwrap())
                    })
                    .collect::<Vec<_>>()
                    .join(" ")
            })
            .collect()
    }

    /// Not bat's: a line indented past its key's goes on with the key's value (X-235).
    #[test]
    fn a_value_over_lines() {
        let t = lines(concat!(
            "[options]\n",
            "install_requires =\n",
            "    requests>=2.0\n",
            "\n",
            "# why\n",
            "    foo==1 ; python_version < \"3\"  # old\n",
            "zip_safe = no\n",
            "    [x\n",
            "  [next]\n",
            "    a = 1\n",
            "    b = 2\n",
            "  c = 3\n",
            "bare\n",
            "  d = 4\n",
        ));
        assert_eq!(t[2], "requests>=2.0·string");
        assert_eq!(t[3], "");
        assert_eq!(t[4], "#·punctuation  why·comment");
        assert_eq!(t[5], "foo==1 ; python_version < \"3\"·string # old·comment");
        assert_eq!(t[6], "zip_safe·keyword =·punctuation no·string");
        assert_eq!(t[7], "[x·string");
        assert_eq!(t[8], "[·punctuation next·entity ]·punctuation");
        // keys indented alike, or less than the last, or after no key
        assert_eq!(t[9], "a·keyword =·punctuation 1·string");
        assert_eq!(t[10], "b·keyword =·punctuation 2·string");
        assert_eq!(t[11], "c·keyword =·punctuation 3·string");
        assert_eq!(t[13], "d·keyword =·punctuation 4·string");
        // past the indents the state tells apart
        let deep = format!("{0}a = 1\n{0}b = 2\nc = 3\n", " ".repeat(300));
        assert_eq!(lines(&deep)[2], "c·keyword =·punctuation 3·string");
    }

    /// Not bat's: in `key: value` the `:` ends the key (X-235).
    #[test]
    fn a_colon_ends_a_key() {
        let t = lines(concat!(
            "home_dir: /Users\n",
            "name :\n",
            "a: b=c\n",
            "a::b = c\n",
            "url = http://x: y\n",
            "http://x\n",
            "a b: c\n",
        ));
        assert_eq!(t[0], "home_dir·keyword :·punctuation /Users·string");
        assert_eq!(t[1], "name·keyword :·punctuation");
        assert_eq!(t[2], "a·keyword :·punctuation b=c·string");
        assert_eq!(t[3], "a::b·keyword =·punctuation c·string");
        assert_eq!(t[4], "url·keyword =·punctuation http://x: y·string");
        assert_eq!(t[5], "http://x·string");
        assert_eq!(t[6], "a b: c·string");
    }

    /// Not bat's: a comment after a value starts at a `;` or `#` after a blank, and a `#`
    /// opening the value is the value's.
    #[test]
    fn comments_after_a_blank() {
        let only = |line, comment: bool| {
            kinds(line)
                .into_iter()
                .filter(|&(_, s)| {
                    if comment {
                        s.starts_with("comment.")
                    } else {
                        s == "string.name.value.ini"
                    }
                })
                .map(|(t, _)| t)
                .collect::<Vec<_>>()
        };
        let mime = "MimeType=text/markdown;text/x-markdown;";
        assert_eq!(only(mime, false), ["text/markdown;text/x-markdown;"]);
        assert!(only(mime, true).is_empty());
        assert_eq!(only("theme = \"dark\"   # note", false), ["dark"]);
        assert_eq!(only("theme = \"dark\"   # note", true), ["# note"]);
        assert_eq!(only("path = a b\t; note", false), ["a b"]);
        assert_eq!(only("path = a b\t; note", true), ["; note"]);
        assert_eq!(only("label = %{F#f00}x#y", false), ["%{F#f00}x#y"]);
        assert_eq!(only("color = #fff # note", false), ["#fff"]);
        assert_eq!(only("color = #fff # note", true), ["# note"]);
        assert!(only("key = ; note", false).is_empty());
        assert_eq!(only("key = ; note", true), ["; note"]);
        assert_eq!(only("key=;", false), [";"]);
        assert_eq!(only("[s] # note", true), ["# note"]);
        assert_eq!(only("[s]#note", true), ["#note"]);
    }
}
