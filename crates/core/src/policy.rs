//! A policy an administrator can set for everybody who uses this computer
//! (#176): a file only an administrator can write
//! (`C:\Program Files\enodix policy\policy.yaml`, `/etc/enodix/policy.yaml`),
//! and on Windows what Group Policy writes to the registry
//! ([`GROUP_POLICY_KEY`]). With both, the rules of both hold, and Group
//! Policy's value counts where each names one ([`Source`]).
//!
//! **Nobody passes it on.** The core reads it by itself, and it acts at the
//! last function each thing goes through, whoever asked: the app, the
//! headless binary, a job, a tunnel. Those functions take a permit
//! ([`LegacyCrypto`], [`OutdatedClient`], [`PortForwards`], ...) that only this
//! module can make, so a new way to connect that does not ask does not
//! compile. A new sink asks [`in_force`]. Where logs go is asked in the same
//! way, where a log folder is worked out and where a log starts.
//!
//! **Reading** is done by a thread of its own, at the start and then every
//! minute ([`Watcher`]). A decision takes the last answer and never waits,
//! but for the first reading of the process ([`Timing::first_answer`]).
//! What runs goes on: a new policy holds from the next connection, those
//! over a port forward or a tunnel that is open included.
//!
//! **What a mistake costs** depends on who can have made it. An
//! administrator's (a typing error, a wrong owner) closes nothing the
//! policy does not name. Only a file that is kept from being read, which a
//! user could bring about, closes what the policy might forbid. All of
//! them show a notice that stays ([`Policy::notices`]).
//!
//! No policy means everything is as if this module were not there.
//!
//! A policy is a control on the installed program and no boundary against
//! the user of the computer, who can run another program.

use std::collections::{BTreeMap, HashMap};
use std::ffi::{OsStr, OsString};
use std::fmt;
use std::fs::File;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, OnceLock, PoisonError, Weak};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde::Serialize;

use crate::logging::{user_folder, SyslogAddress};
use crate::session::{app_folder, real_path, JumpSharing, X11Kind};

mod places;
mod settings;
mod template;
mod text;

#[cfg(windows)]
#[doc(hidden)]
pub use places::read_users_key_for_tests;
pub use places::{
    Account, AskUser, Data, FileRead, Place, Reading, ValuesRead, Writers, FILE_NAME,
    GROUP_POLICY_KEY,
};
pub use settings::{Held, HeldValue, Rule, Setting, SET_BY_ORGANISATION};
pub use template::{template, Template};
pub use text::{Mistake, MistakeKind, MAX_FILE_BYTES};

// --- What the policy says ---------------------------------------------------

/// Where a rule comes from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Source {
    /// The registry, on Windows.
    GroupPolicy,
    /// The policy file.
    File,
}

/// The policy as last read.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Policy {
    group_policy: Part,
    file: Part,
    /// What the accounts are called, as far as the system has said.
    names: HashMap<Account, String>,
}

/// What one [`Source`] says.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct Part {
    /// The file or the key, as the user reads it; `None` when it says
    /// nothing, as there is none.
    at: Option<String>,
    rules: BTreeMap<Setting, Rule>,
    mistakes: Vec<Mistake>,
    state: State,
    changeable_by: Vec<Account>,
    others: Vec<Account>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
enum State {
    /// Read, or there is none.
    #[default]
    Read,
    /// An administrator's doing, or nobody's. `kept`: the rules are those
    /// of an earlier reading.
    Unreadable { reason: String, kept: bool },
    /// Perhaps a user's doing.
    KeptAway { reason: String, kept: bool },
}

impl Part {
    /// What the file at `at` says, read as `read`.
    fn of_file(at: String, read: FileRead) -> Self {
        let blank = Self {
            at: Some(at),
            changeable_by: read.changeable_by,
            others: read.others,
            ..Self::default()
        };
        match text::read(&read.bytes) {
            Ok(contents) => blank.saying(contents),
            Err(reason) => Self {
                state: State::Unreadable {
                    reason,
                    kept: false,
                },
                ..blank
            },
        }
    }

    /// What Group Policy wrote to `at`, read as `read`.
    fn of_values(at: String, read: ValuesRead) -> Self {
        Self {
            at: Some(at),
            changeable_by: read.changeable_by,
            others: read.others,
            ..Self::default()
        }
        .saying(text::of_values(&read.values))
    }

    fn saying(self, contents: text::Contents) -> Self {
        // The system can take its time to say who the user is: asked here,
        // where nobody waits for it but the policy.
        if contents.rules.contains_key(&Setting::LogFolder) {
            user_folder();
        }
        Self {
            rules: contents.rules,
            mistakes: contents.mistakes,
            ..self
        }
    }

    /// While it is not known what it says, and a user may be the cause:
    /// everything it could forbid is.
    fn kept_away(at: String, reason: String) -> Self {
        Self {
            at: Some(at),
            rules: Setting::ALL
                .iter()
                .filter_map(|&setting| Some((setting, setting.when_kept_from_being_read()?)))
                .collect(),
            state: State::KeptAway {
                reason,
                kept: false,
            },
            ..Self::default()
        }
    }

    fn is_set(&self) -> bool {
        self.at.is_some()
    }

    fn is_fully_applied(&self) -> bool {
        self.state == State::Read
            && self.changeable_by.is_empty()
            && self.mistakes_that_count().next().is_none()
    }

    fn mistakes_that_count(&self) -> impl Iterator<Item = &Mistake> {
        self.mistakes
            .iter()
            .filter(|mistake| mistake.kind != MistakeKind::UnknownKey)
    }
}

impl Policy {
    /// The one whose word counts comes first.
    fn parts(&self) -> [(Source, &Part); 2] {
        [
            (Source::GroupPolicy, &self.group_policy),
            (Source::File, &self.file),
        ]
    }

    fn part(&mut self, source: Source) -> &mut Part {
        match source {
            Source::GroupPolicy => &mut self.group_policy,
            Source::File => &mut self.file,
        }
    }

