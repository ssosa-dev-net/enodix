//! The session logger: writes what sessions show to plain text files.
//!
//! Logs live under a per-user log folder ([`LogFolder`]), never in a
//! workspace, so they cannot end up in a shared repository. The folder is
//! the user's choice ([`choose_root`]; a workspace may only suggest one,
//! which counts after the user's yes), unless this computer's policy says
//! where (#176). A workspace host's logs go to
//! `workspaces/<workspace folder name>-<short id>/<tree path>/<host>/`, a
//! quick connection's to `quick connect/<address or port>/`; each
//! connection of a session writes one file, named by a template
//! ([`LogNameTemplate`]) that is its local start time,
//! `YYYY-MM-DD_HH-MM-SS.log`, unless the user chose another. Whether a host
//! is logged follows its resolved `logging` setting (on by default); where the
//! policy requires logs, every session is.
//!
//! A log begins with a header (who was at this computer, as which user on
//! which device, through which jump hosts, with which version of the app,
//! and when) and ends with a footer (when, and why the connection ended),
//! unless the host's `log_header` setting is off; see [`SessionLog::with_header`].
//!
//! The text is what the terminal shows, line by line: terminal control
//! sequences are dropped, and backspaces, carriage returns and erasing
//! within a line are applied ([`PlainText`]). A line the terminal wrapped at
//! its width is one line of the log (#540). Logs can hold secrets the
//! device shows on screen.
//!
//! What was written is kept as a chain of hashes, a file per day, in
//! [`RECORD_FOLDER`] below the log folder ([`integrity`]), which
//! [`check_logs`] checks the logs against. What is sent to devices outside a
//! session's own log, job runs above all, is in the same chain
//! ([`ActionRecord`]).

use std::collections::VecDeque;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use tokio::sync::oneshot;

mod actions;
mod check;
mod copies;
#[cfg(any(test, fuzzing))]
pub(crate) mod fuzzed;
mod held;
mod integrity;
mod ledger;
mod machine;
mod migrate;
mod place;
mod retention;
mod root;
mod runs;
mod syslog;
mod template;
mod versions;

pub use actions::ActionRecord;
pub use check::{
    check_copy, check_logs, check_logs_and_kept, DeletedLog, KeptHere, LastEntry, LogCheck,
    LogFinding, LogFindingKind, MovedLog, SinceKept,
};
pub use copies::{read_copy_settings, LogCopies, LogCopyStatus, LogCopyTarget};
pub use integrity::{wait_until_recorded, WhyDeleted, RECORD_FOLDER};
pub use migrate::Migrated;
pub use root::{approve_suggestion, choose_root, LogFolderSuggestion, LogRoot, LogRootSource};
pub use runs::{DeletedRun, RunCheck, RunsElsewhere};
pub use syslog::{SyslogAddress, SyslogTransport};
pub use template::{LogNameTemplate, NameValues, DEFAULT_TEMPLATE, FIELDS};
pub use versions::{ConfigCheck, DeletedVersion, VersionsElsewhere};

pub(crate) use actions::{Chain, HandedIn};
pub(crate) use integrity::{
    hex, ActionKind, By, Device, Entry, FileChangeKind, History, JobHostName, JobResult, KeptFile,
};
use integrity::{Event, Identity, Outside};
pub(crate) use machine::system_computers;
#[cfg(windows)]
pub(crate) use machine::system_user;
pub use machine::{start_operator_lookup, wait_for_operator_lookup};
pub(crate) use machine::{this_machine, user_folder};
pub(crate) use place::MovingLogs;
use place::Place;
use root::make_folders_in;
pub(crate) use runs::same as same_name;
use sha2::{Digest, Sha256};
use template::numbered;

use crate::activity::ActivityLog;
use crate::session::{CloseReason, JumpHost, SessionTarget};
use crate::workspace::{forbidden_in_file_names, is_device_name, HostId, LogTimeZone, Workspace};

/// What starts every line the app writes into the middle of a text log (#363):
/// the notes of what it did (`§ --- paste of 12 lines confirmed ---`) and
/// the line saying the log gave up. A line of the device's that starts
/// with it, even behind characters that show nothing (a zero-width space,
/// a direction mark), gets a space in front in the text log (never in the
/// raw log), so a device cannot print a line that passes for the app's. The header and
/// the footer need none: they are the file's first and last lines, where
/// the device's output never is.
pub const APP_MARK: char = '\u{a7}';

/// The folder below the log folder for workspace hosts' logs.
pub(crate) const WORKSPACES: &str = "workspaces";

/// The folder below the log folder for quick connections' logs.
const QUICK_CONNECT: &str = "quick connect";

/// The longest line a log keeps; longer ones go on in the next line. Also
/// bounds how far device output can move the cursor (`ESC [ 999999999 C`).
const MAX_COLUMNS: usize = 4096;

/// The most parameter characters kept of a control sequence; the rest are
/// dropped (real sequences hold a few dozen at most).
const MAX_PARAMETERS: usize = 256;

/// The per-user folder all session logs go to.
#[derive(Debug, Clone)]
pub struct LogFolder {
    root: PathBuf,
    app: Option<String>,
    template: LogNameTemplate,
    /// Where a workspace's `log_keep_days` is looked up before it may
    /// delete logs (#357); none: it never does.
    approvals: Option<crate::approvals::Approvals>,
    /// Where a log that could not be closed is listed (#363).
    activity: Option<ActivityLog>,
    /// Where else logs are copied (#154), if the user says so.
    copies: LogCopies,
    /// Set when `root` is what a workspace suggests.
    suggested: Option<SuggestedRoot>,
}

impl LogFolder {
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self {
            root: root.into(),
            app: None,
            template: LogNameTemplate::default(),
            approvals: None,
            activity: None,
            copies: LogCopies::default(),
            suggested: None,
        }
    }

    /// The same folder, its logs copied where `copies` say (#154), now and
    /// whenever that changes.
    #[must_use]
    pub fn with_copies(mut self, copies: LogCopies) -> Self {
        self.copies = copies;
        self
    }

    /// Copies what was logged here and not copied yet: while the folder for
    /// copies was away, or before there was one.
    pub fn catch_up_copies(&self) {
        self.copies.catch_up(&self.root);
    }

    /// The same folder, its logs that could not be closed (the disk or
    /// share did not finish writing them in time, or closing failed)
    /// listed in `activity`, the day's list (#363).
    #[must_use]
    pub fn with_activity(mut self, activity: ActivityLog) -> Self {
        self.activity = Some(activity);
        self
    }

    /// The same folder, a host's `log_keep_days` deleting its old logs only
    /// once `approvals` hold that value for the workspace (#357). Without
    /// approvals, a workspace's retention deletes nothing.
    #[must_use]
    pub fn with_approvals(mut self, approvals: crate::approvals::Approvals) -> Self {
        self.approvals = Some(approvals);
        self
    }

    /// Whether `days` of `log_keep_days` may delete logs of `workspace`'s
    /// host `id`: 0 deletes nothing; another value only once approved for
    /// that host.
    pub fn log_retention_approved(&self, workspace: &Workspace, id: &HostId, days: u32) -> bool {
        days == 0
            || self.approvals.as_ref().is_some_and(|approvals| {
                approvals.retention_approved(
                    workspace.id(),
                    id.as_str(),
                    crate::approvals::RetentionKind::LogDays,
                    days,
                )
            })
    }

    /// How many of the files in the log folder of `workspace`'s host `id`
    /// that `days` of `log_keep_days` would delete now (#357): what a
    /// retention not yet approved asks to delete.
    pub fn logs_past(&self, workspace: &Workspace, id: &HostId, days: u32) -> usize {
        let Some(folder) = self.host_folder(workspace, id).filter(|_| days > 0) else {
            return 0;
        };
        let open = live_names(&folder);
        let now = chrono::Local::now();
        retention::past((&self.root, &folder), &self.template, days, now, &open).len()
    }

    /// The same folder's settings, logging below `root` instead (the user's
    /// choice of folder, #151).
    #[must_use]
    pub fn with_root(mut self, root: impl Into<PathBuf>) -> Self {
        self.root = root.into();
        self.suggested = None;
        self
    }

    /// The same folder, logging where [`choose_root`] says: the policy's
    /// folder, else the user's `preference`, else what `workspace` suggests
    /// once approved, else here (this folder is then the app's own). A
    /// suggestion's approval is looked up again when each connection's log
    /// starts: once taken back (#211), the log goes below this folder
    /// instead.
    #[must_use]
    pub fn with_chosen_root(
        self,
        preference: &str,
        workspace: Option<&Workspace>,
        approvals: &crate::approvals::Approvals,
    ) -> Self {
        let own = self.root.clone();
        let chosen = choose_root(&own, preference, workspace, approvals);
        let suggested = workspace
            .filter(|_| chosen.source == LogRootSource::Workspace)
            .and_then(|workspace| {
                Some(SuggestedRoot {
                    key: crate::approvals::LogFolderKey {
                        workspace: workspace.id()?.to_owned(),
                        path: chosen.suggestion.as_ref()?.path.clone(),
                    },
                    approvals: approvals.clone(),
                    root: chosen.folder.clone(),
                    own,
                    left: Arc::new(AtomicBool::new(false)),
                })
            });
        let mut folder = self.with_root(chosen.folder);
        folder.suggested = suggested;
        folder
    }

    /// The same folder, naming each log file by `template` (#151).
    #[must_use]
    pub fn with_name_template(mut self, template: LogNameTemplate) -> Self {
        self.template = template;
        self
    }

    /// Whether the files this folder writes are named with a `{ticket}`:
    /// a session asks for one when it opens.
    pub fn uses_ticket(&self) -> bool {
        self.template.uses_ticket()
    }

    /// The same folder, its logs saying in their header that they were
    /// written by `name` at `version`. The core does not know the app's
    /// name (the shell has it once, as `productName`), so the shell passes
    /// it in; without it the header gives the core's own version.
    #[must_use]
    pub fn with_app(mut self, name: &str, version: &str) -> Self {
        self.app = Some(format!("{} {}", one_line(name), one_line(version)));
        self
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    /// The folder the logs of the workspace host `id` go to:
    /// `workspaces/<workspace folder name>/<tree path>/<host file name>`.
    /// `None` if the workspace has no such host.
    pub fn host_folder(&self, workspace: &Workspace, id: &HostId) -> Option<PathBuf> {
        workspace.host(id)?;
        Some(self.folder_of(workspace, id))
    }

    /// The folder the logs of the host `id` of `workspace` go to, whether
    /// or not the workspace has it (any more).
    pub(crate) fn folder_of(&self, workspace: &Workspace, id: &HostId) -> PathBuf {
        let mut folder = self.workspace_folder(workspace);
        let (parents, file) = id.split();
        for part in parents.split('/').filter(|part| !part.is_empty()) {
            folder.push(portable(part));
        }
        let host = Path::new(file)
            .file_stem()
            .map_or_else(|| file.into(), |stem| stem.to_string_lossy());
        folder.push(portable(&host));
        folder
    }

    /// The folder of everything the workspace logs: its folder's name and a
    /// short form of its id (#151), so two workspaces whose folders share a
    /// name stay apart. A workspace with no id yet has the name only.
    pub fn workspace_folder(&self, workspace: &Workspace) -> PathBuf {
        let name = workspace_name(workspace);
        let name = match workspace.id() {
            Some(id) => format!("{name}-{}", short_id(id)),
            None => name,
        };
        self.root.join(WORKSPACES).join(name)
    }

    /// Creates the host's log folder if it is not there yet (to show it
    /// before any session wrote to it) and returns it.
    pub fn create_host_folder(&self, workspace: &Workspace, id: &HostId) -> io::Result<PathBuf> {
        let folder = self.host_folder(workspace, id).ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::NotFound,
                format!("{id} is not in the workspace"),
            )
        })?;
        make_folders_in(&self.root, &folder)?;
        Ok(folder)
    }

    /// Where sessions to the workspace host `id` are logged; `None` if its
    /// resolved `logging` setting is off, unless the policy requires logs
    /// (#176), or if there is no such host.
    pub fn host_log(&self, workspace: &Workspace, id: &HostId) -> Option<SessionLog> {
        let resolved = workspace.resolve_host(id)?;
        let required = crate::policy::in_force().session_logs().are_required();
        if !resolved.settings.logging.value && !required {
            return None;
        }
        Some(
            self.log(self.host_folder(workspace, id)?)
                .with_host(&resolved.host.name, id.as_str())
                .with_template(&self.template, &resolved.host.name)
                .with_timestamps(resolved.settings.log_timestamps.value)
                .with_time_zone(resolved.settings.log_time_zone.value)
                .with_header(resolved.settings.log_header.value)
                .with_daily_rotation(resolved.settings.log_rotate_daily.value)
                .with_max_size(match resolved.settings.log_max_size.value {
                    0 => None,
                    mib => Some(u64::from(mib) << 20),
                })
                // Only a retention approved on this computer deletes (#357),
                // looked up again before each clean-up (#211).
                .deleting_while_approved(self.approvals.as_ref(), workspace, id)
                .with_keep_days(
                    Some(resolved.settings.log_keep_days.value)
                        .filter(|days| self.log_retention_approved(workspace, id, *days)),
                )
                .with_raw(resolved.settings.log_raw.value)
                .with_actions(resolved.settings.log_actions.value),
        )
    }

    /// Where a session to something outside any workspace (a quick
    /// connection) is logged: `quick connect/<name>`, `name` being the
    /// address or serial port, made a portable folder name.
    pub fn quick_log(&self, name: &str) -> SessionLog {
        self.log(self.root.join(QUICK_CONNECT).join(portable(name)))
            .with_template(&self.template, name)
    }

    fn log(&self, folder: PathBuf) -> SessionLog {
        let mut log = SessionLog::new(folder);
        log.app.clone_from(&self.app);
        log.activity.clone_from(&self.activity);
        log.copies = self.copies.clone();
        log.suggested.clone_from(&self.suggested);
        log.root.clone_from(&self.root);
        log.unshare_suggested();
        log
    }

    /// Refuses `folder`, below this one, if a link leads to it.
    pub(crate) fn check_links(&self, folder: &Path) -> io::Result<()> {
        held::check_links(&self.root, folder)
    }

    /// `folder`, below this one, spelled as the disk has it (#154).
    pub(crate) fn on_disk(&self, folder: &Path) -> PathBuf {
        integrity::on_disk(&self.root, folder)
    }

    /// Records that logs moved (#154) from the folder `from` to `to`: each a
    /// file, or the folder with all it holds. `was` is what `from` was on the
    /// disk ([`Self::on_disk`]) before that.
    pub(crate) fn record_moves(&self, from: &Path, was: &Path, to: &Path, moves: &[MovedFile]) {
        if moves.is_empty() {
            return;
        }
        let events = moved_events(&self.root, (from, was), to, moves);
        integrity::record(&self.root, events, self.outside());
    }

    /// Who hears of what is recorded for this folder.
    fn outside(&self) -> Outside {
        Outside {
            activity: self.activity.clone(),
            copies: self.copies.clone(),
            app: app_name(self.app.as_deref()).to_owned(),
        }
    }
}

