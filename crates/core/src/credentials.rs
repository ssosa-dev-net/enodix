//! Credential profiles: named logins (a username; a password, a private
//! key file with an optional passphrase, or the SSH agent; and an optional
//! enable secret)
//! that hosts use through the inherited `credential_profile` setting.
//!
//! Profiles live in a [`CredentialStore`], never in the workspace: the
//! workspace files only name a profile, so a shared workspace lets each
//! person keep their own secret under the same name. A store keeps
//! profiles per workspace ([`Workspace::credential_scope`], its stable
//! identifier; see [`prepare_workspace`]) and matches
//! names ignoring case. [`KeychainStore`] is the operating system's
//! keychain (Windows Credential Manager), [`FolderKeychain`] the part of it
//! that belongs to one data folder; [`Vault`] is the app's own
//! encrypted file behind a master password; [`MemoryStore`] keeps them in
//! memory, for tests. [`ActiveStore`] is the one the app uses: the keychain,
//! or the vault when its file exists.
//!
//! [`Profiles`] is what the app works with: it lists, saves and deletes
//! the profiles of one workspace, and tells how a host logs in
//! ([`Profiles::login`]).
//!
//! No `Debug` output here shows a secret.

use crate::names;
use crate::policy::Forbidden;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

use crate::session::{
    AgentKeyChoice, HopOwner, JumpHost, KeyOwner, ManagedAuth, Proxy, ProxyLogin, ProxyRoute,
    SerialTarget, SharedJumps, SshAgent, SshAuth, SshTarget, SystemSshHost, SystemSshJumps,
    TelnetTarget, DEFAULT_SSH_PORT,
};
use crate::workspace::{Folder, HostId, JumpChainError, Protocol, ResolvedHost, Workspace};

mod access;
mod agent;
mod folder_keychain;
mod keychain;
mod locker;
mod managers;
mod places;
mod secrets;
mod vault;
mod vault_offer;

pub(crate) use access::{now_ms, Members};
pub use access::{
    AgentAccess, AgentApproval, AgentDecision, AgentQuestion, AgentRequest, AgentRequestKind,
    AgentSessionUse, AgentToken, JobGrant, AGENT_TOKEN_VARIABLE, APPROVAL_LIFETIME, CLI_NAME,
    MAX_QUESTIONS, MAX_WAITING, QUESTION_TIMEOUT, RECENT_REQUESTS, REFUSALS_BEFORE_DELAY,
    REFUSAL_DELAY, REFUSED,
};
#[cfg(windows)]
pub(crate) use agent::current_user_sid;
pub use agent::{
    AgentEndpoint, AgentError, AgentServer, AgentSessions, AgentStore, AgentTunnels,
    HostCredentials, NamedSecret, AGENT_SOCKET,
};
pub use folder_keychain::{FolderKeychain, KEYCHAIN_NAMES_FILE};
pub use keychain::{CopiedEntries, KeychainStore, RemovedEntries};
pub use locker::{Moment, VaultLocker, MAX_IDLE_LOCK_MINUTES};
pub(crate) use managers::Wanted;
pub use managers::{
    FailureReason, ManagedDraft, ManagedLogin, ManagedSecret, ManagerProgram, SecretFailure,
    SecretLookups, SecretManager, SecretPrograms, SecretPurpose, SecretReference, WaitingLookup,
    LOOKUP_HOLD, LOOKUP_TIME_LIMIT, UNATTENDED_TIME_LIMIT,
};
use places::KeptOfScope;
pub use places::{
    logins_digest, AddressChange, AddressChanges, FolderAccess, LoginPlace, LoginPlaces, LoginWay,
    FILE_NAME as LOGIN_PLACES_FILE,
};
pub(crate) use secrets::validate_name as validate_secret_name;
pub use secrets::{SecretError, SecretValue, Secrets, MAX_SECRET_NAME};
pub use vault::{
    vault_file, vault_missing, vault_record_file, ActiveStore, KdfParams, KeptLogin, LoginChoice,
    LoginKind, OlderVaultFile, OtherLogins, UndecidedLogin, Vault, VaultError, VaultStatus,
    VAULT_FILE, VAULT_LOCK_FILE, VAULT_RECORD_FILE,
};
pub use vault_offer::{vault_offer_file, VAULT_OFFER_FILE};

/// The longest profile name accepted, in characters.
pub const MAX_PROFILE_NAME: usize = 100;

/// A named login, secrets included.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CredentialProfile {
    pub name: String,
    pub username: String,
    pub auth: ProfileAuth,
    /// Kept for devices that ask for one; nothing sends it automatically
    /// yet.
    pub enable_secret: Option<String>,
}

/// How a profile logs in.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ProfileAuth {
    Password {
        password: String,
    },
    /// The key stays in its file; the profile only refers to it.
    PrivateKey {
        key_file: PathBuf,
        passphrase: Option<String>,
    },
    /// The keys of the SSH agent this computer runs
    /// ([`SshAgent::System`]); no secret is stored. `key` names the one to
    /// try first (a fingerprint or a comment from the agent's list), or
    /// alone with `only_this_key` (#122); both are optional, so profiles
    /// kept before they existed read as before.
    Agent {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        key: Option<String>,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        only_this_key: bool,
    },
    /// One of the above whose password or passphrase, or the profile's
    /// enable secret, is in a secret manager (#177): the profile holds
    /// where. A variant of its own, so that a version of the app that does
    /// not know it reads no profile at all rather than an empty password.
    Managed(Box<ManagedLogin>),
}

impl ProfileAuth {
    /// The login itself, wherever its secret is.
    pub fn kind(&self) -> &Self {
        match self {
            Self::Managed(managed) => &managed.auth,
            auth => auth,
        }
    }

    /// Where its secrets are, if a secret manager keeps any.
    pub fn managed(&self) -> Option<&ManagedLogin> {
        match self {
            Self::Managed(managed) => Some(managed),
            _ => None,
        }
    }

    fn ssh_auth(&self, owner: Option<Box<KeyOwner>>) -> SshAuth {
        match self {
            // Its caller asks the manager for the secret, if it keeps it.
            Self::Managed(managed) => managed.auth.ssh_auth(owner),
            Self::Password { password } => SshAuth::Password(password.clone()),
            Self::PrivateKey {
                key_file,
                passphrase,
            } => SshAuth::PrivateKey {
                key_file: key_file.clone(),
                passphrase: passphrase.clone(),
                owner,
            },
            Self::Agent {
                key: Some(key),
                only_this_key,
            } if !key.trim().is_empty() => SshAuth::AgentKey(
                SshAgent::System,
                AgentKeyChoice {
                    key: key.trim().to_owned(),
                    only: *only_this_key,
                },
            ),
            Self::Agent { .. } => SshAuth::Agent(SshAgent::System),
        }
    }
}

impl CredentialProfile {
    /// This profile with `username`. A profile wipes its secrets when
    /// dropped, so it cannot be built from another with `..` (#355).
    pub fn with_username(mut self, username: impl Into<String>) -> Self {
        self.username = username.into();
        self
    }

    /// This profile logging in with `auth`, the old one wiped.
    pub fn with_auth(mut self, auth: ProfileAuth) -> Self {
        self.auth = auth;
        self
    }

    /// This profile with the enable secret `secret`, the old one wiped.
    pub fn with_enable_secret(mut self, secret: impl Into<String>) -> Self {
        zeroize::Zeroize::zeroize(&mut self.enable_secret);
        self.enable_secret = Some(secret.into());
        self
    }

    /// What to ask a secret manager for its password or key passphrase, if
    /// one keeps it (#177); `scope` is where the profile is kept.
    pub(crate) fn wanted_login(&self, scope: &str) -> Option<Wanted> {
        let managed = self.auth.managed()?;
        Some(Wanted {
            reference: managed.secret.clone()?,
            what: match &managed.auth {
                ProfileAuth::PrivateKey { .. } => SecretPurpose::Passphrase,
                _ => SecretPurpose::Password,
            },
            scope: scope.to_owned(),
            profile: self.name.clone(),
        })
    }

    /// The same for its enable secret.
    pub(crate) fn wanted_enable(&self, scope: &str) -> Option<Wanted> {
        Some(Wanted {
            reference: self.auth.managed()?.enable_secret.clone()?,
            what: SecretPurpose::EnableSecret,
            scope: scope.to_owned(),
            profile: self.name.clone(),
        })
    }

    /// Overwrites the secrets in memory (a vault does it on drop).
    pub(crate) fn wipe(&mut self) {
        use zeroize::Zeroize;
        match &mut self.auth {
            ProfileAuth::Password { password } => password.zeroize(),
            ProfileAuth::PrivateKey { passphrase, .. } => passphrase.zeroize(),
            // What a managed login still keeps here wipes itself.
            ProfileAuth::Agent { .. } | ProfileAuth::Managed(_) => {}
        }
        self.enable_secret.zeroize();
    }
}

impl Drop for CredentialProfile {
    /// Every copy (a lookup's, a list's) is overwritten in memory when
    /// dropped, not only let go (#355); its auth wipes itself.
    fn drop(&mut self) {
        zeroize::Zeroize::zeroize(&mut self.enable_secret);
    }
}

impl Drop for ProfileAuth {
    /// The password or passphrase is overwritten in memory when dropped
    /// (#355).
    fn drop(&mut self) {
        use zeroize::Zeroize;
        match self {
            Self::Password { password } => password.zeroize(),
            Self::PrivateKey { passphrase, .. } => passphrase.zeroize(),
            Self::Agent { .. } | Self::Managed(_) => {}
        }
    }
}

const HIDDEN: &str = "..";

impl fmt::Debug for CredentialProfile {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CredentialProfile")
            .field("name", &self.name)
            .field("username", &self.username)
            .field("auth", &self.auth)
            .field(
                "enable_secret",
                &self.enable_secret.as_ref().map(|_| HIDDEN),
            )
            .finish()
    }
}

impl fmt::Debug for ProfileAuth {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Password { .. } => f.write_str("Password(..)"),
            Self::PrivateKey {
                key_file,
                passphrase,
            } => f
                .debug_struct("PrivateKey")
                .field("key_file", key_file)
                .field("passphrase", &passphrase.as_ref().map(|_| HIDDEN))
                .finish(),
            Self::Agent { key, only_this_key } => f
                .debug_struct("Agent")
                .field("key", key)
                .field("only_this_key", only_this_key)
                .finish(),
            Self::Managed(managed) => managed.fmt(f),
        }
    }
}

/// Where profiles and named secrets are kept: per scope (one per
/// workspace), by name, ignoring case. Profiles and secrets are kept apart:
/// one of each can have the same name.
pub trait CredentialStore: Send + Sync {
    /// Every profile kept for `scope`, in no particular order.
    fn list(&self, scope: &str) -> Result<Vec<CredentialProfile>, StoreError>;
    /// The profile called `name` (ignoring case), if there is one.
    fn get(&self, scope: &str, name: &str) -> Result<Option<CredentialProfile>, StoreError>;
    /// Every profile kept for `scope` without its secrets, for a lookup
    /// that needs no more (#355). A store that must decode a whole entry to
    /// read it (the keychain) wipes the decoded copy; one that holds its
    /// profiles in memory (the vault) copies no secret.
    fn summaries(&self, scope: &str) -> Result<Vec<ProfileSummary>, StoreError> {
        Ok(self.list(scope)?.iter().map(ProfileSummary::from).collect())
    }
    /// The profile called `name` (ignoring case) without its secrets, as
    /// [`Self::summaries`].
    fn summary(&self, scope: &str, name: &str) -> Result<Option<ProfileSummary>, StoreError> {
        Ok(self.get(scope, name)?.as_ref().map(ProfileSummary::from))
    }
    /// Keeps `profile`, replacing the one of the same name (ignoring case).
    fn put(&self, scope: &str, profile: &CredentialProfile) -> Result<(), StoreError>;
    /// Removes the profile called `name` (ignoring case); `false` if there
    /// was none.
    fn delete(&self, scope: &str, name: &str) -> Result<bool, StoreError>;

    /// The names of every secret kept for `scope`, as written, in no
    /// particular order.
    fn secret_names(&self, scope: &str) -> Result<Vec<String>, StoreError>;
    /// The value of the secret called `name` (ignoring case), if any.
    fn get_secret(&self, scope: &str, name: &str) -> Result<Option<SecretValue>, StoreError>;
    /// Keeps the secret `name`, replacing the one of the same name
    /// (ignoring case), its spelling included.
    fn put_secret(&self, scope: &str, name: &str, value: &SecretValue) -> Result<(), StoreError>;
    /// Removes the secret called `name` (ignoring case); `false` if there
    /// was none.
    fn delete_secret(&self, scope: &str, name: &str) -> Result<bool, StoreError>;

    /// Everything kept, of every scope: what moving to another store
    /// copies.
    fn contents(&self) -> Result<StoreContents, StoreError>;

