//! The file a device names in a request, opened inside the served folder,
//! or the reason it is refused (#137). The device side is hostile: a name
//! that could leave the folder (`..`, an absolute path, a drive,
//! `\\server`, a link or junction), that names a device rather than a file
//! (`CON`, `NUL`, `COM1`), or that Windows would read as something else (a
//! stream after `:`, a trailing dot or space) is refused, on every system
//! alike.
//!
//! The checks are made on what is opened, not on a path looked at first
//! (which a link swapped in meanwhile would defeat):
//!
//! - on Windows each folder on the way is opened as itself, not followed
//!   (`FILE_FLAG_OPEN_REPARSE_POINT`), refused if it is a reparse point
//!   (a link or junction), and held open without letting it be renamed or
//!   deleted until the file is opened; the file is opened the same way,
//!   and the final path of every handle (`GetFinalPathNameByHandleW`) must
//!   be inside the folder, and end in the name asked for but for case
//!   (`same_name`): a name is checked as text, and an 8.3 short name
//!   (`R1CFG~1.ENO`) would otherwise open a file whose own name is refused;
//! - on Unix each folder is opened from the one before (`openat`) with
//!   `O_NOFOLLOW`, and so is the file, so no part can be a symbolic link.
//!
//! An upload is written as `<name>.enodix-partial` and renamed to a free
//! name (never replacing a file) once whole. The server records the
//! partial files it writes and removes them, through their held folder,
//! if the upload fails, the server stops or the app quits. One left by a
//! run that was killed is only listed when a server starts, never
//! removed: a file of the user's may have the same ending.
//!
//! The SFTP server also looks at a name ([`look`]) and lists a folder
//! ([`list`]) the same way: through held folders, never a link, and only
//! the plain files and folders whose names it would serve.
//!
//! The git store (#358) writes into a repository others may commit to with
//! the same helpers: [`open_folder_creating`], [`plain_file_holds`] and
//! [`replace_file`].

use std::fs::{self, File};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::SystemTime;

use crate::files::local_room::LocalRoom;
use crate::names::numbered;
use crate::platform::invisible;

/// The longest file name a request may give, in bytes.
pub(crate) const MAX_NAME: usize = 255;

/// The most folders deep a name may go below the served folder.
const MAX_DEPTH: usize = 8;

/// The longest path taken.
const MAX_PATH: usize = 4096;

/// The most `name (n)` tried for an upload whose name is taken.
const MAX_COPIES: u32 = 99;

/// What an upload is called until it is whole.
pub(crate) const PARTIAL_SUFFIX: &str = ".enodix-partial";

/// The mode of an upload on Unix: the user's alone, as all that a device said
/// (#97).
const UPLOAD_MODE: u32 = 0o600;

/// The mode of a file of the git store, which follows the user's umask.
const STORE_MODE: u32 = 0o644;

/// The most entries looked at when listing partial files at start.
const MAX_CLEANING_ENTRIES: usize = 100_000;

/// Why a requested name is not served.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum NameRefusal {
    /// Not a name this server takes (empty, too long, a character or part
    /// that is not allowed); the reason says which.
    Invalid(&'static str),
    /// It would leave the folder.
    Outside,
    /// It goes through a link or junction.
    Link,
    /// No such file (a read), or no such folder (an upload).
    NotFound,
    /// A folder, or something else that is not a plain file.
    NotAFile,
    /// A file with other hard links: writing it would change them too.
    HardLinked,
    /// Every `name (n)` up to [`MAX_COPIES`] is taken.
    Taken,
    /// The disk has too little room for the upload.
    NoSpace { free: u64, needed: u64 },
    /// The system refused (permissions, say).
    Io(String),
}

impl NameRefusal {
    pub(crate) fn reason(&self) -> String {
        match self {
            Self::Invalid(why) => format!("not a name it serves: {why}"),
            Self::Outside => "outside the served folder".into(),
            Self::Link => "goes through a link or junction".into(),
            Self::NotFound => "no such file".into(),
            Self::NotAFile => "not a file".into(),
            Self::HardLinked => "a file with other hard links".into(),
            Self::Taken => "every copy of that name is taken".into(),
            Self::NoSpace { free, needed } => {
                format!("not enough free space: {free} bytes free, {needed} needed")
            }
            Self::Io(error) => error.clone(),
        }
    }

    fn of(error: io::Error) -> Self {
        match error.kind() {
            io::ErrorKind::NotFound => Self::NotFound,
            _ => Self::Io(error.to_string()),
        }
    }
}

/// The parts of a requested name, each checked.
fn parts(name: &str) -> Result<Vec<&str>, NameRefusal> {
    if name.is_empty() {
        return Err(NameRefusal::Invalid("empty"));
    }
    if name.len() > MAX_NAME {
        return Err(NameRefusal::Invalid("too long"));
    }
    if name.chars().any(char::is_control) {
        return Err(NameRefusal::Invalid("a control character"));
    }
    if name.chars().any(invisible) {
        return Err(NameRefusal::Invalid(
            "a character that shows as nothing or turns the text around",
        ));
    }
    if name.starts_with(['/', '\\']) {
        return Err(NameRefusal::Outside);
    }
    if name.contains(':') {
        // A drive (`C:`), or a stream of a file on NTFS (`a.txt:hidden`).
        return Err(NameRefusal::Outside);
    }
    let parts: Vec<&str> = name.split(['/', '\\']).collect();
    if parts.len() > MAX_DEPTH + 1 {
        return Err(NameRefusal::Invalid("too many folders deep"));
    }
    for part in &parts {
        if *part == ".." {
            return Err(NameRefusal::Outside);
        }
        if part.is_empty() || *part == "." {
            return Err(NameRefusal::Invalid("an empty part"));
        }
        // The one rule for a name a device gives (#351): ZMODEM's and the
        // Files tab's too.
        crate::names::plain_file_name(part).map_err(NameRefusal::Invalid)?;
        if part.to_ascii_lowercase().ends_with(PARTIAL_SUFFIX) {
            return Err(NameRefusal::Invalid("an upload that is not whole yet"));
        }
    }
    Ok(parts)
}

