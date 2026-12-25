//! Keys of a host file or a folder settings file that look like a slip of
//! one the app knows (`enviroment`, #620).
//!
//! A key the app does not know is kept and otherwise ignored: a newer
//! version may have written it, or the user, for a tool of their own. One
//! that is nearly a known key is most likely meant to be that one, so the
//! workspace's problems name it. It is only said: the file loads as it did.

use serde_norway::{Mapping, Value};

use super::settings::{BACKUP_KEEP_DAYS, BACKUP_KEEP_VERSIONS, SERIAL, SERIAL_KEYS};
use super::{FOLDER_KEY_ORDER, HOST_KEY_ORDER};

/// The keys that are read, beside those that have a place of their own in
/// [`HOST_KEY_ORDER`] and [`FOLDER_KEY_ORDER`].
const UNPLACED_KEYS: [&str; 2] = [BACKUP_KEEP_VERSIONS, BACKUP_KEEP_DAYS];

/// What the workspace's problems say of each key of the host file
/// `document` that is nearly one the app reads there.
pub(super) fn in_host(document: &Mapping) -> Vec<String> {
    in_file(document, &HOST_KEY_ORDER)
}

/// [`in_host`], of a folder settings file.
pub(super) fn in_folder(document: &Mapping) -> Vec<String> {
    in_file(document, &FOLDER_KEY_ORDER)
}

fn in_file(document: &Mapping, read: &[&str]) -> Vec<String> {
    let read: Vec<&str> = read.iter().chain(&UNPLACED_KEYS).copied().collect();
    let mut found = Vec::new();
    for key in document.keys().filter_map(Value::as_str) {
        // A host's own key in a folder's file (`vendor`) is spelt right.
        if read.contains(&key) || HOST_KEY_ORDER.contains(&key) {
            continue;
        }
        if let Some(meant) = nearest(key, &read) {
            found.push(said(key, meant));
        }
    }
    if let Some(serial) = document.get(SERIAL).and_then(Value::as_mapping) {
        for key in serial.keys().filter_map(Value::as_str) {
            if SERIAL_KEYS.contains(&key) {
                continue;
            }
            if let Some(meant) = nearest(key, &SERIAL_KEYS) {
                found.push(said(
                    &format!("{SERIAL}.{key}"),
                    &format!("{SERIAL}.{meant}"),
                ));
            }
        }
    }
    found
}

fn said(key: &str, meant: &str) -> String {
    format!(
        "`{key}` is not a key this version of the app knows, so it is ignored; if `{meant}` was \
         meant, correct it"
    )
}

/// The known key `key` is most likely a slip of, if it is near one.
fn nearest<'a>(key: &str, known: &[&'a str]) -> Option<&'a str> {
    // The longest known key and two more letters: anything longer is near
    // none, and is not worth comparing.
    const LONGEST: usize = 24;
    if key.len() > LONGEST {
        return None;
    }
    let plain = plainly(key);
    known
        .iter()
        .filter_map(|known| {
            let other = plainly(known);
            let slips = slips(&plain, &other);
            (slips <= allowed(&other) && plain.first() == other.first()).then_some((slips, *known))
        })
        .min_by_key(|(slips, _)| *slips)
        .map(|(_, known)| known)
}

/// How many slips a known key may be written with and still be told: none
/// in a short one, which other words are near to.
fn allowed(known: &[char]) -> usize {
    match known.len() {
        0..=3 => 0,
        4..=8 => 1,
        _ => 2,
    }
}

/// The letters of `key` without what is written in several ways
/// (`jumpHost`, `jump-host`).
fn plainly(key: &str) -> Vec<char> {
    key.chars()
        .filter(|c| !matches!(c, '_' | '-' | ' ' | '.'))
        .flat_map(char::to_lowercase)
        .collect()
}

/// How many letters were left out, added, replaced or swapped with the next
/// one between `a` and `b`.
fn slips(a: &[char], b: &[char]) -> usize {
    let mut before: Vec<usize> = Vec::new();
    let mut last: Vec<usize> = (0..=b.len()).collect();
    for (i, x) in a.iter().enumerate() {
        let mut row = vec![i + 1];
        for (j, y) in b.iter().enumerate() {
            let mut least = (last[j] + usize::from(x != y))
                .min(last[j + 1] + 1)
                .min(row[j] + 1);
            if i > 0 && j > 0 && *x == b[j - 1] && a[i - 1] == *y {
                least = least.min(before[j - 1] + 1);
            }
            row.push(least);
        }
        before = std::mem::replace(&mut last, row);
    }
    last[b.len()]
}
