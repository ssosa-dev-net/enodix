New

- The Files tab has Permissions… on each row of an SFTP device: it shows the file's mode as a read, write and execute grid and as octal, with its owner and group (shown, not changed), and sets a new mode with a production host asking first and a refusal shown in place; over SCP the tab says permissions cannot be changed. Uploads and downloads now keep the file's modification time (SFTP setstat, the local file's time, `scp -p` over SCP), with a Keep file times switch in the tab, on by default, and a note on the transfer when a device or disk would not take it [167].
