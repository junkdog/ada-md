"""The B2 tables of the vault notes, in their layout: feature-matrix-comparison's Performance (B2) tables, with
the × columns (each viewer's value divided by ada's), and ada-optimization's Where ada stands, with ranks.

    python3 -I bench/b2/doctables.py [fm|stands|prev|images|all]

Reads $B2_ROOT/b2/all.jsonl and, for print mode, $B2_ROOT/b2a/*.json and bytes.txt; the previewer files and the
images from $B2_ROOT/b2p/ and $B2_ROOT/b2i/ (b2p.zsh, b2i.zsh), when they exist. Resize is the first (cold)
resize of each run, unlike report.py's median over all ten. The best value of each column is bold. Cells that the
scripted runs can't measure (md-tui on XL, mdfried's XL search) come out empty; the notes fill them from separate
runs, with a footnote."""
import json, math, os, sys, statistics as st
from collections import defaultdict
sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))  # -I leaves the script's directory out
import timeouts

S = os.environ.get("B2_ROOT") or os.path.join(os.path.dirname(os.path.abspath(__file__)), "root")
V = ["ada", "treemd", "treemd-head", "leaf", "mdfried", "mdtui", "glow", "basalt", "ekphos", "emeraldian"]
NAME = {"ada": "**ada**", "treemd": "treemd 0.9.1", "treemd-head": "treemd HEAD", "leaf": "leaf", "mdfried": "mdfried",
        "mdtui": "md-tui", "glow": "glow", "basalt": "basalt", "ekphos": "ekphos", "emeraldian": "emeraldian"}
DOCS = ["s", "m", "l", "xl"]
runs = defaultdict(list)
for line in open(f"{S}/b2/all.jsonl"):
    r = json.loads(line)
    v, d = r["name"].rsplit("-", 1)
    runs[(v, d)].append(r)


# BEN-003 (2026-11-03): b2 records three times for first paint, end, search and reload: the end of the pty's burst
# (first_ms, *_shown, what the tables rank on), the first finished update that shows the needle (first_chunk_ms,
# *_shown_chunk) and when the screen's text stays as the span ends (first_frame_ms, *_frame). B2_RANK=frame ranks on
# the last, and only when every record has it, so a merge of new reruns into older records stays on one rule. Not the
# default: ada's second frame (its git gutter) changes the text too, and a viewer's ticking status line (mdfried's
# page count) holds "text final" back for a second.
FRAME = os.environ.get("B2_RANK") == "frame" and bool(runs) and all("first_frame_ms" in r for rs in runs.values() for r in rs if "first_ms" in r)
FIRST, SHOWN = ("first_frame_ms", "frame") if FRAME else ("first_ms", "shown")


def num(x): return isinstance(x, (int, float)) and not isinstance(x, bool)


def med(xs):
    xs = [x for x in xs if num(x)]
    return st.median(xs) if xs else None


def pr(r, kind, key, only_changed=False, all_shown=False):
    vals = r.get(f"{kind}_{key}") or []
    if only_changed:
        vals = [v for v, c in zip(vals, r.get(f"{kind}_changed") or []) if c]
    if all_shown and any(x is None for x in vals):
        return None  # a miss disqualifies the run
    return med(vals)


def cold(r, key):
    ch = r.get("resize_changed") or []
    vals = r.get(f"resize_{key}") or []
    return vals[0] if ch and ch[0] and vals else None


