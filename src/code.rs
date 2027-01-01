//! JavaScript and CSS written on a line or a few, as minifiers leave them, told ([`is_dense`]) and broken into
//! lines ([`pretty`], ACT-038).
//!
//! No text proves that it is code in a language, so this is asked only where the language is known: a file's or a
//! fence's. ada-parse's lexer says what is a string, a comment, a regex or a template, and what is left has
//! brackets, commas and semicolons to break lines at. That is readable, no formatter's style: only blanks change,
//! and every other character stays where it was in the order of them.
//!
//! The text is lexed on the run API with rules of its own, as `app::symbols` lexes a file for its definitions, which
//! links no other copy of the lexers.

use ada_parse::{Lang, Rule, Rules, Run, State};

use crate::json::{Error, MAX_PRETTY};

/// A line this long, in bytes, is one that a program wrote, or someone who likes them dense.
const LONG: usize = 200;

/// The fewest braces and semicolons in what is worth breaking.
const MIN_BREAKS: usize = 4;

/// The fewest a KB: less is data, a string or a list of them.
const BREAKS_PER_KB: usize = 8;

/// How much of a text its braces and semicolons are counted in: a key press waits for it.
const COUNTED: usize = 256 << 10;

/// The longest group that stays on its line, in bytes that aren't blanks: braces around no statement, or brackets
/// with commas in them.
const MAX_LINE: usize = 80;

const BLANKS: [char; 4] = [' ', '\t', '\n', '\r'];

/// The words that go on after a `}`, on its line.
const GO_ON: [&str; 9] = [
    "else",
    "catch",
    "finally",
    "while",
    "from",
    "of",
    "in",
    "instanceof",
    "as",
];

/// Whether `lang` is one that is broken into lines.
pub fn is_broken(lang: Lang) -> bool {
    matches!(lang, Lang::JavaScript | Lang::Css)
}

/// What a lexeme is, as the rule its kind is given: a string's, a comment's or a regex's.
const TEXT: u16 = 0;
/// The backtick that opens a template, and the one that ends it: all between them is as it is, code too.
const OPENS: u16 = 1;
const ENDS: u16 = 2;
/// What opens a tag of JSX, `<` or `</`, and what ends one, `>` or `/>`.
const TAG_OPENS: u16 = 3;
const TAG_ENDS: u16 = 4;
/// The braces around code among an element's text, or as an attribute's value.
const CODE_OPENS: u16 = 5;
const CODE_ENDS: u16 = 6;

struct Texts {
    lang: Lang,
    table: Vec<Rule>,
}

impl Rules for Texts {
    fn table(&self) -> &[Rule] {
        &self.table
    }

    fn resolve(&mut self, kind: u16) -> Rule {
        let scopes = self.lang.scopes(kind);
        let any = |family: &str| scopes.iter().any(|s| s.starts_with(family));
        // Babel has an object's key without quotes as an unquoted string, CSS what is in `url(…)`
        let is_key = self.lang == Lang::JavaScript && any("string.unquoted");
        // the second is of one that has CSS or GraphQL in it, on that language's scanner
        let is_backtick = |end: &str| {
            let families = ["keyword.other", "punctuation.definition.string"];
            families
                .iter()
                .any(|family| any(&format!("{family}.template.{end}")))
        };
        let rule = Rule(if is_backtick("begin") {
            OPENS
        } else if is_backtick("end") {
            ENDS
        } else if any("punctuation.definition.tag.begin.jsx") {
            TAG_OPENS
        } else if any("punctuation.definition.tag.end.jsx") {
            TAG_ENDS
        } else if any("punctuation.section.embedded.begin.jsx") {
            CODE_OPENS
        } else if any("punctuation.section.embedded.end.jsx") {
            CODE_ENDS
        } else if !is_key && (any("string") || any("comment") || any("constant.character.escape")) {
            TEXT
        } else {
            Rule::NONE
        });
        let k = usize::from(kind);
        if k >= self.table.len() {
            self.table.resize(k + 1, Rule(Rule::UNSET));
        }
        self.table[k] = rule;
        rule
    }
}

/// Where a line may be broken.
#[derive(Clone, Copy, Debug)]
enum Mark {
    /// A bracket that opens the group of this index.
    Open(usize),
    /// The one that closes it.
    Close(usize),
    Comma,
    Semicolon,
    /// The end of a line, and the blanks that the next starts with: as many bytes.
    Line(usize),
}

