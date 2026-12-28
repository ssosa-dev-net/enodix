//! The Files tab's commands (#103, #106): thin over the core's
//! `enodix_core::files::FileBrowsers`. A browser's events reach the
//! interface on a `Channel`; it belongs to the app, is closed when its tab
//! closes (`files_close_host`, with the host's transfers), and all are
//! closed with the main window. Each call adding transfers gives a
//! `Channel` of their states.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Mutex, Weak};
use std::time::Duration;

use enodix_core::credentials::AddressChange;
use enodix_core::files::{
    follow, list_local, local_roots, local_start, Added, BrowseSettings, BrowserEvent, BrowserId,
    DirAnswer, EditFormat, EditOpened, EntryKind, FileBrowsers, FileVersion, FolderPlan,
    FolderRunId, FolderStarted, FolderSummary, Listing, LocalListing, Permissions, PlanId,
    ResumeOffer, SaveOptions, SaveOutcome, Space, SyncMode, SyncPlan, TransferId, TransferState,
    TransferWatch,
};
use enodix_core::known_hosts::KnownHosts;
use enodix_core::session::{HostKeyDecision, HostWay, QuestionId, TypedLogin};
use enodix_core::workspace::{HostId, MadeFor};
use serde::Serialize;
use tauri::ipc::Channel;
use tauri::{AppHandle, Manager, Runtime, State};

use super::drag_out::handing::Handing;
use super::{calling_window, with_profiles_of, Prompted, ReconnectFailure, Shell, WebviewWindow};

/// The open browsers, and the trusted host keys they check against (the
/// sessions' own).
pub(super) struct FileTabs {
    pub(super) browsers: FileBrowsers,
    pub(super) known_hosts: KnownHosts,
    /// The folder dragged out of each tab last (#167), for as long as the
    /// other program has it.
    pub(super) handing: Mutex<HashMap<BrowserId, Weak<Handing>>>,
}

/// Opens a browser on the open workspace's host `host`: with `credentials`
/// the user typed, else with the ones typed for `before` if the core kept
/// them (refused, as a terminal's reconnect is, while they would go to a
/// new address the user has not `confirmed`, #453), else with its stored
/// profile. `before` is the tab's browser until now, which this one
/// replaces; refused, it stays as it is. It starts in `folder`
/// (a reconnect's), else in the host's platform file folder, else in the
/// login's folder. Its events arrive on `on_event`. The browser belongs to
/// the calling window (the main one or a session window, #167): closing that
/// window's tab leaves another window's tab to the same host alone.
#[allow(clippy::too_many_arguments)]
#[tauri::command]
pub(super) async fn files_open(
    window: WebviewWindow,
    shell: State<'_, Shell>,
    files: State<'_, FileTabs>,
    workspace: MadeFor,
    host: HostId,
    credentials: Option<Prompted>,
    folder: Option<String>,
    before: Option<BrowserId>,
    confirmed: Option<Vec<AddressChange>>,
    on_event: Channel<BrowserEvent>,
) -> Result<BrowserId, ReconnectFailure> {
    let owner = calling_window(&window)?;
    let typed =
        credentials.map(|Prompted { username, password }| TypedLogin { username, password });
    // A lock while the login is read keeps nothing of it (#96).
    let as_of = files.browsers.locks();
    let session = with_profiles_of(&shell, &workspace, |profiles| {
        profiles.files_refusal(&host)?;
        let again = before.filter(|_| typed.is_none()).and_then(|before| {
            let confirmed = confirmed.as_deref().unwrap_or_default();
            files.browsers.again(before, profiles, confirmed)
        });
        Ok(match again {
            Some(again) => again,
            None => Ok(profiles.host_session(&host, HostWay::Ssh { typed })?),
        })
    })??;
    // Held until the browser is there, so that a rename finds it (#463).
    let guard = shell.hold_workspace();
    let workspace = workspace.among(guard.as_ref()).map_err(String::from)?;
    if workspace.host(&host).is_none() {
        return Err(String::from("the host was renamed or removed: connect again").into());
    }
    let start = folder.or_else(|| workspace.host_file_folder(&host).map(str::to_owned));
    let platform = workspace.host_platform(&host).cloned();
    // How an upload is checked on the device afterwards (#166).
    let check = workspace.upload_check(&host, &shell.approvals);
    let settings = BrowseSettings {
        start,
        platform: platform.as_ref(),
        check,
    };
    let (id, mut events) = files
        .browsers
        .open_session(session, files.known_hosts.clone(), settings, as_of, before)
        .map_err(|error| error.to_string())?;
    files.browsers.set_owner(id, owner.0);
    drop(guard);
    tauri::async_runtime::spawn(async move {
        while let Some(event) = events.recv().await {
            if on_event.send(event).is_err() {
                break;
            }
        }
    });
    Ok(id)
}

