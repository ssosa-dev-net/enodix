//! The managers' own command line clients: which program is run, with which
//! arguments, and what its answer means.
//!
//! The argument lists and the phrases of the errors are from the official
//! documentation and sources, not from runs of the real clients: 1Password
//! CLI 2 (its reference, December 2026), Bitwarden CLI 2026.11.2, HashiCorp
//! Vault 2.2.3 and `pass` 1.7.4. The program is started directly,
//! never through a shell, with no input, no window and no terminal, in the
//! user's home folder, and held with every process it starts
//! ([`crate::process::Tree`]).

use std::collections::BTreeMap;
use std::ffi::{OsStr, OsString};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use zeroize::{Zeroize, Zeroizing};

use super::{FailureReason, SecretManager, SecretReference, SecretValueOrReason};
use crate::credentials::SecretValue;
use crate::session::{
    is_program, leads_inside, refuse_program, refuse_program_text, search_path, working_folder,
};

/// The most of a client's standard output that is read. A Bitwarden item is
/// read whole for a custom field of it.
const MAX_OUTPUT: usize = 1024 * 1024;
/// The most of its standard error that is looked at.
const MAX_ERROR: usize = 16 * 1024;
/// The longest secret accepted, in bytes.
const MAX_SECRET: usize = 8 * 1024;
/// How long the rest of the output is waited for once the client ended: a
/// process it left behind may hold it open.
const OUTPUT_GRACE: Duration = Duration::from_secs(2);
/// How often the client is looked at.
const POLL: Duration = Duration::from_millis(15);

/// Which program is run for each manager: the one the user set in the
/// preferences of this computer, else the first of its name in the folders
/// of the `PATH`.
#[derive(Debug, Clone, Default)]
pub struct SecretPrograms {
    path: OsString,
    set: BTreeMap<SecretManager, PathBuf>,
}

/// A manager's client on this computer, for the preferences.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ManagerProgram {
    pub manager: SecretManager,
    pub title: String,
    /// The name it is looked for by.
    pub program: String,
    /// The user chose the program.
    pub chosen: bool,
    /// The full path that is run, when there is one.
    pub path: Option<PathBuf>,
    /// Why none is.
    pub problem: Option<String>,
}

impl SecretPrograms {
    /// The clients on this user's `PATH`.
    pub fn of_this_computer() -> Self {
        Self::in_path(std::env::var_os("PATH").unwrap_or_default())
    }

    /// The clients in the folders of `path` (written as a `PATH` is), and
    /// nowhere else.
    pub fn in_path(path: impl Into<OsString>) -> Self {
        Self {
            path: path.into(),
            set: BTreeMap::new(),
        }
    }

    /// These, with the full paths the user `set` in place of the ones on
    /// the `PATH`.
    pub fn with_set(mut self, set: BTreeMap<SecretManager, PathBuf>) -> Self {
        self.set = set;
        self
    }

    /// What is run for each manager, as it is now.
    pub fn list(&self) -> Vec<ManagerProgram> {
        SecretManager::ALL
            .into_iter()
            .map(|manager| {
                let found = self.resolve(manager, &[]);
                let (path, problem) = match found {
                    Ok(path) => (Some(path), None),
                    Err(FailureReason::ProgramRefused { why }) => (None, Some(why)),
                    Err(reason) => (None, Some(reason.told(manager))),
                };
                ManagerProgram {
                    manager,
                    title: manager.title().to_owned(),
                    program: manager.program().to_owned(),
                    chosen: self.set.contains_key(&manager),
                    path,
                    problem,
                }
            })
            .collect()
    }

    /// Why `path` cannot be set as a manager's client, if it cannot.
    pub fn check(path: &Path) -> Result<(), String> {
        usable(path, &[])
    }

    /// The folders the clients are looked for in, as a `PATH`.
    pub(super) fn path(&self) -> &OsStr {
        &self.path
    }

