# Changelog

The important changes in each release of ada, newest first. A release includes the changes of the pre-releases
before it.

## [1.6.0](https://github.com/junkdog/ada-md/compare/v1.5.0..v1.6.0) (unreleased)

ada 1.6 colors code right that earlier versions got wrong, in over twenty languages. AWK and jq are new, 85 languages
in all. The `a` key unpacks much more, tables sort by what their cells mean, and images scroll as smoothly as text.

### Highlighting

- New languages: AWK and jq, also in shell scripts (`awk '…'`, `jq '…'`).
- Java: records, sealed types and switch patterns.
- C and C++: types behind attributes, `extern "C"` prototypes and newer keywords.
- Word diffs, and scripts in diffs, in their file's language.

### Encoded data

- `a` pretty-prints XML, and objects as Rust, Python, JavaScript and Java print them.
- `a` breaks minified JavaScript and CSS into lines.
- `a` decompresses gzip and zlib in base64 or hex, and shows images in base64.
- `a` decodes URL queries and escaped strings of several lines, such as stack traces.
- `underline_decodable` underlines what `a` can decode; off by default.

### Tables and settings

- Columns sort by values in text (`20 MB of text`), low/medium/high, S/M/L, months and weekdays.
- Totals stay last, and `a → b` columns sort by either value.
- The settings explain the selected option.

### Performance

- Scrolling past images sends far less to kitty, Ghostty, xterm, WezTerm and foot (sixel: 179 → 6 KB a line).
- Printing a small piped note or code file: 16 → 8 ms.
- Printing 20 MB of colored text: 146 → 45 ms, in a sixth of the memory.
- Searching an 80 MB log from its end: 5.9 → 1.1 ms.
- The end of a big log, diff or JSON file is colored at once.
- Java is highlighted 1.6 times as fast.
- Copying 80,000 lines: 34 → 0.1 s.

### Changes

- SVG files open as their XML, not as an image ada can't draw.
- Files without an extension show line for line unless they read as a note (`/etc/services`).

### Fixes

- Valid strings and comments no longer miscolor what follows in Bash, SQL, Ruby, PHP, Makefiles and a dozen others.
- Big crontabs and SSH configs print in color.
- Perl `.cgi`, C++ `.inc` and scripts without an extension are highlighted as what they are.
- Wrapped code no longer loses text after an emoji such as ⚠️.
- With wrapping off, lines wider than 65,535 columns scroll to their end.
- A preview's `--line` works in files with very long lines.
- Embeds with parentheses in their path show the note.
- New lines of a followed file take the theme you switched to.
- Going back from a view or a link restores the selection.
- A click on the settings' buttons no longer leaves the keyboard dead.
- A failed save no longer cuts the config file short.
- ada no longer keeps a core busy once its terminal is gone.

### Library

- Pin the library with `=1.6.0`.

## [1.5.0](https://github.com/junkdog/ada-md/compare/v1.4.0..v1.5.0) (2026-12-25)

ada 1.5 opens binary files: certificates, keys and CBOR as a tree, anything else as hex. The new `a` key finds JSON,
base64 and JWTs inside a log or a note and shows them decoded. GraphQL, Fish and batch files are highlighted, 83
languages in all, and colored output, big diffs and man pages open several times faster from a pipe.

### Binary files

- Certificates, keys and CBOR open as a tree, each item a link to its bytes (`Tab`, then `Enter`).
- Any other binary file opens as hex.
- Binary files need a second program, `ada-hex`: in the release archives, or `cargo install --locked ada-hex`.
- UTF-16 text files open as text.

### Encoded data and commits

- `a` labels the JSON, base64, hex, PEM and JWTs on screen; pick one to view it decoded, or copy it.
- `a` also labels commit hashes, and shows the diff of the one you pick.
- A file opened from a commit's diff has that commit's changes marked in the gutter.

### Highlighting

- New languages: GraphQL, Fish and batch files.
- More file names are recognized: `.csproj`, `.plist`, systemd units, `Dockerfile.dev`, `justfile`.
- `.mdx` files render as markdown.
- The outline (`o`) works in Dart and Swift, and lists fields in C, C++, Scala, PHP and Groovy.

### Performance

- Printing a colored `git log --graph` from a pipe: 12.8 → 1.3 ms.
- Opening a 49 MB colored diff from a pipe: a quarter of the CPU time, 257 → 86 MiB of memory.
- Opening a long man page (`man zshall`): 32.9 → 12.1 ms.
- First matches of a search in a 2 MB note: 7.6 → 0.5 ms.
- fzf preview of a match in a 2 MB note: 13.9 → 3.7 ms.
- Moving between files in a diff (`n`, `N`) no longer gets slower the bigger the diff.
- The binary is 0.8 MB larger.

