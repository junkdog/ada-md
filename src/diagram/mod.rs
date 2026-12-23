//! Mermaid diagrams drawn as text (ADR-35): a ```` ```mermaid ```` block is parsed once with its
//! Doc and drawn for each layout onto a [`Canvas`], in the theme's `block.diagram_*` styles. A
//! kind ada doesn't draw, a diagram that doesn't parse or one past the limits shows as its
//! source, highlighted like any code block.

mod canvas;
pub mod gantt;
pub mod graph;
pub mod sequence;

use unicode_width::UnicodeWidthChar;

pub use canvas::{Canvas, Lines};

use crate::layout::wrap::cut;
use crate::theme::{DiagramLines, Glyphs, TableBorder};

/// A parsed diagram, width-independent.
#[derive(Debug)]
pub enum Diagram {
    Sequence(sequence::Sequence),
    /// A flowchart, a state or a class diagram.
    Graph(graph::Graph),
    Gantt(gantt::Gantt),
}

/// The most cells a drawn diagram may have; a bigger one shows as source. A [`Canvas`] never holds
/// more, whatever is drawn on it.
const MAX_CELLS: usize = 2_000_000;

/// The most statements a diagram may have.
const MAX_STATEMENTS: usize = 2_000;

/// A mermaid block's fence language, and the language a `.mmd` file or sniffed stdin is shown in.
pub const LANG: &str = "mermaid";

/// Whether `src` starts as a mermaid diagram: the kind's header (front matter and `%%` comments
/// aside), then a statement. Any kind mermaid has counts, the ones ada only shows as code too
/// (`erDiagram`, `pie`, `mindmap`, ...). How stdin and files with no extension are told to be
/// mermaid, so the header stands alone (but `pie`'s title, and `gitGraph`'s direction), and
/// `graph` must name its direction: no line of prose reads as one.
pub fn is_diagram(src: &str) -> bool {
    let mut lines = statements(src);
    let Some((_, header)) = lines.next() else {
        return false;
    };
    let (header, inline) = header.split_once(';').unwrap_or((header, ""));
    let mut words = header.split_whitespace();
    let (kind, dir) = (words.next(), words.next());
    let directed = dir.is_some_and(|d| graph::Dir::parse(d).is_some());
    let kind = match kind {
        Some(
            "sequenceDiagram" | "gantt" | "stateDiagram" | "stateDiagram-v2" | "classDiagram"
            | "classDiagram-v2",
        ) => dir.is_none(),
        Some("flowchart" | "flowchart-elk") => dir.is_none() || directed,
        Some("graph") => directed,
        // the kinds ada shows as code, not drawn: a file of one is still mermaid (FEAT-020)
        Some(
            "erDiagram" | "journey" | "mindmap" | "timeline" | "quadrantChart"
            | "requirementDiagram" | "C4Context" | "C4Container" | "C4Component" | "C4Dynamic"
            | "C4Deployment" | "zenuml" | "kanban" | "sankey" | "sankey-beta" | "xychart-beta"
            | "block" | "block-beta" | "packet" | "packet-beta" | "architecture-beta"
            | "radar-beta" | "treemap-beta",
        ) => dir.is_none(),
        Some("gitGraph" | "gitGraph:") => dir.is_none_or(|d| d.trim_end_matches(':').len() == 2),
        // `pie`, `pie showData`, `pie title Some words`: the title's words end the header
        Some("pie") if dir.is_none_or(|d| d == "showData" || d == "title") => {
            return lines.next().is_some();
        }
        _ => false,
    };
    kind && words.next().is_none() && (!inline.trim().is_empty() || lines.next().is_some())
}

/// Parse a mermaid block's text. `None` for the kinds ada doesn't draw and for anything that
/// doesn't parse.
pub fn parse(src: &str) -> Option<Diagram> {
    let mut lines = statements(src);
    let (_, header) = lines.next()?;
    let kind = header.split_whitespace().next()?;
    let source = Source::of(src);
    match kind {
        "sequenceDiagram" => sequence::parse(lines, source).map(Diagram::Sequence),
        "flowchart" | "flowchart-elk" | "graph" | "stateDiagram" | "stateDiagram-v2"
        | "classDiagram" | "classDiagram-v2" => {
            graph::parse(kind, header, lines, source).map(Diagram::Graph)
        }
        "gantt" => gantt::parse(lines, source).map(Diagram::Gantt),
        _ => None,
    }
}