/// The name inside the folder a device's path stands for (`/` is the
/// folder; a path without `/` first is taken from it too): `None` for the
/// folder itself. `..` is left in, for `names` to refuse.
pub(crate) fn inside(path: &str) -> Result<Option<String>, NameRefusal> {
    if path.len() > MAX_PATH {
        return Err(NameRefusal::Invalid("too long"));
    }
    let parts: Vec<&str> = path
        .split('/')
        .filter(|part| !part.is_empty() && *part != ".")
        .collect();
    Ok((!parts.is_empty()).then(|| parts.join("/")))
}

/// A path made absolute in the folder's own terms, `..` taken back: what
/// `cd` shows. Refused if it would leave the folder.
pub(crate) fn real_path(path: &str) -> Result<String, NameRefusal> {
    if path.len() > MAX_PATH {
        return Err(NameRefusal::Invalid("too long"));
    }
    let mut parts: Vec<&str> = Vec::new();
    for part in path.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                if parts.pop().is_none() {
                    return Err(NameRefusal::Outside);
                }
            }
            part => parts.push(part),
        }
    }
    Ok(format!("/{}", parts.join("/")))
}

/// Runs what touches the folder off the network's threads; `failed` is
/// what is told should it not end.
pub(crate) async fn blocking<T: Send + 'static>(
    failed: &'static str,
    work: impl FnOnce() -> Result<T, NameRefusal> + Send + 'static,
) -> Result<T, NameRefusal> {
    tokio::task::spawn_blocking(work)
        .await
        .unwrap_or_else(|_| Err(NameRefusal::Io(failed.into())))
}

/// Reads up to `size` bytes (fewer only at the end of the file).
pub(crate) fn read_up_to(file: &mut impl Read, size: usize) -> std::io::Result<Vec<u8>> {
    let mut data = vec![0u8; size];
    let mut filled = 0;
    while filled < size {
        match file.read(&mut data[filled..])? {
            0 => break,
            read => filled += read,
        }
    }
    data.truncate(filled);
    Ok(data)
}

/// Opens the file `name` of the folder `root` (canonical) for reading:
/// the file and its size.
pub(crate) fn open_for_reading(root: &Path, name: &str) -> Result<(File, u64), NameRefusal> {
    let parts = parts(name)?;
    let (last, folders) = parts.split_last().ok_or(NameRefusal::Invalid("empty"))?;
    let folder = platform::open_folder(root, folders, false)?;
    let file = platform::open_file(root, &folder, last)?;
    let metadata = file.metadata().map_err(NameRefusal::of)?;
    if !metadata.is_file() {
        return Err(NameRefusal::NotAFile);
    }
    Ok((file, metadata.len()))
}

/// What a name of the served folder is, looked at without following a link.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Look {
    pub(crate) folder: bool,
    pub(crate) size: u64,
    pub(crate) modified: Option<SystemTime>,
}

impl Look {
    fn of(metadata: &fs::Metadata) -> Self {
        Self {
            folder: metadata.is_dir(),
            size: if metadata.is_dir() { 0 } else { metadata.len() },
            modified: metadata.modified().ok(),
        }
    }
}

/// What `name` of the folder `root` (canonical) is: a plain file or a
/// folder (`None`: the folder itself). A link or junction anywhere on the
/// way is refused, and so is anything else (a pipe, a device).
pub(crate) fn look(root: &Path, name: Option<&str>) -> Result<Look, NameRefusal> {
    let Some(name) = name else {
        let folder = platform::open_folder(root, &[], false)?;
        return folder.metadata().map(|metadata| Look::of(&metadata));
    };
    let parts = parts(name)?;
    let (last, folders) = parts.split_last().ok_or(NameRefusal::Invalid("empty"))?;
    let folder = platform::open_folder(root, folders, false)?;
    platform::look(root, &folder, last)
}

/// A folder's plain files and folders, by name.
pub(crate) struct Listing {
    pub(crate) entries: Vec<(String, Look)>,
    /// More were there than asked for.
    pub(crate) cut: bool,
}

/// The plain files and folders of the folder `name` of `root` (canonical;
/// `None`: the folder itself), sorted by name, at most `most`. Links,
/// junctions, anything but a plain file or folder, and names the server
/// would not serve (`listable`) are left out.
pub(crate) fn list(root: &Path, name: Option<&str>, most: usize) -> Result<Listing, NameRefusal> {
    let parts = match name {
        Some(name) => parts(name)?,
        None => Vec::new(),
    };
    let folder = platform::open_folder(root, &parts, false)?;
    let (mut entries, cut) = platform::list(&folder, most).map_err(NameRefusal::of)?;
    entries.sort_by(|a, b| a.0.cmp(&b.0));
    Ok(Listing { entries, cut })
}

/// The parts of a name a device wants to upload under, each checked: only the
/// user makes files that a program may read or act on by itself.
fn upload_parts(name: &str) -> Result<Vec<&str>, NameRefusal> {
    let parts = parts(name)?;
    if parts.iter().any(|part| part.starts_with('.')) {
        return Err(NameRefusal::Invalid("a hidden file or folder"));
    }
    for part in &parts {
        crate::downloaded::acts_by_itself(part).map_err(NameRefusal::Invalid)?;
    }
    Ok(parts)
}

/// Whether a name found in a folder is one the server would serve.
fn listable(name: &str) -> bool {
    name.len() <= MAX_NAME
        && crate::names::plain_file_name(name).is_ok()
        && !name.to_ascii_lowercase().ends_with(PARTIAL_SUFFIX)
}

/// Whether the file or folder opened as `asked` is the one of that name:
/// its own name (`real`, as the system has it once opened) is `asked` but
/// for case, and is no less fit to serve. Windows also opens a file by its
/// 8.3 short name (`R1CFG~1.ENO` for `r1.cfg.enodix-partial`, `LEADIN~1.TXT`
/// for ` leading.txt`) and folds some characters to others when it ignores
/// case (a dotless `ı` to `I`), so a name that passes the names rule can
/// open a file whose own name would not.
#[cfg_attr(not(windows), allow(dead_code))]
fn same_name(real: &str, asked: &str) -> bool {
    real.to_uppercase() == asked.to_uppercase() && (listable(real) || !listable(asked))
}

