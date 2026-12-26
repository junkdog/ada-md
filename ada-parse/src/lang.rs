//! The language table: which languages ada highlights with lexers of its own, by the names a
//! fence, a file name or a first line gives them.
//!
//! Each answer is the one syntect gives on bat's syntax set (two-face's), so that asking the
//! table first never changes what ada picks. The table is a fast path, not the oracle: `None`
//! means "ask the set's list", ada's copy of the set's names, extensions and first lines
//! (`assets/`, ADR-43), which names every language, those without a lexer here too. ada's tests
//! hold every `Some` against syntect, a dev-dependency there: every name and extension the set
//! knows, every alias, and first lines.

use crate::strs;

/// A language ada highlights with a lexer of its own; every other language bat's set names
/// prints plain (ADR-43).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum Lang {
    /// bat's `JSON` (O-048).
    Json,
    /// bat's `log` (O-043).
    Log,
    /// bat's `Makefile` (G-002).
    Makefile,
    /// bat's `Bourne Again Shell (bash)` (G-003).
    Bash,
    /// bat's `Diff`.
    Diff,
    /// bat's `INI`.
    Ini,
    /// bat's `TOML`.
    Toml,
    /// bat's `XML`.
    Xml,
    /// bat's `YAML`.
    Yaml,
    /// bat's `Dockerfile`.
    Dockerfile,
    /// bat's `Java Properties`.
    Properties,
    /// bat's `DotENV`.
    DotEnv,
    /// bat's `Git Ignore`.
    GitIgnore,
    /// bat's `Git Attributes`.
    GitAttributes,
    /// bat's `Git Mailmap`.
    GitMailmap,
    /// bat's `Git Link`.
    GitLink,
    /// bat's `fstab`: fstab, crypttab and mtab.
    Fstab,
    /// pkg-config's `.pc` files and their templates (X-146): ada's own, bat's set has no syntax
    /// for them (its Perl claims `pc`).
    PkgConfig,
    /// bat's `Known Hosts`: OpenSSH's `known_hosts`.
    KnownHosts,
    /// bat's `SSH Config`: OpenSSH's client config.
    SshConfig,
    /// bat's `SSHD Config`: OpenSSH's server config.
    SshdConfig,
    /// bat's `Crontab`: cron's tables.
    Crontab,
    /// bat's `nginx`: nginx's configs.
    Nginx,
    /// bat's `Rust`.
    Rust,
    /// bat's `Kotlin`.
    Kotlin,
    /// bat's `Java`.
    Java,
    /// bat's `C++`, with the parts of `C` it reaches.
    Cpp,
    /// bat's `C`, on C++'s scanner from C's root.
    C,
    /// bat's `Objective-C`: C's scanner with Objective-C's words and tokens (X-134). A header
    /// (`.h`, which bat's set names Objective-C) is told by its text ([`Lang::for_header`]).
    ObjC,
    /// bat's `Objective-C++`: C++'s scanner with Objective-C's words and tokens (X-134).
    ObjCpp,
    /// bat's `CMake C Header`: a C header's `configure_file` template (`h.in`; ada's `.h.cmake`
    /// too, and a `.h` one whose text is Objective-C's): C's scanner, its placeholders and
    /// `#cmakedefine`s read over it (X-140).
    CMakeCHeader,
    /// bat's `CMake C++ Header`: a C++ header's template (`hh.in`, `hpp.in`, `hxx.in`, `h++.in`;
    /// ada's `.h.in` and `.h.cmake` whose text is C++'s too), on C++'s scanner (X-140).
    CMakeCppHeader,
    /// bat's `C#`.
    CSharp,
    /// bat's `Go`.
    Go,
    /// bat's `Python`.
    Python,
    /// bat's `Lua`.
    Lua,
    /// bat's `PHP`: HTML with PHP's `<?php … ?>` islands over `PHP Source`.
    Php,
    /// bat's `Swift`.
    Swift,
    /// bat's `CMake`.
    CMake,
    /// bat's `CMakeCache`: `CMakeCache.txt`.
    CMakeCache,
    /// bat's `Terraform`: Terraform's files and HCL's (`.hcl`).
    Terraform,
    /// bat's `Nix`.
    Nix,
    /// bat's `Scala`: Scala's files, sbt's and scala-cli's scripts.
    Scala,
    /// bat's `Groovy`: Groovy's files, Gradle's build scripts, Jenkinsfiles.
    Groovy,
    /// bat's `Haskell`.
    Haskell,
    /// bat's `Literate Haskell`: prose around Haskell's code (Bird tracks, `\begin{code}`,
    /// markdown-unlit's fences).
    LiterateHaskell,
    /// bat's `Elixir`: Elixir's source files and scripts (`mix.exs`).
    Elixir,
    /// bat's `Ruby`.
    Ruby,
    /// bat's `SQL`.
    Sql,
    /// bat's `PowerShell`.
    PowerShell,
    /// bat's `JavaScript (Babel)`, for every JavaScript token (ADR-40's phase 5): Sublime's
    /// `JavaScript` too, which ```` ```javascript ```` names.
    JavaScript,
    /// bat's `TypeScript`.
    TypeScript,
    /// bat's `TypeScriptReact`, TSX: TypeScript's scanner with JSX.
    TypeScriptReact,
    /// bat's `CSS`.
    Css,
    /// bat's `SCSS`: CSS's scanner with Sass's readings (X-149).
    Scss,
    /// bat's `HTML`, with its CSS and JavaScript on their scanners.
    Html,
    /// bat's `Lisp`, for Common Lisp (X-006).
    Lisp,
    /// bat's `Lisp` for Emacs Lisp (`.el`, ```` ```elisp ````): Lisp's scanner with Emacs's `?a`
    /// characters, which bat's grammar lacks (X-006).
    EmacsLisp,
    /// bat's `Lisp` for Scheme (`.scm`, `.ss`, `.sld`, ```` ```scheme ````): Lisp's scanner with
    /// heads, brackets and `#` forms of Scheme's, a design of ada's own (X-006).
    Scheme,
    /// bat's `Racket`: Scheme's reading of Lisp's scanner (X-006).
    Racket,
    /// bat's `Clojure`, on the Lisp family's second scanner (X-006).
    Clojure,
    // 1.2's languages, after 1.1.0's so those keep their discriminants (`Lang::X as isize`)
    /// bat's `Manpage`: a man page as `man` shows it (X-188).
    Manpage,
    /// bat's `Markdown`: markdown as source, a fence's code in its language (X-189).
    Markdown,
    /// bat's `Git Config`: git's config files, and `.gitmodules` (X-177).
    GitConfig,
    /// bat's `x86_64 Assembly`: NASM's, YASM's, MASM's and GAS's x86 and x86-64 (X-171). A `.s`
    /// or `.S` file, which bat's set names ARM's, is told by its text ([`Lang::for_assembly`]).
    X86Asm,
    /// bat's `ARM Assembly`: ARM32's and AArch64's, GAS's and armasm's (X-171).
    ArmAsm,
    /// RISC-V's assembly, GAS's and RARS's (X-181): ada's own, bat's set has no syntax for it.
    /// Its files are `.s` and `.S`, told by their text ([`Lang::for_assembly`]).
    RiscvAsm,
    /// MIPS's assembly, GAS's, MARS's and SPIM's (X-181): ada's own, as RISC-V's.
    MipsAsm,
    /// Z80's assembly, the Game Boy's SM83's with it: rgbds', sjasmplus', z80asm's, sdas', TASM's
    /// (X-181). ada's own, as RISC-V's; `.z80` and `.zmac` files, `.asm`, `.s` and `.inc` by their
    /// text.
    Z80Asm,
    /// 6502's assembly, 65C02's and 65816's with it: ca65's, DASM's, ACME's, 64tass', NESASM's
    /// (X-181). ada's own, as RISC-V's; `.a65`, `.ca65`, `.dasm` and `.acme` files, `.s`, `.asm`
    /// and `.inc` by their text.
    Mos6502Asm,
    /// 68k's assembly, 68000's to 68060's and ColdFire's: Motorola's syntax (vasm's, Devpac's,
    /// ASM-One's, asm68k's, AS', Easy68K's) and GAS's, MIT's too (X-183). ada's own, as RISC-V's;
    /// `.x68` and `.68k` files, `.s`, `.S`, `.asm` and `.inc` by their text.
    M68kAsm,
    /// bat's `Dart` (X-169).
    Dart,
    /// bat's `Perl` (X-170).
    Perl,
    /// bat's `R` (X-172).
    R,
    /// bat's `Zig`, ZON with it (X-173).
    Zig,
    /// bat's `Protocol Buffer`: proto2's, proto3's and editions' schemas (X-199).
    Protobuf,
    /// bat's `Protocol Buffer (TEXT)`: Protocol Buffers' text format (X-199). Its `.txtpb`, and
    /// `x.pb.txt` and `x.proto.text` files, which bat's set doesn't name, are ada's own.
    TextProto,
    /// bat's `Vue Component`: single-file components (X-198).
    Vue,
    /// bat's `Svelte` (X-198).
    Svelte,
    /// bat's `HTTP Request and Response`: HTTP messages, and IntelliJ's and VS Code's `.http` files
    /// of requests (X-200). Their `.rest`, reStructuredText in bat's set, is ada's own.
    Http,
    /// bat's `GraphQL`: executable documents and schemas (X-209).
    GraphQL,
    /// bat's `Fish`: fish's scripts, completions and configuration (X-210).
    Fish,
    /// bat's `Batch File`: `cmd.exe`'s scripts, `.bat` and `.cmd` (X-211).
    Batch,
    /// bat's `AWK`: awk's and gawk's programs (X-243). A `#!` line naming an awk, which bat's set
    /// doesn't know, is ada's to read.
    Awk,
    /// bat's `JQ`: jq's filters and modules (X-244).
    Jq,
}

/// Fence languages that no syntax names, and the token each stands for (`zsh` for bash's).
/// `fuzz/markdown.dict` names them all (F-013).
#[doc(hidden)]
pub const ALIASES: &[(&str, &str)] = &[
    // pkg-config's other spelling (X-146)
    ("pkgconfig", "pc"),
    ("zsh", "bash"),
    ("sh", "bash"),
    ("shell", "bash"),
    ("console", "bash"),
    ("shellsession", "bash"),
    ("kt", "kotlin"),
    ("kts", "kotlin"),
    ("ts", "typescript"),
    ("mts", "typescript"),
    ("cts", "typescript"),
    ("jsonl", "json"),
    ("jsonc", "json"),
    ("json5", "json"),
    // Sublime's `JavaScript` by name; ada's JavaScript is Babel's, whatever the token (ADR-40)
    ("javascript", "js"),
    // the Lisps bat's `Lisp` reads, by the names fences give them (X-006)
    ("scheme", "scm"),
    ("elisp", "el"),
    ("emacs-lisp", "el"),
    ("common-lisp", "lisp"),
    // GitHub's names for C# and PowerShell, which bat's set doesn't know
    ("csharp", "cs"),
    ("pwsh", "powershell"),
    ("posh", "powershell"),
    // highlight.js's names for x86's and ARM's assembly (X-171); GitHub's `assembly`
    ("x86asm", "nasm"),
    ("armasm", "s"),
    ("assembly", "asm"),
    // the other architectures' names (X-181): highlight.js' `mipsasm`, Prism's `asm6502`,
    // rgbds' and the Game Boy's
    ("riscv", "RISC-V Assembly"),
    ("riscv32", "RISC-V Assembly"),
    ("riscv64", "RISC-V Assembly"),
    ("mips", "MIPS Assembly"),
    ("mipsasm", "MIPS Assembly"),
    ("mips64", "MIPS Assembly"),
    ("gbz80", "z80"),
    ("sm83", "z80"),
    ("rgbasm", "z80"),
    ("rgbds", "z80"),
    ("6502", "a65"),
    ("asm6502", "a65"),
    ("65c02", "a65"),
    // highlight.js' `m68k`, GitHub's `motorola-68k-assembly` (X-183)
    ("m68k", "x68"),
    ("68k", "x68"),
    ("68000", "x68"),
    ("m68000", "x68"),
    ("mc68000", "x68"),
    ("asm68k", "x68"),
    ("motorola-68k-assembly", "x68"),
    // GitHub's names for Objective-C and Objective-C++ (X-134)
    ("objc", "m"),
    ("obj-c", "m"),
    ("objectivec", "m"),
    ("objc++", "mm"),
    ("obj-c++", "mm"),
    ("objectivec++", "mm"),
    // Protocol Buffers by its versions, and its text format's `.txtpb` (X-199)
    ("proto2", "proto"),
    ("proto3", "proto"),
    ("protocol-buffer", "proto"),
    ("protocol-buffers", "proto"),
    ("txtpb", "textproto"),
    // HTTP messages by RFC 9112's media type's name, and as MDN's and the working group's
    // fences name them (X-200)
    ("http-message", "http"),
    ("http-request", "http"),
    ("http-response", "http"),
    ("https", "http"),
    // the names fences give batch files: highlight.js' `dos`, GitHub's `batchfile`, Pygments'
    // `batch` (X-211)
    ("batch", "bat"),
    ("batchfile", "bat"),
    ("dos", "bat"),
    ("dosbatch", "bat"),
    ("winbatch", "bat"),
    ("batscript", "bat"),
    // tags that notes write and no table had (X-239): a session as its language, a database's or
    // a vendor's name as what its text is, GitHub's and Pygments' longer spellings
    ("golang", "go"),
    ("irb", "rb"),
    ("iex", "ex"),
    ("pycon", "py"),
    ("python2", "py"),
    ("python3", "py"),
    ("nodejs", "js"),
    ("nextflow", "groovy"),
    ("dash", "bash"),
    ("mksh", "bash"),
    ("sh-session", "bash"),
    ("shell-session", "bash"),
    ("bash-session", "bash"),
    ("azurecli", "bash"),
    ("azurecli-interactive", "bash"),
    ("dotnetcli", "bash"),
    ("azurepowershell", "powershell"),
    ("azurepowershell-interactive", "powershell"),
    ("postgres", "sql"),
    ("postgresql", "sql"),
    ("plsql", "sql"),
    ("tsql", "sql"),
    ("mariadb", "sql"),
    ("sqlite", "sql"),
    ("docker", "dockerfile"),
    ("java-properties", "properties"),
    ("ssh-config", "ssh_config"),
    ("sshd-config", "sshd_config"),
    ("editorconfig", "ini"),
    ("systemd", "ini"),
    ("objective-cpp", "mm"),
    // Microsoft Graph's documented requests
    ("msgraph-interactive", "http"),
];

/// [`ALIASES`] that say nothing as a file's extension: a `.sqlite` is a database, not SQL.
const TAG_ONLY: &[&str] = &["sqlite"];

/// Extensions of [`EXTENSIONS`] that say nothing as a file's whole name, nor inside a template's
/// (`x.targets.cmake`): `service` and `mill` are scripts, `ru` a folder's Russian text (X-239).
const EXTENSION_ONLY: &[&str] = &[
    "service",
    "socket",
    "timer",
    "target",
    "path",
    "mount",
    "automount",
    "swap",
    "slice",
    "network",
    "netdev",
    "nspawn",
    "props",
    "targets",
    "pom",
    "har",
    "mill",
    "bats",
    "star",
    "ru",
    "mysql",
    "psql",
    "pgsql",
];

