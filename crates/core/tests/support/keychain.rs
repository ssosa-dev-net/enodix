//! The real keychain in tests: whether there is one to test against
//! ([`keychain_here`]; on Linux a Secret Service, #97), and in Windows'
//! Credential Manager (#138) the sweep of what test processes killed
//! part-way left behind.
//!
//! Every test that writes Credential Manager uses a random
//! `enodix-test-<hex>` prefix and removes everything under it when it
//! ends, a failed (panicking) test included. A test process that is killed
//! (a command that timed out, a stopped run) removes nothing, and its
//! entries stay: some hundreds of them made Credential Manager refuse every
//! write ("Not enough memory resources are available to process this
//! command", os error 8). [`sweep_leftovers`] removes them at the start of
//! the next run.
//!
//! The headless binary's tests use this file too (`#[path]`). A test binary
//! that opens the real keychain, itself or through the headless binary,
//! goes in the `secret-service` group of `.config/nextest.toml`: on Linux
//! they take turns, as gnome-keyring-daemon can abort when several
//! programs connect at once.
//!
//! Only names starting with [`TEST_PREFIX`] are looked at; nothing else in
//! the user's Credential Manager is read, changed or removed.
//!
//! On Linux there is no sweep: the Secret Service keeps no time an item
//! was written that the app's store reads. CI starts a keyring of its own
//! for each run; on a desktop, what a killed test left is under
//! `enodix-test-*` in the login keyring (Seahorse shows it).
#![cfg(any(windows, target_os = "linux"))]

#[cfg(windows)]
use std::collections::BTreeMap;
#[cfg(windows)]
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use enodix_core::credentials::KeychainStore;

/// Set (as in CI, which starts a Secret Service on Linux): a test that
/// needs the keychain fails without one instead of passing with a word.
pub const REQUIRE_VARIABLE: &str = "ENODIX_REQUIRE_KEYCHAIN";

/// Whether there is a keychain to test against. Without one (Linux with no
/// Secret Service in the session: headless, WSL) the test is skipped,
/// saying so, unless [`REQUIRE_VARIABLE`] is set: then it fails.
pub fn keychain_here() -> bool {
    match KeychainStore::unavailable() {
        None => true,
        Some(reason) => {
            assert!(
                std::env::var_os(REQUIRE_VARIABLE).is_none(),
                "{REQUIRE_VARIABLE} is set, and there is no keychain: {reason}"
            );
            eprintln!(
                "skipped: no keychain to test against ({reason}); start a Secret Service (docs/dev/linux.md) to run it"
            );
            false
        }
    }
}

/// What every test prefix starts with.
pub const TEST_PREFIX: &str = "enodix-test-";

/// How long ago a prefix's every entry must have been written for its
/// entries to be leftovers. No test runs this long, so no running test's
/// entries are taken.
#[cfg(windows)]
pub const LEFTOVER_AGE: Duration = Duration::from_secs(60 * 60);

/// [`sweep`] once per test process, before its first entry is written.
/// A failure is printed, not fatal: the test goes on and says what it
/// meets. Nothing on Linux (module documentation).
#[cfg(not(windows))]
pub fn sweep_leftovers() {}

/// [`sweep`] once per test process, before its first entry is written.
/// A failure is printed, not fatal: the test goes on and says what it
/// meets.
#[cfg(windows)]
pub fn sweep_leftovers() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| match sweep(LEFTOVER_AGE) {
        Ok(0) => {}
        Ok(removed) => {
            eprintln!("removed {removed} leftover enodix-test-* prefixes from Credential Manager")
        }
        Err(error) => eprintln!("could not sweep leftover enodix-test-* entries: {error}"),
    });
}

/// Removes the test prefixes whose every entry was last written more than
/// `age` ago: a prefix with one younger entry is a running test's, and is
/// kept whole. Each entry is deleted by its name as Windows gives it, in
/// turn with every other process, so that one the app's own removal cannot
/// take ([`UndeletableEntry`]) goes too; and only if every name under the
/// prefix starts with it exactly as written (Credential Manager's filter
/// ignores case). A prefix that cannot be removed does not keep the others
/// from it. Returns how many prefixes were removed, or the last error.
#[cfg(windows)]
pub fn sweep(age: Duration) -> Result<usize, String> {
    sweep_under(TEST_PREFIX, age)
}

