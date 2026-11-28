//! The app's former identifier (#185), and the one-time move of what was
//! kept under it.
//!
//! Up to 0.8.1 the app's identifier was [`FORMER_IDENTIFIER`]: its data
//! folders were named after it (on Windows `%APPDATA%\<identifier>` and
//! `%LOCALAPPDATA%\<identifier>`, elsewhere one folder) and so were its
//! Windows Credential Manager entries (`<identifier>:...` and
//! `<identifier>.secret:...`). The identifier is now the shell's
//! (`tauri.conf.json`, given to the core as a [`KeychainStore`] prefix and
//! as the folders it names); [`take_over`], run at start before
//! [`settle`](super::settle) and before anything reads the data, moves
//! what is under the former name to the current one:
//!
//! 1. The keychain entries are copied, each written under the current
//!    name and read back; the former ones stay for now.
//! 2. Each entry of each former folder (a file or a folder: the vault,
//!    `known_hosts`, preferences, state, logs, job results, config
//!    history, the Python environment, WebView2's folder) is renamed into
//!    the current folder, beside it on the same drive: whole or not at
//!    all. The current folders are made with the former ones'
//!    permissions first (Linux: the user's alone).
//! 3. The **commit**: once the former folders hold nothing, the current
//!    name is the data. The former keychain entries whose copy reads the
//!    same are removed, the Python choice is pointed at the moved
//!    environment, and each former folder is replaced by a short text
//!    file of the same name ([`stub_text`]) that says where the data went:
//!    an older version started afterwards cannot make a folder there, so
//!    it never begins again with no settings, logins and host keys.
//!
//! A marker, [`MARKER`] in the current local folder, is written (and
//! synced) before step 1 and removed after step 3: a start that finds it
//! goes on with the move where it was cut short, whatever cut it. A move
//! that fails before the commit (a file held open, a full keychain) is
//! undone: the moved entries renamed back, the copied keychain entries
//! removed, and the start uses the former name, saying so ([`Notice`]);
//! a later start tries again.
//!
//! The move waits for any other copy of this version deciding (the
//! [`MOVING_LOCK`] of the current local folder) and does not start while
//! a copy of an older version runs on the former folders (it holds the
//! [`RUNNING_LOCK`] of the former local folder, as every version since
//! 0.5.0 does on Windows); that start uses the former name.
//!
//! When the current name holds data already (an older version was run
//! after the move and the file in its place had been removed, or a copy
//! was put back), nothing is moved: the current name is used, and what is
//! under the former one is reported at every start, never merged.

use std::fs::{self, File};
use std::io;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use crate::credentials::{CopiedEntries, KeychainStore};
use crate::python::{PythonChoice, ENVIRONMENT_FOLDER};

use super::{Notice, NoticeKind, MOVING_LOCK, RUNNING_LOCK};

/// The app's identifier up to 0.8.1: the name of its data folders and the
/// prefix of its keychain entries.
pub const FORMER_IDENTIFIER: &str = "dev.enodix.app";

/// In the current local folder while a move from the former name is under
/// way.
pub const MARKER: &str = ".identifier-moving";

/// WebView2's own folder in the local folder: a cache of the interface
/// (which keeps nothing in it), not the user's data.
pub const WEBVIEW_FOLDER: &str = "EBWebView";

/// What [`Notice::what`] says for the move of the name.
pub const FOLDERS: &str = "data folders";
pub const KEYCHAIN: &str = "keychain";

/// One name's two data folders: the settings folder and the local one (the
/// same folder outside Windows).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NameFolders {
    pub settings: PathBuf,
    pub local: PathBuf,
}

impl NameFolders {
    /// The folders `identifier` names under the system's folders for
    /// settings and local data.
    pub fn named(settings_parent: &Path, local_parent: &Path, identifier: &str) -> Self {
        Self {
            settings: settings_parent.join(identifier),
            local: local_parent.join(identifier),
        }
    }

    /// The pairs of folders, the local one left out when it is the
    /// settings folder.
    fn each(&self) -> Vec<(&'static str, &Path)> {
        if self.settings == self.local {
            vec![("settings", &self.settings)]
        } else {
            vec![("settings", &self.settings), ("local", &self.local)]
        }
    }
}

/// Which name the data is under for this start.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NameInUse {
    Current,
    Former,
}

