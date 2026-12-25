Fixed

- The window no longer stands still while an edit of the workspace is
  written. On a slow file server a save, rename, move or delete can take
  seconds: terminals, search and typing now go on meanwhile. Edits are still
  made in the order you make them, and connecting to a host or planning a job
  waits for the edits made before it. Closing the app waits, up to 15
  seconds, until they are written, and the app stays open if one fails
  meanwhile, a rename in a dialog for example [494].
- Nor does it stand still for the other files the app reads and writes: a file
  to import, hosts or a scrollback saved to a file, the preferences, a kept
  job run that is searched, compared or copied, the workspaces whose folders
  are looked for, and the tabs and layouts kept for the next start [494].
