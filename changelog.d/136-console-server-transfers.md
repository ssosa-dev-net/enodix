New

- **Send file…** and **Receive file…** now work through a console server:
  XMODEM, YMODEM and ZMODEM run over telnet, raw TCP and SSH sessions, not
  only on a serial line (SSH had ZMODEM alone). Over telnet the session asks
  for the BINARY option while the transfer runs, so every byte passes
  unchanged, and says so when the console server refuses it [136].
- XMODEM and YMODEM receives are bounded as ZMODEM's are: 1 GiB in all and
  16 MiB kept free on the disk. YMODEM asks before it takes more, or more
  than 100 files; XMODEM, which says no size, stops [136].

Fixed

- A file transfer cut short by a lost connection or an unplugged serial
  adapter now says that, instead of "cancelled" [136].
- A file transfer started right at a device's login question on a serial
  session no longer has the username typed into the console after it
  [136].
- Closing an SSH session during a file transfer now tells the device to
  stop, as telnet and serial sessions do [136].
