//! A source file's definitions (FEAT-034): its types, functions and fields, what `o` lists in
//! place of headings, as a man page's sections are listed ([`super::manpage`]). They are the
//! names ada-parse's lexers already mark as a definition's (`entity.name.*`, and the field
//! declarations a few mark; Dart's and Swift's in scopes of ada's own), read by an allowlist of
//! scope families: calls and member accesses carry none of them. Each has the line the comment
//! above it starts on, for the jump to show (FEAT-036).
//!
//! The file is lexed again, on the run API with rules of its own (a rule a definition's kind, one
//! for comments, none for the rest): [`ada_parse::lex`] would link every scanner's span copy
//! into ada beside the run copy the highlighter uses (X-072).

use ada_parse::{Lang, Rule, Rules, Run, State};

/// What a definition defines.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u16)]
pub enum Kind {
    Module,
    Class,
    Struct,
    Enum,
    Trait,
    Interface,
    Union,
    Impl,
    Type,
    Function,
    Macro,
    Field,
    /// A field that a parameter of the constructor declares (PHP's `private int $x`): listed
    /// beside the constructor, not a local under it (X-216).
    Promoted,
    Var,
    /// A request of a `.http` file (X-200).
    Request,
    /// What SQL's `create` names, apart from functions, types and schemas (X-228).
    Table,
    View,
    Index,
}

impl Kind {
    const ALL: [Kind; 18] = [
        Kind::Module,
        Kind::Class,
        Kind::Struct,
        Kind::Enum,
        Kind::Trait,
        Kind::Interface,
        Kind::Union,
        Kind::Impl,
        Kind::Type,
        Kind::Function,
        Kind::Macro,
        Kind::Field,
        Kind::Promoted,
        Kind::Var,
        Kind::Request,
        Kind::Table,
        Kind::View,
        Kind::Index,
    ];

    /// How the outline names it, after the definition's name.
    pub fn label(self) -> &'static str {
        match self {
            Kind::Module => "mod",
            Kind::Class => "class",
            Kind::Struct => "struct",
            Kind::Enum => "enum",
            Kind::Trait => "trait",
            Kind::Interface => "interface",
            Kind::Union => "union",
            Kind::Impl => "impl",
            Kind::Type => "type",
            Kind::Function => "fn",
            Kind::Macro => "macro",
            Kind::Field | Kind::Promoted => "field",
            Kind::Var => "var",
            Kind::Request => "request",
            Kind::Table => "table",
            Kind::View => "view",
            Kind::Index => "index",
        }
    }

    /// A kind the definitions after it on its line nest under.
    fn holds(self) -> bool {
        !matches!(
            self,
            Kind::Function
                | Kind::Macro
                | Kind::Field
                | Kind::Promoted
                | Kind::Var
                | Kind::Request
                | Kind::Table
                | Kind::View
                | Kind::Index
        )
    }

    /// A field or variable: under a function, a local, and not listed.
    fn is_member(self) -> bool {
        matches!(self, Kind::Field | Kind::Var)
    }
}

/// One definition: its name, where it is, and how deep it is nested.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Symbol {
    /// The line (from 1) its name is on.
    pub line: u32,
    /// The line the comment right above it starts on, its attributes or annotations between
    /// them; its own line without one.
    pub doc: u32,
    /// 1 at the top level, one more for each definition it is nested in.
    pub level: u8,
    pub kind: Kind,
    pub name: String,
}

/// Whether `lang` is a language whose definitions `o` lists: not a diff's, whose `o` lists its
/// files, nor a man page's, whose `o` lists its sections.
pub fn lists(lang: Lang) -> bool {
    !matches!(lang, Lang::Diff | Lang::Manpage)
}

/// Whether `lang`'s lexer marks any name as a definition's. A log's, a data format's, most
/// configurations' and an assembly's mark none, so `o` on one lists nothing without lexing it
/// (HL-015).
pub fn names_any(lang: Lang) -> bool {
    !matches!(
        lang,
        Lang::Log
            | Lang::Json
            | Lang::Yaml
            | Lang::Toml
            | Lang::Xml
            | Lang::Css
            | Lang::Ini
            | Lang::Properties
            | Lang::DotEnv
            | Lang::TextProto
            | Lang::Terraform
            | Lang::CMakeCache
            | Lang::Fstab
            | Lang::KnownHosts
            | Lang::GitIgnore
            | Lang::GitAttributes
            | Lang::GitMailmap
            | Lang::GitLink
            | Lang::Diff
    ) && !lang.is_assembly()
}

/// What a scope (under the language's base) says a name defines, if it is a definition's.
fn classify(lang: Lang, scope: &str) -> Option<Kind> {
    // not a definition the outline lists: C's `#define f(x)`, a parameter named as a function,
    // Clojure's `(fn name …)`, a template's tag, Scala's `package`, JSDoc's types, the program a
    // log's line is from, what PHP's `use function … as` names (its `use … as` names an
    // `entity.name.class.alias`, none below)
    const LEFT_OUT: &[&str] = &[
        "entity.name.function.log",
        "entity.name.function.alias",
        "entity.name.function.preprocessor",
        "entity.name.function.prepocessor",
        "entity.name.function.name-of-parameter",
        "entity.name.function.fn",
        "entity.name.function.tagged-template",
        "entity.name.namespace.header",
        "entity.name.type.instance",
    ];
    // a text proto's message has the types of a schema elsewhere (`[type.googleapis.com/a.B]`)
    if lang == Lang::TextProto || LEFT_OUT.iter().any(|f| in_family(scope, f)) {
        return None;
    }
    if lang == Lang::GraphQL {
        // what a schema declares, its operations and fragments (X-209); not a selection's fields
        // nor an enum's values
        return match scope.strip_suffix(".graphql")? {
            "entity.name.type.object" => Some(Kind::Class),
            "entity.name.type.input" => Some(Kind::Struct),
            "entity.name.type.interface" => Some(Kind::Interface),
            "entity.name.type.union" => Some(Kind::Union),
            "entity.name.type.enum" => Some(Kind::Enum),
            "entity.name.type.scalar" => Some(Kind::Type),
            "entity.name.definition" => Some(Kind::Macro),
            "entity.name.query"
            | "entity.name.mutation"
            | "entity.name.subscription"
            | "entity.name.fragment" => Some(Kind::Function),
            "entity.name.field.definition" => Some(Kind::Field),
            _ => None,
        };
    }
    if lang == Lang::Sql {
        // what `create` names has a scope of ada's own beside bat's, which is a function's (X-228)
        return match scope.strip_suffix(".sql")? {
            "entity.type.table" => Some(Kind::Table),
            "entity.type.view" => Some(Kind::View),
            "entity.type.index" => Some(Kind::Index),
            "entity.type.type" => Some(Kind::Type),
            "entity.type.schema" => Some(Kind::Module),
            "entity.name.function" => Some(Kind::Function),
            _ => None,
        };
    }
    if matches!(lang, Lang::Dart | Lang::Swift) {
        // what they declare has a scope of ada's own beside bat's (X-214, X-215): Dart's
        // `entity.name.function` is a call's too
        let (family, _) = scope.rsplit_once('.')?;
        return match family.strip_prefix("entity.type.") {
            Some("class" | "actor") => Some(Kind::Class),
            Some("struct") => Some(Kind::Struct),
            Some("enum") => Some(Kind::Enum),
            Some("mixin") => Some(Kind::Trait),
            Some("protocol") => Some(Kind::Interface),
            Some("extension") => Some(Kind::Impl),
            Some("alias" | "associatedtype") => Some(Kind::Type),
            Some("function") => Some(Kind::Function),
            _ if family == "variable.other.member.declaration" => Some(Kind::Field),
            _ => None,
        };
    }
    if in_family(scope, "entity.name.function") {
        // AWK's calls have the scope too, as in bat (X-243)
        let defined = lang != Lang::Awk || in_family(scope, "entity.name.function.definition");
        return defined.then_some(Kind::Function);
    }
    // the scope as it is, then without its last part, the language's (`entity.name.struct.rust`)
    let family = scope.rsplit_once('.').map_or(scope, |(f, _)| f);
    [scope, family].into_iter().find_map(|s| match s {
        "entity.name.module"
        | "entity.name.namespace"
        | "entity.name.namespace.scoped"
        | "entity.name.type.module" => Some(Kind::Module),
        "entity.name.class" | "entity.name.type.class" => Some(Kind::Class),
        "entity.name.struct" => Some(Kind::Struct),
        "entity.name.enum" | "entity.name.type.enum" => Some(Kind::Enum),
        "entity.name.trait" => Some(Kind::Trait),
        "entity.name.interface" | "entity.name.type.interface" | "entity.name.protocol" => {
            Some(Kind::Interface)
        }
        "entity.name.union" => Some(Kind::Union),
        "entity.name.impl" => Some(Kind::Impl),
        // Zig's error sets the last
        "entity.name.type.alias"
        | "entity.name.type.concept"
        | "entity.name.type.typedef"
        | "entity.name.type.using"
        | "entity.name.error.set" => Some(Kind::Type),
        // a type's name where it's referred to as well in these: TypeScript's `T` in
        // `x: T` (in Vue's, Svelte's and HTTP's scripts too), Terraform's block types (`dynamic`,
        // `content`), Zig's types, Protocol Buffers'
        "entity.name.type"
            if !matches!(
                lang,
                Lang::TypeScript
                    | Lang::TypeScriptReact
                    | Lang::JavaScript
                    | Lang::Terraform
                    | Lang::Zig
                    | Lang::Protobuf
                    | Lang::Vue
                    | Lang::Svelte
                    | Lang::Http
            ) =>
        {
            Some(Kind::Type)
        }
        "entity.name.macro" => Some(Kind::Macro),
        // what `###` titles and `# @name` names
        "entity.name.section" | "entity.name.label" if lang == Lang::Http => Some(Kind::Request),
        // a batch file's labels, what `goto` and `call` go to (X-211)
        "entity.name.label" if lang == Lang::Batch => Some(Kind::Function),
        // Kotlin's `val` and `var`, a class's properties; Lisp's `defvar`
        "entity.name.variable" if lang == Lang::Kotlin => Some(Kind::Field),
        "entity.name.variable" => Some(Kind::Var),
        // a declaration's only in these; PHP's and C's are accesses (`$this->x`, `n.value`)
        "variable.other.member" if matches!(lang, Lang::Rust | Lang::CSharp) => Some(Kind::Field),
        // the field declarations of Go, Java, Python, Zig, Protocol Buffers, TypeScript,
        // JavaScript, C, C++, Scala, PHP and Groovy (a scope of the language's inside some:
        // Java's constants', Python's builtins', TypeScript's property's, C++'s `m_x`, Scala's
        // `val`'s, PHP's variable's)
        "variable.other.member.declaration" => Some(Kind::Field),
        "variable.other.member.declaration.promoted" => Some(Kind::Promoted),
        _ => None,
    })
}

