//! Secrets kept in the team's own secret manager (#177): a credential
//! profile on this computer can hold a reference to an item of 1Password,
//! Bitwarden, HashiCorp Vault or `pass` in place of a password, a key
//! passphrase or an enable secret.
//!
//! When a login needs the secret, [`SecretLookups`] runs the manager's
//! official command line client with a fixed list of arguments (never
//! through a shell), reads the secret from its standard output and hands it
//! to that login. It is never written to the disk, the keychain or the
//! vault. Everything before the login (a plan, a listing, the check of
//! where a stored login goes, #93) works with the reference alone.
//!
//! The reference is part of the profile, so it lives in the credential
//! store, per user and per computer. A workspace only names a profile: it
//! can neither set a reference nor name the program.
//!
//! - [`SecretReference`]: what is written in the profile, checked so that no
//!   part of it can be read as an option.
//! - `client`: the argument lists, the run itself, and what its failures
//!   mean. What the client writes to its standard error is only looked at
//!   for known phrases and never passed on: it may hold anything.
//! - [`SecretLookups`] (`lookups`): one client at a time per manager, one
//!   run shared by every login that waits for the same reference, and how
//!   long a secret is held.

use std::fmt;

use serde::{Deserialize, Serialize};

use super::{ProfileAuth, ProfileError};

mod client;
mod lookups;

pub use client::{ManagerProgram, SecretPrograms};
pub(crate) use lookups::Wanted;
pub use lookups::{
    ManagedSecret, SecretLookups, WaitingLookup, LOOKUP_HOLD, LOOKUP_TIME_LIMIT,
    UNATTENDED_TIME_LIMIT,
};

/// What a lookup ends with.
type SecretValueOrReason = Result<super::SecretValue, FailureReason>;

/// The longest part of a reference accepted, in characters.
const MAX_PART: usize = 1000;

/// A secret manager the app can ask.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SecretManager {
    OnePassword,
    Bitwarden,
    Vault,
    Pass,
}

impl SecretManager {
    pub const ALL: [Self; 4] = [Self::OnePassword, Self::Bitwarden, Self::Vault, Self::Pass];

    /// Its name, as its makers write it.
    pub fn title(self) -> &'static str {
        match self {
            Self::OnePassword => "1Password",
            Self::Bitwarden => "Bitwarden",
            Self::Vault => "HashiCorp Vault",
            Self::Pass => "pass",
        }
    }

    /// What the preferences name it by.
    pub fn key(self) -> &'static str {
        match self {
            Self::OnePassword => "one_password",
            Self::Bitwarden => "bitwarden",
            Self::Vault => "vault",
            Self::Pass => "pass",
        }
    }

    /// The name of its command line client.
    pub fn program(self) -> &'static str {
        match self {
            Self::OnePassword => "op",
            Self::Bitwarden => "bw",
            Self::Vault => "vault",
            Self::Pass => "pass",
        }
    }
}

impl fmt::Display for SecretManager {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.title())
    }
}

/// Where a secret is in a manager. Not a secret itself: it is shown, and
/// says nothing without the manager.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(tag = "manager", rename_all = "snake_case")]
pub enum SecretReference {
    /// A 1Password secret reference, `op://vault/item/field` (or
    /// `op://vault/item/section/field`), and the account to ask when the
    /// client knows more than one.
    OnePassword {
        reference: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        account: Option<String>,
    },
    /// A Bitwarden item (its id, or a name only one item has) and what to
    /// read of it: `password`, `notes`, or the name of a custom field.
    Bitwarden { item: String, field: String },
    /// A path of a key/value engine of HashiCorp Vault, its mount included
    /// (`secret/network/core`), and the field to read.
    Vault { path: String, field: String },
    /// An entry of `pass`: the first line of it is the secret.
    Pass { entry: String },
}

impl SecretReference {
    pub fn manager(&self) -> SecretManager {
        match self {
            Self::OnePassword { .. } => SecretManager::OnePassword,
            Self::Bitwarden { .. } => SecretManager::Bitwarden,
            Self::Vault { .. } => SecretManager::Vault,
            Self::Pass { .. } => SecretManager::Pass,
        }
    }