/// A log, or a folder with logs, that was moved.
pub(crate) struct MovedFile {
    pub(crate) from: PathBuf,
    pub(crate) to: PathBuf,
    pub(crate) at: chrono::DateTime<chrono::Local>,
}

impl MovedFile {
    /// Moves `from` to `to`.
    pub(crate) fn rename(from: PathBuf, to: PathBuf) -> io::Result<Self> {
        let at = chrono::Local::now();
        fs::rename(&from, &to)?;
        Ok(Self { from, to, at })
    }

    /// Moves `from` to `to`, unless something is there.
    pub(crate) fn rename_new(from: PathBuf, to: PathBuf) -> io::Result<Self> {
        let at = chrono::Local::now();
        crate::workspace::rename_open_new(&from, &to)?;
        Ok(Self { from, to, at })
    }
}

/// What the record of the log folder `root` holds of `moves` from the folder
/// `from` (as it was typed, and as the disk had it) to `to`.
fn moved_events(
    root: &Path,
    (from, was): (&Path, &Path),
    to: &Path,
    moves: &[MovedFile],
) -> Vec<(chrono::DateTime<chrono::Local>, Event)> {
    let now = integrity::on_disk(root, to);
    let name = |path: &Path, typed: &Path, spelled: &Path| {
        let below = path.strip_prefix(typed).ok()?;
        integrity::record_name(root, &spelled.join(below))
    };
    moves
        .iter()
        .filter_map(|moved| {
            let (from, file) = (name(&moved.from, from, was)?, name(&moved.to, to, &now)?);
            (from != file).then_some((moved.at, Event::Entry(Entry::Moved { from, file })))
        })
        .collect()
}

/// The name in what [`LogFolder::with_app`] keeps; empty if the app gave
/// none.
fn app_name(app: Option<&str>) -> &str {
    app.and_then(|app| app.rsplit_once(' '))
        .map_or("", |(name, _)| name)
}

/// A log folder a workspace suggests, used because the user approved it
/// (#151): what is looked up again when a connection's log starts (#211).
#[derive(Debug, Clone)]
struct SuggestedRoot {
    key: crate::approvals::LogFolderKey,
    approvals: crate::approvals::Approvals,
    /// The suggested folder.
    root: PathBuf,
    /// The app's own, used once the approval is taken back.
    own: PathBuf,
    /// The log went back to the app's own folder already.
    left: Arc<AtomicBool>,
}

/// The approval a log's keep-for-days deletes under (#357).
#[derive(Debug, Clone)]
struct RetentionApproval {
    approvals: crate::approvals::Approvals,
    workspace: String,
    host: String,
}

/// Where one session is logged: a folder that gets a file per connection.
/// Nothing is written until the session connects.
///
/// Clones share the folder: when the host's logs move
/// ([`crate::history::carry`]), its open sessions log to the new folder
/// from then on, reconnections included.
#[derive(Debug, Clone)]
pub struct SessionLog {
    place: Arc<Place>,
    /// The log folder `place` is below, whose record names the files
    /// (#154); see [`Self::root`].
    root: PathBuf,
    /// Write the time before each line.
    timestamps: bool,
    /// What each log file is written through, if not the file itself.
    sink: Option<Sink>,
    /// What is called before each file is created (tests).
    creating: Option<Creating>,
    /// The most output waiting to be written, in bytes.
    queue_limit: usize,
    /// It gives up when the disk has less than this free.
    disk_reserve: u64,
    /// The zone of the time before each line.
    zone: LogTimeZone,
    /// Whether the file starts with a header and ends with a footer.
    header: bool,
    /// The workspace host's name and id, for the header.
    host: Option<(String, String)>,
    /// What the header says wrote the log, if the app named itself.
    app: Option<String>,
    /// How the files are named, and the host's name for `{host}`.
    template: LogNameTemplate,
    label: String,
    /// What the user answered when asked for the `{ticket}`, if asked.
    ticket: Option<String>,
    /// The operating system user and computer name the header gives
    /// instead of this computer's own (tests).
    machine: Option<(String, String)>,
    /// Start a new file when the day changes (#152).
    rotate_daily: bool,
    /// Start a new file once this many bytes are written to one (#152).
    max_size: Option<u64>,
    /// Delete this log folder's files that many days after their last
    /// write, when a log starts (#152). `None`: never.
    keep_days: Option<u32>,
    /// What `keep_days` still needs when it is about to delete; `None`:
    /// nothing.
    retention: Option<RetentionApproval>,
    /// Set when `place` is below a folder a workspace suggests.
    suggested: Option<SuggestedRoot>,
    /// Write what the device sent, byte for byte, to a file beside the log.
    raw: bool,
    /// What tells the time, if not the computer's clock (tests).
    clock: Option<Clock>,
    /// Whether the log takes the notes the app writes of what it did in
    /// the session: a snippet's steps, a confirmed paste (#153).
    actions: bool,
    /// Where the log is listed if it cannot be closed (#363).
    activity: Option<ActivityLog>,
    /// Where else the log is copied (#154).
    copies: LogCopies,
}

/// Where notes for a connection's log are handed in (#153): the logger
/// puts itself here once it is started, and takes itself out when the
/// connection ends. Shared between the session and its manager's handle.
#[derive(Default)]
pub(crate) struct LogNotes {
    /// The logger's queue, and whether the log stamps its lines.
    shared: Mutex<Option<(Arc<Shared>, bool)>>,
}

impl std::fmt::Debug for LogNotes {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("LogNotes")
    }
}

impl LogNotes {
    fn set(&self, shared: Option<(Arc<Shared>, bool)>) {
        *self.shared.lock().unwrap_or_else(PoisonError::into_inner) = shared;
    }

    /// Writes `text` as a line of its own into the log, after the line the
    /// device left unfinished, never taken for output, behind
    /// [`APP_MARK`] (#363). `false`: the
    /// connection has no log that takes notes (not logged, the setting off,
    /// the log not started, or it gave up).
    pub(crate) fn note(&self, text: &str) -> bool {
        let shared = self
            .shared
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        let Some((shared, stamped)) = shared else {
            return false;
        };
        let text = format!("{APP_MARK} {}\n", one_line(text));
        let mut queue = shared.lock();
        if queue.abandoned || queue.closed {
            return false;
        }
        queue.push_own(Kind::Note, text, chrono::Local::now(), stamped);
        drop(queue);
        shared.ready.notify_one();
        true
    }
}

/// Where a log gets the time from: a function, so a test can move it.
#[derive(Clone)]
struct Clock(Arc<dyn Fn() -> chrono::DateTime<chrono::Local> + Send + Sync>);

impl std::fmt::Debug for Clock {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Clock")
    }
}

/// The size at which a log starts a new file when nothing sets it, in
/// MiB.
pub const DEFAULT_LOG_MAX_SIZE_MIB: u32 = 100;

/// How a log file is written: a function from the file to what the logger
/// writes to (see [`SessionLog::with_sink`]).
#[derive(Clone)]
struct Sink(Arc<dyn Fn(File) -> Box<dyn Write + Send> + Send + Sync>);

impl std::fmt::Debug for Sink {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Sink")
    }
}

/// What is called before a log's file is created (see
/// [`SessionLog::with_creating`]).
#[derive(Clone)]
struct Creating(Arc<dyn Fn(&Path) + Send + Sync>);

impl std::fmt::Debug for Creating {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Creating")
    }
}

/// What a log leaves free on its disk ([`SessionLog::with_disk_reserve`]).
const DISK_RESERVE: u64 = 64 << 20;

/// How much a log writes before it looks at the disk's free space again.
const LOOK_EVERY: u64 = 1 << 20;

/// How much of one session's output may wait to be written before its log
/// gives up (a disk or share that cannot keep up must not hold the session
/// back, #155).
const QUEUE_LIMIT: usize = 16 << 20;

/// How much output all session logs together may hold waiting to be
/// written: many sessions logging to one stalled share must not fill the
/// memory. A log that would go beyond it gives up as when its own queue
/// is full.
const TOTAL_LIMIT: usize = 256 << 20;

/// The output waiting to be written in all session logs, in bytes.
static TOTAL_QUEUED: AtomicUsize = AtomicUsize::new(0);

/// How long a closing session waits for its log to be written. A disk or
/// share whose writes never return must not keep the session from
/// closing: the log is then given up and left to its thread.
const FINISH_LIMIT: Duration = Duration::from_secs(3);

impl SessionLog {
    fn new(folder: PathBuf) -> Self {
        Self {
            root: folder.clone(),
            place: Place::new(folder),
            timestamps: false,
            sink: None,
            creating: None,
            queue_limit: QUEUE_LIMIT,
            disk_reserve: DISK_RESERVE,
            zone: LogTimeZone::default(),
            header: true,
            host: None,
            app: None,
            template: LogNameTemplate::default(),
            label: String::new(),
            ticket: None,
            machine: None,
            rotate_daily: true,
            max_size: Some(u64::from(DEFAULT_LOG_MAX_SIZE_MIB) << 20),
            keep_days: None,
            retention: None,
            suggested: None,
            raw: false,
            clock: None,
            actions: true,
            activity: None,
            copies: LogCopies::default(),
        }
    }

    /// The time now: the computer's, unless a test set the clock.
    fn now(&self) -> chrono::DateTime<chrono::Local> {
        self.clock
            .as_ref()
            .map_or_else(chrono::Local::now, |clock| (clock.0)())
    }

    /// The same log, starting a new file when the day changes (in the zone
    /// the log writes its times in) or not. On by default (#152).
    #[must_use]
    pub fn with_daily_rotation(mut self, daily: bool) -> Self {
        self.rotate_daily = daily;
        self
    }

    /// The same log, starting a new file once `bytes` are written to one;
    /// `None`: never by size. A file is never cut inside a line of the
    /// text log. The default is 100 MiB (#152).
    #[must_use]
    pub fn with_max_size(mut self, bytes: Option<u64>) -> Self {
        self.max_size = bytes.map(|bytes| bytes.max(1));
        self
    }

    /// The same log, deleting the files of its folder that its names can
    /// have produced and that were last written more than `days` days ago,
    /// each time a log starts; `None` (the default): never (#152).
    #[must_use]
    pub fn with_keep_days(mut self, days: Option<u32>) -> Self {
        self.keep_days = days.filter(|days| *days > 0);
        self
    }

    /// The same log, deleting by [`Self::with_keep_days`] only while
    /// `approvals` hold that for `workspace`'s host `id`: an open tab keeps
    /// its log for its later connections, and the approval may be taken
    /// back meanwhile (#211).
    #[must_use]
    fn deleting_while_approved(
        mut self,
        approvals: Option<&crate::approvals::Approvals>,
        workspace: &Workspace,
        id: &HostId,
    ) -> Self {
        self.retention =
            approvals
                .zip(workspace.id())
                .map(|(approvals, workspace)| RetentionApproval {
                    approvals: approvals.clone(),
                    workspace: workspace.to_owned(),
                    host: id.as_str().to_owned(),
                });
        self
    }

    /// The days the files are kept when they are about to be deleted:
    /// `None` once the approval that takes is gone.
    fn days_to_delete_by(&self) -> Option<u32> {
        self.keep_days.filter(|days| {
            self.retention.as_ref().is_none_or(|kept| {
                kept.approvals.retention_approved(
                    Some(&kept.workspace),
                    &kept.host,
                    crate::approvals::RetentionKind::LogDays,
                    *days,
                )
            })
        })
    }

    /// Makes the folder this log's own if a workspace suggested it: a
    /// connection that goes back to the app's own folder
    /// ([`Self::settle_folder`]) must not take along the open log of the
    /// session it was duplicated from.
    pub(crate) fn unshare_suggested(&mut self) {
        if let Some(suggested) = &mut self.suggested {
            let left = suggested.left.load(Ordering::Acquire);
            suggested.left = Arc::new(AtomicBool::new(left));
            self.place = Place::new(self.folder());
        }
    }

