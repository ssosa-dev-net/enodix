Fixed

- **Ctrl+Shift+6** (Ctrl-^, Cisco's escape that stops a ping or a
  traceroute) sent nothing in a terminal; it now sends 0x1E, like Ctrl+6,
  on any keyboard layout [99].
