Fixed

- The MobaXterm import skips a serial session saved with only a
  description, such as `(USB Serial Port)`, instead of making a host whose
  port is `(USB`; a serial port the app refuses is skipped the same way
  [255].
- The Ansible import refuses broken YAML with its YAML error even when a
  line of it looks like an INI section (`[a, b]`), and refuses a file that
  is a list of hosts with a message saying what the file should be, instead
  of making a host named `-`. An INI section header may have a comment
  after it [255].
- The Nornir import says so when a host's connection plugins disagree on
  SSH or Telnet [255].
- A host or folder name longer than 245 bytes is refused up front with a
  plain reason, in New host, New folder, Rename and every import, instead
  of failing when the file is written [255].
- When an XMODEM or YMODEM send has had every block acknowledged and only
  the end of the file goes unconfirmed, the transfer says the device may
  have the whole file, instead of saying it stopped answering [255].

For contributors

- The winget job of the Distribute workflow no longer stays green for ever
  if its manifest path is wrong: a 404 counts as "not in winget yet" only
  when the same path rule finds a package that is surely there. Its `curl`
  calls have a time limit [255].
