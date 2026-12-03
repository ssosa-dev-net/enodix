Security

- The vault locks when the computer locks or goes to sleep, on Windows and
  Linux: **Lock when the computer locks or sleeps** under Preferences,
  Security, on as it starts (it only matters with the vault on). It locks as
  the Lock command does: open sessions stay connected, and a reconnect or a
  new session with a stored login asks for the master password first. Linux
  hears it from logind (systemd); macOS does not lock with the computer yet
  [96].
