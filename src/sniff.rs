//! What a text holds when its name can't tell: piped stdin, a file with no extension, a `.conf` or
//! `.config`, or a `.inc` that isn't assembly. Only the first few KB are looked at (ADR-30,
//! FEAT-020). Sure signals come first, in a fixed order (`by_form`): HTML's doctype, a git patch,
//! `git blame`'s lines (typed with the language of the file they blame, FEAT-026), a mermaid
//! diagram, the first line as bat's syntax set reads it (a `#!` line by its interpreter, `<?php`,
//! `<?xml`) where the text bears it out, XML's doctype, JSON, front matter, the configuration
//! formats whose every line has one shape (`conf`), YAML, `.env` and the key-value family: all a
//! `.conf` is asked, but for nginx's directives (HL-022). Then a
//! log. Code and markdown are then told by the weight of their lines' signals (`signals`), the C
//! family split as a `.h` is. Markdown's own signals and `.gitignore`'s globs are tried last. Text
//! none of them claims is left to the caller.

mod conf;
mod signals;

use std::path::Path;
use std::sync::LazyLock;

use ada_parse::Lang;
use regex::Regex;

use crate::filetype::{self, FileType};
use crate::highlight::blame;
use crate::{diagram, highlight};

/// How much of the text is looked at.
pub(crate) const SAMPLE: usize = 8 * 1024;

/// A line's shape: a regex matched on its bytes with ASCII classes (`\w`, `\s`, `\d`, `\b`). A
/// type's shapes are compiled once a run, which is most of what a sniff costs, and Unicode's
/// classes take several times as long.
struct Shape(regex::bytes::Regex);

impl Shape {
    fn new(re: &str) -> Shape {
        let mut re = regex::bytes::RegexBuilder::new(re);
        Shape(re.unicode(false).build().unwrap())
    }

    fn is_match(&self, line: &str) -> bool {
        self.0.is_match(line.as_bytes())
    }

    /// Where the match ends.
    fn end(&self, line: &str) -> Option<usize> {
        self.0.find(line.as_bytes()).map(|m| m.end())
    }
}

/// The type `text`'s contents show, or `None` when nothing stands out.
pub fn sniff(text: &str) -> Option<FileType> {
    let sample = unmarked_sample(text);
    let lines: Vec<&str> = sample.lines().collect();
    let code = |lang| Some(FileType::Text { lang: Some(lang) });
    let lang = |lang: Lang| code(lang.label());
    if let Some(t) = by_form(text, sample, &lines) {
        return Some(t);
    }
    // before markdown: a log line can hold a link, but no note has a timestamp on every line
    if is_log(&lines) {
        return lang(Lang::Log);
    }
    if is_literate_haskell(&lines) {
        return lang(Lang::LiterateHaskell);
    }
    // before the line signals: a message's `- ` items would read as a markdown list
    if is_commit_messages(&lines) || is_oneline_log(&lines) {
        return Some(FileType::Text { lang: None });
    }
    match signals::best(&lines) {
        Some(signals::MARKDOWN) => return Some(FileType::Markdown),
        Some(signals::CFAM) => return lang(Lang::for_header(sample.as_bytes())),
        Some(l) => return code(l),
        None => {}
    }
    if conf::is_gitignore(&lines) {
        return lang(Lang::GitIgnore);
    }
    if is_markdown(&lines) {
        return Some(FileType::Markdown);
    }
    if conf::is_properties(&lines) {
        return lang(Lang::Properties);
    }
    // surely text, so that a file with no extension isn't read as the note its caller falls back
    // to: help output, a Makefile's recipes
    is_keyed(&lines).then_some(FileType::Text { lang: None })
}

/// The language of a `.conf` by its `text` (HL-022): what its form shows, nginx's by its
/// directives, Java properties; `None`, plain, for any other. Never markdown, which its comments
/// read as, nor code by its lines' weight, which most programs' own formats score in (ALSA's as
/// a Makefile).
pub fn sniff_conf(text: &str) -> Option<&'static str> {
    let sample = unmarked_sample(text);
    let lines: Vec<&str> = sample.lines().collect();
    match by_form(text, sample, &lines) {
        Some(FileType::Text { lang }) => lang,
        Some(_) => None,
        None if signals::is_nginx(&lines) => Some(Lang::Nginx.label()),
        None => conf::is_properties(&lines).then(|| Lang::Properties.label()),
    }
}

/// The type of a file whose extension no syntax knows, by its `text`'s first line alone.
pub fn by_first_line(text: &str) -> Option<FileType> {
    let lines: Vec<&str> = unmarked_sample(text).lines().collect();
    first_line(&lines).map(|lang| FileType::Text { lang: Some(lang) })
}

/// The type the sure signals show: a first line, or a format every line of which has its shape.
fn by_form(text: &str, sample: &str, lines: &[&str]) -> Option<FileType> {
    let code = |lang| Some(FileType::Text { lang: Some(lang) });
    let lang = |lang: Lang| code(lang.label());
    // bat's first-line regexes take `<!doctype html>` for Svelte, a patch's `From <sha>` for a
    // Dockerfile's `FROM`, and `git show` for a Git Log, which leaves its diff plain
    if is_html(lines) {
        return code("HTML");
    }
    if is_git_patch(lines, text) || is_unified_diff(lines) || is_context_diff(lines) {
        return code("Diff");
    }
    // git's output that isn't a diff, a line for each line: blame's text in its file's
    // language (FEAT-026)
    if is_blame(lines) {
        let name = highlight::blame::name(blame_language(lines));
        return Some(FileType::Text { lang: Some(name) });
    }
    // `man`'s page, its title's `NAME(SECTION)` at both ends (X-188)
    if ada_parse::is_man_page(sample) {
        return lang(Lang::Manpage);
    }
    // before front matter: a diagram's `---` holds its config, not a note's
    if diagram::is_diagram(sample) {
        return code(diagram::LANG);
    }
    if let Some(l) = first_line(lines) {
        return code(l);
    }
    if first_content(lines).is_some_and(|l| l.starts_with("#lang ")) {
        return lang(Lang::Racket);
    }
    if is_doctyped(sample) {
        return lang(Lang::Xml);
    }
    if is_json(sample) {
        return code("JSON");
    }
    if has_front_matter(lines) {
        return Some(FileType::Markdown);
    }
    if let Some(l) = conf::sure(lines) {
        return lang(l);
    }
    if is_yaml(lines) {
        return code("YAML");
    }
    if conf::is_dotenv(lines) {
        return lang(Lang::DotEnv);
    }
    if is_toml(lines) {
        return lang(conf::key_values(lines));
    }
    conf::is_git_config_shaped(lines)
        .then(|| lang(Lang::GitConfig))
        .flatten()
}

/// The language the first line names, as bat's set reads it, or by an interpreter or a zsh
/// completion's tag the set doesn't know. Where the set's regex takes prose too, the text has to
/// bear it out (HL-023): Diff's takes any line that starts `--- `, Lua's and SQL's comments;
/// Dockerfile's any that starts "From" or "Arg"; Textile's any with the word.
fn first_line(lines: &[&str]) -> Option<&'static str> {
    let first = lines.first().copied().unwrap_or_default();
    let borne_out = |l: &&str| match *l {
        "Diff" => has_hunk(lines),
        "Dockerfile" => is_dockerfile(lines),
        "Textile" => first.contains("-*-"),
        _ => true,
    };
    let named = match first.starts_with("#!") {
        true => script(first),
        false => highlight::first_line_language(first),
    };
    named
        .filter(borne_out)
        .or_else(|| shebang(first).map(Lang::label))
}

/// The language a script's `#!` line names: its interpreter's, by itself, as the set's regexes take
/// a word of its arguments too (`bash -euo pipefail` for pip's requirements, HL-022), with its
/// version (`python3.11`) or without (`ruby3.2`); else what the whole line reads as (`uv run
/// --script`). `None` for a line without a `#!`.
pub(crate) fn script(first: &str) -> Option<&'static str> {
    let prog = interpreter(first)?;
    let by_name = |prog: &str| highlight::first_line_language(&format!("#!/bin/{prog}"));
    let name = prog.trim_end_matches(|c: char| c.is_ascii_digit() || c == '.');
    by_name(prog)
        .or_else(|| (name != prog).then(|| by_name(name)).flatten())
        .or_else(|| shebang(first).map(Lang::label))
        .or_else(|| highlight::first_line_language(first))
}

/// Whether a text whose first line starts with `FROM` or `ARG`, in any case, is a Dockerfile:
/// an upper-case one with another instruction below it, or an image alone on its line, with
/// nothing below or an instruction in any case. Not prose ("From the beginning, …"), mail's
/// `From ` line nor SQL's `FROM users u`.
fn is_dockerfile(lines: &[&str]) -> bool {
    static IMAGE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"^\s*(?i:FROM)\s+(--\S+\s+)*\S+(\s+(?i:AS)\s+\S+)?\s*(#.*)?$").unwrap()
    });
    static INSTRUCTION: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(
            r"^\s*(?i:FROM|RUN|COPY|ADD|ENV|ARG|LABEL|USER|SHELL|ENTRYPOINT|WORKDIR|EXPOSE|CMD|HEALTHCHECK|ONBUILD|STOPSIGNAL|MAINTAINER|VOLUME)\s+\S",
        )
        .unwrap()
    });
    let Some((first, rest)) = lines.split_first() else {
        return false;
    };
    let upper = |l: &str| {
        let word = l.split_whitespace().next().unwrap_or_default();
        !word.bytes().any(|b| b.is_ascii_lowercase())
    };
    let mut rest = (rest.iter()).filter(|l| !l.trim().is_empty() && !l.trim().starts_with('#'));
    if IMAGE.is_match(first) {
        let mut rest = rest.peekable();
        return rest.peek().is_none() || rest.any(|l| INSTRUCTION.is_match(l));
    }
    upper(first) && rest.any(|l| INSTRUCTION.is_match(l) && upper(l))
}

