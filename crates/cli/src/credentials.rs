//! `credentials` and `secret`: a host's login and a named secret, for
//! scripts. They come from the running app's credential agent when it can
//! answer, else from the store read here: the keychain, or the vault after
//! asking for the master password on the terminal (never from the command
//! line or the environment). Without a terminal, a vault is refused: a run
//! nobody attends cannot open it.
//!
//! Secrets go to stdout only, and the buffers that held them are wiped.
//!
//! The user's yes to the running app (#95) is proven by an approval the app
//! hands out with it. Run with [`APPROVAL_OPTION`], the binary reads the
//! approval it was given from the first line of its standard input and
//! prints the one the app hands out, if any, as the JSON's `approval`: the
//! Python package keeps it in memory and gives it to the next run. Without
//! it (by hand), every run is asked again.

use std::collections::BTreeSet;
use std::ffi::OsString;
use std::io::BufRead;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock, PoisonError};

use enodix_core::app_state::{resolved_path, same_folder};
use enodix_core::credentials::{
    vault_file, vault_missing, vault_record_file, AgentApproval, AgentEndpoint, AgentStore,
    CredentialStore, FolderKeychain, HostCredentials, KeychainStore, LoginPlaces, NamedSecret,
    ProfileError, Profiles, RemovedEntries, SecretLookups, SecretPrograms, Secrets, StoreError,
    Vault, VaultError, VaultStatus,
};
use enodix_core::data_folders::{name_in_use, NameFolders, NameInUse, FORMER_IDENTIFIERS};
use enodix_core::import::netbox::visible;
use enodix_core::inventory::Limit;
use enodix_core::job::script::ScriptTargets;
use enodix_core::preferences::Preferences;
use enodix_core::workspace::{HostId, Workspace};
use zeroize::Zeroize;

use crate::{confirmed, print, unknown_option, Failure, END_OF_OPTIONS, NAME};

/// The option, before the command, that reads the approval from standard
/// input and prints the one handed out (see the module).
pub const APPROVAL_OPTION: &str = "--approval-from-stdin";

/// The longest approval line read.
const MOST_APPROVAL: u64 = 4096;

/// What [`APPROVAL_OPTION`] read (`Some(None)`: the option, no approval
/// yet); unset without it.
static GIVEN_APPROVAL: OnceLock<Option<AgentApproval>> = OnceLock::new();

/// Reads the approval this run was given: the first line of standard
/// input (empty: none).
pub(crate) fn read_approval() -> Result<(), Failure> {
    let mut line = String::new();
    std::io::Read::take(std::io::stdin().lock(), MOST_APPROVAL)
        .read_line(&mut line)
        .map_err(|error| Failure::Error(format!("cannot read the approval: {error}")))?;
    let text = line.trim();
    let approval = (!text.is_empty()).then(|| AgentApproval::from_text(text));
    line.zeroize();
    GIVEN_APPROVAL
        .set(approval)
        .map_err(|_| Failure::Usage(format!("{APPROVAL_OPTION} given twice")))
}

/// The approval to print: the one the app handed out, if the run was asked
/// for it ([`APPROVAL_OPTION`]).
pub(crate) fn approval_to_print(store: &Opened) -> Option<AgentApproval> {
    GIVEN_APPROVAL.get()?;
    match store {
        Opened::Agent(agent) => agent.received_approval(),
        Opened::Here(_) => None,
    }
}

/// Where a command reads credentials from ([`open_store`]).
pub(crate) enum Opened {
    /// The running app.
    Agent(AgentStore),
    /// The keychain or the vault, read here.
    Here(Box<dyn CredentialStore>),
}

impl Opened {
    pub(crate) fn store(&self) -> &dyn CredentialStore {
        match self {
            Self::Agent(agent) => agent,
            Self::Here(store) => store.as_ref(),
        }
    }

    /// Who asks a secret manager for what a profile keeps there (#177):
    /// the running app, which shows who is asked, else the managers' own
    /// clients started here, said on stderr. What they give is held until
    /// this command is done with it. `unattended`: nobody is there to
    /// answer a manager that asks something.
    pub(crate) fn secret_lookups(&self, unattended: bool) -> Result<SecretLookups, Failure> {
        let lookups = match self {
            Self::Agent(agent) => agent.secret_lookups(),
            Self::Here(_) => {
                let set = Preferences::load(&data_folder()?).secret_programs();
                let programs = SecretPrograms::of_this_computer().with_set(set);
                let lookups = SecretLookups::new(programs);
                let said = Mutex::new(BTreeSet::new());
                lookups.on_change(move |waiting| {
                    let mut said = said.lock().unwrap_or_else(PoisonError::into_inner);
                    for lookup in waiting.iter().filter(|lookup| lookup.started) {
                        if said.insert(lookup.id) {
                            eprintln!(
                                "{NAME}: asking {} for {} of the profile {}",
                                visible(&lookup.title),
                                lookup.what,
                                visible(&lookup.profile)
                            );
                        }
                    }
                });
                if unattended {
                    lookups.unattended()
                } else {
                    lookups
                }
            }
        };
        Ok(lookups.for_job())
    }
}

