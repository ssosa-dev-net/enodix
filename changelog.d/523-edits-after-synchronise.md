Fixed

- **Synchronise** no longer misses a file that was edited right after it was
  copied, while the rest of the run went on. The file used to get its old time
  back when the run ended, so the next comparison called both sides the same.
  Each copy now gets its time before it is put in place, and a later edit
  shows [523].
- A file edited while it is copied over SFTP no longer passes the time of that
  edit on to the copy: the copy keeps the time from before it began [523].
