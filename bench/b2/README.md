# B2: ada against other terminal markdown viewers

The harness behind the B2 section of the vault note `feature-matrix-comparison` (Performance (B2)): pty-driven
latency, CPU and memory for interactive viewers, plus `hyperfine` for print mode.

## Setup

Everything B2 installs and records lives in `B2_ROOT`, by default `bench/b2/root` (git-ignored; the
scripts use it when `B2_ROOT` isn't set). Until 2026-10-20 it was `~/b2`, which now links here, so the records'
old paths in the vault notes still resolve, and so do the installed viewers that recorded where they live
(rich's uv venv).

```zsh
cargo ordered   # ada as released, its hot code first; a plain `cargo build` isn't ordered (MEM-008)
export B2_ROOT=$PWD/bench/b2/root ADA=$PWD/target/release/ada
mkdir -p $B2_ROOT/{corpus,tools,b2}
# viewers, into a prefix of their own
cargo install --locked --root $B2_ROOT/tools treemd@0.9.1 leaf-markdown-viewer@1.29.1 md-tui@0.11.0 mdcat@2.18.0 hyperfine
cargo install --locked --root $B2_ROOT/tools mcat@0.6.5 viu@1.6.1
UV_TOOL_DIR=$B2_ROOT/tools/uv UV_TOOL_BIN_DIR=$B2_ROOT/tools/bin uv tool install rich-cli==1.8.1
# bat, kitty (kitten), chafa and glow from the distribution
cargo install --locked --root $B2_ROOT/tools mdfried@0.22.8 --no-default-features --features svg,mermaid  # no libchafa
# treemd HEAD, if wanted, as tools/bin/treemd-head; glow from the distribution; lowdown built with cc -O2
# the Obsidian viewers (2026-11-22; smd's crates.io name is another project's, so it comes from its tag)
cargo install --locked --root $B2_ROOT/tools basalt-tui@0.13.0 ekphos@0.60.20 emeraldian@0.10.2
cargo install --locked --root $B2_ROOT/tools --git https://github.com/ryanlewis/smd --tag v0.2.1 smd
# their homes: basalt panics without an Obsidian config, even on one file; ekphos reads $HOME/.config, not XDG,
# and checks for updates at every start unless told not to: run it once with HOME=$B2_ROOT/home/ekphos, then
# set check_updates = false in the .config/ekphos/config.toml it wrote there
mkdir -p $B2_ROOT/home/{basalt/config/obsidian,ekphos,emeraldian,smd}
print '{"vaults":{}}' > $B2_ROOT/home/basalt/config/obsidian/obsidian.json
# the corpus: s.md, m.md, l.md (vault notes) and xl.md (notes over 4 KB concatenated to 2 MB)
cargo build --release --manifest-path bench/b2/Cargo.toml   # the pty driver, bench/b2/target/release/b2
```

## Run

`ADA=<release ada> zsh bench/b2/full.zsh bench/b2/root/results/<date>-<sha>-all` runs all of it (the lanes,
print mode, the previewer files, images, mermaid diagrams and the tables) into a record set that `rerun.zsh` takes as REF, with
the bench cores held ready (below). A viewer new to B2 gets a dry run first: `zsh bench/b2/dry.zsh OUT
basalt,ekphos` runs the lanes alone for those viewers, with fewer runs, beside two controls (the last measured ada
and leaf), whose cells against the tables give the drift; nothing is merged. To have the full run measure it
too, list it in `lanes.py` (what `full.zsh` runs), `doctables.py` and `rank.py` (the tables and ranks), and
`plot.py` (the site's charts; a cell it can't have gets its reason in `site/perf.py`'s `MISSING`): `mkspec.py`
alone isn't enough, and the Obsidian viewers missed the 2026-11-25 run that way, their lanes merged after
(`DRY_RUNS=5 DRY_XL_RUNS=3`, the full run's counts). smd keeps its spec but isn't listed: 2 stars (the user). The steps one by one:

```zsh
B2=bench/b2/target/release/b2
python3 -I bench/b2/lanes.py   # writes lane0.json, lane1.json, lane-xl.json, lane-ready.json and lane-typed.json
L=(0,2,4,6 8,10,12,14)   # CCD0's two lanes, one thread per physical core
sudo -n /usr/local/sbin/b2-bench-profile on ${(j:,:)L} $$   # hold the cores ready, as full.zsh does (below)
for i in 0 1; do
  taskset -c $L[i+1] $B2 run bench/b2/lane$i.json $B2_ROOT/b2/lane$i.jsonl &
done; wait
taskset -c $L[1] $B2 run bench/b2/lane-xl.json $B2_ROOT/b2/lane-xl.jsonl   # the XL jobs after, on the first alone
# b2 on a core of the other CCD, the viewers on the first lane (their specs pin them)
sudo -n /usr/local/sbin/b2-bench-profile on ${(j:,:)L},16 $$
taskset -c 16 $B2 run bench/b2/lane-ready.json $B2_ROOT/b2/lane-ready.jsonl
sudo -n /usr/local/sbin/b2-bench-profile on 16 $$   # b2's core alone: the viewers' sleep between keys
taskset -c 16 $B2 run bench/b2/lane-typed.json $B2_ROOT/b2/lane-typed.jsonl
sudo -n /usr/local/sbin/b2-bench-profile on ${(j:,:)L} $$
cat $B2_ROOT/b2/{lane0,lane1,lane-xl,lane-ready,lane-typed}.jsonl > $B2_ROOT/b2/all.jsonl
python3 -I bench/b2/report.py $B2_ROOT/b2/all.jsonl; python3 -I bench/b2/rank.py
zsh bench/b2/b2a.zsh && python3 -I bench/b2/b2a_report.py
zsh bench/b2/b2p.zsh   # the previewer files: code, a log, huge files; whole and under a preview's budget
zsh bench/b2/b2i.zsh   # image previews: kitty graphics, half-blocks and symbols
# mermaid diagrams against mermaid-text (md-tui's) and mmdflux (leaf's), in process, built from the same tree as ada
cargo build --release --manifest-path bench/diagrams/compare/Cargo.toml
taskset -c 2 bench/diagrams/compare/target/release/compare --dat $B2_ROOT/mermaid.dat > $B2_ROOT/diagrams.md
python3 -I bench/b2/doctables.py > tables.md   # the vault notes' tables, × columns and ranks included
python3 -I bench/b2/plot.py $(git rev-parse --short HEAD)   # the charts' data, plots/*.dat
python3 -I site/perf.py   # the site's perf section, from those .dat files
```

The lanes are CCD0's two (since 2026-11-03, BEN-002: a job's CCD moved its per-key cells up to 1.4×, and two XL
jobs at once on CCD0 read search 1.8×): the S, M and L jobs on both at once, then the XL jobs alone on the first
(`lane0.json`, `lane1.json`, `lane-xl.json`; `layout.txt` says `ccd0`). That took 43 minutes in the first such
run (2026-11-03: the two lanes 28.4, the XL jobs alone 14.7), where the four lanes over both CCDs before took
about 18; print mode another 4.6, the previewer files 14.1, images 6.9 and the mermaid diagrams 3.4: about 72
minutes in all, without the cells that always hit their cap.

### Typed keys, and when a document is ready

Two scenarios run in jobs of their own (BEN-026, 2026-12-21), after the XL jobs. Their records hold only their own
fields, so they sit in `all.jsonl` beside the lanes' under the same names. `doctables.py` gives them tables of their
own; they aren't among the 84 cells ada's rank is counted over.

- **`typed`: keys at 30 a second, the viewer's cores left to sleep.** The lanes' keys find cores held awake at full
  clock, which no one's keys do. Each run goes 3 times through 20 line keys and 20 page keys, 33 ms apart, on M (ada
  on XL too). A key's CPU then reads 6–10× the lanes' for ada: the same instructions, on caches gone cold and a
  clock that hasn't ramped (ada-optimization, experiment 189). So what lowers these cells is less code and data
  touched a key. `b2 echo` runs beside the viewers as the floor: a program that answers each key with 100 bytes.
- **`ready`: from the launch to the document's end on the screen,** the end key pressed the moment the first screen
  shows, on L and XL, the cores held ready as in the lanes. `settle_ms` is only the last frame a viewer draws unasked:
  ada's XL settles at 5 ms and still lays out the rest until 15. A viewer that drops keys while it loads (mdfried,
  leaf on XL) gets the key again every 100 ms, for 10 s; leaf's XL cell stays empty, as its `end` does.

`b2` runs on CPU 16, on the other CCD from the viewers, held ready so that its own wake isn't in the wall time. On the
viewers' CCD, a core held ready keeps their L3 awake and a cold key reads half its cost.

Typed keys are noisy. Of two builds that turned out level, a round's median ran from 0.20 to 0.39 ms of CPU and from
0.26 to 0.81 of wall; 4 rounds read one of them 20–30% ahead, 8 rounds' median ratios put them within 4%. So
`rerun.zsh` alternates the builds over 6 rounds and `abcmp.py` takes medians of the ratios: a small change still won't
show here. `ready` holds within ±3%.

### The 2-minute cap

Every command of print mode, the previewer files and images runs once under `timeout -s KILL 120` before its
hyperfine call (`capped.zsh`, sourced by the three scripts; the user, 2026-11-02, after bat and mdfried were seen
running on for good on large inputs). One that doesn't finish is left out of the timed calls and noted in the
record set's `killed.txt` (`input mode tool`), and `doctables.py` and `b2a_report.py` show its cells as
`> 120 s`; `cap.txt` holds the cap (`B2_CAP` sets another; records without it are from before, capped at 60 s on
the huge files only). The timed runs themselves aren't wrapped, which would add `timeout`'s fork and exec to each
cell, except the huge files' (`B2P_CAP`, the same cap by default). The probe doubles as a warm-up. The TUI lanes
are bounded by `b2` itself: 20 s to paint (90 on XL), 2–5 s for each scenario's screen.

### When the screen showed it

`b2` replays each run's chunks through vt100 and records three times for first paint, end, search and reload
(BEN-003, 2026-11-03), and for the `nav` scenario's follows and backs (no lane runs it: ada's own A/Bs of what
navigation keeps, MEM-018; `src/main.rs`'s header says how a job sets it up): where the pty went quiet for 2 ms after the sentinel showed (`first_ms`, `*_shown`; what the
tables rank on), the first finished synchronized update (DEC 2026) that shows it (`first_chunk_ms`,
`*_shown_chunk`), and when the screen's text, colors aside, stays as the span ends (`first_frame_ms`, `*_frame`).
`B2_RANK=frame` ranks `doctables.py`, `rank.py` and `report.py` on the last, when every record has it.
`B2_TEXT_CHANGES=1 b2 run …` prints each change of the screen's text with its rows, to see what a later frame drew.