/// What a pair of brackets holds; those of a text cut in it, all to its end.
#[derive(Clone, Copy, Debug)]
struct Group {
    open: u8,
    /// How many bytes that aren't blanks.
    len: usize,
    commas: bool,
    semicolons: bool,
    /// Whether it has braces right in it.
    braces: bool,
    /// Whether a line ends right in it.
    lines: bool,
    /// Whether it is code among the text of JSX, which has no blank to spare after it.
    in_text: bool,
}

impl Group {
    /// Whether what it holds is on lines of its own.
    fn is_on_lines(&self, lang: Lang) -> bool {
        let long = self.len > MAX_LINE;
        self.len > 0
            && match self.open {
                b'{' => lang == Lang::Css || self.semicolons || self.braces || self.lines || long,
                // but for a `for`'s
                _ => lang != Lang::Css && !self.semicolons && (self.lines || self.commas && long),
            }
    }
}

/// A text read: its marks in order, and its groups in the order they open.
#[derive(Default)]
struct Tree {
    marks: Vec<(usize, Mark)>,
    groups: Vec<Group>,
}

#[derive(Default)]
struct Reader {
    tree: Tree,
    /// The groups that are open, each with the bytes before it that aren't blanks.
    open: Vec<(usize, usize)>,
    /// How many of those a `{`, a `(` and a `[` opened: a bracket that closes none is looked for in vain once.
    kinds: [usize; 3],
    /// The bytes so far that aren't blanks.
    letters: usize,
    /// The templates around, one in another's `${…}`.
    templates: usize,
    /// Whether the last line that isn't blank ends in a text, which may go on.
    in_text: bool,
    /// The elements of JSX around, in the code of each `{…}` around in their text and outside of it all.
    elements: Vec<usize>,
    outer: usize,
    /// Whether the last tag that opened is one that closes its element.
    closes: bool,
    /// Whether the text is CSS, where a `\` has the character after it in a name.
    is_css: bool,
}

/// Which of [`Reader::kinds`] a bracket is.
fn kind(bracket: u8) -> usize {
    match bracket {
        b'{' | b'}' => 0,
        b'(' | b')' => 1,
        _ => 2,
    }
}

/// Whether `run` is a text's or a template's.
fn is_text(run: Run) -> bool {
    matches!(run.rule.0, TEXT | OPENS | ENDS)
}

impl Reader {
    fn top(&mut self) -> Option<&mut Group> {
        let (group, _) = *self.open.last()?;
        self.tree.groups.get_mut(group)
    }

    /// The end of the line before `line`, whose first byte is byte `start` of the text.
    fn line_end(&mut self, start: usize, line: &str, runs: &[Run]) {
        let blanks = line.len() - line.trim_start_matches(BLANKS).len();
        // a text that goes on has the line from its first byte on
        let is_text = self.in_text && blanks < line.len() && {
            let first = runs.first().copied();
            first.is_some_and(is_text)
        };
        if self.templates > 0 || is_text || blanks == line.len() {
            return;
        }
        if let Some(group) = self.top() {
            group.lines = true;
        }
        self.tree.marks.push((start - 1, Mark::Line(1 + blanks)));
    }

    /// Bytes `code` of the text, from byte `start` on, which are no text's.
    fn code(&mut self, start: usize, code: &[u8]) {
        let mut is_escaped = false;
        for (i, &c) in code.iter().enumerate() {
            let is_name = std::mem::take(&mut is_escaped);
            let mark = match c {
                b' ' | b'\t' | b'\r' => continue,
                // `.p-1\,5`
                _ if is_name => None,
                b'\\' if self.is_css => {
                    is_escaped = true;
                    None
                }
                b'{' | b'(' | b'[' => {
                    if c == b'{'
                        && let Some(group) = self.top()
                    {
                        group.braces = true;
                    }
                    let group = self.tree.groups.len();
                    self.tree.groups.push(Group {
                        open: c,
                        len: 0,
                        commas: false,
                        semicolons: false,
                        braces: false,
                        lines: false,
                        in_text: false,
                    });
                    self.open.push((group, self.letters + 1));
                    self.kinds[kind(c)] += 1;
                    Some(Mark::Open(group))
                }
                b'}' | b')' | b']' => self.close(c).map(Mark::Close),
                b',' | b';' => {
                    if let Some(group) = self.top() {
                        group.commas |= c == b',';
                        group.semicolons |= c == b';';
                    }
                    Some(match c {
                        b',' => Mark::Comma,
                        _ => Mark::Semicolon,
                    })
                }
                _ => None,
            };
            self.letters += 1;
            if let Some(mark) = mark {
                self.tree.marks.push((start + i, mark));
            }
        }
    }