/// Where a move from the former name stands (for a watcher; the tests stop
/// the process at each of them).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NameStep {
    /// The marker is written: the move is under way.
    Started,
    /// The keychain entries are copied and read back.
    CopiedEntries,
    /// One entry of a former folder is renamed into the current one.
    Moved { folder: &'static str, entry: String },
    /// The former folders hold nothing: the current name is the data.
    Committed,
    /// The former keychain entries are removed.
    RemovedEntries,
    /// The former folders are replaced with the file that says where the
    /// data went.
    LeftNote,
}

/// What [`take_over`] needs.
pub struct Takeover<'a> {
    pub former: NameFolders,
    pub current: NameFolders,
    /// The keychain under the former name and under the current one, where
    /// the system has one.
    pub keychains: Option<(KeychainStore, KeychainStore)>,
    /// The app's name and version, for the file left in place of a former
    /// folder.
    pub product: &'a str,
    pub version: &'a str,
    pub watch: &'a mut dyn FnMut(&NameStep),
}

/// What a start found. Keep it until [`settle`](super::settle) has run on
/// the folders in use: when they are the former ones, it holds the current
/// folder's moving lock so that no other copy moves them in between.
#[derive(Debug)]
pub struct TakenOver {
    pub in_use: NameInUse,
    /// Whether this start moved the data (or finished a move).
    pub moved: bool,
    pub notices: Vec<Notice>,
    _holding: Option<File>,
}

impl TakenOver {
    fn with(in_use: NameInUse, moved: bool, notices: Vec<Notice>) -> Self {
        Self {
            in_use,
            moved,
            notices,
            _holding: None,
        }
    }
}

/// Moves what is under the former name to the current one (module
/// documentation) and says which name this start uses.
pub fn take_over(options: Takeover<'_>) -> TakenOver {
    let Takeover {
        former,
        current,
        keychains,
        product,
        version,
        watch,
    } = options;
    let mut notices = Vec::new();
    let moving = match fs::create_dir_all(&current.local)
        .and_then(|()| open_lock(&current.local.join(MOVING_LOCK)))
        .and_then(|lock| lock.lock().map(|()| lock))
    {
        Ok(lock) => lock,
        Err(error) => {
            // Without the lock nothing is moved; the data is used where
            // it is found.
            let in_use = name_in_use(&former, &current);
            if in_use == NameInUse::Former {
                notices.push(not_moved(
                    &former,
                    &current,
                    &format!("{} cannot be used ({error})", current.local.display()),
                ));
            }
            return TakenOver::with(in_use, false, notices);
        }
    };
    let marker = current.local.join(MARKER);
    let resuming = present(&marker);
    // Older copies starting meanwhile wait for these until the move is over.
    let mut held = Vec::new();
    if !resuming {
        let former_keychain = keychains
            .as_ref()
            .map(|(former, _)| entries_of(former))
            .unwrap_or(Ok(0));
        let former_has_data = former.each().iter().any(|(_, folder)| holds_data(folder));
        let former_keychain = match former_keychain {
            Ok(count) => count,
            Err(error) => {
                if former_has_data {
                    notices.push(not_moved(
                        &former,
                        &current,
                        &format!("the keychain cannot be read ({error})"),
                    ));
                    return fall_back(moving, notices);
                }
                0
            }
        };
        if !former_has_data && former_keychain == 0 {
            return TakenOver::with(NameInUse::Current, false, notices);
        }
        let current_keychain = keychains
            .as_ref()
            .map(|(_, current)| entries_of(current).unwrap_or(0))
            .unwrap_or(0);
        if current.each().iter().any(|(_, folder)| holds_data(folder)) || current_keychain > 0 {
            notices.push(both_hold(&former, &current, former_has_data));
            return TakenOver::with(NameInUse::Current, false, notices);
        }
        match alone(&former) {
            Ok(locks) => held = locks,
            Err(reason) => {
                notices.push(Notice {
                    what: FOLDERS,
                    kind: NoticeKind::OtherCopyRunning,
                    message: format!(
                        "the data stays in {} for now: {reason}; it moves to {} at a start \
                         while none runs",
                        shown(&former),
                        shown(&current)
                    ),
                });
                return fall_back(moving, notices);
            }
        }
        if let Err(error) = write_marker(&marker) {
            notices.push(not_moved(
                &former,
                &current,
                &format!("{} could not be written ({error})", marker.display()),
            ));
            return fall_back(moving, notices);
        }
        watch(&NameStep::Started);
    }
    let copied = match move_all(&former, &current, keychains.as_ref(), watch) {
        Ok(copied) => copied,
        Err(reason) => {
            drop(held);
            let undone = undo(&former, &current, keychains.as_ref());
            match undone.and_then(|()| fs::remove_file(&marker).map_err(|e| e.to_string())) {
                Ok(()) => {
                    notices.push(not_moved(&former, &current, &reason));
                    return fall_back(moving, notices);
                }
                Err(undo_error) => {
                    // Part of it moved and cannot go back: the current name
                    // is used, and the next start goes on with the move.
                    notices.push(Notice {
                        what: FOLDERS,
                        kind: NoticeKind::NotMoved,
                        message: format!(
                            "the move of the data from {} to {} stopped half-way ({reason}) \
                             and could not be undone ({undo_error}); what is still in the \
                             first is moved at the next start: close the program that holds \
                             it, then start the app again",
                            shown(&former),
                            shown(&current)
                        ),
                    });
                    return TakenOver::with(NameInUse::Current, true, notices);
                }
            }
        }
    };
    drop(held);
    watch(&NameStep::Committed);
    point_choice_at_moved_environment(&former, &current);
    let mut finished = true;
    if let Some((former_keychain, current_keychain)) = &keychains {
        match current_keychain.remove_copied_from(former_keychain) {
            Ok(_) => watch(&NameStep::RemovedEntries),
            Err(error) => {
                finished = false;
                notices.push(left_behind(
                    KEYCHAIN,
                    &format!(
                        "the saved logins were copied under the name {}, but those under {} \
                         could not be removed ({error}); it is tried again at the next start",
                        current_keychain.prefix(),
                        former_keychain.prefix()
                    ),
                ));
            }
        }
    }
    for name in copied.kept.iter().chain(&copied.unreadable) {
        notices.push(left_behind(
            KEYCHAIN,
            &format!(
                "the Windows credential {name} was left as it is: it is not one the app can \
                 move, or one under the new name holds another value; look at it in Credential \
                 Manager"
            ),
        ));
    }
    let note = stub_text(product, version, &current);
    for ((_, from), (_, _)) in former.each().into_iter().zip(current.each()) {
        if let Err(error) = leave_note(from, &note) {
            finished = false;
            notices.push(left_behind(
                FOLDERS,
                &format!(
                    "the data moved to {}, but {} could not be replaced with a note ({error}); \
                     it is tried again at the next start",
                    shown(&current),
                    from.display()
                ),
            ));
        }
    }
    if finished {
        watch(&NameStep::LeftNote);
        let _ = fs::remove_file(&marker);
    }
    drop(moving);
    TakenOver::with(NameInUse::Current, true, notices)
}

