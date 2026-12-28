Security

- A stored login that is answered over plain telnet asks before it is sent
  again when a jump host on the way was added, replaced, moved or removed; the
  automatic reconnect stops in that case [732].
- When a host moved while its login sent no secret (a key or the SSH agent),
  the first login that would send one there asks first; a script gets the
  enable secret of a moved host only after that yes too [732].
- A script job gets no login and no named secret in a folder that is not
  approved for its workspace, and leaves out hosts whose login waits for your
  yes [732].
- A login you type is sent only to the address the form showed [732].
- The Nornir plugin gives no login to a host the library would reach
  unencrypted or past its jump host, checks the host key also when the script
  brings its own login, and refuses to load a host that changed while the
  inventory was read [732].
- Approving a folder counts only for the workspace identifier named on the
  card, and saving a file job approves exactly the job you saved [732].
- A folder that itself holds the files of a git repository's own folder is
  refused for keeping configurations in git, and one that a committed link
  leads to is asked about [732].
- Every key and certificate on a line is masked, and a password a device
  echoes is left out of a job's output [732].
- A recorded snippet never waits for text that holds what you typed, and an
  answer that is a secret is sent only while the device waits at that question
  [732].
- The device's text can no longer pass for one of the app's own lines in a
  log, and logs, their record and their copies follow no link below their
  folders [732].
- Exports, saved files and workspace files are always written through a new
  file of the app's own [732].
- A link in a workspace that leads to a network share is not opened, and
  neither is one named by an SSH config import or a CA file; it is listed with
  the reason [732].
- An import or sync writes no hosts into a folder that is a link, a saved file
  job does not follow a link that leads out of the workspace, and fetched
  files go only to the folder shown when the job was planned [732].
- A scheduled file job reads the file again right before it goes over one on a
  device, and checks a copy sent over SFTP again before it takes its place, so
  that only the reviewed content is put there [732].
- Reviewing a schedule shows every line each host will be sent, and the file a
  file job moves; the lines of a job and the plan of `enodix-cli` write out
  control characters and invisible ones [732].
- A device you forward the SSH agent to can list its keys and ask for
  signatures, nothing else, over at most 32 connections at once; the agent is
  told which device asks, so keys added for certain hosts only are used for
  those only [732].
- A file a device sends under a hidden name (`.profile`) is saved as
  `_.profile` [732].
- A proxy command starts in an empty folder, so give full paths; it is refused
  when its program or a file named anywhere in its arguments lies in the
  workspace [732].
- Command Prompt tabs do not run a program from the workspace folder for a
  bare command name; type `.\name` for that. Local shells opened from the
  AppImage use the computer's own libraries [732].
- In a system ssh tab, a line that begins with `~` goes to the device; it is
  no command to the client. Locking the vault also drops the logins of its
  jump hosts [732].
- Text a script left on a console's line still counts for the command guard
  after a reconnect, and a line of its that still waits is not sent once you
  take the session back [732].
- The hidden copy written beside a private file during a transfer is as
  private as that file [732].
- Imports and exports know more names of secrets, such as `pw`, `enablePass`
  and `snmpCommunity`, and leave them out [732].

Changed

- What a device, a file or a workspace can take of this computer now has
  limits, far above normal use, and what is over one is refused or left out
  with the reason: login banners, transfers and temporary servers (16 MB of
  the disk stay free), session logs (64 MB stay free), tables, templates,
  highlight rules, YAML aliases, folder depth, forwards and tunnels [732].
- One device cannot keep the others out of a temporary file server by asking
  too often or by never logging in [732].
- An SCP path with a semicolon is refused, with the reason [732].
- The Files tab draws a very long folder 5,000 entries at a time, and a
  running job shows the last part of a very long output [732].
- The preview of a Nornir or Ansible import says which hosts are reached by
  telnet [732].

Fixed

- The text log starts new lines where the terminal does [732].
- Workspaces with very long snippets or very many custom fields open without
  delay, and a configuration that starts with very many blank lines is read at
  once [732].
