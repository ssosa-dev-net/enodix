New

- On Linux, profiles and named secrets go into your desktop's keychain, the
  Secret Service (GNOME Keyring, KWallet), when the vault is off, as they go
  into Credential Manager on Windows. Where no Secret Service answers (a
  headless or SSH session, WSL), the Credentials view says so and why, and
  the vault stays the only store. The app never asks for the keyring's
  password: while it is locked, saving or reading a profile is refused with
  a note to unlock it in your desktop. `enodix-cli` finds the keychain the
  same way [97].

For contributors

- Linux CI runs the tests with a GNOME Keyring of its own under
  `dbus-run-session`, so the keychain tests run there against a real Secret
  Service; `npm run test:linux` does the same when `gnome-keyring-daemon` is
  installed [97].