/// XML by its doctype, first but for comments, where no `<?xml` comes before it: D-Bus' configs,
/// an svg. HTML's is [`is_html`]'s and the line signals'.
fn is_doctyped(sample: &str) -> bool {
    let mut rest = sample.trim_start();
    while let Some(comment) = rest.strip_prefix("<!--") {
        let Some((_, after)) = comment.split_once("-->") else {
            return false;
        };
        rest = after.trim_start();
    }
    rest.strip_prefix("<!DOCTYPE ")
        .and_then(|r| r.split([' ', '>', '\n']).next())
        .is_some_and(|root| !root.eq_ignore_ascii_case("html"))
}

/// [`sniff`]'s answer for text in its own colors, without its escapes, where it is read: such
/// text keeps its colors unless it's a diff, a man page or surely a note (`surely_markdown`),
/// so `sniff` runs only when one of their tests holds, and gives what it gives whole. `None`
/// when none holds: any other type, which colored text never reads. `ls`', `grep`'s and `git
/// log --graph`'s colors skip the other sniffers' regexes, ~9 ms of a 12 ms print (PGR-014).
pub fn sniff_colored(text: &str) -> Option<FileType> {
    let sample = unmarked_sample(text);
    let lines: Vec<&str> = sample.lines().collect();
    let read = is_git_patch(&lines, text)
        || is_unified_diff(&lines)
        || is_context_diff(&lines)
        || ada_parse::is_man_page(sample)
        || surely(&lines);
    read.then(|| sniff(text)).flatten()
}

/// The program a `#!` line runs, without its directories: `env`'s argument where it runs that.
fn interpreter(first: &str) -> Option<&str> {
    let mut words = first.strip_prefix("#!")?.split_whitespace();
    let prog = words.next()?.rsplit('/').next()?;
    if prog != "env" {
        return Some(prog);
    }
    let prog = words.find(|w| !w.starts_with('-') && !w.contains('='))?;
    prog.rsplit('/').next()
}

/// The language a shebang's interpreter names, for those bat's first lines don't know; bash's for
/// the tag a zsh function's file starts with for `compinit` (`#compdef git`, `#autoload`).
fn shebang(first: &str) -> Option<Lang> {
    if matches!(
        first.split_whitespace().next(),
        Some("#compdef" | "#autoload")
    ) {
        return Some(Lang::Bash);
    }
    let prog = interpreter(first)?;
    let prog = prog.trim_end_matches(|c: char| c.is_ascii_digit() || c == '.');
    Some(match prog {
        // Gentoo's and Alpine's services, and Bats' tests, are a shell's
        "bats" | "openrc-run" | "runscript" | "mksh" => Lang::Bash,
        "awk" | "gawk" | "mawk" | "nawk" | "goawk" => Lang::Awk,
        "nodejs" | "zx" => Lang::JavaScript,
        "pypy" => Lang::Python,
        "rust-script" | "cargo" => Lang::Rust,
        "java" | "jshell" => Lang::Java,
        "groovy" | "nextflow" => Lang::Groovy,
        "dart" => Lang::Dart,
        "Rscript" | "littler" => Lang::R,
        "kotlin" | "kotlinc" | "kscript" => Lang::Kotlin,
        "scala" | "amm" | "scala-cli" => Lang::Scala,
        "elixir" => Lang::Elixir,
        "lua" | "luajit" => Lang::Lua,
        "pwsh" | "powershell" => Lang::PowerShell,
        "sbcl" | "clisp" | "ccl" | "ecl" => Lang::Lisp,
        "guile" | "csi" | "chicken" | "chez" | "scheme" | "chibi-scheme" | "gsi" | "gosh" => {
            Lang::Scheme
        }
        "racket" => Lang::Racket,
        "bb" | "clojure" | "clj" | "joker" | "planck" | "nbb" => Lang::Clojure,
        "emacs" => Lang::EmacsLisp,
        "ts-node" | "deno" | "tsx" => Lang::TypeScript,
        "runhaskell" | "runghc" | "stack" | "cabal" => Lang::Haskell,
        "dotnet-script" => Lang::CSharp,
        _ => return None,
    })
}

/// Why [`sniff`] reads `text` as it does: what it gives, each candidate's score from the line
/// signals, and the signals that matched with the first line each matched. For the census
/// harness (`examples/sniff_census.rs --explain`).
#[doc(hidden)]
pub fn explain(text: &str) -> String {
    use std::fmt::Write;
    let lines: Vec<&str> = sample(text).lines().collect();
    let mut hits: Vec<(&str, usize, String)> = Vec::new();
    let scores = signals::scores(&lines, |re, line| {
        match hits.iter_mut().find(|(r, _, _)| *r == re) {
            Some(h) => h.1 += 1,
            None => hits.push((re, 1, line.to_owned())),
        }
    });
    let mut out = format!("sniffed: {:?}\n", sniff(text));
    let mut scores: Vec<_> = scores.into_iter().filter(|(_, s)| *s > 0).collect();
    // the highest first
    crate::order::by_key(&mut scores, |s| u64::from(!s.1));
    for (lang, score) in scores {
        let _ = writeln!(out, "  {lang}: {score}");
    }
    for (re, n, line) in hits {
        let _ = writeln!(out, "  {n:>3}x {re}\n        {line}");
    }
    out
}

/// A unified diff anywhere in the sample, after a patch's description too: a file header
/// (`--- `, then `+++ `) and a hunk header after it, a merge's combined one too (`diff --cc`'s
/// `@@@ -1,4 -1,4 +1,4 @@@`, a range for each parent).
fn is_unified_diff(lines: &[&str]) -> bool {
    static HUNK: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"^@@@* (-\d+(,\d+)? )+\+\d+(,\d+)? @@").unwrap());
    lines
        .windows(3)
        .any(|w| w[0].starts_with("--- ") && w[1].starts_with("+++ ") && HUNK.is_match(w[2]))
}

/// A diff's hunk or its file header's second line.
fn has_hunk(lines: &[&str]) -> bool {
    lines
        .iter()
        .any(|l| l.starts_with("@@ ") || l.starts_with("+++ ") || l.starts_with("diff "))
}

/// Literate Haskell: `\begin{code}`, or bird tracks (`> `) holding Haskell.
fn is_literate_haskell(lines: &[&str]) -> bool {
    static HASKELL: LazyLock<Regex> = LazyLock::new(|| {
        // the names capitalized: a note may quote a line that starts "data shows"
        Regex::new(r"^> ?(module [A-Z]|import [A-Z]|import qualified|data [A-Z(]|newtype [A-Z]|instance [A-Z(]|[a-z_][\w']*\s+::\s)").unwrap()
    });
    lines.iter().any(|l| l.starts_with(r"\begin{code}"))
        || lines.iter().filter(|l| l.starts_with('>')).count() >= 2
            && lines.iter().any(|l| HASKELL.is_match(l))
}

/// The text's first [`SAMPLE`] bytes, cut at the last whole line when there are more.
fn sample(text: &str) -> &str {
    if text.len() <= SAMPLE {
        return text;
    }
    let mut end = SAMPLE;
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    let head = &text[..end];
    head.rfind('\n').map_or(head, |nl| &head[..nl])
}

/// [`sample`] without a byte-order mark, which is no part of the first line (X-179: a Git
/// config's header after one was no header).
fn unmarked_sample(text: &str) -> &str {
    let sample = sample(text);
    sample.strip_prefix('\u{feff}').unwrap_or(sample)
}

fn first_content<'a>(lines: &[&'a str]) -> Option<&'a str> {
    lines.iter().map(|l| l.trim()).find(|l| !l.is_empty())
}

fn is_html(lines: &[&str]) -> bool {
    first_content(lines).is_some_and(|l| {
        let l = l.as_bytes();
        let starts =
            |p: &str| l.len() >= p.len() && l[..p.len()].eq_ignore_ascii_case(p.as_bytes());
        starts("<!doctype html") || starts("<html")
    })
}

/// `git show`, `git log -p` or `git format-patch` output: a commit header, or an annotated
/// tag's (`tag <name>`, then `Tagger:`), then a diff, a merge's combined one too (`diff --cc`).
/// The first commit's diff may be past the sample, after a long message or a `--stat=200`
/// (PGR-002): `text` is looked on in, as far as the next commit's header.
fn is_git_patch(lines: &[&str], text: &str) -> bool {
    let diff = |l: &str| {
        ["diff --git ", "diff --cc ", "diff --combined "]
            .iter()
            .any(|d| l.starts_with(d))
    };
    let first = lines.first().copied().unwrap_or_default();
    let tag = first.strip_prefix("tag ").is_some_and(|n| !n.contains(' '))
        && lines.get(1).is_some_and(|l| l.starts_with("Tagger: "));
    if !tag && !is_commit_header(first) {
        return false;
    }
    if lines.iter().any(|l| diff(l)) {
        return true;
    }
    // the commit headers seen: a tag's commit is the tag's, the next one another commit
    let mut headers = usize::from(!tag);
    for l in text.lines().skip(1) {
        if diff(l) {
            return true;
        }
        if is_commit_header(l) {
            headers += 1;
            if headers > 1 {
                return false;
            }
        }
    }
    false
}

/// A context diff (`diff -c`): a file's `*** ` and `--- ` lines, then a hunk's
/// `***************`.
fn is_context_diff(lines: &[&str]) -> bool {
    lines
        .windows(3)
        .any(|w| w[0].starts_with("*** ") && w[1].starts_with("--- ") && w[2] == "***************")
}

/// `git blame`'s lines, every one ([`blame::fields`]): a hash of 7 digits at least (`^` before
/// a boundary commit's), the path when it is shown, then the author, date and line number in
/// parentheses (`-s` leaves only the number), and the line's text. `git annotate`'s too, its
/// fields split by tabs.
fn is_blame(lines: &[&str]) -> bool {
    let line =
        |l: &&str| blame::fields(l, blame::is_tabbed(l)).is_some_and(|f| f.hash.1 - f.hash.0 >= 7);
    let mut content = lines.iter().filter(|l| !l.is_empty()).peekable();
    content.peek().is_some() && content.all(line)
}