    /// Whether there is a policy on this computer, whatever it says.
    pub fn is_set(&self) -> bool {
        self.parts().iter().any(|(_, part)| part.is_set())
    }

    /// The policy file, if there is one.
    pub fn file(&self) -> Option<&Path> {
        self.file.at.as_ref().map(Path::new)
    }

    /// What it says about `setting`; `None` leaves it to the user.
    pub fn rule(&self, setting: Setting) -> Option<Rule> {
        self.deciding(setting).map(|(_, rule)| rule.clone())
    }

    fn deciding(&self, setting: Setting) -> Option<(Source, &Rule)> {
        self.parts()
            .into_iter()
            .find_map(|(source, part)| Some((source, part.rules.get(&setting)?)))
    }

    fn forbids(&self, setting: Setting) -> bool {
        self.rule(setting) == Some(Rule::Forbidden)
    }

    /// Whether a user is told to call the administrator: everything but a
    /// key this version does not know, which may be for a later one.
    pub fn is_fully_applied(&self) -> bool {
        self.parts().iter().all(|(_, part)| part.is_fully_applied())
    }

    fn who(&self, accounts: &[Account]) -> Vec<String> {
        accounts
            .iter()
            .map(|account| account.describe(self.names.get(account).map(String::as_str)))
            .collect()
    }

    /// What everybody who uses the program is told for as long as it is so,
    /// in whole sentences. Empty for a policy that is in order, and with
    /// none.
    pub fn notices(&self) -> Vec<String> {
        self.parts()
            .into_iter()
            .flat_map(|(source, part)| self.notices_of(source, part))
            .collect()
    }

    fn notices_of(&self, source: Source, part: &Part) -> Vec<String> {
        let Some(at) = &part.at else {
            return Vec::new();
        };
        let mut notices = Vec::new();
        match &part.state {
            State::Read => {}
            State::Unreadable {
                reason,
                kept: false,
            } => notices.push(format!(
                "Your organisation's policy cannot be read and is not applied. Tell your \
                 administrator. ({at}: {reason})"
            )),
            State::KeptAway {
                reason,
                kept: false,
            } => notices.push(format!(
                "Your organisation's policy cannot be read just now. Until it can, everything \
                 it might forbid is off, every session is logged and saved logins are used from \
                 the vault only. Tell your administrator if this stays. ({at}: {reason})"
            )),
            State::Unreadable { reason, kept: true } | State::KeptAway { reason, kept: true } => {
                notices.push(format!(
                    "Your organisation's policy cannot be read any more. What it said before \
                     goes on. Tell your administrator. ({at}: {reason})"
                ))
            }
        }
        let mistakes: Vec<String> = part.mistakes_that_count().map(Mistake::to_string).collect();
        if !mistakes.is_empty() {
            notices.push(format!(
                "Your organisation's policy has a mistake and is only partly applied. Tell your \
                 administrator. ({at}, {})",
                mistakes.join("; ")
            ));
        }
        if !part.changeable_by.is_empty() {
            let (what, who_may) = match source {
                Source::GroupPolicy => (
                    "registry key",
                    "Only administrators may have the right to change it.",
                ),
                Source::File => ("file", places::who_may_write()),
            };
            notices.push(format!(
                "The policy {what} {at} can be changed by {}. Its rules are applied. Tell your \
                 administrator. {who_may}",
                self.who(&part.changeable_by).join(" and "),
            ));
        }
        notices
    }

    /// The policy in plain words, for Preferences and the headless binary.
    pub fn report(&self) -> PolicyReport {
        PolicyReport {
            set: self.is_set(),
            file: self.file.at.clone(),
            group_policy: self.group_policy.at.clone(),
            settings: Setting::ALL
                .iter()
                .filter_map(|&setting| {
                    let (source, rule) = self.deciding(setting)?;
                    Some(AppliedSetting::of(setting, rule, source))
                })
                .collect(),
            not_applied: self
                .parts()
                .into_iter()
                .flat_map(|(_, part)| part.mistakes.clone())
                .collect(),
            fully_applied: self.is_fully_applied(),
            notices: self.notices(),
            also_changeable_by: self.who(&distinct(
                self.parts().into_iter().flat_map(|(_, part)| &part.others),
            )),
            read_at_ms: None,
        }
    }
}

impl fmt::Display for Mistake {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if let Some(line) = self.line {
            write!(f, "line {line}: ")?;
        }
        if let Some(key) = &self.key {
            write!(f, "{key} ")?;
        }
        f.write_str(&self.what)
    }
}

