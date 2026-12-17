//! Vue's and Svelte's scanner's tests (X-198): what each construct reads as, each departure from
//! bat's grammars among them, the state across lines, a block against its lines, linear time on
//! long lines.

use super::*;
use crate::Lang;
use crate::tests::marked;

/// Each line of `text` lexed alone from the state the one before left: its spans (checked in
/// order, on the line) and the state after it.
fn lines(text: &str, sv: bool) -> Vec<(Vec<Span>, State)> {
    let mut state = State::default();
    let mut out = Vec::new();
    for l in text.lines() {
        let mut spans = Vec::new();
        line(l.as_bytes(), &mut state, &mut Out::new(&mut spans), sv);
        let mut at = 0;
        for s in &spans {
            assert!(
                s.start as usize >= at && s.end >= s.start && s.end as usize <= l.len(),
                "{l:?}: {spans:?}"
            );
            at = s.end as usize;
        }
        out.push((spans, state));
    }
    out
}

/// Every `text` in the `lines` of `lang` has `scope` as its last, and there is one.
#[track_caller]
fn has_in(lang: Lang, lines: &[&str], text: &str, scope: &str) {
    let got = marked(lang, lines);
    let last = |s: &str| s.rsplit(' ').next().unwrap_or("").to_owned();
    assert!(
        got.iter().any(|(t, s)| *t == text && last(s) == scope),
        "{text:?} as {scope:?} in {got:#?}"
    );
    assert!(
        got.iter().all(|(t, s)| *t != text || last(s) == scope),
        "every {text:?} as {scope:?} in {got:#?}"
    );
}

/// [`has_in`] for Vue, in a `<template>`.
#[track_caller]
fn vue(lines: &[&str], text: &str, scope: &str) {
    let mut all = vec!["<template>"];
    all.extend(lines);
    has_in(Lang::Vue, &all, text, scope);
}

#[track_caller]
fn svelte(lines: &[&str], text: &str, scope: &str) {
    has_in(Lang::Svelte, lines, text, scope);
}

/// No token of `lines` is `text`: it stays plain.
#[track_caller]
fn plain(lang: Lang, lines: &[&str], text: &str) {
    let got = marked(lang, lines);
    assert!(
        got.iter().all(|(t, _)| *t != text),
        "{text:?} plain in {got:#?}"
    );
}

const READWRITE: &str = "variable.other.readwrite.ts";
const ATTR_NAME: &str = "entity.other.attribute-name.html";

/// A block's lines are the language's its `lang` or `type` names, to its first closing tag.
#[test]
fn blocks_by_their_lang() {
    for lang in [Lang::Vue, Lang::Svelte] {
        for (tag, word, scope) in [
            ("<script>", "const", "storage.type.js"),
            ("<script lang=\"ts\">", "const", "storage.type.ts"),
            ("<script lang='ts' setup>", "const", "storage.type.ts"),
            ("<script setup lang=ts>", "const", "storage.type.ts"),
            (
                "<script type=\"text/typescript\">",
                "const",
                "storage.type.ts",
            ),
            ("<script lang=\"tsx\">", "const", "storage.type.ts"),
            ("<script type=\"module\">", "const", "storage.type.js"),
            ("<script type=\"text/babel\">", "const", "storage.type.js"),
        ] {
            has_in(lang, &[tag, "const a = 1", "</script>"], word, scope);
        }
        let color = "support.type.property-name.css";
        for tag in ["<style>", "<style scoped>", "<style lang=\"postcss\">"] {
            has_in(lang, &[tag, "a { color: red }", "</style>"], "color", color);
        }
        let scss = ["<style lang=\"scss\">", "$a: 1; // b", "</style>"];
        has_in(lang, &scss, "$", "punctuation.definition.variable.sass");
        // no lexer of ada's: plain
        for (tag, close) in [
            ("<script lang=\"coffee\">", "</script>"),
            ("<style lang=\"less\">", "</style>"),
            ("<style lang=\"stylus\">", "</style>"),
        ] {
            plain(lang, &[tag, "a { color: red }", close], "color");
        }
        // the first closing tag, in a string too, as the compilers cut it
        let cut = ["<script>", "a = '</script>' <b>", "<i>x</i>"];
        has_in(lang, &cut, "b", "entity.name.tag.inline.any.html");
        // not a longer name's
        let longer = ["<script>", "a = '</scripty>'", "let b"];
        has_in(lang, &longer, "let", "storage.type.js");
        // the closing tag after code on its line, and one line's block
        let one = ["<script>let a</script><style>b { top: 0 }</style>"];
        has_in(lang, &one, "let", "storage.type.js");
        has_in(lang, &one, "top", color);
    }
}

