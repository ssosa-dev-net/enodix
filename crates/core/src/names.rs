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
    if name.is_ascii() {
        return name.to_string();
    }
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

/// Whether `c` is a control character or one that shows as nothing or
/// reorders the text around it (bidirectional controls, zero-width ones).
pub(crate) fn hidden(c: char) -> bool {
    c.is_control() || crate::platform::invisible(c)
}

/// `text` for a terminal or a log: each control character and each
/// invisible or text-reordering one as `\u{..}`, and a backslash doubled
/// where `u{` follows it, so `\u{202e}` typed as text does not look like
/// an escaped character (#387). Names and server texts come from another system,
/// a workspace from somebody else, and a device sends what it likes, so
/// anything printed of them goes through this.
pub fn visible(text: &str) -> String {
    let mut shown = String::with_capacity(text.len());
    for (at, c) in text.char_indices() {
        if text[at..].starts_with("\\u{") {
            shown.push_str("\\\\");
        } else if hidden(c) {
            shown.push_str(&format!("\\u{{{:x}}}", c as u32));
        } else {
            shown.push(c);
        }
    }
    shown
}

/// Whether a name or a text somebody else wrote could show as another one: it
/// holds a [`hidden`] character other than those that everyday writing needs,
/// which are the variation selector of an emoji, and the joiners of an emoji
/// or of Persian and Indic scripts. These follow a character that is not
/// ASCII, so they never hide in a plain name such as `core1`.
pub(crate) fn misleading(text: &str) -> bool {
    let mut before = '\0';
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        let written = match c {
            // `1` made an emoji by the keycap after it, too.
            '\u{FE0E}' | '\u{FE0F}' => {
                (!before.is_ascii() && !hidden(before)) || chars.peek() == Some(&'\u{20E3}')
            }
            '\u{200C}' | '\u{200D}' => {
                !before.is_ascii() && (!hidden(before) || before == '\u{FE0F}')
            }
            _ => !hidden(c),
        };
        if !written {
            return true;
        }
        before = c;
    }
    false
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

#[cfg(test)]
mod misleading_names {
    use super::misleading;

    #[test]
    fn everyday_writing_is_taken_and_what_hides_is_not() {
        for name in [
            "core1",
            "Zürich",
            "\u{2601}\u{FE0F} Cloud",
            "\u{1F5A5}\u{FE0F} srv",
            "\u{1F468}\u{200D}\u{1F4BB} ops",
            "\u{1F3F3}\u{FE0F}\u{200D}\u{1F308}",
            "1\u{FE0F}\u{20E3} first",
            // Persian and Sinhala.
            "\u{0645}\u{06CC}\u{200C}\u{062E}\u{0648}\u{0627}\u{0647}\u{0645}",
            "\u{0DC1}\u{0DCA}\u{200D}\u{0DBB}\u{0DD3}",
        ] {
            assert!(!misleading(name), "{name:?}");
        }
        for name in [
            "core1\u{200B}",
            "core1\u{200D}",
            "core1\u{FE0F}",
            "\u{200C}core1",
            "\u{2601}\u{FE0F}\u{FE0F}",
            "\u{2601}\u{200D}\u{200D}x",
            "a\u{202E}b",
            "a\u{2060}b",
            "\u{FEFF}a",
            "a\u{E0061}",
            "a\u{3164}",
            "a\tb",
            "a\nb",
        ] {
            assert!(misleading(name), "{name:?}");
        }
    }
}