/// Whether `real`, a real path, is `folder` or in it, a whole name at a time
/// and only by names the system takes for the same: here a match allows.
fn is_within(real: &Path, folder: &Path) -> bool {
    let folder = match cfg!(windows) {
        // Real paths have no other separator.
        true => PathBuf::from(folder.to_string_lossy().replace('/', r"\")),
        false => folder.to_path_buf(),
    };
    let folder = app_folder(&folder);
    let mut real = parts_of(real).into_iter();
    parts_of(&folder).iter().all(|part| {
        real.next()
            .is_some_and(|there| same_file_name(&there, part))
    })
}

/// The parts of `path`; those of a real path on Windows (`\\?\C:\...`,
/// `\\?\UNC\server\share`) as if it were written plainly.
fn parts_of(path: &Path) -> Vec<OsString> {
    let text = path.to_string_lossy();
    let plain = match text.strip_prefix(r"\\?\UNC\") {
        Some(rest) => PathBuf::from(format!(r"\\{rest}")),
        None => match text.strip_prefix(r"\\?\") {
            Some(rest) => PathBuf::from(rest),
            None => path.to_path_buf(),
        },
    };
    let parts = plain.components();
    parts.map(|part| part.as_os_str().to_owned()).collect()
}

#[cfg(windows)]
fn same_file_name(a: &OsStr, b: &OsStr) -> bool {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Globalization::{CompareStringOrdinal, CSTR_EQUAL};
    let [a, b]: [Vec<u16>; 2] = [a, b].map(|name| name.encode_wide().collect());
    let (Ok(a_length), Ok(b_length)) = (i32::try_from(a.len()), i32::try_from(b.len())) else {
        return false;
    };
    // SAFETY: both are read for the lengths given, and live until it returns.
    let compared = unsafe { CompareStringOrdinal(a.as_ptr(), a_length, b.as_ptr(), b_length, 1) };
    compared == CSTR_EQUAL
}

#[cfg(not(windows))]
fn same_file_name(a: &OsStr, b: &OsStr) -> bool {
    a == b
}

/// Each of `accounts` once.
fn distinct<'a>(accounts: impl Iterator<Item = &'a Account>) -> Vec<Account> {
    let mut found: Vec<Account> = Vec::new();
    for account in accounts {
        if !found.contains(account) {
            found.push(account.clone());
        }
    }
    found
}

/// A policy in plain words ([`Policy::report`]).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PolicyReport {
    /// There is a policy; without one the rest is empty.
    pub set: bool,
    /// The policy file, if there is one.
    pub file: Option<String>,
    /// The registry key, if Group Policy wrote settings there.
    pub group_policy: Option<String>,
    /// What it decides.
    pub settings: Vec<AppliedSetting>,
    /// What stands in it and does not count as written.
    pub not_applied: Vec<Mistake>,
    /// [`Policy::is_fully_applied`].
    pub fully_applied: bool,
    /// [`Policy::notices`].
    pub notices: Vec<String>,
    /// Others who can change it. That is normal (a software
    /// distribution account, say).
    pub also_changeable_by: Vec<String>,
    /// When it was last read, in milliseconds since 1970: an attempt
    /// that failed does not count.
    pub read_at_ms: Option<u64>,
}

/// One setting a policy decides.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AppliedSetting {
    pub setting: Setting,
    /// [`Setting::title`].
    pub title: &'static str,
    pub rule: Rule,
    /// What it is set to ([`Rule::Set`]).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub value: Option<String>,
    /// The same for one that takes a list ([`Rule::SetTo`]).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub values: Option<Vec<String>>,
    /// [`Setting::explanation`].
    pub explanation: &'static str,
    /// Who says so; the first, where both do.
    pub source: Source,
}

impl AppliedSetting {
    fn of(setting: Setting, rule: &Rule, source: Source) -> Self {
        Self {
            setting,
            title: setting.title(),
            rule: rule.clone(),
            value: rule.value().map(str::to_owned),
            values: rule.values().map(<[String]>::to_vec),
            explanation: setting.explanation(rule),
            source,
        }
    }
}

/// How many folders a refusal names.
const FOLDERS_NAMED: usize = 3;

// --- The permits ------------------------------------------------------------

/// Whether outdated algorithms may be offered to one SSH server. Only a
/// policy makes one, so nothing connects without having asked.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct LegacyCrypto {
    on: bool,
    forbidden: bool,
}

impl LegacyCrypto {
    /// They are offered.
    pub(crate) fn is_on(self) -> bool {
        self.on
    }

    /// The policy does not allow them, whether or not they were asked for.
    pub(crate) fn is_forbidden(self) -> bool {
        self.forbidden
    }
}

/// Leave to run the system's ssh client, which a tab does only to use
/// algorithms this program does not have.
#[derive(Debug)]
pub(crate) struct OutdatedClient(());

/// Leave to ask the release server and to install what it offers.
#[derive(Debug)]
pub(crate) struct UpdatePermit {
    pub(crate) required: bool,
}

/// Leave to read logins from the keychain and to save them there.
#[derive(Debug)]
pub struct LoginsInKeychain(());

/// Whether sessions must have a log, and jobs a record of what they do.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct SessionLogs {
    required: bool,
}

impl SessionLogs {
    pub(crate) fn are_required(self) -> bool {
        self.required
    }
}

/// Leave to hand a device the user's SSH agent, once.
#[derive(Debug)]
pub(crate) struct AgentForwarding(());

/// Leave to let a device's programs reach this computer's X server, once.
#[derive(Debug)]
pub(crate) struct X11Forwarding(());

/// Leave to open a port forward, or to carry one more connection over it.
#[derive(Debug)]
pub(crate) struct PortForwards(());

/// Leave to listen for a script that goes through a jump host or a proxy,
/// or to carry one more connection of it.
#[derive(Debug)]
pub(crate) struct ScriptTunnels(());

/// Leave to take a port of this computer for a temporary server.
#[derive(Debug)]
pub(crate) struct TemporaryServers(());

/// Leave to run a Python script of a workspace for a job, once.
#[derive(Debug)]
pub(crate) struct ScriptJobs(());

/// Leave to start one program that a workspace names, to carry a
/// connection.
#[derive(Debug)]
pub(crate) struct ProxyCommands(());

/// Leave to open the workspace in one folder.
#[derive(Debug)]
pub(crate) struct OpenWorkspace(());

/// Something the policy does not allow, as the user reads it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum Forbidden {
    #[error(
        "Your organisation does not allow outdated algorithms, and this tab exists only for them."
    )]
    SystemSsh,
    #[error("Your organisation installs updates of this program.")]
    Updates,
    #[error("your organisation does not allow agent forwarding")]
    AgentForwarding,
    #[error("your organisation does not allow X11 forwarding")]
    X11Forwarding,
    #[error("your organisation allows limited X11 forwarding only, and this host asks for full")]
    FullX11Forwarding,
    #[error("your organisation does not allow port forwards")]
    PortForwards,
    #[error(
        "your organisation does not allow tunnels for scripts, so scripts reach no device behind \
         a jump host or a proxy"
    )]
    ScriptTunnels,
    #[error("Your organisation does not allow the temporary servers.")]
    TemporaryServers,
    #[error("your organisation does not allow jobs that run a script of the workspace")]
    ScriptJobs,
    #[error("your organisation does not allow proxy commands")]
    ProxyCommands,
    /// A login read from or saved in the keychain (#176).
    #[error(
        "your organisation requires the vault, and it is off: turn it on in the app \
         (Settings, Vault) to use saved logins and to save any"
    )]
    LoginsInKeychain,
    /// The same, while the policy could not be read yet.
    #[error(
        "the policy of this computer could not be read yet, and it may require the vault: until \
         it is read, saved logins are used from the vault only, and it is off"
    )]
    LoginsInKeychainForNow,
}