    /// Calls `work` once with the store to do the steps of one change on,
    /// such as reading a profile and saving it changed. A store that several
    /// copies of the app write to at once (the vault) lets none of them in
    /// between, so that nothing one has just saved is written over with what
    /// the other read before (#520), and saves all of the steps or none.
    /// Where a store has no such thing the steps are made one by one.
    ///
    /// Only the store given to `work` is to be used in it: this one may wait
    /// for the change to end.
    fn as_one_change(&self, work: OneChange<'_>) -> Result<(), StoreError>;

    /// Whether this is a vault, and whether it is unlocked: a store that
    /// is not a vault is [`VaultStatus::Off`].
    fn vault_status(&self) -> VaultStatus {
        VaultStatus::Off
    }

    /// Why this store names its logins and gives none out, where it does:
    /// the policy requires the vault, which is off (#176). Connecting then
    /// asks for a login, as if they were not set up here.
    fn withholds_logins(&self) -> Option<Forbidden> {
        None
    }

    /// Whether every entry of `contents` could be put into this store,
    /// checked before any is: the first that could not, named. Stores with
    /// no limit of their own hold anything.
    fn check_fits(&self, contents: &StoreContents) -> Result<(), StoreError> {
        let _ = contents;
        Ok(())
    }

    /// Removes everything kept, of every scope, and checks that nothing is
    /// left: an error if something is.
    fn remove_everything(&self) -> Result<(), StoreError> {
        let everything = self.contents()?;
        for entry in &everything.profiles {
            self.delete(&entry.scope, &entry.profile.name)?;
        }
        for entry in &everything.secrets {
            self.delete_secret(&entry.scope, &entry.name)?;
        }
        left_over(&self.contents()?)
    }

    /// How long after a change this store may still show, or go back to,
    /// what it held before: a removal is looked at again that much later,
    /// and made again if it was undone. Zero: a change is there at once.
    /// Windows' Credential Manager is the one that needs it (#464).
    fn settles_within(&self) -> Duration {
        Duration::ZERO
    }

    /// What the same keychain holds that is not this store's, where that is
    /// known: for a data folder with names of its own ([`FolderKeychain`]),
    /// the entries under the installed app's. None of the calls above ever
    /// changes them.
    fn others(&self) -> Option<&dyn CredentialStore> {
        None
    }
}

/// The steps of one change ([`CredentialStore::as_one_change`]).
pub type OneChange<'a> = &'a mut dyn FnMut(&dyn CredentialStore) -> Result<(), StoreError>;

/// Makes `change` to `store` as one ([`CredentialStore::as_one_change`]):
/// nothing is saved in a store that can do so if it fails.
fn one_change<T, E: From<StoreError>>(
    store: &dyn CredentialStore,
    change: impl FnOnce(&dyn CredentialStore) -> Result<T, E>,
) -> Result<T, E> {
    let mut change = Some(change);
    let mut outcome = None;
    let saved = store.as_one_change(
        &mut |store| match change.take().map(|change| change(store)) {
            Some(Ok(done)) => {
                outcome = Some(Ok(done));
                Ok(())
            }
            Some(Err(error)) => {
                outcome = Some(Err(error));
                Err(StoreError("the change was refused".into()))
            }
            None => Ok(()),
        },
    );
    match (outcome, saved) {
        (Some(Err(error)), _) => Err(error),
        (_, Err(error)) => Err(error.into()),
        (Some(Ok(done)), Ok(())) => Ok(done),
        (None, Ok(())) => Err(StoreError("the change was not made".into()).into()),
    }
}

/// How long removing goes on in a store that undoes removals
/// ([`CredentialStore::settles_within`]) while no fewer entries are left
/// than before: then they are said to stay.
const KEEP_REMOVING_FOR: Duration = Duration::from_secs(3);

/// The rounds of a removal: remove, [`settle`](Self::settle), list what is
/// left, and [again](Self::again) while there is something, for a bounded
/// time.
struct Removal {
    settle: Duration,
    fewest: usize,
    until: Instant,
}

impl Removal {
    fn from(store: &dyn CredentialStore) -> Self {
        Self {
            settle: store.settles_within(),
            fewest: usize::MAX,
            until: Instant::now(),
        }
    }

    /// Whether to remove the `left` entries: the first time, and whenever
    /// fewer are left than ever before; else, where removals can be undone,
    /// for [`KEEP_REMOVING_FOR`].
    fn again(&mut self, left: usize) -> bool {
        let now = Instant::now();
        if left < self.fewest {
            self.fewest = left;
            self.until = now + KEEP_REMOVING_FOR;
            return true;
        }
        self.retries() && now < self.until
    }

    /// Whether a removal that was refused is worth making again.
    fn retries(&self) -> bool {
        !self.settle.is_zero()
    }

    /// Waits until the store shows what was removed, or that it was not.
    fn settle(&self) {
        std::thread::sleep(self.settle);
    }
}

/// `value` as JSON in a buffer of exactly its length, wiped when dropped:
/// a growing buffer would leave the parts it outgrew, secrets in the clear,
/// in freed memory.
pub(crate) fn encoded_exactly(
    value: &impl Serialize,
) -> serde_json::Result<zeroize::Zeroizing<Vec<u8>>> {
    struct Length(usize);
    impl std::io::Write for Length {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            self.0 += bytes.len();
            Ok(bytes.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    let mut length = Length(0);
    serde_json::to_writer(&mut length, value)?;
    let mut buffer = zeroize::Zeroizing::new(Vec::with_capacity(length.0));
    serde_json::to_writer(&mut *buffer, value)?;
    Ok(buffer)
}

/// An error naming what `contents` still holds, if anything.
fn left_over(contents: &StoreContents) -> Result<(), StoreError> {
    if contents.is_empty() {
        return Ok(());
    }
    Err(StoreError(still_there(
        contents.profiles.len(),
        contents.secrets.len(),
    )))
}

/// "3 profiles and 1 secret are still there after being removed".
fn still_there(profiles: usize, secrets: usize) -> String {
    format!(
        "{} are still there after being removed",
        counted(profiles, secrets)
    )
}

/// "3 profiles and 1 secret".
fn counted(profiles: usize, secrets: usize) -> String {
    let plural = |count: usize, one: &str| {
        if count == 1 {
            format!("1 {one}")
        } else {
            format!("{count} {one}s")
        }
    };
    format!(
        "{} and {}",
        plural(profiles, "profile"),
        plural(secrets, "secret")
    )
}

/// Everything a store keeps, across scopes, in no particular order.
/// `Debug` hides the secrets.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct StoreContents {
    pub profiles: Vec<ScopedProfile>,
    pub secrets: Vec<ScopedSecret>,
}

/// A profile and the scope it is kept under.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScopedProfile {
    pub scope: String,
    pub profile: CredentialProfile,
}

/// A named secret and the scope it is kept under.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScopedSecret {
    pub scope: String,
    /// As written.
    pub name: String,
    pub value: SecretValue,
}

impl StoreContents {
    /// Nothing kept at all.
    pub fn is_empty(&self) -> bool {
        self.profiles.is_empty() && self.secrets.is_empty()
    }

    /// The same contents in a fixed order (by scope, then name ignoring
    /// case), so that two listings compare equal whatever order the stores
    /// gave them in.
    pub fn sorted(mut self) -> Self {
        self.profiles
            .sort_by_cached_key(|p| (p.scope.clone(), p.profile.name.to_lowercase()));
        self.secrets
            .sort_by_cached_key(|s| (s.scope.clone(), s.name.to_lowercase()));
        self
    }
}

/// The store could not be read or written. The message never holds a
/// secret.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{0}")]
pub struct StoreError(pub String);

impl From<Forbidden> for StoreError {
    fn from(why: Forbidden) -> Self {
        Self(why.to_string())
    }
}

/// A store that keeps profiles and secrets in memory until it is dropped.
#[derive(Default)]
pub struct MemoryStore {
    /// By scope, then by lower-case name.
    profiles: Mutex<BTreeMap<(String, String), CredentialProfile>>,
    /// By scope, then by lower-case name: the name as written and the
    /// value.
    secrets: Mutex<BTreeMap<(String, String), (String, SecretValue)>>,
}

impl MemoryStore {
    pub fn new() -> Self {
        Self::default()
    }

    /// One that keeps `contents` to begin with.
    pub(crate) fn holding(contents: &StoreContents) -> Self {
        let store = Self::new();
        for entry in &contents.profiles {
            store.profiles().insert(
                key(&entry.scope, &entry.profile.name),
                entry.profile.clone(),
            );
        }
        for entry in &contents.secrets {
            store.secrets().insert(
                key(&entry.scope, &entry.name),
                (entry.name.clone(), entry.value.clone()),
            );
        }
        store
    }

    fn profiles(&self) -> std::sync::MutexGuard<'_, BTreeMap<(String, String), CredentialProfile>> {
        self.profiles.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn secrets(
        &self,
    ) -> std::sync::MutexGuard<'_, BTreeMap<(String, String), (String, SecretValue)>> {
        self.secrets.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

fn key(scope: &str, name: &str) -> (String, String) {
    (scope.to_owned(), name.to_lowercase())
}

impl CredentialStore for MemoryStore {
    fn list(&self, scope: &str) -> Result<Vec<CredentialProfile>, StoreError> {
        Ok(self
            .profiles()
            .iter()
            .filter(|((s, _), _)| s == scope)
            .map(|(_, profile)| profile.clone())
            .collect())
    }

    fn get(&self, scope: &str, name: &str) -> Result<Option<CredentialProfile>, StoreError> {
        Ok(self.profiles().get(&key(scope, name)).cloned())
    }

    fn put(&self, scope: &str, profile: &CredentialProfile) -> Result<(), StoreError> {
        self.profiles()
            .insert(key(scope, &profile.name), profile.clone());
        Ok(())
    }

    fn delete(&self, scope: &str, name: &str) -> Result<bool, StoreError> {
        Ok(self.profiles().remove(&key(scope, name)).is_some())
    }

    fn secret_names(&self, scope: &str) -> Result<Vec<String>, StoreError> {
        Ok(self
            .secrets()
            .iter()
            .filter(|((s, _), _)| s == scope)
            .map(|(_, (name, _))| name.clone())
            .collect())
    }

    fn get_secret(&self, scope: &str, name: &str) -> Result<Option<SecretValue>, StoreError> {
        Ok(self
            .secrets()
            .get(&key(scope, name))
            .map(|(_, value)| value.clone()))
    }

    fn put_secret(&self, scope: &str, name: &str, value: &SecretValue) -> Result<(), StoreError> {
        self.secrets()
            .insert(key(scope, name), (name.to_owned(), value.clone()));
        Ok(())
    }

    fn delete_secret(&self, scope: &str, name: &str) -> Result<bool, StoreError> {
        Ok(self.secrets().remove(&key(scope, name)).is_some())
    }

    fn contents(&self) -> Result<StoreContents, StoreError> {
        Ok(StoreContents {
            profiles: self
                .profiles()
                .iter()
                .map(|((scope, _), profile)| ScopedProfile {
                    scope: scope.clone(),
                    profile: profile.clone(),
                })
                .collect(),
            secrets: self
                .secrets()
                .iter()
                .map(|((scope, _), (name, value))| ScopedSecret {
                    scope: scope.clone(),
                    name: name.clone(),
                    value: value.clone(),
                })
                .collect(),
        })
    }

    fn as_one_change(&self, work: OneChange<'_>) -> Result<(), StoreError> {
        work(self)
    }
}

/// A profile as the user enters it to create or change one. A secret left
/// as `None` keeps the one the profile already has.
#[derive(Clone, PartialEq, Eq, Deserialize)]
pub struct ProfileDraft {
    pub name: String,
    pub username: String,
    pub auth: AuthDraft,
    /// `None` keeps it; `Some("")` removes it.
    pub enable_secret: Option<String>,
}

#[derive(Clone, PartialEq, Eq, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum AuthDraft {
    /// `None` keeps the stored password (only a password profile has one).
    Password { password: Option<String> },
    /// `passphrase`: `None` keeps it (from a key profile), `Some("")`
    /// means the key has none.
    PrivateKey {
        key_file: PathBuf,
        passphrase: Option<String>,
    },
    /// `key`: the agent's key to try first (or alone), by fingerprint or
    /// comment; `None` tries them all in the agent's order (#122).
    Agent {
        key: Option<String>,
        only_this_key: bool,
    },
}

impl fmt::Debug for ProfileDraft {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ProfileDraft")
            .field("name", &self.name)
            .field("username", &self.username)
            .finish_non_exhaustive()
    }
}

/// What the interface shows of a profile: everything but the secrets.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ProfileSummary {
    pub name: String,
    pub username: String,
    pub auth: AuthSummary,
    pub has_enable_secret: bool,
    /// Where its secrets are, if a secret manager keeps any (#177).
    #[serde(skip_serializing_if = "ManagedDraft::is_empty")]
    pub managed: ManagedDraft,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum AuthSummary {
    Password,
    PrivateKey {
        key_file: PathBuf,
        has_passphrase: bool,
    },
    Agent {
        key: Option<String>,
        only_this_key: bool,
    },
}

