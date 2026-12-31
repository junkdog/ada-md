//! Names and words: what a name is by where it stands ([`Scan::head`], [`Scan::prev`]), the keywords, annotations, and
//! the lines of a file's head (`package`, `import`, a module's).

use super::words::{self, *};
use super::*;
use crate::prim::{is_word_starting, wide_char, wide_word_end};

/// Whether a name's character past ASCII is at `p`.
pub(super) fn wide_start(b: &[u8], p: usize) -> bool {
    is_word_starting(b, p)
}

/// Whether a name starts at `p`.
#[inline(always)]
fn starts(b: &[u8], p: usize) -> bool {
    match b.get(p) {
        Some(&c) => match ACT[usize::from(c)] {
            A_NAME => true,
            A_WIDE => wide_start(b, p),
            _ => false,
        },
        None => false,
    }
}

/// Where the name at `p` ends.
#[inline(always)]
pub(super) fn name_end(b: &[u8], p: usize) -> usize {
    let first = if b[p] < 0x80 {
        1
    } else {
        char_len(b[p]).min(b.len() - p)
    };
    let mut e = name_run(b, p + first);
    if e < b.len() && (b[e] == b'$' || b[e] >= 0x80) {
        e = rare_end(b, e);
    }
    e
}

/// [`name_end`] on from a `$` or a byte past ASCII.
#[cold]
#[inline(never)]
fn rare_end(b: &[u8], mut e: usize) -> usize {
    loop {
        if b.get(e) == Some(&b'$') {
            e = name_run(b, e + 1);
        } else if b.get(e).is_some_and(|&c| c >= 0x80) {
            let r = wide_word_end(b, e);
            if r == e {
                return e;
            }
            e = r;
        } else {
            return e;
        }
    }
}

/// Whether the name `b[p..e]` is a type's by its case: a capital first, past any `_`.
#[inline(always)]
fn upper(b: &[u8], p: usize) -> bool {
    let c = b[p];
    c.is_ascii_uppercase() || c >= 0x80 && wide_char(b, p).is_some_and(char::is_uppercase)
}

/// Whether the name `b[p..e]` is a constant's: capitals, digits and `_`, two of them at least, a capital among them.
#[inline(always)]
fn capitals(b: &[u8], p: usize, e: usize) -> bool {
    // most types' second letter tells
    if e - p < 2 || b[p + 1].is_ascii_lowercase() {
        return false;
    }
    let mut any = false;
    for &c in &b[p..e] {
        if c.is_ascii_lowercase() || c >= 0x80 || c == b'$' {
            return false;
        }
        any |= c.is_ascii_uppercase();
    }
    any
}

/// Whether `w` is the word at `p`.
fn word_at(b: &[u8], p: usize, w: &[u8]) -> bool {
    crate::has_at(b, p, w)
        && !starts(b, p + w.len())
        && !b.get(p + w.len()).is_some_and(u8::is_ascii_digit)
}

/// The byte after the blanks at `p`, 0 at the line's end.
#[inline(always)]
fn after(b: &[u8], p: usize) -> u8 {
    b.get(blanks(b, p)).copied().unwrap_or(0)
}

impl<K: Sink> Scan<'_, '_, K> {
    /// A name at `p`: a word, or a name by where it stands.
    #[inline(always)]
    pub(super) fn name(&mut self, p: usize) -> usize {
        let b = self.b;
        let e = name_end(b, p);
        let w = words::info(&b[p..e]);
        if SOL {
            return self.sol_name(p, e, w);
        }
        if self.head != H_CODE
            && let Some(r) = self.head_name(p, e, w)
        {
            return r;
        }
        if w != 0 {
            let act = words::action(w);
            if act < W_SPECIAL && self.prev != P_DOT {
                if act == P_MOD && self.in_frame(FB_MEMBERS) {
                    // a member's after a value whose `;` is missing
                    self.head = H_MEMBER;
                }
                self.put_hot(p, e, words::leaf(w));
                self.prev = act;
                return e;
            }
            if let Some(r) = self.special(p, e, w) {
                return r;
            }
        }
        if b[p].is_ascii_lowercase() {
            return self.lower_name(p, e);
        }
        self.upper_name(p, e)
    }

