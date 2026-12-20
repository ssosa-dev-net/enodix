Security

- `enodix-cli` honours `ENODIX_KEYCHAIN_PREFIX` and
  `ENODIX_FORMER_KEYCHAIN_PREFIXES`, its tests' keychain names, only when
  it is run with `--test-run`, as the app does with `--smoke`, and then
  says on standard error that a test prefix is in use. Set without it,
  they are ignored, with a warning on standard error, and the app's own
  keychain entries are read; `clear-keychain` refuses to run. This narrows
  how a wrapper that sets these variables can point scripts and the Nornir
  plugin at logins planted under another name; it does not close it, since
  `ENODIX_DATA_DIR` (a data folder whose credential agent is its own
  process) and `ENODIX_CLI` (the Python package's binary) are still
  honoured [98].
