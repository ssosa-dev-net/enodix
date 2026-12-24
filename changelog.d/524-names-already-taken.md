Fixed

- Two downloads of the same name into one folder, such as `startup.cfg` from
  two switches, no longer replace each other. The second is saved with a
  number, `startup (2).cfg`, and its row says so. The same happens when a file
  with that name comes while a download runs, or when the file you agreed to
  replace changes meanwhile: nothing is replaced without your yes. A job that
  fetches files without **Replace** keeps to this too [524].
- An upload whose name is a folder's on the device no longer moves that folder
  away. It fails with "a folder with that name is there", and the folder stays
  where it is [524].
