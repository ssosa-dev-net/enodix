Fixed

- A question that a session asks by itself (a device's login, a host key, the
  master password for a reconnect, an approval) leaves the keyboard alone
  while you type in another pane or in a field of the window. The rest of a
  password for one device could go to another one that had just connected
  [653].
- Going to a tab that waits for an answer puts the keyboard in its question,
  and so does closing a dialog that was over it. Before, you had to click in
  the question first, and what you typed for a snippet's variable could go to
  the device [653].
- A host key question left open in one tab no longer keeps the keyboard from
  the next tab, where Enter could still have trusted the first host [653].
