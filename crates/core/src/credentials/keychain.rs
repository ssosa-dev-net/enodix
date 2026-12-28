//! The operating system's keychain as a [`CredentialStore`].
//!
//! On Windows each profile is one generic credential in Credential Manager,
//! named `<prefix>:<scope>:<profile name in lower case>`, persisted for
//! this user on this machine (never roaming). Its secret is the whole
//! profile as JSON, with the scope again so that a listing keeps only the
//! scope's own entries. A named secret is one generic credential named
//! `<prefix>.secret:<scope>:<secret name in lower case>`: a profile's name
//! always has `:` right after the prefix, so the two never meet, whatever
//! the names. Its secret is the scope, the name as written and the value,
//! as JSON.
//!
//! On Linux each entry is one item of the Secret Service (GNOME Keyring,
//! KWallet), through the `secret-service` crate: the same name as the
//! Windows credential in its `username` attribute, the part before the
//! first `:` (`<prefix>` or `<prefix>.secret`) in its `service` attribute,
//! which listings search on, and `application` = this crate's name; its
//! secret is the same JSON. Items go to the default collection (the login
//! keyring). Nothing ever asks the desktop to unlock: a locked keyring
//! refuses the call, saying so. A session with no Secret Service
//! (headless, WSL), or one without a default collection, has no keychain:
//! [`KeychainStore::unavailable`] says why, and the app keeps credentials
//! only in the vault.
//!
//! Other systems have no keychain support yet: every call fails with a
//! [`StoreError`].
//!
//! Credential Manager loses changes and hands back old values when
//! several processes call it at the same moment, even for entries no
//! other process names (#138): every call here takes turns with every
//! other process of this program through one named mutex, and a write or
//! delete is read back in its turn (a program that does not take turns can
//! still undo it, now or a moment later, even one that only reads or lists,
//! #464: [`KeychainStore::remove_all`] looks again and removes again).

use std::collections::BTreeSet;
use std::time::Duration;

use super::{
    CredentialProfile, CredentialStore, OneChange, ScopedProfile, ScopedSecret, SecretValue,
    StoreContents, StoreError,
};

/// Profiles in the OS keychain, under names starting with a prefix.
#[derive(Debug, Clone)]
pub struct KeychainStore {
    prefix: String,
}

impl KeychainStore {
    /// A store whose entries are named `<prefix>:...`. The app uses its
    /// own identifier; tests use a throwaway prefix of their own.
    pub fn new(prefix: impl Into<String>) -> Self {
        Self {
            prefix: prefix.into(),
        }
    }

    /// Whether this system has a keychain this store can use (Windows'
    /// Credential Manager; on Linux a Secret Service answering in this
    /// session); elsewhere every call fails, and the app keeps credentials
    /// only in the vault
    /// ([`ActiveStore::without_keychain`](super::ActiveStore::without_keychain)).
    pub fn is_supported() -> bool {
        Self::unavailable().is_none()
    }

    /// Why this system has no keychain this store can use, in a sentence
    /// for the user; `None` when it has one. On Linux the Secret Service is
    /// looked for (waiting a few seconds at most for it to answer); a
    /// connection made is kept for the run, but a failure only for half a
    /// minute: the next call after that looks again, so that a keyring that
    /// starts after the app is used without a restart (#356).
    pub fn unavailable() -> Option<String> {
        os::unavailable()
    }

    /// Forgets why the last look found no keychain, so that the next call
    /// ([`unavailable`](Self::unavailable), or any store call) looks again
    /// at once: what the app does when the Logins view is opened
    /// (#356). Nothing on systems whose answer cannot change.
    pub fn look_again() {
        os::look_again();
    }

    /// Starts looking for the keychain ([`unavailable`](Self::unavailable))
    /// on a thread of its own, without waiting: the app calls it first
    /// thing, so that the answer is there, or nearly, when it is needed.
    pub fn look_for() {
        os::look_for();
    }

    fn target(&self, scope: &str, name: &str) -> String {
        format!("{}:{scope}:{}", self.prefix, name.to_lowercase())
    }

    /// The pattern of every entry of `scope`.
    fn filter(&self, scope: &str) -> String {
        format!("{}:{scope}:*", self.prefix)
    }

    fn secret_target(&self, scope: &str, name: &str) -> String {
        format!("{}.secret:{scope}:{}", self.prefix, name.to_lowercase())
    }

    fn secret_filter(&self, scope: &str) -> String {
        format!("{}.secret:{scope}:*", self.prefix)
    }

    /// Removes every entry under the prefix: the profiles and named secrets
    /// of every scope (every workspace), readable or not. Entries under any
    /// other name are not touched. What an uninstall that deletes the app's
    /// data runs (`enodix-cli clear-keychain`).
    ///
    /// Done only once a list shows nothing left. Credential Manager can
    /// undo a removal a moment after it was made
    /// ([`CredentialStore::settles_within`], #464): the list is taken after
    /// that moment, and what it still shows is removed again, for a few
    /// seconds; then it is an error that says how many stay.
    pub fn remove_all(&self) -> Result<RemovedEntries, StoreError> {
        Ok(self.remove(Taking::Everything)?)
    }

    /// [`remove_all`](Self::remove_all) for each of `stores` (the app's name
    /// and its former ones), also after one that could not be emptied: the
    /// error names each that was not, with what is left. Only a keychain
    /// that does not answer ends it early, naming those not looked at.
    pub fn remove_all_of(stores: &[KeychainStore]) -> Result<RemovedEntries, StoreError> {
        let mut removed = RemovedEntries::default();
        let mut failed = Vec::new();
        let mut stores = stores.iter();
        while let Some(store) = stores.next() {
            let refused = match store.remove(Taking::Everything) {
                Ok(of_store) => {
                    removed.profiles += of_store.profiles;
                    removed.secrets += of_store.secrets;
                    continue;
                }
                Err(refused) => refused,
            };
            let ends = matches!(refused, Refused::Keychain(_));
            let error = StoreError::from(refused);
            failed.push(format!("under {}: {error}", store.prefix));
            if ends {
                failed.extend(
                    stores
                        .by_ref()
                        .map(|store| format!("under {}: not looked at", store.prefix)),
                );
            }
        }
        if failed.is_empty() {
            Ok(removed)
        } else {
            Err(StoreError(failed.join("; ")))
        }
    }

