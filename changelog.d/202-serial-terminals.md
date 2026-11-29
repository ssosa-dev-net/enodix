Security

- A serial port setting can no longer be `/dev/tty` (the terminal the app was
  started from), a Linux virtual console (`/dev/tty0` to `/dev/tty63`, or any
  `/dev/tty` followed by digits only) or `/dev/pts/ptmx`: they are terminals but
  no serial ports, and a shared workspace could have made a serial session read
  your keystrokes or write into your shell. A port name is also limited to 256
  characters. Such a setting is a problem of the workspace file, and is refused
  again when a session opens [202].
