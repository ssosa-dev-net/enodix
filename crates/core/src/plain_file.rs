//! Reading files that somebody else's folder or file names: a workspace, an
//! SSH config, a CA file. Such a name may lead anywhere, so what is opened
//! is a plain file of at most the size the caller takes, and never one on a
//! network share that a link points to: opening that would sign in to its
//! server with the user's Windows account.

use std::fs::{self, File, Metadata};
use std::io::{self, Read};
use std::path::{Component, Path, PathBuf};

/// How many links are followed on the way to a file: the system follows no
/// more, so a path with more is refused.
const MOST_LINKS: usize = 64;

/// The bytes of the file at `path`. One of more than `most` fails with
/// [`io::ErrorKind::FileTooLarge`] and no more than that is read of it; what
/// is no plain file (a device, a pipe) is refused and not waited for.
pub(crate) fn read(path: &Path, most: u64) -> io::Result<Vec<u8>> {
    let mut options = File::options();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NONBLOCK | libc::O_NOCTTY | libc::O_CLOEXEC);
    }
    let file = options.open(path)?;
    if !file.metadata()?.is_file() {
        return Err(not_plain(path));
    }
    let mut bytes = Vec::new();
    file.take(most + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > most {
        return Err(io::Error::new(
            io::ErrorKind::FileTooLarge,
            format!("it is larger than {} MB", most / (1024 * 1024)),
        ));
    }
    Ok(bytes)
}

fn not_plain(path: &Path) -> io::Error {
    if path.is_dir() {
        io::Error::new(io::ErrorKind::IsADirectory, "it is a folder, not a file")
    } else {
        io::Error::new(
            io::ErrorKind::InvalidInput,
            "it is a device or a pipe, not a plain file",
        )
    }
}

/// [`fs::metadata`] of `path`, whose folder is one the user opened, unless it
/// is a link that leads to a network share ([`refuse_shares`]).
pub(crate) fn metadata(path: &Path) -> io::Result<Metadata> {
    refuse_shares(path)?;
    fs::metadata(path)
}

/// Whether a folder, or a link to one, is at `path`, as [`metadata`] finds it.
pub(crate) fn is_dir(path: &Path) -> bool {
    metadata(path).is_ok_and(|there| there.is_dir())
}

/// Whether a plain file is at `path`, as [`metadata`] finds it.
pub(crate) fn is_file(path: &Path) -> bool {
    metadata(path).is_ok_and(|there| there.is_file())
}

/// Refuses the file at `path` if it is a link that leads to a network share.
/// Only the links are read, nothing on the share. The folder it is in counts
/// as chosen by the user, and may be on a share itself.
pub(crate) fn refuse_shares(path: &Path) -> io::Result<()> {
    if !fs::symlink_metadata(path)?.is_symlink() {
        return Ok(());
    }
    // In full, as a `..` in the link counts from where the folder really is.
    let folder = crate::app_state::resolved_path(path.parent().unwrap_or(Path::new("")));
    match path.file_name() {
        Some(name) => follow(folder, Path::new(name)),
        None => Ok(()),
    }
}

/// [`refuse_shares`] for a full path that somebody else wrote: any folder on
/// the way may be the link.
pub(crate) fn refuse_shares_on_the_way(path: &Path) -> io::Result<()> {
    follow(PathBuf::new(), path)
}

fn on_a_share() -> io::Error {
    io::Error::new(
        io::ErrorKind::PermissionDenied,
        "it is a link to a network share or a device path, which is not opened",
    )
}

/// Fails if following `path` from the folder `at` meets a link to a network
/// share. Each part is looked at only once the parts before it are known to
/// lead to none.
fn follow(mut at: PathBuf, path: &Path) -> io::Result<()> {
    let parts = |path: &Path| -> Vec<PathBuf> {
        path.components()
            .rev()
            .map(|part| PathBuf::from(part.as_os_str()))
            .collect()
    };
    let mut rest = parts(path);
    let mut links = 0;
    while let Some(part) = rest.pop() {
        match part.components().next() {
            Some(Component::ParentDir) => {
                at.pop();
                continue;
            }
            Some(Component::CurDir) | None => continue,
            Some(Component::Prefix(_) | Component::RootDir) => {
                at.push(part);
                continue;
            }
            Some(Component::Normal(_)) => at.push(part),
        }
        if !fs::symlink_metadata(&at).is_ok_and(|there| there.is_symlink()) {
            continue;
        }
        links += 1;
        let Ok(target) = fs::read_link(&at) else {
            continue;
        };
        if links > MOST_LINKS {
            let why = format!("more than {MOST_LINKS} links lead to it, or they lead in a circle");
            return Err(io::Error::other(why));
        }
        if is_share(&target) && !same_volume(&target, &at) {
            return Err(on_a_share());
        }
        at.pop();
        rest.extend(parts(&target));
    }
    Ok(())
}

