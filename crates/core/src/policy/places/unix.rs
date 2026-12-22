//! The policy file on Linux: `/etc/enodix/policy.yaml`.
//!
//! A plain read is enough: there are no mandatory locks, and a lease on the
//! file needs its owner. Who could have written it is asked as OpenSSH asks
//! it of its files (`safe_path`): the file and every folder on the way to
//! it belong to root and nobody else can write them. Links are followed one
//! by one, so that the folders they are in count too.

use std::collections::VecDeque;
use std::ffi::{CStr, OsString};
use std::fs::{self, Metadata, OpenOptions};
use std::io::{self, Read};
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::{Component, Path, PathBuf};

use super::{add, Account, FileRead, Reading, Writers};
use crate::policy::text::MAX_FILE_BYTES;

pub(super) const USUAL_FILE: &str = "/etc/enodix/policy.yaml";

pub(super) const WHO_MAY_WRITE: &str = "It and its folders must belong to root, and nobody else \
     may be able to write them (chmod 644 for the file, 755 for the folders).";

/// As many links as the kernel follows.
const MOST_LINKS: usize = 40;

pub(super) fn computers_file() -> Result<PathBuf, String> {
    Ok(USUAL_FILE.into())
}

pub(super) fn read(file: &Path, writers: &Writers) -> Reading {
    match try_read(file, writers) {
        Ok(read) => Reading::Read(read),
        Err(error) => failed(file, &error),
    }
}

fn try_read(file: &Path, writers: &Writers) -> io::Result<FileRead> {
    let mut read = FileRead::default();
    let resolved = resolve(file, |folder, metadata| {
        let above = writers
            .below
            .as_ref()
            .is_some_and(|below| below != folder && below.starts_with(folder));
        if !above && !writers.anyone {
            judge(metadata, writers, &mut read.changeable_by);
        }
    })?;
    // Nothing on the way is a link any more; and a named pipe put there
    // must not wait for a writer.
    let handle = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_CLOEXEC)
        .open(resolved)?;
    let metadata = handle.metadata()?;
    if metadata.is_dir() {
        return Err(io::Error::other("it is a folder, not a file"));
    }
    if !metadata.is_file() {
        return Err(io::Error::other("it is not a plain file"));
    }
    if !writers.anyone {
        judge(&metadata, writers, &mut read.changeable_by);
    }
    handle
        .take(MAX_FILE_BYTES as u64 + 1)
        .read_to_end(&mut read.bytes)?;
    if read.bytes.len() > MAX_FILE_BYTES {
        return Err(io::Error::other("it is larger than 256 KiB"));
    }
    Ok(read)
}

/// Where `file` leads, telling `folder` each folder passed on the way.
fn resolve(file: &Path, mut folder: impl FnMut(&Path, &Metadata)) -> io::Result<PathBuf> {
    let mut left: VecDeque<OsString> = VecDeque::new();
    let push = |left: &mut VecDeque<OsString>, path: &Path| {
        for component in path.components().rev() {
            match component {
                Component::Normal(name) => left.push_front(name.into()),
                Component::ParentDir => left.push_front("..".into()),
                _ => {}
            }
        }
    };
    push(&mut left, &std::path::absolute(file)?);
    let mut at = PathBuf::from("/");
    let mut links = 0;
    while let Some(name) = left.pop_front() {
        if name == ".." {
            at.pop();
            continue;
        }
        folder(&at, &fs::metadata(&at)?);
        let next = at.join(name);
        if !fs::symlink_metadata(&next)?.file_type().is_symlink() {
            at = next;
            continue;
        }
        links += 1;
        if links > MOST_LINKS {
            return Err(io::Error::from_raw_os_error(libc::ELOOP));
        }
        let target = fs::read_link(&next)?;
        if target.is_absolute() {
            at = PathBuf::from("/");
        }
        push(&mut left, &target);
    }
    Ok(at)
}

/// Adds those who can change what `metadata` is of and should not.
fn judge(metadata: &Metadata, writers: &Writers, changeable_by: &mut Vec<Account>) {
    if metadata.uid() != 0 && Some(metadata.uid()) != writers.owner {
        add(changeable_by, Account::User(metadata.uid()));
    }
    if metadata.mode() & 0o020 != 0 {
        add(changeable_by, Account::Group(metadata.gid()));
    }
    if metadata.mode() & 0o002 != 0 {
        add(changeable_by, Account::Everyone);
    }
}

fn failed(file: &Path, error: &io::Error) -> Reading {
    match error.raw_os_error() {
        Some(libc::ENOENT | libc::ENOTDIR) => Reading::Absent {
            folder: file.parent().is_some_and(Path::is_dir),
        },
        // What a user can bring about, and only for programs of their own.
        Some(
            libc::EMFILE
            | libc::ENFILE
            | libc::ENOMEM
            | libc::EAGAIN
            | libc::EINTR
            | libc::ENOBUFS
            | libc::ETXTBSY,
        ) => Reading::KeptAway {
            reason: error.to_string(),
            exists: false,
        },
        _ => Reading::Unreadable(error.to_string()),
    }
}

pub(super) fn name_of(account: &Account) -> Option<String> {
    match *account {
        Account::User(id) => entry(|buffer| {
            // SAFETY: plain data, filled by the call.
            let mut user: libc::passwd = unsafe { std::mem::zeroed() };
            let mut found = std::ptr::null_mut();
            // SAFETY: the buffer holds as many bytes as it is said to.
            let status = unsafe {
                libc::getpwuid_r(
                    id,
                    &mut user,
                    buffer.as_mut_ptr().cast(),
                    buffer.len(),
                    &mut found,
                )
            };
            (status, (!found.is_null()).then_some(user.pw_name))
        }),
        Account::Group(id) => entry(|buffer| {
            // SAFETY: plain data, filled by the call.
            let mut group: libc::group = unsafe { std::mem::zeroed() };
            let mut found = std::ptr::null_mut();
            // SAFETY: the buffer holds as many bytes as it is said to.
            let status = unsafe {
                libc::getgrgid_r(
                    id,
                    &mut group,
                    buffer.as_mut_ptr().cast(),
                    buffer.len(),
                    &mut found,
                )
            };
            (status, (!found.is_null()).then_some(group.gr_name))
        }),
        _ => None,
    }
}

/// The name an entry of the user or group database has: `ask` fills the
/// buffer it is given and says where in it the name is.
fn entry(ask: impl Fn(&mut [u8]) -> (i32, Option<*mut libc::c_char>)) -> Option<String> {
    let mut buffer = vec![0u8; 1024];
    loop {
        let (status, name) = ask(&mut buffer);
        if status == libc::ERANGE && buffer.len() < 1 << 20 {
            let longer = buffer.len() * 4;
            buffer.resize(longer, 0);
            continue;
        }
        let name = name.filter(|name| status == 0 && !name.is_null())?;
        // SAFETY: a NUL-terminated name in `buffer`, which still lives.
        let name = unsafe { CStr::from_ptr(name) };
        return name.to_str().ok().map(str::to_owned);
    }
}