### Changes

- Dragging a selection to the edge of the screen no longer scrolls; turn the wheel while dragging instead.
- `.conf` files are no longer all highlighted as nginx's, but by their path and content.

### Fixes

- Following a log (`-f`) shows new lines even when the log is written to nonstop.
- Following a file that is rewritten in place no longer mixes its old and new text.
- `--color-only` removes escape sequences hidden in a diff, such as one that sets the clipboard.
- A sequence diagram with a very long name no longer uses gigabytes of memory.
- Piped markdown stays markdown when a few of its lines are colored.
- Front matter is recognized in files that start with a byte order mark.
- A no-break space in code no longer shifts the colors after it.
- `C-w` after a no-break space in a prompt no longer crashes.
- The outline no longer lists fields under the wrong type.
- `-l` is no longer ignored for paths like `./notes.txt`.
- Rust's `async`, `await`, `impl` and `dyn`, and Swift's `async`, `await` and `some`, are now highlighted.
- Dockerfile changes are highlighted in diffs.
- An `&` in JSX text, or an apostrophe in `.env`, no longer miscolors the lines after it.

### Library

- Pin the library with `=1.5.0`.

## [1.4.0](https://github.com/junkdog/ada-md/compare/v1.3.0..v1.4.0) (2026-12-20)

ada 1.4 reads markdown with a parser of its own. Parsing was the largest part of opening or printing a large note,
and a general-purpose parser couldn't stop at the first screen or redo only what a reload changed. ada's parser
can, reads straight into what ada draws. A large note now shows its first screen at once, reloads up to ten times
faster and takes up to half the memory. Vue, Svelte, Protocol Buffers and HTTP join, 80 languages in all, and
diagrams draw what connects heavier than the boxes around it.

### Highlighting

- Vue and Svelte, with their scripts, styles and template expressions.
- Protocol Buffers and its text format, with regexes in validation rules.
- HTTP messages and `.http` files, their bodies and scripts in their languages.

### Diagrams

- Lifelines, messages and edges heavy, boxes and frames light; `diagram_lines = "uniform"` for the old look.

### Performance

- A large note's first screen before the rest is parsed and laid out: a 2 MB note in 2.7 ms instead of 18.8.
- A reload redoes only the blocks around what changed (a 2 MB note: 22.4 → 2.1 ms), its search too.
- Printing on threads: a 2 MB note 21.3 → 8.8 ms.
- A 2 MB note in the viewer takes 28.6 MiB instead of 53.0.
- Large logs and code files in a seventh of the memory (an 80 MB log: 762 → 112 MiB), searched five times as fast.
- Small notes print 27% faster, code files and previews about 15%; every start is shorter and lighter.
- The binary is 26 KB smaller, with five languages more.

### Fixes

- A cursor move to a huge column in piped colored text no longer exhausts memory.
- An image in kitty shows again once a popup over it closes.
- A preview's `--line` past 2,000 is printed.
- Rust's raw strings in an attribute and literals in a type no longer leave the lines after them unhighlighted.
- Groovy's code inside `${…}` reads as code, not as the string around it.
- Rust's `r#type` and `c"…"` highlight as one token.
- Rust's `bitflags!` constants and path macros (`serde_json::json!`) highlight as such.

### Library

- Pin the library with `=1.4.0`. `doc::parse` is ada's own parser; `doc::options` and pulldown-cmark are gone.

## [1.3.0](https://github.com/junkdog/ada-md/compare/v1.2.0..v1.3.0) (2026-12-13)

ada 1.3 follows a growing input as `tail -f` does, lists a source file's definitions under `o`, and links a
diff's paths to their files. R and Zig join, 75 languages in all, and large documents take less memory.

### Following

- A pipe shows its lines as they arrive (`kubectl logs -f api | ada`).
- `F` or `-f` stays on the end as a pipe or file grows; `-p -f` keeps printing what's appended.

### Code and diffs

