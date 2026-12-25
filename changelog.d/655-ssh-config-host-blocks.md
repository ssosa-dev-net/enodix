Fixed

- Importing an SSH config with thousands of `Host` blocks is much
  faster: the time grew with the square of their number [655].
