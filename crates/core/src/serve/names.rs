//! The file a device names in a request, as a path inside the served
//! folder, or the reason it is refused (#137). The device side is
//! hostile: a name that could leave the folder (`..`, an absolute path, a
//! drive, `\\server`, a link or junction), that names a device rather than
//! a file (`CON`, `NUL`, `COM1`), or that Windows would read as something
//! else (a stream after `:`, a trailing dot or space) is refused, on every
//! system alike.

use std::fs::{self, File, OpenOptions};
use std::io;
use std::path::{Path, PathBuf};

use crate::workspace::{forbidden_in_file_names, is_device_name};

/// The longest file name a request may give, in bytes.
pub(crate) const MAX_NAME: usize = 255;

/// The most folders deep a name may go below the served folder.
const MAX_DEPTH: usize = 8;

/// The most `name (n)` tried for an upload whose name is taken.
const MAX_COPIES: u32 = 99;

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
    /// Every `name (n)` up to [`MAX_COPIES`] is taken.
    Taken,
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
            Self::Taken => "every copy of that name is taken".into(),
            Self::Io(error) => error.clone(),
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
        if part.chars().any(forbidden_in_file_names) {
            return Err(NameRefusal::Invalid("a character Windows does not allow"));
        }
        if part.ends_with(['.', ' ']) {
            return Err(NameRefusal::Invalid("a part that ends in a dot or a space"));
        }
        if is_device_name(part) {
            return Err(NameRefusal::Invalid("a name Windows keeps for a device"));
        }
    }
    Ok(parts)
}

/// Follows `parts` below `root` (canonical) without going through a link.
/// `Ok(path)` with every part but the last checked to be a folder.
fn walk(root: &Path, parts: &[&str]) -> Result<PathBuf, NameRefusal> {
    let mut path = root.to_path_buf();
    let (last, folders) = parts.split_last().ok_or(NameRefusal::Invalid("empty"))?;
    for folder in folders {
        path.push(folder);
        let metadata = match fs::symlink_metadata(&path) {
            Ok(metadata) => metadata,
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                return Err(NameRefusal::NotFound)
            }
            Err(error) => return Err(NameRefusal::Io(error.to_string())),
        };
        if metadata.file_type().is_symlink() || is_reparse_point(&metadata) {
            return Err(NameRefusal::Link);
        }
        if !metadata.is_dir() {
            return Err(NameRefusal::NotFound);
        }
    }
    path.push(last);
    Ok(path)
}

/// Whether `path`, made real, is still inside `root`.
fn inside(root: &Path, path: &Path) -> Result<(), NameRefusal> {
    match fs::canonicalize(path) {
        Ok(real) if real.starts_with(root) => Ok(()),
        Ok(_) => Err(NameRefusal::Outside),
        Err(error) => Err(NameRefusal::Io(error.to_string())),
    }
}

/// Opens the file `name` of the folder `root` (canonical) for reading.
pub(crate) fn open_for_reading(root: &Path, name: &str) -> Result<(File, u64), NameRefusal> {
    let parts = parts(name)?;
    let path = walk(root, &parts)?;
    let metadata = match fs::symlink_metadata(&path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Err(NameRefusal::NotFound),
        Err(error) => return Err(NameRefusal::Io(error.to_string())),
    };
    if metadata.file_type().is_symlink() || is_reparse_point(&metadata) {
        return Err(NameRefusal::Link);
    }
    if !metadata.is_file() {
        return Err(NameRefusal::NotAFile);
    }
    let file = File::open(&path).map_err(|error| NameRefusal::Io(error.to_string()))?;
    // Checked again once open: a part swapped for a link meanwhile.
    inside(root, &path)?;
    let opened = file
        .metadata()
        .map_err(|error| NameRefusal::Io(error.to_string()))?;
    if !opened.is_file() {
        return Err(NameRefusal::NotAFile);
    }
    Ok((file, opened.len()))
}

/// Creates a new file for an upload named `name` in the folder `root`
/// (canonical): never replacing one, a taken name becomes `name (2)`,
/// `name (3)` and so on. The file's path and its name as saved (relative
/// to `root`, with `/`).
pub(crate) fn create_for_upload(
    root: &Path,
    name: &str,
) -> Result<(File, PathBuf, String), NameRefusal> {
    let parts = parts(name)?;
    let path = walk(root, &parts)?;
    let folder = path.parent().ok_or(NameRefusal::Outside)?.to_path_buf();
    inside(root, &folder)?;
    let last = *parts.last().ok_or(NameRefusal::Invalid("empty"))?;
    let (stem, extension) = match last.rfind('.') {
        Some(dot) if dot > 0 => (&last[..dot], &last[dot..]),
        _ => (last, ""),
    };
    for copy in 1..=MAX_COPIES {
        let file_name = if copy == 1 {
            last.to_string()
        } else {
            format!("{stem} ({copy}){extension}")
        };
        if file_name.len() > MAX_NAME {
            return Err(NameRefusal::Invalid("too long"));
        }
        let candidate = folder.join(&file_name);
        match OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&candidate)
        {
            Ok(file) => {
                let mut saved: Vec<&str> = parts[..parts.len() - 1].to_vec();
                saved.push(&file_name);
                return Ok((file, candidate, saved.join("/")));
            }
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(NameRefusal::Io(error.to_string())),
        }
    }
    Err(NameRefusal::Taken)
}

/// A name as asked, fit for the log: control characters shown as `?`, cut
/// at [`MAX_NAME`] characters.
pub(crate) fn printable(name: &str) -> String {
    name.chars()
        .take(MAX_NAME)
        .map(|c| if c.is_control() { '?' } else { c })
        .collect()
}

#[cfg(windows)]
fn is_reparse_point(metadata: &fs::Metadata) -> bool {
    use std::os::windows::fs::MetadataExt;
    const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;
    metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
}

#[cfg(not(windows))]
fn is_reparse_point(_metadata: &fs::Metadata) -> bool {
    false
}

#[cfg(test)]
mod tests {
    use super::*;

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
            "", "CON", "nul.txt", "com1", "Lpt9.cfg", "a/aux", "a.", "a ", "a//b", "./a", "a\u{1}",
            "a?", "a*",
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
}
