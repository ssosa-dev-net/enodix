//! Watching a workspace folder for changes made outside the app (a git pull,
//! an editor), so that the tree never goes stale.
//!
//! [`WorkspaceWatcher`] reports changed files in batches: a burst of changes
//! (hundreds of files from one pull) gives one notification once the folder
//! has been quiet for [`WatchOptions::quiet`], or after
//! [`WatchOptions::max_delay`] if it never goes quiet. Hidden entries (a
//! leading `.`, such as `.git` and the app's own temporary files) are not
//! reported, as the workspace ignores them.
//!
//! A notification only says that files changed; the owner of the workspace
//! then calls [`super::Workspace::refresh`], which tells whether the tree
//! actually differs. The app's own edits are reported too (they are file
//! changes like any other), but refreshing after them finds nothing new.
//!
//! The folder itself can go and come back: a network drive that
//! disconnects and reconnects, a folder deleted and restored, or replaced by
//! another one at the same path. The system's watch does not survive that
//! (it watches the folder that was there), so every
//! [`WatchOptions::check_every`] the watcher looks at the folder: when it is
//! gone, it says so once (an empty [`Changes`]: the owner's refresh then
//! fails, and the workspace says it cannot be reached); when it is back, or
//! another folder stands at the path, it watches it anew and says so (an
//! empty [`Changes`] again: the refresh loads what is there now). A system
//! watch can also end without a word (a network share's connection drops):
//! [`WorkspaceWatcher::check_again`] lets the owner, whose refresh found the
//! folder unreachable, have it watched anew at the next check.
//!
//! Linux starts to watch a new folder only after it has reported it. What is
//! written into it in between is in no report, and if the owner refreshes
//! before the system watches, nobody tells it of the rest. So the watcher
//! lists a new folder as it reports it, and once more at the first check that
//! is at least [`WatchOptions::check_every`] later, and reports what came in
//! between.
//!
//! On a network share the system may not report what another computer
//! writes: Linux never does (#543), and on Windows it is up to the server.
//! There ([`share::is_on_share`]) the watcher also lists the folder's files
//! every [`WatchOptions::compare_every`], and when the owner asks
//! ([`WorkspaceWatcher::look_now`]: the user is back at the window), and
//! reports the files whose times or sizes differ from the last listing.
//! What the system reported too is then reported a second time, which costs
//! the owner a refresh that finds nothing.

use std::collections::BTreeMap;
use std::io;
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread;
use std::time::{Duration, Instant, SystemTime};

use notify::{EventKind, RecursiveMode, Watcher};

use super::MOST_FOLDER_LEVELS;
use crate::plain_file;

mod share;

/// How changes are batched, and how often the folder itself is checked.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WatchOptions {
    /// A batch is reported once no change has come for this long.
    pub quiet: Duration,
    /// ... or at the latest this long after its first change.
    pub max_delay: Duration,
    /// How often the watcher checks that the folder is still the one it
    /// watches, and looks for it while it is gone.
    pub check_every: Duration,
    /// Where the files' own times are compared too.
    pub compare: CompareFiles,
    /// How often they are.
    pub compare_every: Duration,
}

/// Where the watcher compares the files' times and sizes itself, besides
/// what the system reports.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CompareFiles {
    /// In a folder on a network share.
    OnShares,
    /// In any folder.
    Always,
}

impl Default for WatchOptions {
    fn default() -> Self {
        Self {
            quiet: Duration::from_millis(300),
            max_delay: Duration::from_millis(1500),
            check_every: Duration::from_secs(2),
            compare: CompareFiles::OnShares,
            compare_every: Duration::from_secs(60),
        }
    }
}

/// A batch of changes on disk.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Changes {
    /// The changed files and folders relative to the workspace root,
    /// `/`-separated, sorted, each once. It can be empty when the system
    /// lost track of what changed (an overflow), or when the folder itself
    /// went or came back: reload all the same.
    pub files: Vec<String>,
}

/// The folder could not be watched.
#[derive(Debug, thiserror::Error)]
#[error("cannot watch {}: {reason}", path.display())]
pub struct WatchError {
    pub path: PathBuf,
    pub reason: String,
}

/// What the watcher's thread is sent: changed files from the system's
/// watch, or a word from the owner.
enum Message {
    Files(Seen),
    CheckAgain,
    LookNow,
    Stop,
}

