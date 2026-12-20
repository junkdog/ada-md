# The functions in `.text` of a linker map (`ADA_LINK_MAP=PATH cargo build --release`, build.rs), lld's or ld64's:
# (address, size, mangled name), sorted. The map holds the binary's own names whether or not it was stripped.
# order.txt holds them demangled (MEM-08): the mangled names' crate hashes change with the toolchain, the target and
# ada's version, so `cargo ordered` (xtask/, which reads these maps too) maps the order onto a build's own names.
import bisect, collections, os, re, subprocess, sys
ROOT = os.path.dirname(os.path.dirname(os.path.dirname(os.path.abspath(__file__))))

# What lackey traces (lackey.zsh) of the build MAP maps touched: (syms, end, code, data). syms and end are
# text_symbols(MAP), code and data each trace's 16-byte lines fetched and read or written, as addresses in the binary.
# Where valgrind loaded the binary isn't in the trace, and differs between versions (0x108000, 0x4000000 in 3.25 for a
# PIE): the candidate that puts the most fetches inside the binary's `.text` is taken.
def touched(map_path, traces):
    syms, end = text_symbols(map_path)
    raw = {"I": [], "D": []}
    for path in traces:
        for kind in raw:
            raw[kind].append([])
        for l in open(path):
            raw[l[0]][-1].append(int(l[2:], 16) << 4)
    first = raw["I"][0]
    lo = syms[0][0]
    inside = {b: sum(lo <= a - b < end for a in first) for b in (0, 0x108000, 0x400000, 0x4000000)}
    base = max(inside, key=inside.get)
    sys.stderr.write(f"base {base:#x}: {inside[base]} of {len(first)} fetched lines in the binary's functions\n")
    code, data = ([[a - base for a in t] for t in raw[kind]] for kind in "ID")
    return syms, end, code, data

# The traces whose lines touch each range of ranges (address, size, name), sorted: by its index, as {index: {trace}}.
# With end, where the ranges' section ends: a line that crosses it is left to what follows, not given to the last
# range. lld links `.init`, `.fini` and `.plt` right after `.text`, and glibc runs `_init` and `_fini` in every run,
# so every trace fetches the line that also holds the last function's final bytes (BEN-023).
def hits(ranges, lines, end=None):
    starts = [r[0] for r in ranges]
    out = collections.defaultdict(set)
    for t, touched in enumerate(lines):
        for v in touched:
            if end is not None and v < end < v + 16:
                continue
            # a line can hold several small ones: take every one it overlaps
            i = bisect.bisect_right(starts, v + 15) - 1
            while i >= 0 and ranges[i][0] + max(ranges[i][1], 1) > v:
                out[i].add(t); i -= 1
                if ranges[i + 1][0] <= v: break
    return out

# The sections of constants of the build MAP maps, EXE: (address, size, key), sorted (`cargo xtask rodata`). The key is
# what rodata.txt keeps a section by: its name demangled, or a hash of its bytes when it has none.
def rodata(map_path, exe):
    rows = xtask("rodata", map_path, exe).splitlines()
    return [(int(a, 16), int(n, 16), key) for a, n, key in (r.split(" ", 2) for r in rows)]

# The functions in `.text` (above) and where `.text` ends: (syms, end). A map's bytes aren't all UTF-8: ld64's lists C
# string literals by their contents.
def text_symbols(path):
    lines = open(path, errors="replace").read().splitlines()
    if is_ld64(lines[0]):
        return ld64_text_symbols(lines)
    head = lines[0]
    sym_col = head.index("Symbol")
    out_col = head.index("Out")
    syms, in_text, end = [], False, None
    for l in lines[1:]:
        p = l.split()
        if len(p) < 5:
            continue
        col = len(l) - len(l.lstrip()) + l.lstrip().index(p[4], len(" ".join(p[:4])))
        if col <= out_col + 2:   # an output section
            in_text = p[4] == ".text"
            if in_text:
                end = int(p[0], 16) + int(p[2], 16)
        elif in_text and col >= sym_col - 2 and not p[4].startswith("$"):   # AArch64's `$x`, `$d`: mapping symbols
            syms.append((int(p[0], 16), int(p[2], 16), p[4]))
    return sorted(syms), end

# lld's map: the code it links right after `.text`, `.init`, `.fini` and `.plt` (and `.iplt`), as (start, end), or
# None (ld64's map, or a map without them). Every run fetches from it: glibc runs `_init` at the start and `_fini` at
# exit, and calls through the PLT.
def after_text(path):
    lines = open(path, errors="replace").read().splitlines()
    if is_ld64(lines[0]):
        return None
    found = [(int(p[0], 16), int(p[0], 16) + int(p[2], 16)) for p in (l.split() for l in lines[1:])
             if len(p) == 5 and p[4] in (".init", ".fini", ".plt", ".iplt")]
    return (min(a for a, b in found), max(b for a, b in found)) if found else None

def is_ld64(head):
    return head.startswith("# Path: ")

# ld64's map: `# Sections:` rows (address, size, segment, section), then `# Symbols:` rows (address, size, `[ n]`
# for the object file, name), then `# Dead Stripped Symbols:`. A name can hold spaces (a literal's).
def ld64_text_symbols(lines):
    sections = lines.index("# Sections:")
    symbols = lines.index("# Symbols:")
    lo = hi = None
    for l in lines[sections + 2:symbols]:
        p = l.split()
        if p[2:4] == ["__TEXT", "__text"]:
            lo = int(p[0], 16); hi = lo + int(p[1], 16)
    if lo is None:
        raise ValueError("ld64 map: no __TEXT,__text section")
    syms = []
    for l in lines[symbols + 2:]:
        if l.startswith("#"):
            break
        m = re.match(r"(0x[0-9A-Fa-f]+)\s+(0x[0-9A-Fa-f]+)\s+\[\s*\d+\]\s(.*)", l)
        if m and lo <= int(m[1], 16) < hi:
            syms.append((int(m[1], 16), int(m[2], 16), m[3]))
    return sorted(syms), hi

# names demangled without crate hashes or LTO's `.NNN`, as order.txt keeps them (`cargo xtask demangle`); C names
# as they are
def demangle(names):
    out = xtask("demangle", input="".join(n + "\n" for n in names)).splitlines()
    assert len(out) == len(names)
    return out

def xtask(*args, input=None):
    return subprocess.run(["cargo", "run", "-q", "--locked", "--manifest-path", f"{ROOT}/Cargo.toml", "-p", "xtask", "--",
                           *args], input=input, stdout=subprocess.PIPE, text=True, check=True).stdout