    /// The full path of `manager`'s client, never one in a folder of
    /// `refused` (the workspace's).
    pub(super) fn resolve(
        &self,
        manager: SecretManager,
        refused: &[PathBuf],
    ) -> Result<PathBuf, FailureReason> {
        let refuse = |why| FailureReason::ProgramRefused { why };
        if let Some(set) = self.set.get(&manager) {
            usable(set, refused).map_err(refuse)?;
            return Ok(set.clone());
        }
        let name = manager.program();
        let mut batch = None;
        for folder in std::env::split_paths(&self.path) {
            // The current folder, and one relative to it, are never looked
            // in; nor is a network one, which looking would log in to.
            if !folder.is_absolute() || refuse_program_text(&folder.display().to_string()).is_err()
            {
                continue;
            }
            if cfg!(windows) {
                let candidate = folder.join(format!("{name}.exe"));
                if is_program(&candidate) {
                    refuse_program(&candidate, refused).map_err(refuse)?;
                    return Ok(candidate);
                }
                batch = batch.or_else(|| {
                    ["cmd", "bat"]
                        .into_iter()
                        .map(|extension| folder.join(format!("{name}.{extension}")))
                        .find(|candidate| is_program(candidate))
                });
            } else {
                let candidate = folder.join(name);
                if is_program(&candidate) {
                    refuse_program(&candidate, refused).map_err(refuse)?;
                    return Ok(candidate);
                }
            }
        }
        match batch {
            Some(batch) => Err(refuse(format!(
                "{} is a batch file, which Windows runs through a shell. Install the client's own program ({name}.exe)",
                batch.display()
            ))),
            None => Err(FailureReason::NotInstalled),
        }
    }
}

/// Why the program at `path`, set by the user, is not run.
fn usable(path: &Path, refused: &[PathBuf]) -> Result<(), String> {
    let text = path.display().to_string();
    refuse_program_text(&text)?;
    if !path.is_absolute() {
        return Err(format!("{text} is not a full path"));
    }
    if !is_program(path) {
        return Err(format!("{text} does not exist, or is not a program"));
    }
    refuse_program(path, refused)?;
    let exe = path
        .extension()
        .is_some_and(|extension| extension.eq_ignore_ascii_case("exe"));
    if cfg!(windows) && !exe {
        return Err(format!("{text} is not an .exe program"));
    }
    Ok(())
}

/// The arguments that read `reference`, a fixed list per manager. What the
/// user wrote is always one argument of its own, or the value of an option
/// written with `=`; [`SecretReference::checked`] refused a leading dash.
pub(super) fn arguments(reference: &SecretReference) -> Vec<String> {
    let owned = |arguments: &[&str]| arguments.iter().map(|a| (*a).to_owned()).collect();
    match reference {
        SecretReference::OnePassword { reference, account } => {
            let mut arguments: Vec<String> = owned(&["read", "--no-newline"]);
            if let Some(account) = account {
                arguments.push(format!("--account={account}"));
            }
            arguments.push(reference.clone());
            arguments
        }
        SecretReference::Bitwarden { item, .. } => {
            // The whole item, whatever the field: its name says which one
            // was found ([`bitwarden_field`]).
            owned(&["get", "item", item, "--nointeraction", "--raw"])
        }
        SecretReference::Vault { path, field } => {
            owned(&["kv", "get", &format!("-field={field}"), path])
        }
        SecretReference::Pass { entry } => owned(&["show", entry]),
    }
}

/// Settings that name data of a client's own, which no program runs: the
/// one kind of variable that may lead into the workspace's folders.
const DATA_SETTINGS: [&str; 7] = [
    "PASSWORD_STORE_DIR",
    "SSL_CERT_DIR",
    "SSL_CERT_FILE",
    "VAULT_CACERT",
    "VAULT_CAPATH",
    "VAULT_CLIENT_CERT",
    "VAULT_CLIENT_KEY",
];

/// Keeps what `command` runs in turn outside `refused` (the workspace's
/// folders), where whoever writes the workspace could put a program: `pass`
/// is a script that finds `gpg` and others by name, and each client loads
/// libraries and settings. The `PATH` (`path`, less what the bundle put
/// there) keeps only full paths outside them, and a variable that leads
/// into one goes ([`leads_inside`]), but for [`DATA_SETTINGS`].
fn stay_outside(command: &mut Command, path: &OsStr, refused: &[PathBuf]) {
    let is = |name: &OsStr, other: &str| {
        name.to_str().is_some_and(|name| {
            name == other || (cfg!(windows) && name.eq_ignore_ascii_case(other))
        })
    };
    let mut path = path.to_owned();
    // What `quiet_command` changed already.
    let changed: Vec<OsString> = command
        .get_envs()
        .map(|(name, value)| {
            if let Some(value) = value.filter(|_| is(name, "PATH")) {
                path = value.to_owned();
            }
            name.to_owned()
        })
        .collect();
    let mut left: Vec<(OsString, OsString)> = std::env::vars_os()
        .filter(|(name, _)| !changed.contains(name))
        .collect();
    left.extend(
        command
            .get_envs()
            .filter_map(|(name, value)| Some((name.to_owned(), value?.to_owned()))),
    );
    for (name, value) in left {
        let data = DATA_SETTINGS.iter().any(|setting| is(&name, setting));
        if !data && !is(&name, "PATH") && leads_inside(&value, refused) {
            command.env_remove(name);
        }
    }
    let mut folders = search_path(&path, refused);
    if folders.is_empty() && cfg!(unix) {
        // With no PATH at all a shell takes a list of its own, which may
        // hold the current folder.
        folders = vec!["/usr/bin".into(), "/bin".into()];
    }
    command.env("PATH", std::env::join_paths(folders).unwrap_or_default());
    // Windows' own search for a bare name otherwise starts in the current
    // folder.
    #[cfg(windows)]
    command.env("NoDefaultCurrentDirectoryInExePath", "1");
}

