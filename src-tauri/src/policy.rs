//! The administrator's policy (#176) as the windows show it: what it says,
//! which controls it decides and what is wrong with it. The core reads it and
//! enforces it by itself; no command here changes anything.

use std::sync::Arc;

use enodix_core::credentials::VaultLocker;
use enodix_core::policy::{self, Held, PolicyReport};
use enodix_core::session::SharedJumps;
use enodix_core::workspace::Settings;
use serde::Serialize;
use tauri::{Emitter, State};

use super::{AppHandle, UserPreferences};

/// Sent to every window when the policy, or what is wrong with it, has
/// changed: they read `policy_get` again.
pub(super) const POLICY_CHANGED_EVENT: &str = "policy-changed";

/// The policy for a window.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct PolicyView {
    report: PolicyReport,
    /// The preferences it decides: shown locked, with its value.
    preferences: Vec<Held>,
    /// The settings of hosts and folders it decides, whatever a workspace
    /// says ([`policy_held_settings`] is about one host or folder).
    settings: Vec<Held>,
}

/// Tells the windows of every change of the policy, as long as the app
/// runs, `locker`, which drops the logins it takes out of use, and `jumps`,
/// which closes the shared connections it allows no more. Called on the
/// thread that reads it.
pub(super) fn tell_windows(app: AppHandle, locker: Arc<VaultLocker>, jumps: SharedJumps) {
    policy::on_change(move || {
        locker.follow_policy();
        jumps.follow_policy();
        let _ = app.emit(POLICY_CHANGED_EVENT, ());
    });
}

/// Async: the first question of all can wait for the first reading.
#[tauri::command]
pub(super) async fn policy_get(
    preferred: State<'_, UserPreferences>,
) -> Result<PolicyView, String> {
    let report = policy::report();
    let policy = policy::in_force();
    let preferences = preferred.lock().clone();
    Ok(PolicyView {
        report,
        preferences: policy.held_preferences(&preferences),
        settings: policy.held_settings(&Settings::default()),
    })
}

/// The settings of a host or folder that the policy decides, `settings`
/// being those that apply to it.
#[tauri::command]
pub(super) async fn policy_held_settings(settings: Settings) -> Vec<Held> {
    policy::in_force().held_settings(&settings)
}
