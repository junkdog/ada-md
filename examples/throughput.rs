//! What ada takes for a byte of source, for every lexer and every markdown construct, in seconds
//! (BEN-009; ada-throughput in the vault): the instructions, against `bench/throughput.tsv`, and
//! the MB/s beside them.
//!
//! ```zsh
//! cargo build --release --locked --example throughput   # first, so that no compile is in the run
//! cargo throughput                 # every cell; exits 1 when one is over its limit
//! cargo throughput python go       # an input's cells, or those whose name has the word (`md`)
//! cargo throughput "c: lex"        # one cell; `lex`, a stage's
//! cargo throughput --save [WORD…]  # what they take now becomes the baseline
//! cargo throughput --ceilings "md xl"  # with the ceiling kernels and pulldown-cmark, MB/s alone
//! ```
//!
//! Every cell runs whatever the words, which choose what is shown, checked and saved: a few cells
//! alone find the caches, the branch predictor and the heap in another state (a 12 KB note's print
//! at 4% fewer instructions and 35% more MB/s).
//!
//! - **A lexer's cells** are `lex`, `ada_parse::lex` a line, and `highlight`, ada's whole path. Its
//!   input is the frozen files of `corpus/lex/LANG` under B2's root (`bench/throughput/corpus.zsh`
//!   makes one), up to about 1 MB. Every [`Lang`] has to have one.
//! - **Markdown's** are `parse`, `layout` and `print` at 100 columns, over B2's documents, the
//!   frozen notes and a generated document a construct (`throughput/generate.rs`). Its code blocks
//!   aren't highlighted: that is the lexers'.
//!
//! The instructions are the check: they repeat from process to process, beside other jobs too. The
//! MB/s are only shown, and need a quiet machine (`work-lock bench --cpus 2`); `--save` keeps them
//! for the next run to show its own against. Three things make them steady: the cells run in turn,
//! a pass each a round, since a branch predictor learns a small input repeated back to back; a
//! process works until the core's clock is up before it counts; and the best pass of
//! [`PROCESSES`] processes is taken, as where a process's memory lies moves some cells by a tenth.
//! An input under [`ROUGH`] bytes is over too soon to time well, and its MB/s has a `~`.

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::hint::black_box;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode, Stdio};
use std::time::{Duration, Instant};
use std::{env, fs, io};

use ada::doc::{Block, BlockKind, Doc};
use ada::highlight::{self, SyntaxTheme};
use ada::layout::{self, LayoutParams, TableMode};
use ada::print;
use ada::theme::Theme;
use ada_parse::{Lang, State};
use counter::{Counter, made_on};
use generate::Read;

#[path = "throughput/ceilings.rs"]
mod ceilings;
#[path = "common/counter.rs"]
mod counter;
#[path = "throughput/generate.rs"]
mod generate;

/// Processes a run takes the best of, and the rounds each counts, after one it doesn't.
const PROCESSES: usize = 3;
const ROUNDS: usize = 3;
/// How long a process works before it counts: the clock took ~300 ms to come up (1.4× slow till then).
const WARM: Duration = Duration::from_millis(300);
/// Over the baseline's instructions by this share and by this many is a regression.
const LIMIT: f64 = 0.01;
const FEWEST: u64 = 2_000;
/// An input smaller than this is timed roughly.
const ROUGH: usize = 200_000;
/// B2's print width.
const WIDTH: u16 = 100;

const BASELINE: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/bench/throughput.tsv");

const LEXER: [&str; 2] = ["lex", "highlight"];
const MARKDOWN: [&str; 3] = ["parse", "layout", "print"];
/// The kernels beside them, for `--ceilings` (`throughput/ceilings.rs`): C0, C1 for each stage, and
/// pulldown-cmark's events and HTML.
const CEILINGS: [&str; 7] = [
    "c0",
    "c1 lex",
    "c1 parse",
    "c1 layout",
    "c1 print",
    "pulldown",
    "pulldown html",
];

