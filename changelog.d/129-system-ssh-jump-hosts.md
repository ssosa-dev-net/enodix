New

- **The system ssh tab reaches hosts behind jump hosts.** A host behind a
  jump host is no longer refused: the app connects the jump hosts itself,
  with its own host-key checks, revocations and credential profiles, and
  the computer's `ssh` goes through a tunnel to the device, checking the
  device's key as before. The tunnel listens on `127.0.0.1` for one
  connection and closes with the tab. **Open with the system ssh** is
  offered in session windows too: the tab opens in the main window [129].
