//! The window's session layout: tabs in panes, and panes split side by side
//! or one above the other.
//!
//! A [`Layout`] only knows tab and pane ids; what each tab holds (a session,
//! its terminal) is the interface's. Every pane has its tabs in order and
//! shows at most one of them; a pane showing none shows the connect view
//! (the form for a new connection). One pane is active: new tabs open there,
//! and next/previous move through its tabs.
//!
//! Every change raises [`Layout::revision`]; an edit naming a tab or pane that
//! does not exist is refused and changes nothing.
//!
//! A tab holds a session or a view (#68): a [`View`] names which view it is
//! and what it is about. A view is open at most once: opening it again
//! shows its tab. View tabs move, split and close like session tabs, but
//! never join the multi-send group nor show a session. A session window's
//! layout ([`Layout::for_session_window`]) holds session tabs and Files
//! tabs ([`FILES_VIEW`]) only.
//!
//! The app's windows each have a layout, kept together in [`Windows`] with
//! the one multi-send group that spans them (#83).

mod answers;
mod closing;
mod dead;
mod library;
mod overview;
mod placement;
mod saved;
mod windows;

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::fmt;

use serde::{Deserialize, Serialize};

use crate::workspace::{HostId, HostMove, MadeFor};

pub use answers::{Answered, PageAnswers, PAGE_ANSWER_WAIT, PAGE_ASK_EVERY};
pub use closing::{close_workspace_sessions, live_in_session_windows, WorkspaceClosed};
pub use dead::take_over_dead_window;
pub use library::{LayoutStore, Offered};
pub use overview::{GroupOverview, Link, MemberState, OverviewMember};
pub use placement::{
    place_dropped_window, place_restored_window, place_session_window, Frame, PhysicalRect,
    Placement, Screen, WindowPlace, SESSION_WINDOW_MIN_SIZE,
};
pub use saved::{
    Restored, RestoredTab, SavedLayout, SavedNode, SavedPane, SavedProtocol, SavedTab, SavedWindow,
    SavedWindows, KEPT_VIEWS,
};
pub use windows::{
    ClosedTabs, FilesActivity, GroupPasteMembers, GroupPasteRefused, InputOrigin, LayoutMut,
    Member, OwnButton, Released, TabDrop, Taken, Used, WindowId, WindowView, Windows,
};

/// A tab, unique for the life of its [`Layout`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(transparent)]
pub struct TabId(pub u64);

/// A pane, unique for the life of its [`Layout`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(transparent)]
pub struct PaneId(pub u64);

impl fmt::Display for TabId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.0)
    }
}

impl fmt::Display for PaneId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.0)
    }
}

/// The longest name a tab is given, in characters.
pub const MAX_LABEL: usize = 80;

/// The one rule for a tab's name, for a rename and for a name read back from
/// a saved layout alike: control characters (BEL, ESC, NUL, newlines, tabs)
/// and the characters that reorder text (the bidirectional embeddings,
/// overrides and isolates) are dropped, the rest is trimmed and cut to
/// [`MAX_LABEL`] characters. An empty result means no name.
pub(crate) fn tidy_label(label: &str) -> String {
    let kept: String = label
        .chars()
        .filter(|c| {
            !c.is_control() && !matches!(c, '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}')
        })
        .collect();
    kept.trim().chars().take(MAX_LABEL).collect()
}

/// A view shown in a tab: which view it is (a name the interface knows,
/// such as `preferences`) and what it is about (a host id, a run id), if it
/// is about something. Two tabs never show the same view.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct View {
    pub view: String,
    pub subject: Option<String>,
}

impl View {
    pub fn new(view: impl Into<String>, subject: Option<String>) -> Self {
        Self {
            view: view.into(),
            subject,
        }
    }
}

/// What a tab holds.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum TabKind {
    /// A session's terminal ([`Layout::open_tab`]).
    Session,
    /// A view ([`Layout::open_view`]).
    View(View),
}

/// Where a split puts the new pane, and how a split lays out its children.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Split {
    /// Side by side, the new pane on the right.
    Right,
    /// One above the other, the new pane below.
    Down,
}

