Security

- Known host keys: an entry under a hashed name (`|1|salt|hash`, what
  `ssh-keygen -H` and `HashKnownHosts yes` write) now counts. Before, a
  file copied from `~/.ssh/known_hosts` looked trusted and was not, and a
  changed key under such an entry was shown as a first connection, not as a
  change. Copies of the app that remember keys at the same moment now take
  turns on a lock file (`known_hosts.lock`), so none loses another's key; a
  copy that hangs while saving makes the others' saves fail after 30 seconds
  ("could not get the lock"), rather than stalling them. A host name with
  `[` or `]` is no longer remembered: `[a]:2222` at port 22 shared the entry
  of `a` at port 2222. A device with keys of several types is asked for the
  type already trusted first, so one that gains an Ed25519 key in an upgrade
  is no longer shown as changed [128].
