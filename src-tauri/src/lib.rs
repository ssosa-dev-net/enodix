//! The Tauri shell: a thin adapter that exposes `enodix-core` to the
//! interface. No behaviour lives here; it only translates between the
//! interface's messages and the core's workspace and session interfaces.

use std::cell::Cell;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicU64;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use enodix_core::activity::{ActivityEntry, ActivityLog};
use enodix_core::app_state::{resolved_path, same_folder, AppState, KnownWorkspace};
use enodix_core::approvals::{Approvals, SavedPlatform};
use enodix_core::configs::{
    BackedUpHost, ConfigSearch, ConfigSearchResults, ConfigStore, ConfigVersion, HostComparison,
    MaskRules,
};
use enodix_core::credentials::{
    prepare_workspace, vault_file, vault_offer_file, vault_record_file, ActiveStore, AddressChange,
    AddressChanges, AgentAccess, AgentDecision, AgentQuestion, AgentRequest, AgentServer,
    FolderAccess, FolderKeychain, HostLogin, KeychainStore, LoginChoice, LoginPlaces, ManagedDraft,
    MemoryStore, Moment, OlderVaultFile, OtherLogins, ProfileDraft, ProfileError, ProfileSummary,
    Profiles, SecretLookups, SecretPrograms, Secrets, UndecidedLogin, VaultError, VaultLocker,
    VaultStatus,
};
use enodix_core::data_folders;
use enodix_core::diff::DiffLine;
use enodix_core::enrich::{self, EnrichPreview, EnrichReport};
use enodix_core::highlight::{HighlightRule, Highlighter, ListedRule, Span};
use enodix_core::history::{self, LeftHistory};
use enodix_core::import::csv::{
    suggest_mapping, ColumnTarget, CsvImport, CsvTable, ExistingProfile, ImportPreview,
    ImportSetting, ProfileChoice, Separator,
};
use enodix_core::import::mobaxterm::MobaXterm;
use enodix_core::import::nornir::{GroupFolder, NornirImport, NornirInventory, NornirPreview};
use enodix_core::import::putty::Putty;
use enodix_core::import::securecrt::SecureCrt;
use enodix_core::import::sessions::{Session, SessionImport, SessionPreview};
use enodix_core::import::ssh_config::{SshConfig, SshConfigImport, SshConfigPreview};
use enodix_core::import::ImportReport;
use enodix_core::job::results::by_age::KnownJobs;
use enodix_core::job::results::{OutputRef, RunList, RunStore, SearchHit, StoredRun};
use enodix_core::job::{
    self, GuardAnswer, JobEvent, JobOptions, JobPlan, JobSettings, JobStep, JobTarget, KeptPlan,
    KeptPlans, LiveJob, LiveJobs, LoginBackup, LoginBackupDecision, LoginBackupGate,
    LoginBackupOutcome, NewLiveJob, PlanId, RunningJobs,
};
use enodix_core::known_hosts::KnownHosts;
use enodix_core::layout::{
    InputOrigin, LayoutError, LayoutStore, Offered, PaneId, Released, RestoredTab, SavedTab, Split,
    TabId, View, WindowId, WindowView, Windows,
};
use enodix_core::logging::{
    approve_suggestion, check_logs_and_runs, choose_root, finish_with_the_app, read_copy_settings,
    wait_until_recorded, ActionRecord, LogCheck, LogCopies, LogCopyStatus, LogFolder,
    LogNameTemplate, LogRoot, Migrated, SessionLog, DEFAULT_TEMPLATE, FIELDS,
};
use enodix_core::paste::{
    confirm_joining, is_mouse_report, is_typing, GatedGroupPastePlan, GatedPastePlan, PasteGate,
    PasteRefused, PasteSafety, PasteToken, SessionNow,
};
use enodix_core::platform::{ListedPlatform, PlatformDefinition, PlatformName};
use enodix_core::preferences::{FontZoom, Preferences, Theme};
use enodix_core::private;
use enodix_core::quick::{
    quick_ssh_target, quick_telnet_target, QuickHost, QuickLogin, QuickSsh, QuickTelnet,
};
use enodix_core::schedule;
use enodix_core::script_sessions::ScriptSessions;
use enodix_core::session::{
    list_agent_keys, local_environment, local_shell_for, local_shells, local_start_folder,
    system_ssh_target_asking, AgentApprovals, AgentForwardingDecision, AgentForwardingQuestion,
    AlgorithmKind, AlgorithmLists, AutoReconnects, Consumer, ConsumerGone, ConsumerKey,
    ForwardConnections, ForwardStatus, HostKeyDecision, HostKeyQuestion, HostOwnForwards,
    HostSession, HostWay, LoginAnswered, LoginMethods, LoginPrompt, NegotiatedAlgorithms,
    OpenOptions, OutputOptions, OwnForwards, OwnShell, OwnTarget, QuestionId, ReconnectRefused,
    Reconnection, RemoteForwardApprovals, RemoteForwardDecision, RemoteForwardQuestion,
    SerialParameters, SerialPortInfo, SerialPorts, SerialTarget, SessionEvent, SessionId,
    SessionManager, SessionRecord, SessionRecords, SessionRelays, SessionState, SessionTarget,
    SshAgent, TerminalSize, TerminalType, TransferDirection, TransferRequest, TransferStatus,
    Transport, TypedLogin, WhenConnected, SYSTEM_SSH_WARNING,
};
use enodix_core::session::{BreakPlan, BreakQuestion, JumpUse, SharedJumps};
use enodix_core::steps::{Recordings, StepRuns};
use enodix_core::template::Variables;
use enodix_core::update::{InstallKind, UpdateChecker, UpdateSource, UpdateStatus};
use enodix_core::workspace::{
    checked_forwards, folder_kind, workspace_id_at, ConnectPlan, EditError, EffectiveSettings,
    EntryNow, ExpandError, FilterView, Folder, FolderContents, FolderDeletion, FolderKind,
    ForwardSetting, Host, HostButton, HostFailure, HostId, HostMove, HostSelection, HostWebLink,
    HostsDeleted, LostComments, MadeFor, Moved, NotItsWorkspace, Problem, Protocol, ResolvedHost,
    Role, SavedFilter, SavedJob, SearchResults, SettingEdit, SettingPlan, SettingWritten, Settings,
    Snippet, Unavailable, WatchOptions, Workspace, WorkspaceWatcher, WORKSPACE_FILE,
};
use serde::{Deserialize, Serialize};
use tauri::ipc::{Channel, InvokeResponseBody};
use tauri::{Emitter, Manager, State, WebviewUrl, WebviewWindowBuilder};
use tauri_plugin_opener::OpenerExt;

/// The runtime the shell runs on: the system's webview, or, in the shell's
/// own tests, Tauri's mock runtime (#70): every command and channel as the
/// app has them, with no window on screen and no webview.
#[cfg(not(test))]
pub(crate) type Runtime = tauri::Wry;
#[cfg(test)]
pub(crate) type Runtime = tauri::test::MockRuntime;
pub(crate) type AppHandle = tauri::AppHandle<Runtime>;
pub(crate) type WebviewWindow = tauri::WebviewWindow<Runtime>;

mod approvals;
mod computer_lock;
mod files;
mod forwards;
mod ftp;
mod group;
mod in_order;
mod jumps;
mod page_watch;
mod paste_wait;
mod policy;
mod python;
mod recording;
mod schedules;
mod scripts;
mod secret_managers;
mod serve;
mod session_windows;
mod sftp;
mod steps;
#[cfg(test)]
mod tests;
mod tftp;

use in_order::InOrder;

/// What the app takes from its environment and command line (#98): the
/// core decides which variables a run honours (`enodix_core::launch`).
use enodix_core::launch::{Launch, CREDENTIAL_STORE_VARIABLE, DATA_DIR_VARIABLE};

/// What every window's WebView2 is started with (#115). wry's own defaults
/// (no mini menu, no PDF menu, no SmartScreen, sound without a click),
/// which giving any arguments replaces, and three more: left to itself
/// WebView2 fetches Edge's configuration from `config.edge.skype.com` (with
/// a client id, the OS version and the install date), looks the name
/// `wpad` up for a proxy script and, a minute in, asks
/// `edge.microsoft.com` for component updates and downloads them. The page
/// is the app's own and never leaves the computer, so it needs no
/// background networking, no proxy and no components. The nine features
/// after wry's three are Edge's sign-in with the Windows account (#135):
/// on a computer signed in to a Microsoft account the engine's sign-in
/// library (OneAuth) otherwise fetches that account's profile from
/// Microsoft's Office servers a few seconds after a start; see
/// docs/trust.md. Every window must use the same arguments: WebView2
/// refuses another set for the same data folder.
pub(crate) const WEBVIEW_ARGUMENTS: &str = "--disable-features=msWebOOUI,msPdfOOUI,msSmartScreenProtection,msOneAuthWAM,msForceOneAuthWAM,msOneAuthIDHRD,msLoadOneAuthInBackground,msImplicitSignin,msImplicitSignInNetworkRetry,msM365LinksImplicitSignin,msSeamlessWebToBrowserSignIn,msEnableWebToBrowserSignIn --autoplay-policy=no-user-gesture-required --disable-background-networking --no-proxy-server --disable-component-update";

/// The app's pages and its commands are addressed to the engine as
/// `https://tauri.localhost` and `https://ipc.localhost`, never `http://`
/// (#142). WebView2 answers both itself, but a command in flight when its
/// window closes or reloads is let through to the network once the window
/// is gone: over `http://` it reached port 80 of this computer in clear,
/// where another program (or another user's, on a shared computer) can
/// listen. Over `https://` whoever listens on port 443 gets a TLS greeting
/// and, having no certificate the engine trusts for the name, nothing more.
/// Every window must be built with it: a window on `http://` could not use
/// what the others stored, and its commands would go in clear.
pub(crate) const HTTPS_SCHEME: bool = true;

/// The event that brings the interface the workspace after changes made
/// outside the app.
const WORKSPACE_CHANGED_EVENT: &str = "workspace-changed";

/// The event that brings every window the preferences once changed.
const PREFERENCES_CHANGED_EVENT: &str = "preferences-changed";

/// The event that brings every window a job that has just started (its
/// record, `LiveJob`).
const JOB_STARTED_EVENT: &str = "job-started";

/// The event that tells every window how many job runs were deleted by age
/// (#510): the lists of runs are read again.
const RUNS_DELETED_EVENT: &str = "runs-deleted";

/// The event that brings every window a job's event, numbered
/// (`JobBroadcast`).
const JOB_EVENT: &str = "job-event";

/// The event that asks the main window to show a run docked back from its
/// own window (the run id).
const DOCK_RUN_EVENT: &str = "dock-run";

/// The event that asks the main window to show a host's config history
/// docked back from its own window (the host id).
const DOCK_CONFIGS_EVENT: &str = "dock-configs";

/// The event that asks the main window to open a backup of a host (the
/// host id), from a config history in a window of its own.
const BACK_UP_HOST_EVENT: &str = "back-up-host";

/// The event that tells every window a backup on login kept or checked a
/// configuration (a job's backups arrive as `job-event`s).
const CONFIG_SAVED_EVENT: &str = "config-saved";
/// Told to every window when a session's port forwards change (#21): its
/// header marker and the list of open forwards ask again.
const FORWARDS_CHANGED_EVENT: &str = "forwards-changed";
/// Told to every window when the core changed a profile on its own, as a
/// session saving a key's passphrase in it (#121): the Credentials view
/// asks for the profiles again.
const PROFILES_CHANGED_EVENT: &str = "profiles-changed";
/// The vault was locked or unlocked (#96), or another copy of the app turned
/// it on or off (#520), sent to every window with its status now.
const VAULT_CHANGED_EVENT: &str = "vault-changed";
/// How often the idle lock (#96) looks whether it is time.
const IDLE_LOCK_CHECK: std::time::Duration = std::time::Duration::from_secs(10);
/// Told to every window as an XMODEM, YMODEM or ZMODEM transfer on a
/// session moves (#47, #135), with the session's id and the transfer's status:
/// the window showing the session updates its progress card.
const TRANSFER_EVENT: &str = "session-transfer";
/// Told to every window when a device's ZMODEM `sz` or `rz` announced
/// itself on a session (#135), with the session's id and the direction the
/// app would take: the window showing it offers the transfer. A `null`
/// direction says the offer closed by itself (the device's program is
/// over): the window drops it.
const ZMODEM_OFFER_EVENT: &str = "session-zmodem-offer";
/// Told to every window when a telnet or serial session answered a login
/// question of its device from the credential profile (#131), with the
/// session's id and what was answered (never the secret): the window
/// showing it says so in its header.
const LOGIN_ANSWERED_EVENT: &str = "session-login-answered";

/// A login answered, as [`LOGIN_ANSWERED_EVENT`] carries it.
#[derive(Clone, Serialize)]
struct LoginAnsweredMessage {
    id: u64,
    answered: LoginAnswered,
}

/// A transfer's progress, as [`TRANSFER_EVENT`] carries it.
#[derive(Clone, Serialize)]
struct TransferMessage {
    id: u64,
    status: TransferStatus,
}

/// A ZMODEM offer, as [`ZMODEM_OFFER_EVENT`] carries it.
#[derive(Clone, Serialize)]
struct ZmodemOfferMessage {
    id: u64,
    /// `None` once the offer closed.
    direction: Option<TransferDirection>,
}

/// The main window's label; a detached run window's is this prefix and
/// the run id; a detached config history's is its prefix and the host id
/// in hex (a label takes no `.`).
const MAIN_WINDOW: &str = "main";
const RUN_WINDOW_PREFIX: &str = "run-";
const CONFIG_WINDOW_PREFIX: &str = "config-";

/// The credential agent, kept for as long as the app runs.
struct CredentialAgent(#[allow(dead_code)] Option<AgentServer>);

/// Who the credential agent answers (#95): the open workspace, and each
/// script job with its own token. Kept even when the agent did not start.
struct AgentRequests(Arc<AgentAccess>);

/// Sent to every window for each request the credential agent was asked
/// (an [`AgentRequest`]): one from outside a job is shown as a notice.
const AGENT_REQUEST_EVENT: &str = "credential-agent-request";

/// Sent to the main window for each question about a program outside every
/// job (an [`AgentQuestion`]), answered by `credential_agent_answer`.
const AGENT_QUESTION_EVENT: &str = "credential-agent-question";

/// Sent to the main window with a question's id when it closed unanswered
/// (its time passed): the window takes it away.
const AGENT_QUESTION_CLOSED_EVENT: &str = "credential-agent-question-closed";

/// Tells the agent which workspace a program outside a job is answered
/// for: the open one's credential scope, if its folder may use the profiles
/// stored under it (#93); else none.
fn answer_for(app: &AppHandle, workspace: &Workspace, places: &LoginPlaces) {
    if let Some(requests) = app.try_state::<AgentRequests>() {
        if places.folder_access(workspace).approved() {
            requests.0.set_open_workspaces([workspace]);
        } else {
            requests.0.set_open_workspaces([]);
        }
    }
}

/// Where app-level state lives, the open workspace, and where credential
/// profiles are kept.
struct Shell {
    /// What the user approved on this computer of what a workspace sends
    /// out of sight (#89): platform definitions, backups on login.
    approvals: Approvals,
    /// Where each host's stored login last went, and the folders each
    /// workspace identifier may use its stored profiles at (#93).
    places: LoginPlaces,
    data_folder: PathBuf,
    /// The layouts kept for the next start and the ones saved by name (#104).
    layouts: LayoutStore,
    /// Held while `state.yaml` is read, changed and written back.
    app_state: Mutex<()>,
    /// Where session logs go: per user, outside every workspace. The
    /// app's own folder; [`Shell::log_folder`] is what applies now (the
    /// user's folder and file name template, a workspace's approved
    /// suggestion).
    logs: LogFolder,
    /// The log folder and file name template of the preferences (#151),
    /// as last saved.
    log_preferences: Mutex<(String, String)>,
    /// Where else logs are copied (#154): the user's choice on this
    /// computer, never a workspace's.
    log_copies: LogCopies,
    /// Records what is sent to devices outside a session's log, in the
    /// record of the logs (#495). It is told the log folder of the
    /// preferences and the open workspace as they change.
    actions: ActionRecord,
    /// The keychain, or the vault once its file exists (locked until the
    /// interface's unlock screen unlocks it).
    credentials: Arc<ActiveStore>,
    /// Who is asked for the secrets a profile keeps in a secret manager
    /// (#177).
    secret_lookups: SecretLookups,
    /// The connections to jump hosts its sessions share (#125).
    jumps: SharedJumps,
    /// Which sessions reconnect by themselves, and their tries (#24).
    reconnects: AutoReconnects,
    /// What the interface shows of it is made with [`Shell::view`].
    workspace: OpenWorkspace,
    /// What the user answered for the next edit ([`comments_let_go`]).
    comments_let_go: Mutex<Option<CommentsLetGo>>,
    /// Reports changes to the open workspace's files; replaced with it.
    watcher: Mutex<Option<WorkspaceWatcher>>,
}

impl Shell {
    /// The credential profiles of `workspace`, checked against where their
    /// logins went before and the folders approved for them (#93). Locks
    /// nothing.
    fn profiles<'a>(&'a self, workspace: &'a Workspace) -> Profiles<'a> {
        self.profiles_apart(workspace)
            .with_shared_jumps(&self.jumps)
    }

    /// The same for what another process will run (a schedule): it has no
    /// share in this app's connections to jump hosts (#125).
    fn profiles_apart<'a>(&'a self, workspace: &'a Workspace) -> Profiles<'a> {
        Profiles::new(&*self.credentials, workspace)
            .with_places(self.places.clone())
            .with_approvals(self.approvals.clone())
            .with_secret_lookups(&self.secret_lookups)
    }

    /// The open workspace as the last finished change left it (#494). It
    /// never waits for one under way, whose writes may take long on a file
    /// server, so the window's own thread may ask; what is read stays as it
    /// is, whatever changes meanwhile.
    ///
    /// Not while holding it ([`Shell::hold_workspace`]): that would read it
    /// as it was before the change.
    fn workspace(&self) -> WorkspaceNow {
        debug_assert!(
            !HOLDING_WORKSPACE.get(),
            "the workspace was read on the thread that holds it: as it was before the change"
        );
        WorkspaceNow(self.workspace.shown().clone())
    }

    /// The open workspace, held until the guard is dropped: to change it, or
    /// so that no change comes in between. What was changed is what
    /// [`Shell::workspace`] reads once it is let go.
    ///
    /// This waits for a change under way, so never on the window's own
    /// thread: a command that holds it runs in order (`in_order.rs`) or on
    /// the blocking pool ([`off_main`]). Never call anything that takes or
    /// reads it while holding it: a second hold never returns (0.8.0's system
    /// ssh tab). The shell's tests check both (`src/tests/workspace_lock.rs`,
    /// `src/tests/in_order.rs`), and a debug build panics on such a second
    /// hold rather than hang (#70).
    fn hold_workspace(&self) -> WorkspaceGuard<'_> {
        debug_assert!(
            !HOLDING_WORKSPACE.get(),
            "the workspace was locked again on the thread that holds it: the lock would never return"
        );
        let held = self
            .workspace
            .changing
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        HOLDING_WORKSPACE.set(true);
        WorkspaceGuard {
            held,
            changed: false,
            shell: self,
        }
    }

    /// The log folder for sessions of `workspace` (none: a quick connection
    /// with no workspace open): the user's folder, else the one the
    /// workspace suggests that the user approved, else the app's own, with
    /// the user's file name template. Takes no workspace lock, so it may be
    /// called under one.
    fn log_folder(&self, workspace: Option<&Workspace>) -> LogFolder {
        let (folder, name) = self
            .log_preferences
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        let template = LogNameTemplate::parse(&name).unwrap_or_default();
        self.logs
            .clone()
            .with_chosen_root(&folder, workspace, &self.approvals)
            .with_name_template(template)
            // A workspace's log retention deletes only once approved (#357).
            .with_approvals(self.approvals.clone())
    }

    /// Copies the logs where `preferences` say (#154), from the app's own
    /// folder and the user's, and what is not copied yet; or why it cannot.
    fn copy_logs(&self, preferences: &Preferences) -> Result<(), String> {
        let own = self.logs.clone();
        let chosen = own
            .clone()
            .with_chosen_root(&preferences.log_folder, None, &self.approvals);
        let (folder, syslog) = read_copy_settings(
            chosen.root(),
            &preferences.log_copy_folder,
            &preferences.log_syslog,
        )
        .inspect_err(|_| self.log_copies.set(None, None))?;
        self.log_copies.set(folder, syslog);
        own.catch_up_copies();
        chosen.catch_up_copies();
        Ok(())
    }

    /// Moves the logs `workspace` wrote before logs were kept apart by
    /// workspace id (#151) to its folder now, unless another workspace
    /// known here has a folder of the same name (whose they are cannot be
    /// told). What is left, and why, is said on stderr.
    fn migrate_logs(&self, workspace: &Workspace) {
        let others: Vec<PathBuf> = {
            let _held = self
                .app_state
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            AppState::load(&self.data_folder)
                .known_workspaces(None)
                .into_iter()
                .map(|known| known.path)
                .filter(|path| !same_folder(path, workspace.root()))
                .collect()
        };
        // Both folders the logs could be in: the app's own, and the user's
        // choice.
        let mut folders = vec![self.log_folder(Some(workspace))];
        let own = self.logs.clone();
        if folders[0].root() != own.root() {
            folders.push(own);
        }
        for logs in folders {
            // The folder this workspace suggests may have some to copy.
            logs.catch_up_copies();
            match logs.migrate_workspace_logs(workspace, &others) {
                Migrated::Nothing | Migrated::Moved { .. } => {}
                Migrated::Shared { folder } => eprintln!(
                    "the logs in {} may belong to more than one workspace (their folders share the name), so they stay; move them by hand into the folder of the one they belong to",
                    folder.display()
                ),
                Migrated::Left { from, files, reason } => eprintln!(
                    "{files} log file(s) stay in {}: {reason}",
                    from.display()
                ),
            }
        }
    }

    /// Makes `workspace` the open one and watches its folder, so that
    /// changes from outside (a git pull, an editor) reach the interface.
    fn open(&self, app: &AppHandle, mut workspace: Workspace) -> WorkspaceView {
        // Its profiles are kept under its own identifier (written to the
        // folder if it has none yet). Without one they stay under its path;
        // the interface shows why with the files that could not be loaded.
        let unprepared = prepare_workspace(&*self.credentials, &mut workspace).err();
        // Moving old logs may touch a share: after the open, off its path.
        let for_logs = workspace.clone();
        // Hosts whose config history changed folder (#127) get theirs
        // before anything reads it; what stays is said on stderr.
        let claimed = app
            .try_state::<Configs>()
            .map(|configs| configs.0.claim_history(&workspace))
            .unwrap_or_default();
        let root = workspace.root().to_path_buf();
        // The first folder its identifier is seen at may use its profiles;
        // another asks (#93).
        let approved = match self.places.note_folder(&workspace) {
            Ok(access) => access.approved(),
            Err(error) => {
                eprintln!("cannot keep the workspace's folder: {error}");
                self.places.folder_access(&workspace).approved()
            }
        };
        // A workspace opened here for the first time is taken as it is; a
        // host added to it outside the app asks before a stored login
        // goes to it (#343). Not from a folder not approved for its
        // identifier: its hosts are taken once it is.
        if approved {
            if let Err(error) = self.places.note_hosts(&workspace) {
                eprintln!("cannot keep the workspace's hosts: {error}");
            }
        }
        answer_for(app, &workspace, &self.places);
        let before = self.hold_workspace().replace(workspace);
        // Another's connections to jump hosts take nothing new (#125).
        if let Some(before) = before
            .as_ref()
            .as_ref()
            .filter(|before| !same_folder(before.root(), &root))
        {
            self.jumps.workspace_closed(before.root());
        }
        {
            let app = app.clone();
            tauri::async_runtime::spawn_blocking(move || {
                app.state::<Shell>().migrate_logs(&for_logs);
            });
        }
        delete_old_runs(app);
        // The plans on screen were the other workspace's (#121).
        if let Some(plans) = app.try_state::<JobPlans>() {
            plans.lock().clear();
        }
        let app = app.clone();
        let watched = root.clone();
        // A test run leaves nothing in the user's own recycle bin.
        let recycle_bin = !app.state::<TestRun>().smoke;
        let watcher = WorkspaceWatcher::start(&root, WatchOptions::default(), move |changes| {
            app.state::<Shell>()
                .reload_from_disk(&app, &watched, &changes.files);
        });
        let watcher = watcher
            .inspect_err(|error| eprintln!("changes from outside will not show: {error}"))
            .ok();
        let unwatched = watcher.is_none();
        // The previous watcher stops here.
        *self.watcher.lock().unwrap_or_else(PoisonError::into_inner) = watcher;

        let mut guard = self.hold_workspace();
        let workspace = guard.as_mut().expect("the workspace was just opened");
        // Without a watcher, a save reads every change from outside itself.
        workspace.set_unwatched(unwatched);
        workspace.set_recycle_bin(recycle_bin);
        // What changed between loading and watching would otherwise only
        // show with the next change.
        if let Err(error) = workspace.refresh() {
            eprintln!("cannot reload the workspace: {error}");
        }
        let mut view = self.view(workspace);
        if let Some(error) = unprepared {
            view.problems.push(Problem {
                file: WORKSPACE_FILE.into(),
                message: error.to_string(),
            });
        }
        for shared in &claimed.shared {
            eprintln!("{shared}");
        }
        for (host, message) in &claimed.left {
            eprintln!("{host}: {message}");
        }
        view
    }

    /// Refuses to open a workspace while the vault is locked: its profiles
    /// could not be prepared. The interface unlocks first.
    fn refuse_if_locked(&self) -> Result<(), String> {
        if self.credentials.status() == VaultStatus::Locked {
            return Err(VaultError::Locked.to_string());
        }
        Ok(())
    }

    /// Changes the app state kept in the data folder.
    fn update_state<T>(&self, change: impl FnOnce(&mut AppState) -> T) -> std::io::Result<T> {
        let _held = self
            .app_state
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let mut state = AppState::load(&self.data_folder);
        let result = change(&mut state);
        state.save(&self.data_folder)?;
        Ok(result)
    }

    /// The known workspaces, marking the open one.
    fn known_workspaces(&self) -> Vec<KnownWorkspace> {
        let open = self.workspace().as_ref().map(|w| w.root().to_path_buf());
        let _held = self
            .app_state
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        AppState::load(&self.data_folder).known_workspaces(open.as_deref())
    }

    /// Makes `workspace` the open one and adds it to the known workspaces
    /// (at the top), to reopen on the next launch.
    fn open_and_remember(
        &self,
        app: &AppHandle,
        workspace: Workspace,
    ) -> Result<WorkspaceView, String> {
        let path = workspace.root().to_path_buf();
        let view = self.open(app, workspace);
        self.update_state(|state| state.remember(&path))
            .map_err(|error| {
                format!("the workspace opened, but could not be remembered: {error}")
            })?;
        Ok(view)
    }

    /// Reloads the workspace at `root`, if it is still the open one, and
    /// sends it to the interface if anything differs (or it can no longer
    /// be reached, or is another workspace now). The app's own edits are
    /// already loaded, so they send nothing; a batch of `changed` files that
    /// is only a host the app just saved, as it is loaded, is not even read
    /// again in full (`Workspace::has_read`, #146).
    ///
    /// The folder is loaded without holding the workspace (20 000 hosts
    /// take seconds, during which every workspace command would wait);
    /// only taking it is done holding it. A load that an edit overtook
    /// meanwhile is dropped, and loaded again if that edit did not read the
    /// changes noted (`Workspace::awaits_reload`).
    fn reload_from_disk(&self, app: &AppHandle, root: &std::path::Path, changed: &[String]) {
        let mut revision = {
            let mut guard = self.hold_workspace();
            // Asked before it is taken to be changed, which copies it: this
            // runs after each of the app's own saves.
            if guard
                .as_ref()
                .is_none_or(|w| w.root() != root || w.has_read(changed))
            {
                return;
            }
            let Some(workspace) = guard.as_mut() else {
                return;
            };
            workspace.expect_reload();
            workspace.revision()
        };
        let (mut guard, fresh) = loop {
            let fresh = Workspace::open(root);
            let guard = self.hold_workspace();
            let Some(workspace) = guard.as_ref().filter(|w| w.root() == root) else {
                return;
            };
            if workspace.revision() == revision {
                break (guard, fresh);
            }
            // An edit came first. It read the changes noted unless it only
            // took in its own file; then they are loaded again.
            if !workspace.awaits_reload() {
                return;
            }
            revision = workspace.revision();
        };
        let workspace = guard.as_mut().expect("checked just above");
        let result = workspace.refresh_with(fresh);
        // Its id may have changed with `_workspace.yaml`: one never seen
        // here is noted at this folder, one approved elsewhere asks (#93).
        let approved = match self.places.note_folder(workspace) {
            Ok(access) => access.approved(),
            Err(error) => {
                eprintln!("cannot keep the workspace's folder: {error}");
                self.places.folder_access(workspace).approved()
            }
        };
        // Only a workspace opened here for the first time takes its hosts
        // as they are; this reload's new hosts are not seen (#343).
        if approved {
            if let Err(error) = self.places.note_hosts(workspace) {
                eprintln!("cannot keep the workspace's hosts: {error}");
            }
        }
        answer_for(app, workspace, &self.places);
        let view = (workspace.revision() != revision).then(|| self.view(workspace));
        let unreachable = matches!(
            workspace.unavailable(),
            Some(Unavailable::Unreachable { .. })
        );
        drop(guard);
        if let Some(view) = view {
            if let Err(error) = app.emit(WORKSPACE_CHANGED_EVENT, view) {
                eprintln!("cannot send the reloaded workspace: {error}");
            }
        }
        if let Err(error) = result {
            eprintln!("cannot reload the workspace: {error}");
        }
        // Its system watch may have ended unseen (a network share's
        // connection dropped): watched anew once it is back.
        if unreachable {
            if let Some(watcher) = self
                .watcher
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .as_ref()
            {
                watcher.check_again();
            }
        }
    }
}

/// The open workspace (#494): as whoever changes it holds it, and as
/// everything else reads it meanwhile. The two are one until a change
/// begins, which is made on a copy.
#[derive(Default)]
struct OpenWorkspace {
    /// Held during a change, however long its writes take.
    changing: Mutex<Arc<Option<Workspace>>>,
    /// As the last finished change left it; held only to copy the `Arc`.
    shown: Mutex<Arc<Option<Workspace>>>,
}

impl OpenWorkspace {
    fn shown(&self) -> MutexGuard<'_, Arc<Option<Workspace>>> {
        self.shown.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// The open workspace as it was when it was read: what
/// [`Shell::workspace`] gives.
struct WorkspaceNow(Arc<Option<Workspace>>);

impl std::ops::Deref for WorkspaceNow {
    type Target = Option<Workspace>;

    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

thread_local! {
    /// Whether this thread holds the open workspace
    /// ([`Shell::hold_workspace`]).
    static HOLDING_WORKSPACE: Cell<bool> = const { Cell::new(false) };
}

/// The open workspace, held: [`Shell::hold_workspace`]'s guard, which notes
/// on its thread that it is held. Not `Send`, as a `MutexGuard`: a command
/// cannot hold it across an `await`, so the thread that took it is the one
/// that lets it go.
struct WorkspaceGuard<'a> {
    held: MutexGuard<'a, Arc<Option<Workspace>>>,
    /// It was changed, and not shown since.
    changed: bool,
    shell: &'a Shell,
}

impl WorkspaceGuard<'_> {
    /// Opens `workspace` in the place of the one held, which is returned.
    fn replace(&mut self, workspace: Workspace) -> Arc<Option<Workspace>> {
        self.changed = true;
        std::mem::replace(&mut *self.held, Arc::new(Some(workspace)))
    }

    /// What was changed is what everything reads from now on, before the
    /// workspace is let go. The sessions learn which hosts reconnect by
    /// themselves now (#537), and the record of what is sent to devices what
    /// it needs of it (#495): another workspace, or another log folder
    /// suggested.
    fn show(&mut self) {
        if !std::mem::take(&mut self.changed) {
            return;
        }
        if let Some(workspace) = self.held.as_ref().as_ref() {
            self.shell.reconnects.follow(workspace);
        }
        let before = std::mem::replace(&mut *self.shell.workspace.shown(), Arc::clone(&self.held));
        // Outside its lock: nobody waits while a large one is let go.
        drop(before);
        self.shell
            .actions
            .set_workspace(self.held.as_ref().as_ref());
    }
}

impl std::ops::Deref for WorkspaceGuard<'_> {
    type Target = Option<Workspace>;

    fn deref(&self) -> &Self::Target {
        &self.held
    }
}

impl std::ops::DerefMut for WorkspaceGuard<'_> {
    fn deref_mut(&mut self) -> &mut Self::Target {
        self.changed = true;
        // A copy, the first time: the one shown stays as it is. With 20 000
        // hosts that takes some 60 ms, and showing it 40.
        Arc::make_mut(&mut self.held)
    }
}

impl Drop for WorkspaceGuard<'_> {
    fn drop(&mut self) {
        // A change that a fault broke off is not shown: the next one starts
        // from what is.
        if self.changed && std::thread::panicking() {
            self.changed = false;
            *self.held = Arc::clone(&self.shell.workspace.shown());
        }
        self.show();
        HOLDING_WORKSPACE.set(false);
    }
}

/// What to connect to, as the interface sends it. What names a host says
/// which workspace it was made for (#518): a tab, a form or a question can
/// outlive a switch to another workspace, which may have a host of that id.
#[derive(Deserialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
enum ConnectTarget {
    /// The quick-connect form over SSH (#132).
    Quick {
        host: String,
        port: u16,
        username: String,
        login: QuickLoginArg,
        /// A host of `workspace` to connect through.
        jump_host: Option<HostId>,
        /// The workspace `jump_host` is in; none without one.
        workspace: Option<MadeFor>,
        legacy_crypto: bool,
        terminal_type: TerminalType,
    },
    /// The quick-connect form over telnet (#132).
    QuickTelnet {
        host: String,
        port: u16,
        jump_host: Option<HostId>,
        workspace: Option<MadeFor>,
        terminal_type: TerminalType,
    },
    /// A host of the open workspace: with the credentials prompted for, or
    /// without, to log in with its credential profile.
    Host {
        workspace: MadeFor,
        id: HostId,
        credentials: Option<Prompted>,
    },
    /// A host of the open workspace, by telnet (whatever its protocol
    /// setting): the device asks for the login in the terminal.
    Telnet { workspace: MadeFor, id: HostId },
    /// A host of the open workspace, over raw TCP (whatever its protocol
    /// setting; #133).
    Raw { workspace: MadeFor, id: HostId },
    /// A host of the open workspace, on its serial console (whatever its
    /// protocol setting), with its serial settings.
    Serial { workspace: MadeFor, id: HostId },
    /// The quick-connect form's serial console: any port, no host.
    QuickSerial {
        port: String,
        parameters: SerialParameters,
    },
    /// A shell on this computer (#22): the one the preference names, or
    /// `shell` (an id from `local_shells`) when the interface says which.
    Local { shell: Option<String> },
    /// A host of the open workspace through the system's ssh client in a
    /// local shell (#27): for a device the app's own SSH cannot negotiate
    /// with. Marked insecure; logged like the host's other sessions (#151).
    SystemSsh { workspace: MadeFor, id: HostId },
}

/// How the quick-connect form logs in over SSH.
#[derive(Deserialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
enum QuickLoginArg {
    Password {
        password: String,
    },
    /// A private key file; its passphrase is asked for while connecting.
    Key {
        key_file: PathBuf,
    },
    /// The keys the system's SSH agent holds.
    Agent,
}

