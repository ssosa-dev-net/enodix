Fixed

- The temporary SFTP server's log no longer says **Sent** for a file the
  device gave up on, or that could not be read: it says how many of how many
  bytes were read, and why a read failed [527].
- OpenSSH's `scp` (version 9 and later) no longer reports a failure after a
  good copy from or to the temporary SFTP server [527].
- A device gets all three passwords the temporary SFTP server allows on a
  connection: asking how it may log in, as OpenSSH does first, no longer
  counts as one [527].
