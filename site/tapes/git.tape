# ada as git's pager, moved through with the outline and the diff's links: `git log -p` over the
# feeder firmware's four commits (log/), `o` lists the commits and their files, each with how it
# changed; Down to the second commit's Rust, whose path opens src/main.rs at its first change
# (`Tab`, `Enter`) and `BS` comes back; then a filter to the TOML schedule's last change, and the
# same into feeder.toml and back. `g` goes back to the top, so the clip ends as it starts. Your
# own git config is left out (its pager, its colors), and GIT_PAGER is ada, as core.pager would
# be. Two stills: the page as it opens (git.png), and the outline on the second commit's Rust
# (git-outline.png, the README's).
Output "media/git.gif"
Set Width 680
Set Height 420

Hide
Type "cd $LOG && clear && GIT_CONFIG_GLOBAL=/dev/null GIT_PAGER=$ADA git log -p"
Enter
Sleep 1.5s
Show
Sleep 100ms
Screenshot "media/git.png"

Sleep 1.2s
Type "o"
Sleep 1.2s
Down@400ms 4
Sleep 600ms
Screenshot "media/git-outline.png"
Sleep 300ms
Enter
Sleep 2s
Tab
Sleep 800ms
Enter
Sleep 2.5s
Backspace
Sleep 1.5s
Type "o"
Sleep 800ms
Type@150ms "toml"
Sleep 800ms
Enter
Sleep 1.5s
Tab
Sleep 800ms
Enter
Sleep 2.5s
Backspace
Sleep 1.5s
Type "g"
Sleep 1s
