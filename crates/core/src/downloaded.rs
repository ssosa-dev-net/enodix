//! Files from a device, whose content it chose: what it uploads to a temporary
//! server or sends by modem, and what the user downloads from it.
//!
//! On Windows each is marked as coming from the internet, as a browser marks
//! what it saves, so that Windows warns before it opens one. One that came
//! without the user asking for it can only be read by the user on Unix (#97),
//! as with everything else a device said.

use std::fs::{File, OpenOptions};
use std::io;
use std::path::Path;

/// Creates the file `path`, never one that is there.
pub(crate) fn create_new(path: &Path) -> io::Result<File> {
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    let file = crate::private::new_file(&mut options).open(path)?;
    mark(path);
    Ok(file)
}

/// Marks the file at `path` for Windows; a rename keeps the mark, and the mark
/// keeps the file's time. Best effort: a disk that is not NTFS may have no
/// place for it.
#[cfg(windows)]
pub(crate) fn mark(path: &Path) {
    use std::os::windows::fs::OpenOptionsExt;
    use windows_sys::Win32::Storage::FileSystem::FILE_WRITE_ATTRIBUTES;

    if !has_streams(path).unwrap_or(false) {
        return;
    }
    let mut stream = path.as_os_str().to_owned();
    stream.push(":Zone.Identifier");
    let time = std::fs::metadata(path).and_then(|file| file.modified());
    // 3: the internet.
    let _ = std::fs::write(stream, "[ZoneTransfer]\r\nZoneId=3\r\n");
    // Writing a stream counts as changing the file, whose time may be the
    // device's by now.
    if let Ok(time) = time {
        let _ = OpenOptions::new()
            .access_mode(FILE_WRITE_ATTRIBUTES)
            .open(path)
            .and_then(|file| file.set_modified(time));
    }
}

/// Whether the disk of the file at `path` keeps named streams beside a file's
/// content: on another, one can end up as a file of its own.
#[cfg(windows)]
fn has_streams(path: &Path) -> io::Result<bool> {
    use std::os::windows::{fs::OpenOptionsExt, io::AsRawHandle};
    use std::ptr::null_mut;
    use windows_sys::Win32::Storage::FileSystem::{
        GetVolumeInformationByHandleW, FILE_READ_ATTRIBUTES,
    };
    /// `FILE_NAMED_STREAMS`.
    const NAMED_STREAMS: u32 = 0x0004_0000;

    let file = OpenOptions::new()
        .access_mode(FILE_READ_ATTRIBUTES)
        .open(path)?;
    let mut flags = 0;
    // SAFETY: a valid handle; only the flags are asked for.
    let done = unsafe {
        GetVolumeInformationByHandleW(
            file.as_raw_handle(),
            null_mut(),
            0,
            null_mut(),
            null_mut(),
            &mut flags,
            null_mut(),
            0,
        )
    };
    if done == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(flags & NAMED_STREAMS != 0)
}

#[cfg(not(windows))]
pub(crate) fn mark(_path: &Path) {}

/// Why a device may not give a file the plain name `name`, if it may not:
/// Windows acts on such a file once its folder is shown.
pub(crate) fn acts_by_itself(name: &str) -> Result<(), &'static str> {
    const ENDINGS: &[&str] = &[
        "lnk",
        "url",
        "scf",
        "pif",
        "library-ms",
        "search-ms",
        "searchconnector-ms",
        "theme",
        "themepack",
    ];
    let name = name.to_ascii_lowercase();
    let ending = name.rsplit_once('.').map_or("", |(_, ending)| ending);
    if ENDINGS.contains(&ending) || matches!(name.as_str(), "desktop.ini" | "autorun.inf") {
        return Err("a shortcut or settings file that Windows acts on by itself");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_name_windows_acts_on_by_itself_is_refused() {
        for name in [
            "a.lnk",
            "cfg.txt.LNK",
            "b.url",
            "c.Scf",
            "d.searchConnector-ms",
            "Desktop.ini",
            "autorun.inf",
        ] {
            assert!(acts_by_itself(name).is_err(), "{name}");
        }
        for name in ["r1.cfg", "lnk", "ios.bin", "url.txt", "router.ini", "x.inf"] {
            assert!(acts_by_itself(name).is_ok(), "{name}");
        }
    }

    #[test]
    fn the_mark_keeps_the_files_time() {
        let folder = tempfile::TempDir::new().unwrap();
        let path = folder.path().join("a.txt");
        let time = std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_614_747_967);
        File::create(&path).unwrap().set_modified(time).unwrap();
        mark(&path);
        assert_eq!(path.metadata().unwrap().modified().unwrap(), time);
    }

    #[test]
    fn a_new_file_is_the_users_alone_and_marked() {
        let folder = tempfile::TempDir::new().unwrap();
        let (part, path) = (folder.path().join("a.part"), folder.path().join("a.txt"));
        drop(create_new(&part).unwrap());
        assert_eq!(
            create_new(&part).unwrap_err().kind(),
            io::ErrorKind::AlreadyExists
        );
        std::fs::rename(&part, &path).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = path.metadata().unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600);
        }
        #[cfg(windows)]
        {
            let mark = std::fs::read_to_string(format!("{}:Zone.Identifier", path.display()));
            assert_eq!(mark.is_ok(), has_streams(&path).unwrap());
            assert!(mark.map_or(true, |mark| mark.contains("ZoneId=3")));
            // Nothing beside it, whatever the disk.
            assert_eq!(std::fs::read_dir(folder.path()).unwrap().count(), 1);
        }
    }
}