/// Files that a project keeps several of, each named for its use after a dot (X-239):
/// `Dockerfile.dev`, `Makefile.win`, `Jenkinsfile.prod` ([`Lang::by_stem`]). Case counts: a
/// `dockerfile.rs` is a program about them.
const STEMS: &[(&str, Lang)] = &[
    ("Dockerfile", Lang::Dockerfile),
    ("Containerfile", Lang::Dockerfile),
    ("Jenkinsfile", Lang::Groovy),
    ("Makefile", Lang::Makefile),
    ("makefile", Lang::Makefile),
    ("GNUmakefile", Lang::Makefile),
    ("Kbuild", Lang::Makefile),
];

/// The suffixes bat ignores at a file name's end (its `IgnoredSuffixes`, checked on bat 0.26.1
/// file by file, X-145, and the same in 0.27.0): an editor's backup, apt's, dpkg's, ucf's and rpm's, and a build
/// system's template (`.in`). bat names such a file by the rest ([`Lang::strip_ignored_suffix`]).
#[doc(hidden)]
pub const IGNORED_SUFFIXES: &[&str] = &[
    "~",
    ".bak",
    ".old",
    ".orig",
    ".dpkg-dist",
    ".dpkg-new",
    ".dpkg-old",
    ".dpkg-tmp",
    ".ucf-dist",
    ".ucf-new",
    ".ucf-old",
    ".rpmnew",
    ".rpmorig",
    ".rpmsave",
    ".in",
];

/// The extensions and whole file names each language's syntax claims, then those ada adds
/// (X-239), compared ignoring ASCII case, as syntect does. Looked up through [`BY_FIRST`].
const EXTENSIONS: &[(Lang, &[&str])] = &[
    (
        Lang::Json,
        &[
            "json",
            "sublime-settings",
            "sublime-menu",
            "sublime-keymap",
            "sublime-mousemap",
            "sublime-theme",
            "sublime-build",
            "sublime-project",
            "sublime-completions",
            "sublime-commands",
            "sublime-macro",
            "sublime-color-scheme",
            "ipynb",
            "pipfile.lock",
        ],
    ),
    (Lang::Log, &["log"]),
    (
        Lang::Makefile,
        &[
            "make",
            "gnumakefile",
            "makefile",
            "makefile.am",
            "makefile.in",
            "ocamlmakefile",
            "mak",
            "mk",
        ],
    ),
    (
        Lang::Bash,
        &[
            "sh",
            "bash",
            "zsh",
            "ash",
            ".bash_aliases",
            ".bash_completions",
            ".bash_functions",
            ".bash_login",
            ".bash_logout",
            ".bash_profile",
            ".bash_variables",
            ".bashrc",
            ".profile",
            ".textmate_init",
            ".zlogin",
            ".zlogout",
            ".zprofile",
            ".zshenv",
            ".zshrc",
            "pkgbuild",
            "ebuild",
            "eclass",
        ],
    ),
    (Lang::Diff, &["diff", "patch"]),
    (Lang::Manpage, &["man"]),
    (Lang::Markdown, &["md", "mdown", "markdown", "markdn"]),
    (
        Lang::Ini,
        &[
            "ini",
            "inf",
            "reg",
            "lng",
            "cfg",
            "desktop",
            "url",
            ".editorconfig",
            ".coveragerc",
            ".pylintrc",
            ".gitlint",
            ".hgrc",
            "hgrc",
        ],
    ),
    (
        Lang::Toml,
        &[
            "toml",
            "tml",
            "cargo.lock",
            "gopkg.lock",
            "pipfile",
            "pdm.lock",
            "poetry.lock",
            "uv.lock",
        ],
    ),
    (
        Lang::Xml,
        &[
            "xml", "xsd", "xslt", "tld", "dtml", "rng", "rss", "opml", "svg", "xaml",
        ],
    ),
    (Lang::Yaml, &["yaml", "yml", "sublime-syntax"]),
    (Lang::Dockerfile, &["dockerfile", ".dockerfile"]),
    (Lang::Properties, &["properties"]),
    (
        Lang::DotEnv,
        &[
            ".env",
            ".env.dist",
            ".env.local",
            ".env.sample",
            ".env.example",
            ".env.template",
            ".env.test",
            ".env.test.local",
            ".env.testing",
            ".env.dev",
            ".env.development",
            ".env.development.local",
            ".env.prod",
            ".env.production",
            ".env.production.local",
            ".env.dusk.local",
            ".env.staging",
            ".env.default",
            ".env.defaults",
            ".envrc",
            ".flaskenv",
            "env",
            "env.example",
            "env.sample",
            "env.template",
        ],
    ),
    (Lang::GitIgnore, &["exclude", "gitignore", ".gitignore"]),
    (
        Lang::GitAttributes,
        &["attributes", "gitattributes", ".gitattributes"],
    ),
    (Lang::GitMailmap, &[".mailmap", "mailmap"]),
    (Lang::GitLink, &[".git"]),
    (
        Lang::GitConfig,
        &["gitconfig", ".gitconfig", ".gitmodules", ".lfsconfig"],
    ),
    (Lang::Fstab, &["fstab", "crypttab", "mtab"]),
    (Lang::PkgConfig, &["pc"]),
    (Lang::KnownHosts, &["known_hosts", "known_hosts.old"]),
    (Lang::SshConfig, &["ssh_config"]),
    (Lang::SshdConfig, &["sshd_config"]),
    (Lang::Crontab, &["tab", "crontab", "cron.d"]),
    (
        Lang::Nginx,
        &[
            "conf.erb",
            "conf",
            "nginx.conf",
            "mime.types",
            "fastcgi_params",
            "scgi_params",
            "uwsgi_params",
        ],
    ),
    (Lang::Rust, &["rs"]),
    (Lang::Kotlin, &["kt", "kts"]),
    (Lang::Java, &["java", "bsh"]),
    (
        Lang::Cpp,
        &[
            "cpp", "cc", "cp", "cxx", "c++", "hh", "hpp", "hxx", "h++", "inl", "ipp",
        ],
    ),
    (Lang::C, &["c"]),
    (Lang::ObjC, &["m", "h"]),
    (Lang::ObjCpp, &["mm"]),
    (Lang::CMakeCHeader, &["h.in"]),
    (
        Lang::CMakeCppHeader,
        &["hh.in", "hpp.in", "hxx.in", "h++.in"],
    ),
    (Lang::CSharp, &["cs", "csx"]),
    (Lang::Go, &["go"]),
    (Lang::X86Asm, &["yasm", "nasm", "asm", "inc", "mac"]),
    (Lang::ArmAsm, &["s"]),
    (Lang::Z80Asm, &["z80", "zmac"]),
    (Lang::Mos6502Asm, &["a65", "ca65", "dasm", "acme"]),
    (Lang::M68kAsm, &["x68", "68k"]),
    (
        Lang::JavaScript,
        &["js", "mjs", "jsx", "babel", "es6", "cjs"],
    ),
    (Lang::TypeScript, &["ts", "mts", "cts"]),
    (Lang::TypeScriptReact, &["tsx"]),
    (
        Lang::Python,
        &[
            "py",
            "py3",
            "pyw",
            "pyi",
            "pyx",
            "pyx.in",
            "pxd",
            "pxd.in",
            "pxi",
            "pxi.in",
            "rpy",
            "cpy",
            "sconstruct",
            "sconscript",
            "gyp",
            "gypi",
            "snakefile",
            "vpy",
            "wscript",
            "bazel",
            "bzl",
        ],
    ),
    (Lang::Lua, &["lua"]),
    (
        Lang::Php,
        &[
            "php", "php3", "php4", "php5", "php7", "phps", "phpt", "phtml",
        ],
    ),
    (Lang::Swift, &["swift"]),
    (Lang::CMake, &["cmakelists.txt", "cmake"]),
    (Lang::CMakeCache, &["cmakecache.txt"]),
    (Lang::Terraform, &["tf", "tfvars", "hcl"]),
    (Lang::Nix, &["nix"]),
    (Lang::Scala, &["scala", "sbt", "sc"]),
    (Lang::Groovy, &["groovy", "gvy", "gradle", "jenkinsfile"]),
    (Lang::Dart, &["dart"]),
    (Lang::Perl, &["pl", "pm", "pmc", "pod", "t"]),
    (Lang::R, &["r", "rprofile"]),
    (Lang::Zig, &["zig", "zon"]),
    (Lang::Protobuf, &["proto", "protobuf", "protodevel"]),
    (
        Lang::TextProto,
        &[
            "pb.txt",
            "proto.text",
            "textpb",
            "pbtxt",
            "prototxt",
            "textproto",
        ],
    ),
    (Lang::Vue, &["vue"]),
    (Lang::Svelte, &["svelte", "svlt"]),
    (Lang::Http, &["http"]),
    (Lang::GraphQL, &["graphql", "graphqls", "gql"]),
    (Lang::Fish, &["fish"]),
    (Lang::Batch, &["bat", "cmd"]),
    (Lang::Awk, &["awk"]),
    (Lang::Jq, &["jq"]),
    (Lang::Haskell, &["hs"]),
    (Lang::LiterateHaskell, &["lhs"]),
    (Lang::Elixir, &["ex", "exs"]),
    (
        Lang::Ruby,
        &[
            "rb",
            "Appfile",
            "Appraisals",
            "Berksfile",
            "Brewfile",
            "capfile",
            "cgi",
            "Cheffile",
            "config.ru",
            "Deliverfile",
            "Fastfile",
            "fcgi",
            "Gemfile",
            "gemspec",
            "Guardfile",
            "irbrc",
            "jbuilder",
            "Podfile",
            "podspec",
            "prawn",
            "rabl",
            "rake",
            "Rakefile",
            "Rantfile",
            "rbx",
            "rjs",
            "ruby.rail",
            "Scanfile",
            "simplecov",
            "Snapfile",
            "thor",
            "Thorfile",
            "Vagrantfile",
        ],
    ),
    (Lang::Sql, &["sql", "ddl", "dml"]),
    (Lang::PowerShell, &["ps1", "psm1", "psd1"]),
    (Lang::Css, &["css", "css.erb", "css.liquid"]),
    (Lang::Scss, &["scss"]),
    (Lang::Html, &["html", "htm", "shtml", "xhtml"]),
    (
        Lang::Lisp,
        &["lisp", "cl", "clisp", "l", "mud", "lsp", "fasl"],
    ),
    (Lang::EmacsLisp, &["el"]),
    (Lang::Scheme, &["scm", "ss", "sld"]),
    (Lang::Racket, &["rkt"]),
    (Lang::Clojure, &["clj", "cljc", "cljs", "edn"]),
    // ada's own from here (X-239): what bat maps outside its syntax set, and what neither knows.
    // Left out, where another reading is as common: `.sls` (Salt's, R6RS'), `.gsh` (GLSL's,
    // Groovy's), `.bb` (BitBake's, Babashka's), `.link` (saved URLs, systemd's), `.config`
    (
        Lang::Xml,
        &[
            "csproj",
            "fsproj",
            "vbproj",
            "vcxproj",
            "props",
            "targets",
            "slnx",
            "nuspec",
            "resx",
            "app.config",
            "web.config",
            "nuget.config",
            "packages.config",
            "xsl",
            "wsdl",
            "plist",
            "xib",
            "storyboard",
            "pom",
        ],
    ),
    (
        Lang::Json,
        &[
            "geojson",
            "ndjson",
            "jsonld",
            "sarif",
            "code-workspace",
            "webmanifest",
            "har",
            "avsc",
            // the set's `JSON (Terraform)`, which ada would show plain
            "tfstate",
            "flake.lock",
            "composer.lock",
            "deno.lock",
            ".babelrc",
            ".swcrc",
        ],
    ),
    (
        Lang::Yaml,
        &[
            ".clang-format",
            ".clang-tidy",
            ".clangd",
            // most of these two are JSON, which is YAML too
            ".prettierrc",
            ".eslintrc",
            ".yamllint",
            "cff",
        ],
    ),
    // systemd's units
    (
        Lang::Ini,
        &[
            "service",
            "socket",
            "timer",
            "target",
            "path",
            "mount",
            "automount",
            "swap",
            "slice",
            "network",
            "netdev",
            "nspawn",
        ],
    ),
    (
        Lang::Cpp,
        &[
            "tcc", "tpp", "txx", "cppm", "ixx", "ccm", "cxxm", "mpp", "ino", "cu", "cuh",
        ],
    ),
    (
        Lang::Bash,
        &[
            "ksh",
            "bats",
            "apkbuild",
            ".xprofile",
            ".xinitrc",
            ".xsession",
        ],
    ),
    // `just`'s recipes hold a shell's lines, as make's do
    (Lang::Makefile, &["kbuild", "justfile", ".justfile", "just"]),
    (Lang::Dockerfile, &["containerfile"]),
    (Lang::Markdown, &["mdx"]),
    (Lang::Scala, &["mill"]),
    (Lang::Groovy, &["gy", "nf", "nextflow.config"]),
    // `jshell`'s, and Processing's sketches
    (Lang::Java, &["jsh", "pde"]),
    (Lang::Haskell, &["hs-boot", "hsc", "hsig"]),
    (Lang::Lisp, &["asd"]),
    (Lang::Scheme, &["sps"]),
    (Lang::Racket, &["rktd", "rktl"]),
    (Lang::Elixir, &["mix.lock"]),
    // Starlark, Python's look-alike; `BUILD` is `is_bazel_build`'s
    (Lang::Python, &["star", "tiltfile"]),
    (Lang::Ruby, &["ru", "rbi"]),
    (Lang::Lua, &["luau", "rockspec", ".luacheckrc"]),
    (Lang::Perl, &["psgi", "cpanfile"]),
    (Lang::Sql, &["mysql", "psql", "pgsql"]),
    (Lang::Terraform, &["tofu", "nomad"]),
    (Lang::Css, &["pcss", "postcss"]),
    (Lang::GraphQL, &["gqls"]),
    (Lang::Awk, &["gawk", "mawk", "nawk"]),
];

/// Each language's [`Lang::name`] and [`Lang::label`], in [`Lang::ALL`]'s order, so that a
/// search by name compares strings in a loop, with no call for each language (X-175).
const NAME_LIST: [(&str, &str); Lang::ALL.len()] = {
    let mut names = [("", ""); Lang::ALL.len()];
    let mut i = 0;
    while i < names.len() {
        let l = Lang::ALL[i];
        names[i] = (l.name(), l.label());
        i += 1;
    }
    names
};
crate::strs!(static NAMES = strs::firsts::<{ Lang::ALL.len() }>(&NAME_LIST));
crate::strs!(static LABELS = strs::seconds::<{ Lang::ALL.len() }>(&NAME_LIST));

crate::strs!(static ALIAS_NAMES = strs::firsts::<{ ALIASES.len() }>(ALIASES));
crate::strs!(static ALIAS_TOKENS = strs::seconds::<{ ALIASES.len() }>(ALIASES));

/// How many extensions and names [`EXTENSIONS`] holds.
const EXTENSION_COUNT: usize = {
    let (mut n, mut i) = (0, 0);
    while i < EXTENSIONS.len() {
        n += EXTENSIONS[i].1.len();
        i += 1;
    }
    n
};