/// The language of the file `lines` blame, in ada-parse's (FEAT-026): the file's name when ada
/// is git's pager ([`crate::pager::blamed_file`]), else the path `-f` shows on most lines, else
/// the lines' text as the sniffer reads it. A name says it alone when it says anything, plain
/// text or markdown too; `None` for a file in no language ada lexes.
fn blame_language(lines: &[&str]) -> Option<Lang> {
    let mut text = String::new();
    let mut paths: Vec<(&str, usize)> = Vec::new();
    for line in lines {
        let Some(f) = blame::fields(line, blame::is_tabbed(line)) else {
            continue;
        };
        text.push_str(&line[f.code..]);
        text.push('\n');
        if let Some(path) = f.path(line) {
            match paths.iter_mut().find(|(p, _)| *p == path) {
                Some((_, n)) => *n += 1,
                None => paths.push((path, 1)),
            }
        }
    }
    let own = highlight::own;
    // `Some(None)` for a name that says plain text, markdown, or a language of no lexer's
    let by_name = |path: &str| -> Option<Option<Lang>> {
        let path = Path::new(path);
        let name = path.file_name()?.to_str()?;
        if let Some(label) = filetype::script_by_text(path, &text) {
            return Some(own(label));
        }
        if let Some(l) = filetype::header_by_text(name, &text) {
            return Some(Some(l));
        }
        if let Some(FileType::Text { lang }) = filetype::conf_by_text(path, &text) {
            return Some(lang.and_then(own));
        }
        match highlight::named_language(path) {
            Some(Some(label)) => Some(own(label)),
            Some(None) => Some(None),
            None => highlight::file_language(path).map(own),
        }
    };
    // the first of the paths shown most
    let mut most: Option<(&str, usize)> = None;
    for &(p, n) in &paths {
        if most.is_none_or(|(_, m)| n > m) {
            most = Some((p, n));
        }
    }
    let named = crate::pager::blamed_file().and_then(by_name);
    if let Some(lang) = named.or_else(|| most.and_then(|(p, _)| by_name(p))) {
        return lang;
    }
    // blame of a file of blame's lines is read no deeper
    let text_lines: Vec<&str> = text.lines().collect();
    if is_blame(&text_lines) {
        return None;
    }
    match sniff(&text)? {
        FileType::Text { lang: Some(label) } => own(label),
        _ => None,
    }
}

/// Commit messages, as `git log --format=%B` writes them: a trailer (`Signed-off-by: Name
/// <email>`, any `…-by:` with an email, a Gerrit `Change-Id:`), or a conventional commit's
/// subject (`feat(scope): …`) first and its blank line after it. Not when the text has a
/// markdown sure sign (a fence, a table, a link, a heading): a note about commits.
fn is_commit_messages(lines: &[&str]) -> bool {
    static TRAILER: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(
            r"^([A-Z][a-z]*(-[a-z]+)*-by: [^<]*<[^\s>]+@[^\s>]+>|Change-Id: I[0-9a-f]{40})\s*$",
        )
        .unwrap()
    });
    static SUBJECT: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(
            r"^(feat|fix|docs|style|refactor|perf|test|build|ci|chore|revert)(\([^)]*\))?!?: \S",
        )
        .unwrap()
    });
    let mut content = lines
        .iter()
        .enumerate()
        .filter(|(_, l)| !l.trim().is_empty());
    let subject = content.next().is_some_and(|(i, l)| {
        SUBJECT.is_match(l) && lines.get(i + 1).is_none_or(|n| n.trim().is_empty())
    });
    (subject || lines.iter().any(|l| TRAILER.is_match(l))) && !markdown_sure(lines)
}

/// `git log --oneline`: a hash and a subject on every line, two at least. A conventional commit's
/// (`93f397a perf(bench): …`) reads as a Makefile's rule (HL-028).
fn is_oneline_log(lines: &[&str]) -> bool {
    let is_commit = |line: &str| {
        line.split_once(' ').is_some_and(|(hash, subject)| {
            let is_hex = |c: u8| matches!(c, b'0'..=b'9' | b'a'..=b'f');
            // two blanks are a checksum's
            (7..=40).contains(&hash.len())
                && hash.bytes().all(is_hex)
                && !subject.starts_with(char::is_whitespace)
        })
    };
    lines.len() >= 2 && lines.iter().all(|l| is_commit(l))
}

/// Whether `s` starts a JSON object or array, and holds only JSON values as far as it goes: a
/// document, or JSON lines. It may stop anywhere, the sample being cut. Comments (`//`, `/* */`)
/// and a comma after the last value are taken too, as JSON with comments has them
/// (`tsconfig.json`, VS Code's settings).
fn is_json(s: &str) -> bool {
    #[derive(Clone, Copy, PartialEq)]
    enum Want {
        /// Only an object or array: the start, and between JSON lines.
        Top,
        Value,
        ValueOrClose,
        KeyOrClose,
        Colon,
        /// A comma or the closer, after a value.
        Next,
    }
    let b = s.as_bytes();
    let mut closers = Vec::new();
    let mut want = Want::Top;
    // whether anything but comments was read
    let mut any = false;
    let mut i = 0;
    while i < b.len() {
        let c = b[i];
        if matches!(c, b' ' | b'\t' | b'\n' | b'\r') {
            i += 1;
            continue;
        }
        let comment = match b[i..] {
            [b'/', b'/', ..] => Some("\n"),
            [b'/', b'*', ..] => Some("*/"),
            _ => None,
        };
        if let Some(end) = comment {
            match s[i + 2..].find(end) {
                Some(n) => i += 2 + n + end.len(),
                None => break,
            }
            continue;
        }
        any = true;
        let close = closers.last() == Some(&c);
        match want {
            Want::Top | Want::Value | Want::ValueOrClose if c == b'{' => {
                closers.push(b'}');
                want = Want::KeyOrClose;
            }
            Want::Top | Want::Value | Want::ValueOrClose if c == b'[' => {
                closers.push(b']');
                want = Want::ValueOrClose;
            }
            Want::ValueOrClose | Want::KeyOrClose | Want::Next if close => {
                closers.pop();
                want = if closers.is_empty() {
                    Want::Top
                } else {
                    Want::Next
                };
            }
            Want::Next if c == b',' => {
                want = if closers.last() == Some(&b'}') {
                    Want::KeyOrClose
                } else {
                    Want::ValueOrClose
                };
            }
            Want::Colon if c == b':' => want = Want::Value,
            Want::KeyOrClose if c == b'"' => {
                match string_end(b, i) {
                    Str::End(end) => i = end,
                    Str::Cut => return true,
                    Str::Bad => return false,
                }
                want = Want::Colon;
                continue;
            }
            Want::Value | Want::ValueOrClose => {
                let end = match c {
                    b'"' => match string_end(b, i) {
                        Str::End(end) => Some(end),
                        Str::Cut => None,
                        Str::Bad => return false,
                    },
                    b'-' | b'0'..=b'9' => {
                        let n = b[i..]
                            .iter()
                            .take_while(|c| {
                                matches!(c, b'-' | b'+' | b'.' | b'e' | b'E' | b'0'..=b'9')
                            })
                            .count();
                        Some(i + n).filter(|&e| e < b.len())
                    }
                    _ => {
                        let word = ["true", "false", "null"]
                            .into_iter()
                            .find(|w| w.as_bytes()[0] == c);
                        let Some(word) = word.map(str::as_bytes) else {
                            return false;
                        };
                        let rest = &b[i..];
                        if rest.len() < word.len() {
                            return word.starts_with(rest);
                        }
                        if !rest.starts_with(word) {
                            return false;
                        }
                        Some(i + word.len())
                    }
                };
                let Some(end) = end else {
                    return true;
                };
                i = end;
                want = Want::Next;
                continue;
            }
            _ => return false,
        }
        i += 1;
    }
    // something past the opening bracket
    want != Want::Top || closers.is_empty() && any
}

/// How a JSON string goes on.
enum Str {
    /// It closes, and the text goes on here.
    End(usize),
    /// The text ends first.
    Cut,
    /// A raw newline: not JSON.
    Bad,
}

/// Where the string opening at `b[start]` ends.
fn string_end(b: &[u8], start: usize) -> Str {
    let mut i = start + 1;
    while i < b.len() {
        match b[i] {
            b'"' => return Str::End(i + 1),
            b'\\' => i += 2,
            b'\n' => return Str::Bad,
            _ => i += 1,
        }
    }
    Str::Cut
}

