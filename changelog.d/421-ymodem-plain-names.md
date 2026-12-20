Security

- A YMODEM receive now checks each file name the device gives by the same
  rule as ZMODEM, the TFTP server and the Files tab, and skips a name that
  fails it instead of cleaning it up. Skipped are a name with a folder in
  it, with `:` or one of `<>"|?*` or a control character, that starts with
  a blank or ends in a dot or a blank, a Windows device name, a name over
  236 bytes, and a character that shows as nothing or turns the text
  around (U+202E can make `cfg.exe` read as `exe.gfc`). Each one is listed
  on the bar in ZMODEM's words, and the rest of the batch still comes.
  These names used to be saved under a cleaned name: `flash:config.text`
  as `flash_config.text`, `NUL.txt` as `_NUL.txt`, and a name with
  folders as its last part. Rename such a file on the device before
  sending it [421].
