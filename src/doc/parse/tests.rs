//! What markdown means to ada: its blocks, runs, lines and ids.

use super::super::*;
use super::*;
use crate::doc::embed;
use crate::doc::embed::Embed;

fn kinds(blocks: &[Block]) -> Vec<&'static str> {
    blocks
        .iter()
        .map(|b| match &b.kind {
            BlockKind::Heading { .. } => "heading",
            BlockKind::Paragraph(_) => "paragraph",
            BlockKind::List(_) => "list",
            BlockKind::Quote { .. } => "quote",
            BlockKind::Code(_) => "code",
            BlockKind::Table(_) => "table",
            BlockKind::Image { .. } => "image",
            BlockKind::Math(_) => "math",
            BlockKind::Rule => "rule",
            BlockKind::Html(_) => "html",
            BlockKind::FootnoteDefs => "footnotes",
            BlockKind::Properties(_) => "properties",
            BlockKind::Embed(_) => "embed",
        })
        .collect()
}

fn list(b: &Block) -> &List {
    match &b.kind {
        BlockKind::List(l) => l,
        _ => panic!("not a list"),
    }
}

/// A paragraph's or heading's text.
fn shown(doc: &Doc, b: &Block) -> String {
    match &b.kind {
        BlockKind::Paragraph(inlines) | BlockKind::Heading { inlines, .. } => {
            doc.plain_text(inlines)
        }
        _ => panic!("no inlines"),
    }
}

#[test]
fn wikilinks_with_empty_text_stay_markdown() {
    // pulldown-cmark#1102, fixed in 0.13.5: each `[[a|]]` doubled the events, so 40 of them
    // went over `max_events` and the text showed as plain
    let text = "[[a|]] ".repeat(40);
    let doc = parse(&text);
    assert_eq!(kinds(&doc.blocks), ["paragraph"]);
    assert_eq!(doc.links.len(), 40);
}

#[test]
fn a_blank_line_after_a_link_reference_item_stays_markdown() {
    // pulldown-cmark#1129, fixed in 0.13.5: `into_offset_iter` unwrapped an empty tight
    // paragraph, and the caught panic showed the text as plain
    for (text, kind) in [
        ("- [o]:u\n    \t", "list"),
        ("> - [o]:u\n>     \t", "quote"),
        ("+\t[\0]:d\n\u{b}", "list"),
    ] {
        let doc = parse(text);
        assert_eq!(kinds(&doc.blocks), [kind], "{text:?}");
    }
}

#[test]
fn runs_hold_their_text_as_ranges_of_the_docs() {
    let doc = parse(
        "# Head `x`\n\na ![alt *em*\nnext](i.png) b[^n]\\\nc<br>d\n\n![lone](j.png)\n\n[^n]: note\n",
    );
    let BlockKind::Heading { inlines, .. } = &doc.blocks[0].kind else {
        panic!()
    };
    assert_eq!(doc.plain_text(inlines), "Head x");
    assert_eq!(&*doc.anchors[0].text, "Head x");
    let BlockKind::Paragraph(inl) = &doc.blocks[1].kind else {
        panic!()
    };
    let runs: Vec<_> = doc
        .runs(inl)
        .iter()
        .map(|r| (doc.run_text(r), r.kind()))
        .collect();
    assert_eq!(
        runs,
        [
            ("a ", RunKind::Text),
            // the alt's markup and break flattened, as it was written into the text
            ("alt em next", RunKind::InlineImage(0)),
            (" b", RunKind::Text),
            ("", RunKind::FootnoteRef(0)),
            ("", RunKind::HardBreak),
            ("c", RunKind::Text),
            ("", RunKind::HardBreak),
            ("d", RunKind::Text),
        ]
    );
    assert!(matches!(&doc.blocks[2].kind, BlockKind::Image { alt, .. } if &**alt == "lone"));
    let BlockKind::Paragraph(note) = &doc.footnotes[0].blocks[0].kind else {
        panic!()
    };
    assert_eq!(doc.plain_text(note), "note");
}

#[test]
fn each_paragraphs_and_cells_runs_are_one_range_of_the_docs() {
    let doc =
        parse("a *b*\n\n![lone](i.png)\n\n| h | i |\n|---|---|\n| 1 | |\n| 3 | 4 | 5 |\n\nc\n");
    let texts =
        |inl: &Inlines| -> Vec<&str> { doc.runs(inl).iter().map(|r| doc.run_text(r)).collect() };
    let BlockKind::Paragraph(a) = &doc.blocks[0].kind else {
        panic!()
    };
    assert_eq!(texts(a), ["a ", "b"]);
    let BlockKind::Table(t) = &doc.blocks[2].kind else {
        panic!()
    };
    let row =
        |r: &TableRow| -> Vec<String> { t.cells(r).iter().map(|c| doc.plain_text(c)).collect() };
    assert_eq!(row(&t.header), ["h", "i"]);
    assert_eq!(row(&t.rows[0]), ["1", ""]);
    // a cell past the alignment row's columns is dropped, as GitHub has it
    assert_eq!(row(&t.rows[1]), ["3", "4"]);
    assert_eq!(t.cells.len(), 6);
    let BlockKind::Paragraph(c) = &doc.blocks[3].kind else {
        panic!()
    };
    assert_eq!(texts(c), ["c"]);
    // the lone image's runs went with its paragraph
    assert_eq!(doc.runs.len(), 2 + 5 + 1);
}

#[test]
fn inline_markup_is_resolved_into_runs() {
    let doc = parse("some **bold** and _emph_ and `code`\n");
    let BlockKind::Paragraph(inl) = &doc.blocks[0].kind else {
        panic!()
    };
    let runs: Vec<_> = doc
        .runs(inl)
        .iter()
        .map(|r| (doc.run_text(r), r.style))
        .collect();
    assert_eq!(
        runs,
        [
            ("some ", InlineStyle::NONE),
            ("bold", InlineStyle::STRONG),
            (" and ", InlineStyle::NONE),
            ("emph", InlineStyle::EMPH),
            (" and ", InlineStyle::NONE),
            ("code", InlineStyle::CODE),
        ]
    );
}

#[test]
fn line_ranges() {
    let doc = parse("# Title\n\npara one\npara two\n\n```rust\nfn x() {}\n```\n");
    assert_eq!(kinds(&doc.blocks), ["heading", "paragraph", "code"]);
    assert_eq!(doc.blocks[0].src, LineRange::new(1, 1));
    assert_eq!(doc.blocks[1].src, LineRange::new(3, 4));
    assert_eq!(doc.blocks[2].src, LineRange::new(6, 8));
    let BlockKind::Code(code) = &doc.blocks[2].kind else {
        panic!()
    };
    assert_eq!(code.first_line, 7);
    assert_eq!(code.lang.as_deref(), Some("rust"));
    assert_eq!(code.lines().collect::<Vec<_>>(), ["fn x() {}"]);
    let BlockKind::Paragraph(inl) = &doc.blocks[1].kind else {
        panic!()
    };
    assert_eq!(doc.runs(inl).last().map(|r| r.src_line), Some(4));
}

#[test]
fn tight_and_loose_lists() {
    let doc = parse("- a\n- b\n  - nested\n\n1. x\n\n2. y\n");
    assert_eq!(kinds(&doc.blocks), ["list", "list"]);
    let tight = list(&doc.blocks[0]);
    assert!(tight.tight);
    assert_eq!(kinds(&tight.items[1].blocks), ["paragraph", "list"]);
    let loose = list(&doc.blocks[1]);
    assert!(!loose.tight);
    assert_eq!(loose.start, Some(1));
}

#[test]
fn task_items() {
    let doc = parse("- [x] done\n- [ ] open\n- plain\n");
    let tasks: Vec<_> = list(&doc.blocks[0]).items.iter().map(|i| i.task).collect();
    assert_eq!(tasks, [Some(Task::Done), Some(Task::Open), None]);
}

#[test]
fn obsidians_task_statuses_are_tasks() {
    let md = "- [/] in *progress*\n- [-]\tcancelled\n1. [>] forwarded\n- [!] ^not-an-id\n\
              - [<] \n- [?] a\n  - [*] star\n\n  [/] not the item's start\n";
    let doc = parse(md);
    let items = |b: &Block| -> Vec<(Option<Task>, String)> {
        let first = |i: &ListItem| i.blocks.first().map(|b| shown(&doc, b)).unwrap_or_default();
        list(b).items.iter().map(|i| (i.task, first(i))).collect()
    };
    let status = |c| Some(Task::Status(c));
    assert_eq!(
        items(&doc.blocks[0]),
        [
            (status('/'), "in progress".into()),
            (status('-'), "cancelled".into()),
        ]
    );
    assert_eq!(items(&doc.blocks[1]), [(status('>'), "forwarded".into())]);
    let last = items(&doc.blocks[2]);
    assert_eq!(last[0], (status('!'), "^not-an-id".into()));
    assert_eq!(last[1], (status('<'), String::new()));
    assert_eq!(last[2], (status('?'), "a".into()));
    let nested = &list(&doc.blocks[2]).items[2].blocks;
    assert_eq!(items(&nested[1]), [(status('*'), "star".into())]);
    assert_eq!(shown(&doc, &nested[2]), "[/] not the item's start");

    // not a status: a letter or a digit, no blank after it, a `*` that may be emphasis, a
    // reference, escaped, GFM's own
    let md = "- [a] option\n- [1] Knuth\n- [/]x\n- [*] *emphasis*\n- [/]\n- \\[/] escaped\n\
              - [X] done\n\n[/]: https://example.com\n";
    let doc = parse(md);
    let tasks: Vec<_> = list(&doc.blocks[0]).items.iter().map(|i| i.task).collect();
    assert_eq!(
        tasks,
        [None, None, None, None, None, None, Some(Task::Done)]
    );
    let doc = parse("- [/] a reference\n\n[/]: https://example.com\n");
    assert_eq!(list(&doc.blocks[0]).items[0].task, None);
    assert_eq!(doc.links.len(), 1);
    // a status whose line's text is link definitions, its own label's among them, stays one: as a
    // link, its line would define none (fuzz round 17's `markdown`, which panicked on the first)
    for md in [
        "- [-] [-]:_",
        "- [-] [-]:_\n  more",
        "- [/] [a]: u\n\n[/]: v",
        "- [-] [-]: u\n  \"title\"\n- b",
    ] {
        let doc = parse(md);
        assert_eq!(
            list(&doc.blocks[0]).items[0].task,
            Some(Task::Status(md.as_bytes()[3] as char)),
            "{md:?}"
        );
    }
}

