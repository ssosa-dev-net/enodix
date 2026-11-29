//! Layouts kept for later (#104): what a window looks like is saved, offered
//! at the next start and opened again with closed tabs; named layouts.
//! Restoring never connects, and never reconnects a production host by
//! itself.

use enodix_core::layout::{
    Layout, LayoutStore, Node, SavedLayout, SavedNode, SavedPane, SavedProtocol, SavedTab, Split,
    View, WindowId, Windows,
};
use enodix_core::paste::PasteSafety;
use enodix_core::workspace::{Environment, HostId};
use tempfile::TempDir;

fn host_tab(path: &str) -> SavedTab {
    SavedTab::Host {
        host: HostId::new(path),
        protocol: SavedProtocol::Own,
        name: path.rsplit('/').next().unwrap().to_string(),
    }
}

/// A layout of `a | (b over c)`, the hosts opened and described, the
/// divider moved, the first tab shown.
fn three_panes() -> Layout {
    let mut layout = Layout::new();
    let first = layout.active_pane();
    let a = layout.open_tab();
    layout.describe_tab(a, Some(host_tab("core/r1"))).unwrap();
    let second = layout.split(first, Split::Right).unwrap();
    let b = layout.open_tab();
    layout.describe_tab(b, Some(host_tab("core/r2"))).unwrap();
    layout.split(second, Split::Down).unwrap();
    let c = layout.open_tab();
    layout.describe_tab(c, Some(host_tab("edge/sw1"))).unwrap();
    layout.set_divider(first, Split::Right, Some(0.3)).unwrap();
    layout.activate(a).unwrap();
    layout
}

fn known(_: &HostId) -> Option<PasteSafety> {
    Some(PasteSafety::default())
}

/// Every host is known; `production` is the one marked production.
fn with_production(production: &'static str) -> impl Fn(&HostId) -> Option<PasteSafety> {
    move |host| {
        let environment = (host.as_str() == production).then_some(Environment::Production);
        Some(PasteSafety {
            environment,
            line_delay_ms: 0,
        })
    }
}

fn shares(layout: &Layout) -> Vec<f64> {
    match layout.root() {
        Node::Split(split) => split.shares.clone(),
        Node::Pane(_) => panic!("expected a split"),
    }
}

#[test]
fn a_saved_layout_comes_back_with_its_panes_sizes_and_tabs_in_order() {
    let saved = three_panes().save();
    assert_eq!(saved.tab_count(), 3);
    assert_eq!(saved.pane_count(), 3);

    let restored = Layout::restore(&saved, true, &known);

    assert_eq!(restored.dropped, 0);
    assert_eq!(restored.layout.panes().len(), 3);
    let kept: Vec<SavedTab> = restored.tabs.iter().map(|tab| tab.saved.clone()).collect();
    assert_eq!(
        kept,
        vec![
            host_tab("core/r1"),
            host_tab("core/r2"),
            host_tab("edge/sw1")
        ]
    );
    let outer = shares(&restored.layout);
    assert!((outer[0] - 0.3).abs() < 1e-9 && (outer[1] - 0.7).abs() < 1e-9);
    // Saved again, it is the same: nothing was lost on the way.
    assert_eq!(restored.layout.save(), saved);
    // The tab that was shown in the active pane is shown again.
    assert_eq!(restored.layout.active_tab(), Some(restored.tabs[0].tab));
}

#[test]
fn a_saved_layout_is_written_as_plain_data_and_read_back() {
    let saved = three_panes().save();
    let text = serde_json::to_string(&saved).unwrap();
    assert_eq!(serde_json::from_str::<SavedLayout>(&text).unwrap(), saved);
}

#[test]
fn tabs_that_cannot_be_opened_again_are_not_kept() {
    let mut layout = Layout::new();
    let described = layout.open_tab();
    layout
        .describe_tab(described, Some(host_tab("core/r1")))
        .unwrap();
    // A quick connection: no host id, and it holds a typed password.
    let quick = layout.open_tab();
    layout.describe_tab(quick, None).unwrap();
    // One nobody described.
    layout.open_tab();
    layout.open_view(View::new("preferences", None)).unwrap();

    let saved = layout.save();

    assert_eq!(saved.tab_count(), 2, "the host and the view");
    let restored = Layout::restore(&saved, true, &known);
    assert_eq!(restored.tabs.len(), 1, "the view opens at once");
    assert_eq!(restored.layout.save().tab_count(), 2);
}

