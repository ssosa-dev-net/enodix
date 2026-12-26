New

- X11 forwarding: the windows of graphical programs on a Linux or Unix server
  can open on your own screen. It is off unless a host or folder turns it on
  (`x11_forwarding: limited` or `full`), asks on your computer before the
  login, and shows a marker with **Stop** while it is on. `limited` keeps the
  server out of your other windows, though it can still read what you copy;
  `full` has no limits and asks in every tab. It needs an X server on your
  computer, such as VcXsrv on Windows. An administrator's policy can forbid it, or
  `full` alone [687].

Security

- A device can no longer open an SSH channel of a kind that only a client may
  open. Such a channel led nowhere, but it was accepted and used memory
  [687].