/// The app's user-visible name, for messages.
pub const PRODUCT: &str = env!("ENODIX_PRODUCT_NAME");
/// The app's identifier: its data folder's name and its keychain entries'
/// prefix.
const IDENTIFIER: &str = env!("ENODIX_IDENTIFIER");
/// Overrides the per-user data folder, as for the app.
const DATA_DIR_VARIABLE: &str = "ENODIX_DATA_DIR";
/// Overrides the keychain entries' prefix (the tests' own, never the app's
/// real entries). Honoured with [`TEST_RUN_OPTION`] only.
const KEYCHAIN_PREFIX_VARIABLE: &str = "ENODIX_KEYCHAIN_PREFIX";
/// With [`KEYCHAIN_PREFIX_VARIABLE`], the prefixes that stand for the
/// app's former identifiers (#185), oldest first and separated by commas;
/// alone it is not read. Honoured with [`TEST_RUN_OPTION`] only.
const FORMER_KEYCHAIN_PREFIXES_VARIABLE: &str = "ENODIX_FORMER_KEYCHAIN_PREFIXES";
/// The option, before the command, that marks a test run (#98): only then
/// are [`KEYCHAIN_PREFIX_VARIABLE`] and [`FORMER_KEYCHAIN_PREFIXES_VARIABLE`]
/// honoured. A wrapper that sets them could otherwise point scripts at
/// keychain entries planted under another prefix. Without it they are
/// ignored, with a warning (`clear-keychain` refuses instead). The app's
/// `--smoke` is the same rule.
pub const TEST_RUN_OPTION: &str = "--test-run";
/// The keychain prefixes of a test run ([`read_test_variables`]); `None`
/// (or unset): the app's own.
static TEST_PREFIXES: OnceLock<Option<(String, Vec<String>)>> = OnceLock::new();
/// How many times a wrong master password may be typed.
const PASSWORD_ATTEMPTS: usize = 3;

/// `credentials <workspace> <host id>`, or the batched form
/// `credentials <workspace> --host <id>...` ([`hosts`], #395).
pub fn host(args: &[String]) -> Result<(), Failure> {
    if batched(args) {
        return hosts(args);
    }
    let [root, id] = two_arguments(args, "a host id")?;
    let workspace = open_workspace(root)?;
    let id = HostId::new(id.replace('\\', "/"));
    if workspace.resolve_host(&id).is_none() {
        return Err(Failure::Error(format!("there is no host {id}")));
    }
    if crate::job_scope(&workspace)?.is_some_and(|targets| !targets.allows(&id)) {
        return Err(Failure::Error(format!(
            "the host {id} is not among the hosts of the job this script runs in"
        )));
    }
    let store = open_store()?;
    // A password the host's address changed under is not handed out (#93).
    let places = login_places(&data_folder()?);
    let profile = Profiles::new(store.store(), &workspace)
        .for_command_line()
        .with_places(places)
        .with_secret_lookups(&store.secret_lookups(false)?)
        .host_profile(&id)
        .map_err(|error| Failure::Error(error.to_string()))?;
    print_secret(
        &HostCredentials::new(id, profile).checked_in(&workspace),
        approval_to_print(&store),
    )
}

/// Whether `args` are the batched form: a `--host` among the options.
fn batched(args: &[String]) -> bool {
    args.iter()
        .take_while(|arg| *arg != END_OF_OPTIONS)
        .any(|arg| crate::option_and_value(arg).0 == "--host")
}

/// One host's answer in the batched form: its login, or why it is refused.
#[derive(serde::Serialize)]
struct HostAnswer {
    host: HostId,
    login: Option<HostCredentials>,
    refused: Option<String>,
}

/// What the batched form prints (format 1).
#[derive(serde::Serialize)]
struct HostAnswers {
    format: u32,
    hosts: Vec<HostAnswer>,
}