/// The partial uploads this server is writing now, each with its folder
/// held: what the app removes when it quits ([`Partials::remove_all`]),
/// through those folders, whatever the transfers are doing. Nothing else
/// in the folder is ever deleted.
#[derive(Clone, Default)]
pub(crate) struct Partials(Arc<Mutex<Vec<Partial>>>);

/// A partial upload being written: its number, its folder, its name.
type Partial = (u64, Arc<platform::Folder>, String);

impl Partials {
    fn lock(&self) -> std::sync::MutexGuard<'_, Vec<Partial>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn add(&self, folder: &Arc<platform::Folder>, part: &str) -> u64 {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        let id = NEXT.fetch_add(1, Ordering::Relaxed);
        self.lock().push((id, folder.clone(), part.to_string()));
        id
    }

    fn forget(&self, id: u64) {
        self.lock().retain(|(each, _, _)| *each != id);
    }

    /// Removes every partial upload of this server: the number removed.
    pub(crate) fn remove_all(&self) -> usize {
        let partials = std::mem::take(&mut *self.lock());
        partials
            .iter()
            .filter(|(_, folder, part)| platform::remove(folder, part))
            .count()
    }
}

/// An upload being written: `<name>.enodix-partial` in its folder, until
/// [`Upload::finish`] gives it its name. Dropped before, it is removed.
pub(crate) struct Upload {
    folder: Arc<platform::Folder>,
    /// The folders below the served one, for the name it is saved as.
    prefix: Vec<String>,
    wanted: String,
    part: String,
    file: Option<File>,
    /// How far the file reaches.
    end: u64,
    /// Looked at as the file grows: others may be growing beside it.
    room: LocalRoom,
    finished: bool,
    partials: Partials,
    /// Its entry in `partials`.
    id: u64,
}

/// Starts an upload named `name` in the folder `root` (canonical), if the
/// disk has `needed` bytes free: a new partial file, never an existing one,
/// recorded in `partials` until it is whole or removed.
pub(crate) fn begin_upload(
    root: &Path,
    name: &str,
    needed: u64,
    partials: &Partials,
) -> Result<Upload, NameRefusal> {
    let parts = upload_parts(name)?;
    let (last, folders) = parts.split_last().ok_or(NameRefusal::Invalid("empty"))?;
    let folder = Arc::new(platform::open_folder(root, folders, false)?);
    if let Some(free) = free_space(folder.path()) {
        if free < needed {
            return Err(NameRefusal::NoSpace { free, needed });
        }
    }
    for copy in 1..=MAX_COPIES {
        let part = format!("{}{PARTIAL_SUFFIX}", numbered(last, copy));
        if part.len() > MAX_NAME + PARTIAL_SUFFIX.len() + 8 {
            return Err(NameRefusal::Invalid("too long"));
        }
        match platform::create_new(root, &folder, &part, UPLOAD_MODE) {
            Ok(file) => {
                // The folder is held, so the path still leads to it.
                crate::downloaded::mark(&folder.path().join(&part));
                let id = partials.add(&folder, &part);
                let room = LocalRoom::growing(folder.path());
                return Ok(Upload {
                    folder,
                    prefix: folders.iter().map(|f| f.to_string()).collect(),
                    wanted: last.to_string(),
                    part,
                    file: Some(file),
                    end: 0,
                    room,
                    finished: false,
                    partials: partials.clone(),
                    id,
                });
            }
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(NameRefusal::Io(error.to_string())),
        }
    }
    Err(NameRefusal::Taken)
}

impl Upload {
    pub(crate) fn write(&mut self, data: &[u8]) -> io::Result<()> {
        self.write_at(self.end, data)
    }

    /// Writes `data` at `offset` (SFTP: a client may write out of order).
    pub(crate) fn write_at(&mut self, offset: u64, data: &[u8]) -> io::Result<()> {
        match self.file.as_mut() {
            Some(file) => {
                file.seek(SeekFrom::Start(offset))?;
                file.write_all(data)?;
            }
            None => return Err(io::Error::other("the upload is closed")),
        }
        let end = self.end.max(offset.saturating_add(data.len() as u64));
        let grown = end - self.end;
        self.end = end;
        self.room
            .wrote(grown)
            .map_err(|_| io::Error::other("the disk is nearly full"))
    }

    /// The whole file gets its name: the one asked for, or `name (n)` if
    /// that is taken (an existing file is never replaced). The name it was
    /// saved as, relative to the served folder, with `/`.
    pub(crate) fn finish(mut self, root: &Path) -> Result<String, NameRefusal> {
        if let Some(file) = self.file.take() {
            file.sync_all().map_err(NameRefusal::of)?;
        }
        for copy in 1..=MAX_COPIES {
            let name = numbered(&self.wanted, copy);
            if name.len() > MAX_NAME {
                return Err(NameRefusal::Invalid("too long"));
            }
            // Taken first, so that nothing else can be replaced: the
            // rename then replaces only this empty file of ours.
            match platform::create_new(root, &self.folder, &name, UPLOAD_MODE) {
                Ok(reserved) => drop(reserved),
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(error) => return Err(NameRefusal::Io(error.to_string())),
            }
            if let Err(error) = platform::rename(&self.folder, &self.part, &name) {
                let _ = platform::remove(&self.folder, &name);
                return Err(NameRefusal::Io(error.to_string()));
            }
            self.finished = true;
            self.partials.forget(self.id);
            let mut saved = self.prefix.clone();
            saved.push(name);
            return Ok(saved.join("/"));
        }
        Err(NameRefusal::Taken)
    }
}

impl Drop for Upload {
    fn drop(&mut self) {
        if !self.finished {
            drop(self.file.take());
            let _ = platform::remove(&self.folder, &self.part);
            self.partials.forget(self.id);
        }
    }
}

