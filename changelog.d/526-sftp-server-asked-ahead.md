Fixed

- A script that fetches a file from the temporary SFTP server with Paramiko
  no longer stops at 2 MB and hangs: a client may ask for a whole file before
  it reads the first answer. A connection that takes nothing of what it asked
  for in a minute is closed, gives its place back, and the log says why [526].
