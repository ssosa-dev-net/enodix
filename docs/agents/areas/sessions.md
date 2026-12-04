# Sessions and transports

The core's session manager and its transports (`crates/core/src/session/`), SSH logins, host keys, algorithms, jump hosts, telnet, serial and session logging.

- `src/session/` — the session manager and the one session interface (bytes in,
  bytes out, resize, close, state changes). Each transport (`ssh.rs`,
  `telnet.rs`, `serial.rs`) is a function that drives a `Link` and returns a
  `CloseReason`. `tcp.rs` has `tcp::connect` (resolve, per-address timeout
  share, failure kinds, Nagle off with `set_nodelay(true)`, #110), shared by
  SSH (a direct connection, the first leg of a jump chain, file
  connections) and telnet; later legs are SSH channels, with no socket of
  their own. russh's `client::Config::nodelay` is not used: it applies only
  in `client::connect`, which opens its own socket, and the app passes its
  socket to `client::connect_stream`. Test (in-crate, the socket read back):
  `tcp.rs` `a_connection_sends_small_writes_at_once`.
- `src/session/output.rs` — the output pipeline: `SessionEvents::next` batches
  output (idle flush, else 10 ms / 64 KiB), and flow control (`Flow`) counts
  unacknowledged bytes. Consumers **must** acknowledge output
  (`SessionEvents::acknowledge` or `SessionManager::acknowledge`, or
  `Relay::acknowledge` with the consumer key once a relay owns the events,
  as in the app), or reading
  stops after `OutputOptions::window` (256 KiB). A transport only reads from
  the device inside `flow.room_to_read()` and keeps taking commands meanwhile
  (see `ssh.rs`); telnet/serial do the same. The interface acknowledges
  once xterm.js has parsed the output, whether its tab is shown or not
  (#102, `terminal.md` "Hidden terminals"): a terminal that is not drawn
  keeps its session read, so its log, keepalives, forwards and second
  channels go on and a serial line without flow control is drained as
  fast as a terminal parses. Test: `session_logging.rs`
  `a_session_whose_output_is_only_parked_is_read_and_logged_to_the_end`
  (a consumer that only parks the output and acknowledges it, 5.5 MiB,
  all logged while the session runs).
- `src/session/output_watch.rs` (#23) — `SessionManager::watch_output(id)`
  gives an `OutputWatch`: a copy of a connected session's output from then
  on (fed in `Link::forward_counted`, beside the log), ended when that
  connection closes. It never acknowledges and never holds reading back
  (at most `WATCH_LIMIT`, 1 MiB, waits in it; the oldest is dropped). Used
  by snippet steps (`terminal.md`); the consumer still acknowledges.
- russh quirk: it adjusts the SSH window by itself; when we stop reading its
  channel, its 100-message buffer fills and its whole connection loop blocks,
  including outgoing data and keepalives. So while the interface is stalled,
  writes queue until acks resume, and a paused session does not notice a
  remote close or a dead link (why it cannot be helped in the session code:
  "Links that go silent", below).
- `src/workspace/jumps.rs` — `Workspace::jump_chain(&ResolvedHost)` →
  the jump hosts in connect order (first = reached directly), each
  resolved with its own settings. References match host ids, then
  ignoring case. A host whose _inherited_ jump host is itself (the
  site bastion in the folder naming it) connects directly; naming itself
  in its own file is a loop. `JumpChainError::Missing | Loop | NotSsh`.
  `Missing.named` (#116): the one host whose _name_ is the reference (a
  newcomer writes `bastion`, not `Site/bastion.yaml`); the message then
  gives its id. References still match ids only (the setting's list
  offers ids, and its note says so).
  `Profiles::jump_hosts(id)` turns the chain into `SshTarget.jump_hosts`
  (`JumpHost { name = host id, host, port, username, auth }`); a jump
  host without a usable profile (none, or not set up here) gets
  `SshAuth::Prompt` and an empty username: once its host key is
  trusted, the session asks "Username: " (echo) and "Password: "
  (hidden) as a `SessionEvent::Prompt`, answered with
  `SessionManager::answer` (the interface's `LoginQuestions`, no
  interface change). `SshAuth::Prompt` with a username asks only the
  password. In `ssh.rs`, each hop is reached through the one before with a
  `direct-tcpip` channel + `client::connect_stream`, with its own
  host-key check (questions name its address/port) and login; its
  questions (keyboard-interactive or the prompted login) get
  `LoginPrompt.name` "Jump host <id>" (`Prompter.jump_host`).
  A hop's failure is `OpenError::JumpHost { name, error }`; a device the
  last jump host cannot reach is `OpenError::Connect("the jump host X
could not reach it ...")`. The jump connections live in `Shell.jumps`
  and are closed after the device. Each hop has its own connect timeout
  (`JumpHost.connect_timeout`, from its own settings). The interface
  learns about a broken chain only from `session_open`'s error (shown
  as the closed reason), after any username/password prompt.
- `src/session/agent.rs` — SSH agents. `SshAgent::System` = the named
  pipe in `SSH_AUTH_SOCK` if set (on Windows only a `\\.\pipe\…` value
  counts; Git Bash sets Unix paths), else the Windows OpenSSH pipe then
  Pageant (keys of every one running); `At(path)` = one pipe/socket;
  `Pageant` = the `pageant` crate (its named pipe, else the window).
  Agents are reached and their keys listed **before** connecting
  (failures: `OpenError::Agent(AgentError::NotRunning|NoKeys|
KeysRefused { tried }|KeyNotFound { key, tried }|Failed)`; `CloseReason::offers_password_login()` is true for
  these and the interface then offers a password prompt). Since #26 item 2
  an agent's certificates are used too: `Agent.keys: Vec<Held>` (an
  `Identity::Key | Certificate` and the agent's comment, agent order),
  tried in `with_agents` with `authenticate_certificate_with`.
  Naming a key (#122): `SshAuth::AgentKey(agent, AgentKeyChoice { key,
  only })`; `agent::open(which, choice)` reorders in `choose`: the named
  key's certificates, then the key, then (unless `only`) the rest in the
  agent's order, and an agent holding the key before the others. A name
  matches a fingerprint (prefix optional) or a comment, and a certificate
  answers to its key's name. A key no agent holds: with `only`,
  `AgentError::KeyNotFound { tried: 0 }` before connecting; without, the
  others are tried and a failure is `KeyNotFound { tried: n }`. Every
  refusal counts the keys tried (`KeysRefused { tried }`, "(3 keys
  tried)"); a counter in `with_agents`. `list_agent_keys(&SshAgent)`
  lists the keys (`AgentKey`) for the Credentials view. Tests:
  `tests/agent_key.rs` (the test server records `keys_tried()`;
  `TestAgent::start_with_key_and_certificate` holds plain keys, a key and
  its certificate, with comments `before-N`, `plain`, `certificate`,
  `after-N`). Hardware security keys (#26)
  work through the agent with no code of their own: an agent's
  `sk-ssh-ed25519@openssh.com` key is an `Identity::Key` like any other
  and the agent's signature is passed on (tested by
  `TestAgent::start_as_security_key`, which signs as a device would, and
  the test server's `SECURITY_KEY_USERNAME`). `*_sk` key files are not
  read (they would need libfido2/CTAP).
- Agent forwarding (#26): `SshTarget.agent_forwarding` (setting
  `agent_forwarding`, off by default; `ssh_target_with` copies it, quick
  connect is always off). `JumpHost` has no such field: never forwarded to
  a jump host. On: `shell_on` sends `auth-agent-req@openssh.com`
  (`Channel::agent_forward(false)`) after the pty request, for the first
  shell and a duplicate; `run_channel` (exec) never asks. Jobs open
  shells too, so `job/run.rs` clears `agent_forwarding` on every target it
  opens (and answers a question it would never get with
  `WithoutForwarding`); a file connection (`connect_device` with `followed`) gets no
  `Hop.forward_agent`. The client
  handler's `server_channel_open_agent_forward` is refused unless
  `Client.forward_agent` is set (the target's own agent if its login is
  `SshAuth::Agent` or `AgentKey`, else `SshAgent::System`; only a terminal's device
  connection has one, which then asks in `shell_on`); each channel the device
  opens is joined to a fresh connection from `agent::connect_stream`
  (`copy_bidirectional`), so a non-running agent fails only that channel.
  The setting only asks (`session/agent_approval.rs`): a session opened
  with `open_host` (it has a `HostOrigin`) whose target asks settles it in
  `SessionManager::start`'s task before `ssh::run`, so nothing reaches the
  device first (the connect timeout has not started). `Gate::settle`:
  `AgentApprovals::approved(key)` → forward; else the tab's `TabAnswer`
  (`Entry.agent_answer`) for the same key; else
  `SessionEvent::AgentForwarding(AgentForwardingQuestion { name, host,
  port })`, answered with `SessionManager::decide_agent_forwarding(id,
  AgentForwardingDecision::WithoutForwarding | ForwardThisSession |
  AlwaysForward)`; closing meanwhile = `ClosedLocally`, never forwarded.
  Every answer is kept as the tab's (reconnects and `reconnect_host` of
  the same entry reuse it; `duplicate` copies it); `AlwaysForward` also
  writes `AgentForwardingKey { workspace, host, address, port }`
  (`workspace` = `HostOrigin`'s workspace id, else `path:<root>`) to
  `<data folder>/agent_forwarding.json` (`AgentApprovals::in_data_folder`,
  read on every check; unreadable = not approved; a failed write still
  forwards this time). A changed address or port, another host id (a
  moved host too) or another workspace id asks again. A session opened by
  its target alone (`open`, `open_with`) never forwards, whatever the
  target's flag says, unless `OpenOptions.forward_agent_without_asking` is
  set (`start` clears the flag otherwise; an `open_host` session ignores
  the option and always asks). Only tests of the mechanics and a caller
  with the user's consent by other means may set it; no code in the app
  does. Callers: quick connections and jobs open by target with the flag
  off; the shell's `open_host` / `reconnect_host` are the terminal's
  workspace sessions; `duplicate` / `reconnect` keep the options. The
  manager's store is in
  memory unless `SessionManager::with_agent_approvals` (on a new manager)
  is given one; the shell gives it the data folder's.
  Second channels: `Command::OpenChannel { forward_agent }` and
  `Entry.channel_agent`: `open_channel` (the back up on login's channel)
  asks none, a `duplicate` of a channel does; `pump` sends
  `auth-agent-req` on a second shell only if both the channel asks and the
  connection forwards. `SessionManager::agent_forwarded(id)` is the live
  value (`Entry.agent_live`, false until settled; a channel: its
  session's, if it asks). The shell's `StateMessage::Connected {
  agentForwarded }` carries it (from the manager when delivered; patched
  in `session_attach`), and the header shows **Agent forwarded**
  (`[data-agent-forwarded]`, danger colour) only while connected and
  forwarding. The question arrives on the `onAgentForwarding` channel of
  `session_open` / `session_reconnect` / `session_duplicate` /
  `session_attach`; `TerminalSession` shows `AgentForwardingCheck.svelte`
  over the pane (`[data-agent-question]`, the address in
  `[data-agent-question-where]`, buttons
  `[data-decision=withoutForwarding|forwardThisSession|alwaysForward]`;
  "without" has focus, Escape answers it) and sends
  `session_decide_agent_forwarding`. A question open when the tab moves
  to another window is not shown there (as for host keys). Smoke:
  `screensOf080` (the question and its address before the login, Escape,
  Forward for this session kept over a reconnect, Always writing
  `agent_forwarding.json` and a new tab not asking; the device's `agent`
  command says whether it reaches the test agent). Tests:
  `tests/agent_forwarding.rs` (the scripted shell's `agent` command opens
  `channel_open_agent` and prints `agent keys: N`, or
  `agent: not forwarded`; `agent unasked` opens one anyway, which is
  refused; `TestSshServer::agent_requests()` counts the forwards asked for,
  to check jump hosts and jobs get none; the question, its three answers,
  "always" across a new manager over the same data folder and asking
  again for a changed port or another host, a job on an approved host, and
  the back up on login channel asking for no agent); the inheritance test
  is in `settings.rs`.
- Key passphrase asked for (#121, `session/passphrase.rs`, `ssh.rs`
  `login` / `ask_passphrase`): an encrypted key file with no stored
  passphrase (or a remembered one that no longer opens it) makes `login`
  return `Login::Passphrase(file)` instead of the old "it is encrypted and
  no passphrase is set" error (a stored passphrase that is wrong still
  fails with "wrong passphrase"). `authenticate` resolves it after `none`,
  like `Login::Ask` (so after the host key and the banner), through
  `ask_passphrase`: a `LoginPrompt` whose `passphrase: Some(PassphraseAsk
  { key_file, attempt, attempts, wrong })` has two questions, the hidden
  passphrase and a `Keep: ` one the interface does not show; the answers
  are `[passphrase, keep]` with keep `""` (once), `"session"` or
  `"profile"`. Same question ids as every prompt (#248): the answer names
  the prompt, a stale one is dropped. `PASSPHRASE_ATTEMPTS` (3) tries, each
  after the first says "Wrong passphrase."; then `OpenError::PrivateKey`
  "wrong passphrase 3 times". Closing the session is Cancel. A right
  passphrase kept as `session`/`profile` goes in a process-wide memory
  keyed by canonical key file (`remembered`/`remember`/`forget`; overwritten
  with zeroize on replace; `forget_key_passphrases()` empties it; there is
  no vault lock to clear it with, so it lives until the app closes), and
  `profile` also calls the saver installed with
  `on_save_key_passphrase` (the shell installs it in `setup`: locks the
  workspace and runs `Profiles::save_key_passphrase` for the `KeyOwner`
  the session's `SshAuth::PrivateKey` carries: that profile only, and only
  while the owner's workspace is the open one; the saver returns
  `Result<(), String>` and a failure is shown in the pane as a dim notice
  line, never with the passphrase, and the login goes on; `Prompter::notice`,
  whose `notices` channel, when set, takes the text instead: a file
  connection passes it on as `OpeningEvent::Notice`, the Files tab as
  `BrowserEvent::Notice`). The question is not asked when the server
  offers no publickey method: the login goes on as a refused key's does,
  to keyboard-interactive if offered. `SshAuth`'s equality compares the
  `owner` too (nothing compares key logins). Shell test:
  `src-tauri/src/tests/sessions.rs`
  `a_key_passphrase_the_user_saves_goes_into_the_sessions_profile` (holds
  `TestApp::owning_saver`, the saver being one per process). Jump hosts ask the
  same way (their prompt name says which; `PassphraseAsk::profile` names the
  profile) and jobs skip a host whose jump host's key needs one too (also
  scripts and enrich jobs, in `tunnelled`). Passphrases are never logged: the
  `Debug` of `SshAuth` hides them, copies are zeroized. A remembered
  passphrase also serves jobs, file connections and backups on login.
  `key_needing_passphrase(&SshTarget)` is what jobs check. Tests:
  `key_passphrase.rs` (asked and hidden, wrong asks again, bounded, a
  stale answer, once vs remembered vs stale remembered, the saver, the
  the saved passphrase going to the session's profile only, the failed-save notice in a pane and in the Files tab, a server that takes no key going on to keyboard-interactive, a jump host's key, job and file job pre-flight and
  the skip lifted once remembered); the example server's
  `--encrypted-key <file>` gives the smoke test its encrypted key. Known
  limit: the global memory is shared by every test in a binary, so tests
  use their own key files and never call `forget_key_passphrases`.
- Login flow (`ssh.rs` `authenticate`): `none` first to learn the
  methods; then the target's method (a key file with its certificate
  beside it, `<key file>-cert.pub` read by `certificate_beside` and kept
  only if it parses and is for that key, tries
  `authenticate_openssh_cert` first and the bare key only after an
  outright refusal; tests `ssh_login.rs` `a_key_file_with_its_certificate_…`
  and the four after it, server user `CERT_USERNAME` trusting
  `support::user_ca()`, `support::user_certificate`,
  `write_certificate_beside`, `TestAgent::start_with_certificate`: a small
  agent of its own, as russh's agent server holds no certificates); then keyboard-interactive only if
  offered and (partial success, or password method not offered, or a key
  file refused, or the password refused: #123). After a key or agent key accepted as a first step
  (partial success) with `password` offered next and keyboard-interactive
  not logging in, "Password: " (hidden) is asked (`ask_password`) and sent
  with the password method; a further partial success goes on to
  keyboard-interactive (issue #26, item 8). Test server user
  `KEY_THEN_PASSWORD_USERNAME`; tests in `ssh_login.rs`
  (`a_server_that_wants_a_password_after_the_key_asks_for_it` and the
  three after it). A key profile cannot hold that password: it is asked
  every time. A refused agent is reported, not turned into a question.
  A refused password goes on to keyboard-interactive once (each method is
  tried once per connection); one lone hidden question for the login's own
  password there gets the stored password (also when the password method
  was not offered, but not after an accepted password: a second password
  question is the user's). `is_password_question` matches the whole
  question (trimmed, lower case, trailing `:` or `：` dropped): a word of
  `PASSWORD_WORDS` (password in common languages), `enter password`,
  `enter your password`, `<user>'s password`, `<user>@<host>'s password`,
  `password for <user>` or `password for <user>@<host>`, with the login's
  own username; a substring match sent the password into "One-time
  password:", "New password:", "Enable password:" and "Password for
  jump01:" (#214's review). Anything else is asked, and a round that asked
  the user nothing leaves `AuthenticationFailed`, as does a hang-up during
  that try (russh's server allows `max_auth_attempts` counting `none`;
  OpenSSH's sshd does not count the first `none`: `edge_ssh.rs`
  `a_device_that_refuses_the_login_and_hangs_up_says_the_login_failed`),
  even a hang-up while the user answers a card (its login grace time): the
  password was refused already. Test server users
  `ASKED_USERNAME` (kbd-int asks the one question `ServerQuirks::ask_first`
  sets; `interactive_answers` keeps the answers; tests
  `the_stored_password_answers_a_question_for_the_logins_own_password`,
  `any_other_question_goes_to_the_user_and_gets_no_stored_password`),
  `INTERACTIVE_ONLY_USERNAME` (password method always refuses; kbd-int asks
  password then code) and `EXPIRED_USERNAME` (kbd-int asks password then
  `NEW_PASSWORD_QUESTION`); `ServerQuirks::password_attempts` /
  `interactive_attempts` count tries; tests in `ssh_login.rs`
  (`a_refused_password_goes_on_to_keyboard_interactive` and the two after
  it). Known limit: russh 0.65.1 has no handling of
  `SSH_MSG_USERAUTH_PASSWD_CHANGEREQ` (message 60 during a password
  request falls through to its public-key branch), so a server that asks
  for a change that way is not answered and the login waits for its
  timeout; an expired password asked about over keyboard-interactive (PAM,
  OpenSSH's sshd) works. Questions reach the owner as
  `SessionEvent::Prompt(LoginPrompt)` (while `Connecting`); answer with
  `SessionManager::answer(id, answers)`, refuse by closing.
- `src/known_hosts.rs` — trusted SSH host keys, per host and port
  (names ignoring case). `KnownHosts::in_data_folder(dir)` = the file
  `<data folder>/known_hosts` in OpenSSH format (`host` for port 22,
  `[host]:port` otherwise), read again on every check; `in_memory()` for
  tests. `check` → `HostKeyStatus::Trusted | Unknown | Changed { stored }`
  (any stored key that differs counts, even of another type); an
  unreadable file or a damaged entry for the host is an error, never
  `Unknown`. `remember` replaces the host's keys (plain or hashed names),
  keeping every other line; it refuses names with `,`, whitespace, `*?!`,
  `[`, `]` or a leading `#@|` (brackets: `[a]:2222` at 22 = `a` at 2222;
  a colon is allowed for IPv6). Entries under hashed names (`|1|salt|hash`)
  count in `check`/`trusted` (`names` in `known_hosts.rs`, #128). Saves
  hold an exclusive `File::lock` on `known_hosts.lock` beside the file
  (`SaveLock`), from the read to the rename, so copies of the app take
  turns (the cli only reads); a reader that meets a missing or refused file
  while a lock file exists waits on a shared lock and reads again
  (`Reader`; the save's own read never waits: it would deadlock on its own
  lock). Both waits (`wait_for_lock`) try the lock once, then take the
  system's blocking lock, which queues waiters fairly, on a helper thread
  and wait on a channel for at most `LOCK_WAIT` (30 s;
  `KnownHosts::in_data_folder_with_lock_wait` for tests), then a
  `TimedOut` error "could not get the lock within N s", so a hung copy
  holding the lock cannot stall this one's saves and checks (they share
  the store's mutex). A helper whose caller gave up drops the file when it
  gets the lock, which lets go of it; until then it stays blocked (one
  thread per given-up wait). An earlier version polled `try_lock`, and
  waiters starved under load (#192's review). The reader's wait itself is
  not exercised by a test: Windows never left the name missing in the
  review's runs.
  `connect_and_log_in` puts the host-key types of `trusted(host, port)`
  first (`algorithms::prefer_stored_key_types`, RSA = any hash), as
  OpenSSH does: a device that gains Ed25519 keeps presenting its trusted
  RSA key. Tests in `tests/host_keys.rs`; two host keys through
  `start_tuned(|c| c.keys.push(rsa))`.
  `SessionManager::new(known_hosts)` / `with_output_options(known_hosts,
options)` take the store. In `ssh.rs` the russh `Client` handler checks
  the key; an untrusted one reaches the owner as
  `SessionEvent::HostKey(HostKeyQuestion { id, host, port, key, stored,
  certificate })`
  (`stored` empty = first use, else `changed()`), decided with
  `SessionManager::decide_host_key_question(id, question.id,
  HostKeyDecision::TrustAndRemember | TrustOnce | Cancel)` (or closing). Cancel → `OpenError::HostKeyNotTrusted`
  / `HostKeyChanged`; store failures → `OpenError::KnownHosts`. The
  connect timeout is paused while the user decides and restarts after.
  Host certificates (#26): `KnownHosts::certificate_authorities(host,
  port)` reads `@cert-authority` lines (OpenSSH patterns: `*`, `?`, `!`,
  ignoring case, `[host]:port` off port 22; a damaged key on a matching
  line is `OpenError::KnownHosts`); the app never writes them. Only when
  there is one does `connect_and_log_in` set
  `Preferred::host_key_certificates` (= the key list) and
  `Client.authorities`. `check_server_key` accepts a certificate when
  `host_certificate_problem` finds none (host type, signer among the
authorities, `validate` now, no critical options (OpenSSH: "unsupported
  critical options"), the target's host among the principals,
  ignoring case; an empty list names none); otherwise it asks about the
  certificate's key, with `HostKeyQuestion.certificate` = the reason
  (`[data-host-certificate]` in `HostKeyCheck.svelte`). Job pre-flight
  (`job.rs` `host_key_warning`) counts a host with a non-revoked authority (`vouching_authorities`) as
  trusted; tunnels and the cli export only plain keys (known limit).
  Revoked keys: `KnownHosts::revoked(host, port)` reads `@revoked` lines
  the same way (`marked` in `known_hosts.rs`); `Client.revoked` is
  checked first in `check_server_key`: a plain key, a certificate's key or
  its signer that is revoked is `OpenError::KnownHosts("... revoked ...")`,
  no question. Marker-line patterns may be hashed (`|1|salt|hash`,
  HMAC-SHA1 of the lower-cased name: `matches_hashed`), as plain entries'
  names may. `KnownHosts::trusted`
  never returns a key a matching `@revoked` line names (tunnel, cli export,
  pre-flight all use it); `revoked_remembered` gives the remembered keys it
  left out, so tunnel and pre-flight say "revoked" instead of "not trusted
  yet" (the pre-flight warning has no `keys` for it: connecting cannot fix
  it). `Store::load` strips a leading U+FEFF, so a marker on the first line
  is read; a save writes the file without it. Tests: `tests/host_certificates.rs`
  (servers get `config.certificates` through `start_tuned`; `host_ca()`,
  `certificate()` in support), `preflight_host_keys.rs`. Known limit:
  plain entries' wildcards and `!` are not interpreted (they never match).
- `src/session/algorithms.rs` — what SSH sessions offer and the
  legacy-crypto switch (`docs/legacy-crypto.md` is the user doc).
  `SshTarget.legacy_crypto` / `JumpHost.legacy_crypto` (each hop its
  own; `ResolvedHost::ssh_target_with` copies the effective setting, quick
  connect is always off) pick `algorithms::preferred(bool)`: our own modern
  lists (russh's defaults plus ECDH-nistp kex and aes128-gcm, minus
  `ssh-rsa`), then `LEGACY_ALGORITHMS` appended. `offered_algorithms(bool)`
  gives the lists; `UNSUPPORTED_ALGORITHMS` documents what russh lacks.
  russh's `NoCommonAlgo` only has the one failing list, so `ssh.rs`
  connects through `recording.rs` (keeps the first 64 KiB the server
  sends, dropped once connected) and `parse_offer` reads the server's
  KEXINIT: `OpenError::Negotiation(NegotiationFailure { kind, offered,
legacy_crypto })` with `legacy_crypto_would_help()` /
  `unsupported_even_with_legacy_crypto()` (simulates negotiation);
  `CloseReason::negotiation_failure()` also unwraps a jump host's.
- russh 0.65.1 → 0.65.4 (#98; still `=`-pinned, `ring`, `des`/`dsa`/`rsa`).
  What changed for the client, and what it does to the app:
  - The key exchange refuses a host key, or a signature, of another
    algorithm than the one negotiated (GHSA-66vf-xq4p-pg7q): a key of
    another type, or `ssh-rsa` (SHA-1) where `rsa-sha2-*` was agreed. The
    check is an exact match on the negotiated name, as OpenSSH's is. With
    legacy crypto on, `ssh-rsa` is in `LEGACY_HOST_KEYS`, so an old device
    that negotiates `ssh-rsa` and signs with it still connects. A device
    that offers `rsa-sha2-*` but signs with SHA-1 (or the reverse) is now
    refused with the switch on or off (0.65.1 took it): the switch cannot
    help, as the device names one algorithm and uses another. Host
    certificates are unaffected (the check is on the certificate's key;
    `host_certificates.rs` passes). The refusal is
    `OpenError::HostKeySignature` (russh's `WrongServerSig`, raised both
    for a signature of another algorithm and for one that does not
    verify): it says the host key's signature was not valid for the key
    exchange or not of the algorithm agreed, that this can mean someone in
    the middle, and its advice names the old-device case;
    it is never retried by itself and never asks about the key. Test:
    `tests/hostile_key_exchange.rs`, a hand-written server answering the
    exchange (curve25519-sha256): both downgrades refused (no `NEWKEYS`,
    the `HostKeySignature` refusal), two controls accepted; against 0.65.1
    the two refusals fail (it accepted the exchange). Not verified on a
    real device: the containerlab lab has no device with legacy algorithms
    (none negotiates `ssh-rsa`, `ssh-dss`, CBC ciphers or SHA-1 key
    exchange), so the legacy paths are tested only against the tests'
    server.
  - A `USERAUTH_FAILURE` that answers no request, and a
    `CHANNEL_OPEN_CONFIRMATION` / `CHANNEL_OPEN_FAILURE` for a channel
    not being opened, end the connection (`Inconsistent`) instead of
    queuing or being taken (GHSA-ppq4-8rhp-9xrq, GHSA-7qgr-cjxw-6vjf).
    Keyboard-interactive (#214) answers each request once, so it is not
    hit; SFTP, SCP and forwards open channels the usual way. Not tested
    here: both arrive encrypted, after the key exchange, which a
    hand-written server would have to implement whole; russh's own tests
    (`unsolicited_userauth_failure_is_rejected`, the channel-open ones)
    cover them.
  - `CHANNEL_CLOSE` from the peer is answered and the channel dropped at
    once (`close_from_peer`); a global request that wants no reply gets
    none; a certificate whose signing key is itself a certificate is
    refused; the `hostkeys-prove` reply's RSA signatures must be of an
    allowed algorithm (the app does not ask for host-key rotation).
  - Unchanged: negotiation and its lists (`negotiation.rs` identical),
    group exchange (the sizes #83 relies on), keepalives (#179), the
    channel buffer and why keepalives stop while output is paused, agent
    authentication, the legacy features.
  - Server-side only (the tests' server): the login banner goes after the
    first `USERAUTH_REQUEST`; pending data of a channel the peer closed is
    dropped.
  - `ssh-key` is still a release candidate (0.7.0-rc.12, russh's choice);
    `rsa` 0.10.0 and `pkcs1` 0.8.0 are final, and `cargo deny` no longer
    ignores RUSTSEC-2023-0071.
  Negotiated algorithms come from the `kex_done` handler callback and are
  sent once as `SessionEvent::Algorithms(Vec<NegotiatedAlgorithms>)` (jump
  hosts first) just before `Connected`; `.legacy` lists the outdated ones.
  The shell forwards it on `session_open`'s `onAlgorithms` channel and
  puts a `negotiation` object in the closed state; `TerminalSession` shows
  the `[data-legacy-crypto]` header marker and `NegotiationFailure.svelte`
  (`[data-negotiation-failure=legacy-would-help|unsupported|no-advice]`).
- Diffie-Hellman group exchange sizes (#83). `algorithms::group_exchange`
  gives `client::Config::gex`: with the switch off, russh's defaults
  (3072 to 8192 bits, preferably 8192); with it on, 2048 (russh's floor,
  `GexParams::new` refuses less), preferably 3072, at most 8192. russh
  ends an exchange whose group is outside the range with a bare
  `Error::KexInit`; `ssh.rs` then calls `algorithms::refused_group` on the
  recorded bytes (the key exchange is unencrypted until `NEWKEYS`): when
  the client's first key exchange the device offers is a group exchange
  and the device's `KEX_DH_GEX_GROUP` (31) prime is of a size not taken
  (in whole bytes, as russh counts), it is `OpenError::Negotiation` with
  `NegotiationFailure::refused_group_size: Some(bits)`. 2048 to 8192 with
  the switch off: `legacy_crypto_would_help()`; below 2048 (or above
  8192): `unsupported_even_with_legacy_crypto() == Some(KeyExchange)`, so
  the card offers the system ssh. Any other `KexInit` stays
  `OpenError::Protocol`. The shell passes `refusedGroupSize`; the card's
  heading is then "The device sent a N-bit key-exchange group"
  (`[data-refused-group=N]`). Tests: `tests/group_exchange.rs` (support:
  `ServerQuirks::send_group(DhGroup)` makes the server's
  `lookup_dh_gex_group` send that group, `asked_group_sizes()` records the
  client's request; `russh::kex::dh::groups::DH_GROUP1` is 1024 bits,
  `DH_GROUP14` 2048), `src/lib/NegotiationFailure.test.ts`; smoke in
  `screensOf080` (`--small-group-device`, 22730). Checked against russh
  0.65.1 and 0.65.4: `client/kex.rs`'s size check, `GexParams` and its
  defaults are the same in both. Known limits: the client still prefers
  the group exchange over a fixed group the device also offers, so a
  device with only 1024-bit moduli that offers `diffie-hellman-group14-sha1`
  too is not reached (a retry without the group exchange would be a
  follow-up); and the system's OpenSSH also refuses a group exchange
  group under 2048 bits, so its tab reaches such a device only if it
  picks a fixed group (one the device offers and the group exchange does
  not come first for it).
- Connection failures and reconnecting (#15). `SshTarget.connect_timeout`
  (`ResolvedHost::ssh_target_with` copies the `connect_timeout` setting;
  quick connect uses the default) bounds each wait on the network while
  opening, per hop: TCP (`tcp::connect` gives each resolved address its
  share), handshake, every login step, the shell start (`within` /
  `deadline` in `ssh.rs`). Time spent waiting for the user (host key,
  login questions) does not count: `UserWait`, shared by `Prompter` and
  `HostKeyAsker`, flags it and the clock restarts after each answer.
  Open sessions send SSH keepalives per `SshTarget::keepalive`
  (`Keepalive::PerConnectTimeout`, the default: one per connect timeout;
  `Off`: none, so a silent link is never noticed; `Every(d)`), the
  `keepalive` setting (#111, which replaced #74's test-only
  `keepalive_interval`, so no test borrows the connect timeout any more);
  jump hosts always use their own connect timeout. `keepalive_max`
  unanswered (default `DEFAULT_KEEPALIVE_MAX` = 2, russh's `keepalive_max`,
  ~3 intervals of silence; jump hosts 2) → `ConnectionLost`. Applies to the
  target only; telnet keeps its own probe and TCP keepalive (connect
  timeout).
- Anti-idle (#111, `session/anti_idle.rs`). `SshTarget.anti_idle` and
  `TelnetTarget.anti_idle`: `AntiIdle { every, send: Option<Vec<u8>> }`.
  `AntiIdleTimer` ticks after `every` without a user write (every
  `Command::Write`, a paste too, calls `AntiIdleTimer::reset`; first tick a
  whole interval after connecting, `MissedTickBehavior::Delay`) in `ssh::pump` (the session's
  own channel only: a duplicated terminal's second channel has none) and
  telnet's `run` loop. Without a string: SSH sends a `keepalive@openssh.com`
  global request that asks for no reply (`Handle::send_keepalive(false)`;
  russh 0.65 cannot send an `SSH_MSG_IGNORE`; the device shows nothing, and
  russh counts no unanswered keepalive for it), telnet `IAC NOP`. With a
  string: `Link::anti_idle_input` gives `Input::free(bytes)` in the device's
  encoding (SSH: pushed to `unsent`; telnet: through `Telnet::input`, whose
  echo is dropped), and `None` while the session is in the multi-send group
  or snippet steps run on it (`SessionManager::step_run_sessions()`, kept
  by `StepRuns::start`). On SSH the string waits in `idle_text` until the
  send slot is free and the gate is asked again right before it is written;
  a user write drops a waiting one. Jobs open their sessions with
  `anti_idle: None` (`job/run.rs`), a second channel has no timer, serial
  ignores the setting.
  The group is known through `MultiSendSessions` (an `Arc` set of session
  ids): every `SessionManager` has one (`multi_send_sessions()`), the layout
  publishes into it (`Windows::share_group_with`, kept current by
  `group_changed`, `attach_session` and `move_session`), the shell wires
  the two in setup. Anti-idle never goes through `route_input`, input
  origins or `StepRuns::user_input` (it stops no snippet run and is not
  recorded as typed), and is counted against no `InputQueue`. Known limits:
  `send_keepalive(false)` in russh 0.65.4 still pushes a
  `GlobalRequestResponse::Keepalive` onto `open_global_requests` that is
  never answered (it grows one entry per tick and could mismatch a later
  reply-carrying global request); no public call avoids it, so it is kept
  (the client sends no other global request that waits for a reply);
  the string can still land in a half-typed line if the pause was shorter
  than the interval at the time it was written (the settings editor warns);
  a device that only resets its idle timer on a shell byte is not helped
  by the no-string form; the device's echo of a string is ordinary output
  (the tab shows activity). Tests `tests/keepalive_anti_idle.rs`: keepalive
  off sends nothing and a silent link is not noticed, the interval (15 s
  default connect timeout, 1 s keepalive), the unanswered count, the
  default values, the no-string SSH message and telnet NOP, the string
  typed at the interval, never in the group (SSH and telnet, and typed
  again after leaving), the settings (inheritance, targets, file, limits,
  IPC).
  Failure kinds: `OpenError::NameNotResolved | Unreachable |
ConnectionRefused | TimedOut { after, stage } | AuthenticationFailed`
  (`stage`: `ConnectStage`, #140, below),
  `ClosedBeforeLogin` (#101: not a byte of SSH before the device hung up,
  as IOS does with every vty line taken), `Connect(String)` for the rest;
  `CloseReason::ConnectionLost`. A logged-in connection with no terminal
  (`FileConnection`, `session/connection.rs`) is in `files.md`. The
  manager keeps a closed session's target until `discard(id)`:
  `reconnect(id, size)` → new `SessionEvents`, same id (`StillOpen` if
  open), to the same target (quick connections; a session to a host
  reconnects as worked out again, below); `duplicate(id, size)` → a new
  session with the same target, login and origin. Shell:
  `session_reconnect` / `session_duplicate` (new channels
  each time; a Tauri channel cannot be reused) / `session_discard` (the
  interface discards on unmount instead of closing). Interface:
  `openSession(source, size, handlers)` (`source` = target or
  `{ kind: "duplicate", of: id }`); `Session.reconnect(size)`. A closed
  `TerminalSession` keeps its scrollback, shows `[data-session-ended]`
  ("Press Enter to reconnect") and Enter in the terminal reconnects,
  writing a `--- reconnecting ---` marker; once `session_reconnect`
  answers, the terminal's size is sent again if it changed meanwhile (the
  ended bar goes at once, and the resize it causes could reach the old
  connection: the device stayed two rows short, found by the smoke on a
  busy machine while doing #121). Duplicate opens a new tab
  beside the original; "New connection" on a closed session dismisses
  its tab (connect view in that pane).
- Character encoding (#24). `encoding` setting (inherited; `utf-8` default,
  `iso-8859-1`, `windows-1252`, `cp437`; `workspace::Encoding`, conversions
  in `session/encoding.rs`: `decode` device bytes → UTF-8, `encode` typed
  UTF-8 → device bytes, `?` for a character it lacks, non-UTF-8 input passes
  as it is). `OpenOptions.encoding` (set by the shell's `host_options` from
  the resolved host; quick connections, second channels and local shells use
  UTF-8) goes to `Link.encoding`: `forward_counted` converts all output
  before the log, the watchers and the terminal (the extra bytes are counted
  as read, so acknowledgements balance) and `Link::command` converts every
  `Command::Write`. Single-byte encodings only (no state across chunks).
  Jobs, backups and scripts open with `OpenOptions::default()` and still read
  UTF-8: a known limit. Tests: `tests/encoding.rs`.
- Automatic reconnect (#24). `auto_reconnect` setting (inherited, off).
  All of it is the core's (`session/auto_reconnect.rs`):
  `CloseReason::allows_auto_reconnect` (connection lost, name not resolved,
  unreachable, refused, `Connect`, closed before login, a timeout only at
  the TCP, identification or key-exchange stage, a jump host's such error;
  never a timeout from the login on, `OpenError::EndedDuringLogin`, a
  refused login, key or agent failure, host key, or a close the user made:
  the credentials may have reached a RADIUS or TACACS+ server that counts
  each try). `EndedDuringLogin(String)` (reads as `Connect`, "could not
  connect: …") is what `ssh.rs`'s `ended_during_login` gives for a
  connection that closed, broke or stopped answering once the login began,
  for the device and a jump host's own login alike; `blame_jump_hosts`
  passes it on (`from_login_on`, `ended`): a jump host lost or silent while
  a later hop was logging in (or timed out from the login on) is a
  `JumpHost { EndedDuringLogin }` too, else `Connect`. `AutoReconnect`
  (`after_close(&CloseReason, now: Instant)` → `Option<Retry>`,
  `connected(now)`, `restart`, `stop`, `gave_up`; waits
  `AUTO_RECONNECT_DELAYS` 2, 4, 8, 16, 30, 60, 60, 60 s, then it gives up)
  and `AutoReconnects`, one per session id. The time is passed in (tests
  drive it without sleeping). `connected` ends a stop and notes the time
  but keeps the count: only a close `AUTO_RECONNECT_STABLE` (60 s) or more
  after the last `Connected` starts it again, so a telnet peer that accepts
  then resets (telnet is `Connected` once TCP opens) or an SSH device that
  drops right after the login runs out of tries instead of being retried
  every 2 s for ever (each try a full login, backup on login and forwards);
  `restart` (the user's Enter) clears it. The shell keeps one
  `AutoReconnects`; `Channels` feeds it every state with `Instant::now()`
  (`Connected` notes, `Closed` plans) and sends `retry { seconds, attempt,
  of }` and `gaveUp` in `StateMessage::Closed`; the interface tells it
  `session_auto_reconnect_enable` (the host's setting, from
  `reconnecting_hosts` in the workspace view, applied as the session shows),
  `_stop` (a key) and `_restart` (Enter). `TerminalSession` only counts the
  wait down in the closed bar (`[data-auto-reconnect]`, then
  `[data-auto-reconnect-gave-up]`) and calls its own `reconnect()`.
  Tests: `tests/auto_reconnect.rs` (its `as_the_shell` runs a session
  against the in-process servers as the shell would, reconnecting at once
  on each `Retry`: a device or jump host closing during its login, a jump
  host cut while the device logs in, one login each; a hang-up before the
  login retried until it gives up; the count with passed-in times). Smoke:
  `screensOf080` (the countdown after the shell's `drop`, the try made by
  itself, a key stopping the second countdown, Enter reconnecting).
- What to check next (#116). `OpenError::advice()` / `CloseReason::advice()`
  → `Option<String>`, a sentence for the user: `NameNotResolved`,
  `Unreachable`, `ConnectionRefused { port }` (the Port setting, SSH or
  telnet on), `TimedOut` (by stage since #140: `ConnectStage::advice`),
  `AuthenticationFailed` (username and password; a profile's are changed
  in the Credentials view, then connect again), the three agent errors,
  `HostKeyChanged`; `JumpHost` wraps its error's advice as "For the jump
  host X: …"; everything else (and `ConnectionLost`, `ClosedLocally`)
  `None`. The shell's `StateMessage::Closed.advice`; the interface shows
  it (see `window.md`), then "Press Enter to reconnect." (since #130).
  Tests: `connection_errors.rs`
  (`a_failure_says_what_to_check_next`, `a_refused_port_comes_with_its_advice`).
- Which stage did not answer (#140). `OpenError::TimedOut { after,
  stage: ConnectStage }`; the text is `"{stage} within {after} s"`, made
  in the core only (the shell's closed state, jobs and the Files tab
  carry `to_string()`; the interface shows it; the cli's tunnels get the
  core's text through `tunnel.rs`). Stages and words:
  `Tcp { host, port, via: None }` "no TCP connection to H port P",
  with `via: Some(jump)` "... through the jump host J" (the
  `direct-tcpip` request the last jump host never answered, and
  `JumpConnections::forward` for tunnels, untested there); `Identification` "connected,
  but no SSH identification line came"; `KeyExchange` "the SSH
  identification line came, but the key exchange did not finish";
  `Login` "the key exchange finished, but the login got no answer";
  `Channel` "logged in, but the request for a session channel got no
  answer"; `Shell` "logged in, but the shell did not start";
  `Subsystem { name }` "logged in, but the request for the sftp
  subsystem got no answer". A jump host's is wrapped as before:
  "jump host bastion: the key exchange finished, but ...". Each has its
  own `advice()` (Tcp: address, device up, firewall, and with `via` that
  the jump host reaches it; Identification: the Port setting, not an SSH
  server; KeyExchange: a slow device; Login: RADIUS/TACACS+; Channel,
  Shell, Subsystem: busy or out of sessions; all end with the Connect
  timeout). How (`ssh.rs`): `within(timeout, user, &Progress, work)`;
  `Progress` (an `Arc<Mutex<Step>>`) is set by the work as it goes
  (`connect`: Tcp, then `Step::Handshake(FirstBytes)` once the socket or
  the jump host's channel is there, then Login once `connect_stream`
  returns; `open_shell`: Channel, then Shell after the channel opened;
  `Connected::subsystem`: Channel then Subsystem; `exec`: Channel, the
  command's request waits for nothing) and read when the deadline fires.
  Identification versus key exchange is read from what the device sent
  (`FirstBytes::has_identification`: a line starting `SSH-` ended by LF;
  lines before it do not count), since russh calls no handler between
  the two. `tcp::connect`'s own timeout (telnet's only one) gives `Tcp`.
  Unchanged: the limits and when each starts (one deadline per hop for
  connect-to-login, one for the shell start, the clock restarting after
  each answer of the user), `blame_jump_hosts` (still matches any
  `TimedOut`), keepalives. Telnet has only the TCP stage: a telnet
  session is `Connected` once TCP is, and no timeout waits for a prompt
  (a job's "no prompt after logging in" is the job's own, over SSH).
  Before the TCP connection, the agent listing (`agent::open`, its own
  limit) and reading the key run inside the hop's deadline too; a wait
  there would read as the TCP stage (not met, not tested). Tests:
  `tests/connect_stages.rs` (one per stage, lines before the `SSH-` line,
  the first and the second jump host named with their stage, a device
  the jump host gets no TCP connection to, telnet, a file connection's
  login, SFTP's channel and subsystem requests); `edge_jobs.rs`
  `hosts_failing_in_every_way_at_once_each_end_with_their_own_reason`
  (a job's three timeouts now read differently); `edge_ssh.rs`,
  `edge_jump_hosts.rs`, `connection_errors.rs` compare the stage.
  Support: `UnansweringPort` (a listener that never accepts, its backlog
  filled: Linux drops further SYNs; Windows refuses them only after
  about 2 s, so the tests use 1 s), `Stage::Subsystem`, and the test
  server's `direct-tcpip` now connects on the side (a jump host keeps
  answering pings while its connection to the device hangs, as sshd).
  Left as they are: the SFTP and SCP stall timeouts (`FileError::TimedOut`,
  `ScpError::TimedOut`, "the device did not answer within N s"): each is
  one request of a transfer or a listing, so the stage is already known
  from what was being done. An `sftp` subsystem accepted whose first
  SFTP request is never answered is found as "no SFTP" (not a byte of
  SFTP from the device: `NoSftp::ClosedBeforeReply`, which leads to the
  SCP fall back), not as a timeout: tried while doing #140, unchanged
  and untested. Not verified on a real device.
- Logins kept for reconnects, and the vault lock (#96). `Entry` (the
  manager's record of a session) wipes its target's passwords and key
  passphrases on drop (`SessionTarget::wipe`), and `reconnect_host` wipes
  the target it replaces; `TypedLogin` zeroizes its password on drop.
  `SessionManager::forget_logins()` (called by `VaultLocker::lock`): every
  entry's `SshAuth::Password` → `Prompt` (username kept), key passphrase →
  `None`, jump hosts too, and a typed origin's password emptied
  (`HostOrigin::forget_typed_password`), and a telnet or serial origin's
  `LoginAnswers` (#131) dropped (`HostOrigin::forget_login_answers`; its
  `Drop` wipes the password and, with `enter_enable`, the enable secret), so a reconnect as made answers nothing and
  one worked out again is `VaultLocked`; returns how many held one. Open
  connections are not touched. `Reconnection::work_out*`: a
  `ProfileError::Store` while `Profiles::vault_locked()` →
  `ReconnectRefused::VaultLocked { name }` (advice: the master password);
  a typed origin with an empty password reconnects with `Prompt` and a note
  ("dropped when the vault was locked"). Shell: `ReconnectFailure.locked`;
  the pane asks with `VaultUnlockCard` and reconnects after the unlock
  (`window.md`). An automatic reconnect refused so shows the same card.
  The race between working a reconnect out (reading the profile) and
  `reconnect_host` keeping the target is closed by a lock generation:
  `logins_generation()` read before the work-out, then
  `reconnect_host_as_of(.., as_of)`, which checks it under the sessions
  lock (`forget_logins` bumps it under the same lock) and on a mismatch
  wipes the new target and returns `SessionError::VaultLocked` (shell:
  `ReconnectFailure.locked`). `reconnect_host` is the unchecked form.
  The same check guards a new session: `open_with_as_of` and
  `open_host_as_of` (the shell's `session_open` reads the generation
  before working the target out). `forget_logins` also takes each entry's
  `options.when_connected` (the backup on login: its `HostWork` holds the
  profile target and enable secret), so a reconnect made as before backs
  up nothing; one worked out again plans a new backup, which reads
  nothing from a locked vault. The backup's own clones (the connection's,
  a backup waiting at its question) keep its logins out of its `HostWork`
  in a `Secrets` shared by every clone and held (weakly) by the
  `LoginBackupGate`: `LoginBackupGate::forget_logins()` (the shell's lock
  hook) wipes them, drops every waiting question and marks them
  forgotten. A backup checks before asking, after the answer and just
  before it runs (when the logins go into its work) that it was not
  forgotten and that `ConnectedSession::vault_locked_since_connecting()`
  (the generation the connection started with) is false; otherwise it
  reports `Failed { reason: BACKUP_VAULT_LOCKED }` and sends nothing.
  Tests: `tests/login_backup.rs`
  (`a_lock_drops_the_backup_on_login_with_the_sessions_login`,
  `a_backup_waiting_at_its_question_is_dropped_by_a_lock`,
  `back_up_answered_after_a_lock_is_refused`), `tests/vault_lock.rs`.
- Reconnecting a host with what it has now (#130, `session/origin.rs`;
  findings 11 and 13 of #116). A session to a workspace host is opened
  from `Profiles::host_session(id, HostWay::Ssh { typed } | Telnet |
Serial)` → `HostSession { target, origin: HostOrigin, login:
SessionLogin, note }` (through `profile_target` / `prompted_target` /
  `telnet_target` / `serial_target`) and `SessionManager::open_host`,
  which keeps the `HostOrigin` in the entry (workspace root, host id, the
  host's name and protocol setting then, and the login: the profile's
  name, or the `TypedLogin` with the usable profile it was typed beside;
  `Debug` hides the password; dropped with `discard`). `origin(id)` gives
  it (`None` for `open` / `open_with`: quick connections).
  `Reconnection::work_out(&origin, Option<&Profiles>)` decides, and
  `reconnect_host(id, HostSession, size, OpenOptions)` reconnects in
  place with the new target, options and origin. The rule (module doc):
  a workspace not open (or none) → `AsMade { note }` (the shell calls
  `reconnect`); the host gone (deleted, moved outside, its file a
  problem) → `ReconnectRefused::Gone`; its protocol setting changed since
  the last connection to one that is not the session's transport (SSH
  opened on purpose on a telnet host stays SSH) → `ProtocolChanged`; no
  address (not serial) → `NoAddress`; a broken jump chain, no serial
  port, an unreadable store → `Unusable`
  (each has `advice()`). Then: profile login → the host's usable profile
  now (`note` "Logging in with the credential profile X, which r1 has
  now." when its name differs), else `SshAuth::Prompt` with an empty
  username (the device's "Username: "/"Password: " questions, as a jump
  host without a profile asks) and a note saying why (no profile now, or
  X not set up: "...or set the profile up in the Credentials view"); the
  origin keeps the old profile name, so it is used once back. Typed login
  → kept with the host's settings of now, unless the host has a usable
  profile now other than the one it was typed beside (none, or a
  different name, or set up meanwhile): then the profile, with the note,
  and the typed login is dropped. The password fall back (typed beside
  the agent's profile) is thus kept while the host keeps that profile.
  Telnet/serial → the host's target of now. A host renamed or moved in
  the app keeps its sessions (#99): `SessionManager::move_hosts(root,
  moves)` (called by `history::carry`) points their origins at the new
  ids. Shell: `session_open` builds `HostWay` from `ConnectTarget`;
  `host_options` gives the log (`host_log`, the `logging` setting now)
  and, over SSH, `LoginBackup::plan` with the `HostSession.login` — both
  worked out again on a reconnect, so a host's logging and
  backup-on-login settings and profile of now apply (the backup's
  "plan made at open" limit of #46 is gone). `session_reconnect` →
  `Reconnected { consumer, note }`, or `ReconnectFailure { reason,
  advice }` (nothing tried). Interface: `Session.reconnect` resolves to
  the note, written dim under `--- reconnecting ---`; a refusal is the
  closed state's reason and advice (`reconnectFailure` in `session.ts`).
  Every window's terminal goes through the same command. A reconnect by hand
  is Enter or the menu's Reconnect; the automatic reconnect (`auto_reconnect`,
  see "Automatic reconnect (#24)" above) calls the same `reconnect()`. The
  terminal size is still sent once the reconnect answers.
  Known limits: the session's tab label, header title and jump host
  marker and `SessionRecord` stay what it opened with (as for a moved
  host); a reconnect that switched a typed login to a profile does not
  offer the agent card's password login (the tab's `profileLogin` is
  from the open); Duplicate still copies the original's target (it
  carries the origin, so the copy's own reconnects work it out again);
  the note can in theory land after the first output (it is written when
  the command answers). Tests: `tests/host_reconnect.rs` (corrected
  profile password, corrected port, jump host set meanwhile, host
  deleted, protocol switched to serial, SSH on a telnet host, typed login
  kept with new settings and in a duplicate's origin, typed beside its
  profile kept, typed giving way to a new profile and to one set up
  meanwhile, profile gone or not set up asking, profile renamed on the
  host, a host renamed in the app, quick connection, workspace not open,
  size of now). Smoke: `credentialProfiles` (wrong password in the
  profile, Enter: refused with the advice and "Press Enter to
  reconnect."; corrected, Enter: connected).
- Telnet (#16, `session/telnet.rs`). `SessionTarget::Telnet(TelnetTarget
{ host, port, connect_timeout })`; no login in the protocol: the device
  asks in its output and the user types in the terminal. On connect it
  offers `WILL NAWS`, `WILL TTYPE`, `DO SGA` (an `Agreement::Asked`
  state, so the device's answer is not answered again: no loops), and
  takes the device's requests: NAWS (size sent once agreed and on every
  resize), TTYPE (`TERM` = `xterm-256color`, shared with SSH), ECHO
  (device echoes if it offers `WILL ECHO`; otherwise the session echoes
  typed input itself: printable bytes and tab, CR as CR LF, BS/DEL as
  `\b \b`, never control characters or escape sequences), SGA both
  ways; the rest refused.
  `0xFF` doubled both ways; Enter (CR) goes out as CR LF, a LF right after
  a CR is dropped; incoming CR NUL → CR. A writer task sends input so
  reading continues meanwhile; reads only inside `room_to_read()`. Device
  closing → `RemoteExited { exit_status: None }`; read/write error →
  `ConnectionLost`. A link that goes silent is noticed by a timing-mark
  probe and TCP keepalive (#133, "Links that go silent" below).
  `SessionTarget::encrypted()` / `SessionManager::encrypted(id)` (false
  for telnet). `Profiles::login(id)` follows the resolved protocol and
  returns `HostLogin::Telnet` for telnet (`HostLogin::Serial` for
  serial); `login_with(id, Protocol)` picks one;
  `profile_target` is always SSH. `Profiles::telnet_target(id)` works for
  any host (its port or 23) and fills `TelnetTarget.jump_hosts` as
  `Profiles::jump_hosts` does (#26 item 7; `ProfileError::
  TelnetThroughJumpHost` is gone). `telnet::run` then opens the chain with
  `ssh::open_jump_chain` (host keys and logins asked as for SSH, the
  questions named "Jump host <id>"), takes a `direct-tcpip` channel from
  the last hop (`JumpConnections::forward`, the telnet connect timeout)
  and runs telnet over `Channel::into_stream()` split in two (the socket
  path's `set_nodelay`/keep-alive do not apply; the timing-mark probe
  does). The channel's stream ends both when the device closes and when a
  jump connection dies, so at its end `stream_ended` waits up to
  `JUMP_LOST_WAIT` (250 ms) for `JumpConnections::lost()`: a lost jump
  host is `ConnectionLost` (retried by `auto_reconnect`), else
  `RemoteExited`; a device's close through a jump host so ends 250 ms
  later. The jump connections drop when the session ends. Login banners
  of the jump hosts are not shown. `SessionRecord::for_host` gives telnet
  its jump host (header "via X"; the Unencrypted marker's title names the
  leg from it). Snippet jobs and config backups reach such hosts the same
  way since #134 (jobs.md, "Telnet hosts"); script tunnels still skip them
  (`SkipReason::TelnetBehindJumpHost`). Tests: `jump_hosts.rs`
  `a_telnet_host_with_a_jump_host_connects_through_it` and the three
  after it, `a_telnet_session_whose_jump_host_goes_away_closes_as_a_lost_
  connection` and the device's own close after it; `telnet_session.rs`
  `a_telnet_host_behind_a_jump_host_goes_through_it`.
  Credential profiles are not used for telnet logins unless the host's
  `answer_login` is on: "Telnet and serial logins answered from the
  profile (#131)" below. Tests: `tests/telnet_session.rs` against `support/telnet.rs`
  (`TestTelnetServer::start()` / `start_with(EchoMode::Remote|Line)` /
  `start_waiting_for_offers()` (never sends `DO NAWS`/`DO TTYPE`),
  scripted device: `Username: `/`Password: `, then `size`, `term`,
  `echo off|on`, `binary`, `flood`, `exit`; unknown lines print
  `UNKNOWN_COMMAND` + the line). Shell: `ConnectTarget::Telnet { id }`,
  `host_login(id, protocol?)` → `LoginView::Telnet`, `session_open` /
  `session_duplicate` return `{ id, encrypted }` (`Session.encrypted` in
  the interface). Interface: `prompt(host, protocol?)` in `App.svelte`;
  the side panel has `Connect` (`[data-connect=default]`) plus
  `[data-connect=ssh|telnet]` for the ways that are not the host's own
  (Telnet is offered behind a jump host too since #26; `otherWays(effective)`
  in `ways.ts` blocks only serial without a port);
  `TerminalSession` shows `[data-unencrypted]` ("Unencrypted").
- Serial (#17, `session/serial.rs`). `SessionTarget::Serial(SerialTarget
{ port, parameters: SerialParameters })` (camelCase serde; default 9600
  8N1 no flow control). The system seam is the `SerialPorts` trait
  (`list`, `open` → `Box<dyn SerialLine>`: `read`/`write` wait at most
  `SERIAL_POLL` (100 ms) and return `Ok(0)` for nothing, `set_break`,
  `check`, `try_clone`); `SystemSerialPorts` = the `serialport` crate
  (blocking; DTR on at open, RTS on unless hardware flow control, both
  best effort: a pseudo terminal has no modem lines and refuses them
  with ENOTTY, which made a console forwarded with `socat pty,...`
  unopenable until #58; mark/space parity refused; descriptions drop a
  trailing `(COMn)`). `tests/serial_pty.rs` (Unix) drives the real
  driver on a pseudo terminal pair (#58).
  `SessionManager::new`/`with_output_options` use the system's;
  `with_serial_ports(known_hosts, options, Arc<dyn SerialPorts>)` injects
  another. `serial_ports()` lists, naturally sorted (COM3 < COM10).
  Per port: a reader thread `serial reader <port>` (waits for
  `room_to_read` via a park-based `wait_on_thread`, no runtime needed;
  counts `flow.read` itself, then `Link::forward_counted`; while paused it
  calls `check()` every poll so an unplug is noticed) and a writer thread
  (input and breaks in order; `BREAK_DURATION` 500 ms). `send_break(id)`
  (`SessionError::BreakUnsupported` for SSH). Telnet (#24): `Command::Break`
  sends `IAC BRK` (RFC 854) through the same writer queue, after the input
  before it; a terminal server turns it into a break on its console line.
  SSH cannot yet: `russh` 0.65.4 (as 0.65.1) has no `break` request (RFC 4335) and no raw
  channel request, so it needs a deliberate `russh` bump or a patch (known
  limit). Tests: `tests/telnet_session.rs` (`breaks` counter in
  `support/telnet.rs`), `an_ssh_session_cannot_send_a_break`;
  `transport(id)` / `SessionTarget::transport()` → `Transport`. A
  failing read/write/check → `CloseReason::PortLost { port, reason }`
  ("…stopped working; was the adapter unplugged?"); open failures →
  `OpenError::SerialPort { port, reason }`. `Closed` is sent only after
  both threads let go of the port (so reconnect works at once).
  `encrypted()` is true for serial (no network). Profiles:
  `serial_target(id)` (any protocol; `ProfileError::NoSerialPort`).
  Shell: `ConnectTarget::Serial { id }` / `QuickSerial { port,
parameters }`, `serial_ports`, `session_break`, `Opened.transport`.
  Interface: QuickConnect has `[data-quick-mode=ssh|serial]`;
  `SerialPortList.svelte` (`[data-serial-ports]`, `[data-serial-port=…]`,
  `[data-serial-refresh]`); SettingsPanel's `serial.port` row has a
  datalist of detected ports; TerminalSession's menu offers
  `[data-send-break]` for connected serial and telnet sessions. Tests: `tests/serial_session.rs` over
  `support/serial.rs` (`VirtualSerialPorts`: loopback-TCP-backed virtual
  pair; exclusive open, records parameters, breaks, reader thread names;
  `VirtualDevice::unplug`). No com0com here: the `serialport` driver
  calls are only exercised by `system_*` tests (list; open a missing
  COM250) and the smoke's `serial` part. Break, unplug, DTR/RTS on a real
  adapter: not verified yet. Never open the machine's real ports in tests
  (this one's COM4 is not a console).
- Serial port names (#90). `PortNameRule::{Windows, Unix}` (plain text
  rules, both tested on every system; `this_system()`, `problem(name)` →
  a sentence naming what a port looks like, `fits_any(name)`). Windows: a
  bare device name with no `\`, `/`, `:`, wildcard, blank or control
  character and not all dots (`COM3`, `CNCA0`), optionally after `\\.\`.
  Unix: `/dev/tty<name>`, `/dev/cu<name>`, `/dev/pts/<digits>`, `/dev/serial/<x>`,
  no `..` component; since #202 not `/dev/tty` or `/dev/cu` alone, not
  `/dev/tty` followed only by digits (the Linux virtual consoles, any number),
  not `/dev/pts/ptmx` (opens a pty master), nothing below a device
  (`/dev/tty/x`, `/dev/pts/3/x`; `/dev/serial/` keeps its folders). Both rules
  and `fits_any` refuse a name over `MAX_PORT_NAME_LEN` (256 bytes) with its
  own sentence (no mention of COM3). `SystemSerialPorts::open` checks this system's rule
  after the parameters (InvalidInput, so the mark parity test keeps its
  reason) and before the driver; on Unix it opens with `open_native` and
  refuses a descriptor that is not `isatty` (`must_be_a_terminal`, unit
  tests in `serial.rs`). The virtual ports of `support/serial.rs` are not
  checked (their `COM3` runs on Linux too): the rule is the system seam's.
  The workspace (`serial_from_mapping`, the edit's `checked`) takes a name
  that fits either rule (one workspace serves both systems): file problem
  "`serial.port` must be the name of a serial port, such as COM3 or
  /dev/ttyUSB0", `EditError::Invalid`. Tests: `tests/serial_port_names.rs`
  (both rules both ways, the listed ports, load, edit, open through the
  real driver only with refused names or names no machine has). Known
  limits: a Bluetooth `/dev/rfcomm*` is refused; on Windows a bare device
  that is no port (`PhysicalDrive0`) fits the rule and is refused by the
  driver itself (`GetCommState` fails before anything is written).
- XMODEM and YMODEM on serial sessions (#47, `session/modem.rs`).
  `SessionManager::start_transfer(id, TransferRequest { protocol:
ModemProtocol::Xmodem|XmodemCrc|Xmodem1k|Ymodem, action:
TransferAction::Send(paths)|Receive(path), timeouts: TransferTimeouts {
start 60 s, reply 10 s, retries 10 } })` (async; opens the files, or
  creates the XMODEM file / checks the YMODEM folder, before it returns:
  `TransferError::Unsupported` for any other transport, `Running`,
  `NothingToSend`, `OneFileOnly`, `File { path, reason }`, `Session`) and
  `cancel_transfer(id)`. `modem::Transfer` is a sans-IO engine (no I/O on
  the line: `received(bytes, now)`, `tick(now)` at `deadline()`,
  `cancel()`, `take_output()`, `take_status()`, `take_leftover()`; it
  reads and writes the files itself). `serial::run` holds it: while it
  runs, bytes read are acknowledged in `Flow` at once and fed to it (never
  `forward_counted`: not logged, not watched, no `Output`), typed input
  and breaks wait in `held`, and its output goes to the writer queue as
  raw bytes; `pump` reports `SessionEvent::Transfer(TransferStatus)`
  after each step (state `Waiting|Running|Done|Cancelled { by_device
}|Failed { reason }`, file, file bytes and size, files done/total, bytes,
  blocks, retries, `saved`) and, once ended, sends what came after it to
  the terminal (`Link::output`) and then the held input. A session ending
  mid-transfer cancels it. Protocol choices: a receiver asks every 3 s
  (`C`, or NAK for `Xmodem`; `XmodemCrc`/`Xmodem1k` fall back to NAK
  after 3 `C`s); 1 KiB blocks only with CRC, a file's last ≤128 bytes in
  a 128-byte block (as lrzsz); YMODEM headers carry the size and octal
  mtime; the first EOT of a YMODEM file is NAKed by the receiver and not
  counted as a retry by the sender; the sender takes no answer to the
  empty end-of-batch header within 2 s as done (`rb` sends none). The
  cancel is 8 CAN then 8 BS; two CANs between blocks cancel. Receiving
  (review of #56): a damaged block, or a byte other than SOH/STX/EOT/CAN
  where a block should start once the sender has begun, starts a purge
  (`Receiver::purge`: everything dropped until 1 s of quiet, `PURGE_QUIET`
  capped by `reply`, then NAK), so a block's data is never scanned as
  control bytes; an EOT counts only after 250 ms of quiet (`EOT_QUIET`: a
  block that lost its SOH has its number, 4 for block 4, right behind
  it); the CRC to checksum fall back happens only if no block has begun
  (`answered`); a YMODEM receive fails at a data block before any header;
  dropping a `Receiver` (a transfer refused with `Running`, or never run)
  removes its `.part` file. Before a transfer is in place the device's
  bytes are the terminal's: a receiver's `C`/NAK sent before Start
  reaches the terminal (the cause of the flaky checksum test, whose
  `Reported::before` now holds it). Receiving:
  XMODEM's trailing `0x1A` are stripped (the last block is held back),
  YMODEM files are cut to the header's size; names keep their last part
  only, with `<>:"|?*` and controls as `_` (`safe_name`), created with
  `create_new` as `name (2).ext` and so on (Windows device names such as
  `NUL.txt`, `COM3` get a `_` first); a file cut short is removed. An
  XMODEM receive writes `.<name>.part` beside its target (`create_new`)
  and renames it over the target in `ReceiveFile::finish`, so an existing
  file survives a cancel or failure (review of #56); a YMODEM file shorter
  than its header's size fails the transfer and is removed.
  Telnet, SSH and local transports ignore the commands. Shell:
  `session_transfer_start(id, request)`, `session_transfer_cancel(id)`;
  `Channels::deliver` emits `session-transfer` `{ id, status }` to every
  window (no channel of its own; `Reported` keeps no transfer, so a
  window taking a session over mid-transfer shows it from the next
  status, and `moveRefusal` refuses a move while one runs). Capabilities:
  `dialog:allow-save` (main), `dialog:allow-open`/`allow-save` (session
  windows). Interface: `src/lib/modem.ts`, `ModemTransfer.svelte` (the
  pane-scoped form: `[data-modem-form=send|receive]`,
  `[data-modem-protocol]`, `[data-modem-choose]`, `[data-modem-picked]`,
  `[data-modem=start|cancel]`, `[data-modem-problem]`); TerminalSession's
  menu has `[data-send-file]` / `[data-receive-file]` (connected serial),
  `[data-transfer-cancel-menu]` while one runs; the bar
  `[data-transfer=waiting|running|done|cancelled|failed]`
  `[data-transfer-direction]` `[data-transfer-blocks]`
  `[data-transfer-retries]`, `[data-transfer-text]`,
  `[data-transfer-cancel]`, `[data-transfer-dismiss]`. Tests:
  `tests/serial_transfer.rs` over `support/modem.rs` (`ModemDevice::spawn
(device, Role, Faults)`: a device written apart from the engine;
  `Faults { damage_block, cancel_after, silent_after, checksum_only,
ignore_crc_requests, overstate_size, damage_start, drop_byte: DropByte {
block, index, times, resend_after } }`; a CRC sender takes a `C` during
block 1 as a NAK, as `sx` does; `VirtualDevice::line()`), the engine's unit
  tests (CRC, names), and `tests/serial_lrzsz.rs` (Unix, `#[ignore]`:
  `sx`/`sb`/`rx`/`rb` of lrzsz through the real driver (the app opens a
  pty; a relay in the test carries its bytes to lrzsz over a socket pair,
  see below); `cargo test -p enodix-core --test serial_lrzsz -- --ignored`,
  passed on Linux in the cloud for #47; the Linux CI job installs lrzsz and
  runs it on every pull request (#75); it also covers a cancel
  from either side, `Stop::Here`/`Stop::There`, the latter the cancel bytes written to the pty (lrzsz
  cannot be made to cancel itself every time: after SIGINT it stalled the
  engine into retries in some runs), files of 1, 127, 128, 129, 1024 and 1025 bytes, YMODEM both ways with an
  empty file, one block, a file of 0x1A bytes only and one ending in them
  (kept exactly: the size is sent), and XMODEM's end-of-file bytes: a
  receive cuts those at the end of the *last block* only (the protocol cannot
  tell them from padding), so ones reaching back over a block boundary stay
  in the earlier block; the CI step checks that 8 tests ran. A line-noise
  fault like #63's needs `serial_transfer.rs`'s faulty device, not lrzsz. The
  app opens the pty's own `/dev/pts/<n>` name, as the port name rule of #90
  refuses a link (the test had gone stale unseen until CI ran it). lrzsz is
  **not** given the other end of a pty pair (`socat`'s): its receiver ends
  with `tcflush(TCIOFLUSH)`, which on a pty throws away the ACK of the last
  EOT if the reader has not taken it yet (a real line drains first with
  `TCSBRK`), so on a loaded machine (about 1 transfer in 25 under heavy load) a file's last
  block ended with the receiver gone, the file complete and the sender
  retrying its EOT until it gave up (#75, a CI failure on an unrelated PR).
  A socket has nothing to flush; the relay thread pair in the test costs no
  turnaround. A delay between the ACK and the EOT does **not** help, and
  engine and file were right in every failure seen). Not verified: a real device's
  boot loader over a USB adapter, Windows' driver for it (the engine is
  the same), the smoke test (no part for it; ZMODEM's offer has one, over
  SSH: see the ZMODEM entry).
- ZMODEM (#135, `session/modem/zmodem.rs`, a child of `modem.rs`).
  `ModemProtocol::Zmodem` beside the others: `start_transfer` takes it on
  serial **and SSH** sessions (other protocols over SSH, and telnet, raw
  TCP and local/system-SSH sessions: `TransferError::Unsupported`); it sends any
  number of files and receives into a folder. `TransferRequest.resume`
  (serde default false), `TransferStatus.skipped` (`name: why`, at most
  100) and `.kept` (part files kept to resume). `Side::ZmodemSend` and
  `Side::ZmodemReceive` in `Transfer`, with the same sans-IO surface.
  Framing: `Decoder::feed(byte) -> Option<Event>` (`Header`,
  `Data { data, end }`, `BadHeader`, `BadData`, `Cancel`): hunts ZPAD
  (parity stripped), hex (`B`, CRC-16) and binary (`A` CRC-16, `C` CRC-32)
  headers; ZSINIT, ZFILE, ZDATA and ZCOMMAND headers put it in data mode
  (after a hex one it skips CR LF), ZCRCG and ZCRCQ stay in it, ZCRCE,
  ZCRCW and any error go back to hunting; `hunt()` drops what is half
  read. Unescaping follows lrzsz's `zdlread` (raw and escaped XON/XOFF
  dropped, ZRUB0/1, `(c & 0x60) == 0x40`); five consecutive CANs anywhere
  are `Cancel`. Memory: a subpacket over `MAX_SUBPACKET` (8 KiB, lrzsz's
  `-8`) is `BadData`, so the decoder holds at most that; nothing is
  allocated from a stated size. Writing: `Escaper` escapes ZDLE, DLE, XON,
  XOFF (and their 0x80 forms), CR after `@`, and every control character
  when the receiver's ZRINIT has ESCCTL; hex headers end CR, LF|0x80, XON
  (not after ZFIN or ZACK), as lrzsz's do.
  Sender: ZRQINIT every 3 s until ZRINIT (start timeout); takes CANFC32
  (CRC-32), ESCCTL and the receiver's buffer (window = min(buffer, 8 KiB),
  at least 64); ZFILE (binary header, ZF0 ZCBIN, info
  `name\0size mtime-octal 100644 0 left bytes-left\0`, ZCRCW); a ZRPOS(p)
  answer starts at p (past the size fails; p > 0 is a resume, counted in
  `file_bytes`, while `bytes` counts only what went); each window is ZDATA
  then 1 KiB ZCRCG subpackets, the last ZCRCW (ZACK awaited) or, at the end
  of the file, ZCRCE then ZEOF; a ZRPOS mid-file rewinds (a retry), except
  one for the start of a window sent on a ZACK (the answer to a stale copy
  of an earlier window: rewinding would keep one copy too many on the line
  for good; the reply timeout covers a window really damaged); a ZRINIT
  while the ZFILE waits is let be (`rz` sends two at its start, and a
  ZFILE sent twice is answered twice; the lrzsz `rz` test caught it, and
  the test device now answers a ZFILE mid-file with ZRPOS as `rz` does); ZSKIP
  skips the file (listed); ZFIN at the end, "OO" on its answer, done anyway
  after 3 unanswered. It never sends `rz\r` (that would type into the
  device).
  Receiver: ZRINIT (CANFDX, CANOVIO, CANFC32, buffer 0) every 3 s until
  ZFILE; ZSINIT gets ZACK; ZFILE's name goes through `checked_name`, which
  refuses rather than cleans as YMODEM's `safe_name` does (empty, `.` and
  `..`, `/` or `\`, `:`, control characters and `<>"|?*`, a leading blank
  or a trailing dot or blank, Windows device names with any extension
  including COM¹-³, Unicode format characters (`invisible`: category Cf,
  such as U+202E that turns text right to left, and U+2028/9), over
  `MAX_NAME` = 236 bytes so that its part file fits 255, not UTF-8): a
  refused name gets ZSKIP and the batch goes on. The size is the first
  decimal number (at most 20 digits; data beyond it fails the transfer),
  the time the octal one after it (0 if none). The file is written to
  `.<name>.<key>.part`, the key `part_key(size, mtime)` = 8 hex digits of
  the CRC-32 of `size mtime-octal` (`.<name>.part` when no size is
  stated), with `create_new` (`.<name>.<key>.N.part` if taken), and, on
  ZEOF at its position, moved to a free
  name claimed with `create_new` (`name (2).ext` and so on) by a rename
  over the empty claim. ZRPOS asks from `written`; ZDATA elsewhere, a
  damaged subpacket or a reply timeout send ZRPOS again (retries); a ZEOF
  not at the position is ignored (lrzsz's rule); ZFIN is answered with ZFIN
  and the "OO" swallowed (1 s); ZCOMMAND fails the transfer ("asked to run
  a command"); ZCHALLENGE and ZFREECNT get ZACK; ZABORT, ZCAN and ZFERR are
  a cancel by the device; at most 10 000 files.
  Resume (receiving), only with `resume` and a stated size: exactly
  `.<name>.<key>.part` (never a `.N.part`, never one of another size or
  time) that `symlink_metadata` says is a regular file no longer than the
  stated size is opened (checked again once open) and ZRPOS asks from its
  length; on a cut the part file stays (`kept`) if it holds anything.
  Otherwise, and always without `resume`, a file cut short is removed, and
  an existing part file is never opened. What it cannot tell: a device
  that states the same name, size and time as the file cut short is taken
  for it (the user ticked the box for this folder).
  Offers: `OfferWatch` (one in the serial loop, one per SSH channel
  `pump`) scans output while no transfer runs for `**` ZDLE `B` and 14 hex
  digits with a right CRC-16, of type ZRQINIT (`sz`:
  `TransferDirection::Receive`) or ZRINIT (`rz`: `Send`), and reports
  `SessionEvent::ZmodemOffer(direction)` after the output; no offer
  within `OFFER_REPEAT` (30 s) of the last, whichever way, nor of a
  refusal (`refused`); `started` clears both. An offer stays open
  (`pending`, the time of the last ZMODEM header from the device) while
  each chunk of output with text in it also holds a header, and for
  `OFFER_LIVE` (15 s) after the last one: text alone (the prompt back) or
  silence closes it. `SessionManager::refuse_zmodem(id)`
  (`Command::RefuseZmodem`) sends the cancel only while it is open, so a
  late Refuse puts no CAN and backspaces into the shell. Closing by
  itself (text, or `deadline` passed: the loops wake for it and call
  `tick`) is told once by `take_closed`, as
  `SessionEvent::ZmodemOfferClosed`, which the shell sends as
  `session-zmodem-offer` with `direction: null`; the window drops the
  bar.
  Bounded (a security review's finding): `Transfer::received` keeps what
  it was given in `unread` and reads it only while its `output` is under
  `OUTPUT_ROOM` (32 KiB), `read_on` going on once that output is written;
  `wants_input` says whether it read all. The sender clears its retries
  only on a ZACK past the furthest acknowledged (`acked`), so ZRPOS(0) and
  ZACK(8192) for ever fail it. Serial: the loop takes the reader's chunks
  during a transfer only when `wants_input` and the writer is idle
  (`Writer` counts its jobs, `written` a `Notify` from the writer thread),
  so the reader stops at flow control's window. SSH: the channel is always
  read (russh stops delivering to, and so sending for, a channel nobody
  reads: gating the read on our own send deadlocked against a flooding
  device), but data goes to the transfer only when `wants_input` and
  `unsent` is empty; the rest is `parked`, and over `PARKED_MOST`
  (256 KiB) the transfer gives up (`Transfer::give_up`); parked data
  reaches the terminal once the transfer ended. A transfer asked for
  while input is still queued (`unsent`, or the serial writer busy) waits
  in `starting` until that is out, and SSH moves `unsent` into `held`, so
  nothing typed before lands in its stream; cancelling it then ends it at
  once. SSH: `ssh::pump` holds the transfer as `serial::run` does:
  channel data goes to it (never `link.output`, so it is not counted in
  the flow), ExtendedData still to the terminal, typed input is held,
  anti-idle text suppressed, its output queued as `Input::free`, its
  deadline through `until`; the loop now `break`s with its `Ended`, so a
  transfer cut by the channel's end is cancelled and reported
  (`transfer_step`).
  Shell: `session-zmodem-offer` `{ id, direction }` to every window,
  `session_zmodem_refuse(id)`. Interface: `protocolsFor(transport)` (all on
  serial, `zmodem` on SSH), `sendsNames`, `refuseZmodem`,
  `followZmodemOffers`; the menu's Send file and Receive file on SSH
  sessions too; `ModemTransfer` takes `protocols` and `initial`, and for a
  ZMODEM receive shows `[data-modem-resume]`; the offer bar
  `[data-zmodem-offer=send|receive]` with `[data-zmodem-accept]` (opens the
  form set for ZMODEM) and `[data-zmodem-refuse]`, not shown while a
  transfer runs or its form is open.
  Tests: the engine's unit tests (CRC-32, lrzsz's ZRINIT bytes, round
  trips with both CRCs and ESCCTL, damage, five CANs, a subpacket too long,
  offers that need the whole header, 2000 random chunks that make no
  offer, hostile names, and 300 rounds of random and damaged frames into
  both sides: no panic, decoder memory bounded, nothing written outside
  the folder); `tests/zmodem_transfer.rs` over the serial virtual device
  and `support/zmodem.rs` (`ZmodemDevice::spawn(TcpStream, ZRole::Send |
  Receive, ZFaults { damage_subpacket, oversize_subpacket,
  garbage_before_data, cancel_after, silent_after, crc16_only, unasked,
  command, resume_at, skip, ask_again_after, buffer })`, written apart
  from the engine; `Console::settle()` reads the line quiet between
  devices, as a cancel's bytes would otherwise reach the next one);
  `tests/zmodem_ssh.rs` (the test SSH server's shell runs
  `sz [<name> [<bytes>]]` and `rz` as that device, relayed over a local
  socket; `ServerQuirks::zmodem_seen`); `tests/serial_lrzsz.rs` adds `sz`
  (with and without `-8`), `rz`, and a resume from a part file against
  lrzsz (the CI step now expects 11 tests). Bounds: the unit test
  `a_device_asking_without_end_cannot_make_the_output_grow`, and a
  flooding device on both transports (`ZRole::Flood(pairs)`, the shell's
  `rzflood <pairs>`; `ZSeen::received`: what the session sent it), which
  must fail the transfer having sent under 256 KiB (without the serial
  gate it sent 7.6 MB). The smoke test's `zmodem` part types `sz` in the
  test SSH server's shell and refuses its offer (one offer only: none
  follows a refusal for 30 s; a native folder dialog cannot be driven). Known limits: not over
  telnet (no binary mode) nor raw TCP (#133: binary-clean, but its
  session runs in the telnet loop, `telnet::run` with `raw`, which holds
  no transfer and watches no offers; `start_transfer` refuses
  `Transport::Raw`, and the interface offers no transfer on it, as
  `protocolsFor("raw")` is empty: a later change could give that loop
  the serial loop's transfer handling); positions are 32-bit (4 GiB); the sender never
  answers ZCRC (asked only with ZMCRC, which it never sets); an offer made
  before a session window took the session over is not shown there.
- Session logging (#20, `src/logging.rs`). `LogFolder::new(root)`:
  `host_folder(&ws, id)` = `<root>/workspaces/<workspace folder name>/<tree
path>/<host file stem>`, `host_log(&ws, id)` → `Option<SessionLog>`
  (`None` when the resolved `logging` is off), `quick_log(name)` =
  `<root>/quick connect/<portable(name)>`, `create_host_folder`.
  `SessionManager::open_logged(target, size, Option<SessionLog>)` (`open`
  = unlogged); the log is kept in the entry, so reconnect/duplicate log
  too, each connection its own file `YYYY-MM-DD_HH-MM-SS[_n].log` (local
  time, chrono), created on `Connected` (or earlier output). `Link`
  tees output to a `Logger` (#155): `Logger::write` only queues the chunk
  (byte-bounded, `SessionLog::with_queue_limit`, default 16 MiB per
  session and `TOTAL_LIMIT` 256 MiB for all logs together, `Writer`
  thread "session log" owns the file and `PlainText`; complete lines
  only, the unfinished last line on close) and never waits for the disk.
  A queue over the limit, or a write error on the thread, →
  `SessionEvent::LogFailed(LogFailure { path, reason })`, once
  (`LogReporter` guards it; queue full says "the disk or share is too slow
  to keep up"); logging stops ("Not logging"), what was queued is
  dropped at once (its memory freed, so a writer stuck on a hung share
  holds at most the chunk it is writing), the session goes on
  (`next_state` panics on it). `Link::close` (async, before `Closed`)
  awaits `Logger::finish`: the thread signals a tokio `oneshot` once
  flushed, `sync_all`ed and closed, waited for at most `FINISH_LIMIT`
  (3 s) with `tokio::time::timeout`, never blocking a runtime worker;
  past it the log is given up ("it was not finished writing when the
  session closed", unless a failure was already reported), its queue
  dropped and the thread left detached to end when its write returns.
  A `Logger` dropped without `finish` (overflow, write error) only
  closes its queue. `move_logs` and reconnect never wait on a logger.
  `[timestamp]`s are taken when the output is read.
  Test seam: `SessionLog::with_sink(|file| Box<dyn Write + Send>)` (a slow
  or failing disk on the log thread), `with_queue_limit`; tests
  `a_hung_disk_does_not_hold_the_session_back_and_ends_the_log`,
  `a_disk_that_never_finishes_writing_does_not_keep_the_session_from_closing`
  (both with a sink gated on a condvar, a hung share) and
  `a_disk_that_keeps_up_gets_every_byte_in_order_and_is_complete_at_close`. Text:
  `PlainText` (public; push → complete lines, finish → the rest) drops
  sequences and applies BS/CR/CSI K,X,P,@,C,D,G within a line (lines
  capped at 4096 columns), trims trailing blanks, LF endings. Shell:
  log root = `app_log_dir()` (local app data `logs`), or
  `<ENODIX_DATA_DIR>/logs`; `logs_open_folder(id)` (tauri-plugin-opener
  `open_path`); `on_log_failure` channel on open/reconnect/duplicate.
  `log_timestamps` (#24, inherited, off): `SessionLog::with_timestamps`
  makes the `Logger` write `[YYYY-MM-DD HH:MM:SS] ` (local time of the write)
  before every line; the file name is unchanged. Tests:
  `tests/log_timestamps.rs` (they set `log_header: false`).
  Header and footer (#150): each file starts with `#` lines, then a blank
  one: `Session log`, `Host: <name> (id <id>)` (workspace hosts only:
  `SessionLog` carries name and id from `host_log`; quick connections have
  none), `Address` (`host:port`, a serial port with its baud rate, a local
  shell's program), `Protocol`, `Jump hosts` (`name (user@host:port)`
  joined with ` > `, if any), `Device user` (SSH only: telnet and serial
  log in in the terminal), `Operating system user`, `Computer`, `App` and
  `Started` (local time with its offset, or UTC with `Z`). Never a
  secret: `LogDetails::of` reads the target's names, addresses and user
  names, never `SshAuth`. Names are put on one line (`one_line`) so a
  host name cannot fake device output. It ends with a blank line, `Ended`
  and `Reason` (`reason_text`: `closed by the user (or when the app quit)`, `the shell ended`, `closed by the
  device (exit status n)`, `lost (...)` for `ConnectionLost` and
  `PortLost`, `failed (<error kind>, no message: it can hold a path)`). A reconnect or duplicate is a new file, so
  has its own. Both come through the queue and thread of the output: the
  header is the first thing `Writer::run` writes (looked up there, so the
  machine lookup never blocks a runtime worker); the footer is queued by
  `Logger::finish(reason)` as a `raw` `Message` behind the output (the
  thread writes the unfinished last line first, then it), outside the
  byte limits, and so is in the file before the oneshot that ends the
  bounded 3 s wait. Known limit: if that wait times out (a hung disk)
  or the log already gave up (queue full, write error) there is no
  footer, as the end of the output is lost then too. Settings, inherited:
  `log_header` (on unless set; turns off header and footer together) and
  `log_time_zone` (`LogTimeZone`: `local`, `offset`, `utc`; used with
  `log_timestamps`: `local` is today's `[YYYY-MM-DD HH:MM:SS] `, so
  default output is unchanged; `offset` adds ` +02:00`, `utc` is
  `...SSZ`; the header and footer always carry their zone, in `utc` as
  UTC). Both are in `HOST_KEY_ORDER`/`FOLDER_KEY_ORDER` after
  `log_timestamps`, the inventory export and the Settings panel. The
  operating system user and computer name are from portable code
  (`this_machine`, once: `USERNAME`/`USER`/`LOGNAME`, then
  `COMPUTERNAME`/`HOSTNAME`, `/proc/sys/kernel/hostname`,
  `/etc/hostname`, else `unknown`);
  `SessionLog::with_machine` fixes them in tests. The core does not know
  the app's name (`productName` is the shell's): the shell passes name and
  version with `LogFolder::with_app` (from `product_name` and
  `package_info().version`); without it the header says `core
  <enodix-core crate version>`. Tests in `tests/session_logging.rs`
  (header, footer reasons, jump hosts and reconnect, the setting and its
  inheritance, zones, defaults); other tests read a log through `support::log_body` (header and footer off) or set `log_header: false`. A host renamed while a session is open keeps the id it started with in that file's header. Not tested: the header of a serial
  session (no port) and of a local shell (not logged). The Settings panel
  rows are not in the smoke test.
  Interface: `[data-open-logs]` in HostDetails, `[data-setting-note=
logging]` (secrets warning) in SettingsPanel, `[data-log-failed]` bar in
  TerminalSession. Known limits: closing a session waits up to 3 s for the
  log thread to finish its queue (a hung disk delays `Closed` that long,
  then the log is reported unfinished; a slow but working share with
  much queued loses the end of the log the same way); on app exit, output queued but
  not yet written is lost (before #155 every complete line was on disk
  as it came);
  nothing checks the log root is outside the workspace; the smoke does
  not click "Open log folder" (it would open Explorer). Tests:
  `tests/session_logging.rs` (temp folders only).
  A host renamed or moved while a session to it is open (#99): the
  session carries on in the new place. `SessionLog` shares its folder
  between clones (`folder()` returns a `PathBuf` now), so
  `SessionManager::move_logs(from, to)` (called by `history::carry`
  before it moves the files) points every entry logging to `from`,
  closed ones and a connection still connecting included, at `to`; the
  open log file is renamed while open (Rust opens files with
  `FILE_SHARE_DELETE` on Windows) and the `Logger` writes on into it,
  naming it by the session's folder now in a failure. The next
  connection logs to `to`. When the new place holds an earlier host's
  logs nothing moves and the sessions keep the old folder. Tested in
  `tests/host_moves.rs` on Windows (and the Linux checks).
- Rotation, retention and the raw log (#152, `logging.rs`, `logging/retention.rs`,
  `LogNameTemplate::can_have_produced` in `logging/template.rs`; tests
  `tests/log_rotation.rs`, smoke "the host editor sets the session log's
  rotation..."). Settings, inherited, in `HOST_KEY_ORDER`/`FOLDER_KEY_ORDER`
  after `log_header`, the inventory export and the Settings panel:
  `log_rotate_daily` (on), `log_max_size` (MiB, 100, 0 = never),
  `log_keep_days` (0 = off), `log_raw` (off); `SessionLog::with_daily_rotation`,
  `with_max_size(Option<bytes>)`, `with_keep_days`, `with_raw` (and getters).
  The `Writer` thread decides: `rotation_due(message.at)` (the day of the
  time the output was read, in the log's zone, later than the file's, or the
  text file at the size with more than its header in it, or the raw file at
  it), checked before each output message, so a file is only started when
  there is output for it and a line is never cut (`PlainText` carries the
  unfinished line over). `rotate` opens the next part first (`open_part`),
  writes the old file's footer (`Reason: <why>; the log goes on in <name>`),
  closes it, writes the new header (`# Part: n (continues <name>)`) and
  cleans up. Part 1 is the template's name; part n is the template rendered
  at the new file's start time plus `_partNNN` before `.log`
  (`part_name`; a taken name still gets `_2`..). The raw file is
  `<name>.raw` (`raw_name`), created with the text file (both or neither),
  written with the bytes of every output message before the text, through
  the same `with_sink`, rotated and failing ("Not logging") with it; it has
  no header or footer. A failure to open the next part is reported like any
  write failure. `Logger::write` now stamps every message with its read time
  (`Message.at`, `stamped`). Clock: `SessionLog::with_clock` (file names,
  day change, the header's times, stamps, retention's "now"); tests move it,
  nothing sleeps. Retention (`retention::clean_up`, on the log thread at
  start and after each rotation, so never blocking a runtime worker):
  files directly in the log folder, regular files only (no folder, no link),
  whose name `can_have_produced` (the template or the default template, a
  `_partNNN` and/or `_N` after it, `.log` or `.raw`; literals of only
  separators optional because `finish` trims them; the matcher gives up as
  "no" after 50k steps), modified before `now - N days`, never the files
  being written, by this log or any live one (the process-wide `LIVE`
  registry of `Weak<Shared>` with each log's shared folder, `live_names`: a
  second session to the same host never has its open file deleted), and the
  age is read with `fs::metadata` at that moment. The raw file gets the
  device's own bytes: `Logger::write(decoded, Some(received))` carries them
  (`Message.received`, counted in the queue's limits) when the session's
  encoding is not UTF-8. Known limits: midnight is local (or the zone of
  `log_time_zone: utc`), an idle session starts the new file with its first
  output after midnight, not at midnight; a template of only `{host}` makes
  any `x.log` deletable; files named by an earlier template are only found
  if they fit the current or the default one; size is checked per file, so
  one file may overshoot by a message.
- Log folder, file names and workspace folders (#151, `src/logging/`:
  `template.rs`, `root.rs`, `migrate.rs`; tests `tests/log_names.rs`,
  `tests/preferences.rs`, vitest `LogSettings.test.ts`,
  `LogTicketQuestion.test.ts`; smoke "the log file name template was set").
  - Folder: `Preferences.log_folder` (per computer, a full path, empty =
    the shell's app log folder) and `log_file_name` (empty = default).
    `logging::choose_root(default, preference, Option<&Workspace>,
    &Approvals) -> LogRoot { folder, source: Default|Preference|Workspace,
    problem, suggestion }`: the user's folder (absolute only) wins; else the
    workspace's `log_folder` from `_workspace.yaml` only if approved
    (`Approvals::log_folder_approved(LogFolderKey { workspace id, path })`,
    `approve_suggestion(ws, shown, approvals)` refuses a path other than
    the one shown, a relative one, one on a network share or a device path
    or naming a Windows device (`network_problem`, from the text, via
    `session::is_network_path` / `device_name`; the user's own folder may
    be on a share) or a workspace with no id); else the
    default. Never a silent write to a workspace-chosen path. The shell's
    `Shell::log_folder(Option<&Workspace>)` builds the `LogFolder` for each
    open (`LogFolder::with_root` + `with_name_template`; no workspace lock
    taken, so it may run under `shell.workspace()`); `Shell.log_preferences`
    follows `adopt_preferences`. Commands `log_settings`,
    `log_folder_approve(path)`, `log_file_name_preview(template)`,
    `log_ticket_needed(target)`; `preferences_save` refuses a template that
    does not parse. A changed preference applies to the next session.
  - Names: `LogNameTemplate::parse(text)` (empty = `{date}_{time}`;
    fields host, address (no port; a serial port; the program), protocol,
    user, ticket, date, time, year, month, day, hour, minute, second, all
    local start time; a `/ \ : * ? " < > |` or control character in the
    literal text, an unknown field or an unbalanced brace is an error with
    words). `render(&NameValues)` is the only way a name is made: each
    value goes through `part` (forbidden and control characters, bidi and
    zero width characters -> `_`, 64 chars), the assembled stem is trimmed
    of `. _-` and spaces at both ends (an empty `{ticket}` leaves `r1`, not
    `_r1`), cut at 120, given a leading `_` if `stem.log` is a Windows
    device, and falls back to the default if empty: always one plain name,
    never a path or a hidden file (test `nothing_a_host_or_a_person_types_
    can_leave_the_folder_or_name_a_device`). A taken name gets `_2`, `_3`
    before `.log` (`create_new`, as before).
  - Ticket: `SessionLog::with_ticket(Option<&str>)`; `uses_ticket()`.
    Asked by the interface, not the core: `TerminalSession` calls
    `log_ticket_needed(target)` before `session_open` for a target
    (host, telnet, serial, system ssh, quick) and shows
    `LogTicketQuestion` (`[data-log-ticket]`, `-input`, `-open`, `-skip`;
    pane-scoped, Escape = no ticket, a pane closed meanwhile opens
    nothing); the answer is `session_open`'s `ticket`. `reconnect_host`
    keeps the old log's ticket; `duplicate` clones the log. Sessions with
    no person to ask (none write session logs: jobs, backups on login and
    file connections are not logged) would get an empty ticket, and the name
    is tidied. A local shell is not logged and never asks.
  - Workspace folders: `LogFolder::workspace_folder(ws)` = `workspaces/
    <portable(folder name)>-<short_id(id)>` (UUID: first 8 chars; ids up to
    12 chars as they are; longer: 8 hex of SHA-256); a workspace with no
    id (tests) keeps the name alone. `history::carry` still moves a renamed
    host's logs (it goes through `folder_of`).
  - Migration: `LogFolder::migrate_workspace_logs(ws, other_roots) ->
    Migrated`, run by `Shell::open` after `prepare_workspace` for the
    folder in use and the app's own: `Nothing`, `Moved`, `Shared` (another
    known workspace has a folder of the same name: left alone, said on
    stderr, the user moves it), `Left { files }` (a file's place was taken:
    nothing is overwritten). Idempotent. Runs after the open on a blocking
    task (a dead share must not stall it; a session started meanwhile writes
    to the new folder and the move merges into it). Known limits: the first
    workspace with that name to open takes the tree when the others are not
    in the known-workspaces list yet, and once a same-named workspace is
    forgotten (left the list) the next one opened takes the old tree; a
    clone opened later gets none of it. Names are cut by bytes (a field 100,
    the stem 200), so a CJK or emoji host name still fits ext4's 255. Every
    Unicode Cf/Zl/Zp character becomes `_` in a name (`is_format_character`,
    a written-out list), and a suggested folder holding one, or a control
    character, has a `problem` listing the code points and cannot be
    approved.
  - System ssh: see "The system ssh tab's log" (#129 part 2) below.
- Handing a session to another consumer (#82, `src/session/relay.rs`):
  `Relay::start(events, consumer)` owns a session's `SessionEvents` and
  delivers them to one `Consumer` (`deliver(event) -> Result<(),
  ConsumerGone>`, `gone(self: Box<Self>)`) at a time. `release(key)` stops
  delivery to that consumer (nothing more reaches it once it returns) and
  returns the output delivered in all (bytes): the end of its share.
  `attach(consumer)` → `Attached { key, offset }` (refused with
  `HandoverError::Shown` while another is attached; events that came in
  between wait for it, in order). Acknowledge with `acknowledge(key,
  bytes)`: a released consumer's unacknowledged output counts as
  acknowledged, and its late acknowledgements are ignored. A failing
  `deliver` lets go of the consumer the same way (the event waits for the
  next one; the session stays open). `deliver` runs with the relay
  locked: it must not block or call back into the relay. Dropping every
  `Relay` handle drops the events at once, attached or not, which closes
  the session as dropping `SessionEvents` does (at once, paused or not,
  since #118). The relay learns that a consumer died only from a failed
  `deliver`, and a Tauri `Channel::send` into a crashed or closed WebView2
  page still returns `Ok` (seen in the #82 prototype), so the shell
  notices a dead session window's page itself (#89: WebView2's
  `ProcessFailed`, WebKitGTK's `web-process-terminated`; `window.md`) and
  lets go of its sessions (`layout::take_over_dead_window`). A hung one
  (#120) is found by the shell's own questions (`layout::PageAnswers`)
  and its sessions taken the same way once the user asks; the engine
  ending as a whole ends the app (`window.md`). What
  remains: a dead main window's page is not noticed (its sessions stay
  held by it until the app is closed), and on Linux the watch is built
  and compiled but not yet run on a desktop (#58). Consumer
  keys come from one process-wide count, so no two relays give out the
  same key (a reconnected session's new relay ignores the old relay's).
  Tests: `tests/session_handover.rs` (SSH flood, telnet flood, serial,
  logging in one file, host-key question while held, a reconnect's new
  relay and the old key). The app prototype is on the branch
  `prototype/82-session-handover`, its findings on #82.
- Every session of the app goes through a relay (#83,
  `src/session/relays.rs`). `SessionRelays` keeps each session's `Relay`
  and the `WindowId` it is shown in (`shown_in(session)`).
  `start(session, window, events, consumer)` → the consumer key; it
  replaces the session's relay (a reconnect's new events get a new
  relay). `acknowledge(session, key, bytes)` passes on to
  `Relay::acknowledge` (a wrong or stale key, or an unknown session, is
  ignored, never an error). `forget(session)` drops the relay, which
  closes the session. A consumer found gone on delivery has its relay
  dropped (only if it is still the session's: relays are numbered),
  closing the session as dropping `SessionEvents` did before: the main
  window's sessions go with its page. A session window's found gone
  leaves its session open and held by nobody, for the main window (#84).
  Moving (#84): `release(session, key)` (→ the end of its share),
  `attach(session, window, consumer)` (→ `Attached`; the window it is
  shown in changes; refused while held, `HandoverError::NoSuchSession`
  without a relay), `let_go(session)` (whoever holds it, for a window
  that died holding it; `Relay::let_go`), `reported(session)` (since #86,
  replacing `state`: `Reported`, the last state, algorithms, log failure
  and backup outcome delivered to any consumer of the current relay,
  `Relay::reported`: where a session taken over stands before the events
  that waited), `live(session)` (#88: a relay whose last reported state
  is not closed, nothing reported counting as opening; what the closing
  questions count). Tests:
  `tests/session_relays.rs` (wrong and stale keys ignored and right ones
  make room, gone closes the session, reconnect, forget; release and
  attach in another window, a wrong key refused, a dead window let go
  of, a session window found gone leaving its session open, the last
  state kept, live while opening and connected; #89: a dead window's
  flooding session handed to main and flowing again, the main window or
  one gone refused). The app's record of each session is
  `session::SessionRecord` (`terminal.md`, paste safety; tests
  `tests/session_record.rs`).
  Shell: a managed `SessionRelays`; `Channels` (the window's channels)
  is the `Consumer` (each event to its channel, a backup outcome also
  emits `config-saved`; a failed send is `ConsumerGone`).
  `session_open`, `session_duplicate` and `session_reconnect` start the
  relay and return the key (`Opened.consumer`, `session_reconnect`'s
  result); `session_acknowledge { id, consumer, bytes }`;
  `session_discard` forgets the relay. `SessionManager::acknowledge` is
  no longer used by the shell. Interface: `session.ts`' `channels()`
  holds the id and key from `ready(id, consumer)` and acknowledges with
  both. The smoke test covers output, prompts, host keys, reconnect and
  backups through the relays.
- The russh `Client` handler (`ssh.rs`) has a second job for file
  connections only (`Client.followed`, `None` for terminal sessions and
  jump hosts): it tells why the device's connection ended (`Followed.ended`,
  #101) and notes each channel the device ends in order (`exit_status`,
  `channel_eof`, `channel_close` into `Followed.channels_ended`, #108).
  Who uses them and why is in `files.md`.
- Edge testing (#118): `tests/edge_ssh.rs`, `edge_telnet.rs`,
  `edge_serial.rs`, `edge_jump_hosts.rs`, `session_resources.rs` (memory
  and leaks, a file of its own). What was tried and holds: floods read
  fast (32 MiB; 512 MiB `--ignored`), slowly and not at all (memory grew
  3 MiB through a 64 MiB flood), closed mid-flood; a link that stalls with
  no FIN (`support::proxy::LinkProxy`) or is cut mid-command, at each hop
  of a two-hop chain too, during the device's login and during a session
  (lost within about three connect timeouts: 1.5 s at 500 ms, 3 s at 1 s); a device
  closing or going silent at each stage (before the banner, after its
  version line, at login, channel open, shell request, mid-output); a
  device ending its shell with output in flight (all of it arrives
  first); sleep and wake (the device timing the session out while
  nothing crossed: `ConnectionLost`, then reconnect); twenty sessions
  flooding at once; fifty opened and closed in a row (tasks, handles,
  device connections and log files all back where they were); rekeying
  every 64 KiB and 500 ms (dozens of key exchanges, output whole); 12
  keepalive rounds on an idle session (a 400 ms `keepalive` setting over
  5 s, with the normal connect timeout so the login cannot miss it under
  load, #74); a 57 KiB login banner full of
  control sequences; a megabyte before the shell is confirmed; text that
  is not UTF-8 and characters split across reads (delivered byte for
  byte; the log keeps them whole); a console a byte at a time; a login
  answered after seconds; a three-question keyboard-interactive login;
  megabyte pastes (through `plan_paste`, line by line) into slow telnet
  and serial devices, 100 KiB into an SSH device echoing a byte per
  message (1 MiB `--ignored`); closing while a paste waits.
  Faults found and fixed: dropping a paused session's events (a window
  whose page died while its output was held) left the session, its task
  and its connection open for ever: `Link::command` now also ends when the
  events' reader is gone. A device hanging up during the login was
  reported as "authentication failed" (russh answers a closed connection
  as a refusal listing no methods; a real refusal lists them, and a
  device refusing then hanging up is still "authentication failed"):
  `authenticate` and `connect_and_log_in` check the connection and say
  "the device closed the connection during the login" (or "the
  connection broke during the login (...)" from the reason russh gave:
  `Client.ended`); the channel open on a closed connection says it closed
  before starting a shell. A jump host whose connection ended while the
  session logged in to the device is named (`lost_jump_host`:
  `OpenError::JumpHost`). Telnet: answers to the device's requests are
  counted (`PendingReplies`) and reading waits while 64 KiB of them are
  unsent (a device negotiating without end and never reading made them
  pile up: 177 MB in 2 s); an option the session does not take is
  refused at most 3 times (`MAX_REFUSALS`; a device asking again after
  each refusal kept both answering, 17 000 times a second). Logs:
  `PlainText` keeps at most 256 parameter characters of a control
  sequence (an endless `ESC [ 1;1;…` grew without bound).
  Known limits, left as they are (the first three were taken up by #133,
  below): telnet had no keepalives; while an SSH
  session's output is paused a dead link is not noticed until reading
  resumes (still so); a jump host going silent during
  the device's login read as the device timing out; a login banner over russh's 256 KiB packet limit
  fails the login ("the connection broke during the login (Bad packet
  size ...)"; still so), and the banner was never shown (shown since
  #134, below);
  a device sending output without end before confirming the shell was
  only bounded by the connect timeout (`early_output`; since #98, at most
  `MAX_OUTPUT_BEFORE_SHELL`, 8 MiB, is kept: past it `shell_on` refuses
  the session with `OpenError::Protocol` "the device printed more than
  8 MiB before confirming the shell"; second channels too. The input
  queues are bounded too, below: "The input queue". Test:
  `edge_ssh.rs`
  `a_server_that_prints_without_end_before_confirming_the_shell_is_refused`,
  whose server, `print_before_shell_without_end`, sends through its
  handle so each piece waits for the window and the confirmation never
  comes: `session.data` before `channel_success`, as
  `output_before_shell` does, lets the confirmation pass the queued
  data); combining and
  wide characters count one column each in the log's line editing.
- The SSH login banner (#134). What a device sends before the login
  (RFC 4252 `SSH_MSG_USERAUTH_BANNER`: `banner login` on IOS,
  `/etc/issue.net` on Linux) reaches russh's client `Handler::auth_banner`
  as a `&str` (decoded as UTF-8 by russh: a banner that is not UTF-8
  fails the login, untested). `OpenOptions.login_banner` (default off)
  makes it the session's output: the shell sets it for every terminal
  (`quick_options`, `host_options`); jobs, config backups, back up on
  login (second channel or second connection: `OpenOptions::default`),
  second channels, file connections (`Prompter.banners` `None` in
  `connection.rs`) and tunnels (`open_jump_chain_unattended`) leave it
  off, so a banner never reaches a job's output, a kept run or a config
  backup. How: `ssh::run` gives its `Prompter` and `HostKeyAsker` one
  channel (`Link::askers_into`) and, with the option, `Prompter.banners`
  (`ssh::Banners`) a sender into the same channel; each hop's `Client`
  handler gets a `HopBanners` (its jump host's name, or `None` for the
  device) and sends the banner there as `SessionEvent::Output`. The run
  loop (biased `select!`, as `FileConnection::open`) passes them on in
  order with `Link::opening`: output through `Link::output` (counted by
  flow control, logged, acknowledged like any output), questions as they
  are; what is left is drained before `Algorithms`/`Connected` or the
  failure. Why output and not an event of its own: the log, flow control,
  the relays, the shell's channels, session windows' snapshots and the
  terminal all handle output already; a new event would need each of
  them (and the job engine's exhaustive matches) to learn it. Russh calls
  the handler before it answers the login request the banner came with,
  so the banner is in the channel before any question that follows.
  Shown text (`HopBanners::show`): empty banners are dropped; each bare
  `\n` becomes `\r\n`, a last line without an end gets `\r\n`; control
  sequences go through untouched (the hop's host key was accepted before
  the banner could come: the key exchange is first; it is still device
  output, and the terminal drops what xterm answers to it while
  connecting, as input then is dropped). A jump host's banner is preceded
  by a dim line `\x1b[2m--- login banner of the jump host <name> ---
  \x1b[0m` (`<name>` = `JumpHost.name`, the host id), and the device's,
  when a jump host's was shown first, by `--- login banner of the device
  ---`, in connect order. Each connection shows them (a reconnect or a
  duplicate again: the device sends them again). A login that fails after
  the banner shows it before the failure; the log file is then created
  for that connection (it holds the banner). The `SshAuth::Prompt` login
  with a username now asks for the password after the `none` request
  (inside `authenticate`), so the banner comes first (russh sends the
  `ssh-userauth` service request only with the first login request, and
  devices send the banner then); with no username (a jump host or host
  without a usable profile), "Username: "/"Password: " are still asked
  together first, since the username cannot change after the first
  request (OpenSSH disconnects): the banner then comes after the answers.
  Keyboard-interactive questions always come after `none`, so after it.
  A device's host-key question comes before its banner (the key exchange
  is first), but after the jump hosts' banners. The interface: see
  `terminal.md`. Tests: `tests/login_banner.rs` (first output with its
  line ends made right, left out without the option, before a password
  and a keyboard-interactive question, on a failed login, again on
  reconnect and duplicate, none on a second channel, in the log, a jump
  host's named and in connect order, before its question and the device's
  host key, after the answers when the username is asked), `jobs.rs`
  `login_banners_are_not_in_a_jobs_output`, `config_backup.rs`
  `a_login_banner_is_not_in_the_backup`, `login_backup.rs`
  `the_terminal_shows_the_login_banner_and_the_backup_does_not_keep_it`
  (second channel and second connection), `file_connection.rs`
  `a_login_banner_reaches_no_one_and_does_not_stop_the_login`. The #118
  tests in `edge_ssh.rs` (57 KiB banner, megabyte banner) open without the
  option and are unchanged. Smoke: `agentAndKeyboardInteractive` quick-
  connects to the example server's `--banner` 22727. On real devices
  (2026-11-21, lab check `lab_login_banner`, `testing.md`): IOS-XE 17.03
  (CSR 1000v) sends `banner login` as the SSH authentication banner (with
  `\r\n` line ends and a leading blank line) and shows `banner motd` in the
  shell before the first prompt, so the motd reaches jobs as ordinary
  output (a motd line ending in `CHG#` or `<...net>` did not disturb the
  first-prompt rule); cEOS 4.36 writes `banner login` to `/etc/issue`
  (sshd's `Banner`), sent as the SSH authentication banner too, and on
  telnet prints it before `Username: ` with `\r\0\r\n` line ends. Both
  shown with the option, neither without; IOS and EOS keep the text in
  `show running-config` (`banner login ^C ... ^C`, `banner login ... EOF`),
  so a config backup holds it once, as configuration. Not verified: a
  banner that is not UTF-8, several banners from one hop, telnet to IOS
  (the lab's csr1 has no telnet reachable).

- Links that go silent (#133). Time to notice a dead link, T being the
  connect timeout (default 15 s):

  | Transport, case | Windows | Linux |
  | --- | --- | --- |
  | SSH, each hop (keepalive every T, 2 unanswered) | 3T (3.0 s at 1 s) | 3T |
  | Telnet, device answering timing marks | 3T (3.0 s at 1 s) | 3T |
  | Telnet, device never answering / never negotiating: TCP keepalive (T idle, then T apart, 2 probes) | 3T (Windows 10 1703+; else 11T) | 3T (whole seconds, at least 1 s) |
  | the same, with typed input unacknowledged | the system's retransmissions (5 by default; not measured) | 3T (`TCP_USER_TIMEOUT`) |
  | Any session whose output is paused | once reading resumes, then as above | same |
  | Jump host silent while the next hop logs in | T + up to T (ping) | same |

  Telnet (`telnet.rs`): after T of silence from the device while reading
  may go on, `Probes::quiet` asks for a timing mark (`IAC DO TIMING-MARK`,
  RFC 860; `WILL` or `WONT TIMING-MARK` back is an answer, `Received.marks`,
  never refused nor shown). A device that has answered once and then sends
  nothing for `PROBES_UNANSWERED` (2) more probes is `ConnectionLost`, as
  SSH. One that never answered is asked `PROBES_BEFORE_ANSWER` (3) times,
  then left alone: never taken for dead. One that never sent a
  negotiation or subnegotiation (`Telnet.speaks_telnet`: a console
  server's raw port) is never probed, as the bytes would reach the console.
  While reading waits (flow control, or 64 KiB of answers unsent:
  `Flow::has_room`, `PendingReplies::has_room`) silence does not count:
  the answer would wait behind the held output. Why a probe and not TCP
  keepalive alone: a TCP keepalive is answered by the far end's TCP, so it
  only notices a link that drops packets, and the link proxy of the tests
  (like a NAT box or a TCP proxy in the path) keeps acknowledging: it
  cannot be tested here, and does not help through such boxes. The probe
  is answered by the device's telnet server itself, end to end, and the
  proxy can play it. TCP keepalive is still set (`tcp::keep_alive`,
  `socket2` with `all`), for the devices the probe leaves alone: time and
  interval T, 2 probes where the system lets a socket set the count
  (Linux; Windows 10 1703+, `TCP_KEEPCNT`; else Windows' fixed 10), and on
  Linux `TCP_USER_TIMEOUT` 3T for sent data never acknowledged. A healthy
  quiet session costs 3 bytes each way per T (as an SSH keepalive). On the
  lab (the suite's telnet check, `lab_telnet`): a session to cEOS
  4.36.0.1F left quiet through four probes showed nothing and went on
  working; whether cEOS answered the probe or ignored it cannot be seen
  through the public API. Not
  verified: a real device's answer (IOS and BSD telnetd answer `WILL
  TIMING-MARK`; SR Linux and console servers not tried), and TCP
  keepalive actually ending a connection (needs a link that drops
  packets: a packet filter on the lab).
  Tests: `edge_telnet.rs`
  `a_telnet_link_that_goes_silent_ends_the_session_as_lost_in_bounded_time`
  (three probes answered on a healthy quiet link and nothing shown, then
  lost 3 s after the stall), `a_telnet_device_that_never_answers_a_timing_mark_is_not_taken_for_dead`,
  `a_device_that_never_negotiates_is_never_probed`,
  `a_telnet_session_held_back_for_several_timeouts_is_not_taken_for_dead`;
  `session::tcp::tests` (the core's one unit test: the options read back
  from the socket, on Windows with `getsockopt`).

  A paused SSH session (not done, pinned by
  `a_link_that_goes_silent_while_output_is_paused_is_noticed_once_reading_resumes`).
  Why keepalives stop, in russh 0.65.1 and still in 0.65.4: the connection's loop
  (`client::Session::run`) decodes a `CHANNEL_DATA` packet and, inside the
  same `select!` arm, `chan.send(ChannelMsg::Data).await`s on the
  channel's bounded queue (`channel_buffer_size`, 100 messages,
  `client/encrypted.rs`). Once the session stops reading the channel
  (flow control) the queue fills and that await holds the whole loop: the
  keepalive timer, outgoing messages and the socket are not polled, so no
  keepalive leaves and none is counted. It is russh's loop that waits, not
  ours: the session's own loop keeps taking commands. Why taking the
  packets anyway (into a buffer of ours) would not do: russh sends the
  window adjust as it decodes (`adjust_window_size` against
  `config.window_size`, whenever the window is below half), not as the
  session consumes, so a device flooding would keep sending and the buffer
  would grow without bound, against the rule that memory stays bounded.
  The `Handler::adjust_window` hook cannot stop it either: the client
  stores its result in `target_window_size` but adjusts to
  `config.window_size` regardless. And even with the loop free, a
  keepalive's answer comes behind the output the device sent first, which
  would have to be read (and held) to see it. What it would take: russh
  letting the application own the channel window (adjust only as output
  is acknowledged), so that the queue never fills and the device is held
  by the SSH window instead; a change to russh (pinned), or our own
  channel handling. TCP keepalive on the SSH socket would not help while
  paused either: russh is not reading the socket to see it fail. So a
  paused SSH session (and a paused telnet one) notices a dead link about
  3T after reading resumes.

  A jump host silent during the opening (`ssh.rs` `blame_jump_hosts`):
  when the wait for a hop (or the shell start) times out, the jump hosts
  before it are pinged in connect order (`Handle::send_ping`, each within
  its own connect timeout; a ping crosses the hops before it, which
  answered) and the first that does not answer is named:
  `OpenError::JumpHost { name, error: Connect("it stopped answering while
  the session was being opened (no answer within N s)") }`; a hop whose
  connection ended is named first, as before (#118). Every jump host
  answering leaves the device's `TimedOut`. Also used in
  `connect_jumps` (a jump host silent while the next one logs in, the
  tunnels' chain too) and for file connections. Tests:
  `edge_jump_hosts.rs`
  `a_hop_going_silent_or_dropping_during_the_login_to_the_device_fails_the_session`
  (core and site named, the router `TimedOut`),
  `a_jump_host_going_silent_while_the_next_one_logs_in_is_named`.

- Security review (2026-11-22): `KnownHosts::remember` refuses a host
  name the file would read as other hosts (a comma, whitespace, a control
  character, `*`, `?`, `!`, a leading `#`, `@` or `|`): trusting a key for
  `core1,x` would have trusted it for `core1`. Test in `host_keys.rs`.

- Legacy hosts through the system ssh (#27): the project does not fork
  `russh` or add MD5, RC4, Blowfish or SSH-1. `session/system_ssh.rs`
  (`system_ssh_target`, `SystemSshHost`, `SYSTEM_SSH_WARNING`) builds the
  `LocalTarget` that runs the system's OpenSSH client with the outdated
  algorithms allowed (`-o KexAlgorithms=+...` and so on, `-p`, `-l`, then
  `-- host`), on the local transport of #22 (`local.rs`). It is not an SSH
  session of enodix: no workspace credentials (the host key has been
  checked against the app's since #129, and it is logged like any session since #129 part 2: both
  below). OpenSSH refuses a whole `-o` option and exits
  before connecting when it names one algorithm it no longer knows
  (Blowfish, CAST, RC4, DSA in 10.x; it has no SSH-1), so the options are
  built from what the client reports: `ask_client_algorithms` runs
  `ssh -Q cipher|mac|kex|key` on a blocking thread (10 s limit, no console
  window) into a `ClientAlgorithms` (text per query, `None` if it could not
  be asked), `legacy_options` keeps from each wanted list what
  `filter_known_algorithms` finds in the client's lines and leaves an option
  out when nothing remains, and `system_ssh_target` takes the answers as a
  parameter (so the filter is tested without a client). Not asked: no legacy
  option at all. `HostKeyAlgorithms` and `PubkeyAcceptedKeyTypes` both use
  `-Q key` (the latter is the option name every version takes; 8.5 and later
  alias it to `PubkeyAcceptedAlgorithms`, older ones lack that). The
  negotiation card names the fallback when the device offers only
  unsupported algorithms.
  Tests: `system_ssh.rs` (the filter against the `-Q` text of an old client
  (written from the 7.4 lists, not captured) and of 9.5 and 10.6 (captured),
  an empty option, an unaskable client; where an `ssh` is on the `PATH`, and on
  Windows also `System32\OpenSSH\ssh.exe`, the real client reads the core's
  arguments with `-G` and must exit 0, which connects to nothing and uses no
  agent; on Unix a stand-in script prints its arguments), `system_ssh_host.rs` (`Profiles::system_ssh_host`: address, port
  and the profile's username only, never a secret; a host behind a jump
  host was refused until #129 part 3, which gives it its jump hosts; the
  record carries the warning).
  From the interface: `ConnectTarget::SystemSsh { id }` (`src-tauri/src/lib.rs`,
  `session_open`) opens it as a local-transport session (logged as the host says) whose
  `SessionRecord::insecure` is `SYSTEM_SSH_WARNING`; the header shows an
  **Insecure** marker (`[data-insecure]`) and the negotiation card's
  **Open with the system ssh (insecure)** button (`[data-system-ssh]`,
  shown when the device offers only unsupported algorithms, in the main
  window only until #129 part 3: `TerminalSession`'s `onsystemssh`, wired by `App.svelte`
  `systemSsh`) replaces the tab with it. Not done: a way in from the tree
  or the details sheet (the card is the one entry); session windows since
  #129 part 3 (below).
  The shell's test `the_system_ssh_tab_opens_and_runs_the_systems_client`
  (`src-tauri/src/tests/sessions.rs`, #70) opens it through
  `session_open`; 0.8.0's deadlock there (a helper locking the workspace
  under its guard) is also caught by the shell's lock check
  (`testing.md`).
  Smoke: `screensOf080` (the example server's `--unsupported-device`
  stand-in: the card, the button, the tab in place of the failed one with
  **Insecure**; the client never logs in to the stand-in, so a login
  through the system ssh is not checked). Its first run found that 0.8.0's
  `SystemSsh` arm called `local_start` (which locks the workspace) while
  holding the workspace's guard: the same `std::sync::Mutex` locked twice,
  so the tab stayed Connecting for ever and every later use of the
  workspace hung. `local_start` now runs before the lock is taken.
- The system ssh tab's host key (#129 part 1; logging is part 2 below, jump
  hosts and session windows are part 3, after it). `system_ssh_target`
  returns a `SystemSshTarget` (program, host, environment, the client's
  `ClientAlgorithms`) opened as `SessionTarget::SystemSsh` (transport
  `Local`, so layouts, multi-send and jobs treat it as before);
  `system_ssh::run(target, known_hosts, link)` settles the key in a new
  private folder, then runs `local::run` with
  `SystemSshTarget::command(folder)`. `SystemSshHost` gained
  `identity_file` (`Profiles::system_ssh_host`: the profile's
  `ProfileAuth::PrivateKey` key file; never its passphrase), made absolute
  in `system_ssh_target` (`std::path::absolute`, the app's working
  directory, as an SSH session reads it; the client's is the private
  folder); a path with `${` fails the tab in `prepare` before any client
  runs (`Connect`), since leaving `-i` out would offer the default keys
  and the agent's. The host is trimmed once, in `system_ssh_target`, so
  the alias and `-- host` are the same string. The design, chosen as the simplest that leaves the system
  client nothing to trust but the app's list:
  - Both commands run with the private folder as the client's working
    directory (`LocalTarget::folder`) and name their files relative to it
    (`KNOWN_HOSTS_FILE`, `SCANNED_FILE`, `NO_IDENTITY_FILE`): no path of
    the user's goes into an `-o` value. OpenSSH 8.7+ splits `-o` values on
    quotes and expands `${VAR}` in file options, and Git's MSYS client
    misreads `\"` on a Windows command line, so a folder like `O'Brien` or
    one with `$` broke the old absolute paths. They start `-F none` (no
    `ssh_config` is read, the user's or the system's, so no
    `KnownHostsCommand`, `ControlMaster` connection that skips the key
    exchange, `HostKeyAlias`, `VerifyHostKeyDNS`, `ProxyCommand` or
    `Include` can stand in for the check; the cost: the user's own config,
    algorithms, per-host `IdentityFile`, `ProxyJump`, `User`, no longer
    applies, the user doc lists what is passed instead), the legacy
    options, and `HostKeyAlias=<host_key_alias(host)>`: the address in
    lower case when it is only letters and digits (Unicode ones too, for
    IDN names), `.-_:`, and does not start with `-#@|`; anything else
    (`fe80::1%eth0`, a space) gets `FALLBACK_HOST_KEY_ALIAS`
    (`enodix-device`): the file is per session and per host, so the alias
    only has to be one word the client reads whole. Then
    `CheckHostIP=no`, `UpdateHostKeys=no`.
  - The session's command adds `StrictHostKeyChecking=yes` and
    `UserKnownHostsFile` and `GlobalKnownHostsFile` both = `known_hosts`.
    The file holds `<alias> <key>` for `KnownHosts::trusted`,
    `@cert-authority <alias> <key>` for `vouching_authorities` and
    `@revoked <alias> <key>` for `revoked`. A changed or revoked key is
    then refused by the client, which says why in the terminal ("REMOTE
    HOST IDENTIFICATION HAS CHANGED", "REVOKED HOST KEY DETECTED"; checked
    by hand with OpenSSH for Windows 9.5 and Git's 10.6 against the example
    server; the advice to edit the file it names is misleading, the user
    doc says so). Never asked: a changed key is refused, not offered for
    replacement as an SSH session does. With a profile key file:
    `-i <path>` (a separate argument, not split; `%` doubled; a path with
    `${` is left out rather than expanded) and `IdentitiesOnly=yes`.
    Git's MSYS client still treats `'` in an `-i` path as quoting (its
    runtime, not OpenSSH); Windows' own client and Unix clients do not.
  - No trusted key: if `revoked_remembered` has one and no authority
    vouches, the tab fails at once ("... is revoked in the known hosts
    (@revoked) ..."). Otherwise the key is fetched with the client itself,
    `scan_command(folder)`: `StrictHostKeyChecking=no` into
    `SCANNED_FILE` (as `UserKnownHostsFile` and `GlobalKnownHostsFile`,
    pre-written with the `@cert-authority` lines, so a certificate they
    vouch for is taken and nothing is written), `HashKnownHosts=no`,
    `BatchMode=yes`, password, keyboard-interactive and public key off,
    `IdentitiesOnly=yes` with `IdentityFile=no_identity` (never exists),
    `IgnoreUnknown=IdentityAgent` then `IdentityAgent=none` (7.3 and
    later; an older client skips it), `ConnectTimeout=10` (it bounds the
    key exchange too), `LogLevel=ERROR`, `-T -N`. It runs as a plain
    process (`std::process`, no window, no output kept), polled every
    50 ms for at most `SCAN_LIMIT` (15 s); the first plain entry in the
    file (not `#`, not `@`) is the key, and the client is killed as soon
    as it is there, and when the session is closed meanwhile (`Stopped`
    kills on drop). Past the limit (`Scanned::TimedOut`) the tab fails
    with `Connect("... could not get the device's host key within 15 s
    ...")`. The client writes the key before it has verified the
    exchange's signature, so the key shown is the one presented; the
    session's strict client verifies it. A fetched key `revoked` names
    fails the tab without a question. Otherwise `HostKeyQuestion { stored:
    [] }` goes through `link.askers()` like an SSH session's (the card is
    the same). A CA-trusted host presenting a plain key (or a certificate
    they do not vouch for) sets `HostKeyQuestion::unvouched` (its own
    warning on the card, `data-host-key-unvouched`, Cancel focused;
    `certificate` stays `None`). A host name `known_hosts::not_rememberable`
    refuses (`r1,core1`) sets `cannot_remember` (serialised
    `cannotRemember`): the card drops "Trust and remember"
    (`data-host-key-not-rememberable`); an SSH session's question sets it
    the same way:
    `TrustAndRemember` → `KnownHosts::remember`, `TrustOnce` → only into
    the file, `Cancel` → `HostKeyNotTrusted` and the session's client
    never starts. Nothing fetched (unreachable, no common algorithm, a
    vouched certificate): no question, and the session's client runs with
    the file as it is, so it refuses an unknown key and its own message
    ("Unable to negotiate ...", "Connection refused", "No ... host key is
    known ...") is what the user sees. The russh way (as SSH sessions
    fetch the key) was not used: such a device is one russh cannot
    negotiate with, and the key comes only after negotiation.
  - The private folder (`PrivateFolder`): `PRIVATE_FOLDER_PREFIX` + a
    UUID in `std::env::temp_dir()`, made with `DirBuilder::create` (must
    be new; `0700` on Unix, files `0600` and `create_new`); on Windows the
    user's own `%TEMP%` (only the user, SYSTEM and administrators can open
    it). It holds `PRIVATE_FOLDER_LOCK` (`in_use`), locked (`File::lock`)
    for its life. Removed (`remove_dir_all`, after the lock is released)
    when `run` returns, after `local::run` has waited for the client, and
    on every early return (`Drop`). A crash leaves it (public keys only):
    `sweep_stale(temp_dir, STALE_AFTER)`, run each time a folder is made,
    removes prefixed real directories (not links) older than ten minutes
    whose lock file can be locked or is missing; one in use is kept.
  - The smoke test's `--unsupported-device` stand-in
    (`FakeDevice::start_presenting_on`) answers a client that knows its
    algorithms with a key-exchange reply that starts with the RSA fixture
    key and holds nothing valid after it. The smoke step: the system ssh
    tab shows the card (`ssh-rsa`, `SHA256:`), Cancel, the status says
    "host key was not trusted", no card left. The client never logs in.
    Only where `ssh -V` runs (`systemSshRuns`): the ssh lent to Windows
    Sandbox exits with `0xC0000135` (#265, `testing.md`), so there the
    step checks the tab and its marker only. Both the fetch
    (`std::process`, the app's environment) and the session
    (portable-pty, the registry's) add the target's variables and clear
    none.
  - Not done: a changed key cannot be accepted from the tab (the user
    removes the old line from the app's `known_hosts`); a host whose
    trusted key is of another type than the device presents is refused
    ("No ... host key is known") until that line is removed too; the
    fetch sees the key type the device picks from the client's default
    `HostKeyAlgorithms` plus the legacy ones, the same list the session
    offers, so the two agree.
  Tests: `system_ssh.rs` (the session's options and folder, the key file
  as the only identity with `%` and `${`, the fetch's options, the alias;
  the real clients read both commands with `-G` from folders named
  `O'Brien`, `a ${HOME} $USER 100% b` and `100% plain`),
  `system_ssh_host.rs` (the key file passed, its passphrase never),
  `system_ssh_host_keys.rs`: on Unix a stand-in script (the fetch writes
  `$FAKE_KEY` or hangs with `$FAKE_HANG`, the session prints its options,
  the folder's and file's modes and its file) for a new key asked and
  remembered (`drwx------ -rw-------`, folder gone after), trusted once,
  refused (no output at all), a fetched key revoked (no question), a known
  host given its key, authority and revocation with no fetch, a host whose
  only key is revoked, nothing fetched, a CA-trusted host's plain key
  asked with `unvouched`, `r1,core1` asked with `cannot_remember` and
  trusted once under the fallback alias, a hanging device failing in
  under 25 s; a `${` key file failing the tab before any client;
  `system_ssh.rs` also checks a relative key file made absolute;
  `HostKeyCheck.test.ts` the card's two cases;
  everywhere, folders left by a crash swept but not one in use; with a
  real `ssh` (skipped with a message where none is installed) the fetch
  of the in-process server's key then Cancel, its key revoked, a wrong
  trusted key refused with "Host key verification failed" and no
  password prompt, and an MD5-only `FakeDevice`'s key asked, remembered
  and then accepted by the session's client (which stops at the bad
  signature). The real client's sessions are given a missing `-i` file
  and an `SSH_AUTH_SOCK` that points nowhere, so neither the user's
  agent nor `~/.ssh` keys are used; they never get to a login.
- The system ssh tab's log (#129 part 2). The shell's
  `ConnectTarget::SystemSsh` arm passes `host_log(workspace, id)` with the
  ticket, nothing else: the folder, the template, timestamps, zone,
  rotation, raw file and `log_actions` notes are the host's (inherited)
  settings, as for an SSH session, and the file is made by the same
  `create_new` in `logging.rs` (no permission code of its own).
  `SessionLog::describing` is gone: `LogDetails::of` reads the
  `SessionTarget::SystemSsh` itself, so the header says `Address:
  host:port` (before, `describing` dropped the port), `Protocol: system
  ssh`, `Device user` (the profile's username, the `-l` given), and a
  `Client: the system's ssh client (<program>), outdated algorithms
  allowed: insecure` line that only this target has; `{address}` is the
  host alone, `{protocol}` `system ssh`, `{user}` the username. Notes
  (`log_note`, pastes and steps, #153) work as for any session once the
  log's file has started (its first output). Passwords: the log is the
  output only, as for every session; the client turns echo off for its
  own password prompt, so what is typed there is not in it, and the
  profile's password is never given to the client. `SYSTEM_SSH_WARNING`
  and the negotiation card now say it is logged "as any session" (when
  the host's logging is on), not that it always is. Test:
  `tests/system_ssh_log.rs` (through `Profiles::system_ssh_host` and
  `system_ssh_target` with a trusted key, so nothing is fetched; on Unix a
  stand-in script asks a password with `stty -echo` then runs lines, on
  Windows `cmd.exe` stands in under ConPTY): the file's place and name, the
  header, stamped lines, a confirmed paste's note, the footer, and neither
  password in the log. Checked on Windows and in WSL. No screen changed,
  so no smoke step. Not done: a footer reason of its own (a client that
  exits says "the shell ended (exit status n)", as a local program does).
- The system ssh tab through jump hosts, and in session windows (#129
  part 3). Chosen: a tunnel the app opens, not `-J`. With `-J` the system
  client would connect to each hop itself: the hops' keys would need the
  same known-hosts treatment, their logins would be typed (no profiles,
  no agent choice, no OTP card), and the outdated algorithms would be
  offered to every hop. With the tunnel each hop is an ordinary
  `ssh::connect_jumps` hop (key checked and asked in the pane, revoked
  refused, its profile or a login prompt, keepalives) and only the last
  leg is the system client's. `SystemSshHost` gained `jumps:
  Option<SystemSshJumps { jump_hosts, connect_timeout }>`:
  `Profiles::system_ssh_host` no longer refuses a host behind jump hosts;
  it takes `Self::jump_hosts(id)` (as `telnet_target` does, so `settle`
  applies to the hops) and the device's `connect_timeout`. A broken chain
  is still a `ProfileError`. `system_ssh::prepare`: identity and revoked
  checks first, then `Route::connect` (`ssh::open_jump_chain` with the
  link's askers, `close_requested` in a `select!`), then for the key fetch
  (only when nothing is trusted) and again for the session
  `Route::open_one`: `JumpConnections::forward(device host, port,
  timeout)` **before** listening (a device the last hop cannot reach ends
  the tab with "the jump host X could not reach it", no client run), then
  `OneConnection::listen`: `loopback_listener` (socket2, `127.0.0.1:0`,
  backlog 1, no reuse; on Windows `SO_EXCLUSIVEADDRUSE` through
  windows-sys `Win32_Networking_WinSock`), a task that accepts the first
  connection and runs `tunnel::pump` (`DEFAULT_BUFFER_LIMIT`) while still
  holding the listener, dropped only after the pump: a port let go of after
  the accept could be bound by another local user (Linux) and stand in for
  the device to the next run (the fetch's yes, then the session: a full
  man in the middle; security review of 860d57f4). Later connections wait
  in the backlog, never accepted. Dropping it aborts the task.
  The fetch's tunnel is dropped after the fetch. `Prepared { command,
  _tunnel, _route, _folder }` lives until `local::run` returns, so the
  tunnel, the chain's connections and the folder end with the session.
  Commands: `SystemSshTarget::tunnelled_command(folder, port)` and
  `tunnelled_scan_command` (`-p <port> -- 127.0.0.1`; `HostKeyAlias`
  stays the device's, `CheckHostIP=no` as before; the rest identical).
  `LogDetails::of` lists the jump hosts for `SystemSsh` (`# Jump hosts:`).
  Shell: the `ConnectTarget::SystemSsh` arm sets `record.jump_host` to the
  last hop's name (for_host gives none for `Transport::Local`), so the
  header shows `via <id>`. Exposure (`docs/trust.md`, `legacy-crypto.md`):
  loopback only, a new port per client run, one connection each, for the
  moment before the client connects; a local process (any user) that
  connected first would get a raw connection to the device's SSH port
  from the last hop (the hops' logins skipped, not the device's), and the
  tab's client would be refused. No peer check: a same-user check of the
  peer socket's owner (Windows `GetExtendedTcpTable` owner, Linux
  `/proc/net/tcp` uid) is a known follow-up for shared machines (RDS jump
  boxes, shared Linux). A lost jump host while the
  client runs: the client's own "connection closed" and its exit status
  (no reason of the app's). Session windows: `MainRequest::SystemSsh`
  (`main_window_request`, `{kind: "systemSsh"}`); `SessionWindow`'s
  `onsystemssh` asks the main window, which `connect`s the system ssh tab
  there (`onMainWindowRequest`), then closes its own failed tab (the
  window closes with its last). `NegotiationFailure` no longer offers the
  button when `failure.jumpHost` is set (the hop is the app's to connect,
  and fails the same way). Tests: `tests/system_ssh_jump_hosts.rs` (a
  revoked hop refused before any client, nothing forwarded; a new hop key
  asked and Cancel; through `Profiles::system_ssh_host` a hop without a
  profile asks its login, then a device it cannot reach ends the tab
  naming it; a stand-in client (sh on Unix, a `.cmd` on Windows) prints
  its port: the first connection gets the device's `SSH-2.0-`, a second
  gets nothing, a socket asking `SO_REUSEADDR` cannot bind the port while
  it runs (fails with the listener dropped after the accept; Windows
  refused the same-user rebind even without `SO_EXCLUSIVEADDRUSE`, kept for
  other users), closing the tab ends the device's and the hop's connections;
  the log's `# Jump hosts:` line; with a real `ssh` that runs (`ssh -V`,
  else skipped with a message) the key fetched through the hop and asked
  (one forward), a login through the hop with the password typed in the
  terminal (then both connections end on close), another trusted key
  refused through the tunnel), `system_ssh.rs` (the tunnelled commands),
  `system_ssh_host.rs` (the chain, a hop's profile and `Prompt`, the
  device's timeout, no hop secret on the command line; direct host none;
  broken chain refused); shell `the_system_ssh_tab_of_a_host_behind_a_
  jump_host_goes_through_it` (opens, `jumpHost` in the record, closes
  naming the unreachable hop, the workspace answers); vitest
  `windows.test.ts` (the request's shape both ways),
  `NegotiationFailure.test.ts` (no button for a jump host's failure).
  Smoke: `screensOf080` (the stand-in behind `Lab/ancient-bastion.yaml`:
  the card, the tab with **Insecure** and `[data-session-jump-host]`, the
  key asked through the tunnel, Cancel) and `systemSshFromSessionWindow`
  (after `hungSessionWindow`, so `sessionWindows`' fixed `session-<n>`
  labels are not shifted: a failed `ancient-win` moved to a window, its
  button opens the tab in main and the window closes); both skip with a
  `SKIPPED:` line without an ssh client or where `ssh -V` fails. Written
  without a smoke run (the lane was told not to run one): the first CI run
  is their first.

- Port forwards (#21, `src/session/forward.rs`). `PortForward { name,
  bind (default 127.0.0.1; `*` = 0.0.0.0, `localhost`; from the workspace
  loopback only, see `workspace.md`), port (0 = any),
  kind: Local { host, port } | Dynamic }`, `PortForward::parse(name,
  "L [b:]p:h:hp" | "D [b:]p")` (`-L`/`-D`, any case, IPv6 in brackets),
  `spec()` the short form. Given in `OpenOptions::forwards` (the shell's
  `host_options`, SSH only, from `ResolvedHost::port_forwards`); a second
  channel and a `duplicate` get none (it would only fail to bind). In
  `ssh::run`, once the shell has started and before `pump`, the device's
  `Handle` goes in an `Arc` and `Link::start_forwards(DeviceConnection)`
  binds each listener (a failure, e.g. `AddrInUse` → `Failed { reason:
  "cannot listen on 127.0.0.1:p: the port is already in use" }`, that one
  alone); each accepted connection → `channel_open_direct_tcpip` on the
  session's own connection (originator = the client's address), within
  the device's connect timeout, then `tunnel::pump` (now `pub(crate)`:
  the drain + 8 MiB limit). Dynamic: SOCKS5 no-auth, CONNECT, IPv4 /
  name / IPv6 (names resolved by the device); replies 0 ok, 2
  prohibited, 5 refused, 4 timed out, 1 other, 7 not CONNECT, 8 address
  type; no SOCKS4. The handshake has `SOCKS_HANDSHAKE_TIMEOUT` (10 s;
  a silent or half-greeting client is closed, review of #34). 50 failed
  accepts in a row (100 ms apart) → the forward `Failed { "it stopped
  accepting connections: …" }`. A refused channel → `ForwardStatus.last_failure` "the
  device could not reach H port P (it does not allow forwarding | the
  connection failed | …)" (`ssh::forwarding_failure`). Status: `Forwards`
  (shared `Arc` in `SessionHandle` and `Link`): `ForwardStatus { name,
  spec, state: listening { address, port } | failed { reason } | stopped,
  lastFailure }` (camelCase); every change → `SessionEvent::Forwards(all)`
  (the first one before `Connected`; empty once the connection ends,
  `Link::end_forwards` after `pump`). `SessionManager::forwards(id)`,
  `all_forwards()` (sessions with any, by id), `stop_forward(id, name).await`
  (async: aborts the forward's task and awaits its `JoinHandle`, so the
  listener is dropped before `Stopped` is reported; `Link::end_forwards`
  likewise, before `Closed`. A bare `abort()` left the port accepting
  for a moment: seen on Windows CI)
  → `Ok(false)` if none listening (it reopens on reconnect). Relays keep
  nothing of it; the shell maps the event to the app event
  `forwards-changed`, and the interface reads `session_forwards`,
  `forwards_list` (with the record's name/title) and calls
  `forward_stop`. Limits: forwards share the terminal's connection, so a
  paused terminal (flow control, the russh quirk above) pauses them; no
  remote SOCKS or streamlocal; no forward without a terminal; no question before opening one
  on a production host (they are set in the workspace on purpose; the
  trust page warns that any local program can use them). Tests:
  `tests/port_forwards.rs` (local, SOCKS by address and name, a SOCKS
  refusal, BIND and no-acceptable-method, a device refusing forwarding
  in words + SOCKS 2, stop, close + reconnect, port in use, duplicate and
  second channel, a silent SOCKS client closed after the timeout (~10 s),
  through a jump host from the workspace, inheritance /
  `off`, a bad forward as a file problem, folder edits) and the parse
  unit tests in `forward.rs`. Smoke: `screensOf080` (a local forward to a
  port of the test's own and `D 0`: **Forwarding 2**, the list with where
  each listens, a connection through each, **Stop**, all gone when the
  session closes). Not tried on a real device.

- Remote forwards (#126 part 1, `ssh -R`). `ForwardKind::Remote { host,
  port }` (the local target); `PortForward.bind`/`port` are the device's
  listen address and port. `PortForward::parse("R [b:]p:[h:]hp")`: two
  parts = `port:hostport` to `127.0.0.1` (`LOOPBACK_TARGET`); three =
  `port:host:hostport` when the first is a number, else
  `bind:port:hostport`; four = `bind:port:host:hostport`. Helpers:  `is_remote`, `listen_text` (`*` for 0.0.0.0), the target host limited to
  ASCII letters, digits, `.`, `-`, `_`, `:` (no bidi, zero-width or
  fullwidth characters),  `resolve_target` (the target looked up once per connect, within the
  connect timeout, all addresses kept in order; `TcpStream::connect` then
  tries only those, never the name: no rebinding), `is_this_computer`
  (loopback, unspecified, or an address a UDP socket binds to here),
  `remote_bind_address` (what is sent, as
  OpenSSH sends it: `localhost` for 127.0.0.1, `""` for `*`), `names_bind`
  (whether a `forwarded-tcpip`'s connected address is that bind: the sent
  text, the same IP, any loopback for a loopback bind, any unspecified
  for `*`). In `Forwards::start` a remote one is `request`ed instead of
  bound: registered in `Inner.requested` first (so a channel right after
  the grant is matched), then `DeviceConnection::tcpip_forward` (within
  the connect timeout; `RequestDenied` → "it does not allow it, or the port
  is taken there") → `Listening { address: bind, port: given }` (the
  device's pick for port 0) or `Failed { "the device would not listen on
  …" }`. The device's `Client` (only a terminal's device connection: jump
  hosts and file connections get `None`) holds a `Weak<Forwards>`
  (`Hop.remote_forwards`, passed `open_shell` → `connect_device`);
  `server_channel_open_forwarded_tcpip` hands the channel and its
  `ChannelOpenHandle` to `Forwards::forwarded`, which gives it to the
  `Requested` whose port and bind match, else hands it back to be rejected
  `AdministrativelyProhibited` (russh's default would accept any). Each
  remote forward's task (`serve_remote`) connects to the target within the
  connect timeout, then accepts (or rejects `ConnectFailed` and sets
  `last_failure` "this computer could not reach H port P (nothing listens
  there | …)") and `tunnel::pump`s. `stop_forward` drops it from  `requested` first, aborts the task, then `cancel_tcpip_forward` (best
  effort; a `tcpip-forward` answered only after the connect timeout runs on
  in its own task and is cancelled once granted); `end` clears `requested` and the device. Approval
  (`session/remote_approval.rs`, modelled on `agent_approval.rs`, whose
  file store is now the generic `KeptKeys<K>` both use): in
  `SessionManager::start`, an SSH session with a `HostOrigin` gets a  `remote_approval::Gate` per remote forward (`RemoteForwardKey {
  workspace, host, address, port, forward: spec, to_addresses }`, the
  resolved addresses sorted; `Gate::settle` resolves first: a failed
  lookup is `Settled::Unresolved`, not asked, listed `Failed { "cannot look
  up …" }` via `Link.remote_targets`, never requested); a session without
  one (`open`, `open_with`, quick connect, jobs) has its remote forwards
  dropped, never requested. The gates settle after the agent's, before
  `ssh::run`: approved in `<data folder>/remote_forwards.json`
  (`RemoteForwardApprovals::in_data_folder`, the shell's; in memory unless
  `SessionManager::with_remote_forward_approvals`) → open; else the tab's
  answer (`Entry.remote_answers`, a list per key, kept over reconnects; a
  duplicate opens no forwards anyway); else `SessionEvent::RemoteForward(  RemoteForwardQuestion { name, host, port, forward, spec, listenAddress,
  listenPort, listenLoopback, toHost, toAddresses, toPort, toLoopback })`
  (`toLoopback`: every resolved address is this computer), answered
  with `SessionManager::decide_remote_forward(id, RemoteForwardDecision::
  DoNotOpen | OpenThisSession | AlwaysOpen)`; closing meanwhile =
  `ClosedLocally`. A denied forward is removed from `Link.forward_options`
  (not listed at all). `Link::ask_remote_forward` and
  `ask_agent_forwarding` share `ask_before_connecting`. Jobs answer
  `DoNotOpen`. Shell: `onRemoteForward` channel on `session_open` /
  `session_reconnect` / `session_duplicate` / `session_attach` and the
  session window's attach, `session_decide_remote_forward`.
  `TerminalSession` shows `RemoteForwardCheck.svelte`  (`[data-remote-question=<forward name>]`, `[data-remote-question-device]`
  (host:port), `[data-remote-question-spec]`, `[data-remote-question-listen]`
  (port 0: "a port the device picks"), `[data-remote-question-target]` (the
  resolved addresses with the port), `[data-remote-question-name]` (the host
  as written, when it differs), warnings `[data-remote-question-elsewhere]`
  (target not this computer) and `[data-remote-question-open]` (device
  bind not loopback), buttons `[data-decision=doNotOpen|openThisSession|
  alwaysOpen]`; "do not open" has focus, Escape answers it).  `ForwardsMarker` reads targets with `forwardTarget` (IPv6-safe,
  `forwards.test.ts`) and lists an `R` row as "The device's A:P reaches H port P
  from this computer". Tests: `tests/remote_forwards.rs` (the question's
  fields and order, both ways through an approved forward (directly and
  with the shell's `remote` command), a denied forward never requested and
  its channel refused, kept over a reconnect, a session by target alone
  requesting none, unexpected channels (other port, other address,
  `remote unasked`) refused and a stopped forward cancelled, the carried
  connection closed with the session and port 0, "always" across a new  manager and asking again for a changed forward, closing at the
  question, `localhost` looked up to loopback addresses shown, kept and
  marked this computer, an unresolvable `.invalid` host neither asked nor
  requested, workspace parsing); the late-grant cancel is untested; parse unit tests in `forward.rs`;
  `RemoteForwardCheck.test.ts`. The test server grants `tcpip-forward`
  (port 0 → 41000+n; nothing listens), records it
  (`TestSshServer::remote_forwards`, `remote_forward_requests`), opens
  `forwarded-tcpip` channels with `open_forwarded(address, port)` and
  the shell's `remote PORT TEXT` (prints `remote: <banner> <echo>`,
  `remote: refused`, `remote: not forwarded`; `remote unasked PORT`).
  Smoke: after the agent forwarding steps (`R 8022:<a port of the
  test's own>`: the question's two ends before the login, Escape, then
  Open for this session, **Forwarding 1**, the row, `remote 8022 hello`
  through it, nothing written down). Written without a smoke run (the
  lane was told not to run one): the first CI run is its first. Not tried
  on a real device: a device naming its connected address differently
  from the request (beyond the loopback / unspecified equivalences) has
  its channels refused.

## Local shell (#22)

- `src/session/local.rs` — the fourth transport, `Transport::Local` /
  `SessionTarget::Local(LocalTarget { program, args, folder, environment })`,
  on a pseudo terminal through `portable-pty` (ConPTY on Windows, a pty on
  Unix). `LocalTarget` runs any program, not only a shell. `local::run`
  mirrors `serial::run`: a reader thread (blocking pty read, started only
  while `Flow::room_to_read` allows, `wait_on_thread` shared with serial)
  and a writer thread; output goes through `Link::forward_counted`, so
  batching and acknowledgement are the usual ones. Resize resizes the pty.
  `TERM` is `xterm-256color`.
- Ending: the shell's process is watched on its own thread (`wait()`),
  because ConPTY's output does not end when the child exits, only when the
  pseudo console closes (dropping `master`): its exit ends the session,
  `CloseReason::LocalExited { exit_status }`, after output already queued
  is let through (300 ms). On Unix the read ending (EIO) comes first and
  the status is then waited for (1 s; `None` if there is none).
  Failing to start is `OpenError::LocalShell { program, reason }`; closing
  kills the child (`clone_killer`) and waits for it (2 s), never for the
  reader (dropping the master ends it). Reconnect
  starts the program again (a quick target is kept by the manager).
- `local_shells()` lists what the computer has: Windows `pwsh` if on the
  `PATH` (`pwsh`, plus `powershell`), else `powershell`; `cmd`; each WSL
  distribution (`wsl.exe -l -q`, UTF-16, ids `wsl:<name>`). `wsl.exe` is
  started only for that list, never when a session opens: `local_shell_for`
  (used by `session_open`) takes a `wsl:<name>` id as it is (a distribution
  that is gone shows `wsl.exe`'s own message in the tab, instead of falling
  back to the first shell) and looks other ids up without WSL. The list is
  remembered for 10 s (`WSL_CACHE`), so the shell choice in quick connect
  and in preferences, opened in turn, starts it once; `wsl.exe` has 5 s
  (`WSL_TIMEOUT`, then it is killed), no stdin and no console window. Without
  WSL installed `wsl.exe` is a stub that prints a hint: it fails, and
  `parse_wsl_list` drops any line with a space in it, so no hint becomes a
  shell. The shell command `local_shell_list` is async and runs it on a
  blocking thread. Not verified: a Windows without WSL (none here; the
  parsing of the stub's text is unit-tested) and a count of `wsl.exe`
  processes. Unix: `$SHELL`
  (id `login`) then the existing shells of `/etc/shells` (id = the path),
  all started with `-l`. `pick_local_shell(shells, preference)` matches the
  id ignoring case, else the first. `Preferences.local_shell` holds the id
  (empty = first).
- Decisions on the ticket: not logged (the shell passes no `SessionLog`);
  never joins multi-send (in the core: `Windows::attach_transport` marks the
  session solo when its transport is `Local`; `join_group` then refuses its
  tab with `LayoutError::NeverJoins`, `join_pane` leaves it out, and a tab
  that had joined before its session was known leaves; by session id, so a
  moved tab stays out; the shell attaches through `Tabs::attach` with the
  transport, in `session_open` and `session_duplicate`; the interface also
  hides the menu entry and skips them); the multi-line paste
  question is the usual one (a quick session has the default
  `PasteSafety`); starts in the workspace folder else the home folder
  (`local_start_folder`); environment `ENODIX_WORKSPACE`, `ENODIX_CLI`
  (the binary beside the program, if there) and `ENODIX_DATA_DIR`
  (`local_environment`, the variables of `job/script.rs`). Jobs, backups and
  the Files tab never see it: they open SSH targets only.
- Interface: `ConnectTarget { kind: "local", shell }` →
  `ConnectTarget::Local` in `session_open`; the quick connect form's third
  mode (`[data-quick-mode=local]`, `[data-quick-local]`,
  `[data-open-local-shell]`), the palette's `local-shell` action, the
  Preferences select `preference-local-shell`; header protocol `Local`.
- Tests: `tests/local_session.rs` (Unix only; runs `/bin/sh`),
  `tests/local_session_windows.rs` (`cmd.exe`, exit statuses; written
  without a Windows machine, first run is the CI's; portable-pty makes
  ConPTY inherit the cursor, so it starts by sending `ESC [ 6 n` and holds
  the program until the terminal answers `ESC [ row ; col R`: xterm.js does
  in the app, the tests' `until_closed` does), the solo tests in
  `tests/windows.rs`, unit tests in `local.rs`, `preferences.rs`. Not
  verified: WSL shells in the app. Smoke: `screensOf080` (quick connect's
  Local shell mode with Command Prompt: the shells listed, the prompt in
  the workspace folder, a command's output, the Local marker, no log, no
  multi-send entry; the palette's New local shell with PowerShell).
  Start-up race (found after 0.8.0): output can reach the page before
  `session_open` answers, and ConPTY's first `ESC [ 6 n` was answered by
  xterm.js into `session?.write` while `session` was still null, so the
  answer was lost and the shell held for ever (an empty tab; 16 of 22
  probes opening it at once after the page loaded, 0 after the fix).
  `TerminalSession` now queues input made before the open is answered
  (`unsent`) and sends it in order once it is. Known limits: a
  Windows shell's program must be on the `PATH`; a shell the user closed
  while it printed may keep a ConPTY reader thread until the pty drops;
  `open_failure`'s hint matches English error text (portable-pty wraps its
  errors as `anyhow`, so `ErrorKind::NotFound` is not reliable), so on a
  non-English Windows the "is the shell installed" hint may not show.

- Question ids (#98). Each login prompt and host-key question a session
  asks carries a `QuestionId` (`LoginPrompt::id`, `HostKeyQuestion::id`,
  serialized as a number), never given twice while the app runs: one
  counter for the process (`QuestionIds` over the static
  `LAST_QUESTION`, from 1), so ids differ across both kinds, every hop,
  every connection and reconnect, every session and every file
  connection; 0 is never given. A counter per connection (as first
  written) gave a reconnect's first question the id of the old
  connection's, so a late click on the old card was taken for the new
  question (the #248 review). The answer names it:
  `SessionManager::answer_prompt(id, prompt, answers)` and
  `decide_host_key_question(id, question, decision)`; on a file
  connection `Opening::answer_prompt` / `decide_host_key_question`, and
  `FileBrowsers::answer_prompt` / `decide_host_key_question`. An answer
  naming another question than the one waiting is dropped when it
  arrives (`reply_to`), and the question stays asked: before, answers
  were cleared only when the next question was asked, so on a chain of
  jump hosts a second click that reached the core after the next hop had
  asked answered that hop. The shell's `session_answer`,
  `session_decide_host_key`, `files_answer` and `files_decide_host_key`
  require `question`; the interface passes the id of the question it
  shows (`TerminalSession`, `FilesTab`; the Files tab's own login form has
  id 0, never sent). `answer` and `decide_host_key` without an id stay
  for programs answering what they were just asked (jobs, the file
  browser's tests, the core's tests): they answer whichever question
  waits. In the file browser's transfer login, a stale answer neither
  ends the asking nor counts as declining. Not covered: the agent
  forwarding question, asked once before connecting, so no later
  question can take its answer. Ids are not secret and need not be:
  whoever can call the shell can answer anyway; what they prevent is a
  stale answer. Tests (core, through the public API):
  - `jump_hosts.rs`:
    `a_late_answer_to_one_hop_s_host_key_is_not_taken_for_the_next_hop_s`,
    `an_answer_naming_another_question_does_not_answer_the_login_prompt`
    (both fail with the id ignored);
    `host_key_decisions_from_before_a_reconnect_answer_neither_hop_s_new_question`,
    `a_jump_host_s_login_answer_from_before_a_reconnect_does_not_answer_the_new_prompt`;
  - `host_keys.rs`:
    `a_host_key_decision_from_before_a_reconnect_does_not_trust_the_new_connection_s_key`,
    `two_sessions_questions_have_different_ids`;
  - `ssh_login.rs`:
    `a_login_answer_from_before_a_reconnect_does_not_answer_the_new_prompt`,
    `a_second_answer_to_one_round_is_not_taken_for_the_next_round` (a
    double answer, and one after the next round is asked: fails with
    the id ignored), and a new id per keyboard-interactive round;
  - `file_tab_transfers.rs`:
    `a_late_decision_on_one_transfer_s_host_key_does_not_decide_the_next_one_s`.
  The reconnect, two-session and transfer tests fail with an id counter
  per connection. Tests compare prompts with the id left out
  (`unnamed` in `ssh_login.rs`). Interface: `TerminalSession.test.ts`
  ("the login's questions are answered by their id": the ids sent, and
  the new id after a reconnect). Not covered by a test: the file
  browser's own `stale` filter in its transfer login. With it taken
  out, the connection's `reply_to` still drops the stale answer, and
  every test passes. What it adds is that the browser keeps its card
  asked and does not count a stale Cancel as declining.
- The input queue (#98, `session/input.rs`). What was written to a
  session and not yet handed to the device is counted per connection
  (`InputQueue` on the manager's `SessionHandle`): each
  `Command::Write(Input)` carries a `Held` that counts its bytes until the
  transport has handed them on and drops it (SSH: once `data_bytes` took
  them into the window; telnet: once written to the socket, `Out::held`;
  serial and local: once the writer thread wrote them; input dropped
  while connecting, or with a closed session, is let go with it).
  `Input::map` keeps the count through another encoding and telnet's
  escaping. `SessionManager::write` and `write_to_sessions` refuse a piece
  that would take the queue past `MAX_INPUT_QUEUED` (16 MiB;
  `SessionError::InputFull`, or `Fanout::skipped` and `Fanout::full`);
  an empty queue takes
  any piece, so one piece larger than the limit still goes. Before, a
  device that read nothing (a full SSH window, a serial line held by flow
  control, a telnet peer that reads nothing) made the session keep all
  input written to it. `SessionManager::input_room(id)` resolves once the
  session holds less than `INPUT_ROOM` (1 MiB), or at once for a session
  that is gone (`NotFound`); closing a session lets its input go, which
  ends a wait. The shell's `session_input` (now async) waits for it
  before a pasted line (`Pasted`, `GroupPaste`: a paste goes only to its
  own session), then checks and writes the line as before; the
  interface's `sendInOrder` sends the next call only once this one is
  answered, so the rest of the paste waits in the window, and a paste of
  any size reaches a slow device whole. A pasted line refused past the
  limit (one line of more than 15 MiB) is said in the terminal ("Paste
  not sent", the `paste-refused` event, from `Fanout::full`). Typed
  input, the terminal's replies (`session_write`), jobs and snippet
  steps do not wait (jobs and steps write a line and wait for the
  prompt); past the limit they are refused without a word. A key typed
  during a paste that waits goes after it, as before.
  A close is never held back by a paste (the #252 review: the first
  version made `close` and `discard`, which wait for the input queued
  before them (#220), wait behind a line the shell held, so closing the
  tab or Disconnect no longer stopped a paste to a device that reads
  nothing). In `session.ts`, `close` and `discard` go through
  `stopSession`: it sends `session_paste_stop` at once, ahead of the
  queue, then the close once the input queued before it has gone, as
  before. The shell (`PasteStops`) then stops holding that session's
  pasted lines: one waiting for room, and any that comes before the
  close and finds none, is not written and answered `false`
  (`session_input` answers `true` otherwise); a line with room still
  goes, so a device that reads keeps getting the lines pasted before
  the close, in order. The queue drains at once, and the close follows;
  `session_close` and `session_discard` clear the stop. `close()`
  resolves to how many pasted lines were answered `false`, and
  Disconnect (or cancelling the login) says "Paste stopped: N lines
  were not sent." Tests: `edge_telnet.rs`
  `a_device_that_reads_nothing_cannot_make_the_session_keep_input_without_bound`
  (fails with the limit taken out: every piece is taken; checks
  `Fanout::full`),
  `a_paste_that_waits_for_room_arrives_whole_at_a_device_that_reads_late`
  (20 MiB in 1 KiB lines, each after `input_room`),
  `closing_a_session_ends_the_wait_for_its_room`, on
  `RawDevice::reading_when_let_go`; unit tests in `session::input`.
  Shell: `paste.rs`
  `a_pasted_line_waits_for_room_and_closing_the_session_stops_the_paste`
  (4,000 lines of 1,000 bytes to the test SSH server reading a minute
  late: a line waits once the session holds a megabyte; after
  `session_paste_stop` it and the next line are answered `false` at
  once, and the close closes; fails with the wait taken out, and with
  the stop doing nothing), with `TestApp::invoke_later`. Interface:
  `TerminalSession.test.ts`, "a paste the device does not take does not
  hold a close back" (a stand-in shell that holds pasted lines until
  `session_paste_stop`: Disconnect sends the stop, the queued line, then
  the close, and says "Paste stopped: 2 lines were not sent"; closing
  the tab discards at once; a typed key in flight still goes before the
  close; the first two fail with `main`'s `session.ts`), and "queued
  input and what would end its connection" (#220) still passes.
  Not covered by a test: a serial device that stops reading (the count
  is the same code; the telnet tests show it in the core, and the shell
  test on SSH), and a typed key or reply refused past the limit, which
  nothing says.

## Quick connect: telnet, key, agent, jump host, legacy crypto (#132)

- Core (`quick.rs`, behaviour here, not in the shell or the form):
  `quick_ssh_target(Option<&Profiles>, QuickSsh)` and
  `quick_telnet_target(Option<&Profiles>, QuickTelnet)` build the targets a
  quick session opens (connect timeout, keepalive and the rest at the
  defaults, `agent_forwarding` always off). `QuickLogin` is `Password`,
  `KeyFile(path)` (`SshAuth::PrivateKey` with no passphrase and `owner:
  None`: an encrypted key asks through the #121 question, and "save in the
  profile" has no profile to save into) or `Agent(SshAgent)` (the shell
  passes `SshAgent::System`, as a profile's agent login does; tests pass
  the in-process agent). `Profiles::jump_hosts_through(id)` is the jump
  host picked from the workspace: `id`'s own `jump_hosts(id)` chain, then
  `id` itself, each through `jump_host_of` (its profile, else `Prompt`); a
  host that is not SSH is `ProfileError::JumpChain(NotSsh)`, an unknown one
  `NotFound`, and a jump host with no workspace open `Invalid`. The
  profiles are `None` when no workspace is open (the Welcome view): only a
  jump host needs them.
- `Workspace::save_quick_host(folder, name, &QuickHost)` creates the host
  (`create_host`) and writes its settings with `write_host`: protocol when
  each of protocol, port, `jump_host`, `legacy_crypto` and `terminal_type`
  only when it differs from what the new host inherits from its folders
  (so a quick session saved into a folder that sets another protocol or
  port still connects as it did; `false` is written explicitly). A folder's
  jump host cannot be switched off by a host, so a quick connection without
  one is refused in that folder. It checks the jump host first (in the
  workspace, SSH, written by its canonical id) and deletes the host again
  if the write fails. Never a username, password, passphrase or key file.
- Shell: `ConnectTarget::Quick { host, port, username, login, jump_host,
  legacy_crypto, terminal_type }` with `login` tagged `password` / `key {
  key_file }` / `agent`, and `QuickTelnet { host, port, jump_host,
  terminal_type }` (the enum has `rename_all_fields = "camelCase"`). The
  target is built in a block that takes `shell.workspace()` once and lets
  it go before the open (no await while held). Command `host_save_quick`
  (folder, name, address, protocol, port, jump_host, legacy_crypto,
  terminal_type) returns `Edited<HostId>`. Logs: `quick_log(host)` as
  before. A quick target is kept by the manager, so reconnect repeats it.
- Interface: `QuickConnect.svelte` modes `[data-quick-mode=ssh|telnet|
  serial|local]`; SSH has `select[name=login]` (password, key, agent),
  `input[name=key-file]` + `[data-quick-browse]` (`pickKeyFile`),
  `select[name=jump-host]` (only when the `jumpHosts` prop, the open
  workspace's hosts not set to another protocol, is not empty),
  `input[name=legacy-crypto]`, `select[name=terminal-type]`; telnet is
  `form[data-quick-telnet]` with `telnet-host` and `telnet-port`.
  `QuickConnectTarget` is a union on `protocol`; `ConnectTarget` has
  `quick` and `quickTelnet`. "Save as host..." is the session action
  `[data-session-action=save-as-host]` (`TerminalSession` `onsaveashost`,
  given by `App.saveAsHostOf` for a quick session while a workspace is
  open; a duplicate has `source.kind` `duplicate` and offers none), which
  opens the `Dialog` of `inventory.saveQuickHost` (name, address; the
  selected folder).
- Tests: `tests/quick_connect.rs` (password and terminal type via the
  `term` command, key file and the passphrase question, the in-process
  agent and one that lacks the key, legacy crypto against a CBC-only
  server, a jump host with its own jump host, refused and missing jump
  hosts, no workspace, telnet direct and through a bastion, the saved
  host's file and what a fresh open reads, telnet defaults left out, a
  refused save leaving no file); shell tests in `src-tauri/src/tests/
  sessions.rs` (`quick_connect_by_telnet_and_by_key_through_a_jump_host_...`,
  `a_host_saved_from_a_quick_connection_...`); `QuickConnect.test.ts`.
  Smoke: `quickConnectModes` (written, not yet run: agent, key file,
  legacy crypto on `OLD_DEVICE_PORT`, telnet, a jump host, Save as host).
- Known limits: the jump host list filters on the host's own protocol
  setting only, so one that inherits telnet is listed and refused when
  connecting; Save as host drops the username and the login (use a
  credential profile); no keepalive, anti-idle, encoding or forward
  settings for a quick session.

- A host's address changed (#93; `credentials.md` has the store).
  `HostOrigin` keeps `reached` (the host's and each jump host's address and
  port when worked out; not for serial) and `moves` (`address_moves()`:
  `Profiles::address_changes` before the target was built). `Link.moves`
  (from the origin) goes to `HostKeyAsker`, which fills
  `HostKeyQuestion.moved` ("r1 was … and is now …") for the question whose
  host and port are a move's new place; `HostKeyCheck.svelte` shows it
  (`[data-host-key-moved]`). `Reconnection::work_out_automatically` (the
  shell's `session_reconnect { automatic: true }`, which `TerminalSession`'s
  countdown sends) refuses with `ReconnectRefused::AddressChanged { name,
  changes }` ("…: it does not reconnect by itself to a new address";
  advice: press Enter) when any reached place differs now, whatever the
  login; then `work_out`. `work_out` maps `ProfileError::AddressChanged` to
  `ReconnectRefused::AddressToConfirm(AddressChanges)`, which the shell
  passes as `ReconnectFailure.confirm`; the terminal shows `AddressCheck`
  and on "Send it there" calls `login_address_accept { id, changes }`, then
  reconnects with `session_reconnect { confirmed: changes }`
  (`Reconnection::work_out_confirmed`). A typed login reused by hand
  (`OriginLogin::Typed`, no profile taking over) whose host's reached place
  differs now is `AddressToConfirm` too (`sends_secret`, no profile; with
  the jump hosts' waiting changes, `Profiles::jump_hosts_waiting`, so one
  yes covers all) until
  `confirmed` holds that host at that place. File connections:
  `FileConnection::open_moved(target, known_hosts, moves)` and
  `FileBrowsers::open_checking(.., moves)`; the shell's `files_open` works
  `address_changes` out before the target, so the Files tab's host-key
  card says the move.
  Tests in `tests/login_address.rs`.

- Session log notes (#153): `SessionManager::log_note` and the `log_actions` setting are described in `terminal.md`, "Who ran what".

## Telnet and serial logins answered from the profile (#131)

- Setting `answer_login` (bool, inherited, off unless set;
  `EffectiveSettings.answer_login`). `Profiles::host_session(id,
  HostWay::Telnet | Serial)` calls `Profiles::login_answers(&host,
  LoginWay)` (`credentials.rs`, crate-only): `None` unless the setting is
  on and the host's profile is usable here (folder approved, stored); else
  it settles the host's own leg for that way (#93, refused with
  `ProfileError::AddressChanged` while a stored password would go to a
  new place) and gives `LoginAnswers { profile, username, password
  (None for key/agent profiles: only the username is answered), patterns:
  LoginPatterns { username, password, prompt } }` (`Debug` hides the
  password; wiped on drop). Patterns: the host's platform's
  `username_prompt` / `password_prompt` / `prompt` when the definition is
  built in, or approved (`Profiles::with_approvals`, the shell's
  `shell.profiles()` passes `shell.approvals`); else the defaults
  `DEFAULT_USERNAME_PROMPT` (`([\w.\-]+ )?(user ?name|login|user)\s*:`,
  case-insensitive), `DEFAULT_PASSWORD_PROMPT` (`password\s*:`) and
  `DEFAULT_PROMPT` (`[\w.\-@/:~]+(\(\S+\))?[>#$%]`). The answers live in
  `HostOrigin.login_answers` (`origin.login_answers()`), so a duplicate
  and a reconnect (worked out again by `Reconnection::work_out`) carry
  them; a quick connection (no origin) never answers. `start` hands them
  to the `Link` for telnet and serial targets only.
- `session/login_answer.rs`: `LoginWatch`, one per connection
  (`Link::login_watch`), fed in `telnet::run` (the decoded data) and
  `serial::run` (not during a transfer) before the output is passed on.
  Rules: only the unfinished last line counts (`PlainText::current_line`),
  matched whole (`WholeLine`: the pattern must compile alone, so
  `Password:)|(.*` cannot close the anchors' group; then `\A(?:p)\z` on
  the line trimmed of blanks, the match spanning all of it); the
  password is answered only right after the username this watch
  answered (a password question first stops the watch unanswered: a
  console left at `enable` or an `ssh` to a third host; no opt-in for
  password-only logins); the prompt first (stops the
  watch), then password, then username; a match is answered only after
  `SETTLE` (250 ms) with no more output (any output re-evaluates); a
  username asked again stops; the password stops the watch whether
  answered or not (a profile with no password); typed input other than
  CR/LF stops it (`typed`, in `Command::Write`: pastes, snippets, steps and
  the multi-send group are all writes); `MAX_TIME` (30 s from the first
  output) and `MAX_OUTPUT` (32 KiB) stop it. The answer is the text and a
  bare CR, in the device's encoding (`Link::login_input`): telnet sends it
  through `Telnet::input` (CR LF, IAC doubled) and passes on the local echo
  of the username, and of the password only its CR/LF (it never reaches
  the terminal, the log or the raw log, even in line mode, and what
  follows starts on a new line); serial writes it as
  `Input::free`. The answer's bytes are wiped: `Link::login_input`
  returns `Zeroizing`, serial moves them into the `Input`, and both
  writers (`telnet::write_out`, `serial::write_port`) wipe every write
  once written; the password's dropped local echo is wiped. Accepted
  copies left unwiped: `Encoding::encode`'s work for a non-UTF-8 device,
  a buffer that grows while `Telnet::input` doubles IAC bytes, writes
  still queued when a connection fails or closes, and the operating
  system's own socket and port buffers. After each answer `SessionEvent::LoginAnswered(
  LoginAnswered { profile, username, password, enable })`, never the secret; the
  relay keeps the last one in `Reported.login_answered`. Shell: emitted
  to every window as `session-login-answered` `{ id, answered }`;
  `session_attach`'s `Attached.login_answered`. Interface: `session.ts`
  `followLoginAnswers(id, handler)`, `Reported.loginAnswered`;
  `TerminalSession` keeps it per connection (reset on reconnect) and
  shows `[data-login-answered=username|password|enable]` "Login answered"
  ("Login and enable answered" for `enable`) while connected (title names
  the profile).
- Enable mode after the login (part 2): setting `enter_enable` (bool,
  inherited, off unless set; `EffectiveSettings.enter_enable`; a row in
  the host editor, `SettingsPanel`). `Profiles::login_answers` adds
  `LoginAnswers::entering_enable(profile.enable_secret)` when it is on;
  `login_patterns` fills `LoginPatterns.privilege_command` /
  `privilege_prompt` from the same platform definition fields jobs use
  (`privilege_command`, `privilege_prompt`; built-in `ios`/`eos`:
  `enable`, `(?i)password:\s*$`), only for a built-in or approved
  definition and only both together (as `job/login.rs` needs both to
  answer). `entering_enable` does nothing (no `enable` is ever sent)
  without a privilege command, its question, or an enable secret in the
  profile (no platform: never). The secret lives in `LoginAnswers` with
  the password, so whatever drops `HostOrigin.login_answers` (#96's
  coming `forget_login_answers`) wipes both. The watch (`LoginWatch`, the same one, `Stage::
  Login` then `Stage::EnableSent`): the password answered no longer stops
  it when enable is due; at a prompt after the username this watch
  answered, whose trimmed line ends in `>` (`enable_due`), it settles
  (`Question::UserPrompt`) and sends the command (not secret, so echoed
  like the username); a `#` prompt, or a prompt with no login answered,
  stops it. Then only the privilege question (`WholeLine` of
  `privilege_prompt`, else `DEFAULT_PASSWORD_PROMPT`) is answered, and
  only while every line the device finished since is blank or the
  command's echo (alone, or after a prompt: `only_the_command`); any
  other line stops the watch. The secret (`Question::EnableSecret`) goes
  once, as a secret (no echo, wiped like the password), and the watch
  stops; a prompt instead of the question stops it too. A password
  question asked again after the password went is not answered. Once
  the password (or the command) went, or while any question waits to be
  answered (`pending`, part 1's questions too), `typed` stops the watch
  on any byte, Enter too. The telnet anti-idle text (`anti_idle_send`)
  stops it too (`LoginWatch::interrupted`, in `telnet::run`'s tick; a
  bare `IAC NOP` does not; serial has no anti-idle). The #93 leg of a telnet or serial host sends a secret
  when `enter_enable` is on and the profile has an enable secret
  (`Profiles::leg`), so a key or agent profile's move asks too. Tests:
  `tests/login_answers.rs` (the enable ones: telnet in both echo modes,
  secret on neither screen, log nor raw log; the setting off; a wrong
  secret not sent again; a serial console entered; a question not right
  after the command, or before it; no question, or a `#` prompt first;
  Enter after the login; a moved agent profile with an enable secret
  refused; no enable secret, no `enable`; an anti-idle tick while the
  password question waits, no password sent; Enter at the password
  question cancels its answer), `support/telnet.rs` (`enable` asks `Password: `,
  `ENABLE_SECRET` gives `TELNET_PRIVILEGED_PROMPT`, else
  `ENABLE_DENIED`; `TestTelnetServer::enables()`); unit tests in
  `login_answer.rs`; `TerminalSession.test.ts`; smoke: the host editor
  shows `[name=setting-enter_enable]` on for console-sw (no platform
  there, so nothing more is sent). Lab: `lab_telnet_enable_answered`
  (`Check::TelnetEnableAnswered`), written, not run: it needs an entry
  with telnet, a platform and an enable secret (`ceos1-enable` with
  `telnet` added). Not verified: a real device or console.
- Known limits: a whole-line `Password:` in a banner that stays
  the last line for 250 ms (a device pausing there) stops the watch
  unanswered, and a whole-line username question there would be
  answered; through a console server with its own login the answers go
  to the console server, the device's own questions then stop the watch;
  logins that ask only a password are never answered; a console left at
  a third device's username question (a `telnet` from it) sends that
  device the stored login, so the guide says to log consoles out; a
  device already logged in whose shell prompt matches no pattern is watched until the user types, the 30 s or the 32 KiB; jobs
  on telnet and serial hosts answer through the same watch since #134
  (`open_host` with the origin, enable dropped: jobs.md "Telnet hosts",
  "Serial consoles"); enable mode is told
  by the prompt's last character only (`>` user mode), so a platform
  whose user-mode prompt ends otherwise never gets the command, and one
  whose privileged prompt ends in `>` would get it at that prompt (the
  built-in platforms with a privilege command are `ios` and `eos`); the
  first `>` prompt after the login is taken to be the device's: one of
  another device (an autocommand that opens a session to a second
  device, a console port that hops on to one) is sent `enable` and the
  enable secret (the guide says to leave `enter_enable` off there). Tests:
  `tests/login_answers.rs` (both echo modes: answered once each, password
  never shown nor logged; off: nothing answered; the cEOS/CSR-shaped
  banner with `Password:` in sentences and lines cut right after
  `Password:`; a wrong password not sent twice, the user logs in by hand;
  a moved telnet host refused, its place kept apart from SSH's, accepted
  by the user; a serial console answered after Enter, a question after the
  prompt left alone, a moved serial port refused; typing first leaves the
  login to the user; a console left at `Password:` gets nothing; a slow
  banner pausing past the settle after `Password:` in a sentence; a
  multi-send line and a paste stop the watch; the raw log written, without
  the password); unit tests in `login_answer.rs`;
  `TerminalSession.test.ts` ("a login answered from the credential
  profile"); `AddressCheck.test.ts` (the serial port's wording). Smoke:
  the end of `telnet` (console-sw with `credential_profile: lab-login` and
  `answer_login: true`: the marker, the password never on screen, and,
  when lab-login's username no longer fits the device, the question asked
  again left unanswered). Not verified: the smoke steps (written, not run
  in this lane); a real console. Verified on the lab (2026-12-02): the
  containerlab check "telnet login answered" (`lab_telnet_login_answered`,
  `Check::TelnetLoginAnswered`) passed on cEOS ceos1 over telnet, its
  banner holding a whole sentence with `Password:`; ceos1's password is
  its username, so only the log's line shape was checked there, not the
  password's absence (`docs/dev/containerlab.md`).

## Raw TCP sessions and line options (#133, part 1)

Part 1 of #133. Part 2 (telnet over TLS) is the next section.

- **Types.** `Protocol::Raw` (`protocol: raw`), `Transport::Raw`,
  `SessionTarget::Raw(TelnetTarget)`: the same endpoint struct as telnet
  (host, port, connect timeout, anti-idle, jump hosts); `terminal_type`
  is ignored. `TelnetTarget::line: LineOptions { enter_sends, local_echo }`
  holds the two new settings (`EnterSends` `crlf` | `cr`, `LocalEcho`
  `auto` | `on` | `off`; inherited like any setting, `workspace.md`).
  `HostWay::Raw`, `OriginLogin::Raw`, `HostLogin::Raw`,
  `SavedProtocol::Raw`, `Profiles::raw_target` (refuses a host with no
  port: raw has no default), `Profiles::files_refusal`.
- **Transport.** `telnet::run(target, raw, ..)` serves both: with `raw` the
  `Telnet` state machine does nothing but pass bytes. `opening()` is empty,
  `receive` returns the bytes untouched (no IAC, no CR NUL), `input`
  neither doubles `0xFF` nor does anything else but the Enter and echo
  rules; no timing-mark probes (`speaks_telnet` stays false), no anti-idle
  NOP (anti-idle with a string still types it), BREAK is refused
  (`send_break`: `BreakUnsupported`; the menu does not offer it). The TCP
  keepalive on the socket stays. Flow control is the telnet path's: read
  only while the consumer is less than a window behind.
- **Enter and echo.** `enter_sends` decides what a typed or pasted CR goes
  out as, over telnet and raw: `crlf` is CR LF; `cr` is CR NUL over telnet
  (RFC 854, binary mode is never negotiated) and a bare CR over raw. The
  default is `crlf`, except that `Profiles::raw_target` makes it `cr` when no
  level sets it (`Origin::Default`). A LF right after a CR is swallowed over
  telnet only: raw passes every byte but what Enter sends. Local echo: `on` always, `off`
  never, `auto`: telnet's rule (until the device says `WILL ECHO`) and,
  raw, never (a raw port does not negotiate, and a console echoes: this
  was chosen because the issue's complaint is the doubling on raw ports).
  The echo of Enter is CR LF in every mode.
- **Jump hosts.** A raw host goes through its SSH jump hosts exactly as a
  telnet one (shared `connect`, `Profiles::telnet_target` adds the chain):
  it cost nothing. Scripts and tunnels refuse a raw host behind a jump host
  like a telnet one (`tunnel.rs`, `job.rs`, `python/enodix/_tunnel.py`).
- **No login answers.** Chosen: a raw host answers nothing, whatever
  `answer_login` says. Reusing the telnet watch was possible
  (`login_answers`) but the platform patterns and the address-change
  bookkeeping (`LoginWay`) are per way, and a raw port is often not a login
  at all; `HostLogin::Raw` is reported like telnet's (connect at once,
  nothing asked) and `login_over` keeps the jump hosts' address checks only.
- **Jobs and Files.** `SkipReason::RawTcp` for a snippet or backup job,
  `SkipReason::NotSsh` (naming `raw`) for send-file and fill-in jobs, the
  tunnel refusal for scripts behind a jump host. The Files tab: `FilesTab`
  says why before asking for a login (a `resolveSettings` check, with a
  reason text), and the shell's `files_open` calls
  `Profiles::files_refusal`. Not checked: scripts that reach a raw host
  directly (as for telnet, the Python side gets its address and port).
  Backup on login runs only over SSH, so it never applies. Quick connect has
  no raw form (part 1 leaves it out).
- **Unencrypted marking.** `SessionTarget::encrypted()` is false for raw,
  so the header's `Unencrypted` marker (its wording names raw TCP or
  telnet, and the jump host leg) and the job pre-flight's marker apply.
- **Interface.** The shell's `ConnectTarget::Raw { id }` and
  `LoginView::Raw` (`{ kind: "raw" }`), `hostConnection` ("name (raw)"), the
  saved layouts' `raw`, the settings panel's `Raw TCP` protocol choice and
  its `enter_sends` / `local_echo` rows (`data-setting`). The "Connect by"
  entries do not include raw: set the protocol instead.
- **Tests.** `tests/raw_session.rs` (against `support::raw::RawDevice`, an
  in-process TCP device that records what it receives: bytes as they are
  both ways, no IAC and nothing sent before typing, CR versus CR LF, local
  echo on, off and the raw default, both settings over telnet,
  inheritance, no login answered with `answer_login` on, Files refusal,
  no break, close by the device), `tests/telnet_jobs.rs` (the skip reason),
  `tests/jump_hosts.rs` (raw through the bastion), `src/lib/ways.test.ts`
  (a raw host with no port is blocked up front), `tests/putty_import.rs`
  (PuTTY's raw sessions import as `raw`; SecureCRT has no raw protocol, so
  nothing to map). Smoke: the host editor has `enter_sends`, `local_echo`
  and the raw protocol choice, and a raw session runs end to end against
  the telnet device's port (its bytes shown as they come, the username
  typed with a bare CR, the password question back, marked Unencrypted);
  written, not run in this lane.

## Telnet over TLS (#133, part 2)

- **Format.** Host or folder settings `telnet_tls: true` (`Settings::
  telnet_tls`, `read_flag`, off by default) and `tls_ca_file: <path>`
  (`detail_text`, inherited; `EffectiveSettings::tls_ca_file`). Only for
  `protocol: telnet` (and the side panel's telnet way): `Profiles::
  raw_target` clears it. `ResolvedHost::telnet_port` is the one place the
  default port is chosen (992, `DEFAULT_TELNET_TLS_PORT`, with TLS; 23
  without), used by `telnet_target`, the login places (`credentials.rs`),
  the inventory export and `origin.rs`. `ResolvedHost::telnet_target` sets
  `TelnetTarget::tls: Option<TelnetTls { ca_file }>` with the path as
  written; `Profiles::telnet_target` joins a relative one to the workspace
  root and keeps it there (`credentials::inside_workspace`: only plain
  names, no `..`, root or drive, no part a symbolic link or junction
  (`symlink_metadata`); refused as `ProfileError::Invalid("{id}: the TLS
  CA file ... leads out of the workspace folder" / "goes through a
  link ...")`). Every `TelnetTarget` literal now names `tls`.
- **Transport.** `session/tls.rs`; `telnet::connect` opens the jump chain
  once (`ssh::open_jump_chain` now takes the asker shared,
  `Arc<tokio::sync::Mutex<HostKeyAsker>>`), then `open` gives a boxed stream
  (TCP with keepalive, or the forwarded channel) and `tls::handshake` wraps
  it (tokio-rustls, `ring` provider, `with_protocol_versions([TLS13,
  TLS12])`, `ServerName` from the target's host: through a jump host, the
  device's own name). The telnet state machine then runs unchanged over
  the TLS halves. Handshake timeout: the connect timeout,
  `ConnectStage::Tls`.
- **CA file approval (security review of the first version).** A
  workspace's CA file replaces the user's trust, so a teammate's commit
  could otherwise stand in the middle of console sessions. `Trust::of`
  (with `SessionManager::with_approvals`, `approvals.json` in the app; in
  memory by default) first refuses a network or device path unread
  (`refuse_network_path`: text starting `\\` or `//`, and on Windows a
  drive letter `GetDriveTypeW` calls remote), reads the file once
  (`file_roots`: roots, each authority's subject (`name_text`, a small DER
  name reader) and fingerprint, the SHA-256 of the bytes read), and unless
  `Approvals::ca_file_approved(CaFileKey { path, sha256 })` asks a
  `HostKeyQuestion` with `ca_file: Some(CaFileQuestion { path,
  authorities })`, `key.algorithm` `TLS CA file`, fingerprint the contents'
  hash, before any connection. Trust and remember: `approve_ca_file`
  (replaces the path's earlier approval, so changed contents ask again);
  Trust once: this session; Cancel: `OpenError::CaFileNotApproved`. A job
  never approves one (`host_key_refused`'s CA-file wording).
  `HostKeyCheck.svelte`'s CA-file variant: `data-ca-file`,
  `data-ca-file-path`, `data-ca-file-authority` rows, Use once / Approve
  and remember, Cancel focused.
- **Trust.** `tls::Trust::of`: the system roots from `rustls-native-certs`,
  read once per run (`system_roots`, a `OnceLock`); when none can be read
  or the store is empty, `roots_problem` says so in the certificate
  question's `tls` text. Or the CA file's roots only (PEM, else one DER;
  none readable: `OpenError::Tls("cannot use the CA file ...")`). The
  remembered fingerprint always: a pin wins over any CA, a CA file's
  included (no chain check is offered then: another certificate is
  `CertificateChanged`, never accepted in silence). The custom
  `ServerCertVerifier` asks `WebPkiServerVerifier` first (chain, dates,
  name), then accepts a certificate whose SHA-256 is remembered or trusted
  once; signatures through `rustls::crypto::verify_tls1x_signature`. A
  refusal is noted (certificate, intermediates, error) and judged after the
  handshake fails: a remembered one differs, `OpenError::CertificateChanged
  { host, port, stored, presented }` (advice names `[host]:port` and
  `known_certificates`); CA file named, refused (`OpenError::Tls`); the
  certificate or an intermediate issued by a root the store holds
  (`leads_to_authority`, issuer bytes compared with `rustls-webpki`'s
  `EndEntityCert::issuer`), refused with the reason (wrong name, expired,
  ...); otherwise a `HostKeyQuestion` with `tls: Some(why)`, `key.algorithm`
  `TLS certificate`, fingerprint `SHA256:AB:..` (upper-case hex, colon
  separated). An expired self-signed certificate is offered too, its date
  in `why`. After a yes the session connects again (same jump chain) with
  that fingerprint accepted; a different certificate the second time is
  refused. Cancel: `OpenError::CertificateNotTrusted`. A handshake that
  fails before any certificate: `ServerDoesNotSupportTls12Or13` and
  friends, "does not offer TLS 1.2 or newer"; `InvalidMessage`, "does not
  answer in TLS (a plain telnet port?)".
- **Storage.** `known_hosts/certificates.rs`: `KnownHosts::
  trusted_certificate`, `remember_certificate`, `certificates_file`; file
  `known_certificates` (`CERTIFICATES_FILE_NAME`) beside `known_hosts`,
  lines `[host]:port SHA256:..`, comments kept, its own `.lock` and the same
  locking and atomic write as `known_hosts` (`SaveLock`, `read`,
  `write_atomically` reused). A line for the host that cannot be read is an
  error. In memory for `KnownHosts::in_memory`. No forget command (not
  small: the shell, the host details and a store edit), left as a known
  limit: the advice and `docs/trust.md` say which line to remove.
- **Everything else.** `SessionTarget::encrypted()` is true for telnet over
  TLS (no Unencrypted marker); `PlannedHost::tls` keeps job pre-flight from
  marking it; a job cancels the certificate question with
  `host_key_refused`'s certificate wording. `HostKeyCheck.svelte` draws the
  certificate variant (`data-tls-certificate`, `data-tls-reason`, the
  fingerprint in `data-fingerprint=presented`); the settings panel has
  `telnet_tls` and `tls_ca_file` rows. Not done: quick connect has no TLS
  form, the inventory export and the Python bridge do not carry
  `telnet_tls` (their port is right), raw TCP over TLS, revocation (no CRL
  or OCSP), client certificates.
- **Tests.** `tests/telnet_tls.rs` (chain through an intermediate to a CA
  file read from the workspace, port 992 and raw never TLS, wrong name,
  self-signed then Cancel, Trust and remember then no question, Trust once
  asked again, expired self-signed asked with its date, changed refused
  with its advice, a CA file trusts only its own, unreadable and empty CA
  files, TLS 1.1 refused, a plain telnet port, through a jump host with the
  device's name checked, the `known_certificates` file; after the review:
  the CA-file question (path, subject, fingerprints, Cancel, remembered,
  asked again when changed), a pin not overridden by an approved CA file,
  Trust once then another certificate on the reconnect (`Identity::
  swapped`), an expired certificate from the CA file, a stripped chain for
  another name reaching the question, network paths refused unread, `..`
  and links refused (the link case returns early where Windows will not
  make one));
  `known_hosts::certificates` unit test (fingerprint form);
  `HostKeyCheck.test.ts` (the certificate and CA-file cards). Support:
  `tests/support/tls.rs` (rcgen at run time), `TestTelnetServer::start_tls`
  / `start_tls_on` and `handshakes()`. Smoke: the example server's
  `--telnet-tls` (22731, self-signed), the host editor's two rows, the
  card, Trust and remember, the session connected and not marked
  Unencrypted, the `known_certificates` line, no card the second time;
  then `--telnet-tls-ca` (22732, a device whose CA the server writes to
  `lab-ca.pem`), copied to the workspace as `Lab/lab-ca.pem`: the CA-file
  card (path, contents hash, `CN=enodix smoke lab CA` and its fingerprint,
  Cancel focused), Cancel ends with "CA file was not approved", Approve and
  remember connects and lands in `approvals.json`, no card next time,
  changed contents ask again.

## Proxies: SOCKS5 and HTTP CONNECT (#127, part 1)

- **Where.** `src/session/proxy.rs`: `ProxySetting::parse` (`off`,
  `socks5://host:port`, `http://host:port`, IPv6 in brackets, a trailing
  `/` allowed; refused: other schemes, `https://` with its own reason, a
  `user:pass@` (points at `proxy_login`, never echoes the login), no or
  bad port, a path), `ProxyAddress { kind: ProxyKind::Socks5|HttpConnect,
  host, port }` (`Display` = the setting as kept, never a login), `Proxy {
  address, login: Option<ProxyLogin> }`, `ProxyLogin { secret, username,
  password (private, `None` once forgotten) }` (`Debug` hides the
  password; `from_secret(name, "user:pass")` splits at the first colon),
  `ProxyFailure`, `PROXY_RULE`, and `connect(proxy, host, port, timeout)`
  (TCP to the proxy with `tcp::connect`, then the handshake, all inside
  the timeout). `SshTarget.proxy`, `TelnetTarget.proxy`,
  `SystemSshJumps.proxy`, `TunnelRequest.proxy`: the proxy of the **first
  hop** only. `ssh.rs`: `Hop.proxy` (set for the first jump host in
  `connect_jumps`, else for the device when there are no jump hosts);
  `connect_jumps`, `open_jump_chain` and `open_jump_chain_unattended` take
  `proxy`; `connect_and_log_in` uses `proxy::connect` in place of
  `tcp::connect`, its `Progress` starting at `ConnectStage::Proxy`.
  Telnet's `open` (no jump hosts) likewise; keepalive is set on the socket
  to the proxy. Tunnels key their shared chains by the jump hosts' names
  and the proxy (`chain_key`).
- **Which setting counts.** The **first hop's** own effective `proxy`
  and `proxy_login` (`Workspace::first_hop`: the first jump host, else the
  host itself; also when the chain is broken): a proxy set on a jump host
  (or its folder) carries every host behind it, and a host behind a jump
  host that sets another proxy still goes through the jump host's (or
  none). Quick connect through a picked jump host uses the first hop of
  that host's chain (`quick::jumps` → `Profiles::proxy`).
  `ResolvedHost::ssh_target_with` and `telnet_target` set the host's own
  proxy without a login (right only without jump hosts: every
  connecting path overrides it); `Profiles::proxy_of`
  (in `profile_target`, `prompted_target`, `telnet_target` (so raw),
  `asked_session`, `system_ssh_host`, `tunnel::request`) adds the login
  from the secret `proxy_login` names (`store.get_secret` under the scope,
  refused while the folder is not approved; a missing secret or one
  without `user:pass` is `ProfileError::Invalid`, never echoing the
  value). The system ssh tab with a proxy and no jump host is refused in
  `system_ssh_host`: the client is not taken through a proxy.
- **Name resolution.** Only the proxy's own name is resolved here. SOCKS5
  sends the host as written (type 3, a name; types 1 and 4 for an address
  literal); HTTP sends `CONNECT host:port` with `Host:` (IPv6 bracketed)
  and reads the response head a byte at a time up to the blank line (at
  most 16 KiB), so nothing the device sends after it is taken.
- **Errors.** `OpenError::Proxy { proxy, failure }`, "the proxy <url>
  <failure>": `NameNotResolved`, `Unreachable`, `Refused` (its port),
  `LoginRefused { secret }` (SOCKS5 status not 0, HTTP 407 with a login),
  `LoginNeeded` (SOCKS5 asks for method 2 or answers 0xFF without one;
  407 without a login), `LoginDropped { secret }` (forgotten at a vault
  lock, nothing sent), `LoginUnusable` (over 255 bytes for SOCKS5, a colon
  in an HTTP username), `TargetFailed { host, port, reason }` (SOCKS5
  reply codes 1 to 8 in words; an HTTP status other than 2xx and 407, with
  its reason), `BadReply { kind, reason }` (not SOCKS version 5, not
  `HTTP/1.x`), `Closed`. `ProxyFailure::allows_auto_reconnect`: not for
  the login ones nor a bad reply. A timeout is `TimedOut { stage:
  ConnectStage::Proxy { proxy, host, port } }` ("no connection to h port p
  through the proxy <url>"), with its own advice; auto reconnect allowed.
  Behind jump hosts the failure is wrapped in the first one's
  `OpenError::JumpHost`.
- **Secrets.** The password is zeroized in the SOCKS5 request and the
  Basic header once sent; `SessionTarget::wipe`, `forget_secrets` and
  `holds_secret`, and `TelnetTarget`'s, cover the proxy login
  (`SessionTarget::proxy_login`, `SystemSshTarget::proxy_mut`); a
  forgotten one fails with `LoginDropped` before connecting. Reconnects of
  workspace hosts read the secret again (`host_session`).
- **Record.** `SessionRecord.proxy` (`proxy` in the JSON): `for_host`
  gives the first hop's proxy from the workspace; the shell then sets it
  from the target it actually opens (`SessionRecord::through(&target)`,
  `SessionTarget::proxy()`), in `host_made`, quick SSH and telnet, and the
  system ssh tab. The header (`TerminalSession`) shows
  `session.record.proxy`, never the settings.
- **#93 (moved logins).** `LoginPlace.via` (the proxy URL, serde-optional,
  compared by `same` ignoring case; kept in `login-places.json` as `via`)
  is set on the **first hop's** leg only (`Profiles::legs`): adding,
  changing or dropping the proxy in front of a login that sends a secret
  (an SSH password or enable secret, a telnet or serial login answered
  from the profile) waits for `accept_address` like a new address. A proxy
  login is its own leg, `LoginWay::Proxy` (`Profiles::proxy_leg`): the
  secret's name with the proxy URL and port as its place, kept by the
  secret's name (`kept_key`: as an SSH place of `proxy login <name>`, so
  older versions still read the file), so the same secret going to another
  proxy from whichever host waits. Added to `legs` whenever jump hosts are
  settled (`jump_hosts`, `profile_target`, `waiting`, `accept_address`),
  and checked again in `proxy_of` itself (`settle_legs`). The reconnect
  check (`origin.rs` `reached`) puts the proxy in the first hop's place
  too. The text: "r1 was 10.0.0.1 directly and is now 10.0.0.1 through
  the proxy <url>", "the proxy login <secret> went to the proxy <a> and
  would now go to the proxy <b>" (mirrored in `credentials.ts`
  `addressChangeText`). The first use of a host or secret is kept without
  asking, as for profiles.
- **Scripts.** `tunnel::plan` tunnels an SSH host with a proxy and no jump
  host (`TunnelRequest.jump_hosts` empty, `proxy` set): no chain is
  connected beforehand, and each accepted connection goes through
  `connect_through_proxy` (`proxy::connect`, now `pub(crate)`) to the
  device, then `pump_socket` (`copy_bidirectional`). A telnet or raw host
  with a proxy is `Refused` ("reached over telnet through a proxy, and
  only SSH is tunnelled"). `behind_jump_hosts` lists proxied hosts. Chains
  are keyed by jump hosts, proxy and proxy login secret. The export's
  `ExportedHost.proxy` is the first hop's proxy (never a login; `None` for
  serial); the bridge's `behind` counts an SSH host with `proxy`, and
  `_behind_any` a telnet or raw one, so neither is connected directly
  (`enrich.py` refuses an untunnelled one too).
- **Safety choice.** Both kinds send the proxy login in the clear (RFC
  1929, Basic): documented in `docs/trust.md` "Proxies" and the editor's
  note instead of asking before an `http://` one (SOCKS5 is no better, and
  no TLS to the proxy is offered). The RFC 1929 reply's version byte must
  be 1. The password is a `Zeroizing<String>`, so every copy is wiped when
  dropped.
- **Not done (later).** HTTPS proxies; CSV import does not read `proxy`
  or `proxy_command`; the SSH config import still leaves `ProxyCommand`
  out (its value is shell syntax). `proxy_command` is part 2, below.
- **Tests.** `tests/proxies.rs`: SSH through SOCKS5 and HTTP with the
  device's name resolvable only at the proxy (and the record's proxy),
  telnet through SOCKS5, the login from a named secret through each kind
  (not in the target's `Debug`), a wrong login (`LoginRefused`, no auto
  reconnect, the value not in the message) and none (`LoginNeeded`, the
  device never reached), a missing or malformed secret refused before
  connecting, a refused target through each kind and a refused proxy, an
  SSH server taken for a SOCKS5 proxy (`BadReply`), a silent proxy timing
  out at `ConnectStage::Proxy`, a jump host behind an HTTP proxy with a
  login (the proxy asked only for the bastion), `proxy: off` under a
  folder's proxy, a file connection, a snippet job and a script tunnel
  through the jump host's proxy, the first jump host's own proxy winning
  over the host's (and the record's proxy from the target), a script
  tunnel through a proxy alone (telnet refused; the export's `proxy`), a
  proxy added or changed before a saved password asking first (nothing
  sent), the same for a telnet login answered from the profile, a proxy
  login going to another proxy from another host asking first (the tunnel
  refused too), the setting's parsing and its workspace problems,
  and `write_host` checking and writing it. Python: `test_tunnels.py`
  `ProxyTunnels` (a Python SOCKS5 proxy; Netmiko through the tunnel, the
  device's name resolved at the proxy; a telnet host refused). Support:
  `tests/support/proxies.rs` (`TestProxy::socks5()` / `http()`,
  `require_login`, `name(name, port)` resolving at the proxy only, `url()`,
  `asked()` with the target, `by_name` and the login, `connections()`).
  Interface: `SettingsPanel.test.ts` (the inherited chip and its origin,
  bad values refused before saving, good ones saved, the secret names
  offered, `proxyOf`, `addressChangeText` with a proxy). Smoke: in `telnet`, a SOCKS5 proxy written in
  `smoke.mjs` (node `net`) carries `Lab/console-sw.yaml` at the name
  `console-sw.proxy.smoke`: `[data-details-proxy]`, the editor's
  `[name=setting-proxy]`, `[data-session-proxy]` "via proxy <url>", and the
  proxy asked for that name; the editor's `[data-setting=proxy]` and
  `[data-setting=proxy_login]` are in the list of connection settings.

## Proxy commands (#127, part 2)

- **Where.** `src/session/proxy_command.rs`. `ProxyCommandSpec::parse`
  (words split on whitespace, `"…"` / `'…'` kept whole with no escapes;
  refused: empty, control characters, `REFUSED` = ``| & ; < > ( ) $ ` ^ !``
  anywhere, an unclosed quote, `%` in the program, a relative path with a
  separator, a `%` other than `%h %p %r %%`; `PROXY_COMMAND_RULE`).
  `substitute(host, port, user)` keeps each `%x` inside its own argument
  and allows only plain ASCII from a list (`allowed_in`: a host
  `[A-Za-z0-9._:\[\]-]`, a port digits, a user `[A-Za-z0-9._@-]`), so no
  fullwidth quote or dash reaches a program that Windows' best-fit
  conversion would turn into `"` or `-` ("WorstFit"; unit test with
  U+FF02, U+FF0D, U+2212); an empty value and one that starts an argument
  with `-` are refused. `%r` is `None` in a tunnel with no jump host
  (refused there if used). `resolve_program`: an absolute path as is,
  else the `PATH`'s absolute folders (with `PATHEXT` on Windows), never
  the current folder. `refuse_program` (after resolving, symbolic links
  followed): a `.bat` or `.cmd` (run through `cmd.exe`), and a program
  under `ProxyCommand.refused_folders`, which `Profiles::proxy_of` sets to
  `Workspace::folders_it_controls()` (the root and the suggested
  `log_folder`).
- **Types.** `Proxy` is an enum: `Server { address, login }` or
  `Command(ProxyCommand { spec, approvals, answers })` (`PartialEq` on the
  spec only); `Proxy::address()`, `login()`, `login_mut()`, `as_command()`,
  `command_mut()`. `ProxyRoute { Server(ProxyAddress), Command(spec) }`
  (`ResolvedHost::proxy_route()`, `Display` "command <spec>", what the
  record, the export, #93's `via` and the header show). `proxy::open`
  gives `Carried { Tcp, Command(CommandStream) }`; `open_unattended`
  (tunnels, re-exported as `open_first_hop_unattended`) asks nobody.
- **Setting.** `proxy_command` on hosts and folders (`settings.rs`
  `read_proxy_command`, `checked`, `apply_settings`; in both key orders).
  One file with `proxy` and `proxy_command` is refused (`both_proxies`),
  at read and at write. Between levels the nearer of the two counts
  (`resolve`): a host's `proxy: off` clears a folder's command, and a
  host's command hides a folder's proxy. `EffectiveSettings.proxy_command`.
- **Approval.** `Approvals::proxy_command_approved` / `approve_proxy_command`
  (`proxyCommands` in `approvals.json`), keyed by `ProxyCommandKey {
  program: resolved full path, sha256: "SHA256:" + the file's hash
  (upper-case hex, colon separated, as `CaFileKey`; an older entry without
  one reads as `""` and asks again), args: as written, files:
  `Vec<ArgumentFile { path, sha256 }>` }`. Text checks first, with no
  file I/O (round 4 of the review: a UNC lookup sends the NTLM hash):
  `is_network_path` (`\\`, `//`, `\/`, `/\` at the start: also `\\?\UNC`
  and `\\.\`) refuses the program in `parse`, `resolve_program` and
  `open`; `arg_paths(arg)` (also in `parse`, so such a setting is a
  workspace problem and the host is not loaded) splits an argument into
  pieces at `=`, `@`, `,` and a `:` that is not a drive colon, skips a
  `scheme://` URL to the next `,` (`url_scheme`; a `file:` URL is
  refused), strips leading `-` and one glued option letter, and refuses a
  piece that is a network path, starts with `~`, or holds a separator
  without being absolute ("write it as an absolute path", naming `~` and,
  on Windows, `NUL` for `/dev/null`), or an absolute one naming a Windows
  device (`device_name`: `CON PRN AUX NUL COM0-9 LPT0-9 CONIN$ CONOUT$`,
  superscript digits too, any extension; Windows only); it returns the
  absolute pieces. `refuse_program_text` does the network, device and
  drive-relative (`:` in a program that is not absolute: `C:relay`,
  `C:COM1`) checks for the program. The smoke's changed-command step waits
  for live reload to show `--again` in the details before opening (it once
  opened the still-approved command, a race), and `askedToRun` fails at
  once if the relay starts before the card. Refused folders that are network or device
  paths (a workspace `log_folder` of `\\server\s`) are kept as text by
  `app_folder` (`text_only`), never canonicalized; `inside` compares
  `comparable` text a whole folder at a time (`\\?\UNC\x` read as
  `\\x`). `file_hash(path, limit)` refuses a file over `MAX_NAMED_FILE`
  (16 MiB, argument files) or `MAX_PROGRAM` (512 MiB), by its length and
  again while reading; only `is_file()` paths are hashed (no devices,
  pipes). Known false refusals (documented in the user guide, with the
  wrap-in-a-script workaround): `pod/%h`, a CIDR, `host:x/y` (`host:/x`
  on Windows), `~/...`. A drive colon (Windows only) is one letter alone
  at the piece's start or after `-X`; elsewhere every `:` cuts, so
  `--config:/etc/x` names `/etc/x` on Unix. The drive-relative program
  check is Windows only too. Words (`user@bastion`, `%h:%p`, `[%h]:%p`, `a,b`,
  `proxy:1080`, `TCP:%h:%p`, `portNumber=%p`) give nothing. `fingerprint`
  (blocking thread) then hashes the program, refuses an argument in which
  a refused folder appears as a whole folder (`holds_folder`: the match
  must be followed by `/` or the end; `comparable`: `/` for `\`, no
  `\\?\`, lower case on Windows; as written and as its real path), and
  for each absolute piece: one under the refused folders (`real_path`:
  symbolic links followed, a missing file placed under its deepest
  existing folder; `inside` uses `app_folder`, so a folder not made yet
  still counts) is `CommandRefused`, an existing file is hashed into
  `files`. The child starts in `working_folder` (home; if home is inside
  the refused folders, the temporary folder on Windows and an error on
  Unix, where `/tmp` is shared; `Command::current_dir`), never the app's
  current folder. Run before the lookup and again just
  before `start`: a mismatch is `CommandRefused` ("changed since it was
  checked"), nothing run. A file the command rewrites each run asks each
  time (the smoke relay is given its folder, not its log). `open` checks
  the
  kept approvals, then the tab's answers (`TabAnswers`, in the manager's
  `Entry.proxy_answers`, so they survive reconnects of the tab), then asks
  through the host-key asker with a `HostKeyQuestion` whose `key` is
  `{ algorithm: "proxy command", fingerprint: program }` and
  `proxy_command: Some(ProxyCommandQuestion { command, program, sha256,
  args, argv })`: `TrustOnce` runs it for the tab, `TrustAndRemember` approves
  it, `Cancel` is kept as a refusal for the tab (`CommandDenied`). No
  asker, or no answer: `CommandNotApproved`. The manager's `start` gives
  the target's command the manager's approvals and the entry's answers;
  `Profiles::proxy_of` gives it the profiles' approvals (`with_approvals`;
  the CLI's `tunnel` and `run` set it from the data folder). A job's asker
  refuses the question (`job/run.rs` `host_key_refused`: "a job never
  approves one"). `quick::jumps` refuses a jump host with a command.
  `system_ssh_host` refuses one with no jump host (OpenSSH would run
  `ProxyCommand` through the shell); behind jump hosts the app's chain
  carries it.
- **Process.** `start` spawns through `crate::process::start` (job object
  with kill-on-close and no window on Windows; `setsid` plus the keeper on
  Unix), `python::leave_the_bundle`, three pipes. `keep_stderr` reads
  stderr to its end, keeping `MAX_STDERR` (4 KiB). `open` waits `SETTLE`
  (1 s) for the first output: EOF means it failed (`CommandFailed {
  status, stderr }`, after up to `END_GRACE` for stderr), a timeout hands
  the stream on. `CommandStream` and `CommandGuard` share an `Owner`
  (the `Tree`); the first of the stream's drop or shutdown and the
  guard's drop ends the tree on a blocking thread (`Tree::stop`, then
  wait: no zombies). The guard is what ends it with the session: russh's
  reader keeps the stream while the command keeps its stdout open, so
  `ssh.rs` threads `CommandGuard` out of `connect_and_log_in` → `connect`
  → `connect_jumps` / `connect_device` into `Shell` (held by `run` to its
  end), `Connected` (files) and `JumpConnections` (tunnels, telnet and the
  system ssh tab behind jump hosts). Telnet with no jump host owns the
  stream itself. A connect timeout drops the future and the guard with it.
  A handshake that ends with `ClosedBeforeLogin` or `Connect(_)` while a
  command was carrying it asks `CommandWatch::failure()`, and reports
  `OpenError::Proxy { proxy: "command …", failure: CommandFailed }` with
  the stderr when the command ended or wrote to stderr.
- **#93.** `LoginPlace.via` is `command <spec>` for a command route, so a
  stored password first going through a new command waits like a new
  proxy. The text: "… through the proxy command <spec>".
- **Tests.** `tests/proxy_command.rs` with the relay binary
  `tests/support/relay_command.rs` (`[[bin]] enodix-test-relay`, run via
  `CARGO_BIN_EXE_enodix-test-relay`; `--pid-file`, `--args-file`,
  `--cwd-file` (the folder it started in, outside the app's),
  `--note`, `--fail CODE`, `--linger`): refused never runs (no pid file),
  unattended (file connection, tunnel) never runs, approved carries SSH,
  Run once for the tab and Always run kept, a changed command asks again,
  stderr in the error, ended with the session (`--linger`) and at the
  connect timeout, a tunnel through it, a changed command before a saved
  password asks first, quick connections refuse it, metacharacters and
  the nearer-setting rule, a program replaced at its approved path asking
  again (and refused unattended, nothing started), a program inside the
  workspace refused though approved, an argument naming a workspace file
  (existing, after `=`, or not yet made) refused, a script outside the
  workspace changed after Always run asking again (refused unattended),
  UNC programs and arguments and relative paths refused when the workspace
  is read (fast, on a `.invalid` host). Unit tests in `proxy_command.rs`
  for parsing, substitution (the ASCII allowlist), batch files, the
  workspace's folders (component boundary), `arg_paths` (allowed words,
  relative and network paths, URLs) and the working folder. Interface: `HostKeyCheck.test.ts` (the card),
  `SettingsPanel.test.ts` (the field, `proxyCommandProblem`, `proxyOf`,
  `addressChangeText`).
- **Markers.** The card: `[data-proxy-command]` on the host-key card
  (aria-label "Proxy command"), `[data-proxy-command-scope]` (Always run
  covers the command for every host, unattended uses included),
  `[data-proxy-command-program]`, `[data-proxy-command-sha256]`,
  `[data-proxy-command-args]` (an `ol`, or "none"),
  `[data-proxy-command-arg]` each argument as it will run,
  `[data-proxy-command-setting]` the setting as written; buttons
  `[data-decision=cancel]` (focused), `trustOnce` "Run once",
  `trustAndRemember` "Always run". The editor row
  `[data-setting=proxy_command]`, `[name=setting-proxy_command]`,
  `[data-setting-error=proxy_command]`. `[data-details-proxy]` and
  `[data-session-proxy]` show "command <spec>".
- **Smoke.** In `telnet`, after the SOCKS5 step: a Node relay script
  (`process.execPath` plus a script in a temp folder that logs its
  starts) as `Lab/console-sw.yaml`'s `proxy_command`; the details and the
  editor show it; the card shows the program and arguments with Cancel
  focused; Cancel ends with "was not run" and nothing started; Always run
  reaches the login prompt and lands in `approvals.json`; no card next
  time; a changed command asks again.