# facet -> (per-run value, unit); the per-cell value is the median across runs
F = {
    "first": lambda r: r.get(FIRST), "settled": lambda r: r.get("settle_ms"),
    "startup CPU": lambda r: r.get("paint_cpu_ms"),
    "rss": lambda r: (r.get("hwm_kib") or 0) / 1024 or None, "rss paint": lambda r: (r.get("hwm_paint_kib") or 0) / 1024 or None,
    "idle CPU": lambda r: r.get("idle_cpu_ms"), "wakeups": lambda r: r.get("idle_ctxsw_s"),
    "line": lambda r: pr(r, "line", "done", True), "line CPU": lambda r: pr(r, "line", "cpu", True),
    "page": lambda r: pr(r, "page", "done", True), "page CPU": lambda r: pr(r, "page", "cpu", True),
    "page bytes": lambda r: pr(r, "page", "bytes", True),
    "end": lambda r: pr(r, "end", SHOWN, all_shown=True), "end CPU": lambda r: pr(r, "end", "cpu"),
    "search": lambda r: pr(r, "search", SHOWN, all_shown=True), "search CPU": lambda r: pr(r, "search", "cpu"),
    "resize": lambda r: cold(r, "done"), "resize CPU": lambda r: cold(r, "cpu"),
    "reload": lambda r: pr(r, "reload", SHOWN, all_shown=True), "reload CPU": lambda r: pr(r, "reload", "cpu"),
    "lag": lambda r: r.get("burst_lag_ms"), "burst CPU": lambda r: r.get("burst_cpu_ms"),
    "session CPU": lambda r: r.get("total_cpu_ms"), "session wall": lambda r: r.get("total_wall_ms"),
    # BEN-026: keys at 30 a second on cores left to sleep, and when the end can be shown; records of their own
    "typed line": lambda r: pr(r, "typed_line", "done", True), "typed line CPU": lambda r: pr(r, "typed_line", "cpu", True),
    "typed page": lambda r: pr(r, "typed_page", "done", True), "typed page CPU": lambda r: pr(r, "typed_page", "cpu", True),
    "ready": lambda r: r.get("ready_ms"), "ready CPU": lambda r: r.get("ready_cpu_ms"),
}


def excluded(v, d, facet):
    if d == "xl" and (v.startswith("treemd") or v == "mdtui"):
        return True  # treemd shows only the first `#` section of XL; md-tui never painted it
    if v == "glow" and facet.split()[0] in ("search", "resize"):
        return True  # glow has no search, and its screen goes blank after a resize
    return False


def val(v, d, facet):
    if excluded(v, d, facet):
        return None
    if facet in ("end CPU", "search CPU", "reload CPU", "ready CPU") and val(v, d, facet.split()[0]) is None:
        return None  # the sentinel never showed: the CPU measures something else
    return med([F[facet](r) for r in runs.get((v, d), [])])


def fmt(x, sig=3):
    """Three significant digits, thousands separated; no exponent."""
    if x is None:
        return ""
    if x == 0:
        return "0"
    if abs(x) >= 10 ** (sig - 1):
        return f"{x:,.0f}"
    return f"{x:.{sig - 1 - math.floor(math.log10(abs(x)))}f}"


def table(header, rows):
    return "\n".join(["| " + " | ".join(header) + " |", "|" + "---|" * len(header)]
                     + ["| " + " | ".join(r) + " |" for r in rows])


def matrix(columns, viewers=V, times=True, bold=True):
    """columns: [(header, doc, facet, scale)]. One row per viewer; a × column after each value column when `times`,
    the viewer's value over ada's. The best value in each column is bold."""
    cells = {(v, i): (lambda x: x * c[3] if x is not None else None)(val(v, c[1], c[2]))
             for v in viewers for i, c in enumerate(columns)}
    best = {i: min([x for (v, j), x in cells.items() if j == i and x is not None], default=None)
            for i in range(len(columns))}
    rows = []
    for v in viewers:
        row = [NAME[v]]
        for i, c in enumerate(columns):
            x = cells[(v, i)]
            s = fmt(x)
            row.append(f"**{s}**" if bold and x is not None and x == best[i] else s)
            if times:
                a = cells[("ada", i)]
                row.append("" if v == "ada" or x is None or not a else fmt(x / a))
        rows.append(row)
    header = ["Viewer"] + [h for c in columns for h in ([c[0], f"{c[0]} ×"] if times else [c[0]])]
    return table(header, rows)