/// What the system reported.
#[derive(Debug, Default)]
struct Seen {
    /// The changed files, as [`Changes`] names them.
    files: Vec<String>,
    /// The folders that are new, which the system may not watch yet.
    new_folders: Vec<NewFolder>,
}

/// A folder that is new in the workspace.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
struct NewFolder {
    path: PathBuf,
    /// The same, as the workspace's path.
    name: String,
}

/// The system's watch, shared between the owner (who drops it at once when
/// dropping the watcher) and the thread (which replaces it when the folder
/// comes back).
type SystemWatch = Arc<Mutex<Option<notify::RecommendedWatcher>>>;

/// Watches a workspace folder and everything below it until dropped.
pub struct WorkspaceWatcher {
    system: SystemWatch,
    control: mpsc::Sender<Message>,
    stopped: Arc<AtomicBool>,
}

impl std::fmt::Debug for WorkspaceWatcher {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("WorkspaceWatcher").finish_non_exhaustive()
    }
}

impl WorkspaceWatcher {
    /// Starts watching the folder at `root`. `on_change` is called on a
    /// thread of the watcher's own with each batch of changes; once the
    /// watcher is dropped it is not called again. What changed before this
    /// returns may not be reported: refresh the workspace after it.
    pub fn start(
        root: impl AsRef<Path>,
        options: WatchOptions,
        on_change: impl FnMut(Changes) + Send + 'static,
    ) -> Result<Self, WatchError> {
        let root = root.as_ref().to_path_buf();
        let error = |reason: String| WatchError {
            path: root.clone(),
            reason,
        };
        let (sender, receiver) = mpsc::channel();
        let identity = folder_identity(&root).ok();
        let watch = system_watch(&root, &sender).map_err(error)?;
        let system: SystemWatch = Arc::new(Mutex::new(Some(watch)));
        let stopped = Arc::new(AtomicBool::new(false));
        let compared = compares(&root, options.compare)
            .then(|| Listing::of(&root).ok())
            .flatten();
        let mut thread = WatchThread {
            root: root.clone(),
            options,
            compared,
            system: Arc::clone(&system),
            sender: sender.clone(),
            stopped: Arc::clone(&stopped),
            identity,
            check_again: false,
            look_now: false,
            new_folders: Vec::new(),
            look_again: None,
        };
        thread::Builder::new()
            .name("workspace-watcher".into())
            .spawn(move || thread.run(&receiver, on_change))
            .map_err(|e| error(e.to_string()))?;
        Ok(Self {
            system,
            control: sender,
            stopped,
        })
    }

    /// The owner could not reload the folder (it could not be reached):
    /// at the next check, once the folder is there, it is watched anew and
    /// a notification follows. A system watch that ended without a word
    /// (a network share whose connection dropped) is so replaced.
    pub fn check_again(&self) {
        let _ = self.control.send(Message::CheckAgain);
    }

    /// The user is back at the window: on a network share, the files are
    /// compared now rather than when it is next time to (not again within
    /// [`WatchOptions::check_every`] of the last time). Nothing elsewhere,
    /// where the system reports every change. Returns at once.
    pub fn look_now(&self) {
        let _ = self.control.send(Message::LookNow);
    }
}

impl Drop for WorkspaceWatcher {
    fn drop(&mut self) {
        // This stops a batch already being gathered; the system's watch
        // ends here, the thread at its next message.
        self.stopped.store(true, Ordering::SeqCst);
        let watch = self
            .system
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
        drop(watch);
        let _ = self.control.send(Message::Stop);
    }
}

/// Starts the system's watch on `root`, sending what it sees to `sender`.
fn system_watch(
    root: &Path,
    sender: &mpsc::Sender<Message>,
) -> Result<notify::RecommendedWatcher, String> {
    // Some systems report paths through the canonical form of the root
    // (macOS reports `/private/var` for `/var`).
    let prefixes: Vec<PathBuf> = [Some(root.to_path_buf()), root.canonicalize().ok()]
        .into_iter()
        .flatten()
        .collect();
    let sender = sender.clone();
    let on_event = move |result: notify::Result<notify::Event>| {
        let seen = match result {
            Ok(event) => match relevant_files(&event, &prefixes) {
                Some(files) => Seen {
                    new_folders: new_folders(&event, &prefixes),
                    files,
                },
                None => return,
            },
            // Something changed, but not known which files.
            Err(_) => Seen::default(),
        };
        // The thread is gone only once the watcher is.
        let _ = sender.send(Message::Files(seen));
    };
    // Only the folders that the workspace is read from.
    let config = notify::Config::default().with_follow_symlinks(false);
    let mut watcher =
        notify::RecommendedWatcher::new(on_event, config).map_err(|e| e.to_string())?;
    watcher
        .watch(root, RecursiveMode::Recursive)
        .map_err(|e| e.to_string())?;
    Ok(watcher)
}

