New

- **Port forwards** on an SSH host (its context menu, its details, the
  command palette) opens the host's port forwards in a tab of their own,
  with no terminal and no shell on the device. It asks what a terminal
  asks before a forward opens, lists each forward with its state and how
  many connections it carries, stops and starts them one by one, and closes
  every port with the tab. A lost connection says why and is made again
  only when you ask [126].

Fixed

- A terminal that reconnects with a password you typed asks before it sends
  it to a changed address also when the host was renamed or moved in the
  app since: it was sent there without asking [126].
- The question about a changed address goes through for a password you typed
  on a host that has a credential profile too: **Send it there** was refused
  every time. The yes keeps only what the question showed [126].