#[test]
fn a_host_the_workspace_no_longer_has_is_left_out() {
    let saved = three_panes().save();

    let restored = Layout::restore(&saved, true, &|host: &HostId| {
        (host.as_str() != "core/r2").then(PasteSafety::default)
    });

    assert_eq!(restored.dropped, 1);
    assert_eq!(restored.tabs.len(), 2);
    assert_eq!(restored.layout.panes().len(), 3, "its pane stays, empty");
}

#[test]
fn a_session_window_layout_restores_without_view_tabs() {
    let mut layout = Layout::new();
    let tab = layout.open_tab();
    layout.describe_tab(tab, Some(host_tab("core/r1"))).unwrap();
    layout.open_view(View::new("preferences", None)).unwrap();

    let restored = Layout::restore(&layout.save(), false, &known);

    assert!(!restored.layout.shows_views());
    assert_eq!(restored.tabs.len(), 1);
    assert_eq!(restored.layout.save().tab_count(), 1);
}

#[test]
fn sizes_that_cannot_be_right_are_made_even() {
    let pane = |name| {
        SavedNode::Pane(SavedPane {
            tabs: vec![host_tab(name)],
            active: Some(0),
        })
    };
    let saved = SavedLayout {
        root: SavedNode::Split {
            direction: Split::Right,
            shares: vec![f64::NAN, -1.0, 4.0],
            children: vec![pane("a"), pane("b")],
        },
        active_pane: 9,
    };

    let restored = Layout::restore(&saved, true, &known);

    assert_eq!(shares(&restored.layout), vec![0.5, 0.5]);
    assert_eq!(restored.layout.panes().len(), 2);
    assert!(restored
        .layout
        .panes()
        .contains(&restored.layout.active_pane()));
}

// Restoring never connects.

#[test]
fn restoring_connects_nothing_unless_the_user_chose_that() {
    let restored = Layout::restore(&three_panes().save(), true, &known);

    assert_eq!(restored.tabs.len(), 3);
    assert!(
        restored.connect_now(false).is_empty(),
        "by default, every tab waits to be connected"
    );
    assert_eq!(restored.connect_now(true).len(), 3);
}

#[test]
fn a_production_host_is_never_reconnected_without_being_named() {
    let restored = Layout::restore(&three_panes().save(), true, &with_production("core/r2"));
    assert_eq!(restored.tabs[1].saved, host_tab("core/r2"));
    assert!(restored.tabs[1].production);
    let production_tab = restored.tabs[1].tab;

    // Not by the action that reconnects all of them...
    assert_eq!(restored.reconnect_all().len(), 2);
    assert!(!restored.reconnect_all().contains(&production_tab));
    // ...and not by the preference that connects at start either.
    assert_eq!(restored.connect_now(true).len(), 2);
    assert!(!restored.connect_now(true).contains(&production_tab));
    // Nor when every host is production.
    let all = Layout::restore(&three_panes().save(), true, &|_: &HostId| {
        Some(PasteSafety {
            environment: Some(Environment::Production),
            line_delay_ms: 0,
        })
    });
    assert!(all.reconnect_all().is_empty());
    assert!(all.connect_now(true).is_empty());
}

// The window.

#[test]
fn restoring_replaces_the_windows_layout_and_its_tabs_leave_the_group() {
    let mut windows = Windows::new();
    let tab = windows.layout_mut(WindowId::MAIN).unwrap().open_tab();
    windows.join_group(WindowId::MAIN, tab).unwrap();
    assert_eq!(windows.view(WindowId::MAIN).unwrap().group_size, 1);
    let saved = three_panes().save();

    let restored = windows.restore(WindowId::MAIN, &saved, &known).unwrap();

    let now = windows.layout(WindowId::MAIN).unwrap();
    assert_eq!(now.save(), saved);
    assert_eq!(restored.tabs.len(), 3);
    assert_eq!(windows.view(WindowId::MAIN).unwrap().group_size, 0);
    assert!(windows.restore(WindowId(99), &saved, &known).is_err());
}

