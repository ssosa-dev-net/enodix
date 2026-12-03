//! A Files tab in a session window (#167): the layout of a window that is
//! not the main one keeps it like any other tab (opens, closes, moves, does
//! not come back with a restore), refuses the views only the main window
//! shows, and tells the app what closing it would lose.

use enodix_core::layout::{
    Layout, LayoutError, SavedLayout, SavedNode, SavedPane, SavedProtocol, SavedTab, TabId, View,
    WindowId, Windows,
};
use enodix_core::session::SessionId;
use enodix_core::workspace::HostId;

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
fn a_session_window_restores_its_sessions_and_a_files_tab_but_no_other_view() {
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
    assert!(restored.layout.view_tab(&files("core/r1")).is_some());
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

    let (closed, changed) = windows.close_session_window_files();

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
