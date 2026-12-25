//! What is sent to devices outside a session's own log, in the record of the
//! log folder (#495): a job run began, a host of it ended, it ended, it was
//! deleted; a snippet's steps started; a paste was confirmed; a script was
//! let into sessions and sent lines; an approval was given or taken back; a
//! backup was made on login, a file or folder changed in the Files tab (#616).
//!
//! They are lines of the one record the logs have ([`super::integrity`]):
//! the same chain of hashes, the same copies, the same syslog server. So
//! nothing here waits for the disk or for a server, and a job or a paste
//! goes on when its line cannot be written; the line then waits as a log's
//! does, and the day's activity says so. Only where the policy requires logs
//! (#176) does a job wait, before it does anything, until the record says that
//! it began ([`HandedIn::recorded`]).
//!
//! **What a line never holds** is output, text sent or a secret: only names,
//! counts and digests. Why a host failed can quote what the device said, so
//! that is left to the run's own description, whose hash is in the line of
//! the run's end. The text saved in the editor is not even there as a hash: a
//! short one can be guessed from that.
//!
//! **No setting turns it off.** Whether a session is logged is a host's
//! setting, which others who write the workspace can change; what is sent to
//! a device is recorded whatever that says.
//!
//! **Which log folder** is that of the logs at the moment: the policy's, else
//! the user's, else the one the open workspace suggests if that is approved,
//! else the app's own. A config version and a change in the Files tab go where
//! those of their own workspace go, whichever is open then. A job takes it
//! once, as it begins, so all lines of a run are in one chain; the run keeps
//! which ([`crate::job::results::RunRecord`]), so that it was deleted is told
//! there too, whichever is the one of now.

use std::collections::HashMap;
use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread;
use std::time::Duration;

use chrono::{DateTime, Local};
use tokio::sync::oneshot;

use super::integrity::{self, By, Entry, Event, Outside};
use super::root::{choose, Suggested};
use super::LogFolder;
use crate::approvals::{ApprovalKind, Approvals};
use crate::job::results::deleting::NoteFile;
use crate::job::results::Operator;
use crate::workspace::Workspace;

/// Where what is done is recorded. Clones are the same: what one is told
/// applies to all. The default one records nothing until [`Self::start`].
///
/// What is handed to [`Self::start`] is held as long as a clone lives.
#[derive(Clone, Default)]
pub struct ActionRecord(Arc<Mutex<Option<Place>>>);

/// What it takes to know the log folder of now.
#[derive(Clone)]
struct Place {
    /// The app's own log folder.
    own: LogFolder,
    app_version: String,
    /// The folder the user chose; empty: none.
    preference: String,
    /// What the open workspace suggests.
    suggested: Option<Suggested>,
    /// What each workspace suggests that was open since the start, by its id:
    /// a job goes on when another one is opened.
    known: HashMap<String, Option<Suggested>>,
    approvals: Approvals,
}

impl Place {
    /// Keeps that `workspace` suggests `suggested`.
    fn know(&mut self, workspace: &Workspace, suggested: &Option<Suggested>) {
        if let Some(id) = workspace.id() {
            self.known.insert(id.to_owned(), suggested.clone());
        }
    }

    fn chain(self) -> Chain {
        let to = self.own.outside();
        let own = self.own.root();
        let root = choose(own, &self.preference, self.suggested, &self.approvals).folder;
        Chain {
            own: own.to_path_buf(),
            root,
            to,
            app_version: self.app_version,
            elsewhere: false,
        }
    }
}

impl fmt::Debug for ActionRecord {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("ActionRecord")
    }
}

impl ActionRecord {
    /// Records from now on in `own`, the app's own log folder, or in the one
    /// chosen instead of it ([`Self::set_preference`],
    /// [`Self::set_workspace`]), as done with the app version `app_version`.
    /// `approvals` say whether a folder a workspace suggests may be used.
    pub fn start(&self, own: LogFolder, app_version: &str, approvals: Approvals) {
        *self.lock() = Some(Place {
            own,
            app_version: app_version.to_owned(),
            preference: String::new(),
            suggested: None,
            known: HashMap::new(),
            approvals,
        });
    }

    /// The log folder the user chose is `folder` now (empty: none).
    pub fn set_preference(&self, folder: &str) {
        if let Some(place) = self.lock().as_mut() {
            folder.clone_into(&mut place.preference);
        }
    }

    /// The open workspace is `workspace` now, or as it is now.
    pub fn set_workspace(&self, workspace: Option<&Workspace>) {
        // Not under the lock: it is a file, and its disk may be slow.
        let suggested = workspace.and_then(Suggested::by);
        if let Some(place) = self.lock().as_mut() {
            if let Some(workspace) = workspace {
                place.know(workspace, &suggested);
            }
            place.suggested = suggested;
        }
    }

    /// Takes note of the log folder that `workspace` suggests, open or not
    /// ([`Self::of_workspace`]).
    pub(crate) fn know(&self, workspace: &Workspace) {
        // Not under the lock, as above.
        let suggested = Suggested::by(workspace);
        if let Some(place) = self.lock().as_mut() {
            place.know(workspace, &suggested);
        }
    }

