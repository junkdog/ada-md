//! Javadoc, a line at a time: a line's leading `*`, block tags (`@param name`, `@throws Type`, any `@word` at a line's
//! start), inline tags (`{@code …}` and `{@snippet …}` raw to the balanced `}`, `{@link Type#member(int) label}`, any
//! `{@word …}`), HTML's tags with their attributes, its comments and entities. What is open at a line's end goes on
//! ([`Scan::doc`]): a tag's text, an HTML tag, a quoted value. A `///` line (JEP 467) is Javadoc of its own with
//! Markdown's code spans, links and fences ([`Scan::doc_line`]).
//!
//! bat reads HTML's whole grammar here; ada reads what Javadoc holds. A `<` opens a tag only before what can be one:
//! `List<String>`, `Class<T>` and `a < b` are text.

use super::*;
use crate::prim::is_word;

// What is open in Javadoc's text ([`Scan::doc`]).
/// Nothing.
pub(super) const D_TEXT: u8 = 0;
/// `{@code …}`, [`Scan::braces`] deep.
const D_CODE: u8 = 1;
/// An inline tag's text, to its `}`; before its reference (`{@link` at a line's end).
const D_INLINE: u8 = 2;
const D_REF: u8 = 3;
/// An HTML tag, to its `>`; a quoted value in one.
const D_TAG: u8 = 4;
const D_DQ: u8 = 5;
const D_SQ: u8 = 6;
/// `<!-- … -->`.
const D_COMMENT: u8 = 7;

/// A tag's word's leaves by its name: the word's, its `@`'s.
fn block_tag(w: &[u8]) -> (u16, u16) {
    match w {
        b"param" => (TAG_PARAM, TAG_PARAM_AT),
        b"see" => (TAG_SEE, TAG_SEE_AT),
        b"throws" | b"exception" => (TAG_THROWS, TAG_THROWS_AT),
        _ => (TAG_DOC, TAG_DOC_AT),
    }
}

/// Where a run of a tag's name's bytes from `p` ends: letters, digits, `-`, `.`, `:` between them.
fn tag_end(b: &[u8], mut p: usize) -> usize {
    while p < b.len() && (b[p].is_ascii_alphanumeric() || matches!(b[p], b'-' | b'_')) {
        p += 1;
    }
    p
}

/// Where a reference from `p` ends (`Type`, `pkg.Type#member`, `#member(int, String)`): its name, and a parenthesized
/// signature right after it.
fn reference_end(b: &[u8], p: usize) -> usize {
    let mut e = p;
    while e < b.len() && (is_word(b, e) || matches!(b[e], b'$' | b'.' | b'#' | b'/')) {
        e += 1;
    }
    // a sentence's `.`
    while e > p && b[e - 1] == b'.' {
        e -= 1;
    }
    if e > p && b.get(e) == Some(&b'(') {
        let c = find_in(b, e, b.len(), *b")}");
        return if b.get(c) == Some(&b')') { c + 1 } else { c };
    }
    e
}

/// Where the name of an HTML tag at `q`, a `<`, starts and ends; `None` for a `<` that opens none: no letter after it,
/// or a type's arguments' (`List<String>`, `Class<T>`).
fn html_name(b: &[u8], q: usize) -> Option<(usize, usize)> {
    let close = b.get(q + 1) == Some(&b'/');
    let s = q + 1 + usize::from(close);
    let &c = b.get(s)?;
    if !c.is_ascii_alphabetic() {
        return None;
    }
    let mut e = tag_end(b, s);
    // a prefixed one: `<xsl:for-each>`
    if b.get(e) == Some(&b':') && b.get(e + 1).is_some_and(u8::is_ascii_alphabetic) {
        e = tag_end(b, e + 1);
    }
    if !matches!(b.get(e), None | Some(b'>' | b'/' | b' ' | b'\t')) {
        return None;
    }
    let generic = c.is_ascii_uppercase()
        && !close
        && (b[s + 1..e].iter().any(u8::is_ascii_lowercase)
            || e == s + 1 && q > 0 && is_word(b, q - 1));
    (!generic).then_some((s, e))
}

