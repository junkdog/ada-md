//! Vue's and Svelte's single-file components, one scanner of ada's own (X-198), from a floor probe
//! (the same file built with `ADA_PARSE_X198_SOL`): a file is markup with other languages in it,
//! so the scan is a loop over the markup, a construct at a time, that hands everything else whole
//! to the scanners ada has.
//!
//! **Blocks.** A `<script>`'s and a `<style>`'s lines are JavaScript's, TypeScript's, TSX's,
//! CSS's or SCSS's by their `lang` (a style's `postcss` is CSS's; Less, Sass's indented syntax,
//! Stylus, Pug and any other language plain), to the first closing tag, as the frameworks'
//! compilers cut them. A run of such lines is that scanner's own block ([`block_runs`]), as
//! fast as in a file of its own.
//!
//! **Expressions.** Vue's `{{ … }}` and its directives' values (`v-…`, `:x`, `@x`, `#x`, `.x`)
//! and Svelte's `{…}` are TypeScript's ([`typescript::hosted`]): JavaScript is read the same, and
//! a template's expressions may hold types wherever its script does. Vue finds an expression's
//! end in the text before it's read (`}}`, the value's quote); Svelte's ends at its own `}`,
//! which the expression's scan finds. One open at a line's end goes on in the next. A script's
//! `generic="…"` (Svelte's `generics`) is a list of type parameters ([`typescript::host_types`]).
//!
//! **Where the two part** ([`Scan::sv`]): Svelte's `{` opens an expression or a block's tag
//! (`{#if}`, `{:else}`, `{/each}`, `{@render}`) in text, in a tag and in an attribute's value.
//! Vue's root holds blocks, whose text is raw but for a `<template>`'s: markup is inside one
//! ([`Markup::tpl`]), or at the root of a snippet, where a tag of HTML's or a component's stands.
//!
//! **Kinds.** TypeScript's as they are, so its lines need no second table; this scan's leaves
//! from [`HOST`], CSS's, SCSS's and JavaScript's each from a base of their own. The bytes between
//! are plain.
//!
//! **State.** The markup's mode and what its open tag opens, four bytes and a `style="…"`'s CSS
//! record ([`Scan::state`]); or, when a line ends in another language, that scanner's state with
//! its id in `arg`'s top three bits, free in each, the markup's bytes under an expression's in
//! `withs`' last ten.

use crate::css::own::hosted::{self, RECORD, Record};
use crate::emit::{Guest, Rules, Run, Runs, Sink, Spans};
use crate::prim::find_in;
use crate::typescript;
use crate::words::{Words, text_len};
use crate::{Out, Span, State};

#[cfg(test)]
mod tests;

/// The floor probe (X-198's `sol`): a tag's name, its attributes, strings, comments and what is
/// another language's; no entity, no directive's parts, no block's parts read.
const SOL: bool = option_env!("ADA_PARSE_X198_SOL").is_some();

// ---- the kinds ----

/// This scan's leaves' first kind. Below it TypeScript's (a bit of theirs at `0x8000`).
const HOST: u16 = 0x1000;
/// The other languages' kinds: CSS's, SCSS's and JavaScript's, each plus its base.
const CSS: u16 = 0x2000;
const SCSS: u16 = 0x3000;
const JS: u16 = 0x4000;

macro_rules! leaves {
    ($($name:ident = $scopes:literal,)*) => {
        crate::strs! {
            /// The leaves: a token's scopes, from [`HOST`].
            static LEAVES = [$($scopes),*]
        }
        leaves!(@ids HOST; $($name)*);
    };
    (@ids $n:expr; $name:ident $($rest:ident)*) => {
        const $name: u16 = $n;
        leaves!(@ids $n + 1; $($rest)*);
    };
    (@ids $n:expr;) => {};
}

leaves! {
    TAG_BEGIN = "punctuation.definition.tag.begin.html",
    TAG_END = "punctuation.definition.tag.end.html",
    N_STRUCTURE = "entity.name.tag.structure.any.html",
    N_BLOCK = "entity.name.tag.block.any.html",
    N_BLOCK_FORM = "entity.name.tag.block.form.html",
    N_INLINE = "entity.name.tag.inline.any.html",
    N_INLINE_FORM = "entity.name.tag.inline.form.html",
    N_A = "entity.name.tag.inline.a.html",
    N_TABLE = "entity.name.tag.inline.table.html",
    N_STYLE = "entity.name.tag.style.html",
    N_SCRIPT = "entity.name.tag.script.html",
    N_TEMPLATE = "entity.name.tag.template.html",
    N_CUSTOM = "entity.name.tag.custom.html",
    N_OTHER = "entity.name.tag.other.html",
    // a component's, as JSX's are in ada's JavaScript and TypeScript
    N_COMPONENT = "entity.name.tag.other.html support.class.component.html",
    DOCTYPE = "keyword.declaration.doctype.html",
    ATTR = "entity.other.attribute-name.html",
    ATTR_ID = "entity.other.attribute-name.id.html",
    ATTR_CLASS = "entity.other.attribute-name.class.html",
    ATTR_STYLE = "entity.other.attribute-name.style.html",
    KEY_VALUE = "punctuation.separator.key-value.html",
    SD = "string.quoted.double.html",
    SD_BEGIN = "string.quoted.double.html punctuation.definition.string.begin.html",
    SD_END = "string.quoted.double.html punctuation.definition.string.end.html",
    SS = "string.quoted.single.html",
    SS_BEGIN = "string.quoted.single.html punctuation.definition.string.begin.html",
    SS_END = "string.quoted.single.html punctuation.definition.string.end.html",
    UNQ = "string.unquoted.html",
    COMMENT = "comment.block.html",
    COMMENT_BEGIN = "comment.block.html punctuation.definition.comment.begin.html",
    COMMENT_END = "comment.block.html punctuation.definition.comment.end.html",
    ENTITY = "constant.character.entity.html",
    ENTITY_MARK = "constant.character.entity.html punctuation.definition.entity.html",
    S_ENTITY = "string.quoted.html constant.character.entity.html",
    S_ENTITY_MARK = "string.quoted.html constant.character.entity.html punctuation.definition.entity.html",
    // Vue's
    MUSTACHE_BEGIN = "punctuation.definition.template.begin.html",
    MUSTACHE_END = "punctuation.definition.template.end.html",
    DIR_MARK = "punctuation.definition.attribute.html",
    DIR_IF = "keyword.control.conditional.vue",
    DIR_FOR = "keyword.control.loop.vue",
    CODE_BEGIN = "punctuation.definition.string.begin.html",
    CODE_END = "punctuation.definition.string.end.html",
    // Svelte's
    EMBED_BEGIN = "punctuation.section.embedded.begin.svelte",
    EMBED_END = "punctuation.section.embedded.end.svelte",
    B_IF = "keyword.control.conditional.svelte",
    B_EACH = "keyword.control.loop.svelte",
    B_AWAIT = "keyword.control.await.svelte",
    B_OTHER = "keyword.other.svelte",
    B_CONST = "storage.type.svelte",
    B_SNIPPET = "storage.type.function.svelte",
    SNIPPET_NAME = "entity.name.function.svelte",
    DIR = "entity.other.attribute-name.svelte support.function.svelte",
    DIR_LET = "entity.other.attribute-name.svelte storage.type.svelte",
    DIR_SEP = "entity.other.attribute-name.svelte punctuation.separator.svelte",
    DIR_ON = "entity.other.attribute-name.svelte string.unquoted.svelte",
    DIR_USE = "entity.other.attribute-name.svelte variable.other.readwrite.svelte",
    DIR_MOD = "entity.other.attribute-name.svelte support.constant.svelte",
}

