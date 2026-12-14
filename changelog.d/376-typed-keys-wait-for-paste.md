Fixed

- A key typed while a paste or a mapped line is still being checked no
  longer reaches the device before it: it waits and goes right after that
  paste, or is dropped, and the terminal says so, if the paste is not sent.
  Keys that wait more than a second are said on the terminal, and Ctrl+C
  then cancels the paste they wait for [376].