impl<K: Sink> Scan<'_, '_, K> {
    /// `/**` at `p`: Javadoc's start, its first line's rest read.
    pub(super) fn javadoc_open(&mut self, p: usize) -> usize {
        self.put(p, p + 3, JD_BEGIN);
        self.doc = D_TEXT;
        self.inline = 0;
        self.javadoc_text(p + 3, true, false)
    }

    /// A line of Javadoc begun on an earlier one: its leading `*`, a block tag, its text.
    pub(super) fn javadoc(&mut self, p: usize) -> usize {
        let b = self.b;
        let q = indent(b);
        let mut s = p;
        if b.get(q) == Some(&b'*') && b.get(q + 1) != Some(&b'/') {
            self.put_hot(p, q, W_JD);
            self.put_hot(q, q + 1, W_JD | JD_STAR);
            s = q + 1;
        }
        self.javadoc_text(s, true, false)
    }

    /// Javadoc's text from `p`, at a line's start where `lead`, to its `*/` or the line's end; Markdown's where `md`,
    /// which no `*/` ends.
    fn javadoc_text(&mut self, mut p: usize, lead: bool, md: bool) -> usize {
        let b = self.b;
        let n = b.len();
        self.mode = M_DOC;
        if SOL {
            let mut q = p;
            loop {
                q = find_in(b, q, n, *b"*");
                if q >= n || b.get(q + 1) == Some(&b'/') {
                    break;
                }
                q += 1;
            }
            self.put_hot(p, q.min(n), W_JD);
            if q < n {
                self.put(q, q + 2, JD_END);
                self.mode = M_CODE;
                return q + 2;
            }
            return n;
        }
        if lead {
            let q = blanks(b, p);
            if b.get(q) == Some(&b'@')
                && b.get(q + 1).is_some_and(u8::is_ascii_alphabetic)
                && self.doc != D_CODE
            {
                self.put(p, q, W_JD);
                p = self.block_tag(q);
            }
        }
        // the text not written yet starts here
        let mut at = p;
        loop {
            if self.doc != D_TEXT {
                self.put(at, p, W_JD);
                let e = self.doc_open(p, md);
                if e >= n || self.mode != M_DOC {
                    return e;
                }
                if self.doc != D_TEXT {
                    // a tag opened in a tag's text
                    (p, at) = (e, e);
                    continue;
                }
                (p, at) = (e, e);
            }
            let q = if md {
                find_in(b, p, n, *b"{<&`[")
            } else {
                find_in(b, p, n, *b"{<&*")
            };
            if q >= n {
                self.put_hot(at, n, W_JD);
                return n;
            }
            match b[q] {
                b'*' => {
                    if b.get(q + 1) == Some(&b'/') {
                        self.put(at, q, W_JD);
                        return self.doc_end(q);
                    }
                    p = q + 1;
                }
                b'`' | b'[' => match self.markdown(q) {
                    Some((s, e, kind)) => {
                        self.put(at, s, W_JD);
                        self.put(s, e, W_JD | kind);
                        (p, at) = (e, e);
                    }
                    None => p = q + 1,
                },
                c => {
                    self.put(at, q, W_JD);
                    at = q;
                    match self.doc_token(q, c) {
                        Some(e) => (p, at) = (e, e),
                        None => p = q + 1,
                    }
                }
            }
        }
    }

    /// Javadoc's `*/` at `q`.
    fn doc_end(&mut self, q: usize) -> usize {
        self.put(q, q + 2, JD_END);
        self.mode = M_CODE;
        self.doc = D_TEXT;
        self.inline = 0;
        q + 2
    }