impl From<&CredentialProfile> for ProfileSummary {
    fn from(profile: &CredentialProfile) -> Self {
        let managed = profile
            .auth
            .managed()
            .map(|managed| ManagedDraft {
                secret: managed.secret.clone(),
                enable_secret: managed.enable_secret.clone(),
            })
            .unwrap_or_default();
        Self {
            name: profile.name.clone(),
            username: profile.username.clone(),
            auth: match profile.auth.kind() {
                // Never one in another.
                ProfileAuth::Password { .. } | ProfileAuth::Managed(_) => AuthSummary::Password,
                ProfileAuth::PrivateKey {
                    key_file,
                    passphrase,
                } => AuthSummary::PrivateKey {
                    key_file: key_file.clone(),
                    has_passphrase: passphrase.is_some() || managed.secret.is_some(),
                },
                ProfileAuth::Agent { key, only_this_key } => AuthSummary::Agent {
                    key: key.clone(),
                    only_this_key: *only_this_key,
                },
            },
            has_enable_secret: profile.enable_secret.is_some() || managed.enable_secret.is_some(),
            managed,
        }
    }
}

/// How a host logs in.
#[derive(Debug, Clone, PartialEq, Eq)]
// An `SshTarget` is large (its keepalive and anti-idle settings, #111), and
// one is built per connection, so boxing it would only add noise.
#[allow(clippy::large_enum_variant)]
pub enum HostLogin {
    /// With its profile, without asking.
    Profile {
        /// The profile's name as stored.
        profile: String,
        target: SshTarget,
    },
    /// The host names a profile this store has nothing for: the user has
    /// to set it up (or log in by hand).
    NotSetUp { profile: String },
    /// Its profile is stored here and not given out
    /// ([`CredentialStore::withholds_logins`]): the user can log in by hand.
    Withheld { profile: String, why: Forbidden },
    /// No profile: ask for a username and password.
    Prompt,
    /// Over telnet: the device asks for the login in the terminal, so
    /// nothing is asked before connecting. Connect with
    /// [`Profiles::telnet_target`].
    Telnet,
    /// Over raw TCP (#133): as telnet, and the session answers nothing.
    /// Connect with [`Profiles::raw_target`].
    Raw,
    /// Over its serial console: like telnet, the device asks for any login
    /// in the terminal. Connect with [`Profiles::serial_target`].
    Serial,
    /// Over SSH, and the host (or a jump host on the way) is at another
    /// address than its stored password last went to on this computer
    /// (#93): nothing is sent until the user confirms the new address
    /// ([`Profiles::accept_address`]); then ask again.
    Moved(AddressChanges),
}