/// What of its environment a client does not get: settings that change the
/// form of its output.
fn left_out(manager: SecretManager) -> &'static [&'static str] {
    match manager {
        SecretManager::OnePassword => &["OP_FORMAT"],
        SecretManager::Bitwarden => &["BW_QUIET", "BW_RESPONSE", "BW_PRETTY", "BW_CLEANEXIT"],
        SecretManager::Vault => &["VAULT_FORMAT"],
        SecretManager::Pass => &[],
    }
}

/// What a client wrote to one of its outputs, up to a size; wiped when
/// dropped.
struct Capture {
    /// The bytes, in a buffer that never grows, and whether there were more.
    kept: Mutex<(Zeroizing<Vec<u8>>, bool)>,
}

impl Capture {
    fn start(
        mut from: impl Read + Send + 'static,
        most: usize,
    ) -> std::io::Result<(Arc<Self>, thread::JoinHandle<()>)> {
        let capture = Arc::new(Self {
            kept: Mutex::new((Zeroizing::new(Vec::with_capacity(most)), false)),
        });
        let kept = capture.clone();
        let reader = thread::Builder::new()
            .name("secret manager output".into())
            .spawn(move || {
                let mut chunk = Zeroizing::new([0_u8; 4096]);
                loop {
                    let read = match from.read(&mut *chunk) {
                        Ok(0) => return,
                        Ok(read) => read,
                        Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
                        Err(_) => return,
                    };
                    let mut kept = kept.kept.lock().unwrap_or_else(PoisonError::into_inner);
                    let room = most - kept.0.len();
                    kept.0.extend_from_slice(&chunk[..read.min(room)]);
                    kept.1 |= read > room;
                }
            })?;
        Ok((capture, reader))
    }

    fn take(&self) -> (Zeroizing<Vec<u8>>, bool) {
        let mut kept = self.kept.lock().unwrap_or_else(PoisonError::into_inner);
        (std::mem::take(&mut kept.0), kept.1)
    }
}

/// Runs `program` for `reference` until it ends, `limit` passes or `stop`
/// is set (then it is ended, with what it started), and reads the secret.
/// It finds other programs in the folders of `path` ([`stay_outside`]).
#[allow(clippy::too_many_arguments)]
pub(super) fn run(
    program: &Path,
    path: &OsStr,
    reference: &SecretReference,
    refused: &[PathBuf],
    limit: Duration,
    unattended: bool,
    stop: &AtomicBool,
) -> SecretValueOrReason {
    let not_started = |why: String| FailureReason::NotStarted { why };
    let folder = working_folder(refused).map_err(not_started)?;
    let mut command = crate::python::quiet_command(program.as_os_str(), &plain(folder));
    command.args(arguments(reference));
    stay_outside(&mut command, path, refused);
    for name in left_out(reference.manager()) {
        command.env_remove(name);
    }
    if reference.manager() == SecretManager::Bitwarden {
        command.env("BW_NOINTERACTION", "true");
    }
    // The kind of error alone: some carry the command.
    let failed = |error: std::io::Error| not_started(error.kind().to_string());
    let mut tree = crate::process::start(&mut command).map_err(failed)?;
    let (Some(stdout), Some(stderr)) = (tree.child.stdout.take(), tree.child.stderr.take()) else {
        tree.stop();
        return Err(not_started("it has no output".into()));
    };
    let readers = Capture::start(stdout, MAX_OUTPUT)
        .and_then(|output| Ok((output, Capture::start(stderr, MAX_ERROR)?)));
    let ((output, output_read), (error, error_read)) = match readers {
        Ok(readers) => readers,
        Err(error) => {
            tree.stop();
            return Err(failed(error));
        }
    };

    let started = Instant::now();
    let status = loop {
        if stop.load(Ordering::SeqCst) {
            tree.stop();
            return Err(FailureReason::Stopped);
        }
        match tree.child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if started.elapsed() >= limit => {
                tree.stop();
                return Err(FailureReason::TimedOut {
                    seconds: limit.as_secs().max(1),
                    unattended,
                });
            }
            Ok(None) => thread::sleep(POLL),
            Err(error) => {
                tree.stop();
                return Err(failed(error));
            }
        }
    };
    let ended = Instant::now();
    while !(output_read.is_finished() && error_read.is_finished()) && ended.elapsed() < OUTPUT_GRACE
    {
        thread::sleep(Duration::from_millis(2));
    }
    // What it left behind goes.
    drop(tree);

    let (output, too_long) = output.take();
    let (error, _) = error.take();
    if !status.success() {
        return Err(meaning(reference, &error).unwrap_or(FailureReason::Ended {
            code: status.code(),
        }));
    }
    if too_long {
        return Err(FailureReason::TooLong);
    }
    secret_in(reference, &output)
}