/// The scopes under `text.html.vue` (or `.svelte`) a kind carries, outermost first.
pub fn scopes(kind: u16) -> Vec<&'static str> {
    let under = |base, leaf: Vec<&'static str>| {
        let mut v = vec![base];
        v.extend(leaf);
        v
    };
    match kind >> 12 {
        0 | 8 => under("source.ts", typescript::scopes(kind, false)),
        1 => LEAVES
            .get(usize::from(kind - HOST))
            .map_or_else(Vec::new, |l| l.split(' ').collect()),
        2 => under("source.css", crate::css::own::scopes(kind - CSS)),
        // SCSS's front matter keeps its bit
        3 | 0xb => under("source.scss", crate::css::own::scss_scopes(kind - SCSS)),
        4 => under("source.js", crate::javascript::scopes(kind - JS)),
        _ => Vec::new(),
    }
}

// ---- tags' names ----

/// A tag's name, lowercase, and its leaf, as bat's lists have them.
const TAGS: &[(&[u8], u16)] = &[
    (b"body", N_STRUCTURE),
    (b"head", N_STRUCTURE),
    (b"html", N_STRUCTURE),
    (b"address", N_BLOCK),
    (b"applet", N_BLOCK),
    (b"article", N_BLOCK),
    (b"aside", N_BLOCK),
    (b"blockquote", N_BLOCK),
    (b"center", N_BLOCK),
    (b"dd", N_BLOCK),
    (b"dir", N_BLOCK),
    (b"div", N_BLOCK),
    (b"dl", N_BLOCK),
    (b"dt", N_BLOCK),
    (b"figcaption", N_BLOCK),
    (b"figure", N_BLOCK),
    (b"footer", N_BLOCK),
    (b"frame", N_BLOCK),
    (b"frameset", N_BLOCK),
    (b"h1", N_BLOCK),
    (b"h2", N_BLOCK),
    (b"h3", N_BLOCK),
    (b"h4", N_BLOCK),
    (b"h5", N_BLOCK),
    (b"h6", N_BLOCK),
    (b"header", N_BLOCK),
    (b"hr", N_BLOCK),
    (b"iframe", N_BLOCK),
    (b"main", N_BLOCK),
    (b"menu", N_BLOCK),
    (b"nav", N_BLOCK),
    (b"noframes", N_BLOCK),
    (b"object", N_BLOCK),
    (b"ol", N_BLOCK),
    (b"p", N_BLOCK),
    (b"pre", N_BLOCK),
    (b"section", N_BLOCK),
    (b"ul", N_BLOCK),
    (b"form", N_BLOCK_FORM),
    (b"fieldset", N_BLOCK_FORM),
    (b"abbr", N_INLINE),
    (b"acronym", N_INLINE),
    (b"area", N_INLINE),
    (b"audio", N_INLINE),
    (b"b", N_INLINE),
    (b"base", N_INLINE),
    (b"basefont", N_INLINE),
    (b"bdi", N_INLINE),
    (b"bdo", N_INLINE),
    (b"big", N_INLINE),
    (b"br", N_INLINE),
    (b"canvas", N_INLINE),
    (b"caption", N_INLINE),
    (b"cite", N_INLINE),
    (b"code", N_INLINE),
    (b"del", N_INLINE),
    (b"details", N_INLINE),
    (b"dfn", N_INLINE),
    (b"dialog", N_INLINE),
    (b"em", N_INLINE),
    (b"embed", N_INLINE),
    (b"font", N_INLINE),
    (b"i", N_INLINE),
    (b"img", N_INLINE),
    (b"ins", N_INLINE),
    (b"kbd", N_INLINE),
    (b"li", N_INLINE),
    (b"link", N_INLINE),
    (b"map", N_INLINE),
    (b"mark", N_INLINE),
    (b"menuitem", N_INLINE),
    (b"meta", N_INLINE),
    (b"noscript", N_INLINE),
    (b"param", N_INLINE),
    (b"picture", N_INLINE),
    (b"q", N_INLINE),
    (b"rp", N_INLINE),
    (b"rt", N_INLINE),
    (b"rtc", N_INLINE),
    (b"ruby", N_INLINE),
    (b"s", N_INLINE),
    (b"samp", N_INLINE),
    (b"search", N_INLINE),
    (b"small", N_INLINE),
    (b"source", N_INLINE),
    (b"span", N_INLINE),
    (b"strike", N_INLINE),
    (b"strong", N_INLINE),
    (b"sub", N_INLINE),
    (b"summary", N_INLINE),
    (b"sup", N_INLINE),
    (b"time", N_INLINE),
    (b"title", N_INLINE),
    (b"track", N_INLINE),
    (b"tt", N_INLINE),
    (b"u", N_INLINE),
    (b"var", N_INLINE),
    (b"video", N_INLINE),
    (b"wbr", N_INLINE),
    (b"button", N_INLINE_FORM),
    (b"datalist", N_INLINE_FORM),
    (b"input", N_INLINE_FORM),
    (b"label", N_INLINE_FORM),
    (b"legend", N_INLINE_FORM),
    (b"meter", N_INLINE_FORM),
    (b"optgroup", N_INLINE_FORM),
    (b"option", N_INLINE_FORM),
    (b"output", N_INLINE_FORM),
    (b"progress", N_INLINE_FORM),
    (b"select", N_INLINE_FORM),
    (b"textarea", N_INLINE_FORM),
    (b"a", N_A),
    (b"col", N_TABLE),
    (b"colgroup", N_TABLE),
    (b"table", N_TABLE),
    (b"tbody", N_TABLE),
    (b"td", N_TABLE),
    (b"tfoot", N_TABLE),
    (b"th", N_TABLE),
    (b"thead", N_TABLE),
    (b"tr", N_TABLE),
    // SVG's, bat's `other`, so no block of a component's at its root
    (b"svg", N_OTHER),
    (b"path", N_OTHER),
    (b"g", N_OTHER),
    (b"slot", N_OTHER),
    (b"component", N_OTHER),
    (b"script", N_SCRIPT),
    (b"style", N_STYLE),
    (b"template", N_TEMPLATE),
];

const N: usize = TAGS.len();
static TAG_TEXT: [&[u8]; N] = {
    let mut t: [&[u8]; N] = [b""; N];
    let mut i = 0;
    while i < N {
        t[i] = TAGS[i].0;
        i += 1;
    }
    t
};
static TAG_WORDS: Words<512, N, { text_len(&TAG_TEXT) }> = Words::new(&TAG_TEXT);
/// A tag's leaf by its name's id; 0 for a name of no list.
static TAG_LEAF: [u16; N + 1] = {
    let mut t = [0; N + 1];
    let mut i = 0;
    while i < N {
        t[i + 1] = TAGS[i].1;
        i += 1;
    }
    t
};

// ---- the markup's bytes ----

/// Ends a tag's name: a blank, `/`, `<`, `>`.
const C_TAG: u8 = 1;
/// Ends an attribute's name: a blank, `=`, `>`, `/`, a quote.
const C_ATTR: u8 = 2;
/// Ends an attribute's name in Svelte: a `{` too.
const C_BRACE: u8 = 4;

static CLS: [u8; 256] = {
    let mut t = [0; 256];
    t[b' ' as usize] = C_TAG | C_ATTR;
    t[b'\t' as usize] = C_TAG | C_ATTR;
    t[0x0c] = C_TAG | C_ATTR;
    t[b'\r' as usize] = C_TAG | C_ATTR;
    t[b'/' as usize] = C_TAG | C_ATTR;
    t[b'>' as usize] = C_TAG | C_ATTR;
    t[b'<' as usize] = C_TAG;
    t[b'=' as usize] = C_ATTR;
    t[b'"' as usize] = C_ATTR;
    t[b'\'' as usize] = C_ATTR;
    t[b'{' as usize] = C_BRACE;
    t
};

/// A name's bytes.
static NAME: [bool; 256] = {
    let mut t = [false; 256];
    let mut c = 0;
    while c < 256 {
        let b = c as u8;
        t[c] = b.is_ascii_alphanumeric() || b == b'_' || b == b'$' || b >= 0x80;
        c += 1;
    }
    t
};

#[inline(always)]
fn blank(c: u8) -> bool {
    matches!(c, b' ' | b'\t' | 0x0c | b'\r')
}

