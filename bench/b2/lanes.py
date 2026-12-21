"""Split the B2 jobs over CCD0's two lanes and write one spec per lane: the S, M and L jobs over lanes 0 and 1
(longest first, greedy), which run at once, and the XL jobs into lane-xl.json, which runs after them on lane 0's
cores alone. CCD0 only since BEN-002 (2026-11-03, ada-optimization experiment 77): a job's CCD moved its per-key
cells up to 1.4× (CCD1 slower on line and page scroll), and XL search read 1.8× with both CCD0 lanes busy at once.

Two more specs since BEN-026 (2026-12-21), each run on its own, the viewer on lane 0's cores and `b2` on a core of
its own: lane-typed.json (keys at 30 a second on M, and on XL for ada, the viewer's cores left to sleep) and
lane-ready.json (when L and XL can be used to their end, the cores held ready)."""
import json, os, subprocess, sys
H = os.path.dirname(os.path.abspath(__file__))
LANES = ["0,2,4,6", "8,10,12,14"]  # one thread per physical core, CCD0's two lanes; XL runs on the first alone
# the most starred Obsidian viewers since 2026-11-25 (dry run 2026-11-22, then their lanes merged into that day's
# full run); smd, dry-run with them, left out for its 2 stars (the user)


def alone(scenario, docs, viewers, runs):
    """The jobs of a scenario that stands alone, the viewer pinned to lane 0's cores."""
    made = json.loads(subprocess.check_output([sys.executable, "-I", H + "/mkspec.py", str(runs), docs, viewers, scenario],
                                              env=os.environ | {"B2_CPUS": LANES[0]}))
    # treemd shows only XL's first section, so it never reaches the end (doctables.py leaves its XL out too)
    return [j for j in made if not (j["file"] == "xl.md" and j["name"].startswith("treemd"))]


def floor_job():
    """`b2 echo`: what a key at 30 a second costs a program that does nothing, beside the viewers on M."""
    [j] = alone("typed", "m", "ada", 3)
    return j | {"name": "floor-m", "cmd": [H + "/target/release/b2", "echo", "100", j["first"]]}


viewers = "ada,treemd,treemd-head,leaf,mdfried,mdtui,glow,basalt,ekphos,emeraldian"
jobs = json.loads(subprocess.check_output([sys.executable, "-I", H + "/mkspec.py", "5", "s,m,l", viewers]))
xl = json.loads(subprocess.check_output([sys.executable, "-I", H + "/mkspec.py", "3", "xl", viewers]))
COST = {"treemd-l": 3, "treemd-m": 2, "treemd-xl": 4, "treemd-head-xl": 3, "mdtui-l": 3, "mdtui-m": 2, "mdtui-xl": 10,
        "mdfried-xl": 3, "glow-xl": 3, "leaf-xl": 2, "ada-xl": 1.5, "basalt-xl": 2, "emeraldian-xl": 1.5,
        "ekphos-xl": 1.5}
cost = lambda j: COST.get(j["name"], 1.2) * j["runs"]
lanes = [[] for _ in LANES]
for j in sorted(jobs, key=cost, reverse=True):
    min(lanes, key=lambda l: sum(map(cost, l))).append(j)
for i, l in enumerate(lanes):
    json.dump(l, open(f"{H}/lane{i}.json", "w"), indent=1)
    print(i, LANES[i], round(sum(map(cost, l))), "min:", " ".join(j["name"] for j in l))
xl.sort(key=cost, reverse=True)
json.dump(xl, open(f"{H}/lane-xl.json", "w"), indent=1)
others = viewers.removeprefix("ada,")
typed = [floor_job()] + alone("typed", "m,xl", "ada", 5) + alone("typed", "m", others, 3)
ready = alone("ready", "l,xl", "ada", 20) + alone("ready", "l,xl", others, 3)
for name, jobs in (("typed", typed), ("ready", ready)):
    json.dump(jobs, open(f"{H}/lane-{name}.json", "w"), indent=1)
    print(name, LANES[0], "on their own:", " ".join(j["name"] for j in jobs))
print("xl", LANES[0], round(sum(map(cost, xl))), "min, after both:", " ".join(j["name"] for j in xl))
