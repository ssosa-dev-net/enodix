# Files on a device

Moving a file to or from a device (a software image onto flash, a config
or a tech-support bundle off it) without a second tool: the app already
has the device's address, login, jump hosts and legacy-crypto setting, and
knows which hosts are production.

![The Files tab on a device, with its listing and transfers](../images/files.png)

There are two ways in: the **Files tab** of one host, and **Send file…**,
a job that sends one file to many hosts, and **Fetch file…**, its
counterpart. They work over SSH only (not telnet, not raw TCP, not serial,
not a quick connection). The Files tab of a raw host says so rather than ask
for a login.

## The Files tab

**Files** on a host's details sheet, in the tree's context menu and in a
session's menu (or its tab's menu) opens a tab named "Files" and the
host's name, beside the terminals, in the window you asked in. Asked from
a session window (its session's menu, or its tab's menu), the tab opens in
that window, with the same local pane, editor, permissions, settings and
transfers as in the main window. Closing a session window (or quitting the
app) while its Files tab has transfers running or text edited and not saved
asks first, as closing the tab does. Two Files tabs to one host, one in each
window, are two connections that share the host's limit of transfers at once
(see **At once**). Closing one of them leaves the other's transfers running:
a transfer keeps the connection it runs on until it ends, and the other
tab's waiting ones go on over its own connection. A Files tab is not kept when you save a layout, and
switching workspace closes the Files tabs of every window, whichever way you answer about the sessions.

