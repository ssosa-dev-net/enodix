Changed

- A copy of the app started with a data folder of its own (`ENODIX_DATA_DIR`: a
  portable copy, a separate profile) now has saved logins of its own in the
  keychain. The first start with a data folder used before, on each computer,
  copies the logins of the workspaces used there; the installed app keeps its
  own. From then on a login changed or removed in one is not changed or removed
  in the other, and a new data folder starts with none. The install guide says
  what copies on one computer share [519].
- `enodix-cli clear-keychain`, and uninstalling with your data deleted, leave
  the logins of such copies. Run with `ENODIX_DATA_DIR` set to a data folder it
  removes that folder's own, and only those; for a folder that has none, or was
  moved or copied and not started with since, it now removes nothing and fails,
  where it removed the installed app's before [519].

Fixed

- Turning on the vault in a copy with a data folder of its own no longer takes
  the installed app's logins out of the keychain, and neither does unlocking it
  later. When the keychain holds logins of the installed app, the form says how
  many and asks whether to leave them there (as it starts) or to move them into
  the vault too [519].
