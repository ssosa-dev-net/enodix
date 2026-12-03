Security

- The vault can be locked again while the app runs: **Lock** in the status
  line or in the palette, or by itself after a number of minutes without
  input, set under Preferences, Security (off as it starts). Locking wipes
  the master key, the profiles and secrets read from the vault, the key
  passphrases remembered until the app closes, and the passwords kept to
  log in again later (session reconnects, telnet and serial login answers
  and the backup on login included, the job pre-flights on screen,
  Files tabs on devices with SCP only) from memory, and the credential
  agent answers that the vault is locked. Open sessions stay connected; a
  reconnect whose login is stored asks for the master password first, one
  whose password was typed asks for it again. A job already running
  finishes its hosts, and `enodix-cli tunnel` chains keep what they read
  until they end. Locking when the computer locks or sleeps is still to
  come [96].
