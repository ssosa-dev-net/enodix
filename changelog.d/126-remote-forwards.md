New

- A host's `forwards` can hold remote forwards (`R 8080:80`, as
  `ssh -R`): the device listens on its side and each connection it takes
  reaches a service through this computer (this computer itself unless the
  forward names another host). A workspace's remote forward opens only
  once you approve it on this computer, in the session's pane before the
  login, which shows where the device listens and exactly what it reaches:
  for the session, or always for that forward of that host (kept in the
  app's data folder, never in the workspace). Connections the device sends
  for anything else are refused, and all close with the session [126].