### Known timeouts

`timeouts.py` lists the cells that always hit their cap: md-tui 0.11.0 on XL (284 s to paint, against 90 s) and
mcat 0.6.5 on both huge files, printed whole (over 60 s); bat 0.26.1 on `huge.log` was listed until bat 0.27.0
printed it in 18.8 s (2026-12-13). They're skipped while the
installed tool's `--version` still names that version: `mkspec.py` leaves the job out and `b2p.zsh` the command,
which saves 11 minutes of lane time (about 5 of wall time) and 12 of the previewer files. The tables don't change:
`doctables.py` shows a skipped b2p cell as `> 60 s`, as when it was killed, and md-tui's XL cells were empty
already (the notes fill them from separate runs). Another version runs them again, with a note on stderr; update
or drop its entry once they finish in time. `B2_TIMEOUTS=off` runs everything.

### Print, previewer files and images

All three use `hyperfine -N` to a pipe at 100 columns, pinned to CPUs 2,4,6,8, one hyperfine call per input with
every tool in it, and take peak RSS from a short call of its own per command: a child's `ru_maxrss` counts what
hyperfine held when it spawned it, and hyperfine grows with every run it keeps, so in a long call a small tool
reports hyperfine's size. Those cores are held ready under `full.zsh` and `rerun.zsh`, but not when the scripts
are run on their own; `hyperfine` runs each command back to back after its warmup, so the cores have no time to
idle down between runs, and their times hardly move either way (print S 2.55 → 2.51 ms; ada-optimization,
experiment 28).

