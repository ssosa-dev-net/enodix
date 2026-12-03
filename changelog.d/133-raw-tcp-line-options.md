New

- Raw TCP sessions, for a terminal server's raw ports: set a host's protocol
  to `raw` (and its port). The bytes go both ways as they are, with no
  telnet negotiation, no login answers and no break, and the header says
  **Unencrypted**. Jobs and the Files tab leave raw hosts alone, saying why
  [133].
- Two host settings for telnet and raw sessions: **Enter sends** (`enter_sends`,
  `crlf` as before, or `cr`; raw hosts send `cr` unless set) and **Local echo** (`local_echo`: `auto` as
  before, `on` or `off`), for the raw ports that want a bare CR or that echo
  by themselves [133].