/// [`EXTENSIONS`]' names, each with its language, grouped by their first byte in lowercase and in
/// the table's order within a group, and where each byte's group starts (the next byte's start its end): a
/// lookup compares the names of its first byte's group alone (X-175: a search through the whole
/// table, and through it again for the extension of a name it didn't find, was 6% of Diff's time in
/// ada, where each file's header names a language). Built when compiled, and read from the tables after it.
const BY_FIRST: ([(Lang, &str); EXTENSION_COUNT], [u16; 257]) = {
    // the names of each first byte, then where each group starts
    let mut starts = [0u16; 257];
    let mut t = 0;
    while t < EXTENSIONS.len() {
        let mut e = 0;
        while e < EXTENSIONS[t].1.len() {
            starts[EXTENSIONS[t].1[e].as_bytes()[0].to_ascii_lowercase() as usize + 1] += 1;
            e += 1;
        }
        t += 1;
    }
    let mut b = 1;
    while b < 257 {
        starts[b] += starts[b - 1];
        b += 1;
    }
    // each name into its group's next place, in the table's order
    let mut next = starts;
    let mut names = [(Lang::Json, ""); EXTENSION_COUNT];
    let mut t = 0;
    while t < EXTENSIONS.len() {
        let (lang, exts) = EXTENSIONS[t];
        let mut e = 0;
        while e < exts.len() {
            let first = exts[e].as_bytes()[0].to_ascii_lowercase() as usize;
            names[next[first] as usize] = (lang, exts[e]);
            next[first] += 1;
            e += 1;
        }
        t += 1;
    }
    (names, starts)
};

/// [`BY_FIRST`]'s names, their languages, and where each first byte's group starts.
const EXT_LIST: [&str; EXTENSION_COUNT] = {
    let mut names = [""; EXTENSION_COUNT];
    let mut i = 0;
    while i < names.len() {
        names[i] = BY_FIRST.0[i].1;
        i += 1;
    }
    names
};
crate::strs!(static EXT_NAMES = EXT_LIST);
static EXT_LANGS: [Lang; EXTENSION_COUNT] = {
    let mut langs = [Lang::Json; EXTENSION_COUNT];
    let mut i = 0;
    while i < langs.len() {
        langs[i] = BY_FIRST.0[i].0;
        i += 1;
    }
    langs
};
static EXT_STARTS: [u16; 257] = BY_FIRST.1;