    /// The floor probe's name: a word's leaf, a call, a constant, a type.
    #[inline(always)]
    fn sol_name(&mut self, p: usize, e: usize, w: u16) -> usize {
        let b = self.b;
        let kind = if w != 0 {
            words::leaf(w)
        } else if b.get(e) == Some(&b'(') {
            FUNCTION_CALL
        } else if b[p].is_ascii_lowercase() {
            self.prev = P_NAME;
            return e;
        } else if capitals(b, p, e) {
            CONSTANT
        } else {
            CLASS
        };
        self.token(p, e - p, kind, P_NAME)
    }

    /// A name of code whose first letter is small: a call's, a lambda's parameter's, a package's where a type follows
    /// its path; else plain.
    #[inline(always)]
    fn lower_name(&mut self, p: usize, e: usize) -> usize {
        let b = self.b;
        match b.get(e) {
            Some(b'(') => return self.call(p, e),
            Some(b'.') => {
                if self.prev != P_DOT {
                    self.path = p;
                    self.path_mark = self.k.mark(self.out);
                }
            }
            Some(b' ') if matches!(b.get(e + 1), Some(b'-' | b'(' | b' ')) => {
                let q = blanks(b, e);
                if let Some(r) = self.spaced(p, e, q) {
                    return r;
                }
            }
            Some(b'-') if b.get(e + 1) == Some(&b'>') => {
                return self.token(p, e - p, PARAMETER, P_NAME);
            }
            _ => {}
        }
        self.plain(p, e)
    }

    /// A plain name: nothing written but in an annotation.
    #[inline(always)]
    fn plain(&mut self, p: usize, e: usize) -> usize {
        if self.meta != 0 {
            self.put(p, e, PLAIN);
        }
        self.prev = P_NAME;
        e
    }

    /// A name `b[p..e]` before blanks to `q`: a call's or a lambda's parameter's.
    #[inline(never)]
    fn spaced(&mut self, p: usize, e: usize, q: usize) -> Option<usize> {
        match self.b.get(q) {
            Some(b'(') => Some(self.call(p, e)),
            Some(b'-') if self.b.get(q + 1) == Some(&b'>') => {
                Some(self.token(p, e - p, PARAMETER, P_NAME))
            }
            _ => None,
        }
    }

    /// A name before `(`: a call's, or a method's declared where a type stands before it.
    #[inline(always)]
    fn call(&mut self, p: usize, e: usize) -> usize {
        if matches!(self.prev, P_TYPE | P_MOD) && self.top() == 0 {
            // a file's method without a class, a class's part
            let kind = if self.prev == P_TYPE {
                ENTITY_FUNCTION
            } else if upper(self.b, p) {
                ENTITY_CTOR
            } else {
                FUNCTION_CALL
            };
            let prev = if kind == FUNCTION_CALL {
                P_NAME
            } else {
                P_METHOD
            };
            return self.token(p, e - p, kind, prev);
        }
        self.callee = p;
        self.token(p, e - p, FUNCTION_CALL, P_CALL)
    }

    /// A name of code whose first letter isn't small: a type's, a constant's, a call's.
    #[inline(always)]
    fn upper_name(&mut self, p: usize, e: usize) -> usize {
        let b = self.b;
        match b.get(e) {
            Some(b'(') => return self.call(p, e),
            Some(b' ' | b'-') if matches!(b.get(e + 1), Some(b'-' | b'(' | b'>')) => {
                let q = blanks(b, e);
                if let Some(r) = self.spaced(p, e, q) {
                    return r;
                }
            }
            _ => {}
        }
        // one letter is a type's (`T`), but a member's (`Direction.N`)
        if capitals(b, p, e) || e == p + 1 && self.prev == P_DOT && b[p].is_ascii_uppercase() {
            if !self.type_follows(e) {
                return self.token(p, e - p, CONSTANT, P_NAME);
            }
        } else if !upper(b, p) {
            // `_x`, `$x`
            if b.get(e) == Some(&b'.') && self.prev != P_DOT {
                self.path = p;
                self.path_mark = self.k.mark(self.out);
            }
            return self.plain(p, e);
        }
        if self.prev == P_DOT && self.path != NONE {
            self.package_path(p);
        }
        // a value's name before a `<`: of one letter (`N<3`), or with a blank between (`Radius < x`)
        let value = match b.get(e) {
            Some(b'<') => e == p + 1 && !self.in_frame(FB_TYPE) && !targs_end(b, e),
            Some(b' ') => {
                b.get(e + 1) == Some(&b'<') && !self.in_frame(FB_TYPE) && !targs_end(b, e + 1)
            }
            _ => false,
        };
        self.token(p, e - p, CLASS, if value { P_NAME } else { P_TYPE })
    }