    /// A block tag at `q`, an `@` first on its line: its word, a parameter's name or a reference after it. It ends what
    /// was open but code.
    #[inline(never)]
    fn block_tag(&mut self, q: usize) -> usize {
        let b = self.b;
        self.doc = D_TEXT;
        self.inline = 0;
        let e = tag_end(b, q + 1);
        let word = &b[q + 1..e];
        let (leaf, at) = block_tag(word);
        self.put(q, q + 1, W_JD | at);
        self.put(q + 1, e, W_JD | leaf);
        let s = blanks(b, e);
        let (f, kind) = match word {
            b"param" => {
                let mut f = s;
                while f < b.len()
                    && ACT[usize::from(b[f])] != A_SPACE
                    && !crate::has_at(b, f, b"*/")
                {
                    f += 1;
                }
                (f, JD_PARAM)
            }
            b"see" | b"throws" | b"exception" | b"uses" | b"provides" => {
                (reference_end(b, s), LINK)
            }
            _ => return e,
        };
        self.put(e, s, W_JD);
        self.put(s, f, W_JD | kind);
        f
    }

    /// An inline tag, an HTML tag, comment or entity at `q` (`c`: `{`, `<`, `&`): where it ends, or where what it opened
    /// starts ([`Scan::doc`]); `None` for text.
    #[inline(never)]
    fn doc_token(&mut self, q: usize, c: u8) -> Option<usize> {
        let b = self.b;
        match c {
            b'{' => {
                if b.get(q + 1) != Some(&b'@') || !b.get(q + 2)?.is_ascii_alphabetic() {
                    return None;
                }
                let e = tag_end(b, q + 2);
                let (leaf, at, open) = match &b[q + 2..e] {
                    b"code" | b"literal" | b"snippet" => (TAG_CODE, TAG_CODE_AT, D_CODE),
                    b"link" | b"linkplain" => (TAG_LINK, TAG_LINK_AT, D_REF),
                    b"value" => (TAG_VALUE, TAG_VALUE_AT, D_REF),
                    _ => (TAG_DOC, TAG_DOC_AT, D_INLINE),
                };
                self.put(q, q + 1, W_JD | INLINE_BEGIN);
                self.put(q + 1, q + 2, W_JD | at);
                self.put(q + 2, e, W_JD | leaf);
                if open == D_CODE {
                    self.braces = 0;
                } else {
                    self.inline = self.inline.saturating_add(1);
                }
                self.doc = open;
                Some(e)
            }
            b'<' => {
                if crate::has_at(b, q, b"<!--") {
                    self.put(q, q + 4, W_HCOMMENT | HCOMMENT_BEGIN);
                    self.doc = D_COMMENT;
                    return Some(q + 4);
                }
                let (s, e) = html_name(b, q)?;
                self.put(q, s, W_JD | TAG_OPEN);
                self.put(s, e, W_JD | NAME);
                if b.get(e) == Some(&b'>') {
                    self.put(e, e + 1, W_JD | TAG_CLOSE);
                    return Some(e + 1);
                }
                self.doc = D_TAG;
                Some(e)
            }
            _ => {
                let s = q + 1 + usize::from(b.get(q + 1) == Some(&b'#'));
                let mut e = s;
                while e < b.len() && b[e].is_ascii_alphanumeric() {
                    e += 1;
                }
                if e == s || b.get(e) != Some(&b';') {
                    return None;
                }
                self.put(q, e + 1, W_JD | ENTITY);
                Some(e + 1)
            }
        }
    }

