use std::io::{self, IsTerminal, Read, Write};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::Arc;
use std::time::{Duration, Instant};
use std::{env, fs, thread};

use ada::app::{self, Config, Effects, Head, Msg, Shown, State, StdinRest};
use ada::cli::{self, Args, Input};
use ada::config::LiveReload;
use ada::doc::{Doc, Vault};
use ada::filetype::{self, FileType};
use ada::git::{self, LineMarks};
use ada::hexview::{self, Told};
use ada::images::{self, ImageMode};
use ada::layout::{ImageFit, LayoutParams, LineNumbers};
use ada::links::{Resolver, RootedResolver};
use ada::piped::PipedImage;
use ada::print::stream::Start;
use ada::record::{self, Recorder, ReplayOptions};
use ada::source::Source;
use ada::stdin::{Chunk, Chunks, Utf16};
use ada::text::Text;
use ada::theme::Theme;
use ada::{completions, config, print, search, theme};
use ada_tlv::utf16::Decoder;

// libc named before std's libm, so a call to a function both export binds to libc's copy and
// `--as-needed` drops libm: ld.so neither maps it nor runs its IFUNC resolvers (~0.3–0.5 MiB of every
// peak, MEM-04). ada makes no such call today (the theme selector's `exp2`, which LLVM made an
// `ldexp`, builds its power of two itself since MEM-13), so this guards the next one.
#[cfg(all(target_os = "linux", target_env = "gnu"))]
#[link(name = "c")]
unsafe extern "C" {}

// jemalloc instead of musl's malloc, for Rust and C alike (MEM-09)
#[cfg(all(target_env = "musl", feature = "jemalloc"))]
#[global_allocator]
static ALLOC: tikv_jemallocator::Jemalloc = tikv_jemallocator::Jemalloc;

// One arena, read by jemalloc before main: as fast as its default of four a CPU (each thread's
// cache keeps the lock off the fast path), with a peak up to 36 MiB lower (experiment 47).
// `MALLOC_CONF` still overrides it
#[cfg(all(target_env = "musl", feature = "jemalloc"))]
#[unsafe(no_mangle)]
#[allow(non_upper_case_globals)]
static malloc_conf: &[u8; 10] = b"narenas:1\0";

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("ada: {e}");
            ExitCode::from(2)
        }
    }
}

