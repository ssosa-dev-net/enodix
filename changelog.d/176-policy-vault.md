New

- An administrator can require the vault for saved logins, with
  `vault: required` in the policy. Logins already in Credential Manager or the
  keyring are then listed but not used until the user turns the vault on, which
  moves them in; it cannot be turned off again. Scheduled runs cannot use the
  vault, so they do not run under this rule [176].
- `vault_lock_minutes` in the policy is the most minutes without input before
  the vault locks: a user can choose fewer. `vault_lock_with_computer: required`
  locks it whenever the computer locks or sleeps [176].
