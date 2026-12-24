//! A layout kept for later (#104): the tabs of a window, its panes and
//! their sizes, as far as they can be opened again.
//!
//! What is kept of a tab is what it was about, never a login: a workspace
//! host by id (and how it was opened), a shell on this computer, or a view.
//! A quick connection holds a typed password and no host id, so it is left
//! out; the same goes for a session through the system's ssh client.
//!
//! **Restoring never connects.** [`Layout::restore`] makes tabs that hold
//! nothing yet (the interface shows each as a closed bar), and no session
//! may open in one until the core releases it ([`Windows::release_restored`],
//! checked again where a session opens, [`Windows::check_open`]). It decides
//! at that moment, from the workspace as it is then (a host marked
//! production since, or one that inherits it from its folder, or one reached
//! through a production jump host, is production): a production tab is
//! released only for the one press of its own button. "Connect all" and the
//! preference that connects at a start go through the same decision, so
//! they leave production tabs closed.

use serde::{Deserialize, Serialize};

use super::tidy_label;

/// `tab` with its own name put through [`tidy_label`]; an emptied one is none.
fn tidy_saved_label(tab: &SavedTab) -> SavedTab {
    let mut tab = tab.clone();
    if let SavedTab::Host { label, .. } | SavedTab::Local { label, .. } = &mut tab {
        *label = label.as_deref().map(tidy_label).filter(|l| !l.is_empty());
    }
    tab
}

use super::{
    empty_pane, Layout, LayoutError, Node, Pane, PaneId, Split, SplitNode, TabId, TabKind, View,
};
use crate::workspace::{HostId, MadeFor};

/// The views whose tab opens again from its name and subject alone. The
/// others show a run, a job or an import that is gone with the page.
pub const KEPT_VIEWS: [&str; 5] = ["host", "snippet", "preferences", "highlights", "platforms"];

/// How a workspace host was opened.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SavedProtocol {
    /// The host's own protocol (SSH, or what its settings say).
    Own,
    /// Telnet, whatever the host's protocol.
    Telnet,
    /// Raw TCP, whatever the host's protocol (#133).
    Raw,
    /// Its serial console.
    Serial,
}

/// What a tab was.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum SavedTab {
    /// A session to a workspace host.
    Host {
        host: HostId,
        protocol: SavedProtocol,
        /// The host's label, for a closed tab and the offer.
        name: String,
        /// The name the user gave the tab (#106), if any.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        label: Option<String>,
    },
    /// A shell on this computer; `None` is the one the preference names.
    Local {
        shell: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        label: Option<String>,
    },
    /// A view, such as the host editor.
    View {
        view: String,
        subject: Option<String>,
    },
    /// A kind of tab a newer version kept: read, never restored, never
    /// written back by this version (the library keeps the file own JSON).
    #[serde(other)]
    Unknown,
}

/// A pane of a saved layout.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SavedPane {
    pub tabs: Vec<SavedTab>,
    /// The index in `tabs` of the tab shown.
    pub active: Option<usize>,
}

/// A part of a saved layout.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum SavedNode {
    Pane(SavedPane),
    Split {
        direction: Split,
        shares: Vec<f64>,
        children: Vec<SavedNode>,
    },
}

/// A window's layout, as kept.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SavedLayout {
    pub root: SavedNode,
    /// The pane that was active, by its place in reading order.
    pub active_pane: usize,
}

impl SavedLayout {
    /// How many tabs it holds.
    pub fn tab_count(&self) -> usize {
        fn count(node: &SavedNode) -> usize {
            match node {
                SavedNode::Pane(pane) => pane.tabs.len(),
                SavedNode::Split { children, .. } => children.iter().map(count).sum(),
            }
        }
        count(&self.root)
    }

    /// How many panes it has.
    pub fn pane_count(&self) -> usize {
        fn count(node: &SavedNode) -> usize {
            match node {
                SavedNode::Pane(_) => 1,
                SavedNode::Split { children, .. } => children.iter().map(count).sum(),
            }
        }
        count(&self.root)
    }

    /// The labels of its host tabs, in reading order.
    pub fn names(&self) -> Vec<String> {
        fn walk(node: &SavedNode, found: &mut Vec<String>) {
            match node {
                SavedNode::Pane(pane) => {
                    for tab in &pane.tabs {
                        if let SavedTab::Host { name, .. } = tab {
                            found.push(name.clone());
                        }
                    }
                }
                SavedNode::Split { children, .. } => {
                    for child in children {
                        walk(child, found);
                    }
                }
            }
        }
        let mut found = Vec::new();
        walk(&self.root, &mut found);
        found
    }
}

/// A tab made by [`Layout::restore`]: what it was, and whether its host was
/// production when the layout came back (what the closed tab shows; the
/// decision to connect is made again then, [`Windows::release_restored`]).
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct RestoredTab {
    pub tab: TabId,
    pub saved: SavedTab,
    pub production: bool,
}

