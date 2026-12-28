//! The user's preferences, and the commands that read and change them.

use std::path::Path;
use std::sync::{Mutex, MutexGuard, PoisonError};

use enodix_core::configs::OuterRepository;
use enodix_core::logging::{read_copy_settings, LogNameTemplate};
use enodix_core::preferences::{FontZoom, Preferences, Theme, RESERVED_KEYS};
use enodix_core::session::OwnShell;
use tauri::{Emitter, Manager, State};

use super::{
    delete_old_runs, edit_off_main, off_app, secret_managers, AppHandle, Configs, Shell, VaultLock,
};

/// The event that brings every window the preferences once changed.
const PREFERENCES_CHANGED_EVENT: &str = "preferences-changed";

/// The user's preferences, as loaded at launch or last saved. Whoever reads
/// them never waits for a change to be saved (#494).
pub(super) struct UserPreferences {
    now: Mutex<Preferences>,
    /// See [`Self::saving`].
    saving: Mutex<()>,
    /// Why the file could not be read at launch: these are the defaults
    /// then, and saving them would lose what it holds.
    unread: Option<String>,
}

impl UserPreferences {
    /// The preferences kept in `data_folder`.
    pub(super) fn read(data_folder: &Path) -> Self {
        let (preferences, unread) = match Preferences::try_load(data_folder) {
            Ok(preferences) => (preferences, None),
            Err(error) => (Preferences::load(data_folder), Some(error.to_string())),
        };
        Self {
            now: Mutex::new(preferences),
            saving: Mutex::new(()),
            unread,
        }
    }

