#!/usr/bin/env zsh
# releases.zsh build TAG...          each release's `cargo throughput` example, linked as the release links ada
# releases.zsh run [-n N] TAG...     N processes of each (5), a release after the other, into releases.tsv
# releases.zsh table                 releases.tsv as the vault's tables (ada-throughput, "Release by release")
#
# MB/s of every lexer and markdown construct, a column a release, all built by today's compiler. `cargo throughput`
# itself checks a tree against the last baseline; this shows a series of releases side by side.
#
# build unpacks TAG's `git archive` into $B2_ROOT/build/releases/TAG. A release from before v1.5.0, whose harness was
# another, gets v1.5.0's, with releases/TAG.patch over it where its API lacks something. Neither changes any more, so an
# old release can be built again as it was. The hot code goes first, by the release's own bench/order (ADR-34): its
# build.rs gives the linker's arguments to the example instead of the binary, so its own `cargo ordered` orders the
# example. That exits 2 when under 90% of the names are there, as here: the app's aren't in the example. One thing of
# the release's own is changed: how many languages' theme rules it keeps, since every language is read in one process.
#   work-lock build throughput-releases bench/throughput/releases.zsh build v1.6.0
#   work-lock bench --cpus 2 throughput-releases bench/throughput/releases.zsh run v1.5.0 v1.6.0
# A run replaces its releases' columns and leaves the others. Run the release before beside a new one: if its column
# moved, the machine or the compiler did, and all of them are due.
setopt err_exit no_unset pipe_fail extended_glob
H=${0:A:h}; REPO=${H:h:h}; S=${B2_ROOT:-$REPO/bench/b2/root}; S=${S:A}
TREES=$S/build/releases; TSV=$H/releases.tsv; HARNESS=v1.5.0
DROP=${B2_DROP_CACHES:-/usr/local/sbin/oxasm-drop-caches}   # as b2a.zsh; `off` skips it
usage() { sed -n '2,4s/^# //p' $H/releases.zsh >&2; exit 2 }

# FILE through sed, in an unpacked tree: SCRIPT has to change it
rewrite() {
  sed $2 $1 > $1.new
  ! cmp -s $1 $1.new || { print -u2 "releases: nothing to change in $1"; return 1 }
  mv $1.new $1
}

build() {
  local tag=$1 t=$TREES/$1
  local -a order
  [[ ! -e $t ]] || { print -u2 "releases: $t is there already"; return 1 }
  mkdir -p $t
  git -C $REPO archive $tag | tar -x -C $t
  if [[ ! -e $t/bench/throughput.tsv ]]; then
    git -C $REPO archive $HARNESS examples/throughput.rs examples/throughput examples/common/counter.rs | tar -x -C $t
    [[ ! -e $H/releases/$tag.patch ]] || patch -s -d $t -p1 < $H/releases/$tag.patch
  fi
  # room for every language's rules, as since 1.6: with 64 the bench resolved some again each round, 2% of a `highlight`
  if grep -qs '^const RESOLVED_MAX: usize = 64;' $t/src/highlight.rs; then
    rewrite $t/src/highlight.rs 's/^const RESOLVED_MAX: usize = 64;/const RESOLVED_MAX: usize = 256;/'
  fi
  rewrite $t/build.rs 's/rustc-link-arg-bins/rustc-link-arg-examples/'
  order=(cargo ordered)
  [[ -d $t/xtask ]] || order=(python3 -I bench/order/build.py)
  # the constants are read from the binary (since 1.4)
  [[ ! -e $t/bench/order/rodata.txt ]] || rewrite $t/xtask/src/main.rs 's|"release/ada"|"release/examples/throughput"|'
  (cd $t && CARGO_TARGET_DIR=$t/target $order --locked --example throughput) > $t/build.log 2>&1 || (( $? == 2 )) || {
    print -u2 "releases: $tag failed, $t/build.log"
    return 1
  }
  print "$tag: $(grep '^symbol order' $t/build.log)"
}

# a process of TAG's into $TREES/run/TAG.I, the clock it got beside it: pass TAG I ARGS...
pass() {
  local tag=$1 to=$TREES/run/$1.$2
  shift 2
  B2_ROOT=$S perf stat -x, -e cycles,task-clock -o $to.perf \
    $TREES/$tag/target/release/examples/throughput --raw $@ > $to || { print -u2 "releases: $tag failed"; return 1 }
}

