# Credentials

Credential profiles, named secrets, the vault, the credential agent and the Credentials view.

- Key passphrase not stored (#121): a key profile may have no passphrase;
  the session asks (`sessions.md`). `Profiles::save_key_passphrase(owner, key_file,
  passphrase)` is what "Save in the profile" ends in: only the profile the
  session used (`KeyOwner { scope, profile }`, put on `SshAuth::PrivateKey`
  by `Profiles` for the target and for each jump host; a hop's passphrase
  goes into the hop's profile). Refused, with nothing stored, when the
  owner's scope is not the open workspace's, the profile is gone or no
  longer uses that key file; a profile with a passphrase is left as it is.
  Remembered-until-close passphrases live in memory in
  `session/passphrase.rs`, not in the store; locking the vault (#96)
  forgets them (`forget_key_passphrases`), else closing the app. After a save the shell's saver
  emits `profiles-changed` to every window; `followProfiles()`
  (`profiles.svelte.ts`) refetches on it, and the Credentials view also
  refetches each time it opens (it used to show the list fetched when
  the workspace opened: the smoke step that checks the "Unchanged"
  placeholder failed on it). `CredentialsView.test.ts` covers both.
- `src/credentials.rs` — credential profiles (`CredentialProfile`:
  username, `ProfileAuth::Password | PrivateKey { key_file, passphrase }`,
  optional `enable_secret`, which jobs (#43) and enrichment (#55) send). Stored in a
  `CredentialStore` (trait: `list/get/put/delete` by scope + name,
  names ignoring case): `MemoryStore` for tests, `KeychainStore::new(prefix)`
  (`credentials/keychain.rs`: Windows Credential Manager via `windows-sys`,
  one generic credential `<prefix>:<scope>:<lower-case name>` holding
  the profile as JSON, persisted local-machine; other OSs return errors).
  `KeychainStore::remove_all()` (#111) deletes every generic credential
  named `<prefix>:*` or `<prefix>.secret:*` (by name, readable or not, all
  scopes) → `RemovedEntries { profiles, secrets }`; `<prefix>x:*` is
  another prefix and kept (`tests/keychain.rs`). `count_all()` (#127)
  counts what it would remove, removing nothing. For the identifier's
  rename (#185, `release-linux.md`): `prefix()`,
  `copy_entries_from(former)` → `CopiedEntries { copied, already, kept,
  unreadable }` (each written and read back, the former untouched),
  `remove_copied_from(former)` (former entries whose copy reads the same)
  and `remove_copies_of(former)` (the put back; the move's states and
  transitions, each with its test, are in `release-linux.md`). `enodix-cli
  clear-keychain` calls them (`--yes` removes; the uninstaller, data box
  ticked); since #125 the app's start over does too, through the trait
  method `CredentialStore::remove_everything` (default: `contents()` then
  deletes, then `contents()` must be empty; `KeychainStore`: `remove_all`
  then `count_all` must be 0; else "N profiles and M secrets are still
  there after being removed"). Also from #125:
  `CredentialStore::check_fits(&contents)` (default `Ok`; `KeychainStore`
  encodes each entry as written and refuses one over 2,560 bytes,
  `CRED_MAX_CREDENTIAL_BLOB_SIZE`, or a user name over 513 UTF-16 units,
  naming it: `the profile "<name>" (workspace <scope>) is too large for a
  Windows credential (N bytes; at most 2560)…`); entries are encoded from
  borrowed structs into exactly-sized `Zeroizing` buffers and blobs read
  back are `Zeroizing` too (what Windows allocates in `CredRead` /
  `CredEnumerate` is freed by `CredFree`, out of our hands).
  Scope = `Workspace::credential_scope()` = the workspace id (#25, see
  below), else the canonical root path (`path_credential_scope()`, how
  profiles were kept before). Workspace files only hold the name
  (`credential_profile`). `Profiles::new(store,
&workspace)`: `list` (summaries, no secrets), `missing` (names the
  workspace uses with nothing stored), `save(previous, &ProfileDraft)`
  (a `None` secret keeps the stored one, `Some("")` removes passphrase /
  enable secret; renaming does not touch workspace references), `delete`,
  `login(id)` → `HostLogin::Profile { target } | NotSetUp { profile } |
Prompt`, `profile_target(id)`. `SshTarget.auth` is `SshAuth::Password |
PrivateKey` (the key is loaded before connecting; failures are
  `OpenError::PrivateKey`). `Debug` of all of these hides secrets.
  `ProfileAuth::Agent { key, only_this_key }` (no secret) →
  `SshAuth::Agent(SshAgent::System)`, or, with a `key` (#122),
  `SshAuth::AgentKey(System, AgentKeyChoice { key, only })`. Both fields
  are optional on disk (`#[serde(default)]`, written only when set, so
  `{"kind":"agent"}` still reads and writes as before). `key` is what the
  agent lists: a fingerprint (`SHA256:...`, prefix optional) or a comment;
  the Credentials view stores the fingerprint. `AuthDraft::Agent` /
  `AuthSummary::Agent` carry the same two fields; a blank key is none,
  and "only this key" without a key is `ProfileError::Invalid`.
  The shell's `agent_keys` command (`list_agent_keys(&SshAgent::System)`)
  lists the agent's keys for the form (`AgentKey { fingerprint, algorithm,
  comment, certificate }`; an agent with no keys lists none, no agent is
  an error string). `ProfileForm.svelte` shows them in a `Key` select
  (`[data-agent-key]`, option value = fingerprint, a stored name the agent
  no longer lists kept as "(not in the agent now)") and a `Only this key`
  checkbox (`[name=profile-agent-only]`, off while no key is picked).
  The list says "SSH agent, only key <name>" in `CredentialsView`.
- Named secrets (#37, `src/credentials/secrets.rs`). A name (ASCII
  letters, digits, `-_.`, ≤ `MAX_SECRET_NAME` 100, trimmed, matched
  ignoring case) and a non-empty text value per credential scope.
  `CredentialStore` gained `secret_names/get_secret/put_secret/
delete_secret`, kept apart from profiles (same name, both kept):
  `MemoryStore` has its own map; `KeychainStore` writes
  `<prefix>.secret:<scope>:<lower-case name>` (a profile's target has `:`
  right after the prefix, so they never meet) holding `{scope, name,
value}` JSON. `Secrets::new(store, &ws)`: `list` (names only, sorted
  ignoring case), `add` (`SecretError::AlreadyExists`), `replace` (keeps
  the first spelling; `NotFound`), `delete`, `get` → `SecretValue`
  (`expose()`; `Debug` hides it) for later consumers (bridge, NetBox):
  **nothing in the shell or interface calls `get`**. The core reads one
  for a proxy login (#127): `Profiles::proxy_of` takes the secret a host's
  `proxy_login` names (`username:password`) from the store under the
  workspace's scope, refused while the folder is not approved, and kept
  by #93 as a `LoginWay::Proxy` place (the proxy it went to; another proxy
  waits for `accept_address`); `LoginPlace.via` adds the proxy to the first
  hop's place (`sessions.md` "Proxies"; a proxy command's is
  `command <spec>`, and `proxy_of` gives it the profiles' `Approvals`); the host editor offers the names
  (`datalist#secret-names`, from `profiles.view.secrets`). `prepare_workspace`
  moves secrets from the path scope too. Shell: `ProfilesView.secrets`
  (names), `secret_save { name, value, replace }`, `secret_delete`.
  Interface: the Credentials view's Secrets list (`[data-secrets]`, rows
  `[data-secret=<name>]` with `[data-secret-replace]` /
  `[data-secret-delete]`, `[data-secret-new]`), `SecretForm.svelte`
  (`form[data-secret-form]`, inputs `secret-name|secret-value`,
  `[data-secret-action=save|cancel]`, `[data-secret-error]`; the delete
  confirmation's button is `[data-secret-action=delete]`).
  Smoke: in `credentialProfiles`.
- Vault (#38, `src/credentials/vault.rs`). `CredentialStore` gained
  `contents()` → `StoreContents { profiles: [ScopedProfile { scope,
profile }], secrets: [ScopedSecret { scope, name, value }] }` (every
  scope; `.sorted()` to compare; keychain lists `<prefix>:*` and
  `<prefix>.secret:*`). `Vault` = a `CredentialStore` in one JSON file
  `<data folder>/credentials.vault` (`vault_file(dir)`, `VAULT_FILE`):
  plain header (format `enodix-vault`; `netterm-vault`, the name before
  the app was renamed, is still read and replaced at the next save; test
  fixture `tests/fixtures/netterm-format.vault`), version, `kdf` = Argon2id `KdfParams`, default
  64 MiB / 3 / 4, read from the file), `salt`, `check` (sealed empty
  message: fails only for a wrong key → `VaultError::WrongPassword`),
  `nonce`, `body` (XChaCha20-Poly1305, AAD = header), `checksum` (SHA-256;
  a parse/checksum/body failure → `Damaged`, never `WrongPassword`).
  `create(path, pw)` / `create_with(path, pw, kdf, contents)` (refuses an
  existing file or empty password), `unlock(path, pw)`, `check(path)` (#125:
  everything but the key, so `Damaged` before a password is asked). Every
  change takes the lock (below), re-reads the file with the held key (a
  replaced file → `Damaged`), applies, writes a temporary file + rename.
  Lock between copies (#125): `<file>.lock` (`VAULT_LOCK_FILE`), an
  exclusive `std::fs::File::lock` (stable since 1.89; the repo's MSRV is
  1.90; `LockFileEx` on Windows, `flock` on Linux, both per open handle, so
  two handles in one process exclude each other too) held by a private
  `WriteLock` (unlocked on drop) around: `Vault::change` (reread → edit →
  write), `create_with`, `turn_on` (from listing the keychain to emptying
  it and checking it is empty), `change_password` and `turn_off` (from
  re-reading the file to the end), `start_over`, the take-back at unlock,
  and every keychain change of an `ActiveStore` that is off
  (`with_change`: under the lock it looks for the vault file again and
  refuses with "turned on" if it is there; if no lock file can be made it
  goes ahead, as no vault can be written there either; without a keychain
  no lock). Argon2 runs before the lock is taken (`Vault::keyed`), so it
  is held for milliseconds. Under the lock the file is read as it is
  (`read_sealed(path, Some(lock))`, `present`); a reader (`Vault::unlock`,
  `exists`, `check`, the cli) takes no lock, except that a name found
  missing is looked for again after taking the lock shared for a moment
  (`wait_for_writer`: waits out a writer; no lock file → returns), so it
  never concludes "no vault" (which sends a copy to the keychain) while a
  write is under way. The lock file is never removed (removing it under a
  waiter would let a third copy lock a new file); a process that dies lets
  go of the lock with its handles; the file it leaves is no lock. Windows:
  a rename over the vault refused because another program holds the file
  without sharing its deletion (access denied / sharing violation, as an
  antivirus scanner can) is tried again every 10 ms for up to 3 s
  (`rename_over`, `HELD_BY_ANOTHER`) instead of failing the save.
  Key in `Zeroizing`, opened contents wiped on drop
  (`CredentialProfile::wipe`, `SecretValue::wipe`, crate-private); `Debug`
  shows path + kdf only. `ActiveStore::new(keychain, vault_file)` is the
  app's store (the one owner of the unlocked vault, for the later agent
  pipe): `status()` → `VaultStatus::Off | Locked | Unlocked` (Locked iff
  the file exists at start; never a preference), `unlock(pw)` (stays
  until dropped), `turn_on(pw, repeated)` (same password twice, else
  `Invalid`): key derived → lock → no vault file (else `AlreadyExists`:
  of two copies turning it on at once one wins, the other is refused and
  then `Locked`) → keychain `contents()` → vault written (temporary file,
  flushed, renamed) → read back and compared → deleted from the keychain
  → keychain `contents()` again, which must be empty (#125: a delete that
  says done is not believed); any failure removes the vault file and puts
  back what was already deleted (only if a put-back fails too is the vault
  kept, unlocked and in use, with an error). The keychain is never emptied
  before the vault is on the disk; a crash after the rename leaves the
  vault plus copies in the keychain, taken back at the next `unlock`
  (#125): under the lock, every keychain entry the vault lacks is put into
  it (one the vault has is the vault's: the copy is older), the vault
  written, then the copies deleted and the keychain checked empty; a
  failure there is printed to stderr and the unlock stands (tried again
  next time). Plain copies taken while moving are `Wiping` (turn on too,
  #125), and the plain body is encoded into an exactly-sized `Zeroizing`
  buffer (`encoded_exactly` in `credentials.rs`: a growing `Vec` left the
  parts it outgrew in freed memory). Keychain
  `contents()` fails on an entry it cannot decode (nothing left behind
  unnoticed). `unlock` on an unlocked vault still checks the password.
  Locked: every store call
  is a `StoreError` ("the vault is locked"). Shell: `Shell.credentials:
ActiveStore` over the keychain (or the smoke's memory store),
  `vault_status`, `vault_unlock { password }`, `vault_turn_on { password,
repeated }` (errors `VaultFailure { kind: wrongPassword|damaged|invalid|
failed, message }`), `app_quit`; `workspace_restore` refuses while
  locked. Interface: `src/lib/vault.ts`; `App.svelte` asks `vault_status`
  first and, if locked, shows `UnlockVault.svelte` (`[data-unlock-screen]`,
  input `vault-unlock-password`, `[data-unlock=unlock|quit]`,
  `[data-unlock-error=<kind>]`; the capture key handler ignores keys)
  before restoring the workspace. Preferences' `VaultSection.svelte`
  (`[data-vault-status=off|locked|unlocked]`, `[data-vault=turn-on|
confirm|cancel]`, `form[data-vault-form]`, inputs `vault-password|
vault-repeat`, `[data-vault-differ]`, `[data-vault-warning]`,
  `[data-vault-error]`). `[profile.dev.package.argon2|blake2]` are
  optimised (debug Argon2 is very slow). Tests: `tests/vault.rs` (store
  checks on memory/vault/`ActiveStore`, unlock, damage, moves with
  `support/credentials.rs` `FailingStore`), keychain `contents` in
  `tests/keychain.rs`. Smoke: `vault` (last; restarts the app; since #127
  also the "damaged" message: the vault file replaced by text, the master
  password then gives `[data-unlock-error=damaged]` "…cannot be opened
  with any password…" and no workspace, the file put back) and
  `vaultUpkeep` (since #127: Quit on the unlock screen ends the app, which
  is started again to the unlock screen). Two app
  instances writing at once lost about half their changes before #125 (no
  lock); `edge_vault.rs`
  `two_copies_writing_at_once_keep_every_change_they_were_told_was_saved`
  and `two_processes_writing_at_once_…` (real processes) now pass. (A
  system without a keychain uses `ActiveStore::without_keychain`, #57.)
- The vault's record (#98, `vault.rs`). `vault_record_file(local)`,
  `VAULT_RECORD_FILE` (`vault-record` in the **local** data folder; the
  vault roams). JSON `{ vault, generation }`, present = on; no secret.
  The sealed body (`PlainOut`/`PlainIn`) carries `vault` (random 16 bytes,
  hex, `new_vault_id`, made at the first save of a vault without one) and
  `generation` (0 before #98), both `#[serde(default)]` on read; older
  versions ignore them (no `deny_unknown_fields` on `StoreContents`).
  Every save goes through `Body::advance` (counter + 1) and
  `Vault::write`, which writes the record when the vault has one
  (`Vault::recorded`). `ActiveStore::with_record(path)`: the shell gives
  it the local folder's record; without a vault file and with a readable
  record the store is `State::Missing` → `VaultStatus::Missing`: reads and
  saves refused with `VaultError::Missing` (never the keychain), `unlock`
  refused, a file put back makes it `Locked` (`notice_vault_turned_on`),
  `forget_missing_vault()` removes the record → `Off`. `unlock` calls
  `follow_record`: no record, an unreadable one or another vault's →
  written from the file; the file newer → raised; older → left, and
  `older_vault_file()` → `OlderVaultFile { file, saved_here }` until
  `accept_vault_file()` or a save (which writes the record from the file).
  `turn_off` and `start_over` remove the record. `vault_missing(vault,
  record)` (looking only) is what `enodix-cli` asks without a running app
  (its `local_folder()`, or `ENODIX_DATA_DIR`); an app answering
  `VaultStatus::Missing` is refused the same way. Shell: `vault_older_file`,
  `vault_accept_file`, `vault_forget_missing`, `VaultFailure` kind
  `missing`. Interface: `VaultNotice.svelte` (in the bottom notices, `window.md`; never blocks:
  `[data-vault-notice=missing|older]`, buttons `look-again`, `turn-off`,
  `accept`, `dismiss`; "look again" finding the file back locks the vault
  and the unlock screen shows without reopening the workspace), the status
  line's `missing` text, Preferences' `[data-vault-missing]` with
  `[data-vault=forget-missing]`. The record moves with the local folder in
  the identifier's move (#185; `the_vault_s_record_moves_with_the_local_folder`).
  Tests: `tests/vault_record.rs` (older, newer, none, unreadable, another
  vault, missing, accepted, a save, off, start over, no record kept),
  `crates/cli/tests/credentials.rs`
  `a_vault_file_gone_while_the_vault_is_on_is_refused_with_the_reason`,
  `src/lib/VaultNotice.test.ts`; smoke `vaultUpkeep` (an older file put
  back and accepted; the file removed, the window open with the card, put
  back, looked for again, unlocked). Known limits (written in
  `docs/trust.md`): on Linux the vault and the record share one folder; a
  vault file written before the record (0.8.1 and before: no id in its
  body) reads as another vault, so a backup made before the upgrade put
  back is not noticed. Treating "no id, record has one" as older was
  rejected: an older version on another computer sharing the roaming
  folder writes such files, and every save there would warn here. The
  generation counts saves on every computer (it is in the sealed body);
  the record holds the last one this computer saw. Turning the vault off
  on another computer deletes the roaming file, so this one shows
  `missing` until **Turn the vault off** here.
- Edge testing (#117, `tests/edge_vault.rs`, `tests/edge_logins.rs`). What
  was tried and holds: a vault file cut at every length, 600 random byte
  flips, another vault's body under the right header (checksum made right
  or not), a newer format version, an unknown key derivation, a greedy
  memory parameter, a folder in its place: all `Damaged` (or `Io`), never
  `WrongPassword`, never an empty store, and nothing (unlock, put, turn
  on/off, change password, `Vault::create`) writes over the file or the
  keychain. Writes: each has its own temporary file
  `<file>.<pid>-<n>.tmp` (`create_new`, flushed, renamed over; on Unix the
  folder is flushed too), since before two copies shared `<file>.tmp` and a
  copy's save failed with "cannot find the file" when the other renamed it
  first; `ActiveStore::new` removes temporary files of the vault untouched
  for a minute (`LEFTOVER_AGE`, a write cut by a power cut; the old
  `<file>.tmp` too) and leaves younger ones (another copy writing). A
  reader (the cli) reading in a loop while the app writes 150 times never
  sees half a file, on Windows or Linux. Two copies: an `ActiveStore` that
  is off notices a vault file that appeared (another copy turned the vault
  on and emptied the keychain) and is `Locked` from then on (`status()`,
  `unlock`, every store call; the first refused call says it was turned
  on), instead of reading and writing a keychain nobody uses. An unlocked
  copy whose file was turned off elsewhere refuses changes saying so
  ("turned off ... not saved"); one whose master password was changed
  elsewhere says that (not "damaged") and `unlock` with the new password
  now reopens it (before, `unlock` on an unlocked vault only checked the
  password and kept the stale key). `change_password` and `turn_off`
  re-read the file, so they take what another copy wrote. Locked vault and
  a keychain refusing every read (`support/credentials.rs`
  `Failures.reads`, `READ_REFUSED`) met by every feature that needs a
  login: login, `profile_target` (sessions, Files tab), `prompted_target`
  behind a jump host, `host_profile` and secrets (cli), the Credentials
  view's lists, `job::plan` of every step (skipped with
  `SkipReason::Credentials` naming the reason), `LoginBackup::plan`,
  `tunnel::plan`, the agent (answers within 10 s with the reason): all say
  the store's reason at once (no fault found). Not tried: a real
  Credential Manager denying access (it does not deny its own user; the
  failing store stands in), a real power cut, two real app processes (two
  stores in one process share nothing but the files, as two processes
  do; since #125 two real processes writing the vault, the test binary
  run as helpers, and one killed in the middle of its writes, are tested;
  two copies of the app itself are not).
- The reader that saw no vault file (#125).
  `every_write_leaves_a_whole_vault_for_a_reader_at_every_moment` failed
  once in #117 (1486 of 1844 reads `NoVault`). Reproduced on Windows with
  a scratch stress test (not kept): the vault written 2,000 times by one
  handle while four threads `fs::read` it, two `Vault::unlock` it and one
  holds it open 2 ms at a time, four such runs at once, about 30 s each:
  in 2 of 77 runs the name was missing for about 50 ms (seen by every
  reader at the same moment, every write reported done, so inside one
  write's rename). `std::fs::rename` on Windows in Rust 1.100 is
  `MoveFileExW(MOVEFILE_REPLACE_EXISTING)`, falling back to
  `SetFileInformationByHandle(FileRenameInfoEx, REPLACE_IF_EXISTS |
  POSIX_SEMANTICS)` only on access denied. Not the vault's doing: a plain
  rename loop (no vault, 4 readers, one file holder, 3,000 renames a run)
  showed the same gaps on a loaded machine (up to 80 ms) with
  `fs::rename` (5 of 61 runs, then about 11 of 60) and with the POSIX
  rename called directly (7 of 60), and readers were also refused the file
  for a moment ("Access is denied", os error 5) in many runs. The cause
  inside Windows (a file system filter such as the antivirus is likely)
  was not found. The fix is the reader's: a file found missing or refused
  is read again once no writer holds the lock (`wait_for_writer` above).
  After it, 60 runs of the vault stress test: the raw readers still saw
  the name missing in 7 runs, the vault's readers (`Vault::exists` and
  `Vault::unlock`, about 1.2 million calls) never; with the refusal
  handled too, 40 more runs beside the rename loop: raw readers saw the
  name missing in 4 and were refused in 12, the vault's readers (about
  740,000 calls) neither. Found on the way: a program holding the file
  without sharing its deletion made every save fail ("Access is denied"),
  never a gap: now retried for 3 s
  (`a_scanner_holding_the_vault_file_for_a_moment_only_delays_a_save`).
  The scratch tests are not kept (minutes of load each); the test in the
  suite keeps its fuller failure message.
- Credential Manager used by several processes at once (#138). It is
  Windows', not ours: `crates/core/examples/credential_manager_race.rs`
  calls only `CredWriteW`/`CredReadW`/`CredEnumerateW`/`CredDeleteW` (no
  enodix code), from N copies of itself, each under its own
  `enodix-test-race-<hex>` prefix, looping write, read back, overwrite,
  read back, list its own prefix, delete, read, list. On this machine (a
  big real store, other agents' tests running): 1 process, 300 rounds: no
  fault; 16 threads of one process, 3,200 rounds: no fault; 16 processes,
  40 to 200 rounds: faults in most runs, about 1 to 5 per 100 rounds (e.g.
  12 lost writes, 14 old values read after an overwrite, 12 deletes that
  found nothing in 3,200 rounds), fewer with 2 to 8 processes (0 to 23
  faults in 400 to 2,400 rounds; 3 of 7 such runs had none). Kinds: a read right after a write gives `None` or
  the value before (even one from rounds earlier, after it was deleted);
  the listing lacks an entry or shows the old value; a deleted entry comes
  back; a delete finds nothing because the write was lost. With
  `ENODIX_RACE_SETTLE=1` (read again every 5 ms): most wrong reads come
  right within 100 ms (a few up to 500 ms), but some writes never show
  (54 of 960 rounds in one run): lost for good. With
  `ENODIX_RACE_LINGER_MS=200`: a write read back right is gone or old
  200 ms later in about 5 of 100 rounds (53 and 47 of 960). With
  `ENODIX_RACE_LOCK=1` (every call under one file lock, so no two calls
  of these processes overlap): 0 faults in 3 × 640 rounds, but 15 to 30
  times slower (about 36 ms a call here; calls of different processes
  otherwise run in parallel). So: changes of different processes that
  overlap in Credential Manager overwrite each other, for any names (each
  looks like a read-modify-write of the user's whole credential set);
  threads of one process are not affected (their calls seem to be taken
  one at a time). The mechanism inside Windows (lsass) was not looked at.
  Our code had no part in it: the filters (`<prefix>:<scope>:*`,
  `<prefix>:*`, prefix match ignoring case, `*` only at the end) match
  nothing of another prefix and every decoded entry's scope is checked;
  an overwrite is one `CredWriteW`; nothing is kept between calls. The
  fix (`keychain.rs` `os::Turn`): every Credential Manager call of every
  enodix process (app, `enodix-cli`, tests, any prefix) holds the named
  mutex `Local\enodix-credential-manager` (this logon session; abandoned
  by a dead holder = taken; waits up to 30 s, then "the Windows
  credentials are held by another copy of the app for more than 30 s");
  `os::write` and `os::delete` read the entry back in the same turn and
  refuse a change not kept ("Windows did not keep the change, so the
  profile was not saved (another program was changing the Windows
  credentials at the same moment?): try again"; no retry). The read-back
  is only a net: a program that does not take turns (another program, a
  enodix older than #138) can still undo a change a moment after it was
  read back right, which nothing here can see. Since it is not the vault's
  lock (per data folder, writes only), it also covers reads, the cli and
  copies with other data folders. Tests: `tests/keychain.rs`
  `several_processes_using_the_keychain_at_once_each_read_back_what_they_wrote`
  (4 helper processes × 10 rounds of save, read, change, read, secret,
  `contents`, delete, read, `count_all` through `KeychainStore`, role
  `keychain-user`), and `…_under_load` (`#[ignore]`: `cargo test -p
  enodix-core --test keychain under_load -- --ignored --nocapture`;
  `ENODIX_TEST_KEYCHAIN_PROCESSES` / `ENODIX_TEST_KEYCHAIN_STRESS_ROUNDS`,
  default 16 × 100, which takes about 10 minutes taking turns). 8 × 30
  with the turn switched off for the experiment: 24 and 33 inconsistencies
  (plus 1 and 5 refused by the read-back); with it: 0, in 68 s. The bare
  program: `cargo run -p enodix-core --example credential_manager_race --
  16 40` (`count` counts `enodix-test-*` entries and the ones older than
  an hour; `clean` removes what a stopped run left, its own names only).
  Leftovers: the "not enough memory resources" (os error 8) refusals came
  with some hundreds of `enodix-test-*` entries left by test processes
  killed part-way (a test that panics unwinds and its guard removes its
  prefix; a killed one removes nothing). `tests/support/keychain.rs`
  `sweep_leftovers()` (once per test process, from `TestKeychain::new`
  and the cli's two keychain tests, which include the file by `#[path]`)
  removes each `enodix-test-` prefix whose every entry was last written
  (`CREDENTIAL.LastWritten`) more than an hour ago, through `remove_all`
  (so in turn), and only if every name under it starts with the prefix
  exactly (the filter ignores case); a prefix with one young entry is
  kept. It removed 100 such entries on its first run here. Not tried: the
  error 8 limit itself (filling the owner's store on purpose), two copies
  of the real app, a holder that hangs for 30 s.
- Vault upkeep (#39, `vault.rs`). `ActiveStore::change_password(current,
password, repeated)` (unlocked only, else `Locked`/`NoVault`; `current`
  re-opens the file → `WrongPassword`; new salt and key, same `KdfParams`,
  atomic replace, so a failure leaves the old password working).
  `turn_off(password)` (master password asked again): vault contents
  (re-read under the lock) → `keychain.check_fits` (#125: an entry too
  large for a Windows credential is named, "nothing was moved, and the
  vault stays on") → keychain puts → keychain `contents()` must hold every
  entry → vault file removed → `Off` (a crash before the removal: vault
  plus copies, taken back at the next unlock). Before each put it notes the keychain's own entry of
  that name (or that it had none); any failure (put, read-back, file
  removal) puts the keychain back as it was and keeps the vault unlocked
  and in use (`VaultError::Store`, says if the put-back was incomplete).
  `start_over()` (Locked only, so also a damaged file; Unlocked →
  `Invalid`: turn it off instead), under the lock: the keychain's
  `remove_everything` first (#125: copies a cut-short turn on left would
  otherwise come back after a warning that calls them gone; if it fails
  the vault is not deleted and the error says so), then the file → `Off`.
  Shell: `vault_change_password
{ current, password, repeated }`, `vault_turn_off { password }`,
  `vault_start_over` (both → status). Interface: `UnlockVault.svelte`
  `[data-unlock=start-over]` → `[data-start-over]` panel
  (`[data-start-over-warning]`, `[data-start-over=cancel|confirm]`,
  Cancel focused, Escape cancels) → `onstartedover` reopens the workspace;
  `VaultSection.svelte` when unlocked: `[data-vault=change|turn-off]`,
  `form[data-vault-change-form]` (`vault-current|vault-new|
vault-new-repeat`, `[data-vault=change-confirm]`),
  `form[data-vault-off-form]` (`vault-off-password`,
  `[data-vault=turn-off-confirm]`), `[data-vault-done]` after success.
  Tests: `tests/vault.rs` (`support/credentials.rs` `Failures.failing_put`
  fails one put; a Windows-only test holds the file open so it cannot be
  removed). Smoke: `vaultUpkeep` (after `vault`: change + restart, turn
  off + restart, turn on + profile + restart + start over).
- Locking the vault while the app runs (#96, `src/credentials/locker.rs`):
  on demand, on idle, and when the computer locks or sleeps (part 2, below).
  `ActiveStore::lock()` → `Ok(true)` Unlocked → Locked (the `Vault` is
  dropped: its `Zeroizing` key and `Body`'s `Drop` wipe), `Ok(false)` if
  locked already, `NoVault` off, `Missing`. `VaultLocker::new(Arc<ActiveStore>,
  SessionManager)`: `lock()` = store lock + `SessionManager::forget_logins()`
  + `forget_key_passphrases()` + every `on_lock(Fn)` hook, run after the
  store is locked (the shell's: `JobPlans` → `KeptPlans::forget_for_lock`,
  the Files tabs → `FileBrowsers::forget_logins`); idle:
  `set_idle_minutes(n)` (0 never, clamped to `MAX_IDLE_LOCK_MINUTES` =
  1440; resets the wait), `input()` / `input_at(Moment)`,
  `lock_if_idle(now: Moment)`. `Moment { monotonic: Instant, wall:
  SystemTime }` (`now()`, `after(d)`): either clock past the wait locks
  (`Instant` does not count sleep on Linux); a wall clock set back counts
  as no time.
  Preference `vault_lock_minutes` (`vaultLockMinutes`, 0 by default).
  With the computer (part 2): `set_lock_with_computer(bool)` (off in a new
  locker), `locks_with_computer()`, `computer_locked()` → locks as
  `lock()` does if it is on and the vault `Unlocked`, else nothing (no
  hooks run); whether it locked. Platform-neutral: the core never looks at
  the system. Preference `vault_lock_with_computer`
  (`vaultLockWithComputer`), **on by default** (and for a file written
  before it): it only matters with the vault on, costs the master password
  typed again, and keeps sessions connected; a computer locked or asleep is
  one walked away from. Shell: `src-tauri/src/computer_lock.rs`, the one
  platform-specific part: `ComputerEvent::{Locked, Sleeping}`,
  `computer_event(app, event)` (the seam: → `computer_locked()`, emits
  `vault-changed` if it locked; it takes no workspace lock) and
  `watch(app)`, started from the setup when `Start.watch_computer` (true in
  `run`, false in the tests). Windows: a hidden top-level window on its
  own thread (`computer-lock`; a message-only window gets no power
  broadcasts), `GetMessageW` with NULL (the thread's messages too),
  `os::event_of`: `WM_WTSSESSION_CHANGE` with `WTS_SESSION_LOCK`,
  `WTS_CONSOLE_DISCONNECT` or `WTS_REMOTE_DISCONNECT` → `Locked`,
  `WM_POWERBROADCAST`/`PBT_APMSUSPEND` → `Sleeping`; the procedure's
  work is under `catch_unwind`. `RegisterSuspendResumeNotification` (modern
  standby) refused is logged. `WTSRegisterSessionNotification` refused (at
  login, before Terminal Services, `RPC_S_INVALID_BINDING`) is asked again
  on a `WM_TIMER` every 2 s, 60 times, then logged; the window stays for
  suspend. Linux: `zbus` 5 blocking (the version `tauri-plugin-opener`
  already brings, default features, so `cargo deny` sees nothing new;
  `deny.toml`'s zbus 5 advisories cover it): the system bus, logind's
  `Manager.PrepareForSleep(true)`, and for the session of
  `GetSessionByPID(own pid)`, else `GetSession("auto")`: its `Lock`
  signal and its `PropertiesChanged` (arg0 = the session interface)
  carrying `LockedHint` true (or listed as invalidated, then read back);
  GNOME and KDE lock by themselves and only set `LockedHint`
  (`SetLockedHint`), so that is the common path. The decision is
  `session_properties_event(interface, hint)` (tested on every system).
  Each stream on its own thread; when one ends (the bus went away) a
  `computer-watch` thread logs it and subscribes again every 5 s until it
  works (old threads end with their connection; a duplicate event is
  harmless, `computer_locked` does nothing when locked). No delay
  inhibitor is taken, so the lock may run on resume (`docs/trust.md`). A
  failure to watch is written to stderr ("the computer locking or
  sleeping is not watched: ..."), and without a session only sleep is
  watched. macOS: not watched (`os::watch` refuses). `adopt_preferences`
  sets the locker's flag on every save; setup sets it at start. Interface:
  `VaultSection`'s `[name=vault-lock-with-computer]` checkbox "Lock when
  the computer locks or sleeps", while the vault is on.
  `Profiles::vault_locked()`. The agent needs nothing new: a locked
  `ActiveStore` already answers `locked`. Shell: `VaultLock` state,
  `vault_lock` (→ `"locked"`, `VaultFailure` if off), `vault_user_input`,
  a thread checking `lock_if_idle(Moment::now())` every `IDLE_LOCK_CHECK`
  (10 s); the interface reports only real input (`userInput.ts`: a window
  mounting is not input),
  `adopt_preferences` sets the minutes; `vault_lock`, `vault_unlock` and the
  idle lock emit `vault-changed` (status) to every window (`onVaultChanged`
  in `vault.ts`; `followProfiles` refetches on it; `VaultSection` follows
  it). Reconnects: `sessions.md`. Interface: `window.md`. Tests:
  `tests/vault_lock.rs` (agent answers locked and again after unlock, off
  refused, a session stays connected and its reconnect is `VaultLocked`
  until unlocked, typed and quick-connect passwords asked again by the lock
  alone, the idle clock and the wall clock, the hooks, a lock during a
  reconnect's work-out, a Files tab's SCP login dropped, a telnet host's
  login answers dropped), `tests/vault_lock_passphrase.rs` (a remembered
  key passphrase asked again; a binary of its own, since every lock
  forgets the process's remembered passphrases and the other lock tests
  run in parallel in one process: one of their locks between remembering
  and the next session made it ask, a flake seen once on CI),
  `tests/kept_plans.rs` (a plan dropped by the
  lock refuses as `VaultLocked`), `src-tauri/src/tests/vault_lock.rs` (the
  commands, `vault-changed`, `ReconnectFailure.locked`; it holds
  `TestApp::owning_saver` because locking forgets the process's
  remembered passphrases), `src/lib/VaultLock.test.ts`,
  `TerminalSession.test.ts` ("a reconnect while the vault is locked"),
  `FilesTabVaultLock.test.ts`. Part 2: `tests/vault_lock.rs`
  `the_computer_locking_or_sleeping_locks_the_vault_when_wanted`,
  `with_the_vault_off_the_computer_locking_does_nothing`,
  `locking_with_the_computer_is_a_preference_on_by_default`;
  `src-tauri/src/tests/vault_lock.rs` (events injected with
  `TestApp::computer_event`: on by default locks and tells the windows,
  off does nothing, turned on again takes effect at once, vault off
  nothing, a `LockedHint` change read by `session_properties_event`
  locks); `computer_lock.rs`'s `the_session_s_locked_hint_becoming_true_is_a_lock`,
  and Windows-only `the_window_s_messages_mean_a_lock_or_sleep` and
  `the_system_takes_the_hidden_windows_registration` (registers the real
  window, gives no event); `VaultLock.test.ts` (the checkbox on, turned
  off and saved). Smoke: `lockWhileRunning` (inside `vault`,
  before `vaultUpkeep`; ends by setting the idle minutes in Preferences and
  reading `vault_lock_minutes` back from `preferences.yaml`, then the
  computer checkbox: checked as it starts, clicked off and on, each read
  back as `vault_lock_with_computer: false|true`; it cannot lock the
  machine). Not verified by a test: a real Windows lock, suspend or
  hibernation, logind's real signals (ROADMAP, "Not verified yet"). Known limits
  (in `docs/trust.md`): the copy of a target an open connection's task
  holds is let go when it ends, not overwritten; a job running at the lock
  finishes the hosts it has connected to, and its hosts still waiting lose
  their logins and fail with `job::HOST_VAULT_LOCKED` (part 3: the job's
  `JobLogins` is held by `SessionManager::hold_logins`; jobs.md, "Vault
  lock and a running job"); `enodix-cli tunnel` chains
  are another process and keep what they read from the agent.
- Credential agent (#49, `src/credentials/agent.rs`).
  `AgentEndpoint::for_data_folder(dir)`: Windows
  `\\.\pipe\enodix-agent-<24 hex of the lower-cased absolute folder's
SHA-256>`, else `<dir>/agent.sock` (so the smoke's and tests' data folders each get their own).
  `AgentServer::start(endpoint, Arc<dyn CredentialStore>)` (own thread,
  current-thread tokio runtime; dropping stops it): Windows pipe created
  as first instance (`AgentError::InUse` if it exists), remote clients
  rejected, DACL `D:P(A;;GA;;;<user SID>)` (read back as `FA` in the test);
  Unix socket bound as `agent.sock.<pid>`, chmod 0600, then renamed into
  place (#127: a client never sees it open to others), peer uid checked
  against the socket's owner, a stale socket replaced. Protocol (private): one JSON line each way,
  requests `status` / `profile {scope,name}` / `secret {scope,name}`,
  answers `status` / `profile` / `secret` / `locked` / `failed`; buffers
  holding secrets are zeroized; store calls run in `spawn_blocking`.
  `AgentStore::connect(&endpoint)` → `None` if nobody listens (Windows
  retries a busy pipe 5 s; opens with `SECURITY_IDENTIFICATION` so the
  server cannot impersonate it, then refuses with `AgentError::NotOurs`
  if the pipe's server process (`GetNamedPipeServerProcessId`) runs as
  another user SID: the name is predictable, so it can be squatted;
  Unix (#127): the path must be a socket (`symlink_metadata`: a file or a
  link → `AgentError::NotAgent("… is not a socket")`), owned by `geteuid`
  (else `NotOurs`), with no group/other bits (`NotAgent("… can be opened by
  other users (mode …)")`), and the connected peer's uid (`SO_PEERCRED`,
  `getpeereid` off Linux) this user's (else `NotOurs`): a data folder shared
  with others could hold another user's socket. Missing / nobody listening
  → `None` as before; answers capped at 1 MiB); `status()`;
  implements `CredentialStore` for `get`/`get_secret` only (the rest
  refused; locked → `VaultError::Locked`'s text), so `Profiles`/`Secrets`
  run over it unchanged. New trait method `CredentialStore::vault_status()`
  (default `Off`; `Vault` → `Unlocked`; `ActiveStore` → its status;
  `AgentStore` → the remote one, `Locked` if it cannot ask).
  `Profiles::host_profile(id)` → the resolved SSH profile with secrets
  (`NotFound`, `Invalid("… has no credential profile")`, `NotSetUp`).
  Output types for the binary (format 1, `Debug` hides secrets, wiped on
  drop): `HostCredentials { format, host, profile, username, auth
(ProfileAuth's serde: password | private_key {key_file, passphrase} |
agent), enable_secret }`, `NamedSecret { format, name, value }`. Shell:
  `Shell.credentials` is `Arc<ActiveStore>`; setup starts the agent on the
  data folder (`CredentialAgent` state; a failure is logged and the app
  goes on; a squatted name thus only disables the agent). Since #95 it
  no longer trusts every process of the user for every scope: see the
  next entry. Tests:
  `tests/credential_agent.rs` (memory store, unlocked vault, locked then
  unlocked `ActiveStore`, read-only, two clients, second server refused,
  the DACL / socket mode; refused cases since #127: Windows
  `a_client_that_is_not_the_current_user_cannot_open_the_pipe`, another
  user played by this user's token with its SID deny-only (impersonated
  on a thread: read and read-write refused, while a default-DACL pipe
  stays readable to it, the control), Unix
  `a_socket_others_can_open_or_a_path_that_is_no_socket_is_not_asked`
  (mode 0666, a file, a symlink to another agent's socket). Not playable:
  a real other user, so neither the pipe server SID check nor the Unix
  owner and peer checks are refused in a test).
- Who the agent answers (#95, `src/credentials/access.rs`).
  `AgentServer::start(endpoint, store, Arc<AgentAccess>)`. `AgentAccess`:
  `new()` (answers nothing), `open_to(scope)`, `set_open_scopes(..)` (the
  shell's `answer_for`, in `Shell::open` and after a reload: the open
  workspace's `credential_scope()`), `grant(job, scope, profiles)` →
  `JobGrant` (token: 32 bytes of `getrandom` 0.3 as 64 hex, `Debug` hides
  it; dropped = revoked), `JobGrant::admit(Option<Members>)` (crate) once
  the job's `Tree` runs: `process::Tree::members()` is a `Weak` of the
  Windows job object (the tree's `Arc` stays the one strong handle, so
  kill-on-close still works) or the Unix process group the keeper holds;
  `None` (`Held::Unheld`) refuses the token saying the processes could not
  be held together. `recent()`: newest first, ordered by a turn counter
  (not the clock), up to `RECENT_REQUESTS` (100) that handed something out
  and 100 that did not, kept apart so the second never pushes out the
  first. `on_request(fn)`: told only of new entries (the shell emits
  `credential-agent-request` with the `AgentRequest`).
  `AgentRequest { at_ms, kind, scope, name, program, process, job,
outside, refused, found, count }`: `outside` = the asker is no job's
  process (also for a job's token shown from outside it), `found` =
  something was handed out (an answer of nothing is not), `count` =
  requests that handed nothing out, the same in every field but the
  time, folded into one.
  Protocol: a `token` field on `profile` / `secret` requests, answer
  `refused {message}` (`AgentStore` → `StoreError("the app refused to give
it out: …")`). `answer` asks `AgentAccess::check` (→ `Verdict` or the
  refusal, recorded at once), then the store, then records with
  `answered(.., found)`. `serve_connection` waits `REFUSAL_DELAY` (25 ms)
  before each answer of nothing (refused, or `None` from the store) after
  `REFUSALS_BEFORE_DELAY` (20) on one connection.
  The asker of each connection: Windows `GetNamedPipeClientProcessId`, the
  process opened at accept (`PROCESS_QUERY_LIMITED_INFORMATION`),
  `QueryFullProcessImageNameW`, membership `IsProcessInJob`; Unix
  `peer_cred().pid()`, `/proc/<pid>/exe` (Linux only; elsewhere no program
  name), membership `getpgid(pid) == group`.
  Rules (`decide`): first the grant whose members the asker is
  (`Grant::has`): a job's process gets that grant whatever it shows (no
  token: the same; another job's token: refused, "not one of the job's
  processes"), only its hosts' and their jump hosts' profiles (folded
  names) and its scope's secrets. Otherwise a token is refused (unknown or
  ended, not started, unheld, or shown from outside its job), never
  downgraded to no token; no token: the open scopes only, and only after
  the user's yes (`Decision::Ask`). Refusals never say whether a profile
  exists; one outside every job (no job named) tells the asker only
  `REFUSED` ("refused"), the reason staying in the record.
  The question (`ask`, `wait_for_answer`): an `AgentQuestion { id,
program, process, caller, caller_process, scope, kind, name, at_ms }`
  per request (no joining of waiting requests). `caller` is shown only,
  never trusted (review round 5, R5-1: on Windows a starter names any
  process of the user as the parent, `PROC_THREAD_ATTRIBUTE_PARENT_PROCESS`):
  the asker, or, when its file is `CLI_NAME` (`enodix-cli`, any folder,
  `.exe` or not), the nearest ancestor that is not; read at connect by
  `peer::ancestry` (Windows: a Toolhelp snapshot for parents,
  `GetProcessTimes` for the start, `QueryFullProcessImageNameW`; Linux:
  `/proc/<pid>/stat` field 4 and 22, `/proc/<pid>/exe`; elsewhere
  nothing), walking up while each parent started before its child, at
  most 16 deep, the ancestors kept (Windows: opened) for
  `descends_from_job`. A yes is proven by an `AgentApproval` (32 random
  bytes, hex; `Debug` hides it): `answer_question(id, true)` makes one,
  keeps it in `approvals` with an `AgentDecision { id, program, process,
caller, scope, at_ms, until_ms }` and `APPROVAL_LIFETIME` (8 h,
  `set_approval_lifetime`), and the requests waiting on the question get
  it in `Verdict.approval`; the agent's answer carries it
  (`Answer::Profile/Secret/Locked { approval }`). A request shows one in
  `Request::{Profile, Secret}.approval`; `decide` allows a tokenless asker
  outside every job with a live one for its open scope (`approved`), else
  asks. A job's member is decided by its grant first: an approval is
  never looked at and never handed out there. A no is not kept. Client:
  `AgentStore::with_approval`, `received_approval()` (the one handed to
  this connection, which it then shows on its later requests). No asker
  path (macOS): refused, nobody asked. An asker
  whose ancestor is one of a live grant's members (`descends_from_job`)
  is refused with no question. The request waits on a `Condvar` until
  `answer_question(id, allow)` or `QUESTION_TIMEOUT` (60 s,
  `set_question_timeout`); at the timeout the question closes and frees
  its place (`close`, `on_question_closed(fn(u64))`, the shell emits
  `credential-agent-question-closed`). `decisions()` /
  `forget_decision(id)`; shell `credential_agent_decisions`,
  `credential_agent_forget { id }`; interface `AgentDecisions.svelte` in
  the Credentials view (`[data-agent-decisions]`,
  `[data-agent-decision=<id>]`, `[data-agent-decision-forget]`). The card
  writes paths and names out with `visible()` (`platform::invisible`'s
  set) in an isolated left-to-right run, and its body scrolls under a
  maximum height so the buttons stay (`[data-agent-question-caller]`,
  `[data-agent-question-covers]`). Tests:
  `tests/credential_agent_escapes.rs`, built only with the `escape-tests`
  feature (off by default: it starts processes through WMI and names a
  false parent, and antivirus programs quarantine it; run it with `cargo
  test -p enodix-core --features escape-tests --test
  credential_agent_escapes`, as CI does on both runners; `testing.md`) (a
  copy of the test binary named
  `enodix-cli`: a script that hands its approval to its next run on stdin
  is asked once, a second script asks again with its own; after a yes by
  hand the same file started for a job by WMI asks again, by `setsid` is
  refused with no question; the reviewer's case, a binary a WMI-started
  process starts naming the approved script as its parent, asks again; a
  no is not kept), `tests/credential_agent_jobs.rs` (a job's process
  showing a valid approval gets only its job's profiles, is never asked,
  and is handed none), the ancestry unit tests in
  `access.rs`, `credential_agent.rs` (a wrong, made-up, token-shaped,
  taken-back or expired approval asks again; it holds only in its own
  open workspace; it is in no record, question, decision list or `Debug`;
  timed-out questions close and leave room), the card's tests (a
  `U+202E` path written out). At most `MAX_WAITING` (8)
  requests wait at once and `MAX_QUESTIONS` (4) questions are open;
  beyond, refused at once. `questions()` lists the open ones. The shell's
  questioner emits `credential-agent-question` to the main window only
  when it is visible, not minimised and the vault is not locked;
  `credential_agent_questions`, `credential_agent_answer { id, allow }`.
  Interface `AgentQuestionCard.svelte` (main window only:
  `[data-agent-question=<id>]`, `[data-agent-question-program]`,
  `[data-agent-question-allow]`, `[data-agent-question-refuse]`; no focus,
  no key answers it). Smoke: `vault` starts `enodix-cli credentials`
  without waiting, waits for the card, checks it names `enodix-cli.exe`,
  clicks Allow, then checks the login. `AgentStore::connect` asks with
  `AgentToken::from_environment()` (`AGENT_TOKEN_VARIABLE`),
  `connect_with(endpoint, token)` explicitly.
  Script jobs: `ScriptOptions.agent: Option<Arc<AgentAccess>>` (the
  shell's `job_start` sets it); the plan's `PlannedScript { scope,
profiles }` (`job::script_profiles`, made when planned: a kept plan run
  later uses the profile names of then); `execute` removes any inherited
  token, sets the grant's after `options.environment`, admits after
  `process::start`.
  Interface: `AgentRequestNotice.svelte` (requests with `outside`; what
  was handed out stays until dismissed, the rest counted:
  `[data-agent-notice]`, `[data-agent-notice-item=given|stolen|refused]`,
  `[data-agent-notice-more=given|stolen]`, `[data-agent-notice-dismiss]`),
  the Credentials view's **Asked by programs** (`[data-agent-requests=
given|nothing]`, `[data-agent-request=<name>]`,
  `[data-agent-request-found]`, `[data-agent-request-refused]`; reloaded
  from `credential_agent_requests` on each event).
  Tests: `tests/credential_agent.rs` (no token: nothing without a yes,
  nobody to ask, no answer in time, yes and no kept per program, one
  question for a flood and few waiting, the question names the program;
  a forged token; a grant before start and after drop; a
  flood of refusals and of names not there never pushes out what was
  handed out, folds, is slowed), `tests/credential_agent_jobs.rs` (this
  test binary as the asker inside a script job: its hosts' and jump
  host's profiles and nothing else, with or without its token; the token
  refused to the test process while the job runs and marked `outside`,
  after the job ended, to another running job's process; odd tokens; a
  token in the given environment replaced), the unit test of the unheld
  refusal, `tests/credential_agent_escapes.rs` (`escape-tests` only; the job's script starts
  the asker outside its job, `setsid` on Unix and WMI on Windows: nothing
  without a yes, the login after one; Linux: cancel ends a process that
  left the group), `src-tauri/src/tests/agent.rs` (the app asks; yes and
  no), `src/lib/AgentRequestNotice.test.ts`,
  `src/lib/AgentQuestionCard.test.ts`. Cancel on Linux:
  `process::linux::end_descendants` (stops then kills the script's
  descendants found through `/proc/*/stat` parents, whatever their group)
  before the group is killed.
  Known limits: a process a script has started outside its job (Windows:
  WMI, the task scheduler, a service, a program already running; Unix:
  `setsid`, a daemon) is any program outside a job: it gets nothing
  without the user's yes, and the question names its file; cancel cannot
  end it on Windows, on macOS, or on Linux once its parent has ended
  (`docs/trust.md`); the keychain read directly; the slowing is per
  connection. A review's test that seemed to show a job
  that never ended had overwritten the job's own interpreter batch file
  (`asker.cmd`) while cmd.exe ran it, so the interpreter itself started
  the waiting helper; with another name the job ends at once.
  For later issues: #159 (jobs without the window): the endpoint comes
  only from the data folder, so a headless runner beside a running app
  gets `InUse`; it needs an endpoint of its own given to the job, or a way
  to ask the running app for a grant, and under a schedule nobody sees
  the notice or the question, so it answers tokens only
  (`AgentAccess::new()` with no `on_question`: every tokenless request is
  refused).
  #161 (sessions offered to scripts): grants are tied to jobs
  (`JobGrant`, profiles, `AgentRequestKind` Profile|Secret); sessions need
  a kind of their own and a grant a session's script can hold, and the
  tokenless path for the open workspace must never extend to driving a
  live session.
- Credentials view (#66). `CredentialsView.svelte` replaces the profiles
  dialog (gone, with `profiles.dialog`): `[data-credentials][data-mode=
list|edit|secret|delete|deleteSecret]`, header `[data-profile-new]`;
  every form opens in the view in place of the lists (Escape or Cancel
  goes back): `[data-credentials-form=profile|secret]` titles over
  `ProfileForm` / `SecretForm`, confirmations `[data-credentials-confirm=
profile|secret]` (`[data-profile-action=delete]` /
  `[data-secret-action=delete]`). Lists: the vault's state
  `[data-credentials-vault=off|locked|unlocked]` (from `profiles.vault`)
  with `[data-open-vault]` (Preferences), `[data-profiles-needs-vault]`
  without a keychain, profiles `[data-profiles]` rows
  `[data-profile=<name>]` (no secrets: username, login kind, enable
  secret) with `[data-profile-edit]` (also renames) /
  `[data-profile-delete]`; missing ones first, `[data-profile-missing]`
  (warning colour) with `[data-profile-setup]` (the form with the name
  fixed); none at all → `[data-profiles-empty]` (what a profile is and,
  since #116, where a host names one) + `[data-profile-first]`; under a
  list, `[data-profiles-use]` says a host uses the profile named in the
  Credential profile setting of its details or its folder's (#116; the
  setting has a note too, and a typed login `[data-credentials-hint]`,
  see `window.md`); secrets as in #37 (`[data-secret-new]` on the
  Secrets heading). Leaving the view (another rail icon) drops an open
  form. Smoke: `openProfiles(evaluate)` shows the view with its lists,
  `newProfile(evaluate)` opens the form; parts switch back to Hosts
  (`showSideView(…, "hosts")`, then `showDetails` where they edit the
  host) before using the tree or restarting, since the side view is
  remembered. `credentialProfiles` checks the empty state, rename (the
  old name then missing) and delete; `vault` sets up a missing profile
  and checks the vault state off → unlocked; `noKeychain` as before in
  the view.

- Security review (2026-11-22): new master passwords need 8 characters
  (`MIN_PASSWORD_CHARS`, create, turn on, change; unlocking an older short
  one still works). A key derivation may cost at most 1 GiB, 10 passes
  and 8 lanes (`MAX_MEMORY_KIB`, `MAX_ITERATIONS`, `MAX_PARALLELISM`,
  `within_limits`; until #98 they were 4 GiB, 16 and 16). `read_sealed`
  checks the header against them before anything else is derived, so
  `Vault::check` (and `enodix-cli`, before it asks for the password),
  `unlock` and every reread refuse such a file as `Damaged`; `derive_key`
  checks again, and `create_with` refuses such parameters as `Invalid`.
  A vault file over 32 MiB (`MAX_FILE_BYTES`) is refused as `Damaged`
  before it is read (`read_bounded`), and `Vault::write` refuses to write
  one: `Invalid` (`too_large`: the size, the bound, the largest secret
  over 64 KiB or the counts), before anything is written, so the file and
  the store's contents stay as they were. 32 MiB: an entry of the largest
  size Credential Manager takes is about 5.5 KB sealed, some 6,000 of
  them. The dev profile optimises `chacha20` and `poly1305`, as the tests
  seal tens of megabytes. Tests: `edge_vault.rs`
  `a_header_asking_more_work_than_the_app_ever_writes_is_refused_at_once`,
  `a_vault_file_larger_than_any_vault_is_refused_before_it_is_read`,
  `a_vault_is_written_up_to_the_size_it_may_be_read_and_not_beyond` (at
  the bound and one byte over), `a_vault_growing_over_the_bound_keeps_its_last_file`.
  `WrongPassword` says the file may have been altered. On Unix the `private` module makes
  the vault, its temporary files and its lock 0600 and its folder 0700,
  and tightens existing ones at unlock and at `make_folder`. The Linux
  agent trusts `geteuid()`, no longer the socket file's owner read after
  the rename. The uninstaller removes `ENODIX_KEYCHAIN_PREFIX` from its
  environment before `clear-keychain --yes` (`hooks.nsh`; the sandbox
  installer check sets it to the other program's prefix and requires that
  program's entry to stay).

- Where a stored login goes (#93, `src/credentials/places.rs`).
  `LoginPlaces` (`in_data_folder(dir)` = `<data folder>/login-places.json`,
  `LOGIN_PLACES_FILE`; `in_memory()`; read on every call; an unreadable
  file is never written over, as `approvals.json`, holds no place and
  approves no folder: `folder_access` → `Unapproved { id, approved: [] }`,
  which the card words as "the file cannot be read"
  (`[data-folder-approval-unreadable]`), and the yes cannot be kept):
  `hosts` = per credential scope + host id the `LoginPlace { address, port }`
  its profile last logged in at (`last`, `remember`; `same` ignores the
  address's case), `folders` = per workspace id the approved folders
  (`resolved_path`). `folder_access(&ws)` → `FolderAccess::Approved |
  Unapproved { id, approved }` (no id, or no folder kept yet for the id, or
  this folder kept = approved; reads only), `note_folder(&ws)` (the shell,
  at every open and reload: keeps the folder when the id has none yet, so
  the first folder seen is approved by itself), `approve_folder(&ws)`.
  `Profiles::with_places(places)` (without it nothing is checked: tests,
  `Profiles::new`): an unapproved folder → `profile()` is `None` (so
  `login` is `NotSetUp`, jump hosts ask, `host_profile`/`profile_target`
  `NotSetUp`), `save`/`delete` → `ProfileError::FolderNotApproved`
  (`list`/`missing` unchanged); `folder_approved()`. Legs: the host's own
  profile login (over SSH, or over telnet or serial when `answer_login`
  answers it, #131) and each jump host's with a usable profile; each leg
  has a `LoginWay` (`Ssh` default, `Telnet` at the address and the port or
  23, `Serial` at the serial port's name with port 0), kept apart in
  `login-places.json` (`KeptHost.way`, left out for SSH, so older files
  read as SSH; `last_by` / `remember_by`; `last` / `remember` are SSH) and
  said in `AddressChange.way` ("sw1 was the serial port COM3 and is now
  the serial port COM4"; `addressChangeText` in `credentials.ts` the
  same). `accept_address` takes the way of the shown change of the host
  itself (SSH if none was shown). A telnet or serial leg's secret is the
  password, and the enable secret when the host's `enter_enable` is on
  (#131: then a key or agent profile's move asks too);
  `sends_secret` = password auth, or (the host only) a non-empty enable
  secret. `address_changes(id)` → every `AddressChange { host, name,
  profile, was, now, sends_secret, jump_host }` (Display "r1 was 10.0.0.1
  and is now 203.0.113.9", ports said when they differ or are not 22, "the
  jump host bastion was …"). `login_with` (not serial) →
  `HostLogin::Moved(AddressChanges { host, changes })` when a leg that
  sends a secret moved (the host's own leg over SSH, and over telnet or
  serial with `answer_login`; telnet checks the jump hosts, serial none).
  `Profiles::with_approvals(approvals)`: a workspace platform definition's
  login patterns are used only once approved (#131). `profile_target`, `jump_hosts` (so `prompted_target`,
  `telnet_target`, `jump_hosts_through`) `settle`: refused with
  `ProfileError::AddressChanged` while one waits, else every leg's place is
  kept (first login, or a key/agent login's new address: said, not waited
  on). `host_profile` settles too, so a host only scripts or the cli
  reach is kept and guarded. `accept_address(id, shown)` keeps every leg's
  place of now only if each waiting leg (`sends_secret`; key and agent
  moves are kept by settling, never asked) is in `shown` (the changes the user
  was shown) at the same `now`, and no shown leg is elsewhere now; else
  `ProfileError::AddressChanged` with the changes of now (a reload between
  the card and the click). A
  failed write of a place is ignored (the next login is a first one).
  Decision on keys and the agent: not waited on, as neither gives the
  device anything reusable (the agent's forwarding has its own approval,
  per address); `HostKeyQuestion.moved` says it (`sessions.md`). Shell:
  `Shell.places`, `shell.profiles(ws)` (every `Profiles` of the shell;
  locks nothing), `login_address_accept { id, changes }`, `workspace_folder_access`,
  `workspace_folder_approve` (emits `profiles-changed`); `answer_for` opens
  the agent's scope only for an approved folder; `host_login` →
  `LoginView::Moved`. Cli: `credentials <ws> <host>` and `tunnel` use
  `with_places` on the data folder. Named secrets: `Secrets::with_places(
  &places, &ws)`: an unapproved folder → `get`, `add`, `replace`, `delete`
  → `SecretError::FolderNotApproved` (`list` unchanged); used by the
  shell's `with_profiles` (`secret_save`/`secret_delete`), `enodix-cli
  credentials secret` and `netbox`. Interface: `credentials.ts`
  (`HostLogin` kind `moved`, `addressChangeText`, `acceptLoginAddress(
  changes)`,
  `folderAccess`, `approveFolder`), `AddressCheck.svelte`
  (`[data-address-check]`, items `[data-address-change=<host id>]`, buttons
  `[data-address-check=stop|go]`, Stop focused, Escape stops), shown by
  App's connect view (`view.kind === "moved"`, pane-scoped; `quiet`
  connects skip the host) and by `TerminalSession` for a refused reconnect
  (`ReconnectFailure.confirm`); `FolderApprovalNotice.svelte` in the
  bottom notices (`[data-folder-approval]`, `[data-folder-approval-folders]`,
  `[data-folder-approval-action=approve|dismiss]`; asked again on each
  workspace revision unless dismissed for that root and id). FilesTab: a
  `moved` login asks for a typed login, saying why. Tests:
  `tests/login_address.rs` (password waits, nothing reaches the new
  address, yes connects and is kept; typed login not held back; enable
  secret waits with a key; key login goes on and the host-key card says
  it; a jump host's password, telnet through it; a job skips the host;
  automatic reconnect refused, by hand asks, after the yes reconnects; a
  moved jump host stops the automatic one whatever the login; a second
  folder with the same id, its secrets too; the file kept and an
  unreadable one left; an unreadable one approves no folder; a yes keeps
  only what was shown; a typed login's reconnect by hand asks;
  `host_profile` keeps the first place; a file connection's host-key
  question says the move; nothing without places), `src/lib/AddressCheck.test.ts`,
  `src/lib/FolderApprovalNotice.test.ts`, `TerminalSession.test.ts` ("a
  host whose address changed"). Smoke: `credentialProfiles` (smoke-r1
  moved to `127.0.0.2`, where nothing answers, as the test server
  listens on 127.0.0.1 only: Enter's reconnect asks, Stop; double-click
  asks in the connect view, Send it there keeps the address and the try
  fails; moved back the same way, and it connects), `workspaces` (a copy of the smoke workspace's
  `_workspace.yaml` in `customers/copy-of-smoke`: the card, approve).
  Known limits: a new host naming an existing profile, or a host whose
  profile never logged in here, has nothing to compare with (its first
  login is kept silently); the places are per host id, so a host moved or
  renamed in the app (new id) is a first login again; two app copies
  writing `login-places.json` at the same moment can lose one entry (no
  file lock, as `approvals.json`); an unreadable file holds no place
  (`last` is `None`), so address checks start over until it is mended,
  and a workspace with no identifier (profiles under its path) is never
  asked about its folder: for it the unreadable file still fails open;
  the Credentials view lists an
  unapproved folder's profiles (names only) though they are not used.
  Not verified: the smoke steps (written, not run in this lane).

- The Linux keychain and files only you can read (#97).
  `KeychainStore` on Linux (`credentials/keychain.rs`, `mod os` for
  `target_os = "linux"`): the Secret Service through `secret-service` 5
  directly (feature `rt-async-io-crypto-rust`: pure Rust, zbus 5 over
  async-io as tauri-plugin-opener already has it, no libdbus or OpenSSL at
  build time). First built on `keyring-core` + its zbus store; the #97
  review dropped them: that store unlocks with prompts (`unlock_all`,
  `create_item` into a locked collection) that have no timeout, under a
  process-wide mutex, which froze sync commands. An entry is an item
  in the default collection, attributes `service` = the name up to the
  first `:` (`<prefix>` / `<prefix>.secret`), `username` = the whole
  Windows-style name (`<prefix>:<scope>:<lower name>`), `application` =
  `CARGO_PKG_NAME` of the core (`enodix-core`), label `<name>:
  <comment>`, secret = the same JSON. `ours()` skips an item whose
  `application` is another's; `item()` prefers one with the attribute,
  else a legacy one without it: `items()` returns every app item of the
  name, own first; a read takes the first, `matching` lists each name once,
  a write keeps the first (adding the attribute to a legacy one,
  migration) and deletes the rest, a delete removes them all.
  `CreateItem` and `Item.Delete` are called on the bus directly
  (`create_empty`: an empty secret over a plain session of its own, then
  `set_secret` through the crate's DH session; `delete_item`): a prompt
  in the answer (the keyring locked in between) is `Prompt.Dismiss`ed and
  the call refused as locked, where the crate would show it and wait with
  no timeout while holding the connection's mutex. A call that outlives
  `CALL_WAIT` says a change asked for may still be made. No prompts anywhere: each
  call (`call()`, on a thread, waited `CALL_WAIT` = 15 s; the bus has
  `method_timeout` 5 s so the thread ends) first checks
  `get_default_collection().is_locked()` and refuses with `LOCKED` ("the
  keyring is locked: unlock it in your desktop (Seahorse, ...) then try
  again"); an app item found locked in another collection is refused the
  same way. A filter `X:...*` searches
  `{service: X}` (exact: `<prefix>x` is another service) and keeps names
  starting with the text before `*`. Writes and deletes are read back
  (not kept → error), like Windows. `check_fits` is Windows only (no size
  bounds). `KeychainStore::unavailable() -> Option<String>` (`is_supported`
  = none): Windows `None`; Linux a probe made once per process
  (`OnceLock`) on a thread of its own, waited for at most 5 s + 1
  (`ANSWER_WAIT`; every D-Bus call of it has that timeout, so no thread is
  left running); `KeychainStore::look_for()` starts it without waiting
  (the shell's `setup`, Linux): `SecretService::connect` (no bus, no service →
  "no Secret Service (GNOME Keyring, KWallet) answers in this session
  (<error>)") then `get_default_collection` (none, as in WSL with
  gnome-keyring but no login keyring → "the Secret Service has no default
  keyring to keep them in"), then the store; other systems "not supported
  yet". The shell's store choice and the cli's (`host_profile`, secrets,
  `clear-keychain`) already went through `is_supported()`, so both follow;
  the cli's refusal and `clear-keychain` now name the reason. Shell:
  `ProfilesView.no_keychain` (`keychain_absence`: the reason, or
  "ENODIX_CREDENTIAL_STORE=none turns it off" for the smoke's seam).
  Interface: `CredentialsView` `[data-profiles-no-keychain]` "No keychain
  is available here (<reason>), so profiles and secrets are kept only in
  the vault." whenever there is none (vault on or off);
  `[data-profiles-needs-vault]` now only says the vault is off and saving
  offers to turn it on. The shell's default store is
  `ActiveStore::deciding(decide, vault)`: `decide` (is_supported → a
  `KeychainStore`) runs the first time the keychain is needed (a
  `Keychain::Deciding` with a `OnceLock`), never in `setup`, so the window
  never waits for the probe. `vault_keychain`, `profiles_list`,
  `profile_save`, `profile_delete`, `secret_save`, `secret_delete` are
  async commands over `off_main` (`spawn_blocking`), so a slow Secret
  Service never holds the main thread. So is every other command that
  may reach the keychain, through `off_app`: each is an async wrapper
  over its unchanged body renamed `<name>_now` (`workspace_open`,
  `workspace_create`, `workspace_restore` (prepare_workspace lists the
  profiles), `vault_unlock`, `vault_turn_on`, `vault_turn_off`,
  `vault_start_over`, `host_login`, `login_address_accept`, the CSV, SSH
  config and session import previews and runs (`existing_profiles`),
  `job_plan`, `job_run_again`, `saved_job_plan`). A new command that reads
  profiles or secrets goes the same way. Tests: `tests/keychain.rs` and the cli's three
  keychain tests run on Linux against a real Secret Service
  (`testing.md`); `keychain.rs` `secret_service_items` (Linux): another
  program's item of the same name is ignored, a legacy item is read and
  gets the attribute; `tests/keychain_locked.rs` (Linux, only with
  `ENODIX_TEST_KEYRING_PASSWORD`) locks the default collection
  (`Collection::lock`) and checks every call refuses within 2 s with "the
  keyring is locked" and writes nothing, then unlocks by replacing the
  daemon (`$ENODIX_GNOME_KEYRING --replace --unlock`); cli `with_the_app_closed_and_no_vault_it_points_to_the_vault`
  and `clear_keychain_has_nothing_to_remove_without_a_keychain` run the
  binary with `DBUS_SESSION_BUS_ADDRESS` pointing nowhere
  (`run_without_keychain`); `CredentialsView.test.ts` (the note, and none
  with a keychain); smoke `noKeychain` checks the note and its reason and
  that it stays once the vault is on. Verified 2026-12-03 in WSL (Ubuntu
  26.04) against gnome-keyring 50 extracted without root
  (`apt-get download` + `dpkg -x`, `LD_LIBRARY_PATH`) under
  `dbus-run-session`: all 18 keychain tests (4 processes at once
  included) and the cli's 23; after the review the 20 keychain tests and
  the locked one. Not verified: KWallet, a real desktop's locked login
  keyring, the app itself against a Secret Service (WSLg has none), a
  Secret Service that hangs (the 5 s / 15 s bounds).
  Permissions (`crates/core/src/private.rs`, `enodix_core::private`, Unix
  only; nothing on Windows: the profile folders already keep other users
  out). `new_file(&mut OpenOptions)` (mode 0600 at creation), `write`
  (`fs::write` with it), `make_folders` / `make_folder` (`DirBuilder` mode
  0700 for what they create), `tighten(path)` (opened `O_NOFOLLOW |
  O_NONBLOCK`, `fstat`, `fchmod` to `mode & !0o077`; a link → error,
  nothing changed; not a file or folder → left), `private_folder(path)`
  (created, then 0700 through an `O_NOFOLLOW | O_DIRECTORY` handle; a link
  is left), `private_folders(&[..])` (every start, synchronously, in the
  shell's `setup` before `data_folders::settle`: data, local and the app's
  log folder), `tighten_tree(root)` (top-down, `DirEntry::file_type`, links
  neither changed nor entered; failures collected) and
  `tighten_once(&[..], record)` (unless `<local>/.private`
  (`TIGHTENED_FILE`) holds `1\n`: walks each folder not inside one walked,
  then writes the record 0600 even if some failed; the shell runs it on a
  `std::thread` beside the start, failures to stderr). Created 0600 / 0700:
  session logs and their folders (`logging.rs` `open_part`,
  `create_host_folder`), job results (run folder, host files, `run.yaml`
  and its temporary, the cleaned file, the #94 marker), config versions
  and their folders, the unchanged note, `known_hosts` (and every
  `known_hosts::write_atomically` user: approvals, login places) and its
  lock; the vault's own `private` module now uses these (no following of
  links); since the review also the agent's approvals
  (`session/agent_approval.rs`), preferences, `app_state.rs`, the Python
  environment's `python.yaml`, layouts (`layout/library.rs`) and the
  agent's folder. `private::write` opens `O_NOFOLLOW` and chmods an
  existing file with loose bits through the handle before writing. The
  cli's `data_folder()` / `local_folder()` pass through `kept_private`
  (0700 when the folder exists). Not changed: exports, a git repository
  of config versions (follows the umask, as `trust.md` says),
  files a user downloads, the Python environment's own files (tightened by
  the upgrade walk only). Tests: `tests/private_files.rs` (`#![cfg(unix)]`):
  a session log, a job run, a config version and `known_hosts` are 0600 in
  0700 folders; folders made private, a link left; the upgrade walk
  tightens once (8 entries, an executable keeps x, links to a file and a
  folder outside untouched, the record 0600, a second call walks nothing);
  `tighten` on a link changes nothing. Not verified: a real upgrade of a
  large data folder (the walk's time), the app's start on Linux with it.
