# 1.6's release page: heists.md's table sorted by Risk, a scale of words, then by Takes, times with
# text after them, its total last, and back to the source order; then down to the minified script
# under it, `a` `a` and Enter to pretty-print it, and `o` to find `blame`. Backspace twice and `g`,
# so the clip ends as it starts. The font is encoded.tape's, so that the script fits under the
# table's end. tokyonight-night paints its own background, so the terminal's is the same: the
# padding around ada doesn't show.
Output "media/heists.gif"
Set FontSize 12
Set Width 680
Set Height 420
Set Theme { "name": "tokyonight-night", "background": "#1a1b26", "foreground": "#c0caf5", "cursor": "#c0caf5", "selection": "#292e42", "black": "#15161e", "red": "#f7768e", "green": "#9ece6a", "yellow": "#e0af68", "blue": "#7aa2f7", "magenta": "#bb9af7", "cyan": "#7dcfff", "white": "#a9b1d6", "brightBlack": "#414868", "brightRed": "#f7768e", "brightGreen": "#9ece6a", "brightYellow": "#e0af68", "brightBlue": "#7aa2f7", "brightMagenta": "#bb9af7", "brightCyan": "#7dcfff", "brightWhite": "#c0caf5" }

Hide
Type "cd $CLEAN && clear && $ADA -t tokyonight-night -n code heists.md"
Enter
Sleep 1.5s
Show
Sleep 1.5s
Type "s"
Sleep 700ms
Type "ris"
Sleep 600ms
Enter
Sleep 2.4s
Type "s"
Sleep 700ms
Type "tak"
Sleep 600ms
Enter
Sleep 2.4s
Type "s"
Sleep 500ms
Type "source"
Sleep 500ms
Enter
Sleep 800ms
Type@110ms "jjjjjjjjj"
Sleep 1.2s
Type "a"
Sleep 1.2s
Type "a"
Sleep 1.4s
Enter
Sleep 2.4s
Type "o"
Sleep 1.2s
Type "bla"
Sleep 900ms
Enter
Sleep 2.8s
Backspace
Sleep 600ms
Backspace
Sleep 800ms
Type "g"
Sleep 1.2s