impl Lang {
    /// Every language, in no promised order.
    pub const ALL: &'static [Lang] = &[
        Lang::Json,
        Lang::Log,
        Lang::Makefile,
        Lang::Bash,
        Lang::Diff,
        Lang::Manpage,
        Lang::Markdown,
        Lang::Ini,
        Lang::Toml,
        Lang::Xml,
        Lang::Yaml,
        Lang::Dockerfile,
        Lang::Properties,
        Lang::DotEnv,
        Lang::GitIgnore,
        Lang::GitAttributes,
        Lang::GitMailmap,
        Lang::GitLink,
        Lang::GitConfig,
        Lang::Fstab,
        Lang::PkgConfig,
        Lang::KnownHosts,
        Lang::SshConfig,
        Lang::SshdConfig,
        Lang::Crontab,
        Lang::Nginx,
        Lang::Rust,
        Lang::Kotlin,
        Lang::Java,
        Lang::Cpp,
        Lang::C,
        Lang::ObjC,
        Lang::ObjCpp,
        Lang::CMakeCHeader,
        Lang::CMakeCppHeader,
        Lang::CSharp,
        Lang::Go,
        Lang::X86Asm,
        Lang::ArmAsm,
        Lang::RiscvAsm,
        Lang::MipsAsm,
        Lang::Z80Asm,
        Lang::Mos6502Asm,
        Lang::M68kAsm,
        Lang::Python,
        Lang::Lua,
        Lang::Php,
        Lang::Swift,
        Lang::CMake,
        Lang::CMakeCache,
        Lang::Terraform,
        Lang::Nix,
        Lang::Scala,
        Lang::Groovy,
        Lang::Dart,
        Lang::Perl,
        Lang::R,
        Lang::Zig,
        Lang::Protobuf,
        Lang::TextProto,
        Lang::Vue,
        Lang::Svelte,
        Lang::Http,
        Lang::GraphQL,
        Lang::Fish,
        Lang::Batch,
        Lang::Awk,
        Lang::Jq,
        Lang::Haskell,
        Lang::LiterateHaskell,
        Lang::Elixir,
        Lang::Ruby,
        Lang::JavaScript,
        Lang::Sql,
        Lang::PowerShell,
        Lang::TypeScript,
        Lang::TypeScriptReact,
        Lang::Css,
        Lang::Scss,
        Lang::Html,
        Lang::Lisp,
        Lang::EmacsLisp,
        Lang::Scheme,
        Lang::Racket,
        Lang::Clojure,
    ];

    /// The name of the syntax it stands in for, as bat's syntax set names it (`Rust`,
    /// `Bourne Again Shell (bash)`). Emacs Lisp's and Scheme's are `Lisp`'s.
    pub const fn name(self) -> &'static str {
        match self {
            Lang::Json => "JSON",
            Lang::Log => "log",
            Lang::Makefile => "Makefile",
            Lang::Bash => "Bourne Again Shell (bash)",
            Lang::Diff => "Diff",
            Lang::Manpage => "Manpage",
            Lang::Markdown => "Markdown",
            Lang::Ini => "INI",
            Lang::Toml => "TOML",
            Lang::Xml => "XML",
            Lang::Yaml => "YAML",
            Lang::Dockerfile => "Dockerfile",
            Lang::Properties => "Java Properties",
            Lang::DotEnv => "DotENV",
            Lang::GitIgnore => "Git Ignore",
            Lang::GitAttributes => "Git Attributes",
            Lang::GitMailmap => "Git Mailmap",
            Lang::GitLink => "Git Link",
            Lang::GitConfig => "Git Config",
            Lang::Fstab => "fstab",
            Lang::PkgConfig => "pkg-config",
            Lang::KnownHosts => "Known Hosts",
            Lang::SshConfig => "SSH Config",
            Lang::SshdConfig => "SSHD Config",
            Lang::Crontab => "Crontab",
            Lang::Nginx => "nginx",
            Lang::Rust => "Rust",
            Lang::Kotlin => "Kotlin",
            Lang::Java => "Java",
            Lang::Cpp => "C++",
            Lang::C => "C",
            Lang::ObjC => "Objective-C",
            Lang::ObjCpp => "Objective-C++",
            Lang::CMakeCHeader => "CMake C Header",
            Lang::CMakeCppHeader => "CMake C++ Header",
            Lang::CSharp => "C#",
            Lang::Go => "Go",
            Lang::X86Asm => "x86_64 Assembly",
            Lang::ArmAsm => "ARM Assembly",
            Lang::RiscvAsm => "RISC-V Assembly",
            Lang::MipsAsm => "MIPS Assembly",
            Lang::Z80Asm => "Z80 Assembly",
            Lang::Mos6502Asm => "6502 Assembly",
            Lang::M68kAsm => "68k Assembly",
            Lang::Python => "Python",
            Lang::Lua => "Lua",
            Lang::Php => "PHP",
            Lang::Swift => "Swift",
            Lang::CMake => "CMake",
            Lang::CMakeCache => "CMakeCache",
            Lang::Terraform => "Terraform",
            Lang::Nix => "Nix",
            Lang::Scala => "Scala",
            Lang::Groovy => "Groovy",
            Lang::Dart => "Dart",
            Lang::Perl => "Perl",
            Lang::R => "R",
            Lang::Zig => "Zig",
            Lang::Protobuf => "Protocol Buffer",
            Lang::TextProto => "Protocol Buffer (TEXT)",
            Lang::Vue => "Vue Component",
            Lang::Svelte => "Svelte",
            Lang::Http => "HTTP Request and Response",
            Lang::GraphQL => "GraphQL",
            Lang::Fish => "Fish",
            Lang::Batch => "Batch File",
            Lang::Awk => "AWK",
            Lang::Jq => "JQ",
            Lang::Haskell => "Haskell",
            Lang::LiterateHaskell => "Literate Haskell",
            Lang::Elixir => "Elixir",
            Lang::Ruby => "Ruby",
            Lang::Sql => "SQL",
            Lang::PowerShell => "PowerShell",
            Lang::JavaScript => "JavaScript (Babel)",
            Lang::TypeScript => "TypeScript",
            Lang::TypeScriptReact => "TypeScriptReact",
            Lang::Css => "CSS",
            Lang::Scss => "SCSS",
            Lang::Html => "HTML",
            Lang::Lisp | Lang::EmacsLisp | Lang::Scheme => "Lisp",
            Lang::Racket => "Racket",
            Lang::Clojure => "Clojure",
        }
    }

    /// The name ada gives a whole file in it, and `-l`: [`Lang::name`], but Emacs Lisp's and
    /// Scheme's own, which lead back to them ([`Lang::from_token`]) where `Lisp` would give
    /// Common Lisp's reading.
    #[doc(hidden)]
    pub const fn label(self) -> &'static str {
        match self {
            Lang::EmacsLisp => "Emacs Lisp",
            Lang::Scheme => "Scheme",
            _ => self.name(),
        }
    }

    /// The scope a whole block is in, as bat's grammar names it.
    pub fn base(self) -> &'static str {
        match self {
            Lang::Json => "source.json",
            Lang::Log => "text.log",
            Lang::Makefile => "source.makefile",
            Lang::Bash => "source.shell.bash",
            Lang::Diff => "source.diff",
            Lang::Manpage => "source.man",
            Lang::Markdown => "text.html.markdown",
            Lang::Ini => "source.ini",
            Lang::Toml => "source.toml",
            Lang::Xml => "text.xml",
            Lang::Yaml => "source.yaml",
            Lang::Dockerfile => "source.dockerfile",
            Lang::Properties => "source.java-props",
            Lang::DotEnv => "source.env",
            Lang::GitIgnore => "text.git.ignore",
            Lang::GitAttributes => "text.git.attributes",
            Lang::GitMailmap => "text.git.mailmap",
            Lang::GitLink => "text.git.link",
            Lang::GitConfig => "text.git.config",
            Lang::Fstab => "source.fstab",
            Lang::PkgConfig => "source.pkgconfig",
            Lang::KnownHosts => "text.known_hosts",
            Lang::SshConfig => "source.ssh_config",
            Lang::SshdConfig => "source.sshd_config",
            Lang::Crontab => "source.crontab",
            Lang::Nginx => "source.nginx",
            Lang::Rust => "source.rust",
            Lang::Kotlin => "source.Kotlin",
            Lang::Java => "source.java",
            Lang::Cpp => "source.c++",
            Lang::C => "source.c",
            Lang::ObjC => "source.objc",
            Lang::ObjCpp => "source.objc++",
            Lang::CMakeCHeader => "source.cmake.config.c",
            Lang::CMakeCppHeader => "source.cmake.config.c++",
            Lang::CSharp => "source.cs",
            Lang::Go => "source.go",
            Lang::X86Asm => "source.asm.x86_64",
            Lang::ArmAsm => "source.arm",
            Lang::RiscvAsm => "source.asm.riscv",
            Lang::MipsAsm => "source.asm.mips",
            Lang::Z80Asm => "source.asm.z80",
            Lang::Mos6502Asm => "source.asm.6502",
            Lang::M68kAsm => "source.asm.m68k",
            Lang::Python => "source.python",
            Lang::Lua => "source.lua",
            Lang::Php => "embedding.php",
            Lang::Swift => "source.swift",
            Lang::CMake => "source.cmake",
            Lang::CMakeCache => "source.cmakecache",
            Lang::Terraform => "source.terraform",
            Lang::Nix => "source.nix",
            Lang::Scala => "source.scala",
            Lang::Groovy => "source.groovy",
            Lang::Dart => "source.dart",
            Lang::Perl => "source.perl",
            Lang::R => "source.r",
            Lang::Zig => "source.zig",
            Lang::Protobuf => "source.proto",
            Lang::TextProto => "text.prototxt",
            Lang::Vue => "text.html.vue",
            Lang::Svelte => "text.html.svelte",
            Lang::Http => "text.http-request-response",
            Lang::GraphQL => "source.graphql",
            Lang::Fish => "source.shell.fish",
            Lang::Batch => "source.dosbatch",
            Lang::Awk => "source.awk",
            Lang::Jq => "source.jq",
            Lang::Haskell => "source.haskell",
            Lang::LiterateHaskell => "text.tex.latex.haskell",
            Lang::Elixir => "source.elixir",
            Lang::Ruby => "source.ruby",
            Lang::Sql => "source.sql",
            Lang::PowerShell => "source.powershell",
            Lang::JavaScript => "source.js",
            Lang::TypeScript => "source.ts",
            Lang::TypeScriptReact => "source.tsx",
            Lang::Css => "source.css",
            Lang::Scss => "source.scss",
            Lang::Html => "text.html.basic",
            Lang::Lisp | Lang::EmacsLisp | Lang::Scheme => "source.lisp",
            Lang::Racket => "source.racket",
            Lang::Clojure => "source.clojure",
        }
    }

    /// How many kinds a line lexer's language has ([`crate::Span::kind`]), each with scopes
    /// ([`Lang::scopes`]); 0 for the scanners, whose kinds aren't a list.
    #[doc(hidden)]
    pub fn kind_count(self) -> u16 {
        let n = match self {
            Lang::Diff => crate::diff::KINDS.len(),
            Lang::Ini => crate::ini::KINDS.len(),
            Lang::Fstab => crate::fstab::KINDS.len(),
            Lang::PkgConfig => crate::pkgconfig::KINDS.len(),
            Lang::CMakeCache => crate::cmake_cache::KINDS.len(),
            Lang::KnownHosts => crate::known_hosts::KINDS.len(),
            Lang::Json => crate::json::KINDS.len(),
            Lang::Log => crate::logs::KINDS.len(),
            _ => 0,
        };
        n as u16
    }

    /// The scopes under [`Lang::base`] a kind of [`crate::lex`]'s spans carries, outermost
    /// first; none for a kind no span has had.
    pub fn scopes(self, kind: u16) -> Vec<&'static str> {
        match self {
            Lang::Toml => crate::toml_scan::scopes(kind),
            Lang::Yaml => crate::yaml_scan::scopes(kind),
            Lang::Xml => crate::xml_scan::scopes(kind),
            Lang::Rust => crate::rust::scopes(kind),
            Lang::Kotlin => crate::kotlin::scopes(kind),
            Lang::Java => crate::java::scopes(kind),
            Lang::Cpp => crate::cc::scopes(kind),
            Lang::C => crate::cc::scopes_c(kind),
            Lang::ObjC => crate::cc::scopes_objc(kind),
            Lang::ObjCpp => crate::cc::scopes_objcpp(kind),
            Lang::CMakeCHeader => crate::cc::scopes_cmake_c(kind),
            Lang::CMakeCppHeader => crate::cc::scopes_cmake_cpp(kind),
            Lang::CSharp => crate::cs::scopes(kind),
            Lang::Go => crate::go::scopes(kind),
            Lang::X86Asm
            | Lang::ArmAsm
            | Lang::RiscvAsm
            | Lang::MipsAsm
            | Lang::Z80Asm
            | Lang::Mos6502Asm
            | Lang::M68kAsm => crate::asm::scopes(kind),
            Lang::Python => crate::python::scopes(kind),
            Lang::Lua => crate::lua::scopes(kind),
            Lang::Php => crate::php::scopes(kind),
            Lang::Swift => crate::swift::scopes(kind),
            Lang::CMake => crate::cmake::scopes(kind),
            Lang::Terraform => crate::terraform::scopes(kind),
            Lang::Nix => crate::nix::scopes(kind),
            Lang::Scala => crate::scala::scopes(kind),
            Lang::Groovy => crate::groovy::scopes(kind),
            Lang::Dart => crate::dart::scopes(kind),
            Lang::Perl => crate::perl::scopes(kind),
            Lang::R => crate::r::scopes(kind),
            Lang::Zig => crate::zig::scopes(kind),
            Lang::Protobuf | Lang::TextProto => crate::proto::scopes(kind),
            Lang::Vue | Lang::Svelte => crate::sfc::scopes(kind),
            Lang::Http => crate::http::scopes(kind),
            Lang::GraphQL => crate::graphql::scopes(kind),
            Lang::Fish => crate::fish::scopes(kind),
            Lang::Batch => crate::batch::scopes(kind),
            Lang::Awk => crate::awk::scopes(kind),
            Lang::Jq => crate::jq::scopes(kind),
            Lang::Haskell | Lang::LiterateHaskell => crate::haskell::scopes(kind),
            Lang::Elixir => crate::elixir::scopes(kind),
            Lang::Ruby => crate::ruby::scopes(kind),
            Lang::Sql => crate::sql::scopes(kind),
            Lang::PowerShell => crate::powershell::scopes(kind),
            Lang::JavaScript => crate::javascript::scopes(kind),
            Lang::TypeScript => crate::typescript::scopes(kind, false),
            Lang::TypeScriptReact => crate::typescript::scopes(kind, true),
            Lang::Css => crate::css::own::scopes(kind),
            Lang::Scss => crate::css::own::scss_scopes(kind),
            Lang::Html => crate::html::scopes(kind),
            Lang::Lisp | Lang::EmacsLisp | Lang::Scheme | Lang::Racket => crate::lisp::scopes(kind),
            Lang::Clojure => crate::lisp::clojure::scopes(kind),
            Lang::DotEnv => crate::dotenv::scopes(kind),
            Lang::GitIgnore | Lang::GitAttributes | Lang::GitMailmap | Lang::GitLink => {
                crate::git::scopes(kind)
            }
            Lang::Bash => crate::bash::scopes(kind),
            Lang::Makefile => crate::bash::make_scopes(kind),
            Lang::Dockerfile => crate::dockerfile::scopes(kind),
            Lang::Properties => crate::properties::scopes(kind),
            Lang::SshConfig => crate::ssh_config::scopes(kind, false),
            Lang::SshdConfig => crate::ssh_config::scopes(kind, true),
            Lang::Crontab => crate::crontab::scopes(kind),
            Lang::GitConfig => crate::git_config::scopes(kind),
            Lang::Nginx => crate::nginx::scopes(kind),
            Lang::Manpage => crate::man::scopes(kind),
            Lang::Markdown => crate::markdown::scopes(kind),
            _ => self
                .listed(usize::from(kind))
                .map_or_else(Vec::new, |s| s.split(' ').collect()),
        }
    }

    /// The scopes, space-separated, of a line lexer's kind `k` ([`Lang::kind_count`]).
    fn listed(self, k: usize) -> Option<&'static str> {
        match self {
            Lang::Diff => crate::diff::KINDS.get(k),
            Lang::Ini => crate::ini::KINDS.get(k),
            Lang::Fstab => crate::fstab::KINDS.get(k),
            Lang::PkgConfig => crate::pkgconfig::KINDS.get(k),
            Lang::CMakeCache => crate::cmake_cache::KINDS.get(k),
            Lang::KnownHosts => crate::known_hosts::KINDS.get(k),
            Lang::Json => crate::json::KINDS.get(k),
            Lang::Log => crate::logs::KINDS.get(k),
            _ => None,
        }
    }

    /// Whether a line's spans never depend on the lines before it, so that lines can be lexed
    /// in any order, on any thread, from `State::default()`.
    pub fn line_by_line(self) -> bool {
        matches!(
            self,
            Lang::Diff
                | Lang::Ini
                | Lang::Log
                | Lang::Fstab
                | Lang::SshConfig
                | Lang::SshdConfig
                | Lang::Crontab
        )
    }

    /// The language a syntax's own name gives, as `find_syntax_by_name` matches it: exactly.
    #[doc(hidden)]
    pub fn from_name(name: &str) -> Option<Lang> {
        NAMES.iter().position(|n| n == name).map(|i| Lang::ALL[i])
    }

    /// The language an extension or a whole file name gives, as `find_syntax_by_extension`
    /// matches it: ignoring ASCII case.
    #[doc(hidden)]
    pub fn from_extension(ext: &str) -> Option<Lang> {
        let first = usize::from(ext.as_bytes().first()?.to_ascii_lowercase());
        (usize::from(EXT_STARTS[first])..usize::from(EXT_STARTS[first + 1]))
            .find(|&i| EXT_NAMES[i].eq_ignore_ascii_case(ext))
            .map(|i| EXT_LANGS[i])
    }

    /// The token a fence language of [`ALIASES`] stands for, ignoring ASCII case.
    #[doc(hidden)]
    pub fn alias(lang: &str) -> Option<&'static str> {
        ALIAS_NAMES
            .iter()
            .position(|alias| alias.eq_ignore_ascii_case(lang))
            .map(|i| &ALIAS_TOKENS[i])
    }

    /// The language a markdown fence's token gives (`json`, `zsh`, `Makefile`): as an extension,
    /// as a syntax's own name, by a few aliases (`golang`, `csharp`), then as a name ignoring
    /// case.
    pub fn from_token(lang: &str) -> Option<Lang> {
        // the extensions first: the one list with an index, and a diff asks for each file's. No
        // name or alias is another language's extension (`names_are_listed_once`)
        if let Some(l) = Lang::from_extension(lang).or_else(|| Lang::from_name(lang)) {
            return Some(l);
        }
        let token = Lang::alias(lang).unwrap_or(lang);
        Lang::from_extension(token).or_else(|| {
            NAMES
                .iter()
                .zip(LABELS.iter())
                .position(|(name, label)| {
                    name.eq_ignore_ascii_case(token) || label.eq_ignore_ascii_case(token)
                })
                .map(|i| Lang::ALL[i])
        })
    }

    /// The language a file's name (not its path) gives, as ada reads one: the whole name
    /// (`Makefile`, `.zshrc`), one named for its use (`Dockerfile.dev`), a CMake template's, then
    /// its extension as a token; failing those, the name without a suffix bat ignores
    /// (`Config.cmake.in`, `Makefile.in`, `setup.py.orig`). A `.conf` is nginx's only where its
    /// name says so ([`Lang::conf_by_path`]).
    pub fn from_file_name(name: &str) -> Option<Lang> {
        if Lang::is_conf(name) {
            return Lang::conf_by_path(name);
        }
        // the extension alone, which a fence's token gives nginx's
        if name.eq_ignore_ascii_case("conf") {
            return None;
        }
        if is_bazel_build(name) {
            return Some(Lang::Python);
        }
        let whole = Lang::from_extension(name).filter(|_| !is_one_of(name, EXTENSION_ONLY));
        if let Some(l) = whole.or_else(|| Lang::by_stem(name)) {
            return Some(l);
        }
        if is_rotated_log(name) {
            return Some(Lang::Log);
        }
        if let Some(l) = Lang::header_template(name).or_else(|| Lang::configured_file(name)) {
            return Some(l);
        }
        // as `Path::extension`: after the last dot, but for a name that only starts with one
        if let Some((stem, ext)) = name.rsplit_once('.')
            && !stem.is_empty()
            && !Lang::is_tag_only(ext)
            && let Some(l) = Lang::from_token(ext)
        {
            return Some(l);
        }
        if is_git_config_family(name) {
            return Some(Lang::GitConfig);
        }
        if is_text_proto(name) {
            return Some(Lang::TextProto);
        }
        if is_rest(name) {
            return Some(Lang::Http);
        }
        Lang::strip_ignored_suffix(name).and_then(Lang::from_file_name)
    }

    /// Whether `ext` names a language as a fence's tag alone, not as a file's extension
    /// (`sqlite`).
    #[doc(hidden)]
    pub fn is_tag_only(ext: &str) -> bool {
        is_one_of(ext, TAG_ONLY)
    }

    /// The language of a file named for its use after a dot (X-239): its stem's of [`STEMS`],
    /// but where the extension says what the text is. For any stem that's a data or text format
    /// (`Dockerfile.json`, `Makefile.toml`), for a makefile a language too (`Makefile.PL`), but
    /// for the words make's files use for their own: assembly's `.inc` and `.mac`, a systemd
    /// unit's `.target`.
    fn by_stem(name: &str) -> Option<Lang> {
        // the first byte first: a diff asks this of every file's name
        if !matches!(
            name.as_bytes().first()?,
            b'C' | b'D' | b'G' | b'J' | b'K' | b'M' | b'm'
        ) {
            return None;
        }
        let (stem, rest) = name.split_once('.')?;
        let &(_, lang) = STEMS.iter().find(|(s, _)| *s == stem)?;
        let ext = rest.rsplit('.').next().unwrap_or(rest);
        let text = ["txt", "out", "adoc", "rst", "license", "dockerignore"];
        if ext.is_empty() || is_one_of(ext, &text) {
            return None;
        }
        let says = Lang::from_token(ext).is_some_and(|l| match l {
            Lang::Json
            | Lang::Yaml
            | Lang::Toml
            | Lang::Xml
            | Lang::Html
            | Lang::Markdown
            | Lang::Log
            | Lang::Diff => true,
            Lang::X86Asm | Lang::Ini => false,
            _ => lang == Lang::Makefile,
        });
        (!says).then_some(lang)
    }

    /// `name` without the suffix bat ignores at its end, if it has one ([`IGNORED_SUFFIXES`]):
    /// bat names such a file by the rest when neither its whole name nor its extension names
    /// it, and strips again from the rest (`x.py.in.bak`). As bat, ASCII case counts.
    #[doc(hidden)]
    pub fn strip_ignored_suffix(name: &str) -> Option<&str> {
        IGNORED_SUFFIXES
            .iter()
            .find_map(|s| name.strip_suffix(s))
            .filter(|rest| !rest.is_empty())
    }

    /// Whether `name` is a `.conf`'s, an extension most programs' configuration has: it names no
    /// language ([`Lang::conf_by_path`]).
    #[doc(hidden)]
    pub fn is_conf(name: &str) -> bool {
        name.rsplit_once('.')
            .is_some_and(|(stem, ext)| !stem.is_empty() && ext.eq_ignore_ascii_case("conf"))
    }

    /// The language of the `.conf` at `path`, by its name and directories, as bat names one
    /// (HL-022; its syntax set gives nginx every `.conf`, which bat's own mappings take back):
    /// nginx's with `nginx` in its name, or under `nginx/`, or under `sites-available/` and
    /// `sites-enabled/` where they aren't Apache's; OpenSSH's in `sshd_config.d/` and
    /// `ssh_config.d/`. `None` for any other `.conf`, whose text may say, and for a file of
    /// another name.
    #[doc(hidden)]
    pub fn conf_by_path(path: &str) -> Option<Lang> {
        let mut parts = path.rsplit(['/', '\\']);
        let name = parts.next().filter(|n| Lang::is_conf(n))?;
        let dirs = parts.map(str::to_ascii_lowercase);
        let mut sites = false;
        // a program's drop-ins are in its own format, whatever they are named for
        // (`tmpfiles.d/nginx.conf`)
        let mut drop_in = false;
        for (i, dir) in dirs.enumerate() {
            match dir.as_str() {
                "sshd_config.d" => return Some(Lang::SshdConfig),
                "ssh_config.d" => return Some(Lang::SshConfig),
                "nginx" => return Some(Lang::Nginx),
                "apache" | "apache2" | "httpd" => return None,
                "sites-available" | "sites-enabled" => sites = true,
                d => drop_in |= i == 0 && d != "conf.d" && d.ends_with(".d"),
            }
        }
        let named = !drop_in && name.to_ascii_lowercase().contains("nginx");
        (named || sites).then_some(Lang::Nginx)
    }

    /// The language of a header (`.h`) whose text starts with `text`, one of C, C++, Objective-C
    /// and Objective-C++, by the words in its first 64 KB (X-134): bat's set names every `.h`
    /// Objective-C, its last claimant.
    #[doc(hidden)]
    pub fn for_header(text: &[u8]) -> Lang {
        crate::header::language(text)
    }

    /// The language of an assembly file whose text starts with `text` (X-171, X-181, X-183):
    /// x86's, ARM's, RISC-V's, MIPS's, Z80's, 6502's or 68k's by the registers, mnemonics and
    /// directives it names, `default` (its name's, [`Lang::assembly_by_text`]) where the text
    /// doesn't say.
    pub fn for_assembly(text: &[u8], default: Lang) -> Lang {
        crate::asm::sniff::language(text, default)
    }

    /// The language of a `.i` file whose text starts with `text` (X-186): 68k's where its text
    /// votes for 68k as much as for any architecture, else `None` (plain). The Amiga's and the
    /// Atari ST's assembly includes take the name (the NDK's `exec/types.i`), but so do SWIG's
    /// interfaces and `gcc -E`'s output, whose `%include` and `extern` would read as x86's.
    pub fn for_include(text: &[u8]) -> Option<Lang> {
        crate::asm::sniff::include(text)
    }

    /// Whether `name` is a `.i` file's ([`Lang::for_include`]).
    pub fn is_include(name: &str) -> bool {
        name.rsplit_once('.')
            .is_some_and(|(stem, ext)| !stem.is_empty() && ext.eq_ignore_ascii_case("i"))
    }

    /// [`Lang::for_assembly`]'s votes for `text`, by architecture (x86, ARM, RISC-V, MIPS, Z80,
    /// 6502, 68k); `None` where NASM's preprocessor decides x86's: for checks of the sniff (X-181).
    #[doc(hidden)]
    pub fn assembly_votes(text: &[u8]) -> Option<[u32; 7]> {
        crate::asm::sniff::votes(text)
    }

    /// The architecture the last of `path`'s directories names, its file's name aside, as
    /// projects keep each architecture's assembly apart (`arch/x86/`, `sysdeps/aarch64/`,
    /// `src/arm/64/`): an assembly file's where its text doesn't say ([`Lang::for_assembly`]'s
    /// `default`, before its name's; X-180).
    pub fn assembly_by_dir(path: &str) -> Option<Lang> {
        path.rsplit(['/', '\\']).skip(1).find_map(|dir| {
            let d = dir.to_ascii_lowercase();
            match d.as_str() {
                "x86" | "x86_64" | "x86-64" | "x64" | "amd64" | "i386" | "i486" | "i586"
                | "i686" | "ia32" => Some(Lang::X86Asm),
                "arm" | "arm32" | "arm64" | "aarch64" | "aarch32" | "armv7" | "armv8" | "thumb"
                | "thumb2" => Some(Lang::ArmAsm),
                "riscv" | "riscv32" | "riscv64" | "risc-v" => Some(Lang::RiscvAsm),
                "mips" | "mips32" | "mips64" => Some(Lang::MipsAsm),
                "z80" | "gbz80" | "sm83" => Some(Lang::Z80Asm),
                "6502" | "65c02" | "65816" | "mos6502" => Some(Lang::Mos6502Asm),
                "m68k" | "68k" | "m68000" | "68000" | "mc68000" | "m68knommu" | "coldfire" => {
                    Some(Lang::M68kAsm)
                }
                // riscv-tests' and the architecture tests' `rv64ui/`, `rv32i_m/`
                _ if (d.starts_with("rv32") || d.starts_with("rv64"))
                    && d[4..].bytes().all(|c| c.is_ascii_alphabetic() || c == b'_') =>
                {
                    Some(Lang::RiscvAsm)
                }
                _ => None,
            }
        })
    }

    /// Where a file's name is one whose architecture [`Lang::for_assembly`] decides from its text
    /// (`.s` and `.S`, which bat's set names ARM's, `.asm` and `.inc` x86's), the language the
    /// name gives; `None` for any other name.
    pub fn assembly_by_text(name: &str) -> Option<Lang> {
        let (stem, ext) = name.rsplit_once('.')?;
        // a makefile's part is make's (`Makefile.inc`)
        if stem.is_empty() || Lang::by_stem(name).is_some() {
            return None;
        }
        if ext.eq_ignore_ascii_case("s") {
            Some(Lang::ArmAsm)
        } else if ext.eq_ignore_ascii_case("asm") || ext.eq_ignore_ascii_case("inc") {
            Some(Lang::X86Asm)
        } else {
            None
        }
    }

    /// Whether it's one of the architectures' assembly [`Lang::for_assembly`] chooses among.
    pub fn is_assembly(self) -> bool {
        matches!(
            self,
            Lang::X86Asm
                | Lang::ArmAsm
                | Lang::RiscvAsm
                | Lang::MipsAsm
                | Lang::Z80Asm
                | Lang::Mos6502Asm
                | Lang::M68kAsm
        )
    }

    /// Whether a file's name is a header's that [`Lang::for_header`] decides: `.h`.
    #[doc(hidden)]
    pub fn is_header(name: &str) -> bool {
        name.rsplit_once('.')
            .is_some_and(|(stem, ext)| !stem.is_empty() && ext.eq_ignore_ascii_case("h"))
    }

    /// The language of a CMake header template by its name (X-140): a header's name (`.h`,
    /// `.hh`, `.hpp`, `.hxx`, `.h++`) with `.in` or `.cmake` after it, the name `configure_file`
    /// takes it under (`config.h.in`, `llvm-config.h.cmake`, `version.hpp.in`); since X-144 a
    /// C or C++ source's too (`.c.in`, `.cpp.cmake`), read the same way. `.h`'s is
    /// [`Lang::CMakeCHeader`], as bat's `h.in` (its text decides: [`Lang::for_header_template`]),
    /// `.c`'s too, the others [`Lang::CMakeCppHeader`]. bat's set names a file by its last
    /// extension, or by the whole name `h.in`, and bat names a `.in` by the rest (`x.h.in` C's
    /// or Objective-C's): ada's reading departs from both for these names (`.in`, `.cmake`).
    #[doc(hidden)]
    pub fn header_template(name: &str) -> Option<Lang> {
        let (stem, ext) = name.rsplit_once('.')?;
        if !(ext.eq_ignore_ascii_case("in") || ext.eq_ignore_ascii_case("cmake")) {
            return None;
        }
        let (stem, header) = stem.rsplit_once('.')?;
        if stem.is_empty() {
            return None;
        }
        if header.eq_ignore_ascii_case("h") || header.eq_ignore_ascii_case("c") {
            return Some(Lang::CMakeCHeader);
        }
        ["hh", "hpp", "hxx", "h++", "cc", "cpp", "cxx", "c++"]
            .iter()
            .any(|h| header.eq_ignore_ascii_case(h))
            .then_some(Lang::CMakeCppHeader)
    }

    /// The language of another language's `configure_file` template named for CMake (X-144):
    /// `x.X.cmake`, where `X` is an extension (or a whole name) of one of these languages
    /// (`SDLEntryTestActivity.java.cmake` Java, `AndroidManifest.xml.cmake` XML, `prefix.sh.cmake`
    /// bash, `local.properties.cmake`), read in it as bat reads a `.in` template: its `@VAR@` and
    /// `${VAR}` as the language reads them (`prefix.sh.fish.cmake` Fish, since X-210). A C or C++
    /// name is [`Lang::header_template`]'s. Not the set's other syntaxes: a `.cmake` named for one
    /// of those stays CMake, as do `x.toolchain.cmake`, `x.in.cmake` and the like; pkg-config's
    /// `x.pc.cmake` is pkg-config's since X-146. bat names these CMake, by the last extension: a
    /// departure.
    #[doc(hidden)]
    pub fn configured_file(name: &str) -> Option<Lang> {
        let (stem, ext) = name.rsplit_once('.')?;
        if !ext.eq_ignore_ascii_case("cmake") {
            return None;
        }
        let (stem, inner) = stem.rsplit_once('.')?;
        if stem.is_empty() {
            return None;
        }
        Lang::from_extension(inner)
            .filter(|&l| l != Lang::CMake && !is_one_of(inner, EXTENSION_ONLY))
    }

    /// The language of a `.h` header's template (`h.in`, X-140) whose text starts with `text`:
    /// C++'s ([`Lang::CMakeCppHeader`]) where the header's text is C++'s or Objective-C++'s
    /// ([`Lang::for_header`]), else C's.
    #[doc(hidden)]
    pub fn for_header_template(text: &[u8]) -> Lang {
        match Lang::for_header(text) {
            Lang::Cpp | Lang::ObjCpp => Lang::CMakeCppHeader,
            _ => Lang::CMakeCHeader,
        }
    }

    /// The language a file's first line declares (`#!/bin/sh`, `# -*- makefile -*-`), when
    /// syntect's first-line match on bat's set surely gives one of these; `None` when it gives
    /// another syntax, none, or only the set can tell.
    pub fn from_first_line(line: &str) -> Option<Lang> {
        match Lang::first_line(line) {
            FirstLine::Lang(lang) => Some(lang),
            FirstLine::None | FirstLine::Syntax(_) | FirstLine::Ask => None,
        }
    }

    /// What syntect's first-line match on bat's set makes of a file's first line, as far as
    /// that can be told without the set: one of these languages, no syntax at all, or a
    /// question for the set.
    ///
    /// syntect tries the set's first-line regexes from its last syntax to its first, and the
    /// first that matches names the syntax. A table holds each regex in the set's
    /// order as a test that holds on every line the regex can match, and, for some, the regex
    /// itself; the walk goes the same way, past each regex the line surely doesn't match, and
    /// stops at the first it may: one of these languages when that regex is one of theirs and
    /// matches, the set when only the set can tell.
    #[doc(hidden)]
    pub fn first_line(line: &str) -> FirstLine {
        Lang::walk_first_lines(line, &mut |_, _| None, false)
    }

    /// [`Lang::first_line`], with `ask` answering for each regex the table can't decide on
    /// `line`: given the regex's place in the set's order ([`first_line_syntaxes`]), whether it
    /// matches, or `None` when it can't tell either. A regex `ask` can't tell about is decided
    /// by the table's test for ASCII lines where there is one, though the line isn't ASCII;
    /// `Ask` comes back only when there is none. ada answers with the set's regexes, as the
    /// `regex` crate reads them (ADR-43).
    #[doc(hidden)]
    pub fn first_line_asking(
        line: &str,
        ask: &mut dyn FnMut(usize, &str) -> Option<bool>,
    ) -> FirstLine {
        Lang::walk_first_lines(line, ask, true)
    }

    fn walk_first_lines(
        line: &str,
        ask: &mut dyn FnMut(usize, &str) -> Option<bool>,
        lenient: bool,
    ) -> FirstLine {
        let line = line.strip_prefix('\u{feff}').unwrap_or(line);
        // `^` also holds after a line feed
        if line.contains('\n') {
            return FirstLine::Ask;
        }
        let text = FirstLineText::new(line);
        for (i, regex) in FIRST_LINES.iter().enumerate().rev() {
            if !(regex.may)(&text) {
                continue;
            }
            let exact = || regex.exact.and_then(|exact| exact(line));
            // `\b`, `\s` and case folding reach past ASCII: such lines are asked about
            let decided = if text.ascii { exact() } else { None };
            let answer = decided
                .or_else(|| ask(i, line))
                .or_else(|| exact().filter(|_| lenient));
            match answer {
                Some(true) => {
                    return match regex.lang {
                        Some(lang) => FirstLine::Lang(lang),
                        None if lenient => FirstLine::Syntax(regex.syntax),
                        None => FirstLine::Ask,
                    };
                }
                Some(false) => {}
                None => return FirstLine::Ask,
            }
        }
        FirstLine::None
    }
}