impl From<QuickLoginArg> for QuickLogin {
    fn from(login: QuickLoginArg) -> Self {
        match login {
            QuickLoginArg::Password { password } => Self::Password(password),
            QuickLoginArg::Key { key_file } => Self::KeyFile(key_file),
            QuickLoginArg::Agent => Self::Agent(SshAgent::System),
        }
    }
}

/// A username and password the user typed.
#[derive(Deserialize)]
struct Prompted {
    username: String,
    password: String,
}

/// An open workspace as the interface receives it.
#[derive(Serialize, Clone)]
struct WorkspaceView {
    /// `Workspace::revision`: higher is newer; the interface ignores a
    /// view older than the one it shows.
    revision: u64,
    root: String,
    /// `Workspace::id`: what this computer's own choices for the workspace
    /// are kept under (#531). `None` while it could not be given one.
    id: Option<String>,
    tree: Folder,
    /// The roles a host can be given.
    roles: Vec<Role>,
    /// The role each host that has one shows, by host id.
    host_roles: BTreeMap<HostId, Role>,
    /// Every host's environment and paste line delay, by host id.
    host_safety: BTreeMap<HostId, PasteSafety>,
    /// The saved filters, in file order.
    filters: Vec<SavedFilter>,
    /// The highlight rules, the workspace's own first.
    highlight_rules: Vec<ListedRule>,
    /// The platform definitions, the built-in ones first.
    platforms: Vec<ListedPlatform>,
    /// `Workspace::platform_names`: each usable name and other name (lower
    /// case) with the definition it finds.
    platform_names: BTreeMap<String, PlatformName>,
    /// The snippets, in file order.
    snippets: Vec<Snippet>,
    /// The saved jobs, in file order, each with why it cannot run (if so).
    saved_jobs: Vec<ListedSavedJob>,
    problems: Vec<Problem>,
    /// `Workspace::unavailable`: why what is shown is not what the folder
    /// holds now (it cannot be reached, or is another workspace), if so.
    unavailable: Option<UnavailableView>,
}

/// Why the workspace shown is not what its folder holds now, in the user's
/// words.
#[derive(Serialize, Clone)]
struct UnavailableView {
    #[serde(flatten)]
    unavailable: Unavailable,
    /// What it is, as one line.
    message: String,
    /// What happens meanwhile and what to do.
    explanation: &'static str,
}

/// A saved job as the interface lists it.
#[derive(Serialize, Clone)]
struct ListedSavedJob {
    #[serde(flatten)]
    job: SavedJob,
    /// `job::saved_job_problem`: what is gone, so it cannot run; `None`:
    /// it can be planned.
    problem: Option<String>,
}

impl Shell {
    /// The open workspace `workspace` as the interface shows it: what every
    /// command that opens or changes it answers with.
    fn view(&self, workspace: &Workspace) -> WorkspaceView {
        WorkspaceView {
            revision: workspace.revision(),
            root: workspace.root().display().to_string(),
            id: workspace.id().map(str::to_string),
            tree: workspace.tree().clone(),
            roles: workspace.roles().to_vec(),
            host_roles: workspace.host_roles(),
            host_safety: workspace.host_paste_safety(),
            filters: workspace.filters().to_vec(),
            highlight_rules: workspace.highlight_rules().to_vec(),
            platforms: workspace.platforms().to_vec(),
            platform_names: workspace.platform_names(),
            snippets: workspace.snippets().to_vec(),
            saved_jobs: workspace
                .saved_jobs()
                .iter()
                .map(|saved| ListedSavedJob {
                    problem: job::saved_job_problem(workspace, saved).map(|e| e.to_string()),
                    job: saved.clone(),
                })
                .collect(),
            problems: workspace.problems().to_vec(),
            unavailable: workspace.unavailable().map(|unavailable| UnavailableView {
                message: unavailable.to_string(),
                explanation: unavailable.explanation(),
                unavailable: unavailable.clone(),
            }),
        }
    }
}

#[derive(Deserialize, Clone, Copy)]
struct Size {
    cols: u32,
    rows: u32,
}

impl From<Size> for TerminalSize {
    fn from(size: Size) -> Self {
        Self {
            cols: size.cols,
            rows: size.rows,
        }
    }
}

/// A session state as the interface receives it.
#[derive(Serialize, Clone)]
#[serde(tag = "state", rename_all = "camelCase")]
// Sent once per state change and serialized at once: boxing the closed
// variant would only add noise.
#[allow(clippy::large_enum_variant)]
enum StateMessage {
    /// Connecting. `waiting` (#413: the system ssh tab asking its client)
    /// is left out of a change of state; it is what the session now waits
    /// for, in plain words, or `null` once that wait is over, and then the
    /// state itself is not new (the interface keeps what it had, such as a
    /// close asked for).
    #[serde(rename_all = "camelCase")]
    Connecting {
        #[serde(skip_serializing_if = "Option::is_none")]
        waiting: Option<Option<String>>,
    },
    /// Connected; `agent_forwarded`: whether this connection forwards the
    /// SSH agent (settled before it connected; the header's badge).
    #[serde(rename_all = "camelCase")]
    Connected { agent_forwarded: bool },
    #[serde(rename_all = "camelCase")]
    Closed {
        reason: String,
        /// Logging in with a password might get past the failure (the SSH
        /// agent did not work).
        offers_password_login: bool,
        /// The algorithm negotiation failed: what the device offered.
        negotiation: Option<NegotiationMessage>,
        /// What to check next (`CloseReason::advice`, #116).
        advice: Option<String>,
        /// The next automatic try, when the session reconnects by itself
        /// and this reason allows it (`AutoReconnect`, #24).
        retry: Option<RetryMessage>,
        /// The automatic tries ran out.
        gave_up: bool,
    },
}

/// The next automatic reconnect try: wait, then reconnect.
#[derive(Serialize, Clone)]
struct RetryMessage {
    seconds: u64,
    attempt: usize,
    of: usize,
}

impl From<enodix_core::session::Retry> for RetryMessage {
    fn from(next: enodix_core::session::Retry) -> Self {
        Self {
            // Rounded up: what is left of a wait is seldom whole.
            seconds: next.after.as_secs_f64().ceil() as u64,
            attempt: next.attempt,
            of: next.of,
        }
    }
}

/// A failed algorithm negotiation as the interface shows it.
#[derive(Serialize, Clone)]
#[serde(rename_all = "camelCase")]
struct NegotiationMessage {
    /// The jump host that failed; `None` for the device.
    jump_host: Option<String>,
    /// The first kind of algorithm nothing was in common for.
    kind: AlgorithmKind,
    /// What the device (or jump host) offered.
    offered: AlgorithmLists,
    /// Whether the session had the legacy-crypto switch on.
    legacy_crypto: bool,
    /// Turning the switch on would let the session agree with it.
    legacy_crypto_would_help: bool,
    /// The kind nothing would be in common for even with the switch on.
    unsupported: Option<AlgorithmKind>,
    /// The size in bits of a group-exchange group the session refused
    /// (#83); `None` for a failure of another kind.
    refused_group_size: Option<u32>,
    /// The organisation's policy allows no outdated algorithms (#176):
    /// neither the switch nor the system's ssh is offered.
    not_allowed: bool,
    /// Outdated algorithms would reach it, were they allowed.
    needs_outdated: bool,
}

impl From<SessionState> for StateMessage {
    fn from(state: SessionState) -> Self {
        match state {
            SessionState::Connecting => Self::Connecting { waiting: None },
            // The relay's consumer says whether it forwards the agent.
            SessionState::Connected => Self::Connected {
                agent_forwarded: false,
            },
            SessionState::Closed(reason) => Self::Closed {
                offers_password_login: reason.offers_password_login(),
                negotiation: reason.negotiation_failure().map(|(jump_host, failure)| {
                    NegotiationMessage {
                        jump_host: jump_host.map(str::to_owned),
                        kind: failure.kind,
                        offered: failure.offered.clone(),
                        legacy_crypto: failure.legacy_crypto,
                        legacy_crypto_would_help: failure.legacy_crypto_would_help(),
                        unsupported: failure.unsupported_even_with_legacy_crypto(),
                        refused_group_size: failure.refused_group_size,
                        not_allowed: failure.not_allowed,
                        needs_outdated: failure.needs_outdated_algorithms(),
                    }
                }),
                advice: reason.advice(),
                retry: None,
                gave_up: false,
                reason: reason.to_string(),
            },
        }
    }
}

/// The user-visible app name. It is defined once, as `productName` in
/// `tauri.conf.json`; the window title and the interface both read it here.
fn product_name(app: &AppHandle) -> String {
    app.config()
        .product_name
        .clone()
        .unwrap_or_else(|| app.package_info().name.clone())
}

/// The user pressed a key in a closed session: no more automatic tries.
#[tauri::command]
fn session_auto_reconnect_stop(shell: State<'_, Shell>, id: u64) {
    shell.reconnects.stop(SessionId(id));
}

/// The user reconnects a session by hand: the automatic tries start afresh.
#[tauri::command]
fn session_auto_reconnect_restart(shell: State<'_, Shell>, id: u64) {
    shell.reconnects.restart(SessionId(id));
}

#[tauri::command]
fn app_name(app: AppHandle) -> String {
    product_name(&app)
}

/// A run started with `--smoke` (#98), and what only such a run honours
/// beyond the credential store (which `setup` takes).
struct TestRun {
    smoke: bool,
    /// `ENODIX_WEB_LINKS_TO`: web links are written there, not opened.
    web_links_to: Option<PathBuf>,
}

/// Whether this run was started with `--smoke`: every window then shows a
/// banner for the whole run (#98).
#[tauri::command]
fn smoke_run(test_run: State<'_, TestRun>) -> bool {
    test_run.smoke
}

/// What kind of folder `path` is (#131): the interface asks before opening
/// a folder of other things, which would become a workspace.
#[tauri::command]
fn workspace_folder_kind(path: PathBuf) -> Result<FolderKind, String> {
    folder_kind(resolved_path(&path)).map_err(|error| error.to_string())
}

/// Opens the workspace folder at `path` (an existing folder, which becomes
/// a known workspace) and remembers it for the next launch. A folder of
/// other things ([`FolderKind::Other`]) is opened, and so written into,
/// only once the user said yes (`confirmed`).
#[tauri::command]
async fn workspace_open(
    app: AppHandle,
    path: PathBuf,
    confirmed: Option<bool>,
) -> Result<WorkspaceView, String> {
    off_app(app, move |app| {
        workspace_open_now(app.clone(), app.state::<Shell>(), path, confirmed)
    })
    .await?
}

fn workspace_open_now(
    app: AppHandle,
    shell: State<'_, Shell>,
    path: PathBuf,
    confirmed: Option<bool>,
) -> Result<WorkspaceView, String> {
    shell.refuse_if_locked()?;
    // One root for the interface however the path was typed.
    let root = resolved_path(&path);
    if !confirmed.unwrap_or(false) {
        refuse_other_folder(&root)?;
    }
    let workspace = Workspace::open(root).map_err(|error| error.to_string())?;
    shell.open_and_remember(&app, workspace)
}

/// Refuses, before anything is written, to make a folder of other things a
/// workspace without the user's yes.
fn refuse_other_folder(root: &Path) -> Result<(), String> {
    if folder_kind(root).map_err(|error| error.to_string())? == FolderKind::Other {
        return Err(format!(
            "{} holds no host files and is not a workspace; nothing was written into it",
            root.display()
        ));
    }
    Ok(())
}

/// Creates a new, empty workspace in the folder at `path` and opens it.
#[tauri::command]
async fn workspace_create(app: AppHandle, path: PathBuf) -> Result<WorkspaceView, String> {
    off_app(app, move |app| {
        workspace_create_now(app.clone(), app.state::<Shell>(), path)
    })
    .await?
}

fn workspace_create_now(
    app: AppHandle,
    shell: State<'_, Shell>,
    path: PathBuf,
) -> Result<WorkspaceView, String> {
    shell.refuse_if_locked()?;
    let created = Workspace::create(&path).map_err(|error| error.to_string())?;
    // One root for the interface however the path was typed (it can only
    // be resolved now that the folder is there).
    let workspace =
        Workspace::open(resolved_path(created.root())).map_err(|error| error.to_string())?;
    shell.open_and_remember(&app, workspace)
}

/// The known workspaces, most recently opened first (the switcher's list).
#[tauri::command]
fn workspaces_list(shell: State<'_, Shell>) -> Vec<KnownWorkspace> {
    shell.known_workspaces()
}

/// Takes the workspace at `path` off the known workspaces. Its folder is
/// left as it is; its schedules on this computer go (#329), off the main
/// thread (the system's scheduler can take a while). The open workspace
/// cannot be taken off.
#[tauri::command]
async fn workspace_forget(app: AppHandle, path: PathBuf) -> Result<Vec<KnownWorkspace>, String> {
    off_app(app, move |app| {
        workspace_forget_now(
            &app.state::<Shell>(),
            &app.state::<schedules::Schedules>(),
            &path,
        )
    })
    .await?
}

fn workspace_forget_now(
    shell: &Shell,
    schedules: &schedules::Schedules,
    path: &Path,
) -> Result<Vec<KnownWorkspace>, String> {
    let open = shell.workspace().as_ref().map(|w| w.root().to_path_buf());
    shell
        .update_state(|state| state.forget(path, open.as_deref()))
        .map_err(|error| format!("the list of workspaces could not be saved: {error}"))?
        .map_err(|error| error.to_string())?;
    schedules::workspace_forgotten(schedules, &resolved_path(path));
    Ok(shell.known_workspaces())
}

/// Reopens the workspace that was open last, if there was one.
#[tauri::command]
async fn workspace_restore(app: AppHandle) -> Result<Option<WorkspaceView>, String> {
    off_app(app, move |app| {
        workspace_restore_now(app.clone(), app.state::<Shell>())
    })
    .await?
}

fn workspace_restore_now(
    app: AppHandle,
    shell: State<'_, Shell>,
) -> Result<Option<WorkspaceView>, String> {
    shell.refuse_if_locked()?;
    let Some(path) = AppState::load(&shell.data_folder).last_workspace else {
        return Ok(None);
    };
    // A folder that is no longer a workspace is not made one again unasked.
    // A folder that cannot be read fails below, in opening's own words.
    if folder_kind(&path).is_ok_and(|kind| kind == FolderKind::Other) {
        return Err(format!(
            "{} holds no host files and is not a workspace any more; nothing was written into \
             it; open it from the workspaces to make it one again",
            path.display()
        ));
    }
    let workspace = Workspace::open(&path).map_err(|error| error.to_string())?;
    Ok(Some(shell.open(&app, workspace)))
}

/// The workspace after an edit, and what the edit returned (a new path or
/// host id).
#[derive(Serialize)]
struct Edited<T> {
    workspace: WorkspaceView,
    result: T,
}

/// The workspace after renaming or moving a host or folder (#99): the new
/// id or path, the hosts that moved, the references to them that could not
/// be rewritten and the history that did not follow them.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Relocated<T> {
    workspace: WorkspaceView,
    result: T,
    moved: Vec<HostMove>,
    not_rewritten: Vec<Problem>,
    left: Vec<LeftHistory>,
}

/// Renames or moves a host or folder of the open workspace, then carries
/// what belongs to the hosts concerned: their session logs and config
/// history (open sessions log to the new place) and the app's records of
/// sessions to them.
fn relocate<T>(
    app: &AppHandle,
    made_for: &MadeFor,
    change: impl FnOnce(&mut Workspace) -> Result<Moved<T>, EditError>,
) -> Result<Relocated<T>, Refused> {
    let shell = app.state::<Shell>();
    let mut guard = shell.hold_workspace();
    let answer = take_answer(&shell);
    let workspace = made_for.among_mut(guard.as_mut())?;
    let let_go = let_go_now(answer, workspace)?;
    let moved = workspace.letting_comments_go(let_go, |workspace| {
        change(workspace).map_err(|error| refused(workspace, error))
    })?;
    // Where their logins went stays theirs under their new ids (#343).
    let carried: Vec<(HostId, HostId)> = moved
        .hosts
        .iter()
        .map(|host| (host.from.clone(), host.to.clone()))
        .collect();
    if let Err(error) = shell.places.carry_hosts(workspace, &carried) {
        eprintln!("cannot carry where the moved hosts' logins went: {error}");
    }
    let records = app.state::<SessionRecords>();
    let carried = history::carry(
        workspace,
        &moved.hosts,
        &shell.log_folder(Some(workspace)),
        &app.state::<Configs>().0,
        Some(history::Sessions {
            manager: &app.state::<SessionManager>(),
            records: &records,
        }),
    );
    // At once, as the records name the new ids now: until then a dropped
    // session of a moved host would not be found among those that reconnect
    // (#537), and a paste into one would be asked about by what the host was
    // as it opened.
    guard.show();
    let workspace = guard.as_ref().ok_or("no workspace is open")?;
    // The Port forwards and Files tabs go on under the new ids too, with
    // what the latter transfer (#126, #453, #463). An id taken over from a
    // host that is gone is closed first, on the runtime: its cancelled
    // uploads remove their partial files.
    let runtime = tauri::async_runtime::handle();
    let _runtime = runtime.inner().enter();
    app.state::<forwards::ForwardTabs>()
        .connections
        .move_hosts(workspace.root(), &moved.hosts);
    app.state::<files::FileTabs>()
        .browsers
        .move_hosts(workspace.root(), &moved.hosts);
    let sessions_moved = !carried.sessions.is_empty();
    let relocated = Relocated {
        workspace: shell.view(workspace),
        result: moved.to,
        moved: moved.hosts,
        not_rewritten: moved.not_rewritten,
        left: carried.left,
    };
    drop(guard);
    let windows_differ = session_windows::hosts_moved(
        app,
        &app.state::<Tabs>(),
        &relocated.workspace,
        &relocated.moved,
    );
    if sessions_moved || windows_differ {
        session_windows::announce(app, &app.state::<Tabs>(), &records);
    }
    Ok(relocated)
}

/// Why an edit was refused, as the interface receives it.
#[derive(Serialize)]
#[serde(untagged, rename_all_fields = "camelCase")]
enum Refused {
    /// In words.
    Because(String),
    /// It would remove these comments from their files (#533). The window
    /// asks whether they may go, says so ([`comments_let_go`]) and makes the
    /// same edit again.
    LosesComments {
        loses_comments: Vec<LostComments>,
        asked_at: AskedAt,
    },
    /// The file holds another version of what the form was shown (#521). The
    /// form shows both, and saves over that one if told to.
    ChangedOnDisk { changed_on_disk: ChangedOnDisk },
}

/// An entry that changed on disk while a form had it open.
#[derive(Serialize)]
struct ChangedOnDisk {
    /// What happened, in words.
    why: String,
    /// The entry as the file has it; `None`: it is gone.
    now: Option<Box<EntryNow>>,
}

/// The workspace as it was when the user was asked about an edit of it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct AskedAt {
    root: String,
    /// [`Workspace::revision`], which starts anew with each one opened.
    revision: u64,
}

impl AskedAt {
    fn now(workspace: &Workspace) -> Self {
        Self {
            root: workspace.root().display().to_string(),
            revision: workspace.revision(),
        }
    }
}

impl From<String> for Refused {
    fn from(why: String) -> Self {
        Self::Because(why)
    }
}

impl From<NotItsWorkspace> for Refused {
    fn from(why: NotItsWorkspace) -> Self {
        Self::Because(why.to_string())
    }
}

impl From<&str> for Refused {
    fn from(why: &str) -> Self {
        Self::Because(why.to_owned())
    }
}

/// The comments the user lets go for one edit.
struct CommentsLetGo {
    lost: Vec<LostComments>,
    asked_at: AskedAt,
}

/// The user lets the comments `lost` go, for which an edit was refused
/// ([`Refused::LosesComments`]): the same edit can be made now. The next edit
/// is the one they answered for, whatever becomes of it.
#[tauri::command]
fn comments_let_go(
    shell: State<'_, Shell>,
    workspace: MadeFor,
    lost: Vec<LostComments>,
    asked_at: AskedAt,
) -> Result<(), String> {
    // Not for another workspace: the answer would wait there for an edit
    // that is not the one asked about.
    let guard = shell.workspace();
    workspace.among(guard.as_ref())?;
    *shell
        .comments_let_go
        .lock()
        .unwrap_or_else(PoisonError::into_inner) = Some(CommentsLetGo { lost, asked_at });
    Ok(())
}

/// Takes the user's answer for the edit made now, if there is one. First of
/// all: an edit that is refused before it gets to its workspace leaves none
/// to the next one.
fn take_answer(shell: &Shell) -> Option<CommentsLetGo> {
    shell
        .comments_let_go
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .take()
}

/// The comments that `answer` lets go in the edit of `workspace` made now:
/// none, mostly. An edit they answered for is not made if the workspace
/// changed since, or another was opened: it was worked out from what the
/// window showed then, and would undo that change.
fn let_go_now(
    answer: Option<CommentsLetGo>,
    workspace: &Workspace,
) -> Result<Vec<LostComments>, Refused> {
    match answer {
        None => Ok(Vec::new()),
        Some(answer) if answer.asked_at == AskedAt::now(workspace) => Ok(answer.lost),
        Some(_) => Err("the workspace changed while you were asked, so nothing was saved: check what it holds now and make the change again".into()),
    }
}

/// Why the edit of `workspace` that failed with `error` was refused.
fn refused(workspace: &Workspace, error: EditError) -> Refused {
    match error {
        EditError::LosesComments(loses_comments) => Refused::LosesComments {
            loses_comments,
            asked_at: AskedAt::now(workspace),
        },
        EditError::ChangedSinceShown { ref now, .. } => Refused::ChangedOnDisk {
            changed_on_disk: ChangedOnDisk {
                why: error.to_string(),
                now: now.clone(),
            },
        },
        other => Refused::Because(other.to_string()),
    }
}

/// What deleting a folder did.
#[derive(Serialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
enum FolderDeleted {
    Deleted {
        workspace: Box<WorkspaceView>,
    },
    /// Nothing was deleted: the folder holds files and the user must
    /// confirm. `holds` says which, in words; the delete that follows gives
    /// `contents` back, as what the user confirmed.
    NeedsConfirmation {
        contents: FolderContents,
        holds: String,
    },
}

/// Applies an edit made for the workspace `made_for` to it, if it is the
/// open one.
fn edit<T>(
    shell: &Shell,
    made_for: &MadeFor,
    change: impl FnOnce(&mut Workspace) -> Result<T, EditError>,
) -> Result<Edited<T>, Refused> {
    let mut guard = shell.hold_workspace();
    let answer = take_answer(shell);
    let workspace = made_for.among_mut(guard.as_mut())?;
    let let_go = let_go_now(answer, workspace)?;
    let result = workspace.letting_comments_go(let_go, |workspace| {
        change(workspace).map_err(|error| refused(workspace, error))
    })?;
    Ok(Edited {
        workspace: shell.view(workspace),
        result,
    })
}

/// [`edit`] for an edit the user makes in the app that writes the
/// credential profile `chosen` gives (the edit's own value: the host's, the
/// folder's when the save changes it, the setting written; worked out from
/// the workspace as shown, before the edit) for the hosts `hosts` gives: a host that
/// names it afterwards, and named another before, keeps where its login
/// went, as gone with the profile chosen (#343). Only the value the edit
/// writes counts: a profile changed outside the app (on disk, not yet
/// shown) still asks, whatever else the edit saves.
fn edit_choosing_profiles<T>(
    shell: &Shell,
    made_for: &MadeFor,
    hosts: impl Fn(&Workspace) -> Vec<HostId>,
    chosen: impl FnOnce(&Workspace) -> Option<String>,
    change: impl FnOnce(&mut Workspace) -> Result<T, EditError>,
) -> Result<Edited<T>, Refused> {
    let mut guard = shell.hold_workspace();
    let answer = take_answer(shell);
    let workspace = made_for.among_mut(guard.as_mut())?;
    let chosen = chosen(workspace);
    let chosen = chosen
        .as_deref()
        .map(str::trim)
        .filter(|chosen| !chosen.is_empty());
    let ids = match chosen {
        Some(_) => hosts(workspace),
        None => Vec::new(),
    };
    let before = named_profiles(workspace, &ids);
    let let_go = let_go_now(answer, workspace)?;
    let result = workspace.letting_comments_go(let_go, |workspace| {
        change(workspace).map_err(|error| refused(workspace, error))
    })?;
    let Some(chosen) = chosen else {
        return Ok(Edited {
            workspace: shell.view(workspace),
            result,
        });
    };
    for (id, now) in named_profiles(workspace, &ids) {
        let then = before
            .iter()
            .find(|(was, _)| *was == id)
            .and_then(|(_, then)| then.clone());
        // The host names the profile the edit wrote (its own, or inherited
        // from the folder written), and named another before.
        let written = now.filter(|now| enodix_core::credentials::same_profile_name(now, chosen));
        if let Some(now) = written.filter(|now| {
            !then
                .as_deref()
                .is_some_and(|then| enodix_core::credentials::same_profile_name(then, now))
        }) {
            if let Err(error) = shell
                .places
                .profile_chosen(workspace, &id, then.as_deref(), &now)
            {
                eprintln!("cannot keep the profile chosen for {id}: {error}");
            }
        }
    }
    Ok(Edited {
        workspace: shell.view(workspace),
        result,
    })
}

/// The credential profile each of the hosts `ids` names now.
fn named_profiles(workspace: &Workspace, ids: &[HostId]) -> Vec<(HostId, Option<String>)> {
    ids.iter()
        .filter_map(|id| {
            let host = workspace.resolve_host(id)?;
            let named = host.settings.credential_profile.map(|named| named.value);
            Some((id.clone(), named))
        })
        .collect()
}

/// The hosts in the folder `path` and every folder below it.
fn hosts_below(workspace: &Workspace, path: &str) -> Vec<HostId> {
    fn walk(folder: &enodix_core::workspace::Folder, ids: &mut Vec<HostId>) {
        ids.extend(folder.hosts.iter().map(|host| host.id.clone()));
        for child in &folder.folders {
            walk(child, ids);
        }
    }
    let mut ids = Vec::new();
    if let Some(folder) = workspace.folder(path) {
        walk(folder, &mut ids);
    }
    ids
}

#[tauri::command]
fn folder_create(
    shell: State<'_, Shell>,
    workspace: MadeFor,
    parent: String,
    name: String,
) -> Result<Edited<String>, Refused> {
    edit(&shell, &workspace, |workspace| {
        workspace.create_folder(&parent, &name)
    })
}

#[tauri::command]
fn folder_rename(
    app: AppHandle,
    workspace: MadeFor,
    path: String,
    name: String,
) -> Result<Relocated<String>, Refused> {
    relocate(&app, &workspace, |workspace| {
        workspace.rename_folder(&path, &name)
    })
}

#[tauri::command]
fn folder_move(
    app: AppHandle,
    workspace: MadeFor,
    path: String,
    parent: String,
) -> Result<Relocated<String>, Refused> {
    relocate(&app, &workspace, |workspace| {
        workspace.move_folder(&path, &parent)
    })
}

/// Deletes the folder `shown`, as the window shows it.
#[tauri::command]
fn folder_delete(
    shell: State<'_, Shell>,
    workspace: MadeFor,
    shown: Folder,
    deletion: FolderDeletion,
) -> Result<FolderDeleted, Refused> {
    match edit(&shell, &workspace, |workspace| {
        match workspace.delete_folder(&shown, deletion) {
            Err(EditError::FolderNotEmpty { contents, .. }) => Ok(Some(contents)),
            other => other.map(|()| None),
        }
    })? {
        Edited {
            result: Some(contents),
            ..
        } => Ok(FolderDeleted::NeedsConfirmation {
            contents,
            holds: contents.to_string(),
        }),
        Edited {
            workspace,
            result: None,
        } => Ok(FolderDeleted::Deleted {
            workspace: Box::new(workspace),
        }),
    }
}

#[tauri::command]
fn folder_set_description(
    shell: State<'_, Shell>,
    workspace: MadeFor,
    path: String,
    shown: Option<String>,
    description: Option<String>,
) -> Result<Edited<()>, Refused> {
    edit(&shell, &workspace, |workspace| {
        workspace.set_folder_description(&path, shown.as_deref(), description.as_deref())
    })
}

/// Saves the settings a folder sets for everything below it, made from
/// `shown`, those the window showed.
#[tauri::command]
fn folder_save_settings(
    shell: State<'_, Shell>,
    workspace: MadeFor,
    path: String,
    shown: Settings,
    settings: Settings,
) -> Result<Edited<()>, Refused> {
    let below = |workspace: &Workspace| hosts_below(workspace, &path);
    // The folder's profile is chosen only when this save changes it: a
    // save of another setting re-stamps nothing, even for a host that
    // inherits it since an outside edit not yet shown.
    let chosen = |_: &Workspace| {
        let written = settings.credential_profile.clone()?;
        let was = shown.credential_profile.as_deref();
        let same =
            was.is_some_and(|was| enodix_core::credentials::same_profile_name(was, &written));
        (!same).then_some(written)
    };
    edit_choosing_profiles(&shell, &workspace, below, chosen, |workspace| {
        workspace.save_folder_settings(&path, &shown, &settings)
    })
}

#[tauri::command]
fn folder_set_tags(
    shell: State<'_, Shell>,
    workspace: MadeFor,
    path: String,
    shown: Vec<String>,
    tags: Vec<String>,
) -> Result<Edited<()>, Refused> {
    edit(&shell, &workspace, |workspace| {
        workspace.set_folder_tags(&path, &shown, &tags)
    })
}

/// A tree item, as the interface names it.
#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
enum Item {
    Host { id: HostId },
    Folder { path: String },
}

/// The settings that apply to a host or folder, and where each comes from.
#[tauri::command]
fn settings_resolve(
    shell: State<'_, Shell>,
    workspace: MadeFor,
    item: Item,
) -> Result<EffectiveSettings, String> {
    let guard = shell.workspace();
    let workspace = workspace.among(guard.as_ref())?;
    match item {
        Item::Host { id } => workspace
            .resolve_host(&id)
            .map(|host| host.settings)
            .ok_or_else(|| format!("{id} is not in the open workspace")),
        Item::Folder { path } => workspace
            .resolve_folder(&path)
            .ok_or_else(|| format!("{path} is not in the open workspace")),
    }
}

/// The credential profiles and named secrets of the open workspace, as the
/// interface shows them: without secrets or values.
#[derive(Serialize)]
struct ProfilesView {
    profiles: Vec<ProfileSummary>,
    /// Profile names the workspace uses that are not set up here.
    missing: Vec<String>,
    /// The names of the workspace's named secrets (never their values).
    secrets: Vec<String>,
    /// Those the user marked as proxy logins on this computer (#344).
    proxy_logins: Vec<String>,
    /// Nothing can be stored until the vault is turned on: the system has
    /// no keychain the app can use (Linux).
    needs_vault: bool,
    /// Why there is no keychain (on Linux, no Secret Service in this
    /// session, #97), said plainly in the Credentials view; `None` when
    /// there is one.
    no_keychain: Option<String>,
}

/// Whether the store has a keychain and, if not, why: the system's
/// reason, or the smoke's `ENODIX_CREDENTIAL_STORE=none`. One reading
/// (#356): a keychain that appears between the two questions is taken as
/// there, never given the wrong reason. May look for the Secret Service
/// (seconds): never call it while holding the workspace.
fn keychain_reading(store: &ActiveStore) -> (bool, Option<String>) {
    if store.has_keychain() {
        return (true, None);
    }
    match KeychainStore::unavailable() {
        Some(reason) => (false, Some(reason)),
        // The system has one: it appeared just now, or this store was
        // made without one.
        None if store.has_keychain() => (true, None),
        None => (
            false,
            Some(format!("{CREDENTIAL_STORE_VARIABLE}=none turns it off")),
        ),
    }
}

/// Runs `action` on the credential profiles and secrets of the workspace
/// `made_for`, if it is the open one (`None`: whichever is open, to list
/// them), and returns them afterwards.
fn with_profiles<E: std::fmt::Display>(
    shell: &Shell,
    made_for: Option<&MadeFor>,
    action: impl FnOnce(&Profiles<'_>, &Secrets<'_>) -> Result<(), E>,
) -> Result<ProfilesView, String> {
    // Before the workspace is held: deciding the keychain may look for
    // the Secret Service, which takes seconds (#356). The calls under the
    // lock then find its answer kept (a keychain for the run, a failure for
    // half a minute), so none of them looks again.
    let (has_keychain, no_keychain) = keychain_reading(&shell.credentials);
    // Held: one change of the profiles after another.
    let guard = shell.hold_workspace();
    let workspace = match made_for {
        Some(made_for) => made_for.among(guard.as_ref())?,
        None => guard.as_ref().ok_or("no workspace is open")?,
    };
    let profiles = shell.profiles(workspace);
    let secrets =
        Secrets::new(&*shell.credentials, workspace).with_places(&shell.places, workspace);
    action(&profiles, &secrets).map_err(|error| error.to_string())?;
    let text = |error: ProfileError| error.to_string();
    Ok(ProfilesView {
        profiles: profiles.list().map_err(text)?,
        missing: profiles.missing().map_err(text)?,
        secrets: secrets.list().map_err(|error| error.to_string())?,
        proxy_logins: secrets.proxy_logins().map_err(|error| error.to_string())?,
        needs_vault: !has_keychain && shell.credentials.status() == VaultStatus::Off,
        no_keychain,
    })
}

/// Why the vault did not unlock or turn on, for the interface: `kind` tells
/// a wrong password from a damaged file.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct VaultFailure {
    kind: &'static str,
    message: String,
}

impl From<String> for VaultFailure {
    fn from(message: String) -> Self {
        Self {
            kind: "failed",
            message,
        }
    }
}

impl From<VaultError> for VaultFailure {
    fn from(error: VaultError) -> Self {
        let kind = match error {
            VaultError::WrongPassword => "wrongPassword",
            VaultError::Damaged(_) => "damaged",
            VaultError::Invalid(_) => "invalid",
            VaultError::NoKeychain => "noKeychain",
            VaultError::Missing(_) => "missing",
            _ => "failed",
        };
        Self {
            kind,
            message: error.to_string(),
        }
    }
}

/// Off the main thread, as every command that can wait on the vault or the
/// keychain (#355): a store deciding its keychain, or one copy of the app
/// noticing another's vault, may wait.
#[tauri::command]
async fn vault_status(app: AppHandle) -> Result<VaultStatus, String> {
    off_main(app, |shell| shell.credentials.status()).await
}

/// What the credential agent was asked lately, newest first (#95).
#[tauri::command]
fn credential_agent_requests(agent: State<'_, AgentRequests>) -> Vec<AgentRequest> {
    agent.0.recent()
}

/// The questions about programs outside every job waiting for the user.
#[tauri::command]
fn credential_agent_questions(agent: State<'_, AgentRequests>) -> Vec<AgentQuestion> {
    agent.0.questions()
}

/// The user's answer to the question `id`: whether its calling program
/// may have the open workspace's logins while it runs.
#[tauri::command]
fn credential_agent_answer(agent: State<'_, AgentRequests>, id: u64, allow: bool) -> bool {
    agent.0.answer_question(id, allow)
}

/// The user's answers that still hold, each for a program still running.
#[tauri::command]
fn credential_agent_decisions(agent: State<'_, AgentRequests>) -> Vec<AgentDecision> {
    agent.0.decisions()
}

/// Takes back the answer `id`: its program is asked again.
#[tauri::command]
fn credential_agent_forget(agent: State<'_, AgentRequests>, id: u64) -> bool {
    agent.0.forget_decision(id)
}

/// Whether the system has a keychain the app keeps credentials in while
/// the vault is off; without one (Linux) the vault is the only store.
#[tauri::command]
async fn vault_keychain(app: AppHandle) -> Result<bool, String> {
    off_main(app, |shell| shell.credentials.has_keychain()).await
}