/// Lines with content that aren't comments (`#`, INI's `;`) and aren't indented, the ones that
/// show a file's shape: what's indented belongs to the line above.
fn top_lines<'a>(lines: &'a [&'a str]) -> impl Iterator<Item = &'a str> {
    lines
        .iter()
        .copied()
        .filter(|l| !l.trim().is_empty() && !l.starts_with([' ', '\t', '#', ';']))
}

/// Whether the first top line has the shape and almost all of them do.
fn mostly(lines: &[&str], shaped: impl Fn(&str) -> bool) -> bool {
    let mut top = top_lines(lines).peekable();
    if !top.peek().is_some_and(|l| shaped(l)) {
        return false;
    }
    let (yes, total) = top.fold((0, 0), |(y, t), l| (y + usize::from(shaped(l)), t + 1));
    yes * 10 >= total * 9
}

static YAML_KEY: LazyLock<Shape> =
    LazyLock::new(|| Shape::new(r#"^(- +)*("[^"]*"|'[^']*'|[\w./$@\x80-\xff-]+)\s*:(\s|$)"#));

/// Front matter, `---` or `+++` fenced, then something that isn't more YAML: a note.
fn has_front_matter(lines: &[&str]) -> bool {
    let Some(fence @ ("---" | "+++")) = lines.first().map(|l| l.trim_end()) else {
        return false;
    };
    let close = lines
        .iter()
        .skip(1)
        .position(|l| l.trim_end() == fence || fence == "---" && l.trim_end() == "...");
    close.is_some_and(|c| {
        let next = first_content(&lines[c + 2..]);
        next.is_some_and(|l| !YAML_KEY.is_match(l) && !l.starts_with("- ") && l != "---")
    })
}

fn is_yaml(lines: &[&str]) -> bool {
    let doc_start = |l: &str| l == "---" || l.starts_with("--- ");
    // `--- ` then a tag, an anchor, a block scalar or a comment: Lua's `--- doc` comments aren't
    let first_start = |l: &str| {
        l == "---"
            || l.strip_prefix("--- ")
                .is_some_and(|r| r.starts_with(['!', '&', '|', '>', '#']))
    };
    if lines.first().is_some_and(|l| first_start(l.trim_end())) {
        return true;
    }
    // no YAML is indented by tabs (a Makefile's recipes are), nor starts indented (`free -h`)
    if lines.iter().any(|l| l.starts_with('\t'))
        || (lines.iter())
            .find(|l| !l.trim().is_empty() && !l.trim_start().starts_with('#'))
            .is_none_or(|l| l.starts_with(' '))
    {
        return false;
    }
    // the first line with content from `i` on, and whether a blank one is before it
    let next = |i: usize| {
        let mut rest = lines[i..].iter().copied();
        let l = rest.find(|l| !l.trim().is_empty() && !l.trim_start().starts_with('#'));
        (l, lines.get(i).is_some_and(|l| l.trim().is_empty()))
    };
    let (mut first, mut yes, mut total) = (true, 0, 0);
    for (i, l) in lines.iter().enumerate() {
        if top_lines(&[l]).next().is_none() {
            continue;
        }
        let value = YAML_KEY.end(l).map(|end| l[end..].trim());
        let shaped = match value {
            Some("") => {
                let (below, blank) = next(i + 1);
                let list = below.is_some_and(|b| b.starts_with("- ") || b.starts_with("* "));
                if blank && list && l.starts_with(|c: char| c.is_ascii_uppercase()) {
                    // a note's "Features:" over its list
                    return false;
                }
                below.is_none_or(|b| !b.starts_with(' ') || is_yaml_nested(b.trim()))
            }
            // a mapping in a mapping's plain value is no YAML: `ip addr`'s `1: lo: <LOOPBACK>`
            Some(v) => {
                v.starts_with(['"', '\'', '{', '[', '|', '>', '&', '*', '!', '#'])
                    || !v.split(" #").next().unwrap_or(v).contains(": ")
            }
            None => l.starts_with("- ") || doc_start(l.trim_end()) || *l == "...",
        };
        if std::mem::take(&mut first) {
            // a mapping: a list alone is markdown's as much as YAML's; and no help text's
            let usage = l.get(..6).is_some_and(|k| k.eq_ignore_ascii_case("usage:"));
            if value.is_none() || !shaped || usage {
                return false;
            }
        }
        yes += usize::from(shaped);
        total += 1;
    }
    total > 0 && yes * 10 >= total * 9
}

/// Lines that start with a key and a colon, one at least with lines indented under it, which
/// [`is_yaml`] refuses.
fn is_keyed(lines: &[&str]) -> bool {
    mostly(lines, |l| YAML_KEY.is_match(l)) && lines.iter().any(|l| l.starts_with([' ', '\t']))
}

/// Whether `l`, the first line under a key without a value, is YAML's, not a help text's
/// (`-h, --help  Print help` under `Options:`): a key, a list's item, or a value a sign opens.
fn is_yaml_nested(l: &str) -> bool {
    l == "-"
        || l.starts_with("- ")
        || l.contains(": ")
        || l.ends_with(':')
        || l.starts_with(['"', '\'', '{', '[', '|', '>', '&', '*', '!', '?', '<'])
}

/// TOML, or an INI or `.env` file, which highlight as TOML well enough.
fn is_toml(lines: &[&str]) -> bool {
    static TABLE: LazyLock<Shape> =
        LazyLock::new(|| Shape::new(r#"^\[\[?\s*[\w."'\x80-\xff -]+\s*\]\]?\s*(#.*)?$"#));
    static KEY: LazyLock<Shape> = LazyLock::new(|| {
        Shape::new(
            r#"^("[^"]*"|'[^']*'|[\w.\x80-\xff-]+)(\s*\.\s*("[^"]*"|[\w\x80-\xff-]+))*\s*=\s*\S"#,
        )
    });
    // the closing lines of a multi-line array, table or string
    let closer = |l: &str| matches!(l.trim_end(), "]" | "}" | "\"\"\"" | "'''");
    let first = |l: &str| TABLE.is_match(l) || KEY.is_match(l);
    mostly(lines, |l| first(l) || closer(l)) && top_lines(lines).next().is_some_and(first)
}

/// Most lines led by a timestamp or a level, as loggers, journalctl and syslog write them.
fn is_log(lines: &[&str]) -> bool {
    static LEAD: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(concat!(
            r"^\[?(",
            r"\d{4}-\d{2}-\d{2}[T ]\d{2}:\d{2}",
            r"|\d{4}/\d{2}/\d{2} \d{2}:\d{2}",
            r"|[A-Z][a-z]{2} [ \d]\d \d{2}:\d{2}:\d{2}",
            r"|\d{2}:\d{2}:\d{2}",
            r"|(TRACE|DEBUG|INFO|NOTICE|WARN|WARNING|ERROR|FATAL|CRITICAL)\b",
            r")",
        ))
        .unwrap()
    });
    let content = lines.iter().filter(|l| !l.trim().is_empty());
    let (led, total) = content.fold((0, 0), |(n, t), l| {
        (n + usize::from(LEAD.is_match(l)), t + 1)
    });
    total > 0 && led * 2 >= total
}

/// Markdown's own syntax, when the line signals found too little: one sure sign (a fence, a
/// table, a link, a heading with blank lines around it, not one of a block of `#` comments nor a
/// sentence, a setext underline), or a few lines of the weaker ones (list items at the margin or nested,
/// not a block comment's ` * `; quotes; bold). Backticks alone aren't one: compilers quote code
/// in them.
fn is_markdown(lines: &[&str]) -> bool {
    static WEAK: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"^(( {2,}|\t+)?([-*+]|\d{1,3}[.)])\s+\S| {0,3}>\s)|\*\*[^*]+\*\*").unwrap()
    });
    let content = lines.iter().filter(|l| !l.trim().is_empty()).count();
    let weak = lines.iter().filter(|l| WEAK.is_match(l)).count();
    markdown_sure(lines) || weak >= 2 && weak * 5 >= content
}

/// Whether `text`'s first [`SAMPLE`] bytes are surely a note: front matter, or one of
/// [`markdown_sure`]'s signs. Colored text that reads as markdown renders only then (PGR-018):
/// `git log --graph --oneline`'s `* ` lines are a list too, and keep their colors.
pub(crate) fn surely_markdown(text: &str) -> bool {
    let lines: Vec<&str> = unmarked_sample(text).lines().collect();
    surely(&lines)
}

/// [`surely_markdown`] of the sample's `lines`.
fn surely(lines: &[&str]) -> bool {
    has_front_matter(lines) || markdown_sure(lines)
}

/// Markdown's sure signs: a fence, a table, a link, a heading with blank lines around it, not a
/// sentence, a setext underline. A level-1 heading is what a lone `# comment` in a configuration
/// file or code reads as, so it needs a second sign ([`is_under_a_title`], HL-023). Read by hand:
/// all colored text is asked, and five regexes compiled took 0.7 MiB of its print's peak (PRN-021).
fn markdown_sure(lines: &[&str]) -> bool {
    let blank = |i: usize| lines.get(i).is_none_or(|l| l.trim().is_empty());
    let mut title = false;
    let sure = lines.iter().enumerate().any(|(i, l)| {
        let heading = is_heading(l)
            && blank(i + 1)
            && (i == 0 || blank(i - 1))
            && !l.trim_end().ends_with(['.', ',', ';', ':']);
        title |= heading;
        is_fence(l)
            || is_table_rule(l)
            || has_link(l)
            || heading && l.starts_with("##")
            || is_underline(l) && i > 0 && !blank(i - 1)
    });
    sure || title && is_under_a_title(lines)
}

/// `^ {0,3}(```|~~~)`
fn is_fence(line: &str) -> bool {
    let rest = line.trim_start_matches(' ');
    line.len() - rest.len() <= 3 && (rest.starts_with("```") || rest.starts_with("~~~"))
}

/// The line under a table's header, of two columns at least:
/// `^\s*\|?\s*:?-{3,}:?\s*(\|\s*:?-{3,}:?\s*)+\|?\s*$`
fn is_table_rule(line: &str) -> bool {
    let line = line.trim();
    let line = line.strip_prefix('|').unwrap_or(line);
    let line = line.strip_suffix('|').unwrap_or(line);
    let dashes = |cell: &str| {
        let cell = cell.trim();
        let cell = cell.strip_prefix(':').unwrap_or(cell);
        let cell = cell.strip_suffix(':').unwrap_or(cell);
        cell.len() >= 3 && cell.bytes().all(|b| b == b'-')
    };
    line.contains('|') && line.split('|').all(dashes)
}

/// A link or a wiki link: `\[[^\]]+\]\([^)\s]+\)|\[\[[^\]]+\]\]`
fn has_link(line: &str) -> bool {
    let mut from = 0;
    memchr::memchr_iter(b']', line.as_bytes()).any(|end| {
        // what's before this `]`, back to the last one
        let text = &line[from..end];
        from = end + 1;
        // `open`, then a character of the link's text at least
        let opens = |open: &str| text.find(open).is_some_and(|i| i + open.len() < text.len());
        match line.as_bytes().get(end + 1) {
            Some(b'(') => {
                let to = &line[end + 2..];
                let len = to.find(|c: char| c == ')' || c.is_whitespace());
                len.is_some_and(|n| n > 0 && to[n..].starts_with(')')) && opens("[")
            }
            Some(b']') => opens("[["),
            _ => false,
        }
    })
}

/// `^#{1,6}\s+\S`
fn is_heading(line: &str) -> bool {
    let rest = line.trim_start_matches('#');
    (1..=6).contains(&(line.len() - rest.len()))
        && rest.starts_with(char::is_whitespace)
        && !rest.trim_start().is_empty()
}