- `b2a.zsh`: the four notes. bat highlights the source and lowdown doesn't highlight, so neither is ranked.
  `COLUMNS=100` is exported because rich lays out at `-w` but crops each line at its console's width (80 to a pipe).
- `b2p.zsh`: inputs in `corpus/` beside the notes: `code-s.py` (Python 3.14's `fnmatch.py`), `code-m.clj`
  (Clojure 1.12.1's `clojure/core_deftype.clj`, from its jar; before 2026-11-14 these two were ada's own Rust,
  `code-s.rs` and `code-m.rs`), `code-l.rs` (zerocopy 0.8.61's `src/lib.rs`), `log.log` (1 MB of `journalctl -o short-iso`),
  `huge.log` (80 MB of the same) and `huge.json` (3.75 MB on one line: `cargo metadata` of eight projects as a JSON
  array). `whole` prints the file; `preview` gives ada `--height 50` (its fzf budget, 2,000 rows), bat
  `--line-range=:2000` and rich `--head 2000`; mcat (`-c`) and leaf (`--inline ansi:100`, since 2026-11-15) run
  `whole` only, having no budget, and `doctables.py` shows leaf's whole print under the preview too, flagged, as
  what its documented fzf preview costs. Every command is probed under the 2-minute cap first, and the huge files' timed runs run
  under `timeout -s KILL $B2P_CAP` (the same cap); a killed command shows as `> 120 s` (`> 60 s` before
  2026-11-02), and its CPU and RSS are lost (timeout signals its own process group, so it never reaps the
  child).
- `b2i.zsh`: `corpus/img/`: `fit.png` (686×811, sent to kitty as it is), `diagram.png` (2473×1808), `photo.jpg`
  (1500×2000), `photo-12mp.png`/`.jpg` and `photo-24mp.jpg` (a vault photo resized with ImageMagick), each as a
  100×50-cell preview at 10×20 px. kitty: ada, `kitten icat` streamed and through shared memory (its leftover
  `/dev/shm/icat-*` files are removed), chafa and mcat; text: ada's half-blocks, viu's, and chafa's symbols.
  GIFs: `demo.gif` (the repository's `demo/demo.gif`, 1000×600, 851 frames), `photo.gif` and `photo-12mp.gif`
  (`magick photo.jpg -auto-orient photo.gif`, the same from `photo-12mp.jpg`) and `photo-12mp-i.gif` (the same with
  `-interlace GIF`, the frame ada holds whole). Each is its first frame: icat runs with `--loop 0`, chafa with
  `--animate off` and viu with `-s`, without which chafa and viu play it to the pipe for good. mcat plays a GIF as a
  video with no way to stop, so it has no GIF cells; chafa 1.18.3 draws nothing for the 12 MP GIFs (a blank
  10×20 px image, 42 bytes of symbols), flagged and not ranked. leaf shows no images and isn't run;
  `doctables.py` gives it a row of `–` with the reason.
- `B2P_ONLY="ada rich"` with `B2P_OUT=<dir>` reruns some tools into another directory, and
  `B2P_DIRS="b2p <dir>"` merges it over the full run in `doctables.py`; `B2I_ONLY`, `B2I_OUT` and `B2I_DIRS` the
  same for images, `B2A_ONLY` and `B2A_OUT` for print. `merge.py OUT IN...` merges such directories into one, a
  later one replacing an earlier one's tools, so `doctables.py` reads it as a full run. With `ADA_REF` set, all
  three run it as `adaref` beside ada, in the same `hyperfine` call.
- `runcmp.py OLD.jsonl NEW.jsonl` lines up every ranked interactive cell of two runs, with how far the other
  viewers moved: when they all moved, so did the machine. Each job works on its own copy of its document, in `jobs/` beside the spec.

Memory is defragmented before measuring when less than 8 GiB is free (`MemFree`; `B2_DROP_BELOW_GB` sets another
threshold), as oxasm's and sift's benchmarks do: `b2 run` and `b2a.zsh` check once at their start, `b2 flood`
before each process. When free memory is short or fragmented, transparent huge pages fall back to 4 KiB pages and
a viewer's heap faults more. They run `sudo -n /usr/local/sbin/oxasm-drop-caches`, which drops the page cache and
compacts memory; oxasm's `xtask/scripts/oxasm-drop-caches` says how to install it and its password-free sudoers
rule. `B2_DROP_CACHES` names another script, or `off` skips it. Runs and floods record the viewer's
`anon_huge_kib` (`AnonHugePages`): how much of its heap got huge pages. `full.zsh` and `rerun.zsh` also drop it
once after copying ada in, whatever is free (BEN-001): a binary written seconds before maps more of its code than
one read back from disk (fault-around and large folios over its cached pages), and only ada's is copied, so the drop
puts every viewer's binary on the same footing, read back.

`b2 floor [SAMPLES] [OUT.json]` measures the harness's own key → pty → timestamp path against the tty's echo,
with no program on the slave. Run it under `taskset` on a lane's cores, alone and beside a run, to see what a
difference has to exceed. `b2 probe CWD KEY... -- CMD...` dumps the emulated screen after each key.

### Holding the cores ready

B2 times one key at a time after the screen held still, so between keys an idle core drops to its floor clock and
into deep idle (C3 exits in 350 µs, against a key's 0.1–0.4 ms): without help, a cell moves with how busy the rest
of the machine is (two busy lanes read 1.24× four) and with the CCD's ramp. `b2-bench-profile on CPUS PID` holds
the listed cores at EPP `performance` with no idle state deeper than C1, and restores them when PID exits; with
it, two busy lanes read as four (median 1.001) and CCD1 as CCD0, at 27–28 °C (ada-optimization, experiment 28).
Since BEN-004 it also raises the cores' `scaling_min_freq` to `scaling_max_freq`: EPP alone left them falling to
the 2.0 GHz floor between keys, and a key ended before the clock had ramped (1.8–2.1 GHz while taking one key at a
time, against 5.19). It runs as root through a password-free sudoers rule (its header has the install lines).
`full.zsh`, `rerun.zsh` and `stress.zsh` hold it for their cores unless `B2_PROFILE=off`, and write the profile's
id to `profile.txt` (`on` before BEN-004, `on+clock` since, or `off`): records made under different profiles don't
mix, and `rerun.zsh` refuses a REF made another way (no `profile.txt`: off). An installed helper older than this
directory's writes no id, and the scripts stop: reinstall it.

### A viewer's CPU

The lanes read it from the viewer's CPU clock (`clock_getcpuclockid`), so a thread that has ended is in it. Before
BEN-028 (2026-12-27) it was the sum over the live threads, and a viewer that works on one-shot threads read low. `full.zsh`
and `rerun.zsh` write `cpu.txt` (`process`); a record set without it is from before, its CPU cells don't compare with
later ones, and `rerun.zsh` refuses it as REF unless `B2_AB_ONLY`. `b2 flood` still reads each thread by itself.

### ada-only rerun

```zsh
ADA=<new build> ADA_REF=<the build REF measured> zsh bench/b2/rerun.zsh REF OUT
```

Reruns ada's cells (the lanes, print, the previewer files and images) beside the ada that REF measured, both built
fresh from `git archive`, without rerunning the other viewers. REF is a full record set (`b2/all.jsonl`, its lane
specs, `b2a/`, `b2p/`, `b2i/`; `full.zsh` writes one, `merge.py` builds one from a run and its reruns), and OUT
becomes one, the next rerun's REF; a REF of the older four-lane layout is refused unless `B2_AB_ONLY`. ada's jobs
are split into one-run jobs, one per round. With the profile, ada's S, M and L jobs and `adaref`'s at once on
CCD0's two lanes, swapping lanes each round, then the XL pairs in turn on the first lane alone, the order flipping
each round, for 6 rounds (4 for XL): an even count, so each build has each side equally often (BEN-002). After them
come the `ready` starts (5 a job a round) and the typed keys (once a job a round), the builds in turn. Five rounds of
that took 15 minutes. With `B2_PROFILE=off`, the two take turns on ada's lanes, 5 rounds (3 for XL; 24 minutes).
Print, the previewer files and images run both in one `hyperfine` call.

`abcmp.py` writes `OUT/compare.md`: each cell's new/old, the A/B, taken from the rounds' paired ratios and
balanced over the sides (the mean of each side's mean log ratio), and the reference build's old/REF, the
machine's drift since REF. A part or measure whose drift is beyond ±3% (`OUT/keep.txt`) keeps REF's ada cells in
the merge, since the other viewers' cells no longer compare with ada's new ones: usually peak RSS (the binary
file's page-cache state), and without the profile the interactive cells too (two busy lanes against a full run's
four: idle clocks). `B2_MERGE_ONLY=1` redoes only the merge, `compare.md` and `doctables.md`. `B2_AB_ONLY=1` runs
the A/B and writes `compare.md` with no merge and no `doctables.md`, so it takes a REF made with or without the
profile, or with CPU counted the old way; old/REF then compares across the two and isn't drift.

### Flood: scrolling at full speed

`b2 flood` sends scroll keys one per write at a fixed rate, or as fast as the pty takes them (`RATE` 0, which
viewers on crossterm's default event source stall on; ada's fix is in the vault note `ada-optimization`, O-021). It prints one JSON line: frames a
second, keys per frame, bytes and `write` calls per frame, CPU per frame and per thread, and key-to-frame latency.
Frames are counted by ratatui's per-draw cursor hide, so those columns mean something only for ratatui viewers.

A flood run by hand doesn't take the profile, and at low rates the cores idle between keys: at 1,000 keys a second
ada's cores stayed ~8% busy and a run swung ±40%. Hold the cores ready as `stress.zsh` does, and for an A/B of two
builds use `stress.zsh`, which floods both at once at 20,000 keys a second.

```zsh
cd $B2_ROOT/corpus
sudo -n /usr/local/sbin/b2-bench-profile on 0,2,4,6,8,10 $$   # until this shell exits, or `b2-bench-profile off`
for r in 30 1000 5000 20000; do   # RATE SECS DOWN UP N: N x DOWN, then N x UP, repeating
  taskset -c 8,10 $B2 flood . $r 2 j k 300 -- taskset -c 0,2,4,6 $ADA l.md
  taskset -c 8,10 $B2 flood . $r 2 '\e[6~' '\e[5~' 20 -- taskset -c 0,2,4,6 $ADA l.md
done
```

## Files

| File | Purpose |
|---|---|
| `src/` (`b2`) | pty driver: a reader thread timestamps output and answers terminal queries in order; afterwards, vt100 replays each run to find when the screen showed what |
| `src/echo.rs` | `b2 echo`: a viewer that only answers keys, the typed keys' floor |
| `src/flood.rs` | `b2 flood`: keys at a fixed rate, frames, CPU per thread and latency per key |
| `mkspec.py` | jobs: viewers, their keys, documents and sentinels |
| `lanes.py` | splits the jobs over CCD0's two lanes, the XL jobs into a third spec run after them; the `ready` and `typed` jobs into two more |
| `report.py`, `rank.py` | tables, and where ada isn't first |
| `doctables.py` | the vault notes' B2 tables in their layout: × columns, the best value per column bold, ranks, the cold resize |
| `plot.py`, `plots/b2.gnuplot` | the charts' data, which the site draws (`site/perf.py`): `plots/interactive.dat`, `print.dat` (also gnuplot's `interactive.png` and `print.png`, which the README no longer shows and nothing redraws), `previewer.dat`, `images.dat` and `mermaid.dat` (the site only; `mermaid.dat` is `compare`'s, from the record set, stamped; `B2P_DIRS` and `B2I_DIRS` merge reruns as for `doctables.py`, and a second argument stamps `previewer.dat` when some files were rerun at another commit: `plot.py 137570c "137570c, logs e9ec3b7"`) |
| `b2a.zsh`, `b2a_report.py` | print mode with hyperfine 2 (wall, CPU, peak RSS, instructions) |
| `b2p.zsh` | the previewer files (code, logs, huge files) printed whole and under a preview's budget |
| `b2i.zsh` | image previews against kitten icat, chafa, viu and mcat |
| `../diagrams/compare` | mermaid diagrams, parse and draw in process, against mermaid-text 0.57 (md-tui) and mmdflux 2.6 (leaf): the probe set per diagram, and the site's sums per kind (`--dat`) |
| `runcmp.py` | two runs' interactive cells side by side, for regressions |
| `capped.zsh` | the 2-minute cap: each command probed once under `timeout`, a killed one noted in `killed.txt` |
| `timeouts.py` | the cells that always hit their cap, skipped while the tool is still that version |
| `full.zsh` | the whole run into one record set, the bench cores held ready |
| `rerun.zsh`, `abcmp.py`, `merge.py` | ada's cells rerun beside the build the last run measured, compared, and merged over that run's records |
| `stress.zsh` | two ada builds A/B'd under steady load, at once on matched cores: `b2 flood` at 20,000 keys a second and `examples/bench.rs`; for regression checks |
| `b2-bench-profile` | root helper: EPP `performance` and no deep idle on the bench cores for a run, restored after |
| `pick.py` | picking search terms |
| `printcmp.zsh`, `sgrcmp.py` | print mode, two builds compared by what each character shows (SGR interpreted, blanks by background), over the vault and the corpus at four widths |
| `termcmp.zsh`, `relay.py` | two builds live in tmux, kitty or alacritty through one key script, compared screen by screen (`sgrcmp.py --screen`, or pixels for alacritty); `relay.py` feeds keys to ada inside alacritty |