def fm():
    U = lambda d: d.upper()
    print("#### Startup (ms)\n")
    print(matrix([(f"{k} {U(d)}", d, f, 1) for k, f in (("First", "first"), ("Settled", "settled"),
                                                         ("CPU", "startup CPU")) for d in DOCS]))
    print("\n#### Memory and idle\n")
    cols = [(f"RSS {U(d)}", d, "rss", 1) for d in DOCS]
    cols += [c for d in ("l", "xl") for c in ((f"Idle CPU {U(d)}", d, "idle CPU", 1), (f"Wakeups {U(d)}", d, "wakeups", 1))]
    print(matrix(cols, times=False))
    print("\nPeak RSS at first paint (MiB):\n")
    print(matrix([(f"RSS {U(d)}", d, "rss paint", 1) for d in DOCS], times=False))
    for d in DOCS:
        print(f"\n#### Interaction {U(d)} (ms)\n")
        cols = [(h, d, f, 1) for k in ("line", "page", "end", "search", "resize", "reload")
                for h, f in ((k.capitalize(), k), (f"{k.capitalize()} CPU", f"{k} CPU"))]
        print(matrix(cols, viewers=[v for v in V if not excluded(v, d, "line")]))
    print("\n#### Held page-down (ms)\n")
    print(matrix([(f"Lag {U(d)}", d, "lag", 1) for d in DOCS], times=False, bold=False))
    print()
    print(matrix([(f"CPU {U(d)}", d, "burst CPU", 1) for d in DOCS]))
    typed_and_ready()
    print("\n#### Terminal bandwidth and whole-session CPU\n")
    rows = []
    for v in V:
        row = [NAME[v]] + [fmt((val(v, d, "page bytes") or 0) / 1000 or None) for d in ("s", "l")]
        for d in ("l", "xl"):
            c, w = val(v, d, "session CPU"), val(v, d, "session wall")
            row += ["", "", ""] if c is None or w is None else [fmt(c / 1000), fmt(w / 1000), fmt(100 * c / w)]
        rows.append(row)
    print(table(["Viewer", "Page S (KB)", "Page L (KB)", "Session L CPU (s)", "Session L wall (s)", "Session L CPU %",
                 "Session XL CPU (s)", "Session XL wall (s)", "Session XL CPU %"], rows))
    printmode()


def typed_and_ready():
    """BEN-026's cells, for records that have them (since 2026-12-21)."""
    if val("ada", "m", "typed line") is not None:
        print("\n#### Keys at 30 a second, the viewer's cores left to sleep between them (ms)\n")
        cols = [(f"{h} {d.upper()}", d, f, 1) for d in ("m", "xl") for k in ("line", "page")
                for h, f in ((k.capitalize(), f"typed {k}"), (f"{k.capitalize()} CPU", f"typed {k} CPU"))]
        print(matrix(cols))
        f = [fmt(med([F[x](r) for r in runs.get(("floor", "m"), [])])) for x in ("typed line", "typed line CPU")]
        if all(f):
            print(f"\nThe floor, a program that only answers each key with 100 bytes (`b2 echo`): {f[0]} ms, {f[1]} of CPU.")
    if val("ada", "xl", "ready") is not None:
        print("\n#### Ready: from the launch to the document's end on the screen, asked for at first paint (ms)\n")
        print(matrix([(f"{h} {d.upper()}", d, f, 1) for h, f in (("Ready", "ready"), ("CPU", "ready CPU"))
                      for d in ("l", "xl")]))


def killed(x):
    """{(input, mode, name)} from a record set's killed.txt (capped.zsh): the commands that didn't finish within its
    cap, left out of the timed calls."""
    path = f"{S}/{x}/killed.txt"
    return {tuple(line.split()) for line in open(path) if line.strip()} if os.path.exists(path) else set()


def cap_of(dirs, default=None):
    """The cap a record set's commands ran under (cap.txt, capped.zsh; the last dir that has one), else default."""
    caps = [int(open(p).read()) for x in dirs if os.path.exists(p := f"{S}/{x}/cap.txt")]
    return caps[-1] if caps else default


KILLED = dict(n=0, killed=True, wall=None, cpu=None, rss=None, ins=None, out=None)


def b2a():
    """{(doc, name): medians} of print mode; a command killed at the cap (killed.txt) has killed=True and no numbers."""
    nbytes, res = {}, {}
    for line in open(f"{S}/b2a/bytes.txt"):
        d, n, b = line.split()
        nbytes[(d, n)] = int(b.split("=")[1])
    for d, _, n in killed("b2a"):
        res[(d, n)] = dict(KILLED)
    for d in DOCS:
        for r in json.load(open(f"{S}/b2a/{d}.json"))["results"]:
            m = r["measurements"]
            g = lambda k: st.median(x[k]["value"] for x in m)
            rss = g("memory_peak_resident") / 2**20
            if os.path.exists(own := f"{S}/b2a/{d}.rss.{r['name']}.json"):  # see loader()
                rss = hyperfine(own)[r["name"]]["rss"]
            res[(d, r["name"])] = dict(n=len(m), killed=False, wall=g("time_wall_clock") * 1e3, cpu=g("time_cpu") * 1e3,
                                       rss=rss, ins=g("instructions") / 1e6,
                                       out=nbytes[(d, r["name"])] / 1000 if (d, r["name"]) in nbytes else None)
    return res