#[inline(always)]
fn skip_blanks(b: &[u8], mut p: usize) -> usize {
    while p < b.len() && blank(b[p]) {
        p += 1;
    }
    p
}

// ---- the state ----

// Where the markup stands ([`Markup::mode`]).
const M_TEXT: u8 = 0;
const M_TAG: u8 = 1;
/// An attribute's value in quotes.
const M_DQ: u8 = 2;
const M_SQ: u8 = 3;
/// An unquoted value.
const M_UNQ: u8 = 4;
const M_COMMENT: u8 = 5;
/// A block's or an element's text in no language ada reads, to its closing tag ([`Markup::raw`]).
const M_RAW: u8 = 6;
/// A `style="…"`'s CSS ([`Scan::rec`]).
const M_CSS_DQ: u8 = 7;
const M_CSS_SQ: u8 = 8;
/// A directive's value in Vue, a script's type parameters: an expression to its quote.
const M_CODE_DQ: u8 = 9;
const M_CODE_SQ: u8 = 10;
/// A `/* … */` among a tag's attributes (Svelte).
const M_TAG_COMMENT: u8 = 11;

// Another language's lines: what the state's `arg` says above its bits.
const E_NONE: u8 = 0;
const E_TS: u8 = 1;
const E_TSX: u8 = 2;
const E_JS: u8 = 3;
const E_CSS: u8 = 4;
const E_SCSS: u8 = 5;
/// The last of the blocks' languages ([`E_TS`] on).
const E_BLOCK: u8 = E_SCSS;
/// An expression open at the line's end, back to [`Markup::mode`].
const E_CODE: u8 = 6;
const E_SHIFT: u16 = 13;

// What the open tag opens at its `>` ([`Markup::open`]): nothing, a block in a language (its
// `E_…`), or one of these.
const O_NONE: u8 = 0;
const O_RAW: u8 = 6;
/// Vue's `<template>`.
const O_TEMPLATE: u8 = 7;
/// A tag at Vue's root with a `-` in its name: a component's in a snippet, a block's with a
/// `lang`.
const O_MAYBE: u8 = 8;
/// In text, an `{#each …}` or an `{#await …}` open at the line's end before its `as` or `then`.
const O_EACH: u8 = 9;
const O_AWAIT: u8 = 10;

/// The markup's own state.
#[derive(Clone, Copy, Default, PartialEq, Eq)]
struct Markup {
    mode: u8,
    open: u8,
    /// How many `<template>`s are open (Vue): at none, the file's root.
    tpl: u8,
    /// The name of the element whose closing tag ends a raw text ([`hash`]).
    raw: u8,
}

/// Where the markup's bytes stand in `withs` under an expression's state, and the levels of the
/// expression kept below them.
const UNDER: usize = 4;
const CODE_LEVELS: u8 = 14 + UNDER as u8;

/// How far past a place [`block_runs`] looks for a block's closing tag at once.
const WINDOW: usize = 1 << 16;
/// How many levels an expression's state has where none of its brackets is open
/// ([`typescript::host_state`]).
const HOST_DEPTH: u8 = 2;
/// How far an `{#each}`'s or an `{#await}`'s own word is looked for ([`split`]).
const SPLIT: usize = 1 << 12;

/// A name's hash, ASCII case aside: a raw text ends at a closing tag whose name has its.
const fn hash(name: &[u8]) -> u8 {
    let mut h: u32 = 0x811c_9dc5;
    let mut i = 0;
    while i < name.len() {
        h = (h ^ (name[i] | 0x20) as u32).wrapping_mul(0x0100_0193);
        i += 1;
    }
    (h >> 24) as u8 ^ h as u8
}
const H_SCRIPT: u8 = hash(b"script");
const H_STYLE: u8 = hash(b"style");

/// A block's language in `state`, and the state as its scanner left it.
#[inline(always)]
fn embed_of(state: &State) -> (u8, State) {
    let mut st = *state;
    st.arg &= (1 << E_SHIFT) - 1;
    ((state.arg >> E_SHIFT) as u8, st)
}

#[inline(always)]
fn with_embed(mut st: State, e: u8) -> State {
    st.arg = st.arg & ((1 << E_SHIFT) - 1) | u16::from(e) << E_SHIFT;
    st
}

/// The closing tag's name of a block in language `e`.
#[inline(always)]
fn closer(e: u8) -> &'static [u8] {
    if e <= E_JS { b"script" } else { b"style" }
}

/// Where the first closing tag `</name` from `from` starts: its name, ASCII case aside, then a
/// blank, `/`, `>` or the line's end.
#[inline(always)]
fn find_close(b: &[u8], from: usize, name: &[u8]) -> Option<usize> {
    let mut p = from;
    loop {
        p = find_in(b, p, b.len(), *b"<");
        if p >= b.len() {
            return None;
        }
        if b.get(p + 1) == Some(&b'/') && closes(b, p + 2, name) {
            return Some(p);
        }
        p += 1;
    }
}

#[inline(never)]
fn closes(b: &[u8], s: usize, name: &[u8]) -> bool {
    let e = s + name.len();
    b.get(s..e).is_some_and(|w| w.eq_ignore_ascii_case(name))
        && matches!(
            b.get(e),
            None | Some(b' ' | b'\t' | 0x0c | b'\r' | b'\n' | b'/' | b'>')
        )
}

// ---- the entry points ----

/// Lex `b`, a line of Vue without its `\n`, from `state`.
#[inline(never)]
pub fn line_vue(b: &[u8], state: &mut State, out: &mut Out) {
    line(b, state, out, false);
}

/// Lex `b`, a line of Svelte, as [`line_vue`].
#[inline(never)]
pub fn line_svelte(b: &[u8], state: &mut State, out: &mut Out) {
    line(b, state, out, true);
}

fn line(b: &[u8], state: &mut State, out: &mut Out, sv: bool) {
    let (e, mut st) = embed_of(state);
    if matches!(e, E_TS..=E_BLOCK) && find_close(b, 0, closer(e)).is_none() {
        embed_spans(e, b, 0, &mut st, out);
        *state = with_embed(st, e);
        return;
    }
    let mut s = Scan::new(b, out, Spans::new(), sv);
    s.load(state);
    s.k.open(s.out, b.len() / 4 + 16);
    s.lex_line();
    s.k.close(s.out);
    *state = s.state();
}

/// [`line_vue`]'s runs by theme rule pushed to `runs`.
#[inline(never)]
pub fn line_runs_vue(
    b: &[u8],
    state: &mut State,
    out: &mut Out,
    rules: &mut dyn Rules,
    runs: &mut Vec<Run>,
) {
    line_runs(b, state, out, rules, runs, false);
}

/// [`line_svelte`]'s runs by theme rule pushed to `runs`.
#[inline(never)]
pub fn line_runs_svelte(
    b: &[u8],
    state: &mut State,
    out: &mut Out,
    rules: &mut dyn Rules,
    runs: &mut Vec<Run>,
) {
    line_runs(b, state, out, rules, runs, true);
}

#[inline(never)]
fn line_runs(
    b: &[u8],
    state: &mut State,
    out: &mut Out,
    rules: &mut dyn Rules,
    runs: &mut Vec<Run>,
    sv: bool,
) {
    let mut s = Scan::new(b, out, Runs::new(rules, runs), sv);
    s.load(state);
    s.lex_shared();
    *state = s.state();
    s.k.end_line(b.len());
}

/// A block of Vue on one scan opened from `state` ([`crate::Carry`]).
pub fn block_vue(
    state: &mut State,
    spans: &mut Vec<Span>,
    pass: &mut dyn FnMut(&mut dyn crate::Carry) -> Option<usize>,
) -> Option<usize> {
    block(state, spans, pass, false)
}

/// A block of Svelte, as [`block_vue`].
pub fn block_svelte(
    state: &mut State,
    spans: &mut Vec<Span>,
    pass: &mut dyn FnMut(&mut dyn crate::Carry) -> Option<usize>,
) -> Option<usize> {
    block(state, spans, pass, true)
}

