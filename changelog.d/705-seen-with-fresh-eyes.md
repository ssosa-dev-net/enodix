New

- A right-click in the terminal opens a short menu: **Copy**, **Paste**,
  **Select all** and **Search**. Right-click paste, if you turned it on, stays
  as it was [705].
- **Ctrl+K** takes an address that is none of your hosts' and opens Quick
  connect with it; its hosts show their environment [705].
- The CSV import says when a new row has the address of a host you already have
  under another name [705].

Changed

- A host's config history opens on what the newest version changed, at the
  first change; **Full text** shows the whole configuration [705].
- The terminal's search starts at the prompt and goes up: **Enter** for the
  match before, **Shift+Enter** for the one after [705].
- The question about a host key names the host of your workspace it is about,
  a jump host on the way too [705].
- A job's tab names the snippet and shows the lines each host gets before you
  press Next; its time limits and error rule are folded away. A host that will
  be refused says so in the list [705].
- A closed session has a **Reconnect** button beside "Press Enter to
  reconnect", and its environment's line turns grey [705].
- Of several panes, the one with the keys has a frame round it in every
  environment, in production's red only for production [705].
- Dates in jobs, runs, files and backups are all written the same way, as
  2026-12-27 05:55:04 [705].

Fixed

- Highlighted words read well in every theme: some of the known colour schemes
  have a red or green too faint for small text [705].
- Highlights no longer sit on the wrong words for a moment after a pane
  changes its size [705].
- The last line of a terminal was cut off in some window sizes [705].
- In a narrow pane the header keeps the host's name and gives up the rest
  first, and in a small window with a larger **Interface size** the close
  button stays in the window [705].
- After choosing a theme in the palette, the keys go back to the terminal
  [705].
- After a first login, closing the tab showed that login's form again, although
  it was saved [705].
- The shown tab stays in sight when its pane gets narrower [705].
