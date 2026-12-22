Security

- An anti-idle text with a key that moves the cursor or edits inside the
  line is never sent, nor asked about, when its letters could make a guarded
  command: `load`, `^A` and `re` run `reload` on a device that edits its
  command line as Emacs does. The same goes for a break sequence [136].

New

- **Send break** works over SSH and raw TCP to a console server: set the
  host's new **Break sequence** (`break_sequence`) to what the console
  server takes for a break, such as `~b`, and the menu and a key mapped to
  Break type it. As the workspace may be written by others, the app shows
  the text and asks before it first types it, and never sends one that runs
  a guarded command, by itself, typed again or together with the host's
  anti-idle text, in any order. A sequence you always send is in the
  approvals of Preferences, and asks again once you take it back. A
  reconnect takes the sequence the host sets then [136].