fn block(
    state: &mut State,
    spans: &mut Vec<Span>,
    pass: &mut dyn FnMut(&mut dyn crate::Carry) -> Option<usize>,
    sv: bool,
) -> Option<usize> {
    let mut out = Out::new(spans);
    out.0.clear();
    let mut s = Scan::new(b"", &mut out, Spans::new(), sv);
    s.load(state);
    let rest = pass(&mut s);
    *state = s.state();
    rest
}

/// [`block_vue`]'s runs by theme rule pushed to `runs`.
pub fn block_runs_vue(
    state: &mut State,
    spans: &mut Vec<Span>,
    rules: &mut dyn Rules,
    runs: &mut Vec<Run>,
    lines: &mut crate::RunLines,
) -> Option<usize> {
    block_runs(state, spans, rules, runs, lines, false)
}

/// [`block_svelte`]'s runs by theme rule pushed to `runs`.
pub fn block_runs_svelte(
    state: &mut State,
    spans: &mut Vec<Span>,
    rules: &mut dyn Rules,
    runs: &mut Vec<Run>,
    lines: &mut crate::RunLines,
) -> Option<usize> {
    block_runs(state, spans, rules, runs, lines, true)
}

/// A block's runs: the markup's lines on this scan, and the lines of a `<script>` or a `<style>`
/// up to the one that closes it as a block of that language's scanner.
#[inline(never)]
fn block_runs(
    state: &mut State,
    spans: &mut Vec<Span>,
    rules: &mut dyn Rules,
    runs: &mut Vec<Run>,
    lines: &mut crate::RunLines,
    sv: bool,
) -> Option<usize> {
    let text = lines.text();
    let b = text.as_bytes();
    let mut at = 0;
    loop {
        let (e, mut st) = embed_of(state);
        if matches!(e, E_TS..=E_BLOCK) {
            // a window of whole lines at a time, so that a long script whose lines are asked for
            // a few at a time isn't searched to its end each time
            let cut = find_in(b, (at + WINDOW).min(b.len()), b.len(), *b"\n");
            // the line its closing tag stands on is this scan's
            let close = find_close(&b[..cut], at, closer(e));
            let to = close.map_or(cut + 1, |c| {
                let line = b[at..c].iter().rposition(|&c| c == b'\n');
                line.map_or(at, |i| at + i + 1)
            });
            if to != at {
                let rest = lines.part((at, to - 1), |l| {
                    embed_block(e, &mut st, spans, rules, runs, l)
                });
                *state = with_embed(st, e);
                if rest.is_some() || to > b.len() {
                    return rest;
                }
                at = to;
                if lines.left() == 0 {
                    return Some(at);
                }
            }
            if close.is_none() {
                continue;
            }
        }
        let rest = lines.part((at, b.len()), |l| {
            let mut out = Out::new(spans);
            out.0.clear();
            let mut s = Scan::new(b"", &mut out, Runs::new(rules, runs), sv);
            s.load(state);
            let rest = l.pass_until(&mut s, |s| matches!(s.emb, E_TS..=E_BLOCK));
            *state = s.state();
            rest
        });
        at = rest?;
        if lines.left() == 0 {
            return Some(at);
        }
    }
}

impl crate::Carry for Scan<'_, '_, Spans> {
    fn next(&mut self, b: &[u8]) -> &[Span] {
        self.out.0.clear();
        self.k.open(self.out, b.len() / 4 + 16);
        // SAFETY: the line is set back to an empty one before `b`'s borrow ends
        self.b = unsafe { crate::line_for(b) };
        self.lex_line();
        self.b = b"";
        self.k.close(self.out);
        self.out.0
    }
}

impl crate::CarryRuns for Scan<'_, '_, Runs<'_>> {
    fn next(&mut self, b: &[u8]) -> usize {
        self.k.start_line();
        // SAFETY: as above
        self.b = unsafe { crate::line_for(b) };
        self.lex_shared();
        self.b = b"";
        self.k.end_line(b.len())
    }
}

// ---- the blocks' languages ----

/// `b`, a line's text in language `e`, lexed from `st` into `out` as spans, their places from
/// `at` on and their kinds this scan's.
fn embed_spans(e: u8, b: &[u8], at: usize, st: &mut State, out: &mut Out) {
    let n = out.0.len();
    let base = match e {
        E_TS | E_TSX => {
            typescript::line(b, e == E_TSX, st, out);
            0
        }
        E_JS => {
            crate::javascript::line(b, st, out);
            JS
        }
        E_CSS => {
            crate::css::own::line(b, st, out);
            CSS
        }
        _ => {
            crate::css::own::scss_line(b, st, out);
            SCSS
        }
    };
    if base != 0 || at != 0 {
        for s in &mut out.0[n..] {
            s.start += at as u32;
            s.end += at as u32;
            s.kind += base;
        }
    }
}

/// [`embed_spans`]' line as runs, by this scan's rules.
fn embed_runs(
    e: u8,
    b: &[u8],
    st: &mut State,
    out: &mut Out,
    rules: &mut dyn Rules,
    runs: &mut Vec<Run>,
) {
    match e {
        E_TS => typescript::line_runs(b, st, out, rules, runs),
        E_TSX => typescript::line_runs_tsx(b, st, out, rules, runs),
        E_JS => crate::javascript::line_runs(b, st, out, &mut Guest { rules, base: JS }, runs),
        E_CSS => crate::css::own::line_runs(b, st, out, &mut Guest { rules, base: CSS }, runs),
        _ => crate::css::own::scss_line_runs(b, st, out, &mut Guest { rules, base: SCSS }, runs),
    }
}

/// A block's lines on language `e`'s own block scan, by this scan's rules.
fn embed_block(
    e: u8,
    st: &mut State,
    spans: &mut Vec<Span>,
    rules: &mut dyn Rules,
    runs: &mut Vec<Run>,
    l: &mut crate::RunLines,
) -> Option<usize> {
    match e {
        E_TS => typescript::block_runs(st, spans, rules, runs, l),
        E_TSX => typescript::block_runs_tsx(st, spans, rules, runs, l),
        E_JS => crate::javascript::block_runs(st, spans, &mut Guest { rules, base: JS }, runs, l),
        E_CSS => crate::css::own::block_runs(st, spans, &mut Guest { rules, base: CSS }, runs, l),
        _ => crate::css::own::scss_block_runs(st, spans, &mut Guest { rules, base: SCSS }, runs, l),
    }
}

// ---- the scan ----

struct Scan<'b, 'c, K: Sink> {
    b: &'b [u8],
    out: &'b mut Out<'c>,
    k: K,
    /// Svelte's, not Vue's.
    sv: bool,
    m: Markup,
    /// The language the line stands in, or ends in ([`E_NONE`] the markup), and its state.
    emb: u8,
    st: State,
    /// A `style="…"`'s CSS state ([`M_CSS_DQ`]).
    rec: Record,
}

impl<'b, 'c, K: Sink> Scan<'b, 'c, K> {
    #[inline(always)]
    fn new(b: &'b [u8], out: &'b mut Out<'c>, k: K, sv: bool) -> Self {
        Scan {
            b,
            out,
            k,
            sv,
            m: Markup::default(),
            emb: E_NONE,
            st: State::default(),
            rec: [0; RECORD],
        }
    }

    #[inline(always)]
    fn load(&mut self, state: &State) {
        let (e, mut st) = embed_of(state);
        self.emb = e;
        if matches!(e, E_TS..=E_BLOCK) {
            self.m = Markup::default();
            self.st = st;
            return;
        }
        let under: [u8; 4 + RECORD] = if e == E_CODE {
            let u = std::array::from_fn(|i| st.withs[UNDER + i]);
            st.withs[UNDER..].fill(0);
            self.st = st;
            u
        } else {
            std::array::from_fn(|i| st.levels[i])
        };
        self.m = Markup {
            mode: under[0],
            open: under[1],
            tpl: under[2],
            raw: under[3],
        };
        self.rec.copy_from_slice(&under[4..]);
    }

