#!/usr/bin/env zsh
# corpus.zsh DIR LIST [BYTES]: one input of `cargo throughput` (examples/throughput.rs, BEN-009), frozen: of LIST's
# files (a path a line; gone, empty, non-UTF-8 and over 256 KB ones skipped) as many as come to about BYTES (1,000,000), taken at
# an even stride, copied into $B2_ROOT/corpus/DIR as NNNN-NAME, in the list's order. DIR is `lex/LANG` for a lexer, LANG
# its `Lang` in lowercase as fuzz/lang.zsh has it (`lex/python`, `lex/x86asm`), or `notes` for the markdown notes.
# Copies, so that cleaning up an experiment's clones doesn't change what is measured; git-ignored, as the files are
# others'. The baseline (bench/throughput.tsv) holds each input's hash, so a corpus made anew is seen and is saved
# again: a DIR that is there is left alone.
#   e.g. bench/throughput/corpus.zsh lex/python bench/b2/root/build/bar-1.2/lists/python.txt
setopt err_exit no_unset pipe_fail
H=${0:A:h}; C=${B2_ROOT:-${H:h}/b2/root}/corpus
(( $# == 2 || $# == 3 )) || { print -u2 "usage: corpus.zsh DIR LIST [BYTES]"; exit 2 }
dir=$C/$1 list=$2 bytes=${3:-1000000}
[[ $bytes == <1-> ]] || { print -u2 "corpus: BYTES: $bytes"; exit 2 }
[[ -r $list ]] || { print -u2 "corpus: no list $list"; exit 1 }
[[ ! -e $dir ]] || { print -u2 "corpus: $dir is there already"; exit 1 }

# what grep and stat fail on are the files that are gone. A line `.*` doesn't match isn't UTF-8: an image, an archive
# (X-219's Dockerfiles had both), or text in another encoding
sizes=$(tr '\n' '\0' < $list | { LC_ALL=C.UTF-8 xargs -0 -r grep -LZaxv '.*' 2> /dev/null || true } \
  | { xargs -0 -r stat -L -c '%s %n' 2> /dev/null || true })
picked=(${(f)"$(print -r -- $sizes | awk -v want=$bytes '
  { size = $1; sub(/^[0-9]+ /, "") }
  size > 0 && size <= 262144 { b[++n] = size; p[n] = $0; all += size }
  END {
    stride = all > want ? all / want : 1
    for (i = 1; i <= n; i++) { seen += b[i]; if (seen >= due) { print p[i]; due += b[i] * stride } }
  }')"})
(( ${#picked} )) || { print -u2 "corpus: none of $list's files is there"; exit 1 }

mkdir -p $dir
i=0
for f in $picked; do cp -L -- $f $dir/${(l:4::0:)$((++i))}-${f:t}; done
print "$1: $i files, $(cat -- $dir/* | wc -c) bytes"
