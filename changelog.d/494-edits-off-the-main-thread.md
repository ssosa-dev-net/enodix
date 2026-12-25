Fixed

- The window no longer stands still while an edit of the workspace is
  written. On a slow file server a save, rename, move or delete can take
  seconds: terminals, search and typing now go on meanwhile. Edits are still
  made in the order you make them, and connecting to a host or planning a job
  waits for the edits made before it. Closing the app waits, up to 15
  seconds, until they are written [494].