fn run() -> Result<(), String> {
    app::one_arena();
    let args = cli::parse(env::args_os().skip(1))?;
    if args.help {
        print!("{}", cli::usage());
        return Ok(());
    }
    if args.version {
        let (commit, built) = (option_env!("ADA_GIT_COMMIT"), env!("ADA_BUILD_TIME"));
        println!("{}", cli::version(commit, built, option_env!("ADA_LAYOUT")));
        return Ok(());
    }
    if let Some(shell) = &args.completions {
        print!("{}", completions::script(shell).unwrap_or_default());
        return Ok(());
    }

    let printing = args.print || !io::stdout().is_terminal();
    // the viewer's heap room for a small file (MEM-035), set before the config, the theme and
    // the document grow the heap; a pipe's is set once it is read, below
    if !printing
        && let Some(Input::Path(path)) = &args.input
        && fs::metadata(path).is_ok_and(|m| m.is_file() && m.len() < app::PAD_BELOW)
    {
        app::padded_top();
    }

    let forced = match &args.language {
        Some(name) => Some(FileType::named(name).ok_or_else(|| {
            format!("--language: `{name}` is no syntax ada knows (md, txt, rs, yaml, hex, …)")
        })?),
        None => None,
    };
    // a print is no session: it reads the config but doesn't write the defaults (REL-15)
    let (settings, file, mut warnings) = config::load(!printing)?;
    let resolver = RootedResolver::new(&settings.links);
    let (theme, theme_warnings) = theme::load(args.theme.as_deref().or(settings.theme.as_deref()))?;
    warnings.extend(theme_warnings);
    let mut config = Config {
        max_width: args.max_width.or(settings.max_width),
        start_line: args.line,
        images: match args.images {
            ImageMode::Auto => settings.images,
            flag => flag,
        },
        live_reload: if args.no_reload {
            LiveReload::Off
        } else {
            settings.live_reload
        },
        keep_screen: settings.keep_screen,
        theme_bg: settings.theme_bg,
        mouse: settings.mouse,
        copy_on: settings.copy_on,
        table_mode: settings.table_mode,
        code_wrap: args.code_wrap.unwrap_or(settings.code_wrap),
        line_numbers: args.line_numbers.unwrap_or(settings.line_numbers),
        properties: settings.properties,
        keys: settings.keys,
        file,
        language: None,
        flavor: args.flavor.unwrap_or(settings.flavor),
        follow: args.follow,
        diagram_lines: settings.diagram_lines,
    };
    // what a print shows: the terminal's background, the config's diagram lines over the theme's
    let printed = |theme: &Theme| {
        let mut theme = theme.with_bg(false);
        settings.diagram_lines.apply(&mut theme);
        theme
    };

    if let Some(path) = &args.replay {
        let opts = ReplayOptions {
            live: args.replay_live,
            headless: args.headless,
            fast: args.replay_fast,
        };
        for w in &warnings {
            eprintln!("ada: warning: {w}");
        }
        let mut effects = Effects::new(None);
        effects.set_resolver(resolver);
        return record::replay(path, State::new(theme, config), effects, opts);
    }

    let input = match &args.input {
        Some(input) => input.clone(),
        None if !io::stdin().is_terminal() => Input::Stdin,
        None => return Err(format!("no file given\n\n{}", cli::usage())),
    };
    let path = match input {
        Input::Stdin => PathBuf::from("-"),
        // a pipe (`ada <(cmd)`) is read once, as stdin is: typed, its escapes read (PGR-007)
        Input::Path(path) if ada::stdin::is_pipe(&path) => {
            let pipe = fs::File::open(&path).map_err(|e| format!("{}: {e}", path.display()))?;
            let _ = ada::stdin::read_from(pipe);
            PathBuf::from("-")
        }
        Input::Path(path) => path,
    };
    config.language = forced.map(|t| (path.clone(), t));

    if args.color_only {
        for w in &warnings {
            eprintln!("ada: warning: {w}");
        }
        return color_only(&path, forced, &theme);
    }
    if printing {
        for w in &warnings {
            eprintln!("ada: warning: {w}");
        }
        // a print lands in pagers, fzf panes and scrollback, where a background stops at the
        // text: it keeps the terminal's, whatever `theme_bg` says
        return print_doc(&args, &config, &printed(&theme), &resolver, &path, None).map(drop);
    }

    // the viewer shows what it has read of stdin at first, the rest read meanwhile (PGR-008);
    // `-F` waits for a screenful, or for the end
    let (piped, rest) = match path == Path::new("-") {
        true => {
            let fit = args
                .quit_if_one_screen
                .then(|| crossterm::terminal::size().ok());
            let screen = fit.flatten().map(|(_, h)| usize::from(h));
            let (piped, rest) = read_stdin_start(forced, screen)?;
            (Some(piped), rest)
        }
        false => (None, None),
    };
    // a piped image is shown from a file of its own, which goes when ada does
    let (stdin, own) = match piped {
        Some(Piped::Text { text, warning }) => {
            warnings.extend(warning);
            (Some(text), None)
        }
        Some(Piped::Image(image)) => (None, Some(image)),
        None => (None, None),
    };
    let path = own.as_ref().map_or(path, |image| image.path().to_owned());
    // `-F`: printed, as `less -F` does, when it fits on the screen; stdin past `FIT_BYTES`, as a
    // file, goes to the viewer unprinted (a `git log -p` laid out twice, the first in memory)
    if args.quit_if_one_screen
        && own.is_none()
        && rest.is_none()
        && let Ok((_, height)) = crossterm::terminal::size()
        && let Some(text) = stdin
            .clone()
            .filter(|t| t.len() as u64 <= FIT_BYTES)
            .or_else(|| small_file(&path, forced))
    {
        let theme = printed(&theme);
        let fit = Some((&text, height));
        if print_doc(&args, &config, &theme, &resolver, &path, fit)? {
            for w in &warnings {
                eprintln!("ada: warning: {w}");
            }
            return Ok(());
        }
    }
    if stdin.is_none() {
        let meta = fs::metadata(&path).map_err(|e| format!("{}: {e}", path.display()))?;
        if meta.is_dir() {
            return Err(format!("{}: Is a directory", path.display()));
        }
    }
    // a piped document's room, once it is read whole: one still being read may grow past it
    if stdin
        .as_ref()
        .is_some_and(|text| rest.is_none() && (text.len() as u64) < app::PAD_BELOW)
    {
        app::padded_top();
    }
    let recorder = args
        .record
        .as_deref()
        .map(Recorder::create)
        .transpose()
        .map_err(|e| format!("--record: {e}"))?;
    let (themes, theme_warnings) = theme::load_user(&theme);
    warnings.extend(theme_warnings);
    // The alternate screen hides stderr until ada quits; the first warning shows meanwhile.
    for w in &warnings {
        eprintln!("ada: warning: {w}");
    }
    let mut state = State::new(theme, config);
    state.themes = themes;
    state.stdin_ended = rest.is_none();
    state.status = warnings.first().map(|w| format!("warning: {w}"));
    if rest.is_some() && state.status.is_none() {
        state.status = Some(app::READING.into());
    }
    let mut effects = Effects::new(stdin);
    if let Some(rest) = rest {
        effects.read_rest(rest);
    }
    effects.set_resolver(resolver);
    // git's pager, run from a folder of the worktree: a diff's paths may be from there (FEAT-031)
    if let Some(prefix) = std::env::var_os("GIT_PREFIX").filter(|p| !p.is_empty()) {
        effects.set_git_prefix(prefix.into());
    }
    app::run_tui(state, path, effects, recorder)
}

