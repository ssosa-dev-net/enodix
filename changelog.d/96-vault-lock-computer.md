Security

- The vault locks when the computer locks or goes to sleep, on Windows and
  Linux: **Lock when the computer locks or sleeps** under Preferences,
  Security, on as it starts (it only matters with the vault on). It locks as
  the Lock command does: open sessions stay connected, and a reconnect or a
  new session with a stored login asks for the master password first.
  Windows counts switching user and a remote desktop disconnected as a
  lock; Linux hears it from logind (systemd), as GNOME and KDE tell it;
  macOS does not lock with the computer yet [96].