    #[inline(always)]
    fn state(&self) -> State {
        if matches!(self.emb, E_TS..=E_BLOCK) {
            return with_embed(self.st, self.emb);
        }
        let m = self.m;
        let mut under = [m.mode, m.open, m.tpl, m.raw, 0, 0, 0, 0, 0, 0];
        if matches!(m.mode, M_CSS_DQ | M_CSS_SQ) {
            under[4..].copy_from_slice(&self.rec);
        }
        if self.emb == E_CODE {
            let mut s = with_embed(self.st, E_CODE);
            s.withs[UNDER..].copy_from_slice(&under);
            return s;
        }
        let mut s = State::default();
        s.levels[..under.len()].copy_from_slice(&under);
        s
    }

    /// Bytes `s..e` are `kind`.
    #[inline(always)]
    fn put(&mut self, s: usize, e: usize, kind: u16) {
        self.k.merge(&mut self.out, s, e, kind);
    }

    /// [`Scan::put`] as a call, on the paths that run seldom.
    #[inline(always)]
    fn put_far(&mut self, s: usize, e: usize, kind: u16) {
        self.k.merge_call(&mut self.out, s, e, kind);
    }

    #[inline(always)]
    fn at(&self, i: usize) -> Option<u8> {
        self.b.get(i).copied()
    }

    // ---- a line ----

    /// [`Scan::lex_line`] out of line, for the run sink's two entries: ada holds one copy.
    #[inline(never)]
    fn lex_shared(&mut self) {
        self.lex_line();
    }

    #[inline(always)]
    fn lex_line(&mut self) {
        let mut p = 0;
        if self.emb != E_NONE {
            p = if self.emb == E_CODE {
                self.code_line()
            } else {
                self.embedded(0)
            };
        }
        self.run(p);
    }

    /// The line from `p`, a construct a turn.
    #[inline(always)]
    fn run(&mut self, mut p: usize) {
        let n = self.b.len();
        while p < n {
            p = match self.m.mode {
                M_TEXT => self.text(p),
                M_TAG => self.tag(p),
                M_DQ | M_SQ => self.value(p),
                M_UNQ => self.unquoted(p),
                M_COMMENT => self.comment(p),
                M_RAW => self.raw(p),
                M_CSS_DQ | M_CSS_SQ => self.css_value(p),
                M_TAG_COMMENT => self.tag_comment(p),
                // a value's code goes on as an expression's ([`E_CODE`])
                _ => {
                    self.m.mode = M_TAG;
                    p
                }
            };
        }
    }

    // ---- text ----

    /// Text from `p`: to its next tag, expression, block's tag or character reference, read.
    #[inline(always)]
    fn text(&mut self, p: usize) -> usize {
        let b = self.b;
        let n = b.len();
        let mut q = p;
        loop {
            q = find_in(b, q, n, *b"<{&");
            if q >= n {
                return n;
            }
            match b[q] {
                b'<' => {
                    if let Some(e) = self.open_tag(q) {
                        return e;
                    }
                }
                b'{' => {
                    if self.sv {
                        return self.brace(q);
                    }
                    if self.at(q + 1) == Some(b'{') {
                        self.put(q, q + 2, MUSTACHE_BEGIN);
                        return self.mustache(q + 2, typescript::host_state(false));
                    }
                }
                _ => {
                    if let Some(e) = self.entity(q, (ENTITY, ENTITY_MARK)) {
                        return e;
                    }
                }
            }
            q += 1;
        }
    }

    /// A character reference at `q`, `text` and `mark` its name's and its marks' kinds: past its `;`.
    #[inline(never)]
    fn entity(&mut self, q: usize, (text, mark): (u16, u16)) -> Option<usize> {
        if SOL {
            return None;
        }
        let b = self.b;
        let num = self.at(q + 1) == Some(b'#');
        let hex = num && matches!(self.at(q + 2), Some(b'x' | b'X'));
        let s = q + 1 + usize::from(num) + usize::from(hex);
        let mut e = s;
        // the longest name has 31 letters
        while e < b.len()
            && e - s < 32
            && if num && !hex {
                b[e].is_ascii_digit()
            } else if hex {
                b[e].is_ascii_hexdigit()
            } else {
                b[e].is_ascii_alphanumeric()
            }
        {
            e += 1;
        }
        if e == s || self.at(e) != Some(b';') {
            return None;
        }
        self.put(q, s, mark);
        self.put(s, e, text);
        self.put(e, e + 1, mark);
        Some(e + 1)
    }

    /// A `<` at `q`: a tag's, a comment's or a declaration's opening, read to past its name.
    #[inline(always)]
    fn open_tag(&mut self, q: usize) -> Option<usize> {
        let b = self.b;
        let close = self.at(q + 1) == Some(b'/');
        let s = q + 1 + usize::from(close);
        let first = self.at(s)?;
        if !first.is_ascii_alphabetic() {
            return if first == b'!' && !close {
                self.declaration(q)
            } else {
                None
            };
        }
        let mut e = s + 1;
        let mut dots = 0;
        while e < b.len() && CLS[usize::from(b[e])] & C_TAG == 0 {
            dots |= u8::from(b[e] == b'.');
            e += 1;
        }
        self.put(q, s, TAG_BEGIN);
        self.m.mode = M_TAG;
        self.m.open = O_NONE;
        let name = &b[s..e];
        if first.is_ascii_uppercase() || dots != 0 {
            self.put(s, e, if SOL { N_OTHER } else { N_COMPONENT });
            return Some(e);
        }
        let leaf = TAG_WORDS.value(name, &TAG_LEAF);
        if leaf == 0 {
            let dash = name.contains(&b'-');
            self.put(s, e, if dash { N_CUSTOM } else { N_OTHER });
            if !self.sv && !close && self.m.tpl == 0 {
                // at the root: a block of a tool's (`<i18n>`, `<docs>`), or a component's tag
                self.m.open = if dash { O_MAYBE } else { O_RAW };
                self.m.raw = hash(name);
            }
            return Some(e);
        }
        self.put(s, e, leaf);
        if (N_STYLE..=N_TEMPLATE).contains(&leaf) {
            self.special(name, leaf, close);
        }
        Some(e)
    }

    /// A `<script>`'s, a `<style>`'s or a `<template>`'s tag.
    #[cold]
    #[inline(never)]
    fn special(&mut self, name: &[u8], leaf: u16, close: bool) {
        if leaf == N_TEMPLATE && self.sv {
            return;
        }
        if close {
            if leaf == N_TEMPLATE {
                self.m.tpl = self.m.tpl.saturating_sub(1);
            }
            return;
        }
        self.m.raw = hash(name);
        self.m.open = match leaf {
            N_TEMPLATE => O_TEMPLATE,
            // in a Vue template, which takes neither
            _ if self.m.tpl != 0 => O_RAW,
            N_SCRIPT => E_JS,
            _ => E_CSS,
        };
    }

    /// `<!` at `q`: a comment, or a declaration's keyword, the rest its tag's.
    #[cold]
    #[inline(never)]
    fn declaration(&mut self, q: usize) -> Option<usize> {
        let b = self.b;
        if b[q..].starts_with(b"<!--") {
            self.put(q, q + 4, COMMENT_BEGIN);
            self.m.mode = M_COMMENT;
            return Some(q + 4);
        }
        let mut e = q + 2;
        while e < b.len() && b[e].is_ascii_alphabetic() {
            e += 1;
        }
        if e == q + 2 {
            return None;
        }
        self.put(q, q + 2, TAG_BEGIN);
        self.put(q + 2, e, DOCTYPE);
        (self.m.mode, self.m.open) = (M_TAG, O_NONE);
        Some(e)
    }

    /// A comment's text from `p`, to its `-->`.
    #[inline(never)]
    fn comment(&mut self, p: usize) -> usize {
        let b = self.b;
        let n = b.len();
        let mut q = p;
        loop {
            q = find_in(b, q, n, *b"-");
            if q >= n {
                self.put(p, n, COMMENT);
                return n;
            }
            if b[q..].starts_with(b"-->") {
                self.put(p, q, COMMENT);
                self.put(q, q + 3, COMMENT_END);
                self.m.mode = M_TEXT;
                return q + 3;
            }
            q += 1;
        }
    }

