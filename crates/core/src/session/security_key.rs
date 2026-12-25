//! Key files whose private half is in a FIDO security key (#124): the
//! `ed25519-sk` and `ecdsa-sk` files `ssh-keygen` makes. The file holds a
//! handle; the security key signs, once it is touched.
//!
//! The login ([`KeySigner`]) is the same everywhere: russh offers the key,
//! and only once the server takes it is a signature asked for. One login at
//! a time uses the security key, the user is told what is waited for, the
//! connect timeout stops meanwhile ([`UserWait`]) and the whole wait has a
//! limit ([`TOUCH_LIMIT`]).
//!
//! What reaches the security key is behind [`Authenticator`]: on Windows
//! the system's own dialog ([`windows`]), elsewhere the installed OpenSSH's
//! helper ([`SshSkHelper`]); [`use_authenticator`] replaces it, as the
//! tests do. A platform without either says so
//! ([`SecurityKeyFailure::Unavailable`]).
//!
//! Nothing is asked of a security key when nobody is there to touch it
//! ([`super::OpenOptions::attended`]): jobs leave such hosts out when they
//! are planned ([`login_needing_person`]).

#[cfg(any(windows, test))]
mod answer;
mod helper;
#[cfg(windows)]
mod windows;

use std::future::Future;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::{Arc, OnceLock, PoisonError, RwLock};
use std::time::Duration;

use russh::keys::agent::AgentIdentity;
use russh::keys::signature::Verifier;
use russh::keys::ssh_encoding::Encode;
use russh::keys::ssh_key::private::KeypairData;
use russh::keys::ssh_key::public::KeyData;
use russh::keys::ssh_key::Signature;
use russh::keys::{HashAlg, PrivateKey};
use tokio::sync::{mpsc, Mutex, OwnedMutexGuard};
use tokio::time::Instant;
use zeroize::{Zeroize, Zeroizing};

pub use helper::SshSkHelper;

use super::{
    passphrase, passphrase::Passphrases, LoginPrompt, LoginQuestion, OpenError, Prompter,
    QuestionId, SessionEvent, SshAuth,
};

/// How long one login may wait for its security key, from the first
/// signature it needs: its turn, the PIN and the touch included. An OpenSSH
/// server gives a login 120 s (`LoginGraceTime`), the connection included.
pub const TOUCH_LIMIT: Duration = Duration::from_secs(100);

/// The key asks for a touch at each signature (`SSH_SK_USER_PRESENCE_REQD`).
const NEEDS_TOUCH: u8 = 0x01;
/// The key asks for its PIN or a fingerprint too
/// (`SSH_SK_USER_VERIFICATION_REQD`).
const NEEDS_VERIFICATION: u8 = 0x04;

/// What the applications of keys made for SSH start with. A key made for a
/// web site (`https://...`) must never sign here: the site would take the
/// signature for a login of its own.
const SSH_APPLICATION: &str = "ssh:";

/// Why a security key gave no signature.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum SecurityKeyFailure {
    /// Nobody is there to touch it: a job, a script's tunnel.
    #[error("it needs a touch, and nobody can be asked for one here; open the host in a terminal")]
    NobodyToTouch,
    /// No security key plugged in holds the key.
    #[error("the security key it belongs to is not plugged in; plug it in and connect again")]
    NotFound,
    /// The security key wants its PIN, and the request brought none. The
    /// login asks for it and tries again. OpenSSH's helper has one code for
    /// this and for a key that gave up waiting for its touch.
    #[error("the security key asks for its PIN")]
    PinNeeded,
    /// It wants another PIN than the one it was given, or gave up waiting
    /// for its touch: the same code again.
    #[error(
        "the security key refused the PIN or was not touched in time; too many wrong PINs lock \
         the key"
    )]
    PinRefused,
    /// The user turned the request down.
    #[error("the request was cancelled")]
    Cancelled,
    #[error("the security key was not touched in time")]
    TimedOut,
    /// The key was made for something else than SSH.
    #[error("it was made for {application}, not for SSH")]
    NotForSsh { application: String },
    /// This computer has nothing that reaches a security key: says what is
    /// missing.
    #[error("{0}")]
    Unavailable(String),
    #[error("{0}")]
    Failed(String),
}

