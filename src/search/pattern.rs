//! A search's pattern, compiled (SRCH-016). The `regex` crate's compiler makes a map of 10,000 entries,
//! 0.4 MB, at a pattern's first class that isn't ASCII, and drops it with the pattern. Case folding
//! alone makes such classes: `s` also finds `ſ`, and `k` the Kelvin sign. ada compiles a pattern at
//! every key, so it takes the crate's parser and its engine apart, and writes small classes as the
//! bytes of their characters in between, which need no map and match the same.

use regex_automata::{Match, meta};
use regex_syntax::ParserBuilder;
use regex_syntax::hir::{
    Capture, Class, ClassBytes, ClassBytesRange, ClassUnicode, ClassUnicodeRange, Hir, HirKind,
    Repetition,
};
use regex_syntax::utf8::{Utf8Range, Utf8Sequence, Utf8Sequences};

/// The most UTF-8 sequences past ASCII a class is written out in: `.` and `[^x]` have 8, a letter
/// in both its cases 1 or 2. `\w` has hundreds, and is better off with the map.
const MAX_SEQUENCES: usize = 8;

/// What a compiled pattern may take, in bytes.
const SIZE_LIMIT: usize = 1 << 23;

/// A pattern [compiled](compile).
#[derive(Clone, Debug)]
pub struct Regex {
    meta: meta::Regex,
    pattern: Box<str>,
    hex: Option<Box<str>>,
}

impl Regex {
    /// The pattern, without its `\c` and `\C`.
    pub fn as_str(&self) -> &str {
        &self.pattern
    }

    /// The digits of the bytes the pattern writes, if it's bytes as hex (`hex_of`).
    pub fn hex(&self) -> Option<&str> {
        self.hex.as_deref()
    }

    /// Whether it's plain text, looked for about as fast as memory is read.
    pub fn is_plain(&self) -> bool {
        self.hex.is_none() && !self.pattern.contains(regex_syntax::is_meta_character)
    }

    /// Its matches in `text`, in order, none over another.
    pub fn find_iter<'a>(&'a self, text: &'a str) -> impl Iterator<Item = Match> + 'a {
        self.meta.find_iter(text)
    }
}

/// Compile a user pattern. Smart-case: case-insensitive unless the pattern has an uppercase
/// letter; `\c` forces insensitive and `\C` sensitive. `.` doesn't match a `\r`: no unit holds
/// one, but the text of a whole file, searched as it is, may have them at its lines' ends.
pub fn compile(pattern: &str) -> Result<Regex, String> {
    let mut clean = String::with_capacity(pattern.len());
    let mut force = None;
    let mut chars = pattern.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            clean.push(c);
            continue;
        }
        match chars.next() {
            Some('c') => force = Some(true),
            Some('C') => force = Some(false),
            Some(n) => {
                clean.push('\\');
                clean.push(n);
            }
            None => clean.push('\\'),
        }
    }
    let insensitive = force.unwrap_or_else(|| !has_uppercase(&clean));
    let hir = ParserBuilder::new()
        .case_insensitive(insensitive)
        .crlf(true)
        .build()
        .parse(&clean)
        .map_err(|e| {
            let e = e.to_string();
            e.lines().last().unwrap_or_default().trim().to_owned()
        })?;
    // written out, a class repeated thousands of times can pass the limit where it didn't before
    let written_out = without_map(&hir).and_then(|hir| build(&hir).ok());
    Ok(Regex {
        meta: written_out.map_or_else(|| build(&hir), Ok)?,
        hex: hex_of(&clean),
        pattern: clean.into(),
    })
}

