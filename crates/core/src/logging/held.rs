//! Folders of the log folder and of the one for copies, which others may be
//! able to write: each is opened from the one above it, never through a link
//! or junction, and stays the one that was opened while its files are opened,
//! renamed or removed, whatever takes its place meanwhile. Only the folder
//! the user chose may be a link.

use std::fs::File;
use std::io;
use std::path::{Path, PathBuf};

use super::integrity::Access;

/// A folder that is held, and its path.
#[derive(Debug)]
pub(super) struct Held {
    path: PathBuf,
    folder: platform::Folder,
}

impl Held {
    /// The folder `folders` below `root`; those missing are made with
    /// `create`, only this user's.
    pub(super) fn open(root: &Path, folders: &[&str], create: bool) -> io::Result<Self> {
        let mut held = Self {
            path: root.to_path_buf(),
            folder: platform::root(root)?,
        };
        for name in folders {
            held.path.push(name);
            platform::enter(&mut held.folder, &held.path, name, create)
                .map_err(|error| explained(error, &held.path))?;
        }
        Ok(held)
    }

    /// Opens the plain file `name`, never through a link.
    pub(super) fn file(&self, name: &str, access: Access) -> io::Result<File> {
        let path = self.path.join(name);
        let file = platform::file(&self.folder, &path, name, access)?;
        if !file.metadata()?.file_type().is_file() {
            return Err(io::Error::other(format!(
                "{} is not a plain file",
                path.display()
            )));
        }
        Ok(file)
    }

    /// Whether there is anything called `name`.
    pub(super) fn has(&self, name: &str) -> bool {
        platform::has(&self.folder, &self.path.join(name), name)
    }

    /// Renames `from`, in this folder, to `name` of the folder `to`.
    pub(super) fn rename(&self, from: &str, to: &Self, name: &str) -> io::Result<()> {
        platform::rename(
            (&self.folder, &self.path.join(from), from),
            (&to.folder, &to.path.join(name), name),
        )
    }

    /// Removes the file `name`.
    pub(super) fn remove(&self, name: &str) -> io::Result<()> {
        platform::remove(&self.folder, &self.path.join(name), name)
    }
}

/// Refuses `folder`, below `root`, if it or a folder on the way to it is a
/// link or a junction. What is not there is none.
pub(super) fn check_links(root: &Path, folder: &Path) -> io::Result<()> {
    let Ok(below) = folder.strip_prefix(root) else {
        return Ok(());
    };
    let mut path = root.to_path_buf();
    for part in below.components() {
        path.push(part);
        match std::fs::symlink_metadata(&path) {
            Ok(metadata) if metadata.file_type().is_symlink() => {
                return Err(io::Error::other(format!(
                    "{} is a link, and links in the log folder are not followed",
                    path.display()
                )))
            }
            Ok(_) => {}
            Err(error) if error.kind() == io::ErrorKind::NotFound => break,
            Err(error) => return Err(error),
        }
    }
    Ok(())
}

/// `error` of opening the folder at `path`, in words if a link or a file is
/// there.
fn explained(error: io::Error, path: &Path) -> io::Error {
    match std::fs::symlink_metadata(path) {
        Ok(metadata) if !metadata.is_dir() => io::Error::other(format!(
            "{} is a link or a file, not a folder",
            path.display()
        )),
        _ => error,
    }
}

#[cfg(unix)]
mod platform {
    use std::ffi::CString;
    use std::fs::File;
    use std::io;
    use std::os::unix::io::{AsRawFd, FromRawFd};
    use std::path::Path;

    use super::Access;

    pub(super) type Folder = File;

    /// How a folder is opened, only to reach what is in it: on Linux also one
    /// that the user may not list.
    #[cfg(target_os = "linux")]
    const FOLDER: libc::c_int = libc::O_PATH | libc::O_DIRECTORY;
    #[cfg(not(target_os = "linux"))]
    const FOLDER: libc::c_int = libc::O_RDONLY | libc::O_DIRECTORY;