/// `credentials <workspace> --host <id>...` (#395): each host's login,
/// checked for that host as `credentials <workspace> <host id>` checks it
/// (its own login place, way and profile, #343; its proxy, #344), in one
/// run: one store opened, one question in the app, one master password.
/// A host the check refuses is answered with the reason (`refused`), and
/// the others are still answered. An unknown host, one outside the script
/// job's, or a store that cannot be read fails the whole run (status 1)
/// before anything is printed.
fn hosts(args: &[String]) -> Result<(), Failure> {
    let ([root], limit) = crate::arguments_and_limit(args, ["workspace folder"])?;
    let Limit::Hosts(given) = limit else {
        return Err(Failure::Usage(
            "credentials takes --host only, not --folder or --filter".into(),
        ));
    };
    let workspace = open_workspace(root)?;
    let mut ids: Vec<HostId> = Vec::with_capacity(given.len());
    for id in given {
        let id = HostId::new(id.replace('\\', "/"));
        if !ids.contains(&id) {
            ids.push(id);
        }
    }
    let unknown: Vec<String> = ids
        .iter()
        .filter(|id| workspace.resolve_host(id).is_none())
        .map(ToString::to_string)
        .collect();
    if !unknown.is_empty() {
        return Err(Failure::Error(format!(
            "there is no host {}",
            unknown.join(", ")
        )));
    }
    if let Some(targets) = crate::job_scope(&workspace)? {
        let outside: Vec<String> = ids
            .iter()
            .filter(|id| !targets.allows(id))
            .map(ToString::to_string)
            .collect();
        match outside.as_slice() {
            [] => {}
            [one] => {
                return Err(Failure::Error(format!(
                    "the host {one} is not among the hosts of the job this script runs in"
                )))
            }
            _ => {
                return Err(Failure::Error(format!(
                    "the hosts {} are not among the hosts of the job this script runs in",
                    outside.join(", ")
                )))
            }
        }
    }
    let store = open_store()?;
    let places = login_places(&data_folder()?);
    let profiles = Profiles::new(store.store(), &workspace)
        .for_command_line()
        .with_places(places)
        .with_secret_lookups(&store.secret_lookups(false)?);
    let mut answers = HostAnswers {
        format: 1,
        hosts: Vec::with_capacity(ids.len()),
    };
    for id in ids {
        let answer = match profiles.host_profile(&id) {
            Ok(profile) => HostAnswer {
                login: Some(HostCredentials::new(id.clone(), profile).checked_in(&workspace)),
                host: id,
                refused: None,
            },
            // The store itself failed (the app said no, its vault locked):
            // no host's check, so nothing is answered, and nobody is asked
            // once per host.
            Err(error @ ProfileError::Store(_)) => return Err(Failure::Error(error.to_string())),
            Err(error) => HostAnswer {
                host: id,
                login: None,
                refused: Some(error.to_string()),
            },
        };
        answers.hosts.push(answer);
    }
    print_secret(&answers, approval_to_print(&store))
}

/// `secret <workspace> <name>`.
pub fn secret(args: &[String]) -> Result<(), Failure> {
    let [root, name] = two_arguments(args, "a secret name")?;
    let name = name.trim();
    let workspace = open_workspace(root)?;
    crate::job_scope(&workspace)?;
    let store = open_store()?;
    // Not for a folder the workspace's identifier was not approved at (#93).
    let places = login_places(&data_folder()?);
    let value = Secrets::new(store.store(), &workspace)
        .with_places(&places, &workspace)
        .get(name)
        .map_err(|error| Failure::Error(error.to_string()))?
        .ok_or_else(|| Failure::Error(format!("there is no secret called {name}")))?;
    print_secret(&NamedSecret::new(name, value), approval_to_print(&store))
}

/// `clear-keychain --yes`: removes every credential profile and named
/// secret this app keeps in the system keychain, of every workspace, under
/// its identifier and its former ones (#185), and says how many. With a data
/// folder given (`ENODIX_DATA_DIR`, #519) those that folder has of its own,
/// and nothing of the installed app's; else those of such folders stay. Without
/// `--yes` it says what it would remove, removes nothing and fails (status
/// 1). The uninstaller runs it with `--yes` when the app's data is deleted.
/// Neither the running app nor the vault is asked: the vault is a file in
/// the data folder, which goes with it.
pub fn clear_keychain(args: &[String]) -> Result<(), Failure> {
    let confirmed = confirmed(args)?;
    if ScriptTargets::from_environment().is_some() {
        return Err(Failure::Error(
            "this runs for a script job, and removes no saved logins".into(),
        ));
    }
    if let Some(reason) = KeychainStore::unavailable() {
        return print(&format!(
            "{PRODUCT} has no keychain here ({reason}): nothing removed\n"
        ));
    }
    let failed = |error: StoreError| Failure::Error(error.to_string());
    let (stores, folder) =
        keychains().map_err(|error| Failure::Error(format!("nothing was removed: {}", error.0)))?;
    let whose = folder.map_or_else(String::new, |folder| {
        format!(" (those of the data folder {})", folder.display())
    });
    if !confirmed {
        let mut found = RemovedEntries::default();
        for store in &stores {
            let of_store = store.count_all().map_err(failed)?;
            found.profiles += of_store.profiles;
            found.secrets += of_store.secrets;
        }
        return Err(Failure::Error(format!(
            "this would remove {} and {} from the keychain{whose}, of every workspace; nothing was removed: run it with --yes to remove them",
            counted(found.profiles, "credential profile"),
            counted(found.secrets, "named secret"),
        )));
    }
    let removed = KeychainStore::remove_all_of(&stores).map_err(failed)?;
    print(&format!(
        "removed {} and {} from the keychain{whose}\n",
        counted(removed.profiles, "credential profile"),
        counted(removed.secrets, "named secret"),
    ))
}

fn counted(count: usize, noun: &str) -> String {
    match count {
        1 => format!("1 {noun}"),
        count => format!("{count} {noun}s"),
    }
}