/// `generic` and `generics` are type parameters; a block's tag's other attributes are text, in
/// Svelte too.
#[test]
fn type_parameters_of_a_script() {
    for (lang, name) in [(Lang::Vue, "generic"), (Lang::Svelte, "generics")] {
        let tag =
            format!("<script lang=\"ts\" {name}=\"T extends {{ a: string }}, U\" x=\"{{b}}\">");
        let l = [tag.as_str(), "let c", "</script>"];
        has_in(lang, &l, "extends", "storage.modifier.ts");
        has_in(lang, &l, "string", "support.type.primitive.ts");
        has_in(lang, &l, "T", "entity.name.type.ts");
        has_in(lang, &l, "U", "entity.name.type.ts");
        has_in(lang, &l, "{b}", "string.quoted.double.html");
        has_in(lang, &l, "let", "storage.type.ts");
        // over lines
        let l = [
            "<script",
            "  lang=\"ts\"",
            &format!("  {name}=\""),
            "    T extends string,",
            "  \"",
            ">",
            "let c",
        ];
        has_in(lang, &l, "extends", "storage.modifier.ts");
        has_in(lang, &l, "let", "storage.type.ts");
    }
}

/// Vue's `{{ … }}`: TypeScript to the first `}}`, over lines too; only in a template.
#[test]
fn mustaches() {
    let l = ["a {{ b as string }} c {d} {{ e", "  + f }} g }}"];
    for name in ["b", "e", "f"] {
        vue(&l, name, READWRITE);
    }
    vue(&l, "as", "keyword.control.as.ts");
    vue(&l, "{{", "punctuation.definition.template.begin.html");
    vue(&l, "}}", "punctuation.definition.template.end.html");
    let mut all = vec!["<template>"];
    all.extend(l);
    for name in ["c", "d", "g"] {
        plain(Lang::Vue, &all, name);
    }
    // an attribute's value has none
    vue(
        &["<p title=\"{{ a }}\">"],
        "{{ a }}",
        "string.quoted.double.html",
    );
}

/// Vue's directives: their marks, their values' code to the quote, the conditions' and loops' a
/// keyword's color (a departure: bat's are attributes).
#[test]
fn directives() {
    let l = [
        "<p v-if=\"a\" v-for='b of c' :d=\"e\" @f.g=\"h(1)\" #i=\"{ j }\" v-model:k=\"m\" v-else>",
    ];
    vue(&l, "v-if", "keyword.control.conditional.vue");
    vue(&l, "v-else", "keyword.control.conditional.vue");
    vue(&l, "v-for", "keyword.control.loop.vue");
    vue(&l, "of", "keyword.operator.expression.of.ts");
    for mark in [":", "@", "#"] {
        vue(&l, mark, "punctuation.definition.attribute.html");
    }
    for name in ["d", "f.g", "i", "v-model:k"] {
        vue(&l, name, ATTR_NAME);
    }
    for name in ["a", "b", "c", "e", "j", "m"] {
        vue(&l, name, READWRITE);
    }
    vue(&l, "h", "entity.name.function.ts");
    // over lines, a quote of the other kind in it
    let l = ["<p :a=\"{", "  b: 'c',", "}\" d='e'>f"];
    vue(&l, "c", "string.quoted.single.ts");
    vue(&l, "e", "string.quoted.single.html");
}

