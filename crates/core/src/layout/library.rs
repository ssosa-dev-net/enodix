//! Where saved layouts are kept (#104): the one the app had when it last
//! ran, offered at the next start, and layouts the user saved under a name,
//! each with its session windows (#233).
//! Both belong to a workspace (a host is named by its id, which only means
//! something there), in `layouts.json` in the settings folder.
//!
//! The file is read leniently, so that a newer version's entries never cost
//! the layouts this one can read: a layout is kept as the JSON it was written
//! in and read when it is used, an entry it cannot read (or a tab of a kind
//! it does not know) is left out of what is offered and stays in the file,
//! and a file that is no JSON at all is moved aside under a name of its own
//! (never over an earlier copy). `version` says which format wrote it.
//!
//! The layout offered at a start is read once and kept for the launch
//! ([`LayoutStore::offer`]): the first edit of the new run would otherwise
//! replace it before the user had answered. A workspace opened again in the
//! same run is offered what it had when it was left
//! ([`LayoutStore::offer_anew`]).
//!
//! The file can be on a disk that takes its time. Whoever cannot wait for it
//! reads a layout ahead ([`LayoutStore::offer`], [`LayoutStore::read_named`])
//! and takes it once it is wanted ([`LayoutStore::take_offer`],
//! [`LayoutStore::take_named`]): what was read is there at once, also while
//! the file is written (#494).

use std::collections::BTreeMap;
use std::fs;
use std::io;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use super::placement::WindowPlace;
use super::{SavedLayout, SavedNode, SavedTab, SavedWindow, SavedWindows};

/// The format this version writes.
pub const VERSION: u64 = 1;

/// Distinguishes the files one copy of the app writes or moves aside.
static COUNTER: AtomicU64 = AtomicU64::new(0);

/// A name no other file of this folder has: the copy of the app, the time
/// and a count, so that two copies running at once never share one.
fn unique() -> String {
    let millis = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|since| since.as_millis())
        .unwrap_or_default();
    format!(
        "{}-{millis}-{}",
        std::process::id(),
        COUNTER.fetch_add(1, Ordering::Relaxed)
    )
}

/// The file, in the settings folder.
pub const FILE_NAME: &str = "layouts.json";
/// A file that is no JSON is moved to this name, then a unique suffix.
const DAMAGED_FILE_NAME: &str = "layouts.json.damaged";
/// The longest name a layout is saved under, in characters.
pub const MAX_NAME: usize = 80;

/// The file, layouts kept as the JSON they were written in.
#[derive(Debug, Default, Serialize)]
struct Library {
    version: u64,
    /// What each workspace looked like when the app last ran.
    last: Map<String, Value>,
    /// The layouts saved by name, by workspace.
    named: BTreeMap<String, Map<String, Value>>,
    /// Anything else a newer version wrote, kept as it was.
    #[serde(flatten)]
    other: Map<String, Value>,
}

impl Library {
    fn from_json(value: Value) -> Option<Self> {
        let Value::Object(mut map) = value else {
            return None;
        };
        let version = map.remove("version").and_then(|v| v.as_u64()).unwrap_or(0);
        let last = match map.remove("last") {
            Some(Value::Object(last)) => last,
            _ => Map::new(),
        };
        let named = match map.remove("named") {
            Some(Value::Object(named)) => named
                .into_iter()
                .filter_map(|(workspace, layouts)| match layouts {
                    Value::Object(layouts) => Some((workspace, layouts)),
                    _ => None,
                })
                .collect(),
            _ => BTreeMap::new(),
        };
        Some(Self {
            version,
            last,
            named,
            other: map,
        })
    }
}

/// A layout read from what the file holds, without the tabs of a kind this
/// version does not know; `None` if it cannot be read at all.
fn read_layout(value: &Value) -> Option<SavedLayout> {
    fn clean(node: &mut SavedNode) {
        match node {
            SavedNode::Pane(pane) => {
                let mut kept = Vec::new();
                let mut active = None;
                for (at, tab) in std::mem::take(&mut pane.tabs).into_iter().enumerate() {
                    if matches!(tab, SavedTab::Unknown) {
                        continue;
                    }
                    if pane.active == Some(at) {
                        active = Some(kept.len());
                    }
                    kept.push(tab);
                }
                pane.tabs = kept;
                pane.active = active;
            }
            SavedNode::Split { children, .. } => children.iter_mut().for_each(clean),
        }
    }
    let mut layout = SavedLayout::deserialize(value).ok()?;
    clean(&mut layout.root);
    Some(layout)
}

