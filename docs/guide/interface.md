# The interface

How the enodix window is laid out, what each part does and the keyboard
shortcuts. You need little of it to start: hosts on the left, terminals on the
right, and **Ctrl+K** for everything else.

![The enodix window, with its parts numbered](../images/window-map.png)

| No. | Part                                    | What it is for                                                                        |
| --- | --------------------------------------- | ------------------------------------------------------------------------------------- |
| 1   | [Activity rail](#the-rail-and-the-side-view) | Switches between Hosts, Snippets, Jobs, Backups and Logins; Settings at its foot |
| 2   | [Side view](#the-rail-and-the-side-view) | The view the rail selected, here the hosts of the workspace                           |
| 3   | [Tabs and panes](#tabs-and-panes)       | Sessions and other pages, side by side if you like                                    |
| 4   | [Header of a session](#the-header-of-a-session) | Where you are: environment, name, address, and what is worth knowing          |
| 5   | [Status line](#the-status-line)         | The vault, what runs in the background, and where your typing goes                    |

Three habits cover most of a day:

- **Double-click a host** to connect, or press **Ctrl+K**, type part of its
  name and press Enter.
- **Right-click** a host, a folder or a tab for what can be done with it. The
  "…" of its details or its header opens the same menu.
- **Ctrl+K** also takes what you want to do: "back up", "split", "theme". An
  address that is none of your hosts' opens Quick connect with it filled in.

On this page: [Which device am I typing into?](#which-device-am-i-typing-into)
· [The window](#the-window) · [Menus and the palette](#menus-and-the-palette) ·
[The host list](#the-host-list) · [Tabs and panes](#tabs-and-panes) · [Pages
that open in tabs](#pages-that-open-in-tabs) · [Jobs](#jobs) ·
[Settings](#settings) · [Themes, for your eyes](#themes-for-your-eyes) ·
[Notices and questions](#notices-and-questions) · [When something runs, waits
or fails](#when-something-runs-waits-or-fails) · [Windows of their
own](#windows-of-their-own) · [Shortcuts](#shortcuts) · [Limits](#limits)

## Which device am I typing into?

The window is quiet, so that the few things that matter stand out.

- **The environment is a line**, beside the host in the list, on its tab and
  beside its terminal: solid red for **production**, dashed for **staging**,
  dotted for **lab**. The line differs in shape as well as colour. The word
  stands in the header; production's is on red.
- **Which pane has the keys**: with several panes open, a bar in the accent
  colour over its tab and a thin frame round it, and the other panes' tab names
  are grey.
- **Production with the keys**: with several panes open, the production pane
  you type into gets a red frame. **Red frame** in Settings draws it for a
  single pane too.
- **State of a session** (on its tab and header): a filled circle is connected,
  a ring connecting, a cross closed.
- **The status line** says where your typing goes: **Typing goes to** and the
  session's name, or how many sessions of the multi-send group and how many of
  them are in production.

A paste of several lines asks before it is sent, and on production every paste
with a line break does, whatever the settings say ([Paste
safety](sessions.md#paste-safety)).

## The window

### The rail and the side view

**Activity rail** (left edge): icons for the side views Hosts, Snippets, Jobs,
Backups and Logins, with Settings (the gear) at the foot. Their names stand
under them; **Left rail** in Settings turns the names off, for a narrower rail.
Clicking the open view's icon folds the side view away; any icon while folded
opens its view. The Hosts icon is marked while workspace files have problems
and the view is not shown; the Jobs icon counts running jobs; Logins is marked
while profiles are missing. The Logins view also lists, under **Asked by
programs**, what scripts and other programs asked the app for lately.

**Side view**: what the rail selected, resizable by its edge (double-click
resets it). The side view, its width and whether it is folded are remembered.

### The top of the window

There is no system title bar. The top of the window is the app's own bar: the
rail and the side view's heading on the left, the tab bars across the rest.
Dragging an empty part of it moves the window (and snaps it to screen edges), a
double click maximizes or restores it; a tab, button or field never drags.
Minimize, Maximize or Restore, and Close sit at the right end of the top-right
pane's bar.

These three stay inside the window at every size it can take: as the window
narrows, the side view and the other panes give way, and the top-right pane
keeps room for one tab, an empty part to drag the window by, its "…" button and
the three buttons. The window resizes from its edges. Run and config history
windows have the same bar, with their title.

Windows 11's snap layouts menu on hovering Maximize is not offered (a drawn
button cannot have it); Win+Z and Win+arrow keys still snap.

### The status line

At the foot of the window, from left to right:

- The vault's state, with **Lock** or **Unlock** beside it (main window only).
- What goes on in the background, only while it does:
  - **Multi-send: n sessions, m production** while the group has members, in
    every window. It opens the list of members, with Leave and End group.
  - **n shared connections** while the app holds logged-in connections to jump
    hosts, in every window. The tooltip lists them; a click asks whether to
    close them.
  - **TFTP**, **SFTP** or **FTP** with its **address:port · n min** and
    **Stop** while such a server listens, in every window. In the main window a
    click opens its panel
    ([TFTP](files.md#a-tftp-server-for-devices-that-fetch-files),
    [SFTP](files.md#an-sftp-server-for-devices-that-fetch-files),
    [FTP](files.md#an-ftp-server-for-old-devices)).
- For the session that has the keys: **Typing goes to** its name, and the
  terminal's size.

### The first time

With no workspace open, the active pane shows the welcome view (recent
workspaces, open a folder, create a workspace, quick connect); side views that
need a workspace say so. The workspace switcher (Ctrl+Shift+O) says the same:
"Open an existing folder", never "add". A folder that is not there, a file
chosen as a folder, and a create over a folder that has files each say what to
do instead.

A folder that holds other things and no host file (a Documents folder chosen by
mistake) is asked about first, from the welcome view, the switcher or a recent
workspace whose folder changed: "Make this folder a workspace?" with its path,
saying no host files are there and that opening writes one small file,
`_workspace.yaml`, into it; Cancel (focused) writes nothing. An empty folder,
or one with host files, opens at once.

With a workspace open, the empty pane says that a double-click on a host in the
Hosts view connects it.

## Menus and the palette

### Menus

Menus all work alike: the arrows, Home and End move, a letter goes to the next
entry that begins with it, Right opens the list behind an entry with an arrow
and Left leaves it, Escape closes and gives the keys back. Shift+F10 or the
menu key opens the menu of a row of the host list.

### The palette

**Ctrl+K** finds a host, a snippet (`>`) or an action, by typing part of its
name. As it opens it lists the hosts you connected to last and what fits the
session in front. Besides the views, the imports, the servers and the network
tools it has:

- **every action of the session in front**, as its menu has them; one that
  cannot be used now says why;
- **everything in the menu of what is selected** in the host list, a host,
  several or a folder, with its name (Run snippet on…, Back up…, Files of…,
  Ping…, Move…);
- **the themes** (type "theme").

![The palette with a search for "mad-": hosts with their address and environment](../images/palette.png)

The hosts connected to last are remembered on this computer only, for each
workspace apart.

## The host list

- **Workspace menu**: the workspace's name at the top of the Hosts view opens
  **Switch workspace…**, **Search everything…**, **Workspace settings** (what
  every host inherits), **Platform definitions** and **Highlight rules**.
- **Add** (top of the Hosts view): **Host…**, **Folder…**, **Import** (CSV,
  Nornir, SSH config, SecureCRT, MobaXterm, PuTTY or KiTTY) and **Export
  hosts…**, all in the selected folder.
- **Saved filters** stand under the search field as words; the one applied is
  underlined, with **Run snippet…** and **Back up** on the hosts it shows. Its
  "…" has the other jobs and **Delete filter…**.
- **Export hosts…** is the last entry of the Hosts view's **Add** menu: it
  saves the hosts the tree shows (the typed words and the active filter) as CSV
  or JSON; a notice under the filter says how many were saved and what was left
  out (see [inventory](inventory.md#exporting-hosts)).

### The details of a host

A host's or folder's details, opened when asked for (the row's details control,
Ctrl+Shift+D, or a folder's context menu), over the lower part of the Hosts
view. It follows the selection and goes back to the tree with **Back to
the hosts** or Escape. It shows one item only: it closes when several hosts are
selected.

A host shows as a summary that fits the sheet without scrolling: name,
environment, address, jump host and proxy, Connect (and the other protocols), a
"…" menu, a short list (vendor, model, site, platform, credential profile) and
Edit host (Ctrl+Shift+E), which opens the host editor tab with every field.

### A host's menu

**A host's menu** is the same list in the tree (a right click) and behind the
"…" of its details: Files and Port forwards, Run snippet…, Back up config,
**More jobs** (Run script…, Send file…, Fetch file…, Fill in from device…, Find
neighbours…), Config history, Ping, Traceroute, Edit…, Move… and Delete…; the
tree's starts with Connect, the details have Session logs. A folder's menu has
New host…, New folder…, **Import**, the same jobs and its settings.

### Several hosts at once

Ctrl+click in the Hosts view's tree adds a host to the selection or takes it
out; Shift+click selects the hosts between the last one clicked and this one,
as the tree shows them (open folders only, and under a filter only the hosts
shown). The foot of the Hosts view says how many are selected, with a button to
clear them; Escape in the tree clears them too.

The context menu on one of them offers Connect (a tab for each host; more than
5 ask first, production hosts ask again), the jobs (Run snippet…, Back up
configs and, behind **More jobs**, Run script…, Send file…, Fetch file…, Fill
in from devices… and Find neighbours…), each on exactly those hosts, and Edit
setting… (one setting written to each, the files that will change listed
first), Move… and Delete… (which names the count). A folder's menu has Connect
to all hosts. Of the hosts opened in one go, one tries a stored password first,
and the tabs of the others say so while they wait; if it is refused, they close
as not tried, or leave a telnet or serial login to you
([Logins](sessions.md#logins)).

A plain click, a drag, a right-click on another row or another workspace ends
the selection; a host removed from the workspace leaves it. Folders are not
part of it: Ctrl or Shift on a folder is a plain click.

### When the workspace's folder is out of reach

When the workspace folder goes away (a network drive that disconnects, a folder
moved or removed), a notice at the top of the Hosts view says it cannot be
reached; the hosts loaded stay shown and nothing can be saved. The app looks
for the folder every few seconds and loads it again by itself once it is back.
A folder that comes back as another workspace (its `_workspace.yaml` names
another one) is not taken for the one that was open: the notice says so, and
Workspaces… opens it as what it is now.

### A new host and its login

The New host form refuses an address with a port after it (`10.0.0.1:2222`)
saying to set the Port in the host's details. The Credential profile setting
says what it takes (a profile of the Logins view, or a new name set up at the
first connection), and the Jump host setting that a host is named by its id; a
jump host named by its host name says which id to use. The first password saved
in a profile asks where logins should be kept, in the keychain or the vault
([credentials.md](credentials.md#where-they-are-kept)). A login asked at each
connection says how to keep it, the Logins view how a host uses a profile, and
the CSV and Nornir reports, after creating hosts, how to connect and give them
a profile.

### Addresses in an import

The CSV and Nornir imports refuse an address with a space in it, as New host
does, and report the row with the others left out; a CSV address with its port
(`10.0.0.1:2222`) is refused the same way unless "Split a port written after
the address" is ticked (then it is the Port setting), while a Nornir `hostname`
with its port gives the host that port. "Import 0 hosts" is off until a new
host is found or an existing one ticked.

## Tabs and panes

A tab holds a session or a page. Drag a tab to move it, within its pane, to
another pane or out of the window. The buttons at the right of a pane's tabs
open a new connection (**+**), split the pane to the right or down, and close
it. In a narrow pane they fold into its "…" menu, which also adds the pane's
tabs to the multi-send group. The divider between two panes drags and moves
with the arrow keys; a double click evens the two.

A session's tab can be renamed, and is marked when it printed something or rang
while it was not shown. A pane with several tabs has a list of them.

An empty pane offers the palette and quick connect: SSH with a password, a key
file or the agent, Telnet, serial, or a local shell on your own computer.

A restored layout ([Bringing the tabs
back](sessions.md#bringing-the-tabs-back)) shows each tab closed, with one
button to connect it, and a card with **Connect all** that leaves production
hosts to their own tabs. Its session windows open again too, where they were,
each with its own closed tabs and **Connect all**.

See [Sessions](sessions.md) for all of it.

### The header of a session

One line over each terminal, read like a prompt: the environment, the sign of
the device's role, the name, the address and what it goes through. After that
come only the things worth knowing, and, unless the session is connected, its
state. At its right end are **Files** (for SSH), **Snippets**, the search of
the terminal, and "…" with every action in three groups: **Terminal**, **Send**
and **Session**. The tab's right click opens the same menu. In a narrow pane
the buttons move into the menu.

| The header says                                  | What it means                                                                                                    |
| ------------------------------------------------ | ---------------------------------------------------------------------------------------------------------------- |
| **Forwarding n**                                 | It forwards ports. A click lists the open forwards of every session, each with **Stop**, yours marked **(yours)** ([Port forwards](sessions.md#port-forwards)) |
| **Forwards waiting**, **Forwards not open**      | A remote forward waits for the device and none is open; none is open and one failed                              |
| **X11**, **X11 full**                            | The device's programs may show their windows here; **Stop** ends it ([X11 forwarding](sessions.md#x11-forwarding)) |
| **Back up?**, **Backing up**, **Backed up**, **Not backed up** | How the backup on login goes ([Back up on login](config-backups.md#back-up-on-login)). At **Back up?** a bar under the terminal names the lines it would send |
| **Login answered**, **Login and enable answered** | The credential profile answered a telnet or serial device's login, and its enable password                       |
| **shared connection**                            | It goes over a [connection to a jump host](sessions.md#shared-connections-to-jump-hosts) that others use too; the menu has **Close shared connections…** |
| **Recording**                                    | What you type becomes a snippet's steps ([Record the steps](snippets.md#record-the-steps-from-a-session)); **Stop** opens them, **Discard** drops them |

Before a port forward of a workspace host first opens, and before X11 is on,
the session's pane asks. Forwards are added, changed and removed in the host
editor's **Port forwards**, your own under **Your forwards, on this computer**
([Port forwards](inventory.md#port-forwards)).

**Hex view** in the menu opens a panel below the terminal with the last 64 KiB
the session received from then on, as offset, hex and ASCII. **Record…** is in
the main window, with a workspace open.

### Under the terminals

- **Command window** (under the terminals, over the button bar; Ctrl+Shift+Y or
  "Command window" in the palette): a field for a line, or several, written and
  corrected before it is sent, and where it goes: **This session**, the
  **Multi-send group** or **Shown here** (the sessions this window shows, one
  per pane). Enter sends, Shift+Enter writes a new line, Up and Down walk what
  was sent, Escape closes it and gives the keys back to the terminal. It is in
  the main window; a session window has none. See [Multi-send](multi-send.md).
- **Button bar** (under the terminals, over the status line): the snippets the
  active session's host, folder or platform pins ([Snippets](snippets.md)), one
  click each. The arrow at its right folds it away in this window, in session
  windows too; a **Buttons** strip brings it back. No pins, no bar.

## Pages that open in tabs

Everything that needs room opens as a tab beside your terminals: the editor of
a host, a job, a past run, the history of a host's configuration, Settings, the
imports, the platform definitions, the highlight rules, the fill-in review,
neighbours, the configuration checks, the Python setup, and for each host its files, its port forwards
and the network tools. They have an icon and no connection dot, move, split and
close like session tabs, and never join multi-send.

Closing the tab of a platform, a highlight rule or a configuration check asks first if what you typed
in its form is not saved, and closing **Neighbours** if you have not added the
hosts you chose; Cancel has the focus. When a snippet, platform, highlight
rule or configuration check changes on disk while it has unsaved edits, its tab shows both versions,
with **Keep mine** and **Take theirs**. The host editor does so for each field
or entry that both sides changed (see
[Inventory](inventory.md#edit-files-by-hand-and-keep-them-in-git)).

### Files

An SSH host's files, titled "Files" and the host's name, opened from the host's
details sheet, the tree's context menu, and a session's menu or its tab's menu.
It opens in the window you asked in, the main window or a session window, each
Files tab with a connection of its own. It is not offered for telnet or serial
hosts, quick connections or local shells; asking again shows the open tab.

Its toolbar holds Upload, Upload folder, Synchronise… (a dialog over the tab
that compares a local folder with the folder shown), Download and Local pane (a
folder of this computer beside the device's listing, to upload from and
download into). A name can be dragged from the listing to the desktop or a
folder's window. Edit on a file opens it in a text editor in place of the
listing; Permissions… on a row shows and sets its mode; Keep file times
(header, on) gives SFTP transfers their source's modification time.

On Cisco IOS, which has no file browser, the tab sends and fetches by path and
**List files** shows a folder when asked. [Files on a device](files.md) covers
all of it: what each platform needs, transfers and the limits.

### Port forwards

An SSH host's port forwards on a connection of their own, with no terminal,
titled "Forwards" and the host's name. Open it from the host's menu or the
palette, which names the selected host. It lists each forward with its state
and **Stop** or **Start**, says why a connection was lost and offers **Connect
again**; closing it closes the connection and every port. It opens in the main
window only. See [Port forwards without a
terminal](sessions.md#port-forwards-without-a-terminal).

### Neighbours

What is connected to which port of the hosts you searched with **Find
neighbours…** (a host's or folder's menu and details sheet), and whether the
workspace has it. It opens from the end of a search and from the palette.
Neighbours the workspace lacks can be ticked and added as hosts in a folder you
choose. **Neighbour list** in Settings lets the list renew itself; it is off
until you turn it on. See [Neighbours](neighbours.md).

### Configuration checks

Your rules for what configurations must have and must not have, and what they
found in the latest backup of each host. It opens from the **Backups** view,
from a finished backup and from the palette. A line number opens the host's
configuration history at that line. See [Configuration
checks](config-checks.md).

### Network tools

Ping, traceroute, a subnet calculator and a MAC vendor lookup, titled "Tools"
and the host's name, or "Network tools". Open it with **Ping** or
**Traceroute** in the host's menu, or from the palette, which has all four. It
opens in the main window only. See [Network tools](network-tools.md).

## Jobs

The Jobs view, from top to bottom: start a job, what runs now, what is saved,
what is scheduled, what ran, and what happened today. [Jobs](jobs.md) covers
them all.

- **New job** (top of the Jobs view): every kind of job, on the folder chosen
  beside it (the whole workspace at first).
- **Schedules** (the Jobs view, under Saved jobs): the workspace's schedules on
  this computer, each with what it runs, when, when it is next due and how its
  last run went (click it to open that run); **New…** sets one and **Review…**
  changes one or shows its plan again, both showing the plan before **Set
  schedule**; × removes one (asked first). One set in another copy of the
  workspace says so (change it from there); one whose folder can't be found or
  holds another workspace offers **Run it here**. See
  [Schedules](jobs.md#schedules).
- **Past runs** (the Jobs view): each with what it ran, on what, the saved job
  or schedule it was started from, when, and how it ended, with **git store not
  updated** for a config backup that could not be committed.
- **Show as table** (a finished snippet job, or its run): the devices' answers
  to a show command as one table, to sort, filter and save as CSV; a device's
  name goes back to its text. See [Results as a
  table](jobs.md#results-as-a-table).
- **Scheduled runs**: a run that `enodix-cli run` or `backup` made with
  `--scheduled <name>` (a schedule, or see [the headless
  binary](cli.md#on-a-schedule)) names its schedule in the Jobs view's list and
  in its tab. One that ran nothing (its logins are in the vault, which nobody
  was there to unlock, or its plan is no longer the one reviewed) is listed as
  **not run**, and its tab says why. The list adds such a run while the view is
  open, within a few seconds.
- **Save as job** (job tab pre-flight, run tab) keeps the snippet's variable
  answers in `_jobs.yaml`, which the team shares, except for variables whose
  names look like secrets (password, secret, key, token, community...): the
  form lists them as "Not saved, asked at each run", and running the saved job
  asks them. A saved job whose `_jobs.yaml` entry already holds such an answer
  (saved before, or written by hand) says in the Jobs view that the answer is
  no longer used and should be removed from the file, and that the app cannot
  remove it from the git history; the app never uses or shows it and leaves the
  file as it is.
- **A saved job that moves files**: one click on it asks first, with what it
  does with files of this computer, unless you saved it here or said yes before
  ([Saved jobs that move files](jobs.md#saved-jobs-that-move-files)).

### Today

The bottom of the Jobs view lists what was sent to devices from this computer
today, newest first: job runs, snippet steps and the pastes you confirmed (to
one session or to several), each with the time, the operating system user and
computer that did it, and the hosts or sessions it went to. Runs also show how
they came out.

It lists only what the app did, never the text sent: a paste shows its line
count. The refresh button looks again (steps and pastes are not announced). Job
runs write nothing to a session log; steps and pastes write a note there only
when the session is logged and **Log what the app did** (`log_actions`) is on
(see Session logs in [Sessions](sessions.md)). A session log the disk had not
finished writing when its session closed is listed too ("Session log", with its
file), as it may be missing its end.

The user is the account the app runs as, asked of the system; a name the system
did not give (taken from the environment) is marked so.

### Before a job starts

Several job tabs can wait at pre-flight at once: each one's Start runs the
hosts its own pre-flight lists, after its own production question. A pre-flight
that is no longer current (another workspace was opened, or many jobs were
planned since) refuses to start and offers Plan again.

In a snippet or backup job, a host reached over telnet is marked **telnet
(unencrypted)** (or **raw TCP (unencrypted)**) in its row; a host on a serial
console names its port and whether the job logs out of the console at the end.
Pre-flight also warns of a host whose host key the app has not trusted yet, the
device's or a jump host's on the way (every kind of job; for a script or
fill-in job only hosts behind a jump host, which its tunnel reaches): the host
stays in the list with the key named and "the job will refuse this host:
connecting to it once in a terminal (Trust and remember) trusts the key", and
the summary counts such hosts. It is advice: the keys are looked up again when
the job runs. A key that has changed is not seen here (that needs a
connection): the run refuses it. Each host's details name its platform, with
"(changed by the workspace)" or "(the workspace's)" when the definition is not
the built-in one; a definition from the workspace not approved on this computer
is shown above the list, every command and pattern of it, with **Approve on
this computer**, and its hosts warn that the job will refuse them until then.

- **Jump hosts in a pre-flight**: above the list, a line for each jump host
  that is logged in to already, with how many of the job's hosts go over that
  connection, and one for each whose login would have to be answered, with how
  many hosts it leaves out and **Log in to … now**. Its host-key and login
  questions appear over the job tab, its line says when it waits for a touch of
  your security key, **Cancel** gives it up, and the list is then made again
  ([Jobs](jobs.md#hosts-behind-a-jump-host-that-asks)).

### In a job's results

- **waits for r1 to accept the same password** (beside a host in a job's
  results, and in the tab of a run still going): what the host's login waits
  for before it goes on. The login to a jump host that several hosts go through
  is named the same way.
- **Not tried** (a job's results, a past run): the hosts that were sent nothing
  because another one refused the password, each with which one. **Go on
  anyway…** above the list opens a pre-flight of only those hosts with **Go on
  anyway if a host refuses the password** ticked, the same box that any
  pre-flight of several hosts has ([Jobs](jobs.md#a-wrong-password)).

### Files, on many hosts or over a console line

- **Send a file to many hosts**: **Send file…** is under **More jobs** in the
  menu of a host, a folder or several hosts, in a saved filter's "…" and under
  **New job** in Jobs, and opens a job tab with a pre-flight list and a
  per-host result. **Check the free space of every device first** in the
  pre-flight asks each device before anything is sent, and lets you decide when
  the file does not fit on one or one does not say ([The free space of every
  device](files.md#the-free-space-of-every-device)).
- **Fetch a file from many hosts**: **Fetch file…** sits beside Send file… in
  the same places and opens a job tab that asks for the path on the devices and
  a folder on this computer, then shows a pre-flight list and a per-host
  result; each host's file goes into a folder of its name.
- **Send file… / Receive file…** in a connected session's menu move a file over
  the session itself with XMODEM, YMODEM or ZMODEM: a serial console line, or a
  console server's port over telnet, raw TCP or SSH (a local shell has neither
  entry); a bar under its terminal shows the progress and has Cancel
  ([Sessions](sessions.md#files-over-the-console-line)). When the device starts
  `sz` or `rz`, a bar under the terminal offers the transfer: **Receive…** or
  **Send…**, or **Refuse** ([ZMODEM](sessions.md#zmodem)).

## Settings

Ctrl+, or the gear at the foot of the rail opens one page in sections, with
their names at the left where the pane is wide enough. **Find a setting**
leaves only what has the words you type. A lock beside a section's name says
that your organisation decides something in it. Everything is saved as you
change it, and shows at once in the terminal of the pane beside. **Interface
size** makes the whole window larger or smaller; **Terminal font size** only
the terminals. In the palette, "Settings:" with a section's name opens the page
there.

**Check the logs**, under Session logs in Settings, compares the session logs,
and the job runs and the config history kept here, with the record of hashes
beside the logs ([Checking that the logs were not
changed](sessions.md#checking-that-the-logs-were-not-changed)).

**Copy logs to** and **Syslog server** there send the logs elsewhere too
([Copies of the logs elsewhere](sessions.md#copies-of-the-logs-elsewhere)).
**Job runs** there says after how many days job runs are deleted ([Deleting old
runs](jobs.md#deleting-old-runs)).

Settings also holds **Approvals on this computer**: what you allowed for good,
each with **Take back**, and **Take all back…** ([Taking an approval
back](sessions.md#taking-an-approval-back)).

On a computer with a [policy](policy.md), Settings has a section **Set by your
organisation** with what it decides. What it decides is locked where you would
set it, with a note beside it: **Legacy crypto** in the settings of a host or
folder and in a quick connection, **Logging** in the settings of a host or
folder, and in Settings **Check for a new version at start** with **Check
now**, **Log folder**, **Syslog server** and **Lock when the computer locks or
sleeps**. The minutes until the vault locks can be fewer than the policy's, not
more, and a vault it requires has no **Turn off the vault…**.

## Themes, for your eyes

A theme colours the whole window, terminals included. **Light or dark** follows
your system unless you choose one, and each has its own theme, so that the
window can change with the evening.

![The same window in six of the eleven themes](../images/themes.png)

| Theme               | For                                                                     |
| ------------------- | ----------------------------------------------------------------------- |
| **Graphite**        | Dark, neutral grey. What the app starts with when it is dark            |
| **Dusk**            | Mid grey, for a lit room where a dark window is a hole and a light one glares |
| **Ember**           | Dark and warm, with little blue, for the night                          |
| **High contrast**   | Dark, with the strongest difference between text and ground             |
| **Nord**, **Gruvbox Dark**, **Dracula**, **Solarized Dark** | The well-known dark palettes    |
| **Daylight**        | Light, neutral. What the app starts with when it is light               |
| **Fog**             | Light grey, softer than white                                           |
| **Solarized Light** | The well-known light palette                                            |

What else helps on a long day, all under Appearance in Settings:

- **Terminal font size** (Ctrl+scroll changes it too) and **Interface size**
  for everything.
- **Terminal line height** puts more room between the lines.
- **Cursor** turns its blinking off.
- **Terminal colours** gives the terminals colours of their own, if you want
  others than the theme's
  ([Sessions](sessions.md#search-copy-paste-and-font-size)).

## Notices and questions

### Where a question appears

Questions about one terminal (host key, a telnet device's TLS certificate,
login questions, the ticket for the log file's name, a host whose address (or
profile, way of logging in, TLS) changed since its stored password last went
there, or one new on this computer, paste confirmation, a snippet's variables,
a snippet's steps, closing a live tab, joining multi-send) cover only that
terminal's pane; the other panes stay usable.

So do a Files tab's (its login, host key, names, production, upload and
download questions, and closing it while transfers run) and a Port forwards
tab's (its forwards, login and host key).

Those about the whole app stay window-modal: delete, rename, new host or
folder, switching workspace (and keeping or closing its sessions), making a
folder of other things a workspace, the workspace switcher, the vault's forms,
the unlock and start-over screen, whether to save changes to a host or a
snippet before its tab closes, saving a layout, opening one over Files tabs
with transfers or text not saved, over a platform or highlight rule form not
saved, over neighbours chosen and not added, over an import past its file or
over a job filled in and not started, closing jump host connections that
sessions share, closing the main window, and closing a session window with live
sessions (over that window).

So does "Remove a comment from …?": it shows the comments that a change would
remove from a workspace file, and **Cancel** saves nothing (see [Comments, and
keys the app does not
know](inventory.md#comments-and-keys-the-app-does-not-know)).

One can open over another: the newest is on top, Escape answers it alone, and
then the keyboard goes back to where it was. After **Save this layout**,
**Workspaces**, a file server's panel or the master password it goes to the
terminal on screen, if there is one.

### Notices

Notices come at the bottom right, over the status line: what is wrong with your
organisation's policy, a job still running, a window not answering, the update
card, the credential request notice, the script session cards, the vault card
and the restore bar's card are laid out in one column, so none covers another.
None of them blocks anything, and the column scrolls when they outgrow the
window. After a switch to another workspace, one says what closed with the one
you left, if something did (see [Switching
workspaces](inventory.md#opening-creating-and-switching-workspaces)).

- **Vault card**: when the vault is on but its file is gone (**Look again**,
  **Turn the vault off**), or when the vault file just unlocked is older than
  the one this computer last saw (**Use this file as it is**, **Not now**), or
  when the vault and the system's keychain have different values for a login
  ([choose which to keep](credentials.md#when-a-login-is-in-two-places)), or
  the keychain cannot be read to compare them (**Look again**, **Use the
  vault's**), or your organisation's [policy](policy.md#the-vault) requires the
  vault and it is off (**Turn on in Settings…**, **Not now**).
  Settings, **Vault and secret managers** says the same about a missing file,
  and has the same choice of logins.
- **Policy notice**: something is wrong with your organisation's
  [policy](policy.md), and what it says about it is for your administrator. It
  stays until the policy is put right; **Show less** folds it to its title.
- **Folder approval card**: when the open workspace's id was approved for its
  stored profiles at another folder on this computer (a copy, or another
  workspace writing the same id). **Use them here** approves this folder; **Not
  now** leaves its hosts asking for the login.
- **Waiting logins card**: stored logins of the open workspace that would go
  where they have not gone from this computer (a host new here, a new address,
  another profile, another way, TLS turned off). One line until **Review**
  shows them, grouped by profile; open a profile's list, then **Send it to N
  hosts** confirms that list as opened; **Not now** leaves them asking, and the
  card comes back only for another one
  ([credentials.md](credentials.md)).
- **Secret manager card**: a login waits for a secret manager (1Password,
  Bitwarden, HashiCorp Vault or `pass`). It says which one is asked, for what
  and for which profile, with **Stop**. It comes only when the manager takes
  more than a moment, and goes by itself. The profile's form says where each
  secret is kept, and Settings, **Secret managers** shows the program run for
  each manager
  ([credentials.md](credentials.md#secrets-kept-in-a-secret-manager)).
- **Credential request notice** (bottom right): a program that is not a job of
  the app asked for a login or a secret, or showed a job's token to ask for
  tunnels or an open session; it names the program and what it got. **Dismiss**
  hides it.

### When a program asks

- **Credential question** (top right): a program that is not a job of the app
  asks for a login or a secret of the open workspace. It names the program's
  file and process, the program the system says started it, and what it asks
  for; **Allow** (a key for its later requests, until taken back, the app
  closes or 8 hours pass) or **Refuse**. Nothing is given before the answer.
  Several questions come one at a time, the oldest first, and each takes no
  answer for a moment after it appears.
  The Logins view lists the yeses that still hold, each with **Take back**.
- **Script session cards** (bottom right): a script job asks to drive sessions
  you have open. The card names the job, when its run started, and the open
  sessions it may have (those of the job's workspace that no other run holds,
  marked when on production or in the multi-send group); none is ticked for
  you. **Let it drive** with the ones you tick, or **Refuse** (the run asks no
  more).

  When what the script would type asks first, as a paste of it would (a
  production host, where every text asks, a guarded command, several lines), a
  card shows the text whole, with **Send** or **Cancel**; the whole line, when
  the script typed its start before without Enter.

  While a script holds sessions, a card lists them, each with **Take back**;
  typing, pasting or clicking in the session takes it back too (that first key,
  or that paste, is not sent), as do a break and a snippet's steps, and the
  grant ends with the script or the session's connection. Like the other
  question cards, these take no answer for a moment after they appear.

## When something runs, waits or fails

- **A paste in flight**: while a paste of several lines goes out (at any line
  delay), a bar under its terminal names it (its first line), counts the lines
  sent and says when it waits for the device's prompt (the host's
  `paste_wait_prompt` setting), with **Stop**. Typing in the terminal stops it
  too, without sending the key. Stop holds back the lines the connection has
  not taken yet; what the device already buffered still runs. If the prompt
  does not come in time, or the app refuses a line, the bar says after which
  line the paste ended, until you dismiss it. See
  [Sessions](sessions.md#paste-safety).
- **Snippet steps**: while a snippet's steps run on a session, a bar under its
  terminal names the snippet, the step and what it waits for, with **Stop**
  (typing in the terminal stops it too, without sending the key). When they
  end, the bar says how (done, or where and why they stopped) until you dismiss
  it. See [Snippets](snippets.md).
- **A login that waits for a touch of your security key** says so, naming the
  host: a terminal in its pane and status line, a Files or Port forwards tab in
  a line of its own with **Cancel**. See [Security
  keys](credentials.md#security-keys).
- **Login banner**: the notice a device sends before the login (its `banner
  login`, usually a legal warning) is the first thing in the terminal, as the
  device sent it, on every connection and reconnect, also when the login then
  fails, and it is in the session log. A jump host's comes first, under a grey
  line naming the jump host. When the login asks something (a password, a
  one-time code), the question's card sits at the bottom of the terminal, so
  the banner stays readable (and scrollable) above it. Jobs, config backups,
  the backup on login and the Files tab never show or keep it.

### A connection that fails

**A connection that fails** says what happened and what to check next, in the
bar under the terminal (or the card for a login with the SSH agent or a
security key): the address for a name that does not resolve, the Port setting
for a refused port, the username and password (and the Logins view) for a
refused login, the agent for an agent login; a jump host's failure says it is
the jump host's, and a proxy's names the proxy.

A device that stops answering is named with the step it stopped at: no TCP
connection to the address and port (through which jump host, if one), connected
but no SSH identification line, no key exchange, no answer to the login, no
answer to the channel request, or no shell; each with its own advice (the
address and a firewall, the Port setting, the device's authentication server, a
busy device; and the Connect timeout). Jobs and the Files tab give the same
words.

Fix it where the advice says, then press Enter in the terminal to reconnect.

### Reconnecting

**Reconnecting** (Enter in a closed session, or the session menu's Reconnect;
the same in a split pane and in a session window) connects a workspace host as
it is now: its address, port, protocol, jump host, timeouts and logging, and
its credential profile as the Logins view has it. A login typed for the session
is used again, unless the host has a profile now that it did not have then; a
host whose profile is gone or not set up asks for the username and password.

A grey line under `--- reconnecting ---` says when the login is not the one the
session had. A host deleted (or moved outside the app), with no address, or set
to another protocol since is not tried: the bar says why.

A quick connection reconnects as it was made, and so does a session kept from a
workspace that is not open now (the grey line says so).

## Windows of their own

### Session windows

A session can move to a window of its own, live, with its scrollback and
screen: "Open in new window" in its menu or its tab's context menu (or
Ctrl+Shift+N), or "Open in the window of …" to add it as a tab to a session
window already open (from the main window or from another session window).
Dragging its tab does the same: onto another window's tabs or panes to move it
there, or outside every window for one of its own; Escape calls the drag off.

A session window has tabs and split panes like the main window (split right or
down, close pane, drag tabs between panes; the tab shortcuts work on its own
tabs), each session with its header and terminal, and the status line; no rail,
side views or new-tab button, and no view tabs but Files: a session's "Files"
opens the host's Files tab in that window.

Closing the window while its Files tabs have transfers running or text edited
and not saved asks too (with only those to ask about, "Close this window?" with
Cancel and Close). Switching workspace closes the Files tabs and the closed
tabs of session windows, and "Files" on a session kept from another workspace
opens nothing: it says which workspace to open in the main window first.

Its title names the session of its active tab. Duplicate there opens the new
session beside the original, in that window. "Dock back" (its menu,
Ctrl+Shift+N) returns one session to a tab of the main window; "Dock all back"
(its menu, with more than one tab) returns them all.

Closing a session window (its Close button, Alt+F4, the taskbar) with a session
connecting or connected asks: "Dock back" (the default) returns them all to the
main window, still connected; "Close them" ends them with the window; Cancel
keeps it open (and has the focus when one of them is a production host). A
session that cannot move just then (a login, host-key or paste question open on
it) stays, and the window says why. With no live session, closing it closes it
and its closed sessions at once.

A window whose last tab moves out, docks back or closes closes itself.

A session window of a restored layout (see Sessions) shows its tabs closed,
each with one button to connect it there; closing such a tab, or a window of
nothing else, asks nothing. A row at the bottom of the window says how many are
closed, with **Connect all**.

Its palette (Ctrl+K) connects a host into that window (Shift+Enter connects
too: there is no tree to show it in); a host whose credentials must be typed is
connected by the main window, which comes forward to ask. A snippet found there
with `>` goes to that window's active terminal. Switching workspace asks about
the sessions in session windows as about those of the main window, and keeps or
closes them alike.

A move is not offered while the session is connecting, while a question is open
on it, while a paste is still being sent, or while a snippet's steps run on it.

The multi-send group spans windows: a member stays in it when it moves; every
member, in every window, shows the marker and the group's size; typing in one
reaches the connected members in every window; you join, leave and end the
group from a session window as from the main window (the production question
asked there). A group paste or group snippet is asked once, over the pane
pasted in, naming the members wherever they are; each then gets its lines
through its own terminal, with its own line delay. A paste goes to the group as
it is when you press Send: if the group changes while you are asked (a tab
joins or leaves, a member closes, the group ends, in any window), the question
closes and nothing is pasted, and the window says so; paste again. A member
that leaves the group, or closes, while a group paste's lines are going gets no
more of them. A paste (or snippet) you began in a tab outside the group stays
that tab's, even if the tab joins while it is asked about. A production session
joins only through its question, whichever way you add it.

If a session window goes away without docking back, or its page crashes while
the window stays open, the main window takes its sessions, still connected,
saying their earlier output was lost, and the crashed window closes. Its tabs
that were still closed come too, closed as they were. A window that is only
slow (minimised, or drawing a flood) is never taken for crashed.

A session window whose page hangs without crashing (it has not answered the app
for 10 seconds) is named in a notice in the main window: "Bring them here"
takes its sessions, still connected, without their earlier output, and closes
the hung window; "Wait" leaves them there. If the window answers again, the
notice goes by itself. If the web engine ends as a whole (every window's page
with it), the app ends: nothing could be shown or closed any more. Session logs
keep every line completed until then.

Everything that protects you comes along: the production colour and line, the
unencrypted, legacy-crypto, logging-failed and backup markers, paste
confirmation (over the pane pasted in, with the host's line delay), host-key
and login questions of a reconnect there, and the password login offered after
the SSH agent or a security key failed (the main window then asks for the
password).

Snippets from the main window's Snippets view or palette go to the terminal you
used last, whichever window it is in: the view names it, and its questions
appear over that pane, in that window, which comes forward. Details on a moved
session's header opens the details sheet in the main window.

### Runs and config history

A job run and a host's config history can open in a window of their own ("Open
in window") and dock back. Closing the main window closes them; closing a run's
window leaves its job running.

### Closing the main window

**Closing the main window** closes every window, session windows included, and
ends every session. It also cancels every running job, as Cancel does (a
script's processes and the tunnels it holds end with it), and stops a Python
setup under way; the run then says "Cancelled: the app was closed while the job
ran."

If a session is connecting or connected in any window, a Files transfer runs or
waits, a job runs, or something you typed is not saved (a folder's description,
the form of a platform, a highlight rule, a credential profile, a secret or a
schedule, an import past its file, a job you did not start), you are asked once
first ("1 job is still running. Closing cancels the job and closes every
window.", "Close all" or Cancel, which has the focus); otherwise it closes at
once.

An edit still being written is waited for first, up to 15 seconds in all. A
field of a folder's details that you were still in is saved first. If that
fails, or asks about comments it would remove, the window stays open and says
why. A script's processes end with the app even when it crashes or is killed.

## Shortcuts

| Keys                                  | What                                |
| ------------------------------------- | ----------------------------------- |
| Ctrl+K                                | Palette (in a session window too)   |
| Ctrl+Shift+H / S / J / G / L          | Hosts / Snippets / Jobs / Backups / Logins (again: fold) |
| Ctrl+Shift+B                          | Fold or unfold the side view        |
| Ctrl+Shift+D                          | Open or close the details sheet     |
| Ctrl+Shift+E                          | Edit the selected host in a tab     |
| Ctrl+,                                | Settings                         |
| Ctrl+Shift+O                          | Workspace switcher                  |
| Ctrl+Tab / Ctrl+PageDown              | Next tab                            |
| Ctrl+Shift+Tab / Ctrl+PageUp          | Previous tab                        |
| Ctrl+Shift+PageUp / PageDown          | Move the tab                        |
| Ctrl+Shift+W                          | Close the tab                       |
| Ctrl+Shift+M                          | Join or leave multi-send            |
| Ctrl+Shift+Y                          | Open or close the command window    |
| Ctrl+Shift+Q                          | Send the next key as it is (Ctrl+V sends ^V) |
| Ctrl+Shift+N                          | Open the session in a window / Dock back |
| Ctrl+= / Ctrl+- / Ctrl+0, Ctrl+scroll | Terminal font size                  |
| Ctrl+Shift+F                          | Search the terminal's scrollback    |
| Ctrl+Shift+C, Ctrl+Insert             | Copy (Ctrl+C copies a selection)    |
| Ctrl+V, Ctrl+Shift+V, Shift+Insert    | Paste                               |
| Enter in a closed session             | Reconnect                           |

Where the app keeps logins and files, what is encrypted, and every connection
it can make are in [Trust and privacy](../trust.md).

## Limits

- The Windows 11 snap layouts menu on hovering Maximize is not available; Win+Z
  and the Win+arrow keys still work.
- Session windows have been tried on Windows, and on Linux with XFCE: a session
  moves to a window of its own and back. Other Linux desktops have not been
  tried.
- A Files tab does not move to another window: close it and open it where you
  want it.
