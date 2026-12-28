# Jobs: run things on many devices

A job runs the same work on many devices at once, unattended, and keeps what
every device said so you can search it and compare it afterwards. Use one to
check a version across a site, change a setting on a folder of switches, or
run a Python script against a handful of routers.

![The pre-flight list of a job: what every host is sent, the hosts, and one that will be refused because its host key is not trusted yet](../images/job-preflight.png)

## What a job does

A job is one piece of work and one set of hosts.

The work is one of:

- a **snippet** from your workspace, sent line by line (see the snippet
  editor for variables such as `{{interface}}`), or, for a snippet with
  steps, its steps run on each host (see
  [Snippets with steps](#snippets-with-steps));
- a **Python script** of your workspace, run once for all the hosts
  (see [Python scripts as jobs](#python-scripts-as-jobs));
- **a file** from your computer, copied to each device (see
  [Send a file](#send-a-file));
- **Back up configs**, which keeps each device's configuration (see
  [Config backups](config-backups.md));
- **Find neighbours**, which lists what is connected to which port (see
  [Neighbours](neighbours.md)).

The hosts are one of:

- every host in a **folder**, and in the folders below it;
- the hosts a **saved filter** shows when you start the job;
- **one host**, or the hosts you selected with Ctrl+click or Shift+click in
  the Hosts view.

## Start a job

Right-click a folder or a host in the Hosts view and choose **Run
snippet…**, **Back up configs** or, under **More jobs**, **Run script…**,
**Send file…** or **Fetch file…**. The "…" of its details sheet has the same
entries. The active saved filter has **Run snippet…** and **Back up** beside
it and the others in its "…". Or press **New job** at the top of the Jobs
view, which runs on the folder chosen beside it.
With several hosts selected, the context menu offers only the jobs, each on
exactly those hosts.

A job opens as a tab. For a snippet you pick the snippet, then fill in any
variable that some host cannot supply itself (you are asked once, and the
answer applies to every host that lacks it). Then comes the pre-flight list.

## The pre-flight list

Before anything connects, enodix works out what would happen and shows it:
the hosts that **run**, and the hosts that are **skipped**, each with the
reason. You can read it, go back, or start. Nothing has been sent yet.

Above the hosts stands what every host is sent; **Show lines** on a host has its
own, to the letter. A host marked **Will be refused** runs, but its host key is
not trusted on this computer yet, so the job will not log in to it: connect to
it once in a terminal first. How many hosts run at once, the time limits and
what counts as an error stand below the hosts.

A host is skipped when:

- it is reached over telnet or on a serial console and does not answer its
  login from its credential profile (see [Telnet hosts](#telnet-hosts) and
  [Serial consoles](#serial-consoles)): a job cannot type a login;
- it is reached over raw TCP: it has no login a job could answer, and a send
  file or fill-in job needs SSH;
- it is reached over telnet or serial, and the job sends a file or fills in
  from devices: those run over SSH only;
- it has no platform, or its platform has no usable definition, so enodix
  does not know its prompt;
- it has no credential profile, or its profile is not set up on this
  computer (a job cannot ask you for a login);
- a jump host on its way has no stored credential profile, and the app is not
  connected to it now (see
  [below](#hosts-behind-a-jump-host-that-asks));
- its jump host or its proxy is set but
  [cannot be read](inventory.md#problems-in-files);
- its private key is encrypted and no passphrase is stored or was given in
  this run of the app (a job cannot ask for one: connect to the host in a
  terminal and tick **Remember until the app closes**, or save it in the
  profile);
- its login uses the key file of a
  [security key](credentials.md#security-keys), which needs a touch each
  time; or a jump host's does, and the app is not connected to it now (see
  [below](#hosts-behind-a-jump-host-that-asks));
- the platform has no show-config command (for a config backup);
- the app does not know how to ask its platform for its neighbours (for a
  [neighbour search](neighbours.md));
- for a file, it has no destination: no folder was typed and its platform
  has no file folder (or its platform definition is refused, which the
  list says with the reason), or the destination uses a host variable the host has
  no value for;
- it is no longer in the workspace.

The list also tells you which hosts are **production**. You tick one box to
confirm them all before the job can start, and the tab shows their names.

If a host would be sent a command that can take a device down (`reload`,
`write erase`, `request system reboot` and the others listed in
[Sessions](sessions.md#commands-that-take-a-device-down)), the list names
the line and its hosts, and the job starts only once you tick the box under
it. On production hosts it always asks; elsewhere the same preference as
for pastes decides.

If a host's SSH key has not been trusted yet (the device's, or a jump
host's), the host stays in the list with a warning: the job will refuse it.
Connect to it once in a terminal and choose **Trust and remember**, and the
warning goes. A key that has changed is not noticed here; the run refuses
it.

If the `_folder.yaml` of a folder has a [problem](inventory.md#problems-in-files),
the list names the file, what is wrong with it and the job's hosts below that
folder, the skipped ones too: a setting they should get from it, such as a
credential profile, may be missing. It does not stop the job. Where the
file's `environment` cannot be read, those hosts count as production and are
confirmed with the others. Where its jump host or proxy cannot be read, they
are skipped: the job could reach them only around it.

### Hosts behind a jump host that asks

Nobody answers a login while a job runs. A host behind a jump host with no
stored profile, with a key whose passphrase would be asked, or with a security
key that needs a touch, is therefore skipped, unless the app is logged in to
that jump host already: the job then goes over the [shared
connection](sessions.md#shared-connections-to-jump-hosts), and the list says
which one, who logged in and when.

Otherwise the list offers **Log in to … now**. You answer the host key, the
password or the code in the job's tab, or touch the security key when the tab
says so, the list is made again, and the hosts behind it run. A host whose own
login needs a touch stays out. A jump host with any other stored profile needs
none of this: the job logs in to it by itself, once for all its hosts. If it
asks for a one-time code on top of the stored password, which the app cannot
know beforehand, the hosts behind it fail with that reason; the list offers
**Log in to … now** for such a jump host too.

The list holds the connections it counts on for ten minutes. If one is gone when
you start, nothing is started and the tab offers **Plan again**: a run is never
smaller than the list you read. A running job keeps its connections until it
ends, also when you lock the computer and when the login turns 12 hours old. It
leaves one whose profile you change or delete, or whose host key is no longer
trusted, and logs in again if it can ([shared
connections](sessions.md#shared-connections-to-jump-hosts)). **Close shared
connections** does end them: the hosts it is on and those it has not reached yet
behind that jump host fail.

With sharing off (Settings, **Share jump host logins**: never), each host
logs in to its jump hosts itself, and nothing can be logged in to beforehand.
A [schedule](#schedules) never counts on an open connection.

A script's tunnels go on over an open connection after the vault is locked, but
the app does not log in to a jump host or a proxy for them again. If the
connection is lost meanwhile, the script's next connection fails, saying the
vault was locked: unlock it and run the script again. Nor does the app open a
tunnel to a host whose address, jump hosts or proxy changed after the list was
made: run the script again for the new way.

**Hosts at once** sets how many devices run in parallel: 10 to start with,
from 1 to 50.

### The lines each host will be sent

For a snippet or a config backup, each host's row has **Show lines**. It
opens the exact lines that host will be sent, in the order the job sends
them: the platform's privilege command (`enable`), the enable secret when
the device asks for it, the paging command (`terminal length 0`, sent once)
and then the snippet's lines with the host's own variables filled in. This
is how you see, before it runs on forty devices, that
`no ip route 0.0.0.0 0.0.0.0 {{gateway}}` became the right gateway on each.

Secrets are never shown: the enable secret and the answers to variables
that look like secrets (a name with `password`, `secret`, `token` and the
like) appear as `********`. A host whose lines are not the same as most
hosts get is marked **Differs from the other hosts**, so one odd gateway
among forty stands out. **Copy all as text** puts every host's lines on the
clipboard, each under `# host name`, with the secrets hidden.

The lines are tied to the start. If anything changes after you looked (a
variable, the snippet, the platform, the credentials), Start refuses with
"what the job sends changed since pre-flight showed it" and sends nothing:
plan the job again and read the lines again.

### Timeouts

Two times decide when a device has taken too long:

- **Quiet time**: how long a device may show nothing at all, without its
  prompt, after a line is sent (or after the login). 60 seconds unless set;
  a command that keeps printing is waited for.
- **Longest command**: how long one command may go on, quiet or not, without
  getting back to the prompt. 30 minutes unless set. It ends output that
  never stops.

Both are in seconds, from 1 to 86400 (a day), and appear in the pre-flight
step of a snippet job. Leave one empty to use the platform's, or the app's
if the platform sets none. A job's own setting wins over its platform's,
which wins over the app's, and each host's line in the pre-flight list says
which applies ("Quiet time 120 s (its platform's)"). Hosts at once, the quiet
time and the longest command are saved with the job (see
[Saved jobs](#saved-jobs)).

## Nothing is asked mid-run

A job never stops to ask you anything. A host whose key is not trusted, or
whose login asks a question (a one-time code, say), fails with a reason that
says so, and the other hosts carry on. One device failing never stops the
rest, except one: a device that refuses the password (see
[A wrong password](#a-wrong-password)). **Cancel job** ends the run; devices
already finished keep their results.

Each device gets its own headless session, opened the way a terminal opens
one: its credential profile, its jump hosts, its legacy-crypto setting. Your
open terminals are not touched, and job sessions are not logged. That the job
ran, on which devices and how each of them ended is in
[the record of the logs](sessions.md#job-runs-pastes-and-approvals-in-the-record).
Where your organisation [requires session logs](policy.md#session-logs) and that
record cannot be written, every host fails with that reason and nothing is sent.

On each device a job:

1. waits for the prompt;
2. enters privileged mode, if the platform needs it (see
   [Platform definitions](#platform-definitions));
3. turns paging off, if the platform needs it;
4. sends the snippet one line at a time, waiting for the prompt after each
   (or runs its steps, see [Snippets with steps](#snippets-with-steps)).

### A wrong password

Many networks check every login against one account on a server (TACACS+,
RADIUS, Active Directory), which locks it after a few wrong passwords. A job
that sent a wrong password to every device would lock it for everybody, so
it does not:

- **One device first.** Until a device has accepted a credential profile's
  password, one device at a time is sent it and the others wait. Devices
  that let you in before go first. Once one accepts it, the rest run in
  parallel, as many at once as you set. A device that says nothing for 30
  seconds after the password is no longer waited for: the next one tries.
  A device that waits says for which one: "waits for r1 to accept the same
  password".
- **The others are not tried.** When that device refuses the password, the
  others with the same username and password show as **Not tried**, with the
  reason: "r1 refused the password". Nothing was sent to them. The same goes
  when two devices in a row take the password and hang up or say nothing
  (over telnet and serial: show neither a prompt nor the login question
  again).
- **Go on anyway.** Some networks have an account on each device, and one
  that differs says nothing about the rest. **Go on anyway…**, in the job's
  results and in the run's tab, plans the job again for the devices that were
  not tried, and then logs in to every one of them. In the pre-flight, tick
  **Go on anyway if a host refuses the password** to do so from the start.
  A device that refuses a password after another one accepted it in the same
  run fails alone, without any of this.
- **One device can hold the others up.** The app cannot tell a wrong password
  from a device that refuses a right one, and it does not risk your account to
  find out: the devices with that password, and a schedule's later runs on
  them, wait until you go on or a device accepts it.
- **Nothing after Cancel.** Once you cancel a job, none of its devices is sent
  a password any more, whether it waited for another one or not.

What a wrong password costs the account: one failure, or two when the device
offers both of SSH's ways to send a password (the password method and
keyboard-interactive) and was never logged in to from this computer. For a
device that let you in before, the job uses the way that worked then, once.
With **Go on anyway** it costs that much for each device.

A jump host counts as well: when it refuses the password, no device behind
it is tried. The other profiles of a job are not held up by this, and
neither are logins with a key, an agent or a certificate.

Each run counts by itself. Two jobs, or two schedules due at the same time,
that log in with the same wrong password cost this much each.

A Python script logs in by itself, with a library such as Netmiko or
scrapli: nothing of this holds a script job, so try a new password on one
device before you run a script on many.

### Pagers

A device that still pages (`--More--` waiting for a key) is answered: when
the last line shown matches the platform's **Pager** pattern and the device
stays quiet for a moment, the job sends a space, and nothing of the pager
line (or what the device sends to erase it) is kept in the output. The built-in
patterns match `--More--`, ` --More-- `, `-- More --`, `---(more)---`,
`---(more 34%)---` and `<--- More --->`. A line you typed is never taken for a
pager, and only a pager that is the whole line counts. Turning paging off with
the platform's command is still faster; this is for devices that page anyway.
The space that answers a pager is sent during the run, so the lines pre-flight
shows do not include it.
Change `pager_pattern` for a platform in `_platforms.yaml`; blank turns the
answering off for it.

### Log messages on a console

A device shows its log messages on the console wherever the cursor is. IOS
without `logging synchronous` does not show its prompt again after one, as
with the `%SYS-5-CONFIG_I` message at every `end`: the device is ready, but
its last line is the message, or empty. When a whole prompt line was shown
since the last line was sent, the last line is now a log message (or empty,
with other lines before it) and the device has been quiet for 3 seconds, the
job presses Enter once, to see the prompt again. It does not when something
else was written behind the message, as when someone at the same console types
there. The steps of a
snippet do the same, in a job and in a terminal, and so do a
[paste that waits for the prompt](sessions.md#paste-safety) and the job before
it logs out of a serial console (unless you stopped it in the middle of a
snippet's steps). A device that is only slow, with no prompt shown yet, gets no
Enter, and neither does one that showed a line which only looks like a prompt
(`----->`): a prompt other than the one the line was typed at counts when a
message such as `%SYS-5-CONFIG_I: ...` comes right after it. If another message hides the prompt that Enter brought
back, the host fails with "no prompt after …" as before.

With a **Prompt pattern** that matches only the end of the prompt (`[>#]`), the
job knows only the prompt it typed the line at: it does not press Enter after a
line that changes the prompt (`end`), nor after logging in.

### Stopping at the first error

A device that refuses a line (`% Invalid input detected`) still shows its
prompt, so lines sent after it would land out of context. So a host stops at
the first line its device prints that matches its platform's **Error
patterns**: it fails with that line, what was sent and how many lines were
left, and is sent nothing more. Only what the device prints counts, never the
echo of the line you sent. The pre-flight list says, for each host, which
rule applies: the patterns it stops at, or that the job carries on.

The built-in patterns match the messages that say a command was refused
(`% Invalid input`, `% Incomplete command`, `% Ambiguous command`,
`% Unknown command`, `syntax error`, `Error:` and the like), and those that
say your login may not run it: `Command authorization failed.` and
`% Authorization failed.` (`ios` and `eos`), `% Permission denied for the role`
and `Error: AAA authorization failed` (`nxos`). Some device
messages only inform and do not stop a host: warnings, syslog lines such as
`%LINK-3-UPDOWN`, and `%` notes such as `% Interface ... IPv4 disabled`.

A refusal whose message does not start with a refusal word is not caught,
for example IOS `% 10.0.0.0 overlaps with Loopback0` or EOS
`% Address 10.1.1.1/24 is already assigned to interface Ethernet2`. Add a
pattern for it in `_platforms.yaml` if you need to stop at it.

There are two ways out when a snippet is expected to print a matching line:

- Tick **Carry on after errors** on the snippet step (or save the job with
  it) to send every line whatever the device answers. It is off unless you
  set it, and a saved job keeps it.
- Change `error_patterns` for the platform in `_platforms.yaml`. A platform
  with no error patterns never stops a host.

If a secret was typed for you (such as an enable password), it is hidden in
the output as `********`.

### Snippets with steps

A snippet with steps (see [Snippets](snippets.md)) is never sent as lines.
Each host runs its steps the way a terminal runs them: a line is sent, the
step waits for what it waits for (the prompt, or a pattern of its own), the
device's questions get the snippet's answers, a value a step keeps comes
from that host's own output, and a step with **if** or **unless** runs or is
skipped by what that host showed. The job logs in, enters privileged mode
and turns paging off first, as for any snippet.

The job tab shows the steps when you pick the snippet. In the pre-flight
list, **Show lines** shows for each host the paging command and then what
the steps do, one line each, with the host's values filled in (and
`{{name}}` where a step's kept value goes): the answers, the stops, then
each step. A line a step sends that can take a device down is named there,
and Start waits for your yes as for any job. Production hosts are confirmed
as for any job. What pre-flight showed is what runs: if the snippet's steps
change after you looked (a line, a wait, a timeout, an answer, a condition),
Start refuses and nothing is sent.

A host fails at the step it reached, with the reason, and is sent nothing
more, when:

- one of the snippet's **stop** patterns shows;
- a line its platform's error patterns match shows (unless **Carry on after
  errors** is ticked; the snippet's own stops still apply then);
- a wait runs out: the device asked something no answer of the snippet
  matches, or never came back to its prompt;
- a value a step was to keep does not show, or is refused (it would act on
  the device: a blank, a pipe, a line break);
- its session ends before the last step.

The other hosts carry on. The run keeps each host's output, and the
failure says at which step and after which line ("Stopped at step 2 (after
"copy running-config startup-config"): ..."). A step's own timeout (30
seconds unless the snippet says) is what a job waits for; the job's quiet
time and longest command apply to the login, privileged mode and the paging
command. A pager (`--More--`) is answered with a space while steps run too, as in
[a job's other lines](#pagers), and is not kept in the output.

A step that logs out (`exit`) ends the host as done when no step after it
would run: there is none, or each has an **if** or **unless** that does not
hold on what the device showed. A failure on a platform error line quotes
the line the device printed.

![Per-device job output](../images/job-results.png)

## Results

Every run is kept on this computer, outside the workspace, until you delete
it or it is older than [the days you chose](#deleting-old-runs). Open a running job's **Open run**, or choose a past run under **Past
runs** in the **Jobs** view. A run started from a [saved job](#saved-jobs) or by a
[schedule](#schedules) names it. Runs that a schedule or `enodix-cli` makes are
added while the view is open, within a few seconds, and so is how they ended. For
a config backup whose [git store](config-backups.md#keep-a-copy-in-a-git-repository) could not be updated, the
list says so and the run's tab says why. Each device shows as done, failed (with the
reason), not tried (after another one refused the password, see
[A wrong password](#a-wrong-password)) or cancelled, and clicking it shows its
output. A warning above them names the devices whose login
[a coming release refuses](legacy-crypto.md#rsa-login-keys), if there are any;
they count as done all the same.

From a run you can:

- **Show as table**: what the devices answered to a show command, side by side
  ([Results as a table](#results-as-a-table)).
- **Search**: type text to search every device's output at once. The result
  lists each device that shows it, with the matching lines and their line
  numbers (up to 100 lines per device are listed; the count covers them all).
- **Compare**: pick one device and compare its output with another device in
  the same run, or with the same device in an earlier run of the same job.
  The second is the quick way to see what a change did.
- **Save to…**: copy the whole run (its description and one text file per
  device) into a folder you choose. **Browse…** picks the folder.
- **Go on anyway…** (when devices were not tried): plan the job again for
  those devices, to log in to every one of them.
- **Run again…**: plan the same job again on the same target, as the
  workspace is now. Hosts added to the folder since are included, and hosts
  that are gone are skipped. A run does not keep your answers to variables
  whose names look like secrets (password, secret, key, token, community and
  the like), so Run again asks for them again. Where it shows the line it
  sent, an answer is hidden as `********`: in the device's echo of the line
  (the prompt, then the line you sent) and in the error message that quotes
  the line ("no prompt after ..."). It is hidden only there, never by
  searching the text for it, so an answer such as `1`, `a` or `show` cannot
  turn ordinary output into asterisks. What a command prints is the device's
  and stays as it was, an answer in it included. The echo is recognised even if the device shows its blanks differently
  or wraps it over several lines, if a log message breaks it, and if the device
  scrolls a long line sideways. While a snippet's [steps](snippets.md) run, an
  answer is hidden wherever it shows, also broken over two lines. A device that does not echo shows
  nothing to hide, and its output is left as it is.
- **Delete…**: remove the run from disk.

**Settings → Session logs → Check the logs** says whether a run is still as it
was kept: the hash of each output file and of the run's description is in
[the record of the logs](sessions.md#job-runs-pastes-and-approvals-in-the-record).
A file you change here, or a run you delete by hand on the disk, is named there.

Output can contain whatever the device printed, passwords and keys included.
Nothing is encrypted, and nothing is deleted for you unless you ask for it
(below). Runs kept by versions
before this one held your answers to secret-looking variables in their
description file; the first start of this version removes them from those
files (and says how many) and touches nothing else.

### Results as a table

After a snippet has run, **Show as table** (in the finished job, or in its run
under **Past runs**) puts the answers of all devices in one table, a row for
each interface, neighbour, route or whatever the command lists. Nothing is sent
to a device for it: the table is read from the output already kept, so it works
for older runs too.

- Click a column's name to sort, again to sort the other way, and a third time
  for the order the devices gave. Ports sort by their numbers.
- **Filter the rows** keeps the rows that hold every word you type.
- Click a device's name to see its text; **Show as table** goes back.
- **Save as CSV…** writes every row, also those filtered out.
- If the snippet has several show commands, choose one at the top. It does not
  matter how a command was typed: `sh ip int br` is found as
  `show ip interface brief`. Where it is short for several commands that have
  templates, none is guessed (`sh int br` on NX-OS: `brief` or `breakout`), and
  the reason is listed: type more of it.
- A device with no row in the table is listed under it, with the reason: its
  platform has no template for the command, say, or it was not sent it.

`show version` has the same first columns on Cisco IOS, IOS XE and NX-OS, Arista
EOS and Juniper Junos: model, version, serial and uptime. (Junos Evolved prints
lines that the template does not know, so it gives no table.) The other commands
have the columns of their platform's template. Columns that are empty for every
device are left out and named under the table.

**Which commands work.** enodix ships the templates of
[ntc-templates](https://github.com/networktocode/ntc-templates), about 990 for
the show commands of many platforms, unchanged. They are written by network
engineers for the text a device prints, so there is nothing to turn on at the
device. A command that has no template for the device's platform gives no table
and says so. That is so for every command of Nokia SR Linux and FRR: nobody has
published templates for them. A device needs a platform (or one it answered as),
and an answer in an unusual format may give no rows: the text is always there
to check.

A template fits the software it was written for. When a device prints a line
that its template does not know, enodix makes no table of that answer instead of
one with holes, and says which line it was. We know of `show version`,
`show interfaces` and `show system uptime` on Junos Evolved 25.4, and
`show ip route` on Arista EOS 4.36. A template of your own can take the place of
the shipped one, and ntc-templates takes corrections from anyone.

Two limits: an answer that takes longer than 5 seconds to read is given up, and
the window shows the first 20,000 rows, while the CSV file has them all.

#### Your own templates

Put TextFSM templates in a folder `_templates` at the top of the workspace, so
that your team shares them. They come before the shipped ones.

- Name the file after the platform and the command, with `_` for blanks:
  `_templates/srlinux_show_version.textfsm` reads `show version` on `srlinux`.
  A file with the name of a shipped template replaces that one.
- Or add a file `_templates/index`, in the format of ntc-templates, if a
  template serves several commands or their short forms:

  ```
  Template, Hostname, Platform, Command
  my_bgp.textfsm, .*, cisco_ios, sh[[ow]] ip bgp su[[mmary]]
  ```

A template looks like this; the [TextFSM
documentation](https://github.com/google/textfsm/wiki/TextFSM) explains the
rest:

```
Value INTERFACE (\S+)
Value STATE (up|down)

Start
  ^${INTERFACE}\s+is ${STATE} -> Record
```

If a template cannot be read, the table says which file and line.

### Deleting old runs

What devices printed is safer gone than lying on the disk for years, and a
schedule adds a run each time. In **Settings**, under **Job runs**, set
**Delete job runs after** to a number of days. It is 0 as it starts, which
deletes nothing. If the number you type would delete runs at once, the app
says how many and asks first.

From then on, runs that ended more than that many days ago are deleted, with
their output, when a workspace is opened, when a job ends in the app, and
when `enodix-cli run` or `backup` runs (a schedule does). It counts for the
runs of every workspace on this computer. It is a preference of this
computer: a workspace cannot set it.

These stay, whatever their age:

- The newest run of each saved job, and of each schedule. If the newest did
  not run at all, the newest that did stays as well. If the newest run of a
  saved job was on some of its devices only (**Go on anyway**, or a limit given to
  `enodix-cli`), the newest on its whole target stays too.
- In a workspace that is not the open one, the newest run of each thing that
  was run on each target: the app does not know which jobs are saved there.
  The same goes while the open workspace's `_jobs.yaml` has an error.
- A run in which a password was refused, until a device (or, where a jump host
  refused it, a jump host) accepts it in a later run: a [schedule](#schedules) is held by it.
- A run that is still going, and one whose description cannot be read.

A run keeps the name of the saved job it was started from. The newest run that
did the same as a saved job (its snippet or script, its target and its answers)
stays as well, whatever name it has: the job may have been renamed since, or the
run was kept by an older version, which kept no names. To keep a run for good, use **Save to…**.

## Saved jobs

When a job is at pre-flight (or open as a past run), **Save as job…** keeps
it under a name. Saved jobs are listed under **Saved jobs** in the **Jobs**
view; one click plans the job again and opens its pre-flight list. A job
whose snippet, script, folder, filter or host has since gone says so instead
of running.

Saved jobs live in `_jobs.yaml` at the root of the workspace, so the team
shares them through git. Each entry has one step (`snippet`, `script`,
`send_file` or `fetch_file`) and
one target (`folder`, `filter` or `host`):

```yaml
Madrid versions:
  snippet: Show version     # a snippet of the workspace, by name
  folder: Europe/Madrid     # every host under a folder ("" is the root)
Core interfaces:
  snippet: Interface
  answers:                  # optional: values for variables no host fills
    interface: Ethernet1
  carry_on: true            # optional: carry on after errors (off if missing)
  quiet_timeout: 120        # optional: seconds quiet before a host fails
  command_timeout: 3600     # optional: seconds one command may take
  parallel: 5               # optional: hosts at once
  filter: Core              # the hosts of a saved filter, by name
Check one router:
  script: scripts/check.py  # a Python script, relative to the workspace root
  host: Europe/Madrid/mad-core-1.yaml   # one host, by its file
Stage the image:
  send_file: 'C:\Images\image.bin'   # a file of this computer, whole path
  destination: 'flash:'     # optional: each platform's file folder if missing
  overwrite: true           # optional: off if missing
  folder: Europe/Madrid
Collect crash files:
  fetch_file: 'flash:crash.txt'       # the file on each device
  into: 'C:\Crash files'    # a folder of this computer, whole path
  folder: Europe/Madrid
```

Variable answers are saved with the job, except for variables whose names
look like secrets (password, secret, key, token, community and the like):
the form says "Not saved, asked at each run", and running the saved job asks
for them. If you put such an answer in the file by hand, the **Jobs** view
tells you it is no longer used and asks you to remove it; the app never uses
or shows it.

A config backup and a neighbour search cannot be saved as jobs.

### Saved jobs that move files

A saved job that sends or fetches a file names a path on a computer, and the
workspace may come from somebody else: their job could send one of your files
to a device, or write files on your disk. So the app asks before it runs such
a job here for the first time. The question shows the file or folder on this
computer, where it goes to or comes from, the hosts, and whether it replaces
files. Until you say yes, the app does not even look whether the file is there.

- Your yes covers exactly that, on this computer. If the job's path,
  destination, hosts (another folder, filter or host) or overwrite changes, or
  the folder or host it runs on gets another name, the app asks again. A path
  with variables is covered as it is written: the pre-flight shows what it
  is for each host, and it changes with the host's fields.
- A job you save yourself needs no question here. The others who use the
  workspace are asked on their computers.
- `enodix-cli run` and a schedule cannot ask: they refuse the job until you
  said yes in the app.
- **Settings → Approvals on this computer** lists your yes and takes it
  back.
- A link in the workspace folder that leads out of it is not followed: the job
  is refused and says where the link leads. If you mean that place, choose it
  itself. A link that stays inside the workspace works, and so does one outside
  it. If the path leads somewhere else by the time the job runs, nothing is sent
  or written.
- The whole path goes into `_jobs.yaml`, which everybody who has the
  workspace can read. A path that is not whole (`images\x.bin`) is refused.

## Schedules

A saved job or a config backup can run by itself: every day at a time, on
some days of the week at a time, or every few hours from a time of day.
**Schedules** in the **Jobs** view lists the open workspace's, each with
what it runs, when it is next due and how its last run went (click that to
open the run): how many hosts were done, failed, were not tried or were left
out, and whether the git store failed. Hosts left out show as a warning,
unless you ticked **Hosts left out do not count as a failure**.

**New…** asks for a name, what it runs (a saved job, or the config backup),
on which hosts (the job's own or every host, a folder, or a saved filter)
and when. **Review the plan** then shows what each run will do, as
`enodix-cli` will plan it: the hosts that run and how many at a time, every
line each one is sent (or the file it gets, or that is fetched from it), the
ones left out and why, and hosts whose key is not trusted yet (a scheduled
run never trusts a key: connect once from a terminal first). Production
hosts and the lines the command guard asks about are left out unless you
tick **Run on production hosts too** or **Send the lines the command guard
asks about**; ticking one shows the plan again. A host whose private key
needs a passphrase runs only if the passphrase is saved in its credential
profile: one you typed and let the app remember until it closes is not there
when the schedule runs, so the review leaves the host out. **Set schedule**
keeps the plan you saw: each run checks that its plan is still that one, and
when the job, its hosts or how they are reached change, it runs nothing and
is listed as **not run**, with "The plan changed: review it again" beside
the schedule. **Review…** shows the plan again and sets it.

How the app runs it:

- On Windows, a task in Task Scheduler, in the folder named after the app.
  It runs as you, only while you are logged on, and stores no password, so
  it reads your saved logins from Windows Credential Manager. It starts the
  app's program, which opens no window, and that starts `enodix-cli` with
  no console window, so nothing shows on screen.
- On Linux, a systemd user timer and service (`enodix-schedule-<id>` in
  `~/.config/systemd/user`). It reads your saved logins from the Secret
  Service, which answers only while you are logged in. If the computer
  sleeps through a time, systemd starts the run when it wakes up: more than
  10 minutes late, it runs nothing and is listed as **not run**, "too late".
  The same goes for a time that passed while the schedule's run before it was
  still going, when that ends more than 10 minutes later.
  That goes for the service started by hand at another time too: run the job
  from the app instead.
- A scheduled run never uses the vault or the open app's logins: with the
  vault on, each run is kept as **not run** (the Schedules list says so
  when you set one). Keep the logins a schedule needs in the system
  keychain. Where your organisation's [policy](policy.md#the-vault) requires the
  vault, no scheduled run can log in, and each is kept as not run.
- A schedule does not send a refused password again. When a device refused
  a credential profile's password in the last run, the next runs log in to no
  device with that profile: those devices show as **Not tried**, with which
  device refused the password and when, and the Schedules list counts them.
  It goes on once you change the profile in the Logins view, or once you
  run the same job yourself and a device accepts the password. Do that too
  when you changed a password in a secret manager and not in the app, which
  cannot see that change.
- The same goes when two devices took the password in the last run and hung
  up or said nothing, and none accepted it: many devices do that with a wrong
  password. A device that ends the connection saying "too many authentication
  failures" has refused it. An outage that breaks off the logins of two devices holds the
  schedule too: run the job yourself once it is over. One device alone holds
  nothing, as it may have trouble of its own, so a schedule for a single
  device that hangs up on a wrong password sends it in each run.
- A jump host that accepts the password, in that run or in a later one, does
  not let the schedule go on when it was a device that refused the password or
  did not answer: it says nothing of the devices behind it. Where only the jump
  host still uses that profile, it does.
- Schedules are kept on this computer, in the app's data folder, by the
  workspace's id: never in the workspace, so a colleague's copy of it
  never runs anything on their computer.
- A schedule runs the folder it was set in. Copies of a workspace (another
  clone, a colleague's copy) share its id: opened from another copy, the
  Schedules list shows such a schedule as running that copy, in its
  folder, and changes nothing; change it from there, or remove it. When
  that folder can't be found (gone, or out of reach now: a network drive
  offline, say) or holds another workspace (you moved the workspace), the
  list says so: its runs fail until the folder is back, and **Run it
  here** moves the schedule to the folder open now. That is refused when
  what the schedule runs is not in the copy open now (its saved job was
  renamed or deleted, say): remove the schedule and set it again.
- Deleting a saved job removes its schedules in that folder; renaming it
  takes them along. When a colleague renames or deletes it in a shared
  workspace, the schedule stays: its runs are listed as **not run**, saying
  that the job is gone. Taking a workspace off the list of workspaces removes
  the schedules of its folder. A schedule's run is kept with the other
  runs, naming its schedule.
- When the app starts it checks the registered tasks: a schedule whose
  task is gone (removed in Task Scheduler, say) is registered again, one
  that differs (the app was installed elsewhere) is registered as it is
  now, and a task the app registered that no schedule has any more is
  removed. The Schedules list says what it did.
- Uninstalling on Windows removes the tasks (the schedules stay with your
  data, and a later install registers them again). On Linux run
  `enodix-cli unregister-schedules --yes` before removing the package
  ([enodix on Linux](linux.md#remove-it)).
- The portable copy and the AppImage cannot set schedules (their folder
  can move), and neither can the app on macOS yet.

The times are this computer's clock. On the night the clock moves forward
a time that does not exist (02:30, say) is shown as set, with "a time the
clock skips": when it then runs is Task Scheduler's or systemd's choice.
On the night it moves back, a time that happens twice runs once.

## Platform definitions

A job needs to know how to talk to each kind of device: what its prompt looks
like, how to turn paging off, how to get into privileged mode. A **platform
definition** holds that. A host picks one with its **Platform** setting, by
name or by one of its other names (ignoring case).

A definition holds:

- **Prompt** (required): a regular expression that matches the whole prompt
  line in every mode, such as `r1>`, `r1#` and `r1(config-if)#`. This is how a
  job knows a command has finished: the device is quiet and its prompt is
  showing.
- **Disable paging**: the command that stops `--More--` pauses, such as
  `terminal length 0`.
- **Privilege command** and **Privilege password prompt**: the command that
  enters privileged mode (`enable`) and a pattern for its password question.
  The job answers with the enable secret of the host's credential profile.
- **Show config**: the command that prints the configuration, used by
  backups.
- **Ignored lines**: a pattern for lines to leave out when comparing
  configurations (see [Config backups](config-backups.md)).
- **Error patterns**: a pattern for the output lines in which the device says
  it refused a command, such as `^% `. A snippet job stops a host at the first
  such line (see [Stopping at the first error](#stopping-at-the-first-error)),
  and a config backup whose answer begins or ends with one keeps nothing.
- **End of a configuration** and **Least configuration lines**: a pattern for
  the last line of a whole configuration, such as `^end$`, and, where a
  platform has no such line, the least number of lines one has. A config
  backup that does not fit fails and keeps nothing (see
  [What is not kept](config-backups.md#what-is-not-kept)).
- **File folder**: where files belong on the device, such as `flash:` (see
  [Files on a device](files.md)).
- **Other names**: names a host may use for the same platform, such as
  `arista_eos` or `cisco_ios`, which suits workspaces imported from Nornir.

enodix ships definitions for these platforms. A host's platform may use any
of the other names shown:

| Name | Other names | Show config |
| --- | --- | --- |
| `srlinux` | `nokia_srl`, `nokia_srlinux`, `srl` | `info flat` |
| `eos` | `arista_eos`, `ceos`, `arista` | `show running-config` |
| `frr` | `frrouting`, `vtysh` | `show running-config` |
| `ios` | `cisco_ios`, `cisco_xe`, `cisco_iosxe`, `iosxe`, `ios-xe`, `cisco_ios_ssh` | `show running-config` |
| `nxos` | `cisco_nxos`, `nxos_ssh`, `nx-os`, `cisco_nxos_ssh` | `show running-config` |
| `junos` | `juniper_junos`, `juniper` | `show configuration \| display set` |

### Correcting them in the app

Choose **Platform definitions** in the menu of the workspace's name, at the
top of the Hosts view. The tab lists every definition, marked as built in, changed or your
own. One that no real device has been tried with yet, only the vendor's
manuals (`nxos` so far), says **not verified on a real device** there and
where you choose a host's platform. **Edit** changes one, **New platform…** adds your own, **Reset** puts a
changed built-in one back, and **Delete** removes one of yours. If a pattern
cannot be used, the definition stays listed with the reason, and no host uses
it until you fix it.

Your changes go in `_platforms.yaml` at the root of the workspace, which the
team shares. A built-in name changes only the keys you give; an empty value
clears a built-in one:

```yaml
mikrotik:
  prompt: '\[\S+@\S+\] >'
  other_names: [routeros]
  show_config: /export
eos:
  disable_paging: terminal pager 0
```

### Approving the workspace's definitions

A definition decides what a job sends, and its privilege password pattern
decides when your enable secret is typed. Whoever can change the workspace
can change `_platforms.yaml`, so a definition the workspace adds, or a
built-in one it changes, is not used for a job or a backup on login until
you have approved it on this computer.

Pre-flight names each host's platform, and adds "(changed by the
workspace)" or "(the workspace's)" when the definition is not the built-in
one. A definition you have not approved is shown above the list with every
command and pattern it holds, and its hosts carry a warning: the job will
refuse them. The job cannot start until you approve it: read it, then
**Approve on this computer**; pre-flight is planned again and the warning
goes. Or go back and plan the job without those hosts. For a built-in
definition the workspace
changes, each changed value shows the built-in one under it, and a value
the workspace clears says so. A file job whose destination you left empty
uses the definition's file folder, so it needs the same approval; a
destination you type does not.

The approval is kept in the app's data folder, never in the workspace, and
covers the definition exactly as you read it: when any command, pattern or
name in it is changed in the workspace, it asks again. The same definition
in another workspace needs no second approval. Built-in definitions need none. Settings lists what
you approved and [takes it back](sessions.md#taking-an-approval-back). Taken
back while a job runs, the hosts still waiting for their turn are refused and
nothing is sent to them.

Saving in the **Platform definitions** tab approves the definition as you
saved it, on this computer only, when you had read all of it: when it is a
new one, or when the version you opened and the one it replaces in the file
are the built-in one or were already approved here. An edit to a definition someone else wrote, and that you have
not approved, is saved but not approved, so the next pre-flight shows the
whole definition and asks. The tab says which it was after each save.
Everyone else who uses the workspace is still asked.

## Python scripts as jobs

**Run script…** runs a Python script of your workspace once for all the
chosen hosts. The script reaches the devices itself, through the enodix
Nornir inventory, which shows it only the hosts of this job and hands over
only their logins. Pre-flight and the production question are the same as
for any job, and the script's output is kept like the other runs, as one
output. It needs a Python interpreter chosen in Settings. How to write
such a script is in the [Python guide](../../python/README.md). Your
organisation can forbid these jobs with a
[policy](policy.md#what-a-workspace-may-do); the tab then says so.

Pre-flight names the hosts that have **Legacy crypto** on. The Python
libraries lack the outdated algorithms such a device may need, so enodix logs
in to it for the script
([Python scripts](legacy-crypto.md#python-scripts)).

A script job can also drive a session you have open, once you let it:
`enodix.session("r1")` asks you with a card in the app, naming the job
and the open sessions of `r1`. Tick the ones it may type into and read;
none is ticked for you. What it types goes through the same checks as a
paste of it (the command guard, the production question showing the
lines), never into the multi-send group. While it holds a session, a card
lists it with **Take back**; typing, pasting or clicking in that session
takes it back too. The grant ends with the run. See
[Drive a session open in the app](../../python/README.md#drive-a-session-open-in-the-app).

## Telnet hosts

A snippet job and a config backup also run on hosts reached over telnet,
directly or through their SSH jump hosts, the same way a terminal reaches
them. A job cannot type, so the host must answer its login from its
credential profile: turn on **Answer the login (telnet, serial)** in its
settings (`answer_login: true`, see
[Sessions](sessions.md#logins)). The job's session then answers the
device's username and password questions from the profile, with the same
care as a terminal does, and once the device's prompt shows the job goes on
as over SSH: privileged mode with the profile's enable secret, paging off,
then the lines or the show-config command, each waiting for the prompt.

- Pre-flight of a snippet job or a backup marks each such host **telnet
  (unencrypted)**: the login, the
  enable secret and everything sent cross the network in the clear (behind a
  jump host, only the leg from the jump host to the device).
- A telnet host without the setting is skipped with that reason, rather than
  left to wait at its username question; so is one whose profile logs in
  with a key or the agent, which has no password to answer with.
- A device that echoes the password shows `********` in its place in the
  job's output.
- A wrong password is sent once, to one device: it asks again, nothing
  answers, and the host fails after its quiet time saying where it stopped.
  The other hosts with that password are not tried (see
  [A wrong password](#a-wrong-password)).
- The host's **Enter enable mode** setting does not matter to a job: it
  always enters privileged mode itself when its platform has a privilege
  command, and never twice.

## Serial consoles

A snippet job and a config backup also run on hosts reached on a serial
console, with the same rule as telnet: **Answer the login (telnet, serial)**
on, and a credential profile with a password. A console says nothing until
it gets Enter, so the job presses Enter once after opening the port; then
the session answers the login and the job goes on as over SSH.

- Pre-flight names the console's port in the host's row, and says whether
  the job logs out at the end.
- **One host at a time per port.** Hosts on the same port, in one job or in
  jobs started at the same time, wait their turn: each gets the port once
  the one before has logged out and closed it. A host waiting for its port
  shows **Waiting for COM3** (its port) and takes none of the job's places
  for hosts running at once. (Waiting rather than skipping, so that two
  names for one device, or a backup that starts while a snippet job runs,
  both finish.) On Windows `COM3` and `com3` are the same port.
- **A port open in a terminal is never shared or taken over.** Just before
  it opens the port, the job checks that no terminal has it; if one does,
  the host fails before anything is sent, saying so: close that session and
  run the job again. The other way round, a terminal that opens a port a
  job holds or waits for is refused with "a job is running on COM3".
- **Logging out.** Closing a serial port does not log out of the console:
  the next person on that console would find it logged in. At the end of a
  host the job sends its platform's **Logout command**, whether the host
  ended done, failed or stopped, once it had logged in, and only when the
  console's last line is its prompt (when a [log message](#log-messages-on-a-console)
  came after the prompt, it presses Enter first to see it again). A pager, a question, a command still
  printing or a silent console would take the line for something else: the
  job then sends nothing and says at the end of the host's output that the
  console may still be logged in. It says so too when the console answers
  the logout with a prompt again (a configuration mode that `exit` only
  left) or with a login question.
- The built-in platforms IOS, EOS and NX-OS log out with `exit`. SR Linux,
  FRR and Junos have no logout command: whether `quit` or `exit` logs out
  or only drops to a Linux shell depends on the account (vtysh started from
  bash, Junos as root). Pre-flight warns for those, and the job says it
  left the console logged in. Set `logout_command` in the platform's
  definition to give one, or `logout_command: ''` to clear a built-in one
  (see [Inventory](inventory.md#_platformsyaml)).
- A wrong password is sent once, as over telnet, and nothing is sent to log
  out of a console that never logged in.
- A console someone left logged in in a terminal is used as it is: the
  job's Enter lands at its prompt, which may already be privileged (`#`) or
  in a configuration mode, the job's lines run there, and the job then logs
  it out (from a configuration mode, `exit` may only leave the mode: the
  output then says it may still be logged in).

## Send a file

**Send file…** copies one file from your computer to each device, over SSH,
with a pre-flight that shows the file's name and size and where it lands on
each host. Three hosts receive at once unless you change it. It is covered,
with the Files tab, in [Files on a device](files.md).

## Fetch a file

**Fetch file…** brings one named file from each device into
`<folder>/<host>/` on your computer, over SSH, for tech-support bundles and
crash files. The pre-flight shows where each file comes from and the folder
it goes into. A file already there is never replaced: the new one gets a
numbered name unless you tick **Replace**. A host without the file fails with
the device's message and the others go on. It is covered in
[Files on a device](files.md#fetch-a-file-from-many-hosts).

Two things to know about the folders:

- A second host whose folder name is the same as an earlier one's (ignoring
  case, or after the name was made safe) gets `name (2)`, `name (3)`, given
  out in the order of the pre-flight list. Add or reorder hosts and a later
  run may use a different folder for a name that clashes, so do not rely on
  the number.
- The check that a host folder is not a link is made just before the file is
  written, not atomically. Someone with write access to the folder you
  chose, running on this computer, could swap the host folder for a link in
  that moment. Nothing guards against such a local user; choose a folder
  only you can write to. Two fetches into one folder at once never take the
  same file name: a name is taken by creating it empty before the download.

## Limits

- Snippet jobs, config backups and neighbour searches run over SSH, over telnet and on serial
  consoles (with **Answer the login** on); scripts, file jobs and filling in
  from devices over SSH only. Quick connections are skipped.
- The built-in platforms' logout commands were not tried on a real serial
  console; serial jobs were tested only against a console simulated inside
  the tests.
- A job never asks you a question. A login that needs a typed password or a
  one-time code, and a host key not yet trusted, fail that host.
- A device that stays silent for 60 seconds without showing its prompt fails;
  so does one that keeps printing for 30 minutes on a single command.
  Output beyond 32 MiB per device is read but not kept.
- Kept runs are not encrypted, and are deleted by age only if you
  [ask for it](#deleting-old-runs).
- A saved job takes a snippet, a script, a file send or a file fetch, never a
  config backup or a neighbour search.
- A schedule runs a saved job, or the config backup, but not a Python
  script. It runs only while you are logged on to this
  computer, and a run missed then (the computer was off or asleep) is not
  made up. On Linux a run that starts up to 10 minutes late still runs.
- A job runs a snippet's steps on each host but does not show which step
  each host is at while it runs: the result says where a host stopped.
- Steps run in a job were tested only against devices simulated inside the
  tests.
- A script job needs a Python interpreter set in Settings.
