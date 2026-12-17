# python3 -I stale.py MAP EXE PLACED TRACE...: whether order.txt and rodata.txt have gone stale (BEN-005). `cargo
# ordered`'s match rate counts the names found in a build, so a hot function added or renamed since the trace, never
# listed, can't fail it: it links into cold `.text`, where a fault maps the 64 KiB around it (fault-around). rc.2's
# TRM-002, TRM-004 and TRM-005 cost 0.3–0.5 MiB that way at 99.4% matched (experiment 51). This lists the functions the
# traces fetched that the build didn't place, and counts the 64 KiB windows of `.text` they fetch from that the placed
# block doesn't already cover; then the same for the constants they read outside `.rodata.hot` (MEM-030). MAP and
# PLACED are `cargo ordered`'s (ada.map, ada.order) of the binary EXE, the traces lackey.zsh's of it (trace.zsh
# --check). Exits 1 past ADA_ORDER_COLD cold windows of either (default 2).
import os, re, sys
sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))  # -I leaves the script's directory out
from symbols import demangle, hits, rodata, touched
limit = int(os.environ.get("ADA_ORDER_COLD", 2))
map_path, exe, placed_path, traces = *sys.argv[1:4], sys.argv[4:]
syms, code, data = touched(map_path, traces)
constants = rodata(map_path, exe)
placed = {l.strip() for l in open(placed_path) if l.strip()}

# ranges (address, size, name), sorted, the placed ones first, in one block up to hot_end
def report(what, ranges, lines, hot_end, names):
    by = hits(ranges, lines)
    hot = {w for w in range(ranges[0][0] >> 16, ((hot_end - 1) >> 16) + 1)}
    end = ranges[-1][0] + ranges[-1][1]
    cold, out = set(), set()
    for t, path in enumerate(traces):
        mine = [i for i, ts in by.items() if t in ts and ranges[i][0] >= hot_end]
        windows = {v >> 16 for v in lines[t] if hot_end <= v < end} - hot
        cold |= windows; out.update(mine)
        print(f"{os.path.basename(path).removesuffix('.txt')}: {sum(t in ts for ts in by.values())} {what} touched, "
              f"{len(mine)} outside the order ({sum(ranges[i][1] for i in mine) / 1024:.1f} KiB), {len(windows)} cold 64 KiB windows")
    out = sorted(out, key=lambda i: ranges[i][0])
    for i, name in zip(out, names([ranges[i][2] for i in out])):
        print(f"  {ranges[i][0] >> 16:#x}0000 {ranges[i][1]:6d}  {name[:150]}")
    print(f"{len(cold)} cold windows in all, up to {len(cold) * 64} KiB mapped beyond the placed block "
          f"({hot_end - ranges[0][0] >> 10} KiB); the limit {limit}")
    return len(cold) > limit

# lld links the placed functions first in `.text`, in one block
stale = report("functions", syms, code, max(a + n for a, n, name in syms if name in placed), demangle)
# the script's section, `.rodata.hot`: the address and size its row in lld's map starts with
hot = next((l.split() for l in open(map_path, errors="replace") if re.search(r"\s\.rodata\.hot$", l)), None)
if hot is None:
    sys.exit("stale: no .rodata.hot in the map, so no constant was placed")
stale |= report("constants", constants, data, int(hot[0], 16) + int(hot[2], 16), list)
if stale:
    print("stale: re-trace (zsh bench/order/trace.zsh) and commit order.txt and rodata.txt")
    sys.exit(1)
