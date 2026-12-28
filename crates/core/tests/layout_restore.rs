//! Layouts kept for later (#104): what a window looks like is saved, offered
//! at the next start and opened again with closed tabs; named layouts.
//! Restoring never connects, and never reconnects a production host by
//! itself.

use enodix_core::layout::{
    Layout, LayoutError, LayoutStore, Node, OwnButton, Restored, SavedLayout, SavedNode, SavedPane,
    SavedProtocol, SavedTab, SavedWindow, SavedWindows, Split, TabId, View, WindowId, WindowPlace,
    Windows,
};
use enodix_core::paste::PasteSafety;
use enodix_core::session::SessionId;
use enodix_core::workspace::{Environment, HostId, HostMove, MadeFor, Workspace};
use tempfile::TempDir;

fn host_tab(path: &str) -> SavedTab {
    SavedTab::Host {
        host: HostId::new(path),
        protocol: SavedProtocol::Own,
        name: path.rsplit('/').next().unwrap().to_string(),
        label: None,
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

/// The press of `tab`'s own button, which names its host as production.
fn own(tab: TabId) -> Option<OwnButton> {
    Some(OwnButton {
        tab,
        production: true,
    })
}

/// Every host is known, none is production.
fn known(_: &HostId) -> Option<bool> {
    Some(false)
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
        (host.as_str() != "core/r2").then_some(false)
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

// Restoring never connects, and never connects a production host by itself.

/// The layout of `three_panes`, restored into a main window, with the
/// hosts named in `production` marked production when it comes back.
fn restored_window(
    production: &'static [&'static str],
) -> (Windows, Vec<enodix_core::layout::RestoredTab>) {
    let mut windows = Windows::new();
    let restored = windows
        .restore(WindowId::MAIN, &three_panes().save(), &|host: &HostId| {
            Some(production.contains(&host.as_str()))
        })
        .unwrap();
    (windows, restored.tabs)
}

fn tab_of(
    tabs: &[enodix_core::layout::RestoredTab],
    host: &str,
) -> enodix_core::layout::RestoredTab {
    tabs.iter()
        .find(|tab| tab.saved == host_tab(host))
        .unwrap()
        .clone()
}

#[test]
fn a_restored_tab_holds_no_session_until_it_is_released() {
    let (mut windows, tabs) = restored_window(&[]);

    for tab in &tabs {
        assert_eq!(
            windows.check_open(WindowId::MAIN, tab.tab),
            Err(LayoutError::NotReleased(tab.tab)),
            "nothing connects by itself"
        );
        // Nor does it leave its window when dragged out (#209).
        assert_eq!(
            windows.drop_of(WindowId::MAIN, tab.tab, None),
            Err(LayoutError::NotReleased(tab.tab))
        );
    }
    let every: Vec<_> = tabs.iter().map(|tab| tab.tab).collect();
    let released = windows
        .release_restored(WindowId::MAIN, &every, None, &|_| false)
        .unwrap();
    assert_eq!(released.released, every);
    for tab in &every {
        assert_eq!(windows.check_open(WindowId::MAIN, *tab), Ok(()));
    }
    // A tab the layout never made is not held back.
    let own = windows.layout_mut(WindowId::MAIN).unwrap().open_tab();
    assert_eq!(windows.check_open(WindowId::MAIN, own), Ok(()));
}

#[test]
fn a_production_host_is_never_released_without_being_named() {
    let (mut windows, tabs) = restored_window(&["core/r2"]);
    let production = tab_of(&tabs, "core/r2").tab;
    let every: Vec<_> = tabs.iter().map(|tab| tab.tab).collect();
    let is_production = |host: &HostId| host.as_str() == "core/r2";

    // Connect all, or the preference that connects at a start: the same
    // decision, and the production tab stays closed.
    let released = windows
        .release_restored(WindowId::MAIN, &every, None, &is_production)
        .unwrap();
    assert_eq!(released.released.len(), 2);
    assert!(!released.released.contains(&production));
    assert_eq!(released.left_production, 1);
    assert_eq!(
        windows.check_open(WindowId::MAIN, production),
        Err(LayoutError::NotReleased(production))
    );
    // Naming it among others is not naming it.
    let several = [production, every[0]];
    let released = windows
        .release_restored(WindowId::MAIN, &several, own(production), &is_production)
        .unwrap();
    assert!(released.released.is_empty());
    assert_eq!(released.left_production, 1);
    // Pressing another tab's button does not name it either.
    let released = windows
        .release_restored(WindowId::MAIN, &[production], own(every[0]), &is_production)
        .unwrap();
    assert!(released.released.is_empty());
    assert_eq!(
        windows.check_open(WindowId::MAIN, production),
        Err(LayoutError::NotReleased(production))
    );

    // Its own button, alone, releases it.
    let released = windows
        .release_restored(
            WindowId::MAIN,
            &[production],
            own(production),
            &is_production,
        )
        .unwrap();
    assert_eq!(released.released, vec![production]);
    assert_eq!(windows.check_open(WindowId::MAIN, production), Ok(()));
}

#[test]
fn when_every_host_is_production_connect_all_releases_nothing() {
    let (mut windows, tabs) = restored_window(&["core/r1", "core/r2", "edge/sw1"]);
    let every: Vec<_> = tabs.iter().map(|tab| tab.tab).collect();

    let released = windows
        .release_restored(WindowId::MAIN, &every, None, &|_| true)
        .unwrap();

    assert!(released.released.is_empty());
    assert_eq!(released.left_production, 3);
}

#[test]
fn a_host_marked_production_after_the_restore_is_not_released_by_connect_all() {
    // Restored while core/r2 was not production...
    let (mut windows, tabs) = restored_window(&[]);
    assert!(tabs.iter().all(|tab| !tab.production));
    let every: Vec<_> = tabs.iter().map(|tab| tab.tab).collect();

    // ...marked production before Connect all: the decision is made then.
    let released = windows
        .release_restored(WindowId::MAIN, &every, None, &|host| {
            host.as_str() == "core/r2"
        })
        .unwrap();

    assert_eq!(released.left_production, 1);
    assert!(!released.released.contains(&tab_of(&tabs, "core/r2").tab));
}

#[test]
fn a_restored_layout_restores_no_multi_send_group_and_its_tabs_join_only_with_a_session() {
    let mut windows = Windows::new();
    let old = windows.layout_mut(WindowId::MAIN).unwrap().open_tab();
    windows.join_group(WindowId::MAIN, old).unwrap();
    let saved = three_panes().save();
    let restored = windows
        .restore(WindowId::MAIN, &saved, &|host: &HostId| {
            Some(host.as_str() == "core/r2")
        })
        .unwrap();
    assert_eq!(windows.view(WindowId::MAIN).unwrap().group_size, 0);
    let production = tab_of(&restored.tabs, "core/r2").tab;
    let plain = tab_of(&restored.tabs, "core/r1").tab;

    // A closed tab has no session to join with.
    assert_eq!(
        windows.join_group_confirmed(WindowId::MAIN, plain, false, |_| PasteSafety::default()),
        Err(LayoutError::JoinBeforeSession(plain))
    );
    // Once the production tab is released by its own button and a session
    // opens in it, it still joins the group only after its question.
    windows
        .release_restored(WindowId::MAIN, &[production], own(production), &|_| true)
        .unwrap();
    windows
        .attach_session(WindowId::MAIN, production, SessionId(7))
        .unwrap();
    let marked = |_| PasteSafety {
        environment: Some(Environment::Production),
        line_delay_ms: 0,
        wait_prompt_secs: 0,
        ..PasteSafety::default()
    };
    assert_eq!(
        windows.join_group_confirmed(WindowId::MAIN, production, false, marked),
        Err(LayoutError::JoinNotConfirmed(vec![production]))
    );
    assert_eq!(windows.view(WindowId::MAIN).unwrap().group_size, 0);
}

// What the workspace says is production, as a connection sees it.

#[test]
fn a_host_is_production_by_its_own_settings_its_folders_or_a_jump_host() {
    let folder = TempDir::new().unwrap();
    let root = folder.path();
    std::fs::create_dir_all(root.join("prod")).unwrap();
    std::fs::write(
        root.join("prod/_folder.yaml"),
        "environment: production
",
    )
    .unwrap();
    std::fs::write(
        root.join("prod/inherits.yaml"),
        "address: 10.0.0.1
",
    )
    .unwrap();
    std::fs::write(
        root.join("own.yaml"),
        "address: 10.0.0.2
environment: production
",
    )
    .unwrap();
    std::fs::write(
        root.join("plain.yaml"),
        "address: 10.0.0.3
",
    )
    .unwrap();
    std::fs::write(
        root.join("lab.yaml"),
        "address: 10.0.0.4
environment: lab
",
    )
    .unwrap();
    std::fs::write(
        root.join("behind.yaml"),
        "address: 10.0.0.5
jump_host: own.yaml
",
    )
    .unwrap();
    std::fs::write(
        root.join("behind-two.yaml"),
        "address: 10.0.0.6
jump_host: behind.yaml
",
    )
    .unwrap();
    std::fs::write(
        root.join("behind-plain.yaml"),
        "address: 10.0.0.7
jump_host: plain.yaml
",
    )
    .unwrap();
    let workspace = Workspace::open(root).unwrap();

    let production: Vec<String> = workspace
        .production_hosts()
        .iter()
        .map(|id| id.as_str().to_string())
        .collect();

    assert_eq!(
        production,
        vec![
            "behind-two.yaml",
            "behind.yaml",
            "own.yaml",
            "prod/inherits.yaml"
        ],
        "its own setting, its folder's, a jump host, a jump host of a jump host"
    );
    for id in workspace.tree().host_ids() {
        assert_eq!(
            workspace.touches_production(&id),
            workspace.production_hosts().contains(&id),
            "{id}"
        );
    }
}

#[test]
fn a_tab_behind_a_production_jump_host_waits_for_its_own_button() {
    let folder = TempDir::new().unwrap();
    let root = folder.path();
    std::fs::write(
        root.join("bastion.yaml"),
        "address: 10.0.0.2
environment: production
",
    )
    .unwrap();
    std::fs::write(
        root.join("behind.yaml"),
        "address: 10.0.0.5
jump_host: bastion.yaml
",
    )
    .unwrap();
    std::fs::write(
        root.join("plain.yaml"),
        "address: 10.0.0.3
",
    )
    .unwrap();
    let workspace = Workspace::open(root).unwrap();
    let production = workspace.production_hosts();
    let mut layout = Layout::new();
    for host in ["behind.yaml", "plain.yaml"] {
        let tab = layout.open_tab();
        layout.describe_tab(tab, Some(host_tab(host))).unwrap();
    }
    let mut windows = Windows::new();
    let restored = windows
        .restore(WindowId::MAIN, &layout.save(), &|host: &HostId| {
            Some(production.contains(host))
        })
        .unwrap();
    assert!(restored.tabs[0].production, "behind the bastion");
    assert!(!restored.tabs[1].production);
    let every: Vec<_> = restored.tabs.iter().map(|tab| tab.tab).collect();

    let released = windows
        .release_restored(WindowId::MAIN, &every, None, &|host| {
            production.contains(host)
        })
        .unwrap();

    assert_eq!(released.released, vec![restored.tabs[1].tab]);
    assert_eq!(released.left_production, 1);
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

// A snippet editor whose text was discarded would otherwise show it again in
// the restored tab that got its id (#538).
#[test]
fn a_restored_layout_gives_no_tab_the_id_of_one_it_replaces() {
    let mut windows = Windows::new();
    let before: Vec<_> = (0..5)
        .map(|_| windows.layout_mut(WindowId::MAIN).unwrap().open_tab())
        .collect();

    let first = windows
        .restore(WindowId::MAIN, &three_panes().save(), &known)
        .unwrap();
    let second = windows
        .restore(WindowId::MAIN, &three_panes().save(), &known)
        .unwrap();

    let ids = |restored: &Restored| -> Vec<_> { restored.tabs.iter().map(|t| t.tab).collect() };
    assert!(ids(&first).iter().all(|tab| !before.contains(tab)));
    assert!(ids(&second)
        .iter()
        .all(|tab| !before.contains(tab) && !ids(&first).contains(tab)));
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

/// On a slow disk the last change of the workspace left is written after the
/// next one opened (#494).
#[test]
fn what_is_kept_of_one_workspace_leaves_the_offer_of_another() {
    let folder = TempDir::new().unwrap();
    let before = LayoutStore::new(folder.path());
    before.remember("ws-1", &three_panes()).unwrap();
    before.remember("ws-2", &three_panes()).unwrap();
    let mut small = Layout::new();
    let tab = small.open_tab();
    small.describe_tab(tab, Some(host_tab("lab/x"))).unwrap();

    let next = LayoutStore::new(folder.path());
    next.remember("ws-2", &small).unwrap();
    next.remember("ws-1", &small).unwrap();
    assert_eq!(next.offer("ws-2").unwrap().tabs, 3);
    assert_eq!(next.offer("ws-1").unwrap().tabs, 3);

    // Opened again in the same run: what it had when it was left.
    next.offer_anew("ws-1");
    assert_eq!(next.offer("ws-1").unwrap().tabs, 1);
    assert_eq!(next.offer("ws-2").unwrap().tabs, 3);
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
        Some(layout.save().into()),
        "the name is kept trimmed"
    );
    assert!(store.named("ws-2", "Core routers").is_none());
    assert!(store.delete_named("ws-1", "Core routers").unwrap());
    assert!(!store.delete_named("ws-1", "Core routers").unwrap());
    assert_eq!(store.names("ws-1"), vec!["Access"]);
}

/// The file can be on a slow disk, so a layout is read ahead of the moment it
/// replaces the tabs (#494).
#[test]
fn a_named_layout_read_ahead_is_taken_once_and_without_the_file() {
    let (folder, store) = store();
    store
        .save_named("ws", "Core", &three_panes())
        .expect("it is saved");
    assert_eq!(store.take_named("ws", "Core"), None, "it was not read");
    assert!(store.read_named("ws", " Core "));
    std::fs::remove_file(folder.path().join("layouts.json")).unwrap();
    assert_eq!(store.take_named("other", "Core"), None);
    assert_eq!(store.take_named("ws", "Edge"), None);
    assert_eq!(
        store.take_named("ws", "Core"),
        Some(SavedWindows::from(&three_panes()))
    );
    assert_eq!(store.take_named("ws", "Core"), None, "it was taken");

    assert!(!store.read_named("ws", "Core"), "it is gone");
    assert_eq!(store.take_named("ws", "Core"), None);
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

/// The names of the files in the folder that start with `prefix`.
fn files_starting(folder: &std::path::Path, prefix: &str) -> Vec<String> {
    let mut found: Vec<String> = std::fs::read_dir(folder)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .filter(|name| name.starts_with(prefix))
        .collect();
    found.sort();
    found
}

#[test]
fn a_damaged_file_starts_afresh_and_every_copy_is_kept_aside() {
    let folder = TempDir::new().unwrap();
    let store = LayoutStore::new(folder.path());
    std::fs::write(folder.path().join("layouts.json"), "{ not json").unwrap();
    assert!(store.offer("ws-1").is_none());
    assert_eq!(
        files_starting(folder.path(), "layouts.json.damaged").len(),
        1
    );

    // A second damaged file does not replace the first copy.
    std::fs::write(folder.path().join("layouts.json"), "[1, 2").unwrap();
    store.save_named("ws-1", "After", &three_panes()).unwrap();
    std::fs::write(folder.path().join("layouts.json"), "nonsense").unwrap();
    assert!(store.named("ws-1", "After").is_none());

    let copies = files_starting(folder.path(), "layouts.json.damaged");
    assert_eq!(copies.len(), 3, "{copies:?}");
    let texts: Vec<String> = copies
        .iter()
        .map(|name| std::fs::read_to_string(folder.path().join(name)).unwrap())
        .collect();
    assert!(texts.contains(&"{ not json".to_string()));
    assert!(texts.contains(&"[1, 2".to_string()));
}

/// A file that is there but cannot be read (here a link to itself) is not
/// taken for no layouts.
#[cfg(unix)]
#[test]
fn a_file_that_cannot_be_read_now_is_not_replaced() {
    let folder = TempDir::new().unwrap();
    let store = LayoutStore::new(folder.path());
    store.save_named("ws-1", "Kept", &three_panes()).unwrap();
    store.remember("ws-1", &three_panes()).unwrap();
    let file = folder.path().join("layouts.json");
    let away = folder.path().join("away");
    std::fs::rename(&file, &away).unwrap();
    std::os::unix::fs::symlink(&file, &file).unwrap();

    let store = LayoutStore::new(folder.path());
    assert!(store.offer("ws-1").is_none());
    assert!(store.names("ws-1").is_empty());
    assert!(store.save_named("ws-1", "New", &three_panes()).is_err());
    assert!(store.remember("ws-1", &three_panes()).is_err());
    assert!(store.delete_named("ws-1", "Kept").is_err());
    assert!(files_starting(folder.path(), "layouts.json.").is_empty());

    // Readable again: everything is there, the offer too.
    std::fs::rename(&away, &file).unwrap();
    assert_eq!(store.names("ws-1"), vec!["Kept"]);
    assert!(store.offer("ws-1").is_some());
}

#[test]
fn an_entry_this_version_cannot_read_costs_no_other_layout() {
    let folder = TempDir::new().unwrap();
    let good = serde_json::to_value(three_panes().save()).unwrap();
    // A newer version's file: a tab of a kind this one does not know in the
    // last layout, a whole layout of a kind of node it does not know, a
    // named layout it can read, and a setting of its own.
    let mut with_unknown_tab = good.clone();
    with_unknown_tab["root"]["children"][0]["tabs"]
        .as_array_mut()
        .unwrap()
        .push(serde_json::json!({ "kind": "files", "host": "core/r1" }));
    let file = serde_json::json!({
        "version": 7,
        "future_setting": { "a": 1 },
        "last": {
            "ws-1": with_unknown_tab,
            "ws-2": { "root": { "kind": "tabbed" }, "active_pane": 0 },
        },
        "named": { "ws-1": { "Core routers": good, "Newer": { "nonsense": true } } },
    });
    std::fs::write(folder.path().join("layouts.json"), file.to_string()).unwrap();
    let store = LayoutStore::new(folder.path());

    // What can be read is there; the unknown tab is left out of it.
    assert_eq!(store.names("ws-1"), vec!["Core routers"]);
    assert_eq!(store.offer("ws-1").unwrap().tabs, 3);
    assert!(store.offer("ws-2").is_none());
    assert!(files_starting(folder.path(), "layouts.json.damaged").is_empty());

    // Writing keeps what this version did not read, and does not lower the
    // version.
    store.save_named("ws-1", "Mine", &three_panes()).unwrap();
    let written: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(folder.path().join("layouts.json")).unwrap())
            .unwrap();
    assert_eq!(written["version"], 7);
    assert_eq!(written["future_setting"], serde_json::json!({ "a": 1 }));
    assert_eq!(
        written["last"]["ws-2"]["root"]["kind"], "tabbed",
        "another workspace's layout is as it was"
    );
    assert_eq!(
        written["named"]["ws-1"]["Newer"],
        serde_json::json!({ "nonsense": true })
    );
    assert_eq!(store.names("ws-1"), vec!["Core routers", "Mine"]);
}

#[test]
fn the_file_says_which_version_wrote_it_and_no_temporary_file_is_left() {
    let folder = TempDir::new().unwrap();
    let store = LayoutStore::new(folder.path());

    store.save_named("ws-1", "One", &three_panes()).unwrap();

    let written: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(folder.path().join("layouts.json")).unwrap())
            .unwrap();
    assert_eq!(written["version"], 1);
    assert!(files_starting(folder.path(), "layouts.json.").is_empty());
}

#[test]
fn two_copies_writing_at_once_never_share_a_temporary_file() {
    let folder = TempDir::new().unwrap();
    std::thread::scope(|scope| {
        for copy in 0..4 {
            let path = folder.path().to_path_buf();
            scope.spawn(move || {
                // Each a store of its own, as two running copies are.
                let store = LayoutStore::new(path);
                for round in 0..10 {
                    let _ = store.save_named("ws-1", &format!("{copy}-{round}"), &three_panes());
                }
            });
        }
    });

    // Whatever survived is a file that reads, and nothing was left over.
    let store = LayoutStore::new(folder.path());
    assert!(!store.names("ws-1").is_empty());
    assert!(files_starting(folder.path(), "layouts.json.").is_empty());
}

#[test]
fn a_tabs_own_name_is_kept_in_a_saved_layout_and_comes_back_with_the_tab() {
    let mut layout = Layout::new();
    let a = layout.open_tab();
    layout.describe_tab(a, Some(host_tab("core/r1"))).unwrap();
    layout.rename_tab(a, Some("edge-1")).unwrap();
    let b = layout.open_tab();
    layout.describe_tab(b, Some(host_tab("core/r2"))).unwrap();

    let saved = layout.save();
    // As plain data, and read back.
    let text = serde_json::to_string(&saved).unwrap();
    let read: SavedLayout = serde_json::from_str(&text).unwrap();
    let restored = Layout::restore(&read, true, &known);

    assert_eq!(
        restored.layout.label_of(restored.tabs[0].tab),
        Some("edge-1")
    );
    assert_eq!(restored.layout.label_of(restored.tabs[1].tab), None);
    // The name is the tab's own: the host's label is as it was.
    assert!(matches!(
        &restored.tabs[0].saved,
        SavedTab::Host { name, label: Some(label), .. } if name == "r1" && label == "edge-1"
    ));
    // Saved again, it is the same.
    assert_eq!(restored.layout.save(), saved);
}

#[test]
fn a_name_read_from_a_saved_layout_follows_the_rule_of_a_rename() {
    let mut layout = Layout::new();
    let a = layout.open_tab();
    layout.describe_tab(a, Some(host_tab("core/r1"))).unwrap();
    let b = layout.open_tab();
    layout.describe_tab(b, Some(host_tab("core/r2"))).unwrap();
    let c = layout.open_tab();
    layout.describe_tab(c, Some(host_tab("core/r3"))).unwrap();
    let mut text = serde_json::to_value(layout.save()).unwrap();

    // A hand-edited file: control characters, a very long name, only junk.
    let tabs = text["root"]["tabs"].as_array_mut().unwrap();
    tabs[0]["label"] = " a\u{7}b\u{1b}[31mc\nd\u{202e}e ".into();
    tabs[1]["label"] = "y".repeat(500).into();
    tabs[2]["label"] = "\u{7}\n".into();
    let read: SavedLayout = serde_json::from_value(text).unwrap();
    let restored = Layout::restore(&read, true, &known);

    assert_eq!(
        restored.layout.label_of(restored.tabs[0].tab),
        Some("ab[31mcde")
    );
    assert_eq!(
        restored.layout.label_of(restored.tabs[1].tab),
        Some("y".repeat(80).as_str())
    );
    assert_eq!(restored.layout.label_of(restored.tabs[2].tab), None);
    // What the tab is told of its description is the same name.
    assert!(matches!(
        &restored.tabs[0].saved,
        SavedTab::Host { label: Some(label), .. } if label == "ab[31mcde"
    ));
    assert!(matches!(
        &restored.tabs[2].saved,
        SavedTab::Host { label: None, .. }
    ));
}

/// Two workspaces, each with a host `core/r1` of its own.
fn two_workspaces() -> (TempDir, MadeFor, MadeFor) {
    let temp = TempDir::new().unwrap();
    let made_for = |name: &str| {
        let root = temp.path().join(name);
        std::fs::create_dir_all(&root).unwrap();
        MadeFor::new(&Workspace::open(&root).unwrap())
    };
    let (old, new) = (made_for("old"), made_for("new"));
    (temp, old, new)
}

fn hosts_kept(layout: &Layout) -> Vec<String> {
    fn walk(node: &SavedNode, names: &mut Vec<String>) {
        match node {
            SavedNode::Pane(pane) => names.extend(pane.tabs.iter().map(|tab| match tab {
                SavedTab::Host { name, .. } => name.clone(),
                SavedTab::View { view, subject, .. } => {
                    format!("{view} {}", subject.as_deref().unwrap_or("-"))
                }
                other => format!("{other:?}"),
            })),
            SavedNode::Split { children, .. } => {
                children.iter().for_each(|child| walk(child, names));
            }
        }
    }
    let mut names = Vec::new();
    walk(&layout.save().root, &mut names);
    names
}

#[test]
fn what_is_kept_for_a_workspace_names_no_host_of_another_one() {
    let (_temp, old, new) = two_workspaces();
    let mut layout = Layout::new();
    let mut open = |name: &str, made_for: &MadeFor| {
        let tab = layout.open_tab();
        let mut saved = host_tab("core/r1");
        if let SavedTab::Host { name: shown, .. } = &mut saved {
            *shown = name.into();
        }
        layout.describe_tab(tab, Some(saved)).unwrap();
        layout.tab_made_for(tab, made_for).unwrap();
        tab
    };
    // A session of the old workspace, left open over the switch, and one of
    // the new.
    let left = open("old r1", &old);
    open("new r1", &new);
    let shell = layout.open_tab();
    let local = SavedTab::Local {
        shell: None,
        label: None,
    };
    layout.describe_tab(shell, Some(local)).unwrap();
    layout.tab_made_for(shell, &old).unwrap();
    for (view, subject) in [("host", Some("core/r1")), ("highlights", None)] {
        let view = View::new(view, subject.map(str::to_owned));
        let tab = layout.open_view(view).unwrap();
        layout.tab_made_for(tab, &old).unwrap();
    }

    // Kept for the new one: its own host, and what names nothing of the old.
    let kept = hosts_kept(&layout.kept_for(&new));
    assert_eq!(kept.len(), 3, "{kept:?}");
    assert_eq!(kept[0], "new r1");
    assert!(kept[1].starts_with("Local"), "{kept:?}");
    assert_eq!(kept[2], "highlights -");
    // The window itself still shows them all, the old session included.
    assert_eq!(hosts_kept(&layout).len(), 5);
    assert!(layout.activate(left).is_ok());
    // And the old workspace keeps its own.
    let kept = hosts_kept(&layout.kept_for(&old));
    assert_eq!(kept[0], "old r1");
    assert!(!kept.contains(&"new r1".to_owned()), "{kept:?}");
}

#[test]
fn a_layout_restored_for_a_workspace_is_not_kept_for_the_next_one() {
    let (_temp, old, new) = two_workspaces();
    let Restored {
        layout: mut restored,
        tabs,
        ..
    } = Layout::restore(&three_panes().save(), true, &known);
    restored.made_for(&old);

    assert_eq!(hosts_kept(&restored.kept_for(&old)).len(), 3);
    assert_eq!(hosts_kept(&restored.kept_for(&new)), Vec::<String>::new());
    // One closed since does not matter.
    restored.close_tab(tabs[0].tab).unwrap();
    assert_eq!(hosts_kept(&restored.kept_for(&old)).len(), 2);
}

// Session windows (#233).

const PLACE: WindowPlace = WindowPlace {
    x: -1800,
    y: 240,
    width: 900.0,
    height: 600.0,
    maximized: false,
};

/// Opens a described tab for `host` of `workspace` in `window`.
fn open_host(windows: &mut Windows, window: WindowId, host: &str, workspace: &MadeFor) {
    let mut layout = windows.layout_mut(window).unwrap();
    let tab = layout.open_tab();
    layout.describe_tab(tab, Some(host_tab(host))).unwrap();
    layout.tab_made_for(tab, workspace).unwrap();
}

/// The main window with one host, a session window with two side by side,
/// at `PLACE`, and one with a quick connection only.
fn with_session_windows(workspace: &MadeFor) -> Windows {
    let mut windows = Windows::new();
    open_host(&mut windows, WindowId::MAIN, "core/r1", workspace);
    let second = windows.open_session_window();
    open_host(&mut windows, second, "core/r2", workspace);
    let mut layout = windows.layout_mut(second).unwrap();
    let left = layout.active_pane();
    layout.split(left, Split::Right).unwrap();
    drop(layout);
    open_host(&mut windows, second, "edge/sw1", workspace);
    let mut layout = windows.layout_mut(second).unwrap();
    layout.set_divider(left, Split::Right, Some(0.3)).unwrap();
    drop(layout);
    assert_eq!(windows.set_place(second, PLACE), Ok(true));
    assert_eq!(windows.set_place(second, PLACE), Ok(false));
    let quick = windows.open_session_window();
    windows.layout_mut(quick).unwrap().open_tab();
    windows
}

#[test]
fn the_session_windows_are_offered_with_their_tabs_sizes_and_places() {
    let (_temp, workspace, _) = two_workspaces();
    let folder = TempDir::new().unwrap();
    let kept = with_session_windows(&workspace).kept_for(&workspace);
    LayoutStore::new(folder.path())
        .remember("ws-1", kept.clone())
        .unwrap();

    let next = LayoutStore::new(folder.path());
    let offered = next.offer("ws-1").unwrap();
    assert_eq!((offered.tabs, offered.panes, offered.windows), (3, 3, 1));
    assert_eq!(offered.names, vec!["r1", "r2", "sw1"]);
    let taken = next.take_offer("ws-1").unwrap();
    assert_eq!(taken, kept, "read back as it was kept");
    assert_eq!(taken.windows[0].place, Some(PLACE));
    let restored = Layout::restore(&taken.windows[0].layout, false, &known);
    let sizes = shares(&restored.layout);
    assert!((sizes[0] - 0.3).abs() < 1e-9 && (sizes[1] - 0.7).abs() < 1e-9);
}

#[test]
fn tabs_in_a_session_window_alone_are_worth_keeping() {
    let (_temp, workspace, _) = two_workspaces();
    let folder = TempDir::new().unwrap();
    let mut windows = Windows::new();
    let second = windows.open_session_window();
    open_host(&mut windows, second, "core/r2", &workspace);

    let store = LayoutStore::new(folder.path());
    store
        .remember("ws-1", windows.kept_for(&workspace))
        .unwrap();
    store
        .save_named("ws-1", "Second screen", windows.kept_for(&workspace))
        .unwrap();

    let next = LayoutStore::new(folder.path());
    let offered = next.offer("ws-1").unwrap();
    assert_eq!((offered.tabs, offered.panes, offered.windows), (1, 1, 1));
    let named = next.named("ws-1", "Second screen").unwrap();
    assert_eq!(named.windows.len(), 1, "a named layout keeps them too");
}

#[test]
fn a_restored_session_window_has_closed_tabs_held_back_by_the_same_rule() {
    let (_temp, workspace, _) = two_workspaces();
    let kept = with_session_windows(&workspace).kept_for(&workspace);
    let production = |host: &HostId| host.as_str() == "core/r2";
    let mut windows = Windows::new();

    let (window, dropped) =
        windows.open_restored_window(&kept.windows[0], &workspace, &|host: &HostId| {
            Some(production(host))
        });

    let window = window.unwrap();
    assert_eq!(dropped, 0);
    assert_eq!(windows.place(window), Some(PLACE));
    let tabs = windows.layout(window).unwrap().closed_tabs(&production);
    let hosts: Vec<_> = tabs.iter().map(|tab| tab.saved.clone()).collect();
    assert_eq!(hosts, vec![host_tab("core/r2"), host_tab("edge/sw1")]);
    assert!(tabs[0].production && !tabs[1].production);
    let every: Vec<_> = tabs.iter().map(|tab| tab.tab).collect();
    for &tab in &every {
        assert_eq!(
            windows.check_open(window, tab),
            Err(LayoutError::NotReleased(tab))
        );
    }

    // Connect all, or the preference that connects at once.
    let released = windows
        .release_restored(window, &every, None, &production)
        .unwrap();
    assert_eq!(released.released, vec![every[1]]);
    assert_eq!(released.left_production, 1);
    let left = windows.layout(window).unwrap().closed_tabs(&production);
    assert_eq!(left, vec![tabs[0].clone()]);
    // Its own button.
    windows
        .release_restored(window, &every[..1], own(every[0]), &production)
        .unwrap();
    assert_eq!(windows.check_open(window, every[0]), Ok(()));
    // Kept again, it is the same window.
    assert_eq!(windows.kept_for(&workspace).windows, kept.windows);
}

#[test]
fn a_session_window_whose_hosts_are_all_gone_is_not_opened() {
    let (_temp, workspace, _) = two_workspaces();
    let kept = with_session_windows(&workspace).kept_for(&workspace);
    let mut windows = Windows::new();

    let opened = windows.open_restored_window(&kept.windows[0], &workspace, &|_| None);

    assert_eq!(opened, (None, 2));
    assert_eq!(windows.windows(), vec![WindowId::MAIN]);
}

#[test]
fn opening_a_layout_again_replaces_only_the_session_windows_nobody_connected() {
    let (_temp, workspace, _) = two_workspaces();
    let kept = with_session_windows(&workspace).kept_for(&workspace);
    let mut windows = Windows::new();
    let open = |windows: &mut Windows| {
        let (window, _) = windows.open_restored_window(&kept.windows[0], &workspace, &known);
        window.unwrap()
    };
    let untouched = open(&mut windows);
    let connected = open(&mut windows);
    let tab = windows.layout(connected).unwrap().active_tab().unwrap();
    windows
        .release_restored(connected, &[tab], own(tab), &|_| false)
        .unwrap();
    let own = windows.open_session_window();
    open_host(&mut windows, own, "core/r1", &workspace);

    assert_eq!(windows.close_unconnected_windows(), vec![untouched]);
    assert_eq!(windows.windows(), vec![WindowId::MAIN, connected, own]);
}

#[test]
fn session_windows_are_kept_only_for_the_workspace_of_their_tabs() {
    let (_temp, old, new) = two_workspaces();
    let mut windows = with_session_windows(&old);
    let mixed = windows.open_session_window();
    open_host(&mut windows, mixed, "core/r1", &old);
    open_host(&mut windows, mixed, "lab/x", &new);

    let kept = windows.kept_for(&new);

    assert_eq!(kept.main.tab_count(), 0);
    assert_eq!(kept.windows.len(), 1);
    assert_eq!(kept.names(), vec!["x"]);
    assert_eq!(windows.kept_for(&old).names(), ["r1", "r2", "sw1", "r1"]);
}

#[test]
fn leaving_a_workspace_closes_its_closed_tabs_in_the_session_windows() {
    let (_temp, workspace, _) = two_workspaces();
    let kept = with_session_windows(&workspace).kept_for(&workspace);
    let mut windows = Windows::new();
    let open = |windows: &mut Windows| {
        let (window, _) = windows.open_restored_window(&kept.windows[0], &workspace, &known);
        window.unwrap()
    };
    let only_closed = open(&mut windows);
    let mixed = open(&mut windows);
    let tab = windows.layout(mixed).unwrap().active_tab().unwrap();
    windows
        .release_restored(mixed, &[tab], own(tab), &|_| false)
        .unwrap();
    windows.attach_session(mixed, tab, SessionId(4)).unwrap();

    let left = windows.session_windows_leave_workspace();

    assert_eq!(left, (vec![only_closed], vec![mixed]));
    assert_eq!(windows.session_tabs(mixed), vec![(tab, SessionId(4))]);
}

#[test]
fn a_tab_moved_to_a_session_window_is_kept_there() {
    let (_temp, workspace, _) = two_workspaces();
    let mut windows = Windows::new();
    open_host(&mut windows, WindowId::MAIN, "core/r1", &workspace);
    let tab = windows.layout(WindowId::MAIN).unwrap().active_tab();
    let window = windows.open_session_window();

    let moved = windows
        .move_session(WindowId::MAIN, tab.unwrap(), window)
        .unwrap();

    let kept = windows.kept_for(&workspace);
    assert_eq!(kept.main.tab_count(), 0);
    assert_eq!(kept.windows[0].layout.names(), vec!["r1"]);
    // And docked back, in the main window again.
    windows.move_session(window, moved, WindowId::MAIN).unwrap();
    let kept = windows.kept_for(&workspace);
    assert_eq!(kept.main.names(), vec!["r1"]);
    assert!(kept.windows.is_empty());
}

#[test]
fn a_restored_tab_moved_to_another_window_is_still_held_back() {
    let (mut windows, tabs) = restored_window(&[]);
    let window = windows.open_session_window();

    let moved = windows
        .move_session(WindowId::MAIN, tabs[0].tab, window)
        .unwrap();

    assert_eq!(
        windows.check_open(window, moved),
        Err(LayoutError::NotReleased(moved))
    );
}

#[test]
fn a_closed_tab_follows_its_host_when_that_is_renamed() {
    let (_temp, workspace, other) = two_workspaces();
    let kept = with_session_windows(&workspace).kept_for(&workspace);
    let mut windows = Windows::new();
    let (window, _) = windows.open_restored_window(&kept.windows[0], &workspace, &known);
    let window = window.unwrap();
    let moves = [HostMove {
        from: HostId::new("core/r2"),
        to: HostId::new("core/new"),
    }];
    // Production under its new id, as the workspace now has it.
    let production = |host: &HostId| host.as_str() == "core/new";
    let is_production = |windows: &Windows| {
        let tabs = windows.layout(window).unwrap().closed_tabs(&production);
        tabs[0].production
    };

    windows.follow_hosts(&other, &moves);
    assert!(!is_production(&windows), "another workspace's host");
    windows.follow_hosts(&workspace, &moves);
    assert!(is_production(&windows));
    let tabs = windows.layout(window).unwrap().closed_tabs(&production);
    assert_eq!(tabs[0].saved, host_tab("core/new"), "its name too");
}

#[test]
fn a_window_of_closed_tabs_goes_by_the_name_of_the_tab_it_shows() {
    let (_temp, workspace, _) = two_workspaces();
    let kept = with_session_windows(&workspace).kept_for(&workspace);
    let mut windows = Windows::new();
    let (window, _) = windows.open_restored_window(&kept.windows[0], &workspace, &known);
    let window = window.unwrap();
    assert_eq!(windows.closed_tab_name(window).as_deref(), Some("sw1"));
    let tab = windows.layout(window).unwrap().active_tab().unwrap();
    windows
        .layout_mut(window)
        .unwrap()
        .rename_tab(tab, Some("uplink"))
        .unwrap();
    assert_eq!(windows.closed_tab_name(window).as_deref(), Some("uplink"));
    windows
        .release_restored(window, &[tab], own(tab), &|_| false)
        .unwrap();
    assert_eq!(windows.closed_tab_name(window), None, "it is connecting");
}

#[test]
fn a_session_window_the_file_has_wrong_costs_nothing_else() {
    let folder = TempDir::new().unwrap();
    let good = serde_json::to_value(three_panes().save()).unwrap();
    let mut layout = good.clone();
    let mut wrong_place = good.clone();
    wrong_place["place"] = serde_json::json!({ "x": "left" });
    let mut placed = good.clone();
    placed["place"] = serde_json::to_value(PLACE).unwrap();
    let empty = serde_json::to_value(Layout::new().save()).unwrap();
    let unknown = serde_json::json!({ "root": { "kind": "tabbed" }, "active_pane": 0 });
    layout["windows"] = serde_json::json!([unknown, wrong_place, 7, empty, placed]);
    let mut no_list = good.clone();
    no_list["windows"] = serde_json::json!("none");
    let file = serde_json::json!({
        "version": 1,
        "last": { "ws-1": layout, "ws-2": no_list, "before": good },
    });
    std::fs::write(folder.path().join("layouts.json"), file.to_string()).unwrap();
    let store = LayoutStore::new(folder.path());

    let read = store.take_offer("ws-1").unwrap();
    assert_eq!(read.main, three_panes().save());
    let places: Vec<_> = read.windows.iter().map(|window| window.place).collect();
    assert_eq!(places, vec![None, Some(PLACE)]);
    assert!(store.take_offer("ws-2").unwrap().windows.is_empty());
    // What a version without session windows wrote.
    assert_eq!(
        store.take_offer("before"),
        Some(three_panes().save().into())
    );
}

#[test]
fn a_layout_without_session_windows_is_written_as_before() {
    let written =
        |windows: enodix_core::layout::SavedWindows| serde_json::to_value(windows).unwrap();
    let main = three_panes().save();
    assert_eq!(
        written(main.clone().into()),
        serde_json::to_value(&main).unwrap()
    );
    // With them, an older version still reads the main window's.
    let mut both: enodix_core::layout::SavedWindows = main.clone().into();
    both.windows.push(SavedWindow {
        layout: main.clone(),
        place: None,
    });
    let read: SavedLayout = serde_json::from_value(written(both)).unwrap();
    assert_eq!(read, main);
}

/// A workspace of `core/r2` (production) and `edge/sw1`, and a window of
/// closed tabs for both restored in it.
fn restored_session_window() -> (TempDir, Workspace, Windows, WindowId) {
    let temp = TempDir::new().unwrap();
    let root = temp.path().join("workspace");
    for folder in ["core", "edge"] {
        std::fs::create_dir_all(root.join(folder)).unwrap();
    }
    std::fs::write(
        root.join("core/r2.yaml"),
        "address: 10.0.0.2\nenvironment: production\n",
    )
    .unwrap();
    std::fs::write(root.join("edge/sw1.yaml"), "address: 10.0.0.3\n").unwrap();
    let workspace = Workspace::open(&root).unwrap();
    let made_for = MadeFor::new(&workspace);
    let mut from = Windows::new();
    let window = from.open_session_window();
    open_host(&mut from, window, "core/r2.yaml", &made_for);
    open_host(&mut from, window, "edge/sw1.yaml", &made_for);
    let kept = from.kept_for(&made_for);
    let mut windows = Windows::new();
    let (window, _) = windows.open_restored_window(&kept.windows[0], &made_for, &known);
    (temp, workspace, windows, window.unwrap())
}

#[test]
fn a_session_windows_page_is_given_its_closed_tabs_and_releases_none_by_itself() {
    let (_temp, workspace, mut windows, window) = restored_session_window();

    let closed = windows.take_closed(window, Some(&workspace)).unwrap();

    assert_eq!(closed.workspace, MadeFor::new(&workspace));
    let production: Vec<_> = closed.tabs.iter().map(|tab| tab.production).collect();
    assert_eq!(production, vec![true, false]);
    assert!(closed.released.is_empty());
    assert_eq!(closed.together, None);
    // A page that loads again is given them again.
    assert_eq!(
        windows.take_closed(window, Some(&workspace)),
        Some(closed.clone())
    );
    assert_eq!(windows.take_closed(WindowId::MAIN, Some(&workspace)), None);
    for tab in &closed.tabs {
        assert!(windows.check_open(window, tab.tab).is_err());
    }
}

#[test]
fn a_session_window_that_connects_at_once_leaves_its_production_hosts_closed() {
    let (_temp, workspace, mut windows, window) = restored_session_window();
    windows.connect_at_once(window, 1234);

    let closed = windows.take_closed(window, Some(&workspace)).unwrap();

    assert_eq!(closed.together, Some(1234));
    assert_eq!(closed.released, vec![closed.tabs[1].tab]);
    assert!(windows.check_open(window, closed.tabs[0].tab).is_err());
    assert!(windows.check_open(window, closed.tabs[1].tab).is_ok());
    // Once: a page that loads again connects nothing more.
    let again = windows.take_closed(window, Some(&workspace)).unwrap();
    assert_eq!((again.tabs.len(), again.together), (1, None));
}

#[test]
fn a_session_window_connects_nothing_at_once_in_another_workspace() {
    let (_temp, _workspace, mut windows, window) = restored_session_window();
    let other = TempDir::new().unwrap();
    let other = Workspace::open(other.path()).unwrap();
    windows.connect_at_once(window, 1234);

    let closed = windows.take_closed(window, Some(&other)).unwrap();

    assert_eq!(closed.tabs.len(), 2);
    assert!(closed.released.is_empty());
    assert!(windows.check_open(window, closed.tabs[1].tab).is_err());
}

#[test]
fn a_button_that_did_not_name_its_host_as_production_does_not_connect_it() {
    let (_temp, workspace, _) = two_workspaces();
    let kept = with_session_windows(&workspace).kept_for(&workspace);
    let mut windows = Windows::new();
    let (window, _) = windows.open_restored_window(&kept.windows[0], &workspace, &known);
    let window = window.unwrap();
    let tab = windows.layout(window).unwrap().active_tab().unwrap();
    let plain = Some(OwnButton {
        tab,
        production: false,
    });

    // Marked production since the window's page read the workspace.
    let released = windows
        .release_restored(window, &[tab], plain, &|_| true)
        .unwrap();
    assert!(released.released.is_empty());
    assert_eq!(released.left_production, 1);
    assert_eq!(
        windows.check_open(window, tab),
        Err(LayoutError::NotReleased(tab))
    );

    // One that is not production connects from that button.
    let released = windows
        .release_restored(window, &[tab], plain, &|_| false)
        .unwrap();
    assert_eq!(released.released, vec![tab]);
}

#[test]
fn the_closed_tabs_of_a_window_that_died_go_to_the_main_window_still_closed() {
    let (_temp, workspace, _) = two_workspaces();
    let kept = with_session_windows(&workspace).kept_for(&workspace);
    let mut windows = Windows::new();
    let (window, _) = windows.open_restored_window(&kept.windows[0], &workspace, &known);
    let window = window.unwrap();
    let tabs = windows
        .layout(window)
        .unwrap()
        .closed_tabs(&|_| false)
        .into_iter()
        .map(|tab| tab.tab)
        .collect::<Vec<_>>();
    windows
        .release_restored(window, &tabs[1..], own(tabs[1]), &|_| false)
        .unwrap();
    windows
        .attach_session(window, tabs[1], SessionId(4))
        .unwrap();

    let handed = windows.hand_to_main(window).unwrap();

    assert_eq!(windows.windows(), vec![WindowId::MAIN]);
    assert_eq!(handed.len(), 1);
    assert_eq!(handed[0].session, SessionId(4));
    let main = windows.layout(WindowId::MAIN).unwrap();
    assert_eq!(main.active_tab(), Some(handed[0].tab));
    let closed = main.closed_tabs(&|_| false);
    assert_eq!(closed.len(), 1);
    assert_eq!(closed[0].saved, host_tab("core/r2"));
    assert_eq!(
        windows.check_open(WindowId::MAIN, closed[0].tab),
        Err(LayoutError::NotReleased(closed[0].tab))
    );
    // Its page is given them, none released; and they are kept.
    let given = windows.take_closed(WindowId::MAIN, None).unwrap();
    assert_eq!(given.tabs, closed);
    assert!(given.released.is_empty());
    assert_eq!(windows.kept_for(&workspace).names(), ["r2", "sw1"]);
}

#[test]
fn a_layout_none_of_whose_tabs_can_be_read_is_not_offered() {
    let folder = tempfile::tempdir().unwrap();
    std::fs::write(
        folder.path().join("layouts.json"),
        r#"{"version":1,"named":{},"last":{"ws":{"active_pane":0,
            "root":{"kind":"pane","tabs":[],"active":null},"windows":[{"root":7}]}}}"#,
    )
    .unwrap();

    assert_eq!(LayoutStore::new(folder.path()).offer("ws"), None);
}