/// A part of the layout: a pane, or panes split one way.
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum Node {
    Pane(Pane),
    Split(SplitNode),
}

/// Tabs shown in one area of the window.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Pane {
    pub id: PaneId,
    /// In the order they are shown.
    pub tabs: Vec<TabId>,
    /// The tab shown; `None` shows the connect view.
    pub active: Option<TabId>,
}

/// Two or more parts laid out one way, each with a share of the room (#103):
/// equal at first, moved by [`Layout::set_divider`]. Never holds a split
/// going the same way (that one's children join this one), nor fewer than
/// two children.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct SplitNode {
    pub direction: Split,
    pub children: Vec<Node>,
    /// One share per child, each above zero, together 1.
    pub shares: Vec<f64>,
}

/// The least a divider leaves to either of the two parts beside it.
pub const MIN_SHARE_RATIO: f64 = 0.05;

#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum LayoutError {
    #[error("there is no tab {0}")]
    NoSuchTab(TabId),
    #[error("there is no pane {0}")]
    NoSuchPane(PaneId),
    #[error("the last pane cannot be closed")]
    LastPane,
    #[error("the tab {0} shows a view, not a session")]
    NotASession(TabId),
    /// A local shell shows the user's own computer, not a device (#22).
    #[error("the tab {0} shows a local shell, which never joins the multi-send group")]
    NeverJoins(TabId),
    #[error("a session window shows no view tabs but Files")]
    NoViewTabs,
    /// A view tab that only the main window shows is asked to move to a
    /// session window (#167).
    #[error("the tab {0} shows {1}, which only the main window shows")]
    ViewStaysInMain(TabId, String),
    /// The window already shows that view: one tab each (#167).
    #[error("the window already shows that view")]
    ViewAlreadyOpen,
    #[error("the tab {0} shows a session, not a view")]
    NotAView(TabId),
    #[error("the tab {0} does not show Files")]
    NotFiles(TabId),
    #[error("there is no window {0}")]
    NoSuchWindow(WindowId),
    #[error("the main window cannot be closed")]
    MainWindow,
    #[error("the tab is already in that window")]
    SameWindow,
    /// A join that did not say the user confirmed it, with these
    /// production tabs (#123).
    #[error(
        "a production session joins the multi-send group only once its question is answered, so nothing joined"
    )]
    JoinNotConfirmed(Vec<TabId>),
    /// A join that did not say the user confirmed it, of a tab whose
    /// session (and so its safety) is not known yet (#123).
    #[error("the tab {0} cannot join the multi-send group before its session has opened")]
    JoinBeforeSession(TabId),
    /// A tab a restored layout made holds no session until the core
    /// releases it (#104): a production host only by its own tab's button.
    #[error("the tab {0} was brought back by a layout and is not connected yet")]
    NotReleased(TabId),
}

/// The tabs and panes of a window.
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Layout {
    root: Node,
    active_pane: PaneId,
    /// What each tab holds.
    kinds: BTreeMap<TabId, TabKind>,
    /// The name the user gave a session tab (#106), shown in place of the
    /// host's. It goes with the session when its tab moves to another
    /// window ([`Windows::move_session`]) and is kept in a saved layout.
    labels: BTreeMap<TabId, String>,
    /// What each session tab connects to, as the interface told ([`saved`]):
    /// what a saved layout keeps of it.
    #[serde(skip)]
    descriptions: BTreeMap<TabId, SavedTab>,
    /// Which workspace the host or snippet a tab names is in, as the
    /// interface told (#518): [`saved`] keeps no tab for another one.
    #[serde(skip)]
    made_for: BTreeMap<TabId, MadeFor>,
    /// Tabs a restore made that no session may open in yet: the core
    /// releases them ([`Windows::release_restored`]), never the window.
    #[serde(skip)]
    pending: BTreeSet<TabId>,
    revision: u64,
    #[serde(skip)]
    next_id: u64,
    /// Whether every view tab opens here: not in a session window, which
    /// shows only the Files tab ([`FILES_VIEW`]).
    #[serde(skip)]
    views: bool,
}