impl SecurityKeyFailure {
    /// Whether another try with a person there may end otherwise (#125): one
    /// who waited for this login then asks for the touch itself. Otherwise
    /// the same comes of every try.
    pub(super) fn takes_a_person(&self) -> bool {
        match self {
            Self::NobodyToTouch
            | Self::NotFound
            | Self::PinNeeded
            | Self::PinRefused
            | Self::Cancelled
            | Self::TimedOut => true,
            Self::NotForSsh { .. } | Self::Unavailable(_) | Self::Failed(_) => false,
        }
    }
}

/// One signature asked of a security key.
pub struct SecurityKeyRequest {
    /// The key file's contents, decrypted: its algorithm, the application
    /// it was made for, its flags and the handle the security key knows it
    /// by.
    pub key: Arc<PrivateKey>,
    /// What to sign: the security key signs its SHA-256 hash (OpenSSH's
    /// `PROTOCOL.u2f`).
    pub data: Vec<u8>,
    /// The security key's PIN, once it asked for it
    /// ([`SecurityKeyFailure::PinNeeded`]).
    pub pin: Option<Zeroizing<String>>,
    /// How long the user has left.
    pub limit: Duration,
    /// Held as long as the security key may be busy with the request.
    _turn: Option<OwnedMutexGuard<()>>,
}

impl SecurityKeyRequest {
    /// A request that waits for no other login's.
    pub fn new(
        key: Arc<PrivateKey>,
        data: Vec<u8>,
        pin: Option<Zeroizing<String>>,
        limit: Duration,
    ) -> Self {
        Self {
            key,
            data,
            pin,
            limit,
            _turn: None,
        }
    }
}

/// A signature on its way.
pub type Signing = Pin<Box<dyn Future<Output = Result<Signature, SecurityKeyFailure>> + Send>>;

/// What asks a security key to sign.
pub trait Authenticator: Send + Sync {
    /// Asks for the signature. Dropping it before it is there gives the
    /// request up. The request is kept until the security key is free for
    /// the next one.
    fn sign(&self, request: SecurityKeyRequest) -> Signing;
}

static AUTHENTICATOR: RwLock<Option<Arc<dyn Authenticator>>> = RwLock::new(None);

/// Asks `authenticator` for every signature of a security key from now on,
/// instead of the platform's.
pub fn use_authenticator(authenticator: Arc<dyn Authenticator>) {
    *AUTHENTICATOR
        .write()
        .unwrap_or_else(PoisonError::into_inner) = Some(authenticator);
}

fn authenticator() -> Arc<dyn Authenticator> {
    AUTHENTICATOR
        .read()
        .unwrap_or_else(PoisonError::into_inner)
        .clone()
        .unwrap_or_else(platform)
}

#[cfg(windows)]
fn platform() -> Arc<dyn Authenticator> {
    Arc::new(windows::WindowsDialog)
}

#[cfg(not(windows))]
fn platform() -> Arc<dyn Authenticator> {
    Arc::new(SshSkHelper::installed())
}

/// The turn to use a security key: one signature at a time in the app, as
/// a touch says nothing about which login it is for.
fn turns() -> Arc<Mutex<()>> {
    static TURNS: OnceLock<Arc<Mutex<()>>> = OnceLock::new();
    TURNS.get_or_init(Arc::default).clone()
}

/// The application, flags and handle of a security key's `key`; `None` for
/// any other key.
fn parts(key: &PrivateKey) -> Option<(&str, u8, &[u8])> {
    match key.key_data() {
        KeypairData::SkEd25519(sk) => {
            Some((sk.public().application(), sk.flags(), sk.key_handle()))
        }
        KeypairData::SkEcdsaSha2NistP256(sk) => {
            Some((sk.public().application(), sk.flags(), sk.key_handle()))
        }
        _ => None,
    }
}

/// Whether a security key signs for `key`.
pub(super) fn is_security_key(key: &PrivateKey) -> bool {
    parts(key).is_some()
}

/// The application the key file `key_file` was made for, if it is a
/// security key's. Read from the public half, which an encrypted file shows
/// without its passphrase.
fn application_of(key_file: &Path) -> Option<String> {
    let text = Zeroizing::new(std::fs::read_to_string(key_file).ok()?);
    match PrivateKey::from_openssh(text.as_str())
        .ok()?
        .public_key()
        .key_data()
    {
        KeyData::SkEd25519(sk) => Some(sk.application().to_owned()),
        KeyData::SkEcdsaSha2NistP256(sk) => Some(sk.application().to_owned()),
        _ => None,
    }
}

/// The key file `auth` logs in with.
fn key_file_of(auth: &SshAuth) -> Option<&Path> {
    match auth {
        SshAuth::PrivateKey { key_file, .. } => Some(key_file),
        SshAuth::Managed(from) => from.key_file.as_deref(),
        _ => None,
    }
}