/// What the tests' keychain variables mean for this run (#98).
#[derive(Debug, PartialEq)]
pub(crate) enum TestVariables {
    /// None set, or a test run without [`KEYCHAIN_PREFIX_VARIABLE`]: the
    /// app's own entries.
    Unset,
    /// A test run: the prefix and the former ones it names, honoured.
    Honoured(String, Vec<String>),
    /// Set without [`TEST_RUN_OPTION`]: the names of those set, ignored.
    Ignored(Vec<&'static str>),
}

impl TestVariables {
    /// What to say on standard error before the command runs (after the
    /// binary's name): one warning per variable ignored, or one line
    /// saying a test prefix is in use.
    pub(crate) fn said(&self) -> Vec<String> {
        match self {
            Self::Unset => Vec::new(),
            Self::Honoured(prefix, _) => vec![format!(
                "test run ({TEST_RUN_OPTION}): keychain entries under the test prefix \
                 {prefix:?}, not {PRODUCT}'s own"
            )],
            Self::Ignored(names) => names
                .iter()
                .map(|name| {
                    format!(
                        "warning: {name} is set but ignored: it is honoured only in a test run, \
                         started with {TEST_RUN_OPTION}"
                    )
                })
                .collect(),
        }
    }

    /// `clear-keychain` with a variable set but ignored: refused before
    /// any store opens, rather than removing the app's own entries in
    /// place of those the variable names.
    pub(crate) fn refuse_clearing(&self) -> Result<(), Failure> {
        let Self::Ignored(names) = self else {
            return Ok(());
        };
        let (them, are) = match names.len() {
            1 => ("it", "is"),
            _ => ("them", "are"),
        };
        Err(Failure::Usage(format!(
            "{} {are} set, and honoured only in a test run (started with {TEST_RUN_OPTION}): \
             clear-keychain would remove {PRODUCT}'s own entries instead, so it removed nothing. \
             Unset {them} to remove {PRODUCT}'s entries",
            names.join(" and ")
        )))
    }
}

/// Reads the tests' keychain variables once, before the command runs:
/// honoured in a test run ([`TEST_RUN_OPTION`]), else ignored.
pub(crate) fn read_test_variables(test_run: bool) -> TestVariables {
    let read = test_variables(test_run, |name| std::env::var_os(name));
    let prefixes = match &read {
        TestVariables::Honoured(prefix, formers) => Some((prefix.clone(), formers.clone())),
        _ => None,
    };
    let _ = TEST_PREFIXES.set(prefixes);
    read
}

/// What `variable` says of [`KEYCHAIN_PREFIX_VARIABLE`] (with
/// [`FORMER_KEYCHAIN_PREFIXES_VARIABLE`] if set) for a run that is a test
/// run or not.
fn test_variables(test_run: bool, variable: impl Fn(&str) -> Option<OsString>) -> TestVariables {
    if !test_run {
        let names: Vec<&'static str> =
            [KEYCHAIN_PREFIX_VARIABLE, FORMER_KEYCHAIN_PREFIXES_VARIABLE]
                .into_iter()
                .filter(|name| variable(name).is_some())
                .collect();
        return if names.is_empty() {
            TestVariables::Unset
        } else {
            TestVariables::Ignored(names)
        };
    }
    let Some(prefix) =
        variable(KEYCHAIN_PREFIX_VARIABLE).and_then(|value| value.into_string().ok())
    else {
        return TestVariables::Unset;
    };
    let formers = variable(FORMER_KEYCHAIN_PREFIXES_VARIABLE)
        .and_then(|value| value.into_string().ok())
        .map(|formers| {
            formers
                .split(',')
                .filter(|former| !former.is_empty())
                .map(String::from)
                .collect()
        })
        .unwrap_or_default();
    TestVariables::Honoured(prefix, formers)
}

/// The prefixes of the app's entries in the keychain, under its identifier
/// and its former ones (oldest first), or, in a test run, the tests' own
/// ([`read_test_variables`]).
fn prefixes() -> (String, Vec<String>) {
    match TEST_PREFIXES.get().cloned().flatten() {
        Some(prefixes) => prefixes,
        None => (
            IDENTIFIER.into(),
            FORMER_IDENTIFIERS.iter().map(|&name| name.into()).collect(),
        ),
    }
}

/// The entries `clear-keychain` removes: the installed app's, under every
/// name, or, with a data folder given (`ENODIX_DATA_DIR`) that is not the
/// installed app's, that folder's own (#519), and which folder that is. A
/// folder that has none is refused: whoever names a folder does not ask for
/// the installed app's.
fn keychains() -> Result<(Vec<KeychainStore>, Option<PathBuf>), StoreError> {
    let (current, former) = prefixes();
    let given = std::env::var_os(DATA_DIR_VARIABLE)
        .map(PathBuf::from)
        .filter(|given| {
            !installed_folders()
                .iter()
                .any(|installed| same_folder(installed, given))
        });
    let Some(folder) = given else {
        let every = std::iter::once(current)
            .chain(former)
            .map(KeychainStore::new);
        return Ok((every.collect(), None));
    };
    match FolderKeychain::own_names(&current, &folder)? {
        Some(own) => Ok((vec![own], Some(folder))),
        None => Err(StoreError(format!(
            "the data folder {} ({DATA_DIR_VARIABLE}) has no logins of its own in the keychain. Unset {DATA_DIR_VARIABLE} to remove those of the installed {PRODUCT}",
            folder.display()
        ))),
    }
}

/// The installed app's own data folders, under every name.
fn installed_folders() -> Vec<PathBuf> {
    let Some(settings) = platform_data_folder() else {
        return Vec::new();
    };
    let local = platform_local_folder().unwrap_or_else(|| settings.clone());
    NameFolders::installed(&settings, &local, IDENTIFIER)
}

/// The entries in the keychain of the data folder `data`: under names of its
/// own once the app has given it some and copied its logins to them (#519);
/// else the app's, under the name its data is under: a former one until the
/// app has moved them (`enodix-cli` never moves, nor gives names).
fn keychain(data: &Path) -> FolderKeychain {
    let (current, mut formers) = prefixes();
    let prefix = match names().map(|(in_use, _, _)| in_use) {
        Some(NameInUse::Former(index)) if index < formers.len() => formers.swap_remove(index),
        _ => current,
    };
    FolderKeychain::new(prefix, data, &installed_folders())
}

/// Where the logins used with the data folder `data` may go: what it keeps
/// itself and, while the logins are the installed app's ([`keychain`]), what
/// that one keeps too.
pub(crate) fn login_places(data: &Path) -> LoginPlaces {
    let places = LoginPlaces::in_data_folder(data);
    let own = std::env::var_os(DATA_DIR_VARIABLE).is_none()
        || Vault::exists(&vault_file(data))
        || keychain(data).is_the_folders();
    match platform_data_folder() {
        Some(settings) if !own => {
            places.with_those_of(LoginPlaces::in_data_folder(&settings.join(IDENTIFIER)))
        }
        _ => places,
    }
}

/// `<workspace> <value>`; after `--`, an argument that starts with `-` is
/// a value too.
fn two_arguments<'a>(args: &'a [String], second: &str) -> Result<[&'a str; 2], Failure> {
    let mut values: Vec<&'a str> = Vec::with_capacity(2);
    let mut options_ended = false;
    for arg in args {
        if !options_ended && arg == END_OF_OPTIONS {
            options_ended = true;
        } else if !options_ended && arg.starts_with('-') {
            return Err(unknown_option(arg));
        } else {
            values.push(arg);
        }
    }
    match values.as_slice() {
        [] => Err(Failure::Usage("no workspace folder given".into())),
        [_] => Err(Failure::Usage(format!("{second} is needed"))),
        [root, value] => Ok([*root, *value]),
        [_, _, extra, ..] => Err(Failure::Usage(format!("unexpected argument {extra:?}"))),
    }
}

