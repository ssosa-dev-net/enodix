//! The team's secret managers (#177) for the interface: a thin adapter over
//! `enodix_core::credentials::SecretLookups`. Which client of each manager
//! runs, for the Preferences; and the lookups that run now, so that the
//! windows can say who is asked and stop one.

use enodix_core::credentials::{ManagerProgram, SecretLookups, SecretPrograms, WaitingLookup};
use enodix_core::preferences::Preferences;
use tauri::{Emitter, Manager, State};

use crate::{off_app, AppHandle};

/// Sent to every window with the lookups that run or wait (a list of
/// [`WaitingLookup`]) each time they change.
pub const SECRET_LOOKUPS_EVENT: &str = "secret-lookups-changed";

/// Who the app's logins ask, and where the clients are looked for before
/// the user's preferences are taken into account.
pub struct ManagerClients {
    lookups: SecretLookups,
    on_the_path: SecretPrograms,
}

impl ManagerClients {
    /// The lookups of the app, which tell its windows what runs.
    pub fn new(app: &AppHandle, on_the_path: SecretPrograms, preferences: &Preferences) -> Self {
        let clients = Self {
            lookups: SecretLookups::new(on_the_path.clone()),
            on_the_path,
        };
        clients.adopt(preferences);
        let told = app.clone();
        clients.lookups.on_change(move |waiting| {
            let _ = told.emit(SECRET_LOOKUPS_EVENT, waiting);
        });
        clients
    }

    pub fn lookups(&self) -> &SecretLookups {
        &self.lookups
    }

    /// Uses the programs `preferences` set from now on.
    pub fn adopt(&self, preferences: &Preferences) {
        let programs = self.on_the_path.clone();
        self.lookups
            .set_programs(programs.with_set(preferences.secret_programs()));
    }
}

/// The client of each manager, as it is now: its full path, or why there
/// is none.
#[tauri::command]
pub async fn secret_managers_list(app: AppHandle) -> Result<Vec<ManagerProgram>, String> {
    off_app(app, |app| {
        app.state::<ManagerClients>().lookups().programs()
    })
    .await
}

/// The lookups that run or wait for their turn, oldest first.
#[tauri::command]
pub fn secret_lookups_waiting(clients: State<'_, ManagerClients>) -> Vec<WaitingLookup> {
    clients.lookups().waiting()
}

/// Stops the lookup `id`: its client is ended, and the logins that wait
/// for it fail saying so. `false` if it was over already.
#[tauri::command]
pub fn secret_lookup_stop(clients: State<'_, ManagerClients>, id: u64) -> bool {
    clients.lookups().stop(id)
}