/// Which name holds the data, looking only (`enodix-cli`, which never
/// moves it): the former one while it holds data, no move is under way and
/// the current one holds none.
pub fn name_in_use(former: &NameFolders, current: &NameFolders) -> NameInUse {
    let former_has_data = former.each().iter().any(|(_, folder)| holds_data(folder));
    let current_has_data = current.each().iter().any(|(_, folder)| holds_data(folder));
    if former_has_data && !current_has_data && !present(&current.local.join(MARKER)) {
        NameInUse::Former
    } else {
        NameInUse::Current
    }
}

/// The words of the file left where a former folder was.
pub fn stub_text(product: &str, version: &str, current: &NameFolders) -> String {
    let folders = current
        .each()
        .iter()
        .map(|(_, folder)| folder.display().to_string())
        .collect::<Vec<_>>()
        .join(" and ");
    format!(
        "{product} {version} moved the data that was in the folder of this name to {folders} \
         (and its saved logins to the new name in the system's keychain).\n\n\
         This file stands in the folder's place so that an older version of {product}, started \
         by mistake, does not begin again with no settings, saved logins or trusted host keys: \
         it cannot use this place. Use {product} {version} or later.\n\n\
         Remove this file only once no older version of {product} is used.\n"
    )
}

/// Steps 1 and 2: the keychain copied, every entry of the former folders
/// renamed into the current ones. `Err` with why, before the commit.
fn move_all(
    former: &NameFolders,
    current: &NameFolders,
    keychains: Option<&(KeychainStore, KeychainStore)>,
    watch: &mut dyn FnMut(&NameStep),
) -> Result<CopiedEntries, String> {
    let mut copied = CopiedEntries::default();
    if let Some((former_keychain, current_keychain)) = keychains {
        copied = current_keychain
            .copy_entries_from(former_keychain)
            .map_err(|error| format!("the saved logins could not be copied ({error})"))?;
        watch(&NameStep::CopiedEntries);
    }
    for ((label, from), (_, to)) in former.each().into_iter().zip(current.each()) {
        let Ok(meta) = fs::symlink_metadata(from) else {
            continue;
        };
        if !meta.is_dir() {
            // The note of an earlier move: nothing here.
            continue;
        }
        fs::create_dir_all(to)
            .and_then(|()| fs::set_permissions(to, owners_too(meta.permissions())))
            .map_err(|error| format!("{} cannot be made ({error})", to.display()))?;
        let entries = fs::read_dir(from)
            .map_err(|error| format!("{} cannot be read ({error})", from.display()))?;
        for entry in entries {
            let entry =
                entry.map_err(|error| format!("{} cannot be read ({error})", from.display()))?;
            let name = entry.file_name();
            if is_lock(&name) {
                continue;
            }
            let target = to.join(&name);
            if present(&target) {
                if name == WEBVIEW_FOLDER {
                    // Made by a start that used the former name: a cache.
                    remove_all(&target)
                        .map_err(|error| format!("{} is in the way ({error})", target.display()))?;
                } else {
                    return Err(format!(
                        "{} is there already, and {} was not moved over it",
                        target.display(),
                        entry.path().display()
                    ));
                }
            }
            fs::rename(entry.path(), &target).map_err(|error| {
                format!(
                    "{} could not be moved to {} ({error})",
                    entry.path().display(),
                    to.display()
                )
            })?;
            watch(&NameStep::Moved {
                folder: label,
                entry: name.to_string_lossy().into_owned(),
            });
        }
    }
    Ok(copied)
}

