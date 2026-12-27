# Rules every change keeps

What must stay true in the code, whatever a pull request changes. The review
of each pull request checks these
([Review of every pull request](releasing.md#review-of-every-pull-request-before-it-merges)).
How to build, test and send a change is in
[CONTRIBUTING.md](../../CONTRIBUTING.md).

## Where things go

- **Behaviour lives in the core**, `crates/core`. The Tauri shell
  (`src-tauri`) and the headless binary (`crates/cli`) are thin adapters over
  its public API, and the interface (`src`) only renders. The one exception is
  the Nornir mapping of the Python package (`python`).
- **The core runs on Windows and Linux.** Code for one system is behind
  `cfg(windows)`, `cfg(unix)` or `cfg(target_os = "linux")`.
- **The arguments and JSON output of `enodix-cli` are a contract**
  (`"format": 1`) that the Python package and people's scripts build on. If a
  breaking change cannot be avoided, `python/` changes with it.
- **The app's name is set in one place**, `productName` in
  `src-tauri/tauri.conf.json`. New code asks for it (the shell's `app_name`)
  and does not write it out.
- **Styles use the design tokens** of `src/app.css` and the colours of `src/themes.css`: no raw colours or
  spacing made up for one component.
- **New calls from the interface to the shell go in helpers** in `src/lib/*.ts`, not
  from a component directly.

## Sessions and logins

- **Whoever reads a session's output acknowledges it**
  (`SessionManager::acknowledge`), or reading from the device stops. The output
  goes to the interface over a Tauri `Channel`, never as events.
- **An SSH connection to a saved host starts from `Profiles::profile_target` or
  `Profiles::prompted_target`**, never from the host's address alone: they add
  its jump hosts and its proxy. A tab that runs the system's `ssh` client is
  the exception (`crates/core/src/session/system_ssh.rs`).
- **What an administrator can forbid asks the policy first**
  (`policy::in_force()`, `crates/core/src/policy.rs`): outdated algorithms, the
  update check, sessions and jobs that leave no log, and logins used from the
  keychain or saved there, today.
- **Secrets stay out of logs and error messages**, and out of environment
  variables, command lines and temporary files. This holds for passwords, keys
  and the approval the app hands out (`crates/cli` and `python` pass that on
  standard input). A script job's token in `ENODIX_AGENT_TOKEN` is only for
  asking the app with, and is no approval.
- **The Python package gives an SSH login only to a plugin that checks the host
  key**, and only when the app trusts a key for that host. The one way around
  it is `allow_unchecked_host_keys`, which the user sets. A host behind a proxy
  is never connected to directly instead.

## What is sent to a device

- **Every paste, and every snippet with text, goes through `pasteText`** in
  `src/lib/TerminalSession.svelte`, one sent by a key too. One for several
  sessions at once goes through `src/lib/groupPaste.ts`. That is where the
  questions about production hosts, several lines and guarded commands are
  asked.
- **A snippet with steps is run by the core** (`crates/core/src/steps.rs`),
  which has its own checks. Its lines are never sent any other way.
- **What a script sends to an open session is checked by the core** as a paste
  is (`crates/core/src/script_sessions.rs`).

## The shell

- **Each window may call the commands its page uses, and no others.** They are
  listed in `src-tauri/permissions/`, one file per kind of window, and a
  command in no list is refused everywhere. A new command goes in the list of
  each window that calls it; `src/lib/windowCommands.test.ts` names what is
  missing or no longer used. A check of the window's label in a command stays
  as a second one.
- **Every window is built by `pages::window`** (`src-tauri/src/pages.rs`), which
  keeps its page at the app's own address and lets it open no window.
- **What changes the workspace holds it, and what reads it does not.**
  `shell.hold_workspace()` is for a change, and for what no change may come in
  between of, such as reading a login and connecting with it. It waits for a
  change under way, whose files may be on a slow file server.
  `shell.workspace()` reads the workspace as the last finished change left
  it, and never waits.
- **Never take the workspace twice.** While a function holds it, it calls
  nothing that holds or reads it again: a second hold never returns, and a
  read would miss the change being made.
  `src-tauri/src/tests/workspace_lock.rs` looks for it.
- **No command holds the workspace on the main thread**, which draws the
  window. One that is not `async` and holds it is named in `RUN` in
  `src-tauri/src/in_order.rs`: those run one after another on a thread of
  their own, in the order the windows sent them. An `async` one that must
  find the edits sent before it done is named in `START`, and an `async` edit
  runs in `edit_off_main`, so that the app waits for it as it closes.
  `src-tauri/src/tests/in_order.rs` checks the first part. The second is for
  the review.
- **No command waits for a disk on the main thread** either: one that reads or
  writes a file, or goes through a folder, is named in `RUN`, or is `async` and
  does it in `off_app` or `off_main`. What it writes for the user (the
  preferences, a file they picked) it writes in `edit_off_main`. The tabs kept
  for the next start are written in the background, only as they were last
  (`kept_layouts.rs`).
- **An answer can come late.** The interface takes only the answer to what it
  asked last, and waits for `hostSavesDone()` and `preferencesSaved()` before
  it asks for something that goes by a host or a preference.

## Tests

- **They check what a user would see**, through the core's public API, with
  the servers of `crates/core/tests/support` and no mocks of internals.
- **They leave the computer alone**: not the user's SSH agent, not a real
  serial port, and in the keychain only entries under a random `enodix-test-`
  prefix. The containerlab suite, which you start yourself, may use the agent.
- **A changed or new screen has its steps in the smoke test**
  (`scripts/smoke.mjs`, its areas in `scripts/smoke/`), in the same pull
  request.

## Dependencies

- **`russh` and `russh-sftp` are pinned to exact versions** and move together,
  in a pull request of their own.
- **TLS is `rustls`.** Nothing that needs OpenSSL to build is added.
- **`python/constraints.txt` is written by `npm run python:pins`** from
  `python/constraints.in`, never by hand.

## Documents

- **A document or comment names only documents that are in the repository.**
  `npm run docs:check` fails otherwise.
- **The user guide follows the change**, `docs/guide/interface.md` too when a
  feature moves or is renamed.