The tab makes a connection of its own, the way a terminal would: the
host's credential profile, its jump hosts, its legacy-crypto setting and
timeouts. Nothing is asked when the profile is stored and the keys are
trusted. A host with no stored profile asks for the username and password
in the tab; an unknown or changed host key is asked there too, with the
same choices as in a terminal. A jump host the app is connected to already
is not logged in to again
([shared connections](sessions.md#shared-connections-to-jump-hosts)). An open terminal on the same device is not
touched by a transfer.

### A device with SFTP

The tab shows the device's files: folders first, then files by name,
hidden files included, each with its size, time and permissions.

- It starts in the folder where files belong on the host's platform (see
  [Where files belong](#where-files-belong)), or else where the login
  lands.
- The path box takes an absolute path, or one from the folder shown. A
  folder's name opens it; there are Up, Refresh and New folder, and Rename
  and Delete on each row (a file or an empty folder).
- **Upload** opens a file dialog (several files), or drop files from
  Explorer on the tab. They go into the folder shown.
- Tick files and **Download** puts them in a folder you pick; the next
  download starts there.
- **Drag a name out of the tab** to download it where you let go: the
  desktop, a folder's window or, on Windows, another program that takes
  files. Dragging a ticked file takes every ticked file along, and a
  folder's name takes the folder with everything in it, one folder at a
  time. No file is fetched before you let go (on Windows a folder's list is
  read as you drag it), and Esc gives the drag up. See [Dragging files out](#dragging-files-out).
- **Edit** on a file opens it in a text editor in place of the listing
  (over SCP, where there is no listing, type the path in Fetch a file and
  press Edit). The editor opens text files up to 1 MiB and refuses a binary
  file, text that is not UTF-8 or UTF-16 with a byte order mark, and a file
  over the limit, each with its reason, so a file is never opened in a way
  that would change its bytes. The file passes through a scratch folder in
  the app's own local data folder (its `edit` folder), removed
  as soon as the file is read or written; one an app crash left behind is
  removed the next time the app starts, once it is a day old. The file's encoding (UTF-8 with or without a
  BOM, UTF-16) and line ending (LF, CRLF or CR) are kept when it is saved;
  a file that mixes endings says so and is saved with the commonest one.
  **Save** (or Ctrl+S) writes the file back through the transfer engine,
  the same way an upload does: under a temporary name, then renamed over the
  old file, so a failure leaves the old file as it was. A device that cannot
  rename, and every device reached over SCP, can only be written directly: a
  failure part-way would leave the file partly written. The editor says so
  before you save (SCP), or asks first (an SFTP device that refuses the
  rename: **Write directly**). If the file changed on the device since you
  opened it (its size or modified time, or over SCP, which cannot say, its
  contents read again), Save asks before it overwrites it, Cancel first;
  nothing is written until you say **Overwrite**. A save that waits behind
  other transfers looks again when its turn comes, and over SFTP once more
  just before it replaces the file, so a change made meanwhile brings the
  question too. A file that is gone from the device brings it as well, and
  **Overwrite** writes it again. Over SCP a device may refuse to give the
  file back in words the app does not know; Save then asks with those words,
  as nobody can say whether the file changed. When a changed file can also
  only be written directly, each question comes once. A file opened through
  a link is written where the link leads, and the link stays; an SFTP device
  that does not say where it leads, or that takes no new file from your login
  in that folder, is asked about with **Write directly**.
  On a device that passes a link off as a plain file, the link is replaced.
  A production host asks
  before every Save. A permission denied or a full disk shows in the editor
  and your text stays. **Close** with unsaved text asks before it drops it,
  and so do closing the Files tab, quitting the app and switching workspace.
- **Permissions…** on a row shows the file's or folder's mode as the
  device says it: a grid of read, write and execute for the owner, the group
  and others, and the same as four octal digits (`0644`), with the owner and
  group above it. Owner and group are shown only; nothing here changes them.
  Tick boxes or type the octal and **Set permissions** sends the new mode
  (SFTP's `setstat`); the tab then says what the device holds, which is not
  always what you asked (a file system that has no modes keeps its own), and
  the listing's Permissions column is read again. The setuid, setgid and
  sticky bits are kept as the device has them unless you type them into the
  octal. A production host asks once more, Back first. A refusal (permission
  denied, no such file) shows in the dialog, which stays open. Over SCP there
  is no row and no action: the tab says that permissions cannot be changed
  on a device that offers transfer only.
- **Keep file times**, in the tab's header and on as it opens, gives each
  finished SFTP transfer its source's modification time: an upload sets the
  file's time on the device with `setstat`, and a download sets the local
  file's time to the device's. SFTP keeps whole seconds. A device or a disk
  that refuses leaves the file with the time of the transfer, and the
  transfer's row says so. The choice is the tab's: it holds while the tab is
  open and across a reconnect, and starts on again with the next tab. It
  applies to the files of a folder upload or download as well; **Synchronise**
  keeps times whatever is chosen here. It does not apply to the
  editor's saves (which write a scratch file). It does not touch a file's
  mode: an upload keeps the mode of the file it replaces, as before, and a
  new file gets the device's default. Over SCP nothing is asked of the device
  unless you tick **Send file times over SCP** (off as the tab opens): the
  app then runs `scp -p`, an upload sends the time before the file and a
  download takes the time the device sends. Some devices' `scp` refuse that
  flag and the transfer then fails: leave it off for them. An SCP upload says
  the time was sent, since SCP cannot say whether the device kept it. A
  time the device sends that this computer cannot hold or read (out of
  range, negative, not a number) is left out: the file comes with the time
  of the transfer and its row says why. A device that answers outside SCP
  (a second time line, a line of more than 8 KiB) fails that one transfer
  with the reason, and the host's next transfer runs.
- **Local pane** shows a folder of this computer beside the device's
  listing, starting in your home folder. Its path box takes an absolute
  path or one from the folder shown; a folder's name opens it, and there
  are Up, Refresh and, on Windows, a Drive list. Tick files in it and
  **Upload** sends them into the folder shown on the device; tick files on
  the device and **Download here** (or the tab's Download) puts them into
  the folder the pane shows, with no folder to pick. They are the same
  transfers as the others, so a name already there (on the device for an
  upload, in the folder for a download) is asked about first and nothing
  is replaced before you say Replace, and a production host asks before
  an upload. The pane lists again when a transfer ends. Hide it with the
  same button. Links are listed as what they point to; names that are not
  text are not shown, and the pane says how many. A folder is opened, not
  sent: use Upload folder for that.
- **Upload folder** sends a whole folder, with everything in it, into the
  folder shown (it goes to `<folder shown>/<its name>`); a folder's row has
  **Download**, which brings the folder and everything in it into a folder
  you pick. Nothing moves first: the tab asks with the number of files and
  folders and their total size, what it will leave out and why (a link is
  never followed, and a name from the device that cannot be one local file
  is skipped), and the device's free space where it says it. A download also
  names the hidden files and folders it brings (names with a leading dot),
  since programs read their settings from some of them, and leaves out what a
  program acts on by itself: a `.git` folder or file inside the one you
  download, and shortcuts and folder settings of Windows (`.lnk`, `.url`,
  `desktop.ini`). Download such a file by itself if you want it. Each file
  then
  goes as any transfer does (same-name files are replaced, the checks of an
  upload on the device and of the free space apply). A download replaces only
  the files that are there as it starts: a name that another download is on its
  way to, or that something took meanwhile, stays, and the file is saved under a
  numbered name, which the row says at the end. The folder is one row,
  not one row per file: it counts the files as they end, has **Cancel
  folder** (files not begun never start, the running one stops), and the
  listing is read again every few seconds, not at every file. A file that
  fails does not stop the others: when all have ended the row says how many
  went, how many failed (the first ones listed with their reasons, with the
  count) and what was skipped. A single failed file of a folder cannot be
  resumed; a folder that stopped partly sent starts over (the app keeps the
  latest 64 ended transfers to resume, so a folder run is not one of
  them). Names on the device that differ only in capital letters (`A.txt`
  and `a.txt`) would be one file on Windows and macOS, so the second is
  skipped; names that are not valid text are skipped; nothing is written
  through a link or junction already in the folder you chose.
- **Synchronise…** compares a local folder you pick with the folder shown
  (both must exist; it needs SFTP, not SCP) and brings them level. You choose
  the direction first:
  - **Mirror up** makes the device's folder match the local one: new files
    and files that differ go up.
  - **Mirror down** makes the local folder match the device's.
  - **Both ways** copies what is on one side only to the other and, for a
    file on both that differs, the newer one. It never deletes. A file whose
    size differs but whose time is the same on both sides is left alone and
    listed, because nothing says which is right.

  A file counts as the same when its size is and its time is within two
  seconds (devices keep whole seconds, and some disks two). A mirror
  overwrites a file that differs even when the target's is the newer one,
  whatever the sizes; the dialog counts those on a line of their own and lists
  them apart ("will replace a newer file on the other side"). Before anything moves
  the dialog lists what would be copied each way with the sizes, the folders
  that would be made, what is the same, and what is left alone and why (links
  are never followed, copied or deleted; names that differ only in capital
  letters or in how an accent is written (a composed and a decomposed é), names
  that cannot be local files and a file on one side where
  the other has a folder are left alone; so is, unless you mirror up, a `.git`
  folder or file, a shortcut or a `desktop.ini` that the device has).

  **Clocks.** Which file is newer is read from the modification times, so
  both ways trusts the clock of the device as much as this computer's. The
  app cannot read a device's clock over SFTP, but it looks at the times: when
  the device has a file dated before 2000 (a clock never set), or most of the
  files on both sides (at least three) have times more than an hour apart,
  the plan shows a warning above the lists, and the copy waits until you tick
  "Yes, the clocks are right". Check the device's date before a both-ways
  run (the dialog says so too). A mirror does not depend on it, except for
  the warning about replacing a newer file.

  **Failed uploads.** A file on the device whose upload failed its checksum,
  or was cut short while it was written over the old one in place,
  is never copied from the device, whatever its time says. A mirror up sends
  it again. Both ways does too, unless the file was written to on the device
  since: then, as in a mirror down or when there is no local file, it is
  listed as left alone. Send it again, or delete it on the device. Not known
  is a file that was cut short behind a link the device does not resolve. A file
  whose upload is still being checked is left alone too, in every direction,
  and so is one whose check was cut short because the app closed: send it
  again yourself, or delete it.

  **Partial files.** The hidden partial file a cancelled or failed transfer
  kept (`.<name>.part` here, `.<name>.part-<digits>` on the device) is never
  copied either way nor deleted: the plan lists it as left out. A mirror
  does not delete the folder that holds one either. A hidden file of your
  own with the same shape of name (such as `.config.part`) cannot be told
  from one and is left out too.

  **Each copy is checked as it starts and before it is put in place.** A
  large synchronisation runs for a while. Just before each copy starts, and
  again just before the copied file replaces its target, the target is
  looked at again; if it changed since the comparison (you edited the local
  file meanwhile), it is not overwritten: the copy is removed, its row says
  Skipped and the summary lists it as skipped. A mirror then deletes
  nothing, as when a copy fails.

  **Deleting is off.** A mirror leaves files that exist only on its target
  where they are and says how many. Tick "Also list what a mirror would
  delete" to see them (both ways cannot delete); even then the dialog's
  "Yes, delete these as well" box is unticked, and the copy button only
  deletes when it is ticked ("Copy and delete"). Deleting happens last, only
  when every copy went through (one failed or cancelled copy, or one skipped
  because its target changed, holds all deletions back, and the summary says
  so), and each file only if it is
  still as it was when compared and no folder on its way has become a link (on
  this computer or the device) since; a copy is made only if the file it would
  replace is still as it was when compared; a folder is removed only when it is empty.
  Deleted files are gone: there is no bin. Files copied keep the time of the
  file they came from, so comparing again right after finds nothing to do (a
  device that refuses to set times makes the next run copy those files
  again). That time is the one the file had when its copy began, set before
  the copy gets its name (on a device that cannot rename, right after the last
  byte): a file edited on either side during or after its
  copy shows in the next comparison. The run is one row, like a folder's, with Cancel folder and a
  summary that counts the deletions. Cancel stops the copies and deletes
  nothing.
- Above the listing the tab shows the **free space** of the folder shown
  ("16 MiB free of 64 MiB"), read again after each listing and each transfer.
  Only a device that offers OpenSSH's `statvfs` extension can say it; any
  other (a switch with SFTP that has no such extension) shows "Free space:
  the device does not say". The app runs no command of its own accord to find
  out, and never guesses. On Cisco IOS and IOS-XE over SCP, **List files**
  (below) shows the free space that `dir` prints.
- An upload of a new file larger than the free space shown is not started:
  the row says how much is free and how large the file is, that nothing was
  written, and offers **Try anyway**. Leave the row as it is to cancel. A
  device that does not say how much is free is never blocked. Free space
  is the device's own figure for your login, which a quota or a file
  system that compresses can make wrong, hence Try anyway.
- The tab stays connected while it is open. A lost connection is said with
  its reason and a Reconnect button; transfers that were waiting run once
  it is back.
- Renaming or moving the host in the app, or a folder above it, stops
  nothing: its Files tabs in every window show it under its new name, the
  transfers running and waiting go on, and one that stopped can still be
  resumed. If the new name was that of a host you deleted whose Files tab is
  still open, that tab closes, in whichever window it is, and its transfers
  are cancelled, so that none of them goes to the other device. It closes
  without asking: text edited there and not saved is lost, so save it before
  you give its host's name to another. A host file renamed outside the app
  is another host: its open tab stays on the old one.
- A login you typed in the tab is used again by Reconnect while the tab is
  open. If the host's address changed since you typed it, the tab asks
  before it sends the password there: **Stop** sends nothing and leaves the
  tab as it was, the file you were editing included. The tab asks for the
  login again once a device may have refused it (also when the device then
  let you in with another answer, such as a passcode or a new password),
  and after the vault locked.

### A device with SCP only

Some devices have no SFTP: IOS and IOS-XE have none, and a Junos device
has none until its SFTP server is turned on. The app tries SFTP first and
falls back to SCP by itself. SCP can send one file and fetch one file; it
cannot list a folder, rename or delete. So the tab shows a form in place
of the listing, and says why:

- **Files on the device** (Cisco IOS and IOS-XE only): see
  [below](#listing-files-on-cisco-ios).
- **Send a file**: a local file (chosen, or dropped on the tab) and the
  path on the device. The path starts as the platform's file folder
  (`flash:`) and gets the file's name once a file is chosen
  (`flash:image.bin`), until you type over it.
- **Fetch a file**: the path on the device, typed, and the local folder.
- **Send folder files…**: the files directly inside a local folder, one by
  one, into the folder shown above. SCP cannot make a folder on the device,
  so the folders inside are skipped (the confirmation lists them). A folder
  cannot be fetched: SCP cannot list it.

With SCP the app connects for each file and holds no connection in
between: IOS-XE closes the connection after each transfer anyway, and an
idle connection would take one of the device's few lines. The tab says
that no connection is held.

So the tab keeps the login for the next file. Locking the vault drops it:
the tab then says the vault is locked and offers **Unlock**, and it logs in
again once the master password is typed. A login you typed in the tab is
asked again. A profile with a [security key](credentials.md#security-keys)
asks for a touch for each file.

#### Listing files on Cisco IOS

SCP cannot list a folder, so on a host whose platform is `ios` (IOS and
IOS-XE) the tab can ask the device itself: **List files** runs `dir` on the
folder in the box (`flash:` to begin with) and shows the names, sizes and
dates and the free space. A folder opens with a click, and **Fetch** in a
file's row fetches it into the local folder of the form.

- **Only when you ask.** Nothing runs as the tab opens. Each list is one more
  login, as a transfer is: it takes one of the device's lines for a moment,
  shows up in AAA accounting, and a login that asks for a one-time code or a
  touch asks again. The time over the list says how old it is.
- **Nothing is changed on the device.** The list has no delete or rename: type
  those in a terminal, where the device asks its own question.
- **Never half read.** `dir` prints differently on some models and releases.
  If any line of the answer is not one the app knows, its end is missing, or
  it is longer than the app reads (256 KiB), the tab shows the device's own text instead of a list.
- **Other file systems** are listed by their name: `nvram:`, `flash-2:` or
  `flash2:` for a stack member, `stby-bootflash:` for a standby supervisor.
- The folder goes into the command only if it begins with a file system of
  the device and holds letters, digits and `/ . _ - + @ ~ ,`. A folder with
  a space in its name cannot be opened. A name that stands for another
  machine (`tftp:`, `ftp:`, `scp:` and the like) is refused.
- An account that may not run `dir` gets the device's refusal, shown in its
  own words.

NX-OS does not need this: with `feature sftp-server` on, it offers SFTP and
should get the usual file browser (not tried yet on a device).

#### Paths over SCP

SCP puts the path on a command line (`scp -t <path>`), which a device may
hand to a shell (Linux, FRR, the shells of EOS and Junos, a Windows
server's `cmd.exe` or PowerShell) or read itself (IOS). The app cannot
tell which, so it sends only paths that cannot be read as a command by
any of them:

- A path made only of letters, digits and `. _ : / -` goes as it is:
  `flash:image.bin`, `bootflash:/images/x.bin`, `/var/tmp/x`.
- A path that also holds any of these goes in single quotes: a space and
  `` # $ ( ) * + , = ? @ [ ] ` { } ~ ``. Inside single quotes each of them
  is plain text to `sh`, `bash`, `zsh`, `fish`, `csh` and PowerShell, and
  `cmd.exe`, which does not read single quotes, has no command in any of
  them. IOS-XE reads the quotes too (tried on a CSR 1000v:
  `flash:my file.bin` went and came back). A device that does not read
  quotes refuses such a path in its own words, which the transfer shows.
  `~` is not expanded: a path without a leading `/` is from the login's
  folder already.
- Any other path is refused before the app connects, and the message names
  the character: a line break or any other control character, `'`
  (PowerShell does not read the `'\''` that `sh` needs, so a quote inside
  the name would let the rest run), `\` (fish reads it inside single
  quotes), `!` (csh reads it inside single quotes), `;` (it ends a command
  on some devices, which may not read quotes), `" & | < > ^ %`
  (`cmd.exe` reads them), any character outside ASCII (an accented
  letter, an invisible character, a typographic or full-width quote that
  Windows may turn into an ASCII one), a path starting with `-` (`scp`
  would read it as an option: write `./-name`), and a path over 4096
  bytes. After a fall back from SFTP the message adds that SFTP would take
  the name and why the device has no SFTP.

How this was checked: the app's tests run the exact command lines under
`sh`, `dash`, `bash`, Windows PowerShell 5.1, PowerShell 7 and `cmd.exe`.
zsh, fish and csh were not run; they are covered by their documented
quoting rules.

This holds wherever the path comes from: typed in the form, a platform's
file folder, a file job's destination and the host fields it is filled
from, or a file's name on your disk. Over SFTP none of this applies: a
path there is data, not a command, and every name works, except a
platform's file folder: that is held to the SCP rule when the workspace
is loaded, whatever the device offers, so a definition with a folder SCP
cannot take is not used.

So each file is a new login. A stored profile makes that invisible, and a
login typed when the tab opened is kept while the tab is open and used for
each file. A typed login that does not get in for a transfer is not sent
again: that transfer fails, the tab says so, Reconnect asks for the login,
and the transfers that were waiting go on after it, or over another
window's tab on the same host once this one closes. Some devices take the
password as the answer to a question of their own, then ask for something
else they also call a password ("Token password:"). The app cannot tell
that from the first one being refused, so it does not send yours again, and
each transfer asks you for it too. What the device itself
asks at each login is asked over the tab, as it was when the tab opened: a
one-time code, for example. A host key you answered with **Trust once** is
not asked about again while the tab stays connected, as long as the device
shows that same key; a new tab, or Reconnect, asks. The transfer shows as
connecting until you answer, however long that takes. Cancel fails that transfer
alone ("the login was cancelled", or the refused key); the next one
connects and asks for itself. Closing the tab with a question open
cancels the transfer. Another window's transfers to the host never start to
log in with a login typed in a tab that closed: they go on over that
window's own tab. A file already sent over the closed tab's login is then
marked **Not verified**, if the platform checks uploads.

### What a device needs

| Platform | What it offers | What must be set on the device | Account |
| -------- | -------------- | ------------------------------ | ------- |
| Cisco IOS, IOS-XE | SCP only | `ip scp server enable`. Before it the device answers `Administratively disabled.`, which the app shows with that command as a hint. `ip ssh bulk-mode` makes uploads several times faster | Privilege 15; a lower one gets `Privilege denied.` |
| Juniper Junos | SCP as it comes; SFTP (the browser) once turned on | `set system services ssh sftp-server` for the browser. Without it the tab shows the SCP form, with that command as a hint | Any login class; a read-only login cannot delete |
| Arista EOS | SFTP | Nothing | Privilege 15. A lower one looks like a device without SFTP and then refuses SCP too, in its own words |
| Nokia SR Linux | SFTP | Nothing | The `admin` account |
| FRR (Linux) | SFTP | An SSH server with its SFTP subsystem | Any |

A refusal is always shown as the device said it. The app adds a hint only
in the two cases above.

### Transfers

Below the listing (or the form) is the list of transfers: each one's
direction, name, progress and speed.

- Up to three transfers run at once per host over SFTP, one over SCP; the rest wait in order and can
  be removed. A running one can be cancelled, and the others go on. The
  **At once** box in the tab's header sets how many, from 1 to 8 (use 1
  for a device that takes one at a time, or when the order of the files
  matters). Two transfers to the same path on the device never run
  together: the second waits for the first. A folder's folders are made
  before any of its files go, and its files run side by side. Over SCP each
  transfer is a separate login (a one-time code is asked for each), so the
  box stays at 1 until you raise it. When a device refuses one more
  session, the tab runs fewer at once from then on, says so once, and no
  transfer fails for it. A failed login or a rejected code fails that
  transfer and is not tried again. The free-space check of an upload counts the bytes of the
  uploads already under way to the same folder.
- Transfers go on while another tab is shown. Closing the tab, closing the
  main window or switching workspace while one runs or waits asks first.
- After a transfer the size is checked: a download against the size the
  device announced, an SFTP upload against what the device then holds. An
  SCP upload cannot be checked this way, and the transfer says so.
- An upload shows the MD5 and SHA-256 of the local file, each with a copy
  button, and is checked on the device, over SFTP before it is put in place
  (see "Checking an upload on the device" below).
- A failed or cancelled transfer keeps the file that was there. An SFTP
  upload is written under a hidden name in the same folder
  (`.<name>.part-<digits>`) and put in place when it is whole; a download is
  written to `.<name>.part` beside the destination and renamed over it.
  The old file is never deleted before the new one is at its name. Most
  devices cannot rename over an existing file (SFTP version 3), so the
  old file is first renamed aside (`.<name>.old-<digits>`), the new one
  renamed in, and only then the old one deleted. If the new one cannot be
  put in place, the old file is renamed back; in the rare case that fails
  too, the transfer says where both files are. If the old file cannot be
  deleted afterwards, the transfer says it is kept under its other name.
- The replacing file keeps the old file's permissions (a script stays
  executable, a private file stays private, its hidden copy too), but not
  its owner: a login that is not root cannot give a file away. The setuid,
  setgid and sticky bits are not kept, as the new file is your login's.
- A symbolic link at the name stays, and the file it leads to is replaced
  the same way; the hidden copy is then in that file's folder. A link whose
  file is gone gets it back where the link leads, if that folder is there. If
  the link is turned to something else during the upload, the upload fails and
  replaces nothing. A link to something that is not a file (`/dev/null`)
  fails the upload before a byte is sent. If the device does not say where
  the link leads, or its folder takes no new file from your login, the file
  behind the link can only be written in place: the transfer fails before a
  byte is sent, the Files tab offers **Overwrite in place**, and a file job
  does it when its **overwrite** box is ticked. A device that passes a link
  off as a plain file has the link replaced, as nothing shows that it is one.
  **Synchronise** leaves links alone.
- A device that cannot rename at all (rare) can only overwrite a file in
  place, and a failure or a cancel part-way then leaves a partial file where
  the old one was: the app does not remove it, and the transfer says so. The app finds this out before it sends a byte: the transfer
  fails at once saying so, and the Files tab offers **Overwrite in place**.
  A file job overwrites in place when its **overwrite** box is ticked, and
  **Synchronise** only a file whose last upload failed its checksum or was cut
  short in place. A new
  file needs no choice: nothing is there to lose. Over SCP, which cannot
  rename either, an upload always writes to the file's own name, and says
  so; a download over SCP uses a `.part` file like the others.
- The hidden copy needs room beside the old file. Where the device says how
  much is free (OpenSSH's servers do), the upload is refused before a byte
  is sent if the file would not fit twice; otherwise it fails when the
  device refuses a write. Either way the transfer says the old file is
  untouched and that the device may have no room for a second copy, and the
  Files tab offers **Overwrite in place** (which writes over the old file,
  with the risk that a failure leaves a partial file there). Or delete the
  old file first, or free some space.
- A hidden `.part-<digits>` file left by a lost connection stays on the
  device; the transfer names it. Delete it by hand.
- A cancelled or failed SFTP transfer in the Files tab keeps its partial
  file (the hidden `.part-<digits>` file beside an upload's target, the
  `.<name>.part` file beside a download's) and says so, and its row has a
  **Resume** button. The part remembers the size and time the file it
  copies had when the part was started. Resume first compares the part with
  the other side: that size and time, the part's size, and the last 256 KiB
  read back from both. The question shows how much is already there and that
  the check passed; **Resume** then sends only the rest, into the same part,
  and the file is put in place when it is whole, as for any transfer. A
  download that went on from a part is then hashed whole and compared with
  the device's checksum where its platform has a checksum command (the one
  used to check uploads): a difference fails it and removes the file. On a
  host that checks uploads but has no checksum command, the finished row
  says the resumed download was not checked whole. If the part cannot be
  read to hash it, the transfer fails and the part is kept. A
  part that does not match (the file changed since, or the part is longer
  than the file) cannot be gone on from: the question says why and offers
  **Send again**, which removes the part and sends the whole file; the
  finished row says it was sent whole again and why. Closing the tab removes the parts instead
  (also those of transfers that ended earlier), and so does sending the
  same file to the same place again: only the part of the latest try is
  kept. A part cannot be removed when the connection is already gone: the
  hidden file then stays on the device, for you to delete.
  A file job (which nobody watches) never keeps a part: it removes it, or
  says why it remains.
- Over SCP a transfer cannot be resumed (SCP has no way to start at an
  offset), and a failed or cancelled one says so: it starts again from the
  beginning. Nothing can be removed over SCP either: the transfer says a
  partial file may remain.
- A transfer fails as stalled when the device sends no byte for three
  connect timeouts (45 s with the default timeout of 15 s). A slow link
  that keeps answering is never stalled, however long the file takes. A
  request the device never answers stalls after the same time even while
  other transfers keep bytes coming, once the device has answered requests
  sent after it. A device may answer requests out of order: one answered
  late, but within that time, does not stall.
- Finished transfers stay listed while the tab is open.

### Dragging files out

A file you drag out of the tab is a transfer like any other: it is one row
below the listing, with its progress and **Cancel**, it is checked the same
way, and a name this computer cannot have is refused. How it reaches the
folder depends on the system.

**On Windows** the app never learns which folder you chose: Explorer asks for
the files, and the app hands them over.

- The app downloads each file into a private folder of its own first and
  hands it to Explorer once it is whole. Explorer's window shows its own
  progress, which stands still while the device sends. A file that failed is
  never handed over in part: Explorer says that it cannot read it.
- Explorer asks about a file that is already there, in its own words, and
  the file on your disk stays as it was until the new one is whole.
- To stop, use **Cancel** in the Files tab, also while a folder is still being
  read. Cancel in Explorer's window works
  only once the file being fetched has ended.
- The disk needs room for the files twice until Explorer has its copy; the
  app's own copy is deleted right after, and one that a crash left behind
  when the app starts next, once it is a day old.
- Keep the app open until Explorer is done: closing it deletes that copy, and
  the app asks before it closes only while it still downloads. A file that
  failed cannot be resumed: drag it again.
- A program takes the files only if it accepts them the way it accepts a
  mail attachment dragged out of Outlook. One that takes only files already
  on the disk shows the "not allowed" pointer: use Download.
- Some programs stand still until they have the files (Explorer does not),
  and the app's windows stand still with them. After 30 seconds the app stops
  such a hand-over and says so: use Download for large files.
- A path in a dragged folder longer than 259 characters is left out, and the
  folder's row says so.

**On Linux** the file manager tells the app the folder, and the app downloads
into it as **Download** does, with the same questions about files that are
already there and the same plan before a folder.

| Desktop                                               | Dragging out                                   |
| ----------------------------------------------------- | ---------------------------------------------- |
| Xfce (Thunar), Cinnamon (Nemo), MATE (Caja), PCManFM  | Works on X11                                   |
| KDE Plasma (Dolphin)                                  | Works                                          |
| GNOME (Files)                                         | Not possible: use Download                     |
| Xfce, Cinnamon or MATE on Wayland                     | Not offered: use Download                      |

PCManFM gives a drag up when it passes over PCManFM's own side pane: come
into its window from another side, or hide the pane.

Names are dragged from the listing of a device with SFTP. The list that a
Cisco device gives through `dir`, where there is only SCP, has a button to
fetch a file instead.

GNOME's file manager has no way to tell another program where files were
dropped, and it reads what is dragged while the pointer only passes over it,
which would start a download nobody asked for.

### Production hosts and existing files

- A production host's tab has the production colour and mark. Uploading,
  deleting, renaming and making a folder there ask first, with Cancel
  focused. Downloading never asks.
- On any host, an upload over a file of the same name asks first, naming
  the files; a download asks before replacing a local file.
- Your yes is for the local file that is there then. A download never
  replaces anything else: when another download is on its way to the same name
  (`startup.cfg` from two switches into one folder), when a file with that name
  comes while the download runs, or when the file you said yes to changes
  meanwhile, the new file is saved beside it with a number, as
  `startup (2).cfg`. The transfer's row says which name it got. A folder of
  that name on this computer is never replaced either.
- An upload to a name that a folder has on the device (or a link to a folder)
  fails with "a folder with that name is there", and the folder stays where it
  is. Over SCP the device cannot be asked: OpenSSH's `scp`, for one, puts the
  file inside that folder.
- Over SCP the device cannot be asked whether a file is there. The form
  says that a file of that name is replaced.

## Send a file to many hosts

**Send file…** is under **More jobs** in the menu of a host or a folder, in
the "…" of a saved filter, and under **New job** in the Jobs view.
Like every job it takes a folder, a saved filter, one host or a few
chosen hosts: select them in the tree with Ctrl+click or Shift+click,
then use the context menu on one of them. It opens a job tab:

1. The file (Browse…, or a typed path), a destination folder and
   **Overwrite**. An empty destination means each host's platform file
   folder, so one run can stage an image on mixed platforms. A typed one
   may use host variables, such as `/images/{{site}}`.
2. The list beforehand: the file's name and size, where it goes on each
   host, and the hosts that will be skipped with the reason (not SSH, no
   stored profile, a jump host that needs a typed login, no destination).
   Production hosts are confirmed once, as for every job.
3. The free space, unless you clear **Check the free space of every device
   first**: see [below](#the-free-space-of-every-device).
4. The run: three hosts at once unless changed. Each host shows Waiting,
   Sending with its progress, Sent, Already there or Failed with the
   reason. Nothing is asked: a host with an untrusted key or a login
   question fails with that reason and the others go on. Cancel stops it.

A host that already has the file counts as done, so running the job again
sends only what is missing. When the name and the size are the same, the job
runs the platform's checksum command first (see "Checking an upload on the
device" below), which can take minutes for a large image:

- The checksum is the file's: **Already there**, and the host's output says
  that it was verified.
- It is another one: the host fails, with both checksums.
- It cannot be checked (the platform has no checksum command, or checking
  uploads is off for the host): **Already there**, and the output says "same
  size, not verified" with the reason. If the last upload of that file failed
  its checksum, the host fails instead.

A file of that name with another size fails the host, and so does a host with
SCP only, which cannot say whether the file is there. **Overwrite** sends the
file in each of these cases.

The kept run records the file's name, size, MD5 and SHA-256, the
destination and what happened on each host. "Run again" plans the same job
again, and **Save as job…** keeps it under a name
([Saved jobs that move files](jobs.md#saved-jobs-that-move-files)).

### The free space of every device

Before it sends anything, the job logs in to every device and asks how much
room there is where the file goes. If the file fits on all of them, the job
goes on by itself. If not, nothing has been sent, and the pre-flight names each
device that is in the way:

- **The file does not fit**: with the free space and the size it needs.
  **Send to … hosts** leaves these devices out, and **Send to all of them
  anyway** sends to them too (a device can count wrong).
- **Free space not known**: the device does not say, or not in words the app
  reads. The reason is shown, and the app never guesses. **Send to … hosts**
  sends to these.
- **Could not be asked**: the login failed. The job tries again.

**Stop checking** ends the check, and **Check again** repeats it, for example
once you deleted an old image.

How a device is asked:

- Over SFTP, where the device answers SFTP's question for the free space
  (most Linux-based systems).
- Otherwise with its platform's **free space command**: `dir {folder}` on the
  built-in `ios` and `nxos`, where `{folder}` is the folder the file goes into.
  The pre-flight shows the command. Set `free_space_command` in a
  [platform definition](inventory.md#_platformsyaml) for another platform. The
  answer must hold a line such as `1234567 bytes free`. A definition of the
  workspace runs its command only once you approved it on this computer, and a
  folder with a space, a quote or another character the device's command line
  could misread is not asked about.
- With neither, the free space is not known.

With SCP the old file of the same name makes room for the new one, so its size
counts as free when the device's listing shows it. Over SFTP the new file is
written beside the old one first, so it does not.

The job looks once more at each device just before it sends the file, also with
the box cleared, on a schedule and with `enodix-cli run`, where nobody can be
asked: a device without room fails and gets nothing, and one that does not say
gets the file, with a line about it in its output. If your organisation
requires a record of every job, only this second look is made.

## Fetch a file from many hosts

**Fetch file…** sits beside Send file…, in the same places, and takes the
same targets. It brings one named file from each host, for a tech-support
bundle or a crash file. It opens a job tab:

1. The path of the file on the devices (`/var/tmp/tech.tgz`, or
   `flash:crash.txt`), a folder on this computer (Browse…) and **Replace**.
   The path may use the host variables snippets use, such as
   `/flash/{{name}}-tech.tgz`; a host without a value for one is skipped.
2. The list beforehand: where each host's file comes from and the folder it
   goes into, and the hosts that will be skipped with the reason (the same
   as for Send file…: not SSH, no stored profile, a jump host that needs a
   typed login). Production hosts are confirmed once. Nothing is made on
   this computer before the start.
3. The run: three hosts at once unless changed, each over a file connection
   of its own (SFTP, or SCP where the device has no SFTP), through its jump
   hosts. Each host shows Fetching with its progress, Fetched or Failed. A
   host without the file fails with the device's own message and the others
   go on.

Where a file lands:

- In `<folder>/<host name>/`, under the name it has on the device. The
  folder is made when the host is reached, and taken away again if the
  host gave nothing. On Linux and macOS only you can open the folders and the
  files a job makes; a file it replaces keeps its permissions.
- A transfer of a job (a send too) of which less than 64 KB moves in 30
  minutes is stopped, and that host fails: a device cannot keep a job from
  ending.
- A host name that is not a plain folder name is made one: a `/`, `\`,
  `:` or another character Windows refuses becomes `_`, a name left empty
  or made of dots becomes `host`, a trailing dot or space goes, and a name
  Windows keeps for devices (`CON`, `NUL.txt`, `COM1`) or one that starts with
  a dot gets a `_` in front.
  Two hosts whose folder names are the same ignoring case (`edge` in one
  folder and `EDGE` in another) get `edge` and `edge (2)`, in the order
  of the list, so that one never writes into the other's folder.
- Nothing is written through a link: a host folder that is a symbolic link
  or a junction fails that host with the reason. The folder you choose is
  yours to point wherever you like, except through a link in the workspace
  folder that leads out of it, which the job refuses.
- A file already there is never replaced without asking. Without
  **Replace**, the new file gets a numbered name (`tech (2).tgz`,
  `tech (3).tgz`) and the host's output says so, also when a file with that
  name comes while the job runs; with it, the file is replaced. Running the
  job again therefore keeps every earlier fetch.

The kept run records the path, the folder, and for each host the path it
was saved at, its size and its MD5 and SHA-256 (read from the saved file).
A fetch job can be saved like a file job
([Saved jobs that move files](jobs.md#saved-jobs-that-move-files));
"Run again" works.

## Checking an upload on the device

After an upload (the Files tab, and each host of a file job) the app runs
the platform's **checksum command** on the device, reads the checksum it
prints and compares it with the local file's. Over SFTP this happens while
the file still has its hidden name (`.<name>.part-<digits>`), before it
replaces anything; the command shown in a file job's pre-flight then runs on
that name. The row then says one of:

- **Verified**: the device's checksum is the file's.
- **Failed**, with both checksums: they differ. The copy that did not arrive
  as it was sent is removed, and a file that was there before stays as it
  was. Where the file could only be written to its own name (SCP, a device
  that cannot rename, **Overwrite in place**), the damaged file is left there
  under that name; see below.
- **Not verified**, with the reason: the check could not be made. The
  upload itself stands. The reasons: the platform has no checksum command
  (or the host has no platform), the device answered with one of its error
  lines (the platform's `error_patterns`), its answer holds no checksum or
  two different ones, the command would not run or did not finish in time,
  the path cannot be put in a command line (below), or the platform
  definition comes from the workspace and is not approved on this computer.

An SCP upload cannot be size-checked; the checksum is the only check it
gets.

Cancelling an SFTP upload while it is checked leaves the old file in place,
as cancelling it earlier does. A device whose command cannot open the hidden
name is asked once more when the file has its own name: on such a device a
damaged file has already replaced the old one when the check finds it.

If the connection is lost while the device works out the checksum, the
transfer fails and says so, and the file keeps its hidden name. If a device
closes the connection each time, turn the check off for the host (below).

While a file is checked under its own name, and when it turns out damaged
there, the app remembers it (in `failed_uploads` in its data folder: the
device's address, the path, the size and the time). A file job then never
counts it as already there, and **Synchronise** never copies it from the
device: a mirror up and both ways send it again, and where that is not
possible it is listed as left alone. This ends when:

- the file is sent again and checked (or sent with the check off, or to a
  platform with no checksum command). For a file that turned out damaged, a
  check that is cancelled or gives no answer does not end it;
- a file job finds that its checksum is right;
- it is deleted in the Files tab or by **Synchronise**.

The built-in platforms:

| Platform | Command run | Checksum |
| -------- | ----------- | -------- |
| Cisco IOS, IOS-XE | `verify /md5 {path}` | MD5 |
| Arista EOS | `bash sha256sum {path}` | SHA-256 |
| Cisco NX-OS | `show file {path} sha256sum` | SHA-256 |
| Juniper Junos | `file checksum sha-256 {path}` | SHA-256 |
| Nokia SR Linux | `bash sha256sum {path}` | SHA-256 |
| FRR (a shell login) | `sha256sum {path}` | SHA-256 |

Change them, or give your own platform one, in `_platforms.yaml`:
`checksum_command` (with `{path}` where the file goes) and
`checksum_algorithm` (`md5`, the default, or `sha256`). The answer is read
for the one run of hexadecimal digits of that length, wherever it stands in
the output (`<hash>  <path>`, `verify /md5 (flash:x) = <hash>`,
`SHA256 (x) = <hash>`, the hash alone); the path itself is left out, so a
file named for its own hash is not mistaken for it.

- The command runs on an exec channel, as SCP does. Over SFTP it runs
  beside SFTP on the same connection. Over SCP it runs on a connection of
  its own, so a login that asks a one-time code asks once more.
- `{path}` goes into the command bare, and only a path of letters, digits
  and `/ . _ - : + @ ~ ,` that does not start with `-` is checked: the
  device's own command line reads the command before any shell, so quotes
  cannot be trusted. A path with a space, a quote, `;`, `$`, a backquote
  or a character outside ASCII is not checked, with the reason shown, and
  nothing but the upload is sent. Over SFTP such a path uploads fine; only
  its check is skipped.
- A device that prints nothing for the platform's quiet time
  (`quiet_timeout`, 5 minutes unless set, since some devices print nothing until the hash is done) is Not verified, "the device did
  not answer the command". An FRR login into `vtysh` answers `% Unknown
  command`, which is Not verified too.
- A Files tab reads the setting when it opens: after changing
  `verify_uploads` or a platform's command, open the tab again.
- Turn it off for a host, a folder or the whole workspace with
  `verify_uploads: off` (in its settings, "Check uploads on the device"). A device
  that is slow to hash a large file is given the platform's longest
  command time (`command_timeout`, 30 minutes unless set).
- A platform definition from the workspace sends its checksum command out
  of sight, so it is run only once the definition is approved on this
  computer, like every command a definition sends; a change to the command
  asks again. Built-in definitions need no approval.
- A file job's pre-flight lists, for each host, the command that will run,
  that the check is off, or why the upload cannot be checked.

## A TFTP server for devices that fetch files

Some devices can only fetch a file themselves (`copy tftp: flash:`, a
boot loader, ROMMON), or send one with `copy running-config tftp:`. For
them the app can run a TFTP server for a while. **TFTP server** in the
palette (Ctrl+K) opens its panel:

- **Folder**: the one folder it serves. Nothing outside it is read or
  written.
- **Address**: where it listens. The panel offers this computer's
  addresses, the one facing an open session's device first (marked
  "faces a device"). 127.0.0.1 is only for programs on this computer: a
  device never reaches it.
- **Port**: 69, TFTP's own, unless you change it.
- **Minutes**: how long it listens, 30 unless you change it, at most 120.
  It stops by itself then, and also if the computer sleeps.
- **Answer any address**: off by default. Off, it answers only the
  devices of the SSH, telnet and raw TCP sessions open in the app that
  this computer connects to straight, at the address the connection is
  connected to, and a device whose session opens while it runs; a closed
  session's device is no longer answered. A session through a jump host,
  a proxy or the system's ssh client answers nothing by itself: the panel
  lists it as not answered, as the address the device sends from is not
  known here. Type that address under **Also answer these addresses**
  (IP addresses, separated by commas). Any other address gets no reply
  at all.
- **Let devices send files**: off by default, so it is read only. On, a
  device can send a file into the folder (or a folder in it that exists);
  a file already there is never replaced: the upload is saved as
  `name (2).ext`, then `name (3).ext`, and the log says which. A name that
  begins with a dot, or a shortcut Windows acts on by itself (`.lnk`, `.url`),
  is refused. An upload is
  limited to 64 MB, and the uploads to one server to 1 GB and 200 files
  in all; one is refused if the disk lacks the room. While it comes in it
  is `<name>.enodix-partial`, renamed once whole; one that does not
  complete is removed, also when the server stops or the app quits. Only
  the server's own partial files are ever removed: one left by an app that
  was killed is named in the log and the panel when a server next starts
  on the folder, and left for you to delete.

While it listens, the status line shows **TFTP address:port · n min** with
**Stop**, in every window, and the panel shows where it listens, whom it
answers and when it stops, and the log: every request with the time, the
address it came from, the file, and what came of it (sent, saved as,
refused and why, failed and why). The log of the last server stays in the
panel until the next one starts. Only one server runs at a time.

Windows may ask, the first time, whether to let enodix use the network.
TFTP works only if you allow it for the kind of network the device is on;
the app adds no firewall rule of its own. On Linux, port 69 needs
privileges: choose a port above 1023 and point the device at it.

What a device cannot do:

- Fetch or write a file outside the folder: a name with `..`, an absolute
  path, a drive (`C:`), a network path (`\\server`), a stream (`a:b`), a
  link or junction, or a name Windows keeps for a device (`CON`, `NUL`,
  `COM1`) is refused, and logged.
- Replace a file, or send more than 64 MB (1 GB and 200 files in all).
- Keep the server busy: at most 16 transfers at once and 4 from one
  address; an address that sends more than 30 requests in 10 seconds is
  ignored for the rest of them, and the panel counts what was ignored. A
  device that stops answering is given up within a minute, and any
  transfer after an hour. Requests from addresses not allowed are only
  counted, and the first of each 10 seconds logged.

Nothing else starts a server: no workspace file, job or script can.

Text mode (`netascii`) is served as the file is on disk; the server
changes no line ends. Block size (up to 8192 bytes), transfer size and
timeout options are answered (RFC 2347 to 2349; a timeout of at most 10
seconds).

## An SFTP server for devices that fetch files

A device that can copy over SFTP (`copy sftp: flash:` on IOS-XE, `sftp`
from the shell on Junos, `copy sftp:` on NX-OS) can fetch a file
from the app the same way, encrypted and with a login. **SFTP server** in
the palette (Ctrl+K) opens its panel. Its **Folder**, **Address**,
**Minutes**, **Answer any address** and **Also answer these addresses**
work as the TFTP server's (above); its **Port** is 22, SSH's own, unless
you change it (choose another if this computer runs an SSH server; on
Linux a port above 1023).

Once it listens, the panel shows:

- **User name** and **Password**: made for this start, shown only here
  while it runs, never stored. Type them on the device, for example
  `copy sftp://user@192.0.2.10/c2900.bin flash:` (the device asks for the
  password). On Junos, `file copy` takes no `sftp://` address: type
  `start shell`, then `sftp -P 22 user@192.0.2.10:/junos.tgz` with the
  server's port. The next start makes others.
- The server's **host keys** (Ed25519, ECDSA and RSA), with their SHA-256
  fingerprints, also made for this start. Compare the one the device
  shows. As they change at each start, a device that remembers host keys
  warns the next time: that is expected; compare again.
- An example of the address to give the device, whom it answers and when
  it stops.

**Let devices send new files** is off by default, so it is read only. On,
a device can create a file in the folder (or a folder in it that exists),
with the TFTP server's rules: never replacing a file (`name (2).ext`),
64 MB each, 1 GB and 200 files in all, written as
`<name>.enodix-partial` until whole. It can never rename, remove or change
a file, nor make a folder.

While it listens, the status line shows **SFTP address:port · n min** with
**Stop**, in every window. The panel's log shows every connection refused,
login, fetch, upload, listing and refused request, with the address it
came from and what came of it. **Sent** means the device read the file to
its end, from its start or, resuming, from where it had stopped before (the
size shown is what it read this time). A file it gave up on, or that could
not be read, shows as failed, with how many of its bytes were read. Stop
closes every connection at once.

OpenSSH's `sftp` and its `scp` from version 9 on (which copies over SFTP)
work both ways. With `scp -p` an upload is taken, but not its times and
mode: `scp` says `remote fsetstat: Permission denied`.

When a device's session closes, and you did not type its address or tick
**Answer any address**, the device may finish a file it has open; then its
connection is closed too. Keep the session open until the device has all it
needs.

What a device cannot do:

- Anything but SFTP: a shell, a command (so an older `scp`, or a newer one
  with `-O`), a terminal, an environment variable, a port forward or agent
  forwarding is refused and logged.
- Log in with a key, or guess: a wrong login waits a second, a
  connection gets 3 passwords to try, and an address that fails 10 times is
  refused until the server stops. A connection held for 6 seconds
  or more without trying a password counts as a failure.
- Leave the folder: `/` is the folder, and `..`, a drive, a network path,
  a stream, a link or junction or a device name is refused, as with TFTP.
  A listing shows plain files and folders only, 5000 at most.
- Keep the server busy: 8 connections at once and 4 from one address, of
  which only 4 (2 from one address) not logged in yet; an address that
  connects more than 20 times in a minute is closed at once. A connection
  that does not log in within 30 seconds of connecting, or is silent for
  5 minutes, is closed. So is one that takes none of the file it asked for
  for a minute, or has more than 8 MB of requests waiting (a script may ask
  for a whole file ahead, as Paramiko does): the log says which.
  One connection may have 2 SFTP sessions open at once, and 1000 in all;
  after that the device has to connect again.

The server offers the algorithms a session offers without
[Legacy crypto](legacy-crypto.md#what-the-switch-changes), and no setting
adds others. A device that only speaks legacy SSH algorithms (SHA-1 key
exchange, CBC ciphers or `ssh-rsa` signatures, as old IOS releases) cannot connect: use the TFTP or
the FTP server for it. The panel's log then says that there is no algorithm
in common and what the device offers. Look there when a copy fails before
the device asks for the password: IOS-XE may only say `0 bytes copied` and
leave an empty file behind.

## An FTP server for old devices

An old device that copies files only over FTP (`copy ftp: flash:` on IOS)
can fetch a file from the app that way. **FTP is not encrypted**: anyone on
the network path can read the user name, the password and every file. Use
the SFTP server if the device can.

**FTP server** in the palette (Ctrl+K) opens its panel. Its **Folder**,
**Address**, **Minutes**, **Answer any address** and **Also answer these
addresses** work as the TFTP server's (above); its **Port** is 21, FTP's
own, unless you change it (on Linux choose one above 1023).

Once it listens, the panel shows a **User name** and a **Password** made
for this start, shown only here while it runs, never stored; the next start
makes others. There is no anonymous login. It also shows the address to
give the device, for example
`copy ftp://user:password@192.0.2.10/c2900.bin flash:`, whom it answers and
when it stops.

**Let devices send new files** is off by default, with the SFTP server's
rules when it is on: never replacing a file (`name (2).ext`), 64 MB each,
1 GB and 200 files in all, written as `<name>.enodix-partial` until whole,
nothing ever renamed, removed or changed.

While it listens, the status line shows **FTP address:port · n min** with
**Stop**, in every window, and the panel's log shows every connection
refused, login, fetch, upload, listing and refused command (but those sent
before the login, and past the first 32 of a connection). Stop closes
every connection at once. As with SFTP, a device whose session closes
finishes the file under way, and its connection is then closed.

### Binary and ASCII

FTP has a binary mode and an ASCII mode, and ASCII is what a device uses
unless it says otherwise. In ASCII mode either side may change line ends,
which damages an image. The app never does: it sends and saves every file
unchanged, in both modes. The device still may, on its side. So when a file
goes in ASCII mode the server says so in its replies, and the log's line
warns of it. For an image, set the device to binary (`TYPE I`, often the
command `binary`) and check the file on the device afterwards
(`verify /md5` on IOS). A text file keeps the line ends it has on disk.

### Firewalls

FTP sends each file and listing over a second connection:

- **Passive** (`PASV`, `EPSV`; most devices): the device connects to
  another port of this computer. The app opens one of **28021 to 28036**
  (TCP), on the address you chose, for each transfer, and closes it once
  the device is connected, or after 20 seconds.
- **Active** (`PORT`, `EPRT`): this computer connects to a port of the
  device above 1023.

Windows may ask, the first time, whether to let enodix use the network.
Allowing it, for the kind of network the device is on, covers the passive
ports too, as the rule is the app's and not a port's. Where the firewall is
managed by rules you or your administrator write, allow the app, or
incoming TCP on port 21 (or the one you chose) **and** on 28021 to 28036;
active transfers need outgoing TCP to the device, which Windows allows
unless told otherwise. The app adds no rule of its own. If the device logs
in and then hangs, the passive ports are blocked: the log says that the
device made no data connection.

A firewall or router between the device and this computer must let the same
ports through. Behind address translation use passive mode, and only if
the device can reach the address the panel shows: the server names its own
address, and does not connect to one the device names that is not the one
it is connected from.

What a device cannot do:

- Anything but log in, list, change to a folder, ask a file's size, fetch,
  and send a new file if you allowed it: every other command is refused.
  A transfer cannot be resumed.
- Guess the login: a wrong one waits a second, a connection gets 3 tries,
  and an address that fails 10 times is refused until the server stops. A connection
  held for 6 seconds or more without trying a password counts as a failure.
- Make the server connect elsewhere, or take another's file: a data
  connection goes only to the device's own address, and only a port above
  1023, and a passive port takes only a connection from that address.
  Devices behind one address (address translation) cannot be told apart: one
  of them that connects first can take the other's file. The
  log shows the first 8 such attempts of a connection, and the first
  connection to a passive port from another address in each 10 seconds.
- Leave the folder: `/` is the folder, and `..` above it, a drive, a
  network path, a stream, a link or junction or a device name is refused,
  as with TFTP. A listing shows plain files and folders only, 5000 at most
  (`LIST` takes no pattern such as `*.bin`).
- Keep the server busy: the SFTP server's limits on connections and logins
  hold here too. A connection that does not log in within 30 seconds, or
  asks for nothing for 5 minutes, is closed, and so is one whose command
  line is longer than 1024 bytes. A transfer that stands still for a minute
  is given up.

## Where files belong

Each platform definition can name the folder where files belong on that
platform (Platforms tab, "File folder"). The Files tab starts there, the
SCP form fills it in and the file job sends there.

| Built-in platform | File folder |
| ----------------- | ----------- |
| `ios` | `flash:` (on IOS-XE, `bootflash:` is the same storage: a file sent to one is fetched from the other) |
| `eos` | `/mnt/flash` |
| `junos` | `/var/tmp` |
| `nxos` | `bootflash:` |
| `srlinux`, `frr` | none: the login's folder |

## Tested devices

Which device platforms and versions this was tried on is in the
[tested platforms table](../../README.md#tested-platforms).

## Trust

- The Files tab and file jobs listen on nothing. No file server is
  started for them; every file moves over an SSH connection the app opens
  to the device. The TFTP, SFTP and FTP servers (above) are the one exception,
  and only while you run them.
- Every file connection is one you started: opening a Files tab, sending
  or fetching a file in it, or starting a file job. Nothing connects in
  the background, and a tab that is closed has no connection.
- A file is saved under the name the device gives it only if that is a
  plain file name: one with a folder in it (`/`, `\`, `..`), a drive
  (`C:`), a Windows device name (`NUL`, `COM1`), control characters or
  `<>:"|?*`, a character that shows as nothing or turns the text around
  (U+202E can make `cfg.exe` read as `exe.gfc`), a leading blank or a
  trailing dot or blank is refused: rename it on the device first. The
  TFTP, SFTP and FTP servers and the ZMODEM and YMODEM receives of a terminal
  ([Files over the console line](sessions.md#files-over-the-console-line)) use
  the same rule.
- A downloaded file is a plain file where you put it, as readable as any
  other file there. An image or a config is as sensitive on your disk as
  on the device. On Windows it is marked as coming from the internet, as a
  browser marks a download, so Windows warns before it runs a program.
- A file job's kept run holds the file's name, size and hashes and each
  host's outcome, as plain files beside the other job results. It does not
  hold the file.
- What the Files tab changes on a device is in the record beside the session
  logs: which file on which host, and how it ended, never what is in it
  ([what is in the record](sessions.md#job-runs-pastes-and-approvals-in-the-record)).
- Host keys are checked as for a terminal. A job never trusts a key: a
  host whose key is not trusted yet fails until you connect to it once.

## Limits

- **SCP-only devices have no rename and no delete**, and no listing but on
  Cisco IOS and IOS-XE, where the app reads `dir` when you ask
  ([Listing files on Cisco IOS](#listing-files-on-cisco-ios)). The dates in
  that list are by the device's own clock.
- **Over SCP some names cannot be used** (see "A device with SCP only"): a
  name with `'`, `\`, `!`, `;`, `" & | < > ^ %`, a control character, any
  character outside ASCII (`café.bin`, `设备.txt`) or a leading `-` is
  refused before connecting, on every device. A name with a space or one
  of `` # $ ( ) * + , = ? @ [ ] ` { } ~ `` goes quoted, which a device that
  does not read quotes refuses (IOS-XE reads them; NX-OS, and cEOS and
  Junos over SCP, were not tried). Rename the file, or use SFTP, which
  takes any name.
- **Over SCP an existing file is replaced without a question**, since the
  device cannot be asked. For the same reason the file job fails such a
  host unless Overwrite is ticked.
- **Over SCP a wrong folder fails only at the end**: IOS takes the whole
  file and then answers `Write failed`.
- **Over SCP each file is a new login**, so a device whose login asks a
  question each time (a one-time code) asks it for every file in the tab.
  The file job asks nothing: it fails such a host, and one whose key is
  not trusted, with that reason.
- **An SCP upload's size cannot be checked**, and a cancelled one may
  leave a partial file (IOS removes it itself; EOS and Junos keep it).
  Cancelling an upload that was replacing a file leaves neither on IOS:
  the old file is gone once the new one starts.
- **A Junos read-only login cannot delete**, not even its own files, so a
  cancelled upload's partial file stays; the transfer says so.
- **An IOS device with all its lines in use refuses the connection**
  before the login begins. The app says the device closed the connection
  and that its lines may all be in use.
- **Not tried:** `dir` on physical Catalyst switches and routers, NX-OS and its `bootflash:`, the name of flash on
  physical Catalyst switches, speeds on real hardware and a jump host that
  needs a typed login.
- **Renaming onto an existing name fails** on every device tried, and is
  reported as such.
- **Resume is SFTP only**, and the check before it goes on is the file's
  size and time when the part was started, the part's size and the last
  256 KiB, not a hash of the whole part: the SFTP library has no way to ask
  the device for one. A file rewritten in the same second at the same size
  would pass it. A resumed download is hashed whole afterwards only where
  the platform has a checksum command (which runs over an exec channel
  beside SFTP). An upload goes back 2 MiB from the end of the part and
  sends that again, so a device that wrote requests out of order and was
  cut leaves no hole; the size shown after the transfer is still checked,
  and an upload is checked against the device's own checksum.
- **A name with a blank at its start or end is used as the device lists
  it**, never trimmed: the editor opens and saves that file, and a download
  of it is refused with the reason (Windows cannot keep such a name), so
  the file without the blank is never fetched in its place.
- **A damaged file renamed on the device is not recognised.** The app
  remembers a failed upload by its path, so under another name the file is
  one like any other to Synchronise. The path stays remembered: a good file
  put there by something else is not copied from the device until you send,
  or delete, the file there.
- **The checksum commands are mostly unchecked on the lab.** What each
  platform runs is in the table above; the lab check (`lab_upload_checksum`)
  says which of them a device answers over an exec channel, and a device
  that does not run its command shows Not verified with the device's words.
  NX-OS's was never tried on a device.
- **Over SCP a new file is readable by all on the device** (mode 0644), or on
  Linux by those only who may read the local file (0600 for a private one).
  Windows files have no such mode. With **Send file times over SCP** a file
  that is there may get that mode too.
- **Permissions are SFTP only, and only the mode.** The app does not change
  an owner or group (SFTP v3 gives their numbers, rarely names, so the dialog
  shows what the device says), and runs no `chmod` on a device that offers
  SCP only. A device whose SFTP server refuses `setstat` says so in its own
  words.
- **Keeping a file's time over SCP is opt-in** (Send file times over SCP),
  because it needs `scp -p`, which a minimal device `scp` may refuse or
  hang on; with it off the commands sent are `scp -t` and `scp -f` as ever.
  SFTP and SCP times are whole seconds, so a file's fractions are lost, and a
  time before 1970 or after 2106 is not set. Typing up to three octal digits
  in Permissions keeps the setuid, setgid and sticky bits the device has;
  four digits set the whole mode.
- **Over SFTP, free space is shown only where `statvfs` answers.**
  Over SCP, on a device whose SFTP server lacks the extension (IOS-XE and
  Junos were not tried) the tab says the device does not say, and nothing
  checks an upload against it. On an SCP-only Cisco IOS or IOS-XE device,
  **List files** shows what `dir` says is free, but no upload is checked
  against that either.
  It is the figure for the folder shown, not the whole device: flash and
  bootflash are separate file systems. The check before an upload is only
  for a new file; a file that replaces another has its own check for the
  second copy (see above). Several files are checked one by one as each
  starts, not together: two files that each fit but not both fail the
  second when its turn comes. A file job
  also asks a device without the extension
  ([above](#the-free-space-of-every-device)).
- **Folders** (up to 20,000 files, 20,000 folders and 100,000 entries, 32
  levels deep; the first 200 skipped entries and failures are listed, the
  rest only counted): over SCP only the files
  directly in a folder go, and a folder cannot be downloaded; links are
  skipped, not followed; the free space check of an upload looks at the
  folder's total once, then each file as it starts, and so does a download at
  the free space on this computer; the folders are made before
  the files, and a folder the device refuses to make fails the files under
  it only. A synchronisation is a snapshot too: it compares first and acts
  on that.
- **A folder of more than 100,000 entries cannot be listed** over SFTP: the
  tab, a folder's transfer, Synchronise and the fetch job stop reading it
  there and say the folder holds more than 100,000 entries; the connection
  stays usable for other folders. A device that sends 10,000 answers to one
  listing without ending it is stopped the same way, and so is a listing
  with a name longer than 4,096 bytes or more than 32 MiB of names in all. Sizes the device states
  are added without wrapping: a total too large to count shows as the
  largest number the app can hold.
- **The local pane moves files, not folders**: ticking is for files, and a
  folder is opened. A whole folder goes with Upload folder and a folder's
  Download. Nothing is dragged between the panes, and only one folder of
  this computer is shown at a time.
- **Dragging out works where the system allows it**: on Windows, and on Linux
  with the file managers in [Dragging files out](#dragging-files-out), not on
  GNOME. It takes files or one folder of the folder shown, and it needs the
  listing, so there is none over SCP.
- **The editor is for small text files**: up to 1 MiB, UTF-8 or UTF-16 with
  a BOM; a file in another encoding (Latin-1, for one) is refused rather
  than guessed. Over SCP the check for a change reads the file again, and
  the file is only ever written directly. Over SFTP a change that keeps
  the size and lands in the same second as you opened the file is not seen.
  Permissions of a file are kept
  by the transfer engine where the device says them, never edited here.
- **Two Files tabs to one host share its limit, not its lists.** The
  host's transfers at once are counted together, but each tab lists, and
  closing it cancels, only the transfers it started. A Files tab does not move to another window: close it and
  open it in the one you want.
