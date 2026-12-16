//! Heading anchors (architecture §2, "Anchors and slugs").

use std::collections::HashMap;
use std::collections::hash_map::Entry;

use foldhash::fast::FixedState;

use super::{Anchor, AnchorKind, content_hash};

/// What an ASCII byte is in a slug; 0 for nothing.
static SLUG: [u8; 128] = {
    let mut t = [0u8; 128];
    let mut c = 0;
    while c < 128 {
        t[c] = match c as u8 {
            c @ (b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_') => c,
            c @ b'A'..=b'Z' => c.to_ascii_lowercase(),
            b' ' => b'-',
            _ => 0,
        };
        c += 1;
    }
    t
};

/// GitHub's slug: lowercase, keep alphanumerics, `-` and `_`, turn spaces into `-`, drop the rest.
pub fn github(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.trim().chars() {
        // ASCII first, without the Unicode tables: 2.6–5× on headings (experiment 65)
        match SLUG.get(c as usize) {
            Some(0) => {}
            Some(&c) => out.push(char::from(c)),
            None if c.is_alphanumeric() => out.extend(c.to_lowercase()),
            None => {}
        }
    }
    out
}

/// Makes slugs unique, deduplicating with `-1`, `-2`, … like GitHub. The slugs seen are known by their
/// hash and the anchor that has each, not copied (PAR-025): a document's headings needn't resist crafted
/// collisions, and one that comes is told by the anchor's own slug.
#[derive(Default)]
pub struct Slugger {
    /// By a slug's hash, the anchor that has it and how often it was asked for again.
    seen: HashMap<u64, (u32, u32), FixedState>,
}

impl Slugger {
    /// Tell the slug of anchor `at`, as [`github`] made it, apart from those of the anchors before it
    /// told apart here. A block id's is as written, and never goes through this.
    pub fn tell_apart(&mut self, anchors: &mut [Anchor], at: usize) {
        debug_assert!(!matches!(anchors[at].kind, AnchorKind::Block { .. }));
        let key = self.key(&anchors[at].slug, anchors);
        let again = match self.seen.entry(key) {
            // the usual case: a new slug
            Entry::Vacant(e) => {
                e.insert((at as u32, 0));
                return;
            }
            Entry::Occupied(mut e) => {
                e.get_mut().1 += 1;
                e.get().1
            }
        };
        let slug = format!("{}-{again}", anchors[at].slug);
        let key = self.key(&slug, anchors);
        self.seen.entry(key).or_insert((at as u32, 0)).1 = 0;
        anchors[at].slug = slug.into();
    }

    /// `slug`'s key: its hash, or the next number free where another slug has that.
    fn key(&self, slug: &str, anchors: &[Anchor]) -> u64 {
        let mut key = content_hash(slug);
        while let Some((at, _)) = self.seen.get(&key)
            && *anchors[*at as usize].slug != *slug
        {
            key = key.wrapping_add(1);
        }
        key
    }
}

/// Wiki-style heading match: case-insensitive, whitespace collapsed.
pub fn heading_key(text: &str) -> String {
    key_chars(text).collect()
}

/// Whether `text`'s [`heading_key`] is `key`, without building it: a link is matched against every
/// heading of its note, and nearly all differ in their first characters (RLD-003).
pub fn has_key(text: &str, key: &str) -> bool {
    // a heading that begins with an ASCII letter or sign has it, lowercased, as its key's first byte
    if let (Some(t), Some(k)) = (text.bytes().next(), key.bytes().next())
        && t.is_ascii_graphic()
        && t.to_ascii_lowercase() != k
    {
        return false;
    }
    key_chars(text).eq(key.chars())
}

fn key_chars(text: &str) -> impl Iterator<Item = char> {
    (text.split_whitespace().enumerate()).flat_map(|(i, word)| {
        let space = (i > 0).then_some(' ');
        space
            .into_iter()
            .chain(word.chars().flat_map(char::to_lowercase))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn github_slugs() {
        assert_eq!(github("Hello, World!"), "hello-world");
        assert_eq!(
            github("P1 · Core document (~3k lines)"),
            "p1--core-document-3k-lines"
        );
        assert_eq!(
            github("ADR-07 · Syntax_highlighting"),
            "adr-07--syntax_highlighting"
        );
        assert_eq!(github("Ünïcödé Heading"), "ünïcödé-heading");
        assert_eq!(github("`code` in heading"), "code-in-heading");
        assert_eq!(github("ΣΊΣΥΦΟΣ İstanbul ǅ 9½"), "σίσυφοσ-i̇stanbul-ǆ-9½");
    }

    #[test]
    fn duplicates_get_suffixes() {
        let mut slugs = Slugger::default();
        let mut anchors = Vec::new();
        // the last reads as an earlier one's suffix
        for text in ["Notes", "Notes", "Notes", "Other", "Notes 1"] {
            anchors.push(Anchor {
                slug: github(text).into(),
                text: text.into(),
                kind: AnchorKind::Heading(1),
            });
            let at = anchors.len() - 1;
            slugs.tell_apart(&mut anchors, at);
        }
        let got: Vec<&str> = anchors.iter().map(|a| &*a.slug).collect();
        assert_eq!(got, ["notes", "notes-1", "notes-2", "other", "notes-1-1"]);
    }

    #[test]
    fn heading_keys_ignore_case_and_spacing() {
        assert_eq!(
            heading_key("  Known   Nondeterminism "),
            "known nondeterminism"
        );
        assert_eq!(heading_key(" \u{a0}\t"), "");
        assert_eq!(heading_key("İstanbul\u{3000}ΣΊΣΥΦΟΣ"), "i̇stanbul σίσυφοσ");
    }

    #[test]
    fn a_heading_has_its_own_key_only() {
        let texts = [
            "",
            " ",
            "a",
            "A ",
            "ab",
            "a b",
            " A  B",
            "a b c",
            "İ",
            "i̇",
            "Σ x",
            "σ\u{a0}X",
        ];
        for a in texts {
            for b in texts {
                let key = heading_key(b);
                assert_eq!(has_key(a, &key), heading_key(a) == key, "{a:?} {b:?}");
            }
        }
    }
}
