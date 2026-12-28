Security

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

Changed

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

Fixed

- The session log follows tab, column and saved cursor moves and a program's
  second screen as the terminal does [732].
- Configuration checks, tables and very large workspaces stay quick with very
  long lines and patterns [732].
