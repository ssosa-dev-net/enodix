# Changelog

What each release added, newest first. The numbers in brackets are tickets
in the project's tracker.

## Unreleased

Entries wait as one file per pull request in `changelog.d/` and are added here
at release time.

## 0.10.1

This release comes from one pass over the whole code: a clean-up, reviews and
a security check. It has stricter rules for what a shared workspace, a device
or another program can make the app do, limits on the memory and disk they can
take, and many fixes. Every user of 0.10.0 should update.

**After the update from 0.10.0:**

- **The SSH agent, X11 and port forwards** ask once more for hosts behind a
  jump host or proxy, also where you had said always [732].
- **A Bitwarden login or secret** needs the item's id or its whole name in the
  profile; part of the name no longer finds it [732].
- **A proxy command** starts in an empty folder: give full paths. It is refused
  when its program or a file it names lies in the workspace [732].
- **Config backups** of a host whose lines are now masked show that as a change
  once [729] [732].
- **"Fill in from devices"** leaves out Junos hosts and IOS XR over NETCONF, and
  says why [729].

### Security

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
- The command guard now also asks about `sudo -H reboot`,
  `sudo --user root reboot`, `env -u NAME reboot` and the like [729].
- A snippet sent to a shell on this computer asks first, once, with its text;
  a changed one asks again [732].
- The forms for a new host, and the importers, list what hosts take from the
  folder they go to: credential profile, jump host, proxy, forwards and the
  rest that decides where the app connects and with which login [732].
- An "always" for the SSH agent, X11 or a port forward holds for the host at
  that address, reached by the same jump hosts and proxy; another way there
  asks again. Hosts behind a jump host or proxy therefore ask once more after
  this update [732].
- The question before a stored login goes to a host new on this computer, or
  to a new place, says when it goes over telnet, in clear or with TLS, and
  through which jump hosts and proxy; it writes out hidden characters, and
  adds the `xn--` form of a name with other letters than a to z [732].
- When a profile was changed outside the app while its login sent no secret,
  the first secret of it asks first [732].
- When a `_folder.yaml` that names `telnet_tls` cannot be read, telnet to the
  hosts below runs inside TLS until it is put right [732].
- Fill in from devices sends no login to a host whose address, port, protocol,
  jump host or proxy changed while the job ran [732].
- A secret from Bitwarden is used only if the item found has the id or the
  whole name in the profile; part of a name is refused, with the reason [732].
- A program's question for a login closes, and is refused, when you open
  another workspace; an answer to the backup on login's question counts only
  for the question shown [732].
- Two workspace identifiers that differ only in letter case count as one: the
  second folder asks first [732].
- `enodix-cli` with a data folder that has no logins of its own keeps to the
  folders and login places approved in the installed app, whose logins it
  uses; the two no longer lose each other's changes to these [732].
- A file a proxy command names in a URL is part of your approval too. Refused
  are a `file:` URL, paths that mean another file to each program
  (`/proc/self/...`, `/dev/fd/...`), and a program or file that a link leads
  to a network share [732].
- The name of a proxy holds letters, digits, `.`, `-` and `_` only; another
  alphabet is written in its `xn--` form [732].
- Files that a job fetches, and those devices upload or send through a
  session, are readable by you alone on Linux and macOS, and marked on Windows
  as coming from the internet, as downloads are [732].
- A device cannot upload a hidden file, nor a shortcut or settings file that
  Windows acts on by itself. Folder downloads name the hidden files
  they bring, and leave out such files and an inner `.git` [732].
- A file replaced over SFTP does not keep its setuid, setgid and sticky bits,
  and a private file is sent over SCP as private [732].
- The app changes nothing in a workspace folder that became a link since it
  was read, and logs nothing behind a link below the log folder [732].
- Snippet steps do not start while text that a script typed without Enter
  stands on the line [732].
- Masking covers more: configurations printed as JSON (Arista EOS), SNMP
  communities of RMON events and Junos proxies, keys of digits in a server
  block, logins in URLs without a user name, and secrets with `;` or `{` in
  them. A recording also masks pasted keys and certificates, `-p` passwords
  and what only the menu you entered tells, and a job hides a secret answer
  that the device's echo breaks up. The next backup of a host whose lines are
  now masked shows that as a change [732].
- On Linux, a terminal that programs run in cannot be opened as a serial port,
  and on Windows a workspace file with a device's name (`COM1.yaml`) is not
  opened [732].
- A stored login that is answered over plain telnet asks before it is sent
  again when a jump host on the way was added, replaced, moved or removed; the
  automatic reconnect stops in that case [732].
- When a host moved while its login sent no secret (a key or the SSH agent),
  the first login that would send one there asks first; a script gets the
  enable secret of a moved host only after that yes too [732].
- A script job gets no login and no named secret in a folder that is not
  approved for its workspace, and leaves out hosts whose login waits for your
  yes [732].
- A login you type is sent only to the address the form showed [732].
- The Nornir plugin gives no login to a host the library would reach
  unencrypted or past its jump host, checks the host key also when the script
  brings its own login, and refuses to load a host that changed while the
  inventory was read [732].
- Approving a folder counts only for the workspace identifier named on the
  card, and saving a file job approves exactly the job you saved [732].
- A folder that itself holds the files of a git repository's own folder is
  refused for keeping configurations in git, and one that a committed link
  leads to is asked about [732].
- Every key and certificate on a line is masked, and a password a device
  echoes is left out of a job's output [732].
- A recorded snippet never waits for text that holds what you typed, and an
  answer that is a secret is sent only while the device waits at that question
  [732].
- The device's text can no longer pass for one of the app's own lines in a
  log, and logs, their record and their copies follow no link below their
  folders [732].
- Exports, saved files and workspace files are always written through a new
  file of the app's own [732].
- A link in a workspace that leads to a network share is not opened, and
  neither is one named by an SSH config import or a CA file; it is listed with
  the reason [732].
- An import or sync writes no hosts into a folder that is a link, a saved file
  job does not follow a link that leads out of the workspace, and fetched
  files go only to the folder shown when the job was planned [732].
- A scheduled file job reads the file again right before it goes over one on a
  device, and checks a copy sent over SFTP again before it takes its place, so
  that only the reviewed content is put there [732].
- Reviewing a schedule shows every line each host will be sent, and the file a
  file job moves; the lines of a job and the plan of `enodix-cli` write out
  control characters and invisible ones [732].
- A device you forward the SSH agent to can list its keys and ask for
  signatures, nothing else, over at most 32 connections at once; the agent is
  told which device asks, so keys added for certain hosts only are used for
  those only [732].
- A file a device sends under a hidden name (`.profile`) is saved as
  `_.profile` [732].
- A proxy command starts in an empty folder, so give full paths; it is refused
  when its program or a file named anywhere in its arguments lies in the
  workspace [732].
- Command Prompt tabs do not run a program from the workspace folder for a
  bare command name; type `.\name` for that. Local shells opened from the
  AppImage use the computer's own libraries [732].
- In a system ssh tab, a line that begins with `~` goes to the device; it is
  no command to the client. Locking the vault also drops the logins of its
  jump hosts [732].
- Text a script left on a console's line still counts for the command guard
  after a reconnect, and a line of its that still waits is not sent once you
  take the session back [732].
- The hidden copy written beside a private file during a transfer is as
  private as that file [732].
- Imports and exports know more names of secrets, such as `pw`, `enablePass`
  and `snmpCommunity`, and leave them out [732].

### Changed

- Large inventories: exporting the inventory, renaming or moving folders,
  checking stored logins, adding thousands of files to a transfer and
  following a big job take much less work [729].
- Imports have limits far above normal use: 64 MB for a file, or for all files
  of an SSH config, and 256 MB of memory for all hosts and values. Text of
  several lines is put on one, names with hidden characters are refused, and
  the preview of a Nornir import shows the port and platform a new folder
  gets [732].
- A dictionary in an INI inventory gives a custom field for each entry, and
  its secrets are left out and listed [732].
- Limits for what a workspace holds, each listed as a problem when passed:
  200 platforms of its own with 100 other names each, 1,000 tags or web links
  of a folder, 1,000 characters in a value of a filter, 1,000 patterns in a
  snippet's steps. A snippet longer than 16 MB, or a web link longer than
  16 KB, once filled in is not sent or opened [732].
- A job's transfer of which less than 64 KB moves in 30 minutes is stopped, and
  that host fails; a device that accepts SFTP and then says nothing is given
  up after three connect timeouts [732].
- The Logins view lists the same login given to the same program once, with
  how many times [732].
- What a device, a file or a workspace can take of this computer now has
  limits, far above normal use, and what is over one is refused or left out
  with the reason: login banners, transfers and temporary servers (16 MB of
  the disk stay free), session logs (64 MB stay free), tables, templates,
  highlight rules, YAML aliases, folder depth, forwards and tunnels [732].
- One device cannot keep the others out of a temporary file server by asking
  too often or by never logging in [732].
- An SCP path with a semicolon is refused, with the reason [732].
- The Files tab draws a very long folder 5,000 entries at a time, and a
  running job shows the last part of a very long output [732].
- The preview of a Nornir or Ansible import says which hosts are reached by
  telnet [732].

### Fixed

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
- The session log follows tab, column and saved cursor moves and a program's
  second screen as the terminal does [732].
- Configuration checks, tables and very large workspaces stay quick with very
  long lines and patterns [732].
- The text log starts new lines where the terminal does [732].
- Workspaces with very long snippets or very many custom fields open without
  delay, and a configuration that starts with very many blank lines is read at
  once [732].

### For contributors

- The installer check in Windows Sandbox works with an older release from 0.9.0
  on: such a release already keeps its data under the current name, and the
  check now compares the files it put there before and after the update, instead
  of reporting a move that never had to happen [724].
- CodeQL looks for security faults in the code that ships, on every pull
  request and every Monday. It leaves out the tests, whose made-up passwords
  it reported as critical by the hundred [728].

## 0.10.0

This release is about everyday work on many devices at once, and about
trusting the app with it. The window has a new design: calmer colours, eleven
themes, shorter menus, a searchable Settings and a palette that reaches
everything. A job can run on a schedule, send and fetch files, and show its
answers as a table. Your own rules check every config backup, and enodix can
ask your devices what their neighbours are. Ping, traceroute, a subnet
calculator and a MAC vendor lookup sit beside the terminals. One login to a
jump host serves every tab behind it, a login can use a security key without
an SSH agent or come from your team's secret manager, and tabs and files can
be dragged out of the window.
There are now builds for ARM64. For organisations there is an administrator's
policy, and a record that shows when a session log was changed. A wrong
password no longer goes to every host of a job, and a long list of faults
that could lose a file, a setting or a line of a paste is gone.

**After the update from 0.9.0:**

- **Runs of `enodix-cli` with `--expect-digest`** refuse to run until you give
  them a new digest: run the same command once with `--plan` [504].
- **A workspace that changes a built-in platform definition** (`ios`, `eos`,
  `frr`, `nxos` or `junos`) asks you to approve it once more, and jobs on its
  hosts wait for that [512] [529].
- **Config backups** of `ios`, `eos` and `frr` hosts fail when the
  configuration does not end with `end`. A Cisco ASA kept as `ios` ends with
  `: end`: give it a platform of its own, or change `config_end` [512].
- **Port forwards and agent forwarding** ask once more, also where you had said
  always [98] [126].
- **Values that an older version saved shortened**, such as `asn: 65000.10` as
  `65000.1`, stay short: check such custom fields [515] [593].
- **A copy with a data folder of its own** (`ENODIX_DATA_DIR`) now has its own
  saved logins. If you turned the vault on in such a copy, read
  "A data folder of your own" in the install guide before you update [519].
- **If you use the config git store**, look through what it has already
  committed for passwords that older versions left readable, and change them:
  they stay in its history. With several workspaces, choose a repository for
  each [489] [531].
- **Logins with an RSA key that a device takes only with SHA-1** still work
  and now show a warning. A coming release will refuse them unless Legacy
  crypto is on for the host [497].
- **The record of session logs and job runs** starts with this version: older
  runs are counted but cannot be checked [495].

### Security

- On Linux, another user of the same computer could send enodix a message over
  D-Bus that stopped it, for some seconds each time, from hearing that the
  screen locks or the computer goes to sleep, which lock the vault. The D-Bus
  library it uses is updated to a version that ignores such messages
  (RUSTSEC-2026-0724) [96].
- `enodix-cli` honours `ENODIX_KEYCHAIN_PREFIX` and
  `ENODIX_FORMER_KEYCHAIN_PREFIXES`, its tests' keychain names, only when
  it is run with `--test-run`, as the app does with `--smoke`, and then
  says on standard error that a test prefix is in use. Set without it,
  they are ignored, with a warning on standard error, and the app's own
  keychain entries are read; `clear-keychain` refuses to run. This narrows
  how a wrapper that sets these variables can point scripts and the Nornir
  plugin at logins planted under another name; it does not close it, since
  `ENODIX_DATA_DIR` (a data folder whose credential agent is its own
  process) and `ENODIX_CLI` (the Python package's binary) are still
  honoured [98].
- The app honours `ENODIX_CREDENTIAL_STORE` and `ENODIX_WEB_LINKS_TO` only
  when it is started with `--smoke`, the test runs' switch, and every window
  then shows a banner saying it is a test run. Set without it, they are
  ignored, with a warning printed on standard error (a Windows release
  build has no console to show it). `ENODIX_UPDATE_ENDPOINT` is
  honoured only for an `https://` address or one on this computer; any
  other value is ignored with a warning, and the release's own update
  address is asked, so a bad value no longer turns the update check off.
  `ENODIX_DATA_DIR` is unchanged and now documented as the switch for a
  portable install or separate profiles [98].
- A workspace's local and dynamic port forwards (`L`, `D`) now ask before
  they open, as its remote forwards do: the session's pane names where this
  computer would listen and what a connection reaches (for a dynamic
  forward, that it is a SOCKS proxy with no login), and nothing listens
  until you open it for the session or always. An "always" is kept on this
  computer, never in the workspace, and covers only that forward exactly as
  written for that host; a changed or added forward asks again. Forwards
  that opened without a question before this release each ask once [98].
- "Always open this forward" and "Always forward to this host" (agent
  forwarding) now cover the workspace only in the folder they were said
  in: a copy of the workspace in another folder, with the same id, asks
  again about each of its forwards (local, dynamic and remote) and about
  forwarding the agent. Answers kept before this ask once again; the old
  ones stay in the file [126].
- An anti-idle text with a control key is never sent, nor asked about, when
  its letters could make a guarded command: `load`, `^A` and `re` run
  `reload` on a device that edits its command line as Emacs does, and so do
  `re`, `^]` and `xload`. Nor is one that makes a guarded command once a
  console server took its escape out of it (`~breload`). The same goes for a
  break sequence [136].
- A platform definition adds at most 1000 commands to the command guard
  (`guarded_commands`), each of at most 256 bytes. With more it is reported
  and not used, and the first 1000 stay guarded: a shared workspace could
  make the app slow with them [136].
- The TFTP server no longer serves a file by its Windows 8.3 short name
  (`R1CFG~1.ENO`): a device could fetch an upload not yet whole, or a file
  whose own name it refuses (a leading blank, a character that shows as
  nothing), by that other name. A file or folder is now served only by its
  own name [137].
- Masked configurations no longer show secrets of platforms that are not built
  in, in the forms their manuals describe: Cisco ASA (`failover key`, the key
  of an `aaa-server` host, `logging ftp-server` and more), IOS-XR (SNMP hosts
  under `snmp-server vrf`, HSRP and VRRP keys), FortiOS (SNMP community names),
  PAN-OS (SNMPv3 passwords, trap communities), AOS-CX and RouterOS (values such
  as `auth-key=`, and any secret on a line that the export breaks with `\`).
  An HSRP key in clear text on NX-OS is masked now too. This was checked
  against the manuals, not on devices. If you added one of these platforms and
  use the git store, look for such secrets in what is already committed [160].
- Masked configurations no longer show secrets of six more platforms that are
  not built in, in the forms their manuals describe: Check Point Gaia
  (`auth-pass-phrase`, `authtype simple`), Huawei VRP (routing and SNMPv3
  keys after `authentication-mode`, SNMP trap hosts), ArubaOS-Switch (`encrypted-key`,
  `key-value`), VyOS (`md5-key`), Cumulus with NVUE (SNMP communities and keys,
  also in YAML) and SONiC (`config_db.json`). This was checked against the
  manuals, not on devices. If you added one of these platforms and use the git
  store, look for such secrets in what is already committed [160].
- A YMODEM receive now checks each file name the device gives by the same
  rule as ZMODEM, the TFTP server and the Files tab, and skips a name that
  fails it instead of cleaning it up. Skipped are a name with a folder in
  it, with `:` or one of `<>"|?*` or a control character, that starts with
  a blank or ends in a dot or a blank, a Windows device name, a name over
  236 bytes, and a character that shows as nothing or turns the text
  around (U+202E can make `cfg.exe` read as `exe.gfc`). Each one is listed
  on the bar in ZMODEM's words, and the rest of the batch still comes.
  These names used to be saved under a cleaned name: `flash:config.text`
  as `flash_config.text`, `NUL.txt` as `_NUL.txt`, and a name with
  folders as its last part. Rename such a file on the device before
  sending it [421].
- The command guard asks about a command with a `?` in it. Cisco IOS shows
  help at a `?` and keeps it out of the line, so a pasted `reload?` and
  Enter ran `reload` with no question, and so did a snippet, a mapped key
  or a script job that sent it. A line is now also read with every `?`
  taken out, on every host, and one that begins with a `?` also without
  the key that ends the device's list of commands (`?qreload`) [446].
- An anti-idle text with a character the host's encoding cannot hold is no
  longer sent, nor asked about: the character reached the device as `?`, so
  such a text could run a guarded command unseen [446].
- On Windows, the engine that draws the app's windows (Microsoft's WebView2)
  is now told not to send Microsoft a report when one of its processes
  crashes.
  By default it does, as far as Windows' setting for diagnostic data allows,
  and such a report can hold text a terminal showed. The reports now stay on
  your computer; the page about trust says where [447].
- The Files tab asks before it sends a password you typed to a host whose
  address changed since, with the question a terminal shows. **Reconnect**
  sent it to the new address without asking [453].
- A password you typed in the Files tab is not sent again once the device
  may have refused it, also when the device then let you in with another
  answer (a passcode, a new password), or a transfer over SCP was refused:
  the tab asks for it again. Before, every Reconnect and every SCP transfer
  sent it again, a failed attempt each time that could lock the account.
  The interface no longer keeps the password; the core does, until the tab
  closes or the vault locks [453].
- On a telnet host with local echo and login answers from the profile, what
  you type at a password or privilege question of its platform's own (such
  as `PIN:`) is no longer shown nor written to the session log, also when
  the device asks it on the line of its prompt or of a refusal, and when you
  have not approved the platform's definition on this computer. Only
  questions with the usual words, such as `Password:`, were hidden [456].
- The command guard asks about a command with a tab inside a word. After an
  ambiguous start of a word, Cisco IOS leaves the line as it was at a tab,
  so a pasted `re`, tab, `load` and Enter ran `reload` with no question. A
  line with tabs is now also read without them, on every host. A pasted table
  or an indented configuration asks nothing for its tabs, unless the first
  cells of a row join up into such a command [462].
- An anti-idle text that runs a guarded command only when it is typed again
  is never sent, nor asked about: `"load\rre"` left `re` on the line, and
  the next interval completed `reload`. Keypad Enter counts as an Enter
  there too [462].
- An anti-idle text with a key that brings back earlier text (the up and
  down arrows, `^P`, `^N`, `^R`, `^Y`, `^_`) is never sent, nor asked about,
  as what it runs cannot be read from it [462].
- The command guard asks about a command between two control characters. In
  the text of a key you mapped, `x^Oreload^Oy` ran `reload` with no question
  outside production, as `^O` runs the line in a shell; in a paste the card
  did not name it [470].
- The command guard asks about a command that a tab completes. In a Linux
  shell a pasted `rebo`, tab and Enter ran `reboot` with no question. A
  command guarded in full (`reboot`, `poweroff`, `halt`, `systemctl reboot`)
  now counts from three letters on when a tab ends it. An anti-idle text or a
  break sequence that does either is never sent [470].
- A wrong password no longer goes to every host of a job, which could lock
  an account that all of them share (TACACS+, RADIUS, Active Directory).
  Until one host has accepted a credential profile's password, one host at a
  time is sent it. If that host refuses it, the others are not tried and say
  so, as in "Not tried: r1 refused the password". When the devices have
  accounts of their own, **Go on anyway** (in the pre-flight, the job's
  results and the run) logs in to every host, and so does `--go-on-anyway`
  in `enodix-cli run` and `backup` [488].
- The same goes for connecting to many hosts at once: **Connect to all
  hosts** on a folder, **Connect** on a selection, and the tabs of a
  restored layout. A host you connect to on its own is always tried [488].
- A schedule no longer sends a refused password again each time it runs.
  Its hosts show as not tried until you change the credential profile, or
  run the job yourself and a device accepts the password [488].
- Masking a configuration no longer hides a word such as `clear`, `md5` or
  `ENC` and leaves the password after it. It also covers more commands (such
  as RADIUS `server-key`, NHRP, RIP and PIM authentication, and TerminAttr's
  `-cvauth=key,`), masks the rest of a line after a secret from the first
  word it does not know, and reports such a line under **May hold a secret**.
  The next run commits the hosts whose masked text changed [489].
- **If you use the git store, look through what it has already committed**,
  its history too, and change the passwords you find: a later commit does
  not remove them from the history. These forms could be left readable.
  Routing: `isis password`, `area-password` and `domain-password` with
  `clear` or `md5`, `isis authentication key`,
  `ip rip authentication string`, `ip nhrp authentication`,
  `hello-authentication`, `authentication mode hmac-sha-256`, OSPFv3 keys
  after `ipsec spi`, `mpls ldp password`, `ip msdp password`,
  `tcp-md5-auth`, `glbp` and `vrrp ... authentication` without `text`.
  Servers: `server-key`, short type 7 keys after `pac key` and
  `client ... key`, `-cvauth=key,`, `-ingestauth=key,`,
  `ntp authentication-key` with an algorithm other than `md5`, `sha1` or
  `sha256` or with Junos's `value`, and a password with `@` or `/` in a URL.
  SNMP: `snmp-server user` with `sha-256`, `sha-384`, `sha-512` or `sha-2`,
  and `snmp mib community-map`. Tunnels and links:
  `authentication local pre-share key 6` and `remote`, `set session-key`,
  `sap pmk`, `shared-key`, `passphrase`, and the numbered `secret 1 7` of an
  EOS shared-secret profile. On platforms you added yourself: `clear`,
  `encrypted`, `ENC`, `psksecret`, `pre-shared-key key`, `ciphertext` and
  `password=` [489].
- Each window may now use only those of the app's commands that its own page
  needs.
  The window that shows a job run, for example, can no longer log in to a
  device, type into a session or change a host, even if somebody managed to
  run a script of their own in it. No window goes to another address or opens
  a window by itself either [493].
- A login that an RSA key could sign only with SHA-1, because the device does
  not say that it accepts SHA-2, now shows a warning in the session and in the
  **Legacy crypto** marker, with the switch off too. Every such login still
  works in this release. **A coming release will refuse it** unless Legacy
  crypto is on for that host or jump host, and always where your organisation's
  policy forbids outdated algorithms. To be ready, use an Ed25519 or ECDSA
  login key, or turn on Legacy crypto for the hosts the warning names. Jobs,
  their kept runs, `enodix-cli run` and `backup`, and the tunnels of scripts
  name them too [497].
