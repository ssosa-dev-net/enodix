//! Deleting files of the workspace (#516): what a folder holds, asked before
//! it is deleted, and the move to the system's recycle bin.

use std::fmt;
use std::fs;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::io;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use super::{
    host_from_document, io_error, join, read_mapping, yaml_stem, EditError, HostId, Workspace,
    FOLDER_SETTINGS_FILE, MOST_FOLDER_LEVELS,
};

/// What git users put in a folder to keep it when it is empty.
const EMPTY_FOLDER_MARKER: &str = ".gitkeep";

/// The whole numbers JavaScript can hold: 53 bits.
const SEEN_BITS: u64 = (1 << 53) - 1;

/// What deleting a folder would take with it, counted on disk in it and
/// every folder below it: files the app does not show are in it too.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FolderContents {
    /// Every file, the folders' settings and the hosts included. A link
    /// counts as one file: what it leads to is not deleted.
    pub files: usize,
    /// Those of `files` that are hosts.
    pub hosts: usize,
    /// Those of `files` that are named as hosts and cannot be read as one.
    pub unread_hosts: usize,
    /// Which files these are: another number once one is added, removed,
    /// renamed or written. Good only while the app runs, and small enough for
    /// a JavaScript number to hold.
    pub seen: u64,
    /// Whether nothing is lost with the folder: it holds only folders, their
    /// settings and the empty files that keep a folder in git.
    #[serde(skip)]
    pub(super) nothing_to_lose: bool,
}

impl FolderContents {
    /// Whether `told`, what the user was told, says what this says.
    pub(super) fn told_as(&self, told: &Self) -> bool {
        self.to_string() == told.to_string() && self.seen == told.seen
    }

    /// Counts in `seen` the file at `path`, in whatever order they come.
    fn see(&mut self, path: &str, metadata: Option<&fs::Metadata>) {
        let mut hasher = DefaultHasher::new();
        path.hash(&mut hasher);
        metadata
            .map(|metadata| (metadata.len(), metadata.modified().ok()))
            .hash(&mut hasher);
        self.seen = self.seen.wrapping_add(hasher.finish()) & SEEN_BITS;
    }
}

/// `12 files, 8 of them hosts that could not be read`.
impl fmt::Display for FolderContents {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.files == 1 {
            return f.write_str(match (self.hosts, self.unread_hosts) {
                (0, 0) => "1 file",
                (0, _) => "1 file, a host that could not be read",
                _ => "1 file, a host",
            });
        }
        write!(f, "{} files", self.files)?;
        match (self.hosts, self.unread_hosts) {
            (0, 0) => Ok(()),
            (hosts, 0) => write!(f, ", {hosts} of them {}", hosts_word(hosts)),
            (0, unread) => write!(
                f,
                ", {unread} of them {} that could not be read",
                hosts_word(unread)
            ),
            (hosts, unread) => write!(
                f,
                ", {hosts} of them {}, and {unread} more that could not be read as {}",
                hosts_word(hosts),
                hosts_word(unread)
            ),
        }
    }
}

fn hosts_word(count: usize) -> &'static str {
    if count == 1 {
        "a host"
    } else {
        "hosts"
    }
}

impl Workspace {
    /// Whether deleted hosts and folders go to the system's recycle bin
    /// where there is one. The app turns it on; it is off by default, so
    /// that nothing that opens a workspace fills the user's bin unasked.
    pub fn set_recycle_bin(&mut self, recycle_bin: bool) {
        self.recycle_bin = recycle_bin;
    }

    /// See [`Self::set_recycle_bin`].
    pub fn uses_recycle_bin(&self) -> bool {
        self.recycle_bin
    }

    /// What the folder at `path` holds on disk now.
    pub(super) fn folder_contents(&self, path: &str) -> Result<FolderContents, EditError> {
        super::no_link_above(&self.root, &format!("{path}/"))?;
        let mut contents = FolderContents {
            nothing_to_lose: true,
            ..FolderContents::default()
        };
        self.count_folder(&self.root.join(path), path, true, &mut contents)?;
        Ok(contents)
    }