    pub(super) fn root(path: &Path) -> io::Result<Folder> {
        use std::os::unix::fs::OpenOptionsExt;
        std::fs::OpenOptions::new()
            .read(true)
            .custom_flags(FOLDER | libc::O_CLOEXEC)
            .open(path)
    }

    fn c_name(name: &str) -> io::Result<CString> {
        CString::new(name).map_err(|_| io::ErrorKind::InvalidInput.into())
    }

    fn done(result: libc::c_int) -> io::Result<()> {
        if result == 0 {
            Ok(())
        } else {
            Err(io::Error::last_os_error())
        }
    }

    fn open_at(folder: &File, name: &str, flags: libc::c_int) -> io::Result<File> {
        let name = c_name(name)?;
        let flags = flags | libc::O_NOFOLLOW | libc::O_CLOEXEC;
        let mode: libc::c_uint = 0o600;
        // SAFETY: a valid folder descriptor and a NUL-ended name; the
        // descriptor returned is ours alone.
        let fd = unsafe { libc::openat(folder.as_raw_fd(), name.as_ptr(), flags, mode) };
        if fd < 0 {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: just opened, owned by nothing else.
        Ok(unsafe { File::from_raw_fd(fd) })
    }

    pub(super) fn enter(
        folder: &mut Folder,
        _path: &Path,
        name: &str,
        create: bool,
    ) -> io::Result<()> {
        let mut next = open_at(folder, name, FOLDER);
        let is_missing = |error: &io::Error| error.kind() == io::ErrorKind::NotFound;
        if create && next.as_ref().is_err_and(is_missing) {
            let name_c = c_name(name)?;
            // SAFETY: a valid folder descriptor and a NUL-ended name.
            let made = done(unsafe { libc::mkdirat(folder.as_raw_fd(), name_c.as_ptr(), 0o700) });
            match made {
                Err(error) if error.kind() != io::ErrorKind::AlreadyExists => return Err(error),
                _ => next = open_at(folder, name, FOLDER),
            }
        }
        *folder = next?;
        Ok(())
    }

    pub(super) fn file(
        folder: &Folder,
        _path: &Path,
        name: &str,
        access: Access,
    ) -> io::Result<File> {
        let flags = match access {
            Access::Read => libc::O_RDONLY,
            Access::Write => libc::O_RDWR,
            Access::Create => libc::O_RDWR | libc::O_CREAT,
        };
        // A FIFO is not waited for.
        open_at(folder, name, flags | libc::O_NONBLOCK)
    }

    pub(super) fn has(folder: &Folder, _path: &Path, name: &str) -> bool {
        let Ok(name) = c_name(name) else {
            return false;
        };
        // SAFETY: zeroes are a valid value of this plain struct.
        let mut stat: libc::stat = unsafe { std::mem::zeroed() };
        let flags = libc::AT_SYMLINK_NOFOLLOW;
        // SAFETY: a valid folder descriptor, a NUL-ended name and a buffer.
        done(unsafe { libc::fstatat(folder.as_raw_fd(), name.as_ptr(), &mut stat, flags) }).is_ok()
    }

    pub(super) fn rename(
        (from, _, name): (&Folder, &Path, &str),
        (to, _, new): (&Folder, &Path, &str),
    ) -> io::Result<()> {
        let (name, new) = (c_name(name)?, c_name(new)?);
        let (from, to) = (from.as_raw_fd(), to.as_raw_fd());
        // SAFETY: valid folder descriptors and NUL-ended names.
        done(unsafe { libc::renameat(from, name.as_ptr(), to, new.as_ptr()) })
    }

    pub(super) fn remove(folder: &Folder, _path: &Path, name: &str) -> io::Result<()> {
        let name = c_name(name)?;
        // SAFETY: a valid folder descriptor and a NUL-ended name.
        done(unsafe { libc::unlinkat(folder.as_raw_fd(), name.as_ptr(), 0) })
    }
}

/// The folders on the way are held open, so that none can be renamed or
/// removed, nor a junction take its place: their paths stay good.
#[cfg(windows)]
mod platform {
    use std::fs::{self, File, OpenOptions};
    use std::io;
    use std::os::windows::fs::OpenOptionsExt;
    use std::path::Path;