    /// Goes to the policy's log folder, if it names one and this log is not
    /// there (#176): it may be of before the policy.
    pub(crate) fn follow_policy(&mut self) {
        let Some(root) = crate::policy::in_force().log_root() else {
            return;
        };
        if root == self.root() {
            return;
        }
        let folder = self.folder();
        let below = folder.strip_prefix(self.root()).unwrap_or(Path::new(""));
        self.place = Place::new(root.join(below));
        self.root = root;
        self.suggested = None;
    }

    /// Whether a log can be written here as things are now: the record beside
    /// the logs can be opened to be written to. Waits for the disk.
    pub(crate) fn try_out(&self) -> Result<(), LogFailure> {
        self.settle_folder();
        let root = self.root();
        integrity::try_out(root).map_err(|error| LogFailure::new(root, &error))
    }

    /// Goes back to the app's own folder if the suggested one is no longer
    /// approved (#211).
    fn settle_folder(&self) {
        let Some(suggested) = &self.suggested else {
            return;
        };
        if suggested.left.load(Ordering::Acquire)
            || suggested.approvals.log_folder_approved(&suggested.key)
        {
            return;
        }
        self.place.change(|folder| {
            let below = folder.strip_prefix(&suggested.root).ok()?;
            Some(suggested.own.join(below))
        });
        suggested.left.store(true, Ordering::Release);
    }

    /// The log folder this log is below: the app's own again once a
    /// suggested one is no longer approved.
    fn root(&self) -> &Path {
        match &self.suggested {
            Some(suggested) if suggested.left.load(Ordering::Acquire) => &suggested.own,
            _ => &self.root,
        }
    }

    /// Hands `events`, each with when it happened, to the record of the log
    /// folder `root` (#154); never waits for the disk.
    fn record(&self, root: &Path, events: Vec<(chrono::DateTime<chrono::Local>, Event)>) {
        let to = Outside {
            activity: self.activity.clone(),
            copies: self.copies.clone(),
            app: app_name(self.app.as_deref()).to_owned(),
        };
        integrity::record(root, events, to);
    }

    /// Records that files of this log were moved from the folder `from`, which
    /// is still there, to `to`.
    fn record_moved(&self, from: &Path, to: &Path, moves: &[MovedFile]) {
        let was = integrity::on_disk(self.root(), from);
        let events = moved_events(self.root(), (from, &was), to, moves);
        self.record(self.root(), events);
    }

    /// The file `name` of this log, as the record names it.
    fn record_name(&self, name: &str) -> Option<String> {
        integrity::record_name(self.root(), &self.folder().join(name))
    }

    /// The same log, also writing what the device sent, byte for byte, to
    /// a `.raw` file with the same name (#152). Off by default.
    #[must_use]
    pub fn with_raw(mut self, raw: bool) -> Self {
        self.raw = raw;
        self
    }

    /// The same log, telling the time by `clock` instead of the
    /// computer's: file names, the day change, the times in the log and
    /// the age of the files to delete (for tests: nothing has to wait for
    /// midnight).
    #[must_use]
    pub fn with_clock(
        mut self,
        clock: impl Fn() -> chrono::DateTime<chrono::Local> + Send + Sync + 'static,
    ) -> Self {
        self.clock = Some(Clock(Arc::new(clock)));
        self
    }

    /// Whether a new file starts when the day changes.
    pub fn rotates_daily(&self) -> bool {
        self.rotate_daily
    }

    /// The size, in bytes, at which a new file starts; `None`: never.
    pub fn max_size(&self) -> Option<u64> {
        self.max_size
    }

    /// The days the files are kept; `None`: for ever.
    pub fn keep_days(&self) -> Option<u32> {
        self.keep_days
    }

    /// Whether the bytes as received are written beside the text.
    pub fn writes_raw(&self) -> bool {
        self.raw
    }

    #[must_use]
    fn with_template(mut self, template: &LogNameTemplate, label: &str) -> Self {
        self.template = template.clone();
        self.label = label.to_owned();
        self
    }

    /// The same log, its file names holding `ticket` for `{ticket}` (what
    /// the user typed when the session opened; made a safe name part when
    /// used). `None`: no ticket was given, as for a session nobody opened
    /// by hand; the field is then empty.
    #[must_use]
    pub fn with_ticket(mut self, ticket: Option<&str>) -> Self {
        self.ticket = ticket.map(|ticket| one_line(ticket.trim()));
        self
    }

    /// The ticket given, if any.
    pub fn ticket(&self) -> Option<&str> {
        self.ticket.as_deref()
    }

    /// Whether this log's file name has a `{ticket}`, to be asked for
    /// before the session opens.
    pub fn uses_ticket(&self) -> bool {
        self.template.uses_ticket()
    }

    #[must_use]
    fn with_host(mut self, name: &str, id: &str) -> Self {
        self.host = Some((one_line(name), one_line(id)));
        self
    }

    /// The same log, with or without its header and footer (#150). On by
    /// default.
    #[must_use]
    pub fn with_header(mut self, header: bool) -> Self {
        self.header = header;
        self
    }

    /// The same log, with or without the notes of what the app did in the
    /// session ("§ --- paste of 12 lines confirmed ---", #153, #363). On by
    /// default.
    #[must_use]
    pub fn with_actions(mut self, actions: bool) -> Self {
        self.actions = actions;
        self
    }

    /// The same log, writing the time before each line (see
    /// [`SessionLog::with_timestamps`]) in `zone`. Local time as it always
    /// was by default.
    #[must_use]
    pub fn with_time_zone(mut self, zone: LogTimeZone) -> Self {
        self.zone = zone;
        self
    }

    /// The same log, its header naming `user` and `computer` as the
    /// operating system user and the computer, for tests: otherwise they
    /// are looked up.
    #[must_use]
    pub fn with_machine(mut self, user: &str, computer: &str) -> Self {
        self.machine = Some((one_line(user), one_line(computer)));
        self
    }

    /// The same log, writing through `sink` instead of straight to each
    /// file: it gets the open file and returns what is written to. For
    /// tests of a slow or failing disk; both this and the writes are on the
    /// log's own thread.
    #[must_use]
    pub fn with_sink(
        mut self,
        sink: impl Fn(File) -> Box<dyn Write + Send> + Send + Sync + 'static,
    ) -> Self {
        self.sink = Some(Sink(Arc::new(sink)));
        self
    }

    /// The same log, calling `creating` with the folder each time a file is
    /// about to be created there. For tests of a disk that is slow to create
    /// it: on the log's own thread, as [`Self::with_sink`].
    #[must_use]
    pub fn with_creating(mut self, creating: impl Fn(&Path) + Send + Sync + 'static) -> Self {
        self.creating = Some(Creating(Arc::new(creating)));
        self
    }

    /// The same log, giving up ("Not logging") once more than `bytes` of
    /// output wait to be written. The default is 16 MiB (and all logs
    /// together hold at most 256 MiB).
    #[must_use]
    pub fn with_queue_limit(mut self, bytes: usize) -> Self {
        self.queue_limit = bytes;
        self
    }

    /// The same log, giving up ("Not logging") when less than `bytes` are
    /// free on its disk: what a device sends must not fill it. The default is
    /// 256 MiB, looked at after each MiB written.
    #[must_use]
    pub fn with_disk_reserve(mut self, bytes: u64) -> Self {
        self.disk_reserve = bytes;
        self
    }

    /// The same log, writing the local time (`YYYY-MM-DD HH:MM:SS`, in
    /// brackets) before each line, for change records and timelines.
    #[must_use]
    pub fn with_timestamps(mut self, timestamps: bool) -> Self {
        self.timestamps = timestamps;
        self
    }

    pub fn folder(&self) -> PathBuf {
        self.place.folder()
    }
}

impl PartialEq for SessionLog {
    fn eq(&self, other: &Self) -> bool {
        self.folder() == other.folder()
    }
}

impl Eq for SessionLog {}

/// A session log could not be written; the session goes on, unlogged from
/// then on.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("the session log {} could not be written ({reason}); the rest of this session is not logged", .path.display())]
pub struct LogFailure {
    /// The log file, also one that could not be created; its folder when that
    /// could not be made, or while the file has no name yet.
    pub path: PathBuf,
    pub reason: String,
}

impl LogFailure {
    fn new(path: &Path, error: &io::Error) -> Self {
        Self {
            path: path.to_path_buf(),
            reason: error.to_string(),
        }
    }
}

/// Tells the session's owner that the log is there, and that logging stopped,
/// each once.
pub(crate) struct LogReporter {
    report: Box<dyn Fn(Result<(), LogFailure>) + Send + Sync>,
    reported: AtomicBool,
}

impl LogReporter {
    /// `report` is told `Ok` once the log's first file was made and its header
    /// written, and why logging stopped, if it does.
    pub(crate) fn new(
        report: impl Fn(Result<(), LogFailure>) + Send + Sync + 'static,
    ) -> Arc<Self> {
        Arc::new(Self {
            report: Box::new(report),
            reported: AtomicBool::new(false),
        })
    }

    fn begun(&self) {
        (self.report)(Ok(()));
    }

    fn report(&self, failure: LogFailure) {
        if !self.reported.swap(true, Ordering::AcqRel) {
            (self.report)(Err(failure));
        }
    }
}

/// What the logger's thread is given: output, and the time it was read
/// (when lines are stamped, and when a new file is due).
struct Message {
    bytes: Vec<u8>,
    /// What the device sent, when `bytes` is not it (the session's
    /// encoding turned it into UTF-8): for the raw log. `None`: the same.
    received: Option<Vec<u8>>,
    at: chrono::DateTime<chrono::Local>,
    /// Whether each line is stamped with `at`.
    stamped: bool,
    kind: Kind,
}

/// What a [`Message`] is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    /// What the session showed.
    Output,
    /// A line of the log's own (what the app did), written as it is after
    /// the unfinished line of output, which goes on after it.
    Note,
    /// The log's last lines, written as they are after all the output.
    Footer,
    /// The terminal's new width, for the output after it (#540); no bytes.
    Columns(u32),
}

impl Message {
    /// What the message holds in memory, counted against the queue limits.
    fn cost(&self) -> usize {
        self.bytes.len() + self.received.as_ref().map_or(0, Vec::len)
    }
}

/// The files of every log being written, in the whole process: a log's
/// clean-up must never delete the file another live session (to the same
/// host, say) is writing, however old it looks. The folder is the log's
/// own shared one, so a moved host's files are followed. As the app quits,
/// the ones it finishes ([`finish_with_the_app`]).
static LIVE: Mutex<Vec<LiveLog>> = Mutex::new(Vec::new());

/// A live log, and its writer's state (gone with the log).
type LiveLog = (SessionLog, std::sync::Weak<Shared>);

fn register(log: &SessionLog, shared: &Arc<Shared>) {
    let mut live = LIVE.lock().unwrap_or_else(PoisonError::into_inner);
    live.retain(|(_, shared)| shared.strong_count() > 0);
    live.push((log.clone(), Arc::downgrade(shared)));
}

/// Finishes the logs of the sessions still open as the app quits (their
/// footer, what waits to be written, and their entry in the record, #154):
/// nothing else would, the process ends with its threads. Waits at most
/// `limit` for all of them together; whether all were finished and
/// recorded. What sessions show after this is not logged. A log that its
/// session waited for as it closed, in vain, is not waited for again (#618).
pub fn finish_with_the_app(limit: Duration) -> bool {
    let deadline = Instant::now() + limit;
    let live: Vec<_> = LIVE
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .iter()
        .filter_map(|(log, shared)| Some((log.clone(), shared.upgrade()?)))
        .collect();
    // All told first, so that they finish side by side.
    for (log, shared) in &live {
        let mut queue = shared.lock();
        if log.header && !queue.closed && !queue.abandoned {
            let reason = reason_text(&CloseReason::ClosedLocally);
            let footer = footer(log.now(), log.zone, &reason);
            queue.push_own(Kind::Footer, footer, log.now(), false);
        }
        drop(queue);
        shared.close();
    }
    let finished = live.iter().fold(true, |all, (_, shared)| {
        let mut queue = shared.lock();
        while !queue.finished && !queue.left {
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return false;
            }
            queue = shared
                .ready
                .wait_timeout(queue, left)
                .unwrap_or_else(PoisonError::into_inner)
                .0;
        }
        all && queue.finished
    });
    integrity::wait_until_all_recorded(deadline) && finished
}

/// Makes `logs`, and every live log, that log to the folder `from` log to
/// `to` from now on: a live one's session may be gone while its thread still
/// waits for the disk. Whoever calls this moves the files before it drops
/// what it gets.
pub(crate) fn move_logs<'a>(
    logs: impl IntoIterator<Item = &'a SessionLog>,
    from: &Path,
    to: &Path,
) -> MovingLogs {
    let live = LIVE.lock().unwrap_or_else(PoisonError::into_inner);
    let live = live
        .iter()
        .filter(|(_, shared)| shared.strong_count() > 0)
        .map(|(log, _)| log);
    MovingLogs::begin(logs, from, to).and(MovingLogs::begin(live, from, to))
}

/// The names, in `folder`, of the files live logs are writing.
fn live_names(folder: &Path) -> Vec<String> {
    let live = LIVE.lock().unwrap_or_else(PoisonError::into_inner);
    let mut names = Vec::new();
    for (log, shared) in live.iter() {
        let here = log.folder() == folder;
        if let (true, Some(shared)) = (here, shared.upgrade()) {
            if let Some(name) = shared.name() {
                names.push(raw_name(&name));
                names.push(name);
            }
        }
    }
    names
}