    /// Whether a name in capitals that ends at `e` is a type's (`DTO dto`, `List<DTO>`, `DTO<A>`, `DTO[]`, `DTO::new`) by
    /// what stands around it.
    #[inline(always)]
    fn type_follows(&self, e: usize) -> bool {
        let b = self.b;
        match b.get(e) {
            Some(b' ') => {
                let q = blanks(b, e);
                starts(b, q) && !word_at(b, q, b"instanceof")
                    || b.get(q) == Some(&b'<') && targs_end(b, q)
            }
            Some(b'<') => targs_end(b, e),
            Some(b'[') => b.get(e + 1) == Some(&b']'),
            Some(b':') => b.get(e + 1) == Some(&b':'),
            Some(b'>' | b',') => self.in_frame(FB_TYPE),
            _ => false,
        }
    }

    /// The path before the type's name at `p` (`java.util.List`) written again as a package's, if it is one: names with
    /// a small letter first and `.`s, from [`Scan::path`].
    #[inline(never)]
    fn package_path(&mut self, p: usize) {
        let b = self.b;
        let s = std::mem::replace(&mut self.path, NONE);
        let mut q = s;
        while q < p {
            if !starts(b, q) || upper(b, q) {
                return;
            }
            q = name_end(b, q);
            if b.get(q) != Some(&b'.') {
                return;
            }
            q += 1;
        }
        self.k.undo(self.out, self.path_mark);
        q = s;
        while q < p {
            let e = name_end(b, q);
            self.put(q, e, PACKAGE);
            self.put(e, e + 1, DOT);
            q = e + 1;
        }
    }

    /// A word of code that needs more than its leaf (`w` its info), or one after a `.`; `None` for a name.
    #[inline(never)]
    fn special(&mut self, p: usize, e: usize, w: u16) -> Option<usize> {
        let b = self.b;
        let act = words::action(w);
        let leaf = words::leaf(w);
        if self.prev == P_DOT {
            // `Foo.class`, `Foo.this`; a member's name else
            return match act {
                W_CLASS | W_SUPER => Some(self.token(p, e - p, VAR_LANGUAGE, P_NAME)),
                W_NEW => self.special_new(p, e),
                W_TYPE if b.get(e) != Some(&b'(') => {
                    if self.path != NONE {
                        self.package_path(p);
                    }
                    Some(self.token(p, e - p, CLASS, P_TYPE))
                }
                W_TYPE => None,
                _ if leaf == VAR_LANGUAGE => Some(self.token(p, e - p, VAR_LANGUAGE, P_NAME)),
                _ if words::reserved(w) => Some(self.token(p, e - p, leaf, P_NAME)),
                _ => None,
            };
        }
        let (kind, prev) = match act {
            W_CLASS | W_ENUM => {
                self.head = H_ENTITY;
                self.is_enum = act == W_ENUM;
                (leaf, P_MOD)
            }
            W_NEW => return self.special_new(p, e),
            W_CASE => {
                (self.head, self.outer) = (H_LABEL, H_LABEL);
                (leaf, P_OP)
            }
            // a switch's, or a member's in a part of a type
            W_DEFAULT if self.depth == 0 && !matches!(after(b, e), 0 | b':' | b'-') => {
                (leaf, P_MOD)
            }
            W_DEFAULT => (DEFAULT_KW, P_NAME),
            W_INSTANCEOF => {
                self.head = H_INSTANCEOF;
                (leaf, P_OP)
            }
            W_ASSERT => {
                (self.head, self.outer) = (H_ASSERT, H_ASSERT);
                (leaf, P_OP)
            }
            W_SUPER if self.in_frame(FB_TYPE) => (SUPER_KW, P_OP),
            W_SUPER => (leaf, P_NAME),
            W_EXTENDS | W_IMPLEMENTS | W_THROWS => (leaf, P_OP),
            W_PACKAGE | W_IMPORT => return Some(self.import(p, e, act == W_PACKAGE)),
            W_SYNCHRONIZED => (leaf, if after(b, e) == b'(' { P_COND } else { P_MOD }),
            W_VAR if starts(b, blanks(b, e)) || matches!(after(b, e), 0 | b'/') => (leaf, P_TYPE),
            W_TYPE if b.get(e) != Some(&b'(') => (leaf, P_TYPE),
            W_SOFT.. => return self.soft(p, e, act),
            _ => return None,
        };
        Some(self.token(p, e - p, kind, prev))
    }

