Fixed

- On Windows, turning the vault on no longer fails with "1 profile and 0
  secrets are still there after being removed" when another program looks
  into Credential Manager at the same moment. Windows can then undo a
  removal: enodix now looks again a moment later and removes again, for a
  few seconds, and still says so when an entry really stays. Starting over
  after a forgotten master password and `enodix-cli clear-keychain --yes`,
  which the uninstaller runs, make the same check [464].
- `enodix-cli clear-keychain --yes` fails when logins are still there after
  it ran, which it did not look at before. It goes on to the names enodix
  had in earlier versions, and says for each name how many are left [464].
- Turning the vault on or off deletes the vault file only once a later look
  finds every login in the keychain. When the keychain stops answering
  halfway, the vault is kept, with everything in it [464].
- Starting over after a forgotten master password keeps a login that another
  copy of enodix saves at that moment, and says so [464].

For contributors

- The tests that list Credential Manager themselves take turns with the
  app's calls: a list out of turn is enough to make Windows undo another
  process's save or removal. The sweep of old test entries goes on after one
  it cannot remove [464].
