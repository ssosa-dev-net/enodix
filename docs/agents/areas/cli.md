# Headless binary

`crates/cli/`, the `enodix-cli` binary.

- `crates/cli/` — `enodix-cli`, the headless binary (#48). It has no window
  and needs no running app; like the shell it is a thin adapter over the
  core. Its command line is a contract that the Python bridge builds on:
  `enodix-cli inventory <workspace> [--folder <path> | --filter <name> | --host <id>...]`
  prints `inventory::export` as pretty JSON on stdout. The workspace is
  opened at `app_state::resolved_path`, so `root` is absolute. Each
  workspace problem also goes to stderr as
  `enodix-cli: warning: <file>: <message>`, and the exit status stays 0.
  Exit 1 with `enodix-cli: error: …` for a missing or unreadable
  workspace, or an unknown folder, filter or host. Exit 2 for a bad command
  line (unknown command, an option or value starting with `-` where none
  fits, a missing value, two kinds of limit, no workspace). A folder that
  is not a workspace (#131, `workspace::folder_kind` is `Other`: other
  things, no host file, no `_workspace.yaml`): checked before the fix, it
  was already only read, never written into (`Workspace::open` writes
  nothing; only the app's `prepare_workspace` does), and printed an empty
  inventory with each non-host YAML as a warning and nothing to say why;
  now also `enodix-cli: warning: <folder> is not a workspace: no host
  files and no _workspace.yaml there (nothing was written into it)`,
  exit 0 as before (an empty folder gets no such warning). Test:
  `a_folder_that_is_not_a_workspace_is_read_and_never_written_into`
  (every file and folder compared before and after). `tunnel` and
  `credentials` open alike and write nothing; they do not warn. Also `--help`
  and `--version`. Messages use `CARGO_BIN_NAME`. Values that start with
  `-` (#127; `main.rs` `END_OF_OPTIONS`, `option_and_value`,
  `option_value`, `unknown_option`): `--` ends the options of `inventory`,
  `tunnel`, `credentials` and `secret` (once; after it every argument is a
  value, `--port` too); every option also takes `--option=<value>` (any
  value but an empty one; `--port=` is checked as a port). `--folder -old`
  stays exit 2, its message naming `--folder=<value>`; an unknown option's
  names `--`. Nothing that worked before changed (old binaries refused
  `--` and `=` with exit 2). Tests: `values_that_start_with_a_dash_*`
  (inventory, a workspace `-lab` run from its parent), credentials
  `a_name_that_starts_with_a_dash_comes_after_a_double_dash` (secret `-ro`,
  host `-spare.yaml`), tunnel `it_takes_the_inventory_s_limits` and
  `a_command_line_it_does_not_understand`. Tests:
  `crates/cli/tests/inventory.rs` start the built binary
  (`CARGO_BIN_EXE_enodix-cli`) against the core's fixture workspaces.
  Packaging: `beforeBuildCommand` also runs
  `cargo build --release -p enodix-cli`, so `app:build` and the release
  leave `target/release/enodix-cli.exe` (host target only: a `--target`
  build would need its own). The release config's `bundle.resources`
  installs it beside `enodix.exe`; the generated `installer.nsi` was
  checked to install and uninstall it. The portable zip holds it too. The
  smoke's `headlessInventory` runs it on the smoke workspace first, before
  the app starts.
  Tunnels (#60): `enodix-cli tunnel <ws> [limit] [--port <n>...]`, see
  `tunnels.md`; tests `crates/cli/tests/tunnel.rs`. `--port` (#92), any
  number of times (or `--port=<n>`), for all hosts: digits only, 1 to 65535, else exit 2
  ("--port takes a port from 1 to 65535, not …" / "--port needs a value")
  before anything is opened. The JSON stays `"format": 1`; a listening
  entry gains `"extra_ports": {"<device port>": <loopback port>}`, left
  out when no port was named; `port` is still the SSH port's listener.
  Credentials (#49, `src/credentials.rs`): `enodix-cli credentials <ws>
<host id>` (`\` accepted in ids) prints `HostCredentials`, `enodix-cli
secret <ws> <name>` prints `NamedSecret`, both pretty JSON, exit 1 with
  the reason otherwise (#95: the agent asks with `ENODIX_AGENT_TOKEN`
  when the job gave one, see `credentials.md`; a refusal reads "the app
  refused to give it out: …", outside a job only "…: refused"; outside a
  job the request waits for the user's answer in the app, up to
  `QUESTION_TIMEOUT`, and the cli tests answer yes through an
  `on_question` of their own, `approving`). The user's yes (#95, R5-1):
  `--approval-from-stdin` before the command (`APPROVAL_OPTION`, `run`
  in `main.rs`; once, else status 2) reads the first line of stdin (at
  most 4 KiB; empty: none) into `GIVEN_APPROVAL`, `open_store` connects
  with `AgentStore::with_approval`, and `print_secret` / the tunnel's JSON
  line add `"approval"` (`WithApproval`, flattened) when the agent handed
  one out (`approval_to_print`: only with the option). Without the option
  (by hand) nothing is kept and every run asks; no approval is ever an
  argument, a variable or a file. `open_store` returns `Opened::Agent` /
  `Opened::Here` (`store()`). Test:
  `an_approval_given_on_stdin_answers_without_asking_and_by_hand_each_run_asks`,
  `the_approval_option_goes_before_the_command_once`. Source: the running app's agent (endpoint of the
  data folder: `ENODIX_DATA_DIR`, else `%APPDATA%` / XDG data / macOS
  Application Support + the identifier, or the former identifier while
  `data_folders::name_in_use` says the data is still under it (#185: the
  binary never moves it; the keychain prefix follows); since #128 the
  settings folder,
  which keeps the vault, the agent's endpoint and the known hosts on
  Windows too: the binary reads nothing of what moved to
  `%LOCALAPPDATA%`, so it works the same on a folder an older version
  left unmoved and never moves anything itself, `release-linux.md`) unless
  it reports `Locked`; else
  the vault file if it exists, its master password asked with `rpassword`
  on the console (prompt `Master password of enodix's vault: `, up to 3
  tries, "Wrong password. …"; a file `Vault::check` finds damaged is said
  to be so first, terminal or not, #125: `a_damaged_vault_is_called_damaged_before_any_password_is_asked`),
  else `KeychainStore` (prefix = identifier,
  or `ENODIX_KEYCHAIN_PREFIX`: the tests' seam). "A terminal" on Windows
  = `GetConsoleWindow()` non-null: a process started with `CREATE_NO_WINDOW`
  has a hidden console rpassword would wait on forever (found the hard
  way); Unix = `/dev/tty` opens. No terminal → "the credentials are in
  enodix's vault, and there is no terminal …: start enodix and unlock it
  | enodix is running but its vault is locked: unlock it there, or run
  this from a terminal". Then (#127, `seen_by_someone`) a Windows console
  must be someone's: a pseudo console (`GetConsoleWindow`'s class
  `PseudoConsoleWindow`: Windows Terminal, an SSH server) or a process on a
  shown window station (`GetProcessWindowStation` + `UOI_FLAGS` has
  `WSF_VISIBLE`; unreadable → asked, as before); else the same refusal with
  "nobody can type the vault's master password here (… as a scheduled task
  does while nobody is logged on)". Found: a task run "whether the user is
  logged on or not" gets a console window on a window station no screen
  shows, so `GetConsoleWindow` alone said yes and rpassword waited on
  `CONIN$` for ever (reproduced by the test below before the fix). stdin
  plays no part (rpassword opens `CONIN$`): run with stdin `NUL`, inherited,
  `CREATE_NO_WINDOW` or `DETACHED_PROCESS` from a process with no console it
  refuses at once; with a new console on the desktop it asks there. Test
  `tests/no_desktop.rs` (Windows, alone in its binary: it switches the
  process's window station for a moment): an unnamed window station (a
  named one is refused to a non-administrator) and desktop of its own, the
  binary started there with `CREATE_NEW_CONSOLE` via `CreateProcessW`
  (`lpDesktop`), 60 s to exit 1 with that message for `credentials` and
  `secret`. Not verified: a real scheduled task (none was made), a pseudo
  console on a hidden window station (sshd) still being asked.
  Never reads a password from args or environment,
  never writes a file. `build.rs` reads `identifier` and `productName`
  from `src-tauri/tauri.conf.json` (`ENODIX_IDENTIFIER`,
  `ENODIX_PRODUCT_NAME`). Tests `crates/cli/tests/credentials.rs`: the
  app = an `AgentServer` in the test process; no terminal =
  `CREATE_NO_WINDOW` (Unix: `setsid`); a terminal = `portable-pty`
  (ConPTY; the test answers `ESC[6n`, strips sequences, checks the typed
  password never shows and the data folder is unchanged); the keychain
  case is Windows-only under a random `enodix-test-*` prefix, removed
  after. Smoke: the `vault` part runs it (`windowsHide`) while locked
  (refused) and after unlocking (gets the profile's password).
  `enodix-cli clear-keychain --yes` (#111, `--yes` since #127): only
  `--yes` (exit 2 otherwise); refused (exit 1) when `ENODIX_JOB_TARGETS`
  is set; without `--yes`, exit 1 "this would remove <n> credential
  profile(s) and <m> named secret(s) from the keychain, of every
  workspace; nothing was removed: run it with --yes to remove them"
  (`KeychainStore::count_all`); with it `KeychainStore::remove_all` under
  the identifier and each former one, `data_folders::FORMER_IDENTIFIERS`
  (#185; or `ENODIX_KEYCHAIN_PREFIX` and, if set,
  `ENODIX_FORMER_KEYCHAIN_PREFIXES`, separated by commas),
  the counts summed, and prints `removed <n>
  credential profile(s) and <m> named secret(s) from the keychain`;
  without a keychain (`KeychainStore::unavailable()`: on Linux no Secret
  Service in the session, #97) "has no keychain here (<reason>): nothing
  removed", exit 0, either way. Asks neither the running app nor the vault (the vault
  file goes with the data folder). The uninstaller runs it with `--yes`,
  only with the data box ticked. Tests (cli `credentials.rs`, always under
  a random `enodix-test-*` prefix): without `--yes` nothing removed and the
  counts said, then entries under the test prefix and another workspace's
  removed, a longer prefix's kept; arguments; script job.
  `scripts/check-installer.ps1` runs the installed binary's both ways on a
  prefix of its own after the fresh install (not run: it installs). Version details
  (#111): `build.rs` on a Windows target compiles them with `tauri-winres`
  (ProductName, FileDescription "enodix from the command line",
  CompanyName = `bundle.publisher`, the copyright line, version).

- `netbox` (#145, `src/netbox.rs`; behaviour in the core, see
  `import-export.md`): `enodix-cli netbox preview|apply <workspace> --url <a>
  --token-secret <name> [--nautobot] [--site|--role|--tag|--status <v>...]
  [--folder <path>] [--ca-file <pem>] [--update]` (`--update` only with
  `apply`; every option also `--opt=<value>`; `--` ends options). The token
  is the workspace's named secret, read through `open_store` as `secret`
  does (app, else keychain or vault) and dropped after the request;
  refused (exit 1) when `ENODIX_JOB_TARGETS` is set (it writes the
  workspace). Stdout is one JSON document: preview `{ format: 1, flavor,
  devices, preview: NetBoxPreview }`, apply `{ format: 1, flavor, devices,
  report: ImportReport, no_longer_in_netbox }` (the core types keep their
  camelCase keys). Summary and per-host problems on stderr; exit 1 for
  everything fatal (no secret, API error, bad folder), 2 for the command
  line; a host that fails to write is in `report.failed` and a warning, exit
  0. Tests `crates/cli/tests/netbox.rs`: a fake NetBox on a thread, the app
  = an `AgentServer` serving `netbox-token`; they check that preview writes
  nothing, apply and `--update`, `no_longer_in_netbox`, no deletion, the
  token in no output and in no file of the workspace or data folder, usage
  errors and a script job.

- Where a login goes (#93): `credentials <ws> <host>` and `tunnel` build
  their `Profiles` with `LoginPlaces::in_data_folder(data_folder())`, so a
  password whose host (or jump host) moved since it last logged in on this
  computer is refused with the change (the first one hands out keeps the
  place), and an unapproved folder's id gets no profile; `credentials
  secret` and `netbox` read named secrets through `Secrets::with_places`,
  refused at an unapproved folder (`credentials.md`).

- `run` and `backup` (#159, part 1; `src/jobs.rs`, behaviour in the core's
  `job/unattended.rs`, see `jobs.md`): `enodix-cli run <ws> <saved job>
  [limit] [--production] [--confirm-guarded] [--json]` and `enodix-cli
  backup <ws> [limit] [same switches]`. Arguments by
  `arguments_and_limit::<N>` in `main.rs` (now behind `workspace_and_limit`
  too, messages unchanged: "no workspace folder given", "no saved job
  given"); the switches are taken out first (`switches`, up to `--`; a
  value or a second time is exit 2). Order: refused (exit 1) when
  `ENODIX_JOB_TARGETS` is set ("a script job cannot run jobs"); the
  workspace opened read-only, its problems as warnings; no workspace id →
  exit 1 ("open it once in the app": the id is never written here); data
  folders by `data_folders::located(data_folder(), local_folder())` (never
  moved); `Preferences::load` for the guard preference and the git store;
  `open_store` (app, keychain or vault as `credentials`: a vault and no
  terminal is refused before anything is planned); `Profiles::new(..)
  .with_places(LoginPlaces::in_data_folder(..))`; plan
  (`plan_saved_within` / `target_of` + `plan(ConfigBackup)`), then
  `JobPlan::unattended`; script and enrich steps refused ("only the app runs
  for now"); `job::check` with `JobOptions { parallel: default_parallel,
  configs, approvals: Approvals::in_data_folder }` (`previewed` and
  `logins_as_of` left `None`, as the field docs say for a headless run); a
  refused start keeps no run (summary with `run: null` and `error`, exit 1);
  else `RunStore::begin` (app version = the cli's), `job::start` on a
  `SessionManager::new(KnownHosts::in_data_folder(..))` in a 2-thread
  runtime, every event to the recorder, `GitStore` and `Finished` kept.
  Stdout: text (one line per host: done / failed / cancelled / skipped with
  the reason, the version saved or "unchanged since", the git summary, a
  hint naming `--production` / `--confirm-guarded` when such hosts were
  left out) or `--json` `{ format: 1, workspace: {root, id}, job, step,
  target, run, hosts: [{id, name, state, backup?}], skipped: [{id, name,
  reason, message}], git?, ok, approval?, error? }`. Exit 0 when every host
  that ran is done or already there; 1 when one failed or was cancelled
  ("<n> of <m> hosts did not finish"), nothing could run or the start was
  refused; skipped hosts do not count. Host keys: the engine refuses an
  unknown or changed key per host (the known hosts are never written).
  Tests `crates/cli/tests/jobs.rs`: a minimal device (`Device`: russh
  server, password login, `<hostname># ` prompt, `terminal length`,
  `show running-config`, `echo`, `clear ip bgp *`; `start_broken` knows
  nothing; built-in platform `frr`), logins from an `AgentServer` in the
  test (never the keychain or the user's agent): backup kept where the app
  lists it (RunStore, ConfigStore) and unchanged the second time, a saved
  job on its target and narrowed, a failed host (exit 1, others done),
  production and guarded switches, unknown and changed host keys (failed,
  no login, known hosts unchanged), a snippet with steps refused, a vault
  with no terminal refused, the command line. Not verified: a real
  scheduled task, cron or systemd timer (the guide's examples were not
  run); a run while the app is open and asks for the logins.
- `run` / `backup` follow-ups (#159 review): `--plan` (dry run: hosts with
  `lines` and `guarded`, skipped, `digest` = `JobPlan::review_digest`,
  exit 0; nothing connected or kept, logins read) and `--expect-digest <d>`
  (refused, exit 1, both digests on stderr, when it differs; with `--plan`
  the plan is printed with `expected` and exit 1). `--confirm-guarded`
  without `--expect-digest` (outside `--plan`) is exit 2. With `--json`
  every failure before the summary prints `{format: 1, error}` on stdout
  (`with_json_errors`, usage errors after the switches are read too). A
  `GitOutcome::Failed` makes `ok` false and exit 1 ("the git store
  failed"). The run itself is `job::run_unattended` with
  `tokio::signal::ctrl_c` as its stop (tokio `signal` feature). JSON field
  names are written out with `#[serde(rename)]`, and
  `the_json_summary_s_fields_are_a_contract` checks every field set and
  the core values (`kind` tags). Not verified: Ctrl+C through the binary
  (the core test stops `run_unattended` with a timer).
