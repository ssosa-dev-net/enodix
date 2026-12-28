//! The room a download, or an upload to a temporary server, leaves on this
//! computer's disk: a device chooses how much it sends, so the disk is looked at before the file is made and again
//! as it grows.

use std::path::{Path, PathBuf};

use crate::serve::FREE_SPACE_MARGIN;

/// How often, in bytes written, the disk is looked at again.
const LOOK_EVERY: u64 = 1024 * 1024;

/// The room in the folder a download is written to.
pub(crate) struct LocalRoom {
    folder: PathBuf,
    /// The bytes that may be written before the next look.
    until_look: u64,
    /// The bytes free on the disk of a folder; `None` if it does not say.
    free: fn(&Path) -> Option<u64>,
}

impl LocalRoom {
    /// The room for the file `local`, of which `coming` bytes are still to
    /// be written (0: the device did not say). Why there is none, if so.
    pub(crate) fn of(local: &Path, coming: u64) -> Result<Self, String> {
        Self::with(local, coming, crate::serve::names::free_space)
    }

    fn with(local: &Path, coming: u64, free: fn(&Path) -> Option<u64>) -> Result<Self, String> {
        let folder = match local.parent() {
            Some(folder) if !folder.as_os_str().is_empty() => folder,
            _ => Path::new("."),
        };
        let room = Self::growing_with(folder, free);
        room.look(coming)?;
        Ok(room)
    }

    /// The room in `folder` for a file begun there, first looked at once it
    /// has grown.
    pub(crate) fn growing(folder: &Path) -> Self {
        Self::growing_with(folder, crate::serve::names::free_space)
    }

    pub(crate) fn growing_with(folder: &Path, free: fn(&Path) -> Option<u64>) -> Self {
        Self {
            folder: folder.to_path_buf(),
            until_look: LOOK_EVERY,
            free,
        }
    }

    /// Counts `bytes` written; why no more may be, if the disk is nearly
    /// full.
    pub(crate) fn wrote(&mut self, bytes: u64) -> Result<(), String> {
        self.until_look = self.until_look.saturating_sub(bytes);
        if self.until_look > 0 {
            return Ok(());
        }
        self.until_look = LOOK_EVERY;
        self.look(0)
    }

    fn look(&self, coming: u64) -> Result<(), String> {
        let needed = coming.saturating_add(FREE_SPACE_MARGIN);
        match (self.free)(&self.folder) {
            Some(free) if free < needed => Err(format!(
                "not enough free space on this computer in {}: {free} bytes are free, and {} are needed{}",
                self.folder.display(),
                needed,
                match coming {
                    0 => " to stay free".to_owned(),
                    _ => format!(" with the {FREE_SPACE_MARGIN} that stay free"),
                }
            )),
            _ => Ok(()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const LOCAL: &str = "folder/run.cfg";

    #[test]
    fn a_file_larger_than_the_free_space_is_refused_before_it_is_made() {
        let free = |_: &Path| Some(FREE_SPACE_MARGIN + 100);
        assert!(LocalRoom::with(Path::new(LOCAL), 100, free).is_ok());
        let refused = LocalRoom::with(Path::new(LOCAL), 101, free).err().unwrap();
        assert!(refused.contains("not enough free space"), "{refused}");
        assert!(LocalRoom::with(Path::new(LOCAL), u64::MAX, free).is_err());
    }

    #[test]
    fn a_file_of_unknown_size_ends_when_the_disk_is_nearly_full() {
        use std::sync::atomic::{AtomicU64, Ordering};
        static FREE: AtomicU64 = AtomicU64::new(FREE_SPACE_MARGIN + 3 * LOOK_EVERY);
        let free = |_: &Path| Some(FREE.load(Ordering::SeqCst));
        let mut room = LocalRoom::with(Path::new(LOCAL), 0, free).unwrap();
        let mut wrote = 0;
        let step = LOOK_EVERY / 4;
        while room.wrote(step).is_ok() {
            wrote += step;
            FREE.fetch_sub(step, Ordering::SeqCst);
            assert!(wrote <= 5 * LOOK_EVERY, "it goes on for ever");
        }
        assert!(wrote >= 3 * LOOK_EVERY - step, "{wrote}");
    }

    #[test]
    fn a_disk_that_does_not_say_is_never_in_the_way() {
        let mut room = LocalRoom::with(Path::new("run.cfg"), u64::MAX, |_| None).unwrap();
        assert!(room.wrote(10 * LOOK_EVERY).is_ok());
    }
}