/// Answers the login prompt `question` of Files tab `id` (#98): dropped
/// in the core if another question waits by then.
#[tauri::command]
pub(super) fn files_answer(
    files: State<'_, FileTabs>,
    id: BrowserId,
    question: QuestionId,
    answers: Vec<String>,
) {
    files.browsers.answer_prompt(id, question, answers);
}

/// Decides the host-key question `question` of Files tab `id` (#98).
#[tauri::command]
pub(super) fn files_decide_host_key(
    files: State<'_, FileTabs>,
    id: BrowserId,
    question: QuestionId,
    decision: HostKeyDecision,
) {
    files
        .browsers
        .decide_host_key_question(id, question, decision);
}

#[tauri::command]
pub(super) fn files_cancel(files: State<'_, FileTabs>, id: BrowserId) {
    files.browsers.cancel(id);
}

#[tauri::command]
pub(super) fn files_close(files: State<'_, FileTabs>, id: BrowserId) {
    files.browsers.close(id);
}

/// The host's Files tab closed, whose last browser was `browser`: its
/// browsers close, its transfers are cancelled. The core goes by the browser
/// where the host was renamed, or its id given to another, meanwhile (#463).
/// (Async: the core lets a cancelled upload remove its partial file over
/// the closing connection, on the runtime.)
#[tauri::command]
pub(super) async fn files_close_host(
    window: WebviewWindow,
    files: State<'_, FileTabs>,
    host: HostId,
    browser: BrowserId,
) -> Result<(), String> {
    let owner = calling_window(&window)?;
    files.browsers.close_tab(host.as_str(), owner.0, browser);
    Ok(())
}

/// A transfer's new state, on the channel of the call that added it.
#[derive(Clone, Serialize)]
pub(super) struct TransferUpdate {
    id: TransferId,
    state: TransferState,
}

/// How often a transfer's progress reaches the interface, at most.
const PROGRESS_EVERY: Duration = Duration::from_millis(200);

/// Sends each transfer's states on `on_update` until it ends. The commands
/// adding transfers are async: the engine starts them on the runtime.
pub(super) fn forward(
    added: Vec<(Added, TransferWatch)>,
    on_update: Channel<TransferUpdate>,
) -> Vec<Added> {
    added
        .into_iter()
        .map(|(added, watch)| {
            let id = added.id;
            let channel = on_update.clone();
            tauri::async_runtime::spawn(follow(watch, PROGRESS_EVERY, move |state| {
                channel.send(TransferUpdate { id, state }).is_ok()
            }));
            added
        })
        .collect()
}

/// [`forward`] for one transfer.
fn forward_one(added: (Added, TransferWatch), on_update: Channel<TransferUpdate>) -> Added {
    forward(vec![added], on_update).remove(0)
}

/// [`forward`] for the transfers of a started folder, `watches` in their
/// order.
pub(super) fn forward_folder(
    started: FolderStarted,
    watches: Vec<TransferWatch>,
    on_update: Channel<TransferUpdate>,
) -> FolderStarted {
    let added = started.added.iter().cloned().zip(watches).collect();
    FolderStarted {
        added: forward(added, on_update),
        ..started
    }
}