/// The watcher's own thread: batches what the system's watch reports, and
/// checks the folder itself.
struct WatchThread {
    root: PathBuf,
    options: WatchOptions,
    system: SystemWatch,
    sender: mpsc::Sender<Message>,
    stopped: Arc<AtomicBool>,
    /// The folder watched (see [`folder_identity`]); `None` while it is
    /// gone.
    identity: Option<FolderIdentity>,
    /// The owner asked for the folder to be watched anew.
    check_again: bool,
    /// The files as last listed, where they are compared.
    compared: Option<Listing>,
    /// The owner asked for the files to be compared now.
    look_now: bool,
    /// The new folders the system may not have watched when they were
    /// reported, each with what it held just before the last report.
    new_folders: Vec<(NewFolder, Listing)>,
    /// When they are looked at again; `None` without any.
    look_again: Option<Instant>,
}

impl WatchThread {
    fn run(&mut self, receiver: &mpsc::Receiver<Message>, mut on_change: impl FnMut(Changes)) {
        let mut next_check = Instant::now() + self.options.check_every;
        let mut last_compare = Instant::now();
        loop {
            let next_compare = last_compare
                + if self.look_now {
                    self.options.check_every
                } else {
                    self.options.compare_every
                };
            let wait = next_check
                .min(next_compare)
                .saturating_duration_since(Instant::now());
            match receiver.recv_timeout(wait) {
                Ok(Message::Files(seen)) => {
                    let Some(seen) = self.gather(receiver, seen) else {
                        return;
                    };
                    let files = self.with_new_folders(seen);
                    if self.stopped.load(Ordering::SeqCst) {
                        return;
                    }
                    on_change(Changes { files });
                }
                Ok(Message::CheckAgain) => self.check_again = true,
                Ok(Message::LookNow) => {
                    self.look_now = true;
                    continue;
                }
                Ok(Message::Stop) | Err(RecvTimeoutError::Disconnected) => return,
                Err(RecvTimeoutError::Timeout) => {}
            }
            if Instant::now() >= next_check {
                next_check = Instant::now() + self.options.check_every;
                if self.folder_changed() {
                    if self.stopped.load(Ordering::SeqCst) {
                        return;
                    }
                    on_change(Changes::default());
                }
                if let Some(files) = self.new_folders_again() {
                    if self.stopped.load(Ordering::SeqCst) {
                        return;
                    }
                    on_change(Changes { files });
                }
            }
            if Instant::now() >= next_compare {
                self.look_now = false;
                let changes = self.compare_files();
                last_compare = Instant::now();
                if let Some(changes) = changes {
                    if self.stopped.load(Ordering::SeqCst) {
                        return;
                    }
                    on_change(changes);
                }
            }
        }
    }

    /// Lists the files again, where they are compared: what differs from
    /// the last listing, if anything. A folder that cannot be listed (gone,
    /// or the share stopped answering halfway) keeps the last listing for
    /// the next time; its going is [`Self::folder_changed`]'s to tell.
    fn compare_files(&mut self) -> Option<Changes> {
        if !compares(&self.root, self.options.compare) {
            self.compared = None;
            return None;
        }
        let now = Listing::of(&self.root).ok()?;
        let files = match &self.compared {
            Some(before) => before.differences(&now),
            // Nothing to compare with: anything may have changed.
            None => {
                self.compared = Some(now);
                return Some(Changes::default());
            }
        };
        self.compared = Some(now);
        (!files.is_empty()).then_some(Changes { files })
    }