/// A former folder's permissions for the current one, which the app must
/// be able to write itself (its marker, its locks, an undo): the owner's
/// read, write and search always kept; the rest (Linux: nobody else's,
/// 0700) as the former folder had it.
fn owners_too(permissions: fs::Permissions) -> fs::Permissions {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::Permissions::from_mode(permissions.mode() & 0o7777 | 0o700)
    }
    #[cfg(not(unix))]
    {
        // Windows: the read-only flag, which a folder ignores anyway.
        let mut permissions = permissions;
        #[allow(clippy::permissions_set_readonly_false)]
        permissions.set_readonly(false);
        permissions
    }
}

/// Undoes [`move_all`]: every entry of the current folders (all of them the
/// former name's: the current name held no data when the move began)
/// renamed back, and the keychain copies removed.
fn undo(
    former: &NameFolders,
    current: &NameFolders,
    keychains: Option<&(KeychainStore, KeychainStore)>,
) -> Result<(), String> {
    let mut failed = None;
    for ((_, from), (_, to)) in former.each().into_iter().zip(current.each()) {
        let Ok(entries) = fs::read_dir(to) else {
            continue;
        };
        for entry in entries.flatten() {
            let name = entry.file_name();
            if is_lock(&name) || name == MARKER {
                continue;
            }
            if let Err(error) =
                fs::create_dir_all(from).and_then(|()| fs::rename(entry.path(), from.join(&name)))
            {
                failed.get_or_insert(format!(
                    "{} could not be moved back ({error})",
                    entry.path().display()
                ));
            }
        }
    }
    if let Some((former_keychain, current_keychain)) = keychains {
        if let Err(error) = current_keychain.remove_copies_of(former_keychain) {
            failed.get_or_insert(format!(
                "the copies of the saved logins could not be removed ({error})"
            ));
        }
    }
    failed.map_or(Ok(()), Err)
}

/// Replaces the emptied former folder `folder` with the note (already a
/// file: left as it is).
fn leave_note(folder: &Path, note: &str) -> io::Result<()> {
    match fs::symlink_metadata(folder) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => return Err(error),
        Ok(meta) if !meta.is_dir() => return Ok(()),
        Ok(_) => {
            for lock in [MOVING_LOCK, RUNNING_LOCK] {
                match fs::remove_file(folder.join(lock)) {
                    Err(error) if error.kind() != io::ErrorKind::NotFound => return Err(error),
                    _ => {}
                }
            }
            fs::remove_dir(folder)?;
        }
    }
    let mut temporary = folder.as_os_str().to_owned();
    temporary.push(".note");
    let temporary = PathBuf::from(temporary);
    let mut file = File::create(&temporary)?;
    io::Write::write_all(&mut file, note.as_bytes())?;
    file.sync_all()?;
    drop(file);
    fs::rename(&temporary, folder)
}

