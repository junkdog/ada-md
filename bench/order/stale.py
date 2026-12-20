# python3 -I stale.py MAP EXE PLACED TRACE...: whether order.txt and rodata.txt have gone stale (BEN-005). `cargo
# ordered`'s match rate counts the names found in a build, so a hot function added or renamed since the trace, never
# listed, can't fail it: it links into cold `.text`, where a fault maps the 64 KiB around it (fault-around). rc.2's
# TRM-002, TRM-004 and TRM-005 cost 0.3–0.5 MiB that way at 99.4% matched (experiment 51). This lists the functions the
# traces fetched that the build didn't place, and counts the 64 KiB windows of `.text` they fetch from that the placed
# block doesn't already cover; then the same for the constants they read outside `.rodata.hot` (MEM-030). MAP and
# PLACED are `cargo ordered`'s (ada.map, ada.order) of the binary EXE, the traces lackey.zsh's of it (trace.zsh
# --check). Exits 1 past ADA_ORDER_COLD cold windows of either (default 1). The window of `.init`, `.fini` and `.plt`,
# which lld links after `.text` and every run fetches, is listed apart and not counted: no order moves it (BEN-023;
# until then it was one of the default 2).
import os, re, sys
sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))  # -I leaves the script's directory out
from symbols import after_text, demangle, hits, rodata, touched
limit = int(os.environ.get("ADA_ORDER_COLD", 1))
map_path, exe, placed_path, traces = *sys.argv[1:4], sys.argv[4:]
syms, end, code, data = touched(map_path, traces)
constants = rodata(map_path, exe)
placed = {l.strip() for l in open(placed_path) if l.strip()}

# ranges (address, size, name), sorted, the placed ones first, in one block up to hot_end. With end, where their
# section ends, and after, the code linked right after it, (start, end): a line that crosses end belongs to that code,
# whose windows no order can move, so they are reported on their own line, outside the limit (BEN-023)
def report(what, ranges, lines, hot_end, names, end=None, after=None):
    by = hits(ranges, lines, end)
    hot = {w for w in range(ranges[0][0] >> 16, ((hot_end - 1) >> 16) + 1)}
    if end is None:
        end = ranges[-1][0] + ranges[-1][1]
        inside = lambda v: hot_end <= v < end
    else:
        inside = lambda v: hot_end <= v and v + 16 <= end
    cold, out, tail, tail_traces = set(), set(), set(), 0
    for t, path in enumerate(traces):
        mine = [i for i, ts in by.items() if t in ts and ranges[i][0] >= hot_end]
        windows = {v >> 16 for v in lines[t] if inside(v)} - hot
        cold |= windows; out.update(mine)
        if after:
            beyond = {v >> 16 for v in lines[t] if v < after[1] and v + 16 > end} - hot
            tail |= beyond; tail_traces += bool(beyond)
        print(f"{os.path.basename(path).removesuffix('.txt')}: {sum(t in ts for ts in by.values())} {what} touched, "
              f"{len(mine)} outside the order ({sum(ranges[i][1] for i in mine) / 1024:.1f} KiB), {len(windows)} cold 64 KiB windows")
    out = sorted(out, key=lambda i: ranges[i][0])
    for i, name in zip(out, names([ranges[i][2] for i in out])):
        print(f"  {ranges[i][0] >> 16:#x}0000 {ranges[i][1]:6d}  {name[:150]}")
    if tail:
        print(f"  {', '.join(f'{w:#x}0000' for w in sorted(tail))}: .init, .fini and .plt, after .text, fetched by "
              f"{tail_traces} of {len(traces)} traces; no order moves them, so outside the limit")
    print(f"{len(cold)} cold windows in all, up to {len(cold) * 64} KiB mapped beyond the placed block "
          f"({hot_end - ranges[0][0] >> 10} KiB); the limit {limit}")
    return len(cold) > limit

# lld links the placed functions first in `.text`, in one block
stale = report("functions", syms, code, max(a + n for a, n, name in syms if name in placed), demangle, end,
               after_text(map_path))
# the script's section, `.rodata.hot`: the address and size its row in lld's map starts with
hot = next((l.split() for l in open(map_path, errors="replace") if re.search(r"\s\.rodata\.hot$", l)), None)
if hot is None:
    sys.exit("stale: no .rodata.hot in the map, so no constant was placed")
stale |= report("constants", constants, data, int(hot[0], 16) + int(hot[2], 16), list)
if stale:
    print("stale: re-trace (zsh bench/order/trace.zsh) and commit order.txt and rodata.txt")
    sys.exit(1)