/// What a login with a key file needs a person for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum KeyNeeds {
    /// To touch the security key.
    Touch,
    /// To type the passphrase: the file is encrypted, with none known.
    Passphrase,
}

/// The key file `auth` logs in with, if it needs a person each time, and
/// what for (a touch before a passphrase: nothing stored spares it). The
/// passphrases `known` need nobody.
pub(crate) fn login_needing_person(
    auth: &SshAuth,
    known: Passphrases,
) -> Option<(PathBuf, KeyNeeds)> {
    key_file_of(auth)
        .filter(|key_file| application_of(key_file).is_some())
        .map(|key_file| (key_file.to_owned(), KeyNeeds::Touch))
        .or_else(|| {
            passphrase::login_needing_passphrase(auth, known)
                .map(|key_file| (key_file, KeyNeeds::Passphrase))
        })
}

fn refused(key_file: &Path, failure: SecurityKeyFailure) -> OpenError {
    OpenError::SecurityKey {
        file: key_file.display().to_string(),
        failure,
    }
}

/// Whether a key made for `application` may sign for this login.
fn may_sign(application: &str, attended: bool) -> Result<(), SecurityKeyFailure> {
    if !attended {
        return Err(SecurityKeyFailure::NobodyToTouch);
    }
    if !application.starts_with(SSH_APPLICATION) {
        return Err(SecurityKeyFailure::NotForSsh {
            application: super::device_text(application, super::MAX_DEVICE_QUESTION, false),
        });
    }
    Ok(())
}

/// Refuses a login with a security key's file that cannot end well before
/// anything is asked for it or sent: nobody can touch the key, or it is not
/// for SSH.
pub(super) fn check(auth: &SshAuth, attended: bool) -> Result<(), OpenError> {
    let Some(key_file) = key_file_of(auth) else {
        return Ok(());
    };
    match application_of(key_file) {
        Some(application) => {
            may_sign(&application, attended).map_err(|failure| refused(key_file, failure))
        }
        None => Ok(()),
    }
}

/// Why [`KeySigner`] gave no signature.
#[derive(Debug)]
pub(super) enum SignError {
    /// The connection to the server is gone.
    ConnectionLost,
    /// The vault was locked while the user was waited for (#355).
    VaultLocked,
    Failed(SecurityKeyFailure),
}

impl From<russh::SendError> for SignError {
    fn from(_: russh::SendError) -> Self {
        Self::ConnectionLost
    }
}

impl From<SecurityKeyFailure> for SignError {
    fn from(failure: SecurityKeyFailure) -> Self {
        Self::Failed(failure)
    }
}

/// Signs one login with a security key: what russh asks once the server has
/// taken the key.
pub(super) struct KeySigner<'a> {
    key: Arc<PrivateKey>,
    key_file: &'a Path,
    prompter: &'a mut Prompter,
    authenticator: Arc<dyn Authenticator>,
    limit: Duration,
    /// When the wait is over, set by the first signature asked for.
    deadline: Option<Instant>,
    /// The PIN, for the rest of this login: a certificate and then the key
    /// alone are two signatures.
    pin: Option<Zeroizing<String>>,
    /// The pane was told once.
    told: bool,
}

/// Says what the login waits for ([`SessionEvent::Waiting`]), until it is
/// dropped.
struct Waiting(mpsc::UnboundedSender<SessionEvent>);

impl Waiting {
    fn for_(prompter: &Prompter, what: String) -> Self {
        let _ = prompter.events.send(SessionEvent::Waiting(Some(what)));
        Self(prompter.events.clone())
    }
}

impl Drop for Waiting {
    fn drop(&mut self) {
        let _ = self.0.send(SessionEvent::Waiting(None));
    }
}

impl<'a> KeySigner<'a> {
    pub(super) fn new(
        key: Arc<PrivateKey>,
        key_file: &'a Path,
        prompter: &'a mut Prompter,
    ) -> Result<Self, OpenError> {
        // Checked before connecting too ([`check`]): the file may have
        // changed since.
        let (application, ..) = parts(&key).unwrap_or_default();
        may_sign(application, prompter.attended).map_err(|failure| refused(key_file, failure))?;
        Ok(Self {
            key,
            key_file,
            prompter,
            authenticator: authenticator(),
            limit: TOUCH_LIMIT,
            deadline: None,
            pin: None,
            told: false,
        })
    }