/// Uploads the local files `paths` into `folder` on the device.
#[tauri::command]
pub(super) async fn files_upload(
    files: State<'_, FileTabs>,
    id: BrowserId,
    folder: String,
    paths: Vec<PathBuf>,
    on_update: Channel<TransferUpdate>,
) -> Result<Vec<Added>, String> {
    let added = files
        .browsers
        .upload(id, &folder, paths)
        .map_err(|error| error.to_string())?;
    Ok(forward(added, on_update))
}

/// Runs `work`, which looks at the local disk (maybe a slow share), on a
/// thread of the blocking pool.
async fn on_browsers<R: Runtime, T: Send + 'static>(
    app: AppHandle<R>,
    work: impl FnOnce(&FileBrowsers) -> T + Send + 'static,
) -> Result<T, String> {
    tauri::async_runtime::spawn_blocking(move || work(&app.state::<FileTabs>().browsers))
        .await
        .map_err(|error| error.to_string())
}

/// Downloads the files `names` in `folder` into the local folder `into`,
/// replacing only the files `replace` (#524).
#[tauri::command]
pub(super) async fn files_download<R: Runtime>(
    app: AppHandle<R>,
    id: BrowserId,
    folder: String,
    names: Vec<String>,
    into: PathBuf,
    replace: Vec<String>,
    on_update: Channel<TransferUpdate>,
) -> Result<Vec<Added>, String> {
    let added = on_browsers(app, move |browsers| {
        browsers.download(id, &folder, names, &into, &replace)
    })
    .await?
    .map_err(|error| error.to_string())?;
    Ok(forward(added, on_update))
}

/// Works out what uploading the local folder `local` into `folder` would
/// do, moving nothing: the counts the user confirms (#165).
#[tauri::command]
pub(super) async fn files_plan_upload_folder(
    files: State<'_, FileTabs>,
    id: BrowserId,
    folder: String,
    local: PathBuf,
) -> Result<FolderPlan, String> {
    files
        .browsers
        .plan_upload_folder(id, &local, &folder)
        .await
        .map_err(|error| error.to_string())
}

/// Works out what downloading the folder `name` of `folder` into the local
/// folder `into` would do, moving nothing (#165).
#[tauri::command]
pub(super) async fn files_plan_download_folder(
    files: State<'_, FileTabs>,
    id: BrowserId,
    folder: String,
    name: String,
    into: PathBuf,
) -> Result<FolderPlan, String> {
    files
        .browsers
        .plan_download_folder(id, &folder, &name, &into)
        .await
        .map_err(|error| error.to_string())
}

/// Drops a folder plan the user did not confirm (#165).
#[tauri::command]
pub(super) fn files_discard_plan(files: State<'_, FileTabs>, plan: PlanId) {
    files.browsers.discard_plan(plan);
}

/// Does what a confirmed folder plan said (#165): the transfers' states
/// arrive on `on_update`.
#[tauri::command]
pub(super) async fn files_start_folder(
    files: State<'_, FileTabs>,
    plan: PlanId,
    anyway: bool,
    on_update: Channel<TransferUpdate>,
) -> Result<FolderStarted, String> {
    let (started, watches) = files
        .browsers
        .start_folder(plan, anyway)
        .await
        .map_err(|error| error.to_string())?;
    Ok(forward_folder(started, watches, on_update))
}

/// Stops a started folder whole: what has not begun never starts (#165).
#[tauri::command]
pub(super) fn files_cancel_folder(files: State<'_, FileTabs>, run: FolderRunId) -> usize {
    files.browsers.cancel_folder(run)
}

/// Waits for every file of a started folder and says how it went (#165).
#[tauri::command]
pub(super) async fn files_folder_summary(
    files: State<'_, FileTabs>,
    run: FolderRunId,
) -> Result<Option<FolderSummary>, String> {
    Ok(files.browsers.folder_summary(run).await)
}

