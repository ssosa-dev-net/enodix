Security

- On Linux, another local user can no longer hang the system ssh tab with a
  file planted in the shared temporary folder: the tab's private folders
  are made in your runtime folder (or `~/.cache`), the clean-up of what a
  crash left looks only at your own folders and opens nothing but regular
  files, and the ssh client is started by its full path found on the `PATH`,
  never from the current folder [356].

Fixed

- On Linux, a keyring that starts after the app (a desktop still logging
  in, a slow start of the Secret Service) is found without a restart: the
  keychain is looked for again when the Credentials view opens and when a
  credential is next needed. A data folder that is a link to a folder others
  can open is now reported at start instead of being left as it is without a
  word [356].
