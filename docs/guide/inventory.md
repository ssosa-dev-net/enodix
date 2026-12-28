# Workspace and inventory

Your devices live in a **workspace**: an ordinary folder of small YAML files, one per host, with folders for the way you group them. This page explains how to set one up, what a host file can hold, how settings are inherited down the folders, and how to find, import and share your inventory.

![The Hosts view: a tree of folders and hosts, the filter box with saved filters, and the details sheet of a production host](../images/hosts.png)

## What a workspace is

A workspace is a folder on disk. Inside it:

- each host is one file, `mad-core-1.yaml`, in the folder it belongs to;
- each folder of the workspace is a folder in the tree of the **Hosts** view;
- files whose names start with `_` hold settings for the folder (`_folder.yaml`) or for the whole workspace (`_filters.yaml`, `_snippets.yaml` and so on);
- names starting with `.` (such as `.git`) and files that are not YAML are ignored.

A workspace for the Northwind network might look like this:

```
northwind/
  _workspace.yaml
  _folder.yaml
  _snippets.yaml
  _filters.yaml
  Europe/
    _folder.yaml
    Madrid/
      _folder.yaml
      bastion-eu.yaml
      mad-core-1.yaml
      mad-edge-1.yaml
    London/
      lon-core-1.yaml
  Lab/
    _folder.yaml
    lab-sw-1.yaml
```

Because every host has its own file, two people can edit different hosts and never conflict in git.

### Opening, creating and switching workspaces

Click the workspace name at the top of the **Hosts** view, or press **Ctrl+Shift+O**, to open the **Workspaces** window. From there you can:

- type to filter the list and press **Enter** to switch to a workspace;
- create a new empty workspace in a folder (the folder is created if it does not exist);
- open an existing folder, such as a git clone of your team's inventory.

Two workspaces can have a host or a credential profile of the same name, for different devices. So what you had open for the workspace you leave closes when you switch: the closed tabs of a restored layout, a host's login form, the forms open in **Logins** and under **Schedules**, those for highlight rules, platform definitions and neighbours to add as hosts, the jump host picked in Quick connect, and the question whether a comment may go from a file (nothing is saved). If something you typed in one of those forms, in an import past its file, or in a job you have not started is not saved, the app asks before it switches; **Cancel** keeps it all. A notice at the bottom right says what closed. Nothing made for one workspace connects, saves or sends a login in another: if something is still open after the switch, it is refused, and the message names the workspace to open again. Live sessions are asked about, and stay open if you keep them.

**Remove** takes a workspace off the list; it never deletes the folder. On a first start, with no workspace open, the same choices are on the welcome screen.

## A host file

A host file is a YAML mapping. Only `address` is required. The host's name is the file name without its extension (`.yaml` or `.yml`) unless the file says `name:`.

```yaml
# Europe/Madrid/mad-core-1.yaml
name: mad-core-1
address: 198.51.100.11
protocol: ssh
port: 22
credential_profile: northwind-ops
jump_host: Europe/bastion-eu.yaml
environment: production
platform: eos
vendor: Arista
model: DCS-7280SR
serial_number: SSJ00000001
site: Madrid
building: DC1
room: Hall 2
rack: A04
rack_unit: 20-21
role: core
description: Core switch of the Madrid data centre
tags: [core, spain]
web_links:
  Wiki: https://wiki.example.net/{{name}}
custom:
  circuit: CID-1042
  owner: netops
```

### Identity and place