run() {
  local n=5 tag i cpu clock out=$TREES/run
  [[ ${1-} != -n ]] || { n=$2; shift 2 }
  (( $# )) || usage
  rm -rf $out
  mkdir -p $out
  # the CPU `work-lock --cpus` gave (the first), held at its full clock until this exits (bench/b2/b2-bench-profile)
  cpu=$(taskset -cp $$ | sed 's/.*: *//; s/[-,].*//')
  [[ ${B2_PROFILE:-on} == off ]] || sudo -n /usr/local/sbin/b2-bench-profile on $cpu $$
  for i in {1..$n}; do
    # the page cache dropped and memory compacted before each round: no process pays for what the machine did before
    [[ $DROP == off ]] || sudo -n $DROP >> $out/drop-caches.txt
    for tag in $@; do
      if [[ $tag == v1.0.* ]]; then
        # it highlights through syntect, 45 s a pass, 20 of them Scala's: those cells are one process's
        (( i > 1 )) || pass $tag 0 --rounds 1
        pass $tag $i --rounds 3 md json log
      else
        pass $tag $i --rounds 3
      fi
    done
  done
  for tag in $@; do
    clock=$(cat $out/$tag.*.perf | awk -F, '$3 == "cycles" { c += $1 } $3 == "task-clock" { ms += $1 } END { printf "%.2f", c / ms / 1e6 }')
    print "# $tag: $(date +%F), $(rustc -V), best of $n processes at $clock GHz; $(sed -n 's/^symbol order: //p' $TREES/$tag/build.log | tail -1)"
  done > $out/on
  # the best of a cell's processes, over what releases.tsv has
  awk -F'\t' -v OFS='\t' -v tags="$*" '
    function ver(v,   p) { sub(/^v/, "", v); split(v, p, "."); return p[1] * 1000000 + p[2] * 1000 + p[3] }
    BEGIN { n = split(tags, t, " "); for (i = 1; i <= n; i++) mine[t[i]] = 1 }
    /^# v/ { split($0, w, "[ :]"); if (FILENAME ~ /\/on$/ || !(w[2] in mine)) said[w[2]] = $0; next }
    /^#/ { next }
    $1 == "cell" { for (i = 4; i <= NF; i++) { col[i] = $i; has[$i] = 1 } next }
    FILENAME ~ /releases\.tsv$/ {
      for (i = 4; i <= NF; i++) if (!(col[i] in mine) && $i != "") { mbs[$1, col[i]] = $i; bytes[$1] = $2; hash[$1] = $3 }
      next
    }
    { tag = FILENAME; sub(/.*\//, "", tag); sub(/\.[0-9]+$/, "", tag); has[tag] = 1; cell = $1 ": " $2
      if (cell in hash && hash[cell] != $4) { print "releases: " cell ": another input in " tag > "/dev/stderr"; bad = 1 }
      bytes[cell] = $3; hash[cell] = $4
      if ($3 * 1000 / $6 > mbs[cell, tag]) mbs[cell, tag] = $3 * 1000 / $6 }
    END {
      if (bad) exit 1
      for (tag in has) cols[++m] = tag
      for (i = 2; i <= m; i++) for (j = i; j > 1 && ver(cols[j]) < ver(cols[j-1]); j--) { x = cols[j]; cols[j] = cols[j-1]; cols[j-1] = x }
      print "# MB/s of source, a column a release (bench/throughput/releases.zsh); empty where a release has no such cell"
      for (i = 1; i <= m; i++) print said[cols[i]]
      line = "cell" OFS "bytes" OFS "hash"; for (i = 1; i <= m; i++) line = line OFS cols[i]
      print line; fflush()
      for (cell in hash) {
        line = cell OFS bytes[cell] OFS hash[cell]
        for (i = 1; i <= m; i++) line = line OFS (((cell, cols[i]) in mbs) ? sprintf("%.1f", mbs[cell, cols[i]]) : "")
        print line | "LC_ALL=C sort"
      }
    }
  ' $out/on $TSV(N) $out/v*.<-> > $out/releases.tsv
  mv $out/releases.tsv $TSV
  print "$TSV: $*"
}

# a table a stage, the last release's fastest first; a `~` is an input under 200 KB, timed roughly
table() {
  local stage
  for stage in parse layout print highlight lex; do
    print -r -- $'\n'"### \`$stage\`"$'\n'
    awk -F'\t' -v stage=$stage '
      $1 == "cell" {
        head = "| input |"; rule = "|---|"
        for (i = 4; i <= NF; i++) { head = head " " substr($i, 2) " |"; rule = rule "---:|" }
        print head "\n" rule; fflush()
      }
      { split($1, c, ": "); if (c[2] != stage) next
        sub(/^md /, "", c[1]); line = "| " c[1] " |"
        for (i = 4; i <= NF; i++)
          line = line " " ($i == "" ? "" : ($2 < 200000 ? "~" : "") sprintf($i < 10 ? "%.1f" : "%.0f", $i)) " |"
        print $NF "\t" line | "LC_ALL=C sort -t\"\t\" -k1,1gr | cut -f2-" }
    ' $TSV
  done
}

(( $# )) || usage
cmd=$1; shift
case $cmd in
  build)
    (( $# )) || usage
    pids=()
    for tag in $@; do build $tag & pids+=($!); done
    failed=0
    for pid in $pids; do wait $pid || failed=1; done
    exit $failed ;;
  run) run $@ ;;
  table) table ;;
  *) usage ;;
esac
