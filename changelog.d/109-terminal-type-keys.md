New

- The `terminal_type` of a host now decides its keys: on `vt100`, `linux` and
  `ansi` hosts the function keys, Home, End, Insert, Page Up, Page Down and
  the keypad (in application keypad mode, on `vt100`) send what that type's
  terminfo has (a key it has no entry for sends what xterm does). `xterm` and
  `xterm-256color` are unchanged, and each member of a multi-send group gets
  the bytes of its own type [109].
