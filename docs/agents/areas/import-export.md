# Imports and the inventory export

CSV and Nornir imports into a workspace, and the export the headless binary prints.

- CSV import (#26, `src/import.rs`, `src/import/csv.rs`, writer in
  `src/workspace/import.rs`). `import::ImportReport { created, updated,
skipped, failed: Vec<ReportEntry { line, name, host, reason }>,
created_folders, reload_error }` is shared by importers (the Nornir import
  should reuse it and `Workspace::write_imported`, a `pub(crate)` batch
  writer: one reload at the end, new files with `create_new`, re-lists each
  folder on disk so a host created since the preview is `Exists`, never
  overwritten). `import::is_secret_name` = password/secret column names:
  never written whatever the mapping, reported once per column (`line:
None`) when they hold values. `CsvTable::parse/read`: header row, `,` or
  `;` (more of them in the first record), RFC 4180 quotes, UTF-8 BOM,
  UTF-16 with BOM, else UTF-8, else Windows-1252; blank lines dropped;
  short rows padded, extra non-empty values fail the row. `ColumnTarget
{ field | custom | tags | folderPath | ignore }` (serde `kind`),
  `HostField` (file keys), `suggest_mapping(headers)`. `CsvImport { table,
mapping, target }`: `preview(&ws)` (writes nothing) → `PreviewRow {
line, name, outcome: Create|Exists|Skip|Fail, host }` + `new_folders`;
  `run(&mut ws, replace: &[HostId])`. Existing = same folder and the name
  (file stem or `name:`) ignoring case; only ids in `replace` are written,
  taking the row's non-empty values (tags replaced if the row has any),
  the rest kept, name/file unchanged. A replace is refused like any save
  (#149): `Workspace::write_update` (shared by the three imports) checks
  `unchanged_on_disk` first, so a file edited, broken or removed outside the
  app since the workspace was loaded (between the preview and the import,
  before the watcher reloaded) is not written over; the row is in
  `report.failed` with `ChangedOutside`'s text (`tests/csv_import.rs`:
  `a_host_edited_after_the_preview_is_not_replaced_and_is_named_in_the_report`,
  `a_host_removed_after_the_preview_is_not_written_back_by_replace`). Folder path: `/` or `\`, matched to
  existing folders ignoring case. Name defaults to the address. Shell:
  `CsvFile` state keeps the table read by `csv_import_read` (→ headers,
  sample, suggested), `csv_import_preview`, `csv_import_run` (→
  `Edited<ImportReport>`). Interface: `CsvImport.svelte`, a view tab since
  #71 (view `csv-import`, no subject: one tab, as the shell keeps one read
  file; Cancel/Close close it, Escape does nothing; the tree beside it
  updates as it writes; a workspace switch closes it)
  (`[data-view=csv-import][data-step=file|map|preview|report]`, input
  `csv-file`, selects `csv-column-<i>`, `csv-custom-<i>`, `csv-target`,
  `[data-csv=read|preview|import|close|cancel]`, rows
  `[data-preview-row=<line>][data-outcome]`, `[data-replace=<id>]`,
  `[data-replace-all]`, `[data-report=created|updated|skipped|failed]`
  with `data-count`), opened by `openCsvImport(folder)` (sets
  `inventory.csvImport`, the target while no preview is shown) via the
  Hosts view's add menu `[data-add=csv][data-open-csv-import]`, FolderDetails' `[data-folder-import]`
  and the folder context menu. Smoke: `csvImport`. Known limits: secrets
  are recognised by name only (since #27 `is_secret_name` also takes
  token, key(s), psk, community, credential(s), bearer, `*apikey`,
  `*privatekey`, `*token`: such columns are left out too; a secret under
  a harmless name is imported). Shared by importers in `import.rs` (#27):
  `PreviewOutcome`, `ImportedHost` (now with `port`, also in
  `ImportedValues`), `FieldValue` (re-exported from `import::csv`),
  `existing_hosts(ws, folder)`, `write_planned(ws, &[Planned], replace,
&mut report)` (the write + report half of every `run`).
- Nornir import (#27, `src/import/nornir.rs`). `NornirInventory::parse(hosts,
Option<groups>, Option<defaults>)` / `read(paths)` (`NornirError::Io |
Yaml | NotAMapping { file: NornirFile }`; empty file = empty; `<<` merge
  keys applied). `NornirImport { inventory, target }` (target must exist,
  no folders created): `preview(&ws)` → `NornirPreview { hosts:
[NornirPreviewHost { line, name, outcome, host }], skipped }`, `run(&mut
ws, replace)`. Resolution as Nornir: host, then its groups depth first
  (each followed by its parents, each once, loops safe), then defaults;
  `data` first-wins per top-level key. `hostname` → address (required:
  no fallback to the name; checked as New host checks it, a `:port` after
  it taken as the port, since #131: below), `port` → `settings.port`, `platform` →
  platform; all extended groups → tags; data → custom fields (nested
  mappings `a.b`, plain lists `, `-joined, other lists JSON; data never
  fills built-in fields). Secret-named keys (`is_secret_name`) are
  removed at any depth before anything else, reported per place
  (`defaults: password`, `group core: connection_options.….secret`,
  `host r1: data.x_password`); `username`, `connection_options` and
  unknown keys are reported as skipped too; a group the groups file lacks
  is a tag plus one note. Lines: the key's line in its file, found by
  scanning column-0 keys (`None` for flow style). Shell:
  `nornir_import_preview { hosts, groups, defaults, target }` (reads the
  files, keeps the `NornirImport` (inventory + target) in `NornirFiles`),
  `nornir_import_run { replace }` (runs exactly what was previewed). Interface: `NornirImport.svelte`, a
  view tab since #71 (view `nornir-import`, one tab, as `CsvImport`)
  (`[data-view=nornir-import][data-step=files|preview|report]`, inputs
  `nornir-hosts|groups|defaults`, select `nornir-target`,
  `[data-nornir=preview|import|close|cancel]`, rows
  `[data-preview-host=<name>][data-outcome]`, `[data-preview-skipped-entry]`,
  `[data-replace=<id>]`, `[data-report=…][data-count]`), opened by
  `openNornirImport(folder)` (`inventory.nornirImport`) via the add menu's `[data-add=nornir][data-open-nornir-import]`,
  FolderDetails' `[data-folder-nornir-import]`, folder context menu.
  Smoke: `csvImport` / `nornirImport` open each from the add menu, then
  from the folder context menu (target checked), check the tree beside
  the open tab (`.slot.view [data-view=…]`) and one tab when opened
  twice; the smoke's `centreOf` now scrolls the element
  into view (the imports made the tree taller than the window).
- Groups as folders, `connection_options` and Ansible (#144,
  `import/nornir.rs`, `import/ansible.rs`). `NornirImport.group_folders:
  Option<GroupFolder::{First, Last}>`: the host goes to `target/<chain>`,
  the chain being the group it names first or last and, above it, the first
  parent of each (`groups` of the group; a loop or 32 levels stop it; a
  name the core refuses fails the host: "group x cannot be a folder").
  `NornirPreview.new_folders` (parents first) and `folder_settings`
  (`#[serde(skip)]`: path and `Settings { port, platform }` of each new
  folder from its group's own level). `write_planned_in` /
  `Workspace::write_imported_in` write that `_folder.yaml` when
  `ensure_folders` creates the directory; an existing folder is never
  touched, and its hosts keep their values; folders are matched ignoring
  case (`Resolver.known`, folded path to spelling and owning group): a
  folder of another spelling is used as spelled, and a second group folding
  to a folder another group made gets no settings in it (its hosts keep
  their values). A host omits `port` and
  `platform` when the nearest new folder that sets them gives the same
  resolved value; else it writes its own. Duplicates and existing hosts are
  checked per folder. `connection_options` stay in each level (secrets
  removed): level by level (nearest first) a level's own `port`, else the
  `port` of a netmiko, paramiko or scrapli entry (not netconf's or
  napalm's: napalm's is its driver's API port), and the
  protocol from `extras.device_type` ending `_telnet`, or
  `extras.transport` / `extras.optional_args.transport` (telnet, or ssh,
  ssh2, system, paramiko, asyncssh); the skipped note says only these are
  imported. Ansible: `NornirInventory::parse_ansible(text)` /
  `read_ansible(path)` (YAML mapping, else INI; `NornirFile::Ansible`)
  builds the same hosts, groups (with `groups` = parent groups from
  `children`) and defaults (`all` vars); `ansible_host` hostname (the name
  when absent), `ansible_port` port, `ansible_network_os` platform,
  `ansible_user` username (skipped), `ansible_connection` a transport (the last word of an FQCN),
  the rest `data`; `[a:b]` ranges expand (numbers, or two letters of one case; 4096 at most; `NornirError::TooManyHosts` over 200,000 hosts); text that is not YAML is read as INI only when it has a `[section]` line or no `key:` line, else its YAML error is returned; values tagged `!vault` (or starting `$ANSIBLE_VAULT;`) are secrets, removed and reported (`is_vault`); INI lines carry
  their line number. Shell: `nornir_import_preview` also takes `options`
  `{ ansible, groupFolders }` (`first`, `last`, none). Interface: `NornirImport.svelte`
  (`select[name=nornir-source]`, `input[name=nornir-group-folders]`,
  `select[name=nornir-folder-pick]`, `[data-preview-folders]`). Tests:
  `nornir_import.rs`. Smoke: `ansibleImport`. Not verified: a real Ansible
  inventory (made-up files).
- SSH config import (#26 item 6, #143, `src/import/ssh_config.rs`; Sosa
  chose an import over quick connect reading it). `SshConfig::parse(text)`
  (no file read: an `Include` is left as a keyword and listed as not
  followed) / `read(path)` / `read_in(path, ssh_dir)` (`~` is `ssh_dir`'s
  parent; `read` uses `HOME/.ssh`, else the file's folder). `Keyword value`,
  `Keyword=value`, double quotes, `#` comments; blocks: global, `Host`
  (patterns, `!` negating, `*`/`?` ignoring case), `Match` (never applied;
  reported once per block with its reason, also in included files). Names =
  every `Host` pattern without a wildcard or `!`, once each (ignoring case),
  line and file of the first `Host` giving it. Values as `ssh`: global then
  matching blocks in file order, first value per keyword (`lines_for`);
  `LocalForward`, `DynamicForward` and `IdentityFile` use every line.
  **Include**: followed while feeding the text (`feed`/`include`), unless
  the block it is in is a `Match`; relative paths start in `ssh_dir`, `~/`
  in its parent, `*`/`?` only in the last part (sorted; a wildcard in a
  folder name is refused, said); the lines join the block the `Include` is
  in and, after the file, the block goes on again (a new `Block` with the
  same patterns) as OpenSSH restores its state; depth
  `MAX_INCLUDE_DEPTH` 16, 500 files, 4 MiB each, files decoded with
  `sessions::decode_text`; a file already being read (canonical path, stack)
  is not read again (a cycle). `SshConfig.included: Vec<ReportEntry>` (line
  of the `Include`, the file as shown, reason when not read) reaches
  `SshConfigPreview.included` and `ImportReport.files` (new field). Hosts and
  entries of an included file carry `SshConfigPreviewHost.file`; skipped
  entries of one are prefixed `file: `. **Imported**: `HostName` → address
  (default the name; `%h`, `%%`; `bad_address`), `Port`, `User` + `IdentityFile`
  → a proposed profile (below), `ProxyJump` → chain (below),
  `KexAlgorithms` / `HostKeyAlgorithms` / `PubkeyAcceptedAlgorithms` (and
  `PubkeyAcceptedKeyTypes`) → `legacy_crypto: true` when the first value
  (`+`, `^` or none, not `-`) names `diffie-hellman-group1-sha1`,
  `-group14-sha1`, `-group-exchange-sha1` (Kex) or `ssh-rsa*` / `ssh-dss*`
  (the others), never `false`; `LocalForward port host:port` /
  `DynamicForward port` → `forwards` named `local-<port>` / `socks-<port>`
  (a number added when taken; the same text twice once), checked with
  `PortForward::parse` and `ForwardSetting::port_forward` (a non-loopback
  bind is listed, not kept); `ServerAliveInterval` → `keepalive` (`0` is
  `off`, over 86400 listed), `ServerAliveCountMax` → `keepalive_max` (1 to
  100). `workspace::import::overlay` now also sets `keepalive`,
  `keepalive_max` and merges `forwards` by name (an update keeps the host's
  other forwards). Everything else (including `ProxyCommand`) → one skipped
  entry per keyword at its first line; what of a host's own lines is not
  kept (second `IdentityFile`, a token, a bad number) is a skipped entry
  `host: Keyword` at that line.
  **Profiles**: the user of a host with `IdentityFile` proposes a profile
  with `ProfileLogin::KeyFile { path }` (`~` expanded; the key is never read
  or copied; a `%` token is listed), without it `ProfileLogin::Agent` only when the config shows the agent
  (`IdentityAgent` not `none`, or `ForwardAgent yes`; both are read, so not
  listed as skipped), else `None` (to set up). A relative `IdentityFile`
  starts in `ssh_dir` (UNC and rooted paths as written; a known limit); with
  no `ssh_dir` it is listed. An
  `IdentityFile` with no `User` is listed (no profile). `ProfileChoice`,
  `ProposedProfile` and `ProfileToSetUp` got `login: Option<ProfileLogin>`
  (`#[serde(tag = "kind")]`: `{"kind":"agent"}`, `{"kind":"keyFile","path"}`);
  `plan_profiles` keys proposals by `profile_key(username, login)`, so one
  username may have a profile per login (other importers give `None`: as
  before). `SettleEntry::login()` (default `None`),
  `profiles_to_set_up_by` (keyed by host id, as several entries can share a
  line). `ImportReport::create_profiles(&Profiles)` stores each profile that
  has a login (key file with no passphrase: the session asks, #121; agent
  with no key) and sets `ProfileToSetUp.created`; one that cannot be stored
  stays to set up. The shell calls it after `run`. **ProxyJump**: hops are
  `[user@]host[:port]`, `ssh://…`, `[v6]:port`, `none`; a hop is a name of
  the file (an entry), else an entry **made** (name and address = the hop,
  `SshConfigPreviewHost.note`; `check_import_name`, `bad_address`), the id of
  an existing host in the target when it has that name; one of the file that
  failed, the host itself, another scheme or a bad port is listed and the
  host imported with no jump. The last hop is the host's jump host and
  `settle_entries` settles them (loops fail their hosts); each hop's jump is
  the hop before it unless it has one already (its own `ProxyJump`, or an
  earlier chain: listed, kept). A hop that is not a `Host` is built by `host_values` over
  `lines_for(hop)` (wildcards, globals, `%h`). A hop's user and port are laid
  on the name's values; a pair that differs from the Host's own makes an
  entry of its own (`user@host`, `host-port`; `Hops.logins` finds it again
  by name, user and port; a made name takes a later hop that gives no user
  or port); its login is the Host's key file, else the agent hint, else
  none. An `Include` inside a `Match` is listed with why. Preview and run:
  `SshConfigImport { config, target, profiles, existing_profiles }`
  (`SshConfigImport::new`), `preview(&ws)` → `SshConfigPreview { hosts,
  skipped, included, proposed_profiles }`, `run(&mut ws, replace)` (via
  `write_planned`). Shell: `ssh_config_default_path`,
  `ssh_config_import_preview { path: Option, target, profiles }` (keeps the
  config in `SshConfigFiles`; no `path` reads the kept one again),
  `ssh_config_import_run { profiles, replace }`. Interface:
  `SshConfigImport.svelte` as before plus `[data-preview-included]`,
  `[data-proposed-profiles]` / `[data-proposed-profile=<user>]` with inputs
  `ssh-config-profile-<i>`, `[data-preview-note]`, report
  `[data-report-files]`, `[data-report-profiles]` (`data-created`).
  Tests: `ssh_config_import.rs` (23), unit tests of patterns, lines, hops and
  algorithm lists. Smoke: `sshConfigImport` (not run when written: CI).
  Not verified: a real `~/.ssh/config`; the profiles written to the real
  keychain; Windows paths in `Include` beyond the temp-folder tests.
  Limits: `Match` is never applied; `Include` inside a `Match`, tokens other
  than `~` in paths and environment variables are not followed; only the
  first `IdentityFile` per host; `IdentitiesOnly` and `IdentityAgent` are
  listed, not read (an `IdentityFile` means the key-file profile whether or
  not the agent would be tried too); quick connect does not read the file.
- First-run words (#116). `import::read_reason(&io::Error)`: a CSV or
  Nornir file that is not there is "there is no such file; check the
  path" (`CsvError::Io`, `NornirError::Io`), not "os error 2".
  `MappingError::NoAddress { first_row_is_a_device }`: says to choose
  Management address for a column; when a header parses as an IP address
  (a file with no row of column names, read with its first device as the
  headers) it says to add a row such as `name,address` at the top. Both
  reports end, when hosts were created, with `[data-report-next]` (a
  double-click connects; a credential profile on their folder or in
  Workspace settings logs them in). Tests: `csv_import.rs`
  (`a_mapping_needs_an_address_column`, `a_csv_file_that_is_not_there_says_so`,
  `a_file_without_a_row_of_column_names_is_told_to_get_one`; since #127
  `a_platform_column_is_suggested_and_gives_the_host_its_platform`:
  headers Platform, OS, Network OS suggested as the platform, written as
  `platform: eos`, the definition then applies, an empty cell sets none),
  `nornir_import.rs`.
- Addresses as New host checks them (#131, `workspace::bad_address`,
  `workspace.md`). CSV (`plan_row`, after "no management address", before
  the name check, so a row named by its address gets this reason): a
  space inside the address fails the row ("the address has a space in it
  (…): write one host name or IP address"); a `host:port` fails it too,
  as a CSV import has no port column to take it into: "write the address
  without the port (…); a CSV import has no port column, so set Port to …
  in the host's details or on its folder". Nornir (`host`, which has a
  `port`): a space fails the host alike; a `hostname` with a port after
  it gives the host that port (`10.1.0.1:2222` → address `10.1.0.1`,
  `port: 2222`) unless its `port` (own, a group's or the defaults')
  differs: "hostname … has port … after it, but port is …: write the
  hostname without the port, or make them the same" (a port above 65535
  after it: "… which is not a port"). Both are reported as `failed` with
  their line, like any row left out; the other rows import. IPv6 is kept.
  "Import N hosts" (`[data-csv=import]`, `[data-nornir=import]`) is
  disabled when N is 0 (nothing new, nothing ticked), with a title saying
  so; so a report with nothing created is no longer reached from the
  preview. Tests: `csv_import.rs`
  `an_address_with_a_space_or_a_port_fails_its_row_as_new_host_refuses_it`,
  `nornir_import.rs`
  `a_hostname_with_a_port_takes_it_as_the_port_and_one_with_a_space_fails`.
  Smoke: `csvImport` (row 7 `10.9.0.6:2222` fails with the port's words,
  not written; the re-import shows "Import 0 hosts" disabled, enabled
  while `odd.yaml` is ticked, then Cancel), `nornirImport` (`spaced`
  fails with the space's words, not written; the re-import's button
  disabled, then Cancel).
- SecureCRT import (#138, `import/securecrt.rs` and the planner every
  session-list importer shares, `import/sessions.rs`; MobaXterm #140 and
  PuTTY #139 only add a reader that gives `Session`s). `Session { source,
  line, folders, name, address, fields, settings, username, key, jump,
  left_out, unsupported }` is what a reader produces; `SessionImport
  { sessions, target, profiles, existing_profiles }`: `preview(&ws)` →
  `SessionPreview { hosts: [SessionPreviewHost { line, source, name,
  outcome, host, username }], skipped, new_folders, proposed_profiles }`,
  `run(&mut ws, replace)` (via `write_planned`; `report.profiles` as in the
  CSV import). The planner checks the address and the name as New host
  does, maps the folders (matched ignoring case, new ones created, only
  those a written host needs listed), finds existing hosts, and settles
  jump hosts and profiles with the shared `settle_entries` (the CSV import
  uses it too, since #138). A session's `jump` is the lower-case `key` (its
  folders and name joined by `/`) of another session; a session that is not
  in the file fails the row like any jump host that is not found. `left_out`
  entries become `skipped` entries of the sessions that are imported;
  `unsupported` becomes a `Skip` row. `SecureCrt::read(path)` (a file is the
  XML export, a folder the `Sessions` folder; `parse_xml` / `read_folder`;
  `SecureCrtError`): the XML is read by a small reader of this one shape
  (the five predefined entities and numeric references; a document type or
  entity declaration is refused; depth limited to 64 keys, files to
  256 MiB, `.ini` files to 4 MiB and 200000 of them; links are not
  followed; files are UTF-8 or UTF-16 by their byte order mark, else UTF-8 or
  Latin-1, and a file with NULs and no UTF-16 mark is `NotText`; more than
  200000 files is `TooMany`) and the `.ini` lines are `S:` text, `D:`
  hexadecimal numbers (XML `dword`s are **decimal**),
  `Z:` multi-line text and `B:` binary (skipped); `__FolderData__.ini` and
  `Default.ini` are not sessions. Mapping: `Protocol Name` SSH2 / Telnet /
  Serial (SSH1 and the rest `unsupported`), `Hostname`, `[SSH2] Port` /
  `Port`, `Username`, `Firewall Name` (`Session:<path>` the jump host, else
  left out), `Emulation` (Xterm, VT100, ANSI, Linux; others left out),
  `Cipher List` / `MAC List` / `Key Exchange Algorithms` / host key lists
  are not imported and **`legacy_crypto` is never set from them** (SecureCRT's
  default lists carry old algorithms next to modern ones): a list of which
  every entry is old (group1, `-cbc`, 3DES, arcfour, blowfish, hmac-md5,
  ssh-dss; `gss-` entries ignored) is a `left_out` note saying to turn it on
  by hand; `Logon Script`-like keys (a word `script`) are dropped on reading
  and listed as left out; `Description`, and for Serial `Com Port`, `Baud Rate`,
  `Data Bits`, `Parity` (0 to 4), `Stop Bits` (0 is one, 2 is two, 1.5 left
  out); flow control is not imported (a default session has DTR and RTS on,
  and the handshake keys are not confirmed): a `left_out` note when a key
  with "flow" is there; the top-level `Default` session (key or `Default.ini`)
  is not a session, one in a folder is; every
  value goes through `settings_from_text`. **Stored logins**: a key that is
  `is_secret_name` or holds "password" or "passphrase" is dropped by
  `Raw::put` when it is read (only that it was there is kept; the names are
  those with password, passphrase, passwd, secret or token: not
  `is_secret_name`, which takes `Key Exchange Algorithms` for a secret), so the value
  is never in a `Session`, the preview, the report or a file; the session
  says "a stored password or passphrase was left behind". Shell:
  `session_import_read { tool, path }` (keeps the sessions in
  `SessionFiles`; returns how many), `session_import_preview { target,
  profiles }`, `session_import_run { target, profiles, replace }` (the
  shell fills `existing_profiles` from the store). Interface:
  `SessionImport.svelte` (props `tool`, `folder`; the SecureCRT tab is view
  `securecrt-import`, one tab; `[data-view=securecrt-import][data-step=file|
  preview|report]`, input `session-file`, select `session-target`,
  `[data-session-import=preview|import|close|cancel]`, rows
  `[data-preview-host=<name>][data-outcome]`, `[data-proposed-profile]`
  with inputs `session-profile-<i>`, `[data-report-profiles]`), opened by
  `openSessionImport("securecrt", folder)` from the add menu
  (`[data-add=securecrt][data-open-securecrt-import]`), the folder context
  menu (`import-securecrt`), FolderDetails (`[data-folder-securecrt-import]`)
  and the palette (`securecrt-import`). Tests: `securecrt_import.rs` (made-up
  fixtures in `tests/fixtures/securecrt`: the export, a `Sessions` folder;
  stored logins never shown; hostile files; 20000 sessions). Smoke:
  `secureCrtImport` (not run when written: CI). Not verified: a real
  SecureCRT export (the fixtures follow the format as documented by its
  files; the review of #243 listed what a real file is most likely to break
  on: decimal XML numbers, byte order marks and UTF-16, the flow control keys
  and the default algorithm lists, all handled now, but only against made-up
  files). The user guide says so. Limits: SecureCRT's own firewalls and SSH1 are not
  imported; `Include`-like session templates (`Default.ini`) are not
  applied; a session's saved scripts, port forwards and logon actions are
  not read.
- MobaXterm import (#140, `import/mobaxterm.rs`; the planner is the
  SecureCRT one, `import/sessions.rs`). `MobaXterm::read(path)` (a file; not a
  folder) / `parse(text)` (`MobaXtermError::Io | NotText | NoBookmarks |
  TooMany`) gives `Session`s. The text is decoded by `sessions::decode_text`
  (UTF-16 or UTF-8 by mark, else UTF-8, else Windows-1252; shared with
  SecureCRT). **Only `[Bookmarks]` and `[Bookmarks_N]` sections are parsed**:
  every other section (`[Passwords]`, `[Misc]`, ...) is skipped line by line
  unseen, so no stored password can reach a session; the sessions that log in
  as someone say "the passwords the file stores are never read" when the file
  has a section named like a password or credential. `SubRep=` is the folder
  path (backslashes); a line `Name=<prefix>#<icon>#<settings>#<terminal>#<start>#
  <comment>#<colour>`; settings split on `%`. Layout (from the community's
  notes, not verified against a real file): type 0 SSH / 1 Telnet / 8 Serial
  (others `unsupported` with their name); SSH 1 host, 2 port, 3 user
  (`<default>` none), 8 to 10 gateway (host, port, user; several joined by
  `__PIPE__`: not imported, said), 14 key file (listed only; `_CurrentDrive_`
  is C); Telnet 1 host, 2 port; Serial 8 port name, 2 speed (as a speed or
  after a leading `100`; others left out), the rest left out; terminal
  group 13 the terminal type; the comment the description; `__DIEZE__`,
  `__PIPE__`, `__PTVIRG__`, `__DBLQUO__`, `__PERCENT__` are undone. A gateway
  becomes `jump` only when exactly one SSH session has its host, port and
  username (any when the gateway has none or `<default>`); else a `left_out`
  note (none, several, itself, other user). The serial port is the first word
  of the saved text (`COM3  (USB Serial Port (COM3))`), the rest left out;
  usernames over 256 characters are not used; `_CurrentDrive_` in a key path
  is shown as written. Numbers are decimal.
  Shell: `session_import_read { tool: "mobaxterm", path }`. Interface:
  `SessionImport.svelte` with `tool="mobaxterm"` (view `mobaxterm-import`;
  no Folder button: it is a file), add menu `[data-open-mobaxterm-import]`,
  folder menu `import-mobaxterm`, `[data-folder-mobaxterm-import]`, palette
  `mobaxterm-import`. Tests: `mobaxterm_import.rs` (a made-up export in
  `tests/fixtures/mobaxterm`; passwords and other sections never read;
  encodings; 20000 sessions). Smoke: `mobaXtermImport`. Not verified: a real
  export (above); the Telnet and Serial layouts are the least certain.
- PuTTY and KiTTY import (#139, `import/putty.rs`; the planner is the
  SecureCRT one, `import/sessions.rs`). `Putty::read(path)` (a `.reg` export,
  one session file or a folder of them; `PuttyError::Io | NotText | NoSessions
  | TooMany | NoRegistry`), `parse_reg`, `parse_reg_query` (the output of
  `reg query <Sessions key> /s`) and `read_registry()` (Windows: runs
  `reg query` and parses its output with `parse_reg_query`; elsewhere
  `NoRegistry`) give `Session`s. Layout (PuTTY's documentation and
  `settings.c`, not verified against real files): names are URL-escaped
  (`%20`); `Default Settings` is skipped; **a dword (`.reg`, `reg query`) is
  hexadecimal, the text of a session file decimal** (`Raw::number` reads
  either); a session file is `Key=Value` (PuTTY on Linux: the value as written, nothing unescaped; it may hold backslashes) or
  `Key\Value\` (KiTTY, values `%XX`-escaped); only subkeys of
  `...\SimonTatham\PuTTY\Sessions` are read, the rest of an export unseen.
  Mapped: `Protocol` (ssh default, telnet, serial; others `unsupported`),
  `HostName` (`user@host`), `PortNumber`, `UserName`, `TerminalType`,
  `BackspaceIsDelete` (0 `control-h`, else `delete`), `SerialLine`,
  `SerialSpeed`, `SerialDataBits`, `SerialStopHalfbits` (2 is one bit, 4 two,
  3 left out), `SerialParity` (0 none to 4 space), `SerialFlowControl` (1
  software, 2 hardware, 3 DSR/DTR left out), and `Legacy crypto` only when
  `Cipher` has des or arcfour, or `KEX` dh-group1-sha1, above its
  `WARN` marker (said); the two `KEX` strings PuTTY 0.58 to 0.67 saved as defaults (dh-group1-sha1 above `WARN`) are its
  migrated default and say nothing; `HostKey` is not read for it (PuTTY's default puts
  dsa above `WARN`); a refused serial line makes the session `unsupported`;
  a username with a colon is not used. `PublicKeyFile` and a `ProxyMethod`
  are `left_out` notes. **Stored logins** (names containing password,
  passphrase, passwd, secret, token, `autocommand`) are dropped in
  `Raw::put`. `overlay` now also applies `backspace`. Shell:
  `session_import_read { tool: "putty", path }`, an empty path reads the
  registry. Interface: `SessionImport.svelte` with `tool="putty"` (view
  `putty-import`, a Registry button `[data-session-import=registry]`), add
  menu `[data-open-putty-import]`, folder menu `import-putty`,
  `[data-folder-putty-import]`, palette `putty-import`. Tests:
  `putty_import.rs` (made-up files in `tests/fixtures/putty`; stored logins
  never read; base of numbers; UTF-16; 20000 sessions). Smoke: `puttyImport`
  (a `.reg` file). Not verified: real PuTTY or KiTTY files, and the Windows
  registry path (`reg query`) beyond its parser.
- Inventory export (#48, `src/inventory.rs`). `inventory::export(&ws, &Limit)`
  gives an `InventoryExport` with `format` (`FORMAT`, 1), `workspace`
  (root, name, id), `hosts`, `folders` and `problems`. Limits:
  `Limit::All`; `Limit::Folder(path)` (that folder and below; `/` or `\`
  separate, each name trimmed, exact else ignoring case; "" is the root);
  `Limit::Filter(name)` (ignoring case); `Limit::Hosts(ids)` (exact else
  ignoring case, given order, once each). Errors: `ExportError::UnknownFolder`,
  `UnknownFilter { name, known }`, `UnknownHosts(list)`. An `ExportedHost`
  has id, name, address, `folder`, `folders` (top one down to its own,
  root left out), the built-in fields, `tags` (effective), `custom` (a JSON
  object in file order), `withheld` (secret-named custom fields left out,
  as `custom.<key>`, judged by `import::is_secret_name`), `settings`
  (`ExportedSettings`: every effective value, no origins, no web links as
  templates may hold a login; `port` is the setting, else 22/23 by
  protocol, `None` for serial), and `jump_hosts` (connect order: id, name,
  address, port, profile name) or `jump_chain_error` (the `JumpChainError`
  text; the host is still exported). Only SSH hosts get a chain (telnet and
  serial are not tunnelled). `proxy` (#127): the first hop's proxy as
  written (never a login), or `command <spec>` for a proxy command, `None`
  without one and for serial; scripts must tunnel such a host
  (`sessions.md` "Proxies", "Proxy commands"). `folders` at the top level lists the exported
  hosts' folders with ancestors, root excluded (path, name, description,
  own tags). Hosts are ordered by id, except for `Hosts`. It never reads a
  credential store (profile names only) and never writes (no `ensure_id`).
  `Workspace::find_host_id` and `ResolvedHost::port_or` are `pub(crate)`
  for it. The fixture `export` has a bastion, Madrid (jump host, a telnet
  host that inherits it, a secret-named custom field), Madrid/Lab (a
  missing jump host), a root web link with a login, and `broken.yaml`.
  Tests: `tests/inventory_export.rs`.
- CSV settings, port, profiles, jump host (#142, `import/csv.rs`).
  `ColumnTarget::Setting { setting: ImportSetting }` (`protocol`, `port`,
  `credential_profile`, `jump_host`, `environment`, `legacy_crypto`,
  `terminal_type`, `logging`, `serial_port`, `baud_rate`, `data_bits`,
  `parity`, `stop_bits`, `flow_control`; each once: `SettingTwice`) and
  `ColumnTarget::Username` (once: `UsernameTwice`; not with a credential
  profile column: `UsernameAndProfile`). `suggest_mapping` also suggests
  them from headers (first column only); a header such as "Credential
  profile" is exempt from `is_secret_name` (a profile name is no secret) when
  mapped to that setting. A cell is read as a host file would read it
  (`workspace::import::settings_from_text` builds a one-key mapping and runs
  the file reader, so the errors are the file's words; choices in any case,
  flags `yes/no/true/false/on/off/1/0`); a refusal fails the row as
  `column <header>: <reason>`. `ImportedHost.settings` (a `Settings` overlay:
  the one place for the port and the jump host too, since the review of
  #204) is applied by `workspace::import::overlay` (only the settings imports
  fill, port and jump host included). Rules shared by every importer, in
  `import.rs`: `settle_jump_hosts` over `JumpEntry`s, linear in the rows
  (names resolved through maps built once, each chain followed once with a
  mark on every entry; the preview is planned under the workspace read lock,
  so a few thousand rows must not stall the app: tested at 4000 rows in a
  chain, a loop and a tree). A reason never lists other rows: a loop is named
  once by its length and its first four hosts ("a loop of 20000 hosts: a → b →
  c → d and 19996 more"), and `cap_reason` cuts any reason to `MAX_REASON` (300)
  characters, so the preview and the report grow with the rows and no faster
  (tested at 20000 rows in a loop, by the size of the JSON sent) (an id of the
  workspace, an id of the hosts of the file, a name of the hosts of the file
  (one only), then a name of the workspace (`Workspace::host_named`, one
  only); the host itself, none found, a host of the file that itself fails
  (settled again until nothing changes) or a loop among the file's hosts
  fails the row, so a host is never written with a jump host that does not
  exist), and `plan_profiles` with `ProfileChoice`, `ExistingProfile`,
  `ProposedProfile { username, suggested_name, rows, exists, problem }` and
  `check_profile_name`. A profile name is one name ignoring case and Unicode
  form: suggestions are made distinct (`admin`, `Admin-2`) and clear of
  existing profiles of other usernames; two usernames choosing one name, or a
  name that is an existing profile of another username, is a `problem` that
  fails those usernames' rows until the user chooses again; an existing
  profile of the same username is `exists`, used as it is and left out of the
  report's list. `CsvImport::new(table, mapping, target)`, `split_port` (the
  address's `host:port`, or `[ipv6]:port`, becomes `Port`; a Port column must
  agree; else the row fails as before, the reason saying to split or set
  Port), `profiles: Vec<ProfileChoice { username, name }>` and
  `existing_profiles` (names and usernames of the store: the shell fills them
  from `Profiles::list`, none when the store cannot be listed, a locked
  vault, and then the check against existing profiles is skipped).
  `ImportPreview.proposed_profiles` (one per distinct username of the rows
  that would be written); `PreviewRow.username`. A chosen name goes to the
  `credential_profile` of the row; no entry or a blank name gives none. The
  import creates **no profile** (a profile needs a secret and the import has
  none): `ImportReport.profiles: Vec<ProfileToSetUp { name, username, hosts
  }>` (written hosts, not the existing profiles) tells the user what to set
  up in Credentials; the hosts name a profile that is "missing" until then.
  New folders are noted as rows are planned and trimmed after the rows
  settle, so a row that fails there leaves none. `suggest_mapping` suggests
  the username or the profile column, not both. Shell: `csv_import_preview`
  and `csv_import_run` take `split_port` and `profiles`. Interface:
  `CsvImport.svelte`: optgroup "Setting" and a "Username" option in
  `csv-column-<i>`, checkbox `[data-csv-split-port]`, on the preview
  `[data-proposed-profiles]` with `[data-proposed-profile=<username>]`,
  inputs `csv-profile-<i>`, `[data-proposed-problem]` and
  `[data-proposed-exists]` (a first preview adds the suggested names and
  previews again; a change previews again), on the report
  `[data-report-profiles]` with `[data-report-profile=<name>]`. Tests:
  `csv_import.rs` (settings suggested, every setting in the file, serial,
  refused values, split port and bracketed IPv6, usernames and profiles,
  name collisions and existing profiles, profile column, jump hosts that
  fail or loop, confirmed update, mapping errors). Smoke: `csvImport` (a
  settings file at its end; the collisions are not in the smoke). Not done:
  the Nornir and SSH config imports give no such settings (their own
  tickets); the shell commands are not covered by a shell test.
- NetBox and Nautobot sync (#145, `src/import/netbox.rs`; the command is in
  `cli.md`). Not built into the app: no shell command, no interface.
  `NetBoxQuery { url, flavor: Flavor::NetBox|Nautobot, filters:
  NetBoxFilters { sites, roles, tags, statuses }, ca_file, timeout }`,
  `fetch(&SecretValue)` (async, the core's `reqwest`) gives the devices as JSON
  `Value`s: `/api/dcim/devices/?limit=100` + filters (`site`/`tag` for
  NetBox, `location`/`tags` and `depth=1` for Nautobot), `Authorization:
  Token <t>` (`Bearer` for NetBox `nbt_` tokens), marked sensitive. https
  only (plain http to loopback, for tests), no user:password in the
  address, redirects NOT followed (reported), certificate always checked
  (`tls_certs_merge` of `ca_file`; there is no skip). Paging follows only
  the query of `next`, rebuilt on the address given (a proxy that writes
  another host, and the token never leaving the host, both hold); the same
  page twice, 200,000 devices (`MAX_DEVICES`) or 20,000 pages stop it. Errors
  (`NetBoxError`) say what to do per status (401/403, 404, 400 with the
  server's `detail`, 3xx, 5xx, not JSON, no `results`) and are cleaned of
  the token. `NetBoxSync::from_devices(flavor, &devices, target)` maps each
  device to a `sessions::Session` (so the planner of the session importers
  is reused: preview, Exists/Create, folders, report, `write_planned`, the
  `write_update` refusal of a host changed on disk). `Session` gained
  `tags`, `custom` and `existing: Option<HostId>` (found by the marker:
  written in place whatever its name and folder). Mapping: site/location
  name (slash and backslash replaced by `-`) = folder; primary_ip, else
  primary_ip4, else primary_ip6, `/prefix` cut = address (none: a Skip);
  no name: a Skip; vendor = manufacturer, model, serial, platform = slug
  else network_driver else name (`HostField::Platform`, which is
  `settings.platform`), role = slug else name (`role` or NetBox 3's
  `device_role`), rack, position (whole numbers without `.0`), description,
  tags = slugs, custom fields as text (lists `, `-joined, objects by name,
  null/empty left out, secret-named ones left out and put in
  `report.skipped`), and the marker custom field `netbox_id` /
  `nautobot_id`. `NetBoxSync::preview` gives `NetBoxPreview { hosts, skipped,
  new_folders, no_longer_in_netbox: [MissingHost { id, name, device }] }`;
  `run(ws, update)`: new hosts always; existing ones only with `update` and
  only those found by the marker (a same-named hand-written host is never in
  `replace`, so it is reported as skipped). Nothing is ever deleted. The
  marker search covers the target folder and below; with a filter, hosts
  outside it are listed as gone ("not in this result"). The "edited since
  loaded" protection holds between the workspace read and the write of one
  process (the CLI's `apply` plans and writes in one run): `apply` plans again
  from what is on disk, it does not replay an earlier `preview`. Tests:
  Review fixes (#268): `run(update)` replaces only the rows whose own
  `session.existing` is the previewed `Exists` id (`synced()` pairs preview
  hosts with sessions); sessions that have a host are planned first (so a
  same-named device cannot take a synced host's slot) and the preview is put
  back in the system's order. `NetBoxPreview.hosts` are `NetBoxPreviewHost`
  (derefs to `SessionPreviewHost`, JSON adds `synced`: the host carries the
  device's id, so `--update` would rewrite it). The pages together are capped
  (`max_total_bytes`, default `MAX_TOTAL_BYTES` 256 MiB; the field is public
  so a test sets a small one). `visible()` escapes control and invisible or
  bidi characters (`platform::invisible`) and is used for server texts in
  errors and by the CLI for every name or reason it prints; a name with such
  a character is a Skip, a tag or custom field with one is left out and
  listed. NetBox platform slugs match the built-ins with `-` = `_`
  (`cisco-ios` = `ios`, `arista-eos` = `eos`; only in the netbox mapping,
  done in `NetBoxSync::import` against the workspace: a workspace-own
  definition (`PlatformSource::Workspace`) answering to the slug keeps it).
  A host a session already is (`Session::existing`) is claimed for that row
  alone: the session planner refuses (`Fail`, "... belongs to NetBox device
  N", from `Session::owner`) any other row that lands on it, by name clash
  or by `existing`, so `replace` can stay a list of host ids. Only sessions
  with `existing` claim, so the other session importers are unchanged.
  An `http` loopback client uses `no_proxy()`. `support/http.rs` gained
  `Reply::Redirect(code, location)`.
  `tests/netbox_sync.rs` (a fake NetBox in the test process,
  `support/http.rs` gained `TestHttpServer::handling` and `heads()`), and
  `crates/cli/tests/netbox.rs`. Not verified: a real NetBox or Nautobot
  (answers made up from their documented API), a private CA file against a
  real TLS server, NetBox 3.x.
- Export hosts (#148, `src/export.rs`). `export::shown_hosts(&ws,
  &SavedFilter)` (no conditions = every host; else `apply_filter`),
  `export_hosts(&ws, &[HostId], Format::Csv|Json) -> HostsExport { format,
  text, hosts, left_out }`, `save_shown(&ws, &filter, path) ->
  HostsSaved { hosts, left_out }` (format from the extension, `.json` any
  case, else CSV; written with `scrollback::save_text`). The CSV is a UTF-8
  BOM, CRLF, quoted cells, and the host's *own* values (never resolved):
  `HostField::ALL`, `tags` (`,`), `folder` (full path from the root, so
  import with target `""`), the `ImportSetting` columns (serial ones headed
  `serial_port`, `baud_rate`...: `serial.baud_rate` is not a header
  `suggest_mapping` knows), then custom fields. Columns nobody fills are
  dropped (not `name`/`address`). A custom field is written only if
  `suggest_mapping` on the headers so far reads its header back as that
  custom field (else it is in `left_out` as `custom.<key>`); secret-named
  ones (`is_secret_name`) are in `left_out` too; a tag with `,;|` is
  `left_out` as `<id>: tag x`. JSON = `inventory::export(Limit::Hosts)` (its
  `withheld` goes to `left_out`). Cannot carry: folder settings, settings
  without a column, the username, extra file keys (see `docs/guide/
  inventory.md`). Review fixes: `jump_host` is written as `import_id` (`folder/<name>.yaml`; the host's `name:` may differ from its file stem) and only when that host is among the exported ones and its import id is not shared; else the cell is empty and `left_out` says so, as it does for two hosts with one folder and name (ignoring case). Cells go through `csv::guard` (a `'` before `= + - @`, a tab or a carriage return, and before a `'` that would be read as a guard) and the import's `cell` through `csv::unguard`. Own settings with no column are `left_out` as `<id>: <key>` (`dropped_settings`; the interface shows eight and counts the rest, not per-key noise). A custom key differing only in case is `left_out`. Tests: `tests/hosts_export.rs` (round trip, own vs
  inherited, secrets, collisions, filter, JSON). Shell: `hosts_export {
  filter, path }` (thin, `read`). Interface: `exportHosts()` in
  `inventory.svelte.ts` (save dialog, the active filter's conditions plus the
  words as a `text` condition), entry `[data-add=export][data-export-hosts]`
  last in the add menu (not in the empty state), result in
  `[data-export-notice]` (`inventory.exportNotice`). Smoke: `exportHosts`
  (the native save dialog cannot be driven: it checks the entry and calls
  `hosts_export` through the page). Not verified: the save dialog by hand;
  no vitest for `exportHosts` (the dialog is not mocked anywhere).
