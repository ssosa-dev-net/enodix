//! Where saved layouts are kept (#104): the one the app had when it last
//! ran, offered at the next start, and layouts the user saved under a name.
//! Both belong to a workspace (a host is named by its id, which only means
//! something there), in `layouts.json` in the settings folder.
//!
//! The layout offered at a start is read once and kept for the launch
//! ([`LayoutStore::offer`]): the first edit of the new run would otherwise
//! replace it before the user had answered.

use std::collections::BTreeMap;
use std::fs;
use std::io;
use std::path::PathBuf;
use std::sync::{Mutex, MutexGuard, PoisonError};

use serde::{Deserialize, Serialize};

use super::{Layout, SavedLayout};

/// The file, in the settings folder.
pub const FILE_NAME: &str = "layouts.json";
/// A damaged file is moved here, not overwritten.
const DAMAGED_FILE_NAME: &str = "layouts.json.damaged";
/// The longest name a layout is saved under, in characters.
pub const MAX_NAME: usize = 80;

#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(default)]
struct Library {
    /// What each workspace looked like when the app last ran.
    last: BTreeMap<String, SavedLayout>,
    /// The layouts saved by name, by workspace.
    named: BTreeMap<String, BTreeMap<String, SavedLayout>>,
}

/// What the app offers to bring back at a start.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Offered {
    pub tabs: usize,
    pub panes: usize,
    /// The hosts' labels, in reading order.
    pub names: Vec<String>,
}

impl Offered {
    fn of(layout: &SavedLayout) -> Self {
        Self {
            tabs: layout.tab_count(),
            panes: layout.pane_count(),
            names: layout.names(),
        }
    }
}

#[derive(Debug, Default)]
struct Held {
    /// The workspace the offer is about and the layout it holds; `None`
    /// before the first look, or once taken or dismissed.
    offer: Option<(String, Option<SavedLayout>)>,
}

/// The saved layouts, in the settings folder.
#[derive(Debug)]
pub struct LayoutStore {
    folder: PathBuf,
    held: Mutex<Held>,
}

impl LayoutStore {
    pub fn new(folder: impl Into<PathBuf>) -> Self {
        Self {
            folder: folder.into(),
            held: Mutex::new(Held::default()),
        }
    }

    fn lock(&self) -> MutexGuard<'_, Held> {
        self.held.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn load(&self) -> Library {
        let path = self.folder.join(FILE_NAME);
        match fs::read_to_string(&path) {
            Ok(text) => serde_json::from_str(&text).unwrap_or_else(|_| {
                let _ = fs::rename(&path, self.folder.join(DAMAGED_FILE_NAME));
                Library::default()
            }),
            Err(_) => Library::default(),
        }
    }

    fn save(&self, library: &Library) -> io::Result<()> {
        fs::create_dir_all(&self.folder)?;
        let text = serde_json::to_string_pretty(library).map_err(io::Error::other)?;
        let temporary = self.folder.join(format!("{FILE_NAME}.tmp"));
        fs::write(&temporary, text)?;
        fs::rename(&temporary, self.folder.join(FILE_NAME))
    }

    /// Reads what the workspace's last run left, if that was not done yet
    /// in this launch.
    fn look(&self, held: &mut Held, workspace: &str) {
        if held
            .offer
            .as_ref()
            .is_some_and(|(offered, _)| offered == workspace)
        {
            return;
        }
        let layout = self.load().last.remove(workspace);
        held.offer = Some((workspace.to_string(), layout));
    }

    /// What this run's layout is now, kept for the next start. One without
    /// a tab is not kept: it would replace a layout worth offering with
    /// nothing. The offer of this launch is read first (see the module).
    pub fn remember(&self, workspace: &str, layout: &Layout) -> io::Result<()> {
        let saved = layout.save();
        let mut held = self.lock();
        self.look(&mut held, workspace);
        if saved.tab_count() == 0 {
            return Ok(());
        }
        let mut library = self.load();
        library.last.insert(workspace.to_string(), saved);
        self.save(&library)
    }

    /// The layout the last run left, to offer; the same one however often
    /// asked in a launch, until it is taken or dismissed.
    pub fn offer(&self, workspace: &str) -> Option<Offered> {
        let mut held = self.lock();
        self.look(&mut held, workspace);
        held.offer
            .as_ref()
            .and_then(|(_, layout)| layout.as_ref())
            .map(Offered::of)
    }

    /// The layout on offer, which is then no longer offered.
    pub fn take_offer(&self, workspace: &str) -> Option<SavedLayout> {
        let mut held = self.lock();
        self.look(&mut held, workspace);
        held.offer.as_mut().and_then(|(_, layout)| layout.take())
    }

    /// Saves `layout` under `name` for the workspace, in place of one of
    /// that name. A name is trimmed and cannot be empty or longer than
    /// [`MAX_NAME`].
    pub fn save_named(
        &self,
        workspace: &str,
        name: &str,
        layout: &Layout,
    ) -> Result<(), NamedError> {
        let name = checked(name)?;
        let saved = layout.save();
        if saved.tab_count() == 0 {
            return Err(NamedError::Empty);
        }
        let _held = self.lock();
        let mut library = self.load();
        library
            .named
            .entry(workspace.to_string())
            .or_default()
            .insert(name, saved);
        self.save(&library).map_err(NamedError::Io)
    }

    /// The names saved for the workspace, in order.
    pub fn names(&self, workspace: &str) -> Vec<String> {
        let _held = self.lock();
        self.load()
            .named
            .get(workspace)
            .map(|named| named.keys().cloned().collect())
            .unwrap_or_default()
    }

    /// The layout saved as `name`.
    pub fn named(&self, workspace: &str, name: &str) -> Option<SavedLayout> {
        let _held = self.lock();
        self.load().named.get(workspace)?.get(name.trim()).cloned()
    }

    /// Forgets the layout saved as `name`; whether there was one.
    pub fn delete_named(&self, workspace: &str, name: &str) -> io::Result<bool> {
        let _held = self.lock();
        let mut library = self.load();
        let removed = library
            .named
            .get_mut(workspace)
            .is_some_and(|named| named.remove(name.trim()).is_some());
        if removed {
            library.named.retain(|_, named| !named.is_empty());
            self.save(&library)?;
        }
        Ok(removed)
    }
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