/// A setext heading's underline: `^={3,}\s*$`
fn is_underline(line: &str) -> bool {
    let line = line.trim_end();
    line.len() >= 3 && line.bytes().all(|b| b == b'=')
}

/// A commit's header, `git log`'s or `git format-patch`'s, with ASCII's `\b`:
/// `^(commit|From) [0-9a-f]{7,64}\b`
fn is_commit_header(line: &str) -> bool {
    let hash = (line.strip_prefix("commit ")).or_else(|| line.strip_prefix("From "));
    hash.map(str::as_bytes).is_some_and(|b| {
        let hex = |b: &&u8| matches!(b, b'0'..=b'9' | b'a'..=b'f');
        let n = b.iter().take_while(hex).count();
        let ends = |b: &u8| !b.is_ascii_alphanumeric() && *b != b'_';
        (7..=64).contains(&n) && b.get(n).is_none_or(ends)
    })
}

/// Whether the lines under a `# title` are a note's: [`has_a_note_line`], or no line at all but the
/// title's.
fn is_under_a_title(lines: &[&str]) -> bool {
    let content = lines.iter().filter(|l| !l.trim().is_empty()).count();
    content == 1 || has_a_note_line(lines)
}

/// Whether one of `lines` is a note's: a deeper heading, a list's item, a quote, a line of prose.
fn has_a_note_line(lines: &[&str]) -> bool {
    // not a `*` before a lower-case word: `limits.conf`'s `* soft nofile 1024`
    static SIGN: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"^(#{2,6} \S|> \S|([-+]|\d{1,3}[.)]) +\S|\* +[A-Z`*\[])").unwrap()
    });
    lines.iter().any(|l| SIGN.is_match(l) || is_prose(l))
}

/// Whether `text`, which [`sniff`] has no type for, may be a note: one of its lines is
/// ([`has_a_note_line`]), indented as far as markdown's paragraphs may be (Apache's license is, by
/// three), or a heading underlined with dashes, or it has none yet. A file without an extension is
/// markdown only then (HL-024): `README` and `LICENSE` have prose, `/etc/services` and `/etc/group`
/// columns.
pub(crate) fn may_be_a_note(text: &str) -> bool {
    let unindented = |l| {
        let rest = str::trim_start_matches(l, ' ');
        if l.len() - rest.len() < 4 { rest } else { l }
    };
    let lines: Vec<&str> = unmarked_sample(text).lines().map(unindented).collect();
    // `=====` is a sure sign of markdown's, before this; a table's header has columns (HL-028)
    let is_dashed = |pair: &[&str]| {
        let (title, line) = (pair[0].trim_end(), pair[1].trim_end());
        line.len() >= 3
            && line.bytes().all(|b| b == b'-')
            && title.starts_with(char::is_alphanumeric)
            && !title.contains(['\t', '|'])
            && !title.contains("  ")
    };
    has_a_note_line(&lines)
        || lines.windows(2).any(is_dashed)
        || lines.iter().all(|l| l.trim().is_empty())
}

/// The language of a `.inc` by its `text`, where that isn't assembly (HL-022): its first line's, or
/// one a program includes from, by its lines' signals; a table without any (`0x10, 0x20,`) C's or
/// C++'s, as a header is. `None` for assembly, and where nothing says. `voted` tells whether a word
/// of it, or its directory, names an architecture: C++ has such words too (`x0`, `add`), so its
/// lines have to end as code's do.
pub(crate) fn sniff_include(text: &str, voted: bool) -> Option<Lang> {
    let own = |t: FileType| match t {
        FileType::Text { lang } => highlight::own(lang?),
        _ => None,
    };
    if let Some(lang) = by_first_line(text).and_then(own) {
        return Some(lang);
    }
    let ends = c_ends(text);
    if voted && ends.is_none_or(|e| e < C_ENDS) {
        return None;
    }
    let lang = sniff(text).and_then(own).filter(|l| {
        use Lang::*;
        matches!(l, C | Cpp | ObjC | ObjCpp | Php | Perl | Sql | Bash)
    });
    let table = !voted && ends.is_some_and(|e| e > 75);
    lang.or_else(|| table.then(|| Lang::for_header(text.as_bytes())))
}

/// The least [`c_ends`] of code that words of an architecture's don't make assembly. Of 610 `.inc`
/// files, C and C++ with such words have 54 and more (but three tables of macro calls, which have
/// none and stay assembly), assembly that reads as C at most 5, and Kick Assembler's blocks 26
/// (HL-022).
pub(crate) const C_ENDS: usize = 33;

/// How many in a hundred of `text`'s lines end as C's do, with a `;`, a brace or a table's `,`, in
/// the sniffers' sample. Comments and lines that start as one, or as a directive (`#`), don't count;
/// `None` without another.
pub(crate) fn c_ends(text: &str) -> Option<usize> {
    let (mut lines, mut ended, mut comment) = (0, 0, false);
    for line in sample(text).lines() {
        if comment {
            comment = !line.contains("*/");
            continue;
        }
        let line = line.split("//").next().unwrap_or_default().trim();
        let line = match line.split_once("/*") {
            Some((code, rest)) => {
                comment = !rest.contains("*/");
                code.trim_end()
            }
            None => line,
        };
        if line.is_empty() || line.starts_with([';', '#', '*', '@', '|']) {
            continue;
        }
        lines += 1;
        ended += usize::from(line.ends_with([';', '{', '}', ',']));
    }
    (lines > 0).then(|| ended * 100 / lines)
}