/// The digits, in lowercase, of the bytes `pattern` writes as hex, which a view finds over the gaps
/// and the ends of its rows (ACT-027): two or more, with blanks or colons between them (`c0 a0`,
/// `c0a0 02`, `c0:a0`), the last perhaps half typed. Without any, only from four bytes on, whole:
/// shorter ones are words and numbers (`face`, `2026`).
fn hex_of(pattern: &str) -> Option<Box<str>> {
    let groups = || pattern.split([' ', ':']).filter(|group| !group.is_empty());
    let last = groups().count().checked_sub(1)?;
    let digits: String = groups().collect();
    let whole = |(i, group): (usize, &str)| group.len() % 2 == 0 || i == last && last > 0;
    let enough = digits.len() > if last > 0 { 2 } else { 7 };
    let is_hex =
        enough && digits.bytes().all(|b| b.is_ascii_hexdigit()) && groups().enumerate().all(whole);
    is_hex.then(|| digits.to_ascii_lowercase().into())
}

fn build(hir: &Hir) -> Result<meta::Regex, String> {
    let config = meta::Config::new().nfa_size_limit(Some(SIZE_LIMIT));
    let built = meta::Builder::new().configure(config).build_from_hir(hir);
    built.map_err(|e| match e.size_limit() {
        Some(limit) => format!("Compiled regex exceeds size limit of {limit} bytes."),
        None => e.to_string(),
    })
}

/// Uppercase letters outside escapes: `\S` or `\W` don't make a pattern case-sensitive.
fn has_uppercase(pattern: &str) -> bool {
    let mut escaped = false;
    for c in pattern.chars() {
        if escaped {
            escaped = false;
        } else if c == '\\' {
            escaped = true;
        } else if c.is_uppercase() {
            return true;
        }
    }
    false
}

/// `hir` with its classes past ASCII [written out](written_out). `None` when it has none, or one too
/// large for that, as the map is made for that one either way.
fn without_map(hir: &Hir) -> Option<Hir> {
    let mut any = false;
    (all_small(hir, &mut any) && any).then(|| rewritten(hir))
}

/// Whether no class of `hir` has more than [`MAX_SEQUENCES`]; `any` is set at one past ASCII.
fn all_small(hir: &Hir, any: &mut bool) -> bool {
    match hir.kind() {
        HirKind::Class(Class::Unicode(class)) => {
            let n = sequences(class).take(MAX_SEQUENCES + 1).count();
            *any |= n > 0;
            n <= MAX_SEQUENCES
        }
        HirKind::Repetition(r) => all_small(&r.sub, any),
        HirKind::Capture(c) => all_small(&c.sub, any),
        HirKind::Concat(subs) | HirKind::Alternation(subs) => {
            subs.iter().all(|sub| all_small(sub, any))
        }
        HirKind::Empty | HirKind::Literal(_) | HirKind::Look(_) | HirKind::Class(_) => true,
    }
}

/// The UTF-8 sequences of the characters of `class` past ASCII.
fn sequences(class: &ClassUnicode) -> impl Iterator<Item = Utf8Sequence> + '_ {
    (class.iter().filter(|r| !r.end().is_ascii()))
        .flat_map(|r| Utf8Sequences::new(r.start().max('\u{80}'), r.end()))
}

/// `hir` with each class past ASCII [written out](written_out).
fn rewritten(hir: &Hir) -> Hir {
    match hir.kind() {
        HirKind::Class(Class::Unicode(class)) if !class.is_ascii() => written_out(class),
        HirKind::Repetition(r) => Hir::repetition(Repetition {
            sub: Box::new(rewritten(&r.sub)),
            ..*r
        }),
        HirKind::Capture(c) => Hir::capture(Capture {
            index: c.index,
            name: c.name.clone(),
            sub: Box::new(rewritten(&c.sub)),
        }),
        HirKind::Concat(subs) => Hir::concat(subs.iter().map(rewritten).collect()),
        HirKind::Alternation(subs) => Hir::alternation(subs.iter().map(rewritten).collect()),
        HirKind::Empty | HirKind::Literal(_) | HirKind::Look(_) | HirKind::Class(_) => hir.clone(),
    }
}

