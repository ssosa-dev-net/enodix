Fixed

- A control character you wrote in a key mapping (`^U` to clear a
  half-typed line, `^C`, an Escape) no longer makes the mapped line ask on
  every host. Production still asks, and the command guard now reads a
  line as the device runs it, behind `^U`, `^C`, an Escape or a
  rubbed-out character, for every paste: `^Ureload` is named as
  `reload` [375].