PRINTERS = ["ada", "mdcat", "leaf", "rich", "mcat", "glow", "bat", "lowdown"]
FLOORS = ("lowdown", "bat")  # lowdown doesn't highlight, bat doesn't render: never bold, never ranked against


def printmode():
    res = b2a()
    cap = cap_of(["b2a"])
    printers = [n for n in PRINTERS if (DOCS[0], n) in res]
    hl = [n for n in printers if n not in FLOORS]
    print("\n#### Print to a pipe (ms)\n")
    rows = []
    for n in printers:
        row = [n]
        for d in DOCS:
            for k in ("wall", "cpu"):
                r = res.get((d, n), KILLED)
                x, a = r[k], res[(d, "ada")][k]
                if r["killed"]:
                    row += [f"> {cap} s", ""]
                    continue
                s = fmt(x)
                lo = min((y for m in hl if (y := res.get((d, m), KILLED)[k]) is not None), default=None)
                row += [f"**{s}**" if n in hl and x == lo else s, "" if n == "ada" else fmt(x / a)]
        rows.append(row)
    print(table(["Viewer"] + [h for d in DOCS for k in ("Wall", "CPU") for h in (f"{k} {d.upper()}", f"{k} {d.upper()} ×")], rows))
    print("\nPeak RSS (MiB), output (KB), instructions (M):\n")
    rows = []
    for n in printers:
        row = [n]
        for k in ("rss", "out", "ins"):
            for d in DOCS:
                x = res.get((d, n), KILLED)[k]
                s = "" if x is None else fmt(x)
                lo = min((y for m in hl if (y := res.get((d, m), KILLED)[k]) is not None), default=None)
                row.append(f"**{s}**" if n in hl and x is not None and x == lo else s)
        rows.append(row)
    print(table(["Viewer"] + [f"{h} {d.upper()}" for h in ("RSS", "Output", "Instructions") for d in DOCS], rows))
    print("\nruns:", {f"{d}/{n}": r["n"] for (d, n), r in res.items() if n == "ada"})


# ada-optimization's Where ada stands: (label, wall facet, CPU facet); held page-down is ranked on CPU
STANDS = [("first paint", "first", "startup CPU"), ("line scroll", "line", "line CPU"), ("page scroll", "page", "page CPU"),
          ("jump to end", "end", "end CPU"), ("search", "search", "search CPU"), ("resize, cold", "resize", "resize CPU"),
          ("live reload", "reload", "reload CPU"), ("held page-down", "lag", "burst CPU")]
# every ranked cell: 21 facets (settled and bytes per page too) × 4 documents
RANKED = ["first", "settled", "startup CPU", "rss", "idle CPU", "wakeups", "line", "line CPU", "page", "page CPU",
          "page bytes", "end", "end CPU", "search", "search CPU", "resize", "resize CPU", "reload", "reload CPU",
          "lag", "burst CPU"]
# measured since BEN-026 on some documents only, and not in the count of cells ada is first in
ALONE = ["typed line", "typed line CPU", "typed page", "typed page CPU", "ready", "ready CPU"]


def rank(d, facet):
    vals = {v: x for v in V if (x := val(v, d, facet)) is not None}
    a = vals.get("ada")
    if a is None:
        return None, []
    better = sorted((x, v) for v, x in vals.items() if v != "ada" and x < a)
    return 1 + len(better), better