/// What a file's first line says, by [`Lang::first_line`].
#[doc(hidden)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FirstLine {
    /// The set's first-line match gives this language.
    Lang(Lang),
    /// No first-line regex of the set matches the line.
    None,
    /// The set's first-line match gives this syntax, one no lexer here covers, by its name: only
    /// from [`Lang::first_line_asking`].
    Syntax(&'static str),
    /// Only the set can tell: a syntax not covered here, or a regex the table can't decide.
    Ask,
}

/// The syntaxes of bat's set that have a first-line regex, in the set's order: what
/// [`Lang::first_line`] walks. ada's tests hold it to the set's names and order, and a
/// snapshot of the regexes fails when two-face changes one.
#[doc(hidden)]
pub fn first_line_syntaxes() -> impl Iterator<Item = &'static str> {
    FIRST_LINES.iter().map(|r| r.syntax)
}

/// One first-line regex of the set: its syntax, a test holding on every line the regex can
/// match (it may hold on more), and, where the table decides it, the regex on an ASCII line
/// (`None` when it can't tell) and the language it names.
struct FirstLineRegex {
    syntax: &'static str,
    may: fn(&FirstLineText) -> bool,
    exact: Option<fn(&str) -> Option<bool>>,
    lang: Option<Lang>,
}

const fn may(syntax: &'static str, may: fn(&FirstLineText) -> bool) -> FirstLineRegex {
    FirstLineRegex {
        syntax,
        may,
        exact: None,
        lang: None,
    }
}

const fn decided(
    syntax: &'static str,
    lang: Lang,
    may: fn(&FirstLineText) -> bool,
    exact: fn(&str) -> Option<bool>,
) -> FirstLineRegex {
    FirstLineRegex {
        syntax,
        may,
        exact: Some(exact),
        lang: Some(lang),
    }
}

/// bat 0.27.0's first-line regexes, read off its grammars: each `may` asks for what the
/// regex can't match without (its anchor, its words), ignoring ASCII case where the regex
/// does. Shebang regexes name their interpreter, so a line naming none of a later regex's
/// words is past it.
const FIRST_LINES: &[FirstLineRegex] = &[
    // ^#!.*(osascript)
    may("AppleScript", |t| t.shebang() && t.has("osascript")),
    // -\*- C\+\+ -\*-
    may("C++", |t| t.has("-*- C++ -*-")),
    // -[*]-( Mode:)? C -[*]-
    may("C", |t| t.has(" C -*-")),
    // ^#!.*\bg?dmd\b.
    may("D", |t| t.shebang() && t.has("dmd")),
    // ^(=== modified file|====\s*//.+\s-\s.+\s+====|Index: |--- [^%]|\*\*\*.*\d{4}\s*$
    //   |\d+(,\d+)* (a|d|c) \d+(,\d+)* $|diff --git )
    may("Diff", |t| {
        ["===", "Index: ", "--- ", "***", "diff --git "]
            .iter()
            .any(|p| t.line.starts_with(p))
            || t.line.starts_with(char::is_numeric)
    }),
    // (?x: ^\#! .* \b(erlang|escript)\b | ^ \s* \%+ \s* -\*- .*? \b[Ee]rlang\b .*? -\*-)
    may("Erlang", |t| {
        t.shebang() && t.has_ci("escript") || t.has_ci("erlang")
    }),
    // ^\[core\]
    decided(
        "Git Config",
        Lang::GitConfig,
        |t| t.line.starts_with("[core]"),
        |line| Some(line.starts_with("[core]")),
    ),
    // ^\s*gitdir\s*:
    may("Git Link", |t| t.trimmed().starts_with("gitdir")),
    // ^commit\s+\h{7,}
    may("Git Log", |t| t.line.starts_with("commit")),
    // ^(?:drop|edit|exec|fixup|pick|reword|squash|[defprsx]) \h{7,}
    may("Git Rebase Todo", |t| {
        t.line.starts_with(['d', 'e', 'f', 'p', 'r', 's', 'x'])
            && t.line.split_once(' ').is_some_and(|(_, rest)| {
                rest.bytes().take_while(u8::is_ascii_hexdigit).count() >= 7
            })
    }),
    // (?i)<(!DOCTYPE\s*)?html
    may("HTML", html),
    // ^#!\s*/.*\b(node|bun|js)\b
    may("JavaScript", |t| {
        t.shebang() && (t.has("node") || t.has("bun") || t.has("js"))
    }),
    // This is (pdf|pdfe)?TeXk?, Version
    may("LaTeX Log", |t| t.has("TeX") && t.has(", Version ")),
    // (?xi: ^ \s* ; .*? -\*- .*? \blisp\b .*? -\*-)
    may("Lisp", |t| t.has("-*-") && t.has_ci("lisp")),
    // (?xi: ^\#! .* \bmake\b | ^\# \s* -\*- [^*]* makefile [^*]* -\*-)
    decided(
        "Makefile",
        Lang::Makefile,
        |t| t.has_ci("make"),
        |line| Some(is_make_line(&line.to_ascii_lowercase())),
    ),
    // (?i)^format:\s*complete\s*$
    may("MultiMarkdown", |t| t.lower.starts_with("format:")),
    // ^(#!.*[^-]php[0-9]?|<\?php)\b
    decided(
        "PHP",
        Lang::Php,
        |t| t.shebang() && t.has("php") || t.line.starts_with("<?php"),
        |line| Some(is_php_line(line)),
    ),
    // (?xi: ^\#! .* \bperl\b | ^\# \s* -\*- [^*]* perl [^*]* -\*-)
    decided(
        "Perl",
        Lang::Perl,
        |t| t.has_ci("perl"),
        |line| Some(is_perl_line(&line.to_ascii_lowercase())),
    ),
    // ^#!\s*/.*\b(python(\d(\.\d)?)?|uv)\b
    decided(
        "Python",
        Lang::Python,
        |t| t.shebang() && (t.has("python") || t.has("uv")),
        |line| Some(is_python_line(line)),
    ),
    // (?xi: ^\#! .* \bj?ruby\b | ^\# \s* -\*- [^*]* ruby [^*]* -\*-)
    decided(
        "Ruby",
        Lang::Ruby,
        |t| t.has_ci("ruby"),
        |line| Some(is_ruby_line(&line.to_ascii_lowercase())),
    ),
    // (?x) ^\#! .* \b(bash|zsh|sh|tcsh|ash|dash|ksh)\b
    //    | ^\# \s* -\*- [^*]* mode: \s* shell-script [^*]* -\*-
    decided(
        "Bourne Again Shell (bash)",
        Lang::Bash,
        |t| t.shebang() && t.has("sh") || t.has("shell-script"),
        |line| Some(is_bash_line(line)),
    ),
    // ^\#!.*\b(tclsh|wish|expect)\b
    may("Tcl", |t| {
        t.shebang() && ["tclsh", "wish", "expect"].iter().any(|w| t.has(w))
    }),
    // textile
    may("Textile", |t| t.has("textile")),
    // (?x: ^(?: <\?xml\s
    //   | \s*<([\w-]+):Envelope\s+xmlns:\1\s*=\s*"http://schemas.xmlsoap.org/soap/envelope/"\s*>
    //   | \s*(?i:<!DOCTYPE\s+(?!html[ \t\n\f>]))))
    decided(
        "XML",
        Lang::Xml,
        |t| {
            t.line.starts_with("<?xml")
                || t.has(":Envelope")
                || t.lower
                    .trim_start_matches(is_any_space)
                    .starts_with("<!doctype")
        },
        |line| Some(is_xml_line(line)),
    ),
    // ^%YAML( ?1.\d+)?
    may("YAML", |t| t.line.starts_with("%YAML")),
    // # This is the CMakeCache file.
    decided(
        "CMakeCache",
        Lang::CMakeCache,
        |t| t.has("# This is the CMakeCache file"),
        |line| {
            Some(
                line.match_indices("# This is the CMakeCache file")
                    .any(|(i, m)| line.len() > i + m.len()),
            )
        },
    ),
    // ^#!.*\bcoffee
    may("CoffeeScript", |t| t.shebang() && t.has("coffee")),
    // ^#!/.*\bcrystal
    may("Crystal", |t| t.shebang() && t.has("crystal")),
    // ^\s*(?i:(from(?!\s+\S+\s+import)|arg))\s+
    decided(
        "Dockerfile",
        Lang::Dockerfile,
        |t| {
            let lower = t.lower.trim_start_matches(is_any_space);
            ["from", "arg"].iter().any(|w| {
                lower
                    .strip_prefix(w)
                    .is_some_and(|rest| rest.starts_with(is_any_space))
            })
        },
        |line| Some(is_dockerfile_line(line)),
    ),
    // ^#!/.*\b(?:elixirc?|iex)
    decided(
        "Elixir",
        Lang::Elixir,
        |t| t.shebang() && (t.has("elixir") || t.has("iex")),
        |line| Some(is_elixir_line(line)),
    ),
    // ^#!.*\b(fish)\b
    decided(
        "Fish",
        Lang::Fish,
        |t| t.shebang() && t.has("fish"),
        |line| Some(is_fish_line(line)),
    ),
    // -[*]-( Mode:)? GLSL -[*]-
    may("GLSL", |t| t.has(" GLSL -*-")),
    // ^#!\s*/.*\b(node|js)$\n?
    may("JavaScript (Babel)", |t| {
        t.shebang() && (t.has("node") || t.has("js"))
    }),
    // ^{% extends ["'][^"']+["'] %}
    may("HTML (Jinja2)", |t| t.line.starts_with("{% extends")),
    // ^#!.*\bjulia\s*$
    may("Julia", |t| t.shebang() && t.has("julia")),
    // ^#!.*\bls
    may("LiveScript", |t| t.shebang() && t.has("ls")),
    // ^(syntax)\s*(=)\s*("proto\d")\s*(;)\s*$
    decided(
        "Protocol Buffer",
        Lang::Protobuf,
        |t| t.line.starts_with("syntax"),
        |line| Some(is_proto_line(line)),
    ),
    // (?xi: ^ \#! .* \bpip | ^ \s* \# .*? -\*- .*? \bpip-requirements\b .*? -\*-
    //   | ^ \s* \# (vim?|ex): .*? \brequirements\b)
    may("Requirements.txt", |t| {
        t.shebang() && t.has_ci("pip")
            || t.has_ci("requirements")
                && (t.has("-*-") || ["#vi:", "#vim:", "#ex:"].iter().any(|m| t.has_ci(m)))
    }),
    // (?xi: ^ \#! .* \b(jq|gojq|jaq|yq|xq)\b)
    decided(
        "JQ",
        Lang::Jq,
        |t| t.shebang() && ["jq", "jaq", "yq", "xq"].iter().any(|w| t.has_ci(w)),
        |line| Some(is_jq_line(&line.to_ascii_lowercase())),
    ),
    // (?i)<(!DOCTYPE\s*)?html
    may("Svelte", html),
    // ^#!/.*\bswift
    may("Swift", |t| t.shebang() && t.has("swift")),
    // (?x: ^ (?: (?:GET|HEAD|POST|PUT|DELETE|CONNECT|OPTIONS|TRACE|PATCH)\ .+\ HTTP/\d(?:\.\d)?$
    //   | (?:HTTP/\d(?:\.\d)?\ \d{3}\ )))
    decided(
        "HTTP Request and Response",
        Lang::Http,
        |t| {
            t.line.starts_with("HTTP/")
                || HTTP_METHODS
                    .iter()
                    .any(|m| after_method(t.line, m).is_some())
        },
        |line| Some(is_http_line(line)),
    ),
    // ^-----BEGIN [\w ]+ PRIVATE KEY-----
    may("Private Key", |t| t.line.starts_with("-----BEGIN ")),
    // -[*]-( Mode:)? Odin -[*]-
    may("Odin", |t| t.has(" Odin -*-")),
];

