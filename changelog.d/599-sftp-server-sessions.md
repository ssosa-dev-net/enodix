Fixed

- The temporary SFTP server no longer refuses a third SFTP session on one
  connection after two have ended, as when several `scp` or `sftp` commands
  share a connection. A connection may open 1000 in all [599].
- The temporary SFTP server tells a device why it disconnects it, such as
  that the server was stopped or its time was up. Before, the message never
  went out. A device that does not listen at that moment still sees only the
  connection end [599].