/// Whether `line` is a sentence, or the first line of one: words at the margin, most of letters
/// alone; the first capitalized and four at least, or two that end as a sentence does; or
/// eight, whatever the first. In a script that puts no spaces between words, a few of its letters;
/// in one without capitals (Arabic's, Hebrew's), any letter is as good as one.
fn is_prose(line: &str) -> bool {
    if !line.starts_with(|c: char| c.is_alphabetic() || c == '*' || c == '`') {
        return false;
    }
    if line.chars().filter(|&c| c > '\u{2e7f}').count() >= 4 {
        return true;
    }
    let first = line.trim_start_matches(['*', '`']);
    let capital = first.starts_with(|c: char| c.is_alphabetic() && !c.is_lowercase());
    let least = match line.trim_end().chars().next_back() {
        Some('.' | '!' | '?') => 2,
        Some(':') => 3,
        _ => 4,
    };
    let (mut words, mut plain) = (0, 0);
    for w in line.split_whitespace() {
        let w = w.trim_matches(|c: char| c.is_ascii_punctuation());
        words += 1;
        plain += usize::from(
            !w.is_empty()
                && w.chars()
                    .all(|c| c.is_alphabetic() || matches!(c, '\'' | '’' | '-')),
        );
    }
    (capital && words >= least || words >= 8) && plain * 4 >= words * 3
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lang(lang: &'static str) -> Option<FileType> {
        Some(FileType::Text { lang: Some(lang) })
    }

    fn plain() -> Option<FileType> {
        Some(FileType::Text { lang: None })
    }

    fn blamed(lang: Option<Lang>) -> Option<FileType> {
        Some(FileType::Text {
            lang: Some(crate::highlight::blame::name(lang)),
        })
    }

    /// The signs read by hand are what their regexes match, on every line of up to a few strings
    /// each: some 100,000 lines a sign.
    #[test]
    #[cfg_attr(miri, ignore)]
    fn signs_are_their_regexes() {
        type Sign = (&'static str, fn(&str) -> bool, &'static [&'static str], u32);
        let signs: &[Sign] = &[
            (
                r"^ {0,3}(```|~~~)",
                is_fence,
                &[" ", "`", "~", "a", "\t"],
                7,
            ),
            (
                r"^\s*\|?\s*:?-{3,}:?\s*(\|\s*:?-{3,}:?\s*)+\|?\s*$",
                is_table_rule,
                &["|", ":", "---", "-", "\u{a0}", "a"],
                7,
            ),
            (
                r"\[[^\]]+\]\([^)\s]+\)|\[\[[^\]]+\]\]",
                has_link,
                &["[", "]", "(", ")", " ", "é"],
                7,
            ),
            (
                r"^#{1,6}\s+\S",
                is_heading,
                &["#", "###", " ", "\u{2003}", "é"],
                7,
            ),
            (r"^={3,}\s*$", is_underline, &["=", " ", "\u{a0}", "a"], 8),
            (
                r"^(commit|From) [0-9a-f]{7,64}(?-u:\b)",
                is_commit_header,
                &["commit ", "From ", "abc123", "0", "g", "é", " ", "_"],
                5,
            ),
        ];
        for &(regex, by_hand, strings, most) in signs {
            let re = Regex::new(regex).unwrap();
            let (mut line, mut yes) = (String::new(), 0);
            for len in 0..=most {
                for mut n in 0..strings.len().pow(len) {
                    line.clear();
                    for _ in 0..len {
                        line.push_str(strings[n % strings.len()]);
                        n /= strings.len();
                    }
                    let want = re.is_match(&line);
                    assert_eq!(by_hand(&line), want, "{regex} on {line:?}");
                    yes += u32::from(want);
                }
            }
            assert!(yes > 0, "{regex} matched none");
        }
        for (n, want) in [(6, false), (7, true), (64, true), (65, false)] {
            let line = format!("commit {}", "a".repeat(n));
            assert_eq!(is_commit_header(&line), want, "{n}");
        }
    }

    // Under Miri each case's lines through the signals' automata take minutes, and none of it is
    // ada's `unsafe`: the regex crate's matching
    #[test]
    #[cfg_attr(miri, ignore)]
    fn samples() {
        let log = lang("log");
        let cases: &[(&str, &str, Option<FileType>)] = &[
            ("empty", "", None),
            ("blank", "\n  \n", None),
            (
                "script",
                "#!/usr/bin/env zsh\nprint -r -- $1\n",
                lang("Bourne Again Shell (bash)"),
            ),
            ("xml", "<?xml version=\"1.0\"?>\n<a/>\n", lang("XML")),
            (
                "html",
                "\n<!DOCTYPE html>\n<html><body>hi</body></html>\n",
                lang("HTML"),
            ),
            (
                "git diff",
                "diff --git a/src/a.rs b/src/a.rs\nindex 1..2 100644\n--- a/src/a.rs\n+++ b/src/a.rs\n@@ -1 +1 @@\n-a\n+b\n",
                lang("Diff"),
            ),
            (
                "diff -u",
                "--- a.txt\n+++ b.txt\n@@ -1 +1 @@\n-a\n+b\n",
                lang("Diff"),
            ),
            (
                "git show",
                "commit 6bf2b19e0c\nAuthor: A <a@b>\n\n    feat: x\n\ndiff --git a/x b/x\n",
                lang("Diff"),
            ),
            (
                "a conflict's combined diff",
                "diff --cc main.rs\nindex 759277f,1b2c3d4..0000000\n--- a/main.rs\n+++ b/main.rs\n@@@ -1,4 -1,4 +1,8 @@@\n  fn main() {\n++<<<<<<< HEAD\n + a();\n",
                lang("Diff"),
            ),
            (
                "a merge's git show",
                "commit 6bf2b19e0c\nMerge: 1234567 89abcde\nAuthor: A <a@b>\n\n    Merge x\n\ndiff --cc x.rs\n",
                lang("Diff"),
            ),
            (
                "format-patch",
                "From 6bf2b19e0c4a Mon Sep 17 00:00:00 2001\nFrom: A <a@b>\nSubject: [PATCH] x\n\n---\ndiff --git a/x b/x\n",
                lang("Diff"),
            ),
            (
                "git log",
                "commit 6bf2b19e0c\nAuthor: A <a@b>\n\n    feat: x\n",
                lang("Git Log"),
            ),
            (
                "an annotated tag's git show",
                "tag v1.0\nTagger: A <a@b>\nDate:   today\n\nRelease\n\ncommit 6bf2b19e0c\nAuthor: A <a@b>\n\n    x\n\ndiff --git a/x b/x\n",
                lang("Diff"),
            ),
            (
                "diff -c",
                "*** a.txt\t2026-11-19\n--- b.txt\t2026-11-19\n***************\n*** 1 ****\n! a\n--- 1 ----\n! b\n",
                lang("Diff"),
            ),
            // FEAT-026: blame's lines, their text in its file's language; markdown's is plain
            (
                "git blame",
                "34ff1b5 (A Name 2026-10-15 19:25:17 +0200  1) # ada\n34ff1b5 (A Name 2026-10-15 19:25:17 +0200  2) \n^675afe5 (A Name 2026-10-15 19:52:14 +0200  3) - [x](y)\n",
                blamed(None),
            ),
            (
                "git blame -s -f",
                "34ff1b5 README.md  1) # ada\n675afe5 README.md  2) ## heading\n",
                blamed(Some(Lang::Markdown)),
            ),
            (
                "git blame -s, numbers of one digit",
                "7401e68 3) use std::io;\n7401e68 4) \n",
                blamed(None),
            ),
            (
                "git blame of rust, by its text",
                "7401e68 (A Name 2026-11-13 16:17:54 +0100 1) use std::io;\n7401e68 (A Name 2026-11-13 16:17:54 +0100 2) \n7401e68 (A Name 2026-11-13 16:17:54 +0100 3) pub fn main() {\n7401e68 (A Name 2026-11-13 16:17:54 +0100 4)     let x: u32 = 1;\n7401e68 (A Name 2026-11-13 16:17:54 +0100 5) }\n",
                blamed(Some(Lang::Rust)),
            ),
            (
                "git blame -f, by the path shown most",
                "7401e68 a.py  (A 2026-11-13 16:17:54 +0100 1) x = 1\n7401e68 b.rs  (A 2026-11-13 16:17:54 +0100 2) y = 2\n7401e68 a.py  (A 2026-11-13 16:17:54 +0100 3) z = 3\n",
                blamed(Some(Lang::Python)),
            ),
            (
                "git annotate",
                "7401e68\t(A Name\t2026-11-13 16:17:54 +0100\t1)#!/bin/bash\n7401e68\t(A Name\t2026-11-13 16:17:54 +0100\t2)echo hi\n",
                blamed(Some(Lang::Bash)),
            ),
            (
                "an uncommitted line, its author in parentheses",
                "0000000 (External file (--contents) 2026-11-20 23:00:17 +0100 1) x\n",
                blamed(None),
            ),
            (
                "git log --format=%B",
                "feat: keep piped text's colors\n\n- a diff ada colors itself\n- a word diff keeps git's\n\nfix(diff): one more\n\n- with a list\n- of two\n",
                plain(),
            ),
            (
                "messages with a trailer",
                "Fix the pager\n\n- first\n- second\n\nSigned-off-by: A Name <a@b.c>\n",
                plain(),
            ),
            (
                "a note quoting a commit",
                "fix: the pager\n\nSee [the lead](ada.md).\n\n- one\n- two\n",
                Some(FileType::Markdown),
            ),
            (
                "json",
                "{\n  \"name\": \"ada\",\n  \"tags\": [1, -2.5e3, true, null]\n}\n",
                lang("JSON"),
            ),
            ("json array", "[{\"a\": 1}, {\"a\": 2}]", lang("JSON")),
            (
                "json lines",
                "{\"level\":\"info\",\"msg\":\"up\"}\n{\"level\":\"warn\",\"msg\":\"slow\"}\n",
                lang("JSON"),
            ),
            (
                "json, cut",
                "{\"a\": [1, 2, {\"b\": \"unfinish",
                lang("JSON"),
            ),
            (
                "a link isn't json",
                "[ada](https://example.com) is a viewer\n",
                Some(FileType::Markdown),
            ),
            (
                "a footnote isn't json",
                "[1] Knuth, 1984\n[2] Gruber, 2004\n",
                None,
            ),
            ("a template isn't json", "{{ range .Items }}\n", None),
            (
                "kubectl yaml",
                "apiVersion: v1\nkind: Pod\nmetadata:\n  name: ada\n  labels:\n    app: ada\nspec:\n  containers:\n  - name: ada\n    image: ada:1\n",
                lang("YAML"),
            ),
            (
                "yaml documents",
                "---\nkind: A\n---\nkind: B\n",
                lang("YAML"),
            ),
            (
                "yaml with a comment",
                "# CI\non: push\njobs:\n  test:\n    runs-on: ubuntu\n",
                lang("YAML"),
            ),
            (
                "front matter",
                "---\ntitle: Ada\ntags: [cat]\n---\n\nAda is a cat.\n",
                Some(FileType::Markdown),
            ),
            (
                "toml front matter",
                "+++\ntitle = \"Ada\"\n+++\nAda is a cat.\n",
                Some(FileType::Markdown),
            ),
            (
                "toml",
                "# the manifest\n[package]\nname = \"ada-md\"\nversion = \"0.1.0\"\n\n[dependencies]\nregex = \"1\"\nfeatures = [\n  \"std\",\n]\n",
                lang("TOML"),
            ),
            ("env", "HOME=/home/ada\nEDITOR=nvim\n", lang("DotENV")),
            (
                "journalctl",
                "Oct 18 09:12:01 birb systemd[1]: Started ada.service.\nOct 18 09:12:02 birb ada[812]: listening\n",
                log,
            ),
            (
                "tracing",
                "2026-10-18T09:12:01.123Z  INFO ada: up\n2026-10-18T09:12:02.456Z  WARN ada: slow [see](x)\n  at frame 1\n",
                log,
            ),
            (
                "levels",
                "INFO starting\nWARN no config\nERROR gave up\n",
                log,
            ),
            (
                "mvn test compile",
                "[INFO] Scanning for projects...\n[INFO] \n[INFO] --------------< magnetar:ada >--------------\n[INFO] Building ada 1.0-SNAPSHOT\n[WARNING] /src/A.java:[12,5] deprecated\n[ERROR] Tests run: 3, Failures: 1, Errors: 0, Skipped: 0\n[INFO] BUILD FAILURE\n",
                log,
            ),
            (
                "readme",
                "# ada\n\nA terminal markdown viewer.\n",
                Some(FileType::Markdown),
            ),
            (
                "note",
                "Feeding\n=======\n\nAda eats at 7, 12 and 19.\n",
                Some(FileType::Markdown),
            ),
            (
                "list",
                "- kibble\n- water\n- the vet on Monday\n",
                Some(FileType::Markdown),
            ),
            (
                "table",
                "| meal | at |\n|---|---|\n| one | 7 |\n",
                Some(FileType::Markdown),
            ),
            (
                "fence",
                "Run it:\n```sh\nada -\n```\n",
                Some(FileType::Markdown),
            ),
            ("prose", "Ada is a cat.\nShe eats a lot.\n", None),
            (
                "cargo",
                "error[E0425]: cannot find value `x` in this scope\n --> src/main.rs:2:5\n  |\n2 |     x\n  |     ^ not found\n",
                None,
            ),
            ("git branch", "* main\n  image-previewer\n", None),
            (
                "crontab",
                "# m h dom mon dow command\n0 5 * * 1 tar -zcf /var/backups/home.tgz /home/\n",
                lang("Crontab"),
            ),
            (
                "ls -l",
                "total 8\n-rw-r--r-- 1 ada ada 12 Oct 18 09:12 a.md\n",
                None,
            ),
        ];
        let wrong: Vec<_> = cases
            .iter()
            .filter(|(_, text, want)| sniff(text) != *want)
            .map(|(name, text, want)| format!("{name}: {:?}, not {want:?}", sniff(text)))
            .collect();
        assert!(wrong.is_empty(), "{wrong:#?}");
    }

    /// FEAT-020: a language of each family by its lines, and the misreadings the census showed
    /// (`examples/sniff_census.rs` measures them on the corpora). Not under Miri, as `samples`.
    #[test]
    #[cfg_attr(miri, ignore)]
    fn languages_by_their_lines() {
        let md = Some(FileType::Markdown);
        let cases: &[(&str, &str, Option<FileType>)] = &[
            (
                "rust",
                "use std::fs;\n\npub fn read(p: &str) -> Result<String, Error> {\n    let mut s = String::new();\n    Ok(s)\n}\n",
                lang("Rust"),
            ),
            (
                "go",
                "package main\n\nimport \"fmt\"\n\nfunc main() {\n\tx := 1\n\tfmt.Println(x)\n}\n",
                lang("Go"),
            ),
            (
                "python",
                "import os\n\nclass A:\n    def f(self, x):\n        return None\n",
                lang("Python"),
            ),
            (
                "c",
                "#include <stdio.h>\n\nint main(void) {\n    printf(\"hi\\n\");\n    return 0;\n}\n",
                lang("C"),
            ),
            (
                "c++",
                "#include <vector>\n\nint main() {\n    std::vector<int> v;\n    return 0;\n}\n",
                lang("C++"),
            ),
            (
                "objective-c, a message named class",
                "#import \"A.h\"\n\n@implementation A\n- (id)f { return [NSString class]; }\n@end\n",
                lang("Objective-C"),
            ),
            (
                "java",
                "package a.b;\n\nimport java.util.List;\n\npublic class A {\n    @Override\n    public String toString() { return \"\"; }\n}\n",
                lang("Java"),
            ),
            (
                "kotlin",
                "package a.b\n\nimport kotlin.math.max\n\nfun main() {\n    val x = listOf(1)\n}\n",
                lang("Kotlin"),
            ),
            (
                "gradle",
                "plugins {\n    id 'java'\n}\n\ndependencies {\n    implementation 'a:b:1'\n}\n",
                lang("Groovy"),
            ),
            (
                "groovy shebang",
                "#!/usr/bin/env groovy\nprintln 'hi'\n",
                lang("Groovy"),
            ),
            // X-239
            (
                "bats shebang",
                "#!/usr/bin/env bats\n@test \"a\" {\n  true\n}\n",
                lang("Bourne Again Shell (bash)"),
            ),
            (
                "openrc shebang",
                "#!/sbin/openrc-run\ncommand=/usr/bin/a\n",
                lang("Bourne Again Shell (bash)"),
            ),
            (
                "pypy shebang",
                "#!/usr/bin/env pypy3\nprint(1)\n",
                lang("Python"),
            ),
            (
                "java shebang",
                "#!/usr/bin/java --source 21\nvoid main() {}\n",
                lang("Java"),
            ),
            (
                "cargo shebang",
                "#!/usr/bin/env -S cargo +nightly -Zscript\nfn main() {}\n",
                lang("Rust"),
            ),
            (
                "scala",
                "package a.b\n\nimport scala.collection.mutable\n\nobject A {\n  def f(x: Int): Int = x + 1\n}\n",
                lang("Scala"),
            ),
            (
                "swift",
                "import Foundation\n\nstruct A: Codable {\n    let name: String\n    func f() -> Int { 1 }\n}\n",
                lang("Swift"),
            ),
            (
                "javascript",
                "const fs = require('fs');\n\nfunction read(p) {\n  return fs.readFileSync(p);\n}\nmodule.exports = { read };\n",
                lang("JavaScript (Babel)"),
            ),
            (
                "typescript",
                "import { a } from './a';\n\nexport interface B {\n  name: string;\n}\nexport const c = (x: number): void => {};\n",
                lang("TypeScript"),
            ),
            (
                "css",
                ".a {\n  color: red;\n  margin-top: 4px;\n}\n\nbody {\n  font-size: 12px;\n}\n",
                lang("CSS"),
            ),
            (
                "scss",
                "$c: red;\n\n.a {\n  color: $c;\n  @include b;\n}\n",
                lang("SCSS"),
            ),
            (
                "sql",
                "CREATE TABLE a (\n  id INTEGER PRIMARY KEY,\n  name VARCHAR(20) NOT NULL\n);\n",
                lang("SQL"),
            ),
            (
                "lua's --- comments aren't yaml nor a diff",
                "--- the module\n-- @module a\nlocal M = {}\n\nlocal function f(x)\n  if x ~= nil then\n    return x\n  end\nend\n\nreturn M\n",
                lang("Lua"),
            ),
            (
                "terraform",
                "resource \"aws_s3_bucket\" \"a\" {\n  bucket = \"b\"\n}\n",
                lang("Terraform"),
            ),
            (
                "racket",
                "#lang racket/base\n(define (f x) x)\n",
                lang("Racket"),
            ),
            (
                "elixir",
                "defmodule A do\n  def f(x), do: x\nend\n",
                lang("Elixir"),
            ),
            (
                "haskell",
                "module Main where\n\nimport qualified Data.Map as M\n\nmain :: IO ()\nmain = pure ()\n",
                lang("Haskell"),
            ),
            (
                "known_hosts",
                "github.com ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIOMqqnkVzrm0SdG6UOoqKLsabgH5C9okWi0dh2l9GKJl\n",
                lang("Known Hosts"),
            ),
            (
                "pkg-config",
                "prefix=/usr\nlibdir=${prefix}/lib\n\nName: a\nDescription: b\nVersion: 1.0\nLibs: -L${libdir} -la\n",
                lang("pkg-config"),
            ),
            (
                "ssh config",
                "Host a\n    HostName a.example\n    User ada\n    IdentityFile ~/.ssh/id\n",
                lang("SSH Config"),
            ),
            (
                "ini",
                "; settings\n[core]\nname = ada\npath = /usr/bin\n",
                lang("INI"),
            ),
            (
                "a gitconfig without its name",
                "[user]\n\tname = Ada\n\temail = ada@example.com\n[alias]\n\tco = checkout\n",
                lang("Git Config"),
            ),
            (
                "the XDG config, headers TOML's shape refuses",
                "[user]\n\tname = Ada\n[includeIf \"gitdir:~/work/\"]\n\tpath = ~/.gitconfig-work\n[url \"git@github.com:\"]\n\tinsteadOf = https://github.com/\n[credential \"https://github.com\"]\n\thelper =\n\thelper = !gh auth git-credential\n",
                lang("Git Config"),
            ),
            (
                "a gitconfig of bare keys and a continued alias",
                "[user]\nname = Ada\n[core]\nquotepath\n[alias]\nlg = !git log \\\n--graph\n",
                lang("Git Config"),
            ),
            (
                "a repository's config after its first line",
                "# local\n[core]\n\tbare = false\n[remote \"origin\"]\n\turl = https://example.com/x.git\n",
                lang("Git Config"),
            ),
            (
                "a gitconfig after a byte-order mark",
                "\u{feff}[user]\n\tname = Ada\n[alias]\n\tco = checkout\n",
                lang("Git Config"),
            ),
            // X-179: INI and TOML once taken for git's
            (
                "toml's sections, one of git's names twice",
                "[log]\nlevel = \"info\"\n[log.console]\nenabled = true\n",
                lang("TOML"),
            ),
            (
                "an ini's quoted subsection of no git section",
                "[database \"main\"]\nhost = localhost\nport = 5432\n",
                lang("INI"),
            ),
            (
                "toml of git's section names and toml's keys",
                "[http]\nlisten_addr = \"0.0.0.0\"\nport = 8080\n[status]\nshow_untracked = true\n",
                lang("TOML"),
            ),
            (
                "a cargo config's array",
                "[alias]\nb = \"build\"\n[http]\nproxy = \"host:3128\"\n[build]\nrustflags = [\"-C\", \"target-cpu=native\"]\n",
                lang("TOML"),
            ),
            (
                "gitignore",
                "# build output\ntarget/\n*.o\n/dist\n",
                lang("Git Ignore"),
            ),
            (
                "a crontab's commented header",
                "# Edit this file to introduce tasks to be run by cron.\n# m h  dom mon dow   command\n",
                lang("Crontab"),
            ),
            (
                "readme with a code fence",
                "Some notes.\n\n```python\nimport os\ndef f():\n    pass\n```\n",
                md,
            ),
            (
                "a man page's -f isn't powershell",
                "grep [OPTION]... -f PATTERN_FILE [FILE]...\n    Select only those lines containing matches.\n",
                None,
            ),
            (
                "irc nicks aren't jsx",
                "<Meuuh> intf: added --vout\n<Sam> ok\n<Meuuh> thanks\n",
                None,
            ),
        ];
        let wrong: Vec<_> = cases
            .iter()
            .filter(|(_, text, want)| sniff(text) != *want)
            .map(|(name, text, want)| format!("{name}: {:?}, not {want:?}", sniff(text)))
            .collect();
        assert!(wrong.is_empty(), "{wrong:#?}");
    }

    /// HL-023: what the sniffer took for something else on stdin, each beside what it is.
    #[test]
    #[cfg_attr(miri, ignore)]
    fn not_what_it_starts_like() {
        let md = Some(FileType::Markdown);
        let docker = lang("Dockerfile");
        let yaml = lang("YAML");
        let json = lang("JSON");
        let bash = lang("Bourne Again Shell (bash)");
        let cases: &[(&str, &str, Option<FileType>)] = &[
            // a lone `# comment` between blank lines is a heading only with a second sign
            (
                "limits.conf",
                "# See limits.conf(5)\n\n* soft nofile 1024\n",
                None,
            ),
            (
                "services",
                "# Network services\n\ntcpmux            1/tcp\ntcpmux            1/udp\n",
                None,
            ),
            (
                "tmux.conf",
                "# Prefix\n\nset -g prefix C-a\nunbind C-b\n\n# Panes\n\nbind | split-window -h\n",
                None,
            ),
            ("a title alone", "# Notes\n", md),
            ("a title and a list", "# Notes\n\n- kibble\n", md),
            ("a title and a quote", "# RFC 7519\n\n> a standard\n", md),
            ("a title and a heading", "# Notes\n\n## Food\n", md),
            ("a title and a sentence", "# Ada\n\nA viewer.\n", md),
            (
                "a title and a long lower-case line",
                "# num\n\n`num` is a crate to convert between integer types\n",
                md,
            ),
            ("a title and Chinese", "# 笔记\n\n这是一个终端查看器\n", md),
            // prose, mail and SQL that start as a Dockerfile's first line does
            (
                "From the beginning",
                "From the beginning, it was small.\n\n## Usage\n\nRun it.\n",
                md,
            ),
            ("arg", "Arg parsing is hard.\nUse a crate.\n", None),
            (
                "mbox",
                "From alice@example.com Mon Sep 17 00:00:00 2001\nFrom: Alice <a@b.c>\nSubject: Lunch\n\nHi\n",
                None,
            ),
            ("sql's from", "FROM users u JOIN x\nWHERE id = 1\n", None),
            ("from alone", "FROM rust:1.95\n", docker),
            (
                "from and run",
                "FROM rust:1.95 AS b\n\nRUN cargo build\n",
                docker,
            ),
            (
                "arg, then from",
                "ARG VERSION=1\nFROM --platform=linux/amd64 rust:$VERSION\n",
                docker,
            ),
            ("lower-case", "from alpine\nrun apk add x\n", docker),
            ("textile", "The textile industry is old.\nIt is.\n", None),
            // paths that name `lib.rs`
            (
                "git ls-files",
                "src/lib.rs\nsrc/main.rs\na/src/lib.rs\n",
                None,
            ),
            ("tree", ".\n├── lib.rs\n└── a\n    └── lib.rs\n", None),
            (
                "nix",
                "{ pkgs, lib, ... }:\n{\n  x = lib.mkForce [ pkgs.git ];\n}\n",
                lang("Nix"),
            ),
            // keys that aren't YAML's
            ("a note's list", "Features:\n\n- fast\n- small\n", md),
            ("yaml's list", "features:\n\n- fast\n- small\n", yaml),
            ("yaml's capitals", "Resources:\n  A:\n    Type: B\n", yaml),
            (
                "help output",
                "Usage: foo [OPTIONS]\n\nOptions:\n  -h, --help  Print help\n",
                plain(),
            ),
            (
                "free -h",
                "        total   used\nMem:     31Gi   10Gi\nSwap:     8Gi     0B\n",
                plain(),
            ),
            (
                "ip addr",
                "1: lo: <LOOPBACK,UP> mtu 65536\n    link/loopback 00:00\n2: eth0: <UP> mtu 1500\n    link/ether 00:01\n",
                plain(),
            ),
            ("a rule of make's", "all: a.o\n\tgcc -o a a.o\n", plain()),
            // JSON with comments, and with a comma after the last value
            (
                "tsconfig",
                "// base\n{\n  /* strict */\n  \"a\": true, // yes\n  \"b\": [1, 2,],\n}\n",
                json,
            ),
            ("comments alone", "// a\n/* b */\n", None),
            ("a comment cut", "{\"a\": 1 /* unfinish", json),
            // zsh's completions
            ("compdef", "#compdef git\n\n_arguments -s\n", bash),
            ("autoload", "#autoload\n\nlocal x\n", bash),
            // a note that quotes a line starting "data "
            (
                "a quote",
                "# Notes\n\nThe paper says:\n\n> We found that the\n> data shows a trend\n> instance of failure\n",
                md,
            ),
            (
                "bird tracks",
                "Some text.\n\n> data Tree = Leaf\n> instance Show Tree\n",
                lang("Literate Haskell"),
            ),
            (
                "d-bus",
                "<!-- a policy -->\n\n<!DOCTYPE busconfig PUBLIC\n \"x\">\n<busconfig>\n</busconfig>\n",
                lang("XML"),
            ),
        ];
        let wrong: Vec<_> = cases
            .iter()
            .filter(|(_, text, want)| sniff(text) != *want)
            .map(|(name, text, want)| format!("{name}: {:?}, not {want:?}", sniff(text)))
            .collect();
        assert!(wrong.is_empty(), "{wrong:#?}");
    }

    /// PGR-002: a commit whose diff is past the sample, after a long message: looked on for,
    /// as far as the next commit's header.
    #[test]
    fn a_patch_past_the_sample() {
        let message = "    A long line of the message, wrapped as git log indents it.\n";
        let mut text = String::from("commit 6bf2b19e0c\nAuthor: A <a@b>\n\n    feat: x\n\n");
        text.push_str(&message.repeat(SAMPLE / message.len() + 1));
        let log =
            format!("{text}\ncommit 89abcdef01\nAuthor: A <a@b>\n\n    y\n\ndiff --git a/x b/x\n");
        assert_ne!(sniff(&log), lang("Diff"));
        text.push_str("\ndiff --git a/x b/x\n--- a/x\n+++ b/x\n@@ -1 +1 @@\n-a\n+b\n");
        assert_eq!(sniff(&text), lang("Diff"));
    }

    #[test]
    fn only_the_sample_is_read() {
        let mut text = "# ada\n\nA viewer.\n".to_owned();
        let head = sample(&text).len();
        assert_eq!(head, text.len());
        text = "x".repeat(SAMPLE - 2) + "\nyy\n";
        assert_eq!(sample(&text), "x".repeat(SAMPLE - 2));
        // a multi-byte character across the cut, and no newline before it
        text = "x".repeat(SAMPLE - 1) + "é tail";
        assert_eq!(sample(&text), "x".repeat(SAMPLE - 1));
    }

    /// Where [`sniff_colored`] and [`sniff`] part on `text`: `None` when colored text is typed
    /// the same by both, a diff, a man page and a sure note as `sniff` gives them, any other type
    /// as `None` or as `sniff` gives it.
    fn colored_parts(text: &str) -> Option<(Option<FileType>, Option<FileType>)> {
        let (whole, colored) = (sniff(text), sniff_colored(text));
        let read = matches!(whole, Some(FileType::DIFF | FileType::MANPAGE))
            || whole == Some(FileType::Markdown) && surely_markdown(text);
        let same = colored == whole || !read && colored.is_none();
        (!same).then_some((whole, colored))
    }

    /// PGR-014: colored text is asked only what drops its colors, and answered as the whole
    /// sniff answers.
    #[test]
    fn colored_text_is_asked_what_drops_its_colors() {
        let patch = "commit 0123456789abcdef\nAuthor: A <a@b>\n\n    feat: x\n\n\
                     diff --git a/x b/x\n--- a/x\n+++ b/x\n@@ -1 +1 @@\n-a\n+b\n";
        let unified = "--- a/x\n+++ b/x\n@@ -1,2 +1,2 @@\n ctx\n-a\n+b\n";
        let context = "*** a/x\n--- b/x\n***************\n*** 1 ****\n! a\n--- 1 ----\n! b\n";
        let man = "LS(1)                 User Commands                 LS(1)\n\n\
                   NAME\n       ls - list directory contents\n";
        let front = "---\ntitle: x\n---\n\nSome prose.\n";
        let heading = "# Notes\n\nA paragraph.\n\n- an item\n";
        let link = "See [the docs](https://example.com) for more.\n";
        let ls = "src\nrun.zsh\nREADME.md\nCargo.toml\n";
        let graph = "* abc1234 feat: x\n* def5678 fix: y\n|\\\n| * 0123abc z\n";
        let grep = "src/main.rs:12:fn main() {\nsrc/lib.rs:3:pub mod x;\n";
        let rust = "fn main() {\n    let x = 1;\n    println!(\"{x}\");\n}\n";
        let json = "{\"a\": 1, \"b\": [true, null]}\n";
        let blame = "^0123abcd (A 2026-12-05 12:00:00 +0100 1) # Title\n";
        let html = "<!doctype html>\n<html><body>[a](b)</body></html>\n";
        let all = [
            patch, unified, context, man, front, heading, link, ls, graph, grep, rust, json, blame,
            html,
        ];
        let parts: Vec<_> = all.iter().filter_map(|t| colored_parts(t)).collect();
        assert!(parts.is_empty(), "{parts:?}");
        // the read types, and none of the others
        let diff = Some(FileType::DIFF);
        assert_eq!([patch, unified, context].map(sniff_colored), [diff; 3]);
        assert_eq!(sniff_colored(man), lang("Manpage"));
        let md = Some(FileType::Markdown);
        assert_eq!([front, heading, link].map(sniff_colored), [md; 3]);
        assert_eq!(
            [ls, graph, grep, rust, json, blame].map(sniff_colored),
            [None; 6]
        );
        // a sure sign on a page that isn't a note: sniffed whole, as the page it is
        assert_eq!(sniff_colored(html), lang("HTML"));
    }

    /// [`colored_text_is_asked_what_drops_its_colors`] over a corpus, the manifest
    /// `ADA_SNIFF_CORPUS` names (one path a line, `bench/sniff/corpus.zsh`'s): every file read as
    /// the text colored stdin shows.
    #[test]
    #[ignore = "needs a corpus: ADA_SNIFF_CORPUS=FILE"]
    fn colored_text_over_a_corpus() {
        let manifest = std::env::var("ADA_SNIFF_CORPUS").expect("ADA_SNIFF_CORPUS");
        let list = std::fs::read_to_string(manifest).unwrap();
        let paths: Vec<&str> = list
            .lines()
            .map(|l| l.rsplit('\t').next().unwrap_or(l))
            .collect();
        let chunk = paths.len().div_ceil(32).max(1);
        let (read, parts) = std::thread::scope(|s| {
            let jobs: Vec<_> = paths
                .chunks(chunk)
                .map(|paths| {
                    s.spawn(move || {
                        let mut read = 0;
                        let mut parts = Vec::new();
                        for path in paths {
                            let Ok(bytes) = std::fs::read(path) else {
                                continue;
                            };
                            let text = String::from_utf8_lossy(&bytes);
                            read += 1;
                            if let Some(p) = colored_parts(&text) {
                                parts.push((path.to_string(), p));
                            }
                        }
                        (read, parts)
                    })
                })
                .collect();
            jobs.into_iter().map(|j| j.join().unwrap()).fold(
                (0, Vec::new()),
                |(n, mut all), (m, p)| {
                    all.extend(p);
                    (n + m, all)
                },
            )
        });
        eprintln!("{read} files read, {} parted", parts.len());
        assert!(read > 0);
        assert!(parts.is_empty(), "{parts:#?}");
    }
}
