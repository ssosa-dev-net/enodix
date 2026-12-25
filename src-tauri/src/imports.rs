//! Importing hosts from other tools' files: a CSV file, an OpenSSH config,
//! another terminal's sessions (#138), a Nornir or Ansible inventory. Thin
//! over the core's `enodix_core::import`. A file is read once, off the main
//! thread (#494), and kept, so that the import does what the preview showed.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use enodix_core::import::csv::{
    suggest_mapping, ColumnTarget, CsvImport, CsvTable, ExistingProfile, ImportPreview,
    ProfileChoice, Separator,
};
use enodix_core::import::mobaxterm::MobaXterm;
use enodix_core::import::nornir::{GroupFolder, NornirImport, NornirInventory, NornirPreview};
use enodix_core::import::putty::Putty;
use enodix_core::import::securecrt::SecureCrt;
use enodix_core::import::sessions::{Session, SessionImport, SessionPreview};
use enodix_core::import::ssh_config::{SshConfig, SshConfigImport, SshConfigPreview};
use enodix_core::import::ImportReport;
use enodix_core::workspace::{HostId, MadeFor, Workspace};
use serde::Serialize;
use tauri::{Manager, State};

use super::{edit_off_main, off_app, read_of, AppHandle, Edited, Shell};

/// What the user's last choice of a file held. A read can take as long as
/// its disk does, and another file may be chosen meanwhile: only the last
/// one chosen is kept, whichever is read first.
struct LastRead<T>(Mutex<Kept<T>>);

struct Kept<T> {
    /// The read that began last.
    last: Turn,
    read: Option<T>,
}

/// Which read it is: they are counted as they begin.
#[derive(Clone, Copy, Default, PartialEq, Eq)]
struct Turn(u64);

impl<T> Default for LastRead<T> {
    fn default() -> Self {
        Self(Mutex::new(Kept {
            last: Turn::default(),
            read: None,
        }))
    }
}

impl<T: Clone> LastRead<T> {
    fn lock(&self) -> MutexGuard<'_, Kept<T>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// A read begins: one still under way will not be kept.
    fn begin(&self) -> Turn {
        let mut kept = self.lock();
        kept.last.0 += 1;
        kept.last
    }

    /// Keeps what the read `turn` found, in place of the one before.
    fn keep(&self, turn: Turn, read: T) -> Result<(), String> {
        let mut kept = self.lock();
        if kept.last != turn {
            return Err("another file was chosen meanwhile".into());
        }
        kept.read = Some(read);
        Ok(())
    }

    fn kept(&self) -> Option<T> {
        self.lock().read.clone()
    }
}

/// The CSV file being imported, as read once: the preview and the import
/// both use this copy, so they agree even if the file changes meanwhile.
#[derive(Default)]
pub(super) struct CsvFile(LastRead<CsvTable>);

/// A CSV file as the import dialog shows it before mapping.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct CsvFileView {
    separator: Separator,
    headers: Vec<String>,
    /// How many rows below the header.
    rows: usize,
    /// The first rows' values, to recognise the columns by.
    sample: Vec<Vec<String>>,
    suggested: Vec<ColumnTarget>,
}

/// How many rows `csv_import_read` shows.
const CSV_SAMPLE_ROWS: usize = 3;

/// Reads the CSV file at `path` for importing (replacing any read before).
#[tauri::command]
pub(super) async fn csv_import_read(app: AppHandle, path: PathBuf) -> Result<CsvFileView, String> {
    let turn = app.state::<CsvFile>().0.begin();
    off_app(app, move |app| {
        csv_import_read_now(app.state::<CsvFile>(), turn, path)
    })
    .await?
}

fn csv_import_read_now(
    file: State<'_, CsvFile>,
    turn: Turn,
    path: PathBuf,
) -> Result<CsvFileView, String> {
    let table = CsvTable::read(&path).map_err(|error| error.to_string())?;
    let view = CsvFileView {
        separator: table.separator,
        headers: table.headers.clone(),
        rows: table.rows.len(),
        sample: table
            .rows
            .iter()
            .take(CSV_SAMPLE_ROWS)
            .map(|row| row.values.clone())
            .collect(),
        suggested: suggest_mapping(&table.headers),
    };
    file.0.keep(turn, table)?;
    Ok(view)
}

