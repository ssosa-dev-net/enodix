Fixed

- The temporary SFTP server no longer refuses a third SFTP session on one
  connection after two have ended, as when several `scp` or `sftp` commands
  share a connection. A connection may open 1000 in all [599].
- A device that the temporary SFTP server disconnects is told why: the
  server was stopped, its time was up, the device did not log in in time or
  it took no answers [599].