/// Compares the local folder `local` with the device's `folder` and says
/// what would be copied and deleted, moving nothing (#165).
#[tauri::command]
pub(super) async fn files_plan_sync(
    files: State<'_, FileTabs>,
    id: BrowserId,
    folder: String,
    local: PathBuf,
    mode: SyncMode,
    delete: bool,
) -> Result<SyncPlan, String> {
    files
        .browsers
        .plan_sync(id, &local, &folder, mode, delete)
        .await
        .map_err(|error| error.to_string())
}

/// Does what a confirmed comparison said (#165); `delete` is the separate
/// yes to its deletions, `clocks` the one to a warning about the clocks
/// (#359). The copies' states arrive on `on_update`.
#[tauri::command]
pub(super) async fn files_start_sync(
    files: State<'_, FileTabs>,
    plan: PlanId,
    anyway: bool,
    delete: bool,
    clocks: bool,
    on_update: Channel<TransferUpdate>,
) -> Result<FolderStarted, String> {
    let (started, watches) = files
        .browsers
        .start_sync(plan, anyway, delete, clocks)
        .await
        .map_err(|error| error.to_string())?;
    Ok(forward_folder(started, watches, on_update))
}

/// Sends the local file `local` to the device path `remote`.
#[tauri::command]
pub(super) async fn files_send(
    files: State<'_, FileTabs>,
    id: BrowserId,
    local: PathBuf,
    remote: String,
    on_update: Channel<TransferUpdate>,
) -> Result<Added, String> {
    let added = files
        .browsers
        .send(id, local, &remote)
        .map_err(|error| error.to_string())?;
    Ok(forward_one(added, on_update))
}

/// Sends the local file `local` to the device path `remote`, overwriting a
/// file there in place: it failed with `inPlaceOnly` before (#168).
#[tauri::command]
pub(super) async fn files_send_in_place(
    files: State<'_, FileTabs>,
    id: BrowserId,
    local: PathBuf,
    remote: String,
    on_update: Channel<TransferUpdate>,
) -> Result<Added, String> {
    let added = files
        .browsers
        .send_in_place(id, local, &remote)
        .map_err(|error| error.to_string())?;
    Ok(forward_one(added, on_update))
}

/// Sends the local file `local` to the device path `remote` whatever the
/// device says about its free space (#167).
#[tauri::command]
pub(super) async fn files_send_anyway(
    files: State<'_, FileTabs>,
    id: BrowserId,
    local: PathBuf,
    remote: String,
    on_update: Channel<TransferUpdate>,
) -> Result<Added, String> {
    let added = files
        .browsers
        .send_anyway(id, local, &remote)
        .map_err(|error| error.to_string())?;
    Ok(forward_one(added, on_update))
}

/// The free and total space of the folder, where the device says; `None`
/// is unknown (#167).
#[tauri::command]
pub(super) async fn files_space(
    files: State<'_, FileTabs>,
    id: BrowserId,
    folder: String,
) -> Result<Option<Space>, String> {
    files
        .browsers
        .space(id, &folder)
        .await
        .map_err(|error| error.to_string())
}

/// Lists `path` on a device with no SFTP from what its `dir` prints (#689).
#[tauri::command]
pub(super) async fn files_list_by_command(
    files: State<'_, FileTabs>,
    id: BrowserId,
    path: String,
) -> Result<DirAnswer, String> {
    files
        .browsers
        .list_by_command(id, &path)
        .await
        .map_err(|error| error.to_string())
}

/// Opens the text file `path` on the device for editing (#167): its text,
/// how it was written, and the version to tell a change by. Refused, with
/// the reason, for a binary file or one over the limit.
#[tauri::command]
pub(super) async fn files_edit_open(
    files: State<'_, FileTabs>,
    id: BrowserId,
    path: String,
) -> Result<EditOpened, String> {
    files
        .browsers
        .edit_open(id, &path)
        .await
        .map_err(|error| error.to_string())
}

