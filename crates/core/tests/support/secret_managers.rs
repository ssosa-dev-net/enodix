//! Stand-ins for the secret managers' command line clients (#177), in a
//! folder of the test's own that is the only place they are looked for: a
//! test can never reach the real ones, which may be signed in on this
//! computer.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use enodix_core::credentials::{SecretLookups, SecretManager, SecretPrograms, SecretReference};
use serde_json::{json, Value};
use tempfile::TempDir;

/// The clients in a folder of their own, and what each is to do.
pub struct SecretManagers {
    folder: TempDir,
}

impl SecretManagers {
    /// All four, as copies of the stand-in `program`
    /// (`secret_manager_command.rs`), with nothing to give yet.
    pub fn new(program: &str) -> Self {
        let managers = Self {
            folder: TempDir::new().unwrap(),
        };
        for manager in SecretManager::ALL {
            fs::copy(program, managers.program(manager)).unwrap();
        }
        managers
    }

    pub fn folder(&self) -> &Path {
        self.folder.path()
    }

    /// The full path of a manager's client.
    pub fn program(&self, manager: SecretManager) -> PathBuf {
        self.folder().join(format!(
            "{}{}",
            manager.program(),
            std::env::consts::EXE_SUFFIX
        ))
    }

    /// The clients of this folder and no others.
    pub fn programs(&self) -> SecretPrograms {
        SecretPrograms::in_path(self.folder())
    }

    pub fn lookups(&self) -> SecretLookups {
        SecretLookups::new(self.programs())
    }

    /// What `manager`'s client does from now on: see
    /// `secret_manager_command.rs`.
    pub fn script(&self, manager: SecretManager, script: Value) {
        let file = self.folder().join(format!("{}.json", manager.program()));
        let written = file.with_extension("new");
        fs::write(&written, script.to_string()).unwrap();
        fs::rename(written, file).unwrap();
    }

    /// `manager` gives `stdout` whatever it is asked.
    pub fn gives(&self, manager: SecretManager, stdout: &str) {
        self.script(manager, json!({ "stdout": stdout }));
    }

    /// `manager` fails with `stderr`.
    pub fn fails(&self, manager: SecretManager, stderr: &str) {
        self.script(manager, json!({ "stderr": stderr, "code": 1 }));
    }

    /// Lets the runs that wait for the file `name` go on.
    pub fn go(&self, name: &str) {
        fs::write(self.folder().join(name), "").unwrap();
    }

    /// Every run of `manager`'s client so far.
    pub fn calls(&self, manager: SecretManager) -> Vec<Value> {
        fs::read_to_string(self.folder().join(format!("{}.calls", manager.program())))
            .unwrap_or_default()
            .split_inclusive('\n')
            // One being written can be read before all of it is there.
            .filter(|line| line.ends_with('\n'))
            .map(|line| serde_json::from_str(line).unwrap())
            .collect()
    }

    /// The arguments of every run of `manager`'s client so far.
    pub fn arguments(&self, manager: SecretManager) -> Vec<Vec<String>> {
        self.calls(manager)
            .iter()
            .map(|call| serde_json::from_value(call["args"].clone()).unwrap())
            .collect()
    }

    /// Waits until `manager`'s client was run `count` times.
    pub async fn called(&self, manager: SecretManager, count: usize) {
        let until = Instant::now() + Duration::from_secs(20);
        while self.calls(manager).len() < count {
            assert!(
                Instant::now() < until,
                "{manager} was not asked {count} times"
            );
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    }
}

/// `op://lab/core/password`.
pub fn one_password(reference: &str) -> SecretReference {
    SecretReference::OnePassword {
        reference: reference.into(),
        account: None,
    }
}
