//! Deleted hosts and folders go to the system's recycle bin (#516), read
//! there as the system's own file manager does. On Linux the trash is one of
//! the test's own. Windows has only the user's: the tests delete folders
//! under a random name, and take out what they put in.

#![cfg(any(windows, target_os = "linux"))]

use std::fs;
use std::path::{Path, PathBuf};

use enodix_core::workspace::{FolderDeletion, HostId, Workspace};
use tempfile::TempDir;

/// A workspace that deletes to the recycle bin, holding `files` (each path
/// and text), in a folder of a random name.
fn workspace(files: &[(&str, &str)]) -> (TempDir, PathBuf, Workspace) {
    #[cfg(target_os = "linux")]
    system::use_own_trash();
    let temp = tempfile::Builder::new()
        .prefix("enodix-test-")
        .tempdir()
        .unwrap();
    let root = temp.path().canonicalize().unwrap().join("inventory");
    for (path, text) in files {
        let path = root.join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }
    let mut workspace = Workspace::open(&root).unwrap();
    workspace.set_recycle_bin(true);
    (temp, root, workspace)
}

#[test]
fn a_deleted_folder_is_in_the_bin_with_everything_in_it() {
    let (_temp, root, mut workspace) = workspace(&[
        ("Bránch 1/r1.yaml", "address: 10.0.0.1\n"),
        ("Bránch 1/Floor/notes.txt", "kept"),
    ]);

    workspace
        .delete_folder("Bránch 1", FolderDeletion::WithContents)
        .unwrap();

    assert!(!root.join("Bránch 1").exists());
    assert!(workspace.folder("Bránch 1").is_none());
    let binned = system::take_out(&root.join("Bránch 1"));
    assert_eq!(binned.len(), 1);
    assert_eq!(
        fs::read_to_string(binned[0].path().join("Floor/notes.txt")).unwrap(),
        "kept"
    );
    assert!(binned[0].path().join("r1.yaml").is_file());
}

#[test]
fn deleted_hosts_are_in_the_bin_and_two_of_one_name_both_stay() {
    let (_temp, root, mut workspace) = workspace(&[
        ("r1.yaml", "address: 10.0.0.1\n"),
        ("A/r1.yaml", "address: 10.0.0.2\n"),
        ("B/r1.yaml", "address: 10.0.0.3\n"),
        ("B/r2.yaml", "address: 10.0.0.4\n"),
    ]);

    workspace.delete_host(&HostId::new("r1.yaml")).unwrap();
    let deleted = workspace
        .delete_hosts(&[HostId::new("A/r1.yaml"), HostId::new("B/r1.yaml")])
        .unwrap();

    assert_eq!(deleted.deleted.len(), 2);
    assert!(deleted.failed.is_empty());
    assert!(root.join("B/r2.yaml").exists());
    for (path, address) in [("r1", 1), ("A/r1", 2), ("B/r1", 3)] {
        let path = root.join(format!("{path}.yaml"));
        assert!(!path.exists());
        let binned = system::take_out(&path);
        assert_eq!(binned.len(), 1, "{}", path.display());
        assert_eq!(
            fs::read_to_string(binned[0].path()).unwrap(),
            format!("address: 10.0.0.{address}\n")
        );
    }
}

#[test]
fn a_reload_keeps_deleting_to_the_bin() {
    let (_temp, root, mut workspace) = workspace(&[("r1.yaml", "address: 10.0.0.1\n")]);
    fs::write(root.join("r2.yaml"), "address: 10.0.0.2\n").unwrap();
    assert!(workspace.refresh().unwrap());

    workspace.delete_host(&HostId::new("r2.yaml")).unwrap();

    assert_eq!(system::take_out(&root.join("r2.yaml")).len(), 1);
}

#[test]
fn a_workspace_not_told_to_use_the_bin_deletes_for_good() {
    let (_temp, root, mut workspace) = workspace(&[("r1.yaml", "address: 10.0.0.1\n")]);
    workspace.set_recycle_bin(false);

    workspace.delete_host(&HostId::new("r1.yaml")).unwrap();

    assert!(!root.join("r1.yaml").exists());
    assert!(system::take_out(&root.join("r1.yaml")).is_empty());
}

/// Windows moves no path this long to the bin: it is deleted for good, not
/// refused.
#[cfg(windows)]
#[test]
fn a_folder_with_paths_too_long_for_the_bin_is_still_deleted() {
    let long = format!("Long/{}/{}.txt", "a".repeat(120), "b".repeat(120));
    let (_temp, root, mut workspace) = workspace(&[(&long, "deep")]);

    workspace
        .delete_folder("Long", FolderDeletion::WithContents)
        .unwrap();

    assert!(!root.join("Long").exists());
    assert!(system::take_out(&root.join("Long")).is_empty());
}

/// A file in use stays, with the folder, and the error says so: it is not
/// deleted for good instead.
#[cfg(windows)]
#[test]
fn a_file_in_use_is_not_deleted_for_good_instead() {
    use std::os::windows::fs::OpenOptionsExt;

    let (_temp, root, mut workspace) = workspace(&[
        ("r1.yaml", "address: 10.0.0.1\n"),
        ("r2.yaml", "address: 10.0.0.2\n"),
    ]);
    let held = fs::OpenOptions::new()
        .read(true)
        .share_mode(0)
        .open(root.join("r1.yaml"))
        .unwrap();

    let deleted = workspace
        .delete_hosts(&[HostId::new("r1.yaml"), HostId::new("r2.yaml")])
        .unwrap();

    drop(held);
    assert_eq!(deleted.deleted, [HostId::new("r2.yaml")]);
    assert_eq!(deleted.failed.len(), 1);
    assert_eq!(deleted.failed[0].host, HostId::new("r1.yaml"));
    assert!(root.join("r1.yaml").exists());
    assert_eq!(system::take_out(&root.join("r2.yaml")).len(), 1);
}