impl From<Forbidden> for ProfileError {
    fn from(why: Forbidden) -> Self {
        Self::Store(why.into())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ProfileError {
    #[error("{0} not found")]
    NotFound(String),
    #[error("a profile called {0} already exists")]
    AlreadyExists(String),
    #[error("the credential profile {0} is not set up on this computer")]
    NotSetUp(String),
    #[error("{0}")]
    Invalid(String),
    #[error("the credential store failed: {0}")]
    Store(#[from] StoreError),
    /// The host's jump hosts cannot be worked out (missing, a loop, ...).
    #[error("{0}")]
    JumpChain(#[from] JumpChainError),
    /// The host's settings name no serial port to open.
    #[error("{0} has no serial port set; choose one in its serial line settings")]
    NoSerialPort(HostId),
    /// A stored password would go to another address than it last went to
    /// on this computer (#93): see [`HostLogin::Moved`].
    #[error("{0}")]
    AddressChanged(AddressChanges),
    /// The workspace's identifier was approved at another folder on this
    /// computer, and not at this one (#93): its stored profiles are neither
    /// used nor changed from here.
    #[error("this folder is not approved to use the credential profiles stored on this computer for the workspace {0}: approve it first")]
    FolderNotApproved(String),
    /// The secret manager the profile names did not give its secret
    /// (#177).
    #[error("{0}")]
    SecretManager(SecretFailure),
}

/// The credential profiles of one workspace.
pub struct Profiles<'a> {
    store: &'a dyn CredentialStore,
    workspace: &'a Workspace,
    scope: String,
    /// Where logins went before, and which folders may use the profiles
    /// (#93); `None`: neither is checked (tests, tools that keep nothing).
    places: Option<LoginPlaces>,
    /// The workspace's folder may use the profiles stored under its
    /// identifier ([`LoginPlaces::folder_access`]).
    approved: bool,
    /// The user's approvals of platform definitions: a definition from the
    /// workspace gives the login questions a telnet or serial session
    /// answers (#131) only once approved. `None`: only built-in ones do.
    approvals: Option<crate::approvals::Approvals>,
    /// The profiles' [`LegProfile`]s by folded name, while
    /// [`Self::logins_waiting`] runs: each read once from the store.
    memo: Mutex<Option<BTreeMap<String, Option<LegProfile>>>>,
    /// Who asks the secret managers for what they keep (#177).
    lookups: SecretLookups,
    /// The connections to jump hosts that may be shared (#125), with this
    /// workspace's resolved folder, which tells its own from a copy's.
    shared_jumps: Option<(SharedJumps, PathBuf)>,
    /// Read by a command-line user ([`Self::for_command_line`]): what a
    /// refusal asks for is said as done in the app or with the
    /// `enodix-cli` command that does it (#344, #387).
    command_line: bool,
}

/// What a leg needs of a profile: no secret.
#[derive(Clone)]
struct LegProfile {
    name: String,
    password: bool,
    enable_secret: bool,
}

/// Whether `a` and `b` name the same credential profile: ignoring
/// surrounding blanks, case and Unicode form, as profiles are found.
pub fn same_profile_name(a: &str, b: &str) -> bool {
    names::same_trimmed_name(a, b)
}

/// What a host was when this computer first saw it (#343): where its own
/// login would go, the way its protocol goes, and the profile it named.
/// Nothing has gone there yet; it is kept to compare with.
pub(crate) struct Sighting {
    pub(crate) host: HostId,
    pub(crate) way: LoginWay,
    pub(crate) place: LoginPlace,
    pub(crate) profile: Option<String>,
}

/// The [`Sighting`] of each of the hosts `ids` of `workspace`: none for a
/// host that is not there, a raw TCP one, a serial one with no port, or one
/// whose way cannot be read (#620).
pub(crate) fn sightings(workspace: &Workspace, ids: &[HostId]) -> Vec<Sighting> {
    ids.iter()
        .filter_map(|id| {
            let host = workspace.resolve_host(id)?;
            let way = match host.settings.protocol.value {
                Protocol::Ssh => LoginWay::Ssh,
                Protocol::Telnet => LoginWay::Telnet,
                Protocol::Serial => LoginWay::Serial,
                Protocol::Raw => return None,
            };
            let mut place = place_of(workspace, &host, way)?;
            if way != LoginWay::Serial {
                // Not where a login would go: seen once it can be read.
                if workspace.unreadable_way(&host).is_some() {
                    return None;
                }
                let first = workspace.first_hop(&host);
                if first.host.id == host.host.id {
                    place = place.through(first.proxy_route().map(|proxy| proxy.to_string()));
                }
            }
            Some(Sighting {
                host: host.host.id.clone(),
                way,
                place,
                profile: host
                    .settings
                    .credential_profile
                    .as_ref()
                    .map(|named| named.value.trim().to_owned()),
            })
        })
        .collect()
}

/// A host that would send the named secret to a proxy (#387): its first
/// hop goes through `proxy` and names the secret as its `proxy_login`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ProxyLoginUse {
    pub host: HostId,
    /// The proxy, as the host's `proxy` setting gives it.
    pub proxy: String,
}

/// The hosts of `workspace` that would send the named secret `secret`
/// (ignoring case) to a proxy, once it is marked as a proxy login: what
/// the user is shown before marking it from the command line (#387).
pub fn proxy_login_uses(workspace: &Workspace, secret: &str) -> Vec<ProxyLoginUse> {
    let secret = secret.trim().to_lowercase();
    let ids = workspace.tree().host_ids();
    ids.into_iter()
        .filter_map(|id| {
            let host = workspace.resolve_host(&id)?;
            let first = workspace.first_hop(&host);
            let named = first
                .settings
                .proxy_login
                .as_ref()?
                .value
                .trim()
                .to_lowercase();
            let proxy = first.proxy_address()?;
            (named == secret).then(|| ProxyLoginUse {
                host: id,
                proxy: proxy.to_string(),
            })
        })
        .collect()
}

/// Where `host`'s own login going `way` goes, before any proxy: none for a
/// serial host with no port, or a proxy login.
fn place_of(workspace: &Workspace, host: &ResolvedHost, way: LoginWay) -> Option<LoginPlace> {
    match way {
        LoginWay::Ssh => Some(LoginPlace::new(
            host.host.address.trim(),
            host.port_or(DEFAULT_SSH_PORT),
        )),
        LoginWay::Telnet => {
            let tls = host.settings.telnet_tls.value;
            // Over TLS its certificate proves the device, whatever the way.
            let jumps = (!tls).then(|| jumps_to(workspace, host)).flatten();
            Some(
                LoginPlace::new(host.host.address.trim(), host.telnet_port())
                    .with_tls(tls)
                    .behind(jumps),
            )
        }
        // The console is wherever the host's serial port leads.
        LoginWay::Serial => host
            .settings
            .serial
            .port
            .as_ref()
            .map(|port| LoginPlace::new(port.value.trim(), 0)),
        LoginWay::Proxy => None,
    }
}

/// The jump hosts `host` is reached through, as [`LoginPlace::jumps`] keeps
/// them: by where they are, so that a renamed one is the same. `None` when
/// they cannot be worked out.
pub(crate) fn jumps_to(workspace: &Workspace, host: &ResolvedHost) -> Option<Vec<String>> {
    let chain = workspace.jump_chain(host).ok()?;
    Some(
        chain
            .iter()
            .map(|jump| {
                let address = jump.host.address.trim();
                match jump.port_or(DEFAULT_SSH_PORT) {
                    DEFAULT_SSH_PORT => address.to_owned(),
                    port => format!("{address} port {port}"),
                }
            })
            .collect(),
    )
}

/// One login on the way to a host that uses a stored profile: the host, or
/// a jump host.
struct Leg {
    host: HostId,
    name: String,
    profile: String,
    now: LoginPlace,
    sends_secret: bool,
    /// The host's own profile holds an enable secret, which a script is
    /// handed whatever `enter_enable` says.
    holds_enable: bool,
    jump_host: bool,
    way: LoginWay,
}

/// `legs` as a script's logins go: with the enable secret, where the host's
/// profile holds one.
fn for_script(mut legs: Vec<Leg>) -> Vec<Leg> {
    for leg in &mut legs {
        leg.sends_secret |= leg.holds_enable;
    }
    legs
}

impl<'a> Profiles<'a> {
    pub fn new(store: &'a dyn CredentialStore, workspace: &'a Workspace) -> Self {
        Self {
            store,
            workspace,
            scope: workspace.credential_scope(),
            places: None,
            approved: true,
            approvals: None,
            memo: Mutex::new(None),
            lookups: SecretLookups::unavailable(),
            shared_jumps: None,
            command_line: false,
        }
    }

    /// These profiles, whose targets go over the connections to jump hosts
    /// kept in `shared` ([`crate::session::SessionManager::shared_jumps`],
    /// #125) and share those they make. Without it each logs in to its jump
    /// hosts for itself.
    pub fn with_shared_jumps(mut self, shared: &SharedJumps) -> Self {
        let folder = crate::app_state::resolved_path(self.workspace.root());
        self.shared_jumps = Some((shared.clone(), folder));
        self
    }

    /// These profiles, asking the secret managers through `lookups` for the
    /// secrets they keep (#177). Without it a login that needs one fails.
    /// No client is ever run from a folder the workspace controls.
    pub fn with_secret_lookups(mut self, lookups: &SecretLookups) -> Self {
        self.lookups = lookups.refusing_folders(self.workspace.folders_it_controls());
        self
    }

    /// These profiles, with the user's approvals of platform definitions:
    /// a host whose platform comes from the workspace gets its login
    /// questions answered by that definition's patterns once it is
    /// approved (#131); else by the defaults.
    pub fn with_approvals(mut self, approvals: crate::approvals::Approvals) -> Self {
        self.approvals = Some(approvals);
        self
    }

    /// The user's approvals, if these profiles have them.
    pub(crate) fn approvals(&self) -> Option<&crate::approvals::Approvals> {
        self.approvals.as_ref()
    }

    /// These profiles as `enodix-cli` uses them (#344): a refusal that
    /// waits on the user (marking a secret as a proxy login, confirming
    /// where a login goes) names the app and the `enodix-cli` command that
    /// gives it (#387).
    pub fn for_command_line(mut self) -> Self {
        self.command_line = true;
        self
    }

    /// These profiles, checked against where logins went before on this
    /// computer and which folders may use them (#93): a stored password
    /// going to another address waits for [`Self::accept_address`]
    /// ([`HostLogin::Moved`], [`ProfileError::AddressChanged`]), and a
    /// workspace whose folder is not approved for its identifier logs in
    /// as if no profile were stored ([`HostLogin::NotSetUp`]).
    pub fn with_places(mut self, places: LoginPlaces) -> Self {
        self.approved = places.folder_access(self.workspace).approved();
        if self.approved {
            // A workspace seen here for the first time is taken as it is
            // (#343); a host added to it outside the app later asks.
            let _ = places.note_hosts(self.workspace);
        }
        self.places = Some(places);
        self
    }

    /// Whether the workspace's folder may use its stored profiles (always,
    /// without [`Self::with_places`]).
    pub fn folder_approved(&self) -> bool {
        self.approved
    }

    fn refuse_unapproved(&self) -> Result<(), ProfileError> {
        if self.approved {
            Ok(())
        } else {
            Err(ProfileError::FolderNotApproved(self.scope.clone()))
        }
    }

    /// The workspace whose profiles these are.
    pub fn workspace(&self) -> &'a Workspace {
        self.workspace
    }

    /// Whether the profiles are kept in a vault that is locked now (#96):
    /// nothing stored can be read until it is unlocked.
    pub fn vault_locked(&self) -> bool {
        self.store.vault_status() == VaultStatus::Locked
    }

    /// The profile called `name` to connect with: none where the store
    /// withholds it ([`CredentialStore::withholds_logins`]), so that the user
    /// can type a login.
    pub(crate) fn usable(&self, name: &str) -> Result<Option<CredentialProfile>, ProfileError> {
        match self.profile(name) {
            Err(ProfileError::Store(_)) if self.store.withholds_logins().is_some() => Ok(None),
            found => found,
        }
    }

    /// Why the profile called `name` is not given out now, where it is stored
    /// and withheld (#176).
    pub(crate) fn withheld(&self, name: &str) -> Option<Forbidden> {
        let why = self.store.withholds_logins()?;
        (!matches!(self.profile_summary(name), Ok(None))).then_some(why)
    }

    /// Why the jump host called `name` ([`JumpHost::name`]) asks for its
    /// login, where its own profile is [`withheld`](Self::withheld).
    pub(crate) fn jump_login_withheld(&self, name: &str) -> Option<Forbidden> {
        let jump = self.workspace.resolve_host(&HostId::new(name))?;
        self.withheld(&jump.settings.credential_profile.as_ref()?.value)
    }

    /// The stored profiles, by name ignoring case.
    pub fn list(&self) -> Result<Vec<ProfileSummary>, ProfileError> {
        let mut profiles = self.store.summaries(&self.scope)?;
        profiles.sort_by_cached_key(|profile| (profile.name.to_lowercase(), profile.name.clone()));
        Ok(profiles)
    }

    /// The profile called `name` (ignoring case, and Unicode form: a host
    /// file written on a Mac names `Café` with a combining accent, #132),
    /// secrets included.
    /// None while the workspace's folder is not approved for them (#93).
    pub fn profile(&self, name: &str) -> Result<Option<CredentialProfile>, ProfileError> {
        if !self.approved {
            return Ok(None);
        }
        self.stored_profile(self.store, name)
    }

    /// [`Self::profile`] without its secrets, for a lookup that needs no
    /// more (#355): no copy of a password is made for it.
    pub fn profile_summary(&self, name: &str) -> Result<Option<ProfileSummary>, ProfileError> {
        if !self.approved {
            return Ok(None);
        }
        let name = name.trim();
        if let Some(profile) = self.store.summary(&self.scope, name)? {
            return Ok(Some(profile));
        }
        let composed = names::composed(name);
        if composed == name {
            return Ok(None);
        }
        Ok(self.store.summary(&self.scope, &composed)?)
    }

    /// The profile called `name` in `store`: this one's, or what a change to
    /// it is made on.
    fn stored_profile(
        &self,
        store: &dyn CredentialStore,
        name: &str,
    ) -> Result<Option<CredentialProfile>, ProfileError> {
        let name = name.trim();
        if let Some(profile) = store.get(&self.scope, name)? {
            return Ok(Some(profile));
        }
        let composed = names::composed(name);
        if composed == name {
            return Ok(None);
        }
        Ok(store.get(&self.scope, &composed)?)
    }

    /// The profile names the workspace uses (on any folder or host) that
    /// have nothing stored, by name ignoring case, each once.
    pub fn missing(&self) -> Result<Vec<String>, ProfileError> {
        let stored: BTreeSet<String> = self
            .store
            .summaries(&self.scope)?
            .into_iter()
            .map(|profile| names::folded(&profile.name))
            .collect();
        let mut named = BTreeMap::new();
        collect_profile_names(self.workspace.tree(), &mut named);
        Ok(named
            .into_iter()
            .filter(|(lower, _)| !stored.contains(lower))
            .map(|(_, name)| name)
            .collect())
    }

    /// Creates a profile (`previous` = `None`) or changes the one called
    /// `previous`, renaming it if the draft has another name. Names and
    /// usernames are trimmed. Nothing is stored if the draft is refused.
    /// What the draft leaves as it is (a password not typed again) is taken
    /// from the profile as it is stored when this is saved, not as it was
    /// when it was shown (#520).
    pub fn save(
        &self,
        previous: Option<&str>,
        draft: &ProfileDraft,
    ) -> Result<ProfileSummary, ProfileError> {
        self.save_managed(previous, draft, &ManagedDraft::default())
    }

    /// [`Self::save`] of a profile that takes the secrets `managed` names
    /// from a secret manager (#177): what the draft holds for those is not
    /// kept, nor is what the profile had.
    pub fn save_managed(
        &self,
        previous: Option<&str>,
        draft: &ProfileDraft,
        managed: &ManagedDraft,
    ) -> Result<ProfileSummary, ProfileError> {
        self.refuse_unapproved()?;
        let managed = managed.checked()?;
        // Stored in one Unicode form, the one hosts are looked up in.
        let name = names::composed(draft.name.trim());
        let name = name.as_str();
        validate_name(name)?;
        let username = draft.username.trim();
        if username.is_empty() {
            return Err(ProfileError::Invalid("a username is needed".into()));
        }
        let (saved, left) = one_change(self.store, |store| {
            self.save_in(store, previous, name, username, draft, &managed)
        })?;
        self.no_longer_as(name);
        if let Some(previous) = previous {
            self.no_longer_as(previous);
        }
        match left {
            Some(error) => Err(error.into()),
            None => Ok(saved),
        }
    }

    /// The steps of [`Self::save_managed`], on `store`. With why the profile
    /// is still there under its old name too, if it is.
    fn save_in(
        &self,
        store: &dyn CredentialStore,
        previous: Option<&str>,
        name: &str,
        username: &str,
        draft: &ProfileDraft,
        managed: &ManagedDraft,
    ) -> Result<(ProfileSummary, Option<StoreError>), ProfileError> {
        let current =
            match previous {
                Some(previous) => Some(self.stored_profile(store, previous)?.ok_or_else(|| {
                    ProfileError::NotFound(format!("profile {}", previous.trim()))
                })?),
                None => None,
            };
        let renamed = current
            .as_ref()
            .is_none_or(|current| !names::same_name(&current.name, name));
        if renamed && store.get(&self.scope, name)?.is_some() {
            return Err(ProfileError::AlreadyExists(name.into()));
        }

        let profile = CredentialProfile {
            name: name.into(),
            username: username.into(),
            auth: managed_auth(&draft.auth, current.as_ref().map(|c| &c.auth), managed)?,
            enable_secret: match &draft.enable_secret {
                _ if managed.enable_secret.is_some() => None,
                None => current.as_ref().and_then(|c| c.enable_secret.clone()),
                Some(secret) if secret.is_empty() => None,
                Some(secret) => Some(secret.clone()),
            },
        };
        // The new one first, so that a failure loses nothing.
        store.put(&self.scope, &profile)?;
        let left = current.filter(|_| renamed).and_then(|current| {
            let error = store.delete(&self.scope, &current.name).err()?;
            Some(StoreError(format!(
                "saved as {name}, but {} could not be removed: {error}",
                current.name
            )))
        });
        Ok((ProfileSummary::from(&profile), left))
    }

    /// Saves `passphrase` in the profile `owner` names, the one a login read
    /// the key file `key_file` from (#121): the user chose "save in the
    /// profile" when asked for it. Refused (nothing stored) if the owner is
    /// another workspace's, the profile is gone or no longer uses that key
    /// file, or its passphrase is in a secret manager (#177). A profile with
    /// a passphrase already is left as it is.
    pub fn save_key_passphrase(
        &self,
        owner: &KeyOwner,
        key_file: &Path,
        passphrase: &str,
    ) -> Result<(), ProfileError> {
        if owner.scope != self.scope {
            return Err(ProfileError::Invalid(
                "the workspace was changed since the login began".into(),
            ));
        }
        if !self.approved {
            return Err(ProfileError::NotSetUp(owner.profile.clone()));
        }
        one_change(self.store, |store| {
            self.save_key_passphrase_in(store, owner, key_file, passphrase)
        })
    }

    /// The steps of [`Self::save_key_passphrase`], on `store`.
    fn save_key_passphrase_in(
        &self,
        store: &dyn CredentialStore,
        owner: &KeyOwner,
        key_file: &Path,
        passphrase: &str,
    ) -> Result<(), ProfileError> {
        let Some(mut profile) = self.stored_profile(store, &owner.profile)? else {
            return Err(ProfileError::NotSetUp(owner.profile.clone()));
        };
        // In a manager may be its enable secret alone, or the passphrase.
        let (login, from) = match &mut profile.auth {
            ProfileAuth::Managed(managed) => (&mut managed.auth, managed.secret.as_ref()),
            login => (login, None),
        };
        let ProfileAuth::PrivateKey {
            key_file: file,
            passphrase: stored,
        } = login
        else {
            return Err(ProfileError::Invalid(format!(
                "{} no longer logs in with a private key",
                owner.profile
            )));
        };
        if let Some(from) = from {
            return Err(ProfileError::Invalid(format!(
                "the passphrase of {} is kept in {}: change it there",
                owner.profile,
                from.manager()
            )));
        }
        let same = file.as_path() == key_file
            || matches!(
                (std::fs::canonicalize(&*file), std::fs::canonicalize(key_file)),
                (Ok(a), Ok(b)) if a == b
            );
        if !same {
            return Err(ProfileError::Invalid(format!(
                "{} no longer uses that key file",
                owner.profile
            )));
        }
        if stored.as_deref().is_some_and(|stored| !stored.is_empty()) {
            profile.wipe();
            return Ok(());
        }
        *stored = Some(passphrase.to_owned());
        let put = store.put(&self.scope, &profile);
        profile.wipe();
        Ok(put?)
    }

    /// Deletes the profile called `name` (ignoring case).
    pub fn delete(&self, name: &str) -> Result<(), ProfileError> {
        self.refuse_unapproved()?;
        if self.store.delete(&self.scope, name.trim())? {
            self.no_longer_as(name);
            Ok(())
        } else {
            Err(ProfileError::NotFound(format!("profile {}", name.trim())))
        }
    }

    /// The profile `name` is another now, or gone: nothing new goes over a
    /// jump host's connection that logged in with it (#125), and a schedule
    /// held because of its password tries it again (#488).
    fn no_longer_as(&self, name: &str) {
        if let Some((jumps, _)) = &self.shared_jumps {
            jumps.profile_changed(&self.scope, name);
        }
        if let Some(places) = &self.places {
            // Not kept: the schedule stays held until it is started by hand.
            let _ = places.profile_changed(&self.scope, name);
        }
    }

    /// When the profile `name` was last saved, renamed or deleted on this
    /// computer, as far as that is kept ([`Self::with_places`]; #488).
    pub fn changed_at(&self, name: &str) -> Option<chrono::DateTime<chrono::FixedOffset>> {
        self.places.as_ref()?.profile_changed_at(&self.scope, name)
    }

    /// How the host `id` logs in over the protocol its settings resolve
    /// to: see [`Self::login_with`].
    pub fn login(&self, id: &HostId) -> Result<HostLogin, ProfileError> {
        let host = self.resolve(id)?;
        self.login_over(&host, host.settings.protocol.value)
    }

    /// How the host `id` logs in when reached over `protocol`: over telnet
    /// or serial in the terminal ([`HostLogin::Telnet`],
    /// [`HostLogin::Serial`]); over SSH with the profile its settings
    /// resolve to, if that profile is stored.
    /// The target in [`HostLogin::Profile`] is the host alone, without its
    /// jump hosts: connect with [`Self::profile_target`].
    pub fn login_with(&self, id: &HostId, protocol: Protocol) -> Result<HostLogin, ProfileError> {
        let host = self.resolve(id)?;
        self.login_over(&host, protocol)
    }

    /// Refuses `host` over `protocol` when its jump host or proxy is set but
    /// cannot be read (#620). The serial console goes no way at all.
    fn refuse_unreadable_way(
        &self,
        host: &ResolvedHost,
        protocol: Protocol,
    ) -> Result<(), ProfileError> {
        match self.workspace.unreadable_way(host) {
            Some(refused) if protocol != Protocol::Serial => Err(refused.into()),
            _ => Ok(()),
        }
    }

    fn login_over(
        &self,
        host: &ResolvedHost,
        protocol: Protocol,
    ) -> Result<HostLogin, ProfileError> {
        // Nobody types a login, or says yes to an address, for a host that
        // is then refused.
        self.refuse_unreadable_way(host, protocol)?;
        // The host's own profile over SSH, and over telnet or serial when
        // it answers the device's login questions (#131); jump hosts
        // unless on the serial console.
        let answers = host.settings.answer_login.value;
        let own = match protocol {
            Protocol::Ssh => Some(LoginWay::Ssh),
            Protocol::Telnet => answers.then_some(LoginWay::Telnet),
            Protocol::Serial => answers.then_some(LoginWay::Serial),
            // Raw TCP answers nothing (#133): the jump hosts' own logins
            // are all that is kept an eye on.
            Protocol::Raw => None,
        };
        let waiting = self.waiting(host, own, protocol != Protocol::Serial)?;
        if !waiting.is_empty() {
            return Ok(HostLogin::Moved(AddressChanges {
                command_line: self.command_line,
                host: host.host.id.clone(),
                changes: waiting,
            }));
        }
        match protocol {
            Protocol::Telnet => return Ok(HostLogin::Telnet),
            Protocol::Raw => return Ok(HostLogin::Raw),
            Protocol::Serial => return Ok(HostLogin::Serial),
            Protocol::Ssh => {}
        }
        let Some(name) = host.settings.credential_profile.as_ref() else {
            return Ok(HostLogin::Prompt);
        };
        Ok(match self.usable(&name.value)? {
            Some(profile) => HostLogin::Profile {
                target: host.ssh_target_with(profile.username.clone(), self.ssh_auth(&profile)),
                profile: profile.name.clone(),
            },
            None => {
                let profile = name.value.clone();
                match self.withheld(&profile) {
                    Some(why) => HostLogin::Withheld { profile, why },
                    None => HostLogin::NotSetUp { profile },
                }
            }
        })
    }

    /// How `profile` logs in over SSH: with a secret a manager keeps, by
    /// asking for it as the login needs it (#177).
    fn ssh_auth(&self, profile: &CredentialProfile) -> SshAuth {
        if let Some(secret) = self.managed_login_secret(profile) {
            return SshAuth::Managed(Box::new(ManagedAuth {
                secret,
                key_file: match profile.auth.kind() {
                    ProfileAuth::PrivateKey { key_file, .. } => Some(key_file.clone()),
                    _ => None,
                },
            }));
        }
        profile.auth.ssh_auth(Some(Box::new(KeyOwner {
            scope: self.scope.clone(),
            profile: profile.name.clone(),
        })))
    }

    fn managed_secret(&self, wanted: Wanted) -> ManagedSecret {
        ManagedSecret {
            wanted,
            lookups: self.lookups.clone(),
        }
    }

    /// The password or key passphrase of `profile`, if a secret manager
    /// keeps it.
    fn managed_login_secret(&self, profile: &CredentialProfile) -> Option<ManagedSecret> {
        profile
            .wanted_login(&self.scope)
            .map(|wanted| self.managed_secret(wanted))
    }

    /// The enable secret of `profile`, if a secret manager keeps it (#177).
    pub(crate) fn managed_enable_secret(
        &self,
        profile: &CredentialProfile,
    ) -> Option<ManagedSecret> {
        profile
            .wanted_enable(&self.scope)
            .map(|wanted| self.managed_secret(wanted))
    }

    /// `profile` with the secrets a manager keeps asked for now: as if it
    /// had kept them itself. Blocks while the manager answers.
    fn with_its_secrets(
        &self,
        mut profile: CredentialProfile,
    ) -> Result<CredentialProfile, ProfileError> {
        let read = |wanted: Option<Wanted>| {
            wanted
                .map(|wanted| self.lookups.fetch_blocking(&wanted))
                .transpose()
                .map_err(ProfileError::SecretManager)
        };
        let login = read(profile.wanted_login(&self.scope))?;
        let enable = read(profile.wanted_enable(&self.scope))?;
        let mut auth = profile.auth.kind().clone();
        if let Some(login) = login {
            match &mut auth {
                ProfileAuth::Password { password } => *password = login.expose().to_owned(),
                ProfileAuth::PrivateKey { passphrase, .. } => {
                    *passphrase = Some(login.expose().to_owned());
                }
                ProfileAuth::Agent { .. } | ProfileAuth::Managed(_) => {}
            }
        }
        if let Some(enable) = enable {
            profile = profile.with_enable_secret(enable.expose());
        }
        Ok(profile.with_auth(auth))
    }

    /// The logins a script is handed to reach `host` itself, going the way
    /// the host's protocol goes (#343).
    fn script_legs(&self, host: &ResolvedHost) -> Result<Vec<Leg>, ProfileError> {
        let (way, jumps) = match host.settings.protocol.value {
            Protocol::Telnet => (LoginWay::Telnet, true),
            Protocol::Serial => (LoginWay::Serial, false),
            Protocol::Ssh | Protocol::Raw => (LoginWay::Ssh, true),
        };
        Ok(for_script(self.legs(host, Some(way), jumps)?))
    }

    /// Refused ([`ProfileError::AddressChanged`]) while a login a script
    /// would be handed for `host` waits for the user's yes: a script job
    /// leaves the host out, and its token does not give the profile.
    pub(crate) fn refuse_waiting_for_script(
        &self,
        host: &ResolvedHost,
    ) -> Result<(), ProfileError> {
        let mut changes = self.changes_of(&self.script_legs(host)?);
        changes.retain(|change| change.sends_secret);
        if changes.is_empty() {
            return Ok(());
        }
        Err(ProfileError::AddressChanged(AddressChanges {
            command_line: self.command_line,
            host: host.host.id.clone(),
            changes,
        }))
    }

    /// The profile the host `id` logs in with over SSH, secrets included
    /// (what the headless binary hands to scripts); an error says why there
    /// is none (an unknown host, no profile, or one not set up here, or its
    /// address changed since its stored password last went there: #93).
    /// A secret kept in a secret manager is asked for now, which can take
    /// as long as the user does (#177): never call it on a thread that
    /// serves sessions.
    pub fn host_profile(&self, id: &HostId) -> Result<CredentialProfile, ProfileError> {
        let host = self.resolve(id)?;
        // Nor to a script that would use it where the workspace says to go
        // another way (#620).
        self.refuse_unreadable_way(&host, host.settings.protocol.value)?;
        // Refused at a new address; else the place is kept, so that a host
        // only scripts reach is guarded too.
        self.settle_legs(id, &self.script_legs(&host)?)?;
        let Some(name) = host.settings.credential_profile.as_ref() else {
            return Err(ProfileError::Invalid(format!(
                "{id} has no credential profile"
            )));
        };
        let profile = self
            .profile(&name.value)?
            .ok_or_else(|| ProfileError::NotSetUp(name.value.clone()))?;
        self.with_its_secrets(profile)
    }

    /// The target the host `id` logs in with through its profile, jump
    /// hosts included, for connecting without a prompt; an error says why
    /// it cannot (no profile, or one that is not set up here, or a jump
    /// host that cannot be used, or a stored password that would go to a
    /// new address: [`ProfileError::AddressChanged`], #93).
    pub fn profile_target(&self, id: &HostId) -> Result<SshTarget, ProfileError> {
        let host = self.resolve(id)?;
        self.settle(&host, Some(LoginWay::Ssh), true)?;
        let mut target = match self.login_over(&host, Protocol::Ssh)? {
            HostLogin::Profile { target, .. } => target,
            HostLogin::NotSetUp { profile } => return Err(ProfileError::NotSetUp(profile)),
            HostLogin::Withheld { why, .. } => return Err(why.into()),
            HostLogin::Moved(changes) => return Err(ProfileError::AddressChanged(changes)),
            HostLogin::Prompt | HostLogin::Telnet | HostLogin::Raw | HostLogin::Serial => {
                return Err(ProfileError::Invalid(format!(
                    "{id} has no credential profile"
                )))
            }
        };
        target.jump_hosts = self.jump_hosts(id)?;
        target.proxy = self.proxy_of(&host)?;
        Ok(target)
    }

    /// Refused when the host `id` is no longer where a form said it is as it
    /// asked for its login: at `address`, and at `port` if the form knew it.
    /// The workspace may have been changed while the user typed.
    pub fn still_at(
        &self,
        id: &HostId,
        address: &str,
        port: Option<u16>,
    ) -> Result<(), ProfileError> {
        let host = self.resolve(id)?;
        let now = host.port_or(DEFAULT_SSH_PORT);
        let then = LoginPlace::new(address, port.unwrap_or(now));
        if then.same(&LoginPlace::new(host.host.address.trim(), now)) {
            return Ok(());
        }
        Err(ProfileError::Invalid(format!(
            "{} was at {} port {} when its login was asked for and is now at {} port {now}, so the login was not sent: connect to it again to type it for the new address",
            host.host.name,
            then.address,
            then.port,
            host.host.address.trim(),
        )))
    }

    /// The target the host `id` logs in with by `username` and `password`
    /// (as prompted for), jump hosts included.
    pub fn prompted_target(
        &self,
        id: &HostId,
        username: String,
        password: String,
    ) -> Result<SshTarget, ProfileError> {
        let host = self.resolve(id)?;
        let mut target = host.ssh_target(username, password);
        target.jump_hosts = self.jump_hosts(id)?;
        target.proxy = self.proxy_of(&host)?;
        Ok(target)
    }

    /// The proxy the host `id`'s first hop goes through (#127): its
    /// `proxy` setting, with the login its `proxy_login` secret holds;
    /// `None` when unset or `off`. Refused when the secret is not stored
    /// here, or holds no `username:password`.
    pub fn proxy(&self, id: &HostId) -> Result<Option<Proxy>, ProfileError> {
        self.proxy_of(&self.resolve(id)?)
    }

    /// [`Self::proxy`] for `host`: the proxy of its first hop
    /// ([`Workspace::first_hop`]: its first jump host, else itself), with
    /// that hop's `proxy_login`. A proxy login going to another proxy than
    /// it last went to waits for the user's yes
    /// ([`ProfileError::AddressChanged`], #93).
    pub(crate) fn proxy_of(&self, host: &ResolvedHost) -> Result<Option<Proxy>, ProfileError> {
        // Never `None` for a way that cannot be worked out: that reads as
        // connected directly.
        let chain = self.workspace.jump_chain(host)?;
        let first = chain.first().unwrap_or(host);
        let address = match first.proxy_route() {
            None => return Ok(None),
            // A proxy command (#127, part 2): run once approved on this
            // computer, in these approvals (a terminal session uses its
            // manager's). It has no login.
            Some(ProxyRoute::Command(spec)) => {
                // Never a program the workspace's writer could replace.
                let command = crate::session::ProxyCommand::new(spec)
                    .refusing_folders(self.workspace.folders_it_controls());
                return Ok(Some(Proxy::Command(match &self.approvals {
                    Some(approvals) => command.with_approvals(approvals.clone()),
                    None => command,
                })));
            }
            Some(ProxyRoute::Server(address)) => address,
        };
        let Some(secret) = first.settings.proxy_login.as_ref() else {
            return Ok(Some(Proxy::new(address)));
        };
        let name = secret.value.trim();
        self.refuse_unapproved()?;
        // Only a secret the user marked as a proxy login goes to a proxy
        // (#344): the workspace names the proxy and the secret, so any other
        // (a NetBox token, a script's key) would go wherever it says.
        if !self.marked_proxy_login(name) {
            let what = if self.command_line {
                "Mark it as a proxy login on this computer, in the app (its Logins view) or with enodix-cli proxy-login mark, only if it was made to log in to that proxy"
            } else {
                "Mark it in the Logins view's Secrets only if it was made to log in to that proxy"
            };
            return Err(ProfileError::Invalid(format!(
                "{}: the proxy login is the secret {name}, which is not marked as a proxy login on this computer, so it is not sent to the proxy {address}. {what}",
                first.host.id
            )));
        }
        let mut value = self.store.get_secret(&self.scope, name)?.ok_or_else(|| {
            let what = if self.command_line {
                "add it in the app on this computer (its Logins view)"
            } else {
                "add it in the Logins view's Secrets"
            };
            ProfileError::Invalid(format!(
                "{}: the proxy login is the secret {name}, which is not stored on this computer: {what}, as username:password",
                first.host.id
            ))
        })?;
        let login = ProxyLogin::from_secret(name, value.expose());
        value.wipe();
        let mut login = login
            .map_err(|problem| ProfileError::Invalid(format!("{}: {problem}", first.host.id)))?;
        // Its first use at a proxy, or another proxy, waits for a yes.
        if let Some(leg) = self.proxy_leg(host) {
            if let Err(error) = self.settle_legs(&host.host.id, &[leg]) {
                login.wipe();
                return Err(error);
            }
        }
        Ok(Some(Proxy::Server {
            address,
            login: Some(login),
        }))
    }

    /// The target for reaching the host `id` by telnet, whatever protocol
    /// its settings name (the side panel offers telnet for every host),
    /// through its jump hosts (as [`Profiles::jump_hosts`]): the last one
    /// opens the TCP connection to the device.
    pub fn telnet_target(&self, id: &HostId) -> Result<TelnetTarget, ProfileError> {
        let host = self.resolve(id)?;
        let mut target = host.telnet_target();
        target.jump_hosts = self.jump_hosts(id)?;
        target.proxy = self.proxy_of(&host)?;
        // A CA file is relative to the workspace folder (#133), and stays
        // in it.
        if let Some(file) = target.tls.as_mut().and_then(|tls| tls.ca_file.as_mut()) {
            if file.is_relative() {
                *file = inside_workspace(self.workspace.root(), file).map_err(|reason| {
                    ProfileError::Invalid(format!(
                        "{id}: the TLS CA file {} {reason}",
                        file.display()
                    ))
                })?;
            }
        }
        Ok(target)
    }

    /// Why the host `id` has no Files tab, if it has none: it is reached
    /// over raw TCP (#133), which speaks neither SFTP nor SCP.
    pub fn files_refusal(&self, id: &HostId) -> Result<(), ProfileError> {
        let host = self.resolve(id)?;
        if host.settings.protocol.value == Protocol::Raw {
            return Err(ProfileError::Invalid(format!(
                "{id} is reached over raw TCP, and files go over SSH: a raw port does not speak SFTP or SCP"
            )));
        }
        Ok(())
    }

    /// Why the port forwards of the host `id` cannot be opened without a
    /// terminal (#126), if they cannot: its settings reach it otherwise
    /// than over SSH, which alone carries them.
    pub fn forwards_refusal(&self, id: &HostId) -> Result<(), ProfileError> {
        let way = match self.resolve(id)?.settings.protocol.value {
            Protocol::Ssh => return Ok(()),
            Protocol::Telnet => "telnet",
            Protocol::Serial => "a serial port",
            Protocol::Raw => "raw TCP",
        };
        Err(ProfileError::Invalid(format!(
            "{id} is reached over {way}, and port forwards go over SSH"
        )))
    }

    /// The target for reaching the host `id` over raw TCP (#133), whatever
    /// protocol its settings name, through its jump hosts like
    /// [`Self::telnet_target`]. Raw has no default port: a host that sets
    /// none is refused.
    pub fn raw_target(&self, id: &HostId) -> Result<TelnetTarget, ProfileError> {
        let host = self.resolve(id)?;
        if host.settings.port.is_none() {
            return Err(ProfileError::Invalid(format!(
                "{id} has no port: a raw TCP connection has no default one"
            )));
        }
        let mut target = self.telnet_target(id)?;
        // Raw TCP is never over TLS (#133).
        target.tls = None;
        // Raw consoles want a bare CR: the default, unless a level says.
        if host.settings.enter_sends.origin == crate::workspace::Origin::Default {
            target.line.enter_sends = crate::workspace::EnterSends::Cr;
        }
        Ok(target)
    }

    /// The host `id` for the system's ssh client (#27): its address, its
    /// port (SSH's default when nothing sets one) and the username of its
    /// credential profile, if it has a usable one, with the profile's key
    /// file if it logs in with one (#129) or the agent key it names (#262).
    /// Never a secret: the client asks for the password or passphrase
    /// itself. A host behind jump hosts has them (as [`Self::jump_hosts`]:
    /// each logs in with its own profile), which the app connects itself
    /// and tunnels the client through.
    pub fn system_ssh_host(&self, id: &HostId) -> Result<SystemSshHost, ProfileError> {
        let host = self.resolve(id)?;
        let jump_hosts = self.jump_hosts(id)?;
        let proxy = self.proxy_of(&host)?;
        if jump_hosts.is_empty() {
            if let Some(proxy) = &proxy {
                return Err(ProfileError::Invalid(format!(
                    "{id} is reached through the proxy {proxy}, which the system's ssh client \
                     is not taken through: open it with the app's own SSH, or behind a jump host"
                )));
            }
        }
        let jumps = (!jump_hosts.is_empty()).then(|| SystemSshJumps {
            jump_hosts,
            connect_timeout: std::time::Duration::from_secs(
                host.settings.connect_timeout.value.into(),
            ),
            proxy,
        });
        // Never a secret: only what the profile says, not its password. One
        // that is withheld says why, as there is nowhere to type a username.
        let profile = match host.settings.credential_profile.as_ref() {
            Some(named) => match self.withheld(&named.value) {
                Some(why) => return Err(why.into()),
                None => self.profile_summary(&named.value)?,
            },
            None => None,
        };
        let identity_file = profile.as_ref().and_then(|profile| match &profile.auth {
            AuthSummary::PrivateKey { key_file, .. } => Some(key_file.clone()),
            _ => None,
        });
        // The agent key the profile names (#262), as an SSH session reads it.
        let agent_key = profile.as_ref().and_then(|profile| match &profile.auth {
            AuthSummary::Agent {
                key: Some(key),
                only_this_key,
            } if !key.trim().is_empty() => Some(AgentKeyChoice {
                key: key.trim().to_owned(),
                only: *only_this_key,
            }),
            _ => None,
        });
        Ok(SystemSshHost {
            host: host.host.address.trim().to_owned(),
            port: host.port_or(DEFAULT_SSH_PORT),
            username: profile
                .map(|profile| profile.username.clone())
                .filter(|name| !name.is_empty()),
            identity_file,
            agent_key,
            jumps,
        })
    }

    /// The target for opening the host `id`'s serial console, whatever
    /// protocol its settings name: its serial port and line parameters,
    /// each its own or inherited. Jump hosts do not apply (the port is on
    /// this computer).
    pub fn serial_target(&self, id: &HostId) -> Result<SerialTarget, ProfileError> {
        self.resolve(id)?
            .serial_target()
            .ok_or_else(|| ProfileError::NoSerialPort(id.clone()))
    }

    /// The jump hosts the host `id` is reached through, in the order they
    /// are connected, each logging in with its own profile. A jump host
    /// without a usable profile (none, or one not set up here) asks for
    /// its username and password while connecting ([`SshAuth::Prompt`],
    /// empty username). A jump host whose stored password would go to a
    /// new address is [`ProfileError::AddressChanged`] (#93).
    pub fn jump_hosts(&self, id: &HostId) -> Result<Vec<JumpHost>, ProfileError> {
        let host = self.resolve(id)?;
        let chain = self.workspace.jump_chain(&host)?;
        self.settle(&host, None, true)?;
        chain
            .into_iter()
            .map(|jump| self.jump_host_of(&jump))
            .collect()
    }

    /// The jump hosts a quick connection (one that is no workspace host)
    /// goes through when the user picks the host `id` as its jump host:
    /// `id`'s own jump hosts, then `id` itself, each logging in as in
    /// [`Self::jump_hosts`]. `id` must speak SSH.
    pub fn jump_hosts_through(&self, id: &HostId) -> Result<Vec<JumpHost>, ProfileError> {
        let host = self.resolve(id)?;
        if host.settings.protocol.value != Protocol::Ssh {
            return Err(JumpChainError::NotSsh {
                jump_host: id.clone(),
            }
            .into());
        }
        let mut chain = self.jump_hosts(id)?;
        self.settle(&host, Some(LoginWay::Ssh), true)?;
        chain.push(self.jump_host_of(&host)?);
        Ok(chain)
    }

    /// `jump` as a jump host, logging in with its own profile; without a
    /// usable one it asks for its username and password while connecting.
    fn jump_host_of(&self, jump: &ResolvedHost) -> Result<JumpHost, ProfileError> {
        let name = jump.host.id.to_string();
        // Before the profile is read: one changed meanwhile counts.
        let as_of = self
            .shared_jumps
            .as_ref()
            .map_or(0, |(pool, _)| pool.profile_changes());
        let profile = match jump.settings.credential_profile.as_ref() {
            Some(profile) => self.usable(&profile.value)?,
            None => None,
        };
        let used = profile.as_ref().map(|profile| profile.name.clone());
        let (username, auth) = profile.map_or((String::new(), SshAuth::Prompt), |p| {
            (p.username.clone(), self.ssh_auth(&p))
        });
        let target = jump.ssh_target_with(username, auth);
        let owner = self.shared_jumps.as_ref().map(|(pool, folder)| HopOwner {
            pool: pool.clone(),
            scope: self.scope.clone(),
            folder: folder.clone(),
            profile: used,
            as_of,
        });
        Ok(JumpHost {
            name,
            host: target.host,
            port: target.port,
            username: target.username,
            auth: target.auth,
            legacy_crypto: target.legacy_crypto,
            connect_timeout: target.connect_timeout,
            owner,
        })
    }

    fn resolve(&self, id: &HostId) -> Result<ResolvedHost, ProfileError> {
        self.workspace
            .resolve_host(id)
            .ok_or_else(|| ProfileError::NotFound(id.to_string()))
    }

    /// The address changes of the host `id` (with its own profile) and of
    /// the jump hosts on the way, each against where its stored profile
    /// last logged in on this computer (#93): those with
    /// [`AddressChange::sends_secret`] wait for [`Self::accept_address`],
    /// the others are only said (on the host-key card). Empty without
    /// [`Self::with_places`], and for hosts never logged in to here.
    pub fn address_changes(&self, id: &HostId) -> Result<Vec<AddressChange>, ProfileError> {
        self.address_changes_by(id, Some(LoginWay::Ssh))
    }

    /// [`Self::address_changes`], with the login of the host's own profile
    /// going `own`: none for a host that is sent no stored login (raw TCP),
    /// whose jump hosts are looked at alone.
    pub(crate) fn address_changes_by(
        &self,
        id: &HostId,
        own: Option<LoginWay>,
    ) -> Result<Vec<AddressChange>, ProfileError> {
        let host = self.resolve(id)?;
        Ok(self.changes_of(&self.legs(&host, own, true)?))
    }

    /// The user confirmed the changes they were `shown` (from
    /// [`HostLogin::Moved`] or [`ProfileError::AddressChanged`]): logins to
    /// the host `id` and its jump hosts with their stored profiles go there
    /// from now on, without asking again (#93). Refused, with the changes
    /// of now ([`ProfileError::AddressChanged`]), when the workspace moved
    /// a host meanwhile: a place nobody was shown is never kept. A change
    /// with no profile is a typed login's
    /// ([`crate::session::ReconnectRefused::AddressToConfirm`]): the yes is
    /// for that login alone, and the host's own profile, if it has one,
    /// goes on waiting for its own.
    pub fn accept_address(&self, id: &HostId, shown: &[AddressChange]) -> Result<(), ProfileError> {
        let host = self.resolve(id)?;
        let Some(places) = &self.places else {
            return Ok(());
        };
        // The way the login of the host's own profile goes, as the card
        // showed it: a telnet or serial login answered from the profile
        // (#131), or SSH. None when the card showed a typed login, or only
        // others on the way: the profile's is then neither kept nor waited
        // for here, as it is not what is about to log in.
        let own = match shown
            .iter()
            .find(|change| !change.jump_host && change.way != LoginWay::Proxy && change.host == *id)
        {
            Some(change) => (!change.profile.is_empty()).then_some(change.way),
            None => shown.is_empty().then_some(LoginWay::Ssh),
        };
        let legs = self.legs(&host, own, own != Some(LoginWay::Serial))?;
        // What the card shows: the changes that send a secret. A key or
        // agent login's move is not asked about (settling keeps it).
        let mut kept = places.kept_of(&self.scope);
        let mut now: Vec<AddressChange> = legs
            .iter()
            .filter_map(|leg| self.change_of(&kept, leg))
            .collect();
        now.retain(|change| change.sends_secret);
        let unseen = legs.iter().any(|leg| {
            match shown.iter().find(|change| change.host == leg.host) {
                // Shown, at another place (or with another profile) than
                // the workspace says now.
                Some(change) => {
                    !change.now.same(&leg.now)
                        || (leg.way != LoginWay::Proxy
                            && !names::same_name(&change.profile, &leg.profile))
                }
                // Not shown, yet waiting.
                None => now.iter().any(|change| change.host == leg.host),
            }
        });
        if unseen {
            return Err(ProfileError::AddressChanged(AddressChanges {
                command_line: self.command_line,
                host: id.clone(),
                changes: now,
            }));
        }
        for leg in legs {
            // A key or agent login's move is kept once it logs in there:
            // until then the host-key card goes on saying it.
            if !shown.iter().any(|change| change.host == leg.host) {
                continue;
            }
            self.remember(&mut kept, &leg).map_err(|error| {
                StoreError(format!(
                    "the new address of {} could not be kept: {error}",
                    leg.name
                ))
            })?;
        }
        Ok(())
    }

    /// Every login with a stored profile in the workspace that waits for
    /// the user's yes (#343): each host's own (the way its protocol goes)
    /// and its jump hosts', once each. A workspace whose hosts were added
    /// outside the app (a pulled change, a new workspace with an existing
    /// identifier) lists them here, to be answered together
    /// ([`Self::accept_logins`]) rather than one connection at a time.
    pub fn logins_waiting(&self) -> Result<Vec<AddressChange>, ProfileError> {
        if self.places.is_none() || !self.approved {
            return Ok(Vec::new());
        }
        *self.memo.lock().unwrap_or_else(PoisonError::into_inner) = Some(BTreeMap::new());
        let found = self.every_leg();
        *self.memo.lock().unwrap_or_else(PoisonError::into_inner) = None;
        let mut changes = self.changes_of(&found?);
        changes.retain(|change| change.sends_secret);
        Ok(changes)
    }

    /// Every leg of every host, once per host and way.
    fn every_leg(&self) -> Result<Vec<Leg>, ProfileError> {
        let mut legs: Vec<Leg> = Vec::new();
        // Which of them each host has, by way.
        let mut of_host: HashMap<(HostId, LoginWay), Vec<usize>> = HashMap::new();
        for id in self.workspace.tree().host_ids() {
            let Some(host) = self.workspace.resolve_host(&id) else {
                continue;
            };
            let protocol = host.settings.protocol.value;
            // Whether or not the app answers a telnet or serial login by
            // itself: a script is handed it too, and waits for this yes.
            let own = match protocol {
                Protocol::Ssh => Some(LoginWay::Ssh),
                Protocol::Telnet => Some(LoginWay::Telnet),
                Protocol::Serial => Some(LoginWay::Serial),
                Protocol::Raw => None,
            };
            for leg in for_script(self.legs(&host, own, protocol != Protocol::Serial)?) {
                // A jump host's own login and its login as a later hop may
                // go to different places (its proxy is only for the first
                // hop): each is listed.
                let known = of_host.entry((leg.host.clone(), leg.way)).or_default();
                match known.iter().find(|at| legs[**at].now.same(&leg.now)) {
                    // As a jump host it is not sent the enable secret.
                    Some(at) if leg.sends_secret && !legs[*at].sends_secret => legs[*at] = leg,
                    Some(_) => {}
                    None => {
                        known.push(legs.len());
                        legs.push(leg);
                    }
                }
            }
        }
        Ok(legs)
    }

    /// The user said yes to the logins `shown` (from
    /// [`Self::logins_waiting`]): each one still waiting as shown (same
    /// host, way, place and profile) goes there from now on. Returns those
    /// that still wait: not shown, or changed since.
    pub fn accept_logins(
        &self,
        shown: &[AddressChange],
    ) -> Result<Vec<AddressChange>, ProfileError> {
        let Some(places) = &self.places else {
            return Ok(Vec::new());
        };
        if !self.approved {
            return Err(ProfileError::FolderNotApproved(self.scope.clone()));
        }
        *self.memo.lock().unwrap_or_else(PoisonError::into_inner) = Some(BTreeMap::new());
        let found = self.every_leg();
        *self.memo.lock().unwrap_or_else(PoisonError::into_inner) = None;
        let found = found?;
        let mut kept = places.kept_of(&self.scope);
        let mut left = Vec::new();
        for leg in found {
            let Some(change) = self.change_of(&kept, &leg) else {
                continue;
            };
            if !change.sends_secret {
                continue;
            }
            let seen = shown.iter().any(|yes| {
                yes.host == change.host
                    && yes.way == change.way
                    && yes.now.same(&change.now)
                    && names::same_name(&yes.profile, &change.profile)
            });
            if !seen {
                left.push(change);
                continue;
            }
            self.remember(&mut kept, &leg).map_err(|error| {
                StoreError(format!(
                    "where the login of {} goes could not be kept: {error}",
                    leg.name
                ))
            })?;
        }
        Ok(left)
    }

    /// The logins with a stored profile on the way to `host`: `host`'s own
    /// going `own` (if any), then its jump hosts' (if `jumps`). A jump
    /// chain that cannot be worked out adds none (connecting says why), and
    /// a way that cannot be read leaves out the host's own too (#620):
    /// where it goes is not known, so there is no place to say yes to.
    fn legs(
        &self,
        host: &ResolvedHost,
        own: Option<LoginWay>,
        jumps: bool,
    ) -> Result<Vec<Leg>, ProfileError> {
        let mut legs = Vec::new();
        if self.places.is_none() {
            return Ok(legs);
        }
        if own != Some(LoginWay::Serial) && self.workspace.unreadable_way(host).is_some() {
            return Ok(legs);
        }
        // The first hop's place is through its proxy (#127): a proxy put
        // in front of a login that sends a secret waits for a yes too, and
        // so does a proxy command added or changed (part 2).
        let first = self.workspace.first_hop(host);
        let via = |hop: &ResolvedHost| {
            (hop.host.id == first.host.id)
                .then(|| first.proxy_route().map(|proxy| proxy.to_string()))
                .flatten()
        };
        if let Some(way) = own {
            let via = if way == LoginWay::Serial {
                None
            } else {
                via(host)
            };
            legs.extend(self.leg(host, way, false, via)?);
        }
        if !jumps {
            return Ok(legs);
        }
        if let Ok(chain) = self.workspace.jump_chain(host) {
            for jump in &chain {
                legs.extend(self.leg(jump, LoginWay::Ssh, true, via(jump))?);
            }
        }
        if own != Some(LoginWay::Serial) {
            legs.extend(self.proxy_leg(host));
        }
        Ok(legs)
    }

    /// Whether the secret `name` was marked as a proxy login on this
    /// computer (#344). Never without login places: nowhere to read it.
    fn marked_proxy_login(&self, name: &str) -> bool {
        self.places
            .as_ref()
            .is_some_and(|places| places.is_proxy_login(&self.scope, name))
    }

    /// The proxy login on the way to `host` (#127): the secret its first
    /// hop's `proxy_login` names, going to that hop's proxy. Kept by the
    /// secret's name ([`LoginWay::Proxy`]). None for a secret not marked as
    /// a proxy login (#344): it is refused, never asked about.
    fn proxy_leg(&self, host: &ResolvedHost) -> Option<Leg> {
        let first = self.workspace.first_hop(host);
        let proxy = first.proxy_address()?;
        let secret = first.settings.proxy_login.as_ref()?.value.trim().to_owned();
        if !self.marked_proxy_login(&secret) {
            return None;
        }
        Some(Leg {
            host: HostId::new(secret.clone()),
            name: secret.clone(),
            profile: secret,
            now: LoginPlace::new(proxy.to_string(), proxy.port),
            sends_secret: true,
            holds_enable: false,
            jump_host: false,
            way: LoginWay::Proxy,
        })
    }

    fn leg(
        &self,
        host: &ResolvedHost,
        way: LoginWay,
        jump_host: bool,
        via: Option<String>,
    ) -> Result<Option<Leg>, ProfileError> {
        if way == LoginWay::Proxy {
            return Ok(None);
        }
        let Some(named) = host.settings.credential_profile.as_ref() else {
            return Ok(None);
        };
        let Some(profile) = self.leg_profile(&named.value)? else {
            return Ok(None);
        };
        // A jump host is never sent the enable secret, nor a telnet or
        // serial login answered from the profile (#131); a telnet or serial
        // login is sent it when the host enters enable mode.
        let enable = !jump_host
            && (way == LoginWay::Ssh || host.settings.enter_enable.value)
            && profile.enable_secret;
        let Some(now) = place_of(self.workspace, host, way) else {
            return Ok(None);
        };
        Ok(Some(Leg {
            host: host.host.id.clone(),
            name: host.host.name.clone(),
            profile: profile.name,
            now: now.through(via),
            sends_secret: enable || profile.password,
            holds_enable: !jump_host && profile.enable_secret,
            jump_host,
            way,
        }))
    }

    /// What a leg needs of the profile called `name`, no secret in it;
    /// from [`Self::logins_waiting`]'s memo while it runs.
    fn leg_profile(&self, name: &str) -> Result<Option<LegProfile>, ProfileError> {
        let key = names::folded(name.trim());
        if let Some(memo) = self
            .memo
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .as_ref()
        {
            if let Some(found) = memo.get(&key) {
                return Ok(found.clone());
            }
        }
        // One that is withheld (#176) counts all the same: it may be given out
        // by the time the connection is made.
        let withheld = |profile: ProfileSummary| LegProfile {
            name: profile.name,
            password: matches!(profile.auth, AuthSummary::Password),
            enable_secret: profile.has_enable_secret,
        };
        let read = |mut profile: CredentialProfile| {
            let summary = LegProfile {
                name: profile.name.clone(),
                // Wherever it is kept: one from a secret manager is sent
                // just the same (#177).
                password: matches!(profile.auth.kind(), ProfileAuth::Password { .. }),
                enable_secret: profile
                    .enable_secret
                    .as_deref()
                    .is_some_and(|secret| !secret.is_empty())
                    || profile
                        .auth
                        .managed()
                        .is_some_and(|managed| managed.enable_secret.is_some()),
            };
            profile.wipe();
            summary
        };
        let found = match self.profile(name) {
            Err(ProfileError::Store(_)) if self.store.withholds_logins().is_some() => {
                self.profile_summary(name)?.map(withheld)
            }
            found => found?.map(read),
        };
        if let Some(memo) = self
            .memo
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .as_mut()
        {
            memo.insert(key, found.clone());
        }
        Ok(found)
    }

    fn changes_of(&self, legs: &[Leg]) -> Vec<AddressChange> {
        let Some(places) = &self.places else {
            return Vec::new();
        };
        if legs.is_empty() {
            return Vec::new();
        }
        let kept = places.kept_of(&self.scope);
        legs.iter()
            .filter_map(|leg| self.change_of(&kept, leg))
            .collect()
    }

    /// What differs for `leg` from where its login last went (#93, #343),
    /// or from what the host was when first seen here: the place (address,
    /// port, proxy, TLS), the way, the profile; or the host was never seen
    /// here. `None` when nothing does, or only what keeping it now says
    /// nothing about: a key or agent login's first one, TLS turned on.
    fn change_of(&self, kept: &KeptOfScope<'_>, leg: &Leg) -> Option<AddressChange> {
        let change = |was: Option<LoginPlace>| AddressChange {
            host: leg.host.clone(),
            name: leg.name.clone(),
            profile: leg.profile.clone(),
            was,
            now: leg.now.clone(),
            sends_secret: leg.sends_secret,
            jump_host: leg.jump_host,
            way: leg.way,
            was_way: None,
            profile_changed: false,
            was_profile: None,
            was_sighted: false,
            first_secret: false,
        };
        if leg.way == LoginWay::Proxy {
            // Kept by the secret's name, wherever it goes from. Its first
            // use waits too (#344): the workspace chose the proxy.
            return match kept.by(&leg.host, leg.way) {
                Some(was) => (!was.place.same(&leg.now)).then(|| change(Some(was.place))),
                None => Some(change(None)),
            };
        }
        let Some(kept) = kept
            .by(&leg.host, leg.way)
            .or_else(|| kept.otherwise(&leg.host, leg.way))
        else {
            // A host this computer has not seen (nothing kept, not even
            // what it was when first seen) waits, if it would send a secret.
            return leg.sends_secret.then(|| change(None));
        };
        let same_way = kept.way == leg.way;
        let same_place = stays_there(&kept.place, &leg.now);
        let same_profile = same_profile(&kept, leg);
        // Changed without a question, as nothing secret went.
        let first_secret = same_way && (kept.unasked || kept.unasked_profile) && leg.sends_secret;
        if same_way && same_place && same_profile && !first_secret {
            return None;
        }
        let mut change = change(Some(kept.place));
        change.was_way = (!same_way).then_some(kept.way);
        change.profile_changed = !same_profile;
        change.was_profile = kept.profile;
        change.was_sighted = kept.sighted;
        change.first_secret = first_secret;
        Some(change)
    }

    /// The changes of the jump hosts on the way to `host` that wait for the
    /// user (#93): asked with a typed login's own move.
    pub(crate) fn jump_hosts_waiting(
        &self,
        host: &ResolvedHost,
    ) -> Result<Vec<AddressChange>, ProfileError> {
        self.waiting(host, None, true)
    }

    /// The changes on the way to `host` that wait for the user.
    fn waiting(
        &self,
        host: &ResolvedHost,
        own: Option<LoginWay>,
        jumps: bool,
    ) -> Result<Vec<AddressChange>, ProfileError> {
        let mut changes = self.changes_of(&self.legs(host, own, jumps)?);
        changes.retain(|change| change.sends_secret);
        Ok(changes)
    }

    /// Before a login to `host` (with its own profile going `own`, if
    /// any, and through its jump hosts if `jumps`) is handed out: refused
    /// while a stored password would go to a new address; else where each
    /// login goes now is kept (the first one here, or the new address of a
    /// key or agent login, said and not waited on).
    fn settle(
        &self,
        host: &ResolvedHost,
        own: Option<LoginWay>,
        jumps: bool,
    ) -> Result<(), ProfileError> {
        let legs = self.legs(host, own, jumps)?;
        self.settle_legs(&host.host.id, &legs)
    }

    /// Whether `leg` is kept exactly as it goes now: way, place, profile,
    /// and as gone there (not only as first seen).
    fn kept_as_now(&self, kept: &KeptOfScope<'_>, leg: &Leg) -> bool {
        kept.by(&leg.host, leg.way).is_some_and(|kept| {
            !kept.sighted
                && kept.place.same(&leg.now)
                && (leg.way == LoginWay::Proxy || same_profile(&kept, leg))
        })
    }

    /// Keeps where `leg` goes now, with its profile (#343), and whether the
    /// place or the profile changed with nobody asked, as it sends no secret.
    fn remember(&self, kept: &mut KeptOfScope<'_>, leg: &Leg) -> std::io::Result<()> {
        let unasked = match kept.by(&leg.host, leg.way) {
            _ if leg.sends_secret => (false, false),
            Some(before) => (
                before.unasked || !stays_there(&before.place, &leg.now),
                before.unasked_profile || !same_profile(&before, leg),
            ),
            None => (true, false),
        };
        let profile = (leg.way != LoginWay::Proxy).then_some(leg.profile.as_str());
        kept.remember(&leg.host, leg.way, &leg.now, profile, unasked)
    }

    /// [`Self::settle`] for the logins `legs` on the way to the host `id`.
    fn settle_legs(&self, id: &HostId, legs: &[Leg]) -> Result<(), ProfileError> {
        let Some(places) = &self.places else {
            return Ok(());
        };
        if legs.is_empty() {
            return Ok(());
        }
        let mut kept = places.kept_of(&self.scope);
        let waiting: Vec<AddressChange> = legs
            .iter()
            .filter_map(|leg| self.change_of(&kept, leg))
            .filter(|change| change.sends_secret)
            .collect();
        if !waiting.is_empty() {
            return Err(ProfileError::AddressChanged(AddressChanges {
                command_line: self.command_line,
                host: id.clone(),
                changes: waiting,
            }));
        }
        for leg in legs {
            if !self.kept_as_now(&kept, leg) {
                // A place not kept only makes the next login a first one
                // again: nothing better to do here.
                let _ = self.remember(&mut kept, leg);
            }
        }
        Ok(())
    }
}

/// Whether a login that went to `before` stays there going to `now`. Turning
/// TLS on is no reason to ask.
fn stays_there(before: &LoginPlace, now: &LoginPlace) -> bool {
    before.same(now) || (!before.tls && now.tls && before.same(&now.clone().with_tls(false)))
}

/// Whether `leg` sends the login of the profile kept.
fn same_profile(kept: &places::KeptLogin, leg: &Leg) -> bool {
    kept.profile
        .as_deref()
        .is_some_and(|before| names::same_name(before, &leg.profile))
}

impl Profiles<'_> {
    /// What a telnet or serial session to `host` answers the device's
    /// login questions with (#131): the username and password of its
    /// profile, by its platform's patterns (a definition from the
    /// workspace only once approved) or the defaults; with its enable
    /// secret too when its `enter_enable` setting is on and the platform
    /// has a privilege command. `None` unless its `answer_login` setting
    /// is on and its profile is usable here.
    /// Refused ([`ProfileError::AddressChanged`]) while the stored password
    /// would go to another address, port or serial port than it last went
    /// to that way (#93); else that place is kept.
    pub(crate) fn login_answers(
        &self,
        host: &ResolvedHost,
        way: LoginWay,
    ) -> Result<Option<crate::session::LoginAnswers>, ProfileError> {
        if way == LoginWay::Ssh || !host.settings.answer_login.value {
            return Ok(None);
        }
        let Some(named) = host.settings.credential_profile.as_ref() else {
            return Ok(None);
        };
        let Some(mut profile) = self.usable(&named.value)? else {
            return Ok(None);
        };
        if let Err(error) = self.settle(host, Some(way), false) {
            profile.wipe();
            return Err(error);
        }
        let password = match profile.auth.kind() {
            ProfileAuth::Password { password } => Some(password.clone()),
            _ => None,
        };
        let managed = self
            .managed_login_secret(&profile)
            .filter(|secret| secret.wanted.what == SecretPurpose::Password);
        let (patterns, approval) = self.login_patterns(host);
        let mut answers = crate::session::LoginAnswers::new(
            profile.name.clone(),
            profile.username.clone(),
            password,
            patterns,
        )
        .under(approval);
        if let Some(password) = managed {
            answers = answers.with_managed_password(password);
        }
        if host.settings.enter_enable.value {
            answers = match self.managed_enable_secret(&profile) {
                Some(secret) => answers.entering_enable_from(secret),
                None => answers.entering_enable(profile.enable_secret.clone()),
            };
        }
        profile.wipe();
        Ok(Some(answers.hiding_at(self.secret_questions(host))))
    }

