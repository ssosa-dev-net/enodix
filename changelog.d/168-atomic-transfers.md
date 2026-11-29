Fixed

- A failed or cancelled file transfer no longer loses the file it was
  replacing. An SFTP upload is written under a hidden name beside the target
  and put in place when whole, and the old file is never deleted first: it is
  renamed aside, the new one renamed in, then the old one deleted, and a
  failure in between puts it back or names where both files are. A device
  that cannot rename at all is found out before a byte is sent, and the
  Files tab asks before it overwrites in place. The replacing file keeps the
  old one's permissions. A download is written to a `.part` file and renamed.
  An SCP upload still writes to the final name, since SCP cannot rename, and
  says so [168].