    /// What a login that ended with `error` reports.
    pub(super) fn error(&self, error: SignError) -> OpenError {
        match error {
            SignError::ConnectionLost => OpenError::Protocol("the connection was lost".into()),
            SignError::VaultLocked => OpenError::VaultLocked,
            SignError::Failed(failure) => refused(self.key_file, failure),
        }
    }

    /// `waiting` (for the user), ended by the limit and by a lock of the
    /// vault.
    async fn wait<T>(
        &self,
        deadline: Instant,
        waiting: impl Future<Output = T>,
    ) -> Result<T, SignError> {
        let limited = async { Some(tokio::time::timeout_at(deadline, waiting).await) };
        match self.prompter.user.during(limited).await {
            Some(Ok(done)) => Ok(done),
            Some(Err(_)) => Err(SecurityKeyFailure::TimedOut.into()),
            None => Err(SignError::VaultLocked),
        }
    }

    /// The file's name and the server the login is for, as the user is told.
    fn what_for(&self) -> String {
        let name = self
            .key_file
            .file_name()
            .unwrap_or(self.key_file.as_os_str())
            .to_string_lossy();
        match &self.prompter.jump_host {
            Some(jump_host) => format!("({name}) for the jump host {jump_host}"),
            None => format!("({name}) for {}", self.prompter.host),
        }
    }

    async fn signature(&mut self, data: &[u8]) -> Result<Signature, SignError> {
        let deadline = *self
            .deadline
            .get_or_insert_with(|| Instant::now() + self.limit);
        loop {
            let turn = match turns().try_lock_owned() {
                Ok(turn) => turn,
                Err(_) => {
                    let _said = Waiting::for_(
                        self.prompter,
                        "another login is using your security key".into(),
                    );
                    self.wait(deadline, turns().lock_owned()).await?
                }
            };
            let touch = parts(&self.key).is_none_or(|(_, flags, _)| flags & NEEDS_TOUCH != 0);
            let what = format!(
                "{} your security key {}",
                if touch { "touch" } else { "using" },
                self.what_for()
            );
            // In a terminal, in the pane too: there may be no other window
            // that asks, and the status line is easy to miss.
            if !self.told && self.prompter.notices.is_none() {
                self.prompter.notice(&what);
            }
            self.told = true;
            let said = Waiting::for_(self.prompter, what);
            self.prompter.jumps.touch_asked();
            let signing = self.authenticator.sign(SecurityKeyRequest {
                key: Arc::clone(&self.key),
                data: data.to_vec(),
                pin: self.pin.clone(),
                limit: deadline.saturating_duration_since(Instant::now()),
                _turn: Some(turn),
            });
            let outcome = self.wait(deadline, signing).await?;
            drop(said);
            match outcome {
                Ok(signature) => {
                    // Never sent on trust: a wrong one would count against
                    // the account as a failed login.
                    let public = self.key.public_key().key_data();
                    return match public.verify(data, &signature) {
                        Ok(()) => Ok(signature),
                        Err(_) => Err(SecurityKeyFailure::Failed(
                            "the security key's answer is not a signature by this key".into(),
                        )
                        .into()),
                    };
                }
                Err(SecurityKeyFailure::PinNeeded) if self.pin.is_none() => {
                    self.pin = Some(self.ask_pin(deadline).await?);
                }
                // One PIN a login: a security key locks for good after
                // eight wrong ones.
                Err(SecurityKeyFailure::PinNeeded) => {
                    return Err(SecurityKeyFailure::PinRefused.into())
                }
                Err(failure) => return Err(failure.into()),
            }
        }
    }

    async fn ask_pin(&mut self, deadline: Instant) -> Result<Zeroizing<String>, SignError> {
        let file = self.key_file.display();
        let verifies =
            parts(&self.key).is_some_and(|(_, flags, _)| flags & NEEDS_VERIFICATION != 0);
        // A key set to always want its PIN is asked for it whatever its
        // file says; without that, a missed touch is the likelier reason.
        let why = if verifies {
            format!("The security key of {file} asks for its PIN.")
        } else {
            format!(
                "The security key of {file} was not touched in time, or it asks for its PIN. \
                 If it has a PIN, type it, then touch the key. If it has no PIN, cancel, \
                 connect again and touch the key."
            )
        };
        let prompt = LoginPrompt {
            id: QuestionId::default(),
            name: "Security key PIN".into(),
            instructions: format!(
                "{why} The PIN is used for this login only and stays on this computer. Too many \
                 wrong PINs lock the key."
            ),
            questions: vec![LoginQuestion {
                text: "PIN: ".into(),
                echo: false,
            }],
            passphrase: None,
            device: None,
            sent_to: None,
        };
        let answers = tokio::time::timeout_at(deadline, self.prompter.ask_kept_here(prompt)).await;
        let mut answers = match answers {
            Err(_) => return Err(SecurityKeyFailure::TimedOut.into()),
            // Nobody answers any more; a lock of the vault is told apart by
            // the session.
            Ok(None) => return Err(SecurityKeyFailure::Cancelled.into()),
            Ok(Some(answers)) => answers,
        };
        let pin = Zeroizing::new(answers.pop().unwrap_or_default());
        answers.zeroize();
        if pin.is_empty() {
            return Err(SecurityKeyFailure::Cancelled.into());
        }
        Ok(pin)
    }
}

