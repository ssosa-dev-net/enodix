//! Private-key passphrases that are asked for (#121): the ones given while
//! this run of the app lasts, and the hook that saves one in a profile.
//!
//! A key file that is encrypted, with no passphrase stored, is not a failed
//! login: the session asks, hidden as it is typed. The user may let the app
//! remember the answer until it closes (kept here, in memory, by key file)
//! or save it in the profile (through the saver the shell installs, which
//! knows where the profile's secrets go). Nothing here ever logs or shows a
//! passphrase; copies are overwritten when they are dropped.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Mutex, PoisonError};

use russh::keys::load_secret_key;
use zeroize::Zeroize;

use super::{KeyOwner, SshAuth};

/// How many passphrases a login asks for before it gives up.
pub const PASSPHRASE_ATTEMPTS: u32 = 3;

/// What the user chose to do with the passphrase once it opened the key.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Keep {
    /// Use it for this login only.
    Once,
    /// Keep it in memory until the app closes.
    Session,
    /// Save it in the profile (and keep it until the app closes).
    Profile,
}

impl Keep {
    /// The answer the interface sends beside the passphrase.
    pub(crate) fn from_answer(answer: &str) -> Self {
        match answer.trim() {
            "profile" => Self::Profile,
            "session" => Self::Session,
            _ => Self::Once,
        }
    }
}

type Saver = Box<dyn Fn(&Path, &KeyOwner, &str) -> Result<(), String> + Send + Sync>;

static REMEMBERED: Mutex<Option<HashMap<PathBuf, String>>> = Mutex::new(None);
static SAVER: Mutex<Option<Saver>> = Mutex::new(None);
/// How many times the remembered passphrases were forgotten: a passphrase
/// asked for before a forget is not remembered after it (#355).
static FORGOTTEN: AtomicU64 = AtomicU64::new(0);
/// Nothing is remembered from a lock of the vault until it is unlocked
/// (#355) or started over (#615).
static HELD: AtomicBool = AtomicBool::new(false);

/// How many times the remembered passphrases were forgotten so far: read
/// before asking, give it to [`remember_as_of`].
pub(crate) fn generation() -> u64 {
    FORGOTTEN.load(Ordering::SeqCst)
}

/// Stops remembering passphrases until [`resume_remembering`] (#355: the
/// vault was locked); what is remembered already is forgotten by
/// [`forget_key_passphrases`].
pub fn hold_remembering() {
    HELD.store(true, Ordering::SeqCst);
}

/// Remembers passphrases again (the vault was unlocked, or started over).
pub fn resume_remembering() {
    HELD.store(false, Ordering::SeqCst);
}

/// The key file as the memory names it: the same file whichever way the
/// path was written.
fn named(key_file: &Path) -> PathBuf {
    std::fs::canonicalize(key_file).unwrap_or_else(|_| key_file.to_path_buf())
}

/// The passphrase given for `key_file` in this run of the app, if any.
pub(crate) fn remembered(key_file: &Path) -> Option<String> {
    REMEMBERED
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .as_ref()
        .and_then(|kept| kept.get(&named(key_file)).cloned())
}

/// Whether a passphrase was given for `key_file` in this run of the app
/// (copies nothing).
pub(crate) fn has_remembered(key_file: &Path) -> bool {
    REMEMBERED
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .as_ref()
        .is_some_and(|kept| kept.contains_key(&named(key_file)))
}

/// Keeps `passphrase` for `key_file` until the app closes, unless the passphrases were forgotten since `as_of`
/// ([`generation`], read before it was asked for) or remembering is held
/// (the vault is locked): whether it was kept (#355).
pub(crate) fn remember_as_of(key_file: &Path, passphrase: &str, as_of: u64) -> bool {
    let mut kept = REMEMBERED.lock().unwrap_or_else(PoisonError::into_inner);
    // Under the lock `forget_key_passphrases` counts under.
    if HELD.load(Ordering::SeqCst) || FORGOTTEN.load(Ordering::SeqCst) != as_of {
        return false;
    }
    if let Some(mut old) = kept
        .get_or_insert_with(HashMap::new)
        .insert(named(key_file), passphrase.to_owned())
    {
        old.zeroize();
    }
    true
}

/// Forgets the passphrase kept for `key_file`, if there is one (a remembered
/// passphrase that no longer opens the key).
pub(crate) fn forget(key_file: &Path) {
    let mut kept = REMEMBERED.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some(mut old) = kept.as_mut().and_then(|kept| kept.remove(&named(key_file))) {
        old.zeroize();
    }
}

/// Whether any passphrase given in this run of the app is kept (copies
/// nothing).
pub fn remembers_key_passphrases() -> bool {
    REMEMBERED
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .as_ref()
        .is_some_and(|kept| !kept.is_empty())
}

/// Forgets every passphrase given in this run of the app.
pub fn forget_key_passphrases() {
    let mut kept = REMEMBERED.lock().unwrap_or_else(PoisonError::into_inner);
    FORGOTTEN.fetch_add(1, Ordering::SeqCst);
    for (_, mut passphrase) in kept.take().into_iter().flatten() {
        passphrase.zeroize();
    }
}

/// Sets what saves a passphrase the user chose to save in the profile: it
/// gets the key file, the profile the key came from and the passphrase, and
/// says why it could not (never with the passphrase in the message). The
/// shell installs it once; a second call replaces the first.
pub fn on_save_key_passphrase(
    saver: impl Fn(&Path, &KeyOwner, &str) -> Result<(), String> + Send + Sync + 'static,
) {
    *SAVER.lock().unwrap_or_else(PoisonError::into_inner) = Some(Box::new(saver));
}

/// Saves `passphrase` through the installed saver into the profile `owner`
/// names; why not, if it could not.
pub(crate) fn save(
    key_file: &Path,
    owner: Option<&KeyOwner>,
    passphrase: &str,
) -> Result<(), String> {
    let Some(owner) = owner else {
        return Err("this login does not come from a credential profile".into());
    };
    match SAVER
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .as_ref()
    {
        Some(saver) => saver(key_file, owner, passphrase),
        None => Err("nothing here can save it".into()),
    }
}

/// Whether the key file is encrypted (it reads, but only with a passphrase).
fn encrypted(key_file: &Path) -> bool {
    matches!(
        load_secret_key(key_file, None),
        Err(russh::keys::Error::KeyIsEncrypted)
    )
}

/// Which passphrases a login can count on.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum Passphrases {
    /// The stored ones, and those given in this run of the app.
    #[default]
    GivenHere,
    /// The stored ones only: the login is another process's, which knows
    /// none that was typed here (a schedule's run, #532).
    StoredOnly,
}

/// The key file `auth` logs in with, if it is encrypted and `known` holds
/// no passphrase for it: a login that would have to ask.
pub(super) fn login_needing_passphrase(auth: &SshAuth, known: Passphrases) -> Option<PathBuf> {
    match auth {
        SshAuth::PrivateKey {
            key_file,
            passphrase,
            ..
        } if passphrase.as_deref().is_none_or(str::is_empty)
            && !(known == Passphrases::GivenHere && has_remembered(key_file))
            && encrypted(key_file) =>
        {
            Some(key_file.clone())
        }
        _ => None,
    }
}
