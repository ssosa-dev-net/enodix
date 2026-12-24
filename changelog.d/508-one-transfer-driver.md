Changed

- Closing a serial session during a file transfer no longer types into the
  device what you typed while the file was moving. SSH, telnet and raw TCP
  sessions already did not [508].
- On a serial or SSH session, the bar of a file transfer shows as soon as you
  start it, also while what you typed before is still being sent [508].

Fixed

- On an SSH session, a file transfer started right after a long paste waits
  until all of it is sent. Part of the paste could go to the device after the
  transfer instead [508].

For contributors

- Serial, SSH, telnet and raw TCP sessions carry a file transfer with the
  same driver (`crates/core/src/session/modem/driver.rs`), and
  `tests/transfer_rules.rs` runs its rules over each of them [508].