impl Forbidden {
    /// Why the vault is not turned off, where this is why it is needed.
    pub(crate) fn vault_stays_on(self) -> &'static str {
        match self {
            Self::LoginsInKeychainForNow => {
                "the policy of this computer could not be read yet, and it may require the vault: \
                 try again in a moment"
            }
            _ => "your organisation requires the vault, so it stays on",
        }
    }
}

impl Policy {
    /// `wanted`: the host's setting.
    pub(crate) fn legacy_crypto(&self, wanted: bool) -> LegacyCrypto {
        let forbidden = self.forbids(Setting::LegacyCrypto);
        LegacyCrypto {
            on: wanted && !forbidden,
            forbidden,
        }
    }

    pub(crate) fn outdated_client(&self) -> Result<OutdatedClient, Forbidden> {
        if self.forbids(Setting::LegacyCrypto) {
            return Err(Forbidden::SystemSsh);
        }
        Ok(OutdatedClient(()))
    }

    pub(crate) fn updates(&self) -> Result<UpdatePermit, Forbidden> {
        match self.rule(Setting::UpdateCheck) {
            Some(Rule::Forbidden) => Err(Forbidden::Updates),
            rule => Ok(UpdatePermit {
                required: rule == Some(Rule::Required),
            }),
        }
    }

    /// Asked before a session connects, which then neither asks the user nor
    /// tells the device of the agent, and each time the device wants it.
    pub(crate) fn agent_forwarding(&self) -> Result<AgentForwarding, Forbidden> {
        self.unless_forbidden(Setting::AgentForwarding, Forbidden::AgentForwarding)?;
        Ok(AgentForwarding(()))
    }

    /// Asked before a session connects, as [`Self::agent_forwarding`], and
    /// for each connection a program makes.
    pub(crate) fn x11_forwarding(&self, kind: X11Kind) -> Result<X11Forwarding, Forbidden> {
        self.unless_forbidden(Setting::X11Forwarding, Forbidden::X11Forwarding)?;
        if kind == X11Kind::Full {
            self.unless_forbidden(Setting::FullX11Forwarding, Forbidden::FullX11Forwarding)?;
        }
        Ok(X11Forwarding(()))
    }

    pub(crate) fn port_forwards(&self) -> Result<PortForwards, Forbidden> {
        self.unless_forbidden(Setting::PortForwards, Forbidden::PortForwards)?;
        Ok(PortForwards(()))
    }

    pub(crate) fn script_tunnels(&self) -> Result<ScriptTunnels, Forbidden> {
        self.unless_forbidden(Setting::ScriptTunnels, Forbidden::ScriptTunnels)?;
        Ok(ScriptTunnels(()))
    }

    pub(crate) fn temporary_servers(&self) -> Result<TemporaryServers, Forbidden> {
        self.unless_forbidden(Setting::TemporaryServers, Forbidden::TemporaryServers)?;
        Ok(TemporaryServers(()))
    }

    pub(crate) fn script_jobs(&self) -> Result<ScriptJobs, Forbidden> {
        self.unless_forbidden(Setting::ScriptJobs, Forbidden::ScriptJobs)?;
        Ok(ScriptJobs(()))
    }

    /// Asked before the user is, and again as the program starts.
    pub(crate) fn proxy_commands(&self) -> Result<ProxyCommands, Forbidden> {
        self.unless_forbidden(Setting::ProxyCommands, Forbidden::ProxyCommands)?;
        Ok(ProxyCommands(()))
    }

    /// The error says where workspaces may be opened from. A folder that is
    /// not there yet is judged as the one it would be.
    pub(crate) fn open_workspace(&self, root: &Path) -> Result<OpenWorkspace, String> {
        let Some(Rule::SetTo(folders)) = self.rule(Setting::WorkspaceFolders) else {
            return Ok(OpenWorkspace(()));
        };
        // Followed to where it is, also on a share: it is about to be opened.
        let here = real_path(root, &std::env::current_dir().unwrap_or_default());
        if folders
            .iter()
            .any(|folder| is_within(&here, Path::new(folder)))
        {
            return Ok(OpenWorkspace(()));
        }
        let (named, more) = folders.split_at(folders.len().min(FOLDERS_NAMED));
        let more = match more.len() {
            0 => String::new(),
            more => format!(" and {more} more"),
        };
        Err(format!(
            "your organisation allows workspaces in these folders only: {}{more}",
            named.join(", ")
        ))
    }

    fn unless_forbidden(&self, setting: Setting, why: Forbidden) -> Result<(), Forbidden> {
        if self.forbids(setting) {
            return Err(why);
        }
        Ok(())
    }

    /// How logins to jump hosts are shared, where the user chose `chosen`.
    pub(crate) fn jump_sharing(&self, chosen: JumpSharing) -> JumpSharing {
        if self.forbids(Setting::SharedJumpLogins) {
            return JumpSharing::never();
        }
        match self.jump_logins_shared_within() {
            Some(minutes) => JumpSharing {
                longest: chosen
                    .longest
                    .min(Duration::from_secs(u64::from(minutes) * 60)),
                ..chosen
            },
            None => chosen,
        }
    }

    fn jump_logins_shared_within(&self) -> Option<u32> {
        self.minutes(Setting::SharedJumpLoginMinutes)
    }

    /// The minutes the policy sets `setting` to.
    fn minutes(&self, setting: Setting) -> Option<u32> {
        self.rule(setting)?.value()?.parse().ok()
    }

    /// Asked by what opens a session ([`crate::session`]) and by what starts
    /// a job ([`crate::job::start`]).
    pub(crate) fn session_logs(&self) -> SessionLogs {
        SessionLogs {
            required: self.rule(Setting::SessionLogs) == Some(Rule::Required),
        }
    }