    /// Adds what `folder`, at `path` in the workspace, holds to `contents`.
    /// `path` may stand for a name that is not Unicode. Below a hidden
    /// folder (`shown` false) no file is a host.
    fn count_folder(
        &self,
        folder: &Path,
        path: &str,
        shown: bool,
        contents: &mut FolderContents,
    ) -> Result<(), EditError> {
        for entry in fs::read_dir(folder).map_err(io_error(path))? {
            let entry = entry.map_err(io_error(path))?;
            let name = entry.file_name().to_string_lossy().into_owned();
            let entry_path = join(path, &name);
            let shown = shown && !name.starts_with('.');
            // Not followed: a link to a folder is one file here.
            let kind = entry.file_type().map_err(io_error(&entry_path))?;
            if kind.is_dir() {
                if entry_path.matches('/').count() < MOST_FOLDER_LEVELS {
                    self.count_folder(&entry.path(), &entry_path, shown, contents)?;
                } else {
                    // Not looked into, so there may be something in it.
                    contents.nothing_to_lose = false;
                }
                continue;
            }
            contents.files += 1;
            let metadata = entry.metadata().ok();
            contents.see(&entry_path, metadata.as_ref());
            let marks_empty_folder =
                name == EMPTY_FOLDER_MARKER && metadata.is_some_and(|metadata| metadata.len() == 0);
            if (name == FOLDER_SETTINGS_FILE && kind.is_file()) || marks_empty_folder {
                continue;
            }
            contents.nothing_to_lose = false;
            if !shown || name.starts_with('_') || crate::plain_file::is_dir(&entry.path()) {
                continue;
            }
            if let Some(stem) = yaml_stem(&name) {
                let id = HostId::new(entry_path);
                // One that is not loaded may have been written since.
                let is_host = self.host(&id).is_some()
                    || read_mapping(&entry.path())
                        .and_then(|document| host_from_document(id, stem, document))
                        .is_ok();
                if is_host {
                    contents.hosts += 1;
                } else {
                    contents.unread_hosts += 1;
                }
            }
        }
        Ok(())
    }

    /// Deletes the files and folders `paths` of the workspace, each to the
    /// recycle bin where there is one; answers for each.
    pub(super) fn discard(&self, paths: &[&str]) -> Vec<Result<(), EditError>> {
        // None is deleted if one of them is no longer in the workspace.
        for path in paths {
            if let Err(refused) = super::no_link_above(&self.root, path) {
                let why = refused.to_string();
                let refused = paths.iter().map(|_| Err(EditError::Invalid(why.clone())));
                return refused.collect();
            }
        }
        let files: Vec<PathBuf> = paths.iter().map(|path| self.root.join(path)).collect();
        let binned = if self.recycle_bin {
            bin::recycle(&files)
        } else {
            files.iter().map(|_| Ok(Binned::NoBin)).collect()
        };
        paths
            .iter()
            .zip(&files)
            .zip(binned)
            .map(|((path, file), binned)| {
                match binned {
                    Ok(Binned::Moved) => Ok(()),
                    Ok(Binned::NoBin) => remove(file),
                    Err(error) => Err(error),
                }
                .map_err(io_error(path))
            })
            .collect()
    }

    /// [`Self::discard`] of one.
    pub(super) fn discard_one(&self, path: &str) -> Result<(), EditError> {
        self.discard(&[path]).into_iter().collect()
    }
}

/// Deletes the file or folder for good.
fn remove(path: &Path) -> io::Result<()> {
    if fs::symlink_metadata(path)?.is_dir() {
        fs::remove_dir_all(path)
    } else {
        fs::remove_file(path)
    }
}

/// What became of a file meant for the recycle bin. An error means that
/// there is a bin and the file did not go: it is not deleted for good
/// instead.
enum Binned {
    #[cfg_attr(not(any(windows, target_os = "linux")), allow(dead_code))]
    Moved,
    /// No bin can take it; it is still where it was.
    NoBin,
}

/// The recycle bin of Windows, through the shell.
#[cfg(windows)]
mod bin {
    use std::ffi::OsString;
    use std::fs;
    use std::io;
    use std::os::windows::ffi::{OsStrExt, OsStringExt};
    use std::path::{Path, PathBuf};
    use std::thread;

