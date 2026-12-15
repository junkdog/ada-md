#!/usr/bin/env zsh
# work.zsh: the machine's work lock, under which every benchmark, fuzz run and heavy build runs, so that nothing is
# measured beside other work. The lock itself is shared by every project on the machine and isn't a part of this
# repository: this runs the installed one (~/.local/bin/work-lock, or WORK_LOCK). ada's own rules around it:
# ada-optimization.md, "How we measure", "Two checkouts at once".
#   work.zsh bench|fuzz|build [--cpus LIST] LABEL CMD [ARGS…]   runs CMD as a job of that kind; exits with its status
#   work.zsh status [--json]                                    the jobs waiting and running
#   work.zsh log [N]                                            the last N events of the work log (20)
# e.g. bench/work.zsh build "lexer js" cargo test -p ada-parse --release --test lexer_speed --no-run
#      bench/work.zsh bench --cpus 2 "lexer js" env ONLY=javascript cargo test -p ada-parse --release \
#        --test lexer_speed -- --ignored --nocapture
#      bench/work.zsh fuzz "py smoke" /home/junkdog/opt/dev/rust/ada-md/fuzz/lang.zsh smoke tokens python 300
emulate zsh
shared=${WORK_LOCK:-$HOME/.local/bin/work-lock}
[[ -x $shared ]] || {
  print -u2 -r -- "work.zsh: no work lock at $shared; on a machine with nothing else running, run the command itself"
  exit 2
}
exec $shared "$@"