def stands():
    rows = []
    for label, wf, cf in STANDS:
        for d in DOCS:
            others = {v: (val(v, d, wf), val(v, d, cf)) for v in V if v != "ada"}
            key = 1 if wf == "lag" else 0
            near = min((v for v in others if others[v][key] is not None), key=lambda v: others[v][key])
            aw, ac = val("ada", d, wf), val("ada", d, cf)
            nw, nc = others[near]
            rows.append([label, d.upper(), fmt(aw), fmt(ac), str(rank(d, wf)[0]), str(rank(d, cf)[0]), NAME[near],
                         fmt(nw), fmt(nc), "–" if wf == "lag" or not aw else fmt(nw / aw), fmt(nc / ac)])
    print("#### Time per action\n")
    print(table(["facet", "doc", "ada ms", "ada CPU ms", "wall rank", "CPU rank", "nearest other", "its ms",
                 "its CPU ms", "ada × wall", "ada × CPU"], rows))
    rows = []
    for label, f, scale in (("peak RSS (MiB)", "rss", 1), ("idle CPU (ms in 5 s)", "idle CPU", 1),
                            ("idle wakeups (a second)", "wakeups", 1), ("bytes per page (KB)", "page bytes", 1e-3)):
        for d in DOCS:
            others = {v: x for v in V if v != "ada" and (x := val(v, d, f)) is not None}
            near = min(others, key=others.get)
            rows.append([label, d.upper(), fmt(val("ada", d, f) * scale), str(rank(d, f)[0]), NAME[near],
                         fmt(others[near] * scale)])
    print("\n#### Resources\n")
    print(table(["measure", "doc", "ada", "rank", "nearest other", "its value"], rows))
    res = b2a()
    rows = []
    for d in DOCS:
        # the printers that render and highlight; one killed at the cap is behind ada, and no nearest other
        hl = [n for n in PRINTERS if n not in FLOORS and (d, n) in res and not res[(d, n)]["killed"]]
        a = res[(d, "ada")]
        near = min((n for n in hl if n != "ada"), key=lambda n: res[(d, n)]["wall"])
        o = res[(d, near)]
        rows.append([d.upper(), fmt(a["wall"]), fmt(a["cpu"]), str(1 + sum(res[(d, n)]["wall"] < a["wall"] for n in hl)),
                     fmt(a["rss"]), str(1 + sum(res[(d, n)]["rss"] < a["rss"] for n in hl)), near, fmt(o["wall"]),
                     fmt(o["cpu"]), fmt(o["rss"])])
    print("\n#### Print to a pipe\n")
    print(table(["doc", "ada ms", "ada CPU ms", "wall rank", "ada MiB", "RSS rank", "nearest other", "its ms",
                 "its CPU ms", "its MiB"], rows))
    print("\n#### Not first\n")
    first = total = 0
    for f in RANKED:
        for d in DOCS:
            k, better = rank(d, f)
            if k is None:
                continue
            total += 1
            first += k == 1
            if k != 1:
                print(f"- {f} {d.upper()}: rank {k}; " + ", ".join(f"{NAME[v]} {fmt(x)}" for x, v in better)
                      + f" against ada's {fmt(val('ada', d, f))}")
    print(f"\nada first in {first} of {total}")


def hyperfine(path):
    """{name: medians} from one hyperfine JSON. A command with any failed run (killed by b2p.zsh's cap) gets
    killed=True and no numbers: its successful runs, if any, aren't comparable."""
    out = {}
    for r in json.load(open(path))["results"]:
        m = r["measurements"]
        g = lambda k: st.median(x[k]["value"] for x in m)
        if any(x.get("exit_code", 0) != 0 for x in m):
            out[r["name"]] = dict(n=len(m), killed=True)
            continue
        out[r["name"]] = dict(n=len(m), killed=False, wall=g("time_wall_clock") * 1e3, cpu=g("time_cpu") * 1e3,
                              rss=g("memory_peak_resident") / 2**20, ins=g("instructions") / 1e6)
    return out


def bytes_of(path):
    """{(input, mode, name): KB} from b2p's or b2i's bytes.txt; None where the run was killed."""
    out = {}
    for line in open(path):
        f, mode, n, *kv = line.split()
        kv = dict(x.split("=") for x in kv)
        out[(f, mode, n)] = None if kv.get("rc", "0") != "0" else int(kv["bytes"]) / 1000
    return out


