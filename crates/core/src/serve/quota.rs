//! What the uploads to one server may add up to (#137), in bytes and in
//! files: each upload takes its share as it grows and gives it back if it
//! does not complete.

use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

/// The uploads' totals of one server and their caps.
pub(crate) struct Quota {
    pub(crate) max_bytes: u64,
    pub(crate) max_files: u32,
    used: Mutex<Used>,
}

#[derive(Default, Clone, Copy)]
pub(crate) struct Used {
    pub(crate) bytes: u64,
    pub(crate) files: u32,
}

impl Quota {
    pub(crate) fn new(max_bytes: u64, max_files: u32) -> Arc<Self> {
        Arc::new(Self {
            max_bytes,
            max_files,
            used: Mutex::new(Used::default()),
        })
    }

    fn lock(&self) -> MutexGuard<'_, Used> {
        self.used.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// What the uploads whole or going on add up to.
    pub(crate) fn used(&self) -> Used {
        *self.lock()
    }

    /// The bytes left of the total.
    pub(crate) fn left(&self) -> u64 {
        self.max_bytes.saturating_sub(self.lock().bytes)
    }

    /// Takes one file of the total, if there is one left.
    pub(crate) fn take(self: &Arc<Self>) -> Option<Share> {
        let mut used = self.lock();
        if used.files >= self.max_files {
            return None;
        }
        used.files += 1;
        Some(Share {
            quota: self.clone(),
            bytes: 0,
            kept: false,
        })
    }
}

/// An upload's share of the totals: given back when dropped, unless it was
/// kept (the file is whole).
pub(crate) struct Share {
    quota: Arc<Quota>,
    bytes: u64,
    kept: bool,
}

impl Share {
    /// Takes `length` more bytes of the total, if they are left.
    pub(crate) fn grow(&mut self, length: u64) -> bool {
        let mut used = self.quota.lock();
        if used.bytes.saturating_add(length) > self.quota.max_bytes {
            return false;
        }
        used.bytes += length;
        self.bytes += length;
        true
    }

    /// The file is whole: its share stays taken.
    pub(crate) fn keep(&mut self) {
        self.kept = true;
    }
}

impl Drop for Share {
    fn drop(&mut self) {
        if !self.kept {
            let mut used = self.quota.lock();
            used.files = used.files.saturating_sub(1);
            used.bytes = used.bytes.saturating_sub(self.bytes);
        }
    }
}