/// The one view a session window shows besides sessions (#167): a host's
/// files, with a connection of its own.
pub const FILES_VIEW: &str = "files";

impl Default for Layout {
    fn default() -> Self {
        Self::new()
    }
}

impl Layout {
    /// One empty pane, showing the connect view: the main window's.
    pub fn new() -> Self {
        let pane = PaneId(1);
        Self {
            root: Node::Pane(empty_pane(pane)),
            active_pane: pane,
            kinds: BTreeMap::new(),
            labels: BTreeMap::new(),
            descriptions: BTreeMap::new(),
            made_for: BTreeMap::new(),
            pending: BTreeSet::new(),
            revision: 0,
            next_id: 2,
            views: true,
        }
    }

    /// One empty pane, for a session window: view tabs are refused, except
    /// the Files tab.
    pub fn for_session_window() -> Self {
        Self {
            views: false,
            ..Self::new()
        }
    }

    /// Whether every view tab opens in this layout (not a session window's).
    pub fn shows_views(&self) -> bool {
        self.views
    }

    /// Whether `view` may have a tab here: any in the main window, only
    /// Files in a session window.
    pub fn allows_view(&self, view: &View) -> bool {
        self.views || view.view == FILES_VIEW
    }

    pub fn root(&self) -> &Node {
        &self.root
    }

    /// The name the user gave the session tab `tab`, if any (#106).
    pub fn label_of(&self, tab: TabId) -> Option<&str> {
        self.labels.get(&tab).map(String::as_str)
    }

    /// Gives the session tab `tab` a name of its own, in place of the
    /// host's: trimmed, cut to [`MAX_LABEL`] characters; none or an empty
    /// one gives the host's back. A view tab is refused.
    pub fn rename_tab(&mut self, tab: TabId, label: Option<&str>) -> Result<(), LayoutError> {
        self.find_session_tab(tab)?;
        let label = label.map(tidy_label).unwrap_or_default();
        let before = self.labels.get(&tab);
        if (label.is_empty() && before.is_none()) || before == Some(&label) {
            return Ok(());
        }
        if label.is_empty() {
            self.labels.remove(&tab);
        } else {
            self.labels.insert(tab, label);
        }
        self.changed();
        Ok(())
    }

    /// Raised by every change.
    pub fn revision(&self) -> u64 {
        self.revision
    }

    pub fn active_pane(&self) -> PaneId {
        self.active_pane
    }

    /// The tab shown in the active pane.
    pub fn active_tab(&self) -> Option<TabId> {
        self.pane(self.active_pane).and_then(|pane| pane.active)
    }

    /// Every pane, in reading order (left to right, top to bottom).
    pub fn panes(&self) -> Vec<PaneId> {
        let mut panes = Vec::new();
        each_pane(&self.root, &mut |pane| panes.push(pane.id));
        panes
    }

    pub fn pane(&self, id: PaneId) -> Option<&Pane> {
        let mut found = None;
        each_pane(&self.root, &mut |pane| {
            if pane.id == id {
                found = Some(pane);
            }
        });
        found
    }

    /// The pane holding `tab`.
    pub fn pane_of(&self, tab: TabId) -> Option<PaneId> {
        let mut found = None;
        each_pane(&self.root, &mut |pane| {
            if pane.tabs.contains(&tab) {
                found = Some(pane.id);
            }
        });
        found
    }

    /// The tab each pane shows, in reading order: the ones on screen.
    pub fn visible_tabs(&self) -> Vec<TabId> {
        let mut tabs = Vec::new();
        each_pane(&self.root, &mut |pane| tabs.extend(pane.active));
        tabs
    }

    /// What `tab` holds; `None` for a tab that does not exist.
    pub fn tab_kind(&self, tab: TabId) -> Option<&TabKind> {
        self.kinds.get(&tab)
    }

    /// Whether `tab` exists and shows a view.
    pub fn is_view(&self, tab: TabId) -> bool {
        matches!(self.tab_kind(tab), Some(TabKind::View(_)))
    }