/// A diagram drawn at one width.
#[derive(Debug)]
pub struct Drawn {
    pub canvas: Canvas,
    /// The rows that stay on screen while the rest scrolls under them (a sequence diagram's
    /// participants), if any.
    pub header: Option<std::ops::Range<usize>>,
    /// The full text of the labels cut to fit, in marker order: `…¹` is `notes[0]`.
    pub notes: Vec<Text>,
}

/// Draw `diagram` to fit `width` columns where it can. `None` when it would be too big.
pub fn draw(diagram: &Diagram, width: u16, glyphs: &Glyphs) -> Option<Drawn> {
    let lines = match (glyphs.table_border, glyphs.diagram_lines) {
        (TableBorder::Ascii, _) => Lines::Ascii,
        (_, DiagramLines::Weighted) => Lines::Weighted,
        (_, DiagramLines::Uniform) => Lines::Uniform,
    };
    let drawn = match diagram {
        Diagram::Sequence(s) => sequence::draw(s, usize::from(width), lines)?,
        Diagram::Graph(g) => graph::draw(g, usize::from(width), lines)?,
        Diagram::Gantt(g) => gantt::draw(g, usize::from(width), lines)?,
    };
    (!drawn.canvas.is_over()).then_some(drawn)
}

/// A diagram's statements with their 0-based line in the block: trimmed, blank lines,
/// `%%` comments and directives and a front matter block left out, a trailing `;` dropped.
fn statements(src: &str) -> impl Iterator<Item = (u32, &str)> {
    let mut front = false;
    src.lines()
        .enumerate()
        .map(|(i, l)| (i as u32, l.trim()))
        .filter(move |&(i, l)| {
            if l == "---" && (i == 0 || front) {
                front = !front;
                return false;
            }
            !front && !l.is_empty() && !l.starts_with("%%")
        })
        .map(|(i, l)| (i, l.strip_suffix(';').unwrap_or(l).trim_end()))
        // the header, the most statements, and one more to tell there are too many
        .take(MAX_STATEMENTS + 2)
}

/// Feed `f` the statements after the header. `None` when it fails on one, or when there are
/// more than [`MAX_STATEMENTS`].
fn each_statement<'a>(
    lines: impl Iterator<Item = (u32, &'a str)>,
    mut f: impl FnMut(&'a str) -> Option<()>,
) -> Option<()> {
    for (n, (_, line)) in lines.enumerate() {
        if n >= MAX_STATEMENTS {
            return None;
        }
        f(line)?;
    }
    Some(())
}

/// A statement's first word, which whitespace or a `:` ends, and the rest, trimmed.
fn first_word(line: &str) -> (&str, &str) {
    let word = line
        .split(|c: char| c.is_whitespace() || c == ':')
        .next()
        .unwrap_or("");
    (word, line[word.len()..].trim())
}

/// Whether a parser is inside a multi-line `accDescr { … }`, whose lines it skips.
#[derive(Default)]
struct Description(bool);

impl Description {
    /// Whether `line` is part of the description; its `}` ends it.
    fn skips(&mut self, line: &str) -> bool {
        let inside = self.0;
        if inside {
            self.0 = !line.contains('}');
        }
        inside
    }

    /// `accDescr` with `rest`: a `{` without its `}` opens a multi-line description.
    fn start(&mut self, rest: &str) {
        self.0 = rest.starts_with('{') && !rest.contains('}');
    }
}

/// A line of label text, and where it came from in the block's source when it is a slice of it,
/// so search can find it in the drawing. Equal by text alone.
#[derive(Clone, Debug, Default)]
pub struct Text {
    pub s: String,
    pub origin: Option<Origin>,
}

/// Where a [`Text`]'s first `len` bytes are in the block's source: from byte `at` on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Origin {
    pub at: u32,
    pub len: u32,
}

impl Text {
    /// Bytes `range` of it, keeping the part of its origin they cover.
    fn slice(&self, range: std::ops::Range<usize>) -> Text {
        let origin = self.origin.and_then(|o| {
            let len = (o.len as usize).checked_sub(range.start)?.min(range.len());
            (len > 0).then_some(Origin {
                at: o.at + range.start as u32,
                len: len as u32,
            })
        });
        Text {
            s: self.s[range].to_owned(),
            origin,
        }
    }