    /// Gathers the batch `files` begins, until the folder is quiet or the
    /// batch is due; `None` once the watcher is stopped.
    fn gather(&mut self, receiver: &mpsc::Receiver<Message>, mut seen: Seen) -> Option<Seen> {
        let deadline = Instant::now() + self.options.max_delay;
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                break;
            }
            match receiver.recv_timeout(self.options.quiet.min(left)) {
                Ok(Message::Files(more)) => {
                    seen.files.extend(more.files);
                    seen.new_folders.extend(more.new_folders);
                }
                Ok(Message::CheckAgain) => self.check_again = true,
                Ok(Message::LookNow) => self.look_now = true,
                Ok(Message::Stop) | Err(RecvTimeoutError::Disconnected) => return None,
                Err(RecvTimeoutError::Timeout) => break,
            }
        }
        Some(seen)
    }

    /// The files of a batch about to be reported, with what its new folders
    /// hold by now. They are looked at again after it.
    fn with_new_folders(&mut self, seen: Seen) -> Vec<String> {
        let Seen {
            mut files,
            new_folders,
        } = seen;
        if !new_folders.is_empty() {
            self.look_again = Some(Instant::now() + self.options.check_every);
        }
        let earlier = self.new_folders.drain(..).map(|(folder, _)| folder);
        let mut folders: Vec<NewFolder> = earlier.chain(new_folders).collect();
        folders.sort();
        // One inside another is listed with it.
        folders.dedup_by(|inner, outer| inner.path.starts_with(&outer.path));
        for folder in folders {
            // Gone again, which the system reports, or not to be read.
            let Ok(listing) = Listing::of(&folder.path) else {
                continue;
            };
            files.extend(listing.paths().map(|path| folder.holding(path)));
            self.new_folders.push((folder, listing));
        }
        files.sort();
        files.dedup();
        files
    }

    /// Once it is time to look at the new folders again: what changed in
    /// them since the last report, if anything. The system should watch them by
    /// now.
    fn new_folders_again(&mut self) -> Option<Vec<String>> {
        self.look_again.take_if(|at| *at <= Instant::now())?;
        let mut files = Vec::new();
        for (folder, before) in self.new_folders.drain(..) {
            if let Ok(now) = Listing::of(&folder.path) {
                let changed = before.differences(&now);
                files.extend(changed.iter().map(|path| folder.holding(path)));
            }
        }
        files.sort();
        (!files.is_empty()).then_some(files)
    }

    /// Checks the folder: whether it went, or came back (or another stands
    /// at its path, or the owner asked) and is now watched anew. Either is
    /// worth a notification.
    fn folder_changed(&mut self) -> bool {
        let Ok(identity) = folder_identity(&self.root) else {
            // Gone (or unreadable): the system's watch is of no use now.
            let was_watched = self.identity.take().is_some();
            self.system
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .take();
            return was_watched;
        };
        let watched = self
            .system
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .is_some();
        if watched && self.identity == Some(identity) && !self.check_again {
            return false;
        }
        // The old watch first, so its events cannot mix with the new one's.
        self.system
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
        let Ok(watch) = system_watch(&self.root, &self.sender) else {
            // Tried again at the next check.
            self.identity = None;
            return false;
        };
        let mut system = self.system.lock().unwrap_or_else(PoisonError::into_inner);
        if self.stopped.load(Ordering::SeqCst) {
            return false;
        }
        *system = Some(watch);
        self.identity = Some(identity);
        self.check_again = false;
        true
    }
}

impl NewFolder {
    /// The workspace's path of `path`, which is relative to the folder.
    fn holding(&self, path: &str) -> String {
        format!("{}/{path}", self.name)
    }
}

/// Whether the files of the folder `root` are compared.
fn compares(root: &Path, compare: CompareFiles) -> bool {
    match compare {
        CompareFiles::Always => true,
        CompareFiles::OnShares => share::is_on_share(root),
    }
}

/// The files and folders of a workspace folder, as the workspace's paths,
/// each with what tells a changed file.
#[derive(Debug, Default)]
struct Listing(BTreeMap<String, Stamp>);

/// What a file's change shows in, without reading it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Stamp {
    /// A folder: only that it is there. Its files say the rest.
    Folder,
    File {
        modified: Option<SystemTime>,
        size: u64,
        /// When the file itself, its times included, last changed: set by
        /// the server, so a copy that keeps the old time shows too.
        #[cfg(unix)]
        changed: (i64, i64),
    },
}

impl Stamp {
    fn of(metadata: &std::fs::Metadata) -> Self {
        if metadata.is_dir() {
            return Self::Folder;
        }
        #[cfg(unix)]
        use std::os::unix::fs::MetadataExt;
        Self::File {
            modified: metadata.modified().ok(),
            size: metadata.len(),
            #[cfg(unix)]
            changed: (metadata.ctime(), metadata.ctime_nsec()),
        }
    }
}