/// Rows a preview prints past the line it starts at, when its pane is shorter: room to scroll,
/// and a bound on a huge file, which isn't read past them (plan, "ada as the only fzf previewer").
const PREVIEW_ROWS: usize = 2000;

/// The lines a note is parsed to for each row its preview prints (PRN-013): a paragraph's lines join
/// into fewer rows, and blank ones and comments may show none. Where they give too few rows still,
/// the note is read whole and laid out again.
const LINES_A_ROW: u32 = 2;

/// What stdin holds.
enum Piped {
    /// Its text, or the view of what isn't text; and why a text that would show as a view doesn't.
    Text { text: Text, warning: Option<String> },
    /// A PNG, JPEG or GIF, written to a file: ada's images are read from files.
    Image(PipedImage),
}

/// Read stdin, after the bytes `read` of it already, as [`app::load_doc_head`] reads a file:
/// whole, or with a `head` only the head of what isn't markdown, which the first bytes tell.
/// An image is told by its first bytes and read whole. What isn't text, or `-l` asks a view of, is
/// read as far as its view shows (ACT-023); what only all of it tells to be one, whole
/// ([`hexview::takes`], [`hexview::takes_text`]), with a `head` as far as that tells
/// ([`hexview::takes_start`]). Input over [`app::MAX_DOC_BYTES`] fails, but for such a view's.
fn read_stdin(
    read: Vec<u8>,
    head: Option<Head>,
    forced: Option<FileType>,
) -> Result<Piped, String> {
    read_stdin_from(ada::stdin::input(), read, head, forced)
}