    /// The removal of [`remove_all`](Self::remove_all).
    fn remove(&self, taking: Taking) -> Result<RemovedEntries, Refused> {
        let targets = |filter: String| os::targets(&filter).map_err(Refused::Keychain);
        let mut removal = super::Removal::from(self);
        let mut first: Option<BTreeSet<String>> = None;
        // By name: an entry removed twice is one entry.
        let (mut profiles, mut secrets) = (BTreeSet::new(), BTreeSet::new());
        let mut refused = None;
        loop {
            let left_profiles = targets(format!("{}:*", self.prefix))?;
            let left_secrets = targets(format!("{}.secret:*", self.prefix))?;
            let count = left_profiles.len() + left_secrets.len();
            if count == 0 {
                return Ok(RemovedEntries {
                    profiles: profiles.len(),
                    secrets: secrets.len(),
                });
            }
            let first = first.get_or_insert_with(|| {
                left_profiles.iter().chain(&left_secrets).cloned().collect()
            });
            let new = |targets: &[String]| targets.iter().filter(|t| !first.contains(*t)).count();
            let saved = (new(&left_profiles), new(&left_secrets));
            if taking == Taking::FirstListed && saved != (0, 0) {
                return Err(Refused::Entry(StoreError(format!(
                    "{} were saved meanwhile, and are kept",
                    super::counted(saved.0, saved.1)
                ))));
            }
            if !removal.again(count) {
                let still = super::still_there(left_profiles.len(), left_secrets.len());
                return Err(Refused::Entry(StoreError(match refused {
                    Some(why) => format!("{still} ({why})"),
                    None => still,
                })));
            }
            refused = None;
            for (targets, removed) in [(left_profiles, &mut profiles), (left_secrets, &mut secrets)]
            {
                for target in targets {
                    match os::delete(&target) {
                        Ok(true) => {
                            removed.insert(target);
                        }
                        Ok(false) => {}
                        // Read back right after, it was still there: the
                        // next list says whether it went after all.
                        Err(Refused::Entry(error)) => {
                            removed.insert(target);
                            refused = Some(error);
                        }
                        Err(ends) => return Err(ends),
                    }
                }
            }
            removal.settle();
        }
    }

    /// How many entries [`remove_all`](Self::remove_all) would remove now,
    /// removing nothing (`enodix-cli clear-keychain` without `--yes`).
    pub fn count_all(&self) -> Result<RemovedEntries, StoreError> {
        Ok(RemovedEntries {
            profiles: os::targets(&format!("{}:*", self.prefix))?.len(),
            secrets: os::targets(&format!("{}.secret:*", self.prefix))?.len(),
        })
    }

    /// The prefix the entries are named with.
    pub fn prefix(&self) -> &str {
        &self.prefix
    }

    /// Writes every entry of `former` (the same entries under another
    /// prefix: the app's former identifier, #185) under this store's
    /// prefix, as it is, each read back as it is written. `former` is not
    /// changed. An entry already here with the same secret is left as it
    /// is (a move cut short wrote it); one here with another secret is
    /// kept and the former one is not copied ([`CopiedEntries::kept`]); a
    /// former entry that cannot be read as the app's is not copied
    /// ([`CopiedEntries::unreadable`]).
    pub fn copy_entries_from(&self, former: &KeychainStore) -> Result<CopiedEntries, StoreError> {
        self.copy_pairs(self.pairs_with(former)?, None)
    }

    /// [`copy_entries_from`](Self::copy_entries_from) for the entries of
    /// `scopes` only (#519): the values of others are not read.
    pub fn copy_scopes_from(
        &self,
        other: &KeychainStore,
        scopes: &BTreeSet<String>,
    ) -> Result<CopiedEntries, StoreError> {
        let mut pairs = self.pairs_with(other)?;
        pairs.retain(|pair| {
            scopes.iter().any(|scope| {
                pair.rest
                    .strip_prefix(scope.as_str())
                    .is_some_and(|rest| rest.starts_with(':'))
            })
        });
        self.copy_pairs(pairs, Some(scopes))
    }

    /// Copies `pairs`, those whose entry says it is of one of `scopes` if
    /// given.
    fn copy_pairs(
        &self,
        pairs: Vec<Pair>,
        scopes: Option<&BTreeSet<String>>,
    ) -> Result<CopiedEntries, StoreError> {
        let mut copied = CopiedEntries::default();
        for pair in pairs {
            let Some(blob) = os::read(&pair.former)? else {
                continue;
            };
            let Some((scope, username)) = (pair.kind.names)(&blob) else {
                copied.unreadable.push(pair.former);
                continue;
            };
            // A path is a scope too, and holds a colon: the name alone does
            // not tell where the scope ends.
            if scopes.is_some_and(|scopes| !scopes.contains(&scope)) {
                continue;
            }
            match os::read(&pair.current)? {
                Some(here) if *here == *blob => copied.already += 1,
                Some(_) => copied.kept.push(pair.current),
                None => {
                    os::write(&pair.current, &username, pair.kind, &blob)?;
                    match os::read(&pair.current)? {
                        Some(here) if *here == *blob => copied.copied += 1,
                        _ => {
                            return Err(StoreError(format!(
                                "{} was not kept when it was copied",
                                pair.current
                            )))
                        }
                    }
                }
            }
        }
        Ok(copied)
    }

    /// Removes each entry of `former` whose copy here holds the same
    /// secret, read again just before: an entry with no copy here, or a
    /// copy that differs, stays. Returns how many were removed.
    pub fn remove_copied_from(&self, former: &KeychainStore) -> Result<usize, StoreError> {
        self.remove_equal(former, |pair| &pair.former)
    }

    /// Removes each entry here that is a copy of the entry of `former` of
    /// the same name (the same secret): undoes
    /// [`copy_entries_from`](Self::copy_entries_from) for a move that is
    /// given up. `former` is not changed; an entry here that differs stays.
    pub fn remove_copies_of(&self, former: &KeychainStore) -> Result<usize, StoreError> {
        self.remove_equal(former, |pair| &pair.current)
    }

    /// Removes `which` of each pair with `former` that holds the same secret
    /// under both names, read just before. Returns how many were removed.
    fn remove_equal(
        &self,
        former: &KeychainStore,
        which: fn(&Pair) -> &str,
    ) -> Result<usize, StoreError> {
        let mut removed = 0;
        for pair in self.pairs_with(former)? {
            let (Some(blob), Some(here)) = (os::read(&pair.former)?, os::read(&pair.current)?)
            else {
                continue;
            };
            if *here == *blob && os::delete(which(&pair))? {
                removed += 1;
            }
        }
        Ok(removed)
    }

    /// Every entry of `former`, named exactly with its prefix (the
    /// system's filter ignores case), with the name it has here.
    fn pairs_with(&self, former: &KeychainStore) -> Result<Vec<Pair>, StoreError> {
        let mut pairs = Vec::new();
        for (separator, kind) in [(":", &PROFILE), (".secret:", &SECRET)] {
            let start = format!("{}{separator}", former.prefix);
            for target in os::targets(&format!("{start}*"))? {
                if let Some(rest) = target.strip_prefix(&start) {
                    pairs.push(Pair {
                        current: format!("{}{separator}{rest}", self.prefix),
                        rest: rest.to_owned(),
                        former: target.clone(),
                        kind,
                    });
                }
            }
        }
        Ok(pairs)
    }
}

/// Which entries a removal takes.
#[derive(Clone, Copy, PartialEq)]
enum Taking {
    /// Every one, also one saved while it goes on.
    Everything,
    /// Those of the first list: one saved after it is kept, and an error.
    FirstListed,
}

/// Why an entry, or the entries under a prefix, were not removed.
enum Refused {
    /// Not this one: others may go.
    Entry(StoreError),
    /// The keychain does not answer, or no turn could be had: every call
    /// after it would wait as long for nothing.
    Keychain(StoreError),
}

impl From<Refused> for StoreError {
    fn from(refused: Refused) -> Self {
        match refused {
            Refused::Entry(error) | Refused::Keychain(error) => error,
        }
    }
}

/// One entry under a former prefix and its name under this one.
struct Pair {
    former: String,
    current: String,
    /// Both without their prefix: `<scope>:<name>`.
    rest: String,
    kind: &'static EntryKind,
}

