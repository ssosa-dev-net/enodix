Fixed

- Importing an SSH config with thousands of `Host` blocks no longer takes
  minutes: the time grew with the square of their number [655].
