# Changelog

What each release added, newest first. The numbers in brackets are tickets
in the project's tracker.

## Unreleased

Entries wait as one file per pull request in `changelog.d/` and are added here
at release time.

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