impl russh::Signer for KeySigner<'_> {
    type Error = SignError;

    async fn auth_sign(
        &mut self,
        _key: &AgentIdentity,
        _hash_alg: Option<HashAlg>,
        mut to_sign: Vec<u8>,
    ) -> Result<Vec<u8>, SignError> {
        let unwritable =
            |error: &dyn std::fmt::Display| SecurityKeyFailure::Failed(error.to_string());
        let blob = self
            .signature(&to_sign)
            .await?
            .encode_vec()
            .map_err(|error| unwritable(&error))?;
        // As an agent's answer is passed on: the signed data, then the
        // signature as one string.
        blob.encode(&mut to_sign)
            .map_err(|error| unwritable(&error))?;
        Ok(to_sign)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::session::{JumpAccess, QuestionIds, UserWait};

    /// Never answers, and says when it was given up.
    struct Untouched(Arc<std::sync::atomic::AtomicBool>);

    impl Authenticator for Untouched {
        fn sign(&self, request: SecurityKeyRequest) -> Signing {
            struct GivenUp(Arc<std::sync::atomic::AtomicBool>);
            impl Drop for GivenUp {
                fn drop(&mut self) {
                    self.0.store(true, std::sync::atomic::Ordering::SeqCst);
                }
            }
            let given_up = GivenUp(self.0.clone());
            Box::pin(async move {
                let _held = (given_up, request);
                std::future::pending().await
            })
        }
    }

    fn security_key() -> PrivateKey {
        use russh::keys::ssh_key::private::SkEd25519;
        use russh::keys::ssh_key::public;
        let point = public::Ed25519PublicKey([7; 32]);
        let sk = SkEd25519::new(public::SkEd25519::new(point, "ssh:"), 1, vec![1, 2, 3]).unwrap();
        PrivateKey::new(KeypairData::SkEd25519(sk), "").unwrap()
    }

    #[tokio::test]
    async fn an_untouched_key_is_given_up_after_the_limit() {
        let given_up = Arc::default();
        let (events, mut told) = mpsc::unbounded_channel();
        let (_answers, answers) = mpsc::unbounded_channel();
        let mut prompter = Prompter {
            events,
            answers,
            jump_host: Some("bastion".into()),
            host: "192.0.2.1".into(),
            user: UserWait::default(),
            banners: None,
            notices: None,
            ids: QuestionIds,
            password_refused: Arc::default(),
            trying: None,
            pass: None,
            again: None,
            automatic: false,
            jumps: JumpAccess::for_plan(),
            attended: true,
            warned: std::collections::BTreeSet::new(),
        };
        let mut signer = KeySigner {
            authenticator: Arc::new(Untouched(Arc::clone(&given_up))),
            limit: Duration::from_millis(50),
            ..KeySigner::new(
                Arc::new(security_key()),
                Path::new("keys/id_ed25519_sk"),
                &mut prompter,
            )
            .unwrap()
        };
        let outcome = signer.signature(b"data").await;
        assert!(
            matches!(
                outcome,
                Err(SignError::Failed(SecurityKeyFailure::TimedOut))
            ),
            "{outcome:?}"
        );
        assert!(given_up.load(std::sync::atomic::Ordering::SeqCst));
        // The next login gets its turn.
        assert!(turns().try_lock_owned().is_ok());
        let mut waits = Vec::new();
        while let Ok(event) = told.try_recv() {
            if let SessionEvent::Waiting(what) = event {
                waits.push(what);
            }
        }
        assert_eq!(
            waits,
            [
                Some("touch your security key (id_ed25519_sk) for the jump host bastion".into()),
                None
            ]
        );
    }
}