#[test]
fn footnotes_are_numbered_by_first_reference() {
    let doc = parse("b[^b] a[^a] b again[^b]\n\n[^a]: first def\n[^b]: second def\n");
    assert_eq!(kinds(&doc.blocks), ["paragraph", "footnotes"]);
    let numbers: Vec<_> = doc
        .footnotes
        .iter()
        .map(|f| (&*f.label, f.number))
        .collect();
    assert_eq!(numbers, [("b", 1), ("a", 2)]);
    assert!(doc.footnotes.iter().all(|f| f.anchor.is_some()));
}

#[test]
fn lone_image_becomes_an_image_block() {
    let doc = parse("![a cat](cat.png)\n\ntext ![inline](x.png) text\n");
    assert_eq!(kinds(&doc.blocks), ["image", "paragraph"]);
    assert_eq!(&*doc.links[0].dest, "cat.png");
}

#[test]
fn wiki_links() {
    let doc = parse("see [[other-note#Some Heading|alias]] and [[plain]]\n");
    let kinds: Vec<_> = doc.links.iter().map(|l| (&*l.dest, l.kind)).collect();
    assert_eq!(
        kinds,
        [
            ("other-note#Some Heading", LinkKind::Wiki { aliased: true }),
            ("plain", LinkKind::Wiki { aliased: false }),
        ]
    );
}

#[test]
fn headings_get_unique_anchors() {
    let doc = parse("# Intro\n## Intro\n## `code` *x*\n");
    let slugs: Vec<_> = doc.anchors.iter().map(|a| &*a.slug).collect();
    assert_eq!(slugs, ["intro", "intro-1", "code-x"]);
}

#[test]
fn tables() {
    let doc = parse("| a | b |\n|---|--:|\n| 1 | 2 |\n| 3 | 4 |\n");
    let BlockKind::Table(t) = &doc.blocks[0].kind else {
        panic!()
    };
    assert_eq!(t.aligns, [Align::None, Align::Right]);
    assert_eq!(t.header.cells.len(), 2);
    assert_eq!(t.rows.len(), 2);
    assert_eq!(t.header.src, LineRange::line(1));
    assert_eq!(t.rows[1].src, LineRange::line(4));
}

#[test]
fn callouts_and_comments() {
    let doc = parse("> [!WARNING]\n> careful\n\n<!-- hidden -->\n\n<div>shown</div>\n");
    assert_eq!(kinds(&doc.blocks), ["quote", "html"]);
    assert!(matches!(
        doc.blocks[0].kind,
        BlockKind::Quote {
            callout: Some(Callout {
                kind: CalloutKind::Warning,
                ..
            }),
            ..
        }
    ));
}