fn csv_import(
    file: &CsvFile,
    mapping: Vec<ColumnTarget>,
    target: String,
    split_port: bool,
    profiles: Vec<ProfileChoice>,
) -> Result<CsvImport, String> {
    let table = file.0.kept().ok_or("no CSV file has been read")?;
    Ok(CsvImport {
        split_port,
        profiles,
        ..CsvImport::new(table, mapping, target)
    })
}

/// What importing the CSV file read last would do; writes nothing.
#[tauri::command]
pub(super) async fn csv_import_preview(
    app: AppHandle,
    workspace: MadeFor,
    mapping: Vec<ColumnTarget>,
    target: String,
    split_port: bool,
    profiles: Vec<ProfileChoice>,
) -> Result<ImportPreview, String> {
    off_app(app, move |app| {
        csv_import_preview_now(
            app.state::<Shell>(),
            app.state::<CsvFile>(),
            &workspace,
            mapping,
            target,
            split_port,
            profiles,
        )
    })
    .await?
}

fn csv_import_preview_now(
    shell: State<'_, Shell>,
    file: State<'_, CsvFile>,
    workspace: &MadeFor,
    mapping: Vec<ColumnTarget>,
    target: String,
    split_port: bool,
    profiles: Vec<ProfileChoice>,
) -> Result<ImportPreview, String> {
    let mut import = csv_import(&file, mapping, target, split_port, profiles)?;
    read_of(&shell, workspace, |workspace| {
        import.existing_profiles = existing_profiles(&shell, workspace);
        import.preview(workspace)
    })?
    .map_err(|error| error.to_string())
}

/// The profiles of the open workspace's store, as names and usernames: what
/// the CSV import checks a chosen profile name against. A store that cannot
/// be listed (a locked vault) gives none, and the import goes on without the
/// check.
fn existing_profiles(shell: &Shell, workspace: &Workspace) -> Vec<ExistingProfile> {
    shell
        .profiles(workspace)
        .list()
        .map(|profiles| {
            profiles
                .into_iter()
                .map(|profile| ExistingProfile {
                    name: profile.name,
                    username: profile.username,
                })
                .collect()
        })
        .unwrap_or_default()
}

/// Imports the CSV file read last. Existing hosts are only written if
/// listed in `replace` (the user confirmed them).
#[tauri::command]
pub(super) async fn csv_import_run(
    app: AppHandle,
    workspace: MadeFor,
    mapping: Vec<ColumnTarget>,
    target: String,
    split_port: bool,
    profiles: Vec<ProfileChoice>,
    replace: Vec<HostId>,
) -> Result<Edited<ImportReport>, String> {
    edit_off_main(app, move |app| {
        csv_import_run_now(
            app.state::<Shell>(),
            app.state::<CsvFile>(),
            &workspace,
            mapping,
            target,
            split_port,
            profiles,
            replace,
        )
    })
    .await?
}

#[allow(clippy::too_many_arguments)]
fn csv_import_run_now(
    shell: State<'_, Shell>,
    file: State<'_, CsvFile>,
    workspace: &MadeFor,
    mapping: Vec<ColumnTarget>,
    target: String,
    split_port: bool,
    profiles: Vec<ProfileChoice>,
    replace: Vec<HostId>,
) -> Result<Edited<ImportReport>, String> {
    let mut import = csv_import(&file, mapping, target, split_port, profiles)?;
    let mut guard = shell.hold_workspace();
    let workspace = workspace.among_mut(guard.as_mut())?;
    import.existing_profiles = existing_profiles(&shell, workspace);
    let report = import
        .run(workspace, &replace)
        .map_err(|error| error.to_string())?;
    see_imported(&shell, workspace, &report);
    Ok(Edited {
        workspace: shell.view(workspace),
        result: report,
    })
}

/// The SSH config import last previewed (the file as read, and its target):
/// the import does what the preview showed, even if the file changes
/// meanwhile.
#[derive(Default)]
pub(super) struct SshConfigFiles(LastRead<SshConfigImport>);