    pub(super) fn lock(&self) -> MutexGuard<'_, Preferences> {
        self.now.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Held while a change is saved, from what it changes to what is kept.
    pub(super) fn saving(&self) -> MutexGuard<'_, ()> {
        self.saving.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// Changes the preferences as `change` does, off the window's thread and
/// after the change before it; what was saved. The interface sends one at a
/// time, so they are made in the order the user made them.
async fn change_preferences(
    app: AppHandle,
    change: impl FnOnce(&mut Preferences) -> Result<(), String> + Send + 'static,
) -> Result<Preferences, String> {
    edit_off_main(app, move |app| {
        let preferred = app.state::<UserPreferences>();
        let _saving = preferred.saving();
        if let Some(error) = &preferred.unread {
            return Err(format!(
                "nothing was changed: your preferences could not be read when the app \
                 started. Close the app and start it again ({error})"
            ));
        }
        let before = preferred.lock().clone();
        let mut next = before.clone();
        change(&mut next)?;
        adopt_preferences(app, &app.state::<Shell>(), &preferred, &before, next)
    })
    .await?
}

/// The window frame's theme for a preference (`None`: the system's).
pub(super) fn window_theme(theme: Theme) -> Option<tauri::Theme> {
    match theme {
        Theme::System => None,
        Theme::Light => Some(tauri::Theme::Light),
        Theme::Dark => Some(tauri::Theme::Dark),
    }
}

/// Makes `next` the preferences: saved (normalised) to the data folder, and
/// the window frame given its theme. Returns what was saved.
fn adopt_preferences(
    app: &AppHandle,
    shell: &Shell,
    preferred: &UserPreferences,
    before: &Preferences,
    next: Preferences,
) -> Result<Preferences, String> {
    if let Err(error) = LogNameTemplate::parse(&next.log_file_name) {
        return Err(format!("the log file name is not valid: {error}"));
    }
    let next = next.normalized();
    let copies = |of: &Preferences| {
        (
            of.log_folder.clone(),
            of.log_copy_folder.clone(),
            of.log_syslog.clone(),
        )
    };
    let copies_changed = copies(&next) != copies(before);
    let run_keep_changed = next.run_keep_days != before.run_keep_days;
    if copies_changed {
        let logs = shell
            .logs
            .clone()
            .with_chosen_root(&next.log_folder, None, &shell.approvals);
        read_copy_settings(logs.root(), &next.log_copy_folder, &next.log_syslog)?;
    }
    next.save(&shell.data_folder)
        .map_err(|error| format!("the settings could not be saved: {error}"))?;
    let theme_changed = (next.theme, next.dark_theme, next.light_theme)
        != (before.theme, before.dark_theme, before.light_theme);
    let size_changed = next.interface_size != before.interface_size;
    app.state::<Configs>()
        .0
        .set_git_repositories(next.git_repositories());
    app.state::<Configs>()
        .0
        .set_git_masking(next.config_git_mask_secrets);
    if next.vault_lock_minutes != before.vault_lock_minutes {
        if let Some(lock) = app.try_state::<VaultLock>() {
            lock.0.set_idle_minutes(next.vault_lock_minutes);
        }
    }
    if let Some(lock) = app.try_state::<VaultLock>() {
        lock.0.set_lock_with_computer(next.vault_lock_with_computer);
    }
    if next.jump_sharing() != before.jump_sharing() {
        shell.jumps.set_sharing(next.jump_sharing());
    }
    if next.secret_manager_programs != before.secret_manager_programs {
        app.state::<secret_managers::ManagerClients>().adopt(&next);
    }
    // Saved: from here on these are the preferences, whatever the frame does.
    *shell
        .log_preferences
        .lock()
        .unwrap_or_else(PoisonError::into_inner) =
        (next.log_folder.clone(), next.log_file_name.clone());
    shell.actions.set_preference(&next.log_folder);
    if copies_changed {
        shell.copy_logs(&next)?;
    }
    *preferred.lock() = next.clone();
    if run_keep_changed {
        delete_old_runs(app);
    }
    if theme_changed {
        for window in app.webview_windows().values() {
            // Only the frame's colours, and the ground where the page is not
            // drawn; the page already follows the theme.
            let _ = window.set_theme(window_theme(next.theme));
            crate::pages::show_ground(window.as_ref(), &next);
        }
    }
    if size_changed {
        for window in app.webview_windows().values() {
            crate::pages::show_size(window.as_ref(), &next);
        }
    }
    // Detached windows follow the theme and font (the main window applies
    // its own answer).
    let _ = app.emit(PREFERENCES_CHANGED_EVENT, &next);
    Ok(next)
}

/// Keeps a local shell of the user's own (#210) as typed, in the place of
/// the one named `replacing` if given. One that could not be opened is
/// refused with the reason.
#[tauri::command]
pub(super) async fn own_shell_save(
    app: AppHandle,
    name: String,
    program: String,
    arguments: String,
    replacing: Option<String>,
) -> Result<Preferences, String> {
    let own = OwnShell::typed(&name, &program, &arguments)?;
    // The program may be on a slow network drive.
    let looked_at = own.clone();
    let problem = tokio::task::spawn_blocking(move || looked_at.problem())
        .await
        .map_err(|error| error.to_string())?;
    if let Some(problem) = problem {
        return Err(problem);
    }
    change_preferences(app, move |next| {
        next.put_own_shell(own, replacing.as_deref())
    })
    .await
}

/// Takes the user's own local shell `name` away. Its open tabs stay.
#[tauri::command]
pub(super) async fn own_shell_remove(app: AppHandle, name: String) -> Result<Preferences, String> {
    change_preferences(app, move |next| {
        next.remove_own_shell(&name);
        Ok(())
    })
    .await
}

/// The other git repository that config backups into `folder` would be
/// committed to, when it is not the top of its own.
#[tauri::command]
pub(super) async fn config_git_outer(
    app: AppHandle,
    folder: String,
) -> Result<Option<OuterRepository>, String> {
    off_app(app, move |app| {
        let configs = app.state::<Configs>();
        configs.0.outer_repository(Path::new(&folder))
    })
    .await?
}

/// Allows those commits, on this computer, from `folder` into `repository`
/// as [`config_git_outer`] gave them.
#[tauri::command]
pub(super) async fn config_git_outer_approve(
    app: AppHandle,
    folder: String,
    repository: String,
) -> Result<(), String> {
    edit_off_main(app, move |app| {
        let configs = app.state::<Configs>();
        configs.0.approve_outer_repository(&folder, &repository)
    })
    .await?
}

#[tauri::command]
pub(super) fn preferences_get(preferred: State<'_, UserPreferences>) -> Preferences {
    preferred.lock().clone()
}

/// A key the app keeps for itself and what it does there (`RESERVED_KEYS`).
#[derive(serde::Serialize)]
pub(super) struct ReservedKey {
    chord: &'static str,
    what: &'static str,
}

/// The keys no shortcut or snippet can be bound to, for the Preferences view.
#[tauri::command]
pub(super) fn reserved_keys() -> Vec<ReservedKey> {
    RESERVED_KEYS
        .iter()
        .map(|(chord, what)| ReservedKey { chord, what })
        .collect()
}

#[tauri::command]
pub(super) async fn preferences_save(
    app: AppHandle,
    preferences: Preferences,
) -> Result<Preferences, String> {
    change_preferences(app, move |next| {
        *next = preferences;
        Ok(())
    })
    .await
}

/// Steps the terminal font size (all terminals share it).
#[tauri::command]
pub(super) async fn preferences_zoom(
    app: AppHandle,
    zoom: FontZoom,
) -> Result<Preferences, String> {
    change_preferences(app, move |next| {
        next.zoom(zoom);
        Ok(())
    })
    .await
}
