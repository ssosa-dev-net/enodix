# Credentials

Logging in to a device should not mean typing the same password a hundred
times, or writing it into a file you keep in git. A **credential profile** is
a named login (a username and a way to prove it) that lives on your computer.
Hosts only carry the profile's *name*, so the workspace can be shared with
your team while everyone keeps their own secrets under the same name.

![The Logins view, with profiles, secrets and where they are kept](../images/credentials.png)

Open the view from the rail (the key icon) or with Ctrl+Shift+L.

## What a profile holds

A profile has a name, a username and one way to log in:

- **Password**: a username and password.
- **Private key**: the path to a key file, and its passphrase if it has
  one. The key stays in its file where you keep it; the profile only
  remembers where it is. An OpenSSH certificate beside it, named as
  `ssh-keygen -s` names it (`id_ed25519-cert.pub` for `id_ed25519`), is
  offered first, as `ssh` does: a server that trusts the authority that
  signed it lets you in without knowing the key. If the server refuses the
  certificate, the key is tried on its own. If the key is encrypted and
  you leave the passphrase out, the app asks for it when you connect (see
  below).
- **SSH agent**: use the keys of the SSH agent running on this computer
  (the one `SSH_AUTH_SOCK` names, or on Windows the OpenSSH agent or
  Pageant), and the certificates it holds. Nothing is stored and the
  private keys never leave the agent. A security key added to the agent
  (`ssh-add` with its key file) works too, and then the agent asks for
  the touch. To use its key file without an agent, see
  [Security keys](#security-keys).

  An agent may hold more keys than a device lets you try (three, on many
  network devices), and each wrong try is a failed login in the device's
  log. Under **Key**, pick the one this profile uses from the agent's list
  (its comment, its type and its fingerprint). It is tried first, with the
  certificates the agent holds for it before it; the others follow in the
  agent's order. Tick **Only this key** to try it and no other: if the
  agent does not hold it, the login fails at once, without reaching the
  device. A failed login says how many keys were tried.

  The key you pick holds outside the app's own SSH too. A host opened with
  the system's ssh client is given the key's public half (`-i`, with
  `IdentitiesOnly=yes` for **Only this key**), so OpenSSH asks the agent
  for that key alone, or first. Scripts and the Python bridge (Nornir,
  Netmiko, NAPALM's Netmiko-based drivers, host enrichment) give paramiko
  that key alone, or first; scrapli gets it alone with **Only this key**.
  With **Only this key** and a key the agent does not hold, those hosts get
  no login, as in the app, and so do the libraries that cannot be held to
  one key (in scripts, NAPALM drivers that do not go through Netmiko, such as
  Junos).
  Scripts are given the key itself, never a certificate the agent holds
  for it, and a key named by a certificate's comment alone is not found
  there.

Any profile can also have an **Enable secret**, for devices that ask for a
second password when you go into privileged mode. Jobs use it to answer that
question, and scripts get it with the rest of the login (see below).

A password, a key's passphrase and an enable secret can each stay in your
team's secret manager instead of on this computer; see
[Secrets kept in a secret manager](#secrets-kept-in-a-secret-manager).

Profile names are matched ignoring case, and each workspace has its own set:
`core-login` in one workspace is unrelated to `core-login` in another.

## Create a profile

1. Open the Logins view and click **New credential profile** (the plus
   at the top), or **New profile** if the list is empty.
2. Type a **Profile name**, for example `core-login`, and the **Username**.
3. Choose how to log in under **Log in with**: **Password**, **Private
   key** or **SSH agent**, and fill in what that choice asks for.
   **Browse…** helps you pick a key file.
4. Add an **Enable secret** if you want one, then click **Save**.

To change a profile, use the pencil beside it. Secrets you leave blank keep
what is stored (the field says **Unchanged**), so you can fix a username
without retyping the password. Tick **The key has no passphrase any more** or
**Remove the enable secret** to take those away. The trash can deletes a
profile, after asking; hosts that used it will ask for a login again.

## A key with no stored passphrase

If a **Private key** profile has no passphrase and the key file is
encrypted, connecting asks for it over the terminal (or the Files tab). The
field is hidden as you type, and the card says which try this is: three
tries, then the login stops; **Cancel** stops it at once. Two boxes say
what to do with a passphrase that opens the key:

- **Remember until the app closes** keeps it in memory, by key file, so the
  next connection with that key asks nothing. Closing the app forgets it.
- **Save in the profile** stores it with the profile's other secrets (the
  keychain or the vault), as if you had typed it in the profile form. It
  goes into the profile that connection used (for a jump host, the jump
  host's profile) and no other, even if another profile names the same key
  file; if you opened another workspace meanwhile, nothing is saved. If it
  cannot be saved (the vault is locked, say), the terminal says so and the
  login goes on.

With neither box ticked the passphrase is used once. A remembered passphrase
that stops opening the key (you changed it) is asked for again.

The app's own questions are marked **This app asks** and have an accented
frame: the key's passphrase (it opens the key on this computer and is never
sent anywhere), the vault's master password when a terminal or the window
asks for it (it stays on this computer), and the login the app asks for
when a host has no stored one (the card says "Your answer is sent to
<host>", and its button reads **Send to <host>**).

A question the device (or a jump host) asks during its login never has that
mark or frame. Its card starts with a line naming the host, such as
"10.0.0.1 asks; your answer is sent to it.", which stays in view as the card
scrolls; the device's own words are quoted below it, labels included, and
the button reads **Send to 10.0.0.1**. Whatever the quoted words say, the
answer goes to that host: a device can call its question "Key passphrase" or
say the vault is locked, so never type a passphrase or the vault's password
into a card that names a host as the one asking. The app shows at most a few
lines of a device's instructions, and a device that asks more than 16
questions in one round fails the login.

Jobs cannot ask. A host whose key is encrypted with no stored passphrase is
**skipped** in the pre-flight list with that reason, unless you gave the
passphrase in this run of the app (connect to the host once in a terminal
and tick **Remember until the app closes**). A [schedule](jobs.md#schedules)
and `enodix-cli` do not have that one: save it in the profile for them.

## Secrets kept in a secret manager

If your team keeps its device passwords in 1Password, Bitwarden, HashiCorp
Vault or `pass`, a profile can say where the secret is instead of holding a
copy. When a login needs it, the app runs the manager's own command line
client on this computer, reads the secret from it, logs in and wipes it.
Change the password in the manager, and logins use the new one, at the
latest 30 seconds later.

1. Install the manager's client and sign in to it as its makers describe
   (the table below). The app does neither for you.
2. In **Settings**, **Secret managers**, check that the client was found:
   the section shows the full path of the program that will run. If it is
   not on your `PATH`, or you want another one, type its full path or click
   **Browse…**. **Check again** looks once more after you install one.
3. In the profile's form, set **Password kept in** (or **Passphrase kept
   in**, **Enable secret kept in**) to the manager, say where the secret is,
   and save. The list then says, for example, "password in 1Password".

| Manager             | Client   | What you write in the profile                                                                                                          | Signing in                                                                                                                                                                      |
| ------------------- | -------- | -------------------------------------------------------------------------------------------------------------------------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| **1Password**       | `op`     | The secret reference, `op://vault/item/field` (**Copy Secret Reference** in 1Password), and the account if you use more than one        | In the 1Password app: Settings, Developer, the integration with 1Password CLI. It then asks you to approve in its own window                                                       |
| **Bitwarden**       | `bw`     | The item's id, or its whole name if only one item has it, and the field: `password`, `notes` or the name of a custom field                             | `bw login` and `bw unlock`, and the session key it prints set as `BW_SESSION` for your user before the app starts. Whoever can read that variable can read your Bitwarden vault |
| **HashiCorp Vault** | `vault`  | The path with its mount (`secret/network/core`) and the field                                                                          | `VAULT_ADDR` set for your user, and `vault login`                                                                                                                                 |
| **pass**            | `pass`   | The entry (`network/core`); its first line is the secret                                                                               | Its key unlocked by `gpg`, which must be able to ask in a window of its own. Linux and macOS only                                                                             |

These were written from each manager's documentation. They have not been
tried against the real clients yet.

**While it asks.** A manager may want you to unlock it, approve the request
or touch a key. If it takes more than a moment, a card at the bottom right
says which manager is asked, for what and for which profile, and the
terminal says so too. **Stop** ends the client; the logins that wait for it
fail and say so. A client that has not answered after 60 seconds is ended.

**How often it is asked.** Logins that need the same secret at the same time
share one question. A job asks once for each secret, however many hosts use
it, and forgets it when the job ends. Outside a job the secret is held in
memory for 30 seconds after it is read, so that opening several hosts in a
row, or a jump host and the device behind it, asks once. A password you
change in the manager within those 30 seconds is not seen until they are
over, unless a device refuses the old one: then the next login asks again.
That holds for SSH logins (also when the device hangs up instead of
answering, or you give up at its question) and for the enable secret of a
backup on login. After a refusal over telnet or a serial line, or one that
`enodix-cli` or a script of your own met outside a job, wait the 30 seconds.
Locking the app's vault and closing the app drop it at once. It is written
nowhere.

**Where it works.** Sessions, jump hosts, Port forwards and Files tabs, jobs,
tunnels, scripts and `enodix-cli`, as with any other profile. Three cases to
know:

- A scheduled run (`enodix-cli` with `--scheduled`) gives the client 30
  seconds. If it was waiting for a person, the host fails and the reason
  says that. Use a manager that answers by itself there: a 1Password service
  account, or a Vault token the task has. Without `--scheduled`, a run
  counts as you being there: the client has 60 seconds, and while the app is
  open the app asks, with its card.
- A session that drops and reconnects asks the manager again, which may
  show you its prompt. With **Reconnect automatically** it asks only once the
  device answers, so you get no prompt while the device is still down. If the
  manager then gives nothing, the session stays closed until you reconnect
  it. A first connection and a reconnect by hand ask at once. Two cases still
  ask while the device is down:
  - The login of a jump host is in the manager too. The app cannot tell
    whether the device behind it is up without logging in to the jump host,
    so tries more than 30 seconds apart can each ask for the jump host's
    login. If nobody answers in time, the tries go on, whether the 60 seconds
    run out or the manager itself stops waiting first. If you turn the
    request down or click **Stop**, they end.
  - A serial console: nothing shows whether the device behind the port is up.
- A device with SCP only logs in again for each transfer, so its manager
  may ask again when transfers are more than 30 seconds apart.

**When it fails**, the session, the job's host or the tab says what to do:
install the client, sign in, unlock it, check the reference. What the client
printed is never shown, as it may hold a secret; if the reason is not
enough, run the client yourself. If that works and the app does not get the
secret, look for settings that lead into the workspace's folders: the client
is started without them (a `GNUPGHOME`, for example) and finds no program
there.

A connection to a jump host that is [kept and used
again](sessions.md#shared-connections-to-jump-hosts) is not a secret that is
held: the manager's secret goes after its 30 seconds, while the connection it
logged in stays open. Until that connection closes, the next session through
the jump host asks the manager nothing for it.

Your choice of manager, program and reference stays on this computer, with
the profile. A workspace cannot set or change any of them, and a secret from
a manager waits for the same yes as a stored password when a host is new or
[its address changes](#when-a-hosts-address-changes).

## Use a profile on a host

Give the host (or its folder, to cover every host in it) a **Credential
profile** in its details. The setting is inherited like the others: a host
uses its own, else its folder's, else the next folder up. Setting it once on
a top folder logs in to everything under it.

In a host file it is one line:

```yaml
name: mad-core-1
address: 198.51.100.11
credential_profile: core-login
```

The same setting works for a folder in its `_folder.yaml`. The name can be
one you have not created yet, which is the next section.

## Security keys

A YubiKey or another FIDO2 security key can hold the key you log in with.
`ssh-keygen -t ed25519-sk` (or `ecdsa-sk`) makes one: the file it writes,
`id_ed25519_sk`, only works together with the security key it was made on.
Choose **Private key** in the profile and give that file. A certificate
beside it (`id_ed25519_sk-cert.pub`) is offered first, as for any key.

When you connect and the device accepts the key, the pane says that it waits
for you to touch the security key. A Files or Port forwards tab says the same
in a line of its own, with **Cancel**.

- **On Windows** (Windows 10 version 1903 or later) the Windows Security
  window opens. It asks for the security key, its PIN if it needs one, and
  the touch; the app never sees the PIN. On Windows 10, `ecdsa-sk` is the
  safer choice: `ed25519-sk` has not been tried there.
- **On Linux** the app uses the helper that comes with OpenSSH 8.2 or later,
  `ssh-sk-helper` (part of the `openssh-client` package on Debian and
  Ubuntu). If the security key needs its PIN, the app asks for it. The PIN
  is used for that login only and is not kept.

You have 100 seconds for each login: its turn, the PIN and the touch
together. After that, or when you cancel, the login ends. A terminal then
offers a password login for that connection.

On Linux the security key itself may stop waiting for the touch sooner, some
after 10 to 30 seconds. OpenSSH's helper then gives the same answer as for a
missing or wrong PIN, so the app cannot tell which it was. It asks for the
PIN, or, if you typed one already, says that the PIN was refused or the key
not touched in time. If your security key has no PIN, cancel, connect again
and touch it.

Each login needs its own touch:

- Hosts opened together ask one after the other, and each message names its
  host. The wait for the ones before counts in the 100 seconds, so open a
  few at a time.
- A jump host whose profile uses a security key asks once, and the message
  names the jump host. What you open through it after that goes over the
  [shared connection](sessions.md#shared-connections-to-jump-hosts) and asks
  for no touch there. With sharing off, each connection through it asks.
- An automatic reconnect asks again. Sessions that come back through the same
  jump host ask for one touch between them.
- A device that only offers SCP opens a new connection for each transfer,
  so each transfer asks.

Where nobody can be asked, the key is not used:

- **Jobs**, config backups and saved jobs leave the host out and say why. If
  the key is a jump host's, the hosts behind it can run once you are logged in
  to the jump host: open a session through it, or use **Log in to … now**
  [in the job's list](jobs.md#hosts-behind-a-jump-host-that-asks), and touch
  the key. If the key is the host's own, it stays out.
  A backup on login still runs, over the session you just opened; if the
  device allows no second channel there, it fails rather than ask for
  another touch.
- **Tunnels for scripts** never ask for a touch. Those of a script job that
  the app started go through a jump host with a security key over the
  connection the app has open; anywhere else (`enodix-cli` on its own, a
  [schedule](jobs.md#schedules)) they do not go through it.
- **Scripts and the Python bridge** cannot use the key file. Give those
  hosts a profile with another login.

A key made for something other than SSH (its application does not start with
`ssh:`) is refused before anything connects.

## What you are asked at the first connection

- **The host has a profile that exists here**: it just connects.
- **The host names a profile you have not set up on this computer** (a
  colleague's workspace, say): the window shows the profile's name and asks
  for the login. Fill it in and click **Save and connect**; it is kept for
  next time. **Log in once without saving a profile** connects without
  keeping anything. Profiles a workspace names that are missing here are
  also listed in the Logins view, marked with a warning, with a
  **Set up…** button.
- **The host has no profile**: the login is asked at every connection
  (**Username** and **Password**, then **Connect**). To keep it, name a
  profile in the host's **Credential profile** setting.
- **The profile uses the SSH agent and the agent does not work**: the
  window says why (no agent running, no keys, the device accepted none of
  the N keys tried, or the key the profile names is not in the agent) and
  offers a password login for that connection. It does the same when a
  [security key](#security-keys) did not sign.

The first time you reach a device you will also be asked about its host key:
**Trust once**, or **Trust and remember**. Check the fingerprint with the
device before you trust it.

## When a host's address changes

The host file says where a host is, so a pulled change (or an edit by
anyone who can write the workspace) can point a stored login at another
machine. The app remembers, on this computer, where each host's stored
login last went and with what: the address and port, the proxy, whether
over TLS, the way (SSH, or a telnet or serial login answered from the
profile), the profile and, for telnet in clear, the jump hosts on the way. A
change in any of them is asked about as a
changed address is:

- **A profile with a password** (or an enable secret) asks before it is
  sent to the new address, in the pane: "r1 was 10.0.0.1 and is now
  203.0.113.9". **Stop** sends nothing; **Send it there** connects and
  remembers the new address, so it is not asked again. A jump host's
  profile is checked the same way.
- **A profile with a private key or the SSH agent** connects without asking
  (the device gets nothing it can use again), and the host-key card says
  where the host was when it asks about the new address's key. Should a login
  there send a secret later (you turned **Enter enable mode** on, or the
  profile has a password now), that one asks first.
- **The automatic reconnect** stops when the address, or the jump hosts on the
  way, changed while it waited, and says why; press Enter to connect, and be asked as above.
- **A password you typed** for a session, or in a Files or Port forwards
  tab, is asked about the same way when you reconnect by hand after the
  host's address changed. The yes is for
  that password only: the host's own profile, if it has one, still asks
  before its first login there. A login typed in the form of a host that is
  at another address by the time you press **Connect** is not sent: connect
  to it again, and the form names the new one.
- **A job** skips such a host, with the reason: connect to it once from the
  Hosts view, or confirm it in the card at the bottom of the window.
- **A telnet or serial login answered from the profile** (the host's
  **Answer the login** setting) is checked the same way, by its own place:
  the telnet address and port, or the serial port ("sw1 was the serial port
  COM3 and is now the serial port COM4"). Telnet in clear has nothing that
  proves the device at the other end, so its jump hosts count too: one added,
  replaced, moved or removed asks first. Its place is kept apart from the
  host's SSH one, so reaching a host both ways is no move. The checked
  place is where the session connects: through a console server with a
  login of its own, the stored username and password go to the console
  server, and the device behind it asks its own questions, which are left
  to you. A password question that does not follow the username the
  session answered (a console left at `enable`) is never answered. With
  **Enter enable mode** on as well, the profile's enable secret counts as
  a stored secret too: a changed place asks first even for a profile that
  logs in with a key or the agent. A
  banner line that is only `Password:`, followed by a pause of more than
  a quarter of a second, looks like a question (see
  [sessions.md](sessions.md)).

- **Another profile** on the same host asks before its password goes: "r1
  at 10.0.0.1 logged in with the profile lab and would now be sent the
  login of the profile prod". A profile you choose in the app (the host
  editor, a folder's settings, a setting written to several hosts) is your
  choice and asks nothing; the same change in a pulled file asks.
- **Another way**: a host that only ever logged in over SSH asks before its
  password is answered over telnet, at the same address or another ("r1 was
  over SSH at 10.0.0.1 port 22 and is now over telnet at 10.0.0.1 port 23").
- **TLS turned off** asks whatever the port ("r1 was 10.0.0.1 port 992 over
  TLS and is now 10.0.0.1 port 992 in clear"), and the automatic reconnect
  never goes on in clear. TLS turned on asks nothing.
- **A host this computer has not seen** (a host file a pull added, or one
  renamed outside the app) asks before its first stored password: "evil at
  203.0.113.9 is new on this computer: the login of the profile prod has not
  gone to it from here before". The question also says when the login goes
  over telnet, and through which proxy. The first time a workspace is opened here,
  its hosts are taken as they are: the app remembers what each one is then
  (its address and port, the way, TLS, the profile it names), and the same
  for each host you add in the app (a new host, an import, a quick
  connection saved); the ones you rename or move in it keep theirs. A host
  edited outside the app before its first login asks too ("r2 was 10.0.0.2
  when this computer first saw it and is now 203.0.113.9; it named the
  profile lab then and would now be sent the login of the profile prod"),
  and so does one removed and added again outside the app.

A card at the bottom of the window says how many stored logins wait;
**Review** lists them, grouped by profile, each saying what changed. Open
a profile's list to see its hosts; **Send it to N hosts** then confirms
the list as you opened it (and only that: a host added or changed since
still waits); **Not now** leaves them asking. A pull that adds a hundred
hosts is so answered in one click per profile, rather than one connection at
a time. Until then a job leaves such hosts out with the reason, and
`enodix-cli credentials` refuses them.

Places remembered by versions before this check (which did not record the
profile) ask once, in the same card, saying the profile was not recorded.
The hosts of such a workspace that never logged in here are taken as they
are on the first open after the update, and ask nothing. A host whose
login with a private key or the SSH agent has nothing to compare with
logs in without a question, as it gives the device nothing to keep.

## A copy of a workspace

A workspace's profiles are kept under the id in its `_workspace.yaml`. A
copy of the folder, or another workspace that writes the same id, would
reach them. The first folder an id is opened from may use its profiles;
the same id opened from another folder shows a card at the bottom of the
window: **Use them here** lets that folder use them from now on, **Not
now** leaves its hosts asking for the login as if no profile were set up,
and its named secrets cannot be read or changed from there.
To make a copy a workspace of its own instead, delete its
`_workspace.yaml`.

## Named secrets

A **named secret** is a name and a text value, such as an API token for your
inventory system. Scripts ask for it by name instead of having it written in
the script.

Under **Secrets** in the Logins view, click the plus, give it a **Secret
name** and a **Value**, and **Save**. Only the names are shown afterwards; the
pencil replaces a value and the trash can deletes the secret.

A secret that logs in to a proxy (`username:password`, named by a host's
**Proxy login** setting) must be marked as one: tick **A proxy login** when
adding it, or the **Proxy** box beside it in the list. Only a marked secret
is ever sent to a proxy; leave tokens and keys kept for scripts unmarked, so
a workspace that names one as a proxy login (a pulled change, say) gets a
refusal rather than your token. The mark is kept on this computer, and
deleting the secret removes it. The first time a proxy login would go to a
proxy, the app asks first, naming the proxy.

## Where they are kept

By default profiles and secrets go into **Windows Credential Manager**, for
your account on this computer; on **Linux**, into your desktop's **Secret
Service** (GNOME Keyring or KWallet, normally the login keyring). Nothing to
set up.

The first time you save a password, a passphrase or an enable secret in a
profile, the app asks where your logins should be kept: in **This computer's
keychain** or in **The vault…** (below). It asks once, and not if you had
profiles before this question existed. A copy of the app with a data folder of
its own (`ENODIX_DATA_DIR`) has its own logins, and asks for itself. **Back** returns to the form and
chooses nothing.

A profile whose secret is in a secret manager is kept there too, with the
reference in place of the secret.

If you prefer, the **vault** keeps them in one encrypted file behind a master
password you choose. The line at the top of the Logins view says which
store is in use: kept in the keychain, kept in the vault (unlocked or
locked).

An administrator can require the vault for everybody on a computer, and say
when it locks at the latest ([A policy for everybody on a
computer](policy.md#the-vault)). While the vault is off there, the logins in the
keychain are listed, but not used, and none can be saved. **Turn on the vault…**
moves them into it.

On **Linux** without a Secret Service (a headless or SSH session, WSL, a
desktop without a keyring), the Logins view says "No keychain is
available here" and why, and the vault is the only store: it must be on
before a profile can be saved. The first time you save one, the app
explains this and offers **Turn on the vault…**; what you typed is kept
meanwhile.

### Turn the vault on

1. Open **Settings** (Ctrl+,) and find **Vault and secret managers**. The gear beside the
   status line in the Logins view takes you there too.
2. Click **Turn on the vault…**.
3. Type a **Master password** twice and click **Turn on**.

The app moves every profile and secret of every workspace out of Credential
Manager into the vault. The master password is written nowhere. If you forget
it, nobody can recover what is in the vault. The same section lets you
**Change the master password…** and **Turn off the vault…** (everything moves
back to Credential Manager).

A copy of the app with [a data folder of its
own](install.md#a-data-folder-of-your-own-portable-installs-separate-profiles)
moves its own logins only. When Credential Manager also holds logins of the
installed app, the form says how many and asks: **Leave them there** (chosen
as it starts), or **Move them into this vault too**, after which the
installed app no longer finds them: turning this vault off later puts them
back for this copy only. One that has the same name in both with another
value stays in both places. Unlocking the vault later never takes any.

### When a login is in two places

An older vault file can come back: you restore a backup, or a synced folder
brings one from another computer. If you had turned the vault off meanwhile
and changed a password, the vault and Credential Manager now have different
values for the same login. The app cannot tell which is right, so after you
unlock the vault a card at the bottom right asks: **Choose which logins to
keep**. For each it names the workspace, both usernames and in what the two
differ. It never shows a password.

Pick **The vault's** or **The keychain's** for each, or **All from the
vault** or **All from the keychain**, then **Keep the chosen**. The one you
keep stays in the vault, and the other is deleted.

Until you choose, the app uses neither: a host with that login does not
connect with it, and says why. Both stay where they are. **Later** puts the
card away until the next unlock; the same question is in Settings,
Vault all the while. The vault cannot be turned off before you chose.

If Credential Manager (on Linux, the keyring) cannot be read just when such a
vault is unlocked, the app cannot know whether it has newer logins. The card
says so, and no login of the vault is used until then. Unlock the keyring and
press **Look again**, or press **Use the vault's** to use them as they are.

A login that only Credential Manager has is moved into the vault. If the app
says that the vault file is older than the one this computer last saw, the
login stays in Credential Manager too, so that it is not lost when you put the
newer file back. It is removed there once the vault has it for good: you chose
**Use this file as it is**, you saved a change, or the newer file is back.

### Two copies of the app

Two copies of the app can have the same vault unlocked. A password saved in one
is used by the other at its next login, and a profile you edit keeps what the
other copy changed in it. If one changes the master password, the vault locks in
the other.

### Locking and unlocking

With the vault on, the app asks for the master password when it starts, on an
unlock screen before anything else. If you cannot remember the password,
**Start over** on the unlock screen deletes the vault and every profile and
secret in it, after asking. Your workspaces are not touched, nor is what the
system's keychain has of its own: if an old vault file came back after you had
turned the vault off, the logins you used since are there again.

To lock it again while the app runs, click **Lock** beside "Vault unlocked" in
the status line, or choose **Lock the vault** in the palette (Ctrl+K). To have
it lock itself, set **Lock the vault after … minutes without input** under
Settings, Vault (0, as it starts, is never; time the computer spends
asleep counts). **Lock when the computer locks or sleeps**, beside it and on as
it starts, locks the vault when you lock the computer (Windows+L) or it goes
to sleep or hibernates, on Windows and on Linux (through logind, which GNOME,
KDE and most desktops tell when they lock; on a system without it the app
cannot tell). It locks when the computer locks, not when a screen saver
starts. On macOS it does not lock with the computer yet. When the app cannot
hear the computer lock (macOS, a Linux system without logind, Windows
refusing its notifications just after you log in), a note beside the option
says so and offers **Lock after 15 minutes** without input instead. Locking wipes the master key and the profiles and secrets read
from the vault from the app's memory, and drops the passwords it keeps to log
in again later: for session reconnects (telnet and serial login answers and
the backup on login too; a reconnect made after the lock backs up nothing), for
the job pre-flights on screen
(plan the job again), and for Files tabs on devices with SCP only (the tab
offers **Unlock**). Scripts are told the vault is locked. Your open sessions
stay connected. A session waiting for you when the vault locks (its host-key
card or key passphrase) ends if it would send a stored login afterwards, and
a key passphrase given after a lock is not remembered. When a session ends, its reconnect asks for the master
password first if its login is a stored profile, and asks for the password
again if you typed it. **Unlock** in the status line (or **Unlock the vault**
in the palette) types the master password again.

What a lock does not reach: an open connection keeps the login it logged in
with until it ends; a job already running finishes the hosts it has
connected to (the hosts still waiting their turn lose their logins and fail,
saying the vault was locked: run the job again after unlocking); the tunnels
the app opened for a script job go on over what is connected, and the app logs
in for them no more; the tunnels of an `enodix-cli tunnel` you started yourself
run in its own process, which keeps what it read until it ends. A computer that loses power, or sleeps
without telling the app, does not lock the vault first.

## How scripts get logins

Python scripts never need a password written in them. The `enodix` Python
package asks the running app for a host's login or a named secret by name.
A script the app runs as a job gets only the logins of the job's hosts:
the app gives the job a token and checks that whoever asks with it is one
of the job's processes. Any other program (`enodix-cli` or a Nornir script
you start in a terminal) gets nothing until you say yes: the app asks in
its window, naming the program's file and, for your information, the
program the system says started it. **Allow** hands the program a key that
answers its later requests for the open workspace's logins with no
question, until you take it back, the app closes, or 8 hours pass. A
script that uses the `enodix` Python package keeps that key in memory while
it runs, so it is asked once; `enodix-cli` run by hand asks each time. Any
other program is asked again. **Refuse**, no answer within a minute, a
hidden window or a locked vault refuse that request; the next one is asked
again. The Logins view lists the yeses that still hold, and **Take
back** makes one worth nothing. The question
protects your logins only with the vault on: with it off on Windows, any
program of yours can read Credential Manager directly. Each request shows in a notice, and the Logins view
lists, under **Asked by programs**, what was asked lately, by which
program, and whether it was given; also the tunnels the app opened for a job's
script, and through which jump hosts.

The list also has the sessions you let a job's script into (see
[Python scripts as jobs](jobs.md#python-scripts-as-jobs)). Each has one line, however often the script
uses it: the program, the job, the session's host, and whether the script has
read or typed there. What the script was refused about your open sessions is
listed below that, with the reason and how many times. The text a script sends
or reads is never in the list. A program that shows a job's token from outside
that job is refused, and shows in a notice.

If the app is not running, `enodix-cli` reads
Credential Manager itself, or asks for the master password on the terminal
when the vault is on. Nothing is written to disk. See
[the Python guide](../../python/README.md) for how to load the inventory with
logins, and [trust.md](../trust.md) for exactly how the login travels and who
can ask for it.

## Where to read more

[trust.md](../trust.md) is the full story: the names of the Credential
Manager entries, how the vault is encrypted, which files are plain text, and
what the app does not protect against. In short: only the vault is encrypted
by the app; anything running as you can still ask for the open workspace's
logins while the app is open (and is shown doing so), and can read the
system keychain itself.

## Limits

- A version of the app from before secret managers cannot read a profile
  that uses one. With the vault off, that profile is missing there and its
  hosts ask for the login. With the vault on, the older version cannot open
  the vault at all and calls its contents damaged; nothing is lost, and the
  newer version opens it. Before going back to an older version with the
  vault on, delete those profiles.
- On Windows only an `.exe` client is run. Bitwarden's client installed with
  npm is a `.cmd` file and is refused: install the native program.
- A custom Bitwarden field named `password` or `notes` cannot be reached:
  those names mean the item's own.
- Profiles and secrets belong to this computer. They do not travel with the
  workspace, so each person on a team sets up their own.
- The first time a workspace is opened here, its hosts are taken as they
  are, and a login goes to whatever address each file gives. A host file
  this computer has not seen after that (one a pull added, or renamed
  outside the app) gets no stored password before your yes, see
  [When a host's address changes](#when-a-hosts-address-changes).
- A forgotten master password cannot be recovered.
- On a system without a keychain there is nothing to compare the vault with. If a
  keyring starts only after you unlocked the vault, a login that is different
  there is found at the next login, and the vault's was used until then.
- A vault that is not unlocked in the running app cannot be used by an
  unattended script run with no terminal; it is refused with a message
  saying so.
- The key file itself is never copied into a profile: if you move it,
  update the profile's path.
- A certificate beside a key file that cannot be read, or that is for
  another key, is passed over without a word (as by `ssh`); the key then
  logs in on its own. An expired certificate is offered, and the server
  refuses it.
- On Linux without a Secret Service in the session, the vault is the only
  store. A keyring that starts after the app is found without a restart:
  the app looks again when the Logins view opens and when a login is
  next needed, at most every half minute.
