# A certificate, through ada-hex: its tree of items, `o` filtered to the issuer's name and Enter to
# land on it, then Tab to focus the item and Enter, which goes to its bytes in the hex below and
# marks them. Backspace goes back to the item and `g` to the top, so the clip ends as it starts.
# Two sizes smaller than the other clips, so a row of hex fits. The still, the marked bytes
# (binary.png), is for the release page.
Output "media/binary.gif"
Set FontSize 12
Set Width 680
Set Height 420

Hide
Type "cd $CLEAN/../encoded && clear && $ADA cert.pem"
Enter
Sleep 1.5s
Show
Sleep 1.8s
Type "o"
Sleep 800ms
Type@150ms "root"
Sleep 900ms
Enter
Sleep 1.5s
Tab
Sleep 900ms
Enter
Sleep 600ms
Screenshot "media/binary.png"
Sleep 2.6s
Backspace
Sleep 1.2s
Type "g"
Sleep 1s
