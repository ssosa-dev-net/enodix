//! Comparing names the way a person reads them (#132).
//!
//! One name can be written in two Unicode forms: `café` with one character
//! for the é (composed, NFC, what Windows and Linux keyboards type), or with
//! an e followed by a combining accent (decomposed, what macOS and some
//! editors write). File systems keep the two apart (NTFS and ext4 both), so
//! two files can carry names that look the same. Wherever the app checks a
//! name is free or finds something by its name, it compares names in one
//! form, NFC; what is on disk keeps the form it was written in.

use unicode_normalization::UnicodeNormalization;

/// `name` in its composed form (NFC).
pub(crate) fn composed(name: &str) -> String {
    name.nfc().collect()
}

/// `name` as names are compared ignoring case: composed, then in lower
/// case (two names are the same name when these are equal).
pub(crate) fn folded(name: &str) -> String {
    composed(&name.to_lowercase())
}

/// Whether `a` and `b` are one name ignoring case and Unicode form.
pub(crate) fn same_name(a: &str, b: &str) -> bool {
    a == b || folded(a) == folded(b)
}

/// Whether `a` and `b` are one name ignoring surrounding blanks, case and
/// Unicode form.
pub(crate) fn same_trimmed_name(a: &str, b: &str) -> bool {
    same_name(a.trim(), b.trim())
}

/// What a set or a map holds `name` by where names are the same as
/// [`same_trimmed_name`] says: two of them are when these are equal.
/// Looking a name up this way takes no longer in a long list, where
/// comparing it with every entry takes quadratic time for the whole list.
pub(crate) fn trimmed_key(name: &str) -> String {
    folded(name.trim())
}

/// `name`, or `stem (n).ext` past the first.
pub(crate) fn numbered(name: &str, copy: u32) -> String {
    if copy == 1 {
        return name.to_string();
    }
    match name.rfind('.') {
        Some(dot) if dot > 0 => format!("{} ({copy}){}", &name[..dot], &name[dot..]),
        _ => format!("{name} ({copy})"),
    }
}

/// Whether `name` is one plain file or folder name in the app's own
/// stores: no separators, and no leading dot (so not `.` or `..`).
pub(crate) fn is_plain_name(name: &str) -> bool {
    !name.is_empty()
        && !name.starts_with('.')
        && !name
            .chars()
            .any(|c| matches!(c, '/' | '\\' | ':') || c.is_control())
}

/// Why a device's `name` cannot be one plain file name on every system,
/// if it cannot (#351): the one rule for a name a device gives a file
/// written here, whether by ZMODEM, the TFTP server (each part of its
/// path) or the Files tab. Refused: an empty name, `.` and `..`, a `/` or
/// `\` (a path), a `:` (a drive or an NTFS stream), control characters
/// and `* ? " < > |`, a character that shows as nothing or turns the text
/// around ([`crate::platform::invisible`]), a name that starts with a
/// blank or ends in a dot or a blank (Windows drops those), and Windows'
/// device names (`NUL.txt`, `COM3`).
pub(crate) fn plain_file_name(name: &str) -> Result<(), &'static str> {
    use crate::workspace::{forbidden_in_file_names, is_device_name};
    if name.is_empty() {
        return Err("no name");
    }
    if name == "." || name == ".." {
        return Err("not a file name");
    }
    if name.contains(['/', '\\']) {
        return Err("a path, not a plain file name");
    }
    if name.contains(':') {
        return Err("a drive or a stream, not a plain file name");
    }
    if name.chars().any(forbidden_in_file_names) {
        return Err("characters a file name cannot have");
    }
    if name.chars().any(crate::platform::invisible) {
        return Err("a character that shows as nothing or turns the text around");
    }
    if name.ends_with(['.', ' ']) || name.starts_with(' ') {
        return Err("a name that starts with a blank or ends in a dot or blank");
    }
    if is_device_name(name) {
        return Err("a device name on Windows");
    }
    Ok(())
}
