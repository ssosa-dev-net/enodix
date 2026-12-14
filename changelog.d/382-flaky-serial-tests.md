Fixed

- An XMODEM, YMODEM or ZMODEM transfer on a serial port could stop for 10
  seconds and ask for a block it already had; a YMODEM batch from lrzsz's
  `sb` then failed when the next file began [382].
- A serial session could say it had closed a moment before its port was
  free again, so opening the port at once was sometimes refused as in use
  [382].
- Open with the system ssh could leave out the outdated algorithms on a busy
  computer, when asking the client what it supports took more than 10
  seconds in all, and the client then failed to negotiate [382].

For contributors

- `serial_lrzsz.rs` shows what lrzsz said when it fails and requires a clean
  transfer to need no retry; the virtual serial port takes a moment to
  close, and the test server's ZMODEM device records what it saw before its
  prompt returns [382].
