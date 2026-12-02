//! Keeping logs for a number of days (#152): old files are deleted when a
//! log starts, and only files the log naming can have produced.
//!
//! Nothing else in the folder is touched: not a file whose name the
//! template (or the default one) cannot make, not a folder, not a link,
//! not the file being written. A person's notes or a file saved there by
//! hand stay, whatever their age.

use std::fs;
use std::path::Path;

use super::LogNameTemplate;

/// Deletes the files in `folder` (not below it) that `template` can have
/// named, text logs and raw logs alike, whose last write is more than
/// `days` days before `now`. `open` are the names being written, by this
/// log and every other live one in the folder. A file
/// that cannot be deleted stays.
pub(super) fn clean_up(
    folder: &Path,
    template: &LogNameTemplate,
    days: u32,
    now: chrono::DateTime<chrono::Local>,
    open: &[String],
) {
    let Some(cutoff) = now.checked_sub_signed(chrono::Duration::days(i64::from(days))) else {
        return;
    };
    let Ok(entries) = fs::read_dir(folder) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let Some(name) = name.to_str() else {
            continue;
        };
        if open.iter().any(|open| open == name) || !template.can_have_produced(name) {
            continue;
        }
        // The entry's own type: a link is never followed or deleted.
        let Ok(kind) = entry.file_type() else {
            continue;
        };
        if !kind.is_file() {
            continue;
        }
        // Looked at now, not as the directory listing cached it.
        let Ok(modified) = fs::metadata(entry.path()).and_then(|metadata| metadata.modified())
        else {
            continue;
        };
        if chrono::DateTime::<chrono::Local>::from(modified) < cutoff {
            let _ = fs::remove_file(entry.path());
        }
    }
}
