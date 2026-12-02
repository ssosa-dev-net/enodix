New

- **Session logs say what they are.** Each log starts with the host's name and
  id, address and port, protocol, jump hosts, the device user name, your
  operating system user and computer name, the app's version and the start time
  with its zone, and ends with the end time and why the session ended (closed
  by you, closed by the device, or lost). A reconnection is still a new file.
  The new `log_header` setting turns the header and footer off for a host or a
  folder, and `log_time_zone` (`local`, `offset` or `utc`) puts the zone on the
  times before each line when `log_timestamps` is on. Without them, lines are
  stamped as before; only the header and footer are new [150].