    /// The password and privilege questions of `host`'s platform, whether
    /// or not its definition is approved: the session's own echo shows
    /// nothing typed at them (#456). Hiding is all they are for, so an
    /// unapproved definition gets no further: it sends nothing.
    fn secret_questions(&self, host: &ResolvedHost) -> Vec<String> {
        let Some(listed) = self.workspace.host_platform_listed(&host.host.id) else {
            return Vec::new();
        };
        let definition = &listed.definition;
        [&definition.password_prompt, &definition.privilege_prompt]
            .into_iter()
            .filter_map(|question| question.as_deref().map(str::trim))
            .filter(|question| !question.is_empty())
            .map(str::to_owned)
            .collect()
    }

    /// The patterns `host`'s login questions and prompt are known by: its
    /// platform's, if built in or approved (with that approval, to be
    /// looked up again at each connection, #211); else the defaults. A
    /// definition whose approval cannot be read now is given with it too:
    /// it is looked up again before anything is answered by it.
    fn login_patterns(
        &self,
        host: &ResolvedHost,
    ) -> (
        crate::session::LoginPatterns,
        Option<crate::approvals::PlatformApproval>,
    ) {
        let mut patterns = crate::session::LoginPatterns::default();
        let Some(listed) = self.workspace.host_platform_listed(&host.host.id) else {
            return (patterns, None);
        };
        let approval = if listed.source == crate::platform::PlatformSource::BuiltIn {
            None
        } else {
            let Some(approvals) = &self.approvals else {
                return (patterns, None);
            };
            let approval =
                crate::approvals::PlatformApproval::new(listed.into(), approvals.clone());
            if matches!(approval.look_up(), Ok(false)) {
                return (patterns, None);
            }
            Some(approval)
        };
        let definition = &listed.definition;
        patterns.prompt = definition.prompt.clone();
        if let Some(username) = &definition.username_prompt {
            patterns.username = username.clone();
        }
        if let Some(password) = &definition.password_prompt {
            patterns.password = password.clone();
        }
        // The same privilege command and question jobs go by, and only
        // both together, as jobs answer the secret (`job/login.rs`): a
        // command whose question cannot be told is never sent.
        let given = |value: &Option<String>| {
            value
                .as_deref()
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .map(str::to_owned)
        };
        if let (Some(command), Some(question)) = (
            given(&definition.privilege_command),
            given(&definition.privilege_prompt),
        ) {
            patterns.privilege_command = Some(command);
            patterns.privilege_prompt = Some(question);
        }
        (patterns, approval)
    }
}

