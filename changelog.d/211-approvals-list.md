New

- Preferences lists every approval kept on this computer, for every
  workspace: platform definitions, backups on login, proxy commands,
  forwarded agents, port forwards, anti-idle texts, CA files, log folders
  and retentions that delete. Each says what it covers and when you gave it
  (one given in an earlier version says that its date is not recorded), and
  can be taken back, alone or all at once. The question comes back at the
  next connection, job or backup; a session already open keeps its forwards,
  forwarded agent, proxy command, anti-idle text and log folder until it
  ends [211].

Changed

- An "always" answered in a tab is looked up again each time that tab
  reconnects, so taking it back counts there too [211].
- So are a suggested log folder and the login questions of a workspace's
  platform definition, also in a duplicated tab and in one whose workspace
  is no longer open. Whether old logs may be deleted is looked up before each
  deletion, a definition's checksum command before each upload's check, and
  its login questions before each answer, also on a console that was silent
  until then. If the approvals cannot be read at that moment, or as the tab
  opened or reconnected, the session waits about 3 seconds for them, then
  says why it did not answer [211].
- When another copy of the app hangs while it saves an approval, this one
  waits a few seconds, not 30, before it says that the approval could not be
  saved [211].
- Taken back while a job runs, the approval of a platform definition is gone
  for every host still waiting: for its place, for a serial port or for a
  secret manager. No command and no file goes to such a host [211].
- Saving a platform definition in the app approves it on this computer as
  you saved it, when it is new, or when the version you opened and the one it
  replaces are the built-in one or were already approved here, so your own
  definitions no longer ask at the next job. An edit to a definition someone else wrote and
  you have not approved is saved without approving it, and pre-flight asks
  as before. The tab says which after each save [212].

Fixed

- Two windows or programs saving an approval at the same moment no longer
  lose one of them, and what a newer version of the app wrote in the
  approval files is kept [211].