/// A first line as [`FIRST_LINES`]' tests read it: as it is, and folded to lowercase for the
/// regexes that ignore case.
struct FirstLineText<'a> {
    line: &'a str,
    /// The line in ASCII lowercase, with each character that a regex ignoring case can match
    /// to ASCII letters written as those letters (`ſ` as `s`, `ﬁ` as `fi`).
    lower: String,
    ascii: bool,
}

impl<'a> FirstLineText<'a> {
    fn new(line: &'a str) -> FirstLineText<'a> {
        let ascii = line.is_ascii();
        let lower = if ascii {
            line.to_ascii_lowercase()
        } else {
            fold(line)
        };
        FirstLineText { line, lower, ascii }
    }

    fn shebang(&self) -> bool {
        self.line.starts_with("#!")
    }

    fn has(&self, s: &str) -> bool {
        self.line.contains(s)
    }

    /// Whether the line holds `s`, ASCII lowercase, ignoring case.
    fn has_ci(&self, s: &str) -> bool {
        self.lower.contains(s)
    }

    /// The line past `^\s*`.
    fn trimmed(&self) -> &str {
        self.line.trim_start_matches(is_any_space)
    }
}

/// HTML's and Svelte's first-line regex, `(?i)<(!DOCTYPE\s*)?html`.
fn html(t: &FirstLineText) -> bool {
    t.has_ci("<html") || t.has_ci("<!doctype")
}

/// `line` in ASCII lowercase, each character Unicode case folding takes to ASCII letters
/// written as them: `ſ` and the Kelvin sign, `İ`'s `i`, `ß` and the Latin ligatures. Any other
/// character stays as it is, and so can't make an ASCII word appear.
fn fold(line: &str) -> String {
    let mut out = String::with_capacity(line.len());
    for c in line.chars() {
        match c {
            '\u{17f}' => out.push('s'),
            '\u{212a}' => out.push('k'),
            '\u{130}' => out.push('i'),
            '\u{df}' | '\u{1e9e}' => out.push_str("ss"),
            '\u{fb00}' => out.push_str("ff"),
            '\u{fb01}' => out.push_str("fi"),
            '\u{fb02}' => out.push_str("fl"),
            '\u{fb03}' => out.push_str("ffi"),
            '\u{fb04}' => out.push_str("ffl"),
            '\u{fb05}' | '\u{fb06}' => out.push_str("st"),
            c => out.push(c.to_ascii_lowercase()),
        }
    }
    out
}

/// At least every character Oniguruma's and fancy-regex's Unicode `\s` take, for a test
/// skipping a regex's leading `\s*`: skipping more only makes the test hold more often.
fn is_any_space(c: char) -> bool {
    c.is_whitespace() || matches!(c, '\u{180e}' | '\u{200b}' | '\u{feff}')
}

/// bat's Python first-line regex, `^#!\s*/.*\b(python(\d(\.\d)?)?|uv)\b`, on an ASCII line:
/// `uv` for a script `uv run` runs (`#!/usr/bin/env -S uv run --script`).
fn is_python_line(line: &str) -> bool {
    let Some(rest) = line.strip_prefix("#!") else {
        return false;
    };
    let Some(rest) = rest.trim_start_matches(is_space).strip_prefix('/') else {
        return false;
    };
    let b = rest.as_bytes();
    rest.match_indices("python").any(|(i, word)| {
        // the `/` before the first byte is a boundary
        let starts = i == 0 || !is_word(b[i - 1]);
        // `\b` after `python`, after one more digit, or after `\d\.\d`, whose `.` is one
        let ends = match &b[i + word.len()..] {
            [] => true,
            [c, ..] if !is_word(*c) => true,
            [d, rest @ ..] if d.is_ascii_digit() => rest.first().is_none_or(|&c| !is_word(c)),
            _ => false,
        };
        starts && ends
    }) || rest.match_indices("uv").any(|(i, word)| {
        let starts = i == 0 || !is_word(b[i - 1]);
        starts && b.get(i + word.len()).is_none_or(|&c| !is_word(c))
    })
}

/// `^(#!.*[^-]php[0-9]?|<\?php)\b` on an ASCII line (X-099).
fn is_php_line(line: &str) -> bool {
    let b = line.as_bytes();
    let ends = |i: usize| b.get(i).is_none_or(|&c| !is_word(c));
    if let Some(rest) = line.strip_prefix("<?php") {
        return ends(line.len() - rest.len());
    }
    if !line.starts_with("#!") {
        return false;
    }
    line.match_indices("php").any(|(i, _)| {
        // `.*[^-]`: a byte that isn't `-` between `#!` and `php`
        let after = i + 3;
        i >= 3 && b[i - 1] != b'-' && (ends(after) || b[after].is_ascii_digit() && ends(after + 1))
    })
}

/// A name of `.gitconfig`'s family (X-179): `.gitconfig` or `gitconfig`, then a `.`, `-` or `_`
/// and more, as dotfiles name a machine's or an included file (`.gitconfig.local`,
/// `.gitconfig-work`, `gitconfig_aliases`). An extension that names a language comes first
/// (`gitconfig.nix`).
fn is_git_config_family(name: &str) -> bool {
    let rest = name.strip_prefix('.').unwrap_or(name);
    rest.strip_prefix("gitconfig")
        .is_some_and(|r| r.len() > 1 && matches!(r.as_bytes()[0], b'.' | b'-' | b'_'))
}

/// A Protocol Buffers text file named by two extensions (`graph.pb.txt`, TensorFlow's; X-199),
/// which bat's set knows as whole names only (`pb.txt`).
fn is_text_proto(name: &str) -> bool {
    [".pb.txt", ".proto.text"].iter().any(|s| {
        name.len() > s.len()
            && name
                .get(name.len() - s.len()..)
                .is_some_and(|end| end.eq_ignore_ascii_case(s))
    })
}

/// A file of requests named as reStructuredText's `.rest`, the second extension of IntelliJ's HTTP
/// client and VS Code's REST Client (X-200).
fn is_rest(name: &str) -> bool {
    name.len() > 5
        && name
            .get(name.len() - 5..)
            .is_some_and(|end| end.eq_ignore_ascii_case(".rest"))
}

/// Whether `name` is one of `words`, ignoring ASCII case.
fn is_one_of(name: &str, words: &[&str]) -> bool {
    words.iter().any(|w| w.eq_ignore_ascii_case(name))
}

/// Bazel's `BUILD` and `WORKSPACE`, and a `BUILD` kept for another project (`zlib.BUILD`), in
/// Starlark, Python's look-alike (X-239). Case counts: a `build` is a script, or NAnt's.
fn is_bazel_build(name: &str) -> bool {
    matches!(name, "BUILD" | "WORKSPACE") || name.len() > 6 && name.ends_with(".BUILD")
}

/// A log that was rotated, a number or a date after its `.log` (`x.log.1`, `x.log-20261223`):
/// bat's set reads the `.1` as a man page's source (X-239).
fn is_rotated_log(name: &str) -> bool {
    let stem = name.trim_end_matches(|c: char| c.is_ascii_digit() || c == '-');
    let turn = &name[stem.len()..];
    let log = stem.strip_suffix('.').unwrap_or(stem);
    turn.ends_with(|c: char| c.is_ascii_digit())
        && (log.len() < stem.len() || turn.starts_with('-'))
        && log.len() > 4
        && log
            .get(log.len() - 4..)
            .is_some_and(|end| end.eq_ignore_ascii_case(".log"))
}

/// The methods of bat's HTTP first-line regex.
const HTTP_METHODS: [&str; 9] = [
    "GET", "HEAD", "POST", "PUT", "DELETE", "CONNECT", "OPTIONS", "TRACE", "PATCH",
];

/// What comes after `method` and a space at the start of `line`.
fn after_method<'a>(line: &'a str, method: &str) -> Option<&'a str> {
    line.strip_prefix(method)?.strip_prefix(' ')
}

/// bat's HTTP first-line regex: `^(?:GET|…|PATCH) .+ HTTP/\d(?:\.\d)?$`, or
/// `^HTTP/\d(?:\.\d)? \d{3} `.
fn is_http_line(line: &str) -> bool {
    // past `\d(?:\.\d)?`
    fn version(s: &str) -> Option<&str> {
        let s = s.strip_prefix(crate::prim::is_nd)?;
        let minor = s.strip_prefix('.');
        Some(
            minor
                .and_then(|s| s.strip_prefix(crate::prim::is_nd))
                .unwrap_or(s),
        )
    }
    if let Some(s) = line.strip_prefix("HTTP/") {
        return version(s)
            .and_then(|s| s.strip_prefix(' '))
            .is_some_and(|s| {
                let mut c = s.chars();
                (0..3).all(|_| c.next().is_some_and(crate::prim::is_nd)) && c.next() == Some(' ')
            });
    }
    HTTP_METHODS.iter().any(|m| {
        after_method(line, m)
            .and_then(|s| s.rsplit_once(" HTTP/"))
            .is_some_and(|(target, v)| !target.is_empty() && version(v).is_some_and(str::is_empty))
    })
}

/// bat's Protocol Buffer first-line regex, `^(syntax)\s*(=)\s*("proto\d")\s*(;)\s*$`.
fn is_proto_line(line: &str) -> bool {
    let after = |s: &str, word: &str| {
        s.trim_start_matches(char::is_whitespace)
            .strip_prefix(word)
            .map(str::to_owned)
    };
    line.strip_prefix("syntax")
        .and_then(|s| after(s, "="))
        .and_then(|s| after(&s, "\"proto"))
        .and_then(|s| {
            let rest = s.strip_prefix(crate::prim::is_nd)?;
            after(rest.strip_prefix('"')?, ";")
        })
        .is_some_and(|s| s.chars().all(char::is_whitespace))
}

/// A byte `\b` counts as part of a word. Every non-ASCII byte is one, so that a boundary
/// found here is one for Oniguruma too.
fn is_word(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_' || b >= 0x80
}

/// Whether `word` stands alone in `s` somewhere at `from` or after, between `\b`s.
fn has_word(s: &str, from: usize, word: &str) -> bool {
    let b = s.as_bytes();
    let mut at = from;
    while let Some(i) = s.get(at..).and_then(|r| r.find(word)).map(|i| at + i) {
        let end = i + word.len();
        let before = i == 0 || !is_word(b[i - 1]);
        let after = end == b.len() || !is_word(b[end]);
        if before && after {
            return true;
        }
        at = i + 1;
    }
    false
}