/// A callout as kind, title, fold and the kinds of its blocks.
type Shown = (CalloutKind, String, Option<Fold>, Vec<&'static str>);

/// Each top-level quote's callout.
fn callouts(doc: &Doc) -> Vec<Option<Shown>> {
    (doc.blocks.iter())
        .filter_map(|b| match &b.kind {
            BlockKind::Quote { callout, blocks } => Some(callout.as_ref().map(|c| {
                let title = plain_text(doc.runs(&c.title), &doc.text);
                (c.kind, title, c.fold, kinds(blocks))
            })),
            _ => None,
        })
        .collect()
}

#[test]
fn obsidians_callouts_have_kinds_titles_and_folds() {
    let doc = parse(
        "> [!info] A *styled* title\n> body\n> more\n\n\
         > [!faq]- Folded?\n> yes\n\n\
         > [!TLDR]+\n> short\n\n\
         > [!theorem]  Pythagoras\n\n\
         > [!done]\n",
    );
    use CalloutKind as K;
    let para = vec!["paragraph"];
    assert_eq!(
        callouts(&doc),
        [
            Some((K::Info, "A styled title".into(), None, para.clone())),
            Some((
                K::Question,
                "Folded?".into(),
                Some(Fold::Folded),
                para.clone()
            )),
            Some((K::Abstract, "Tldr".into(), Some(Fold::Open), para)),
            // an unknown kind is a note, titled as written
            Some((K::Note, "Pythagoras".into(), None, vec![])),
            Some((K::Success, "Done".into(), None, vec![])),
        ]
    );
    // the title keeps its markup, and the body starts on the next line
    let BlockKind::Quote {
        callout: Some(c),
        blocks,
    } = &doc.blocks[0].kind
    else {
        panic!()
    };
    let styles: Vec<_> = doc.runs(&c.title).iter().map(|r| r.style).collect();
    assert_eq!(
        styles,
        [InlineStyle::NONE, InlineStyle::EMPH, InlineStyle::NONE]
    );
    assert_eq!(blocks[0].src, LineRange::new(2, 3));
    let BlockKind::Paragraph(body) = &blocks[0].kind else {
        panic!()
    };
    assert_eq!(plain_text(doc.runs(body), &doc.text), "body more");
}

#[test]
fn githubs_alerts_are_callouts_and_obsidian_reads_two_as_aliases() {
    let text = "> [!IMPORTANT]\n> a\n\n> [!caution]\n> b\n\n> [!Note] titled\n> c\n";
    use CalloutKind as K;
    let kinds_in = |dialect| -> Vec<_> {
        (callouts(&parse_as(text, dialect)).into_iter())
            .map(|c| c.map(|(kind, title, ..)| (kind, title)))
            .collect()
    };
    assert_eq!(
        kinds_in(Dialect::CommonMark),
        [
            Some((K::Important, "Important".into())),
            Some((K::Caution, "Caution".into())),
            Some((K::Note, "titled".into())),
        ]
    );
    assert_eq!(
        kinds_in(Dialect::Obsidian { line_breaks: true }),
        [
            Some((K::Tip, "Important".into())),
            Some((K::Warning, "Caution".into())),
            Some((K::Note, "titled".into())),
        ]
    );
}

#[test]
fn nested_callouts_and_quotes_that_arent_callouts() {
    let doc = parse("> [!question] Nested?\n> > [!todo] Yes\n> > > [!example] Deeper\n");
    let BlockKind::Quote {
        callout: Some(c),
        blocks,
    } = &doc.blocks[0].kind
    else {
        panic!()
    };
    assert_eq!(c.kind, CalloutKind::Question);
    let BlockKind::Quote {
        callout: Some(todo),
        blocks,
    } = &blocks[0].kind
    else {
        panic!()
    };
    assert_eq!(todo.kind, CalloutKind::Todo);
    assert!(matches!(
        &blocks[0].kind,
        BlockKind::Quote {
            callout: Some(Callout {
                kind: CalloutKind::Example,
                ..
            }),
            ..
        }
    ));
    // not on the first line, not first on it, indented into code, a bad kind, a link
    for text in [
        "> text\n> [!info] later\n",
        "> text [!info] x\n",
        ">     [!info] code\n",
        "> [!in fo] x\n",
        "> [!info](https://x.y) x\n",
        "> [!info]\n\n[!info]: https://x.y\n",
    ] {
        let doc = parse(text);
        assert_eq!(callouts(&doc), [None], "{text:?}");
    }
    // a marker cut by a backslash: the text as written
    let doc = parse("> [!in\\fo] x\n");
    assert_eq!(callouts(&doc), [None]);
}

/// Each top-level paragraph's runs, as text and kind.
fn paragraph_runs(doc: &Doc) -> Vec<Vec<(&str, RunKind)>> {
    (doc.blocks.iter())
        .filter_map(|b| match &b.kind {
            BlockKind::Paragraph(inl) => Some(
                (doc.runs(inl).iter())
                    .map(|r| (doc.run_text(r), r.kind()))
                    .collect(),
            ),
            _ => None,
        })
        .collect()
}

#[test]
fn obsidians_single_newlines_break_the_line() {
    let text = "one\ntwo\n\n- a\n  b\n";
    let shown = Dialect::Obsidian { line_breaks: true };
    let strict = Dialect::Obsidian { line_breaks: false };
    let doc = parse_as(text, shown);
    assert_eq!(
        paragraph_runs(&doc),
        [vec![
            ("one", RunKind::Text),
            ("", RunKind::HardBreak),
            ("two", RunKind::Text)
        ]]
    );
    let BlockKind::List(list) = &doc.blocks[1].kind else {
        panic!()
    };
    let BlockKind::Paragraph(item) = &list.items[0].blocks[0].kind else {
        panic!()
    };
    let kinds: Vec<_> = doc.runs(item).iter().map(Run::kind).collect();
    assert_eq!(kinds, [RunKind::Text, RunKind::HardBreak, RunKind::Text]);
    for dialect in [Dialect::CommonMark, strict] {
        let doc = parse_as(text, dialect);
        assert_eq!(paragraph_runs(&doc)[0][1], ("", RunKind::SoftBreak));
    }
}

#[test]
fn obsidians_comments_are_hidden_and_lines_keep_their_numbers() {
    let text = "an %%inline%% comment\n\n%%\n# hidden\n\n- also\n%%\n\nafter `%%code%%`\n\n\
                ```\n%%\n```\n\n%%unclosed\n\nnever shown\n";
    let doc = parse_as(text, Dialect::Obsidian { line_breaks: false });
    assert_eq!(kinds(&doc.blocks), ["paragraph", "paragraph", "code"]);
    let shown: Vec<_> = (doc.blocks.iter())
        .filter_map(|b| match &b.kind {
            BlockKind::Paragraph(inl) => Some((doc.plain_text(inl), b.src)),
            _ => None,
        })
        .collect();
    assert_eq!(
        shown,
        [
            ("an comment".to_owned(), LineRange::line(1)),
            ("after %%code%%".to_owned(), LineRange::line(9))
        ]
    );
    assert_eq!(doc.blocks[2].src, LineRange::new(11, 13));
    // CommonMark shows them, their markdown rendered
    let doc = parse(text);
    assert_eq!(
        kinds(&doc.blocks),
        [
            "paragraph",
            "paragraph",
            "heading",
            "list",
            "paragraph",
            "code",
            "paragraph",
            "paragraph"
        ]
    );
}

#[test]
fn highlights_pair_their_marks_across_markup() {
    let doc = parse(
        "==a *b* [c](u)== and `==x==` x==y==z\n\n\
         a == b == c, x==y, ===no===, ==🔴red== ==open\n\n\
         ==a ==b== c== ==d\ne==\n\n# ==Head==\n",
    );
    let marked = InlineStyle::HIGHLIGHT;
    assert_eq!(
        styled(&doc, marked),
        [
            "a ", "b", " ", "c", "y", "🔴red", "a ", "b", " c", "d", "", "e"
        ]
    );
    let runs = paragraph_runs(&doc);
    assert_eq!(
        runs[2][5..],
        [("", RunKind::SoftBreak), ("e", RunKind::Text)]
    );
    let BlockKind::Paragraph(inl) = &doc.blocks[0].kind else {
        panic!()
    };
    let emph = doc
        .runs(inl)
        .iter()
        .find(|r| doc.run_text(r) == "b")
        .unwrap();
    assert_eq!(emph.style, InlineStyle::EMPH | marked);
    assert_eq!(doc.plain_text(inl), "a b c and ==x== xyz");
    let BlockKind::Paragraph(inl) = &doc.blocks[1].kind else {
        panic!()
    };
    assert_eq!(
        doc.plain_text(inl),
        "a == b == c, x==y, ===no===, 🔴red ==open"
    );
    assert_eq!(&*doc.anchors[0].text, "Head");
    assert_eq!(&*doc.anchors[0].slug, "head");
}

#[test]
fn inline_math_is_typeset_else_code_as_written() {
    let doc = parse("x $a^2+b_1$ y, $\\RR^n$ and $5 and $10\n");
    let BlockKind::Paragraph(inl) = &doc.blocks[0].kind else {
        panic!()
    };
    assert_eq!(typeset(&doc), ["a² + b₁"]);
    let RunKind::Math(id) = doc.runs(inl)[1].kind() else {
        panic!()
    };
    // its TeX is kept, for search
    assert_eq!(doc.math[id as usize].of(&doc.text), "a^2+b_1");
    // TeX past what ada reads is code, as written
    assert_eq!(styled(&doc, InlineStyle::CODE), ["\\RR^n"]);
    // the dollars of prices open no math
    assert_eq!(doc.plain_text(inl), "x a² + b₁ y, \\RR^n and $5 and $10");
}

/// Each paragraph's and display math's runs of typeset math, by their text.
fn typeset(doc: &Doc) -> Vec<&str> {
    (doc.blocks.iter())
        .filter_map(|b| match &b.kind {
            BlockKind::Paragraph(inl) | BlockKind::Math(inl) => Some(inl),
            _ => None,
        })
        .flat_map(|inl| doc.runs(inl).iter())
        .filter(|r| matches!(r.kind(), RunKind::Math(_)))
        .map(|r| doc.run_text(r))
        .collect()
}

/// Each paragraph's runs of `style`, by their text.
fn styled(doc: &Doc, style: InlineStyle) -> Vec<&str> {
    (doc.blocks.iter())
        .filter_map(|b| match &b.kind {
            BlockKind::Paragraph(inl) => Some(inl),
            _ => None,
        })
        .flat_map(|inl| doc.runs(inl).iter())
        .filter(|r| r.style.contains(style))
        .map(|r| doc.run_text(r))
        .collect()
}

#[test]
fn a_dollar_before_a_digit_closes_no_math() {
    // pandoc's rule: prices in parentheses, after a `~`, around a slash
    let text = "Spend $2.81 effective ($9.53 list), ~$1 or $25/$50.\n";
    let doc = parse(text);
    assert_eq!(styled(&doc, InlineStyle::CODE), Vec::<&str>::new());
    let BlockKind::Paragraph(inl) = &doc.blocks[0].kind else {
        panic!()
    };
    assert_eq!(doc.plain_text(inl), text.trim_end());
    // markup the false math held is read again: the bold closes where it was written
    let doc = parse("**DONE, $1.14 effective** ($11.80 list)\n");
    assert_eq!(
        styled(&doc, InlineStyle::STRONG).concat(),
        "DONE, $1.14 effective"
    );
    // math that closes before a letter or punctuation is still math
    let doc = parse("$x$bar, $y$. and $z$5 more\n");
    assert_eq!(typeset(&doc), ["x", "y"]);
}

#[test]
fn a_dollar_before_a_digit_closes_no_math_across_a_wiki_links_bar() {
    // pulldown-cmark's range for this math started past the `|`
    let doc = parse("[[a $b|c$9]]\n\n[[:$|x$1]]\n");
    assert_eq!(styled(&doc, InlineStyle::CODE), Vec::<&str>::new());
    assert!(doc.math.is_empty());
    let doc = parse("[[a $b|c$ d]]\n");
    assert_eq!(typeset(&doc), ["b|c"]);
    // its range the closer alone (PAR-014)
    let doc = parse("[[$x|$4 b]]\n");
    assert!(doc.math.is_empty());
    // pulldown-cmark's range for math at a heading's end takes in its tab
    let doc = parse("# $a b`$\t\n");
    assert!(doc.math.is_empty());
}

#[test]
fn a_code_span_opening_on_a_dollar_takes_it_from_math() {
    let doc = parse("about $21 of pod time. `intake.zsh`: default `${@:-1 2}` had\n");
    assert_eq!(styled(&doc, InlineStyle::CODE), ["intake.zsh", "${@:-1 2}"]);
    // a backtick inside math is its own, a prime, and GitHub's $`…`$ is math
    let doc = parse("$f`(x)$ and $b_4` = 0$\n$`\\sqrt{2}`$\n");
    assert_eq!(typeset(&doc), ["f`(x)", "b₄` = 0", "√2"]);
}

#[test]
fn masked_dollars_come_back_in_links_and_html() {
    let doc = parse("$5 in [a $b](x$1) and <i a=\"$2\"> $3\n");
    assert_eq!(styled(&doc, InlineStyle::CODE), Vec::<&str>::new());
    let BlockKind::Paragraph(inl) = &doc.blocks[0].kind else {
        panic!()
    };
    assert_eq!(doc.plain_text(inl), "$5 in a $b and  $3");
    assert_eq!(&*doc.links[0].dest, "x$1");
    assert!(
        !doc.text
            .note
            .bytes()
            .chain(doc.text.added.bytes())
            .any(|c| c < 32 && c != b'\n')
    );
    // a definition's title on the line after it, its `$` masked before the first pass: the
    // reference link, out of its range, gets it back
    let doc = parse("[x]\n\n[x]: /u\n(t $1 a$2)\n");
    assert_eq!(&*doc.links[0].title, "t $1 a$2");
}

#[test]
fn a_false_closer_in_a_wiki_links_target_is_masked() {
    // math in a target makes no event: the `$1` closes none, so `$b` reaches the `d$`,
    // and the math crosses the link, as math does
    let doc = parse("[[a $b c$1]] d$\n");
    assert_eq!(
        typeset(&doc).len() + styled(&doc, InlineStyle::CODE).len(),
        1
    );
    assert!(doc.links.is_empty());
    // with no `$` past it, the link stays, its target as written; an embed's too
    let doc = parse("[[a $b c$1]] and ![[e $f g$2|x]]\n");
    assert!(doc.math.is_empty());
    let dests: Vec<_> = doc.links.iter().map(|l| &*l.dest).collect();
    assert_eq!(dests, ["a $b c$1", "e $f g$2"]);
    // math that closes as it should stays the target's
    let doc = parse("[[a $b c$ e]] d$\n");
    assert_eq!(doc.links.len(), 1);
}

/// Typeset display math: each row and its source line.
fn math_rows<'d>(doc: &'d Doc, b: &Block) -> Vec<(&'d str, u32)> {
    let BlockKind::Math(inl) = &b.kind else {
        panic!("not typeset math: {:?}", b.kind);
    };
    (doc.runs(inl).iter())
        .filter(|r| matches!(r.kind(), RunKind::Math(_)))
        .map(|r| (doc.run_text(r), r.src_line))
        .collect()
}

fn math(b: &Block) -> (&str, u32, LineRange) {
    match &b.kind {
        BlockKind::Code(c) if c.lang.as_deref() == Some("math") => (&c.text, c.first_line, b.src),
        other => panic!("not math: {other:?}"),
    }
}

#[test]
fn display_math_is_a_block_of_its_rows() {
    let text = "before\n$$\n\\begin{aligned}\na &= 1 \\\\\nbb &= \\frac{x}{2}\n\\end{aligned}\n$$\nafter\n";
    let doc = parse(text);
    assert_eq!(kinds(&doc.blocks), ["paragraph", "math", "paragraph"]);
    assert_eq!(doc.blocks[1].src, LineRange::new(2, 7));
    // aligned on their `&`, each row on its line
    assert_eq!(
        math_rows(&doc, &doc.blocks[1]),
        [("\u{a0}a = 1", 4), ("bb = x/2", 5)]
    );
    // a matrix's rows share its line's TeX
    let doc = parse("$$\nA = \\begin{pmatrix} 1 \\\\ 2 \\end{pmatrix}\n$$\n");
    assert_eq!(
        math_rows(&doc, &doc.blocks[0]),
        [("A = ⎛1⎞", 2), ("\u{a0}\u{a0}\u{a0}\u{a0}⎝2⎠", 2)]
    );
    assert_eq!(doc.math.len(), 1);
}

