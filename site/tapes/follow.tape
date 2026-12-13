# Following a growing file, as tail -f: a copy of the feeder's log in a scratch folder of its own
# (so clean/'s stays as the other clips read it), grown by grow.zsh while `ada -f` stays on its
# end; `k` scrolls up out of it while the status bar counts the lines coming in below, and `F`
# follows again. Long lines are cut at the edge (`--code-wrap off`), as a log reads best.
Output "media/follow.gif"
Set Width 680
Set Height 420

Hide
Type "mkdir -p $CLEAN/../live && cp $CLEAN/feeder/feeder.log $CLEAN/../live/ && cd $CLEAN/../live && clear; $SITE/tapes/grow.zsh feeder.log &! $ADA -f --code-wrap off feeder.log"
Enter
Sleep 1s
Show
Sleep 3.5s
Type@300ms "kkkkk"
Sleep 3s
Type "F"
Sleep 3.5s