/// [`sweep`] of the prefixes that start with `start`.
#[cfg(windows)]
pub fn sweep_under(start: &str, age: Duration) -> Result<usize, String> {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs();
    // Per prefix: whether every entry is old and named exactly so.
    let mut prefixes: BTreeMap<String, bool> = BTreeMap::new();
    for Found {
        target, written, ..
    } in entries(&format!("{start}*"))?
    {
        let Some(prefix) = prefix_of(&target) else {
            continue;
        };
        let old = now.saturating_sub(written) > age.as_secs();
        *prefixes.entry(prefix.to_owned()).or_insert(true) &= old;
    }
    let mut removed = 0;
    let mut failed = None;
    for (prefix, _) in prefixes.into_iter().filter(|(_, all_old)| *all_old) {
        match remove_prefix(&prefix) {
            Ok(true) => removed += 1,
            Ok(false) => {}
            // The others would wait as long for nothing.
            Err(error) if error == NO_TURN => return Err(error),
            Err(error) => failed = Some(format!("{prefix}: {error}")),
        }
    }
    failed.map_or(Ok(removed), Err)
}

/// Deletes every entry under `prefix`; `false`, and none, if the filter
/// also matches a name that does not start with it exactly as written.
#[cfg(windows)]
fn remove_prefix(prefix: &str) -> Result<bool, String> {
    // The filter ignores case: every name it matches must start with
    // the prefix exactly, or the prefix is left alone.
    let mut found = entries(&format!("{prefix}:*"))?;
    found.extend(entries(&format!("{prefix}.secret:*"))?);
    let exact = found.iter().all(|entry| {
        entry.target.starts_with(&format!("{prefix}:"))
            || entry.target.starts_with(&format!("{prefix}.secret:"))
    });
    if !exact {
        return Ok(false);
    }
    for entry in &found {
        delete_exactly(&entry.name)?;
    }
    Ok(true)
}

/// Deletes the generic credential of that NUL-terminated name, in turn; one
/// that is gone already is no error. Only under [`TEST_PREFIX`].
#[cfg(windows)]
fn delete_exactly(name: &[u16]) -> Result<(), String> {
    use windows_sys::Win32::Foundation::{GetLastError, ERROR_NOT_FOUND};
    use windows_sys::Win32::Security::Credentials::{CredDeleteW, CRED_TYPE_GENERIC};

    let start: Vec<u16> = TEST_PREFIX.encode_utf16().collect();
    assert!(name.starts_with(&start) && name.ends_with(&[0]));
    in_turn(|| {
        // SAFETY: a NUL-terminated name.
        if unsafe { CredDeleteW(name.as_ptr(), CRED_TYPE_GENERIC, 0) } != 0 {
            return Ok(());
        }
        // SAFETY: no preconditions.
        match unsafe { GetLastError() } {
            ERROR_NOT_FOUND => Ok(()),
            code => Err(std::io::Error::from_raw_os_error(code as i32).to_string()),
        }
    })?
}

/// The prefix a test entry's name was written under: what comes before the
/// first `:`, without a named secret's `.secret`. `None` for a name not
/// starting with [`TEST_PREFIX`] as written, or with no `:`.
#[cfg_attr(not(windows), allow(dead_code))]
pub fn prefix_of(target: &str) -> Option<&str> {
    if !target.starts_with(TEST_PREFIX) {
        return None;
    }
    let (prefix, _) = target.split_once(':')?;
    let prefix = prefix.strip_suffix(".secret").unwrap_or(prefix);
    (prefix.len() > TEST_PREFIX.len()).then_some(prefix)
}

/// An entry under a test prefix that a [`KeychainStore`] lists and cannot
/// remove: its name holds half a surrogate pair, which no Rust string can,
/// so a delete by the name listed finds nothing. Removed when dropped, and
/// by [`sweep`] when the test was killed.
#[cfg(windows)]
#[allow(dead_code)]
pub struct UndeletableEntry(Vec<u16>);

#[cfg(windows)]
#[allow(dead_code)]
impl UndeletableEntry {
    pub fn written(prefix: &str) -> Self {
        use windows_sys::Win32::Security::Credentials::{
            CredWriteW, CREDENTIALW, CRED_PERSIST_LOCAL_MACHINE, CRED_TYPE_GENERIC,
        };

        assert!(prefix.starts_with(TEST_PREFIX), "{prefix}");
        let mut target: Vec<u16> = format!("{prefix}:stays:").encode_utf16().collect();
        target.extend([0xD800, 0]);
        let mut username = [u16::from(b'x'), 0];
        let credential = CREDENTIALW {
            Type: CRED_TYPE_GENERIC,
            TargetName: target.as_mut_ptr(),
            Persist: CRED_PERSIST_LOCAL_MACHINE,
            UserName: username.as_mut_ptr(),
            ..CREDENTIALW::default()
        };
        in_turn(|| {
            // SAFETY: every pointer is valid for the call.
            let written = unsafe { CredWriteW(&credential, 0) };
            assert_ne!(written, 0, "{}", std::io::Error::last_os_error());
        })
        .unwrap();
        Self(target)
    }
}

#[cfg(windows)]
impl Drop for UndeletableEntry {
    fn drop(&mut self) {
        let _ = delete_exactly(&self.0);
    }
}