/// The result of [`Layout::restore`].
#[derive(Debug)]
pub struct Restored {
    pub layout: Layout,
    /// The session tabs, each closed until the user connects it, in
    /// reading order. View tabs are not here: they open at once.
    pub tabs: Vec<RestoredTab>,
    /// Tabs left out: a host no longer in the workspace.
    pub dropped: usize,
}

impl Layout {
    /// Says what the session tab `tab` connects to, for [`Self::save`];
    /// `None` for one a layout cannot keep (a quick connection). Not a
    /// change to what the window shows.
    pub fn describe_tab(&mut self, tab: TabId, saved: Option<SavedTab>) -> Result<(), LayoutError> {
        self.find_tab(tab)?;
        match (self.kinds.get(&tab), saved) {
            (Some(TabKind::Session), Some(saved)) => {
                self.descriptions.insert(tab, saved);
            }
            _ => {
                self.descriptions.remove(&tab);
            }
        }
        Ok(())
    }

    /// Says that what `tab` names (its host, its snippet) is in `workspace`,
    /// for [`Self::kept_for`]. Not a change to what the window shows.
    pub fn tab_made_for(&mut self, tab: TabId, workspace: &MadeFor) -> Result<(), LayoutError> {
        self.find_tab(tab)?;
        self.made_for.insert(tab, workspace.clone());
        Ok(())
    }

    /// [`Self::tab_made_for`] for every tab: a layout restored in `workspace`.
    pub fn made_for(&mut self, workspace: &MadeFor) {
        let tabs = self.kinds.keys();
        self.made_for = tabs.map(|&tab| (tab, workspace.clone())).collect();
    }

    /// This layout as it is kept for `workspace`: without the tabs that name
    /// a host or a snippet of another one. Sessions stay open over a switch
    /// of workspace, and tabs close one by one after it; kept for the new
    /// workspace, `core-sw1` of the old one would come back as its own (#518).
    pub fn kept_for(&self, workspace: &MadeFor) -> Layout {
        let mut kept = self.clone();
        for (&tab, made_for) in &self.made_for {
            if made_for != workspace && self.names_something(tab) {
                kept.close_tab(tab).expect("the tab is in this layout");
            }
        }
        kept
    }

    /// Whether `tab` names something of a workspace.
    fn names_something(&self, tab: TabId) -> bool {
        match self.kinds.get(&tab) {
            Some(TabKind::View(view)) => view.subject.is_some(),
            Some(TabKind::Session) => {
                matches!(self.descriptions.get(&tab), Some(SavedTab::Host { .. }))
            }
            None => false,
        }
    }

    /// What the layout keeps: its panes and sizes, with the tabs that were
    /// described and the views.
    pub fn save(&self) -> SavedLayout {
        let mut active_pane = 0;
        let mut index = 0;
        let root = self.save_node(&self.root, &mut index, &mut active_pane);
        SavedLayout { root, active_pane }
    }

    fn save_node(&self, node: &Node, index: &mut usize, active_pane: &mut usize) -> SavedNode {
        match node {
            Node::Pane(pane) => {
                if pane.id == self.active_pane {
                    *active_pane = *index;
                }
                *index += 1;
                let mut tabs = Vec::new();
                let mut active = None;
                for &tab in &pane.tabs {
                    let saved = match self.kinds.get(&tab) {
                        Some(TabKind::View(View { view, subject }))
                            if KEPT_VIEWS.contains(&view.as_str()) =>
                        {
                            Some(SavedTab::View {
                                view: view.clone(),
                                subject: subject.clone(),
                            })
                        }
                        Some(TabKind::View(_)) => None,
                        Some(TabKind::Session) => {
                            self.descriptions.get(&tab).cloned().map(|mut saved| {
                                if let SavedTab::Host { label, .. }
                                | SavedTab::Local { label, .. } = &mut saved
                                {
                                    *label = self.labels.get(&tab).cloned();
                                }
                                saved
                            })
                        }
                        None => None,
                    };
                    if let Some(saved) = saved {
                        if pane.active == Some(tab) {
                            active = Some(tabs.len());
                        }
                        tabs.push(saved);
                    }
                }
                SavedNode::Pane(SavedPane { tabs, active })
            }
            Node::Split(split) => SavedNode::Split {
                direction: split.direction,
                shares: split.shares.clone(),
                children: split
                    .children
                    .iter()
                    .map(|child| self.save_node(child, index, active_pane))
                    .collect(),
            },
        }
    }