    use windows_sys::Win32::Foundation::MAX_PATH;
    use windows_sys::Win32::Storage::FileSystem::{GetDriveTypeW, GetVolumePathNameW};
    use windows_sys::Win32::System::Com::{
        CoInitializeEx, CoUninitialize, COINIT_APARTMENTTHREADED,
    };
    use windows_sys::Win32::UI::Shell::{
        SHFileOperationW, FOF_ALLOWUNDO, FOF_NO_UI, FO_DELETE, SHFILEOPSTRUCTW,
    };

    use super::Binned;

    /// `GetDriveTypeW`'s answer for a disk that stays in the computer.
    const DRIVE_FIXED: u32 = 3;

    /// Moves each of `paths` to the bin. On a thread of its own: the shell
    /// may handle window messages while it works, and on the window's thread
    /// that would run other commands inside this one.
    pub(super) fn recycle(paths: &[PathBuf]) -> Vec<io::Result<Binned>> {
        let paths = paths.to_vec();
        let count = paths.len();
        let moved = thread::Builder::new()
            .name("recycle-bin".into())
            .spawn(move || recycle_here(&paths));
        match moved.map(|thread| thread.join()) {
            Ok(Ok(moved)) => moved,
            _ => (0..count)
                .map(|_| Err(io::Error::other("the recycle bin did not answer")))
                .collect(),
        }
    }

    fn recycle_here(paths: &[PathBuf]) -> Vec<io::Result<Binned>> {
        let com = unsafe { CoInitializeEx(std::ptr::null(), COINIT_APARTMENTTHREADED as u32) };
        let paths: Vec<Option<Vec<u16>>> = paths.iter().map(|path| for_the_bin(path)).collect();
        // All at once, which is much quicker for many; then those still
        // there one by one, so that each says why.
        let together: Vec<&[u16]> = paths.iter().flatten().map(Vec::as_slice).collect();
        let first = delete(&together);
        let single = together.len() == 1;
        let answers = paths
            .iter()
            .map(|path| match path {
                None => Ok(Binned::NoBin),
                Some(path) if is_gone(path) => Ok(Binned::Moved),
                Some(path) => {
                    let code = if single { first } else { delete(&[path]) };
                    if is_gone(path) {
                        Ok(Binned::Moved)
                    } else {
                        Err(refusal(code))
                    }
                }
            })
            .collect();
        if com >= 0 {
            unsafe { CoUninitialize() };
        }
        answers
    }

    fn is_gone(path: &[u16]) -> bool {
        let path = PathBuf::from(OsString::from_wide(path));
        fs::symlink_metadata(path).is_err_and(|error| error.kind() == io::ErrorKind::NotFound)
    }

    /// `path` as the shell takes it, or `None` where no bin can take it: only
    /// fixed drives have one (not a network share or a memory stick), and
    /// the shell handles no path of [`MAX_PATH`] or more, inside a folder
    /// either.
    fn for_the_bin(path: &Path) -> Option<Vec<u16>> {
        let path = std::path::absolute(path).ok()?;
        let text: Vec<u16> = path
            .as_os_str()
            .encode_wide()
            .map(|unit| {
                if unit == u16::from(b'/') {
                    u16::from(b'\\')
                } else {
                    unit
                }
            })
            .collect();
        let verbatim: Vec<u16> = r"\\?\".encode_utf16().collect();
        let plain = text.strip_prefix(verbatim.as_slice()).unwrap_or(&text);
        // Without the prefix Windows drops a dot or space at the end of a
        // name: that would be another file.
        let ends_badly = |name: &[u16]| matches!(name.last(), Some(&unit) if unit == u16::from(b'.') || unit == u16::from(b' '));
        if plain
            .split(|&unit| unit == u16::from(b'\\'))
            .any(ends_badly)
        {
            return None;
        }
        // A drive path: a share (`\\server`, `UNC\server`) has no bin.
        if plain.get(1) != Some(&u16::from(b':')) {
            return None;
        }
        if longest(&path, plain.len()) >= MAX_PATH as usize || !on_a_fixed_drive(plain) {
            return None;
        }
        Some(plain.to_vec())
    }

    /// The length of the longest path in `path`, itself `length` long.
    fn longest(path: &Path, length: usize) -> usize {
        let is_folder = fs::symlink_metadata(path).is_ok_and(|metadata| metadata.is_dir());
        if !is_folder {
            return length;
        }
        fs::read_dir(path)
            .into_iter()
            .flatten()
            .flatten()
            .map(|entry| {
                let name = entry.file_name().encode_wide().count();
                longest(&entry.path(), length + 1 + name)
            })
            .max()
            .unwrap_or(length)
    }

