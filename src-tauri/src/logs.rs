//! Where the sessions' logs go, what may delete them, and the record that
//! tells whether they were changed (#151, #154, #357, #495). Thin over the
//! core's `enodix_core::logging` and `enodix_core::retention`.

use std::path::Path;
use std::sync::PoisonError;

use enodix_core::logging::{
    approve_suggestion, check_logs_and_kept, choose_root, read_copy_settings, wait_until_recorded,
    KeptHere, LogCheck, LogCopyStatus, LogNameTemplate, LogRoot, DEFAULT_TEMPLATE, FIELDS,
};
use enodix_core::workspace::{HostId, MadeFor};
use tauri::{Manager, State};
use tauri_plugin_opener::OpenerExt;

use super::{
    off_app, off_main, read_of, AppHandle, Configs, ConnectTarget, Runs, Shell, UserPreferences,
};

/// What the Settings panel shows of where logs go (#151).
#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct LogSettings {
    /// The app's own folder, where logs go with nothing chosen.
    default_folder: String,
    /// The folder logs go to now, and whose choice it is.
    root: LogRoot,
    /// The fields a file name may use, with what each is.
    fields: Vec<(String, String)>,
    /// The default file name template.
    default_template: String,
    /// How copying the logs elsewhere goes (#154).
    copies: LogCopyStatus,
    /// Why the copies the preferences ask for are not made at all.
    copies_problem: Option<String>,
}

/// How copying the logs elsewhere goes now (#154). Asked for again and again
/// while the preferences are open, so it reads no file and waits for nobody.
#[tauri::command]
pub(super) fn log_copy_status(shell: State<'_, Shell>) -> LogCopyStatus {
    shell.log_copies.status()
}

/// Where logs go now: the user's folder, a workspace's approved
/// suggestion, or the app's own, and what the open workspace suggests.
#[tauri::command]
pub(super) async fn log_settings(app: AppHandle) -> Result<LogSettings, String> {
    off_app(app, |app| {
        log_settings_now(&app.state::<Shell>(), &app.state::<UserPreferences>())
    })
    .await
}

fn log_settings_now(shell: &Shell, preferred: &UserPreferences) -> LogSettings {
    let (copy_folder, syslog) = {
        let preferences = preferred.lock();
        (
            preferences.log_copy_folder.clone(),
            preferences.log_syslog.clone(),
        )
    };
    let folder = shell
        .log_preferences
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .0
        .clone();
    let guard = shell.workspace();
    let root = choose_root(shell.logs.root(), &folder, guard.as_ref(), &shell.approvals);
    LogSettings {
        default_folder: shell.logs.root().display().to_string(),
        copies: shell.log_copies.status(),
        copies_problem: read_copy_settings(Path::new(&root.folder), &copy_folder, &syslog).err(),
        root,
        fields: FIELDS
            .iter()
            .map(|(name, what)| ((*name).to_owned(), (*what).to_owned()))
            .collect(),
        default_template: DEFAULT_TEMPLATE.to_owned(),
    }
}

/// Checks the folder logs go to now, the job runs kept here (#495) and the
/// config history (#617) against the record beside the logs (#154). Reads
/// every one of them, so it runs off the window's thread and holds no lock
/// meanwhile.
#[tauri::command]
pub(super) async fn logs_check(app: AppHandle) -> Result<LogCheck, String> {
    off_app(app, |app| {
        let shell = app.state::<Shell>();
        let root = {
            let guard = shell.workspace();
            shell.log_folder(guard.as_ref()).root().to_path_buf()
        };
        let runs = app.state::<Runs>();
        let configs = app.state::<Configs>();
        // The runs deleted while this folder was away, if logs went to
        // another one meanwhile (#495), and what became of versions in the
        // config history while it was (#617).
        runs.0.tell_deleted();
        configs.0.tell_waiting();
        // What was logged a moment ago, so that it is not told as added.
        wait_until_recorded(&root, std::time::Duration::from_secs(5));
        let here = KeptHere {
            runs: Some(&runs.0),
            configs: Some(&configs.0),
        };
        check_logs_and_kept(&root, None, false, here)
            .map_err(|error| format!("the logs in {} cannot be checked: {error}", root.display()))
    })
    .await?
}

/// The retentions the open workspace's host `host` asks for that are not
/// approved on this computer, and an approved deleting by age that is
/// held (#357), each with what it would delete now.
#[tauri::command]
pub(super) fn retention_asks(
    shell: State<'_, Shell>,
    configs: State<'_, Configs>,
    workspace: MadeFor,
    host: HostId,
) -> Result<Vec<enodix_core::retention::RetentionAsk>, String> {
    let guard = shell.workspace();
    let workspace = workspace.among(guard.as_ref())?;
    // `log_folder` takes no workspace lock.
    let logs = shell.log_folder(Some(workspace));
    Ok(enodix_core::retention::asks(
        workspace,
        &host,
        &shell.approvals,
        &configs.0,
        &logs,
    ))
}