| Key | What it holds |
| --- | --- |
| `name` | The name shown in the tree. Defaults to the file name. |
| `address` | The management address or name you connect to. Required. One address only: no spaces, and no `:port` (use `port`). |
| `vendor`, `model`, `serial_number` | What the device is. |
| `platform` | The kind of device (`eos`, `srlinux`…). Jobs use it to drive the device; see [Platform definitions](#_platformsyaml). |
| `site`, `building`, `room`, `rack`, `rack_unit` | Where it is. `rack_unit` is text, so `U12` and `12-13` both work. |
| `role` | The id of a role, such as `core` or `firewall`. The role gives the host its icon; see [Roles](#_rolesyaml). |
| `description` | Free text. |
| `tags` | A list of tags. Folders can add more (see [Inheritance](#folders-and-inheritance)). |
| `custom` | Your own fields, a mapping of names to text. |

A number, `true` or `false` needs no quotes to keep its form: `asn: 65000.10` is `65000.10`, never `65000.1`, and saving the host leaves it as you wrote it. Only a whole number of 20 digits or more must be in quotes, or the file may not load. When you type such a value in the app, it is written with quotes (`'65000.10'`), which mean the same here and keep it text for other programs that read the file.

### Connection settings

These keys can be written in a host file or in a `_folder.yaml`, and the nearest one wins.

| Key | Values | Default |
| --- | --- | --- |
| `protocol` | `ssh`, `telnet`, `raw` or `serial`: what a plain **Connect** uses. `raw` is a TCP connection that carries bytes as they are, with no negotiation and no login answers (see [Sessions](sessions.md#raw-tcp-and-line-options)); it has no default port | `ssh` |
| `port` | 1 to 65535 | the protocol's own port |
| `credential_profile` | The name of a profile in the **Logins** view. Never a secret. | none: the login is asked at each connection |
| `jump_host` | The id of another host (see [Jump hosts](#jump-hosts)) | none: direct |
| `proxy` | `socks5://host:port`, `http://host:port`, or `off`: the proxy this computer reaches the host (or its first jump host) through; never with a login in it (see [Proxies](sessions.md#proxies)) | none: direct |
| `proxy_login` | The name of a secret in the **Logins** view holding the proxy's login as `username:password`. Never the login itself | none: no login |
| `proxy_command` | A program and its arguments that carry the first connection over their input and output, with `%h`, `%p` and `%r` for the host, port and user (`ssh -W %h:%p bastion`); never run in a shell, and only once you approve it on this computer. Not with `proxy` in the same file (see [Proxy commands](sessions.md#proxy-commands)) | none |
| `legacy_crypto` | `true` or `false`: allow the old algorithms an old device may need (see [legacy-crypto.md](legacy-crypto.md)) | `false` |
| `agent_forwarding` | `true` or `false`: let the device use your SSH agent (see [Agent forwarding](sessions.md#agent-forwarding)) | `false` |
| `x11_forwarding` | `off`, `limited` or `full`: show the windows of the device's graphical programs on this computer (see [X11 forwarding](sessions.md#x11-forwarding)) | `off` |
| `answer_login` | `true` or `false`: telnet and serial sessions answer the device's own username and password questions from the credential profile, once each (see [Sessions](sessions.md)) | `false` |
| `enter_enable` | `true` or `false`: after a login `answer_login` answered, telnet and serial sessions send the platform's privilege command at the first user-mode prompt and answer its password question with the profile's enable secret, once (see [Sessions](sessions.md)) | `false` |
| `connect_timeout` | Seconds to wait for the device, 1 to 3600 | 15 |
| `keepalive` | Seconds of silence from the device before an SSH session asks whether the link still answers, 1 to 86400, or `off` for none (a link that goes silent is then never noticed). Telnet checks its link by itself | one per `connect_timeout` |
| `enter_sends` | `crlf` or `cr`: what Enter sends over telnet and raw TCP (see [Sessions](sessions.md#raw-tcp-and-line-options)) | `crlf` for telnet, `cr` for raw |
| `local_echo` | `auto`, `on` or `off`: whether telnet and raw sessions show typed input themselves; `auto` echoes over telnet until the device offers to, and never over raw | `auto` |
| `telnet_tls` | `true` or `false`: telnet runs inside TLS 1.2 or newer, as console servers offer it; the default port is then 992 (see [Sessions](sessions.md#telnet-over-tls)) | `false` |
| `tls_ca_file` | A PEM file of the certificate authorities that sign the devices' certificates, for telnet over TLS: only they are trusted then, instead of this computer's, once you approve the file on this computer (asked again when it changes). Relative to the workspace folder, and staying in it, unless a full path; never on a network share | none: the system's authorities |
| `keepalive_max` | How many keepalives in a row may go unanswered before the session is lost, 1 to 100. Some devices answer none while a long command runs (`show tech-support` on IOS-XE), so set it low only where they do | as many as fit in 3 minutes, at least 2 (11 with the default timeout) |
| `anti_idle` | Seconds without you typing or pasting after which the session sends the device something, so that one that logs you out after a while without input does not: 1 to 86400, or `off` (`false` also reads as off). SSH and telnet only: a serial line ignores it. Jobs and config backups never send it. Without `anti_idle_send` it sends nothing the device shows (an SSH request that asks for no answer, a telnet NOP) | `off` |
| `anti_idle_send` | Text typed into the device at each `anti_idle` interval, exactly as if you typed it (`"\r"` presses Enter, so it runs whatever is on the command line: choose something harmless, such as a space). A workspace is written by others too, so a session types it only once you approve that exact text on this computer: a card asks before the session connects (**Always send** keeps it, **Send in this tab** holds for the tab, **Do not send** sends only a keepalive the device does not show), and a changed text asks again. A text with a line break or any other control character (NUL included; a space is fine) is never kept: it asks in each tab. A text that runs a guarded command, also behind control characters such as Ctrl-U or backspace, (see [Commands that take a device down](sessions.md#commands-that-take-a-device-down)) is never sent, nor is one with a key that brings back earlier text (an up or down arrow, Ctrl-P, Ctrl-Y), nor one with another control key (Ctrl-A, an arrow) and the letters of a guarded command, nor one with a character the host's `encoding` cannot hold (it would arrive as `?`, the help key). It is never sent to a session in the multi-send group or while a snippet's steps run, nor while text that a script typed stands on the command line without its Enter. At most 256 bytes | nothing |
| `break_sequence` | What **Send break** types into an SSH or raw TCP session, which has no break of its own: the text your console server takes for a break on the device's line, such as `~b`, at most 32 bytes (`"\r~b"` presses Enter first, `"\x1d"` is a control character). You are shown it before it is first typed and approve it on this computer, by the rules of `anti_idle_send` (see [Sessions](sessions.md#break)). Telnet and serial sessions ignore it | none: no Send break |
| `logging` | `true` or `false`: save a text log of each session on this computer | `true` |
| `verify_uploads` | `on` or `off`, or `true` or `false` (`yes` and `no` are not read here): after an upload, run the platform's checksum command on the device and compare its answer with the file's checksum (see [Files](files.md)) | `on` |
| `encoding` | How the device's bytes stand for characters: `utf-8`, `iso-8859-1`, `windows-1252` or `cp437`. The terminal and the session log always show UTF-8. A paste with a character the encoding cannot hold is not sent (it would go out as `?`, the help key); the terminal says which characters | `utf-8` |
| `auto_reconnect` | `true` or `false`: a session that drops tries again by itself, waiting longer each time (2 s up to 60 s, 8 tries); any key stops it. It never repeats a refused login or one the device hung up on, and never answers a host-key question. The count starts again once a session has stayed connected for a minute | `false` |
| `log_timestamps` | `true` or `false`: write the local time before each line of the session log | `false` |
| `log_time_zone` | The zone of those times: `local` (as is), `offset` (local time with its offset from UTC, `+02:00`) or `utc` (`Z`). The start and end times of the log's header and footer always carry their zone | `local` |
| `log_header` | `true` or `false`: start each session log with who, where and when, and end it with when and why (see Session logs in [Sessions](sessions.md)) | `true` |
| `log_rotate_daily` | `true` or `false`: a session that runs past midnight (in the zone of `log_time_zone`) goes on in a new log file | `true` |
| `log_max_size` | The size in MiB at which a log file is followed by a new one, never cut inside a line, 0 to 10240; 0 never starts one for its size | `100` |
| `log_keep_days` | When a session log starts, files in the host's log folder last written more than this many days ago are deleted, but only files the log file name can have produced (text and raw logs), 0 to 36500; 0 keeps all | `0` |
| `log_raw` | `true` or `false`: also write what the device sent, byte for byte, to a `.raw` file beside the text log | `false` |
| `log_actions` | `true` or `false`: write a line into the session log when snippet steps run in the session and when a paste you confirmed goes out (see Session logs in [Sessions](sessions.md)) | `true` |
| `backup_on_login` | `true` or `false`: save the configuration to the config history when an SSH session connects | `false` |
| `environment` | `production`, `staging` or `lab` | none |
| `backup_keep_versions` | How many versions of the configuration the config history keeps, 0 to 100000; 0 keeps all | `0` |
| `backup_keep_days` | Config history versions replaced by a newer one longer ago than this many days are deleted, 0 to 36500; 0 keeps all (the newest version and the one before it never go for their age) | `0` |
| `paste_line_delay` | Milliseconds to wait between pasted lines, 0 to 10000, for devices that drop fast input | 0 |
| `paste_wait_prompt` | Seconds a paste waits, at most, for the device's prompt after each line before it stops, 0 to 3600; `paste_line_delay` is the least wait. 0 does not wait for the prompt | 0 |
| `terminal_type` | The terminal type the session announces to the device: `xterm-256color`, `xterm`, `vt100`, `ansi` or `linux`. It also decides what the function keys, Home, End and the keypad send ([Keys of the terminal type](sessions.md#keys-of-the-terminal-type)) | `xterm-256color` |
| `backspace` | What the Backspace key sends: `delete` (DEL, `0x7F`) or `control-h` (`^H`, `0x08`), for devices that show `^?` on the line. Only the plain key (also with Shift) changes: Ctrl+Backspace still sends `^H` and Alt+Backspace `ESC DEL`. A session keeps what the host said when it connected | `delete` |
| `delete_key` | What the Delete key sends: `vt220` (the sequence `ESC [ 3 ~`), `delete` (DEL) or `control-h` | `vt220` |

Serial lines are described by a `serial` mapping. Each key inherits on its own:

```yaml
protocol: serial
serial:
  port: COM3          # or /dev/ttyUSB0
  baud_rate: 9600
  data_bits: 8        # 5 to 8
  parity: none        # none, odd, even, mark or space
  stop_bits: 1        # 1 or 2
  flow_control: none  # none, hardware or software
```

Without a `serial.port` anywhere, a serial connection asks which port to open. The other values default to 9600 8N1 with no flow control.

`serial.port` must be a port's name, and nothing else is opened:

- On Windows, a device name such as `COM3`, `COM10` or a com0com pair's `CNCA0`, or that name after `\\.\` (`\\.\COM10`). A network path (`\\server\share`), a drive path or a name with a `:` is refused.
- On Linux and macOS, a device under `/dev/tty*`, `/dev/cu*`, `/dev/pts/` or `/dev/serial/` (`/dev/ttyUSB0`, `/dev/cu.usbserial-A10K`, `/dev/serial/by-id/...`), with no `..` in the path and at most 256 bytes. `/dev/tty` (the terminal the app was started from), a virtual console such as `/dev/tty1` and `/dev/pts/ptmx` are terminals but not serial ports, and are refused. So is, on Linux, a terminal that programs run in, such as another window's shell. Once open it must be a terminal device, or it is closed again and the session refused.

A workspace file may hold either form, as one workspace can serve Windows and Linux computers; each is refused when opened on the other system. Anything else is reported as a problem of the file. The check is on the name only: a port whose adapter is unplugged is still a valid setting.

### Web links

`web_links` maps a name to a URL. The links show on the host's details and open in your browser. A URL can hold variables in double braces, filled from the host: `{{name}}`, `{{address}}`, `{{vendor}}`, any other field by its key, and custom fields as `{{custom.circuit}}` (or just `{{circuit}}`).

Only `http` and `https` links open, and a URL that carries a password, or is longer than 16 KB once filled, is refused.

### Port forwards

`forwards` maps a name to a port forward, written as OpenSSH writes its
options, which the host's SSH sessions open (see
[Port forwards](sessions.md#port-forwards)):

```yaml
forwards:
  gui: L 8443:10.0.0.1:443 # this computer's port 8443 to 10.0.0.1:443, from the device
  proxy: D 1080 # a SOCKS5 proxy on port 1080, through the device
  netconf: L [::1]:8830:localhost:830 # on IPv6's loopback address
  files: R 8080:80 # the device's port 8080 to this computer's port 80
```

`L [address:]port:host:port` is a local forward and `D [address:]port` a
dynamic one (SOCKS5). A forward listens on this computer only: on `127.0.0.1`
without an address, or on `localhost`, `127.0.0.1` or `[::1]` if one is
written. Any other address, `*` included, is a problem of the file: a
workspace is shared, and must not open your computer's ports to the network.
A forward that cannot be used (any such problem) is left out alone, never
opened; the file's other settings still count. It still turns off a forward
of its name set in a folder above, for every host below, until it is fixed,
and saving the other forwards in the editor keeps it in the file as written.
`R [address:]port:[host:]port` is a remote forward: the device listens on
the first address and port (its loopback address without one; `*` for every
address), and each connection it takes there reaches the host and port as
this computer reaches them (this computer, `127.0.0.1`, without a host).
Every forward written in the workspace asks you on this computer before it
opens (see [Port forwards](sessions.md#port-forwards)). A session to the host opens
them, or a tab of their own
[without a terminal](sessions.md#port-forwards-without-a-terminal). Port `0`
takes any free port. Forwards merge by name down the folders, as web links do;
`name: "off"` drops one set further up.

The host editor (and a folder's details) lists the forwards that apply and
where each comes from, under **Port forwards**. Type a name and a forward and
press **Add** to set one on the host or folder; change one set there in place,
or remove it with its **×**. An inherited forward has **Turn off here**, which
writes `off` for it (shown as **Off here**, with a **×** to turn it back on).
The app checks a forward before taking it, as it checks the files: ports from
1 to 65535 to reach (0 to listen takes any free port), an address to listen
on that the workspace allows, a host name or address made of letters,
digits, `.`, `-` and `_`, and a name with no line break; what it refuses is
shown under the form. In the host editor these are edits like any other,
written to the host's file on **Save**.

#### Your own forwards

A host's editor also has **Your forwards, on this computer**: forwards you
keep for yourself, written the same way, that are never written to the
workspace. They are kept in the app's data folder (`own_forwards.json`), so
colleagues sharing the workspace never see them, and each is saved as soon
as you add, change or remove it (not on **Save**). Since you wrote them, a
session to the host opens them without asking, and one of yours replaces a
workspace forward of the same name (the workspace's is marked "replaced by
yours on this computer"). They follow the same rules as the workspace's;
`off` is not one of them.

They belong to that host of that workspace, open from that folder, and each
to how the host was reached when you added it: its address and port, its
jump hosts, its proxy (or proxy command and proxy login), its credential
profile and `legacy_crypto`. Another copy of the workspace's files, in
another folder, opens none of them, even with the same ids. If any of that
changes (in the editor, or in the files: a pull, say), a session asks about
each one kept before as about a workspace forward, and the editor says where
it was kept for and where the host is now, with **Keep for** and the new
address to keep that one for it. Adding, changing or removing one never
moves the others: only **Keep for** does, one at a time. A change made while
the host or the forward changed underneath (the workspace reloaded, another
window) is refused and the list shown again. The forwards list of a session
marks them **(yours)**.

### Comments, and keys the app does not know

A save in the app changes only the lines of what you edited. In the rest of the file your comments, blank lines, quotes, lists written on one line, the order of the keys and the line ends stay as they are, and so do keys that enodix does not know, so git diffs stay small. A save with nothing changed leaves the file untouched. This holds for every file of the workspace that the app writes: hosts, `_folder.yaml`, snippets, saved jobs, saved filters, platforms and highlight rules.

- A new value goes where the old one was, and a comment at the end of its line stays.
- Clearing a field removes its lines, and with them a comment on one of them. A comment on a line of its own above the field stays. The same goes for a tag that you remove or replace by another.
- Deleting a snippet, a rule or another entry of a file removes the lines from its name to its end, comments among them included.
- Before a save removes a comment, the app asks, and shows which: **Cancel** saves nothing. If the workspace changes on disk while it asks (a git pull), your answer does not count: nothing is saved, and you make the change again. **Fill in from devices**, imports and the NetBox sync, which write many hosts at once, do not ask: they leave such a host as it is and list it with the reason.
- A file that uses YAML anchors (`&name` and `*name`) is written anew when an edit cannot be made on its own lines. The app asks first here too if that would remove a comment.
- A file that is a symbolic link stays one: the save changes the file it leads to. If that file is outside the workspace, the app does not save and says so. A link that leads to a network share or a device is not read, and is listed as a problem. A save keeps a file's permissions (macOS and Linux).

## Folders and inheritance

A folder can hold a `_folder.yaml` file. It can set a `description`, `tags`, and any of the connection settings above (`platform`, `protocol`, `port`, `credential_profile`, `jump_host`, `proxy`, `proxy_login`, `proxy_command`, `legacy_crypto`, `agent_forwarding`, `x11_forwarding`, `answer_login`, `enter_enable`, `connect_timeout`, `keepalive`, `keepalive_max`, `anti_idle`, `anti_idle_send`, `break_sequence`, `logging`, `verify_uploads`, `auto_reconnect`, `log_timestamps`, `log_time_zone`, `log_header`, `log_actions`, `log_rotate_daily`, `log_max_size`, `log_keep_days`, `log_raw`, `backup_on_login`, `backup_keep_versions`, `backup_keep_days`, `environment`, `paste_line_delay`, `paste_wait_prompt`, `terminal_type`, `backspace`, `delete_key`, `encoding`, `serial`, `web_links` and `forwards`). Everything below the folder inherits them.

```yaml
# Europe/_folder.yaml
description: Northwind Europe
credential_profile: northwind-ops
platform: eos

# Europe/Madrid/_folder.yaml
jump_host: Europe/bastion-eu.yaml
tags: [spain]
```

The rules are short:

- **A single value comes from the nearest definition**: the host's own file first, then its folder, then each parent folder up to the workspace root, then the built-in default. A host that sets `port: 2222` keeps it whatever its folders say.
- **Tags add up.** A host has its own tags plus the tags of every folder above it, each once.
- **Web links merge by name.** Links from every level are kept, and a nearer link replaces a farther one with the same name.
- **Serial parameters inherit one by one**: a folder can set the baud rate while a host sets the port.

### Where a value comes from

On a host's or folder's details, each setting shows its effective value and where it came from: **default**, **set on this host**, **from Europe/Madrid** or **from the workspace root**. Inherited values are shown as a chip. Click **Override** to give the host its own value, and the small clear button next to a value to go back to the inherited one. Tags and web links show their origin in the same way.

![A host's connection settings in its editor: what it inherits, its web links and its port forwards](../images/host-settings.png)

To edit the settings of a whole folder, select it and use its details, or choose **Workspace settings** in the menu of the workspace's name, at the top of the Hosts view, for the top folder (the workspace root).

## Other files at the workspace root

These files sit at the top of the workspace and apply to all of it. Each is optional, and a bad entry is reported in the **Hosts** view (see [Problems](#problems-in-files)) while the rest still loads.

### `_workspace.yaml`

Holds the workspace's identifier:

```yaml
id: 3f2b8c4e-0d7a-4f5e-9b1c-2a6d8e0f4b37
```

enodix keeps the credential profiles of a workspace under this identifier on each computer, so two workspaces never share a profile. The identifier is not a secret; commit the file with the rest. A copy of a workspace folder has the same identifier and so shares its profiles; delete the file in the copy to make it a workspace of its own (a new one is given the next time it is opened).

### `_filters.yaml`

Saved filters, shown as words under the filter box. Each filter is a name and the conditions a host must all meet:

```yaml
Arista in Madrid:
  vendor: arista
  site: Madrid
Spanish switches:
  tags: [spain]
  name: "*-sw*"
Circuits:
  custom:
    circuit: CID-*
Core text:
  text: core north
```

- A condition can test `name`, `address`, `vendor`, `platform`, `model`, `serial_number`, `site`, `building`, `room`, `rack`, `rack_unit`, `role` (by role id or name), `description`, `tags` (one tag or a list; inherited tags count), `custom` (custom fields by key) or `text`.
- A value matches the whole field, ignoring case. `*` stands for any text, so `"*-sw*"` matches `mad-sw-1`.
- `text` is different: it is words that must each be found in some field, as in a search.
- Each field can appear once per filter (tags can list several).
- A value has at most 1,000 characters, and a condition at most 10,000 values.

A condition can say more than "equals". Write it as a mapping with `value` (one text) or `any` (a list of alternatives), `not` and `match`:

```yaml
Not Cisco, in Madrid or Bilbao:
  vendor: {value: cisco, not: true}
  site: [Madrid, Bilbao]
Lab network:
  address: {any: [10.20.0.0/16, 2001:db8::/32], match: cidr}
Pool:
  address: {value: 10.0.0.10-10.0.0.50, match: range}
Edge or core names:
  name: {any: ["^edge-[0-9]+$", "-core-"], match: regex}
```

- **Either/or.** A list under a field (`site: [Madrid, Bilbao]`) or `any:` holds when any of its values matches. Under `tags`, a list still means every tag, so write `tags: {any: [edge, core]}` for either.
- **Not.** `not: true` holds when none of the values matches. A host without that field is not a match, so `vendor: {value: cisco, not: true}` also shows hosts with no vendor.
- **Regular expressions.** `match: regex` finds the expression anywhere in the value, ignoring case; anchor it with `^` and `$` for the whole value. The syntax is that of Rust's `regex` crate, a pattern is at most 1,000 characters, those of one condition at most 10,000 together, and one that compiles to something very large is refused.
- **Address prefixes and ranges.** For `address` only: `match: cidr` takes `10.20.0.0/16` or `2001:db8::/32` (a bare address is one host), and `match: range` takes `first-last`, both ends included, of one family. An IPv4-mapped address (`::ffff:10.0.0.1`) counts as the IPv4 address. A host whose address is a name, not an IP address, is in neither, so with `not` it is shown: `not 10.0.0.0/8` includes DNS-named hosts that may resolve into 10/8. An address written with leading zeros (`010.0.0.1`) is not read as an IP address.
- All conditions still must hold. A bad expression, prefix or range is refused when you save, with the reason; in a file edited by hand, that filter is listed as a problem and left out.

You can also create one in the app: type words in the filter box and click **Save filter…**. The dialog offers the field, how to compare (equals, regular expression, address prefix, address range), the values (one per line, any of them matches) and **Not**.

### `_snippets.yaml`

Named pieces of command text the whole team shares. See [snippets.md](snippets.md).

```yaml
Show version: show version
```

### `_jobs.yaml`

Saved jobs: a snippet, a script, or a file to send or fetch, plus the hosts to run it on. See [jobs.md](jobs.md).

```yaml
Madrid versions:
  snippet: Show version
  folder: Europe/Madrid
```

### `_highlights.yaml`

Highlight rules for terminal output: a name, a regular expression and a colour. Rules are on unless you set `enabled: false`. Using the name of a built-in rule changes that rule.

```yaml
bgp-idle:
  pattern: '\bIdle\b'
  color: '#ff8800'    # #rrggbb, #rgb, or a terminal colour name such as red
ipv6:
  enabled: false      # turn a built-in rule off
```

Your rules come first, then the built-in ones; where matches overlap, the earlier rule wins. You can also edit them in the app: **Settings**, then **Rules…** beside **Highlight keywords in output**.

### `_checks.yaml`

Rules for what the backed-up configurations must have and must not have. See [config-checks.md](config-checks.md).

```yaml
No web server:
  ios:
    must_not_have: ip http server
```

### `_templates`

A folder of your own TextFSM templates, which make tables of what show commands answer. See [Results as a table](jobs.md#your-own-templates).

### `_platforms.yaml`

<a id="platforms"></a>Platform definitions tell jobs how to drive a kind of device: its prompt, how to switch off paging, how to show its configuration. The app ships definitions for common platforms; add your own here, or change a built-in one by naming it.

```yaml
mikrotik:
  prompt: '\[\S+@\S+\] >'     # required: a regular expression
  other_names: [routeros]
  show_config: /export
  file_folder: 'flash:'       # where files belong on the device
eos:
  disable_paging: terminal pager 0
```

The optional keys are `other_names`, `disable_paging`, `privilege_command`, `privilege_prompt`, `show_config`, `ignored_lines`, `error_patterns`, `pager_pattern`, `quiet_timeout`, `command_timeout`, `checksum_command`, `checksum_algorithm`, `file_folder`, `guarded_commands`, `username_prompt`, `password_prompt`, `logout_command`, `free_space_command`, `secret_patterns`, `config_end` and `config_min_lines`. `config_end` is a pattern for the last line of a whole configuration (`^end$`) and `config_min_lines` the least number of lines one has: a config backup that does not fit keeps nothing (see [What is not kept](config-backups.md#what-is-not-kept)). `secret_patterns` is a regular expression for secrets the built-in masking rules do not know (see [Mask secrets](config-backups.md#mask-secrets)): on every line of a configuration that leaves the app masked, the text of its first group in brackets, or the whole match if it has none, becomes `<masked>` (`auth-token (\S+)`); it only adds to the built-in rules. `guarded_commands` adds commands that ask before a paste, a snippet or the command window sends them on that platform's hosts (a list, or text with the commands separated by commas): each is words, and a word may give its shortest form with the rest in brackets, so `sys[tem] res[et]` also matches `sys res`, and a word in angle brackets stands for any one word (`no rou[ter] bgp <asn>`), or, written `<number>`, for one that begins with a digit (`10`, `10,20-30`), but not as its first. It only adds: the commands the app always guards (see [commands that take a device down](sessions.md#commands-that-take-a-device-down)) are not part of the definition, and `guarded_commands: ''` on a built-in platform clears only what the workspace added. A definition adds at most 1000 commands, each of at most 256 bytes; one with more is reported and not used, and its first 1000 are guarded all the same. A definition from the workspace that adds commands is approved again like any other change. `username_prompt` and `password_prompt` match the whole last line of a telnet or serial login's questions, answered from the credential profile when the host's `answer_login` is on (`Username:`/`login:`/`User:` and `Password:` unless set). `logout_command` is the line a job sends at the end of a host it reached on a serial console, since closing the port does not log out (see [Jobs](jobs.md#serial-consoles)); unset, the built-in `ios`, `eos` and `nxos` use `exit` (a default in the app, not part of the definition), and `logout_command: ''` clears that; without one the console is left logged in, and the job says so. `free_space_command` lists a folder with the bytes free there, with `{folder}` where the folder goes (`dir {folder}`): a file job runs it on a device whose SFTP does not say how much is free (see [The free space of every device](files.md#the-free-space-of-every-device)); unset, the built-in `ios` and `nxos` use `dir {folder}`, and `free_space_command: ''` clears that. `checksum_command` is run on the device after an upload to check it, with `{path}` where the file goes, and `checksum_algorithm` (`md5`, the default, or `sha256`) says which checksum it prints (see [Files](files.md)). `pager_pattern` matches the whole last line of a pager waiting for a key (`--More--`): jobs, and snippets with steps, answer it with a space and keep nothing of it. `quiet_timeout` and `command_timeout` are whole seconds (1 to 86400): how long a host may stay quiet without its prompt (60 unless set) and how long one command may take (1800 unless set), unless the job sets its own. The **Platform definitions** button at the top of the Hosts view lists everything that applies, with the reason for any definition that cannot be used.

A `file_folder` must be a path SCP can take, even on a device that offers SFTP, because the same definition is used for devices with SCP only: letters and digits (A-Z, a-z, 0-9), spaces and `` . _ : / - # $ ( ) * + , = ? @ [ ] ` { } ~ ``, not starting with `-`. A folder with any other character, a letter outside ASCII included, makes the definition unusable, and the reason names the character. A definition that changes a built-in one is unusable as a whole: the hosts on that platform get neither the built-in definition nor your change (a config backup included), and a job says that the definition is refused, with the reason, when it skips them. The folder is checked without the spaces around it, as a job uses it (see [Files on a device](files.md#a-device-with-scp-only)).

### `_roles.yaml`

<a id="roles"></a>Roles say where a device sits in the network, and give it an icon in the tree. The app's own roles have the quiet colour of the text, so that colour is left to say something (production, a problem); a role you add to the workspace is drawn in its own colour. The app ships a starter list: `core`, `distribution`, `access`, `edge_router`, `firewall`, `load_balancer`, `wireless_controller`, `access_point`, `console_server` and `server`. Add your own, or replace a built-in one by using its id:

```yaml
spine:
  name: Spine          # optional: defaults to the id
  icon: switch
  color: "#2563eb"
firewall:
  name: Perimeter firewall
  icon: firewall
  color: "#b91c1c"
```

`icon` is one of `core`, `distribution`, `access`, `router`, `firewall`, `load_balancer`, `wireless_controller`, `access_point`, `console_server`, `server`, `switch`, `cloud`, `storage` or `generic`. A host names its role by id with `role: spine`. A role that no file defines still works; it is shown with a neutral icon and colour.

Only the `_roles.yaml` at the workspace root counts.

## Jump hosts

A jump host (a bastion) is another host of the same workspace that enodix connects through. Set `jump_host` on a host, or once on a folder to cover everything below it:

```yaml
# Europe/Madrid/_folder.yaml
jump_host: Europe/bastion-eu.yaml
```

Name the jump host by its **id**: its file's path from the workspace root, with the extension, as the **Jump host** setting's list offers it. Matching ignores case. The jump host's own settings apply to it, including a jump host of its own, so chains work. The bastion itself is reached directly even though its folder names it.

A jump host must be reached over SSH. A host that names itself, or a chain that comes back round, is reported as a loop.

A host whose `jump_host` is set but cannot be read is not connected to at all, rather than directly (see [Problems in files](#problems-in-files)).

When you rename or move a host or a folder in the app, every `jump_host` that named it, and the saved jobs that target it, are rewritten to the new path.

## Production and other environments

`environment` marks a host as `production`, `staging` or `lab`. Setting it on a folder marks everything below.

- The **Hosts** view draws a line at the left of every host that has one: solid red for production, dashed for staging, dotted for lab. Tabs have the same line, so you can tell them apart without the colours. The word stands where the line starts: on a folder whose hosts are all of one environment, on a host outside such a folder, on the selected host, and on every host of a filtered list. A closed folder with only some of its hosts in production says **some production**.
- A terminal has the same line at its left, and production's tabs and header are red. With several panes open, the production pane you type in has a red frame round all of it.
- A paste with a line break into a production host, one line with its Enter included, always asks first, even if you turned those questions off in **Settings**.
- Joining a production session to a multi-send group asks first.

See [sessions.md](sessions.md) and [multi-send.md](multi-send.md) for how this plays out in terminals.

## Find hosts

**Filter box.** The **Filter hosts** box at the top of the **Hosts** view narrows the tree as you type. Every word you type must be found in some field of the host: its name, address, tags (inherited ones included), vendor, model, platform, role, site, any other detail or a custom field value. Press **Escape** to clear it: the folders go back to how they were open before you typed (the host you selected meanwhile stays in view). The tree stays quick with tens of thousands of hosts: while it is still finding the hosts for what you typed, the keys you type meanwhile are taken together.

**Saved filters.** The words under the box are the filters of `_filters.yaml`. Click one to show only its hosts (click again to show everything). While a filter is applied, **Run snippet…** and **Back up** beside it work on exactly the hosts it shows; its "…" has the other jobs and **Delete filter…**.

**Search palette.** **Ctrl+K** opens the command palette to search hosts and snippets from anywhere. Matches on the name come first, then address, tags and other fields.

### Selecting several hosts

Click a host, then **Ctrl+click** (or **Cmd+click**) to add or remove hosts, or **Shift+click** to select a range. Right-click the selection for jobs on exactly those hosts: **Run snippet…**, **Run script…**, **Send file…**, **Fetch file…**, **Back up configs**, **Fill in from devices…** and **Find neighbours…**. **Escape** ends the selection. Dragging a host moves only that host and ends the selection.

The same menu acts on the hosts themselves:

- **Connect** opens each selected host in a tab of its own, as clicking **Connect** on each would. On a folder, **Connect to all hosts** does the same for every host in it and below it. More than 5 sessions ask first; production hosts among them ask once more, naming them. Nothing joins multi-send by itself.
- **Edit setting…** writes one setting (protocol, port, credential profile, jump host, environment, legacy crypto, terminal type, logging or a serial line setting) to every selected host. A second window lists the files that will change before anything is written; hosts that already have the value are left alone. A blank value removes the setting from each host, which then inherits it again. A value no host file could hold, or a file changed outside the app since it was loaded, stops the whole edit with nothing written.
- **Move…** moves the hosts into a folder; the references to them (jump hosts, saved jobs) follow, as with one host. If a name is taken in that folder, nothing is moved.
- **Delete…** asks, naming the number of hosts and listing their files, then deletes them (see [Deleting](#deleting)).

If the file system refuses one host after the checks, the others are still done and the Hosts view names the host and the reason.

## Edit in the app

Everything in a host file can be changed in the app, and the app writes the YAML for you.

- **New host…** and **New folder…** are in the **Add** menu at the top of the view (as **Host…** and **Folder…**) and in the tree's context menu. They create in the selected folder, and the form lists what the host takes from its folders that decides where the app connects and with which login: the protocol and port, credential profile, jump host, proxy, forwards and the like. The importers list the same for the folder imported into.
- Select a host to see its details sheet; **Edit host** (**Ctrl+Shift+E**) opens an editor in a tab with room for every field: Device, Location, Connection, Tags, Custom fields and Description.
- Right-click a host or folder for **Move…** and **Delete…**, or drag it onto another folder. **F2** renames the selected one. Names cannot start with `.` or `_`, contain characters that file names cannot hold, or be longer than 245 bytes (245 plain letters, fewer with accents or in other scripts); every import checks its host and folder names the same way.

### Deleting

A host always asks before it is deleted. A folder asks when there is any file in it or below it, and says what it holds: "12 files, 8 of them hosts that could not be read". The tree does not show every file: a host file with a merge conflict in it, or a script, only shows up in that count. A folder that holds nothing but folders, their `_folder.yaml` files and empty `.gitkeep` files goes at once.

What you delete goes to the system's recycle bin (the trash on Linux), and you can restore it from there. Where that is not possible it is deleted for good:

- On Windows: on a network share or a memory stick, for a path of 260 characters or more (inside the folder too), for what is too large for the recycle bin, and when you turned the recycle bin off.
- On Linux: on another drive than your home folder's, when you may not create files at the top of that drive.

If the recycle bin is there but does not take a file, for example because another program has it open or the disk is full, nothing is deleted for good instead: the file stays and the app says why.

## Edit files by hand, and keep them in git

The app watches the workspace folder. Edit a file in your editor, run `git pull`, or copy in a hundred new hosts, and the tree updates a moment after the changes settle.

A file can also change while you have it open for editing, or just before the window shows the new version. What the pull brought is not undone when you save or delete:

- **In the host editor** a change from outside shows at once, beside your unsaved edits. Lists are compared entry by entry: each custom field, tag, web link, port forward and pinned button on its own. So your edit to one custom field and a colleague's to another are both saved.
- If both of you changed the **same** field or entry, the editor shows your value and the one on disk, with **Keep mine** and **Take theirs** for each. **Save** saves nothing until you have chosen.
- **A snippet, a platform or a highlight rule** is compared as a whole. If it changed on disk since you opened it, the editor shows what differs, with the same two buttons, and saves nothing until you choose. After **Keep mine**, **Save** writes your version over the one on disk. If you had not edited anything, the editor just shows the new version.
- **A folder's description** is saved as you leave its box. If it changed on disk meanwhile, the details show both versions, and **Keep mine** saves yours at once. Closing the window before you chose asks first.
- **A folder's settings and tags** are saved one by one, so a change to the port leaves a colleague's new jump host as it is. If both of you changed the same setting, yours is not saved and the app says so: look at the new value, then change it again.
- **A saved job** you rename keeps what changed in it on disk. **A saved filter** you save under the name of another replaces it; if that one changed on disk or came with a pull since you opened the dialog, the app says so and replaces it only when you choose **Save** again.
- **Nothing is deleted that is not as you last saw it.** If a host, a folder, a snippet, a saved job, a filter, a platform or a highlight rule changed on disk before you said yes to its delete, it stays and the app says why. Look at it as it is now, then delete it again if you still want to. If a file was added to a folder, removed from it or changed after the question, the question comes again with the new numbers.
- If a snippet, platform or rule you are editing is no longer on disk, **Keep mine** lets you save it as a new one, and **Take theirs** drops it. A host that is gone from the disk is gone from the editor too.

Because the files are the only source of truth, a workspace fits git well:

- commit the whole folder, `_workspace.yaml` included;
- review inventory changes like code: a change to one host touches one file;
- use branches and pull requests for bigger reorganisations.

**No password is ever written to a workspace file.** A host holds the *name* of a credential profile (`credential_profile`), never the login itself; the passwords live in the **Logins** view, on each person's computer (see [../trust.md](../trust.md)). Imports skip password columns too. Even so, keep secrets out of your own `custom` fields and web links.

### Problems in files

A file enodix cannot use (invalid YAML, a missing `address`, a bad `port`) never stops the rest of the workspace from loading. The **Hosts** view shows a line at the foot with the number of problems; open it to see each file with what is wrong. What is lost meanwhile depends on the file:

- **A host file** with a value that cannot be used is left out whole: the host is not in the tree until the file is put right. Only a forward is left out alone.
- **A `_folder.yaml`** loses only the keys that cannot be used (`keepalive: 30s`, `port: ssh`), and the problem names each one. The rest of the file still counts for the hosts below: its environment, jump host, credential profile, tags. A key left out is as if it were not written, so a folder further up, or the default, decides it. The keys below are the exceptions.
- **A `jump_host`, `proxy` or `proxy_command` that cannot be read** in a `_folder.yaml` (`jump_host: [bastion.yaml]`), or a `_folder.yaml` that cannot be read at all and has one of those words in it (or that is too large, or not text, so that nobody can tell), keeps the hosts below from being connected to over the network until it is put right: connecting could go around the jump host or the proxy. Sessions, Files tabs, port forwards, jobs, `enodix-cli` and Python scripts all refuse them, and say which file. A host or a nearer folder that sets its own (`proxy: off` included) is reached as it says, and the serial console always works.
- **An `environment` that cannot be read** in a `_folder.yaml` (`environment: Production`, with a capital), or a `_folder.yaml` that cannot be read at all (invalid YAML, the marks a git merge leaves behind), makes the hosts below count as **production** until it is put right: jobs, pastes and the [command guard](sessions.md#commands-that-take-a-device-down) ask as they do for production. A host or a nearer folder that sets its own `environment` keeps it. When the whole file cannot be read, its credential profile and other settings do not apply either.
- **A `telnet_tls` that cannot be read** in a `_folder.yaml` (`telnet_tls: yes`) counts as `true`, so that a slip in this key never sends a login in clear. So does a `_folder.yaml` that cannot be read at all and has that word in it. A host or a nearer folder that sets its own `telnet_tls` keeps it.
- **More platforms than anybody needs** are left out, with the reason: of the platforms of `_platforms.yaml` that are not built in the first 200 count, and one with more than 100 other names does not. A platform's pattern is at most 10,000 characters, and one that compiles to something very large is refused.
- **A file whose aliases** (`*name`) stand for more than 64 MB of settings is not read, and **folders more than 64 levels deep** are not read either.
- **A file larger than 4 MB** is not read at all, whatever it holds: a file that size is usually an export gone wrong. The app does not save one that large either.
- **A folder's settings under another name**, such as `_folder.yml`, are not read, and the file is listed as a problem. The name must be `_folder.yaml`.

One problem is about files that load whole: **two hosts with the `netbox_id` (or `nautobot_id`) of one device**, usually because a host file was copied by hand. They are listed when the sync's record in both files (`netbox_sync`) names the same system. Both hosts are in the tree and work, but the [NetBox sync](cli.md#keep-the-inventory-in-step-with-netbox-or-nautobot) updates neither until you remove the id from one of them.

Another is **a key that is nearly one the app knows** (`enviroment`, `jumphost`, `credential-profile`), in a host file or a `_folder.yaml`. The app ignores a key it does not know, so without this line nothing would tell you that the environment was never set. The problem names the key and the one it looks like; the file loads as before. If the key is your own and only looks alike (`rank`, `ports`), nothing is wrong: put it under `custom`, or leave the line. Whatever is under `custom`, and keys that look like none of the app's, are never listed.

The [pre-flight list](jobs.md#the-pre-flight-list) of a job names each folder file with a problem and the job's hosts below it.

## Import hosts

Right-click a folder, or use **Add**, **Import** at the top of the view, to import into it.

From NetBox or Nautobot there is no window: the headless `enodix-cli netbox` command syncs their devices into the workspace, one way and without deleting anything (see [the headless binary](cli.md#keep-the-inventory-in-step-with-netbox-or-nautobot)).

### From a CSV file

**Add**, **Import**, **CSV…** reads a spreadsheet exported as CSV. Commas or semicolons both work, quoted values are fine, and files saved by Excel open as they are.

1. Choose the file and the folder to import into, then **Next**.
2. Map each column. enodix suggests a mapping from the header (`hostname`, `ip address`, `manufacturer`…). A column can fill a host field, a **setting**, a custom field, tags (separated by `,`, `;` or `|`), or a **Folder path** such as `Europe/Madrid`, created under the target folder. A value of several lines is put on one. Choose ignore for what you do not need.
3. **Preview** shows what would happen to every row: new, already in the workspace, empty or in error. Nothing is written yet. A new row with the address of a host you already have under another name says so.
4. **Import**.

A host that already exists (same folder and name) is never overwritten unless you tick **Replace** for it. An address column is required, and the name defaults to the address when no name is mapped. Columns that look like passwords (`pw`, `enablePass`, `snmpCommunity`) are never imported.

A cell that starts with a `'` followed by `=`, `+`, `-`, `@`, a tab or a carriage return has that `'` taken off: spreadsheets and the export add it so the value is not run as a formula. So `'-5` comes in as `-5`, while `'plain` keeps its quote.

#### Settings, ports, profiles and jump hosts

How to connect can come from the file too. These columns are suggested from headers such as `protocol`, `port`, `jump host`, `environment`, `legacy crypto`, `terminal type`, `logging`, `serial port`, `baud rate`, `data bits`, `parity`, `stop bits`, `flow control`, `username` and `credential profile`:

| Column | Takes |
| --- | --- |
| Protocol | `ssh`, `telnet` or `serial` (any case) |
| Port | a number from 1 to 65535 |
| Credential profile | the name of a profile |
| Jump host | the id (`Core/bastion.yaml`) or the name of a host of the workspace or of the file; a name must belong to one host only |
| Environment | `production`, `staging` or `lab` |
| Legacy crypto, Logging | `yes`/`no`, `true`/`false`, `on`/`off`, `1`/`0` |
| Terminal type | `xterm-256color`, `xterm`, `vt100`, `ansi` or `linux` |
| Serial port, baud rate, data bits, parity, stop bits, flow control | as in the serial settings of a host |

A jump host that is not found fails its row, and so does a row that names a row of the file that fails, or a loop of jump hosts among the rows. An empty cell sets nothing. A value the app would refuse (a port of 70000, a protocol of `ftp`) fails its own row, with the column named; the other rows import.

**Split a port written after the address** (a checkbox on the mapping step) turns `10.0.0.1:2222` (or `[2001:db8::1]:830`) into the address and the port. With a Port column too, the two must agree. Without the box, such a row fails, as New host refuses it.

A **Username** column proposes credential profiles, one per distinct username. On the preview you name the profile each username logs in with (it starts as the username, made different from the others; empty means none), and the hosts get that profile name. A profile name is one name whatever its case, so two usernames cannot share one, and a name that is already a profile for another username is refused: the preview says so, and the rows of those usernames fail until you choose other names. A name that is already a profile for the same username is used as it is. enodix never imports a password: the report lists the profiles still to set up in **Logins**, each with its username and how many hosts use it.

**How much an import takes.** A CSV, Nornir, Ansible, MobaXterm or `.reg` file may have up to 64 MB. An import whose hosts and values would take more than 256 MB of memory, as when one long value goes to thousands of hosts, is refused with that reason: import a smaller part of it. Ten thousand hosts with a hundred values each are far below that. An import makes no host or folder whose name has an invisible or control character in it, and takes no such address: it could look like another one. That host fails with this reason, and the others import. Emoji and the joiners that Persian or Indic scripts need are fine in names, and a folder that is already there is used whatever its name.

### From a Nornir inventory

**Add**, **Import**, **Nornir inventory…** reads a Nornir simple inventory: a hosts file (required), and optionally a groups file and a defaults file.

- `hostname` becomes the address, `port` the port, `platform` the platform.
- Values a host does not set come from its groups, then from the defaults.
- Every group a host belongs to becomes a tag, and every `data` entry a custom field.
- Numbers, `true` and `false` need no quotes in the inventory to keep their form: `asn: 65000.10` is imported as `65000.10`. This holds for an Ansible inventory in YAML too. Only a whole number of 20 digits or more must be in quotes, or the file is refused. A list that holds more than plain values becomes JSON, where a number whose digits JSON would change is written as text (`"65000.10"`) and the value `True` as `true`.
- `connection_options` give the port (the `port` of a Netmiko, Paramiko or Scrapli entry, not NETCONF's or NAPALM's, whose port is that of the device's API; a level's own `port` first, and the host's own entries before its groups') and an SSH or Telnet transport (a Netmiko `device_type` ending in `_telnet`, or an `extras.transport`); the rest of them is not imported. When the plugins of a host disagree (a NAPALM `transport: telnet` beside a Netmiko `device_type: cisco_ios`, which is SSH), the first one that names a transport still gives it, and the preview and report say so for that host.
- Passwords and other secrets and usernames (these belong in a credential profile) are not imported, and neither is a platform, group name or `data` entry with an invisible or control character in it (emoji are fine). Text of several lines is kept on one, with a blank for each line break and tab: in a snippet, a line break would make a command of its own. The preview lists what was left out.

**Keep groups as folders** puts each host in the folder of one of its groups, below the folders of that group's parents (the first parent of each), inside the folder you import into. You choose whether the **first** or the **last** group a host names makes its folder; a host with no group stays in the folder you import into. A folder the import creates gets its group's own `port` and `platform` in its `_folder.yaml`, once, and its hosts no longer repeat them (a host whose groups give it another value keeps that value). Folders are found ignoring letter case, as the file system does: a folder that exists already (or that another group of another spelling makes) is used under its own spelling and never changed, so its hosts keep their values. When two groups make one folder (`Lab` and `lab`, or `Lab` and `Madrid/Lab` both below `Madrid`), their hosts share it, the folder gets the first group's values, and the import's report names the second group. A group named by its path below its parent group (`Madrid/Lab` whose parent is `Madrid`, as the Python package names the groups of a workspace's folders) makes the folder `Lab` in `Madrid`; any other group name with a `/` cannot be a folder, and the hosts it would hold fail with that reason. Groups are still tags. The preview shows the port and platform each new folder gets, and at each host the port it takes from one.

**Ansible inventories** are read on the same path: choose **Ansible inventory** and one file, YAML (`all`, `hosts`, `vars`, `children`) or INI (`[group]`, `[group:vars]`, `[group:children]`). A host's name is its address unless `ansible_host` says another; `ansible_port` is the port, `ansible_network_os` the platform, `ansible_connection` (also in its `ansible.netcommon.` form) an SSH or Telnet transport when it names one, and `ansible_user` a username (not imported). Every other variable becomes a custom field, and `all`'s variables apply to every host. A numeric or single-letter range in a host name (`web[01:03]`, or with a step, `web[01:09:2]`) is written out. Ansible's own order between group variables is not reproduced: a host's variables win, then its groups' in the order it lists them. A dictionary in an INI inventory (`snmp='{"location": "lab"}'`) is read as in YAML: a custom field for each entry (`snmp.location`), and no secrets. Vault-encrypted values (`!vault`) are never decrypted and never kept: they are removed and listed like passwords. A file of more than 200,000 hosts is refused; a file that is not valid YAML gives its YAML error (a file is read as INI only when no line of it is YAML's: a `key:`, a `- item`, or a `[a, b]` list), and a file that is a list of hosts rather than a mapping of groups is refused. A host listed in two groups with different values keeps the first. **Not verified against a real Ansible inventory:** the mapping was tested with made-up files.

As with CSV, you see a preview first, and existing hosts are replaced only if you tick them.

### From an SSH config file

**Add**, **Import**, **SSH config…** reads an OpenSSH client config, `~/.ssh/config` by default, so the hosts you reach with `ssh name` become hosts of the workspace.

![The preview of an SSH config import: new hosts, two of them behind a jump host](../images/ssh-config-import.png)

- Each name on a `Host` line becomes a host, unless it has a wildcard (`*`, `?`) or a `!`. Its values are worked out as `ssh` does: the lines before the first `Host`, then every `Host` block that matches the name, in order, with the first value of each keyword winning. A comment at the end of a line (`Host sw1 # core switch`) is left out.
- `HostName` becomes the address (the name itself when there is none, as for `ssh`; `%h` in it stands for the name). `Port` becomes the port.
- `ProxyJump` becomes the jump host chain: the last hop is the host's jump host, and each hop goes through the one before it (`ProxyJump a,b` makes `b` the jump host and `b` goes through `a`). A hop is a `Host` of the file; one that is not (`ops@gw.example.net:2222`) becomes a host of its own, named after its address, which the preview marks as made for the jump. A hop that is not a `Host` gets the lines `ssh` would apply to that name (the global lines and the wildcard blocks that match it, such as `Host bastion*` with a `HostName %h.corp.net`). A user or port on a hop is what `ssh` uses for that hop: when it differs from the host's own, the import makes a jump host entry of its own for it (`jump@bastion`, `bastion-2200`), with its own proposed profile, and the host itself stays as it is. A hop user on a host that has an `IdentityFile` and no `User` logs in with that key. A `ProxyJump` of more than 32 hops, a hop that is not an SSH address, a hop naming the host itself, a loop of jump hosts and `ProxyCommand` are listed, for you to set the jump host by hand.
- `User` becomes a **credential profile** the preview proposes: with the `IdentityFile` of the host when it has one (the profile refers to the key file where it is: no key is copied; a relative path starts in `~/.ssh` (OpenSSH itself starts it in the folder `ssh` runs in, which the app cannot know), and a path on a network share, `\\server\share\...`, is left out, as opening it would sign in to that server with your Windows account: choose such a key yourself in **Logins**). A user with no key uses the SSH agent only when the config shows it (`IdentityAgent` other than `none`, or `ForwardAgent yes`); otherwise its login is left to set up, since the agent rarely logs in to password-only network gear. The import creates the profiles you named in your credential store; a profile that already has that name is never overwritten. Hosts with the same user and key share a proposal; a user with a key and the same user on the agent are two. Name each one in the preview (empty means none). The import then makes the profiles you named, with no password: a key with a passphrase asks for it when you connect. Only the first `IdentityFile` is used, and an `IdentityFile` with no `User` is listed, since a profile needs a username.
- `KexAlgorithms`, `HostKeyAlgorithms` and `PubkeyAcceptedAlgorithms` that name an old algorithm (`+ssh-rsa`, `+diffie-hellman-group1-sha1`) turn **Legacy crypto** on for the host.
- `LocalForward` and `DynamicForward` become the host's port forwards (`local-8443`, `socks-1080`). One that would listen on a non-loopback address is listed and left out, as the workspace allows only loopback.
- `ServerAliveInterval` becomes the **keepalive** setting (`0` is off, and `1m` or `2h30m` is a time as in `ssh`) and `ServerAliveCountMax` the unanswered keepalives allowed.
- `Include` lines are followed: a relative path starts in `~/.ssh`, `~` is your home folder, and `*` and `?` match file names. Up to 16 levels and 64 MB in all are read, and a file that includes one being read is not read again. The preview and the report list each included file, and why one was not read (not found, a cycle, too deep, on a network share, not a plain file). A `Host` in an included file is a host of the import; lines of an included file inside a `Host` block belong to it.
- `Match` blocks are listed once each and their lines are not applied (an `Include` inside one is listed and not followed), since they test things `ssh` finds out when it connects. Other keywords are listed once each too.

As with the other imports, you see a preview first, and existing hosts are replaced only if you tick them.

### From SecureCRT

**Add**, **Import**, **SecureCRT…** reads SecureCRT's XML export (**Tools, Export Settings**) or its `Sessions` folder of `.ini` files, so that someone with hundreds of saved sessions does not retype them.

- Folders become folders, below the folder you import into. A session becomes a host named after it.
- The host name is the address and the port the port (`[SSH2] Port`, or `Port` for Telnet). The protocol is SSH2, Telnet or Serial, with its line settings (port, baud rate, data bits, parity and stop bits). SSH1 and every other protocol are listed as not supported. The flow control of a serial line is not imported: set it in the host's serial settings.
- The emulation becomes the terminal type when there is an equivalent (Xterm, VT100, ANSI, Linux); the others are listed. The description becomes the host's description.
- **Algorithms and Legacy crypto.** SecureCRT's algorithm lists are not imported, and **Legacy crypto is never turned on for you**: its default lists hold old algorithms next to modern ones, and turning it on from them would weaken every host. When a session's list holds only old algorithms, the preview says so, and you turn Legacy crypto on in that host's settings if the device needs it. Logon scripts and send strings are listed as left out and never read.
- A firewall of the kind `Session:<path>` that names another session of the file becomes the **jump host**. Any other firewall is listed as left out.
- The **username** of each session proposes a credential profile, one per username, as in the CSV import: you name them on the preview, and a name that is taken by another username, or is a profile for another username, is refused.
- **A stored password or passphrase is never read.** Its obfuscated value is dropped as the file is read, never decoded and never written, shown or logged; the preview says, for each session that had one, that the stored login was left behind. The report lists the credential profiles to set up in **Logins**.

As with the other imports, you see a preview first, and existing hosts are replaced only if you tick them.

**Not verified against a real SecureCRT export.** The reader was written from the documented shape of SecureCRT's files (the XML export and the `.ini` session files, in UTF-8 or UTF-16) and tested with made-up files of that shape. Until it has been run on a real export, check the preview with care, above all the ports and serial line settings, and report what a real file does differently.

### From MobaXterm

**Add**, **Import**, **MobaXterm…** reads a `.mxtsessions` export (**Sessions, Export**) or the `[Bookmarks]` sections of `MobaXterm.ini`.

- Folders become folders, below the folder you import into. A session becomes a host named after it.
- **SSH**, **Telnet** and **Serial** sessions are imported: host, port, username, the terminal type when there is an equivalent, and the comment as the description. A serial session gives its port (the description MobaXterm saves after it is left out) and speed; one saved with only a description, such as `(USB Serial Port)` for a device that was unplugged, names no port and is skipped, as is one whose port the app refuses; its data bits, parity, stop bits and flow control are listed as left out. Every other kind (RDP, VNC, SFTP, FTP, a shell, a browser, ...) is listed as not supported.
- An **SSH gateway** becomes the **jump host** when exactly one SSH session of the same file has the gateway's host, port and username (any username, when the gateway names none). Otherwise (no such session, several, the session itself, or several gateways) it is listed so that you set the Jump host yourself.
- The **username** of each session proposes a credential profile, as in the CSV and SecureCRT imports. A `<default>` username is none. A **private key file** is listed, not imported: choose it when you set up the credential profile.
- **Passwords are never read.** Only the `[Bookmarks]` sections are read; MobaXterm's `[Passwords]` and other sections are skipped unseen, and the preview says so.

Numbers in these files are decimal.

**Not verified against a real MobaXterm export.** The layout was taken from the community's notes on the format, since MobaXterm documents none, and tested with made-up files of that shape. The fields of a serial session are the least certain. Check the preview with care, and report what a real file does differently.

As with the other imports, you see a preview first, and existing hosts are replaced only if you tick them.

### From PuTTY and KiTTY

**Add**, **Import**, **PuTTY or KiTTY…** reads the saved sessions of:

- a **`.reg` export** of PuTTY's `HKEY_CURRENT_USER\Software\SimonTatham\PuTTY\Sessions` key, or of KiTTY's `HKEY_CURRENT_USER\Software\9bis.com\KiTTY\Sessions` (from `regedit`, **Export**);
- the **registry** itself, with the **Registry** button (Windows only): PuTTY's sessions, then KiTTY's when it is not portable. Host names and usernames with letters outside English come out as written;
- the **`~/.putty/sessions`** folder of PuTTY on Linux (newer versions use **`~/.config/putty/sessions`** when it exists), or KiTTY's **`Sessions`** folder (its subfolders become folders; PuTTY has none). A single session file works too. A folder is read up to 64 MiB of session files and 200,000 entries in all; past that it is refused, so choosing a wrong folder (your home, a drive) stops at once.

Each **SSH**, **Telnet**, **Raw** or **Serial** session becomes a host named after it: host name (a `user@host` gives the username too), port, username, terminal type, the Backspace key (**Backspace sends**) and, for a serial session, its line, speed, data bits, parity, stop bits and flow control (XON/XOFF and RTS/CTS; DSR/DTR and one and a half stop bits are listed as left out). `Default Settings` is PuTTY's template, not a session, and is skipped. **Rlogin** sessions are listed as not supported.

- **Legacy crypto** is turned on only when the cipher list puts DES or Arcfour, or the key exchange list puts `dh-group1-sha1`, above PuTTY's `WARN` line. PuTTY's own default lists keep them below it, so an ordinary session leaves it alone, and the preview says why when it is turned on. The host key list is not read for it: PuTTY offers DSA above its `WARN` line by default. A device that PuTTY reaches with DSA, 3DES or SHA-1 needs Legacy crypto turned on by hand; the connection error says so.
- The **username** of each session proposes a credential profile, as in the other imports. A **private key file** and a **proxy** are listed, not imported: choose the key (PuTTY's `.ppk` is read) when you set up the credential profile, and set up the proxy by hand. An **SSH proxy** that forwards the connection (PuTTY's "SSH to proxy and use port forwarding") is the host's **Jump host** when it names another SSH session of the import, by that session's name or by its host and port (and the proxy's username, when both give one); otherwise the preview says why it was not.
- **Stored logins are never read.** A value named like a password, PuTTY's proxy password and KiTTY's stored password and `Autocommand` (it can type one) are dropped as the file is read.

Numbers in a `.reg` export or in the registry are written as hexadecimal dwords (`0x16` is port 22); numbers in session files are decimal.

**Not verified against real PuTTY or KiTTY files.** The layout was taken from PuTTY's documentation and source and tested with made-up files of that shape. KiTTY's file format and the serial codes are the least certain. Check the preview with care, and report what a real file does differently.

As with the other imports, you see a preview first, and existing hosts are replaced only if you tick them.

Every import finishes with a report of what was created, replaced, skipped and what failed. A host whose file was changed or removed in another program after the preview is not replaced: it is listed as failed, and your edit stays.

## Exporting hosts

**Export hosts…** in the **Add** menu of the Hosts view saves the hosts the tree shows: everything, or what the typed words and the active saved filter leave. Name the file `.csv` or `.json` in the save dialog.

- **CSV** uses the columns of the CSV import (`name`, `address`, `vendor`, `platform`, `tags`, `folder`, the settings, your custom fields…), so the CSV import with the suggested mapping brings the hosts back, folders included. A column nobody fills is left out.
- **JSON** is what `enodix-cli inventory` prints for those hosts: the settings as they apply once inherited, the jump hosts in order, the folders and the problems of the workspace.

The CSV holds what each host sets **itself**. A port, tag or environment a host takes from its folder is not written, so after an import the host still inherits it from whatever folder it lands in. The CSV cannot carry:

- the settings, descriptions and tags of folders;
- the settings the import has no column for (timeouts, keepalives, anti-idle, backups, paste pacing, encoding, keys, agent and X11 forwarding, log options, upload checks, reconnect), web links, port forwards and pinned buttons (the JSON has most of them). Each such setting a host sets itself is listed as `<host id>: <key>` (for example `Core/r1.yaml: connect_timeout`), so the notice is complete; it shows the first eight entries and counts the rest;
- the username (a host stores only a credential profile name);
- a custom field whose name the import would read as a built-in column, such as `role` when no host has a role, and a tag containing `,`, `;` or `|`;
- a custom field key that differs only in case between hosts: the first spelling is the column, the others are listed;
- a jump host that is not among the hosts exported (a filtered export, say): the host's `jump_host` cell is left empty and the host is listed, so import the jump host in the same file or set it again afterwards;
- two hosts of one folder with the same name (ignoring case), which an import would write as one: the later one is listed, and no jump host points to either.

A jump host is written as the id the import creates for it (`folder/<name>.yaml`), which differs from the host's own id when its `name:` is not its file name. A cell a spreadsheet would run as a formula (starting with `=`, `+`, `-`, `@`, a tab or a carriage return) is written with a `'` in front, and the CSV import takes that `'` off again, so a value such as `-5 degrees` comes back as it was; a custom field whose name starts that way is left out. A text of several lines, such as a description, is written in full but comes back on one line, because a line break in it would act as an Enter in a snippet.

What was left out is listed when the file is saved. **No secret is ever written**: custom fields named like a password or token are left out of both formats and listed, and credentials are not read at all.

## Limits

- A host id is its file path, so renaming or moving a host changes its id. The app rewrites the references it can find (`jump_host`, saved jobs); a reference in a file it cannot rewrite is listed so you can fix it. Session logs and config history follow the host; anything that could not follow is listed too.
- Only the `_roles.yaml` at the workspace root is read; the same file in a subfolder is ignored.
- A `_filters.yaml` filter needs at least one condition, and each field may appear only once: to include and exclude on one field use alternatives and `not`, or a regular expression (an address prefix cannot be combined with a second prefix to exclude from it). The app's **Save filter…** makes one condition; a filter with more is written in the file.
- Only `http` and `https` web links open. The app keeps no web logins.
- A change a colleague makes in a workspace on a network share shows within a minute or two, or when you come back to the app's window: on such a share the system often does not say that a file changed, so the app compares the files' times and sizes itself.
- A workspace cannot be reached while its folder is missing (an unplugged network drive, say). The tree says so and reloads when the folder is back.
- Imports create hosts as files in your workspace; undoing one is a matter of deleting those hosts or using git.
