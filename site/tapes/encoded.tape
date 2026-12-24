# The picker on a Kubernetes secret, a value a line (no wrapping): `a` labels its three base64
# values; `d`, the certificate's label, opens its menu and Enter shows its tree, Backspace goes
# back; then `a` `s` for the JSON in settings.json. It ends back on the secret, as it starts. The
# font is binary.tape's, its neighbor on the page.
Output "media/encoded.gif"
Set FontSize 12
Set Width 680
Set Height 420

Hide
Type "cd $CLEAN/../encoded && clear && $ADA --code-wrap off secret.yaml"
Enter
Sleep 1.5s
Show
Sleep 1.5s
Type "a"
Sleep 1.4s
Type "d"
Sleep 2.8s
Enter
Sleep 3s
Backspace
Sleep 1s
Type "a"
Sleep 900ms
Type "s"
Sleep 2.4s
Enter
Sleep 2.4s
Backspace
Sleep 1s
