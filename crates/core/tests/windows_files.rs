//! A Files tab in a session window (#167): the layout of a window that is
//! not the main one keeps it like any other tab (opens, closes, moves, does
//! not come back with a restore), refuses the views only the main window
//! shows, and tells the app what closing it would lose.

use enodix_core::layout::{
    Layout, LayoutError, SavedLayout, SavedNode, SavedPane, SavedProtocol, SavedTab, TabId, View,
    WindowId, Windows,
};
use enodix_core::session::SessionId;
use enodix_core::workspace::{HostId, HostMove};

const MAIN: WindowId = WindowId::MAIN;

fn files(host: &str) -> View {
    View::new("files", Some(host.to_string()))
}

fn open_files(windows: &mut Windows, window: WindowId, host: &str) -> TabId {
    windows
        .layout_mut(window)
        .expect("the window exists")
        .open_view(files(host))
        .expect("Files opens there")
}

fn session_tab(windows: &mut Windows, window: WindowId, session: u64) -> TabId {
    let tab = windows.layout_mut(window).unwrap().open_tab();
    windows
        .attach_session(window, tab, SessionId(session))
        .unwrap();
    tab
}

fn tabs_of(windows: &Windows, window: WindowId) -> Vec<TabId> {
    let layout = windows.layout(window).expect("the window exists");
    layout
        .panes()
        .into_iter()
        .flat_map(|pane| layout.pane(pane).unwrap().tabs.clone())
        .collect()
}

// Opening and closing.

#[test]
fn a_session_window_opens_a_files_tab_beside_its_sessions() {
    let mut windows = Windows::new();
    let window = windows.open_session_window();
    let terminal = session_tab(&mut windows, window, 1);

    let tab = open_files(&mut windows, window, "core/r1");

    let layout = windows.layout(window).unwrap();
    assert_eq!(layout.active_tab(), Some(tab));
    assert!(layout.is_view(tab));
    assert_eq!(layout.view_tab(&files("core/r1")), Some(tab));
    assert_eq!(tabs_of(&windows, window), vec![terminal, tab]);
}

#[test]
fn opening_the_same_hosts_files_again_shows_its_tab() {
    let mut windows = Windows::new();
    let window = windows.open_session_window();
    let first = open_files(&mut windows, window, "core/r1");
    let other = open_files(&mut windows, window, "core/r2");
    assert_eq!(windows.layout(window).unwrap().active_tab(), Some(other));

    let again = open_files(&mut windows, window, "core/r1");

    assert_eq!(again, first);
    assert_eq!(windows.layout(window).unwrap().active_tab(), Some(first));
    assert_eq!(tabs_of(&windows, window).len(), 2);
}

#[test]
fn a_session_window_still_refuses_the_other_views() {
    let mut windows = Windows::new();
    let window = windows.open_session_window();
    let before = windows.layout(window).unwrap().revision();

    let refused = windows
        .layout_mut(window)
        .unwrap()
        .open_view(View::new("preferences", None));

    assert_eq!(refused, Err(LayoutError::NoViewTabs));
    assert_eq!(windows.layout(window).unwrap().revision(), before);
}

#[test]
fn the_files_tab_closes_like_any_tab_and_the_window_stays_while_it_has_one() {
    let mut windows = Windows::new();
    let window = windows.open_session_window();
    let terminal = session_tab(&mut windows, window, 1);
    let tab = open_files(&mut windows, window, "core/r1");

    windows.layout_mut(window).unwrap().close_tab(tab).unwrap();

    let layout = windows.layout(window).unwrap();
    assert_eq!(layout.view_tab(&files("core/r1")), None);
    assert_eq!(layout.active_tab(), Some(terminal));
    assert_eq!(windows.windows(), vec![MAIN, window]);
}

#[test]
fn a_files_tab_never_joins_the_multi_send_group() {
    let mut windows = Windows::new();
    let window = windows.open_session_window();
    let tab = open_files(&mut windows, window, "core/r1");

    assert_eq!(
        windows.join_group(window, tab),
        Err(LayoutError::NotASession(tab))
    );
    assert!(windows.group().is_empty());
}

#[test]
fn a_session_moving_out_of_a_window_with_a_files_tab_leaves_the_window_open() {
    let mut windows = Windows::new();
    let window = windows.open_session_window();
    let terminal = session_tab(&mut windows, window, 1);
    let tab = open_files(&mut windows, window, "core/r1");

    windows.move_session(window, terminal, MAIN).unwrap();

    assert_eq!(windows.windows(), vec![MAIN, window]);
    assert_eq!(tabs_of(&windows, window), vec![tab]);
}

// Moving.