/// Whether `path` is, by its text and its drive's kind, on a network share or
/// a device path.
pub(crate) fn is_share(path: &Path) -> bool {
    let text = path.to_string_lossy();
    // A disk of this computer, mounted at a folder.
    if text.to_ascii_lowercase().starts_with(r"\\?\volume{") {
        return false;
    }
    let drive_in_full = text
        .strip_prefix(r"\??\")
        .is_some_and(|rest| rest.as_bytes().get(1) != Some(&b':'));
    crate::session::is_network_path(&text) || drive_in_full || remote_drive(path)
}

/// Whether both are on the same share or drive: a workspace opened from a
/// share may link to its own files by the share's own path.
fn same_volume(a: &Path, b: &Path) -> bool {
    use std::path::Prefix;
    let volume = |path: &Path| match path.components().next()? {
        Component::Prefix(prefix) => match prefix.kind() {
            Prefix::UNC(server, share) | Prefix::VerbatimUNC(server, share) => {
                Some((server.to_ascii_lowercase(), share.to_ascii_lowercase()))
            }
            Prefix::Disk(letter) | Prefix::VerbatimDisk(letter) => Some((
                char::from(letter).to_ascii_uppercase().to_string().into(),
                "".into(),
            )),
            _ => None,
        },
        _ => None,
    };
    volume(a).is_some_and(|a| Some(a) == volume(b))
}

/// Whether `file` is on a drive letter mapped to a network share.
#[cfg(windows)]
fn remote_drive(file: &Path) -> bool {
    use std::path::Prefix;
    /// `GetDriveTypeW`'s answer for a network drive.
    const DRIVE_REMOTE: u32 = 4;
    let Some(Component::Prefix(prefix)) = file.components().next() else {
        return false;
    };
    let letter = match prefix.kind() {
        Prefix::Disk(letter) | Prefix::VerbatimDisk(letter) => letter,
        // UNC and device forms: refused by their text already.
        _ => return true,
    };
    let root: Vec<u16> = format!("{}:\\", char::from(letter))
        .encode_utf16()
        .chain([0])
        .collect();
    // SAFETY: `root` is a NUL-terminated wide string that outlives the call.
    let kind = unsafe { windows_sys::Win32::Storage::FileSystem::GetDriveTypeW(root.as_ptr()) };
    kind == DRIVE_REMOTE
}

/// Whether `file` is on a drive letter mapped to a network share: there are
/// none outside Windows (a network mount is a folder like any other).
#[cfg(not(windows))]
fn remote_drive(_file: &Path) -> bool {
    false
}

#[cfg(all(test, unix))]
mod tests {
    use std::os::unix::fs::symlink;

    use super::*;

    #[test]
    fn a_link_is_followed_unless_it_leads_to_a_share() {
        let folder = tempfile::tempdir().unwrap();
        let at = |name: &str| folder.path().join(name);
        fs::create_dir(at("sub")).unwrap();
        fs::write(at("sub/real.yaml"), "a").unwrap();
        for (link, target) in [
            ("near", "sub/real.yaml"),
            ("sub/up", "../sub/./real.yaml"),
            ("twice", "near"),
            ("shared", "//server.invalid/team"),
            ("backslashes", r"\\server.invalid\team\x.yaml"),
            ("through", "shared/x.yaml"),
            ("circle", "circle"),
        ] {
            symlink(target, at(link)).unwrap();
        }
        symlink(at("sub/real.yaml"), at("in full")).unwrap();
        for name in ["near", "sub/up", "twice", "in full", "sub/real.yaml"] {
            assert!(is_file(&at(name)), "{name}");
            refuse_shares_on_the_way(&at(name)).unwrap();
        }
        for name in ["shared", "backslashes", "through"] {
            let refused = metadata(&at(name)).unwrap_err().to_string();
            assert!(refused.contains("network share"), "{name}: {refused}");
        }
        assert!(refuse_shares_on_the_way(&at("shared/deeper/x.pem")).is_err());
        assert!(!is_file(&at("circle")));
    }

    #[test]
    fn only_a_plain_file_of_the_size_taken_is_read() {
        let folder = tempfile::tempdir().unwrap();
        let file = folder.path().join("file");
        fs::write(&file, "12345").unwrap();
        assert_eq!(read(&file, 5).unwrap(), b"12345");
        let kind = |path: &Path, most| read(path, most).unwrap_err().kind();
        assert_eq!(kind(&file, 4), io::ErrorKind::FileTooLarge);
        assert_eq!(kind(Path::new("/dev/zero"), 4), io::ErrorKind::InvalidInput);
        assert_eq!(kind(folder.path(), 4), io::ErrorKind::IsADirectory);
        // Nobody writes into it, and nothing waits for that.
        let pipe = folder.path().join("pipe");
        let name = std::ffi::CString::new(pipe.to_str().unwrap()).unwrap();
        // SAFETY: `name` is a NUL-terminated string that outlives the call.
        assert_eq!(unsafe { libc::mkfifo(name.as_ptr(), 0o600) }, 0);
        assert_eq!(kind(&pipe, 4), io::ErrorKind::InvalidInput);
    }
}