/// [`read_stdin`] from `stdin`.
fn read_stdin_from(
    mut stdin: Box<dyn Read + Send>,
    read: Vec<u8>,
    head: Option<Head>,
    forced: Option<FileType>,
) -> Result<Piped, String> {
    let err = |e: io::Error| format!("stdin: {e}");
    // as it comes, escapes and all: its type says whether they're dropped (FEAT-022)
    let mut bytes = read;
    if forced.is_none() {
        (&mut stdin)
            .take(filetype::IMAGE_MAGIC.saturating_sub(bytes.len()) as u64)
            .read_to_end(&mut bytes)
            .map_err(err)?;
        if let Some(ext) = filetype::image_ext(&bytes) {
            app::read_capped(&mut stdin, &mut bytes).map_err(err)?;
            return PipedImage::new(&bytes, ext).map(Piped::Image);
        }
    }
    let path = Path::new("-");
    let view = |bytes, rest| {
        let lines = head.map(|h| h.lines);
        hexview::show_stdin(bytes, rest, forced, lines).map(|view| view.text.into())
    };
    let text = |bytes, warning| {
        let text = utf8(bytes);
        Ok(Piped::Text { text, warning })
    };
    let shown = |text| Piped::Text {
        text,
        warning: None,
    };
    // the bytes that tell a binary file, which more of them don't change
    let sample = |stdin: &mut dyn Read, bytes: &mut Vec<u8>| {
        let left = filetype::BINARY_SAMPLE.saturating_sub(bytes.len());
        stdin.take(left as u64).read_to_end(bytes).map_err(err)
    };
    sample(&mut stdin, &mut bytes)?;
    let as_view = forced.is_some_and(|t| t.view_format().is_some());
    // text in UTF-16, read on as UTF-8 (ACT-028)
    if !as_view && let Some(decoder) = Decoder::of(&bytes) {
        let read = io::Cursor::new(std::mem::take(&mut bytes));
        stdin = Box::new(Utf16::new(read.chain(stdin), decoder));
        sample(&mut stdin, &mut bytes)?;
    }
    if as_view || forced.is_none() && filetype::is_binary(&bytes) {
        return view(bytes, stdin).map(shown);
    }
    if let Some(head) = head {
        let most = (head.bytes as u64).min(app::MAX_DOC_BYTES);
        (&mut stdin)
            .take(most.saturating_sub(bytes.len() as u64))
            .read_to_end(&mut bytes)
            .map_err(err)?;
        let size = Some(bytes.len() as u64).filter(|&read| read < most);
        let takes = hexview::takes_start(path, &mut bytes, &mut stdin, size, forced);
        let takes = takes.map_err(err)?;
        // a text that shows as a view is read whole, below: it shows itself when that fails
        if takes && !hexview::is_written(path, &bytes, forced) {
            return view(bytes, stdin).map(shown);
        }
        let start = &bytes[ada::utf8::mark_len(&bytes)..];
        let sniffed = || FileType::of(path, &String::from_utf8_lossy(start));
        if !takes && forced.unwrap_or_else(sniffed) != FileType::Markdown {
            // more may have been read to tell what it is
            bytes.truncate(most as usize);
            app::cut_to_head(&mut bytes, head);
            return text(bytes, None);
        }
    }
    app::read_capped(&mut stdin, &mut bytes).map_err(err)?;
    if !hexview::takes(path, &bytes, forced) && !hexview::takes_text(path, &bytes, forced) {
        return text(bytes, None);
    }
    let shared = Arc::new(bytes);
    let from = io::Cursor::new(Shared(Arc::clone(&shared)));
    match view(Vec::new(), Box::new(from)) {
        // as it does without `ada-hex` (ACT-026)
        Err(error) if hexview::is_written(path, &shared, forced) => {
            let mut bytes = Arc::unwrap_or_clone(shared);
            if let Some(head) = head {
                bytes.truncate(head.bytes);
                app::cut_to_head(&mut bytes, head);
            }
            text(bytes, Some(error))
        }
        view => view.map(shown),
    }
}

/// Bytes that `ada-hex` is handed on a thread of its own, and that show as text when it fails.
struct Shared(Arc<Vec<u8>>);

impl AsRef<[u8]> for Shared {
    fn as_ref(&self) -> &[u8] {
        &self.0
    }
}

/// How much of stdin the viewer reads before its first frame (PGR-008): as much as is read to
/// tell whether colored text keeps its colors ([`ada::highlight::keeps_own_colors`]), so that the
/// first frame's type is the whole input's but for what lies past it.
const START: usize = 1 << 20;

/// How long stdin may pause before the viewer shows what came of it so far (FEAT-027): `tail -f
/// log | ada` shows the log's last lines, not nothing until the pipe ends.
const PAUSE: Duration = Duration::from_millis(40);

/// How long the viewer waits for the end of what is a view, whose tree may be cut until then, or may be
/// one, which only all of it tells (ACT-010): `openssl s_client` keeps its pipe open, and shows as text then.
const WHOLE: Duration = Duration::from_secs(1);

