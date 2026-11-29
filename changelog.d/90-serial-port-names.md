Security

- A serial port setting can only be a port's name: `COM3` or `\\.\COM3` on
  Windows, a terminal device under `/dev/tty*`, `/dev/cu*`, `/dev/pts/` or
  `/dev/serial/` on Linux and macOS. A workspace could set a network path,
  which Windows would open (signing in to that server) when you connected,
  or any file on Linux. Anything else is a problem of the workspace file,
  and is refused again when a session opens, quick connect included [90].

Security

- Python started by the app (the interpreter check, the setup) no longer
  runs in the system's temp folder, from which it would import a module
  another user of the computer left there; it runs in a new folder only you
  can write [90].
