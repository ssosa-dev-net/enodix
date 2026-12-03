New

- ZMODEM, on serial and SSH sessions: send files to a device's `rz` and
  receive them from its `sz`, several at a time, with CRC-32. When a
  device starts `sz` or `rz`, the session offers the transfer and waits for
  a yes; nothing is written before the user starts it and chooses the
  folder. A transfer the device asks to go on with resumes where it
  stopped, and a receive cut short can be kept and resumed, if you tick
  the box for it. A file name the device gives that is not a plain name in
  the folder (a path, `..`, a drive, a Windows device name, characters that
  disguise it) is skipped, and
  no received file replaces one already there [135].
