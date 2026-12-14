Fixed

- A control character you wrote in a key mapping (`^U` to clear a
  half-typed line, `^C`, an Escape) no longer makes the mapped line ask on
  every host; on a production host it still asks. Keypad Enter (`\eOM`)
  ends a pasted line like `\r`, so it asks where a line with its Enter
  does. The command guard now also reads a line as the device may run it,
  behind `^U`, `^C`, an Escape or a rubbed-out character, and checks a
  line ended by a control key such as `^Z` or `^O`, for every paste:
  `^Ureload` is named as `reload` [375].