    /// The tab showing `view`, if it is open.
    pub fn view_tab(&self, view: &View) -> Option<TabId> {
        self.kinds
            .iter()
            .find(|(_, kind)| matches!(kind, TabKind::View(open) if open == view))
            .map(|(&tab, _)| tab)
    }

    /// A new session tab at the end of the active pane, shown.
    pub fn open_tab(&mut self) -> TabId {
        self.open_new(TabKind::Session)
    }

    /// Shows `view`: its tab if it is open (that pane becomes active),
    /// else a new tab at the end of the active pane. A session window
    /// refuses every view but Files.
    pub fn open_view(&mut self, view: View) -> Result<TabId, LayoutError> {
        if !self.allows_view(&view) {
            return Err(LayoutError::NoViewTabs);
        }
        if let Some(tab) = self.view_tab(&view) {
            self.activate(tab).expect("the view's tab exists");
            return Ok(tab);
        }
        Ok(self.open_new(TabKind::View(view)))
    }

    /// The tab showing `from` shows it about `subject` from now on (its
    /// subject was renamed: a host moved, say), in its place; returns that
    /// tab, or `None` if `from` is not open. If a tab already shows the
    /// view about `subject`, that one stays and `from`'s tab closes
    /// (Files tabs follow by [`Self::move_files`]).
    pub fn retarget_view(&mut self, from: &View, subject: Option<String>) -> Option<TabId> {
        let tab = self.view_tab(from)?;
        let to = View::new(from.view.clone(), subject);
        if to == *from {
            return Some(tab);
        }
        if let Some(open) = self.view_tab(&to) {
            self.close_tab(tab).expect("the view's tab exists");
            return Some(open);
        }
        self.kinds.insert(tab, TabKind::View(to));
        self.changed();
        Some(tab)
    }

    /// The Files tabs follow the hosts of `moves`, which were renamed or
    /// moved (#463), each in its place; returns whether any tab changed. A
    /// new id that already has a tab had it from a host deleted since (no
    /// host moves onto one that is there): that tab closes, whether or not
    /// the host moved there has one here, as its browser and transfers were
    /// closed ([`crate::files::FileBrowsers::move_hosts`]) and it would show
    /// the files of one device under the name of another.
    pub fn move_files(&mut self, moves: &[HostMove]) -> bool {
        let files = |host: &HostId| View::new(FILES_VIEW, Some(host.as_str().to_owned()));
        let before = self.revision;
        let left: HashSet<&HostId> = moves.iter().map(|host| &host.from).collect();
        for taken in moves.iter().map(|host| &host.to) {
            if left.contains(taken) {
                continue;
            }
            if let Some(tab) = self.view_tab(&files(taken)) {
                self.close_tab(tab).expect("the view's tab exists");
            }
        }
        for host in moves {
            self.retarget_view(&files(&host.from), Some(host.to.as_str().to_owned()));
        }
        self.revision != before
    }

    fn open_new(&mut self, kind: TabKind) -> TabId {
        let tab = TabId(self.new_id());
        self.kinds.insert(tab, kind);
        let pane = self.active_pane;
        let pane = self.pane_mut(pane).expect("the active pane exists");
        pane.tabs.push(tab);
        pane.active = Some(tab);
        self.changed();
        tab
    }

    /// A new tab right after `beside`, in its pane, shown.
    pub fn open_tab_beside(&mut self, beside: TabId) -> Result<TabId, LayoutError> {
        let pane_id = self.find_tab(beside)?;
        let tab = TabId(self.new_id());
        self.kinds.insert(tab, TabKind::Session);
        let pane = self.pane_mut(pane_id).expect("found above");
        let at = position(&pane.tabs, beside) + 1;
        pane.tabs.insert(at, tab);
        pane.active = Some(tab);
        self.active_pane = pane_id;
        self.changed();
        Ok(tab)
    }

