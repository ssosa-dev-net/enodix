# Sessions

A session is a live terminal to one device, over SSH, telnet or a serial
line, or to a shell on your own computer. This page covers everything around it: connecting, the questions the
app asks the first time, tabs and split panes, a terminal in its own window,
reconnecting, searching, pasting safely, session logs, keyword highlighting
and jump hosts.

![The main window with two router sessions in split panes](../images/hero-dark.png)

## Connect to a host

Open the **Hosts** view (Ctrl+Shift+H) and double-click a host, or select it
and press Enter. The host connects with its own protocol (its **Default
protocol** setting: SSH, telnet, raw TCP or serial) and opens in a new tab.

- **Another protocol.** The tree's context menu and the host's details sheet
  also offer **Connect by SSH**, **Connect by Telnet** or **Connect by
  Serial** (whichever the host is not set to). Serial needs the serial
  port chosen in the host's settings first.
- **By name.** Ctrl+K opens the palette: type part of a host's name or
  address and press Enter.
- **Quick connect.** An empty pane, and the first window when no workspace is
  open, show a **Quick connect** form for a device that is not in your
  inventory. Choose **SSH**, **Telnet**, **Serial** or **Local shell**.
  **SSH** takes a host, port and username, and how to log in: **Password**,
  **Key file** (type the path or **Browse...**; an encrypted key asks for its
  passphrase while connecting) or **SSH agent** (the keys your agent holds).
  With a workspace open it also offers a **Jump host**, any host of the
  workspace that speaks SSH (its own jump hosts and its credential profile
  apply, and it asks for a login if it has none). **Legacy crypto** offers the
  old algorithms old equipment needs, and **Terminal type** sets the
  `TERM` the session announces. **Telnet** takes a host and a port (23), the
  same jump host and the terminal type. **Serial**: pick the port from the
  list and set speed, data bits, parity, stop bits and flow control. To keep a
  quick connection, choose **Save as host...** in the session's menu (header
  or tab): it adds a host to the workspace, in the selected folder, with the
  address, port, protocol, jump host, legacy crypto and terminal type it used.
  No username or password is stored; choose a credential profile for the new
  host as for any host.

- **A local shell.** For a ping, `git` on the workspace folder or a Python
  script run by hand, open a shell on your own computer in a tab, a split
  pane or a session window like any other session, with no workspace needed:
  choose **Local shell** in the quick connect form (the form an empty pane
  shows, and so what the **+** button of a pane opens), or **New local
  shell** in the palette. See "Local shell" below.

![Connecting to a host from the Hosts view](../images/connect.gif)

The tab shows the host's name and its state: a filled green circle when
connected, a ring while connecting, a grey cross once closed. The header line
above the terminal reads as a prompt: **Production** first, filled, for a
production host, then the sign of the host's role (hold the pointer on it for
its name), the host's name (after its username for a quick connection), its address and the
jump host it goes through. After them come the words worth knowing:
**Staging** or **Lab**, **Unencrypted** for telnet, **Legacy crypto**,
**Insecure** (the system's ssh client, see [Legacy crypto](legacy-crypto.md),
which also says which devices it can and cannot reach), **Multi-send**, and
**Not logging**. **Login answered** and **Backed up** go after a few seconds;
hold the pointer on the name to read them again. A narrow pane shortens the
address first and the name last.

At the right end, **Files** opens the host's files in a tab, **Snippets**
shows your snippets to send one here, and the magnifier searches the
terminal. The **Session actions** button ("…") opens the session menu, which
is also the tab's right-click menu; in a narrow pane it holds the buttons
that no longer fit.

## Host keys

The first time you connect to a device over SSH, the app does not know its
host key. A card over the terminal shows the key type and fingerprint, and
which host of your workspace it is: on the way to a device, the first question
can be about its jump host. Check the fingerprint against the device, then
choose:

- **Trust and remember** to keep the key for next time.
- **Trust once** to connect now and ask again next time.
- **Cancel** to stop.

If a device later presents a different key, the card warns you and shows both
fingerprints. **Cancel** has the focus, so pressing Enter by reflex does not
accept it. **Connect once** goes ahead without changing anything;
**Replace the stored key** trusts the new one. Connect only if you know why
the key changed (a replaced device, a new key).

Remembered keys are kept per host and port in a `known_hosts` file in the
app's data folder, in OpenSSH's format. Every jump host on the way is checked
the same way. Entries copied from `~/.ssh/known_hosts` count whether their
names are plain or hashed (`|1|…`, as `ssh-keygen -H` and
`HashKnownHosts yes` write them), so another key under a hashed name is
shown as a change, not as a first connection.

A tab running the system's ssh client (see [Legacy crypto](legacy-crypto.md))
is checked against the same keys: a new key is asked about on the same card,
and a key that differs from the one you trusted is refused, not asked about.

When a device has keys of several types, the app asks it first for the type
already stored for it, as OpenSSH does: a device that gains an Ed25519 key in
an upgrade keeps showing the RSA key you trusted rather than looking changed.

Several copies of the app can remember keys at the same moment: each save
takes a lock file (`known_hosts.lock`) beside the file, so none loses
another's key. If another copy hangs while saving, a save gives up after 30
seconds and the session says it could not get the lock. A host name with
`[` or `]` is not remembered, since OpenSSH writes a host on another port as
`[host]:port`.

### Host certificates

If your devices have OpenSSH host certificates, trust the authority that
signs them instead of each key. Add a line for it to that `known_hosts`
file, as for OpenSSH:

```
@cert-authority *.lab.example.net,10.20.* ssh-ed25519 AAAAC3Nza... lab-ca
```

The patterns say which hosts the authority speaks for (`*` and `?`
wildcards, `!` to leave one out; a host on another port than 22 is matched as
`[host]:port`; a pattern hashed by `ssh-keygen -H` works too). For those hosts the app asks for a host certificate and
connects without the card when the certificate:

- is a host certificate signed by that authority,
- is valid now,
- carries no critical options (OpenSSH refuses a host certificate that has
  one), and
- names the host, as you wrote it in the workspace, among its principals.

A certificate that fails one of these is not accepted. The app then asks
about the key inside it, as on a first connection, and the card says why the
certificate was not taken. Jobs count a host an authority speaks for as
trusted, unless the authority is revoked (see below). Python scripts do not use authorities yet: they get only the
remembered keys, so trust such a host's key once if a script needs it.

### Revoked keys

To refuse a key for good, add a `@revoked` line for it, as for OpenSSH:

```
@revoked * ssh-ed25519 AAAAC3Nza... old-r1-key
```

A host whose key, host certificate key, or certificate authority is revoked
for it is refused with no card, even if the key was trusted before.
Scripts and jobs follow the same rule: a revoked key is never given to a
script as a key to accept, and a job or tunnel for a host whose only key is
revoked says that the key is revoked, not that it is untrusted. A revoked
authority does not vouch for a host in a job's check either.

The `known_hosts` file may start with a byte-order mark (some editors add
one); it is ignored, so the first line counts like any other. The app drops
the mark the next time it saves the file.

## Logins

What happens at connect depends on the host:

- **A host with a credential profile** connects at once with it. Profiles
  live in the Logins view; the host's **Credential profile** setting
  names one. If the profile is not set up on this computer yet, the pane
  asks for it and saves it for next time.
- **A host without one** asks for a username and password at each
  connection. The form says how to keep the login: name a profile in the
  host's **Credential profile** setting.
- **A login with questions** (a one-time code, a push approval) shows each
  question as a card at the bottom of the terminal. Answers that should not
  show are hidden as you type. A card that comes while you type in another pane
  leaves the keyboard there: go to its tab to answer it.