    /// What is open in Javadoc's text ([`Scan::doc`]) from `p`: where it closes or something opens in it, the text's end,
    /// or the line's.
    #[inline(never)]
    fn doc_open(&mut self, p: usize, md: bool) -> usize {
        let b = self.b;
        let n = b.len();
        match self.doc {
            D_CODE => {
                let s = blanks(b, p);
                self.put(p, s, W_JD);
                let mut q = s;
                loop {
                    q = find_in(b, q, n, *b"{}*");
                    if q >= n {
                        self.put(s, n, W_JD | RAW);
                        return n;
                    }
                    match b[q] {
                        b'{' => self.braces = self.braces.saturating_add(1),
                        b'}' if self.braces == 0 => {
                            self.put(s, q, W_JD | RAW);
                            self.put(q, q + 1, W_JD | INLINE_END);
                            self.doc = if self.inline > 0 { D_INLINE } else { D_TEXT };
                            return q + 1;
                        }
                        b'}' => self.braces -= 1,
                        _ if !md && b.get(q + 1) == Some(&b'/') => {
                            self.put(s, q, W_JD | RAW);
                            return self.doc_end(q);
                        }
                        _ => {}
                    }
                    q += 1;
                }
            }
            D_REF => {
                let s = blanks(b, p);
                self.put(p, s, W_JD);
                if s < n {
                    self.doc = D_INLINE;
                    let e = reference_end(b, s);
                    self.put(s, e, W_JD | LINK);
                    return e;
                }
                n
            }
            D_INLINE => {
                let mut at = p;
                let mut q = p;
                loop {
                    q = find_in(b, q, n, *b"{}<&*");
                    if q >= n {
                        self.put(at, n, W_JD);
                        return n;
                    }
                    self.put(at, q, W_JD);
                    at = q;
                    match b[q] {
                        b'}' => {
                            self.put(q, q + 1, W_JD | INLINE_END);
                            self.inline = self.inline.saturating_sub(1);
                            if self.inline == 0 {
                                self.doc = D_TEXT;
                            }
                            return q + 1;
                        }
                        b'*' if !md && b.get(q + 1) == Some(&b'/') => return self.doc_end(q),
                        b'*' => q += 1,
                        c => match self.doc_token(q, c) {
                            Some(e) if self.doc != D_INLINE => return e,
                            Some(e) => (q, at) = (e, e),
                            None => q += 1,
                        },
                    }
                }
            }
            D_COMMENT => {
                let mut q = p;
                loop {
                    q = find_in(b, q, n, *b"-*");
                    if q >= n {
                        self.put(p, n, W_HCOMMENT);
                        return n;
                    }
                    if crate::has_at(b, q, b"-->") {
                        self.put(p, q, W_HCOMMENT);
                        self.put(q, q + 3, W_HCOMMENT | HCOMMENT_END);
                        self.text_again();
                        return q + 3;
                    }
                    if !md && crate::has_at(b, q, b"*/") {
                        self.put(p, q, W_HCOMMENT);
                        return self.doc_end(q);
                    }
                    q += 1;
                }
            }
            _ => self.html_tag(p, md),
        }
    }

    /// After an HTML tag or comment: the text it stands in again.
    fn text_again(&mut self) {
        self.doc = if self.inline > 0 { D_INLINE } else { D_TEXT };
    }