/// `scope` is `family`, or one of its sub-scopes (`family.…`).
fn in_family(scope: &str, family: &str) -> bool {
    scope
        .strip_prefix(family)
        .is_some_and(|rest| rest.is_empty() || rest.starts_with('.'))
}

/// The rule of a comment's lexemes, after the [`Kind`]s'.
const COMMENT: u16 = Kind::ALL.len() as u16;

/// The rule of a text's lexemes, a string's or a heredoc's: its lines are indented as it likes, so
/// none ends a definition ([`Nesting::ends`]).
const QUOTED: u16 = COMMENT + 1;

/// Whether `scopes` are a comment's. A Python docstring's aren't one here: it's below what it
/// documents, so a class's would be taken for its first attribute's.
fn is_comment(lang: Lang, scopes: &[&str]) -> bool {
    let within = |family| scopes.iter().any(|s| in_family(s, family));
    within("comment") && !(lang == Lang::Python && within("comment.block.documentation"))
}

/// Whether `scopes` are a text's in the code: a string's, a heredoc's and its last line's, a
/// Python docstring's, SQL's in another language, and what a PHP file has outside its code (its
/// heredocs' too).
fn is_quoted(lang: Lang, scopes: &[&str]) -> bool {
    let any = |f: fn(&str) -> bool| scopes.iter().any(|s| f(s));
    any(|s| in_family(s, "string") || in_family(s, "comment") || s.contains("heredoc"))
        || lang != Lang::Sql && any(|s| s.ends_with(".sql"))
        || lang == Lang::Php && !scopes.contains(&"source.php")
}

/// What a lexeme of `scopes` defines, if it is a definition's name.
fn defines(lang: Lang, scopes: &[&str]) -> Option<Kind> {
    // TypeScript's calls are a function's name under a call's scope, and what SQL's `drop table`
    // names is one too
    if scopes
        .iter()
        .any(|s| in_family(s, "meta.function-call") || *s == "meta.drop.sql")
    {
        return None;
    }
    scopes.iter().rev().find_map(|s| classify(lang, s))
}

/// A highlighter's rules that give each definition kind's lexemes the [`Kind`]'s number as
/// their rule, a comment's [`COMMENT`], and every other lexeme none.
struct Definitions {
    lang: Lang,
    table: Vec<Rule>,
}

impl Rules for Definitions {
    fn table(&self) -> &[Rule] {
        &self.table
    }

    fn resolve(&mut self, kind: u16) -> Rule {
        let scopes = self.lang.scopes(kind);
        let rule = Rule(match defines(self.lang, &scopes) {
            Some(kind) => kind as u16,
            None if is_comment(self.lang, &scopes) => COMMENT,
            None if is_quoted(self.lang, &scopes) => QUOTED,
            None => Rule::NONE,
        });
        let k = usize::from(kind);
        if k >= self.table.len() {
            self.table.resize(k + 1, Rule(Rule::UNSET));
        }
        self.table[k] = rule;
        rule
    }
}

/// Lines lexed a call, so that the runs held at once stay bounded.
const CHUNK: usize = 4096;

/// Every definition in `text`, in `lang`, in order.
pub fn symbols(lang: Lang, text: &str) -> Vec<Symbol> {
    let mut rules = Definitions {
        lang,
        table: Vec::new(),
    };
    let (mut spans, mut buf) = (Vec::new(), String::new());
    let (mut runs, mut ends) = (Vec::new(), Vec::new());
    let mut state = State::default();
    let mut nest = Nesting::new(lang);
    let mut above = Above::default();
    let mut out = Vec::new();
    let (mut rest, mut line_no) = (text, 0u32);
    loop {
        runs.clear();
        ends.clear();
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
        let mut lines = rest.split('\n');
        let mut from = 0;
        for &end in &ends {
            let line = lines.next().unwrap_or_default();
            let line = line.strip_suffix('\r').unwrap_or(line);
            line_no = line_no.saturating_add(1);
            let end = end as usize;
            let runs = &mut runs[from..end];
            if typescript(lang) {
                drop_decorators(line, runs);
            }
            let doc = above.start.unwrap_or(line_no);
            nest.line(line, (line_no, doc), runs, &mut out);
            above.line(lang, line, line_no, runs);
            from = end;
        }
        match next {
            Some(at) if at > 0 && at <= rest.len() => rest = &rest[at..],
            _ => break,
        }
    }
    out
}

/// The comment right above the next line, as the lines go by: one starting on the line after a
/// blank line, or after code, is another.
#[derive(Default)]
struct Above {
    /// The line it starts on.
    start: Option<u32>,
    /// What ends the block comment the lines are in: until then blank lines are its own.
    until: Option<&'static str>,
    /// The brackets the annotation under it has open, over the lines it spans.
    depth: usize,
}

impl Above {
    fn line(&mut self, lang: Lang, line: &str, line_no: u32, runs: &[Run]) {
        let text = line.trim();
        if runs.iter().any(|r| r.rule.0 < COMMENT) {
            *self = Above::default();
        } else if only_comment(line, runs) {
            if self.depth > 0 {
                return;
            }
            self.start.get_or_insert(line_no);
            self.until = match self.until {
                Some(end) => (!text.contains(end)).then_some(end),
                None => block_end(text),
            };
        } else if self.until.is_some() && text.is_empty() {
            // a blank line in a block comment
        } else if self.start.is_some() && (self.depth > 0 || heads(lang, text)) {
            self.until = None;
            self.depth = open_brackets(self.depth, line, runs);
        } else {
            *self = Above::default();
        }
    }
}

/// Whether `lang`'s code is on TypeScript's lexer, Vue's and Svelte's in their scripts.
fn typescript(lang: Lang) -> bool {
    matches!(
        lang,
        Lang::TypeScript | Lang::TypeScriptReact | Lang::Vue | Lang::Svelte
    )
}

/// Give a decorator's name no rule: TypeScript's lexer marks the one in `@Component(…)` as a
/// function's, as a definition's is.
fn drop_decorators(line: &str, runs: &mut [Run]) {
    let mut start = 0;
    for run in runs {
        if run.rule.0 == Kind::Function as u16 {
            let before = line.get(..start).unwrap_or_default();
            let path = |c: char| c.is_alphanumeric() || matches!(c, '_' | '$' | '.');
            if before.trim_end_matches(path).ends_with('@') {
                run.rule = Rule(Rule::NONE);
            }
        }
        start = run.end as usize;
    }
}

/// Each run's text and whether it's a comment's, then the rest of the line.
fn pieces<'a>(line: &'a str, runs: &'a [Run]) -> impl Iterator<Item = (&'a [u8], bool)> {
    let bytes = line.as_bytes();
    let mut start = 0;
    let rest = Run {
        end: u32::MAX,
        rule: Rule(Rule::NONE),
    };
    runs.iter().copied().chain([rest]).map(move |run| {
        let end = (run.end as usize).clamp(start, bytes.len());
        let piece = &bytes[start..end];
        start = end;
        (piece, run.rule.0 == COMMENT)
    })
}

/// Whether the line holds a comment and nothing else.
fn only_comment(line: &str, runs: &[Run]) -> bool {
    runs.iter().any(|r| r.rule.0 == COMMENT)
        && pieces(line, runs).all(|(piece, comment)| comment || piece.trim_ascii().is_empty())
}