/// A generic credential of Credential Manager, without its secret.
#[cfg(windows)]
pub struct Found {
    /// Its name, as well as a Rust string can hold it.
    pub target: String,
    /// Its name as Windows gives it, NUL-terminated.
    name: Vec<u16>,
    /// When it was last written, in seconds since 1970.
    pub written: u64,
}

/// [`entries_out_of_turn`], in turn ([`in_turn`]).
#[cfg(windows)]
pub fn entries(filter: &str) -> Result<Vec<Found>, String> {
    in_turn(|| entries_out_of_turn(filter))?
}

/// What [`in_turn`] says when another process keeps its turn.
#[cfg(windows)]
const NO_TURN: &str = "no turn at Credential Manager in 30 s";

/// Makes `call` while holding the mutex the app holds around each call
/// (`TURN` in `credentials/keychain.rs`): even a list made while another
/// process saves or deletes can undo that change (#464), so tests that
/// call Credential Manager themselves take turns too.
#[cfg(windows)]
fn in_turn<T>(call: impl FnOnce() -> T) -> Result<T, String> {
    use windows_sys::Win32::Foundation::{CloseHandle, WAIT_ABANDONED, WAIT_OBJECT_0};
    use windows_sys::Win32::System::Threading::{CreateMutexW, ReleaseMutex, WaitForSingleObject};

    let name: Vec<u16> = r"Local\enodix-credential-manager"
        .encode_utf16()
        .chain(Some(0))
        .collect();
    // SAFETY: a NUL-terminated name, default security, not owned on
    // creation; released if taken, and closed, below.
    let mutex = unsafe { CreateMutexW(std::ptr::null(), 0, name.as_ptr()) };
    if mutex.is_null() {
        return Err(std::io::Error::last_os_error().to_string());
    }
    // SAFETY: a mutex handle of ours.
    let taken = matches!(
        unsafe { WaitForSingleObject(mutex, 30_000) },
        WAIT_OBJECT_0 | WAIT_ABANDONED
    );
    let made = if taken {
        Ok(call())
    } else {
        Err(NO_TURN.into())
    };
    // SAFETY: ours; released only when it was taken, by this thread.
    unsafe {
        if taken {
            ReleaseMutex(mutex);
        }
        CloseHandle(mutex);
    }
    made
}

/// The name and last-written time (seconds since 1970) of every generic
/// credential matching `filter`, which must start with [`TEST_PREFIX`].
/// Their secrets are not looked at. Holds no turn, as another program
/// would: [`entries`] is the one to use, but to play such a program.
#[cfg(windows)]
pub fn entries_out_of_turn(filter: &str) -> Result<Vec<Found>, String> {
    use windows_sys::Win32::Foundation::{GetLastError, ERROR_NOT_FOUND};
    use windows_sys::Win32::Security::Credentials::{
        CredEnumerateW, CredFree, CREDENTIALW, CRED_TYPE_GENERIC,
    };

    assert!(filter.starts_with(TEST_PREFIX), "{filter}");
    let wide: Vec<u16> = filter.encode_utf16().chain(Some(0)).collect();
    let mut count = 0;
    let mut credentials: *mut *mut CREDENTIALW = std::ptr::null_mut();
    // SAFETY: a NUL-terminated filter; Windows allocates the list, freed
    // below.
    if unsafe { CredEnumerateW(wide.as_ptr(), 0, &mut count, &mut credentials) } == 0 {
        // SAFETY: no preconditions.
        let code = unsafe { GetLastError() };
        return if code == ERROR_NOT_FOUND {
            Ok(Vec::new())
        } else {
            Err(std::io::Error::from_raw_os_error(code as i32).to_string())
        };
    }
    // SAFETY: Windows returned `count` credentials, each with a
    // NUL-terminated name.
    let found = unsafe {
        std::slice::from_raw_parts(credentials, count as usize)
            .iter()
            .map(|&credential| &*credential)
            .filter(|credential| {
                credential.Type == CRED_TYPE_GENERIC && !credential.TargetName.is_null()
            })
            .map(|credential| {
                let name = credential.TargetName;
                let length = (0..).take_while(|&i| *name.add(i) != 0).count();
                let name = std::slice::from_raw_parts(name, length + 1).to_vec();
                let target = String::from_utf16_lossy(&name[..length]);
                let time = credential.LastWritten;
                let ticks = (u64::from(time.dwHighDateTime) << 32) | u64::from(time.dwLowDateTime);
                // 100 ns ticks since 1601 to seconds since 1970.
                let written = (ticks / 10_000_000).saturating_sub(11_644_473_600);
                Found {
                    target,
                    name,
                    written,
                }
            })
            .collect()
    };
    // SAFETY: allocated by CredEnumerateW.
    unsafe { CredFree(credentials.cast()) };
    Ok(found)
}