/// `class` as an alternation: its ASCII characters, or the bytes of its [`sequences`], those that
/// differ in their last byte together (`é` and `É`). No character's bytes start another's, so their
/// order decides nothing.
fn written_out(class: &ClassUnicode) -> Hir {
    let mut branches = Vec::new();
    let mut ascii = class.clone();
    ascii.intersect(&ClassUnicode::new([ClassUnicodeRange::new('\0', '\x7f')]));
    if !ascii.ranges().is_empty() {
        branches.push(Hir::class(Class::Unicode(ascii)));
    }
    let sequences: Vec<_> = sequences(class).collect();
    for alike in sequences.chunk_by(|a, b| split(a).0 == split(b).0) {
        let first = split(&alike[0]).0.iter().map(|&r| one_of([r]));
        let last = one_of(alike.iter().map(|s| split(s).1));
        branches.push(Hir::concat(first.chain([last]).collect()));
    }
    // `Hir::alternation` makes branches that are a character each (`р` and `Р`, which differ in their
    // first byte) a class again. One whose first byte may also be 0xFF, which no text holds, stops
    // it. So would a branch that never matches, but that has no least length, and the compiler reads
    // a lazy loop over such a class another way: `(.*?)+s` found more.
    if (branches.iter()).all(|b| matches!(b.kind(), HirKind::Literal(_)))
        && let Some(HirKind::Literal(last)) = branches.pop().map(Hir::into_kind)
    {
        let first = [last.0[0], 0xff].map(|b| Utf8Range { start: b, end: b });
        let rest = Hir::literal(&last.0[1..]);
        branches.push(Hir::concat(vec![one_of(first), rest]));
    }
    Hir::alternation(branches)
}

/// The bytes of a sequence before its last, and its last.
fn split(sequence: &Utf8Sequence) -> (&[Utf8Range], Utf8Range) {
    let bytes = sequence.as_slice();
    let last = bytes.len() - 1;
    (&bytes[..last], bytes[last])
}