/// What ends the block comment a comment's line starts and leaves open.
fn block_end(text: &str) -> Option<&'static str> {
    const BLOCKS: &[(&str, &str)] = &[
        ("/*", "*/"),
        ("{-", "-}"),
        ("<#", "#>"),
        ("<!--", "-->"),
        ("#|", "|#"),
        ("--[[", "]]"),
        ("#[[", "]]"),
        ("=begin", "=end"),
    ];
    // Elixir's `@doc """`
    if text.starts_with('@') && text.ends_with("\"\"\"") {
        return Some("\"\"\"");
    }
    BLOCKS.iter().find_map(|&(open, end)| {
        let rest = text.strip_prefix(open)?;
        (!rest.contains(end)).then_some(end)
    })
}

/// Whether `text`, a line under a comment, belongs to the definition under it: an attribute or
/// annotation, or what else a language writes on lines of its own there. Read from the text:
/// Kotlin's lexer marks no annotation, and TypeScript's only its `@`.
fn heads(lang: Lang, text: &str) -> bool {
    match lang {
        Lang::Rust | Lang::Php => text.starts_with("#["),
        Lang::CSharp | Lang::PowerShell => text.starts_with('['),
        Lang::Java
        | Lang::Kotlin
        | Lang::Scala
        | Lang::Groovy
        | Lang::Python
        | Lang::TypeScript
        | Lang::TypeScriptReact
        | Lang::JavaScript
        | Lang::Vue
        | Lang::Svelte
        | Lang::Dart
        | Lang::Swift
        | Lang::Elixir => text.starts_with('@'),
        // `template<…>`, `[[nodiscard]]`, `__attribute__`, a return type in GNU's style
        Lang::C | Lang::Cpp | Lang::ObjC | Lang::ObjCpp => {
            !text.is_empty()
                && !text.starts_with('#')
                && !text.ends_with(':')
                && !text.contains([';', '{', '}'])
        }
        // a function's type
        Lang::Haskell | Lang::LiterateHaskell => text.contains("::") || text.starts_with("->"),
        _ => false,
    }
}

/// How many brackets are open after the line, `depth` before it, those in comments and in
/// quotes aside.
fn open_brackets(mut depth: usize, line: &str, runs: &[Run]) -> usize {
    let mut quote = None;
    let mut escaped = false;
    for &b in pieces(line, runs).filter(|p| !p.1).flat_map(|p| p.0) {
        if escaped {
            escaped = false;
            continue;
        }
        match (b, quote) {
            (b'\\', _) => escaped = true,
            (_, Some(q)) if b == q => quote = None,
            (_, Some(_)) => {}
            (b'"' | b'\'' | b'`', None) => quote = Some(b),
            (b'(' | b'[' | b'{', None) => depth += 1,
            (b')' | b']' | b'}', None) => depth = depth.saturating_sub(1),
            _ => {}
        }
    }
    depth
}

/// The definitions a line's runs mark, each with how deep it is nested, by indentation: under
/// those less indented since which no code was at their own indentation or left of it. A later
/// definition ends one so, and so does a line that names none ([`Nesting::ends`]): C's second
/// `typedef struct {`, whose name comes after its fields, Kotlin's `companion object {` (FEAT-038).
struct Nesting {
    lang: Lang,
    /// The definitions still open, by their line's indentation: the outermost first; `None` a
    /// block that isn't one's ([`Nesting::blocks`]).
    open: Vec<(usize, Option<Kind>)>,
    /// Blocks have locals a lexer marks as it does fields: Kotlin's `init { val x }`, Racket's
    /// `(let () (define x …))`. Those under a line that names nothing aren't listed.
    blocks: bool,
    /// The indentation of C++'s `template<…>` header, from its line until the definition it
    /// heads: GNU's style indents the declaration under it, which is no deeper than the header.
    template: Option<usize>,
    /// A field under a field is a value's local, and not listed: Scala's `val a =` with `val b`
    /// in the block under it.
    values: bool,
    /// A field under a field is its declaration's next, beside it: C's `int a,` with `b;` on the
    /// line under it.
    continued: bool,
}

/// Whether a line of `lang`'s that names nothing and starts with `text` goes on with the header of
/// the definition above it, at its indentation: rustfmt's `where`, Java's `implements`, Kotlin's
/// `constructor` under its annotations.
fn runs_on(lang: Lang, text: &str) -> bool {
    let mut words = text.split(|c: char| !c.is_alphanumeric() && c != '_');
    match lang {
        Lang::Kotlin => words.any(|w| matches!(w, "where" | "constructor")),
        Lang::Python | Lang::Ruby | Lang::Elixir => false,
        // a template's `else:` and `endif;`, among its HTML at any indentation
        Lang::Php if text.starts_with("else") || text.starts_with("end") => true,
        _ => words.next().is_some_and(|w| {
            matches!(
                w,
                "where" | "requires" | "extends" | "implements" | "permits" | "throws" | "derives"
            ) || w == "with" && matches!(lang, Lang::Scala | Lang::Dart)
        }),
    }
}

/// Whether the definitions in the block `text` opens, a line that names nothing, are its
/// surroundings', in a language whose blocks have locals ([`Nesting::blocks`]).
fn passes_on(lang: Lang, text: &str) -> bool {
    let mut words = text
        .split(|c: char| c.is_whitespace() || matches!(c, '(' | '[' | '{' | ':'))
        .filter(|w| !w.is_empty());
    match lang {
        Lang::Kotlin => words.any(|w| w == "object"),
        // `private given Ordering[A] with` too
        Lang::Scala => words.any(|w| matches!(w, "given" | "extension" | "package")),
        // `module+`, `begin-for-syntax`, `class*`
        _ => words.next().is_some_and(|w| {
            ["module", "begin", "class"]
                .iter()
                .any(|p| w.starts_with(p))
                || matches!(w, "library" | "define-library")
        }),
    }
}

/// How far `space` indents in `lang`, for files that mix tabs and spaces: a tab to the next eighth
/// column where Emacs wrote many of them (Racket's own sources), else to the fourth. C's have
/// both, and to the eighth lost more of their fields.
fn columns(lang: Lang, space: &str) -> usize {
    let tab = if is_lisp(lang) || lang == Lang::Perl {
        8
    } else {
        4
    };
    space.bytes().fold(0, |n, b| {
        if b == b'\t' {
            (n / tab + 1) * tab
        } else {
            n + 1
        }
    })
}

fn is_lisp(lang: Lang) -> bool {
    matches!(
        lang,
        Lang::Lisp | Lang::EmacsLisp | Lang::Scheme | Lang::Clojure | Lang::Racket
    )
}

impl Nesting {
    fn new(lang: Lang) -> Self {
        Nesting {
            lang,
            open: Vec::new(),
            template: None,
            values: lang == Lang::Scala,
            continued: matches!(
                lang,
                Lang::C | Lang::Cpp | Lang::ObjC | Lang::ObjCpp | Lang::Dart
            ),
            blocks: matches!(
                lang,
                Lang::Kotlin | Lang::Scala | Lang::Racket | Lang::Scheme
            ),
        }
    }

    /// Close the definitions and blocks at `indent` and deeper, for a line there: a definition's,
    /// or, where it isn't `named`, other code. A namespace holds the code at its own indentation.
    fn close(&mut self, indent: usize, named: bool) {
        let flat = matches!(
            self.lang,
            Lang::C | Lang::Cpp | Lang::ObjC | Lang::ObjCpp | Lang::CSharp | Lang::Php
        );
        while self.open.last().is_some_and(|&(i, kind)| {
            i > indent || i == indent && (named || !flat || kind != Some(Kind::Module))
        }) {
            self.open.pop();
        }
    }

