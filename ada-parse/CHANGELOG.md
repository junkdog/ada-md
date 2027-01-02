# Changelog

The important changes in each release of ada-parse, newest first. ada-parse is versioned with
[ada](https://github.com/junkdog/ada-md) and released with it; ada's own changes are in its
[changelog](https://github.com/junkdog/ada-md/blob/main/CHANGELOG.md). Items under `#[doc(hidden)]` are ada's and may
change in any release.

## [1.6.0](https://github.com/junkdog/ada-md/compare/v1.5.0..v1.6.0) (unreleased)

85 languages, up from 83: AWK and jq. Many valid forms that colored the lines after them wrong now lex right.

### Languages

- AWK (`.awk`, `#!` lines), and `awk '…'` programs in shell scripts.
- jq (`.jq`, `#!` lines), and `jq '…'` filters in shell scripts.

### Behavior

- Java has a new lexer, 1.9 times as fast, with records, sealed types and switch patterns.
- C and C++: types behind attributes, `extern "C"` prototypes, and C11 to C++20's keywords.
- Bash: here-strings, more here-document delimiters, and quotes in `[[ … =~ … ]]`.
- Ruby's endless methods; PHP's `fn`, `match`, `<<<"EOT"` and files that start as HTML.
- SQL: backslashes in strings, `#>>`, nested comments, and names cut off by their host's string.
- YAML's empty block scalars; Makefile's quotes, `$$(…)` and `undefine`; nginx's comments; INI's continued values.
- Kotlin's `$$"…"`, Haskell's `"""`, Racket's here-strings and Guile's `#! … !#`.
- Elixir's comments and characters in `<<…>>`, and HEEx's comments.
- Markdown: lists follow CommonMark, and a fence keeps its language's state in every language.
- Long lines lex in linear time in more languages.
- `Lang::line_by_line` is false for INI, whose values can continue on the next line.
- Kind numbers changed in Dart, Go, Java, Makefile, man pages, Nix, Perl, PHP, Python, R, Ruby, Rust, Scala and Zig.

### API

- `Lang::Awk` and `Lang::Jq`.

## [1.5.0](https://github.com/junkdog/ada-md/compare/v1.4.0..v1.5.0) (2026-12-25)

83 languages, up from 80: GraphQL, Fish and batch files.

### Languages

- GraphQL, also inside JavaScript and TypeScript templates and HTTP bodies.
- Fish, with regexes in its `string` commands.
- Batch files (`.bat`, `.cmd`).

### Behavior

- `from_file_name` recognizes more names, such as `.csproj`, `.plist`, `Dockerfile.dev` and `.mdx`.
- `from_file_name` returns nginx for a `.conf` only if `nginx` is in the name, otherwise `None`.
- `from_token` recognizes more fence tags, such as `golang`, `python3` and `postgresql`.
- Field declarations have their own scopes in the C family, Scala, Dart, Swift, PHP and Groovy.
- Rust: `async`, `await`, `impl`, `dyn` and `union` have scopes instead of being plain text.
- Swift: `async`, `await` and `some` have scopes too, and `1.5` is one number instead of two.
- Dockerfile: instructions are recognized without a `FROM` before them, as in a diff.
- JSX: a lone `&` is text; the `invalid.illegal.bad-ampersand` scopes are gone.
- `.env`: an apostrophe inside a value no longer starts a string.
- Kind numbers changed in the C family, Dart, Groovy, JavaScript, PHP, Rust, Scala, Swift and TypeScript, and in
  languages that embed them. Look kinds up with `Lang::scopes` instead of storing their numbers.

### API

- `Lang::GraphQL`, `Lang::Fish` and `Lang::Batch`.

## [1.4.0](https://github.com/junkdog/ada-md/compare/v1.3.0..v1.4.0) (2026-12-20)

80 languages, up from 75: Protocol Buffers and its text format, Vue, Svelte and HTTP.

### Languages

- Protocol Buffers (proto2, proto3, editions) and its text format, a validation rule's regexes as regexes.
- Vue and Svelte components: scripts and styles in JavaScript, TypeScript, CSS or SCSS by their `lang`, expressions
  as TypeScript.
- HTTP messages and `.http` files (IntelliJ's, VS Code's REST Client): bodies by their `Content-Type`, scripts as
  JavaScript.

### Behavior

- YAML's tags and bash's runs of words lex in linear time on a long line.
- TypeScript's and TSX's calls carry `meta.function-call`; their kind numbers from 187 on moved.
- Rust: a raw string after an attribute's `=`, or a literal in a type, no longer runs on past its end.
- Groovy: the code inside `${…}` lexes as code, not as the string.
- Rust: `r#type` and `c"…"` lex as one token.
- Rust: `bitflags!` bodies lex as items, path macros (`serde_json::json!`) as macros.

### API

- `Lang::Protobuf`, `TextProto`, `Vue`, `Svelte` and `Http`, found by `from_token` and `from_file_name`.

## [1.3.0](https://github.com/junkdog/ada-md/compare/v1.2.0..v1.3.0) (2026-12-13)

75 languages, up from 73: R and Zig.

### Languages

- R, with regexes, SQL, C++, HTML, JavaScript, CSS and SCSS in its strings (the guests as R's strings in `lex`'s
  spans).
- Zig and ZON, with format strings and SQL.
- `from_first_line` reads a `uv run` script as Python.

### Behavior

- Field declarations have scopes of their own in Java, Python, TypeScript and JavaScript; Python's kind numbers
  moved.
- bash's command runs and TypeScript's type arguments lex in linear time.

### API

- `Lang::R` and `Lang::Zig`; `Lang::name` and `label` are `const fn`.

## [1.2.0](https://github.com/junkdog/ada-md/compare/v1.1.0..v1.2.0) (2026-12-05)

73 languages, up from 61: Dart, Perl, assembly in seven families, Git Config, man pages and markdown.

### Languages

- Dart, with SQL and regexes in its strings.
- Perl, its regexes in Perl's dialect: recursion, branch resets, backtracking verbs, `\Q…\E`. A here-document in
  HTML, CSS, JavaScript, JSON or XML, and POD's `=begin html` regions, are Perl's text in `lex`'s spans.
- Assembly in seven families: x86 and x86-64 (NASM, YASM, MASM, GAS), ARM (ARM32 and AArch64, GAS and armasm),
  RISC-V, MIPS, Z80 (and the Game Boy's SM83), 6502 (and 65C02, 65816) and 68k (to the 68060, and ColdFire). bat's
  set has only the first two; the others carry scopes of ada-parse's own, under `source.asm.*`.
- Git Config (`.gitconfig`, `.gitmodules`, `.lfsconfig`), the commands git runs through the shell (a `!` alias,
  `core.pager`, a filter's `clean`, …) as bash.
- Manpage, a page as `man` shows it, the C in its synopses as C.
- Markdown as source: CommonMark, GitHub's tables, strikethrough and links. A fence's code is one raw span in `lex`'s
  spans, its state carried through the fence.

### API

- `Lang`'s new variants: `Dart`, `Perl`, `GitConfig`, `Manpage`, `Markdown`, `X86Asm`, `ArmAsm`, `RiscvAsm`,
  `MipsAsm`, `Z80Asm`, `Mos6502Asm` and `M68kAsm`, found by `from_token` and `from_file_name`.
- `Lang::for_assembly` tells an assembly file's family from its text: the registers, mnemonics and directives it
  names. `Lang::assembly_by_text` says whether a file's name (`.s`, `.S`, `.asm`, `.inc`) leaves its architecture to
  its text, and gives the name's guess; `Lang::assembly_by_dir` gives the guess of its directories (`arch/x86/`,
  `sysdeps/aarch64/`); `Lang::is_assembly` tells the seven families from other languages.
- `Lang::for_include` and `Lang::is_include`: a `.i` file is 68k's where its text says so, and plain otherwise
  (SWIG's interfaces, `gcc -E`'s output).

## [1.1.0](https://github.com/junkdog/ada-md/compare/v1.0.0..v1.1.0) (2026-11-18)

The first release on crates.io: ada's lexers as a library of their own, with no dependencies.

- 61 languages: the common languages (Rust, Python, Go, Java, Kotlin, Scala, C, C++, C#, Objective-C, Swift,
  JavaScript, TypeScript, PHP, Ruby, Elixir, Haskell, the Lisps and more) and the config formats (CMake, Terraform,
  Nix, nginx, OpenSSH's files, crontab and more), each kind carrying the scopes bat's grammars give the same text.
- SQL and regexes inside other languages' strings, each regex in its engine's dialect; HTML's styles and scripts,
  PHP's HTML, a Dockerfile's `RUN` and Nix's phases as shell, nginx's Lua blocks.
- `lex` for a line's spans, from a `State` that is small and `Copy`, so any line can be lexed again from the state
  before it; `Lang::from_token`, `from_file_name` and `from_first_line` to find a language.