/// Makes `workspace` ready to keep its own profiles in `store`: gives it an
/// identifier if it has none ([`Workspace::ensure_id`]), then moves the
/// profiles (and named secrets) earlier versions kept under its folder path
/// to it. A profile or secret the workspace already has under its
/// identifier is not replaced; the old one is left where it was. Run it
/// when the app opens a workspace.
pub fn prepare_workspace(
    store: &dyn CredentialStore,
    workspace: &mut Workspace,
) -> Result<(), ProfileError> {
    workspace.ensure_id().map_err(|error| {
        ProfileError::Invalid(format!(
            "the workspace has no identifier to keep its credential profiles under: {error}"
        ))
    })?;
    let scope = workspace.credential_scope();
    let by_path = workspace.path_credential_scope();
    if by_path == scope {
        return Ok(());
    }
    for ProfileSummary { name, .. } in store.summaries(&by_path)? {
        if store.summary(&scope, &name)?.is_none() {
            // By name: one the user has yet to choose (#520) stays put.
            if let Some(profile) = store.get(&by_path, &name)? {
                store.put(&scope, &profile)?;
            }
            store.delete(&by_path, &name)?;
        }
    }
    for name in store.secret_names(&by_path)? {
        if store.get_secret(&scope, &name)?.is_none() {
            if let Some(value) = store.get_secret(&by_path, &name)? {
                store.put_secret(&scope, &name, &value)?;
            }
            store.delete_secret(&by_path, &name)?;
        }
    }
    Ok(())
}