    /// `lines` on one line, a space between them; one line keeps its origin.
    pub fn join(lines: &[Text]) -> Text {
        match lines {
            [one] => one.clone(),
            lines => Text {
                s: lines.iter().map(|l| &*l.s).collect::<Vec<_>>().join(" "),
                origin: None,
            },
        }
    }
}

impl std::ops::Deref for Text {
    type Target = str;

    fn deref(&self) -> &str {
        &self.s
    }
}

impl std::fmt::Display for Text {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.s)
    }
}

impl PartialEq for Text {
    fn eq(&self, other: &Text) -> bool {
        self.s == other.s
    }
}

impl Eq for Text {}

impl PartialEq<&str> for Text {
    fn eq(&self, other: &&str) -> bool {
        self.s == *other
    }
}

impl From<&str> for Text {
    fn from(s: &str) -> Text {
        Text {
            s: s.to_owned(),
            origin: None,
        }
    }
}

/// A diagram's source, to tell where in it a label sliced from it starts.
#[derive(Clone, Copy, Debug, Default)]
pub struct Source {
    start: usize,
    len: usize,
}

impl Source {
    fn of(src: &str) -> Source {
        Source {
            start: src.as_ptr() as usize,
            len: src.len(),
        }
    }

    /// Where `s` starts in the source, when it is a slice of it.
    fn offset(self, s: &str) -> Option<u32> {
        let at = (s.as_ptr() as usize).checked_sub(self.start)?;
        (at + s.len() <= self.len).then(|| u32::try_from(at).ok())?
    }

    /// A label's lines: split at `<br>`, `<br/>` and `<br />`, any case, and at `\n` (a
    /// backslash and an `n`, as Mermaid breaks a plain label), with `#59;`-style entities
    /// decoded and control characters as spaces. A line left as it was in `text` keeps its
    /// origin.
    pub fn label(self, text: &str) -> Vec<Text> {
        self.lines(text, true)
    }

    /// [`Source::label`]'s lines, `\n` a break only when `escapes` is set.
    fn lines(self, text: &str, escapes: bool) -> Vec<Text> {
        if plain(text) {
            // no break, entity or control character: one line, as written
            return vec![self.one_line(text)];
        }
        let mut out = Vec::new();
        let mut line = String::new();
        // where the line being read starts in `text`, and whether it is still as written
        let (mut from, mut verbatim) = (0, true);
        let mut rest = text;
        loop {
            let at = text.len() - rest.len();
            let after = br(rest).or_else(|| rest.strip_prefix("\\n").filter(|_| escapes));
            if after.is_some() || rest.is_empty() {
                out.push(self.line(&line, &text[from..at], verbatim));
                let Some(after) = after else {
                    return out;
                };
                line.clear();
                rest = after;
                (from, verbatim) = (text.len() - rest.len(), true);
                continue;
            }
            let (c, after) = match entity(rest) {
                Some(e) => {
                    verbatim = false;
                    e
                }
                None => {
                    let mut chars = rest.chars();
                    (chars.next().unwrap_or(' '), chars.as_str())
                }
            };
            verbatim &= !c.is_control();
            push_char(&mut line, c);
            rest = after;
        }
    }

    /// One line of a label, trimmed; `raw` is what it was read from.
    fn line(self, line: &str, raw: &str, verbatim: bool) -> Text {
        let s = line.trim();
        let lead = line.len() - line.trim_start().len();
        let origin = if verbatim {
            self.offset(raw).map(|at| Origin {
                at: at + lead as u32,
                len: s.len() as u32,
            })
        } else {
            None
        };
        Text {
            s: s.to_owned(),
            origin,
        }
    }

    /// A label on one line, its breaks (`<br>` and `\n`) as spaces.
    pub fn one_line(self, text: &str) -> Text {
        self.joined(text, true)
    }

    /// A line of code, as a class member: `<br>` as a space, but `\n` kept as written, as a
    /// string literal's escape (Mermaid reads a member as markdown, which keeps it too).
    pub fn code_line(self, text: &str) -> Text {
        self.joined(text, false)
    }

    fn joined(self, text: &str, escapes: bool) -> Text {
        let s = text.trim();
        if plain(s) {
            // no break or entity: as written (a gantt chart has a name per task)
            return Text {
                s: s.to_owned(),
                origin: self.offset(s).map(|at| Origin {
                    at,
                    len: s.len() as u32,
                }),
            };
        }
        Text::join(&self.lines(s, escapes))
    }
}