impl Listing {
    /// Lists the folder `root` and everything below it: hidden entries left
    /// out and symlinked folders not followed, as the workspace reads it.
    /// What went meanwhile, or may not be read, is left out; any other
    /// failure fails the whole, so that a share that stopped answering is
    /// not taken for files that were deleted.
    fn of(root: &Path) -> io::Result<Self> {
        let mut listing = Self::default();
        listing.add(root, "", std::fs::read_dir(root)?)?;
        Ok(listing)
    }

    fn add(&mut self, folder: &Path, inside: &str, entries: std::fs::ReadDir) -> io::Result<()> {
        let left_out = |error: &io::Error| {
            matches!(
                error.kind(),
                io::ErrorKind::NotFound | io::ErrorKind::PermissionDenied
            )
        };
        for entry in entries {
            let entry = entry?;
            let name = entry.file_name();
            let name = name.to_string_lossy();
            if name.starts_with('.') {
                continue;
            }
            let path = folder.join(entry.file_name());
            let linked = entry.file_type()?.is_symlink();
            let metadata = if linked {
                plain_file::metadata(&path)
            } else {
                entry.metadata()
            };
            let stamp = match metadata {
                Ok(metadata) => Stamp::of(&metadata),
                // A link that leads nowhere, round in a circle or where this
                // computer may not follow says nothing of the share.
                Err(error) if linked || left_out(&error) => continue,
                Err(error) => return Err(error),
            };
            let shown = if inside.is_empty() {
                name.into_owned()
            } else {
                format!("{inside}/{name}")
            };
            if stamp == Stamp::Folder && !linked && shown.matches('/').count() < MOST_FOLDER_LEVELS
            {
                match std::fs::read_dir(&path) {
                    Ok(entries) => self.add(&path, &shown, entries)?,
                    Err(error) if left_out(&error) => {}
                    Err(error) => return Err(error),
                }
            }
            self.0.insert(shown, stamp);
        }
        Ok(())
    }

    /// Everything listed, relative to the folder.
    fn paths(&self) -> impl Iterator<Item = &str> {
        self.0.keys().map(String::as_str)
    }

    /// The paths that are new, gone or changed in `after`, sorted.
    fn differences(&self, after: &Self) -> Vec<String> {
        let changed = after
            .0
            .iter()
            .filter(|(path, stamp)| self.0.get(*path) != Some(*stamp));
        let gone = self
            .0
            .iter()
            .filter(|(path, _)| !after.0.contains_key(*path));
        let mut files: Vec<String> = changed.chain(gone).map(|(path, _)| path.clone()).collect();
        files.sort();
        files
    }
}

/// What tells one folder from another made at the same path: the device and
/// the file's number on it.
type FolderIdentity = (u64, u64);

#[cfg(unix)]
fn folder_identity(path: &Path) -> io::Result<FolderIdentity> {
    use std::os::unix::fs::MetadataExt;
    let metadata = std::fs::metadata(path)?;
    if !metadata.is_dir() {
        return Err(io::Error::other("not a folder"));
    }
    Ok((metadata.dev(), metadata.ino()))
}

#[cfg(windows)]
fn folder_identity(path: &Path) -> io::Result<FolderIdentity> {
    use std::os::windows::fs::OpenOptionsExt;
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Storage::FileSystem::{
        GetFileInformationByHandle, BY_HANDLE_FILE_INFORMATION, FILE_ATTRIBUTE_DIRECTORY,
        FILE_FLAG_BACKUP_SEMANTICS,
    };
    // A folder opens only with backup semantics; the default sharing lets
    // it be renamed and deleted meanwhile.
    let folder = std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS)
        .open(path)?;
    // SAFETY: the structure is plain data, filled in by the call; the
    // handle is open for as long as `folder` lives.
    let mut info: BY_HANDLE_FILE_INFORMATION = unsafe { std::mem::zeroed() };
    if unsafe { GetFileInformationByHandle(folder.as_raw_handle(), &mut info) } == 0 {
        return Err(io::Error::last_os_error());
    }
    if info.dwFileAttributes & FILE_ATTRIBUTE_DIRECTORY == 0 {
        return Err(io::Error::other("not a folder"));
    }
    let index = (u64::from(info.nFileIndexHigh) << 32) | u64::from(info.nFileIndexLow);
    Ok((u64::from(info.dwVolumeSerialNumber), index))
}