- The app's Python setup installs a library only if its file is the one the
  app was tested with: every version it can install is listed with its
  SHA-256, and anything else under that version, from a changed mirror for
  example, is refused. Setting up an environment again downloads the ticked
  libraries again (or takes them from pip's cache), to check them [501].
- No package is built from source on your computer any more: the app ships a
  ready-made package of pyeapi, which NAPALM needs and which is published as
  source only [501].
- After a switch to another workspace, nothing left open from the one before
  acts on a host or a credential profile of the same name in the new one.
  Before, **Connect all** and the closed tabs of a restored layout opened the
  new workspace's hosts, a login form still open sent the user name and
  password typed for one device to another, the form for a profile in
  **Logins** saved over the new workspace's profile, and **Files** in a
  session window opened the files of the other device. These now close with
  their workspace and a notice says what closed, **Files** says which
  workspace to open first, and the app refuses whatever names a host, a
  profile or a secret of a workspace that is not the open one [518].
- With **Lock when the computer locks or sleeps** on, the vault is locked
  also when an unlock is still running as the computer locks. That unlock
  used to finish afterwards and leave the vault unlocked on a locked
  computer; it is now refused, and the app asks for the master password
  again [615].
- A host whose jump host, proxy or proxy command is set in a `_folder.yaml`
  but cannot be read (`jump_host: [bastion.yaml]`, or a file with the marks a
  git merge leaves) is no longer connected to directly, around it. Sessions,
  reconnects, Files tabs, port forwards, jobs, tunnels, `enodix-cli` and the
  Python package refuse it until the file is put right, and say which file it
  is. The serial console still works, and so does a host or a nearer folder
  with a jump host or proxy of its own [620].
- A device can no longer open an SSH channel of a kind that only a client may
  open. Such a channel led nowhere, but it was accepted and used memory
  [687].

### New

- A credential profile can log in with the key file of a security key (a
  YubiKey or another FIDO2 key; `ed25519-sk` and `ecdsa-sk`), without an SSH
  agent. When the device accepts the key, the app asks you to touch it:
  through the Windows Security window on Windows, through OpenSSH's
  `ssh-sk-helper` on Linux. Jobs leave such hosts out and say why, as nobody
  may be there to touch the key; behind a jump host with such a key they run
  while the app is logged in to it [124].
- The connection to a jump host is kept once it is logged in and used again by
  the next session, Files tab, port forward, job or script tunnel through it
  with the same login, so a jump host that wants a one-time code or a touch of
  a security key asks for one, not one per tab. This is on by default: a
  connection stays as long as something uses it and 5 minutes after, which
  Settings, **Share jump host logins**, changes, down to never. After 12
  hours the next session logs in again; what is open goes on. The header
  says when a session goes over a shared connection, and **Close shared
  connections** ends them all. While one is open, the app reaches the devices
  behind that jump host without asking for its login again; the trust page says
  what that means [125].
- A job's list says which jump hosts are logged in to already and runs the
  hosts behind them. For a jump host whose login has to be answered or needs a
  touch, it offers to log in now, and then counts its hosts. A job, in the app
  or with `enodix-cli`, logs in to a jump host once instead of once for each
  host [125].
- Port forwards are added, changed and removed in the host editor (and a
  folder's details): an inherited one is shown with where it comes from and
  can be turned off for the host, and what the app refuses (a port out of
  range, an address the workspace does not allow) is shown under the form.
  A host can also have forwards of your own, kept on this computer only and
  never in the workspace: a session opens each without asking while the
  host is reached as when you added it (its address and port, jump hosts,
  proxy, credential profile and legacy crypto); otherwise it asks, until
  you keep it for where the host is now. The forwards list marks them as
  yours [126].
- **Port forwards** on an SSH host (its context menu, its details, the
  command palette) opens the host's port forwards in a tab of their own,
  with no terminal and no shell on the device. It asks what a terminal
  asks before a forward opens, lists each forward with its state and how
  many connections it carries, stops and starts them one by one, and closes
  every port with the tab. A lost connection says why and is made again
  only when you ask [126].
- The card of a connection that failed because the device and enodix have no
  algorithm in common shows the SSH version the device names. **Copy** on it
  copies that version and the algorithms offered, for a report. enodix adds
  neither the name nor the address of the host [130].
- **Send break** works over SSH and raw TCP to a console server: set the
  host's new **Break sequence** (`break_sequence`) to what the console
  server takes for a break, such as `~b`, and the menu and a key mapped to
  Break type it. As the workspace may be written by others, the app shows
  the text and asks before it first types it, and never sends one that runs
  a guarded command, by itself, typed again or together with the host's
  anti-idle text, in any order; it then says to change that text. A sequence you always send is in the
  approvals of Settings, and asks again once you take it back. A
  reconnect takes the sequence the host sets then [136].
- **Send file…** and **Receive file…** now work through a console server:
  XMODEM, YMODEM and ZMODEM run over telnet, raw TCP and SSH sessions, not
  only on a serial line (SSH had ZMODEM alone). Over telnet the session asks
  for the BINARY option while the transfer runs, so every byte passes
  unchanged, and says so when the console server refuses it [136].
- XMODEM and YMODEM receives are bounded as ZMODEM's are: 1 GiB in all and
  16 MiB kept free on the disk. YMODEM asks before it takes more, or more
  than 100 files; XMODEM, which says no size, stops [136].
- A temporary FTP server, beside the TFTP and SFTP servers, for old devices
  that copy a file only over FTP (`copy ftp: flash:`): **FTP server** in the
  palette starts it for one folder, on one address, for a limited time (30
  minutes unless set), answering only the devices of open sessions unless
  told otherwise. FTP is not encrypted, and the panel says so. Each start
  makes its own user name and password, never stored; there is no anonymous
  login. Passive transfers use TCP ports 28021 to 28036, which a firewall
  must allow beside the server's own; a data connection only ever goes to
  or comes from the device's own address. It is read only unless new files
  are allowed (never replacing one), never changes a file in ASCII mode and
  warns when a device uses it, and shows in the status line with **Stop**
  while it listens. No workspace, job or script can start it [137].
- A temporary SFTP server, beside the TFTP server, for devices that copy a
  file over SFTP (`copy sftp: flash:`): **SFTP server** in the palette starts
  it for one folder, on one address, for a limited time (30 minutes unless
  set), answering only the devices of open sessions unless told otherwise.
  Each start makes its own user name, password and host keys, shown in the
  panel and never stored; it serves SFTP only (no shell, command, `scp` or
  forwarding), read only unless new files are allowed (never replacing,
  renaming or removing one), and shows in the status line with **Stop**
  while it listens. No workspace, job or script can start it [137].
- Session logs can also go elsewhere: **Copy logs to** (Settings, Session
  logs) copies each finished log and the record of hashes to a folder, for
  example on a file server, and catches up when it was away. **Syslog
  server** sends each line as it is written, over TLS, TCP or UDP (RFC 5424).
  `enodix-cli logs check --copy` checks such a folder. A target that does not
  answer never holds a session up, and a log that cannot be copied no other
  one; Settings and Today say so. Both are off until you set them, on this
  computer: a workspace cannot [154].
- The app keeps a record of the session logs beside them: a chain of
  SHA-256 hashes, one file per day in the log folder's `integrity` folder.
  **Check the logs** (Settings, Session logs) and `enodix-cli logs check`
  compare the logs with it and name each one that is missing, changed or
  added. The record is not signed, so it does not find a change by someone
  who rewrote it too: keep the hash the check prints somewhere else and give
  it to a later check with `--expect`, which also names each older log that
  the record says was moved, finished or deleted since [154].
- A Python script run as a job can drive a session you have open, once you
  let it: `enodix.session("r1")` asks you with a card naming the job and
  the open sessions, and gets only those you tick, for that run. What it
  types goes through the same checks as a paste (the command guard, the
  production question showing the lines, your paste settings), a line
  with a control character is refused, and the multi-send group never gets
  it. `send`, `read` and `expect` (with a timeout) work on what the session
  shows. A card lists what scripts hold, each with Take back; typing in
  the session takes it back too, and the grant ends with the script. Each
  grant and each text sent is in the session log and the activity record
  [161].
- Drag a file, several ticked files or a folder from the Files tab to the
  desktop or a folder's window, and it is downloaded there, with the same
  progress, Cancel and checks as Download. It works on Windows, and on Linux
  with the file managers of Xfce, Cinnamon, MATE and KDE; GNOME's gives other
  programs no way to do it [167].
- Releases now come for ARM64 too: an installer and a portable zip for
  Windows on ARM, and a .deb, an .rpm and an AppImage for Linux on ARM64.
  Installed copies on Windows on ARM update themselves like the x64 ones
  [172].
- Each release now carries CycloneDX bills of materials (the Rust crates of
  the app and of `enodix-cli` for each platform, and the npm packages of the
  interface), and GitHub attests where every release file was built: check a
  download with `gh attestation verify` (the install guide's "Verify a
  download") [175].
- On Windows, installed copies from this version on also trust a spare update
  key: if the release key is ever lost, they can still update themselves [175].
- On Windows, the settings of the policy can come from Group Policy too, from
  the registry key `HKEY_LOCAL_MACHINE\SOFTWARE\Policies\enodix`.
  `enodix-cli policy template <folder>` writes the template (ADMX and ADML) for
  the Group Policy editor. With a policy file as well, the rules of both hold
  [176].
- An administrator can decide some settings for everybody who uses a computer,
  with one small file that only an administrator can write:
  `C:\Program Files\enodix policy\policy.yaml` on Windows,
  `/etc/enodix/policy.yaml` on Linux. `legacy_crypto: forbidden` keeps every
  SSH connection to modern algorithms, whatever a workspace says, and closes
  the tab with the system's ssh. `update_check: forbidden` stops the app from
  looking for and installing newer versions; `required` makes it look at each
  start. The window locks what the policy decides and lists it in Settings
  under **Set by your organisation**. A mistake in the file closes nothing
  else, and a notice stays until it is put right. The policy guides the
  installed program; it does not stop a user who runs another one. Without a
  file nothing changes [176].
- `enodix-cli policy` shows the policy of the computer (`--json` for
  inventory tools), and `enodix-cli policy check <file>` checks a file before
  you roll it out [176].
- An administrator can require session logs for everybody who uses a computer,
  with `session_logs: required` in the policy. Every session to a device is
  then logged, whatever a workspace says. One whose log cannot be written does
  not start, and a job that cannot be recorded beside the logs sends
  nothing [176].
- `log_folder` and `log_syslog` in the policy say where session logs go: a
  folder, in which each user has one of their own, and a syslog server that
  gets them as they are written. Settings show both, locked [176].
- An administrator can require the vault for saved logins, with
  `vault: required` in the policy. Logins already in Credential Manager or the
  keyring are then listed but not used until the user turns the vault on, which
  moves them in; it cannot be turned off again. Scheduled runs cannot use the
  vault, so they do not run under this rule [176].
- `vault_lock_minutes` in the policy is the most minutes without input before
  the vault locks: a user can choose fewer. `vault_lock_with_computer: required`
  locks it whenever the computer locks or sleeps [176].
- An administrator can close ways around the network's own rules with the
  policy: `agent_forwarding: forbidden`, `port_forwards: forbidden` (local,
  dynamic and remote), `script_tunnels: forbidden` (scripts to devices behind a
  jump host or a proxy), `temporary_servers: forbidden` (TFTP, SFTP and FTP) and
  `shared_jump_logins: forbidden`. `shared_jump_login_minutes` instead limits how
  long one login to a jump host serves new sessions. What is open goes on, but
  gets no new connections and no agent, and a running server stops [176].
- An administrator can say with the policy what a workspace may start and where
  one is opened from: `script_jobs: forbidden` (jobs that run a Python script of
  the workspace), `proxy_commands: forbidden`, and `workspace_folders`, a list of
  the only folders workspaces are opened from [176].
- A credential profile can take its password, key passphrase or enable secret
  from your team's secret manager (1Password, Bitwarden, HashiCorp Vault or
  `pass`) when a login needs it. The profile keeps only where the secret is;
  the app runs the manager's own command line client, once for all the hosts
  of a job, says who is being asked, and holds the secret in memory for 30
  seconds, or until the job ends. `enodix-cli` reads such a login too, through
  the running app or by itself. Settings, **Secret managers** shows the
  program run for each. An earlier version of the app cannot read such a
  profile and, with the vault on, cannot open a vault that holds one. It has
  been tested with a stand-in program, not yet with the managers' real
  clients [177].
- A session's tab can be dragged out of its window: onto another window, where
  it takes the place it is dropped at, or outside every window, where it gets
  a window of its own. The session stays connected, with its scrollback and
  its place in the multi-send group, and Escape calls the drag off. On Linux
  with Wayland the other window cannot show where the tab would go before you
  let go, and the desktop chooses where a new window opens [209].
- A local shell of your own: any program, with its arguments, added in
  Settings under **Local shell** and listed beside the computer's shells
  there, in quick connect and in the palette. It is kept on this computer only,
  never in a workspace, and a program that does not exist or is no program is
  refused with the reason [210].
- Git Bash is listed among the local shells by itself when Git for Windows is
  installed, and the palette has an entry for each local shell [210].
- Settings list every approval kept on this computer, for every
  workspace: platform definitions, backups on login, proxy commands,
  forwarded agents, port forwards, anti-idle texts, CA files, log folders
  and retentions that delete. Each says what it covers and when you gave it
  (one given in an earlier version says that its date is not recorded), and
  can be taken back, alone or all at once. The question comes back at the
  next connection, job or backup; a session already open keeps its forwards,
  forwarded agent, proxy command, anti-idle text and log folder until it
  ends [211].
- Session windows come back after a restart. The layout offered at the next
  start, and a layout you save by name, now keep each window made with "Open
  in new window": its tabs and panes, their sizes, and where the window was on
  the screen. They open again with every tab closed, and nothing connects by
  itself: "Connect all" in a window leaves production hosts to their own
  buttons, as in the main window. A window that was on a screen you no longer
  have opens on one that you do [233].
- The Jobs view and a run's tab name the schedule of a run that
  `enodix-cli --scheduled` made, and show a scheduled run that ran nothing
  as not run, with why [329].
- `enodix-cli run` and `backup` take `--scheduled <name>` for a run a
  scheduler starts. It needs `--expect-digest`, never asks anyone (the
  logins come from the keychain only, never from the running app or the
  vault), and the kept run names its schedule. When the logins are in the
  vault, or the plan is not the one reviewed, nothing runs: the app's runs
  list it as a run that did not run, saying why, and the exit status is 5.
  This adds exit status 5 to the command line's contract; the Python
  package names it `EXIT_NOT_RUN` [329].
- Schedules: a saved job or a config backup can run by itself, every day
  or on some days at a time, or every few hours. Set one in the Jobs view
  after seeing its plan; each run runs only that plan, and once the job
  or its hosts change it runs nothing and asks for a new review. The app
  registers it with Task Scheduler on Windows (as you, while you are
  logged on, with no window) or as a systemd user timer on Linux, lists
  when it is next due and how its last run went, removes it with its
  saved job, and checks the registered tasks when it starts. Schedules
  are kept on this computer, never in the workspace, and each runs the
  folder it was set in: another copy of the workspace lists it without
  changing it. Uninstalling on Windows removes your tasks (an upgrade
  keeps them); on Linux, run
  `enodix-cli unregister-schedules --yes` before removing the package.
  The portable copy, the AppImage and macOS cannot set schedules [329].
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
- Pre-flight of a script job and of **Fill in from devices** names the hosts
  that have Legacy crypto on: the Python libraries cannot reach a device that
  has only SHA-1 key exchanges or `ssh-rsa` host keys. The guides say what to use instead [496].
- Where your organisation's policy forbids outdated algorithms, the Nornir
  inventory and **Fill in from devices** have Paramiko, Netmiko and the NAPALM
  drivers that go through Netmiko leave them out as well. Scripts that connect in
  another way can use `enodix.disabled_algorithms()` [496].
- The first time you save a password in a credential profile, the app asks
  where your logins should be kept: in this computer's keychain, with nothing
  to type at the start, or in the vault, one encrypted file behind a master
  password. It asks once, not at all if you have profiles already, and
  Settings can change it later [509].
- Job runs can be deleted by age: **Delete job runs after** in Settings,
  under **Job runs**. It is off as it starts and asks before it deletes runs
  at once. The newest run of each saved job and of each schedule stays [510].
- A guide page, "Coming from another client", lists the main things
  SecureCRT, MobaXterm, PuTTY and Termius have that enodix does not, and what
  to do instead. The roadmap now says that remote desktops (RDP, VNC), a built-in
  X server and a FIPS mode are not planned [511].
- The command guard also asks before `switchport trunk allowed vlan` with a
  number or `none` on IOS, NX-OS and EOS, also when shortened
  (`sw tr al vl 10`): without `add` it replaces the whole list, and every
  other VLAN stops. The question says so. With `add`, `remove`, `except` or
  `all` nothing is asked. A job that sends such a line now needs your yes to
  it before it starts; a schedule and `enodix-cli run` leave the host out
  unless guarded lines are allowed [541].
- A job run names the saved job it was started from, in the list of past runs
  and in its tab [602].
- The record of hashes beside the session logs now also tells of the config
  backup made as you log in, of what the Files tab changed on a device (files
  sent, saved in the editor or deleted, folders made, names and permissions),
  and of a yes for one session to forward the SSH agent or open a port forward.
  A file sent has its SHA-256 there; what was typed in the editor has none
  [616].
- **Check the logs** and `enodix-cli logs check` now also compare the versions in
  the config history with the record beside the logs, and name one that was
  changed or deleted on disk by anything but the app. Versions kept from now on
  are covered; what a host's retention settings delete, and what moves with a
  host that is renamed, is recorded and nothing wrong [617].
- A key in a host file or a `_folder.yaml` that is nearly one the app knows,
  such as `enviroment`, is listed among the workspace's problems with the key
  it looks like. It was ignored without a word. The file loads as before
  [620].
- `enodix-cli inventory` gives each host a `way_error`: why nothing should
  connect to its address [620].
- Python scripts reach devices that need Legacy crypto. The Python libraries no
  longer have the outdated algorithms, so for the hosts with Legacy crypto on
  enodix logs in to the device itself, with the saved login and the host key you
  trusted, and passes the session on to Netmiko, scrapli or NAPALM. Scripts that
  use the enodix inventory for Nornir with Netmiko, scrapli or NAPALM need no
  change (one that connects to such a host behind a jump host with another library
  sets `legacy_login: False`), and **Fill in from devices**
  does it for Cisco IOS, NX-OS over SSH and Arista EOS. Other scripts ask with
  `enodix.tunnels(..., legacy_login=True)`, or `enodix-cli tunnel --legacy-login`
  [667].
- **Neighbours**: ask your devices over LLDP and CDP what is connected to which
  port, and add the devices the workspace lacks as hosts. You start the search
  with **Find neighbours…** on a folder or host, and you choose what is added,
  where and under which name. A device that may be in the workspace already is
  shown as uncertain and not offered. The list can renew itself every few hours
  or days; that is off unless you turn it on in Settings, and it never
  changes the workspace [684].
- Ping, traceroute, a subnet calculator and a MAC vendor lookup, in a tab beside
  your terminals. Right-click a host for **Ping** and **Traceroute**, or press
  Ctrl+K for all four. They take IPv4 and IPv6 and need no administrator rights.
  Ping and traceroute go from your own computer: for a host behind a jump host
  or a proxy the tab says that the result means little, and sends nothing until
  you ask again. The MAC vendor list ships inside the app with its date, so
  nothing is looked up online. See the Network tools guide [685].
- A file send or a file fetch can be saved as a job, run again with one click,
  put on a schedule and run with `enodix-cli run`. Such a job names files on
  your computer, and the workspace may come from somebody else, so the app
  shows what it would do and asks before it runs one here for the first time,
  and again when the job changes. Your yes is listed in Settings under
  Approvals [686].
- Before a job sends a file, the app asks every device how much room it has,
  and nothing is sent until all have answered. When the file does not fit on a
  device, or a device does not say, you decide what to do. Where SFTP does not
  say it, the app runs `dir` on Cisco IOS and NX-OS; a platform definition can
  name another command with `free_space_command` [686].
- X11 forwarding: the windows of graphical programs on a Linux or Unix server
  can open on your own screen. It is off unless a host or folder turns it on
  (`x11_forwarding: limited` or `full`), asks on your computer before the
  login, and shows a marker with **Stop** while it is on. `limited` keeps the
  server out of your other windows, though it can still read what you copy;
  `full` has no limits and asks in every tab. It needs an X server on your
  computer, such as VcXsrv on Windows. An administrator's policy can forbid it, or
  `full` alone [687].
- The Files tab lists the files of Cisco IOS and IOS-XE devices, which have no
  SFTP: **List files** runs `dir` on the device when you ask, shows names,
  sizes, dates and free space, and fetches a file from its row. It changes
  nothing on the device, and shows the device's own text when it cannot read
  an answer with certainty [689].
- **Ctrl+K** now has every action of the session in front, the jobs of the
  selected hosts by name, and each theme. It opens with the hosts you
  connected to last [705].
- A right-click in the terminal opens a short menu: **Copy**, **Paste**,
  **Select all** and **Search**. Right-click paste, if you turned it on, stays
  as it was [705].
- **Ctrl+K** takes an address that is none of your hosts' and opens Quick
  connect with it; its hosts show their environment [705].
- The CSV import says when a new row has the address of a host you already have
  under another name [705].
- **Find a setting** in Settings, which leaves only what has the words you
  type, and an entry in the palette for each section [705].
- **Interface size** makes the whole window larger or smaller [705].
- The Jobs view starts jobs: **New job**, on the folder chosen beside it [705].
- Themes that colour the whole window, terminals included: Graphite, Dusk,
  Ember, High contrast, Nord, Gruvbox Dark, Dracula and Solarized Dark when
  the app is dark, Daylight, Fog and Solarized Light when it is light.
  Settings say which one is shown when. The app's own dark and light
  colours are now Graphite and Daylight; a terminal colour scheme you chose
  stays as it was [705].
- **Line height** in Settings puts more room between a terminal's lines,
  and **Cursor** turns its blinking off [705].
- **Configuration checks**: write rules for what your devices' configurations
  must have and must not have, per platform, and enodix checks the latest
  backup of each host against them. A finding opens the backup at its line, a
  host can be an exception with a reason, and the results can be saved as CSV.
  A finished backup says which hosts started to fail. Nothing connects to a
  device. The rules are yours, in `_checks.yaml` in the workspace; a few
  examples help to start. `enodix-cli check` does the same without the
  window [710].
- **Results as a table**: after a snippet ran on many devices, **Show as table**
  puts their answers to a show command in one table, to sort, filter and save as
  CSV. It works for past runs too, and nothing more is sent to a device. A device
  that no template fits is named under the table, with the reason. enodix
  ships the templates of ntc-templates for about 990 commands; your own TextFSM
  templates go in `_templates` in the workspace and come first [712].

### Changed

- Platform definitions and a host's platform setting say which built-in
  platform has not been verified on a real device: NX-OS [86].
- The host a local forward (`L`) reaches must be written with letters,
  digits, `.`, `-` and `_`, as a remote forward's already was: a name with
  another character is a problem of the file [126].
- A forward in a host's or folder's file that cannot be used is left out
  alone and named among the workspace's problems; the file's other
  settings (a folder's jump host, credential profile, proxy) still count.
  Before, the whole file's settings were dropped, or the host not loaded
  [126].
- A device whose Diffie-Hellman group exchange sends too small a group is
  reached when it also offers a fixed group the session takes: the session
  still refuses the small group, and connects once more without the group
  exchange. That is `diffie-hellman-group14-sha256` or stronger, or
  `diffie-hellman-group14-sha1` with **Legacy crypto** on. With the switch
  off, the message now says so when turning it on would help this way. No
  login is tried on the first connection [130].
- Closing the app finishes the logs of the sessions still open (what waited
  to be written, and the lines saying when and why they ended), waiting at
  most 3 seconds. Before, they could stop in the middle [154].
- The trust page says plainly that session logs, job results and config
  backups are not encrypted by the app, and that this is left to BitLocker
  or LUKS [154].
- The Python environment the app sets up pins `cryptography` 51.0.1
  (was 50.0.2), the first version since 46 with wheels for Windows on ARM,
  so the setup works there too, with Python 3.12 or newer (PyYAML has no
  builds for older ones there): from an older Windows ARM64 Python the setup
  now says what it needs before it installs anything, instead of failing in
  pip [172] [501].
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
- The Nornir import with **Keep groups as folders** reads a group named by
  its path below its parent group (`Madrid/Lab` whose parent is `Madrid`)
  as the folder `Lab` in `Madrid`, so the groups the Python package gives
  a workspace's folders come back as those folders. Any other group name
  with a `/` is still refused as a folder. When two groups make one folder
  (`Lab` and `lab`, or `Lab` and `Madrid/Lab` both below `Madrid`), the
  import's report now names the second group [255].
- A scheduled run (`enodix-cli run` or `backup` with `--scheduled`) that
  cannot be planned or started is now kept with the app's runs as a run
  that did not run, saying why, and exits with 5: a saved job whose folder,
  snippet or filter is gone, a limit naming a folder, filter or host that is
  gone, no host that can run (the reason lists the hosts left out), a
  variable with no value, or a saved job that now runs a Python script.
  A saved job that is gone itself, or a run that cannot be written, is
  still exit 1 with nothing kept [329].
- The name `--scheduled` takes loses the blanks at its ends, and a name of
  only blanks is refused (exit 2): the rule the app's schedules follow
  [329].
- The command guard asks about shorter forms of each platform's
  destructive commands. For EOS, FRR, Junos and SR Linux these are the
  forms the lab's devices accept (cEOS 4.36.0.1F, FRR 10.2.1, cJunos
  Evolved 25.4R1.13, SR Linux 24.10.1); for IOS and NX-OS they follow each
  vendor's documentation of abbreviations. On IOS `er st` and `erase` with
  anything after it, `fo flash:` and `fa`; on Junos `req sy r`, `req sy h`,
  `req sy po`, `l f` and `res ro`; on EOS `z c`, `conf r`, `cle bg *` and
  `no router bg`, and `zerotouch disable` (it reloads the switch); on FRR
  `c ip b *`, `cl b *` and `no router bg`; on NX-OS `format`. On a host
  with no platform, `format` still counts from `form`, so a shell's `for`
  loop is not asked about [354].
- **Config git store** can be a folder inside another git repository, which
  was refused before. Settings say what follows (every backup commits into
  that repository, and the configurations go wherever it is pushed) and asks
  once before the first commit. A schedule or `enodix-cli` refuses such a
  folder until you allowed it in the app. Nothing is committed while that
  repository is in the middle of a merge or a rebase, or on no branch [358].
- A **Config git store** that is a submodule asks once too, also one you use
  already, and needs a branch checked out in it. Until then nothing is
  committed there and each run says why [358].
- `enodix-cli netbox apply` without `--rename` lists the hosts whose device
  has another name in NetBox or Nautobot now: each on standard error as
  `r1 would be renamed r1-new (run with --rename)`, counted in the summary,
  and in its JSON as `would_rename`. The preview says the same in those
  words. Renames are still followed only with `--update --rename` [360].
- A session that reconnects by itself, with its login in a secret manager,
  asks the manager only once the device answers. Before, each try could show
  you a prompt while the device was still down, and one that nobody answered
  ended the tries. A first connection, a reconnect by hand and jobs ask as
  before. When a jump host's own login is in the manager, that one is still
  asked for while the device behind it is down [468].
- A job on a console (telnet, serial or raw TCP) whose login is refused says
  "the device refused the login" instead of "no prompt after logging in"
  [488].
- A job sends a password in the way the device took it before (the password
  method or keyboard-interactive), so a wrong one counts once per device
  and not twice. The app remembers the way for each device, never the
  password [488].
- `enodix-cli run` and `backup` exit with 1 when hosts were not tried, and
  their JSON has the new host state `notTried` with its `reason` [488].
- A workspace file larger than 4 MB is not read. It is named in the list of
  problems and the rest of the workspace opens; before, the app read it whole,
  however large it was [502].
- The trust page now says that a config backup into a git repository runs that
  repository's hooks as you, in a scheduled backup too, and advises a
  repository that only you can write to [503].
- `enodix-cli run` and `backup`: the plan's digest now also covers how many
  hosts run at once (a saved job's `parallel`), the terminal type, the
  platform's prompt and privilege question, the pause between a snippet's
  steps, and the secret patterns and guarded commands a workspace adds to a
  platform. Before, a job reviewed for one host at a time could be changed to
  50 and still run on its old digest. **Every digest taken before no longer
  matches**: run the same command with `--plan` and give the new digest to
  each scheduled run [504].
- `--plan` says how many hosts run at a time (`parallel` with `--json`), and
  so does the review of a schedule in the app [504].
- Closing a serial session during a file transfer no longer types into the
  device what you typed while the file was moving. SSH, telnet and raw TCP
  sessions already did not [508].
- On a serial or SSH session, the bar of a file transfer shows as soon as you
  start it, also while what you typed before is still being sent [508].
- A config backup that keeps a version with less than half the lines of the
  one before says so in the job, in the run and in `enodix-cli` [512].
- A workspace that changes the built-in `ios`, `eos`, `frr` or `nxos`
  definition is asked to approve it once more, because these definitions
  gained patterns: until you do, a job with one of its hosts does not start,
  a scheduled one included, and backup on login asks again. A scheduled snippet
  on `ios`, `eos` or `nxos` hosts asks to have its new digest reviewed too
  [512].
- Deleted hosts and folders go to the system's recycle bin where there is one
  (the trash on Linux) [516].
- A copy of the app started with a data folder of its own (`ENODIX_DATA_DIR`: a
  portable copy, a separate profile) now has saved logins of its own in the
  keychain. The first start with a data folder used before, on each computer,
  copies the logins of the workspaces used there; the installed app keeps its
  own. From then on a login changed or removed in one is not changed or removed
  in the other, and a new data folder starts with none. The install guide says
  what copies on one computer share [519].
- `enodix-cli clear-keychain`, and uninstalling with your data deleted, leave
  the logins of such copies. Run with `ENODIX_DATA_DIR` set to a data folder it
  removes that folder's own, and only those; for a folder that has none, or was
  moved or copied and not started with since, it now removes nothing and fails,
  where it removed the installed app's before [519].
- **Config git store** in **Settings** now counts for the open workspace
  only, and a repository takes one workspace. Before, two workspaces with a
  host of the same name overwrote each other's file in the one repository.
  **If you use the git store with several workspaces, choose a repository for
  each after the update.** Until then the first to be backed up keeps the one
  you named and the others are not committed, even where no names clash. Their
  backups are kept, and the run's tab gives the reason, for a scheduled run
  too [531].
- In a guarded command of your own, `<number>` now stands only for a word that
  begins with a digit, such as `10` or `10,20-30`. Until now it stood for any
  word, as every other name in angle brackets still does [541].
- The README says that enodix is built with AI assistance [544].
- An SSH connection whose device answers nothing is given up after 3 minutes,
  instead of 45 seconds with the default timeout: IOS-XE answers no keepalive
  while a slow command such as `show tech-support` runs, and its session, or
  the script behind it, was cut. The setting **Keepalives that may go
  unanswered** still decides where it is set [667].
- A snippet with steps answers a pager (`--More--`) with a space, in a terminal
  and in a job, instead of waiting until the step's time runs out. A space is
  sent only for a line that is the pager alone, never at the device's prompt
  [686].
- A file job, also one that runs with nobody watching, sends nothing to a
  device that says the file does not fit [686].
- The views **Config backups** and **Credentials** are now called
  **Backups** and **Logins**, as the rail says [705].
- In a job and in every import, **Back**, **Next** and **Cancel** stand
  together at the end. The highlight rules and the platform definitions close
  with their tab, like every other view [705].
- The Files tab is calmer: a file's own buttons are quiet words until the
  pointer or the keyboard is on them, and **Upload** and **Download** keep
  their names in a narrower pane [705].
- Every narrow pane folds its buttons into its **…** menu, not only the one at
  the window's top right [705].
- With several panes open, a production pane has a red frame round all of it,
  tab included, while it has the keys. A production pane alone has it while a
  paste or snippet asks, or always with **Red frame** in Settings. Before,
  the red border was always on, and on the terminal only [705].
- The pane that has the keys has a bar over its tab, the status line says
  where typing goes, and a session's state is told by shape too: a filled
  circle, a ring or a cross [705].
- The host list and the tabs show each host's environment as a line at their
  left edge: solid for production, dashed for staging, dotted for lab. The
  word stands where the line starts, not on every row, and a host's name
  keeps its room: a long one no longer gives way to its address [705].
- Every menu works the same way: letters jump to an entry, an entry that
  cannot be used says why, and Escape gives the keys back to where they
  were [705].
- A host's config history opens on what the newest version changed, at the
  first change; **Full text** shows the whole configuration [705].
- The terminal's search starts at the prompt and goes up: **Enter** for the
  match before, **Shift+Enter** for the one after [705].
- The question about a host key names the host of your workspace it is about,
  a jump host on the way too [705].
- A job's tab names the snippet and shows the lines each host gets before you
  press Next; its time limits and error rule are folded away. A host that will
  be refused says so in the list [705].
- A closed session has a **Reconnect** button beside "Press Enter to
  reconnect", and its environment's line turns grey [705].
- Of several panes, the one with the keys has a frame round it in every
  environment, in production's red only for production [705].
- Dates in jobs, runs, files and backups are all written the same way, as
  2026-12-27 05:55:04 [705].
- A session's header reads as a prompt: environment, the sign of the host's
  role, name, address and what it goes through. What passes (Login answered,
  Backed up) leaves after a few seconds and stays in the name's tooltip [705].
- **Files**, **Snippets** and the terminal's search are buttons in the header,
  one click each; a narrow pane keeps them in its menu [705].
- New typefaces, bundled: Atkinson Hyperlegible Next for the window, made to
  tell similar letters apart, and Cascadia Mono for terminals on every system.
  Nothing in the window is smaller than 12 pixels any more [705].
- Preferences are now called **Settings**: one page in sections with their
  names beside it, instead of one long list. **Security** is now **Vault and
  secret managers** [705].
- Themes are chosen from cards that show their colours [705].
- Shorter menus. A host has one menu, the same in the list and in its
  details, with what is used daily first and the other jobs under **More
  jobs**; its details no longer have three. A folder's details have four
  controls instead of eighteen icons [705].
- The workspace's name opens a menu with its settings, the platform
  definitions, the highlight rules and the other workspaces. **Add** says what
  it does, with the imports together under **Import** [705].
- Saved filters are words under the search field; the applied one has **Run
  snippet…** and **Back up** by name [705].
- A session's menu is in three groups: Terminal, Send and Session [705].
- The names of the views stand under their icons at the left edge; **Left
  rail** in Settings turns them off [705].
- Settings this version does not know, which a newer one wrote, stay in the
  preferences file when this one saves its own [705].

### Fixed

- A forward in a host's or folder's file that cannot be used, left out as a
  problem, still turns off a forward of its name set in a folder above,
  rather than letting that one open in its place; and saving the other
  forwards in the editor no longer deletes it from the file [126].
- A terminal that reconnects with a password you typed asks before it sends
  it to a changed address also when the host was renamed or moved in the
  app since: it was sent there without asking [126].
- The question about a changed address goes through for a password you typed
  on a host that has a credential profile too: **Send it there** was refused
  every time. The yes keeps only what the question showed [126].
- A file transfer cut short by a lost connection or an unplugged serial
  adapter now says that, instead of "cancelled" [136].
- A file transfer started right at a device's login question on a serial
  session no longer has the username typed into the console after it
  [136].
- Closing an SSH session during a file transfer now tells the device to
  stop, as telnet and serial sessions do [136].
- On a host with no platform, snippet steps and a paste that waits for the
  prompt no longer take a copy's progress for the prompt: a line that pauses
  at a figure such as `Copying... 50%` or at a bar of `#` is waited out, and
  the next line goes once the device's prompt is back [162].
- The Python setup names the oldest Python it takes on this computer, while
  it looks for one and when it finds none: 3.12 in the app for Windows on
  ARM, where it said 3.10 [172].
- Two windows or programs saving an approval at the same moment no longer
  lose one of them, and what a newer version of the app wrote in the
  approval files is kept [211].
- The paste question keeps what made it ask in view, however long the
  paste: above the text it names the first lines that hold control or
  invisible characters, each with its characters (`Line 390: ^[ (U+001B)`),
  and how many more lines do; it names every guarded command above their
  list; and only the text scrolls, never the line count, the warnings or
  the buttons [255].
- A scheduled run whose keychain is there but cannot read the logins (a
  keychain locked because nobody is logged in) now says so, naming the
  hosts and the keychain's error, instead of only asking for the plan to
  be reviewed again; once the logins can be read, the plan may still need
  reviewing if the job was changed too [329].
- When Microsoft Edge WebView2 is missing or broken, the app's error window
  names it, says what Windows reported and where to get it [447].
- Two windows with a Files tab on the same device with SCP only: transfers
  left waiting when a connection failed go on over the other window's tab
  once one of the two closes. They waited until another file was added
  [453].
- A platform's own login question with a letter outside ASCII, such as
  `Contraseña:`, is answered from the profile on a telnet or serial host
  whose encoding is not UTF-8 too, and what you type at it under local echo
  is hidden [456].
- Renaming or moving a host, or a folder above it, no longer strands its file
  transfers. Those waiting stayed under the old name and never started after
  a reconnect, one that had stopped could not be resumed, and a Files tab in
  a session window stayed on the old name. Every Files tab and transfer of
  the host now follows it [463].
- A host given the name of one you deleted no longer takes over the transfers
  still waiting in the deleted host's Files tab: that tab closes, in
  whichever window it is, and they are cancelled. Text edited in it and not
  saved is lost without a question [463].
- A session window that closed because you switched workspace with only Files
  tabs in it is no longer offered in the session menu as a window to open a
  session in, where choosing it failed [463].
- On Windows, turning the vault on no longer fails with "1 profile and 0
  secrets are still there after being removed" when another program looks
  into Credential Manager at the same moment. Windows can then undo a
  removal: enodix now looks again a moment later and removes again, for a
  few seconds, and still says so when an entry really stays. Starting over
  after a forgotten master password and `enodix-cli clear-keychain --yes`,
  which the uninstaller runs, make the same check [464].
- `enodix-cli clear-keychain --yes` fails when logins are still there after
  it ran, which it did not look at before. It goes on to the names enodix
  had in earlier versions, and says for each name how many are left [464].
- Turning the vault on or off deletes the vault file only once a later look
  finds every login in the keychain. When the keychain stops answering
  halfway, the vault is kept, with everything in it [464].
- Starting over after a forgotten master password keeps a login that another
  copy of enodix saves at that moment, and says so [464].
- Pasting a line full of control characters, such as a binary file by
  mistake, no longer freezes the window: 48 KB took two seconds to check, and
  a few hundred would have taken gigabytes of memory [470].
- A job on many hosts at once takes much less memory. Every host prepared the
  patterns of its platform (the prompt, the pager, the error lines) for
  itself; now the hosts of one platform share them. With 50 hosts at once
  that is about 30 MB less [479].
- The Logins view now lists under **Asked by programs** the open sessions
  you let a job's script into: one line for each session, with the program, the
  job, the session's host and whether the script has read or typed there. What
  a script was refused about open sessions is listed with the reason. A program
  that shows a job's token from outside that job to reach an open session now
  shows in a notice, as it does for logins and tunnels [484].
- A script job that asks for a login, a secret, tunnels or an open session in
  the moment it starts is no longer refused, and no longer shown as a program
  that used a stolen token. The app now waits until it knows the job's
  processes before it answers [486].
- A log folder on a disk or share that is slow to answer no longer holds up
  the opening of logged sessions, nor any other session: each log's file is
  now created in the background, and what the device sends meanwhile is
  written once the file is there. A session that closes first waits for it
  for 3 seconds, as it did for a slow write [492].
- The window no longer stands still while an edit of the workspace is
  written. On a slow file server a save, rename, move or delete can take
  seconds: terminals, search and typing now go on meanwhile. Edits are still
  made in the order you make them, and connecting to a host or planning a job
  waits for the edits made before it. Closing the app waits, up to 15
  seconds, until they are written, and the app stays open if one fails
  meanwhile, a rename in a dialog for example [494].
- Nor does it stand still for the other files the app reads and writes: a file
  to import, hosts or a scrollback saved to a file, the preferences, a kept
  job run that is searched, compared or copied, the workspaces whose folders
  are looked for, and the tabs and layouts kept for the next start [494].
- The question about a telnet over TLS certificate no longer says that the
  host was reached over telnet and is now reached over SSH, when neither
  changed [498].
- Telnet over TLS: a certificate with an RSA key under 2048 bits is refused
  with the reason, without first asking whether to trust it. A device with
  only old TLS settings, and every other refusal, is now explained in plain
  words with what to do next [498].
- A workspace file with a very large number of custom fields, tags or web links no
  longer holds up the opening: 100,000 custom fields in one host took half a
  minute [502].
- On an SSH session, a file transfer started right after a long paste waits
  until all of it is sent. Part of the paste could go to the device after the
  transfer instead [508].
- A line typed while a file is sent through the terminal with ZMODEM is no
  longer lost: it goes out once the device is back at its prompt [508].
- A config backup no longer keeps a device's refusal as its configuration.
  When the answer begins or ends with a line the platform's error patterns
  match (`Command authorization failed.`, `% Permission denied for the role`,
  `error: permission denied`), also under the lines `exec prompt timestamp`
  adds, the host fails with the device's words and its versions stay as they
  are. Before, the backup was reported as done and the refusal became the
  newest version, in the git store too [512].
- A config backup that stops before the end of the configuration fails
  instead of being kept: `ios`, `eos` and `frr` configurations must end with
  `end`, and `nxos` ones have at least 6 lines. A platform definition can say
  so for your own platforms with `config_end` and `config_min_lines`. Hosts
  that use one of these platforms and end their configuration otherwise now
  fail: another kind of device (an ASA on `ios` ends with `: end`), or a
  show-config command your workspace changed to one that prints something
  else. Give them a platform of their own, or change `config_end`
  (`^(: )?end$` takes both) [512].
- A snippet job stops at the first line when the login may not run it
  (`Command authorization failed.`, `% Authorization failed.`,
  `% Permission denied for the role`, `Error: AAA authorization failed`).
  Before, the host ended as done with nothing changed [512].
- A log message that a console shows after its prompt no longer stops a job.
  IOS shows one at every `end` and, without `logging synchronous`, not the
  prompt again: the job waited until its time was over, failed, and never sent
  the lines after it, such as `write memory`. It now presses Enter once, after
  3 quiet seconds, to see the prompt again. So do a snippet's steps, and a job
  before it logs out of a serial console [513].
- Log messages after the prompt, and the prompt itself, are no longer kept in
  a config backup [513].
- A job, a config backup, a snippet's steps and a paste that waits for the
  prompt no longer stop on an IOS-XE console when a log message follows the
  prompt: the device ends the message's line only later, and the app now sees
  the prompt behind it all the same [513].
- One value that cannot be used in a `_folder.yaml` (`keepalive: 30s`) no
  longer takes the file's other settings away from the hosts below: they keep
  their production mark, jump host and credential profile, and the problem
  names the value. Where the `environment` itself or the whole file cannot be
  read, such as after a git merge that left its marks, those hosts count as
  production until it is put right. A job's pre-flight list names the file and
  the hosts below it, and a `_folder.yml`, which is never read, is listed as a
  problem. The line at the foot of the Hosts view counts problems, no longer
  "files that could not be loaded" [514].
- A value written without quotes in a workspace file is used as it is
  written. A custom field `asn: 65000.10` was sent to the device as `65000.1`,
  another autonomous system, and versions, phone numbers and values such as
  `0x1A2B` or `True` could change the same way. Saving a host no longer
  rewrites such values either. A value an earlier version has already saved
  shortened stays short: check those fields [515].
- Deleting a folder asks first whenever there are files in it, and says what
  they are ("12 files, 8 of them hosts that could not be read"). Before, a
  folder that showed no hosts was deleted at once, even when its host files
  had a merge conflict in them or it held your scripts [516].
- A port forward, or a tunnel for a Python script, no longer cuts off a
  program as soon as it is 8 MiB behind the device, which could leave a
  download short that looked complete. Up to 256 MiB now wait for a program
  that reads slowly. One that falls further behind, or stops reading while
  much waits, loses its connection with a reset, never an ordinary end. When
  the far side ends only its sending half, it still gets what the program
  sends [517].
- Turning on the vault in a copy with a data folder of its own no longer takes
  the installed app's logins out of the keychain, and neither does unlocking it
  later. When the keychain holds logins of the installed app, the form says how
  many and asks whether to leave them there (as it starts) or to move them into
  the vault too [519].
- An older login no longer replaces a newer one without a word. When a vault
  file comes back (a restored backup, a synced folder) and the system's
  keychain has another value for one of its logins, the app asks after the
  unlock which one to keep, and uses and deletes neither before you choose. If
  the keychain cannot be read then, it says so and uses none of the vault's
  logins until it can, or until you say so [520].
- **Start over** beside such a vault file leaves the logins that the system's
  keychain has of its own. It deleted them with the vault [520].
- With two copies of the app on one vault, a password saved in one is used by
  the other at once, and changing only the username of a profile there no
  longer brings the old password back [520].
- When turning the vault on fails, the app uses the keychain at the next start,
  as it did before. It used to say that the vault file was missing and refuse
  every stored login [520].
- A login deleted or renamed after turning the vault on was cut short does not
  come back at the next unlock [520].
- Locking the vault takes effect at once, also while its file is on a share that
  does not answer [520].
- Saving a host no longer undoes what a `git pull` brought while you edited it.
  Custom fields, tags, web links, port forwards and pinned buttons are compared
  one by one, so a colleague's change to one stays beside yours to another. If
  both of you changed the same one, or the same field, the editor shows both
  values and saves nothing until you choose **Keep mine** or **Take theirs**
  [521].
- A snippet, a platform or a highlight rule that changed on disk since you
  opened it is no longer saved over without a word. The editor shows both
  versions as soon as the file changes, and asks which to keep [521].
- An upload over SFTP is checked on the device before it replaces anything. A
  file whose checksum differs no longer gets the real name: the damaged copy
  is removed, and a file that was there stays. The exceptions are a device
  that cannot rename, **Overwrite in place**, and a device whose checksum
  command cannot open the hidden temporary file: there the file is checked
  once it has its name, as before [522].
- Running a file job again no longer counts a damaged file as done. A file
  already there with the same size is checked with the platform's checksum
  command first, and a different checksum fails the host. Where it cannot be
  checked, the host's output says "same size, not verified" [522].
- Synchronise no longer copies back a file whose upload failed its checksum,
  or is still being checked: it is sent again, or listed as left alone [522].
- **Synchronise** no longer misses a file that was edited right after it was
  copied, while the rest of the run went on. The file used to get its old time
  back when the run ended, so the next comparison called both sides the same.
  Each copy now gets its time before it is put in place, and a later edit
  shows [523].
- A file edited while it is copied over SFTP no longer passes the time of that
  edit on to the copy: the copy keeps the time from before it began [523].
- Two downloads of the same name into one folder, such as `startup.cfg` from
  two switches, no longer replace each other. The second is saved with a
  number, `startup (2).cfg`, and its row says so. The same happens when a file
  with that name comes while a download runs, or when the file you agreed to
  replace changes meanwhile: nothing is replaced without your yes. A job that
  fetches files without **Replace** keeps to this too [524].
- An upload whose name is a folder's on the device no longer moves that folder
  away. It fails with "a folder with that name is there", and the folder stays
  where it is [524].
- Save in the file editor no longer overwrites a change made on the device
  while the save waited behind other transfers. It looks at the file again
  when its turn comes, and over SFTP once more just before it replaces the
  file, and asks as it does for any other change [525].
- A file that changed on a device that cannot rename files is saved after
  **Overwrite** and **Write directly**. The two questions used to follow each
  other without end, and nothing was saved [525].
- A script that fetches a file from the temporary SFTP server with Paramiko
  no longer stops at 2 MB and hangs: a client may ask for a whole file before
  it reads the first answer. A connection that takes nothing of what it asked
  for in a minute is closed, gives its place back, and the log says why [526].
- A device whose only modern SSH key exchanges use the NIST curves, such as
  IOS-XE 17.3, can copy to and from the app's temporary SFTP server. The server
  still takes no outdated algorithm, and its log now says so when a device
  offers no other. It no longer signs with SHA-1
  (`ssh-rsa`) for a device that takes nothing newer [527].
- The temporary SFTP server's log no longer says **Sent** for a file the
  device gave up on, or that could not be read: it says how many of how many
  bytes were read, and why a read failed [527].
- OpenSSH's `scp` (version 9 and later) no longer reports a failure after a
  good copy from or to the temporary SFTP server [527].
- A device gets all three passwords the temporary SFTP server allows on a
  connection: asking how it may log in, as OpenSSH does first, no longer
  counts as one [527].
- A remote port forward that the device never answers no longer holds up the
  session. Each one kept the prompt, and the forwards after it, waiting for a
  whole connect timeout. The prompt and the local and dynamic forwards are now
  there at once, remote forwards are asked for all at the same time, and one
  the device has not answered yet is listed as waiting for it [528].
- The config history keeps no new version for lines that change by
  themselves: on `ios` the load and time that `exec prompt timestamp` adds
  and the comment that changes after a reload, on `junos` the role above the
  prompt (`{primary:node0}`) that changes when a cluster fails over. If your
  workspace sets its own **Ignored lines** for `ios` or `junos`, add these
  there yourself. If it changes anything else of `ios` or `junos`, the app asks
  you to approve that definition once more [529].
- **Keep backup versions (days)** no longer deletes the configuration that was
  in force until a change. A version's days now count from when a newer one
  replaced it, not from when it was saved, and the version just before the
  newest is never deleted for its age [530].
- A hook or a signing prompt that hangs once no longer stops the config git
  store for good. Git's lock file stayed behind, and every later backup, and
  your own `git add`, failed until you deleted it. If a repository is stuck
  already, delete the lock file that git names one last time [531].
- The list of schedules shows the whole outcome of a schedule's last run. It
  said "3 done" when 497 other hosts had been left out, and nothing when the
  git store had failed: it now counts the hosts left out, as a warning unless
  the schedule allows them, and says that the git store failed. A config
  backup's run keeps what the git store did with it, and its tab shows it
  [532].
- A schedule whose saved job was renamed or deleted in the workspace is
  listed as not run, saying so. Until now the list went on showing its last
  good run. `enodix-cli run --scheduled` keeps such a run and exits with 5,
  not 1; in its JSON the `step` has the new kind `goneJob` [532].
- The review of a schedule leaves out a host whose key passphrase was typed
  in the app and not saved in its credential profile, and says to save it
  there. The schedule's run cannot know that passphrase, so its plan never
  matched the one reviewed, however often it was reviewed again [532].
- Saving in the app keeps the comments, blank lines, quotes, lists on one line
  and line ends of a workspace file: only the lines of what you edited change.
  Before, a save wrote the whole file anew without them, though the guide
  promised that comments stay. If a comment would still go (you clear a field
  that has one on its line, say), the app names it and asks before it saves
  anything [533].
- Putting the answers of a snippet in another order, and nothing else, is saved.
  The first answer that fits is given, so the order matters [533].
- `enodix-cli netbox apply --update` no longer writes a device's address into
  a host file that was copied by hand from the device's own. While two hosts
  carry the same `netbox_id` (or `nautobot_id`), the sync updates neither and
  names both, and so does the list of problems in the Hosts view [534].
- **Import from SSH config** leaves out a comment at the end of a line, as
  `ssh` does. `Host sw1 # core switch` was imported as three hosts more, a
  `ProxyJump` or a `LocalForward` with a comment was left out, and old
  algorithms with one did not turn **Legacy crypto** on. It also reads
  `ServerAliveInterval` times with units, such as `1m` or `2h30m`, and values
  in single quotes [535].
- While a paste of several lines to the multi-send group is still being sent
  to one member, a key typed in any member stops it for all and is sent to
  nobody, as the guide says. In a member that had all its lines already, the
  key used to go to every device, between the lines the others were still
  being sent, and the paste went on. The same now holds for a paste from the
  command window to the sessions shown, and for a paste into one member while
  you type in another. The terminal you typed in says that the key stopped the
  paste [536].
- A session of a host with `auto_reconnect: true` reconnects by itself in a
  window of its own too. Before, moving it there turned that off without a
  word. A closed session that moves while it counts down to its next try goes
  on counting in the window it moves to [537].
- **Open layout** asks before it closes a tab with unsaved changes or a
  running transfer, as opening another workspace does. Before, an unsaved
  host or snippet, text not saved in the file editor and running transfers
  were dropped without a question [538].
- Telnet over TLS: the end of a long paste into a device that reads slowly
  no longer waits in the app until the next key [539].
- A command longer than the window is wide is in the session log as it was
  typed. In bash, zsh and other shells that wrap the line themselves, its end
  was written over its beginning [540].
- A control sequence with an enormous count no longer ends the session it is
  sent in [540].
- The guide now says what the app does in two places: `enodix-cli run`
  runs a snippet with steps, and a host file a pull added gets no stored
  password before your yes [542].
- On Windows, with both the OpenSSH agent and Pageant running, agent
  forwarding could give the device the wrong one, even one with no key. The
  agent forwarded is now the one whose key logged you in [543].
- On Windows, each time a device used the forwarded agent, a connection to
  the agent stayed open until the app was closed. It is now closed once the
  device is done [543].
- On Linux a schedule whose time passed while the computer slept ran when it
  woke up, hours late: a change planned for 02:00 could go out at 08:30. A
  run that starts more than 10 minutes late now sends nothing and is listed
  as "not run: too late", also when it had to wait for the schedule's run
  before it. Start the app once after the update, so that
  schedules set before get this too. `enodix-cli run` and `backup` take the
  same rule for your own timers, with `--due` [543].
- F5 and Ctrl+R no longer load the app's window anew on Windows, which would
  have ended every open session when the focus was outside a terminal. The
  browser's other keys (find, print, zoom) are off too; in a terminal every
  key still goes to the device [543].
- A right-click where the app has no menu of its own no longer shows the web
  engine's, whose Reload did the same. Fields you can type in, selected
  text and terminals keep their menu [543].
- A workspace on a network share did not show a colleague's change on Linux
  until something else in it changed. The app now compares the files' times
  on a share about once a minute, and when you come back to its window [543].
- The app still says that an unlocked vault file is older than the one last
  used on this computer when the unlock moves a login from the system's
  keychain into it. The notice was lost then, and the file's older logins were
  used without a word [591].
- With two copies of the app on one vault, **Use this file as it is** in one
  now takes effect in the other too, however long the older file has been there
  [591].
- A program that uses a port forward, or a tunnel for a Python script, now
  sees a connection reset when it is cut off: the SSH connection is lost, the
  forward is stopped, or its session is closed before the device has sent
  everything. It saw an ordinary end before, so a download cut short could
  look complete [592].
- A value written without quotes in a Nornir inventory, or in an Ansible
  inventory in YAML, is imported as it is written. `asn: 65000.10` became the
  custom field `65000.1`, another autonomous system, and versions, phone
  numbers, names and values such as `0x1A2B` or `True` could change the same
  way. What an earlier version has imported stays shortened. Importing the
  inventory again and replacing the hosts corrects the values and the group
  tags. A host, a group's folder or a custom field whose own name was
  shortened (`1.1` for `1.10`) is made anew beside the old one, which you
  delete yourself [593].
- Over SCP, a file that was deleted on the device while it was open in the
  file editor can be saved again: Save asks, as it does over SFTP, where it
  used to show only an error. If the device refuses in words the app does not
  know, Save asks too and shows them [594].
- Over SFTP, saving a file that was opened through a link replaces the file
  the link leads to. The link used to become a plain file, and the file it
  led to kept its old text [594].
- A saved job, a saved filter or a folder's description, settings and tags are
  no longer saved over what a `git pull` brought before the window showed it.
  Renaming a job keeps what changed in it, a folder's settings and tags are
  saved one by one, and a filter or description changed by both of you is
  yours to choose [596].
- A host, folder, snippet, saved job, filter, platform or highlight rule that
  changed on disk since the window showed it is no longer deleted: the app says
  so and leaves it. The question about a folder comes again if its files changed
  since [596].
- A paste that waits for the prompt no longer stops when a console's log
  message hides it. IOS shows one at every `end` and, without
  `logging synchronous`, not the prompt again, so the lines after it, such as
  `write memory`, were never sent. The paste now presses Enter once, after 3
  quiet seconds, to see the prompt again, as a snippet's steps do [597].
- The temporary SFTP server no longer refuses a third SFTP session on one
  connection after two have ended, as when several `scp` or `sftp` commands
  share a connection. A connection may open 1000 in all [599].
- The temporary SFTP server tells a device why it disconnects it, such as
  that the server was stopped or its time was up. Before, the message never
  went out. A device that does not listen at that moment still sees only the
  connection end [599].
- The Nornir and Ansible imports refuse a file nested very deep at once. One of
  a few hundred kilobytes held the import up for minutes. Some workspace and
  policy files could get past the same check [601].
- The import of an SSH config with thousands of names on one `Host` line takes
  no time. 16 KB of names took seconds [601].
- A byte order mark at the start of a later line of `known_hosts`, as in a file
  put together from several, no longer hides that line, also one that says a key
  is revoked. The same holds for the file of trusted certificates [601].
- Remembering a host's new key no longer makes another host trusted by accident.
  It could where the two share a line of `known_hosts` with a byte order mark
  before the other's name, and for a line with a blank before such a mark [601].
- Deleting old job runs keeps the newest run of each saved job also when two
  saved jobs send the same to the same devices. Until now the app could not
  tell their runs apart. Runs kept before this version are matched as
  before [602].
- A run that a schedule or `enodix-cli` makes appears in the Jobs view while
  it is open, and so does its end. Until now the view had to be closed and
  opened again [602].
- The list of past runs says when a config backup's git store was not
  updated. Only the run's tab said it [602].
- A job no longer fails to start, or a scheduled run to be kept, in the rare
  case that the app or `enodix-cli` looks at the list of runs at that very
  moment [602].
- A login that the unlock moved from the system's keychain into an older vault
  file is no longer lost when the newer file comes back. The keychain keeps it
  until you use the older file as it is or save a change to the vault, or until
  the newer file is back and has the login too [609].
- A tunnel for a Python script that goes through a proxy command no longer
  cuts off an answer when the script ends its sending half first. If the
  command fails in the middle (`ssh -W` loses its bastion, say), the script
  sees a connection reset, not an ordinary end, and the tunnel says how the
  command ended [613].
- A pasted line of only `#`, `$` or `>` no longer stops a paste that waits for
  the prompt, on a device whose prompt ends in that character, and no longer
  ends a snippet's steps with a timeout [614].
- After you start a locked vault over, a key passphrase that you ask the
  app to remember until it closes is remembered. Until now it was asked for
  at every login until the app was started again [615].
- The record could miss for good that the app deleted a job run, and **Check the
  logs** then called the run missing: when the log folder was away for more than
  a year, or when a write to a share failed although it had arrived [616].
- A session whose log file was still being created (on a slow network share,
  say) as you renamed or moved its host went on logging under the old name, or
  that file stayed in the old folder. The log now follows its host [618].
- Quitting the app no longer waits a second time for a session log that its
  disk or share had not finished in time when the session closed [618].
- A workspace file with a very large number of entries no longer holds up the
  app: opening one with 100,000 snippets, saved jobs or roles, and saving a
  host with as many custom fields or tags, now takes seconds [621].
- A schedule no longer sends a wrong password again and again to devices that
  drop the connection instead of refusing it. When two devices took a
  credential profile's password in the last run and hung up or did not answer,
  and none accepted it, the next runs log in to no device with that profile,
  as after a refused password: until you change the profile, or run the job
  yourself and a device accepts the password [622].
- After you cancel a job, none of its devices is sent a password any more. One
  that waited for another one's login could still be sent it once [622].
- A device of a job that waits for another one's login says so, and which one:
  "waits for r1 to accept the same password". It showed only "Connecting", for
  up to 30 seconds [622].
- A job over telnet or serial consoles no longer leaves hosts out when the
  devices log a message right after their first prompt, such as the one for the
  login itself. Their password was accepted, but the job took it that they had
  not answered, and after two of them the others showed as **Not tried** [622].
- Two names in one mapping that are the same number but are written
  differently, such as the groups `65000.1` and `65000.10` of a Nornir or
  Ansible inventory, no longer make the file unreadable. The same holds for
  custom fields and other keys in a workspace file [623].
- A problem that a save in the app puts right, such as a forward that could
  not be used or a `netbox_id` two hosts shared, is no longer listed until the
  next restart, and one that a save brings in is listed at once [624].
- Stopping a port forward now ends its connections on the device too. The
  device kept them open until the session ended, and went on sending the rest
  of a stopped download over the SSH connection [626].
- A connection that the device, or a jump host, opens only after a forward or
  a Python script's tunnel gave up waiting for it is closed there. It stayed
  open until the SSH connection ended [626].
- The trust page says that job runs are in the record of hashes
  beside the logs, and that the copy folder and the syslog server get that
  record too, also from `enodix-cli run` and `enodix-cli backup`. The guide to
  the window names five more questions that open over it [627].
- A question that opens over another dialog lies on top of it, Escape answers
  that question alone, and the keyboard goes back to where it was. Closing the
  window could ask behind the question or form that was open, and Escape could
  close the form with what was typed in it [628].
- A dialog opened by a key on a host, such as F2 or Delete, takes the keyboard,
  and so do the login form, dialogs that start with a list and the panels of
  the TFTP, SFTP and FTP servers. Before, Enter after Delete connected to the
  host instead [628].
- A login form that appears late, when the keyboard is already in a dialog or
  a field, leaves it there. The rest of a master password could be typed
  into it [628].
- A question in a terminal that comes while a dialog is open, such as a
  device's login or a host key, leaves the keyboard to the dialog. The rest of
  a master password could go to the device [628].
- A session that opens while a question is on screen leaves the keyboard to
  the question. **Delete folder**, and the question before many hosts are opened
  at once, start on Cancel if you clicked or typed elsewhere before they
  appeared. So does **Delete folder** when it asks again because the folder
  changed meanwhile [628].
- A key that is still held after it closed a dialog does nothing more. A held
  Escape could close the form under a question as well [628].
- After a wrong master password the keyboard is still in its field [628].
- Shortcuts wait while the app asks about unsaved changes, the name of a layout
  or the master password. Escape in the palette gives the keyboard back to the
  terminal or view it was opened from [628].
- A download that gets a numbered name because its own was taken says so
  without changing the case of the file's name: it named `F2.txt` for `f2.txt`.
  Three more texts of the app lost a doubled word or got a missing space [629].
- Over SFTP, an upload to the name of a link replaces the file the link leads
  to, and the link stays: from the Files tab, with **Upload folder** and with
  **Send file…** and Overwrite. The link used to become a plain file, and the
  file it led to kept its old contents. Where the device does not say where
  the link leads, or lets no new file into that folder, the tab offers
  **Overwrite in place** [639].
- When a platform definition cannot be saved, the form scrolls to the reason,
  or to the question which version to keep. Both stood above a form longer
  than the window, so Save seemed to do nothing [642].
- The import tabs for SecureCRT, MobaXterm and PuTTY each import the hosts
  they show, into the folder chosen there. With two of them open, both
  imported the hosts of the file that was read last, and hosts ticked to be
  replaced in one could be replaced from the other's file [646].
- Closing the window waits for the field you were in to be saved. If a folder's
  description, tags or settings cannot be saved, the window stays open and says
  why, and it asks first if a description you typed changed on disk meanwhile.
  Before, the window closed and the text was gone without a word [650].
- A question that a session asks by itself (a device's login, a host key, the
  master password for a reconnect, an approval) leaves the keyboard alone
  while you type in another pane or in a field of the window. The rest of a
  password for one device could go to another one that had just connected
  [653].
- Going to a tab that waits for an answer puts the keyboard in its question,
  and so does closing a dialog that was over it. Before, you had to click in
  the question first, and what you typed for a snippet's variable could go to
  the device [653].
- A host key question left open in one tab no longer keeps the keyboard from
  the next tab, where Enter could still have trusted the first host [653].
- Importing an SSH config with thousands of `Host` blocks is much
  faster: the time grew with the square of their number [655].
- A login question of a session that connects again while you fill in the
  variables of a snippet leaves the keyboard to them. What you typed could go
  into its password field, which was hidden below them [656].
- Coming back to a tab where you were filling in a snippet's variables puts
  the keyboard in the one you left [656].
- A schedule that is held because devices refused a credential profile's
  password, or did not answer, stays held when only a jump host accepts that
  password in a later run. It sent the wrong password to the devices
  again [658].
- A console that refuses the login and asks again on the same line, such as
  `Access denied. Retry>`, no longer counts as having let you in but as
  having refused the password, so that goes to no further console [658].
- A device that ends the SSH connection with "Too many authentication failures"
  or the like counts as one that refused the password. It counted as one that hung up, and
  a second device was sent the same password [658].
- Closing a telnet or raw TCP session during a file transfer reads what the
  device still says, for two seconds at most, before the connection is dropped.
  A device that was just answering could lose the cancel and wait for its own
  timeout [659].
- An SFTP upload that writes over a file in place (a device that cannot rename,
  or **Overwrite in place**) leaves the partial file at its name when it fails
  or is cancelled, as the guide says, and the transfer says so. The app removed
  it, which left no file there at all. **Synchronise** never copies such a file back
  from the device, and sends it again [659].
- The keyboard goes where you are about to type: to the first field of a new
  highlight rule, to the pattern or the names of a built-in rule or platform
  you edit, to the folder of a Files tab once it has connected, and through
  the steps of an import. Closing a form over a Files tab gives it back, to a
  login that waits below too. **Connect all** no longer takes it from a field
  you clicked in the meantime, and the form for a credential profile no longer
  takes it from under a dialog [660].
- In a narrow Files tab the buttons show only their icons, so the names of the
  files stay readable and the toolbar fits. The name of a button shows when the
  pointer rests on it [660].
- **Trust once** in a Files tab over SCP holds for that key while the tab stays
  connected; it was asked again for each file [660].
- The panels of the TFTP, SFTP and FTP servers no longer speak of the Windows
  firewall on Linux [660].
- Closing the main window asks first when the form for a platform or a
  highlight rule is not saved [660].
- In an import from a CSV file, an SSH config, SecureCRT, MobaXterm or PuTTY,
  a second credential profile name changed while the preview was still being
  read showed the first one in the preview [660].
- Closing the tab of a platform or a highlight rule asks first if what you typed
  in its form is not saved. It was dropped without a word [666].
- In the Linux app the buttons and the path at the top of a narrow Files tab
  took clicks only in their upper third: an unseen scrollbar lay over the rest.
  The row has no scrollbar any more, and the mouse wheel moves it [666].
- Why an edit failed is said at the bottom of the window while neither the Hosts
  nor the Snippets view is shown. It was said in those two only. A window that
  stays open because an edit could not be saved always says why [666].
- A change in the Files tab is recorded where the logs of its own workspace go,
  also when you opened another workspace before it ended [666].
- A ZMODEM receive that skips a file no longer counts it twice, and no longer
  fails on the next one, when the device offers the skipped file a second time.
  It does so when two messages cross on the line [675].
- Opening a saved layout asks first if a platform or highlight rule form is not
  saved. What you typed was dropped without a word [678].
- A saved layout opened while an import runs waits for the import. A host that
  the import marks as production came back as an ordinary one, and connected at
  once if you had chosen that for restored tabs [678].
- On Linux, files that arrive in a new folder of the workspace while the computer
  is busy are no longer missed until the next change [678].
- Opening a saved layout asks first if an import past its file, a job you
  filled in and did not start, or neighbours you chose and did not add as
  hosts, would close. Before, they were dropped without a word [683].
- Switching workspace asks before it drops what you typed: in the form of a
  platform, a highlight rule, a credential profile, a secret or a schedule, in
  an import, or in a job you did not start. Before, a notice said so once it was
  gone. Closing the app asks about all of these too [683].
- A search for neighbours says why a Juniper device lists none when LLDP is
  not running on it, instead of showing 0 neighbours [684].
- The Files tab could not read the list of a Cisco device that has a login
  banner (`banner motd`), as IOS-XE prints the banner before the list [689].
- With the theme on **Same as the system**, a new window no longer shows a
  moment of the wrong ground, nor does an open one keep the old one [705].
- In a low window the Jobs view scrolls as a whole, where each of its lists
  was cut to a line or two [705].
- With a Windows contrast theme, the selected tab, host, search result and
  section show in the theme's own colour for a selection, and the fields to
  choose from have their arrow again [705].
- The window no longer starts white on a dark Windows when the theme is
  **Same as the system** [705].
- Highlighted words read well in every theme: some of the known colour schemes
  have a red or green too faint for small text [705].
- Highlights no longer sit on the wrong words for a moment after a pane
  changes its size [705].
- The last line of a terminal was cut off in some window sizes [705].
- In a narrow pane the header keeps the host's name and gives up the rest
  first, and in a small window with a larger **Interface size** the close
  button stays in the window [705].
- After choosing a theme in the palette, the keys go back to the terminal
  [705].
- After a first login, closing the tab showed that login's form again, although
  it was saved [705].
- The shown tab stays in sight when its pane gets narrower [705].
- On a busy computer a terminal could still stay above its newest output after
  its pane was split, and neither a key nor new output brought it back [710].
- A terminal could stay some lines above its newest output after its pane was
  split, or after **Clear scrollback** while it was scrolled up. It now follows
  the output again [710].

### For contributors

- A page for an outside security reviewer, `docs/dev/security-review.md`: who is
  trusted with what, where to look first, and what is known already [77].
- The containerlab suite has nine legacy SSH nodes (old OpenSSH and Dropbear, each
  limited to one outdated algorithm set) and a `lab_legacy_ssh` check of the
  legacy crypto switch against them. It passed on the lab on 2026-12-20
  [82].
- The containerlab suite has nodes whose logins ask a question (PAM with a
  one-time code and an expired password, a TACACS+ server with a code in
  front of a cEOS, a device behind a jump host that asks) and a
  `lab_login_questions` check: each question is shown, a wrong code is one
  attempt and no lockout, a job names the question. It passed on the lab
  on 2026-12-20 [85].
- The Nightly workflow builds the Linux packages, installs the .deb and drives the
  app in an XFCE session (`npm run test:linux-desktop -- --desktop xfce`). The
  check follows the app again: its last run on record was with 0.4.1 [87].
- The Linux desktop check opens a device that offers only `hmac-md5`: the app
  must refuse it and offer the system ssh tab, and that tab must log in [82].
- The nightly check of the Linux app moves a session to a window of its own,
  types there and docks it back [87].
- The headless binary has `session list`, `ask`, `send`, `read` and
  `expect` for a script job to drive the sessions the user grants it, with
  JSON answers (`"format": 1`) and exit status 6 for an `expect` that timed
  out [161].
- The core can hand a running script job the live sessions the user grants
  it for that run, over the credential agent's channel and only with the
  job's token: each line goes through the paste's gates (the command guard,
  the production question, the paste preferences), control characters are
  refused, the multi-send group never gets one, and the user's typing takes
  the session back [161].
- CI runs every check on GitHub's ARM64 runners as well (`windows-11-arm`,
  `ubuntu-24.04-arm`), and `npm run release` builds for the architecture
  of the computer it runs on [172].
- The release can sign the Linux packages, and Distribute can put them in an
  apt and a dnf repository on GitHub Pages. Both stay off until the repository
  holds the public half of a signing key: until then releases are made as
  before, unsigned. `docs/dev/linux-repositories.md` has the steps [174].
- `rust-toolchain.toml` pins the Rust that CI, the release workflow and
  local builds use (1.100.1, the stable release CI used until now); moving
  to a newer Rust is a pull request of its own [175].
- The release workflow restores no cache (Rust's `target/`, npm's), checks
  the files against `SHA256SUMS.txt` before it publishes them, and attests
  and publishes only from a tag push, never from a run by hand [175].
- A release can be built with the public half of a spare update key
  (`src-tauri/updater-spare-key.pub`): copies built with it also install a
  release signed with that key, should the release key be lost or leak.
  `docs/dev/spare-update-key.md` says how to make and use it, and
  `npm run update-key:check` tells which of the two a key file is [175].
- On Linux the tests that open the keychain run one at a time: GNOME's
  keyring daemon can abort when several programs connect at once, and every
  keychain test after that failed with "the keyring is locked". If the
  daemon still goes away during CI's tests, the step says so [255].
- The serial console of the test suite no longer goes silent under load on
  Windows, where a socket read with a timeout can fail just as a byte
  arrives. It failed the vault lock test of a serial job now and then [255].
- The tests that counted on how fast the computer is now wait for what they
  test. `npm run stress` repeats the tests beside a running build and lists
  those that failed; the Nightly workflow does so every night, on Linux and
  Windows. `CONTRIBUTING.md` has the rules for new tests [255].
- `enodix_core::schedule` holds when a schedule runs (every day or some
  days of the week at a time, or every N hours from a time of day), when it
  is next due, the systemd `OnCalendar=` and Task Scheduler triggers that
  run it at the same moments, and the headless binary's arguments for a
  scheduled run. A schedule that cannot be used (a week with no days, an
  hour count out of range, a name the binary would not take) gets neither
  scheduler anything, and `enodix-cli`'s `--scheduled` checks a name by
  the same rule [329].
- The tests that list Credential Manager themselves take turns with the
  app's calls: a list out of turn is enough to make Windows undo another
  process's save or removal. The sweep of old test entries goes on after one
  it cannot remove [464].
- `npm run test:linux` run from Windows fails when a Rust test fails on a
  machine with no keyring. It printed the failure, ran the Python tests and
  then said that every check passed [471].
- A pull request that changes only documentation no longer waits for the build
  and the tests: the same checks report within minutes, after looking at the
  documents alone [490].
- `npm run test:lab` fails when no lab is configured and when a check ran on
  no device; the lab file's new `left_out` names the checks a lab does not
  make, with the reason. Each run writes a result file with the commit, the
  date, the devices with their versions and what became of each check. The
  release guide asks for such a run on the commit to be tagged when sessions,
  logins, jobs or file transfers have changed, or for release notes that say
  there was none [491].
- A new command of the shell must be named in `src-tauri/permissions/`, in the
  list of each window that calls it; two tests name what is missing. The smoke
  test's handles on a terminal are on the page only when the app runs with
  `--smoke` [493].
- The smoke test is a row of areas in `scripts/smoke/`, and each runs alone by
  its name (`SMOKE_ONLY=<area>`). On a pull request CI builds the app once and
  runs three groups of areas side by side, so a failure in one no longer hides
  the others; on `main` it runs everything in one row, and every night each
  area by itself [499].
- A new push to `main` no longer cancels the CI run of the commit before it
  [490].
- The smoke test prints which WebView2 it ran with, and watches the app's
  connections for 15 seconds after the step that crashes a window [447].
- The parsers of what a device sends (telnet options, XMODEM, YMODEM and
  ZMODEM, answers to SCP and SFTP, the text of session logs) have fuzz
  targets, run with `npm run fuzz` and every night by a new workflow. Property
  tests check that a planted secret is never in a masked configuration, and
  that a guarded command is found with extra blanks or control characters in
  it [500].
- The weekly dependency check covers the Python libraries of
  `python/constraints.txt`. It also covers Svelte, which is built into the
  app, in its own right: until now it did only because another package needs
  it [501].
- `npm run python:pins` writes the versions with their hashes, and
  `npm run test:python` installs every library of the list as the app
  does [501].
- The release guide asks for a measurement against the release before, with an
  explanation for anything 20 percent worse, and for a new performance baseline
  after each release [505].
- The script that measures the speed of the window (`npm run measure`) works
  with the present app again: it types as a person does, and its twenty panes
  are of nearly even size. It also says which older figures a new baseline
  leaves out [505].
- The rules every change must keep are in the repository, in
  `docs/dev/rules.md`: until now the review guide pointed to a file that was
  not there. `npm run check` now fails when a document or a comment names a
  document that does not exist [506].
- CONTRIBUTING.md says how AI tools are used in this project, who answers for
  the work, how it is checked, and what to say when you use one yourself
  [507].
- Serial, SSH, telnet and raw TCP sessions carry a file transfer with the
  same driver (`crates/core/src/session/modem/driver.rs`), and
  `tests/transfer_rules.rs` runs its rules over each of them [508].
- The Attribution check, which failed a pull request that credited Claude, is
  gone [544].
- The answers of a proxy, the requests to the temporary TFTP and FTP servers,
  workspace files, the importers' files and the known host keys and
  certificates have fuzz targets as well, which the nightly workflow runs
  [601].
- The smoke test closes the platforms and the highlight rules with something not
  saved, reads why an edit failed beside the Logins view, copies what a
  device offers, and turns the wheel over the toolbar of a narrow Files tab.
  Its Python steps wait as long as the app does for a Python that starts
  slowly, and the Linux desktop check scrolls to the system ssh button [666].
- Three tests no longer fail now and then on a busy computer: one read a line
  before all of it was written, one waited on a port that another test had been
  given, and one asked for a second transfer after the first was over [678].

## 0.9.0

This release is about moving in and working safely. Your sessions come
over from SecureCRT, PuTTY and KiTTY, MobaXterm, your `~/.ssh/config`, a
CSV file, Nornir and Ansible inventories, or NetBox and Nautobot. Pastes,
mapped keys, snippets and the multi-send group now go through one set of
checks: a guard asks before a command that can take a device down, and a
paste shows what it really sends. Files move in more ways: ZMODEM, a
temporary TFTP server, whole folders, Synchronise, resumed transfers,
uploads checked on the device and a text editor in the Files tab. Logins
reach more devices: a proxy or a proxy command, telnet over TLS, raw TCP,
telnet and serial consoles that log themselves in, jobs over telnet and
serial, and agent keys picked by name. Scripts can no longer ask for any
login while the app runs: the credential agent answers a program only once
you allow it. On Linux your logins go into the desktop's keychain. A review
of the app's security led to most of the Security section: a workspace you
pull can no longer send your stored passwords to a new address, run
commands you did not see, or delete your logs and config history without
asking. The app's identifier changed, and the first start moves your data
and saved logins to the new name.

### Security

- More characters that show as nothing are refused in a platform
  definition's commands and file folder, and written out where a definition
  is shown for approval: blank-looking letters and marks (such as the
  Hangul fillers and the braille blank) and the variation selectors. The
  credential profile named in the backup on login question is written out
  the same way [89].
- A platform definition whose file folder is a path SCP cannot take is
  now refused when the workspace is loaded, naming the character, instead
  of loading quietly and failing a file job later. The rule is SCP's even
  on a device that offers SFTP, since the same definition is used for
  both, so a folder with a letter outside ASCII is refused too [91].
- A workspace alone can no longer have commands, or your enable secret, sent
  where you do not see them. A platform definition the workspace adds or
  changes drives a job or a backup on login only once you have read and
  approved it on this computer; the approval is kept in the app's data
  folder against a digest of the whole definition, so any change to it asks
  again. A job's pre-flight names each host's definition and whether it is
  the workspace's, shows an unapproved one with every command and pattern,
  and the job does not start until it is approved. The first backup on login
  of a host asks, naming the lines it would send, and the header says
  **Backing up** while it runs. A file job that puts the file in a
  definition's file folder needs the same approval. A command or file folder
  holding a character that shows as nothing or turns the text around is
  refused. After updating, you are asked once per host with backup on login
  (again if its address, port or profile changes) and once per definition of
  the workspace that a job uses [89].
- A serial port setting can only be a port's name: `COM3` or `\\.\COM3` on
  Windows, a terminal device under `/dev/tty*`, `/dev/cu*`, `/dev/pts/` or
  `/dev/serial/` on Linux and macOS. A workspace could set a network path,
  which Windows would open (signing in to that server) when you connected,
  or any file on Linux. Anything else is a problem of the workspace file,
  and is refused again when a session opens, quick connect included [90].
- Python started by the app (the interpreter check, the setup) no longer
  runs in the system's temp folder, from which it would import a module
  another user of the computer left there; it runs in a new folder only you
  can write [90].
- The path of an SCP transfer can no longer run a command on the device. A
  path made of letters, digits and `. _ : / -` (`flash:image.bin`) is sent
  as it is; one that also holds a space or
  ``# $ ( ) * + , ; = ? @ [ ] ` { } ~`` goes in single quotes; any other
  character (`'`, `\`, `!`, `" & | < > ^ %`, a line break, anything outside
  ASCII) or a leading `-` is refused before connecting, with the character
  named. The command lines were run under `sh`, `bash`, PowerShell and
  `cmd.exe`; zsh, fish and csh were checked against their documented
  quoting only. This covers a typed path, a platform's file folder and a
  file job's destination filled from host fields, which a shared workspace
  sets. IOS-XE takes a quoted name with a space. SFTP is unchanged and takes
  any name [91].
- The Nornir plugin now gives an SSH login only to the connection plugins that
  check the device's host key against the keys the app trusts (Netmiko,
  scrapli, NAPALM's `ios` and `nxos_ssh` drivers), and nowhere else. A host the
  app has not trusted a key for gets no login at all, and `nornir_paramiko`,
  NAPALM's other drivers and `nornir_netconf`, which cannot check, get none
  either, so a man in the middle no longer receives the password. Connect to
  the host once in the app and trust its key, or name the host or plugin in
  the new option `allow_unchecked_host_keys`, which gives the login on purpose
  with a warning every time. A script that reads `host.username` or
  `host.password` itself now gets `None` for SSH hosts: read them with
  `host.get_connection_parameters("netmiko")` [92].
- A stored password no longer follows whatever address the workspace gives
  its host. The app remembers, on this computer, the address and port each
  host's credential profile last logged in at; a stored password (a jump
  host's too, or the enable secret a job types) waits for your yes in the
  pane before it goes to a new address ("r1 was 10.0.0.1 and is now
  203.0.113.9"). A key or agent login goes on, and the host-key card says
  where the host was. The automatic reconnect stops when the address
  changed while it waited, a job skips such a host with the reason, and
  `enodix-cli` hands out no such password. A reconnect by hand with a
  typed password asks the same before it goes to a new address. A
  workspace id opened from a folder other than the one first seen asks, in
  a card, before it may use the profiles and named secrets stored under it
  [93].
- A kept job run no longer holds the answers to secret-named variables
  (password, secret, key, token, community...) in its `run.yaml`, and where a
  device echoes the line that held one, or an error message quotes it ("no
  prompt after ..."), it is kept as `********`; nothing else in the output is
  searched or rewritten. Run again asks for them. The first start of this version removes such answers from the runs
  already kept (those lines of `run.yaml`, and the answer where its failure reasons quote
  it, when that is certain; output files are not rewritten) and says how many [94].
- The credential agent answers only what the asker may have. A script job
  gets a token of its own and, with it, only the logins of its hosts (and
  their jump hosts) and its workspace's named secrets, while it runs and
  only in its own processes. Any other program, `enodix-cli` or a Nornir
  script run by hand included, gets nothing until you allow it in the
  app's window, which names the program and what the system says started
  it. A yes hands the program a key: a script that uses the Python package
  keeps it in memory and is asked once, `enodix-cli` run by hand asks each
  time. The key can be taken back, ends with the app or after 8 hours, and
  even then gives only the open workspace's logins. The Credentials view lists what was asked lately and by which
  program. Cancelling a job on Linux also ends the processes its script
  started outside its process group. Before, any program running as you
  could ask for any login of any workspace while the app ran [95].
- The vault locks when the computer locks or goes to sleep, on Windows and
  Linux: **Lock when the computer locks or sleeps** under Preferences,
  Security, on as it starts (it only matters with the vault on). It locks as
  the Lock command does: open sessions stay connected, and a reconnect or a
  new session with a stored login asks for the master password first.
  Windows counts switching user and a remote desktop disconnected as a
  lock; Linux hears it from logind (systemd), as GNOME and KDE tell it;
  macOS does not lock with the computer [96].
- Locking the vault now reaches a job that is running: the hosts it has
  connected to finish, and the hosts still waiting their turn lose their
  logins (passwords, key passphrases, enable secrets, telnet and serial
  login answers), wiped from memory, and fail without connecting, saying the
  vault was locked. A job's record also no longer keeps the login answers of
  its telnet and serial hosts [96].
- The vault can be locked again while the app runs: **Lock** in the status
  line or in the palette, or by itself after a number of minutes without
  input, set under Preferences, Security (off as it starts). Locking wipes
  the master key, the profiles and secrets read from the vault, the key
  passphrases remembered until the app closes, and the passwords kept to
  log in again later (session reconnects, telnet and serial login answers
  and the backup on login included, the job pre-flights on screen,
  Files tabs on devices with SCP only) from memory, and the credential
  agent answers that the vault is locked. Open sessions stay connected; a
  reconnect whose login is stored asks for the master password first, one
  whose password was typed asks for it again. A job already running
  finishes its hosts, and `enodix-cli tunnel` chains keep what they read
  until they end [96].
- On Linux the data folder is yours alone (0700) from the first start, and
  session logs, job results, config versions, the known host keys,
  preferences and the other files the app keeps there are created readable
  by you alone (0600), whatever your umask; `enodix-cli` keeps the folder
  yours alone too. The first start
  after the upgrade tightens what an older version wrote with the system's
  default permissions, once, and never follows a link [97].
- curve25519-dalek, which the SSH library uses for Ed25519, is updated to
  5.1.0 (RUSTSEC-2026-0620: its AVX-512 backend could compute a scalar
  multiplication wrongly). No build of the app turns that backend on, so
  no release was affected; the update keeps it so [98].
- A device whose host key signature is not valid for the key exchange, or
  not of the algorithm agreed in it, is now refused with a message that says
  so, and that this can mean someone in the middle of the connection,
  instead of "could not open the session: Wrong server signature". An old
  device that offers SHA-2 and signs with SHA-1 is refused the same way,
  with Legacy crypto on or off, as OpenSSH refuses it; the Legacy crypto
  page now says so [98].
- A device that stops reading input can no longer make the app keep
  everything typed or pasted to it. A session now holds at most 16 MiB of
  input the device has not taken, and refuses more. A paste waits for the
  device line by line instead, so a large paste to a slow device still
  arrives whole; closing the tab or Disconnect stops it at once, and says
  how many lines were not sent [98].
- An SSH device that prints more than 8 MiB before confirming the shell is
  now refused ("the device printed more than 8 MiB before confirming the
  shell"). Before, everything it printed was kept in memory until it
  confirmed the shell or the connect timeout ran out [98].
- A login answer or host-key decision now names the question it answers.
  On a chain of jump hosts, a second click on one hop's question that
  arrived once the next hop had asked could be taken as the answer to the
  next hop's question, trusting its host key or sending it the login. The
  same held for a click on a question from before a reconnect. Such an
  answer is now dropped, and the question waiting stays asked [98].
- The SSH library is updated to russh 0.65.4. Its RSA code now uses the
  fixed rsa 0.10 release, closing the Marvin timing side channel when
  signing with an RSA key (RUSTSEC-2023-0071). The releases since 0.65.1
  also fix: a host key and signature of another algorithm than the one
  negotiated being accepted, a reply queue a server could grow without
  bound before login, and channel open answers accepted for channels that
  were not being opened [98].
- A build installs updates only if its updater requires the signature to
  name the version it was signed for, as release builds always have: the
  release server cannot pass an older signed installer off as a newer
  one. A build configured otherwise, or allowing a downgrade or turning
  off a check of the download, only announces updates [98].
- A vault file asking its key derivation for more than 1 GiB of memory,
  10 passes or 8 lanes is refused as damaged before any work (it was 4 GiB
  and 16), and so is a vault file larger than 32 MiB, before it is read:
  an altered or replaced file can no longer make unlocking take minutes
  or most of the computer's memory. `enodix-cli` says so before it asks
  for the master password. The app never writes a vault larger than that:
  a change that would make it larger is refused, naming the largest
  secret, and the vault stays as it was. The app writes 64 MiB, 3 passes and 4 lanes
  [98].
- A vault file put back older than the one this computer last saw (a
  backup, a sync that rolled it back) is still opened, and the app now says
  so after the unlock, with a way to take it as the current one. This
  covers vault files written from this version on: one written by 0.8.1 or
  before, which includes every backup made before upgrading, is not
  noticed. A vault file deleted while the vault is on no longer makes the
  app use the keychain in its place without a word: it says the file is
  missing and offers to look again or to turn the vault off, and
  `enodix-cli` refuses with the reason. Both rest on a small record in the
  local data folder that holds no secret [98].
- A paste that holds a line break now asks on a production host even when it
  is one line: `reload` copied with its Enter no longer runs the moment it is
  pasted. In a multi-send group of two or more sessions any paste with a line
  break asks (under **Ask before pasting more than one line**), and always
  when a member is production. The new setting **Ask before pasting a line
  that ends with a line break** (off by default) asks about it on other
  hosts too [113].
- The paste question no longer hides what is sent. Control characters
  (escape sequences, backspaces) are shown as marks such as `^[` and `^H`, a
  paste that holds them always asks on any host, and the bracketed-paste end
  marker is removed from it so it cannot end the terminal's paste early.
  A carriage return on its own, which hid the start of a line on the card,
  is drawn as `^M` and a line break, and the invisible and right-to-left
  controls (zero-width characters, the byte order mark, `U+202E` and the
  like) are shown as `\u{..}` marks and ask too [114].
- The app's core now checks every pasted line against the paste it planned:
  a pasted line is sent only as planned, to the session it was planned for,
  after the yes the window passes on when the paste asks, and not after the
  session reconnects or its host is marked production. The core plans with
  its own record of the host's environment and, for a multi-send group, of
  the group's members, whatever the window says; a group paste's lines stop
  when the group changes. A paste the host's encoding cannot hold is
  refused by the core too, and one with a character that becomes a control
  byte in that encoding asks; the encoding is the one the open session
  sends in, even after its host's encoding is edited. A refused paste is said in the terminal. This
  guards against a fault in the window, not against a window that has been
  taken over, which shows the question itself and could type a paste a
  line at a time [116].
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
- **The system ssh tab checks the host key against the app's list.** The tab
  that runs the computer's own `ssh` for devices that need outdated algorithms
  is given only the keys the app trusts for the host, with strict checking, so
  a changed or revoked key is refused there too. A host the app has no key for
  shows its key on the usual card first, and the client connects only after
  you trust it. The client no longer reads your `~/.ssh/config`; it is given
  the credential profile's key file, if it has one [129].
- Moving to the new identifier never leaves a saved login, the vault or a
  trusted host key in two places or in none: logins are copied and read
  back before the old entries go, files are renamed rather than copied,
  and a move cut short or failed is finished or put back at the next
  start. No step writes over a file: a name found under both names is
  kept in both and reported. Once everything has moved, a start only goes
  forward, so the logins and the data never end up under different names.
  A data folder that is a link to another drive is not moved but used
  where it is [185].
- Text of more than one line that the system enters into a terminal (an
  input method, dictation, clipboard history, a tool that types for you) is
  treated as a paste: planned, asked about where the rules say so, and never
  sent as typed or to the multi-send group. So is an input method's commit
  of several lines, and any single entry longer than typing. A composed
  character or word still types as before. A known limit: which input
  features of Windows and Linux send text this way has not been tried at a
  real desktop [187].
- A serial port setting can no longer be `/dev/tty` (the terminal the app was
  started from), a Linux virtual console (`/dev/tty0` to `/dev/tty63`, or any
  `/dev/tty` followed by digits only) or `/dev/pts/ptmx`: they are terminals but
  no serial ports, and a shared workspace could have made a serial session read
  your keystrokes or write into your shell. A port name is also limited to 256
  bytes. Such a setting is a problem of the workspace file, and is refused
  again when a session opens [202].
- A workspace's anti-idle text is no longer typed into sessions without
  your agreement. A session asks before it connects, showing the text with
  control characters written out and saying when the host is production.
  You can send it always (kept by its hash on this computer, and asked again
  when it changes), send it in this tab only, or not send it. If you do not
  send it, the session sends only a keepalive that the device does not show.
  A text with a line break or another control character is asked about in
  every tab. A text that runs a guarded command such as `reload` is never
  sent, even with control characters in it [340].
- A key mapped to a command and its Enter (`reload\r`, say) is now pasted
  like a snippet, so it asks on a production host, names a guarded command
  and asks once for the whole multi-send group, as the same line pasted
  does. Before, it was sent as typing and asked nothing. A mapped text that
  stops a snippet's steps now sends none of itself, so its Enter can no
  longer answer the question the steps were waiting at. A text with no line
  break is still typed and left on the line. What changes for such a
  mapping: every line break in it is sent as Enter (CR), so `\n` and `\r\n`
  now reach the device as CR. A control character you wrote in it (`^U` to
  clear a half-typed line, `^C`, an Escape) does not make it ask on hosts
  that are not production. On a command line that turned bracketed paste on
  (bash, vtysh, SR Linux's sr_cli) its line is sent, after the checks,
  without the bracketed-paste markers, so it runs as the key would type it
  [341] [374] [375].
- A snippet's steps no longer send a line holding a control character
  (Ctrl-U, a backspace, DEL, Escape, a tab, an invisible character), from
  the steps themselves or from a value filled in: the device would act on
  it and run another line than the one previewed, which the guard against
  commands that take a device down could not see. Such steps cannot be
  saved, and a host whose value holds one is left out of the run, in the
  app, in a job and in `enodix-cli run`; the message names the variable and
  the character [342].
- A stored password no longer follows a change to the workspace that only
  checked the address before. It now asks first when a host names another
  profile, when a host file this computer has not seen appears (a pull adds
  `evil.yaml`, or `r1.yaml` is renamed outside the app), when a host is
  edited outside the app before its first login (what each host was when
  the workspace was first opened here, or when the app added it, is
  remembered and compared), when a host that
  logged in over SSH would have its password answered over telnet, and when
  telnet over TLS is turned off, whatever the port. The automatic reconnect
  never goes on in clear. A card at the bottom of the window lists every
  stored login that waits, grouped by profile, so a pull that adds many
  hosts takes one click per profile; each yes sends the list as you opened
  it. Jobs and `enodix-cli credentials` leave such hosts out with the
  reason. Places remembered by earlier versions ask once, because they did
  not record the profile; the hosts that never logged in are taken as they
  are on the first open after the update [343].
- A named secret is sent to a proxy only if you marked it as a proxy login
  in the Credentials view (when adding it, or with the Proxy box beside it).
  Any other secret a workspace names in `proxy_login`, such as a NetBox
  token kept for scripts, is refused before anything connects. A proxy
  login's first use at a proxy now asks first, naming the proxy, and an
  HTTP proxy is sent the login only after it asks for a Basic one. After
  updating, mark each secret you use as a proxy login once [344].
- A `proxy_command` setting must be plain ASCII: an invisible,
  bidirectional or look-alike character in its program or arguments is
  refused, named by its code point, so the approval card shows exactly
  what runs. A program in a folder whose name is not ASCII must be found
  on the PATH by its bare name or installed elsewhere [344].
- A login question the device asks can no longer pass for one of the app's
  own, such as a key's passphrase or the vault's master password: its card
  starts with a line the app writes naming the host the answer is sent to,
  which stays in view, names the host on its Send button, and quotes the
  device's words (labels included) below it, without control,
  text-reordering or piled-up combining characters, in at most 8 lines. A
  device that asks more than 16 questions in one round fails the login. The
  app's own questions, the vault's included, have their own frame and mark,
  and its login question says which host the answer goes to [345].
- Masked configurations (the git store and masked copies) no longer let
  through private keys and certificates spread over several lines, EOS
  type `8a` keys, SNMP communities of a host in a VRF, passwords with
  spaces, HSRP and VRRP authentication, MACsec and WireGuard keys,
  SR Linux `$aes1$` secrets or a password in a URL. A check after the rules
  masks any value still left after a secret word, and the git store's
  result names those lines as "may hold a secret". A platform definition
  can add its own patterns with `secret_patterns` [346].
- A device can no longer make the app hold an endless folder listing: an
  SFTP listing is read batch by batch and stops at 100,000 entries, 10,000
  answers, a name over 4,096 bytes or 32 MiB of names, with a clear reason, in the Files tab, folder transfers,
  Synchronise and the fetch job, and the connection stays usable. Sizes a
  device states are added without wrapping. A remote forward carries at
  most 16 connections at once; the device's further ones are refused, and
  the forwards list shows how many are open [349].
- A double-click on one remote forward question can no longer approve the
  next forward unseen. Each remote forward and agent forwarding question now
  has its own id, and an answer counts only for the question it names (for a
  remote forward, also the forward it showed). A new question card, a host
  key card included, ignores clicks and keys for half a second after it
  appears, and after that takes only a click pressed on it (never a
  double-click's second) and a key pressed after it appeared (never a
  repeat). The button that keeps an approval now says "Always open this
  forward on" the host [350].
- A ZMODEM receive now has limits on what a device can write. It takes up
  to 100 files and 1 GiB, then asks before it takes more. It skips a file
  when the disk would not keep 16 MiB free. When a device that states no
  size goes past the total, the receive stops and removes the part file,
  even with resume ticked. A file that ends short of the size the device
  stated is no longer saved as complete: it is kept as a part file (with
  resume) or removed, and the result says so. Every skipped file is
  counted, not only the first hundred. ZMODEM, the TFTP server and the
  Files tab now share one set of rules for file names, so a name made of
  blank-looking characters is refused everywhere [351].
- The TFTP server limited to the open sessions now answers each device at
  the address this computer's connection to it is connected to, and looks
  up no name. A session through a jump host, a proxy or the system's ssh
  client answers nothing by itself: the panel says so, and you can type
  the addresses to answer. A request nobody answers holds its place for
  3 seconds at most, and a newer request from the same address replaces
  it, so forged requests no longer keep a device out. A port closed on a
  device no longer counts towards ending the server, and the server stops
  when the computer sleeps or its clock jumps, its time limit counting on
  the wall clock too [352].
- Locking the vault now ends a session or Files tab that waits at its
  host-key, key passphrase or login question card with a stored login to
  send afterwards, and a telnet or serial session answers no login
  question after it ("the vault was
  locked while the login waited for you"), and a key passphrase given after
  a lock, or while the vault stays locked, is not remembered. Remembered key
  passphrases are forgotten when the computer locks or sleeps even with the
  vault off. Every in-memory copy of a profile, secret or login is
  overwritten when the app lets go of it, a telnet or serial session drops
  its login answers once its login watch ends, and a lock during an unlock
  keeps the vault locked [355].
- On Linux, another local user can no longer hang the system ssh tab with a
  file planted in the shared temporary folder: the tab's private folders
  are made in your runtime folder (or your cache folder, `~/.cache`
  unless `XDG_CACHE_HOME` says otherwise), the clean-up of what a
  crash left looks only at your own folders and opens nothing but regular
  files, and the ssh client is started by its full path found on the `PATH`,
  never from the current folder [356].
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
- The config git store no longer writes through a link: a symbolic link,
  junction or hard link planted in the repository (as a host's file or one
  of its folders) is not followed, that host's file is not written and the
  run says why, while the other hosts are still committed. The folder named
  must now be the top of its own git repository: a subfolder of another
  repository's work tree, or a relative path, is refused [358].
- `enodix-cli run` and `backup`: the plan's digest now also covers how each
  host is reached and logged in to: the telnet port, telnet over TLS or in
  the clear (and its certificate authorities), the serial line's settings,
  every jump host's address, port and login, the proxy or proxy command,
  the kind of login, legacy algorithms, agent forwarding and the timeouts.
  A teammate who turns TLS off or moves a host's port no longer gets past
  `--expect-digest`. Every digest taken before no longer matches: run the
  same command with `--plan` and give the new digest to each scheduled run
  [362].
- The Nornir inventory of the Python package no longer hands a host the
  login fetched for another host of the same credential profile: each host
  is checked by itself (a host file this computer has not seen, a changed
  address, way, proxy or profile), so a host moved by a pull waits for your
  yes like it does in the app. A host whose login is refused stops the load,
  which names every refused host and why.
  `enodix-cli credentials <workspace> --host <id>...` answers many hosts in
  one run, each with its
  login or the reason it is refused, and the package uses it; the new
  `enodix.host_credentials` gives the same answers to scripts [395].

### New

- On Linux, profiles and named secrets go into your desktop's keychain, the
  Secret Service (GNOME Keyring, KWallet), when the vault is off, as they go
  into Credential Manager on Windows. Where no Secret Service answers (a
  headless or SSH session, WSL), the Credentials view says so and why, and
  the vault stays the only store. The app never asks for the keyring's
  password: while it is locked, saving or reading a profile is refused with
  a note to unlock it in your desktop. `enodix-cli` finds the keychain the
  same way [97].
- **Backspace** and **Delete** settings on a host or folder (`backspace`:
  `delete` or `control-h`; `delete_key`: `vt220`, `delete` or `control-h`),
  inherited like the terminal type, for devices that want `^H`. Only a typed
  key changes; a paste never does [100].
- Preferences has a keymap: any key with Ctrl or Alt, or a function key on its
  own, can type text (with escapes such as `\r`, `\e`, `\xNN` and `^C` style),
  send a snippet or Break, or run one of the app's actions. Your keymap is
  yours alone, wins over the app's default keys, and an entry that clashes with
  a key the app keeps or a binding you set is kept and marked "Not in force"
  with the reason. A mapped text with a line break is pasted, through the
  paste checks (see Security); one without is typed [101].
- "Send the next key as it is" (Ctrl+Shift+Q) sends the next key to the session
  as the terminal sends it, so Ctrl+V reaches a device as `^V` instead of
  pasting. The terminal shows a hint while it waits; a click, another tab or
  pressing the key again cancels it, Escape does not [101].
- The divider between split panes can be dragged, moved with the arrow
  keys, and evened with a double click; the sizes are kept in the layout,
  also in session windows [103].
- The app offers the tabs, panes and split sizes of the last run at the next start, and a layout can be saved under a name (Ctrl+K, Save layout as). Tabs come back closed and nothing connects by itself; Connect all leaves out production hosts, which connect only from their own tab. A preference connects the tabs as they come back, still without production hosts [104].
- The session menu has **Select all** (Ctrl+Shift+A), **Clear scrollback**
  (Ctrl+Shift+K, the session log is left alone) and **Save scrollback as
  text...** (Ctrl+Shift+X, wrapped lines joined).
  A snippet or shortcut bound to Ctrl+Shift+A, K or X is dropped when the
  preferences are read (those keys are the app's now); bind it to another
  key [105].
- A session's tab can be renamed (double-click its name, or Rename tab in its menu) for that session only, and a pane with several tabs has a list of every tab's full name. A tab that is not shown is marked when it printed something you have not seen, and when it rang the bell; Preferences has a Terminal bell setting: do nothing, mark the tab (default) or play a sound too [106].
- A **button bar** under the terminals with the snippets the active host,
  its folders or its platform pin: `buttons: [Show version]` in a host file or
  `_folder.yaml`, and `_buttons.yaml` for a platform. A click sends the
  snippet as a key bound to it does (paste path, steps' own gates, the
  production question); a pin naming no snippet shows dimmed with why. The
  bar spans the window above the status line, follows the active pane and
  can be hidden per window [107].
- The session menu has a **Hex view** switch: the bytes the session receives
  from then on (the last 64 KiB) as offset, hex and ASCII below the
  terminal, with Pause, Copy as text and Clear. Nothing is kept while it is
  off. It is display only and changes nothing in the terminal or the log [108].
- The `terminal_type` of a host now decides its keys: on `vt100`, `linux` and
  `ansi` hosts the function keys, Home, End, Insert, Page Up, Page Down and
  the keypad (in application keypad mode, on `vt100`) send what that type's
  terminfo has (a key it has no entry for sends what xterm does). `xterm` and
  `xterm-256color` are unchanged, and each member of a multi-send group gets
  the bytes of its own type [109].
- **Keepalive** settings for SSH hosts and folders: `keepalive` (seconds, or
  `off`) and `keepalive_max` (how many may go unanswered), inherited like the
  other settings. Without them nothing changes: one keepalive per connect
  timeout, two unanswered [111].
- **Anti-idle** for devices that log you out after a while without input:
  `anti_idle` (after so many seconds without you typing, or `off`) sends the device something it
  does not show (an SSH request that asks for no answer, a telnet NOP), or the
  text in `anti_idle_send`, typed into the device and never sent to a session
  in the multi-send group [111].
- A paste of several lines shows a bar with its first line and the lines
  sent, with **Stop**; typing stops it too, without sending the key. A new
  `paste_wait_prompt` setting on a host or folder (seconds, inherited, 0 by
  default) makes a paste wait for the device's prompt after each line, the
  paste line delay being the least wait, and stop at the line where the
  prompt does not come in time [115].
- The multi-send group is hard to miss: every window's status line says "Multi-send: n sessions, m production" while a group exists and opens the list of members (name, state, Leave for each, End group), every member's terminal has a dashed frame in the multi-send colour that shows beside a production host's solid edge, and the terminal you type in says when the group holds a production device [117].
- **Command window** (Ctrl+Shift+Y, or "Command window" in the palette): a bar
  under the terminals where a line, or several, is written and corrected
  before it is sent. Nothing is sent until Enter (Shift+Enter starts a new
  line); Up and Down recall what was sent. It sends to this session, the
  multi-send group or the sessions the window shows, as a paste: the
  production question and the line-break question apply, asked once for all
  the sessions, and Stop works as for any paste. If you already use
  Ctrl+Shift+Y for a snippet key or another action, yours stays and the
  command window has no key until you give it one in Preferences [119].
- A paste, a snippet, a snippet's steps or a command window line that runs
  a command able to take a device down (`reload`, `write erase`,
  `request system reboot`, `no router bgp` and their short forms, also after
  `do` or `run`)
  asks first, and the question names the line. On a production host it
  always asks; elsewhere a preference decides, on by default. Each built-in
  platform has its own list, a short list applies to every host, and a
  workspace can add commands to a platform with `guarded_commands` but
  cannot remove the app's. A job's pre-flight lists such lines and waits
  for a yes before it starts [120].
- A private key that is encrypted, with no passphrase stored in its profile,
  now asks for the passphrase over the terminal (or the Files tab) instead
  of failing. It is hidden as you type, with **Remember until the app
  closes** and **Save in the profile**; a wrong one asks again, up to three
  tries. Jobs and file jobs leave such a host out of pre-flight with that
  reason, unless the passphrase was given in this run of the app [121].
- A credential profile that logs in with the SSH agent can name its key, picked from the agent's list in the Credentials view by comment and fingerprint. That key is tried first (its certificates before it), or alone with "Only this key", so an agent holding many keys no longer uses up a device's few allowed tries. A failed agent login says how many keys were tried [122].
- A host's `forwards` can hold remote forwards (`R 8080:80`, as
  `ssh -R`): the device listens on its side and each connection it takes
  reaches a service through this computer (this computer itself unless the
  forward names another host). A workspace's remote forward opens only
  once you approve it on this computer, in the session's pane before the
  login, which shows where the device listens and exactly what it reaches:
  for the session, or always for that forward of that host (kept in the
  app's data folder, never in the workspace). Connections the device sends
  for anything else are refused, and all close with the session [126].
- Reach a host through a SOCKS5 or HTTP proxy: set the host's or a
  folder's **Proxy** (`proxy: socks5://host:port` or `http://host:port`,
  `off` to connect directly). It carries the connection this computer
  makes, to the host or to its first jump host (whose own proxy counts),
  for sessions, the Files tab, jobs and the tunnels scripts use; scripts
  and the Nornir plugin never reach a proxied host directly. The proxy
  looks the device's name up. A proxy login comes from a named secret
  (`proxy_login`, holding `username:password`), never from the workspace,
  and is sent to the proxy unencrypted, as both kinds of proxy send it. A
  proxy login going to another proxy, or a stored password about to go
  through a new proxy, waits for your yes. The host's details and the
  session's header show `via proxy`, and a proxy that fails is named in the
  error [127].
- Reach a host through a proxy command: set the host's or a folder's
  **Proxy command** (`proxy_command`, such as `ssh -W %h:%p bastion` or
  `nc %h %p`), a program on this computer that carries the first
  connection over its input and output, with `%h`, `%p` and `%r` for the
  host, port and user. It is an alternative to `proxy` (a file sets one or
  the other) and carries sessions, the Files tab, jobs and script tunnels.
  It never runs in a shell: the app splits it into a program and its
  arguments, and refuses shell characters. It runs only once you approve
  that exact program and those arguments on this computer (**Run once**
  for the tab, **Always run** remembered outside the workspace); a change,
  to the program or to a file an argument names, asks again, and jobs,
  script tunnels and quick connections never ask. Paths in its arguments
  must be absolute, and a program or file on a network share is refused.
  It runs with no window, ends with the session or at the connect timeout,
  and a failing command's error output is shown in the session's error.
  The system ssh tab refuses a host with one and no jump host [127].
- **The system ssh tab reaches hosts behind jump hosts.** A host behind a
  jump host is no longer refused: the app connects the jump hosts itself,
  with its own host-key checks, revocations and credential profiles, and
  the computer's `ssh` goes through a tunnel to the device, checking the
  device's key as before. The tunnel listens on `127.0.0.1` for one
  connection and closes with the tab. **Open with the system ssh** is
  offered in session windows too: the tab opens in the main window [129].
- Telnet and serial sessions can answer the device's own login questions
  from the host's credential profile: turn on **Answer the login (telnet,
  serial)** (`answer_login`) on a host or folder. The username and the
  password are each answered once, only while the device's first output
  asks them as a whole line (a banner sentence with `Password:` in it is
  no question), the password only right after the username (a console
  left at `enable` gets nothing), never after its prompt, once you type, or after 30
  seconds; a question asked again is left to you. The password is never
  shown or logged, does not follow a changed address or serial port
  without your yes, and the header says **Login answered**. Platform
  definitions can give the questions (`username_prompt`,
  `password_prompt`) [131].
- Telnet and serial sessions can enter privileged mode after a login they
  answered: turn on **Enter enable mode (telnet, serial)** (`enter_enable`)
  on a host or folder, next to **Answer the login**. At the device's first
  user-mode prompt the session sends the platform's privilege command
  (`enable` on `ios` and `eos`) and answers its password question with
  the credential profile's enable secret, once (only with an enable secret stored), only as the whole last
  line right after that command, and never once you type. The secret is
  never shown or logged, does not follow a changed address or serial port
  without your yes, and the header says **Login and enable answered**
  [131].
- Quick connect gains a **Telnet** mode (host and port), and its SSH mode
  logs in with a password, a key file or the SSH agent, can go through a
  jump host of the open workspace, can turn on legacy crypto and sets the
  terminal type. **Save as host...** in a quick session's menu adds a host to
  the workspace with what it used, and no password [132].
- Raw TCP sessions, for a terminal server's raw ports: set a host's protocol
  to `raw` (and its port). The bytes go both ways as they are, with no
  telnet negotiation, no login answers and no break, and the header says
  **Unencrypted**. Jobs and the Files tab leave raw hosts alone, saying why
  [133].
- Two host settings for telnet and raw sessions: **Enter sends** (`enter_sends`,
  `crlf` as before, or `cr`; raw hosts send `cr` unless set) and **Local echo** (`local_echo`: `auto` as
  before, `on` or `off`), for the raw ports that want a bare CR or that echo
  by themselves [133].
- Telnet over TLS, as console servers offer it: turn on **Telnet over TLS**
  (`telnet_tls: true`) for a telnet host or folder; the port is 992 unless
  set. Only TLS 1.2 and 1.3 are used, and the device's certificate must be
  for its address and signed by an authority this computer trusts, or by
  the ones in the host's **TLS CA file** (`tls_ca_file`), which you approve
  on this computer before its first use and again when it changes. A self-signed
  certificate is shown with its SHA-256 fingerprint for you to trust once or
  remember, as a host key is; a remembered certificate that changes is
  refused, and there is no switch to ignore certificate errors. It works
  through SSH jump hosts too [133].
- Snippet jobs and config backups run on serial consoles whose host
  answers its login from its credential profile: the job wakes the console
  with Enter, logs in with the stored answers and goes on as over SSH.
  Hosts on the same port, in one job or in jobs running at once, take
  turns ("Waiting for COM3"); a port open in a terminal fails the host
  before anything is sent, and a terminal cannot open a port a job holds.
  At the end the job logs out, at the console's prompt only, with the
  platform's logout command (`exit` on IOS, EOS and NX-OS; a new
  `logout_command` in platform definitions sets or clears it), since
  closing the port does not; otherwise it says the console may still be
  logged in. Pre-flight names the console's port and whether it logs
  out [134].
- Snippet jobs and config backups run on telnet hosts, directly or through
  their SSH jump hosts, when the host answers its login from its credential
  profile (Answer the login on): the job logs in with the stored answers,
  then enters privileged mode, turns paging off and sends its lines as over
  SSH. Pre-flight marks such hosts "telnet (unencrypted)", and leaves out a
  telnet host without Answer the login, since a job cannot type a login
  [134].
- ZMODEM, on serial and SSH sessions: send files to a device's `rz` and
  receive them from its `sz`, several at a time, with CRC-32. When a
  device starts `sz` or `rz`, the session offers the transfer and waits for
  a yes; nothing is written before the user starts it and chooses the
  folder. A transfer the device asks to go on with resumes where it
  stopped, and a receive cut short can be kept and resumed, if you tick
  the box for it. A file name the device gives that is not a plain name in
  the folder (a path, `..`, a drive, a Windows device name, characters that
  disguise it) is skipped, and
  no received file replaces one already there [135].
- A temporary TFTP server, for devices that can only fetch a file (an
  image, a config) or send one with `copy running-config tftp:`. **TFTP
  server** in the palette starts it by hand, for one folder, on an address
  of this computer (the one facing an open session's device is offered
  first), for 30 minutes unless you choose otherwise (2 hours at most). By
  default it is read only and answers only the devices of the open
  sessions; other addresses get no reply. Uploads, if you allow them, never
  replace a file (`name (2)`), are capped at 64 MB each and 1 GB and 200
  files in all, and are kept as `.enodix-partial` files until whole. Names outside the
  folder, links and Windows device names are refused, requests are
  rate-limited, and every request is logged in its panel. It shows in the
  status line with **Stop** for as long as it listens, and nothing in a
  workspace or a job can start it. The trust page says what it opens
  [137].
- **Import from SecureCRT** reads its XML export or its Sessions folder:
  folders become folders, and each session gives its address, port, protocol
  (SSH2, Telnet or Serial with its line), terminal type, description
  and jump host. Legacy crypto is never turned on for you. Usernames propose credential profiles you name.
  A stored password or passphrase is never read: the preview says it was
  left behind [138].
- **Import from PuTTY and KiTTY** reads a .reg export of PuTTY's Sessions key,
  PuTTY's registry (Windows), the ~/.putty/sessions folder or KiTTY's
  Sessions folder: SSH, Telnet and Serial sessions give their host, port,
  username, terminal type, Backspace key and serial line, and Legacy crypto
  is turned on only when a cipher list asks for an old algorithm before
  PuTTY's warning line. KiTTY's own registry key (KiTTY when it is not
  portable) is read too, from the registry or a `.reg` export of it. An SSH
  proxy that is another session of the import, by name or by host and
  port, becomes the host's jump host. Usernames propose credential profiles
  you name; key files and other proxies are listed and stored logins are
  never read [139] [255].
- **Import from MobaXterm** reads a .mxtsessions export or the Bookmarks of
  MobaXterm.ini: folders become folders, and SSH, Telnet and Serial sessions
  give their host, port, username, terminal type and comment. An SSH
  gateway that is another session becomes the jump host. Usernames propose
  credential profiles you name; key files are listed and passwords are never
  read [140].
- The CSV import fills **settings** (protocol, port, credential profile,
  jump host, environment, legacy crypto, terminal type, logging and the
  serial line), splits a port written after the address when asked, and a
  **username** column proposes one credential profile per username, which you
  name; no password is imported. A value the app would refuse fails its own
  row [142].
- The SSH config import now follows `Include` lines (relative to `~/.ssh`,
  with globs; each included file is listed), turns `User` with its
  `IdentityFile` or the SSH agent into credential profiles you name in the
  preview (a key stays in its file and is never copied; a user with no key uses the agent only when the config shows it), makes `ProxyJump`
  with several hops a chain of jump hosts (a hop that is not a host of the
  file becomes one of its own, built from the lines `ssh` applies to its name; a
  hop user or port that differs makes an entry of its own), and reads legacy
  `KexAlgorithms` and `HostKeyAlgorithms` as Legacy crypto, `LocalForward` and
  `DynamicForward` as port forwards and `ServerAliveInterval` and
  `ServerAliveCountMax` as the keepalive settings. `Match` blocks are still
  listed and left out, with the reason [143].
- The **Nornir import** can keep groups as folders: each host goes in the
  folder of its first or last group below the folders of its parent groups,
  and a new folder gets its group's port and platform once. Connection
  options give the port and an SSH or Telnet transport, and an **Ansible
  inventory** (YAML or INI) is read on the same path [144].
- `enodix-cli netbox preview` and `apply` read the devices of a NetBox or
  Nautobot and write them as host files, one way: the site is the folder,
  and the name, primary IP address, platform, role, rack, tags and custom
  fields become the host's. The API token is a named secret, the preview
  writes nothing, and hosts whose device is gone are listed and never
  deleted. The preview says which existing hosts `--update` would rewrite
  [145].
- With several hosts selected, the Hosts view's menu can connect to each one in a tab of its own (asking first above 5 sessions, and again when production hosts are among them), write one setting to every host (listing the files that will change first), move them to a folder and delete them, naming how many. A folder's menu has Connect to all hosts [147].
- **Export hosts…**, in the Hosts view's add menu, saves the hosts the tree
  shows (the typed words and the saved filter) as CSV in the columns the CSV
  import reads, so importing the file brings them back with their folders,
  tags, custom fields and own settings, or as JSON, the inventory that
  `enodix-cli inventory` prints, when the file name ends in `.json`. A CSV
  holds what each host sets itself, not what it inherits; folder settings and
  settings the import has no column for are not in it, and no secret is ever
  written. What was left out is said when the file is saved [148].
- Saved filters can **negate** a condition, list **alternatives** (either/or),
  match a **regular expression**, and on `address` match a **prefix** such as
  `10.20.0.0/16` or `2001:db8::/32` (IPv4 and IPv6) or a **range** such as
  `10.0.0.10-10.0.0.50`. The Save filter dialog offers them and a bad
  expression or prefix is refused with the reason; filters written before keep
  working unchanged [148].
- **Session logs say what they are.** Each log starts with the host's name and
  id, address and port, protocol, jump hosts, the device user name, your
  operating system user and computer name, the app's version and the start time
  with its zone, and ends with the end time and why the session ended (closed
  by you, closed by the device, or lost). A reconnection is still a new file.
  The new `log_header` setting turns the header and footer off for a host or a
  folder, and `log_time_zone` (`local`, `offset` or `utc`) puts the zone on the
  times before each line when `log_timestamps` is on. Without them, lines are
  stamped as before; only the header and footer are new [150].
- **Choose where session logs go and what the files are called.** Preferences
  has a **Log folder** (a full path; empty keeps the app's own folder) and a
  **File name** template with the host name, address, protocol, device user,
  date and time parts and a ticket, such as `{ticket}_{host}_{date}` for
  `CHG12345_r1_2026-11-28.log`. A ticket in the name is asked over the pane as
  the session opens. Whatever goes into a name is made safe, so no host name or
  ticket can write outside the folder. A workspace can suggest a log folder
  with `log_folder` in its `_workspace.yaml`, but logs go there only after you
  say yes in Preferences [151].
- Tabs that run the system's `ssh` (the way out for devices that need
  outdated algorithms) are logged like other sessions when the host's
  logging is on, with the same folder, file name, timestamps and notes of
  confirmed pastes. The log's header gives the host's address with its
  port, `Protocol: system ssh` and a `Client:` line naming the system's ssh
  client as insecure, and the log never holds the password typed at the
  client's own prompt [129] [151].
- Session logs start a new file at midnight and at a size (100 MiB unless set), named with `_part002`, `_part003` after the usual name so they sort. New settings `log_rotate_daily` and `log_max_size`, inherited like the other log settings [152].
- **Keep logs (days)** (`log_keep_days`), off unless set, deletes old log files when a log starts, only ones the log file naming can have made, in the host's log folder. A value set in the workspace deletes nothing until you allow it for the host (see Security, [357]) [152].
- **Raw log** (`log_raw`) also writes the bytes the device sent, exactly as received, to a `.raw` file beside the text log; it rotates and is cleaned up the same way [152].
- The Jobs view ends with **Today**: what was sent to devices from this
  computer today, newest first (job runs, snippet steps and confirmed
  pastes), with who did each, the time and the hosts [153].
- Job runs now record who ran them (the operating system user, the computer
  and the app version), when each host started and ended, and a digest of
  the lines each host was sent; runs kept before still open [153].
- A snippet's steps and a confirmed paste write a line into the session log
  ("--- paste of 12 lines confirmed ---"), by the new **Log what the app
  did** setting (`log_actions`, on by default), and are kept in a list of
  the day's runs, steps and pastes that the app can read [153].
- A snippet job now stops a host at the first line its device prints that
  matches the platform's error patterns (`% Invalid input`, `syntax error`,
  `Error:` and the like, built in for the six platforms and changeable as
  `error_patterns` in `_platforms.yaml`): the host fails with that line and
  what was sent, and gets nothing more. Pre-flight says which rule applies to
  each host, and a job can carry on after errors if you tick the option
  (saved jobs keep it) [156].
- A job can set its own **quiet time** (how long a host may stay silent
  without its prompt, 60 s unless set), **longest command** (30 minutes
  unless set) and **hosts at once**, saved with the job
  (`quiet_timeout`, `command_timeout` and `parallel` in `_jobs.yaml`). A
  platform definition can set its own defaults (`quiet_timeout`,
  `command_timeout` in `_platforms.yaml`); the job's setting wins over the
  platform's, which wins over the app's, and pre-flight says which applies
  to each host [157].
- A job answers a pager (`--More--`, `---(more 34%)---`, `<--- More --->`
  and the like) with a space and keeps nothing of it in the output. The
  pattern is the platform's `pager_pattern`, built in for the six platforms
  and changeable in `_platforms.yaml` (blank turns it off) [157].
- Pre-flight of a snippet or config backup job shows what each host will be
  sent: a host's row opens its exact lines, in order, with its variables
  filled in and the enable and paging commands the job sends first. Secrets
  are hidden, hosts whose lines differ from most are marked, and **Copy all
  as text** copies every host's lines. Start refuses, sending nothing, if
  what the job sends changed since pre-flight showed it [158].
- `enodix-cli run <workspace> <saved job>` and
  `enodix-cli backup <workspace>` run a saved job or a config backup without the window, by
  hand or from Task Scheduler, cron or a systemd timer. They take
  `--folder`, `--filter` and `--host`, keep the run and the configurations
  where the app shows them, print a summary (or `--json`) and exit with 1
  when a host failed. Production hosts run only with `--production`, and a
  host whose key the app does not trust fails with the reason. `--plan`
  shows what would be sent and the plan's digest without connecting;
  `--expect-digest` refuses a run whose plan changed since, and lines the
  command guard asks about are sent only with `--confirm-guarded` and
  `--expect-digest` together. Ctrl+C stops a run and its kept run says so
  [159].
- "Record…" in a session's menu records what you type and the prompts the
  device shows, and Stop opens them as a new snippet with steps, unsaved,
  in the steps editor. Each line is a step that waits for the prompt seen
  after it; answers to questions such as `[confirm]` are kept as answers.
  Passwords are never recorded: what you type at a password question, or
  without echo, becomes a variable such as `{{password}}`, and a value
  after `secret`, `password`, `community`, `key` and the like inside a
  line becomes `{{secret}}`, listed in the draft [162].
- A snippet's steps can keep a value from the device's output with
  `capture`, for `{{name}}` in the lines of later steps, and run a step only
  `if`, or `unless`, a pattern showed in the last output. The preview shows
  both. A kept value may hold only ASCII letters, digits and
  `. _ : / @ + , = -`; anything else (a blank, `|`, `;`, `$`, `?`, a line
  break), a leading `-`, more than 256 characters, or a line it would turn into another
  command that can take a device down stops the run, and nothing more is
  sent [162].
- The snippet tab edits a snippet's steps: add, remove and reorder them, and
  set each step's line, what it waits for, answers, stop patterns, kept
  values, if or unless, and timeouts. The editor checks them as you type
  and shows each problem (a bad pattern, a value used before it is kept, a
  step that does nothing) beside its field, and Save waits until none is
  left. Running steps still shows what they will do first [162].
- A job can run a snippet with steps: each host runs the steps with its own
  values and the values it keeps, after the job has logged in and turned
  paging off. Pre-flight shows each host's steps, names a step's line that
  can take a device down, and confirms production hosts as for any job;
  steps changed after you looked are refused at the start. A stop pattern, a
  platform error line, a wait that runs out (a question nothing answers) or
  a kept value that does not show fails that host at that step, and the
  other hosts carry on. `enodix-cli run` runs such a saved job the same way
  [162].
- Config backups can be written to a git repository you name in Preferences:
  after each backup run the newest configuration of every host is committed
  in one commit, never pushed [163].
- A configuration can leave the app with its secrets masked: passwords, secrets, keys, community strings and hashes of Cisco, Arista and Junos become `<masked>`. The git store masks by default (Preferences, "Mask secrets in the git store"); saving or copying a version from the history can mask too, and the kept versions are never changed [163].
- The config history can keep fewer versions: "Keep backup versions" and "Keep
  backup versions (days)" in a host or folder settings delete older versions
  after each backup, never the newest; by default everything is kept. A
  value set in the workspace deletes nothing until you allow it for the
  host (see Security, [357]) [163].
- The config history can search the latest configuration of every host for a
  text or a regular expression (case ignored unless asked), showing host, line
  number and the line with some context, at most 500 lines, and compare the
  latest configurations of two hosts in the same diff view [163].
- A failed or cancelled SFTP transfer in the Files tab keeps its partial file and can be resumed: Resume compares what is already there with the device's side (the size and the last 256 KiB), asks, and sends only the rest. SCP cannot resume, and says so [164].
- **Fetch file…**, a job that fetches one named file from each host into
  `<folder>/<host>/` on your computer: tech-support bundles, crash files.
  The path may use host variables, the host's name becomes a safe, unique
  folder name, nothing is written through a link, a file already there is
  never replaced (the new one gets a numbered name, unless you choose to
  replace it), and a host without the file fails with the device's message
  while the others go on. The kept run records each file's path, size and
  checksums [165].
- The Files tab sends and fetches whole folders. **Upload folder** and a
  folder row's **Download** first show the number of files and folders and
  the total size, and what is left out (links are never followed, names from
  the device that cannot be local files are skipped); each file then goes
  through the usual checks, a failure does not stop the others, and a
  summary says how it ended. Over SCP only the files directly in a folder
  are sent [165].
- The Files tab has **Synchronise…**. Pick a local folder and a direction (a
  mirror up, a mirror down, or both ways) and it compares the folder with the
  one shown by size and time, then lists what would be copied each way and,
  if you asked, what a mirror would delete, before anything moves. Deleting
  is off by default and needs a yes of its own, apart from the copy's; it
  happens only after every copy has gone through, and only to a file that is
  still as it was compared. Copied files keep their source's time, so a second
  comparison finds nothing to do. Links are never followed, copied or deleted;
  names that differ only in capital letters are left alone [165].
- An upload is **checked on the device**: after it, in the Files tab and for
  each host of a file job, the platform's checksum command is run
  (`verify /md5 {path}` on IOS, `bash sha256sum {path}` on EOS and SR
  Linux, `sha256sum {path}` on FRR, `file checksum sha-256 {path}` on Junos,
  `show file {path} sha256sum` on NX-OS), its answer read
  and compared with the file's checksum. The transfer is marked Verified, or
  Failed with both checksums when they differ (the file is left on the
  device), or Not verified with the reason (no command, the device's error,
  no checksum to read, a path with characters a device's command line cannot be trusted with, a device that stays silent). A platform's
  `checksum_command` (with `{path}`) and `checksum_algorithm` (`md5` or
  `sha256`) are changeable in `_platforms.yaml`; `verify_uploads: off` turns
  the check off for a host or folder, and a file job's pre-flight says which
  hosts are checked [166].
- Edit on a file in the Files tab opens it in a text editor and Save writes it back to the device. The editor keeps the file's encoding and line endings, refuses binary files and files over 1 MiB and says why, writes through a temporary name and a rename where the device can (and says so where it can only write directly, as over SCP), asks before it overwrites a file that changed on the device since you opened it, and asks before closing with unsaved changes [167].
- A session's Files opens the host's Files tab in the session window you asked in, with a connection of its own and everything the tab has in the main window (local pane, editor, permissions, settings, transfers). Closing that window, or quitting the app, asks first while its Files tab has transfers running or text edited and not saved, and switching workspace closes it. Two Files tabs to one host, one in each window, share the host's limit of transfers at once, and closing one cancels only its own [167].
- The Files tab shows the free space of the folder shown (where the device offers SFTP's statvfs extension, else it says the device does not say), and an upload that will not fit asks first: it says how much is free and how large the file is, writes nothing, and offers Try anyway [167].
- The Files tab can show a folder of this computer beside the device's listing (Local pane): tick files in it and Upload sends them into the folder shown on the device, and Download here puts the files ticked on the device into the folder the pane shows. They are the same transfers as before, so a file of the same name is asked about first and nothing is replaced silently [167].
- The Files tab runs up to three transfers to a host at once over SFTP, one over SCP (an **At once**
  box in the tab sets 1 to 8). Two transfers to one path never run together,
  a device that refuses an extra connection gets fewer at once with one
  notice, and the free-space check of an upload counts the uploads already
  under way [167].
- The Files tab has Permissions… on each row of an SFTP device: it shows the file's mode as a read, write and execute grid and as octal, with its owner and group (shown, not changed), and sets a new mode with a production host asking first and a refusal shown in place; over SCP the tab says permissions cannot be changed. Uploads and downloads over SFTP now keep the file's modification time (setstat, the local file's time), with a Keep file times switch in the tab, on by default, and a note on the transfer when a device or disk would not take it. Over SCP the time is sent only if you tick Send file times over SCP, which some devices refuse [167].
- `enodix-cli logins list` and `logins accept` confirm the stored logins
  that wait for a yes, and `enodix-cli proxy-login mark` and `unmark` mark
  a named secret as a proxy login, on a computer that runs only
  `enodix-cli` or the Python package. `logins list` shows what the app's
  card shows, with control and invisible characters made visible, and a
  digest of the listing. `logins accept` asks on the terminal; with nobody
  to ask it takes only that digest, so it confirms exactly what was listed
  and nothing changed since. Both work only for a workspace folder approved
  on this computer, and are refused in a script job and while the app runs
  [387].

### Changed

- The end-to-end smoke test now runs in CI on a Windows runner for every
  pull request and push to `main`, clipboard steps included, and keeps its
  log and pictures when it fails. A release needs it green
  on the tagged commit, as part of the release gate's CI check [72].
- The release process has a gate: CI (the smoke test included) green on the
  tagged commit and on record, the lab suite's output when the lab is
  reachable, and a pre-release first. The release workflow now checks CI
  and that no changelog fragment is left before building, publishes only
  pre-releases and no longer starts the PyPI and winget upload by itself.
  The maintainer, or an agent on the maintainer's instruction, tags (signed),
  promotes and runs that upload; every pull request's review is written down
  in `docs/dev/releasing.md` [76].
- The interface is split into chunks: a view tab (the imports, Preferences, jobs, runs, Files, config history, Python setup) loads when first opened, and a session window loads only what it shows, so windows start with less to read [81].
- The notices at the bottom of the window (a job still running, a window
  not answering, the update, credential request and vault cards, and the
  card of the last layout) are stacked in one column at the bottom right,
  so none covers another's buttons at any window width [98].
- The Hosts view stays quick with tens of thousands of hosts: the tree
  draws only the rows on screen, keys typed in the filter while it is
  still matching are taken together, clearing the filter puts the folders
  back as they were open before it, and saving a host no longer reads the
  whole workspace again [146].
- Logs of a workspace are kept in a folder named after the workspace folder
  and a short form of its id, so two workspaces whose folders share a name no
  longer write into one tree. The first time a workspace opens, its earlier
  logs move there; if another workspace you use has a folder of the same name,
  they stay where they are for you to move [151].
- A job that used to finish past an error line now fails that host there:
  tick **Carry on after errors** for snippets where such a line is expected [156].
- The approval digest of a platform now covers its `error_patterns`,
  `pager_pattern`, `quiet_timeout`, `command_timeout`, `checksum_command`
  and `checksum_algorithm`, so approvals already given for a changed
  built-in definition are asked once more. A definition from the workspace
  is not run for the upload check until it is approved [156] [157] [166].
- The app's identifier is now `dev.enodix.enodix` (it was `dev.enodix.app`,
  an ending macOS reserves for app bundles; the new one ends in a part of
  its own, as Flatpak and D-Bus names want). The first start of this
  version moves your data folders and your saved logins in Windows
  Credential Manager to the new name, before it shows anything: settings,
  the vault, known host keys, workspaces, logs, job results, config
  backups and the Python environment. Each login is read back under the
  new name before the old one is deleted, a move cut short is finished at
  the next start, one that fails is put back and tried again, and Linux
  keeps the folder's permissions. Each old folder is replaced with a short
  note saying where the data went, so an older version started afterwards
  cannot begin again with no settings. If something looks missing, the
  install guide says where to look. `enodix-cli` finds the data under
  either name, and `clear-keychain` and the uninstaller remove what is
  under every former name [185].
- A host with no platform, or one on a platform your workspace defines,
  is now also asked about every built-in platform's `erase`, `format`,
  `reload` and `write` commands, such as `erase /all nvram:` and
  `erase flash:`. The guide now lists plainly what the command guard does
  not see, and says its short forms were not checked on devices [354].
- `enodix-cli run` and `backup` no longer exit with 0 when hosts were left
  out: they exit with 3 when every host that ran finished but others were
  skipped (`--allow-skipped` makes that 0), and with 4 when the run could
  not be kept whole with the app's runs. The `--json` summary gains
  `unkept`. This changes the command line's contract: a scheduler that
  treated only 0 as success now sees partial runs. The Python package
  names the statuses (`CliFailed.kind`, `enodix.EXIT_SKIPPED`,
  `EXIT_NOT_KEPT`) [362].

### Fixed

- Running a snippet with steps from the main window no longer says
  "Cannot run …: the session is no longer connected" after it started, and
  the reason a snippet could not be sent or run (for example that it changed
  since you looked at its steps) is now shown in the Snippets view, where
  you are, instead of only in the Hosts view [73].
- Documentation that no longer matched the app: which workspaces the
  credential agent answers for, the update check of signed releases, telnet
  through a jump host in the lab guide, automatic reconnect, the 1.25 MiB a
  background tab takes before its device is paused, and the date the device
  platforms were last tested. The release steps now include checking
  `docs/trust.md` against the code [78].
- With Legacy crypto on, a device whose Diffie-Hellman group exchange has
  only 2048-bit groups is reached: the session now takes groups from 2048
  bits, and asks for 3072 instead of 8192, which an old processor could
  take longer to answer than the connect timeout [83].
- A group exchange whose group the session refuses now says so: the
  message names the size the device sent and whether Legacy crypto would
  help. For a group smaller than 2048 bits, which is refused even with the
  switch on, it offers the system's ssh client. Before, it ended with "Key
  exchange init failed" [83].
- Approvals kept by an earlier build are read again: a backup on login
  approved before its address, port and profile were part of the approval
  asks once more, and the approved definitions stay approved. When your
  answer to the backup on login question cannot be kept on this computer,
  a bar says so and the backup runs this once [89].
- A file job's pre-flight no longer says that a definition waiting for
  approval sends its commands and types the enable secret: it says the
  file is sent into the definition's file folder, and names it [89].
- The Nornir plugin's host key check no longer refuses a trusted host whose
  address has capital letters, and scrapli accepts a trusted host on a port
  other than 22 [92].
- Setting up the app's Python environment installs every library, and
  everything it needs, at versions known to work, and from ready-made
  packages only: a library released without them for your Python (as
  lxml 6.2.1 was for a time, which NAPALM needs) no longer makes the setup
  try to compile it and fail. The Python bridge's tests use the same
  versions [98].
- **Ctrl+Shift+6** (Ctrl-^, Cisco's escape that stops a ping or a
  traceroute) sent nothing in a terminal; it now sends 0x1E, like Ctrl+6,
  on any keyboard layout [99].
- A session in a tab that is not shown no longer stops after about 1.25 MiB
  of output: it keeps being read and logged for as long as it runs, its
  keepalives and port forwards carry on, and when the tab is shown the
  terminal has the last of the output, as much as its scrollback holds, in
  the right state (a full-screen program, its colours and modes) [102].
- SSH connections send each keystroke at once, with Nagle's algorithm off
  as OpenSSH does for interactive sessions: on a slow link, a key typed
  while an earlier one was still unacknowledged could wait for it, which
  felt like lag. This covers direct connections, the first leg of a jump
  chain and file connections [110].
- A paste into a host whose `encoding` cannot hold one of its characters
  is no longer sent with a `?` (the help key on most network command
  lines) in its place: nothing is sent, and the terminal names the
  characters. A paste dropped because the session closed now says so on
  the terminal instead of vanishing, and Alt+click no longer sends arrow
  keys that edit the device's command line [112].
- Multi-send: a member that connects or joins while a line is being typed
  (an automatic reconnect, a slow login) no longer receives the rest of it
  (`ip route ...` for `no ip route ...`). It waits for the next line, after
  Enter or Ctrl-C or a three second pause, and its header says so [118].
- A device that refuses the password but offers keyboard-interactive login
  is now asked that way once, as OpenSSH does: an authentication server
  that answers only there (a RADIUS or PAM challenge, a code after the
  password) can be logged in to, and an expired password's request for a
  new one is shown in the pane. The password answers only a hidden question
  that asks for exactly the login's own password ("Password:", "`<user>`'s
  password:"); anything else, a one-time, new or enable password included,
  is asked. A connection makes at most one password attempt and one
  keyboard-interactive login, so a wrong password, stored or typed, now
  counts twice against an account that locks after failures, where it
  counted once, and a job costs two failures per device [123].
- Import with Replace no longer overwrites a host whose file was edited, or
  removed, in another program after the preview: that host is listed as failed
  in the report and the edit stays [149].
- A slow disk or network share no longer holds a terminal back: session
  logs are written on a thread of their own. If the log falls far behind,
  the session shows "Not logging" and goes on, and a share that stops
  answering no longer keeps a session from closing [155].
- Two config backups of the same host saved in the same second, by the app
  and the command line, both keep their version: neither overwrites the
  other [159].
- Config history versions are named by UTC time, so the hour that repeats when
  clocks go back no longer makes the wrong version the latest or compares a
  backup with the wrong one; versions kept before are still read and ordered,
  and times show in local time as before [163].
- A transfer on a slow link is no longer failed as stalled while the device keeps answering: the stall rule fires only when no byte arrives for three connect timeouts [164].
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
- The move to the new identifier now finishes when a WebView2 cache was
  left under the old local name after the commit: that cache is deleted,
  and a note that cannot take a folder's place says what is in the way.
  A marker naming the old folder in other letters (Windows) is taken up
  as that folder's, and one this version cannot read names every folder
  where the data may be. Where the file system cannot rename without
  replacing, a file is moved through a hard link, which never replaces
  anything [185].
- Two tests that failed at random on a loaded machine no longer do: the
  unreachable update server one (its "closed" port could be taken by another
  test) and the burst of file changes one. Every test's closed port now comes
  from one place that keeps it from being taken [186].
- Keys typed while a session was opening, or quickly one after another,
  could reach the device out of order (`lines` arriving as `l0i0n0es`): each
  key was its own request to the app, handled in no set order. A session's
  input now goes one request at a time, in the order it was made, whatever
  its origin. A session is moved to another window or docked only once its
  input has been sent, and a reconnect never sends the old
  connection's queued input to the new one [220].
- A snippet's steps are refused, with nothing sent, when a line or answer holds
  a character the host's encoding cannot hold (it would go out as `?`, the help
  key); the window names the characters by code, as for a paste. Typed input is
  unchanged and the guide says so [224].
- A file job's pre-flight now says that a host's platform definition is refused, with the problem's text, instead of "no file folder"; the folder of a definition is checked without the blanks around it, and the definition's name is written out in the approve box [228].
- A tab drag, a split divider drag or a panel resize no longer gets stuck
  when the window loses the pointer capture without a release (a tab
  removed under the pointer, a drag cut off by the system) [237].
- The PuTTY import reads the registry through its Unicode functions, so a
  host name or username with letters outside English comes out as written;
  the console's code page of `reg query` turned them into other letters or
  `?` before [255].
- The PuTTY import reads a folder of session files up to 64 MiB and 200,000
  entries in all, and refuses a wrong folder (a home, a drive) at once
  instead of reading every file in it [255].
- The MobaXterm import skips a serial session saved with only a
  description, such as `(USB Serial Port)`, instead of making a host whose
  port is `(USB`; a serial port the app refuses is skipped the same way
  [255].
- The Ansible import refuses broken YAML with its YAML error even when a
  line of it looks like an INI section (`[a, b]`), and refuses a file that
  is a list of hosts with a message saying what the file should be, instead
  of making a host named `-`. An INI section header may have a comment
  after it [255].
- The Nornir import says so when a host's connection plugins disagree on
  SSH or Telnet [255].
- A host or folder name longer than 245 bytes is refused up front with a
  plain reason, in New host, New folder, Rename and every import, instead
  of failing when the file is written [255].
- When an XMODEM or YMODEM send has had every block acknowledged and only
  the end of the file goes unconfirmed, the transfer says the device may
  have the whole file, instead of saying it stopped answering [255].
- An SSH agent profile's chosen key, and **Only this key**, now hold
  outside the app's own SSH too. The system ssh tab gives OpenSSH the key's
  public half (with `IdentitiesOnly=yes` for **Only this key**), and the
  Python bridge (Nornir, Netmiko, NAPALM, host enrichment) gives paramiko
  that key alone or first, so a device that locks an account after a few
  refused keys is no longer offered every key the agent holds. With **Only
  this key** and a key the agent does not hold, the tab ends before ssh
  starts and a script's host gets no login. An agent profile that names no
  key no longer passes Netmiko `use_keys`, which made it refuse to start
  [262].
- A step whose line ends like a prompt (`show run | include 100%`) no longer
  takes its own echo for the prompt, sending the next line before the device
  answered [342].
- Over SCP with file times on, a device sending a time this computer cannot
  hold no longer stops every later transfer to that host until the app
  restarts: the file comes without its time and the row says why. A
  transfer that fails on a fault now always lets the host's next one run,
  and a device that sends endless or repeated header lines fails that one
  transfer instead of using memory without end [347].
- With a Files tab on the same host in two windows, closing one of them could
  cut the other window's transfers ("connection lost") and leave its queued
  ones waiting until something new was added. Now a transfer keeps the
  connection it runs on until it ends, the queued ones go on over the tab
  left open, and the closed tab's connection ends once nothing uses it. A
  transfer running when its own tab reconnects also carries on to the end
  [348].
- A paste at the default line delay now shows its bar for as long as lines
  wait to go out. Stop, a key typed (Ctrl+C too), disconnecting or closing
  the tab holds back the lines not yet handed to the connection, and the
  count of lines sent is correct. Before, the whole paste was handed over
  at once and nothing could stop it. Lines the connection already took
  (an SSH channel takes up to about 2 MiB) still reach the device and run.
  A stop forgets the paste's approval. A stopped paste to the multi-send
  group stops every member, also those shown in another window. A line
  the app refuses ends the paste with its reason, not as a stop [353].
- The window no longer waits while the vault derives its key on unlock or
  on a password change. When the app cannot hear the computer lock
  (no system bus or logind as it starts, Windows refusing its notifications
  after login, macOS), Preferences, Security says so beside "Lock when the
  computer locks or sleeps" and offers the lock after minutes without input,
  and the watcher keeps trying instead of giving up [355].
- On Linux, a keyring that starts after the app (a desktop still logging
  in, a slow start of the Secret Service) is found without a restart: the
  keychain is looked for again when the Credentials view opens and when a
  credential is next needed. A data folder that is a link to a folder others
  can open is now reported at start instead of being left as it is without a
  word [356].
- Files: a resumed transfer goes on only while the file it copies has the
  size and time it had when its part was started; otherwise it says why and
  sends the whole file again. A resumed download is compared whole with the
  device's checksum where its platform has a checksum command [359].
- Files: Synchronise checks each copy's target again just before it starts
  and before the copy is put in place, and leaves out (and lists) one
  changed since the comparison, holding a mirror's deletions back; partial files
  of unfinished transfers are never copied or deleted; Both ways warns above
  the list, and needs its own yes, when the device's file times are before
  2000 or most files' times are hours apart [359].
- Files: a name the device lists with a blank at its start or end is used
  as it is, never trimmed into another file's name; the stall rule counts
  per request, so a request the device never answers stalls while another
  transfer runs, and one answered late, out of order, does not; the fetch job refuses the same Windows device names as the
  Files tab (`COM0`, `LPT0` and the superscript digits too); the editor's
  scratch folders live in the app's data folder and old ones are removed at
  start [359].
- NetBox and Nautobot sync: an update now clears the tags, text fields and
  custom fields the system cleared and keeps the ones you added yourself, a
  renamed device is reported and followed with `--rename`, and
  `apply --expect-digest` writes only what the preview showed. A synced host
  moved out of the sync's folder is found instead of created again, and
  every text from the system is screened for hidden characters [360].
- SSH config import: an `Include` inside a `Host` block now applies only to
  the names of that block, as in `ssh`, so its lines no longer reach every
  other host; a `ProxyJump` with a token such as `%h` is refused with why,
  and a host whose first proxy line is a `ProxyCommand` gets no jump host
  from a later wildcard `ProxyJump` and is listed [361].
- The operator a session log, a job run and the day's activity name is the
  account the app runs as, asked of the system (`DOMAIN\user` on Windows),
  not what the `USERNAME` or `USER` environment variables say; a name taken
  from the environment because the system did not give one is marked so.
  The guide says what these records are: attribution, not evidence [363].
- A session log that gave up (a disk too slow to keep up, a failed write, or
  not finished writing when the session closed) now ends with a line saying
  when and why, and how much waiting output was dropped, instead of looking
  like a log that ended; one not finished when its session closed is listed
  under Today in the Jobs view [363].
- The lines the app writes into a session log (a confirmed paste, a
  snippet's steps, a log that gave up) start with `§`, and a device's line
  that starts with `§` gets a space in front in the text log, so a device
  can no longer print a line that passes for the app's [363].
- Keypad Enter (`\eOM`) ends a pasted line like `\r`, so it asks where a
  line with its Enter does. The command guard now also reads a line as the device may run it,
  behind `^U`, `^C`, an Escape or a rubbed-out character, and checks a
  line ended by a control key such as `^Z` or `^O`, for every paste:
  `^Ureload` is named as `reload` [375].
- A key typed while a paste or a mapped line is still being checked no
  longer reaches the device before it: it waits and goes right after that
  paste, or is dropped, and the terminal says so, if the paste is not sent.
  Keys that wait more than a second are said on the terminal, and Ctrl+C
  then cancels the paste they wait for [376].
- An XMODEM, YMODEM or ZMODEM transfer on a serial port could stop for 10
  seconds and ask for a block it already had; a YMODEM batch from lrzsz's
  `sb` then failed when the next file began [382].
- A serial session could say it had closed a moment before its port was
  free again, so opening the port at once was sometimes refused as in use
  [382].
- Open with the system ssh could leave out the outdated algorithms when
  asking the client what it supports took more than 10 seconds (a busy
  computer, an antivirus scanning it, a cold disk); the device then refused
  it with no word about why. The client now gets 30 seconds the first time,
  its answer is kept until the app closes or the client changes, and when
  it still cannot be asked the tab says so in plain words before the client
  starts. The tab opens at once meanwhile, its status line reading
  "Connecting: asking ssh which algorithms it supports…" until the answer
  comes, and closing it then ends the questions and starts no ssh [382]
  [408] [413].
- Saving a quick session as a host writes its file once, whole. Before, the
  file was written with the address alone and then again with the rest, so
  live reload, another window or `enodix-cli` could read a host without its
  jump host, port or other settings in between, and a crash there left it
  that way on disk [409].
- Imports write each new host file whole before it appears, and renaming a
  host that names itself in its file puts the new name in before the file
  moves. Before, live reload, another window or `enodix-cli` could read an
  imported host as an empty file, or a renamed host under its new file name
  with its old name [412].

### For contributors

- The window's side of the app (the shell) has tests of its own: each kind
  of session (SSH, telnet, serial, a local shell, the system ssh tab) is
  opened through the same commands the window uses, without a window, and
  must answer in time; and a check of the shell's source fails on any call
  that would lock the workspace again while it is held, the fault behind
  0.8.0's system ssh tab. They run on Linux and Windows with the other
  tests [70].
- The interface has tests of its own, run by `npm run test:ui` (vitest),
  `npm run check` and CI: every way to paste asks first where it should,
  where terminal input comes from, shortcut keys on AZERTY, Dvorak and
  other layouts, the multi-send group's pastes, and a session's first
  output before it has opened [71].
- The smoke test keeps a picture of every window and what each showed (open
  dialogs and menus) when a step fails, and waits for a dialog to be gone
  before the next click, which made it fail now and then; the watch on the
  app's connections no longer fails on the test's own DevTools client whose
  end had already closed [73].
- Two more smoke steps that failed now and then wait for what they need: the
  Snippets panel listing a renamed snippet before its Delete is clicked, and
  a docked session being connected before Ctrl+Shift+N moves it (the app
  refuses a move while a session connects, without a sign; the failure of
  that step seen later was keys arriving out of order, #220). A failed run's
  pictures now also list the tabs, their states and the status and alert
  lines [73].
- The smoke test drives snippet steps through the interface: the question
  with its preview, Cancel, Run to the bar's end, Stop, typing in the
  terminal, and a snippet changed after the preview. A serial file transfer
  and a login through the system ssh are still not driven [73].
- The core can send SSH keepalives at an interval of its own instead of one
  per connect timeout, which the new Keepalive settings use. The idle-session test no longer relies on a 200 ms login, which
  failed on a loaded machine [74].
- The Linux CI job installs `lrzsz` and `socat` and runs the XMODEM and YMODEM
  interoperability test against the real `sx`, `rx`, `sb` and `rb`, which now
  also covers a cancel from either side, files whose last block is padded
  and YMODEM files that are empty, one block long or made of or ending in
  0x1A bytes [75].
- The lrzsz interoperability test no longer fails now and then on a loaded
  machine: lrzsz's receiver flushes its terminal as it exits and, on a pseudo
  terminal pair, that threw away the last ACK, so the test waited for an
  answer that was gone. lrzsz now talks to the test through a socket pair,
  and a timeout names the transfer and its last state [75].
- `npm run measure` measures the release build under load on a generated
  workspace: the Hosts view (start, a filter that shows every host, each
  keystroke in the filter, scrolling, the page memory after seven filter
  changes) and the terminal (throughput with and without highlighting,
  twenty panes streaming at once, a scrollback of 100,000 lines). It keeps
  the figures with their spread and the machine's load, and compares them
  with another build measured in turns alongside (`--against`) or with a
  recorded baseline when the machine is quiet; a figure counts as worse
  only beyond its margin and outside the runs' spread [80].
- The installer check in Windows Sandbox can now also check the update path: with `--update`, an installed older copy, built with a throwaway test key, updates itself over https from a server inside the sandbox, and an older signed installer offered under a higher version number is refused. `npm run test:update:build` makes the builds. The releasing guide also says what happens to installed copies if the updater's key is lost [88].
- The credential agent escape test that replaces the `enodix-cli` file
  after a yes given by hand no longer fails on Windows with os error 32: it
  waits until the script's run of the binary has ended before it copies
  over that file [95].
- Linux CI runs the tests with a GNOME Keyring of its own under
  `dbus-run-session`, so the keychain tests run there against a real Secret
  Service; `npm run test:linux` does the same when `gnome-keyring-daemon` is
  installed [97].
- xterm.js and its addons are pinned to exact versions, and a test fails
  when the installed one lacks the private fields the app reads to tell
  typed keys from the terminal's replies [112].
- The core can plan a connection to a selection or a folder, write one setting to many hosts, and move or delete many hosts at once, each failing cleanly before it writes anything it can foresee [147].
- The winget job of the Distribute workflow checks whether the package is in
  `microsoft/winget-pkgs`. Until the first version is accepted it ends green
  with a notice instead of failing on every release; run it again for the
  missed versions afterwards. A 404 counts as "not in winget yet" only when
  the same path rule finds a package that is surely there, and its `curl`
  calls have a time limit [170] [255].
- The test that closes the app while a file is sent no longer loses a race on
  a loaded machine: the close is issued before the device is let go on, so
  the file cannot finish first. The smoke step that drags a tab into another
  pane waits for the panes to be at rest first [221].
- The Windows Sandbox smoke run gets the host's OpenSSH client (mapped read-only, on the PATH), so the system ssh steps pass there; with no ssh client at all the smoke test skips those steps and says so [260].
- The smoke test no longer fails at random in Windows Sandbox when the lent ssh client exits at once: it leaves the system ssh tab by Disconnect or, once the session has ended, by the tab's own New connection [265].
- A command-line tool test no longer fails at random when the tool exits before reading its input [271].
- The workspace tests run with cargo-nextest (`npm test` is now `cargo nextest run --workspace`, and CI and `npm run test:linux` use it too): 92 s instead of 625 s on a development machine. Install it with `cargo install cargo-nextest --locked` [372].
- `serial_lrzsz.rs` shows what lrzsz said when it fails and requires a clean
  transfer to need no retry; the virtual serial port takes a moment to
  close, and the test server's ZMODEM device records what it saw before its
  prompt returns [382].

## 0.8.1

A fix release for two faults in 0.8.0.

### Fixed

- **Open with the system ssh (insecure)** never opened: the tab stayed on
  connecting and the workspace stopped responding until the app was
  restarted. It now opens [27].
- A local shell tab could open with an empty terminal and no prompt, most
  often when opened right after the app started on Windows. Its start-up
  answer to the console is no longer lost, so the prompt always appears [22].

## 0.8.0

This release reaches more of what a network engineer touches in a day: port
forwards and a SOCKS proxy through a device, a shell on your own computer in
a tab, snippets that wait for the device, files over a serial console, and a
long list of SSH additions (certificates, hardware keys, agent forwarding,
telnet behind a jump host, hosts from your `~/.ssh/config`). Devices that
speak only old algorithms the app will not implement can now be opened with
the computer's own `ssh`, marked insecure. Linux is stated as a supported
platform.

### New

- Snippets with steps: lines sent one at a time to the session in front of
  you, over SSH, telnet or serial, each waiting for the device's prompt (or
  a pattern of its own) with a timeout; questions such as `[confirm]`
  answered when they show; the run stopped at the first error pattern,
  naming the step and line. Shown before it runs (always on production),
  followed in a bar with Stop while it runs, and stopped by typing in the
  terminal. Written beside the other snippets in `_snippets.yaml` [23].
  A paste, or a snippet without steps, also stops a run, and none of that
  paste is sent to the session.
- Port forwards and a SOCKS proxy on SSH sessions, as `ssh -L` and `ssh -D`
  do [21]. Set `forwards` per host or per folder in the workspace files; the
  app opens them when the session connects, over the session's own
  connection (so through its jump hosts, with no second login), and closes
  them when it ends. The header shows **Forwarding n**; clicking it lists
  every open forward, where it listens and why its last connection failed,
  with **Stop** for each. Remote forwards (`ssh -R`) are not supported.
- **Local shell**: a shell on your own computer in a tab, a split pane or a
  session window, with no workspace needed [22]. On Windows PowerShell,
  Command Prompt and each WSL distribution; on Linux your login shell and the
  others in `/etc/shells`. Choose it in the quick connect form or with
  **New local shell** in the palette; the **Local shell** preference picks
  the default. It starts in the workspace's folder and has
  `ENODIX_WORKSPACE` and `ENODIX_CLI` set, so the Python bridge works in it.
  It is not logged and never joins multi-send.
- Settings per host or folder, inherited like the others [24]: **terminal
  type** (`terminal_type`: `xterm-256color`, `xterm`, `vt100`, `ansi` or
  `linux`), **character encoding** (`encoding`: `utf-8`, `iso-8859-1`,
  `windows-1252` or `cp437`; the terminal and the log always show UTF-8),
  **timestamps in session logs** (`log_timestamps`, the local time before
  each line) and **automatic reconnect** (`auto_reconnect`). A session that
  drops waits 2 s, growing to 60 s over 8 tries; the closed bar counts it
  down, any key stops it and Enter reconnects at once. It tries again only
  when the connection was lost, or the device (or a jump host) could not be
  reached or hung up before the login began. It never repeats a refused
  login, a device that closes or stops answering during the login, or a jump
  host lost while a login runs through it, because each try can count against
  the account on a RADIUS or TACACS+ server; reconnect by hand once you have
  checked the login. It never answers a host-key question. The count starts
  again only after a session has stayed connected for a minute, so a device
  that accepts and drops at once uses the tries up. A telnet session behind a
  jump host that goes away is a lost connection and reconnects; one the
  device closes does not.
- **Colour schemes** in Preferences: Solarized Dark and Light, Dracula, Nord
  and Gruvbox Dark besides the app's own colours, and **Own colours** for the
  background, text, cursor, selection and any of the 16 palette colours [24].
  Highlight rules that name a palette colour follow them; rules with a
  `#rrggbb` colour keep it.
- **Key bindings** in Preferences [24]: move the window's shortcuts (search,
  switch workspace, close tab, multi-send group, open in window, side view,
  Preferences, edit host, details), and bind a key to a snippet with
  **Snippet keys**, sent to the active session like a click in the Snippets
  view; that key no longer reaches the device. A key needs Ctrl or Alt
  (function keys stand alone). Keys the app keeps (copy and paste, search, the
  tab keys, the font size keys, the side view keys) cannot be bound, and
  Preferences says why. A key bound to a snippet sends it once per press.
- **Send break** on telnet sessions, in the session menu [24]: the telnet
  BREAK command, which a terminal server turns into a break on its console
  line (serial sessions already had it).
- **Send file…** and **Receive file…** on serial sessions, with XMODEM,
  XMODEM-CRC, XMODEM-1K and YMODEM [47]: the way to load an image into a
  router's ROMMON or a switch's boot loader before the network is up. A bar
  shows the file, bytes, blocks and retries, and **Cancel** tells the device
  to stop. A damaged block is sent again up to 10 times; a device silent for
  a minute at the start, or 10 seconds later, ends the transfer with the
  reason. YMODEM names never reach outside the chosen folder and never
  replace a file (`config.txt` becomes `config (2).txt`); a file cut short is
  removed. ZMODEM and Kermit are not supported, nor transfers over telnet
  or SSH (the Files tab does SSH).
- **OpenSSH user certificates** [26]: a profile with a private key offers the
  certificate beside it (`id_ed25519-cert.pub`) first, as `ssh` does, and a
  profile that uses the SSH agent uses the certificates the agent holds. If
  the server refuses the certificate, the key is tried on its own.
- **Host certificates** [26]: a `@cert-authority` line in `known_hosts`
  trusts the authority that signs your devices' keys instead of each key.
  The patterns follow OpenSSH (`*`, `?`, `!`, `[host]:port`, and hashed
  patterns from `ssh-keygen -H`). The certificate must be a host
  certificate, signed by that authority, valid now, without critical
  options, and name the host as written in the workspace; otherwise the
  app asks about the key inside it and says why the certificate was not
  taken. Jobs count such a host as trusted; Python scripts do not use
  authorities yet.
- **Revoked keys** [26]: a `@revoked` line refuses a key, a host certificate's
  key or an authority, with no question, even for a key trusted before.
  `known_hosts` may start with a byte-order mark.
- **Hardware security keys** (`ed25519-sk`, `ecdsa-sk`) work through the SSH
  agent: add the key to the agent and touch it when asked [26]. The app
  cannot read a `*_sk` key file itself.
- **Agent forwarding** [26]: set `agent_forwarding: true` on a host or
  folder, and a terminal session to it asks, in its pane before it logs in,
  whether to let the device use your SSH agent: **Connect without
  forwarding** (the default), **Forward for this session**, or **Always
  forward to this host**. The workspace only asks; the answer is yours, on
  this computer. "Always" is kept in `agent_forwarding.json` in the app's
  data folder, never in the workspace, and covers that workspace, host,
  address and port only. The header shows **Agent forwarded** while it is on.
  The agent goes to the device only, never to a jump host, and never in
  jobs, file connections, back up on login, script tunnels or quick
  connections.
- **A password after a key** [26]: a server that wants both
  (`AuthenticationMethods publickey,password`) is logged in to with the
  profile's key or agent key, and the pane then asks for the password.
- **Telnet through a jump host** [26]: a telnet host with a jump host goes
  through the jump host's SSH connection, so only the last leg is in the
  clear (the **Unencrypted** marker stays). Jobs and scripts do not reach such
  hosts yet.
- **Import from SSH config…** reads an OpenSSH client config (`~/.ssh/config`
  by default) and previews the hosts it would create [26]. `HostName`,
  `Port` and a `ProxyJump` to another host of the same file are kept;
  `User`, `IdentityFile`, `Match`, `Include`, several hops and
  `ProxyCommand` are not, and the preview lists each.
- **Devices that offer only algorithms the app will not implement** [27]:
  when a session fails for that reason, its message has **Open with the
  system ssh (insecure)**, which opens a tab running the computer's own
  `ssh` with the outdated algorithms allowed and an **Insecure** marker in
  the header. It is not an enodix SSH session: no host key check against the
  app's list, no session log, no jump hosts, and you type the password in
  the terminal. What it reaches depends on the client, because a current
  OpenSSH has dropped some of these. With the two clients tried (OpenSSH for
  Windows 9.5, and OpenSSH 10.6 from Git for Windows), both reached CBC and
  3DES ciphers, SHA-1 and MD5 MACs, the SHA-1 key exchanges and `ssh-rsa`,
  `ssh-dss` only with 9.5; none reached Blowfish, CAST or RC4 ciphers or a
  RIPEMD MAC. The app asks the client what it knows and passes only that. See `docs/guide/legacy-crypto.md`.
- Linux is stated as a supported platform, with what that rests on and what
  is not yet checked [25]: see `docs/guide/linux.md`.

### Changed

- App shortcuts match the key that prints the letter on your layout (on
  AZERTY the key labelled W for Ctrl+Shift+W, on Dvorak the key labelled K
  for Ctrl+K), and also the key at that place on a QWERTY keyboard. In
  0.7.1 either match ran the shortcut; now, when the two name different
  actions, the printed letter wins and one press never runs two things [24].

### Security

For anyone who opens a workspace someone else wrote:

- Port forwards listen on `127.0.0.1` or `::1` only. A workspace that names
  any other address, `*` included, has a problem on the file and opens
  nothing. While a forward is open, any program on this computer can use its
  port.
- A workspace can ask to forward your SSH agent but cannot do it: you
  approve on this computer, per session or always for that host, and an
  "always" is not stored in the workspace.
- A revoked key is refused everywhere: sessions, jobs, tunnels, the
  pre-flight check and scripts, which are never handed a revoked key to
  accept. A revoked authority does not vouch for a host.
- The system `ssh` tab accepts the weaknesses of the algorithms the device
  forces, and the app does not check its host key. Use it only for devices
  you cannot update.

## 0.7.1

A distribution release: the app is the same as 0.7.0. The Python bridge is
now on PyPI, and releases go to winget.

### New

- The Python bridge is on PyPI (`pip install "enodix==<version>"`), the
  same wheel the app ships [19]. Pin it to your app's version
  (`enodix-cli --version`); a different version warns when it runs.
- New releases go to winget (`winget install ssosa-dev-net.enodix`) once
  its first version is accepted [19].

### Fixed

- The wheel's metadata listed a classifier PyPI does not accept, so it
  could not be uploaded there [19].

## 0.7.0

Hosts are now edited in a tab of their own, with Save and Revert, and a
change reaches the host's file (and git) only when you save it. This
release also has the new enodix icon and fixes from an internal security
review.

### New

- **Edit host** (the details sheet, the palette, Ctrl+Shift+E) opens a host
  editor tab beside the terminals [10]. It follows the selected host or can
  be pinned to one. Edits collect until **Save** (Ctrl+S), which writes
  only the fields you changed, or **Revert**; the tab title counts them.
  Switching host, closing the tab, quitting and opening another workspace
  ask Save / Discard / Cancel.
- Inherited settings show where they come from ("Inherited from
  Europe/Madrid") with **Override**, and the ones a host sets itself come
  first, with "Show N inherited settings" for the rest. A port or timeout
  the app would refuse is explained under its field as you type.
- The details sheet is a short summary of the host, with its actions in
  three menus (Open, Run, More) that work from the keyboard.
- Snippets are edited in a tab: at least 82 columns, line numbers, no
  wrapping, and the variables the snippet uses beside it. Closing a snippet
  tab with unsaved changes asks first, as the host editor does [12].
- The enodix logo, as the app icon at every size [16].

### Changed

- Buttons, inputs and menus share two heights, headings and labels have a
  clearer scale, and every text colour passes 4.5:1 contrast in both
  themes.
- The current search match in a dark terminal is readable.
- **Fill in from devices** and the Nornir plugin check the host key of a
  device reached directly, not only through a tunnel, against the keys the
  app trusts [6]. Fill in from devices refuses a host whose key is not
  trusted yet; the Nornir plugin warns about it.

### Fixed

- The Save / Discard / Cancel question for unsaved host edits stayed on
  screen after any answer [12].
- Snippet text no longer touches the line numbers, also when scrolled
  sideways [13, 14].

### Security

From an internal review [5]:

- A download whose name would leave the chosen folder on Windows (`..\`, a
  drive, a `\\server` path), or that Windows cannot hold, is refused.
- A platform definition with a line break in `disable_paging`,
  `privilege_command` or `show_config` is an error and is not used.
- A workspace cannot replace the `enodix` Python package that **Fill in
  from devices** runs, and the Python package never looks in the current
  folder for `enodix-cli`.
- A host name that would match other hosts in `known_hosts` (a comma, a
  wildcard) is not remembered.
- New vault master passwords need at least 8 characters; on Unix the vault
  and its folder are readable by their owner only.
- Links printed in a terminal open nothing.

## 0.6.0

The first release of enodix on GitHub, and the first with automatic
updates: installed copies (the Windows installer's) check for a newer
release and install it when you say so; the portable copy and the Linux
packages only tell you a new version is out. The installer is not
code-signed, so Windows SmartScreen may warn before it runs: choose
**More info**, then **Run anyway**. Check the download against
`SHA256SUMS.txt` below.

The app is renamed **enodix** (it was netterm): the program, the
`enodix-cli` command, the `enodix` Python package and every `ENODIX_*`
environment variable. It is installed as a new app beside netterm and
starts with an empty data folder; a vault file copied over from netterm
still opens with its master password.

Every installer and package now carries `THIRD-PARTY-NOTICES.txt` beside
the licence: each component of other people's that the program contains,
its licence and the licence text. Contributions come under the
Contributor Licence Agreement in `CONTRIBUTING.md`.

## 0.5.0

A pre-release: not code-signed, and without automatic updates (install it
over 0.4.1 by hand).

**If you run an earlier version, read "What the app connects to" below.**
Up to 0.4.1 one of the app's own internal commands could be sent in clear to
port 80 of your own computer when a window closed, where another program
on that computer could receive it; and on a Windows signed in to a
Microsoft account the window's engine connected to Microsoft's Office
servers. Both are closed in this version.

On Windows the first start moves config backups, kept job results and the
app's Python environment to `%LOCALAPPDATA%`, once (see "Windows
installer").

### New

- A device's files, in the app [95]. **Files** on an SSH host (its details
  sheet, the tree's context menu, a session's menu) opens a tab that logs
  in with the host's credential profile, through its jump hosts, on a
  connection of its own: an open terminal on the device is not slowed. A
  login that must be typed and an unknown or changed host key are asked in
  the tab. [docs/guide/files.md](docs/guide/files.md) describes it, what each platform
  needs and its limits.
  - A device with SFTP gets a browser: folders and files with size, time
    and permissions, a path box, upload (a file dialog or files dropped
    from Explorer), download into a folder you pick, rename, delete and
    new folder. It starts in the folder where files belong on the host's
    platform.
  - A device with SCP only (IOS and IOS-XE; a Junos device whose SFTP
    server is off) gets a form: send a file to a path, fetch a path. The
    app tries SFTP and falls back by itself, connects for each file and
    holds no connection in between, so the tab does not take one of an IOS
    device's few lines. A refusal is shown in the device's own words, with
    the command that turns the feature on where the app knows it. What a
    device asks at each of those logins (a one-time code, a host key
    trusted once) is asked in the tab for each file; Cancel fails that
    file alone [109].
  - Transfers show progress and speed and can be cancelled, one at a time
    per host with the rest waiting. Sizes are checked where the protocol
    allows, a cancelled or failed upload removes its partial file where it
    can and says so where it cannot, a transfer that stops moving fails
    with a reason, and an upload's MD5 and SHA-256 are shown to compare
    with the device's own verify command.
  - On a production host, uploading, deleting and renaming ask first.
    Replacing a file asks wherever the device can say the file is there;
    the SCP form says that it cannot.
- **Send file…** on a folder, a saved filter or a host sends one file to
  many devices as a job [107]: a list beforehand of the hosts it will skip
  and why, three devices at once unless changed, each device's progress,
  and a kept run with the file's name, size, MD5 and SHA-256 and what
  happened on each device. A device that already has the file (same name,
  same size) counts as done; one with another size, or one that cannot say
  (SCP only), fails unless **Overwrite** is ticked.
- Several hosts can be selected in the Hosts view and a job run on them
  [110]: Ctrl+click adds a host or takes it out, Shift+click selects the
  hosts between, as the tree shows them. The view counts them, with a
  button to clear them (Escape too), and the context menu on one of them
  offers the jobs only: Run snippet…, Run script…, Send file…, Back up
  configs and Fill in from devices, each on exactly those hosts. Such a
  job cannot be saved as a job, as before for more than one host.
- A platform definition has a seventh value, the folder where files belong
  on that platform [102]: `flash:` for IOS, `/mnt/flash` for EOS,
  `/var/tmp` for Junos, `bootflash:` for NX-OS (not verified), none for SR
  Linux and FRR. The Files tab starts there and the file job sends there.

Checked on the lab's devices through its jump host: SFTP on Nokia SR Linux
24.10.1, Arista cEOS 4.36.0.1F, FRR 10.2.1 and Juniper cJunos Evolved
25.4R1.13, SCP on Cisco IOS-XE 17.03.08 (CSR 1000v).

### Windows installer

- Config backups, kept job results and the app's Python environment
  move from `%APPDATA%` (roaming, copied at every logon in a domain) to
  `%LOCALAPPDATA%`, once, at the first start of this version [128].
  Preferences, the list of workspaces, the vault and the trusted host
  keys stay where they were. On one drive the move is a rename; across
  drives it is a checked copy that an interruption leaves whole in one
  place. If both folders already hold data, neither is touched and the
  main window says so. A Python environment on another drive is not
  copied: it keeps working and moves when it is set up again.
- Upgrading removes the Python wheel of the version it replaces, and
  uninstalling removes every wheel and then the program folder [111].
  Before, each upgrade left the old wheel behind, and the uninstaller the
  folder with it.
- A running `enodix-cli.exe` (a script using it) is closed like the app
  before an upgrade or an uninstall, asked about first when the installer
  has a window [111]. Before, an upgrade kept the old one beside the new
  app, and an uninstall left it.
- The uninstaller's data box says what it deletes ("Also delete settings,
  saved logins and the vault, config backups, kept job results, session
  logs and the Python environment") and now removes the saved logins from
  Windows Credential Manager too, with the new `enodix-cli clear-keychain`
  [111]. Workspace folders are never touched.
- The licence is installed beside the program and shown as a page of the
  installer. The installer, both programs and the Installed apps entry name
  the publisher and carry a copyright line; `enodix-cli.exe` has version
  details [111]. The installer remembers its folder under
  `HKCU\Software\Sergio Sosa\enodix`; upgrading moves it from
  `HKCU\Software\enodix`.
- The README says how to uninstall, what stays, and the installer's silent
  switches [111].

### The first run

The path a newcomer takes was walked in the built app with an empty data
folder, and what stalled it was fixed [116].

- A connection that fails says what to check next: the address, the port,
  whether the device is up, the login and where it is set, the SSH agent.
  A jump host's failure says so for the jump host.
- A folder or a file that is not there is said plainly, without the
  system's "os error 2"; so is a file chosen where a folder was meant.
  Creating a workspace over a folder with files says to open it. The
  workspace switcher says "Open an existing folder", as the welcome view
  does.
- New host and a changed address refuse an address written with its port
  (`10.0.0.1:2222`) and say where the port goes. Before, it was accepted
  and failed as a name that could not be resolved.
- A jump host named by its host name where its id belongs gets the id in
  the error. A CSV file with no row of column names is told to get one.
- The empty pane says a double click connects a host. The login prompt,
  the Credential profile setting, the Credentials view and the reports of
  the CSV and Nornir imports say how a host gets a credential profile.
- Opening a folder that holds other things and no host file (a Documents
  folder picked by mistake) asks before making it a workspace, and nothing
  is written into it until the answer is yes [131]. Before, the app wrote
  its `_workspace.yaml` there and showed every subfolder as a host folder.
  A folder with host files, a workspace's own files or nothing in it opens
  as before. `enodix-cli inventory` never wrote into such a folder and
  now warns that it is not a workspace.
- The CSV and Nornir imports check each address as New host does [131]:
  one with a space in it fails its row; in a CSV, so does one with a port
  after it, and the reason says where the port goes; a Nornir hostname
  with a port gives the host that port. New host refuses a space inside an
  address too. "Import 0 hosts" can no longer be pressed.

### SSH login banners

- The notice a device sends before the login (`banner login` on IOS,
  `/etc/issue.net` on Linux) is shown: it is the first thing in the
  terminal, before any password or code question, on every connection,
  also when the login fails, and the session log keeps it [134]. Before,
  it was dropped. A jump host's banner comes first, under a grey line
  naming the jump host. Jobs, config backups and the Files tab leave it
  out. Checked on the lab's IOS-XE and Arista cEOS devices, which now
  carry awkward banners all the time (lines ending in `#` and `>`,
  "Password:" in a sentence), over SSH and, on cEOS, telnet.

### What the app connects to

- New: [docs/trust.md](docs/trust.md) says where passwords, key
  passphrases and named secrets are kept, what is encrypted and what is
  not, how a script gets a login, every connection the app can make and
  why, and what the app does not protect against [115].
- The window's engine, Microsoft's WebView2, no longer contacts Microsoft
  on its own [115]. In every earlier release it fetched Edge's
  configuration at start (with a client id, the OS version and the install
  date), looked up `wpad` for a proxy script, asked for component updates
  and downloaded them, and ran Edge's autofill and writing suggestions on
  what is typed. The app's own code made none of these connections; they
  were found by watching every connection of the app's processes through a
  whole run of the end-to-end test, which now fails on any of them.
- **The app's own commands could reach port 80 of your computer in
  clear, in every version up to 0.4.1** [142]. The interface talks to the
  rest of the app by commands the engine is meant to hand over directly.
  A command still on its way when its window closed or reloaded was also
  sent out as an ordinary web request to port 80 of the same computer,
  with its contents. Usually nothing listens there and it was lost, but
  a program that does (a web server, and on a shared computer another
  user's program) received it. In a test run sixteen commands went that
  way, all about windows closing and sessions moving between windows,
  none with a password; which command is on its way when a window goes
  is a matter of timing. The app now addresses its pages and commands
  with `https`: what slips out goes to port 443 as the opening of an
  encrypted connection, and nothing follows unless the listener has a
  certificate Windows trusts for the app's name. The end-to-end test
  plays that other program on both ports on every run.
- On a computer where Windows is signed in to a Microsoft account, the
  engine also connected to Microsoft's Office servers a few seconds
  after the app started: its own sign-in library fetching that account's
  profile and picture. Typing did not cause it, and nothing points to
  typed text being in it, though what it carried was not read. The app
  now starts the engine with Edge's sign-in with the Windows account
  off [135]. Fourteen test runs with it off made no such connection;
  four without it made six, nine, six and nine, two of them straight
  after runs with it off. On a Windows with no Microsoft account the
  app never made the connection at all [139]. The end-to-end test now
  fails on such a connection. `docs/trust.md` has what this rests on
  and what stays unknown.
- The README said the app made no connection you did not start, and that
  session logs could be written to a folder you chose. Neither was true;
  both are corrected [115].

### Fixes

Found by deliberately hostile use of the inventory, the stored logins and
sessions [117] [118], and by a review of the 0.2.0 work against its specs
[112].

- Start in a job tab runs exactly the plan that tab shows [121]. Before,
  the app kept only the plan made last, so with two job tabs at pre-flight
  Start in one could run the other's job: on production hosts too, with no
  question asked for them. The app itself now also refuses to start a plan
  whose production hosts were not confirmed for it. A pre-flight that is
  no longer current says so and offers "Plan again".
- Multi-send: a paste or a snippet begun in a tab outside the group stays
  in that tab, even if the tab joins the group while it is asked about or
  still being sent [123]. Before, its remaining lines went to every
  member, production ones included, without the group's question.
- Multi-send: a group paste goes to the group as it is when you press
  Send. If the group changes while you are asked, in any window, the
  question closes, nothing is pasted and the window says so; a member that
  leaves or closes during a paste gets no more of it; a paste from a tab
  whose group was ended elsewhere is called off and said, no longer
  dropped silently [123].
- Multi-send: the app itself, not only the window, refuses to add a
  production session to the group without its question [123].
- A job whose `enable` is answered with a message and leaves the device
  at the same prompt (IOS's "% No password set") fails the host with the
  device's words [122]. Before, it carried on unprivileged, and a config
  backup could keep the device's error message as the configuration. A
  backup that shows nothing but an error is never kept.
- A job no longer takes text that looks like the device's prompt for the
  end of a command [136]. Before, output that ended a line in `#` or `>`
  (a table's `total#`, a description) and then paused for a third of a
  second was taken for the prompt: the job typed its next line into the
  answer and closed the session, the rest of the output was lost, the host
  still ended Done, and a config backup cut there could be kept as a
  version. A command now ends when the device comes back to the prompt it
  was typed at; a prompt that changes on purpose (enable, a configuration
  mode, a new host name) is waited for a little longer; a configuration
  ends only at the prompt it was asked at.
- A job keeps at most 32 MiB of each host's output, and of a script's, and
  says where it stopped [119]. Before, a device or a script that flooded
  output was held whole in memory and in the kept run. A config backup
  whose output was cut keeps nothing.
- A job on hundreds of hosts no longer spends most of its time writing its
  kept run, and its window keeps up with it: 100 hosts at 50 at once took
  5 to 21 seconds and now take about 3 [119].
- A device that echoes the enable secret no longer shows it in a job's
  output or its kept run [119].
- Two hosts whose files differ only in their extension (`r1.yaml`,
  `r1.yml`) each keep their own output in a kept run [127].
- Fill in from devices no longer loses every host's facts on Windows when
  another program reads the facts file at the moment it is written [119].
- A job's command timeout counts from the device's last output, so a long
  configuration that is still printing after 60 seconds is waited for; a
  command whose output never stops is ended after 30 minutes [122].
- A device that asks "Password:" again right after the login fails the
  host as a login question. Before, a job typed `enable` and then the
  enable secret into it [122].
- Closing enodix while jobs run asks first and names them, then cancels
  them as Cancel does. A script job's processes and the tunnels they hold
  end with the app, also when it crashes or is killed, and so does a Python
  setup in progress. Before, a script went on working against devices
  with nothing left to stop it. The kept run says "Cancelled: the app was
  closed while the job ran." [124]
- A script job no longer leaves running what it started once it exits
  [124].
- Reconnecting a session (Enter, or Reconnect in its menu) uses the host
  as it is now: its address, port, jump host and other settings, and its
  credential profile as the Credentials view has it [130]. Correct a
  password or a port and press Enter. Before, a reconnect used what the
  first attempt had, so only connecting again from the tree picked up a
  correction. A typed login is used again unless the host has a profile
  now; a host whose profile is gone asks for the login; a host that was
  deleted, or set to another protocol, is said so and not tried. Quick
  connections reconnect as they were made.
- A telnet session over a link that went silent ends as lost within about
  three connect timeouts, as an SSH session does [133]. When the device
  has been quiet, the session asks it for a timing mark; a device that
  never answers one is left alone and never taken for dead. Before, such
  a session stayed "Connected" until it was closed by hand.
- A jump host that stops answering while a session is being opened is
  named in the failure. Before, the device was reported as not answering
  [133].
- A session whose output was held back when its window went away ends
  and lets go of the device (and of a serial port). Before, it stayed
  connected for ever [118].
- A device that hangs up during the login is no longer reported as a
  refused password: the message says the device closed the connection, or
  why the connection broke, and names the jump host when it was a jump
  host's connection that ended [118].
- Telnet: a device that negotiates options without end can no longer make
  the app's memory grow, or keep it answering the same refused option
  [118].
- Session logs and job output: a control sequence that never ends no
  longer makes memory grow [118].
- Reconnecting a session in place sends the terminal's size once the new
  connection is up. Before, a resize at that moment could reach the old
  connection, and the device kept the wrong size.
- On Linux, the AppImage found no Python: its runtime's `PYTHONHOME` and
  library paths reached the system's Python. Programs the app starts no
  longer inherit them [114].
- On Linux, a copy installed from the .deb or the .rpm is told to update
  with the package manager, not to unpack the new version over itself.
  The packages' menu entry has a category [114].
- The Hosts view says when the workspace folder cannot be reached (a
  network drive that disconnected, a folder moved or removed). Nothing can
  be saved meanwhile, and the workspace loads again by itself once the
  folder is back [132]. Before, live reload stopped for good after the
  folder was removed and made again, and nothing said so. A folder that
  comes back as another workspace is not taken for the one that was open.
- A host or folder name written in its other Unicode form (`café` with a
  combining accent, as macOS writes it) is the same name. Two such files
  side by side both load and are shown as a problem [132].
- A workspace file nested deeper than 32 levels is refused at once. Before,
  a file made that way took seconds or minutes to refuse [132].
- A live reload of a very large workspace no longer holds up the window:
  with 20 000 hosts it held the workspace for 2.1 s, now for 27 ms [132].
- Saving a host in the app no longer writes over a change made to its file
  outside the app (a pull, an editor) that the app had not loaded yet, and
  no longer brings back a host deleted outside. The edit is refused with
  the reason, and can be made again once the workspace has reloaded [117].
- Planning a job on thousands of hosts in one folder, and exporting them,
  no longer slows down with the square of their number: 20 000 hosts plan
  in under half a second, not more than four [117].
- A second copy of enodix notices when the first turns the vault on or
  off or changes its master password, and says so. Before, it went on
  saving to a keychain nobody read, or called the vault damaged [117].
- Saved logins in Windows Credential Manager: Windows loses changes, or
  hands back the value from before them, when two programs change the
  credentials at the same moment, whatever the entries are called. Copies
  of the app and `enodix-cli` now take turns at it, and every save and
  delete is read back before it is called done; a change Windows did not
  keep is an error, never a save reported done [138]. A program that is
  not enodix writing at the same moment can still undo a change a moment
  later; Windows gives no way to prevent that.
- Two copies of enodix saving to the vault at the same moment both keep
  every change: they take turns through a lock file beside the vault, and
  two turning the vault on at once make one vault [125]. Before, about
  half of such changes were lost without a word. A temporary file left by
  a write that was cut is removed at a later start [117].
- Turning the vault on checks that Windows Credential Manager is empty
  afterwards and says so if it is not. Copies a crash in the middle left
  there are taken into the vault and removed at the next unlock, and Start
  over removes them too, so no profile comes back after it [125].
- Turning the vault off names an entry too large for Credential Manager
  before anything is moved [125].
- A copy starting, or `enodix-cli` reading, while another copy writes the
  vault no longer takes the vault for missing: on Windows the file's name
  can be gone for tens of milliseconds while it is replaced. A save waits
  for a program that holds the file for a moment (an antivirus scanner)
  and no longer fails [125].
- The vault's plain contents are wiped from memory after turning on,
  after each write and after turning off, where copies were left before
  [125]. `enodix-cli` says a damaged vault is damaged before it asks for
  the master password [125].
- A host or settings file that starts with a byte order mark, as some
  Windows editors write it, loads [117].
- More names Windows reserves are refused for hosts and folders: `COM0`,
  `LPT0`, `COM¹` to `COM³`, `LPT¹` to `LPT³`, `CONIN$`, `CONOUT$` [117].
- `enodix-cli` accepts `--` before values that start with `-` (a named
  secret called `-ro`, a folder `-old`), and `--option=<value>` [127].
- `enodix-cli clear-keychain` removes only with `--yes`; without it, it
  says what it would remove and removes nothing. The uninstaller passes it
  [127].
- Where nobody can type the vault's master password (a scheduled task
  while nobody is logged on), `enodix-cli` says so at once. Before, it
  waited for ever [127].
- Python: a telnet host behind a jump host is marked `behind_jump_host`
  and gets a `tunnel_error`, as the README said. The package warns once
  (`enodix.VersionWarning`) when the binary is another version [127].
- On Linux, a script asks the credential agent only through a socket that
  is this user's and closed to others [127]. The .deb, the .rpm and the
  AppImage carry the licence [127].
- The Python setup's confirmation says that pip also installs what each
  package needs, unlisted and unpinned. The README says how to install on
  a computer with neither WebView2 nor internet. The note on back up on
  login mentions the second login a device that refuses a second channel
  gets [127].
- A saved job no longer keeps the answer to a variable whose name looks
  like a secret (`{{enable_password}}`, by the rule the imports use): it
  is asked at each run, and the save form says so [126]. Before, a
  password typed as an answer went into `_jobs.yaml`, which is shared
  through git. Such an answer already in the file is never used or shown;
  the saved job names it so it can be removed from the file by hand (the
  app cannot remove it from the git history).
- `enodix-cli.exe` starts on a Windows that has no Visual C++ runtime
  (a freshly installed Windows) [139]. Before, it did not start there at
  all, in 0.4.1 too: script jobs, the Python package and the
  uninstaller's removal of saved logins failed on such a computer. Found
  by running the installer check in Windows Sandbox.
- A file job no longer sends a file that changed after pre-flight [137]:
  the host is sent nothing and says the file changed. A file that changes
  while it is being sent fails the host, and what was sent stays on the
  device. Before, each host got whatever the file was at that moment and
  the run reported the planned size.
- Cancelling a file job, or closing the app, while a device has stopped
  answering ends in about 2 s [137]. Before, it waited for the device up
  to the connect timeout and more. The host then says a partial file may
  remain on the device.
- The Jobs view lists thousands of kept runs several times faster (5,000
  runs: 0.83 s before, 0.15 s now, 0.085 s when listed again) [137].
- In split panes, keys typed just after moving to another pane could
  reach the previous pane's device [141]. Clicking a terminal in one
  pane and then one in another within a moment, or a tab and then
  another pane's terminal, let the first answer from the core hand the
  keyboard back. It needed a busy computer to show. A focus the window
  gives a moment later now never takes the keys from where they have
  gone since.
- Linux: a serial port without modem control lines (a pseudo terminal,
  some adapters) opens; before, raising RTS failed the whole open
  [58]. A file manager or browser opened from the AppImage no longer
  gets the AppImage's environment, which made it load the bundle's
  libraries [58]. The AppImage starts dark on a desktop whose dark look
  is a style, such as XFCE's Adwaita-dark; switching the style while it
  runs needs a restart there [143].
- A connection that times out says where it stopped [140]: no TCP
  connection to the address and port (and through which jump host), no
  SSH identification line, the key exchange not finished, no answer to
  the login, to the channel request or to the SFTP request, or no shell.
  A jump host's failure names the jump host and its stage. Before, each
  of these read "the device did not answer within N s". Jobs and the
  Files tab show the same words.
- The window's Minimize, Maximize and Close stay inside a narrow
  window [120]. Before, with the side view open and the window narrow,
  they ran past its edge. The side view and the other panes give way
  first now.
- A session window that stops answering for 10 s is named in the main
  window, which offers to bring its sessions back (still connected,
  without their earlier output) or to wait [120]. Before, the sessions
  were stuck in it. If the web engine ends as a whole, the app ends too;
  before, it stayed open with blank windows that could not be closed.
- Two hosts whose files differ only in the extension (`r1.yaml` and
  `r1.yml`) keep a config history each [127]. Before, they shared one.
  History they already shared is left where it was and reported, since
  the versions cannot be told apart.
- A job's pre-flight names the hosts whose host key, the device's or a
  jump host's on the way, is not trusted yet, says how to trust it and
  counts them in its summary [129]. Before, such a host was only refused
  once the job ran. It looks in the known host keys and connects to
  nothing, so a key that has changed still shows only when the job runs.

## 0.4.1

A pre-release: not code-signed, and without automatic updates (install it
over 0.4.0 by hand).

### New

- Scripts reach more than a device's SSH port through the app's jump
  hosts. Name the ports when the tunnels open (the `ports` argument of
  `enodix.tunnels`, the Nornir plugin's `tunnel_ports` option, or
  `enodix-cli tunnel --port 830`) and NETCONF, eAPI, RESTCONF or any
  other TCP service of the device goes through the same jump chain and
  jump connection as the SSH port. `enodix.endpoint(host, port, tunnels)`
  and the Nornir host data's `enodix.ports` say where to connect for a
  port of a host, behind a jump host or not, so one script runs in both
  cases. ncclient and scrapli-netconf check the device's host key
  against the keys the app trusts (`enodix.host_key_options`); the app
  does not check TLS certificates (the README says what that means).
  Checked through the lab's jump host: NETCONF on cJunos Evolved's port
  830 and eAPI on cEOS's port 443.

### Fixes

- Renaming or moving a host, or a folder holding hosts, keeps what
  belongs to them [99]. Their session logs and config history move to
  the new name (a session open on the host goes on logging there), and
  the jump host settings and saved jobs that named them are changed to
  the new name, so the hosts behind a renamed bastion still connect
  through it. Only the files that named them are written, and only that
  value. History that cannot move, because an earlier host of the new
  name left its own there, stays where it was and is never mixed with it;
  a notice in the Hosts view says what stayed and where.
- The buttons of a question drawn over a terminal take the mouse again:
  the host-key question (Trust once, Trust and remember, Cancel), a
  server's login question, and the cards after a failed connection. A
  click went to the terminal underneath, so the question could only be
  answered with the keyboard.
- Clicking a side view's icon in the rail, or a pane's Split right, Split
  down, Close pane or multi-send button, leaves the keyboard with the
  terminal: typing after the click went nowhere.
- After clicking the search bar's arrows, Enter goes on finding and
  Escape closes the search; Escape works from any of the bar's controls.
- After a failed negotiation or a failed agent login, the card over the
  terminal is the only "New connection": the closed bar under its
  backdrop showed one that could not be clicked.
- A saved filter's chip, once applied, stays readable under the mouse.
- In a narrow pane at the window's top-right, the pane's buttons (new
  connection, multi-send, split right and down, close pane) fold into a
  "…" button that lists them. They were cut off under the window's
  buttons and could not be used, already at 800 px with two panes side by
  side or two tabs in one pane, in session windows too.

## 0.4.0

A pre-release: not code-signed, and without automatic updates (install it
over 0.3.0 by hand).

### Terminals in windows of their own

For troubleshooting across several monitors (spec #81, #83 to #88).

- **Open in window** on a session's menu, its tab's menu and Ctrl+Shift+N
  moves a session to a window of its own, still connected, with its
  scrollback and screen. Output arriving during the move appears once and
  in order (#84).
- A session window holds several sessions in tabs and split panes; a
  session can move into a window already open, and Dock back returns one
  or all of them to the main window (#85).
- What protects you follows the session: the production colour and mark,
  the unencrypted and legacy-crypto markers, paste confirmation, host-key
  and login questions, logging (#86).
- Multi-send spans windows: one group for the app, shown in every window
  (#87).
- Closing a session window with live sessions asks whether to dock them
  back or close them. Closing the main window now asks once when a session
  is live in any window; before, it closed without asking (#88).
- The palette (Ctrl+K) works in a session window (#88).
- A session window whose page crashes (or whose renderer is ended from
  the Task Manager) closes, and the main window takes its sessions, still
  connected, saying their earlier output was lost; a flood going on keeps
  flowing (#89).
- A new session window opens beside the window it came from on monitors
  with different display scaling too; before, from a monitor scaled more
  than the primary (a laptop screen at 150% beside an external monitor at
  100%), it could open on the other monitor. Near a monitor's edges it is
  fitted so that what is seen stays inside the screen (#90).
- Known limits: a session window whose page hangs without crashing, or
  the web engine crashing as a whole, still leaves sessions stuck until
  the app is closed; the crash handling is not yet tried on a Linux
  desktop (#58).

### Other changes

- The app draws its own window frame: the system title bar is gone, the
  tab bar drags the window and holds Minimize, Maximize and Close (#80).
  The Windows 11 snap-layouts flyout on the Maximize button is not kept.
- The details sheet's actions are one row of icons with tooltips, in place
  of a block of text buttons.
- With details open, the problems line no longer sits between the tree and
  the sheet.
- A tab bar with more tabs than fit has no scrollbar: the mouse wheel moves
  it, and the shown tab stays in sight.

## 0.3.0

A pre-release: not code-signed, and without automatic updates (install it
over 0.2.0 by hand).

### A new interface

The same features, reached differently (spec #61, #62 to #79);
[docs/guide/interface.md](docs/guide/interface.md) says where each one now is.

- A new look: one dark and one light palette, the Inter typeface for the
  interface (terminals keep your font), real icons, all shipped inside the
  app. Text meets WCAG AA contrast in both themes (#62, #79).
- An activity rail switches one side view between Hosts, Snippets, Jobs,
  Config backups and Credentials, and folds it away. The toolbar and the
  right-hand properties column are gone; host and folder details open as
  a sheet when asked for (#63 to #66, #70).
- Each terminal has one quiet header line with its markers and a menu of
  its actions, also on the tab; a status line shows the vault and the
  terminal size (#67).
- Job runs, past runs, config history, Preferences, the CSV and Nornir
  imports, platform definitions, highlight rules, the fill-in review and
  Python setup open as tabs beside the terminals, and can be split into a
  pane of their own (#68 to #73).
- Questions about one terminal (host key, login, paste confirmation, a
  snippet's variables, closing a live tab, joining multi-send) cover only
  its pane; the snippet editor is part of the Snippets view (#74, #79).
- A welcome view with recent workspaces and quick connect, and empty
  views that say what goes there (#75).
- The palette (Ctrl+K) reaches every view and action that moved (#76).
- A job run and a host's config history can open in a window of their
  own, on any monitor, and dock back (#77, #78).
- Preferences and workspace files carry over unchanged; the right panel's
  width and folding are no longer used.

## 0.2.0

A pre-release, like the ones before it: not code-signed, and without
automatic updates (install the next version over it by hand).

### Multi-send

- Type into a group of terminals at once, key by key, so tab completion and
  `?` help work. Tabs join the group one at a time or a pane at a time, and
  each member is marked (#34, #35).
- Joining a production device asks first. A paste or a snippet sent to the
  group is confirmed once, and each member gets its own host's values (#36).

### Credentials

- An optional vault: the app's own encrypted file behind a master password,
  asked once at start. Turning it on moves the profiles out of the system
  keychain, and turning it off moves them back. The password can be
  changed; a forgotten one cannot be recovered (#38, #39).
- Named secrets per workspace, for scripts and integrations (#37).
- The running app hands logins to the headless binary over a local pipe, so
  scripts never read them from disk or the environment (#49).

### Jobs and config backup

- `platform` is an inherited setting, so a folder of identical devices
  needs one assignment (#40).
- Platform definitions, editable in the app, with SR Linux, EOS, FRR, IOS,
  NX-OS and Junos built in (#41).
- Run a snippet on a folder, a saved filter or one host. A list beforehand
  shows the hosts that will be skipped and why, and production targets are
  confirmed. Nothing is asked during the run (#42, #43).
- Runs are kept: a jobs view with search, a diff between hosts or runs,
  save to a folder, delete and run again (#44).
- Config backup as a job, with a history per host and a diff between any
  two versions. A version is saved only when the config changed (#45).
- Back up on login: the config is fetched over a second channel of the same
  SSH connection each time a session opens (#46).
- Saved jobs, kept in the workspace (#53).

### Python

- `enodix-cli`, a headless binary installed beside the app: the resolved
  inventory as JSON, a host's login, a named secret (#48, #49).
- A Python package that presents a workspace as a Nornir inventory with the
  logins of its credential profiles (#50).
- Python setup in Preferences: an environment the app creates after showing
  what it will install, or your own interpreter (#51).
- Script jobs: run a `.py` file of the workspace for a folder, filter or
  host, with its output in the jobs view (#52).
- Fill in from devices: vendor, model, serial number and OS version fetched
  with NAPALM and reviewed before anything is written (#55).
- Scripts reach hosts behind jump hosts through loopback tunnels the binary
  opens with the app's own jump chains (#60).

### Linux

- The core, the headless binary and the Python bridge pass their tests on
  Linux (#56).
- .deb, .rpm and AppImage packages. On Linux the vault is the only
  credential store, and the update check only announces (#57).

### Not verified yet

- The app on a real Linux desktop: only the build and the tests under WSL
  were run.
- The NX-OS platform definition: no device image was available.
- An enable password question on a real device.
- Fill in from devices through the lab's jump host.

## 0.1.2

- The side panels can be resized and hidden.

## 0.1.1

- The workspace toolbar wraps instead of cutting off its buttons.

## 0.1.0

- The first release: SSH, telnet and serial sessions, the inventory as YAML
  files with inherited settings, credential profiles, jump hosts, host-key
  checking, legacy crypto, tabs and split panes, session logs, keyword
  highlighting, snippets, paste safety, web links, several workspaces, CSV
  and Nornir imports, and the update check.
