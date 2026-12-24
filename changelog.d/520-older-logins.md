Fixed

- An older login no longer replaces a newer one without a word. When a vault
  file comes back (a restored backup, a synced folder) and the system's
  keychain has another value for one of its logins, the app asks after the
  unlock which one to keep, and uses and deletes neither before you choose. If
  the keychain cannot be read then, it says so and uses none of the vault's
  logins until it can, or until you say so [520].
- **Start over** beside such a vault file leaves the logins that the system's
  keychain has of its own. It deleted them with the vault [520].
- With two copies of the app on one vault, a password saved in one is used by
  the other at once, and changing only the username of a profile there no
  longer brings the old password back [520].
- When turning the vault on fails, the app uses the keychain at the next start,
  as it did before. It used to say that the vault file was missing and refuse
  every stored login [520].
- A login deleted or renamed after turning the vault on was cut short does not
  come back at the next unlock [520].
- Locking the vault takes effect at once, also while its file is on a share that
  does not answer [520].
