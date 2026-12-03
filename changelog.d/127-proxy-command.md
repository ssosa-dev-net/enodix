New

- Reach a host through a proxy command: set the host's or a folder's
  **Proxy command** (`proxy_command`, such as `ssh -W %h:%p bastion` or
  `nc %h %p`), a program on this computer that carries the first
  connection over its input and output, with `%h`, `%p` and `%r` for the
  host, port and user. It is an alternative to `proxy` (a file sets one or
  the other) and carries sessions, the Files tab, jobs and script tunnels.
  It never runs in a shell: the app splits it into a program and its
  arguments, and refuses shell characters. It runs only once you approve
  that exact program and those arguments on this computer (**Run once**
  for the tab, **Always run** remembered outside the workspace); a change
  asks again, and jobs, script tunnels and quick connections never ask.
  It runs with no window, ends with the session or at the connect timeout,
  and a failing command's error output is shown in the session's error.
  The system ssh tab refuses a host with one and no jump host [127].
