Fixed

- A key typed while a paste or a mapped line is still being checked no
  longer reaches the device before it: it waits and goes after the paste,
  or is dropped, and the terminal says so, if the paste is not sent [376].