#[test]
fn display_math_past_what_ada_reads_is_a_block_of_its_lines() {
    let text = "before\n$$\n\\sum_i \\RR_i\n= 1\n$$\nafter\n\n$$x = \\RR$$\n";
    let doc = parse(text);
    assert_eq!(
        kinds(&doc.blocks),
        ["paragraph", "code", "paragraph", "code"]
    );
    assert_eq!(doc.blocks[0].src, LineRange::line(1));
    assert_eq!(
        math(&doc.blocks[1]),
        ("\\sum_i \\RR_i\n= 1", 3, LineRange::new(2, 5))
    );
    assert_eq!(doc.blocks[2].src, LineRange::line(6));
    // the paragraphs split around it hold no break where the math was
    assert_eq!(
        paragraph_runs(&doc),
        [
            vec![("before", RunKind::Text)],
            vec![("after", RunKind::Text)]
        ]
    );
    assert_eq!(math(&doc.blocks[3]), ("x = \\RR", 8, LineRange::line(8)));
}

#[test]
fn display_math_where_no_block_goes_is_inline() {
    let doc = parse("# A $$x$$ b\n\n| h |\n|---|\n| $$z$$ |\n");
    assert_eq!(kinds(&doc.blocks), ["heading", "table"]);
    let BlockKind::Heading { inlines, .. } = &doc.blocks[0].kind else {
        panic!()
    };
    assert_eq!(doc.plain_text(inlines), "A x b");
    // rows don't go on a line: the TeX as code
    let doc = parse("# A $$x \\\\ y^2$$ b\n");
    assert_eq!(styled_in_headings(&doc), ["x \\\\ y^2"]);
}

fn styled_in_headings(doc: &Doc) -> Vec<&str> {
    (doc.blocks.iter())
        .filter_map(|b| match &b.kind {
            BlockKind::Heading { inlines, .. } => Some(inlines),
            _ => None,
        })
        .flat_map(|inl| doc.runs(inl).iter())
        .filter(|r| r.style.contains(InlineStyle::CODE))
        .map(|r| doc.run_text(r))
        .collect()
}

#[test]
fn display_math_in_a_list_item_and_a_quote() {
    let doc = parse("- a\n  $$\n  x\n  $$\n\n> $$\n> y\n> $$\n");
    let BlockKind::List(list) = &doc.blocks[0].kind else {
        panic!()
    };
    assert_eq!(kinds(&list.items[0].blocks), ["paragraph", "math"]);
    assert_eq!(math_rows(&doc, &list.items[0].blocks[1]), [("x", 3)]);
    let BlockKind::Quote { blocks, .. } = &doc.blocks[1].kind else {
        panic!()
    };
    assert_eq!(kinds(blocks), ["math"]);
    assert_eq!(math_rows(&doc, &blocks[0]), [("y", 7)]);
}

#[test]
fn note_embeds_are_links() {
    let doc = parse("![[Other#Heading]] and ![[Other|Alias]]\n\n![[file.pdf]]\n\n![x](note.md)\n");
    let embeds: Vec<_> = paragraph_runs(&doc)
        .concat()
        .into_iter()
        .filter(|(_, k)| matches!(k, RunKind::Embed(_)))
        .map(|(t, _)| t)
        .collect();
    assert_eq!(embeds, ["Other#Heading", "Alias", "file.pdf", "x"]);
    let kinds: Vec<_> = doc.links.iter().map(|l| (&*l.dest, l.kind)).collect();
    assert_eq!(
        kinds,
        [
            ("Other#Heading", LinkKind::Wiki { aliased: false }),
            ("Other", LinkKind::Wiki { aliased: true }),
            ("file.pdf", LinkKind::Wiki { aliased: false }),
            ("note.md", LinkKind::Inline),
        ]
    );
}

/// Notes for [`parse_with`], each embedded from `host.md` by its name as a wiki link.
fn notes(notes: &[(&str, &str, &str)]) -> Embeds {
    let notes = notes.iter().map(|&(from, name, text)| embed::Note {
        from: from.into(),
        target: crate::links::LocalTarget::Wiki(name.into()),
        path: format!("{name}.md").into(),
        mtime: Some(1),
        text: text.into(),
    });
    Embeds(notes.collect::<Vec<_>>().into())
}

fn transcluded(text: &str, embeds: &Embeds) -> Doc {
    parse_with(
        &text.into(),
        Dialect::CommonMark,
        Path::new("host.md"),
        embeds,
    )
}

fn embedded(b: &Block) -> &Embed {
    match &b.kind {
        BlockKind::Embed(e) => e,
        _ => panic!("not an embed: {}", kinds(std::slice::from_ref(b))[0]),
    }
}

/// Every search unit, table and code block a document numbers, wherever its blocks are.
fn numbered(doc: &Doc) -> (Vec<UnitId>, Vec<TableId>, Vec<CodeId>) {
    fn walk(blocks: &[Block], n: &mut (Vec<UnitId>, Vec<TableId>, Vec<CodeId>)) {
        for b in blocks {
            match &b.kind {
                BlockKind::Heading { inlines, .. }
                | BlockKind::Paragraph(inlines)
                | BlockKind::Math(inlines) => n.0.push(inlines.unit),
                BlockKind::List(l) => l.items.iter().for_each(|i| walk(&i.blocks, n)),
                BlockKind::Quote { callout, blocks } => {
                    n.0.extend(callout.iter().map(|c| c.title.unit));
                    walk(blocks, n);
                }
                BlockKind::Code(c) => {
                    n.0.extend((0..c.lines().count() as u32).map(|l| c.first_unit + l));
                    n.2.push(c.id);
                }
                BlockKind::Table(t) => {
                    n.0.extend(t.cells.iter().map(|c| c.unit));
                    n.1.push(t.id);
                }
                BlockKind::Image { unit, .. } => n.0.push(*unit),
                BlockKind::Properties(p) => {
                    n.0.extend(p.rows.iter().map(|r| r.value.unit));
                    let c = &p.source;
                    n.0.extend((0..c.lines().count() as u32).map(|l| c.first_unit + l));
                    n.2.push(c.id);
                }
                BlockKind::Embed(e) => {
                    n.0.push(e.title.unit);
                    walk(&e.blocks, n);
                }
                BlockKind::Rule | BlockKind::Html(_) | BlockKind::FootnoteDefs => {}
            }
        }
    }
    let mut n = Default::default();
    walk(&doc.blocks, &mut n);
    doc.footnotes.iter().for_each(|f| walk(&f.blocks, &mut n));
    n.0.sort_unstable();
    n
}

#[test]
fn a_note_embedded_alone_is_transcluded() {
    let other = "---\ntags: x\n---\n# Other\n\nbody [link](sub/x.md) ![[pic.png]]\n\n\
                 | a | b |\n|---|---|\n| 1 | 2 |\n\n## Part\n\npart text[^n]\n\n\
                 ```rust\nfn x() {}\n```\n\n[^n]: its note\n";
    let embeds = notes(&[("host.md", "other", other)]);
    let host = "# Host\n\nfirst[^h]\n\n![[other]]\n\nafter [[#Host]]\n\n[^h]: the host's\n";
    let doc = transcluded(host, &embeds);
    assert_eq!(
        kinds(&doc.blocks),
        ["heading", "paragraph", "embed", "paragraph", "footnotes"]
    );
    let e = embedded(&doc.blocks[2]);
    assert_eq!(doc.blocks[2].src, LineRange::line(5));
    assert_eq!(doc.plain_text(&e.title), "other");
    assert_eq!(
        kinds(&e.blocks),
        [
            "properties",
            "heading",
            "paragraph",
            "table",
            "heading",
            "paragraph",
            "code"
        ]
    );
    // its links are found from it, its anchors aren't the host's
    let x = doc
        .links
        .iter()
        .position(|l| &*l.dest == "sub/x.md")
        .unwrap() as u32;
    assert_eq!(doc.link_note(x), Some(e.note as usize));
    assert_eq!(
        doc.link_source(x, Path::new("host.md")),
        Path::new("other.md")
    );
    assert_eq!(
        doc.link_source(0, Path::new("host.md")),
        Path::new("host.md")
    );
    assert_eq!(crate::links::find_anchor(&doc, "Part"), None);
    assert_eq!(crate::links::find_anchor(&doc, "Host"), Some(0));
    let part = crate::links::find_anchor_in(&doc, "Part", Some(e.note as usize));
    assert_eq!(doc.anchors[part.unwrap() as usize].text.as_ref(), "Part");
    // numbered on from the host's, each once: units, tables, code blocks
    let (units, tables, codes) = numbered(&doc);
    assert_eq!(units, (0..doc.unit_count).collect::<Vec<_>>());
    assert_eq!((tables, doc.table_count), (vec![0], 1));
    assert_eq!((codes, doc.code_count), (vec![0, 1], 2));
    assert!(
        doc.code_blocks()
            .iter()
            .enumerate()
            .all(|(i, c)| c.id == i as u32)
    );
    // its footnote joins the host's, numbered in order of reference
    let numbers: Vec<_> = doc
        .footnotes
        .iter()
        .map(|f| (&*f.label, f.number))
        .collect();
    assert_eq!(numbers, [("h", 1), ("n", 2)]);
    let ref_run = (doc.runs.iter()).find_map(|r| match r.kind() {
        RunKind::FootnoteRef(1) => Some(r.link()),
        _ => None,
    });
    assert_eq!(
        doc.links[ref_run.flatten().unwrap() as usize].kind,
        LinkKind::Footnote(1)
    );
    assert!(doc.math.is_empty());
}

#[test]
fn an_embeds_heading_takes_its_section() {
    let other = "# Other\n\nintro\n\n## Part\n\npart\n\n### Deeper\n\ndeep\n\n## Next\n\nnext\n";
    let embeds = notes(&[("host.md", "other", other)]);
    let doc = transcluded("![[other#Part]]\n\n![[other#Next]]\n", &embeds);
    let section =
        |b: &Block| -> Vec<String> { embedded(b).blocks.iter().map(|b| shown(&doc, b)).collect() };
    assert_eq!(section(&doc.blocks[0]), ["Part", "part", "Deeper", "deep"]);
    assert_eq!(section(&doc.blocks[1]), ["Next", "next"]);
    // a section no heading names, and a block no id names, are links
    let doc = transcluded("![[other#Gone]]\n\n![[other#^id]]\n", &embeds);
    assert_eq!(kinds(&doc.blocks), ["paragraph", "paragraph"]);
}