    /// Where this user's logs go if the policy says where: a folder of their
    /// own in the one it names, as what is logged is for its user alone.
    pub(crate) fn log_root(&self) -> Option<PathBuf> {
        match self.rule(Setting::LogFolder) {
            Some(Rule::Set(folder)) => Some(Path::new(&folder).join(user_folder())),
            _ => None,
        }
    }

    /// Asked by whatever reads a login from the keychain or saves one there
    /// ([`crate::credentials::ActiveStore`], the headless binary). Moving them
    /// between the keychain and the vault needs no permit.
    pub fn logins_in_keychain(&self) -> Result<LoginsInKeychain, Forbidden> {
        let not_read_yet = |part: &Part| matches!(part.state, State::KeptAway { kept: false, .. });
        let mut saying = (self.parts().into_iter())
            .map(|(_, part)| part)
            .filter(|part| part.rules.contains_key(&Setting::Vault))
            .peekable();
        if saying.peek().is_none() {
            return Ok(LoginsInKeychain(()));
        }
        Err(match saying.all(not_read_yet) {
            true => Forbidden::LoginsInKeychainForNow,
            false => Forbidden::LoginsInKeychain,
        })
    }

    /// After how many minutes without input the vault locks (0: never), where
    /// the user chose `chosen`: the policy's, unless theirs are fewer.
    pub(crate) fn vault_lock_minutes(&self, chosen: u32) -> u32 {
        match self.vault_locks_within() {
            Some(most) if chosen == 0 || chosen > most => most,
            _ => chosen,
        }
    }

    fn vault_locks_within(&self) -> Option<u32> {
        self.minutes(Setting::VaultLockMinutes)
    }

    /// Whether the vault locks with the computer, where the user chose
    /// `chosen`.
    pub(crate) fn vault_locks_with_computer(&self, chosen: bool) -> bool {
        chosen || self.rule(Setting::VaultLockWithComputer).is_some()
    }

    /// The syslog server the policy names.
    pub(crate) fn log_syslog(&self) -> Option<SyslogAddress> {
        match self.rule(Setting::LogSyslog) {
            Some(Rule::Set(address)) => address.parse().ok(),
            _ => None,
        }
    }
}

// --- Reading it again and again ---------------------------------------------

/// When a [`Watcher`] reads.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Timing {
    /// Between two readings.
    pub every: Duration,
    /// Until a policy, or a part of it, that is gone is looked for again: it
    /// counts as gone only when it is still not there. An editor or a
    /// package that replaces the file takes it away for a moment.
    pub gone: Duration,
    /// The same for a process that has just started and finds the policy's
    /// folder without a file, or an empty one.
    pub folder_only: Duration,
    /// Until a file kept from being read is tried again.
    pub kept_away: Duration,
    /// For how long, and how often, the first reading is tried again before
    /// everything the policy might forbid is.
    pub first_tries: Duration,
    pub first_retry: Duration,
    /// How long the first decision waits for the first reading, counted
    /// from [`Watcher::start`].
    pub first_answer: Duration,
    /// How long [`Watcher::report_once`] and [`Watcher::notices_once`] wait
    /// for the names of the accounts they list.
    pub names: Duration,
}

impl Default for Timing {
    fn default() -> Self {
        Self {
            every: Duration::from_secs(60),
            gone: Duration::from_secs(5),
            folder_only: Duration::from_millis(500),
            kept_away: Duration::from_secs(5),
            first_tries: Duration::from_secs(1),
            first_retry: Duration::from_millis(100),
            first_answer: Duration::from_secs(5),
            names: Duration::from_secs(2),
        }
    }
}

/// Reads a policy on a thread of its own for as long as it lives.
pub struct Watcher {
    shared: Arc<Shared>,
}

type Listener = Box<dyn Fn() + Send + Sync>;

/// One of the places a policy is read from, and what came of it so far.
struct Reader {
    source: Source,
    /// Its name for the user.
    at: String,
    read: Box<dyn FnMut() -> Reading + Send>,
    judgement: Judgement,
}

struct Shared {
    /// The file's name for the user.
    file: String,
    timing: Timing,
    known: Mutex<Known>,
    answered: Condvar,
    listeners: Mutex<Vec<Listener>>,
}

#[derive(Default)]
struct Known {
    /// Where to read, until the thread has them.
    readers: Option<Vec<Reader>>,
    started: Option<Instant>,
    policy: Option<Arc<Policy>>,
    /// The system was asked what the accounts of `policy` are called.
    names_asked: bool,
    /// When the file last said something.
    read_at: Option<SystemTime>,
}

impl Watcher {
    /// The policy at `place`. Nothing is read before [`Self::start`] or the
    /// first question.
    pub fn new(place: Place, timing: Timing) -> Self {
        let file = place.file().to_path_buf();
        Self::reading_with(file, timing, move || place.read())
    }

    /// The same with any way to read the file; `file` is only named.
    #[doc(hidden)]
    pub fn reading_with(
        file: PathBuf,
        timing: Timing,
        read: impl FnMut() -> Reading + Send + 'static,
    ) -> Self {
        let file = file.display().to_string();
        let reader = Reader {
            source: Source::File,
            at: file.clone(),
            read: Box::new(read),
            judgement: Judgement::default(),
        };
        Self {
            shared: Arc::new(Shared {
                file,
                timing,
                known: Mutex::new(Known {
                    readers: Some(vec![reader]),
                    ..Known::default()
                }),
                answered: Condvar::new(),
                listeners: Mutex::default(),
            }),
        }
    }

    /// The same with what Group Policy wrote, as `read` finds it. Without
    /// effect once it has started.
    #[doc(hidden)]
    pub fn and_group_policy(self, read: impl FnMut() -> Reading + Send + 'static) -> Self {
        if let Some(readers) = &mut self.shared.known().readers {
            readers.push(Reader {
                source: Source::GroupPolicy,
                at: GROUP_POLICY_KEY.into(),
                read: Box::new(read),
                judgement: Judgement::default(),
            });
        }
        self
    }