/// Whether label text reads as written: no break or entity (`<`, `\`, `#`) and no control
/// character. One pass over the bytes for printable ASCII, as nearly every label is.
fn plain(text: &str) -> bool {
    if text
        .bytes()
        .all(|b| (b' '..=b'~').contains(&b) && !matches!(b, b'<' | b'\\' | b'#'))
    {
        return true;
    }
    !text.contains(['<', '\\', '#']) && !text.contains(char::is_control)
}

/// A label's lines, as [`Source::label`] reads them, with no origin.
pub fn label_lines(text: &str) -> Vec<Text> {
    Source::default().label(text)
}

fn push_char(line: &mut String, c: char) {
    line.push(if c.is_control() { ' ' } else { c });
}

/// What follows a `<br>` tag at the start of `s`.
fn br(s: &str) -> Option<&str> {
    let head = s.get(..3)?;
    if !head.eq_ignore_ascii_case("<br") {
        return None;
    }
    let rest = s[3..].trim_start_matches(' ');
    let rest = rest.strip_prefix('/').unwrap_or(rest);
    rest.strip_prefix('>')
}

/// A `#59;` entity at the start of `s`: the character and what follows.
fn entity(s: &str) -> Option<(char, &str)> {
    let body = s.strip_prefix('#')?;
    let end = body.find(';')?;
    let digits = &body[..end];
    if digits.is_empty() || digits.len() > 7 || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let c = char::from_u32(digits.parse().ok()?)?;
    Some((c, &body[end + 1..]))
}

/// Columns `s` takes, as the canvas counts them.
pub fn width(s: &str) -> usize {
    // printable ASCII, as most diagram text is: a byte a column
    if s.bytes().all(|b| (b' '..=b'~').contains(&b)) {
        return s.len();
    }
    s.chars().map(|c| c.width().unwrap_or(0)).sum()
}

/// Wrap `text` into lines of at most `max` columns, at spaces where it can.
fn wrap(text: &Text, max: usize) -> Vec<Text> {
    let mut out = Vec::new();
    wrap_each(text, max, &mut |at, line, _| {
        out.push(text.slice(at..at + line.len()));
    });
    out
}

/// The rows `text` wraps to at `max` columns, and the widest of them, for the layout's search,
/// which measures every label several times.
fn wrap_size(text: &str, max: usize) -> (usize, usize) {
    let (mut rows, mut widest) = (0, 0);
    wrap_each(text, max, &mut |_, _, w| {
        rows += 1;
        widest = widest.max(w);
    });
    (rows, widest)
}

/// [`wrap`], a line at a time: where it starts in `text`, the slice, and its width. Lines break
/// at spaces, which go, and after `(`, `{`, `[`, `/`, `-` and `,`, which stay; a piece longer
/// than a line breaks where it must.
fn wrap_each<'a>(text: &'a str, max: usize, emit: &mut impl FnMut(usize, &'a str, usize)) {
    let max = max.max(1);
    // the line being filled: where it starts, ends and how wide it is
    let (mut start, mut end, mut used) = (None, 0, 0);
    let mut emitted = false;
    for (at, piece) in pieces(text) {
        // measured once: a word longer than a line loses each line's width as it's broken, where
        // measuring what's left after each line was quadratic (a 280 KB word took 1.6 s, F-012)
        let (mut at, mut piece, mut w) = (at, piece, width(piece));
        loop {
            let gap = start.map_or(0, |_| at - end);
            if used + gap + w <= max {
                start = start.or(Some(at));
                (end, used) = (at + piece.len(), used + gap + w);
                break;
            }
            if let Some(s) = start.take() {
                emit(s, &text[s..end], used);
                (emitted, used) = (true, 0);
                continue;
            }
            let head = break_word(piece, max);
            let head_w = width(head);
            emit(at, head, head_w);
            emitted = true;
            (at, piece, w) = (at + head.len(), &piece[head.len()..], w - head_w);
            if piece.is_empty() {
                break;
            }
        }
    }
    match start {
        Some(s) => emit(s, &text[s..end], used),
        None if !emitted => emit(0, "", 0),
        None => {}
    }
}

/// The fewest characters of a word that go to the next line when it breaks after a bracket or
/// separator: `getFoo()` stays whole rather than leaving its `)` alone on a line.
const MIN_TAIL: usize = 3;