/// The output waiting for the logger's thread, shared with the session.
struct Queue {
    messages: VecDeque<Message>,
    /// Their bytes, counted in [`TOTAL_QUEUED`] too.
    bytes: usize,
    /// No more output comes: what is queued is written, then the file is
    /// closed.
    closed: bool,
    /// The log was given up: what was queued is dropped (its memory freed
    /// at once) and nothing more is written; the thread closes the file
    /// once the write it is in returns, if ever.
    abandoned: bool,
    /// The thread is done with the file: closed, or given up on.
    finished: bool,
    /// The session waited [`FINISH_LIMIT`] for the thread as it closed, and
    /// went on without it: nobody waits for it again.
    left: bool,
}

impl Queue {
    /// Queues text of the log's own, not counted against the limits (a few
    /// lines); `stamped`: with the time before it, as output is.
    fn push_own(
        &mut self,
        kind: Kind,
        text: String,
        at: chrono::DateTime<chrono::Local>,
        stamped: bool,
    ) {
        self.bytes += text.len();
        TOTAL_QUEUED.fetch_add(text.len(), Ordering::AcqRel);
        self.messages.push_back(Message {
            bytes: text.into_bytes(),
            received: None,
            at,
            stamped,
            kind,
        });
    }
}

struct Shared {
    queue: Mutex<Queue>,
    ready: Condvar,
    /// The name of the text file being written (it changes when a new file
    /// starts); `None` until the first one is created.
    name: Mutex<Option<String>>,
    /// Why and when the log gave up, and what it dropped (#363).
    gave_up: Mutex<Option<GaveUp>>,
    /// The log was listed as not closed in the day's activity (once).
    listed: AtomicBool,
}

/// A log that gave up: the line the file gets about it (#363).
#[derive(Debug, Clone)]
struct GaveUp {
    at: chrono::DateTime<chrono::Local>,
    reason: String,
    /// The output waiting to be written then, in bytes, that was dropped.
    dropped: usize,
}

impl GaveUp {
    fn line(&self, zone: LogTimeZone) -> String {
        let dropped = match self.dropped {
            0 => "nothing after this is in this log".to_owned(),
            1 => "1 byte of output waiting to be written was dropped, and nothing after it is in this log".to_owned(),
            n => format!("{n} bytes of output waiting to be written were dropped, and nothing after them is in this log"),
        };
        format!(
            "{APP_MARK} --- the log gave up at {}: {}; {dropped} ---\n",
            moment(self.at, zone),
            one_line(&self.reason),
        )
    }
}

impl Shared {
    fn lock(&self) -> MutexGuard<'_, Queue> {
        self.queue.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn name(&self) -> Option<String> {
        self.name
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    fn set_name(&self, name: &str) {
        *self.name.lock().unwrap_or_else(PoisonError::into_inner) = Some(name.to_owned());
    }

    fn close(&self) {
        self.lock().closed = true;
        self.ready.notify_all();
    }

    /// The thread is done with the file, or never had one.
    fn finished(&self) {
        self.lock().finished = true;
        self.ready.notify_all();
    }

    /// Gives the log up at `at` for `reason` (the first reason given
    /// stays): what is queued is dropped and counted, with `also` bytes of
    /// output dropped besides (the output that did not fit, or whose write
    /// failed).
    fn abandon(&self, at: chrono::DateTime<chrono::Local>, reason: &str, also: usize) {
        let dropped = {
            let mut queue = self.lock();
            if !queue.abandoned {
                let output = queue
                    .messages
                    .iter()
                    .filter(|message| message.kind == Kind::Output)
                    .map(|message| message.bytes.len())
                    .sum::<usize>()
                    + also;
                *self.gave_up.lock().unwrap_or_else(PoisonError::into_inner) = Some(GaveUp {
                    at,
                    reason: reason.to_owned(),
                    dropped: output,
                });
            }
            queue.abandoned = true;
            TOTAL_QUEUED.fetch_sub(queue.bytes, Ordering::AcqRel);
            queue.bytes = 0;
            std::mem::take(&mut queue.messages)
        };
        drop(dropped);
        self.ready.notify_all();
    }

    /// The next output to write, waiting for it; `None` once closed and
    /// written, or given up.
    fn next(&self) -> Option<Message> {
        let mut queue = self.lock();
        loop {
            if queue.abandoned {
                return None;
            }
            if let Some(message) = queue.messages.pop_front() {
                queue.bytes -= message.cost();
                TOTAL_QUEUED.fetch_sub(message.cost(), Ordering::AcqRel);
                return Some(message);
            }
            if queue.closed {
                return None;
            }
            queue = self
                .ready
                .wait(queue)
                .unwrap_or_else(PoisonError::into_inner);
        }
    }
}

/// Writes one connection's output to its log files, on a thread of its own,
/// which creates them too (#492): a slow disk or share never holds back the
/// reading of the device (#155), nor the other sessions.
/// Output waits in a queue of at most [`SessionLog::with_queue_limit`]
/// bytes (and [`TOTAL_LIMIT`] for all logs); a queue that stays full ends
/// the logging, reported like any other failure, and what it held is
/// dropped. The file may be moved while it is open (with the host's
/// logs): writing goes on into it there.
pub(crate) struct Logger {
    shared: Arc<Shared>,
    /// The log gave up or failed: nothing more is queued.
    stopped: bool,
    limit: usize,
    timestamps: bool,
    reporter: Arc<LogReporter>,
    /// Resolves once the thread has closed the file.
    done: Option<oneshot::Receiver<()>>,
    /// The session's log.
    log: SessionLog,
}

/// One open file of a log, and how much was written to it.
struct Output {
    file: File,
    sink: Box<dyn Write + Send>,
    written: u64,
    /// The last write ended a line (or nothing was written): false after
    /// a write that failed, which may have stopped partway.
    at_line_start: bool,
    /// The SHA-256 of what was written (#154): the log's own hash, not of
    /// what is in the file by the time it is closed. `None` once a write
    /// failed: what is in the file is then not known.
    hash: Option<Sha256>,
    /// How the record knows it.
    known: Option<Known>,
}

/// How a record knows an open file.
struct Known {
    /// The log folder of the record.
    root: PathBuf,
    /// The file as it was started.
    file: String,
    id: String,
    /// Which file of the disk it is.
    identity: Option<Identity>,
}

impl Output {
    /// The new file `file` of `log`, which its record knows as `known`.
    fn new(log: &SessionLog, file: File, known: Option<Known>) -> io::Result<Self> {
        let handle = file.try_clone()?;
        let sink: Box<dyn Write + Send> = match &log.sink {
            None => Box::new(handle),
            Some(Sink(wrap)) => wrap(handle),
        };
        Ok(Self {
            file,
            sink,
            written: 0,
            at_line_start: true,
            hash: Some(Sha256::new()),
            known,
        })
    }

    fn write(&mut self, bytes: &[u8]) -> io::Result<()> {
        if let Err(error) = self.sink.write_all(bytes) {
            self.at_line_start = false;
            self.hash = None;
            return Err(error);
        }
        if let Some(hash) = &mut self.hash {
            hash.update(bytes);
        }
        self.written += bytes.len() as u64;
        if let Some(last) = bytes.last() {
            self.at_line_start = *last == b'\n';
        }
        Ok(())
    }

    fn close(&mut self) -> io::Result<()> {
        let closed = self.sink.flush().and_then(|()| self.file.sync_all());
        if closed.is_err() {
            self.hash = None;
        }
        closed
    }

    /// Hands the end of the file, closed at `at`, to the record that has its
    /// beginning (#154). Nothing may be written to it from now on: what reads
    /// it back does so through this handle, and moves the place the next write
    /// would go to.
    fn record_end(&mut self, log: &SessionLog, at: chrono::DateTime<chrono::Local>) {
        let Some(known) = self.known.take() else {
            return;
        };
        let Known {
            root,
            file,
            id,
            identity,
        } = known;
        let event = match self.hash.take() {
            Some(hash) => Event::Entry(Entry::Finished {
                file,
                id,
                size: self.written,
                sha256: integrity::hex(hash.finalize()),
                read_back: false,
            }),
            // Its own file, wherever it was moved: another log can have its
            // name by now.
            None => match self.file.try_clone() {
                Ok(open) => Event::ReadBack {
                    file,
                    id,
                    open: Arc::new(open),
                    identity,
                },
                Err(_) => return,
            },
        };
        log.record(&root, vec![(at, event)]);
    }
}

/// The files of one part of a connection's log, just created.
struct Opened {
    text: Output,
    raw: Option<Output>,
    /// The text file's name; the raw file's is [`raw_name`] of it.
    name: String,
}

/// Removes `folder` and its parents below `root` that are empty.
pub(crate) fn remove_empty(folder: &Path, root: &Path) {
    let mut empty = Some(folder);
    while let Some(folder) = empty.filter(|folder| folder.starts_with(root) && *folder != root) {
        if fs::remove_dir(folder).is_err() {
            break;
        }
        empty = folder.parent();
    }
}

/// Whether the two paths are one folder that exists.
pub(crate) fn same_folder(a: &Path, b: &Path) -> bool {
    match (fs::canonicalize(a), fs::canonicalize(b)) {
        (Ok(a), Ok(b)) => a == b,
        _ => false,
    }
}

/// The name of the raw file beside the text file `name`.
fn raw_name(name: &str) -> String {
    format!("{}.raw", name.strip_suffix(".log").unwrap_or(name))
}

/// The name of the `part`th file of a connection's log: the first is named
/// as the template says, the others get `_part002`, `_part003` ... before
/// `.log`, so the parts of a name sort in order.
fn part_name(name: &str, part: u32) -> String {
    if part <= 1 {
        return name.to_owned();
    }
    let stem = name.strip_suffix(".log").unwrap_or(name);
    format!("{stem}_part{part:03}.log")
}

/// The day `at` is in, in the zone the log writes its times in.
fn day_of(at: chrono::DateTime<chrono::Local>, zone: LogTimeZone) -> chrono::NaiveDate {
    match zone {
        LogTimeZone::Utc => at.with_timezone(&chrono::Utc).date_naive(),
        LogTimeZone::Local | LogTimeZone::Offset => at.date_naive(),
    }
}

/// Creates the file for a log to write, which the user alone can read (#97).
/// Never takes a file that is there already. Read by the app itself if a write
/// fails ([`Event::ReadBack`]).
fn create_new(path: &Path) -> io::Result<File> {
    let mut options = OpenOptions::new();
    options.read(true).write(true).create_new(true);
    crate::private::new_file(&mut options).open(path)
}

/// How often a file is tried to be created or taken along while its folder is
/// gone, or is another one, each time.
const FOLDER_TRIES: u32 = 10;

/// Creates the file (and the raw file beside it) for the `part`th part of a
/// connection's log, in the log's folder: also if that changes meanwhile
/// ([`place`]).
fn open_part(
    log: &SessionLog,
    details: &LogDetails,
    started: chrono::DateTime<chrono::Local>,
    part: u32,
) -> Result<Opened, LogFailure> {
    let wanted = log.template.render(&NameValues {
        host: &log.label,
        address: &details.bare_address,
        protocol: &details.protocol,
        user: details.username.as_deref().unwrap_or(""),
        ticket: log.ticket.as_deref().unwrap_or(""),
        started,
    });
    let wanted = part_name(&wanted, part);
    let mut folder = log.place.settled();
    // Each file is where the log is before the next is created: whoever moves
    // the logs then finds it. So only the last can be left behind.
    let text = NewFile::create(log, &mut folder, &Names::Free(&wanted))?;
    let raw = if log.raw {
        let name = raw_name(&text.name);
        match NewFile::create(log, &mut folder, &Names::Only(&name)) {
            Ok(raw) => Some(raw.output),
            Err(failure) => {
                // Both or neither.
                text.remove(log, &folder);
                return Err(failure);
            }
        }
    } else {
        None
    };
    Ok(Opened {
        text: text.output,
        raw,
        name: text.name,
    })
}

/// The names a file of a log can get.
enum Names<'a> {
    /// This, or the first number of it that nothing has. If the log has raw
    /// files, the name of the one beside it is free too.
    Free(&'a str),
    /// Only this: it goes beside one that is there.
    Only(&'a str),
}

impl Names<'_> {
    /// Does `make` with each name in turn, for a file in `folder`, until one is
    /// not taken: that name, and what came of it.
    fn first_free<T>(
        &self,
        log: &SessionLog,
        folder: &Path,
        mut make: impl FnMut(&Path) -> io::Result<T>,
    ) -> (String, io::Result<T>) {
        let wanted = match self {
            Self::Only(name) => return ((*name).to_owned(), make(&folder.join(name))),
            Self::Free(wanted) => wanted,
        };
        let mut attempt = 1;
        loop {
            let name = numbered(wanted, attempt);
            let made = if log.raw && folder.join(raw_name(&name)).exists() {
                Err(io::ErrorKind::AlreadyExists.into())
            } else {
                make(&folder.join(&name))
            };
            match made {
                // Another connection started in the same second, or an older
                // file.
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists && attempt < 1000 => {
                    attempt += 1;
                }
                made => return (name, made),
            }
        }
    }
}

/// A file of a log that was just created: nothing is written to it yet.
struct NewFile {
    name: String,
    output: Output,
}

impl NewFile {
    /// Creates a file in the log's folder, which is `folder` unless it changes
    /// meanwhile: then `folder` is the new one, and the file is there.
    fn create(
        log: &SessionLog,
        folder: &mut PathBuf,
        names: &Names<'_>,
    ) -> Result<Self, LogFailure> {
        let mut tries = 1;
        let (name, file) = loop {
            if let Some(Creating(creating)) = &log.creating {
                creating(folder);
            }
            let (path, error, is_gone) = match make_folders_in(log.root(), folder) {
                Err(error) => (folder.clone(), error, false),
                Ok(()) => match names.first_free(log, folder, create_new) {
                    (name, Ok(file)) => break (name, file),
                    // Whoever moves a host's logs removes the folder they left.
                    (name, Err(error)) => {
                        let is_gone = error.kind() == io::ErrorKind::NotFound;
                        (folder.join(name), error, is_gone)
                    }
                },
            };
            let now = log.place.settled();
            if tries == FOLDER_TRIES || (now == *folder && !is_gone) {
                return Err(LogFailure::new(&path, &error));
            }
            tries += 1;
            *folder = now;
        };
        // Right away: another copy of the app may be about to move it.
        let at = log.now();
        // For the record (#154): where the file is, by the name of the folder
        // on the disk, whatever happens to it from now on.
        let root = log.root();
        let there = integrity::on_disk(root, folder);
        let known = integrity::record_name(root, &there.join(&name)).map(|named| Known {
            root: root.to_path_buf(),
            file: named,
            id: uuid::Uuid::new_v4().simple().to_string(),
            identity: Identity::of(&file),
        });
        if let Some(Known { file, id, .. }) = &known {
            let (file, id) = (file.clone(), id.clone());
            log.record(root, vec![(at, Event::Entry(Entry::Started { file, id }))]);
        }
        let output = Output::new(log, file, known)
            .map_err(|error| LogFailure::new(&folder.join(&name), &error))?;
        let mut new = Self { name, output };
        new.follow(log, folder, names)?;
        Ok(new)
    }