    /// The group that `bracket` closes, and those left open in it with it.
    fn close(&mut self, bracket: u8) -> Option<usize> {
        if self.kinds[kind(bracket)] == 0 {
            return None;
        }
        loop {
            let group = self.end_group()?;
            let at = &mut self.tree.groups[group];
            if kind(at.open) == kind(bracket) {
                return Some(group);
            }
            // the last of them may be the end before `bracket`, which is that one's
            at.lines = false;
        }
    }

    fn end_group(&mut self) -> Option<usize> {
        let (group, before) = self.open.pop()?;
        let at = &mut self.tree.groups[group];
        at.len = self.letters - before;
        self.kinds[kind(at.open)] -= 1;
        Some(group)
    }

    /// The ends of tags `ends`, `>` or `/>` each, one right after another where an element is another's attribute.
    fn tag_ends(&mut self, ends: &[u8]) {
        let mut before = 0;
        for &c in ends {
            if c == b'>' && before != b'/' {
                self.outer = match self.closes {
                    true => self.outer.saturating_sub(1),
                    false => self.outer + 1,
                };
            }
            before = c;
        }
    }

    /// The braces `part`, from byte `start` on, that open or close code in JSX.
    fn jsx_braces(&mut self, start: usize, part: &[u8]) {
        for (i, c) in part.iter().enumerate() {
            match c {
                b'{' => {
                    self.code(start + i, b"{");
                    self.elements.push(std::mem::take(&mut self.outer));
                }
                b'}' => {
                    self.outer = self.elements.pop().unwrap_or(0);
                    self.code(start + i, b"}");
                    if let Some(&(_, Mark::Close(group))) = self.tree.marks.last() {
                        self.tree.groups[group].in_text = self.outer > 0;
                    }
                }
                _ => {}
            }
        }
    }

    /// A line whose first byte is byte `start` of the text, with its runs.
    fn line(&mut self, start: usize, line: &str, runs: &[Run]) {
        if start > 0 {
            self.line_end(start, line, runs);
        }
        let b = line.as_bytes();
        let mut from = 0;
        for run in runs {
            let to = (run.end as usize).min(b.len());
            let part = &b[from.min(to)..to];
            match run.rule.0 {
                OPENS => self.templates += 1,
                ENDS => self.templates = self.templates.saturating_sub(1),
                // what is in an element is its text, but for the code in braces
                Rule::NONE if self.templates == 0 && self.outer == 0 => {
                    self.code(start + from, part);
                    from = to;
                    continue;
                }
                CODE_OPENS | CODE_ENDS if self.templates == 0 => {
                    self.jsx_braces(start + from, part);
                    from = to;
                    continue;
                }
                TAG_OPENS => self.closes = part.ends_with(b"/"),
                TAG_ENDS => self.tag_ends(part),
                _ => {}
            }
            self.letters += part.iter().filter(|c| !c.is_ascii_whitespace()).count();
            from = to;
        }
        if runs.is_empty() && self.templates == 0 && self.outer == 0 {
            self.code(start, b);
        }
        if !line.trim_matches(BLANKS).is_empty() {
            self.in_text = runs.last().copied().is_some_and(is_text);
        }
    }
}

/// Lines lexed a call, so that the runs held at once stay bounded.
const CHUNK: usize = 4096;

fn read(lang: Lang, text: &str) -> Tree {
    let mut rules = Texts {
        lang,
        table: Vec::new(),
    };
    let (mut spans, mut buf) = (Vec::new(), String::new());
    let (mut runs, mut ends) = (Vec::new(), Vec::new());
    let mut state = State::default();
    let mut reader = Reader {
        is_css: lang == Lang::Css,
        ..Reader::default()
    };
    let mut from = 0;
    loop {
        runs.clear();
        ends.clear();
        let rest = &text[from..];
        let next = ada_parse::lex_lines_runs(
            lang,
            rest,
            CHUNK,
            &mut state,
            (&mut spans, &mut buf),
            None,
            &mut rules,
            &mut runs,
            &mut ends,
        );
        let (mut start, mut run) = (from, 0);
        for (line, &end) in rest.split('\n').zip(&ends) {
            let end = end as usize;
            reader.line(start, line, &runs[run..end]);
            start += line.len() + 1;
            run = end;
        }
        match next {
            Some(at) if at > 0 && at <= rest.len() => from += at,
            _ => break,
        }
    }
    while reader.end_group().is_some() {}
    reader.tree
}