    /// Shows `tab` and makes its pane the active one.
    pub fn activate(&mut self, tab: TabId) -> Result<(), LayoutError> {
        let pane_id = self.find_tab(tab)?;
        self.pane_mut(pane_id).expect("found above").active = Some(tab);
        self.active_pane = pane_id;
        self.changed();
        Ok(())
    }

    pub fn activate_pane(&mut self, pane: PaneId) -> Result<(), LayoutError> {
        self.find_pane(pane)?;
        self.active_pane = pane;
        self.changed();
        Ok(())
    }

    /// Shows the connect view in `pane` (its tabs stay) and makes it active.
    pub fn show_connect_view(&mut self, pane: PaneId) -> Result<(), LayoutError> {
        self.find_pane(pane)?;
        self.pane_mut(pane).expect("found above").active = None;
        self.active_pane = pane;
        self.changed();
        Ok(())
    }

    /// Shows the next tab of the active pane, going round; from the connect
    /// view, the first.
    pub fn next_tab(&mut self) {
        self.step(1);
    }

    /// Shows the previous tab of the active pane, going round; from the
    /// connect view, the last.
    pub fn previous_tab(&mut self) {
        self.step(-1);
    }

    /// Removes `tab`. Its pane then shows the tab to its right, else the one
    /// to its left; a pane left empty is removed, unless it is the last one
    /// (which then shows the connect view).
    pub fn close_tab(&mut self, tab: TabId) -> Result<(), LayoutError> {
        let pane_id = self.find_tab(tab)?;
        let pane = self.pane_mut(pane_id).expect("found above");
        take_tab(pane, tab);
        if pane.tabs.is_empty() {
            self.remove_pane_if_not_last(pane_id);
        }
        self.forget(tab);
        self.changed();
        Ok(())
    }

    /// Removes `tab` and shows the connect view in its pane, which stays and
    /// becomes active: for starting a new connection in its place.
    pub fn dismiss_tab(&mut self, tab: TabId) -> Result<(), LayoutError> {
        let pane_id = self.find_tab(tab)?;
        let pane = self.pane_mut(pane_id).expect("found above");
        take_tab(pane, tab);
        pane.active = None;
        self.active_pane = pane_id;
        self.forget(tab);
        self.changed();
        Ok(())
    }

    /// Moves `tab` by `offset` places within its pane, stopping at either end.
    pub fn move_tab_by(&mut self, tab: TabId, offset: isize) -> Result<(), LayoutError> {
        let pane_id = self.find_tab(tab)?;
        let pane = self.pane_mut(pane_id).expect("found above");
        let from = position(&pane.tabs, tab);
        let last = pane.tabs.len() - 1;
        let to = from.saturating_add_signed(offset).min(last);
        let moved = pane.tabs.remove(from);
        pane.tabs.insert(to, moved);
        self.changed();
        Ok(())
    }

    /// Moves `tab` into `pane` (its own or another) before the tab at `index`
    /// among that pane's other tabs (past the end: last), shows it there and
    /// makes that pane active. A pane it leaves empty is removed.
    pub fn move_tab(&mut self, tab: TabId, pane: PaneId, index: usize) -> Result<(), LayoutError> {
        let from = self.find_tab(tab)?;
        self.find_pane(pane)?;
        take_tab(self.pane_mut(from).expect("found above"), tab);
        let target = self.pane_mut(pane).expect("found above");
        let at = index.min(target.tabs.len());
        target.tabs.insert(at, tab);
        target.active = Some(tab);
        self.active_pane = pane;
        if from != pane && self.pane(from).is_some_and(|left| left.tabs.is_empty()) {
            self.remove_pane_if_not_last(from);
        }
        self.changed();
        Ok(())
    }