/// Whether the text between an editor's `-*-` marks holds `wanted`: `^\#\s*-\*-[^*]*` then
/// `wanted`, then `[^*]*-\*-`. `wanted` says whether a stretch of the marks' text, `*`-free,
/// holds what the regex asks.
fn modeline(line: &str, wanted: impl Fn(&str) -> bool) -> bool {
    let Some(rest) = line.strip_prefix('#') else {
        return false;
    };
    let Some(rest) = rest.trim_start_matches(is_space).strip_prefix("-*-") else {
        return false;
    };
    // the closing `-*-` takes the first `*`: `[^*]*` can't pass one
    let Some(star) = rest.find('*') else {
        return false;
    };
    let closed = star >= 1 && rest[..star].ends_with('-') && rest[star + 1..].starts_with('-');
    closed && wanted(&rest[..star - 1])
}

/// `\s` as far as ASCII goes.
fn is_space(c: char) -> bool {
    matches!(c, ' ' | '\t' | '\n' | '\x0b' | '\x0c' | '\r')
}

/// bat's bash first-line regex: `^\#! .* \b(bash|zsh|sh|tcsh|ash|dash|ksh)\b`, or
/// `^\# \s* -\*- [^*]* mode: \s* shell-script [^*]* -\*-`.
fn is_bash_line(line: &str) -> bool {
    const SHELLS: [&str; 7] = ["bash", "zsh", "sh", "tcsh", "ash", "dash", "ksh"];
    if line.starts_with("#!") {
        return SHELLS.iter().any(|w| has_word(line, 2, w));
    }
    modeline(line, |text| {
        text.match_indices("mode:").any(|(i, m)| {
            text[i + m.len()..]
                .trim_start_matches(is_space)
                .starts_with("shell-script")
        })
    })
}

/// bat's XML first-line regex: `^<\?xml\s`, a SOAP envelope
/// (`^\s*<([\w-]+):Envelope\s+xmlns:\1\s*=\s*"http://schemas.xmlsoap.org/soap/envelope/"\s*>`), or
/// a doctype other than HTML's (`^\s*(?i:<!DOCTYPE\s+(?!html[ \t\n\f>]))`). `\s` is Unicode's
/// blank, as Oniguruma's: the `regex` crate can't read this regex, so ada asks this test about
/// a line that isn't ASCII too (`Lang::first_line_asking`); a name's `\w` stays ASCII's.
fn is_xml_line(line: &str) -> bool {
    if line
        .strip_prefix("<?xml")
        .is_some_and(|rest| rest.starts_with(char::is_whitespace))
    {
        return true;
    }
    let rest = line.trim_start_matches(char::is_whitespace);
    if let Some(doctype) = strip_prefix_ci(rest, "<!doctype") {
        // `\s+` backs off to one blank when there are more, and a blank isn't `html`
        let mut blanks = doctype.chars().take_while(|&c| c.is_whitespace());
        return match (blanks.next(), blanks.next()) {
            (None, _) => false,
            (Some(_), Some(_)) => true,
            (Some(blank), None) => {
                let after = &doctype[blank.len_utf8()..];
                let html = strip_prefix_ci(after, "html")
                    .is_some_and(|r| r.starts_with([' ', '\t', '\n', '\x0c', '>']));
                !html
            }
        };
    }
    is_soap_envelope(rest)
}

/// XML's SOAP envelope, past the line's leading blanks: `<NAME:Envelope`, blanks, then
/// `xmlns:NAME` declared as SOAP's namespace, and the tag's `>`.
fn is_soap_envelope(rest: &str) -> bool {
    let is_name = |b: u8| is_word(b) || b == b'-';
    let Some(tag) = rest.strip_prefix('<') else {
        return false;
    };
    let n = tag.bytes().take_while(|&b| is_name(b)).count();
    let (name, rest) = tag.split_at(n);
    let Some(rest) = rest.strip_prefix(":Envelope") else {
        return false;
    };
    let attr = rest.trim_start_matches(char::is_whitespace);
    if n == 0 || attr.len() == rest.len() {
        return false;
    }
    let Some(rest) = attr
        .strip_prefix("xmlns:")
        .and_then(|r| r.strip_prefix(name))
        .and_then(|r| r.trim_start_matches(char::is_whitespace).strip_prefix('='))
    else {
        return false;
    };
    rest.trim_start_matches(char::is_whitespace)
        .strip_prefix("\"http://schemas.xmlsoap.org/soap/envelope/\"")
        .is_some_and(|r| r.trim_start_matches(char::is_whitespace).starts_with('>'))
}

/// bat's Dockerfile first-line regex, `^\s*(?i:(from(?!\s+\S+\s+import)|arg))\s+`: `FROM` or
/// `ARG` and a blank, but not Python's `from x import y`. `\s` is Unicode's blank, as for
/// [`is_xml_line`].
fn is_dockerfile_line(line: &str) -> bool {
    let rest = line.trim_start_matches(char::is_whitespace);
    if let Some(after) = strip_prefix_ci(rest, "arg") {
        return after.starts_with(char::is_whitespace);
    }
    let Some(after) = strip_prefix_ci(rest, "from").filter(|a| a.starts_with(char::is_whitespace))
    else {
        return false;
    };
    // `\S+` takes the whole word, as the blanks after it must follow it, and `\s+` every blank
    // before `import`, which isn't one
    let word = after.trim_start_matches(char::is_whitespace);
    let Some(end) = word.find(char::is_whitespace) else {
        return true;
    };
    let import = strip_prefix_ci(
        word[end..].trim_start_matches(char::is_whitespace),
        "import",
    )
    .is_some();
    !import
}

/// `s` past `prefix`, ignoring ASCII case.
fn strip_prefix_ci<'a>(s: &'a str, prefix: &str) -> Option<&'a str> {
    let head = s.get(..prefix.len())?;
    head.eq_ignore_ascii_case(prefix)
        .then(|| &s[prefix.len()..])
}

/// bat's Makefile first-line regex, ignoring case (`lower` is the line in lowercase):
/// `^\#! .* \bmake\b`, or `^\# \s* -\*- [^*]* makefile [^*]* -\*-`.
fn is_make_line(lower: &str) -> bool {
    if lower.starts_with("#!") {
        return has_word(lower, 2, "make");
    }
    modeline(lower, |text| text.contains("makefile"))
}

/// Perl's first line, lowercase: `#!` and the word `perl` after it, or a `-*- perl -*-`
/// modeline.
fn is_perl_line(lower: &str) -> bool {
    if lower.starts_with("#!") {
        return has_word(lower, 2, "perl");
    }
    modeline(lower, |text| text.contains("perl"))
}

/// Ruby's first line, lowercase: `#!` and the word `ruby` or `jruby` after it, or a
/// `# -*- … ruby … -*-` modeline.
/// bat's `^#!/.*\b(?:elixirc?|iex)`: a hashbang naming `elixir`, `elixirc` or `iex` at a word's
/// start.
fn is_elixir_line(line: &str) -> bool {
    line.starts_with("#!/")
        && ["elixir", "iex"].iter().any(|w| {
            line.match_indices(w).any(|(i, _)| {
                i == 0
                    || !line.as_bytes()[i - 1].is_ascii_alphanumeric()
                        && line.as_bytes()[i - 1] != b'_'
            })
        })
}

/// `^#!.*\b(fish)\b`: a shebang naming `fish` as a word of its own.
fn is_fish_line(line: &str) -> bool {
    let word = |b: Option<&u8>| b.is_some_and(|c| c.is_ascii_alphanumeric() || *c == b'_');
    line.starts_with("#!")
        && line.match_indices("fish").any(|(i, _)| {
            let b = line.as_bytes();
            !word(i.checked_sub(1).and_then(|j| b.get(j))) && !word(b.get(i + 4))
        })
}

/// A shebang naming a jq, or a yq or xq, whose programs are jq's.
fn is_jq_line(lower: &str) -> bool {
    lower.starts_with("#!")
        && ["jq", "gojq", "jaq", "yq", "xq"]
            .iter()
            .any(|w| has_word(lower, 2, w))
}

