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
//! KWallet), through the keyring project's Secret Service store
//! (`zbus-secret-service-keyring-store`: pure Rust over D-Bus, nothing of
//! the desktop needed to build it). An item has the same name as the
//! Windows credential, kept in its `username` attribute, and the part
//! before the first `:` (`<prefix>` or `<prefix>.secret`) in its `service`
//! attribute, which is what a listing searches on; its secret is the same
//! JSON. Items go to the default collection (the login keyring). A session
//! with no Secret Service (headless, WSL), or one without a default
//! collection, has no keychain: [`KeychainStore::unavailable`] says why,
//! and the app keeps credentials only in the vault.
//!
//! Other systems have no keychain support yet: every call fails with a
//! [`StoreError`].
//!
//! Credential Manager loses changes and hands back old values when
//! several processes call it at the same moment, even for entries no
//! other process names (#138): every call here takes turns with every
//! other process of this program through one named mutex, and a write or
//! delete is read back in its turn (a program that does not take turns can
//! still undo it, now or a moment later).

use super::{
    CredentialProfile, CredentialStore, ScopedProfile, ScopedSecret, SecretValue, StoreContents,
    StoreError,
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
    /// looked for once per process (waiting a few seconds at most for it to
    /// answer), and the answer kept.
    pub fn unavailable() -> Option<String> {
        os::unavailable()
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
    pub fn remove_all(&self) -> Result<RemovedEntries, StoreError> {
        let mut removed = RemovedEntries::default();
        for target in os::targets(&format!("{}:*", self.prefix))? {
            if os::delete(&target)? {
                removed.profiles += 1;
            }
        }
        for target in os::targets(&format!("{}.secret:*", self.prefix))? {
            if os::delete(&target)? {
                removed.secrets += 1;
            }
        }
        Ok(removed)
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
        let mut copied = CopiedEntries::default();
        for pair in self.pairs_with(former)? {
            let Some(blob) = os::read(&pair.former)? else {
                continue;
            };
            let Some(username) = (pair.kind.username)(&blob) else {
                copied.unreadable.push(pair.former);
                continue;
            };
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
        let mut removed = 0;
        for pair in self.pairs_with(former)? {
            let (Some(blob), Some(here)) = (os::read(&pair.former)?, os::read(&pair.current)?)
            else {
                continue;
            };
            if *here == *blob && os::delete(&pair.former)? {
                removed += 1;
            }
        }
        Ok(removed)
    }

    /// Removes each entry here that is a copy of the entry of `former` of
    /// the same name (the same secret): undoes
    /// [`copy_entries_from`](Self::copy_entries_from) for a move that is
    /// given up. `former` is not changed; an entry here that differs stays.
    pub fn remove_copies_of(&self, former: &KeychainStore) -> Result<usize, StoreError> {
        let mut removed = 0;
        for pair in self.pairs_with(former)? {
            let (Some(blob), Some(here)) = (os::read(&pair.former)?, os::read(&pair.current)?)
            else {
                continue;
            };
            if *here == *blob && os::delete(&pair.current)? {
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
                        former: target.clone(),
                        kind,
                    });
                }
            }
        }
        Ok(pairs)
    }
}

/// One entry under a former prefix and its name under this one.
struct Pair {
    former: String,
    current: String,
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
    /// The user name an entry of this kind is written with, from its
    /// secret; `None` when it is not one.
    username: fn(&[u8]) -> Option<String>,
}