    /// Moves `tab`, which just arrived in the pane `came.0` (showing the tab
    /// `came.1` before), as [`Layout::move_tab`] does, and leaves that pane
    /// as it was: showing that tab, or without one.
    fn place_arrived(
        &mut self,
        tab: TabId,
        (from, showed): (PaneId, Option<TabId>),
        pane: PaneId,
        index: usize,
    ) -> Result<(), LayoutError> {
        self.find_pane(pane)?;
        if from == pane || self.find_tab(tab)? != from {
            return self.move_tab(tab, pane, index);
        }
        let left = self.pane_mut(from).expect("found above");
        let shown = left.active == Some(tab);
        take_tab(left, tab);
        // Unless the tab it showed has gone since.
        if shown && showed.is_none_or(|before| left.tabs.contains(&before)) {
            left.active = showed;
        }
        // Its own tab closed meanwhile: a pane left empty goes.
        let emptied = left.tabs.is_empty() && showed.is_some();
        let target = self.pane_mut(pane).expect("found above");
        let at = index.min(target.tabs.len());
        target.tabs.insert(at, tab);
        target.active = Some(tab);
        self.active_pane = pane;
        if emptied {
            self.remove_pane_if_not_last(from);
        }
        self.changed();
        Ok(())
    }

    /// Adds a pane beside `pane` (on its right, or below it), which becomes
    /// active. If `pane` has more than one tab, the one it shows moves into
    /// the new pane; otherwise the new pane is empty, for a new connection.
    pub fn split(&mut self, pane: PaneId, direction: Split) -> Result<PaneId, LayoutError> {
        self.find_pane(pane)?;
        let mut new = empty_pane(PaneId(self.new_id()));
        let source = self.pane_mut(pane).expect("found above");
        if let (true, Some(shown)) = (source.tabs.len() > 1, source.active) {
            take_tab(source, shown);
            new.tabs.push(shown);
            new.active = Some(shown);
        }
        let id = new.id;
        let mut new = Some(new);
        split_at(&mut self.root, pane, direction, &mut new);
        debug_assert!(new.is_none(), "the pane was found above");
        self.active_pane = id;
        self.changed();
        Ok(id)
    }

    /// Moves the divider on the right (`Split::Right`) or lower (`Split::Down`)
    /// edge of `pane`'s branch of the layout, so that the part before it takes
    /// `ratio` of the room the two parts beside the divider share (kept
    /// between [`MIN_SHARE_RATIO`] and its complement, infinities included;
    /// NaN moves nothing). `None` evens the two. Returns whether the divider
    /// moved: `pane` has such a divider, and the ratio is a number.
    pub fn set_divider(
        &mut self,
        pane: PaneId,
        direction: Split,
        ratio: Option<f64>,
    ) -> Result<bool, LayoutError> {
        self.find_pane(pane)?;
        // Not a number: there is no place to move the divider to.
        if ratio.is_some_and(f64::is_nan) {
            return Ok(false);
        }
        let moved = set_divider_in(&mut self.root, pane, direction, ratio);
        if moved {
            self.changed();
        }
        Ok(moved)
    }

    /// Removes `pane`, giving its tabs to the pane before it in reading order
    /// (after its own), else the one after it (before its own). That pane
    /// keeps showing its tab, unless `pane` was the active one: then it shows
    /// the tab `pane` showed, and becomes active.
    pub fn close_pane(&mut self, pane: PaneId) -> Result<(), LayoutError> {
        self.find_pane(pane)?;
        let Some((neighbour, before)) = self.neighbour(pane) else {
            return Err(LayoutError::LastPane);
        };
        let closing = self.pane(pane).expect("found above").clone();
        let was_active = self.active_pane == pane;
        remove_pane(&mut self.root, pane);
        let target = self.pane_mut(neighbour).expect("listed above");
        if before {
            target.tabs.extend(&closing.tabs);
        } else {
            target.tabs.splice(0..0, closing.tabs.iter().copied());
        }
        if was_active {
            if closing.active.is_some() {
                target.active = closing.active;
            }
            self.active_pane = neighbour;
        }
        self.changed();
        Ok(())
    }

    /// Drops what the layout knew about a tab that is gone.
    fn forget(&mut self, tab: TabId) {
        self.kinds.remove(&tab);
        self.descriptions.remove(&tab);
        self.made_for.remove(&tab);
        self.labels.remove(&tab);
        self.pending.remove(&tab);
    }