pub(crate) fn open_workspace(root: &str) -> Result<Workspace, Failure> {
    Workspace::open(resolved_path(Path::new(root)))
        .map_err(|error| Failure::Error(error.to_string()))
}

fn print_secret(
    value: &impl serde::Serialize,
    approval: Option<AgentApproval>,
) -> Result<(), Failure> {
    let printed = WithApproval {
        value,
        approval: approval.as_ref().map(AgentApproval::as_str),
    };
    let mut json = serde_json::to_string_pretty(&printed)
        .map_err(|error| Failure::Error(format!("cannot write the answer: {error}")))?;
    json.push('\n');
    let printed = print(&json);
    json.zeroize();
    printed
}

/// What a command prints, with the approval handed out, if any.
#[derive(serde::Serialize)]
pub(crate) struct WithApproval<'a, T: serde::Serialize> {
    #[serde(flatten)]
    pub(crate) value: &'a T,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) approval: Option<&'a str>,
}

/// The app's per-user data folder: as the app finds it (Tauri's app data
/// folder, named after the identifier, or after a former one until the
/// app has moved it), or `ENODIX_DATA_DIR`.
pub(crate) fn data_folder() -> Result<PathBuf, Failure> {
    if let Some(folder) = std::env::var_os(DATA_DIR_VARIABLE) {
        return Ok(kept_private(PathBuf::from(folder)));
    }
    names()
        .map(|(_, folder, _)| kept_private(folder))
        .ok_or_else(|| Failure::Error("cannot tell where this user's data folder is".into()))
}

/// `folder`, made the user's alone (0700 on Unix, #97) if it is there, as
/// the app makes it at every start: the binary may be the first to run
/// after an upgrade. What it creates there is created private anyway.
fn kept_private(folder: PathBuf) -> PathBuf {
    if folder.is_dir() {
        let _ = enodix_core::private::private_folder(&folder);
    }
    folder
}

/// The app's local data folder (where the vault's record is): as the app
/// finds it, or `ENODIX_DATA_DIR`, which holds both.
pub(crate) fn local_folder() -> Result<PathBuf, Failure> {
    if let Some(folder) = std::env::var_os(DATA_DIR_VARIABLE) {
        return Ok(kept_private(PathBuf::from(folder)));
    }
    names()
        .map(|(_, _, folder)| kept_private(folder))
        .ok_or_else(|| Failure::Error("cannot tell where this user's data folder is".into()))
}

