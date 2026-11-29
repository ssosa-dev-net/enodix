Security

- Moving to the new identifier never leaves a saved login, the vault or a
  trusted host key in two places or in none: logins are copied and read
  back before the old entries go, files are renamed rather than copied,
  and a move cut short or failed is finished or put back at the next
  start. No step writes over a file: a name found under both names is
  kept in both and reported. Once everything has moved, a start only goes
  forward, so the logins and the data never end up under different names.
  A data folder that is a link to another drive is not moved but used
  where it is [185].

Changed

- The app's identifier is now `dev.enodix.enodix` (it was `dev.enodix.app`,
  an ending macOS reserves for app bundles; the new one ends in a part of
  its own, as Flatpak and D-Bus names want). The first start of this
  version moves your data folders and your saved logins in Windows
  Credential Manager to the new name, before it shows anything: settings,
  the vault, known host keys, workspaces, logs, job results, config
  backups and the Python environment. Each login is read back under the
  new name before the old one is deleted, a move cut short is finished at
  the next start, one that fails is put back and tried again, and Linux
  keeps the folder's permissions. Each old folder is replaced with a short
  note saying where the data went, so an older version started afterwards
  cannot begin again with no settings. If something looks missing, the
  install guide says where to look. `enodix-cli` finds the data under
  either name, and `clear-keychain` and the uninstaller remove what is
  under every former name [185].