/// What [`KeychainStore::copy_entries_from`] did.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CopiedEntries {
    /// Written here and read back.
    pub copied: usize,
    /// Here already, with the same secret.
    pub already: usize,
    /// Names here that hold another secret than the former entry: kept,
    /// the former entry left where it is.
    pub kept: Vec<String>,
    /// Former entries that are not the app's (cannot be read as a profile
    /// or a secret): left where they are.
    pub unreadable: Vec<String>,
}

/// How many entries [`KeychainStore::remove_all`] removed (or, from
/// [`KeychainStore::count_all`], would remove).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct RemovedEntries {
    /// Credential profiles.
    pub profiles: usize,
    /// Named secrets.
    pub secrets: usize,
}

/// What kind of entry is written: its comment in Credential Manager (in
/// the Secret Service, its label) and what an error calls it.
#[cfg_attr(not(any(windows, target_os = "linux")), allow(dead_code))]
struct EntryKind {
    comment: &'static str,
    noun: &'static str,
    /// The scope of an entry of this kind and the user name it is written
    /// with, from its secret; `None` when it is not one.
    names: fn(&[u8]) -> Option<(String, String)>,
}

const PROFILE: EntryKind = EntryKind {
    comment: "Credential profile (written by the app; edit it there)",
    noun: "the profile",
    names: |blob| {
        serde_json::from_slice::<Entry>(blob)
            .ok()
            .map(|entry| (entry.scope, entry.profile.username.clone()))
    },
};
const SECRET: EntryKind = EntryKind {
    comment: "Named secret (written by the app; edit it there)",
    noun: "the secret",
    names: |blob| {
        serde_json::from_slice::<SecretEntry>(blob)
            .ok()
            .map(|entry| (entry.scope, entry.name))
    },
};

/// What one keychain entry of a named secret holds.
#[derive(serde::Serialize, serde::Deserialize)]
struct SecretEntry {
    scope: String,
    name: String,
    value: SecretValue,
}

fn decode_secret(blob: &[u8], scope: &str) -> Option<SecretEntry> {
    let entry: SecretEntry = serde_json::from_slice(blob).ok()?;
    (entry.scope == scope).then_some(entry)
}

/// What one keychain entry holds.
#[derive(serde::Serialize, serde::Deserialize)]
struct Entry {
    scope: String,
    profile: CredentialProfile,
}

fn decode(blob: &[u8], scope: &str) -> Option<CredentialProfile> {
    let entry: Entry = serde_json::from_slice(blob).ok()?;
    (entry.scope == scope).then_some(entry.profile)
}

/// The scope an entry says it is of, a profile's or a secret's.
fn scope_in(blob: &[u8]) -> Option<String> {
    #[derive(serde::Deserialize)]
    struct Of {
        scope: String,
    }
    Some(serde_json::from_slice::<Of>(blob).ok()?.scope)
}

/// Refused where the entry at `target` is another scope's: Windows takes two
/// names that differ only in letter case for one.
fn of_this_scope(target: &str, scope: &str) -> Result<(), StoreError> {
    if !cfg!(windows) {
        return Ok(());
    }
    match os::read(target)?.and_then(|blob| scope_in(&blob)) {
        Some(other) if other != scope => Err(StoreError(format!(
            "the keychain has a login of this name of the workspace {other}, whose identifier differs from this one's ({scope}) only in letter case, so nothing was changed. Give this workspace an identifier of its own (id in _workspace.yaml)"
        ))),
        _ => Ok(()),
    }
}

/// A credential's secret as read or written here: JSON with passwords in
/// it, wiped when dropped.
type Blob = zeroize::Zeroizing<Vec<u8>>;

/// What [`Entry`] is written from, borrowed: no copy of the profile.
#[derive(serde::Serialize)]
struct EntryRef<'a> {
    scope: &'a str,
    profile: &'a CredentialProfile,
}

/// What [`SecretEntry`] is written from, borrowed.
#[derive(serde::Serialize)]
struct SecretEntryRef<'a> {
    scope: &'a str,
    name: &'a str,
    value: &'a SecretValue,
}

/// The most a Windows credential's secret holds
/// (`CRED_MAX_CREDENTIAL_BLOB_SIZE`, 5 × 512 bytes).
const MAX_SECRET_BYTES: usize = 2560;
/// The longest user name a Windows credential holds
/// (`CRED_MAX_USERNAME_LENGTH`, in UTF-16 units).
const MAX_USERNAME: usize = 513;

/// The entry's JSON, wiped when dropped.
fn encoded(value: &impl serde::Serialize) -> Result<zeroize::Zeroizing<Vec<u8>>, StoreError> {
    super::encoded_exactly(value).map_err(|error| StoreError(format!("cannot encode: {error}")))
}

fn encode(
    scope: &str,
    profile: &CredentialProfile,
) -> Result<zeroize::Zeroizing<Vec<u8>>, StoreError> {
    encoded(&EntryRef { scope, profile })
}

/// Refuses an entry too large for a Windows credential, naming it.
fn fits(what: &str, secret: usize, username: &str) -> Result<(), StoreError> {
    if secret > MAX_SECRET_BYTES {
        return Err(StoreError(format!(
            "{what} is too large for a Windows credential ({secret} bytes; at most {MAX_SECRET_BYTES}): shorten what it keeps, or delete it"
        )));
    }
    if username.encode_utf16().count() > MAX_USERNAME {
        return Err(StoreError(format!(
            "{what} has a user name too long for a Windows credential (at most {MAX_USERNAME} characters)"
        )));
    }
    Ok(())
}

impl CredentialStore for KeychainStore {
    fn list(&self, scope: &str) -> Result<Vec<CredentialProfile>, StoreError> {
        Ok(os::list(&self.filter(scope))?
            .iter()
            .filter_map(|blob| decode(blob, scope))
            .collect())
    }

    fn get(&self, scope: &str, name: &str) -> Result<Option<CredentialProfile>, StoreError> {
        Ok(os::read(&self.target(scope, name))?.and_then(|blob| decode(&blob, scope)))
    }

    fn put(&self, scope: &str, profile: &CredentialProfile) -> Result<(), StoreError> {
        let blob = encode(scope, profile)?;
        of_this_scope(&self.target(scope, &profile.name), scope)?;
        os::write(
            &self.target(scope, &profile.name),
            &profile.username,
            &PROFILE,
            &blob,
        )
    }

    fn delete(&self, scope: &str, name: &str) -> Result<bool, StoreError> {
        let target = self.target(scope, name);
        of_this_scope(&target, scope)?;
        Ok(os::delete(&target)?)
    }

    fn secret_names(&self, scope: &str) -> Result<Vec<String>, StoreError> {
        Ok(os::list(&self.secret_filter(scope))?
            .iter()
            .filter_map(|blob| decode_secret(blob, scope))
            .map(|entry| entry.name)
            .collect())
    }

    fn get_secret(&self, scope: &str, name: &str) -> Result<Option<SecretValue>, StoreError> {
        Ok(os::read(&self.secret_target(scope, name))?
            .and_then(|blob| decode_secret(&blob, scope))
            .map(|entry| entry.value))
    }

    fn put_secret(&self, scope: &str, name: &str, value: &SecretValue) -> Result<(), StoreError> {
        let blob = encoded(&SecretEntryRef { scope, name, value })?;
        of_this_scope(&self.secret_target(scope, name), scope)?;
        os::write(&self.secret_target(scope, name), name, &SECRET, &blob)
    }