    fn lock(&self) -> MutexGuard<'_, Option<Place>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The log folder what is done now is recorded in; `None` if nothing is.
    pub fn folder(&self) -> Option<PathBuf> {
        Some(self.now()?.root)
    }

    /// The record of the log folder of now; `None` if nothing is recorded.
    pub(crate) fn now(&self) -> Option<Chain> {
        // Not under the lock: the approvals are a file.
        Some(self.lock().clone()?.chain())
    }

    /// The record of the log folder of the workspace with the id `workspace`,
    /// also while another one is open: that of now if it was never told of it.
    pub(crate) fn of_workspace(&self, workspace: &str) -> Option<Chain> {
        let mut place = self.lock().clone()?;
        if let Some(suggested) = place.known.remove(workspace) {
            place.suggested = suggested;
        }
        Some(place.chain())
    }

    /// Records what `entry` makes of who does it, if anything is recorded.
    pub(crate) fn keep(&self, entry: impl FnOnce(By) -> Entry) {
        if let Some(chain) = self.now() {
            let by = chain.by();
            chain.keep([entry(by)]);
        }
    }

    /// Records that an approval was given or taken back; `once`: given for
    /// the session that asked only.
    pub(crate) fn keep_approval(
        &self,
        approval: ApprovalKind,
        (given, once): (bool, bool),
        covers: serde_json::Map<String, serde_json::Value>,
    ) {
        self.keep(|by| Entry::Approval {
            given,
            once,
            approval,
            by,
            covers,
        });
    }
}

/// What was handed in to be recorded in a log folder.
#[derive(Debug, Clone)]
pub(crate) struct HandedIn {
    root: PathBuf,
}

/// How long is waited for what was handed in, where it has to be in the record
/// before anything is done.
const RECORDED_WITHIN: Duration = Duration::from_secs(10);

impl HandedIn {
    /// Its log folder.
    pub(crate) fn folder(&self) -> &Path {
        &self.root
    }

    /// Waits until it is in the record; or why it is not. Not on a thread of
    /// the runtime: the folder may be on a share that does not answer.
    pub(crate) async fn recorded(&self) -> Result<(), String> {
        let (done, waited) = oneshot::channel();
        let root = self.root.clone();
        thread::Builder::new()
            .name("log record wait".into())
            .spawn(move || {
                let _ = done.send(integrity::record_now(&root, RECORDED_WITHIN));
            })
            .map_err(|error| error.to_string())?;
        waited
            .await
            .unwrap_or_else(|_| Err("the wait for it ended".into()))
    }
}

/// The record of one log folder.
#[derive(Debug, Clone)]
pub(crate) struct Chain {
    root: PathBuf,
    /// The app's own log folder.
    own: PathBuf,
    to: Outside,
    app_version: String,
    /// It is not the log folder of now.
    elsewhere: bool,
}

impl Chain {
    /// Its log folder.
    pub(crate) fn folder(&self) -> &Path {
        &self.root
    }

    /// The app's own log folder, which may be this one.
    pub(crate) fn own_folder(&self) -> &Path {
        &self.own
    }

    /// This user on this computer.
    pub(crate) fn by(&self) -> By {
        Operator::here(&self.app_version).into()
    }

    /// The record of the log folder `folder`; this one if that is no whole
    /// path. It never looks at the disk: `folder` may be on a computer that is
    /// away for good.
    pub(crate) fn of(self, folder: &Path) -> Self {
        if folder == self.root || !folder.is_absolute() {
            return self;
        }
        Self {
            root: folder.to_path_buf(),
            elsewhere: true,
            ..self
        }
    }

    /// All that was handed in here so far.
    pub(crate) fn handed_in(&self) -> HandedIn {
        HandedIn {
            root: self.root.clone(),
        }
    }

    /// Hands in `entries`, which happened now; never waits for the disk.
    pub(crate) fn keep(&self, entries: impl IntoIterator<Item = Entry>) {
        let now = chrono::Local::now();
        let entries = entries.into_iter();
        let events = entries.map(|entry| (now, Event::Entry(entry))).collect();
        integrity::record(&self.root, events, self.to.clone());
    }

    /// Hands in `entry`, that a run whose lines are in the record of the log
    /// folder `of` was deleted `at`; it is written down in `note` too, if that
    /// was possible, until it is in the record. In a log folder of before, no
    /// record is begun, and one that is not of `of` is only told if it knows the
    /// run.
    pub(crate) fn keep_deleted(
        &self,
        at: DateTime<Local>,
        entry: Entry,
        of: &Path,
        note: Option<NoteFile>,
    ) {
        let event = Event::Noted {
            entry,
            note,
            if_known: self.root != of,
            elsewhere: self.elsewhere,
        };
        integrity::record(&self.root, vec![(at, event)], self.to.clone());
    }
}

impl From<Operator> for By {
    fn from(operator: Operator) -> Self {
        Self {
            user: operator.user,
            computer: operator.computer,
            app_version: operator.app_version,
            user_from_environment: operator.user_from_environment,
        }
    }
}
