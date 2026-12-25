//! The policy (#176) of a test's process: `mod policy_here;` with a `#[path]`,
//! as only a few test files have one.

use std::path::PathBuf;
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use enodix_core::policy::{self, Policy, Reading};

/// The policy of this process while it lives; one test at a time.
pub struct InForce {
    _turn: MutexGuard<'static, ()>,
}

pub fn policy(text: &str) -> InForce {
    static TURN: Mutex<()> = Mutex::new(());
    let turn = TURN.lock().unwrap_or_else(PoisonError::into_inner);
    let in_force = InForce { _turn: turn };
    in_force.becomes(text);
    in_force
}

impl InForce {
    pub fn becomes(&self, text: &str) {
        let policy = if text.is_empty() {
            Policy::default()
        } else {
            Policy::for_tests(text)
        };
        assert!(policy.is_fully_applied());
        policy::replace_for_tests(Some(policy));
    }

    /// There is a policy, which nobody could read so far.
    #[allow(dead_code)]
    pub fn cannot_be_read(&self) {
        let watcher = policy::Watcher::reading_with(
            PathBuf::from("the policy"),
            policy::Timing {
                first_tries: Duration::ZERO,
                ..policy::Timing::default()
            },
            || Reading::KeptAway {
                reason: "in use".into(),
                exists: true,
            },
        );
        policy::replace_for_tests(Some((*watcher.in_force()).clone()));
    }
}

impl Drop for InForce {
    fn drop(&mut self) {
        policy::replace_for_tests(None);
    }
}