/// Which name the data is under, its settings folder and its local one;
/// `None` with `ENODIX_DATA_DIR` or when the system's folders are unknown.
fn names() -> Option<(NameInUse, PathBuf, PathBuf)> {
    if std::env::var_os(DATA_DIR_VARIABLE).is_some() {
        return None;
    }
    let settings = platform_data_folder()?;
    let local = platform_local_folder().unwrap_or_else(|| settings.clone());
    let current = NameFolders::named(&settings, &local, IDENTIFIER);
    let formers: Vec<NameFolders> = FORMER_IDENTIFIERS
        .iter()
        .map(|name| NameFolders::named(&settings, &local, name))
        .collect();
    Some(match name_in_use(&formers, &current) {
        NameInUse::Former(index) => (
            NameInUse::Former(index),
            formers[index].settings.clone(),
            formers[index].local.clone(),
        ),
        NameInUse::Current => (NameInUse::Current, current.settings, current.local),
    })
}

#[cfg(windows)]
fn platform_data_folder() -> Option<PathBuf> {
    std::env::var_os("APPDATA").map(PathBuf::from)
}

/// Where the local folder is, where it is not the data folder (Windows).
#[cfg(windows)]
fn platform_local_folder() -> Option<PathBuf> {
    std::env::var_os("LOCALAPPDATA").map(PathBuf::from)
}

#[cfg(not(windows))]
fn platform_local_folder() -> Option<PathBuf> {
    None
}

#[cfg(target_os = "macos")]
fn platform_data_folder() -> Option<PathBuf> {
    std::env::var_os("HOME").map(|home| PathBuf::from(home).join("Library/Application Support"))
}

#[cfg(all(unix, not(target_os = "macos")))]
fn platform_data_folder() -> Option<PathBuf> {
    std::env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .filter(|folder| folder.is_absolute())
        .or_else(|| std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".local/share")))
}

/// Where the credentials are read from: the running app if it can answer,
/// else the store itself.
pub(crate) fn open_store() -> Result<Opened, Failure> {
    let data = data_folder()?;
    let mut app_locked = false;
    let agent = AgentStore::connect(&AgentEndpoint::for_data_folder(&data))
        .map_err(|error| Failure::Error(error.to_string()))?;
    if let Some(agent) = agent {
        match agent
            .status()
            .map_err(|error| Failure::Error(error.to_string()))?
        {
            VaultStatus::Locked => app_locked = true,
            VaultStatus::Off | VaultStatus::Unlocked => {
                let given = GIVEN_APPROVAL.get().cloned().flatten();
                return Ok(Opened::Agent(agent.with_approval(given)));
            }
            VaultStatus::Missing => return Err(vault_is_missing(&vault_file(&data))),
        }
    }
    stored_here(&data, app_locked).map(Opened::Here)
}

/// Where a scheduled run (#329) reads its logins: the keychain, read here.
/// It never asks anyone: not the running app (which would put the question
/// to whoever sits there, or wait for nobody), not a terminal. `Err` says
/// why there are none to read: they are in the vault, which nobody is there
/// to unlock, or nowhere this computer keeps them.
pub(crate) fn open_store_unasked(data: &Path) -> Result<Opened, String> {
    let vault = vault_file(data);
    if Vault::exists(&vault) {
        return Err(format!(
            "the logins are in {PRODUCT}'s vault, and a scheduled run never asks for its master \
             password: nobody is there to unlock it"
        ));
    }
    let record = local_folder()
        .map(|folder| vault_record_file(&folder))
        .map_err(|failure| match failure {
            Failure::Usage(message)
            | Failure::Error(message)
            | Failure::Incomplete { message, .. } => message,
        })?;
    if vault_missing(&vault, &record) {
        return Err(VaultError::Missing(vault.display().to_string()).to_string());
    }
    may_use_the_keychain()?;
    if let Some(reason) = KeychainStore::unavailable() {
        return Err(format!(
            "no logins can be read: {PRODUCT} has no keychain here ({reason}), and a scheduled \
             run never opens the vault"
        ));
    }
    Ok(Opened::Here(Box::new(keychain(data))))
}

/// The store read here, the app not running (#387): an approval given from
/// the command line is written to the same file the app writes, so it is
/// given only while the app is closed (else the two could lose each
/// other's change), and the app is never asked for the profiles.
pub(crate) fn open_store_here() -> Result<Box<dyn CredentialStore>, Failure> {
    refuse_while_the_app_runs()?;
    stored_here(&data_folder()?, false)
}

/// Refused while the app runs for this data folder (#387): it gives these
/// approvals itself, and both would write `login-places.json`.
pub(crate) fn refuse_while_the_app_runs() -> Result<(), Failure> {
    let agent = AgentStore::connect(&AgentEndpoint::for_data_folder(&data_folder()?))
        .map_err(|error| Failure::Error(error.to_string()))?;
    if agent.is_some() {
        return Err(Failure::Error(format!(
            "{PRODUCT} is running on this computer: give this approval there (the card of the logins that wait for a yes, or the Logins view), or close it first; nothing was changed"
        )));
    }
    Ok(())
}

