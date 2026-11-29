Fixed

- Multi-send: a member that connects or joins while a line is being typed
  (an automatic reconnect, a slow login) no longer receives the rest of it
  (`ip route ...` for `no ip route ...`). It waits for the next line, after
  Enter or Ctrl-C or a three second pause, and its header says so [118].