    fn on_a_fixed_drive(path: &[u16]) -> bool {
        let path: Vec<u16> = path.iter().copied().chain([0]).collect();
        let mut volume = [0u16; MAX_PATH as usize + 1];
        unsafe {
            GetVolumePathNameW(path.as_ptr(), volume.as_mut_ptr(), volume.len() as u32) != 0
                && GetDriveTypeW(volume.as_ptr()) == DRIVE_FIXED
        }
    }

    /// Asks the shell to delete `paths` to the bin, showing nothing; its
    /// answer, 0 when it did.
    fn delete(paths: &[&[u16]]) -> i32 {
        if paths.is_empty() {
            return 0;
        }
        // Each path ends with a zero, the list with one more.
        let mut list = Vec::new();
        for path in paths {
            list.extend_from_slice(path);
            list.push(0);
        }
        list.push(0);
        let mut operation: SHFILEOPSTRUCTW = unsafe { std::mem::zeroed() };
        operation.wFunc = FO_DELETE;
        operation.pFrom = list.as_ptr();
        operation.fFlags = (FOF_ALLOWUNDO | FOF_NO_UI) as u16;
        unsafe { SHFileOperationW(&mut operation) }
    }

    /// Why the shell left a file where it was. Its codes are Windows' own
    /// but for a range of older ones, which mean other things there.
    fn refusal(code: i32) -> io::Error {
        match code {
            0 | 0x71..=0x88 | 0xB7 | 0x402 | 0x10000 | 0x10074 => io::Error::other(format!(
                "Windows did not move it to the recycle bin (code {code:#x})"
            )),
            code => io::Error::from_raw_os_error(code),
        }
    }
}

/// The trash of Linux desktops (the freedesktop.org trash specification
/// 1.0): the user's own, else the one at the top of the file's volume.
#[cfg(target_os = "linux")]
mod bin {
    use std::env;
    use std::ffi::OsString;
    use std::fmt::Write as _;
    use std::fs::{self, DirBuilder, OpenOptions};
    use std::io;
    use std::os::unix::ffi::OsStrExt;
    use std::os::unix::fs::{DirBuilderExt, MetadataExt};
    use std::path::{Path, PathBuf};

    use super::Binned;

    pub(super) fn recycle(paths: &[PathBuf]) -> Vec<io::Result<Binned>> {
        paths.iter().map(|path| recycle_one(path)).collect()
    }

    fn recycle_one(path: &Path) -> io::Result<Binned> {
        let (Some(folder), Some(name)) = (path.parent(), path.file_name()) else {
            return Ok(Binned::NoBin);
        };
        // Only its folder is resolved: a link goes to the trash itself.
        let folder = fs::canonicalize(folder)?;
        let path = folder.join(name);
        let device = fs::symlink_metadata(&path)?.dev();
        if let Some(trash) = home_trash() {
            // Nothing is created in the home folder for another volume.
            if device_of(&trash) == Some(device) {
                if let Binned::Moved = move_into(&trash, &path, &path)? {
                    return Ok(Binned::Moved);
                }
            }
        }
        let top = folder
            .ancestors()
            .take_while(|above| fs::metadata(above).is_ok_and(|metadata| metadata.dev() == device))
            .last();
        let Some(top) = top else {
            return Ok(Binned::NoBin);
        };
        let user = unsafe { libc::getuid() };
        let trash = top.join(format!(".Trash-{user}"));
        // Not one that somebody else put there, nor a link to elsewhere.
        if !have_trash(&trash)?
            || !fs::symlink_metadata(&trash)
                .is_ok_and(|metadata| metadata.is_dir() && metadata.uid() == user)
        {
            return Ok(Binned::NoBin);
        }
        move_into(&trash, &path, path.strip_prefix(top).unwrap_or(&path))
    }

    /// `$XDG_DATA_HOME/Trash`, by default `~/.local/share/Trash`.
    fn home_trash() -> Option<PathBuf> {
        let absolute = |name: &str| {
            env::var_os(name)
                .map(PathBuf::from)
                .filter(|path| path.is_absolute())
        };
        let data = absolute("XDG_DATA_HOME")
            .or_else(|| absolute("HOME").map(|home| home.join(".local/share")))?;
        Some(data.join("Trash"))
    }

