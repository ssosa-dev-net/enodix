Security

- An anti-idle text with a control key is never sent, nor asked about, when
  its letters could make a guarded command: `load`, `^A` and `re` run
  `reload` on a device that edits its command line as Emacs does, and so do
  `re`, `^]` and `xload`. Nor is one that makes a guarded command once a
  console server took its escape out of it (`~breload`). The same goes for a
  break sequence [136].
- A platform definition adds at most 1000 commands to the command guard
  (`guarded_commands`), each of at most 256 bytes. With more it is reported
  and not used, and the first 1000 stay guarded: a shared workspace could
  make the app slow with them [136].

New

- **Send break** works over SSH and raw TCP to a console server: set the
  host's new **Break sequence** (`break_sequence`) to what the console
  server takes for a break, such as `~b`, and the menu and a key mapped to
  Break type it. As the workspace may be written by others, the app shows
  the text and asks before it first types it, and never sends one that runs
  a guarded command, by itself, typed again or together with the host's
  anti-idle text, in any order; it then says to change that text. A sequence you always send is in the
  approvals of Preferences, and asks again once you take it back. A
  reconnect takes the sequence the host sets then [136].
