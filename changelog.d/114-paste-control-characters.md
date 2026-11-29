Security

- The paste question no longer hides what is sent. Control characters
  (escape sequences, backspaces) are shown as marks such as `^[` and `^H`, a
  paste that holds them always asks on any host, and the bracketed-paste end
  marker is removed from it so it cannot end the terminal's paste early.
  A carriage return on its own, which hid the start of a line on the card,
  is drawn as `^M` and a line break, and the invisible and right-to-left
  controls (zero-width characters, the byte order mark, `U+202E` and the
  like) are shown as `\u{..}` marks and ask too [114].
