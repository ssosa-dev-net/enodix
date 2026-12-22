Security

- The command guard asks about a command with a tab inside a word. After an
  ambiguous start of a word, Cisco IOS leaves the line as it was at a tab,
  so a pasted `re`, tab, `load` and Enter ran `reload` with no question. A
  line with tabs is now also read without them, on every host. A pasted table
  or an indented configuration asks nothing for its tabs, unless the first
  cells of a row join up into such a command [462].
- An anti-idle text that runs a guarded command only when it is typed again
  is never sent, nor asked about: `"load\rre"` left `re` on the line, and
  the next interval completed `reload` [462].
