For contributors

- On Linux the tests that open the keychain run one at a time: GNOME's
  keyring daemon can abort when several programs connect at once, and every
  keychain test after that failed with "the keyring is locked". If the
  daemon still goes away during CI's tests, the step says so [255].