/// What the viewer shows of stdin at first: all of it when it ends within [`START`] bytes and
/// without a pause; else its whole lines read by then, and the rest to read. Its first bytes are
/// waited for, however long they take. With `screen` (`-F`) it doesn't stop at a pause, but once it
/// has a screen's rows of lines, which can't fit. Either way it reads on for [`WHOLE`] when what it
/// has is a view, or may be: then the view of what came shows, made again as more does (ACT-024).
fn read_stdin_start(
    forced: Option<FileType>,
    screen: Option<usize>,
) -> Result<(Piped, Option<StdinRest>), String> {
    let err = |e: io::Error| format!("stdin: {e}");
    // what came by the first pause, and whether that is all
    let start = |stdin: &mut Chunks| {
        let (mut bytes, mut lines) = (Vec::new(), 0);
        while bytes.len() <= START && screen.is_none_or(|rows| lines < rows) {
            let wait = (!bytes.is_empty() && screen.is_none()).then_some(PAUSE);
            match stdin.next(wait).map_err(err)? {
                Chunk::Bytes(chunk) => {
                    lines += memchr::memchr_iter(b'\n', &chunk).count();
                    bytes.extend_from_slice(&chunk);
                }
                Chunk::Paused => break,
                Chunk::Ended => return Ok((bytes, true)),
            }
        }
        Ok::<_, String>((bytes, false))
    };
    let mut stdin = Chunks::spawn(ada::stdin::input());
    let (mut bytes, mut ended) = start(&mut stdin)?;
    let as_view = forced.is_some_and(|t| t.view_format().is_some());
    // text in UTF-16, read on as UTF-8 (ACT-028)
    if !as_view && let Some(decoder) = Decoder::of(&bytes) {
        let read = io::Cursor::new(bytes).chain(stdin);
        stdin = Chunks::spawn(Box::new(Utf16::new(read, decoder)));
        (bytes, ended) = start(&mut stdin)?;
    }
    let image = forced.is_none() && filetype::image_ext(&bytes).is_some();
    let most = match () {
        () if ended || image => None,
        // as much of a view as shows
        () if hexview::tell(&bytes, false, forced) == Told::View => Some(hexview::ENOUGH),
        () => hexview::may_take_text(Path::new("-"), &bytes, forced).then_some(START),
    };
    if let Some(most) = most {
        let until = Instant::now() + WHOLE;
        while bytes.len() <= most && !ended {
            let left = until.saturating_duration_since(Instant::now());
            match stdin.next(Some(left)).map_err(err)? {
                Chunk::Bytes(chunk) => bytes.extend_from_slice(&chunk),
                Chunk::Paused => break,
                Chunk::Ended => ended = true,
            }
        }
    }
    if ended || image {
        return read_stdin_from(Box::new(stdin), bytes, None, forced).map(|p| (p, None));
    }
    let rest = |shown| StdinRest {
        input: stdin,
        shown,
        forced,
    };
    let told = hexview::tell(&bytes, false, forced);
    let mut warning = None;
    if told == Told::View {
        match hexview::show_read(&bytes, forced) {
            Ok(view) => {
                // more of the pipe wouldn't show in a view that is cut
                let rest = view.whole.then(|| rest(Shown::View(bytes)));
                let text = view.text.into();
                return Ok((Piped::Text { text, warning }, rest));
            }
            // as it does without `ada-hex` (ACT-026)
            Err(error) if hexview::is_written(Path::new("-"), &bytes, forced) => {
                warning = Some(error);
            }
            Err(error) => return Err(error),
        }
    }
    let unsure = (told == Told::Unsure).then(|| bytes.clone());
    let lines = memchr::memrchr(b'\n', &bytes).map_or(0, |nl| nl + 1);
    let past = bytes.split_off(lines);
    let rest = rest(Shown::Text { past, unsure });
    let text = utf8(bytes);
    Ok((Piped::Text { text, warning }, Some(rest)))
}

/// `bytes`, an input from its start, as text: without a byte order mark (PAR-029), and what isn't UTF-8 in
/// them replaced, but a C1 ST ending a control string ([`ada::stdin::text`]).
fn utf8(bytes: Vec<u8>) -> Text {
    ada::stdin::text(ada::utf8::unmarked(bytes)).into()
}

