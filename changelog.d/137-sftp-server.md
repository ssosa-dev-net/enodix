New

- A temporary SFTP server, beside the TFTP server, for devices that copy a
  file over SFTP (`copy sftp: flash:`): **SFTP server** in the palette starts
  it for one folder, on one address, for a limited time (30 minutes unless
  set), answering only the devices of open sessions unless told otherwise.
  Each start makes its own user name, password and host keys, shown in the
  panel and never stored; it serves SFTP only (no shell, command, `scp` or
  forwarding), read only unless new files are allowed (never replacing,
  renaming or removing one), and shows in the status line with **Stop**
  while it listens. No workspace, job or script can start it [137].
