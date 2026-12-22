Fixed

- On Windows, turning the vault on no longer fails with "1 profile and 0
  secrets are still there after being removed" when another program looks
  into Credential Manager at the same moment. Windows can then undo a
  removal: enodix now looks again a moment later and removes again, for a
  few seconds, and still says so when an entry really stays. Starting over
  after a forgotten master password and `enodix-cli clear-keychain --yes`,
  which the uninstaller runs, make the same check; `clear-keychain` made
  none before [464].

For contributors

- The tests that list Credential Manager themselves take turns with the
  app's calls: a list out of turn is enough to make Windows undo another
  process's save or removal [464].
