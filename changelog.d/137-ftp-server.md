New

- A temporary FTP server, beside the TFTP and SFTP servers, for old devices
  that copy a file only over FTP (`copy ftp: flash:`): **FTP server** in the
  palette starts it for one folder, on one address, for a limited time (30
  minutes unless set), answering only the devices of open sessions unless
  told otherwise. FTP is not encrypted, and the panel says so. Each start
  makes its own user name and password, never stored; there is no anonymous
  login. Passive transfers use TCP ports 28021 to 28036, which a firewall
  must allow beside the server's own; a data connection only ever goes to
  or comes from the device's own address. It is read only unless new files
  are allowed (never replacing one), never changes a file in ASCII mode and
  warns when a device uses it, and shows in the status line with **Stop**
  while it listens. No workspace, job or script can start it [137].