    fn step(&mut self, by: isize) {
        let pane = self.active_pane;
        let pane = self.pane_mut(pane).expect("the active pane exists");
        if pane.tabs.is_empty() {
            return;
        }
        let count = pane.tabs.len() as isize;
        let next = match pane.active {
            Some(tab) => (position(&pane.tabs, tab) as isize + by).rem_euclid(count),
            None if by > 0 => 0,
            None => count - 1,
        };
        pane.active = Some(pane.tabs[next as usize]);
        self.changed();
    }

    /// Removes an empty `pane` unless it is the only one; the pane before it
    /// (else after it) becomes active if it was.
    fn remove_pane_if_not_last(&mut self, pane: PaneId) {
        let Some((neighbour, _)) = self.neighbour(pane) else {
            return;
        };
        remove_pane(&mut self.root, pane);
        if self.active_pane == pane {
            self.active_pane = neighbour;
        }
    }

    /// The pane that takes over from `pane` when it goes: the one before it
    /// in reading order (`true`), else the one after it (`false`); `None`
    /// when it is the only pane.
    fn neighbour(&self, pane: PaneId) -> Option<(PaneId, bool)> {
        let panes = self.panes();
        let at = panes.iter().position(|&id| id == pane)?;
        match at.checked_sub(1) {
            Some(previous) => Some((panes[previous], true)),
            None => panes.get(at + 1).map(|&next| (next, false)),
        }
    }

    fn find_tab(&self, tab: TabId) -> Result<PaneId, LayoutError> {
        self.pane_of(tab).ok_or(LayoutError::NoSuchTab(tab))
    }

    /// Whether `tab` exists and holds a session.
    fn find_session_tab(&self, tab: TabId) -> Result<(), LayoutError> {
        self.find_tab(tab)?;
        if self.is_view(tab) {
            return Err(LayoutError::NotASession(tab));
        }
        Ok(())
    }

    fn find_pane(&self, pane: PaneId) -> Result<(), LayoutError> {
        match self.pane(pane) {
            Some(_) => Ok(()),
            None => Err(LayoutError::NoSuchPane(pane)),
        }
    }

    fn pane_mut(&mut self, id: PaneId) -> Option<&mut Pane> {
        pane_mut(&mut self.root, id)
    }

    fn new_id(&mut self) -> u64 {
        let id = self.next_id;
        self.next_id += 1;
        id
    }

    fn changed(&mut self) {
        self.revision += 1;
    }
}

fn empty_pane(id: PaneId) -> Pane {
    Pane {
        id,
        tabs: Vec::new(),
        active: None,
    }
}

fn position(tabs: &[TabId], tab: TabId) -> usize {
    tabs.iter()
        .position(|&t| t == tab)
        .expect("the tab is in this pane")
}

/// Removes `tab` from `pane`; if it was shown, shows its right neighbour,
/// else its left one.
fn take_tab(pane: &mut Pane, tab: TabId) {
    let at = position(&pane.tabs, tab);
    pane.tabs.remove(at);
    if pane.active == Some(tab) {
        pane.active = pane
            .tabs
            .get(at)
            .or_else(|| at.checked_sub(1).and_then(|left| pane.tabs.get(left)))
            .copied();
    }
}

fn each_pane<'a>(node: &'a Node, visit: &mut impl FnMut(&'a Pane)) {
    match node {
        Node::Pane(pane) => visit(pane),
        Node::Split(split) => {
            for child in &split.children {
                each_pane(child, visit);
            }
        }
    }
}

fn pane_mut(node: &mut Node, id: PaneId) -> Option<&mut Pane> {
    match node {
        Node::Pane(pane) => (pane.id == id).then_some(pane),
        Node::Split(split) => split
            .children
            .iter_mut()
            .find_map(|child| pane_mut(child, id)),
    }
}