/// Writes the edited `text` back to `path` (#167): through a temporary
/// name and a rename, or directly when `options` say the user agreed to.
#[tauri::command]
pub(super) async fn files_edit_save(
    files: State<'_, FileTabs>,
    id: BrowserId,
    path: String,
    text: String,
    format: EditFormat,
    opened: FileVersion,
    options: SaveOptions,
) -> Result<SaveOutcome, String> {
    files
        .browsers
        .edit_save(id, &path, &text, &format, &opened, options)
        .await
        .map_err(|error| error.to_string())
}

/// Fetches the device path `remote` into the local folder `into`, replacing
/// a file there only when `replace` (#524).
#[tauri::command]
pub(super) async fn files_fetch<R: Runtime>(
    app: AppHandle<R>,
    id: BrowserId,
    remote: String,
    into: PathBuf,
    replace: bool,
    on_update: Channel<TransferUpdate>,
) -> Result<Added, String> {
    let added = on_browsers(app, move |browsers| {
        browsers.fetch(id, &remote, &into, replace)
    })
    .await?
    .map_err(|error| error.to_string())?;
    Ok(forward_one(added, on_update))
}

/// Which of `names` are already in `folder` on the device (none over SCP).
#[tauri::command]
pub(super) async fn files_present(
    files: State<'_, FileTabs>,
    id: BrowserId,
    folder: String,
    names: Vec<String>,
) -> Result<Vec<String>, String> {
    files
        .browsers
        .present(id, &folder, names)
        .await
        .map_err(|error| error.to_string())
}

/// Which of `names` a download into the local folder `folder` would replace.
#[tauri::command]
pub(super) async fn files_existing_locally<R: Runtime>(
    app: AppHandle<R>,
    folder: PathBuf,
    names: Vec<String>,
) -> Result<Vec<String>, String> {
    on_browsers(app, move |browsers| {
        browsers.existing_locally(&folder, &names)
    })
    .await
}

/// The local pane's folder `path`, typed while `folder` was shown ("" =
/// `folder` again); with no `folder` it starts in the home folder (#167).
#[tauri::command]
pub(super) async fn files_list_local(
    folder: Option<PathBuf>,
    path: String,
) -> Result<LocalListing, String> {
    // Off the command thread: a dead network drive or a huge folder may
    // take long to answer.
    tauri::async_runtime::spawn_blocking(move || {
        let folder = folder.unwrap_or_else(local_start);
        list_local(&folder, &path).map_err(|error| error.to_string())
    })
    .await
    .map_err(|error| error.to_string())?
}

/// The tops of this computer's folders (drives on Windows), for the local
/// pane (#167).
#[tauri::command]
pub(super) async fn files_local_roots() -> Vec<String> {
    // Probing drive letters can wait on a disconnected network drive.
    tauri::async_runtime::spawn_blocking(local_roots)
        .await
        .unwrap_or_default()
}

/// Compares the partial file a failed or cancelled transfer kept with the
/// device's side, moving no byte: the answer the user is asked about before
/// `files_resume` (#164).
#[tauri::command]
pub(super) async fn files_check_resume(
    files: State<'_, FileTabs>,
    transfer: TransferId,
) -> Result<ResumeOffer, String> {
    files
        .browsers
        .check_resume(transfer)
        .await
        .map_err(|error| error.to_string())
}

/// Goes on with a failed or cancelled transfer from the partial file it
/// kept (#164).
#[tauri::command]
pub(super) async fn files_resume(
    files: State<'_, FileTabs>,
    transfer: TransferId,
    on_update: Channel<TransferUpdate>,
) -> Result<Added, String> {
    let added = files
        .browsers
        .resume(transfer)
        .map_err(|error| error.to_string())?;
    Ok(forward_one(added, on_update))
}

