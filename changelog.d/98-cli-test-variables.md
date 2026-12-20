Security

- `enodix-cli` honours `ENODIX_KEYCHAIN_PREFIX` and
  `ENODIX_FORMER_KEYCHAIN_PREFIXES`, its tests' keychain names, only when
  it is run with `--test-run`, as the app does with `--smoke`. Set without
  it, they are ignored, with a warning on standard error, and the app's own
  keychain entries are read, so a wrapper that sets them can no longer point
  scripts and the Nornir plugin at logins planted under another name.
  `ENODIX_DATA_DIR` is still honoured [98].