/// The vault (asking for its master password) or the keychain.
fn stored_here(data: &Path, app_locked: bool) -> Result<Box<dyn CredentialStore>, Failure> {
    let vault = vault_file(data);
    if Vault::exists(&vault) {
        let opened = unlock(&vault, app_locked)?;
        compare_with_the_keychain(&opened, data);
        return Ok(Box::new(opened));
    }
    // The vault was on and its file is gone (#98): the keychain is not
    // read in its place.
    if vault_missing(&vault, &vault_record_file(&local_folder()?)) {
        return Err(vault_is_missing(&vault));
    }
    may_use_the_keychain().map_err(Failure::Error)?;
    // The same keychain the app uses, or none, for the same reason (#97).
    if let Some(reason) = KeychainStore::unavailable() {
        return Err(Failure::Error(format!(
            "no credentials are stored: {PRODUCT} has no keychain here ({reason}), so it keeps them only in its vault, which is not turned on (Settings, Vault)"
        )));
    }
    Ok(Box::new(keychain(data)))
}

/// Refused where the policy requires the vault (#176), which is off here: the
/// app turns it on.
fn may_use_the_keychain() -> Result<(), String> {
    match enodix_core::policy::in_force().logins_in_keychain() {
        Ok(_permit) => Ok(()),
        Err(why) => Err(format!("no saved login can be used: {why}")),
    }
}

/// A login that the vault and the keychain both have, with different
/// values, is not given out (#520): which one is right is chosen in the app.
/// Nor is any, where the keychain may have newer ones and cannot be read.
fn compare_with_the_keychain(vault: &Vault, data: &Path) {
    let Ok(local) = local_folder() else {
        return;
    };
    let record = vault_record_file(&local);
    let compared = match KeychainStore::unavailable() {
        Some(reason) => vault.compare_with(Err(reason), &record),
        None => {
            let keychain = keychain(data);
            // Else what it reads is the installed app's.
            if !keychain.is_the_folders() {
                return;
            }
            vault.compare_with(Ok(&keychain), &record)
        }
    };
    if let Err(error) = compared {
        eprintln!("the vault's logins could not be compared with those the keychain may still hold: {error}");
    }
}

/// Why nothing is read while the vault's file is missing.
fn vault_is_missing(vault: &Path) -> Failure {
    Failure::Error(format!(
        "{}; {PRODUCT} says the same, and turning the vault off is done there",
        VaultError::Missing(vault.display().to_string())
    ))
}

/// Opens the vault with the master password, asked on the terminal (up to
/// [`PASSWORD_ATTEMPTS`] times). Refused without a terminal. A file that
/// cannot be the vault is said to be damaged first: no password would help.
fn unlock(vault: &Path, app_locked: bool) -> Result<Vault, Failure> {
    Vault::check(vault).map_err(|error| Failure::Error(error.to_string()))?;
    if !has_terminal() {
        return Err(no_terminal(app_locked, NO_TERMINAL));
    }
    if !seen_by_someone() {
        return Err(no_terminal(app_locked, NOBODY_TO_TYPE));
    }
    let mut prompt = format!("Master password of {PRODUCT}'s vault: ");
    for _ in 0..PASSWORD_ATTEMPTS {
        let mut password = rpassword::prompt_password(&prompt)
            .map_err(|_| no_terminal(app_locked, NO_TERMINAL))?;
        if password.is_empty() {
            return Err(Failure::Error("no master password given".into()));
        }
        let opened = Vault::unlock(vault, &password);
        password.zeroize();
        match opened {
            Ok(vault) => return Ok(vault),
            Err(VaultError::WrongPassword) => {
                prompt = format!("Wrong password. Master password of {PRODUCT}'s vault: ");
            }
            Err(error) => return Err(Failure::Error(error.to_string())),
        }
    }
    Err(Failure::Error(VaultError::WrongPassword.to_string()))
}

/// Whether someone can be asked: a console with a window (a process
/// started without one, such as a scheduled task's, may still have a hidden
/// console nobody can type into; a pseudo console has a window of its own).
#[cfg(windows)]
pub(crate) fn has_terminal() -> bool {
    // SAFETY: no arguments; it returns null when there is no window.
    !unsafe { windows_sys::Win32::System::Console::GetConsoleWindow() }.is_null()
}

/// Whether someone can be asked: a controlling terminal.
#[cfg(not(windows))]
pub(crate) fn has_terminal() -> bool {
    std::fs::File::open("/dev/tty").is_ok()
}

/// Whether someone can type into the console: it is a pseudo console (a
/// terminal program, Windows Terminal or an SSH server, shows it and types
/// into it, wherever this runs), or its window can be on a screen at all:
/// this process's window station is the interactive one. A scheduled task
/// run "whether the user is logged on or not" (or a service) is on another,
/// which no screen shows: its console has a window, and nobody will ever
/// type into it.
#[cfg(windows)]
pub(crate) fn seen_by_someone() -> bool {
    pseudo_console() || on_a_shown_window_station()
}

#[cfg(windows)]
fn pseudo_console() -> bool {
    use windows_sys::Win32::System::Console::GetConsoleWindow;
    use windows_sys::Win32::UI::WindowsAndMessaging::GetClassNameW;

    // SAFETY: no arguments.
    let window = unsafe { GetConsoleWindow() };
    let mut class = [0u16; 64];
    // SAFETY: the buffer and its length are `class`'s.
    let length = unsafe { GetClassNameW(window, class.as_mut_ptr(), class.len() as i32) };
    // The class of the stand-in window a pseudo console gives its programs.
    usize::try_from(length).is_ok_and(|length| {
        String::from_utf16_lossy(&class[..length.min(class.len())]) == "PseudoConsoleWindow"
    })
}