#[test]
fn an_embeds_block_id_takes_its_block() {
    let other = "# Other\n\nfirst ^para\n\n- one\n  - two ^item\n    - three\n- four\n\n\
                 | a | b |\n|---|---|\n| c | d |\n\n^table\n\n> quoted\n> lines ^quoted\n";
    let embeds = notes(&[("host.md", "other", other)]);
    let host = "![[other#^para]]\n\n![[other#^item]]\n\n![[other#^table]]\n\n\
                ![[other#^quoted]]\n\n![[other#^PARA]]\n";
    for dialect in [
        Dialect::CommonMark,
        Dialect::Obsidian { line_breaks: false },
    ] {
        let doc = parse_with(&host.into(), dialect, Path::new("host.md"), &embeds);
        let obsidian = matches!(dialect, Dialect::Obsidian { .. });
        let blocks = |i: usize| &embedded(&doc.blocks[i]).blocks;
        let para = if obsidian { "first" } else { "first ^para" };
        assert_eq!(kinds(blocks(0)), ["paragraph"]);
        assert_eq!(shown(&doc, &blocks(0)[0]), para);
        // the item and its children, as a list of its own, not indented code
        let items = &list(&blocks(1)[0]).items;
        assert_eq!(items.len(), 1);
        let two = if obsidian { "two" } else { "two ^item" };
        assert_eq!(shown(&doc, &items[0].blocks[0]), two);
        assert_eq!(kinds(&items[0].blocks), ["paragraph", "list"]);
        assert_eq!(kinds(blocks(2)), ["table"]);
        // a quote's paragraph alone
        assert_eq!(kinds(blocks(3)), ["paragraph"]);
        // an id's case
        assert_eq!(shown(&doc, &blocks(4)[0]), para);
    }
}

/// The block ids of `doc`: each one's id, its block's first unit and its lines.
fn block_ids(doc: &Doc) -> Vec<(&str, UnitId, LineRange)> {
    (doc.anchors.iter())
        .filter_map(|a| match a.kind {
            AnchorKind::Block { unit, lines } => Some((&*a.text, unit, lines)),
            _ => None,
        })
        .collect()
}

#[test]
fn block_ids_name_their_blocks_and_hide_in_obsidian() {
    let md = "A paragraph. ^para-1\n\n\
              - item\n- item with **markup** ^item\n  - child\n\n\
              | a |\n|---|\n| b |\n\n^table\n\n\
              Two lines\n^own-line\n\n\
              > quoted ^in-quote\n\n\
              [[link]] ^after-link\n";
    let obsidian = Dialect::Obsidian { line_breaks: false };
    let doc = parse_as(md, obsidian);
    let paras: Vec<String> = (doc.blocks.iter())
        .filter(|b| matches!(b.kind, BlockKind::Paragraph(_)))
        .map(|b| shown(&doc, b))
        .collect();
    assert_eq!(paras, ["A paragraph.", "Two lines", "link"]);
    assert_eq!(
        kinds(&doc.blocks),
        [
            "paragraph",
            "list",
            "table",
            "paragraph",
            "quote",
            "paragraph"
        ]
    );
    let items = &list(&doc.blocks[1]).items;
    assert_eq!(shown(&doc, &items[1].blocks[0]), "item with markup");
    let BlockKind::Quote { blocks, .. } = &doc.blocks[4].kind else {
        panic!()
    };
    assert_eq!(shown(&doc, &blocks[0]), "quoted");
    // the paragraph of the id on its own line ends a line sooner
    assert_eq!(doc.blocks[3].src, LineRange::new(13, 13));
    let ids = block_ids(&doc);
    let names: Vec<_> = ids.iter().map(|&(name, _, _)| name).collect();
    assert_eq!(
        names,
        [
            "para-1",
            "item",
            "table",
            "own-line",
            "in-quote",
            "after-link"
        ]
    );
    // the item's lines, its child's too (and the blank line after, the list's last); the
    // table's, which the id alone after it names
    assert_eq!((ids[1].2.start, ids[1].2.end.min(5)), (4, 5));
    assert_eq!(ids[2].2, LineRange::new(7, 9));
    let find = |frag: &str| crate::links::find_anchor(&doc, frag);
    for (name, _, _) in &ids {
        let found = find(&format!("^{name}")).map(|a| &*doc.anchors[a as usize].text);
        assert_eq!(found, Some(*name));
    }
    assert_eq!(find("^ITEM"), find("^item"));
    assert_eq!(find("^gone"), None);
    // a heading's slug names no block
    assert_eq!(find("para-1"), None);
    // an id alone with no block before it is text
    let doc = parse_as("^alone\n\ntext\n", obsidian);
    assert_eq!(block_ids(&doc), []);
    assert_eq!(shown(&doc, &doc.blocks[0]), "^alone");

    // in CommonMark, shown, and still found
    let doc = parse(md);
    let first = match &doc.blocks[0].kind {
        BlockKind::Paragraph(_) => shown(&doc, &doc.blocks[0]),
        _ => panic!(),
    };
    assert_eq!(first, "A paragraph. ^para-1");
    assert_eq!(block_ids(&doc).len(), 6);
    assert_eq!(block_ids(&doc)[2].2, LineRange::new(7, 9));
}

#[test]
fn what_isnt_a_block_id() {
    let md = "text^glued\n\n**bold**^glued\n\n`code ^id`\n\nescaped \\^id\n\n\
              [link ^id](x)\n\nnot ^an_id\n\nnot ^\n\n# Heading ^no\n";
    let doc = parse_as(md, Dialect::Obsidian { line_breaks: false });
    assert_eq!(block_ids(&doc), []);
    let shown: Vec<String> = (doc.blocks.iter()).map(|b| shown(&doc, b)).collect();
    assert_eq!(
        shown,
        [
            "text^glued",
            "bold^glued",
            "code ^id",
            "escaped ^id",
            "link ^id",
            "not ^an_id",
            "not ^",
            "Heading ^no"
        ]
    );
}

#[test]
fn only_an_embed_alone_in_its_paragraph_and_read_is_transcluded() {
    let embeds = notes(&[("host.md", "other", "body\n")]);
    let doc = transcluded(
        "see ![[other]] here\n\n![[unread]]\n\n- ![[other]]\n",
        &embeds,
    );
    assert_eq!(kinds(&doc.blocks), ["paragraph", "paragraph", "list"]);
    assert_eq!(kinds(&list(&doc.blocks[2]).items[0].blocks), ["embed"]);
    // without the notes, as `parse` reads it, the embed is its link
    assert_eq!(kinds(&parse("![[other]]\n").blocks), ["paragraph"]);
}

#[test]
#[cfg_attr(miri, ignore)]
fn a_note_is_never_transcluded_inside_itself() {
    let embeds = notes(&[
        ("host.md", "a", "a1\n\n![[b]]\n"),
        ("a.md", "b", "b1\n\n![[a]]\n\n![[host]]\n"),
        ("b.md", "a", "a1\n\n![[b]]\n"),
        ("b.md", "host", "host\n"),
        ("host.md", "host", "host\n"),
    ]);
    let doc = transcluded("![[a]]\n\n![[host]]\n", &embeds);
    let a = embedded(&doc.blocks[0]);
    assert_eq!(kinds(&a.blocks), ["paragraph", "embed"]);
    let b = embedded(&a.blocks[1]);
    // `a` and the host are being parsed: their embeds stay links
    assert_eq!(kinds(&b.blocks), ["paragraph", "paragraph", "paragraph"]);
    assert_eq!(kinds(&doc.blocks[1..]), ["paragraph"]);
    // the notes nest: b's in a's
    let paths: Vec<_> = doc
        .embedded
        .iter()
        .map(|e| e.path.to_str().unwrap())
        .collect();
    assert_eq!(paths, ["b.md", "a.md"]);
    assert!(doc.embedded[1].links.start <= doc.embedded[0].links.start);
    assert!(doc.embedded[0].links.end <= doc.embedded[1].links.end);
}

#[test]
#[cfg_attr(miri, ignore)]
fn embeds_nest_only_so_deep() {
    let chain: Vec<(String, String, String)> = (0..8)
        .map(|i| {
            let from = if i == 0 {
                "host.md".into()
            } else {
                format!("n{}.md", i - 1)
            };
            (from, format!("n{i}"), format!("![[n{}]]\n", i + 1))
        })
        .collect();
    let refs: Vec<_> = chain.iter().map(|(f, n, t)| (&**f, &**n, &**t)).collect();
    let doc = transcluded("![[n0]]\n", &notes(&refs));
    let mut depth = 0;
    let mut blocks = &doc.blocks;
    while let Some(BlockKind::Embed(e)) = blocks.first().map(|b| &b.kind) {
        depth += 1;
        blocks = &e.blocks;
    }
    assert_eq!(depth, embed::MAX_DEPTH);
}

/// A false `$` closer parses the note again; the embeds the first pass grafted before it
/// count once toward the bytes a parse transcludes, not once a pass (PAR-012).
#[test]
#[cfg_attr(miri, ignore)]
fn a_false_closer_counts_embeds_once() {
    let big = "words and words\n\n".repeat((11 << 20) / 17);
    let embeds = notes(&[("host.md", "big", &big)]);
    // 2 × 11 MiB fit under the cap, 3 × 11 MiB (two again past the closer) wouldn't
    let doc = transcluded("![[big]]\n\n![[big]]\n\nit costs $1 or ($2 off\n", &embeds);
    assert_eq!(kinds(&doc.blocks)[..2], ["embed", "embed"]);
    assert!(doc.math.is_empty());
}