    /// Starts the reading thread, once.
    pub fn start(&self) {
        let mut known = self.shared.known();
        let Some(readers) = known.readers.take() else {
            return;
        };
        known.started = Some(Instant::now());
        drop(known);
        let shared = Arc::downgrade(&self.shared);
        // Readers that did not get their thread are asked here instead: a
        // process with no threads left must not be without its policy.
        let waiting = Arc::new(Mutex::new(Some(readers)));
        let mine = waiting.clone();
        let spawned = thread::Builder::new().name("policy".into()).spawn(move || {
            let readers = mine.lock().unwrap_or_else(PoisonError::into_inner).take();
            if let Some(readers) = readers {
                read_on(&shared, readers);
            }
        });
        if spawned.is_err() {
            let readers = waiting
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .take();
            if let Some(mut readers) = readers {
                let readings = readers.iter_mut().map(|reader| (reader.read)()).collect();
                let (policy, _) = judged(&mut readers, readings, &self.shared.timing);
                // Nobody will ask for the names either.
                self.shared.publish(policy, true);
            }
        }
    }

    /// The policy as last read. Waits only for the first reading, and for
    /// that no longer than [`Timing::first_answer`]; without an answer by
    /// then, everything the policy might forbid is, until there is one.
    pub fn in_force(&self) -> Arc<Policy> {
        let mut known = self.shared.known();
        if known.started.is_none() {
            drop(known);
            self.start();
            known = self.shared.known();
        }
        loop {
            if let Some(policy) = &known.policy {
                return policy.clone();
            }
            let waited = known.started.map_or(Duration::ZERO, |at| at.elapsed());
            let Some(left) = self
                .shared
                .timing
                .first_answer
                .checked_sub(waited)
                .filter(|left| !left.is_zero())
            else {
                let policy = Arc::new(Policy {
                    file: Part::kept_away(
                        self.shared.file.clone(),
                        "reading it takes too long".into(),
                    ),
                    ..Policy::default()
                });
                known.policy = Some(policy.clone());
                self.shared.answered.notify_all();
                return policy;
            };
            known = self
                .shared
                .answered
                .wait_timeout(known, left)
                .unwrap_or_else(PoisonError::into_inner)
                .0;
        }
    }

    /// [`Policy::report`] of what is in force, with when it was read. An
    /// account the system has not named yet is there by its number;
    /// [`Self::on_change`] tells when it has.
    pub fn report(&self) -> PolicyReport {
        self.report_of(&self.in_force())
    }

    /// The same for a program that asks once and ends: waits for the names,
    /// if there are any to come, no longer than [`Timing::names`].
    pub fn report_once(&self) -> PolicyReport {
        self.report_of(&self.named(true))
    }

    /// [`Policy::notices`], waiting as [`Self::report_once`] does, but only
    /// for a name that is in them.
    pub fn notices_once(&self) -> Vec<String> {
        self.named(false).notices()
    }

    /// The policy in force, once the system was asked what those who should
    /// not be able to change it are called; `others`: and those who may.
    fn named(&self, others: bool) -> Arc<Policy> {
        let mut policy = self.in_force();
        let until = Instant::now() + self.shared.timing.names;
        let mut known = self.shared.known();
        loop {
            if let Some(latest) = &known.policy {
                policy = latest.clone();
            }
            let to_come = !known.names_asked && policy.accounts(others).any(Account::has_a_name);
            let left = until.saturating_duration_since(Instant::now());
            if !to_come || left.is_zero() {
                return policy;
            }
            known = self
                .shared
                .answered
                .wait_timeout(known, left)
                .unwrap_or_else(PoisonError::into_inner)
                .0;
        }
    }

    fn report_of(&self, policy: &Policy) -> PolicyReport {
        let read_at = self.shared.known().read_at;
        PolicyReport {
            read_at_ms: read_at
                .and_then(|at| at.duration_since(UNIX_EPOCH).ok())
                .and_then(|since| u64::try_from(since.as_millis()).ok()),
            ..policy.report()
        }
    }

    /// Calls `changed` (on the reading thread) each time something of the
    /// policy or its notices has changed. The first reading counts only if
    /// it came too late.
    pub fn on_change(&self, changed: impl Fn() + Send + Sync + 'static) {
        self.shared
            .listeners
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(Box::new(changed));
    }
}

impl Shared {
    fn known(&self) -> MutexGuard<'_, Known> {
        self.known.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// `names_asked`: no names of its accounts are still to come.
    fn publish(&self, policy: Policy, names_asked: bool) {
        let changed = {
            let mut known = self.known();
            // A failed attempt does not make the rules before it newer.
            if policy
                .parts()
                .iter()
                .all(|(_, part)| part.state == State::Read)
            {
                known.read_at = Some(SystemTime::now());
            }
            known.names_asked = names_asked;
            let changed = known.policy.as_deref().is_some_and(|old| *old != policy);
            if changed || known.policy.is_none() {
                known.policy = Some(Arc::new(policy));
            }
            changed
        };
        self.answered.notify_all();
        if changed {
            let listeners = self
                .listeners
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            for listener in listeners.iter() {
                listener();
            }
        }
    }
}

/// The first reading of a process, which knows nothing of an earlier one: a
/// policy that is just being replaced is given a moment.
fn first_reading(reader: &mut Reader, timing: &Timing) -> Reading {
    let mut reading = (reader.read)();
    let begun = Instant::now();
    while matches!(reading, Reading::KeptAway { .. }) && begun.elapsed() < timing.first_tries {
        thread::sleep(timing.first_retry);
        reading = (reader.read)();
    }
    let being_replaced = match &reading {
        Reading::Absent { folder } => *folder,
        Reading::Read(read) => read.bytes.is_empty(),
        Reading::Values(read) => read.being_written,
        _ => false,
    };
    if being_replaced {
        thread::sleep(timing.folder_only);
        reading = (reader.read)();
    }
    reading
}