    /// Goes after the log if that left `folder`, where the file is, until both
    /// are in one folder (#618).
    fn follow(
        &mut self,
        log: &SessionLog,
        folder: &mut PathBuf,
        names: &Names<'_>,
    ) -> Result<(), LogFailure> {
        let mut tries = 1;
        loop {
            let now = log.place.settled();
            if now == *folder {
                return Ok(());
            }
            match self.move_along(log, folder, &now, names) {
                Ok(()) => *folder = now,
                Err(failure) => {
                    // It may have left that one too.
                    if tries == FOLDER_TRIES || log.place.settled() == now {
                        return Err(failure);
                    }
                    tries += 1;
                }
            }
        }
    }

    /// Moves the file from the folder `from`, which the host's logs left for
    /// `to`, unless it was moved with them. It gets the first of `names` that
    /// is not taken there.
    fn move_along(
        &mut self,
        log: &SessionLog,
        from: &Path,
        to: &Path,
        names: &Names<'_>,
    ) -> Result<(), LogFailure> {
        if same_folder(from, to) {
            // Only the case of a name changed, on a system that ignores it.
            return Ok(());
        }
        let old = from.join(&self.name);
        if !self
            .is_at(&old)
            .map_err(|error| LogFailure::new(&old, &error))?
        {
            return Ok(());
        }
        make_folders_in(log.root(), to).map_err(|error| LogFailure::new(to, &error))?;
        let (name, moved) = names.first_free(log, to, |new| {
            MovedFile::rename_new(old.clone(), new.to_path_buf())
        });
        let moved = moved.map_err(|error| LogFailure::new(&to.join(&name), &error))?;
        self.name = name;
        log.record_moved(from, to, &[moved]);
        remove_empty(from, &log.root().join(WORKSPACES));
        Ok(())
    }

    /// Whether the file at `path` is this one.
    fn is_at(&self, path: &Path) -> io::Result<bool> {
        let there = match File::open(path) {
            Ok(there) => there,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(false),
            Err(error) => return Err(error),
        };
        // Some shares cannot say which file it is, but this one is empty.
        Ok(there.metadata()?.len() == 0 && Identity::of(&there) == Identity::of(&self.output.file))
    }

    /// Deletes the file, its log is not to be: from `folder`, or from where
    /// the log is if it was moved there with others.
    fn remove(self, log: &SessionLog, folder: &Path) {
        let now = log.place.settled();
        let is_there = |folder: &&Path| self.is_at(&folder.join(&self.name)).unwrap_or(false);
        let Some(folder) = [folder, &now].into_iter().find(is_there) else {
            return;
        };
        if fs::remove_file(folder.join(&self.name)).is_err() {
            return;
        }
        let root = log.root();
        let there = integrity::on_disk(root, folder);
        if let Some(file) = integrity::record_name(root, &there.join(&self.name)) {
            let why = "its raw log could not be created".to_owned();
            let deleted = Event::Entry(Entry::Deleted { file, why });
            log.record(root, vec![(log.now(), deleted)]);
        }
    }
}

/// The logger's thread: owns the files and the text.
struct Writer {
    shared: Arc<Shared>,
    details: LogDetails,
    /// When the part being written started, and the day it is in.
    started: chrono::DateTime<chrono::Local>,
    day: chrono::NaiveDate,
    /// Which file of the connection's log this is, from 1.
    part: u32,
    text: Output,
    raw: Option<Output>,
    /// What the text file held before the output (the header).
    body_start: u64,
    log: SessionLog,
    /// The text file's name.
    name: String,
    plain: PlainText,
    /// The bytes written since the disk's free space was looked at.
    since_look: u64,
    reporter: Arc<LogReporter>,
}

/// What the logger's thread starts with: it creates the first file itself.
struct Starting {
    shared: Arc<Shared>,
    details: LogDetails,
    /// When the connection's log started, for its file's name.
    started: chrono::DateTime<chrono::Local>,
    columns: u32,
    log: SessionLog,
    reporter: Arc<LogReporter>,
}

impl Starting {
    /// The whole life of the logger's thread.
    fn run(self) {
        self.log.settle_folder();
        let opened = match open_part(&self.log, &self.details, self.started, 1) {
            Ok(opened) => opened,
            Err(failure) => {
                // The session finds out, before it can see the log has
                // stopped and close without waiting for it; what waited is
                // dropped.
                self.reporter.report(failure.clone());
                self.shared.abandon(self.log.now(), &failure.reason, 0);
                self.shared.finished();
                return;
            }
        };
        self.shared.set_name(&opened.name);
        let writer = Writer {
            shared: self.shared,
            details: self.details,
            started: self.started,
            day: day_of(self.started, self.log.zone),
            part: 1,
            text: opened.text,
            raw: opened.raw,
            body_start: 0,
            log: self.log,
            name: opened.name,
            plain: PlainText::with_columns(self.columns),
            since_look: 0,
            reporter: self.reporter,
        };
        writer.run();
    }
}

impl Logger {
    /// Starts the log of a connection starting now, in a terminal `columns`
    /// wide: the thread that creates its file and writes it. Never waits
    /// for the disk (#492): what goes wrong with the file, its creation
    /// included, is given to `reporter`, and output waits in the queue until
    /// the file is there.
    pub(crate) fn start(
        log: &SessionLog,
        reporter: Arc<LogReporter>,
        details: LogDetails,
        columns: u32,
    ) -> Result<Self, LogFailure> {
        let shared = Arc::new(Shared {
            queue: Mutex::new(Queue {
                messages: VecDeque::new(),
                bytes: 0,
                closed: false,
                abandoned: false,
                finished: false,
                left: false,
            }),
            ready: Condvar::new(),
            name: Mutex::new(None),
            gave_up: Mutex::new(None),
            listed: AtomicBool::new(false),
        });
        register(log, &shared);
        let (done, finished) = oneshot::channel();
        let starting = Starting {
            shared: shared.clone(),
            details,
            started: log.now(),
            columns,
            log: log.clone(),
            reporter: reporter.clone(),
        };
        // Detached: closing waits for it only so long (`finish`).
        thread::Builder::new()
            .name("session log".into())
            .spawn(move || {
                starting.run();
                let _ = done.send(());
            })
            .map_err(|error| LogFailure::new(&log.folder(), &error))?;
        Ok(Self {
            shared,
            stopped: false,
            limit: log.queue_limit,
            timestamps: log.timestamps,
            reporter,
            done: Some(finished),
            log: log.clone(),
        })
    }

    /// Where the file is now; the folder it is to be in until it is
    /// created.
    fn path(&self) -> PathBuf {
        let folder = self.log.folder();
        match self.shared.name() {
            Some(name) => folder.join(name),
            None => folder,
        }
    }

    /// Whether this log takes notes of what the app did (#153), and where
    /// they go.
    pub(crate) fn offer_notes(&self, notes: &LogNotes) {
        notes.set(
            self.log
                .actions
                .then(|| (self.shared.clone(), self.log.timestamps)),
        );
    }

    /// Queues output to be logged; never waits for the disk. `false`: the
    /// log has stopped (the failure was reported), so there is no point in
    /// calling again.
    pub(crate) fn write(&mut self, bytes: &[u8], received: Option<&[u8]>) -> bool {
        if self.stopped {
            return false;
        }
        // Only a raw log wants them.
        let received = received.filter(|_| self.log.raw);
        let cost = bytes.len() + received.map_or(0, <[u8]>::len);
        let mut queue = self.shared.lock();
        if queue.abandoned || queue.closed {
            // The thread stopped after a write failed (it reported that), or
            // the app is quitting.
            self.stopped = true;
            return false;
        }
        let waiting = queue.bytes;
        let full = waiting > 0
            && (waiting + cost > self.limit
                || TOTAL_QUEUED.load(Ordering::Acquire) + cost > TOTAL_LIMIT);
        if full {
            drop(queue);
            // This output is dropped too.
            self.give_up("the disk or share is too slow to keep up", bytes.len());
            return false;
        }
        queue.bytes += cost;
        TOTAL_QUEUED.fetch_add(cost, Ordering::AcqRel);
        queue.messages.push_back(Message {
            bytes: bytes.to_vec(),
            received: received.map(<[u8]>::to_vec),
            at: self.log.now(),
            stamped: self.timestamps,
            kind: Kind::Output,
        });
        drop(queue);
        self.shared.ready.notify_one();
        true
    }

    /// The terminal is `columns` wide from now on: the output after this is
    /// wrapped there.
    pub(crate) fn resize(&mut self, columns: u32) {
        if self.stopped {
            return;
        }
        let mut queue = self.shared.lock();
        if queue.abandoned || queue.closed {
            self.stopped = true;
            return;
        }
        // Dragging a window's edge sends many: with no output between them
        // the last one counts, so they do not pile up behind a slow disk.
        if let Some(Kind::Columns(waiting)) = queue.messages.back_mut().map(|m| &mut m.kind) {
            *waiting = columns;
            return;
        }
        queue.messages.push_back(Message {
            bytes: Vec::new(),
            received: None,
            at: self.log.now(),
            stamped: false,
            kind: Kind::Columns(columns),
        });
        drop(queue);
        self.shared.ready.notify_one();
    }

    /// Queues the footer, unless the log gave up or was finished
    /// ([`finish_with_the_app`]).
    fn queue_footer(&mut self, text: String) {
        if self.stopped {
            return;
        }
        let mut queue = self.shared.lock();
        if queue.abandoned || queue.closed {
            self.stopped = true;
            return;
        }
        queue.push_own(Kind::Footer, text, self.log.now(), false);
        drop(queue);
        self.shared.ready.notify_one();
    }

    /// Stops logging: reports why, and drops what is queued (and `also`
    /// bytes of output besides).
    fn give_up(&mut self, reason: &str, also: usize) {
        self.stopped = true;
        self.reporter.report(LogFailure {
            path: self.path(),
            reason: reason.into(),
        });
        self.shared.abandon(self.log.now(), reason, also);
    }

    /// Waits until everything queued is written, with the unfinished last
    /// line, and the file is closed; a failure is reported. Waits at most
    /// [`FINISH_LIMIT`], without holding up the runtime: a disk or share
    /// that takes longer is given up (reported, the rest dropped) and its
    /// thread left to end when its write returns.
    pub(crate) async fn finish(mut self, reason: &CloseReason) {
        if self.log.header {
            // Behind the output, on the same thread: written before the
            // file is closed, lost only with the rest if the disk hangs.
            let footer = footer(self.log.now(), self.log.zone, &reason_text(reason));
            self.queue_footer(footer);
        }
        self.shared.close();
        if let Some(done) = self.done.take() {
            if tokio::time::timeout(FINISH_LIMIT, done).await.is_err() {
                let reason = if self.shared.name().is_some() {
                    "it was not finished writing when the session closed"
                } else {
                    "its file was not created by the time the session closed"
                };
                self.shared.lock().left = true;
                self.give_up(reason, 0);
                // Off the runtime: the day's list may be on a slow disk too.
                let (log, shared, path) = (self.log.clone(), self.shared.clone(), self.path());
                thread::spawn(move || list_not_closed(&log, &shared, &path, reason));
            }
        }
    }
}

impl Drop for Logger {
    /// Without `finish`: what is queued is still written, unwaited for.
    fn drop(&mut self) {
        self.shared.close();
    }
}

impl Writer {
    fn run(mut self) {
        let shared = self.shared.clone();
        let mut result = self.begin();
        // The output whose write failed, counted as dropped (some of it may
        // be in the file).
        let mut failed = 0;
        if result.is_ok() {
            self.reporter.begun();
            while let Some(message) = shared.next() {
                if let Err(failure) = self.handle(&message) {
                    if message.kind == Kind::Output {
                        failed = message.bytes.len();
                    }
                    result = Err(failure);
                    break;
                }
            }
        }
        if let Err(failure) = result {
            // The session finds out (first, as in [`Starting::run`]); the
            // rest is dropped.
            self.reporter.report(failure.clone());
            shared.abandon(self.log.now(), &failure.reason, failed);
        }
        let rest = device_text(&self.plain.finish());
        let at = self.log.timestamps.then(|| self.log.now());
        let mut result = self.write_text(&rest, at);
        // A log that gave up says so where it stops (#363): when the write
        // it was in returns, or at once. Tried even after a failed write:
        // a full disk may have room again.
        let gave_up = shared
            .gave_up
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        if let Some(gave_up) = gave_up {
            // On a line of its own, even after a write that failed partway.
            let mut line = gave_up.line(self.log.zone);
            if !self.text.at_line_start {
                line.insert(0, '\n');
            }
            let line = self.write_text(&line, at);
            result = result.and(line);
        }
        let closed = self.close_files();
        self.record_ends();
        if let Err(failure) = result.and(closed) {
            list_not_closed(&self.log, &shared, &self.path(), &failure.reason);
            self.reporter.report(failure);
        }
        shared.finished();
    }

