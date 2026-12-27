//! How a file of approvals is read and written (#211): `approvals.json`,
//! `agent_forwarding.json`, `x11_forwarding.json` and `remote_forwards.json`,
//! each a JSON object of lists of what the user approved.
//!
//! - A change is made on the file as it is, not on what this version
//!   understands of it: an entry that is not changed is written back as it
//!   was read, with every field another version of the app put in it.
//! - Each new entry says when it was given, in [`GIVEN`]. An earlier
//!   version ignores the field when it reads the file (and leaves it out
//!   of what it writes); an entry without it was kept before dates were.
//! - A change holds an exclusive lock on a file beside it
//!   (`approvals.json.lock`), from reading to putting the new file in
//!   place, as for the known host keys: two windows, two copies of the app
//!   or the app and `enodix-cli` never undo each other's change, so an
//!   approval taken back does not return with another one's save.
//! - The wait for that lock is short ([`SAVE_WAIT`]): approvals are given
//!   while the caller holds more (the shell its workspace, on the window's
//!   thread; a session its turn), and a copy that hangs while it saves must
//!   not freeze this one. The save then fails and says so. Nothing else
//!   waits meanwhile: a handle holds no lock of its own over the file.
//! - A file that cannot be read is an error, and is never overwritten.

use std::io;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use chrono::{DateTime, SecondsFormat, Utc};
use serde::de::DeserializeOwned;
use serde::Serialize;
use serde_json::{Map, Value};
use sha2::{Digest, Sha256};

use super::recorded::Recorded;
use super::ApprovalKind;
use crate::known_hosts::{self, Reader, SaveLock};

/// How long a save, or a look-up that meets one just putting its file in
/// place, waits for another's save. A save holds the lock for milliseconds.
const SAVE_WAIT: Duration = Duration::from_secs(2);

/// The field of an entry saying when it was given: RFC 3339, in UTC.
const GIVEN: &str = "given";

/// One file of approvals, or the same kept in memory. Cloning gives another
/// handle to the same.
#[derive(Clone)]
pub(crate) struct ApprovalFile {
    store: Store,
    /// Where its changes are recorded, if anywhere (#495).
    recorded: Option<Recorded>,
}

#[derive(Clone)]
enum Store {
    /// Kept apart by the lock file alone, this process's handles too.
    File(Arc<PathBuf>),
    Memory(Arc<Mutex<Document>>),
}

impl ApprovalFile {
    /// The approvals in `file`, created when the first one is given.
    pub(crate) fn in_file(file: PathBuf) -> Self {
        Self {
            store: Store::File(file.into()),
            recorded: None,
        }
    }

    /// Approvals kept only as long as this value (and its clones) lives.
    pub(crate) fn in_memory() -> Self {
        Self {
            store: Store::Memory(Arc::default()),
            recorded: None,
        }
    }

    /// The same, its changes told to `recorded`.
    #[must_use]
    pub(crate) fn with_record(mut self, recorded: Recorded) -> Self {
        self.recorded = Some(recorded);
        self
    }

    /// The file's full path, for the user.
    pub(crate) fn name(&self) -> String {
        match &self.store {
            Store::File(file) => file.display().to_string(),
            Store::Memory(_) => "memory".into(),
        }
    }

    /// What is kept now: nothing when there is no file.
    pub(crate) fn read(&self) -> io::Result<Document> {
        match &self.store {
            Store::Memory(kept) => Ok(locked(kept).clone()),
            Store::File(file) => {
                Document::parse(known_hosts::read(file, Reader::Outside, SAVE_WAIT)?)
            }
        }
    }

    /// Changes what is kept with `change`, alone with the file from reading
    /// it to writing it. Nothing is written when the file cannot be read,
    /// when `change` fails or when it changed nothing. What did change is
    /// recorded, once others can change the file again.
    pub(crate) fn update<T>(
        &self,
        change: impl FnOnce(&mut Document) -> io::Result<T>,
    ) -> io::Result<T> {
        let (answer, before, after) = self.change(change)?;
        if let Some(recorded) = &self.recorded {
            recorded.changed(&before, &after);
        }
        Ok(answer)
    }

    /// Records that the approval `key` of `kind` was given for the session that
    /// asked only. It is kept nowhere.
    pub(crate) fn given_once(&self, kind: ApprovalKind, key: &impl Serialize) {
        if let (Some(recorded), Ok(value)) = (&self.recorded, serde_json::to_value(key)) {
            recorded.once(kind, &value);
        }
    }

    /// [`Self::update`]: also what was kept before, and what is after.
    fn change<T>(
        &self,
        change: impl FnOnce(&mut Document) -> io::Result<T>,
    ) -> io::Result<(T, Document, Document)> {
        match &self.store {
            Store::Memory(kept) => {
                let mut kept = locked(kept);
                let mut document = kept.clone();
                let answer = change(&mut document)?;
                let before = std::mem::replace(&mut *kept, document.clone());
                Ok((answer, before, document))
            }
            Store::File(file) => {
                let _alone = SaveLock::take(file, SAVE_WAIT)?;
                let kept = Document::parse(known_hosts::read(file, Reader::Saving, SAVE_WAIT)?)?;
                let mut document = kept.clone();
                let answer = change(&mut document)?;
                if document != kept {
                    let text =
                        serde_json::to_string_pretty(&document.0).map_err(io::Error::other)?;
                    known_hosts::write_atomically(file, &text)?;
                }
                Ok((answer, kept, document))
            }
        }
    }
}

fn locked(kept: &Mutex<Document>) -> MutexGuard<'_, Document> {
    kept.lock().unwrap_or_else(PoisonError::into_inner)
}

/// What a file of approvals holds, as it is written.
#[derive(Debug, Default, Clone, PartialEq)]
pub(crate) struct Document(Map<String, Value>);

