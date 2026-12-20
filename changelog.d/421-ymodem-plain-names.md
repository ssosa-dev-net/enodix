Security

- A YMODEM receive now checks each file name the device gives by the same
  rule as ZMODEM, the TFTP server and the Files tab: a name with a folder
  in it, a Windows device name, or a character that shows as nothing or
  turns the text around (U+202E can make `cfg.exe` read as `exe.gfc`) is
  skipped and listed on the bar in ZMODEM's words, and the rest of the
  batch still comes. A name with folders in it used to keep only its last
  part [421].
