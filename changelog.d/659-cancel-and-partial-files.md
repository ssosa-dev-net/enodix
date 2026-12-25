Fixed

- Closing a telnet or raw TCP session during a file transfer reads what the
  device still says, for two seconds at most, before the connection is dropped.
  A device that was just answering could lose the cancel and wait for its own
  timeout [659].
