New

- The app keeps a record of the session logs beside them: a chain of
  SHA-256 hashes, one file per day in the log folder's `integrity` folder.
  **Check the logs** (Preferences, Session logs) and `enodix-cli logs check`
  compare the logs with it and name each one that is missing, changed or
  added. The record is not signed, so it does not find a change by someone
  who rewrote it too: keep the hash the check prints somewhere else and give
  it to a later check with `--expect`, which also names each older log that
  the record says was moved, finished or deleted since [154].

Changed

- Closing the app finishes the logs of the sessions still open (what waited
  to be written, and the lines saying when and why they ended), waiting at
  most 3 seconds. Before, they could stop in the middle [154].
- The trust page says plainly that session logs, job results and config
  backups are not encrypted by the app, and that this is left to BitLocker
  or LUKS [154].