/// Whether long lines hold half of `text` or more.
pub(crate) fn has_long_lines(text: &str) -> bool {
    if text.len() < LONG {
        return false;
    }
    let mut long = 0;
    let mut from = 0;
    for end in memchr::memchr_iter(b'\n', text.as_bytes()).chain([text.len()]) {
        if end - from >= LONG {
            long += end - from;
        }
        from = end + 1;
    }
    long * 2 >= text.len()
}

/// Whether `text`, code in `lang`, is mostly long lines that would be broken: minified, or a line of it alone.
pub fn is_dense(lang: Lang, text: &str) -> bool {
    if !is_broken(lang) || !has_long_lines(text) {
        return false;
    }
    let part = &text[..text.floor_char_boundary(COUNTED)];
    let marks = read(lang, part).marks.into_iter();
    let breaks = marks.filter(|&(at, _)| matches!(part.as_bytes()[at], b'{' | b'}' | b';'));
    let breaks = breaks.count();
    breaks >= MIN_BREAKS && breaks * 1024 >= BREAKS_PER_KB * part.len()
}

/// `text`, code in `lang`, with lines broken after braces, semicolons and commas and indented by them, two columns a
/// level, and a newline at its end. Lines that end already still do, but for blank ones.
pub fn pretty(lang: Lang, text: &str) -> Result<String, Error> {
    pretty_to(lang, text, MAX_PRETTY)
}

/// A line's end to come.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Break {
    /// After a bracket, a comma or a semicolon.
    Mark,
    /// Where there was one.
    Line,
}

struct Writer<'a> {
    lang: Lang,
    tree: &'a Tree,
    out: String,
    /// The groups that are open, and whether each is on lines of its own.
    open: Vec<(usize, bool)>,
    depth: usize,
    wait: Option<Break>,
}

impl Writer<'_> {
    fn end_line(&mut self) {
        let kept = self.out.trim_end_matches([' ', '\t']).len();
        self.out.truncate(kept);
        if !self.out.is_empty() && !self.out.ends_with('\n') {
            self.out.push('\n');
        }
        self.out.extend(std::iter::repeat_n("  ", self.depth));
    }

    /// `part`, what is between two marks, after the line's end that waits, if one does.
    fn part(&mut self, part: &str) {
        let Some(wait) = self.wait.take() else {
            self.out.push_str(part);
            return;
        };
        let rest = part.trim_start_matches(BLANKS);
        // a comment on what is before it
        let beside = wait == Break::Mark
            && self.lang == Lang::JavaScript
            && rest.starts_with("//")
            && !part[..part.len() - rest.len()].contains('\n');
        match beside {
            true => self.out.push(' '),
            false => {
                self.end_line();
                // what goes on in brackets that take no lines
                if self.open.last().is_some_and(|&(_, on_lines)| !on_lines) {
                    self.out.push_str("  ");
                }
            }
        }
        self.out.push_str(rest);
    }

    fn is_in(&self, brackets: &[u8]) -> bool {
        let top = self.open.last();
        top.is_none_or(|&(group, on)| on && brackets.contains(&self.tree.groups[group].open))
    }

    /// Close `group`, and those left open in it, before its bracket is written.
    fn close(&mut self, group: usize) {
        while let Some((top, on_lines)) = self.open.pop() {
            self.depth -= usize::from(on_lines);
            if top == group {
                if on_lines {
                    self.wait = None;
                    self.end_line();
                }
                return;
            }
        }
    }

    /// Whether what is after a `}`, `rest`, starts a line; `on_lines` says whether what is before it has.
    fn is_after_brace(&self, on_lines: bool, rest: &str) -> bool {
        if self.lang == Lang::Css {
            return true;
        }
        // `for(const{a}of b)`
        if self.open.last().is_some_and(|&(_, on_lines)| !on_lines) {
            return false;
        }
        let rest = rest.trim_start_matches(BLANKS);
        let is_name = |c: char| c.is_alphanumeric() || matches!(c, '_' | '$');
        let word = &rest[..rest.find(|c| !is_name(c)).unwrap_or(rest.len())];
        if !word.is_empty() || rest.starts_with('#') {
            return !GO_ON.contains(&word);
        }
        on_lines
            && !rest.starts_with([
                ')', ']', ',', ';', '.', '(', '[', '?', ':', '=', '&', '|', '`',
            ])
    }
}