/// What `readings`, one of each of `readers`, come to, and how long to wait
/// before the next ones.
fn judged(readers: &mut [Reader], readings: Vec<Reading>, timing: &Timing) -> (Policy, Duration) {
    let mut policy = Policy::default();
    let mut again = Again::AsUsual;
    for (reader, reading) in readers.iter_mut().zip(readings) {
        let (part, when) = reader.judgement.take(&reader.at, reading);
        *policy.part(reader.source) = part;
        again = again.max(when);
    }
    let pause = match again {
        Again::AsUsual => timing.every,
        Again::KeptAway => timing.kept_away,
        Again::Gone => timing.gone,
    };
    (policy, pause)
}

/// The reading thread: ends once the watcher is gone.
fn read_on(shared: &Weak<Shared>, mut readers: Vec<Reader>) {
    let Some(timing) = shared.upgrade().map(|shared| shared.timing) else {
        return;
    };
    let mut readings: Vec<Reading> = readers
        .iter_mut()
        .map(|reader| first_reading(reader, &timing))
        .collect();
    // What the accounts are called, once asked (`None`: nobody knows).
    let mut asked: HashMap<Account, Option<String>> = HashMap::new();
    loop {
        let (mut policy, pause) = judged(&mut readers, readings, &timing);
        policy.name(&asked);
        let accounts: Vec<Account> = policy
            .accounts(true)
            .filter(|account| !asked.contains_key(account))
            .cloned()
            .collect();
        {
            let Some(shared) = shared.upgrade() else {
                return;
            };
            shared.publish(policy.clone(), accounts.is_empty());
        }
        // Only now: the system can take its time to answer.
        if !accounts.is_empty() {
            for account in accounts {
                let name = account.look_up();
                asked.insert(account, name);
            }
            policy.name(&asked);
            if let Some(shared) = shared.upgrade() {
                shared.publish(policy, true);
            }
        }
        thread::sleep(pause);
        if shared.strong_count() == 0 {
            return;
        }
        readings = readers.iter_mut().map(|reader| (reader.read)()).collect();
    }
}

impl Policy {
    /// Those who can change it and should not; `others`: and those who may.
    fn accounts(&self, others: bool) -> impl Iterator<Item = &Account> {
        self.parts().into_iter().flat_map(move |(_, part)| {
            (part.changeable_by.iter()).chain(part.others.iter().filter(move |_| others))
        })
    }

    fn name(&mut self, asked: &HashMap<Account, Option<String>>) {
        self.names = self
            .accounts(true)
            .filter_map(|account| Some((account.clone(), asked.get(account)?.clone()?)))
            .collect();
    }
}

/// When to read again. All readers do so together, and the last of these
/// that one of them wants counts: what is gone must have been so for a while.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Again {
    AsUsual,
    KeptAway,
    Gone,
}

/// What one reading after the other of a [`Reader`] comes to.
#[derive(Default)]
struct Judgement {
    /// What the last reading that said something came to: rules, or that
    /// there is none.
    good: Option<Part>,
    /// What was made of the last reading.
    shown: Option<Part>,
    /// The rules the last reading was without.
    missing: Vec<Setting>,
}

impl Judgement {
    fn take(&mut self, at: &str, reading: Reading) -> (Part, Again) {
        let (part, again) = self.weigh(at, reading);
        self.shown = Some(part.clone());
        (part, again)
    }

    fn weigh(&mut self, at: &str, reading: Reading) -> (Part, Again) {
        let at = at.to_owned();
        // What it said before, for as long as it cannot be read.
        let before = self.good.clone().filter(Part::is_set);
        match reading {
            Reading::Absent { .. } => self.accept(Part::default()),
            Reading::Read(read) => {
                let part = Part::of_file(at.clone(), read);
                match part.state {
                    State::Read => self.accept(part),
                    State::Unreadable { reason, .. } | State::KeptAway { reason, .. } => {
                        self.unreadable(at, before, reason)
                    }
                }
            }
            Reading::Values(read) => self.accept(Part::of_values(at, read)),
            Reading::Unreadable(reason) => self.unreadable(at, before, reason),
            Reading::KeptAway { reason, exists } => {
                let part = match (before, &self.good) {
                    (Some(before), _) => Part {
                        state: State::KeptAway { reason, kept: true },
                        ..before
                    },
                    // There was none a moment ago, and nothing says
                    // there is one now.
                    (None, Some(none)) if !exists => {
                        self.shown.clone().unwrap_or_else(|| none.clone())
                    }
                    _ => Part::kept_away(at, reason),
                };
                (part, Again::KeptAway)
            }
        }
    }

    fn unreadable(&mut self, at: String, before: Option<Part>, reason: String) -> (Part, Again) {
        let state = |kept| State::Unreadable { reason, kept };
        let part = match before {
            Some(before) => Part {
                state: state(true),
                ..before
            },
            None => Part {
                at: Some(at),
                state: state(false),
                ..Part::default()
            },
        };
        (part, Again::AsUsual)
    }

    /// `new` was read; but a rule that has gone since the last reading is
    /// gone only when the next one does not have it either.
    fn accept(&mut self, new: Part) -> (Part, Again) {
        let missing: Vec<Setting> = self
            .good
            .iter()
            .flat_map(|good| &good.rules)
            .filter(|(setting, rule)| new.rules.get(setting) != Some(rule))
            .map(|(setting, _)| *setting)
            .collect();
        let confirmed = missing.iter().all(|gone| self.missing.contains(gone));
        self.missing = missing;
        match &self.good {
            Some(good) if !confirmed => (good.clone(), Again::Gone),
            _ => {
                self.missing.clear();
                self.good = Some(new.clone());
                (new, Again::AsUsual)
            }
        }
    }
}

// --- This computer's --------------------------------------------------------

/// The environment variable that names a policy file for a test run
/// ([`crate::launch::SMOKE_ARGUMENT`], the headless binary's
/// `--test-run`). Ignored without that argument, and on a computer with a
/// policy of its own: it can add rules and never remove any.
pub const POLICY_FILE_VARIABLE: &str = "ENODIX_POLICY_FILE";

/// How often a test run's file is read again.
const TEST_RUN_EVERY: Duration = Duration::from_secs(1);

