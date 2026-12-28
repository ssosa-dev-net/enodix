# Config backups

enodix can keep a history of every device's configuration: a new version
whenever it changes, never when it has not. You can read any version, compare
any two, and save one to a file. Use it to see what changed before an
outage, or to have the state before your own changes.

![Config history of a host with a diff between two versions](../images/config-diff.png)

## Back up configs

A backup is a [job](jobs.md), so it works the same way: pick the hosts,
read the pre-flight list, confirm any production hosts, start.

- Right-click a folder or a host in the Hosts view, or open its details
  sheet, and choose **Back up configs**. A saved filter has a **Back up
  configs** button too, and so does a selection of several hosts.
- In the **Backups** view, when nothing is backed up yet, pick a
  folder and press **Back up…**.

Each host logs in with its own credential profile, turns paging off, enters
privileged mode if its platform needs it, and runs its platform's show-config
command. Hosts whose platform has no show-config command are skipped in the
pre-flight list, with that reason. The platforms are described in
[Jobs](jobs.md#platform-definitions).

### What is not kept

A device may answer the show-config command with something else than its
configuration: an error, because a TACACS+ server no longer allows the backup
account that command, or only the first part, because something cut it off.
Such an answer never becomes a version. The host fails with the reason, and
the versions you have stay as they are. That is when:

- **The device refused.** Every line it showed is a `%` message, or the first
  or last line is one that the platform's **Error patterns** match, such as
  `Command authorization failed.`, `% Permission denied for the role` or
  `error: permission denied: configuration`. The reason quotes the device.
  Lines the platform ignores (below) do not count, and a line further in,
  such as one of a banner, is part of the configuration.
- **It is not whole.** `ios`, `eos` and `frr` end every configuration with a
  line `end`: one that ends with another line was cut off (log messages the
  device showed after it do not count). `nxos` has no such line, so there a
  configuration has at least 6 lines, without blank and ignored ones. `junos` and `srlinux` have neither check.
- **It cannot be told where it ended**: the device showed nothing, never came
  back to its prompt, showed something other than a log message after it and
  not the prompt again, or showed more than the app keeps of a host's output.

If your devices end their configurations otherwise (an ASA that uses the `ios`
platform ends with `: end`), or your show-config command prints something else
(`show running-config | json`), say so under **Platform definitions** in the
Hosts view (**End of a configuration** and **Least configuration lines**), or
in `_platforms.yaml`. An empty value turns a built-in check off. A definition
counts for every host that uses it: if IOS devices and an ASA share `ios`, give
the ASA a platform of its own, or take both with `^(: )?end$`.

```yaml
huawei:
  prompt: '[<\[][\w.\-]+[>\]]'
  show_config: display current-configuration
  config_end: '^return$' # a pattern for the last line
eos:
  show_config: show running-config | json
  config_end: ''
nxos:
  config_min_lines: 200 # none of yours is shorter
```

A version with less than half the lines of the one before it (and at least 10
fewer) is kept, but the job tab, the run and `enodix-cli` say so: "far smaller
than the version before it: 80 lines, was 412". Look at it if you did not
remove that much yourself.

### Check what is in them

You can write rules for what a configuration must have and must not have, and
enodix checks the latest backup of each host against them after every backup.
See [Configuration checks](config-checks.md).

## Back up on login

To capture the state before you touch anything, turn on **Back up on
login** in a host's settings (or on a folder, to cover everything in it).
Each time an SSH session to that host connects, enodix saves its
configuration once, on a second channel of the same connection. Nothing
shows in your terminal and the terminal never waits for it.

A device that refuses a second channel, or does not answer within the
connect timeout, gets a second login with the host's
stored credential profile instead, so a device that asks for a one-time code
or a push at login will ask twice. It does not apply to telnet or serial
hosts, nor to a host with no usable platform or no show-config command.

The setting is the workspace's, and the backup sends commands where you do
not see them, so the first time it would run for a host on this computer it
asks first, in a bar under the terminal: which lines it would send, and
whether your enable secret would be typed. **Back up this host at login**
runs it and keeps your answer in the app's data folder; **Not now** sends
nothing and asks again at the next connection. If the host's platform
definition comes from the workspace and you have not approved it, the bar
shows every command and pattern of it, and backing up approves it too (see
[Approving the workspace's definitions](jobs.md#approving-the-workspaces-definitions));
a definition changed since asks again. While the backup runs, the header
says **Backing up**. That it ran, and how it ended, is in the
[record beside the session logs](sessions.md#job-runs-pastes-and-approvals-in-the-record).

## Where versions are kept

Versions are kept on this computer, outside the workspace, one plain text
file per version, grouped by host. A version is named by the time it was
saved in UTC, for example `2026-11-23_09-30-00Z`, so that the hour that
repeats when clocks go back can never put an older version after a newer
one. The app shows the times in your local time. Versions kept by earlier
releases are named by local time, without the `Z`: they are still read and
sorted by the time they name, and never renamed.

Nothing is encrypted, and nothing is deleted unless you ask for it (see
[Keep fewer versions](#keep-fewer-versions)). A backup is as sensitive as the
configuration it holds: passwords and keys that appear in a configuration are
in its backups too, so protect them as you would the devices. The
[record beside the session logs](sessions.md#the-config-history-in-the-record)
has the SHA-256 of each version, so a check tells whether one was changed.

When you rename or move a host, or a folder above it, its history follows it.

## Keep a copy in a git repository

If your team keeps device configurations in git, name a repository and every
backup run is committed there. Open **Settings**, type the folder of a git
repository on this computer in **Config git store** (or press **Browse…**) and
leave it empty to turn it off, which is how it starts. The choice counts for
the workspace that is open, and is yours on this computer: a shared workspace
never picks a folder on someone's disk.

After each config backup job, and after each back up on login, the newest
version of every host backed up is written to the repository as one file per
host, named after its folder and name (`Site/r1.cfg` for `Site/r1.yaml`), and
the run is **one commit**: "Config backup 2026-11-23 09:30:00Z: 12 host(s),
3 changed", with the changed files listed. When no file changed there is no
commit.

- Only those files are committed. Other changes in the repository, staged or
  not, stay as they are. Your own git configuration applies: your name and
  email for the commit, your hooks and signing.
- The repository's hooks are programs that run as you at each commit, also in
  a scheduled backup. Use a repository that only you can write to, and share
  it with `git push` (see
  [What a config backup runs in your git repository](../trust.md#what-a-config-backup-runs-in-your-git-repository)).
- The app never pushes, pulls or changes branches; pushing is your own git
  business. The folder must already be a repository (`git init`), or lie in
  one, and be named by its full path. `git` must be installed (version 2.26
  or later).
- A folder inside another repository is not used until you say so, so that
  nothing is committed into, say, a dotfiles repository by mistake. See
  [A folder inside another repository](#a-folder-inside-another-repository).
- Nothing is written through a link. If a host's file, or one of its
  folders, is a symbolic link, a junction or a file with other hard links
  (something a collaborator could commit), that host's file is not written
  and the run's result says why; the other hosts are committed as usual.
- Each git call may take 60 seconds. A git that takes longer, because a hook
  hangs or a signing prompt waits for you, is stopped and reported, and the
  next backup goes on. A git that does not stop when asked, and on Windows
  every one, is killed; the app then removes the lock files it left (such as
  `.git/index.lock`), never those of another git. On Linux the hook itself may
  go on. On Windows the hook is ended too, even halfway: one that sets your own
  changes aside for a while may not have put them back.
- A lock file from before (an earlier version of the app, or a computer that
  was switched off during a commit) stays: git names it in the reason, and you
  delete it once.
- If the repository cannot be used (no git, not a repository, a hook that
  refuses, git too slow), the backup itself still succeeds and keeps its
  version; the job tab and the kept run's, or a bar under the terminal for a
  backup on login, say why the repository was not updated, and the list of
  schedules says that the git store failed.
- One repository per workspace: file names do not carry the workspace, so
  two workspaces with a host `Site/fw1` would overwrite each other's file.
  The first workspace that is backed up into a repository keeps it, and
  another one is refused with the reason. The app notes whose it is in the
  file `enodix-workspace` in git's own folder (`.git`), which is never
  committed. To use the repository for another workspace, delete that file.
- Versions up to 0.9 had one repository for every workspace. It still counts
  for each workspace you have not chosen one for, new ones too. If you use
  several, the first to be backed up keeps it, and the others are refused even
  where no two hosts have the same name: choose another repository for each of
  them, or clear the field there. For a scheduled backup, the list of schedules
  says that the git store failed, and the run's tab says why. To be rid of the
  old choice, close the app and delete the line `config_git_repository` in
  `preferences.yaml`.
- **Secrets are masked in the repository by default** (see
  [Mask secrets](#mask-secrets)). A repository is made to be read, shared and
  kept forever, and a password committed once stays in git's history even
  after a later commit removes it, so the git store starts with **Mask
  secrets in the git store** ticked. Clear it in **Settings** and the
  repository holds exactly what the history holds, unencrypted: then keep it
  as private as the devices, out of a synced folder (OneDrive, Dropbox and
  the like) and off a shared or public remote. Commits made while masking
  was off are not rewritten when you turn it on. Changing this setting makes
  the next run commit every host once, as the files now differ.
- A masked repository is not a way to restore a device: the secrets are not
  in it. Restore from the history, or from a copy saved with masking off.

### A folder inside another repository

You can name a subfolder of a repository you already have, such as
`network-docs/configs` in the repository `network-docs`. The backups are then
committed into that repository, among your own commits, and the configurations
go wherever it is pushed. So Settings says this under **Config git store**
and asks once: **Allow commits there**. Until you do, backups are kept as
always, but nothing is written into the folder, and each run says why.

- Your yes is for that folder in that repository, on this computer. Another
  folder, or a folder that another repository holds by then, asks again. A
  workspace can neither choose the folder nor say yes for you. A submodule
  asks as well, and so does a link kept in the repository that leads into
  another one, so that nobody who shares the outer repository can put one in
  the place of a folder you allowed.
- A folder that holds `HEAD`, `objects` and `refs`, as git's own folder does, is
  refused, and so is a folder inside one: such files can come with a pull, and
  git would take its settings and hooks from them. Only a `.git` counts.
- A scheduled backup and `enodix-cli` cannot ask. They refuse until you allowed
  the folder in the app.
- To take it back, use **Approvals on this computer** in Settings. What is
  committed already stays.
- Each commit is made on the branch that is checked out and holds only the
  hosts' files. What you changed or staged elsewhere stays as it is. That
  repository's hooks and your signing run as for a commit of your own, and a
  hook that adds files to a commit adds them to this one too.
- A file that already has a host's name there (`Site/r1.cfg`) is replaced.
- During a merge, a rebase, a cherry-pick, a revert or a bisect, with a file
  in conflict, with a commit prepared but not made (`git merge --squash`), or
  with no branch checked out, nothing is written and the run says why. The next backup after it commits what is new.
- One repository still takes one workspace, whichever subfolders you name.

To keep the backups out of the other repository, run `git init` in the
subfolder: it is then a repository of its own and nothing is asked.

## Mask secrets

When a configuration leaves the app, the app can replace its secrets with
`<masked>`. The rest of the line stays as far as the app knows it, so the
file still reads and compares like the real one: `enable secret 5 <masked>`,
`snmp-server community <masked> RO`. This applies to:

- the **git store** (ticked as it starts);
- **Save to…** and **Copy text** in the history window (**Mask secrets in
  configurations saved or copied from the history**, cleared as it starts,
  because there you usually ask for the real thing).

Both are in **Settings**, for this computer, and both are a best effort
(see below; the boxes say so when you point at them). The versions the app keeps are
never changed, and the history window shows and compares the real text, so a
changed password still shows as a change there. In a masked file or
repository a changed password alone is no change: it makes no new commit.

Masking is a best effort: a list of known commands and forms, checked
after the fact, not a guarantee. It covers every built-in platform (Cisco
IOS and IOS XE, NX-OS, Arista EOS, Junos in `set` and braces form, Nokia
SR Linux and FRR), whatever the host's platform says, plus the private keys
of WireGuard and VyOS. It also knows the forms of six platforms that are not
built in, [from their manuals only](#platforms-that-are-not-built-in). What is
masked:

- the value after `password` and `secret` and their types (`0`, `5`, `7`,
  `8`, `8a`, `9`, `sha512`) or a word that describes it (`clear`, `md5`,
  `encrypted`, `ENC`, `ciphertext`, `plaintext`, `string`, `key`): `enable`,
  `username` and line passwords, BGP and OSPF passwords; after type `0` (clear text) and in a bare `enable
  password` or `password` line, the rest of the line, so a password with
  spaces goes whole;
- `key-string`, `key-octet-string`, `authentication-key`,
  `message-digest-key`, HSRP `standby <n> authentication`, VRRP
  `authentication text`, RIP `authentication string`, `ip nhrp
  authentication`, PIM `hello-authentication`, the IS-IS passwords and
  keys, OSPFv3 keys after `ipsec spi`, `server-key`, `-cvauth=key,` of
  TerminAttr, SNMP community strings (an SNMP host in a `vrf`
  too) and SNMPv3 keys, TACACS+ and RADIUS `key` (a `key` line alone in a
  server block too), pre-shared keys (`crypto isakmp key`,
  `pre-shared-key`, MACsec `cak`), `private-key`, `secret-key`,
  `preshared-key`, `shared-key` and `passphrase`, WireGuard's `PrivateKey`, Junos `encrypted-password` and
  `ascii-text`, any `<word>-password` or `-secret`, `password=<value>`, and
  a password in a URL (`ftp://user:<masked>@host/`, also without a user) or before the `@` of a
  mail server (`mail-server user:<masked>@host`, also in an EEM applet or
  variable);
- EEM variables whose name ends in `password`, `secret` or the like, the
  `static-wep-key` of a WLAN, the `token` of a `parameter-map type umbrella
  global`, the community of an `rmon event ... trap` and of a Junos SNMP
  proxy, and the name of a Junos `snmp trap-group`, which its traps carry as
  their community;
- the same commands as names of a JSON output (`show running-config | json`
  of Arista EOS);
- any hash: `$1$`, `$5$`, `$6$`, `$8$`, `$9$`, `$y$`, `$2b$`, SR Linux
  `$aes1$`;
- blocks of several lines: everything between a `-----BEGIN ...-----` line
  and its `-----END ...-----` line (private keys, certificates, static keys)
  and an IOS certificate or key in hexadecimal (up to its `quit`) become one
  `<masked>` line. A block with no end is masked to the end of the file.
  These, and a line that a RouterOS export breaks into several, are the only
  lines a masked file does not keep one for one;
- the forms of [platforms that are not built
  in](#platforms-that-are-not-built-in);
- whatever a host's platform adds with `secret_patterns` (see
  [`_platforms.yaml`](inventory.md#_platformsyaml)).

Description, remark and comment lines are left alone, and so are a
neighbor's description, a Junos or PAN-OS `set ... description`, a FortiOS
`set comments` and the description of an ASA `name`.

After a secret, only words known to follow one there stay on the line (`RO` and
its access list, `role network-admin`, `address 203.0.113.1`). From the
first word the app does not know, the rest of the line is masked too, since
it may be the secret or more of it.

After the rules, a check reads every line again. A hash form, a type
followed by a long cipher (`7 0822455D0A16...`), or a word that names a
secret (`password`, `secret`, `key`, `server-key`, `community` on an SNMP
line, `authentication` on a routing protocol's) still followed by an
unmasked value is masked as well. For the git store, the run's result says
which lines of which files **may hold a secret**: those the check had to
mask, and those with an unknown word after a secret. The rules may be
missing a command there, worth a look and, if it is one, a
`secret_patterns` entry.

These are not covered, and a secret in them stays:

- a command none of this knows;
- a banner, and a description, remark, alias or comment line (a sentence
  with the word "password" in a banner of several lines may be masked in
  part and reported);
- the Junos `community public {` and `trap-group public {` of the braces form;
- a password in clear text that is, or starts with, a word of the commands
  themselves (`enable secret policy`);
- the second half of a password in clear text with a space in it, when a
  word that may follow a password there comes before it (`username bob
  password my role x` keeps `role x`).

### Platforms that are not built in

You can [add a platform yourself](inventory.md#_platformsyaml). For these twelve,
the masking was checked against the vendors' manuals only: against sample
configurations written from them, never against the configuration of a real
device. Look through the first masked file of each with care.

| Platform | Known, besides the forms above |
| --- | --- |
| Cisco ASA | `passwd`, `failover key`, the key of an `aaa-server ... host`, `radius-common-pw`, `ldap-login-password`, `ldap-dn`, `logging ftp-server`, `authentication key eigrp`, `snmp-server host ... community` |
| Cisco IOS-XR | `password6`, the hosts under `snmp-server vrf`, HSRP `authentication` and VRRP `text-authentication`, `lsp-password` and `hello-password`, OSPFv3 `encryption ipsec` |
| Fortinet FortiOS | every value after `ENC`, the community names under `config system snmp community` |
| Palo Alto PAN-OS | every value its master key encrypts (`-AQ==...`), `phash`, `authpwd`, `privpwd`, `snmp-community-string`, trap communities; as `set` commands and with braces |
| HPE Aruba AOS-CX | every value after `ciphertext` or `plaintext`, `auth-pass`, `priv-pass`, `snmp-server host ... community` |
| MikroTik RouterOS | the parameters that MikroTik lists as sensitive (`password=`, `secret=`, `passphrase=`, `private-key=`, `auth-key=`, `pin=` and more), the names under `/snmp community`, the values under `/container envs`. A line broken with `\` that holds a secret becomes one line |
| Check Point Gaia | `password-hash`, `grub2-password-hash`, `auth-pass-phrase` and `privacy-pass-phrase` (hashed or not), `authtype simple`, the communities of `snmp traps receiver` |
| Huawei VRP | every value between `%^%#`, `%@%@` or `%$%$` marks, `irreversible-cipher`, `authentication-mode` and `privacy-mode` with their key, `snmp-agent community`, the community of a trap host (`securityname`), `md5-password`, `mpls rsvp-te authentication`, `pass-phrase` |
| HPE ArubaOS-Switch (ProCurve) | `encrypted-key`, `key-value`, `encrypted-authentication-key`, `password manager` and `operator`, `snmpv3 community`, `snmp-server host` |
| VyOS | the `set` commands: quoted values after `password`, `key`, `md5-key`, `secret`, `passphrase`, `cak`, a container's `environment ... value`, telegraf's `authentication token`, and SNMP communities |
| NVIDIA Cumulus Linux (NVUE) | `nv set` commands and the YAML of `nv config show`: `password`, `secret`, `readonly-community`, `community-password`, `auth-md5`, `auth-sha`, `encrypt-aes`, `ntp key ... value` |
| SONiC | `config_db.json` with a line for each value: `passkey`, `auth_password` and other names that end in `password` or `secret`, MACsec `primary_cak`, the names under `SNMP_COMMUNITY`, the values under `NTP_KEY` |

Not covered on them: a SONiC configuration printed on a single line, where the
community names and the NTP keys stay, a secret inside a RouterOS script (`source=`) unless it is
written as `password=...`, a FortiOS or PAN-OS value in clear text after a word
this page does not name, and the XML form of a PAN-OS configuration, where only
hashes and values that start with `-AQ==` are masked.

Any other platform you add is masked only where it uses the forms on this
page. `secret_patterns` in its definition covers the rest.

Read a masked file before you share it. Export of a job run's output is not a
configuration and is not masked.

## Keep fewer versions

By default every version is kept for ever. Two settings, set on a host, a
folder or the workspace root like the others, limit a history:

- **Keep backup versions** (`backup_keep_versions`): at most this many
  versions, the newest ones.
- **Keep backup versions (days)** (`backup_keep_days`): versions replaced by
  a newer one longer ago than this many days are deleted. The days count from
  when the next version was saved, not from when the version itself was, and
  the version just before the newest is never deleted for its age: right after
  a change you can always compare with what was there before.

0, or nothing, keeps everything. With both set, a version is deleted when
either says so, so **Keep backup versions** at 1 leaves nothing to compare
with. Older versions are deleted right after a backup (including one that found
nothing changed), and the newest version is never deleted, however old. A host
can set 0 to keep everything under a folder that limits. Only the version files
are touched: other files in a history folder stay. If a version cannot be
deleted, the backup still succeeds and the version stays.

These settings live in the workspace, so whoever can change its files (a
colleague, a `git pull`) could set them. A value deletes nothing on your
computer until you allow it for that host: the host's settings show "This
workspace asks to keep only N versions ...; M versions kept on this computer
would be deleted now" under the setting, with **Allow for this host**. The
approval is for that host of that workspace and that value (or a larger one,
which keeps more). Another host asks for itself, even when a folder later gives
it the same value, and a smaller value asks again. Until you allow it, backups
keep every version, and the backup's line in the job tab says why nothing was
deleted. Settings lists what you allowed and
[takes it back](sessions.md#taking-an-approval-back).

Deleting by days also stops by itself, and the job tab says why, when one pass
would delete more than half of a host's versions (and more than one), or when
the newest version is older than the days kept: a computer clock set ahead
would otherwise delete every version but the newest two. The number of versions
kept still applies. The host's settings then ask once more, with the exact number
("Keeping 30 days now would delete 37 versions ..."), and **Delete these 37**
deletes exactly those. If the history changed in the meantime, nothing is
deleted and the question shows the new number. Until you answer, nothing is
deleted by age.

## Unchanged devices keep no new version

Before keeping a configuration, enodix compares it with the newest version.
If nothing changed, nothing is written; the backup just notes that it checked.

Some lines change on every fetch without meaning anything: a timestamp or a
"last configuration change" comment. The
platform's **Ignored lines** pattern names them, and they are left out of the
comparison, so a device with only those differences keeps no new version. The
version that is kept still holds every line, ignored ones included.

The built-in platforms already ignore their usual noise, for example:

- `ios`: `Building configuration`, `Current configuration :`, the last-change
  (or `! No configuration change since last restart`) and NVRAM comments,
  `ntp clock-period`, and the `Load for five secs` and `Time source is` (or
  `No time source`) lines that `exec prompt timestamp` adds;
- `eos`: the `! Command`, `! Time` and `! device` comments;
- `nxos`: the `!Command`, `!Running configuration last done at` and `!Time`
  lines;
- `junos`: `## Last commit:` and the line with the member's role, such as
  `{master:0}` or `{primary:node0}`;
- `frr`: `Building configuration`;
- `srlinux`: the `--{ running }--` line.

If your devices print another changing line, add a pattern under **Platform
definitions** in the Hosts view (**Ignored lines**), or in `_platforms.yaml`.
Each line is matched on its own, and the pattern is a regular expression:

```yaml
ios:
  ignored_lines: '^(Building configuration|Current configuration :|! Last configuration change|! [Nn]o configuration change since|! NVRAM config last updated|ntp clock-period|Load for five secs|Time source is|No time source,|! Last commit)'
```

## The Backups view

Click **Backups** on the activity rail. It lists the hosts of the
workspace that have kept versions, in tree order. Each row shows when the
host was last backed up, how many versions are kept, and what the last backup
did:

- **first backup**: it kept the host's first version;
- **changed**: it kept a version that differs from the one before;
- **unchanged**: it found the configuration the same as the newest version.

Click a host to open its config history in a tab. You can also reach it with
**Config history** on a host's details sheet or in its context menu.

## The history of a host

The tab, titled **Config history of** the host's name, lists the versions
newest first, each with its line count. It opens on **Changes**: what the
newest version changed in the one before it, at the first change. Click a
version to see what that one changed; **Full text** shows the whole
configuration instead. **Copy text** copies it. **Back up now…** starts a backup of just this host. **Open in
window** moves the history into a window of its own, and **Dock back**
returns it.

### Compare any two versions

In **Changes**, choose the older version in **From** and the newer in **to**.
Both lists hold every version, so you can compare neighbours or the first and
the latest. The result shows every line of both
versions in order, with the line numbers of each side: lines only in the
older version are marked with a minus, lines only in the newer with a plus,
and shared lines with neither. Ignored lines are shown too.

### Compare two hosts

When another host has a backup, **Compare the latest with that of** offers
it. Choose it and press **Compare hosts** to see the diff between this host's
newest version and the other host's newest version, in the same view as above
(this host's lines are the old side). A line above the diff names both hosts
and their versions. Useful for two devices that should be configured alike.

### Search every host

**Search all hosts** in the header opens a search over the newest version of
each host's configuration, to answer "where is this access list?". Type text
and press **Search**. It is literal text and ignores upper and lower case; tick
**Regex** to use a regular expression, and **Match case** to make case count.
Each hit shows the host (click it to open its history), the line number and the
line, with two lines before and after. Older versions are not searched.

A search shows at most 500 lines and says when there were more; make it
narrower to see the rest. Characters that show as nothing or turn text around
(zero-width characters, bidirectional controls) are shown written out as
`\u{200B}`, so what you read is what is in the configuration.

### Save a version

Type a folder, or press **Browse…**, then **Save to…**. The version is copied
into that folder as `<host file name without .yaml>_<version>.txt`, with a number added if
that name is taken. With masking ticked in Settings the copy has its
secrets masked (see [Mask secrets](#mask-secrets)).

## Limits

- The git store is written after a run, not as each host finishes, and a
  commit that waits for a signing passphrase or a slow hook delays the end of
  the run's report.
- Backups run over SSH, and over telnet or on a serial console for a host
  that answers its login from its credential profile (see
  [Jobs](jobs.md#telnet-hosts) and [Serial consoles](jobs.md#serial-consoles));
  a backup over telnet fetches the configuration in the clear. The history
  does not record how a version was fetched. On a serial console, one
  backup at a time per port, and the job logs out at the end when the
  platform has a logout command.
- A backup cannot be saved as a job (see [Jobs](jobs.md#saved-jobs)).
- An all-digit `key 123456` alone on a line is masked only in a `tacacs server`
  or `radius server` block: elsewhere a number alone is a key chain id.
- Versions are deleted only by the retention settings above, and are not
  encrypted or masked; delete the files yourself if you need to. **Check the
  logs** then names them as
  [missing](sessions.md#the-config-history-in-the-record).
- A history is never merged into another host's. If a renamed host lands on a
  name that already has history, its own history stays where it was and the
  app tells you.
- A version is kept only if the configuration changed outside the ignored
  lines. A device whose only difference is such a line keeps the older version.
- If a platform has no **Ignored lines** pattern, every difference counts, so
  a timestamp in the configuration produces a new version each time.
