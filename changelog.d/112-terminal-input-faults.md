Fixed

- A paste into a host whose `encoding` cannot hold one of its characters
  is no longer sent with a `?` (the help key on most network command
  lines) in its place: nothing is sent, and the terminal names the
  characters. A paste dropped because the session closed now says so on
  the terminal instead of vanishing, and Alt+click no longer sends arrow
  keys that edit the device's command line [112].

For contributors

- xterm.js and its addons are pinned to exact versions, and a test fails
  when the installed one lacks the private fields the app reads to tell
  typed keys from the terminal's replies [112].