    /// The reference as it is kept: each part trimmed. Refused when a part
    /// is empty, starts with a dash (the client would read it as an
    /// option), holds a control character, or cannot be a reference of that
    /// manager.
    pub fn checked(&self) -> Result<Self, String> {
        match self {
            Self::OnePassword { reference, account } => {
                let reference = part("the secret reference", reference)?;
                let rest = reference.strip_prefix("op://").ok_or_else(|| {
                    "a 1Password secret reference starts with op:// (in 1Password: the menu of a field, Copy Secret Reference)"
                        .to_string()
                })?;
                let path = rest.split('?').next().unwrap_or_default();
                let parts: Vec<&str> = path.split('/').collect();
                if !(3..=4).contains(&parts.len())
                    || parts.iter().any(|part| part.trim().is_empty())
                {
                    return Err(
                        "a 1Password secret reference names a vault, an item and a field: op://vault/item/field"
                            .into(),
                    );
                }
                let account = match account.as_deref().map(str::trim) {
                    None | Some("") => None,
                    Some(account) => Some(part("the account", account)?),
                };
                Ok(Self::OnePassword { reference, account })
            }
            Self::Bitwarden { item, field } => Ok(Self::Bitwarden {
                item: part("the item", item)?,
                field: part("the field", field)?,
            }),
            Self::Vault { path, field } => {
                let path = part("the path", path)?;
                let path = path.trim_matches('/').to_owned();
                Ok(Self::Vault {
                    path: part("the path", &path)?,
                    field: part("the field", field)?,
                })
            }
            Self::Pass { entry } => {
                let entry = part("the entry", entry)?;
                let entry = part("the entry", entry.trim_matches('/'))?;
                if entry.split('/').any(|part| part == "..") {
                    return Err("the entry cannot hold ..".into());
                }
                Ok(Self::Pass { entry })
            }
        }
    }

    /// The account it names, of a manager whose client can know several.
    pub fn account(&self) -> Option<&str> {
        match self {
            Self::OnePassword { account, .. } => account.as_deref(),
            _ => None,
        }
    }

    /// The parts the user wrote: what a client may repeat in an error.
    fn parts(&self) -> Vec<&str> {
        match self {
            Self::OnePassword { reference, account } => {
                let mut parts = vec![reference.as_str()];
                parts.extend(reference.split('/'));
                parts.extend(account.as_deref());
                parts
            }
            Self::Bitwarden { item, field } => vec![item, field],
            Self::Vault { path, field } => vec![path, field],
            Self::Pass { entry } => vec![entry],
        }
    }
}

impl fmt::Display for SecretReference {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::OnePassword { reference, account } => {
                f.write_str(reference)?;
                match account {
                    Some(account) => write!(f, " in the account {account}"),
                    None => Ok(()),
                }
            }
            Self::Bitwarden { item, field } => write!(f, "{field} of {item}"),
            Self::Vault { path, field } => write!(f, "{field} of {path}"),
            Self::Pass { entry } => f.write_str(entry),
        }
    }
}

/// `text` trimmed, as one part of a reference called `what`.
fn part(what: &str, text: &str) -> Result<String, String> {
    let text = text.trim();
    if text.is_empty() {
        return Err(format!("{what} is needed"));
    }
    if text.starts_with('-') {
        return Err(format!(
            "{what} cannot start with a dash: the client would read it as an option"
        ));
    }
    if text.chars().any(char::is_control) {
        return Err(format!("{what} cannot hold control characters"));
    }
    if text.chars().count() > MAX_PART {
        return Err(format!("{what} can have at most {MAX_PART} characters"));
    }
    Ok(text.to_owned())
}

/// What a profile's login takes from a secret manager: the login as kept
/// here, and a reference in place of each secret that is not.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ManagedLogin {
    /// The login itself. The secret [`Self::secret`] stands for is empty in
    /// it. Never managed itself.
    pub auth: ProfileAuth,
    /// Where the password is, or the passphrase of the private key.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub secret: Option<SecretReference>,
    /// Where the enable secret is.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub enable_secret: Option<SecretReference>,
}

impl fmt::Debug for ManagedLogin {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ManagedLogin")
            .field("auth", &self.auth)
            .field("from", &self.secret)
            .field("enable_from", &self.enable_secret)
            .finish()
    }
}

