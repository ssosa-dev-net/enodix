New

- What is sent to devices outside a session's log is now in the record of
  hashes beside the session logs: the start of a job, each host's result, its
  end, a snippet's steps, confirmed pastes, scripts in sessions, and approvals
  given or taken back. It is one line each, with who did it, and without
  output or secrets. **Check the logs** and `enodix-cli logs check` name a
  kept job run that was changed or is missing. The syslog server and the copy
  of the logs get these lines too, from the app and from `enodix-cli run` and
  `backup` [495].
- A job run that was deleted, by hand or by its age, is a line in that record,
  so the check lists it and does not miss it [495].