/// Vue's root holds blocks: one that isn't HTML's is a tool's, its text raw; a template's nested
/// ones are counted.
#[test]
fn vues_root() {
    let docs = [
        "<docs>",
        "a <b>c</b> {{ d }}",
        "</docs>",
        "<style>",
        "e { top: 0 }",
    ];
    plain(Lang::Vue, &docs, "b");
    plain(Lang::Vue, &docs, "d");
    has_in(Lang::Vue, &docs, "top", "support.type.property-name.css");
    let pug = ["<template lang=\"pug\">", "p {{ a }}", "</template>", "<i>"];
    plain(Lang::Vue, &pug, "a");
    has_in(Lang::Vue, &pug, "i", "entity.name.tag.inline.any.html");
    let nested = [
        "<template><template #a><template /></template>",
        "<docs>{{ b }}</docs></template>",
        "<docs>{{ c }}</docs>",
    ];
    has_in(Lang::Vue, &nested, "b", READWRITE);
    plain(Lang::Vue, &nested, "c");
    // a snippet's root: a component's tag, a custom element's
    has_in(Lang::Vue, &["<a-b>{{ c }}</a-b>"], "c", READWRITE);
    has_in(Lang::Vue, &["<Ab>{{ c }}</Ab>"], "c", READWRITE);
}

/// Svelte's blocks: their words, what they bind, in text alone.
#[test]
fn svelte_blocks() {
    let l = [
        "{#if a}b{:else if c}{:else}{/if}",
        "{#each d as e, f (e.g)}{/each}",
        "{#await h then i}{:catch j}{/await}",
        "{#key k}{/key} {@html m} {@const n = 1}",
    ];
    for word in ["#if", ":else if", ":else", "/if"] {
        svelte(&l, word, "keyword.control.conditional.svelte");
    }
    for word in ["#each", "as", "/each"] {
        svelte(&l, word, "keyword.control.loop.svelte");
    }
    for word in ["#await", "then", ":catch", "/await"] {
        svelte(&l, word, "keyword.control.await.svelte");
    }
    svelte(&l, "#key", "keyword.other.svelte");
    svelte(&l, "@html", "keyword.other.svelte");
    svelte(&l, "@const", "storage.type.svelte");
    for name in ["a", "c", "d", "f", "h", "i", "j", "k", "m", "n"] {
        svelte(&l, name, READWRITE);
    }
}

/// An `{#each}`'s `as` is the last one outside brackets and strings, TypeScript's the others; on
/// a later line too.
#[test]
fn eachs_own_as() {
    let mark = |l: &[&str]| -> Vec<String> {
        marked(Lang::Svelte, l)
            .iter()
            .filter(|(t, _)| *t == "as")
            .map(|(_, s)| s.rsplit(' ').next().unwrap().to_owned())
            .collect()
    };
    let (own, ts) = ("keyword.control.loop.svelte", "keyword.control.as.ts");
    assert_eq!(mark(&["{#each a as b[] as c}"]), [ts, own]);
    assert_eq!(mark(&["{#each (a as b) as { c }}"]), [ts, own]);
    assert_eq!(mark(&["{#each f(' as ') as c}"]), [own]);
    assert_eq!(mark(&["{#each [", "  a as b", "] as c}"]), [ts, own]);
    assert_eq!(mark(&["{#each [{", "a: 1 }, f(b", ")] as c}"]), [own]);
    assert_eq!(mark(&["{#each a", "  as b}"]), [own]);
    assert_eq!(mark(&["{(a as b)}"]), [ts]);
}

/// A snippet's name and parameters.
#[test]
fn snippets() {
    let l = ["{#snippet a(b: string, { c } = {})}{@render a(d)}{/snippet}e"];
    svelte(&l, "#snippet", "storage.type.function.svelte");
    svelte(&l, "/snippet", "storage.type.function.svelte");
    svelte(&l, "b", "variable.parameter.ts");
    svelte(&l, "c", "variable.parameter.ts");
    svelte(&l, "string", "support.type.primitive.ts");
    svelte(&l, "@render", "keyword.other.svelte");
    svelte(&l, "d", READWRITE);
    plain(Lang::Svelte, &l, "e");
    let typed = ["{#snippet a<T>(b: T)}{/snippet}"];
    svelte(&typed, "T", "entity.name.type.ts");
    svelte(&typed, "b", "variable.parameter.ts");
}