    fn delete_secret(&self, scope: &str, name: &str) -> Result<bool, StoreError> {
        let target = self.secret_target(scope, name);
        of_this_scope(&target, scope)?;
        Ok(os::delete(&target)?)
    }

    /// Fails on an entry under the prefix that cannot be read, so that a
    /// move never leaves one behind unnoticed.
    fn contents(&self) -> Result<StoreContents, StoreError> {
        let profiles = os::list(&format!("{}:*", self.prefix))?
            .iter()
            .map(|blob| {
                serde_json::from_slice::<Entry>(blob).map(|entry| ScopedProfile {
                    scope: entry.scope,
                    profile: entry.profile,
                })
            })
            .collect::<Result<_, _>>()
            .map_err(|_| unreadable("profile"))?;
        let secrets = os::list(&format!("{}.secret:*", self.prefix))?
            .iter()
            .map(|blob| {
                serde_json::from_slice::<SecretEntry>(blob).map(|entry| ScopedSecret {
                    scope: entry.scope,
                    name: entry.name,
                    value: entry.value,
                })
            })
            .collect::<Result<_, _>>()
            .map_err(|_| unreadable("secret"))?;
        Ok(StoreContents { profiles, secrets })
    }

    /// Other copies of the app are kept out only by what goes round this
    /// store ([`ActiveStore`](super::ActiveStore)).
    fn as_one_change(&self, work: OneChange<'_>) -> Result<(), StoreError> {
        work(self)
    }

    /// Each entry as it would be written, against what a Windows
    /// credential holds. The Secret Service has no such bounds.
    fn check_fits(&self, contents: &StoreContents) -> Result<(), StoreError> {
        if !cfg!(windows) {
            return Ok(());
        }
        for entry in &contents.profiles {
            let blob = encode(&entry.scope, &entry.profile)?;
            let what = format!(
                "the profile \"{}\" (workspace {})",
                entry.profile.name, entry.scope
            );
            fits(&what, blob.len(), &entry.profile.username)?;
        }
        for entry in &contents.secrets {
            let blob = encoded(&SecretEntryRef {
                scope: &entry.scope,
                name: &entry.name,
                value: &entry.value,
            })?;
            let what = format!("the secret \"{}\" (workspace {})", entry.name, entry.scope);
            fits(&what, blob.len(), &entry.name)?;
        }
        Ok(())
    }

    /// As [`remove_all`](Self::remove_all), readable entries or not, but an
    /// entry saved while it goes on is kept, and an error.
    fn remove_everything(&self) -> Result<(), StoreError> {
        self.remove(Taking::FirstListed)?;
        Ok(())
    }

    fn settles_within(&self) -> Duration {
        os::SETTLES_WITHIN
    }
}

fn unreadable(what: &str) -> StoreError {
    StoreError(format!(
        "a {what} in the keychain cannot be read (written by something else?)"
    ))
}

#[cfg(windows)]
mod os {
    //! Windows Credential Manager through the `Cred*W` functions.
    //!
    //! Every call holds [`Turn`]: Credential Manager loses changes when two
    //! processes change it at once (#138), so every process of this
    //! program, whatever its prefix, takes turns with the others.

    use std::ptr;

    use windows_sys::Win32::Foundation::{
        CloseHandle, GetLastError, ERROR_NOT_FOUND, HANDLE, WAIT_ABANDONED, WAIT_OBJECT_0,
        WAIT_TIMEOUT,
    };
    use windows_sys::Win32::Security::Credentials::{
        CredDeleteW, CredEnumerateW, CredFree, CredReadW, CredWriteW, CREDENTIALW,
        CRED_MAX_CREDENTIAL_BLOB_SIZE, CRED_PERSIST_LOCAL_MACHINE, CRED_TYPE_GENERIC,
    };
    use windows_sys::Win32::System::Threading::{CreateMutexW, ReleaseMutex, WaitForSingleObject};

    use super::{Blob, EntryKind, Refused, StoreError};

    /// How long a change can take to show, or be undone, after the call that
    /// made it was over, when a program that does not hold [`Turn`] calls
    /// Credential Manager at the same moment, if only to list or read
    /// (#464). Every such change measured showed within 102 ms.
    pub const SETTLES_WITHIN: std::time::Duration = std::time::Duration::from_millis(250);

    pub fn unavailable() -> Option<String> {
        None
    }

    pub fn look_for() {}

    pub fn look_again() {}

    fn wide(text: &str) -> Vec<u16> {
        text.encode_utf16().chain(Some(0)).collect()
    }

    /// The mutex every process of this program holds around each call to
    /// Credential Manager, in this logon session's namespace. Not named
    /// after the prefix: two prefixes (the app and a test, two tests) lose
    /// each other's changes as much as two copies of the app do.
    const TURN: &str = r"Local\enodix-credential-manager";

    /// How long a call waits for its turn before it fails. A call takes
    /// milliseconds; this is a holder that hangs, not a queue.
    const TURN_WAIT_MS: u32 = 30_000;

    /// This process's turn at Credential Manager, until dropped.
    struct Turn(HANDLE);

    impl Turn {
        fn take() -> Result<Self, StoreError> {
            let name = wide(TURN);
            // SAFETY: a NUL-terminated name, default security, not owned
            // on creation; the handle is closed on drop or below.
            let mutex = unsafe { CreateMutexW(ptr::null(), 0, name.as_ptr()) };
            if mutex.is_null() {
                let error = std::io::Error::last_os_error();
                return Err(StoreError(format!(
                    "cannot take turns at the Windows credentials: {error}"
                )));
            }
            // SAFETY: a mutex handle of ours.
            match unsafe { WaitForSingleObject(mutex, TURN_WAIT_MS) } {
                // Abandoned: a process ended while it held its turn. Its
                // call either happened or did not; the turn is ours now.
                WAIT_OBJECT_0 | WAIT_ABANDONED => Ok(Self(mutex)),
                waited => {
                    let error = std::io::Error::last_os_error();
                    // SAFETY: ours, not held.
                    unsafe { CloseHandle(mutex) };
                    Err(StoreError(if waited == WAIT_TIMEOUT {
                        format!(
                            "the Windows credentials are held by another enodix program (the app, enodix-cli or a script) for more than {} s",
                            TURN_WAIT_MS / 1000
                        )
                    } else {
                        format!("cannot take turns at the Windows credentials: {error}")
                    }))
                }
            }
        }
    }

    impl Drop for Turn {
        fn drop(&mut self) {
            // SAFETY: held by this thread (taken in `take`, dropped in the
            // same function), then closed.
            unsafe {
                ReleaseMutex(self.0);
                CloseHandle(self.0);
            }
        }
    }

    /// The last Windows error, unless it is "not found".
    fn failure(action: &str) -> Option<StoreError> {
        // SAFETY: no preconditions.
        let code = unsafe { GetLastError() };
        (code != ERROR_NOT_FOUND).then(|| {
            let error = std::io::Error::from_raw_os_error(code as i32);
            StoreError(format!("cannot {action} the Windows credential: {error}"))
        })
    }

