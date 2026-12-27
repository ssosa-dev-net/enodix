New

- Installed copies from this version on also trust a spare update key, kept
  offline: if the release key is ever lost, they can still update themselves
  [175].

For contributors

- A release can be built with the public half of a spare update key
  (`src-tauri/updater-spare-key.pub`): copies built with it also install a
  release signed with that key, should the release key be lost or leak.
  `docs/dev/spare-update-key.md` says how to make and use it, and
  `npm run update-key:check` tells which of the two a key file is [175].