    fn special_new(&mut self, p: usize, e: usize) -> Option<usize> {
        self.head = H_NEW;
        Some(self.token(p, e - p, NEW, P_OP))
    }

    /// A word that is a keyword only where Java reads it as one, else `None`: a type's declaration's (`record`, `sealed`,
    /// `non-sealed`), a switch's `yield`, a module's.
    #[cold]
    #[inline(never)]
    fn soft(&mut self, p: usize, e: usize, act: u8) -> Option<usize> {
        let b = self.b;
        let q = blanks(b, e);
        let fresh = matches!(self.prev, P_START | P_MOD | P_VALUE);
        match act {
            W_RECORD if fresh && record_at(b, q) => {
                self.head = H_ENTITY;
                self.is_enum = false;
                Some(self.token(p, e - p, STORAGE_TYPE, P_MOD))
            }
            W_SEALED | W_NON if fresh => {
                let e = if act == W_SEALED {
                    e
                } else if crate::has_at(b, e, b"-sealed") && !starts(b, e + 7) {
                    e + 7
                } else {
                    return None;
                };
                let q = blanks(b, e);
                let declares = match b.get(q) {
                    None | Some(b'@' | b'/') => true,
                    _ => {
                        starts(b, q) && {
                            let w = words::info(&b[q..name_end(b, q)]);
                            words::leaf(w) == MODIFIER && w != 0
                                || matches!(words::action(w), W_CLASS)
                        }
                    }
                };
                declares.then(|| self.token(p, e - p, MODIFIER, P_MOD))
            }
            W_YIELD if matches!(self.prev, P_START | P_OP | P_ARROW | P_VALUE) => {
                // where a statement starts, a value next
                let last = crate::trim_end(b, 0, p).checked_sub(1).map(|i| b[i]);
                let starts_one = matches!(
                    last,
                    None | Some(b'{' | b'}' | b';' | b')' | b':' | b'>' | b'/')
                );
                let value = match b.get(q) {
                    None => true,
                    // `yield()`, `Thread`'s from within one
                    Some(b'(') => after(b, q + 1) != b')',
                    // `yield++`, `yield -= 1`; `yield -1`
                    Some(&c @ (b'+' | b'-')) => {
                        q > e
                            && !matches!(b.get(q + 1), Some(b' ' | b'='))
                            && b.get(q + 1) != Some(&c)
                    }
                    Some(b'"' | b'\'' | b'!' | b'~' | b'@' | b'0'..=b'9') => true,
                    Some(_) => starts(b, q),
                };
                (starts_one && value && !self.in_frame(FB_PAREN | FB_MEMBERS))
                    .then(|| self.token(p, e - p, YIELD_KW, P_OP))
            }
            W_MODULE | W_OPEN if self.depth == 0 && fresh && starts(b, q) => {
                if act == W_OPEN {
                    return word_at(b, q, b"module").then(|| self.token(p, e - p, MODIFIER, P_MOD));
                }
                // `module a.b {`
                let mut r = q;
                while starts(b, r) {
                    r = name_end(b, r);
                    r += usize::from(b.get(r) == Some(&b'.'));
                }
                matches!(after(b, r), 0 | b'{' | b'/').then(|| {
                    self.head = H_MODULE;
                    self.token(p, e - p, STORAGE_TYPE, P_MOD)
                })
            }
            _ => None,
        }
    }