/// The references of a profile the user saves
/// ([`super::Profiles::save_managed`]): what is `None` is kept on this
/// computer, as the draft says.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ManagedDraft {
    /// For the password, or the passphrase of the private key.
    #[serde(default)]
    pub secret: Option<SecretReference>,
    #[serde(default)]
    pub enable_secret: Option<SecretReference>,
}

impl ManagedDraft {
    pub fn is_empty(&self) -> bool {
        self.secret.is_none() && self.enable_secret.is_none()
    }

    pub(super) fn checked(&self) -> Result<Self, ProfileError> {
        let check = |reference: &Option<SecretReference>| {
            reference
                .as_ref()
                .map(SecretReference::checked)
                .transpose()
                .map_err(ProfileError::Invalid)
        };
        Ok(Self {
            secret: check(&self.secret)?,
            enable_secret: check(&self.enable_secret)?,
        })
    }
}

/// Which secret of a profile is asked for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SecretPurpose {
    Password,
    Passphrase,
    EnableSecret,
}

impl fmt::Display for SecretPurpose {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Password => "the password",
            Self::Passphrase => "the key passphrase",
            Self::EnableSecret => "the enable secret",
        })
    }
}

/// A secret manager did not give a secret. Never holds the secret, nor
/// anything its client wrote.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, thiserror::Error)]
#[error("{} did not give {what} of the profile {profile}: {}", .manager.title(), .reason.told(*.manager))]
pub struct SecretFailure {
    pub manager: SecretManager,
    pub what: SecretPurpose,
    /// The profile's name.
    pub profile: String,
    pub reason: FailureReason,
}

/// Why a secret manager did not give a secret.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "reason", rename_all = "snake_case")]
pub enum FailureReason {
    /// Its client is not on the `PATH`, and none is set.
    NotInstalled,
    /// The client that was found or set is not one the app runs.
    ProgramRefused {
        why: String,
    },
    /// The system could not start it.
    NotStarted {
        why: String,
    },
    NotSignedIn,
    Locked,
    /// The person asked said no, or closed the question.
    Declined,
    /// The manager itself gave up waiting for the person it asked.
    Unanswered,
    /// No such vault, item, field, path or entry.
    NoSuchItem {
        reference: String,
    },
    /// The name fits more than one item.
    SeveralItems {
        reference: String,
    },
    /// The name was found only as a part of another item's.
    OtherItem {
        reference: String,
    },
    /// It is encrypted to no key that is here.
    NotDecrypted {
        reference: String,
    },
    /// The passphrase of the key it would be decrypted with was wrong.
    WrongPassphrase,
    /// The account or token may not read it.
    Forbidden {
        reference: String,
    },
    /// The client could not reach its server.
    Unreachable,
    TimedOut {
        seconds: u64,
        /// Nobody was there to answer it (a scheduled run).
        unattended: bool,
    },
    /// It gave nothing.
    Empty,
    /// It gave more than one line, or control characters.
    NotOneLine,
    TooLong,
    /// It ended with this code, for a reason the app does not know.
    Ended {
        code: Option<i32>,
    },
    /// The user stopped the lookup.
    Stopped,
    /// The app's own vault was locked meanwhile.
    VaultLocked,
    /// Nothing here can ask a secret manager.
    Unavailable,
    /// The running app, which was asked for it, said no.
    AppRefused {
        why: String,
    },
}

/// Which other references a failure answers too: a job does not ask the
/// manager for those.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Reach {
    /// The one that was asked for.
    Reference,
    /// Every one of the same account ([`SecretReference::account`]).
    Account,
    /// Every one of the manager.
    Manager,
}

impl FailureReason {
    /// Whether nobody answered the manager in time: the app's time ran
    /// out, or the manager's own. Not a "no".
    pub(crate) fn nobody_answered(&self) -> bool {
        matches!(self, Self::TimedOut { .. } | Self::Unanswered)
    }