/// The partial uploads (`*.enodix-partial`) found in `root` and its
/// folders (never following a link), relative to `root` with `/`: at most
/// `most`. Only listed, never removed: a file of the user's may end so.
pub(crate) fn find_partials(root: &Path, most: usize) -> Vec<String> {
    let mut found = Vec::new();
    let mut looked = 0;
    let mut folders = vec![(root.to_path_buf(), 0usize)];
    while let Some((folder, depth)) = folders.pop() {
        let Ok(entries) = fs::read_dir(&folder) else {
            continue;
        };
        for entry in entries.flatten() {
            looked += 1;
            if looked > MAX_CLEANING_ENTRIES || found.len() >= most {
                return found;
            }
            let Ok(metadata) = fs::symlink_metadata(entry.path()) else {
                continue;
            };
            if metadata.file_type().is_symlink() || platform::is_reparse_point(&metadata) {
                continue;
            }
            if metadata.is_dir() {
                if depth < MAX_DEPTH {
                    folders.push((entry.path(), depth + 1));
                }
            } else if metadata.is_file()
                && entry
                    .file_name()
                    .to_string_lossy()
                    .to_ascii_lowercase()
                    .ends_with(PARTIAL_SUFFIX)
            {
                if let Ok(relative) = entry.path().strip_prefix(root) {
                    let parts: Vec<String> = relative
                        .components()
                        .map(|part| part.as_os_str().to_string_lossy().into_owned())
                        .collect();
                    found.push(parts.join("/"));
                }
            }
        }
    }
    found.sort();
    found
}

/// The bytes free for this user on the disk of `path`; `None` if the
/// system does not say.
pub(crate) fn free_space(path: &Path) -> Option<u64> {
    platform::free_space(path)
}

/// A name as asked, fit for the log: control characters shown as `?`,
/// characters that show as nothing or turn the text around left out, cut
/// at [`MAX_NAME`] characters.
pub(crate) fn printable(name: &str) -> String {
    name.chars()
        .filter(|c| !invisible(*c))
        .take(MAX_NAME)
        .map(|c| if c.is_control() { '?' } else { c })
        .collect()
}

/// A folder of a tree the app writes into but does not trust (#358), and
/// every folder on the way, opened as themselves, never through a link or
/// junction ([`open_folder_creating`]).
pub(crate) struct HeldFolder(platform::Folder);

/// Opens the folder `folders` below `root` (canonical), creating each one
/// that is missing, without following a link or junction on the way: one
/// in the way is refused ([`NameRefusal::Link`]), and so is a file
/// ([`NameRefusal::NotFound`]). `folders` are single names, checked by the
/// caller.
pub(crate) fn open_folder_creating(
    root: &Path,
    folders: &[&str],
) -> Result<HeldFolder, NameRefusal> {
    platform::open_folder(root, folders, true).map(HeldFolder)
}

/// Whether the plain file `name` of `folder` holds `bytes` and nothing else,
/// read without following a link and only when it is as long. A link or
/// junction, a folder, or a file with other hard links is refused.
pub(crate) fn plain_file_holds(
    root: &Path,
    folder: &HeldFolder,
    name: &str,
    bytes: &[u8],
) -> Result<bool, NameRefusal> {
    let mut file = match platform::open_file(root, &folder.0, name) {
        Ok(file) => file,
        Err(NameRefusal::NotFound) => return Ok(false),
        Err(refusal) => return Err(refusal),
    };
    let metadata = file.metadata().map_err(NameRefusal::of)?;
    if !metadata.is_file() {
        return Err(NameRefusal::NotAFile);
    }
    if platform::links(&file).map_err(NameRefusal::of)? > 1 {
        return Err(NameRefusal::HardLinked);
    }
    if metadata.len() != bytes.len() as u64 {
        return Ok(false);
    }
    // One more, should it grow meanwhile.
    let held = read_up_to(&mut file, bytes.len() + 1).map_err(NameRefusal::of)?;
    Ok(held == bytes)
}

/// Puts `bytes` in the file `name` of `folder`: written whole to a new
/// file beside it first, then renamed over it, so that whatever stood
/// there (a link, a file with other hard links) is replaced as an entry of
/// the folder, never written through.
pub(crate) fn replace_file(
    root: &Path,
    folder: &HeldFolder,
    name: &str,
    bytes: &[u8],
) -> Result<(), NameRefusal> {
    for copy in 1..=MAX_COPIES {
        let part = format!(".{name}.{copy}{PARTIAL_SUFFIX}");
        let mut file = match platform::create_new(root, &folder.0, &part, STORE_MODE) {
            Ok(file) => file,
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(NameRefusal::Io(error.to_string())),
        };
        let written = file.write_all(bytes).and_then(|()| file.sync_all());
        drop(file);
        if let Err(error) = written.and_then(|()| platform::rename(&folder.0, &part, name)) {
            platform::remove(&folder.0, &part);
            return Err(NameRefusal::Io(error.to_string()));
        }
        return Ok(());
    }
    Err(NameRefusal::Taken)
}

#[cfg(windows)]
mod platform {
    use std::fs::{File, Metadata, OpenOptions};
    use std::io;
    use std::os::windows::ffi::OsStrExt;
    use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
    use std::os::windows::io::AsRawHandle;
    use std::path::{Path, PathBuf};

    use windows_sys::Win32::Storage::FileSystem::{
        GetDiskFreeSpaceExW, GetFileInformationByHandle, GetFinalPathNameByHandleW,
        BY_HANDLE_FILE_INFORMATION, FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_BACKUP_SEMANTICS,
        FILE_FLAG_OPEN_REPARSE_POINT, FILE_NAME_NORMALIZED, FILE_READ_ATTRIBUTES,
        FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE, VOLUME_NAME_DOS,
    };

    use super::{Look, NameRefusal};

    /// A folder below the served one, and every folder on the way held
    /// open: none can be renamed, deleted or swapped for a junction while
    /// it is.
    pub(super) struct Folder {
        path: PathBuf,
        held: Vec<File>,
    }

    impl Folder {
        pub(super) fn path(&self) -> &Path {
            &self.path
        }

        pub(super) fn metadata(&self) -> Result<Metadata, NameRefusal> {
            match self.held.last() {
                Some(folder) => folder.metadata().map_err(NameRefusal::of),
                None => Err(NameRefusal::NotFound),
            }
        }
    }

    pub(super) fn is_reparse_point(metadata: &Metadata) -> bool {
        metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
    }