#[test]
fn a_files_tab_moves_between_windows_and_the_emptied_window_closes() {
    let mut windows = Windows::new();
    let window = windows.open_session_window();
    let tab = open_files(&mut windows, window, "core/r1");

    let moved = windows.move_view(window, tab, MAIN).unwrap();

    let main = windows.layout(MAIN).unwrap();
    assert_eq!(main.view_tab(&files("core/r1")), Some(moved));
    assert_eq!(main.active_tab(), Some(moved));
    assert_eq!(windows.windows(), vec![MAIN], "its last tab left");
}

#[test]
fn a_files_tab_moves_from_the_main_window_into_a_session_window() {
    let mut windows = Windows::new();
    let window = windows.open_session_window();
    let tab = open_files(&mut windows, MAIN, "core/r1");

    let moved = windows.move_view(MAIN, tab, window).unwrap();

    assert_eq!(tabs_of(&windows, MAIN), Vec::<TabId>::new());
    assert_eq!(
        windows.layout(window).unwrap().view_tab(&files("core/r1")),
        Some(moved)
    );
}

#[test]
fn a_view_only_the_main_window_shows_is_refused_with_the_reason() {
    let mut windows = Windows::new();
    let window = windows.open_session_window();
    let tab = windows
        .layout_mut(MAIN)
        .unwrap()
        .open_view(View::new("preferences", None))
        .unwrap();
    let before = windows.layout(MAIN).unwrap().revision();

    let refused = windows.move_view(MAIN, tab, window);

    assert_eq!(
        refused,
        Err(LayoutError::ViewStaysInMain(tab, "preferences".into()))
    );
    assert!(refused
        .unwrap_err()
        .to_string()
        .contains("only the main window shows"));
    assert_eq!(windows.layout(MAIN).unwrap().revision(), before);
    assert!(windows.layout(window).unwrap().active_tab().is_none());
}

#[test]
fn a_move_that_cannot_be_made_changes_nothing() {
    let mut windows = Windows::new();
    let window = windows.open_session_window();
    let terminal = session_tab(&mut windows, MAIN, 1);
    let tab = open_files(&mut windows, MAIN, "core/r1");
    open_files(&mut windows, window, "core/r1");

    assert_eq!(
        windows.move_view(MAIN, terminal, window),
        Err(LayoutError::NotAView(terminal)),
        "a session tab goes by move_session"
    );
    assert_eq!(
        windows.move_view(MAIN, tab, window),
        Err(LayoutError::ViewAlreadyOpen),
        "that window shows its files already"
    );
    assert_eq!(
        windows.move_view(MAIN, tab, MAIN),
        Err(LayoutError::SameWindow)
    );
    assert_eq!(
        windows.move_view(MAIN, tab, WindowId(99)),
        Err(LayoutError::NoSuchWindow(WindowId(99)))
    );
    assert_eq!(
        windows.move_view(MAIN, TabId(99), window),
        Err(LayoutError::NoSuchTab(TabId(99)))
    );
    assert_eq!(tabs_of(&windows, MAIN), vec![terminal, tab]);
}

// Restoring.

fn saved_pane(tabs: Vec<SavedTab>) -> SavedLayout {
    SavedLayout {
        root: SavedNode::Pane(SavedPane {
            active: Some(0),
            tabs,
        }),
        active_pane: 0,
    }
}

fn host_tab(path: &str) -> SavedTab {
    SavedTab::Host {
        host: HostId::new(path),
        protocol: SavedProtocol::Own,
        name: path.to_string(),
        label: None,
    }
}

#[test]
fn files_tabs_are_not_kept_with_a_saved_layout_in_either_window() {
    let mut windows = Windows::new();
    let window = windows.open_session_window();
    let terminal = session_tab(&mut windows, window, 1);
    windows
        .layout_mut(window)
        .unwrap()
        .describe_tab(terminal, Some(host_tab("core/r1")))
        .unwrap();
    open_files(&mut windows, window, "core/r1");

    let saved = windows.layout(window).unwrap().save();

    assert_eq!(
        saved.tab_count(),
        1,
        "the session only: Files never connects by itself"
    );
}

#[test]
fn a_session_window_restores_its_sessions_and_no_view_whatever_the_file_says() {
    let saved = saved_pane(vec![
        host_tab("core/r1"),
        SavedTab::View {
            view: "files".into(),
            subject: Some("core/r1".into()),
        },
        SavedTab::View {
            view: "preferences".into(),
            subject: None,
        },
    ]);

    let restored = Layout::restore(&saved, false, &|_: &HostId| Some(false));

    assert!(!restored.layout.shows_views());
    assert_eq!(restored.tabs.len(), 1, "the session waits to be connected");
    assert_eq!(restored.layout.save().tab_count(), 1);
    // A Files tab connects as it opens, a production host's too: none is ever
    // kept, so one in the file was put there by hand.
    assert!(restored.layout.view_tab(&files("core/r1")).is_none());
    assert!(restored
        .layout
        .view_tab(&View::new("preferences", None))
        .is_none());
}