#[test]
fn image_embeds_stay_images() {
    let doc =
        parse("![[pic.png]]\n\n![[pic.png|100]]\n\n![x](https://e.com/a.md)\n\n![y](badge)\n");
    assert_eq!(kinds(&doc.blocks), ["image"; 4]);
    assert!(doc.links.iter().all(|l| l.kind == LinkKind::Image));
}

#[test]
fn obsidians_tags_are_styled() {
    let obsidian = Dialect::Obsidian { line_breaks: false };
    let text = "#tag at the start, a #nested/tag-2 and #my_tag_too, #emoji🦀 and #日本語.\n\
                No #12, C#, a#b, ##, `#code`, [#link](x), https://e.com/#frag, x(#paren), #️⃣.\n\
                #读书，and #a7）を、 #ｆｗ！\n\
                #2024-01 and *#emph* and **x**#after and #tag#two. \\#include, \\#!/bin/sh\n\n\
                ## Heading #h\n\n\
                | #cell |\n|---|\n| #row |\n\n\
                > [!note] Title #t\n";
    // each tag whole, its runs joined
    let tags = |doc: &Doc| {
        let mut tags: Vec<String> = Vec::new();
        let mut end = None;
        for r in &doc.runs {
            if !r.style.contains(InlineStyle::TAG) {
                end = None;
                continue;
            }
            match tags.last_mut() {
                Some(tag) if end == Some((r.text.start, r.src_line)) => {
                    tag.push_str(doc.run_text(r));
                }
                _ => tags.push(doc.run_text(r).into()),
            }
            end = Some((r.text.end, r.src_line));
        }
        tags
    };
    let doc = parse_as(text, obsidian);
    assert_eq!(
        tags(&doc),
        [
            "#tag",
            "#nested/tag-2",
            "#my_tag_too",
            "#emoji🦀",
            "#日本語",
            "#读书",
            "#a7",
            "#ｆｗ",
            "#2024-01",
            "#emph",
            "#tag",
            "#h",
            "#cell",
            "#row",
            "#t",
        ]
    );
    // the text is unchanged, and a tag in emphasis keeps it
    assert!(shown(&doc, &doc.blocks[0]).starts_with("#tag at the start, a #nested/tag-2"));
    let runs = doc
        .runs
        .iter()
        .filter(|r| r.style.contains(InlineStyle::TAG));
    assert!(runs.clone().any(|r| r.style.contains(InlineStyle::EMPH)));
    // CommonMark has no tags
    assert!(tags(&parse(text)).is_empty());
}

#[test]
fn image_sizes_come_off_the_alt_text() {
    let size = |width, height| ImageSize { width, height };
    let doc = parse(
        "![[a.png|100]]\n\n![[b.png|Alt text|100x145]]\n\n![Alt|200](c.png)\n\n\
         ![[d.png|Caption]]\n\n![100](e.png)\n\n![a|b](f.png)\n\n![x|0](g.png)\n\n\
         in ![a|50](h.png) text\n\n![[note|100]]\n",
    );
    let images: Vec<_> = (doc.blocks.iter())
        .filter_map(|b| match &b.kind {
            BlockKind::Image { link, alt, .. } => Some((&**alt, doc.links[*link as usize].size)),
            _ => None,
        })
        .collect();
    assert_eq!(
        images,
        [
            // as `![[a.png]]` reads
            ("a.png", size(100, 0)),
            ("Alt text", size(100, 145)),
            ("Alt", size(200, 0)),
            ("Caption", ImageSize::NONE),
            // a markdown image's size needs its `|`
            ("100", ImageSize::NONE),
            ("a|b", ImageSize::NONE),
            ("x|0", ImageSize::NONE),
        ]
    );
    let runs = paragraph_runs(&doc).concat();
    assert!(runs.contains(&("a", RunKind::InlineImage(7))));
    assert_eq!(doc.links[7].size, size(50, 0));
    // a note's embed has no size: its alias is its text
    assert!(runs.contains(&("100", RunKind::Embed(8))));
}

#[test]
fn image_sizes_cap_and_never_enlarge() {
    let size = |width, height| ImageSize { width, height };
    assert_eq!(ImageSize::parse("100"), Some(size(100, 0)));
    assert_eq!(ImageSize::parse(" 100 x 145 "), Some(size(100, 145)));
    assert_eq!(ImageSize::parse("99999999999"), Some(size(65535, 0)));
    for s in ["", "x", "0", "0x10", "10x", "-1", "1.5", "100px"] {
        assert_eq!(ImageSize::parse(s), None, "{s:?}");
    }
    assert_eq!(size(100, 0).cap((400, 300)), (100, 75));
    assert_eq!(size(100, 50).cap((400, 300)), (67, 50));
    assert_eq!(size(0, 30).cap((400, 300)), (40, 30));
    assert_eq!(size(1000, 0).cap((400, 300)), (400, 300));
    assert_eq!(ImageSize::NONE.cap((400, 300)), (400, 300));
    assert_eq!(size(1, 0).cap((400, 3)), (1, 1));
}

#[test]
fn front_matter_is_read_into_properties() {
    let doc = parse("---\ntitle: x\n---\n\n# Body\n");
    assert_eq!(kinds(&doc.blocks), ["properties", "heading"]);
    assert_eq!(doc.blocks[0].src, LineRange::new(1, 3));
    assert_eq!(doc.blocks[1].src, LineRange::line(5));
    // the note has an H1, so the title doesn't head it
    assert_eq!(doc.properties().unwrap().title.as_deref(), Some("x"));
    assert_eq!(doc.title(), None);
    assert_eq!(parse("---\ntitle: x\n---\n## Body\n").title(), Some("x"));
}

fn rows(doc: &Doc) -> Vec<(String, String, LineRange)> {
    let p = doc.properties().unwrap();
    (p.rows.iter())
        .map(|r| (r.key.to_string(), doc.plain_text(&r.value), r.src))
        .collect()
}

#[test]
fn properties_are_rows_of_a_key_and_its_value() {
    let text = "---\ntitle: A note\ntags: [one, '#two']\naliases:\n  - Other\n  - Else\n\
                up: \"[[Parent|the parent]]\"\nsite: see https://x.org/a.\ncssclasses: wide\n\
                nested:\n  a: 1\n---\nbody\n";
    let doc = parse(text);
    let row = |k: &str, v: &str, a: u32, b: u32| (k.into(), v.into(), LineRange::new(a, b));
    assert_eq!(
        rows(&doc),
        [
            row("title", "A note", 2, 2),
            row("tags", "#one #two", 3, 3),
            row("aliases", "Other, Else", 4, 6),
            row("up", "the parent", 7, 7),
            row("site", "see https://x.org/a.", 8, 8),
            // `cssclasses` is Obsidian's own, not shown
            row("nested", "a: 1 …", 10, 11),
        ]
    );
    let p = doc.properties().unwrap();
    // tags are styled, links are links
    let runs = doc.runs(&p.rows[1].value);
    assert!(
        runs.iter()
            .all(|r| doc.run_text(r) == " " || r.style == InlineStyle::TAG)
    );
    let link = |row: usize| doc.runs(&p.rows[row].value).iter().find_map(Run::link);
    let wiki = &doc.links[link(3).unwrap() as usize];
    assert_eq!(
        (&*wiki.dest, wiki.kind),
        ("Parent", LinkKind::Wiki { aliased: true })
    );
    let url = &doc.links[link(4).unwrap() as usize];
    assert_eq!(
        (&*url.dest, url.kind),
        ("https://x.org/a", LinkKind::Autolink)
    );
    // the source is a code block of its own, in YAML
    assert_eq!(p.source.lang.as_deref(), Some("yaml"));
    assert_eq!(p.source.first_line, 2);
    assert_eq!(doc.code_blocks().len(), 1);
    assert!(p.read);
}

#[test]
fn unreadable_and_toml_front_matter() {
    let doc = parse("---\n- a list\n---\nbody\n");
    let p = doc.properties().unwrap();
    assert!(!p.read && p.rows.is_empty());
    assert_eq!(&*p.source.text, "- a list\n");
    // TOML, Hugo's, read too; before, the `+++` was text
    let doc = parse("+++\ntitle = \"Hi\"\ndraft = false\n+++\nbody\n");
    assert_eq!(kinds(&doc.blocks), ["properties", "paragraph"]);
    let p = doc.properties().unwrap();
    assert_eq!(p.source.lang.as_deref(), Some("toml"));
    assert_eq!(
        rows(&doc)[1],
        ("draft".into(), "false".into(), LineRange::line(3))
    );
    assert_eq!(doc.title(), Some("Hi"));
}

/// pulldown-cmark's option took any `---` starting a block, then text, for front matter up
/// to the next `---`, and the text between was hidden.
#[test]
fn a_rule_then_text_in_a_note_is_no_front_matter() {
    let text = "intro\n\n---\nshown\n\nmore\n---\n## Section\n\n---\nlast\n...\n";
    let doc = parse(text);
    assert_eq!(
        kinds(&doc.blocks),
        [
            "paragraph",
            "rule",
            "paragraph",
            "heading",
            "heading",
            "rule",
            "paragraph"
        ]
    );
    let texts: Vec<_> = (doc.blocks.iter())
        .filter(|b| !matches!(b.kind, BlockKind::Rule))
        .map(|b| shown(&doc, b))
        .collect();
    assert_eq!(texts, ["intro", "shown", "more", "Section", "last ..."]);
    assert_eq!(doc.blocks[3].src, LineRange::new(6, 7));
}