    fn reach(&self) -> Reach {
        match self {
            Self::NotInstalled
            | Self::ProgramRefused { .. }
            | Self::NotStarted { .. }
            | Self::Unreachable
            | Self::TimedOut { .. }
            | Self::Stopped
            | Self::VaultLocked
            | Self::Unavailable => Reach::Manager,
            Self::NotSignedIn
            | Self::Locked
            | Self::Declined
            | Self::Unanswered
            | Self::WrongPassphrase => Reach::Account,
            Self::NoSuchItem { .. }
            | Self::SeveralItems { .. }
            | Self::OtherItem { .. }
            | Self::NotDecrypted { .. }
            | Self::Forbidden { .. }
            | Self::Empty
            | Self::NotOneLine
            | Self::TooLong
            | Self::Ended { .. }
            | Self::AppRefused { .. } => Reach::Reference,
        }
    }

    /// What happened, and what to do about it.
    fn told(&self, manager: SecretManager) -> String {
        let program = manager.program();
        match self {
            Self::NotInstalled if manager == SecretManager::Pass && cfg!(windows) => {
                "pass does not run on Windows; keep the secret in another manager, or on this computer".into()
            }
            Self::NotInstalled => format!(
                "its command line client ({program}) was not found on the PATH. Install it, or choose the program in Settings, Vault and secret managers"
            ),
            Self::ProgramRefused { why } => format!("its client is not run: {why}"),
            Self::NotStarted { why } => format!("its client could not be started ({why})"),
            Self::NotSignedIn => match manager {
                SecretManager::OnePassword => "its client is not signed in. In the 1Password app, turn on the integration with 1Password CLI (Settings, Developer)".into(),
                SecretManager::Bitwarden => "its client is not logged in. Run bw login and bw unlock, and set BW_SESSION for your user before this program starts".into(),
                SecretManager::Vault => "its client has no valid token. Run vault login".into(),
                SecretManager::Pass => "its store cannot be read. Run pass init".into(),
            },
            Self::Locked => match manager {
                SecretManager::Bitwarden => "it is locked. Run bw unlock, and set BW_SESSION for your user before this program starts".into(),
                SecretManager::Vault => "the server is sealed. It has to be unsealed first".into(),
                SecretManager::Pass => "the key of its store could not be used. Unlock it (gpg must be able to ask in a window of its own) and try again".into(),
                SecretManager::OnePassword => "it is locked. Unlock it and try again".into(),
            },
            Self::Declined => "the request was turned down. Try again and approve it".into(),
            Self::Unanswered => {
                "it asked for an approval or a passphrase, and nobody answered it in time. Try again and answer it".into()
            }
            Self::NoSuchItem { reference } => {
                format!("it has nothing at {reference}. Check the reference in the profile")
            }
            Self::SeveralItems { reference } => format!(
                "more than one item fits {reference}. Use the item's id in the profile"
            ),
            Self::OtherItem { reference } => format!(
                "it has no item named {reference}, only another one that fits. Use the item's whole name or its id in the profile"
            ),
            Self::NotDecrypted { reference } => format!(
                "{reference} could not be decrypted: no key it is encrypted to is here"
            ),
            Self::WrongPassphrase => {
                "the passphrase of the key of its store was wrong, or was not given. Try again and type it".into()
            }
            Self::Forbidden { reference } => {
                format!("this account may not read {reference}")
            }
            Self::Unreachable => match manager {
                SecretManager::Vault => "its server could not be reached. Check VAULT_ADDR and the network".into(),
                _ => "its server could not be reached".into(),
            },
            Self::TimedOut { seconds, unattended: true } => format!(
                "its client did not answer within {seconds} s. It was probably waiting for someone to unlock or approve it, and nobody is there in a scheduled run"
            ),
            Self::TimedOut { seconds, .. } => format!(
                "its client did not answer within {seconds} s. If it asks you to unlock or approve it, do so and try again"
            ),
            Self::Empty => "it gave an empty value".into(),
            Self::NotOneLine => "what it gave is not one line of text, so it cannot be a password".into(),
            Self::TooLong => "what it gave is too long to be a password".into(),
            Self::Ended { code: Some(code) } => format!(
                "its client ended with the code {code}. Run {program} yourself to see why: what it said is not shown here, as it may hold a secret"
            ),
            Self::Ended { code: None } => "its client was ended by the system".into(),
            Self::Stopped => "the lookup was stopped".into(),
            Self::VaultLocked => "the vault of this app was locked meanwhile. Unlock it and try again".into(),
            Self::Unavailable => "secret managers cannot be asked here".into(),
            Self::AppRefused { why } => format!("the running app refused: {why}"),
        }
    }
}
