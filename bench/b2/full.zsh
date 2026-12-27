#!/usr/bin/env zsh
# full.zsh OUT: the whole B2 run, every viewer: the lanes, print mode, the previewer files and images, mermaid
# diagrams against the crates md-tui and leaf draw them with (bench/diagrams/compare, built from the same tree as ADA;
# COMPARE overrides), then the vault notes' tables. OUT is a full record set (b2/all.jsonl, lane0.json, lane1.json,
# lane-xl.json, b2a/, b2p/, b2i/, doctables.md), so it serves as REF for rerun.zsh as it is.
# The lanes are CCD0's two (BEN-002, 2026-11-03; OUT/layout.txt says "ccd0", none before: four lanes over both CCDs):
# the S, M and L jobs on both at once, then the XL jobs alone on the first, so no two XL jobs share CCD0's L3.
# After them, BEN-026's two specs, the viewer on the first lane and b2 on a core of its own (DRV): lane-ready.json
# (when a document can be used to its end), and lane-typed.json (keys at 30 a second) with only DRV held ready, so the
# viewer's cores sleep between keys as they do under a person's hands.
# B2_PROFILE (on by default) holds every lane core ready for the run (b2-bench-profile: EPP performance, no idle
# state deeper than C1, the clock floor at the top; ada-optimization experiment 28, BEN-04) and writes the profile's
# id (or off) to OUT/profile.txt: cells made under different profiles don't mix. OUT/cpu.txt says how the lanes count a
# viewer's CPU ("process", its CPU clock; none before BEN-028, its live threads alone): those don't mix either. ADA is
# copied into OUT and run from there.
S=${B2_ROOT:-${0:A:h}/root}; OUT=${${1:?usage: full.zsh OUT}:A}   # absolute: the lane specs run ADA from the corpus
H=${0:A:h}; B2=$H/target/release/b2
L=(0,2,4,6 8,10,12,14)   # as lanes.py: CCD0's two lanes
DRV=16   # b2's own core for the ready and typed jobs, on the other CCD: one held ready on CCD0 keeps its L3 awake, and a cold key reads half its cost (BEN-026)
hold() { [[ $PROFILE != on ]] || sudo -n /usr/local/sbin/b2-bench-profile on $1 $$ || exit 1 }
[[ -e $OUT ]] && { echo "full: $OUT exists" >&2; exit 1 }
mkdir -p $OUT/b2
cp ${ADA:?set ADA} $OUT/ada; export ADA=$OUT/ada
COMPARE=${COMPARE:-$H/../diagrams/compare/target/release/compare}
[[ -x $COMPARE ]] || { echo "full: no $COMPARE (cargo build --release --manifest-path bench/diagrams/compare/Cargo.toml)" >&2; exit 1 }
cp $COMPARE $OUT/compare
# every viewer's binary as read back from disk (BEN-001): a binary written seconds before maps 0.4-0.8 MiB more code
# than one read back after a cache drop (fault-around and large folios over its cached pages, ada-optimization
# experiment 30), and only ada's is copied (the distribution's glow, bat, chafa and kitten can't be). So the page
# cache is dropped after the copies, whatever MemFree (B2_DROP_CACHES=off skips it, and every cell says so)
DROP=${B2_DROP_CACHES:-/usr/local/sbin/oxasm-drop-caches}
if [[ $DROP != off ]]; then
  sudo -n $DROP > $OUT/drop-caches.txt 2>&1 || { echo "full: sudo -n $DROP failed; or set B2_DROP_CACHES=off" >&2; exit 1 }
fi
PROFILE=${B2_PROFILE:-on}; PROFILE_ID=off
if [[ $PROFILE == on ]]; then   # restored when this script exits
  sudo -n /usr/local/sbin/b2-bench-profile on ${(j:,:)L} $$ || exit 1
  PROFILE_ID=$(cat /run/b2-bench-profile/id 2>/dev/null)
  [[ -n $PROFILE_ID ]] || { echo "full: the installed b2-bench-profile is older than bench/b2's (no id): reinstall it" >&2; exit 1 }
fi
print $PROFILE_ID > $OUT/profile.txt
mark() {
  local c clocks=()
  for c in 0 2 8 16 24; do clocks+=$(( $(</sys/devices/system/cpu/cpu$c/cpufreq/scaling_cur_freq) / 1000 )); done
  print "$1 $(date +%T) Tctl: $(sensors 2>/dev/null | awk '/^Tctl:/ { print $2 }')  clocks(0,2,8,16,24): $clocks" >> $OUT/run.log
}
print "ada $(sha256sum < $ADA | cut -c1-16) ($(git -C $H rev-parse --short HEAD) checked out), profile $PROFILE_ID, binaries ${${DROP:#off}:+read back}${${(M)DROP:#off}:+as cached}" > $OUT/run.log

# lanes.py writes them beside itself; by name, since older layouts' lane2.json and lane3.json may still be there
python3 -I $H/lanes.py > $OUT/lanes.txt && cp $H/{lane0,lane1,lane-xl,lane-ready,lane-typed}.json $OUT/
print ccd0 > $OUT/layout.txt
print process > $OUT/cpu.txt
mark "b2 start"
pids=()
for i in 0 1; do
  taskset -c $L[i+1] $B2 run $OUT/lane$i.json $OUT/lane$i.jsonl > $OUT/lane$i.log 2>&1 &
  pids+=$!
done
rc=0; for p in $pids; do wait $p || rc=1; done
mark "b2 lanes end rc=$rc"
taskset -c $L[1] $B2 run $OUT/lane-xl.json $OUT/lane-xl.jsonl > $OUT/lane-xl.log 2>&1 || rc=1
mark "b2 xl end rc=$rc"
hold ${(j:,:)L},$DRV
taskset -c $DRV $B2 run $OUT/lane-ready.json $OUT/lane-ready.jsonl > $OUT/lane-ready.log 2>&1 || rc=1
hold $DRV
taskset -c $DRV $B2 run $OUT/lane-typed.json $OUT/lane-typed.jsonl > $OUT/lane-typed.log 2>&1 || rc=1
hold ${(j:,:)L}
mark "b2 end rc=$rc"
cat $OUT/{lane0,lane1,lane-xl,lane-ready,lane-typed}.jsonl > $OUT/b2/all.jsonl
for part in b2a b2p b2i; do
  mark "$part start"
  env ${(U)part}_OUT=$OUT/$part zsh $H/$part.zsh > $OUT/$part.log 2>&1
  mark "$part end rc=$?"
done
mark "diagrams start"   # one core, still held ready
taskset -c 2 $OUT/compare --dat $OUT/mermaid.dat > $OUT/diagrams.md 2> $OUT/diagrams.log
mark "diagrams end rc=$?"
B2_ROOT=$OUT python3 -I $H/b2a_report.py > $OUT/b2a.md 2>&1
B2_ROOT=$OUT python3 -I $H/doctables.py > $OUT/doctables.md
B2_ROOT=$OUT python3 -I $H/rank.py > $OUT/rank.txt 2>&1
mark "done"