def grid(title, inputs, modes, names, load, floors=(), cap=None, flags=None, mode_flags=None, borrow=None,
         absent=None):
    """One time table (wall, CPU and × per input) and one resource table (RSS, output) per mode. load(input, mode)
    gives {name: medians}; bytes come from load.bytes. The best value of a column is bold, floors excepted.
    flags {(input, name): why} mark cells that aren't ranked (†), in every mode; mode_flags {mode: {(input, name):
    why}} in that mode only. borrow {mode: (other mode, names, why)} shows those tools' cells from the other mode,
    flagged with why (leaf has no preview budget: its preview is its whole print). absent {name: why} adds a row of
    – for a tool that can't do the job at all, with why as its footnote."""
    base = dict(flags or {})
    for mode, label in modes:
        res = {f: load(f, mode) for f in inputs}
        flags_m = base | (mode_flags or {}).get(mode, {})
        if borrow and mode in borrow:
            other, lent, why = borrow[mode]
            for f in inputs:
                got = load(f, other)
                for n in lent:
                    if n in got:
                        res[f][n] = got[n]
                        flags_m[(f, n)] = flags_m.get((f, n), why)
                        if (f, other, n) in load.bytes:
                            load.bytes[(f, mode, n)] = load.bytes[(f, other, n)]
        ns = [n for n in names if any(n in res[f] for f in inputs)]
        flags = flags_m
        cell = lambda f, n, k: None if n not in res[f] or res[f][n]["killed"] else res[f][n][k]
        rows = []
        for n in ns:
            row = [n]
            for f in inputs:
                for k in ("wall", "cpu"):
                    x, a = cell(f, n, k), cell(f, "ada", k)
                    best = min((y for m in ns if m not in floors and (f, m) not in (flags or {})
                                and (y := cell(f, m, k)) is not None), default=None)
                    if n not in res[f]:
                        row += ["", ""]
                        continue
                    s = f"> {cap} s" if res[f][n]["killed"] else fmt(x)
                    if (f, n) in (flags or {}):
                        row += [s + " †", ""]  # its output isn't the same file shown: not ranked
                        continue
                    row += [f"**{s}**" if n not in floors and x is not None and x == best else s,
                            "" if n == "ada" or x is None or not a else fmt(x / a)]
            rows.append(row)
        rows += [[n + " †"] + ["–"] * (4 * len(inputs)) for n in (absent or {})]
        print(f"\n#### {title}, {label} (ms)\n")
        print(table(["Tool"] + [h for f in inputs for k in ("Wall", "CPU") for h in (f"{k} {f}", f"{k} {f} ×")], rows))
        rows = []
        for n in ns:
            row = [n]
            for k in ("rss", "out"):
                for f in inputs:
                    x = load.bytes.get((f, mode, n)) if k == "out" else cell(f, n, k)
                    best = min((y for m in ns if m not in floors and (f, m) not in (flags or {})
                                and (y := (load.bytes.get((f, mode, m)) if k == "out"
                                else cell(f, m, k))) is not None), default=None)
                    ranked = n not in floors and (f, n) not in (flags or {})
                    row.append("" if x is None else f"**{fmt(x)}**" if ranked and x == best else fmt(x))
            rows.append(row)
        rows += [[n + " †"] + ["–"] * (2 * len(inputs)) for n in (absent or {})]
        print(f"\n{title}, {label}: peak RSS (MiB) and output (KB):\n")
        print(table(["Tool"] + [f"{h} {f}" for h in ("RSS", "Output") for f in inputs], rows))
        for (f, n), why in ((k, v) for k, v in (flags or {}).items() if k[1] in ns):
            print(f"\n† {n} on {f}: {why}")
        for n, why in (absent or {}).items():
            print(f"\n† {n}: {why}")
        print("\nruns:", {f: {n: r["n"] for n, r in res[f].items()} for f in inputs})


PREV_FILES = ["code-s.py", "code-m.clj", "code-l.rs", "log.log", "huge.json", "huge.log"]
IMAGES = ["fit.png", "diagram.png", "photo-12mp.png", "photo.jpg", "photo-12mp.jpg", "photo-24mp.jpg",
          "demo.gif", "photo.gif", "photo-12mp.gif", "photo-12mp-i.gif"]
# chafa 1.18.3 on a 12 MP GIF: a blank 10×20 px image, or 42 bytes of symbols; not ranked
CHAFA_GIF = "it draws nothing: a blank 10×20 px image in kitty, 42 bytes of symbols"
IMAGE_FLAGS = {(f, n): CHAFA_GIF for f in ("photo-12mp.gif", "photo-12mp-i.gif") for n in ("chafa", "chafa-vhalf")}


