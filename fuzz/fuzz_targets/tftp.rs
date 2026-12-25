#![no_main]

use std::sync::LazyLock;

use tempfile::TempDir;

/// One folder for the run: the driver makes in it what it serves.
static FOLDER: LazyLock<TempDir> = LazyLock::new(|| tempfile::tempdir().unwrap());

libfuzzer_sys::fuzz_target!(|data: &[u8]| {
    enodix_core::fuzzing::tftp(data, FOLDER.path());
});