/// The unbreakable pieces of `text`, with their byte offsets: runs between spaces, split
/// again after the characters a line may break after, where [`MIN_TAIL`] characters or more of
/// the run follow.
fn pieces(text: &str) -> impl Iterator<Item = (usize, &str)> {
    let mut pos = 0;
    std::iter::from_fn(move || {
        let rest = &text[pos..];
        let start = pos + (rest.len() - rest.trim_start_matches(' ').len());
        let body = text.get(start..).filter(|b| !b.is_empty())?;
        let run = body.find(' ').unwrap_or(body.len());
        let long_tail = |at: usize| body[at..run].chars().nth(MIN_TAIL - 1).is_some();
        let len = body[..run]
            .char_indices()
            .find_map(|(i, c)| match c {
                // an opening bracket after a space stays with what it opens
                '(' | '{' | '[' if i == 0 => None,
                '(' | '{' | '[' | '/' | '-' | ',' => {
                    Some(i + c.len_utf8()).filter(|&at| long_tail(at))
                }
                _ => None,
            })
            .unwrap_or(run);
        pos = start + len;
        Some((start, &body[..len]))
    })
}

/// The first line's worth of a piece too long for a line: at least one character, and short
/// enough that [`MIN_TAIL`] characters go to the next line, where the line keeps one.
fn break_word(word: &str, max: usize) -> &str {
    let head = cut(word, max);
    if head.is_empty() {
        return word.chars().next().map_or(word, |c| &word[..c.len_utf8()]);
    }
    let short = MIN_TAIL - word[head.len()..].chars().take(MIN_TAIL).count();
    if short == 0 {
        return head;
    }
    // the head gives up the characters the tail lacks, keeping its first
    let keep = head.chars().count().saturating_sub(short).max(1);
    head.char_indices()
        .nth(keep)
        .map_or(head, |(i, _)| &head[..i])
}

/// A cut label's marker: `…` and [`note_mark`].
fn marker(n: usize) -> String {
    format!("…{}", note_mark(n))
}