/// Approves the open workspace's host `host` keeping `value` of `kind` on
/// this computer (#357), as the user was asked.
#[tauri::command]
pub(super) fn retention_approve(
    shell: State<'_, Shell>,
    workspace: MadeFor,
    host: HostId,
    kind: enodix_core::approvals::RetentionKind,
    value: u32,
) -> Result<(), String> {
    let guard = shell.workspace();
    let workspace = workspace.among(guard.as_ref())?;
    enodix_core::retention::approve(workspace, &host, kind, value, &shell.approvals)
}

/// The user said yes to deleting the `count` versions of `host` a held
/// deleting by age of `days` would delete (#357); how many went.
#[tauri::command]
pub(super) fn retention_delete_held(
    shell: State<'_, Shell>,
    configs: State<'_, Configs>,
    workspace: MadeFor,
    host: HostId,
    days: u32,
    count: usize,
) -> Result<usize, String> {
    let guard = shell.workspace();
    let workspace = workspace.among(guard.as_ref())?;
    enodix_core::retention::delete_held(workspace, &host, days, count, &shell.approvals, &configs.0)
}

/// Approves the log folder the open workspace suggests, as the user was
/// shown it (`path`): from then on, with no folder of the user's own, logs
/// go there.
#[tauri::command]
pub(super) fn log_folder_approve(
    shell: State<'_, Shell>,
    workspace: MadeFor,
    path: String,
) -> Result<(), String> {
    let guard = shell.workspace();
    let workspace = workspace.among(guard.as_ref())?;
    approve_suggestion(workspace, &path, &shell.approvals)
}

/// A file name template read: an example file name for it, or why it is
/// not one.
#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct LogNamePreview {
    example: Option<String>,
    error: Option<String>,
}

#[tauri::command]
pub(super) fn log_file_name_preview(template: String) -> LogNamePreview {
    match LogNameTemplate::parse(&template) {
        Ok(template) => LogNamePreview {
            example: Some(template.example()),
            error: None,
        },
        Err(error) => LogNamePreview {
            example: None,
            error: Some(error),
        },
    }
}

/// Whether a session to `target` is logged to a file named with a
/// `{ticket}`: the window then asks for one before it opens the session. No
/// for a host of a workspace that is not open: opening it is refused.
#[tauri::command]
pub(super) async fn log_ticket_needed(
    app: AppHandle,
    target: ConnectTarget,
) -> Result<bool, String> {
    off_main(app, move |shell| needs_ticket(shell, &target)).await
}

fn needs_ticket(shell: &Shell, target: &ConnectTarget) -> bool {
    let guard = shell.workspace();
    let logs = shell.log_folder(guard.as_ref());
    if !logs.uses_ticket() {
        return false;
    }
    match target {
        ConnectTarget::Quick { .. }
        | ConnectTarget::QuickTelnet { .. }
        | ConnectTarget::QuickSerial { .. } => true,
        ConnectTarget::Local { .. } => false,
        ConnectTarget::Host { workspace, id, .. }
        | ConnectTarget::Telnet { workspace, id }
        | ConnectTarget::Raw { workspace, id }
        | ConnectTarget::Serial { workspace, id }
        | ConnectTarget::SystemSsh { workspace, id } => workspace
            .among(guard.as_ref())
            .is_ok_and(|workspace| logs.host_log(workspace, id).is_some()),
    }
}

/// Shows the folder of the host `id`'s session logs in the system's file
/// manager, creating it if no session has been logged yet.
#[tauri::command]
pub(super) fn logs_open_folder(
    app: AppHandle,
    shell: State<'_, Shell>,
    workspace: MadeFor,
    id: HostId,
) -> Result<(), String> {
    let folder = read_of(&shell, &workspace, |workspace| {
        shell
            .log_folder(Some(workspace))
            .create_host_folder(workspace, &id)
    })?
    .map_err(|error| format!("cannot create the log folder: {error}"))?;
    let opened = if enodix_core::opener::in_a_bundle() {
        // From an AppImage: the file manager must not get its variables.
        enodix_core::opener::open_detached(&folder).map_err(|error| error.to_string())
    } else {
        app.opener()
            .open_path(folder.display().to_string(), None::<&str>)
            .map_err(|error| error.to_string())
    };
    opened.map_err(|error| format!("cannot open the log folder {}: {error}", folder.display()))
}