    /// A raw text from `p`, to its element's closing tag.
    #[inline(never)]
    fn raw(&mut self, p: usize) -> usize {
        let b = self.b;
        let n = b.len();
        let mut q = p;
        loop {
            q = find_in(b, q, n, *b"<");
            if q >= n {
                return n;
            }
            if self.at(q + 1) == Some(b'/') {
                let s = q + 2;
                let mut e = s;
                while e < n && CLS[usize::from(b[e])] & C_TAG == 0 {
                    e += 1;
                }
                if hash(&b[s..e]) == self.m.raw {
                    self.m.mode = M_TEXT;
                    self.m.raw = 0;
                    if b[s..e].eq_ignore_ascii_case(b"template") && !self.sv {
                        // its closing tag closes one
                        self.m.tpl = self.m.tpl.saturating_add(1);
                    }
                    return q;
                }
                q = e;
            } else {
                q += 1;
            }
        }
    }

    // ---- a tag ----

    /// A tag's inside from `p`: its attributes, to its `>`.
    #[inline(always)]
    fn tag(&mut self, mut p: usize) -> usize {
        let b = self.b;
        let n = b.len();
        while p < n {
            let c = b[p];
            if blank(c) {
                p += 1;
                continue;
            }
            p = match c {
                b'>' => {
                    self.put(p, p + 1, TAG_END);
                    return self.tag_end(p + 1);
                }
                b'/' => {
                    if self.at(p + 1) == Some(b'>') {
                        self.put(p, p + 2, TAG_END);
                        (self.m.mode, self.m.open) = (M_TEXT, O_NONE);
                        return p + 2;
                    }
                    self.slash(p)
                }
                b'"' | b'\'' => self.quote(p, c),
                // a block's tag's attributes are text
                b'{' if self.sv && !self.in_block_tag() => self.tag_brace(p),
                _ => self.attribute(p),
            };
            if self.m.mode != M_TAG || self.emb != E_NONE {
                return p;
            }
        }
        n
    }

    /// Past a tag's `>`: what it opened.
    #[inline(always)]
    fn tag_end(&mut self, p: usize) -> usize {
        self.m.mode = M_TEXT;
        if self.m.open == O_NONE {
            return p;
        }
        self.opened(p)
    }

    #[cold]
    #[inline(never)]
    fn opened(&mut self, p: usize) -> usize {
        match std::mem::take(&mut self.m.open) {
            e @ E_TS..=E_BLOCK => {
                (self.emb, self.st) = (e, State::default());
                if p < self.b.len() {
                    return self.embedded(p);
                }
            }
            O_RAW => self.m.mode = M_RAW,
            O_TEMPLATE => self.m.tpl = self.m.tpl.saturating_add(1),
            _ => {}
        }
        p
    }

    /// A `/` at `p` in a tag that isn't its `/>`: Svelte's comment among attributes.
    #[cold]
    #[inline(never)]
    fn slash(&mut self, p: usize) -> usize {
        if self.sv && !SOL {
            match self.at(p + 1) {
                Some(b'/') => {
                    self.put(p, self.b.len(), COMMENT);
                    return self.b.len();
                }
                Some(b'*') => {
                    self.put(p, p + 2, COMMENT_BEGIN);
                    self.m.mode = M_TAG_COMMENT;
                    return p + 2;
                }
                _ => {}
            }
        }
        p + 1
    }

    #[cold]
    #[inline(never)]
    fn tag_comment(&mut self, p: usize) -> usize {
        let b = self.b;
        let Some(i) = b[p..].windows(2).position(|w| w == b"*/") else {
            self.put(p, b.len(), COMMENT);
            return b.len();
        };
        self.put(p, p + i, COMMENT);
        self.put(p + i, p + i + 2, COMMENT_END);
        self.m.mode = M_TAG;
        p + i + 2
    }

    /// Whether the tag open is a block's, in Svelte: its attributes hold no expression, as its
    /// compiler reads them.
    #[inline(always)]
    fn in_block_tag(&self) -> bool {
        self.m.open != O_NONE
    }

    /// A quote at `p` opening a plain value.
    #[inline(always)]
    fn quote(&mut self, p: usize, c: u8) -> usize {
        if c == b'"' {
            self.put(p, p + 1, SD_BEGIN);
            self.m.mode = M_DQ;
        } else {
            self.put(p, p + 1, SS_BEGIN);
            self.m.mode = M_SQ;
        }
        p + 1
    }

    /// An attribute at `p`: its name by what it starts with, its `=`, and its value's opening.
    #[inline(always)]
    fn attribute(&mut self, p: usize) -> usize {
        let b = self.b;
        let n = b.len();
        let stop = if self.sv { C_ATTR | C_BRACE } else { C_ATTR };
        let mut e = p;
        let mut colon = 0;
        while e < n && CLS[usize::from(b[e])] & stop == 0 {
            if b[e] == b':' && colon == 0 {
                colon = e;
            }
            e += 1;
        }
        if e == p {
            // a `=` with no name
            return p + 1;
        }
        let mut code = false;
        let mut types = false;
        let mut css = false;
        match b[p] {
            b':' | b'@' | b'#' | b'.' if !self.sv => {
                self.put(p, p + 1, DIR_MARK);
                self.put(p + 1, e, ATTR);
                code = true;
            }
            b'v' if !self.sv && b.get(p + 1) == Some(&b'-') => {
                let leaf = match &b[p + 2..e] {
                    b"if" | b"else-if" | b"else" => DIR_IF,
                    b"for" => DIR_FOR,
                    _ => ATTR,
                };
                self.put(p, e, if SOL { ATTR } else { leaf });
                code = true;
            }
            b's' if &b[p..e] == b"style" => {
                self.put(p, e, ATTR_STYLE);
                css = true;
            }
            b'c' if &b[p..e] == b"class" => self.put(p, e, ATTR_CLASS),
            b'i' if &b[p..e] == b"id" => self.put(p, e, ATTR_ID),
            _ => {
                if colon != 0 && self.sv && !SOL {
                    self.directive(p, colon, e);
                } else {
                    self.put(p, e, ATTR);
                    if self.m.open != O_NONE {
                        types = self.block_attribute(p, e);
                    }
                }
            }
        }
        let mut q = e;
        if q < n && blank(b[q]) {
            q = skip_blanks(b, q);
        }
        if self.at(q) != Some(b'=') {
            return e;
        }
        self.put(q, q + 1, KEY_VALUE);
        q = skip_blanks(b, q + 1);
        match self.at(q) {
            None => n,
            Some(c @ (b'"' | b'\'')) => {
                if code || types {
                    self.put(q, q + 1, CODE_BEGIN);
                    self.m.mode = if c == b'"' { M_CODE_DQ } else { M_CODE_SQ };
                    let st = if types {
                        typescript::host_types()
                    } else {
                        typescript::host_state(false)
                    };
                    return self.quoted_code(q + 1, st);
                }
                let q = self.quote(q, c);
                if css {
                    self.m.mode += M_CSS_DQ - M_DQ;
                    self.rec = hosted::start(false);
                }
                q
            }
            Some(b'>') => q,
            Some(_) => {
                self.m.mode = M_UNQ;
                q
            }
        }
    }

    /// Svelte's `type:name|modifier` in `p..e`, its first `:` at `colon`; another attribute with
    /// a `:` in it.
    #[inline(never)]
    fn directive(&mut self, p: usize, colon: usize, e: usize) {
        let b = self.b;
        let (kind, name) = match &b[p..colon] {
            b"on" | b"bind" | b"class" => (DIR, DIR_ON),
            b"style" => (DIR, ATTR),
            b"use" | b"transition" | b"in" | b"out" | b"animate" => (DIR, DIR_USE),
            b"let" => (DIR_LET, DIR_USE),
            _ => return self.put(p, e, ATTR),
        };
        self.put(p, colon, kind);
        self.put(colon, colon + 1, DIR_SEP);
        let mut s = colon + 1;
        let mut leaf = name;
        while s < e {
            let bar = b[s..e].iter().position(|&c| c == b'|').map_or(e, |i| s + i);
            self.put(s, bar, leaf);
            if bar < e {
                self.put(bar, bar + 1, DIR_SEP);
            }
            s = bar + 1;
            leaf = DIR_MOD;
        }
    }