    /// A name where [`Scan::head`] says what it is; `None` for one that code's reading takes.
    #[inline(never)]
    fn head_name(&mut self, p: usize, e: usize, w: u16) -> Option<usize> {
        let b = self.b;
        match self.top() {
            F_TARGS | F_TNEW | F_TCALL => return self.argument_name(p, e, w),
            // a parameter's name; its bounds
            F_TPARAMS if matches!(self.prev, P_MOD | P_START) => {
                return Some(self.token(p, e - p, TYPE_PARAMETER, P_NAME));
            }
            F_TPARAMS => return self.argument_name(p, e, w),
            _ => {}
        }
        let act = words::action(w);
        match self.head {
            H_MEMBER | H_DECL | H_FIELD => self.member(p, e, w),
            H_PARAM | H_PNAME => self.parameter(p, e, w),
            H_SIG => match act {
                W_THROWS => {
                    self.head = H_THROWS;
                    Some(self.token(p, e - p, THROWS_KW, P_OP))
                }
                W_DEFAULT => {
                    self.token(p, e - p, DEFAULT_DECL, P_OP);
                    self.note_head = HEAD[usize::from(self.top())];
                    self.push(F_DEFAULT);
                    self.note = self.depth;
                    self.meta = ANNOT;
                    (self.head, self.outer) = (H_ANNOT, H_ANNOT);
                    Some(e)
                }
                _ => self.again(p, e, w),
            },
            H_THROWS | H_PERMITS => {
                if words::reserved(w) {
                    return self.again(p, e, w);
                }
                Some(self.type_name(p, e, PACKAGE, CLASS))
            }
            H_ENTITY | H_HEAD | H_BASE => self.header(p, e, w),
            H_ENUM => {
                if self.prev == P_CONSTANT || words::reserved(w) && !matches!(act, P_NAME) {
                    // a member where a constant should be (`enum E { int x; }`)
                    self.set_top(F_CLASS);
                    self.head = H_MEMBER;
                    return self.member(p, e, w);
                }
                Some(self.token(p, e - p, ENUM_NAME, P_CONSTANT))
            }
            H_NEW => {
                if words::leaf(w) == PRIMITIVE && w != 0 {
                    self.head = self.outer;
                    return Some(self.token(p, e - p, PRIMITIVE, P_NEWTYPE));
                }
                if b.get(e) == Some(&b'.') {
                    return Some(self.type_name(p, e, PACKAGE, CLASS));
                }
                self.head = self.outer;
                Some(self.token(p, e - p, CLASS, P_NEWTYPE))
            }
            H_INSTANCEOF => {
                if w != 0 && !matches!(act, W_TYPE | W_SOFT..) {
                    // `final`; a primitive
                    let kind = words::leaf(w);
                    if kind != MODIFIER {
                        self.head = self.outer;
                    }
                    return Some(self.token(
                        p,
                        e - p,
                        kind,
                        if kind == PRIMITIVE { P_TYPE } else { P_OP },
                    ));
                }
                if b.get(e) == Some(&b'.') {
                    return Some(self.type_name(p, e, PACKAGE, CLASS));
                }
                self.head = self.outer;
                let pattern = after(b, e) == b'(';
                Some(self.token(p, e - p, CLASS, if pattern { P_PATTERN } else { P_TYPE }))
            }
            H_LABEL => self.label(p, e, w),
            H_GUARD => {
                // the guard's last name before the arrow, no lambda's parameter
                let q = blanks(b, e);
                if w == 0 && b.get(q) == Some(&b'-') && b.get(q + 1) == Some(&b'>') {
                    if capitals(b, p, e) {
                        return Some(self.token(p, e - p, CONSTANT, P_NAME));
                    }
                    return Some(self.plain(p, e));
                }
                None
            }
            H_REF => {
                self.head = self.outer;
                Some(self.token(p, e - p, FUNCTION_REF, P_NAME))
            }
            H_ANNOT => self.annotation_name(p, e, w),
            H_MODULE | H_DIRECTIVE | H_MPACKAGE | H_MNAME | H_MTYPE => Some(self.module_name(p, e)),
            _ => None,
        }
    }

    /// A name read again as one of the frame it stands in: what was expected didn't come.
    #[cold]
    fn again(&mut self, p: usize, e: usize, w: u16) -> Option<usize> {
        self.head = HEAD[usize::from(self.top())];
        self.prev = P_START;
        if self.head == H_CODE {
            None
        } else {
            self.head_name(p, e, w)
        }
    }

    /// A type's name in a path or alone, `b[p..e]`: `pkg` where a small first letter stands before a `.`, else `kind`.
    #[inline(always)]
    fn type_name(&mut self, p: usize, e: usize, pkg: u16, kind: u16) -> usize {
        let b = self.b;
        let package = b.get(e) == Some(&b'.') && b.get(e + 1) != Some(&b'.') && !upper(b, p);
        self.token(p, e - p, if package { pkg } else { kind }, P_TYPE)
    }

    /// A name in a type's arguments, or a type parameter's bounds.
    fn argument_name(&mut self, p: usize, e: usize, w: u16) -> Option<usize> {
        if w != 0 {
            let (kind, prev) = match words::action(w) {
                W_EXTENDS => (EXTENDS_KW, P_OP),
                W_SUPER => (SUPER_KW, P_OP),
                P_TYPE => (words::leaf(w), P_TYPE),
                _ => (CLASS, P_TYPE),
            };
            return Some(self.token(p, e - p, kind, prev));
        }
        Some(self.type_name(p, e, PACKAGE, CLASS))
    }

