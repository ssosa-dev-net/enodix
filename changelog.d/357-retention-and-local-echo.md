Security

- A workspace's retention settings (`backup_keep_versions`,
  `backup_keep_days`, `log_keep_days`) no longer delete config history or
  session logs on your computer until you allow the value for that host:
  the host's settings ask, with how much would be deleted, and the backup
  says why nothing was. Deleting by days also stops when one pass would
  delete more than half of a host's versions, or when the clock reads past
  the newest version by more than the days kept. It says why and asks before
  deleting that exact number [357].
- With local echo on, the session header says so, and what you type while the
  device's last line asks for a password is neither shown nor logged [357].