    /// The handle's path as the system resolves it.
    fn final_path(file: &File) -> io::Result<PathBuf> {
        let mut buffer = vec![0u16; 512];
        loop {
            // SAFETY: a valid handle and a buffer of the length given.
            let length = unsafe {
                GetFinalPathNameByHandleW(
                    file.as_raw_handle(),
                    buffer.as_mut_ptr(),
                    buffer.len() as u32,
                    FILE_NAME_NORMALIZED | VOLUME_NAME_DOS,
                )
            } as usize;
            if length == 0 {
                return Err(io::Error::last_os_error());
            }
            if length < buffer.len() {
                return Ok(PathBuf::from(String::from_utf16_lossy(&buffer[..length])));
            }
            buffer = vec![0u16; length + 1];
        }
    }

    /// `file` is inside `root` as the system resolves it.
    fn check_inside(root: &Path, file: &File) -> Result<(), NameRefusal> {
        let real = final_path(file).map_err(NameRefusal::of)?;
        if real.starts_with(root) {
            Ok(())
        } else {
            Err(NameRefusal::Outside)
        }
    }

    /// `file`, opened as `asked`, has that name itself (`super::same_name`),
    /// not only as its 8.3 short name or a case folded alike: asked of the
    /// handle, so nothing can be swapped in between.
    fn check_named(file: &File, asked: &str) -> Result<(), NameRefusal> {
        let real = final_path(file).map_err(NameRefusal::of)?;
        let real = real
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_default();
        if super::same_name(&real, asked) {
            Ok(())
        } else {
            Err(NameRefusal::Invalid(
                "not the file's own name (a short 8.3 name, say)",
            ))
        }
    }

    fn open_dir(path: &Path) -> Result<File, NameRefusal> {
        let dir = OpenOptions::new()
            .read(true)
            .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
            .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
            .open(path)
            .map_err(NameRefusal::of)?;
        let metadata = dir.metadata().map_err(NameRefusal::of)?;
        if is_reparse_point(&metadata) {
            return Err(NameRefusal::Link);
        }
        if !metadata.is_dir() {
            return Err(NameRefusal::NotFound);
        }
        Ok(dir)
    }

    /// `create`: each missing folder is made, in its parent, which is
    /// held open (and checked) by then.
    pub(super) fn open_folder(
        root: &Path,
        folders: &[&str],
        create: bool,
    ) -> Result<Folder, NameRefusal> {
        let mut path = root.to_path_buf();
        let mut held = vec![open_dir(&path)?];
        for folder in folders {
            path.push(folder);
            if create {
                match std::fs::create_dir(&path) {
                    Ok(()) => {}
                    // A link or a file there is refused when opened.
                    Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
                    Err(error) => return Err(NameRefusal::of(error)),
                }
            }
            let dir = open_dir(&path)?;
            check_named(&dir, folder)?;
            held.push(dir);
        }
        if let Some(last) = held.last() {
            check_inside(root, last)?;
        }
        Ok(Folder { path, held })
    }

    /// What `name` of `folder` is, opened as itself (never followed), for
    /// its attributes only, and inside `root`.
    pub(super) fn look(root: &Path, folder: &Folder, name: &str) -> Result<Look, NameRefusal> {
        let opened = OpenOptions::new()
            .access_mode(FILE_READ_ATTRIBUTES)
            .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE)
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT | FILE_FLAG_BACKUP_SEMANTICS)
            .open(folder.path.join(name))
            .map_err(NameRefusal::of)?;
        let metadata = opened.metadata().map_err(NameRefusal::of)?;
        if is_reparse_point(&metadata) {
            return Err(NameRefusal::Link);
        }
        check_inside(root, &opened)?;
        check_named(&opened, name)?;
        if !metadata.is_file() && !metadata.is_dir() {
            return Err(NameRefusal::NotAFile);
        }
        Ok(Look::of(&metadata))
    }

    /// The plain files and folders of `folder` (held open: its path still
    /// names it), at most `most`; whether there were more.
    pub(super) fn list(folder: &Folder, most: usize) -> io::Result<(Vec<(String, Look)>, bool)> {
        let mut found = Vec::new();
        for (looked, entry) in std::fs::read_dir(&folder.path)?.enumerate() {
            if looked >= super::MAX_CLEANING_ENTRIES {
                return Ok((found, true));
            }
            let Ok(entry) = entry else { continue };
            let Ok(name) = entry.file_name().into_string() else {
                continue;
            };
            // From the listing itself: a link is not followed.
            let Ok(metadata) = entry.metadata() else {
                continue;
            };
            if is_reparse_point(&metadata)
                || !(metadata.is_file() || metadata.is_dir())
                || !super::listable(&name)
            {
                continue;
            }
            if found.len() >= most {
                return Ok((found, true));
            }
            found.push((name, Look::of(&metadata)));
        }
        Ok((found, false))
    }

    pub(super) fn open_file(root: &Path, folder: &Folder, name: &str) -> Result<File, NameRefusal> {
        let file = OpenOptions::new()
            .read(true)
            .share_mode(FILE_SHARE_READ)
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT | FILE_FLAG_BACKUP_SEMANTICS)
            .open(folder.path.join(name))
            .map_err(NameRefusal::of)?;
        let metadata = file.metadata().map_err(NameRefusal::of)?;
        if is_reparse_point(&metadata) {
            return Err(NameRefusal::Link);
        }
        check_inside(root, &file)?;
        check_named(&file, name)?;
        Ok(file)
    }

    pub(super) fn create_new(
        root: &Path,
        folder: &Folder,
        name: &str,
        _mode: u32,
    ) -> io::Result<File> {
        let path = folder.path.join(name);
        let file = OpenOptions::new()
            .write(true)
            .create_new(true)
            // Deletable while open: the app's exit removes a partial
            // upload whose transfer has not ended yet.
            .share_mode(FILE_SHARE_READ | FILE_SHARE_DELETE)
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
            .open(&path)?;
        if check_inside(root, &file).is_err() {
            drop(file);
            let _ = std::fs::remove_file(&path);
            return Err(io::Error::other("outside the served folder"));
        }
        Ok(file)
    }

    pub(super) fn rename(folder: &Folder, from: &str, to: &str) -> io::Result<()> {
        std::fs::rename(folder.path.join(from), folder.path.join(to))
    }

    /// How many names the file has (hard links).
    pub(super) fn links(file: &File) -> io::Result<u32> {
        // SAFETY: zeroes are a valid value of this plain struct.
        let mut info: BY_HANDLE_FILE_INFORMATION = unsafe { std::mem::zeroed() };
        // SAFETY: a valid handle and a buffer of the right type.
        if unsafe { GetFileInformationByHandle(file.as_raw_handle(), &mut info) } == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(info.nNumberOfLinks)
    }

    /// Removes `name` from the folder, which is held open, so that the
    /// path still names it.
    pub(super) fn remove(folder: &Folder, name: &str) -> bool {
        std::fs::remove_file(folder.path.join(name)).is_ok()
    }

    pub(super) fn free_space(path: &Path) -> Option<u64> {
        let wide: Vec<u16> = path.as_os_str().encode_wide().chain(Some(0)).collect();
        let (mut free, mut size) = (0u64, 0u64);
        // SAFETY: a NUL-ended path and pointers to two u64; the free space
        // of all users is not asked for.
        let ok = unsafe {
            GetDiskFreeSpaceExW(wide.as_ptr(), &mut free, &mut size, std::ptr::null_mut())
        };
        // A disk of no size at all does not say.
        (ok != 0 && size != 0).then_some(free)
    }
}