    /// The header of the first file, and the old files to delete.
    fn begin(&mut self) -> Result<(), LogFailure> {
        if self.log.header {
            let text = header(&self.details, self.started, &self.log, None);
            self.write_text(&text, None)?;
        }
        self.body_start = self.text.written;
        self.clean_up();
        Ok(())
    }

    fn handle(&mut self, message: &Message) -> Result<(), LogFailure> {
        let rest = match message.kind {
            Kind::Output => None,
            Kind::Note => Some(self.plain.take_unfinished()),
            Kind::Footer => Some(self.plain.finish()),
            Kind::Columns(columns) => {
                self.plain.set_columns(columns);
                return Ok(());
            }
        };
        if let Some(rest) = rest {
            // After the line the device left unfinished.
            let rest = device_text(&rest);
            let at = self.log.timestamps.then(|| self.log.now());
            let text = String::from_utf8_lossy(&message.bytes).into_owned();
            // A note of the app's (#153) is stamped as the lines are.
            return self
                .write_text(&rest, at)
                .and_then(|()| self.write_text(&text, message.stamped.then_some(message.at)));
        }
        if let Some(why) = self.rotation_due(message.at) {
            self.rotate(message.at, why)?;
        }
        if let Some(raw) = &mut self.raw {
            let path = self.log.folder().join(raw_name(&self.name));
            raw.write(message.received.as_deref().unwrap_or(&message.bytes))
                .map_err(|error| LogFailure::new(&path, &error))?;
        }
        let lines = device_text(&self.plain.push(&message.bytes));
        let raw = self.raw.as_ref().map_or(0, |_| message.bytes.len());
        self.leave_room(lines.len() + raw)?;
        self.write_text(&lines, message.stamped.then_some(message.at))
    }

    /// Fails when `more` bytes are to be written and the disk is nearly full.
    fn leave_room(&mut self, more: usize) -> Result<(), LogFailure> {
        self.since_look += more as u64;
        if self.since_look < LOOK_EVERY {
            return Ok(());
        }
        self.since_look = 0;
        let free = crate::serve::names::free_space(&self.log.folder());
        if free.is_none_or(|free| free >= self.log.disk_reserve) {
            return Ok(());
        }
        let why = "the disk is nearly full, and what is left is not for the log";
        Err(LogFailure::new(&self.path(), &io::Error::other(why)))
    }

    /// Why the next output goes into a new file, if it does: a new day has
    /// begun, or the file reached its size (with something besides the
    /// header in it, so that a size below the header's does not make one
    /// file per chunk).
    fn rotation_due(&self, at: chrono::DateTime<chrono::Local>) -> Option<&'static str> {
        if self.log.rotate_daily && day_of(at, self.log.zone) > self.day {
            return Some("a new day began");
        }
        let max = self.log.max_size?;
        let text_full = self.text.written >= max && self.text.written > self.body_start;
        let raw_full = self.raw.as_ref().is_some_and(|raw| raw.written >= max);
        (text_full || raw_full).then_some("the log reached its size limit")
    }

    /// Ends the files and goes on in new ones: the old ones get a footer
    /// that says why and where the log goes on, the new ones a header.
    fn rotate(&mut self, at: chrono::DateTime<chrono::Local>, why: &str) -> Result<(), LogFailure> {
        let part = self.part + 1;
        let opened = open_part(&self.log, &self.details, at, part)?;
        if self.log.header {
            let text = footer(
                at,
                self.log.zone,
                &format!("{why}; the log goes on in {}", one_line(&opened.name)),
            );
            self.write_text(&text, None)?;
        }
        // Not recorded if that fails: the log goes on in these files then, up
        // to the line that says it gave up.
        self.close_files()?;
        self.record_ends();
        let previous = std::mem::replace(&mut self.name, opened.name);
        self.text = opened.text;
        self.raw = opened.raw;
        self.part = part;
        self.started = at;
        self.day = day_of(at, self.log.zone);
        self.shared.set_name(&self.name);
        if self.log.header {
            let text = header(
                &self.details,
                at,
                &self.log,
                Some((part, previous.as_str())),
            );
            self.write_text(&text, None)?;
        }
        self.body_start = self.text.written;
        self.clean_up();
        Ok(())
    }

    /// Deletes what the log's keep-for-days setting says to, never a file
    /// being written. Best effort: a file that stays is not a failure.
    fn clean_up(&self) {
        let Some(days) = self.log.days_to_delete_by() else {
            return;
        };
        let folder = self.log.folder();
        let mut open = live_names(&folder);
        open.extend([self.name.clone(), raw_name(&self.name)]);
        let now = || self.log.now();
        let root = self.log.root();
        let deleted = retention::clean_up((root, &folder), &self.log.template, days, now, &open);
        // So that the check does not miss them (#154).
        let there = integrity::on_disk(root, &folder);
        let events = deleted
            .iter()
            .filter_map(|(name, at)| {
                let file = integrity::record_name(root, &there.join(name))?;
                let why = format!("kept for {days} days");
                Some((*at, Event::Entry(Entry::Deleted { file, why })))
            })
            .collect();
        self.log.record(root, events);
    }

    /// Hands the ends of the files to the record (#154), closed well or not:
    /// after the last thing written to any of them.
    fn record_ends(&mut self) {
        let at = self.log.now();
        self.text.record_end(&self.log, at);
        if let Some(raw) = &mut self.raw {
            raw.record_end(&self.log, at);
        }
    }

    /// Flushes and closes what is open.
    fn close_files(&mut self) -> Result<(), LogFailure> {
        let path = self.path();
        self.text
            .close()
            .map_err(|error| LogFailure::new(&path, &error))?;
        if let Some(raw) = &mut self.raw {
            let path = self.log.folder().join(raw_name(&self.name));
            raw.close()
                .map_err(|error| LogFailure::new(&path, &error))?;
        }
        Ok(())
    }

    fn path(&self) -> PathBuf {
        self.log.folder().join(&self.name)
    }

    fn write_text(
        &mut self,
        text: &str,
        at: Option<chrono::DateTime<chrono::Local>>,
    ) -> Result<(), LogFailure> {
        if text.is_empty() {
            return Ok(());
        }
        let stamped;
        let text = if let Some(at) = at {
            let stamp = stamp(at, self.log.zone);
            stamped = text
                .split_inclusive('\n')
                .map(|line| format!("{stamp}{line}"))
                .collect::<String>();
            &stamped
        } else {
            text
        };
        let path = self.path();
        self.text
            .write(text.as_bytes())
            .map_err(|error| LogFailure::new(&path, &error))?;
        // To the syslog server, if there is one (#154): queued, or dropped.
        if self.log.copies.wants_lines() {
            if let Some(file) = self.log.record_name(&self.name) {
                let app = app_name(self.log.app.as_deref());
                self.log.copies.lines(app, &file, text);
            }
        }
        Ok(())
    }
}

/// Lines of the device's, made so that none starts with [`APP_MARK`],
/// even behind characters that show nothing (a zero-width space, a byte
/// order mark, a direction mark): such a line gets a space in front
/// (#363).
fn device_text(lines: &str) -> String {
    if !lines.contains(APP_MARK) {
        return lines.to_owned();
    }
    lines
        // Some programs begin a line at these too.
        .split_inclusive(['\n', '\u{2028}', '\u{2029}'])
        .map(|line| {
            if line.trim_start_matches(shows_nothing).starts_with(APP_MARK) {
                format!(" {line}")
            } else {
                line.to_owned()
            }
        })
        .collect()
}

/// Whether `c` takes no room where it stands: a control or format
/// character (general category Cc or Cf: zero-width spaces and joiners,
/// direction marks and embeddings, the byte order mark, tags), a combining
/// joiner or variation selector, a filler that draws nothing, or one that
/// Unicode sets aside to be ignored where it is not known.
fn shows_nothing(c: char) -> bool {
    c.is_control()
        || matches!(
            c,
            '\u{00AD}'
                | '\u{034F}'
                | '\u{061C}'
                | '\u{0600}'..='\u{0605}'
                | '\u{06DD}'
                | '\u{070F}'
                | '\u{0890}'..='\u{0891}'
                | '\u{08E2}'
                | '\u{115F}'..='\u{1160}'
                | '\u{17B4}'..='\u{17B5}'
                | '\u{180B}'..='\u{180F}'
                | '\u{200B}'..='\u{200F}'
                | '\u{202A}'..='\u{202E}'
                | '\u{2060}'..='\u{206F}'
                | '\u{3164}'
                | '\u{FE00}'..='\u{FE0F}'
                | '\u{FEFF}'
                | '\u{FFA0}'
                | '\u{FFF0}'..='\u{FFFB}'
                | '\u{110BD}'
                | '\u{110CD}'
                | '\u{13430}'..='\u{1343F}'
                | '\u{1BCA0}'..='\u{1BCA3}'
                | '\u{1D173}'..='\u{1D17A}'
                | '\u{E0000}'..='\u{E0FFF}'
        )
}

/// Lists `log`'s file `path` in the day's activity as not closed, for
/// `reason`, once, if the log has a list (#363).
fn list_not_closed(log: &SessionLog, shared: &Shared, path: &Path, reason: &str) {
    let Some(activity) = &log.activity else {
        return;
    };
    if shared.listed.swap(true, Ordering::AcqRel) {
        return;
    }
    let session = match &log.host {
        Some((name, _)) => name.clone(),
        None => log.label.clone(),
    };
    if let Err(error) = activity.log_not_closed(&session, path, reason) {
        eprintln!("the day's activity could not be written: {error}");
    }
}

/// The time written before a line, in brackets, in `zone`.
fn stamp(at: chrono::DateTime<chrono::Local>, zone: LogTimeZone) -> String {
    match zone {
        LogTimeZone::Local => at.format("[%Y-%m-%d %H:%M:%S] ").to_string(),
        LogTimeZone::Offset => at.format("[%Y-%m-%d %H:%M:%S %:z] ").to_string(),
        LogTimeZone::Utc => at
            .with_timezone(&chrono::Utc)
            .format("[%Y-%m-%d %H:%M:%SZ] ")
            .to_string(),
    }
}

/// A moment as the header and footer give it: always with its zone, the
/// offset from UTC (`+02:00`) or `Z` for UTC.
fn moment(at: chrono::DateTime<chrono::Local>, zone: LogTimeZone) -> String {
    match zone {
        LogTimeZone::Local | LogTimeZone::Offset => at.format("%Y-%m-%d %H:%M:%S %:z").to_string(),
        LogTimeZone::Utc => at
            .with_timezone(&chrono::Utc)
            .format("%Y-%m-%d %H:%M:%SZ")
            .to_string(),
    }
}

/// Text on one line: line breaks and other control characters (a host
/// name can hold them) become spaces, so a name cannot start a line that
/// looks like device output.
pub(crate) fn one_line(text: &str) -> String {
    text.chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect()
}

/// What a log's header says about the connection it records. Never a
/// secret: the device user name is there, its password or key is not.
#[derive(Debug, Clone, Default)]
pub(crate) struct LogDetails {
    /// The workspace host's name and id; none for a quick connection.
    host: Option<(String, String)>,
    protocol: String,
    /// `address:port`, a serial port, or the shell's program.
    address: String,
    /// The address alone, for a file name.
    bare_address: String,
    /// Each jump host as `name (user@address:port)`, in connect order.
    jump_hosts: Vec<String>,
    /// The user name the device login uses (SSH); telnet and serial log in
    /// in the terminal, so there is none.
    username: Option<String>,
    /// The program that made the connection, when it is not the app's own
    /// SSH: the system's ssh client, which is insecure.
    client: Option<String>,
}

impl LogDetails {
    pub(crate) fn of(target: &SessionTarget, log: &SessionLog) -> Self {
        let jumps = |hosts: &[JumpHost]| {
            hosts
                .iter()
                .map(|jump| {
                    one_line(&format!(
                        "{} ({}@{}:{})",
                        jump.name, jump.username, jump.host, jump.port
                    ))
                })
                .collect()
        };
        let mut client = None;
        let (protocol, address, bare, jump_hosts, username) = match target {
            SessionTarget::Ssh(ssh) => (
                "SSH",
                format!("{}:{}", ssh.host, ssh.port),
                ssh.host.clone(),
                jumps(&ssh.jump_hosts),
                Some(ssh.username.clone()),
            ),
            SessionTarget::Telnet(telnet) => (
                "telnet",
                format!("{}:{}", telnet.host, telnet.port),
                telnet.host.clone(),
                jumps(&telnet.jump_hosts),
                None,
            ),
            SessionTarget::Raw(raw) => (
                "raw TCP",
                format!("{}:{}", raw.host, raw.port),
                raw.host.clone(),
                jumps(&raw.jump_hosts),
                None,
            ),
            SessionTarget::Serial(serial) => (
                "serial",
                format!("{} ({} baud)", serial.port, serial.parameters.baud_rate),
                serial.port.clone(),
                Vec::new(),
                None,
            ),
            SessionTarget::Local(local) => (
                "local shell",
                local.program.clone(),
                local.program.clone(),
                Vec::new(),
                None,
            ),
            SessionTarget::SystemSsh(system) => {
                client = Some(format!(
                    "the system's ssh client ({}), outdated algorithms allowed: insecure",
                    system.program
                ));
                (
                    "system ssh",
                    format!("{}:{}", system.host.host, system.host.port),
                    system.host.host.clone(),
                    system
                        .host
                        .jumps
                        .as_ref()
                        .map_or_else(Vec::new, |via| jumps(&via.jump_hosts)),
                    system.host.username.clone(),
                )
            }
        };
        Self {
            host: log.host.clone(),
            protocol: protocol.to_owned(),
            address: one_line(&address),
            bare_address: bare,
            jump_hosts,
            username: username.map(|name| one_line(&name)),
            client: client.map(|client| one_line(&client)),
        }
    }
}