#[cfg(not(any(unix, windows)))]
fn folder_identity(path: &Path) -> io::Result<FolderIdentity> {
    // No file numbers: only whether the folder is there.
    if std::fs::metadata(path)?.is_dir() {
        Ok((0, 0))
    } else {
        Err(io::Error::other("not a folder"))
    }
}

/// Whether `path` is a folder, or a link to one.
fn is_folder(path: &Path) -> bool {
    plain_file::metadata(path).is_ok_and(|there| there.is_dir())
}

/// The workspace files an event is about, or `None` if it does not concern
/// the workspace (reads, hidden entries).
fn relevant_files(event: &notify::Event, prefixes: &[PathBuf]) -> Option<Vec<String>> {
    if matches!(event.kind, EventKind::Access(_)) {
        // Reading files, as a reload does, changes nothing.
        return None;
    }
    if event.need_rescan() {
        return Some(Vec::new());
    }
    // Windows reports a folder as modified when its timestamps catch up
    // with a change inside it, sometimes only once a reload reads it. The
    // change inside is reported by itself; renames are not affected.
    let folder_touched = matches!(
        event.kind,
        EventKind::Modify(kind) if !matches!(kind, notify::event::ModifyKind::Name(_))
    );
    let files: Vec<String> = event
        .paths
        .iter()
        .filter(|path| !(folder_touched && is_folder(path)))
        .filter_map(|path| relative(path, prefixes))
        .collect();
    (!files.is_empty()).then_some(files)
}

/// The folders an event reports as new: made, or moved here. What each holds
/// counts as changed too (a pull that adds a folder of hosts): some systems
/// (Linux) watch it only once they have reported it.
fn new_folders(event: &notify::Event, prefixes: &[PathBuf]) -> Vec<NewFolder> {
    if !matches!(
        event.kind,
        EventKind::Create(_) | EventKind::Modify(notify::event::ModifyKind::Name(_))
    ) {
        return Vec::new();
    }
    let folders = event.paths.iter().filter(|path| {
        // A link to one is not followed.
        std::fs::symlink_metadata(path).is_ok_and(|metadata| metadata.is_dir())
    });
    folders
        .filter_map(|path| {
            Some(NewFolder {
                path: path.clone(),
                name: relative(path, prefixes)?,
            })
        })
        .collect()
}

