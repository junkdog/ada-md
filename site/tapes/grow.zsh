#!/usr/bin/env zsh
# follow.tape's growing log: appends the next morning's lines to FILE, one every 0.4 s, after a
# 1.5 s wait for ada to start following it; ends after the last line (about 12 s in all).
#
#   grow.zsh FILE
set -euo pipefail

file=$1
lines=(
  '06:59:58.109 INFO  feeder::clock ntp 192.168.1.1 date=2026-10-03'
  '07:00:00.003 INFO  feeder::meal breakfast due grams=20 turns=8'
  '07:00:00.395 DEBUG feeder::motor turn ok ms=392 ma=414'
  '07:00:00.790 DEBUG feeder::motor turn ok ms=395 ma=417'
  '07:00:01.204 WARN  feeder::lid opened by=paw reason=impatience'
  '07:00:01.251 ERROR feeder::meal stopped cause="paw on the lid" grams_out=5'
  '07:00:01.302 INFO  feeder::alarm chirp sent to=0x7f3a9c04'
  '07:00:09.118 WARN  feeder::lid closed by=paw after=8s'
  '07:00:09.520 INFO  feeder::meal breakfast resumed grams=15 turns=6'
  '07:00:09.913 DEBUG feeder::motor turn ok ms=393 ma=412'
  '07:00:10.309 DEBUG feeder::motor turn ok ms=396 ma=415'
  '07:00:11.110 WARN  feeder::motor jam try=1 cause="kibble in the chute"'
  '07:00:11.507 DEBUG feeder::motor turn ok ms=397 ma=439'
  '07:00:11.901 DEBUG feeder::motor turn ok ms=394 ma=413'
  '07:00:12.297 DEBUG feeder::motor turn ok ms=396 ma=411'
  '07:00:12.690 DEBUG feeder::motor turn ok ms=393 ma=410'
  '07:00:12.693 INFO  feeder::meal breakfast out grams=20 jams=1 bowl=ada'
  '07:00:13.002 INFO  feeder::scale bowl weighed grams=20'
  '07:00:38.415 INFO  feeder::scale bowl empty after=26s eater=neumann'
  '07:00:39.020 WARN  feeder::lid opened by=paw reason=seconds'
  '07:00:39.071 ERROR feeder::hopper grams=-40 while=closed suspect=ada'
  '07:00:39.120 INFO  feeder::alarm chirp sent to=0x7f3a9c04'
  '07:01:02.884 WARN  feeder::lid closed by=paw after=24s'
  '07:01:03.001 INFO  feeder::day so_far dispensed=20 jams=1 raids=2'
)
sleep 1.5
for line in $lines; do
  print -r -- $line >> $file
  sleep 0.4
done
