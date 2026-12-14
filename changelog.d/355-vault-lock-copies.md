Security

- Locking the vault now ends a session or Files tab that waits at its
  host-key, key passphrase or login question card with a stored login to
  send afterwards, and a telnet or serial session answers no login
  question after it ("the vault was
  locked while the login waited for you"), and a key passphrase given after
  a lock, or while the vault stays locked, is not remembered. Remembered key
  passphrases are forgotten when the computer locks or sleeps even with the
  vault off. Every in-memory copy of a profile, secret or login is
  overwritten when the app lets go of it, a telnet or serial session drops
  its login answers once its login watch ends, and a lock during an unlock
  keeps the vault locked [355].

Fixed

- The window no longer waits while the vault derives its key on unlock or
  on a password change. When the app cannot hear the computer lock
  (no system bus or logind as it starts, Windows refusing its notifications
  after login, macOS), Preferences, Security says so beside "Lock when the
  computer locks or sleeps" and offers the lock after minutes without input,
  and the watcher keeps trying instead of giving up [355].
