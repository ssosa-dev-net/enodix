Fixed

- Save in the file editor no longer overwrites a change made on the device
  while the save waited behind other transfers. It looks at the file again
  when its turn comes, and over SFTP once more just before it replaces the
  file, and asks as it does for any other change [525].
- A file that changed on a device that cannot rename files is saved after
  **Overwrite** and **Write directly**. The two questions used to follow each
  other without end, and nothing was saved [525].
