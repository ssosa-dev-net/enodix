# For an outside security reviewer

What somebody from outside the project needs before they look for holes in
enodix ([#77](https://github.com/ssosa-dev-net/enodix/issues/77)): who is
trusted with what, where to look first, and what is known already. No such
review has been done yet. [Before you hand it over](#before-you-hand-it-over),
at the end, is for the maintainer.

enodix is a terminal for network engineers, for Windows and Linux. It holds the
logins of routers and switches, opens sessions to them, and runs jobs on many at
once. A person uses it on their own computer; there is no server and no account.

The details are in [Where enodix keeps your passwords, and what it connects
to](../trust.md), written for users and checked against the code. This page is
the short way in. [SECURITY.md](../../SECURITY.md) says how to report a finding
in private.

## Who is trusted with what

| Who | What they may do | What must hold |
| --- | --- | --- |
| **The user** | Everything. | The app asks before what cannot be taken back, and says truthfully what it is about to do. |
| **An administrator** | Decides some settings for everybody, in a [policy file](../guide/policy.md). | The app and `enodix-cli` keep to it. It is no boundary against a user who runs another program. |
| **Other programs of the same user** | Treated as the user. They can read the keychain and drive the window. | Known and accepted. Two things still hold: a program outside a script job gets no login from the running app without a yes in the window, and the vault is unreadable while it is locked. The record of what was sent to devices is not signed, so such a program can rewrite it. |
| **Other users of the computer** | Nothing. | They cannot read the data folder, or reach the credential agent. A forward's or tunnel's port, while open, can be used by any of them; the user is told. |
| **The author of a workspace** (a shared folder, a git repository) | Describes hosts, jump hosts, snippets, jobs, platforms. **Not trusted**: a workspace is input from somebody else. | Nothing in it runs a program, sends a stored password to a new address, forwards an agent, opens a port or writes logs somewhere until the user approves that exact thing on this computer. What the user runs from it, such as a snippet or a script, does what it says. |
| **A device** | Shows text, sends files, asks for a login. **Not trusted.** | What it sends cannot run a program here, write outside the chosen folder, or fill the memory or the disk. It gets only the login set for it, and over SSH only after its host key was accepted. |
| **A jump host or proxy** | Carries the connection, and sees where it goes. | It cannot read or change an SSH or TLS session through it, nor get that device's login: it gets its own login only. Plain telnet and raw TCP it can read, the device's password included. |
| **Somebody on the network** | Reads and changes what is not encrypted: telnet, TFTP, FTP. | Once the host key or certificate is trusted, they can only break an SSH or TLS connection. At the first connection the user compares the fingerprint. |
| **A script the user runs** | Runs as the user. As a job, it gets the logins of that job's hosts and the named secrets of its workspace. | No other host's login from the app. A session only after the user ticks it, for that run, and through the same checks as a paste. |
| **A secret manager's client** (1Password, Vault and others) | Is run by the app and gives it a login. | The secret stays in memory for a short time, and is in no log or error message. |
| **GitHub, and who can publish a release** | Serve updates. | An installed copy takes only an update signed with the project's release key, or with the [spare key](spare-update-key.md) if the copy was built with one, whose signed version is the one offered. Whoever holds such a key can put code on the copies that trust it. |

What the app does not try to protect against is listed in [the trust
page](../trust.md#what-it-does-not-protect-against).

## Where to look first

In this order. All behaviour is in the core, `crates/core`; the window
(`src`), its shell (`src-tauri`) and `enodix-cli` (`crates/cli`) sit on top.

1. **What a workspace from somebody else can make the app do.** Every setting,
   and whether each approval covers all of what it lets happen.
   `crates/core/src/workspace`, `approvals`, `job`, `session/proxy_command.rs`,
   `session/remote_approval.rs`. A good first exercise is to write the worst workspace
   you can.
2. **The credential agent, the tokens of script jobs and script sessions.**
   `credentials/agent.rs`, `credentials/access.rs`, `script_sessions.rs`.
3. **What a device or a file can send.** Terminal text in the log writer, telnet
   options, XMODEM, YMODEM and ZMODEM, SFTP and SCP answers, `known_hosts`, YAML,
   and what the TFTP, SFTP and FTP servers receive (`serve`). Each parser has a
   fuzz target in `fuzz`, run every night; [CONTRIBUTING.md](../../CONTRIBUTING.md)
   says how. More targets and seeds are welcome.
4. **Host keys.** `known_hosts`, certificate authorities, revoked keys, and every
   way to connect where nobody watches: jobs, schedules, tunnels, `enodix-cli`.
   Also jump host logins that several sessions share
   (`session/shared_jumps.rs`), and the tunnels that log in to a device for a
   script (`tunnel/login.rs`, [their design](legacy-login.md)).
5. **Forwards, the policy file and the logs.** Remote forwards, which let a
   device reach something through this computer (`session/forward.rs`,
   `session/remote_approval.rs`); ways round the policy (`policy.rs`, `policy`);
   the hash chain of the logs and their copies in another folder or on a syslog
   server (`logging`).
6. **The vault and the keychain.** `credentials/vault.rs`, `keychain.rs`, the
   move of logins between them, and locking.
7. **Updates and releases.** `update.rs`, the updater set up in
   `src-tauri/src/lib.rs`, `.github/workflows/release.yml` and `distribute.yml`.
   [Making a release](releasing.md) and [Signed Linux
   packages](linux-repositories.md) describe them.
8. **From the page to the core.** The commands each window may call are listed in
   `src-tauri/permissions`. What could a page do that shows text from a device?
9. **`unsafe` code.** `grep -rl unsafe crates src-tauri` finds it. Most of it
   calls the operating system: the keychain, file permissions, processes, serial
   ports, security keys.
10. **The Python package.** `python`: which plugin gets a login, and only where
    the host key is checked.

[Rules every change keeps](rules.md) says what the code promises itself. A place
that breaks one is a finding.

## Known already

Read the issue before you spend time on one of these; it has the state of today.

| What | Issue |
| --- | --- |
| One key signs the updates of every installed copy. Copies newer than 0.9.0 also trust a [spare one](spare-update-key.md), never used by the workflow; 0.9.0 and older do not. Only an administrator can push the tag that starts a release, and the maintainer approves the jobs that sign. | [#175](https://github.com/ssosa-dev-net/enodix/issues/175) |
| The programs for Windows have no code signature, so Windows warns. | [#169](https://github.com/ssosa-dev-net/enodix/issues/169) |
| The Linux packages have no signature until the maintainer makes the key. | [#174](https://github.com/ssosa-dev-net/enodix/issues/174) |
| An RSA login key may still sign with SHA-1 on a device that offers nothing better. The app warns; a later release refuses. | [#497](https://github.com/ssosa-dev-net/enodix/issues/497) |
| WebView2, the engine of the window on Windows, was seen connecting to Microsoft. Perhaps crash reports: those are off now, but it is not yet confirmed that this ends it. | [#447](https://github.com/ssosa-dev-net/enodix/issues/447) |
| Suspicions to confirm, one of them about which SSH agent is forwarded on Windows. | [#543](https://github.com/ssosa-dev-net/enodix/issues/543) |
| The maintainer's account can merge although a check is red. | [#490](https://github.com/ssosa-dev-net/enodix/issues/490) |

And by choice: session logs, job results and config backups are plain files
([#154](https://github.com/ssosa-dev-net/enodix/issues/154)); the old SSH
algorithms can be turned on for one host ([Legacy
crypto](../guide/legacy-crypto.md)).

The project reviewed itself in November and December 2026. That does not count as
a look from outside. The closed issues labelled
[`security`](https://github.com/ssosa-dev-net/enodix/issues?q=is%3Aissue+label%3Asecurity)
say what was found and how it was fixed.

## Try it

`docs/demo-workspace` is a small made-up network to open.
`cargo run -p enodix-core --example test_ssh_server` starts an SSH server to
log in to, on your own computer only. [CONTRIBUTING.md](../../CONTRIBUTING.md)
says how to build and test. Please try nothing on devices or accounts that are
not yours.

## Before you hand it over

For the maintainer:

1. **Give them a released version, not `main`**: a tag, with the lab suite passed
   on that commit ([The release gate](releasing.md#the-release-gate)).
2. Go through the table above. Drop what is closed, and add open issues with the
   `security` label.
3. Agree on these in writing:
   - which version and which parts, and how many days;
   - that findings come in private first (`SECURITY.md`), and when they may be
     public;
   - a report that you may publish;
   - a second look after the fixes;
   - for each finding a test, or an input for a fuzz target, so that it stays
     fixed.
4. Afterwards, put the report's address, its date and the version here and in
   `ROADMAP.md`.