    /// The volume `path` is on, or would be on once made.
    fn device_of(path: &Path) -> Option<u64> {
        path.ancestors()
            .find_map(|above| fs::metadata(above).ok())
            .map(|metadata| metadata.dev())
    }

    /// Makes the folder and those above it, for the user alone.
    fn make_folder(path: &Path) -> io::Result<()> {
        DirBuilder::new().recursive(true).mode(0o700).create(path)
    }

    /// Whether `trash` is there, made now if need be. Where the user may not
    /// make one there is none; one that cannot be used is an error.
    fn have_trash(trash: &Path) -> io::Result<bool> {
        match make_folder(trash) {
            Ok(()) => Ok(true),
            Err(error)
                if matches!(
                    error.kind(),
                    io::ErrorKind::PermissionDenied | io::ErrorKind::ReadOnlyFilesystem
                ) && fs::symlink_metadata(trash).is_err() =>
            {
                Ok(false)
            }
            Err(error) => Err(unusable(trash, &error)),
        }
    }

    fn unusable(trash: &Path, error: &io::Error) -> io::Error {
        io::Error::new(
            error.kind(),
            format!("the trash {} cannot be used: {error}", trash.display()),
        )
    }

    /// Moves `path` into `trash`, noting `original` as where it was.
    fn move_into(trash: &Path, path: &Path, original: &Path) -> io::Result<Binned> {
        if !have_trash(trash)? {
            return Ok(Binned::NoBin);
        }
        let (files, info) = (trash.join("files"), trash.join("info"));
        let broken = |error: io::Error| unusable(trash, &error);
        make_folder(&files).map_err(broken)?;
        make_folder(&info).map_err(broken)?;
        let (name, note) = free_name(&files, &info, path).map_err(broken)?;
        if let Err(error) = fs::write(&note, noted(original)) {
            let _ = fs::remove_file(&note);
            return Err(broken(error));
        }
        match fs::rename(path, files.join(name)) {
            Ok(()) => Ok(Binned::Moved),
            Err(error) => {
                let _ = fs::remove_file(&note);
                // Two mounts of one volume: the move would be a copy.
                if error.kind() == io::ErrorKind::CrossesDevices {
                    Ok(Binned::NoBin)
                } else {
                    Err(error)
                }
            }
        }
    }

    /// A name nothing in the trash has, reserved by its note, which the
    /// specification has made first.
    fn free_name(files: &Path, info: &Path, path: &Path) -> io::Result<(OsString, PathBuf)> {
        let wanted = path.file_name().unwrap_or_default();
        for attempt in 1..10_000 {
            // A name of any length must leave room for `.trashinfo`.
            let mut name = if wanted.len() > 200 {
                OsString::from("deleted")
            } else {
                wanted.to_os_string()
            };
            if attempt > 1 {
                name.push(format!(".{attempt}"));
            }
            if fs::symlink_metadata(files.join(&name)).is_ok() {
                continue;
            }
            let mut note = name.clone();
            note.push(".trashinfo");
            let note = info.join(note);
            match OpenOptions::new().write(true).create_new(true).open(&note) {
                Ok(_) => return Ok((name, note)),
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(error) => return Err(error),
            }
        }
        Err(io::Error::other("it holds too many files of this name"))
    }

    /// The note beside a file in the trash: where it was, and when it went.
    fn noted(original: &Path) -> String {
        let mut path = String::new();
        for &byte in original.as_os_str().as_bytes() {
            if byte.is_ascii_alphanumeric() || b"/-_.~".contains(&byte) {
                path.push(char::from(byte));
            } else {
                let _ = write!(path, "%{byte:02X}");
            }
        }
        let now = chrono::Local::now().format("%Y-%m-%dT%H:%M:%S");
        format!("[Trash Info]\nPath={path}\nDeletionDate={now}\n")
    }
}

/// Elsewhere there is none the app knows.
#[cfg(not(any(windows, target_os = "linux")))]
mod bin {
    use std::io;
    use std::path::PathBuf;

    use super::Binned;

    pub(super) fn recycle(paths: &[PathBuf]) -> Vec<io::Result<Binned>> {
        paths.iter().map(|_| Ok(Binned::NoBin)).collect()
    }
}