#[cfg(windows)]
fn on_a_shown_window_station() -> bool {
    use windows_sys::Win32::System::StationsAndDesktops::{
        GetProcessWindowStation, GetUserObjectInformationW, UOI_FLAGS, USEROBJECTFLAGS,
    };
    /// WinUser.h: the window station has visible windows.
    const WSF_VISIBLE: u32 = 1;

    // SAFETY: no arguments; the handle is not to be closed.
    let station = unsafe { GetProcessWindowStation() };
    if station.is_null() {
        return false;
    }
    let mut flags = USEROBJECTFLAGS::default();
    let mut needed = 0;
    // SAFETY: the buffer and its size are `flags`.
    let read = unsafe {
        GetUserObjectInformationW(
            station,
            UOI_FLAGS,
            (&mut flags as *mut USEROBJECTFLAGS).cast(),
            std::mem::size_of::<USEROBJECTFLAGS>() as u32,
            &mut needed,
        )
    };
    // Cannot tell: ask, as before this was checked.
    read == 0 || flags.dwFlags & WSF_VISIBLE != 0
}

/// A terminal is someone's.
#[cfg(not(windows))]
pub(crate) fn seen_by_someone() -> bool {
    true
}

/// Why nobody is asked: no terminal at all.
const NO_TERMINAL: &str = "there is no terminal to ask for its master password on";
/// Why nobody is asked: a console nobody sees.
const NOBODY_TO_TYPE: &str = "nobody can type the vault's master password here (this runs where no screen shows it, as a scheduled task does while nobody is logged on)";

fn no_terminal(app_locked: bool, why: &str) -> Failure {
    let how = if app_locked {
        format!("{PRODUCT} is running but its vault is locked: unlock it there")
    } else {
        format!("start {PRODUCT} and unlock it")
    };
    Failure::Error(format!(
        "the credentials are in {PRODUCT}'s vault, and {why}: {how}, or run this from a terminal"
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn environment(pairs: &[(&str, &str)]) -> impl Fn(&str) -> Option<OsString> {
        let pairs: Vec<(String, OsString)> = pairs
            .iter()
            .map(|(name, value)| ((*name).to_string(), OsString::from(value)))
            .collect();
        move |name| {
            pairs
                .iter()
                .find(|(set, _)| set == name)
                .map(|(_, value)| value.clone())
        }
    }

    /// Without the test run's option, the tests' keychain prefixes are
    /// ignored (the app's own are used) and each set one is warned about;
    /// `clear-keychain` refuses.
    #[test]
    fn the_keychain_variables_are_ignored_outside_a_test_run() {
        let read = test_variables(
            false,
            environment(&[
                (KEYCHAIN_PREFIX_VARIABLE, "planted"),
                (FORMER_KEYCHAIN_PREFIXES_VARIABLE, "planted-former"),
            ]),
        );
        assert_eq!(
            read,
            TestVariables::Ignored(vec![
                KEYCHAIN_PREFIX_VARIABLE,
                FORMER_KEYCHAIN_PREFIXES_VARIABLE
            ])
        );
        assert_eq!(
            read.said(),
            [
                "warning: ENODIX_KEYCHAIN_PREFIX is set but ignored: it is honoured only in a test run, started with --test-run",
                "warning: ENODIX_FORMER_KEYCHAIN_PREFIXES is set but ignored: it is honoured only in a test run, started with --test-run",
            ]
        );
        assert!(matches!(read.refuse_clearing(), Err(Failure::Usage(_))));

        let read = test_variables(false, environment(&[]));
        assert_eq!(read, TestVariables::Unset);
        assert!(read.said().is_empty());
        assert!(read.refuse_clearing().is_ok());
    }

    /// In a test run they are honoured, said in one line; the former
    /// prefixes only with the current one.
    #[test]
    fn a_test_run_honours_the_keychain_variables() {
        let read = test_variables(
            true,
            environment(&[
                (KEYCHAIN_PREFIX_VARIABLE, "enodix-test-1"),
                (
                    FORMER_KEYCHAIN_PREFIXES_VARIABLE,
                    "enodix-test-a,,enodix-test-b",
                ),
            ]),
        );
        assert_eq!(
            read,
            TestVariables::Honoured(
                "enodix-test-1".to_string(),
                vec!["enodix-test-a".to_string(), "enodix-test-b".to_string()]
            )
        );
        assert_eq!(
            read.said(),
            [format!(
                "test run (--test-run): keychain entries under the test prefix \"enodix-test-1\", not {PRODUCT}'s own"
            )]
        );
        assert!(read.refuse_clearing().is_ok());

        let read = test_variables(
            true,
            environment(&[(FORMER_KEYCHAIN_PREFIXES_VARIABLE, "enodix-test-a")]),
        );
        assert_eq!(read, TestVariables::Unset);
        assert!(read.said().is_empty());
    }
}