static OF_THIS_COMPUTER: OnceLock<Watcher> = OnceLock::new();

/// In place of this computer's, in the tests.
static REPLACED: Mutex<Option<Arc<Policy>>> = Mutex::new(None);

fn of_this_computer() -> &'static Watcher {
    OF_THIS_COMPUTER.get_or_init(|| {
        with_group_policy(match Place::of_this_computer() {
            Ok(place) => Watcher::new(place, Timing::default()),
            Err(reason) => Watcher::reading_with(
                PathBuf::from(places::usual_file()),
                Timing::default(),
                move || Reading::Unreadable(reason.clone()),
            ),
        })
    })
}

/// Group Policy is Windows' own: elsewhere there is the file alone.
fn with_group_policy(watcher: Watcher) -> Watcher {
    #[cfg(windows)]
    let watcher = watcher.and_group_policy(places::read_group_policy);
    watcher
}

/// Starts reading this computer's policy. The app and the headless binary
/// call it before anything else, so that the answer is there when the first
/// decision needs it; whoever forgets waits a moment longer, no more.
pub fn start() {
    // Asking Windows where the file is takes some milliseconds: not here.
    let started = thread::Builder::new()
        .name("policy start".into())
        .spawn(|| of_this_computer().start());
    if started.is_err() {
        of_this_computer().start();
    }
}

/// [`start`] for a test run: `file` counts as long as this computer has no
/// policy file of its own, and beside what Group Policy says. Who can write
/// it is not asked, and it is read every second. To be called before anything
/// asks for the policy; without effect afterwards.
pub fn start_test_run(file: PathBuf) {
    let _ = OF_THIS_COMPUTER.get_or_init(|| {
        let own = match Place::of_this_computer() {
            Ok(own) if !matches!(own.read(), Reading::Absent { .. }) => {
                return with_group_policy(Watcher::new(own, Timing::default()));
            }
            own => own.ok(),
        };
        let test = Place::for_tests(
            &file,
            Writers {
                anyone: true,
                ..Writers::default()
            },
        );
        let timing = Timing {
            every: TEST_RUN_EVERY,
            gone: TEST_RUN_EVERY,
            ..Timing::default()
        };
        with_group_policy(Watcher::reading_with(file, timing, move || {
            match own.as_ref().map(Place::read) {
                Some(Reading::Absent { .. }) | None => test.read(),
                // Put there since.
                Some(own) => own,
            }
        }))
    });
    of_this_computer().start();
}

/// The policy of this computer as last read ([`Watcher::in_force`]): what
/// every decision asks.
pub fn in_force() -> Arc<Policy> {
    replaced().unwrap_or_else(|| of_this_computer().in_force())
}

fn replaced() -> Option<Arc<Policy>> {
    REPLACED
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .clone()
}

/// The policy of this computer in plain words ([`Watcher::report`]).
pub fn report() -> PolicyReport {
    match replaced() {
        Some(policy) => policy.report(),
        None => of_this_computer().report(),
    }
}

/// [`report`] for a program that asks once and ends
/// ([`Watcher::report_once`]).
pub fn report_once() -> PolicyReport {
    match replaced() {
        Some(policy) => policy.report(),
        None => of_this_computer().report_once(),
    }
}

/// What everybody is told of this computer's policy, for a program that asks
/// once and ends ([`Watcher::notices_once`]).
pub fn notices_once() -> Vec<String> {
    match replaced() {
        Some(policy) => policy.notices(),
        None => of_this_computer().notices_once(),
    }
}

/// Calls `changed` each time this computer's policy has changed
/// ([`Watcher::on_change`]).
pub fn on_change(changed: impl Fn() + Send + Sync + 'static) {
    of_this_computer().on_change(changed);
}

/// Puts `policy` in the place of this computer's for the whole process, for
/// the tests: the program never calls this (a test looks).
#[doc(hidden)]
pub fn replace_for_tests(policy: Option<Policy>) {
    *REPLACED.lock().unwrap_or_else(PoisonError::into_inner) = policy.map(Arc::new);
}

impl Policy {
    /// The policy a file with this text would be, for the tests.
    #[doc(hidden)]
    pub fn for_tests(text: &str) -> Self {
        let read = FileRead {
            bytes: text.as_bytes().to_vec(),
            ..FileRead::default()
        };
        Self {
            file: Part::of_file(places::usual_file().into(), read),
            ..Self::default()
        }
    }
}

// --- Checking a file before it is rolled out --------------------------------

/// What a policy file says, wherever it is ([`check_file`]).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FileCheck {
    pub file: String,
    pub settings: Vec<AppliedSetting>,
    pub mistakes: Vec<Mistake>,
    /// Nothing is wrong with it. Stricter than the program is: an unknown
    /// key fails too.
    pub passed: bool,
}

/// What [`check_file`] does not look at, to be said with its result.
pub const OWNER_NOT_CHECKED: &str =
    "Who can change the file was not checked: that depends on where it is put.";

/// Reads the policy file `file` as the program would, to see before it is
/// rolled out what it does. The error is why it cannot be read.
pub fn check_file(file: &Path) -> Result<FileCheck, String> {
    let name = file.display();
    let failed = |reason: String| format!("{name}: {reason}");
    if file.is_dir() {
        return Err(failed("it is a folder, not a file".into()));
    }
    let mut bytes = Vec::new();
    File::open(file)
        .and_then(|file| file.take(MAX_FILE_BYTES as u64 + 1).read_to_end(&mut bytes))
        .map_err(|error| failed(error.to_string()))?;
    if bytes.len() > MAX_FILE_BYTES {
        return Err(failed("it is larger than 256 KiB".into()));
    }
    let contents = text::read(&bytes).map_err(failed)?;
    Ok(FileCheck {
        file: name.to_string(),
        settings: contents
            .rules
            .iter()
            .map(|(&setting, rule)| AppliedSetting::of(setting, rule, Source::File))
            .collect(),
        passed: contents.mistakes.is_empty(),
        mistakes: contents.mistakes,
    })
}
