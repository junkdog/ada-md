# ada

![The Matriarch](ada.jpg)

_Named after Ada, regal matriarch, at her behest._

The fastest terminal markdown viewer, for one note or a whole vault, and a pager for everything
else.

Sortable tables, mermaid diagrams drawn as text, inline images, a git gutter, and `[[wiki links]]`
that find their note anywhere in the vault. Beyond markdown, it highlights code, logs, JSON and
diffs, and pages git and your pipes in place of less, bat and delta, or fills fzf's preview pane.

![ada jumping to a heading from the outline, searching, following a link from the link list, picking a theme in the settings, sorting the second of two tables by how long things take, going back, and following a link to a mermaid sequence diagram whose cast stays on top as it scrolls](site/media/hero.webp)

More of it, one feature at a time, on [the site](https://junkdog.github.io/ada-md/).

## Goals

- **The fastest, and the leanest:** first on wall time, CPU and memory against every other
  terminal viewer. An idle ada doesn't wake at all.
- **Easy to live with:** vim keys and the mouse both work, themes preview as you move through
  them, settings apply behind their popup, and back returns to the same spot.
- **Small on purpose:** what a note and a vault of linked notes need, from an
  [LLM wiki](https://gist.github.com/karpathy/442a6bf555914893e9891c11519de94f) to Obsidian.
  No file browser and no editor; math is typeset as Unicode text, not drawn.
- **Never crashes:** safe Rust from parsing to drawing, and whole sessions fuzzed for hours.

## Highlights

- **Tables that know their units:** `s` sorts by any column, and `350 µs`, `1m 30s` and `€420`
  sort by value. A table too wide for the terminal turns into cards.
- **The best-looking mermaid in a terminal:** sequence diagrams, flowcharts, state, class and
  gantt diagrams, drawn as text, fitted to the width and colored by the theme, in `--print` too.
- **Wiki links that survive moves:** a `[[link]]` is found by name anywhere in the vault, as in
  Obsidian.
- **Search that sees through markup:** a regex `foo bar` finds `**foo** _bar_`.
- **A git pager:** diffs and `git blame` in each file's language, changed words marked, the
  outline to jump between commits and files, and paths that open their files at the change.
- **One previewer for fzf:** notes, code, logs, JSON and images, in place of both `bat` and
  `kitten icat`.

Also: inline images over kitty, sixel or iTerm2, a git gutter, live reload, following a growing
log as `tail -f` does, `o` over a source file's definitions, callouts and footnotes, fourteen
themes and your own, remappable keys, and `--record` and `--replay` to turn a session into a bug
report.

## Performance

ada is measured against twelve other terminal markdown viewers, eight of them interactive, and bat,
on wall time, CPU and memory, and leads on nearly every measurement:

- **Reading:** first paint, scrolling, search, resize and reload, from a short note to a 2 MB one.
- **Printing and previews:** the fastest printer that renders and highlights, and ahead of bat as
  an fzf previewer on code, JSON and logs.
- **Images:** faster previews than `kitten icat`, chafa, viu and mcat, in a fraction of the memory.
- **Diagrams:** flowcharts that take other renderers seconds take ada milliseconds.

Charts are on [the site](https://junkdog.github.io/ada-md/#performance); the harnesses are
[`bench/b2`](bench/b2/README.md), [`examples/diagram_bench.rs`](examples/diagram_bench.rs) and
[`bench/diagrams/compare`](bench/diagrams/compare/src/main.rs) (against mermaid-text and mmdflux).

## Install

Binaries for Linux (x86_64, aarch64), macOS (Apple silicon, Intel) and Windows (x86_64, a `.zip`)
are on the [releases page](https://github.com/junkdog/ada-md/releases). The Linux `gnu` binaries
need glibc 2.34 or newer; the `musl` ones are static and run on any Linux, Alpine included, but
print large files in up to 1.4× the time. From [crates.io](https://crates.io/crates/ada-md), or
the latest from git:

```zsh
cargo install --locked ada-md
cargo install --locked --git https://github.com/junkdog/ada-md ada-md
```

The release binaries are linked with the code a typical run needs first, which saves up to about
1 MiB of memory on Linux and less than half that on macOS. That takes two links, which
`cargo install` can't do; to build ada as released from a clone (Linux or macOS):

```zsh
cargo ordered --locked   # target/release/ada, and ada-hex beside it
```

Rust 1.95 or newer. ada is pure Rust, except for jemalloc in a static musl build, which needs a C
compiler and `make`. Git integration runs the `git` command.

**Windows** has seen less use than Linux and macOS. The config and themes are in
`%APPDATA%\ada`, `~` in `[links] roots` is `%USERPROFILE%`, links and images open in their default
apps, and the editor falls back to `notepad`. Windows Terminal 1.22 and later draws sixel images.

## Usage

Press `?` in ada for the keys, and see `ada --help` for every option.

### Notes and vaults

```zsh
ada notes/today.md
ada --line 120 notes/today.md        # start at line 120
ada -n all notes/today.md            # line numbers: off, code or all
```

`Tab` and `Enter` follow links, `[[wiki links]]` across the vault too
([Links in a vault](#links-in-a-vault)); `BS` goes back.

### In place of less, bat and cat

```zsh
ada src/main.rs                      # code and config files, highlighted, with the git gutter
ada plot.png                         # images too
ada cert.pem                         # certificates, keys, CBOR and other binary files, with ada-hex
ada -p Cargo.toml                    # print to the terminal instead of paging

# from a pipe: markdown, code, JSON, YAML, diffs and logs are told apart by content
journalctl -b -u sshd | ada
curl -s https://example.com/api | ada -l json   # name the language when the guess is wrong
ls -l --color=always | ada           # text in its own colors keeps them

# following a growing input, as tail -f
kubectl logs -f api | ada            # a pipe shows its lines as they come
ada -f /var/log/app.log              # start at the end, and stay there as the file grows

export PAGER='ada -F' MANPAGER='ada -F'
```

ada prints instead of paging when stdout isn't a terminal, and with `-F` when the text fits on
the screen. Man pages are highlighted, and `o` lists their sections.

A pipe that hasn't ended shows its lines as they arrive, and a binary one what came of it so far.
`F` (or `-f`) keeps the view on the end as the input grows, a file too; scrolling up stops it, the
status bar counts the lines that come in below, and `G` or `F` follows again. A followed file that's
truncated, replaced or rewritten in place is read again from its start, as `tail -F` reopens one.
`-p -f` keeps printing what's appended, to text alone.

![a man page in ada, its outline open: NAME to SEE ALSO, the schedule's subsections, OPTIONS picked](site/media/man-outline.png)

### As git's pager

```zsh
git config --global core.pager 'ada -F'
git config --global interactive.diffFilter 'ada --color-only'
```

Diffs and `git blame` are highlighted in each file's language, changed words marked. `n` `N` step
between files and commits, and `o` lists them. A file's path is a link when the file is there:
`Tab` and `Enter` open it at its first change, and `BS` goes back to the diff (`S-BS` from wherever
you went in the file). Each hunk's `+12,4` is a link to its own first line. From `git show` or
`git log -p` the file's gutter shows that commit's change, moved to where its lines are now. `a`
labels the hashes in a log, a blame or any text, and shows the commit one names.

![git log -p paged by ada, its outline open: four commits and their files with the lines added and removed, the second commit's Rust picked](site/media/git-outline.png)

### As an fzf previewer

ada prints at the pane's size, images included:

```zsh
fzf --preview 'ada --print {}'
# from rg matches: the matched line lands mid-pane, marked
rg -n . | fzf -d : --preview 'ada --print --line {2} {1}' --preview-window '+{2}-/2'
# a live grep: the preview marks what the query matches
fzf --disabled --ansi -d : --bind 'change:reload:rg -n --color=always --smart-case -- {q} || true' \
    --preview 'ada --print --line {2} --match {q} {1}' --preview-window '+{2}-/2'
# with the git gutter
git ls-files -m | fzf --preview 'ada --print --gutter {}'
```

A preview reads no more than 2,000 rows past its line, so a huge file previews as fast as a small
one. `--code-wrap off` cuts long lines at the pane's edge.

### Keys

| Keys | Action |
|---|---|
| `j` `k`, `↓` `↑`, `C-e` `C-y` | scroll a row |
| `d` `u`, `C-d` `C-u` | half a page |
| `Space` `b`, `PgDn` `PgUp`, `C-f` `C-b` | a page |
| `g` `G`, `Home` `End` | top, bottom; `G` follows an input that still grows |
| `F` | follow the input as it grows, as `tail -f`; again, stop |
| `]]` `[[` | next, previous heading |
| `]c` `[c` | next, previous git change |
| `Tab` `S-Tab` | focus the next, previous link |
| `Enter` | follow the focused link |
| `BS` `H` `C-o`, `L` | back, forward |
| `S-BS` | back to the previous file, past the places in this one (in terminals with kitty's keyboard protocol) |
| `/`, `n` `N` | search with a regex; the next and previous match, or a diff's file |
| `o` | the outline: a note's headings, a diff's commits and files, or a source file's types, functions and fields; type to filter, `Enter` to jump |
| `l` | the links: type to filter, `Enter` to focus one |
| `t` | tables: auto, grid, records |
| `s` | sort a table by a column; `C-←` `C-→` pick another table |
| `w`, `←` `→` | wrap code, or scroll it sideways |
| `#` | line numbers on or off |
| `p` | show or hide a note's properties (front matter) |
| `B` | the theme's background, or the terminal's |
| `T` | pick a theme, previewing each; `C-←` `C-→` switch between dark and light |
| `r` | read the file again |
| `e` | edit in `$VISUAL` or `$EDITOR` at the current line |
| `y` | copy the selection, the focused link, or the code block on screen |
| `a` | label the JSON and the encoded data (base64, hex, PEM, JWTs) on screen, and in a repository the commits' hashes; a label's letter opens its menu: view the JSON pretty-printed, the data decoded or the commit's diff, or copy it |
| `F2` `,` | the settings, changed in place |
| `S` | save the settings in effect to the config file |
| `M` | the mouse, or the terminal's own selection |
| `?` | help |
| `q` `Esc` | quit; `Esc` clears a selection first, and `C-c` always quits |
| `C-z` | suspend to the shell, back with `fg` |

Search and the lists' filters are smart-case. Searches are Rust
[`regex`](https://docs.rs/regex/latest/regex/#syntax) patterns, Unicode-aware but without the
`\p{…}` classes, left out to keep ada small. In the search prompt, `Esc` puts the previous search
back, an empty pattern repeats the last one, and `↑` `↓` walk this session's searches. Prompts
and filters edit as a shell does: `←` `→`, `C-a` `C-e`, `C-u` and `C-w`. A jump tints the rows it
landed on until the next key.

The wheel scrolls, as does a drag with the right button held, the rows following the pointer. A
click follows a link, and a drag, double or triple click selects text, a word, or a paragraph (a
line of code, a table cell). A copy is the document's text, not the screen's: paragraphs
unwrapped, code without line numbers or wrap marks, table cells as tab-separated values,
or as a markdown table once whole rows and the header are in. `y` copies over OSC 52, or every
selection is copied as it's made with `copy_on = "select"`. Most terminals select their own way
with `Shift` held; `M` hands them the mouse, and `mouse = false` starts that way.

`a` finds JSON anywhere in the text, in a log's line or a note's paragraph, however far it runs off
the screen, and JSON escaped inside a string too. Its view is a document like any other, to search
and copy from; `BS` goes back to the line. A click on the JSON opens the same menu, and with text
selected, `a` opens it for the JSON in the selection, one written over several lines included.

Encoded data goes the same way. Base64 is found when it holds text (UTF-16 too, as `powershell -enc`
takes it), JSON, ASN.1 or CBOR, hex from 8 bytes on, in one word or apart (`30 82`, `3082 010a`,
`30:82`, `30-82`, `0x30, 0x82`, `\x30\x82`, Python's `b'0\x82'`), and a PEM block over all its lines, those of a program's
strings (`"…\n"`) too. Base64 and PEM in a JSON string are read over the `\n` written between
their lines, and base64 and JWTs after a name, `key_…` or `base64-…`. Base64 over several lines of a
file is found by selecting it, the key over it (`ca: |`) included or not. Text and JSON show decoded, a
JWT as its header and payload, and a certificate (in a Kubernetes secret, PEM in base64) or other bytes
as [`ada-hex`](#other-files) shows them, when it's installed.
[`examples/encoded`](examples/encoded) has some of each to try.

## Configuration

ada reads `$XDG_CONFIG_HOME/ada/config.toml`, `~/.config/ada/config.toml` by default, macOS
included (on Windows, `%APPDATA%\ada\config.toml`), and flags on the command line win. The first
interactive run creates it with every option commented out at its default. It's the only file ada
writes unasked; an empty file keeps it from coming back.

`F2` or `,` opens the settings: every option with its value, each change shown behind the popup at
once. `•` marks a value the config file doesn't have; `a` keeps the changes for this session, `s`
saves them too, and `Esc` undoes them. Image settings take a restart. `S` saves everything in
effect, the toggles and flags such as `--theme` included, after listing each change as
`old → new`. Saving changes only the values; comments stay.

```toml
theme = "gruvbox-light"
theme_bg = true            # the theme's background, or false for the terminal's (`B`)
mouse = true               # the wheel, link clicks and selecting, or false for the terminal's selection (`M`)
copy_on = "yank"           # copy a selection on `y`, or "select" as it's made
max_width = 100            # wrap prose at most 100 columns wide; tables may use the rest
images = true              # or false for text only
image_protocol = "auto"    # or kitty, sixel, iterm2, halfblocks
live_reload = "auto"       # read the file again when it changes; "notify" marks it until `r`, or "off"
keep_screen = true         # leave what ada showed in the terminal when it quits
tables = "auto"            # the table layout to start with: auto, grid or records
code_wrap = true
line_numbers = "code"      # number rows by source line: off, code (code and text files) or all

[markdown]
flavor = "auto"            # Obsidian's markdown in an Obsidian vault; or "commonmark", "obsidian"
properties = "show"        # front matter as rows above the note (`p`); "hide", or "source" as written

[links]
roots = ["~/notes"]       # where links are looked up by name; see Links in a vault
root_markers = [".obsidian"]  # a directory holding one of these is a root too (the default)

[keys]
# setting an action replaces all its keys (ctrl-e no longer scrolls down here), and a key it
# takes from another action is removed there; two actions set to one key share it, with a warning
scroll_down = ["j", "down", "ctrl-n"]
top = "g g"
quit = "q"
```

Keys are written like `j`, `G`, `ctrl-d`, `alt-x`, `shift-up`, `space`, `enter`, `esc`, `tab`,
`pageup` or `f5`, and two in turn as `"]]"` or `"g g"`.

### Links in a vault

A `[[wiki link]]` resolves beside its note first, then by name anywhere under the note's root: the
nearest directory above it that `roots` lists or that holds one of `root_markers`. An Obsidian
vault needs no setup; any other folder of notes takes one line in `roots`.

- Names match ignoring case, dot folders are skipped, and a note's front matter `aliases` are
  names too. `![[cat.png]]` is found the same way.
- A path with folders, `[x](Projects/Note.md)`, is found beside the note, else from the root.
- When several files share a name, the one in a folder named like the note's wins
  (`10-projects/sift` → `40-archive/sift`); otherwise the link shows as broken and lists them,
  and `[[folder/name]]` picks one.
- `[[note#Setup#Linux]]` leads to the heading Linux under Setup, `[[note#^id]]` to a block.

### Obsidian notes

A note in an Obsidian vault (a `.obsidian` folder above it) reads as Obsidian shows it: a single
newline breaks the line (unless the vault has strict line breaks on), and block ids are hidden.
`--flavor`, or `flavor` under `[markdown]`, reads every note, stdin too, as `commonmark` or
`obsidian`. In any note:

- **Math:** `$…$` and `$$…$$` are typeset as Unicode text.
- **Embeds:** `![[note]]`, `![[note#Heading]]` or `![[note#^id]]` alone in its paragraph shows the
  note, section or block in place, and reloads with it. Beside other text, an embed is a link.
- **Tasks:** the statuses of Obsidian's themes, `[/]` `[-]` `[>]` `[<]` `[!]` `[?]` `[*]`, get
  boxes of their own.
- **Properties:** front matter, YAML or TOML, shows above the note as a dim row per key, tags as
  tags and `[[links]]` followable. `p` hides them; `properties = "source"` shows the front matter
  as written. A `title` stands in for a missing H1 in the outline.

### Themes

| family | themes |
|---|---|
| gruvbox | `gruvbox-dark` (the default), `gruvbox-light` |
| catppuccin | `catppuccin-mocha`, `catppuccin-macchiato`, `catppuccin-frappe`, `catppuccin-latte` |
| tokyonight | `tokyonight-night`, `tokyonight-storm`, `tokyonight-moon`, `tokyonight-day` |
| rosé pine | `rose-pine`, `rose-pine-moon`, `rose-pine-dawn` |
| dracula | `dracula` |

Each draws its own background; `B` or `theme_bg = false` shows the terminal's behind the text, while
code blocks, heading bars, table stripes and popups keep theirs. `--print` always uses the
terminal's.

Your own go in `~/.config/ada/themes/NAME.toml`, picked with `--theme NAME` or `theme = "NAME"`. `T`
lists the dark or the light themes, previewing each; `C-←` `C-→` switch to the other set, landing on
the counterpart (`gruvbox-dark` ↔ `gruvbox-light`). A theme can extend another:

```toml
extends = "gruvbox-dark"

[inline]
emph = { fg = "#d3869b", italic = true }
link = { fg = "aqua", underline = false }

[glyphs]
bullets = ["-", "+", "*"]
table_border = "ascii"
```

Colors are `#rrggbb`, `#rgb`, a terminal color name or index, or a name from the theme's
`[palette]`. [gruvbox-dark.toml](src/theme/builtin/gruvbox-dark.toml) lists every style. Mistakes
are reported with the file, line and column.

## Tables and diagrams

- **Sorting:** `s` lists the columns of a table on screen; type to filter, `Enter` sorts. Numbers,
  money, percentages and durations sort by value (`1h 30m` after `80m`), other text naturally,
  and empty cells last. The order holds through resizes, navigation and reloads.
- **Sized like a browser's:** columns follow their content, and a table may grow past `max_width`
  to the terminal's width; one that still doesn't fit becomes cards, one per row. `t` cycles
  auto, grid and records.
- **Mermaid:** sequence diagrams, flowcharts, state, class and gantt diagrams are drawn in the
  note, fitted to the width. One too wide scrolls sideways with `←` `→`, with cut labels listed in
  full below it, and search lights up matches in the drawing. Other kinds show as code. `.mmd` and
  `.mermaid` files and piped diagrams are drawn too. Lifelines, messages and edges are drawn
  heavy and boxes and frames light, so a `loop` or a subgraph stands back from the lines it
  holds; `diagram_lines = "uniform"` in the config (or the settings, `F2`) draws every line
  light, as a theme's `[glyphs]` can.
- **Sticky headers:** a long table keeps its header row on top as it scrolls, a sequence diagram
  its participants, and a gantt chart its date axis.

## Other files

Code and config files (`main.rs`, `Cargo.lock`, `Makefile`, `.zshrc`, or a `#!` first line) are
highlighted, with the git gutter, search, `e` and `--line` working on their lines, and `o` lists a
source file's types, functions and fields: `Enter` lands on one with its doc comment above. ada's
own lexers cover 80 languages, and lex SQL and regexes inside other languages' strings too; the
other languages bat knows open plain, as does other text. The lexers are a library on
crates.io, [ada-parse](https://crates.io/crates/ada-parse), versioned with ada.

Binary files show as hex, with a second binary, `ada-hex`, installed (`cargo install --locked ada-hex`).
Certificates, requests, CRLs, keys, PKCS#7 and PKCS#12 (ASN.1, as DER or PEM) and CBOR with COSE show as a
tree of their items first: `Enter` on an item marks its bytes and `y` copies them as hex, a byte that starts an
item leads back to it, and `o` lists the tree. A search for bytes (`c0 a0`, `c0:a0`, or four or more in a word,
`c0a00201`) finds them wherever the rows break. ASN.1's object identifiers show their names, 6,200 of them,
or the organization a number belongs to (their sources and licenses: `ada-hex/NOTICE`). `-l hex`, `-l asn1`,
`-l cbor` and `-l cwt` (CBOR as a web token or its claims) ask for a view of any file, all but the first of
the bytes that a text of hex or base64 writes, cut ones too; `-l txt` asks for the text. `ada-hex cert.pem`
prints the same alone, and `-s` and `-n` pick a part of a file: ada shows the first 8 MB or so of a large one,
`ada-hex --view -s 0x800000 big.bin | ada` what comes after.

Text in UTF-16 with a byte order mark, as Windows' tools write it, opens as the text it is. A binary file named
`.md` shows as hex too, but a note with a stray NUL in it as a note.

They are told by what they hold, on stdin too, so a certificate or CBOR as base64 or hex, and nothing else,
shows as its tree. So does PEM after other text, as `openssl x509 -text` and `openssl s_client` write it, in a
file named as certificates are (`.pem`, `.crt`, `.key`) or in text of no other type; in a log, a note or code
the block stays a part of the text, for `a` to pick. A block that is broken shows as far as it can be read, and
why it stops: the line that isn't base64, or that nothing ends it. PEM of something else (an OpenSSH key, an SSH
signature, an age file) stays text.

Stdin and files with no extension are judged by their first 8 KB: a diff, `git blame`, a mermaid
diagram, JSON, YAML, TOML, HTML, a log, a config file, code, or markdown. Other piped text is shown
line for line, and a file with no extension falls back to markdown, as a `README` should. Piped
text keeps its own colors, unless it's a diff, which ada colors itself, or a note with a heading,
link, table, fence or front matter, which ada renders (`-l ansi` keeps them anyway). A piped png,
jpeg or gif is shown as an image. `-l NAME` overrides the guess.

Logs and JSON highlight at any line length; themes style log levels with `markup.error`,
`markup.warning`, `markup.info` and `markup.debug`.

## Images

An image alone in its paragraph is drawn inline, and `Enter` on a link to a png, jpeg or gif shows
it full screen (`Enter` again opens your image viewer). A gif shows its first frame. ada asks the
terminal what it supports: kitty's graphics protocol, then sixel (foot), then iTerm2's protocol
where the environment names a terminal that speaks it, then half-block characters. WezTerm gets
iTerm2 images and Konsole half-blocks, whatever they answer. Inside tmux it uses half-blocks
([KNOWN_ISSUES.md](KNOWN_ISSUES.md)). `--image-protocol` overrides the choice, and `--no-images`
turns images off.

`--print` draws images too when it writes to a terminal or an fzf pane (or `--height N` is given).
It can't ask the terminal there, so kitty and Ghostty get kitty images and everything else, tmux
included, half-blocks: text cells that fzf clips and scrolls with the pane.

## Editing

`e` opens the file at the first line on screen in `$VISUAL`, `$EDITOR` or `vi` (`notepad` on
Windows): as `+LINE FILE` for vi, vim, neovim, nano, emacs, kakoune and micro, `FILE:LINE` for
helix, and `FILE` for anything else. The setting is split as a shell would, so
`EDITOR="code --wait"` works (on Windows, `\` is a path separator, not an escape). ada reads the
file again when the editor exits.

## Shell completions

```zsh
ada --completions zsh > ${XDG_DATA_HOME:-~/.local/share}/zsh/completions/_ada
ada --completions bash > ${XDG_DATA_HOME:-~/.local/share}/bash-completion/completions/ada
ada --completions fish > ${XDG_CONFIG_HOME:-~/.config}/fish/completions/ada.fish
```

Or `source <(ada --completions zsh)` in `~/.zshrc`, after `compinit`. In PowerShell, add this to
`$PROFILE`:

```powershell
ada --completions powershell | Out-String | Invoke-Expression
```

Theme names and theme file paths complete too.

## Recording sessions

`--record FILE` writes down a session as plain text: what each key did, resizes, and the files and
git output ada read. `--replay FILE` plays it back exactly, even after the files have changed, so
a session becomes a bug report. `--headless` replays it off-screen and prints the last frame.

## Demos

The recording at the top is made with [VHS](https://github.com/charmbracelet/vhs) from
`demo/demo.tape`, over the made-up notes in `demo/notes`; the site's clips and the stills above
come from `site/build.zsh`. To record the top one again:

```zsh
cargo build --release
vhs demo/demo.tape
ffmpeg -y -i demo/demo.gif -c:v libwebp_anim -quality 80 -loop 0 site/media/hero.webp
```

## As a library

ada's lexers are a library of their own, [ada-parse](https://crates.io/crates/ada-parse), with a
stated API under semver. The `ada-md` crate's library is ada's internals, public for ada's own
tools: it follows no semver and changes in any release, so a crate that uses it pins an exact
version (`ada-md = "=1.4.0"`).

## License

[MIT](LICENSE), except for CommonMark's spec in [tests/commonmark](tests/commonmark), a test fixture under
CC BY-SA 4.0 that is in no build of ada's and not in the crate.
