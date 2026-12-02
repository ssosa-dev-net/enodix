Fixed

- A session in a tab that is not shown no longer stops after about 1.25 MiB
  of output: it keeps being read and logged for as long as it runs, its
  keepalives and port forwards carry on, and when the tab is shown the
  terminal has the last of the output, as much as its scrollback holds, in
  the right state (a full-screen program, its colours and modes) [102].