fn print_doc(
    args: &Args,
    config: &Config,
    theme: &Theme,
    resolver: &dyn Resolver,
    path: &Path,
    fit: Option<(&Text, u16)>,
) -> Result<bool, String> {
    // fzf exports the whole terminal as $COLUMNS, and the preview pane as $FZF_PREVIEW_COLUMNS.
    let env_number = |name| env::var(name).ok()?.trim().parse().ok();
    let tty = io::stdout().is_terminal();
    // Windows' console shows escapes as text until VT processing is on; the TUI gets it from
    // crossterm's first command, and a print calls crossterm for nothing else.
    #[cfg(windows)]
    if tty {
        crossterm::ansi_support::supports_ansi();
    }
    let screen = || tty.then(|| crossterm::terminal::size().ok()).flatten();
    let width = args
        .width
        .or_else(|| env_number("FZF_PREVIEW_COLUMNS"))
        .or_else(|| env_number("COLUMNS"))
        .or_else(|| screen().map(|(w, _)| w))
        .unwrap_or(80)
        .max(1);
    // A preview pane's height bounds what's read and printed.
    let preview: Option<u16> = args
        .height
        .or_else(|| env_number("FZF_PREVIEW_LINES"))
        .map(|h| h.max(1));
    let rows = preview.map(|h| usize::from(h).max(PREVIEW_ROWS));
    let forced = config.forced_type(&Source::of(path));
    // a note is read whole, `-l md` or not
    let head = rows
        .filter(|_| forced != Some(FileType::Markdown))
        .map(|rows| {
            // each line takes a row at least, and a row's text is rarely over 4 bytes a column
            let lines = args.line.map_or(0, |l| l as usize) + rows;
            Head {
                lines,
                bytes: (lines * (usize::from(width) + 1) * 4).max(1 << 16),
            }
        });
    // Images only where they reach a terminal, or when asked for by name.
    let to_terminal = tty || preview.is_some() || matches!(args.images, ImageMode::Force(_));
    let proto = to_terminal
        .then(|| images::print_proto(config.images, |name| env::var(name).ok()))
        .flatten();
    let height = preview.or_else(|| screen().map(|(_, h)| h)).unwrap_or(24);
    let cell = proto.map(|_| images::cell_size());
    // Printed code wraps, as there is no scrolling sideways on paper; a preview pane clips it
    // instead when code_wrap is off, and --code-wrap off clips any print.
    let params = LayoutParams {
        width,
        max_width: config.max_width,
        table_mode: config.table_mode,
        properties: config.properties,
        code_wrap: args
            .code_wrap
            .unwrap_or(config.code_wrap || preview.is_none()),
        // the TUI names a code block's language on its top row; a print leaves it out
        code_labels: false,
        // set below for a file of code
        bare: false,
        line_numbers: config.line_numbers,
        glyphs_gen: theme.glyphs.generation(),
        images: cell.map(|cell| ImageFit {
            cell,
            max_rows: (height * 3 / 5).max(1),
            screen_rows: height,
        }),
    };
    // an empty pattern (fzf's query before a key) marks nothing; a bad one, typed halfway, warns
    let matches = match args.matching.as_deref().filter(|p| !p.is_empty()) {
        Some(pattern) => search::compile(pattern)
            .inspect_err(|e| eprintln!("ada: warning: --match: {e}"))
            .ok(),
        None => None,
    };
    // `-f`: what the input holds, then what's appended to it, as `tail -f` (FEAT-027)
    if args.follow {
        let vault = match path == Path::new("-") {
            true => Vault::None,
            false => Vault::of(path),
        };
        let dialect = config.flavor.dialect(vault);
        return print::follow::run(path, forced, theme, params, dialect)
            .map(|()| true)
            .map_err(|e| e.to_string());
    }
    // A whole text file, or code ada lexes itself, prints a piece at a time (O-52, PRN-003); a
    // preview reads only its head, and `--line`, `--match` and `--gutter` need the whole layout.
    let mut read = Vec::new();
    if fit.is_none()
        && rows.is_none()
        && args.line.is_none()
        && matches.is_none()
        && !args.gutter
        && forced != Some(FileType::Markdown)
    {
        let numbered = FileType::Text { lang: None }.params(params).line_numbers;
        match print::stream::start(path, forced, numbered != LineNumbers::Off) {
            Start::Stream(stream) => {
                let theme = theme.without_code_bg();
                let params = LayoutParams {
                    bare: true,
                    ..params
                };
                return stream
                    .run(&theme, params)
                    .map(|()| true)
                    .map_err(|e| e.to_string());
            }
            Start::Whole(bytes) => read = bytes,
        }
    }
    // a piped image prints from a file of its own, removed once it's printed
    let mut own = None;
    let piped = path == Path::new("-");
    let (path, text, vault) = if let Some((text, _)) = fit {
        (path, text.clone(), Vault::of(path))
    } else if piped {
        match read_stdin(read, head, forced)? {
            Piped::Text { text, warning } => {
                if let Some(error) = warning {
                    eprintln!("ada: warning: {error}");
                }
                (path, text, Vault::None)
            }
            Piped::Image(image) => (own.insert(image).path(), Text::default(), Vault::None),
        }
    } else {
        let loaded = app::load_doc_head(Source::File(path.to_owned()), None, head, forced);
        if let Some(Msg::DocFailed { path, error }) = &loaded.warning {
            eprintln!("ada: warning: {}: {error}", path.as_path().display());
        }
        match loaded.msg {
            Msg::DocLoaded { text, vault, .. } => (path, text, vault),
            Msg::DocFailed { path, error } => {
                return Err(format!("{}: {error}", path.as_path().display()));
            }
            other => return Err(format!("unexpected {other:?}")),
        }
    };
    let filetype = FileType::read_as(forced, path, &text);
    // a file of code prints on the terminal's background, as a note's text does
    let code_theme = matches!(filetype, FileType::Text { .. }).then(|| theme.without_code_bg());
    let theme = code_theme.as_ref().unwrap_or(theme);
    // `-F`'s print, of `FIT_BYTES` at most, may hand over to the viewer, which keeps to one
    // malloc arena (O-32): threads started on more keep them
    if fit.is_none() {
        print::start();
    }
    // git runs while the document is parsed and laid out; never for stdin, an image or a view
    // (architecture §8)
    let lines = !matches!(filetype, FileType::Image | FileType::VIEW);
    let diffs = (args.gutter && !piped && lines).then(|| {
        thread::spawn({
            let path = path.to_owned();
            move || git::run(&path)
        })
    });
    // the notes a note embeds, transcluded (OBS-007)
    let embeds = match filetype == FileType::Markdown && !piped {
        true => ada::doc::embed::gather(path, &text, resolver),
        false => Default::default(),
    };
    let dialect = config.flavor.dialect(vault);
    // a preview of a note parses as far as its rows are likely to go (PRN-013), unless a match may take
    // in what comes after them
    let within = matches
        .as_ref()
        .is_none_or(|re| search::stays_in_line(re.as_str()));
    let lines = rows.filter(|_| fit.is_none() && within).map(|rows| {
        let rows = u32::try_from(rows).unwrap_or(u32::MAX);
        (args.line.unwrap_or(0)).saturating_add(rows.saturating_mul(LINES_A_ROW))
    });
    let (mut doc, rest) = match (filetype, lines) {
        (FileType::VIEW, _) => (hexview::printed(&text), None),
        (_, Some(lines)) => filetype.parse_head(path, &text, dialect, &embeds, lines),
        _ => (filetype.parse_shared(path, &text, dialect, &embeds), None),
    };
    // fzf redraws its preview pane for every file: its images can replace the last file's
    let reuse_ids = env::var_os("FZF_PREVIEW_LINES").is_some();
    let find = |doc: &Doc| {
        let (proto, cell) = proto.zip(cell)?;
        let found = print::Pictures::find(doc, path, resolver, proto, cell, reuse_ids);
        Some(found)
    };
    let pictures = find(&doc);
    let gutter = diffs
        .and_then(|git| git.join().ok().flatten())
        .map(|d| LineMarks::new(&d.total, &d.unstaged, d.untracked));
    let opts = print::Options {
        align: args.line,
        rows,
        images: pictures.as_ref(),
        matches: matches.as_ref(),
        gutter: gutter.as_ref(),
    };
    // a file of code is laid out bare on that background, but beside the git gutter, which
    // takes the margin's first column
    let bare = code_theme.is_some() && gutter.as_ref().is_none_or(LineMarks::is_empty);
    let params = LayoutParams {
        bare,
        ..filetype.params(params)
    };
    if let Some((_, height)) = fit {
        // laid out and written to memory first: printed only if it fits, else the viewer shows
        // it. As `less -F`, the screen's last row is the prompt's: as many rows as the screen
        // has don't fit
        let mut out = Vec::new();
        print::write(&doc, theme, params, opts, &mut out).map_err(|e| e.to_string())?;
        if out.iter().filter(|&&b| b == b'\n').count() >= usize::from(height) {
            return Ok(false);
        }
        let mut stdout = io::stdout().lock();
        return match stdout.write_all(&out).and_then(|()| stdout.flush()) {
            Err(e) if e.kind() != io::ErrorKind::BrokenPipe => Err(e.to_string()),
            _ => Ok(true),
        };
    }
    let result = match rest {
        None => print::run(&doc, theme, params, opts),
        Some(rest) => match print::run_head(&doc, theme, params, opts) {
            Ok(None) => {
                std::mem::forget(rest);
                Ok(())
            }
            // the head shows fewer rows than are asked for: the rest of the note's after them
            Ok(Some(written)) => {
                rest.finish(&mut doc);
                let pictures = find(&doc);
                let opts = print::Options {
                    images: pictures.as_ref(),
                    ..opts
                };
                print::run_past(&doc, theme, params, opts, written)
            }
            Err(e) => Err(e),
        },
    };
    // ada exits next: the document is left for the OS to reclaim instead of freed (O-31).
    std::mem::forget(doc);
    std::mem::forget(text);
    result.map(|()| true).map_err(|e| e.to_string())
}