/// The user's own OpenSSH config file (`.ssh/config` in their home
/// folder), if it is there.
#[tauri::command]
pub(super) async fn ssh_config_default_path(app: AppHandle) -> Result<Option<PathBuf>, String> {
    off_app(app, |_| SshConfig::default_path()).await
}

/// Reads an OpenSSH config file (and the files it includes) and shows what
/// importing its hosts into `target` would do; writes nothing. With no
/// `path`, the file read last is used again (the user named a profile).
#[tauri::command]
pub(super) async fn ssh_config_import_preview(
    app: AppHandle,
    workspace: MadeFor,
    path: Option<PathBuf>,
    target: String,
    profiles: Vec<ProfileChoice>,
) -> Result<SshConfigPreview, String> {
    let turn = app.state::<SshConfigFiles>().0.begin();
    off_app(app, move |app| {
        ssh_config_import_preview_now(
            app.state::<Shell>(),
            app.state::<SshConfigFiles>(),
            turn,
            &workspace,
            path,
            target,
            profiles,
        )
    })
    .await?
}

fn ssh_config_import_preview_now(
    shell: State<'_, Shell>,
    files: State<'_, SshConfigFiles>,
    turn: Turn,
    workspace: &MadeFor,
    path: Option<PathBuf>,
    target: String,
    profiles: Vec<ProfileChoice>,
) -> Result<SshConfigPreview, String> {
    let config = match path {
        Some(path) => SshConfig::read(&path).map_err(|error| error.to_string())?,
        None => files
            .0
            .kept()
            .map(|import| import.config)
            .ok_or("no SSH config file has been read")?,
    };
    let mut import = SshConfigImport::new(config, target);
    import.profiles = profiles;
    let preview = read_of(&shell, workspace, |workspace| {
        import.existing_profiles = existing_profiles(&shell, workspace);
        import.preview(workspace)
    })?
    .map_err(|error| error.to_string())?;
    files.0.keep(turn, import)?;
    Ok(preview)
}

/// Runs the import the last preview showed, with the profile names the user
/// has given since. Existing hosts are only written if listed in `replace`
/// (the user confirmed them). The profiles the hosts name are made when
/// their login is known (a key file or the agent).
#[tauri::command]
pub(super) async fn ssh_config_import_run(
    app: AppHandle,
    workspace: MadeFor,
    profiles: Vec<ProfileChoice>,
    replace: Vec<HostId>,
) -> Result<Edited<ImportReport>, String> {
    edit_off_main(app, move |app| {
        ssh_config_import_run_now(
            app.state::<Shell>(),
            app.state::<SshConfigFiles>(),
            &workspace,
            profiles,
            replace,
        )
    })
    .await?
}

fn ssh_config_import_run_now(
    shell: State<'_, Shell>,
    files: State<'_, SshConfigFiles>,
    workspace: &MadeFor,
    profiles: Vec<ProfileChoice>,
    replace: Vec<HostId>,
) -> Result<Edited<ImportReport>, String> {
    let mut import = files
        .0
        .kept()
        .ok_or("no SSH config file has been previewed")?;
    import.profiles = profiles;
    let mut guard = shell.hold_workspace();
    let workspace = workspace.among_mut(guard.as_mut())?;
    import.existing_profiles = existing_profiles(&shell, workspace);
    let mut report = import
        .run(workspace, &replace)
        .map_err(|error| error.to_string())?;
    report.create_profiles(&shell.profiles(workspace));
    see_imported(&shell, workspace, &report);
    Ok(Edited {
        workspace: shell.view(workspace),
        result: report,
    })
}

/// The sessions of another terminal's files last read (SecureCRT, #138), by
/// that tool's name: each has a tab of its own, and imports what it shows
/// (#646). The preview and the import use them, so a profile name typed in
/// between does not read the files again.
#[derive(Default)]
pub(super) struct SessionFiles(Mutex<BTreeMap<String, Arc<LastRead<Vec<Session>>>>>);

impl SessionFiles {
    fn of(&self, tool: &str) -> Arc<LastRead<Vec<Session>>> {
        let mut tools = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        tools.entry(tool.to_owned()).or_default().clone()
    }
}