#[test]
fn a_view_that_is_never_kept_does_not_come_back_from_an_edited_file() {
    let saved: SavedLayout = serde_json::from_value(serde_json::json!({
        "active_pane": 0,
        "root": { "kind": "pane", "active": 0, "tabs": [
            { "kind": "view", "view": "files", "subject": "core/r1.yaml" },
            { "kind": "view", "view": "preferences", "subject": null },
        ] },
    }))
    .unwrap();

    for main in [true, false] {
        let restored = Layout::restore(&saved, main, &known);
        let views = restored.layout.save().tab_count();
        assert_eq!(views, usize::from(main), "main window: {main}");
    }
}

#[test]
fn closed_tabs_that_come_to_the_main_window_do_not_take_the_place_of_the_tab_it_shows() {
    let (_temp, workspace, _) = two_workspaces();
    let kept = with_session_windows(&workspace).kept_for(&workspace);
    let mut windows = Windows::new();
    open_host(&mut windows, WindowId::MAIN, "core/r1", &workspace);
    let shown = windows.layout(WindowId::MAIN).unwrap().active_tab();
    let (window, _) = windows.open_restored_window(&kept.windows[0], &workspace, &known);

    windows.hand_to_main(window.unwrap()).unwrap();

    let main = windows.layout(WindowId::MAIN).unwrap();
    assert_eq!(main.closed_tabs(&|_| false).len(), 2);
    assert_eq!(main.active_tab(), shown);
}
