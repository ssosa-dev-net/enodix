# The headless binary: enodix-cli

`enodix-cli.exe` is a command-line companion to the app, for scripts and
automation. It has no window and does not need the app running. It prints
your inventory as JSON, hands out stored logins, opens tunnels through
jump hosts, runs saved jobs and config backups, checks the session logs, and
lets a script job drive the sessions you grant it. It is installed beside `enodix.exe` (and is in the portable
zip); on Linux the packages put `enodix-cli` on the `PATH`.

## Export the inventory

`enodix-cli inventory` prints a workspace's inventory as JSON, each host
with the settings that apply to it (inheritance resolved), its jump hosts,
folders, tags and custom fields. Credential profiles appear by name only,
and custom fields named like a secret (password, key, community, token) are
left out:

```powershell
enodix-cli inventory C:\Work\inventory
enodix-cli inventory C:\Work\inventory --folder Europe/Madrid
enodix-cli inventory C:\Work\inventory --filter "Arista in Madrid"
enodix-cli inventory C:\Work\inventory --host core-r1.yaml --host Lab/sw1.yaml
```

A host whose jump host or proxy is set but
[cannot be read](inventory.md#problems-in-files) has the reason in
`way_error` (null for the others): do not connect to its address.

Problems with workspace files are printed as warnings and do not stop the
export. It exits with 1 (and says why) for a missing workspace or an
unknown folder, filter or host, and with 2 for a command line it does not
understand. `enodix-cli --help` lists the options. A value that starts
with `-` goes after `--`, which ends the options
(`enodix-cli secret -- C:\Work\inventory -ro`), or after `=` for an option
(`--folder=-old`, `--host=-spare.yaml`).

## Get a login or a secret

It also hands out logins and opens tunnels, for scripts:

```powershell
enodix-cli credentials C:\Work\inventory Europe/Madrid/core-r1.yaml
enodix-cli secret C:\Work\inventory netbox-token
enodix-cli tunnel C:\Work\inventory --folder Europe/Madrid
enodix-cli tunnel C:\Work\inventory --folder Europe/Madrid --port 830 --port 443
```

`credentials` prints the login of the credential profile a host uses, and
`secret` a named secret of the workspace, as JSON. They come from the
running app when it is open and its vault unlocked; otherwise from the
keychain (Windows Credential Manager, on Linux the Secret Service of the
session: none in an SSH session or WSL, and it says so), or from the vault
after asking its master password on the terminal. A password is never taken from the command line or the
environment, and nothing is written to disk.

A profile whose password, key passphrase or enable secret is kept in your
team's secret manager (1Password, Bitwarden, HashiCorp Vault or `pass`) is
read there: by the running app, which shows who is asked, otherwise by
`enodix-cli` itself, which runs the manager's own command line client and
says so on stderr (`enodix-cli: asking 1Password for the password of the
profile lab`). The client is the one set in the app's settings, else the
one on the `PATH`. One run asks once for each secret, whatever number of
hosts use it, and forgets it when it ends. A manager that gives nothing
(it is locked, you are not signed in) is the reason that host is refused or
fails.

For many hosts at once, name each with `--host`:

```powershell
enodix-cli credentials C:\Work\inventory --host Europe/Madrid/core-r1.yaml --host Europe/Madrid/core-r2.yaml
```

It prints `{"format": 1, "hosts": [...]}`: one entry per host, in the order
given and once each, with `host` and either `login` (what the one-host form
prints) or `refused` (why, as the one-host form says it), the other `null`.
Each host is checked by itself, as the one-host form checks it: a host file
this computer has not seen, or one whose address, port, way, proxy or
profile changed, is refused until you confirm it (see below), while the
other hosts still get their logins, and the exit status stays 0. The app is
asked once, and the vault's master password typed once, for the whole run.
An unknown host, a host outside a script job's, or a store that cannot be
read (the app said no, its vault is locked) exits with 1 and prints nothing.

## Open tunnels to hosts behind jump hosts

`tunnel` opens a port on `127.0.0.1` for each host behind jump hosts,
through the jump chain the app would use, and serves it until its
standard input ends. It asks no host-key or login question: a jump host or
device whose key the app has not trusted is refused, with the reason in its
output.

Each `--port` adds a port on `127.0.0.1` per host for that device port
(NETCONF on 830, an API on 443, any TCP port), through the same jump
chain; its output lists them as `extra_ports`. Nothing checks that the
device listens there: a connection to a closed port is closed, with the
reason on standard error. The app does not check a device's TLS
certificate through a tunnel; the script decides how to.

In a script job that the app started, `tunnel` asks the app to open them, over
the connections to jump hosts it has already
([shared connections](sessions.md#shared-connections-to-jump-hosts)), and only
to the hosts of that job, by the way they had when the job's list was made: a
host whose address, jump hosts or proxy changed since is refused until you run
the script again. The output is the same, so your script does not change. If the app cannot (an older one, or its workspace was switched
meanwhile), the tunnels are opened by `enodix-cli` itself, as anywhere else,
and standard error says so.

With `--legacy-login`, `tunnel` also opens a port for each host with
[Legacy crypto](legacy-crypto.md) on, however it is reached, and logs in to the
device there itself, for programs that lack the outdated algorithms. Such an
entry has a `login` (`username` and `password`), made for this run: the
port takes that one and not the device's. Its `host_keys` are then the port's own, and
`device_host_keys` the device's. A host that enodix cannot log in to keeps the
entry it has without the option, with the reason as `legacy_login_error`; one
reached directly has the `status` `direct` and no port. In a script job, a login
that the app refuses is not made by `enodix-cli` either. The output holds a password:
read it from a pipe, and do not write it to a file.

`run` and `backup` log in to a jump host once for all the hosts of the run,
unless Settings says never to share. Nothing is shared between two runs, or
with the app.

## Keep the inventory in step with NetBox or Nautobot

`enodix-cli netbox` reads the devices of a NetBox (or, with `--nautobot`, a
Nautobot) and writes them as host files of a workspace. It goes one way,
from the system into the workspace, and it never deletes anything. It is not
part of the app's window: run it by hand or from a scheduler.

First keep the API token as a named secret of the workspace (**Logins**,
Secrets), say `netbox-token`. The token is never an argument, a variable or a
file, and never printed. Then look before you write:

```powershell
enodix-cli netbox preview C:\Work\inventory --url https://netbox.example.com --token-secret netbox-token --site madrid --role core-router
enodix-cli netbox apply   C:\Work\inventory --url https://netbox.example.com --token-secret netbox-token --site madrid --role core-router
```

`preview` writes nothing and prints, as JSON, what `apply` would do: each
device as `create`, `exists` (a host of that name is there), `skip` (no
name or no primary IP address) or `fail` (with the reason), the folders it
would create, and the hosts that are `noLongerInNetbox`. Each device also
has `synced`: `true` when its host carries the device's id, so
`apply --update` would rewrite it; `false` for an `exists` host that only has
the same name (never touched) and for every device that is not `exists`.
A device renamed in the system has `rename` (`from`, `to`, and `refused`
when another host of its folder already has the new name): its host keeps
its name unless you apply with `--update --rename`. Renames are never
followed by themselves: standard error lists each such host as `r1 would be
renamed r1-new (apply --update --rename follows it)`, and the summary counts
them. A `synced` host also
has `clearsOnUpdate` (`fields`, `tags`, `custom`) when `apply --update` would
clear something on it; it is shown whether or not you will pass `--update`,
and standard error says it in words. The preview ends with a `digest` of
everything it shows (also printed on standard error). A summary
and every problem go to standard error. Names and texts from the system are
shown with control characters and invisible or text-reordering characters as
`\u{..}`; a device whose name, site or address holds one is skipped, and a
tag, custom field or other text field that holds one is left out and listed
(the value the host has stays).

What a device becomes:

| NetBox / Nautobot | Host file |
| ----------------- | --------- |
| site (Nautobot: location) | the folder, and `site` |
| name | the host's name |
| primary IP (else primary IPv4, else IPv6), without its prefix length | `address` |
| manufacturer, device type's model, serial | `vendor`, `model`, `serial_number` |
| platform (its slug; Nautobot: its network driver) | `platform` (see below) |
| role (its slug; Nautobot: its name) | `role` |
| rack, position, description | `rack`, `rack_unit`, `description` |
| tags (their slugs) | `tags` |
| custom fields with a value | `custom` (a field whose name says it holds a secret is left out and listed) |
| the device's id | `custom`: `netbox_id` (`nautobot_id`) |

`apply` creates the hosts that are new. With `--update` it also gives the
hosts that carry a device's id (`netbox_id`) that device's current values,
even if the host was renamed or moved to another folder. Each host the sync
writes records what it wrote under `netbox_sync` (`nautobot_sync`): the
system's address, a short hash of each field and custom field value it
wrote, and the tags it owns. So an update also clears what the system
cleared (a tag removed, a serial number emptied, a custom field gone), but
only while the host still holds what the sync wrote: a value you changed
since is yours and stays. Tags and custom fields you added yourself, a tag
you had before the system first gave it, and every field the sync never
wrote are kept. A host written by an earlier version has no record yet: its
first update records one and clears nothing; the tags it has that the
system gives are taken as the sync's. With `--rename` an update also gives a renamed device's host
its new name (`name:` in the file; the file keeps its name and the host its
id), unless another host of its folder has that name. An apply without
`--rename` lists the hosts it left with their old name, on standard error
(`r1 would be renamed r1-new (run with --rename)`, or `(run with --update
--rename)` without `--update`, and a count in its summary when there are
any) and in its JSON as `would_rename`, each entry with only `from` and
`to`; a rename a host cannot take is not among them: the preview says why.

To apply exactly what you reviewed, as a scheduled run should, pass the
preview's digest: `apply --update --expect-digest <digest>` writes nothing
and exits with 1 when the system now answers otherwise (another address, a
new device, a removed tag) or a host it would rewrite was edited since:
preview again and review it. The digest covers what the preview shows
(whatever order the system lists the devices in) and the content of each
host an update would rewrite; it does not cover `--url` or the switches:
`--update` and `--rename` decide what of it is written. A host with the same name that
someone wrote is never replaced, and a host edited on disk since the
workspace was read is refused, as in any import. A device whose name is that
of another device's host (device 1 was renamed in NetBox and a new device took
its old name) is a `fail` that names the device the host belongs to, with or
without `--update`: rename one of them. Hosts whose device was
removed, or no longer matches the filters, stay as they are: they are listed
as `no_longer_in_netbox` for you to delete yourself.

A platform whose slug names a built-in platform with `-` or `_` told apart no
more (`cisco-ios`, `arista-eos`, `juniper-junos`, `cisco-nxos`) becomes that
platform (`ios`, `eos`, `junos`, `nxos`), so the config backup and the
other jobs find it, unless a platform of your workspace's own
(`_platforms.yaml`) answers to the slug: then it is kept for that one. Any
other slug is kept as it is.

Hosts are found again by `netbox_id` inside the `--folder` you sync into,
and anywhere else in the workspace when their record names the same system
(the same `--url`): a host moved out of the folder is updated where it is,
not created again. Inside the folder too, a host whose record names another
system is not this one's. Only the folder's hosts are listed as
`no_longer_in_netbox`. Hosts written by an earlier version have no record,
so two NetBox (or Nautobot) instances synced into one folder still share one
id namespace for them: give each its own `--folder`. `--status` takes what the system's API takes: the name for
Nautobot (`Active`), the lowercase value for NetBox (`active`).

A host file copied by hand keeps the `netbox_id` of the original. While two
or more hosts carry the id of one device, the sync cannot tell which is the
device's, so it updates none of them: the device is a `fail` that names the
files, in the preview and in the report of `apply`, with or without
`--update`. Remove `netbox_id` (and the `netbox_sync` record) from the copy.
The **Hosts** view lists such files as a [problem](inventory.md#problems-in-files)
as soon as the workspace is opened, when their records name the same system.

The filters `--site`, `--role`, `--tag` and `--status` (each can be repeated:
any of them matches) narrow the devices, with the slugs NetBox shows; for
Nautobot `--site` is its location. `--folder <path>` is the workspace folder
the site folders go into. Because a narrower filter lists fewer devices,
hosts of the sites you left out show up as `no_longer_in_netbox`: read that
list as "not in this result".

The address must be `https` (plain `http` only for this computer): the token
goes to it. The certificate is always checked; if your NetBox uses your own
certificate authority, give its PEM file with `--ca-file`. There is no way to
turn the check off. Redirects are not followed, and for `http` on this
computer no proxy of the environment is used. An answer larger than 256 MiB
in all, or whose values would take more memory than that, is an error: narrow
it with a filter.

**Known limits.** Both sides follow the documented APIs (Nautobot 2.x:
`location`, `role`, `tags`, nested objects) and were tested with made-up
answers, not a real NetBox or Nautobot. A copied host file is only noticed
while the original can be read and is among the hosts the sync looks at: if
the original's YAML is broken, the copy is taken for the device's host. A device that is not in the result of
one run is never told apart from one that was deleted.

## Check configurations

`enodix-cli check` checks the latest backup of each host against the
[configuration checks](config-checks.md) of the workspace. It reads the backups
kept on this computer and connects to nothing:

```powershell
enodix-cli check C:\Work\inventory
enodix-cli check C:\Work\inventory --folder Europe/Madrid --rule "NTP servers"
enodix-cli check C:\Work\inventory --csv > checks.csv
```

- `--folder`, `--filter` or `--host` narrow it to those hosts, and `--rule`
  (which can be repeated) to those rules. A rule that is turned off is left
  out.
- It prints how many hosts failed, passed, were not checked and are
  exceptions, then each host that did not pass with the reason. **New since
  then** marks a host that passed with the version before its last backup.
- `--csv` prints a row for each finding, `--json` everything, with `"ok"` and
  each host's `result` (`passed`, `failed`, `not_checked` or `exception`).
- It ends with 0 when no host failed, 1 when one did or a rule names a folder,
  filter, platform or host that is gone, and 2 when the command is wrong. A
  host that was not checked does not make it fail.

To check after a nightly backup, run it after `enodix-cli backup` in the same
script.

## Run saved jobs and config backups without the window

`enodix-cli run` runs a saved job of a workspace, and `enodix-cli backup`
backs up the configuration of its hosts, the way the app does, with no
window. Run them by hand, or from a scheduler for a nightly backup:

```powershell
enodix-cli backup C:\Work\inventory
enodix-cli backup C:\Work\inventory --folder Europe/Madrid
enodix-cli run C:\Work\inventory "Madrid versions"
enodix-cli run C:\Work\inventory "Madrid versions" --host Europe/Madrid/core-r1.yaml --json
```

- `run` takes a saved job by name (the **Jobs** view saves them). It runs a
  job that holds a snippet, with lines or with steps; one that holds a
  Python script is refused for now. One that sends or fetches a file runs once
  you allowed it [in the app](jobs.md#saved-jobs-that-move-files). Without a limit it runs on the job's
  own folder, filter or host; `--folder`, `--filter` or `--host` narrow it
  to those of its hosts they also name.
- `backup` backs up the hosts in `--folder`, `--filter` or `--host`, or
  every host of the workspace without one.
- Both keep the run with the app's runs (the **Jobs** view lists it) and
  the configurations in the app's config history (and its git store, if
  you set one in Settings), as if you had run them from the app. The
  workspace must have been opened in the app once, which gives it the id
  runs and backups are kept by; nothing is written into the workspace.

Nobody is asked anything while it runs, so what the app would ask is
decided up front:

- **Production hosts** are left out, with the reason, unless you add
  `--production`.
- **Guarded commands** (see [Jobs](jobs.md)): a host whose lines the
  command guard would ask about is left out unless you add
  `--confirm-guarded`, which is only taken together with `--expect-digest`
  (below): the yes is for the lines you looked at, never for whatever a
  snippet says later. A production host with guarded lines needs
  `--production` too.
- **Host keys**: only the keys the app trusts are accepted. A host the app
  has never connected to, or whose key changed, fails with the reason;
  connect to it once from the app to trust its key. Nothing is ever added
  to the trusted keys from here.
- **Logins** come as for `credentials`: from the running app, else the
  keychain, else the vault after asking its master password on the
  terminal. With the vault on and nobody at a terminal (a scheduled task
  while nobody is logged on), the run is refused before anything starts.
  While the app is running, the app asks you to give the logins out, as
  for any program. A scheduled run suits logins kept in the keychain (the
  vault off) best.
- **A wrong password**: one host is sent a credential profile's password
  first. If it refuses it, the other hosts with that password are not tried,
  as in the app ([Jobs](jobs.md#a-wrong-password)), because a wrong password
  sent to all of them can lock a shared account. Add `--go-on-anyway` when
  the devices each have an account of their own: every host is logged in to.
  It cannot be combined with `--scheduled`.
- A job whose snippet needs a value nobody filled in is refused.

### Look first: `--plan` and `--expect-digest`

`--plan` is a dry run: it prints each host that would run with every line
it would be sent (guarded ones marked), or the file it would get or give
and where to, the hosts left out and why, and the plan's **digest**, and connects to nothing (it reads the logins, to
know who can run). The digest names exactly what would be done: the step,
how many hosts run at once (a saved job's `parallel`), the hosts with
their addresses, and how each is reached and logged in to (SSH, telnet or
serial; the port; telnet over TLS or in the clear and the certificate
authorities it trusts; the serial line's speed, bits, parity and flow
control; every jump host with its address, port, login name and kind of
login; the proxy or proxy command; the credential profile and login name;
legacy algorithms and agent forwarding; the connect, keepalive, quiet and
longest-command times; the terminal type), what the run waits for (the
platform's prompt, privilege question, error and pager patterns, the pause
between a snippet's steps), the secret patterns (for a backup) and guarded
commands (for a snippet with steps) the workspace adds to the platform,
and every line. It is the same from one run to the next until something
changes.

```powershell
enodix-cli run C:\Work\inventory "Reset BGP" --plan --confirm-guarded
enodix-cli run C:\Work\inventory "Reset BGP" --confirm-guarded --expect-digest 3f9a...c1
```

With `--expect-digest <digest>` the run is refused (exit 1, nothing sent,
both digests printed) when its plan has another digest: a teammate changed
the snippet or the saved job in the shared workspace, a host was added to
the folder, the number of hosts at once changed, a host's platform
changed, a host's port, TLS, jump host or proxy changed. Look at it again
with `--plan` and take the new digest if it is what you want. Give
`--expect-digest` to every scheduled run, so that a change made in the
workspace is never sent unseen at night; the price is that a host added to
a backed-up folder stops the backup until you take the new digest.

A new version can change what the digest covers: then every digest taken
before no longer matches, and each scheduled run is refused (exit 1, both
digests printed) until you run `--plan` again and give the scheduler the
new digest. Version 0.9.0 did so: its digest also covers how each host is
reached. Version 0.10.0 does so again, for the number of hosts at
once, what the run waits for, what a backup masks and what the workspace
guards.

### What it prints

It prints a summary: each host done (for a backup, the version saved, with a
word if it is [far smaller](config-backups.md#what-is-not-kept) than the one
before, or "unchanged since"), failed with the reason, not tried because
another host refused the password (`notTried` in the JSON), or skipped with why. `--json`
prints the same as one JSON document (`format`, `digest`, `run`, `hosts`
with their `state` and `backup`, `skipped` with their `reason`, `git`,
`ok`); a failure before the summary is printed as `{"format": 1, "error":
...}`; `ok` is true when every host that ran finished, and `unkept` says
why the run could not be kept whole, if it could not. A `backup` that is far
smaller than the version before has `shrunk`, with the lines `from` and `to`.
A host that logged in, but in a way that
[a coming release refuses](legacy-crypto.md#rsa-login-keys), is named in a
warning below the summary and has `login_warnings` in the JSON (a list of
texts, left out when there are none). It changes neither `ok` nor the exit
status.
The exit status:

| Status | When |
| --- | --- |
| 0 | Every host ran and finished |
| 1 | A host failed, was not tried or was cancelled (the others still run), the git store could not take the backup, nothing could run, the digest differs, or the job could not start |
| 2 | The command line is not understood |
| 3 | Every host that ran finished, but hosts were left out (production hosts, guarded lines, no stored login...). `--allow-skipped` makes this 0 |
| 4 | Every host that ran finished, but the run could not be kept whole with the app's runs. `--allow-skipped` does not change it |
| 5 | With `--scheduled` only: nothing ran, because the logins are in the vault (or none can be read here), the digest differs, it started too late (`--due`), the job could not be planned or started, or no host can run. The app's runs list it as a run that did not run, saying why |

The first that applies counts, in the order 5, 1, 4, 3. `--plan` exits with 0,
or 1 when the digest differs. The whole output of each
host is in the kept run, in the app, which shows the run as running while
it runs (it cannot be deleted there meanwhile). Ctrl+C stops it: the hosts
not finished are cancelled and the kept run says it was interrupted.

### On a schedule

Take the digest first, with `--plan` and the same command line, then
schedule the run with `--expect-digest`. On Windows, make a task in
**Task Scheduler** that runs every night at 02:00, as you, while you are
logged on (so the keychain is yours):

```powershell
schtasks /Create /TN "enodix nightly backup" /SC DAILY /ST 02:00 /TR "\"%LOCALAPPDATA%\enodix\enodix-cli.exe\" backup C:\Work\inventory --folder Europe --expect-digest <digest>"
```

or with PowerShell:

```powershell
$action = New-ScheduledTaskAction -Execute "$env:LOCALAPPDATA\enodix\enodix-cli.exe" `
  -Argument 'backup C:\Work\inventory --json --expect-digest <digest>'
$trigger = New-ScheduledTaskTrigger -Daily -At 2am
Register-ScheduledTask -TaskName 'enodix nightly backup' -Action $action -Trigger $trigger
```

The task's last result is the exit status: 0 when every host was backed
up, 1 when one failed or the plan changed, 3 when hosts were left out (add
`--allow-skipped` if that is expected, say production hosts you back up
in another task), 4 when the run could not be kept.

Add `--scheduled <name>` to a run a scheduler starts (it needs
`--expect-digest`). The kept run then names the schedule, and the run
never asks anyone: it reads the logins from the keychain only, never from
the running app (which would ask you) or the vault (nobody is there to type
its master password). When it does not run, it runs nothing, exits with 5,
and the app's runs list it as a run that did not run, saying why, so that a
skipped night shows where you look for the backups. That is when:

- the logins are in the vault, the vault file is gone, or there is no
  keychain here;
- the keychain is there but cannot read the logins (a keychain locked
  because nobody is logged in, say): the reason names the hosts and the
  keychain's error; once it can read them the plan may still differ from
  the one you reviewed (the job was changed too), and then needs reviewing
  again with `--plan`;
- the plan is not the one you reviewed: review it again with `--plan`;
- it starts more than 10 minutes after its time, when you say with `--due`
  when that is (below);
- the saved job is gone (renamed or deleted since, or its entry in
  `_jobs.yaml` cannot be read): the run names it, as what it would have run
  is no longer known;
- it cannot be planned (the saved job's folder, snippet or filter is gone,
  or the folder, filter or host of `--folder`, `--filter` or `--host`);
- it cannot start: no host can run (the reason lists the hosts left out and
  why), a variable has no value, or the saved job now runs a Python script.

`--due <when>` (with `--scheduled` only) says when the schedule is due, on
this computer's clock: a time (`--due 02:00`), several (`--due 06:00,18:00`)
or on some days of the week (`--due "Mon,Fri 02:00"`). A systemd timer whose
time passes while the computer sleeps starts its service when the computer
wakes up, and one with `Persistent=true` also after the computer was off:
with `--due`, a change planned for the night does not go out in the morning.
Leave it out where a late run is better than none, as for a backup. The
schedules you set in the app on Linux have it.

A run with `--scheduled` does not send a password again that a host refused
in the last run of the same job, or that two hosts hung up on or did not
answer for: the hosts with that credential profile are not tried, and it exits
with 1. It goes on once the profile is changed in the app, or once you run the
job without `--scheduled` (or from the app) and a host accepts the password.

Like a job in the app, `run` and `backup` write a line to the record of the
session logs for the start, for each host's result and for the end, and to the
syslog server and the copy that Settings name
([Job runs, pastes and approvals in the record](sessions.md#job-runs-pastes-and-approvals-in-the-record)).
At its end the command waits for that, up to 5 seconds for the record and up to
10 more for the server and the copy; Ctrl+C ends the wait. What is not done by
then is said on stderr and does not change the status. The record is in the log folder Settings
name, in the one the workspace suggests if you approved it, or in the app's own.

If the app's **Delete job runs after** is set, `run` and `backup` also delete
the kept runs older than that, except with `--plan`
([Deleting old runs](jobs.md#deleting-old-runs)).

A login kept in a secret manager is asked for when the run connects, with
nobody there to unlock the manager or touch a key: its client has 30
seconds, and a host whose login it does not give fails, saying why. Use a
manager that answers on its own (a 1Password service account, a Vault token
the task has), or keep the login in the keychain. A profile that names
another item of the manager, or the same one in another account, is another
plan, to be reviewed again.

A few cases cannot be kept with the app's runs, and exit with 1 and the
reason on stderr only: the workspace is missing or has no id yet, the data
folder cannot be found, and the run cannot be written (a full disk, a
folder it cannot write to).

The name is 1 to 100 characters once the blanks at its ends are dropped
(so a name of only blanks is refused), none of them a control character,
and given once (else exit 2).

```powershell
schtasks /Create /TN "enodix nightly backup" /SC DAILY /ST 02:00 /TR "\"%LOCALAPPDATA%\enodix\enodix-cli.exe\" backup C:\Work\inventory --scheduled Nightly --expect-digest <digest>"
```

On Linux, with **cron** (`crontab -e`):

```
0 2 * * * /usr/bin/enodix-cli backup "$HOME/inventory" --expect-digest <digest> >> "$HOME/enodix-backup.log" 2>&1
```

or a **systemd** user timer. `~/.config/systemd/user/enodix-backup.service`:

```ini
[Unit]
Description=enodix config backup

[Service]
Type=oneshot
ExecStart=/usr/bin/enodix-cli backup %h/inventory --expect-digest <digest>
```

and `~/.config/systemd/user/enodix-backup.timer`:

```ini
[Unit]
Description=enodix config backup every night

[Timer]
OnCalendar=*-*-* 02:00:00
Persistent=true

[Install]
WantedBy=timers.target
```

then `systemctl --user enable --now enodix-backup.timer`;
`journalctl --user -u enodix-backup` shows the summaries. The Secret
Service (the Linux keychain) answers only within a desktop session that is
logged in: outside one there is no keychain, the logins can only be in the
vault, and a timer cannot type its master password, so the run is refused
with the reason.

The app can do all of this for you: a schedule set in its Jobs view
([Schedules](jobs.md#schedules)) is registered with Task Scheduler or as a
systemd user timer, with the digest of the plan you reviewed there and
`--scheduled`. A schedule you register by hand, as above, is yours to keep
up: the app neither lists nor removes it.

## Drive an open session from a script

A Python script that enodix runs as a [script job](jobs.md) can type into
the sessions open in the app and read what they show, once you let it.
`enodix-cli session` does this for any script; the Python package wraps it
as `enodix.session("r1")`.

```sh
enodix-cli session ask r1                 # you are asked in the app
enodix-cli session send 3 "show version"
enodix-cli session expect 3 "/r1[>#]/" --timeout 20
echo "$NEW_PASSWORD" | enodix-cli session send 3   # the text from standard input
enodix-cli session read 3
enodix-cli session list
```

- `ask <host>...` asks you, in the app, to let this run of the script drive
  the open sessions of those hosts (none named: any of the workspace's), and
  waits for your answer. Only sessions of the workspace the job runs in are
  offered. Say no, and the run can ask no more. `list` shows what this run
  holds. Both print `{"format": 1, "sessions": [...]}`, each with
  `session` (the number the other calls take), `name`, `host`,
  `environment` and `ended` (why the grant ended, or `null`).
- `send <session> [<text> | -]` types the text, each line followed by Enter
  (the last too, unless `--no-enter`). It goes through what a paste of it
  goes through: the [command guard](sessions.md#commands-that-take-a-device-down), the production question
  (the lines are shown in the app, and nothing goes until you confirm),
  and your paste settings. A line with a control character is refused, and
  so is a session in the [multi-send group](multi-send.md) or running a
  snippet's steps. Without a text, or with `-`, the text is read from
  standard input, so a password never sits on a command line. It prints
  `{"format": 1, "lines": <n>}`.
- `read <session>` prints what the session showed since the last `read` or
  `expect`; `expect <session> <pattern>` waits until the pattern shows
  (text, or a regular expression between slashes), for at most `--timeout`
  seconds (30 unless given, an hour at most), and prints what showed up to
  and including it. Both print `{"format": 1, "text": ..., "dropped": ...}`;
  `dropped` is `true` when more than 1 MiB came unread and the oldest of it
  was let go. A script that never reads never holds the session back.

The grant lasts until the run ends, the session closes or reconnects, or
you take it back in the app. Typing, pasting or clicking in the session
takes it back too: the script is told ("you typed into it") on its next
call, and a send under way stops. Everything a script sends is in the
session log and the activity record.

It exits with 1 (and says why) when it is refused: outside a script job,
when the app is not running, for a session not granted, or for a line a
gate stops. It exits with 6 when `expect` timed out, and with 2 for a
command line it does not understand.

## Confirm waiting logins and mark proxy logins

Some approvals keep a stored login from going where a workspace edit sends
it. The app gives them in its card of the logins that wait for a yes and in
its Logins view. On a computer that runs only `enodix-cli` or the
Python package (an automation host with no desktop), these commands give
the same approvals:

- **A login waiting for a yes.** This covers a host file this computer has
  not seen, a host whose address, port, proxy, way of logging in (SSH,
  telnet, serial) or profile changed, TLS turned off, a place kept by
  0.8.1 or before (which did not record the profile), and the first use of
  a proxy login at a proxy. Until
  it is confirmed, `run`, `backup`, `credentials` and `tunnel` refuse that
  host, and say so.
- **A named secret marked as a proxy login.** Only a marked secret is ever
  sent to the proxy a host names in `proxy_login`.

```powershell
enodix-cli logins list C:\Work\inventory
enodix-cli logins list C:\Work\inventory --profile lab --json
enodix-cli logins accept C:\Work\inventory
enodix-cli logins accept C:\Work\inventory --expect-digest 5be0...91
enodix-cli proxy-login list C:\Work\inventory
enodix-cli proxy-login mark C:\Work\inventory corp-proxy
enodix-cli proxy-login unmark C:\Work\inventory corp-proxy
```

`logins list` prints each login that waits as the app's card says it (for
example `r1 was 10.0.0.1 and is now 203.0.113.9`, or `evil at 203.0.113.9
is new on this computer: ...`), then the listing's **digest**. A control
character or an invisible one (a zero-width space, a right-to-left mark) in
a host id, name, address or profile is shown as `\u{202e}`, and a
backslash as `\\`, so a name cannot hide what it is or pass for an escaped
character. The host id is shown before each line. `--profile <name>` and `--proxy-login <secret>` (each
repeated) narrow the listing to those profiles and proxy logins; `--json`
prints it as JSON:

```json
{
  "format": 1,
  "workspace": { "root": "C:\\\\Work\\\\inventory", "id": "inventory" },
  "waiting": [
    {
      "host": "site/evil.yaml", "name": "evil", "way": "ssh",
      "profile": "lab", "proxy_login": null, "jump_host": false,
      "was": null, "was_way": null, "was_profile": null,
      "was_sighted": false, "profile_changed": false,
      "now": { "address": "203.0.113.9", "port": 22, "via": null, "tls": false,
               "jump_hosts": null },
      "text": "evil at 203.0.113.9 is new on this computer: ..."
    }
  ],
  "digest": "5be0...91"
}
```

Every string the workspace or a device decides (`workspace.root` and
`id`, `host`, `name`, `profile`, `proxy_login`, `was_profile`, the
places' `address`, `via` and `jump_hosts`, `text`) is escaped in the JSON the same way:
`"site/ev\\u{202e}il.yaml"` is a host file name holding a right-to-left
mark, and the path `C:\Work\inventory` is `C:\\Work\\inventory` once
escaped (`"C:\\\\Work\\\\inventory"` in the JSON text). `way` is `ssh`,
`telnet`, `serial` or `proxy`. A proxy login's first use
has `"way": "proxy"`, `"host": null`, its secret in `proxy_login` and the
proxy in `now.address`. `was` is where the login went before (or, with
`was_sighted`, what the host was when this computer first saw it); `null`
means never. `jump_hosts` lists those on the way of a telnet login in clear
(empty: none), and is `null` for any other login, whose jump hosts are not
compared.

`logins accept` confirms the listing and nothing else:

- On a terminal it shows the logins that wait there (not on standard
  output, which may be redirected) and asks you to type `yes`. Any other
  answer confirms nothing.
- With nobody to ask (a scheduled task, a pipe, an SSH command with no
  terminal) it takes only `--expect-digest <digest>`, the digest that
  `logins list` printed, with the same `--profile` and `--proxy-login`. It
  is refused if anything changed since: a host edited, added or removed, or
  another listing given. There is no option that confirms whatever waits.
  The digest binds the yes to a listing, not to a person: whoever runs it
  should have read that listing. A program that runs as your user can list
  and accept too, as it can write the app's data folder; keeping such code
  off the host is not something these commands can do.
- A login that changed between the listing and the yes is never confirmed;
  it is named and still waits (exit 1).

It prints `confirmed N logins` and exits 0, or exits 1 with the reason.

`proxy-login list` lists the workspace's named secrets, which of them are
proxy logins, and the hosts that name each one with their proxy (`--json`:
`{"format": 1, "secrets": [{"name", "proxy_login", "used_by": [{"host",
"proxy"}]}]}`, escaped as above). `proxy-login mark` shows the hosts and proxies that would
get the secret and asks on the terminal. With nobody to ask, it needs
`--yes`, which marks only the one secret named on the command line. Mark a
secret only if it was made to log in to that proxy. Its first use at each
proxy still waits for `logins accept`. `proxy-login unmark` takes the mark
away, and marking it again asks again before its next use.

These commands:

- work only for a workspace folder approved on this computer, as in the
  app. Listing writes no approval, and ties the workspace to no folder.
  The first `logins accept` or `proxy-login mark` that writes an approval
  for a workspace id with no approved folder yet makes its folder the
  approved one, as the app does when it first opens it. After that a copy
  elsewhere with the same id is refused here, and so are `run`, `backup`,
  `credentials` and `tunnel` from it (approve it in the app). A host that
  checks the workspace out at a new path for each build should give its
  approvals from the path it keeps;
- are refused in a script job, and while the app runs on this computer:
  give the approvals there, or close it first (the two would write the
  same file);
- read the logins as `credentials` does when the app is closed: from the
  keychain, or from the vault after asking its master password on the
  terminal. With a vault and no terminal, nothing can be listed or
  confirmed.

On a headless host, after a `git pull` that adds or changes hosts, list
what waits, read it, and confirm it, by hand or with the digest you read:

```sh
enodix-cli logins list ~/inventory
enodix-cli logins accept ~/inventory     # asks
```

## Check the session logs

`enodix-cli logs check` compares a folder of session logs, and the job runs and
the config history kept on this computer, with the record of hashes the app keeps beside the logs
([Sessions](sessions.md#checking-that-the-logs-were-not-changed) says what
that proves and what it does not):

```sh
enodix-cli logs check                       # the folder the app logs to
enodix-cli logs check /mnt/archive/logs     # another one, or a copy
enodix-cli logs check --expect 3f9c...e1    # with a hash kept elsewhere
enodix-cli logs check --copy /mnt/copies/NOC-PC7-1a2b3c4d
```

Without a folder it takes the one your organisation set
([its policy](policy.md#session-logs)), the one in Settings, or the app's own;
a folder a workspace suggests has to be named. It only reads, and needs no
running app.
It prints a line for each log that is `missing`, `changed`, `added` or
`unreadable` and for each place where the `record` does not hold together, the
logs that were never finished, how many are from before the record began, and
the hash of the record's last entry.
`--expect` takes such a hash (64 hexadecimal digits) from an earlier check: it
must still be in the record. With it, a line names each log that was there by
that entry and that later entries say was `deleted` (with the date and its
hash; those deleted before that entry are listed too, without the words "after
the entry with the hash given"), `moved` with its host or `finished`: look at them, as anyone who can
write the folder can add such an entry. `restored` is one that was gone by that
entry and is there by the later ones: the app never does that. The logs started
since are counted.

A line about a job run names it `jobs/<workspace id>/<run>`, with the file if it
is about one. The check also says which runs the record has no end of, which
were deleted by hand (with `--expect` those deleted by age as well), and how
many are kept somewhere else or are not in this record
([Job runs, pastes and approvals in the record](sessions.md#job-runs-pastes-and-approvals-in-the-record)).

A line about a version in the config history names it
`configs/<workspace id>/<host>/<version>.txt` (`gone`, `deleted` and `moved`
without the `configs/`). `gone` is one that is not there and that another log
folder's record tells of since: that is no error. With `--expect`, `deleted` and
`moved` name the versions the app deleted, and those that went along with their
host after that entry
([The config history in the record](sessions.md#the-config-history-in-the-record)).

That the hash is still there says nothing by itself; the last line says what
follows from it and the rest together.

`--copy` says that the folder is one the app copies logs to
([Copies of the logs elsewhere](sessions.md#copies-of-the-logs-elsewhere)).
Only you can say so: nothing in the folder does. Logs that were never finished
are then not missing but listed as `not copied`, and logs the app deleted by
age may still be there, with a number after their name (`r1.log (2)`) if a
later log had it too. The numbers have no gaps, so a line says `number` for a
file whose number the app would not have given it: somebody renamed it, or one
before it moved with its host or was taken away. That does not change the
status. A file whose contents the record does not know is `changed` or `added`
all the same.

`--json` prints one object instead: `format` (1), `passed`, `folder`, `copy`
(whether `--copy` was given), `days`
and `entries` (of the record), `unchanged` (a count), `findings` (each with
`kind`, `file` and `detail`), `unfinished`, `notCopied`, `numbered` and `earlier` (file names),
`deleted` (each log deleted by age, as the record says: `file`, `at` and
`sha256`, null if the log was never finished), `last` (`file`, `at`,
`hash`), `runs` (the job runs: `folder`, `unchanged`, `notRecorded` and `actions`,
which are counts, `unfinished` and `notWhole`, which are names of runs,
`deleted`, each with `run`, `what`, `at`, `why`, which is `user` or `age`, and
`changed` (whether its description had been changed by then), and `elsewhere`,
each with `computer`, `folder` and how many `runs`), `configs` (the versions in
the config history: `folder`, `unchanged` and `notRecorded`, which are counts,
`gone`, which are file names, `deleted`, each with `file` and `at`, and
`elsewhere`, each with `computer`, `folder` and how many `versions`), `keptFound` (whether the `--expect` hash was
found; null without one) and `sinceKept` (what the entries after it say of
the logs: `moved`, each with `from`, `file` and `at`, and `deleted`,
`finished`, `restored` and `started`, which are file names, and `deletedRuns`,
`finishedRuns` and `startedRuns`, and for the config history `deletedVersions`,
`keptVersions` and `movedVersions`, the last each with `from`, `file` and `at`;
null if there is none).

It ends with status 0 when everything is as recorded, 1 when something is not
or the folder has no record, and 2 for a command line it does not understand.
Unfinished logs and job runs, logs not copied for that reason, what is from
before the record began, versions that are `gone`, and job runs and versions kept
somewhere else do not change the status.

## Remove every saved login

`enodix-cli clear-keychain --yes` removes every saved login (credential
profiles and named secrets, of every workspace) enodix keeps in Windows
Credential Manager (on Linux, in the Secret Service of the session it runs
in), under its name, under the name it had up to 0.8.1 and
under the one only test builds had, and says how many. Without `--yes` it only says how many
it would remove, and removes nothing. If some are
still there after a few seconds of trying, it goes on to the other names and
ends with status 1, saying for each name how many are left. If the keychain
does not answer, it stops there and says which names it did not look at. The
vault is not touched. The uninstaller runs it when you tick the data box (see [Uninstall](install.md#uninstall)).

The logins of a [data folder of your
own](install.md#a-data-folder-of-your-own-portable-installs-separate-profiles)
are under names of its own, and stay. To remove those, run the command with
`ENODIX_DATA_DIR` set to that folder: it then removes only them, none of the
installed app's, and says which folder's they are. It removes nothing and
ends with status 1 when that folder has no logins of its own (it is not there,
or the app was never started with it in version 0.10.0 or later), and when the
folder was moved or copied since the app was last started with it. A copy or a
backup you can just delete then: the logins it names are those of the folder it
was copied from. If you moved the folder, start the app with it once, then run
the command again.

## Remove the scheduled tasks

`enodix-cli unregister-schedules --yes` removes every task enodix
registered on this computer for your [schedules](jobs.md#schedules), of
every workspace: from Task Scheduler on Windows, from your systemd user
timers on Linux. That is every task of yours in enodix's own place there
(the `enodix` folder of Task Scheduler, the units named
`enodix-schedule-<id>`), even one set from another data folder
(`ENODIX_DATA_DIR`), and nothing else. Task Scheduler's folder is the
whole computer's: the tasks other users of it set (on a shared server)
are never listed or removed, even when it runs as an administrator, and
the folder stays while it holds one. The schedules themselves stay in the data folder, and the
app registers them again when it next starts (remove them in the app to be
rid of them). Without `--yes` it only says how many it would remove. The
uninstaller runs it on Windows; on Linux, run it before you remove the
package ([enodix on Linux](linux.md#remove-it)).

## See the policy of the computer

`enodix-cli policy` shows what an administrator has decided for everybody on
this computer ([A policy for everybody on a computer](policy.md)):

```
Policy of this computer: C:\Program Files\enodix policy\policy.yaml
  Outdated algorithms   forbidden
  Update check          forbidden
  Session logs          required
  Log folder            D:\Session logs
  Vault                 required
```

On Windows the policy can also come from
[Group Policy](policy.md#group-policy). The first line then names its registry
key, and with a policy file as well, each line says which of the two it comes
from.

Without a policy it says so, and which file it would be. The exit status is 0,
or 1 when there is a policy that is not applied as it should be: the output says
why. A setting this version does not know is listed, but is no reason for a 1.

`enodix-cli policy --json` prints the same for a program: `set` (whether there
is a policy), `file`, `group_policy` (the registry key; either is `null` where
there is none), `fully_applied`, `settings` (each with `setting`, `title`,
`rule` and `source`, which is `file` or `group_policy`, and with `value` where the
rule is `set`: the folder, the server or the minutes, as text; `workspace_folders`
has `values` instead, a list), `not_applied` (each with `kind`, `setting`, `line`,
`what` and `source`), `notices` and `also_changeable_by`, with `"format": 1`.

`enodix-cli policy check <file>` reads a policy file anywhere, before you roll
it out, and names what is not in order. The exit status is 1 if anything is, a
setting it does not know included. It does not check who can change the file.

`enodix-cli policy template <folder>` writes the template for the Group Policy
editor to a folder, `enodix.admx` and `en-US\enodix.adml`, and prints both paths.
It makes the folder if it is not there, and replaces a template that is
([Group Policy](policy.md#group-policy)). It runs on Linux too.

The policy holds for every command. When something is wrong with it, each command
says so on standard error, as a warning, and goes on; its output and its exit
status stay the same.

Where the policy requires the vault and it is off, no saved login is given out,
used or saved, and the command says so. The vault is turned on in the app
([The vault](policy.md#the-vault)).

Where the policy says which folders workspaces are opened from, a command given
another one ends with an error that names them. No proxy command is started
where the policy forbids them: a host behind one is refused
([What a workspace may do](policy.md#what-a-workspace-may-do)).

## The environment it reads

- `ENODIX_DATA_DIR`: the data folder, in place of the per-user one, as for
  the app (a portable install, a separate profile). Logins are read from the
  keychain under the names the app gave that folder (or the installed app's,
  while it has given it none). In that last case a workspace folder or a
  login place that waits for your yes in the installed app is refused here
  too. The app sets it for the local shells and scripts it starts, so that
  `enodix-cli` finds it.
- `ENODIX_JOB_TARGETS` and `ENODIX_AGENT_TOKEN`: set by the app for a
  script job. The first limits every command to the job's hosts; the
  second is the job's token, which the app checks (for logins and for the
  sessions you grant the run).
- `ENODIX_KEYCHAIN_PREFIX` and `ENODIX_FORMER_KEYCHAIN_PREFIXES`: keychain
  entries under another name than enodix's, for enodix's own tests. They
  are honoured only when the command line starts with `--test-run`
  (`enodix-cli --test-run credentials ...`), which then says on standard
  error that a test prefix is in use. Set without it, they are ignored,
  with a warning on standard error, and the app's own entries are used;
  `clear-keychain` refuses to run (status 2) rather than remove the app's
  entries in their place. This makes it harder for a program that sets
  your scripts' environment to point them at logins planted under another
  name, but does not stop it: it can still set `ENODIX_DATA_DIR` or, for
  the Python package, `ENODIX_CLI` (see [trust](../trust.md)).
- `ENODIX_POLICY_FILE`: a file that stands for the computer's policy, for
  enodix's own tests. It too is honoured only with `--test-run`, and ignored
  with a warning without it. A policy the computer has goes first, so the
  variable cannot take a rule away.

## Using it from Python

The Python package in `python/` uses `enodix-cli` for you: see
[Python and Nornir](../../python/README.md).
