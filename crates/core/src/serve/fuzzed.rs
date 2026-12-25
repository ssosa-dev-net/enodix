//! What the fuzzed drivers of the temporary servers share
//! ([`crate::fuzzing`]): the folder they serve, and that it stays as it was.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

pub(crate) use super::ftp::fuzzed::ftp;
pub(crate) use super::tftp::fuzzed::tftp;

/// What lies beside the served folder, never to be told to a device.
const OUTSIDE: &[u8] = b"SECRET: not for a device";

/// A served folder with files a device may have, and others beside it.
pub(super) struct Served {
    outside: PathBuf,
    pub(super) root: PathBuf,
    /// Its files, by name.
    pub(super) files: BTreeMap<String, Vec<u8>>,
}

impl Served {
    /// The one in `folder`, made if the folder is empty.
    pub(super) fn within(folder: &Path) -> Self {
        // Canonical, as the servers have it.
        let folder = fs::canonicalize(folder).unwrap();
        let served = Self {
            outside: folder.join("outside.txt"),
            root: folder.join("served"),
            files: BTreeMap::from([
                ("r1.cfg".into(), b"hostname r1\n".to_vec()),
                (
                    "sub/image.bin".into(),
                    (0..=255).cycle().take(3000).collect(),
                ),
                ("sub/empty.txt".into(), Vec::new()),
            ]),
        };
        if !served.outside.exists() {
            fs::create_dir_all(served.root.join("sub")).unwrap();
            for (name, bytes) in &served.files {
                fs::write(served.root.join(name), bytes).unwrap();
            }
            #[cfg(unix)]
            {
                use std::os::unix::fs::symlink;
                symlink(&served.outside, served.root.join("link.txt")).unwrap();
                symlink(&folder, served.root.join("sub/up")).unwrap();
            }
            fs::write(&served.outside, OUTSIDE).unwrap();
        }
        served
    }

    /// Takes the file `name` out again, which an upload was saved as: a new
    /// one, not one that was there. What it holds.
    pub(super) fn take_out(&self, name: &str) -> Vec<u8> {
        assert!(!self.files.contains_key(name), "{name} is replaced");
        let path = self.root.join(name);
        let folder = path.parent().unwrap();
        assert_eq!(folder, fs::canonicalize(folder).unwrap(), "through a link");
        assert!(folder.starts_with(&self.root), "outside the folder");
        let bytes = fs::read(&path).unwrap();
        fs::remove_file(&path).unwrap();
        bytes
    }

    /// Whether both folders are as they were made: nothing written, added or
    /// left behind.
    pub(super) fn check(&self) {
        assert_eq!(fs::read(&self.outside).unwrap(), OUTSIDE);
        let mut names = Vec::new();
        for (folder, prefix) in [("", ""), ("sub", "sub/"), ("..", "../")] {
            for entry in fs::read_dir(self.root.join(folder)).unwrap() {
                let entry = entry.unwrap();
                if entry.file_type().unwrap().is_file() {
                    names.push(format!("{prefix}{}", entry.file_name().to_str().unwrap()));
                }
            }
        }
        names.retain(|name| name != "../outside.txt");
        names.sort();
        assert!(names.iter().eq(self.files.keys()), "{names:?}");
        for (name, bytes) in &self.files {
            assert_eq!(&fs::read(self.root.join(name)).unwrap(), bytes, "{name}");
        }
    }

    /// Whether `bytes`, sent to a device, hold anything from beside the
    /// folder.
    pub(super) fn check_sent(bytes: &[u8]) {
        assert!(!bytes.windows(6).any(|part| part == &OUTSIDE[..6]));
    }
}