    /// A block's tag's attribute named in `p..e`: its `lang` or `type`, what the block is read
    /// as, or a script's type parameters (true).
    #[cold]
    #[inline(never)]
    fn block_attribute(&mut self, p: usize, e: usize) -> bool {
        let b = self.b;
        let parameters: &[u8] = if self.sv { b"generics" } else { b"generic" };
        if !matches!(&b[p..e], b"lang" | b"type") {
            return self.m.raw == H_SCRIPT && &b[p..e] == parameters && !SOL;
        }
        let q = skip_blanks(b, e);
        if self.at(q) != Some(b'=') {
            return false;
        }
        let mut s = skip_blanks(b, q + 1);
        s += usize::from(matches!(self.at(s), Some(b'"' | b'\'')));
        let s = s.min(b.len());
        let mut v = s;
        while v < b.len() && (b[v] == b'/' || CLS[usize::from(b[v])] & C_ATTR == 0) {
            v += 1;
        }
        let mut w = &b[s..v];
        for cut in [&b"text/"[..], b"application/", b"x-"] {
            w = w.strip_prefix(cut).unwrap_or(w);
        }
        self.m.open = match (self.m.open, self.m.raw) {
            (O_TEMPLATE, _) if w == b"html" => O_TEMPLATE,
            (O_TEMPLATE | O_MAYBE, _) => O_RAW,
            (O_RAW, _) if self.m.tpl != 0 => O_RAW,
            (E_TS..=O_RAW, H_SCRIPT) => match w {
                b"ts" | b"typescript" => E_TS,
                b"tsx" => E_TSX,
                b"" | b"js" | b"jsx" | b"javascript" | b"ecmascript" | b"babel" | b"module" => E_JS,
                _ => O_RAW,
            },
            (E_TS..=O_RAW, H_STYLE) => match w {
                b"" | b"css" | b"postcss" => E_CSS,
                b"scss" => E_SCSS,
                _ => O_RAW,
            },
            (o, _) => o,
        };
        false
    }

    // ---- values ----

    /// A quoted value's text from `p`, to its quote, a character reference or (Svelte) a `{`.
    #[inline(always)]
    fn value(&mut self, p: usize) -> usize {
        let b = self.b;
        let n = b.len();
        let (q, text, end) = if self.m.mode == M_DQ {
            (b'"', SD, SD_END)
        } else {
            (b'\'', SS, SS_END)
        };
        let at = if self.sv && !self.in_block_tag() {
            find_in(b, p, n, [q, b'&', b'{'])
        } else {
            find_in(b, p, n, [q, b'&'])
        };
        self.put(p, at, text);
        if at >= n {
            return n;
        }
        if b[at] == q {
            self.put(at, at + 1, end);
            self.m.mode = M_TAG;
            return at + 1;
        }
        if b[at] == b'{' {
            self.put(at, at + 1, EMBED_BEGIN);
            return self.code(at + 1, typescript::host_state(false));
        }
        if let Some(e) = self.entity(at, (S_ENTITY, S_ENTITY_MARK)) {
            return e;
        }
        self.put(at, at + 1, text);
        at + 1
    }

    /// An unquoted value from `p`, to a blank or the tag's end; in Svelte, its `{…}` too.
    #[inline(always)]
    fn unquoted(&mut self, p: usize) -> usize {
        let b = self.b;
        let n = b.len();
        let mut e = p;
        while e < n {
            let c = b[e];
            if blank(c) || c == b'>' || (c == b'/' && self.at(e + 1) == Some(b'>')) {
                break;
            }
            if c == b'{' && self.sv && !self.in_block_tag() {
                self.put(p, e, UNQ);
                self.put(e, e + 1, EMBED_BEGIN);
                return self.code(e + 1, typescript::host_state(false));
            }
            e += 1;
        }
        self.put(p, e, UNQ);
        self.m.mode = M_TAG;
        e
    }

    /// A `style="…"`'s declarations from `p`, to its quote or (Svelte) a `{`.
    #[inline(never)]
    fn css_value(&mut self, p: usize) -> usize {
        let b = self.b;
        let n = b.len();
        let (q, end) = if self.m.mode == M_CSS_DQ {
            (b'"', SD_END)
        } else {
            (b'\'', SS_END)
        };
        let e = if self.sv {
            find_in(b, p, n, [q, b'{'])
        } else {
            find_in(b, p, n, [q])
        };
        if e > p {
            let k = hosted::hosted(&b[..e], p, self.out, self.k, &mut self.rec, e < n);
            self.k = k;
        }
        if e >= n {
            return n;
        }
        if b[e] == b'{' {
            self.put(e, e + 1, EMBED_BEGIN);
            return self.code(e + 1, typescript::host_state(false));
        }
        self.put(e, e + 1, end);
        self.m.mode = M_TAG;
        e + 1
    }

    // ---- expressions ----

    /// The line a line before left in an expression ([`E_CODE`]): to its end, the markup after.
    #[inline(never)]
    fn code_line(&mut self) -> usize {
        let st = self.st;
        self.emb = E_NONE;
        if !self.sv || matches!(self.m.mode, M_CODE_DQ | M_CODE_SQ) {
            return if self.m.mode == M_TEXT {
                self.mustache(0, st)
            } else {
                self.quoted_code(0, st)
            };
        }
        if self.m.mode == M_TEXT && matches!(self.m.open, O_EACH | O_AWAIT) {
            return self.split_code(0, st);
        }
        self.code(0, st)
    }

    /// Vue's `{{ … }}` from `from`, in state `st`: its end is the first `}}` in the text.
    #[inline(always)]
    fn mustache(&mut self, from: usize, st: State) -> usize {
        let b = self.b;
        let n = b.len();
        let mut e = from;
        loop {
            e = find_in(b, e, n, *b"}");
            if e >= n {
                return self.vue_code(from, n, st);
            }
            if self.at(e + 1) == Some(b'}') {
                break;
            }
            e += 1;
        }
        self.vue_code(from, e, st);
        self.emb = E_NONE;
        self.put(e, e + 2, MUSTACHE_END);
        e + 2
    }

    /// A Vue directive's value from `from`, in state `st`, to its quote.
    #[inline(always)]
    fn quoted_code(&mut self, from: usize, st: State) -> usize {
        let b = self.b;
        let q = if self.m.mode == M_CODE_DQ {
            b'"'
        } else {
            b'\''
        };
        let e = find_in(b, from, b.len(), [q]);
        let e = self.vue_code(from, e, st);
        if e >= b.len() {
            return e;
        }
        self.emb = E_NONE;
        self.put(e, e + 1, CODE_END);
        self.m.mode = M_TAG;
        e + 1
    }

    /// An expression of Vue's in `from..e`, left open there: `e`.
    #[inline(always)]
    fn vue_code(&mut self, from: usize, e: usize, mut st: State) -> usize {
        self.emb = E_CODE;
        if from == 0 || from < e {
            let stop;
            (self.k, stop) = typescript::hosted(&self.b[..e], from, &mut st, self.out, self.k);
            if stop.is_some() {
                // a `}` of its own too many: the rest is plain
                st = typescript::host_state(false);
            }
        }
        self.leave_code(st);
        e
    }

    /// The state an expression goes on from in the next line: its levels within what the
    /// markup's bytes leave it, or a fresh one.
    #[inline(always)]
    fn leave_code(&mut self, st: State) {
        self.st = if st.depth > CODE_LEVELS {
            typescript::host_state(false)
        } else {
            st
        };
    }