#[cfg(unix)]
mod platform {
    use std::ffi::{CStr, CString};
    use std::fs::{File, Metadata};
    use std::io;
    use std::os::unix::ffi::OsStrExt;
    use std::os::unix::io::{AsRawFd, FromRawFd};
    use std::path::{Path, PathBuf};
    use std::time::{Duration, UNIX_EPOCH};

    use super::{Look, NameRefusal};

    /// A folder below the served one, opened from the one before it,
    /// never through a link.
    pub(super) struct Folder {
        path: PathBuf,
        dir: File,
    }

    impl Folder {
        pub(super) fn path(&self) -> &Path {
            &self.path
        }

        pub(super) fn metadata(&self) -> Result<Metadata, NameRefusal> {
            self.dir.metadata().map_err(NameRefusal::of)
        }
    }

    /// `name` of `dir` as `fstatat` gives it, not following a link.
    fn stat_at(dir: &File, name: &CStr) -> io::Result<libc::stat> {
        let mut stat: libc::stat = unsafe { std::mem::zeroed() };
        // SAFETY: a valid descriptor, a NUL-ended name and a stat buffer.
        let result = unsafe {
            libc::fstatat(
                dir.as_raw_fd(),
                name.as_ptr(),
                &mut stat,
                libc::AT_SYMLINK_NOFOLLOW,
            )
        };
        if result != 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(stat)
    }

    /// A plain file's or folder's look; `None` for anything else.
    fn look_of(stat: &libc::stat) -> Option<Look> {
        let kind = stat.st_mode & libc::S_IFMT;
        if kind != libc::S_IFREG && kind != libc::S_IFDIR {
            return None;
        }
        let folder = kind == libc::S_IFDIR;
        Some(Look {
            folder,
            size: if folder {
                0
            } else {
                stat.st_size.max(0) as u64
            },
            modified: u64::try_from(stat.st_mtime)
                .ok()
                .map(|seconds| UNIX_EPOCH + Duration::from_secs(seconds)),
        })
    }

    pub(super) fn look(_root: &Path, folder: &Folder, name: &str) -> Result<Look, NameRefusal> {
        let c = c_name(name).map_err(NameRefusal::of)?;
        let stat = stat_at(&folder.dir, &c).map_err(NameRefusal::of)?;
        if stat.st_mode & libc::S_IFMT == libc::S_IFLNK {
            return Err(NameRefusal::Link);
        }
        look_of(&stat).ok_or(NameRefusal::NotAFile)
    }

