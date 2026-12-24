//! How each device took a stored password the last time it did (#488).
//!
//! SSH has two ways to send a password, and a device that offers both may
//! accept one alone (#123). Trying both costs two failed logins when the
//! password is wrong, so a login nobody sits at sends it one way: the way
//! the device took it before. The hosts something is remembered of also go
//! first in a job, as they are the likeliest to say whether the password
//! still holds.
//!
//! Kept in [`FILE_NAME`] in the per-user application data folder, never in a
//! workspace: an address, a port and a username, and which way. It decides
//! no trust and holds no secret, so a file that is damaged is started anew.

use std::collections::BTreeMap;
use std::fmt;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use serde::{Deserialize, Serialize};

/// The file's name inside the data folder.
pub const FILE_NAME: &str = "login-methods.json";

/// How many logins are kept: past it the file is started anew, which costs
/// each device no more than being asked both ways again.
const MOST_KEPT: usize = 20_000;

/// The way a device took a stored password.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) enum LoginMethod {
    /// The SSH password method.
    Password,
    /// The device's own question over SSH, answered with it.
    KeyboardInteractive,
    /// The questions of a telnet or serial console.
    Console,
}

type Kept = BTreeMap<String, LoginMethod>;

#[derive(Default)]
struct State {
    /// What is known, once it was read.
    known: Option<Kept>,
    /// What the file does not say yet (`None`: forgotten).
    unsaved: BTreeMap<String, Option<LoginMethod>>,
}

struct Inner {
    /// `None`: kept in memory only.
    file: Option<PathBuf>,
    state: Mutex<State>,
    /// One write at a time.
    writing: Mutex<()>,
}

/// The ways devices took a stored password, on this computer. Cloning gives
/// another handle to the same.
#[derive(Clone)]
pub struct LoginMethods(Arc<Inner>);

impl fmt::Debug for LoginMethods {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("LoginMethods")
    }
}

impl Default for LoginMethods {
    /// Nothing, kept in memory ([`Self::in_memory`]).
    fn default() -> Self {
        Self::in_memory()
    }
}

fn locked<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// What `file` holds: nothing if there is none, or if it is damaged.
fn read(file: &Path) -> io::Result<Kept> {
    match std::fs::read(file) {
        Ok(bytes) => Ok(serde_json::from_slice(&bytes).unwrap_or_default()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(Kept::new()),
        Err(error) => Err(error),
    }
}

impl LoginMethods {
    /// The ones kept in `data_folder` (the per-user application data
    /// folder). The file is created when the first one is kept.
    pub fn in_data_folder(data_folder: &Path) -> Self {
        Self::with(Some(data_folder.join(FILE_NAME)))
    }

    /// Kept only as long as this value (and its clones) lives.
    pub fn in_memory() -> Self {
        Self::with(None)
    }

    fn with(file: Option<PathBuf>) -> Self {
        Self(Arc::new(Inner {
            file,
            state: Mutex::default(),
            writing: Mutex::default(),
        }))
    }

    /// Runs `with` on what is known, read from the file the first time.
    fn known<T>(&self, with: impl FnOnce(&mut State) -> T) -> T {
        let mut state = locked(&self.0.state);
        if state.known.is_none() {
            let kept = self.0.file.as_deref().map(read);
            state.known = Some(kept.and_then(Result::ok).unwrap_or_default());
        }
        with(&mut state)
    }

    /// How the login `login` ([`key`]) was last accepted, if it was.
    pub(super) fn get(&self, login: &str) -> Option<LoginMethod> {
        self.known(|state| {
            state
                .known
                .as_ref()
                .and_then(|kept| kept.get(login))
                .copied()
        })
    }

    /// The login `login` was accepted going by `method`.
    pub(super) fn remember(&self, login: &str, method: LoginMethod) {
        self.set(login, Some(method));
    }

    /// The login `login` was refused: next time it is asked for both ways.
    pub(super) fn forget(&self, login: &str) {
        self.set(login, None);
    }

    fn set(&self, login: &str, method: Option<LoginMethod>) {
        let changed = self.known(|state| {
            let known = state.known.get_or_insert_default();
            if known.get(login).copied() == method {
                return false;
            }
            match method {
                Some(method) => known.insert(login.to_owned(), method),
                None => known.remove(login),
            };
            state.unsaved.insert(login.to_owned(), method);
            true
        });
        if !changed || self.0.file.is_none() {
            return;
        }
        // Not on the thread a login runs on; those that come meanwhile are
        // written together.
        let own = self.clone();
        match tokio::runtime::Handle::try_current() {
            Ok(runtime) => {
                runtime.spawn_blocking(move || own.save());
            }
            Err(_) => self.save(),
        }
    }

    /// Writes what the file does not say yet into it, beside what another
    /// program wrote there. A file that cannot be written is left: what it
    /// lacks costs a login more at most.
    fn save(&self) {
        let Some(file) = &self.0.file else {
            return;
        };
        let _one = locked(&self.0.writing);
        let unsaved = std::mem::take(&mut locked(&self.0.state).unsaved);
        if unsaved.is_empty() {
            return;
        }
        let Ok(mut kept) = read(file) else {
            return;
        };
        if kept.len() >= MOST_KEPT {
            kept.clear();
        }
        for (login, method) in unsaved {
            match method {
                Some(method) => kept.insert(login, method),
                None => kept.remove(&login),
            };
        }
        if let Ok(text) = serde_json::to_string_pretty(&kept) {
            let _ = crate::known_hosts::write_atomically(file, &text);
        }
    }
}

/// How the login of `username` at `host` and `port` is named, over SSH or
/// at a console (whose serial port has no port number).
pub(super) fn key(console: bool, host: &str, port: u16, username: &str) -> String {
    let way = if console { "console" } else { "ssh" };
    format!("{way} {}:{port} {username}", host.trim().to_lowercase())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_a_device_took_is_kept_for_the_next_program() {
        let folder = tempfile::tempdir().unwrap();
        let methods = LoginMethods::in_data_folder(folder.path());
        let r1 = key(false, "R1.example", 22, "admin");
        let r2 = key(true, "r2", 23, "admin");
        methods.remember(&r1, LoginMethod::KeyboardInteractive);
        methods.remember(&r2, LoginMethod::Console);

        let next = LoginMethods::in_data_folder(folder.path());
        assert_eq!(
            next.get(&key(false, "r1.example", 22, "admin")),
            Some(LoginMethod::KeyboardInteractive)
        );
        // Another port, another user or another way is another login.
        assert_eq!(next.get(&key(false, "r1.example", 2222, "admin")), None);
        assert_eq!(next.get(&key(false, "r1.example", 22, "backup")), None);
        assert_eq!(next.get(&key(false, "r2", 23, "admin")), None);

        next.forget(&r1);
        let last = LoginMethods::in_data_folder(folder.path());
        assert_eq!(last.get(&r1), None);
        assert_eq!(last.get(&r2), Some(LoginMethod::Console));
    }

    #[test]
    fn a_damaged_file_is_started_anew() {
        let folder = tempfile::tempdir().unwrap();
        std::fs::write(folder.path().join(FILE_NAME), "{not json").unwrap();
        let methods = LoginMethods::in_data_folder(folder.path());
        let r1 = key(false, "r1", 22, "admin");
        assert_eq!(methods.get(&r1), None);
        methods.remember(&r1, LoginMethod::Password);
        assert_eq!(
            LoginMethods::in_data_folder(folder.path()).get(&r1),
            Some(LoginMethod::Password)
        );
    }
}