/// A byte in one of `ranges`.
fn one_of(ranges: impl IntoIterator<Item = Utf8Range>) -> Hir {
    let ranges = (ranges.into_iter()).map(|r| ClassBytesRange::new(r.start, r.end));
    Hir::class(Class::Bytes(ClassBytes::new(ranges)))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `hir`'s classes past ASCII, which the compiler makes its map for.
    fn classes_left(hir: &Hir) -> usize {
        match hir.kind() {
            HirKind::Class(Class::Unicode(class)) => usize::from(!class.is_ascii()),
            HirKind::Repetition(r) => classes_left(&r.sub),
            HirKind::Capture(c) => classes_left(&c.sub),
            HirKind::Concat(subs) | HirKind::Alternation(subs) => {
                subs.iter().map(classes_left).sum()
            }
            _ => 0,
        }
    }

    fn parsed(pattern: &str) -> Hir {
        (ParserBuilder::new()
            .case_insensitive(true)
            .crlf(true)
            .build())
        .parse(pattern)
        .unwrap()
    }

    #[test]
    fn small_classes_are_written_out() {
        for p in [
            "s",
            "k",
            "cons",
            "task|risk",
            "(s|k)+x",
            "[a-z]+",
            "é",
            "größe",
            "поиск",
            "a.*b",
            "[^x]s",
            r"a\sb",
            "[åäö]",
            "é|ß|я",
            "(?<n>s)k",
            "(.*?)+s",
        ] {
            let hir = without_map(&parsed(p)).unwrap_or_else(|| panic!("{p}: as it was"));
            assert_eq!(classes_left(&hir), 0, "{p}: {hir:?}");
        }
        // nothing to write out, or a class too large
        for p in ["con", "[0-9]+", "—", r"\w", r"\w+s", r"\d s"] {
            assert!(without_map(&parsed(p)).is_none(), "{p}");
        }
    }

    /// Written out, a pattern finds what the `regex` crate finds for it. Not under Miri, nor
    /// [`a_pattern_past_the_limit`]: a quarter of an hour isn't enough, and none of it is ada's
    /// `unsafe`, only the regex crate's building and matching.
    #[test]
    #[cfg_attr(miri, ignore)]
    fn a_pattern_finds_what_the_regex_crate_does() {
        let text = "Task ſet, \u{212a}elvin kelvin KISS kiß MASSE Größe GRÖSSE größe\r\n\
                    Поиск ПОИСК поиск, é É e\u{301} ÅÄÖ åäö a\u{a0}b a\u{2003}b a b a\tb\n\
                    \u{7f}\u{80}\u{7ff}\u{800}\u{d7ff}\u{e000}\u{ffff}\u{10000}\u{10ffff} 日本語 🦀s\r\n\n\
                    sets set's risk-s λόγος ΛΌΓΟΣ ŝ xs sx";
        let patterns = [
            "s",
            "k",
            "ss",
            "set",
            "kelvin",
            "task|risk",
            "(s|k)+",
            "(s|k)*?",
            "s?",
            "s*",
            "s{2,3}",
            r"\bs",
            r"s\b",
            r"\bset(s)?\b",
            "[a-z]+",
            "[a-zåäö]+",
            "[^s]+",
            "[^ -~]+",
            ".",
            ".s",
            "s.",
            ".*s",
            "s.*?s",
            "^.*$",
            "(?m)^.*$",
            "(?s).+",
            "é",
            "é|е|ß",
            "größe",
            "поиск",
            "λόγοσ",
            r"a\sb",
            r"\s+",
            r"\S+s",
            r"\w+s",
            "[ſk]",
            "",
            "s|",
            "|s",
            "(?-i)s",
            "(?i:S)k",
            "Set\\c",
            "S\\C",
            "K",
            r"[\x00-\x{10ffff}]",
            r"[\x{80}-\x{7ff}]",
            "(?:s|sk|k)(?:s|k)",
            // a loop whose body may be empty, compiled by the class's least length
            "(.*?)+s",
            "([^k]*?)+[é-ü]",
            "(р*?)+к",
            "[ßẞ]|(с|р)+",
        ];
        for p in patterns {
            let ours = compile(p).unwrap();
            let insensitive = p.ends_with("\\c") || !has_uppercase(p) && !p.ends_with("\\C");
            let theirs = regex::RegexBuilder::new(ours.as_str())
                .case_insensitive(insensitive)
                .crlf(true)
                .build()
                .unwrap();
            let found: Vec<_> = ours.find_iter(text).map(|m| m.range()).collect();
            let want: Vec<_> = theirs.find_iter(text).map(|m| m.range()).collect();
            assert_eq!(found, want, "{p}");
        }
    }

    /// ACT-027: what is searched as bytes in a view.
    #[test]
    fn bytes_written_as_hex() {
        let hex = |p: &str| compile(p).unwrap().hex().map(str::to_owned);
        for (p, digits) in [
            ("c0 a0", "c0a0"),
            ("C0:A0", "c0a0"),
            ("c0a0 02", "c0a002"),
            // copied over a row's gap, and half typed
            ("c0  a0 ", "c0a0"),
            ("c0 a", "c0a"),
            ("deadbeef", "deadbeef"),
            (r"C0 a0\c", "c0a0"),
        ] {
            assert_eq!(hex(p).as_deref(), Some(digits), "{p}");
        }
        for p in [
            "", " ", "c0", "c", "face", "facade", "deadbee", "c a0", "add 10", "c0.a0", "c0 g0",
        ] {
            assert_eq!(hex(p), None, "{p}");
        }
    }

    /// A class repeated until it passes the size limit written out compiles as it was; what is
    /// too large either way, or no regex, says so in a line.
    #[test]
    #[cfg_attr(miri, ignore)]
    fn a_pattern_past_the_limit() {
        let long = "s{40000}";
        let hir = without_map(&parsed(long)).unwrap();
        assert!(build(&hir).is_err(), "written out, it fits");
        assert!(compile(long).is_ok());
        assert_eq!(
            compile(r"\w{1000}{1000}").unwrap_err(),
            "Compiled regex exceeds size limit of 8388608 bytes."
        );
        assert_eq!(compile("a(").unwrap_err(), "error: unclosed group");
    }
}
