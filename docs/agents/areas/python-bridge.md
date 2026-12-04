# Python bridge

`python/`, the `enodix` package and its Nornir inventory plugin.

- `python/` — the Python bridge (#50): the pure-Python package `enodix`
  (3.10+, no dependencies; extra `nornir`), user doc `python/README.md`. The
  Nornir mapping below is the one piece of behaviour outside the core (an
  adapter: the core's export and logins are the data). It only runs the
  headless binary (`_cli.py`: `find_cli` = `ENODIX_CLI`
  (must be a file, else `CliNotFound`), else Windows
  `%LOCALAPPDATA%\<productName>\enodix-cli.exe` (NSIS `currentUser`
  default; a custom install dir is not found), else `PATH`; `run` checks
  `format` 1, errors `EnodixError` / `CliNotFound` / `CliFailed { status,
reason }` with the binary's `error:` prefix stripped; stdin/terminal are
  the binary's, so a vault prompt works). Versions (#127):
  `compare_version(cli)`, called by `run` and `Tunnels` before the first
  use of each binary path in a process, runs `<cli> --version` (30 s, stdin
  closed) and, when `python_version(<its version>)` (the PEP 440 rule of
  `build-wheel.mjs`) is not `PACKAGE_VERSION` (`_build.VERSION`), warns
  once with `enodix.VersionWarning` (a `UserWarning`) naming the binary,
  both versions and what to install; nothing refused (the `format` check
  still decides); silent in the source tree or when `--version` fails.
  Dashes (#127): `values(...)` puts `--` before the positional values only
  when one starts with `-`, `option(name, value)` gives `--name=<value>`
  only then, so every command line an older binary understood is
  unchanged (an older one refuses the dashed ones, exit 2, and the version
  warning says why); `Tunnels` puts its `--port`s before the `--`.
  `enodix.inventory(ws, folder=|
filter=|hosts=)`, `credentials(ws, id)`, `secret(ws, name)` → value;
  `tunnels(..., ports=)`, `endpoint`, `Endpoint`, `Unreachable` and
  `host_key_options` are in `tunnels.md`.
  `enodix.nornir.EnodixInventory` (entry point `nornir.plugins.inventory`
  `EnodixInventory`; options `workspace`, `folder|filter|hosts`,
  `credentials` (default true), `tunnels`, `tunnel_ports` (#93),
  `allow_unchecked_host_keys` (#92: see below)),
  `build_inventory(export, logins, tunnelled, tunnel_failure,
tunnel_ports, allow_unchecked_host_keys)`: host
  name = host id, hostname = address, port/platform resolved (platform as
  written); groups = folder paths with the parent folder as parent group,
  group data `tags` (own) + `description`; host data = custom fields, then
  set built-in fields (win over custom), `tags` (effective), `enodix`
  (`id, name, folder, folders, settings, login, jump_hosts (ids),
jump_chain_error, behind_jump_host, withheld, custom`; `behind_jump_host`
  is also true for a host reached through a proxy, #127: `_tunnel.behind`
  counts an SSH host with the export's `proxy`, `_behind_any` a telnet or
  raw one, so neither is ever given its own address: in `_host` a host
  with the export's `proxy` and no listening tunnel (telnet or raw, a
  failed tunnel, `tunnels=False`) gets `hostname` and `port` `None`, no
  login and no connection options, `login_withheld` saying why, and is
  left out of the host-key warning; `test_tunnels.py` `ProxyTunnels`
  covers the three cases; a proxy command, part 2, exports as `proxy`
  "command <spec>", so the same code tunnels or withholds it with no
  change to the bridge); `tags`/`enodix`
  are reserved (and since #60 `tunnel`, `tunnel_error`, since #93 `ports` in `enodix`). Logins asked once per profile name (lower-cased) through
  `credentials` of its first host; any failure raises naming the host and
  profile (no partial inventory). Password → `username`/`password`; key →
  connection options `netmiko` (`use_keys, key_file, passphrase`),
  `scrapli` (`auth_private_key[_passphrase]`), `napalm` (`optional_args`
  same as netmiko); agent → `use_keys, allow_agent` (known limit, #122: the key an agent profile names and "only this key" are not passed on; paramiko tries every agent key); enable secret →
  `secret` / `auth_secondary`. Secrets never go into host data. **Login only where the key is checked (#92):**
  an SSH login goes into the connection options (`username`, `password`,
  extras) of `netmiko`, `scrapli` and, on `NAPALM_CHECKED_DRIVERS` (`ios`,
  `nxos_ssh`: Netmiko-based, `netmiko_args` passes `optional_args` on),
  `napalm`, always with `host_key_options`, and only for a host whose key is
  checked (`enodix.host_key_checked`: a tunnel, or `direct_host_keys`).
  `Host.username`/`password` are `None` for SSH hosts (nornir_paramiko,
  which hard-codes `AutoAddPolicy`, NAPALM junos (PyEZ `hostkey_verify=False`),
  `iosxr_netconf` and nornir_netconf, which uses `~/.ssh/known_hosts`, would
  all read them). No checked key (no trusted key, only a `@cert-authority`
  line, behind jump hosts and not tunnelled, a cli older than 0.7.0 with no
  `host_keys`) = no login at all and `enodix.login_withheld` (reason from
  `_withheld_reason`), one warning. `enodix.login_plugins` /
  `unchecked_plugins`. Telnet/serial keep the login on the host as before.
  Option `allow_unchecked_host_keys` (`_allowed`: `False`; `True` or host
  ids = the sentinel `@checkable`, expanded per host to netmiko, scrapli and
  napalm on a Netmiko driver; a mapping of host id or `*` to plugin names,
  e.g. `paramiko`, `netconf`; a str, a number, or a str of plugin names raise
  ValueError so a typo cannot turn it off; an id not in the inventory is
  warned about) puts the login (username and password; a key or agent login
  only the username for plugins other than the three) into those plugins
  without host-key options when they cannot check, and one warning, every
  load, names each `host (plugins)` as a man in the middle risk, a host that
  was not tunnelled too. `direct_host_keys` writes each name as given and in
  lower case, bare (scrapli looks the bare address up) and `[name]:port` off
  port 22 (paramiko). Tests: `test_host_keys.py`, `test_host_key_plugins.py`
  (plugins and drivers, naming, mistyped ids, bad values, old cli, CA,
  known-hosts lines read by paramiko and by scrapli, a scrapli session with
  the right key off port 22 and refused with a wrong one: skipped when
  scrapli is not installed, `npm run test:python` installs it); a Netmiko
  task refused with the wrong key and accepted with the right one;
  `BridgeTest.trust_device()`. scrapli keeps one key per host name (`SSHKnownHosts.lookup`: the last line
  wins), so a host with two trusted key types is checked against the last one
  in `host_keys` only and can fail on the type it negotiates (test
  `test_scrapli_keeps_one_key_per_host_name_the_last_line_wins`). A host on a
  NAPALM driver that does not check (`NAPALM_UNCHECKED_DRIVERS`) is named once
  per load in a warning (it got no NAPALM login). Not verified: NAPALM `nxos_ssh` (read in
  source), `junos`, `iosxr_netconf`, nornir_paramiko and nornir_netconf
  against a server (their behaviour is from their source), IPv6 and hashed
  entries end to end, scrapli 2026.x (the rewrite uses other option names). Hosts
  behind jump hosts (`behind_jump_host` = jump hosts or a broken chain, or
  since #127 a telnet host with a jump host: `_tunnel._behind_any`) go
  through tunnels (#60, below); a telnet one gets `tunnel_error` =
  `TELNET_REASON` (the binary's words, "…only SSH is tunnelled") and is in
  the warning even when no tunnel is opened (before #127 it was unmarked,
  with no error, unless SSH hosts behind jump hosts made the binary refuse
  it); `endpoint` says the same. Workspace problems are warnings too.
  PyPI: `.github/workflows/distribute.yml` uploads the wheel taken out of the
  release's portable zip (Trusted Publishing, environment `pypi`; 0.7.0 and
  earlier would be refused for the classifier `Framework :: Nornir`, not on
  PyPI's list: `CLASSIFIERS` in build-wheel.mjs must hold only listed ones,
  and `twine check` does not catch that). Metadata 2.1 with `Project-URL`s
  from `REPOSITORY`. Same file there as in the app, so the version warning
  is what keeps a PyPI install honest.
  Wheel: `scripts/build-wheel.mjs` (node, no Python: zip written by hand,
  fixed times, `RECORD` hashes) → `<dist>-<version>-py3-none-any.whl`,
  version = Cargo workspace version as PEP 440 (`-beta.1` → `b1`),
  `enodix/_build.py` (only in the wheel: `VERSION`, `PRODUCT_NAME` from
  `tauri.conf.json`, `CLI_NAME` from `crates/cli` `[[bin]]`); exports
  `wheelName`, `buildWheel`. `beforeBuildCommand` builds it into
  `target/release/python/`; the release installs it as `python/<wheel>`
  beside the app and puts it in the portable zip. Tests: `npm run
test:python` (`scripts/test-python.mjs`, NOT in `npm run check`: it
  needs Python and, once, the network): Python ≥3.10 from
  `ENODIX_TEST_PYTHON` / `py -3` / `python3` / `python`, else "SKIPPED"
  and exit 0; builds `enodix-cli` + the `test_ssh_server` example
  (debug), the wheel, a venv `target/python-test/venv-<x.y>` (nornir,
  nornir-netmiko, ncclient (#93) from the index, at the versions of
  `python/constraints.txt` and from wheels only, at every run (nothing is
  fetched when they are there); wheel force-reinstalled), then
  `unittest discover python/tests` from `target/python-test` (imports the
  installed wheel) with `ENODIX_CLI`, `ENODIX_TEST_SSH_SERVER`.
  `tests/support.py`: each test copies `tests/fixtures/workspace` (id
  `python-bridge-test`), sets its own `ENODIX_DATA_DIR` and a
  `enodix-test-<hex>` `ENODIX_KEYCHAIN_PREFIX`, starts the example with
  `0 --device 0 --credential-agent <data> python-bridge-test` and writes
  `devices/_folder.yaml` (profile `lab`, `cisco_ios`, the device port).
  The example's `--credential-agent <data folder> <scope>` serves
  `lab` (password + enable secret), `keys` (the device server's client key
  written to `<data>/client_key`, passphrase), `agent`, secret
  `netbox-token` from a `MemoryStore` via `AgentServer`, printed as
  `credential agent: <json>`; its "user" says yes to every question and
  writes a line per question into `<data>/agent-questions.txt`. The
  approval (#95, R5-1, `_cli.py`): outside a job (`ENODIX_AGENT_TOKEN`
  unset) every run is `enodix-cli --approval-from-stdin <command>` with
  the held approval (or an empty line) as `input`, and `keep_approval`
  pops `"approval"` from the answer into `_APPROVAL` (memory only; the
  tunnel writes the line to its stdin, then keeps it open). While none is
  held and no `credentials` / `secret` / `tunnel` run has come back with
  none (`_SETTLED`: no app, or nothing asked), those runs hold `_ASKING`,
  one at a time, so Nornir's threads make one question. In a job the
  option is never passed. `support.BridgeTest.setUp` clears `_APPROVAL`
  and `_SETTLED` (each test's agent is new). Tests: `test_inventory.py`
  `Approvals` (four threads, one question; the approval in no answer,
  environment or command line, only in `input`; a new script and a wrong
  approval asked again; a job sends none). The test shell now takes LF and CR LF as
  Enter too (Netmiko sends LF). `test_end_to_end.py`: `netmiko_send_command
show hostname` on `r-pass` (password) and `r-key` (key) through
  `InitNornir`. #127 tests: `test_find_cli.py` (`python_version`, a
  patched `PACKAGE_VERSION` warned once over two runs, the right one not
  at all, `values`/`option`), `test_inventory.py` `DashedNames` (folder
  `-old`, host `-spare.yaml` with its login, a workspace `-lab` by relative
  name, secret `-ro` looked for: status 1), `test_tunnels.py`
  `test_a_telnet_host_behind_a_jump_host_is_marked_and_says_why` (with no
  SSH host behind a jump host, then with one). Verified on Python 3.15 and 3.11 (not 3.10 itself); the
  agent profile is never used for a real login (it would use the user's
  agent). Not verified: Linux/macOS (no default location there: `PATH`),
  scrapli and NAPALM with these options, installing from the installed
  app's folder.

- Pinned Python libraries (#98). `python/constraints.txt` gives the exact
  version of every library the app's environment setup and
  `npm run test:python` install, and of everything they need, for every
  platform and Python from 3.10 (environment markers where a version
  differs). Both install with `--constraint python/constraints.txt
  --only-binary=:all:`: a library released without wheels for the Python
  in use fails at once instead of being compiled (lxml 6.2.1, released on
  2026-11-29 without Linux wheels, broke CI that way). The one exception
  is the app's `--no-binary=pyeapi`: NAPALM's pyeapi has only ever been a
  source package (pure Python; it needs no compiler). The core embeds the
  file (`python::CONSTRAINTS`, `include_str!`) and writes it into the
  setup step's private run folder. lxml is 6.2.0, the last version with
  wheels for CPython 3.10 to 3.15 on Windows and Linux. Refreshing: edit
  `python/constraints.in` (the libraries and their ranges, which match
  `Library::requirement`, its Nornir plugins and `scripts/test-python.mjs`)
  if one changes, then `npm run python:pins` (needs `uv`; `uv pip compile
  --universal`, wheels only but pyeapi) and commit both files; whoever
  bumps a library, or a lane that finds a pinned version with an
  advisory, runs it, in a pull request of its own whose CI proves the
  pins on both runners. Not done: hashes. pip takes no hashes in a
  constraints file, and a hashed requirements file would install every
  library whatever the user ticked.