    /// Svelte's `{…}` from `from`, in state `st`, to its `}`.
    #[inline(always)]
    fn code(&mut self, from: usize, mut st: State) -> usize {
        let stop;
        (self.k, stop) = typescript::hosted(self.b, from, &mut st, self.out, self.k);
        if let Some(e) = stop {
            self.emb = E_NONE;
            if self.m.mode == M_TEXT {
                self.m.open = O_NONE;
            }
            return e;
        }
        self.emb = E_CODE;
        self.leave_code(st);
        self.b.len()
    }

    /// A `{` at `p` among a tag's attributes: a spread's, a shorthand's, an `{@attach …}`'s.
    #[inline(always)]
    fn tag_brace(&mut self, p: usize) -> usize {
        self.put(p, p + 1, EMBED_BEGIN);
        let s = skip_blanks(self.b, p + 1);
        if self.at(s) == Some(b'@') && !SOL {
            let e = self.word(s + 1);
            self.put_far(s, e, B_OTHER);
            return self.code(e, typescript::host_state(false));
        }
        self.code(p + 1, typescript::host_state(false))
    }

    /// Where the lowercase word at `s` ends.
    #[inline(always)]
    fn word(&self, mut s: usize) -> usize {
        while s < self.b.len() && self.b[s].is_ascii_lowercase() {
            s += 1;
        }
        s
    }

    /// A `{` at `q` in Svelte's text: a block's tag, or an expression.
    #[inline(always)]
    fn brace(&mut self, q: usize) -> usize {
        let b = self.b;
        self.put(q, q + 1, EMBED_BEGIN);
        let s = skip_blanks(b, q + 1);
        match self.at(s) {
            Some(b'#' | b':' | b'@') => self.block_tag(s),
            Some(b'/') if !matches!(self.at(s + 1), Some(b'/' | b'*')) => self.block_tag(s),
            _ => self.code(q + 1, typescript::host_state(false)),
        }
    }

    /// A block's tag from its mark at `s`: its word, and what comes after it.
    #[inline(never)]
    fn block_tag(&mut self, s: usize) -> usize {
        let b = self.b;
        let mut e = self.word(s + 1);
        let mut open = O_NONE;
        let leaf = match (b[s], &b[s + 1..e]) {
            (b':', b"else") => {
                let i = skip_blanks(b, e);
                let w = self.word(i);
                if &b[i..w] == b"if" {
                    e = w;
                }
                B_IF
            }
            (_, b"if") => B_IF,
            (m, b"each") => {
                open = if m == b'#' { O_EACH } else { O_NONE };
                B_EACH
            }
            (m, b"await") => {
                open = if m == b'#' { O_AWAIT } else { O_NONE };
                B_AWAIT
            }
            (b':', b"then" | b"catch") => B_AWAIT,
            (b'@', b"const") => B_CONST,
            (_, b"snippet") => B_SNIPPET,
            _ => B_OTHER,
        };
        self.put(s, e, leaf);
        let r = skip_blanks(b, e);
        if self.at(r) == Some(b'}') {
            self.put(r, r + 1, EMBED_END);
            return r + 1;
        }
        if SOL {
            return self.code(e, typescript::host_state(false));
        }
        if open != O_NONE {
            self.m.open = open;
            return self.split_code(e, typescript::host_state(false));
        }
        if leaf == B_SNIPPET {
            let mut e = r;
            while e < b.len() && !matches!(b[e], b'(' | b'<' | b'}') && !blank(b[e]) {
                e += 1;
            }
            self.put(r, e, SNIPPET_NAME);
            return self.code(e, typescript::host_state(true));
        }
        self.code(e, typescript::host_state(false))
    }

    /// An `{#each …}`'s or an `{#await …}`'s expression from `from`, in state `st`: its `as`,
    /// `then` or `catch` is the block's, and what it binds comes after. `as` is TypeScript's too
    /// (`{#each x as T[] as y}`), so the last one is the block's.
    #[inline(never)]
    fn split_code(&mut self, mut from: usize, mut st: State) -> usize {
        // the brackets a line before left open first: the word is outside them
        while st.depth > HOST_DEPTH {
            let (_, close) = split(self.b, from, O_NONE);
            if close >= self.b.len() {
                return self.code(from, st);
            }
            let b = &self.b[..close + 1];
            let stop;
            (self.k, stop) = typescript::hosted(b, from, &mut st, self.out, self.k);
            from = close + 1;
            if let Some(e) = stop {
                self.m.open = O_NONE;
                return e;
            }
        }
        if let (Some((s, e)), _) = split(self.b, from, self.m.open) {
            if s > from {
                (self.k, _) = typescript::hosted(&self.b[..s], from, &mut st, self.out, self.k);
            }
            let leaf = if self.m.open == O_EACH {
                B_EACH
            } else {
                B_AWAIT
            };
            self.put(s, e, leaf);
            self.m.open = O_NONE;
            return self.code(e, typescript::host_state(false));
        }
        self.code(from, st)
    }

    // ---- the blocks ----

    /// The line from `from` in a `<script>`'s or a `<style>`'s language: to its closing tag, the
    /// markup's from there.
    #[inline(never)]
    fn embedded(&mut self, from: usize) -> usize {
        let b = self.b;
        let n = b.len();
        let e = self.emb;
        let close = find_close(b, from, closer(e));
        let piece = &b[from..close.unwrap_or(n)];
        // a closing tag's indentation is no line of the language's
        if close.is_none() || piece.iter().any(|&c| !blank(c)) {
            let (st, out) = (&mut self.st, &mut *self.out);
            if K::RUNS {
                self.k.host(from, 0, &mut |rules, runs| {
                    embed_runs(e, piece, st, out, rules, runs);
                });
            } else {
                self.k.close(out);
                embed_spans(e, piece, from, st, out);
                self.k.open(out, 16);
            }
        }
        if close.is_some() {
            self.emb = E_NONE;
            self.m = Markup::default();
        }
        close.unwrap_or(n)
    }
}

/// The word that is a block's own (`open`: an `{#each}`'s last `as`, an `{#await}`'s `then` or
/// `catch`) in `b` from `from`, outside brackets and strings, and where the bracket closing what
/// is open at `from` stands: `b`'s length where none does, or none in [`SPLIT`] bytes.
fn split(b: &[u8], from: usize, open: u8) -> (Option<(usize, usize)>, usize) {
    let n = b.len().min(from + SPLIT);
    let mut depth = 0u32;
    let mut found = None;
    let mut p = from;
    while p < n {
        match b[p] {
            b'(' | b'[' | b'{' => depth += 1,
            b')' | b']' | b'}' => {
                if depth == 0 {
                    return (found, p);
                }
                depth -= 1;
            }
            c @ (b'"' | b'\'' | b'`') => {
                p += 1;
                while p < n && b[p] != c {
                    p += if b[p] == b'\\' { 2 } else { 1 };
                }
            }
            c if NAME[usize::from(c)] => {
                let s = p;
                while p < n && NAME[usize::from(b[p])] {
                    p += 1;
                }
                let alone = depth == 0
                    && (s == 0 || blank(b[s - 1]) || matches!(b[s - 1], b')' | b']' | b'}'))
                    && b.get(p)
                        .is_none_or(|&c| blank(c) || matches!(c, b'{' | b'[' | b'}'));
                if alone {
                    match (open, &b[s..p]) {
                        (O_EACH, b"as") => found = Some((s, p)),
                        (O_AWAIT, b"then" | b"catch") => return (Some((s, p)), b.len()),
                        _ => {}
                    }
                }
                continue;
            }
            _ => {}
        }
        p += 1;
    }
    (found, b.len())
}

// the kinds stand apart
const _: () = assert!(
    typescript::KINDS_END <= HOST
        && LEAVES.len() <= (CSS - HOST) as usize
        && crate::css::own::KINDS_END <= SCSS - CSS
        && crate::css::own::SCSS_KINDS_END <= JS - SCSS
        && crate::javascript::KINDS_END <= 0x1000
);