#[test]
fn front_matter_after_a_blank_line_is_obsidians() {
    let obsidian = Dialect::Obsidian { line_breaks: false };
    let text = "---\n\ntitle: x\n---\n\n# Body %%c%%\n";
    let doc = parse_as(text, obsidian);
    assert_eq!(kinds(&doc.blocks), ["properties", "heading"]);
    assert_eq!(doc.blocks[1].src, LineRange::line(6));
    assert_eq!(shown(&doc, &doc.blocks[1]), "Body");
    assert_eq!(
        rows(&doc),
        [("title".into(), "x".into(), LineRange::line(3))]
    );
    // CommonMark: a rule, then a setext heading
    assert_eq!(kinds(&parse(text).blocks), ["rule", "heading", "heading"]);
    // a `%%` in it opens no comment
    let doc = parse_as("---\n\nx: '%%'\n---\nseen %%not%%\n", obsidian);
    assert_eq!(rows(&doc)[0].1, "%%");
    assert_eq!(shown(&doc, &doc.blocks[1]).trim_end(), "seen");
    // an Excalidraw drawing's, in any dialect: its notice in place of it (OBS-015)
    let text = "---\n\nexcalidraw-plugin: parsed\n\n---\n==⚠ Switch to EXCALIDRAW VIEW==\n";
    let doc = parse(text);
    assert_eq!(kinds(&doc.blocks), ["quote"]);
    assert_eq!(doc.blocks[0].src, LineRange::new(1, 6));
}

/// An Excalidraw drawing (OBS-015): a notice, then its text as Obsidian's dialect reads it,
/// in any, the plugin's banner and the drawing's data left out.
#[test]
fn a_drawing_is_its_notice_and_its_text() {
    let text = "---\n\nexcalidraw-plugin: parsed\ntags: [excalidraw]\n\n---\n\
                ==⚠  Switch to EXCALIDRAW VIEW in the MORE OPTIONS menu. ⚠==\n\n\n\
                # Excalidraw Data\n## Text Elements\ntwo\nlines ^abcd1234\n\n\
                %%\n## Drawing\n```compressed-json\nN4Ig\n```\n%%";
    for doc in [
        parse(text),
        parse_as(text, Dialect::Obsidian { line_breaks: false }),
    ] {
        assert_eq!(
            kinds(&doc.blocks),
            ["quote", "heading", "heading", "paragraph"]
        );
        let BlockKind::Quote {
            callout: Some(c), ..
        } = &doc.blocks[0].kind
        else {
            panic!()
        };
        assert_eq!(c.kind, CalloutKind::Info);
        assert_eq!(doc.blocks[0].src, LineRange::new(1, 7));
        // the id hidden, and naming its text
        assert_eq!(block_ids(&doc)[0].0, "abcd1234");
        assert_eq!(doc.blocks[3].src, LineRange::new(12, 13));
        assert!(!shown(&doc, &doc.blocks[3]).contains('^'));
    }
    // in CommonMark, its lines kept, as Obsidian's default keeps them
    let doc = parse(text);
    let BlockKind::Paragraph(p) = &doc.blocks[3].kind else {
        panic!()
    };
    let kinds: Vec<_> = doc.runs(p).iter().map(Run::kind).collect();
    assert_eq!(kinds, [RunKind::Text, RunKind::HardBreak, RunKind::Text]);
}

/// Quotes and lists past `MAX_NESTING` fold into the last, keeping what they hold.
#[test]
#[cfg_attr(miri, ignore)]
fn nesting_stops_at_its_limit() {
    fn depth(blocks: &[Block]) -> usize {
        (blocks.iter())
            .map(|b| match &b.kind {
                BlockKind::Quote { blocks, .. } => 1 + depth(blocks),
                BlockKind::List(l) => {
                    1 + l.items.iter().map(|i| depth(&i.blocks)).max().unwrap_or(0)
                }
                _ => 0,
            })
            .max()
            .unwrap_or(0)
    }
    let quotes = parse(&format!("{}a\n", ">".repeat(10_000)));
    assert_eq!(depth(&quotes.blocks), blocks::MAX_NESTING as usize);
    let mixed = parse(&format!("{}[ ] a\n", "> - ".repeat(10_000)));
    assert_eq!(depth(&mixed.blocks), blocks::MAX_NESTING as usize);
    for doc in [quotes, mixed] {
        let mut tasks = 0;
        let mut text = String::new();
        doc.each_block(&mut |b| match &b.kind {
            BlockKind::List(l) => tasks += l.items.iter().filter(|i| i.task.is_some()).count(),
            BlockKind::Paragraph(inl) => text.push_str(&doc.plain_text(inl)),
            _ => {}
        });
        // the folded item's marker is its text's, not an outer item's
        assert_eq!(tasks, 0);
        assert!(text.ends_with('a'), "{text:?}");
    }
}

#[test]
fn hostile_input_does_not_panic() {
    for text in [
        "",
        "\n\n\n",
        "- [ ]",
        "[^x]",
        "> - > - > ```\n",
        "|a|\n|-|\n|![x](y)|",
        "<br>",
        "***\n---\n___",
        "[[]]",
        "\u{0}\u{feff}#",
    ] {
        parse(text);
    }
}

/// What a look ahead, a stack or a copy could make quadratic, each repeated to a length where that takes
/// minutes: with the parser's bounds ([`inline`]'s fuel and the like) every one takes well under a second.
#[test]
#[cfg_attr(miri, ignore)]
fn hostile_input_takes_time_in_its_length() {
    // a start, what is repeated, and an end
    let patterns: &[(&str, &str, &str)] = &[
        ("", "[", ""),
        ("", "![", ""),
        ("", "[[", ""),
        ("", "[a](", ""),
        ("", "[a](<b", ""),
        ("", "[a](b \"", ""),
        ("", "[a](b '", ""),
        ("", "[a](b (", ""),
        ("", "[a][", ""),
        ("", "[a][b", "\n\n[c]: d"),
        ("", "[a\\]", "\n\n[c]: d"),
        ("", "*a ", ""),
        ("", " a*", ""),
        ("", "*a_ ", ""),
        ("", "**a *", ""),
        ("", "*a **a ", ""),
        ("", "a**b", "c* "),
        ("", "*a ~~b _c ", ""),
        ("", "~a ", ""),
        ("", "==a ", ""),
        ("", "a==", ""),
        ("", "$1", ""),
        ("", "$$a", ""),
        ("", "${", ""),
        ("", "$a}", ""),
        ("", "$`", ""),
        ("", "$a{$", ""),
        ("", "<", ""),
        ("", "<a ", ""),
        ("", "<a b=\"", ""),
        ("", "<a b='\n", ""),
        ("", "a<!--", ""),
        ("", "a<?", ""),
        ("", "a<![CDATA[", ""),
        ("", "a<!X ", ""),
        ("", "<a@", ""),
        ("", "&", ""),
        ("", "&#1", ""),
        ("", "&a", ""),
        ("", "\\", ""),
        ("", "a\\\n", ""),
        ("", "`a``b```", ""),
        ("", ">", "a"),
        ("", "> ", "a"),
        ("", "- ", "a"),
        ("", "1. ", "a"),
        ("", "-\n\n", ""),
        ("", "> - ", "a"),
        ("", "- > ", "a\n"),
        ("", " ", "a"),
        ("", "\t", "a"),
        ("", "a\n", ""),
        ("", "a\r", ""),
        ("", "#", ""),
        ("", "# a\n", ""),
        ("", "[a]: b\n", ""),
        ("", "[a]: b \"\n", ""),
        ("", "[a]: b\n===\n", ""),
        ("", "[^a]: b\n", ""),
        ("", "[^a]", "\n\n[^a]: b"),
        ("", "[^a]: [^b]: ", ""),
        ("", "|", ""),
        ("", "|a", "|\n|-|"),
        ("", "a|b\n-|-\n", ""),
        ("", "| a\n", ""),
        ("", "```\n", ""),
        ("", "~~~a\n", ""),
        ("", "<div>\n", ""),
        ("", "<pre\n", ""),
        ("", "^a ", ""),
        ("", "a ^a\n\n", ""),
        ("", "^a\n\n", ""),
        ("", "%%", ""),
        ("", "%% ` ", ""),
        ("", "#a ", ""),
        ("", "\\#a ", ""),
        ("", "[!a] ", ""),
        ("", "> [!a]\n", ""),
        ("", "> [!note]\n\n", ""),
        ("", "- [/] a\n", "\n[/]: b"),
        ("", "=", ""),
        ("", "[a](b)", ""),
        ("", "![a](b)", ""),
        ("", "[[a|b]]", ""),
        ("", "![[a|1x1]]", ""),
    ];
    // scaled to the build: debug assertions and no inlining take ~30 times as long
    let size = if cfg!(debug_assertions) {
        60_000
    } else {
        1_000_000
    };
    let mut texts: Vec<(String, String)> = (patterns.iter())
        .map(|(a, many, z)| {
            let text = format!("{a}{}{z}", many.repeat(size / many.len()));
            (format!("{many:?}"), text)
        })
        .collect();
    // what is long twice over
    let n = size / 4;
    let nested = |open: &str, close: &str| {
        let k = n / (open.len() + close.len()) * 2;
        format!("{}a{}", open.repeat(k), close.repeat(k))
    };
    let more = [
        ("nested images", nested("![", "](u)")),
        ("nested images with text", nested("![b", "](u)")),
        ("nested links", nested("[", "](u)")),
        ("nested emphasis", nested("*a ", " a*")),
        (
            "nested emphasis of both kinds",
            nested("*a **b ", " b** a*"),
        ),
        ("nested emphasis, one run", nested("*", "*")),
        (
            "nested emphasis in a link",
            format!("[{}](u)", nested("*a ", " a*")),
        ),
        ("nested wiki links", nested("[[", "]]")),
        (
            "brackets, then links",
            format!("{}{}", "[".repeat(n), "[a](b)".repeat(n / 6)),
        ),
        (
            "brackets, then wiki links",
            format!("{}{}", "[[".repeat(n / 2), "[[a]]".repeat(n / 5)),
        ),
        (
            "brackets, then autolinks",
            format!("{}{}", "[".repeat(n), "<a:b>".repeat(n / 5)),
        ),
        ("a wide table of short rows", {
            let wide = "|a".repeat(n / 4);
            format!("{wide}|\n{}|\n{}", "|-".repeat(n / 4), "|b\n".repeat(n / 3))
        }),
        ("a long definition used often", {
            format!("[a]: <{}>\n\n{}", "b".repeat(n), "[a]".repeat(n / 3))
        }),
        ("backtick runs of every length", {
            (1..)
                .map(|i| "`".repeat(i) + "a")
                .take(1400.min(n / 100))
                .collect()
        }),
        ("deep lists, then blank lines", {
            format!("{}a\n{}b", "- ".repeat(n / 2), "\n".repeat(n))
        }),
        ("deep lists in a quote, then its lines", {
            format!("> {}a\n{}", "- ".repeat(n / 2), ">\n".repeat(n / 2))
        }),
        ("a deep list by indents", {
            let lines = (0..700).map(|i| format!("{}- a\n", "  ".repeat(i)));
            lines.collect()
        }),
        ("an image in each link", "[![a](b)](c)".repeat(n / 12)),
    ];
    texts.extend(more.map(|(name, text)| (name.to_owned(), text)));
    let dialects = [Dialect::CommonMark, Dialect::Obsidian { line_breaks: true }];
    let mut slow = Vec::new();
    for (name, text) in &texts {
        for dialect in dialects {
            let text = Text::from(text.as_str());
            let start = std::time::Instant::now();
            let doc = markdown(&text, dialect, None).expect("a note under the limit");
            let took = start.elapsed();
            assert!(doc.text.added.len() < 8 * text.len(), "{name}: text added");
            if std::env::var_os("SAY").is_some() {
                println!("{:>8.1} ms  {name}", took.as_secs_f64() * 1e3);
            }
            if took.as_secs_f64() > 2.0 {
                slow.push(format!("{name}: {took:?}"));
            }
        }
    }
    assert!(slow.is_empty(), "{slow:#?}");
}

