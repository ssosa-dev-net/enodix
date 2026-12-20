Security

- "Always open this forward" and "Always forward to this host" (agent
  forwarding) now cover the workspace only in the folder they were said
  in: a copy of the workspace in another folder, with the same id, asks
  again about each of its forwards (local, dynamic and remote) and about
  forwarding the agent. Answers kept before this ask once again; the old
  ones stay in the file [126].

Fixed

- A forward in a host's or folder's file that cannot be used, left out as a
  problem, still turns off a forward of its name set in a folder above,
  rather than letting that one open in its place; and saving the other
  forwards in the editor no longer deletes it from the file [126].
