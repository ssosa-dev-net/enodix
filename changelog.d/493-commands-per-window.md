Security

- Each window may now use only those of the app's commands that its own page
  needs.
  The window that shows a job run, for example, can no longer log in to a
  device, type into a session or change a host, even if somebody managed to
  run a script of their own in it. No window goes to another address or opens
  a window by itself either [493].

For contributors

- A new command of the shell must be named in `src-tauri/permissions/`, in the
  list of each window that calls it; two tests name what is missing. The smoke
  test's handles on a terminal are on the page only when the app runs with
  `--smoke` [493].