- `o` in a source file lists its types, functions and fields.
- A definition picked with `o` lands with its doc comment above it.
- A diff's paths and hunks are links: `Enter` opens the file at the change, `BS` goes back.
- `S-BS` goes back to the previous file (terminals with kitty's keyboard protocol).
- A right-button drag scrolls the document.

### Highlighting

- R, with SQL, regexes, C++, HTML, JavaScript and CSS in its strings.
- Zig and ZON, with format strings and SQL.
- `uv run` scripts read as Python.

### Performance

- Large documents take 27% less memory (a 2 MB note: 72.4 → 53.0 MiB), and open and reload nearly twice as fast.
- Less memory for history: only the latest large document stays parsed, the others are read again on the way back.
- Diffs highlight 17% faster; printing is faster, tables most of all.

### Fixes

- Long bash command runs and TypeScript type arguments no longer highlight in quadratic time.

### Library

- ada-md's library is ada's internals, outside semver: pin it with `=1.3.0`. `Painter::row` takes a row index.
- `Encoded::rows` and `print::render_reserved`, for a host that paints rows of text.

## [1.2.0](https://github.com/junkdog/ada-md/compare/v1.1.0..v1.2.0) (2026-12-05)

ada 1.2 reads an Obsidian vault as Obsidian shows it, and pages git and man in place of delta and less: diffs and
`git blame` in their files' languages. 73 languages on ada-parse's lexers, up from 61.

### Obsidian vaults

- A note under a `.obsidian` folder reads in Obsidian's flavor: a single newline breaks the line, unless the vault
  turns on strict line breaks; `%%comments%%` are hidden, `#tags` are drawn as pills and a block's `^id` is hidden.
  `--flavor`, or `flavor` under `[markdown]`, reads every note one way, `commonmark` or `obsidian`, stdin too.
- Callouts: GitHub's five kinds and Obsidian's thirteen with their aliases, titles with markup, nesting; one that
  folds shows `▾` and starts open.
- Math in any note, `$…$` and `$$…$$`, typeset as Unicode text: `\mathbb{R}` as ℝ, scripts, fractions, display
  math centered with its rows aligned on `&`, matrices and cases drawn tall. Search finds it by what it shows and by
  its TeX. A price, $5 or $10, stays text.
- An embed alone in its paragraph, `![[note]]`, `![[note#Heading]]` or `![[note#^id]]`, draws that note, the
  heading's section or the block in place under its link, and reloads when that note changes.
- Front matter, YAML or TOML, shows as the note's properties: a dim row for each key, `tags` as tags, `[[links]]`
  to follow. `p` hides them, and `properties = "source"` shows the front matter as written. A `title` heads the
  outline of a note without an H1.
- Links find a note by the `aliases` in its front matter, a heading under another (`[[note#A#B]]`) and a block
  (`[[note#^id]]`); a markdown link's path is found from the vault's root too, as Obsidian's absolute link format
  writes it.
- `==highlights==` on the theme's highlight color, in any flavor; the task statuses of Obsidian's themes and the
  Tasks plugin (`[/]`, `[-]`, `[>]`, `[<]`, `[!]`, `[?]`, `[*]`) as task boxes of their own; `![[cat.png|200]]`
  caps the image at 200 pixels across; an Excalidraw drawing shows its text without the plugin's data.

### A pager for git and man

- `git config --global core.pager 'ada -F'`: diffs in their files' languages, context and combined diffs too,
  changed words picked out, `n` `N` between files and commits and `o` listing them. `git blame` in the file's
  language. `--color-only` is git's `interactive.diffFilter`.
- `-F` prints and exits when the text fits on the screen, as `less -F` does.
- `MANPAGER='ada -F'`: man pages highlighted from `man`'s own output, C in their synopses, and `o` lists their
  sections.
- Piped text in its own colors keeps them (`ls -l --color=always | ada`), but a diff, which ada highlights itself;
  `-l ansi` keeps any input's.

### Highlighting

- Dart, with SQL and regexes in its strings.
- Perl, its regexes in Perl's dialect and its here-documents' code in their languages.
- Assembly: x86 and x86-64, ARM, RISC-V, MIPS, Z80, 6502 and 68k.
- Git's config files, and markdown as source, each fence's code in its language: a note in a diff or `git blame`.

### Changes

- In an Obsidian vault, single line breaks, `%%comments%%`, tags and block ids follow Obsidian; `--flavor
  commonmark` reads a note as 1.1 did.
- Front matter shows as property rows instead of a code block; `properties = "source"` shows it as 1.1 did.
- A theme from before 1.2 gets highlights (reversed) and tags (its inline code's style) derived.
- A code file in the viewer drops the code block's label and closing rows, as `--print` did in 1.1.
- A search no longer takes regex's `\p{…}` classes (`\p{Greek}`), left out to keep ada small; `\w`, `\d`, `\s`,
  `\b` and case folding are still Unicode's.

### Fixes

- `e` in vim, neovim, gvim, mvim and `view` opens with ada's top line at the top of the window, not partway down.
- A cell both bold and dim shows bold, in every frame, on a terminal with one intensity (WezTerm).
- `C-z` suspends ada to the shell.

## [1.1.0](https://github.com/junkdog/ada-md/compare/v1.0.0..v1.1.0) (2026-11-18)

ada 1.1 runs on Windows, and highlights code with lexers of its own: 61 languages on ada-parse's scanners, for most
of them 100–400× faster than syntect on bat's grammars, which is out of the build. ada-parse is published on
crates.io as a library, in step with ada's version.

### Highlighting

- 61 languages on scanners of ada's own: the common languages (Rust, Python, Go, Java, Kotlin, Scala, C, C++, C#,
  Objective-C, Swift, JavaScript, TypeScript, PHP, Ruby, Elixir, Haskell, the Lisps and more) and the config
  formats (CMake, Terraform, Nix, nginx, OpenSSH's files, crontab and more).
- SQL and regexes inside other languages' strings, in Python, Java, Kotlin, Scala, Groovy, C#, C, C++, JavaScript,
  TypeScript, Ruby, Swift, Elixir and others; each regex in its engine's dialect.
- Code inside code in its own colors: HTML's styles and scripts, PHP's and HEEx's HTML, a Dockerfile's `RUN` and
  Nix's phases as shell, nginx's Lua blocks.
- Piped input is told apart by every language ada lexes.
- JSON keys are colored apart from string values.
- Fences take `csharp`, `pwsh` and `posh` as language names.

### Features

- **Windows:** an x86_64 binary, the first release with one. The config is read from `%APPDATA%\ada`, links open
  with the system's handler, `e` falls back to notepad, live reload watches the directory, and the image probe runs
  through the console. PowerShell completions.
- A gif shows its first frame: inline, full screen, in `--print` and piped in.
- `--print` marks the `--line` row, `--match`'s matches and the git gutter (`--gutter`).
- `live_reload = "notify"` marks a changed file until `r` instead of reloading it.
- The search prompt walks the session's searches with ↑ ↓, and every input field has a movable cursor.
- Tables keep words whole, breaking after `-` and `/`, and cut long words at `.`, `_`, `:` or camelCase; a long
  header wraps before the rows do when that saves body lines.
- `--version` names the commit, the build time and whether the hot code was ordered.

### Performance

- Big code files print a piece at a time: 6–7× less peak memory (4–5 MB files: 50–57 → 7.7–9.0 MiB).
- Markdown parses, lays out and prints faster: markup and line starts found by SIMD scans, words read eight bytes at
  a time, lines filled from SSE2 masks, styles written in fewer stores.
- Less memory for a document: its heap −4 to −67%, a table-heavy print's peak 94 → 65 MiB.
- On Linux, the TUI sends kitty images through shared memory when the terminal supports it.

### Changes

- A language with no lexer of ada's own is still recognized but shown plain; 1.0 colored all of bat's languages
  through syntect.
- Code files print bare in `--print`: on the terminal's background, without the margin, the indent or a language
  label.
- Building from source needs Rust 1.95 (1.88 for 1.0).

### Fixes

- RUSTSEC-2026-0433: nested image wikilinks took quadratic time to parse (pulldown-cmark 0.13.6).
- A document of 4 GiB or more is refused instead of being misread.
- A JPEG too short for the size its header claims is refused.
- A file git ignores shows no git gutter.
- `\n` in a mermaid label breaks the line, as `<br>` does, instead of showing as written; a space in a gantt name.
- A wrapped mermaid label carries at least three characters of a word onto the next line, so `getFoo()` no longer
  leaves its `)` alone on a row.
- The prompt's cursor is a block over its character, not a bar that read as a space.

## [1.0.0](https://github.com/junkdog/ada-md/compare/v1.0.0-rc.1..v1.0.0) (2026-10-27)

### Features

- *(cli)* Add --code-wrap on|off, and let fzf previews cut code at the pane's edge
- *(diagram)* Draw mermaid class diagrams as text, fitted to the width and styled by the theme
- *(filetype)* Draw .mmd/.mermaid files and piped mermaid diagrams
- *(release)* Ship static musl binaries for x86_64 and aarch64 Linux
- *(ui)* Tint where a jump landed until the next key

### Fixes

- *(app)* List a link wrapped inside a word without a space
- *(nav)* Treat rows under a sticky table header as off screen when focusing links
- *(order)* Read the traced build's link map from its target directory
- *(order)* Read link maps as bytes and measure peak RSS through time
- *(order)* Skip AArch64 mapping symbols in lld maps
- *(release)* Compile aarch64 musl atomics inline for jemalloc
- *(ui)* Keep the outline popup's size from wrapping past 65,535 headings or columns
- Hold documents past 65,535 columns or entries, and nesting 10,000 deep.

### Performance

- *(grid)* Compare plain rows as bytes and give styles the cell's color encoding
- *(grid)* Erase blanks on the theme's background instead of writing spaces

## 1.0.0-rc.1 (2026-10-23)

The first release: its [release notes](https://github.com/junkdog/ada-md/releases/tag/v1.0.0-rc.1) list the features
it shipped with.