/// As `files_resume`, whatever the device says about its free space (#167).
#[tauri::command]
pub(super) async fn files_resume_anyway(
    files: State<'_, FileTabs>,
    transfer: TransferId,
    on_update: Channel<TransferUpdate>,
) -> Result<Added, String> {
    let added = files
        .browsers
        .resume_anyway(transfer)
        .map_err(|error| error.to_string())?;
    Ok(forward_one(added, on_update))
}

#[tauri::command]
pub(super) fn files_cancel_transfer(files: State<'_, FileTabs>, transfer: TransferId) -> bool {
    files.browsers.cancel_transfer(transfer)
}

/// `path` as typed in the path box while `folder` was shown.
#[tauri::command]
pub(super) async fn files_list(
    files: State<'_, FileTabs>,
    id: BrowserId,
    folder: String,
    path: String,
) -> Result<Listing, String> {
    files
        .browsers
        .list(id, &folder, &path)
        .await
        .map_err(|error| error.to_string())
}

#[tauri::command]
pub(super) async fn files_rename(
    files: State<'_, FileTabs>,
    id: BrowserId,
    folder: String,
    from: String,
    to: String,
) -> Result<Listing, String> {
    files
        .browsers
        .rename(id, &folder, &from, &to)
        .await
        .map_err(|error| error.to_string())
}

/// The permissions of `name` in `folder` on the device (#167): its mode,
/// owner and group. Over SCP it says there is no SFTP.
#[tauri::command]
pub(super) async fn files_permissions(
    files: State<'_, FileTabs>,
    id: BrowserId,
    folder: String,
    name: String,
) -> Result<Permissions, String> {
    files
        .browsers
        .permissions(id, &folder, &name)
        .await
        .map_err(|error| error.to_string())
}

/// Sets the mode of `name` in `folder` on the device (#167) and gives what
/// the device holds afterwards.
#[tauri::command]
pub(super) async fn files_set_permissions(
    files: State<'_, FileTabs>,
    id: BrowserId,
    folder: String,
    name: String,
    mode: u32,
) -> Result<Permissions, String> {
    files
        .browsers
        .set_permissions(id, &folder, &name, mode)
        .await
        .map_err(|error| error.to_string())
}

/// Whether the SFTP transfers this browser adds from now on keep the files'
/// modification time (#167).
#[tauri::command]
pub(super) fn files_set_keep_times(files: State<'_, FileTabs>, id: BrowserId, keep: bool) {
    files.browsers.set_keep_times(id, keep);
}

/// How many transfers this browser's host runs at once now (#167).
#[tauri::command]
pub(super) fn files_parallel(files: State<'_, FileTabs>, id: BrowserId) -> usize {
    files.browsers.parallel(id)
}

/// Sets how many transfers this browser's host runs at once, 1 to 8 (#167).
#[tauri::command]
pub(super) fn files_set_parallel(files: State<'_, FileTabs>, id: BrowserId, count: usize) {
    files.browsers.set_parallel(id, count);
}

/// Whether the SCP transfers this browser adds from now on send `-p` to
/// keep the files' modification time (#167). Off unless the user turned it
/// on: a device's `scp` may refuse the flag.
#[tauri::command]
pub(super) fn files_set_keep_times_scp(files: State<'_, FileTabs>, id: BrowserId, keep: bool) {
    files.browsers.set_keep_times_scp(id, keep);
}

#[tauri::command]
pub(super) async fn files_delete(
    files: State<'_, FileTabs>,
    id: BrowserId,
    folder: String,
    name: String,
    kind: EntryKind,
) -> Result<Listing, String> {
    files
        .browsers
        .delete(id, &folder, &name, kind)
        .await
        .map_err(|error| error.to_string())
}

#[tauri::command]
pub(super) async fn files_make_folder(
    files: State<'_, FileTabs>,
    id: BrowserId,
    folder: String,
    name: String,
) -> Result<Listing, String> {
    files
        .browsers
        .make_folder(id, &folder, &name)
        .await
        .map_err(|error| error.to_string())
}