#[test]
fn a_restored_layout_is_newer_than_the_one_it_replaces() {
    let mut windows = Windows::new();
    for _ in 0..5 {
        windows.layout_mut(WindowId::MAIN).unwrap().open_tab();
    }
    let before = windows.layout(WindowId::MAIN).unwrap().revision();

    let restored = windows
        .restore(WindowId::MAIN, &three_panes().save(), &known)
        .unwrap();

    // The interface ignores a layout that is not newer than the one it has.
    assert!(restored.layout.revision() > before);
    assert_eq!(
        windows.layout(WindowId::MAIN).unwrap().revision(),
        restored.layout.revision()
    );
}

// The store.

fn store() -> (TempDir, LayoutStore) {
    let folder = TempDir::new().unwrap();
    let store = LayoutStore::new(folder.path());
    (folder, store)
}

#[test]
fn the_last_layout_is_offered_at_the_next_start() {
    let folder = TempDir::new().unwrap();
    LayoutStore::new(folder.path())
        .remember("ws-1", &three_panes())
        .unwrap();

    // The next launch.
    let next = LayoutStore::new(folder.path());
    let offered = next.offer("ws-1").unwrap();
    assert_eq!((offered.tabs, offered.panes), (3, 3));
    assert_eq!(offered.names, vec!["r1", "r2", "sw1"]);
    assert!(
        next.offer("another").is_none(),
        "layouts belong to a workspace"
    );
}

#[test]
fn the_first_edit_of_a_new_run_does_not_replace_what_is_on_offer() {
    let folder = TempDir::new().unwrap();
    LayoutStore::new(folder.path())
        .remember("ws-1", &three_panes())
        .unwrap();

    // The next launch: the user opens one tab before answering the offer.
    let next = LayoutStore::new(folder.path());
    let mut small = Layout::new();
    let tab = small.open_tab();
    small.describe_tab(tab, Some(host_tab("lab/x"))).unwrap();
    next.remember("ws-1", &small).unwrap();

    assert_eq!(next.offer("ws-1").unwrap().tabs, 3);
    assert_eq!(next.take_offer("ws-1").unwrap().tab_count(), 3);
    assert!(next.offer("ws-1").is_none(), "taken: no longer offered");
    // The launch after that is offered what this one ended with.
    assert_eq!(
        LayoutStore::new(folder.path()).offer("ws-1").unwrap().tabs,
        1
    );
}

#[test]
fn a_layout_with_no_tab_does_not_replace_the_last_one() {
    let folder = TempDir::new().unwrap();
    LayoutStore::new(folder.path())
        .remember("ws-1", &three_panes())
        .unwrap();

    LayoutStore::new(folder.path())
        .remember("ws-1", &Layout::new())
        .unwrap();

    assert_eq!(
        LayoutStore::new(folder.path()).offer("ws-1").unwrap().tabs,
        3
    );
}

#[test]
fn a_layout_is_saved_under_a_name_and_opened_again() {
    let (_folder, store) = store();
    let layout = three_panes();
    store
        .save_named("ws-1", "  Core routers ", &layout)
        .unwrap();
    store.save_named("ws-1", "Access", &layout).unwrap();
    store.save_named("ws-2", "Other", &layout).unwrap();

    assert_eq!(store.names("ws-1"), vec!["Access", "Core routers"]);
    assert_eq!(store.names("ws-2"), vec!["Other"]);
    assert_eq!(
        store.named("ws-1", "Core routers"),
        Some(layout.save()),
        "the name is kept trimmed"
    );
    assert!(store.named("ws-2", "Core routers").is_none());
    assert!(store.delete_named("ws-1", "Core routers").unwrap());
    assert!(!store.delete_named("ws-1", "Core routers").unwrap());
    assert_eq!(store.names("ws-1"), vec!["Access"]);
}

#[test]
fn a_layout_is_not_saved_without_a_name_or_a_tab() {
    let (_folder, store) = store();

    assert!(store.save_named("ws-1", "   ", &three_panes()).is_err());
    assert!(store
        .save_named("ws-1", &"x".repeat(81), &three_panes())
        .is_err());
    assert!(store.save_named("ws-1", "Empty", &Layout::new()).is_err());
    assert!(store.names("ws-1").is_empty());
}

#[test]
fn a_damaged_file_starts_afresh_and_is_kept_aside() {
    let folder = TempDir::new().unwrap();
    std::fs::write(folder.path().join("layouts.json"), "{ not json").unwrap();
    let store = LayoutStore::new(folder.path());

    assert!(store.offer("ws-1").is_none());
    assert!(folder.path().join("layouts.json.damaged").is_file());
}