// What closing would lose.

#[test]
fn what_a_files_tab_would_lose_adds_up_over_the_session_windows() {
    let mut windows = Windows::new();
    let one = windows.open_session_window();
    let two = windows.open_session_window();
    let a = open_files(&mut windows, one, "core/r1");
    let b = open_files(&mut windows, two, "core/r1");
    let main = open_files(&mut windows, MAIN, "core/r2");

    windows.report_files(one, a, 2, false).unwrap();
    windows.report_files(two, b, 1, true).unwrap();
    windows.report_files(MAIN, main, 5, true).unwrap();

    let one_alone = windows.files_activity(one);
    assert_eq!((one_alone.transfers, one_alone.edits), (2, 0));
    let session_windows = windows.files_activity_in_session_windows();
    assert_eq!(
        (session_windows.transfers, session_windows.edits),
        (3, 1),
        "the main window counts its own"
    );
    assert!(!session_windows.is_idle());
}

#[test]
fn a_tab_that_says_it_loses_nothing_or_closes_is_forgotten() {
    let mut windows = Windows::new();
    let window = windows.open_session_window();
    let tab = open_files(&mut windows, window, "core/r1");
    let other = open_files(&mut windows, window, "core/r2");
    windows.report_files(window, tab, 1, true).unwrap();
    windows.report_files(window, other, 3, false).unwrap();

    windows.report_files(window, tab, 0, false).unwrap();
    assert_eq!(windows.files_activity(window).transfers, 3);
    windows
        .layout_mut(window)
        .unwrap()
        .close_tab(other)
        .unwrap();

    assert!(windows.files_activity(window).is_idle());
}

#[test]
fn closing_a_window_or_moving_its_tab_forgets_what_it_would_lose() {
    let mut windows = Windows::new();
    let one = windows.open_session_window();
    let two = windows.open_session_window();
    let a = open_files(&mut windows, one, "core/r1");
    let b = open_files(&mut windows, two, "core/r2");
    windows.report_files(one, a, 1, false).unwrap();
    windows.report_files(two, b, 1, true).unwrap();

    windows.close_window(one).unwrap();
    assert_eq!(windows.files_activity_in_session_windows().transfers, 1);
    windows.move_view(two, b, MAIN).unwrap();

    assert!(windows.files_activity_in_session_windows().is_idle());
}

#[test]
fn only_a_files_tab_reports_what_it_would_lose() {
    let mut windows = Windows::new();
    let window = windows.open_session_window();
    let terminal = session_tab(&mut windows, window, 1);
    let preferences = windows
        .layout_mut(MAIN)
        .unwrap()
        .open_view(View::new("preferences", None))
        .unwrap();

    assert_eq!(
        windows.report_files(window, terminal, 1, false),
        Err(LayoutError::NotFiles(terminal))
    );
    assert_eq!(
        windows.report_files(MAIN, preferences, 1, false),
        Err(LayoutError::NotFiles(preferences))
    );
    assert_eq!(
        windows.report_files(window, TabId(99), 1, false),
        Err(LayoutError::NoSuchTab(TabId(99)))
    );
    assert!(windows.files_activity_in_session_windows().is_idle());
}

// Leaving the workspace.

#[test]
fn switching_workspace_closes_the_files_tabs_of_the_session_windows() {
    let mut windows = Windows::new();
    let only_files = windows.open_session_window();
    let mixed = windows.open_session_window();
    open_files(&mut windows, only_files, "core/r1");
    let terminal = session_tab(&mut windows, mixed, 1);
    open_files(&mut windows, mixed, "core/r1");
    let main = open_files(&mut windows, MAIN, "core/r1");

    let (closed, changed) = windows.session_windows_leave_workspace();

    assert_eq!(closed, vec![only_files], "nothing else was in it");
    assert_eq!(changed, vec![mixed]);
    assert_eq!(tabs_of(&windows, mixed), vec![terminal]);
    assert_eq!(windows.windows(), vec![MAIN, mixed]);
    assert_eq!(
        tabs_of(&windows, MAIN),
        vec![main],
        "the main page closes its own"
    );
}

// Hosts renamed or moved.

fn moved(from: &str, to: &str) -> HostMove {
    HostMove {
        from: HostId::new(from),
        to: HostId::new(to),
    }
}

