Security

- With **Lock when the computer locks or sleeps** on, the vault is locked
  also when an unlock is still running as the computer locks. That unlock
  used to finish afterwards and leave the vault unlocked on a locked
  computer; it is now refused, and the app asks for the master password
  again [615].

Fixed

- After you start a locked vault over, a key passphrase that you ask the
  app to remember until it closes is remembered. Until now it was asked for
  at every login until the app was started again [615].