- **A refused password.** If the device refuses the password but also
  offers keyboard-interactive login (a RADIUS or PAM server that sends a
  challenge, or a password that has expired), the app tries that once. The
  password (stored, or the one you typed) answers only one hidden question
  that asks for exactly your password: "Password:", "Enter your password:",
  "`<you>`'s password:", "Password for `<you>`:" or the same word in another
  common language. Any other question goes to a card in the pane, even one
  that has "password" in it: a one-time password, a new or the current
  password, an enable password, another user's or host's password. If that
  login asks only for the password again and refuses it, the connection
  fails as a wrong password, without a card.

  How many attempts a connection you open makes, for an account that locks
  after failures: the app itself sends at most one try of the password method
  and one keyboard-interactive login. A wrong password, stored or typed, is
  therefore seen twice by a device that offers both methods: two failures
  on its count, where it used to be one. A device that offers only one of
  the two sees it once. If you answer a card yourself, that answer is one
  more attempt, of your choosing. So a device that locks an account after
  three failures is locked during your second connection with a wrong
  password (its third failure), where it used to take the third connection.
  The app never reconnects by itself after a refused login.

  Many hosts at once do not multiply that. When you connect to a folder or a
  selection, or to all the tabs of a restored layout, one host is sent a
  stored password first and the others wait, their tabs saying for which
  host. Once it accepts the password, the others log in at the same time. If
  it refuses it, they are not tried: each tab closes with "not tried: r1
  refused the password", so that an account that all of them check on one
  RADIUS or TACACS+ server is not locked. Press Enter in a tab to connect to
  its host by itself: a host you connect to on its own is always tried.
  A telnet or serial tab is connected already when it waits: a line in the
  terminal says for which host, and when the password was refused, that the
  login was not answered. You can type it yourself then. The device has
  accepted the password when it shows a prompt: one its platform's pattern
  matches, or a last line that ends in `>`, `#` or `$`. A menu after the
  login does not say so. A device that says nothing for 30 seconds after the
  password is no longer waited for, unless you are being asked something for
  its login; after two such devices, the others are not tried either. Jobs
  do the same ([A wrong password](jobs.md#a-wrong-password)).
- **A password after a key.** A server that wants both (OpenSSH's
  `AuthenticationMethods publickey,password`) accepts the profile's key or
  agent key first; the pane then asks for the password the same way.
- **Telnet and serial** have no login of their own: the device asks in the
  terminal, and you answer. With the **Answer the login (telnet, serial)**
  setting on (`answer_login: true` in a host or folder file; off unless
  set), the session answers the device's username and password questions
  itself, from the host's credential profile. It is careful about it:
  - it answers only a question that is the whole last line the device shows,
    with nothing after it for a quarter of a second: a banner sentence with
    the word `Password:` in it is not a question. A banner with a line that
    is only `Password:`, after which the device pauses longer than that,
    looks like a question: if it comes before the username question, the
    session stops answering and the login is yours;
  - it answers the username question and the password question once each.
    Asked again (a wrong password), it stops and leaves the login to you;
  - it answers the password only right after the username it answered. A
    console keeps its state between connections: the `Password:` it shows
    when you press Enter may be someone's `enable`, or an `ssh` to another
    device, so a password question first is never answered and stops the
    session answering. A device that asks only a password is logged in by
    you;
  - on a console server with its own login, the username and password go
    to the console server (its questions come first); the device's own
    questions after it are then asked again and left to you;
  - a console left at another device's username question (someone ran
    `telnet` or `ssh` to a third device from it and walked away) cannot be
    told from the device's own: the stored username and password go to
    that device. Log out of a console before you leave it (a snippet job
    or a config backup on a serial console logs out at the end itself, when
    the platform has a logout command: see
    [Jobs](jobs.md#serial-consoles));
  - it stops at the device's first prompt, as soon as you type anything but
    Enter (a paste, a snippet and the multi-send group count as typing),
    when you press Enter at a question it was about to answer, when the
    host's anti-idle text is sent, and 30 seconds or 32 KiB after the
    device's first output;
  - the password is never shown in the terminal nor written to the session
    log, even when the session echoes what you type itself;
  - the questions are the host's platform's (`username_prompt`,
    `password_prompt`, and its prompt pattern), else `Username:`, `login:`
    or `User:` and `Password:`; a platform definition from the workspace
    counts only once you approved it. They are looked for in what the
    terminal shows, so letters outside ASCII count when the host's
    `encoding` is the device's;
  - a stored password does not follow a changed address, port or serial
    port: as for SSH, the pane asks first (see
    [credentials.md](credentials.md)).

  The header then says **Login answered**.

  With **Enter enable mode (telnet, serial)** on as well (`enter_enable:
  true`; off unless set), the session goes on to privileged mode after a
  login it answered, with the profile's enable secret:
  - it needs a platform with both a privilege command and its password
    question (`privilege_command` and `privilege_prompt`; the built-in
    `ios` and `eos` have `enable` and `Password:`; a definition from the
    workspace counts once you approved it), the same ones jobs use, and
    an enable secret in the profile. Without any of these, no `enable` is
    sent at all;
  - it sends the command once, at the device's first prompt after the
    login it answered, and only if that prompt is a user-mode one (ending
    in `>`). A console that was logged in already, or a login that lands
    at a `#` prompt, gets nothing;
  - it answers the password question only as the whole last line, right
    after the command it sent: anything else the device says in between
    (an error, another command's output) stops it, and the question is
    yours. It answers once: a wrong secret is not sent again;
  - anything you type once the password went, even Enter, stops it, and
    the same 30 seconds and 32 KiB limits apply;
  - the enable secret is never shown in the terminal nor written to the
    session log, and with this setting on, a changed address, port or
    serial port asks first even when the profile logs in with a key or
    the agent;
  - the first `>` prompt after the login is taken to be the device's. If
    it belongs to another device (an autocommand that opens a session to
    a second device right after the login, or a console port that hops
    on to one), that device is sent `enable` and the enable secret. Leave
    the setting off for such hosts.

  The header then says **Login and enable answered**.
- **The SSH agent.** If a host's profile logs in through the agent and the
  agent fails, the app says why and offers a password login instead.

A device's login banner (its legal notice, usually) is the first thing in the
terminal, as the device sent it, and is kept in the session log. Past 256 KB of
banner text from one device, the rest is left out, and a line says so.

When a connection fails, a bar under the terminal says what stopped it and
what to check (the address, the port, the username and password, a firewall,
the **Connect timeout** setting). Fix it, then press Enter in the terminal to
reconnect.

## Tabs and split panes

Every session is a tab. Several sessions fit side by side:

- **Split right** and **Split down** (buttons at the right of a pane's tab
  bar, or in its "…" menu when the pane is narrow) cut a pane in two.
- **Rename tab** (double-click its name, or the tab's menu) gives one session
  a name of its own, so that twenty tabs to one host can be told apart; the
  tooltip still shows the host. Enter keeps the name, Escape leaves it, and an
  empty name gives the host's back.
- A tab that is not shown is marked with a dot, and its name goes bold, when it
  printed something you have not seen, and with an amber dot when it rang the
  terminal bell. Showing the tab clears the mark. **Settings → Terminal →
  Bell** chooses what a bell does: nothing, mark the tab (the default), or mark
  it and play a short sound.
- With many tabs, the arrow beside the **+** button lists every tab of the pane
  with its full name and mark; choose one to show it.
- **Close pane** moves its tabs to the pane next to it.
- Drag the divider between two panes to resize them, or focus it and use
  the arrow keys; a double click evens the two. The sizes stay while the
  window is open, whatever tab moves, and a session window has them too.
- Drag a tab by its title to another pane, or along the bar to reorder it.
  Dragged out of the window, a session's tab
  [moves to another one](#a-terminal-in-its-own-window).
- **New connection in this pane** (the + button) opens another session.
- Ctrl+Tab and Ctrl+Shift+Tab (or Ctrl+PageDown and Ctrl+PageUp) switch
  tabs; Ctrl+Shift+PageUp and Ctrl+Shift+PageDown move the tab;
  Ctrl+Shift+W closes it. A middle click on a tab closes it too.

### Bringing the tabs back

The app remembers the tabs and panes it had, and their sizes, for each
workspace. At the next start a card offers them (**Restore layout**, or **Not
now**). The tabs come back **closed**: each shows its host and a **Connect**
button, and nothing connects by itself. **Connect all** connects every host
that is not marked production; a production host is connected only from its
own tab, whose button names it. A setting, **Connect a restored layout's
tabs at once**, connects them as they come back, production hosts excepted.
The app decides this when you connect, from the host as it is then: a host
you marked production since, one that gets it from its folder, or one reached
through a production jump host is left for its own button too.

Only sessions to hosts of the workspace, shells on your computer and the host
editor, snippets, settings and similar tabs are kept; a quick connection
is not (it holds a password you typed). A host
you deleted meanwhile is left out and the app says so. A layout with no tab
never replaces the one the last run left, so closing every tab on purpose
does not stop the next start from offering the old one.

[Session windows](#a-terminal-in-its-own-window) are kept too, each with its
tabs, panes and sizes and where it was on the screen, and the card says how
many there are. They come back with the main window, every tab closed under
the same rules: each window has its own **Connect all**, which
connects that window's hosts and leaves the production ones to their own
buttons. A window comes back maximized if it was, and one that was on a
screen you no longer have opens on a screen you do. A Files tab or a
duplicate of a session in a session window is not kept. A closed tab of a
session window cannot be moved or docked back until you connect it.

To keep a layout for good, press Ctrl+K and choose **Save layout as…**, give it
a name (say "Core routers"), and later choose **Open layout: Core routers**.
A layout saved this way has its session windows too.
Opening one replaces the tabs, so close the open sessions first. A session
window with a session or a Files tab stays open beside those of the layout;
one with nothing but closed tabs goes. It asks before
it closes a host or snippet editor with unsaved changes, a platform or highlight
rule form that is not saved, neighbours you chose and did not add, an import past its file, a job you filled in and
did not start, or a Files tab with unsaved text or a transfer
running or waiting; **Cancel** keeps your tabs as they are. It waits for an import
that is still running. **Delete layout** forgets it.

**Duplicate** in the session menu opens a second session to the same host.
Closing a tab with a live session asks first.

## A terminal in its own window

Choose **Open in new window** in the session menu (or press Ctrl+Shift+N) to
move a live session to a window of its own, with its scrollback and screen
intact. That is handy for a second monitor. **Open in the window of …** adds
it as a tab to a session window that is already open.

You can also drag the session's tab by its title:

- Drop it outside every window of the app, on the desktop or over another
  program, and it gets a window of its own there.
- Drop it on another window, a session window or the main one, and it moves
  there. Dropped on a pane's tabs it takes the place under the pointer;
  dropped on a terminal it goes to the end of that pane's tabs. The tabs it
  would join are outlined while you hold it there.
- Press Escape before you let go, and it stays where it was.

However it moves, the session stays connected, keeps its scrollback and what
it prints on the way, and stays in the multi-send group if it was in it. A
session window whose last tab leaves closes; its only tab dropped outside
every window stays where it is.

A session window has tabs and split panes like the main window. **Dock back**
(Ctrl+Shift+N there) returns the session to a tab of the main window, and
**Dock all back** returns every session of that window.

Closing a session window with live sessions asks what to do with them:
**Dock back** (the default), **Close them**, or **Cancel**.

## Reconnect

When a session ends, its scrollback stays on screen. Press Enter in the
terminal, or choose **Reconnect** in the session menu. The app connects the
host as it is now, so a changed address, port, jump host or credential
profile is picked up. A login you typed for the session is used again. A
grey line under `--- reconnecting ---` tells you when the login is not the
one the session had. A quick connection reconnects as it was made.

### Automatic reconnect

A host with `auto_reconnect: true` (see [the inventory](inventory.md))
reconnects by itself when its session drops. The closed bar counts down the
wait, which grows from 2 s to 60 s over 8 tries; then it gives up. Any key
stops it, and Enter reconnects at once. A session in a window of its own
does the same, and one moved during the wait goes on waiting there.

It tries again only when the connection was lost, or the device (or a jump
host) could not be reached or hung up before the login began. Once a login
has started, the password or key may already have reached the device's
RADIUS or TACACS+ server, which counts each try against the account. So a
refused login, a device that closes or stops answering during the login,
and a jump host lost while a login runs through it are never tried again
by themselves: reconnect by hand once you have checked the login.

If the login comes from a [secret
manager](credentials.md#secrets-kept-in-a-secret-manager), a try asks the
manager only once the device answers, so you are not asked while it is still
down. To find out, the app connects first. Over SSH it closes that
connection before it asks, and connects again for the login. Over telnet it
uses the same connection for the login if the manager answers within 5
seconds; if not, it closes it and connects again once it has the login. A
console server port that takes one connection at a time can turn that second
connection away while it is not free again yet: then reconnect by hand.

The count of tries starts again only after a session has stayed connected
for a minute. A device that accepts the connection and drops it at once
uses up the tries, rather than being reconnected every 2 s for ever.
Reconnecting by hand starts the count again too.

A telnet session through a jump host that goes away closes as a lost
connection, so it reconnects by itself; one the device closes does not.

## Search, copy, paste and font size

- **Search the scrollback**: Ctrl+Shift+F opens a search bar over the
  terminal. It starts at the prompt: Enter goes up to the match before,
  Shift+Enter down again, and Escape closes it. **Aa** matches case and **.\*** reads the text as a
  regular expression.
- **Right-click in the terminal** for **Copy**, **Paste**, **Select all** and
  **Search**. With right-click paste on in Settings it pastes instead, and a
  program that uses the mouse itself gets the click.
- **Select all, clear and save the scrollback**: the session menu (and the
  tab's right-click menu) has **Select all** (Ctrl+Shift+A: the scrollback
  and the screen, to copy with Ctrl+Shift+C), **Clear scrollback**
  (Ctrl+Shift+K: empties what is above the screen; the session log, if the
  session keeps one, is not touched) and **Save scrollback as text...**
  (Ctrl+Shift+X: asks for a file and writes the scrollback and the screen
  as text, a line that wrapped at the window's edge joined back into one
  line, trailing spaces and the empty end of the screen left out). A file
  that cannot be written is said on the terminal. These three keys belong
  to the app: a snippet or shortcut that an older version bound to
  Ctrl+Shift+A, K or X is dropped, so bind it to another key.
- **Hex view**: the session menu (and the tab's right-click menu) has
  **Hex view**, a switch (checked while on) that opens a panel below the
  terminal, which shrinks to make room, with the raw bytes the session
  receives from then on: the offset, 16 bytes in hex and the printable
  ASCII (a dot for any other byte), to debug a device or a terminal that
  sends something odd. Nothing is kept while it is off, and closing it drops
  what it kept. It keeps the last 64 KiB received and shows the newest 512
  lines; older bytes drop off. **Pause** stops capturing and **Resume** goes
  on, **Copy** puts the whole kept dump on the clipboard as text, **Clear**
  forgets the captured bytes, and the menu entry, the close button or
  Escape (with focus in the panel) hides the panel. It is display only: nothing is sent to the device, and
  the terminal and the session log are not changed.
- **Copy**: Ctrl+Shift+C or Ctrl+Insert. Ctrl+C copies only while text is
  selected; otherwise it goes to the device as usual. In **Settings**,
  **Copy text when it is selected** copies as soon as you select.
- **Paste**: Ctrl+V, Ctrl+Shift+V or Shift+Insert. **Paste with a right
  click in the terminal** is a setting.
- **A paste that is not sent says so**: a dim line on the terminal, such as
  "Paste not sent: the session is closed", when the session ended before or
  while the paste was asked about, or when the host's `encoding` cannot hold
  a character of it, naming the characters by their Unicode code. A
  snippet's steps are checked the same way and refuse to run, nothing sent. A
  character you type that the encoding cannot hold (an input method can
  enter one) is still sent as `?`.
  Alt+click does not move the device's cursor.
- **Cisco escape**: Ctrl+Shift+6 (Ctrl-^) and Ctrl+6 both send the byte
  0x1E to the device, on any keyboard layout (the key that prints `^`, or
  the 6 key with Ctrl+Shift). It stops a ping or a traceroute, and with `x`
  suspends a session. It is typed input: it reaches the multi-send group
  and stops a snippet's steps. A key binding you set on Ctrl+Shift+6 wins.
- **Font size**: Ctrl+= and Ctrl+- (or Ctrl+scroll) step the size; Ctrl+0
  resets it. The size, the **Terminal font** and the number of **Scrollback
  lines** are set in Settings and apply to every terminal.
- **Key bindings**: in Settings, **Keys** moves the window's
  shortcuts (search, switch workspace, close tab, multi-send group, open in
  window, side view, Settings, edit host, details): click a field and
  press the new keys; **Reset** restores the default. **Snippet keys** bind a
  key to a snippet, sent to the active session like a click in the Snippets
  view; that key no longer reaches the device. A key needs Ctrl or Alt
  (function keys stand alone). A key answers to the key that prints its
  letter on your layout (on AZERTY the key labelled W for Ctrl+Shift+W, on
  Dvorak the key labelled K for Ctrl+K), and also to the key at that place on
  a QWERTY keyboard. When the two name different actions, the printed letter
  wins; one press never runs two things. Keys the app keeps (copy and paste,
  search, select all, clear and save scrollback, the tab keys, the font size
  keys, the side view keys) cannot be
  bound: Settings says why. A key bound to a snippet sends it once per
  press: holding it sends nothing more. Tooltips and the palette still name
  the default keys, and a separate session window keeps its own.
- **Keymap**: in the same section, the **Keymap** maps any key to what you
  choose: **text** sent to the session (typed, or pasted when it holds a line
  break: see below), a **snippet**, **Break** (as **Send break**, see
  [Break](#break); where there is none the terminal says so), or one of the app's actions (a
  second key for it). Click the key field, press the keys, choose what it
  does and press **Add**. It is yours alone, kept with your other
  settings on this computer; a workspace cannot remap keys. A held key
  sends once.
  - **Which keys.** A key with Ctrl or Alt, or a function key (F1 to F24) on
    its own. Plain letters, digits and Shift alone are never mapped, so a
    mapping cannot take over typing.
  - **Text** is read with escapes: `\r` (Enter), `\n`, `\t`, `\e` (Escape),
    `\a`, `\b`, `\f`, `\v`, `\0`, `\\` (a backslash), `\^` (a caret) and
    `\xNN` (a byte; the bytes together must be UTF-8). `^C` style writes a
    control character (`^V` is 0x16, `^[` Escape, `^?` DEL); a caret before
    anything else is a caret. At most 256 bytes. `show version\r` sends the
    command and its Enter, as a paste. A slip (`\q`) is shown on the entry,
    which is not in force until it is fixed.
  - **Text left on the line is typing.** A text with no line break
    (`show version`, `^C`) goes to the session as keys you pressed, in one
    go: it reaches every member of the multi-send group, stops a paste or a
    snippet's steps in progress (and is then not sent), and is not asked
    about. It stays on the line for you to send. A text that is exactly one
    key's sequence (`\e[15~` is F5, `\r` is Enter) is that key, rewritten
    for the host's terminal type like the key itself.
  - **A line with its Enter is a paste.** A text with a line break and
    anything else, one command and its Enter (`reload\r`) as much as several
    lines (`conf t\rreload\r`), is pasted, like a snippet's text: it goes
    through the same checks as any paste, so a production host asks first,
    the command guard names a line such as `reload`, it reaches the
    multi-send group only as the group's paste (one question, naming the
    members), and a key you type while its lines are going stops it. When it
    stops a snippet's steps, none of it is sent, its Enter included.
    - Every line break of a mapped line is sent as Enter (CR), as a paste's
      are: `\n` and `\r\n` reach the device as CR too.
    - A control character you wrote in the mapping (`^U` before the
      command to clear a half-typed line, `^C`, an Escape) does not ask by
      itself outside production: you wrote it, as you wrote its Enter. On a
      production host it asks as in any paste (some keys run the line, such
      as `^Z` in IOS configuration mode or `^O` in bash). The question still
      comes where it would for the line pasted: on a production host, for
      several lines when you ask for that, and for a command the guard
      knows, which it finds behind `^U`, `^C`, an Escape or a rubbed-out
      character (`^Ureload\r` names `reload`), and on a line with a control
      character even without an Enter (`reload^Z`). Characters you cannot
      see or that reorder text (zero-width, right-to-left) always ask.
      Keypad Enter (`\eOM`) ends a line like `\r`.
    - The line is sent without the bracketed-paste markers, as the key
      would type it, so a command line that turned bracketed paste on
      (bash, vtysh, SR Linux) runs it instead of leaving it on the line.
    - A key you type while a mapped line (or any paste) is still being
      checked waits and goes right after it, so F5 then a quick typed key
      never reaches the device as the key first (F5, x, F5 sends the line,
      x, the line). In the multi-send group it waits for this tab's own
      lines. If the paste is not sent (you cancel it, it is refused or
      stopped), the keys typed behind it are not sent either, and the
      terminal says so. Keys that wait more than a second are said on the
      terminal; Ctrl+C then cancels the paste they wait for (what of it is
      not sent yet), as a key does while a paste's bar shows. In the
      multi-send group Ctrl+C only drops the waiting keys.
  - **A snippet** goes the way the snippet key does (a snippet with steps runs
    its steps, with their checks).
  - **Where it works.** In a connected terminal. A key pressed in a text field
    (the command bar, a dialog) stays that field's. With no connected session
    the key does what it did before.
  - **Clashes.** Your keymap wins over the app's default keys: mapping Ctrl+K
    takes it from the palette, whose action is then left without a key (the
    key fields show it). A key you set for a shortcut or a snippet key, and the
    keys the app keeps, stay theirs: the mapping is kept, marked **Not in
    force** with the reason, and works once the clash is gone. Nothing you
    entered is dropped.
- **Send the next key as it is**: Ctrl+Shift+Q (movable in Settings, **Keys**
  like the other shortcuts, or give it a mapping) makes the next key go to the
  session as the terminal sends it: Ctrl+V is then 0x16 (`^V`), not a paste,
  and Ctrl+C is 0x03 even with text selected. The terminal says "The next key
  is sent as it is" while it waits. Modifier keys alone (Ctrl, Shift, Alt) do
  not count. It ends with that key, or without sending anything when you
  press Ctrl+Shift+Q again, click, switch tab or window, open a dialog or the
  session closes. Escape does not cancel it, because Escape may be the key
  you want to send.
- **Theme**: a theme colours the whole window, terminals included.
  **Light or dark** in Settings says when the app is dark or light: as the
  system is (the default), or always one of the two. **Theme when dark** and
  **Theme when light** say which theme that is. Dark: Graphite, Dusk (mid grey,
  for a bright room), Ember (warm, with little blue), High contrast, Nord,
  Gruvbox Dark, Dracula and Solarized Dark. Light: Daylight, Fog (light
  grey, for eyes that tire of white) and Solarized Light. Which one is
  easier on the eyes depends on you and on the light in the room.
- **Terminal colours**: the terminal has the theme's colours unless you
  choose Solarized Dark or Light, Dracula, Nord or Gruvbox Dark for it alone.
  **Own colours** sets the background, text, cursor, selection and any of
  the 16 palette colours over those; **Reset** puts one back. Highlight
  rules that name a palette colour (such as `bright-cyan`) follow the
  terminal's colours; rules with a `#rrggbb` colour keep it.
- **Line height** puts more room between the terminal's lines, up to 160 %:
  easier to follow, with fewer lines on the screen. **Cursor** turns its
  blinking off.

![The theme cards in Settings, beside a local shell](../images/preferences.png)

## Paste safety

A paste with a line break in it is what makes a device run something, so it
waits for you. A card over that terminal shows the text and the number of
lines; **Paste** sends it and **Cancel** drops it. A line with no line break
is put in at once: it runs nothing until you press Enter.

- A paste of more than one line asks. Turn that off with **Ask before
  pasting more than one line** in Settings.
- A single line that ends with its line break (`reload` and its Enter) is
  sent at once by default. Turn on **Ask before pasting a line that ends with
  a line break** in Settings to be asked about it too.
- A production host ignores both settings: any line break, a trailing one
  included, asks.
- Control characters always ask, on any host: an escape sequence, a
  backspace, a carriage return on its own (it hides the start of a line on
  the card, and the device takes it as Enter), and characters you cannot see
  or that reorder text on screen (zero-width ones, the byte order mark, the
  right-to-left controls). The card shows them as marks, `^[` for escape,
  `^H` for backspace, `^M` and a line break for a carriage return,
  `\u{202e}` for the others, and says the paste holds them. Above the
  text it names the first three lines that hold them, each with its
  characters (`Line 390: ^[ (U+001B)`), and how many more lines do, so a
  long paste cannot hide them below what the card shows: only the text
  scrolls, never the line count, these warnings or the buttons. In a paste
  to several sessions where a snippet is filled differently for some, a
  line of such a session's own text says whose it is (`Line 2 of the text
  for r3`), counted in that text. Text copied
  from a web page can hide a command this way. The
  bracketed-paste end marker (`ESC [ 201 ~`) is never sent: it would end the
  terminal's paste early, so the paste is cleaned of it and the card says so.

A host marked **Production** in its **Environment** setting changes these
things:

- its tab and header are red, with a solid red line at the left of the tab
  and the terminal (staging's is dashed, lab's dotted);
- with several panes open, the production pane that has the keys has a red
  frame all round, tab included. One pane alone gets it while a paste or a
  snippet asks before it goes to production; **Red frame** in Settings
  keeps it on. The frame is drawn over the pane: the terminal keeps its size.
  Once the session is closed, line and frame turn grey;
- a paste with a line break, a single line with its Enter too, always asks,
  and the card says it is a production device. **Cancel** has the focus;
- joining it to [multi-send](multi-send.md) asks first.

Lines go out one at a time. For a device that drops fast input, set the
host's **Paste line delay (ms)**; the card shows it. Snippets are sent the
same way, so they get the same question (see [Snippets](snippets.md)).

A paste of more than one line shows a bar under its terminal while it goes
out, whatever the line delay: it names the paste (its first line), counts
the lines sent ("2 of 5 lines sent") and has **Stop**. Each line is sent
once the one before it was handed to the connection (the SSH channel,
the network socket or the serial port driver), so the bar stays as long
as lines wait for room there. Typing a key in the terminal (Ctrl+C too)
stops it, and that key is not sent; so does a key typed in another member of
its [multi-send group](multi-send.md#type-once), and disconnecting or closing
the tab. The dim line "Paste stopped: 2 of 5 lines were sent." says how far
it got. "Sent" means handed to the connection, not run by the device:
what the connection or the device has already buffered still runs, and
lines already sent cannot be taken back (see [Limits](#limits)). If the
app refuses a line itself (the session holds too much input, say), the
paste ends there with "Paste ended: line 3 was refused (...)", and the bar
says so until you dismiss it.

For a device that is still working on a line when the next arrives, set the
host's (or folder's) **Paste waits for the prompt (s)**, or `paste_wait_prompt`
in its file. After each line the paste waits until the device shows its
prompt again (the platform's prompt, else a word ending in `>`, `#`, `$` or
`%` that is no progress figure such as `50%` or bar of `#`, quiet for a
moment), and the bar says "waiting for the prompt". The
line delay is the least wait. If the prompt does not come within the number
of seconds, the paste stops and the bar says after which line. 0 (the
default) does not wait for the prompt. When a console's log message hides the
prompt, the app presses Enter once, after 3 quiet seconds, to see it again, as
a job does (see [Jobs](jobs.md#log-messages-on-a-console)); a wait of 3
seconds or less ends before that. It does so only in that terminal, and only
when the prompt came after the device showed the pasted line and nothing but
log messages came after the first line behind it: a device that does not echo,
or that a script sent a line meanwhile, gets no Enter. A line that leaves the device
without a prompt (banner `motd` text, a `[confirm]` or `[yes/no]` question,
`load merge terminal`, a heredoc) times out and stops the paste: a known
limit, so leave the setting at 0 for such text. A paste to the
[multi-send](multi-send.md) group keeps only the line delay; its Stop, or a
key typed in any member's terminal (also one that has all its lines), stops
every member's paste, also members shown in another window.

Text of more than one line that the system enters for you (an input method,
dictation, clipboard history, a tool that types) is a paste too, with the
same question. Behind the window, the app's core checks every pasted line
against the paste it planned and that you said yes to: a pasted line it did
not plan, one sent before your yes, one for another session, or one after
the session reconnected or its host was marked production, never reaches
the device, and the terminal says it was not sent. This guards against a
fault in the window. It is not a guard against a program that has taken
over the window: the window is what shows the question and passes on your
yes, and a paste typed into it a line at a time looks like typing.

### Commands that take a device down

A paste, a snippet, a snippet's steps or a line from the command window
that runs a command able to take a device down asks first, and the card
names the line and the command it matched. Above the list of lines, which
scrolls when it is long, it names every command matched. **Cancel** has the focus. It is
the same card as the paste's own question, never a second one.

- On a production host it always asks.
- Elsewhere **Ask before a line that can take a device down, such as
  reload** in Settings decides. It is on by default, because most hosts
  are not marked with an environment (an import marks none), and the card
  comes up only for these few commands.

What is guarded on every host, with a platform or without: `reload`,
`write erase`, `erase startup-config`, `erase nvram:`, `request system
reboot`, `halt`, `power-off` and `zeroize`, `format`, and on a Linux shell
`reboot`, `poweroff`, `halt`, `shutdown` with any argument, `systemctl
reboot`, `poweroff` and `halt` (also as `systemctl isolate` or `start` of
`reboot.target`, `poweroff.target` or `halt.target`), `init 0`/`6` and
`telinit 0`/`6` (by any path, as `/sbin/reboot`, or as `\reboot`), and
removing the BGP process, `no router bgp` with its AS number or without.
Each built-in platform adds its own: on IOS `erase` with anything after
it (`erase flash:`, `erase /all nvram:`), `format`, `configure replace`,
`factory-reset`, `install activate` and clearing every BGP session; on NX-OS `init system`, `install all`, `format`, `no feature bgp`; on EOS `zerotouch
cancel` and `zerotouch disable` (both reload the switch); on IOS, NX-OS and
EOS `switchport trunk allowed vlan` with a number or `none` after it; on Junos `request vmhost reboot`, `load factory-default`, `restart
routing`; on SR Linux `tools platform chassis reboot`. A host whose
platform is not a built-in one (no platform, or one your workspace
defines) also gets every built-in platform's `erase`, `format`, `reload`
and `write` commands, such as `erase /all nvram:` and `erase flash:`,
since those take a device down whatever it is. A workspace adds
more for a platform with `guarded_commands` in its platform definitions
(see [Inventory](inventory.md#platforms)); it cannot remove the app's.

`switchport trunk allowed vlan 10` does not add VLAN 10 to a trunk: it
replaces the whole list with it, and every other VLAN stops at once. The
card says so. With `add`, `remove`, `except` or `all` the line asks nothing.
A saved configuration holds this line for every trunk, so pasting one back
asks too. It is caught from `sw tr al vl 10`; a shorter form that a device
may take is not.

A host's anti-idle text (`anti_idle_send`) that runs one of these commands
is never typed, and never asked about: the session sends only a keepalive
the device does not show. The text is typed again at every interval, so it
is read as it joins up: `"load\rre"` leaves `re` on the line, and the next
time completes `reload`. Never typed either is a text with a key that
brings back earlier text, as what it runs cannot be read from it: the up
and down arrows, `^P`, `^N` and `^R` (the history), `^Y` and `^_` (what was
cut or undone), and a shell's Escape with `p`, `n`, `<`, `.` or `_`.

A text with any other control key is not typed either when one of these
commands could be made of its letters, as devices differ in what a key does:

- With a key that may take letters away (backspace, `^?`, `^D`, `^K`, `^T`,
  `^U`, `^W`, `^X`, or Escape, which begins the arrows and Delete), or a
  control key and a tab, it is enough that the text has all the letters of
  the shortest form, in any order.
- With another key (`^A`, `^E`, `^V`, `^]`), the parts of the text between
  the keys must make the command: `load`, `^A` and `re` run `reload`, and so
  do `re`, `^]` and `xload` where `^]` takes the `x`.
- A backspace right after the character it rubs out, and `^U` with no other
  control key, are read as they work. Not so a backspace after a character
  that a console server or a key may have taken (`~b` and a backspace): it
  rubs out another one, so it counts as a key that takes letters away.

Nor can the escape of a console server hide a command: `~breload` is
`reload` once the server took `~b`. The text is read without up to five
characters after a `~` or another mark that begins a line, and up to three
after a control key. What console servers take for a break (`~b`, `~break`,
`^A` or `^Z` and `b`, `^E` and `cl0`, `^]` and `send brk`) makes none of
these commands. An escape that is a letter is not known for one.

Nor is a text typed with a character the host's `encoding` cannot hold: it
would reach the device as `?`, the help key. Any other anti-idle text is typed
only once you approve it on this computer (see [Inventory](inventory.md)).

Short forms count down to the shortest the app knows. On every host:
`rel`, `wr e`, `era start`, `req sys reb`, `form`. Each platform's own
are shorter where its parser takes them: as the lab's devices took them
for EOS, FRR and Junos, and as the vendor's documentation describes
abbreviations for IOS and NX-OS. On IOS `er st`, `er nv`, `fo flash:`,
`fa`; on Junos `req sy r`, `req sy h`, `req sy po`, `req sy z`, `l f`,
`res ro`; on EOS `z c`, `conf r`, `cle bg *`, `no router bg`; on FRR
`c ip b *`, `cl b *`, `no router bg`. SR Linux takes no abbreviations. On a
host with no platform (or one your workspace defines), `format` counts
from `form`, so that a shell's `for` loop is not asked about. So does a command run from another mode or
another command: `do reload` (IOS configuration mode), `run request system
reboot` (Junos), `sudo reboot` (with its options, as `sudo -u root
reboot`), `env`, `exec`, `nohup`, `command` and `bash` before it, options of
`systemctl` (`systemctl --force poweroff`), and a command after `;`, `&&` or
`|` on the same line. Where an option of `sudo`, `env` or `bash` may or may
not take the word after it, the guard asks if either way runs a guarded
command. Left alone, though they begin the same: `reload
cancel`, a soft BGP reset (`clear ip bgp * soft in`, the word `soft` in
full, not a VRF named soft) and `format` as an output filter (`show run |
format ...`); a command your workspace adds is matched as written, even
then.

The guard checks only lines that a paste, a snippet, the command window or
a script job you let drive the session
([Drive a session open in the app](../../python/README.md#drive-a-session-open-in-the-app))
sends, each line whole. A line with control characters in it is read the
ways the device may take them: as it is, each one as a blank, `^U` or
`^C` clearing what came before, backspace or `^?` rubbing out a
character, `^W` a word, each one dropped, and each one ending the line, so
that `x`, `^O`, `reload`, `^O` and `y` is asked about too. In a very long
line (hundreds of kilobytes, as when a binary file is pasted by mistake)
only the first 256 bytes after each are read so. Such a line is checked even
without an Enter at its end, since some control keys run the line. A line
with a `?` in it is also read without it, on every host: Cisco IOS shows
help at a `?` and keeps it out of the line, so `reload?` or `rel?oad` and
Enter run `reload`. A line that begins with a `?` is also read without the
key after it, which ends the long list of commands the device then shows
(`?qreload`). A line with tabs in it is also read without them, on every
host: after an ambiguous start of a word a tab leaves the line as it was,
so `re`, a tab, `load` and Enter run `reload`. A tab after `reload cancel`
or a soft BGP reset counts as a blank. A pasted table asks nothing for its
tabs, unless the first cells of a row join up into one of these commands
(`RE`, a tab, `Load`). In a Linux shell a tab completes a word that begins
one command only, so `rebo`, a tab and Enter run `reboot`: a command that
has no short forms (`reboot`, `poweroff`, `halt`, `systemctl reboot`, or one
your workspace writes in full) also counts from its first three letters when
a tab ends the command, and with its last one or two letters left out when
more follows the tab (`rebo`, a tab, `-f`). It does not see:

- what you type: keys are yours, and only a paste is checked;
- a line pasted with no line break: it runs nothing until you press
  Enter, and pressing Enter is typing;
- a command split over two pastes, or over two lines;
- what already stands at the prompt before the paste, typed by you or left
  there by a script that sent it without Enter;
- a line edited with keys that move the cursor (`^A`, an Escape and a
  letter) and then text typed in the middle;
- text brought back by a key or by a shell's history: after a line `re`,
  `^P` or the up arrow and then `load` runs `reload`, and so does `!!load`
  in bash. A paste with such a key asks because of its control characters,
  but the card does not name the command. The text of a key you mapped does
  not ask for them outside production;
- any other key taken by a `--More--`, where the device stops when the help
  of a `?` is longer than the screen: `write ?qerase` can run `write erase`,
  and `qreload` on the line after a `?` can run `reload`;
- a line in which one tab separates words and another does nothing inside a
  word (`configure`, a tab, `re`, a tab, `place`): its tabs are read all as
  blanks, or all as nothing;
- a tab that completes a shorter start than that with more after it (`pow`,
  a tab, `-f`), or that completes a word before the command (`sud`, a tab,
  `reboot`);
- a shell's wildcards: `/sbin/re?oot`, `/sbin/reb*` and `/sbin/re[b]oot` all
  run `/sbin/reboot`;
- a form shorter than the app's: each platform's shortest forms were
  checked on one release (cEOS 4.36.0.1F, FRR 10.2.1, cJunos Evolved
  25.4R1.13, SR Linux 24.10.1) or, for IOS and NX-OS, come from the
  vendor's documentation, so another release or model may take a
  shorter one; and a host with no platform gets the longer forms of every
  host for all but `erase`, `reload` and `write` (`req sys reb`, not
  `req sy reb`; `form`, not `fo`), so a device may accept a shorter one;
- aliases, macros and scripts on the device;
- a command quoted or escaped inside the word (`'reboot'`, `"reboot"`,
  `r\eboot`, `bash -c "reboot"`);
- a configuration change that cuts the device off (an access list,
  `shutdown` on the management interface).

## Session logs

Every session is saved as a plain text file on your computer, outside the
workspace so it can never end up in a shared repository, unless **Logging**
is off for its host: whoever writes the workspace can turn it off, and your
organisation can [require it](policy.md#session-logs). A host's logs go
under the log folder in
`workspaces/<workspace folder>-<short id>/<folders>/<host>/`, one file per
connection, named after its start time (`2026-11-23_09-15-02.log`) unless you
chose another name (below). Quick connections go to
`quick connect/<address or port>/`. **Session logs**, in the "…" menu of a host's
details, opens its folder. The system's own `ssh` tab
(**Insecure**, see [Legacy crypto](legacy-crypto.md)) is logged the same way
when the host's logging is on, as a connection to its host: in the host's
folder, named by the same template, with the same timestamps and notes of
confirmed pastes and snippet steps. It holds what its terminal shows, never
the password you type at the client's own prompt (the client does not echo
it).

### Where the logs go and what the files are called

Both are in **Settings → Session logs**, and are per computer.

- **Log folder.** A full path, such as `D:\logs` or `/srv/logs`. Empty: the
  app's own folder (`logs` in its local data folder). Logs are kept below it,
  in a folder per workspace. It may be a link to another place, but no folder
  below it may: behind one nothing is logged, moved or deleted, and the
  session says **Not logging**.
- A workspace can **suggest** a log folder with a `log_folder` line in its
  `_workspace.yaml` (a full path on this computer: a network share such as
  `\\server\logs` is refused, as merely looking at it would send your
  Windows login to that server; set a share as your own folder in
  Settings instead). Logs can hold secrets, so a folder a
  workspace chose is not used until you say yes: Settings shows the
  suggestion with **Use this folder**, and your yes is for that workspace and
  that exact path (a changed path asks again). Your own folder always wins.
- Your **organisation** can decide the folder with a [policy](policy.md#session-logs).
  Settings then shows it locked, and your logs are in a folder of your own
  in it, named after your account. It comes before your own folder and a
  workspace's. Logs you have already stay where they are.
- **File name.** A template of text and fields in braces, with `.log` added.
  The fields are `{host}`, `{address}` (without the port), `{protocol}`,
  `{user}` (the device login), `{ticket}`, `{date}` (`2026-11-28`), `{time}`
  (`09-15-02`), and `{year}`, `{month}`, `{day}`, `{hour}`, `{minute}`,
  `{second}`, in the local time the connection started. The default is
  `{date}_{time}`; `{ticket}_{host}_{date}` gives `CHG12345_r1_2026-11-28.log`.
  A template that does not make sense is refused with the reason.
- **The ticket.** If the name has `{ticket}`, the pane asks for it as the
  session opens (a change or incident number, say); **No ticket** or Escape goes
  on with it empty, and the name is tidied (`_r1` becomes `r1`). A
  reconnection keeps the ticket; a duplicate tab does too. Jobs, backups and
  file connections do not write session logs, so they never ask.
- Whatever a field holds is made safe as a file name: `/`, `\`, `:`, control
  characters and the other characters Windows refuses become `_`, a name cannot
  start with a dot or be a Windows device name (`CON`, `NUL`), and long values
  are cut. A host called `..\..\x` or a ticket `../../x` names a file in the
  host's folder and nothing else. Two connections that would get the same name
  get `_2`, `_3`, never overwrite one another.

Two workspaces whose folders have the same name (two folders called
`network`) are kept apart by the workspace's id, the one in its
`_workspace.yaml`: `network-3f2b8c4e` and `network-9a1e7c20`. The first time a
workspace is opened after this change, the logs it wrote before, in
`workspaces/<workspace folder name>/`, move to its new folder. If another
workspace this computer knows has a folder with the same name, whose they are
cannot be told from the files, so they stay where they are and are not
moved to the wrong one: move them by hand into the folder of the workspace they
belong to. Renaming a host still takes its logs along.

The log has the text the terminal showed, line by line, without control
sequences. A line longer than the window is wide is one line in the log, so a
long command is there as you sent it. A password you type is not echoed by the
device, so it is not in the log; anything a device does print is, including
configurations with secrets. [Trust](../trust.md) lists where every file is
kept.

Each log starts with a few `#` lines that say what it is: the host's name and
id, its address and port, the protocol, the jump hosts, the user name on the
device, your operating system user and the computer's name, the app and its
version, and the start time with its zone. The user is the account the app
runs as, asked of the system (`DOMAIN\user` on Windows) as the app starts;
only if the system does not say, or has not answered yet, is it taken from
the environment (`USERNAME`, `USER`), and the line then says `(from the
environment: the system did not say)`. A system ssh tab's log says
`Protocol: system ssh` and has a `Client:` line naming the system's ssh client
and saying it is insecure. It ends with the end time and why
the session ended: closed by you (or when the app quit), closed by the device, or lost. Never a
password or a key. A reconnection starts a new file with its own header.

A session opens and works without waiting for its log: if the disk or share
takes long to create the file, the output is kept and written once the file is
there, unless the session closes first (it waits 3 seconds for its log). If the
disk or share is too slow to keep up, the file cannot be created, a write
fails, or less than 64 MB of the disk is free, the log gives up: the session
goes on, says **Not logging**, and the rest of it is not logged. The log, if there is one, then has no footer; instead
its last line says so, as soon as the disk answers again: `§ --- the log gave
up at <time>: <why>; <n> bytes of output waiting to be written were dropped,
and nothing after them is in this log ---`. A log the disk had not finished
writing when the session closed (it waits 3 seconds) is also listed under
**Today** in the Jobs view, with its file (or its folder, if the file was not
created yet), as a session log not closed; if the disk never answers, or only
after you quit the app (which does not wait for it again), that file just stops.
Turn the header and footer off for a host or a folder with the
**Log header and footer** setting (`log_header`).

Where your organisation [requires session logs](policy.md#session-logs), it is
stricter: a session starts only if its log can be written. If the log folder
cannot be, nothing is sent to the device and the tab says why. What you type
before the log's file is there waits for it, and the session ends if there is
no file after 10 seconds. A log that stops later does not end the session.

A session that runs for days does not make one huge file. A log starts a new
file at midnight (**Log: new file at midnight**, `log_rotate_daily`, on by
default; the day is the one of the log's time zone) and when a file reaches a
size (**Log: new file at size**, `log_max_size`, 100 MiB unless set, 0 for no
limit), never in the middle of a line. The first file is named as the log file
name template says; the next ones get `_part002`, `_part003` and so on before
`.log`, so they sort in order, and the date and time in the name are those of
the moment the new file started. Each file ends with why it ended and the
name of the next, and each next file starts with its own header (`# Part: 2`).

**Keep logs (days)** (`log_keep_days`) is off unless set. When a log starts,
and each time it starts a new file, files in the host's log folder that were
last written more than that many days ago are deleted. Only files the log
naming can have produced are touched (the template's name with a part or
number after it, or the default `YYYY-MM-DD_HH-MM-SS`, ending in `.log` or
`.raw`); anything else in the folder, a folder, or a file somewhere else is
left alone. Mind that a template that is only `{host}` can make any
`something.log`.

A number of days set in the workspace (by you or by whoever changes its files)
deletes nothing until you allow it on this computer: the host's settings ask
under **Keep logs (days)**, with how many log files it would delete now, and
**Allow for this host** approves that value (or a larger one) for that host
only. Every other host asks for itself.

**Raw log** (`log_raw`, off unless set) also writes everything the device
sent, byte for byte, control sequences included, to a file with the same name
and the extension `.raw` beside the text log. For a host whose encoding is not
UTF-8 it keeps the device's own bytes, not the text converted for the screen.
It has no header or footer, starts a new file together with the text log and
is deleted with it. It holds everything the device shows or echoes back, so a
password a device echoes is in it, unmasked and unfiltered: treat it like the
text log, with more care. If a log file cannot be
written, the session goes on and says "Not logging", as for any log.

When snippet steps run in a session, or you confirm a paste (to one session
or to several), the log gets a line of its own saying so, for example
`§ --- snippet Upgrade, steps 1 to 7, started ---` and `§ --- paste of 12
lines confirmed ---`, so you can tell what you sent from what the device
showed. The text sent is not repeated there. Every line the app writes into
the middle of a log starts with `§`; a line of the device's that starts with
`§` gets a space in front in the text log (the raw log keeps it as sent), so
a device cannot print a line that passes for one of these. The header and
the footer are the first and the last lines of the file. Turn these lines off for a host or a folder
with the **Log what the app did** setting (`log_actions`, on by default).
Job runs say who ran them in their own `run.yaml`: the operating system
user, the computer, the app version, each host's start and end, and a digest
of the lines it was sent.

What these records are: attribution, not evidence. They say which account
on which computer the app ran as when it did something, so that operators
sharing a workspace can tell their work apart. They are plain files in your
own folders (`run.yaml`, the `.activity` day files, the logs), which you and
any script job you run can change or delete, so they do not prove to anyone
else what happened. The record below shows whether a log or a kept job run was
changed since it was written, and has the steps, the pastes and the approvals
too, within the limits it describes.

**Log timestamps** puts the time before each line; **Log time zone**
(`log_time_zone`) chooses how: **Local time** (as before),
**Local time with its offset** (`+02:00`) or **UTC** (`Z`).

A session in a tab you are not looking at goes on as if it were shown: its
output is read and logged as it arrives, for as long as it runs, so a long
`show tech`, a debug or `terminal monitor` left in another tab is all in the
log, and its keepalives and port forwards carry on. When you show the tab,
the terminal has the last of the output, as much as its scrollback holds
(**Settings → Scrollback lines**); the rest is in the log.

Logging is on by default. Turn it off for a host, or for a folder of hosts, with the
**Logging** setting. If a log cannot be written, the session carries on and
its header shows **Not logging**.

### Checking that the logs were not changed

The app keeps a record of the logs it writes, in the folder `integrity` of
the log folder: a file per day (`2026-12-22.jsonl`), one line for each log
started, finished (its size and the SHA-256 of what was written), moved with
its host, or deleted by **Keep logs (days)**. Each line holds the hash of the
line before it, and the first line of a day that of the last line of the day
before: a chain. A record that begins in a folder with logs in it (from before
this version) first names those. The same record tells of the job runs, of
what else was sent to devices and of the versions in the config history
([below](#job-runs-pastes-and-approvals-in-the-record)).

**Settings → Session logs → Check the logs** compares every log in the log
folder, and every job run and every version in the config history kept on this
computer, with the record. So does
[`enodix-cli logs check`](cli.md#check-the-session-logs), on any folder,
which can be a copy or one that is read only. They name:

- each log, each file of a job run and each version in the config history that
  is **missing** or **changed** (a byte is enough), and each log that was **added** (a
  file the app has no record of, a note you saved there included). Only
  `workspaces` and `quick connect` are looked through, the two folders logs
  go to: anything else in the log folder is not mentioned;
- how many logs **Keep logs (days)** deleted, as the record says. Each counts,
  also when a later log has its name;
- each place where the **record** itself does not hold together: a line
  changed, removed or put in, a day's file missing;
- the logs they cannot vouch for: those **never finished** (still open, or the
  app crashed or was ended before it could close them), and those from
  **before the record began**, of which it has only the names. A file's date
  counts for nothing, as anyone can set it: one the record does not name is
  **added**, however old it says it is.

What it proves, and what it does not:

- The record is not signed, and nothing in it is secret. Whoever can write
  the log folder can change a log and write a new record that fits it, and
  the check then finds nothing. By itself it shows accidents, and changes by
  someone who left the record alone.
- The check prints the hash of the record's last line. Keep it where someone
  who can write the log folder cannot change it (a ticket, a mail, a
  colleague's notebook, or the copies below), and give it to a later check
  (`enodix-cli logs check --expect <hash>`). If the record still has that
  line and the check passes, no log finished before that line was changed
  since, and none was taken away but those the check names as deleted.
- The lines after the one you kept can be the app's, or those of anyone who
  can write the folder. So with `--expect` the check names each log that was
  there by then and that those lines say something of. It is **deleted** (by
  **Keep logs (days)**, with its date and the hash of what it held), **moved**
  (its host was renamed: the name it had and the one it has), or **finished**
  (it was open by then, or from before the record began, so the kept line does
  not vouch for what it holds). Look at that list: someone who removes or
  renames a log can add such a line for it, and only you know whether a host
  was renamed. A log that was gone by then and is there by those lines is named
  as **restored**: the app never does that. Those are all that such lines can
  explain. One line
  explains the deletion of one log, never of a folder with what is in it, and
  any other log that is not there as it was makes the check fail. So does a
  line the app never writes, such as one that moves a log to the name it
  has, or that moves more logs, or to longer names, than the check follows.
  Logs **started** since are counted, and `--json` names them:
  the hash does not cover them, and one can be a file somebody put there with
  the lines for it. Lines cut off the end after the kept one are not noticed.
- It says nothing about what happened before a log was finished, about who
  changed a log, or that the device really said what the log holds.

Details:

- Several sessions, several copies of the app, and several computers logging
  to one share write the same record, one at a time, under a lock on
  `integrity/.lock`. The share must support file locks; if it does not, the
  logs are written and the record is not, and **Today** in the Jobs view says
  so.
- The record never holds a session or its log up. If its folder cannot be
  written for a while, the entries wait in memory (up to 20,000, after which
  the record says how many it lost), it is tried again at least every minute,
  and **Today** says so once. Entries still waiting when the app closes, or
  is ended, are lost: the check then tells those logs as never finished or as
  added, and one that was renamed or deleted by then as missing.
- As the app closes it finishes the logs of the sessions still open, for at
  most 3 seconds.
- A line a crash cut short is removed when the next one is written, and the
  record says so; the check does not take it for a change.
- If the computer's clock is set back, the record goes on in its newest day's
  file: a finished day is never written again.
- A file name that is not valid text (Linux allows any bytes in one) is shown
  with those bytes as `\xNN`.
- The app never deletes the record's files. They take about 600 bytes per
  log, and as much per host of a job run. If you delete old ones, the check
  says that the day before the first one left is missing.
- Move or rename logs only in the app (renaming the host): moved by hand, they
  are told as missing in one place and added in the other. Each log has an id
  in the record: if another copy of the app renames a host while a session of
  this one is logged there, the check still finds the log where it went.
- The record names a log as the disk does. Where the system ignores the case
  of letters (Windows does), a folder keeps the spelling it was made with, so
  the logs of a host typed as `SW1` can be in `sw1`, and the check ignores the
  case too. Elsewhere `SW1` and `sw1` are two hosts with two folders. Check a
  log folder on a system that treats names as the one that wrote it does.
- Each line of the record says when the thing happened, which can be a while
  before it was written. The check goes through them in that order; the first
  lines say when it was looked which logs were there. Where the times cannot
  be right (the clock was set back, also to before the record began), it takes
  the lines before that and those after it by themselves, or goes by the order
  of the lines. That does not always help: computers that log to one share should agree on the
  time. If they do not, or the clock is set back, and a name is used again
  soon after its log was renamed or deleted, the check can take one log for
  the other and tell it as missing or changed. The times are in milliseconds:
  two copies of the app that rename and delete one log in the very same one
  can have the same effect.
- The config backups' git store, if you use it, is not checked here. It has
  git's own chain of hashes.

### Job runs, pastes and approvals in the record

What is sent to devices outside a session's log is in the same record, from the
app and from `enodix-cli run` and `backup`. Each line says which account on
which computer did it, and with which version of the app:

- A **job run** (a config backup is one). A line says that it started: what ran
  on what, the digest of what is sent to which hosts (the one
  `enodix-cli run --plan` prints), the hosts, and the schedule if it had one. A
  line for each host says how it ended (done, failed, not tried or cancelled)
  and has the hash of its output file, and, if the app logged in there, the
  digest of the lines for that host. A line says that the run ended, with the
  hash of its description (`run.yaml`). One more says that it was deleted, by
  you or by [its age](jobs.md#deleting-old-runs). For a script job the hash of
  the script file is there too, and for a file sent to hosts that of the file,
  unless the job was cancelled before any host had it whole.
- A **scheduled run that did not run**.
- A **version in the config history** that was kept, with its size and SHA-256,
  that was deleted because the host keeps
  [only so many](config-backups.md#keep-fewer-versions), or that went to another folder as its host
  was renamed or moved ([below](#the-config-history-in-the-record)).
- A snippet's **steps** started in a session, a **paste** you confirmed, and a
  **script** you let into sessions and the lines it sent there: to which
  sessions, how many lines, and a digest of the lines of a paste or a script
  that only this computer can compare.
- An **approval** kept on this computer that was given or
  [taken back](#taking-an-approval-back), and what it covers. A yes for one
  session only (`once`) is there if it forwards the SSH agent or opens a port
  forward, and for a config backup on login whose answer could not be kept.
- The **config backup made as you log in**
  ([back up on login](config-backups.md#back-up-on-login)): of which host, how
  it ended, and, if the app could begin on the device, the digest of the lines
  for that host.
- What the **Files tab** changed on a device: a file sent or saved in the
  editor, a file or folder deleted or renamed, a folder made, permissions set.
  It is one line for each, also for those of a folder or of **Synchronise**: the
  host, the path and how it ended. Of a file sent or saved through a link the
  path is that of the file the link leads to, or the link's own if the device
  does not say where it leads. A file sent has its size and SHA-256, one
  saved in the editor only its size, as a short text can be guessed from its
  hash. The line is written when the change ended, where the logs of the
  workspace go that the tab was opened in, also if you opened another one
  meanwhile. What the device refused is
  not there, nor what stopped before anything was sent. A change that was cut
  off, or that the device never answered for, is there as failed or cancelled:
  it may have been made. So is a file that the device refused over SCP, or once
  its bytes had begun to go: the app cannot tell what is left of it.

No line holds output, a line that was sent, what is in a file, or a secret. Why a
host failed is left to `run.yaml`, as it can quote what the device said, and an
approval's line leaves out a proxy command's arguments and a text the app types,
its hash too.

No setting of a host turns these lines off. **Logging** and **Log what the app
did** are about the session logs, and others who write the workspace can change
them. Without a log folder that can be written a job runs all the same, unless
your organisation [requires session logs](policy.md#session-logs): then it sends
nothing until the line that says it started is written.

The check reads the job runs where this computer keeps them and names what is
wrong as `jobs/<workspace id>/<run>`:

- **missing**: a run, or a file of it, that is not there and that the record
  does not say the app deleted. **changed**: an output file or `run.yaml` that
  is not what was written.
- A run the app **deleted** is listed, and is nothing wrong. But its age is what
  its `run.yaml` says: one that was changed before the app deleted the run by
  its age, or that was not that old by the record, is **changed**. Who can write
  the folder with the job results can make the app say that it deleted a run, as
  they can delete one in the app: look at the runs the check lists.
- If the log folder is away when a run is deleted, the app keeps a note in the
  folder with the job results (mostly in `.deleted-<run>`). It writes the line
  once that folder can be written again: when you open a workspace, after a job
  and before **Check the logs**. So does the next `enodix-cli run` or `backup`.
  Until then the run is **missing**, and the check says why. A note waits a
  year. After that it is tried once more, and dropped if a log folder you no
  longer use still cannot be written.
- A run **without an end** is still going, or the app was ended in it. The
  hosts that ended are checked, the others are not.
- If a file of a run could not be written when it ended (a full disk), the record
  has no hash of it. The check lists such a run apart and does not call it
  unchanged.
- Runs kept **somewhere else** are counted: other computers can log to the same
  folder, each with its runs on its own disk. Check them on that computer, with
  the same log folder. A run is found again after you moved the folder with the
  job results or renamed the computer, but one that is gone by then is only
  counted here, not named as missing.
- Runs kept here that **the record does not tell of** are counted too: those
  from before this version, and those recorded in another log folder. A run is
  recorded in the folder logs go to when it starts, whatever you choose later,
  and so is its end and that it was deleted. If you moved or copied that folder
  since, and logs go to the new one, it is told there too. Only a run whose
  `run.yaml` was damaged does not say which folder that was: deleted, it is
  missing there if logs go somewhere else by now.

What it proves is what it proves of a log. The record can be written anew by
whoever can write the log folder, so keep the last hash somewhere else, or send
the record to a syslog server or a copy ([below](#copies-of-the-logs-elsewhere)).
With `--expect`, the check says which runs were deleted, went on or started
after the line you kept. It does not say that the device did what it was sent.

### The config history in the record

The check reads the versions kept on this computer and names what is wrong as
`configs/<workspace id>/<host>/<version>.txt`:

- **changed**: a version that is not the configuration that was kept.
- **missing**: one that is not there, and that the record does not say the app
  deleted or moved. If you deleted a file in the config history yourself, it is
  missing. If the same configuration is in another folder of the config history,
  the check says in which.
- **unreadable**: a version, a folder or the whole config history that cannot be
  read, for example on a share that is away.
- What **Keep backup versions** deleted is counted, and is nothing wrong. With
  `--expect`, `enodix-cli logs check` names those versions, and those that moved
  with their host after the line you kept. With `--json` it names what was
  deleted always.
- If the log folder is away when versions are deleted or moved, the app keeps a
  note in `.record` in the folder with the config history, and writes the line
  once it can: when you open a workspace, after a backup that keeps a version
  (at most once a minute), and before **Check the logs**. Until then they are
  missing, and the check says why. A note waits a year, as that of a job run
  does. One for a log folder on a network share is written only while that is
  the log folder in use.
- When a workspace's logs go to **another log folder**, versions kept from then on
  are in the record there, and so is what happens to the ones before. The record
  of the folder before gets a line that says so. Its check still finds a version
  that was changed. But it only lists one that is **gone**, as it cannot say who
  deleted it. That stays so for the versions from before, also if you go back to
  that log folder.
- Versions the record **does not tell of** are counted, and nothing more is said
  of them: those from before this version of the app, those recorded in another
  log folder, and a file that somebody else put there.
- The config history can **move**: to another folder, with a stick to another
  computer and back, or with the computer to another name. `.record` has a random
  id by which its versions are known again. One that was changed is found there
  too. But one that was kept under another path or computer name and is not there
  is only counted, as kept somewhere else: the folder could be a copy that never
  had it. So are the versions of **another computer** that logs to the same
  folder. Check them there. Give a **copy** of a data folder a log folder of its
  own: in one record, what the copy renames or deletes is taken for the other's.

Who can write the config history can also leave such a note, and so have the app
say that it deleted a version, or that another log folder tells of them. Look at
what the check lists as deleted or gone.

### What is not in the record

Not in the record: a paste or a snippet without steps that was sent without a
question (it is in the session's log, if that is on), a file you downloaded, a
file sent through a terminal (ZMODEM, XMODEM, YMODEM) or taken from a
[temporary server](files.md#a-tftp-server-for-devices-that-fetch-files), what was
going on in the Files tab or in a backup on login when the app was ended, a no,
and a yes for one session to any other question, such as a host key, a proxy
command or a keepalive text.

### Copies of the logs elsewhere

**Settings → Session logs** has two places the session logs can go besides
the log folder. Both are off until you set them, and are settings of this
computer: a workspace cannot set or suggest one, as the copies hold what the
logs hold, secrets a device shows included. Your organisation can decide the
syslog server with a [policy](policy.md#session-logs); it is then on, and locked.

**Copy logs to** is a folder, for example on a file server. When a session
ends, its log (the raw one too) is copied there, and then its lines of the
record.

- The logs go into a folder named after this computer and its log folder
  (`NOC-PC7-1a2b3c4d`), so that several computers can share one place. Check
  that folder with
  [`enodix-cli logs check --copy <that folder>`](cli.md#check-the-session-logs).
  The record there also tells of logs that are still open, or that a crash left
  unfinished. Those are not copied: with `--copy` the check lists them as
  **not copied** and passes, and without it they are missing.
- The first time, every log the record has is copied, not only new ones. Logs
  from before the record began are not.
- The folder you set must exist; the app never makes it. It cannot be in the
  log folder nor hold it, also not by another spelling or through a link.
  While it cannot be
  written (a share that is away), the sessions and their logs go on,
  Settings and **Today** in the Jobs view say why, and it is tried again
  at least every minute. What is missing is copied once it is back, or at the
  next start of the app. Nothing waits in memory for that: the log folder has
  it. A log **Keep logs (days)** deletes before it was copied is not copied.
- If nothing could be copied for 3 minutes for another reason, Settings and
  **Today** say that too: the folder does not answer, or another program holds
  the file `integrity/.lock` there (anyone who can read the copy can do that).
- Nothing in the copy is ever deleted or overwritten. **Keep logs (days)** does not
  reach it, so it grows until you clear it. If a host is renamed, its copies
  move with it. Where the file name has no date or time, a new log can have
  the name of one deleted from the log folder. The copy keeps the old one and
  puts the new one beside it (`r1.log (2)`); the check with `--copy` knows
  both. The numbers have no gaps: the check names a file with a number the app
  would not have given it, as somebody may have renamed it.
- If the record in the log folder no longer goes on from the copy's, one of
  the two was changed. The app says so in Today, leaves the copy as it is and
  goes on in a new folder beside it (`... (2)`). A log that was changed after
  its session ended and before it was copied is copied as it is, once, and said
  too. So is a line of the record that is far too long to be the app's.
- If two copies of the app log to one folder and one of them deletes a log,
  uses its name again and is slow to record that (more than a second), the
  other can copy the new file as a changed log. The check with `--copy` then
  keeps naming that file.
- For each log that is copied, and each line about one that was started,
  renamed or deleted, the whole record is read again (about 600 bytes per log
  in the log folder). Sessions do not wait for that.
- Another copy of the app can be late with what it writes in the record, and a
  line can then say that an earlier one was about another log of the same
  name. The copies of both logs then go where they belong, and one that was
  taken for a deleted log is copied after all.
- A log that cannot be copied when its turn comes (another program has it open
  for itself, it is behind a link, or it is not where the record says and the
  record does not say that it was deleted) is put off, and the ones after it
  are copied. It is looked for again, wherever the record says it is by then,
  for 3 minutes. Then Today and Settings say so, and it is tried now and
  then (at most every half an hour, when another log is copied, and at each
  start of the app) for 30 days. After that the copy stays without it, Settings no
  longer mentions it, and only the check with `--copy` names it. The file
  `integrity/to-copy.jsonl` in the copy lists the logs that are put off.
- If the folder you set refuses one log (its path is too long there, or a
  virus scanner blocks it), the copying stops at that log. Settings and
  **Today** say so, and it goes on once the log can be written.
- While a log is being copied it is `integrity/log.copying`, and gets its name
  once it is whole. If the app was ended in between, that file stays until the
  next log is copied.
- Links are not followed. If one is in the way in the folder you set, nothing
  is copied, and Settings and Today say so. If one is in the log folder in
  the place of a log or of a folder with logs (you moved a host's logs to
  another disk, say), the logs behind it are put off as described above, and
  the others are copied.
- Someone who can write to both the log folder and the copy can still change
  both. The copy proves more only if they cannot: a share where your account
  may add files but not change them would, but the app needs to rename a file
  as it finishes copying it and to add to the record's file, so test such a
  share first. A server that keeps snapshots does as well.

**Syslog server** is `tls://host:port`, `tcp://host:port` or
`udp://host:port` (without a port: 6514 for TLS, 514 for the others). Each
line of a log is sent as it is written, as an RFC 5424 message: facility
local0, severity informational, the app's name, `LOG`, and the text
`<log file>: <line>`. Each line of the record is sent as `RECORD`, with the
record's file and the line's hash in front, which is the hash
`enodix-cli logs check --expect` takes. Whoever changes a log here and
rewrites the record cannot change the hashes the server has. A raw log is not
sent. A job's start, each host's result and its end are lines of the record, so
the server gets them too, from the app and from `enodix-cli run` and `backup`;
the output is not sent, only its hash.

- **Use TLS if the server has it.** The certificate must be for the name you
  typed and signed by an authority this computer trusts (add your company's
  to the system's list if need be; the app sees it at the next try). A server
  that asks for a certificate of the app itself refuses it: the app has none
  to give. Over TCP and UDP everything goes
  unencrypted, and Settings says so while one is set. UDP can also lose
  lines with nobody told, and lines longer than 1,024 bytes go in several
  messages (6,000 bytes over TLS and TCP). The parts of a line of the record
  have the same hash in front. Over UDP the start of a job on more than a few
  hosts is such a line.
- While the server does not answer, or takes no more, sessions go on and up to
  8 MB of lines wait in memory; it is tried again at least every minute. Lines
  beyond that are not sent: Settings counts them, and a `LOST` message tells the server
  how many are missing. Today says once that the server does not answer.
- The same goes for a server, or a proxy in front of it, that takes the
  connection and closes it again: the app waits up to a second after the first
  lines of each connection, and sends them again on the next one if it was
  closed by then. Today says it again only after a connection that lasted a
  minute.
- Unlike the folder, the server does not get later what it missed: lines
  still waiting when the app closes (it waits at most 2 seconds) are lost to
  it. The log files have them.
- Syslog has no receipt. Lines handed to a connection just before it breaks
  can be missing, and some can arrive twice.

Of a job run, the copy and the syslog server get the lines of the record, not
the output. `enodix-cli logs check --copy`, on the computer that ran the job,
compares the runs it keeps with the copy's record. Config backups are not
copied. For them, the
**Config git store** is a repository you can push elsewhere.

## Keyword highlighting

The terminal colours words that matter: states such as down, err-disabled,
up and established, IPv4 and IPv6 addresses, and interface names. Only the
colours change; what is sent, received and logged is untouched.

Switch it on or off with **Highlight keywords in output** in Settings.
**Rules…** (or **Highlight rules** in the palette) opens the rules tab, where
you can add a rule with **New rule…** (name, pattern, colour), edit or delete
your own rules, change a built-in rule, **Reset** it, or untick any rule. You
need a workspace open to change rules.

Rules live in `_highlights.yaml` at the workspace root, so a team shares
them:

```yaml
bgp-idle:
  pattern: '\bIdle\b'   # a regular expression; (?i) ignores case
  color: '#ff8800'      # #rrggbb, #rgb, or red, bright-cyan, ...
ipv6:                   # a built-in rule's name changes that rule
  enabled: false
```

Your rules come first, then the built-in ones (`state-down`,
`state-warning`, `state-up`, `ipv4`, `ipv6`, `interface`). Where two matches
overlap, the earlier rule wins. Palette colour names follow the theme.
Patterns use the Rust `regex` syntax: no look-around, no back-references. A
pattern has at most 10,000 characters, and a workspace at most 200 rules of its
own; a rule over a limit is left out and listed as a problem.

## Jump hosts

Set a host's **Jump host** setting to another host of the workspace, named by
its id (the folder and file, as the list offers), and the session goes
through it. The header shows `via` and the jump host's name. A folder can set
it for everything inside.

The app connects to each jump host in turn, using that host's own login,
host-key check and **Legacy crypto** setting, and then to the device.
A failure on the way says which jump host it was. A banner a jump host sends
comes first, under a grey line naming the host.

### Shared connections to jump hosts

The connection to a jump host is kept once it is logged in, and used again: the
next session, Files tab, Port forwards tab, job or script tunnel through the
same jump host goes over it, with no login, no one-time code to answer and no
[security key](credentials.md#security-keys) to touch. Only the way to the
device is shared. Each session still logs in to its device itself.

It is used again only when everything about that login is the same, for every
jump host on the way: the workspace and its folder, the jump host, its
address, port, username and credential profile with what is stored in it, its
**Legacy crypto** setting and the proxy. A jump host whose key you trusted
**once**, or whose proxy command you allowed for one session, is that
session's alone. Each time, the app looks again at the host key, the proxy
command's approval and the key or certificate it logged in with.

- **What you see.** The header says **shared connection**, with who logged in
  and since when in its tooltip, and a dim line in the terminal says so when
  the session did not log in to the jump host itself (its banner is then not
  shown again). The status line counts the connections. Two tabs opened at
  once ask one login: the second waits for the first, and says so. If you
  cancel the first, the second asks for itself.
- **How long.** As long as something uses it, and 5 minutes after. Change it in
  Settings, **Share jump host logins**: never, only while something uses
  it, or 1 to 60 minutes after.
- **12 hours at most**, or less if [a policy](policy.md) says so. A login serves
  new sessions for 12 hours, however much the connection is used. The next session after that logs in again, and
  answers the code or touches the key again. Nothing that is open is cut off:
  the old connection closes with its last session, and a job that was running
  goes on over it to its other hosts.
- **Closing them.** **Close shared connections** is in the palette, in the menu
  of a session that uses one, and behind the status line's count. It asks
  first, saying how many tabs, tunnels and jobs use them. Those sessions end
  and do not reconnect by themselves; a running job's hosts behind that jump
  host fail.
- **When one is lost**, every session over it ends as a lost connection, naming
  the jump host. With **Reconnect automatically** they come back over one new
  login. If that needs a touch of a security key and nobody touches it, they
  all say so, rather than ask one after the other.
- **Locking the computer or the vault**, or switching workspace: no new session
  or job goes over it any more. Open sessions and running jobs go on, and it
  closes with the last of them.
- **Changing or deleting the profile** it logged in with, or a host key that is
  no longer trusted: open sessions go on, but nothing new goes over it, not
  even from a running job. The job's next hosts, or its script's tunnels, log
  in to the jump host again, with the login the job was started with, and fail
  if the jump host asks for a code or a touch, or its key is refused. That new
  connection is the job's alone and ends with it. If a login must not be used
  again at once, cancel the job as well.
- **A jump host that allows only so many sessions on one connection**: when it
  is full, the app logs in again, so a jump host that asks for a code or a
  touch asks for another one. A job never answers, so its hosts that find no
  room fail with that reason.

What a kept connection lets the app do, and what it lets somebody at your
computer do, is in [the trust page](../trust.md#shared-connections-to-jump-hosts).
If your jump host has to see a login for each session, choose never.

## Proxies

Some hosts can only be reached through a proxy: a corporate web proxy, or a
SOCKS proxy in front of a lab. Set the host's (or a folder's) **Proxy**
setting to `socks5://host:port` or `http://host:port` (an HTTP proxy's
`CONNECT`; an IPv6 address goes in brackets, `socks5://[2001:db8::1]:1080`).
The proxy's name holds letters, digits, `.`, `-` and `_` only; write a name in
another alphabet in its `xn--` form.
`off` connects directly, whatever a folder above says. The host's details
and the session's header show `via proxy` and the proxy.

The proxy carries only the connection this computer makes: to the host
itself, or, for a host behind jump hosts, to the first jump host (the jump
hosts reach the rest). The setting that counts is the one of that first
host: set it on the jump host (or its folder), and every host behind it
goes through it. A host behind a jump host that sets a proxy of its own
still goes through the jump host's (or none, if the jump host has none).
The device's name is looked up by the proxy, not here: a name only the
proxy's network knows works. SSH and telnet sessions, raw TCP, the Files
tab, jobs and config backups, and the tunnels scripts use all go through
it; a script never connects to a proxied host directly (a telnet or raw
one is refused to scripts, as behind a jump host). The system ssh tab goes
through it only behind a jump host (the app connects the jump hosts);
without one it is refused.

A proxy that wants a login gets it from a named secret: store
`username:password` as a secret in the Logins view's **Secrets**, tick
**A proxy login** as you add it (or the **Proxy** box beside an existing
one), and name it in the host's **Proxy login** setting. A secret not
marked so is never sent to a proxy, so a workspace cannot have a token you
keep for scripts sent to a proxy it names. The login goes only when the
proxy asks for it: an HTTP proxy is first asked without it, and sent the
Basic login only after it answers that it wants one. The login is never written
in the workspace, and a proxy setting with one in it
(`socks5://user:pass@proxy:1080`) is refused. **Both kinds of proxy are
sent the login unencrypted** (SOCKS5's username and password, and HTTP's
Basic login, are plain text on the wire): anyone who can watch the network
between this computer and the proxy can read it. The SSH session itself
stays encrypted end to end through the proxy. Use a login that is only for
the proxy, and a proxy on a network you trust.

As with a host whose address changed, the app asks before a stored login
goes somewhere new: a proxy login's first use at a proxy, a proxy login
sent to another proxy than it went to before (from whichever host), and a
host's stored password, or a telnet
login answered from its profile, about to go through a proxy (or another
proxy) it did not go through before. Nothing is sent until you confirm.

A proxy that fails says so, naming the proxy: it could not be reached or
refused the connection, refused the login, asked for a login and none is
set, could not reach the device (with the proxy's reason), or answered as
no SOCKS5 or HTTP proxy does. A proxy that does not answer waits the
host's **Connect timeout**, as a device would. A proxy or proxy command that
is set but [cannot be read](inventory.md#problems-in-files) keeps the host
from being connected to: it is never reached directly instead. HTTPS proxies (TLS to the
proxy) are not supported yet.

### Proxy commands

Instead of a proxy, a host or folder can name a program on this computer
that carries the first connection over its input and output, as OpenSSH's
`ProxyCommand` does: set **Proxy command** (`proxy_command`), for example
`ssh -W %h:%p bastion`, `nc %h %p` or a vendor's connector. `%h` is
replaced by the host's address, `%p` by its port and `%r` by the username,
`%%` by a `%`. It carries the same connection a proxy would (to the host, or
to its first jump host), for the same sessions, Files tabs, jobs and script
tunnels. A file sets `proxy` or `proxy_command`, never both; between levels
the nearer one counts, so a host's `proxy: off` also turns off a folder's
command.

The command never runs in a shell: the app splits it into a program and its
arguments itself, so `|`, `&`, `;`, `<`, `>`, `(`, `)`, `$`, a backquote,
`^` and `!` are refused. It is written in plain ASCII: any other character
(an invisible or bidirectional one, a no-break space, an accented or
look-alike letter) is refused, so the approval card shows exactly what
runs. Put an argument with spaces in double or single
quotes (`"C:\Program Files\relay\relay.exe" %h %p`); there are no escapes,
so a Windows path's backslashes stay as written. The program is a full path
or a bare name found on the `PATH` (never the current folder); a program
inside the workspace's folder (or its suggested log folder), an argument
naming a path there (a script for an interpreter), and a batch file
(`.bat`, `.cmd`, which run through `cmd.exe`) are refused. A path in an
argument must be absolute (`-F C:\Users\me\.ssh\relay_config`, not
`-F .ssh\relay_config` or `-F ~/.ssh/relay_config`: `~` is not expanded, so
write `C:\Users\me\.ssh\id_ed25519`; on Windows write `NUL`, not
`/dev/null`). A program or path on a network share (`\\server\share\...`)
is refused without being opened: install it on this computer. So is a path
naming a Windows device (`COM1`, `LPT1`, `CON`, `PRN`, `AUX`, `NUL`, with
or without an extension), which would open the device; a bare `NUL`
argument is fine. A link that leads to a share is refused too, and on Linux a
path that means another file to each program, such as `/proc/self/...`,
`/dev/fd/...` and `/dev/stdin`. A file an argument names (a script, a CA file, a key) is
hashed into the approval, so when that file changes the app asks again,
and jobs, config backups and script tunnels fail on that host until you
approve the command again. Such a file may be up to 16 MiB. An argument that
is a command line itself (`-o "ProxyCommand=..."`) is checked word by word in
the same way, so the path of a program named there must have no space. The
program starts in an empty folder of its own, not in your
home folder, so a script or a configuration file must be named by its full
path (`node /home/me/relay.mjs`, not `node relay.mjs`). A value put in
for `%h`, `%p` or `%r` must be plain ASCII (a host: letters, digits and
`. _ : [ ] -`; a port: digits; a user: letters, digits and `. _ @ -`) and
must not start an argument with `-`; any other is refused rather than
passed on.

Your organisation can forbid proxy commands with a
[policy](policy.md#what-a-workspace-may-do): a host behind one is then not
reached, and never connected to directly instead.

The app reads a path from an argument's text alone, so a few arguments that
are not meant as paths are refused as relative ones:

- `kubectl exec pod/%h` (a resource name with a `/`);
- a network in CIDR form, such as `10.0.0.0/8`;
- an scp-style `host:x/y` (and, on Windows, `host:/x`);
- `~/.ssh/...` and any other path starting with `~`.

For these, put the call in a script at an absolute path outside the
workspace and name that script in the proxy command, such as
`powershell -NoProfile -File C:\Users\me\bin\relay.ps1 %h %p` (or, on
Linux and macOS, an executable script as the program itself). The script
is hashed into the approval like any file an argument names, so editing it
asks again.

A workspace's writer chooses the command, and it runs as you, so it runs
only once you approve it on this computer. The first time, the session's
pane shows the program, as its full path with the SHA-256 of the file, and
each argument as it will run, with **Cancel** focused: **Run once** runs it
for this tab, **Always run** remembers it on this computer (outside the
workspace) for every host that uses this command, until you
[take it back](#taking-an-approval-back), and **Cancel** runs
nothing for this tab. Approval covers the program file's path and contents
and the arguments as written: a change to any of them (a program replaced
at the same path included) asks again. The program inherits the app's
environment, as with OpenSSH (your SSH agent's `SSH_AUTH_SOCK` included). A stored login waits for your yes
before it first goes through a new command, as through a new proxy. A
quick connection never runs one, and a job or a script's tunnel never asks:
they run only a command already approved with **Always run**. The system
ssh tab is refused for a host with a proxy command and no jump host
(`ssh` would run it through your shell); behind a jump host, the app runs
it to reach the first jump host.

The command runs with no window, and ends with the session (or the Files
tab, or the tunnel), when the connect timeout passes, and with everything it
started. If it fails, the session says so with the start of what it wrote
to its error output.

In a script's tunnel, the command's exit status says whether the device ended
the connection (0) or the command failed (any other, as `ssh -W` does when it
loses its bastion): then the script sees a connection reset, so what it got
does not look complete. A command that still runs two seconds after its output
ended counts as not failed. Once the script has ended its side, a command that
says nothing for a minute is ended, with a connection reset too.

## Port forwards

A host can forward ports through its SSH session, as `ssh -L`, `ssh -D` and
`ssh -R` do. Set them per host or per folder in the host editor or the
workspace files, or keep your own for a host on this computer only (see
[Port forwards](inventory.md#port-forwards)); the app opens them each time
the session connects, over the session's own connection (so through its jump
hosts, with no second login), and closes them when it ends.

- A **local forward** (`L 8443:10.0.0.1:443`) listens on a port of this
  computer; each program connecting to it reaches the address and port as
  the device reaches them. Point a browser at `https://127.0.0.1:8443/` for a
  web interface behind the device.
- A **dynamic forward** (`D 1080`) is a SOCKS5 proxy through the device: point
  a browser or `curl --socks5-hostname 127.0.0.1:1080` at it, and names are
  looked up by the device.
- A **remote forward** (`R 8080:80`) works the other way: the device listens
  on its port 8080 (on its own loopback address, unless the forward names
  another), and each connection made there reaches port 80 of this computer
  (or the host the forward names, as this computer reaches it). Use it to
  let a device fetch a file from a web server on your computer.

A program may read more slowly than the device sends: what it has not read
yet waits in the app, and it gets all of it. The app cannot slow the device
down meanwhile, so there is a limit. A connection ends when more than 32 MiB
wait (8 MiB for a remote forward) and the program reads nothing for a minute,
or when more than 256 MiB wait, however it reads. When more than 512 MiB wait
over all of the session's forwards, those with more than an eighth of their
first limit waiting end too. The program then sees a connection reset, never an ordinary end, and the list
under **Forwarding n** says why.

The program also sees a connection reset when the SSH connection is lost, or
you stop the forward or close the session, before the program has everything
the device sent. So a download that is cut off this way does not look complete.

While a forward is open the header shows **Forwarding n**. Clicking it lists
every open forward of every session, where each one listens, and why the last
connection through it failed if one did ("the device could not reach
10.0.0.1 port 443 (it does not allow forwarding)"); **Stop** closes one, and it
opens again when the session reconnects. A port another program holds fails
that forward alone, and says so.

A local or dynamic forward carries up to 512 connections at once. Further
ones are closed until one ends, and the list says so.

The forwards hold up neither the prompt nor each other. Local and dynamic
ones listen as soon as the session connects. A remote one needs the device's
answer, and is listed as **Waiting for the device to answer** until it comes;
while none is open the header shows **Forwards waiting**, or **Forwards not
open** once one has failed. When the device has not answered within the
host's connect timeout, the list says that the forward is not open and why.
It is asked for again when the session reconnects.

Local and dynamic forwards listen on `127.0.0.1` (or `::1`) only, never on
the network. While one is open, **any program on this computer can use its
port**, and on a shared computer (a jump server, say) so can every user
logged in to it; a dynamic forward is a SOCKS proxy that asks for no login.
So a forward written in the workspace asks first, as a remote one does (#98).
The first time a session to the host would open it, the session's pane asks
before anything listens, showing the forward as written, the device's
address, where this computer would listen and what a connection reaches (the
host and port as the device reaches them; for a dynamic forward, wherever the
program connecting asks). The answers are those of a remote forward, below:
**Connect without it**, **Open for this session**, or **Always open this
forward on** *host*, kept in the same file and covering only that forward
exactly as written: a forward changed in any way, or one added, asks again.
A host with several forwards asks about each in turn. Forwards that opened
without a question in earlier versions ask once.

A remote forward lets the device reach a service through this computer, and
a workspace is shared, so writing one in the workspace only asks. The first
time a session to the host would open it, the session's pane asks before
anything reaches the device. It shows the device's address and port, the
forward as written, where the device would listen, and the service it would
reach: the service's host is looked up once, on connecting, and the question
shows the addresses it resolved to. Every connection goes to those addresses
only, and the approval covers them, so a name that later points elsewhere
asks again. The question warns when the service is not this computer (a
name that resolves to a loopback address or one of this computer's own
counts as this computer) or when the device would listen on more than its
loopback address. A host that cannot be looked up is not asked about: the
forward is listed as not open, with why.

- **Connect without it** (the default; Escape answers it too). The device is
  never asked to listen.
- **Open for this session**: this tab opens it, its reconnects too, until it
  is closed.
- **Always open this forward on** *host*: from now on it opens without asking. This
  is kept in the app's data folder (`remote_forwards.json`), never in the workspace, and covers only that forward exactly as written (both ends),
  with the addresses its service resolved to, of that host of that workspace
  open from that folder, at that address and port. A copy of the workspace
  in another folder (the same id, a colleague's handed over, say) asks
  again. Settings lists it and [takes it back](#taking-an-approval-back).

Connecting without it also holds for the tab until it is closed. A host with
several remote forwards asks about each in turn. Each new question takes no
answer for half a second after it appears, so the second click of a
double-click on the one before never answers it unseen. Once open, it is listed
under **Forwarding n** with the device's address and port. The app accepts
only the connections the device sends for a forward it asked for; any other
the device tries to send is refused. A remote forward carries at most **16
connections at once**: further ones the device opens are refused until one
ends, and the list under **Forwarding n** shows how many are open and says
when the device went past the limit. A quick connection never opens one.

Your own forwards of a host (kept on this computer, never in the workspace:
see [Your own forwards](inventory.md#your-own-forwards)) open without these
questions, local, dynamic and remote alike, since you wrote them, while the
host is reached as when you added each (its address and port, jump hosts,
proxy, credential profile and legacy crypto); otherwise each asks as a
workspace's does, until you keep it for where the host is now. A job, a backup on login, a duplicate or a second
channel opens none of them.

### Port forwards without a terminal

To use a host's forwards and nothing else, as `ssh -N` does, choose **Port
forwards** in its context menu in the Hosts view, in the "…" of its
details, or in the command palette (**Port forwards of** *host*, for the
selected host). It is offered for SSH hosts. A tab opens with a connection
of its own, through the host's jump hosts and proxy and with its credential
profile, and asks for no shell on the device. It opens the forwards a
terminal session to the host would, the workspace's and your own.

The tab asks what a terminal's pane asks, in the same order: each forward
the workspace asks for and you have not approved (**Leave it closed**, **Open
for this tab** or **Always open this forward on** *host*, an answer that
counts for terminals too), then the host key, the password, a key's
passphrase or a one-time code. Until you answer, nothing listens and nothing
reaches the device. If you leave every forward closed, it does not connect.
Your SSH agent is never forwarded on this connection.

Once connected, each forward is listed with where it listens, how many
connections it carries and why the last one failed, if one did. **Stop**
closes one and ends its connections; **Start** opens one that is stopped or
failed, and asks first if you had left it closed. A remote forward opens only
once the device answers, and says that it waits for that; the others are
listed, and work, meanwhile.

The connection sends keepalives even when the host's settings turn them
off, since you type nothing that would show a dead link. When it is lost,
every forward closes, and the tab says why and offers **Connect again**; it
never connects again by itself. A login you typed in the tab is used again
then, but not once the device refused it (also if a passcode or a new
password then got you in), the connection broke off during the login or the
vault was locked: the tab asks for it. If the host's
address changed since you typed it, the tab asks before it sends the password
there. Closing the tab, switching workspace or
closing the app closes the connection and every port. A saved layout does
not keep the tab, so no port opens because the app started. Locking the
vault leaves an open connection as it is; the next one waits for the master
password.

A host with no forwards says so, with **Edit host** to add some. A change to
a host's forwards counts from the tab's next connection.

## Local shell

A local shell is a program on your computer in a terminal tab: on Windows
PowerShell, Command Prompt (cmd), Git Bash when Git for Windows is installed
and each installed WSL distribution, on Linux your login shell (`$SHELL`) and
the others `/etc/shells` lists. The **Local shell** setting picks the one a
new tab opens; the quick connect form can pick another for one tab, and the
palette has an entry for each (**New local shell: Git Bash**). It has the same
search, copy and paste, font and scrollback as any session, and follows the
pane's size.

![The quick connect form on its Local shell choice](../images/local-shell.png)

- **Where it starts.** In the open workspace's folder, else in your home
  folder.
- **Its environment.** `ENODIX_WORKSPACE` names the open workspace and
  `ENODIX_CLI` the headless binary, so that the Python bridge works in it
  with nothing to set up (it still needs the `enodix` package installed in
  the Python you run). It also gets `ENODIX_DATA_DIR`, so that the binary
  asks this app for credentials.
- **Not logged.** It shows your own computer, not a device, so it writes no
  session log, and its header has no logging marker.
- **No multi-send.** A local shell never joins the multi-send group (the
  session menu does not offer it, and adding a pane's tabs leaves it out).
- **Pasting.** A paste asks first by the same rules as elsewhere (the
  questions you can turn off in Settings).
- **Left out.** Jobs, config backups and the Files tab work on devices and
  skip a local shell. It has no jump host, host key or login.
- **When it ends.** Typing `exit` closes the session, which shows why and
  reconnects (Enter) by starting the shell again. Closing the tab ends the
  shell and what it started.

### A shell of your own

Any other program that runs in a terminal can be a local shell too: Nushell,
an MSYS2 shell, a Python prompt. In **Settings**, under **Local shell**,
choose **Add your own…** and fill in:

- **Program**: its full path, or its name if it is in a folder of the `PATH`.
  A name is never looked up in the current folder, and a relative path is
  refused. On Windows `.exe` can be left out, and quotes around a copied path
  are fine.
- **Arguments**: on one line, separated by spaces. An argument that holds a
  space goes between quotes, `"…"` or `'…'`; to pass a quote on, put it between
  quotes of the other kind. Nothing else is special: `\` stays `\`, and
  `%PATH%`, `$HOME`, `~` and `*` reach the program as you wrote them, because no
  shell reads the line.
- **Name**: what the lists show. Left empty, the program's.

For example, for a Python prompt of a virtual environment: program
`C:\work\venv\Scripts\python.exe`, arguments `-I -i -c "import netaddr"`. The
`-I` matters: see the workspace folder below.

**Save** refuses a program that does not exist, that you may not run or, on
Windows, that is no program (a `.ps1` or a `.txt`), and says why. After that the shell is listed after the computer's own ones in the
**Local shell** setting (choose it there to make it the default), in quick
connect and in the palette. **Edit** and **Remove** are beside it. If its
program goes missing later, Settings says so, and a tab that opens it closes
with the reason.

- **Kept on this computer only**, in `preferences.yaml` (`own_shells`). A
  workspace cannot add one or say what one runs.
- **It starts in the workspace folder**, like every local shell, and some
  programs load files from the folder they start in by themselves, before you
  type anything. If the workspace came from someone else, that is their code
  running as you. Python is one: without `-I` (or `-P`, from Python 3.11 on) it
  imports modules from that folder first, so a `netaddr.py` or a `readline.py`
  there runs when the prompt opens. Check this for the program you add.
- **Batch files** (`.bat`, `.cmd`) run through Windows' `cmd.exe`, which reads
  their arguments again. One of `" % & | < > ^ !` or `/?` in an argument is
  therefore refused, and so is one of those characters in the file's path;
  `,` `;` and `=` outside quotes still part `%1` from `%2` in the batch file, as
  they always do. A command given by name alone, in the batch file or in a
  Command Prompt it leaves open, is not looked up in the current folder
  (`NoDefaultCurrentDirectoryInExePath` is set): write `.\tool.cmd` for one that
  is there.
- **A script** that Windows does not run by itself (`.ps1`, `.py`) goes in the
  arguments of the program that reads it: `pwsh`, with `-NoExit -File
  "C:\my scripts\lab.ps1"`.
- **A saved layout** remembers a shell of your own by its name. If you rename or
  remove it, the tab says that Settings no longer has it.
- **An older version** of the app does not know these shells: it opens its first
  one instead, and forgets yours when it saves its settings.
- **An entry written by hand** in `preferences.yaml` that the app cannot read as
  a shell is not listed. It stays in the file for you to put right.

## Files over the console line

A session can send a file to the device, or receive one from it, with
XMODEM, YMODEM or ZMODEM: the way to load an image into a router's ROMMON or
a switch's boot loader when the network is not up yet. **Send file…** and
**Receive file…** are in the session's menu while it is connected. They work
on a serial session, and on a telnet, raw TCP or SSH session, such as one to
a console server's port (see [Through a console
server](#through-a-console-server) below). A local shell has neither.

1. Pick the protocol. **XMODEM-1K** (1 KiB blocks with a CRC) is what most
   boot loaders take; **XMODEM-CRC** and **XMODEM** (128-byte blocks, with a
   CRC or a plain checksum) are for older devices; **YMODEM** sends each
   file's name and size, and several files at once; **ZMODEM** is what `sz`
   and `rz` speak on Linux-based devices.
2. Choose the file to send (several for YMODEM and ZMODEM), or where to
   receive: a file name for XMODEM, which sends no name, or a folder for
   YMODEM and ZMODEM.
3. Sending, start the device's receive first (for example `xmodem -c` or
   `copy xmodem: flash:`), then **Start**. Receiving, **Start** first, then
   the device's send. A device waiting to receive asks every few seconds,
   and until you press **Start** the terminal shows what it asks with: a
   run of `C`s is normal. With ZMODEM the device always goes first (its
   `rz` or `sz`), and the session offers the transfer: see [ZMODEM](#zmodem).

A bar under the terminal shows the file, the bytes moved, the blocks and the
retries, and has **Cancel**, which tells the device to stop as the protocol
says. While a transfer runs the terminal shows nothing of what the device
sends and holds what you type; when it ends the terminal has the line again,
and what you typed meanwhile goes out once the device is back at its prompt
(it showed text and then nothing for a quarter of a second), or after 3
seconds: a program such as `rz` loses what comes while it ends.
If the session closes before that, it does not go out.

- A damaged block is sent (or asked for) again, up to 10 times in a row. A
  device that does not start within a minute, or stops answering for 10
  seconds at a time, ends the transfer with the reason.
- Receiving, after a damaged block the rest of what the device sends is
  dropped until the line has been quiet for a second, then the block is
  asked for again: the file's own bytes are never taken for the end of the
  file or for the device cancelling. An end of file counts only when
  nothing follows it for a quarter of a second.
- A YMODEM receive from a device that sends XMODEM (no header with the
  file's name) stops at the first block and says so: choose XMODEM-1K
  instead.
- XMODEM pads a file's last block. Receiving, the padding (`0x1A` bytes) at
  the end is removed; a file that really ends in such bytes keeps them only
  with YMODEM, which sends the size.
- YMODEM names follow ZMODEM's rule (see "File names stay in the folder"
  below): a name that is not a plain file name (a folder in it, a drive,
  a Windows device name, invisible characters or one that turns the text
  around) is skipped and listed on the bar, its blocks taken and dropped,
  and the rest of the batch still comes. A file never replaces one already
  there: `config.txt` becomes `config (2).txt`.
- A file cut short by a cancel or a failure is removed; the files of a
  YMODEM batch received in full before it stay. Receiving with XMODEM into a
  file that exists replaces it only once the transfer completes (it is
  written as `.<name>.part` beside it meanwhile). A YMODEM file that ends
  before the size its header gave is not kept.
- **How much a device may write.** XMODEM sends no size: past 1 GiB the
  transfer ends and nothing of the file is kept. A YMODEM receive takes up
  to 100 files and 1 GiB, then asks as a ZMODEM one does (see "How much a
  device may write" below); YMODEM cannot skip a file, so the answer that
  takes no more, *Stop here*, ends the transfer, and the files that came
  whole stay. Without the file's size (up to 64 MiB for one of no stated
  size) and 16 MiB beside it free on the disk, an XMODEM receive does not
  start and a YMODEM one ends at that file. Either ends when a file that
  grows leaves less than 16 MiB free.
- Kermit is not supported. On an SSH host with SFTP or SCP the
  [Files tab](files.md) is the quicker way.

### Through a console server

A file goes through only if every byte reaches the device's console line as
it was sent. What that takes depends on how the console server gives you the
port:

- **Raw TCP** changes nothing, and is the best choice where the console
  server has a raw port ([Raw TCP](#raw-tcp-and-line-options)).
- **Telnet** changes some bytes unless both sides agree to its BINARY
  option. The session asks for it, both ways, when you press **Start**, and
  ends it when the transfer does, so Enter works as before. If the console
  server refuses, or does not answer within 10 seconds, the transfer ends
  with that reason before anything of the file is sent: use its raw port or
  SSH. A port that has sent no telnet command at all is asked nothing (it
  would pass the question on to the device); the bar says to open it as a
  raw TCP session.
- **SSH** itself changes nothing, but the console server may put a terminal
  (PTY) of its own between you and the line, which can turn Enter's CR into
  LF or act on Ctrl+C. The app cannot see that. When a transfer fails with
  damaged or unanswered blocks and not one through, the message says to look
  there: ask for a raw or binary port in the console server's settings, or
  use its raw TCP port. ZMODEM needs an unchanged path too: it escapes only
  flow control (XON, XOFF) and its own escape byte, not CR or Ctrl+C. It is
  chosen first on SSH sessions because `sz` and `rz` run mostly on the host
  you log in to, where they set the terminal to pass every byte; run on a
  device behind the console server, they cannot set the console server's.

The console server's own escape character (`Ctrl+]`, `~` after an Enter)
may also stand in the file: turn it off for the port if transfers stop at
the same place. While a transfer runs, the app still checks that a quiet
telnet connection is alive, which puts nothing in the file, but types no
anti-idle text, answers no login question, and holds a [break](#break) as it
holds what you type. If the connection drops, the transfer ends and the bar says
so. If you close the session, the device is told to stop first, as its
console line stays up behind the console server, and what it held is not
sent.

### ZMODEM

ZMODEM is what `sz` (send) and `rz` (receive) speak, from lrzsz, on
Linux-based network devices, servers and many terminal servers. It sends
any number of files with their names and
sizes, checks each piece with a 32-bit CRC, and goes on where it stopped.

- **The device starts it.** Type `sz config.txt` on the device to get a
  file, or `rz` to give it one. The session notices the program starting
  and asks under the terminal: *The device started sz to send files with
  ZMODEM. Receive them?* **Receive…** (or **Send…**) opens the form set
  for ZMODEM, where you choose the folder or the files and press **Start**;
  **Refuse** tells the device's program to stop. Nothing is written before
  you press Start: a device cannot make the app save a file by itself.
  Only the program's full announcement makes the offer, not stray bytes
  that look like a part of it, and no other offer follows for half a
  minute (nor after you refuse one). Once the program is over (the
  device prints its prompt again, or stays quiet for 15 seconds), the
  question goes away by itself, and nothing more is sent to the device.
- **Or start from the menu.** **Send file…** or **Receive file…** with
  ZMODEM works too, once `rz` or `sz` runs on the device: what you type is
  held while a transfer runs, so start the device's program first.
- **File names stay in the folder.** A name the device gives is used only
  if it is a plain file name: one with a folder in it (`/`, `\`, `..`), a
  drive (`C:`), a Windows device name (`NUL`, `COM1`), control characters
  or `<>:"|?*`, invisible or blank-looking characters (such as one that
  turns text right to left, so that `exe.pdf` shows), a leading blank, a
  trailing dot or blank, or more than 236 bytes is skipped (YMODEM, the
  TFTP server and the Files tab use the same rule), and so is a shortcut or
  settings file that Windows acts on by itself (`.lnk`, `.url`,
  `desktop.ini`); the bar lists it, and the
  other files still
  come. A name that begins with a dot is saved with `_` before it:
  `.profile` becomes `_.profile`. A file never replaces one already there: `config.txt` becomes
  `config (2).txt`. On Linux only you can read a received file; on Windows it
  is marked as coming from the internet, so that Windows warns before it
  opens one. A device that asks to run a command on your computer
  (ZMODEM can) has the transfer cancelled.
- **Resuming.** Sending, a device that already has the start of the file
  (`rz` with resume) is sent the rest only. Receiving, tick **Keep a file
  cut short, and go on with it the next time it is sent**: a file cut short
  is then kept as `.<name>.<key>.part` in the folder (the key stands for
  the size and date the device gave), and the next receive with the box
  ticked of the same name, size and date asks the device for the rest. A
  file of that name with another size or date starts afresh, and the part
  file is left alone. Without the box, a file cut short is removed and a
  part file left from before is not touched.
- **Damage and timeouts.** A damaged piece makes the app ask for the file
  again from where it stands, up to 10 times in a row; a device that
  stops for 10 seconds at a time, or does not start within a minute, ends
  it with the reason. **Cancel** sends the device the cancel bytes.
- **How much a device may write.** A receive takes up to 100 files and
  1 GiB, then asks under the terminal before it takes more: *Take more* or
  *Stop here* after 100 files (skipped ones count), *Take it* or *Skip it*
  for a file the device says is larger than what is left. Each yes allows
  as much again. The device waits meanwhile; with no answer within a
  minute the transfer stops. The buttons wait half a second after a
  question appears, so a double click on the one before cannot answer it.
  A file is skipped when the disk would not keep 16 MiB free with what is
  still to come of it (a file of no stated size needs up to 64 MiB, and ends
  the transfer once only 16 MiB are free). A device that states no size and sends more
  than the total ends the transfer, and what it sent of that file is
  removed even with the resume box ticked. When the device names how
  many files it sends, the bar counts them ("file 3 of 12").
- **A file shorter than the device said** is never saved under its name
  as if complete: with the resume box ticked it stays a part file to go
  on with, otherwise it is removed, and the bar lists it among the
  skipped files. The bar counts every skipped file, and names the first
  hundred.
- **Limits.** Files of up to 4 GiB (ZMODEM's own).

## Agent forwarding

The **Agent forwarding** setting (`agent_forwarding: true` in a host file
or a folder's `_folder.yaml`, or "Agent forwarding" in the side panel)
asks to let the device use your SSH agent while the session is open, for
example to log in from it to another device or to fetch a file over SSH
with your key. It is off unless a workspace turns it on.

The setting only asks: a workspace is often written by someone else, and
it also decides where your sessions go. So a terminal session to a host
whose setting is on asks you first, in its pane, before it logs in, naming
the host and its address and port:

- **Connect without forwarding** (the default; Escape answers it too).
- **Forward for this session**: this tab forwards the agent, its
  reconnects too, until you close the tab. A duplicate of the tab keeps
  the answer.
- **Always forward to this host**: from now on this host is not asked
  about again on this computer. The answer is kept in the app's data
  folder (`agent_forwarding.json`), never in the workspace, and covers only
  that workspace open from that folder, that host, address and port: if
  the host's address or port changes, or the jump hosts or the proxy on the
  way to it, another host asks, the same files
  are opened as another workspace, or a copy of the workspace (the same
  id, a colleague's handed over, say) is open from another folder, you are
  asked again. Settings lists the answer and
  [takes it back](#taking-an-approval-back).

Connecting without forwarding also holds for the tab until it is closed;
closing the tab while the question is open closes the session.

The device never gets the private keys, but anyone with administrator
rights on it can ask your agent to sign with them while you are connected.
Forward it only to devices you trust. The device can only list the keys and
ask for signatures: it cannot add or remove a key or lock the agent. The
agent is told which device the requests come from, so a key added for certain
hosts (`ssh-add -h`) is used for those only. A device gets at most 32
connections to the agent at once. While a session forwards the agent,
its header shows **Agent forwarded**.

The agent forwarded is the one the host's profile logs in with, if it uses
the SSH agent; otherwise the agent on this computer (`SSH_AUTH_SOCK`, or on
Windows the OpenSSH agent or Pageant). When both of those run, it is the one
whose key logged you in; if none did, the first of the two that holds a key.
It is forwarded to the device only,
never to a jump host, and only for terminal sessions: jobs, file
connections, the back up on login and script tunnels do not forward it,
even to a host you always forward to. A quick connection never does.

## X11 forwarding

X11 forwarding shows the windows of graphical programs that run on a Linux
or Unix server on your own screen: start `xeyes` or a vendor's setup tool in
the session, and its window opens here. It works over SSH only and is off
unless a workspace turns it on, with the **X11 forwarding** setting
(`x11_forwarding: limited` or `full` in a host file or a folder's
`_folder.yaml`, or "X11 forwarding" in the side panel).

**You need an X server here**, the program that draws the windows. enodix has
none of its own.

- **Windows:** install one, such as [VcXsrv](https://github.com/marchaesen/vcxsrv),
  and start it before you connect. enodix looks for the display `:0`, or the one the
  environment variable `DISPLAY` names. Leave the X server's access control on
  ("Disable access control" not ticked).
- **Linux:** your desktop has one, and `DISPLAY` names it. On an X11 desktop
  both kinds work. On most Wayland desktops only `full` does, because the X
  server there (Xwayland) cannot set the limits.

The server needs `X11Forwarding yes` in its `sshd_config` and `xauth`
installed. When something is missing, the session opens all the same and says
in the terminal what it was.

### Limited or full

Whoever has administrator rights on the server can use the forwarded display
too, not only the program you started. How much they can do is what you choose:

| While the session is open, the server can | `limited` | `full` |
| ----------------------------------------- | --------- | ------ |
| Open windows, also on top of all others   | Yes       | Yes    |
| Read what you copy                        | Yes       | Yes    |
| Take over the keyboard                    | Yes       | Yes    |
| Read the titles of your windows           | Yes       | Yes    |
| See windows of other limited hosts        | Yes       | Yes    |
| Take pictures of your other windows       | No        | Yes    |
| Read what you type in them                | No        | Yes    |
| Type into them                            | No        | Yes    |

"Your windows" are those the X server draws: on a Linux X11 desktop all of
them, a terminal too, so with `full` the server can run programs as you, and
what those change stays after the session. On Wayland it is the windows of
older programs (those that use Xwayland), and on Windows the X server's own.
Copied text is shared with Windows by most X servers.

`limited` is `ssh -X` and `full` is `ssh -Y`. enodix checks for each program that the
X server really limits it. Where it does not or cannot, no window opens:
`limited` never becomes `full` by itself. Some programs do not work with
`limited`, most often those that draw with OpenGL.

### The question before it is on

The setting only asks. A terminal session to a host with it asks you first,
in its pane, before it logs in:

- **Connect without windows** (the default; Escape answers it too).
- **Allow for this session**: this tab and its reconnects, and for `limited`
  its duplicates.
- **Always allow for this host**, for `limited` only: kept in the app's data
  folder (`x11_forwarding.json`), never in the workspace, for the same host,
  address, port, workspace and folder as
  [agent forwarding](#agent-forwarding) keeps it. Settings lists it and
  [takes it back](#taking-an-approval-back).

`full` asks in every tab, a duplicate too.

While it is on, the session's header shows **X11** or **X11 full**.
**Stop** beside it closes the windows at once, and no more open in
this tab, also after a reconnect; a new tab asks again. If the X server stops answering for ten
seconds, or is slow three times in a row, because a program holds it or it
hangs, enodix stops the forwarding by itself, in the same way.

Only the device itself gets it, never a jump host, and only terminal
sessions: jobs, file connections, scripts and quick connections do not.
A session shows up to 32 programs at once. Only a display of this
computer is used, not one of another computer that `DISPLAY` names. An administrator
can [forbid it, or `full` alone](policy.md).

## Taking an approval back

Everything you allowed for good because a workspace asked is listed in
**Settings → Approvals on this computer**: agents always forwarded, limited
X11 always forwarded, port
forwards always opened, proxy commands, anti-idle texts, break sequences and
CA files, and with them log folders, platform definitions, backups on login, retentions
that delete old history, saved jobs that move files of this computer, snippets
that run in a shell on this computer and folders
inside another git repository for config backups. Open a row to read exactly what it covers. Each
says when you gave it, or "date not recorded" for one given before the app
kept dates.

**Take back** removes that one; **Take all back…** asks first, then removes
them all, for every workspace. The question comes back at the next
connection (a reconnect in the same tab included), job or backup. A job that
is running finishes the hosts it is at work on and refuses those still
waiting. A session that is already open keeps its forwards, the forwarded agent, X11
forwarding, its proxy command, its anti-idle text and its log folder until it
ends: close the tab, or stop a forward or X11 in the session's header, to end it now. **Send break** asks
again at once, also in an open session. Old logs stop being
deleted at once, an open Files tab stops running the checksum command of a
definition you took back, and an open telnet or serial session gives no
further login answer by it. If the approvals cannot be read when its device
asks (another program holds the file), the session waits about 3 seconds for
them, then leaves the login to you and says why; so does one you open or
reconnect at such a moment. An answer you gave for this tab or session only
is not in the list; it goes with the tab.

## Raw TCP and line options

Set a host's **Default protocol** to **Raw TCP** (`protocol: raw`) for a
terminal server's raw port, or any device that speaks plain bytes on a TCP
port. A raw session carries the bytes as they are in both directions: it
negotiates nothing (no telnet options, no window size or terminal type, no
timing probes) and a `0xFF` byte is just a byte. There is no default port, so
set the host's **Port**; a raw host without one cannot connect. Everything
crosses the network in the clear, so the header says **Unencrypted**, as for
telnet. A raw session goes through the host's SSH jump host like a telnet one
does: only the leg from the jump host to the device is in the clear.

A raw host takes no login answers: the device's prompts are yours to answer,
whatever **Answer the login** says. It has no break of its own
([Break](#break)), and jobs and the Files tab leave it alone (see
[Jobs](jobs.md) and [Files](files.md)).

Two settings, for telnet and raw hosts, are in the host editor and can be
set on a folder like the others:

- **Enter sends** (`enter_sends`): `crlf` or `cr`. Unset, a telnet host sends
  CR LF (as it always did) and a raw host a bare CR, which is what most raw
  console ports want. Over telnet, `cr` goes out as CR NUL (RFC 854: a bare
  CR); over raw it is a single CR. A CR LF typed or pasted right after each
  other still counts as one Enter over telnet; a raw session passes the LF
  on.
- **Local echo** (`local_echo`): `auto` (the default), `on` or `off`. Whether
  the session shows what you type itself. `auto` is telnet's rule (it echoes
  until the device offers to echo, which also masks a password) and, on a raw
  host, never echoes: a raw port does not negotiate, and its device echoes.
  Turn it `on` for a raw port that does not echo, and `off` for a telnet device
  that echoes without saying so, if you see everything twice.
  With `on`, the session header says **Local echo**, and what you type while
  the device's last line asks for a password (`Password:`, a line ending in
  `password ...:` or `passphrase:`, or, on a telnet host whose login is
  answered from its profile, the platform's own password and privilege
  questions) is neither shown nor logged; only the line end is. The
  platform's own questions count at the end of a line too, after a prompt
  or a refusal (`Bad token. Token:`), whether or not their pattern begins
  with `^`, and even when its definition comes
  from the workspace and you have not approved it on this computer: hiding
  what you type is then all it does, but a pattern that matches too much
  hides more than passwords, commands included. One that is very long or
  slow to match is left out until you approve the definition, and while the
  approvals kept on this computer cannot be read: once they can be, it counts
  again within a few seconds, in an open session too. Any other
  secret you type is shown and logged as typed, and so is a password the
  device asks for in other words, or one you type before the question is
  there. In `auto`, a device (or someone in the middle) that never offers to
  echo gets the same treatment.

Both apply to the next connection.

## Break

**Send break** in the session's menu interrupts a device's boot, to reach
ROMMON or a boot loader. What it sends depends on the session:

- **Serial**: a break on the line, held for a moment.
- **Telnet**: the BREAK command, which a console server turns into a break on
  the device's line.
- **SSH and raw TCP** sessions have no break of their own here (the SSH
  library the app uses cannot send SSH's break request). Set the host's
  **Break sequence** (`break_sequence`) to what your console server takes for
  one, and **Send break** types it. Its manual says which: an Opengear takes
  `~b` typed right after Enter, an Avocent ACS `~break`, unless someone
  changed it there. A raw TCP port often has none. Without a break sequence
  the entry is not in the menu.

The sequence comes from the workspace, which others may write, and it is
typed into the device exactly as if you typed it. So the first **Send break**
shows it, control characters written out, and asks: **Always send** approves
that text on this computer, **Send in this tab** holds for the tab and its
reconnects, **Do not send** sends nothing. A changed text asks again, and so
does one you [took back](#taking-an-approval-back). One
with a line break or another control character is asked about in each tab.
A sequence is never sent, and the terminal says why, when an anti-idle text
would not be (see
[Commands that take a device down](#commands-that-take-a-device-down)): when
it runs a guarded command, also only once it is typed again or once the
console server took its escape out of it; when it holds a key that brings
back earlier text, or a control key with which its letters could make a
guarded command; or when the host's `encoding` cannot hold it. Nor is it sent
when it could make one together with the host's anti-idle text, in any order
(`re`, with an anti-idle text of `load` and Enter): the two are read by the
same rules, as one text, also when you said no to the anti-idle text. Then
change the anti-idle text (`anti_idle_send`): Enter or a blank goes with every
sequence above, and so do `show clock`, `show version` and `show users` with
Enter. A key that may take letters away, as an arrow or a backspace alone,
often does not. The two may hold 16 control keys, tabs and marks (`;`, `&`,
`|`, `?`) between them; with more the sequence is not sent.

The session takes the host's sequence when it connects: after a change,
reconnect the tab.

It counts as typing: it stops a paste being sent, a snippet's steps or a
script's hold on the session (and is then not sent itself: press it again),
waits for the end of a file transfer, and stands in the session log where the
device echoes it. It goes to this session only, also in the multi-send group.

## Telnet over TLS

Console servers often offer telnet inside TLS (`telnets`, port 992). Turn on
**Telnet over TLS** (`telnet_tls: true`) on the host, or on its folder, and
keep its protocol telnet. The default port is then 992; set the **Port** if
the console server uses another. Telnet then runs as usual inside the
encrypted connection, so the header no longer says **Unencrypted**, and it
goes through the host's SSH jump host like plain telnet (the TLS connection
runs inside the SSH channel to the device).

The device's certificate is checked before anything is sent:

- It must be signed by a certificate authority this computer trusts and be
  for the host's address as the workspace writes it (a name, or an IP
  address the certificate lists).
- **TLS CA file** (`tls_ca_file`) names a PEM file of your own certificate
  authorities, for console servers whose certificates a private authority
  signs: only those authorities are trusted for the host then. A relative
  path is read from the workspace folder and must stay in it, so the file
  can live in the workspace beside the hosts; a file on a network share is
  refused. The first time it is used, and again whenever its contents
  change, a card shows its path, its hash and the authorities in it:
  **Approve and remember**, **Use once** or **Cancel**. A certificate you
  remembered for the host still wins over the file.
- A self-signed certificate, or one from an authority you did not name,
  shows a card over the pane: **Untrusted certificate for** the host and
  port, why it is not trusted, and its SHA-256 fingerprint. Compare the
  fingerprint with the device's (on the console server, or with
  `openssl x509 -noout -fingerprint -sha256`). **Trust and remember** keeps
  it for that host and port; **Trust once** connects this time only;
  **Cancel** does not connect.
- A remembered certificate that changes is refused: the session ends with
  both fingerprints. If the device was given a new certificate, check it,
  remove the host's line from the `known_certificates` file in the app's
  data folder, and connect again.
- Anything else wrong with a certificate an authority signed (another name,
  expired) refuses the connection with the reason. There is no switch to
  ignore certificate errors. See [Trust](../trust.md#telnet-over-tls).

Old console servers may not get that far. The app refuses these, says so,
and has no setting to allow them:

- A certificate with an RSA key under 2048 bits. It is refused without a
  question, also when you trusted it before.
- A certificate that is not X.509 version 3, as very old tools made them.
- A device with only TLS 1.1 or older, or with TLS 1.2 and only RSA key
  exchange (`AES128-SHA` and the like): TLS 1.2 needs ECDHE.

Give the device a new certificate, or update it. If it has an SSH port, use
that instead.

If you can do neither, a [proxy command](#proxy-commands) can speak TLS in
the app's place, with OpenSSL on this computer. Turn **Telnet over TLS** off
for the host, set its **Port** to the device's TLS port, and set **Proxy
command** to:

    openssl s_client -quiet -verify_quiet -connect %h:%p

Write `[%h]:%p` for an IPv6 address.

**This does not check the certificate**: anyone on the path to the device
could stand in for it and read the password you type. To accept only the
device's own self-signed certificate:

1. Save the certificate to a PEM file and compare its fingerprint with the
   device's.
2. Put `-verify 1 -verify_return_error -CAfile` and the file's full path
   before `-connect`.

This check also refuses a certificate that has expired. If the certificate
has an RSA key under 2048 bits, or the device stops at TLS 1.0 or 1.1, also
add `-cipher DEFAULT@SECLEVEL=0`, which lets weak encryption through.

The header says **Unencrypted**, as the app cannot see the TLS. This was
tried with OpenSSL 3.0 on Linux, against OpenSSL's own test server and not a
real console server.

## Old equipment

Devices that speak only old SSH algorithms need the **Legacy crypto**
setting. [Legacy crypto](legacy-crypto.md) explains what it enables and what
the app shows when negotiation fails.

### Keys of the terminal type

The `terminal_type` setting of a host (`xterm-256color` by default) is what
the session tells the device it is, and the keys follow it. `xterm-256color`
and `xterm` send what the terminal does. For the others, the function keys,
Home, End, Insert, Page Up, Page Down and the keypad send what that type's
terminfo entry has, so a device that reads them by that type understands
them:

| Key                | `vt100`                       | `linux`                           | `ansi`                  |
| ------------------ | ----------------------------- | --------------------------------- | ----------------------- |
| F1 to F4           | `ESC O P` to `ESC O S`        | `ESC [ [ A` to `ESC [ [ D`        | as the terminal         |
| F5 to F10          | `ESC O t u v l w x`           | `ESC [ [ E`, `ESC [ 17~` to `21~` | as the terminal         |
| F11, F12           | as the terminal               | `ESC [ 23~`, `ESC [ 24~`          | as the terminal         |
| Home               | as the terminal               | `ESC [ 1~`                        | `ESC [ H`               |
| End                | as the terminal               | `ESC [ 4~`                        | as the terminal         |
| Insert             | as the terminal               | `ESC [ 2~`                        | `ESC [ L`               |
| Page Up, Page Down | as the terminal               | `ESC [ 5~`, `ESC [ 6~`            | as the terminal         |
| Delete             | `ESC [ 3~` (see `delete_key`) | the same                          | the same                |
| Arrows             | as the device set cursor keys | as the device set cursor keys     | always `ESC [ A` to `D` |

"As the terminal" means the type's terminfo has no entry for the key, so it
sends what `xterm` does, with its modifiers. Where the type has an entry,
Shift, Ctrl and Alt do not change what the key sends, as on the real
terminals.

The keypad sends its own sequences only on a `vt100` host, and only while
the device has turned application keypad mode on (a menu program does, with
`ESC =`): the digits send `ESC O p` to `ESC O y`, Enter `ESC O M`, `+` and
`,` the VT100's comma `ESC O l`, `-` `ESC O m` and the period `ESC O n`. On
every other type, and with the mode off, the keypad types its characters.
The mode is the one of the terminal you type in.

The keys are looked up for each session on its own, so in a multi-send group
each member gets the bytes of its own terminal type. A session keeps the
type its host had when it connected: a change to `terminal_type` applies the
next time it connects. Only SSH and telnet sessions announce a type; a local shell
and a serial line send what the terminal does, the keypad included. The Backspace key stays the
`backspace` setting's and Delete the `delete_key` setting's, on every type.

## Limits

- Quick connect has no keepalive, anti-idle, encoding or port-forward
  settings: they come from a host, so use **Save as host...** and edit it.
  A duplicate of a quick session cannot be saved as a host, nor can one
  while no workspace is open.
- Telnet and raw TCP send everything, passwords included, in the clear. Behind a jump
  host it goes through the jump host's SSH connection, so only the leg from
  the jump host to the device is in the clear; the **Unencrypted** marker
  stays on. Snippet jobs and config backups reach telnet hosts behind a
  jump host the same way ([Jobs](jobs.md#telnet-hosts)); scripts still do
  not.
- Session logs are plain text and not encrypted. They can hold secrets a
  device prints.
- A session cannot move to another window while it is connecting, while a
  question is open on it, while a paste is still being sent or while a file
  transfer runs on it. A tab dragged then stays, and the app says why.
- Only a session's tab can be dragged to another window, not a Files tab, an
  editor or another view, nor a closed tab of a restored layout before you
  connect it.
- A tab is dragged out once the pointer is past the window's edge. A maximized
  window on a single monitor leaves no such place, and another window of the
  app lying on top of this one is not a place to drop on: use the tab's menu
  there.
- On Linux with Wayland, the desktop does not tell the app where the pointer
  is while you drag. So the other window does not outline its tabs before
  you let go, and the desktop chooses where a new window opens.
- **Stop** on a paste holds back only the lines not yet handed to the
  connection. An SSH channel can take up to about 2 MiB before it waits for
  the device, and a TCP socket or a serial driver buffers some more, so a
  device that buffers a large window can receive nearly a whole paste within
  seconds, and then Stop holds back little. Lines the connection took still
  reach the device and run. For a paste you may need to stop, set a **Paste
  line delay (ms)** or **Paste waits for the prompt (s)** on the host.
- Port forwards share the terminal's connection: while the terminal is
  paused (its window cannot keep up with the output), they pause with it;
  open them [without a terminal](#port-forwards-without-a-terminal) to keep
  them apart. A duplicate or a
  second channel of a session opens none. A device's connection for a remote
  forward is matched by the port and address it listens on, as the device
  names them; a device that names its address differently than it was asked
  has its connections refused. Remote forwards to a Unix socket and remote
  SOCKS (`ssh -R port` alone) are not supported.
- [X11 forwarding](#x11-forwarding) has been tried on Linux, and on Windows with
  VcXsrv. There is no built-in X server.
- Session windows have been checked on Windows, and on Linux with XFCE: a
  session moves to a window of its own and back. Other Linux desktops have not
  been tried.