fn validate_name(name: &str) -> Result<(), ProfileError> {
    if name.is_empty() {
        return Err(ProfileError::Invalid("a profile needs a name".into()));
    }
    if name.chars().any(char::is_control) {
        return Err(ProfileError::Invalid(
            "a profile name cannot hold control characters".into(),
        ));
    }
    if name.chars().count() > MAX_PROFILE_NAME {
        return Err(ProfileError::Invalid(format!(
            "a profile name can have at most {MAX_PROFILE_NAME} characters"
        )));
    }
    Ok(())
}

/// [`auth`] with the secrets `managed` names left to a secret manager
/// (#177).
fn managed_auth(
    draft: &AuthDraft,
    current: Option<&ProfileAuth>,
    managed: &ManagedDraft,
) -> Result<ProfileAuth, ProfileError> {
    let login = match (draft, &managed.secret) {
        // Of one a manager kept until now, nothing is here to keep.
        (_, None) => auth(
            draft,
            current
                .filter(|current| current.managed().is_none_or(|m| m.secret.is_none()))
                .map(ProfileAuth::kind),
        )?,
        (AuthDraft::Password { .. }, Some(_)) => ProfileAuth::Password {
            password: String::new(),
        },
        (AuthDraft::PrivateKey { key_file, .. }, Some(_)) => auth(
            &AuthDraft::PrivateKey {
                key_file: key_file.clone(),
                passphrase: None,
            },
            None,
        )?,
        (AuthDraft::Agent { .. }, Some(_)) => {
            return Err(ProfileError::Invalid(
                "a login with the SSH agent takes no password from a secret manager".into(),
            ))
        }
    };
    if managed.is_empty() {
        return Ok(login);
    }
    Ok(ProfileAuth::Managed(Box::new(ManagedLogin {
        auth: login,
        secret: managed.secret.clone(),
        enable_secret: managed.enable_secret.clone(),
    })))
}

