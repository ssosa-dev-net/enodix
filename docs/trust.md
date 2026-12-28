# Where enodix keeps your passwords, and what it connects to

This page is for a network engineer deciding whether to put their logins
in enodix, and for the security team that has to approve it. It says
where passwords, key passphrases and named secrets are kept, what is
encrypted and what is not, how scripts get a login, every connection the
app can make and why, and what the app does not protect you from.

Everything here was checked against the source code of the version it
ships with. The paths are those of Windows unless a Linux path is given.
`<identifier>` is the app's identifier, `dev.enodix.enodix`; `<data folder>` is
`%APPDATA%\<identifier>` and `<local folder>` is
`%LOCALAPPDATA%\<identifier>`; on Linux both are
`~/.local/share/<identifier>`. Up to 0.8.1 they were named
`dev.enodix.app`; see [The move from the former
name](#the-move-from-the-former-name).

## In short

- Logins are kept in Windows Credential Manager (on Linux, the Secret
  Service of your desktop), or, if you turn it on, in the app's own vault: one file encrypted with a key made from your master
  password. Workspace files never hold a password, only the name of a
  credential profile. A profile can also name an item of your team's secret
  manager in place of a secret: the app then runs that manager's own client
  when a login needs it, and keeps what it reads in memory only, for a short
  time (see "Secrets from a secret manager" below).
- Session logs, job results, config backups, the workspace, known host keys
  and preferences are plain files. Nothing encrypts them.
- With the update check off, the app connects only where you send it: a
  session, a Files tab, a job, a script, a Python setup you confirmed, the
  refresh of the neighbour list if you turn it on, or a syslog server that you, or your organisation's
  [policy](guide/policy.md), set for copies of the session logs.
  `enodix-cli run` and `enodix-cli backup`, one of which a schedule runs,
  connect to that server too.
  A local shell is a program the app starts as you, in a pseudo terminal:
  it can do whatever you type, and nothing it does is seen or limited by
  the app. The app gives it only the workspace folder and the headless
  binary's path (`ENODIX_WORKSPACE`, `ENODIX_CLI`) and its own data
  folder (`ENODIX_DATA_DIR`), and writes no log of it unless you ask.
  Which program that is, and with which arguments, comes from the shells
  the computer has or from your own preferences, never from a workspace;
  a program given by name is looked up on the `PATH` only, not in the
  current folder. The shell does start in the workspace folder, though,
  and some programs load files from the folder they start in by
  themselves: Python imports modules from there unless it is given `-I`
  or `-P`. With a workspace from someone else, a shell of your own that
  does so runs their code. For the Command Prompt and for a batch file the
  app turns off `cmd.exe`'s habit of looking for commands in the current
  folder first: a program that is there is started as `.\name`.
  The update check is the one connection it makes on its own; unsigned
  pre-releases and builds of your own have no release server and check
  nothing. One exception existed up to 0.4.1: if Windows is signed in to
  a Microsoft account, the window's engine, Microsoft's WebView2, now and
  then fetched that account's profile from Microsoft's Office servers a
  few seconds after the app started. It was not caused by typing, and
  nothing seen points to it carrying what you type. The app now starts
  the engine with that sign-in off, and the connection has not been seen
  since; what that rests on, and what is still open, is under "The
  window" below.
- It listens on the network only while you run its TFTP, SFTP or FTP server,
  which you start by hand for one folder, on one address, for a limited
  time, and which answers only the devices of your open sessions unless
  you say otherwise. Nothing in a workspace or a job can start one.
- A connection to a jump host stays logged in while something uses it, and 5
  minutes after unless you set another time or none. Until then, and for 12
  hours after its login at most, the app goes through that jump host again
  without its password, its code or a touch of your security key (see "Shared
  connections to jump hosts" below).
- There is no telemetry, no account, no cloud service and no crash
  reporting. Up to 0.9.0 the window's engine, Microsoft's WebView2, could
  send Microsoft a report when one of its own processes crashed; the app now
  tells it not to (see "Crash reports of the window's engine" below).
- The app cannot keep your logins from a program that runs as you: with
  the vault off it can read them from Credential Manager (or the Secret
  Service) itself, and it can drive the app's window. A program outside a
  script job that asks the app for a login gets nothing until you say yes
  in the window. The app does not protect you from malware running as you.
- A script job can type into a session you have open only after you tick
  that session for that run, in the window; see "What a script can do in
  an open session" below.

## Where logins are kept

A **credential profile** holds a username and one way to log in: a
password, a private key file with its passphrase, or the SSH agent. It can
also hold an enable secret. A **named secret** is a name and a text value
(an API token, say) that scripts can ask for. Both belong to one workspace:
the workspace's id (in its `_workspace.yaml`) keeps them apart from every
other workspace's.

The id is no secret: it is written in the workspace's files, so a copy of
the workspace, or another workspace that writes the same id, would reach
the same profiles. The first folder an id is opened from on this computer
may use its profiles; the same id opened from another folder shows a card
asking whether it may, and until you say yes its hosts ask for the login as
if no profile were stored (the profiles and named secrets are neither
used nor changed from there, and the credential agent answers nothing for
it). If that file cannot be read, no folder counts as approved. Likewise a
host's address is written in its file, so the app keeps, per workspace
and host, where its stored login last went and with what: the address and
port, the proxy, whether over TLS, the way (SSH, a telnet or serial login
answered from the profile), the profile's name and, for telnet in clear, the
jump hosts on the way. A stored password (or
the enable secret a job types) is not sent when any of these changed until
you confirm it ("r1 was 10.0.0.1 and is now 203.0.113.9", "r1 at 10.0.0.1
logged in with the profile lab and would now be sent the login of the
profile prod", "r1 was 10.0.0.1 port 992 over TLS and is now 10.0.0.1 port
992 in clear"), and a host file this computer has not seen (one a pull
added, or renamed outside the app) gets no stored password before your yes
either; see "A workspace from someone else" below. The first time a
workspace is opened here, its hosts are taken as they are: what each one
is then (where its login would go, the way, TLS, the profile it names) is
kept and compared like a place a login went to, so a host edited outside
the app before its first login asks too. The hosts the app itself adds are
kept the same way, and the ones it renames keep theirs. A host that moved
while its login sent no secret (a key, the SSH agent) went on without a
question: the first login that would send one there asks. Both are kept in
`<data folder>\login-places.json`, never in the workspace.

The workspace's YAML files hold only a profile's name
(`credential_profile: core-login`). A private key stays in its own file
where you keep it; the profile holds its path and its passphrase, never a
copy of the key.

The key file of a security key (`ed25519-sk`, `ecdsa-sk`) holds no key that
can log in by itself: the security key signs each login, once you touch it.
On Windows the app asks through the system's own Windows Security window
(`webauthn.dll`), so it never sees the PIN. On Linux it starts OpenSSH's
`ssh-sk-helper` from the system's folders, or the one that the environment
variable `SSH_SK_HELPER` names with a full path, and gives it the key
file's contents, the data to sign and the PIN if the security key needs
one. You type that PIN in the app; it is used for that login, never sent to
the device and never stored. The app asks for a signature only for a login
you opened, only once the device has accepted the key, and only with a key
made for SSH. Jobs and scripts' tunnels never ask. They can go over a
connection to a jump host that you logged in to with a touch, while it is open
(see "Shared connections to jump hosts" below).

### Windows Credential Manager (the default)

Each profile is one generic credential named
`<identifier>:<workspace id>:<profile name in lower case>`, and each
named secret one named `<identifier>.secret:<workspace id>:<secret name in
lower case>`. The credential's secret is the profile (or the secret) as
JSON, passwords included. You can see the entries under **Control Panel,
Credential Manager, Windows Credentials**.

A copy of the app with a data folder of its own (`ENODIX_DATA_DIR`) names its
entries `<identifier>.data-<id>:...` and `<identifier>.data-<id>.secret:...`
in the same way. The id is random and written in `keychain-names.json` in
that folder, which holds no login. It keeps copies from changing or removing
each other's logins; it does not keep them secret from each other, as any
program running as you can read every entry.

They are stored for your account on this computer only: they do not roam
to other computers with a roaming profile. Windows protects them with your
logon, so another Windows user cannot read them, but any program running
as you can.

Credential Manager can lose a change, or hand back the value before it,
when two programs change it at the same moment. Copies of the app and
`enodix-cli` therefore take turns at it (through a named mutex, which
holds nothing), and the app reads every save back before calling it done:
a change Credential Manager did not keep is an error, and nothing is
reported saved. Another program writing Credential Manager at the same
moment can still undo a change a moment later, and the app cannot see
or prevent that.

### The Secret Service on Linux

On Linux the keychain is the **Secret Service** of your desktop session
(GNOME Keyring, or KWallet through its Secret Service interface), reached
over the session's D-Bus. Each profile and each named secret is one item in
your default keyring (normally the login keyring, unlocked when you log
in), with the same name as on Windows in its `username` attribute, the part
before the first `:` (`<identifier>` or `<identifier>.secret`) in its
`service` attribute, `application` set to `enodix-core`, and the same JSON as
its secret. Seahorse ("Passwords and Keys") lists them. An item another
program wrote with the same `service` and `username` but its own
`application` is never read, changed or removed; an item written by an
earlier version, without `application`, is read and gets it at its next
write. The keyring protects them with your login password
on the disk; while it is unlocked, any program running as you in the
session can ask it for them, as on Windows.

The app starts looking for the Secret Service at start, beside the window
(which never waits for it), and waits at most 5 seconds for an answer the
first time credentials are needed. If none answers (a headless or SSH session, WSL,
a desktop without a keyring) or it has no default keyring to write to, the
app has no keychain for now: the Logins view says so and why, and the
vault is the only store. It looks again when you open the Logins view,
and when credentials are next needed (at most every 30 seconds), so a
keyring that starts after the app, or starts again while it runs, is used
without a restart. `enodix-cli` looks for it the same way, so
run over SSH it may find no keychain where the app, on the desktop, has
one: it then says so instead of reading nothing silently.

Nothing the app does asks the desktop for the keyring's password. While
the default keyring is locked, every read and write of a profile or a
secret is refused with "the keyring is locked: unlock it in your desktop":
unlock it there (Seahorse, or log in again) and try again. Nothing is
written meanwhile. Every call to the Secret Service is bounded (15 seconds
at most), and the Logins view makes them away from the window, so a
Secret Service that hangs never freezes it.

`enodix-cli clear-keychain --yes` removes every entry named `<identifier>:*`
or `<identifier>.secret:*` (on Linux, every item of those services that the
app wrote), and
those of the former names, `dev.enodix.app`
(up to 0.8.1) and the `dev.enodix` of test builds that were never
released, named the same way; the uninstaller runs it when you tick its
data box. The entries of a data folder of its own stay: with
`ENODIX_DATA_DIR` set to that folder the command removes those, and only
those, or nothing if the folder has none. It looks again after removing, and fails if an entry is still
there after a few seconds of trying. Without `--yes` it only says how many
entries it would remove, and removes nothing.

### The move from the former name

Up to 0.8.1 the app's identifier was `dev.enodix.app`, and its data
folders and Credential Manager entries were named after it. The first
start of a later version moves them to `<identifier>`, before anything
reads them and before the window opens (and the same from `dev.enodix`, a
name only test builds of that change used):

1. Each saved login is written under the new name and read back; the old
   entries stay for now.
2. Each file and folder of the two data folders (the vault, known host
   keys, preferences, the workspace list, logs, job results, config
   backups, the Python environment) is renamed into the new folder beside
   it. A rename is done whole or not at all; nothing is copied, so the
   vault and keys never exist twice on disk.
3. Once the old folders hold nothing, the old Credential Manager entries
   whose copy reads the same are deleted, and each old folder is replaced
   by a short text file of the same name that says where the data went.
   An older version started afterwards cannot make its folder there, so
   it does not begin again with no logins and no trusted host keys.

A marker file in the new local folder says how far a move has got: a
start that is cut short (a crash, a power cut) is taken up by the next one
from there. A move that fails before step 3 (a file held open by another
program) is put back, the app uses the old name for that start and says
so, and the next start tries again. Once every file has moved, a start only
goes forward: it never puts anything back and never goes back to the old
name, so the saved logins and the data stay together.

Nothing is ever written over. Every rename fails rather than replace a
file or folder that is there; a name found under both names (an older
version run on the old folders during the move) is kept in both, the app
says so, and which one to keep is yours. If the new folders already hold
data, nothing is moved: the app uses them and names the old folders, never
merging them. If both former names hold data, `dev.enodix.app`'s is moved
and the other is left as it is and reported.

A data folder that is itself a link (a junction or a symbolic link: data
kept on another drive) is not moved: the app goes on using it where it
is, and says how to move it by hand. A link inside a data folder is moved
as a link; what it points to is never touched.

While an older version runs, nothing moves: on Windows it holds a lock in
its folder, on Linux its credential agent answers on the socket in its
folder. The old folders' locks are held until the notes are in place, so
an older version started during the move waits, then meets the note. A
login under the old name that the app cannot read as its own, or whose new
name already holds something else, is left where it is and named in a
notice. On Linux the folder's permissions (0700) and the vault's (0600)
are kept: a rename does not change them. `enodix-cli` never moves
anything: until the app has moved the data, it reads it under the old
name.

### The vault (if you turn it on)

**Settings, Vault** turns the vault on. The app then moves every
profile and secret of its own (not those of a copy with another data folder,
unless you ask for the installed app's in the form) out of Credential Manager
into one file,
`<data folder>\credentials.vault`, and deletes them from Credential
Manager once the file has been read back and compared; then it lists
Credential Manager again, and if anything is still there it puts back what
it removed, says so and does not turn the vault on. If it cannot put them
back, the vault stays on with everything in it, the app says that some
entries are still in Credential Manager too, and the next unlock deletes
those. If the app stops between writing the file and deleting the entries
(a crash, a power cut), the copies left in Credential Manager are deleted
the next time you unlock the vault. If turning it on fails, everything is as
it was, at the next start too.
Where an [administrator's policy](guide/policy.md#the-vault) requires the vault,
the logins in Credential Manager are not used while it is off, only listed. The
policy never sees or sets a master password.
While that file exists the vault is the only store; turning the vault off
moves everything back (an entry too large for Credential Manager, which
holds 2,560 bytes per entry, is named before anything is moved).

**A vault file that comes back** (a backup you restored, a synced folder)
can meet logins in Credential Manager that you changed after you had turned
the vault off. At the unlock the app moves into the vault what only
Credential Manager has, and deletes there what is the same in both. A login
that both have **with different values** stays in both, as the app cannot
tell which is the newer one: it asks you, in a card and in Settings,
Vault, naming the login, its workspace, both usernames and in what they
differ (never a password). Until you choose, neither is given to anything (a
session, a job, a script, `enodix-cli`), changing or deleting that login is
refused, and so is turning the vault off, each saying why. The one you keep
stays in the vault; only once the vault's file has it is the other deleted. The
one case in which the app does not ask is a turning on that was cut short, which
its record (below) says: what Credential Manager still holds then of what was
moved is the older copy, also of a login you deleted or renamed since.

If Credential Manager (on Linux, the keyring) **cannot be read** when such a
vault is unlocked, the app does not know whether it has newer logins. No login of
the vault is used then, the app says so in the same card, and it tries again when
a login is needed (at most every 30 seconds) or when you press **Look again**.
**Use the vault's** uses them as they are; nothing is deleted, and what differs is
asked about once it can be read. A vault that has been on on this computer all
the while has the newest logins, and needs no Credential Manager. On a system
without a keychain nothing can be compared, so the vault's logins are used; a
keyring that starts later is compared before the next login, and if it cannot be
read then, the vault's logins are not used from there on either.

The app keeps a small record of the vault, `<local folder>\vault-record`,
apart from the vault, which roams with your settings. It holds whether the
vault is on, the vault's id (random, made when it was turned on, and kept
inside the sealed file too), how many times it has been saved, while the
vault is being turned on that it is, and whether it is still to be compared
with Credential Manager. That
count is kept inside the sealed file and goes up at every save, on any
computer the vault roams to; the record keeps the count this computer last
saw. When the vault is turned off the record goes first and the file second, so
that an app stopped in between never takes the vault for a missing one. Nothing else: no password, nothing derived from one, nothing of
what the vault holds. With it the app notices two things a file alone
could not tell:

- **The vault file is gone** while the vault is on. The app does not use
  Credential Manager in its place without a word: it says the file is
  missing, and offers to look again once it is back, or to turn the vault
  off (logins are saved in Credential Manager from then on). The rest of
  the app works meanwhile. `enodix-cli` refuses then too, with the reason.
  Turning the vault off on another computer that shares your roaming
  settings deletes the file too, so this computer then says it is missing:
  if that is what happened, **Turn the vault off** here as well.
- **The vault file is older** than the one this computer last saw (a
  backup put back, a sync that rolled it back). It opens as it is, as
  restoring a backup is yours to do, and the app says so after the unlock:
  changes saved here since are not in it. **Use this file as it is**, or
  saving a change to it, takes it as the current one.

A file saved on another computer since (a roaming profile) is newer, not
older, and says nothing; so does a missing record (another computer, the
first start after an upgrade), an unreadable one or one of another vault.

**Only vault files written by this version or a later one are noticed when
put back older.** A vault file written by an earlier version (0.8.1 and
before) has no id inside, so it reads as another vault: put back, it opens
without a word, and its next save starts a new record. Every backup made
before you upgraded is of that kind; backups made from this version on are
covered. The app cannot tell such a file from one written meanwhile by an
older version on another computer that shares your roaming settings, so it
does not warn about either.

The record catches a vault file of this version put back, and any vault
file deleted while the vault is on; not someone who can write both folders
(your own programs can), nor a record removed too. **On Linux** the vault and its record are in the same
folder, so restoring the whole folder from a backup restores both, and an
older vault is not noticed.

Beside the vault is `credentials.vault.lock`, an empty file: copies of the
app take turns through it when they save a profile or secret, so that two
copies saving at the same moment both keep their changes. It holds
nothing, and is made the first time something is saved, with the vault on
or off.

**Several copies of the app on one vault** (two windows started apart, two
computers on one roaming folder) use what was saved last. A copy with the
vault unlocked looks at the file before it uses a login, and reads it again
when another copy saved it; a change of a profile starts from the profile as
the file has it, so changing only its username never brings an old password
back. When another copy changes the master password, this one locks; when it
turns the vault off, this one uses the keychain too. While the file is
older than what the copy read before (a backup put back under a running app),
or was written by version 0.8.1 or before, the copy goes on with what it read
and refuses to save, saying so: lock the
vault and unlock it to go on with the older file. Once that file was taken as the
current one in one copy, the others on this computer follow it at its next save.
While the file cannot be reached (a drive that is gone), a copy goes on with what
it read as well, and saves nothing. Locking the vault never waits for a login
being read: the key and what was read are wiped at once, also while the file is on
a share that does not answer.

- **Key:** derived from the master password with Argon2id (version 1.3),
  64 MiB of memory, 3 passes, 4 lanes, a 32-byte key, and a random 32-byte
  salt per file. The parameters are written in the file, so a later
  version can raise them; a file asking for more than 1 GiB, more than 10
  passes or more than 8 lanes is refused as damaged before any work, and so
  is a file larger than 32 MiB, before it is read. So an altered or
  replaced file cannot make an unlock take more than seconds, or most of
  the memory. The app never writes a larger vault either: a change that
  would make it larger is refused, saying which secret is the largest, and
  the vault stays as it was. 32 MiB is far above what most vaults hold
  (kilobytes); it is some 6,000 profiles or secrets of the largest size
  Credential Manager takes (2,560 bytes each, about 5.5 KB once sealed). A new master password needs at
  least 8 characters.
- **Encryption:** XChaCha20-Poly1305 with a new random 24-byte nonce each
  time the file is written. The file's header (format, version, key
  parameters and salt) is bound to the encrypted body, so it cannot be
  changed without the body failing to open. A small sealed check tells a
  wrong password from a damaged file; a SHA-256 checksum covers the whole
  file.
- **What is in the clear in the file:** the format, its version, the key
  parameters and the salt. The names of profiles and secrets, the
  usernames and the workspaces they belong to are inside the encrypted
  body.
- **The master password** is not written anywhere. If you forget it, the
  vault cannot be opened: there is no recovery. **Start over** on the
  unlock screen deletes the file, and with it the copies of its profiles and
  secrets that a turning on cut short left in Credential Manager. What
  Credential Manager has of its own (the file came back after you had turned
  the vault off) stays, and is used from then on.
- **While unlocked:** you type the master password at start. From then
  until the vault is locked again or the app is closed, the key and the
  opened profiles and secrets stay in the app's memory.
- **Locking it again:** **Lock** in the status line (or "Lock the vault"
  in the palette) locks it at once, and Settings, Vault can lock it
  after a number of minutes without input (off as it starts; input is a
  key, a click or a wheel turn in any of the app's windows, reported no
  more than every 30 seconds and never with what it was; a window opening
  is not input). The minutes are counted on the monotonic clock and on the
  wall clock, and either one past the wait locks, so time the computer
  spent asleep counts. It also locks when the computer locks or goes to
  sleep (**Lock when the computer locks or sleeps**, on as it starts:
  locking costs only typing the master password again, and a locked or
  sleeping computer is one you have walked away from). An unlock still
  running when the vault is locked is refused, so it stays locked. Locking wipes the key and every profile and secret
  read from the vault from memory (overwritten, not only let go), forgets
  the key passphrases you let the app remember until it closes, and drops
  the copies of passwords the app keeps to log in again later: those
  sessions keep for their reconnects (telnet and serial login answers
  and the backup on login included), those of the job pre-flights on
  screen (starting one says the vault was locked, and it is planned
  again), those of Files tabs on devices with SCP only (the tab says
  the vault is locked and offers **Unlock**), and those you typed in a
  Files or Port forwards tab. From then on the credential
  agent answers that the vault is locked. Open sessions and open SFTP
  Files tabs stay connected: their devices are not logged out. A
  reconnect that needs a stored login (the host's profile, or a jump
  host's) asks for the master password first; one whose password you
  typed asks for it again, and so do a Files tab and a Port forwards tab; a
  quick connection asks for its password again. **Unlock** in the status line types the master password again.
  A session, job plan or Files tab whose login was being read when the
  lock came is refused rather than kept, and a backup on login waiting
  for your answer does not run: it says the vault is locked. A session
  or a Files tab waiting for you (its host-key card, a key passphrase, a
  login question) with a stored login to send afterwards ends at the
  lock, saying the vault was locked: answering the card afterwards sends
  nothing. A telnet or serial session that answers the device's login
  questions answers none after a lock. A key
  passphrase you give after the lock, or while the vault stays locked,
  opens the key for that login only and is not remembered, whatever you
  chose. Remembered key passphrases are also forgotten when the vault is
  off: when the computer locks or sleeps (with the option on) and after
  the idle minutes. The record of a started job,
  kept to show it until its tab closes, never holds its logins. A job
  running when the vault is locked keeps going on the hosts it has
  connected to; the logins of its hosts still waiting their turn (passwords,
  key passphrases, enable secrets, telnet and serial login answers) are
  wiped, and those hosts fail without connecting, saying the vault was
  locked: run the job again once it is unlocked. The logins the app keeps
  for the tunnels of a running script (jump hosts' and a proxy's) are wiped
  too: the tunnels go on over what is connected, and once that is lost their
  next connection fails, saying the vault was locked.
- **Copies wiped as they are let go:** every copy of a profile, a
  secret or a login the app makes in memory (each lookup's, the
  Logins view's list, a session's target, a jump host's) is
  overwritten when it is dropped, not only let go; a lookup that needs
  only a profile's name, username or key file copies no password (with
  the keychain the entry is read whole, and that copy is wiped). A telnet
  or serial session's login answers are wiped once its login watch ends
  (30 seconds at most after it connects, or at a lock), not kept for the
  connection.
- **What locking does not reach:**
  - A connection that is open holds the login it logged in with until it
    ends; that copy is wiped then. Some copies cannot be wiped by the app:
    what the SSH library (russh) keeps of a password while it sends it and
    of a decrypted private key once it is loaded, the operating system's
    and the keychain's own buffers, and the text the interface had while
    you typed it (a JavaScript string) and passed it to the app, a master
    password included. These are let go, not overwritten.
  - A job running when the vault is locked finishes the hosts it has
    already connected to. Such a host keeps its own copy of its login
    (an enable secret it has still to type included) until it finishes;
    that copy is wiped then.
  - A [shared connection to a jump host](#shared-connections-to-jump-hosts)
    that something uses stays open until its last session or job ends. No
    new session or job goes over it, but a job that was running goes on
    over it to the rest of its hosts, and so do its script's tunnels: any
    program that connects to their ports still reaches those devices.
  - `enodix-cli tunnel` started outside a script job (or in one, when it
    says on standard error that the app could not open the tunnels) logs in
    in its own process: a chain opened before the lock keeps the logins it
    read from the credential agent until it ends. Only new requests are
    refused.
  - Locking with the computer needs the system to say so. Windows tells the
    app when your session locks, when its console or remote desktop
    connection is taken away (switching user, a remote session
    disconnected), and before it suspends or hibernates. On Linux the app
    listens to logind (systemd): GNOME, KDE and most desktops lock the
    screen themselves and tell logind through the session's `LockedHint`,
    which the app follows; `loginctl lock-session` and lockers that go
    through logind send its `Lock` signal, also followed; sleep is
    `PrepareForSleep`. A desktop without logind, or a screen locker that
    tells it nothing, locks nothing. When the app cannot listen (no system
    bus or logind yet as it starts, a sandbox, a container, no logind
    session: then only sleep is heard), Settings, Vault says so
    beside **Lock when the computer locks or sleeps**, and offers the lock
    after minutes without input instead; the app tries again every few
    seconds, from the start and whenever the system bus restarts. On macOS
    the app does not lock with the computer, and says so there.
  - The vault locks when the session locks, not when the screen saver
    starts or the screen goes dark: if your system shows a screen saver
    first and locks only some minutes later (or never), the vault waits
    for the lock. The lock after minutes without input is the one that does
    not depend on the system.
  - Sleep is not held back for the lock. On Windows the app locks while
    Windows waits for it before suspending. On Linux the app takes no delay
    inhibitor from logind, so the computer may already be asleep when the
    lock runs, which then happens at once on waking, before anyone can use
    the app. Usually the screen locked first and the vault with it.
  - A computer that loses power, or whose suspend comes without warning,
    never says so: the vault is not locked first. The memory it was in is
    gone with the power, but not from a hibernation file (Windows, Linux)
    written without the app being told.
  - Right after you log in, Windows can refuse the session's notifications
    for a moment (an app started with the login comes before the service
    that sends them): the app asks again every 2 seconds for 2 minutes,
    then every 30 seconds for as long as it is refused, and hears sleep
    meanwhile. Until it is heard, Settings, Vault says so beside the
    option.
- The file roams with a roaming Windows profile, as the rest of the data
  folder does (it is in `%APPDATA%`). It is encrypted, so that is a copy of
  the encrypted file, not of the passwords.

### Linux

Without the vault, profiles and secrets go into the Secret Service (above).
Where there is none, the vault is the only store, so it must be turned on
before any profile can be saved. The vault and its lock file are made
readable by you alone (mode 0600). Linux is a supported platform; see
`docs/guide/linux.md` for what that rests on.

### Secrets from a secret manager

A profile's password, key passphrase or enable secret can be a **reference**
to an item of 1Password, Bitwarden, HashiCorp Vault or `pass`. The profile,
in the keychain or the vault as above, then holds the reference (the
manager, the item, the field), and no secret.

**What is run.** The manager's own command line client, started directly
with a fixed list of arguments, never through a shell:

| Manager         | What is run                                                                      | Taken from the documentation of     |
| --------------- | -------------------------------------------------------------------------------- | ----------------------------------- |
| 1Password       | `op read --no-newline [--account=<account>] <reference>`                         | 1Password CLI 2, December 2026      |
| Bitwarden       | `bw get item <item> --nointeraction --raw`                                        | Bitwarden CLI 2026.11.2             |
| HashiCorp Vault | `vault kv get -field=<field> <path>`                                             | Vault 2.2.3                         |
| `pass`          | `pass show <entry>`                                                              | `pass` 1.7.4                        |

These lists come from the documentation and sources of those versions. They
were tested with a stand-in program, not with the real clients.

- **Which program.** The one whose full path you set in Settings, Secret
  managers, else the first of that name in the folders of your `PATH`. The
  section shows the full path. The current folder, a folder relative to it,
  a network folder and the workspace's own folders (its own, and the log
  folder it suggests) are never used, and on Windows only an `.exe` is. When
  a script or `enodix-cli` asks the app, that covers the folders of the job's
  or the open workspace, and those of the workspace `enodix-cli` itself
  reads. The program is not checked further: one that another program of yours
  put in your `PATH` is run as you.
- **What it is given.** Your home folder as its current folder, no input,
  and your environment (the clients find your sign-in there), less what
  leads into the workspace's folders. A client starts other programs by name
  (`pass` is a script that runs `gpg`), so the `PATH` it gets holds only
  full paths outside those folders, and a variable whose value names a place
  in them is left out (`GNUPGHOME`, `NODE_OPTIONS`, `LD_LIBRARY_PATH` and
  any other). Only these may point there, as they name data and no program:
  `PASSWORD_STORE_DIR`, `VAULT_CACERT`, `VAULT_CAPATH`, `VAULT_CLIENT_CERT`,
  `VAULT_CLIENT_KEY`, `SSL_CERT_FILE` and `SSL_CERT_DIR`. What you
  wrote in the reference is always one argument, and one that begins with a
  dash is refused, so it cannot become an option. A Bitwarden item is read
  whole, and the rest is wiped: its client looks for a name anywhere in your
  items, so the app uses what it found only if the item has that id or that
  whole name (in any letter case).
- **When.** Only when a login needs the secret: opening a session or a Files
  tab, a job's host when it connects, a script or a program that was given
  the login, a tunnel. Never at start, when a profile is saved or listed, or
  before you have confirmed a new or changed address. A session that
  reconnects by itself (`auto_reconnect`) first checks that the device
  answers, unless the secret is still held: it connects to the place the
  login would go, by the same way (jump hosts, proxy or proxy command). Over
  SSH it sends the version line that starts every SSH connection, waits for
  the device's and closes the connection before the client is run. No login
  goes to the device over it, and the device's host key is not checked on it,
  only on the connection that logs in. Over telnet it sends nothing until it
  has the secret. If the client gives it within 5 seconds, that connection is
  the one that logs in; otherwise it is closed and a new one is made. A jump
  host is logged in to first, and a proxy that asks for a login gets it, as
  on any connection.
- **How long.** 60 seconds, or 30 in a scheduled run; then the client and
  everything it started are ended, as when you click **Stop**. One client
  of a manager runs at a time.

**What the app then holds.** The secret, in memory: for a job until it ends;
otherwise for 30 seconds after it was read, or until a device refuses it over
SSH or may have (it hangs up, or you give up, during the login). An enable
secret goes when a device refuses it in a backup on login. The app does not
learn of a refusal over telnet or a serial line, nor of one met by a program
outside a job that got the secret from the app (`enodix-cli`, a script you
start yourself): there it stays for its 30 seconds. Locking the app's vault
drops it and ends the clients that are running, and so does closing the app.
It is never written to the disk or the keychain, and it is wiped from memory
when dropped, like a stored one. An open connection keeps the login it used
until it ends, as with any profile. A script that asks for the login gets the
secret itself, under the rules of [How a script gets a
login](#how-a-script-gets-a-login).

**What is shown.** The manager, the profile and what was asked for; when it
fails, the app's own words for the reason. What the client printed, on
either output, is never shown or logged. When the app cannot tell what went
wrong it gives the client's exit code and nothing else.

**What a workspace can do.** Name the profile, as before. The reference, the
manager and the program are kept on this computer, and nothing in a
workspace can set or change them. The questions about a new host, a changed
address or another folder ([Where logins are kept](#where-logins-are-kept))
are asked for these profiles exactly as for stored passwords, and the client
is not run before your yes.

**Earlier versions of the app** cannot read such a profile: with the vault
off it is missing for them, with the vault on they refuse the whole vault as
damaged and leave its file as it is.

**What the client does is its own.** It may talk to its server or to its
desktop app, keep its own session, and on Linux and macOS leave a background
process of its own. Those are not the app's, and the app does not see them.

## Files only you can read

On Linux the data folder `~/.local/share/<identifier>` (and the one
`ENODIX_DATA_DIR` names) is made yours alone (mode 0700) at every start,
before anything is written in it, and the app creates what it writes there
that may hold what a device said readable by you alone (0600) whatever
your umask: session logs and their folders, job results, config versions
and the notes beside them, `known_hosts` and its lock, the record of where
logins went and of approvals, the agent's approvals, preferences, the
list of known workspaces, saved tab layouts and the Python environment's settings. Every
folder the app makes in it is 0700. `enodix-cli` makes the data folder
yours alone too when it uses it. Session logs in a folder you chose in
Preferences are created 0600 too, in folders 0700; the folder itself is
yours and left as it is. The same holds for the logs in the folder of your
own that the app makes where your
[organisation](guide/policy.md#session-logs) says logs go. Files a device
sends through a session (XMODEM, YMODEM, ZMODEM) or uploads to a temporary
server are created 0600 too. The git repository config backups can be
committed to, in a folder you chose, follows your umask, as any repository
you make does: the app writes its files and git its own with the system's
default permissions.

An upgrade from a version that wrote these with the system's default
permissions (usually 0644 files in 0755 folders) tightens them once: at the
first start after the upgrade, beside the start, every file and folder under the data
folder loses the group's and others' access (the owner's bits stay, so a
program of the Python environment stays one), then a file `.private` in
the data folder records that it was done, so later starts do not walk a
large log tree again. Nothing is ever changed through a link: a link in the
data folder is neither changed nor followed, and what it points to is left
as it is. A file another user owns is left as it is too. A data folder that
is itself a link to another folder is not changed either; if others can
open the folder it points to, the app says so at every start.

On Windows the folders are left as they are: `%APPDATA%` and
`%LOCALAPPDATA%` are in your profile, which other users cannot read
already, and the app does not change their access lists.

## What is encrypted and what is not

Only the vault is encrypted by the app. Everything else is a plain file,
readable by anyone who can read your files:

| What                                      | Where                                                 | Encrypted                               |
| ----------------------------------------- | ----------------------------------------------------- | --------------------------------------- |
| Profiles and secrets, with the vault      | `<data folder>\credentials.vault`                     | Yes (see above)                         |
| Profiles and secrets, without the vault   | Windows Credential Manager; on Linux the Secret Service | By the system, for your account       |
| Session logs (on for every host by default) | `<local folder>\logs`, or the folder you chose in Settings or your organisation set | No |
| The record of the session logs, and of what was sent outside them: job runs, steps, confirmed pastes, scripts, approvals (names and addresses of hosts, names of logs, jobs, snippets, scripts and operators, what each approval covers, sizes, hashes, digests) | `integrity` in the log folder    | No, and not signed                      |
| Copies of the session logs and their record, if you turn them on | the folder you chose for them  | No                                      |
| Kept job results (every host's output)    | `<local folder>\jobs`                                 | No                                      |
| Config backups and their history          | `<local folder>\configs`                              | No                                      |
| The neighbour list: what each searched host told over LLDP and CDP, when, a digest of how it was reached, and why the last search failed | `<local folder>\neighbours` | No (names, addresses and ports of devices) |
| The workspace (hosts, folders, snippets, web links, jobs) | the folder you chose                  | No                                      |
| Trusted host keys                         | `<data folder>\known_hosts`                           | No (public keys)                        |
| The lock that saves of trusted keys take  | `<data folder>\known_hosts.lock`                      | No (it holds nothing)                   |
| Trusted TLS certificates (telnet over TLS) | `<data folder>\known_certificates` and its `.lock`   | No (fingerprints)                       |
| Uploads that failed their checksum, or are being checked, under their own name on a device | `<data folder>\failed_uploads` and its `.lock` | No (addresses, paths, sizes and times) |
| A system ssh tab's copy of the keys for its host | a new `enodix-ssh-*` folder in your temporary folder (on Linux in `$XDG_RUNTIME_DIR`, else `$XDG_CACHE_HOME`, else `~/.cache`), removed when the tab's session ends (one a crash left is removed by the next tab after ten minutes) | No (public keys)          |
| Where each host's login last went, what each host was when first seen, approved folders, the secrets marked as proxy logins, when each credential profile was last changed | `<data folder>\login-places.json` and its `.lock` | No (addresses, folders, secret and profile names) |
| In which way each device last accepted a stored password (the password method, keyboard-interactive or a console's login) | `<data folder>\login-methods.json` | No (addresses, ports, usernames; never the password) |
| Approvals you gave on this computer (platform definitions, backup on login, agent, X11 and port forwards, and the like), and when | `<data folder>\approvals.json`, `agent_forwarding.json`, `x11_forwarding.json`, `remote_forwards.json`, and a `.lock` beside each (it holds nothing) | No |
| The vault's record (which vault file was last seen) | `<local folder>\vault-record`            | No (it holds no secret)                 |
| Whether you were asked where logins should be kept | `<local folder>\vault-offer`          | No (it says only that)                  |
| The names of a data folder's own logins in the keychain (an id, the folder, the workspaces used in it before it got them, a hash for each computer and user whose keychain has them) | `<data folder>\keychain-names.json` and its `.lock`, only in a data folder given with `ENODIX_DATA_DIR` | No (it holds no login) |
| Saved tab layouts                         | `<data folder>\layouts.json`                          | No                                      |
| The day's record of jobs, steps and confirmed pastes ("Today") | `<local folder>\jobs\.activity`   | No (snippet names, operators, hosts, line counts and digests; not the text sent)   |
| Files opened from a device in the Files tab's editor | `<local folder>\edit`, removed at a later start | No                         |
| Files dragged out of the Files tab, on Windows, until the program they went to has them | `<local folder>\edit`; one a crash left is removed at a start once it is a day old | No |
| Your schedules, and a digest of the plan each one runs | `<local folder>\schedules` | No (host, job and folder names) |
| Port forwards of your own | `<data folder>\own_forwards.json` | No (hosts, addresses and ports) |
| The config git store, if you turn it on   | the folder you chose                                  | No (secrets masked by default)          |
| Preferences, the list of workspaces       | `<data folder>\preferences.yaml`, `state.yaml`        | No                                      |
| A preferences, workspace list or tab layouts file the app found damaged | beside the new one, as `<name>.damaged-<numbers>` | No |
| The Python environment and its choice     | `<local folder>\python`, `<data folder>\python.yaml`  | No                                      |
| Files you download from devices           | where you save them                                   | No                                      |
| The window's web view data                | `<local folder>\EBWebView`                            | No, but a crash report of the window's engine in it can hold what a terminal showed or what was being typed |

Session logs, job results and config backups hold what the devices print.
A configuration can contain secrets (SNMP communities, pre-shared keys,
password hashes), and so can anything shown in a session. The app does not
encrypt them and is not planned to: that is left to the disk's own
encryption, BitLocker on Windows or LUKS on Linux. Turn it on for the disk
these folders are on, and for the server if you log to a share. A disk's
encryption protects a computer that is off or stolen, not files from a
program or a person using your account while it runs. A password you type
at a device's prompt is not shown on screen by the device, so it is not in
the log.

The app keeps a chain of SHA-256 hashes of the session logs beside them, a
file per day, and can check the logs against it. The chain is not signed: it
shows accidents and changes by someone who left the chain alone, but whoever
can write the log folder can change a log and write a new chain that fits. It
shows more only to someone who kept the hash of its last line, or a copy
of the chain, where that person could not change it, and the lines after that
one are theirs to judge: the check names what they say of the older logs
([Checking that the logs were not changed](guide/sessions.md#checking-that-the-logs-were-not-changed)).
The same chain has the starts and ends of job runs, with the hashes of the files
kept of them, and the check compares those too
([Job runs, pastes and approvals in the record](guide/sessions.md#job-runs-pastes-and-approvals-in-the-record)).
It has the hash of each version kept in the config history as well, so the
check names one that was changed or deleted on disk.

Job results stay until you delete them. **Delete job runs after** in
Settings deletes old ones by age
([Deleting old runs](guide/jobs.md#deleting-old-runs)). It is off as it starts.

Telnet and raw TCP send everything, passwords included, in the clear. Such
a session is marked unencrypted in its header, and such a host in a job's
pre-flight, unless the host has **Telnet over TLS** on (see below).

### Telnet over TLS

A host with `telnet_tls: true` runs telnet inside TLS, as console servers
offer it (port 992 unless the host sets one). How the device is checked:

- TLS 1.2 or 1.3 only, through rustls with the same `ring` provider as the
  update check. A device that offers only TLS 1.1 or older is refused, with
  that reason. There is no setting to allow older versions.
- A certificate with an RSA key under 2048 bits is refused before you are
  asked anything, also one you trusted before: its signatures cannot be
  checked.
- The device's certificate must lead to a certificate authority this
  computer trusts (the system's store: the Windows certificate store, or on
  Linux the system's CA bundle) and be for the host's address as written in
  the workspace (a name, or an IP address the certificate lists). Through a
  jump host, TLS runs inside the SSH channel to the device, and the name
  checked is the device's, not the jump host's.
- With a **TLS CA file** (`tls_ca_file`, on a host or a folder), the
  certificate is checked against the authorities in that file instead of
  the system's. Whoever writes that file could stand in the middle of the
  session and read it, the telnet password sent included, so the workspace
  alone never decides it: the first time a CA file is used, a card shows
  its full path, the SHA-256 of its contents, and the subject and
  fingerprint of each authority in it, before anything is connected.
  **Approve and remember** keeps the approval of that path with those
  contents in `approvals.json`, like the workspace's other risky settings.
  It counts for every host that names the file, also one that starts to
  later, and the card says so;
  **Use once** uses it for this session; **Cancel** does not connect. When
  the file changes (a `git pull`), you are asked again. A job never
  approves a CA file; connect once in a terminal first.
- A CA file on a network share (`\\server\share\...`, `//server/...`, a
  `\\?\` or `\\.\` path, or on Windows a drive letter mapped to a share) is
  refused before it is opened: opening it would sign in to that server with
  your account and hand it a hash of your password, as with serial port
  names. A relative path is read from the workspace's folder and must stay
  in it: `..`, a drive or a root, or a symbolic link or junction on the way
  is refused. A full path names a file on this computer, approved the same
  way; a link on it that leads to a network share is refused too. Only a
  plain file of at most 4 MB is read.
- A certificate you trusted for the host before always wins over a CA
  file: another certificate is refused as changed (below), even if an
  approved authority signed it.
- A certificate that leads to no trusted authority (a self-signed one, or
  one from a private authority you did not name) is shown to you before
  anything is sent: the card names the host and port, says why it is not
  trusted (and if it expired), and shows its SHA-256 fingerprint, which you
  check against the device (`openssl x509 -fingerprint -sha256` shows the
  same form). **Trust once** connects this time; **Trust and remember**
  keeps the fingerprint for that host and port in
  `<data folder>\known_certificates`. Either way the app then connects
  again and accepts exactly the certificate you saw: nothing goes over a
  connection whose certificate was not accepted. A remembered certificate
  stands in for the authority, the name and the dates, as an SSH host key
  does.
- A remembered certificate that changes is refused, never asked about: the
  session fails with both fingerprints, and its advice says which line to
  remove from `known_certificates` once you have checked the new one. A job
  never trusts a certificate; connect once in a terminal first.
- A certificate that a trusted authority signed but that is wrong (for
  another name, expired, revoked) is refused. There is no switch to ignore
  certificate errors.
- The app can only tell that a trusted authority signed a certificate when
  the device sends the chain up to it. A certificate for another name whose
  device leaves its chain out looks like a self-signed one and reaches the
  card. That is no worse than trusting a self-signed certificate on first
  use: you are shown its fingerprint to check. In the same way, a device
  whose certificate a trusted authority vouches for is not pinned: if that
  check ever fails, the card that follows is trust on first use again, as a
  fall back, not a sign that the device is safe.
- The system's authorities are read once per run of the app. If none can be
  read, or the store is empty, the card says so: every certificate then
  reaches it, since none could be checked.
- There is no **Forget certificate** action yet: to forget one, remove the
  host's `[host]:port` line from `known_certificates` (the refusal of a
  changed certificate names it).

Revocation lists and OCSP are not checked.

On Windows `<data folder>` is in the roaming part of your profile: in a
domain with roaming profiles it is copied to the profile server, with the
vault and the trusted host keys. Since 0.5.0 job results, config backups
and the Python environment are in `<local folder>`, which stays on the
computer; the first start of 0.5.0 moves them there from `<data folder>`
(the README says how). Before 0.5.0 they roamed too, and a profile server
may still hold a copy of them.

## How a script gets a login

Scripts never need a password written in them. The Python package
`enodix` asks the headless binary `enodix-cli` (`credentials`, `secret`),
which asks the running app over its **credential agent**:

- On Windows, a named pipe `\\.\pipe\enodix-agent-<id>` (the id is made
  from the data folder's path). Only your Windows account may open it (its
  access list grants your account alone), and connections from other
  computers are refused. `enodix-cli` checks that the program serving the
  pipe runs as you before asking it anything, so a program of another user
  that took the name first gets nothing. On a computer shared with other
  users (a terminal server, a jump box), such a program can still keep
  scripts from getting logins this way, until the app is started again.
- On Linux, a socket `<data folder>/agent.sock` that only you may open
  (mode 0600), and the app checks that whoever connects is you.

The agent only answers: nothing can be listed, stored or changed through
it. If the app is not running, or its vault is still locked,
`enodix-cli` reads Credential Manager
(on Linux the Secret Service) itself, or opens the vault after asking for the master password on the
terminal (never on its command line or from the environment); with no
terminal, as in a job the app runs, a locked vault is refused.

The login travels from the app to `enodix-cli` over the pipe and from
`enodix-cli` to the script over its output pipe. It is not written to disk
and not put in the environment; the buffers that held it are wiped. Once
the script has it, it is in the script's memory (and in Nornir's host
objects, with the Nornir plugin) like any login your own code holds.

When the app runs a script as a job, it gives it these environment
variables, none of which holds a secret: `ENODIX_WORKSPACE` (the workspace
folder), `ENODIX_CLI` (where `enodix-cli` is), `ENODIX_DATA_DIR` (so
`enodix-cli` finds this app's agent), `ENODIX_JOB_TARGETS` (a temporary
file listing the job's hosts, removed when the job ends) and, for **Fill in
from devices**, `ENODIX_FACTS_FILE`, and `ENODIX_AGENT_TOKEN`, a random token the app
made for that job.

The app, not the script, decides what the agent gives out:

- A program that asks with a job's token gets only the logins of that
  job's hosts (their credential profiles and their jump hosts'), and that
  job's workspace's named secrets. The token is refused once the job has
  ended, and refused to a program that is not one of the job's processes
  (on Windows, not in the job object the app holds the script in; on Linux
  and macOS, not in the job's process group): any program running as you
  can read a process's environment, so the token alone is not enough.
- A job's process that asks without its token (a script can drop the
  variable) gets the same as with it, never more: the app recognises the
  job's processes by the job object or process group, not by the token.
- On Linux and macOS a script runs for a moment before the app knows its
  processes. Any program that asks in that moment waits until the app knows
  them, for at most 5 seconds, unless it belongs to a job that was running
  already. If they are still not known then, the request is refused, even
  with an earlier yes of yours, and you are not asked about it. On Windows
  the app knows a script's processes before they run.
- A program that asks without a token from outside every job, such as
  `enodix-cli` or a Nornir script you run from a terminal, gets nothing
  until you say yes. The app asks first, in a card at the top right of
  its window: it names the program by the file the system says it runs
  (not a name the program gives), with any invisible or direction-changing
  character in it written out (`\u{202E}`), its process number, the
  program that started it as the system reports it, and what it asks for
  of the open workspace. What started it is shown for your information
  only: on Windows a program can name any other program of yours as the
  parent of a process it starts, so the app decides nothing on it.
- What a yes covers. A yes is proven by a secret, not by who started the
  program: with the yes, the app hands the asking
  program a random approval, and whoever shows it later is answered with
  no question, for what a yes gives and no more: the workspace the yes was
  given in, while it is open. It holds until you take it back
  (**Take back** in the Logins view), the app closes, or 8 hours
  pass. The Python package keeps it in its own memory for as long as your
  script runs, and gives it to each `enodix-cli` it starts on that
  program's standard input: never in the environment, an argument or a
  file, so it shows in no process list and in no `/proc/<pid>/environ`.
  So a script is asked once. `enodix-cli` run by hand has nowhere to keep
  it, so each run asks. Any program without it is asked: a second script,
  and a program a job starts outside its job, whatever it names as its
  parent. **Refuse** answers that request only; the next one is asked
  again. A job's processes never get an approval, and one they show is not
  looked at: their job's token decides. While the card waits, the request
  waits, for at most a minute, and is then refused and the card closes.
  Opening another workspace meanwhile closes the card and refuses it too.
  With nobody to ask (the window hidden or minimised, the vault locked, or
  the app not running and `enodix-cli` alone), it is refused, never
  allowed. The program is told only that it was refused, never why. Even
  with your yes it gets only the open workspace's logins and secrets,
  never another workspace's. A flood of requests makes at most four cards
  at once (the rest are refused at once), and only a click answers one: no
  key does, and nothing on it has the focus.
- Each request from outside a job is also shown in a notice, naming the
  program and what it got, and the Logins view lists under **Asked
  by programs** what was asked lately. What was handed out stays listed
  however many requests that got nothing follow, and however often the same
  login or secret is asked for again (the same request is listed once, with
  how many times; those that got nothing are kept apart, and a connection that keeps getting nothing is
  slowed down). A job's token shown from outside its job is shown too,
  whether it was tried on a login, on [tunnels](#tunnels-for-scripts) or on
  [an open session](#what-a-script-can-do-in-an-open-session). The list also
  has the tunnels the app opened for a job's script: to which of its hosts,
  and through which jump hosts. And it has the sessions you let a job's
  script into.

A script can still start a process outside its job: on Windows by having
something else start it (WMI, the task scheduler, a service, a program
already running), on Linux and macOS with `setsid`, `setpgid`, a double
fork or a daemon, `systemd-run --user`, `at` or cron. On Linux such a
process, while the job runs, still has the job's processes among its
ancestors, and the app refuses it without asking. Otherwise it is any
program of yours outside a job: it gets nothing without your yes, and the
card names it and what the system says started it (WMI's `WmiPrvSE.exe`,
say, or whatever program it named as its parent). If you did not start
the program the card names, refuse. On Linux a process whose parent has
ended is reparented, often to `systemd --user`, and the card then names
that as what started it. A job whose processes the app could not hold together (no
job object could be made, or no process group) is the same: its token is
refused, and its processes count as programs outside a job.

Cancelling a job ends the script and every process it started that is
still in its job object (Windows) or process group (Linux and macOS). On
Linux it also ends the processes the script started that left the group,
found by their parents while the script still runs. It cannot end a
process whose parent has already ended (a daemon that double-forked), one
the system started for the script (the task scheduler, a service, WMI on
Windows), or, on macOS, one that left the group.

What the question cannot stop:

- A program running as you can read another program's memory: the app's,
  or your script's, and so the approval your script holds. This is the
  same limit as any secret a program of yours holds.
- A program running as you that replaces the `enodix-cli` your scripts
  find, or sets `ENODIX_CLI` for them, would be handed the approval by
  your next script.
- On Linux the name on the card is no proof against a program running as you:
  it can become another program once it is connected, or show a file of its
  own under a path you know. Allow only what you started yourself.
- A program running as you can drive the app's window: send it clicks, or
  press its buttons through the system's accessibility interface (UI
  Automation on Windows). It can answer its own question that way.
- With the vault off on Windows, your logins are in Credential Manager,
  and any program running as you can read them there without the app:
  Credential Manager keeps no list of which program may read an entry.
  The app's own `enodix-cli` does it when it finds no app to ask, for
  example `ENODIX_DATA_DIR=<an empty folder> enodix-cli credentials
  <workspace> <host>`, with no question. So the question is a real barrier
  only with the vault on, and unlocked only in the app. A workspace opened
  that way is still held to what the installed app keeps: the folders you
  approved and where each login went. On Linux the same
  holds for the Secret Service: while your keyring is unlocked, any
  program running as you can ask it for them.

A stored login that waits for your yes in the app (its host moved to
another address, port or way of logging in, names another profile, or this
computer has not seen its host file) is not handed to a script: it is
refused with the reason until you accept it in the app or with
`enodix-cli logins accept`. A script is handed the enable secret with the
login, so a moved host asks for that too, whether or not the app would enter
enable mode there. A script job leaves such a host out, and in a folder that
is not approved for its workspace's identifier it gets no named secret either.

A script's own connections check the device's host key against the keys
the app trusts when the Python package sets them up: through a tunnel, and
for a host reached directly too (Netmiko, scrapli, NAPALM's
Netmiko-based drivers). **Fill in from devices** sends no login to a host
whose key the app has not trusted yet, and leaves out a host whose NAPALM
driver does not check the key (`junos`, `iosxr_netconf` and `nxos` over
NX-API): it uses `ios`, `eos`, `nxos_ssh` and `iosxr` only. The Nornir plugin still connects to
such a host only when you ask for it by name (`allow_unchecked_host_keys`):
by default it gets no username, password, key or enable secret, and a
warning names it. Even a host with a trusted key gives its login only to
the plugins that check the key against the app's: Netmiko, scrapli and
NAPALM's `ios` and `nxos_ssh` drivers. `nornir_paramiko` (which accepts any
new key), NAPALM's `junos`, `iosxr`, `iosxr_netconf`, `eos` and `nxos`, and
`nornir_netconf` (your own `~/.ssh/known_hosts`) get none unless you name
them for that host, with a warning each time it loads. Connect to each host once in the app, and trust and
remember its key, before a script logs in to it.

## What a script can do in an open session

A script the app runs as a job can ask to drive sessions you have open
(`enodix.session("r1")`, `enodix-cli session`). What it can reach:

- Nothing before you answer. Its question goes to the window, names the
  job and the open sessions of its own workspace that match what it asked
  for, and ticks none: it gets only the sessions you tick, for that run.
  Nothing in a workspace, a saved job or a schedule can grant a session
  ahead of time. A no is final for the run.
- Only through the job: the app answers a process of the job's own process
  tree that shows the job's token (`ENODIX_AGENT_TOKEN`, compared in
  constant time), as it does for logins. The token is refused in any other
  process and once the job has ended; a program that is not the job learns
  only that it was refused. The token is in the job's environment, never
  on a command line or in a file.
- In a session it holds: it types as a paste of the same text would go.
  The command guard and the production question ask you first, showing the
  lines; on a production host every text it sends asks, with its Enter or
  without. Both look at the whole line the device runs, with what the
  script typed on it before without Enter, so a command split over several
  sends is still caught at its Enter, also when the device took one of the
  sends as a key (at `--More--`); a line typed in more than 256 sends asks
  whatever it says. Your paste settings apply; a line
  with a control character is refused; a session in the multi-send group
  takes nothing; it never reaches another session, nor one another run
  holds. It reads what the session shows (the text, at most 1 MiB held
  unread), without holding the session back.
- Until any of these: the script ends, the session closes or reconnects,
  you take it back from the card that lists it, you type, paste or click
  in the session (that first key only takes it back, and is not sent; nor
  is any line of that paste), you send a break there, or a snippet's
  steps start there. No line of the script's goes after that. The card
  shows the change at once; the script's next call says why.

Each grant and each text a script sends is noted in the session log and in
the activity record (the text there as a keyed digest, like the other
entries). The Logins view lists under **Asked by programs** each session
you let a script into: the program, the job, the session's host, and whether
the script has read or typed there. It is one entry for each session and run,
not one for each text. A refused request is listed with its reason. The list
never holds what a script sent, waited for or read, nor the name it asked for
when no session matches it. It keeps the last 100 sessions and the last 100
different refusals of jobs' scripts, apart from the logins and from what
programs outside a job were refused, so a busy script pushes neither out. The
list is in memory only and is gone when the app closes. What it cannot be
kept from: a program running as you can drive
the window and answer the card itself (see below), and a script you grant a
session can do there anything you could type, within the checks above.

## What a config backup runs in your git repository

With a [config git store](guide/config-backups.md#keep-a-copy-in-a-git-repository)
set in Settings, every config backup runs the system's `git` as you, and
commits when a file changed. `git` runs that repository's hooks: most of them
at the commit, a few at every backup. A hook is a program: it runs with
everything you can do. This also holds for a backup on login, and for one
started by a schedule with nobody there. The app does not show you the hooks
or ask about them. The repository's own `.git/config` can name programs for
`git` to run as well, such as a filter or a signing program.

So whoever can write to the repository's `.git` folder decides what runs as
you at the next backup. Hooks do not come with a clone or a pull: the app has
`git` use only a `.git` folder, and refuses a folder whose own files look like
one. `git` by default refuses a repository that belongs to another user. A pull can still
change what runs if you pointed `core.hooksPath` at a folder inside the
repository, or if a hook of yours runs a script or reads settings kept in it.
Otherwise, what is left is a repository of yours in a folder that others can
write to.

A folder that lies inside another repository commits into that one, and what is
committed goes wherever you push it. No workspace can choose such a folder. The
same holds for a folder that a link kept in one repository leads to. The
app tells you, and commits nothing there until you allowed that folder of that
repository on this computer
([A folder inside another repository](guide/config-backups.md#a-folder-inside-another-repository)).

**Use a repository that only you can write to**, on this computer and not in a
shared or synced folder, and share it with `git push`. The app leaves hooks on
because they are useful here: one that looks for secrets before each commit is
a good second check beside [masking](guide/config-backups.md#mask-secrets).

## The paste question

A paste with a line break asks first where the rules say so: always on a
production host (one line with its Enter too), and in a multi-send group of
two or more sessions. A paste that holds control or invisible characters
asks on every host, with them shown as marks. A line that runs a command
the command guard knows (`reload`, `write erase`) asks and is named: always
on production, elsewhere unless you turn that off. A paste the host's
encoding cannot hold is refused. The app's core plans each paste with its own record of the
host and checks every pasted line against that plan: a pasted line it did
not plan, one sent before the yes, one for another session, or one after the
session reconnected or its host was marked production, or for a multi-send
group that has changed since, is not sent. This
guards against a fault in the window. It does not guard against a program
that has taken over the window (a page running code it should not): the
window draws the question and passes on the yes, and a window can type a
paste a line at a time, which the core cannot tell from your typing. Text
sent as typed is held to what keys and input methods send (no line break
with other text, at most 1024 bytes at once).

## Every connection the app can make

| Connection                             | Who starts it                                                         | Where to                                                       |
| -------------------------------------- | --------------------------------------------------------------------- | -------------------------------------------------------------- |
| The update check                       | The app at start, if **Check for a new version at start** is on; you, with **Check now** | The release server's `latest.json`  |
| Installing an update                   | You, with **Install and restart**                                     | The release server                                             |
| An SSH, telnet or raw TCP session (telnet over TLS too) | You                                                  | The host's address and port                                    |
| A jump host                            | You, by opening a session through it, or with **Log in to … now** in a job's list; kept and [used again](#shared-connections-to-jump-hosts) | Each jump host in turn; the device through the last one        |
| A proxy (a host's `proxy` setting)     | You, by opening a session, a Files tab, a job or a tunnel to a host that sets it | The proxy, which connects onwards to the host (or its first jump host) |
| A proxy command (`proxy_command`)      | You, by opening a session, a Files tab, a job or a tunnel to a host that sets it, once you approved the command on this computer | Wherever the program you approved connects (it runs as you) |
| Back up on login                       | You, by logging in to a host that has it                              | The same device (a second channel or connection)               |
| A Port forwards tab                    | You, with **Port forwards** on a host                                 | The host over SSH, on a connection that opens no shell; its forwards as below |
| A Files tab, a file job                | You                                                                   | The host over SSH (SFTP, or SCP)                               |
| A job (snippet, config backup)         | You, with **Start**                                                   | Each host of the job                                           |
| The [neighbour list](guide/neighbours.md) | You, with **Start** on a search; the app by itself only if you turn **Refresh by itself** on (off by default), for hosts you searched yourself, reached as they were then, and never production hosts | Each host of the search |
| A saved job or backup without the window | You, with `enodix-cli run` or `backup`, or a scheduled task you set up | Each host of the job                                         |
| NetBox or Nautobot sync                | You, with `enodix-cli netbox preview` or `apply`                      | The address you give (HTTPS; plain HTTP only to this computer), with the API token from a named secret; it only reads |
| A script job, **Fill in from devices** | You, with **Start**                                                   | Whatever the script connects to (your code)                    |
| A tunnel for a script                  | A script, through `enodix-cli tunnel`                                | Listens on `127.0.0.1`; reaches the device through the jump hosts, proxy or proxy command; for a host with Legacy crypto on, [logs in to it](#tunnels-that-log-in-to-the-device) |
| A system ssh tab behind jump hosts     | You, with **Open with the system ssh**                                | Each jump host in turn; a port on `127.0.0.1` that takes one connection, to the device through the last one |
| A port forward                         | You, by approving it in the session's pane or the Port forwards tab (for the session or tab, or always) | Listens on a loopback address only (`127.0.0.1` unless it names another); reaches what the device reaches |
| Agent forwarding                       | You, with a host whose agent forwarding is on, once approved          | The device can ask your SSH agent for its list of keys and to sign, on at most 32 connections at once; nothing else, such as removing or adding a key |
| X11 forwarding                         | You, with a host whose X11 forwarding is on, once approved            | The device's programs reach the X server of this computer, over `127.0.0.1` or its local socket |
| A remote port forward (`R`)            | You, by approving it in the session's pane or the Port forwards tab (for the session or tab, or always) | The device listens; each connection it takes reaches the service the forward names, as this computer reaches it |
| The TFTP server                        | You, with **Start** in its panel                                      | Listens on the address you chose (UDP, port 69 by default), for 30 minutes unless you say otherwise, at most 2 hours; answers only the devices of open sessions reached straight, at the address connected to, and addresses you type, unless you tick **Answer any address** |
| The SFTP server                        | You, with **Start** in its panel                                      | Listens on the address you chose (TCP, port 22 by default), for 30 minutes unless you say otherwise, at most 2 hours; answers only the devices of open sessions reached straight, at the address connected to, and addresses you type, unless you tick **Answer any address**; a device logs in with the user name and password made for that start |
| The FTP server                         | You, with **Start** in its panel                                      | Listens on the address you chose (TCP, port 21 by default) and, while a device waits to make a passive transfer, on one of ports 28021 to 28036 there, for 30 minutes unless you say otherwise, at most 2 hours; answers only the devices of open sessions reached straight, at the address connected to, and addresses you type, unless you tick **Answer any address**; a device logs in with the user name and password made for that start, in clear text. For an active transfer it connects to that device's own address, a port above 1023 |
| A ping or a traceroute                 | You, with **Ping** or **Traceroute** on a host, or in the Network tools tab | The address you chose, straight from this computer (ICMP; UDP for a traceroute on a Linux that lets no program ping): small packets like those of the `ping` command, that say nothing of you or the host. A name is looked up on this computer first, also the name of a host behind a jump host or a proxy if you choose **Ping anyway** |
| The Python setup                       | You, after confirming its list                                        | The package index, only for libraries you ticked               |
| A web link, a release's page           | You, with a click                                                     | Your web browser opens it, not the app                         |
| A secret manager's client              | You, by using a profile whose secret is in one                        | Wherever that client connects (it runs as you): its own server or desktop app |
| The SSH agent                          | You, with a profile that uses it                                      | The agent on this computer (a pipe or local socket, not the network) |
| A security key                         | You, with a profile whose key file belongs to one                     | The security key plugged in to this computer, through Windows or OpenSSH's `ssh-sk-helper`, not the network |
| Copies of the session logs and of their record | The app, `enodix-cli run` and `enodix-cli backup` (a schedule too), while a **Syslog server** is set in Settings or by your organisation's policy, as the logs and the record are written; into a folder you set, as each session ends and as the record grows | That syslog server (TLS, TCP or UDP), or the folder, which can be on a file server |
| Serial                                 | You                                                                   | The serial port (`COM3`, `/dev/ttyUSB0`), not the network      |

Only the name of the first machine this computer connects to (the host,
its first jump host, or the proxy) is looked up here, through the system's
resolver, when a connection is made; a ping or a traceroute looks up the name
it goes to. A jump host looks up the next hop's
name itself, a proxy is sent the host's name to look up, and a proxy
command gets it as `%h`. A remote forward's target is looked up on this
computer once, when the forward opens, and those addresses are used for
every connection it carries.

### Copies of the session logs

Off until you set a folder or a syslog server in Settings → Session logs, or
an administrator of this computer names a server in its
[policy](guide/policy.md#the-settings) (`log_syslog`), which Settings then
shows. Neither a workspace nor a job can name one.
What goes there is what the logs hold, secrets a device shows included, and the
lines of their record. Those tell of job runs, a snippet's steps, pastes you
confirmed, what scripts sent and approvals, also for a host whose **Logging** is
off: who did what on which hosts, by name and address, with digests, and never
output, a line that was sent or a secret. `enodix-cli run` and
`enodix-cli backup` write such lines as well, to the same server and folder, and
copy into the folder every ended log of the record that is not there yet. A
schedule runs one of them, so it does both with the app closed too.

- Over `tls://` the server must show a certificate for the name you typed,
  signed by an authority this computer trusts; there is no way to accept
  another. Nothing is sent before that check.
- Over `tcp://` and `udp://` everything goes in the clear: anyone on the way
  can read and change it. Settings says so while one is set.
- The server's name is looked up through the system's resolver, and the
  connection is made straight, not through a host's proxy or jump hosts.
- The app does not log in to the server or the folder with any login it
  keeps, and has no certificate of its own to show the server. A folder on a
  file server is opened as you, by the system.

[Copies of the logs elsewhere](guide/sessions.md#copies-of-the-logs-elsewhere)
says what is copied and what can be missing.

### Proxies

A host or folder's `proxy` setting (`socks5://host:port` or
`http://host:port`) sends the first connection of every session, Files tab,
job and script tunnel through the proxy: the proxy of the first host this
computer connects to (the host itself, or its first jump host, whose own
`proxy` then counts, not the host's). Scripts and the Nornir plugin never
connect to a proxied host directly: they go through the app's tunnel,
which goes through the proxy, and a telnet or raw host behind a proxy is
refused to them. The proxy sees which host and port you reach and when, and
carries the bytes; for SSH those are encrypted end to end, and the host key
is checked as without a proxy, so a proxy cannot read or change an SSH
session unnoticed. Telnet and raw TCP through a proxy stay in the clear, as
they are without one.

The proxy's login, if it wants one, is a named secret (`proxy_login` names
it; the secret holds `username:password`), kept where your other logins are
and never in the workspace. **It crosses the network to the proxy
unencrypted**, whichever kind of proxy: SOCKS5 sends the username and
password as they are (RFC 1929), HTTP as a Basic login (base64, not
encryption). It goes only to the proxy, never to the device, and only when
the proxy asks for it: SOCKS5 sends it when the proxy chooses the username
and password method, and an HTTP proxy is first asked without it and sent a
Basic login, on a new connection, only after it answers `407` offering
Basic (a proxy asking for another kind is not sent it). We chose to
say so here and beside the setting rather than to ask before sending it
over `http://`: SOCKS5 sends it just as openly, so asking for one kind
only would suggest the other is safe, and neither offers a way to encrypt
it (an HTTPS proxy, TLS to the proxy, is not supported). Use a login that
is only for the proxy.

A workspace's writer chooses the proxy and names the secret, so:

- **Only a secret you marked as a proxy login is ever sent to a proxy.**
  You mark it in the Logins view's **Secrets** (when adding it, or
  with its **Proxy** box). Any other secret (a NetBox token, an API key
  kept for scripts) named in `proxy_login` is refused before anything
  connects, with the reason, even when its value reads as
  `username:password`: a pulled change cannot have it sent to a proxy of
  its choosing. The mark is kept on this computer (in the app's data
  folder, beside where logins went), never in the workspace; deleting the
  secret removes it, and a secret given the same name later is not marked.
  Mark a secret only if it was made to log in to a proxy. When the app is
  not running, `enodix-cli proxy-login mark` marks it after showing
  the hosts and proxies that name it and asking on the terminal (with
  nobody to ask, only with `--yes` and the secret's name). It works only
  for a workspace folder approved on this computer, and never from a
  script job.
- **A proxy login's first use at a proxy waits for your yes**, in the pane
  or in the bottom notice's "The proxy login …" group, naming the proxy.
  It is then remembered by its secret's name with that proxy: sent to
  another proxy, from whichever host names it, it waits for your yes
  again.
- **The check of a moved login covers proxies too**: a host whose stored
  password (or a telnet login answered from its profile) went there
  directly, or through another proxy, waits for your yes before it goes
  through a new one.

Nothing is sent to the proxy before that.

### Proxy commands

A host or folder's `proxy_command` names a program on this computer that
carries the first connection over its standard input and output (as
OpenSSH's `ProxyCommand`). It runs as you, with your files, your keys and
your network, so a workspace's writer who could choose it could run
anything. So:

- **It runs only once you approved it on this computer.** The first time,
  the session's pane (or the Files tab's) shows the program as the full
  path that would run, the SHA-256 of that file, each argument as it would
  run, and the setting as written, with **Cancel** focused. **Always run**
  keeps the approval in the app's data folder (`approvals.json`), never in
  the workspace, and covers the command as written for every host that
  uses it; **Run once** and **Cancel** hold for the tab only (a refusal,
  like agent forwarding's, is not asked again in that tab). The approval
  covers the resolved program, the hash of its bytes and the arguments as
  written (`%h`, `%p`, `%r` and all), and every existing file an argument
  names (a script an interpreter runs, such as `node C:\x\relay.mjs`;
  also a path glued to an option or a prefix: `-F/x/config`, `@/x/args`,
  `--config:/x`, after a `=`, `:`, `@` or `,`, or from a drive letter or
  `/` on), each with the hash of its bytes: a change to any of them
  (another file put at the same path, an edited script, a renewed CA
  file), or the same name found elsewhere on the `PATH`, asks again, and
  where nobody is asked the command is refused until you approve it again.
  The program and those files are hashed again just before it starts, and
  a command one of whose files changed meanwhile is not run. Nothing is
  started before the answer. A file the command itself writes each time
  (a log named in its arguments) therefore asks each time: name its
  folder instead. Only regular files are read (never a device or a pipe),
  and only up to 16 MiB for a file an argument names and 512 MiB for the
  program: a larger one is refused, saying so, so opening a host never
  stalls on reading it.
- **Plain ASCII only.** The program and every argument are written in
  plain ASCII: a command holding any other character (an invisible one
  such as U+200B, a bidirectional control such as U+202E that reorders the
  text around it, a no-break space, or a letter from another alphabet that
  looks like a Latin one) is refused when the workspace is read, naming the
  character by its code point. So the card shows exactly what would run.
  A program in a folder whose name is not ASCII has to be named on the
  `PATH` by its bare name, or installed elsewhere.
- **Only absolute paths.** An argument holding a relative path (text with
  a `/` or `\` that is not an absolute path, or starting with `~`, glued
  to an option or after a `=`, `:`, `@` or `,` too, such as
  `-FDocuments/ws/ssh_config` or `-F~/ws/ssh_config`) is refused, asking
  for the absolute path: the command would read it against a folder the
  app does not check. The app never opens a URL (`https://host/x`,
  `ssh://host`); a `file:` URL is refused (write the file's path). A full
  path that a program could read in a URL (`unix:///run/x.sock`, or after a
  `:` in its path) is checked as a path. Refused as well is a
  path that means another file to each program (`/proc/self/...`,
  `/dev/fd/...`, `/dev/stdin`), and one that a link leads to a network
  share. On Windows a program written without its `.exe` is checked as the
  file Windows would start.
  Words such as `user@bastion`, `%h:%p`, `[%h]:%p`, `a,b`, `proxy:1080`,
  `TCP:%h:%p` or `portNumber=%p` are not paths. Some text that is not
  meant as a path is refused too (`pod/%h`, `10.0.0.0/8`, `host:x/y`): the
  user guide gives the way around it, a script at an absolute path.
- **Never a network share or a device path.** A program or an argument
  given as `\\server\share\...`, `//server/...`, `\\?\UNC\...` or
  `\\.\...` (anywhere in an argument, glued or not) is refused from its
  text alone, approved or not, without ever being opened: on Windows,
  merely looking at a file on a share sends the server your Windows login
  (its hash), which the workspace's writer could collect. Install the
  program and its files on this computer. A workspace folder the checks
  compare against (its suggested log folder) that is on a share is
  compared as text and never looked at either, and the log settings refuse
  such a suggestion outright. On Windows, a path naming a device (`COM1`
  to `COM9`, `LPT1` to `LPT9`, `CON`, `PRN`, `AUX`, `NUL`, with or without
  an extension) is refused the same way, before anything opens it: it
  would open the device, a serial port say. A bare `NUL` argument is not a
  path and stays allowed.
- **Never a file the workspace could replace.** A program inside the
  workspace's folder, or the log folder it suggests, is refused, approved
  or not (symbolic links followed, and one inside the workspace that leads
  out of it refused too): whoever writes the workspace could
  swap it. So is an argument in which the path of one of those folders
  appears as a whole folder (glued to an option or not, either slash, any
  case on Windows; `C:\wsx` is not inside `C:\ws`), or that names a path
  inside one, whether the file or the folder exists yet or not (an
  interpreter's script, a configuration): the approved interpreter would
  run whatever the workspace puts there. So is an argument that names a
  folder in which the workspace's folder lies (`--chdir=/home/me` with the
  workspace in `/home/me/netops`). An argument that is a command line itself
  (`-o "ProxyCommand=/bin/sh /home/me/relay.sh %h"`) is checked word by word,
  by all of these rules. So is a batch file (`.bat`,
  `.cmd`, by its path or found through `PATHEXT`): Windows runs it through
  `cmd.exe`, a shell. A plain word such as `bastion` is never a path,
  whatever exists by that name, so the app and `enodix-cli` key the same
  command the same way.
- **It starts in a folder of its own.** The program starts in a new, empty
  folder that only you can write, made in the system's temporary folder and
  removed when the program has ended: never the app's current folder, which
  may be the workspace, nor your home folder, which may hold it. So
  `python -m relay`, `node relay`, a default configuration file or a library
  looked up in the current folder is never the workspace's. If the temporary
  folder is inside the workspace, the command is refused.
- **What it cannot cover.** There is a short window between the last
  check of the program and its files and the start, in which a program
  running as you could still swap them; and an interpreter that reads its
  script, or any file not named in its arguments, after it started reads
  whatever is there then. The checks keep the workspace's writer out;
  they do not protect against a program already running as you (see
  [What it does not protect against](#what-it-does-not-protect-against)).
- **Nobody is asked where nobody watches.** A job, a config backup, a
  script's tunnel and `enodix-cli` (`run`, `tunnel`) use this computer's
  **Always run** approvals: they run only a command approved so, and
  refuse any other. Agent forwarding is different: it is never used where
  nobody watches, approved or not. A quick connection never runs a proxy
  command (a quick connection's jump host with one is refused).
- **It never runs in a shell.** The app splits the setting into a program
  and its arguments itself, quotes kept whole, no escapes, and refuses
  `| & ; < > ( ) $` `` ` `` `^ !`, line breaks and control characters, a
  `%` sequence other than `%h`, `%p`, `%r` and `%%`, and a program written
  as a relative path (a drive-relative `C:relay` included: a `:` in a
  program that is not a full path is refused). The host, port and user put in for `%h`, `%p` and
  `%r` stay one argument each and must be plain ASCII from a short list
  (a host: letters, digits and `. _ : [ ] -`; a port: digits; a user:
  letters, digits and `. _ @ -`), so that nothing turns into a quote, a
  dash or a space on the way (Windows' best-fit conversion makes `＂` a
  `"` for some programs); one that does not, or that would start an
  argument with `-` (an option), is refused before anything runs. A bare
  program name is looked up on the `PATH`'s absolute folders only, never
  the current folder.
- **It sees what the app sees.** The program inherits the app's
  environment, as OpenSSH's `ProxyCommand` does: `SSH_AUTH_SOCK` (your SSH
  agent) and the rest of your environment variables included.
- **The system ssh tab never gets one.** OpenSSH runs `ProxyCommand`
  through your shell, which would undo the point above, so a host with a
  proxy command and no jump host is refused to the system ssh tab (so is
  one with a `proxy` setting and no jump host). Behind a jump host, the app
  reaches the first jump host through the command or the proxy itself
  (after the same approval) and the system ssh client only through the
  app's tunnel.
- **It ends with what it carries.** The program runs with no console
  window, and it and everything it started are ended when the session, the
  Files tab or the tunnel ends, when the connect timeout passes, or when it
  fails; it is never left running. The first 4 KiB of what it writes to
  its error output are kept for the session's error, and the rest is read
  and dropped.
- **A stored login is still checked.** A stored password that went to the
  host directly, or another way, waits for your yes before it first goes
  through a new command, as through a new proxy.

The command sees the host's address, port and (with `%r`) the username,
and carries the session's bytes: for SSH those are encrypted end to end
and the host key is checked as always, so the command cannot read or
change the session unnoticed. Telnet and raw TCP through it stay in the
clear.

### Shared connections to jump hosts

The app keeps a logged-in connection to a jump host and uses it again, on by
default, for as long as something uses it and 5 minutes after (Settings,
**Share jump host logins**, from never to 60 minutes after). Read this if your
jump host asks for a second factor.

**What it lets the app do.** While such a connection is open, and for 12 hours
after its login at most (longer only for a job that is running then), the app
can open more connections through the jump host, to any address and port the
jump host allows, **without a password, a code, a touch of your security key or
a question to you**. That is so for the sessions, Files tabs and Port forwards
you open, for the jobs you start and for the tunnels of the scripts you run. The
jump host sees one login, and its own log names one login for what may be many
devices. Each device still asks for its own login.

**What it lets others do.** Somebody at your unlocked computer can go through
the jump host without its code or your security key while the connection is
open. With sharing off they would need them for a new session, though not for
the ones you left open. Another program that runs as you cannot take the
connection over: there is no control socket or file, as OpenSSH's
`ControlMaster` has. It can, though, use a script's tunnel ports while they are
open (below).

**How long a one-time code or a touch lasts.** As long as the connection does,
and 12 hours at most, however much it is used. After that nothing new goes over
it, nor over a connection to a jump host behind it: the next session logs in
again, and is asked again. This limit cannot be changed. It does not cut
anything off: sessions already open go on until you close them, and a job that
was running then, with its script's tunnels, may still open connections to its
devices over it until it ends. A connection that logged in with an SSH
certificate takes nothing new once the certificate has ended; what is open goes
on.

**What is not kept.** Neither the password nor the code. To compare two logins
the app keeps a keyed hash made with a random key of that run of the app, in
memory only.

**What is never shared.** A jump host whose key was trusted once, a proxy
command allowed for one session, a login of another workspace or folder, and
anything that differs in address, port, username, profile, stored login,
legacy algorithms or proxy. Agent forwarding and remote forwards are refused
on such a connection, so what goes over it cannot reach what else does. If the
host key is no longer trusted, or is revoked, nothing new uses it: no session,
no host of a running job, and no new connection to a script's open tunnel.

**What ends it.** Its time (12 hours after the login at most, once nothing uses
it any more), **Close shared connections**, closing the app, and the jump host.
Locking the computer, letting it sleep, locking the vault or switching workspace
stops new use at once, also when the vault is off; sessions and jobs already on
it go on until they end, and a running job or its script's tunnels may still
open connections to that job's devices over it. Locking the computer does not
close what is open: use **Close shared connections** for that.

**Changing or deleting its profile** stops new use for running jobs and scripts
too; only what is open goes on. But a running job was started with a copy of
its logins, for jump hosts as for devices, and goes on using that copy until it
ends: its next hosts, or its script's tunnels, log in to the jump host again
with the login you changed or deleted. That connection is the job's alone and
closes with it. To stop a login from being used at once, cancel the job too, or
lock the vault, which wipes these copies.

The connections are the app's alone. A scheduled run and `enodix-cli` have
their own, for one run each.

### The update check

It is the only connection the app makes on its own. It is one HTTPS GET of
the release server's `latest.json`, with `Accept: application/json` and no
other header of the app's: no user agent, no cookie, no identifier, nothing
about you, your computer or your inventory. The server sees what any
connection shows: your public address and the time. It goes through the
system's proxy, if one is set, and the server's certificate is checked
against the system's store (on Windows its certificate store, which may
fetch the certificate's revocation status from its issuer; on Linux the
system's certificate authorities).

- It runs once at start, and only if **Check for a new version at start**
  is on (Settings; kept as `check_for_updates` in `preferences.yaml`).
  **Check now** runs it when you ask, whatever the setting.
- An administrator can decide it for everybody on a computer
  ([A policy for everybody on a computer](guide/policy.md)). Forbidden, the app
  never asks the release server, not with **Check now** either, and installs
  no update. Required, it asks once at each start and the setting is locked.
- Releases since 0.6.0 know the address of `latest.json` on the project's
  GitHub releases page
  (`https://github.com/ssosa-dev-net/enodix/releases/latest/download/latest.json`).
  Development builds and the unsigned pre-releases 0.1.0 to 0.5.0 have none
  and check nothing, unless the environment variable `ENODIX_UPDATE_ENDPOINT`
  names one (the tests use it, and so does checking a pre-release's update
  path); set when a release runs, it replaces the release's own address
  too. The app honours it only when it is an HTTPS address, or plain HTTP
  to this computer (loopback). Any other value is ignored, with a warning
  printed on standard error (which a Windows release build, having no
  console, does not show), and the release's own address is asked as if
  the variable were not set: a bad value never turns the check off. The release
  key's signature check and the version check below hold whatever address
  answers.
- Nothing is downloaded until you click **Install and restart**, and only
  an installed copy offers that. The updater then fetches `latest.json`
  again (its user agent names the updater and its version), downloads the
  installer, checks its signature against the release key and runs it. A
  release build may also carry the public half of a spare key, kept offline
  for the day the release key is lost: a release signed with that one is
  checked against it in the same way, and no other key is accepted. A
  portable copy, and every copy on Linux, only shows the release's page,
  which opens in your browser.
- The signature also names the version it was signed for (the key
  signs that too), and the updater installs only when it is the version
  `latest.json` announces. So the release server, or someone who can
  change its answer, cannot offer an older signed release as a newer one:
  a signature naming another version, or none, is refused. An installed
  copy has an updater only if its build requires that, allows no
  downgrade and turns off none of the download's checks; any other build
  only shows the release's page.

### Tunnels for scripts

`enodix-cli tunnel` (which the Python package and its Nornir plugin start
for hosts behind jump hosts, a proxy or a proxy command) listens on `127.0.0.1` only, on a port the
system picks, one per host and per device port the script names. It
connects to the jump hosts first and to the device only when a program
connects to its port. While it runs, **any program on this computer can
connect to those ports**, as with `ssh -L`, including programs of another
user on a shared computer (a jump box with several people logged in). The
device still asks for its own login on its SSH port; a service you named
with `--port` (an HTTPS API, say) is reached as if from the last jump host.
The tunnel ends when the script that started it ends. The jump hosts'
logins stay in the tunnel's memory meanwhile, also after a lock of the vault.
A port carries at most 256 connections at once; further ones are closed.

In a script job the app started, `enodix-cli tunnel` asks the app over the
credential agent, and the app opens the ports, over its [shared
connections](#shared-connections-to-jump-hosts). It does so only for a process
of that job that shows the job's token, only for that job's hosts, and no
longer than the job runs.

It goes only the way each host had when the job's list was made: the same
address and port, the same jump hosts with the same credential profiles, the
same proxy. If the workspace says otherwise by then, because you edited it, a
change was pulled or the script wrote to it, the tunnel is refused until you run
the script again. So a script cannot name another jump host in the file of one
of its hosts and go over a login that you made for something else, or that its
job was not given.

If the app opens none of the tunnels, because the job's workspace is not the open
one any more, say, `enodix-cli` says so on standard error and opens them itself,
as outside the app: by the way the workspace has then, with the profiles of the
job only, and never over a shared connection.

A lock of the vault wipes the logins of the jump hosts and the proxy that the app
holds for these tunnels: what is connected goes on, and the app does not log in
for the script again. Each new connection to a port over a shared connection
looks again at the jump host's key, as a new session does.

### Tunnels that log in to the device

The Python libraries no longer have the algorithms that very old devices need.
For a host with [Legacy crypto](guide/legacy-crypto.md) on, a script can
therefore have enodix log in to the device (the Nornir plugin and **Fill in from
devices** do by themselves). The script's SSH connection then ends at enodix, on
a port of `127.0.0.1`, and enodix has a second one to the device. It sees what passes, as it
does in a terminal session, and keeps none of it.

- **Which hosts.** Only those with Legacy crypto on, and only while your
  organisation's policy allows both outdated algorithms and tunnels for scripts.
  That is looked at again for each connection.
- **The device's host key** is checked by enodix against the keys you trusted,
  before any login is sent. With no trusted key, or another one, there is no login. Nothing
  is asked, so a login that needs an answer (a one-time code) is not made.
- **Who can use the port.** Whoever shows its username and password: 128 random
  bits, made for that host and that run. The device hears nothing of anybody else. The
  password goes to the script over the pipe that logins take already, never in an
  argument, a variable or a file. The port also has a host key made for that run,
  which the script's library checks, so that a program that takes the port
  afterwards learns nothing.
- **What goes through:** terminals, commands and subsystems such as SFTP. No
  forward, no X11, no agent, and nothing that the device opens.
- **The login.** One connection of the script is one login to the device, and ends
  with it (once the device has taken what was sent last, or nothing for 5 seconds). A login that the device refuses is not tried again in that run, so a
  script that repeats itself does not lock the account. A lock of the vault wipes the logins
  that the app holds, as those of jump hosts. In a script job, a login that the
  app refuses is not made by `enodix-cli` in its place.
- **What it does not do.** It does not make the device's side safer: outdated
  algorithms can be broken by someone on the way, as in a terminal session to
  that host. It does not hide the device's own login from the script: a script
  that may ask for it gets it as before, and the Nornir plugin still fetches it. And there is no
  session log of what a script does there.

The app lists these logins with the job's tunnels, under **Asked by programs**
(`logged in to for the script when it connects`). The design and its reasons are in
[Tunnels that log in for a script](dev/legacy-login.md).

**A connection you logged in to with a one-time code or a touch can then stand
behind a port that any program on this computer can connect to**, while the
script runs. The script can ask for more ports of the job's hosts meanwhile. If
that is too much, set sharing to never: a script job then skips the hosts behind
a jump host that asks.

### A system ssh tab behind jump hosts

The computer's own `ssh` never talks to the jump hosts. The app connects
them, with its own host-key checks, revocations and credential profiles,
then listens on a new port on `127.0.0.1` that takes the first connection
made to it and accepts no other; the last jump host carries that connection
to the device. The port stays held until that connection ends (on Windows
exclusively), so no other program can bind it and stand in for the device. The client connects there and checks the device's key (not
one for `127.0.0.1`). When the app has no key for the device yet, the key
fetch gets a port of its own the same way, so a tab uses at most two ports,
each open to a first connection only for a moment and then held until
that connection ends. **Another program on this computer that connected to the
port first**, of your account or another, would get that one connection to
the device's SSH port instead of the client, as if from the last jump host:
it skips the jump hosts' logins (the app did them), not the device's own,
and the tab's client is then refused and says so. The app does not check
that the connection comes from your own account; on a computer others log
in to (a shared jump box), that check is planned. The port closes when the
tab's session ends, and so do the connections to the jump hosts.

### Port forwards

A host's `forwards` (in the workspace files) open with each SSH session to it
and close when it ends; **Stop** in the header's **Forwarding** list closes one
sooner. Each listens on a loopback address only (`127.0.0.1` unless the
forward names another address of 127.0.0.0/8, or `::1`): a forward in the
workspace that names any other address, `*` included, is refused as a problem
of its file, so a shared workspace cannot open this computer's ports to the
network. Nothing reaches
the device until a program connects; then the device opens the connection, as
`ssh -L` and `ssh -D` do. While a forward is open, **any program on this
computer can connect to its port**, and reach through the device whatever the
device can reach; on a shared computer (a jump server) so can every user
logged in to it, and a dynamic forward is a SOCKS proxy that asks for no
login. So a workspace's local and dynamic forwards only ask (#98), as its
remote ones do: the session's pane shows the forward as written, where this
computer would listen and what it would reach (for a dynamic one, that it
is a SOCKS proxy with no login) before anything listens. Nothing listens
unless you say so on this computer, for the session or always (kept in the
app's data folder, `remote_forwards.json`, never in the workspace, for that
forward exactly as written, of that host at that address, reached by the same
way, only): a forward changed in any way, or a new one, asks again, and so do
other jump hosts or another proxy on the way. A forward that opened without
a question in earlier versions asks once.

A remote forward (`R`) makes the device listen instead, and carries each
connection it takes there to a service this computer reaches: this computer
by default, or another machine the forward names. A workspace's remote
forward only asks: the session's pane shows the device's address, the
forward as written, where the device would listen and the exact service it
would reach (its host looked up once; every connection goes to the addresses
shown, and a name that later resolves elsewhere asks again) before anything
reaches the device,
and warns when that service is not this computer or the device would listen
beyond its loopback address. Nothing is requested unless you say so on this
computer, for the session or always (kept in the app's data folder, never
in the workspace, for that forward of that host at that address, reached by
the same jump hosts and proxy, only). The
app accepts only the connections the device sends for a forward it asked
for and refuses any other, and closes them all with the session.

**Port forwards** on a host opens the same forwards in a tab of their own,
over a connection that asks the device for no shell. It asks no less than a
terminal does: the same questions before anything listens or reaches the
device, the same kept approvals (an "always" said in either counts in both),
the same host-key check, login and limits. A login you typed in the tab is
kept in memory while the tab is open, for **Connect again**: it goes to a new
address only once you confirm that, as in a terminal, and it is dropped once
a device may have refused it, also when that device then let you in with
another answer (a passcode, a new password). The tab never forwards your SSH
agent. Only you open it: no port opens because the app started or a layout
was brought back, and a lost connection closes every port and is not made
again until you ask. The ports close with the tab, when you switch
workspace and with the app.

A login you typed in a **Files** tab is kept the same way: in memory while
the tab is open, for **Reconnect** and, on a device with SCP only, for each
transfer. It goes to a new address only once you confirm that, and it is
dropped once a device may have refused it, at the first connection or at a
transfer. Closing the tab drops it too: a transfer that was logging in with
it may finish, and no other starts to.

### Windows of a device's programs

[X11 forwarding](guide/sessions.md#x11-forwarding) lets programs on a device
draw windows on this computer's X server. An X server does not keep programs
apart, so a hacked device could use it to watch or control a desktop. What
holds:

- **Off, and asked here.** It is on only where a workspace's
  `x11_forwarding` asks for it and you said yes on this computer before the
  login. `limited` can be allowed for good, for one host at one address, reached
  by the same jump hosts and proxy;
  `full` is asked in every tab. An administrator can
  [forbid](guide/policy.md) both, or `full`.
- **Limited is proved for each program.** The app has the X server make a cookie
  for untrusted programs, new for each connection, and connects the device's
  program with it. Then it connects once more with the same cookie and checks that the
  X server treats that connection as untrusted. If not, the program gets no
  connection: some X servers let a program in with full rights when they do
  not know its cookie. Nothing the program sent beside its first message
  reaches the X server before that check.
- **What limited leaves open.** The device can read and replace what you copy, take over
  the keyboard while it holds it, cover the screen with a window, read window
  titles and see the windows of other limited hosts. It cannot take
  pictures of your other windows, read what is typed in them or type into them.
- **Full has no limits.** On an X11 desktop the device can type into a
  terminal of yours, which is running programs as you. That does not end
  with the session.
- **The X server's own cookie stays here.** The device gets a random one,
  made for this connection. The app compares it without giving away by
  timing how much was right, and puts the X server's in its place.
- **Only when asked for.** An X11 channel from a device that this session
  did not ask for X11 is refused, a jump host's always. So is every other
  kind of channel that only a client may open.
- **Only this computer's X server.** `DISPLAY` naming another computer, or a
  display that another `ssh` forwards, is refused. On Linux the X server's
  socket has to belong to you or to root.
- **It can be ended.** **Stop** in the session's header, 32 programs per session,
  and it stops by itself when the X server does not answer for ten seconds,
  or is slow again and again, as when a program holds it. Stopped holds for
  the tab: a device that drops the connection gets nothing by the reconnect.

What it does not cover: on Windows any user of the same computer can reach an
X server listening on `127.0.0.1`, or start one there first; the app cannot
tell whose it is. On a Windows computer that several people use at once, do
not use it.

### The TFTP server

One of the three servers the app can open to the network (#137), with the
SFTP and FTP servers below, for devices that can
only fetch a file over TFTP or send one with `copy running-config tftp:`
([Files on a device](guide/files.md#a-tftp-server-for-devices-that-fetch-files)).
It is off until you start it with **Start** in its panel, which only the
palette's **TFTP server** and the status line open: no workspace file, job,
script or `enodix-cli` command can start one, and no setting names it. It
then:

- listens on one address you chose among this computer's (UDP; port 69
  unless you change it), serving one folder. On Windows the port is bound
  exclusively (`SO_EXCLUSIVEADDRUSE`): no other program can bind it beside
  the server and take its requests;
- stops by itself after its time limit (30 minutes unless you change it,
  2 hours at most), counted on the monotonic clock and on the wall clock
  alike, or when you click **Stop** in the status line, where it shows
  for as long as it listens, in every window; quitting the app stops it
  too, and removes the uploads going on. If the computer sleeps (or its
  clock jumps by more than 15 seconds), it stops: it never listens on
  after a resume, maybe on another network;
- answers only the devices of the sessions open in the app that this
  computer connects to straight, at the address its connection is
  connected to (read from the socket; no name is looked up again), and
  any address you type in its panel, unless you tick **Answer any
  address**. A session through a jump host, a proxy or a proxy command,
  or through the system's ssh client, adds no address: the address its
  device sends from is not known here, and the one the session was given
  may be another machine's on this network; the panel says so, and you
  type the address to answer. Any other address gets no reply at all, so
  the server does not show itself to it. Such requests are counted apart
  (they use none of the allowed addresses' share of the limits below) and
  the first of each 10 seconds is logged;
- is read only unless you tick **Let devices send files**. Then a file is
  only ever created, in the folder or a folder in it that exists, never
  replacing one (`name (2)`), at most 64 MB each and 1 GB and 200 files
  in all for one server, and only if the disk has room for it (its
  announced size, or 64 MB, and 16 MB more). An upload is written as
  `<name>.enodix-partial` and given its name only once whole; it is
  removed if the upload fails, the server stops or the app quits. The
  server removes only the partial files it is writing, which it records,
  through the folder it holds open; one left by a run that was killed is
  listed in the log when a server next starts, never deleted (a file of
  yours may end the same way). Nothing else of the folder is touched. No
  device may write a hidden file or in a hidden folder (a name that begins
  with a dot), nor a shortcut or settings file that Windows acts on by
  itself (`.lnk`, `.url`, `desktop.ini` and the like). On Linux an upload is
  readable by you alone (0600); on Windows it is marked as coming from the
  internet, so that Windows warns before it opens one;
- refuses any name that would leave the folder (`..`, an absolute path, a
  drive, `\\server`, a stream after `:`, a link or junction on the way),
  that Windows keeps for a device (`CON`, `NUL`, `COM1`), or that holds a
  character that shows as nothing or turns the text around, on every
  system alike. The check is made on what is opened, not on a path looked
  at beforehand: on Windows each folder on the way and the file are opened
  as themselves, never followed (a reparse point, so a link or junction,
  is refused), the folders stay open so that none can be swapped
  meanwhile, and the final path of each handle must be inside the folder
  and end in the name asked for (but for case), so a file or folder is
  never reached by its 8.3 short name (`R1CFG~1.ENO` for a partial upload,
  or for a file whose own name is refused); on Unix each folder is opened
  from the one before it and the file from its folder, none through a
  symbolic link;
- carries at most 16 transfers at once and 4 from one address, of which
  one at most the device has not answered yet: a newer request from that
  address replaces it, so a request with a forged address cannot keep
  the device out. It drops requests past 30 per address in 10 seconds
  (and past 100 a second in all) unanswered, gives up a transfer the
  device has not answered after 3 seconds (its first packet sent 3 times
  at most), a device that stops answering after a minute at most and any
  transfer after an hour, holds one block per transfer
  (8192 bytes at most) and keeps the last 500 lines of its log, of which
  the fetches push out no others once they are half;
- logs every request in its panel (but those it drops: from addresses not
  allowed, above, or past the rate limits, only the first of each 10
  seconds is logged and the rest are counted): the address and port, the file, and what came of it. The log
  is kept in memory only, and goes with the app.

TFTP has no login and no encryption: anyone on the network path sees the
files it carries, and an address can be forged on a network that does not
prevent it, so a device that answers to an allowed address can fetch
what the folder holds while the server runs. Serve a folder that holds
only what the devices need, and stop the server when they have it.

The app adds no firewall rule. The first time it listens on an address
of the network, Windows Firewall may ask whether to let enodix use it;
the server works only on the kinds of network you allow.

### The SFTP server

The second server the app can open to the network (#137), for devices that
copy a file over SFTP (`copy sftp: flash:`; the older `scp`, which runs a command,
is not served) ([Files on a device](guide/files.md#an-sftp-server-for-devices-that-fetch-files)).
It is started, limited and stopped as the TFTP server is: off until you
click **Start** in its panel, which only the palette's **SFTP server** and
the status line open (no workspace file, job, script or `enodix-cli`
command can start one, and no setting names it); one address you chose
(TCP; port 22 unless you change it, bound exclusively on Windows); one
folder; a time limit of 30 minutes unless you change it, 2 hours at most,
on both clocks, stopping if the computer sleeps; **Stop** in the status
line, in every window, and quitting the app stop it; it answers only the
devices of open sessions reached straight and the addresses you type,
unless you tick **Answer any address**. A connection from any other
address is closed before the server sends a byte (counted, and the first
of each 10 seconds logged). A device that logged in while its session was
open gets nothing new once that session closes: it may finish a file it
has open, and its connection is then closed, within a few seconds. Then:

- **Login.** Each start makes a user name (8 characters) and a password
  (16 characters, about 79 bits), from letters and digits that cannot be
  mistaken for one another, shown in its panel while it listens: you
  type them on the device. They are never stored, never written to a
  file or the log, and go with the server; they are not your logins or
  any profile's. Only a password login is taken: no public key, no
  keyboard-interactive, no certificate, no agent. A wrong login is
  answered after a second, a connection may try 3 passwords (and ask at
  most 10 times to log in, in whatever way), and an address that fails 10
  times is refused until the server stops.
- **Host keys.** Each start makes its own host keys (Ed25519, ECDSA P-256
  and RSA 2048), held in memory only and never your SSH keys or the
  app's. The panel shows their SHA-256 fingerprints, to compare with what
  the device shows. As they change with each start, a device that keeps
  known hosts will warn the next time: compare the fingerprint again.
  The algorithms are those a session offers with Legacy crypto off (no
  SHA-1 key exchange or signature, no CBC), and no setting adds others, so a device that
  only speaks legacy SSH cannot connect.
- **Only SFTP.** The `sftp` subsystem is the only thing served: a shell,
  a command (so `scp` too, unless it copies over SFTP, as OpenSSH's does
  since version 9), a terminal, an environment variable, X11, agent
  forwarding and every port forward, either way, are refused and logged.
  A connection may have 2 SFTP channels open at once.
- **Read only** unless you tick **Let devices send new files**. Then a
  device may only create a file, never replace, rename, remove or change
  one (setting the size an open upload has already changes nothing, and is
  answered as done), nor make or remove a folder or a link: the same rules
  as the TFTP server (a free name `name (2)`, written as `<name>.enodix-partial` and
  named once whole, at most 64 MB each and 1 GB and 200 files in all,
  only with room on the disk, no hidden name and no shortcut, readable by
  you alone, partial files removed on failure, stop and
  quit, those of a killed run listed and never deleted).
- **The folder.** `/` is the folder served: `/c2900.bin` and
  `c2900.bin` are the same file. Every path goes through the TFTP
  server's check (no `..`, drive, `\\server`, stream, device name,
  invisible or direction character, link or junction on the way, checked
  on what is opened). A listing
  shows only plain files and folders (no link, no junction, no partial
  file), 5000 entries at most.
- **Limits.** 8 connections at once and 4 from one address, of which 4
  not logged in yet and 2 from one address, so that connections that do
  not log in cannot take the places of devices that did; past 20
  connections from one address in a minute (or 50 a second in all) a
  connection is closed at once. A connection must log in within 30
  seconds of being taken, its identification line and the key exchange
  included, and is closed after 5 minutes without traffic. Each has 16
  open files or folders at most (2 listings), reads 64 KB at a time, and
  the log keeps its last 500 lines, of which listings and fetches push out
  no others once they are half.
- **Stop** ends every connection (each is told it is closed, then its
  socket is shut), waits up to 5 seconds for their sessions to end,
  removes the uploads going on, and closes the port.
- **The log** shows every connection refused, login, fetch, upload,
  listing and refused request with the address and port and what came
  of it, in memory only.

Unlike TFTP, what SFTP carries is encrypted and a device must log in. A
device (or anyone) that has the user name and password and reaches the
server from an allowed address can still fetch every file of the folder
while it runs: serve a folder that holds only what the devices need, and
stop the server when they have it.

### The FTP server

The third server the app can open to the network (#137), for old devices
that copy a file only over FTP (`copy ftp: flash:`)
([Files on a device](guide/files.md#an-ftp-server-for-old-devices)).
**FTP is not encrypted**: the user name, the password and every file cross
the network as they are, readable by anyone on the path, and whoever reads
the login can use it from an allowed address until the server stops. Its
panel says so before and while it runs. Use the SFTP server where the
device can.

It is started, limited and stopped as the other two are: off until you
click **Start** in its panel, which only the palette's **FTP server** and
the status line open (no workspace file, job, script or `enodix-cli`
command can start one, and no setting names it); one address you chose
(TCP; port 21 unless you change it, bound exclusively on Windows); one
folder; a time limit of 30 minutes unless you change it, 2 hours at most,
on both clocks, stopping if the computer sleeps; **Stop** in the status
line, in every window, and quitting the app stop it; it answers only the
devices of open sessions reached straight and the addresses you type,
unless you tick **Answer any address**, and closes any other connection
before it sends a byte. Whether a device that logged in is still one it
answers is looked at again for each command, and every second between them:
once its session closes, the file or listing under way is finished, nothing
else is served and its connection is closed. Then:

- **Login.** Made for each start and never stored, as the SFTP server's
  (8 and 16 characters), with the same limits: a wrong login is answered
  after a second, 3 tries for a connection, and an address that fails 10
  times is refused until the server stops. There is no anonymous login,
  and nothing is served before the login. The log never shows what was
  typed as a password.
- **Data connections.** FTP carries each file and listing over a second
  connection. For a passive one the server opens one port, only when a
  logged-in device asks for it, among 28021 to 28036, on the address the
  device is connected to (bound exclusively on Windows). It takes one
  connection, only from the address the device is connected from; any
  other is closed at once and counted, and the first of each 10 seconds
  logged. The port is closed as soon
  as it has that connection, or after 20 seconds. For an active one the
  server connects, only when a file or listing was asked for, to the
  address the device is connected from and to a port above 1023. A device
  that names any other address or port is refused, so the
  server cannot be made to reach another machine (the FTP bounce attack);
  the first 8 of these on a connection are logged, whatever else it was
  refused, and the last of them says that more are not.
  Two devices behind one address (address translation), or two programs of
  one computer, cannot be told apart by it.
- **Only files.** `USER`, `PASS`, `TYPE` (A and I), `PASV`, `EPSV`, `PORT`,
  `EPRT`, `RETR`, `STOR`, `SIZE`, `NLST`, `LIST`, `CWD`, `PWD`, `NOOP`,
  `SYST`, `FEAT`, `ABOR` and `QUIT` are the only commands served. Every
  other one (`DELE`, `RNFR`, `MKD`, `SITE`, `REST`, `APPE`...) is refused.
  The log shows the first 32 refusals of a connection (commands, names and
  uploads together), and the last of them says that more are not logged. A
  command sent before the login is refused and not logged.
- **Files unchanged.** A file is sent and saved byte for byte, in ASCII
  mode (`TYPE A`) too: the server never changes line ends, which would
  damage an image. The device may on its side, so for a file carried in
  ASCII mode the server's reply and the log warn of it.
- **Read only** unless you tick **Let devices send new files**. Then a
  device may only create a file, by the SFTP server's rules above (never
  replacing one, at most 64 MB each and 1 GB and 200 files in all, only
  with room on the disk, partial files removed on failure, stop and quit).
  An upload the device gives up (`ABOR`), or whose device leaves, is
  removed, also when that comes up to a quarter of a second after the end
  of the data. But
  FTP marks the end of a file only by the end of its connection, so an
  upload that a device or a middlebox otherwise cuts short cleanly cannot
  be told from a whole one: compare the size the log shows.
- **The folder.** `/` is the folder served, every path goes through the
  TFTP server's check, and a listing shows only plain files and folders,
  5000 at most, as for SFTP.
- **Limits.** The SFTP server's on connections: 8 at once and 4 from one
  address, 4 and 2 of them not logged in, 20 new ones a minute from one
  address, 30 seconds to log in, 5 minutes without a command. A command
  line of more than 1024 bytes ends the connection, one transfer runs at a
  time on each, and one that carries nothing for a minute is given up. The
  log keeps its last 500 lines, in memory only; listings and fetches push
  out no others once they are half.
- **Stop** tells each device, closes its connection and any transfer and
  passive port with it, waits up to 5 seconds for them to end, removes the
  uploads going on, and closes the port.

Windows Firewall treats it as the TFTP server: allowing the app covers the
passive ports; a rule by port must name them too
([Firewalls](guide/files.md#firewalls)).

### The window

The interface is a web page drawn by Microsoft Edge WebView2. The page
and its typeface ship inside the app; its content security policy lets it
load nothing but the app's own files and talk to nothing but the app. No
page of the app goes to another address or opens a window by itself.

Each window may use only those of the app's commands that its own page
needs, and the app refuses the rest. The window that shows a job run, for
example, can read the runs, copy one to a folder and cancel a job, but
cannot log in to a device, type into a session, or change a host or a saved
login. The lists are in `src-tauri/permissions/`. They do not cover what
the framework itself offers every window: a script in one could still
close or minimize another, and hear what the app tells another, the text of
a terminal that moves between windows included.

Left to itself WebView2 connects to Microsoft. Watching the app's
connections showed it:

- fetch Edge's configuration from `config.edge.skype.com` (sending a
  client id, the Windows version and the install date);
- look up the name `wpad` on the local network, for a proxy script;
- ask `edge.microsoft.com` for component updates a minute after start, and
  download them;
- run Edge's autofill and its text predictions (writing suggestions),
  which work by sending the text being typed to Microsoft;
- fetch the profile of the Microsoft account Windows is signed in with
  from `substrate.office.com`, on Microsoft's Office and Exchange Online
  addresses, now and then a few seconds to half a minute after the
  window opens, whatever you do in it (see "The sign-in with your
  Windows account" below);
- send a report to Microsoft when one of its own processes crashes (see
  "Crash reports of the window's engine" below).

The app turns the first four off: WebView2 is started with
`--disable-background-networking`, `--no-proxy-server` and
`--disable-component-update` (and SmartScreen off), its general autofill
is off, and every field of the interface, the terminals' input included,
is marked `writingsuggestions="false"`. The first three were each seen
to stop the connection they name. The sign-in is turned off since
0.5.0, and the crash reports since 0.10.0 (see below for
both).

One thing the engine still does needs no connection: when it resolves a
name, the app's own `tauri.localhost` included, it asks Windows whether
IPv6 reaches the internet by pointing a UDP socket at a fixed Microsoft
address and reading back which of the computer's addresses Windows
picked. Pointing a UDP socket sends nothing, and the end-to-end test
fails if the engine's network log ever shows a datagram sent.

#### The app's own commands, and ports 80 and 443 of your computer

The interface is a page at the address `tauri.localhost`, and it talks
to the rest of the app by commands sent to the address `ipc.localhost`.
Both names mean this computer, and WebView2 answers both itself, from
the app: nothing of that is meant to touch the network. Two things do:

- For each new window WebView2 opens a connection to this computer
  ahead of time, with nothing on it.
- A command still on its way when its window closes or reloads is let
  through to the network once the window is gone. The command has run in
  the app by then; what goes out is a second copy.

Up to 0.4.1 both addresses were `http://`, so that second copy went to
port 80 of your computer in clear, with its contents. Usually nothing
listens there and it was lost. But a program that does listen on port 80
(a web server, a development tool, on a shared computer another user's
program) received it. Measured on 2026-11-22: sixteen commands in one
run of the end-to-end test, all about windows closing and sessions
moving between windows, none carrying a password. Which command is on
its way when a window goes is a matter of timing, so that is no promise
about what could have been in one.

Since 0.5.0 both addresses are `https://`. What slips out now goes to
port 443 as the opening of an encrypted connection, and WebView2 sends
nothing more unless the listener proves it is `ipc.localhost` with a
certificate your Windows trusts, which another program cannot have
without an administrator having installed one. The end-to-end test
plays that other program on every run: it listens on port 80, where a
single byte fails the run, and runs a web server on port 443 with a
certificate of its own making for the app's names, where a completed
connection or a request fails the run. In the first run, port 80 got
nothing and port 443 got 92 connection attempts, none completed.

Not covered: a computer where an administrator has installed a
certificate authority that issues a certificate for `ipc.localhost` to
a local program (some corporate inspection tools issue certificates on
the fly, but for traffic that leaves the computer, which this does not).

WebView2 belongs to Windows and is updated by Windows (Edge's updater),
not by the app, so a later WebView2 may add something new, or stop
honouring a switch; the smoke test watches for it (see the end of this
page).

#### The sign-in with your Windows account

Earlier versions of this page said that WebView2 reached Microsoft's
Office servers while you type. Measured again (#135), typing has nothing
to do with it: it came as often with nothing typed (7 of 8 starts of the
app) as while typing (7 of 8), at most once per start, at a time
unrelated to the keyboard. What it is, as far as could be seen without
breaking the encryption:

- It is made by WebView2's main process with Microsoft's sign-in library
  (OneAuth, which ships inside WebView2) and Windows' account broker, not
  by the part of WebView2 that loads pages: WebView2's own network log
  shows nothing of it. OneAuth was loaded in every start that made the
  connection (5 of 5 checked) and in none that did not (39 checked).
- Its addresses are the ones `substrate.office.com` resolves to (the same
  front door as `outlook.office.com`). WebView2 holds the addresses of
  Substrate's profile and picture services for the signed-in account.
- Within a second of each such connection (5 times), OneAuth rewrote its
  record of the account's profile and picture in
  `%LOCALAPPDATA%\Microsoft\OneAuth`, and not after any of the 52 starts
  without one that were watched for it. That record is shared by every
  Microsoft program that signs in with the Windows account (Office,
  Edge, Teams), which is most likely why the connection does not come at
  every start: after a refresh, starts mostly fetched nothing for a
  while (20 minutes to over an hour).
- What it carries could not be read. Everything seen points to a request
  for your own account's profile, sent with your account's sign-in
  token; nothing points to text you typed being in it.

It was seen on a Windows account signed in to a personal Microsoft
account. A Windows account with no Microsoft account has no profile to
fetch, and there the connection does not happen: on a clean Windows with
a local account only (Windows Sandbox, the same WebView2 version) two
whole runs of the end-to-end test made no connection beyond the
computer, with the network open. Other app makers have reported the
same behaviour of WebView2 157 to Microsoft (WebView2Feedback issue
5760), with no answer so far.

**Turned off since 0.5.0.** The app starts WebView2 with Edge's OneAuth
and implicit sign-in features off (`msOneAuthWAM`, `msForceOneAuthWAM`,
`msOneAuthIDHRD`, `msLoadOneAuthInBackground`, `msImplicitSignin`,
`msImplicitSignInNetworkRetry`, `msM365LinksImplicitSignin`,
`msSeamlessWebToBrowserSignIn`, `msEnableWebToBrowserSignIn`). With
them off the connection was never seen and OneAuth was never loaded.
What that rests on, on a Windows signed in to a Microsoft account:

- Fourteen runs of the end-to-end test with the features off (about
  seven starts of the app in each whole run; eight ran to the end, six
  were stopped part-way by other failures) made no such connection.
- Four whole runs without them made six, nine, six and nine. Two of
  those were made straight after a series of runs with the features
  off, on the same build with only that changed.
- Earlier, starts with and without the features off were run back to
  back twice while OneAuth's record was stale: the start without made
  the connection, the start with did not.
- The implicit sign-in features alone are not enough (one start with
  only those off made the connection).

Whether the connection comes at all depends on OneAuth's shared record
(in the first hour of testing it came at 14 of 16 starts with nothing
turned off, later at 4 of 34), which is why the runs without the
features were made right beside the runs with them. Since 2026-11-22
the end-to-end test fails on such a connection, as on any other. One
thing is open: with the features off, WebView2 loads a
different part of Windows' account broker, so Edge might sign in another
way, through Windows' own broker process, which the app's watch does not
see. That would be Windows signing in to its own account, as it does for
every program, and not the app's engine reaching out.

If you want more than the app's own switch, outside the app, all
untested here: use a Windows
account that is not signed in to a Microsoft account; or have an
administrator block `msedgewebview2.exe` from 40.96.0.0/13 and
52.96.0.0/14 on port 443 in the firewall (this also cuts other programs
that use WebView2 with your account, such as the new Outlook, off from
Exchange Online). Edge's own policies (for example `BrowserSignin`,
`ImplicitSignInEnabled`) are not read by WebView2, and were reported not
to stop it.

#### Crash reports of the window's engine

When a process of WebView2 crashes, it writes a dump, which is a copy of
parts of that process's memory. Microsoft's documents say that WebView2
sends such dumps to Microsoft, as far as Windows' own setting for
diagnostic data allows, unless the app tells it not to
([Data and privacy in WebView2](https://learn.microsoft.com/en-us/microsoft-edge/webview2/concepts/data-privacy)).
Up to 0.9.0 the app did not tell it, and this page did not say so. The dump
of a window's page can hold text its terminals showed.

Since then the app starts the engine of every window with the setting for
that (`IsCustomCrashReportingEnabled`), with which, in Microsoft's words,
"Windows won't send crash data to Microsoft endpoint". The app reads and
sends none of them either. The dumps stay on your computer, in the engine's
folder `<local folder>\EBWebView`, below `Crashpad`. You can delete them
while the app is closed.

What this rests on is Microsoft's description, a test that the app asks
for the setting, and a comparison. A connection to a Microsoft address on
port 443 was first seen with WebView2 159.0.4402.72, at the moment the
end-to-end test crashes a window on purpose. On the same computer, on
25 December 2026, version 0.9.0 connected to a Microsoft address after such a
crash, and the app with the setting connected nowhere in the 15 seconds after
it (the version of WebView2 that day was not written down). The end-to-end
test now watches for this on every change: with WebView2 158.0.4370.61, on
26 December 2026, the app connected nowhere by itself in the 15 seconds after
two crashes. On 27 December 2026 two whole runs and two runs of the crash
alone, on a Windows signed in with a Microsoft account, with WebView2
159.0.4402.78, the newest version checked, saw no connection but the test's
own, those 15 seconds included.

What was sent before could not be read, as it is encrypted (issue #447).
This is only about the crash of a WebView2 process: what Windows itself
reports when any other program crashes is set in Windows.

### The installer

The installer needs WebView2. Windows 11 has it; if it is missing, the
installer downloads Microsoft's WebView2 bootstrapper from
`go.microsoft.com` and runs it, which downloads WebView2. The portable copy
downloads nothing and does not start without WebView2.

### The Python setup

Python is optional, and nothing is installed before you confirm the
setup's list. The app's own package comes from the wheel shipped beside the
app, installed with `pip --no-index` (no network). Only the libraries you
tick (Nornir, Netmiko, scrapli, NAPALM), with Nornir's plugin for each and
what they need, come from the package index, through `pip` with your `pip`
configuration (its index, its proxy). They are installed at the versions
the app was tested with (`python/constraints.txt`, built into it), which
lists the SHA-256 of each file: `pip` refuses a file with another one, so
an index or mirror that serves something else under a listed version makes
the setup fail. Setting the environment up again installs and checks again
the libraries you tick and what they need; others already there stay as
they are. Only ready-made packages are installed, so no package's
build code runs on your computer. pyeapi (NAPALM's) is published as a
source package only: the app ships a ready-made package of it, made in the
release build from the published source, and `pip` checks its SHA-256 the
same way. Choosing your own interpreter installs nothing.

The check of an interpreter and every step of the setup run in a new,
empty folder of their own, made inside the temp folder with a random name
(on Linux only you can write it; on Windows it has your temp folder's
access list), removed when the step ends; never in the temp folder itself, which on Linux every user of the
computer shares (Python imports from the folder it runs in first). The
check imports nothing before it has taken that folder off Python's path.

## The approvals you gave

A workspace can only ask for the risky settings above. What you allowed for
good, there or for a folder you chose yourself, is kept on this computer, and **Settings → Approvals on this
computer** lists all of it, for every workspace:

- platform definitions, backup on login, proxy commands, anti-idle texts,
  break sequences, CA files, log folders, retentions that delete, saved jobs
  that move files of this computer, and the folders inside another git
  repository that you let config backups be committed from
  (`approvals.json`);
- the hosts your SSH agent is always forwarded to
  (`agent_forwarding.json`);
- the hosts whose programs always show their windows here, limited
  (`x11_forwarding.json`);
- the port forwards of a workspace that always open
  (`remote_forwards.json`).

Each says what it covers (the host, address and port, the command, the
folder, or the digest of what you read) and when you gave it. Approvals
given before the app recorded dates say "date not recorded"; so does one
whose date an older version of the app dropped when it rewrote the file.

One approval is given without a question of its own: **saving a platform
definition in the app** (#212). It approves the definition exactly as saved,
on this computer only, when it is new, or when both the version you opened in
the form and the version it replaces were already approved here or are the
built-in one: then every value in it was approved before or typed by you. The
version replaced is the one in the file at the moment of the save, not the one
the app had loaded; the two differ when the file changes while the form is
open. If either was never approved here, or the one in the file cannot be
read, the save stands, nothing is approved, and the next job's pre-flight
shows the whole definition and asks. A definition someone else writes just before or after your save is
never approved by it, as the approval goes by the digest of what you saved.
The tab says after each save whether it approved.

- **Taking one back** removes exactly the approval you were shown. If it is
  no longer in the file as shown, nothing is removed and the list is read
  again. **Take all back** asks first, covers all four files, and names any
  file it could not change.
- **It counts from the next check**: the next connection (a reconnect in the
  same tab too), job, host of a running job or backup asks again, or is
  refused where nobody can answer. The same goes for a duplicate of a tab,
  and for a tab whose workspace is no longer open, which otherwise
  reconnects as it was made. A break sequence asks at the next **Send
  break**, in an open session too. Three of them stop without a question while you
  connect:
  - a retention: no old log is deleted any more, not even when an open
    session's log starts a new file;
  - a log folder: the next connection logs to the app's own folder;
  - a platform definition: a telnet or serial session that is open answers
    no further login question, however late its device asks, and the next
    connection answers none by the definition's patterns and does not enter
    enable mode with them; the next upload of an open Files tab does not run
    its checksum command ("Not verified").
- **What already runs is not stopped.** An open session keeps its forwards,
  the forwarded agent, X11 forwarding, its proxy command, its anti-idle text
  and the log folder it writes to until it ends. Close the tab to end them now;
  one forward, or X11, can be stopped in the session's header. A running job finishes the
  hosts it is at work on. It looks at the approval again when a host's turn
  comes, however long the host waited for its place, a serial port or a
  secret manager, and once more after logging in, before the first command or
  file goes to it. A backup on login does the same.
- **Another copy of the app that hangs while it saves an approval** holds
  this one up for a few seconds at most: what you were approving or taking back
  then fails, and the app says it could not get the lock.
- **A file that cannot be read is never overwritten.** The list names it and
  says why. Nothing in it counts as approved until it can be read. When the
  device of a telnet or serial session, open before or not, asks for its
  login meanwhile and the host's platform definition needs an approval, the
  session tries again for about 3 seconds; then it answers nothing more and
  says why in the terminal. When a [secret manager](#secrets-from-a-secret-manager)
  keeps the profile's secrets, the session looks and waits before it asks
  the manager, and asks it for nothing it would not send: not for the enable
  secret once the definition is no longer approved, and for no secret at all
  while the approvals stay unreadable.
- **What a newer version of the app wrote stays.** The list names what it
  does not know, and taking all back leaves that alone.

What the list does not hold, because it is not an approval of something a
workspace asked for, or has its own place: your own forwards (the host's
settings), trusted host keys and certificates (`known_hosts`,
`known_certificates`), the folders a workspace may use its stored logins
from and the secrets marked as proxy logins (`login-places.json`; the marks
are in the Logins view), and what you grant a script, which ends with
its run and is written nowhere. The approved folders cannot be taken back in
the app: with none left, the next folder to open the workspace would be
taken as its first and use the logins without asking.

## What the app never does

- It sends no telemetry, usage statistics or crash reports, and has no
  analytics library.
- It has no account, no sign-in, no licence check and no cloud service.
  Nothing is synced anywhere: `enodix-cli netbox` only reads from the
  NetBox or Nautobot you name, and a secret manager is only read, through
  its own client, for a profile you made.
- It never uploads your inventory, your logins, session output or
  configs. Device output leaves the computer only if you copy it, a
  script of yours sends it, or you set a folder on a file server or a syslog
  server for copies of the session logs, or your organisation's policy names
  such a server or folder. The names and addresses of the hosts you work on go
  there with them, in the lines of their record.
- It opens no port reachable from the network unless you start the TFTP,
  SFTP or FTP server, and then only that server: the TFTP server's port on the
  address you chose and, for each transfer, a port the system picks on the
  same address that takes packets only from that transfer's device; the
  SFTP server's one TCP port on the address you chose; the FTP server's TCP
  port on the address you chose and, for each passive transfer, one of 16
  ports on the same address that takes one connection, only from that
  transfer's device; until you stop it
  or its time limit ends (see [The TFTP server](#the-tftp-server),
  [The SFTP server](#the-sftp-server) and
  [The FTP server](#the-ftp-server)); nothing else can start them. The other listening sockets are the
  credential agent's pipe (on Linux its socket; your account only), a
  script's tunnel ports, the port forwards of open sessions and Port
  forwards tabs, and the
  one-connection port of a system ssh tab behind jump hosts (all on
  `127.0.0.1`; a forward may use another loopback address or `::1`).
- It gives a device no way to your screen unless a host's **X11
  forwarding** setting asks for it (off by default) and you have said yes on
  this computer, in the session's pane before it logs in: see
  [Windows of a device's programs](#windows-of-a-devices-programs).
- It forwards ports from a device back
  to this computer (`ssh -R`) only for a remote forward you approved on this
  computer, in the session's pane or the Port forwards tab before it logs in. It forwards your SSH agent only to a host whose
  **Agent forwarding** setting asks for it (off by default) and only once
  you have said yes on this computer, in the session's pane before it logs
  in: for that session, or always for that host at that address. It shows
  **Agent forwarded** in the session header while it is.
- It does not open web pages itself: web links go to your browser.

## What it does not protect against

- **A program running as you.** Any program you run can read your
  Credential Manager entries (on Linux, the Secret Service's while your
  keyring is unlocked). It can ask the credential agent for the open
  workspace's logins, which you then allow or refuse in the app's window;
  a program inside a script job gets that job's logins without asking,
  and a program can drive the window (see above). It can read the app's
  memory, change your workspace or its
  data folder, and set environment variables the app or WebView2 reads
  when it starts. Of the app's own variables, a run honours only
  `ENODIX_DATA_DIR` (a data folder of its own) and `ENODIX_UPDATE_ENDPOINT`
  (HTTPS or this computer only) unless it is started with `--smoke`, the
  test runs' switch: only then does it honour `ENODIX_CREDENTIAL_STORE`
  (credentials in memory, or no keychain), `ENODIX_WEB_LINKS_TO` (web
  links written to a file, not opened) and `ENODIX_POLICY_FILE` (a file that
  stands for the computer's policy), and every window shows a banner
  saying it is a test run for as long as it runs. A variable set without
  `--smoke` is ignored, with a warning printed on standard error, which a
  Windows release build does not show: the banner's absence is what says
  the variable was not honoured. The same holds in every build.
  `enodix-cli` follows the same rule: it honours `ENODIX_KEYCHAIN_PREFIX`
  and `ENODIX_FORMER_KEYCHAIN_PREFIXES` (keychain entries under another
  name than the app's, for its tests) only when it is run with
  `--test-run`, and then says on standard error that a test prefix is in
  use. Set without it, they are ignored, with a warning on standard error,
  and `clear-keychain` refuses to run. This narrows what a wrapper that
  sets your scripts' environment can do, it does not close it: such a
  program can still point `ENODIX_DATA_DIR` at a folder whose credential
  agent is a process of its own, or `ENODIX_CLI` at a program of its own
  that the Python package runs in place of `enodix-cli` (and that can add
  `--test-run`). It always honours `ENODIX_DATA_DIR`, which
  the app sets for its local shells and scripts so that they find it, and
  the variables the app gives a script job (`ENODIX_JOB_TARGETS` only
  narrows what a run reads; the app checks `ENODIX_AGENT_TOKEN` itself).
  The vault keeps the passwords encrypted on disk, not
  from a program that runs while it is unlocked.
- **Getting round your organisation's policy.** A
  [policy](guide/policy.md) decides settings of the installed program. It is no
  boundary against the person who uses the computer, who can run another
  program, an older enodix or a changed one. `ENODIX_POLICY_FILE` cannot take
  a rule away: it is honoured only in a test run (`--smoke`, or `--test-run`
  for `enodix-cli`) and only on a computer with no policy of its own.
- **Plain files.** Session logs, job results and config backups are as
  readable as any file of yours: on a shared or synced disk, in a backup,
  on a roaming profile's server. So is a workspace in a shared folder or a
  git repository (it holds no passwords, but it does hold addresses, web
  links and jump hosts).
- **What a neighbour says of itself.** LLDP and CDP prove nothing: anybody
  with a cable to one of your devices can claim any name and address. The
  neighbour list shows such text with its invisible characters taken out and
  adds a host only as you confirm it, but the host you then add takes the
  folder's login: check its address before you connect.
- **A workspace from someone else.** Its web links can point anywhere and
  send a host's address and other fields to that address when you click
  them. Its jump hosts are machines your sessions pass through, and they
  get the jump host's login. Its proxies see where your sessions go, and
  are sent the proxy login its `proxy_login` names, only if you marked that
  secret as a proxy login and said yes to its first use at that proxy, and
  then unencrypted (see [Proxies](#proxies)). Its proxy
  commands are programs that would run as you: none runs until you have
  approved that exact program and arguments on this computer (see
  [Proxy commands](#proxy-commands)). Its port forwards only ask: a local
  or dynamic one would open a port on this computer that any program on it
  can use while a session or a Port forwards tab to the host is open, a remote one would let the
  device reach a service through this computer, and each opens only once
  you say so on this computer. Its **Agent forwarding** setting
  only asks: a session to such a host asks you before the login whether to
  forward your SSH agent, and nothing is forwarded unless you say so on
  this computer (an "always" is kept in the app's data folder, never in the
  workspace, and covers that workspace, host, address and port only). Its scripts are code that runs as you. Its
  platform definitions say what a job and a backup on login send (paging
  off, privileged mode, the show command) and when your enable secret is
  typed (the privilege password pattern); each command must be one line,
  and a definition whose command holds a line break is refused. A
  definition the workspace adds or changes is used for neither until you
  have read and approved it on this computer: a job's pre-flight shows it
  and the job does not start until you approve it, and a backup on login
  asks first; so does a file job that would put the file in the
  definition's file folder. Its **saved jobs that send or fetch a file** name
  a file or folder of this computer: the first one that would run here asks,
  with the path, the direction, the hosts and whether it replaces files, and
  asks again when one of these changes; until then nothing looks at the path,
  and the command line and schedules refuse the job. Its **Back up on login** setting only asks too:
  the first backup of a host on this computer names the lines it would send
  and sends nothing until you say so, and asks again if the host's address,
  port or credential profile changes. What it does not gate, because you
  see it happen: a snippet with steps waits on the definition's prompt
  pattern in the session you are watching, after its preview (a pager it
  answers there only with a definition that is built in or approved), and the
  Files tab starts in the definition's file folder (SFTP lists it; over SCP
  it is the path the form offers you). These approvals are kept in the
  app's data folder (`approvals.json`), never in the workspace; a
  definition's covers it exactly as you read it, by a digest of every
  command, pattern and name, so a changed definition asks again.
  [Saving in the platform editor](#the-approvals-you-gave) can approve what
  you saved. A command or file folder holding a character that shows as
  nothing or
  turns the text around is refused, and what is shown for approval
  writes such characters out. [Settings lists every approval](#the-approvals-you-gave)
  and takes them back. A log folder
  the workspace suggests (`log_folder` in `_workspace.yaml`) is approved the
  same way, for that workspace and that exact path: session logs can hold
  secrets, so they are never written where a workspace says without your yes,
  and your own folder in Settings always wins. A suggested folder on a
  network share or a device path (`\\server\share`, `//server/share`,
  `\\?\UNC\...`, `\\.\...`) is refused from its text and never looked at,
  approved or not: looking would send your Windows login to whatever server
  the workspace named. For the same reason a link in the workspace that leads
  to a network share is not opened: it is listed as a problem. Its anti-idle text (`anti_idle_send`) is typed into
  a device as if you typed it, Enter included, so a session types it only
  once you agreed to that exact text on this computer: a card in the
  session's pane asks before it connects, writes control characters out
  and says when the host is production; **Always send** keeps the text by
  its SHA-256 in `approvals.json` (a changed text asks again), **Send in
  this tab** holds for that tab and its reconnects, and **Do not send**
  leaves the session sending only a keepalive the device does not show. A
  text with a line break or any other control character (NUL included),
  or one that shows as nothing, is never kept: it is asked about in each
  tab. A text that runs a command the command guard holds (`reload`,
  `write erase`, what the host's platform adds) is never sent and never
  asked about, also when control characters stand in it (a NUL after it,
  a line cleared with Ctrl-U or erased with backspace before it) or when
  it makes the command only as it is typed again (`load`, Enter, `re`). Nor
  is one with a key that brings back earlier text (the up and down arrows,
  `^P`, `^N`, `^R`, `^Y`, `^_`, a shell's Escape with `p`, `n`, `<`, `.` or
  `_`): what it runs cannot be read from it. A shell's `!!`, which does the
  same, is not looked for, nor are the keys of a shell set to `vi`. Nor is
  one with another control key when such a command could be made of its
  letters. The app does not follow what the key does, as devices differ:
  with one that may take letters away (backspace, `^?`, `^D`, `^K`, `^T`,
  `^U`, `^W`, `^X`, Escape) the text is refused when it has every letter of
  the command, in whatever order; with one that moves the cursor or takes the
  next key (`^A`, `^E`, `^V`, `^]`), when the parts between the keys could
  make it (`load`, `^A` and `re`). Only a backspace right after what it rubs
  out, and `^U` alone, are read as they work, and the backspace only where no
  escape or key before it may have taken that character (`~b` and a
  backspace). Nor is one that makes the
  command once a console server took its escape out of it (`~breload`, where
  it takes `~b`): up to five characters after a `~` or another mark that
  begins a line, up to three after a control key. This is a check beside your
  approval, not a proof: it does not know an escape that is a letter or takes
  more, a command the guard does not know, or what a menu or a key of your
  device's own does with the text. So read the text on the card. Nor is
  a text sent with a character the host's encoding cannot hold: it would reach
  the device as `?`, the help key. Its break
  sequence (`break_sequence`), which **Send break** types into an SSH or raw
  TCP session, is held to the same rules and approved apart from anti-idle
  texts; nor is it sent when it could make such a command together with the
  host's anti-idle text (`re` after `load` and Enter). With a control key in
  either the two are read as one text, however often each is typed; without
  one, in any order of up to four of the two. Nothing of it is
  sent before you press **Send break** and say yes to the text shown. While
  the anti-idle card waits, the session waits too; opening many such hosts at once
  shows one card per tab. That covers SSH, telnet and raw TCP sessions alike, a raw port
  on this computer included. What a
  workspace can still cause: the snippets you choose to run send what
  they say (to a shell on this computer only once you agreed to that exact
  snippet), and a built-in definition's commands are sent to a host whose
  backup on login you approved. Its platforms' file folders, approved or
  not, and the host fields a file job's destination is filled from,
  become paths on SCP's command line for a device without SFTP: a path is
  sent bare only when it is made of `A-Z a-z 0-9 . _ : / -`, in single
  quotes when it also holds a space or one of
  `` # $ ( ) * + , = ? @ [ ] ` { } ~ ``, and refused before connecting for
  any other character (`'`, `\`, `!`, `;`, `" & | < > ^ %`, a line break,
  anything outside ASCII, a leading `-`: see
  [Files on a device](guide/files.md#a-device-with-scp-only)). A
  platform's file folder is held to that rule when the workspace is
  loaded: a definition whose folder breaks it is not used at all. On a host of
  the platform `ios`, **List files** also sends `dir` and the folder in its
  box, which starts as that file folder: only when you press it, and only a
  file system of the device with letters, digits and `/ . _ - + @ ~ ,` after
  it. A file job asks a device whose SFTP does not say how much room it has
  with the platform's free space command (`dir` and the destination's folder
  on the built-in `ios` and `nxos`): the pre-flight shows it, a definition of
  the workspace needs your approval first, and a folder with a character that
  could mean something else to the device is not asked about. The command
  lines were run under `sh`, `dash`, `bash`, Windows PowerShell,
  PowerShell 7 and `cmd.exe` without running a second command; zsh, fish
  and csh were checked against their documented quoting rules only. Its
  hosts' addresses decide where your logins go: a changed address (a pull,
  live reload) points a stored login at another machine. The app keeps, on
  this computer, where each host's profile last logged in. A stored
  password, a jump host's included, is not sent to a new address or port
  until you confirm it: a connect asks in the pane, the automatic
  reconnect stops (and says why) when the address changed while it waited,
  and a job skips the host with the reason. A login with a private key or
  the SSH agent goes on, as it gives the device nothing it can use again;
  the host-key card then says where the host was (it shows only when that
  address's key is not trusted yet). A host new to this computer (a file
  a pull added) asks before its first stored password, and a host edited
  outside the app since this computer first saw it asks like a moved one;
  confirm in the app (the pane, or the card at the bottom of the window),
  or, on a computer without it, with `enodix-cli logins accept`, which
  shows the same list (control and invisible characters made visible) and
  asks on the terminal, or with nobody to ask takes only the digest of the
  exact list it confirms (no option confirms whatever waits). The digest
  binds a yes to a listing, not to a person: a program running as your
  user can list and accept as well, as it can write the app's data
  folder, so same-user code is outside what this protects against. It is
  refused while the app runs (detected by the app's credential agent), in
  a script job, and at a folder not approved on this computer.
  A typed password
  goes where you typed it; reconnecting by hand later with the same typed
  password asks first when the address changed. Confirming keeps only the
  address you were shown: if the workspace changes again before you
  click, nothing is kept. A yes for a typed password is none for the
  host's profile, which goes on waiting for its own. `enodix-cli` hands a script no password whose
  host moved, and its tunnels refuse such a jump host. A workspace that
  writes the id of another workspace you use reaches that workspace's
  profiles only once you approve its folder (see "Where logins are kept").
  Its serial ports are only
  ever port names (`COM3`, `\\.\COM3`, or a terminal device under
  `/dev/tty*`, `/dev/cu*`, `/dev/pts/` or `/dev/serial/`, at most 256
  bytes): a network path or any other file is refused, as Windows would
  otherwise sign in to the server a network path names. So are the
  terminals that are no serial ports: `/dev/tty` (the terminal the app was
  started from), the virtual consoles `/dev/tty0`, `/dev/tty1` and so on,
  and `/dev/pts/ptmx`. Read a workspace you did not write before
  you use it, as you would a script.
- **Files from a device.** A file is downloaded under the name the device
  gives it. In the Files tab a name that could leave the folder you chose
  (`..\`, a drive, `\\server`) or that Windows cannot hold is refused:
  rename it on the device first. So is a name with a character that shows
  as nothing or turns the text around (U+202E can make `cfg.exe` read as
  `exe.gfc`). ZMODEM and YMODEM receives skip such a file by the same rule
  and list it, and the TFTP, SFTP and FTP servers refuse it. A name that
  begins with a dot, as the settings of a shell do, is saved by a ZMODEM
  or YMODEM receive with `_` before it.
- **What a device sends with ZMODEM, YMODEM or XMODEM.** Only you start a
  receive, but then the device decides what comes. A receive takes 1 GiB
  and 100 files and asks before more; a file of no stated size, as every
  XMODEM one, ends the transfer past that and is removed. 16 MiB are kept
  free on the disk. Files of a batch that came whole before stay in the
  folder you chose.
- **The TFTP server while it runs.** TFTP has no login and no
  encryption. Whoever can send from an allowed address (or any address,
  if you ticked it), forged or not, can fetch every file of the served
  folder, and, if you let devices send files, add files to it (never
  replace one; at most 1 GB and 200 files); anyone on the path sees what
  is carried. Serve only what
  the devices need, and stop it when they have it.
- **The SFTP server while it runs.** Whoever has the login shown in its
  panel and reaches it from an allowed address can fetch every file of
  the served folder and, if you let devices send files, add files to it.
  Its host keys are new at each start, so the device's warning about a
  changed key is expected: compare the fingerprint the panel shows. A
  device that only speaks legacy SSH algorithms cannot use it.
- **The FTP server while it runs.** FTP is not encrypted. Whoever is on the
  network path reads its login and every file it carries, and can change
  them on the way; with that login, from an allowed address, they can
  fetch every file of the served folder and, if you let devices
  send files, add files to it. Serve only what the devices need, check an
  image on the device before it boots it, and stop the server when they
  have it.
- **Tunnel and forward ports.** While a script's tunnel runs, or a
  session's or a Port forwards tab's forward is open, anyone on this computer can use its ports
  (see above). A port where enodix logs in to the device asks for a login made for that run. A system ssh tab behind jump hosts listens for one
  connection only, for the moment before its client connects (see above).
- **A device or jump host you trusted wrongly.** The first connection
  shows the host key's fingerprint and asks; trusting a key you did not
  check accepts whoever answered. A `@cert-authority` line you add to the
  known hosts trusts, without asking, every host certificate that authority
  signs for the hosts its patterns name: anyone holding its private key can
  stand in for those hosts. A `@revoked` line refuses its key (a host key,
  a certificate's key or an authority) for the hosts it names, and the keys
  the app gives to scripts leave it out too. Entries copied from
  `~/.ssh/known_hosts` count whether their names are plain or hashed
  (`|1|…`, as `HashKnownHosts yes` writes them). When a device has keys of
  several types, the app asks for the type it already trusts first, as
  OpenSSH does, so a key type added in an upgrade is not shown as a change.
  A system ssh tab (the computer's own `ssh`, for devices that need
  outdated algorithms) is held to the same list: its client is given only
  the keys the app trusts for the host, the `@cert-authority` lines that
  vouch for it and its `@revoked` lines, and a key
  it has not seen before is shown and asked about first. Trusting a
  self-signed telnet-over-TLS certificate you did not check, or approving a
  workspace's TLS CA file, likewise accepts whoever holds that certificate
  or whatever that authority signs.
- **TLS through a tunnel.** The app checks a device's TLS certificate only
  for telnet over TLS. It checks nothing a script sends through a tunnel:
  a script that calls an HTTPS API through one must check the certificate
  itself.
- **A forgotten master password.** There is no recovery.

## How this page is kept true

The end-to-end smoke test (`scripts/smoke.mjs`) runs the built app through
everything it can do: sessions, jump hosts, files, jobs, scripts, the
Python setup, the vault, restarts. All along it watches the connections of
the app's processes and of every program they start (WebView2, the Python
it runs, `enodix-cli`, the system's `ssh`), sampled every 50 ms, and the
names WebView2 looks up and what its network log shows, and fails if any of
them reaches anything but the test's own servers on this computer. A
connection opened and closed between two samples is seen only if WebView2
made it.
