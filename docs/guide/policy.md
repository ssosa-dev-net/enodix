# A policy for everybody on a computer

An administrator can decide some settings of enodix for everybody who uses a
computer, with a file that only an administrator can write, or on Windows with
[Group Policy](#group-policy). Nobody needs one: without it, enodix works as it
always has.

```yaml
legacy_crypto: forbidden
update_check: forbidden # or: required
session_logs: required
log_folder: /srv/session-logs # on Windows: D:\Session logs
log_syslog: tls://logs.example.com:6514
vault: required
vault_lock_minutes: 15
vault_lock_with_computer: required
agent_forwarding: forbidden
x11_forwarding: forbidden # or only: full_x11_forwarding: forbidden
port_forwards: forbidden
script_tunnels: forbidden
temporary_servers: forbidden
shared_jump_login_minutes: 60 # or: shared_jump_logins: forbidden
script_jobs: forbidden
proxy_commands: forbidden
workspace_folders:
  - /srv/network # on Windows: C:\Network
```

## What a policy can and cannot hold

**It holds** a user without administrator rights who uses the enodix the
organisation installed: in the window, with `enodix-cli`, in jobs, in schedules
and through the Python bridge. It holds against a workspace somebody else wrote
(a shared repository that turns Legacy crypto on, say) and against another data
folder set with `ENODIX_DATA_DIR`. So it is good against accidents and for
keeping computers alike, and it gives an auditor an answer.

**It does not hold** someone who sets out to get round it. It is not a security
boundary:

| Way round                                                                                                      | Why the policy cannot stop it                                                                                                                                                                 |
| -------------------------------------------------------------------------------------------------------------- | --------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| Another program: `ssh`, PuTTY, a local shell tab, a Python script                                              | enodix has no say over other programs. A script job runs as the user and can connect by itself (see [Python scripts](#python-scripts)); `script_jobs: forbidden` ends those jobs.                                                                                               |
| An older enodix                                                                                                | Versions before this one do not know about policies.                                                                                                                                          |
| A changed enodix                                                                                               | The source is public. The Windows installer installs for one user and needs no administrator, and there is a portable zip and an AppImage, so users can replace the program they run.         |
| A debugger, or a program that starts enodix with fewer rights than the user has, so that it cannot read the file | The program runs as the user, who can change it while it runs.                                                                                                                                 |
| Linux: a mount namespace (`unshare`, `bwrap`), a container, or WSL                                             | There, `/etc` is another `/etc`. In WSL the user is usually root.                                                                                                                             |
| Another computer, or a user who is an administrator                                                            | The policy counts for one computer, and an administrator can write it.                                                                                                                        |

On Windows, a program can give a drive letter such as `C:` another meaning for
one sign-in. enodix therefore asks for the computer's own drive. That has not
been tried out against such a change yet.

**What to add** when you need more:

- On Windows, install the program where users cannot write, and allow programs
  only from there (AppLocker or App Control). The releases are not code-signed
  yet, so only rules by path or by hash are possible, not by publisher.
- On Linux, install the .deb or .rpm, and use `noexec` on home folders or
  `fapolicyd`.
- Everywhere, put the rule where it can be enforced: outdated algorithms are
  best turned off on the device.

## Where the file is

| System  | The policy file                              |
| ------- | -------------------------------------------- |
| Windows | `C:\Program Files\enodix policy\policy.yaml` |
| Linux   | `/etc/enodix/policy.yaml`                    |

The place cannot be changed. On Windows it is the computer's own Program Files
folder, as Windows says it, whatever the environment variables say. The
AppImage reads the same file as the packages.

On Windows, in a PowerShell run as an administrator:

```powershell
New-Item -ItemType Directory -Force "C:\Program Files\enodix policy"
Copy-Item .\policy.yaml "C:\Program Files\enodix policy\policy.yaml"
```

Copy the file, do not move it: a moved file can keep the rights it had where it
was.

On Linux:

```sh
sudo install -d -m 755 /etc/enodix
sudo install -m 644 policy.yaml /etc/enodix/policy.yaml
```

Put the file itself there, not a link to a network share or another drive. When
the network is away, an enodix that starts cannot read a linked file and applies
no rules. It only shows a notice.

### Who may write it

Everybody must be able to read the file, and only administrators may be able to
change it.

- **Windows:** enodix looks at the file, at its folder and, where one of them is
  a link, at the folder it leads to. Neither the person who runs enodix nor a
  group everybody is in (Users, Everyone, Authenticated Users, Interactive,
  Domain Users) may be able to change them. The folders above are not looked at.
  Another account that can, such as a group of server administrators, is normal:
  Preferences and `enodix-cli policy` list it, and nothing else happens.
- **Linux:** the file and every folder above it, up to `/`, must belong to root,
  and nobody else may be able to write them. The same goes for the folders a
  link leads through.

A file that others can change still counts: its rules are applied, and a notice
says who can change it.

## Group Policy

On Windows, the same settings can come from Group Policy. `enodix-cli` writes the
template for its editor, two files, to a folder:

```powershell
enodix-cli policy template C:\Temp\enodix-template
```

Copy `enodix.admx` and the folder `en-US` with `enodix.adml` to
`C:\Windows\PolicyDefinitions`, or for a domain to the central store,
`\\example.com\SYSVOL\example.com\Policies\PolicyDefinitions`. The editor then
shows the settings under Computer Configuration, Administrative Templates,
enodix. The text is in English. Write the template anew after an update that
brings settings, and copy it over the old one.

- **Enabled** sets the rule in the name of the setting, such as "Agent
  forwarding: forbidden", or the value that you give there.
- **Disabled** and **Not configured** leave the setting to the user.

Group Policy writes each setting as a value of the same name as in the file to
the registry key `HKEY_LOCAL_MACHINE\SOFTWARE\Policies\enodix`. Another tool that
manages computers can write there directly: a text (`REG_SZ`) such as `forbidden`,
a number of minutes (`REG_DWORD`, or as text), and for `workspace_folders` a list
(`REG_MULTI_SZ`, or a text with one folder). enodix reads the key in the computer's
part of the registry only. A key below a user's own part counts for nothing, as
the user could write it.

**With a file as well**, the rules of both hold. Where both give a setting
another value (a folder, a number of minutes, `required` and `forbidden`), Group
Policy's counts. `allowed`, which **Disabled** writes, takes nothing away: a rule
in the file goes on. Preferences and `enodix-cli policy` then say for each rule
where it comes from.

Try the settings on one computer before you give them to all: run `gpupdate`
there and then `enodix-cli policy`, which shows what counts and what does not.

## The settings

Write one setting on each line, as `key: value`. Do not put double quotes
around a Windows path: YAML reads a `\` in them as the start of a special
character. A path with a `#` or a `:` in it can stand in single quotes.

| Key             | It can be                          | What it does                                                                                                                                                                                                                                                    | What it does not cover                                                                                                                                                                                  |
| --------------- | ---------------------------------- | --------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `legacy_crypto` | `forbidden`, `allowed`             | Every SSH connection of enodix, to a device or to a jump host, uses modern algorithms only, whatever a workspace says: sessions, files, jobs, tunnels and forwards. The tab with [the system's ssh](legacy-crypto.md#reaching-a-device-the-switch-cannot) is closed too. | RSA login keys (below). Telnet and raw TCP, which are not encrypted at all. A script that connects by itself; where enodix [logs in for a script](legacy-crypto.md#python-scripts), it is covered.                                                                                            |
| `update_check`  | `forbidden`, `required`, `allowed` | `forbidden`: enodix does not look for a newer version, not even with **Check now**, and installs none. `required`: it looks for one each time it starts, and nobody can turn that off. It installs nothing by itself.                                              | A version that a user, the system's package manager or your software distribution installs.                                                                                                             |
| `session_logs`  | `required`, `allowed`              | Every session to a device is logged, over SSH, telnet, raw TCP or a serial port, whatever a workspace says. A session whose log cannot be written does not start, and neither does a job that cannot be recorded ([Session logs](#session-logs)). | Local shells, the Files tab, tunnels, a script that connects by itself or that enodix [logs in for](legacy-crypto.md#python-scripts). The commands of a [back up on login](config-backups.md#back-up-on-login), which run beside the session and are in no log. What a user does with a log afterwards: the logs belong to the user who made them. |
| `log_folder`    | A full path, such as `/srv/session-logs` or `D:\Session logs`; `allowed` | Session logs and [their record](sessions.md#checking-that-the-logs-were-not-changed) go to this folder, whatever the user or a workspace chose. Each user has a folder of their own in it. | Logs written before: they stay where they are. **Copy logs to**, which stays the user's choice. |
| `log_syslog`    | A server, such as `tls://logs.example.com:6514`; `allowed` | The logs and their record are sent to this [syslog server](sessions.md#copies-of-the-logs-elsewhere) too, as they are written. Nobody can turn that off or choose another server. | A server that does not answer: sessions go on without it, and the window says so. |
| `vault` | `required`, `allowed` | Logins are kept in the [vault](credentials.md#where-they-are-kept), behind a master password that enodix asks for at every start. While the vault is off, saved logins are not used and none can be saved. Once it is on, it cannot be turned off ([The vault](#the-vault)). | Logins that the user types when a device asks, and keys in an SSH agent. How hard the master password is to guess, beyond the 8 characters it needs. |
| `vault_lock_minutes` | A number of minutes from 1 to 1440, such as `15`; `allowed` | The vault locks after so many minutes without input. A user can choose fewer, not more, and not never. | A user who has the vault off. What a [lock does not reach](credentials.md#locking-and-unlocking): open sessions stay connected. |
| `vault_lock_with_computer` | `required`, `allowed` | The vault locks when the computer locks or goes to sleep, and nobody can turn that off. | A computer that enodix cannot hear lock: a Linux system without logind, and macOS. Set `vault_lock_minutes` as well. |
| `agent_forwarding` | `forbidden`, `allowed` | No device gets the user's SSH agent ([Agent forwarding](sessions.md#agent-forwarding)), whatever a workspace says and whatever the user approved before. | An agent forwarded by another program, such as `ssh -A` in a local shell or on a device. |
| `x11_forwarding` | `forbidden`, `allowed` | No device shows its programs' windows on the computer ([X11 forwarding](sessions.md#x11-forwarding)), limited or full, whatever a workspace says and whatever the user approved before. Windows that are open stay until their session ends, and no new one opens. | X11 forwarded by another program, such as `ssh -X` in a local shell. |
| `full_x11_forwarding` | `forbidden`, `allowed` | A host that asks for `full` X11 forwarding gets none. `limited`, which keeps the device out of the user's other windows, stays the user's choice. | What [`limited` allows](sessions.md#limited-or-full): the device can still read what the user copies. |
| `port_forwards` | `forbidden`, `allowed` | No [port forward](sessions.md#port-forwards) opens: local, dynamic or remote, from a workspace or the user's own, with a terminal or in the Port forwards tab. | Tunnels for scripts, which have the setting below. The way to a device through a jump host. |
| `script_tunnels` | `forbidden`, `allowed` | Scripts get no [tunnel](cli.md#open-tunnels-to-hosts-behind-jump-hosts) to a device behind a jump host or a proxy: not in script jobs, not for **Fill in from devices**, not from `enodix-cli tunnel` and not in the Python bridge. enodix does not [log in for a script](legacy-crypto.md#python-scripts) either. | Devices that a script reaches directly. Snippets and other jobs of the app, which need no such tunnel. |
| `temporary_servers` | `forbidden`, `allowed` | The temporary [TFTP](files.md#a-tftp-server-for-devices-that-fetch-files), [SFTP](files.md#an-sftp-server-for-devices-that-fetch-files) and [FTP](files.md#an-ftp-server-for-old-devices) servers do not start. | Files copied over a session or in the Files tab, which open no port on the computer. |
| `shared_jump_logins` | `forbidden`, `allowed` | Every session, Files tab, job host and tunnel logs in to its jump hosts itself ([Shared connections to jump hosts](sessions.md#shared-connections-to-jump-hosts)). | A login that needs nobody to answer, such as one with a stored password: it is only made more often. |
| `shared_jump_login_minutes` | A number of minutes from 1 to 720, such as `60`; `allowed` | A login to a jump host serves new sessions for so many minutes, counted from the login, instead of 12 hours. The next session after that logs in again. | Sessions that are open, and the hosts of a job that runs: they go on over the connection they have. |
| `script_jobs` | `forbidden`, `allowed` | No [job runs a Python script](jobs.md#python-scripts-as-jobs) of a workspace. | **Fill in from devices**, which runs a part of enodix's own package and no file of the workspace. A script that a user starts in a shell. |
| `proxy_commands` | `forbidden`, `allowed` | enodix starts no [proxy command](sessions.md#proxy-commands), for sessions, files, jobs, forwards and tunnels, not even one the user approved before. A host behind one is not reached, and never connected to directly instead. | SOCKS5 and HTTP proxies and jump hosts, which start no program. The clients of [secret managers](credentials.md) and the local shells, which the user chooses and not a workspace. |
| `workspace_folders` | A full path, such as `/srv/network` or `C:\Network`, or a list of them; `allowed` | A workspace is opened or made only in one of these folders or in a folder below one: in the window, in `enodix-cli`, by a schedule and in the Python bridge ([What a workspace may do](#what-a-workspace-may-do)). | Who can write in those folders. A workspace that is open when the rule comes: it stays open until it is closed. |

`allowed` leaves the setting to the user, the same as leaving the line out. The
three about logs work alone or together: a folder or a server alone does not
turn on the logs of a host whose workspace turned them off. So do the three about
the vault: the two that say when it locks do not turn it on. Where
`shared_jump_logins` is `forbidden`, `shared_jump_login_minutes` has nothing to
limit.

**RSA login keys** may still sign with SHA-1 on an old server that does not
offer SHA-2, also while outdated algorithms are forbidden. A coming release will
refuse those logins under this rule; until then a session warns about each
([RSA login keys](legacy-crypto.md#rsa-login-keys)). Use Ed25519 or ECDSA login
keys to rule SHA-1 out now and to be ready for the change.

### Session logs

**The folder.** Make it before you roll the file out, on every computer, and let
each user make a folder in it: enodix makes one named after the user's account
(`alice`, or `EXAMPLE_alice` on Windows) and writes nothing beside it. If the
folder is not there, the first user who opens a session makes it and owns it,
and others may then not be able to write there.

The logs hold what devices print, so users should not read each other's:

- **Linux:** the folder enodix makes for a user is readable by that user and by
  root only. Make the one above it so that everybody can add a folder and nobody
  can remove another's:

  ```sh
  sudo install -d -m 1733 /srv/session-logs
  ```

  A folder with a user's name that another user made there first is not used:
  that user's sessions are not logged, and are refused where logs are required.
  The message says who it belongs to. Make the users' folders yourself to rule
  that out.

- **Windows:** a user's folder gets the rights that the one above it passes on.
  Let users create folders there, and pass rights on to CREATOR OWNER and to
  those who read the logs, not to Users. enodix does not check who made a user's
  folder; make them yourself if one user might make another's.

A folder on a file server works too. When it is away, `session_logs: required`
keeps users from opening sessions, so choose one that is always there, or a
folder on the computer together with `log_syslog`.

The path must be a full one for the computer that reads it. `D:\Session logs` in
a file for Linux is not applied, and a notice says so.

**The syslog server** is written as in Preferences: `tls://`, `tcp://` or
`udp://`, the server and, unless it is the usual one, the port. With `tls://`
the computer must trust the server's certificate.

**What `session_logs: required` refuses.**

- A session, before anything is sent to the device, when its log folder cannot
  be written. The tab says so. When the log's file cannot be made once the
  session is connected, or not within 10 seconds, the session ends. What the
  user types before the file is there waits for it, and so does a stored login
  that enodix types on a telnet or serial session. An SSH login comes before the
  log, as the log starts once the session is connected.
- A job, a config backup among them, when
  [the record](sessions.md#job-runs-pastes-and-approvals-in-the-record) beside
  the logs cannot be written. Every host fails with that reason, and nothing is
  sent. This goes for `enodix-cli run`, `enodix-cli backup` and schedules too. A
  job's output is kept with the run, as always, and not in a session log.

A session that is open stays open when its log stops later, on a full disk, say:
the user may be in the middle of a change. It shows **Not logging**, and it
cannot reconnect until logs can be written again. A job that runs goes on too.

A log says what its session showed. It does not stop a user from changing or
deleting it: it is the user's own file. Send the logs to a syslog server that
users cannot write to if that matters, and compare them with
`enodix-cli logs check`.

### The vault

**What `vault: required` does while the vault is off**, as it is for everybody
who kept their logins in the system's keychain (Credential Manager on Windows)
when the policy came:

- The user is told in a corner of the window, and turns the vault on under
  Preferences, Security, with a master password of their own. That moves the
  saved logins from the keychain into the vault.
- Until then the saved logins are listed and can be deleted, but enodix neither
  uses them nor saves another. A host asks for its login instead, in a terminal
  and in the Files and Port forwards tabs, and so does an open session that
  reconnects. Where nobody can type one (jobs, `enodix-cli`,
  scripts, the login of a proxy, a tab with the system's ssh), it is refused, and
  says why.
- What enodix has in memory when the rule comes goes too, as when the vault is
  locked: a job that was planned has to be planned again, and the hosts of a
  running job that still wait for their turn fail. Sessions that are open stay
  connected.

Nothing is deleted from the keychain before it is in the vault. enodix cannot
turn the vault on by itself, as nobody but the user may know the master
password.

**Schedules do not run** under this rule. Nobody is there to type the master
password, so a [scheduled run](jobs.md#schedules) never uses
the vault. Each one is kept as not run, and says why. Leave the rule out on a
computer that has to make config backups at night.

**A forgotten master password** cannot be recovered, by an administrator either.
The user can still choose **Start over**, which deletes the logins in the vault
and leaves it off. It has to be turned on again before the next one is saved.

### Agents, forwards, tunnels and servers

These rules close ways that go round the network's own: a device that borrows the
user's keys, a port that leads past a firewall, a server that nobody runs.

- **Sessions open all the same.** A host whose workspace asks for the agent or
  for port forwards connects without them, and nobody is asked. The terminal says
  that the agent is not forwarded, and each forward is listed as failed, with the
  reason. The Port forwards tab does not log in at all.
- **What is open is closed to new use** within a minute of the rule. An open
  session hands the agent out no more, although its header still says **Agent
  forwarded** until it reconnects. A forward or a tunnel that is open takes no more
  connections; those it carries go on. A temporary server stops, and what it was
  carrying ends. Connections to jump hosts that are shared take no new session,
  and close with the last one that uses them.
- **A script behind a jump host** gets no address to connect to where
  `script_tunnels` is `forbidden`: the host is listed as refused, with the reason,
  and the Python bridge never goes round the jump host or the proxy by itself.

### What a workspace may do

A workspace is often written by somebody else, in a shared repository. It can
name a script for a job and a program that carries a connection. enodix asks the
user before it starts such a program, and these rules take the question away.

**The folders workspaces are opened from** are a list, or one path:

```yaml
workspace_folders:
  - C:\Network
  - \\files\network\workspaces
```

- Everything below a folder counts too. Links and mapped drives are followed
  first, so a link inside `C:\Network` that leads to another folder does not open
  that one, and `N:\workspaces` opens where `N:` is that share. On Windows, upper
  and lower case are the same.
- Write a share as the users open it. `\\files` and `\\files.example.com` are two
  names, even if they are one server: list both if both are in use.
- The rule is as good as the rights on the folders. Where every user can write,
  any workspace can be put there.
- `~` and variables such as `%USERPROFILE%` are not known: a user could give them
  another meaning. `C:\Users` allows workspaces in the users' own folders.
- A path in the list that is no full one is left out, and a notice says so; the
  others count. When none is left, the setting is not applied.

A user who opens another folder is told which ones are allowed, and so is one
whose last workspace is not in one of them when enodix starts. The list of known
workspaces stays as it is.

A schedule for a workspace elsewhere runs nothing. As the workspace is not
opened, no run is kept either: the computer's own scheduler shows that the task
ended with an error.

### Python scripts

Where `legacy_crypto` is `forbidden`, the enodix package for Python tells
Paramiko, Netmiko and the NAPALM drivers that go through Netmiko (`ios`,
`nxos_ssh`, `iosxr`) to leave the outdated algorithms out, for scripts that use its Nornir inventory and for **Fill in
from devices** (there for `eos` too). NAPALM gets it only for the hosts whose
login the inventory gives NAPALM; a script that gives NAPALM a login of its own
adds it itself. That keeps an ordinary script to the rule by itself. It does
not stop a script that connects in another way or takes the option out again,
and it does not cover scrapli or NAPALM's other drivers
([Devices that need outdated algorithms](../../python/README.md#devices-that-need-outdated-algorithms)).

## Check a file before you roll it out

```sh
enodix-cli policy check policy.yaml
```

It reads a file anywhere, says what it decides and names each mistake with its
line. The exit status is 0 when the file is in order and 1 when it is not. It is
stricter than enodix itself: a setting it does not know is a mistake here. It
does not check who can change the file.

On a computer that has the policy, `enodix-cli policy` shows what is in force,
and `enodix-cli policy --json` gives the same to an inventory tool. The exit
status is 1 when the policy there is not applied as it should be
([The headless binary](cli.md#see-the-policy-of-the-computer)).

## When a change counts

enodix reads the file, and on Windows what Group Policy wrote, when it starts and
once a minute while it runs. A new rule holds within a minute. A rule taken out
of the policy stops within a minute and five seconds: enodix looks twice, so that
a file being replaced, or Group Policy writing its values again, is not taken for
no policy. Windows itself fetches a change of Group Policy only every 90 minutes
or so, or with `gpupdate`.

A rule holds from the next connection. Sessions, transfers and jobs that are
already connected go on, and a session that is open keeps the log it has. A new
syslog server gets the logs from then on, those of open sessions too. An open
session hands out the agent no more, and open port forwards and tunnels take no
more connections, once a rule forbids them; a temporary server stops. An open
workspace stays open and can be worked in.

When a rule about the log folder goes, a tab that logs in the policy's folder goes on
there, also when it reconnects; one that is opened anew uses the user's folder.

To end the policy, remove its folder and not only the file. While the folder is
there without a file, enodix looks twice each time it starts, and every
`enodix-cli` command takes half a second longer.

## What users see

- **Preferences** has a section **Set by your organisation**: what the policy
  decides, what is not applied and why, where the policy is and when it was last
  read.
- A setting that the policy decides is locked, with a note beside it: Legacy
  crypto and Logging in the settings of hosts and folders, Legacy crypto in a
  quick connection too, Agent forwarding, X11 forwarding, and in Preferences the update check, the
  log folder, the syslog server, whether the vault locks with the computer and
  whether logins to jump hosts are shared.
- The port forwards of a host or a folder can still be changed, as the workspace's
  files are shared, with a note that none of them opens on this computer. The
  panels of the temporary servers say that they are not allowed.
- A proxy command can still be changed in the same way, with a note that it does
  not run on this computer. A job that runs a script says that it is not allowed,
  and does not start.
- Where workspaces are chosen, the window says which folders are allowed.
- Where the vault is required and off, a card in a corner of the window asks for
  it, and the Credentials view and the form of a login say why nothing is used or
  saved. Where it is on, **Turn off the vault…** is gone.
- The minutes until the vault locks stay the user's to choose, up to the
  policy's, with a note that says how many. So does the time a connection to a jump
  host is kept.
- A device that needs outdated algorithms is refused, and the session says that
  your organisation does not allow them.
- A session that must be logged and cannot be is refused, and says which file or
  folder cannot be written and why. A job fails with the same.

Nothing of the user's own is changed. A workspace's files stay as they are,
because colleagues may share them who have no policy, and so do the user's
preferences. Both count again when the policy goes. `enodix-cli inventory` goes
on printing what the workspace says, and adds the outdated algorithms that the
policy forbids (`forbidden_algorithms`).

## When something is wrong with the file

A mistake costs only what it touches. It never closes something the policy does
not mention. The same goes for the values of Group Policy, and what is wrong with
one of the two costs the other nothing.

| What is wrong                                                                      | What happens                                                                                                                                                                                         |
| ---------------------------------------------------------------------------------- | ---------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| A setting this version does not know                                               | It is listed as not applied, with no notice: it may be meant for a later version. Check for typing errors with `enodix-cli policy check`.                                                              |
| A word a setting cannot have                                                       | It counts as `forbidden`, for `session_logs`, `vault` and `vault_lock_with_computer` as `required`. The others apply as written.                                           |
| A `log_folder` that is no full path on this computer, or a `log_syslog` that is no server | That setting is not applied: logs go where the user chose. The others apply as written.                                                                                                       |
| A path in `workspace_folders` that is no full one | It is left out, and the rest of the list applies. When none is left, that setting is not applied: workspaces open from anywhere. |
| A number of minutes that is none, or too large                       | That setting is not applied: the user's own holds. The others apply as written.                                                                                                                      |
| A tab, a missing quote, or another mistake that makes the file invalid YAML         | Each line that begins with a known setting is read by itself, and what can be read applies.                                                                                                          |
| Others can change the file, or the registry key of Group Policy                    | Its rules apply.                                                                                                                                                                                     |
| It is not text in UTF-8, it is larger than 256 KiB, or users may not read it        | An enodix that is running keeps the rules it read before. One that starts applies none.                                                                                                              |
| It cannot be read just now, and a user might be the cause                          | An enodix that is running keeps the rules it read before. One that starts goes by every rule that is `forbidden` or `required` in the table above, until it can read the file. It tries again every five seconds. |

Every row but the first shows a notice that stays until the file is put right:
in a corner of the window, and on standard error of every `enodix-cli` command.
The notice says what is wrong and where, for the user to pass on.

Save the file as UTF-8. The `>` of Windows PowerShell 5.1 writes UTF-16, and so
does Notepad when told to; enodix does not apply such a file, and says so.
