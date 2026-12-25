//! Putting a file in place under a name only if nothing has that name yet
//! (#412): imports write a new host beside its file, then move it here, and
//! never over a file someone else created meanwhile. Session logs that move
//! with their host use it too (#618).

use std::io;
use std::path::Path;

/// Renames `from` to `to` if nothing is at `to`; fails with
/// [`io::ErrorKind::AlreadyExists`] otherwise. One step on Windows
/// (`MoveFileExW` without its replace flag), also for paths longer than the
/// 260 characters that takes by itself.
#[cfg(windows)]
pub(super) fn rename_new(from: &Path, to: &Path) -> io::Result<()> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Storage::FileSystem::MoveFileExW;
    // The folder's full name with its `\\?\` in front has no such limit,
    // as in `std::fs::rename`. Where the system cannot say it, the path as it is,
    // with the limit.
    let wide = |path: &Path| -> Vec<u16> {
        let named = path.parent().zip(path.file_name());
        let full = named.and_then(|(folder, name)| {
            let folder = std::fs::canonicalize(folder).ok()?;
            Some(folder.join(name))
        });
        full.as_deref()
            .unwrap_or(path)
            .as_os_str()
            .encode_wide()
            .chain(std::iter::once(0))
            .collect()
    };
    let (from, to) = (wide(from), wide(to));
    // SAFETY: both are NUL-terminated wide strings that outlive the call.
    if unsafe { MoveFileExW(from.as_ptr(), to.as_ptr(), 0) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

/// Renames `from` to `to` if nothing is at `to`; fails with
/// [`io::ErrorKind::AlreadyExists`] otherwise.
///
/// A rename never replaces with `renameat2(RENAME_NOREPLACE)` on Linux or
/// `renamex_np(RENAME_EXCL)` on macOS; where the system or the file system
/// lacks it, a hard link (which never replaces) then the old name removed;
/// where the file system has no hard links either (FAT and exFAT, some
/// network and FUSE file systems), the name is checked free and then the
/// file renamed. Only that last way has a gap: a file created at `to`
/// between the check and the rename is replaced.
#[cfg(unix)]
pub(super) fn rename_new(from: &Path, to: &Path) -> io::Result<()> {
    match exclusive_rename(from, to) {
        Err(error) if unsupported(&error) => {}
        done => return done,
    }
    match std::fs::hard_link(from, to) {
        Ok(()) => {
            // The file is in place: a temporary left behind is hidden and
            // written over by the next save.
            let _ = std::fs::remove_file(from);
            return Ok(());
        }
        Err(error) if unsupported(&error) => {}
        Err(error) => return Err(error),
    }
    rename_if_free(from, to)
}

/// [`rename_new`] for a file that may be open, such as a log being written
/// (#618). Never by a hard link: a network file system can keep the name
/// removed after that until the file is closed. So where the file system has no
/// rename that never replaces, there is the gap of [`rename_new`]'s last way.
#[cfg(unix)]
pub(crate) fn rename_open_new(from: &Path, to: &Path) -> io::Result<()> {
    match exclusive_rename(from, to) {
        Err(error) if unsupported(&error) => rename_if_free(from, to),
        done => done,
    }
}

/// [`rename_new`] for a file that may be open.
#[cfg(windows)]
pub(crate) fn rename_open_new(from: &Path, to: &Path) -> io::Result<()> {
    rename_new(from, to)
}

/// Looks whether the name is free, then renames.
#[cfg(unix)]
fn rename_if_free(from: &Path, to: &Path) -> io::Result<()> {
    match std::fs::symlink_metadata(to) {
        Ok(_) => Err(io::Error::from(io::ErrorKind::AlreadyExists)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => std::fs::rename(from, to),
        Err(error) => Err(error),
    }
}

/// Whether a failed step only means this system or file system cannot do
/// it, so the next way is tried. `EEXIST` never is: the name is taken.
#[cfg(unix)]
fn unsupported(error: &io::Error) -> bool {
    // A list, not a pattern: ENOTSUP and EOPNOTSUPP are one value on
    // Linux and two on macOS.
    const UNSUPPORTED: [i32; 6] = [
        libc::EINVAL,
        libc::ENOSYS,
        libc::ENOTSUP,
        libc::EOPNOTSUPP,
        libc::EPERM,
        libc::EXDEV,
    ];
    error
        .raw_os_error()
        .is_some_and(|code| UNSUPPORTED.contains(&code))
}

#[cfg(unix)]
fn c_path(path: &Path) -> io::Result<std::ffi::CString> {
    use std::os::unix::ffi::OsStrExt;
    std::ffi::CString::new(path.as_os_str().as_bytes())
        .map_err(|error| io::Error::new(io::ErrorKind::InvalidInput, error))
}

/// `renameat2(RENAME_NOREPLACE)`, called as a system call so that the
/// binary does not need a C library recent enough to wrap it (glibc 2.28):
/// an older kernel answers `ENOSYS`.
#[cfg(target_os = "linux")]
fn exclusive_rename(from: &Path, to: &Path) -> io::Result<()> {
    let (from, to) = (c_path(from)?, c_path(to)?);
    // SAFETY: both are NUL-terminated strings that outlive the call;
    // AT_FDCWD makes them relative to the current folder, as `fs::rename`.
    let result = unsafe {
        libc::syscall(
            libc::SYS_renameat2,
            libc::AT_FDCWD,
            from.as_ptr(),
            libc::AT_FDCWD,
            to.as_ptr(),
            libc::RENAME_NOREPLACE,
        )
    };
    if result != 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

/// `renamex_np(RENAME_EXCL)`.
#[cfg(target_os = "macos")]
fn exclusive_rename(from: &Path, to: &Path) -> io::Result<()> {
    let (from, to) = (c_path(from)?, c_path(to)?);
    // SAFETY: both are NUL-terminated strings that outlive the call.
    if unsafe { libc::renamex_np(from.as_ptr(), to.as_ptr(), libc::RENAME_EXCL) } != 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

/// No rename that never replaces on other systems: the next way is tried.
#[cfg(all(unix, not(any(target_os = "linux", target_os = "macos"))))]
fn exclusive_rename(_from: &Path, _to: &Path) -> io::Result<()> {
    Err(io::Error::from_raw_os_error(libc::ENOSYS))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_taken_name_is_never_put_over() {
        let temp = tempfile::tempdir().unwrap();
        let (from, to) = (temp.path().join(".a.tmp"), temp.path().join("a"));
        std::fs::write(&from, "new").unwrap();
        std::fs::write(&to, "old").unwrap();
        let error = rename_new(&from, &to).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::AlreadyExists, "{error}");
        assert_eq!(std::fs::read_to_string(&to).unwrap(), "old");
    }

    #[test]
    fn a_free_name_takes_the_file_and_the_old_name_goes() {
        let temp = tempfile::tempdir().unwrap();
        let (from, to) = (temp.path().join(".a.tmp"), temp.path().join("a"));
        std::fs::write(&from, "new").unwrap();
        rename_new(&from, &to).unwrap();
        assert_eq!(std::fs::read_to_string(&to).unwrap(), "new");
        assert!(!from.exists());
    }

    #[test]
    fn an_open_file_is_moved_and_put_over_nothing() {
        let temp = tempfile::tempdir().unwrap();
        let [from, taken, free] = ["a", "b", "c"].map(|name| temp.path().join(name));
        let mut open = std::fs::File::create_new(&from).unwrap();
        std::fs::write(&taken, "old").unwrap();
        // Also the way for a file system that cannot do it in one step.
        #[cfg(unix)]
        let ways = [rename_open_new, rename_if_free];
        #[cfg(windows)]
        let ways = [rename_open_new];
        for way in ways {
            let error = way(&from, &taken).unwrap_err();
            assert_eq!(error.kind(), io::ErrorKind::AlreadyExists, "{error}");
            way(&from, &free).unwrap();
            assert!(!from.exists());
            way(&free, &from).unwrap();
        }
        io::Write::write_all(&mut open, b"new").unwrap();
        assert_eq!(std::fs::read_to_string(&from).unwrap(), "new");
        assert_eq!(std::fs::read_to_string(&taken).unwrap(), "old");
    }

    #[test]
    fn a_file_with_a_long_path_is_moved() {
        let temp = tempfile::tempdir().unwrap();
        let folder = temp.path().join("f".repeat(140)).join("g".repeat(140));
        std::fs::create_dir_all(&folder).unwrap();
        let (from, to) = (folder.join("a.log"), folder.join("b.log"));
        assert!(from.as_os_str().len() > 260);
        std::fs::write(&from, "new").unwrap();
        rename_open_new(&from, &to).unwrap();
        assert_eq!(std::fs::read_to_string(&to).unwrap(), "new");
        let error = rename_new(&from, &to).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::NotFound, "{error}");
    }

    #[cfg(unix)]
    #[test]
    fn only_what_a_file_system_cannot_do_falls_back() {
        for code in [
            libc::EINVAL,
            libc::ENOSYS,
            libc::ENOTSUP,
            libc::EOPNOTSUPP,
            libc::EPERM,
            libc::EXDEV,
        ] {
            assert!(unsupported(&io::Error::from_raw_os_error(code)), "{code}");
        }
        for code in [
            libc::EEXIST,
            libc::ENOENT,
            libc::EACCES,
            libc::ENOSPC,
            libc::EROFS,
        ] {
            assert!(!unsupported(&io::Error::from_raw_os_error(code)), "{code}");
        }
        // EEXIST stays "already exists" whichever way gave it.
        assert_eq!(
            io::Error::from_raw_os_error(libc::EEXIST).kind(),
            io::ErrorKind::AlreadyExists
        );
    }
}