/// B2's documents in its corpus, then the frozen notes as CommonMark and as Obsidian's dialect.
const DOCUMENTS: [&str; 4] = ["s", "m", "l", "xl"];
static NOTES: [(&str, Read); 2] = [
    ("notes", Read::COMMONMARK),
    ("notes-obsidian", Read::OBSIDIAN),
];
static COMMONMARK: Read = Read::COMMONMARK;
/// The generated ones, by [`generate::by_id`]'s names.
const GENERATED: [&str; 21] = [
    "prose",
    "unicode",
    "emphasis",
    "code-span",
    "links",
    "footnotes",
    "headings",
    "lists",
    "quotes",
    "tables",
    "table-wide",
    "fences",
    "html",
    "long-lines",
    "math",
    "prices",
    "properties",
    "tags",
    "highlights",
    "comments",
    "embeds",
];

/// The lexers with a set of their own for C1.
const SETS: [(Lang, &[u8]); 4] = [
    (Lang::Log, ceilings::LOG),
    (Lang::Json, ceilings::JSON),
    (Lang::Makefile, ceilings::MAKE),
    (Lang::Bash, ceilings::BASH),
];

/// A lexer's name here, as `fuzz/lang.zsh` has it: `python`, `x86asm`.
fn name(lang: Lang) -> String {
    format!("{lang:?}").to_ascii_lowercase()
}

/// A markdown input's: `md xl`, `md tables`.
fn md(id: &str) -> String {
    format!("md {id}")
}

struct Args {
    save: bool,
    ceilings: bool,
    /// This process's own rounds, a line a cell: what a run reads from its processes. With words,
    /// their cells alone, which a profile wants (`bench/throughput/profile.zsh`).
    raw: bool,
    rounds: usize,
    words: Vec<String>,
    /// Every input's name.
    names: Vec<String>,
}

impl Args {
    fn new() -> Result<Self, String> {
        let markdown = (DOCUMENTS.into_iter())
            .chain(NOTES.iter().map(|n| n.0))
            .chain(GENERATED);
        let mut args = Args {
            save: false,
            ceilings: false,
            raw: false,
            rounds: ROUNDS,
            words: Vec::new(),
            names: (Lang::ALL.iter().map(|&l| name(l)))
                .chain(markdown.map(md))
                .collect(),
        };
        let mut rest = env::args().skip(1);
        while let Some(arg) = rest.next() {
            match arg.as_str() {
                "--save" => args.save = true,
                "--ceilings" => args.ceilings = true,
                "--raw" => args.raw = true,
                "--rounds" => {
                    let n = rest.next().and_then(|n| n.parse().ok()).filter(|&n| n > 0);
                    args.rounds = n.ok_or("--rounds: a number above 0")?;
                }
                _ if arg.starts_with('-') => return Err(format!("{arg}: unknown")),
                _ => args.words.push(arg),
            }
        }
        Ok(args)
    }

    /// Whether the cell of `input` and `stage` is wanted: a word is an input's whole name (`c` is
    /// not `css`), a stage's, a cell's, or a part of cells' names.
    fn takes(&self, input: &str, stage: &str) -> bool {
        if CEILINGS.contains(&stage) && !self.ceilings {
            return false;
        }
        let is_input = |w: &str| self.names.iter().any(|n| n == w);
        let is_stage = |w: &str| LEXER.contains(&w) || MARKDOWN.contains(&w);
        self.words.is_empty()
            || self.words.iter().any(|w| match w.split_once(": ") {
                _ if is_input(w) => w == input,
                _ if is_stage(w) => w == stage,
                Some((i, s)) if is_input(i) => i == input && s == stage,
                _ => format!("{input}: {stage}").contains(w.as_str()),
            })
    }

    fn takes_any(&self, input: &str, stages: &[&str]) -> bool {
        stages.iter().any(|s| self.takes(input, s))
    }
}

/// What a pass took.
#[derive(Clone, Copy)]
struct Took {
    instructions: Option<u64>,
    ns: u64,
}

impl Took {
    /// The least of both.
    fn min(self, other: Took) -> Took {
        let instructions = self.instructions.into_iter().chain(other.instructions);
        Took {
            instructions: instructions.min(),
            ns: self.ns.min(other.ns),
        }
    }
}

struct Meter(Option<Counter>);