    /// The plain files and folders of `folder`, read through its own
    /// descriptor (never its path again), at most `most`; whether there
    /// were more.
    pub(super) fn list(folder: &Folder, most: usize) -> io::Result<(Vec<(String, Look)>, bool)> {
        // SAFETY: duplicating a valid descriptor; the copy is the
        // listing's, closed by `closedir` below.
        let fd = unsafe { libc::dup(folder.dir.as_raw_fd()) };
        if fd < 0 {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: a valid descriptor of a folder, owned from here by the
        // stream (or closed when it cannot be made).
        let stream = unsafe { libc::fdopendir(fd) };
        if stream.is_null() {
            let error = io::Error::last_os_error();
            // SAFETY: the descriptor duplicated above, not owned elsewhere.
            unsafe { libc::close(fd) };
            return Err(error);
        }
        // The copy shares its position with the folder's descriptor.
        // SAFETY: a valid stream.
        unsafe { libc::rewinddir(stream) };
        let mut found = Vec::new();
        let mut cut = false;
        let mut looked = 0;
        loop {
            // SAFETY: a valid stream; the entry stays valid until the
            // next call, and is copied before it.
            let entry = unsafe { libc::readdir(stream) };
            if entry.is_null() {
                break;
            }
            looked += 1;
            if looked > super::MAX_CLEANING_ENTRIES {
                cut = true;
                break;
            }
            // SAFETY: `d_name` is NUL-ended within the entry.
            let c = unsafe { CStr::from_ptr((*entry).d_name.as_ptr()) }.to_owned();
            let Ok(name) = c.to_str() else { continue };
            if name == "." || name == ".." || !super::listable(name) {
                continue;
            }
            let Ok(stat) = stat_at(&folder.dir, &c) else {
                continue;
            };
            let Some(look) = look_of(&stat) else { continue };
            if found.len() >= most {
                cut = true;
                break;
            }
            found.push((name.to_string(), look));
        }
        // SAFETY: the stream opened above, closed once.
        unsafe { libc::closedir(stream) };
        Ok((found, cut))
    }

    pub(super) fn is_reparse_point(_metadata: &Metadata) -> bool {
        false
    }

    fn c_name(name: &str) -> io::Result<CString> {
        CString::new(name).map_err(|_| io::Error::from(io::ErrorKind::InvalidInput))
    }

    fn openat(dir: &File, name: &str, flags: libc::c_int, mode: libc::c_uint) -> io::Result<File> {
        let name = c_name(name)?;
        // SAFETY: a valid folder descriptor and a NUL-ended name; the
        // descriptor returned is ours alone.
        let fd = unsafe {
            libc::openat(
                dir.as_raw_fd(),
                name.as_ptr(),
                flags | libc::O_CLOEXEC | libc::O_NOFOLLOW,
                mode,
            )
        };
        if fd < 0 {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: `fd` was just opened and nothing else owns it.
        Ok(unsafe { File::from_raw_fd(fd) })
    }

    /// Whether `name` in `dir` is a symbolic link.
    fn is_link(dir: &File, name: &str) -> bool {
        let Ok(c) = c_name(name) else { return false };
        stat_at(dir, &c).is_ok_and(|stat| (stat.st_mode & libc::S_IFMT) == libc::S_IFLNK)
    }

    fn refusal(dir: &File, name: &str, error: io::Error) -> NameRefusal {
        if error.raw_os_error() == Some(libc::ELOOP) || is_link(dir, name) {
            return NameRefusal::Link;
        }
        match error.raw_os_error() {
            Some(libc::ENOTDIR) => NameRefusal::NotFound,
            _ => NameRefusal::of(error),
        }
    }

    /// `create`: each missing folder is made in the one before, by its
    /// descriptor.
    pub(super) fn open_folder(
        root: &Path,
        folders: &[&str],
        create: bool,
    ) -> Result<Folder, NameRefusal> {
        let root_c = CString::new(root.as_os_str().as_bytes())
            .map_err(|_| NameRefusal::Invalid("the folder's path"))?;
        // SAFETY: a NUL-ended path; the descriptor returned is ours alone.
        let fd = unsafe {
            libc::open(
                root_c.as_ptr(),
                libc::O_RDONLY | libc::O_DIRECTORY | libc::O_CLOEXEC,
            )
        };
        if fd < 0 {
            return Err(NameRefusal::of(io::Error::last_os_error()));
        }
        // SAFETY: just opened, owned by nothing else.
        let mut dir = unsafe { File::from_raw_fd(fd) };
        let mut path = root.to_path_buf();
        for folder in folders {
            if create {
                mkdirat(&dir, folder).map_err(|error| refusal(&dir, folder, error))?;
            }
            let next = openat(&dir, folder, libc::O_RDONLY | libc::O_DIRECTORY, 0)
                .map_err(|error| refusal(&dir, folder, error))?;
            path.push(folder);
            dir = next;
        }
        Ok(Folder { path, dir })
    }

    /// Makes the folder `name` in `dir`; one already there (or anything
    /// else of that name, refused when opened) is left as it is.
    fn mkdirat(dir: &File, name: &str) -> io::Result<()> {
        let c = c_name(name)?;
        // SAFETY: a valid folder descriptor and a NUL-ended name.
        if unsafe { libc::mkdirat(dir.as_raw_fd(), c.as_ptr(), 0o755) } != 0 {
            let error = io::Error::last_os_error();
            if error.raw_os_error() != Some(libc::EEXIST) {
                return Err(error);
            }
        }
        Ok(())
    }

    /// How many names the file has (hard links).
    pub(super) fn links(file: &File) -> io::Result<u64> {
        use std::os::unix::fs::MetadataExt;
        Ok(file.metadata()?.nlink())
    }

    pub(super) fn open_file(
        _root: &Path,
        folder: &Folder,
        name: &str,
    ) -> Result<File, NameRefusal> {
        // Not blocking on a named pipe: anything but a plain file is
        // refused once open.
        openat(&folder.dir, name, libc::O_RDONLY | libc::O_NONBLOCK, 0)
            .map_err(|error| refusal(&folder.dir, name, error))
    }

    pub(super) fn create_new(
        _root: &Path,
        folder: &Folder,
        name: &str,
        mode: libc::c_uint,
    ) -> io::Result<File> {
        openat(
            &folder.dir,
            name,
            libc::O_WRONLY | libc::O_CREAT | libc::O_EXCL,
            mode,
        )
    }

    pub(super) fn rename(folder: &Folder, from: &str, to: &str) -> io::Result<()> {
        let (from, to) = (c_name(from)?, c_name(to)?);
        let fd = folder.dir.as_raw_fd();
        // SAFETY: a valid folder descriptor and NUL-ended names.
        if unsafe { libc::renameat(fd, from.as_ptr(), fd, to.as_ptr()) } != 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }

    pub(super) fn remove(folder: &Folder, name: &str) -> bool {
        let Ok(name) = c_name(name) else {
            return false;
        };
        // SAFETY: a valid folder descriptor and a NUL-ended name.
        unsafe { libc::unlinkat(folder.dir.as_raw_fd(), name.as_ptr(), 0) == 0 }
    }

    pub(super) fn free_space(path: &Path) -> Option<u64> {
        let path = CString::new(path.as_os_str().as_bytes()).ok()?;
        let mut stat: libc::statvfs = unsafe { std::mem::zeroed() };
        // SAFETY: a NUL-ended path and a statvfs buffer.
        if unsafe { libc::statvfs(path.as_ptr(), &mut stat) } != 0 {
            return None;
        }
        // A file system of no size at all does not say.
        if stat.f_blocks == 0 {
            return None;
        }
        Some((stat.f_bavail as u64).saturating_mul(stat.f_frsize as u64))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Whatever was free as it began: other uploads may have filled the
    /// disk since.
    #[test]
    fn an_upload_ends_when_the_disk_is_nearly_full() {
        let folder = tempfile::TempDir::new().unwrap();
        let root = folder.path().canonicalize().unwrap();
        let mut upload = begin_upload(&root, "r1.cfg", 0, &Partials::default()).unwrap();
        upload.room = LocalRoom::growing_with(&root, |_| Some(0));
        let block = vec![0; 256 * 1024];
        let refused = (0..8).find_map(|_| upload.write(&block).err()).unwrap();
        assert_eq!(refused.to_string(), "the disk is nearly full");
        drop(upload);
        assert_eq!(fs::read_dir(&root).unwrap().count(), 0);
    }

    #[test]
    fn a_path_is_a_name_inside_the_folder() {
        assert_eq!(inside("/"), Ok(None));
        assert_eq!(inside(""), Ok(None));
        assert_eq!(inside("."), Ok(None));
        assert_eq!(inside("/r1.cfg"), Ok(Some("r1.cfg".into())));
        assert_eq!(
            inside("//images/./ios.bin"),
            Ok(Some("images/ios.bin".into()))
        );
        // Left for `names` to refuse.
        assert_eq!(inside("/../secret"), Ok(Some("../secret".into())));
    }

    #[test]
    fn a_real_path_never_leaves_the_folder() {
        assert_eq!(real_path("."), Ok("/".into()));
        assert_eq!(real_path(""), Ok("/".into()));
        assert_eq!(real_path("/images/../r1.cfg"), Ok("/r1.cfg".into()));
        assert_eq!(real_path("images/./a/"), Ok("/images/a".into()));
        assert_eq!(real_path(".."), Err(NameRefusal::Outside));
        assert_eq!(real_path("/a/../../b"), Err(NameRefusal::Outside));
    }

    #[test]
    fn names_that_leave_the_folder_or_name_a_device_are_refused() {
        for name in [
            "../a",
            "a/../../b",
            "..\\a",
            "/etc/passwd",
            "\\a",
            "\\\\server\\share\\a",
            "C:\\Windows\\win.ini",
            "C:a",
            "a.txt:stream",
        ] {
            assert_eq!(parts(name), Err(NameRefusal::Outside), "{name}");
        }
        for name in [
            "",
            "CON",
            "nul.txt",
            "com1",
            "Lpt9.cfg",
            "a/aux",
            "a.",
            "a ",
            "a//b",
            "./a",
            "a\u{1}",
            "a?",
            "a*",
            "a\u{202E}gpj.exe",
            "a\u{200B}b",
            // The one rule for device names (#351): blank-looking ones and
            // a leading blank too.
            "\u{3164}",
            "a/\u{2800}.cfg",
            "\u{0600}a",
            " lead.cfg",
            "r1.cfg.enodix-partial",
            "R1.CFG.ENODIX-PARTIAL",
        ] {
            assert!(
                matches!(parts(name), Err(NameRefusal::Invalid(_))),
                "{name:?}"
            );
        }
        assert_eq!(parts("configs/r1.cfg"), Ok(vec!["configs", "r1.cfg"]));
        assert_eq!(parts("c2900.bin"), Ok(vec!["c2900.bin"]));
        assert_eq!(parts("console.cfg"), Ok(vec!["console.cfg"]));
    }

    #[test]
    fn an_upload_takes_no_name_a_program_reads_by_itself() {
        for name in [
            ".profile",
            ".ssh/keys",
            "a/.git/x",
            "r1.lnk",
            "a/notes.url",
            "desktop.ini",
        ] {
            assert!(parts(name).is_ok(), "{name}");
            assert!(
                matches!(upload_parts(name), Err(NameRefusal::Invalid(_))),
                "{name}"
            );
        }
        assert_eq!(
            upload_parts("configs/r1.cfg"),
            Ok(vec!["configs", "r1.cfg"])
        );
    }

    #[cfg(unix)]
    #[test]
    fn an_upload_is_the_users_alone() {
        use std::os::unix::fs::PermissionsExt;
        let folder = tempfile::TempDir::new().unwrap();
        let root = folder.path().canonicalize().unwrap();
        let mode = |name: &str| root.join(name).metadata().unwrap().permissions().mode() & 0o777;
        let mut upload = begin_upload(&root, "r1.cfg", 0, &Partials::default()).unwrap();
        upload.write(b"hostname r1\n").unwrap();
        assert_eq!(mode("r1.cfg.enodix-partial"), 0o600);
        assert_eq!(upload.finish(&root).unwrap(), "r1.cfg");
        assert_eq!(mode("r1.cfg"), 0o600);
    }

    /// The file is far larger than the memory a test may take. On Windows it
    /// takes its whole length on the disk.
    #[test]
    fn a_kept_file_of_another_length_is_not_read() {
        let folder = tempfile::TempDir::new().unwrap();
        let root = folder.path().canonicalize().unwrap();
        let held = open_folder_creating(&root, &[]).unwrap();
        let holds = |name: &str, bytes: &[u8]| plain_file_holds(&root, &held, name, bytes).unwrap();
        let length = if cfg!(windows) { 1 << 32 } else { 1 << 40 };
        File::create(root.join("large.cfg"))
            .and_then(|file| file.set_len(length))
            .unwrap();
        assert!(!holds("large.cfg", b"hostname r1\n"));
        fs::write(root.join("r1.cfg"), "hostname r1\n").unwrap();
        assert!(holds("r1.cfg", b"hostname r1\n"));
        assert!(!holds("r1.cfg", b"hostname r2\n"));
        assert!(!holds("r2.cfg", b""));
    }

    #[test]
    fn the_log_shows_no_character_that_hides_or_turns_the_text() {
        assert_eq!(printable("evil\u{202E}gpj.exe"), "evilgpj.exe");
        assert_eq!(printable("a\u{200B}\u{2066}b\u{1}"), "ab?");
    }

    #[test]
    fn copies_are_numbered_before_the_extension() {
        assert_eq!(numbered("r1.cfg", 1), "r1.cfg");
        assert_eq!(numbered("r1.cfg", 2), "r1 (2).cfg");
        assert_eq!(numbered("startup", 3), "startup (3)");
        assert_eq!(numbered(".hidden", 2), ".hidden (2)");
    }

    #[test]
    fn a_file_is_served_only_by_its_own_name_but_for_case() {
        assert!(same_name("r1.cfg", "r1.cfg"));
        assert!(same_name("R1.cfg", "r1.CFG"));
        assert!(same_name("Ärger.txt", "ärger.TXT"));
        // A short name opening a file of another name.
        assert!(!same_name("r1.cfg.enodix-partial", "R1CFG~1.ENO"));
        assert!(!same_name(" leading.txt", "LEADIN~1.TXT"));
        assert!(!same_name("longconfiguration.txt", "LONGCO~1.TXT"));
        // A character folded to another that the rule would refuse.
        assert!(!same_name(
            "r1.cfg.enodix-partial",
            "r1.cfg.enod\u{131}x-partial"
        ));
        // The git store's own names, refused by the rule either way.
        assert!(same_name(
            ".r1.cfg.1.enodix-partial",
            ".r1.cfg.1.enodix-partial"
        ));
    }

    #[test]
    fn the_free_space_of_a_folder_is_known() {
        let folder = std::env::temp_dir();
        assert!(free_space(&folder).is_some_and(|free| free > 0));
    }
}