    /// A name in a class's body: a modifier, a member's type, the name it declares.
    fn member(&mut self, p: usize, e: usize, w: u16) -> Option<usize> {
        let b = self.b;
        let act = words::action(w);
        if self.prev == P_DOT {
            // the type's path goes on
            if upper(b, p) || b.get(e) != Some(&b'.') {
                self.head = H_DECL;
            }
            return Some(self.type_name(p, e, PACKAGE, CLASS));
        }
        if words::reserved(w) || act == W_VAR && self.head != H_DECL {
            let (kind, prev, head) = match act {
                P_MOD | W_DEFAULT | W_SYNCHRONIZED => (MODIFIER, P_MOD, H_MEMBER),
                P_TYPE | W_VAR => (words::leaf(w), P_TYPE, H_DECL),
                W_CLASS | W_ENUM => {
                    self.is_enum = act == W_ENUM;
                    (STORAGE_TYPE, P_MOD, H_ENTITY)
                }
                // no member's: code out of place
                _ => {
                    self.head = H_CODE;
                    return None;
                }
            };
            self.head = head;
            return Some(self.token(p, e - p, kind, prev));
        }
        let next = after(b, e);
        if self.head == H_DECL {
            if next == b'(' {
                return Some(self.token(p, e - p, ENTITY_FUNCTION, P_METHOD));
            }
            self.head = H_FIELD;
            let constant = capitals(b, p, e) || e == p + 1 && b[p].is_ascii_uppercase();
            let kind = if constant { FIELD_CONSTANT } else { FIELD_NAME };
            return Some(self.token(p, e - p, kind, P_NAME));
        }
        if act >= W_SOFT
            && let Some(r) = self.soft(p, e, act)
        {
            return Some(r);
        }
        if next == b'(' {
            let kind = if upper(b, p) {
                ENTITY_CTOR
            } else {
                ENTITY_FUNCTION
            };
            return Some(self.token(p, e - p, kind, P_METHOD));
        }
        // a record's compact constructor
        if next == b'{' && upper(b, p) {
            self.head = H_SIG;
            return Some(self.token(p, e - p, ENTITY_CTOR, P_VALUE));
        }
        if next != b'.' || upper(b, p) {
            self.head = H_DECL;
        }
        Some(self.type_name(p, e, PACKAGE, CLASS))
    }

    /// A name in parameters: a modifier, a type, the parameter's name.
    fn parameter(&mut self, p: usize, e: usize, w: u16) -> Option<usize> {
        let b = self.b;
        let act = words::action(w);
        if self.prev == P_DOT {
            if upper(b, p) || b.get(e) != Some(&b'.') {
                self.head = H_PNAME;
            }
            return Some(self.type_name(p, e, PACKAGE, CLASS));
        }
        if words::reserved(w) || act == W_VAR && self.head == H_PARAM && starts(b, blanks(b, e)) {
            let (kind, prev) = match act {
                P_TYPE | W_VAR => {
                    self.head = H_PNAME;
                    (words::leaf(w), P_TYPE)
                }
                _ => (words::leaf(w), P_MOD),
            };
            return Some(self.token(p, e - p, kind, prev));
        }
        let next = after(b, e);
        // a name alone is a parameter's, but a pattern's type's or a type's whose name is on the next line
        if self.head == H_PNAME
            || matches!(next, b',' | b')')
            || !upper(b, p) && next != b'.' && !starts(b, blanks(b, e))
        {
            self.head = H_PNAME;
            return Some(self.token(p, e - p, PARAMETER, P_NAME));
        }
        if next != b'.' || upper(b, p) {
            self.head = H_PNAME;
        }
        Some(self.type_name(p, e, PACKAGE, CLASS))
    }

    /// A name in a type's declaration: its name, then `extends`, `implements`, `permits` and their types.
    fn header(&mut self, p: usize, e: usize, w: u16) -> Option<usize> {
        let (kind, head) = match words::action(w) {
            W_EXTENDS => (EXTENDS_KW, H_BASE),
            W_IMPLEMENTS => (IMPLEMENTS_KW, H_BASE),
            W_PERMITS if self.head != H_ENTITY && !matches!(self.prev, P_DOT | P_OP) => {
                (PERMITS_KW, H_PERMITS)
            }
            _ if self.head == H_ENTITY => {
                self.head = H_HEAD;
                return Some(self.token(p, e - p, ENTITY_CLASS, P_NAME));
            }
            _ if self.head == H_BASE && !words::reserved(w) => {
                return Some(self.type_name(p, e, INHERITED_PKG, INHERITED));
            }
            // no header's
            _ => return self.again(p, e, w),
        };
        self.head = head;
        Some(self.token(p, e - p, kind, P_OP))
    }