fn is_ruby_line(lower: &str) -> bool {
    if lower.starts_with("#!") {
        return has_word(lower, 2, "ruby") || has_word(lower, 2, "jruby");
    }
    modeline(lower, |text| text.contains("ruby"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tokens() {
        assert_eq!(Lang::from_token("json"), Some(Lang::Json));
        assert_eq!(Lang::from_token("JSONL"), Some(Lang::Json));
        assert_eq!(Lang::from_token("JSON"), Some(Lang::Json));
        assert_eq!(Lang::from_token("zsh"), Some(Lang::Bash));
        assert_eq!(Lang::from_token("console"), Some(Lang::Bash));
        assert_eq!(Lang::from_token("Makefile"), Some(Lang::Makefile));
        assert_eq!(Lang::from_token("mk"), Some(Lang::Makefile));
        assert_eq!(Lang::from_token("log"), Some(Lang::Log));
        assert_eq!(Lang::from_token("rust"), Some(Lang::Rust));
        assert_eq!(Lang::from_token("rs"), Some(Lang::Rust));
        assert_eq!(Lang::from_token("kt"), Some(Lang::Kotlin));
        assert_eq!(Lang::from_token("kotlin"), Some(Lang::Kotlin));
        assert_eq!(Lang::from_token("cs"), Some(Lang::CSharp));
        assert_eq!(Lang::from_token("c#"), Some(Lang::CSharp));
        assert_eq!(Lang::from_token("csharp"), Some(Lang::CSharp));
        assert_eq!(Lang::from_token("go"), Some(Lang::Go));
        assert_eq!(Lang::from_token("python"), Some(Lang::Python));
        assert_eq!(Lang::from_token("py"), Some(Lang::Python));
        assert_eq!(Lang::from_token("lua"), Some(Lang::Lua));
        assert_eq!(Lang::from_token("sql"), Some(Lang::Sql));
        assert_eq!(Lang::from_token("powershell"), Some(Lang::PowerShell));
        assert_eq!(Lang::from_token("ps1"), Some(Lang::PowerShell));
        assert_eq!(Lang::from_token("pwsh"), Some(Lang::PowerShell));
        assert_eq!(Lang::from_token("posh"), Some(Lang::PowerShell));
        assert_eq!(Lang::from_token("css"), Some(Lang::Css));
        assert_eq!(Lang::from_token("CSS"), Some(Lang::Css));
        assert_eq!(Lang::from_file_name("site.css"), Some(Lang::Css));
        assert_eq!(Lang::from_token("scss"), Some(Lang::Scss));
        assert_eq!(Lang::from_token("SCSS"), Some(Lang::Scss));
        assert_eq!(Lang::from_file_name("_variables.scss"), Some(Lang::Scss));
        assert_eq!(Lang::from_token("html"), Some(Lang::Html));
        assert_eq!(Lang::from_token("HTML"), Some(Lang::Html));
        assert_eq!(Lang::from_file_name("index.html"), Some(Lang::Html));
        assert_eq!(Lang::from_token("java"), Some(Lang::Java));
    }

    /// X-175: the index finds what a search through the whole table finds, the table's first
    /// claimant of a name, in any case; and the name table is `name` and `label`.
    #[test]
    fn extensions_by_first_byte_as_the_table() {
        let search = |ext: &str| {
            EXTENSIONS
                .iter()
                .find(|(_, exts)| exts.iter().any(|e| e.eq_ignore_ascii_case(ext)))
                .map(|&(l, _)| l)
        };
        for &(_, exts) in EXTENSIONS {
            for &e in exts {
                let cases = [
                    e.to_ascii_lowercase(),
                    e.to_ascii_uppercase(),
                    format!("{e}x"),
                ];
                for name in [e.to_owned()].into_iter().chain(cases) {
                    assert_eq!(Lang::from_extension(&name), search(&name), "{name}");
                }
            }
        }
        for name in ["", "x", "ÿ", "\u{80}", "README", "rst"] {
            assert_eq!(Lang::from_extension(name), search(name), "{name}");
        }
        assert!(NAMES.iter().eq(Lang::ALL.iter().map(|l| l.name())));
        assert!(LABELS.iter().eq(Lang::ALL.iter().map(|l| l.label())));
    }

    #[test]
    fn file_names() {
        assert_eq!(Lang::from_file_name("Makefile"), Some(Lang::Makefile));
        assert_eq!(Lang::from_file_name("x.mk"), Some(Lang::Makefile));
        assert_eq!(Lang::from_file_name(".zshrc"), Some(Lang::Bash));
        assert_eq!(Lang::from_file_name("run.SH"), Some(Lang::Bash));
        assert_eq!(Lang::from_file_name("a.jsonl"), Some(Lang::Json));
        assert_eq!(Lang::from_file_name("Pipfile.lock"), Some(Lang::Json));
        assert_eq!(Lang::from_file_name("x.log"), Some(Lang::Log));
        assert_eq!(Lang::from_file_name(".json"), None);
        assert_eq!(Lang::from_file_name("Cargo.lock"), Some(Lang::Toml));
        assert_eq!(Lang::from_file_name("Cargo.toml"), Some(Lang::Toml));
        // `.gitconfig`'s family and git-lfs's config (X-179); a language's extension first
        for name in [
            ".gitconfig.local",
            "gitconfig.local",
            ".gitconfig.work",
            ".gitconfig-work",
            ".gitconfig-aliases",
            ".lfsconfig",
        ] {
            assert_eq!(Lang::from_file_name(name), Some(Lang::GitConfig), "{name}");
        }
        // the text format's double extensions, and its newest (X-199)
        for name in ["graph.pb.txt", "x.PB.TXT", "a.proto.text", "a.txtpb"] {
            assert_eq!(Lang::from_file_name(name), Some(Lang::TextProto), "{name}");
        }
        // IntelliJ's and VS Code's other extension for requests (X-200)
        for name in ["api.rest", "API.REST", "api.http"] {
            assert_eq!(Lang::from_file_name(name), Some(Lang::Http), "{name}");
        }
        assert_eq!(Lang::from_file_name(".rest"), None);
        assert_eq!(Lang::from_file_name(".pb.txt"), None);
        assert_eq!(Lang::from_file_name("apb.txt"), None);
        assert_eq!(Lang::from_file_name("gitconfig.nix"), Some(Lang::Nix));
        assert_eq!(Lang::from_file_name(".gitconfigs"), None);
        assert_eq!(Lang::from_file_name(".gitconfig-"), None);
    }

    /// X-239: the names bat's set doesn't have, and those it reads as something else.
    #[test]
    fn names_the_set_does_not_have() {
        for (lang, names) in [
            (
                Lang::Xml,
                "a.csproj Directory.Build.props a.targets web.config NuGet.Config Info.plist a.xsl",
            ),
            (
                Lang::Json,
                "a.geojson a.ndjson flake.lock .babelrc a.tfstate a.code-workspace Dockerfile.json",
            ),
            (Lang::Yaml, ".clang-format .prettierrc CITATION.cff"),
            (Lang::Ini, "a.service a@.timer a.socket a.service.in"),
            (Lang::Cpp, "a.tcc a.cppm a.ino a.cu"),
            (Lang::Bash, "a.bats a.ksh APKBUILD .xprofile"),
            (
                Lang::Makefile,
                "Kbuild justfile Makefile.inc Makefile.win Makefile.mac Makefile.build \
                 Makefile.target Makefile.win.in makefile.common GNUmakefile.sub",
            ),
            (
                Lang::Dockerfile,
                "Containerfile Dockerfile.dev Dockerfile.java Dockerfile.golang Dockerfile.mysql \
                 Containerfile.base Dockerfile.test.orig",
            ),
            (Lang::Groovy, "Jenkinsfile.prod main.nf nextflow.config"),
            (
                Lang::Log,
                "x.log.1 x.LOG.12 x.log-20261223 x.log.2026-12-23",
            ),
            (
                Lang::Python,
                "BUILD WORKSPACE zlib.BUILD BUILD.bazel Tiltfile a.star",
            ),
            (Lang::Ruby, "app.ru config.ru a.rbi"),
            (Lang::Markdown, "a.mdx Dockerfile.md"),
            (Lang::Perl, "Makefile.PL app.psgi cpanfile"),
            (Lang::Toml, "Makefile.toml"),
            (Lang::Rust, "Makefile.rs dockerfile.rs"),
            (Lang::Elixir, "mix.lock"),
            (Lang::Sql, "a.pgsql a.mysql"),
            (Lang::Java, "sketch.pde a.jsh"),
            (Lang::Scala, "build.mill"),
            (Lang::Terraform, "a.tofu a.nomad"),
            // an extension's word stays CMake's inside a template's name
            (Lang::CMake, "a.targets.cmake a.path.cmake"),
        ] {
            for name in names.split_whitespace() {
                assert_eq!(Lang::from_file_name(name), Some(lang), "{name}");
            }
        }
        let none = "service target path ru mill bats props Dockerfile.txt Dockerfile.dockerignore \
                    a.sqlite x.1 .log.1 x.log. x.log- x.log5 xlog.1 dockerfile.dev a.config \
                    build workspace";
        for name in none.split_whitespace() {
            assert_eq!(Lang::from_file_name(name), None, "{name}");
        }
        for name in ["Makefile.inc", "Makefile.mac"] {
            assert_eq!(Lang::assembly_by_text(name), None, "{name}");
        }
        for (tag, lang) in [
            ("golang", Lang::Go),
            ("irb", Lang::Ruby),
            ("pycon", Lang::Python),
            ("sqlite", Lang::Sql),
            ("mysql", Lang::Sql),
            ("java-properties", Lang::Properties),
            ("Shell-Session", Lang::Bash),
            ("containerfile", Lang::Dockerfile),
            ("ssh-config", Lang::SshConfig),
            ("objective-cpp", Lang::ObjCpp),
            ("csproj", Lang::Xml),
        ] {
            assert_eq!(Lang::from_token(tag), Some(lang), "{tag}");
        }
    }

    /// Each name is listed once, since only its first language would count, and the lists of
    /// exceptions name nothing the tables don't.
    #[test]
    fn names_are_listed_once() {
        let mut names: Vec<String> = EXTENSIONS
            .iter()
            .flat_map(|(_, exts)| exts.iter().map(|e| e.to_ascii_lowercase()))
            .collect();
        names.sort_unstable();
        let twice: Vec<_> = names.windows(2).filter(|w| w[0] == w[1]).collect();
        assert!(twice.is_empty(), "{twice:?}");
        for w in EXTENSION_ONLY {
            assert!(Lang::from_extension(w).is_some(), "{w}");
        }
        for w in TAG_ONLY {
            assert!(Lang::alias(w).is_some(), "{w}");
        }
        // `from_token` asks for an extension before a name or an alias
        for name in Lang::ALL.iter().map(|l| l.name()) {
            let ext = Lang::from_extension(name);
            assert!(ext.is_none() || ext == Lang::from_name(name), "{name}");
        }
        for &(alias, token) in ALIASES {
            let ext = Lang::from_extension(alias);
            assert!(ext.is_none() || ext == Lang::from_token(token), "{alias}");
        }
    }

    /// HL-022: a `.conf` is nginx's by its name or its directories, never by its extension.
    #[test]
    fn confs_by_their_path() {
        let (nginx, sshd) = (Some(Lang::Nginx), Some(Lang::SshdConfig));
        for (path, lang) in [
            ("nginx.conf", nginx),
            ("NGINX.CONF", nginx),
            ("deploy/my_nginx.conf", nginx),
            ("/etc/nginx/conf.d/app.conf", nginx),
            ("docker/nginx/default.conf", nginx),
            (r"C:\nginx\conf\app.conf", nginx),
            ("/etc/nginx/sites-enabled/a.conf", nginx),
            ("sites-available/a.conf", nginx),
            ("/etc/apache2/sites-available/a.conf", None),
            ("/etc/ssh/sshd_config.d/20-x.conf", sshd),
            ("/etc/ssh/ssh_config.d/20-x.conf", Some(Lang::SshConfig)),
            ("/etc/tmux.conf", None),
            (".tmux.conf", None),
            ("app.conf", None),
            ("conf.d/app.conf", None),
            ("conf.d/nginx.conf", nginx),
            // another program's drop-in, named for the service it's about
            ("/usr/lib/tmpfiles.d/nginx.conf", None),
            // not a `.conf`
            ("nginx/index.html", None),
            ("nginx/conf", None),
            ("", None),
        ] {
            assert_eq!(Lang::conf_by_path(path), lang, "{path}");
        }
        for name in ["app.conf", "resolv.conf", "conf", "CONF", ".conf"] {
            assert_eq!(Lang::from_file_name(name), None, "{name}");
        }
        for name in ["nginx.conf", "nginx.conf.bak", "mime.types"] {
            assert_eq!(Lang::from_file_name(name), nginx, "{name}");
        }
        // a fence's token and `-l conf` still say nginx, as bat's set does
        assert_eq!(Lang::from_token("conf"), nginx);
    }

    /// A suffix bat ignores comes off where the name says nothing (X-145), as many times as
    /// it takes, case kept; another language's template named for CMake is that language's
    /// where it is one of these (X-144).
    #[test]
    fn ignored_suffixes_and_configured_files() {
        for (name, lang) in [
            ("Config.cmake.in", Some(Lang::CMake)),
            ("CMakeLists.txt.in", Some(Lang::CMake)),
            ("Makefile.in", Some(Lang::Makefile)),
            ("setup.py.in", Some(Lang::Python)),
            ("x.py.in.bak", Some(Lang::Python)),
            ("x.py~", Some(Lang::Python)),
            ("x.rs.dpkg-dist", Some(Lang::Rust)),
            ("x.py.rpmsave", Some(Lang::Python)),
            (".bashrc.orig", Some(Lang::Bash)),
            ("known_hosts.old", Some(Lang::KnownHosts)),
            ("x.py.IN", None),
            ("x.in", None),
            (".in", None),
            ("~", None),
            ("x.java.cmake", Some(Lang::Java)),
            ("AndroidManifest.xml.cmake", Some(Lang::Xml)),
            ("prefix.sh.cmake", Some(Lang::Bash)),
            ("local.properties.cmake", Some(Lang::Properties)),
            ("x.pc.cmake", Some(Lang::PkgConfig)),
            ("x.pc.cmake.in", Some(Lang::PkgConfig)),
            ("x.pc.in", Some(Lang::PkgConfig)),
            ("x.pc", Some(Lang::PkgConfig)),
            ("x.toolchain.cmake", Some(Lang::CMake)),
            ("lists.in.cmake", Some(Lang::CMake)),
            (".java.cmake", Some(Lang::CMake)),
            ("x.java.cmake.in", Some(Lang::Java)),
        ] {
            assert_eq!(Lang::from_file_name(name), lang, "{name}");
        }
        assert_eq!(Lang::strip_ignored_suffix("a.in.bak"), Some("a.in"));
        assert_eq!(Lang::strip_ignored_suffix("a.inn"), None);
    }

    #[test]
    fn first_lines() {
        let bash = [
            "#!/bin/sh",
            "#!/usr/bin/env bash",
            "#!/bin/bash -eu",
            "\u{feff}#!/bin/zsh",
            "#!bash",
            "# -*- mode: shell-script -*-",
            "#  -*- mode:shell-script; tab-width: 4 -*-",
            // bash's regex is tried before Makefile's
            "#!/usr/bin/make -f # sh",
        ];
        for line in bash {
            assert_eq!(Lang::from_first_line(line), Some(Lang::Bash), "{line}");
        }
        let make = [
            "#!/usr/bin/make -f",
            "#!/usr/bin/env -S MAKE -f",
            "# -*- Makefile -*-",
        ];
        for line in make {
            assert_eq!(Lang::from_first_line(line), Some(Lang::Makefile), "{line}");
        }
        for line in ["syntax = \"proto3\";", "syntax=\"proto2\" ; "] {
            assert_eq!(Lang::from_first_line(line), Some(Lang::Protobuf), "{line}");
        }
        for line in [
            "GET /a b HTTP/1.1",
            "PATCH https://x.y HTTP/2",
            "HTTP/1.1 200 OK",
            "HTTP/2 404 ",
        ] {
            assert_eq!(Lang::from_first_line(line), Some(Lang::Http), "{line}");
        }
        for line in [
            "GET /a",
            "GET  HTTP/1.1",
            "GET /a HTTP/1.1 ",
            "GET /a HTTP/1.10",
            "PURGE /a HTTP/1.1",
            "HTTP/1.1 200",
            "HTTP/1.1 20 OK",
            "HTTP/x 200 OK",
        ] {
            assert_eq!(Lang::from_first_line(line), None, "{line}");
        }
        for line in [
            "syntax = \"proto3\"",
            "syntax = proto3;",
            "syntax = \"proto3\"; // x",
            "syntax highlighting",
        ] {
            assert_eq!(Lang::from_first_line(line), None, "{line}");
        }
        let python = [
            "#!/usr/bin/python3",
            "#!/usr/bin/env python",
            "#! /usr/bin/env python3.12 -u",
            "#!/usr/local/bin/python2.7",
            "#!/opt/python/bin/python",
            "#!/usr/bin/env -S uv run --script",
            "#!/home/u/.local/bin/uv run",
        ];
        for line in python {
            assert_eq!(Lang::from_first_line(line), Some(Lang::Python), "{line}");
        }
        // the set tries Ruby's regex before Python's
        let ruby = [
            "#!/usr/bin/env ruby",
            "#!/usr/bin/jruby -w",
            "#!/usr/bin/env python3 # ruby",
            "# -*- mode: ruby -*-",
        ];
        for line in ruby {
            assert_eq!(Lang::from_first_line(line), Some(Lang::Ruby), "{line}");
        }
        assert_eq!(
            Lang::from_first_line("<?xml version=\"1.0\"?>"),
            Some(Lang::Xml)
        );
        for line in [
            "#!/usr/bin/env fish",
            "#!/usr/local/bin/fish -l",
            "#! /bin/fish",
        ] {
            assert_eq!(Lang::from_first_line(line), Some(Lang::Fish), "{line}");
        }
        let neither = [
            "#!/usr/bin/env fishy",
            "#!/usr/bin/goldfish",
            "#!/home/ls/bin/sh",
            "#!/usr/bin/env node",
            "#!/bin/shell",
            "#!python3",
            "#!/usr/bin/python312",
            "#!/usr/bin/rubyx",
            "#!/usr/bin/env uvx ruff",
            "#!uv run",
            "<?xml",
            "# -*- mode: shell-script",
            "# -*- mode: shell-* -*-",
            "# -*- mode: foo shell-script -*-",
            "#!/bin/sh é",
            "echo hi",
            "",
        ];
        for line in neither {
            assert_eq!(Lang::from_first_line(line), None, "{line}");
        }
    }

    /// Lines no first-line regex can match are told apart without the set.
    #[test]
    fn first_lines_of_no_syntax() {
        let lines = [
            "# ada",
            "<p align=\"center\">",
            "{",
            "[package]",
            "Some text, from here.",
            "# Requirements",
            "# Über",
            "---",
            "",
        ];
        for line in lines {
            assert_eq!(Lang::first_line(line), FirstLine::None, "{line}");
        }
        assert_eq!(Lang::first_line("#!/usr/bin/env escript"), FirstLine::Ask);
        // Tcl's regex (bat 0.27.0) comes after Bash's in the set, so it's tried first
        for line in [
            "#!/usr/bin/env tclsh",
            "#!/usr/bin/expect -f",
            "#!/bin/sh # wish",
        ] {
            assert_eq!(Lang::first_line(line), FirstLine::Ask, "{line}");
        }
        // ignoring case, the Kelvin sign is a `k` and `ſ` an `s`
        assert_eq!(Lang::first_line("#!/usr/bin/ma\u{212a}e"), FirstLine::Ask);
        assert_eq!(
            Lang::first_line("#!/usr/bin/pip-requirement\u{17f}"),
            FirstLine::Ask
        );
        assert_eq!(Lang::first_line("#!/usr/bin/\u{212a}sh"), FirstLine::Ask);
    }

    /// XML's and Dockerfile's regexes, which the `regex` crate can't read, decided here; ada's
    /// tests hold them to syntect's on lines of every kind (`first_lines_agree_with_the_set`).
    #[test]
    fn xml_and_dockerfile_first_lines_are_decided() {
        assert!(is_xml_line("<?xml version=\"1.0\"?>"));
        assert!(!is_xml_line("<?xml"));
        assert!(is_xml_line("  <!DOCTYPE note SYSTEM \"note.dtd\">"));
        assert!(
            is_xml_line("<!doctype  html>"),
            "`\\s+` backs off to one blank"
        );
        assert!(is_xml_line("<!DOCTYPE htmlx>"));
        assert!(is_xml_line("\u{3000}<!DOCTYPE\u{3000}note>"));
        assert!(!is_xml_line("<!DOCTYPE html>"));
        assert!(!is_xml_line("<!DOCTYPE HTML>"));
        // nothing after `html` for `[ \t\n\f>]` to match: the lookahead holds
        assert!(is_xml_line("<!DOCTYPE HTML"));
        let soap = "<soap:Envelope xmlns:soap = \"http://schemas.xmlsoap.org/soap/envelope/\" >";
        assert!(is_xml_line(soap));
        assert!(!is_xml_line(&soap.replace("xmlns:soap", "xmlns:s")));
        assert!(!is_xml_line(
            &soap.replace("soap:Envelope ", "soap:Envelope")
        ));
        for line in [
            "FROM rust:1.95",
            "  arg VERSION=1",
            "from rust",
            "from x as y",
            "\u{3000}FROM x",
        ] {
            assert!(is_dockerfile_line(line), "{line}");
        }
        for line in ["from os import path", "FROM x IMPORT y", "fromage", "ARG"] {
            assert!(!is_dockerfile_line(line), "{line}");
        }
    }

    #[test]
    fn asking_names_a_syntax_not_covered() {
        // Odin's, a syntax no lexer covers, is the set's last regex: the walk asks about it first
        let mut asked = Vec::new();
        let found = Lang::first_line_asking("// -*- Odin -*-", &mut |i, _| {
            asked.push(first_line_syntaxes().nth(i).unwrap());
            Some(true)
        });
        assert_eq!(found, FirstLine::Syntax("Odin"));
        assert_eq!(asked, ["Odin"]);
        let none = Lang::first_line_asking("// -*- Odin -*-", &mut |_, _| Some(false));
        assert_eq!(none, FirstLine::None);
        // a regex nobody can tell about, with no test for ASCII lines to fall back on
        let unknown = Lang::first_line_asking("// -*- Odin -*-", &mut |_, _| None);
        assert_eq!(unknown, FirstLine::Ask);
        // the Kelvin sign: the table's test for ASCII lines stands in when asking can't tell
        let make = Lang::first_line_asking("#!/usr/bin/ma\u{212a}e", &mut |_, _| None);
        assert_eq!(make, FirstLine::None);
    }
}