/// Reads the sessions of another tool's files (`tool` names it: `securecrt`,
/// `mobaxterm` or `putty`; `path` is its export or sessions folder, or its
/// session file) and keeps them; returns how many there are. Writes nothing.
#[tauri::command]
pub(super) async fn session_import_read(
    app: AppHandle,
    tool: String,
    path: PathBuf,
) -> Result<usize, String> {
    let turn = app.state::<SessionFiles>().of(&tool).begin();
    off_app(app, move |app| {
        session_import_read_now(app.state::<SessionFiles>(), turn, tool, path)
    })
    .await?
}

fn session_import_read_now(
    files: State<'_, SessionFiles>,
    turn: Turn,
    tool: String,
    path: PathBuf,
) -> Result<usize, String> {
    let sessions = match tool.as_str() {
        "securecrt" => {
            SecureCrt::read(&path)
                .map_err(|error| error.to_string())?
                .sessions
        }
        "mobaxterm" => {
            MobaXterm::read(&path)
                .map_err(|error| error.to_string())?
                .sessions
        }
        // PuTTY and KiTTY: a `.reg` export, a session file or a folder of
        // them; no path reads PuTTY's and KiTTY's registry (Windows).
        "putty" if path.as_os_str().is_empty() => {
            Putty::read_registry()
                .map_err(|error| error.to_string())?
                .sessions
        }
        "putty" => {
            Putty::read(&path)
                .map_err(|error| error.to_string())?
                .sessions
        }
        other => return Err(format!("{other} files cannot be imported")),
    };
    let count = sessions.len();
    files.of(&tool).keep(turn, sessions)?;
    Ok(count)
}

fn session_import(
    files: &SessionFiles,
    tool: &str,
    target: String,
    profiles: Vec<ProfileChoice>,
) -> Result<SessionImport, String> {
    let sessions = files
        .of(tool)
        .kept()
        .ok_or("no session file has been read")?;
    Ok(SessionImport {
        sessions,
        target,
        profiles,
        existing_profiles: Vec::new(),
    })
}

/// What importing the sessions of `tool` read last into `target` would do;
/// writes nothing.
#[tauri::command]
pub(super) async fn session_import_preview(
    app: AppHandle,
    workspace: MadeFor,
    tool: String,
    target: String,
    profiles: Vec<ProfileChoice>,
) -> Result<SessionPreview, String> {
    off_app(app, move |app| {
        session_import_preview_now(
            app.state::<Shell>(),
            app.state::<SessionFiles>(),
            &workspace,
            &tool,
            target,
            profiles,
        )
    })
    .await?
}

fn session_import_preview_now(
    shell: State<'_, Shell>,
    files: State<'_, SessionFiles>,
    workspace: &MadeFor,
    tool: &str,
    target: String,
    profiles: Vec<ProfileChoice>,
) -> Result<SessionPreview, String> {
    let mut import = session_import(&files, tool, target, profiles)?;
    read_of(&shell, workspace, |workspace| {
        import.existing_profiles = existing_profiles(&shell, workspace);
        import.preview(workspace)
    })?
    .map_err(|error| error.to_string())
}

/// Imports the sessions of `tool` read last. Existing hosts are only written if
/// listed in `replace` (the user confirmed them).
#[tauri::command]
pub(super) async fn session_import_run(
    app: AppHandle,
    workspace: MadeFor,
    tool: String,
    target: String,
    profiles: Vec<ProfileChoice>,
    replace: Vec<HostId>,
) -> Result<Edited<ImportReport>, String> {
    edit_off_main(app, move |app| {
        session_import_run_now(
            app.state::<Shell>(),
            app.state::<SessionFiles>(),
            &workspace,
            &tool,
            target,
            profiles,
            replace,
        )
    })
    .await?
}

fn session_import_run_now(
    shell: State<'_, Shell>,
    files: State<'_, SessionFiles>,
    workspace: &MadeFor,
    tool: &str,
    target: String,
    profiles: Vec<ProfileChoice>,
    replace: Vec<HostId>,
) -> Result<Edited<ImportReport>, String> {
    let mut import = session_import(&files, tool, target, profiles)?;
    let mut guard = shell.hold_workspace();
    let workspace = workspace.among_mut(guard.as_mut())?;
    import.existing_profiles = existing_profiles(&shell, workspace);
    let report = import
        .run(workspace, &replace)
        .map_err(|error| error.to_string())?;
    see_imported(&shell, workspace, &report);
    Ok(Edited {
        workspace: shell.view(workspace),
        result: report,
    })
}

