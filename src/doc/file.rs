//! Documents that aren't markdown: a code or text file becomes one code block, and an image file
//! one image block, so that everything downstream treats them the way it treats a note.

use crate::text::Text;

use super::lines::{code_line_count, line_starts};
use super::{
    Block, BlockKind, CodeBlock, Doc, ImageSize, LineRange, LinkKind, LinkRef, UnitId, content_hash,
};

/// A whole file of code in `lang`, or of plain text when there is none. A mermaid file draws
/// its diagram, as a mermaid block in a note does.
pub fn code(text: &str, lang: Option<&str>) -> Doc {
    code_of(text.into(), lang)
}

/// [`code`] of `text`, which the block shares with whoever else holds it: the document's text,
/// when the file shows as it is.
pub fn code_of(text: Text, lang: Option<&str>) -> Doc {
    let lines = code_line_count(&text) as UnitId;
    let starts = line_starts(&text);
    Doc {
        blocks: vec![Block {
            kind: BlockKind::Code(Box::new(CodeBlock {
                id: 0,
                lang: lang.map(Into::into),
                hash: content_hash(&text),
                first_line: 1,
                fenced: false,
                whole_file: true,
                first_unit: 0,
                diagram: super::diagram(lang, &text),
                colors: None,
                text,
            })),
            src: LineRange::new(1, lines),
        }],
        line_starts: starts,
        code_count: 1,
        unit_count: lines,
        ..Doc::default()
    }
}

/// Text in its own colors (FEAT-022): `colored`, the input with its escapes, shown without them
/// as a whole file of [`crate::highlight::ANSI`], whose highlighting reads them. Its hash is the
/// input's, so that the same text in other colors is highlighted again.
pub fn colored(colored: &str) -> Doc {
    colored_of(&colored.into())
}

/// [`colored`], its block sharing `colored` with whoever else holds it: the document's text.
pub fn colored_of(colored: &Text) -> Doc {
    let text = crate::highlight::ansi_shown(colored);
    let mut doc = code(&text, Some(crate::highlight::ANSI));
    if let Some(BlockKind::Code(code)) = doc.blocks.first_mut().map(|b| &mut b.kind) {
        code.hash = content_hash(colored);
        code.colors = Some(colored.clone());
    }
    doc
}

/// More of a file [`code`] or [`colored`] made a document of (FEAT-027): `shown`, whole lines
/// but at the input's end, appended to its block, whose text ends a line; with `colored`, the
/// same lines with their escapes, of text in its own colors. Its lines and search units go on
/// from where they were, and its hash from the one it had. A block that shares the document's
/// text takes `shared`, that text grown by them already, in place of growing its own. False, and
/// nothing changes, for a document that isn't one such block, or a diagram.
pub fn append(doc: &mut Doc, (shown, colored): (&str, Option<&str>), shared: &Shared) -> bool {
    let [
        Block {
            kind: BlockKind::Code(code),
            src,
        },
    ] = &mut doc.blocks[..]
    else {
        return false;
    };
    if !code.whole_file
        || code.diagram.is_some()
        || !code.text.ends_with('\n')
        // one blank line counts as none, until the lines after it come
        || doc.unit_count == 0
        || code.colors.is_some() != colored.is_some()
    {
        return false;
    }
    if shown.is_empty() {
        return true;
    }
    let at = code.text.len() as u32;
    // a blank line alone is one here ([`super::more_lines`])
    let added = code_line_count(shown).max(1) as UnitId;
    match &shared.text {
        Some(text) => code.text = text.clone(),
        None => code.text.push_str(shown),
    }
    code.hash = hash_on(code.hash, colored.unwrap_or(shown));
    if let (Some(colors), Some(new)) = (&mut code.colors, colored) {
        match &shared.colors {
            Some(text) => *colors = text.clone(),
            None => colors.push_str(new),
        }
    }
    doc.line_starts
        .extend(line_starts(shown).into_iter().map(|s| at + s));
    doc.unit_count += added;
    src.end = src.start + doc.unit_count.max(1) - 1;
    true
}

