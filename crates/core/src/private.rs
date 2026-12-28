//! Files only you can read (#97).
//!
//! On Unix the app's data and local folders are 0700, and what it writes
//! there that may hold what a device said (session logs, job results,
//! config versions, `known_hosts`) is created 0600, whatever the umask.
//! An upgrade from a version that wrote them with the system's default
//! permissions tightens what is already there, once: [`private_folders`]
//! makes the folders themselves 0700 at every start (one call each), and
//! [`tighten_once`] walks the trees below them only until it has written
//! [`TIGHTENED_FILE`], so a large log tree is not walked at every start.
//!
//! Tightening never follows a link: a file or folder is opened with
//! `O_NOFOLLOW` and changed through that handle (`fchmod`), and a link met
//! in a walk is neither changed nor walked into. Only the bits of the
//! group and of others are taken away; the owner's stay (an executable of
//! the Python environment stays one).
//!
//! On Windows nothing here changes anything: the folders keep the access
//! Windows gives a user's profile folders (`%APPDATA%`, `%LOCALAPPDATA%`),
//! which other users cannot read already.

use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};

/// The file in a data folder that says its tree was tightened once
/// ([`tighten_once`]); its content is [`TIGHTENED_VERSION`].
pub const TIGHTENED_FILE: &str = ".private";

/// What [`TIGHTENED_FILE`] holds: raise it to tighten every tree again at
/// the next start.
const TIGHTENED_VERSION: &str = "1\n";

/// Makes `options` create its file readable and writable by its owner only
/// (0600 on Unix; nothing elsewhere). An existing file keeps its mode.
pub fn new_file(options: &mut OpenOptions) -> &mut OpenOptions {
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    options
}

/// [`fs::write`], with the file only the user's: created 0600
/// ([`new_file`]), and a file already there (a temporary file an older
/// version left, say) tightened through the same handle before anything
/// is written into it. A link at `path` is refused, not followed.
pub fn write(path: &Path, contents: impl AsRef<[u8]>) -> io::Result<()> {
    let mut options = OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC);
    }
    let mut file = new_file(&mut options).open(path)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = file.metadata()?.permissions().mode() & 0o7777;
        if mode & 0o077 != 0 {
            file.set_permissions(fs::Permissions::from_mode(mode & !0o077))?;
        }
    }
    file.write_all(contents.as_ref())
}

/// A new file at `path`, the name something is written under before it takes
/// its place. What a save that was cut short left there is removed first; the
/// file is always one made here, never what a link at that name leads to.
pub(crate) fn temporary(path: &Path) -> io::Result<fs::File> {
    match fs::remove_file(path) {
        Err(error) if error.kind() != io::ErrorKind::NotFound => {
            return Err(io::Error::new(
                error.kind(),
                format!(
                    "{} is in the way and cannot be removed: {error}",
                    path.display()
                ),
            ))
        }
        _ => {}
    }
    fs::File::create_new(path).map_err(|error| match error.kind() {
        // Not that the file to be saved is there already.
        io::ErrorKind::AlreadyExists => io::Error::other(format!(
            "another program is writing {} at this moment; try again",
            path.display()
        )),
        _ => error,
    })
}

/// [`fs::create_dir_all`], with every folder it creates 0700 on Unix.
/// Folders already there are left as they are.
pub fn make_folders(path: &Path) -> io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(path)
    }
    #[cfg(not(unix))]
    fs::create_dir_all(path)
}

/// [`make_folders`] for a folder of this user's in one where everybody may
/// make folders (#176). One that somebody else made there first is refused:
/// they could take away what is written in it, or keep this user out. The
/// administrator, and whom the folder above it belongs to, may have made it.
/// So may whoever a new file in it belongs to: a file server can give what
/// this user makes to another account. Nothing but making it on Windows.
pub(crate) fn make_own_folder(path: &Path) -> io::Result<()> {
    make_folders(path)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        // SAFETY: `geteuid` has no preconditions and cannot fail.
        let mut trusted = vec![0, unsafe { libc::geteuid() }];
        if let Some(above) = path.parent() {
            trusted.push(fs::metadata(above)?.uid());
        }
        // The link too, if it is one.
        for owner in [fs::symlink_metadata(path)?.uid(), fs::metadata(path)?.uid()] {
            if !trusted.contains(&owner) && owner_of_a_new_file(path).ok() != Some(owner) {
                return Err(io::Error::new(
                    io::ErrorKind::PermissionDenied,
                    format!("the folder is there already and belongs to another account, with the number {owner}"),
                ));
            }
        }
    }
    Ok(())
}