    use windows_sys::Win32::Storage::FileSystem::{
        FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT, FILE_READ_ATTRIBUTES,
        FILE_SHARE_READ, FILE_SHARE_WRITE,
    };

    use super::Access;

    pub(super) type Folder = Vec<File>;

    pub(super) fn root(path: &Path) -> io::Result<Folder> {
        fs::metadata(path).map(|_| Vec::new())
    }

    pub(super) fn enter(
        folder: &mut Folder,
        path: &Path,
        _name: &str,
        create: bool,
    ) -> io::Result<()> {
        if create {
            match crate::private::make_folder(path) {
                Err(error) if error.kind() != io::ErrorKind::AlreadyExists => return Err(error),
                _ => {}
            }
        }
        let opened = OpenOptions::new()
            .access_mode(FILE_READ_ATTRIBUTES | FILE_LIST)
            .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
            .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
            .open(path)?;
        // Not of a link: it is one itself.
        if !opened.metadata()?.is_dir() {
            return Err(io::ErrorKind::NotADirectory.into());
        }
        folder.push(opened);
        Ok(())
    }

    /// The right to list a folder: with the attributes alone, the share mode
    /// would hold nothing.
    const FILE_LIST: u32 = 1;

    pub(super) fn file(
        _folder: &Folder,
        path: &Path,
        _name: &str,
        access: Access,
    ) -> io::Result<File> {
        OpenOptions::new()
            .read(true)
            .write(access != Access::Read)
            .create(access == Access::Create)
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
            .open(path)
    }

    pub(super) fn has(_folder: &Folder, path: &Path, _name: &str) -> bool {
        fs::symlink_metadata(path).is_ok()
    }

    pub(super) fn rename(
        (_, from, _): (&Folder, &Path, &str),
        (_, to, _): (&Folder, &Path, &str),
    ) -> io::Result<()> {
        fs::rename(from, to)
    }

    pub(super) fn remove(_folder: &Folder, path: &Path, _name: &str) -> io::Result<()> {
        fs::remove_file(path)
    }
}

#[cfg(all(test, unix))]
mod tests {
    use std::fs;
    use std::io::Write;
    use std::os::unix::fs::symlink;

    use super::*;

    #[test]
    fn a_folder_stays_the_one_opened_whatever_takes_its_place() {
        let temp = tempfile::TempDir::new().unwrap();
        let root = temp.path().join("logs");
        let other = temp.path().join("other");
        fs::create_dir_all(root.join("r1")).unwrap();
        fs::create_dir(&other).unwrap();
        fs::write(other.join("a"), "theirs").unwrap();
        let held = Held::open(&root, &["r1"], false).unwrap();
        fs::rename(root.join("r1"), root.join("was")).unwrap();
        symlink(&other, root.join("r1")).unwrap();

        let mut file = held.file("a", Access::Create).unwrap();
        file.write_all(b"mine").unwrap();
        held.rename("a", &held, "b").unwrap();
        assert!(held.has("b") && !held.has("a"));
        assert_eq!(fs::read(root.join("was/b")).unwrap(), b"mine");
        held.remove("b").unwrap();
        assert_eq!(fs::read(other.join("a")).unwrap(), b"theirs");
        assert_eq!(fs::read_dir(&other).unwrap().count(), 1);

        // Nor is it opened through the link from now on; the root may be one.
        let error = Held::open(&root, &["r1"], true).unwrap_err();
        assert!(error.to_string().contains("is a link"), "{error}");
        let link = temp.path().join("link");
        symlink(&root, &link).unwrap();
        Held::open(&link, &["was"], false).unwrap();
        symlink(other.join("a"), root.join("was/c")).unwrap();
        let held = Held::open(&root, &["was"], false).unwrap();
        assert!(held.file("c", Access::Read).is_err());
    }
}