/// Runs `work` with the shell on a thread of the blocking pool, never on
/// the main thread: what reads or writes the keychain may wait for it (on
/// Linux the Secret Service, at most a few seconds, #97), and the window
/// must not freeze meanwhile.
async fn off_main<T: Send + 'static>(
    app: AppHandle,
    work: impl FnOnce(&Shell) -> T + Send + 'static,
) -> Result<T, String> {
    off_app(app, move |app| work(&app.state::<Shell>())).await
}

/// Runs `work` with the app on a thread of the blocking pool, as
/// [`off_main`]: every command that may reach the keychain (opening a
/// workspace reads its profiles, an import lists them, a job plan resolves
/// logins, the vault moves entries in and out) is an async command that
/// runs its `<name>_now` this way, so the window never waits for the
/// Secret Service (#97).
async fn off_app<T: Send + 'static>(
    app: AppHandle,
    work: impl FnOnce(&AppHandle) -> T + Send + 'static,
) -> Result<T, String> {
    tauri::async_runtime::spawn_blocking(move || work(&app))
        .await
        .map_err(|error| error.to_string())
}

/// [`off_app`] for an edit of the workspace that reaches the keychain or the
/// system's scheduler too: the app, as it quits, waits for it as for the
/// others (#494).
async fn edit_off_main<T: Send + 'static>(
    app: AppHandle,
    edit: impl FnOnce(&AppHandle) -> T + Send + 'static,
) -> Result<T, String> {
    let under_way = app.state::<InOrder>().under_way();
    off_app(app, move |app| {
        let _under_way = under_way;
        edit(app)
    })
    .await
}

/// Unlocks the vault for as long as the app runs. The password is used for
/// this call only.
#[tauri::command]
async fn vault_unlock(app: AppHandle, password: String) -> Result<(), VaultFailure> {
    off_app(app, move |app| {
        vault_unlock_now(app.clone(), app.state::<Shell>(), password)
    })
    .await?
}

fn vault_unlock_now(
    app: AppHandle,
    shell: State<'_, Shell>,
    password: String,
) -> Result<(), VaultFailure> {
    shell.credentials.unlock(&password)?;
    let _ = app.emit(VAULT_CHANGED_EVENT, VaultStatus::Unlocked);
    Ok(())
}

/// The app's vault locker (#96): the Lock command and the idle lock.
struct VaultLock(Arc<VaultLocker>);

/// Locks the vault now (#96): its key, what was read from it and the logins
/// sessions keep for their reconnects are wiped; open sessions stay
/// connected. Every window is told.
#[tauri::command]
async fn vault_lock(app: AppHandle) -> Result<VaultStatus, VaultFailure> {
    off_app(app, |app| {
        app.state::<VaultLock>().0.lock()?;
        let _ = app.emit(VAULT_CHANGED_EVENT, VaultStatus::Locked);
        Ok(VaultStatus::Locked)
    })
    .await?
}

/// What of the computer is watched for the lock with the computer, and why
/// not the rest (#355): the Security preferences say it beside the option.
#[tauri::command]
fn computer_watch_status(
    watch: State<'_, computer_lock::ComputerWatch>,
) -> computer_lock::WatchStatus {
    watch.now()
}

/// The user gave a window input (#96): the idle lock waits again. The
/// interface sends it at most every so often, never with what was typed.
#[tauri::command]
fn vault_user_input(lock: State<'_, VaultLock>) {
    lock.0.input();
}

/// Whether to ask where logins should be kept, before a password is stored
/// (#509): once, and not somebody who has profiles already.
#[tauri::command]
async fn vault_offered(app: AppHandle) -> Result<bool, String> {
    off_main(app, |shell| shell.credentials.offers_vault()).await
}

/// The user chose the keychain, and is not asked again.
#[tauri::command]
async fn vault_decline(app: AppHandle) -> Result<(), String> {
    off_main(app, |shell| shell.credentials.decline_vault()).await
}

/// Turns the vault on, moving every workspace's profiles and secrets out of
/// the keychain into it.
#[tauri::command]
async fn vault_turn_on(
    app: AppHandle,
    password: String,
    repeated: String,
) -> Result<VaultStatus, VaultFailure> {
    off_app(app, move |app| {
        vault_turn_on_now(app.state::<Shell>(), password, repeated)
    })
    .await?
}

fn vault_turn_on_now(
    shell: State<'_, Shell>,
    password: String,
    repeated: String,
) -> Result<VaultStatus, VaultFailure> {
    shell.credentials.turn_on(&password, &repeated)?;
    Ok(shell.credentials.status())
}

/// How many logins the keychain holds that are not this copy's (#519):
/// what turning the vault on leaves there unless the user asks for them too.
#[tauri::command]
async fn vault_other_logins(app: AppHandle) -> Result<OtherLogins, String> {
    off_main(app, |shell| shell.credentials.others_in_keychain())
        .await?
        .map_err(|error| error.to_string())
}

/// Moves those into the unlocked vault, as the user asked; how many stay,
/// as the vault has another of the same name.
#[tauri::command]
async fn vault_take_in_others(app: AppHandle) -> Result<OtherLogins, VaultFailure> {
    off_main(app, |shell| Ok(shell.credentials.take_in_others()?)).await?
}

/// Changes the master password; `current` must open the vault.
#[tauri::command]
async fn vault_change_password(
    app: AppHandle,
    current: String,
    password: String,
    repeated: String,
) -> Result<(), VaultFailure> {
    off_main(app, move |shell| {
        Ok(shell
            .credentials
            .change_password(&current, &password, &repeated)?)
    })
    .await?
}

/// Turns the vault off (the master password asked again), moving
/// everything back to the keychain.
#[tauri::command]
async fn vault_turn_off(app: AppHandle, password: String) -> Result<VaultStatus, VaultFailure> {
    off_app(app, move |app| {
        vault_turn_off_now(app.state::<Shell>(), password)
    })
    .await?
}

fn vault_turn_off_now(
    shell: State<'_, Shell>,
    password: String,
) -> Result<VaultStatus, VaultFailure> {
    shell.credentials.turn_off(&password)?;
    Ok(shell.credentials.status())
}

/// Deletes the locked vault and everything in it (the unlock screen's
/// "Start over", after its confirmation).
#[tauri::command]
async fn vault_start_over(app: AppHandle) -> Result<VaultStatus, VaultFailure> {
    off_app(app, move |app| vault_start_over_now(app.state::<Shell>())).await?
}

fn vault_start_over_now(shell: State<'_, Shell>) -> Result<VaultStatus, VaultFailure> {
    shell.credentials.start_over()?;
    Ok(shell.credentials.status())
}

/// The unlocked vault's file, if it is older than the one last saved on
/// this computer (#98): a backup put back, a copy that has not caught up.
#[tauri::command]
async fn vault_older_file(app: AppHandle) -> Result<Option<OlderVaultFile>, String> {
    // Looks at the vault's file, which may be on a slow share.
    off_main(app, |shell| shell.credentials.older_vault_file()).await
}

/// Takes the unlocked vault's file as the current one (#98).
#[tauri::command]
async fn vault_accept_file(app: AppHandle) -> Result<(), VaultFailure> {
    off_main(app, |shell| Ok(shell.credentials.accept_vault_file()?)).await?
}

/// A login that the vault and the keychain both have, with different values
/// (#520), as the interface asks about it.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct UndecidedView {
    #[serde(flatten)]
    login: UndecidedLogin,
    /// The name of its workspace, if this computer knows it.
    workspace: Option<String>,
}

/// What the user is to decide about the vault's logins and the keychain's.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct UndecidedLogins {
    logins: Vec<UndecidedView>,
    /// Why no login of the vault is used at all: the keychain, which may have
    /// newer ones, cannot be read.
    withheld: Option<String>,
}

/// That, as it is now. Reads the vault's file and the known workspaces'
/// folders, which may be slow: never on the main thread.
fn undecided_logins(shell: &Shell) -> UndecidedLogins {
    let logins = shell.credentials.undecided();
    UndecidedLogins {
        withheld: shell.credentials.withheld(),
        logins: undecided_view(shell, logins),
    }
}

/// `logins` with the names of their workspaces.
fn undecided_view(shell: &Shell, logins: Vec<UndecidedLogin>) -> Vec<UndecidedView> {
    if logins.is_empty() {
        return Vec::new();
    }
    let known: Vec<(Option<String>, KnownWorkspace)> = shell
        .known_workspaces()
        .into_iter()
        .map(|known| (workspace_id_at(&known.path), known))
        .collect();
    let name_of = |scope: &str| {
        known
            .iter()
            .find(|(id, known)| {
                id.as_deref() == Some(scope) || known.path.display().to_string() == scope
            })
            .map(|(_, known)| known.name.clone())
    };
    logins
        .into_iter()
        .map(|login| UndecidedView {
            workspace: name_of(&login.scope),
            login,
        })
        .collect()
}

/// The logins the user has yet to choose between the vault's and the
/// keychain's (#520), of every workspace. With `again` the keychain is read
/// again first, if it could not be.
#[tauri::command]
async fn vault_undecided(app: AppHandle, again: bool) -> Result<UndecidedLogins, String> {
    off_app(app, move |app| {
        let shell = app.state::<Shell>();
        if again {
            // A keyring that has started since counts at once.
            KeychainStore::look_again();
            shell.credentials.compare_again();
            let _ = app.emit(PROFILES_CHANGED_EVENT, ());
        }
        undecided_logins(&shell)
    })
    .await
}

/// Keeps the logins the user chose, in the vault, and removes the others.
/// What is still to be chosen.
#[tauri::command]
async fn vault_keep_logins(
    app: AppHandle,
    choices: Vec<LoginChoice>,
) -> Result<UndecidedLogins, VaultFailure> {
    off_app(app, move |app| {
        let shell = app.state::<Shell>();
        let left = shell.credentials.keep_logins(&choices);
        // On a failure too: some may be settled.
        let _ = app.emit(PROFILES_CHANGED_EVENT, ());
        left?;
        Ok(undecided_logins(&shell))
    })
    .await?
}

/// Uses the vault's logins although the keychain, which may have newer ones,
/// cannot be read: the user's choice.
#[tauri::command]
async fn vault_use_without_comparing(app: AppHandle) -> Result<UndecidedLogins, VaultFailure> {
    off_app(app, |app| {
        let shell = app.state::<Shell>();
        shell.credentials.use_without_comparing()?;
        let _ = app.emit(PROFILES_CHANGED_EVENT, ());
        Ok(undecided_logins(&shell))
    })
    .await?
}

/// Another copy of the app turned the vault on or off, or changed its master
/// password: this one found out (#520). A vault locked that way is locked as
/// by [`vault_lock`]: what was read from it goes everywhere. Or, still
/// unlocked, it could be compared with the keychain only now.
fn vault_noticed(app: &AppHandle, now: VaultStatus) {
    if now == VaultStatus::Unlocked {
        let _ = app.emit(PROFILES_CHANGED_EVENT, ());
        return;
    }
    if now == VaultStatus::Locked {
        if let Some(lock) = app.try_state::<VaultLock>() {
            let _ = lock.0.lock();
        }
    }
    let _ = app.emit(VAULT_CHANGED_EVENT, now);
}

/// Turns the vault off while its file is missing (#98): logins are saved
/// in the keychain from now on.
#[tauri::command]
fn vault_forget_missing(shell: State<'_, Shell>) -> Result<VaultStatus, VaultFailure> {
    shell.credentials.forget_missing_vault()?;
    Ok(shell.credentials.status())
}

/// Quits the app (the unlock screen's Quit).
#[tauri::command]
fn app_quit(app: AppHandle) {
    app.exit(0);
}

#[tauri::command]
async fn profiles_list(app: AppHandle) -> Result<ProfilesView, String> {
    off_main(app, |shell| {
        // The Credentials view is opening: a keychain not found earlier is
        // looked for again (#356), here, before `with_profiles` holds the
        // workspace.
        KeychainStore::look_again();
        with_profiles(shell, None, |_, _| Ok::<_, ProfileError>(()))
    })
    .await?
}

/// Creates a profile (no `previous`) or changes the one called `previous`.
/// `managed`: where its secrets are, for those a secret manager keeps
/// (#177).
#[tauri::command]
async fn profile_save(
    app: AppHandle,
    workspace: MadeFor,
    previous: Option<String>,
    draft: ProfileDraft,
    managed: Option<ManagedDraft>,
) -> Result<ProfilesView, String> {
    let managed = managed.unwrap_or_default();
    off_main(app, move |shell| {
        with_profiles(shell, Some(&workspace), |profiles, _| {
            profiles
                .save_managed(previous.as_deref(), &draft, &managed)
                .map(drop)
        })
    })
    .await?
}

/// The keys of the SSH agent this computer runs, for a profile to pick its
/// key from (#122); the error says why no agent could be reached.
#[tauri::command]
async fn agent_keys() -> Result<Vec<enodix_core::session::AgentKey>, String> {
    list_agent_keys(&enodix_core::session::SshAgent::System)
        .await
        .map_err(|error| error.to_string())
}

#[tauri::command]
async fn profile_delete(
    app: AppHandle,
    workspace: MadeFor,
    name: String,
) -> Result<ProfilesView, String> {
    off_main(app, move |shell| {
        with_profiles(shell, Some(&workspace), |profiles, _| {
            profiles.delete(&name)
        })
    })
    .await?
}

/// Adds a named secret (`replace` false), marked as a proxy login if
/// `proxy_login` (#344), or replaces the value of the one called `name`.
/// The value is never sent back.
#[tauri::command]
async fn secret_save(
    app: AppHandle,
    workspace: MadeFor,
    name: String,
    value: String,
    replace: bool,
    proxy_login: Option<bool>,
) -> Result<ProfilesView, String> {
    off_main(app, move |shell| {
        with_profiles(shell, Some(&workspace), |_, secrets| {
            if replace {
                secrets.replace(&name, &value)
            } else {
                secrets
                    .add_as(&name, &value, proxy_login == Some(true))
                    .map(drop)
            }
        })
    })
    .await?
}

/// Marks the named secret `name` as a proxy login, or no longer (#344):
/// only a marked secret is sent to the proxy a host names it for.
#[tauri::command]
async fn secret_proxy_login(
    app: AppHandle,
    workspace: MadeFor,
    name: String,
    proxy_login: bool,
) -> Result<ProfilesView, String> {
    let view = off_main(app.clone(), move |shell| {
        with_profiles(shell, Some(&workspace), |_, secrets| {
            secrets.mark_proxy_login(&name, proxy_login)
        })
    })
    .await??;
    // The logins waiting for a yes change with it.
    let _ = app.emit(PROFILES_CHANGED_EVENT, ());
    Ok(view)
}

#[tauri::command]
async fn secret_delete(
    app: AppHandle,
    workspace: MadeFor,
    name: String,
) -> Result<ProfilesView, String> {
    off_main(app, move |shell| {
        with_profiles(shell, Some(&workspace), |_, secrets| secrets.delete(&name))
    })
    .await?
}

/// How a host logs in, as the interface needs to know it.
#[derive(Serialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
enum LoginView {
    /// With its profile, without a prompt.
    Profile { profile: String, username: String },
    /// The host names a profile that is not set up on this computer.
    NotSetUp { profile: String },
    /// Ask for a username and password.
    Prompt,
    /// Over telnet: connect at once; the device asks in the terminal.
    Telnet,
    /// Over raw TCP (#133): connect at once; nothing is answered.
    Raw,
    /// On its serial console: connect at once, as for telnet.
    Serial,
    /// The host or a jump host is at another address than its stored
    /// password last went to (#93): asked before anything is sent.
    Moved(AddressChanges),
}

/// How the host `id` logs in over `protocol`, or over its own protocol
/// setting if none is given.
#[tauri::command]
async fn host_login(
    app: AppHandle,
    workspace: MadeFor,
    id: HostId,
    protocol: Option<Protocol>,
) -> Result<LoginView, String> {
    off_app(app, move |app| {
        host_login_now(app.state::<Shell>(), &workspace, id, protocol)
    })
    .await?
}

fn host_login_now(
    shell: State<'_, Shell>,
    workspace: &MadeFor,
    id: HostId,
    protocol: Option<Protocol>,
) -> Result<LoginView, String> {
    Ok(match profile_login(&shell, workspace, &id, protocol)? {
        HostLogin::Profile { profile, target } => LoginView::Profile {
            profile,
            username: target.username,
        },
        HostLogin::NotSetUp { profile } => LoginView::NotSetUp { profile },
        HostLogin::Prompt => LoginView::Prompt,
        HostLogin::Telnet => LoginView::Telnet,
        HostLogin::Raw => LoginView::Raw,
        HostLogin::Serial => LoginView::Serial,
        HostLogin::Moved(changes) => LoginView::Moved(changes),
    })
}

/// The user confirmed `changes`, the new addresses they were shown of the
/// open workspace's host `id` and its jump hosts: their stored logins go
/// there from now on (#93). Refused if the workspace moved one since.
#[tauri::command]
async fn login_address_accept(
    app: AppHandle,
    workspace: MadeFor,
    id: HostId,
    changes: Vec<AddressChange>,
) -> Result<(), String> {
    off_app(app, move |app| {
        login_address_accept_now(app.state::<Shell>(), &workspace, id, changes)?;
        // The bottom notice of waiting logins asks again (#343).
        let _ = app.emit(PROFILES_CHANGED_EVENT, ());
        Ok(())
    })
    .await?
}

fn login_address_accept_now(
    shell: State<'_, Shell>,
    workspace: &MadeFor,
    id: HostId,
    changes: Vec<AddressChange>,
) -> Result<(), String> {
    // Held, so that no rename of the host comes in between.
    let guard = shell.hold_workspace();
    shell
        .profiles(workspace.among(guard.as_ref())?)
        .accept_address(&id, &changes)
        .map_err(|error| error.to_string())
}

/// Every stored login of the open workspace that waits for the user's yes
/// (#343): hosts this computer has not seen, moved hosts, another profile,
/// another way, TLS turned off. The bottom notice lists them, by profile.
#[tauri::command]
async fn logins_waiting(app: AppHandle) -> Result<Vec<AddressChange>, String> {
    off_app(app, move |app| {
        let shell = app.state::<Shell>();
        read(&shell, |workspace| {
            shell.profiles(workspace).logins_waiting()
        })?
        .map_err(|error| error.to_string())
    })
    .await?
}

/// The user said yes to the waiting logins `changes` they were shown: each
/// still as shown goes there from now on (#343). Returns those that still
/// wait. Tells every window.
#[tauri::command]
async fn logins_accept(
    app: AppHandle,
    workspace: MadeFor,
    changes: Vec<AddressChange>,
) -> Result<Vec<AddressChange>, String> {
    off_app(app, move |app| {
        let shell = app.state::<Shell>();
        let left = {
            // Held, so that no rename of a host comes in between.
            let guard = shell.hold_workspace();
            shell
                .profiles(workspace.among(guard.as_ref())?)
                .accept_logins(&changes)
                .map_err(|error| error.to_string())?
        };
        let _ = app.emit(PROFILES_CHANGED_EVENT, ());
        Ok(left)
    })
    .await?
}

/// Whether the open workspace's folder may use the credential profiles
/// stored under its identifier on this computer (#93).
#[tauri::command]
fn workspace_folder_access(shell: State<'_, Shell>) -> Result<FolderAccess, String> {
    let guard = shell.workspace();
    let workspace = guard.as_ref().ok_or("no workspace is open")?;
    Ok(shell.places.folder_access(workspace))
}

/// The user said yes: the open workspace's folder may use the credential
/// profiles stored under its identifier (#93). Tells every window.
#[tauri::command]
fn workspace_folder_approve(
    app: AppHandle,
    shell: State<'_, Shell>,
    workspace: MadeFor,
) -> Result<(), String> {
    {
        // Held: the agent answers for the workspace approved only while it is
        // the open one.
        let guard = shell.hold_workspace();
        let workspace = workspace.among(guard.as_ref())?;
        shell
            .places
            .approve_folder(workspace)
            .map_err(|error| format!("the approval could not be kept: {error}"))?;
        answer_for(&app, workspace, &shell.places);
    }
    let _ = app.emit(PROFILES_CHANGED_EVENT, ());
    Ok(())
}

fn profile_login(
    shell: &Shell,
    made_for: &MadeFor,
    id: &HostId,
    protocol: Option<Protocol>,
) -> Result<HostLogin, String> {
    with_profiles_of(shell, made_for, |profiles| match protocol {
        Some(protocol) => profiles.login_with(id, protocol),
        None => profiles.login(id),
    })
}