/// Svelte's `{…}` ends at its own `}`: an object's, a string's and a regex's don't end it; in a
/// tag, a quoted and an unquoted value, a `style`'s CSS.
#[test]
fn svelte_expressions() {
    let l = ["{f({ a: \"}\" }, /}/)}b<p {c} {...d} e={g} h=\"i{j}k\" l=m{n}o>"];
    for name in ["c", "d", "g", "j", "n"] {
        svelte(&l, name, READWRITE);
    }
    svelte(&l, "i", "string.quoted.double.html");
    svelte(&l, "k", "string.quoted.double.html");
    svelte(&l, "m", "string.unquoted.html");
    svelte(&l, "o", "string.unquoted.html");
    plain(Lang::Svelte, &l, "b");
    let l = ["<p style=\"color: {a}; top: 0\" class={'b'}>", "<i>"];
    svelte(&l, "a", READWRITE);
    svelte(&l, "color", "support.type.property-name.css");
    svelte(&l, "top", "support.type.property-name.css");
    svelte(&l, "i", "entity.name.tag.inline.any.html");
    // a handler over lines, back in its tag
    let l = ["<p a={() => {", "  b()", "}} c=\"d\">"];
    svelte(&l, "b", "entity.name.function.ts");
    svelte(&l, "c", ATTR_NAME);
}

/// Svelte's directives, modifiers and comments among a tag's attributes.
#[test]
fn svelte_tags() {
    let l = [
        "<p on:a|once={b} bind:c use:d style:e={f} g:h {@attach i} // j",
        "/* k",
        "m */ n>",
    ];
    for name in ["on", "bind", "use", "style"] {
        svelte(&l, name, "support.function.svelte");
    }
    svelte(&l, "once", "support.constant.svelte");
    svelte(&l, "d", "variable.other.readwrite.svelte");
    svelte(&l, "e", "entity.other.attribute-name.html");
    svelte(&l, "g:h", ATTR_NAME);
    svelte(&l, "@attach", "keyword.other.svelte");
    svelte(&l, "// j", "comment.block.html");
    svelte(&l, " k", "comment.block.html");
    svelte(&l, "n", ATTR_NAME);
}

/// The markup both share: comments, entities, components, a `<` that opens nothing.
#[test]
fn markup() {
    for lang in [Lang::Vue, Lang::Svelte] {
        let l = [
            "<div><!-- a",
            "{b} --> 1 < 2 &amp; &#x1F; &no <Cd e=\"&lt;\" f=g/>",
            "<!doctype html>",
        ];
        has_in(lang, &l, " a", "comment.block.html");
        has_in(lang, &l, "{b} ", "comment.block.html");
        has_in(lang, &l, "amp", "constant.character.entity.html");
        has_in(lang, &l, "1F", "constant.character.entity.html");
        has_in(lang, &l, "lt", "constant.character.entity.html");
        has_in(lang, &l, "Cd", "support.class.component.html");
        has_in(lang, &l, "g", "string.unquoted.html");
        has_in(lang, &l, "doctype", "keyword.declaration.doctype.html");
        plain(lang, &l, "no");
        plain(lang, &l, "2");
    }
}