/// `path` relative to the root, `/`-separated; `None` for the root itself
/// and for anything hidden.
fn relative(path: &Path, prefixes: &[PathBuf]) -> Option<String> {
    let inside = prefixes
        .iter()
        .find_map(|prefix| path.strip_prefix(prefix).ok())
        .unwrap_or(path);
    let mut names = Vec::new();
    for component in inside.components() {
        if let Component::Normal(name) = component {
            let name = name.to_string_lossy();
            if name.starts_with('.') {
                return None;
            }
            names.push(name.into_owned());
        }
    }
    (!names.is_empty()).then(|| names.join("/"))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What the comparison alone says, with no system's watch beside it.
    #[test]
    fn comparing_two_listings_names_what_is_new_changed_and_gone() {
        let root = tempfile::TempDir::new().unwrap();
        let path = |file: &str| root.path().join(file);
        std::fs::create_dir_all(path("Core")).unwrap();
        std::fs::create_dir(path(".git")).unwrap();
        for file in ["Core/r1.yaml", "Core/r2.yaml", "Core/r3.yaml", ".git/HEAD"] {
            std::fs::write(path(file), "a").unwrap();
        }
        let before = Listing::of(root.path()).unwrap();
        assert!(before
            .differences(&Listing::of(root.path()).unwrap())
            .is_empty());

        std::fs::write(path("Core/r1.yaml"), "longer").unwrap();
        std::fs::remove_file(path("Core/r2.yaml")).unwrap();
        std::fs::create_dir(path("Edge")).unwrap();
        std::fs::write(path("Edge/e1.yaml"), "a").unwrap();
        std::fs::write(path(".git/HEAD"), "longer").unwrap();

        assert_eq!(
            before.differences(&Listing::of(root.path()).unwrap()),
            ["Core/r1.yaml", "Core/r2.yaml", "Edge", "Edge/e1.yaml"]
        );
    }

    /// One bad link does not end the comparing of all the rest.
    #[cfg(unix)]
    #[test]
    fn a_link_that_cannot_be_followed_is_left_out_of_a_listing() {
        let root = tempfile::TempDir::new().unwrap();
        std::fs::write(root.path().join("r1.yaml"), "a").unwrap();
        for (link, to) in [("loop.yaml", "loop.yaml"), ("gone.yaml", "nowhere")] {
            std::os::unix::fs::symlink(to, root.path().join(link)).unwrap();
        }

        let listing = Listing::of(root.path()).unwrap();

        assert_eq!(listing.0.keys().collect::<Vec<_>>(), ["r1.yaml"]);
    }

    /// A watch thread on a folder, sent only what a test sends it: the
    /// system's watch it has is of another folder, where nothing happens.
    struct Alone {
        root: tempfile::TempDir,
        _elsewhere: tempfile::TempDir,
        sender: mpsc::Sender<Message>,
        changes: mpsc::Receiver<Changes>,
    }

    impl Alone {
        fn start(options: WatchOptions) -> Self {
            let [root, elsewhere] = [(); 2].map(|()| tempfile::TempDir::new().unwrap());
            let (sender, receiver) = mpsc::channel();
            let watch = system_watch(elsewhere.path(), &sender).unwrap();
            let mut thread = WatchThread {
                root: root.path().to_path_buf(),
                options,
                system: Arc::new(Mutex::new(Some(watch))),
                sender: sender.clone(),
                stopped: Arc::default(),
                identity: folder_identity(root.path()).ok(),
                check_again: false,
                compared: None,
                look_now: false,
                new_folders: Vec::new(),
                look_again: None,
            };
            let (changed, changes) = mpsc::channel();
            thread::spawn(move || {
                thread.run(&receiver, |change| {
                    let _ = changed.send(change);
                });
            });
            Self {
                root,
                _elsewhere: elsewhere,
                sender,
                changes,
            }
        }

        fn write(&self, file: &str) {
            std::fs::write(self.root.path().join(file), "a").unwrap();
        }

        /// The system reports the folder `name` as made.
        fn made(&self, name: &str) {
            let event = notify::Event::new(EventKind::Create(notify::event::CreateKind::Folder))
                .add_path(self.root.path().join(name));
            let prefixes = [self.root.path().to_path_buf()];
            let seen = Seen {
                files: relevant_files(&event, &prefixes).unwrap(),
                new_folders: new_folders(&event, &prefixes),
            };
            self.sender.send(Message::Files(seen)).unwrap();
        }

        fn next(&self) -> Vec<String> {
            let wait = Duration::from_secs(30);
            self.changes.recv_timeout(wait).expect("a report").files
        }
    }

    impl Drop for Alone {
        fn drop(&mut self) {
            let _ = self.sender.send(Message::Stop);
        }
    }

    /// Not through the system, as what it reports by itself of a new
    /// folder's files depends on when it starts to watch the folder (#255).
    #[test]
    fn a_new_folder_is_reported_with_everything_in_it() {
        let watch = Alone::start(WatchOptions {
            quiet: Duration::from_secs(1),
            max_delay: Duration::from_secs(10),
            ..WatchOptions::default()
        });
        let folder = watch.root.path().join("Pulled");
        std::fs::create_dir_all(folder.join("Core")).unwrap();
        std::fs::create_dir(folder.join(".git")).unwrap();
        for file in ["r1.yaml", "Core/r2.yaml", ".git/HEAD"] {
            watch.write(&format!("Pulled/{file}"));
        }

        watch.made("Pulled/Core");
        watch.made("Pulled");

        assert_eq!(
            watch.next(),
            [
                "Pulled",
                "Pulled/Core",
                "Pulled/Core/r2.yaml",
                "Pulled/r1.yaml"
            ]
        );
    }

    #[test]
    fn a_file_written_before_the_system_watches_a_new_folder_is_reported() {
        let check_every = Duration::from_secs(2);
        let watch = Alone::start(WatchOptions {
            quiet: Duration::from_millis(20),
            check_every,
            ..WatchOptions::default()
        });
        std::fs::create_dir(watch.root.path().join("Pulled")).unwrap();
        watch.made("Pulled");
        assert_eq!(watch.next(), ["Pulled"]);

        // The owner has read the folder by now, and the system says nothing.
        watch.write("Pulled/r1.yaml");

        assert_eq!(watch.next(), ["Pulled/r1.yaml"]);
        // Once: from here on the system watches it.
        watch.write("Pulled/r2.yaml");
        assert_eq!(
            watch.changes.recv_timeout(check_every * 5 / 2),
            Err(RecvTimeoutError::Timeout)
        );
    }
}