/// What the bin keeps of one deleted file; gone from it once dropped.
struct Binned {
    /// The file itself.
    file: PathBuf,
    /// The note of where it was.
    note: PathBuf,
}

impl Binned {
    fn path(&self) -> &PathBuf {
        &self.file
    }
}

impl Drop for Binned {
    fn drop(&mut self) {
        if self.file.is_dir() {
            let _ = fs::remove_dir_all(&self.file);
        } else {
            let _ = fs::remove_file(&self.file);
        }
        let _ = fs::remove_file(&self.note);
    }
}

/// Whether the place `kept` is `path`, compared as text: neither is there
/// any more.
fn was_at(kept: &str, path: &Path) -> bool {
    let path = path.to_string_lossy();
    let path = path.strip_prefix(r"\\?\").unwrap_or(&path);
    kept.eq_ignore_ascii_case(path)
}

#[cfg(target_os = "linux")]
mod system {
    use std::env;
    use std::fs;
    use std::os::unix::fs::MetadataExt;
    use std::path::{Path, PathBuf};
    use std::sync::LazyLock;

    use tempfile::TempDir;

    use super::{was_at, Binned};

    /// The data folder of every test of this process, its `Trash` in it.
    static DATA: LazyLock<TempDir> = LazyLock::new(|| {
        let data = TempDir::new().unwrap();
        env::set_var("XDG_DATA_HOME", data.path());
        data
    });

    pub fn use_own_trash() {
        LazyLock::force(&DATA);
    }

    /// What the trash holds that was at `path`: the test's own trash, or the
    /// one at the top of the volume when the workspace is on another.
    pub fn take_out(path: &Path) -> Vec<Binned> {
        let user = fs::metadata(DATA.path()).unwrap().uid();
        let mut trashes = vec![(DATA.path().join("Trash"), PathBuf::new())];
        for above in path.ancestors().skip(1) {
            trashes.push((above.join(format!(".Trash-{user}")), above.to_path_buf()));
        }
        let mut found = Vec::new();
        for (trash, above) in trashes {
            let Ok(notes) = fs::read_dir(trash.join("info")) else {
                continue;
            };
            for note in notes {
                let note = note.unwrap().path();
                let text = fs::read_to_string(&note).unwrap();
                let mut lines = text.lines();
                assert_eq!(lines.next(), Some("[Trash Info]"));
                let kept = lines.next().unwrap().strip_prefix("Path=").unwrap();
                let date = lines.next().unwrap().strip_prefix("DeletionDate=").unwrap();
                chrono::NaiveDateTime::parse_from_str(date, "%Y-%m-%dT%H:%M:%S").unwrap();
                if was_at(&above.join(decoded(kept)).to_string_lossy(), path) {
                    let name = note.file_stem().unwrap();
                    found.push(Binned {
                        file: trash.join("files").join(name),
                        note,
                    });
                }
            }
        }
        found
    }

    fn decoded(text: &str) -> String {
        let mut bytes = Vec::new();
        let mut rest = text.as_bytes();
        while let Some((&first, after)) = rest.split_first() {
            if first == b'%' {
                let code = std::str::from_utf8(&after[..2]).unwrap();
                bytes.push(u8::from_str_radix(code, 16).unwrap());
                rest = &after[2..];
            } else {
                assert!(first.is_ascii_graphic(), "{text}");
                bytes.push(first);
                rest = after;
            }
        }
        String::from_utf8(bytes).unwrap()
    }
}

#[cfg(windows)]
mod system {
    use std::fs;
    use std::path::{Component, Path, Prefix};

    use super::{was_at, Binned};

    /// What the user's bin on the drive of `path` holds that was there. Each
    /// file in it is `$R<random>`, beside a `$I<random>` that says where it
    /// was: a version, its size and when it went (8 bytes each), the length
    /// of the path (4 bytes), then the path in UTF-16, ended by a zero.
    pub fn take_out(path: &Path) -> Vec<Binned> {
        let Some(Component::Prefix(prefix)) = path.components().next() else {
            panic!("{} has no drive", path.display());
        };
        let (Prefix::Disk(drive) | Prefix::VerbatimDisk(drive)) = prefix.kind() else {
            panic!("{} is not on a drive", path.display());
        };
        let bin = format!(r"{}:\$Recycle.Bin", char::from(drive));
        let mut found = Vec::new();
        // One folder for each user; only the user's own can be read.
        for user in fs::read_dir(bin).into_iter().flatten().flatten() {
            for note in fs::read_dir(user.path()).into_iter().flatten().flatten() {
                let name = note.file_name().to_string_lossy().into_owned();
                let Some(rest) = name.strip_prefix("$I") else {
                    continue;
                };
                let Ok(bytes) = fs::read(note.path()) else {
                    continue;
                };
                let units: Vec<u16> = bytes
                    .get(28..)
                    .unwrap_or_default()
                    .as_chunks::<2>()
                    .0
                    .iter()
                    .map(|pair| u16::from_le_bytes(*pair))
                    .take_while(|&unit| unit != 0)
                    .collect();
                if was_at(&String::from_utf16_lossy(&units), path) {
                    found.push(Binned {
                        file: note.path().with_file_name(format!("$R{rest}")),
                        note: note.path(),
                    });
                }
            }
        }
        found
    }
}
