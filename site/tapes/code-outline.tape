# `o` in a source file: the feeder's motor driver, its types, functions and fields listed; Down
# through them to the method `turn` and Enter, which lands with its doc comment above, then a
# filter to `steps`. `g` goes back to the top, so the clip ends as it starts.
Output "media/code-outline.gif"
Set Width 680
Set Height 420

Hide
Type "cd $CLEAN && clear && $ADA feeder/src/motor.rs"
Enter
Sleep 1.5s
Show
Sleep 1.2s
Type "o"
Sleep 1.2s
Down@250ms 13
Sleep 900ms
Enter
Sleep 2.5s
Type "o"
Sleep 800ms
Type@150ms "steps"
Sleep 800ms
Enter
Sleep 2.5s
Type "g"
Sleep 1s