/// Text that leaves every mode, every language and every open construct at a line's end, and
/// expressions nested past the levels kept.
fn corners() -> String {
    let mut t = String::new();
    for lang in ["ts", "tsx", "js", "scss", "css", "less", ""] {
        for tag in ["script", "style"] {
            t.push_str(&format!(
                "<{tag} lang=\"{lang}\">\n\na {{ b: `c\n${{d\n}} e`; /* f\n*/ }}\n  </{tag}>g\n"
            ));
        }
    }
    let open = [
        "<template>",
        "<p a=\"b",
        "c {d",
        "}\" e='f",
        "' style=\"top:",
        "0; /* x",
        "*/\" style='a: {b",
        "}' :g=\"h(",
        "[{ i: `j",
        "${k",
        "}` }])\" @m='n",
        "' o={p(",
        ")} /* q",
        "*/ r=s{t",
        "}>",
        "{{ u(",
        ") }} <!-- v",
        "--> {#each w",
        " as x}{#await y",
        " then z}{#snippet a(b,",
        " c)} {@html",
        " d} {e",
        "}</template>",
        "<docs>",
        "{{ f",
        "</docs>",
        "<script",
        " lang=\"ts\" generic=\"T,",
        " U\" generics='V",
        "'>",
        "let a = {",
        "}</script>",
        "<textarea>&amp;",
        "</textarea><x-y lang='z'",
        ">",
        "</x-y>",
    ];
    // each from where the ones before leave it, at two places in the cycle
    for i in 0..open.len() * 2 {
        t.push_str(open[i % open.len()]);
        t.push('\n');
        if i % 5 == 0 {
            t.push_str("}\"'}}-->\n");
        }
    }
    for deep in ["{{ ", "{", "<p :a=\"", "<p a={"] {
        for n in [10, 17, 18, 19, 30, 300] {
            t.push_str("<template>\n");
            t.push_str(deep);
            t.push_str(&"([{`${".repeat(n));
            t.push_str("\na\n");
            t.push_str(&"}`}])".repeat(n));
            t.push_str("\nb }} \"> c\n}\n</template>\n");
        }
    }
    t.push_str(&"<template>\n".repeat(300));
    t.push_str(&"</template>\n".repeat(301));
    t
}

/// A block lexes as its lines do one at a time, its spans and its runs.
#[test]
fn a_block_lexes_as_its_lines() {
    let text = corners();
    for sv in [false, true] {
        let one = lines(&text, sv);
        let (mut state, mut all, mut v) = (State::default(), Vec::new(), Vec::new());
        block(
            &mut state,
            &mut v,
            &mut |c| {
                for l in text.lines() {
                    all.push(c.next(l.as_bytes()).to_vec());
                }
                None
            },
            sv,
        );
        for ((l, a), (b, _)) in text.lines().zip(&all).zip(&one) {
            assert_eq!(a, b, "{l:?}");
        }
        assert_eq!(state, one.last().unwrap().1);
        let langs: Vec<u8> = one.iter().map(|(_, s)| embed_of(s).0).collect();
        for e in E_NONE..=E_CODE {
            assert!(langs.contains(&e), "a line ends in {e}");
        }
    }
}

/// The runs of a block's lines, however many are asked for at a time, are the spans'.
#[test]
fn runs_are_the_spans() {
    let text = corners();
    for lang in [Lang::Vue, Lang::Svelte] {
        let (mut state, mut spans, mut want) = (State::default(), Vec::new(), Vec::new());
        let names = Default::default();
        let mut rules = crate::tests::Rec::new(lang, std::rc::Rc::clone(&names));
        for l in text.split('\n') {
            crate::lex(lang, l, &mut state, &mut spans);
            let mut joined: Vec<(u32, u32, u16)> = Vec::new();
            for s in &spans {
                match joined.last_mut() {
                    Some(j) if j.1 == s.start && j.2 == s.kind => j.1 = s.end,
                    _ => joined.push((s.start, s.end, s.kind)),
                }
            }
            want.push(joined);
        }
        for max in [1, 2, 7, usize::MAX] {
            let (mut st, mut buf, mut got) = (State::default(), String::new(), Vec::new());
            let mut at = Some(0);
            while let Some(p) = at {
                let (mut runs, mut ends) = (Vec::new(), Vec::new());
                at = crate::lex_lines_runs(
                    lang,
                    &text[p..],
                    max,
                    &mut st,
                    (&mut spans, &mut buf),
                    None,
                    &mut rules,
                    &mut runs,
                    &mut ends,
                )
                .map(|q| p + q);
                let mut from = 0;
                for &e in &ends {
                    let (mut line, mut s) = (Vec::new(), 0);
                    for r in &runs[from..e as usize] {
                        if r.rule.0 != crate::Rule::NONE {
                            let (_, kind) = names.borrow()[usize::from(r.rule.0)];
                            line.push((s, r.end, kind));
                        }
                        s = r.end;
                    }
                    got.push(line);
                    from = e as usize;
                }
            }
            for (i, l) in text.split('\n').enumerate() {
                assert_eq!(
                    got[i], want[i],
                    "{lang:?}, {max} at a time, line {i}: {l:?}"
                );
            }
            assert_eq!(st, state, "{lang:?}, {max} at a time");
        }
    }
}