fn pretty_to(lang: Lang, text: &str, max: usize) -> Result<String, Error> {
    let tree = read(lang, text);
    let mut to = Writer {
        lang,
        tree: &tree,
        out: String::with_capacity((text.len() + text.len() / 2).min(max)),
        open: Vec::new(),
        depth: 0,
        wait: None,
    };
    let b = text.as_bytes();
    let mut from = 0;
    for &(at, mark) in &tree.marks {
        let mut part = &text[from..at];
        let closes_lines = match mark {
            Mark::Close(group) => tree.groups[group].is_on_lines(lang),
            _ => false,
        };
        if closes_lines || matches!(mark, Mark::Line(_)) {
            part = part.trim_end_matches(BLANKS);
        }
        // a line that ends in no code ends where the one before it does
        let is_none = part.trim_start_matches(BLANKS).is_empty();
        if !(is_none && (closes_lines || matches!(mark, Mark::Line(_)))) {
            to.part(part);
        }
        from = at + 1;
        match mark {
            Mark::Line(len) => {
                from = at + len;
                let top = to.open.last();
                let is_empty = top.is_some_and(|&(group, _)| tree.groups[group].len == 0);
                to.wait = (!is_empty).then_some(Break::Line);
                continue;
            }
            Mark::Open(group) => {
                let on_lines = tree.groups[group].is_on_lines(lang);
                to.open.push((group, on_lines));
                to.depth += usize::from(on_lines);
                to.wait = on_lines.then_some(Break::Mark);
            }
            Mark::Close(group) => {
                to.close(group);
                let after = b[at] == b'}'
                    && !tree.groups[group].in_text
                    && to.is_after_brace(closes_lines, &text[from..]);
                to.wait = after.then_some(Break::Mark);
            }
            Mark::Semicolon => to.wait = to.is_in(b"{").then_some(Break::Mark),
            Mark::Comma => {
                // between values in a rule of CSS's, and at the top between selectors
                let breaks = match lang {
                    Lang::Css => to.open.is_empty(),
                    _ => to.is_in(b"{(["),
                };
                to.wait = breaks.then_some(Break::Mark);
            }
        }
        to.out.push(char::from(b[at]));
        if to.out.len() > max {
            return Err(Error::TooLong);
        }
    }
    let rest = text[from..].trim_end_matches(BLANKS);
    if !rest.trim_start_matches(BLANKS).is_empty() {
        to.part(rest);
    }
    let mut out = to.out;
    out.truncate(out.trim_end_matches(BLANKS).len());
    out.push('\n');
    match out.len() > max {
        true => Err(Error::TooLong),
        false => Ok(out),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn js(text: &str) -> String {
        shown(Lang::JavaScript, text)
    }

    fn css(text: &str) -> String {
        shown(Lang::Css, text)
    }

    /// `text` written out: with every letter it has, and the same written again.
    fn shown(lang: Lang, text: &str) -> String {
        let out = pretty(lang, text).unwrap();
        let letters = |text: &str| text.split_ascii_whitespace().collect::<String>();
        assert_eq!(letters(&out), letters(text), "{out}");
        assert_eq!(pretty(lang, &out).as_ref(), Ok(&out), "again");
        out
    }

    #[test]
    fn statements_and_blocks() {
        assert_eq!(
            js(
                "function feed(e,t){for(var r=0;r<t;r++)if(e[r]){e[r]=1}else{stop();return}try{go()}catch(n){log(n)}}var a=1,b=2;"
            ),
            "function feed(e,t){\n  for(var r=0;r<t;r++)if(e[r]){e[r]=1}else{\n    stop();\n    return\n  }\n  \
             try{go()}catch(n){log(n)}\n}\nvar a=1,\nb=2;\n"
        );
        // a name after a short block starts a line, but not in brackets
        assert_eq!(
            js("class A{a(){return 1}b(){return 2}#c(){}}for(const{a}of b)c(a)"),
            "class A{\n  a(){return 1}\n  b(){return 2}\n  #c(){}\n}\nfor(const{a}of b)c(a)\n"
        );
        assert_eq!(
            js("do{a();b()}while(c);d={e(){f;g}}"),
            "do{\n  a();\n  b()\n}while(c);\nd={\n  e(){\n    f;\n    g\n  }\n}\n"
        );
        assert_eq!(js("a({});b=()=>{}"), "a({});\nb=()=>{}\n");
        assert_eq!(js(""), "\n");
    }

    #[test]
    fn values_and_calls() {
        assert_eq!(js("x={a:1,b:[2,3]};"), "x={a:1,b:[2,3]};\n");
        let long = format!("\"{}\"", "treat".repeat(9));
        assert_eq!(
            js(&format!("x={{a:{long},b:{long}}};f({long},{long},3)")),
            format!("x={{\n  a:{long},\n  b:{long}\n}};\nf(\n  {long},\n  {long},\n  3\n)\n")
        );
        // one argument takes no line of its own
        assert_eq!(
            js("f(function(){a();b()}).g(1)"),
            "f(function(){\n  a();\n  b()\n}).g(1)\n"
        );
    }

    /// What is in a string, a regex, a comment or a template is nobody's bracket.
    #[test]
    fn texts_stay_as_they_are() {
        for text in [
            "a=\"{;}\"",
            "a='{,;'",
            "a=/[{;]\\/}/g",
            "a=`{;${b({c:1,d:2})};}`",
            "a=`{${`;${b}{`};`+c",
            "a=gql`query{b(c:1){d;e}}`",
            "a=styled.div`color:red;&:hover{top:${b};}`",
            "/*{;}*/",
        ] {
            assert_eq!(js(&format!("{text};b")), format!("{text};\nb\n"));
        }
        assert_eq!(js("a;// {;}\nb;/*;*/c"), "a; // {;}\nb;\n/*;*/c\n");
    }

    /// The blanks of a text over several lines are its own, and code's are not.
    #[test]
    fn lines_that_are_there() {
        let template = "`one\n\n   two;{\n${b}\n  ${c}\n }`";
        assert_eq!(
            js(&format!("{{a={template};\n\n\n      b}}")),
            format!("{{\n  a={template};\n  b\n}}\n")
        );
        assert_eq!(
            js("/*! a\n    b */\n\n\"use strict\";{a;b}"),
            "/*! a\n    b */\n\n\"use strict\";\n{\n  a;\n  b\n}\n"
        );
        assert_eq!(
            js("a={\r\n\tb:1,\r\n\tc:2\r\n}\r\n"),
            "a={\n  b:1,\n  c:2\n}\n"
        );
        assert_eq!(js("f(\n)\nif(a\n&&b)c"), "f()\nif(\n  a\n  &&b\n)c\n");
        assert_eq!(
            js("(\n function(a, b) {\n c()\n }(d, e)\n)"),
            "(\n  function(a, b) {\n    c()\n  }(d, e)\n)\n"
        );
        assert_eq!(js("for(a;\nb;c)d"), "for(a;\n  b;c)d\n");
        assert_eq!(js("(function(){a;b}!c)"), "(function(){\n  a;\n  b\n}!c)\n");
        assert_eq!(js("a='b\\\n  {c';d"), "a='b\\\n  {c';\nd\n");
    }

    #[test]
    fn rules_of_css() {
        assert_eq!(
            css(
                "@charset \"a;b\";a,b>c{color:red;font:1px a,b}@media (min-width:1px){.d{top:0}}.e{}.f{background:url(data:a;b,{)}/*{*/"
            ),
            "@charset \"a;b\";\na,\nb>c{\n  color:red;\n  font:1px a,b\n}\n@media (min-width:1px){\n  .d{\n    top:0\n  \
             }\n}\n.e{}\n.f{\n  background:url(data:a;b,{)\n}\n/*{*/\n"
        );
    }

    /// A bracket, a comma or a semicolon after a `\` is a letter of a name's.
    #[test]
    fn escapes_in_css() {
        for rule in [
            r".\!p-1\,5",
            r".sm\:p-1\;2",
            r".x\{y",
            r".w-\(a\)\}",
            r".a\\",
        ] {
            assert_eq!(
                css(&format!("{rule}{{top:0;left:0}}b,c{{d:e}}")),
                format!("{rule}{{\n  top:0;\n  left:0\n}}\nb,\nc{{\n  d:e\n}}\n")
            );
        }
    }

    /// The text of an element is as it is: a line's end in it is no blank.
    #[test]
    fn text_in_jsx() {
        for text in [
            "a=<p>Hi {name} and {other} are; here {x}</p>",
            "a=<p>Hi, {name} <b c=\"d\">{e}</b> f; {g} (h</p>",
            "a=<p><br/>{b}, c<i/>, d</p>",
            "a=<a b={<c/>}>d; {e} f</a>",
            "a=<>{b} c; d</>",
        ] {
            assert_eq!(js(&format!("{text};b")), format!("{text};\nb\n"));
        }
        // the code in it is code
        assert_eq!(
            js("a=<p>b; {c(()=>{d;e})} f</p>;g"),
            "a=<p>b; {c(()=>{\n  d;\n  e\n})} f</p>;\ng\n"
        );
    }

    /// A `/` after the brackets of `if` starts a regex.
    #[test]
    fn regexes_after_a_condition() {
        for text in ["if(a)/;/.test(b)", "while(a)/{;/.test(b)"] {
            assert_eq!(js(&format!("{text};c")), format!("{text};\nc\n"));
        }
        assert_eq!(js("a=(b)/c;d=e/f"), "a=(b)/c;\nd=e/f\n");
    }

    /// A selection may start and end anywhere.
    #[test]
    fn brackets_without_their_others() {
        assert_eq!(js("a)};b(c"), "a)};\nb(c\n");
        assert_eq!(js("f(){a;b"), "f(){\n  a;\n  b\n");
        assert_eq!(js("{a;(b[c}d;e"), "{\n  a;\n  (b[c\n}\nd;\ne\n");
        assert_eq!(css("a}b{c:d"), "a}b{\n  c:d\n");
    }

    #[test]
    fn what_is_dense() {
        let line = "function a(b){return b;}".repeat(10);
        assert!(is_dense(Lang::JavaScript, &line));
        assert!(is_dense(Lang::Css, &"a{top:0}".repeat(40)));
        // with a license over it and a map under it
        assert!(is_dense(
            Lang::JavaScript,
            &format!("/*! MIT\n */\n{line}\n//# sourceMappingURL=a.js.map\n")
        ));
        // short, broken already, mostly so, data, and another language
        assert!(!is_dense(Lang::JavaScript, "a;b;c;d;{e}"));
        assert!(!is_dense(Lang::JavaScript, &js(&line)));
        let mostly = format!("{line}\n{}", "let a = 1;\n".repeat(30));
        assert!(!is_dense(Lang::JavaScript, &mostly));
        let data = format!("a=\"{}\";b;c;d;e", "{;}".repeat(1000));
        assert!(!is_dense(Lang::JavaScript, &data));
        assert!(!is_dense(Lang::Rust, &line));
        assert!(!is_dense(Lang::Css, ""));
    }

    #[test]
    fn what_is_too_long() {
        assert_eq!(pretty_to(Lang::JavaScript, "a;b;c", 5), Err(Error::TooLong));
        // each deeper than the last
        let deep = "{".repeat(100_000);
        assert_eq!(pretty(Lang::JavaScript, &deep), Err(Error::TooLong));
    }

    /// Lines of brackets that open and close nothing take time by their length.
    #[test]
    fn long_lines_take_no_longer() {
        // scaled to the build: unoptimized, CI's Windows runner takes over 5 s to indent what opens
        // and never closes up to all of `MAX_PRETTY`
        let (size, max) = if cfg!(debug_assertions) {
            (256 << 10, MAX_PRETTY / 4)
        } else {
            (1 << 20, MAX_PRETTY)
        };
        for text in [
            "(}", "}", "(", "[(", ");", "`", "`${", "{}", "a{b}", "//", "/*", ",\n",
        ] {
            let long = text.repeat(size / text.len());
            for lang in [Lang::JavaScript, Lang::Css] {
                let start = std::time::Instant::now();
                let _ = pretty_to(lang, &long, max);
                let took = start.elapsed();
                assert!(took.as_secs() < 5, "{text} in {lang:?}: {took:?}");
            }
        }
    }
}
