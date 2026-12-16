//! What stands before a note's text: its front matter, read into its first block, the properties
//! (ADR-46), or a drawing's notice.

use crate::doc::front::{self, Front};
use crate::doc::{
    BlockKind, Callout, CalloutKind, InlineStyle, Inlines, LineRange, LinkId, LinkKind, LinkRef,
    Properties, Property, Run, RunKind, Slots, props,
};

use super::build::Build;

/// An Excalidraw drawing's first line (OBS-015).
const DRAWING: &str = "An Excalidraw drawing, shown as its text";

impl Build<'_> {
    /// The note's front matter read into its properties (OBS-010): the first block, made before any
    /// other, so its source and rows take the first code id and search units. Each row's value is runs
    /// of plain text, but for its `[[links]]` and URLs, which are links, and a `tags` value's items,
    /// tags (`#` before each, as in the note). Not for an Excalidraw drawing's, whose keys are the
    /// plugin's: [`Build::drawing`] names it.
    #[cold]
    pub fn properties(&mut self) {
        let Some(Front {
            body, end, lang, ..
        }) = front::read(self.note.text, self.note.obsidian)
        else {
            return;
        };
        let body = body.start..body.end;
        let starts = &self.note.ix.starts;
        // the last of `starts` is the text's end
        let line = |at: usize| {
            let lines = &starts[..starts.len() - 1];
            lines.partition_point(|&s| s as usize <= at).max(1) as u32
        };
        let first = line(body.start);
        let close = line(end.saturating_sub(1)).max(first);
        let body = &self.note.text[body];
        let read = props::read(body, lang);
        let count = crate::doc::lines::code_line_count(body) as u32;
        let source = self.code_of(Some(lang.name().into()), body, (first, count), true);
        let mut rows = Vec::new();
        let mut title = None;
        for p in read.iter().flatten().filter(|p| !props::is_hidden(&p.key)) {
            let src = LineRange::new(first + p.lines.start, first + p.lines.end - 1);
            if &*p.key == "title"
                && let props::Value::Text(t) = &p.value
                && !t.trim().is_empty()
            {
                title = Some(t.trim().into());
            }
            let start = self.out.runs.len() as u32;
            self.value(&p.value, props::is_tags(&p.key), src.start);
            let runs = Slots {
                start,
                end: self.out.runs.len() as u32,
            };
            let unit = self.unit();
            rows.push(Property {
                key: (*p.key).into(),
                value: Inlines { runs, unit },
                src,
            });
        }
        let properties = Box::new(Properties {
            rows,
            source,
            read: read.is_some(),
            title,
        });
        self.put(
            move || BlockKind::Properties(properties),
            LineRange::new(1, close),
        );
    }

    /// An Excalidraw drawing's notice (OBS-015), a callout of one line in place of its front
    /// matter and the plugin's banner, which end at `end`: the drawing's text follows it, its data
    /// cut off ([`front::drawing`]).
    #[cold]
    pub fn drawing(&mut self, end: usize) {
        let close = (self.note.ix.starts).partition_point(|&s| (s as usize) < end) as u32;
        let start = self.out.runs.len() as u32;
        self.value_run(DRAWING, InlineStyle::NONE, None, 1);
        let title = Inlines {
            runs: Slots {
                start,
                end: self.out.runs.len() as u32,
            },
            unit: self.unit(),
        };
        let notice = BlockKind::Quote {
            callout: Some(Callout {
                kind: CalloutKind::Info,
                title,
                fold: None,
            }),
            blocks: Vec::new(),
        };
        self.put(move || notice, LineRange::new(1, close.max(1)));
    }

    /// A property's value as runs on line `line`: a list's items joined by `, `, tags' by a
    /// space.
    fn value(&mut self, value: &props::Value<'_>, tags: bool, line: u32) {
        if tags {
            for (i, tag) in props::items(value, true).into_iter().enumerate() {
                if i > 0 {
                    self.value_run(" ", InlineStyle::NONE, None, line);
                }
                let tag = tag.strip_prefix('#').unwrap_or(tag);
                self.value_run("#", InlineStyle::TAG, None, line);
                self.value_run(tag, InlineStyle::TAG, None, line);
            }
            return;
        }
        match value {
            props::Value::Empty => {}
            props::Value::Text(t) => self.value_text(t, line),
            props::Value::List(items) => {
                for (i, item) in items.iter().enumerate() {
                    if i > 0 {
                        self.value_run(", ", InlineStyle::NONE, None, line);
                    }
                    self.value_text(item, line);
                }
            }
            props::Value::Cut(t) => {
                self.value_text(t, line);
                self.value_run(" …", InlineStyle::NONE, None, line);
            }
        }
    }

    /// A value's `text`: `[[links]]` (with an alias after a `|`) and `http(s)://` URLs are links,
    /// the rest plain, as Obsidian shows a text property.
    fn value_text(&mut self, text: &str, line: u32) {
        // where the next `[[` and the next URL start, each looked for again only once passed, and
        // whether a `]]` may still close one: looked for from the rest of the value each time,
        // a value of many links, or of many `[[` that don't close, was quadratic (PAR-013)
        let find = |from: usize, p: &str| text[from..].find(p).map(|i| from + i);
        let url_at = |from| {
            ["https://", "http://"]
                .iter()
                .filter_map(|p| find(from, p))
                .min()
        };
        let (mut wiki, mut url) = (find(0, "[["), url_at(0));
        let mut closes = true;
        let mut at = 0;
        while at < text.len() {
            if wiki.is_some_and(|w| w < at) {
                wiki = find(at, "[[");
            }
            if url.is_some_and(|u| u < at) {
                url = url_at(at);
            }
            let next = wiki.into_iter().chain(url).min().unwrap_or(text.len());
            self.value_run(&text[at..next], InlineStyle::NONE, None, line);
            at = next;
            let rest = &text[at..];
            if rest.is_empty() {
                break;
            }
            let end = match rest.strip_prefix("[[") {
                Some(inner) if closes => inner.find("]]").or_else(|| {
                    closes = false;
                    None
                }),
                _ => None,
            };
            if let Some(end) = end.filter(|&end| end > 0) {
                let inner = &rest[2..];
                let (dest, shown) = inner[..end].split_once('|').unwrap_or((&inner[..end], ""));
                let kind = LinkKind::Wiki {
                    aliased: !shown.is_empty(),
                };
                let link = self.value_link(dest.trim(), kind, line);
                let shown = if shown.is_empty() { dest } else { shown };
                self.value_run(shown.trim(), InlineStyle::NONE, Some(link), line);
                at += 2 + end + 2;
            } else if rest.starts_with("http") {
                let end = rest.find(char::is_whitespace).unwrap_or(rest.len());
                // punctuation that ends a sentence ends the URL
                let end = rest[..end]
                    .trim_end_matches(['.', ',', ';', ':', ')', ']', '"', '\''])
                    .len();
                let url = &rest[..end];
                let link = self.value_link(url, LinkKind::Autolink, line);
                self.value_run(url, InlineStyle::NONE, Some(link), line);
                at += end;
            } else {
                // `[[` that doesn't close: as written
                self.value_run("[[", InlineStyle::NONE, None, line);
                at += 2;
            }
        }
    }

    fn value_link(&mut self, dest: &str, kind: LinkKind, line: u32) -> LinkId {
        self.out.links.push(LinkRef {
            dest: dest.into(),
            title: "".into(),
            kind,
            src_line: line,
            size: Default::default(),
        });
        self.out.links.len() as LinkId - 1
    }

    /// A run of a property's value: `text` in `style`, a link's when `link` is.
    fn value_run(&mut self, text: &str, style: InlineStyle, link: Option<LinkId>, line: u32) {
        if text.is_empty() {
            return;
        }
        let text = self.out.add(text);
        let run = Run::new(text, style, link, line, RunKind::Text);
        self.out.runs.push(run);
    }
}
