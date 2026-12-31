#!/usr/bin/env zsh
# Seeds for the session target that unpack an image written in base64 (ACT-040) or view a value that is almost JSON
# (ACT-036), XML (ACT-037) or minified code (ACT-038), both in a fence, as the text is a note's, and for `view` the
# files as they are. Each candidate is a log with one of the images (2 KB at most) in base64, or a `.txt` file as it is, on a
# 120×40 terminal with kitty's images, then `a`, the first label and Enter, everything delivered, and a few keys
# more: back, the system's viewer, another key, or `a` again. The stub world's answers take bytes of the same script,
# so the keys come after 0 to 31 bytes of filler, and the candidates that show the image, the value, the XML or the
# code (`ADA_FUZZ_REACH`) are kept. The header is session-image-seeds.zsh's. Run from fuzz/ after
# `./ci.zsh build session`:
#
#   ./session-unpack-seeds.zsh OUT FILE...    # OUT/session and OUT/view, for cover.zsh smoke's SEEDS
emulate -L zsh -o err_exit -o pipe_fail
out=${1:?OUT} && shift
bin=target/notc/x86_64-unknown-linux-gnu/release/session
ops=(${(f)"$(awk '/^enum Op/,/^}/' fuzz_targets/session.rs | grep -oE '^    [A-Z][A-Za-z]*' | tr -d ' ')"})
# the op named $1, as arbitrary reads an enum: a u32 of which the high bits are the variant
op() {
    local -i i=$(( ${ops[(Ie)$1]} - 1 )) v b
    v=$(( (i * 4294967296 + $#ops - 1) / $#ops ))
    for b in 0 8 16 24; printf "\\x$(printf %02x $(( (v >> b) & 255 )))"
}
key() { op Key; printf "\\x$(printf %02x $1)\\x00" }
a=97 enter=0 back=4 j=106
tmp=$(mktemp -d -p target seeds.XXXXXX)
mkdir -p $out/session $out/view $tmp/c
{ key $a; key $a; key $enter; printf '\x00\x00'; op DeliverAll } > $tmp/pick
{ key $back; key $a; key $a; key $enter; op DeliverAll } > $tmp/after-0
{ key $enter; op DeliverAll; key $back } > $tmp/after-1
{ key $j; key $back } > $tmp/after-2
for file; do
    cp $file $out/view/${file:t}
    # a NUL and its kind say that the bytes after them go in base64
    mark='\x00\x04' marked=2
    [[ $file == *.txt ]] && mark= marked=0
    len=$(( $(stat -c %s $file) + marked ))
    (( len <= 2050 )) || continue
    for fill in {0..31}; do for after in 0 1 2; do
        {
            printf "\\x$(printf %02x $((len & 255)))\\x$(printf %02x $((len >> 8)))$mark"
            cat $file
            printf '\x77\x00\x27\x00\x00\x01\x00\x00\x00\x00\x01\x00\x0a\x14\x01\x00'
            head -c $fill /dev/zero
            cat $tmp/pick $tmp/after-$after
        } > $tmp/c/${file:t}-$fill-$after
    done; done
done
ADA_FUZZ_REACH=1 $bin -rss_limit_mb=4096 $tmp/c/* 2>&1 |
    awk '/^Running: /{f=$2} /^reach .*(viewed|objects|xml|code)=[1-9]/{print f}' |
    while read -r f; do cp $f $out/session/$(sha1sum < $f | cut -c1-40); done
print "kept $(/usr/bin/ls $out/session | wc -l) of $(/usr/bin/ls $tmp/c | wc -l) in $out/session"
rm -r $tmp