/// An approval in a [`Document`].
pub(crate) struct Entry<K> {
    /// What identifies it ([`identity`]).
    pub(crate) id: String,
    /// What it covers.
    pub(crate) key: K,
    /// When it was given; `None` for one kept before dates were, or whose
    /// date does not read as one.
    pub(crate) given: Option<DateTime<Utc>>,
}

impl Document {
    fn parse(text: Option<String>) -> io::Result<Self> {
        match text {
            None => Ok(Self::default()),
            Some(text) => serde_json::from_str(&text).map(Self).map_err(invalid),
        }
    }

    /// The whole file as a `T`.
    pub(crate) fn typed<T: DeserializeOwned>(&self) -> io::Result<T> {
        serde_json::from_value(Value::Object(self.0.clone())).map_err(invalid)
    }

    /// The names of the lists (or anything else) at the top of the file.
    pub(crate) fn names(&self) -> impl Iterator<Item = &str> {
        self.0.keys().map(String::as_str)
    }

    /// What is in `list`, each with its [`Entry::id`].
    pub(super) fn values(&self, list: &str) -> impl Iterator<Item = (String, &Value)> {
        let values = self.0.get(list).and_then(Value::as_array);
        let list = list.to_owned();
        values
            .into_iter()
            .flatten()
            .map(move |value| (identity(&list, value), value))
    }

    /// The approvals in `list`, oldest first; an error when one does not
    /// read as a `K`.
    pub(crate) fn entries<K: DeserializeOwned>(&self, list: &str) -> io::Result<Vec<Entry<K>>> {
        let Some(values) = self.0.get(list) else {
            return Ok(Vec::new());
        };
        let Value::Array(values) = values else {
            return Err(invalid(format!("`{list}` is not a list")));
        };
        values
            .iter()
            .map(|value| {
                Ok(Entry {
                    id: identity(list, value),
                    key: serde_json::from_value(value.clone()).map_err(invalid)?,
                    given: given(value),
                })
            })
            .collect()
    }

    /// Adds `key` to `list`, given now.
    pub(crate) fn add<K: Serialize>(&mut self, list: &str, key: &K) -> io::Result<()> {
        let mut value = serde_json::to_value(key).map_err(io::Error::other)?;
        if let Value::Object(fields) = &mut value {
            let now = Utc::now().to_rfc3339_opts(SecondsFormat::Secs, true);
            fields.insert(GIVEN.into(), now.into());
        }
        let kept = self
            .0
            .entry(list)
            .or_insert_with(|| Value::Array(Vec::new()));
        let Value::Array(values) = kept else {
            return Err(invalid(format!("`{list}` is not a list")));
        };
        values.push(value);
        Ok(())
    }

    /// Takes the approvals of `list` that `gone` picks out of it (one that
    /// does not read as a `K` stays); how many.
    pub(crate) fn remove<K: DeserializeOwned>(
        &mut self,
        list: &str,
        gone: impl Fn(&K) -> bool,
    ) -> usize {
        self.remove_values(list, |value| {
            serde_json::from_value(value.clone()).is_ok_and(|key| gone(&key))
        })
    }

    /// Takes the approval of `list` whose [`Entry::id`] is `id` out of it;
    /// whether it was there.
    pub(crate) fn remove_id(&mut self, list: &str, id: &str) -> bool {
        self.remove_values(list, |value| identity(list, value) == id) > 0
    }

    /// Takes every approval of `list` out of it; how many.
    pub(crate) fn remove_all(&mut self, list: &str) -> usize {
        self.remove_values(list, |_| true)
    }

    fn remove_values(&mut self, list: &str, gone: impl Fn(&Value) -> bool) -> usize {
        let Some(Value::Array(values)) = self.0.get_mut(list) else {
            return 0;
        };
        let before = values.len();
        values.retain(|value| !gone(value));
        before - values.len()
    }
}

/// What identifies an approval: a hash of its list and of everything it
/// holds but its date, a field this version does not know included. So it
/// never names another approval than the one it was worked out from, and
/// two entries for the very same thing are one.
fn identity(list: &str, value: &Value) -> String {
    let mut hash = Sha256::new();
    hash.update(list.as_bytes());
    hash.update([0]);
    let mut text = String::new();
    match value {
        Value::Object(fields) => {
            write_sorted(fields.iter().filter(|(name, _)| *name != GIVEN), &mut text)
        }
        other => write_canonical(other, &mut text),
    }
    hash.update(text.as_bytes());
    hash.finalize()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

/// `value` as JSON with each object's fields in the order of their names,
/// whatever order the file has them in.
fn write_canonical(value: &Value, text: &mut String) {
    match value {
        Value::Object(fields) => write_sorted(fields.iter(), text),
        Value::Array(values) => {
            text.push('[');
            for value in values {
                write_canonical(value, text);
                text.push(',');
            }
            text.push(']');
        }
        other => text.push_str(&other.to_string()),
    }
}

fn write_sorted<'a>(fields: impl Iterator<Item = (&'a String, &'a Value)>, text: &mut String) {
    let mut fields: Vec<_> = fields.collect();
    fields.sort_by_key(|(name, _)| *name);
    text.push('{');
    for (name, value) in fields {
        text.push_str(&Value::from(name.as_str()).to_string());
        text.push(':');
        write_canonical(value, text);
        text.push(',');
    }
    text.push('}');
}

fn given(value: &Value) -> Option<DateTime<Utc>> {
    let text = value.get(GIVEN)?.as_str()?;
    let given = DateTime::parse_from_rfc3339(text).ok()?;
    Some(given.with_timezone(&Utc))
}

fn invalid(error: impl Into<Box<dyn std::error::Error + Send + Sync>>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, error)
}