    /// Whether `text`, a line that names nothing, is code that ends the definitions at its
    /// indentation and deeper. Not a bracket's nor an operator's, which goes on with what's above
    /// it, a preprocessor's, an annotation's, a label's (C++'s `public:`), nor a text's.
    fn ends(&self, text: &str, quoted: bool) -> bool {
        // a `$` starts a value in a heredoc's line too, and its scopes don't say which
        let shell = matches!(
            self.lang,
            Lang::Php | Lang::Perl | Lang::Bash | Lang::PowerShell
        );
        let code = |c: char| match c {
            '$' => !shell,
            '(' | '[' => is_lisp(self.lang),
            _ => c.is_alphanumeric() || c == '_',
        };
        let label = || {
            !matches!(self.lang, Lang::Python | Lang::Scala)
                && text.trim_end().strip_suffix(':').is_some_and(|t| {
                    t.bytes()
                        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b' '))
                })
        };
        !quoted && text.starts_with(code) && !label() && !runs_on(self.lang, text)
    }

    /// `at` is the line's number and its definitions' [`Symbol::doc`].
    fn line(&mut self, line: &str, at: (u32, u32), runs: &[Run], out: &mut Vec<Symbol>) {
        let mut names: Vec<(Kind, usize, usize)> = Vec::new();
        let mut start = 0;
        for run in runs {
            let end = (run.end as usize).min(line.len());
            if let Some(&kind) = Kind::ALL.get(usize::from(run.rule.0)) {
                match names.last_mut() {
                    // one name the line split: `App.Foo`, `Foo::Bar`, `App\Models`
                    Some((k, _, e))
                        if *k == kind
                            && line.get(*e..start).is_some_and(|gap| {
                                gap.bytes().all(|b| matches!(b, b'.' | b':' | b'\\'))
                            }) =>
                    {
                        *e = end;
                    }
                    _ => names.push((kind, start, end)),
                }
            }
            start = end;
        }
        let text = line.trim_start();
        let space = line.len() - text.len();
        let mut indent = columns(self.lang, &line[..space]);
        // a header's next definition takes it; a statement's end drops it
        let open = names.is_empty() && !text.contains([';', '{', '}']);
        if let Some(header) = self.template.take() {
            if open {
                self.template = Some(header);
            } else if !names.is_empty() {
                indent = indent.min(header);
            }
        }
        if open && text.starts_with("template") {
            self.template = Some(indent);
        }
        let closes = self.open.last().is_some_and(|&(i, _)| i >= indent);
        if names.is_empty() && (closes || self.blocks) {
            let first = runs.iter().find(|r| r.end as usize > space);
            let quoted = first.is_some_and(|r| matches!(r.rule.0, COMMENT | QUOTED));
            if self.ends(text, quoted) {
                self.close(indent, false);
                if self.blocks && !passes_on(self.lang, text) {
                    self.open.push((indent, None));
                }
            }
        }
        let mut first: Option<(u8, Kind)> = None;
        for (kind, s, e) in names {
            let Some(name) = line.get(s..e).map(str::trim).filter(|n| !n.is_empty()) else {
                continue;
            };
            let level = match first {
                None => {
                    self.close(indent, true);
                    let parent = match self.open.last() {
                        Some((_, None | Some(Kind::Function))) if kind.is_member() => continue,
                        Some(&(_, kind)) => kind,
                        None => None,
                    };
                    if kind.is_member() && parent.is_some_and(Kind::is_member) {
                        if self.values {
                            continue;
                        }
                        // a declaration's next name on a line of its own (`int a,\n    b;`)
                        if self.continued {
                            self.open.pop();
                        }
                    }
                    // a parameter's line, under its constructor's: beside it
                    let beside = kind == Kind::Promoted && parent == Some(Kind::Function);
                    let within = self.open.iter().filter(|(_, kind)| kind.is_some()).count();
                    let level = u8::try_from(within + usize::from(!beside)).unwrap_or(u8::MAX);
                    if !beside {
                        self.open.push((indent, Some(kind)));
                    }
                    first = Some((level, kind));
                    level
                }
                // after a definition on its line: under it, if it holds definitions
                Some((level, holder)) => {
                    if kind.is_member() && holder == Kind::Function {
                        continue;
                    }
                    if holder.holds() {
                        level.saturating_add(1)
                    } else {
                        level
                    }
                }
            };
            out.push(Symbol {
                line: at.0,
                doc: at.1,
                level,
                kind,
                name: name.to_owned(),
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn listed(token: &str, text: &str) -> Vec<(u32, u8, &'static str, String)> {
        let lang = Lang::from_token(token).unwrap();
        symbols(lang, text)
            .into_iter()
            .map(|s| (s.line, s.level, s.kind.label(), s.name))
            .collect()
    }

    fn names(token: &str, text: &str) -> Vec<(u8, &'static str, String)> {
        listed(token, text)
            .into_iter()
            .map(|(_, level, kind, name)| (level, kind, name))
            .collect()
    }

    fn own(v: &[(u8, &'static str, &str)]) -> Vec<(u8, &'static str, String)> {
        v.iter().map(|&(l, k, n)| (l, k, n.to_owned())).collect()
    }

    #[test]
    fn rust_types_fields_and_methods() {
        let text = "pub struct Point {\n    pub x: i32,\n    y: i32,\n}\n\n\
                    trait Area {\n    fn area(&self) -> f32;\n}\n\n\
                    impl Area for Point {\n    fn area(&self) -> f32 {\n        let p = Point { x: 1, y: 2 };\n        p.x as f32\n    }\n}\n\n\
                    mod inner {\n    pub enum Shape { Circle, Square }\n}\n\
                    type Alias = Vec<u8>;\nmacro_rules! m { () => {} }\nfn main() {}\n";
        assert_eq!(
            listed("rs", text),
            [
                (1, 1, "struct", "Point".into()),
                (2, 2, "field", "x".into()),
                (3, 2, "field", "y".into()),
                (6, 1, "trait", "Area".into()),
                (7, 2, "fn", "area".into()),
                (10, 1, "impl", "Point".into()),
                (11, 2, "fn", "area".into()),
                (17, 1, "mod", "inner".into()),
                (18, 2, "enum", "Shape".into()),
                (20, 1, "type", "Alias".into()),
                (21, 1, "macro", "m".into()),
                (22, 1, "fn", "main".into()),
            ]
        );
    }

    #[test]
    fn a_definition_on_a_types_line_nests_under_it() {
        assert_eq!(
            names("rs", "struct P { x: i32, y: i32 }\nfn f() {}\n"),
            own(&[
                (1, "struct", "P"),
                (2, "field", "x"),
                (2, "field", "y"),
                (1, "fn", "f"),
            ])
        );
        // a union as a struct, its word a name elsewhere (X-219)
        assert_eq!(
            names("rs", "pub union U { a: u8 }\nfn union() { a.union(b) }\n"),
            own(&[(1, "union", "U"), (2, "field", "a"), (1, "fn", "union")])
        );
    }

    #[test]
    fn locals_under_a_function_are_not_listed() {
        let text = "class A {\n    val p = 1\n    fun f() {\n        val local = 1\n    }\n}\n\
                    fun g() {\n    var other = 2\n}\n";
        assert_eq!(
            names("kt", text),
            own(&[
                (1, "class", "A"),
                (2, "field", "p"),
                (2, "fn", "f"),
                (1, "fn", "g"),
            ])
        );
    }

    #[test]
    fn go_fields_and_methods() {
        let text = "type Point struct {\n\tX int\n\tY int\n}\n\
                    func (p Point) Area() float64 { return 0 }\n\
                    func main() {\n\tp := Point{X: 1}\n\t_ = p.X\n}\n";
        assert_eq!(
            names("go", text),
            own(&[
                (1, "type", "Point"),
                (2, "field", "X"),
                (2, "field", "Y"),
                (1, "fn", "Area"),
                (1, "fn", "main"),
            ])
        );
    }

    #[test]
    fn python_by_indentation() {
        let text = "class Foo(Base):\n    count: int = 0\n    def __init__(self):\n        self.x = 1\n\
                    \n    async def run(self):\n        def inner(): pass\n\ndef top(): pass\n";
        assert_eq!(
            names("py", text),
            own(&[
                (1, "class", "Foo"),
                (2, "field", "count"),
                (2, "fn", "__init__"),
                (2, "fn", "run"),
                (3, "fn", "inner"),
                (1, "fn", "top"),
            ])
        );
    }

    /// TypeScript's `T` is `entity.name.type` where it's declared and where it's used alike.
    #[test]
    fn typescript_leaves_type_references_out() {
        let text = "export class Foo<T> extends Bar {\n  constructor(x: T) { super(); }\n  run(): void {}\n}\n\
                    interface Shape { area(): number }\ntype Alias = string;\nnamespace NS {}\n";
        assert_eq!(
            names("ts", text),
            own(&[
                (1, "class", "Foo"),
                (2, "fn", "run"),
                (1, "interface", "Shape"),
                (2, "fn", "area"),
                (1, "type", "Alias"),
                (1, "mod", "NS"),
            ])
        );
    }

    #[test]
    fn zig_definitions_not_references() {
        let text = "const std = @import(\"std\");\nconst Allocator = std.mem.Allocator;\n\
                    pub const Point = struct {\n    x: f32 = 0,\n    kind: Kind,\n\n    \
                    const Self = @This();\n    pub fn init(a: Allocator) Point {\n        \
                    return Point{ .x = 1, .kind = .red };\n    }\n};\n\
                    const Kind = enum { red, green };\nconst Err = error{Bad};\n\
                    const Id = u32;\nfn main() Err!void {}\n";
        assert_eq!(
            names("zig", text),
            own(&[
                (1, "struct", "Point"),
                (2, "field", "x"),
                (2, "field", "kind"),
                (2, "fn", "init"),
                (1, "enum", "Kind"),
                (2, "field", "red"),
                (2, "field", "green"),
                (1, "type", "Err"),
                (1, "type", "Id"),
                (1, "fn", "main"),
            ])
        );
    }

    /// What a component's script and template define: no call, no type referred to.
    #[test]
    fn components_definitions_not_calls() {
        let ts = "function a(x: T) {\n  b(x);\n}\nconst c = () => d();\n";
        assert_eq!(names("ts", ts), own(&[(1, "fn", "a"), (1, "fn", "c")]));
        let vue = format!(
            "<script setup lang=\"ts\">\n{ts}</script>\n<template>\n  <p @click=\"e(1)\">{{{{ f(g) }}}}</p>\n</template>\n\
             <script>\nfunction h() {{ i() }}\n</script>\n"
        );
        assert_eq!(
            names("vue", &vue),
            own(&[(1, "fn", "a"), (1, "fn", "c"), (1, "fn", "h")])
        );
        let svelte = format!(
            "<script lang=\"ts\">\n{ts}</script>\n{{#snippet row(j: K)}}{{l(j)}}{{/snippet}}\n<p onclick={{() => m()}}>\n"
        );
        assert_eq!(
            names("svelte", &svelte),
            own(&[(1, "fn", "a"), (1, "fn", "c"), (1, "fn", "row")])
        );
    }

    /// What a schema declares, its oneofs among it; the types its fields are of aren't listed,
    /// nor is its package.
    #[test]
    fn protobuf_definitions_not_references() {
        let text = "syntax = \"proto3\";\npackage a.b;\nimport \"c.proto\";\n\
                    message Point {\n  .a.b.Kind kind = 1;\n  oneof value {\n    \
                    string message = 2;\n  }\n  map<string, Point> points = 3;\n}\n\
                    enum Kind {\n  RED = 0;\n}\n\
                    service Points {\n  rpc Get(Point) returns (stream Point);\n}\n";
        assert_eq!(
            names("proto", text),
            own(&[
                (1, "class", "Point"),
                (2, "field", "kind"),
                (2, "union", "value"),
                (3, "field", "message"),
                (2, "field", "points"),
                (1, "enum", "Kind"),
                (1, "interface", "Points"),
                (2, "fn", "Get"),
            ])
        );
    }

    /// A `.http` file's requests by their titles and names, and its variables; none of a script's
    /// calls nor a body's keys.
    #[test]
    fn http_requests_and_variables() {
        let text = "@host = https://x.y\n### Log in\n# @name login\nPOST {{host}}/login\n\n\
                    {\"name\": 1}\n\n> {%\nclient.test(\"b\", function () {});\n%}\n\
                    ### ------\nGET {{host}}/me\n";
        assert_eq!(
            names("http", text),
            own(&[
                (1, "var", "host"),
                (1, "request", "Log in"),
                (1, "request", "login"),
            ])
        );
    }

    /// What a GraphQL document declares (X-209): types, their fields, directives, operations and
    /// fragments; not the fields a selection asks for, the types fields are of, nor enum values.
    #[test]
    fn graphql_definitions_not_references() {
        let text = "type Query {\n  hero(id: ID!): Character\n}\n\
                    interface Character { name: String }\n\
                    input Filter { name: String }\n\
                    enum Episode { JEDI }\n\
                    union Result = Human | Droid\n\
                    scalar Date\n\
                    directive @auth on FIELD\n\
                    query Hero { hero(id: 1) { ...Parts } }\n\
                    fragment Parts on Character { name }\n";
        assert_eq!(
            names("graphql", text),
            own(&[
                (1, "class", "Query"),
                (2, "field", "hero"),
                (1, "interface", "Character"),
                (2, "field", "name"),
                (1, "struct", "Filter"),
                (1, "enum", "Episode"),
                (1, "union", "Result"),
                (1, "type", "Date"),
                (1, "macro", "auth"),
                (1, "fn", "Hero"),
                (1, "fn", "Parts"),
            ])
        );
    }

    /// Fish's functions (X-210), not the commands they call nor a function's options.
    #[test]
    fn fish_functions() {
        let text = "function fish_prompt --description 'the prompt'\n    echo (prompt_pwd)\nend\n\
                    function __done_started -e fish_preexec\n    set -g t (date)\nend\n";
        assert_eq!(
            names("fish", text),
            own(&[(1, "fn", "fish_prompt"), (1, "fn", "__done_started")])
        );
    }

    /// A batch file's labels (X-211), not what `goto` and `call` name nor a `::` comment.
    #[test]
    fn batch_labels() {
        let text = ":: a comment\ncall :sub x\ngoto :eof\n:sub  the subroutine\necho %1\n:end\n";
        assert_eq!(
            names("bat", text),
            own(&[(1, "fn", "sub"), (1, "fn", "end")])
        );
    }

    /// An AWK program's functions (X-243), not its calls, its rules nor its parameters.
    #[test]
    fn awk_functions() {
        let text = "BEGIN { x = max(1, 2) }\n/a/ { print f(x) }\n\
                    function max(a, b,   i) { return a > b ? a : b }\nfunc lib::f(s)\n{\n}\n";
        assert_eq!(
            names("awk", text),
            own(&[(1, "fn", "max"), (1, "fn", "lib::f")])
        );
    }

    /// A jq program's functions (X-244), nested ones too, not its calls, parameters, keys nor the
    /// modules it imports.
    #[test]
    fn jq_functions() {
        let text = "import \"a\" as lib;\ndef max($a; b):\n  def inner: 1;\n  if $a > b then $a \
                    else inner end;\ndef lib::f: \"\\(max(1; 2))\";\n{def: max(1; 2)}\n";
        assert_eq!(
            names("jq", text),
            own(&[(1, "fn", "max"), (2, "fn", "inner"), (1, "fn", "lib::f")])
        );
    }

    #[test]
    fn a_name_split_in_spans_is_one() {
        assert_eq!(
            names("ex", "defmodule App.Foo do\n  def run(x), do: x\nend\n"),
            own(&[(1, "class", "App.Foo"), (2, "fn", "run")])
        );
        assert_eq!(
            names("pl", "package Foo::Bar;\nsub new { }\n"),
            own(&[(1, "mod", "Foo::Bar"), (1, "fn", "new")])
        );
    }

    #[test]
    fn c_leaves_macros_and_accesses_out() {
        let text = "#define MAX(a, b) ((a) > (b) ? (a) : (b))\n\
                    typedef struct node { int value; } node_t;\n\
                    static int add(int a, int b) { return a + b; }\n\
                    int main(void) { node_t n; n.value = add(1, 2); return 0; }\n";
        assert_eq!(
            names("c", text),
            own(&[
                (1, "field", "value"),
                (1, "type", "node_t"),
                (1, "fn", "add"),
                (1, "fn", "main"),
            ])
        );
    }

    /// A struct's fields in C, functions' pointers and bit-fields among them, and a declaration's
    /// next name on a line of its own; not a function's locals (FEAT-035).
    #[test]
    fn c_fields() {
        let text = "struct ops {\n\tint (*open)(struct inode *, struct file *);\n\t\
                    gboolean (*close)(GObject *o);\n\tstruct ops *next;\n\tunsigned a : 1, b : 2;\n\t\
                    int first,\n\t    second;\n\tunion {\n\t\tint i;\n\t} u;\n};\n\
                    int main(void) {\n\tint local;\n\treturn local;\n}\n";
        assert_eq!(
            names("c", text),
            own(&[
                (1, "struct", "ops"),
                (2, "field", "open"),
                (2, "field", "close"),
                (2, "field", "next"),
                (2, "field", "a"),
                (2, "field", "b"),
                (2, "field", "first"),
                (2, "field", "second"),
                (2, "field", "i"),
                (2, "field", "u"),
            ])
            .into_iter()
            .chain(own(&[(1, "fn", "main")]))
            .collect::<Vec<_>>()
        );
    }

    /// Code that names nothing closes the definitions at its indentation: a second and a third
    /// unnamed struct's fields are its own, after a type and after a function (FEAT-038).
    #[test]
    fn unnamed_structs_after_other_definitions() {
        let text = "typedef struct {\n    int a;\n} a_t;\n\ntypedef struct {\n    int b;\n} b_t;\n\n\
                    int f(void)\n{\n    int local;\nout:\n    return local;\n}\n\n\
                    typedef struct\n{\n    int c;\n#ifdef X\n    int d;\n#endif\n} c_t;\n\
                    static struct { int e; } one;\n";
        assert_eq!(
            names("c", text),
            own(&[
                (1, "field", "a"),
                (1, "type", "a_t"),
                (1, "field", "b"),
                (1, "type", "b_t"),
                (1, "fn", "f"),
                (1, "field", "c"),
                (1, "field", "d"),
                (1, "type", "c_t"),
                (1, "field", "e"),
            ])
        );
        let go = "type A struct {\n\tX int\n}\n\nvar b = struct {\n\tY int\n}{1}\n\n\
                  func f() {\n\tt := []struct {\n\t\tz int\n\t}{}\n}\n";
        assert_eq!(
            names("go", go),
            own(&[
                (1, "type", "A"),
                (2, "field", "X"),
                (1, "field", "Y"),
                (1, "fn", "f"),
            ])
        );
    }

    /// What goes on with a definition at its own indentation doesn't close it: a label, a
    /// preprocessor's line, a header's next line, a comment, and the lines of a string and a
    /// heredoc. A C++ namespace holds the code at its indentation.
    #[test]
    fn lines_that_close_no_definition() {
        let cpp = "namespace n {\nNS_BEGIN\n    class A\n    : public B\n    {\n    public:\n    // c\n#if 1\n        \
                   int a;\n#endif\n    };\n}\n";
        assert_eq!(
            names("cpp", cpp),
            own(&[(1, "mod", "n"), (2, "class", "A"), (3, "field", "a")])
        );
        let rust = "impl<T> A<T>\nwhere\n    T: B,\n{\n    fn f() {\n        let s = \"\nx\n\";\n    }\n\n    \
                    fn g() {}\n}\n";
        assert_eq!(
            names("rs", rust),
            own(&[(1, "impl", "A"), (2, "fn", "f"), (2, "fn", "g")])
        );
        let php = "<?php\nclass A\n{\n    function f() {\n        $a = <<<HTML\nplain <b>$b</b>\n$c and\nHTML;\n        \
                   ?>\n<script>\nfoo(1);\n</script>\n<?php\n    }\n    private $p;\n}\n";
        assert_eq!(
            names("php", php),
            own(&[(1, "class", "A"), (2, "fn", "f"), (2, "field", "p")])
        );
        let py = "class A:\n    def f(self):\n        \"\"\"Doc.\n\ntext at the left\n        \"\"\"\n        \
                  q = \"\"\"\nSELECT 1\n\"\"\"\n    x = 1\n";
        assert_eq!(
            names("py", py),
            own(&[(1, "class", "A"), (2, "fn", "f"), (2, "field", "x")])
        );
        let kt = "class A\n@Inject\nconstructor(\n    x: Int,\n) : B {\n    fun f() {}\n}\n";
        assert_eq!(names("kt", kt), own(&[(1, "class", "A"), (2, "fn", "f")]));
    }

    /// Where a lexer marks a block's locals as it does fields, those under a line that names
    /// nothing aren't listed, before a function as after it; a `companion object`'s and a
    /// module's are.
    #[test]
    fn a_blocks_locals_are_not_listed() {
        let kt = "class A {\n    init {\n        val a = 1\n    }\n    fun f() {\n        val b = 1\n    }\n    \
                  init {\n        val c = 1\n    }\n    companion object {\n        const val D = 1\n    }\n}\n";
        assert_eq!(
            names("kt", kt),
            own(&[(1, "class", "A"), (2, "fn", "f"), (2, "field", "D")])
        );
        let rkt = "(define (f x)\n  (define a 1)\n  a)\n(let ()\n  (define b 2)\n  b)\n\
                   (module+ test\n  (define c 3)\n  (define (g) c))\n";
        assert_eq!(
            names("rkt", rkt),
            own(&[(1, "fn", "f"), (1, "var", "c"), (1, "fn", "g")])
        );
        let scala = "test(\"t\"):\n  val a = 1\nprivate given B[C] with\n  val d = 1\n";
        assert_eq!(names("scala", scala), own(&[(1, "field", "d")]));
    }

    /// Tabs and spaces mixed: Racket's sources have a tab for eight spaces.
    #[test]
    fn tabs_indent_as_spaces_do() {
        let rkt = "(define (f x)\n        (define (g)\n\t  (define (h) 1)\n\t  (h))\n\t(g))\n";
        assert_eq!(
            names("rkt", rkt),
            own(&[(1, "fn", "f"), (2, "fn", "g"), (3, "fn", "h")])
        );
        let swift = "struct A {\n    func f() {\n\t}\n\tvar x: Int\n}\n";
        assert_eq!(
            names("swift", swift),
            own(&[(1, "struct", "A"), (2, "fn", "f"), (2, "field", "x")])
        );
    }

    /// A C++ class's fields, constants and those by their shape (`m_x`) among them; not a
    /// friend's name, one brought in, an initializer list's nor a method's local (FEAT-035).
    #[test]
    fn cpp_fields() {
        let text = "class Foo : public Bar {\n public:\n  Foo() : m_a{1}, b_(2) { int local = 1; }\n  \
                    friend class Other;\n  using Bar::thing;\n  static constexpr int kMax = 3;\n  \
                    std::vector<std::pair<int, int>> pairs_;\n  int m_a, b_ = 0;\n  \
                    int n_ GUARDED_BY(mu_);\n  void run(int q);\n};\n";
        assert_eq!(
            names("cpp", text),
            own(&[
                (1, "class", "Foo"),
                (2, "fn", "Foo"),
                (2, "field", "kMax"),
                (2, "field", "pairs_"),
                (2, "field", "m_a"),
                (2, "field", "b_"),
                (2, "field", "n_"),
                (2, "fn", "run"),
            ])
        );
    }

    /// Types behind an attribute or a path with what their bodies declare, a concept, a module's
    /// name (X-232); a C header's prototypes in its `extern "C"`, its functions' types.
    #[test]
    fn c_and_cpp_types_behind_attributes() {
        let text = "export module app.core;\nstruct alignas(16) Vec {\n  float x;\n  \
                    void go();\n};\nclass API(1) Foo::Impl final : public Base {\npublic slots:\n  \
                    void clicked();\n};\ntemplate <class T>\nconcept Num = true;\n";
        assert_eq!(
            names("cpp", text),
            own(&[
                (1, "mod", "app.core"),
                (1, "struct", "Vec"),
                (2, "field", "x"),
                (2, "fn", "go"),
                (1, "class", "Impl"),
                (2, "fn", "clicked"),
                (1, "type", "Num"),
            ])
        );
        let text = "#ifdef __cplusplus\nextern \"C\" {\n#endif\nint proto(int, size_t n);\n\
                    typedef struct __attribute__((packed)) {\n    int a;\n} pk_t;\n\
                    typedef void (*cb_t)(int *b);\n#ifdef __cplusplus\n}\n#endif\n";
        assert_eq!(
            names("c", text),
            own(&[
                (1, "fn", "proto"),
                (1, "field", "a"),
                (1, "type", "pk_t"),
                (1, "type", "cb_t"),
            ])
        );
        let text = "@interface Foo : NSObject\n@property (nonatomic, copy) NSString *title;\n\
                    @property (copy) void (^done)(BOOL ok);\n- (void)run;\n@end\n";
        assert_eq!(
            names("objc", text),
            own(&[
                (1, "type", "Foo"),
                (1, "field", "title"),
                (1, "field", "done"),
                (1, "fn", "run"),
            ])
        );
    }

    /// Ruby's endless methods, and what follows one whose value holds a string (X-226); PHP after
    /// a `<<<"EOT"` body and in a template that starts with text (X-229).
    #[test]
    fn ruby_and_php_after_strings() {
        let text = "class Cmd\n  def dev? = name.start_with?(\"A::B\")\n\n  def to_s = \"it's\"\n  \
                    def run(a)\n    b = 1\n  end\nend\nmodule After\nend\n";
        assert_eq!(
            names("ruby", text),
            own(&[
                (1, "class", "Cmd"),
                (2, "fn", "dev?"),
                (2, "fn", "to_s"),
                (2, "fn", "run"),
                (1, "mod", "After"),
            ])
        );
        let text = "--TEST--\nit's a test\n--FILE--\n<?php\nclass A {\n    function f() {\n        \
                    return <<<\"EOT\"\n        it's $x\n        EOT;\n    }\n    function g() {}\n}\n";
        assert_eq!(
            names("php", text),
            own(&[(1, "class", "A"), (2, "fn", "f"), (2, "fn", "g")])
        );
    }

    /// SQL's objects by what `create` says they are, and those after a string that ends in a `\`
    /// (X-228).
    #[test]
    fn sql_objects() {
        let text = "CREATE SCHEMA app;\nSET @d = 'C:\\Backup\\';\nCREATE TABLE IF NOT EXISTS app.users (id int);\n\
                    create unique index users_id on app.users (id);\nCREATE VIEW \"v 1\" AS SELECT 1;\n\
                    CREATE TYPE mood AS ENUM ('a');\nCREATE FUNCTION f() RETURNS int AS $$ SELECT 1 $$;\n\
                    DROP TABLE old;\nCREATE TABLE [dbo].[Orders] ([Id] int)\n";
        assert_eq!(
            names("sql", text),
            own(&[
                (1, "mod", "app"),
                (1, "table", "users"),
                (1, "index", "users_id"),
                (1, "view", "v 1"),
                (1, "type", "mood"),
                (1, "fn", "f"),
                (1, "table", "Orders"),
            ])
        );
    }

    /// Scala's `val`s and `var`s in a type's body, by braces or by indentation, a case class's
    /// parameters and a class's after `val`; not a block's, a function's nor a value's own
    /// (FEAT-035).
    #[test]
    fn scala_fields() {
        let text = "case class P(x: Int, y: Int)(implicit o: Ord[Int])\n\
                    class C(val a: Int, b: Int)\n    extends Base(b) {\n  val (m, n) = (1, 2)\n  \
                    test(\"t\") {\n    val inTest = 1\n  }\n  def f(z: Int) = {\n    val local = z\n  }\n}\n\
                    object S:\n  var big =\n    val tmp = 1\n    tmp\n  def g =\n    val other = 2\n";
        assert_eq!(
            names("scala", text),
            own(&[
                (1, "class", "P"),
                (2, "field", "x"),
                (2, "field", "y"),
                (1, "class", "C"),
                (2, "field", "a"),
                (2, "field", "m"),
                (2, "field", "n"),
                (2, "fn", "f"),
                (1, "class", "S"),
                (2, "field", "big"),
                (2, "fn", "g"),
            ])
        );
    }

    /// GNU's style indents a declaration under its `template<…>`: no deeper than the
    /// declarations before it.
    #[test]
    fn a_template_header_doesnt_nest_its_declaration() {
        let text = "class A {\n  public:\n    A() { }\n\n    template<typename T>\n      A(T t) { }\n\n    \
                    template<typename T>\n      void f(T t) { }\n\n    \
                    template<typename T,\n\t     typename U>\n      A(T t, U u) { }\n};\n";
        assert_eq!(
            names("cpp", text),
            own(&[
                (1, "class", "A"),
                (2, "fn", "A"),
                (2, "fn", "A"),
                (2, "fn", "f"),
                (2, "fn", "A"),
            ])
        );
    }

    /// Dart's types, functions and fields (FEAT-035, X-214): constructors with their names, a
    /// getter, a file's own variables; not a call, a parent, a local, a constructor's
    /// initializer, an enum's constants nor what an import shows.
    #[test]
    fn dart_definitions() {
        let text = "import 'a.dart' show Q, r;\ntypedef Cb<T> = void Function(T t);\n\
                    final provider = Provider<int>((ref) {\n  return make();\n});\n\
                    class A<T> extends B with C, D implements E<T, int> {\n  A(this.x) : y = 1, super(2);\n  \
                    const A._();\n  factory A.of(Map m) {\n    final local = m;\n    return build(local);\n  }\n  \
                    static const int kMax = 3, kMin = 1;\n  final Map<String, List<int>> cache = {\n    'a': [1],\n  };\n  \
                    late final T x, y;\n  final void Function(int a)? onTap;\n  int get area => x * y;\n  \
                    @override\n  Widget build(BuildContext context) {\n    return Text('a');\n  }\n}\n\
                    enum Color { red, green; final int code = 1; }\n\
                    mixin M on A {}\nextension X on A { void go() => run(); }\nvoid main() => runApp(1);\n";
        assert_eq!(
            names("dart", text),
            own(&[
                (1, "type", "Cb"),
                (1, "field", "provider"),
                (1, "class", "A"),
                (2, "fn", "A"),
                (2, "fn", "A._"),
                (2, "fn", "A.of"),
                (2, "field", "kMax"),
                (2, "field", "kMin"),
                (2, "field", "cache"),
                (2, "field", "x"),
                (2, "field", "y"),
                (2, "field", "onTap"),
                (2, "fn", "area"),
                (2, "fn", "build"),
                (1, "enum", "Color"),
                (2, "field", "code"),
                (1, "trait", "M"),
                (1, "impl", "X"),
                (2, "fn", "go"),
                (1, "fn", "main"),
            ])
        );
    }

    /// Swift's types, functions and fields (FEAT-035, X-215), nested ones among them; not a
    /// local, one a condition binds, a computed property's own, a call nor an enum's cases.
    #[test]
    fn swift_definitions() {
        let text = "import Foundation\nlet top = 1\nif let bound = top as Int? { }\n\
                    public final class Foo<T>: NSObject,\n    Bar where T: Baz {\n    \
                    @Published private(set) var count: Int = 0\n    let a, left: CGFloat\n    \
                    static let shared = Foo.init()\n    var area: Int {\n        let w = 2\n        return w\n    }\n    \
                    lazy var run: () -> Void = { let inner = 1 }\n    \
                    init?(raw: String) {\n        let local = raw\n        self.init()\n    }\n    deinit { }\n    \
                    func go<U>(_ u: U) -> Int {\n        var x = 1\n        return call(x)\n    }\n    \
                    struct Inner { var deep: Int }\n    class func make() { }\n}\n\
                    enum E: String { case a, b; var id: Self { self } }\n\
                    protocol P: AnyObject {\n    associatedtype Item\n    var name: String { get }\n    func f()\n}\n\
                    extension Foo.Inner: P { }\nextension String { var n: Int { 1 } }\n\
                    typealias F = (Int) -> Void\nactor Store { var items = [Int]() }\n";
        assert_eq!(
            names("swift", text),
            own(&[
                (1, "field", "top"),
                (1, "class", "Foo"),
                (2, "field", "count"),
                (2, "field", "a"),
                (2, "field", "left"),
                (2, "field", "shared"),
                (2, "field", "area"),
                (2, "field", "run"),
                (2, "fn", "init"),
                (2, "fn", "deinit"),
                (2, "fn", "go"),
                (2, "struct", "Inner"),
                (3, "field", "deep"),
                (2, "fn", "make"),
                (1, "enum", "E"),
                (2, "field", "id"),
                (1, "interface", "P"),
                (2, "type", "Item"),
                (2, "field", "name"),
                (2, "fn", "f"),
                (1, "impl", "Foo.Inner"),
                (1, "impl", "String"),
                (2, "field", "n"),
                (1, "type", "F"),
                (1, "class", "Store"),
                (2, "field", "items"),
            ])
        );
    }

    /// PHP's properties and constants, those a constructor's parameters declare beside it, in
    /// classes, traits, interfaces and enums, and a file's constants; a local, a static one, an
    /// anonymous class's property in a method, an enum's case, a parameter and an import's alias
    /// aren't listed (FEAT-035).
    #[test]
    fn php_fields() {
        let text = "<?php\nnamespace App\\Models;\nuse Foo\\Bar as Baz;\nuse function a\\b as c;\n\
                    const LIMIT = 3;\n\
                    final class User extends Model implements A, B\n{\n    use HasName;\n    \
                    public const string KIND = 'user';\n    \
                    private static ?int $count = 0, $other;\n    #[Column]\n    \
                    public readonly array|Foo $items;\n    var $old = ['a' => 1];\n    \
                    public string $name { get => $this->x; set(string $v) { $this->x = $v; } }\n    \
                    public function __construct(\n        private readonly Foo $foo,\n        \
                    protected ?int $bar = null,\n        $plain,\n    ) {\n        \
                    $local = $this->items;\n    }\n    \
                    public function go(int $a): static\n    {\n        static $cache = [];\n        \
                    return new class {\n            private $hidden;\n        };\n    }\n}\n\
                    class One { public function __construct(public int $x, int $y) {} }\n\
                    trait T {\n    protected $shared;\n}\n\
                    interface I extends J, K {\n    const MAX = 1;\n    public int $p { get; }\n}\n\
                    enum Suit: string implements L {\n    const Wild = self::Spades;\n    \
                    case Spades = 'S';\n    public function label(): string { return 'x'; }\n}\n\
                    $global = 1;\n";
        assert_eq!(
            names("php", text),
            own(&[
                (1, "mod", "App\\Models"),
                (1, "field", "LIMIT"),
                (1, "class", "User"),
                (2, "field", "KIND"),
                (2, "field", "count"),
                (2, "field", "other"),
                (2, "field", "items"),
                (2, "field", "old"),
                (2, "field", "name"),
                (2, "fn", "__construct"),
                (2, "field", "foo"),
                (2, "field", "bar"),
                (2, "fn", "go"),
                (1, "class", "One"),
                (2, "fn", "__construct"),
                (2, "field", "x"),
                (1, "trait", "T"),
                (2, "field", "shared"),
                (1, "interface", "I"),
                (2, "field", "MAX"),
                (2, "field", "p"),
                (1, "enum", "Suit"),
                (2, "field", "Wild"),
                (2, "fn", "label"),
            ])
        );
    }

    /// Groovy's fields and properties, and a script's own variables; a method's and a closure's
    /// locals and an enum's constants aren't listed (FEAT-035).
    #[test]
    fn groovy_fields() {
        let text = "class Foo extends Bar {\n    static final int MAX = 3\n    \
                    private static final LOG = 1\n    String name, title = 'x'\n    \
                    @Input(value = 1) final Property<String> flag\n    def count\n    byte[] raw\n    \
                    static constraints = {\n        def inner = 1\n    }\n    \
                    Map<String, List<Integer>> cache = [:] // c\n    \
                    void run(int a) {\n        def local = 1\n        String s = 'y'\n    }\n    \
                    byte[] bytes() { raw }\n}\n\
                    enum Color {\n    RED(1), GREEN(2);\n    final int code\n    \
                    Color(int c) { code = c }\n}\n\
                    trait T { int depth }\n\
                    def version = '1.0'\nString other\ntask.run { def x = 1 }\nif (a) {\n    def y = 2\n}\n";
        assert_eq!(
            names("groovy", text),
            own(&[
                (1, "class", "Foo"),
                (2, "field", "MAX"),
                (2, "field", "LOG"),
                (2, "field", "name"),
                (2, "field", "title"),
                (2, "field", "flag"),
                (2, "field", "count"),
                (2, "field", "raw"),
                (2, "field", "constraints"),
                (2, "field", "cache"),
                (2, "fn", "run"),
                (2, "fn", "bytes"),
                (1, "class", "Color"),
                (2, "field", "code"),
                (2, "fn", "Color"),
                (1, "class", "T"),
                (2, "field", "depth"),
                (1, "field", "version"),
                (1, "field", "other"),
            ])
        );
    }

    #[test]
    fn csharp_fields_and_properties() {
        let text = "namespace App {\n    public class Foo {\n        private int count;\n        \
                    public string Name { get; set; }\n        public Foo(int c) { this.count = c; }\n    }\n}\n";
        assert_eq!(
            names("cs", text),
            own(&[
                (1, "mod", "App"),
                (2, "class", "Foo"),
                (3, "field", "count"),
                (3, "field", "Name"),
                (3, "fn", "Foo"),
            ])
        );
    }

    /// Java's fields, constants among them; an enum's constants and a local aren't listed, nor
    /// an anonymous class's field in a method (FEAT-035).
    #[test]
    fn java_fields() {
        let text = "public class Foo {\n    private static final int MAX = 3, MIN = 1;\n    \
                    private final Map<String, List<Integer>> cache = new HashMap<>();\n    \
                    String a, b;\n    void run() {\n        int local = 1;\n        \
                    Runnable r = new Runnable() {\n            int hidden;\n        };\n    }\n    \
                    enum Color { RED, Green; int code; }\n}\n";
        assert_eq!(
            names("java", text),
            own(&[
                (1, "class", "Foo"),
                (2, "field", "MAX"),
                (2, "field", "MIN"),
                (2, "field", "cache"),
                (2, "field", "a"),
                (2, "field", "b"),
                (2, "fn", "run"),
                (2, "class", "Color"),
                (3, "field", "code"),
            ])
        );
    }

    /// Java's records with what their bodies declare, not their components; sealed types; a
    /// record declared in a method; methods without a class around them (Java 25).
    #[test]
    fn java_records_and_sealed_types() {
        let text = "public sealed interface Shape\n    permits Circle, Square {\n    \
                    record Circle(double r) implements Shape {\n        static int made;\n        \
                    Circle {\n            made++;\n        }\n        double area() { return r; }\n    \
                    }\n}\nnon-sealed class Square implements Shape {\n    void f() {\n        \
                    record Pair(int a, int b) {}\n        int local = 1;\n    }\n    int side;\n}\n\
                    void main() {\n}\n";
        assert_eq!(
            names("java", text),
            own(&[
                (1, "class", "Shape"),
                (2, "class", "Circle"),
                (3, "field", "made"),
                (3, "fn", "Circle"),
                (3, "fn", "area"),
                (1, "class", "Square"),
                (2, "fn", "f"),
                (3, "class", "Pair"),
                (2, "field", "side"),
                (1, "fn", "main"),
            ])
        );
    }

    /// Python's class attributes, a nested class's among them; a module's name, a method's
    /// local and an instance's `self.x` aren't listed (FEAT-035).
    #[test]
    fn python_fields() {
        let text = "LIMIT = 3\n@dataclass\nclass Point:\n    x: int = 0\n    MAX = 3\n    id: str\n    \
                    def move(self):\n        step = 1\n        self.x += step\n    class Meta:\n        \
                    ordering = ['x']\n    after = 1\n";
        assert_eq!(
            names("py", text),
            own(&[
                (1, "class", "Point"),
                (2, "field", "x"),
                (2, "field", "MAX"),
                (2, "field", "id"),
                (2, "fn", "move"),
                (2, "class", "Meta"),
                (3, "field", "ordering"),
                (2, "field", "after"),
            ])
        );
    }

    /// TypeScript's class and interface properties, private names among them, and JavaScript's
    /// class fields; a parameter property, an object's key and an access aren't listed (FEAT-035).
    #[test]
    fn typescript_and_javascript_fields() {
        let ts = "export class Foo {\n  private static readonly count: number = 0;\n  #secret = 1;\n  \
                  name?: string;\n  ready!: boolean\n  cb: () => void;\n  constructor(public id: string) {\n    \
                  const o = { key: 1 };\n    this.count = o.key;\n  }\n}\ninterface Shape { readonly x: number; area(): number }\n";
        assert_eq!(
            names("ts", ts),
            own(&[
                (1, "class", "Foo"),
                (2, "field", "count"),
                (2, "field", "#secret"),
                (2, "field", "name"),
                (2, "field", "ready"),
                (2, "fn", "cb"),
                (1, "interface", "Shape"),
                (2, "field", "x"),
                (2, "fn", "area"),
            ])
        );
        let js = "class Foo {\n  static count = 0\n  state = { open: false }\n  value\n  \
                  render() {\n    this.props = 1\n  }\n}\n";
        assert_eq!(
            names("js", js),
            own(&[
                (1, "class", "Foo"),
                (2, "field", "count"),
                (2, "field", "state"),
                (2, "field", "value"),
                (2, "fn", "render"),
            ])
        );
    }

    /// Each definition's name and the line its comment starts on, its own line without one.
    fn docs(token: &str, text: &str) -> Vec<(String, u32, u32)> {
        symbols(Lang::from_token(token).unwrap(), text)
            .into_iter()
            .map(|s| (s.name, s.line, s.doc))
            .collect()
    }

    fn doc(v: &[(&str, u32, u32)]) -> Vec<(String, u32, u32)> {
        v.iter().map(|&(n, l, d)| (n.to_owned(), l, d)).collect()
    }

    /// FEAT-036: the comment right above, past the attributes; not one a blank line or code
    /// separates, nor a trailing one.
    #[test]
    fn a_comment_above_a_definition_is_its_own() {
        let text = "// license\n\n/// Doc.\n/// More.\n#[derive(Debug)]\n#[cfg(feature = \"(\",\n    \
                    b)] // why\n// plain\nstruct A {\n    /// x's\n    #[serde(default)] // why\n    \
                    x: i32,\n    y: i32, // trailing\n    z: i32,\n}\n// gone\n\nfn f() {}\n\
                    // gone\nuse a;\nfn g() {}\n";
        assert_eq!(
            docs("rs", text),
            doc(&[
                ("A", 9, 3),
                ("x", 12, 10),
                ("y", 13, 13),
                ("z", 14, 14),
                ("f", 18, 18),
                ("g", 21, 21),
            ])
        );
    }

    #[test]
    fn a_block_comment_keeps_its_blank_lines() {
        let text = "/* license */\n\n/**\n * Doc.\n\n   # more\n */\n@Override\n@Names({\"a\",\n\n    \
                    \"b\"})\npublic class Foo {\n    /** x's */ int x;\n    int y;\n}\n";
        assert_eq!(
            docs("java", text),
            doc(&[("Foo", 12, 3), ("x", 13, 13), ("y", 14, 14)])
        );
        let text =
            "@doc \"\"\"\nHello\n\nx\n\"\"\"\n@spec f(integer) :: integer\ndef f(x), do: x\n";
        assert_eq!(docs("ex", text), doc(&[("f", 7, 1)]));
    }

    /// An annotation's lines, whatever its lexer marks of them.
    #[test]
    fn annotations_are_passed_over() {
        let ts = "/** Doc */\n@Component({\n  selector: 'x',\n})\nexport class Foo {\n}\n";
        assert_eq!(docs("ts", ts), doc(&[("Foo", 5, 1)]));
        let kt = "/** Doc */\n@Foo(\n  1)\nfun f() {}\n";
        assert_eq!(docs("kt", kt), doc(&[("f", 4, 1)]));
        let cs = "/// <summary>\n/// x\n[Serializable]\npublic class A {}\n";
        assert_eq!(docs("cs", cs), doc(&[("A", 4, 1)]));
        let php = "<?php\n/** d */\n#[Route(\"/x\")]\nfunction f() {}\n";
        assert_eq!(docs("php", php), doc(&[("f", 4, 2)]));
        let c = "/* doc\n\n   x */\nstatic int\nadd (int a)\n{\n}\n";
        assert_eq!(docs("c", c), doc(&[("add", 5, 1)]));
        let cpp = "// doc\ntemplate<typename T,\n         typename U>\nvoid f(T t) { }\n";
        assert_eq!(docs("cpp", cpp), doc(&[("f", 4, 1)]));
        let go = "// Doc\n//\n//go:noinline\nfunc f() {}\n";
        assert_eq!(docs("go", go), doc(&[("f", 4, 1)]));
    }

    /// TypeScript's decorators aren't definitions, and the member after one on its line is.
    #[test]
    fn typescript_leaves_decorators_out() {
        let text = "@core.Component({})\nclass Foo {\n  @Input() name: string;\n  /** d */\n  \
                    @HostListener('click')\n  run() {}\n}\n";
        assert_eq!(
            docs("ts", text),
            doc(&[("Foo", 2, 2), ("name", 3, 3), ("run", 6, 4)])
        );
    }

    /// A docstring is below what it documents: not the comment of what follows it.
    #[test]
    fn a_docstring_is_no_comment_above() {
        let text = "# Doc\n@app.route(\"/x\",\n    methods=[])\nclass A:\n    \"\"\"Doc.\n    \"\"\"\n    \
                    x: int = 0\n    # y's\n    y: int = 0\n";
        assert_eq!(
            docs("py", text),
            doc(&[("A", 4, 1), ("x", 7, 7), ("y", 9, 8)])
        );
    }

    #[test]
    fn many_lines_in_chunks() {
        // `fn f32()` and `fn f64()` among them, named as primitives are
        let text: String = (0..3 * CHUNK)
            .map(|i| format!("fn f{i}() {{}}\n"))
            .collect();
        let found = listed("rs", &text);
        assert_eq!(found.len(), 3 * CHUNK);
        let last = found.last().unwrap();
        assert_eq!((last.0, last.3.as_str()), (3 * CHUNK as u32, "f12287"));
    }

    /// [`names_any`] says what each language's lexer does, by all its kinds' scopes (HL-015).
    #[test]
    fn languages_that_name_definitions() {
        for &lang in Lang::ALL {
            let any = (0..=u16::MAX).any(|k| defines(lang, &lang.scopes(k)).is_some());
            assert_eq!(names_any(lang), any, "{lang:?}");
        }
        // the program a line is from is no definition's name
        let log = "Dec 23 10:00:00 host sshd[1]: Accepted publickey for a\n";
        assert_eq!(names("log", log), []);
    }

    #[test]
    fn diffs_and_man_pages_list_their_own() {
        assert!(!lists(Lang::Diff) && !lists(Lang::Manpage) && lists(Lang::Rust));
    }
}