#[test]
fn the_files_tabs_of_every_session_window_follow_a_moved_host_in_their_place() {
    let mut windows = Windows::new();
    let (first, second, other) = (
        windows.open_session_window(),
        windows.open_session_window(),
        windows.open_session_window(),
    );
    let r1 = open_files(&mut windows, first, "core/r1");
    let r2 = open_files(&mut windows, first, "core/r2");
    let terminal = session_tab(&mut windows, first, 1);
    let again = open_files(&mut windows, second, "core/r1");
    let elsewhere = open_files(&mut windows, other, "edge/r1");
    let main = open_files(&mut windows, MAIN, "core/r1");
    windows.report_files(first, r1, 2, true).unwrap();
    let before = windows.layout(first).unwrap().revision();

    // The folder was renamed.
    let (closed, changed) = windows.move_session_window_files(&[
        moved("core/r1", "spine/r1"),
        moved("core/r2", "spine/r2"),
        moved("core/r3", "spine/r3"),
    ]);

    assert_eq!((closed, changed), (vec![], vec![first, second]));
    let layout = windows.layout(first).unwrap();
    assert!(layout.revision() > before);
    assert_eq!(layout.view_tab(&files("spine/r1")), Some(r1));
    assert_eq!(layout.view_tab(&files("spine/r2")), Some(r2));
    assert_eq!(layout.active_tab(), Some(terminal));
    assert_eq!(tabs_of(&windows, first), vec![r1, r2, terminal]);
    // What closing the tab would lose is still known.
    let at_stake = windows.files_activity_in_session_windows();
    assert_eq!((at_stake.transfers, at_stake.edits), (2, 1));
    let layout = windows.layout(second).unwrap();
    assert_eq!(layout.view_tab(&files("spine/r1")), Some(again));
    let layout = windows.layout(other).unwrap();
    assert_eq!(layout.view_tab(&files("edge/r1")), Some(elsewhere));
    // The main page moves its own.
    let layout = windows.layout(MAIN).unwrap();
    assert_eq!(layout.view_tab(&files("core/r1")), Some(main));
}

#[test]
fn a_files_tab_whose_host_takes_the_id_of_one_that_is_gone_replaces_its_tab() {
    // In a session window, as the core moves it, and in the main one, as
    // its page asks for it.
    let mut windows = Windows::new();
    let window = windows.open_session_window();
    open_files(&mut windows, window, "gone");
    let r1 = open_files(&mut windows, window, "r1");
    let (closed, changed) = windows.move_session_window_files(&[moved("r1", "gone")]);
    assert_eq!((closed, changed), (vec![], vec![window]));
    assert_eq!(tabs_of(&windows, window), vec![r1]);
    let layout = windows.layout(window).unwrap();
    assert_eq!(layout.view_tab(&files("gone")), Some(r1));

    let mut layout = Layout::new();
    let gone = layout.open_view(files("gone")).unwrap();
    let r1 = layout.open_view(files("r1")).unwrap();
    assert!(layout.move_files(&[moved("r1", "gone")]));
    assert_eq!(layout.view_tab(&files("gone")), Some(r1));
    assert_eq!(layout.tab_kind(gone), None);
}

#[test]
fn the_tab_of_a_host_that_is_gone_closes_where_the_one_taking_its_id_has_none() {
    let mut windows = Windows::new();
    let (only, mixed, moving) = (
        windows.open_session_window(),
        windows.open_session_window(),
        windows.open_session_window(),
    );
    open_files(&mut windows, only, "gone");
    let terminal = session_tab(&mut windows, mixed, 1);
    let stale = open_files(&mut windows, mixed, "gone");
    let kept = open_files(&mut windows, mixed, "r2");
    windows.report_files(mixed, stale, 1, true).unwrap();
    let r1 = open_files(&mut windows, moving, "r1");

    let (closed, changed) = windows.move_session_window_files(&[moved("r1", "gone")]);

    assert_eq!(closed, vec![only], "nothing else was in it");
    assert_eq!(changed, vec![mixed, moving]);
    assert_eq!(windows.windows(), vec![MAIN, mixed, moving]);
    assert_eq!(tabs_of(&windows, mixed), vec![terminal, kept]);
    assert!(windows.files_activity_in_session_windows().is_idle());
    let layout = windows.layout(moving).unwrap();
    assert_eq!(layout.view_tab(&files("gone")), Some(r1));

    // In the main window, as its page asks for it.
    let mut layout = Layout::new();
    let gone = layout.open_view(files("gone")).unwrap();
    assert!(layout.move_files(&[moved("r1", "gone")]));
    assert_eq!(layout.tab_kind(gone), None);
    // A host that is there keeps its tab.
    let r2 = layout.open_view(files("r2")).unwrap();
    assert!(!layout.move_files(&[moved("r1", "gone")]));
    assert!(!layout.move_files(&[moved("r2", "r2")]));
    assert_eq!(layout.view_tab(&files("r2")), Some(r2));
}