/// [`read_layout`], with the session windows beside it (#233). One that
/// cannot be read, or holds no tab this version knows, is left out; one
/// whose place cannot be read opens as a new window does.
fn read_windows(value: &Value) -> Option<SavedWindows> {
    let main = read_layout(value)?;
    let windows = value
        .get("windows")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|window| {
            let layout = read_layout(window).filter(|layout| layout.tab_count() > 0)?;
            let place = window.get("place");
            let place = place.and_then(|place| WindowPlace::deserialize(place).ok());
            Some(SavedWindow { layout, place })
        })
        .collect();
    Some(SavedWindows { main, windows })
}

/// What the app offers to bring back at a start.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Offered {
    /// In every window.
    pub tabs: usize,
    pub panes: usize,
    /// How many of the windows are session windows (#233).
    pub windows: usize,
    /// The hosts' labels, in reading order.
    pub names: Vec<String>,
}

impl Offered {
    fn of(layout: &SavedWindows) -> Self {
        Self {
            tabs: layout.tab_count(),
            panes: layout.pane_count(),
            windows: layout.windows.len(),
            names: layout.names(),
        }
    }
}

#[derive(Debug, Default)]
struct Held {
    /// The layout on offer for each workspace looked at; `None`: there was
    /// none, or it was taken or dismissed.
    offers: BTreeMap<String, Option<SavedWindows>>,
    /// The layouts read ahead by [`LayoutStore::read_named`], by workspace
    /// and name.
    named: BTreeMap<(String, String), SavedWindows>,
}

/// The saved layouts, in the settings folder.
#[derive(Debug)]
pub struct LayoutStore {
    folder: PathBuf,
    /// Never held while the file is read or written.
    held: Mutex<Held>,
    /// Held while the file is read, or changed: one change after the other.
    /// Taken before `held`.
    file: Mutex<()>,
}

impl LayoutStore {
    pub fn new(folder: impl Into<PathBuf>) -> Self {
        Self {
            folder: folder.into(),
            held: Mutex::new(Held::default()),
            file: Mutex::new(()),
        }
    }

    fn lock(&self) -> MutexGuard<'_, Held> {
        self.held.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn file(&self) -> MutexGuard<'_, ()> {
        self.file.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn load(&self) -> Library {
        let path = self.folder.join(FILE_NAME);
        let Ok(text) = fs::read_to_string(&path) else {
            return Library::default();
        };
        match serde_json::from_str(&text)
            .ok()
            .and_then(Library::from_json)
        {
            Some(library) => library,
            None => {
                // Kept aside, under a name of its own: a later damaged file
                // never replaces this copy.
                let aside = format!("{DAMAGED_FILE_NAME}-{}", unique());
                let _ = fs::rename(&path, self.folder.join(aside));
                Library::default()
            }
        }
    }

    fn save(&self, library: &mut Library) -> io::Result<()> {
        crate::private::make_folders(&self.folder)?;
        // Never older than what a newer version wrote.
        library.version = library.version.max(VERSION);
        let text = serde_json::to_string_pretty(library).map_err(io::Error::other)?;
        // A name of its own: two copies of the app never write one file.
        let temporary = self.folder.join(format!("{FILE_NAME}.{}.tmp", unique()));
        crate::private::write(&temporary, text)?;
        fs::rename(&temporary, self.folder.join(FILE_NAME)).inspect_err(|_| {
            let _ = fs::remove_file(&temporary);
        })
    }

    /// Reads what the workspace's last run left, if that was not done yet
    /// in this launch: then nobody waits for the file.
    fn look(&self, workspace: &str) {
        let looked = || self.lock().offers.contains_key(workspace);
        if looked() {
            return;
        }
        let _file = self.file();
        // Another one may have looked while this one waited for the file.
        if looked() {
            return;
        }
        // One whose tabs cannot be read is nothing to offer.
        let layout = self
            .load()
            .last
            .get(workspace)
            .and_then(read_windows)
            .filter(|windows| windows.tab_count() > 0);
        self.lock().offers.insert(workspace.to_string(), layout);
    }

    /// The workspace is opened again: it is offered what [`Self::remember`]
    /// kept of it last, not what this launch began with.
    pub fn offer_anew(&self, workspace: &str) {
        self.lock().offers.remove(workspace);
    }