def loader(d):
    """Records from $B2_ROOT/<dir> for each dir in $<D>_DIRS (default: d), a later one replacing an earlier one's
    tools: a rerun of some tools (B2P_ONLY, B2P_OUT) merges into the full run. Peak RSS comes from each command's
    own short call (*.rss.NAME.json) where there is one. A cell timeouts.py lists, with no record, shows as killed."""
    dirs = os.environ.get(f"{d.upper()}_DIRS", d).split()

    def load(f, mode):
        out = {}
        for x in dirs:
            if os.path.exists(path := f"{S}/{x}/{f}.{mode}.json"):
                for n, r in hyperfine(path).items():
                    rss = f"{S}/{x}/{f}.{mode}.rss.{n}.json"
                    if not r["killed"] and os.path.exists(rss):
                        own = hyperfine(rss).get(n)
                        r["rss"] = own["rss"] if own and not own["killed"] else r["rss"]
                    out[n] = r
        for c in sorted(timeouts.listed(d)):  # skipped by b2p.zsh because it always hits the cap: "> cap" as when killed
            cf, cm, n = c.split()
            if (cf, cm) == (f, mode):
                out.setdefault(n, dict(n=0, killed=True))
        for x in dirs:  # probed and killed at the cap (capped.zsh): never timed
            for cf, cm, n in killed(x):
                if (cf, cm) == (f, mode):
                    out.setdefault(n, dict(n=0, killed=True))
        return out
    load.cap = cap_of(dirs)
    load.bytes = {}
    for x in dirs:
        if os.path.exists(path := f"{S}/{x}/bytes.txt"):
            load.bytes.update(bytes_of(path))
    return load


def previewer():
    """b2p.zsh: code, a log and huge files, whole and under a preview's budget. mcat has no budget, and leaf has
    none either: its preview row is its whole print, as its documented fzf preview runs it (not ranked)."""
    fence = "it wraps the file in a markdown code fence, which a fence inside the file closes; the rest shows as markdown"
    plain = "Pygments has no lexer for .log, so rich prints it without color"
    leaf_md = "syntect's bundled set has no syntax for .log, so leaf renders the log as markdown"
    no_budget = "leaf has no budget: its fzf preview prints the whole file (the whole-file cells)"
    grid("Previewer files", PREV_FILES, [("whole", "whole file"), ("preview", "preview budget")],
         ["ada", "bat", "rich", "mcat", "leaf"], (load := loader("b2p")),
         cap=load.cap or int(os.environ.get("B2P_CAP", 60)),
         flags={("code-l.rs", "mcat"): fence, ("log.log", "rich"): plain, ("huge.log", "rich"): plain,
                ("log.log", "leaf"): leaf_md, ("huge.log", "leaf"): leaf_md},
         borrow={"preview": ("whole", ["leaf"], no_budget)})


def images():
    """b2i.zsh: 100×50-cell previews of each image, kitty graphics and text; a GIF's first frame."""
    grid("Images", IMAGES, [("kitty", "kitty graphics"), ("text", "half-blocks and symbols")],
         ["ada", "icat", "icat-shm", "chafa", "mcat", "viu", "chafa-vhalf"], (load := loader("b2i")), cap=load.cap,
         flags=IMAGE_FLAGS, absent={"leaf": "no images: given one, `leaf --inline` stops with \"stream did not "
                                            "contain valid UTF-8\", and a note's images show as their alt text"})
    print("\nGIFs: the first frame, the others told to stop there (icat --loop 0, chafa --animate off, viu -s); "
          "mcat plays a GIF as a video with no way to stop at a frame, so it has no GIF cells.")


if __name__ == "__main__":
    sec = sys.argv[1] if len(sys.argv) > 1 else "all"
    if sec in ("fm", "all"):
        fm()
    if sec in ("stands", "all"):
        print()
        stands()
    if sec in ("prev", "all") and os.path.exists(f"{S}/b2p/bytes.txt"):
        previewer()
    if sec in ("images", "all") and os.path.exists(f"{S}/b2i/bytes.txt"):
        images()