/// The first lines of a log: `#` lines, then a blank one.
fn header(
    details: &LogDetails,
    started: chrono::DateTime<chrono::Local>,
    log: &SessionLog,
    continues: Option<(u32, &str)>,
) -> String {
    let mut lines = vec!["# Session log".to_owned()];
    if let Some((part, previous)) = continues {
        lines.push(format!("# Part: {part} (continues {})", one_line(previous)));
    }
    if let Some((name, id)) = &details.host {
        lines.push(format!("# Host: {name} (id {id})"));
    }
    lines.push(format!("# Address: {}", details.address));
    lines.push(format!("# Protocol: {}", details.protocol));
    if let Some(client) = &details.client {
        lines.push(format!("# Client: {client}"));
    }
    if !details.jump_hosts.is_empty() {
        lines.push(format!("# Jump hosts: {}", details.jump_hosts.join(" > ")));
    }
    if let Some(username) = &details.username {
        lines.push(format!("# Device user: {username}"));
    }
    let (user, computer, from_environment) = match &log.machine {
        Some((user, computer)) => (user.clone(), computer.clone(), false),
        None => {
            let machine = this_machine();
            (
                machine.user,
                machine.computer,
                machine.user_from_environment,
            )
        }
    };
    if from_environment {
        // Anyone starting the app can set it (#363).
        lines.push(format!(
            "# Operating system user: {user} (from the environment: the system did not say)"
        ));
    } else {
        lines.push(format!("# Operating system user: {user}"));
    }
    lines.push(format!("# Computer: {computer}"));
    let app = log
        .app
        .clone()
        .unwrap_or_else(|| format!("core {}", env!("CARGO_PKG_VERSION")));
    lines.push(format!("# App: {app}"));
    lines.push(format!("# Started: {}", moment(started, log.zone)));
    let mut text = lines.join("\n");
    text.push_str("\n\n");
    text
}

/// The last lines of a log, after a blank one.
fn footer(at: chrono::DateTime<chrono::Local>, zone: LogTimeZone, reason: &str) -> String {
    format!(
        "\n# Ended: {}\n# Reason: {}\n",
        moment(at, zone),
        one_line(reason)
    )
}

/// Why a session ended, in the words of a log's footer.
fn reason_text(reason: &CloseReason) -> String {
    let status = |status: &Option<u32>| match status {
        Some(status) => format!(" (exit status {status})"),
        None => String::new(),
    };
    match reason {
        // Also what the manager being dropped (the app quitting) comes to.
        CloseReason::ClosedLocally => "closed by the user (or when the app quit)".into(),
        CloseReason::RemoteExited { exit_status } => {
            format!("closed by the device{}", status(exit_status))
        }
        CloseReason::LocalExited { exit_status } => {
            format!("the shell ended{}", status(exit_status))
        }
        CloseReason::ConnectionLost => "lost (connection lost)".into(),
        CloseReason::JumpHostLost { name } => {
            format!("lost (the connection to the jump host {name} ended)")
        }
        CloseReason::JumpHostClosed { name } => {
            format!("closed by the user (the shared connection to the jump host {name})")
        }
        CloseReason::OutputNotRead => "closed by the app (its output was not read in time)".into(),
        CloseReason::PortLost { port, reason } => {
            format!("lost (the serial port {port} stopped working: {reason})")
        }
        // The kind only: the message can hold a key file path.
        CloseReason::Failed(error) => {
            let debug = format!("{error:?}");
            let kind: String = debug.chars().take_while(|c| c.is_alphanumeric()).collect();
            format!("failed ({kind})")
        }
    }
}

/// Turns terminal output into plain text lines, as the terminal would show
/// each line: control sequences (colours, cursor movement, titles, modes)
/// are dropped; backspace and carriage return move within the line, so
/// that what is typed over replaces what was there; erase-in-line and
/// cursor left/right/column, saved and restored are applied; a switch to the
/// terminal's other screen ends the line. Trailing blanks are dropped and
/// lines end with `\n`. Bytes that are not UTF-8 become U+FFFD.
///
/// Given the terminal's width ([`Self::with_columns`]), a line longer than
/// it takes several rows, as in the terminal, and is still given as one
/// line (#540). A program that edits such a line (readline, zsh) moves
/// between its rows: a carriage return goes to the start of the row, cursor
/// up and down and a line feed to another row of the line. Without a width
/// a line is one row. Every character counts as one column, a tab and a
/// wide one (CJK) too.
#[derive(Debug)]
pub struct PlainText {
    /// The unfinished line's rows: never empty, one unless it was wrapped.
    rows: Vec<Vec<char>>,
    /// The cursor: its row, and its column there. A column at or past the
    /// width is what a terminal does after writing a row's last column: the
    /// cursor waits there, and only the next character goes to the next row.
    row: usize,
    column: usize,
    /// The terminal's width; [`MAX_COLUMNS`] if it is not known.
    columns: usize,
    /// A backspace went from a row's start back to the row before, which a
    /// terminal does not do: the program does not know the width, and for
    /// it the line is a single row.
    backed_over: bool,
    /// A move down went to a row of the line that shows nothing (what an
    /// edit wiped), so it may have ended the line or be a move within it:
    /// the rows of the line if it ended there. What comes next tells, see
    /// [`Self::settle`].
    maybe_ended: Option<usize>,
    /// Whether each of the first rows shows anything, where it was looked for
    /// since it changed ([`Self::down`]).
    shows: Vec<Option<bool>>,
    /// Where the cursor was saved in this line, to go back to.
    saved: Option<(usize, usize)>,
    /// The terminal shows its other screen, which full-screen programs use.
    other_screen: bool,
    /// The start of a UTF-8 character whose other bytes have not come yet.
    pending: Vec<u8>,
    escape: Escape,
}

/// How far apart a terminal's tab stops are.
const TAB: usize = 8;

/// In a row of [`PlainText`]: a character already given to the caller, which
/// only holds its place (a NUL in the output is dropped, so it is no text).
const GIVEN: char = '\0';

impl Default for PlainText {
    fn default() -> Self {
        Self {
            rows: vec![Vec::new()],
            row: 0,
            column: 0,
            columns: MAX_COLUMNS,
            backed_over: false,
            maybe_ended: None,
            shows: Vec::new(),
            saved: None,
            other_screen: false,
            pending: Vec::new(),
            escape: Escape::None,
        }
    }
}

/// Where the text is within a control sequence.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
enum Escape {
    #[default]
    None,
    /// After ESC.
    Esc,
    /// After ESC and intermediate bytes (such as `ESC (` choosing a charset).
    Intermediate,
    /// A control sequence (`ESC [`), with its parameter bytes so far.
    Csi(String),
    /// A string (OSC `ESC ]`, ended by BEL or ST; DCS, SOS, PM, APC ended
    /// by ST; any broken off by CAN or SUB), and whether an ESC just came.
    Text { osc: bool, esc: bool },
}

impl PlainText {
    pub fn new() -> Self {
        Self::default()
    }

    /// Text for a terminal `columns` wide (0: not known).
    pub fn with_columns(columns: u32) -> Self {
        let mut text = Self::default();
        text.set_columns(columns);
        text
    }

    /// The terminal is `columns` wide from now on (0: not known). The rows
    /// of the unfinished line stay as they are: the terminal leaves them to
    /// the program, which writes its line again.
    pub fn set_columns(&mut self, columns: u32) {
        self.columns = match usize::try_from(columns) {
            Ok(columns @ 1..=MAX_COLUMNS) => columns,
            _ => MAX_COLUMNS,
        };
    }

    /// Takes more output and returns the lines it completed, each ending
    /// with `\n` (empty if none).
    pub fn push(&mut self, bytes: &[u8]) -> String {
        let mut out = String::new();
        let mut input = std::mem::take(&mut self.pending);
        input.extend_from_slice(bytes);
        let mut rest = &input[..];
        loop {
            match std::str::from_utf8(rest) {
                Ok(text) => {
                    self.text(text, &mut out);
                    break;
                }
                Err(error) => {
                    let (valid, after) = rest.split_at(error.valid_up_to());
                    // Checked valid by `from_utf8`.
                    self.text(std::str::from_utf8(valid).unwrap_or(""), &mut out);
                    match error.error_len() {
                        Some(len) => {
                            self.char(char::REPLACEMENT_CHARACTER, &mut out);
                            rest = &after[len..];
                        }
                        None => {
                            // A character cut short: wait for the rest.
                            self.pending = after.to_vec();
                            break;
                        }
                    }
                }
            }
        }
        out
    }

    /// The unfinished last line, ended with `\n`, if it shows anything;
    /// the text then starts afresh.
    pub fn finish(&mut self) -> String {
        let mut out = String::new();
        if !self.pending.is_empty() {
            self.pending.clear();
            self.char(char::REPLACEMENT_CHARACTER, &mut out);
        }
        self.escape = Escape::None;
        self.settle(&mut out);
        let line = self.take_line();
        if !line.is_empty() {
            out.push_str(&line);
            out.push('\n');
        }
        out
    }

    /// The unfinished last line so far, ended with `\n`, if it shows
    /// anything not given yet. Unlike after [`Self::finish`] the line goes
    /// on: what comes next is written where the cursor is, and given
    /// without what was given here unless it is written again.
    pub fn take_unfinished(&mut self) -> String {
        let mut out = String::new();
        self.settle(&mut out);
        let line = self.current_line();
        if !line.is_empty() {
            out.push_str(&line);
            out.push('\n');
        }
        for row in &mut self.rows {
            row.fill(GIVEN);
        }
        self.shows.clear();
        out
    }

    /// Forgets the unfinished last line (what a pager showed, once it is
    /// answered): the cursor goes back to its start.
    pub fn clear_line(&mut self) {
        self.rows.truncate(1);
        self.rows[0].clear();
        self.row = 0;
        self.column = 0;
        self.backed_over = false;
        self.maybe_ended = None;
        self.shows.clear();
        self.saved = None;
    }

    /// The unfinished last line as it shows now, without trailing blanks
    /// (such as a prompt waiting for input). It stays unfinished.
    pub fn current_line(&self) -> String {
        let line: String = self.shown().collect();
        line.trim_end().to_string()
    }

    /// The unfinished last line as it shows now, its trailing blanks kept
    /// up to the cursor: a prompt waiting after its blank (`Password: `)
    /// shows it, a line wiped with blanks shows nothing. It stays
    /// unfinished (#161).
    pub fn current_line_to_cursor(&self) -> String {
        let line: Vec<char> = self.rows.iter().flatten().copied().collect();
        let shown = line
            .iter()
            .rposition(|c| !c.is_whitespace())
            .map_or(0, |last| last + 1);
        let cursor = self.rows[..self.row].iter().map(Vec::len).sum::<usize>() + self.column;
        let end = cursor.max(shown).min(line.len());
        line[..end].iter().filter(|c| **c != GIVEN).collect()
    }

