# python3 -I order.py MAP EXE ORDER RODATA TRACE...
# The hot order from lackey traces (lackey.zsh) of the build EXE, which MAP maps (symbols.py): into ORDER the functions
# each trace fetched from, demangled (MEM-08: `cargo ordered` maps them onto a build's own names), into RODATA the
# sections of constants it read, by key (MEM-030, xtask/src/rodata.rs). Both by the first trace that touched them, then
# in address order (keeps the original neighbors together). So the first trace's code is one block at the start of
# `.text`, and the next trace's what it adds after it: give the smallest run first (print), and a run touches only a
# prefix (sorted by how many traces fetched a function instead, print S spread over all 1.6 MiB: experiment 34).
import os, sys
sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))  # -I leaves the script's directory out
from symbols import demangle, hits, rodata, touched
map_path, exe, order, rodata_order, traces = *sys.argv[1:5], sys.argv[5:]
syms, end, code, data = touched(map_path, traces)
constants = rodata(map_path, exe)

# end: where `.text` ends, so the line that also holds `.init`'s start doesn't list the last function (BEN-023)
def write(path, ranges, lines, name, what, end=None):
    by = hits(ranges, lines, end)
    first = sorted(by, key=lambda i: (min(by[i]), ranges[i][0]))
    names = list(dict.fromkeys(name([ranges[i][2] for i in first])))
    with open(path, "w") as f:
        f.writelines(n + "\n" for n in names)
    sys.stderr.write(f"{len(names)} names, {len(first)} {what}, {sum(ranges[i][1] for i in by) / 1024:.0f} KiB\n")

write(order, syms, code, demangle, "functions", end)
write(rodata_order, constants, data, list, "sections of constants")