const OBSIDIAN: Dialect = Dialect::Obsidian { line_breaks: true };

/// Pieces of markdown, each a note and all of them one: what the two parsers must read alike.
const SNIPPETS: &str = include_str!("snippets.md");

/// CommonMark's examples, each a note. Read as the test runs, not built in: the published crate leaves the
/// spec out, whose license is its own (tests/commonmark/README.md).
fn spec_examples() -> Vec<String> {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/commonmark/spec.txt");
    let spec = std::fs::read_to_string(path).expect("CommonMark's spec, in ada's repository");
    let examples = reference::spec_examples(&spec);
    assert_eq!(examples.len(), 652, "the examples of CommonMark 0.31.2");
    examples
}

/// The notes both parsers must read alike: the snippets, the fixtures and the spec's examples.
fn shared_notes() -> Vec<String> {
    let notes = [
        SNIPPETS,
        include_str!("../../../tests/fixtures/basics.md"),
        include_str!("../../../tests/fixtures/code.md"),
        include_str!("../../../tests/fixtures/diagrams.md"),
        include_str!("../../../tests/fixtures/footnotes.md"),
        include_str!("../../../tests/fixtures/lists.md"),
        include_str!("../../../tests/fixtures/properties.md"),
        include_str!("../../../tests/fixtures/quotes.md"),
        include_str!("../../../tests/fixtures/tables.md"),
        include_str!("../../../tests/fixtures/wide.md"),
    ];
    (SNIPPETS.split("\n%\n").chain(notes))
        .map(str::to_owned)
        .chain(spec_examples())
        .collect()
}

/// Every snippet, fixture and example of CommonMark's spec reads as pulldown-cmark's events read (PAR-025), in
/// both dialects, with every kind of line end. `examples/against_reference.rs` checks the same over other spec
/// files, corpora and notes made at random.
#[test]
#[cfg_attr(miri, ignore)]
fn notes_read_as_the_reference_reads_them() {
    for text in shared_notes() {
        for text in [text.replace('\n', "\r\n"), text.trim_end().to_owned(), text] {
            for dialect in [Dialect::CommonMark, OBSIDIAN] {
                let own = reference::compared(parse_as(&text, dialect));
                let theirs = reference::compared(reference::parse_as(&text, dialect));
                assert_eq!(
                    format!("{own:#?}"),
                    format!("{theirs:#?}"),
                    "{dialect:?} {text:?}"
                );
            }
        }
    }
}

/// Where ada reads a note otherwise than pulldown-cmark does, on purpose: the spec says so, or what ada showed
/// was a fault.
#[test]
fn what_differs_from_the_reference() {
    let runs = |md: &str| -> Vec<String> {
        let doc = parse(md);
        assert_ne!(
            format!("{:?}", reference::compared(parse(md))),
            format!("{:?}", reference::compared(reference::parse(md))),
            "the same by now: {md:?}"
        );
        let texts = doc.runs.iter().filter(|r| !r.text.is_empty());
        texts.map(|r| doc.run_text(r).to_owned()).collect()
    };
    // a tag closes over a line's end, and a comment's and a title's escapes hold past one
    assert_eq!(runs("a</t\n    >b"), ["a", "b"]);
    assert_eq!(runs("[a](b \"\n\\\")"), ["[a](b \"", "\")"]);
    // a lone `~` is no part of a `~~`, and an escaped `=` none of a `==`
    assert_eq!(runs("~~y~ z~~"), ["y~ z"]);
    assert_eq!(runs("\\==a=="), ["==a=="]);
    // a link's title is set apart by a blank
    assert_eq!(runs("[a](<d,e>(c))"), ["[a](<d,e>(c))"]);
    // a delimiter row's cells are hyphens with colons at their ends
    assert_eq!(runs("a | b\n-:- | -"), ["a | b", "-:- | -"]);
    // a wiki link's bar escaped in a table's cell leaves its target whole
    let doc = parse("| a |\n|---|\n| [[x\\|y]] |");
    assert_eq!(&*doc.links[0].dest, "x");
    // one with nothing after its bar shows its target
    assert_eq!(runs("[[k|]]"), ["k"]);
    // one wrapped over a line's end is a link to its words
    let doc = parse("see [[note#A long\n  heading|it]] and [[b\nc]]");
    let dests: Vec<&str> = doc.links.iter().map(|l| &*l.dest).collect();
    assert_eq!(dests, ["note#A long heading", "b c"]);
    // a list a tab in starts on its own line
    let doc = parse("- a\n\n-\n\t- b");
    let inner = &list(&doc.blocks[0]).items[1].blocks[0];
    assert_eq!(inner.src.start, 4);
    // code over a line's end is joined by one space, the next line's indent gone
    assert_eq!(parsed_text("a `b\n   c` d"), "a b c d");
    // no label defined, no status: a link
    let doc = parse("- [/] a\n\n[/]: x");
    assert_eq!(
        (list(&doc.blocks[0]).items[0].task, doc.links.len()),
        (None, 1)
    );
}

fn parsed_text(md: &str) -> String {
    let doc = parse(md);
    shown(&doc, &doc.blocks[0])
}

/// A document stopped at any line and gone on with is the whole one's, and its blocks are the first of it.
#[test]
#[cfg_attr(miri, ignore)]
fn a_first_screen_gone_on_with_is_the_whole_note() {
    for text in shared_notes() {
        let text = Text::from(text);
        for dialect in [Dialect::CommonMark, OBSIDIAN] {
            let whole = parse_text(&text, dialect);
            let tops = |doc: &Doc| -> Vec<String> {
                let blocks = doc.blocks.iter();
                let own = blocks.filter(|b| !matches!(b.kind, BlockKind::FootnoteDefs));
                own.map(|b| format!("{b:?}")).collect()
            };
            let all = tops(&whole);
            for lines in 0..whole.line_count().min(80) + 1 {
                let (mut doc, rest) = parse_head(&text, dialect, lines);
                assert!(all.starts_with(&tops(&doc)), "to line {lines} of {text:?}");
                assert_eq!(doc.line_starts, whole.line_starts);
                let next = all.len() - tops(&doc).len();
                // what is left may show nothing, as a paragraph of tags alone does; past the last line
                // nothing is left
                let left = next > 0 || doc.unit_count < whole.unit_count;
                assert!(rest.is_some() || !left, "to line {lines} of {text:?}");
                assert!(rest.is_none() || lines < whole.line_count(), "{text:?}");
                if let Some(rest) = rest {
                    rest.finish(&mut doc);
                }
                assert_eq!(
                    format!("{doc:?}"),
                    format!("{whole:?}"),
                    "from line {lines}"
                );
            }
        }
    }
}

#[test]
fn a_note_is_shared_not_copied() {
    let text = Text::from("plain *text* and `code`, &amp; more\n\n- a [link](b)\n");
    let doc = parse_text(&text, Dialect::CommonMark);
    assert!(std::ptr::eq(doc.text.note.as_ptr(), text.as_ptr()));
    // but for what it doesn't hold as written
    assert_eq!(doc.text.added, "&");
    assert_eq!(shown(&doc, &doc.blocks[0]), "plain text and code, & more");
}

/// An old Mac's line ends (CommonMark takes a `\r` alone for one) end lines of markdown, not the document's
/// lines, which git and an editor count by newlines.
#[test]
fn a_return_alone_ends_a_line() {
    let doc = parse("# a\rb\rc\n\n- d\re\n");
    assert_eq!(kinds(&doc.blocks), ["heading", "paragraph", "list"]);
    let src: Vec<_> = doc
        .blocks
        .iter()
        .map(|b| (b.src.start, b.src.end))
        .collect();
    assert_eq!(src, [(1, 1), (1, 1), (3, 3)]);
    assert_eq!(doc.line_starts, [0, 8, 9]);
    assert_eq!(shown(&doc, &doc.blocks[1]), "b c");
    assert!(doc.runs.iter().all(|r| !doc.run_text(r).contains('\r')));
}

/// A `%%` in a drawing's banner, which its notice stands for, opens no comment: one hid the note from before
/// where its markdown starts (the `markdown` fuzz target's).
#[test]
fn a_drawings_banner_holds_no_comment() {
    let front = "---\nexcalidraw-plugin: parsed\n---\n\n==⚠  Switch %% to EXCALIDRAW VIEW ==\n";
    let doc = parse(&format!("{front}\na %%b%% c\n"));
    assert_eq!(kinds(&doc.blocks), ["quote", "paragraph"]);
    assert_eq!(shown(&doc, &doc.blocks[1]), "a c");
}
