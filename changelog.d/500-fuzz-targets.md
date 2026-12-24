For contributors

- The parsers of what a device sends (telnet options, XMODEM, YMODEM and
  ZMODEM, answers to SCP and SFTP, the text of session logs) have fuzz
  targets, run with `npm run fuzz` and every night by a new workflow. Property
  tests check that a planted secret is never in a masked configuration, and
  that a guarded command is found with extra blanks or control characters in
  it [500].