/// The number of the note that lists a cut label, in superscript digits.
pub fn note_mark(n: usize) -> String {
    const SUP: [char; 10] = ['⁰', '¹', '²', '³', '⁴', '⁵', '⁶', '⁷', '⁸', '⁹'];
    n.to_string()
        .bytes()
        .map(|b| SUP[usize::from(b - b'0')])
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn labels_break_at_br_tags_and_decode_entities() {
        assert_eq!(label_lines("a<br/>b<BR>c<br />d"), ["a", "b", "c", "d"]);
        assert_eq!(label_lines("x #59; y"), ["x ; y"]);
        assert_eq!(label_lines("List<WrappingKey>"), ["List<WrappingKey>"]);
        assert_eq!(label_lines("#notanentity;"), ["#notanentity;"]);
        assert_eq!(label_lines(""), [""]);
    }

    #[test]
    fn labels_break_at_backslash_n() {
        assert_eq!(label_lines("a\\nb\\n c"), ["a", "b", "c"]);
        assert_eq!(label_lines("a\\nb<br>c"), ["a", "b", "c"]);
        assert_eq!(label_lines("C:\\path"), ["C:\\path"]);
        assert_eq!(label_lines("ends\\"), ["ends\\"]);
        let src = "x\\ny";
        let s = Source::of(src);
        assert_eq!(s.one_line(src).s, "x y");
        assert_eq!(s.code_line("f(sep = \"\\n\")").s, "f(sep = \"\\n\")");
        // a line as written keeps its origin across the break
        let lines = s.label(src);
        assert_eq!(lines[1].origin.map(|o| (o.at, o.len)), Some((3, 1)));
    }

    #[test]
    fn diagrams_told_by_their_header() {
        for src in [
            "flowchart LR\n  A --> B\n",
            "graph TD;\nA-->B;\n",
            "graph TD; A-->B\n",
            "---\ntitle: Flow\n---\n%%{init: {}}%%\nflowchart\n  A --> B\n",
            "sequenceDiagram\n  A->>B: hi\n",
            "stateDiagram-v2\n  [*] --> Idle\n",
            "gantt\n  dateFormat YYYY-MM-DD\n",
            "classDiagram\n  A <|-- B\n",
            "classDiagram-v2\n  class A\n",
            // kinds shown as code
            "erDiagram\n  A ||--o{ B : has\n",
            "pie title Pets adopted\n  \"Dogs\" : 386\n",
            "gitGraph LR:\n  commit\n",
            "mindmap\n  root((ada))\n",
        ] {
            assert!(is_diagram(src), "{src:?}");
        }
        for src in [
            "",
            "flowchart LR\n",
            "graph\nof the week\n",
            "graph theory is fun\nreally\n",
            "gantt charts, a primer\nchapter one\n",
            "classDiagram LR\n  A <|-- B\n",
            "# flowchart LR\nA --> B\n",
        ] {
            assert!(!is_diagram(src), "{src:?}");
        }
    }

    #[test]
    fn statements_skip_comments_and_front_matter() {
        let src = "---\ntitle: x\n---\nsequenceDiagram\n  %% note\n\n  A->>B: hi;\n";
        let got: Vec<_> = statements(src).collect();
        assert_eq!(got, [(3, "sequenceDiagram"), (6, "A->>B: hi")]);
    }

    #[test]
    fn wrapping_at_spaces_then_inside_words() {
        assert_eq!(wrap(&"one two three".into(), 7), ["one two", "three"]);
        assert_eq!(wrap(&"abcdefghij".into(), 4), ["abcd", "efg", "hij"]);
        assert_eq!(wrap(&"ab".into(), 1), ["a", "b"]);
        assert_eq!(wrap(&"".into(), 4), [""]);
        assert_eq!(wrap(&"日本語".into(), 1), ["日", "本", "語"]);
    }

    #[test]
    fn wrapping_after_brackets_and_separators() {
        assert_eq!(
            wrap(&"PayloadRequest(public key)".into(), 16),
            ["PayloadRequest(", "public key)"]
        );
        assert_eq!(wrap(&"a/b/c-d".into(), 4), ["a/b/", "c-d"]);
        assert_eq!(wrap(&"x,  y".into(), 3), ["x,", "y"]);
        assert_eq!(wrap(&"payload (mTLS)".into(), 10), ["payload", "(mTLS)"]);
        assert_eq!(wrap_size("PayloadRequest(public key)", 16), (2, 15));
    }

    #[test]
    fn wrapping_leaves_no_short_tail_behind_a_bracket() {
        // breaking after `(` would leave `)` alone on the next line
        assert_eq!(
            wrap(&"call getFoo() now".into(), 12),
            ["call", "getFoo() now"]
        );
        // a word wider than the line cuts where three characters go on
        assert_eq!(wrap(&"getFoo()".into(), 7), ["getFo", "o()"]);
        assert_eq!(wrap(&"a/b/cd".into(), 4), ["a/", "b/cd"]);
        assert_eq!(wrap(&"x-y-zzz".into(), 5), ["x-y-", "zzz"]);
        assert_eq!(wrap(&"put(日本)".into(), 6), ["put(", "日本)"]);
        assert_eq!(wrap(&"put(日)".into(), 6), ["put", "(日)"]);
    }

    #[test]
    fn markers_count_in_superscript() {
        assert_eq!(marker(1), "…¹");
        assert_eq!(marker(12), "…¹²");
    }

    #[test]
    fn diagrams_over_the_statement_limit_are_left_as_source() {
        // one statement that draws, then ones that don't, clear of the graphs' edge limit
        for (header, first, filler) in [
            ("sequenceDiagram", "A->>B: hi", "A->>B: hi"),
            ("flowchart LR", "A --> B", "style A fill:#f00"),
            ("stateDiagram-v2", "a --> b", "classDef x fill:#f00"),
            ("gantt", "task : 2026-01-01, 1d", "task : 2026-01-01, 1d"),
            ("classDiagram", "A <|-- B", "style A fill:#f00"),
        ] {
            let src =
                |n: usize| format!("{header}\n{first}\n{}", format!("{filler}\n").repeat(n - 1));
            assert!(parse(&src(MAX_STATEMENTS)).is_some(), "{header}");
            assert!(parse(&src(MAX_STATEMENTS + 1)).is_none(), "{header}");
        }
    }

    #[test]
    fn unknown_kinds_are_left_as_source() {
        assert!(parse("pie\n \"a\": 1").is_none());
        assert!(parse("erDiagram\n A ||--o{ B : has").is_none());
        assert!(parse("").is_none());
        assert!(parse("%% only a comment").is_none());
    }
}
