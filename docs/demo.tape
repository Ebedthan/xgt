Output demo.gif

Set Shell "bash"
Set FontSize 22
Set Width 1100
Set Height 560
Set Padding 24
Set Theme "Catppuccin Mocha"
Set TypingSpeed 40ms

# Warm the cache so every visible command returns instantly
Hide
Type "export PS1='$ ' && clear" Enter
Type "xgt diff GCA_000005845.2 --from R214 --to R232 > /dev/null" Enter
Type "xgt search g__Rhizobium --rep --id > /dev/null" Enter
Type "xgt search g__Escherichia --count > /dev/null && clear" Enter
Sleep 8s
Show

Type "xgt --version" Enter
Sleep 1.5s

Type "clear" Enter
Type "# Did a genome's taxonomy change between GTDB releases?" Enter
Type "xgt diff GCA_000005845.2 --from R214 --to R232 -O json | head -18" Enter
Sleep 5s

Type "clear" Enter
Type "# Species representatives of a genus" Enter
Type "xgt search g__Rhizobium --rep --id | head -5" Enter
Sleep 3s

Type "clear" Enter
Type "# How many genomes in a genus?" Enter
Type "xgt search g__Escherichia --count" Enter
Sleep 3s