/// Whether no copy of an older version runs on the former folders: their
/// moving and running locks are free (tried for a moment: a copy that is
/// just ending holds them a little longer). Returns them held: an older
/// copy that starts meanwhile waits on the moving one.
fn alone(former: &NameFolders) -> Result<Vec<File>, String> {
    let mut held = Vec::new();
    let other = "a copy of an older version of the app is running";
    for name in [MOVING_LOCK, RUNNING_LOCK] {
        let path = former.local.join(name);
        if !present(&path) {
            continue;
        }
        let lock = open_lock(&path).map_err(|error| format!("{} ({error})", path.display()))?;
        let deadline = Instant::now() + Duration::from_secs(1);
        loop {
            match lock.try_lock() {
                Ok(()) => {
                    held.push(lock);
                    break;
                }
                Err(fs::TryLockError::WouldBlock) if Instant::now() < deadline => {
                    std::thread::sleep(Duration::from_millis(50));
                }
                Err(fs::TryLockError::WouldBlock) => return Err(other.into()),
                Err(fs::TryLockError::Error(error)) => {
                    return Err(format!("{} ({error})", path.display()))
                }
            }
        }
    }
    Ok(held)
}

fn fall_back(moving: File, notices: Vec<Notice>) -> TakenOver {
    TakenOver {
        in_use: NameInUse::Former,
        moved: false,
        notices,
        _holding: Some(moving),
    }
}

/// Points the Python choice at the environment in the current folder when
/// it named one under a former folder.
fn point_choice_at_moved_environment(former: &NameFolders, current: &NameFolders) {
    let Some(choice) = PythonChoice::load(&current.settings) else {
        return;
    };
    for ((_, from), (_, to)) in former.each().into_iter().zip(current.each()) {
        let Ok(inside) = choice.interpreter.strip_prefix(from) else {
            continue;
        };
        if !inside.starts_with(ENVIRONMENT_FOLDER) {
            continue;
        }
        let pointed = PythonChoice {
            interpreter: to.join(inside),
            ..choice
        };
        if let Err(error) = pointed.save(&current.settings) {
            eprintln!("the Python choice still names the environment's old folder: {error}");
        }
        return;
    }
}

fn not_moved(former: &NameFolders, current: &NameFolders, reason: &str) -> Notice {
    Notice {
        what: FOLDERS,
        kind: NoticeKind::NotMoved,
        message: format!(
            "the data in {} could not be moved to {}: {reason}. Nothing was lost: the app uses \
             it where it is and tries again at its next start",
            shown(former),
            shown(current)
        ),
    }
}

fn both_hold(former: &NameFolders, current: &NameFolders, folders: bool) -> Notice {
    let what = if folders {
        format!("{} holds data", shown(former))
    } else {
        "the keychain holds saved logins under the former name".into()
    };
    Notice {
        what: FOLDERS,
        kind: NoticeKind::BothHold,
        message: format!(
            "{what} (an older version of the app was run after the data moved?), and {} holds \
             data already, which the app uses; nothing of either was changed: look in the first \
             for anything you need, then remove it",
            shown(current)
        ),
    }
}

fn left_behind(what: &'static str, message: &str) -> Notice {
    Notice {
        what,
        kind: NoticeKind::LeftBehind,
        message: message.into(),
    }
}

/// The folders, as the user reads them.
fn shown(folders: &NameFolders) -> String {
    folders
        .each()
        .iter()
        .map(|(_, folder)| folder.display().to_string())
        .collect::<Vec<_>>()
        .join(" and ")
}

fn entries_of(keychain: &KeychainStore) -> Result<usize, crate::credentials::StoreError> {
    keychain
        .count_all()
        .map(|found| found.profiles + found.secrets)
}

fn is_lock(name: &std::ffi::OsStr) -> bool {
    name == MOVING_LOCK || name == RUNNING_LOCK
}

/// Whether `folder` is a folder holding the user's data: anything but the
/// locks, the marker and WebView2's cache.
fn holds_data(folder: &Path) -> bool {
    let Ok(entries) = fs::read_dir(folder) else {
        return false;
    };
    entries.flatten().any(|entry| {
        let name = entry.file_name();
        !is_lock(&name) && name != MARKER && name != WEBVIEW_FOLDER
    })
}

fn present(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok()
}

fn remove_all(path: &Path) -> io::Result<()> {
    match fs::symlink_metadata(path) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error),
        Ok(meta) if meta.is_dir() => fs::remove_dir_all(path),
        Ok(_) => fs::remove_file(path),
    }
}

fn open_lock(path: &Path) -> io::Result<File> {
    fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(path)
}

fn write_marker(path: &Path) -> io::Result<()> {
    File::create(path)?.sync_all()
}
