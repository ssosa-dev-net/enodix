# Files

File connections (a login with no terminal) and SFTP on them: what the Files tab (#103) and the transfer engine (#105) stand on. The prototype and its findings are #96 (branch `prototype/96-files`, not merged); the map is #95, closed by its sweep (#108, below). The user's page is `docs/files.md` (what each platform needs, the known limits, the trust facts): keep it in step.

- `src/session/connection.rs` — `FileConnection`, public as
  `enodix_core::files::FileConnection` (#101). It logs in exactly as a
  terminal session does: `ssh::open_connection` and `open_shell` share
  `connect_device`, and the file connection stops before `start_shell` (the jump chain, host-key checks, the login flow, legacy
  crypto, connect timeouts, keepalives all come from `connect_jumps` /
  `connect`; so does the host's proxy for the first hop, #127,
  `sessions.md` "Proxies"). Build the target with `Profiles::profile_target` /
  `prompted_target`, as for a session. Two ways to open:
  - attended: `FileConnection::open(target, known_hosts) -> Opening`
    (returns at once; needs a runtime). `Opening::next()` gives
    `OpeningEvent::HostKey(HostKeyQuestion)` (decide with
    `decide_host_key`), `Prompt(LoginPrompt)` (answer with `answer`; jump
    hosts' questions are named "Jump host <id>" as for sessions), then
    `Opened(FileConnection)` or `Failed(OpenError)`, then `None`.
    Dropping the `Opening` gives up and closes whatever was connected.
    A key trusted once is asked about again on the next connection.
  - unattended: `FileConnection::open_unattended(target, known_hosts)`
    → `Result<FileConnection, ConnectError>`: an untrusted key is
    `ConnectError::HostKeyRefused(question)` (cancelled), a login question
    `QuestionRefused(prompt)` (the answers channel is dropped, so the
    login fails); both display the jobs' reasons
    (`job::host_key_refused`, `job::login_question_refused`, now
    `pub(crate)`). Anything else is `Failed(OpenError)`.
- Ownership: `ssh::Connected` holds the device's connection then the jump
  hosts', nearest first; `close()` (async) or dropping it disconnects them
  in that order (a drop spawns the disconnects on the current runtime;
  with none, dropping the handles ends them in no order). It carries one
  channel at a time: a one-permit `Semaphore`, held by `Sftp` for as long as
  it lives (`StartError::Busy` otherwise). Never a terminal on it. The SSH
  window is russh's default 2 MiB (#96: lower windows cripple downloads).
- Loss: the device's `Client` handler has an `ended` watch (only for file
  connections; `Hop.ended`). russh's `disconnected` callback sets
  `Lost::Closed { message }` (the device sent a disconnect),
  `NotAnswering` (keepalive timeout) or `Broken(reason)`; the handler is
  dropped when the connection ends, which wakes the watch even when
  russh skips the callback. `FileConnection::lost()` resolves with it (or
  `Lost::JumpHost { name }` when a jump host's connection has ended
  meanwhile); `is_open()`. Known limit: when a jump host drops, which
  connection russh notices first decides whether `JumpHost` or the
  device's reason is given (only the device cut is tested).
- `OpenError::ClosedBeforeLogin` (in `session/mod.rs`, for sessions too):
  the device closed the connection before sending one byte of SSH (the
  `FirstBytes` recording is empty and russh says IO or `Disconnect`):
  "the device closed the connection before the login began; all its lines
  may be in use". IOS with every vty line taken does this (#96).
- `src/files.rs` + `src/files/sftp.rs` — SFTP with `russh-sftp` 3.0.1
  (pinned exactly in the workspace `Cargo.toml` beside russh).
  `FileConnection::start_sftp()` asks for the `sftp` subsystem on a new
  session channel (`Connected::subsystem`, within the connect timeout) and
  starts `SftpSession` over `channel.into_stream()`, wrapped in `Answered`
  (notes whether the device sent a byte). Outcomes:
  `Ok(Sftp)`; `StartError::NoSftp(NoSftp::Refused)` (subsystem refused);
  `NoSftp::ClosedBeforeReply` (the channel closed before SFTP's VERSION,
  before or after accepting: IOS-XE, and cEOS below privilege 15);
  `StartError::Connection(reason)` (lost, or no answer); `Busy`.
  **A channel the device closed in order is `NoSftp` even when the
  connection has ended since (#108).** IOS-XE ends the whole connection
  right after closing the SFTP channel it has no server for (as it does
  after an SCP transfer), so by the time `start_sftp` looks, the
  connection is often gone: the lab's CSR 1000v failed a file job with
  "its files cannot be reached: the connection was lost" while its Files
  tab fell back fine (a race). The device's handler (`ssh.rs`,
  `Followed.channels_ended`, a `ChannelsEnded`, only for file connections;
  the handler's `exit_status`, `channel_eof` and `channel_close`) notes
  each channel the device ends in order (an exit status, an EOF or a close
  on it);
  `Connected::channel_ended_in_order(id)` is final once the connection has
  ended (russh runs those callbacks before it marks the connection
  closed, so `start_sftp` reads `is_open()` first, then this). Rules: a
  `Failure` or a close read from the channel before the subsystem's reply
  (`SubsystemRefusal::Refused` / `Closed`) is the device's word whatever
  the connection did since (a channel that ends with only an exit status
  noted counts as closed too); a channel that ended without a word
  (`SubsystemRefusal::Ended`) is `NoSftp` only while the connection is
  up; after the reply, no SFTP byte and (the connection up, or the
  channel ended in order) is `NoSftp(ClosedBeforeReply)`, else a lost
  connection is `StartError::Connection`. A connection that drops without
  the device closing the channel is still not a fall back.
  Settings (private constants in `sftp.rs`, the values #96 measured and
  #105 kept): `REQUESTS_IN_FLIGHT` 64 reads and writes, `WRITE_SIZE`
  32 KiB (about 2 MiB in flight reaches the line; russh-sftp's 16 halves
  uploads), the stall rule: three connect timeouts with **no byte from the
  device** (#164; see the engine below). russh-sftp's own request timeout
  is a 24 h backstop (`REQUEST_BACKSTOP_SECS`): its per-request timer
  failed a request queued behind 2 MiB of others on a slow link while
  bytes still arrived. Every `Sftp` call goes through `Shared::guard`
  (`unless_stalled`) instead, which fails as `SftpError::Timeout` (so
  `FileError::TimedOut { after }` as before) when the `received` counter
  has not moved for the limit; `Answered` (the channel's stream) adds every
  byte read from the device to that counter. Streams (`RemoteReader`,
  `RemoteWriter`) are not guarded by themselves: the engine wraps them with
  `Sftp::watching`. `Sftp` is `Clone` (one session, shared by the browser
  and the engine). Also `open_read_at(path, offset)` and `open_write_at(path,
  offset)` (open without truncating, seek) for resume.
- `Sftp` operations, paths as the device's strings: `home()` (realpath of
  `.`), `list(folder)` → `Vec<RemoteEntry { name, kind: EntryKind::File |
Folder | Link | Other, size, modified, permissions: "rwxr-xr-x" }>`
  (hidden files included, `.`/`..` dropped, links as links: readdir gives
  lstat attributes), `stat(path)` (follows links; `name` = last part),
  `make_folder`, `rename`, `delete_file`, `delete_folder`, `open_read` →
  `RemoteReader` (`AsyncRead`), `create` → `RemoteWriter` (`AsyncWrite`;
  truncates; `finish()` waits for every write and the close). Streams hold
  the SFTP session (and so the channel) alive; their `io::Error`s carry a
  `FileError` (`get_ref`).
- `FileError` says what happened: `NotFound { path }`, `PermissionDenied
{ path }`, `AlreadyExists { path }`, `NotEmpty { path }`,
  `ConnectionLost`, `TimedOut { after }` (a request's stall; the open and
  the SFTP or SCP channel's start say their stage instead, #140 in
  `sessions.md`), `SessionEnded` (SFTP ended, the
  connection did not), `Refused { action, message }` (the device's message
  only when it says more than its bare code). SFTP v3 answers a bare
  `Failure` for a rename onto an existing name, a folder that exists and a
  folder that is not empty: on `Failure` the core looks (lstat of the new
  name, a listing) and reports `AlreadyExists` / `NotEmpty`. A rename onto
  an existing name is never retried by deleting it (it fails on every lab
  device, #96). An error after the connection ended is `ConnectionLost`
  (russh-sftp wakes pending requests with "sender dropped").
- The Files tab's browsing (#103): `src/files/browser.rs`, public as
  `enodix_core::files::{FileBrowsers, BrowserId, BrowserEvent, Listing,
  BrowseError, parent_folder, join_path, resolve_path}`.
  `FileBrowsers::open(host, target, known_hosts, start, platform)` (since
  #106 the host id the browser belongs to, and its platform for the SCP
  hint) gives `(BrowserId,
  UnboundedReceiver<BrowserEvent>)` (needs a runtime): a task opens the
  connection attended (`HostKey { question }` / `Prompt { prompt }` out;
  `answer`, `decide_host_key`, `cancel` in, through a command channel),
  starts SFTP, lists `start` (falling back to the login's folder with a
  `notice` naming why) and sends `Connected { listing, notice }`, or
  `TransferOnly { reason, hint, folder }` (no SFTP, after `start_files`
  fell back to SCP: #106, below) or `Failed { reason }` ("the login was cancelled"
  for `cancel`); then `Lost { reason }` when `FileConnection::lost`
  resolves. `Notice { text }` (#121, before the outcome, from the first
  login or a transfer's SCP connection) is what the login told the user,
  a key passphrase that could not be saved in the profile: the tab shows
  it in its `data-files-notice` line (kept beside the folder notice of
  `Connected`, cleared when a new browser opens). `close(id)` drops the slot at once (`close_all()` since #106 after the cancelled transfers, below) (aborting the task,
  closing the connection). `list(id, folder, path)` (the path box:
  absolute, `flash:`-style, or from `folder`; "" = Refresh), `rename`,
  `delete(id, folder, name, kind)` (folder: `delete_folder`, else
  `delete_file`), `make_folder`; each change returns the folder listed
  again. A listing is the device's realpath of the folder
  (`Sftp::canonical`, crate-private; the given path if that does not
  list), folders first, then by name ignoring case, with `parent` (`None`
  at `/`, `flash:`). New names are refused before the device is asked when
  empty, `.`, `..` or holding `/` (`BrowseError::BadName`); `NotConnected`
  while logging in, lost or closed. `RemoteEntry` and `EntryKind`
  serialise (camelCase kind, `modified` as seconds since 1970).
- The Files tab's transfers (#106), in `src/files/browser.rs` too, public
  as `enodix_core::files::{Added, TransferState, follow,
  existing_locally}`. `FileBrowsers` holds one `Transfers` engine; each
  browser's transfers go under its host id, so they outlive a browser:
  a connected browser gives the engine `Link::sftp` of its session
  (`Transfers::connect`), and after a loss the waiting ones run once a
  new browser for the host connects (a Reconnect). A device without SFTP
  (`Files::Scp` from `start_files`) gives `TransferOnly` and the browser
  keeps only an SCP link (a connection per transfer; no connection held),
  attended since #109: see the next point. Calls: `upload(id, folder, locals)` (each under its
  own name in `folder`), `download(id, folder, names, into)`, `send(id,
  local, remote)` and `fetch(id, remote, into)` (by path: the SCP form;
  the name is the path's last part after `/` or `:`), each giving
  `(Added { id, direction, name, remote, local }, TransferWatch)`; names
  that cannot be files are `BadName` before anything is added. A link the
  engine dropped (an SCP connection that failed) is given again on the
  next add, so a send is never left waiting. `present(id, folder, names)`
  gives the names already on the device (none over SCP);
  `existing_locally(folder, names)`; `cancel_transfer(id)`;
  `close_host(host)` (the tab closed: its browsers and transfers) and
  `close_all` cancel the host's transfers and keep the closed browsers'
  connections until the cancelled one has ended (at most `CLOSE_WAIT`,
  30 s, on the current runtime; at once without one), so a cancelled
  upload removes its partial file. `TransferState` is a `Status` as the
  tab shows it (camelCase `kind`: `waiting`, `connecting`, `running {
  done, total }`, `done { bytes, hashes, size, checked }`, `failed {
  reason, hint, partial, resumable }` (the hint is `ScpError::hint`),
  `cancelled { partial, resumable }` (`resumable`: the partial is a
  `Partial::Kept`, #164); the partial and size texts are the core's
  `Display`s). `Added.resume_note` is `Some("SCP cannot resume a transfer:
  it starts again from the beginning")` over an SCP link, else `None`.
  `FileBrowsers::check_resume(transfer)` and `resume(transfer)` wrap the
  engine's (below); every transfer the browser adds is `keep_part(true)`.
  `follow(watch, every, send)` sends the state now, then at most one
  change per `every`, always the last. `TransferId` deserialises.
- Checking an upload on the device (#166, `src/files/verify.rs`, public as
  `enodix_core::files::{UploadCheck, ChecksumCommand, Algorithm, Verification,
  ChecksumMismatch, command_line, parse_checksum, PATH_PLACEHOLDER}`).
  `Transfer::checking(UploadCheck)` (default `Off`) makes the engine, once an
  upload is `Done` (`run()`, after `sftp_upload` / `scp_upload`; status
  `Status::Verifying` meanwhile, `TransferState::Verifying`), run the
  platform's command on the device: `FileConnection::run_command(command,
  limit)` (an exec channel collecting data and stderr until close, EOF with
  a 2 s close wait, `limit` = the definition's `command_timeout` else 30 min
  `DEFAULT_CHECK_LIMIT`; it does **not** take the connection's one-channel
  permit, which SFTP holds for as long as it lives). Over an SFTP link the
  command runs on the connection SFTP is on: `Link::sftp_on(sftp, &Arc<
  FileConnection>)` keeps a `Weak` to it (the browser holds the `Arc`,
  `Browser.connection`; the file job holds it in `Ready.connection` and
  closes it with `close_connection`; `Link::from(Files)` owns one); a
  `Link::sftp` with none says "no open connection". Over an SCP link the
  engine calls the link's `Connect` again (a second login per upload, as
  each SCP transfer has; in the Files tab it asks over the tab as the
  transfer's login did). `{path}` is put in by `command_line`, bare
  and only if it is empty-free, does not start with `-` and holds only
  letters, digits and `/ . _ - : + @ ~ ,` (the device's CLI reads the line
  before any shell, so quoting is not trusted); any other path is
  `NotVerified("... cannot be trusted ...")` and nothing is sent. No
  output for the platform's quiet time (`quiet_timeout`, 300 s unless set),
  before the first byte or between bursts, is `NotVerified("the device did
  not answer the check")`; a non-zero exit status is `NotVerified` before
  any comparison. The check of a Files tab is fixed when the tab opens
  (`files_open` reads `Workspace::upload_check` once). The answer: the platform's `error_patterns`
  on any line is `NotVerified("the device answered with an error: ...")`;
  `parse_checksum(output, algorithm, path)` takes the one run of exactly 32
  (MD5) or 64 (SHA-256) hex digits not part of the path (the path is
  removed from the output first as a whole word, so a file named for its own hash is not
  mistaken for it), none or two different is `NotVerified`, an exit status
  other than 0 is added to that reason only; equal (ignoring case) to
  `Done.hashes` is `Verified { algorithm, hash }`, else the transfer is
  `Failed { error: TransferError::ChecksumDiffers { algorithm, sent,
  device }, partial: Partial::SentWhole }` (the file stays on the device;
  `TransferState::Failed.checksum` carries both values for the tab, the
  reason has them in words). Cancelling during the check ends it `NotVerified`
  and the upload stays done. `Done.verification` is `Verification::Off`
  | `Verified` | `NotVerified { reason }` (camelCase `kind` over IPC).
  `UploadCheck::of(definition, on)` builds the check (`Off`, `Unavailable
  (why)`, `Command(ChecksumCommand { template, algorithm, errors, limit })`),
  `Workspace::upload_check` adds the host setting and approvals
  (`workspace.md`). `FileBrowsers::open_checking(.., check)` (`open` is
  `Off`) stores it on the slot; every upload the browser adds, resumes
  included (the engine keeps the `Transfer`), carries it. Shell:
  `files_open` calls `open_checking` with `workspace.upload_check(&host,
  &shell.approvals)` (read under the workspace lock, nothing else locks).
  Interface: `TransferVerification.svelte` (marks `data-transfer-
  verification` = `verified` | `not-verified` | `failed`,
  `data-transfer-checksum` = `sent` | `device`; the row reads "Checking on
  the device…", `data-transfer-verifying`, meanwhile and Cancel works).
  File job: see `jobs.md`. Tests: `tests/upload_checksum.rs` (every built-in
  platform's command and output format on the test server, mismatch,
  not verified for an error line / no checksum / two checksums / a refused
  exec, quoting and a refused path, SCP link with a connection of its own,
  off, the definition's keys and digest, the host setting inherited from a
  folder, approvals, the file job and its pre-flight), whose server side
  is `tests/support/checksum.rs` (`TestSshServer::serve_checksums(folder,
  Answer)`, answers an exec request that is not `scp`, reading the command
  as a POSIX shell does; the example server answers it for `--sftp`'s
  folder); `TransferVerification.test.ts`; the smoke's `fileTransfers` step
  (a host on built-in `srlinux`, Verified with the file's SHA-256). Lab:
  `lab_upload_checksum` (`Check::UploadChecksum`, `lab/files.rs`), run on 2026-12-02: verified on srl1, ceos1, csr1 (SCP) and cjunos1; frr1-vtysh not verified as designed; NX-OS untried.
  Known limits: the built-in commands are not checked on a device (the
  lab check is what finds out which a device answers over an exec channel;
  NX-OS has no lab device); a device that refuses an exec channel beside SFTP
  would show Not verified; the SFTP check shares the connection with SFTP,
  untried on devices that allow one channel; no hash is read through SFTP
  (russh-sftp has no `check-file`).
- The local pane (#167, part 2). `files/local.rs`, public as
  `files::{list_local, local_start, local_roots, LocalListing, LocalEntry,
  LocalError}`: `list_local(current, typed)` lists the local folder `typed`
  (empty = `current`, relative = from `current`, `.`/`..` worked out in the
  text and never above a root; no `canonicalize`, which gives `\\?\` paths
  on Windows). Entries sort as the device's (folders first, then by lower
  case name); each has its whole `path` (what `upload` is given, written as
  the system writes it, so the interface never joins local paths), a size
  for files and its time. A link is listed as what it points to
  (`std::fs::metadata`), a dangling one as `Other`; a name that is not UTF-8
  is left out and counted in `unnamed`. Read errors are counted in `unreadable`; beyond `LOCAL_SHOWN_MAX` (5000) the rest are counted in `cut` and the pane says so. The shell commands are async (`spawn_blocking`) so a dead network drive never freezes the window. After a typed path fails the pane disables Download here until a folder lists. `existing_locally` uses `symlink_metadata`: any entry, a broken link included, counts as there. `parent` is `None` at a root.
  `local_start()` is `local_start_folder(None)` (HOME / USERPROFILE), else
  where the app is; `local_roots()` is `/` on Unix and each existing drive
  letter on Windows (the one `cfg` in it). Transfers add nothing: the pane
  calls the tab's `upload(paths)` and `download()`, so `present`,
  `existing_locally`, the production question and every engine rule apply
  unchanged. Shell: `files_list_local(folder: Option<PathBuf>, path)` and
  `files_local_roots`, no lock. Tests: `tests/file_local_pane.rs` (listing,
  typed paths, errors, start and roots, upload of a pane selection,
  download into the pane's folder, same-name questions on both sides, a
  refused name), `LocalPane.test.ts`, the smoke's `fileTransfers` step
  (not run by the lane). Known limits: folders cannot be ticked or dragged
  between the panes; the pane has no rename, delete or new folder; no
  sorting by columns; a local folder is read once per listing (a transfer's
  end refreshes it, nothing watches the disk); not run on Linux.
- Editing a text file (#167, part 3). `files/browser/edit.rs`, public as
  `files::{EditOpened, EditFormat, TextEncoding, LineEnding, FileVersion,
  SaveOptions, SaveOutcome, EditError, EDIT_MAX_BYTES}` and
  `FileBrowsers::{edit_open, edit_save}` (async, no new engine code except
  `Link::stat`, `None` over SCP). `edit_open(id, path)`: `Link::stat` first
  (SFTP: a folder or special file is `NotAFile`, a size over
  `EDIT_MAX_BYTES` (1 MiB) is `TooLarge` before a byte is read), then the
  file is downloaded by the engine (`add_keeping(.., false)`) into a
  scratch folder `enodix-edit-<uuid>` in the system temp folder, removed on
  drop; the read is cancelled as soon as `Running` says more than the limit
  (SCP has no stat). `decode`: UTF-16 only with a BOM, else NUL bytes are
  `NotText` ("binary"), invalid UTF-8 is `NotText` (Latin-1 and the like are
  refused, never guessed), and valid text with over 1% control characters
  (not tab, LF, CR, FF, ESC) is binary too. The text goes to the interface
  with `\n` only; `EditFormat { encoding, line_ending, mixed }` (the commonest
  ending wins, CRLF on a tie) goes back to `edit_save`, which encodes with
  it (BOM kept). `FileVersion { size, modified, sha256 }` is taken at open
  (stat before the read) and returned by each save, so the next save is
  judged against it. `edit_save(id, path, text, format, opened, options)`:
  unless `options.overwrite`, `changed_since` compares size, then modified
  time over SFTP (a gone file is a change), and the sha256 of a fresh read
  over SCP; a difference is `SaveOutcome::Changed { reason }`, nothing
  written. Then an engine upload from the scratch file, so the engine's own
  rules apply (rename over, mode kept, the checksum check of the browser
  if configured; the free-space check only for a new file): `OnlyInPlace`
  and `NoRoomForCopy` become `SaveOutcome::DirectOnly { reason }`, nothing
  written, and a second call with `options.direct` (`in_place` and
  `write_in_place`) writes directly; the engine's `Placed` note comes back as
  `Saved.note` (SCP is always direct, so `EditOpened.notice` says it at
  open). Any other failure is `EditError::Transfer(text)`: the device's or
  engine's words (permission denied, no room), shown in the editor with the
  text kept. Shell: `files_edit_open(id, path)` and `files_edit_save(id,
  path, text, format, opened, options)`, no lock. Interface:
  `FileEditor.svelte`, rendered by `FilesTab` in place of the panes while
  `editing` is set (kept across a reconnect: Save says the connection is
  not open); `ondirty` feeds `setUnsavedEdit(host, dirty)`
  (`fileTransfers.svelte.ts`), which `App.svelte` reads in `closeTab` so the
  tab's `ConfirmClose files` also says "unsaved" (`[data-confirm-unsaved]`);
  quit and workspace switch count `unsavedEdits()` too (`ConfirmQuit`
  `edits`, `[data-quit-edits]`; `ConfirmSwitch` `edits`,
  `[data-switch-edits]`, `[data-switch-unsaved]`; tests in
  `ConfirmUnsavedEdits.test.ts`). The core's reads and writes for the editor
  are engine transfers added through `add_keeping`, never sent over a tab
  channel, so they are not in the tab's list or `activeTransfers`; the
  scratch folder is 0700 on Unix. A version whose mtime is unknown (the stat
  after a save failed) is judged by size alone.
  Tests: `tests/file_edit.rs` (17: formats, refusals, rename and direct,
  changed by size and by mtime, a second save, full disk, SCP open, save,
  change by content and the limit while reading), `FileEditor.test.ts`, the
  smoke's `fileTransfers` step after the local pane (not run by the lane).
  Known limits: no encoding but UTF-8 and UTF-16 with a BOM; 1 MiB; a file
  that mixes endings is saved with one; the change check has a gap between
  the check and the write (a device has no compare-and-swap); over SCP the
  check reads the file again, and over SFTP it sees size and whole-second
  mtime only (a same-size change in the same second as the open is missed);
  no syntax highlighting, search or undo beyond the textarea's own; not
  run on Linux; the lane did not run the smoke test.
- Permissions and keeping a file's time (#167, part 4). Permissions:
  `files/browser/permissions.rs`, public as `files::Permissions { mode (0..=0o7777),
  text, octal, owner, group, kind }` and `FileBrowsers::{permissions,
  set_permissions}` (async). Both go by `(id, folder, name)` and refuse over SCP with
  `FileError::TransferOnly { action: "change permissions" }` (the browser's
  `Link::protocol` is Scp). `set_permissions` takes a mode above `0o7777` as
  `BrowseError::BadMode` (a new variant), calls `Sftp::set_mode` (setstat,
  permissions only, the file type bits never sent) and reads the file again, so
  what comes back is what the device holds (a failed read-back is
  `BrowseError::ChangedNotRead`: the change was made). The core gates no production
  question for it, as for rename and delete: the tab asks (the dialog's own). `owner` and `group` are the
  device's names, else its numbers (`Sftp::attributes`, new, `pub(crate)`):
  SFTP v3 stat has only numbers, so they are numbers in practice; the test
  server says 1000. Never changed. Shell: `files_permissions(id, folder, name)`,
  `files_set_permissions(id, folder, name, mode)`, no lock. Interface:
  `PermissionsDialog.svelte` (`data-files-permissions`, `data-environment`,
  `-busy`, `-owner`, `-grid`, `-bit=<owner|group|others>-<read|write|execute>`,
  `-octal`, `-text`, `-now`, `-invalid`, `-error`, `-production` (the second
  question on a production host, Back focused), `-action=cancel|apply`); the
  tab opens it from `[data-files-entry-action=permissions]` (all entries
  but not while busy or lost), says `The permissions of X are now ...` in
  `[data-files-notice]` and lists again; over SCP the tab shows
  `[data-files-permissions-unavailable]` and no action. The dialog keeps the
  setuid, setgid and sticky bits of the device's mode when the grid is used or
  up to three digits are typed (four digits set the whole mode).
  Keeping the time: `Transfer.keep_time` (builder `keeping_time`, off by
  default so the file job and every other engine user are unchanged) and
  `Done.time: TimeKept { NotAsked, Kept, Sent, NotKept { reason } }`
  (`TransferState::Done.time` is `Some(note)` for NotKept and Sent: an SCP
  upload with `-p` says "sent", it cannot check). `run()` after a
  finished SFTP transfer: an upload `set_modified(remote, local mtime)`
  (`keep_time_up`), a download `stat(remote)` then the local file's
  `set_modified` (`keep_time_down`, `set_local_time`); both best effort, a
  refusal is `NotKept` and the transfer still ends Done. Over SCP
  `scp_send_timed` runs `scp -p -t` and sends `T<mtime> 0 <atime> 0` before the
  `C` header, `scp_fetch_announcing(.., preserve, ..)` runs `scp -p -f` and
  takes the mtime from the `T` line (returned with the size); `scp_command`
  has a `preserve` flag, and without the preference the command line is
  exactly what it was. The preferences are the browser's, not the workspace's or
  the preferences file's, one per protocol: `FileBrowsers::{keep_times,
  set_keep_times}` (SFTP, a `Slot` flag, on as a browser opens) and
  `{keep_times_scp, set_keep_times_scp}` (off as it opens, because minimal
  device `scp` servers may refuse or hang on `-p`; the default SCP command lines
  are byte for byte `scp -t` and `scp -f`, `file_times.rs` asserts it). `add_with` picks the
  flag by `link.protocol()` and applies it to every transfer
  the browser adds except the editor's (`add_with(.., times: false)`: a
  scratch file's time is meaningless). Folder runs and sync go through it
  too (sync's own `stamp` stays, and sets the same time again). The tab holds
  `keepTimes` (header checkbox `[data-files-keep-times]`) and `keepTimesScp`
  (`[data-files-keep-times-scp]`, shown only over SCP) and tells each new
  browser when they differ from the defaults (`files_set_keep_times`,
  `files_set_keep_times_scp`), so they survive a reconnect; it is not saved between tabs. A mode is never carried: an
  upload still keeps only the replaced file's mode (the engine's behaviour
  before). Test support: the test SCP server takes a `-p` command (`ScpMode.preserve`,
  `scp::preserves`), reads a `T` line before a header and sets the file's
  time, and sends one before the header of a fetch. Tests: `tests/file_permissions.rs`
  (the mode, owner and group, set and listed, a folder and the special
  bits, a missing file, a bad mode and name, SCP, not connected: the
  mode ones are `#[cfg(unix)]`, because the Windows test server cannot keep a
  mode, and were not run on Linux by the lane), `tests/file_times.rs` (SFTP
  both ways, off, SCP both ways, off sends no `-p`), `PermissionsDialog.test.ts`,
  `FilesTabPermissions.test.ts`, the smoke's `fileTransfers` step after the editor
  (not run by the lane). Known limits: mode only (no owner or group, no
  recursion, no umask-style "apply to folder contents"); SFTP is whole seconds
  and sets the access time with the modification time; a time before 1970 or
  after 2106 is not set (SFTP) or sent (SCP); a device whose `scp` refuses `-p`
  fails the transfer, which is why it is opt-in; an upload that replaces a file
  and a device that cannot rename write in place first, so the time is set
  at the end in both; the dialog does not list the special bits as boxes; the
  production question of the dialog is its own, not the tab's `confirming`.
- Free space on the device (#167, part 1 of the issue; its other six items
  are separate). `Sftp::space(folder) -> Result<Option<Space { free, total }>,
  FileError>` (public as `files::Space`, serialises) asks the OpenSSH
  `statvfs@openssh.com` extension through `fs_info`: `free` is
  `blocks_avail * fragment_size` (what this login may use), `total` is
  `blocks * fragment_size`; `None` when the server does not offer the
  extension (v2). `Link::space` is the same, and `None` over SCP;
  `FileBrowsers::space(id, folder)` gives it for a browser. Nothing runs a
  platform command for it: none is defined anywhere safe, so SCP and
  devices without the extension are "unknown" and are never blocked. The
  engine's check is in `sftp_upload`, once `old_mode` says the target is
  new (an existing target has the `NoRoomForCopy` check): free below what is
  left to send (the file's size, or for a resume the size minus the part
  there) fails the transfer before any byte or temporary file with
  `TransferError::NotEnoughSpace { folder, free, needed }`, `Partial::Nothing`
  (a resumed one keeps its part: `Partial::Kept`, so Resume still shows).
  `Transfer::ignore_space(true)` skips it; `Transfers::resume_with(id,
  true)` / `FileBrowsers::resume_anyway` (shell `files_resume_anyway`) go on
  from the kept part with it off, which the tab's Try anyway does on a
  resumable row (not a new upload beside the old part). `space_of` reads the
  statvfs answer: fragment size, else block size when it is 0, else unknown
  (unit tests in `sftp.rs`). `TransferState::Failed.not_enough_space` carries `{ free, needed }`
  (`NotEnoughSpace`, public); `FileBrowsers::send_anyway(id, local, remote)`
  sends again with `ignore_space`. Shell: `files_space { id, folder }` and
  `files_send_anyway`. Interface: `FreeSpace.svelte` (`data-files-space` =
  `known` | `unknown`, `data-files-space-free` / `-total`), read by
  `FilesTab` after every listing (`show`, so after each transfer's
  refresh too); `NotEnoughSpace.svelte` (`data-transfer-space-question`,
  `data-space-free` / `-needed`) with the tab's **Try anyway** button
  (`data-transfer-action=send-anyway`, once per row like Overwrite in
  place). Tests: `tests/files_free_space.rs` (reports free and total,
  without the extension unknown and an upload goes, the question with the
  numbers and nothing written, send anyway, a fit, SCP unknown, resume
  checked for the rest only, resume anyway, `NoRoomForCopy` kept), with the
  test server's `sftp_quirks().report_space(free, total)` (offers and
  answers `statvfs`; off by default) and the example server's `--sftp-space
  <free> <total>`; `FreeSpace.test.ts`; the smoke's `fileTransfers` step
  (the verify host's tab: "16 MiB free of 64 MiB", a 20 MiB file asks, Try
  anyway sends it). `TransferState` has `rename_all_fields = "camelCase"` (the multi-word
  fields `notEnoughSpace` and `inPlaceOnly` were snake_case over IPC until
  the smoke caught it; a test reads the JSON keys). Known limits: not tried on a lab device (OpenSSH
  servers answer; IOS-XE, cEOS, SR Linux and Junos untested); the figure
  is per file system of the folder shown; the file job does not check.
- Whole folders (#165, part 1; Synchronise and one file from many hosts are
  parts 2 and 3), `src/files/browser/folder.rs`, public as
  `enodix_core::files::{PlanId, FolderRunId, FolderPlan, FolderStarted,
  FolderSummary, FolderFailure, Skipped, FOLDER_MAX_FILES}`. Three steps on
  `FileBrowsers`: `plan_upload_folder(id, local, folder)` /
  `plan_download_folder(id, folder, name, into)` walk the folder and move
  nothing; the plan is kept **in the core** (`plans`, 16 at most, oldest
  dropped; `discard_plan`) under a `PlanId` and the interface only gets its
  counts (`files`, `folders` including the top one, `bytes`, `skipped`,
  `not_enough_space`, `note`), so a confirmed plan cannot hold a path the
  walk did not find. `start_folder(plan, anyway) -> (FolderStarted, Vec<
  TransferWatch>)` makes the folders (upload: `Sftp::make_folder`, an
  existing folder is fine, a file in the way is a failure; download:
  `make_local`, one `create_dir` at a time, parents first), then adds one
  `Transfer` per file through the browser's `add_keeping(.., false)` (so the
  upload check, size checks and the per-file free-space check apply, but
  **no `keep_part`**: a failed or cancelled folder file leaves no hidden
  `.part` on the device; `Added.name` is the path
  inside the folder with `/`). A folder that cannot be made fails the files
  under it (`FolderStarted.failures`), never the rest. `folder_summary(run)`
  (async, once per run) waits for each watch's outcome: done and bytes,
  `failed` (path and the transfer's error text), `cancelled`, `skipped`.
  Rules: links are never followed, either way (`symlink_metadata` locally,
  `EntryKind::Link` on the device) and are `Skipped`, as is any other kind of
  entry; every name from the device goes through `local_path` (the rule of
  the security review below: `/ \ : * ? " < > |`, control characters, device
  names, trailing dot or space, `..`), and one refused is `Skipped` with
  the reason, so nothing is written outside `<into>/<name>`; the top name
  goes through `checked_name` and `local_path` too (`BadName`). Limits:
  `FOLDER_MAX_FILES` 20,000 files (`BadName` asking to send it in parts),
  depth 32 (deeper is skipped). Space: an upload's plan compares
  `Link::space(folder)` (statvfs, unknown over SCP) with the total;
  `start_folder(.., false)` then refuses with `BrowseError::NoRoom { free,
  needed }` (the plan is kept for a yes) and `anyway` sets
  `Transfer::ignore_space` on every file. No local free-space check for a
  download. SCP: no listing, no `mkdir`: `plan_download_folder` is
  `FileError::TransferOnly`, and `plan_upload_folder` sends only the files
  directly inside to `folder` itself (the SCP form's folder), skipping the
  subfolders (`Skipped`, with a `note`). Shell: `files_plan_upload_folder`,
  `files_plan_download_folder`, `files_discard_plan`, `files_start_folder {
  plan, anyway, onUpdate }` (forwards every watch like `files_upload`) and
  `files_folder_summary { run }`. Interface (`FilesTab.svelte`): **Upload
  folder** (`data-files-action=upload-folder`; over SCP `send-folder` in the
  form), a folder row's **Download**
  (`data-files-entry-action=download-folder`), the transfer question with
  the counts (always asked, `always` in the question; production adds its
  own line; `data-files-folder-skipped` lists what is left out) and, when it
  ends, `data-files-folder-summary` = `running` | `done` with
  `data-files-folder-line`, `data-files-folder-failure` and `-skip` items and
  Dismiss. The folder's files are ordinary rows in Transfers. Tests:
  `tests/folder_transfers.rs` (counts then both directions byte for byte,
  links skipped on Unix, hostile names listed by the device skipped and
  nothing written beside the chosen folder, folder names refused, a file
  lost between plan and yes failing alone, a folder that cannot be made, no
  room asked and then sent anyway, SCP flat and a download refused, a plan
  used once), with the test server's `sftp_quirks().list_also(name,
  folder)` (a listing that holds any name); the smoke's `fileTransfers`
  step (up and down with the question's counts, not run for this ticket).
  Review changes: the tab shows a folder run as **one row**
  (`FolderRun` in `FilesTab.svelte`; its files are not in `transfers`;
  `data-files-folder-summary=running` with a count, a progress bar and
  `data-files-folder-action=cancel`, then `done`; `expand` shows beyond the
  first 10) and reads the listing at most every 2 s while it runs and once at
  the end; ordinary rows are looked up through `rowById`.
  `cancel_folder(run)` (shell `files_cancel_folder`) cancels the run's
  transfers last first, so the queue is empty before the running one stops;
  `folder_summary` no longer removes the run until it ends (so a cancel
  works meanwhile). Caps: `FOLDER_MAX_FOLDERS` 20,000, 100,000 entries
  looked at, `SHOWN_MAX` 200 skipped entries and failures kept, with
  `skipped_count`, `failure_count`, `failed_count`. A download's names that
  differ only in case (`to_lowercase`, per folder, the first in name order is
  kept) are `Skipped`; a local name that is not text is skipped under a path
  made with its `Debug` form so keys stay unique. Links: `make_local` checks
  each folder with `symlink_metadata` (`is_link` is exactly
  `file_type().is_symlink()`, which the standard library is true for a
  junction too, the same test in the plan and at the start; no
  reparse-point attribute check, which would flag cloud placeholders) and
  refuses to write through one. A folder under one that was not made is not
  made either (`is_under`: `top/sub/deep` is never created through the
  junction `top/sub`) and its files fail naming the folder. An upload
  re-checks at start that each planned folder and file is not a link now,
  and over SCP, where no folder of the plan stands for the local one
  (`StoredPlan.scp_root`), the folder itself (`BadName`). The engine
  remembers an ended transfer (`State.ended`) only if it has `keep_part`, so
  folder files (and file jobs') no longer push the tab's own out of the
  last 64. The tab's counting is `src/lib/folderRun.ts` (tested in
  `folderRun.test.ts`: the total is the transfers plus the failures at the
  start, a run with no summary from the core ends with its own counts, so
  the row never stays on "running"); only one run at a time (the buttons are
  disabled while one runs). Tests: case, the skip cap, cancelling a run (no
  part, nothing to resume), a link or junction in the chosen folder and one
  swapped in after the plan (symlink on Unix, `mklink /J` junction on
  Windows, both run), the SCP folder swapped, names that are not text (Unix
  only). Known limits: a plan is a snapshot (a file changed since fails
  alone); a folder run cannot be resumed file by file; not tried on a lab
  device; over SCP the
  folders inside are skipped, never made.
- Synchronise (#165, part 2; part 3, one file from many hosts, is `jobs.md`
  (the fetch job)), `crates/core/src/files/browser/sync.rs`, public as
  `enodix_core::files::{SyncMode, SyncPlan, SyncItem, SyncDelete, SyncReason,
  Side}`. It builds on part 1 and reuses its `Walk`, `PlannedFolder`, `Run`,
  `FolderStarted`, `folder_summary`, `cancel_folder`, `make_local`,
  `make_remote`, `is_link`, `is_under`, `SHOWN_MAX` and caps, and the
  transfer engine through `add_keeping(.., false)` (so no kept part, and the
  per-file checks). Two steps on `FileBrowsers`: `plan_sync(id, local,
  remote, mode, delete) -> SyncPlan` (moves nothing; kept in `syncs`, 16 at
  most, next to `plans`, dropped by `discard_plan`) and `start_sync(plan,
  anyway, delete) -> (FolderStarted, Vec<TransferWatch>)`; the run is then
  summarised and cancelled with the folder calls (`FolderSummary` gained
  `deleted` and `deletes_held`). SFTP only: over SCP `plan_sync` is
  `FileError::TransferOnly`. Both roots must exist (the local one not a
  link; the device's must `stat` as a folder).
  Direction model, kept minimal on purpose: `SyncMode::Up` and `Down` are
  mirrors (the source wins: anything that differs is copied, even over a
  newer target file, flagged `SyncReason::TargetNewer` whatever the sizes and
  counted in `SyncPlan.target_newer`; a file only on the
  target is `extra`, or a deletion when asked); `Both` copies what is on one
  side only across and, for a file on both, the newer wins; it never
  deletes (`plan_sync(.., Both, true)` is `BadName`), and a file that differs
  in size with equal times (or an unknown time) is `Skipped` as a conflict
  rather than guessed. Compare: same when sizes are equal and times are
  within `TIME_TOLERANCE` (2 s) or either time is unknown; an unknown
  size counts as different. No hashing: that would read every file on both
  sides. A file and a folder of one name, links, other kinds of entry,
  names differing only in case or in Unicode normalisation (`fold`: NFC then
  lowercase, via `unicode-normalization`; either side, per folder, both left
  alone),
  and device names failing `local_path` are `Skipped`. A folder that cannot
  be listed on either side is skipped whole, never treated as empty: a
  mirror down with deletion would otherwise delete everything it could not
  see.
  Deletion: `delete` in `plan_sync` only decides whether the plan lists
  them (`SyncPlan.deletes`, first `SHOWN_MAX`, `delete_count`,
  `delete_bytes`); `start_sync`'s own `delete` is the user's separate yes
  (`BadName` if the plan was made without deletions, and the plan is kept).
  Without it the copies go and nothing is removed. Deletions run **last,
  inside `folder_summary`** (`finish_deletes`), files first then folders
  deepest first, only if `failed_count == 0 && cancelled == 0` (otherwise
  `deletes_held` says why and none is made), each re-checked against the plan
  (not a link, same kind, a file's size and time unchanged; otherwise a
  failure "it changed since the comparison: kept"); folders by `remove_dir`
  / `delete_folder` only, so one holding something left alone fails with
  "not empty". Nothing is descended into through a link, so nothing under one
  is deleted. Run time: deletions check every part of the path (`link_in_way` locally;
  `remote_walk` on the device, from the listings, which do not follow links
  as `stat` does), and each copy re-checks its target against what the plan
  saw (`target_changed`: size and time, or still absent; otherwise a failure
  "changed since the comparison"). A local entry that cannot be read
  (`read_dir` or `symlink_metadata` fails) skips its folder or is an `Odd`
  entry, never absent. Clock skew between the device and this computer is not
  detectable over SFTP: only documented, and said in the dialog for both
  ways. Vault lock (#96): an SFTP tab stays connected after a lock, as an open
  session does, so copies already started go on; but `SyncRun.locks` is
  `FileBrowsers::locks()` at the plan, and `finish_deletes` holds every
  deletion (`deletes_held`) if it changed, and also if the local root or
  the device root (`root_kind`, from the parent listing) is a link or gone
  by then (tested in `vault_lock.rs`). Limit: the copy re-check
  (`target_changed`) runs when the run starts, not when each queued
  transfer begins (the engine has no hook for it); a target edited in
  between is overwritten, as any upload overwrites. A caller that never awaits `folder_summary` makes no deletion:
  the tab always does.
  Copies keep their source's time: after each done transfer `stamp` sets it
  (`Sftp::set_modified`, SFTP setstat with atime and mtime, to the second;
  locally `File::set_modified`); a failure is ignored and the next plan would
  copy that file again. Without this a second run would see every copied
  file as changed (and `Both` would ping-pong). Writes through links: the
  start checks the local root, makes each local folder only after
  `link_in_way` (every part of its path, cached) and checks the same for
  every copy's path, so a folder swapped for a link or junction after the
  plan is not written or read through (tested with a junction on Windows).
  Limits: no remote root creation, no `--exclude` patterns, no scheduled
  or job form of it, no free-space check for local writes, a device that
  cannot rename over an existing file fails those copies like any upload;
  a plan is a snapshot. Shell: `files_plan_sync { id, folder, local, mode,
  delete }`, `files_start_sync { plan, anyway, delete, onUpdate }`; the
  interface: **Synchronise…** (`data-files-action=sync`) opens
  `SyncDialog.svelte` over the tab (`data-files-sync`; picker for the local
  folder first, then `data-files-sync-mode` radios, `-with-deletes`, the
  `-plan` with `-summary`, `-list=up|down|delete`, `-yes-delete` unticked by
  default, `-action=cancel|confirm`; the confirm button says "Copy and
  delete" only when the yes is ticked; it re-plans on each change and drops
  the plan on close). Starting it goes through `runStarted` in `FilesTab`
  (the folder row, `kind: "sync"`, with `data-files-folder-held` for held
  deletions). Tests: `tests/folder_sync.rs` (the plan before anything moves
  and a second run finding nothing, the separate yes, a file changed
  since the plan kept, deletions held after a failed copy and after a cancel,
  a mirror down, both ways, links and a link swapped in after the plan, case,
  hostile names, SCP, no room), `SyncDialog.test.ts` and the smoke's
  Synchronise step (after the folder steps in `fileTransfers`); the test
  server's `setstat` now sets the modification time. Not tried on a lab
  device.
- Shell (`src-tauri/src/files.rs`, managed `FileTabs { browsers,
  known_hosts }`, the same `KnownHosts` as the `SessionManager`):
  `files_open { host, credentials?, folder?, onEvent }` (main window only;
  `profile_target` or `prompted_target`; `folder` or else
  `Workspace::host_file_folder`; `Workspace::host_platform`; events
  forwarded to the `Channel`),
  `files_answer` / `files_decide_host_key` (with the question's `id`,
  #98: see `sessions.md`), `files_cancel`, `files_close`,
  `files_list`, `files_rename`, `files_delete`, `files_make_folder`; since
  #106 `files_upload { id, folder, paths, onUpdate }`, `files_download {
  id, folder, names, into, onUpdate }`, `files_send { id, local, remote,
  onUpdate }`, `files_fetch { id, remote, into, onUpdate }` (each returns
  the `Added` and sends `{ id, state }` on its `Channel` through `follow`,
  every 200 ms at most), `files_present`, `files_existing_locally`,
  `files_check_resume { transfer }` (the `ResumeOffer`), `files_resume {
  transfer, onUpdate }` (the new `Added`), `files_cancel_transfer { transfer }`, `files_close_host { host }`
  (async: the core waits on the runtime; `layout_reset` enters the
  runtime for `close_owner`).
  `layout_reset` (the main page loaded afresh) and `layout_restore` call
  `close_owner(MAIN)`; the main window's `Destroyed` calls `close_all`.
  A Files tab opens in a session window too (#167 part 6): `files_open`
  tags the browser with the calling window (`FileBrowsers::set_owner`, the
  `WindowId`'s number), `files_close_host` is `close_host_of(host, owner)`:
  the host's browsers and transfers close when no other window has a
  browser on it, else only the owner's browsers close and only the transfers
  they added are cancelled (`FileBrowsers.owned`, recorded in `add_with` and
  `resume_with`; `Transfers::cancel_closing` drops the kept part, then the
  browsers drop once those are done and the partial files removed). A session
  window's `Destroyed` is `close_owner(window)` entered on the runtime. The transfer engine is per host, so two tabs to one
  host (one in each window) share its limit (`tests/file_tab_transfers.rs`).
  `MainRequest::Files` is gone (a session window opens its own tab).
  `files_activity { tab, transfers, unsaved }` and `session_windows_files`
  carry what a window's Files tabs would lose to the core's layout and back
  (see `window.md`, "Files in a session window").
- Interface: `src/lib/files.ts` (IPC, `sizeText`, `timeText`),
  `FilesTab.svelte` (the view `files`, subject the host id; see
  `window.md`).
- SCP (#104): `src/files/scp.rs`, public as `enodix_core::files::{Files,
  Protocol, Scp, ScpError}`. For devices without SFTP; no library speaks
  it, so the core does the least of it (#96 point 5): one file per
  transfer, no folders, no timestamps, on an exec channel
  (`Connected::exec`, opened within the connect timeout; whether the
  device accepted is read from the channel).
  - `FileConnection::scp_send(path, size, source: AsyncRead, cancelled:
    Future)` runs `scp -t <path>`: wait for `\0`, send `C0644 <size>
    <name>` (the path's last part after `/` or `:`), `\0`, the data in
    32 KiB pieces, `\0`, wait for `\0`, EOF, wait up to 2 s (`CLOSE_WAIT`) for the device to close the channel.
    `cancelled` resolving first closes the channel: `ScpError::Cancelled`
    ("a partial file may remain on the device"; SCP cannot remove it; IOS
    removes it itself, cEOS and Junos keep it, #96 point 6). The size the
    device wrote cannot be checked over SCP.
  - `FileConnection::scp_fetch(path, destination: AsyncWrite) -> size`
    runs `scp -f <path>`: `\0`, the header (`T` lines are acknowledged and
    skipped, `D` is refused as a folder), `\0`, exactly the header's size,
    the device's `\0`, ours. The header's name is never compared with the
    path (IOS names `bootflash:ten.bin` as `ten.bin`; OpenSSH's client
    fails on that). Fewer bytes before the channel closes:
    `ScpError::Short { expected, received }`.
  - Reading answers (`Answers`): `\0` is success; `\x01`/`\x02` and a
    line is `ScpError::Refused { message }` in the device's words; any
    other byte starts a text that is the refusal too (cEOS's `% The 'scp'
    command is only available in privileged mode.`, no error byte); a
    channel that closes without an answer gives what was left unread, then
    stderr, then `(exit status N)` (`sh: scp: not found (exit status
    127)`), or `ConnectionLost` when the connection itself ended. An exec
    `Failure` is "it would not run scp". Each wait (a message, a write taking window)
    is bounded by the stall limit, three connect timeouts:
    `ScpError::TimedOut`. Also `Busy` (the one channel is taken),
    `Connection(reason)` (the channel did not open), `Local(reason)` (the
    local file), `Connect(ConnectError)` (from `Scp`'s own connection).
  - The path on the command line (#91): `scp -t` and `scp -f` are the
    only command lines the app sends for files (no `mkdir`, `ls`, `rm`,
    checksum or space command; listing, rename, delete and make folder are
    SFTP, or `TransferOnly` over SCP). Both are built by `scp_command`
    from `pub fn scp_path(path) -> Result<Cow<str>, UnsafePath>` (public
    with `UnsafePath`, `RefusedPath`, `SCP_PATH_MAX` = 4096 and
    `SCP_QUOTED`): bare when every character is `A-Z a-z 0-9 . _ : / -`
    (whatever the prefix: `flash:`, `bootflash:`, `disk0:`, `nvram:`, a
    leading `/`); in single quotes, with nothing escaped, when the others
    are all in `SCP_QUOTED` (a space and `` # $ ( ) * + , ; = ? @ [ ] ` { } ~ ``);
    refused for anything else (`UnsafePath::Empty`, `Option` for a leading
    `-`, `TooLong { bytes }`, `Character { character, position }` from 1,
    the first such character). Never fixed up. Why the quoted set and not
    more (the review of #206): inside single quotes those characters are
    literal to POSIX `sh` (dash, bash, ksh, zsh), fish, PowerShell and csh,
    and `cmd.exe`, which reads no single quotes, needs `& | < > ^ % "` or
    a line break for a second command. Refused on purpose: `'` (`'\''` is
    `sh`'s escape; PowerShell reads `\` as a word and the next `'` opens a
    new string, so `/'; id; echo '` ran `id` under PowerShell 5.1 and 7),
    `\` (fish escapes `\'` and `\\` inside single quotes), `!` (history
    inside single quotes to csh/tcsh and to an interactive bash or zsh),
    `" & | < > ^ %` (`cmd.exe`), and everything outside ASCII (control and
    invisible characters, typographic quotes PowerShell takes for quotes,
    full-width forms that Windows' best-fit mapping turns into ASCII
    quotes in a program reading its command line in the ANSI code page,
    plain accented letters with them: no rule tells them apart safely).
    `ScpError::Path(RefusedPath { why, no_sftp })` carries the refusal;
    its text names the character and its code point, and when `no_sftp`
    is set (after a fall back: `Scp::send` / `fetch`, and the engine
    through `Connect::no_sftp`, which `Scp` and the browser's `Asking`
    give) adds "SFTP would take this name, but the device does not offer
    SFTP: <why>". The check runs before any SCP connection, at three
    layers, so no caller can skip it: `scp_send` / `scp_fetch_announcing`
    (before the channel), `Scp::send` / `Scp::fetch` (before connecting)
    and the engine's `scp_upload` / `scp_download` (before
    `Connect::connect`, as `TransferError::Scp(ScpError::Path)`,
    `Partial::Nothing`). Every source therefore gets the same rule: the
    Files tab's form, a folder upload's local names, a platform's
    `file_folder`, a file job's filled destination (host and custom
    fields), a definition approved under #89 (approval does not make a
    path safe). SFTP is untouched: its paths are protocol fields, every
    name works, and a fall back from SFTP to SCP meets the same check. The
    device's header name on a fetch is ignored (the local path is the
    caller's), so a name the device reports goes nowhere. Tests:
    `tests/scp_paths.rs` (the exact exec bytes, each payload read back by
    the support's shell reader, refusals before any exec or login with the
    fall back's SFTP sentence, the engine, device-reported names, SFTP
    unrestricted), `tests/scp_shells.rs` (the review's attacks: the exact
    exec bytes of every accepted path, each `SCP_QUOTED` character among
    them, run under each real shell present, `sh`, `dash`, `bash`,
    `powershell`, `pwsh`, and `cmd.exe` with `scp` swapped for `echo` and
    an `id.bat`, with stand-ins for `scp` and `id`; a shell that is
    missing is skipped and named, a POSIX one must run; on this Windows
    machine all six ran) and two in `tests/file_jobs.rs` (a filled
    destination quoted; a `file_folder`, a field with a line break and a
    leading `-` refused with no exec). zsh, fish and csh are not run
    (installed nowhere the tests run); they rest on their documented
    quoting. Support: the test server records every exec request's bytes
    (`exec_commands()`), reads the SCP command as `sh -c` would
    (`support::scp::shell_words`: an unquoted operator, expansion, glob,
    comment or tilde is not SCP and is refused), and
    `scp_header_name(name)` makes a fetch's header name the file as a
    device likes. The lab's SCP round also sends `enodix lab check.bin`
    (quoted) and reports whether the device took it or refused it in its
    words. On the lab (2026-11-29) csr1 (IOS-XE) took
    `flash:enodix lab check.bin` and gave it back. Known limits: a device
    that reads no quotes refuses any quoted name (over SCP only IOS-XE and
    the test server were tried); names with `'`, `\`, `!` or non-ASCII
    letters cannot go over SCP at all; `~` is not expanded once quoted.
    Owed: the issue's second point, `PlatformDefinition::check` refusing
    control characters in `file_folder`, waits for #196, which changes
    `platform.rs`.
  - Hints, apart from the device's words: `ScpError::hint()` is
    `Some` only for a refusal containing `Administratively disabled`
    ("turn it on with ip scp server enable"); `Scp::hint()` only when the
    fall back happens on a host whose platform is (or answers to) `junos`
    ("for a listing, turn on the SFTP server: set system services ssh
    sftp-server"). Nothing else carries one.
  - The fall back: `FileConnection::start_files(self, platform:
    Option<&PlatformDefinition>) -> Result<Files, StartError>`. SFTP
    starts: `Files::Sftp { connection, sftp }` (the connection stays
    open). `StartError::NoSftp(why)` (refused, or closed before SFTP's
    first reply): the connection is closed and `Files::Scp(Scp)` comes
    back, `Scp::no_sftp()` saying why; `Files::protocol()` tells the
    caller. A failed connection stays `Err(StartError::Connection)`, not a
    fall back. After a fall back the caller gets what SCP answers, never a
    guess: cEOS at privilege 1 looks like no SFTP and then refuses SCP in
    its own words.
  - A connection per transfer: IOS-XE closes the whole connection when a
    transfer ends, and an idle connection holds one of its five vty lines.
    `Scp` keeps the target and known hosts (`FileConnection` now keeps
    what it was opened with, `opened_with()`), and `Scp::send` / `fetch`
    connect unattended, transfer and close; `Scp::connect()` (attended, an
    `Opening`: what the device asks; the Files tab's transfers since #109) and
    `connect_unattended()` let a caller (the engine, #105) do the same
    with its own questions.
  - What SCP cannot do is refused, never worked around with device
    commands: `Files::{list, stat, rename, delete_file, delete_folder,
    make_folder}` on `Files::Scp` give `FileError::TransferOnly { action }`
    ("this device offers transfer only (SCP, no SFTP), so it cannot list a
    folder"); on `Files::Sftp` they are `Sftp`'s.
  - The Files tab's `FileBrowsers` uses `start_files` since #106 and
    shows its SCP form after a fall back.
- The transfer engine (#105): `src/files/transfer.rs`, public as
  `enodix_core::files::{Transfers, Transfer, Direction, TransferId,
  TransferWatch, Status, Outcome, Done, Hashes, SizeCheck, Partial,
  TransferError, Presence, Link, Connect, Connecting}`. The Files tab
  (#106) and the file job (#107) only call it.
  - `Transfers` (`Clone`, one engine): a waiting list per host (the
    caller's host id), one transfer running per host, hosts side by side.
    `connect(host, link)` gives the host its `Link` and starts the next
    waiting transfer (a running one keeps its own); `add(host,
    Transfer::upload(local, remote) | download(remote, local))` →
    `(TransferId, TransferWatch)`; `waiting(host)` in order, `running(host)`,
    `cancel(id)` (a waiting one leaves the list: `Cancelled { Nothing }`; a
    running one stops and deals with its partial file), `close(host)`
    (cancels all, forgets the link), `is_connected(host)`. `add` and
    `connect` spawn tasks: call them within a runtime.
  - `Link`: `Link::sftp(sftp)` (the caller keeps the connection open: the
    browser shares its session), `Link::scp(impl Connect)` (a connection
    per transfer, made by the engine: `Connect::connect()` →
    `Result<FileConnection, ConnectFailure>` (#109: `Failed(reason)`, or
    `Declined(reason)` when the user said no; `From<String>` is
    `Failed`); `Scp` implements it unattended, the Files tab's browser
    gives its own that asks), `Link::from(Files)` (owns
    the SFTP connection; SCP unattended). `presence(path)` (also on
    `Files` and `Sftp`): `Presence::Exists { size }` / `Absent` over SFTP,
    `CannotTell` over SCP.
  - `TransferWatch` is a `watch` receiver: only the latest `Status`
    (`Waiting`, `Connecting` (SCP), `Running { done, total }`,
    `Finished(Outcome)`, the last) is kept, so a watch read slowly or never
    costs the transfer nothing. `status()`, `changed()` (`None` once the
    finished status was seen), `outcome()`. The finished status is sent
    under the engine's lock, so a caller who sees it sees the next transfer
    started (or the host waiting for a link). Speed is the caller's (bytes
    over time).
  - `Outcome::Done(Done { bytes, hashes, size })`, `Failed { error,
    partial }`, `Cancelled { partial }`. `hashes`: an upload's local file,
    MD5 (`md5` crate, already in the tree) and SHA-256, lower-case hex,
    computed as it is read. `SizeCheck::Checked` after an SFTP upload
    (remote stat'ed) and a download (SFTP's stat, SCP's header);
    `NotChecked` for an SCP upload ("the size the device wrote could not
    be checked") and a device that gives no size. A download's check is
    of the local file on disk (its metadata) against the announced size.
  - Resume (#164). `Transfer::keep_part(true)` makes a failed or cancelled
    SFTP transfer keep what it was writing instead of removing it:
    `Partial::Kept { part }` (the remote temporary name of an upload, the
    local `.part` path of a download), only when bytes were written (or it
    went on from a part) and never for a write in place (that is the
    target) nor for `NoRoomForCopy`. The engine remembers the last 64
    failed or cancelled transfers (`State.ended`: the host, the `Transfer`,
    the kept part, the protocol), cleared per host by `close(host)`;
    `Transfers::resume_kind(id)` (`ResumeKind::Available` / `Scp` /
    `Nothing`), `check_resume(id) -> ResumeOffer { bytes, total, compared }`
    (async; needs the host's SFTP link, else `ResumeError::NotConnected`; it
    moves no byte) and `resume(id) -> (TransferId, TransferWatch)` (the
    transfer added again with the part, after the host's others; the old id
    is spent: `ResumeError::Nothing`). SCP: `ResumeError::Scp` ("SCP cannot
    resume a transfer: it starts again from the beginning"). The check
    (`check_upload_part` / `check_download_part`) is the part's size (not
    over the file's size) and the last `TAIL_COMPARED` (256 KiB) bytes read
    back from the device and compared with the local file at the same
    place; a mismatch is `TransferError::ResumeRefused`, the part is removed
    and the outcome says so. **No hash**: russh-sftp 3.0.1 hides the raw
    session, so `check-file` (a device hash) cannot be asked. The tail is
    narrower than the write window, so an upload resumed starts at
    `have - WRITE_WINDOW` (`sftp::WRITE_WINDOW`, 2 MiB: the requests in
    flight are sent again; `ResumeOffer.bytes` still says `have`, and
    `worth_keeping` uses `had`) and a hole from out-of-order writes cannot
    pass. (No test: the test server writes in order.) An upload resumed
    goes on with `open_write_at` at that offset into the same temporary
    name (the rename probe is skipped: the device renamed when it made the
    part) and hashes the local file from the start (the first bytes are only
    hashed), so `Done.hashes` covers the whole file; a download appends to
    the same `.part` after `open_read_at`. Progress starts at the offset.
    `close(host)` clears the running transfer's keep flag (`Running.keep`,
    read through `Progress::keeping` when it stops, cleared in the same
    lock that takes the ended entries), and `Transfers::discard` removes the
    parts of the host's ended entries (remote ones over the link `close`
    held, on the runtime; local ones with `remove_file`; a failure is
    ignored). The same happens to an entry evicted past `ENDED_KEPT`, to a
    transfer that ends after its host was closed (`Host.closes` differs) and
    to an older kept part when a new, non-resume transfer to the same
    target is added. `Transfers::busy(host)` (running or discarding) is what
    `drop_after_cancelled` waits for before dropping the connection. At
    quit the removal over the link is best effort (the runtime may stop
    first). File jobs never set `keep_part`. The Files tab:
    **Resume** (`[data-transfer-action=resume]`) on a failed or cancelled
    row asks `files_check_resume`, then the transfer question (with
    `[data-files-transfer-detail]`: what was checked) and, on **Resume**,
    `files_resume`; an SCP row shows `[data-transfer-resume-note]`.
  - `Partial`: `Nothing`, `RemovedFromDevice` (a failed or cancelled SFTP
    upload is removed with `delete_file`), `RemainsOnDevice { reason }`
    (the remove failed: Junos read-only, a lost connection),
    `MayRemainOnDevice` (any failed or cancelled SCP upload once
    connected: some devices create the file when the header comes),
    `RemoveUnanswered { after }` (#137: a cancelled SFTP upload whose
    remove went unanswered for `CANCEL_REMOVE_WAIT`, 2 s: "a partial file
    may remain on the device: it did not answer the request to remove it
    within 2 s"),
    `RemovedLocally` (a failed or cancelled download), `RemainsLocally {
    reason }`. An SCP download creates its local file at the first byte
    (`Writing`), so a fetch the device refuses leaves an existing local
    file of that name untouched and reports `Nothing`; an empty file is
    created when the fetch ends.
  - `TransferError`: `Local` ("could not open <path>: ..."), `Device(FileError)`,
    `Scp(ScpError)`, `Lost(Lost)` ("the connection was lost: ..."),
    `Stalled { after }` ("no byte moved for N s: the device stopped
    answering"), `SizeOnDevice { sent, found }`, `SizeDiffers { announced,
    received }`, `Connect` (SCP's connection for the transfer),
    `Declined` (#109: the user said no while it connected; the link
    stays). `Lost` and `Connect` drop the host's link: the waiting transfers wait until the
    caller calls `connect` again or cancels them (a link given meanwhile
    is kept: links are counted). A lost SFTP link is also noticed before
    the next transfer starts.
  - How bytes move: a 256 KiB local buffer (`BUFFER_SIZE`), never the
    whole file; SFTP uploads write to a temporary name beside the
    target (`remote_temp`: `<folder>/.<name>.part-<10 hex>`, the name cut
    to 200 bytes, no `/` in it, a random token checked free with a `stat`)
    and `place_upload` puts it at the target (#168), never deleting the
    old file first: a rename refused as `AlreadyExists` (SFTP v3) renames
    the old file aside (`aside_name`: `.<name>.old-<token>`), the new one
    in, then deletes the aside copy (a failed delete is `Placed::OldKept`);
    a failed rename in renames the old one back, and if that fails
    `Partial::BothKept` names both. Before any byte is sent
    `device_renames` makes a file and renames it once (cached per
    connection once it worked): a device that cannot rename writes in place
    (`Placed::InPlace`) for a new file, and for an existing one fails with
    `TransferError::OnlyInPlace` unless `Transfer::in_place(true)` (the
    Files tab's **Overwrite in place** button sends again with
    `files_send_in_place` / `Browser::send_in_place`; a file job passes its
    `overwrite` box). The target's permissions are read first and set on the
    temporary file (`Sftp::mode` / `set_mode`); downloads copy the old
    file's mode on Unix. The copy's room is checked with `Sftp::free_bytes` (statvfs, where
    offered; the test server answers statvfs since #167) and a
    refused write beside an existing file becomes
    `TransferError::NoRoomForCopy` (browser `in_place_only` true: the
    button then sends with `Transfer::write_in_place`, which skips the
    temporary file). The probe's empty file is removed on every path; one
    that cannot be removed is named (`Placed::InPlaceLeaving`, or the
    `Partial` of the refusal). Not kept: the owner, a link at the target (it is
    replaced). Not built: `posix-rename@openssh.com` (russh-sftp hides the
    raw session, and the aside sequence closes the window without it); no
    cleanup of a temp file a lost connection left (it is named in the
    outcome). Nothing in `place_upload` is cancellable (a cancel during it
    is ignored: the file is whole). A failed or cancelled upload removes
    the temporary file, never the target. SCP uploads write to the final
    name (`Placed::InPlace`: SCP has no rename and no temp or `.part` name
    is built for the remote side, so `scp_path` is not involved; a failure
    may leave a partial file in the old one's place, which
    `Done.placed.note()` / the Files tab (`[data-transfer-placed]`) / the
    file job's log say). Downloads (SFTP and SCP)
    write to `free_part(local)` (`.<name>.part`, `.<name>.2.part`... the
    first name nothing is at, made with `create_new`), checked for the
    announced size there, and renamed over the target
    (`place_download`; a failed rename removes the part file). Tests:
    `tests/transfers.rs` (a cancelled or failed upload keeps the old file;
    the placements; a failure at each of the five renames of an overwrite
    leaves the old file whole, put back or named with the new one; a
    device that cannot rename is refused before a byte, or written in
    place when allowed or for a new file; permissions kept; names with
    spaces, quotes and 240 characters stay in their folder; downloads keep
    the old copy over SFTP and SCP); the test server's `refuse_rename`,
    `fail_rename_at`, `fail_renames_from` and `rename_replaces` quirks.
    Verified on the lab (SR Linux, cEOS, FRR, cJunos over SFTP, CSR over
    SCP): see the PR for the replace run. The stall rule: each SFTP
    request (create, open, each write and read, `finish`) is bounded by
    `Sftp::stall_limit` (three connect timeouts); SCP's own waits are
    bounded the same way (`ScpError::TimedOut` → `Stalled`). Each SFTP
    step also races `Sftp::ended`: **russh-sftp does not wake a write
    waiting for its answer when the session ends** (a read is woken), so
    without it a cut connection would wait for the stall limit. A
    cancelled SFTP upload drops the writer (russh-sftp sends the close at
    once, in order) and then removes the file, waiting for that at most
    `CANCEL_REMOVE_WAIT` (2 s, #137; it used to wait up to the stall
    limit, 45 s by default, when the device had stopped answering, so a
    Cancel took that long and the app's 5 s close left such a file job
    without an end); a cancel while the size is stat'ed after the last
    write is a cancel too (the file removed the same way). A failed upload
    still waits for its remove as before. Shown by `edge_job_kinds.rs`
    `cancelling_a_file_sent_to_a_device_that_stopped_answering_ends_it_at_once`
    (default 15 s connect timeout; the user's Cancel and `end_all` end in
    about 2 s). The Files tab's cancel goes through the same path. SCP: `scp_send` with the
    cancel future; a fetch is dropped on cancel (`scp_fetch_announcing`
    reports the header's size first, for the progress total); its
    connection is closed after each transfer.
  - The stall rule counts bytes (#164). Before, each 256 KiB write, each
    read and the finish were timed with `tokio::time::timeout`, and
    russh-sftp timed each request, so a slow link could fail a transfer that
    was moving. Now `within` is `Sftp::watching`: the step fails as
    `Stalled { after }` only when the device sent no byte on the SFTP
    channel for the limit (checked every `limit / 50`, 5 to 100 ms), so the
    stall comes `limit` after the last byte, not after the step began.
    SCP's own waits are unchanged (each message or write that takes window,
    bounded by the stall limit). The test server stops answering
    keepalives while it holds a request, so the connection can be found
    lost (`Lost(NotAnswering)`) just before the stall fires; the tests use
    `impatient` with a long keepalive interval to test the rule itself.
- The file job (#107) sends one file to many hosts through the engine:
  each host gets its own unattended `FileConnection` (`start_files`,
  `Link::sftp` with the job closing the connection after the transfer, or
  `Link::scp`), `presence` for its "already there" rule, and one
  `Transfer::upload`. Its notes are in `jobs.md`. For it the engine's
  `Hashes` deserialise (kept runs), `files::hash_file(path)`
  (crate-private) hashes a local file the way an upload does, and
  `SessionManager::known_hosts()` gives the store sessions use.
- An SCP-only tab's transfers ask (#109). The browser's SCP link is
  `Link::scp(Asking { scp, events, commands, asking })` (private, in
  `browser.rs`): the browser task hands it its event sender and its
  command receiver (behind a `tokio::sync::Mutex`) when it sends
  `TransferOnly` and ends. Its `Connect` opens `Scp::connect()` (attended)
  and forwards `HostKey` / `Prompt` as the browser's events; `answer`,
  `decide_host_key` and `cancel` reach it as for the browser's own login.
  The prompted target is in `Scp`, so the typed password answers the
  password question by itself and only what the device asks is asked.
  Commands sent while nothing was asked are drained before each connect.
  Outcomes: `Cancel` is `ConnectFailure::Declined("the login was
  cancelled")`; a key refused with `Cancel` ends `Declined` with the
  login's own reason (it names the host key); anything else `Failed`.
  The engine makes `Declined` a `TransferError::Declined` (displayed
  bare), which does **not** drop the host's link, so the next waiting
  transfer connects and asks; `Failed` is `TransferError::Connect` as
  before (the link dropped, given again on the next add). One question at
  a time follows from one transfer per host. The engine bounds no connect
  by the stall limit, and the connect timeout pauses while the user is
  asked (`UserWait`), so an open question never fails the transfer. A
  question that goes without an answer (the transfer cancelled, its
  connection given up) sends `BrowserEvent::QuestionClosed` (a drop guard,
  `Open`), and the tab takes its dialog off. `close(id)` (a Reconnect)
  forgets the host's link when it is this browser's
  (`Transfers::forget_scp`, crate-private, `Arc::ptr_eq` on the `Connect`)
  so the waiting ones wait for the next browser and ask over it, and
  cancels the running transfer when its question is open (the slot's
  `asking` flag); `close_host` cancels everything as before. A browser
  closed while its link still connects refuses what is asked from then
  on, with the unattended reasons. The file job keeps `Link::scp(scp)`:
  `Scp`'s own `Connect` is unattended, unchanged.
- The vault lock (#96) drops the SCP logins: `Scp` keeps its target behind
  a `Mutex` and wipes it on drop; `Scp::forget_login()` wipes the
  password (and key passphrase), sets it to `Prompt`, and marks it
  forgotten (`login_forgotten()`), after which every connect, attended or
  not, fails with `ConnectError::VaultLocked`, whose text is
  `VAULT_LOCKED_LOGIN` ("the vault was locked, and the login kept for
  these transfers with it: unlock it and connect again"). `Connect` has a
  default no-op `forget_login`; `Transfers::forget_logins()` and
  `FileBrowsers::forget_logins()` (the slots' links, then the engine's;
  the browser sends `BrowserEvent::Lost { reason: VAULT_LOCKED_LOGIN }`)
  are called by the shell's `VaultLocker::on_lock` hook. An open SFTP
  connection is left connected, as sessions are. A browser still logging
  in at a lock (`FileBrowsers` counts its locks, `forget_logins` bumps
  the count first; each browser keeps the count it opened with): once the
  login is made it closes the connection and fails with
  `VAULT_LOCKED_WHILE_LOGGING_IN`; an SCP fall back that sees a lock
  starts its `Scp` forgotten before the link is handed out, and a lock
  while the link was being kept forgets it after (test:
  `a_files_tab_logging_in_at_a_lock_keeps_nothing`; the fall back's own
  window cannot be timed through the public API, so it has no test).
  The shell's `files_open` reads `FileBrowsers::locks()` before the
  profile target and opens with `open_checking_as_of(.., as_of)`
  (`a_files_tab_whose_login_was_read_before_a_lock_keeps_nothing`). A forgotten SCP login refuses each connect as `ConnectFailure::Declined`, not `Failed`: the link stays, so every waiting transfer (a folder's files, #165) fails at once instead of waiting for a new link (`a_folder_transfer_after_a_lock_sends_nothing`). Interface: `FilesTab`
  drops the login it typed on `vault-changed` "locked" and, while
  `profiles.vault` is locked and the tab is lost, failed or transfer-only,
  shows `[data-files-vault-locked]` with `[data-files-action=unlock]`
  (a window `VaultUnlockCard`, then Reconnect). Tests:
  `tests/vault_lock.rs` (`a_files_tabs_scp_login_is_dropped_on_lock`),
  `src/lib/FilesTabVaultLock.test.ts`.
- Known limits of the tab's transfers (#106): a host renamed while its tab is open
  keeps its transfers under the old id until the tab closes (they are
  closed by the ids the tab opened with); the main window's Destroyed
  closes browsers outside the runtime, at once (the app is ending).
- Tests: `tests/file_browser.rs` (#103: stored login listing folders
  first, a start folder and the fallback with its notice, the path box
  absolute/relative/`..`/missing, path helpers for `/` and `flash:` paths,
  rename/delete/new folder and a rename onto an existing name, bad names,
  host key asked and cancelled, login question answered and cancelled, a
  cut connection then a new browser, closing seen by the server beside a
  terminal, no SFTP, the test shell's `show sftp` / `cut sftp`).
  `tests/file_connection.rs` (stored profile with no shell request,
  one jump host, attended host key and one-time code, a wrong answer,
  unattended refusals naming the key, the question and a jump host's
  password, a refused connection, the hang-up before the banner for a file
  connection and a session, a cut connection noticed and a new one
  working, drop and close closing device and jump host, one channel at a
  time, a terminal session beside it). `tests/sftp.rs` (home, listing,
  links on Unix only, stat, make/rename/delete, rename onto an existing
  name, existing folder, folder not empty, missing files, permission
  denied, a 3 MiB write and read back byte for byte, create truncating, an
  operation after a cut, a 40 MiB read cut half way, no SFTP both ways,
  SFTP after a refusal). `tests/scp.rs` (#104: 3 MiB sent and fetched
  back byte for byte, directly and through a jump host; the fall back
  both ways, holding no connection and connecting per transfer; SFTP kept
  when there; a failed connection not a fall back; two transfers against
  a server that closes after each, and the second on one connection
  failing; each device behaviour in its own words, the IOS and Junos
  hints and no others; a header naming the file without its folder; a
  missing file; a short fetch; a cancelled send; transfer-only refusals;
  plain text refusing SCP after a fall back, as cEOS at privilege 1).
  `tests/transfers.rs` (#164: a 1 MiB upload and download over a link
  throttled to 160 KiB/s (twice the 3 s stall limit, every request queued)
  go through; the stall comes 3 s after the last byte, not after the start;
  an upload and a download cut by the link, or cancelled, go on from the
  part after `check_resume`, byte for byte with the hashes; a cancelled
  upload over an old file keeps it whole until the resumed one is placed;
  a part with a changed last byte or longer than the local file is refused
  and removed; no `keep_part` and `close(host)` still remove the part; SCP
  says it cannot resume. #105: 6 MiB up and down byte for byte over SFTP
  and SCP with the size checks and hashes against `md5`/`sha2` in the
  test; MD5 and SHA-256 of `abc` against known values; three transfers in
  order with a waiting one removed; two hosts at once; progress while
  held, then the outcome; watches never read; a cancelled SFTP upload
  removed, a refused remove saying the file remains, a cancelled SCP
  upload saying one may remain, cancelled SFTP and SCP downloads leaving
  no local file; a short remote file failing the upload; presence three
  ways; stalls of an SFTP upload, an SFTP download and an SCP fetch after
  3 s; a severed connection failing the running transfer within 5 s and
  the next waiting until `connect`; SCP logging in per transfer and SFTP
  not; waiting without a link; a missing local file; `close`; a refused
  SCP fetch leaving an existing local file as it was; an empty file over
  SCP; an SCP upload stall (accepted as `Stalled` or
  `Lost(NotAnswering)`: the test server's stalled SCP blocks its whole
  connection, keepalives too); a caller's own `Connect` failing, the next
  transfer waiting until `connect`; #109: one declining, that transfer
  failing alone and the next going through on the same link).
  `tests/file_tab_transfers.rs` (#106: uploads into the folder shown in
  order and listed, downloads of names into a folder, names present on
  the device and locally, a running and a waiting upload cancelled with
  what each left, waiting transfers running after a severed connection
  once a new browser connects, `close_host` cancelling and still removing
  the partial file, `follow` slower than the transfer ending on the last
  state, bad names refused, SCP only: `TransferOnly` with the start
  folder, send and fetch by path holding no connection, `present` empty,
  a refusal with its hint, a failed connection not leaving the next send
  waiting, the test shell's `scp off` / `scp on`; #109, SCP only:
  `engineer-otp` asked only the code for each send and going through once
  answered, a cancelled code failing that send alone and the next asking
  again, a key trusted once asked for each send and fetch (refused: that
  one fails naming the key, the next asks), a stored profile with
  remembered keys and a key trusted and remembered asking nothing per
  transfer, a code left open 4 s with a 3 s stall limit still going
  through, a transfer cancelled while asking giving `QuestionClosed`,
  `close(id)` with a question open cancelling it and the next waiting
  for and asking over the new browser, `close_host` with one open).
  `tests/transfer_memory.rs` (alone in its binary: 40 MiB up and down
  over SFTP and SCP while the working set (Windows) or RSS (Linux) is
  sampled; it grew about 10 MiB here, and the test fails above 24 MiB:
  checked by reading the file whole in the window, 46 MiB. It was 16 MiB
  until #114: on Linux the growth is 16 to 18 MiB, glibc's arenas).
  Support: `tests/support/sftp.rs` and the server's `serve_sftp`,
  `refuse_sftp`, `close_sftp_at_once`, and SCP's `serve_scp`,
  `scp_quirk`, `scp_running` (`testing.md`). The example server's
  `--sftp <folder>` serves a folder, for the smoke test later.
- The closing sweep (#108, 2026-11-21): every story of #95 walked, its
  result per story in the closing comment on #95. The bullets after this
  one say what each ticket had verified when it was built: their "not
  verified: the lab devices" is answered here. Changed by the sweep
  besides the IOS-XE fix above: the SCP form's path starts as the
  platform's file folder when the form appears (`joinPath(folder, "")`,
  story 16; it was empty until a file was chosen), and the smoke checks
  it. On the lab through its
  jump host, in the built app driven over DevTools as the smoke does
  (mouse and keys; the file dialog answered on the IPC protocol; a
  workspace of the lab hosts, profiles typed into the memory store):
  - ceos1: a terminal (jump host's and device's keys asked), then Files
    with no question in `/mnt/flash`; a 400 MiB upload in 4 s (the tab
    showed 111 MiB/s) with the terminal echoing in 45-61 ms and answering
    in 46-63 ms meanwhile (47-62 and 62-93 ms before); the device's
    `md5sum` equal to the MD5 shown; the same name again asks to replace
    (the confirm button focused on a lab host, as built); a changed key
    (another key written into `known_hosts`) asked over the tab, Cancel
    focused, the refusal said, then no question once put back.
  - cjunos1: its first-use key asked over the tab; `/var/tmp`; an upload
    cancelled at 119-137 MiB said its partial file was removed, and it
    was; with `sftp-server` deleted the tab shows the SCP form with the
    Junos hint and sends over SCP ("the size the device wrote could not
    be checked"); set again, the listing shows the file and Delete
    removes it without a question.
  - csr1: the SCP form with "it closed the SFTP channel before
    answering", no hint, "No connection held"; `show users` lists only the
    terminal's vty while the tab is open; a fetch of 300 KiB checked; a
    send to `flash:<name>` filled in, `verify /md5` equal to the MD5
    shown; `no ip scp server enable` gives "the device refused:
    Administratively disabled." with the hint, and it sends again once
    back on; opened eight times, the fall back each time.
  - A host with no profile (frr1 as root): username and password asked in
    the tab, then `/root`; a wrong password is "authentication failed".
  - A login typed for an SCP-only host (csr1 with no profile) is asked
    once and **not again per file**: the tab's `Scp` keeps the prompted
    target and connects unattended with it. The spec said it would be
    asked per file; what fails per file is a login question (a one-time
    code) or a key trusted once.
  - Against the example server (connect timeout 3 s): `hold sftp` stalls
    an upload at 2.8 MiB, which fails 8.8 s later with "no byte moved for
    9 s: the device stopped answering", its partial file said to remain,
    the tab lost with Reconnect; a production host's download asks
    nothing and its tab has the mark.
  - A cancelled SCP overwrite on IOS leaves no file: IOS removed the
    partial one, and the old one was gone when the new one started.
  - Not done: a real Explorer drag and the real file dialog (played, as
    in the smoke), a Junos read-only login, an IOS device with its five
    lines in use (both from #96 and the core tests), NX-OS, Linux.
- Verified: everything above against the in-process server on Windows.
  Not verified here: the lab devices (the prototype did that, #96), Linux
  (`npm run test:linux` not run for this ticket), a stalled request's
  timeout (not provoked), a jump host dropping under an open file
  connection, `Lost::NotAnswering` and `Lost::Broken` (only a device's
  disconnect message is tested), and the order in which a drop closes the
  device and its jump hosts (only that both go).
- Verified for #104: `tests/scp.rs` against the in-process server on
  Windows. Not verified: the lab devices with this code (the prototype's
  SCP, which this follows, ran against csr1, cjunos1 and ceos1, #96),
  Linux, a stalled SCP transfer's timeout (not provoked), a typed login
  asked again per transfer (`Scp::connect` is not exercised attended).
- Verified for #105: `tests/transfers.rs` and `tests/transfer_memory.rs`
  against the in-process server on Windows. Not verified: the lab devices
  with the engine (a stall, a cut, a refused remove on cjunos1's
  read-only login), Linux (`npm run test:linux` passes since #114, the
  memory test's limit raised), a jump host
  dropping mid-transfer, an attended `Connect` (only `Scp`'s unattended
  one is exercised), a download whose size differs from SFTP's stat (no
  quirk for it), a local disk that fills.
- Verified for #106: `tests/file_tab_transfers.rs` and the rest of the
  core tests on Windows; the smoke's `fileTransfers` part against the
  example server (SFTP and `--scp-only`) on Windows, with the mouse; the
  system file dialog is answered by intercepting its request on the IPC
  protocol in the page (`plugin:dialog|open` on `fetch`: Tauri's
  `invoke` cannot be replaced), and drops are emitted as Tauri's
  `tauri://drag-*` events, so neither the real dialog nor a real
  Explorer drag is exercised. Not verified: the lab devices (a real IOS
  `flash:` send, cEOS and Junos refusals in the tab), Linux, a jump host
  in the tab, a transfer surviving a Reconnect in the app (core test
  only), the workspace switch question with transfers (no smoke step).
- Verified for #109: `tests/file_tab_transfers.rs`, `tests/transfers.rs`
  and the rest of the core tests on Windows, against the in-process server
  only: no lab device asks a question at login. The smoke's
  `fileTransfers` gained a step for it (a typed `engineer-otp` login on
  the example server's `--scp-only` device; the code asked over the form
  per send, Cancel failing that send, the next answered with the mouse)
  that passes since it was first run on merged main. Its first run failed
  on its own check that the row read Connecting the moment the question
  appeared: the row follows the transfer at most every 200 ms and still
  read Waiting, so the step waits for it. Not verified: a host key question per transfer in
  the app (core test only), a jump host's question per transfer, Linux.
- Verified for #103: the core tests above and the smoke's `filesTab` part
  against the example server on Windows (see `window.md`). Not verified:
  the lab devices (an IOS `flash:` folder's realpath and listing; a device
  without SFTP in the app; jump hosts in the Files tab), Linux.

### Several transfers at once (#167, part 5)

- Engine (`files/transfer.rs`): a `Host` runs up to `limit` transfers
  (`PARALLEL_DEFAULT` 3, `PARALLEL_MAX` 8; `Transfers::{parallel,
  set_parallel}`, clamped to 1..=8, `FileBrowsers::{parallel, set_parallel}`,
  shell `files_set_parallel`). `Host.running` is a list; `pump` loops
  `start_next`, which takes the first waiting transfer whose `remote`
  (and, for two downloads, `local`) no running one holds: a limit of 1 is
  strict order, a bigger one lets a later transfer go by one that waits for
  its path. `running()` is the oldest; `running_all()`, `connecting()` (the
  SCP ones that may have a question open: `FileBrowsers::close` cancels only
  those) are new. Over SFTP the transfers share the tab's one `Sftp` (russh-sftp
  takes concurrent requests; no extra channel). Over SCP each opens its own
  connection through `Connect`; the tab's `Asking` takes its answers one at a
  time.
- Fall back: only a real refusal of one more session lowers the limit:
  `ConnectFailure::Refused` (the device closed the connection before the
  login began, `OpenError::ClosedBeforeLogin`, as IOS does when its lines are
  in use: nothing was sent) or an SCP `Connection` error (the channel was not
  opened). Both are `TransferError::channel_refused`. A failed password, a
  rejected one-time code, an unreachable host or a declined question is a
  plain `Connect`/`Declined` failure as before and is never retried (the
  test counts the attempts). A refused transfer that wrote nothing
  (`Partial::Nothing`) while another still runs goes back to the front as
  waiting, the limit becomes the number running, and each tab's notice
  (`Transfers::on_notice(host, key, ..)`, one per browser, removed on
  `close`; the browser sends `BrowserEvent::Notice`) is called once per host
  (`told`; `set_parallel` and `close` clear it). With nothing else running
  it fails as before (`SessionRefused`). SCP defaults to 1
  (`PARALLEL_DEFAULT_SCP`: each transfer is a login, and #109's one-time
  codes are asked one after another); the box raises it, with a note.
- Same path: `same_local` compares local paths without case on Windows; a
  download's local file excludes any other transfer of that file. The stall
  rule of SFTP stays the connection's (bytes from any transfer): a stuck
  request waits until the other transfers have finished and then hits the
  shared stall limit. There is no per-transfer clock (one was tried and
  failed healthy transfers: a slow close or flush, the rename steps, a slow
  open).
- Free space: `Claims` (per host) holds each running upload's still-needed
  bytes per folder; `Progress::room` asks `free_bytes` under a gate (one
  check at a time) and fails when `free < needed + others`, then registers
  the claim; `moved` advances it, `run`'s end releases it.
  `TransferError::NotEnoughSpace` has `in_flight` (the UI's `NotEnoughSpace`
  still gets `free` and `needed`); `NoRoomForCopy` says it in its reason.
- Folder runs: the folders are made in `start_folder` before the files are
  added, so no change; the files then run under the limit.
- Tab: `parallel` state, the `At once` number box `[data-files-parallel]`
  (1..8, clamped on change; shows `files_parallel`, the core's number, read
  once the browser is connected and after a notice). What was typed is
  always sent to each new browser once connected, even 3. Not saved between
  tabs. The quit and workspace-switch prompts already count every
  active row (`setActiveTransfers`), so they count all running ones.
- Tests: `tests/file_parallel.rs` (overlap, observed with the device holding
  writes: three started, two waiting; raising the limit; a limit of 1 in
  order; one path never twice; cancel one; refused extra connection with one
  notice; a lone failure still fails), `claims_tests` in `transfer.rs` (the
  sum: the test server answers one request at a time, so two uploads cannot
  be held between their free-space check and their write), and
  `FilesTabParallel.test.ts`, the tab-level SCP one-time code test at 2 at
  once in `file_tab_transfers.rs`. The SFTP suites that assert a waiting
  order set `set_parallel(.., 1)`; the SCP ones keep the default 1. The
  smoke sets the box to 1 for its waiting step and back to 3. Not verified: a real device that limits sessions
  (the fall back is tested with a `Connect` that refuses; the shared stall rule
  is tested in `transfers.rs`).


- Security review (2026-11-22): a local file name from the device goes
  through `local_path(into, name)` in `files/browser.rs` (download, fetch,
  `existing_locally`): refused as `BadName` when it holds a character
  `workspace::forbidden_in_file_names` refuses (control characters and the
  Windows separators and specials), is a Windows device name
  (`is_device_name`), ends in a dot or space, or is not exactly one
  `Component::Normal`. A Unix device can list a name with a backslash,
  which on Windows would leave the folder or name a share. Test:
  `file_tab_transfers.rs` `names_that_cannot_be_files_are_refused_before_anything_is_added`.

## TFTP server (#137, part 1 of the epic: TFTP; FTP and SFTP to follow)

- Core: `src/serve.rs` (`Peers::{Any, Only, OpenSessions(SessionManager)}`,
  `PEERS_REFRESH` 2 s, `AllowedPeers`), `src/serve/tftp.rs`
  (`TftpServer::start(TftpOptions) -> Result<_, TftpStartError>`,
  `address()`, `status() -> TftpStatus`, `changes()` (a `watch` of a
  revision), `listening()`, `stop()` (returns once the port is closed and
  every transfer ended, devices told with an error packet), `stopped()`;
  dropping it stops it), `src/serve/names.rs` (request name to path:
  `parts` refuses empty, >255 bytes, control chars, a leading `/` or `\`,
  any `:`, `..`, `.`/empty parts, Windows specials
  (`workspace::forbidden_in_file_names`, `is_device_name`), a trailing dot
  or space, more than 8 folders; `walk` refuses a symlink or any reparse
  point (junction) on the way; the opened file is canonicalized again and
  must start with the canonical root; uploads `create_new`, `name (n).ext`
  up to 99, only into existing folders), `src/serve/addresses.rs`
  (`machine_addresses()` via `GetAdaptersAddresses` (windows-sys
  `Win32_NetworkManagement_IpHelper`/`Ndis`, added features, no new crate)
  or `getifaddrs`, IPv6 link-local dropped, loopback last;
  `address_facing(ip)` connects a UDP socket (sends nothing) and reads its
  local address; `resolve_host`). `SessionManager::device_hosts()`: the
  open SSH/telnet/raw/system ssh sessions' device hosts (not jump hosts).
- Limits (constants in `tftp.rs`): time limit default 30 min, max 2 h
  (cut); upload default and shell's cap 64 MiB (`MAX_UPLOAD` 1 GiB for the
  API); 16 transfers, 4 per address (more: error 0 "busy"; an upload
  gives its per-address place back once its last ACK is sent, before the
  dally for a repeat; a request finding the cap full yields a few times
  first, so transfers whose last ACK already came end; `Link::hear`
  listens at once: awaiting a plain interval's first tick, which tokio
  rounds up to the next ms, left a transfer deaf and failed back-to-back
  fetches busy on Linux); 30 requests
  per address per 10 s and 100/s in all (more: dropped unanswered, counted
  in `dropped`, one log line per address per window); blksize up to 8192
  (8..65464 accepted, answered capped), timeout option 1..10 s (else not
  acknowledged), tsize answered on read, checked against the cap on write;
  5 retries; log 500 lines. A request from an address not allowed gets no
  reply (logged). `netascii` served as octet; `mail` refused (error 4).
  Each transfer has its own socket on the server's address, connected to
  the device (others' packets never seen). The main socket's receive
  errors (Windows' `WSAECONNRESET` after an error reply to a closed port,
  an oversized datagram) are skipped; 100 in a row end it as `Failed`.
- Shell: `src-tauri/src/tftp.rs` (`TftpServers`, one at a time, the last
  kept stopped for its log): `tftp_offer` (addresses, `suggested`: facing
  an open session's device and not loopback, else the first non-loopback;
  `devices`; defaults), `tftp_start {folder, address, port, minutes,
  allowWrite, anyAddress}` (refused while one listens; `anyAddress` false
  = `Peers::OpenSessions`), `tftp_status`, `tftp_stop`; event
  `tftp-changed` at most every 250 ms while it runs, and once after.
  Nothing else calls `TftpServer::start`: not workspaces, jobs, scripts or
  `enodix-cli`.
- Interface: `lib/tftp.svelte.ts` (store, `followTftp`, `refreshTftp`),
  `lib/TftpPanel.svelte` (`[data-dialog=tftp]`; form `[data-tftp-form]`
  with `tftp-folder`, `[data-tftp-browse]`, `tftp-address` (select),
  `tftp-port`, `tftp-minutes`, `tftp-any-address`, `tftp-allow-write`,
  `[data-tftp-loopback]`, `[data-tftp-devices]`, `[data-tftp-start]`,
  `[data-tftp-error]`; running `[data-tftp-running=<a:p>]`,
  `[data-tftp-peers]`, `[data-tftp-left]`, `[data-tftp-panel-stop]`;
  `[data-tftp-ended=timeUp|stopped|failed]`; log `[data-tftp-log]`, rows
  `[data-tftp-log-row=<file>][data-tftp-outcome=inProgress|sent|received|refused|failed]`
  newest first; `[data-tftp-close]`), `lib/TftpStatusItem.svelte` in
  `StatusLine` (`window.md`). Palette `tftp-server` ("TFTP server"), App's
  `tftpPanel`.
- Tests: `tests/tftp_server.rs` (20: fetch, whole blocks, empty file,
  subfolder, options, uploads refused by default, never replacing, into
  existing folders only, size cap announced and not, names outside and
  device names, junction/symlink, address not allowed, open sessions
  followed (telnet test device), time limit and its cap, stop ends a
  transfer, a silent device given up and its upload removed, per-address
  cap, flood rate, bad packets, missing folder and taken port, machine
  addresses), `serve::names` unit test, `src-tauri/src/tests/tftp.rs`,
  `src/lib/TftpPanel.test.ts`, smoke `tftpServer` (127.0.0.1:22740 with
  any address, fetch, a `..` name refused, both in the log, Stop in the
  status line, then no reply).
- Verified: the core, shell and interface tests on Windows. Not verified:
  the smoke part (not run in this change), a real device (IOS `copy
  tftp:`), Linux (port 69 needs `CAP_NET_BIND_SERVICE`; the error says to
  pick a port above 1023), the Windows Firewall prompt on a real network
  address, IPv6 in use.
- Known limits: names resolved for `OpenSessions` are each given 2 s; a
  device behind a jump host is allowed by its address, which may not be
  where its packets come from (NAT): tick "any address" then. The log is in
  memory only.
- Review fixes (Opus review of the first commit): uploads are capped in
  all per server (`max_total_upload` 1 GiB, `max_upload_files` 200; a
  `Share` of the totals is taken per upload and given back if it fails)
  and need the disk's room (`names::free_space`: `GetDiskFreeSpaceExW` /
  `statvfs`; the announced or largest size, capped by what is left, plus
  `FREE_SPACE_MARGIN` 16 MiB). Opening is by handle (`names::platform`):
  Windows opens each folder with `FILE_FLAG_OPEN_REPARSE_POINT |
  BACKUP_SEMANTICS` and share read/write only (no delete: not renamed or
  swapped while held), refuses reparse points, and checks
  `GetFinalPathNameByHandleW` against the canonical root for the last
  folder, the opened file and each created file; Unix walks with
  `openat(.., O_NOFOLLOW)` from the root's descriptor (`ELOOP`, or a
  `fstatat` that finds a link, is `Link`), and creates, renames
  (`renameat`) and removes (`unlinkat`) by the folder's descriptor. An
  upload is `<name>.enodix-partial` (numbered too), renamed when whole
  onto a free name it first creates empty (`create_new`, so only that
  file of ours is replaced); `Upload`'s drop removes the part. Names
  ending in `.enodix-partial` are refused for reading and writing;
  only the server's own partials are removed: `names::Partials` records
  each (with its held `Arc<Folder>`) until finished or dropped, and
  `TftpServer::remove_partials()` deletes them through those folders (on
  Windows the part is opened with `FILE_SHARE_DELETE` so it goes while
  open). At start `find_partials` (no links followed, depth 8, 100k
  entries, 20 listed) only lists leftovers: `partials_left` in the status
  and one log line "left from an earlier run"; never deleted (a user's
  file may end so; test `partial_files_found_at_start_are_reported_never_deleted_nor_served`).
  The shell stops the server in `end_with_the_app` (`tftp::stop_on_exit`,
  3 s at most), then calls `remove_partials`. `tftp_start` resolves the
  open sessions' names (`Peers::resolve`, giving `Peers::Resolved`) before
  taking its lock. Addresses
  not allowed are checked before the rates (`not_allowed`, one log line
  per `RATE_WINDOW`); `MAX_TIMEOUT_SECONDS` is 10 (a silent device is
  given up within 60 s) and `MAX_TRANSFER_TIME` 60 min caps a slot;
  the main socket is bound through socket2 with `SO_EXCLUSIVEADDRUSE` on
  Windows (`session::exclusive_address_use`); `TftpServers` is a tokio
  mutex held from the check to the start (shell test
  `two_starts_at_once_give_one_server`); logged names lose
  `platform::invisible` characters and requests with them are refused.
  Tests added: totals, partials at start, an upload onto a link (file
  symlink when the account may make one; junction in the middle always),
  not-allowed counting, the exclusive bind (Windows). A swap of a folder
  for a junction mid-transfer is not tested (no deterministic way).