    /// The secret of a credential, copied out.
    ///
    /// # Safety
    /// `credential` must point to a credential Windows returned.
    unsafe fn blob(credential: *const CREDENTIALW) -> Blob {
        let credential = &*credential;
        if credential.CredentialBlob.is_null() {
            return Blob::default();
        }
        Blob::new(
            std::slice::from_raw_parts(
                credential.CredentialBlob,
                credential.CredentialBlobSize as usize,
            )
            .to_vec(),
        )
    }

    pub fn list(filter: &str) -> Result<Vec<Blob>, StoreError> {
        let _turn = Turn::take()?;
        let filter = wide(filter);
        let mut count = 0;
        let mut credentials: *mut *mut CREDENTIALW = ptr::null_mut();
        // SAFETY: the filter is NUL-terminated; Windows allocates the list,
        // freed below.
        let found = unsafe { CredEnumerateW(filter.as_ptr(), 0, &mut count, &mut credentials) };
        if found == 0 {
            return match failure("list") {
                Some(error) => Err(error),
                None => Ok(Vec::new()),
            };
        }
        // SAFETY: Windows returned `count` credential pointers.
        let blobs = unsafe {
            std::slice::from_raw_parts(credentials, count as usize)
                .iter()
                .map(|&credential| blob(credential))
                .collect()
        };
        // SAFETY: allocated by CredEnumerateW.
        unsafe { CredFree(credentials.cast()) };
        Ok(blobs)
    }

    /// The names of the generic credentials matching `filter`.
    pub fn targets(filter: &str) -> Result<Vec<String>, StoreError> {
        let _turn = Turn::take()?;
        let filter = wide(filter);
        let mut count = 0;
        let mut credentials: *mut *mut CREDENTIALW = ptr::null_mut();
        // SAFETY: as in `list`.
        let found = unsafe { CredEnumerateW(filter.as_ptr(), 0, &mut count, &mut credentials) };
        if found == 0 {
            return match failure("list") {
                Some(error) => Err(error),
                None => Ok(Vec::new()),
            };
        }
        // SAFETY: Windows returned `count` credential pointers, each with a
        // NUL-terminated name.
        let names = unsafe {
            std::slice::from_raw_parts(credentials, count as usize)
                .iter()
                .map(|&credential| &*credential)
                .filter(|credential| {
                    credential.Type == CRED_TYPE_GENERIC && !credential.TargetName.is_null()
                })
                .map(|credential| {
                    let name = credential.TargetName;
                    let length = (0..).take_while(|&i| *name.add(i) != 0).count();
                    String::from_utf16_lossy(std::slice::from_raw_parts(name, length))
                })
                .collect()
        };
        // SAFETY: allocated by CredEnumerateW.
        unsafe { CredFree(credentials.cast()) };
        Ok(names)
    }

    pub fn read(target: &str) -> Result<Option<Blob>, StoreError> {
        let _turn = Turn::take()?;
        read_held(&wide(target))
    }

    /// [`read`] with the turn held.
    fn read_held(target: &[u16]) -> Result<Option<Blob>, StoreError> {
        let mut credential: *mut CREDENTIALW = ptr::null_mut();
        // SAFETY: the target is NUL-terminated; Windows allocates the
        // credential, freed below.
        let found = unsafe { CredReadW(target.as_ptr(), CRED_TYPE_GENERIC, 0, &mut credential) };
        if found == 0 {
            return match failure("read") {
                Some(error) => Err(error),
                None => Ok(None),
            };
        }
        // SAFETY: Windows returned a credential.
        let secret = unsafe { blob(credential) };
        // SAFETY: allocated by CredReadW.
        unsafe { CredFree(credential.cast()) };
        Ok(Some(secret))
    }

    /// Writes the credential, then reads it back in the same turn: a
    /// change Credential Manager did not keep is an error, never a save
    /// reported done.
    pub fn write(
        target: &str,
        username: &str,
        kind: &EntryKind,
        secret: &[u8],
    ) -> Result<(), StoreError> {
        if secret.len() > CRED_MAX_CREDENTIAL_BLOB_SIZE as usize {
            return Err(StoreError(format!(
                "{} is too long for the Windows credential store (at most {CRED_MAX_CREDENTIAL_BLOB_SIZE} bytes)",
                kind.noun
            )));
        }
        let mut target = wide(target);
        let mut username = wide(username);
        let mut comment = wide(kind.comment);
        // The struct takes mutable pointers; Windows only reads them.
        let mut secret = Blob::new(secret.to_vec());
        let credential = CREDENTIALW {
            Type: CRED_TYPE_GENERIC,
            TargetName: target.as_mut_ptr(),
            Comment: comment.as_mut_ptr(),
            CredentialBlobSize: secret.len() as u32,
            CredentialBlob: secret.as_mut_ptr(),
            Persist: CRED_PERSIST_LOCAL_MACHINE,
            UserName: username.as_mut_ptr(),
            ..CREDENTIALW::default()
        };
        let _turn = Turn::take()?;
        // SAFETY: every pointer is valid for the call.
        let written = unsafe { CredWriteW(&credential, 0) };
        if written == 0 {
            // SAFETY: no preconditions.
            let code = unsafe { GetLastError() };
            let error = std::io::Error::from_raw_os_error(code as i32);
            return Err(StoreError(format!(
                "cannot write the Windows credential: {error}"
            )));
        }
        match read_held(&target)? {
            Some(kept) if *kept == *secret => Ok(()),
            _ => Err(not_kept(&format!("{} was not saved", kind.noun))),
        }
    }

    /// A change Credential Manager reported done but does not show.
    fn not_kept(what: &str) -> StoreError {
        StoreError(format!(
            "Windows did not keep the change, so {what} (another program was changing the Windows credentials at the same moment?): try again"
        ))
    }

    /// Deletes the credential, then looks for it in the same turn: one
    /// still there is an error.
    pub fn delete(target: &str) -> Result<bool, Refused> {
        let target = wide(target);
        let _turn = Turn::take().map_err(Refused::Keychain)?;
        // SAFETY: the target is NUL-terminated.
        let deleted = unsafe { CredDeleteW(target.as_ptr(), CRED_TYPE_GENERIC, 0) };
        if deleted == 0 {
            return match failure("delete") {
                Some(error) => Err(Refused::Entry(error)),
                None => Ok(false),
            };
        }
        match read_held(&target).map_err(Refused::Entry)? {
            None => Ok(true),
            Some(_) => Err(Refused::Entry(not_kept("it is still there"))),
        }
    }
}

#[cfg(target_os = "linux")]
mod os {
    //! The Secret Service (GNOME Keyring, KWallet) over D-Bus, through the
    //! `secret-service` crate (the library the keyring project's Secret
    //! Service store is built on), used directly so that nothing here ever
    //! asks the desktop to unlock anything and every call is bounded (#97
    //! review).
    //!
    //! An item has three attributes: `service` (the name up to the first
    //! `:`, which listings search on: the Secret Service matches attributes
    //! exactly, it has no patterns), `username` (the whole name) and
    //! [`APPLICATION_ATTRIBUTE`] = [`APPLICATION`], so that an item another
    //! program wrote with the same two is never taken for the app's. Items
    //! written before that attribute (none has it) are still read, and get
    //! it at their next write.
    //!
    //! Nothing prompts. A locked default collection (the login keyring
    //! locked) refuses every call with [`LOCKED`]; an item of the app's
    //! found in another, locked, collection is refused the same way rather
    //! than unlocked. The two calls the Secret Service may answer with a
    //! prompt (creating an item, deleting one: when the keyring was locked
    //! in between) are made here on the bus, not through the crate, which
    //! would show the prompt and wait for it for ever: a prompt is
    //! dismissed and the call refused. A call waits at most [`CALL_WAIT`]
    //! (each D-Bus call has a timeout of its own, so the thread that made it
    //! ends too).

