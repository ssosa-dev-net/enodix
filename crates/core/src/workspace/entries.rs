//! The entries of a workspace file that holds things by name (snippets,
//! saved jobs, filters, checks, highlight rules, platforms), found and
//! edited in its document. Names are the same ignoring case, Unicode form
//! and surrounding blanks.

use serde_norway::{Mapping, Value};

use super::scalar_text;
use crate::names;

/// Whether the file's key `key` is the name `name`.
pub(super) fn same_key(key: &Value, name: &str) -> bool {
    scalar_text(key).is_some_and(|key| names::same_trimmed_name(&key, name))
}

/// Whether `document` has an entry called `name`, readable or not.
pub(super) fn has(document: &Mapping, name: &str) -> bool {
    document.keys().any(|key| same_key(key, name))
}

/// `listed`, the entry called `name` as the file's loader lists it; `Err` if
/// it lists none and `document` has one, which cannot be read then.
pub(super) fn find<T>(document: &Mapping, name: &str, listed: Option<T>) -> Result<Option<T>, ()> {
    match listed {
        None if has(document, name) => Err(()),
        found => Ok(found),
    }
}

/// Puts `definition` into `document` as the entry `name`: in place of the
/// one called `previous`, else after the others.
pub(super) fn put(document: &mut Mapping, previous: &str, name: &str, definition: Value) {
    let name = Value::from(name);
    if !has(document, previous) {
        document.insert(name, definition);
        return;
    }
    *document = std::mem::take(document)
        .into_iter()
        .map(|(key, value)| {
            if same_key(&key, previous) {
                (name.clone(), definition.clone())
            } else {
                (key, value)
            }
        })
        .collect();
}

/// [`put`], or a new entry without `previous`. Refused (with the name) when
/// another entry has the name.
pub(super) fn write(
    document: &mut Mapping,
    previous: Option<&str>,
    name: &str,
    definition: Value,
) -> Result<(), String> {
    // An entry of that name that is not the one replaced (one defined badly,
    // so not loaded) is never written over.
    let taken = document
        .keys()
        .any(|key| same_key(key, name) && previous.is_none_or(|previous| !same_key(key, previous)));
    if taken {
        return Err(name.to_string());
    }
    put(document, previous.unwrap_or(name), name, definition);
    Ok(())
}

/// Removes the entry called `name`; false if there is none.
pub(super) fn remove(document: &mut Mapping, name: &str) -> bool {
    let key = document.keys().find(|key| same_key(key, name)).cloned();
    key.is_some_and(|key| document.shift_remove(&key).is_some())
}
