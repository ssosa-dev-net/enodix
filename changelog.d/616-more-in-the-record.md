New

- The record of hashes beside the session logs now also tells of the config
  backup made as you log in, of what the Files tab changed on a device (files
  sent, saved in the editor or deleted, folders made, names and permissions),
  and of a yes for one session to forward the SSH agent or open a port forward.
  A file sent has its SHA-256 there; what was typed in the editor has none
  [616].

Fixed

- The record could miss for good that the app deleted a job run, and **Check the
  logs** then called the run missing: when the log folder was away for more than
  a year, or when a write to a share failed although it had arrived [616].