impl Meter {
    /// `f` counted and timed; what it returns is freed after.
    fn take<T>(&self, f: impl FnOnce() -> T) -> Took {
        let from = self.0.as_ref().map(Counter::read);
        let start = Instant::now();
        let out = black_box(f());
        let ns = start.elapsed().as_nanos() as u64;
        let to = self.0.as_ref().map(Counter::read);
        drop(out);
        Took {
            instructions: from.zip(to).map(|(from, to)| to - from),
            ns,
        }
    }
}

/// An input, there for as long as the process.
#[derive(Clone, Copy)]
struct Input {
    name: &'static str,
    bytes: usize,
    hash: u64,
}

impl Input {
    fn new(name: String, texts: &[impl AsRef<str>]) -> Self {
        let whole: String = texts.iter().map(AsRef::as_ref).collect();
        Input {
            name: name.leak(),
            bytes: whole.len(),
            hash: generate::fnv1a(whole.as_bytes()),
        }
    }
}

type Pass = Box<dyn FnMut(&Meter) -> Took>;

/// The cells of this process, made as they're wanted.
struct Bench<'a> {
    args: &'a Args,
    corpus: PathBuf,
    cells: Vec<(Input, &'static str, Pass)>,
}

impl Bench<'_> {
    /// `f` as `input`'s `stage`, if it's wanted.
    fn cell<T>(&mut self, input: Input, stage: &'static str, mut f: impl FnMut() -> T + 'static) {
        if self.args.takes(input.name, stage) {
            let pass = Box::new(move |m: &Meter| m.take(&mut f));
            self.cells.push((input, stage, pass));
        }
    }

    fn lexers(&mut self, theme: &'static SyntaxTheme) -> Result<(), String> {
        let stages = [&LEXER[..], &["c0", "c1 lex"]].concat();
        let langs = Lang::ALL.iter().map(|&l| (l, name(l)));
        let langs: Vec<_> = langs
            .filter(|(_, n)| self.args.takes_any(n, &stages))
            .collect();
        let dir = self.corpus.join("lex");
        let without: Vec<&str> = (langs.iter())
            .filter(|(_, n)| !dir.join(n).is_dir())
            .map(|(_, n)| n.as_str())
            .collect();
        if !without.is_empty() {
            return Err(format!(
                "no input in {} for {} (bench/throughput/corpus.zsh makes one)",
                dir.display(),
                without.join(", ")
            ));
        }
        for (lang, name) in langs {
            let texts: &'static [String] = files(&dir.join(&name))?.leak();
            let input = Input::new(name, texts);
            // split before the timing, for the lexer alone (X-051)
            let lines: Vec<Vec<&str>> = texts.iter().map(|t| t.lines().collect()).collect();
            let mut spans = Vec::new();
            self.cell(input, "lex", move || {
                for file in &lines {
                    let mut state = State::default();
                    for line in file {
                        ada_parse::lex(lang, line, &mut state, &mut spans);
                        black_box(&spans);
                    }
                }
            });
            let label = lang.label();
            assert_eq!(Lang::from_token(label), Some(lang), "{label}");
            self.cell(input, "highlight", move || {
                for text in texts {
                    black_box(highlight::highlight(1, label, text, theme));
                }
            });
            if let Some(&(_, set)) = SETS.iter().find(|(l, _)| *l == lang) {
                let set = ceilings::Set::new(set);
                self.cell(input, "c0", move || total(texts, ceilings::read));
                self.cell(input, "c1 lex", move || classify(&set, texts));
            }
        }
        Ok(())
    }

    fn markdown(&mut self, theme: &'static Theme) -> Result<(), String> {
        let stages = [&MARKDOWN[..], &CEILINGS].concat();
        for id in DOCUMENTS {
            if self.args.takes_any(&md(id), &stages) {
                let text = read(&self.corpus.join(format!("{id}.md")))?;
                self.document(id, vec![text], &COMMONMARK, theme);
            }
        }
        for (id, how) in &NOTES {
            if self.args.takes_any(&md(id), &stages) {
                self.document(id, files(&self.corpus.join("notes"))?, how, theme);
            }
        }
        for id in GENERATED {
            if self.args.takes_any(&md(id), &stages) {
                let made = Box::leak(Box::new(generate::by_id(id).expect("a generator")));
                let texts = made.texts().into_iter().map(str::to_owned).collect();
                let docs = self.document(id, texts, &made.read, theme);
                made.check(&docs).map_err(|e| format!("{id}: {e}"))?;
            }
        }
        Ok(())
    }

    /// The cells of a document or of notes, and their parses.
    fn document(
        &mut self,
        id: &'static str,
        texts: Vec<String>,
        how: &'static Read,
        theme: &'static Theme,
    ) -> Vec<Doc> {
        let texts: &'static [String] = texts.leak();
        let input = Input::new(md(id), texts);
        let parse = move || -> Vec<Doc> {
            let texts = texts.iter().enumerate();
            texts.map(|(i, t)| how.parse(i, t)).collect()
        };
        let params = LayoutParams {
            width: WIDTH,
            max_width: None,
            // the widths shared out under pressure: a grid however wide, not record cards
            table_mode: match id {
                "table-wide" => TableMode::Grid,
                _ => Default::default(),
            },
            code_wrap: true,
            code_labels: true,
            bare: false,
            line_numbers: Default::default(),
            glyphs_gen: theme.glyphs.generation(),
            properties: Default::default(),
            images: None,
        };
        self.cell(input, "parse", parse);
        let docs = parse();
        self.cell(input, "layout", move || {
            let docs = docs.iter();
            docs.map(|d| layout::layout(d, &theme.glyphs, params))
                .collect::<Vec<_>>()
        });
        let mut docs = parse();
        docs.iter_mut().for_each(plain);
        // into one buffer, as big as the output from the first round on
        let mut out = Vec::new();
        let mut print = move || {
            out.clear();
            for d in &docs {
                print::write(d, theme, params, print::Options::default(), &mut out)
                    .expect("writing to a Vec");
            }
            out.len()
        };
        let docs = parse();
        if self.args.ceilings {
            let set = ceilings::Set::new(ceilings::MARKDOWN);
            self.cell(input, "c0", move || total(texts, ceilings::read));
            self.cell(input, "c1 parse", move || classify(&set, texts));
            let runs: Vec<&str> = docs.iter().flat_map(ceilings::text_of).collect();
            let words = ceilings::Text::new(&runs);
            self.cell(input, "c1 layout", move || ceilings::widths(&words));
            let printed = vec![b'x'; print()];
            let mut into = printed.clone();
            self.cell(input, "c1 print", move || {
                ceilings::write(&printed, &mut into);
            });
            self.cell(input, "pulldown", move || {
                texts.iter().map(|t| ceilings::events(t)).sum::<usize>()
            });
            self.cell(input, "pulldown html", move || {
                texts.iter().map(|t| ceilings::html(t)).collect::<Vec<_>>()
            });
        }
        self.cell(input, "print", print);
        docs
    }

    /// This process's rounds: a line a cell, for [`Row::parse`].
    fn run(mut self, start: Instant) {
        // a stage at a time over every input, so that no input's two passes follow each other
        let order = |stage: &str| {
            let mut stages = LEXER.iter().chain(&MARKDOWN).chain(&CEILINGS);
            stages.position(|s| *s == stage)
        };
        self.cells.sort_by_key(|(_, stage, _)| order(stage));
        let meter = Meter(Counter::new());
        while start.elapsed() < WARM {
            black_box(generate::fnv1a(&[1; 4096]));
        }
        let mut best: Vec<Option<Took>> = vec![None; self.cells.len()];
        for round in 0..=self.args.rounds {
            for ((.., pass), best) in self.cells.iter_mut().zip(&mut best) {
                let took = pass(&meter);
                if round > 0 {
                    *best = Some(best.map_or(took, |b| b.min(took)));
                }
            }
        }
        for ((input, stage, _), took) in self.cells.iter().zip(best) {
            let took = took.expect("a round");
            println!(
                "{}\t{stage}\t{}\t{:016x}\t{}\t{}",
                input.name,
                input.bytes,
                input.hash,
                or_dash(took.instructions),
                took.ns
            );
        }
    }
}