    /// A name in a `case`'s label: a constant, a type's pattern and its variable, a record pattern's type, `when`; `None`
    /// for a word that reads as code's.
    fn label(&mut self, p: usize, e: usize, w: u16) -> Option<usize> {
        let b = self.b;
        let act = words::action(w);
        if act == W_WHEN && matches!(self.prev, P_NAME | P_VALUE) {
            (self.head, self.outer) = (H_GUARD, H_GUARD);
            return Some(self.token(p, e - p, WHEN_KW, P_COND));
        }
        if words::reserved(w) {
            return None;
        }
        if self.prev == P_TYPE {
            // a pattern's variable
            return Some(self.token(p, e - p, PARAMETER, P_NAME));
        }
        let q = blanks(b, e);
        let next = b.get(q).copied().unwrap_or(0);
        if !upper(b, p) && !capitals(b, p, e) {
            if next == b'.' && self.prev != P_DOT {
                self.path = p;
                self.path_mark = self.k.mark(self.out);
            }
            return Some(self.plain(p, e));
        }
        let typed = starts(b, q) || matches!(next, b'<' | b'[' | b'.' | b'(' | b'@');
        if !typed {
            return Some(self.token(p, e - p, CONSTANT, P_NAME));
        }
        if self.prev == P_DOT && self.path != NONE {
            self.package_path(p);
        }
        Some(self.token(
            p,
            e - p,
            CLASS,
            if next == b'(' { P_PATTERN } else { P_TYPE },
        ))
    }

    // annotations

    /// `@` at `p`: an annotation, its arguments opened where they follow; `@interface`.
    #[inline(never)]
    pub(super) fn annotation(&mut self, p: usize) -> usize {
        let b = self.b;
        if SOL {
            self.put(p, p + 1, ANNOT_MARK);
            return p + 1;
        }
        if word_at(b, p + 1, b"interface") {
            self.put(p, p + 1, STORAGE_TYPE_MARK);
            self.head = H_ENTITY;
            self.is_enum = false;
            return self.token(p + 1, 9, STORAGE_TYPE, P_MOD);
        }
        let mut q = blanks(b, p + 1);
        self.put(p, p + 1, ANNOT | ANNOT_MARK);
        let mut last = q;
        while starts(b, q) {
            let e = name_end(b, q);
            last = q;
            let more = b.get(e) == Some(&b'.') && starts(b, e + 1);
            let kind = if more && !upper(b, q) {
                ANNOTATION_PKG
            } else {
                ANNOTATION
            };
            self.put(q, e, ANNOT | kind);
            q = e;
            if !more {
                break;
            }
            self.put(e, e + 1, ANNOT | DOT);
            q = e + 1;
        }
        if q == last {
            return q;
        }
        let name = &b[last..q];
        if crate::same(name, b"Language")
            && let Some(end) = sql::language_annotation(b, q)
        {
            self.mark = end;
        }
        let r = blanks(b, q);
        if b.get(r) != Some(&b'(') {
            return q;
        }
        self.push(if sql::jvm_annotation(name) {
            F_ANNOT_SQL
        } else {
            F_ANNOT
        });
        if self.note == 0 {
            self.note = self.depth;
            self.note_head = self.head;
            self.meta = ANNOT;
            self.outer = H_ANNOT;
        }
        self.head = H_ANNOT;
        self.token(r, 1, PAREN_BEGIN, P_OP)
    }

    /// A name in an annotation's arguments: one of its elements' before `=`; `None` for a value's.
    fn annotation_name(&mut self, p: usize, e: usize, w: u16) -> Option<usize> {
        let b = self.b;
        let q = blanks(b, e);
        if self.prev != P_DOT && b.get(q) == Some(&b'=') && b.get(q + 1) != Some(&b'=') {
            if matches!(self.top(), F_ANNOT_SQL | F_ANNOT_ARG) {
                let sql = sql::jvm_argument(&b[p..e]);
                self.set_top(if sql { F_ANNOT_SQL } else { F_ANNOT_ARG });
            }
            return Some(self.token(p, e - p, PARAMETER, P_NAME));
        }
        if matches!(
            words::action(w),
            W_NEW | W_CASE | W_INSTANCEOF | W_CLASS | W_ENUM
        ) && self.prev != P_DOT
        {
            // broken: its `)` is missing
            self.drop_note();
            self.repair();
            self.head = HEAD[usize::from(self.top())];
            self.prev = P_START;
            return if self.head == H_CODE {
                None
            } else {
                self.head_name(p, e, w)
            };
        }
        None
    }