    /// The characters of the unfinished line, its rows one after another.
    fn shown(&self) -> impl Iterator<Item = char> + '_ {
        self.rows.iter().flatten().copied().filter(|c| *c != GIVEN)
    }

    fn text(&mut self, text: &str, out: &mut String) {
        for c in text.chars() {
            self.char(c, out);
        }
    }

    /// As the terminal's own parser does (xterm.js): what it shows, the log
    /// must hold.
    fn char(&mut self, c: char, out: &mut String) {
        let escape = std::mem::take(&mut self.escape);
        // CAN, SUB and the 8-bit controls break off any sequence or string,
        // and the latter act.
        if matches!(c, '\u{18}' | '\u{1a}' | '\u{80}'..='\u{9f}') {
            return self.plain(c, out);
        }
        // The other control characters act within a sequence, which goes on.
        let acts = c < '\u{20}' && c != '\u{1b}';
        match escape {
            Escape::None => self.plain(c, out),
            Escape::Esc | Escape::Intermediate if acts => {
                self.plain(c, out);
                self.escape = escape;
            }
            Escape::Esc => {
                self.escape = match c {
                    '\u{1b}' => Escape::Esc,
                    // Index and next line.
                    'D' => return self.line_feed(out),
                    'E' => return self.next_line(out),
                    '7' => return self.save_cursor(),
                    '8' => return self.restore_cursor(out),
                    '[' => Escape::Csi(String::new()),
                    ']' => Escape::Text {
                        osc: true,
                        esc: false,
                    },
                    'P' | 'X' | '^' | '_' => Escape::Text {
                        osc: false,
                        esc: false,
                    },
                    '\u{20}'..='\u{2f}' => Escape::Intermediate,
                    // A single-character sequence (keypad mode, reverse
                    // index, ...).
                    _ => Escape::None,
                }
            }
            Escape::Intermediate => match c {
                '\u{20}'..='\u{2f}' => self.escape = Escape::Intermediate,
                '\u{1b}' => self.escape = Escape::Esc,
                _ => {}
            },
            Escape::Csi(mut params) => match c {
                '\u{20}'..='\u{3f}' => {
                    // Device output decides how long a sequence is: one
                    // that never ends must not grow without bound (#118).
                    if params.len() < MAX_PARAMETERS {
                        params.push(c);
                    }
                    self.escape = Escape::Csi(params);
                }
                '\u{40}'..='\u{7e}' => self.control(c, &params, out),
                // ESC breaks the sequence off and starts another.
                '\u{1b}' => self.escape = Escape::Esc,
                _ if acts => {
                    self.plain(c, out);
                    self.escape = Escape::Csi(params);
                }
                // Anything else breaks the sequence off.
                _ => {}
            },
            Escape::Text { osc, esc } => {
                if esc {
                    // ST (`ESC \`) ends it; another ESC starts a sequence.
                    if c != '\\' {
                        self.escape = Escape::Esc;
                        self.char(c, out);
                    }
                } else if c == '\u{1b}' {
                    self.escape = Escape::Text { osc, esc: true };
                } else if !(osc && c == '\u{7}') {
                    self.escape = Escape::Text { osc, esc: false };
                }
            }
        }
    }

    /// A character outside any sequence.
    fn plain(&mut self, c: char, out: &mut String) {
        match c {
            '\u{1b}' => self.escape = Escape::Esc,
            // The 8-bit forms of CSI, OSC and the other strings.
            '\u{9b}' => self.escape = Escape::Csi(String::new()),
            '\u{9d}' => {
                self.escape = Escape::Text {
                    osc: true,
                    esc: false,
                }
            }
            '\u{90}' | '\u{98}' | '\u{9e}' | '\u{9f}' => {
                self.escape = Escape::Text {
                    osc: false,
                    esc: false,
                }
            }
            // Vertical tab, form feed and index too.
            '\n' | '\u{b}' | '\u{c}' | '\u{84}' => self.line_feed(out),
            '\u{85}' => self.next_line(out),
            '\r' => self.column = 0,
            '\u{8}' => self.backspace(),
            '\t' => self.put('\t', out),
            c if c.is_control() => {}
            c => self.put(c, out),
        }
    }

    /// Goes to the line's next row if it has one (a program moving down
    /// within the line it edits), else ends the line.
    fn line_feed(&mut self, out: &mut String) {
        if self.backed_over || self.row + 1 == self.rows.len() {
            self.settle(out);
            self.end_line(out);
        } else {
            self.down(1);
        }
    }

    /// [`Self::line_feed`], to the start of the row.
    fn next_line(&mut self, out: &mut String) {
        self.line_feed(out);
        self.column = 0;
    }

    /// Moves the cursor `by` rows down, at most to the line's last.
    fn down(&mut self, by: usize) {
        let to = self.row.saturating_add(by).min(self.rows.len() - 1);
        if to > self.row && self.maybe_ended.is_none() {
            // Looked for once a move, from the bottom, and in each row once
            // until it changes: device output decides how far and how often
            // the cursor moves.
            self.shows.resize(self.rows.len(), None);
            let mut rows = self.rows.iter().zip(&mut self.shows);
            let shown = |(row, shows): (&Vec<char>, &mut Option<bool>)| {
                *shows.get_or_insert_with(|| row.iter().any(|c| *c != ' '))
            };
            let blank_from = rows.rposition(shown).map_or(0, |last| last + 1);
            let ended = blank_from.max(self.row + 1);
            self.maybe_ended = (ended <= to).then_some(ended);
        }
        self.row = to;
    }

    /// Ends the line where a move down may have ended it, if the cursor is
    /// still below: something is written there now, or nothing more comes.
    /// A program that only moved goes back up first.
    fn settle(&mut self, out: &mut String) {
        let Some(ended) = self.maybe_ended.take() else {
            return;
        };
        let current = std::mem::take(&mut self.rows[self.row]);
        self.rows.truncate(ended);
        let (row, column) = (self.row, self.column);
        self.end_line(out);
        // Each further move down ended an empty line.
        out.extend(std::iter::repeat_n('\n', row - ended));
        self.rows[0] = current;
        self.column = column;
    }

    /// The cursor's row has changed.
    fn changed(&mut self) {
        if let Some(shows) = self.shows.get_mut(self.row) {
            *shows = None;
        }
    }

    fn save_cursor(&mut self) {
        self.saved = Some((self.row, self.column));
    }

    /// Back to where the cursor was saved. That may be in a line before this
    /// one: what comes is written there, so this one is over.
    fn restore_cursor(&mut self, out: &mut String) {
        match self.saved {
            Some((row, column)) if row < self.rows.len() => {
                if row > self.row {
                    self.down(row - self.row);
                } else {
                    self.up(self.row - row);
                }
                self.column = column;
                self.backed_over = false;
            }
            _ => self.leave_line(out),
        }
    }

    /// The cursor goes elsewhere on the screen, where this line stays: it is
    /// given, if it shows anything, and another begins.
    fn leave_line(&mut self, out: &mut String) {
        self.settle(out);
        if self.current_line().is_empty() {
            self.clear_line();
        } else {
            self.end_line(out);
        }
    }

    /// The modes `params` of a private sequence, set or reset: those of the
    /// terminal's other screen, and of saving the cursor.
    fn private_modes(&mut self, params: &str, set: bool, out: &mut String) {
        for mode in params.split(';') {
            match mode.trim_start_matches('0') {
                "1048" if set => self.save_cursor(),
                "1048" => self.restore_cursor(out),
                "47" | "1047" | "1049" if self.other_screen != set => {
                    self.other_screen = set;
                    self.leave_line(out);
                }
                _ => {}
            }
        }
    }

    /// One character back. From a row's start that is the end of the row
    /// before: a terminal stays where it is, but a program that sends this
    /// does not know that the line was wrapped, and takes back what was
    /// typed there.
    fn backspace(&mut self) {
        if self.column > 0 {
            self.column -= 1;
        } else if self.row > 0 {
            self.up(1);
            self.column = self.rows[self.row].len().saturating_sub(1);
            self.backed_over = true;
        }
    }

    /// Moves the cursor up within the line's rows.
    fn up(&mut self, rows: usize) {
        self.row = self.row.saturating_sub(rows);
        if self.maybe_ended.is_some_and(|ended| self.row < ended) {
            self.maybe_ended = None;
        }
    }

    /// Ends the current line.
    fn end_line(&mut self, out: &mut String) {
        out.push_str(&self.take_line());
        out.push('\n');
    }

    /// A control sequence's final character.
    fn control(&mut self, last: char, params: &str, out: &mut String) {
        // Private sequences (`ESC [ ? ...`) only set modes.
        if let Some(modes) = params.strip_prefix('?') {
            if matches!(last, 'h' | 'l') {
                self.private_modes(modes, last == 'h', out);
            }
            return;
        }
        // So do those with intermediate bytes; the terminal passes over one
        // with a mark further in.
        if params.contains(|c| matches!(c, '\u{20}'..='\u{2f}' | '<'..='?')) {
            return;
        }
        // The first number, as large as it can be if it is too large.
        let count = || {
            let digits = params.chars().map_while(|c| c.to_digit(10));
            let count = digits.fold(0_usize, |count, digit| {
                count.saturating_mul(10).saturating_add(digit as usize)
            });
            count.max(1)
        };
        if matches!(last, 'X' | 'P' | '@' | 'K' | 'J') {
            self.changed();
        }
        // Rows below the line's last are none of it.
        let last_row = self.row + 1 == self.rows.len();
        let wraps = self.columns < MAX_COLUMNS;
        let row = &mut self.rows[self.row];
        match last {
            // Device output decides the counts: the cursor stays within
            // the row, and the line's rows.
            'A' => {
                self.up(count());
                self.backed_over = false;
            }
            // zsh ends an edited line with it.
            'B' => self.down(count()),
            'E' if last_row => self.next_line(out),
            'E' => {
                self.down(count());
                self.column = 0;
            }
            'C' | 'a' => self.column = self.column.saturating_add(count()).min(self.columns - 1),
            'D' if wraps => {
                self.column = self.column.min(self.columns - 1).saturating_sub(count());
            }
            'D' => self.column = self.column.saturating_sub(count()),
            'G' | '`' => self.column = count().min(self.columns) - 1,
            // To the next tab stops, and back.
            'I' if self.column < self.columns => {
                let stop = (self.column / TAB).saturating_add(count());
                self.column = stop.saturating_mul(TAB).min(self.columns - 1);
            }
            'Z' if self.column < self.columns => {
                self.column = self.column.div_ceil(TAB).saturating_sub(count()) * TAB;
            }
            's' => self.save_cursor(),
            'u' => self.restore_cursor(out),
            // Erase characters: blanks over them.
            'X' => {
                let end = self.column.saturating_add(count()).min(row.len());
                if self.column < end {
                    row[self.column..end].fill(' ');
                }
            }
            // Delete characters: the rest of the row moves left.
            'P' => {
                if self.column < row.len() {
                    let width = row.len();
                    let end = self.column.saturating_add(count()).min(width);
                    row.drain(self.column..end);
                    if !last_row {
                        row.resize(width, ' ');
                    }
                }
            }
            // Insert blanks: the rest of the row moves right.
            '@' => {
                if self.column < row.len() {
                    let width = self.columns.max(row.len());
                    let blanks = count().min(width - self.column);
                    let at = self.column;
                    row.splice(at..at, std::iter::repeat_n(' ', blanks));
                    row.truncate(width);
                }
            }
            // Erase in the row; the ones that others follow keep their
            // width, so that those stay in their columns.
            'K' => match params {
                "" | "0" if last_row => row.truncate(self.column),
                "" | "0" => {
                    let from = self.column.min(row.len());
                    row[from..].fill(' ');
                }
                "1" => {
                    let end = (self.column + 1).min(row.len());
                    row[..end].fill(' ');
                }
                "2" if last_row => row.clear(),
                "2" => row.fill(' '),
                _ => {}
            },
            // Erase to the end of the screen: the row's rest and the rows
            // below it.
            'J' if wraps && matches!(params, "" | "0") => {
                row.truncate(self.column);
                self.rows.truncate(self.row + 1);
                self.shows.truncate(self.row + 1);
            }
            _ => {}
        }
    }

    /// Writes `c` at the cursor, over what is there; past the last column,
    /// at the start of the next row. A line of [`MAX_COLUMNS`] goes on in
    /// the next line.
    fn put(&mut self, c: char, out: &mut String) {
        // A blank tells nothing: programs wipe with them, too.
        if c != ' ' {
            self.settle(out);
        }
        // As many characters whatever the width: a line is broken at the same
        // place.
        let most_rows = MAX_COLUMNS.div_ceil(self.columns);
        if self.row + 1 == self.rows.len() && self.rows.len() >= most_rows {
            let before: usize = self.rows[..self.row].iter().map(Vec::len).sum();
            if before + self.column >= MAX_COLUMNS || self.column >= self.columns {
                self.end_line(out);
            }
        }
        if self.column >= self.columns {
            if self.row + 1 == self.rows.len() {
                self.rows.push(Vec::new());
            }
            if self.row + 1 < self.rows.len() {
                // The row ends here, even if it was longer in a terminal
                // that has become narrower since.
                self.changed();
                self.rows[self.row].truncate(self.column);
                self.row += 1;
                self.column = 0;
            }
        }
        self.changed();
        let row = &mut self.rows[self.row];
        if self.column > row.len() {
            row.resize(self.column, ' ');
        }
        if self.column == row.len() {
            row.push(c);
        } else {
            row[self.column] = c;
        }
        self.column += 1;
    }

    /// The current line without trailing blanks; the next starts empty.
    fn take_line(&mut self) -> String {
        let line = self.current_line();
        self.clear_line();
        line
    }
}

/// `name` as a file name every system accepts: characters file names
/// cannot hold become `_`, as does a trailing dot or space; a Windows
/// device name gets a leading `_`; an empty name is `_`.
fn portable(name: &str) -> String {
    let mut name: String = name
        .trim()
        .chars()
        .map(|c| if forbidden_in_file_names(c) { '_' } else { c })
        .collect();
    if name.ends_with('.') {
        name.pop();
        name.push('_');
    }
    if name.is_empty() {
        return "_".into();
    }
    if is_device_name(&name) {
        name.insert(0, '_');
    }
    name
}

/// A short form of a workspace's id for a folder name: a UUID's first eight
/// characters, an id of up to 12 characters as it is, any longer one the
/// first eight hex digits of its SHA-256. Safe as a file name (ids hold
/// letters, digits and `-_.` only).
fn short_id(id: &str) -> String {
    use sha2::{Digest, Sha256};
    if uuid::Uuid::parse_str(id).is_ok() {
        return id.chars().take(8).collect();
    }
    if id.chars().count() <= 12 {
        return portable(id);
    }
    let digest = Sha256::digest(id.as_bytes());
    hex(&digest[..4])
}

/// The workspace's name in log paths: its folder's name.
fn workspace_name(workspace: &Workspace) -> String {
    let name = workspace
        .root()
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default();
    if name.is_empty() {
        "workspace".into()
    } else {
        portable(&name)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn no_line_of_the_device_s_passes_for_one_of_the_app_s() {
        for before in ["", "\u{200b}", "\u{fffa}", "\u{e0041}"] {
            let line = format!("{before}{APP_MARK} closed\n");
            assert_eq!(device_text(&line), format!(" {line}"));
        }
        for end in ["\n", "\u{2028}", "\u{2029}"] {
            let lines = format!("a{end}{APP_MARK} closed\n");
            assert_eq!(device_text(&lines), format!("a{end} {APP_MARK} closed\n"));
        }
    }
}