/// The login of a draft, taking the secrets it leaves out from `current`.
fn auth(draft: &AuthDraft, current: Option<&ProfileAuth>) -> Result<ProfileAuth, ProfileError> {
    match draft {
        AuthDraft::Password { password } => {
            let password = match (password, current) {
                (Some(password), _) => password.clone(),
                (None, Some(ProfileAuth::Password { password })) => password.clone(),
                (None, _) => return Err(ProfileError::Invalid("a password is needed".into())),
            };
            Ok(ProfileAuth::Password { password })
        }
        AuthDraft::PrivateKey {
            key_file,
            passphrase,
        } => {
            if key_file.as_os_str().is_empty() {
                return Err(ProfileError::Invalid("a private key file is needed".into()));
            }
            let passphrase = match (passphrase, current) {
                (Some(passphrase), _) if passphrase.is_empty() => None,
                (Some(passphrase), _) => Some(passphrase.clone()),
                (None, Some(ProfileAuth::PrivateKey { passphrase, .. })) => passphrase.clone(),
                (None, _) => None,
            };
            Ok(ProfileAuth::PrivateKey {
                key_file: key_file.clone(),
                passphrase,
            })
        }
        AuthDraft::Agent { key, only_this_key } => {
            let key = key
                .as_deref()
                .map(str::trim)
                .filter(|key| !key.is_empty())
                .map(str::to_owned);
            if *only_this_key && key.is_none() {
                return Err(ProfileError::Invalid(
                    "\"Only this key\" needs a key to be named".into(),
                ));
            }
            Ok(ProfileAuth::Agent {
                key,
                only_this_key: *only_this_key,
            })
        }
    }
}

/// Every `credential_profile` set in `folder` and below, by lower-case
/// name, keeping the first spelling met.
fn collect_profile_names(folder: &Folder, names: &mut BTreeMap<String, String>) {
    let own = folder.settings.credential_profile.iter().chain(
        folder
            .hosts
            .iter()
            .filter_map(|h| h.settings.credential_profile.as_ref()),
    );
    for name in own {
        names
            .entry(names::folded(name))
            .or_insert_with(|| name.clone());
    }
    for child in &folder.folders {
        collect_profile_names(child, names);
    }
}

/// The CA file `written` (a relative path) inside the workspace folder
/// `root` (#133), or why it is refused: it must be plain names, no `..`
/// nor a drive or root, and no part of it a link (a symbolic link or a
/// junction), which could lead out of the workspace, to a network share
/// say. The parts that do not exist are left to the reading to report.
fn inside_workspace(root: &Path, written: &Path) -> Result<PathBuf, &'static str> {
    use std::path::Component;
    let mut path = root.to_path_buf();
    for part in written.components() {
        match part {
            Component::Normal(name) => path.push(name),
            Component::CurDir => {}
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => {
                return Err("leads out of the workspace folder");
            }
        }
        if std::fs::symlink_metadata(&path).is_ok_and(|meta| meta.file_type().is_symlink()) {
            return Err("goes through a link, which could lead out of the workspace folder");
        }
    }
    Ok(path)
}
