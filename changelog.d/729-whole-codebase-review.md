Security

- When several programs ask for a login, the questions now come one at a time,
  and a double click on one can no longer answer the next unread [729].
- Masking now also hides: the values of RouterOS and VyOS container variables,
  a mail server login written as `user:password@host`, telegraf tokens, the
  Umbrella token and static WEP key of IOS XE, RouterOS `ah-key`, Huawei
  RSVP-TE keys, password variables of Cisco EEM scripts, and the name of a
  Junos SNMP trap group [729].
- Fill in from devices now leaves out hosts whose NAPALM driver does not check
  the device's host key (Junos, and IOS XR over NETCONF) and says why; NX-OS
  is always asked over SSH, and IOS XR's key is now checked [729].
- The command guard now also asks about `sudo -H reboot`, `sudo --user root
reboot`, `env -u NAME reboot` and the like, which went through unasked
  [729].

Changed

- Large inventories: exporting the inventory, renaming or moving folders,
  checking stored logins, adding thousands of files to a transfer and
  following a big job take much less work [729].

Fixed

- Closing a Files tab while it was still looking up the login no longer logs
  in to the device [729].
- A quiet time or longest command changed while a job was still being planned
  is no longer ignored [729].
- Giving a custom field a name that the host already has says so instead of
  breaking the host's form [729].
- A login or secret that finishes saving after you left its form no longer
  closes the form you opened next [729].
- Changing the first host in a job run's Compare no longer compares a host
  with itself [729].
- A permissions change that finishes after its dialog was closed names the
  right file [729].
- The Proxy box of a secret goes back when the change could not be saved
  [729].
- Overwrite in place and Try anyway can be pressed again when the first try
  was refused [729].
- The config history, Backups and Schedules lists no longer go back to older
  entries, and a cleared neighbour list stays cleared [729].
- Unsaved edits of a new host that took a renamed host's old name are no
  longer lost on Save, and those of a deleted host no longer show up on a new
  host of the same name [729].
- The vault section of the settings no longer shows an old state when the
  vault was locked as it opened [729].
- Moving several hosts no longer changes what you selected while they were
  moving [729].
- On Linux, saved logins work again by themselves after the desktop's keyring
  restarts; before, the app had to be restarted [729].
- The list of workspaces, the saved tab layouts and the settings are no longer
  lost when their file is damaged or cannot be read for a moment: a damaged
  file is kept beside the new one [729].
- One damaged line no longer hides the whole day in Today [729].
- A secret that a password manager returns just as the vault locks is no
  longer kept in memory [729].
- On Windows, an old Python environment folder that is a junction is now
  removed properly, and what it points to stays [729].
- A paste that waits more than 30 minutes for a device's prompt goes on, even
  if you paste elsewhere meanwhile [729].
- A last workspace that is slow to open at the start no longer replaces the
  one you opened meanwhile [729].
- If the list of workspaces cannot be saved, the workspace still opens and
  says so [729].
- Keyboard shortcuts no longer stop working when a tab leaves the window while
  you are asked about closing it [729].
- The host you chose in the palette stays chosen when the workspace changes on
  disk, so Enter no longer connects to another one [729].
- Legacy crypto ticked for one device in Quick connect no longer stays on for
  the next address from the palette [729].
- If one session cannot leave when you dock all back, the others go on working
  in their window, and the reason is shown [729].
- A session still opening when its window closes no longer stays connected
  unseen [729].
- In session windows, shortcuts follow the letter on the key on Dvorak and
  AZERTY keyboards, as in the main window [729].
- On Linux, a schedule that systemd refuses no longer leaves unit files behind
  that could run it later [729].
- A download that cannot reopen its partial file when it resumes now keeps
  offering to go on from it [729].
- When renaming a job fails for one of its schedules, the others go back to
  the old name too [729].
- A configuration version that cannot be written no longer leaves an empty
  version in the history, and a backup that was saved is no longer reported as
  failed over a small note beside it [729].
- On Windows, typing `C:` in the local pane opens the drive's root [729].
- On Windows, removing a schedule now says so when Task Scheduler cannot be
  asked, instead of reporting success while the task stays [729].
- Fill in from devices works for many hundreds of hosts at once on Windows
  [729].
- In the Python package, an empty `hosts` list is now an error instead of
  meaning every host, and the Nornir inventory accepts a generator as `hosts`
  [729].
- The Ansible import reads ranges with a step, such as `web[01:09:2]` [729].
- Several `--tag` filters for NetBox or Nautobot now give the devices with any
  of the tags, as the help says [729].
- Saving a workspace file that is a symbolic link changes the file it leads to
  and keeps the link, and a save keeps the file's permissions; a link to a
  file outside the workspace is not written [729].
- An import no longer writes jump hosts that form a loop through hosts already
  in the workspace; those rows fail with the reason [729].
- When two rows of an import are the same existing host, the second fails and
  names the first instead of overwriting it [729].
- The PuTTY import reads session names correctly when the registry key holds
  letters such as İ [729].
- A device that never answers when enodix asks for a second channel no longer
  blocks backup on login and later channels: after the connect timeout it
  counts as a refusal [729].
- On Linux, a telnet device that stops reading for a while (a busy console, a
  paused screen) no longer loses its session [729].
- The terminal no longer shows a stray `OO` after a file is received with
  ZMODEM [729].
