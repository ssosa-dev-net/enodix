New

- **Send file…** and **Receive file…** now work through a console server:
  XMODEM, YMODEM and ZMODEM run over telnet, raw TCP and SSH sessions, not
  only on a serial line (SSH had ZMODEM alone). Over telnet the session asks
  for the BINARY option while the transfer runs, so every byte passes
  unchanged, and says so when the console server refuses it [136].

Fixed

- A file transfer cut short by a lost connection or an unplugged serial
  adapter now says that, instead of "cancelled" [136].
- A file transfer started right at a device's login question on a serial
  session no longer has the username typed into the console after it
  [136].