    /// What this run's windows are now, kept for the next start. Without a
    /// tab in any of them they are not kept: that would replace a layout
    /// worth offering with nothing. The offer of this launch is read first
    /// (see the module).
    pub fn remember(&self, workspace: &str, windows: impl Into<SavedWindows>) -> io::Result<()> {
        let saved = windows.into();
        self.look(workspace);
        if saved.tab_count() == 0 {
            return Ok(());
        }
        let _file = self.file();
        let mut library = self.load();
        library
            .last
            .insert(workspace.to_string(), to_value(&saved)?);
        self.save(&mut library)
    }

    /// The layout the last run left, to offer; the same one however often
    /// asked in a launch, until it is taken or dismissed.
    pub fn offer(&self, workspace: &str) -> Option<Offered> {
        self.look(workspace);
        let held = self.lock();
        held.offers.get(workspace)?.as_ref().map(Offered::of)
    }

    /// The layout on offer, which is then no longer offered.
    pub fn take_offer(&self, workspace: &str) -> Option<SavedWindows> {
        self.look(workspace);
        self.lock().offers.get_mut(workspace)?.take()
    }

    /// Saves `windows` under `name` for the workspace, in place of one of
    /// that name. A name is trimmed and cannot be empty or longer than
    /// [`MAX_NAME`].
    pub fn save_named(
        &self,
        workspace: &str,
        name: &str,
        windows: impl Into<SavedWindows>,
    ) -> Result<(), NamedError> {
        let name = checked(name)?;
        let saved = windows.into();
        if saved.tab_count() == 0 {
            return Err(NamedError::Empty);
        }
        let _file = self.file();
        let mut library = self.load();
        library
            .named
            .entry(workspace.to_string())
            .or_default()
            .insert(name, to_value(&saved).map_err(NamedError::Io)?);
        self.save(&mut library).map_err(NamedError::Io)
    }

    /// The names saved for the workspace, in order.
    pub fn names(&self, workspace: &str) -> Vec<String> {
        let _file = self.file();
        self.load()
            .named
            .get(workspace)
            .map(|named| {
                named
                    .iter()
                    .filter(|(_, layout)| read_layout(layout).is_some())
                    .map(|(name, _)| name.clone())
                    .collect()
            })
            .unwrap_or_default()
    }

    /// The layout saved as `name`.
    pub fn named(&self, workspace: &str, name: &str) -> Option<SavedWindows> {
        let _file = self.file();
        read_windows(self.load().named.get(workspace)?.get(name.trim())?)
    }

    /// Reads the layout saved as `name` ahead of [`Self::take_named`];
    /// whether there is one.
    pub fn read_named(&self, workspace: &str, name: &str) -> bool {
        let read = self.named(workspace, name);
        let key = (workspace.to_string(), name.trim().to_string());
        let mut held = self.lock();
        match read {
            Some(layout) => {
                held.named.insert(key, layout);
                true
            }
            None => {
                held.named.remove(&key);
                false
            }
        }
    }

    /// The layout saved as `name`, as [`Self::read_named`] read it, once;
    /// never waits for the file.
    pub fn take_named(&self, workspace: &str, name: &str) -> Option<SavedWindows> {
        let key = (workspace.to_string(), name.trim().to_string());
        self.lock().named.remove(&key)
    }

    /// Forgets the layout saved as `name`; whether there was one.
    pub fn delete_named(&self, workspace: &str, name: &str) -> io::Result<bool> {
        let _file = self.file();
        let mut library = self.load();
        let removed = library
            .named
            .get_mut(workspace)
            .is_some_and(|named| named.remove(name.trim()).is_some());
        if removed {
            library.named.retain(|_, named| !named.is_empty());
            self.save(&mut library)?;
        }
        Ok(removed)
    }
}

fn to_value(layout: &SavedWindows) -> io::Result<Value> {
    serde_json::to_value(layout).map_err(io::Error::other)
}

fn checked(name: &str) -> Result<String, NamedError> {
    let name = name.trim();
    if name.is_empty() {
        return Err(NamedError::NoName);
    }
    if name.chars().count() > MAX_NAME {
        return Err(NamedError::TooLong);
    }
    Ok(name.to_string())
}

/// Why a layout was not saved under a name.
#[derive(Debug, thiserror::Error)]
pub enum NamedError {
    #[error("give the layout a name")]
    NoName,
    #[error("a layout's name is at most {MAX_NAME} characters")]
    TooLong,
    #[error("there are no tabs to save: only sessions to hosts, shells and views are kept")]
    Empty,
    #[error("the layout could not be written: {0}")]
    Io(io::Error),
}