/// The most of a file `-F` reads to tell whether it fits on the screen: past this, the viewer
/// shows it, as no screen holds it.
const FIT_BYTES: u64 = 256 * 1024;

/// A file's text, or its view's, when it's small enough that it might fit on a screen
/// ([`FIT_BYTES`]).
fn small_file(path: &Path, forced: Option<FileType>) -> Option<Text> {
    let meta = fs::metadata(path).ok()?;
    if !meta.is_file() || meta.len() > FIT_BYTES {
        return None;
    }
    let bytes = ada::utf8::from_utf16(fs::read(path).ok()?);
    let image = FileType::by_path(path) == Some(FileType::Image);
    let view = || hexview::takes(path, &bytes, forced) || hexview::takes_text(path, &bytes, forced);
    match !image && view() {
        true => hexview::show(path, forced, None).ok().map(Text::from),
        // as before there were views: an image's bytes go to the viewer
        false => (!filetype::is_binary(&bytes)).then(|| utf8(bytes)),
    }
}

/// `--color-only`, as git's `interactive.diffFilter` runs it: the input's lines in their colors,
/// one line out for each line in (X-174). A filter refuses nothing: a NUL in a diff's line (of
/// a file git takes for text) is no binary input, and `git add -p` gives up on a filter whose
/// lines it can't pair with its own.
fn color_only(path: &Path, forced: Option<FileType>, theme: &Theme) -> Result<(), String> {
    let bytes = if path == Path::new("-") {
        let mut bytes = Vec::new();
        app::read_capped(&mut ada::stdin::input(), &mut bytes)
            .map_err(|e| format!("stdin: {e}"))?;
        bytes
    } else {
        fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?
    };
    let text = utf8(ada::utf8::from_utf16(bytes));
    let filetype = forced.unwrap_or_else(|| FileType::of(path, &text));
    // text in its own colors (`-l ansi`) is what it shows, a line for each line
    if filetype == FileType::ANSI {
        let mut stdout = io::stdout().lock();
        return match stdout
            .write_all(text.as_bytes())
            .and_then(|()| stdout.flush())
        {
            Err(e) if e.kind() != io::ErrorKind::BrokenPipe => Err(e.to_string()),
            _ => Ok(()),
        };
    }
    let lang = match filetype {
        FileType::Text { lang } => lang,
        _ => None,
    };
    let theme = theme.with_bg(false).without_code_bg();
    let text = filetype.shown_text(path, &text);
    print::color_only(&text, lang, &theme).map_err(|e| e.to_string())
}