    use std::collections::HashMap;
    use std::sync::mpsc;
    use std::sync::{Arc, Mutex, OnceLock, PoisonError};
    use std::time::{Duration, Instant};

    use secret_service::blocking::{Item, SecretService};
    use secret_service::EncryptionType;
    use zbus::{Connection, ObjectPath, OwnedObjectPath, OwnedVariant, Variant};
    use zruntime::block_on;

    use super::{Blob, EntryKind, Refused, StoreError};

    /// How long the Secret Service has to answer the first time it is
    /// looked for, and each D-Bus call after: a bus that starts a service
    /// that hangs must not hold anything for long.
    const ANSWER_WAIT: Duration = Duration::from_secs(5);

    /// How long one keychain call (a few D-Bus calls) is waited for.
    const CALL_WAIT: Duration = Duration::from_secs(15);

    /// The attribute naming the program that wrote an item, and its value.
    const APPLICATION_ATTRIBUTE: &str = "application";
    const APPLICATION: &str = env!("CARGO_PKG_NAME");

    /// Why a call is refused while the keyring is locked.
    const LOCKED: &str = "the keyring is locked: unlock it in your desktop (Seahorse, \"Passwords and Keys\", or log in again), then try again";

    /// The content type items are written with.
    const CONTENT_TYPE: &str = "text/plain";

    /// The Secret Service's bus name, and the interfaces called directly.
    const DESTINATION: &str = "org.freedesktop.secrets";
    const SERVICE_PATH: &str = "/org/freedesktop/secrets";
    const SERVICE: &str = "org.freedesktop.Secret.Service";
    const COLLECTION: &str = "org.freedesktop.Secret.Collection";
    const ITEM: &str = "org.freedesktop.Secret.Item";
    const PROMPT: &str = "org.freedesktop.Secret.Prompt";
    const SESSION: &str = "org.freedesktop.Secret.Session";

    /// The connection to the Secret Service and its bus.
    struct Connected {
        service: SecretService<'static>,
        bus: Connection,
        /// Who gave the service then: a name of the bus never used again.
        owner: String,
    }

    impl Connected {
        /// Whether that Secret Service is gone (ended, or another one
        /// started since), and this connection's session with it.
        fn is_gone(&self) -> bool {
            owner(&self.bus).ok().as_ref() != Some(&self.owner)
        }
    }

    /// Who gives the Secret Service on `bus` now.
    fn owner(bus: &Connection) -> Result<String, zbus::Error> {
        const BUS: &str = "org.freedesktop.DBus";
        block_on(bus.call_method(
            Some(BUS),
            "/org/freedesktop/DBus",
            Some(BUS),
            "GetNameOwner",
            &(DESTINATION,),
        ))?
        .body()
        .deserialize()
    }

    /// How long the reason a look found no Secret Service is kept before
    /// the next call that needs it looks again (#356): a keyring that
    /// starts after the app (a desktop still logging in, a slow D-Bus
    /// activation) is used from then on, without a restart.
    /// [`look_again`] drops the reason at once.
    const LOOK_AGAIN_AFTER: Duration = Duration::from_secs(30);

    /// The connection once made, or the last look's failure.
    #[derive(Default)]
    struct Probe {
        connected: Option<Arc<Mutex<Connected>>>,
        /// Why the last look found none, and when.
        failed: Option<(String, Instant)>,
        /// A look that did not answer in time, still waited for: its
        /// connection is taken when it comes.
        late: Option<mpsc::Receiver<Result<Connected, String>>>,
    }