/// Asks the credential profiles of the workspace `made_for` something, if
/// it is the open one: held, so that no change of a login comes in between.
fn with_profiles_of<T>(
    shell: &Shell,
    made_for: &MadeFor,
    query: impl FnOnce(&Profiles<'_>) -> Result<T, ProfileError>,
) -> Result<T, String> {
    let guard = shell.hold_workspace();
    let workspace = made_for.among(guard.as_ref())?;
    query(&shell.profiles(workspace)).map_err(|error| error.to_string())
}

/// The hosts of the open workspace matching `query` (the Ctrl+K palette).
#[tauri::command]
fn workspace_search(
    shell: State<'_, Shell>,
    query: String,
    limit: usize,
) -> Result<SearchResults, String> {
    read(&shell, |workspace| workspace.search(&query, limit))
}

/// The part of the tree a saved filter shows.
#[tauri::command]
fn filter_apply(
    shell: State<'_, Shell>,
    workspace: MadeFor,
    filter: SavedFilter,
) -> Result<FilterView, String> {
    read_of(&shell, &workspace, |workspace| {
        workspace.apply_filter(&filter)
    })?
}

/// Asks the workspace `made_for` something, if it is the open one.
fn read_of<T>(
    shell: &Shell,
    made_for: &MadeFor,
    query: impl FnOnce(&Workspace) -> T,
) -> Result<T, String> {
    let guard = shell.workspace();
    Ok(query(made_for.among(guard.as_ref())?))
}

/// Asks the open workspace something, whichever it is: only what names
/// nothing of a workspace (a search, or a session, whose record says which
/// workspace its host is in). [`read_of`] for the rest.
fn read<T>(shell: &Shell, query: impl FnOnce(&Workspace) -> T) -> Result<T, String> {
    let guard = shell.workspace();
    let workspace = guard.as_ref().ok_or("no workspace is open")?;
    Ok(query(workspace))
}

/// Writes the hosts the window shows (the typed words and the saved filter,
/// as `filter` holds them) to the file the user picked: JSON for a `.json`
/// name, else CSV in the import's columns (#148).
#[tauri::command]
fn hosts_export(
    shell: State<'_, Shell>,
    workspace: MadeFor,
    filter: SavedFilter,
    path: PathBuf,
) -> Result<enodix_core::export::HostsSaved, String> {
    read_of(&shell, &workspace, |workspace| {
        enodix_core::export::save_shown(workspace, &filter, &path)
            .map_err(|error| error.to_string())
    })?
}

/// Saves a filter in place of `shown`, the filter as the window shows it, or
/// as a new one.
#[tauri::command]
fn filter_save(
    shell: State<'_, Shell>,
    workspace: MadeFor,
    shown: Option<SavedFilter>,
    filter: SavedFilter,
) -> Result<Edited<()>, Refused> {
    edit(&shell, &workspace, |workspace| {
        workspace.save_filter(shown.as_ref(), &filter)
    })
}

#[tauri::command]
fn filter_delete(
    shell: State<'_, Shell>,
    workspace: MadeFor,
    shown: SavedFilter,
) -> Result<Edited<()>, Refused> {
    edit(&shell, &workspace, |workspace| {
        workspace.delete_filter(&shown)
    })
}

/// What to highlight in each of `lines` (text shown in a terminal), by
/// the open workspace's rules, or the built-in ones when none is open.
#[tauri::command]
fn highlight_lines(shell: State<'_, Shell>, lines: Vec<String>) -> Vec<Vec<Span>> {
    let guard = shell.workspace();
    let built_in;
    let highlighter = match guard.as_ref() {
        Some(workspace) => workspace.highlighter(),
        None => {
            built_in = Highlighter::default();
            &built_in
        }
    };
    lines.iter().map(|line| highlighter.spans(line)).collect()
}

/// The highlight rules when no workspace is open: the built-in ones.
#[tauri::command]
fn highlight_built_in_rules() -> Vec<ListedRule> {
    enodix_core::highlight::built_in_rules()
}

/// Saves a highlight rule in place of `shown`, the rule as the window shows
/// it, or as a new one.
#[tauri::command]
fn highlight_rule_save(
    shell: State<'_, Shell>,
    workspace: MadeFor,
    shown: Option<HighlightRule>,
    rule: HighlightRule,
) -> Result<Edited<()>, Refused> {
    edit(&shell, &workspace, |workspace| {
        workspace.save_highlight_rule(shown.as_ref(), &rule)
    })
}

/// Deletes a workspace highlight rule, or a built-in rule's changes.
#[tauri::command]
fn highlight_rule_delete(
    shell: State<'_, Shell>,
    workspace: MadeFor,
    shown: HighlightRule,
) -> Result<Edited<()>, Refused> {
    edit(&shell, &workspace, |workspace| {
        workspace.delete_highlight_rule(&shown)
    })
}

/// Saves a platform definition in place of `shown`, the one the window last
/// showed (#521), or as a new one, and approves it on this computer when the
/// core says that adds nothing the user has not read (#212). `opened` is the
/// one the form was filled from, as it was listed then: another one than
/// `shown` once the user kept their own version over a changed file.
#[tauri::command]
fn platform_save(
    shell: State<'_, Shell>,
    workspace: MadeFor,
    opened: Option<PlatformDefinition>,
    shown: Option<PlatformDefinition>,
    definition: PlatformDefinition,
) -> Result<Edited<SavedPlatform>, Refused> {
    edit(&shell, &workspace, |workspace| {
        shell
            .approvals
            .save_platform(workspace, opened.as_ref(), shown.as_ref(), &definition)
    })
}

/// Deletes a workspace platform definition, or resets a changed built-in.
#[tauri::command]
fn platform_delete(
    shell: State<'_, Shell>,
    workspace: MadeFor,
    shown: PlatformDefinition,
) -> Result<Edited<()>, Refused> {
    edit(&shell, &workspace, |workspace| {
        workspace.delete_platform(&shown)
    })
}

/// The open workspace's Python scripts (`*.py` files), by path relative to
/// its folder: what a script job can run.
#[tauri::command]
fn workspace_scripts(shell: State<'_, Shell>) -> Result<Vec<String>, String> {
    let guard = shell.workspace();
    let workspace = guard.as_ref().ok_or("no workspace is open")?;
    Ok(workspace.scripts())
}

/// The snippets matching `query` (the Ctrl+K palette's snippet search).
#[tauri::command]
fn snippet_find(shell: State<'_, Shell>, query: String) -> Result<Vec<Snippet>, String> {
    read(&shell, |workspace| {
        workspace
            .find_snippets(&query)
            .into_iter()
            .cloned()
            .collect()
    })
}

/// Saves a snippet in place of `shown`, the snippet as the window last showed
/// it, or as a new one. The result: the snippet as the file holds it.
#[tauri::command]
fn snippet_save(
    shell: State<'_, Shell>,
    workspace: MadeFor,
    shown: Option<Snippet>,
    snippet: Snippet,
) -> Result<Edited<Snippet>, Refused> {
    edit(&shell, &workspace, |workspace| {
        workspace.save_snippet(shown.as_ref(), &snippet)
    })
}

#[tauri::command]
fn snippet_delete(
    shell: State<'_, Shell>,
    workspace: MadeFor,
    shown: Snippet,
) -> Result<Edited<()>, Refused> {
    edit(&shell, &workspace, |workspace| {
        workspace.delete_snippet(&shown)
    })
}

/// A snippet made ready to send, as the interface receives it.
#[derive(Serialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
enum Expansion {
    /// Send these, each as a line.
    Lines { lines: Vec<String> },
    /// Ask the user for these variables first, then expand again.
    Missing { names: Vec<String> },
    /// It has steps (#23): they run on the session through `steps_preview`
    /// and `steps_start`, with the same answers.
    Steps,
}

/// The lines of the snippet `name` for a session to `host` (none: not an
/// inventory host), with `answers` for the variables the host has no value
/// for.
#[tauri::command]
fn snippet_expand(
    shell: State<'_, Shell>,
    workspace: MadeFor,
    name: String,
    host: Option<HostId>,
    answers: BTreeMap<String, String>,
) -> Result<Expansion, String> {
    let answers: Variables = answers.into_iter().collect();
    read_of(&shell, &workspace, |workspace| {
        let expanded = match workspace.expand_snippet(&name, host.as_ref(), &answers) {
            Err(ExpandError::HasSteps(_)) => workspace
                .plan_snippet_steps(&name, host.as_ref(), &answers)
                .map(|_| Expansion::Steps),
            expanded => expanded.map(|lines| Expansion::Lines { lines }),
        };
        match expanded {
            Ok(expansion) => Ok(expansion),
            Err(ExpandError::Missing(missing)) => Ok(Expansion::Missing {
                names: missing.names,
            }),
            Err(error) => Err(error.to_string()),
        }
    })?
}

/// The snippet `name` for the session `id`, filled from its host (while
/// the open workspace is the one it came from, #86) and `answers`: how a
/// session window fills a snippet for one of its terminals.
#[tauri::command]
fn session_snippet_expand(
    shell: State<'_, Shell>,
    records: State<'_, SessionRecords>,
    workspace: MadeFor,
    id: u64,
    name: String,
    answers: BTreeMap<String, String>,
) -> Result<Expansion, String> {
    let host = read_of(&shell, &workspace, |workspace| {
        session_windows::snippet_host(&records, workspace, id)
    })?;
    snippet_expand(shell, workspace, name, host, answers)
}

/// The button bar's buttons for a session to `host` (none: not an
/// inventory host, so no bar), #107.
#[tauri::command]
fn snippet_buttons(
    shell: State<'_, Shell>,
    workspace: MadeFor,
    host: Option<HostId>,
) -> Result<Vec<HostButton>, String> {
    let Some(host) = host else {
        return Ok(Vec::new());
    };
    read_of(&shell, &workspace, |workspace| {
        workspace.host_buttons(&host)
    })
}

/// The buttons for the session `id`'s host, while the open workspace is
/// the one it came from: a session window's bar.
#[tauri::command]
fn session_buttons(
    shell: State<'_, Shell>,
    records: State<'_, SessionRecords>,
    id: u64,
) -> Result<Vec<HostButton>, String> {
    read(&shell, |workspace| {
        session_windows::snippet_host(&records, workspace, id)
            .map(|host| workspace.host_buttons(&host))
            .unwrap_or_default()
    })
}

/// A snippet made ready to send to every member of the multi-send group.
#[derive(Serialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
enum GroupExpansion {
    /// Each member's lines, in the order the members were given.
    Lines { members: Vec<Vec<String>> },
    /// Ask the user for these variables once, then expand again.
    Missing { names: Vec<String> },
}

/// The snippet `name` for each member of the multi-send group: `hosts`
/// holds each member's host (none: not a live inventory host, which gets
/// only the answers); `answers` fill what the hosts do not (#36).
#[tauri::command]
fn snippet_expand_group(
    shell: State<'_, Shell>,
    workspace: MadeFor,
    name: String,
    hosts: Vec<Option<HostId>>,
    answers: BTreeMap<String, String>,
) -> Result<GroupExpansion, String> {
    let answers: Variables = answers.into_iter().collect();
    read_of(&shell, &workspace, |workspace| {
        match workspace.expand_snippet_for_each(&name, &hosts, &answers) {
            Ok(members) => Ok(GroupExpansion::Lines { members }),
            Err(ExpandError::Missing(missing)) => Ok(GroupExpansion::Missing {
                names: missing.names,
            }),
            Err(error) => Err(error.to_string()),
        }
    })?
}

#[tauri::command]
fn host_create(
    shell: State<'_, Shell>,
    workspace: MadeFor,
    folder: String,
    name: String,
    address: String,
) -> Result<Edited<HostId>, String> {
    edit_adding_host(&shell, &workspace, |workspace| {
        workspace.create_host(&folder, &name, &address)
    })
}

/// [`edit`] for an edit that adds a host to the open workspace: the host it
/// returns is kept as the app wrote it (#343), under the same hold of the
/// workspace, so a reload in between cannot take an outside edit of the
/// new file for the app's own.
fn edit_adding_host(
    shell: &Shell,
    made_for: &MadeFor,
    change: impl FnOnce(&mut Workspace) -> Result<HostId, EditError>,
) -> Result<Edited<HostId>, String> {
    let mut guard = shell.hold_workspace();
    let workspace = made_for.among_mut(guard.as_mut())?;
    let id = change(workspace).map_err(|error| error.to_string())?;
    if let Err(error) = shell.places.see_hosts(workspace, std::slice::from_ref(&id)) {
        eprintln!("cannot keep the new host as seen: {error}");
    }
    Ok(Edited {
        workspace: shell.view(workspace),
        result: id,
    })
}

/// [`see_hosts`] for the hosts an import created.
fn see_imported(shell: &Shell, workspace: &Workspace, report: &enodix_core::import::ImportReport) {
    let created: Vec<HostId> = report
        .created
        .iter()
        .filter_map(|entry| entry.host.clone())
        .collect();
    if let Err(error) = shell.places.see_hosts(workspace, &created) {
        eprintln!("cannot keep the imported hosts as seen: {error}");
    }
}

#[tauri::command]
fn host_rename(
    app: AppHandle,
    workspace: MadeFor,
    id: HostId,
    name: String,
) -> Result<Relocated<HostId>, Refused> {
    relocate(&app, &workspace, |workspace| {
        workspace.rename_host(&id, &name)
    })
}

#[tauri::command]
fn host_move(
    app: AppHandle,
    workspace: MadeFor,
    id: HostId,
    folder: String,
) -> Result<Relocated<HostId>, Refused> {
    relocate(&app, &workspace, |workspace| {
        workspace.move_host(&id, &folder)
    })
}

#[tauri::command]
fn host_delete(
    shell: State<'_, Shell>,
    workspace: MadeFor,
    shown: Host,
) -> Result<Edited<()>, Refused> {
    edit(&shell, &workspace, |workspace| {
        workspace.delete_host(&shown)
    })
}

/// What connecting to each host of a selection or a folder comes to: the
/// hosts, the production ones, whether the count asks (#147). Opens nothing.
#[tauri::command]
fn hosts_connect_plan(
    shell: State<'_, Shell>,
    workspace: MadeFor,
    selection: HostSelection,
) -> Result<ConnectPlan, String> {
    read_of(&shell, &workspace, |workspace| {
        workspace.connect_plan(&selection)
    })?
    .map_err(|error| error.to_string())
}

/// The files that writing `edit` to the hosts `ids` would change (#147).
#[tauri::command]
fn hosts_setting_plan(
    shell: State<'_, Shell>,
    workspace: MadeFor,
    ids: Vec<HostId>,
    edit: SettingEdit,
) -> Result<SettingPlan, String> {
    read_of(&shell, &workspace, |workspace| {
        workspace.plan_setting(&ids, &edit)
    })?
    .map_err(|error| error.to_string())
}

/// Writes one setting to each of the hosts `ids` (#147).
#[tauri::command]
fn hosts_setting_write(
    shell: State<'_, Shell>,
    workspace: MadeFor,
    ids: Vec<HostId>,
    setting: SettingEdit,
) -> Result<Edited<SettingWritten>, Refused> {
    let chosen = |_: &Workspace| ids.clone();
    let profile = |_: &Workspace| match setting.setting {
        ImportSetting::CredentialProfile => setting.value.clone(),
        _ => None,
    };
    edit_choosing_profiles(&shell, &workspace, chosen, profile, |workspace| {
        workspace.write_setting(&ids, &setting)
    })
}

/// Moves the hosts `ids` into a folder; the answer's result lists the hosts
/// that could not be moved (#147).
#[tauri::command]
fn hosts_move(
    app: AppHandle,
    workspace: MadeFor,
    ids: Vec<HostId>,
    folder: String,
) -> Result<Relocated<Vec<HostFailure>>, Refused> {
    relocate(&app, &workspace, |workspace| {
        workspace.move_hosts(&ids, &folder)
    })
}

/// Deletes the files of the hosts `shown`, as the window shows them (#147).
#[tauri::command]
fn hosts_delete(
    shell: State<'_, Shell>,
    workspace: MadeFor,
    shown: Vec<Host>,
) -> Result<Edited<HostsDeleted>, Refused> {
    edit(&shell, &workspace, |workspace| {
        workspace.delete_hosts(&shown)
    })
}

/// Saves a host from a quick connection (#132): what it used, never a
/// secret. `protocol` is `ssh` or `telnet`.
#[tauri::command]
#[allow(clippy::too_many_arguments)]
fn host_save_quick(
    shell: State<'_, Shell>,
    workspace: MadeFor,
    folder: String,
    name: String,
    address: String,
    protocol: Protocol,
    port: u16,
    jump_host: Option<HostId>,
    legacy_crypto: bool,
    terminal_type: TerminalType,
) -> Result<Edited<HostId>, String> {
    edit_adding_host(&shell, &workspace, |workspace| {
        workspace.save_quick_host(
            &folder,
            &name,
            &QuickHost {
                address,
                protocol,
                port,
                jump_host,
                legacy_crypto,
                terminal_type,
            },
        )
    })
}

/// Saves a host's fields over `shown`, the host as the window showed it.
#[tauri::command]
fn host_save(
    shell: State<'_, Shell>,
    workspace: MadeFor,
    shown: Host,
    host: Host,
) -> Result<Edited<()>, Refused> {
    let id = host.id.clone();
    let profile = host.settings.credential_profile.clone();
    edit_choosing_profiles(
        &shell,
        &workspace,
        |_| vec![id.clone()],
        |_| profile,
        |workspace| workspace.save_host(&shown, &host),
    )
}

/// The CSV file being imported, as read once: the preview and the import
/// both use this copy, so they agree even if the file changes meanwhile.
struct CsvFile(Mutex<Option<CsvTable>>);

impl CsvFile {
    fn lock(&self) -> MutexGuard<'_, Option<CsvTable>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// A CSV file as the import dialog shows it before mapping.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct CsvFileView {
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
fn csv_import_read(file: State<'_, CsvFile>, path: PathBuf) -> Result<CsvFileView, String> {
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
    *file.lock() = Some(table);
    Ok(view)
}

fn csv_import(
    file: &CsvFile,
    mapping: Vec<ColumnTarget>,
    target: String,
    split_port: bool,
    profiles: Vec<ProfileChoice>,
) -> Result<CsvImport, String> {
    let table = file.lock().clone().ok_or("no CSV file has been read")?;
    Ok(CsvImport {
        split_port,
        profiles,
        ..CsvImport::new(table, mapping, target)
    })
}

/// What importing the CSV file read last would do; writes nothing.
#[tauri::command]
async fn csv_import_preview(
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
async fn csv_import_run(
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
struct SshConfigFiles(Mutex<Option<SshConfigImport>>);

impl SshConfigFiles {
    fn lock(&self) -> MutexGuard<'_, Option<SshConfigImport>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// The user's own OpenSSH config file (`.ssh/config` in their home
/// folder), if it is there.
#[tauri::command]
fn ssh_config_default_path() -> Option<PathBuf> {
    SshConfig::default_path()
}

/// Reads an OpenSSH config file (and the files it includes) and shows what
/// importing its hosts into `target` would do; writes nothing. With no
/// `path`, the file read last is used again (the user named a profile).
#[tauri::command]
async fn ssh_config_import_preview(
    app: AppHandle,
    workspace: MadeFor,
    path: Option<PathBuf>,
    target: String,
    profiles: Vec<ProfileChoice>,
) -> Result<SshConfigPreview, String> {
    off_app(app, move |app| {
        ssh_config_import_preview_now(
            app.state::<Shell>(),
            app.state::<SshConfigFiles>(),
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
    workspace: &MadeFor,
    path: Option<PathBuf>,
    target: String,
    profiles: Vec<ProfileChoice>,
) -> Result<SshConfigPreview, String> {
    let config = match path {
        Some(path) => SshConfig::read(&path).map_err(|error| error.to_string())?,
        None => files
            .lock()
            .as_ref()
            .map(|import| import.config.clone())
            .ok_or("no SSH config file has been read")?,
    };
    let mut import = SshConfigImport::new(config, target);
    import.profiles = profiles;
    let preview = read_of(&shell, workspace, |workspace| {
        import.existing_profiles = existing_profiles(&shell, workspace);
        import.preview(workspace)
    })?
    .map_err(|error| error.to_string())?;
    *files.lock() = Some(import);
    Ok(preview)
}

/// Runs the import the last preview showed, with the profile names the user
/// has given since. Existing hosts are only written if listed in `replace`
/// (the user confirmed them). The profiles the hosts name are made when
/// their login is known (a key file or the agent).
#[tauri::command]
async fn ssh_config_import_run(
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
        .lock()
        .clone()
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

/// The sessions of another terminal's files last read (SecureCRT, #138): the
/// preview and the import use them, so a profile name typed in between does
/// not read the files again.
struct SessionFiles(Mutex<Option<Vec<Session>>>);

impl SessionFiles {
    fn lock(&self) -> MutexGuard<'_, Option<Vec<Session>>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// Reads the sessions of another tool's files (`tool` names it: `securecrt` or
/// `mobaxterm`; `path` is its export or sessions folder, or its session file) and keeps them; returns how
/// many there are. Writes nothing.
#[tauri::command]
fn session_import_read(
    files: State<'_, SessionFiles>,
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
    *files.lock() = Some(sessions);
    Ok(count)
}

fn session_import(
    files: &SessionFiles,
    target: String,
    profiles: Vec<ProfileChoice>,
) -> Result<SessionImport, String> {
    let sessions = files
        .lock()
        .clone()
        .ok_or("no session file has been read")?;
    Ok(SessionImport {
        sessions,
        target,
        profiles,
        existing_profiles: Vec::new(),
    })
}

/// What importing the sessions read last into `target` would do; writes
/// nothing.
#[tauri::command]
async fn session_import_preview(
    app: AppHandle,
    workspace: MadeFor,
    target: String,
    profiles: Vec<ProfileChoice>,
) -> Result<SessionPreview, String> {
    off_app(app, move |app| {
        session_import_preview_now(
            app.state::<Shell>(),
            app.state::<SessionFiles>(),
            &workspace,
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
    target: String,
    profiles: Vec<ProfileChoice>,
) -> Result<SessionPreview, String> {
    let mut import = session_import(&files, target, profiles)?;
    read_of(&shell, workspace, |workspace| {
        import.existing_profiles = existing_profiles(&shell, workspace);
        import.preview(workspace)
    })?
    .map_err(|error| error.to_string())
}

/// Imports the sessions read last. Existing hosts are only written if
/// listed in `replace` (the user confirmed them).
#[tauri::command]
async fn session_import_run(
    app: AppHandle,
    workspace: MadeFor,
    target: String,
    profiles: Vec<ProfileChoice>,
    replace: Vec<HostId>,
) -> Result<Edited<ImportReport>, String> {
    edit_off_main(app, move |app| {
        session_import_run_now(
            app.state::<Shell>(),
            app.state::<SessionFiles>(),
            &workspace,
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
    target: String,
    profiles: Vec<ProfileChoice>,
    replace: Vec<HostId>,
) -> Result<Edited<ImportReport>, String> {
    let mut import = session_import(&files, target, profiles)?;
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
struct NornirFiles(Mutex<Option<NornirImport>>);

impl NornirFiles {
    fn lock(&self) -> MutexGuard<'_, Option<NornirImport>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// How a Nornir import reads its files (#144): `ansible` for one Ansible
/// inventory in `hosts`, and `group_folders` (`first`, `last` or none) to
/// keep groups as folders.
#[derive(Debug, Default, serde::Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct NornirOptions {
    ansible: bool,
    group_folders: Option<String>,
}

/// Reads a Nornir simple inventory (a hosts file, and a groups and a
/// defaults file if given; or, with `ansible`, one Ansible inventory file in
/// `hosts`; `group_folders` is `first` or `last` to keep groups as folders)
/// and shows what importing it into `target` would
/// do; writes nothing.
#[tauri::command]
#[allow(clippy::too_many_arguments)]
fn nornir_import_preview(
    shell: State<'_, Shell>,
    files: State<'_, NornirFiles>,
    workspace: MadeFor,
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
    let preview = read_of(&shell, &workspace, |workspace| import.preview(workspace))?
        .map_err(|error| error.to_string())?;
    *files.lock() = Some(import);
    Ok(preview)
}

/// Runs the import the last preview showed. Existing hosts are only written
/// if listed in `replace` (the user confirmed them).
#[tauri::command]
fn nornir_import_run(
    shell: State<'_, Shell>,
    files: State<'_, NornirFiles>,
    workspace: MadeFor,
    replace: Vec<HostId>,
) -> Result<Edited<ImportReport>, String> {
    let import = files
        .lock()
        .clone()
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

/// The job plans on screen (#121), each under the id its pre-flight shows:
/// a start names one and runs exactly it, as the user saw and confirmed it,
/// even if the workspace changes meanwhile. Forgotten when its job starts,
/// its tab closes (`job_plan_forget`) or another workspace opens.
#[derive(Default)]
struct JobPlans(Mutex<KeptPlans>);

impl JobPlans {
    fn lock(&self) -> MutexGuard<'_, KeptPlans> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// A plan as a pre-flight gets it: with the id to start it by.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ShownPlan {
    id: PlanId,
    /// What identifies exactly what the job sends; `job_start` takes it back
    /// (#158).
    digest: String,
    #[serde(flatten)]
    plan: JobPlan,
}

/// Where job runs are kept: per user, outside every workspace.
struct Runs(RunStore);

/// What the one-time clean-up of kept runs did at this start (#94), until
/// the interface has been told.
struct RunsCleaned(Mutex<Option<enodix_core::job::results::CleanedRuns>>);

/// What the start's one-time clean-up of kept runs removed (answers to
/// secret-looking variables), once; `None` when it did nothing to tell
/// (not the first start, or no run held such an answer and none failed).
#[tauri::command]
fn runs_cleaned(cleaned: State<'_, RunsCleaned>) -> Option<enodix_core::job::results::CleanedRuns> {
    let mut held = cleaned.0.lock().unwrap_or_else(|e| e.into_inner());
    held.take()
        .filter(|done| done.runs > 0 || !done.failed.is_empty())
}

/// Where config backups are kept: per user, outside every workspace; and
/// where backups on login read the user's approvals and wait for the
/// answers to their questions (#89).
struct Configs(ConfigStore, LoginBackupGate);

/// Where the data was found at start, what moved and what to tell the user
/// (#128); holds the running copy's lock on the data folders.
struct DataMove(data_folders::Settled);

/// The folder named `name` beside `folder` (in the same parent).
fn beside(folder: &Path, name: &str) -> PathBuf {
    folder
        .parent()
        .map_or_else(|| PathBuf::from(name), |parent| parent.join(name))
}

/// What the start found about where the data is that the user should be
/// told (a move that failed or waits, data in both folders); empty when
/// nothing.
#[tauri::command]
fn data_notices(data: State<'_, DataMove>) -> Vec<data_folders::Notice> {
    data.0.notices.clone()
}

/// Why a workspace without an id cannot keep job runs or config backups.
fn no_workspace_id() -> String {
    format!(
        "job results and config backups are kept by the workspace's id, and this workspace has none: see {WORKSPACE_FILE}"
    )
}

/// The id of the workspace `made_for`, if it is the open one: its job runs
/// and config backups are kept under it.
fn workspace_id(shell: &Shell, made_for: &MadeFor) -> Result<String, String> {
    let guard = shell.workspace();
    let workspace = made_for.among(guard.as_ref())?;
    workspace
        .id()
        .map(str::to_string)
        .ok_or_else(no_workspace_id)
}

/// The masking rules of `host`'s configuration (#346): the built-in ones
/// and its platform's secret patterns.
fn mask_rules(shell: &Shell, host: &HostId) -> MaskRules {
    let guard = shell.workspace();
    MaskRules::of(
        guard
            .as_ref()
            .and_then(|workspace| workspace.host_platform(host)),
    )
}

/// Plans in the open workspace, marks the hosts whose host keys the run
/// would refuse as the app's known hosts are now (#129: advice; the run
/// decides), and keeps the plan for `job_start`, under the id it is shown
/// with.
fn keep_plan(
    shell: &Shell,
    made_for: &MadeFor,
    plans: &JobPlans,
    manager: &SessionManager,
    target: JobTarget,
    plan: impl FnOnce(&Workspace, &Profiles<'_>) -> Result<JobPlan, String>,
) -> Result<ShownPlan, String> {
    // A lock while it is worked out keeps nothing of it (#96), and a lock
    // between its start and the job plans' forgetting runs no host of it.
    let as_of = plans.lock().locks();
    let logins_as_of = manager.logins_generation();
    let kept = {
        // Held: no change of a login comes in between.
        let guard = shell.hold_workspace();
        let workspace = made_for.among(guard.as_ref())?;
        let mut plan = plan(workspace, &shell.profiles(workspace))?;
        plan.check_host_keys(&manager.known_hosts());
        plan.check_platforms(&shell.approvals);
        KeptPlan {
            workspace: workspace.id().map(str::to_string),
            plan,
            target,
            logins_as_of: Some(logins_as_of),
        }
    };
    let plan = kept.plan.clone();
    let id = plans
        .lock()
        .keep_as_of(kept, as_of)
        .map_err(|refused| refused.to_string())?;
    let digest = plan.digest();
    Ok(ShownPlan { id, digest, plan })
}

/// The pre-flight list of running `step` on `target` in the open
/// workspace: who runs, who is skipped and why, the production hosts, and
/// the snippet variables still to ask for. Connects to nothing; kept for
/// `job_start` under the id it carries.
#[tauri::command]
async fn job_plan(
    app: AppHandle,
    workspace: MadeFor,
    target: JobTarget,
    step: JobStep,
    settings: Option<JobSettings>,
    // The saved job it is a run of, planned again with other answers (#602).
    saved_job: Option<String>,
) -> Result<ShownPlan, String> {
    off_app(app, move |app| {
        job_plan_now(
            app.state::<Shell>(),
            app.state::<JobPlans>(),
            app.state::<SessionManager>(),
            &workspace,
            target,
            step,
            settings,
            saved_job,
        )
    })
    .await?
}

#[allow(clippy::too_many_arguments)]
fn job_plan_now(
    shell: State<'_, Shell>,
    plans: State<'_, JobPlans>,
    manager: State<'_, SessionManager>,
    workspace: &MadeFor,
    target: JobTarget,
    step: JobStep,
    settings: Option<JobSettings>,
    saved_job: Option<String>,
) -> Result<ShownPlan, String> {
    keep_plan(
        &shell,
        workspace,
        &plans,
        &manager,
        target.clone(),
        |workspace, profiles| {
            job::plan(workspace, profiles, &target, &step)
                .and_then(|plan| plan.with_settings(&settings.unwrap_or_default()))
                .map(|plan| plan.of_saved_job(workspace, saved_job.as_deref()))
                .map_err(|error| error.to_string())
        },
    )
}

/// Forgets the kept plan `plan` (its tab closed, or planned again).
#[tauri::command]
fn job_plan_forget(plans: State<'_, JobPlans>, plan: PlanId) {
    plans.lock().forget(plan);
}

/// A kept run planned again for "Run again".
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct PlannedAgain {
    target: JobTarget,
    plan: ShownPlan,
}

/// Plans the kept run `run` again on its target, as the open workspace is
/// now; kept for `job_start` like `job_plan`'s. `not_tried`: only on the
/// hosts it did not try, as another one refused the password (#488).
#[tauri::command]
async fn job_run_again(
    app: AppHandle,
    workspace: MadeFor,
    run: String,
    not_tried: Option<bool>,
) -> Result<PlannedAgain, String> {
    off_app(app, move |app| {
        job_run_again_now(
            app.state::<Shell>(),
            app.state::<Runs>(),
            app.state::<JobPlans>(),
            app.state::<SessionManager>(),
            &workspace,
            run,
            not_tried.unwrap_or(false),
        )
    })
    .await?
}

fn job_run_again_now(
    shell: State<'_, Shell>,
    runs: State<'_, Runs>,
    plans: State<'_, JobPlans>,
    manager: State<'_, SessionManager>,
    workspace: &MadeFor,
    run: String,
    not_tried: bool,
) -> Result<PlannedAgain, String> {
    let mut stored = runs
        .0
        .run(&workspace_id(&shell, workspace)?, &run)
        .map_err(|error| error.to_string())?;
    if not_tried {
        stored.target = stored.not_tried().ok_or("the run tried all of its hosts")?;
    }
    let plan = keep_plan(
        &shell,
        workspace,
        &plans,
        &manager,
        stored.target.clone(),
        |workspace, profiles| {
            job::plan_again(workspace, profiles, &stored).map_err(|error| error.to_string())
        },
    )?;
    Ok(PlannedAgain {
        target: stored.target,
        plan,
    })
}

/// Saves a job under a name in the workspace's jobs file, in place of
/// `shown`, the job as the window shows it, or as a new one. A rename
/// takes the job's schedules in this folder along (#329), off the main
/// thread; the result says so, or why it could not.
#[tauri::command]
async fn saved_job_save(
    app: AppHandle,
    workspace: MadeFor,
    shown: Option<SavedJob>,
    job: SavedJob,
) -> Result<Edited<Option<String>>, Refused> {
    edit_off_main(app, move |app| {
        saved_job_save_now(
            &app.state::<Shell>(),
            &app.state::<schedules::Schedules>(),
            &workspace,
            shown,
            job,
        )
    })
    .await?
}

fn saved_job_save_now(
    shell: &Shell,
    schedules: &schedules::Schedules,
    workspace: &MadeFor,
    shown: Option<SavedJob>,
    job: SavedJob,
) -> Result<Edited<Option<String>>, Refused> {
    let open = schedules::open_workspace(shell, workspace).ok();
    let edited = edit(shell, workspace, |workspace| {
        workspace.save_job(shown.as_ref(), &job)
    })?;
    let result = shown
        .filter(|shown| shown.name != job.name)
        .and_then(|shown| schedules::job_renamed(schedules, open.as_ref(), &shown.name, &job.name));
    Ok(Edited {
        workspace: edited.workspace,
        result,
    })
}

/// The variables of `step`'s answers a saved job does not keep (#126):
/// their names look like secrets, so they are asked at each run.
#[tauri::command]
fn saved_job_secret_answers(step: JobStep) -> Vec<String> {
    enodix_core::workspace::secret_answers(&step)
}

/// Deletes the saved job `shown`, as the window shows it, from the
/// workspace's jobs file, and its schedules in this folder (#329), off the
/// main thread; the result says so, or why they could not go.
#[tauri::command]
async fn saved_job_delete(
    app: AppHandle,
    workspace: MadeFor,
    shown: SavedJob,
) -> Result<Edited<Option<String>>, Refused> {
    edit_off_main(app, move |app| {
        saved_job_delete_now(
            &app.state::<Shell>(),
            &app.state::<schedules::Schedules>(),
            &workspace,
            &shown,
        )
    })
    .await?
}

fn saved_job_delete_now(
    shell: &Shell,
    schedules: &schedules::Schedules,
    workspace: &MadeFor,
    shown: &SavedJob,
) -> Result<Edited<Option<String>>, Refused> {
    let open = schedules::open_workspace(shell, workspace).ok();
    let edited = edit(shell, workspace, |workspace| workspace.delete_job(shown))?;
    Ok(Edited {
        workspace: edited.workspace,
        result: schedules::job_deleted(schedules, open.as_ref(), &shown.name),
    })
}

/// Plans the saved job `name` as the open workspace is now (refused, saying
/// what is gone, if its step or target is); kept for `job_start` like
/// `job_plan`'s.
#[tauri::command]
async fn saved_job_plan(
    app: AppHandle,
    workspace: MadeFor,
    name: String,
) -> Result<PlannedAgain, String> {
    off_app(app, move |app| {
        saved_job_plan_now(
            app.state::<Shell>(),
            app.state::<JobPlans>(),
            app.state::<SessionManager>(),
            &workspace,
            name,
        )
    })
    .await?
}

fn saved_job_plan_now(
    shell: State<'_, Shell>,
    plans: State<'_, JobPlans>,
    manager: State<'_, SessionManager>,
    workspace: &MadeFor,
    name: String,
) -> Result<PlannedAgain, String> {
    let (target, plan) = {
        let guard = shell.hold_workspace();
        let workspace = workspace.among(guard.as_ref())?;
        job::plan_saved(workspace, &shell.profiles(workspace), &name)
            .map_err(|error| error.to_string())?
    };
    let plan = keep_plan(
        &shell,
        workspace,
        &plans,
        &manager,
        target.clone(),
        |_, _| Ok(plan),
    )?;
    Ok(PlannedAgain { target, plan })
}

/// A started job: its id (for `job_cancel`) and its kept run's.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct StartedJob {
    id: u64,
    run: String,
}

/// The record of live jobs, shared by every window (#77).
#[derive(Default)]
struct Live(Mutex<LiveJobs>);

impl Live {
    fn lock(&self) -> MutexGuard<'_, LiveJobs> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// A job's event as every window gets it: `number` counts from 1, so a
/// window that read the job's record applies only later ones.
#[derive(Serialize, Clone)]
struct JobBroadcast {
    id: u64,
    number: u64,
    event: JobEvent,
}

/// Every job started in this app run and not forgotten, with what it has
/// reported so far.
#[tauri::command]
fn jobs_live(live: State<'_, Arc<Live>>) -> Vec<LiveJob> {
    live.lock().jobs().to_vec()
}

/// Forgets the finished jobs other than the one keeping the run `keep`
/// (their runs stay on disk).
#[tauri::command]
fn jobs_forget_finished(live: State<'_, Arc<Live>>, keep: Option<String>) {
    live.lock().forget_finished(keep.as_deref());
}

/// Starts the kept plan `plan` (the one its pre-flight showed), with its
/// own sessions (never logged, never a terminal's), at most `parallel`
/// hosts at once (default: the plan's), keeping its run on disk. Refused
/// if the plan is no longer kept (plan again), if it has production
/// hosts that `confirmed_production` (the production hosts its pre-flight's
/// user confirmed) does not all name, or if it sends a line the command
/// guard asks about (#120) and `confirmed_guarded` is not set. It is recorded in `Live` (`label` =
/// what it runs on) and announced to every window (`job-started`), and its
/// progress is broadcast (`job-event`) until `finished`, whoever listens.
#[tauri::command]
#[allow(clippy::too_many_arguments)]
async fn job_start(
    app: AppHandle,
    shell: State<'_, Shell>,
    preferred: State<'_, UserPreferences>,
    manager: State<'_, SessionManager>,
    plans: State<'_, JobPlans>,
    runs: State<'_, Runs>,
    configs: State<'_, Configs>,
    jobs: State<'_, RunningJobs>,
    live: State<'_, Arc<Live>>,
    python: State<'_, Arc<python::PythonSetup>>,
    agent: State<'_, AgentRequests>,
    plan: PlanId,
    confirmed_production: Vec<HostId>,
    // Absent: not confirmed.
    confirmed_guarded: Option<bool>,
    parallel: Option<usize>,
    label: String,
    // The digest the pre-flight showed; the interface always sends it.
    // Absent, the plan is not checked, as for the command-line tool.
    previewed: Option<String>,
    // Every host is logged in to, also after one refused the password
    // (#488). Absent: the others are not tried then.
    go_on_anyway: Option<bool>,
) -> Result<StartedJob, String> {
    let root = shell
        .workspace()
        .as_ref()
        .map(|workspace| workspace.root().display().to_string())
        .ok_or("no workspace is open")?;
    let guard = GuardAnswer {
        confirmed: confirmed_guarded.unwrap_or(false),
        outside_production: preferred.lock().guard_outside_production,
    };
    let peeked = plans
        .lock()
        .ready(plan, &confirmed_production, guard)
        .map_err(|refused| refused.to_string())?
        .plan
        .clone();
    // A script job runs with the interpreter as it is now (checked here,
    // which takes a moment, before the plan is taken).
    let script = match peeked.step {
        ref step if step.runs_script() => {
            let python = python.inner().clone();
            let mut options = tauri::async_runtime::spawn_blocking(move || python.script_options())
                .await
                .map_err(|error| error.to_string())??;
            // The job's processes get its token for its hosts' logins.
            options.agent = Some(agent.0.clone());
            // Its tunnels go over the app's own connections (#125).
            options.tunnels = Some(jumps::tunnel_planner(&app, root.clone()));
            Some(options)
        }
        _ => None,
    };
    let mut plans = plans.lock();
    // Kept since the look before the interpreter check (a plan under an
    // id never changes).
    let planned = plans
        .ready(plan, &confirmed_production, guard)
        .map_err(|refused| refused.to_string())?
        .clone();
    let workspace = planned.workspace.clone().ok_or_else(no_workspace_id)?;
    let options = JobOptions {
        parallel: parallel.unwrap_or(planned.plan.default_parallel),
        configs: Some(configs.0.clone()),
        script,
        approvals: shell.approvals.clone(),
        // The lines the pre-flight showed: a plan that sends others is
        // refused (#158).
        previewed,
        logins_as_of: planned.logins_as_of,
        go_on_anyway: go_on_anyway.unwrap_or(false),
        ..JobOptions::default()
    };
    // A start that would be refused keeps no run.
    job::check(&planned.plan, &options).map_err(|error| error.to_string())?;
    let recorder = runs
        .0
        .begin(&workspace, &planned.target, &planned.plan)
        .map_err(|error| format!("the run cannot be kept, so the job did not start: {error}"))?;
    let mut started = planned.plan.clone();
    // The lines were shown before the start: `jobs_live` stays small.
    for host in &mut started.hosts {
        host.lines.clear();
    }
    let mut job = job::start(&manager, planned.plan, options).map_err(|e| e.to_string())?;
    // Started: the plan is used up (a refused start keeps it).
    plans.forget(plan);
    drop(plans);
    let plan = started;
    // Running until its end is kept; closing the app ends it (#124).
    let mut recorder = jobs.follow(job.canceller(), recorder);
    let id = recorder.id();
    let run = recorder.run().to_string();
    let record = live
        .lock()
        .start(NewLiveJob {
            id,
            workspace: root,
            run: run.clone(),
            label,
            target: planned.target,
            plan,
        })
        .clone();
    let _ = app.emit(JOB_STARTED_EVENT, &record);
    let live = Arc::clone(&live);
    tauri::async_runtime::spawn(async move {
        let mut unkept = false;
        // The job keeps running whether or not a window listens.
        while let Some(event) = job.next().await {
            if let Err(error) = recorder.record(&event) {
                if !unkept {
                    eprintln!("the job run {} is not kept whole: {error}", recorder.run());
                    unkept = true;
                }
            }
            let number = live.lock().record(id, &event);
            if let Some(number) = number {
                let _ = app.emit(JOB_EVENT, JobBroadcast { id, number, event });
            }
        }
        // Ended: its own run counts as one now.
        drop(recorder);
        delete_old_runs(&app);
    });
    Ok(StartedJob { id, run })
}

/// Cancels the running job `id`: its sessions close, unfinished hosts end
/// cancelled with the output they had. Nothing happens if it has ended.
#[tauri::command]
fn job_cancel(jobs: State<'_, RunningJobs>, id: u64) {
    jobs.cancel(id);
}

/// The open workspace's kept runs, and which of them still run.
#[derive(Serialize)]
struct RunsView {
    #[serde(flatten)]
    list: RunList,
    running: Vec<String>,
    /// As of before they were read ([`RunStore::mark`]).
    mark: String,
}

/// The open workspace's kept runs, newest first (none without an id).
#[tauri::command]
async fn job_runs(app: AppHandle) -> Result<RunsView, String> {
    // Off the window's thread: read again every few seconds while a
    // schedule's run goes on (#602).
    off_app(app, move |app| {
        job_runs_now(&app.state::<Shell>(), &app.state::<Runs>())
    })
    .await?
}

/// The id of the open workspace, if it has one.
fn open_workspace_id(shell: &Shell) -> Result<Option<String>, String> {
    let guard = shell.workspace();
    let workspace = guard.as_ref().ok_or("no workspace is open")?;
    Ok(workspace.id().map(str::to_string))
}

fn job_runs_now(shell: &Shell, runs: &Runs) -> Result<RunsView, String> {
    let Some(id) = open_workspace_id(shell)? else {
        return Ok(RunsView {
            list: RunList {
                runs: Vec::new(),
                damaged: Vec::new(),
            },
            running: Vec::new(),
            mark: String::new(),
        });
    };
    Ok(RunsView {
        mark: runs.0.mark(&id).map_err(|error| error.to_string())?,
        list: runs.0.list(&id).map_err(|error| error.to_string())?,
        running: runs.0.running(&id),
    })
}

/// The mark of the open workspace's kept runs as they are now (#602): once it
/// is not the one the runs were listed with, another program (a schedule's)
/// added one, or one it keeps went on or ended.
#[tauri::command]
async fn job_runs_mark(app: AppHandle) -> Result<String, String> {
    off_app(app, move |app| {
        open_workspace_id(&app.state::<Shell>())?.map_or(Ok(String::new()), |id| {
            let runs = app.state::<Runs>();
            runs.0.mark(&id).map_err(|error| error.to_string())
        })
    })
    .await?
}

/// What was done on `day` (`YYYY-MM-DD`; none: today) from this computer,
/// newest first: job runs, snippet steps and confirmed pastes (#153).
#[tauri::command]
async fn activity_day(app: AppHandle, day: Option<String>) -> Result<Vec<ActivityEntry>, String> {
    off_app(app, move |app| {
        app.state::<ActivityLog>()
            .day(&day.unwrap_or_else(ActivityLog::today))
            .map_err(|error| error.to_string())
    })
    .await?
}

/// The preview last made of a "Fill in from devices" run: applying it
/// writes what it showed (compared again with the hosts as they are then).
struct EnrichPreviews(Mutex<Option<KeptPreview>>);

/// A preview with the workspace (its root) and the run it was made for.
struct KeptPreview {
    root: PathBuf,
    run: String,
    preview: EnrichPreview,
}

impl EnrichPreviews {
    fn lock(&self) -> MutexGuard<'_, Option<KeptPreview>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// What filling in the facts of the kept run `run` would change in the
/// open workspace; kept for `enrich_apply`.
#[tauri::command]
fn enrich_preview(
    shell: State<'_, Shell>,
    runs: State<'_, Runs>,
    previews: State<'_, EnrichPreviews>,
    workspace: MadeFor,
    run: String,
) -> Result<EnrichPreview, String> {
    let stored = runs
        .0
        .run(&workspace_id(&shell, &workspace)?, &run)
        .map_err(|error| error.to_string())?;
    let guard = shell.workspace();
    let workspace = workspace.among(guard.as_ref())?;
    let preview = enrich::preview_run(workspace, &stored).map_err(|error| error.to_string())?;
    *previews.lock() = Some(KeptPreview {
        root: workspace.root().to_path_buf(),
        run,
        preview: preview.clone(),
    });
    Ok(preview)
}

/// Fills in the preview made last of the run `run`: every empty field, and
/// typed values only on the hosts in `replace`.
#[tauri::command]
fn enrich_apply(
    shell: State<'_, Shell>,
    previews: State<'_, EnrichPreviews>,
    workspace: MadeFor,
    run: String,
    replace: Vec<HostId>,
) -> Result<Edited<EnrichReport>, String> {
    let mut guard = shell.hold_workspace();
    let workspace = workspace.among_mut(guard.as_mut())?;
    // Only the preview of this run in this workspace: another workspace
    // may have hosts with the same ids.
    let preview = match previews.lock().as_ref() {
        Some(kept) if kept.run == run && kept.root == workspace.root() => kept.preview.clone(),
        _ => return Err("this run has not been previewed here: review it again".into()),
    };
    let report = enrich::apply(workspace, &preview, &replace);
    Ok(Edited {
        workspace: shell.view(workspace),
        result: report,
    })
}

/// One kept run of the open workspace.
#[tauri::command]
fn job_run(
    shell: State<'_, Shell>,
    runs: State<'_, Runs>,
    workspace: MadeFor,
    run: String,
) -> Result<StoredRun, String> {
    runs.0
        .run(&workspace_id(&shell, &workspace)?, &run)
        .map_err(|error| error.to_string())
}

/// One host's output in a kept run of the open workspace.
#[tauri::command]
fn job_run_output(
    shell: State<'_, Shell>,
    runs: State<'_, Runs>,
    workspace: MadeFor,
    output: OutputRef,
) -> Result<String, String> {
    runs.0
        .output(&workspace_id(&shell, &workspace)?, &output)
        .map_err(|error| error.to_string())
}

/// The hosts of a kept run whose output holds `text`, ignoring case.
#[tauri::command]
fn job_run_search(
    shell: State<'_, Shell>,
    runs: State<'_, Runs>,
    workspace: MadeFor,
    run: String,
    text: String,
) -> Result<Vec<SearchHit>, String> {
    runs.0
        .search(&workspace_id(&shell, &workspace)?, &run, &text)
        .map_err(|error| error.to_string())
}

/// A line diff of two hosts' output (of one run, or of two).
#[tauri::command]
fn job_compare(
    shell: State<'_, Shell>,
    runs: State<'_, Runs>,
    workspace: MadeFor,
    old: OutputRef,
    new: OutputRef,
) -> Result<Vec<DiffLine>, String> {
    runs.0
        .compare(&workspace_id(&shell, &workspace)?, &old, &new)
        .map_err(|error| error.to_string())
}

/// Copies a kept run into `folder`; the copy's path.
#[tauri::command]
fn job_run_export(
    shell: State<'_, Shell>,
    runs: State<'_, Runs>,
    workspace: MadeFor,
    run: String,
    folder: PathBuf,
) -> Result<String, String> {
    runs.0
        .export(&workspace_id(&shell, &workspace)?, &run, &folder)
        .map(|copy| copy.display().to_string())
        .map_err(|error| error.to_string())
}

/// Deletes a kept run from disk; refused while it runs.
#[tauri::command]
async fn job_run_delete(app: AppHandle, workspace: MadeFor, run: String) -> Result<(), String> {
    // Off the window's thread: the log folder that is told (#495) can be on
    // another computer.
    off_app(app, move |app| {
        let id = workspace_id(&app.state::<Shell>(), &workspace)?;
        let runs = app.state::<Runs>();
        runs.0.delete(&id, &run).map_err(|error| error.to_string())
    })
    .await?
}

/// The saved jobs of the open workspace, whose newest runs stay whatever
/// their age.
fn known_jobs(app: &AppHandle) -> Option<KnownJobs> {
    let shell = app.state::<Shell>();
    let guard = shell.workspace();
    guard.as_ref().and_then(KnownJobs::of)
}

/// Deletes the job runs older than the preference keeps (#510), on a thread
/// of its own, and tells every window if any went.
fn delete_old_runs(app: &AppHandle) {
    let app = app.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let (Some(preferred), Some(runs)) =
            (app.try_state::<UserPreferences>(), app.try_state::<Runs>())
        else {
            return;
        };
        let days = preferred.lock().run_keep_days;
        let old = runs.0.delete_older_than(days, known_jobs(&app).as_ref());
        for error in &old.failed {
            eprintln!("an old job run could not be deleted: {error}");
        }
        if old.deleted > 0 {
            let _ = app.emit(RUNS_DELETED_EVENT, old.deleted);
        }
    });
}

/// How many job runs keeping them for `days` days would delete now (#510):
/// asked before the preference is saved.
#[tauri::command]
async fn job_runs_older_than(app: AppHandle, days: u32) -> Result<usize, String> {
    tauri::async_runtime::spawn_blocking(move || {
        app.state::<Runs>()
            .0
            .count_older_than(days, known_jobs(&app).as_ref())
    })
    .await
    .map_err(|error| error.to_string())
}

/// The kept versions of the open workspace's host `host`'s configuration,
/// newest first (none without a workspace id).
#[tauri::command]
fn config_versions(
    shell: State<'_, Shell>,
    configs: State<'_, Configs>,
    workspace: MadeFor,
    host: HostId,
) -> Result<Vec<ConfigVersion>, String> {
    let guard = shell.workspace();
    let workspace = workspace.among(guard.as_ref())?;
    let Some(id) = workspace.id() else {
        return Ok(Vec::new());
    };
    configs
        .0
        .versions(id, &host)
        .map_err(|error| error.to_string())
}

/// The open workspace's hosts that have kept configurations, in tree order
/// (hosts, then subfolders), each with what its last backup did (none
/// without a workspace id).
#[tauri::command]
fn config_backed_up(
    shell: State<'_, Shell>,
    configs: State<'_, Configs>,
) -> Result<Vec<BackedUpHost>, String> {
    fn walk(folder: &enodix_core::workspace::Folder, ids: &mut Vec<HostId>) {
        ids.extend(folder.hosts.iter().map(|host| host.id.clone()));
        for child in &folder.folders {
            walk(child, ids);
        }
    }
    let guard = shell.workspace();
    let workspace = guard.as_ref().ok_or("no workspace is open")?;
    let Some(id) = workspace.id() else {
        return Ok(Vec::new());
    };
    let mut hosts = Vec::new();
    walk(workspace.tree(), &mut hosts);
    configs
        .0
        .backed_up(id, &hosts)
        .map_err(|error| error.to_string())
}

/// The text of one kept version of a host's configuration.
#[tauri::command]
fn config_version(
    shell: State<'_, Shell>,
    configs: State<'_, Configs>,
    workspace: MadeFor,
    host: HostId,
    version: String,
) -> Result<String, String> {
    configs
        .0
        .read(&workspace_id(&shell, &workspace)?, &host, &version)
        .map_err(|error| error.to_string())
}

/// A line diff of two kept versions of a host's configuration.
#[tauri::command]
fn config_diff(
    shell: State<'_, Shell>,
    configs: State<'_, Configs>,
    workspace: MadeFor,
    host: HostId,
    old: String,
    new: String,
) -> Result<Vec<DiffLine>, String> {
    configs
        .0
        .diff(&workspace_id(&shell, &workspace)?, &host, &old, &new)
        .map_err(|error| error.to_string())
}

/// Searches the newest version of every host's configuration in the open
/// workspace (in tree order) for a text or a regular expression; the
/// files are read off the interface's thread (#163). Nothing without a
/// workspace id.
#[tauri::command]
async fn config_search(
    shell: State<'_, Shell>,
    configs: State<'_, Configs>,
    workspace: MadeFor,
    search: ConfigSearch,
) -> Result<ConfigSearchResults, String> {
    fn walk(folder: &enodix_core::workspace::Folder, ids: &mut Vec<HostId>) {
        ids.extend(folder.hosts.iter().map(|host| host.id.clone()));
        for child in &folder.folders {
            walk(child, ids);
        }
    }
    let (id, hosts) = {
        let guard = shell.workspace();
        let workspace = workspace.among(guard.as_ref())?;
        let Some(id) = workspace.id() else {
            return Ok(ConfigSearchResults::default());
        };
        let mut hosts = Vec::new();
        walk(workspace.tree(), &mut hosts);
        (id.to_string(), hosts)
    };
    configs
        .0
        .search(&id, &hosts, search)
        .await
        .map_err(|error| error.to_string())
}

/// A line diff of the newest configurations of two hosts (`first` old,
/// `second` new).
#[tauri::command]
fn config_compare_hosts(
    shell: State<'_, Shell>,
    configs: State<'_, Configs>,
    workspace: MadeFor,
    first: HostId,
    second: HostId,
) -> Result<HostComparison, String> {
    configs
        .0
        .compare_hosts(&workspace_id(&shell, &workspace)?, &first, &second)
        .map_err(|error| error.to_string())
}

/// Copies one kept version of a host's configuration into `folder`; the
/// copy's path.
#[tauri::command]
fn config_export(
    shell: State<'_, Shell>,
    configs: State<'_, Configs>,
    preferred: State<'_, UserPreferences>,
    workspace: MadeFor,
    host: HostId,
    version: String,
    folder: PathBuf,
) -> Result<String, String> {
    let masked = preferred.lock().config_export_mask_secrets;
    let rules = masked.then(|| mask_rules(&shell, &host));
    configs
        .0
        .export_masked(
            &workspace_id(&shell, &workspace)?,
            &host,
            &version,
            &folder,
            rules.as_ref(),
        )
        .map(|copy| copy.display().to_string())
        .map_err(|error| error.to_string())
}

/// The text of one kept version as it leaves the app for the clipboard
/// (#163): with its secrets masked when the preference says so.
#[tauri::command]
fn config_text_for_export(
    shell: State<'_, Shell>,
    configs: State<'_, Configs>,
    preferred: State<'_, UserPreferences>,
    workspace: MadeFor,
    host: HostId,
    version: String,
) -> Result<String, String> {
    let masked = preferred.lock().config_export_mask_secrets;
    let rules = masked.then(|| mask_rules(&shell, &host));
    configs
        .0
        .read_for_export(
            &workspace_id(&shell, &workspace)?,
            &host,
            &version,
            rules.as_ref(),
        )
        .map_err(|error| error.to_string())
}

/// Saves a terminal's scrollback, as the interface collected it, to the file
/// the user picked (#105).
#[tauri::command]
fn scrollback_save(path: PathBuf, text: String) -> Result<(), String> {
    enodix_core::scrollback::save_text(&path, &text).map_err(|error| error.to_string())
}

/// Opens a session. Output arrives on `on_output` as raw bytes, already
/// batched by the core, state changes on `on_state`, questions the server
/// asks while logging in on `on_prompt` (answered with `session_answer`),
/// host keys to decide on on `on_host_key` (decided with
/// `session_decide_host_key`), and the algorithms each connection agreed on
/// (just before `connected`) on `on_algorithms`, and why its log could not
/// be written (the session goes on) on `on_log_failure`; terminal data
/// never goes through the event system.
/// The events reach the interface through the session's relay (#83), and
/// the interface acknowledges output with `session_acknowledge`, naming
/// the consumer key returned here. The session is shown in the window that
/// opens it, in its tab `tab`.
/// `name` and `title` are what its tab and header show: the app keeps them
/// with the host's facts as its record (`SessionRecord`, #84), which any
/// window showing the session reads.
/// Returns the session's id, the consumer key, whether the session is
/// encrypted (telnet is not) and its record.
// One argument per channel is how Tauri commands receive them.
#[allow(clippy::too_many_arguments)]
#[tauri::command]
async fn session_open(
    app: AppHandle,
    window: WebviewWindow,
    manager: State<'_, SessionManager>,
    shell: State<'_, Shell>,
    configs: State<'_, Configs>,
    tabs: State<'_, Tabs>,
    relays: State<'_, SessionRelays>,
    records: State<'_, SessionRecords>,
    target: ConnectTarget,
    tab: TabId,
    name: String,
    title: String,
    size: Size,
    on_output: Channel<InvokeResponseBody>,
    on_state: Channel<StateMessage>,
    on_prompt: Channel<LoginPrompt>,
    on_host_key: Channel<HostKeyQuestion>,
    on_agent_forwarding: Channel<AgentForwardingQuestion>,
    on_remote_forward: Channel<RemoteForwardQuestion>,
    on_algorithms: Channel<Vec<NegotiatedAlgorithms>>,
    on_log_failure: Channel<String>,
    on_backup: Channel<LoginBackupOutcome>,
    python: State<'_, Arc<python::PythonSetup>>,
    preferred: State<'_, UserPreferences>,
    ticket: Option<String>,
    restored: Option<bool>,
    // It is one of many the user asked for in one go, at this time: the
    // milliseconds since 1970 (#488). Absent: it was opened by itself.
    together: Option<u64>,
) -> Result<Opened, String> {
    let window = calling_window(&window)?;
    // A tab a restored layout made opens no session until the core has
    // released it: nothing the window sends gets round the rule (#104).
    tabs.lock()
        .check_open(window, tab)
        .map_err(|error| error.to_string())?;
    // A lock while the login is worked out keeps nothing of it (#96).
    let logins_as_of = manager.logins_generation();
    // `held`: the workspace, for one of its hosts, until its session is
    // recorded, so that a rename finds the session and no change of its
    // login comes in between.
    let (made, mut options, record, held) = match target {
        ConnectTarget::Quick {
            host,
            port,
            username,
            login,
            jump_host,
            workspace,
            legacy_crypto,
            terminal_type,
        } => {
            let log = Some(quick_log(&shell, &host, ticket.as_deref()));
            let quick = QuickSsh {
                host,
                port,
                username,
                login: login.into(),
                jump_host,
                legacy_crypto,
                terminal_type,
            };
            let target = {
                // Held while its jump host's login is read.
                let guard = shell.hold_workspace();
                let open = quick_workspace(&quick.jump_host, workspace, guard.as_ref())?;
                let profiles = open.map(|workspace| shell.profiles(workspace));
                quick_ssh_target(profiles.as_ref(), quick).map_err(|error| error.to_string())?
            };
            let target = SessionTarget::Ssh(target);
            let record = SessionRecord::new(&name, &title).through(&target);
            (Made::Quick(target), quick_options(log), record, None)
        }
        ConnectTarget::QuickTelnet {
            host,
            port,
            jump_host,
            workspace,
            terminal_type,
        } => {
            let log = Some(quick_log(&shell, &host, ticket.as_deref()));
            let quick = QuickTelnet {
                host,
                port,
                jump_host,
                terminal_type,
            };
            let target = {
                let guard = shell.hold_workspace();
                let open = quick_workspace(&quick.jump_host, workspace, guard.as_ref())?;
                let profiles = open.map(|workspace| shell.profiles(workspace));
                quick_telnet_target(profiles.as_ref(), quick).map_err(|error| error.to_string())?
            };
            let target = SessionTarget::Telnet(target);
            let record = SessionRecord::new(&name, &title).through(&target);
            (Made::Quick(target), quick_options(log), record, None)
        }
        ConnectTarget::QuickSerial { port, parameters } => {
            let log = Some(quick_log(&shell, &port, ticket.as_deref()));
            let target = SessionTarget::Serial(SerialTarget { port, parameters });
            (
                Made::Quick(target),
                quick_options(log),
                SessionRecord::new(&name, &title),
                None,
            )
        }
        ConnectTarget::Local { shell: which } => {
            // Never lists WSL: opening a shell starts no `wsl.exe` of its own.
            // It looks at the disk, so not while the preferences are held:
            // the window's own thread waits for them.
            let (default, own) = {
                let preferences = preferred.lock();
                (
                    preferences.local_shell.clone(),
                    preferences.own_shells.clone(),
                )
            };
            let picked = local_shell_for(Some(&which.unwrap_or(default)), &own)?;
            let (folder, environment) = local_start(&shell, &python);
            let target = SessionTarget::Local(picked.target(folder, environment));
            // Not logged: it shows the user's own computer, not a device.
            (
                Made::Quick(target),
                OpenOptions::default(),
                SessionRecord::new(&name, &title),
                None,
            )
        }
        ConnectTarget::SystemSsh { workspace, id } => {
            // The client is asked what it knows by the session, in the tab
            // (#413), not here: a slow first answer would hold the tab back.
            // Before the workspace is held below: it reads it too. Only its
            // environment: the client starts in its own private folder.
            let (_, environment) = local_start(&shell, &python);
            let guard = shell.hold_workspace();
            let workspace = workspace.among(guard.as_ref())?;
            let profiles = shell.profiles(workspace);
            let host = profiles
                .system_ssh_host(&id)
                .map_err(|error| error.to_string())?;
            // Its host key is checked against the app's (#129), asked over
            // the pane as for an SSH session when there is none yet. A host
            // behind jump hosts is reached through a tunnel the session
            // opens over them, with the app's own SSH.
            let jump_host = host
                .jumps
                .as_ref()
                .and_then(|jumps| jumps.jump_hosts.last())
                .map(|jump| jump.name.clone());
            let target =
                SessionTarget::SystemSsh(system_ssh_target_asking(None, &host, environment));
            let mut record =
                SessionRecord::for_host(workspace, &id, Transport::Local, &name, &title)
                    .unwrap_or_else(|| SessionRecord::new(&name, &title))
                    .insecure(SYSTEM_SSH_WARNING);
            // The header says which jump host it goes through, as an SSH
            // session's does, and the proxy the first one is reached through.
            record.jump_host = jump_host;
            record = record.through(&target);
            // Logged like any session (#129, #151): what the terminal shows.
            // The target gives the header the host's address and port, the
            // protocol "system ssh" and the client it runs.
            let options = OpenOptions {
                log: shell
                    .log_folder(Some(workspace))
                    .host_log(workspace, &id)
                    .map(|log| log.with_ticket(ticket.as_deref())),
                // Its jump hosts log in through the app: the user is there
                // to touch a security key (#124).
                attended: true,
                ..OpenOptions::default()
            };
            (Made::Quick(target), options, record, Some(guard))
        }
        ConnectTarget::Host {
            workspace,
            id,
            credentials,
        } => {
            let typed = credentials
                .map(|Prompted { username, password }| TypedLogin { username, password });
            host_made(
                &shell,
                &configs,
                &workspace,
                id,
                HostWay::Ssh { typed },
                &name,
                &title,
                ticket.as_deref(),
            )?
        }
        ConnectTarget::Telnet { workspace, id } => host_made(
            &shell,
            &configs,
            &workspace,
            id,
            HostWay::Telnet,
            &name,
            &title,
            ticket.as_deref(),
        )?,
        ConnectTarget::Raw { workspace, id } => host_made(
            &shell,
            &configs,
            &workspace,
            id,
            HostWay::Raw,
            &name,
            &title,
            ticket.as_deref(),
        )?,
        ConnectTarget::Serial { workspace, id } => host_made(
            &shell,
            &configs,
            &workspace,
            id,
            HostWay::Serial,
            &name,
            &title,
            ticket.as_deref(),
        )?,
    };
    // The app opens a layout's tabs, many at once: they do not each try a
    // login their jump host has just refused (#125).
    if restored.unwrap_or_default() {
        options.jumps = JumpUse::restored();
    }
    // One of them finds out whether a stored password is right before the
    // others send it (#488).
    let asked = together.map(std::time::Duration::from_millis);
    if let Some(asked) = asked.and_then(|asked| std::time::UNIX_EPOCH.checked_add(asked)) {
        options.jumps = options.jumps.together(asked);
    }
    let (encrypted, transport) = match &made {
        Made::Quick(target) | Made::Host(HostSession { target, .. }) => {
            (target.encrypted(), target.transport())
        }
    };
    let (id, events) = match made {
        Made::Quick(target) => manager.open_with_as_of(target, size.into(), options, logins_as_of),
        Made::Host(session) => manager.open_host_as_of(session, size.into(), options, logins_as_of),
    }
    .map_err(|error| error.to_string())?;
    // Settled before it connects (a workspace host asks the user first):
    // the connected state says it again.
    let agent_forwarded = manager.agent_forwarded(id).unwrap_or(false);
    records.record(id, record.clone());
    drop(held);
    tabs.attach(window, tab, id, transport);
    let consumer = relays.start(
        id,
        window,
        events,
        Channels {
            session: id,
            output: on_output,
            state: on_state,
            prompt: on_prompt,
            host_key: on_host_key,
            agent_forwarding: on_agent_forwarding,
            remote_forward: on_remote_forward,
            algorithms: on_algorithms,
            log_failure: on_log_failure,
            backup: on_backup,
            app,
        },
    );
    Ok(Opened {
        id: id.0,
        consumer: consumer.get(),
        encrypted,
        agent_forwarded,
        transport,
        record,
    })
}

/// What a session is opened to.
// Made once per open and taken apart at once: boxing would only add noise.
#[allow(clippy::large_enum_variant)]
enum Made {
    /// A quick connection: reconnects as made.
    Quick(SessionTarget),
    /// A workspace host, as the core worked it out (#130: reconnecting
    /// works it out again).
    Host(HostSession),
}

/// What a session is opened to, with its options and record; for a host of
/// the workspace, the workspace too, held.
type HostMade<'a> = (Made, OpenOptions, SessionRecord, Option<WorkspaceGuard<'a>>);

/// The open workspace, for a quick connection through `jump_host` (none: it
/// takes nothing from it): refused unless `workspace`, the one the jump host
/// was chosen in, is the one open.
fn quick_workspace<'a>(
    jump_host: &Option<HostId>,
    workspace: Option<MadeFor>,
    open: Option<&'a Workspace>,
) -> Result<Option<&'a Workspace>, String> {
    if jump_host.is_none() {
        return Ok(open);
    }
    let workspace = workspace.ok_or("a jump host needs the workspace it was chosen in")?;
    Ok(Some(workspace.among(open)?))
}

/// Where a quick connection to `name` is logged: the log folder and file
/// names of the preferences, `ticket` being what the user was asked.
fn quick_log(shell: &Shell, name: &str, ticket: Option<&str>) -> SessionLog {
    let workspace = shell.workspace();
    shell
        .log_folder(workspace.as_ref())
        .quick_log(name)
        .with_ticket(ticket)
}

/// A quick connection is always logged, and backs nothing up. Its
/// terminal shows the login banner (#134), and the user sits at it, to
/// touch a security key (#124).
fn quick_options(log: Option<SessionLog>) -> OpenOptions {
    OpenOptions {
        log,
        login_banner: true,
        attended: true,
        ..OpenOptions::default()
    }
}

/// Where a program the app starts on this computer begins and what it is
/// told: the workspace folder (else the home folder), the workspace and the
/// headless binary in its environment, so that the Python bridge works in it.
fn local_start(
    shell: &Shell,
    python: &python::PythonSetup,
) -> (Option<std::path::PathBuf>, Vec<(String, String)>) {
    let root = shell
        .workspace()
        .as_ref()
        .map(|workspace| workspace.root().to_path_buf());
    (
        local_start_folder(root.as_deref()),
        local_environment(
            root.as_deref(),
            python.cli().as_deref(),
            vec![(
                DATA_DIR_VARIABLE.into(),
                python.data_folder().display().to_string(),
            )],
        ),
    )
}

/// A session to the host `id` of the workspace `made_for`, if it is the open
/// one, reached `way`, with its options and record, as the host is now; and
/// the workspace, held since before its login was read.
#[allow(clippy::too_many_arguments)]
fn host_made<'a>(
    shell: &'a Shell,
    configs: &Configs,
    made_for: &MadeFor,
    id: HostId,
    way: HostWay,
    name: &str,
    title: &str,
    ticket: Option<&str>,
) -> Result<HostMade<'a>, String> {
    let guard = shell.hold_workspace();
    let workspace = made_for.among(guard.as_ref())?;
    let profiles = shell.profiles(workspace);
    let session = profiles
        .host_session(&id, way)
        .map_err(|error| error.to_string())?;
    let options = host_options(shell, configs, &profiles, &session, ticket);
    let transport = session.target.transport();
    // The proxy the header shows is the one the target goes through.
    let record = SessionRecord::for_host(workspace, &id, transport, name, title)
        .unwrap_or_else(|| SessionRecord::new(name, title))
        .through(&session.target);
    Ok((Made::Host(session), options, record, Some(guard)))
}

/// What a session to a workspace host does beside connecting, as the
/// host's settings say now: where it is logged (`logging`), and, over SSH,
/// the backup it makes once connected (`backup_on_login`; the core decides
/// when it applies).
fn host_options(
    shell: &Shell,
    configs: &Configs,
    profiles: &Profiles<'_>,
    session: &HostSession,
    ticket: Option<&str>,
) -> OpenOptions {
    let workspace = profiles.workspace();
    let host = session.origin.host();
    let when_connected = match session.target.transport() {
        Transport::Ssh => LoginBackup::plan(
            workspace,
            profiles,
            host,
            session.login,
            configs.0.clone(),
            &configs.1,
        )
        .map(|backup| Arc::new(backup) as Arc<dyn WhenConnected>),
        Transport::Telnet | Transport::Raw | Transport::Serial | Transport::Local => None,
    };
    // The host's port forwards (#21), over its SSH connection.
    let forwards = match session.target.transport() {
        Transport::Ssh => workspace
            .resolve_host(host)
            .map(|host| host.port_forwards())
            .unwrap_or_default(),
        Transport::Telnet | Transport::Raw | Transport::Serial | Transport::Local => Vec::new(),
    };
    let resolved = workspace.resolve_host(host);
    OpenOptions {
        log: shell
            .log_folder(Some(workspace))
            .host_log(workspace, host)
            .map(|log| log.with_ticket(ticket)),
        when_connected,
        // A terminal shows the login banner (#134); the backup's channel
        // or connection does not.
        login_banner: true,
        forwards,
        encoding: resolved
            .as_ref()
            .map(|host| host.settings.encoding.value)
            .unwrap_or_default(),
        // Typed by Send break where the session has no break (#136).
        break_sequence: resolved.as_ref().and_then(|host| host.break_sequence()),
        // A host session asks the user first whatever this says.
        forward_agent_without_asking: false,
        // A terminal opens the user's own forwards of the host, kept on
        // this computer (#126; the core reads and checks them).
        own_forwards: true,
        // By hand, unless `session_open` says a layout brought it back.
        jumps: JumpUse::default(),
        // The user sits at it, to touch a security key (#124).
        attended: true,
    }
}

/// Shows the folder of the host `id`'s session logs in the system's file
/// manager, creating it if no session has been logged yet.
#[tauri::command]
fn logs_open_folder(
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

/// What the Settings panel shows of where logs go (#151).
#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct LogSettings {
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
fn log_copy_status(shell: State<'_, Shell>) -> LogCopyStatus {
    shell.log_copies.status()
}

/// Where logs go now: the user's folder, a workspace's approved
/// suggestion, or the app's own, and what the open workspace suggests.
#[tauri::command]
fn log_settings(shell: State<'_, Shell>, preferred: State<'_, UserPreferences>) -> LogSettings {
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

/// Checks the folder logs go to now, and the job runs kept here (#495),
/// against the record beside the logs (#154). Reads every log and every run,
/// so it runs off the window's thread and holds no lock meanwhile.
#[tauri::command]
async fn logs_check(app: AppHandle) -> Result<LogCheck, String> {
    off_app(app, |app| {
        let shell = app.state::<Shell>();
        let root = {
            let guard = shell.workspace();
            shell.log_folder(guard.as_ref()).root().to_path_buf()
        };
        let runs = app.state::<Runs>();
        // The runs deleted while this folder was away, if logs went to
        // another one meanwhile (#495).
        runs.0.tell_deleted();
        // What was logged a moment ago, so that it is not told as added.
        wait_until_recorded(&root, std::time::Duration::from_secs(5));
        check_logs_and_runs(&root, None, false, &runs.0)
            .map_err(|error| format!("the logs in {} cannot be checked: {error}", root.display()))
    })
    .await?
}

/// The retentions the open workspace's host `host` asks for that are not
/// approved on this computer, and an approved deleting by age that is
/// held (#357), each with what it would delete now.
#[tauri::command]
fn retention_asks(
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
fn retention_approve(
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
fn retention_delete_held(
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
fn log_folder_approve(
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
struct LogNamePreview {
    example: Option<String>,
    error: Option<String>,
}

#[tauri::command]
fn log_file_name_preview(template: String) -> LogNamePreview {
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
fn log_ticket_needed(shell: State<'_, Shell>, target: ConnectTarget) -> bool {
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
            .is_ok_and(|workspace| logs.host_log(workspace, &id).is_some()),
    }
}

/// The web links of the host `id`, each with the URL it opens or why it
/// is refused.
#[tauri::command]
fn host_web_links(
    shell: State<'_, Shell>,
    workspace: MadeFor,
    id: HostId,
) -> Result<Vec<HostWebLink>, String> {
    Ok(resolved_host(&shell, &workspace, &id)?.web_links())
}

/// The user's own forwards of the open workspace's host `id` (#126), kept
/// on this computer and never in the workspace, and how the host is
/// reached now.
#[tauri::command]
fn own_forwards_list(
    shell: State<'_, Shell>,
    manager: State<'_, SessionManager>,
    workspace: MadeFor,
    id: HostId,
) -> Result<HostOwnForwards, String> {
    let own = manager.own_forwards();
    read_of(&shell, &workspace, |workspace| own.of_host(workspace, &id))?
        .map_err(|error| error.to_string())
}

/// Adds `forward` to the user's own forwards of the host `id` (#126), kept
/// for `shown`, how the editor showed the host reached (refused if it is
/// not so now); the forwards as kept.
#[tauri::command]
fn own_forward_add(
    shell: State<'_, Shell>,
    manager: State<'_, SessionManager>,
    workspace: MadeFor,
    id: HostId,
    forward: ForwardSetting,
    shown: OwnTarget,
) -> Result<HostOwnForwards, String> {
    let own = manager.own_forwards();
    read_of(&shell, &workspace, |workspace| {
        own.add(workspace, &id, &forward, &shown)
    })?
    .map_err(|error| error.to_string())
}

/// Changes the user's own forward `name` of the host `id` to `forward`
/// (#126), kept for what it was kept for, `shown`; the forwards as kept.
#[tauri::command]
fn own_forward_change(
    shell: State<'_, Shell>,
    manager: State<'_, SessionManager>,
    workspace: MadeFor,
    id: HostId,
    name: String,
    forward: String,
    shown: OwnTarget,
) -> Result<HostOwnForwards, String> {
    let own = manager.own_forwards();
    read_of(&shell, &workspace, |workspace| {
        own.change(workspace, &id, &name, &forward, &shown)
    })?
    .map_err(|error| error.to_string())
}

/// Removes the user's own forward `name` of the host `id` (#126); the
/// forwards as kept.
#[tauri::command]
fn own_forward_remove(
    shell: State<'_, Shell>,
    manager: State<'_, SessionManager>,
    workspace: MadeFor,
    id: HostId,
    name: String,
) -> Result<HostOwnForwards, String> {
    let own = manager.own_forwards();
    read_of(&shell, &workspace, |workspace| {
        own.remove(workspace, &id, &name)
    })?
    .map_err(|error| error.to_string())
}

/// Keeps the user's own forward `name` of the host `id` for how the host
/// is reached now, `shown` as the editor showed it (#126; refused if it is
/// not so now); the forwards as kept.
#[tauri::command]
fn own_forward_keep_here(
    shell: State<'_, Shell>,
    manager: State<'_, SessionManager>,
    workspace: MadeFor,
    id: HostId,
    name: String,
    shown: OwnTarget,
) -> Result<HostOwnForwards, String> {
    let own = manager.own_forwards();
    read_of(&shell, &workspace, |workspace| {
        own.keep_here(workspace, &id, &name, &shown)
    })?
    .map_err(|error| error.to_string())
}

/// Why the forward `forward` named `name` cannot be used, as the core
/// checks it before writing it (#126): in the workspace (`off` allowed)
/// or as the user's own (`own`). `None`: it can.
#[tauri::command]
fn forward_check(name: String, forward: String, own: bool) -> Option<String> {
    checked_forwards(&[ForwardSetting::new(name, forward)], !own).err()
}

/// The open workspace's host `id`, with its inherited settings.
fn resolved_host(shell: &Shell, made_for: &MadeFor, id: &HostId) -> Result<ResolvedHost, String> {
    read_of(shell, made_for, |workspace| workspace.resolve_host(id))?
        .ok_or_else(|| format!("{id} is not in the open workspace"))
}

/// Opens the host `id`'s web link `name` in the default browser, if the
/// core lets it (http and https only); returns the URL opened.
#[tauri::command]
fn web_link_open(
    app: AppHandle,
    shell: State<'_, Shell>,
    workspace: MadeFor,
    id: HostId,
    name: String,
) -> Result<String, String> {
    let url = resolved_host(&shell, &workspace, &id)?
        .web_link_url(&name)
        .map_err(|error| format!("{name} was not opened: {error}"))?;
    open_in_browser(&app, &url)?;
    Ok(url)
}

/// Opens `url` (already checked by the core) in the default browser, or,
/// in a run started with `--smoke`, records it in the `ENODIX_WEB_LINKS_TO`
/// file.
fn open_in_browser(app: &AppHandle, url: &str) -> Result<(), String> {
    match app.state::<TestRun>().web_links_to.clone() {
        Some(file) => {
            use std::io::Write;
            std::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(&file)
                .and_then(|mut file| writeln!(file, "{url}"))
                .map_err(|error| format!("cannot record {url}: {error}"))?;
        }
        // From an AppImage: the browser must not get its variables.
        None if enodix_core::opener::in_a_bundle() => enodix_core::opener::open_detached(url)
            .map_err(|error| format!("cannot open {url} in the browser: {error}"))?,
        None => app
            .opener()
            .open_url(url, None::<&str>)
            .map_err(|error| format!("cannot open {url} in the browser: {error}"))?,
    }
    Ok(())
}

/// A session just opened, as the interface receives it.
#[derive(Serialize)]
struct Opened {
    id: u64,
    /// The key that acknowledges its output (`session_acknowledge`).
    consumer: u64,
    /// Whether its traffic is encrypted on the network; telnet's is not.
    encrypted: bool,
    /// Whether it forwards the SSH agent to the device now (each
    /// connected state says it again).
    #[serde(rename = "agentForwarded")]
    agent_forwarded: bool,
    /// `ssh`, `telnet` or `serial` (serial and telnet sessions can send a break).
    transport: Transport,
    /// What the app keeps of it, for any window showing it (#84).
    record: SessionRecord,
}

/// Where a session's events go in the interface.
struct Channels {
    /// The session these channels show.
    session: SessionId,
    output: Channel<InvokeResponseBody>,
    state: Channel<StateMessage>,
    prompt: Channel<LoginPrompt>,
    host_key: Channel<HostKeyQuestion>,
    /// Whether to forward the SSH agent, asked before connecting.
    agent_forwarding: Channel<AgentForwardingQuestion>,
    /// Whether to open a remote forward (#126), asked before connecting.
    remote_forward: Channel<RemoteForwardQuestion>,
    algorithms: Channel<Vec<NegotiatedAlgorithms>>,
    /// Why the session's log could not be written.
    log_failure: Channel<String>,
    /// How its backup on login ended.
    backup: Channel<LoginBackupOutcome>,
    /// Every window hears of a backup on login (`config-saved`), so a
    /// config history in a window of its own refreshes too (#78).
    app: AppHandle,
}

/// A window's channels, as the consumer of a session's relay
/// (`SessionRelays`, #83). A failed send means the webview is gone.
impl Consumer for Channels {
    fn deliver(&mut self, event: SessionEvent) -> Result<(), ConsumerGone> {
        let delivered = match event {
            SessionEvent::Output(bytes) => self.output.send(InvokeResponseBody::Raw(bytes)),
            SessionEvent::State(state) => {
                let auto = &self.app.state::<Shell>().reconnects;
                let mut message = StateMessage::from(state.clone());
                match (&state, &mut message) {
                    (SessionState::Connected, StateMessage::Connected { agent_forwarded }) => {
                        auto.connected(self.session, std::time::Instant::now());
                        *agent_forwarded = self
                            .app
                            .state::<SessionManager>()
                            .agent_forwarded(self.session)
                            .unwrap_or(false);
                    }
                    (SessionState::Closed(reason), StateMessage::Closed { retry, gave_up, .. }) => {
                        let record = self.app.state::<SessionRecords>().get(self.session);
                        let now = std::time::Instant::now();
                        *retry = auto
                            .after_close(self.session, record.as_ref(), reason, now)
                            .map(RetryMessage::from);
                        *gave_up = auto.gave_up(self.session);
                    }
                    _ => {}
                }
                self.state.send(message)
            }
            SessionEvent::Prompt(prompt) => self.prompt.send(prompt),
            SessionEvent::HostKey(question) => self.host_key.send(question),
            SessionEvent::AgentForwarding(question) => self.agent_forwarding.send(question),
            SessionEvent::RemoteForward(question) => self.remote_forward.send(question),
            SessionEvent::Algorithms(algorithms) => self.algorithms.send(algorithms),
            SessionEvent::LogFailed(failure) => self.log_failure.send(failure.to_string()),
            SessionEvent::Backup(outcome) => {
                // Only an end can have kept a version.
                if !matches!(
                    outcome,
                    LoginBackupOutcome::Asking { .. }
                        | LoginBackupOutcome::Declined
                        | LoginBackupOutcome::NotKept { .. }
                        | LoginBackupOutcome::Started
                ) {
                    let _ = self.app.emit(CONFIG_SAVED_EVENT, ());
                }
                self.backup.send(outcome)
            }
            // Read back with `session_forwards` / `forwards_list`.
            SessionEvent::Forwards(_) => {
                let _ = self.app.emit(FORWARDS_CHANGED_EVENT, ());
                Ok(())
            }
            SessionEvent::Transfer(status) => {
                let message = TransferMessage {
                    id: self.session.0,
                    status,
                };
                let _ = self.app.emit(TRANSFER_EVENT, message);
                Ok(())
            }
            SessionEvent::ZmodemOffer(direction) => {
                let message = ZmodemOfferMessage {
                    id: self.session.0,
                    direction: Some(direction),
                };
                let _ = self.app.emit(ZMODEM_OFFER_EVENT, message);
                Ok(())
            }
            SessionEvent::ZmodemOfferClosed => {
                let message = ZmodemOfferMessage {
                    id: self.session.0,
                    direction: None,
                };
                let _ = self.app.emit(ZMODEM_OFFER_EVENT, message);
                Ok(())
            }
            // Shown with the connecting state, until the next state.
            SessionEvent::Waiting(what) => self.state.send(StateMessage::Connecting {
                waiting: Some(what),
            }),
            SessionEvent::SharedJumps(shared) => {
                let message = jumps::SessionJumps {
                    id: self.session.0,
                    jumps: shared,
                };
                let _ = self.app.emit(jumps::SESSION_JUMPS_EVENT, message);
                Ok(())
            }
            SessionEvent::LoginAnswered(answered) => {
                let message = LoginAnsweredMessage {
                    id: self.session.0,
                    answered,
                };
                let _ = self.app.emit(LOGIN_ANSWERED_EVENT, message);
                Ok(())
            }
        };
        delivered.map_err(|_| ConsumerGone)
    }
}

/// The window a layout or session command came from, as the core names
/// it: the window is always the caller, never an argument, so a page
/// cannot edit another window's layout (#83). The main window, or a
/// session window (`session-<n>`, #84).
fn calling_window(window: &WebviewWindow) -> Result<WindowId, String> {
    let label = window.label();
    if label == MAIN_WINDOW {
        return Ok(WindowId::MAIN);
    }
    session_windows::window_of(label).ok_or_else(|| format!("the window {label} shows no sessions"))
}

/// A reconnect that has started, as the interface receives it.
#[derive(Serialize)]
struct Reconnected {
    /// The key that acknowledges its output (`session_acknowledge`).
    consumer: u64,
    /// When it logs in otherwise than the session did, or reconnects as
    /// made: what the terminal tells the user (#130).
    note: Option<String>,
    /// What the app keeps of the session now, if it was worked out again:
    /// its host's break sequence may be another (#136).
    record: Option<SessionRecord>,
}

/// Why a reconnect did not start, as the interface shows it: the reason,
/// and what to do about it.
#[derive(Serialize)]
struct ReconnectFailure {
    reason: String,
    advice: Option<String>,
    /// A stored password would go to a new address (#93): the interface
    /// asks, and `login_address_accept` with its host before reconnecting
    /// with these changes as `confirmed`.
    confirm: Option<AddressChanges>,
    /// The login is stored and the vault is locked (#96): the interface
    /// asks for the master password, then reconnects.
    locked: bool,
}

impl From<String> for ReconnectFailure {
    fn from(reason: String) -> Self {
        Self {
            reason,
            advice: None,
            confirm: None,
            locked: false,
        }
    }
}

impl From<ReconnectRefused> for ReconnectFailure {
    fn from(refused: ReconnectRefused) -> Self {
        Self {
            reason: refused.to_string(),
            advice: refused.advice(),
            locked: matches!(refused, ReconnectRefused::VaultLocked { .. }),
            confirm: match refused {
                ReconnectRefused::AddressToConfirm(changes) => Some(changes),
                _ => None,
            },
        }
    }
}

/// Opens a session that has closed again, in place, the same id. A
/// session to a workspace host works its target out again from the host's
/// settings and credential profile as they are now (#130, the core's
/// `Reconnection::work_out`): a host gone, or no longer reached that way,
/// is refused with the reason; a session of a workspace not open, or a
/// quick connection, reconnects as it was made. Its events arrive on new
/// channels, through a new relay, as for `session_open`; returns the new
/// consumer key and any note for the terminal.
#[allow(clippy::too_many_arguments)]
#[tauri::command]
async fn session_reconnect(
    app: AppHandle,
    window: WebviewWindow,
    manager: State<'_, SessionManager>,
    shell: State<'_, Shell>,
    configs: State<'_, Configs>,
    relays: State<'_, SessionRelays>,
    records: State<'_, SessionRecords>,
    stops: State<'_, PasteStops>,
    id: u64,
    size: Size,
    on_output: Channel<InvokeResponseBody>,
    on_state: Channel<StateMessage>,
    on_prompt: Channel<LoginPrompt>,
    on_host_key: Channel<HostKeyQuestion>,
    on_agent_forwarding: Channel<AgentForwardingQuestion>,
    on_remote_forward: Channel<RemoteForwardQuestion>,
    on_algorithms: Channel<Vec<NegotiatedAlgorithms>>,
    on_log_failure: Channel<String>,
    on_backup: Channel<LoginBackupOutcome>,
    automatic: Option<bool>,
    confirmed: Option<Vec<AddressChange>>,
) -> Result<Reconnected, ReconnectFailure> {
    let window = calling_window(&window)?;
    let session = SessionId(id);
    // The new connection is not being closed: a stop for the old one,
    // handled after its close, ends here (#353 follow-up).
    stops.done(id);
    shell.reconnects.trying(session);
    let failed = |error: enodix_core::session::SessionError| error.to_string();
    let automatic = automatic.unwrap_or(false);
    // Read before the login is: a lock meanwhile refuses to keep it (#96).
    let logins_as_of = manager.logins_generation();
    // A quick connection has no origin: it reconnects as made. A host's is
    // read again with the workspace held, which it is until the session has
    // its new target: no rename and no change of its login comes in between.
    let of_a_host = manager.origin(session).map_err(failed)?.is_some();
    let guard = of_a_host.then(|| shell.hold_workspace());
    let mut record = None;
    let worked_out = match manager.origin(session).map_err(failed)? {
        None => None,
        Some(origin) => {
            let open = guard.as_deref().and_then(Option::as_ref);
            let open = open.map(|workspace| shell.profiles(workspace));
            // The automatic reconnect follows no address change (#93).
            let worked_out = if automatic {
                Reconnection::work_out_automatically(&origin, open.as_ref())
            } else {
                // The address changes the user just said yes to.
                Reconnection::work_out_confirmed(
                    &origin,
                    open.as_ref(),
                    confirmed.as_deref().unwrap_or_default(),
                )
            };
            match worked_out {
                Err(refused) => return Err(refused.into()),
                Ok(Reconnection::AsMade { note }) => Some((None, note)),
                Ok(Reconnection::Again(host)) => {
                    // Its Backspace and Delete keys (#100) and its break
                    // sequence (#136) are the host's now.
                    if let Some(workspace) = guard.as_deref().and_then(Option::as_ref) {
                        let transport = host.target.transport();
                        record = records.reconnected(session, transport, workspace);
                    }
                    let options = open
                        .as_ref()
                        .map(|profiles| host_options(&shell, &configs, profiles, &host, None))
                        .unwrap_or_default();
                    let note = host.note.clone();
                    Some((Some((host, options)), note.unwrap_or_default()))
                }
            }
        }
    };
    // The automatic one asks a secret manager only once the device answers
    // (#468).
    let as_made = || {
        if automatic {
            manager.reconnect_automatically(session, size.into())
        } else {
            manager.reconnect(session, size.into())
        }
    };
    let (events, note) = match worked_out {
        Some((Some((host, options)), note)) => {
            let reconnect = if automatic {
                SessionManager::reconnect_host_automatically_as_of
            } else {
                SessionManager::reconnect_host_as_of
            };
            let events = reconnect(&manager, session, host, size.into(), options, logins_as_of);
            (events, Some(note))
        }
        Some((None, note)) => (as_made(), Some(note)),
        None => (as_made(), None),
    };
    drop(guard);
    let events = events.map_err(|error| match error {
        enodix_core::session::SessionError::VaultLocked => ReconnectFailure {
            locked: true,
            ..ReconnectFailure::from(error.to_string())
        },
        error => ReconnectFailure::from(error.to_string()),
    })?;
    let note = note.filter(|note| !note.is_empty());
    let consumer = relays.start(
        SessionId(id),
        window,
        events,
        Channels {
            session: SessionId(id),
            output: on_output,
            state: on_state,
            prompt: on_prompt,
            host_key: on_host_key,
            agent_forwarding: on_agent_forwarding,
            remote_forward: on_remote_forward,
            algorithms: on_algorithms,
            log_failure: on_log_failure,
            backup: on_backup,
            app,
        },
    );
    Ok(Reconnected {
        consumer: consumer.get(),
        note,
        record,
    })
}

/// Opens a new session to the same target as the session `id`, with the
/// same settings and login; returns it as `session_open` does. Events as
/// for `session_open`.
#[allow(clippy::too_many_arguments)]
#[tauri::command]
async fn session_duplicate(
    app: AppHandle,
    window: WebviewWindow,
    manager: State<'_, SessionManager>,
    tabs: State<'_, Tabs>,
    relays: State<'_, SessionRelays>,
    records: State<'_, SessionRecords>,
    id: u64,
    tab: TabId,
    size: Size,
    on_output: Channel<InvokeResponseBody>,
    on_state: Channel<StateMessage>,
    on_prompt: Channel<LoginPrompt>,
    on_host_key: Channel<HostKeyQuestion>,
    on_agent_forwarding: Channel<AgentForwardingQuestion>,
    on_remote_forward: Channel<RemoteForwardQuestion>,
    on_algorithms: Channel<Vec<NegotiatedAlgorithms>>,
    on_log_failure: Channel<String>,
    on_backup: Channel<LoginBackupOutcome>,
) -> Result<Opened, String> {
    let window = calling_window(&window)?;
    let (copy, events) = manager
        .duplicate(SessionId(id), size.into())
        .map_err(|error| error.to_string())?;
    records.copy(SessionId(id), copy);
    let transport = manager.transport(copy).map_err(|error| error.to_string())?;
    tabs.attach(window, tab, copy, transport);
    let consumer = relays.start(
        copy,
        window,
        events,
        Channels {
            session: copy,
            output: on_output,
            state: on_state,
            prompt: on_prompt,
            host_key: on_host_key,
            agent_forwarding: on_agent_forwarding,
            remote_forward: on_remote_forward,
            algorithms: on_algorithms,
            log_failure: on_log_failure,
            backup: on_backup,
            app,
        },
    );
    let encrypted = manager.encrypted(copy).map_err(|error| error.to_string())?;
    let agent_forwarded = manager
        .agent_forwarded(copy)
        .map_err(|error| error.to_string())?;
    let transport = manager.transport(copy).map_err(|error| error.to_string())?;
    let record = records
        .get(copy)
        .unwrap_or_else(|| SessionRecord::new("", ""));
    Ok(Opened {
        id: copy.0,
        consumer: consumer.get(),
        encrypted,
        agent_forwarded,
        transport,
        record,
    })
}

/// Every window's tabs and panes, and the app's multi-send group (#83).
struct Tabs {
    windows: Mutex<Windows>,
    /// The group's revision the windows were last told (#87).
    told: AtomicU64,
}

impl Tabs {
    fn new() -> Self {
        Self {
            windows: Mutex::new(Windows::new()),
            told: AtomicU64::new(0),
        }
    }

    fn lock(&self) -> MutexGuard<'_, Windows> {
        self.windows.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Records the session `window`'s `tab` shows. A tab closed while its
    /// session was opening is gone; the interface discards that session.
    fn attach(&self, window: WindowId, tab: TabId, session: SessionId, transport: Transport) {
        let _ = self
            .lock()
            .attach_transport(window, tab, session, transport);
    }
}

/// A change to the window's tabs and panes, as `Layout`'s methods name
/// them, or to the multi-send group, as `Windows`' do.
#[derive(Deserialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
enum LayoutEdit {
    /// A new session tab; `saved` says what it connects to, for a layout
    /// kept for later (#104), and `workspace` which one its host is in
    /// (#518): a layout kept for another leaves it out.
    OpenTab {
        #[serde(default)]
        saved: Option<SavedTab>,
        #[serde(default)]
        workspace: Option<MadeFor>,
    },
    /// Shows a view: its tab if open, else a new one (#68). `workspace`: the
    /// one `subject` is in.
    OpenView {
        view: String,
        subject: Option<String>,
        #[serde(default)]
        workspace: Option<MadeFor>,
    },
    /// The view `view` about `from` is about `to` now (its host moved).
    RetargetView {
        view: String,
        from: String,
        to: String,
    },
    /// The Files tabs follow hosts that were renamed or moved (#463).
    MoveFiles {
        moves: Vec<HostMove>,
    },
    OpenTabBeside {
        tab: TabId,
    },
    Activate {
        tab: TabId,
    },
    ActivatePane {
        pane: PaneId,
    },
    ShowConnectView {
        pane: PaneId,
    },
    NextTab,
    PreviousTab,
    CloseTab {
        tab: TabId,
    },
    DismissTab {
        tab: TabId,
    },
    MoveTabBy {
        tab: TabId,
        offset: isize,
    },
    MoveTab {
        tab: TabId,
        pane: PaneId,
        index: usize,
    },
    Split {
        pane: PaneId,
        direction: Split,
    },
    ClosePane {
        pane: PaneId,
    },
    /// Moves the divider on the `direction` edge of the pane's branch (#103);
    /// no `ratio` evens the two parts beside it.
    SetDivider {
        pane: PaneId,
        direction: Split,
        ratio: Option<f64>,
    },
    /// Gives a session tab a name of its own (#106); none or an empty one
    /// gives the host's back. It goes with the session into a window.
    RenameTab {
        tab: TabId,
        label: Option<String>,
    },
    /// What the tab connects to, for a layout kept for later (#104); none
    /// for a session a layout cannot keep (a quick connection).
    DescribeTab {
        tab: TabId,
        saved: Option<SavedTab>,
        /// As for `OpenTab`.
        #[serde(default)]
        workspace: Option<MadeFor>,
    },
    /// `confirmed`: the user answered the join question (#123); a
    /// production session joins only then.
    JoinGroup {
        tab: TabId,
        confirmed: bool,
    },
    JoinPane {
        pane: PaneId,
        confirmed: bool,
    },
    LeaveGroup {
        tab: TabId,
    },
    /// A member leaves, whichever window shows it: the group's list is in
    /// every window's status line (#117).
    LeaveMember {
        window: WindowId,
        tab: TabId,
    },
    EndGroup,
}

/// The layout after an edit, and the tab or pane the edit created.
#[derive(Serialize)]
struct LayoutChanged {
    layout: WindowView,
    created: Option<u64>,
}

/// Starts the calling window's layout afresh: one empty pane (the
/// interface's sessions start afresh too when it loads); its tabs leave
/// the multi-send group.
#[tauri::command]
fn layout_reset(
    app: AppHandle,
    window: WebviewWindow,
    tabs: State<'_, Tabs>,
    files: State<'_, files::FileTabs>,
    port_forwards: State<'_, forwards::ForwardTabs>,
    records: State<'_, SessionRecords>,
) -> Result<WindowView, String> {
    let window = calling_window(&window)?;
    if window != WindowId::MAIN {
        return Err("a session window's layout is its session's".into());
    }
    // A page loaded afresh has no Files tab: their connections go (on the
    // runtime, so that a cancelled upload removes its partial file first).
    {
        let _runtime = tauri::async_runtime::handle().inner().enter();
        files.browsers.close_owner(WindowId::MAIN.0);
    }
    // Nor a Port forwards tab (#126): their ports close.
    port_forwards.connections.close_all();
    // Nor a pre-flight whose jump hosts are being logged in to (#125).
    app.state::<jumps::JumpLogins>().give_up_all();
    let view = {
        let mut windows = tabs.lock();
        windows.reset(window).map_err(|error| error.to_string())?;
        window_view(&windows, window)?
    };
    // Its members left the group: the other windows show it.
    group::tell_windows(&app, &tabs, &records);
    Ok(view)
}

/// A layout kept for later, opened again (#104): the new layout and the tabs
/// that wait, closed, to be connected.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct RestoredLayout {
    layout: WindowView,
    tabs: Vec<RestoredTab>,
    /// What may connect at once: none, unless the user chose that, and
    /// then never a production host (the core decides, as it does for
    /// `layout_connect_restored`).
    released: Vec<TabId>,
    /// Tabs left out, their host no longer in the workspace.
    dropped: usize,
}

/// Which layout to open.
#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
enum LayoutSource {
    /// The one offered at the start.
    Last,
    /// One saved by name.
    Named { name: String },
}

/// What the last run of the open workspace left, to offer (#104).
#[tauri::command]
fn layout_offer(shell: State<'_, Shell>) -> Option<Offered> {
    let key = shell.workspace().as_ref()?.credential_scope();
    shell.layouts.offer(&key)
}

/// Declines the offered layout.
#[tauri::command]
fn layout_dismiss_offer(shell: State<'_, Shell>) {
    let key = shell.workspace().as_ref().map(|w| w.credential_scope());
    if let Some(key) = key {
        shell.layouts.take_offer(&key);
    }
}

/// The names of the layouts saved for the open workspace.
#[tauri::command]
fn layout_names(shell: State<'_, Shell>) -> Vec<String> {
    let key = shell.workspace().as_ref().map(|w| w.credential_scope());
    key.map(|key| shell.layouts.names(&key)).unwrap_or_default()
}

/// Saves the main window layout under `name`.
#[tauri::command]
fn layout_save_named(
    shell: State<'_, Shell>,
    tabs: State<'_, Tabs>,
    workspace: MadeFor,
    name: String,
) -> Result<(), String> {
    // The workspace first, then the windows (as everywhere else).
    let (key, layout) = {
        let guard = shell.workspace();
        let made_for = workspace;
        let workspace = made_for.among(guard.as_ref())?;
        let layout = tabs
            .lock()
            .layout(WindowId::MAIN)
            .ok_or("the main window has no layout")?
            .kept_for(&made_for);
        (workspace.credential_scope(), layout)
    };
    shell
        .layouts
        .save_named(&key, &name, &layout)
        .map_err(|error| error.to_string())
}

/// Forgets the layout saved as `name`.
#[tauri::command]
fn layout_delete_named(
    shell: State<'_, Shell>,
    workspace: MadeFor,
    name: String,
) -> Result<(), String> {
    let key = read_of(&shell, &workspace, Workspace::credential_scope)?;
    shell
        .layouts
        .delete_named(&key, &name)
        .map(|_| ())
        .map_err(|error| error.to_string())
}

/// Replaces the main window layout with a kept one. Nothing connects here:
/// the tabs come back closed (see `enodix_core::layout::Restored`).
#[tauri::command]
#[allow(clippy::too_many_arguments)]
fn layout_restore(
    app: AppHandle,
    window: WebviewWindow,
    shell: State<'_, Shell>,
    tabs: State<'_, Tabs>,
    files: State<'_, files::FileTabs>,
    port_forwards: State<'_, forwards::ForwardTabs>,
    records: State<'_, SessionRecords>,
    preferred: State<'_, UserPreferences>,
    workspace: MadeFor,
    source: LayoutSource,
) -> Result<RestoredLayout, String> {
    if calling_window(&window)? != WindowId::MAIN {
        return Err("a layout opens in the main window".into());
    }
    let reconnect_preferred = preferred.lock().reconnect_restored_tabs;
    // The workspace is not held while the windows are locked below.
    let (key, known, production) = read_of(&shell, &workspace, |w| {
        (
            w.credential_scope(),
            w.host_paste_safety().into_keys().collect::<BTreeSet<_>>(),
            w.production_hosts(),
        )
    })?;
    let saved = match source {
        LayoutSource::Last => shell
            .layouts
            .take_offer(&key)
            .ok_or("there is no layout to bring back")?,
        LayoutSource::Named { name } => shell
            .layouts
            .named(&key, &name)
            .ok_or_else(|| format!("there is no layout named {name}"))?,
    };
    // Files tabs of the layout replaced close their connections.
    {
        let _runtime = tauri::async_runtime::handle().inner().enter();
        files.browsers.close_owner(WindowId::MAIN.0);
    }
    // Its Port forwards tabs too (#126).
    port_forwards.connections.close_all();
    let (restored, released, layout) = {
        let mut windows = tabs.lock();
        let restored = windows
            .restore(WindowId::MAIN, &saved, &|host| {
                known.contains(host).then(|| production.contains(host))
            })
            .map_err(|error| error.to_string())?;
        if let Some(mut layout) = windows.layout_mut(WindowId::MAIN) {
            layout.made_for(&workspace);
        }
        // Only what the user chose connects by itself, and the core leaves
        // production hosts out of it as it does for every release.
        let released = if reconnect_preferred {
            let every: Vec<TabId> = restored.tabs.iter().map(|tab| tab.tab).collect();
            windows
                .release_restored(WindowId::MAIN, &every, None, &|host| {
                    production.contains(host)
                })
                .map_err(|error| error.to_string())?
                .released
        } else {
            Vec::new()
        };
        (restored, released, window_view(&windows, WindowId::MAIN)?)
    };
    group::tell_windows(&app, &tabs, &records);
    Ok(RestoredLayout {
        layout,
        released,
        dropped: restored.dropped,
        tabs: restored.tabs,
    })
}

/// Lets restored tabs connect (#104). The core decides, from the workspace
/// as it is now (a host marked production since, one that inherits it, one
/// reached through a production jump host): a production tab is released
/// only when `tabs` is that one tab and `named` is it, the press of its own
/// button. The others are counted in `leftProduction` and stay closed,
/// whatever this window sent; a session cannot open in a tab that was not
/// released (`session_open` asks the core again).
#[tauri::command]
fn layout_connect_restored(
    window: WebviewWindow,
    shell: State<'_, Shell>,
    tabs: State<'_, Tabs>,
    workspace: MadeFor,
    restored: Vec<TabId>,
    named: Option<TabId>,
) -> Result<Released, String> {
    let window = calling_window(&window)?;
    // The workspace first, then the windows (as everywhere else).
    let guard = shell.workspace();
    let production = workspace.among(guard.as_ref())?.production_hosts();
    tabs.lock()
        .release_restored(window, &restored, named, &|host| production.contains(host))
        .map_err(|error| error.to_string())
}

/// Edits the calling window's layout, or the app's multi-send group, from
/// any window (#87). A session window's edit may change the session it is
/// named by: every window is told (#85); so is a change to the group. A
/// join of a production session (by the app's record of it, as a group
/// paste sees it) is refused unless it says it was confirmed (#123).
#[tauri::command]
fn layout_edit(
    app: AppHandle,
    window: WebviewWindow,
    shell: State<'_, Shell>,
    tabs: State<'_, Tabs>,
    records: State<'_, SessionRecords>,
    edit: LayoutEdit,
) -> Result<LayoutChanged, String> {
    let window = calling_window(&window)?;
    let (changed, kept) = {
        // The workspace first, then the windows (as everywhere else).
        let workspace = shell.workspace();
        let safety = |session| records.paste_safety(session, workspace.as_ref());
        let mut windows = tabs.lock();
        let created = apply_layout_edit(&mut windows, window, edit, safety)
            .map_err(|error| error.to_string())?;
        let kept = (window == WindowId::MAIN)
            .then(|| {
                let open = workspace.as_ref()?;
                let layout = windows.layout(window)?.kept_for(&MadeFor::new(open));
                Some((open.credential_scope(), layout))
            })
            .flatten();
        (
            LayoutChanged {
                layout: window_view(&windows, window)?,
                created,
            },
            kept,
        )
    };
    // What the window looks like is kept for the next start (#104).
    if let Some((key, layout)) = kept {
        if let Err(error) = shell.layouts.remember(&key, &layout) {
            eprintln!("the window layout could not be kept: {error}");
        }
    }
    if window != WindowId::MAIN {
        session_windows::announce(&app, &tabs, &records);
    }
    group::tell_windows(&app, &tabs, &records);
    Ok(changed)
}

/// What `window`'s interface is sent of its layout.
fn window_view(windows: &Windows, window: WindowId) -> Result<WindowView, String> {
    windows
        .view(window)
        .ok_or_else(|| LayoutError::NoSuchWindow(window).to_string())
}

/// `safety`: a session's paste safety now, for the joins (#123).
fn apply_layout_edit(
    windows: &mut Windows,
    window: WindowId,
    edit: LayoutEdit,
    safety: impl Fn(SessionId) -> PasteSafety,
) -> Result<Option<u64>, LayoutError> {
    match edit {
        LayoutEdit::JoinGroup { tab, confirmed } => {
            return windows
                .join_group_confirmed(window, tab, confirmed, safety)
                .map(|()| None)
        }
        LayoutEdit::JoinPane { pane, confirmed } => {
            return windows
                .join_pane_confirmed(window, pane, confirmed, safety)
                .map(|_| None)
        }
        LayoutEdit::LeaveGroup { tab } => return windows.leave_group(window, tab).map(|()| None),
        LayoutEdit::LeaveMember { window, tab } => {
            return windows.leave_group(window, tab).map(|()| None)
        }
        LayoutEdit::EndGroup => {
            windows.end_group();
            return Ok(None);
        }
        _ => {}
    }
    let mut layout = windows
        .layout_mut(window)
        .ok_or(LayoutError::NoSuchWindow(window))?;
    Ok(match edit {
        LayoutEdit::OpenTab { saved, workspace } => {
            let tab = layout.open_tab();
            layout.describe_tab(tab, saved)?;
            if let Some(workspace) = &workspace {
                layout.tab_made_for(tab, workspace)?;
            }
            Some(tab.0)
        }
        LayoutEdit::OpenView {
            view,
            subject,
            workspace,
        } => {
            let tab = layout.open_view(View::new(view, subject))?;
            if let Some(workspace) = &workspace {
                layout.tab_made_for(tab, workspace)?;
            }
            Some(tab.0)
        }
        LayoutEdit::RetargetView { view, from, to } => layout
            .retarget_view(&View::new(view, Some(from)), Some(to))
            .map(|tab| tab.0),
        LayoutEdit::MoveFiles { moves } => {
            layout.move_files(&moves);
            None
        }
        LayoutEdit::OpenTabBeside { tab } => Some(layout.open_tab_beside(tab).map(|t| t.0)?),
        LayoutEdit::Activate { tab } => layout.activate(tab).map(|()| None)?,
        LayoutEdit::ActivatePane { pane } => layout.activate_pane(pane).map(|()| None)?,
        LayoutEdit::ShowConnectView { pane } => layout.show_connect_view(pane).map(|()| None)?,
        LayoutEdit::NextTab => {
            layout.next_tab();
            None
        }
        LayoutEdit::PreviousTab => {
            layout.previous_tab();
            None
        }
        LayoutEdit::CloseTab { tab } => layout.close_tab(tab).map(|()| None)?,
        LayoutEdit::DismissTab { tab } => layout.dismiss_tab(tab).map(|()| None)?,
        LayoutEdit::MoveTabBy { tab, offset } => layout.move_tab_by(tab, offset).map(|()| None)?,
        LayoutEdit::MoveTab { tab, pane, index } => {
            layout.move_tab(tab, pane, index).map(|()| None)?
        }
        LayoutEdit::Split { pane, direction } => Some(layout.split(pane, direction)?.0),
        LayoutEdit::ClosePane { pane } => layout.close_pane(pane).map(|()| None)?,
        LayoutEdit::SetDivider {
            pane,
            direction,
            ratio,
        } => layout.set_divider(pane, direction, ratio).map(|_| None)?,
        LayoutEdit::RenameTab { tab, label } => {
            layout.rename_tab(tab, label.as_deref()).map(|()| None)?
        }
        LayoutEdit::DescribeTab {
            tab,
            saved,
            workspace,
        } => {
            layout.describe_tab(tab, saved)?;
            if let Some(workspace) = &workspace {
                layout.tab_made_for(tab, workspace)?;
            }
            None
        }
        LayoutEdit::JoinGroup { .. }
        | LayoutEdit::JoinPane { .. }
        | LayoutEdit::LeaveGroup { .. }
        | LayoutEdit::LeaveMember { .. }
        | LayoutEdit::EndGroup => unreachable!("group edits are applied above"),
    })
}

/// Forgets the session (closing it if it is open) and its relay: its
/// terminal is gone.
#[tauri::command]
fn session_discard(
    manager: State<'_, SessionManager>,
    relays: State<'_, SessionRelays>,
    records: State<'_, SessionRecords>,
    shell: State<'_, Shell>,
    stops: State<'_, PasteStops>,
    recordings: State<'_, Recordings>,
    id: u64,
) {
    recordings.discard(SessionId(id));
    relays.forget(SessionId(id));
    manager.discard(SessionId(id));
    records.forget(SessionId(id));
    shell.reconnects.forget(SessionId(id));
    stops.done(id);
}

/// Answers the login prompt `question` of session `id` (#98): dropped in
/// the core if another question waits by then (a second click, say).
#[tauri::command]
fn session_answer(
    manager: State<'_, SessionManager>,
    id: u64,
    question: QuestionId,
    answers: Vec<String>,
) -> Result<(), String> {
    manager
        .answer_prompt(SessionId(id), question, answers)
        .map_err(|error| error.to_string())
}

/// Answers the question `question` of session `id` whether to forward the
/// SSH agent: dropped in the core if another question waits by then (#350;
/// the approval store and its keying live in the core).
#[tauri::command]
fn session_decide_agent_forwarding(
    manager: State<'_, SessionManager>,
    id: u64,
    question: QuestionId,
    decision: AgentForwardingDecision,
) -> Result<(), String> {
    manager
        .decide_agent_forwarding_question(SessionId(id), question, decision)
        .map_err(|error| error.to_string())
}

/// Answers the question `question` of session `id` whether to open the
/// remote forward `spec` (#126): dropped in the core if another question
/// waits by then, or it showed another forward (#350; the approval store
/// and its keying live in the core).
#[tauri::command]
fn session_decide_remote_forward(
    manager: State<'_, SessionManager>,
    id: u64,
    question: QuestionId,
    spec: String,
    decision: RemoteForwardDecision,
) -> Result<(), String> {
    manager
        .decide_remote_forward_question(SessionId(id), question, &spec, decision)
        .map_err(|error| error.to_string())
}

/// Answers whether the backup on login of session `id` runs, as it asked
/// (#89; the approvals and their keying live in the core).
#[tauri::command]
fn session_decide_login_backup(
    configs: State<'_, Configs>,
    id: u64,
    decision: LoginBackupDecision,
) -> Result<(), String> {
    configs
        .1
        .decide(SessionId(id), decision)
        .map_err(|error| error.to_string())
}

/// Approves on this computer the open workspace's platform definition
/// called `name`, as the user was shown it: refused if its digest is no
/// longer `digest` (it changed since), or it is built in as shipped (#89).
#[tauri::command]
fn platform_approve(
    shell: State<'_, Shell>,
    workspace: MadeFor,
    name: String,
    digest: String,
) -> Result<(), String> {
    let guard = shell.workspace();
    let workspace = workspace.among(guard.as_ref())?;
    shell
        .approvals
        .approve_shown(workspace, &name, &digest)
        .map_err(|error| error.to_string())
}

/// Decides the host-key question `question` of session `id` (#98):
/// dropped in the core if another question waits by then.
#[tauri::command]
fn session_decide_host_key(
    manager: State<'_, SessionManager>,
    id: u64,
    question: QuestionId,
    decision: HostKeyDecision,
) -> Result<(), String> {
    manager
        .decide_host_key_question(SessionId(id), question, decision)
        .map_err(|error| error.to_string())
}

/// Input in the session `id`'s terminal, from `origin` (#123): typed, it
/// goes to every connected member if its tab is in the multi-send group,
/// whichever window it is in, otherwise to `id` only; a group paste's line
/// to `id` while it is a member's; anything else (a paste of its own, the
/// terminal's replies, mouse reports) to `id` only
/// (`Windows::input_targets`). `paste`: the id the interface gives all lines
/// of one paste, so a paste that stops a snippet's steps is refused whole.
///
/// A pasted line waits until the session has room for input (#98): a
/// device that takes input slowly holds the rest of the paste back here,
/// and the interface sends the next line only once this one is answered.
/// Once the session is being closed (`session_paste_stop`), no pasted line
/// is sent. Answered how the line went ([`LineAnswer`]): a line not sent
/// ends the paste there in the window, which says why (#353).
#[tauri::command]
#[allow(clippy::too_many_arguments)]
async fn session_input(
    app: AppHandle,
    shell: State<'_, Shell>,
    manager: State<'_, SessionManager>,
    tabs: State<'_, Tabs>,
    runs: State<'_, StepRuns>,
    scripts: State<'_, ScriptSessions>,
    records: State<'_, SessionRecords>,
    gate: State<'_, PasteGate>,
    stops: State<'_, PasteStops>,
    recordings: State<'_, Recordings>,
    id: u64,
    data: Vec<u8>,
    origin: InputOrigin,
    paste: Option<u64>,
    token: Option<PasteToken>,
) -> Result<LineAnswer, String> {
    // A paste goes only to `id` (`Windows::input_targets`). Waited for
    // before the checks below, so they see the session as it is when the
    // line goes. A session gone ends the wait, and the checks refuse. A
    // paste stopped (#353) sends nothing more: a line of it that waits
    // gives up at the stop.
    if matches!(origin, InputOrigin::Pasted | InputOrigin::GroupPaste) {
        let room = match &token {
            // A session being closed takes no more of a paste (#353).
            _ if stops.stopping(id) => false,
            Some(token) if gate.is_stopped(token) => false,
            Some(token) => tokio::select! {
                biased;
                () = gate.until_stopped(token) => false,
                room = stops.room(&manager, id) => room,
            },
            None => stops.room(&manager, id).await,
        };
        if !room {
            return Ok(LineAnswer::Stopped);
        }
    }
    let pasted = matches!(origin, InputOrigin::Pasted | InputOrigin::GroupPaste);
    let stop = token.clone();
    let answer = session_input_now(
        &app,
        &shell,
        &manager,
        &tabs,
        &runs,
        &scripts,
        &records,
        &gate,
        &recordings,
        id,
        data,
        origin,
        paste,
        token,
    );
    // A pasted line is answered once it is handed on to the device
    // (#353): the paste's next line waits in the window until then, where
    // a stop drops it, instead of in the session's queue, where nothing
    // could. A stop of the paste, or the session being closed, ends the
    // wait (the line itself is on its way: it was sent).
    if answer == LineAnswer::Sent && pasted {
        let handed_on = manager.input_handed_on(SessionId(id));
        match &stop {
            Some(token) => tokio::select! {
                () = handed_on => {}
                () = gate.until_stopped(token) => {}
                () = stops.until_stopping(id) => {}
            },
            None => tokio::select! {
                () = handed_on => {}
                () = stops.until_stopping(id) => {}
            },
        }
    }
    Ok(answer)
}

/// How a line of input went (#353), as `session_input` answers it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
enum LineAnswer {
    /// It went to the session (a pasted line: handed on, or on its way).
    Sent,
    /// Not sent: its paste was stopped, or the session is being closed. A
    /// key typed: it stopped a paste still being sent (#536).
    Stopped,
    /// Not sent: the core refused it, for `reason` (also said in the
    /// terminal, `paste-refused`).
    Refused { reason: String },
}

/// The sessions a window is closing (#98): their pasted lines stop waiting
/// for room. Set by `session_paste_stop`, which the interface sends at
/// once, before the input it has queued; cleared by the close or discard
/// that follows that input.
#[derive(Default)]
struct PasteStops {
    stopping: Mutex<BTreeSet<u64>>,
    stopped: tokio::sync::Notify,
}

impl PasteStops {
    fn stop(&self, id: u64) {
        self.lock().insert(id);
        self.stopped.notify_waiters();
    }

    fn done(&self, id: u64) {
        self.lock().remove(&id);
    }

    fn stopping(&self, id: u64) -> bool {
        self.lock().contains(&id)
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, BTreeSet<u64>> {
        self.stopping.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Resolves once the session `id` is being closed from its window.
    async fn until_stopping(&self, id: u64) {
        loop {
            let stopped = self.stopped.notified();
            tokio::pin!(stopped);
            // Registered before looking, so a stop in between wakes it.
            stopped.as_mut().enable();
            if self.stopping(id) {
                return;
            }
            stopped.await;
        }
    }

    /// Waits until the session `id` has room for a pasted line (or is
    /// gone): `true`. `false`: it is being closed, and has no room now.
    async fn room(&self, manager: &SessionManager, id: u64) -> bool {
        let room = manager.input_room(SessionId(id));
        tokio::pin!(room);
        loop {
            let stopped = self.stopped.notified();
            tokio::pin!(stopped);
            // Registered before looking, so a stop in between wakes it.
            stopped.as_mut().enable();
            if self.stopping(id) {
                return tokio::select! {
                    biased;
                    _ = &mut room => true,
                    () = std::future::ready(()) => false,
                };
            }
            tokio::select! {
                _ = &mut room => return true,
                () = stopped => {}
            }
        }
    }
}

/// The session `id` is being closed from its window (#98): a pasted line
/// that waits for room is not sent, and neither is one that comes before
/// the close and finds none. Sent at once, ahead of the input queued.
#[tauri::command]
fn session_paste_stop(stops: State<'_, PasteStops>, id: u64) {
    stops.stop(id);
}

/// Stops the paste of `token` in flight (#353): none of its lines not
/// yet sent goes out, to any session, and a line of it waiting for room
/// gives up; its plan is forgotten. Every window is told
/// (`paste-stopped`), so a group paste's members shown elsewhere end their
/// part, and their bar, at once. The bar's Stop, a key typed during the
/// paste and closing the session call it. `typed_in`: the session in whose
/// terminal it was a key, which also stops every other paste a key there
/// does (#536).
#[tauri::command]
fn paste_stop(
    app: AppHandle,
    manager: State<'_, SessionManager>,
    tabs: State<'_, Tabs>,
    gate: State<'_, PasteGate>,
    token: PasteToken,
    typed_in: Option<u64>,
) {
    gate.stop(&token);
    let _ = app.emit(PASTE_STOPPED_EVENT, PasteStopped { token });
    if let Some(id) = typed_in {
        stop_for_key(&app, &manager, &tabs, &gate, id);
    }
}

/// Stops every paste that a key typed in the session `id`'s terminal stops
/// (`PasteGate::stop_for_key`, #536), and tells the windows. Whether there
/// was one: the key is then not sent.
fn stop_for_key(
    app: &AppHandle,
    manager: &SessionManager,
    tabs: &Tabs,
    gate: &PasteGate,
    id: u64,
) -> bool {
    let session = SessionId(id);
    let (targets, revision) = {
        let windows = tabs.lock();
        let targets = windows.input_targets(session, InputOrigin::Typed);
        (targets, windows.group_revision())
    };
    let stopped = gate.stop_for_key(session, &targets, revision, |session| {
        manager.connected_on(session)
    });
    for token in &stopped {
        let token = token.clone();
        let _ = app.emit(PASTE_STOPPED_EVENT, PasteStopped { token });
    }
    !stopped.is_empty()
}

/// The window is done with the part of the paste `token` for `session`,
/// though not all of it was sent (#536): what is left of it is not coming,
/// so a key is typing again once no other part runs.
#[tauri::command]
fn paste_part_over(gate: State<'_, PasteGate>, token: PasteToken, session: u64) {
    gate.part_over(&token, SessionId(session));
}

/// Sent to every window when a paste is stopped (#353).
const PASTE_STOPPED_EVENT: &str = "paste-stopped";

#[derive(Clone, Serialize)]
struct PasteStopped {
    token: PasteToken,
}

/// [`session_input`] once a pasted line has room: how it went.
#[allow(clippy::too_many_arguments)]
fn session_input_now(
    app: &AppHandle,
    shell: &Shell,
    manager: &SessionManager,
    tabs: &Tabs,
    runs: &StepRuns,
    scripts: &ScriptSessions,
    records: &SessionRecords,
    gate: &PasteGate,
    recordings: &Recordings,
    id: u64,
    data: Vec<u8>,
    origin: InputOrigin,
    paste: Option<u64>,
    token: Option<PasteToken>,
) -> LineAnswer {
    // A paste goes out only as the core planned it, with its token, while
    // the session is as it was planned (#116); text marked typed that
    // holds several lines, or is longer than typing, is no typing (#187).
    let now = |id: u64| SessionNow::of(manager, records, SessionId(id), shell.workspace().as_ref());
    let admitted = match origin {
        InputOrigin::Pasted => gate.pasted(token.as_ref(), SessionId(id), &data, None, now(id)),
        InputOrigin::GroupPaste => {
            let revision = tabs.lock().group_revision();
            gate.pasted(
                token.as_ref(),
                SessionId(id),
                &data,
                Some(revision),
                now(id),
            )
        }
        // An X10 mouse report's coordinates can read as NEL: no line.
        InputOrigin::Mouse if is_mouse_report(&data) => Ok(()),
        _ if is_typing(&data) => Ok(()),
        _ => Err(PasteRefused::NotTyping),
    };
    if let Err(refused) = admitted {
        // Said to the user in the session's terminal, not only logged; a
        // stopped paste's window says that itself (#353).
        if refused == PasteRefused::Stopped {
            return LineAnswer::Stopped;
        }
        let reason = refused.to_string();
        let _ = app.emit(
            PASTE_REFUSED_EVENT,
            PasteNotSent {
                id,
                reason: reason.clone(),
            },
        );
        return LineAnswer::Refused { reason };
    }
    let targets = tabs.lock().input_targets(SessionId(id), origin);
    // A key typed while a paste of several lines is still being sent to
    // another session of it, or to one the key would reach, is the user's
    // Stop (#536): it ends every part, in every window, and goes to nobody.
    if origin == InputOrigin::Typed && stop_for_key(app, manager, tabs, gate, id) {
        return LineAnswer::Stopped;
    }
    // The user's input stops a snippet's steps running on a target, which
    // then does not get it (#23).
    let targets = runs.user_input_of(targets, origin, paste);
    // And takes a session back from a script that drives it (#161): the
    // key that does so is not sent either, nor any line of a paste that
    // does; the session's terminal says why the paste went nowhere.
    let taken = scripts.user_input_of(targets, origin, paste);
    let targets = taken.targets;
    let own = taken
        .withheld
        .into_iter()
        .find(|(session, _)| *session == SessionId(id));
    if let Some((_, reason)) = own {
        if matches!(origin, InputOrigin::Pasted | InputOrigin::GroupPaste) {
            let _ = app.emit(
                PASTE_REFUSED_EVENT,
                PasteNotSent {
                    id,
                    reason: reason.clone(),
                },
            );
            // The window stops the paste: nothing of it went anywhere.
            if targets.is_empty() {
                return LineAnswer::Refused { reason };
            }
        }
    }
    // Typed in the group: whoever joined or connected mid-line waits for
    // the next one (#118). Decided once for the whole group, before the
    // split below; input to one session never changes it.
    let group = targets.clone();
    let targets = if origin == InputOrigin::Typed {
        manager.group_line(&targets, &data)
    } else {
        targets
    };
    // A recording of this session sees its own input as it went (#162),
    // never another member's typing that reached it.
    let recorded = targets.contains(&SessionId(id));
    // Backspace and Delete send what each target's host wants (#100).
    let pasted = matches!(origin, InputOrigin::Pasted | InputOrigin::GroupPaste);
    let mut answer = LineAnswer::Sent;
    for (targets, data) in records.route_input(&targets, origin, &data) {
        let fanout = manager.write_to_sessions(&targets, &data);
        // A pasted line refused because the device takes no input (#98):
        // said in the session's terminal, as a refused paste is.
        if pasted && fanout.full.contains(&SessionId(id)) {
            let reason = enodix_core::session::SessionError::InputFull.to_string();
            let _ = app.emit(
                PASTE_REFUSED_EVENT,
                PasteNotSent {
                    id,
                    reason: reason.clone(),
                },
            );
            answer = LineAnswer::Refused { reason };
        }
    }
    // An Enter, ^U or ^C of the user's own ends what a script typed on
    // those lines without Enter (#161).
    if !matches!(origin, InputOrigin::Reply | InputOrigin::Script) {
        scripts.user_wrote(&targets, &data);
    }
    if recorded {
        recordings.input(SessionId(id), origin, &data);
    }
    // Who waits for the next line of the group's typing.
    if origin == InputOrigin::Typed {
        group::GroupWaiting::announce(app, manager, &group);
    }
    answer
}

/// Sent to every window when input for a session was not sent (#116): a
/// paste that was not planned or approved, whose session changed, or text
/// that is no typing. The session's terminal says so.
const PASTE_REFUSED_EVENT: &str = "paste-refused";

#[derive(Clone, Serialize)]
struct PasteNotSent {
    id: u64,
    reason: String,
}

/// Input for the session `id` alone: the terminal's own replies to the
/// device and mouse reports, which are never shared.
#[tauri::command]
fn session_write(manager: State<'_, SessionManager>, id: u64, data: Vec<u8>) -> Result<(), String> {
    // Replies and mouse reports hold no lines: several lines are a paste,
    // which goes through `session_input` with its plan (#116, #187).
    if !is_typing(&data) && !is_mouse_report(&data) {
        return Err("several lines are sent only as a planned paste".into());
    }
    manager
        .write(SessionId(id), data)
        .map_err(|error| error.to_string())
}

/// The terminal has consumed `bytes` bytes of the session's output, given
/// to it as the consumer `consumer` (the key `session_open`,
/// `session_duplicate` or `session_reconnect` returned). Without these, the
/// core stops reading from the device (flow control). One naming another
/// consumer (a window the session has left, a connection since
/// reconnected) is ignored, so it can never make room.
#[tauri::command]
fn session_acknowledge(relays: State<'_, SessionRelays>, id: u64, consumer: u64, bytes: usize) {
    relays.acknowledge(SessionId(id), ConsumerKey::from_raw(consumer), bytes);
}

#[tauri::command]
fn session_resize(manager: State<'_, SessionManager>, id: u64, size: Size) -> Result<(), String> {
    manager
        .resize(SessionId(id), size.into())
        .map_err(|error| error.to_string())
}

/// The user's yes to the break sequence a [`BreakQuestion`] showed (#136).
#[derive(Deserialize)]
struct BreakApproval {
    /// The question's.
    digest: String,
    /// On this computer, not only in this tab.
    always: bool,
}

/// Sends a break on the session `id`: its own on a serial line or telnet,
/// else the host's break sequence, typed (#136). Answers the question to
/// ask when the user has not approved that sequence yet: nothing was sent,
/// and the call is made again with their `approval`. As the user's typing,
/// a break takes the session back from a script that drives it (#161); a
/// typed one, as any key, also stops a snippet's steps, and is itself not
/// sent when it did either. Not on the window's thread: keeping a yes may
/// wait for another copy of the app that is saving one.
#[tauri::command(async)]
fn session_break(
    manager: State<'_, SessionManager>,
    runs: State<'_, StepRuns>,
    scripts: State<'_, ScriptSessions>,
    recordings: State<'_, Recordings>,
    id: u64,
    approval: Option<BreakApproval>,
) -> Result<Option<BreakQuestion>, String> {
    let session = SessionId(id);
    let said = |error: enodix_core::session::SessionError| error.to_string();
    if let Some(BreakApproval { digest, always }) = approval {
        manager
            .approve_break(session, &digest, always)
            .map_err(said)?;
    }
    match manager.plan_break(session).map_err(said)? {
        BreakPlan::Ask(question) => return Ok(Some(question)),
        BreakPlan::Signal => {
            scripts.user_break(session);
            manager.send_break(session).map_err(said)?;
        }
        BreakPlan::Type(text) => {
            let typed = InputOrigin::Typed;
            let targets = runs.user_input_of(vec![session], typed, None);
            let targets = scripts.user_input_of(targets, typed, None).targets;
            if !targets.is_empty() {
                manager.send_break(session).map_err(said)?;
                scripts.user_wrote(&targets, text.as_bytes());
                recordings.input(session, typed, text.as_bytes());
            }
        }
    }
    Ok(None)
}

/// Starts an XMODEM, YMODEM or ZMODEM transfer on the session `id` (#47,
/// #135, #136: any session to a device); its progress arrives as `session-transfer` events.
#[tauri::command]
async fn session_transfer_start(
    manager: State<'_, SessionManager>,
    id: u64,
    request: TransferRequest,
) -> Result<(), String> {
    manager
        .start_transfer(SessionId(id), request)
        .await
        .map_err(|error| error.to_string())
}

/// Stops the transfer running on the session `id`, if any.
#[tauri::command]
fn session_transfer_cancel(manager: State<'_, SessionManager>, id: u64) -> Result<(), String> {
    manager
        .cancel_transfer(SessionId(id))
        .map_err(|error| error.to_string())
}

/// Answers the question `question` the ZMODEM receive on the session `id`
/// asks (#351): `yes` takes more files or the larger file, no stops or
/// skips it. An answer to another question than the one waiting is
/// dropped.
#[tauri::command]
fn session_transfer_answer(
    manager: State<'_, SessionManager>,
    id: u64,
    question: u64,
    yes: bool,
) -> Result<(), String> {
    manager
        .answer_transfer(SessionId(id), QuestionId(question), yes)
        .map_err(|error| error.to_string())
}

/// Turns down the ZMODEM transfer the session `id` offered (#135): the
/// device's `sz` or `rz` is told to stop.
#[tauri::command]
fn session_zmodem_refuse(manager: State<'_, SessionManager>, id: u64) -> Result<(), String> {
    manager
        .refuse_zmodem(SessionId(id))
        .map_err(|error| error.to_string())
}

/// The port forwards of the session `id` as they are now (#21); none for
/// a session that is not open.
#[tauri::command]
fn session_forwards(manager: State<'_, SessionManager>, id: u64) -> Vec<ForwardStatus> {
    manager.forwards(SessionId(id)).unwrap_or_default()
}

/// One session's forwards, in the list of every open forward.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct SessionForwards {
    id: u64,
    /// The session's tab label and header title, when the app has them.
    name: Option<String>,
    title: Option<String>,
    forwards: Vec<ForwardStatus>,
}

/// Every open session that has port forwards, with them (#21).
#[tauri::command]
fn forwards_list(
    manager: State<'_, SessionManager>,
    records: State<'_, SessionRecords>,
) -> Vec<SessionForwards> {
    manager
        .all_forwards()
        .into_iter()
        .map(|(id, forwards)| {
            let record = records.get(id);
            SessionForwards {
                id: id.0,
                name: record.as_ref().map(|r| r.name.clone()),
                title: record.map(|r| r.title),
                forwards,
            }
        })
        .collect()
}

/// Stops the forward `name` of the session `id`; the session goes on.
#[tauri::command]
async fn forward_stop(
    manager: State<'_, SessionManager>,
    id: u64,
    name: String,
) -> Result<bool, String> {
    manager
        .stop_forward(SessionId(id), &name)
        .await
        .map_err(|error| error.to_string())
}

/// The serial ports this computer has now, with their adapters.
#[tauri::command]
async fn serial_ports(manager: State<'_, SessionManager>) -> Result<Vec<SerialPortInfo>, String> {
    manager.serial_ports().map_err(|error| error.to_string())
}

/// The shells this computer can open as a local session (#22), the first
/// being what an unset preference opens, the user's own (#210) last.
#[tauri::command]
async fn local_shell_list(
    preferred: State<'_, UserPreferences>,
) -> Result<Vec<enodix_core::session::LocalShell>, String> {
    let own = preferred.lock().own_shells.clone();
    // `wsl.exe` is run on a blocking thread, not the window's.
    tokio::task::spawn_blocking(move || local_shells(&own))
        .await
        .map_err(|error| error.to_string())
}

/// Why the user's own local shell `name` (#210) cannot be opened now, if it
/// cannot. Asked for each on its own: one on a network that does not answer
/// holds up neither the list nor the others.
#[tauri::command]
async fn own_shell_problem(
    preferred: State<'_, UserPreferences>,
    name: String,
) -> Result<Option<String>, String> {
    let own = preferred.lock().own_shells.clone();
    let Some(shell) = own.into_iter().find(|shell| shell.is_named(&name)) else {
        return Ok(None);
    };
    tokio::task::spawn_blocking(move || shell.problem())
        .await
        .map_err(|error| error.to_string())
}

/// Keeps a local shell of the user's own (#210) as typed, in the place of
/// the one named `replacing` if given. One that could not be opened is
/// refused with the reason.
#[tauri::command]
async fn own_shell_save(
    app: AppHandle,
    shell: State<'_, Shell>,
    preferred: State<'_, UserPreferences>,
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
    let mut current = preferred.lock();
    let mut next = current.clone();
    next.put_own_shell(own, replacing.as_deref())?;
    adopt_preferences(&app, &shell, &mut current, next)
}

/// Takes the user's own local shell `name` away. Its open tabs stay.
#[tauri::command]
fn own_shell_remove(
    app: AppHandle,
    shell: State<'_, Shell>,
    preferred: State<'_, UserPreferences>,
    name: String,
) -> Result<Preferences, String> {
    let mut current = preferred.lock();
    let mut next = current.clone();
    next.remove_own_shell(&name);
    adopt_preferences(&app, &shell, &mut current, next)
}

/// The user's preferences, as loaded at launch or last saved.
struct UserPreferences(Mutex<Preferences>);

impl UserPreferences {
    fn lock(&self) -> MutexGuard<'_, Preferences> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// The window frame's theme for a preference (`None`: the system's).
fn window_theme(theme: Theme) -> Option<tauri::Theme> {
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
    current: &mut Preferences,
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
    let copies_changed = copies(&next) != copies(current);
    let run_keep_changed = next.run_keep_days != current.run_keep_days;
    if copies_changed {
        let logs = shell
            .logs
            .clone()
            .with_chosen_root(&next.log_folder, None, &shell.approvals);
        read_copy_settings(logs.root(), &next.log_copy_folder, &next.log_syslog)?;
    }
    next.save(&shell.data_folder)
        .map_err(|error| format!("the preferences could not be saved: {error}"))?;
    let theme_changed = next.theme != current.theme;
    app.state::<Configs>()
        .0
        .set_git_repositories(next.git_repositories());
    app.state::<Configs>()
        .0
        .set_git_masking(next.config_git_mask_secrets);
    if next.vault_lock_minutes != current.vault_lock_minutes {
        if let Some(lock) = app.try_state::<VaultLock>() {
            lock.0.set_idle_minutes(next.vault_lock_minutes);
        }
    }
    if let Some(lock) = app.try_state::<VaultLock>() {
        lock.0.set_lock_with_computer(next.vault_lock_with_computer);
    }
    if next.jump_sharing() != current.jump_sharing() {
        shell.jumps.set_sharing(next.jump_sharing());
    }
    if next.secret_manager_programs != current.secret_manager_programs {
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
    *current = next.clone();
    if run_keep_changed {
        delete_old_runs(app);
    }
    if theme_changed {
        for window in app.webview_windows().values() {
            // Only the frame's colours; the page already follows the theme.
            let _ = window.set_theme(window_theme(next.theme));
        }
    }
    // Detached windows follow the theme and font (the main window applies
    // its own answer).
    let _ = app.emit(PREFERENCES_CHANGED_EVENT, &next);
    Ok(next)
}

#[tauri::command]
fn preferences_get(preferred: State<'_, UserPreferences>) -> Preferences {
    preferred.lock().clone()
}

/// A key the app keeps for itself and what it does there (`RESERVED_KEYS`).
#[derive(serde::Serialize)]
struct ReservedKey {
    chord: &'static str,
    what: &'static str,
}

/// The keys no shortcut or snippet can be bound to, for the Preferences view.
#[tauri::command]
fn reserved_keys() -> Vec<ReservedKey> {
    enodix_core::preferences::RESERVED_KEYS
        .iter()
        .map(|(chord, what)| ReservedKey { chord, what })
        .collect()
}

#[tauri::command]
fn preferences_save(
    app: AppHandle,
    shell: State<'_, Shell>,
    preferred: State<'_, UserPreferences>,
    preferences: Preferences,
) -> Result<Preferences, String> {
    adopt_preferences(&app, &shell, &mut preferred.lock(), preferences)
}

/// Steps the terminal font size (all terminals share it).
#[tauri::command]
fn preferences_zoom(
    app: AppHandle,
    shell: State<'_, Shell>,
    preferred: State<'_, UserPreferences>,
    zoom: FontZoom,
) -> Result<Preferences, String> {
    let mut current = preferred.lock();
    let mut next = current.clone();
    next.zoom(zoom);
    adopt_preferences(&app, &shell, &mut current, next)
}

/// How `text` is pasted into the session `id`: its lines, whether the user
/// confirms it first, and the token its lines go out with (#116). The
/// safety is the core's record of the session's host, not the window's.
///
/// `key`: the chord of the mapped key that pastes `text` (#374, #375). When
/// the user's keymap maps it to exactly this text, it is planned as a
/// mapped key (`PasteGate::plan_mapped`); otherwise as any paste, so a
/// window cannot make other text one.
#[tauri::command]
#[allow(clippy::too_many_arguments)]
fn paste_plan(
    shell: State<'_, Shell>,
    preferred: State<'_, UserPreferences>,
    records: State<'_, SessionRecords>,
    manager: State<'_, SessionManager>,
    gate: State<'_, PasteGate>,
    id: u64,
    text: String,
    key: Option<String>,
) -> GatedPastePlan {
    let (rules, mapped) = {
        let preferences = preferred.lock();
        (
            preferences.paste_rules(),
            mapped_paste_of(&preferences, key.as_deref(), [text.as_str()]),
        )
    };
    let now = SessionNow::of(
        &manager,
        &records,
        SessionId(id),
        shell.workspace().as_ref(),
    );
    match mapped {
        Some(mapped) => gate.plan_mapped(SessionId(id), &mapped, now, rules),
        None => gate.plan(SessionId(id), &text, now, rules),
    }
}

/// The paste of the mapped key `key` (#374, #375), if the user's keymap
/// maps it to a paste whose text is each of `texts` (at least one).
fn mapped_paste_of<'a>(
    preferences: &Preferences,
    key: Option<&str>,
    texts: impl IntoIterator<Item = &'a str>,
) -> Option<enodix_core::keymap::MappedPaste> {
    let mapped = preferences.mapped_paste(key?)?;
    let mut texts = texts.into_iter().peekable();
    texts.peek()?;
    texts.all(|text| text == mapped.text()).then_some(mapped)
}

/// One member's text of a paste to the multi-send group: its session and
/// the text it is to receive.
#[derive(Deserialize)]
struct GroupPasteMember {
    session: u64,
    text: String,
}

/// How a paste in the calling window's tab `tab` goes out to the
/// multi-send group (#36): to the group's members and at its revision as
/// the core has them now (#116), each the text the window gives it (a
/// member it gives none still counts for the question); one confirmation
/// for all, one token for all their lines. Refused if the tab is no
/// longer a member. `key`: as for `paste_plan`, the mapped key whose text
/// every member is given (#374, #375).
#[tauri::command]
#[allow(clippy::too_many_arguments)]
fn paste_plan_group(
    window: WebviewWindow,
    shell: State<'_, Shell>,
    preferred: State<'_, UserPreferences>,
    records: State<'_, SessionRecords>,
    manager: State<'_, SessionManager>,
    tabs: State<'_, Tabs>,
    gate: State<'_, PasteGate>,
    tab: TabId,
    members: Vec<GroupPasteMember>,
    key: Option<String>,
) -> Result<GatedGroupPastePlan, String> {
    let (rules, mapped) = {
        let preferences = preferred.lock();
        (
            preferences.paste_rules(),
            mapped_paste_of(
                &preferences,
                key.as_deref(),
                members.iter().map(|member| member.text.as_str()),
            ),
        )
    };
    let calling = calling_window(&window)?;
    let group = tabs
        .lock()
        .group_paste_members(calling, tab)
        .map_err(|refused| refused.to_string())?;
    let nows: Vec<SessionNow> = {
        let workspace = shell.workspace();
        group
            .members
            .iter()
            .map(|(_, session)| SessionNow::of(&manager, &records, *session, workspace.as_ref()))
            .collect()
    };
    let planned: Vec<(SessionId, Option<&str>, SessionNow)> = group
        .members
        .iter()
        .zip(nows)
        .map(|((_, session), now)| {
            let text = members
                .iter()
                .find(|member| SessionId(member.session) == *session)
                .map(|member| member.text.as_str());
            (*session, text, now)
        })
        .collect();
    Ok(match mapped {
        Some(mapped) => {
            let receiving: Vec<(SessionId, bool, SessionNow)> = planned
                .into_iter()
                .map(|(session, text, now)| (session, text.is_some(), now))
                .collect();
            gate.plan_group_mapped(&receiving, &mapped, rules, group.revision)
        }
        None => gate.plan_group(&planned, rules, group.revision),
    })
}

/// How one text is pasted into several sessions that are not the
/// multi-send group (#119: the sessions a window shows, for its command
/// window): asked once for all, one token for every session's lines, each
/// session's lines going out as a paste of that session alone. Each
/// session's safety is the core's record of it, as for a single paste.
#[tauri::command]
fn paste_plan_sessions(
    shell: State<'_, Shell>,
    preferred: State<'_, UserPreferences>,
    records: State<'_, SessionRecords>,
    manager: State<'_, SessionManager>,
    gate: State<'_, PasteGate>,
    members: Vec<GroupPasteMember>,
) -> GatedGroupPastePlan {
    let rules = preferred.lock().paste_rules();
    let workspace = shell.workspace();
    // A session named twice would be planned twice, and get its lines twice.
    let mut seen = BTreeSet::new();
    let planned: Vec<(SessionId, &str, SessionNow)> = members
        .iter()
        .filter(|member| seen.insert(member.session))
        .map(|member| {
            let session = SessionId(member.session);
            let now = SessionNow::of(&manager, &records, session, workspace.as_ref());
            (session, member.text.as_str(), now)
        })
        .collect();
    gate.plan_sessions(&planned, rules)
}

/// The user said yes to the paste of `token` (#116): its lines may go out.
#[tauri::command]
fn paste_approve(
    gate: State<'_, PasteGate>,
    manager: State<'_, SessionManager>,
    activity: State<'_, ActivityLog>,
    token: PasteToken,
) -> bool {
    // The core notes the paste in the sessions' logs and the day's list
    // (#153).
    gate.approve_noted(&token, &manager, Some(&activity))
}

/// The paste of `token` is not sent (cancelled): forgotten.
#[tauri::command]
fn paste_forget(gate: State<'_, PasteGate>, token: PasteToken) {
    gate.forget(&token);
}

/// A tab about to join the multi-send group, with its session's safety.
#[derive(Deserialize)]
struct Joining {
    tab: TabId,
    safety: PasteSafety,
}

/// Which of the tabs about to join the multi-send group the user confirms
/// first: the production ones.
#[tauri::command]
fn group_join_check(joining: Vec<Joining>) -> Vec<TabId> {
    let joining: Vec<(TabId, PasteSafety)> = joining
        .into_iter()
        .map(|joining| (joining.tab, joining.safety))
        .collect();
    confirm_joining(&joining)
}

/// The update check (`enodix_core::update`) and, in a release build, the
/// Tauri updater that installs what the user agreed to.
struct Updates {
    checker: UpdateChecker,
    /// The updater plugin is registered (only in builds made by the release
    /// script, which gives it the release key and the server's address).
    updater_plugin: bool,
}

/// How this copy was deployed and whether it can check at all.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct UpdateBuild {
    version: String,
    kind: InstallKind,
    /// The build knows a release server.
    configured: bool,
}

#[tauri::command]
fn update_build(updates: State<'_, Updates>) -> UpdateBuild {
    UpdateBuild {
        version: updates.checker.current_version(),
        kind: updates.checker.kind(),
        configured: updates.checker.source().is_some(),
    }
}

/// The check the app makes on its own, once at start: nothing (and no
/// connection) when the user turned it off or the policy forbids it. Asked
/// again when what the policy says of it changes (#176).
#[tauri::command]
async fn update_check_automatic(
    preferred: State<'_, UserPreferences>,
    updates: State<'_, Updates>,
) -> Result<UpdateStatus, String> {
    let preferences = preferred.lock().clone();
    Ok(updates.checker.automatic(&preferences).await)
}

/// A check the user asked for.
#[tauri::command]
async fn update_check_now(updates: State<'_, Updates>) -> Result<UpdateStatus, String> {
    Ok(updates.checker.check_now().await)
}

/// Installs the release last offered, after the user agreed, if the core
/// allows it (an installed copy with the updater, and no policy against it:
/// asked before the updater's own request), and only the version
/// offered. The updater asks the same release server, checks the
/// download's signature against the release key, starts the installer and
/// ends the app.
#[tauri::command]
async fn update_install(app: AppHandle, updates: State<'_, Updates>) -> Result<(), String> {
    use tauri_plugin_updater::UpdaterExt;
    let offer = updates
        .checker
        .installable(updates.updater_plugin)
        .map_err(|refused| refused.to_string())?;
    let source = updates
        .checker
        .source()
        .ok_or("this build has no release server")?;
    let endpoint = source.url().parse().map_err(|error| format!("{error}"))?;
    let update = app
        .updater_builder()
        .endpoints(vec![endpoint])
        .and_then(|builder| builder.build())
        .map_err(|error| error.to_string())?
        .check()
        .await
        .map_err(|error| format!("the update could not be fetched: {error}"))?
        .ok_or("the release server no longer offers a newer version")?;
    if !offer.is_version(&update.version) {
        return Err(format!(
            "the release server now offers {} instead of {}; check again",
            update.version, offer.version
        ));
    }
    update
        .download_and_install(|_, _| {}, || {})
        .await
        .map_err(|error| format!("the update could not be installed: {error}"))?;
    // On Windows the installer has taken over and the app has ended.
    app.restart();
}

/// Opens the offered release's web page in the default browser.
#[tauri::command]
fn update_open_page(app: AppHandle, updates: State<'_, Updates>) -> Result<String, String> {
    let page = updates
        .checker
        .offer()
        .and_then(|offer| offer.page)
        .ok_or("the release has no web page")?;
    open_in_browser(&app, &page)?;
    Ok(page)
}

#[tauri::command]
fn session_close(
    manager: State<'_, SessionManager>,
    stops: State<'_, PasteStops>,
    id: u64,
) -> Result<(), String> {
    stops.done(id);
    manager
        .close(SessionId(id))
        .map_err(|error| error.to_string())
}

/// The open workspace as it is, without opening it again (a detached
/// window's first look); `None` with none open.
#[tauri::command]
fn workspace_current(shell: State<'_, Shell>) -> Option<WorkspaceView> {
    shell
        .workspace()
        .as_ref()
        .map(|workspace| shell.view(workspace))
}

/// Shows the run `run` in a window of its own (#77): the existing one if
/// it is open, else a new one. The page reads its run from its label.
/// Async: building a window in a synchronous command deadlocks on Windows.
#[tauri::command]
async fn window_detach_run(
    app: AppHandle,
    shell: State<'_, Shell>,
    preferred: State<'_, UserPreferences>,
    workspace: MadeFor,
    run: String,
) -> Result<(), String> {
    read_of(&shell, &workspace, |_| ())?;
    // Run ids are `YYYY-MM-DD_HH-MM-SS[_n]`: valid in a window label.
    if run.is_empty()
        || !run
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
    {
        return Err(format!("{run:?} is not a run"));
    }
    let label = format!("{RUN_WINDOW_PREFIX}{run}");
    if let Some(window) = app.get_webview_window(&label) {
        let _ = window.unminimize();
        return window.set_focus().map_err(|error| error.to_string());
    }
    let theme = window_theme(preferred.lock().theme);
    open_detached(
        &app,
        label,
        format!("{} - run {run}", product_name(&app)),
        theme,
    )
}

/// Opens a detached window: no system frame, the page draws its own
/// (#80), with the shadow that keeps its edge and Windows 11's corners.
fn open_detached(
    app: &AppHandle,
    label: String,
    title: String,
    theme: Option<tauri::Theme>,
) -> Result<(), String> {
    WebviewWindowBuilder::new(app, label, WebviewUrl::default())
        .additional_browser_args(WEBVIEW_ARGUMENTS)
        .use_https_scheme(HTTPS_SCHEME)
        .general_autofill_enabled(false)
        .title(title)
        .inner_size(900.0, 640.0)
        .min_inner_size(420.0, 320.0)
        .theme(theme)
        .decorations(false)
        .shadow(true)
        .build()
        .map(drop)
        .map_err(|error| format!("the window could not be opened: {error}"))
}

/// The label of the window showing the host `host`'s config history.
fn config_window_label(host: &str) -> String {
    let hex: String = host.bytes().map(|byte| format!("{byte:02x}")).collect();
    format!("{CONFIG_WINDOW_PREFIX}{hex}")
}

/// The host whose config history the window labelled `label` shows.
fn config_window_host(label: &str) -> Option<String> {
    let hex = label.strip_prefix(CONFIG_WINDOW_PREFIX)?;
    if hex.is_empty() || hex.len() % 2 != 0 {
        return None;
    }
    let bytes = (0..hex.len())
        .step_by(2)
        .map(|at| u8::from_str_radix(hex.get(at..at + 2)?, 16).ok())
        .collect::<Option<Vec<u8>>>()?;
    String::from_utf8(bytes).ok()
}

/// Shows the host `host`'s config history in a window of its own (#78):
/// the existing one if it is open, else a new one. Async, as for runs.
#[tauri::command]
async fn window_detach_configs(
    app: AppHandle,
    shell: State<'_, Shell>,
    preferred: State<'_, UserPreferences>,
    workspace: MadeFor,
    host: String,
) -> Result<(), String> {
    read_of(&shell, &workspace, |_| ())?;
    if host.is_empty() {
        return Err("no host to show".into());
    }
    let label = config_window_label(&host);
    if let Some(window) = app.get_webview_window(&label) {
        let _ = window.unminimize();
        return window.set_focus().map_err(|error| error.to_string());
    }
    let theme = window_theme(preferred.lock().theme);
    open_detached(
        &app,
        label,
        format!("{} - config history {host}", product_name(&app)),
        theme,
    )
}

/// The main window, brought forward.
fn focused_main(app: &AppHandle) -> Result<WebviewWindow, String> {
    let main = app
        .get_webview_window(MAIN_WINDOW)
        .ok_or("the main window is gone")?;
    let _ = main.unminimize();
    let _ = main.set_focus();
    Ok(main)
}

/// Docks the calling detached window back: the main window shows its run
/// (`dock-run`) or config history (`dock-configs`) as a tab and takes the
/// focus, and the window closes.
#[tauri::command]
async fn window_dock(app: AppHandle, window: WebviewWindow) -> Result<(), String> {
    let label = window.label();
    let (event, subject) = if let Some(run) = label.strip_prefix(RUN_WINDOW_PREFIX) {
        (DOCK_RUN_EVENT, run.to_string())
    } else if let Some(host) = config_window_host(label) {
        (DOCK_CONFIGS_EVENT, host)
    } else {
        return Err("only a detached window docks back".into());
    };
    let main = focused_main(&app)?;
    main.emit_to(MAIN_WINDOW, event, subject)
        .map_err(|error| error.to_string())?;
    window.destroy().map_err(|error| error.to_string())
}

/// From a detached config history: the main window opens a backup of its
/// host (`back-up-host`, a job tab at pre-flight) and takes the focus.
#[tauri::command]
async fn window_back_up(app: AppHandle, window: WebviewWindow) -> Result<(), String> {
    let host = config_window_host(window.label()).ok_or("not a config history window")?;
    focused_main(&app)?
        .emit_to(MAIN_WINDOW, BACK_UP_HOST_EVENT, host)
        .map_err(|error| error.to_string())
}

/// Closes every detached window (their jobs go on).
fn close_detached(app: &AppHandle) {
    for (label, window) in app.webview_windows() {
        if label != MAIN_WINDOW {
            let _ = window.destroy();
        }
    }
}

/// Closes every run and config history window: the main window switched
/// workspace, and what they show belongs to the other one. Session windows
/// stay (#84): their sessions stay open across a switch, as tabs do.
#[tauri::command]
fn windows_close_detached(app: AppHandle) {
    for (label, window) in app.webview_windows() {
        if label != MAIN_WINDOW && session_windows::window_of(&label).is_none() {
            let _ = window.destroy();
        }
    }
}

pub fn run() {
    let context = tauri::generate_context!();
    // Only a release build (`scripts/release.mjs`) configures the updater:
    // its public key and the release server's address. Only Windows
    // installs updates (`InstallKind::detect`): elsewhere the address is
    // used for the check alone, and the plugin is left out.
    let updater_config = context.config().plugins.0.get("updater").cloned();
    let updater = if cfg!(windows) {
        updater_plugin(updater_config.as_ref())
    } else {
        None
    };
    let updater_plugin = updater.is_some();
    let mut builder = tauri::Builder::<Runtime>::new()
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_opener::init());
    if let Some(updater) = updater {
        builder = builder.plugin(updater);
    }
    // A variable set and ignored is told on standard error (#98), like the
    // shell's other warnings: the app keeps no log of its own, and a
    // Windows release build has no console to show it.
    let launch = Launch::of_this_process();
    for warning in &launch.warnings {
        eprintln!("{warning}");
    }
    // The administrator's policy (#176): read from here on, on a thread of
    // its own, so that the first decision need not wait for it. The core
    // asks it by itself.
    match &launch.policy_file {
        Some(file) => enodix_core::policy::start_test_run(file.clone()),
        None => enodix_core::policy::start(),
    }
    // The only place the app looks for the secret managers' clients on the
    // user's own `PATH`: the tests say where theirs are, and a test run
    // (`--smoke`) uses only those its preferences name.
    let secret_programs = if launch.smoke {
        SecretPrograms::default()
    } else {
        SecretPrograms::of_this_computer()
    };
    let start = Start {
        launch,
        secret_programs,
        serial_ports: None,
        updater_config,
        updater_plugin,
        watch_computer: true,
    };
    with_app(builder, start)
        .build(context)
        .expect("failed to start the app")
        .run(|app, event| {
            if let tauri::RunEvent::Exit = event {
                end_with_the_app(app);
            }
        });
}

/// The updater plugin for a build whose updater configuration is `config`
/// (#98): only when the core finds that it may install
/// (`update::updater_config_installs`: the release key, the signature made
/// to name the version, no downgrade and no `dangerous` setting). With
/// that, the plugin refuses an installer whose signature names another
/// version than the release server announces, or none. Without a
/// configuration, or with one that may not install, there is no plugin
/// and the build only announces updates.
fn updater_plugin<R: tauri::Runtime>(
    config: Option<&serde_json::Value>,
) -> Option<tauri::plugin::TauriPlugin<R, tauri_plugin_updater::Config>> {
    match enodix_core::update::updater_config_installs(config?) {
        Ok(()) => Some(tauri_plugin_updater::Builder::new().build()),
        Err(error) => {
            eprintln!("the updater is off: its configuration {error}");
            None
        }
    }
}

/// The data folders of the installed app, under every name; none where the
/// system does not say where they are.
fn installed_folders<R: tauri::Runtime>(app: &tauri::App<R>) -> Vec<PathBuf> {
    let (Ok(settings), Ok(local)) = (app.path().data_dir(), app.path().local_data_dir()) else {
        return Vec::new();
    };
    data_folders::NameFolders::installed(&settings, &local, &app.config().identifier)
}

/// What `run` reads from the environment and the app's configuration
/// before the app starts. The shell's tests (#70) give their own: a data
/// folder of their own, credentials in memory, virtual serial ports.
struct Start {
    /// The arguments and variables this run honours (#98): the data
    /// folder (else the system's per-user one), the credential store
    /// (`memory`, `none`, else the keychain), whether it is a test run.
    launch: Launch,
    /// Where the secret managers' clients are looked for (#177), those the
    /// preferences name aside.
    secret_programs: SecretPrograms,
    /// The serial ports sessions open, else the system's.
    serial_ports: Option<Arc<dyn SerialPorts>>,
    /// The updater's configuration (a release build's only).
    updater_config: Option<serde_json::Value>,
    /// Whether the updater plugin was added (it installs updates).
    updater_plugin: bool,
    /// Whether the system is watched for the computer locking or going to
    /// sleep (#96). The tests give those events themselves.
    watch_computer: bool,
}

/// The app on `builder`: its state, its main window, its window events and
/// every command the interface calls.
fn with_app(builder: tauri::Builder<Runtime>, start: Start) -> tauri::Builder<Runtime> {
    let Start {
        launch,
        secret_programs,
        serial_ports: ports,
        updater_config,
        updater_plugin,
        watch_computer,
    } = start;
    let Launch {
        smoke,
        data_folder,
        credential_store,
        web_links_to,
        update_endpoint,
        // Started in `run`.
        policy_file: _,
        warnings: _,
    } = launch;
    let in_order = InOrder::default();
    builder
        .manage(in_order.clone())
        .manage(TestRun {
            smoke,
            web_links_to,
        })
        .setup(move |app| {
            // Who the user is, asked of the system off the main thread: a
            // record made before it answers uses the environment's answer,
            // marked, never waiting (#363).
            enodix_core::logging::start_operator_lookup();
            // The app's identifier, defined once (`tauri.conf.json`): its
            // data folders and its keychain entries are named after it.
            let identifier = app.config().identifier.clone();
            // The keychain is looked for beside the start (on Linux the
            // Secret Service may take seconds to answer, #97); nothing
            // here waits for it.
            if credential_store.is_none() {
                KeychainStore::look_for();
            }
            // Saved logins under a former identifier exist only in
            // Credential Manager: the Linux keychain came after the rename
            // (#185), so the move never waits for the Secret Service.
            let keychain_wanted = credential_store.is_none() && cfg!(windows);
            // A scheduled run is given the same data folder (#329).
            let given_data_folder = data_folder.clone();
            let installed_folders = installed_folders(app);
            let (data_folder, local_folder, log_folder, keychain_prefix, renamed) =
                match data_folder {
                    Some(folder) => {
                        let logs = folder.join("logs");
                        (folder.clone(), folder, logs, identifier, None)
                    }
                    // Logs, config backups, job results and the Python
                    // environment stay on this computer (#128): on Windows
                    // the local app data, not the roaming one. Elsewhere
                    // the app has one data folder.
                    None => {
                        let settings = app.path().app_data_dir()?;
                        let current = data_folders::NameFolders {
                            local: if cfg!(windows) {
                                app.path().app_local_data_dir()?
                            } else {
                                settings.clone()
                            },
                            settings,
                        };
                        let formers: Vec<data_folders::NameFolders> =
                            data_folders::FORMER_IDENTIFIERS
                                .iter()
                                .map(|name| data_folders::NameFolders {
                                    settings: beside(&current.settings, name),
                                    local: beside(&current.local, name),
                                })
                                .collect();
                        // Before anything reads it, and before the window
                        // (WebView2's folder is in the local one): what is
                        // under a former identifier moves (#185).
                        let product = app.package_info().name.clone();
                        let version = app.package_info().version.to_string();
                        let taken = data_folders::take_over(data_folders::Takeover {
                            formers: formers
                                .iter()
                                .zip(data_folders::FORMER_IDENTIFIERS)
                                .map(|(folders, name)| data_folders::Former {
                                    folders: folders.clone(),
                                    keychain: keychain_wanted.then(|| KeychainStore::new(*name)),
                                })
                                .collect(),
                            current: current.clone(),
                            keychain: keychain_wanted
                                .then(|| KeychainStore::new(identifier.clone())),
                            product: &product,
                            version: &version,
                            watch: &mut |_| {},
                        });
                        if taken.moved {
                            eprintln!("moved the data under a former name to {identifier}");
                        }
                        match taken.in_use {
                            data_folders::NameInUse::Current => (
                                current.settings,
                                current.local,
                                app.path().app_log_dir()?,
                                identifier,
                                Some(taken),
                            ),
                            data_folders::NameInUse::Former(index) => {
                                let former = formers[index].clone();
                                (
                                    former.settings,
                                    former.local.clone(),
                                    former.local.join("logs"),
                                    data_folders::FORMER_IDENTIFIERS[index].to_owned(),
                                    Some(taken),
                                )
                            }
                        }
                    }
                };
            // Only this user may read the data folders (#97, Unix): made
            // 0700 at every start, before anything is written in them.
            let own_folders = [
                data_folder.clone(),
                local_folder.clone(),
                log_folder.clone(),
            ];
            let own: Vec<&Path> = own_folders.iter().map(PathBuf::as_path).collect();
            // Said in the data notice too: a data folder that is a link to
            // a folder others can open is left as it is (#356).
            let mut not_private = Vec::new();
            for (folder, error) in private::private_folders(&own) {
                // Printed with the other notices below.
                not_private.push(data_folders::Notice {
                    what: data_folders::DATA_FOLDER,
                    kind: data_folders::NoticeKind::NotPrivate,
                    message: format!("{} cannot be made private: {error}", folder.display()),
                });
            }
            // What an older version wrote with the system's default
            // permissions is tightened once, beside the start: a large log
            // tree is walked once, not at every start.
            let record = local_folder.join(private::TIGHTENED_FILE);
            std::thread::spawn(move || {
                let own: Vec<&Path> = own_folders.iter().map(PathBuf::as_path).collect();
                if let Some(done) = private::tighten_once(&own, &record) {
                    for (path, error) in done.failed {
                        eprintln!("{} cannot be made private: {error}", path.display());
                    }
                }
            });
            // Before anything reads them: what an older version kept in
            // the roaming folder moves to the local one, once (#128).
            let mut settled = data_folders::settle(&data_folder, &local_folder);
            // The move of the name is over, or it is waiting: its lock
            // goes now that this copy holds the folders in use.
            if let Some(taken) = renamed {
                settled.notices.splice(0..0, taken.notices);
            }
            settled.notices.extend(not_private);
            for what in &settled.moved {
                eprintln!("moved {what} to {}", local_folder.display());
            }
            for notice in &settled.notices {
                eprintln!("{}", notice.message);
            }
            let folders = settled.folders.clone();
            // The vault, if its file is in the data folder, replaces the
            // keychain (layered the same way over the smoke's memory store).
            // Without a keychain (Linux; the smoke's `none`) it is the only
            // store.
            let vault = vault_file(&data_folder);
            // The logins in the keychain that are this data folder's: a
            // folder this copy was given has names of its own there, given
            // before anything is opened in it, whichever store this run
            // uses (#519).
            let keychain =
                FolderKeychain::new(keychain_prefix, data_folder.clone(), &installed_folders);
            let keychain = match &given_data_folder {
                Some(_) => keychain.with_own_names(),
                None => keychain,
            };
            let credentials = Arc::new(
                match credential_store.as_deref() {
                    Some("memory") => ActiveStore::new(Box::new(MemoryStore::new()), vault),
                    Some("none") => ActiveStore::without_keychain(vault),
                    // Entries are named after the app's identifier (the
                    // former one while the data is still under it), which
                    // stays put if the product is renamed, and after the
                    // data folder if it has names of its own.
                    // Decided the first time it is needed, so that the window
                    // never waits for the Secret Service (#97), and asked
                    // again while there is none: a keyring that starts
                    // after the app is used without a restart (#356).
                    _ => ActiveStore::deciding(
                        move || {
                            KeychainStore::is_supported().then(|| {
                                Box::new(keychain.clone())
                                    as Box<dyn enodix_core::credentials::CredentialStore>
                            })
                        },
                        vault,
                    ),
                }
                // Its record in the local folder, apart from the vault,
                // which roams (#98).
                .with_record(vault_record_file(&local_folder))
                // Asked once, before the first password is stored (#509).
                .offering_vault(vault_offer_file(&local_folder)),
            );
            // Found by whichever call uses the store first: told from a
            // thread of its own, as locking waits for that call to end.
            let noticing = app.handle().clone();
            credentials.on_noticed(move |now| {
                let app = noticing.clone();
                std::thread::spawn(move || vault_noticed(&app, now));
            });
            // Scripts get credentials from the running app over a pipe only
            // this user can open (the headless binary asks there first).
            // Without it (another instance serves already) they read the
            // store themselves.
            let access = AgentAccess::new();
            let emitter = app.handle().clone();
            access.on_request(move |request| {
                if let Err(error) = emitter.emit(AGENT_REQUEST_EVENT, request) {
                    eprintln!("cannot report a credential request: {error}");
                }
            });
            // A program outside every job gets nothing before the user's
            // yes (#95): the question goes to the main window, if it is
            // there to be seen (shown, not minimised, the vault not
            // locked); else the core refuses at once.
            let asking = app.handle().clone();
            access.on_question(move |question| {
                let Some(main) = asking.get_webview_window(MAIN_WINDOW) else {
                    return false;
                };
                let seen = main.is_visible().unwrap_or(false)
                    && !main.is_minimized().unwrap_or(true)
                    && asking
                        .try_state::<Shell>()
                        .is_some_and(|shell| shell.credentials.status() != VaultStatus::Locked);
                seen && asking
                    .emit_to(MAIN_WINDOW, AGENT_QUESTION_EVENT, question)
                    .is_ok()
            });
            let closing = app.handle().clone();
            access.on_question_closed(move |id| {
                let _ = closing.emit_to(MAIN_WINDOW, AGENT_QUESTION_CLOSED_EVENT, id);
            });
            app.manage(AgentRequests(access.clone()));
            // The agent starts once the sessions it offers scripts (#161)
            // can be answered for: below, after the shell is kept.
            let agent_store = credentials.clone();
            let agent_folder = data_folder.clone();
            // Trusted host keys are per user, beside the app state.
            let known_hosts = KnownHosts::in_data_folder(&data_folder);
            // So are the hosts the user always forwards the agent to,
            // never in a workspace.
            let manager = match ports {
                None => SessionManager::new(known_hosts.clone()),
                Some(ports) => SessionManager::with_serial_ports(
                    known_hosts.clone(),
                    OutputOptions::default(),
                    ports,
                ),
            };
            // What is sent to devices outside a session's log is recorded with
            // the logs (#495): from below on, once it is known where they go.
            let actions = ActionRecord::default();
            let manager = manager
                // How each device took a stored password before (#488).
                .with_login_methods(LoginMethods::in_data_folder(&data_folder))
                .with_agent_approvals(
                    AgentApprovals::in_data_folder(&data_folder).with_record(actions.clone()),
                )
                // The remote forwards always opened, in
                // remote_forwards.json (#126).
                .with_remote_forward_approvals(
                    RemoteForwardApprovals::in_data_folder(&data_folder)
                        .with_record(actions.clone()),
                )
                // The user's own forwards, in own_forwards.json (#126).
                .with_own_forwards(OwnForwards::in_data_folder(&data_folder))
                // A workspace's CA file for telnet over TLS is approved
                // in approvals.json (#133).
                .with_approvals(
                    Approvals::in_data_folder(&data_folder).with_record(actions.clone()),
                );
            // Anti-idle strings are never sent to a multi-send member (#111).
            let tabs = Tabs::new();
            tabs.lock().share_group_with(manager.multi_send_sessions());
            // Locking the vault drops the logins the sessions keep (#96).
            let locker = Arc::new(VaultLocker::new(credentials.clone(), manager.clone()));
            // The other places logins wait in: the job plans on screen and
            // the Files tabs' connections to come.
            let forgetting = app.handle().clone();
            locker.on_lock(move || {
                if let Some(plans) = forgetting.try_state::<JobPlans>() {
                    plans.lock().forget_for_lock();
                }
                if let Some(files) = forgetting.try_state::<files::FileTabs>() {
                    files.browsers.forget_logins();
                }
                // The backups on login, waiting at their question or not.
                if let Some(configs) = forgetting.try_state::<Configs>() {
                    configs.1.forget_logins();
                }
            });
            // The Port forwards tabs (#126): the sessions' own approvals,
            // host keys and vault locks.
            app.manage(forwards::ForwardTabs {
                connections: ForwardConnections::new(&manager),
            });
            app.manage(manager);
            // A key's passphrase the user chose to save in the profile (#121)
            // goes where the profile's secrets go.
            let saving = app.handle().clone();
            enodix_core::session::on_save_key_passphrase(move |key_file, owner, passphrase| {
                let Some(shell) = saving.try_state::<Shell>() else {
                    return Err("the app is not ready".into());
                };
                {
                    // Held: one change of the profiles after another.
                    let guard = shell.hold_workspace();
                    let Some(workspace) = guard.as_ref() else {
                        return Err("no workspace is open".into());
                    };
                    shell
                        .profiles(workspace)
                        .save_key_passphrase(owner, key_file, passphrase)
                        .map_err(|error| error.to_string())?;
                }
                // The Credentials view shows whether a passphrase is stored.
                let _ = saving.emit(PROFILES_CHANGED_EVENT, ());
                Ok(())
            });
            // The Files tab's connections (#103) check the same keys. The
            // editor's scratch folders (a device's file in transit) go in
            // the private local folder; those a crash left, there or in
            // the temporary folder where older versions made them, go
            // once a day old (#359).
            let scratch = local_folder.join("edit");
            {
                let scratch = scratch.clone();
                std::thread::spawn(move || {
                    let now = std::time::SystemTime::now();
                    enodix_core::files::sweep_edit_scratch(&scratch, now);
                    enodix_core::files::sweep_edit_scratch(&std::env::temp_dir(), now);
                });
            }
            app.manage(files::FileTabs {
                browsers: enodix_core::files::FileBrowsers::with_scratch_folder(scratch),
                known_hosts,
            });
            app.manage(tabs);
            app.manage(jumps::JumpLogins::default());
            // The paste plans given out and not yet sent (#116).
            app.manage(PasteGate::new());
            app.manage(PasteStops::default());
            app.manage(group::GroupWaiting::default());
            app.manage(SessionRelays::new());
            app.manage(SessionRecords::new());
            app.manage(enodix_core::paste::PasteWaits::new());
            app.manage(Recordings::new());
            app.manage(CsvFile(Mutex::new(None)));
            app.manage(NornirFiles(Mutex::new(None)));
            app.manage(SshConfigFiles(Mutex::new(None)));
            app.manage(SessionFiles(Mutex::new(None)));
            app.manage(JobPlans::default());
            app.manage(EnrichPreviews(Mutex::new(None)));
            // Job runs are per user, in the local data folder, keyed by
            // workspace id.
            let version = app.package_info().version.to_string();
            let runs = RunStore::new(folders.jobs.clone())
                .with_app_version(&version)
                .with_record(actions.clone());
            // What was done from this computer, for the day's list (#153).
            let activity = ActivityLog::new(runs.clone())
                .with_app_version(&version)
                .with_record(actions.clone());
            app.manage(StepRuns::new().with_activity(activity.clone()));
            app.manage(activity.clone());
            // Runs kept before secret answers were left out are cleaned
            // of them, once (#94).
            app.manage(RunsCleaned(Mutex::new(runs.clean_secret_answers_once())));
            app.manage(Runs(runs));
            // Config backups likewise.
            // What the user approved of what a workspace sends out of
            // sight (#89): per user, never in a workspace.
            let approvals = Approvals::in_data_folder(&data_folder).with_record(actions.clone());
            app.manage(Configs(
                ConfigStore::new(folders.configs.clone()),
                LoginBackupGate::new(approvals.clone()),
            ));
            // Holds the running copy's lock on the data folders for the
            // app's life.
            app.manage(DataMove(settled));
            app.manage(RunningJobs::new());
            app.manage(Arc::new(Live::default()));
            app.manage(tftp::TftpServers::default());
            app.manage(sftp::SftpServers::default());
            app.manage(ftp::FtpServers::default());
            let preferences = Preferences::load(&data_folder);
            app.state::<Configs>()
                .0
                .set_git_repositories(preferences.git_repositories());
            app.state::<Configs>()
                .0
                .set_git_masking(preferences.config_git_mask_secrets);
            let theme = window_theme(preferences.theme);
            let log_preferences = (
                preferences.log_folder.clone(),
                preferences.log_file_name.clone(),
            );
            let copied = preferences.clone();
            locker.set_idle_minutes(preferences.vault_lock_minutes);
            locker.set_lock_with_computer(preferences.vault_lock_with_computer);
            // Scripts ask the same lookups, and a lock drops what they hold.
            let clients = secret_managers::ManagerClients::new(
                app.handle(),
                secret_programs.clone(),
                &preferences,
            );
            let secret_lookups = clients.lookups().clone();
            access.set_secret_lookups(&secret_lookups);
            locker.watch_secret_lookups(&secret_lookups);
            app.manage(clients);
            let shared_jumps = app.state::<SessionManager>().shared_jumps();
            shared_jumps.set_sharing(preferences.jump_sharing());
            jumps::tell_windows(app.handle().clone(), shared_jumps.clone());
            policy::tell_windows(app.handle().clone());
            app.manage(UserPreferences(Mutex::new(preferences)));
            app.manage(VaultLock(locker.clone()));
            // The computer locking or going to sleep (#96): the core locks
            // if the preference says so.
            // What is watched is said to the user (#355).
            app.manage(computer_lock::ComputerWatch(Mutex::new(
                computer_lock::WatchStatus::not_watched(if watch_computer {
                    "not watched yet: starting"
                } else {
                    "this run of the app does not watch the system"
                }),
            )));
            if watch_computer {
                computer_lock::watch(app.handle().clone());
            }
            // The idle lock (#96): the core says when it is time.
            let idle = app.handle().clone();
            std::thread::spawn(move || loop {
                std::thread::sleep(IDLE_LOCK_CHECK);
                if locker.lock_if_idle(Moment::now()) {
                    let _ = idle.emit(VAULT_CHANGED_EVENT, VaultStatus::Locked);
                }
            });
            let program_folder = std::env::current_exe()?
                .parent()
                .map(PathBuf::from)
                .unwrap_or_default();
            let override_address = update_endpoint.clone();
            let built_in = updater_config
                .as_ref()
                .and_then(|config| config.get("endpoints")?.get(0)?.as_str());
            // Where the bundle's resources are (the Python wheel; a Linux
            // package's marker): beside the program on Windows and in a
            // build folder, the package's `/usr/lib/<product>` on Linux.
            let resource_folder = app
                .path()
                .resource_dir()
                .unwrap_or_else(|_| program_folder.clone());
            let install = InstallKind::detect(&program_folder, &resource_folder);
            let checker = UpdateChecker::new(
                UpdateSource::choose(override_address.as_deref(), built_in),
                &app.package_info().version.to_string(),
                install,
            )?;
            // Schedules (#329): registered with the system's scheduler by
            // an installed copy; a test run writes them to a folder.
            app.manage(schedules::Schedules::new(schedule::scheduling_for(
                schedule::SchedulingPlace {
                    local_folder: local_folder.clone(),
                    program: std::env::current_exe()?,
                    cli: program_folder.join(format!("enodix-cli{}", std::env::consts::EXE_SUFFIX)),
                    install,
                    data_folder: given_data_folder,
                    product: product_name(app.handle()),
                    smoke_folder: smoke.then(|| local_folder.join("smoke-scheduled-tasks")),
                },
            )));
            schedules::check_at_start(app.handle().clone());
            app.manage(python::PythonSetup::new(
                folders.clone(),
                program_folder.clone(),
                resource_folder,
                app.package_info().version.to_string(),
            ));
            app.manage(Updates {
                checker,
                updater_plugin,
            });
            let log_copies = LogCopies::default();
            log_copies.tell(activity.clone());
            // A log that could not be closed is listed in Today (#363).
            let logs = LogFolder::new(log_folder)
                .with_app(&product_name(app.handle()), &version)
                .with_activity(activity.clone())
                .with_copies(log_copies.clone());
            actions.start(logs.clone(), &version, approvals.clone());
            actions.set_preference(&log_preferences.0);
            app.manage(Shell {
                approvals,
                places: LoginPlaces::in_data_folder(&data_folder),
                layouts: LayoutStore::new(data_folder.clone()),
                data_folder,
                app_state: Mutex::new(()),
                log_preferences: Mutex::new(log_preferences),
                logs,
                log_copies,
                actions,
                credentials,
                secret_lookups,
                jumps: shared_jumps,
                reconnects: AutoReconnects::new(),
                workspace: OpenWorkspace::default(),
                comments_let_go: Mutex::new(None),
                watcher: Mutex::new(None),
            });
            if let Err(error) = app.state::<Shell>().copy_logs(&copied) {
                eprintln!("the session logs are not copied: {error}");
            }
            // Scripts get credentials from the running app over a pipe
            // only this user can open (the headless binary asks there
            // first), and the live sessions the user grants them (#161).
            // Without it (another instance serves already) they read the
            // store themselves.
            let agent = scripts::start(app.handle(), &agent_folder, agent_store, access, activity);
            app.manage(CredentialAgent(agent));
            let title = product_name(app.handle());
            let main = WebviewWindowBuilder::new(app, MAIN_WINDOW, WebviewUrl::default())
                .additional_browser_args(WEBVIEW_ARGUMENTS)
                .use_https_scheme(HTTPS_SCHEME)
                .general_autofill_enabled(false)
                .title(title)
                .inner_size(1100.0, 720.0)
                .min_inner_size(480.0, 320.0)
                .theme(theme)
                // The app draws its own frame (#80): its top bar drags the
                // window and holds the window's buttons. The shadow keeps
                // the frame's edge, and on Windows 11 its rounded corners.
                .decorations(false)
                .shadow(true)
                .build()?;
            // The engine ending as a whole ends the app (#120); the session
            // windows' pages are asked whether they answer.
            session_windows::watch_main(&main);
            app.manage(session_windows::Answers::default());
            session_windows::ask_pages(app.handle().clone());
            Ok(())
        })
        // Closing the main window closes the detached ones (and so the app).
        // A session window gone without docking back hands its sessions to
        // the main window (#84).
        .on_window_event(|window, event| {
            if !matches!(event, tauri::WindowEvent::Destroyed) {
                return;
            }
            if window.label() == MAIN_WINDOW {
                // The Files tabs' connections go with their window.
                window.state::<files::FileTabs>().browsers.close_all();
                // And every port opened without a terminal (#126).
                window
                    .state::<forwards::ForwardTabs>()
                    .connections
                    .close_all();
                close_detached(window.app_handle());
            } else {
                // Its Files tabs' connections go with it (#167).
                // On the runtime, so that a cancelled upload removes its
                // partial file before the browsers drop.
                if let Some(id) = session_windows::window_of(window.label()) {
                    let _runtime = tauri::async_runtime::handle().inner().enter();
                    window.state::<files::FileTabs>().browsers.close_owner(id.0);
                }
                session_windows::destroyed(window.app_handle(), window.label());
            }
        })
        .invoke_handler(in_order.handler(tauri::generate_handler![
            forwards::host_forwards_planned,
            forwards::host_forwards_open,
            forwards::host_forwards_answer,
            forwards::host_forwards_decide_host_key,
            forwards::host_forwards_decide,
            forwards::host_forwards_cancel,
            forwards::host_forwards_start,
            forwards::host_forwards_stop,
            forwards::host_forwards_close,
            jumps::shared_jumps_list,
            jumps::shared_jumps_in_use,
            jumps::shared_jumps_close,
            jumps::job_jumps_log_in,
            jumps::job_jumps_answer,
            jumps::job_jumps_decide_host_key,
            jumps::job_jumps_cancel,
            files::files_open,
            files::files_answer,
            files::files_decide_host_key,
            files::files_cancel,
            files::files_close,
            files::files_close_host,
            files::files_upload,
            files::files_download,
            files::files_plan_upload_folder,
            files::files_plan_download_folder,
            files::files_discard_plan,
            files::files_start_folder,
            files::files_folder_summary,
            files::files_cancel_folder,
            files::files_plan_sync,
            files::files_start_sync,
            files::files_send,
            files::files_send_in_place,
            files::files_send_anyway,
            files::files_space,
            files::files_edit_open,
            files::files_edit_save,
            files::files_resume_anyway,
            files::files_fetch,
            files::files_present,
            files::files_existing_locally,
            files::files_list_local,
            files::files_local_roots,
            files::files_check_resume,
            files::files_resume,
            files::files_cancel_transfer,
            files::files_list,
            files::files_rename,
            files::files_permissions,
            files::files_set_permissions,
            files::files_set_keep_times,
            files::files_set_keep_times_scp,
            files::files_set_parallel,
            files::files_parallel,
            files::files_delete,
            files::files_make_folder,
            data_notices,
            runs_cleaned,
            enrich_preview,
            workspace_current,
            window_detach_run,
            window_detach_configs,
            window_back_up,
            window_dock,
            windows_close_detached,
            session_windows::session_record,
            session_windows::session_release,
            session_windows::window_open_session,
            session_windows::session_window_take,
            session_windows::session_attach,
            session_windows::session_dock,
            session_windows::session_window_close,
            session_windows::session_window_answering,
            session_windows::session_window_take_back,
            session_windows::session_window_take_tab,
            session_windows::session_dock_all,
            session_windows::session_windows_list,
            session_windows::snippet_target,
            session_windows::terminal_used,
            session_windows::snippet_send_to,
            session_windows::main_window_request,
            session_windows::main_window_connect,
            session_windows::main_window_close,
            session_windows::session_windows_live,
            session_windows::session_windows_files,
            session_windows::session_windows_close_files,
            session_windows::files_activity,
            session_windows::session_windows_close_workspace,
            session_snippet_expand,
            snippet_buttons,
            session_buttons,
            jobs_live,
            jobs_forget_finished,
            enrich_apply,
            app_name,
            smoke_run,
            session_auto_reconnect_stop,
            session_auto_reconnect_restart,
            app_quit,
            vault_status,
            computer_watch_status,
            credential_agent_requests,
            credential_agent_questions,
            credential_agent_answer,
            credential_agent_decisions,
            credential_agent_forget,
            scripts::script_session_questions,
            scripts::script_session_answer,
            scripts::script_session_grants,
            scripts::script_session_revoke,
            vault_keychain,
            vault_unlock,
            vault_offered,
            vault_decline,
            vault_turn_on,
            vault_other_logins,
            vault_take_in_others,
            vault_change_password,
            vault_turn_off,
            vault_start_over,
            vault_older_file,
            vault_accept_file,
            vault_undecided,
            vault_keep_logins,
            vault_use_without_comparing,
            vault_forget_missing,
            vault_lock,
            vault_user_input,
            workspace_open,
            workspace_folder_kind,
            workspace_folder_access,
            workspace_folder_approve,
            workspace_create,
            workspaces_list,
            workspace_forget,
            workspace_restore,
            folder_create,
            folder_rename,
            folder_move,
            folder_delete,
            folder_set_description,
            folder_save_settings,
            folder_set_tags,
            comments_let_go,
            settings_resolve,
            workspace_search,
            filter_apply,
            hosts_export,
            filter_save,
            filter_delete,
            highlight_lines,
            highlight_built_in_rules,
            highlight_rule_save,
            highlight_rule_delete,
            platform_save,
            platform_delete,
            snippet_find,
            snippet_save,
            snippet_delete,
            snippet_expand,
            snippet_expand_group,
            job_plan,
            job_plan_forget,
            workspace_scripts,
            job_start,
            job_cancel,
            job_run_again,
            saved_job_save,
            saved_job_delete,
            saved_job_secret_answers,
            saved_job_plan,
            schedules::schedules_list,
            schedules::schedules_check_dismiss,
            schedules::schedule_plan,
            schedules::schedule_set,
            schedules::schedule_remove,
            schedules::schedule_move_here,
            job_runs,
            job_runs_mark,
            activity_day,
            job_run,
            job_run_output,
            job_run_search,
            job_compare,
            job_run_export,
            job_run_delete,
            job_runs_older_than,
            host_create,
            host_save_quick,
            host_rename,
            host_move,
            host_delete,
            hosts_connect_plan,
            hosts_setting_plan,
            hosts_setting_write,
            hosts_move,
            hosts_delete,
            host_save,
            csv_import_read,
            csv_import_preview,
            csv_import_run,
            nornir_import_preview,
            nornir_import_run,
            ssh_config_default_path,
            ssh_config_import_preview,
            ssh_config_import_run,
            session_import_read,
            session_import_preview,
            session_import_run,
            profiles_list,
            profile_save,
            secret_managers::secret_managers_list,
            secret_managers::secret_lookups_waiting,
            secret_managers::secret_lookup_stop,
            profile_delete,
            agent_keys,
            secret_save,
            secret_proxy_login,
            secret_delete,
            host_login,
            log_settings,
            log_copy_status,
            logs_check,
            log_folder_approve,
            retention_asks,
            retention_approve,
            retention_delete_held,
            log_file_name_preview,
            log_ticket_needed,
            login_address_accept,
            logins_waiting,
            logins_accept,
            session_open,
            session_write,
            session_paste_stop,
            session_input,
            steps::steps_preview,
            steps::steps_start,
            steps::steps_stop,
            steps::steps_check,
            paste_wait::paste_wait_begin,
            recording::session_record_start,
            recording::session_record_stop,
            recording::session_record_discard,
            paste_wait::paste_wait_line,
            paste_wait::paste_wait_end,
            session_answer,
            session_decide_host_key,
            session_decide_agent_forwarding,
            session_decide_remote_forward,
            session_decide_login_backup,
            platform_approve,
            approvals::approvals_list,
            approvals::approval_take_back,
            approvals::approvals_take_back_all,
            session_acknowledge,
            session_resize,
            session_close,
            session_break,
            session_transfer_start,
            session_transfer_cancel,
            session_transfer_answer,
            session_zmodem_refuse,
            session_forwards,
            forwards_list,
            forward_stop,
            tftp::tftp_offer,
            tftp::tftp_start,
            tftp::tftp_status,
            tftp::tftp_stop,
            sftp::sftp_offer,
            sftp::sftp_start,
            sftp::sftp_status,
            sftp::sftp_stop,
            ftp::ftp_offer,
            ftp::ftp_start,
            ftp::ftp_status,
            ftp::ftp_stop,
            serial_ports,
            local_shell_list,
            own_shell_problem,
            own_shell_save,
            own_shell_remove,
            session_reconnect,
            session_duplicate,
            session_discard,
            logs_open_folder,
            config_versions,
            config_backed_up,
            config_version,
            config_diff,
            config_search,
            config_compare_hosts,
            config_export,
            config_text_for_export,
            scrollback_save,
            host_web_links,
            own_forwards_list,
            own_forward_add,
            own_forward_change,
            own_forward_remove,
            own_forward_keep_here,
            forward_check,
            web_link_open,
            layout_reset,
            layout_edit,
            layout_offer,
            layout_dismiss_offer,
            layout_names,
            layout_save_named,
            layout_delete_named,
            layout_restore,
            layout_connect_restored,
            preferences_get,
            reserved_keys,
            preferences_save,
            preferences_zoom,
            paste_plan,
            paste_plan_group,
            paste_plan_sessions,
            paste_approve,
            paste_forget,
            paste_stop,
            paste_part_over,
            group_join_check,
            group::group_members,
            group::group_overview,
            group::group_paste_send,
            group::group_paste_check,
            group::session_safety,
            policy::policy_get,
            policy::policy_held_settings,
            update_build,
            update_check_automatic,
            update_check_now,
            update_install,
            update_open_page,
            python::python_status,
            python::python_offer,
            python::python_plan,
            python::python_setup,
            python::python_setup_cancel,
            python::python_use_interpreter,
            python::python_turn_off
        ]))
}

/// How long the app waits, as it quits, for the logs of open sessions to be
/// finished (#154): a disk or share that answers takes a moment.
const LOGS_CLOSE_WAIT: std::time::Duration = std::time::Duration::from_secs(3);

/// How long it then waits for their copies (#154).
const LOG_COPIES_WAIT: std::time::Duration = std::time::Duration::from_secs(2);

/// The app is closing (#124): every running job is cancelled as Cancel
/// does and a Python setup under way is stopped, waiting a bounded time
/// for them to end and their runs to be kept; a secret manager's client
/// that a session waits for is ended (#177). (A crash or a kill runs
/// nothing: a script's processes end with the app all the same, see
/// `enodix_core::job`.) The edits sent are written (#494), and the logs of
/// open sessions finished (#154).
fn end_with_the_app(app: &AppHandle) {
    tftp::stop_on_exit(app);
    sftp::stop_on_exit(app);
    ftp::stop_on_exit(app);
    let until = std::time::Instant::now() + job::APP_CLOSE_WAIT;
    let setup = app.state::<Arc<python::PythonSetup>>().cancel_running();
    let left = app
        .state::<RunningJobs>()
        .end_with_the_app(app.state::<secret_managers::ManagerClients>().lookups());
    if left > 0 {
        eprintln!("{left} job(s) had not ended when the app closed");
    }
    // After the jobs that use them.
    jumps::close_on_exit(app);
    if let Some(setup) = setup {
        if !setup.wait(until.saturating_duration_since(std::time::Instant::now())) {
            eprintln!("the Python setup had not stopped when the app closed");
        }
    }
    // A rename moves logs, so before they are finished.
    app.state::<InOrder>().finish_with_the_app();
    // Last: what the devices still said while the rest ended is logged.
    if !finish_with_the_app(LOGS_CLOSE_WAIT) {
        eprintln!("some session logs were not finished when the app closed");
    }
    // What is left goes to the folder at the next start; what the syslog
    // server did not take is gone.
    if !app.state::<Shell>().log_copies.wait(LOG_COPIES_WAIT) {
        eprintln!("some session logs were not copied when the app closed");
    }
}