    // a file's head

    /// `import` or `package` at `p..e`, with the names after it on the line.
    #[inline(never)]
    fn import(&mut self, p: usize, e: usize, package: bool) -> usize {
        let b = self.b;
        self.put(p, e, if package { PACKAGE_KW } else { IMPORT_KW });
        self.prev = P_OP;
        let mut q = blanks(b, e);
        let mut fixed = false;
        if !package && word_at(b, q, b"static") {
            self.put(q, q + 6, STATIC_KW);
            fixed = true;
            q = blanks(b, q + 6);
        } else if !package && word_at(b, q, b"module") && starts(b, blanks(b, q + 6)) {
            self.put(q, q + 6, IMPORT_MODULE_KW);
            q = blanks(b, q + 6);
        }
        // past the class's name its members' stand
        let mut class = false;
        loop {
            if starts(b, q) {
                let e = name_end(b, q);
                let kind = if package {
                    NAMESPACE
                } else if class && fixed && capitals(b, q, e) {
                    IMPORT_CONSTANT
                } else if upper(b, q) {
                    class = true;
                    IMPORT_CLASS
                } else if !class {
                    // `import static a.b.*` has no class; a class's name in small letters ends its path
                    if b.get(e) == Some(&b'.') || !fixed {
                        PACKAGE
                    } else {
                        IMPORT_FUNCTION
                    }
                } else if fixed {
                    IMPORT_FUNCTION
                } else {
                    IMPORT_CLASS
                };
                self.put(q, e, kind);
                q = e;
            } else {
                let kind = match b.get(q) {
                    Some(b'.') if package => NAMESPACE_DOT,
                    Some(b'.') => DOT,
                    Some(b'*') if !package => ASTERISK,
                    Some(b' ' | b'\t') => {
                        q = blanks(b, q);
                        if matches!(b.get(q), Some(b'.' | b'*')) {
                            continue;
                        }
                        return q;
                    }
                    _ => return q,
                };
                self.put(q, q + 1, kind);
                q += 1;
            }
        }
    }

    /// A name in a module's declaration: its name, a directive's word, and what the directive names.
    #[cold]
    #[inline(never)]
    fn module_name(&mut self, p: usize, e: usize) -> usize {
        let word = &self.b[p..e];
        let dotted = self.prev == P_DOT;
        let (kind, head) = match self.head {
            H_MODULE => (MODULE_NAME, H_MODULE),
            H_MPACKAGE if !dotted && word == b"to" => (TO_KW, H_MNAME),
            H_MNAME if !dotted && self.prev == P_OP && word == b"transitive" => {
                (TRANSITIVE_KW, H_MNAME)
            }
            H_MNAME if !dotted && word == b"static" => (MODIFIER, H_MNAME),
            H_MTYPE if !dotted && word == b"with" => (WITH_KW, H_MTYPE),
            H_MPACKAGE => (PACKAGE, H_MPACKAGE),
            H_MNAME => (SUPPORT_MODULE, H_MNAME),
            H_MTYPE => return self.type_name(p, e, PACKAGE, CLASS),
            _ => match word {
                b"exports" => (EXPORTS_KW, H_MPACKAGE),
                b"opens" => (OPENS_KW, H_MPACKAGE),
                b"requires" => (REQUIRES_KW, H_MNAME),
                b"uses" => (USES_KW, H_MTYPE),
                b"provides" => (PROVIDES_KW, H_MTYPE),
                _ => return self.plain(p, e),
            },
        };
        self.head = head;
        self.token(p, e - p, kind, P_OP)
    }
}

/// Whether a record's name and its header follow, the name at `q`: `(`, `<` or the line's end after it.
fn record_at(b: &[u8], q: usize) -> bool {
    starts(b, q) && {
        let e = name_end(b, q);
        words::info(&b[q..e]) == 0 && matches!(after(b, e), 0 | b'(' | b'<')
    }
}
