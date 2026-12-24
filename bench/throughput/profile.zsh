#!/usr/bin/env zsh
# profile.zsh INPUT STAGE [ROUNDS]: one cell of `cargo throughput` (examples/throughput.rs, BEN-009) under `perf record
# --call-graph fp`; the vault's ada-throughput has the method. Builds this tree's example with frame pointers and line
# tables (unstripped) into $B2_ROOT/build/throughput-prof/, then runs only INPUT's STAGE, ROUNDS passes over it (1,000 by
# default), pinned to $THROUGHPUT_CPU (2), without the bench profile: a profile wants shares, not times. The harness's own
# share is `throughput::run`'s, 0.3 s of warm-up. Records go to $B2_ROOT/build/throughput-prof/perf/INPUT.STAGE.{data,tsv,err};
# bench/throughput/profile.py reads them. INPUT and STAGE as `cargo throughput` prints them: `python lex`, `python
# highlight`, `"md xl" parse`, `"md tables" layout`.
setopt err_exit no_unset pipe_fail
H=${0:A:h}; REPO=${H:h:h}; S=${B2_ROOT:-$REPO/bench/b2/root}
CPU=${THROUGHPUT_CPU:-2}; BUILD=$S/build/throughput-prof
(( $# >= 2 )) || { echo "usage: profile.zsh INPUT STAGE [ROUNDS]" >&2; exit 2 }
input=$1 stage=$2 rounds=${3:-1000}

[[ $(</proc/sys/kernel/perf_event_paranoid) == [-01]* ]] || {
  echo "profile: kernel.perf_event_paranoid is $(</proc/sys/kernel/perf_event_paranoid), needs 1" >&2
  exit 1
}
mkdir -p $BUILD/perf
(cd $REPO && CARGO_PROFILE_RELEASE_STRIP=false CARGO_PROFILE_RELEASE_DEBUG=line-tables-only \
  RUSTFLAGS="-C force-frame-pointers=yes" cargo build --release --example throughput --target-dir $BUILD) \
  > $BUILD/build.log 2>&1 || { echo "profile: the build failed, $BUILD/build.log" >&2; exit 1 }

out=$BUILD/perf/${input// /-}.$stage
perf record -q -F 20000 --call-graph fp -o $out.data -- \
  taskset -c $CPU $BUILD/release/examples/throughput --raw --rounds $rounds "$input: $stage" \
  > $out.tsv 2> $out.err || { echo "profile: the run failed, $out.err" >&2; exit 1 }
[[ -s $out.tsv ]] || { echo "profile: no cell \"$input: $stage\"" >&2; exit 1 }
cat $out.tsv
print "=== $out.data"