/// `folder` without the `\\?\` a real path has on Windows, which not every
/// program takes as its current folder.
fn plain(folder: PathBuf) -> PathBuf {
    let text = folder.display().to_string();
    match text.strip_prefix(r"\\?\") {
        Some(rest) if cfg!(windows) && !rest.starts_with(r"UNC\") => PathBuf::from(rest),
        _ => folder,
    }
}

/// The secret in what a client that succeeded wrote.
fn secret_in(reference: &SecretReference, output: &[u8]) -> SecretValueOrReason {
    let text = std::str::from_utf8(output).map_err(|_| FailureReason::NotOneLine)?;
    match reference {
        SecretReference::Bitwarden { item, field } => {
            return bitwarden_field(text, item, field);
        }
        SecretReference::Pass { entry } => {
            // A folder of the store is listed, as a tree under its name.
            let mut lines = text.lines();
            let first = lines.next().unwrap_or_default();
            let tree = lines
                .next()
                .is_some_and(|line| ["├", "└", "|--", "`--"].iter().any(|t| line.starts_with(t)));
            if tree && first.trim_end_matches('/') == entry {
                return Err(nothing_at(reference));
            }
            return checked(first);
        }
        _ => {}
    }
    checked(text)
}

/// `text`, without the line break after it, as a secret.
fn checked(text: &str) -> SecretValueOrReason {
    let text = text
        .strip_suffix("\r\n")
        .or_else(|| text.strip_suffix('\n'))
        .unwrap_or(text);
    if text.is_empty() {
        return Err(FailureReason::Empty);
    }
    if text.len() > MAX_SECRET {
        return Err(FailureReason::TooLong);
    }
    if text.chars().any(char::is_control) {
        return Err(FailureReason::NotOneLine);
    }
    Ok(SecretValue::new(text))
}

/// The field `field` of the Bitwarden item `item`, as `bw get item` prints
/// it. The client looks for a name anywhere in its items, so what it found is
/// taken only if it has that id or that whole name, in any letter case.
fn bitwarden_field(text: &str, item: &str, field: &str) -> SecretValueOrReason {
    #[derive(Deserialize)]
    struct Item {
        id: Option<String>,
        name: Option<String>,
        login: Option<Login>,
        notes: Option<SecretValue>,
        #[serde(default)]
        fields: Option<Vec<Field>>,
    }
    #[derive(Deserialize)]
    struct Login {
        password: Option<SecretValue>,
    }
    #[derive(Deserialize)]
    struct Field {
        name: Option<String>,
        value: Option<SecretValue>,
    }
    let nothing = || FailureReason::NoSuchItem {
        reference: format!("{field} of {item}"),
    };
    let found: Item =
        serde_json::from_str(text).map_err(|_| FailureReason::Ended { code: Some(0) })?;
    let is_it = |found: &Option<String>| {
        found
            .as_deref()
            .is_some_and(|found| crate::names::same_trimmed_name(found, item))
    };
    if !is_it(&found.id) && !is_it(&found.name) {
        return Err(FailureReason::OtherItem {
            reference: item.to_owned(),
        });
    }
    let own = match field {
        "password" => Some(found.login.and_then(|login| login.password)),
        "notes" => Some(found.notes),
        _ => None,
    };
    if let Some(own) = own {
        return checked(own.ok_or(FailureReason::Empty)?.expose());
    }
    let mut named = found
        .fields
        .unwrap_or_default()
        .into_iter()
        .filter(|candidate| candidate.name.as_deref() == Some(field));
    let first = named.next().ok_or_else(nothing)?;
    if named.next().is_some() {
        return Err(FailureReason::SeveralItems {
            reference: format!("{field} of {item}"),
        });
    }
    checked(first.value.ok_or(FailureReason::Empty)?.expose())
}

fn nothing_at(reference: &SecretReference) -> FailureReason {
    FailureReason::NoSuchItem {
        reference: reference.to_string(),
    }
}

/// What a failed client's standard error says, when it holds a phrase known
/// for that manager. The text itself goes no further. A phrase the user's
/// own reference holds is not counted: a client repeats the reference.
fn meaning(reference: &SecretReference, error: &[u8]) -> Option<FailureReason> {
    let mut text = Zeroizing::new(String::from_utf8_lossy(error).into_owned());
    text.make_ascii_lowercase();
    let parts: Vec<String> = reference
        .parts()
        .iter()
        .map(|part| part.to_ascii_lowercase())
        .collect();
    let says = |phrases: &[&str]| {
        phrases
            .iter()
            .any(|phrase| text.contains(phrase) && !parts.iter().any(|part| part.contains(phrase)))
    };
    let at = || reference.to_string();
    let nothing = Some(nothing_at(reference));
    let found = match reference.manager() {
        SecretManager::OnePassword => {
            if says(&["more than one item matches", "more than one vault matches"]) {
                Some(FailureReason::SeveralItems { reference: at() })
            } else if says(&[
                "isn't an item",
                "isn't a vault",
                "isn't a field",
                "does not have a field",
                "doesn't have a field",
                "could not find item",
                "could not find field",
                "invalid secret reference",
            ]) {
                nothing
            } else if says(&["authorization prompt dismissed", "authorization denied"]) {
                Some(FailureReason::Declined)
            } else if says(&["authorization timeout"]) {
                Some(FailureReason::Unanswered)
            } else if says(&[
                "not currently signed in",
                "not signed in",
                "no accounts configured",
                "no account found",
                "session expired",
            ]) {
                Some(FailureReason::NotSignedIn)
            } else if says(&["app is locked"]) {
                Some(FailureReason::Locked)
            } else if says(&["dial tcp", "no such host", "network is unreachable"]) {
                Some(FailureReason::Unreachable)
            } else {
                None
            }
        }
        SecretManager::Bitwarden => {
            if says(&["more than one result was found"]) {
                Some(FailureReason::SeveralItems { reference: at() })
            } else if says(&[
                "not found.",
                "no password available for this login",
                "no notes available for this item",
            ]) {
                nothing
            } else if says(&["you are not logged in"]) {
                Some(FailureReason::NotSignedIn)
            } else if says(&["vault is locked"]) {
                Some(FailureReason::Locked)
            } else if says(&["econnrefused", "enotfound", "fetch failed"]) {
                Some(FailureReason::Unreachable)
            } else {
                None
            }
        }
        SecretManager::Vault => {
            if says(&["no value found at", "not present in secret"]) {
                nothing
            } else if says(&["vault is sealed"]) {
                Some(FailureReason::Locked)
            } else if says(&["missing client token", "invalid token"]) {
                Some(FailureReason::NotSignedIn)
            } else if says(&["permission denied"]) {
                Some(FailureReason::Forbidden { reference: at() })
            } else if says(&[
                "connection refused",
                "dial tcp",
                "no such host",
                "client.timeout exceeded",
                "http response to https client",
            ]) {
                Some(FailureReason::Unreachable)
            } else {
                None
            }
        }
        SecretManager::Pass => {
            if says(&["is not in the password store"]) {
                nothing
            } else if says(&["password store is empty"]) {
                Some(FailureReason::NotSignedIn)
            // gpg ends each of these with "decryption failed: No secret
            // key", so that line alone says nothing of why.
            } else if says(&["operation cancelled", "operation fully cancelled"]) {
                Some(FailureReason::Declined)
            } else if says(&["decryption failed: timeout"]) {
                Some(FailureReason::Unanswered)
            } else if says(&[
                "no pinentry",
                "no agent running",
                "inappropriate ioctl for device",
            ]) {
                Some(FailureReason::Locked)
            } else if says(&["bad passphrase", "no passphrase given"]) {
                Some(FailureReason::WrongPassphrase)
            } else if says(&["decryption failed", "no secret key"]) {
                Some(FailureReason::NotDecrypted { reference: at() })
            } else {
                None
            }
        }
    };
    text.zeroize();
    found
}