/// Whom a file belongs to that this user makes in `folder`; it is taken away
/// again.
#[cfg(unix)]
fn owner_of_a_new_file(folder: &Path) -> io::Result<u32> {
    use std::os::unix::fs::MetadataExt;
    let name = format!(
        ".owner-{}-{:?}",
        std::process::id(),
        std::thread::current().id()
    );
    let path = folder.join(name);
    let mut options = OpenOptions::new();
    let new = new_file(options.write(true).create_new(true)).open(&path)?;
    let owner = new.metadata().map(|metadata| metadata.uid());
    fs::remove_file(&path)?;
    owner
}

/// [`fs::create_dir`], the folder 0700 on Unix.
pub fn make_folder(path: &Path) -> io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        fs::DirBuilder::new().mode(0o700).create(path)
    }
    #[cfg(not(unix))]
    fs::create_dir(path)
}

/// Takes the group's and others' access to the file or folder at `path`,
/// without following a link: a link (or anything that cannot be opened
/// without following one, a socket or a device) is left as it is. Returns
/// whether its mode changed. Nothing on Windows.
pub fn tighten(path: &Path) -> io::Result<bool> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
        let handle = OpenOptions::new()
            .read(true)
            // Not a link; and a FIFO opened to change its mode must not wait
            // for a writer.
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_CLOEXEC)
            .open(path)?;
        let metadata = handle.metadata()?;
        if !(metadata.is_file() || metadata.is_dir()) {
            return Ok(false);
        }
        let mode = metadata.permissions().mode() & 0o7777;
        let tight = mode & !0o077;
        if tight == mode {
            return Ok(false);
        }
        handle.set_permissions(fs::Permissions::from_mode(tight))?;
        Ok(true)
    }
    #[cfg(not(unix))]
    {
        let _ = path;
        Ok(false)
    }
}

/// Makes the folder at `path` 0700 (creating it, and its parents, if it is
/// not there), without following a link; a folder that is a link is left
/// as it is. Nothing but creating it on Windows.
pub fn private_folder(path: &Path) -> io::Result<()> {
    make_folders(path)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
        let handle = match OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NOFOLLOW | libc::O_DIRECTORY | libc::O_CLOEXEC)
            .open(path)
        {
            Ok(handle) => handle,
            // A link to a folder (refused as a loop or as not a folder):
            // the user put it there; left alone.
            Err(_) if fs::symlink_metadata(path).is_ok_and(|m| m.file_type().is_symlink()) => {
                return Ok(())
            }
            Err(error) => return Err(error),
        };
        let mode = handle.metadata()?.permissions().mode() & 0o7777;
        let private = (mode & !0o077) | 0o700;
        if private != mode {
            handle.set_permissions(fs::Permissions::from_mode(private))?;
        }
    }
    Ok(())
}

/// What [`tighten_tree`] did.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Tightened {
    /// Files and folders whose mode changed.
    pub changed: usize,
    /// Those that could not be looked at or changed (another user's, say),
    /// with the reason: left as they are.
    pub failed: Vec<(PathBuf, String)>,
}

/// Tightens `root` and everything below it ([`tighten`]), folders before
/// what they hold. Links are neither changed nor walked into. A missing
/// `root` is nothing to do.
pub fn tighten_tree(root: &Path) -> Tightened {
    let mut done = Tightened::default();
    if fs::symlink_metadata(root).is_err() {
        return done;
    }
    walk(root, &mut done);
    done
}

