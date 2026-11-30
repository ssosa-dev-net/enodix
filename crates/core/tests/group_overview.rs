//! The multi-send group as a list (#117): who is in it, in every window,
//! with each member's state, and how many of them are production devices.

use enodix_core::layout::{Link, MemberState, TabId, WindowId, Windows};
use enodix_core::session::SessionId;

const MAIN: WindowId = WindowId::MAIN;

fn open(windows: &mut Windows, window: WindowId, count: usize) -> Vec<TabId> {
    let mut layout = windows.layout_mut(window).expect("the window exists");
    (0..count).map(|_| layout.open_tab()).collect()
}

/// A member of `window` showing `session`, joined.
fn join(windows: &mut Windows, window: WindowId, tab: TabId, session: u64) {
    windows
        .attach_session(window, tab, SessionId(session))
        .unwrap();
    windows.join_group(window, tab).unwrap();
}

/// What the app knows of each session: 1 and 2 are lab routers, 3 a
/// production one that is still connecting, 4 a production one that closed.
fn state(session: SessionId) -> MemberState {
    match session.0 {
        1 => MemberState::new("r1", false, Link::Connected),
        2 => MemberState::new("r2", false, Link::Connected),
        3 => MemberState::new("prod-1", true, Link::Connecting),
        _ => MemberState::new("prod-2", true, Link::Closed),
    }
}

#[test]
fn no_group_is_an_empty_overview() {
    let windows = Windows::new();

    let overview = windows.group_overview(state);

    assert_eq!(overview.sessions, 0);
    assert_eq!(overview.production, 0);
    assert!(overview.members.is_empty());
}

#[test]
fn the_overview_lists_every_member_in_every_window_in_join_order_with_its_state() {
    let mut windows = Windows::new();
    let other = windows.open_session_window();
    let main_tabs = open(&mut windows, MAIN, 2);
    let other_tab = open(&mut windows, other, 1)[0];
    join(&mut windows, MAIN, main_tabs[0], 1);
    join(&mut windows, other, other_tab, 3);
    join(&mut windows, MAIN, main_tabs[1], 2);

    let overview = windows.group_overview(state);

    let listed: Vec<_> = overview
        .members
        .iter()
        .map(|m| (m.window, m.tab, m.name.as_str(), m.production, m.link))
        .collect();
    assert_eq!(
        listed,
        vec![
            (MAIN, main_tabs[0], "r1", false, Link::Connected),
            (other, other_tab, "prod-1", true, Link::Connecting),
            (MAIN, main_tabs[1], "r2", false, Link::Connected),
        ]
    );
    assert_eq!(overview.sessions, 3);
    assert_eq!(overview.production, 1);
    assert_eq!(overview.revision, windows.group_revision());
}

#[test]
fn production_counts_every_production_member_whatever_its_state() {
    let mut windows = Windows::new();
    let tabs = open(&mut windows, MAIN, 3);
    join(&mut windows, MAIN, tabs[0], 3);
    join(&mut windows, MAIN, tabs[1], 4);
    join(&mut windows, MAIN, tabs[2], 1);

    let overview = windows.group_overview(state);

    assert_eq!((overview.sessions, overview.production), (3, 2));
}

#[test]
fn a_member_whose_session_is_not_known_yet_is_listed_as_connecting_by_its_tab() {
    let mut windows = Windows::new();
    let tab = open(&mut windows, MAIN, 1)[0];
    windows
        .layout_mut(MAIN)
        .unwrap()
        .rename_tab(tab, Some("edge-1"))
        .unwrap();
    // Joined before its session is known.
    windows.join_group(MAIN, tab).unwrap();

    let overview = windows.group_overview(state);

    assert_eq!(overview.sessions, 1);
    let member = &overview.members[0];
    assert_eq!(member.session, None);
    assert_eq!(member.name, "edge-1");
    assert_eq!(member.link, Link::Connecting);
    assert!(!member.production);
}

#[test]
fn a_member_that_left_or_a_group_that_ended_is_gone_from_the_overview() {
    let mut windows = Windows::new();
    let tabs = open(&mut windows, MAIN, 2);
    join(&mut windows, MAIN, tabs[0], 1);
    join(&mut windows, MAIN, tabs[1], 3);

    windows.leave_group(MAIN, tabs[1]).unwrap();
    let overview = windows.group_overview(state);
    assert_eq!((overview.sessions, overview.production), (1, 0));

    windows.end_group();
    let ended = windows.group_overview(state);
    assert_eq!(ended.members, vec![]);
    assert_eq!((ended.sessions, ended.production), (0, 0));
}

#[test]
fn the_overview_is_plain_data_for_the_interface() {
    let mut windows = Windows::new();
    let tab = open(&mut windows, MAIN, 1)[0];
    join(&mut windows, MAIN, tab, 3);

    let value = serde_json::to_value(windows.group_overview(state)).unwrap();

    assert_eq!(value["sessions"], 1);
    assert_eq!(value["production"], 1);
    assert_eq!(value["members"][0]["name"], "prod-1");
    assert_eq!(value["members"][0]["link"], "connecting");
    assert_eq!(value["members"][0]["production"], true);
    assert_eq!(value["members"][0]["session"], 3);
}

#[test]
fn a_tabs_own_name_is_listed_in_place_of_its_sessions() {
    let mut windows = Windows::new();
    let tab = open(&mut windows, MAIN, 1)[0];
    join(&mut windows, MAIN, tab, 1);
    windows
        .layout_mut(MAIN)
        .unwrap()
        .rename_tab(tab, Some("edge-1"))
        .unwrap();

    let overview = windows.group_overview(state);

    assert_eq!(overview.members[0].name, "edge-1");
}

#[test]
fn what_the_app_last_heard_of_a_session_is_its_link() {
    use enodix_core::session::{CloseReason, SessionState};

    assert_eq!(Link::from(None), Link::Connecting);
    assert_eq!(
        Link::from(Some(&SessionState::Connecting)),
        Link::Connecting
    );
    assert_eq!(Link::from(Some(&SessionState::Connected)), Link::Connected);
    assert_eq!(
        Link::from(Some(&SessionState::Closed(CloseReason::ClosedLocally))),
        Link::Closed
    );
}
