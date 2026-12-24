Fixed

- A log folder on a disk or share that is slow to answer no longer holds up
  the opening of logged sessions, nor any other session: each log's file is
  now created in the background, and what the device sends meanwhile is
  written once the file is there. A session that closes first waits for it
  for 3 seconds, as it did for a slow write [492].