    /// The probe, its lock held while a look is made: a second caller
    /// waits for that look's answer rather than making one of its own.
    fn probe() -> &'static Mutex<Probe> {
        static PROBE: OnceLock<Mutex<Probe>> = OnceLock::new();
        PROBE.get_or_init(Mutex::default)
    }

    /// The connection, or why there is none. Once made it is kept while its
    /// Secret Service runs ([`call_once`]); a failure is kept for
    /// [`LOOK_AGAIN_AFTER`] (or until [`look_again`]), then the Secret
    /// Service is looked for again.
    fn connection() -> Result<Arc<Mutex<Connected>>, String> {
        let mut probe = probe().lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(connected) = &probe.connected {
            return Ok(Arc::clone(connected));
        }
        // A look that answered after it was given up on.
        if let Some(late) = &probe.late {
            match late.try_recv() {
                Ok(Ok(connected)) => return Ok(probe.keep(connected)),
                Ok(Err(reason)) => {
                    probe.late = None;
                    probe.failed = Some((reason, Instant::now()));
                }
                Err(mpsc::TryRecvError::Disconnected) => probe.late = None,
                Err(mpsc::TryRecvError::Empty) => {}
            }
        }
        if let Some((reason, when)) = &probe.failed {
            if when.elapsed() < LOOK_AGAIN_AFTER || probe.late.is_some() {
                return Err(reason.clone());
            }
        }
        // On a thread of its own, waited for at most `ANSWER_WAIT` (and a
        // little): every call it makes has that timeout too, so it ends.
        let (sender, answer) = mpsc::channel();
        std::thread::spawn(move || {
            let _ = sender.send(connect());
        });
        match answer.recv_timeout(ANSWER_WAIT + Duration::from_secs(1)) {
            Ok(Ok(connected)) => Ok(probe.keep(connected)),
            Ok(Err(reason)) => {
                probe.failed = Some((reason.clone(), Instant::now()));
                Err(reason)
            }
            Err(_) => {
                let reason = format!(
                    "the Secret Service did not answer within {} s",
                    ANSWER_WAIT.as_secs()
                );
                probe.failed = Some((reason.clone(), Instant::now()));
                probe.late = Some(answer);
                Err(reason)
            }
        }
    }

    impl Probe {
        fn keep(&mut self, connected: Connected) -> Arc<Mutex<Connected>> {
            let connected = Arc::new(Mutex::new(connected));
            self.connected = Some(Arc::clone(&connected));
            self.failed = None;
            self.late = None;
            connected
        }

        /// Drops `gone`, unless another one was made since.
        fn drop_connection(&mut self, gone: &Arc<Mutex<Connected>>) {
            if self
                .connected
                .as_ref()
                .is_some_and(|kept| Arc::ptr_eq(kept, gone))
            {
                self.connected = None;
            }
        }
    }

    /// Forgets why the last look found no Secret Service, so that the next
    /// call looks again at once. A connection made is kept.
    pub fn look_again() {
        let mut probe = probe().lock().unwrap_or_else(PoisonError::into_inner);
        if probe.late.is_none() {
            probe.failed = None;
        }
    }

    /// Connects, and checks that there is a default collection to keep
    /// entries in: without one (WSL, a bare session) the first write would
    /// ask to create a keyring, with nobody there to answer.
    fn connect() -> Result<Connected, String> {
        let absent = |error: &dyn std::fmt::Display| {
            format!("no Secret Service (GNOME Keyring, KWallet) answers in this session ({error})")
        };
        let bus = block_on(
            zbus::connection::Builder::session()
                .method_timeout(ANSWER_WAIT)
                .build(),
        )
        .map_err(|e| absent(&e))?;
        let before = owner(&bus).ok();
        let service = SecretService::connect_with_existing(EncryptionType::Dh, bus.clone())
            .map_err(|e| absent(&e))?;
        if let Err(error) = service.get_default_collection() {
            return Err(format!(
                "the Secret Service has no default keyring to keep them in ({error})"
            ));
        }
        // Asked again: the session may be with the one that ended meanwhile.
        // (None before: the first call may have started it.)
        let owner = owner(&bus).map_err(|e| absent(&e))?;
        if before.is_some_and(|before| before != owner) {
            return Err(absent(&"it was just started again"));
        }
        Ok(Connected {
            service,
            bus,
            owner,
        })
    }

    /// Starts looking for the Secret Service, without waiting.
    pub fn look_for() {
        std::thread::spawn(|| {
            let _ = connection();
        });
    }

    /// A change is there at once.
    pub const SETTLES_WITHIN: std::time::Duration = std::time::Duration::ZERO;

    pub fn unavailable() -> Option<String> {
        connection().err()
    }

    /// A call that failed, and whether its Secret Service was gone.
    struct Failed {
        error: StoreError,
        gone: bool,
    }

    /// Runs `call`, which may change something and so is never run twice,
    /// with the connection ([`call_once`]): a new one if the Secret Service
    /// was gone before.
    fn call<T: Send + 'static>(
        call: impl FnOnce(&Connected) -> Result<T, StoreError> + Send + 'static,
    ) -> Result<T, StoreError> {
        read_call(|connected| {
            if connected.is_gone() {
                return Err(StoreError("the Secret Service has ended".into()));
            }
            Ok(())
        })?;
        call_once(call).map_err(|failed| failed.error)
    }

    /// Runs `call`, which only reads, with the connection ([`call_once`]);
    /// once more, with a new one, if the Secret Service was gone.
    fn read_call<T: Send + 'static>(
        call: impl FnOnce(&Connected) -> Result<T, StoreError> + Clone + Send + 'static,
    ) -> Result<T, StoreError> {
        match call_once(call.clone()) {
            Err(Failed { gone: true, .. }) => call_once(call),
            done => done,
        }
        .map_err(|failed| failed.error)
    }

    /// Runs `call` with the connection, on a thread of its own, waiting
    /// for it at most [`CALL_WAIT`]; refused at once while the default
    /// collection is locked. If it fails and the Secret Service is gone, the
    /// connection is dropped, for the next call to make another.
    fn call_once<T: Send + 'static>(
        call: impl FnOnce(&Connected) -> Result<T, StoreError> + Send + 'static,
    ) -> Result<T, Failed> {
        let failed = |error| Failed { error, gone: false };
        let connected =
            connection().map_err(|reason| failed(StoreError(format!("no keychain: {reason}"))))?;
        let (sender, answer) = mpsc::channel();
        std::thread::spawn(move || {
            let held = connected.lock().unwrap_or_else(PoisonError::into_inner);
            let done = unlocked(&held.service)
                .and_then(|()| call(&held))
                .map_err(|error| Failed {
                    error,
                    gone: held.is_gone(),
                });
            drop(held);
            if matches!(done, Err(Failed { gone: true, .. })) {
                probe()
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .drop_connection(&connected);
            }
            let _ = sender.send(done);
        });
        answer.recv_timeout(CALL_WAIT).unwrap_or_else(|_| {
            Err(failed(StoreError(format!(
                "the Secret Service did not answer within {} s; a change asked for may still be made: look again before trying again",
                CALL_WAIT.as_secs()
            ))))
        })
    }

    /// Refuses with [`LOCKED`] while the default collection is locked.
    fn unlocked(service: &SecretService<'_>) -> Result<(), StoreError> {
        let collection = service
            .get_default_collection()
            .map_err(|e| failure("reach", e))?;
        match collection.is_locked() {
            Ok(false) => Ok(()),
            Ok(true) => Err(StoreError(LOCKED.into())),
            Err(error) => Err(failure("reach", error)),
        }
    }

    fn failure(action: &str, error: impl std::fmt::Display) -> StoreError {
        StoreError(format!("cannot {action} the Secret Service item: {error}"))
    }

    /// Calls `method` of `interface` at `path` on the Secret Service.
    fn bus_call<B, R>(
        bus: &Connection,
        path: &str,
        interface: &str,
        method: &str,
        body: &B,
    ) -> Result<R, zbus::Error>
    where
        B: serde::Serialize + zbus::DynamicType,
        R: for<'d> zbus::wire::DynamicDeserialize<'d>,
    {
        block_on(bus.call_method(Some(DESTINATION), path, Some(interface), method, body))?
            .body()
            .deserialize::<R>()
    }

    /// A call answered with `prompt`: none ("/") is fine; a prompt (the
    /// keyring was locked in between) is dismissed, never shown, and the
    /// call refused as locked.
    fn no_prompt(bus: &Connection, prompt: &ObjectPath<'_>) -> Result<(), StoreError> {
        if prompt.as_str() == "/" {
            return Ok(());
        }
        let _ = bus_call::<_, ()>(bus, prompt.as_str(), PROMPT, "Dismiss", &());
        Err(StoreError(LOCKED.into()))
    }

    /// Creates an empty item with `attributes` in the default collection,
    /// on the bus (a prompt refused, [`no_prompt`]): the secret is set
    /// after, through the crate's encrypted session. The empty secret goes
    /// over a plain session of its own, closed after.
    fn create_empty<'a>(
        connected: &'a Connected,
        label: &str,
        attributes: HashMap<&str, &str>,
    ) -> Result<Item<'a>, StoreError> {
        let bus = &connected.bus;
        let collection = connected
            .service
            .get_default_collection()
            .map_err(|e| failure("write", e))?;
        let (_, session): (OwnedVariant, OwnedObjectPath) = bus_call(
            bus,
            SERVICE_PATH,
            SERVICE,
            "OpenSession",
            &("plain", Variant::from("")),
        )
        .map_err(|e| failure("write", e))?;
        let properties = HashMap::from([
            ("org.freedesktop.Secret.Item.Label", Variant::from(label)),
            (
                "org.freedesktop.Secret.Item.Attributes",
                Variant::from(attributes),
            ),
        ]);
        let secret = (&session, Vec::<u8>::new(), Vec::<u8>::new(), CONTENT_TYPE);
        let created: Result<(OwnedObjectPath, OwnedObjectPath), _> = bus_call(
            bus,
            collection.collection_path.as_str(),
            COLLECTION,
            "CreateItem",
            &(properties, secret, true),
        );
        let _ = bus_call::<_, ()>(bus, session.as_str(), SESSION, "Close", &());
        let (item, prompt) = created.map_err(|e| failure("write", e))?;
        no_prompt(bus, &prompt)?;
        connected
            .service
            .get_item_by_path(item)
            .map_err(|e| failure("write", e))
    }

    /// Deletes `item` on the bus (a prompt refused, [`no_prompt`]).
    fn delete_item(connected: &Connected, item: &Item<'_>) -> Result<(), StoreError> {
        let prompt: OwnedObjectPath =
            bus_call(&connected.bus, item.item_path.as_str(), ITEM, "Delete", &())
                .map_err(|e| failure("delete", e))?;
        no_prompt(&connected.bus, &prompt)
    }

    /// The `service` attribute of an entry or a filter: what comes before
    /// the first `:`.
    fn service_of(name: &str) -> &str {
        name.split_once(':').map_or(name, |(service, _)| service)
    }

    /// An item and its attributes.
    type Found<'a> = (HashMap<String, String>, Item<'a>);

    /// The items found with `attributes` that are the app's: written with
    /// [`APPLICATION`], or with no application at all (written before it
    /// was set), those with it first. One in a locked collection refuses
    /// the call.
    fn ours<'a>(
        service: &'a SecretService<'a>,
        attributes: HashMap<&str, &str>,
    ) -> Result<Vec<Found<'a>>, StoreError> {
        let found = service
            .search_items(attributes)
            .map_err(|e| failure("look for", e))?;
        let mut items = Vec::new();
        for item in found.unlocked.into_iter().chain(found.locked) {
            let written = item.get_attributes().map_err(|e| failure("read", e))?;
            let by = written.get(APPLICATION_ATTRIBUTE).map(String::as_str);
            if by.is_some_and(|by| by != APPLICATION) {
                continue;
            }
            if item.is_locked().map_err(|e| failure("read", e))? {
                return Err(StoreError(LOCKED.into()));
            }
            items.push((written, item));
        }
        items.sort_by_key(|(written, _)| !written.contains_key(APPLICATION_ATTRIBUTE));
        Ok(items)
    }

    /// Every item of the app's named `target`, the one written with
    /// [`APPLICATION`] first. More than one is left over from before the
    /// attribute (an older version wrote the legacy one after this one):
    /// the first is read, a write keeps only it, a delete removes them all.
    fn items<'a>(
        service: &'a SecretService<'a>,
        target: &str,
    ) -> Result<Vec<Found<'a>>, StoreError> {
        let attributes = HashMap::from([("service", service_of(target)), ("username", target)]);
        ours(service, attributes)
    }

    /// The name and secret of every item of the app's whose name matches
    /// `filter` (`<service>:...*`), each name once.
    fn matching(filter: &str, secrets: bool) -> Result<Vec<(String, Blob)>, StoreError> {
        let start = filter.strip_suffix('*').unwrap_or(filter).to_owned();
        let service_name = service_of(&start).to_owned();
        read_call(move |connected| {
            let attributes = HashMap::from([("service", service_name.as_str())]);
            let mut found = Vec::new();
            let mut seen = std::collections::HashSet::new();
            for (written, item) in ours(&connected.service, attributes)? {
                let Some(name) = written.get("username") else {
                    continue;
                };
                if !name.starts_with(&start) || !seen.insert(name.clone()) {
                    continue;
                }
                let secret = if secrets {
                    Blob::new(item.get_secret().map_err(|e| failure("read", e))?)
                } else {
                    Blob::default()
                };
                found.push((name.clone(), secret));
            }
            Ok(found)
        })
    }

    pub fn list(filter: &str) -> Result<Vec<Blob>, StoreError> {
        Ok(matching(filter, true)?
            .into_iter()
            .map(|(_, secret)| secret)
            .collect())
    }

    pub fn targets(filter: &str) -> Result<Vec<String>, StoreError> {
        Ok(matching(filter, false)?
            .into_iter()
            .map(|(name, _)| name)
            .collect())
    }

    fn read_with(service: &SecretService<'_>, target: &str) -> Result<Option<Blob>, StoreError> {
        match items(service, target)?.into_iter().next() {
            Some((_, item)) => Ok(Some(Blob::new(
                item.get_secret().map_err(|e| failure("read", e))?,
            ))),
            None => Ok(None),
        }
    }

    pub fn read(target: &str) -> Result<Option<Blob>, StoreError> {
        let target = target.to_owned();
        read_call(move |connected| read_with(&connected.service, &target))
    }

    /// Writes the item (the existing one, given the application attribute
    /// if it had none, any other of the same name deleted; else a new one
    /// in the default collection), then reads it back: a change not kept
    /// is an error, never a save reported done.
    pub fn write(
        target: &str,
        _username: &str,
        kind: &EntryKind,
        secret: &[u8],
    ) -> Result<(), StoreError> {
        let target = target.to_owned();
        let label = format!("{target}: {}", kind.comment);
        let noun = kind.noun;
        let secret = Blob::new(secret.to_vec());
        call(move |connected| {
            let service = &connected.service;
            let attributes = HashMap::from([
                ("service", service_of(&target)),
                ("username", target.as_str()),
                (APPLICATION_ATTRIBUTE, APPLICATION),
            ]);
            let mut found = items(service, &target)?.into_iter();
            match found.next() {
                Some((written, item)) => {
                    item.set_secret(&secret, CONTENT_TYPE)
                        .map_err(|e| failure("write", e))?;
                    if !written.contains_key(APPLICATION_ATTRIBUTE) {
                        item.set_attributes(attributes)
                            .map_err(|e| failure("write", e))?;
                    }
                    for (_, extra) in found {
                        delete_item(connected, &extra)?;
                    }
                }
                None => {
                    let item = create_empty(connected, &label, attributes)?;
                    if let Err(error) = item.set_secret(&secret, CONTENT_TYPE) {
                        let _ = delete_item(connected, &item);
                        return Err(failure("write", error));
                    }
                }
            }
            match read_with(service, &target)? {
                Some(kept) if *kept == *secret => Ok(()),
                _ => Err(StoreError(format!(
                    "the Secret Service did not keep the change, so {noun} was not saved: try again"
                ))),
            }
        })
    }

    /// Deletes every item of the app's named `target`, then looks for it:
    /// one still there is an error.
    pub fn delete(target: &str) -> Result<bool, Refused> {
        let target = target.to_owned();
        call(move |connected| {
            let found = items(&connected.service, &target)?;
            if found.is_empty() {
                return Ok(false);
            }
            for (_, item) in &found {
                delete_item(connected, item)?;
            }
            match read_with(&connected.service, &target)? {
                None => Ok(true),
                Some(_) => Err(StoreError(
                    "the Secret Service did not keep the change: the item is still there".into(),
                )),
            }
        })
        .map_err(Refused::Keychain)
    }
}

#[cfg(not(any(windows, target_os = "linux")))]
mod os {
    use super::{Blob, EntryKind, Refused, StoreError};

    /// A change is there at once.
    pub const SETTLES_WITHIN: std::time::Duration = std::time::Duration::ZERO;

    pub fn unavailable() -> Option<String> {
        Some("this system's keychain is not supported yet".into())
    }

    pub fn look_for() {}

    pub fn look_again() {}

    fn unsupported() -> StoreError {
        StoreError("this system's keychain is not supported yet".into())
    }

    pub fn list(_filter: &str) -> Result<Vec<Blob>, StoreError> {
        Err(unsupported())
    }

    pub fn targets(_filter: &str) -> Result<Vec<String>, StoreError> {
        Err(unsupported())
    }

    pub fn read(_target: &str) -> Result<Option<Blob>, StoreError> {
        Err(unsupported())
    }

    pub fn write(
        _target: &str,
        _username: &str,
        _kind: &EntryKind,
        _secret: &[u8],
    ) -> Result<(), StoreError> {
        Err(unsupported())
    }

    pub fn delete(_target: &str) -> Result<bool, Refused> {
        Err(Refused::Keychain(unsupported()))
    }
}
