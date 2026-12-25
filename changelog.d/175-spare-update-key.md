For contributors

- A release can be built with the public half of a spare update key
  (`src-tauri/updater-spare-key.pub`): copies built with it also install a
  release signed with that key, should the release key be lost or leak.
  `docs/dev/spare-update-key.md` says how to make and use it, and
  `npm run update-key:check` tells which of the two a key file is [175].