/// Each construct repeated on one long line lexes in linear time.
#[test]
#[cfg_attr(miri, ignore)]
fn long_lines_are_linear() {
    for unit in [
        "<",
        "</",
        "<a",
        "<a ",
        "<a>",
        "<a b",
        "<a b=",
        "<a b=\"",
        "<a b='c'",
        "&",
        "&amp",
        "&#",
        "<!--",
        "<!-- --",
        "-->",
        "<!a ",
        "{",
        "{{",
        "{{ a",
        "{{ a }}",
        "}}",
        "}",
        "{a}",
        "{a",
        "{#each ",
        "{#each a as b}",
        "{#each /'\"/}",
        "{#each 'a",
        "{#each (",
        "{#await a then b}",
        "{#if a}",
        "{#snippet a(",
        "{#snippet a<",
        "{@html a}",
        "{:else if ",
        "{/",
        "<p {",
        "<p {@",
        "<p a={b}",
        "<p a=b{c}",
        "<p style=\"a:{b}",
        "<p style=\"",
        " style='a: b'",
        "<p on:a|b|",
        "a:b|",
        "<p /* ",
        "/* */",
        "<p // ",
        "<p :a=\"b\"",
        "<p :a=\"",
        "<p @a='",
        " v-if='a' ",
        "<script>",
        "<script></script>",
        "<script lang=",
        "<script lang='ts'>`",
        "</script",
        "<style>a{",
        "<style></style>",
        "<docs>",
        "<docs></docs>",
        "<template>",
        "</template>",
        "<a-b lang='c'>",
        "<script generic=\"T<",
        "<script generics='",
        "\"",
        "'",
        "`",
        "${",
        "é",
        "{é",
        "\\",
    ] {
        for head in ["", "<template>"] {
            let short = format!("{head}{}", unit.repeat(2000));
            let long = format!("{head}{}", unit.repeat(8000));
            for sv in [false, true] {
                crate::tests::assert_linear(
                    unit,
                    || drop(lines(&short, sv)),
                    || drop(lines(&long, sv)),
                );
            }
        }
    }
}

/// A long script handed over a few lines at a time is searched for its end a window at a time.
#[test]
#[cfg_attr(miri, ignore)]
fn a_long_script_a_piece_at_a_time_is_linear() {
    let run = |text: &str| {
        let names = Default::default();
        let mut rules = crate::tests::Rec::new(Lang::Vue, names);
        let (mut st, mut spans, mut buf) = (State::default(), Vec::new(), String::new());
        let mut at = Some(0);
        while let Some(p) = at {
            let (mut runs, mut ends) = (Vec::new(), Vec::new());
            at = crate::lex_lines_runs(
                Lang::Vue,
                &text[p..],
                500,
                &mut st,
                (&mut spans, &mut buf),
                None,
                &mut rules,
                &mut runs,
                &mut ends,
            )
            .map(|q| p + q);
        }
    };
    let text = |n: usize| format!("<script>\n{}</script>\n", "let a = 1 < 2;\n".repeat(n));
    let (short, long) = (text(20_000), text(80_000));
    crate::tests::assert_linear("a long script", || run(&short), || run(&long));
}
