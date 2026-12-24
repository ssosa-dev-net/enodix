Fixed

- An older login no longer replaces a newer one without a word. When a vault
  file comes back (a restored backup, a synced folder) and the system's
  keychain has another value for one of its logins, the app asks after the
  unlock which one to keep, and uses and deletes neither before you choose
  [520].
- With two copies of the app on one vault, a password saved in one is used by
  the other at once, and changing only the username of a profile there no
  longer brings the old password back [520].
- When turning the vault on fails, the app uses the keychain at the next start,
  as it did before. It used to say that the vault file was missing and refuse
  every stored login [520].
