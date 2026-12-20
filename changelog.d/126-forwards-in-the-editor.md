New

- Port forwards are added, changed and removed in the host editor (and a
  folder's details): an inherited one is shown with where it comes from and
  can be turned off for the host, and what the app refuses (a port out of
  range, an address the workspace does not allow) is shown under the form.
  A host can also have forwards of your own, kept on this computer only and
  never in the workspace: a session opens each without asking while the
  host is reached as when you added it (its address and port, jump hosts,
  proxy, credential profile and legacy crypto); otherwise it asks, until
  you keep it for where the host is now. The forwards list marks them as
  yours [126].

Changed

- The host a local forward (`L`) reaches must be written with letters,
  digits, `.`, `-` and `_`, as a remote forward's already was: a name with
  another character is a problem of the file [126].
- A forward in a host's or folder's file that cannot be used is left out
  alone and named among the workspace's problems; the file's other
  settings (a folder's jump host, credential profile, proxy) still count.
  Before, the whole file's settings were dropped, or the host not loaded
  [126].
