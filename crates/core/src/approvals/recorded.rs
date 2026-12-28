//! What the record of the log folder says of an approval that was given or
//! taken back (#495, [`crate::logging::ActionRecord`]): its kind, who did it
//! and what it covers, as its file has it.
//!
//! Every change of a file of approvals goes through
//! [`super::store::ApprovalFile::update`], which compares what the file held
//! before with what it holds after. So whatever gives or takes back one is
//! recorded, and what changed nothing is not. One that is only replaced (a
//! retention with another value) is told as taken back and given. One given for
//! the session that asked only changes no file: who asked says so
//! ([`Recorded::once`]).
//!
//! What can hold a secret stays out: a proxy command's arguments and the
//! text a session types, its hash too, as a short text can be guessed from
//! that. The fields are named, so one that another version puts in an entry
//! is not recorded unseen.

use std::collections::BTreeMap;

use serde_json::{Map, Value};

use super::store::Document;
use super::ApprovalKind;
use crate::logging::ActionRecord;

/// Where the changes of one file of approvals are recorded.
#[derive(Clone)]
pub(crate) struct Recorded {
    record: ActionRecord,
    /// The kinds of the file.
    kinds: Vec<ApprovalKind>,
}

impl Recorded {
    pub(crate) fn new(record: ActionRecord, kinds: Vec<ApprovalKind>) -> Self {
        Self { record, kinds }
    }

    /// Records what is in `after` and was not in `before`, and the other way.
    pub(super) fn changed(&self, before: &Document, after: &Document) {
        for kind in &self.kinds {
            let list = kind.list();
            let (before, after) = (by_id(before, list), by_id(after, list));
            for (given, some, others) in [(false, &before, &after), (true, &after, &before)] {
                for (id, value) in some {
                    if !others.contains_key(id) {
                        let covers = covers(*kind, value);
                        self.record.keep_approval(*kind, (given, false), covers);
                    }
                }
            }
        }
    }

    /// Records that what `value` covers was approved for the session that
    /// asked only, so it is in no file (#616).
    pub(super) fn once(&self, kind: ApprovalKind, value: &Value) {
        let covers = covers(kind, value);
        self.record.keep_approval(kind, (true, true), covers);
    }
}

fn by_id<'a>(document: &'a Document, list: &str) -> BTreeMap<String, &'a Value> {
    document.values(list).collect()
}

/// The fields of the approval `value` that are recorded.
fn covers(kind: ApprovalKind, value: &Value) -> Map<String, Value> {
    let named: &[&str] = match kind {
        ApprovalKind::Platform => &["name", "digest"],
        ApprovalKind::LoginBackup => &["workspace", "host", "address", "port", "profile"],
        ApprovalKind::LogFolder => &["workspace", "path"],
        ApprovalKind::CaFile => &["path", "sha256"],
        // Not `args`, nor the `files` they name.
        ApprovalKind::ProxyCommand => &["program", "sha256"],
        // Not the `text`, nor its `sha256`.
        ApprovalKind::AntiIdleText | ApprovalKind::BreakSequence => &[],
        // Not the `text`, which can hold a secret, nor its `sha256`.
        ApprovalKind::LocalSnippet => &["name"],
        ApprovalKind::Retention => &["workspace", "host", "kind", "value"],
        ApprovalKind::FileJob => &[
            "workspace",
            "action",
            "local",
            "remote",
            "overwrite",
            "target",
        ],
        ApprovalKind::GitFolder => &["folder", "repository"],
        ApprovalKind::AgentForwarding => &["workspace", "folder", "host", "address", "port"],
        // The `kind` of one for a session only: a kept one is limited.
        ApprovalKind::X11Forwarding => &["workspace", "folder", "host", "address", "port", "kind"],
        ApprovalKind::PortForward => &[
            "workspace",
            "folder",
            "host",
            "address",
            "port",
            "forward",
            "to_addresses",
        ],
    };
    named
        .iter()
        .filter_map(|name| Some(((*name).to_owned(), value.get(name)?.clone())))
        .collect()
}