fn total(texts: &[String], f: impl Fn(&[u8]) -> u64) -> u64 {
    let sums = texts.iter().map(|t| f(t.as_bytes()));
    sums.fold(0, u64::wrapping_add)
}

fn classify(set: &ceilings::Set, texts: &[String]) -> usize {
    let counts = texts.iter().map(|t| set.classify(t.as_bytes()));
    counts.map(|(marks, lines)| marks + lines).sum()
}

fn read(path: &Path) -> Result<String, String> {
    let bytes = fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?;
    Ok(String::from_utf8_lossy(&bytes).into_owned())
}

/// `dir`'s files in the order of their names.
fn files(dir: &Path) -> Result<Vec<String>, String> {
    let entries = fs::read_dir(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let mut paths: Vec<PathBuf> = entries.flatten().map(|e| e.path()).collect();
    paths.sort();
    paths.iter().map(|p| read(p)).collect()
}

/// The code blocks as `txt`, so that print doesn't highlight them: that is the lexers' cells', and
/// is done on a thread of its own.
fn plain(doc: &mut Doc) {
    fn walk(blocks: &mut [Block]) {
        for block in blocks {
            match &mut block.kind {
                BlockKind::Code(code) => code.lang = Some("txt".into()),
                BlockKind::Properties(p) => p.source.lang = Some("txt".into()),
                BlockKind::List(list) => {
                    list.items.iter_mut().for_each(|i| walk(&mut i.blocks));
                }
                BlockKind::Quote { blocks, .. } => walk(blocks),
                BlockKind::Embed(e) => walk(&mut e.blocks),
                _ => {}
            }
        }
    }
    walk(&mut doc.blocks);
    for note in &mut doc.footnotes {
        walk(&mut note.blocks);
    }
    let blocks = doc.code_blocks();
    assert!(blocks.iter().all(|b| highlight::key(b).is_none()));
}

/// A cell as a run shows it: the best of its processes.
struct Row {
    input: String,
    stage: String,
    bytes: usize,
    hash: String,
    took: Took,
}

impl Row {
    fn parse(line: &str) -> Option<Row> {
        let mut f = line.split('\t');
        Some(Row {
            input: f.next()?.to_owned(),
            stage: f.next()?.to_owned(),
            bytes: f.next()?.parse().ok()?,
            hash: f.next()?.to_owned(),
            took: Took {
                instructions: f.next()?.parse().ok(),
                ns: f.next()?.parse().ok()?,
            },
        })
    }

    fn name(&self) -> String {
        format!("{}: {}", self.input, self.stage)
    }

    fn mbs(&self) -> f64 {
        self.bytes as f64 * 1e3 / self.took.ns.max(1) as f64
    }
}

/// What a cell took when the baseline was saved.
struct Was {
    bytes: usize,
    hash: String,
    instructions: Option<u64>,
    mbs: f64,
}

/// `bench/throughput.tsv`: what it was made on, and each cell.
fn read_baseline() -> (String, BTreeMap<String, Was>) {
    let text = fs::read_to_string(BASELINE).unwrap_or_default();
    let on = text.lines().find_map(|l| l.strip_prefix("# on "));
    let was = |l: &str| {
        let mut f = l.split('\t');
        let name = f.next()?.to_owned();
        let was = Was {
            bytes: f.next()?.parse().ok()?,
            hash: f.next()?.to_owned(),
            instructions: f.next()?.parse().ok(),
            mbs: f.next()?.parse().ok()?,
        };
        Some((name, was))
    };
    let cells = text.lines().filter(|l| !l.starts_with('#'));
    (
        on.unwrap_or_default().to_owned(),
        cells.filter_map(was).collect(),
    )
}

fn save(cells: &BTreeMap<String, Was>) -> io::Result<()> {
    let mut out = format!(
        "# Each cell of examples/throughput.rs: its input's bytes and hash, the instructions of a pass over it,\n\
         # and the MB/s, which are only for the eye. Written by `cargo throughput --save`.\n# on {}\n",
        made_on()
    );
    for (name, c) in cells {
        let (bytes, hash, instructions) = (c.bytes, &c.hash, or_dash(c.instructions));
        writeln!(out, "{name}\t{bytes}\t{hash}\t{instructions}\t{:.1}", c.mbs).expect("a string");
    }
    fs::write(BASELINE, out)
}

/// What wasn't counted is a dash.
fn or_dash(n: Option<u64>) -> String {
    n.map_or("-".into(), |n| n.to_string())
}

/// The cells of `stages`, a line an input: instructions a byte and MB/s, each with how far it is
/// from the baseline's.
fn table(title: &str, stages: &[&str], rows: &[Row], baseline: &BTreeMap<String, Was>) {
    let mut lines: Vec<(&str, usize, Vec<Option<&Row>>)> = Vec::new();
    for row in rows {
        let Some(at) = stages.iter().position(|s| *s == row.stage) else {
            continue;
        };
        let i = lines.iter().position(|l| l.0 == row.input);
        let i = i.unwrap_or_else(|| {
            lines.push((&row.input, row.bytes, vec![None; stages.len()]));
            lines.len() - 1
        });
        lines[i].2[at] = Some(row);
    }
    if lines.is_empty() {
        return;
    }
    let kernels = stages == CEILINGS;
    let mut out = format!("{title:<18} {:>6}", "KB");
    for stage in stages {
        match kernels {
            true => write!(out, " {stage:>13}"),
            false => write!(
                out,
                "  {:>16} {:>6} {:>7} {:>5}",
                format!("{stage} ins/B"),
                "",
                "MB/s",
                ""
            ),
        }
        .expect("a string");
    }
    for (input, bytes, cells) in lines {
        write!(out, "\n{input:<18} {:>6.0}", bytes as f64 / 1e3).expect("a string");
        for row in cells {
            let Some(row) = row else {
                let width = if kernels { 14 } else { 39 };
                write!(out, "{:width$}", "").expect("a string");
                continue;
            };
            let rough = if bytes < ROUGH { "~" } else { "" };
            let mbs = format!("{rough}{:.0}", row.mbs());
            if kernels {
                write!(out, " {mbs:>13}").expect("a string");
                continue;
            }
            let was = baseline.get(&row.name()).filter(|w| w.hash == row.hash);
            let now = row.took.instructions;
            let share = now.zip(was.and_then(|w| w.instructions));
            let share = share.map(|(now, was)| now as f64 / was.max(1) as f64 - 1.0);
            let speed = was.map(|w| row.mbs() / w.mbs - 1.0);
            write!(
                out,
                "  {:>16} {:>6} {mbs:>7} {:>5}",
                now.map_or("-".into(), |n| format!("{:.2}", n as f64 / bytes as f64)),
                share.map_or(String::new(), |s| format!("{:+.1}%", s * 100.0)),
                speed.map_or(String::new(), |s| format!("{:+.0}%", s * 100.0)),
            )
            .expect("a string");
        }
    }
    println!("{out}\n");
}

/// The wanted cells, each the best of [`PROCESSES`] processes', which run every cell: a few alone
/// read otherwise.
fn measure(args: &Args) -> Result<Vec<Row>, String> {
    let exe = env::current_exe().map_err(|e| e.to_string())?;
    let mut rows: Vec<Row> = Vec::new();
    for _ in 0..PROCESSES {
        let mut process = Command::new(&exe);
        process.args(["--raw", "--rounds", &args.rounds.to_string()]);
        if args.ceilings {
            process.arg("--ceilings");
        }
        let done = process.stderr(Stdio::inherit()).output();
        let done = done.map_err(|e| format!("{}: {e}", exe.display()))?;
        if !done.status.success() {
            return Err("a process of the run failed".into());
        }
        let out = String::from_utf8_lossy(&done.stdout);
        let these: Vec<Row> = out.lines().filter_map(Row::parse).collect();
        if rows.is_empty() {
            rows = these;
            continue;
        }
        assert_eq!(rows.len(), these.len(), "the processes' cells");
        for (row, this) in rows.iter_mut().zip(these) {
            assert_eq!((row.name(), &row.hash), (this.name(), &this.hash));
            row.took = row.took.min(this.took);
        }
    }
    rows.retain(|r| args.takes(&r.input, &r.stage));
    Ok(rows)
}

fn main() -> ExitCode {
    let start = Instant::now();
    counter::one_cpu();
    match Args::new().and_then(|args| run(&args, start)) {
        Ok(code) => code,
        Err(e) => {
            eprintln!("throughput: {e}");
            ExitCode::from(2)
        }
    }
}

fn run(args: &Args, start: Instant) -> Result<ExitCode, String> {
    if args.raw {
        let theme: &Theme = Box::leak(Box::new(Theme::builtin()));
        let root = env::var_os("B2_ROOT").map(PathBuf::from);
        let root =
            root.unwrap_or_else(|| Path::new(env!("CARGO_MANIFEST_DIR")).join("bench/b2/root"));
        let mut b = Bench {
            args,
            corpus: root.join("corpus"),
            cells: Vec::new(),
        };
        b.lexers(Box::leak(Box::new(SyntaxTheme::new(&theme.syntax))))?;
        b.markdown(theme)?;
        b.run(start);
        return Ok(ExitCode::SUCCESS);
    }
    let rows = measure(args)?;
    if rows.is_empty() {
        return Err(format!("no cell of {}", args.words.join(", ")));
    }
    let (on, mut baseline) = read_baseline();
    if rows.iter().all(|r| r.took.instructions.is_none()) {
        println!(
            "no instructions counted here (Linux, perf_event_paranoid ≤ 2): nothing to check\n"
        );
    }
    if !baseline.is_empty() && on != made_on() {
        println!(
            "the baseline is from another setup: {on}\nthis one: {}\n",
            made_on()
        );
    }
    table("lexer", &LEXER, &rows, &baseline);
    table("markdown", &MARKDOWN, &rows, &baseline);
    table("ceilings, MB/s", &CEILINGS, &rows, &baseline);

    let cells: Vec<&Row> = (rows.iter())
        .filter(|r| !CEILINGS.contains(&r.stage.as_str()))
        .collect();
    let (mut worse, mut better, mut new) = (0, 0, 0);
    for row in &cells {
        let name = row.name();
        let Some(was) = baseline.get(&name) else {
            new += 1;
            continue;
        };
        if was.hash != row.hash {
            println!("{name}: another input than the baseline's");
            new += 1;
            continue;
        }
        let Some((now, was)) = row.took.instructions.zip(was.instructions) else {
            continue;
        };
        let share = now as f64 / was.max(1) as f64 - 1.0;
        if share.abs() <= LIMIT || now.abs_diff(was) <= FEWEST {
            continue;
        }
        let said = if now > was { "WORSE " } else { "better" };
        *(if now > was { &mut worse } else { &mut better }) += 1;
        println!(
            "{said} {name}: {:+.1}%, {was} → {now} instructions",
            share * 100.0
        );
    }
    let gone = baseline.keys().filter(|cell| {
        let (input, stage) = cell.split_once(": ").unwrap_or((cell, ""));
        args.takes(input, stage) && !cells.iter().any(|r| r.name() == **cell)
    });
    for name in gone {
        println!("{name}: in the baseline, but no cell any more");
    }
    println!(
        "{} cells in {:.1} s: {worse} worse, {better} better, {new} new",
        cells.len(),
        start.elapsed().as_secs_f64()
    );
    if args.save {
        if args.words.is_empty() {
            baseline.clear();
        }
        baseline.extend(cells.iter().map(|r| {
            let was = Was {
                bytes: r.bytes,
                hash: r.hash.clone(),
                instructions: r.took.instructions,
                mbs: r.mbs(),
            };
            (r.name(), was)
        }));
        save(&baseline).map_err(|e| format!("{BASELINE}: {e}"))?;
        println!("saved in {BASELINE}");
        return Ok(ExitCode::SUCCESS);
    }
    if better + new > 0 {
        println!("once it's meant to stay so: cargo throughput --save");
    }
    Ok(match worse {
        0 => ExitCode::SUCCESS,
        _ => ExitCode::FAILURE,
    })
}