    /// An HTML tag's attributes from `p`, or a quoted value's rest, to its `>`, a `<`, Javadoc's end or the line's.
    fn html_tag(&mut self, mut p: usize, md: bool) -> usize {
        let b = self.b;
        let n = b.len();
        while p < n {
            if self.doc != D_TAG {
                let (quote, kind) = if self.doc == D_DQ {
                    (b'"', W_DQ)
                } else {
                    (b'\'', W_SQ)
                };
                let q = find_in(b, p, n, [quote, b'*']);
                self.put(p, q.min(n), kind);
                if q >= n {
                    return n;
                }
                if b[q] == quote {
                    self.put(q, q + 1, kind | STR_END);
                    self.doc = D_TAG;
                } else if !md && b.get(q + 1) == Some(&b'/') {
                    return self.doc_end(q);
                } else {
                    self.put(q, q + 1, kind);
                }
                p = q + 1;
                continue;
            }
            match b[p] {
                b'>' => {
                    self.put(p, p + 1, W_JD | TAG_CLOSE);
                    self.text_again();
                    return p + 1;
                }
                b'/' if b.get(p + 1) == Some(&b'>') => {
                    self.put(p, p + 2, W_JD | TAG_CLOSE);
                    self.text_again();
                    return p + 2;
                }
                b'*' if !md && b.get(p + 1) == Some(&b'/') => return self.doc_end(p),
                // no tag after all, or one left open
                b'<' => {
                    self.text_again();
                    return p;
                }
                b'=' => {
                    self.put(p, p + 1, W_JD | KEY_VALUE);
                    p += 1;
                    let q = blanks(b, p);
                    self.put(p, q, W_JD);
                    p = q;
                    match b.get(p) {
                        None | Some(b'>') => {}
                        Some(&c @ (b'"' | b'\'')) => {
                            let (doc, kind) = if c == b'"' {
                                (D_DQ, W_DQ)
                            } else {
                                (D_SQ, W_SQ)
                            };
                            self.put(p, p + 1, kind | STR_BEGIN);
                            self.doc = doc;
                            p += 1;
                        }
                        Some(_) => {
                            let mut q = p;
                            while q < n
                                && !matches!(b[q], b' ' | b'\t' | b'>' | b'<')
                                && !(b[q] == b'*' && b.get(q + 1) == Some(&b'/'))
                            {
                                q += 1;
                            }
                            self.put(p, q, W_UNQ);
                            p = q;
                        }
                    }
                }
                // a value whose `=` ended the line before
                c @ (b'"' | b'\'') => {
                    let (doc, kind) = if c == b'"' {
                        (D_DQ, W_DQ)
                    } else {
                        (D_SQ, W_SQ)
                    };
                    self.put(p, p + 1, kind | STR_BEGIN);
                    self.doc = doc;
                    p += 1;
                }
                c if c.is_ascii_alphabetic() => {
                    let e = tag_end(b, p);
                    self.put(p, e, W_ATTR);
                    p = e;
                }
                c => {
                    let e = (p + char_len(c)).min(n);
                    self.put(p, e, W_JD);
                    p = e;
                }
            }
        }
        n
    }

    /// A Markdown doc comment's line (JEP 467) at `p`, its `///`: Javadoc's text, which ends with the line. A fence's
    /// lines are code, the fence kept from one to the next.
    #[cold]
    #[inline(never)]
    pub(super) fn doc_line(&mut self, p: usize) {
        let b = self.b;
        let text = p + 3;
        self.put(p, text, JD_BEGIN);
        let q = blanks(b, text);
        let ticks = crate::has_at(b, q, b"```");
        if ticks || self.fence {
            self.fence ^= ticks;
            self.put(text, b.len(), W_JD | RAW);
            return;
        }
        (self.doc, self.inline) = (D_TEXT, 0);
        let e = self.javadoc_text(text, true, true);
        debug_assert!(e >= b.len());
        (self.doc, self.inline, self.braces) = (D_TEXT, 0, 0);
        self.mode = M_CODE;
    }

    /// Markdown's own at `q` in a `///` line: a code span closed on the line, a link to a class or a member (`[List]`,
    /// `[the text][String#length()]`); where it starts and ends, and its leaf.
    fn markdown(&self, q: usize) -> Option<(usize, usize, u16)> {
        let b = self.b;
        let ticks = |mut i: usize| {
            while b.get(i) == Some(&b'`') {
                i += 1;
            }
            i
        };
        if b[q] == b'`' {
            let open = ticks(q);
            let mut i = open;
            loop {
                i = find_in(b, i, b.len(), *b"`");
                if i >= b.len() {
                    return None;
                }
                let e = ticks(i);
                if e - i == open - q {
                    return Some((q, e, RAW));
                }
                i = e;
            }
        }
        if q > 0 && is_word(b, q - 1) {
            return None;
        }
        let e = reference_end(b, q + 1);
        (e > q + 1 && b.get(e) == Some(&b']')).then_some((q + 1, e, LINK))
    }
}