/// Puts `new` beside the pane `id`: into its parent split if that goes the
/// same way, else into a new split in the pane's place.
fn split_at(node: &mut Node, id: PaneId, direction: Split, new: &mut Option<Pane>) {
    match node {
        Node::Pane(pane) if pane.id == id => {
            let old = std::mem::replace(node, Node::Pane(empty_pane(id)));
            let new = new.take().expect("put in once");
            *node = Node::Split(SplitNode {
                direction,
                children: vec![old, Node::Pane(new)],
                shares: vec![0.5, 0.5],
            });
        }
        Node::Pane(_) => {}
        Node::Split(split) => {
            let here = split
                .children
                .iter()
                .position(|child| matches!(child, Node::Pane(pane) if pane.id == id))
                .filter(|_| split.direction == direction);
            if let Some(at) = here {
                let new = new.take().expect("put in once");
                // The new pane takes half of the room the old one had.
                let half = split.shares[at] / 2.0;
                split.shares[at] = half;
                split.shares.insert(at + 1, half);
                split.children.insert(at + 1, Node::Pane(new));
                return;
            }
            for child in &mut split.children {
                if new.is_none() {
                    return;
                }
                split_at(child, id, direction, new);
            }
        }
    }
}

/// Removes the pane `id` (not the root) and tidies the splits around it.
fn remove_pane(root: &mut Node, id: PaneId) {
    fn remove(node: &mut Node, id: PaneId) {
        if let Node::Split(split) = node {
            let mut shares = std::mem::take(&mut split.shares).into_iter();
            let mut kept = Vec::new();
            split.children.retain(|child| {
                let share = shares.next().unwrap_or(0.0);
                let keep = !matches!(child, Node::Pane(pane) if pane.id == id);
                if keep {
                    kept.push(share);
                }
                keep
            });
            split.shares = kept;
            normalize(&mut split.shares);
            for child in &mut split.children {
                remove(child, id);
            }
        }
    }
    remove(root, id);
    tidy(root);
}

/// Replaces splits with one child by that child, and merges a split into its
/// parent when both go the same way.
fn tidy(node: &mut Node) {
    let Node::Split(split) = node else { return };
    for child in &mut split.children {
        tidy(child);
    }
    let direction = split.direction;
    let children = std::mem::take(&mut split.children);
    let shares = std::mem::take(&mut split.shares);
    for (child, share) in children.into_iter().zip(shares) {
        match child {
            Node::Split(inner) if inner.direction == direction => {
                // The merged children keep their size: their share of the
                // room the inner split had, within the room it had here.
                split
                    .shares
                    .extend(inner.shares.iter().map(|inner_share| inner_share * share));
                split.children.extend(inner.children);
            }
            other => {
                split.children.push(other);
                split.shares.push(share);
            }
        }
    }
    normalize(&mut split.shares);
    if split.children.len() == 1 {
        let only = split.children.pop().expect("one child");
        *node = only;
    }
}

/// Scales `shares` to add up to 1.
fn normalize(shares: &mut [f64]) {
    let total: f64 = shares.iter().sum();
    if total > 0.0 {
        for share in shares {
            *share /= total;
        }
    }
}

/// Moves the divider after the child holding `pane`'s branch, in the nearest
/// split going `direction` where that branch is not the last child.
fn set_divider_in(node: &mut Node, pane: PaneId, direction: Split, ratio: Option<f64>) -> bool {
    let Node::Split(split) = node else {
        return false;
    };
    let holding = split.children.iter().position(|child| {
        let mut found = false;
        each_pane(child, &mut |p| found |= p.id == pane);
        found
    });
    let Some(at) = holding else { return false };
    // A deeper split going the same way holds the divider nearer the pane.
    if set_divider_in(&mut split.children[at], pane, direction, ratio) {
        return true;
    }
    if split.direction != direction || at + 1 >= split.children.len() {
        return false;
    }
    let pair = split.shares[at] + split.shares[at + 1];
    let first = match ratio {
        Some(ratio) => ratio.clamp(MIN_SHARE_RATIO, 1.0 - MIN_SHARE_RATIO) * pair,
        // Even: the two take the same.
        None => pair / 2.0,
    };
    split.shares[at] = first;
    split.shares[at + 1] = pair - first;
    true
}
