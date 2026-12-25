Fixed

- A workspace on a network share did not show a colleague's change on Linux
  until something else in it changed. The app now compares the files' times
  on a share about once a minute, and when you come back to its window [543].
