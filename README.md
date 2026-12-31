# ada

![The Matriarch](ada.jpg)

_Named after Ada, regal matriarch, at her behest._

A fast terminal markdown viewer for one note or a whole vault—and a pager for everything else.

Sortable tables, Mermaid diagrams drawn as text, inline images, a git gutter, and `[[wiki links]]`
that find their note anywhere in the vault. Beyond markdown, ada highlights code, logs, JSON and
diffs, and can replace less, bat and delta or fill fzf's preview pane.

![ada navigating notes, searching, sorting a table and viewing a Mermaid diagram](site/media/hero.webp)

Take the [feature tour](https://junkdog.github.io/ada-md/) or jump into the
[full reference](https://github.com/junkdog/ada-md/blob/main/REFERENCE.md).

## Why ada?

- **Fast and lean:** [ada leads in almost every published benchmark](https://junkdog.github.io/ada-md/#performance),
  across interactive markdown viewing, printing, previews, images and Mermaid rendering.
- **Easy to live with:** vim keys and the mouse both work, themes preview as you browse them, and
  settings apply behind their popup.
- **One tool, few top-level dependencies:** ada can replace several specialized viewers and pagers,
  including bat and delta, across notes, code, logs, diffs, images and pipes.
- **Built for robustness:** safe Rust from parsing to drawing, recorded sessions that replay exactly,
  and whole sessions fuzzed for hours.

## Highlights

- **Markdown and Obsidian vaults:** `[[wiki links]]`, embeds, properties, tasks and math typeset as
  Unicode text, plus search that sees through markup (`foo bar` finds `**foo** _bar_`).
- **Tables and Mermaid:** unit-aware sorting (`350 µs`, `1m 30s`, `€420`), responsive cards, sticky
  headers, and sequence, flowchart, state, class and gantt diagrams drawn as text.
- **Code and logs:** highlighting for 83 languages, source outlines, a git gutter, JSON and log
  styling, and follow mode for growing input.
- **Git and pager integration:** replace less, bat and delta; render diffs and blame in each file's
  language, page man pages and pipes, and preview files in fzf.
- **Inline images:** kitty, sixel and iTerm2 protocols, with images in `--print` and fzf previews too.
- **Inspect and decode:** JSON, XML, structs and dicts as Rust, Python, JavaScript and Java print them, minified
  JavaScript and CSS, base64 (gzipped or an image too), hex, PEM, JWTs, URL queries and escaped stack traces, plus
  certificate, key and CBOR trees linked to their hex bytes.

Also included: live reload, callouts and footnotes, fourteen built-in themes plus custom themes, and
remappable keys.

## Install

**Download a published binary from the [latest release](https://github.com/junkdog/ada-md/releases/latest).**
Unpack the archive and put `ada` on your `PATH`. Keep `ada-hex` beside it, or on `PATH` too, for binary,
certificate, key and CBOR views; release archives include both executables.

| Platform | Available archives |
| --- | --- |
| Linux x86_64 and aarch64 | `gnu` for glibc 2.34+, or static `musl` for Alpine and other Linux systems |
| macOS | Apple silicon and Intel; the binaries are not signed |
| Windows x86_64 | `.zip`; Windows has seen less use than Linux and macOS |

The static `musl` binaries can print large files in up to 1.4× the time. On macOS, if browser
quarantine prevents the downloaded binary from running:

```zsh
xattr -d com.apple.quarantine ada
```

### Cargo and source builds

Rust 1.95 or newer is required. To install from [crates.io](https://crates.io/crates/ada-md):

```zsh
cargo install --locked ada-md
```

Release archives include `ada-hex`; when installing with Cargo, add it separately:

```zsh
cargo install --locked ada-hex
```

A static `musl` build also needs a C compiler and `make` for jemalloc. Git integration runs the `git`
command. To produce a release-equivalent build with the hot code linked first, use the repository-local
`cargo ordered --locked` alias from a full source clone; see
[Building from source](https://github.com/junkdog/ada-md/blob/main/REFERENCE.md#building-from-source).

## Quick start

```zsh
ada notes/today.md                 # read a note
ada --line 120 notes/today.md      # start at a line
ada src/main.rs                    # highlighted code, with a git gutter
ada plot.png                       # view an image
ada -p Cargo.toml                  # print instead of paging

# Pipes are identified by content: markdown, code, JSON, YAML, diffs and logs
journalctl -b -u sshd | ada
curl -s https://example.com/api | ada -l json   # override the guess
```

Press `?` inside ada for the current keys, and see `ada --help` for every command-line option. ada
prints instead of paging when stdout is not a terminal; `-F` also prints when the text fits on one
screen.

### Use it with other tools

```zsh
# Replace less for man pages and other paged output
export PAGER='ada -F' MANPAGER='ada -F'

# Page git diffs and blame
git config --global core.pager 'ada -F'

# Preview the selected file in fzf, images included
fzf --preview 'ada --print {}'
```

The reference covers [git integration](https://github.com/junkdog/ada-md/blob/main/REFERENCE.md#as-gits-pager),
[following logs](https://github.com/junkdog/ada-md/blob/main/REFERENCE.md#in-place-of-less-bat-and-cat),
and [more fzf recipes](https://github.com/junkdog/ada-md/blob/main/REFERENCE.md#as-an-fzf-previewer).

## Performance

The published results cover interactive markdown viewing, printing, code, log and JSON previews, image
rendering, and Mermaid diagrams:

- **Reading:** first paint, scrolling, search, resize and reload, from a short note to a 2 MB one.
- **Printing and previews:** rendering and highlighting, including as an fzf previewer for code, JSON
  and logs.
- **Images:** previews compared with `kitten icat`, chafa, viu and mcat.
- **Diagrams:** flowchart rendering compared with other terminal renderers.

Results depend on the workload and hardware. See the
[performance charts and methodology](https://junkdog.github.io/ada-md/#performance), plus the
[`bench/b2`](https://github.com/junkdog/ada-md/tree/main/bench/b2),
[`examples/diagram_bench.rs`](https://github.com/junkdog/ada-md/blob/main/examples/diagram_bench.rs) and
[`bench/diagrams/compare`](https://github.com/junkdog/ada-md/tree/main/bench/diagrams/compare) harnesses.

## Reference

- [Keys, search and mouse control](https://github.com/junkdog/ada-md/blob/main/REFERENCE.md#keys)
- [Configuration](https://github.com/junkdog/ada-md/blob/main/REFERENCE.md#configuration) and
  [themes](https://github.com/junkdog/ada-md/blob/main/REFERENCE.md#themes)
- [Links in a vault](https://github.com/junkdog/ada-md/blob/main/REFERENCE.md#links-in-a-vault) and
  [Obsidian notes](https://github.com/junkdog/ada-md/blob/main/REFERENCE.md#obsidian-notes)
- [Tables and diagrams](https://github.com/junkdog/ada-md/blob/main/REFERENCE.md#tables-and-diagrams)
- [Code, logs and binary files](https://github.com/junkdog/ada-md/blob/main/REFERENCE.md#other-files)
  and [images](https://github.com/junkdog/ada-md/blob/main/REFERENCE.md#images)
- [Shell completions](https://github.com/junkdog/ada-md/blob/main/REFERENCE.md#shell-completions) and
  [recording sessions](https://github.com/junkdog/ada-md/blob/main/REFERENCE.md#recording-sessions)

## As a library

ada's lexers are available separately as [ada-parse](https://crates.io/crates/ada-parse), with a stated
API under semver. The `ada-md` crate's library exposes ada's internals for its own tools: it follows no
semver and can change in any release, so dependents should pin an exact version.

## License

[MIT](LICENSE), except for CommonMark's spec in [tests/commonmark](tests/commonmark), a test fixture
under CC BY-SA 4.0 that is in no build of ada and not in the crate.