fn walk(path: &Path, done: &mut Tightened) {
    match tighten(path) {
        Ok(true) => done.changed += 1,
        Ok(false) => {}
        Err(error) => done.failed.push((path.to_path_buf(), error.to_string())),
    }
    // `symlink_metadata`: a link to a folder is not walked into.
    let is_folder = fs::symlink_metadata(path).is_ok_and(|metadata| metadata.is_dir());
    if !is_folder {
        return;
    }
    let entries = match fs::read_dir(path) {
        Ok(entries) => entries,
        Err(error) => {
            done.failed.push((path.to_path_buf(), error.to_string()));
            return;
        }
    };
    for entry in entries.flatten() {
        // The entry's own type: a link is a link, never what it points to.
        match entry.file_type() {
            Ok(kind) if kind.is_symlink() => {}
            Ok(_) => walk(&entry.path(), done),
            Err(error) => done.failed.push((entry.path(), error.to_string())),
        }
    }
}

/// Makes each of `folders` private ([`private_folder`]): what the app
/// does at every start for the data folder, the local one and its log
/// folder, before anything is written there. Returns those that could not
/// be, with the reason. Nothing on Windows (not even creating them).
///
/// A folder that is a link the user made to elsewhere is not changed (the
/// app does not follow it to change what it points to), and is reported
/// when what it points to is not private already: not a folder of this
/// user's that others cannot open (#356). One that points to such a
/// folder is not reported.
pub fn private_folders(folders: &[&Path]) -> Vec<(PathBuf, String)> {
    if !cfg!(unix) {
        return Vec::new();
    }
    folders
        .iter()
        .filter_map(|folder| {
            if let Some(reason) = open_link(folder) {
                return Some((folder.to_path_buf(), reason));
            }
            private_folder(folder)
                .err()
                .map(|error| (folder.to_path_buf(), error.to_string()))
        })
        .collect()
}

/// Why the link at `path` leaves the folder open to others; `None` when
/// `path` is no link, or a link to a folder of this user's that only this
/// user can open.
fn open_link(path: &Path) -> Option<String> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::{MetadataExt, PermissionsExt};
        if !fs::symlink_metadata(path).ok()?.file_type().is_symlink() {
            return None;
        }
        let target = fs::read_link(path)
            .map(|target| target.display().to_string())
            .unwrap_or_else(|_| "elsewhere".into());
        let left = "it is left as it is: make the folder it points to readable by you alone (chmod 700) or move the data back";
        match fs::metadata(path) {
            Ok(metadata) if !metadata.is_dir() => Some(format!(
                "is a link to {target}, which is not a folder; {left}"
            )),
            // SAFETY: `geteuid` has no preconditions and cannot fail.
            Ok(metadata) if metadata.uid() != unsafe { libc::geteuid() } => Some(format!(
                "is a link to {target}, a folder of another user; {left}"
            )),
            Ok(metadata) if metadata.permissions().mode() & 0o077 != 0 => Some(format!(
                "is a link to {target}, which others can open (mode {:o}); {left}",
                metadata.permissions().mode() & 0o777
            )),
            Ok(_) => None,
            Err(error) => Some(format!(
                "is a link to {target}, which cannot be opened ({error}); {left}"
            )),
        }
    }
    #[cfg(not(unix))]
    {
        let _ = path;
        None
    }
}

/// Unless the record `record` says it was done, tightens every tree below
/// `folders` once ([`tighten_tree`]) and writes the record (0600): the
/// upgrade of a data folder an older version wrote with the system's
/// default permissions. `None` when it was done at an earlier start (and
/// on Windows, where there is nothing to do). Files the walk could not
/// change are left, and the record is written all the same: walking again
/// would not change them either. Slow on a large log tree, once: the app
/// runs it beside its start, not before.
pub fn tighten_once(folders: &[&Path], record: &Path) -> Option<Tightened> {
    if !cfg!(unix) || fs::read_to_string(record).is_ok_and(|text| text == TIGHTENED_VERSION) {
        return None;
    }
    let mut tightened = Tightened::default();
    let mut seen: Vec<&Path> = Vec::new();
    for folder in folders {
        // A folder inside one already walked (the logs in the data folder)
        // is walked once.
        if seen.iter().any(|done| folder.starts_with(done)) {
            continue;
        }
        seen.push(folder);
        let done = tighten_tree(folder);
        tightened.changed += done.changed;
        tightened.failed.extend(done.failed);
    }
    if let Some(parent) = record.parent() {
        let _ = make_folders(parent);
    }
    let _ = write(record, TIGHTENED_VERSION);
    Some(tightened)
}