const PROFILE: EntryKind = EntryKind {
    comment: "Credential profile (written by the app; edit it there)",
    noun: "the profile",
    username: |blob| {
        serde_json::from_slice::<Entry>(blob)
            .ok()
            .map(|entry| entry.profile.username)
    },
};
const SECRET: EntryKind = EntryKind {
    comment: "Named secret (written by the app; edit it there)",
    noun: "the secret",
    username: |blob| {
        serde_json::from_slice::<SecretEntry>(blob)
            .ok()
            .map(|entry| entry.name)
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
        os::write(
            &self.target(scope, &profile.name),
            &profile.username,
            &PROFILE,
            &blob,
        )
    }

    fn delete(&self, scope: &str, name: &str) -> Result<bool, StoreError> {
        os::delete(&self.target(scope, name))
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
        os::write(&self.secret_target(scope, name), name, &SECRET, &blob)
    }

    fn delete_secret(&self, scope: &str, name: &str) -> Result<bool, StoreError> {
        os::delete(&self.secret_target(scope, name))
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

    /// [`remove_all`](Self::remove_all), readable entries or not, then
    /// counted again: nothing may be left.
    fn remove_everything(&self) -> Result<(), StoreError> {
        self.remove_all()?;
        let left = self.count_all()?;
        if left.profiles + left.secrets > 0 {
            return Err(StoreError(format!(
                "{} are still there after being removed",
                super::counted(left.profiles, left.secrets)
            )));
        }
        Ok(())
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

    use super::{Blob, EntryKind, StoreError};

    pub fn unavailable() -> Option<String> {
        None
    }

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
    pub fn delete(target: &str) -> Result<bool, StoreError> {
        let target = wide(target);
        let _turn = Turn::take()?;
        // SAFETY: the target is NUL-terminated.
        let deleted = unsafe { CredDeleteW(target.as_ptr(), CRED_TYPE_GENERIC, 0) };
        if deleted == 0 {
            return match failure("delete") {
                Some(error) => Err(error),
                None => Ok(false),
            };
        }
        match read_held(&target)? {
            None => Ok(true),
            Some(_) => Err(not_kept("it is still there")),
        }
    }
}

#[cfg(target_os = "linux")]
mod os {
    //! The Secret Service (GNOME Keyring, KWallet) over D-Bus, through the
    //! keyring project's store for it. An entry's name is its `username`
    //! attribute; what comes before the first `:` is its `service`
    //! attribute, which listings search on (the Secret Service matches
    //! attributes exactly: it has no patterns).

    use std::collections::HashMap;
    use std::sync::mpsc;
    use std::sync::{Arc, OnceLock};
    use std::time::Duration;

    use keyring_core::api::CredentialStoreApi;
    use keyring_core::{Entry, Error};
    use zbus_secret_service_keyring_store::Store;

    use super::{Blob, EntryKind, StoreError};

    /// How long the Secret Service has to answer the first time it is
    /// looked for: a bus that starts a service that hangs must not hold the
    /// app's start for long.
    const ANSWER_WAIT: Duration = Duration::from_secs(5);

    /// The connection to the Secret Service, made once per process, or why
    /// there is none.
    fn store() -> &'static Result<Arc<Store>, String> {
        static STORE: OnceLock<Result<Arc<Store>, String>> = OnceLock::new();
        STORE.get_or_init(|| {
            // On a thread of its own, so that it can be waited for at most
            // `ANSWER_WAIT`.
            let (sender, answer) = mpsc::channel();
            std::thread::spawn(move || {
                let _ = sender.send(connect());
            });
            answer.recv_timeout(ANSWER_WAIT).unwrap_or_else(|_| {
                Err(format!(
                    "the Secret Service did not answer within {} s",
                    ANSWER_WAIT.as_secs()
                ))
            })
        })
    }

    /// Connects, and checks that there is a default collection to keep
    /// entries in: without one (WSL, a bare session) the first write would
    /// ask to create a keyring, with nobody there to answer.
    fn connect() -> Result<Arc<Store>, String> {
        use secret_service::blocking::SecretService;
        use secret_service::EncryptionType;
        let absent = |error: &dyn std::fmt::Display| {
            format!("no Secret Service (GNOME Keyring, KWallet) answers in this session ({error})")
        };
        let service = SecretService::connect(EncryptionType::Dh).map_err(|e| absent(&e))?;
        if let Err(error) = service.get_default_collection() {
            return Err(format!(
                "the Secret Service has no default keyring to keep them in ({error})"
            ));
        }
        drop(service);
        Store::new().map_err(|e| absent(&e))
    }

    pub fn unavailable() -> Option<String> {
        store().as_ref().err().cloned()
    }

    fn connected() -> Result<&'static Arc<Store>, StoreError> {
        store()
            .as_ref()
            .map_err(|reason| StoreError(format!("no keychain: {reason}")))
    }

    fn failure(action: &str, error: Error) -> StoreError {
        StoreError(format!("cannot {action} the Secret Service item: {error}"))
    }

    /// The `service` attribute of an entry or a filter: what comes before
    /// the first `:`.
    fn service_of(name: &str) -> &str {
        name.split_once(':').map_or(name, |(service, _)| service)
    }

    /// Every item whose name matches `filter` (`<service>:...*`), with its
    /// name: searched by its `service`, then kept if its name starts with
    /// the filter's text before the `*`.
    fn matching(filter: &str) -> Result<Vec<(String, Entry)>, StoreError> {
        let start = filter.strip_suffix('*').unwrap_or(filter);
        let spec = HashMap::from([("service", service_of(filter))]);
        let mut found = Vec::new();
        for entry in connected()?.search(&spec).map_err(|e| failure("list", e))? {
            let attributes = entry.get_attributes().map_err(|e| failure("list", e))?;
            if let Some(name) = attributes.get("username") {
                if name.starts_with(start) {
                    found.push((name.clone(), entry));
                }
            }
        }
        Ok(found)
    }

    pub fn list(filter: &str) -> Result<Vec<Blob>, StoreError> {
        matching(filter)?
            .into_iter()
            .map(|(_, entry)| {
                entry
                    .get_secret()
                    .map(Blob::new)
                    .map_err(|e| failure("read", e))
            })
            .collect()
    }

    pub fn targets(filter: &str) -> Result<Vec<String>, StoreError> {
        Ok(matching(filter)?
            .into_iter()
            .map(|(name, _)| name)
            .collect())
    }

    fn entry(target: &str, label: Option<&str>) -> Result<Entry, StoreError> {
        let modifiers = label.map(|label| HashMap::from([("label", label)]));
        connected()?
            .build(service_of(target), target, modifiers.as_ref())
            .map_err(|e| failure("name", e))
    }

    pub fn read(target: &str) -> Result<Option<Blob>, StoreError> {
        match entry(target, None)?.get_secret() {
            Ok(secret) => Ok(Some(Blob::new(secret))),
            Err(Error::NoEntry) => Ok(None),
            Err(error) => Err(failure("read", error)),
        }
    }

    /// Writes the item (replacing the one of the same name), then reads it
    /// back: a change not kept is an error, never a save reported done.
    pub fn write(
        target: &str,
        _username: &str,
        kind: &EntryKind,
        secret: &[u8],
    ) -> Result<(), StoreError> {
        let label = format!("{target}: {}", kind.comment);
        entry(target, Some(&label))?
            .set_secret(secret)
            .map_err(|e| failure("write", e))?;
        match read(target)? {
            Some(kept) if *kept == *secret => Ok(()),
            _ => Err(StoreError(format!(
                "the Secret Service did not keep the change, so {} was not saved: try again",
                kind.noun
            ))),
        }
    }

    /// Deletes the item, then looks for it: one still there is an error.
    pub fn delete(target: &str) -> Result<bool, StoreError> {
        match entry(target, None)?.delete_credential() {
            Ok(()) => {}
            Err(Error::NoEntry) => return Ok(false),
            Err(error) => return Err(failure("delete", error)),
        }
        match read(target)? {
            None => Ok(true),
            Some(_) => Err(StoreError(
                "the Secret Service did not keep the change: the item is still there".into(),
            )),
        }
    }
}

#[cfg(not(any(windows, target_os = "linux")))]
mod os {
    use super::{Blob, EntryKind, StoreError};

    pub fn unavailable() -> Option<String> {
        Some("this system's keychain is not supported yet".into())
    }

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

    pub fn delete(_target: &str) -> Result<bool, StoreError> {
        Err(unsupported())
    }
}
