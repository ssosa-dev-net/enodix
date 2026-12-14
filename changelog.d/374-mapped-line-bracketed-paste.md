Fixed

- A key mapped to a command and its Enter runs it again on a command line
  that turned bracketed paste on (bash, vtysh, SR Linux's sr_cli): after
  the paste checks, its line is sent without the bracketed-paste markers,
  as the key would type it, instead of landing on the command line
  unrun. A production host still asks, and the multi-send group still
  gets one question [374].