/// The Nornir import last previewed (its inventory as read, and its target):
/// the import does what the preview showed, even if the files change
/// meanwhile.
#[derive(Default)]
pub(super) struct NornirFiles(LastRead<NornirImport>);

/// How a Nornir import reads its files (#144): `ansible` for one Ansible
/// inventory in `hosts`, and `group_folders` (`first`, `last` or none) to
/// keep groups as folders.
#[derive(Debug, Default, serde::Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub(super) struct NornirOptions {
    ansible: bool,
    group_folders: Option<String>,
}

/// Reads a Nornir simple inventory (a hosts file, and a groups and a
/// defaults file if given; or, with `ansible`, one Ansible inventory file in
/// `hosts`; `group_folders` is `first` or `last` to keep groups as folders)
/// and shows what importing it into `target` would
/// do; writes nothing.
#[tauri::command]
pub(super) async fn nornir_import_preview(
    app: AppHandle,
    workspace: MadeFor,
    hosts: PathBuf,
    groups: Option<PathBuf>,
    defaults: Option<PathBuf>,
    target: String,
    options: Option<NornirOptions>,
) -> Result<NornirPreview, String> {
    let turn = app.state::<NornirFiles>().0.begin();
    off_app(app, move |app| {
        nornir_import_preview_now(
            app.state::<Shell>(),
            app.state::<NornirFiles>(),
            turn,
            &workspace,
            hosts,
            groups,
            defaults,
            target,
            options,
        )
    })
    .await?
}

#[allow(clippy::too_many_arguments)]
fn nornir_import_preview_now(
    shell: State<'_, Shell>,
    files: State<'_, NornirFiles>,
    turn: Turn,
    workspace: &MadeFor,
    hosts: PathBuf,
    groups: Option<PathBuf>,
    defaults: Option<PathBuf>,
    target: String,
    options: Option<NornirOptions>,
) -> Result<NornirPreview, String> {
    let options = options.unwrap_or_default();
    // An Ansible inventory is the one file `hosts` (#144).
    let inventory = if options.ansible {
        NornirInventory::read_ansible(&hosts)
    } else {
        NornirInventory::read(&hosts, groups.as_deref(), defaults.as_deref())
    }
    .map_err(|error| error.to_string())?;
    let group_folders = match options.group_folders.as_deref() {
        None | Some("") | Some("none") => None,
        Some("first") => Some(GroupFolder::First),
        Some("last") => Some(GroupFolder::Last),
        Some(other) => return Err(format!("{other} is not a way to pick a group's folder")),
    };
    let import = NornirImport {
        inventory,
        target,
        group_folders,
    };
    let preview = read_of(&shell, workspace, |workspace| import.preview(workspace))?
        .map_err(|error| error.to_string())?;
    files.0.keep(turn, import)?;
    Ok(preview)
}

/// Runs the import the last preview showed. Existing hosts are only written
/// if listed in `replace` (the user confirmed them).
#[tauri::command]
pub(super) fn nornir_import_run(
    shell: State<'_, Shell>,
    files: State<'_, NornirFiles>,
    workspace: MadeFor,
    replace: Vec<HostId>,
) -> Result<Edited<ImportReport>, String> {
    let import = files
        .0
        .kept()
        .ok_or("no Nornir inventory has been previewed")?;
    let mut guard = shell.hold_workspace();
    let workspace = workspace.among_mut(guard.as_mut())?;
    let report = import
        .run(workspace, &replace)
        .map_err(|error| error.to_string())?;
    see_imported(&shell, workspace, &report);
    Ok(Edited {
        workspace: shell.view(workspace),
        result: report,
    })
}

/// Keeps the hosts an import created as seen at their addresses.
fn see_imported(shell: &Shell, workspace: &Workspace, report: &ImportReport) {
    let created: Vec<HostId> = report
        .created
        .iter()
        .filter_map(|entry| entry.host.clone())
        .collect();
    if let Err(error) = shell.places.see_hosts(workspace, &created) {
        eprintln!("cannot keep the imported hosts as seen: {error}");
    }
}