    /// A layout made from `saved`, for a main window (view tabs open) or a
    /// session window (they do not: `views`). `host` says whether a host is
    /// production (as [`crate::workspace::Workspace::production_hosts`]
    /// has it), `None` when the workspace no longer has it: that tab is left
    /// out.
    /// Nothing is connected: see the module's note.
    pub fn restore(
        saved: &SavedLayout,
        views: bool,
        host: &dyn Fn(&HostId) -> Option<bool>,
    ) -> Restored {
        let first_id = Layout::new().next_id;
        Self::restore_from(saved, views, host, first_id)
    }

    /// As [`Layout::restore`], its panes and tabs numbered from `first_id`:
    /// a layout that replaces another shares no id with it (#538).
    pub(super) fn restore_from(
        saved: &SavedLayout,
        views: bool,
        host: &dyn Fn(&HostId) -> Option<bool>,
        first_id: u64,
    ) -> Restored {
        let mut layout = if views {
            Layout::new()
        } else {
            Layout::for_session_window()
        };
        layout.next_id = first_id;
        let mut tabs = Vec::new();
        let mut dropped = 0;
        let mut panes = Vec::new();
        let root = layout.restore_node(&saved.root, host, &mut tabs, &mut dropped, &mut panes);
        layout.root = root;
        layout.active_pane = panes
            .get(saved.active_pane)
            .or(panes.first())
            .copied()
            .unwrap_or(PaneId(1));
        if layout.pane(layout.active_pane).is_none() {
            layout.root = Node::Pane(empty_pane(PaneId(1)));
            layout.active_pane = PaneId(1);
        }
        layout.changed();
        Restored {
            layout,
            tabs,
            dropped,
        }
    }

    fn restore_node(
        &mut self,
        node: &SavedNode,
        host: &dyn Fn(&HostId) -> Option<bool>,
        tabs: &mut Vec<RestoredTab>,
        dropped: &mut usize,
        panes: &mut Vec<PaneId>,
    ) -> Node {
        match node {
            SavedNode::Pane(saved) => {
                let id = PaneId(self.new_id());
                panes.push(id);
                let mut pane = Pane {
                    id,
                    tabs: Vec::new(),
                    active: None,
                };
                for (at, tab) in saved.tabs.iter().enumerate() {
                    // A name read from the file goes through the rule of a
                    // rename: the file is input like any other.
                    let tab = &tidy_saved_label(tab);
                    let (kind, production) = match tab {
                        SavedTab::View { view, subject } => {
                            let view = View::new(view.clone(), subject.clone());
                            if !self.allows_view(&view) {
                                continue;
                            }
                            (TabKind::View(view), false)
                        }
                        SavedTab::Unknown => {
                            *dropped += 1;
                            continue;
                        }
                        SavedTab::Local { .. } => (TabKind::Session, false),
                        SavedTab::Host { host: id, .. } => match host(id) {
                            Some(production) => (TabKind::Session, production),
                            None => {
                                *dropped += 1;
                                continue;
                            }
                        },
                    };
                    let new = TabId(self.new_id());
                    if matches!(kind, TabKind::Session) {
                        self.descriptions.insert(new, tab.clone());
                        self.pending.insert(new);
                        if let SavedTab::Host {
                            label: Some(label), ..
                        }
                        | SavedTab::Local {
                            label: Some(label), ..
                        } = tab
                        {
                            self.labels.insert(new, label.clone());
                        }
                        tabs.push(RestoredTab {
                            tab: new,
                            saved: tab.clone(),
                            production,
                        });
                    }
                    self.kinds.insert(new, kind);
                    pane.tabs.push(new);
                    if saved.active == Some(at) {
                        pane.active = Some(new);
                    }
                }
                if pane.active.is_none() {
                    pane.active = pane.tabs.first().copied();
                }
                Node::Pane(pane)
            }
            SavedNode::Split {
                direction,
                shares,
                children,
            } => {
                let children: Vec<Node> = children
                    .iter()
                    .map(|child| self.restore_node(child, host, tabs, dropped, panes))
                    .collect();
                if children.is_empty() {
                    // A file edited by hand: a split of nothing.
                    let id = PaneId(self.new_id());
                    panes.push(id);
                    return Node::Pane(empty_pane(id));
                }
                let mut node = Node::Split(SplitNode {
                    direction: *direction,
                    shares: even_if_wrong(shares, children.len()),
                    children,
                });
                super::tidy(&mut node);
                node
            }
        }
    }
}

/// `shares` if they fit `count` children (each above zero), else equal
/// ones: a layout file edited by hand is never trusted for its sizes.
fn even_if_wrong(shares: &[f64], count: usize) -> Vec<f64> {
    let total: f64 = shares.iter().sum();
    let fine = shares.len() == count
        && shares.iter().all(|share| share.is_finite() && *share > 0.0)
        && total.is_finite()
        && total > 0.0;
    if fine {
        shares.iter().map(|share| share / total).collect()
    } else {
        vec![1.0 / count as f64; count]
    }
}