/// What a block that shares the document's text takes from it when it grows ([`append`]): its
/// text, or its text's colors.
#[derive(Default)]
pub struct Shared {
    pub text: Option<Text>,
    pub colors: Option<Text>,
}

/// A hash of text that follows text hashed to `prev`: another key for the block it grows.
fn hash_on(prev: u64, text: &str) -> u64 {
    use std::hash::BuildHasher;
    foldhash::quality::FixedState::with_seed(0).hash_one((prev, text))
}

/// A piece of a longer file of code or text, printed a piece at a time (O-52): its lines, the
/// first of them line `first_line` of the file. `hash` stands in for a hash of the text, which
/// only has to tell the pieces apart. As the [whole file](CodeBlock::whole_file) it comes from,
/// it is its lines alone, so the pieces' rows add up to the file's.
pub fn code_piece(text: Text, lang: Option<&str>, first_line: u32, hash: u64) -> Doc {
    // a blank line alone is one of the file's
    let lines = code_line_count(&text).max(usize::from(!text.is_empty())) as UnitId;
    Doc {
        blocks: vec![Block {
            kind: BlockKind::Code(Box::new(CodeBlock {
                id: 0,
                lang: lang.map(Into::into),
                text,
                hash,
                first_line,
                fenced: false,
                whole_file: true,
                first_unit: 0,
                diagram: None,
                colors: None,
            })),
            src: LineRange::new(first_line, first_line + lines.max(1) - 1),
        }],
        code_count: 1,
        unit_count: lines,
        ..Doc::default()
    }
}

/// An image file: the document's one image, captioned with the file's `name`.
pub fn image(name: &str) -> Doc {
    Doc {
        blocks: vec![Block {
            kind: BlockKind::Image {
                link: 0,
                alt: name.into(),
                unit: 0,
            },
            src: LineRange::NONE,
        }],
        links: vec![LinkRef {
            dest: dest(name).into(),
            title: "".into(),
            kind: LinkKind::Image,
            src_line: 0,
            size: ImageSize::NONE,
        }],
        line_starts: vec![0],
        unit_count: 1,
        ..Doc::default()
    }
}

/// A link to the file `name` next to the document, escaped so that it reads back as that name
/// rather than as a fragment or a scheme.
pub fn dest(name: &str) -> String {
    let mut out = String::with_capacity(name.len());
    for c in name.chars() {
        match c {
            '%' => out.push_str("%25"),
            '#' => out.push_str("%23"),
            ':' => out.push_str("%3A"),
            c => out.push(c),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::links::{LocalTarget, Target};

    #[test]
    fn a_code_file_is_one_block_from_line_one() {
        let doc = code("fn main() {}\n\nlet x;\n", Some("Rust"));
        let [block] = &doc.blocks[..] else {
            panic!("{:?}", doc.blocks);
        };
        let BlockKind::Code(code) = &block.kind else {
            panic!("{block:?}");
        };
        assert_eq!(
            (code.first_line, code.fenced, code.whole_file),
            (1, false, true)
        );
        assert_eq!(code.lang.as_deref(), Some("Rust"));
        assert_eq!(block.src, LineRange::new(1, 3));
        assert_eq!(
            (doc.code_count, doc.unit_count, doc.line_count()),
            (1, 3, 3)
        );
        assert_eq!(super::code("", None).unit_count, 0);
    }

    #[test]
    fn an_image_links_to_its_own_file() {
        for name in ["pic.png", "50% #2.png", "c:d.jpg"] {
            let doc = image(name);
            assert_eq!(
                Target::of(&doc.links[0]),
                Target::Local {
                    target: LocalTarget::Path(name.into()),
                    frag: None,
                },
                "{name}"
            );
        }
    }
}
