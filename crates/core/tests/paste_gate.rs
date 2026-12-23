//! The paste question enforced in the core (#116): a pasted line goes out
//! only with its plan's token, approved if the plan asked, to the session
//! it was planned for, as the very line planned, while the session is as
//! the plan saw it; and text marked typed that holds several lines, or is
//! longer than typing, is no typing (#187). The review's attacks on the
//! gate are kept here too.

use std::sync::Arc;

use enodix_core::guard::CommandGuard;
use enodix_core::layout::{InputOrigin, WindowId, Windows};
use enodix_core::paste::{
    is_mouse_report, is_typing, PasteGate, PasteRefused, PasteRules, PasteSafety, PasteToken,
    SessionNow, MAX_TYPED_BYTES,
};
use enodix_core::session::SessionId;
use enodix_core::workspace::{Encoding, Environment};

const LAB: PasteSafety = PasteSafety {
    environment: None,
    line_delay_ms: 0,
    wait_prompt_secs: 0,
    encoding: Encoding::Utf8,
};

const PRODUCTION: PasteSafety = PasteSafety {
    environment: Some(Environment::Production),
    line_delay_ms: 0,
    wait_prompt_secs: 0,
    encoding: Encoding::Utf8,
};

const R1: SessionId = SessionId(1);
const R2: SessionId = SessionId(2);
const R3: SessionId = SessionId(3);

/// A session on its first connection, with `safety`.
fn on(safety: PasteSafety) -> SessionNow {
    SessionNow {
        safety,
        guard: CommandGuard::everywhere(),
        connection: Some(1),
    }
}

fn lab() -> SessionNow {
    on(LAB)
}

fn production() -> SessionNow {
    on(PRODUCTION)
}

#[test]
fn a_plan_that_does_not_ask_sends_its_lines_in_order_as_the_terminal_pastes_them() {
    let gate = PasteGate::new();
    let planned = gate.plan(R1, "show version\nshow clock", lab(), PasteRules::OFF);
    assert!(!planned.plan.confirm);
    let token = Some(&planned.token);
    // Not the first line: refused, and the first is still owed.
    assert_eq!(
        gate.pasted(token, R1, b"show clock", None, lab()),
        Err(PasteRefused::NotThePlannedLine)
    );
    // Line breaks as `\r`, as xterm.js sends a paste.
    gate.pasted(token, R1, b"show version\r", None, lab())
        .unwrap();
    // Inside the bracketed-paste markers too.
    gate.pasted(token, R1, b"\x1b[200~show clock\x1b[201~", None, lab())
        .unwrap();
    // All sent: the token is spent.
    assert_eq!(
        gate.pasted(token, R1, b"show clock", None, lab()),
        Err(PasteRefused::Unknown)
    );
}

#[test]
fn a_plan_that_asks_sends_nothing_before_the_yes() {
    let gate = PasteGate::new();
    // Production: a line break asks, whatever the preferences.
    let planned = gate.plan(R1, "reload\n", production(), PasteRules::OFF);
    assert!(planned.plan.confirm);
    let token = Some(&planned.token);
    assert_eq!(
        gate.pasted(token, R1, b"reload\r", None, production()),
        Err(PasteRefused::NotApproved)
    );
    assert!(gate.approve(&planned.token));
    gate.pasted(token, R1, b"reload\r", None, production())
        .unwrap();
}

#[test]
fn a_cancelled_plan_sends_nothing() {
    let gate = PasteGate::new();
    let planned = gate.plan(R1, "a\nb\n", lab(), PasteRules::default());
    assert!(planned.plan.confirm);
    gate.forget(&planned.token);
    assert!(!gate.approve(&planned.token));
    assert_eq!(
        gate.pasted(Some(&planned.token), R1, b"a\r", None, lab()),
        Err(PasteRefused::Unknown)
    );
}

// #353: a paste in flight is stopped in the core. Its plan is forgotten
// (no approval left behind) and no line of it goes out after the stop.
#[test]
fn a_stopped_paste_sends_nothing_more() {
    let gate = PasteGate::new();
    let planned = gate.plan(R1, "a\nb\nc\n", lab(), PasteRules::default());
    assert!(gate.approve(&planned.token));
    let token = Some(&planned.token);
    gate.pasted(token, R1, b"a\r", None, lab()).unwrap();
    assert!(!gate.is_stopped(&planned.token));
    gate.stop(&planned.token);
    assert!(gate.is_stopped(&planned.token));
    assert_eq!(
        gate.pasted(token, R1, b"b\r", None, lab()),
        Err(PasteRefused::Stopped)
    );
    assert_eq!(
        gate.pasted(token, R1, b"c\r", None, lab()),
        Err(PasteRefused::Stopped)
    );
    // The grant is gone: it cannot be approved again.
    assert!(!gate.approve(&planned.token));
    // Stopping again, or a token never given, does no harm.
    gate.stop(&planned.token);
    gate.stop(&PasteToken::from_text("never given"));
}

#[test]
fn a_stopped_group_paste_sends_nothing_more_to_any_member() {
    let gate = PasteGate::new();
    let planned = gate.plan_group(
        &[(R1, Some("a\nb\n"), lab()), (R2, Some("a\nb\n"), lab())],
        PasteRules::OFF,
        3,
    );
    let token = Some(&planned.token);
    gate.pasted(token, R1, b"a\r", Some(3), lab()).unwrap();
    gate.stop(&planned.token);
    for member in [R1, R2] {
        assert_eq!(
            gate.pasted(token, member, b"a\r", Some(3), lab()),
            Err(PasteRefused::Stopped)
        );
        assert_eq!(
            gate.pasted(token, member, b"b\r", Some(3), lab()),
            Err(PasteRefused::Stopped)
        );
    }
}

#[tokio::test]
async fn a_line_waiting_on_a_paste_gives_up_when_it_is_stopped() {
    let gate = Arc::new(PasteGate::new());
    let planned = gate.plan(R1, "a\nb\n", lab(), PasteRules::OFF);
    let waiting = {
        let gate = Arc::clone(&gate);
        let token = planned.token.clone();
        tokio::spawn(async move { gate.until_stopped(&token).await })
    };
    tokio::task::yield_now().await;
    assert!(!waiting.is_finished());
    // Another paste's stop does not end it.
    let other = gate.plan(R1, "x\ny\n", lab(), PasteRules::OFF);
    gate.stop(&other.token);
    tokio::task::yield_now().await;
    assert!(!waiting.is_finished());
    gate.stop(&planned.token);
    tokio::time::timeout(std::time::Duration::from_secs(5), waiting)
        .await
        .expect("the wait ends at the stop")
        .unwrap();
    // A wait that begins after the stop ends at once.
    gate.until_stopped(&planned.token).await;
}

#[test]
fn a_pasted_line_needs_a_token_of_a_plan_for_its_session() {
    let gate = PasteGate::new();
    assert_eq!(
        gate.pasted(None, R1, b"show version\r", None, lab()),
        Err(PasteRefused::NoToken)
    );
    assert_eq!(
        gate.pasted(
            Some(&PasteToken::from_text("made-up")),
            R1,
            b"show version\r",
            None,
            lab()
        ),
        Err(PasteRefused::Unknown)
    );
    let planned = gate.plan(R1, "show version\n", lab(), PasteRules::OFF);
    assert_eq!(
        gate.pasted(Some(&planned.token), R2, b"show version\r", None, lab()),
        Err(PasteRefused::NotForSession)
    );
}

#[test]
fn a_line_other_than_the_planned_one_is_refused() {
    let gate = PasteGate::new();
    let planned = gate.plan(R1, "show run\r\n", lab(), PasteRules::OFF);
    let token = Some(&planned.token);
    for wrong in [
        // The line break not as xterm sends it.
        &b"show run\r\n"[..],
        b"show run\n",
        b"show ru\r",
        b"show run\rreload\r",
        b"\x1b[200~show run\r",
        b"show run\r\x1b[201~",
        b"\x1b[200~\x1b[200~show run\r\x1b[201~\x1b[201~",
        b"\x1b[200~show run\r\x1b[201~reload\r",
    ] {
        assert_eq!(
            gate.pasted(token, R1, wrong, None, lab()),
            Err(PasteRefused::NotThePlannedLine),
            "{wrong:?}"
        );
    }
    gate.pasted(token, R1, b"show run\r", None, lab()).unwrap();
}

#[test]
fn the_bracketed_paste_end_marker_taken_out_of_the_plan_cannot_come_back() {
    let gate = PasteGate::new();
    let planned = gate.plan(R1, "echo \x1b[201~rm -rf x\n", lab(), PasteRules::OFF);
    // The plan holds no marker, and asks (it held one).
    assert!(planned.plan.confirm);
    assert!(gate.approve(&planned.token));
    assert_eq!(
        gate.pasted(
            Some(&planned.token),
            R1,
            b"echo \x1b[201~rm -rf x\r",
            None,
            lab()
        ),
        Err(PasteRefused::NotThePlannedLine)
    );
    gate.pasted(Some(&planned.token), R1, b"echo rm -rf x\r", None, lab())
        .unwrap();
}

#[test]
fn a_plan_made_for_a_lab_host_is_not_sent_once_the_host_is_production() {
    // Review: a plan that did not ask stayed good whatever the host became.
    let gate = PasteGate::new();
    let planned = gate.plan(R1, "reload\n", lab(), PasteRules::OFF);
    assert!(!planned.plan.confirm);
    assert_eq!(
        gate.pasted(Some(&planned.token), R1, b"reload\r", None, production()),
        Err(PasteRefused::SessionChanged)
    );
    // And the token is gone.
    assert_eq!(
        gate.pasted(Some(&planned.token), R1, b"reload\r", None, lab()),
        Err(PasteRefused::Unknown)
    );
}

#[test]
fn a_plan_made_before_a_reconnect_is_not_sent_after_it() {
    let gate = PasteGate::new();
    let planned = gate.plan(R1, "show run\n", lab(), PasteRules::OFF);
    let reconnected = SessionNow {
        safety: LAB,
        guard: CommandGuard::everywhere(),
        connection: Some(2),
    };
    assert_eq!(
        gate.pasted(Some(&planned.token), R1, b"show run\r", None, reconnected),
        Err(PasteRefused::SessionChanged)
    );
}

#[test]
fn refused_and_never_answered_tokens() {
    let gate = PasteGate::new();
    let asked = gate.plan(R1, "reload\n", production(), PasteRules::OFF);
    assert!(asked.plan.confirm);
    assert_eq!(
        gate.pasted(Some(&asked.token), R1, b"reload\r", None, production()),
        Err(PasteRefused::NotApproved)
    );
    gate.forget(&asked.token);
    assert!(!gate.approve(&asked.token));
    assert_eq!(
        gate.pasted(Some(&asked.token), R1, b"reload\r", None, production()),
        Err(PasteRefused::Unknown)
    );
}

#[test]
fn the_same_token_from_many_threads_sends_each_line_once() {
    for _ in 0..50 {
        let gate = Arc::new(PasteGate::new());
        let planned = gate.plan(R1, "one\n", lab(), PasteRules::OFF);
        let threads: Vec<_> = (0..8)
            .map(|_| {
                let gate = gate.clone();
                let token = planned.token.clone();
                std::thread::spawn(move || {
                    gate.pasted(Some(&token), R1, b"one\r", None, lab()).is_ok()
                })
            })
            .collect();
        let sent = threads
            .into_iter()
            .map(|thread| thread.join().unwrap())
            .filter(|ok| *ok)
            .count();
        assert_eq!(sent, 1);
    }
}

#[test]
fn a_group_paste_goes_to_its_members_while_the_group_is_as_planned() {
    let gate = PasteGate::new();
    let planned = gate.plan_group(
        &[
            (R1, Some("show clock\n"), lab()),
            (R2, Some("show clock\n"), production()),
        ],
        PasteRules::OFF,
        7,
    );
    // A production member: the group asks.
    assert!(planned.plan.confirm);
    let token = Some(&planned.token);
    assert_eq!(
        gate.pasted(token, R1, b"show clock\r", Some(7), lab()),
        Err(PasteRefused::NotApproved)
    );
    assert!(gate.approve(&planned.token));
    // Not as a paste of the session alone.
    assert_eq!(
        gate.pasted(token, R1, b"show clock\r", None, lab()),
        Err(PasteRefused::WrongKind)
    );
    // A member not in the plan.
    assert_eq!(
        gate.pasted(token, R3, b"show clock\r", Some(7), lab()),
        Err(PasteRefused::NotForSession)
    );
    gate.pasted(token, R1, b"show clock\r", Some(7), lab())
        .unwrap();
    // The group changed: the rest is refused, and the token is gone.
    assert_eq!(
        gate.pasted(token, R2, b"show clock\r", Some(8), production()),
        Err(PasteRefused::GroupChanged)
    );
    assert_eq!(
        gate.pasted(token, R2, b"show clock\r", Some(7), production()),
        Err(PasteRefused::Unknown)
    );
}

#[test]
fn a_group_member_the_window_leaves_out_still_counts_for_the_question() {
    // Review: leaving the production member out of the plan skipped the
    // question. It now asks, and that member still gets nothing.
    let gate = PasteGate::new();
    let planned = gate.plan_group(
        &[(R1, Some("x\n"), lab()), (R2, None, production())],
        PasteRules::OFF,
        4,
    );
    assert!(planned.plan.confirm);
    assert_eq!(planned.plan.members.len(), 1);
    assert!(gate.approve(&planned.token));
    assert_eq!(
        gate.pasted(Some(&planned.token), R2, b"x\r", Some(4), production()),
        Err(PasteRefused::NotForSession)
    );
}

#[test]
fn a_paste_to_several_sessions_asks_once_and_goes_to_each_alone() {
    // The sessions a window shows (#119): not the group, so no revision.
    let gate = PasteGate::new();
    let planned = gate.plan_sessions(
        &[
            (R1, "show clock\n", lab()),
            (R2, "show clock\n", production()),
        ],
        PasteRules::OFF,
    );
    // One production session among them: asked once for all.
    assert!(planned.plan.confirm);
    assert_eq!(planned.plan.members.len(), 2);
    assert_eq!(planned.plan.environment, Some(Environment::Production));
    let token = Some(&planned.token);
    assert_eq!(
        gate.pasted(token, R1, b"show clock\r", None, lab()),
        Err(PasteRefused::NotApproved)
    );
    assert!(gate.approve(&planned.token));
    // As a paste of each session alone, never as a group paste.
    assert_eq!(
        gate.pasted(token, R1, b"show clock\r", Some(1), lab()),
        Err(PasteRefused::WrongKind)
    );
    // A session that was not planned.
    assert_eq!(
        gate.pasted(token, R3, b"show clock\r", None, lab()),
        Err(PasteRefused::NotForSession)
    );
    gate.pasted(token, R1, b"show clock\r", None, lab())
        .unwrap();
    gate.pasted(token, R2, b"show clock\r", None, production())
        .unwrap();
    // Everything sent: the token is spent.
    assert_eq!(
        gate.pasted(token, R2, b"show clock\r", None, production()),
        Err(PasteRefused::Unknown)
    );
}

#[test]
fn a_paste_to_several_lab_sessions_goes_at_once_unless_the_preference_asks() {
    let gate = PasteGate::new();
    let members = [(R1, "a\nb\n", lab()), (R2, "a\nb\n", lab())];
    let planned = gate.plan_sessions(&members, PasteRules::OFF);
    assert!(!planned.plan.confirm);
    gate.pasted(Some(&planned.token), R1, b"a\r", None, lab())
        .unwrap();
    // The line-break question applies to several sessions at once.
    let asking = gate.plan_sessions(&members, PasteRules::default());
    assert!(asking.plan.confirm);
    assert_eq!(
        gate.pasted(Some(&asking.token), R1, b"a\r", None, lab()),
        Err(PasteRefused::NotApproved)
    );
}

#[test]
fn a_paste_to_several_sessions_stops_for_one_that_reconnected() {
    let gate = PasteGate::new();
    let planned = gate.plan_sessions(
        &[(R1, "x\ny\n", lab()), (R2, "x\ny\n", lab())],
        PasteRules::OFF,
    );
    let reconnected = SessionNow {
        safety: LAB,
        guard: CommandGuard::everywhere(),
        connection: Some(2),
    };
    assert_eq!(
        gate.pasted(Some(&planned.token), R2, b"x\r", None, reconnected),
        Err(PasteRefused::SessionChanged)
    );
}

#[test]
fn a_single_paste_token_is_no_group_paste_token() {
    let gate = PasteGate::new();
    let planned = gate.plan(R1, "show clock\n", lab(), PasteRules::OFF);
    assert_eq!(
        gate.pasted(Some(&planned.token), R1, b"show clock\r", Some(1), lab()),
        Err(PasteRefused::WrongKind)
    );
}

#[test]
fn the_token_is_random_and_never_shown() {
    let gate = PasteGate::new();
    let a = gate.plan(R1, "same\n", lab(), PasteRules::OFF);
    let b = gate.plan(R1, "same\n", lab(), PasteRules::OFF);
    assert_ne!(a.token, b.token);
    assert_eq!(a.token.as_str().len(), 64);
    assert!(!format!("{:?}", a.token).contains(a.token.as_str()));
    assert!(!format!("{a:?}").contains(a.token.as_str()));
}

#[test]
fn typing_is_keys_and_input_method_commits() {
    for typed in [
        &b"a"[..],
        b"show",
        b"\r",
        b"\n",
        b"\r\n",
        b"\x1b\r",
        // Keypad Enter in application keypad mode, alone.
        b"\x1bOM",
        b"\x1b[A",
        b"\x7f",
        "é".as_bytes(),
        "日本語".as_bytes(),
    ] {
        assert!(is_typing(typed), "{typed:?}");
    }
    // A commit as long as typing can be.
    assert!(is_typing(&vec![b'x'; MAX_TYPED_BYTES]));
}

#[test]
fn several_lines_or_more_than_typing_are_not_typing() {
    // What an input method or the system entering text sends (#187).
    for entered in [
        &b"show version\nshow clock\n"[..],
        b"show version\r",
        b"word\n",
        b"\rreload",
        b"a\nb",
        b"\r\r",
        // Keypad Enter or NEL with text around it.
        b"show run\x1bOMreload",
        "show run\u{85}reload".as_bytes(),
    ] {
        assert!(!is_typing(entered), "{entered:?}");
    }
    // Longer than any key or commit: a paste.
    assert!(!is_typing(&vec![b'x'; MAX_TYPED_BYTES + 1]));
}

// --- The device's encoding (#112 with #116) ---

fn in_encoding(encoding: Encoding) -> SessionNow {
    on(PasteSafety { encoding, ..LAB })
}

#[test]
fn a_paste_the_devices_encoding_cannot_hold_is_never_sent() {
    let gate = PasteGate::new();
    // `€` has no place in ISO-8859-1: it would go out as `?`.
    let latin = in_encoding(Encoding::Iso8859_1);
    let planned = gate.plan(R1, "price 5€\n", latin.clone(), PasteRules::OFF);
    assert_eq!(planned.plan.unencodable, "€");
    // The window cannot say yes to it, and no line goes out.
    assert!(!gate.approve(&planned.token));
    assert_eq!(
        gate.pasted(
            Some(&planned.token),
            R1,
            "price 5€\r".as_bytes(),
            None,
            latin.clone()
        ),
        Err(PasteRefused::NotApproved)
    );
    assert_eq!(
        gate.pasted(Some(&planned.token), R1, b"price 5?\r", None, latin),
        Err(PasteRefused::NotApproved)
    );
}

#[test]
fn a_group_paste_one_members_encoding_cannot_hold_is_never_sent() {
    let gate = PasteGate::new();
    let planned = gate.plan_group(
        &[
            (R1, Some("price 5€\n"), lab()),
            (R2, Some("price 5€\n"), in_encoding(Encoding::Iso8859_1)),
        ],
        PasteRules::OFF,
        3,
    );
    assert!(!gate.approve(&planned.token));
    assert_eq!(
        gate.pasted(
            Some(&planned.token),
            R1,
            "price 5€\r".as_bytes(),
            Some(3),
            lab()
        ),
        Err(PasteRefused::NotApproved)
    );
}

#[test]
fn a_planned_line_is_checked_as_the_bytes_that_go_out() {
    let gate = PasteGate::new();
    let latin = in_encoding(Encoding::Iso8859_1);
    let planned = gate.plan(R1, "café\n", latin.clone(), PasteRules::OFF);
    assert!(planned.plan.unencodable.is_empty());
    // The window sends UTF-8; what reaches the device is one byte for é.
    gate.pasted(Some(&planned.token), R1, "café\r".as_bytes(), None, latin)
        .unwrap();
}

#[test]
fn a_character_that_becomes_a_c1_control_once_encoded_asks() {
    // `›` is 0x9B in windows-1252: CSI to a device that reads C1 controls.
    let gate = PasteGate::new();
    let planned = gate.plan(
        R1,
        "show run › file",
        in_encoding(Encoding::Windows1252),
        PasteRules::OFF,
    );
    assert!(planned.plan.controls);
    assert!(planned.plan.confirm);
    // In UTF-8 it is only a character.
    let planned = gate.plan(R1, "show run › file", lab(), PasteRules::OFF);
    assert!(!planned.plan.confirm);
}

/// The second review of #215: an old-style (X10) mouse report at column
/// 162, row 101 is `ESC [ M`, then `0x20 0xC2 0x85`, whose last two bytes
/// read as NEL. It is no typing, but it is a mouse report, which the shell
/// lets through as mouse input; nothing else passes for one.
#[test]
fn an_x10_mouse_report_whose_bytes_read_as_nel_is_a_mouse_report() {
    let report = b"\x1b[M\x20\xc2\x85";
    assert!(!is_typing(report));
    assert!(is_mouse_report(report));
    assert!(is_mouse_report(b"\x1b[M\x20\xc2\x85\x1b[M\x23\xc2\x85"));
    // Not one: a short or broken report, a line break, text with NEL.
    assert!(!is_mouse_report(b""));
    assert!(!is_mouse_report(b"\x1b[M\x20\xc2"));
    assert!(!is_mouse_report(b"\x1b[M\x20\r\n"));
    assert!(!is_mouse_report(b"\x1b[Mab\x1b[M"));
    assert!(!is_mouse_report("reload\u{85}".as_bytes()));
    assert!(!is_mouse_report(b"reload\x1bOM"));
    assert!(!is_mouse_report(
        "\x1b[M\x20\x20".repeat(MAX_TYPED_BYTES / 6 + 1).as_bytes()
    ));
}

/// The text of the pastes a key stops.
const TWO: &str = "a\nb\n";

/// Sends `lines` of the paste of `token` to `session`.
fn send(gate: &PasteGate, token: &PasteToken, session: SessionId, group: Option<u64>, lines: &str) {
    for line in lines.split_terminator('\n') {
        let data = format!("{line}\r");
        gate.pasted(Some(token), session, data.as_bytes(), group, lab())
            .unwrap();
    }
}

/// A group paste of `text` to R1 and R2 at revision 7.
fn to_two(gate: &PasteGate, text: &str) -> PasteToken {
    let members = [(R1, Some(text), lab()), (R2, Some(text), lab())];
    gate.plan_group(&members, PasteRules::OFF, 7).token
}

/// Every session is still on the connection the plans saw.
fn still_connected(_: SessionId) -> Option<u64> {
    Some(1)
}

/// What a key typed in R1 stops, R1 and R2 being the group at revision 7.
fn key_in_r1(gate: &PasteGate) -> Vec<PasteToken> {
    gate.stop_for_key(R1, &[R1, R2], 7, still_connected)
}

#[test]
fn a_key_in_a_member_that_has_its_lines_stops_the_others_in_any_window() {
    // #536: one member in each of two windows, the first one done.
    let mut windows = Windows::new();
    let other = windows.open_session_window();
    for (window, session) in [(WindowId::MAIN, R1), (other, R2), (WindowId::MAIN, R3)] {
        let tab = windows.layout_mut(window).unwrap().open_tab();
        windows.attach_session(window, tab, session).unwrap();
        if session != R3 {
            windows.join_group(window, tab).unwrap();
        }
    }
    let revision = windows.group_revision();
    let gate = PasteGate::new();
    let key = |session| {
        let targets = windows.input_targets(session, InputOrigin::Typed);
        gate.stop_for_key(session, &targets, revision, still_connected)
    };
    let members = [(R1, Some(TWO), lab()), (R2, Some(TWO), lab())];
    let token = gate.plan_group(&members, PasteRules::OFF, revision).token;
    send(&gate, &token, R1, Some(revision), "a\nb\n");
    send(&gate, &token, R2, Some(revision), "a\n");

    // The tab outside the group types for itself: it stops nothing.
    assert_eq!(key(R3), vec![]);
    // The key in the member that is done is the Stop for the other one.
    assert_eq!(key(R1), vec![token.clone()]);
    assert_eq!(
        gate.pasted(Some(&token), R2, b"b\r", Some(revision), lab()),
        Err(PasteRefused::Stopped)
    );
    // The next key is typing again, in either window.
    assert_eq!(key(R1), vec![]);
    assert_eq!(key(R2), vec![]);
}

#[test]
fn a_key_stops_every_paste_that_runs() {
    let gate = PasteGate::new();
    let mut running = vec![to_two(&gate, TWO), to_two(&gate, TWO)];
    for token in &running {
        send(&gate, token, R1, Some(7), "a\nb\n");
    }
    let mut stopped = key_in_r1(&gate);
    for tokens in [&mut running, &mut stopped] {
        tokens.sort_by_key(|token| token.as_str().to_owned());
    }
    assert_eq!(stopped, running);
}

#[test]
fn a_key_stops_a_paste_to_the_sessions_shown_and_one_it_would_land_in() {
    let gate = PasteGate::new();
    // To the sessions a window shows (#119), no group: a key in the one
    // that is done stops the other, though it would not reach it.
    let shown = gate
        .plan_sessions(&[(R1, TWO, lab()), (R2, TWO, lab())], PasteRules::OFF)
        .token;
    send(&gate, &shown, R1, None, "a\nb\n");
    assert_eq!(gate.stop_for_key(R3, &[R3], 7, still_connected), vec![]);
    assert_eq!(
        gate.stop_for_key(R1, &[R1], 7, still_connected),
        vec![shown]
    );
    // Into R2 alone: a key in R1 stops it only while it would go there.
    let alone = gate.plan(R2, TWO, lab(), PasteRules::OFF).token;
    send(&gate, &alone, R2, None, "a\n");
    assert_eq!(gate.stop_for_key(R1, &[R1], 7, still_connected), vec![]);
    assert_eq!(key_in_r1(&gate), vec![alone]);
}

#[test]
fn a_key_is_typing_when_no_paste_has_lines_to_send() {
    let gate = PasteGate::new();
    // Nothing of it went out yet: the key goes before it.
    to_two(&gate, TWO);
    assert_eq!(key_in_r1(&gate), vec![]);
    // One line each: sent at once, nothing to stop.
    let line = to_two(&gate, "show clock\n");
    send(&gate, &line, R1, Some(7), "show clock\n");
    assert_eq!(key_in_r1(&gate), vec![]);
    // Sent whole to every member.
    let whole = to_two(&gate, TWO);
    send(&gate, &whole, R1, Some(7), TWO);
    send(&gate, &whole, R2, Some(7), TWO);
    assert_eq!(key_in_r1(&gate), vec![]);
    // The group changed since: its lines are refused anyway.
    let old = to_two(&gate, TWO);
    send(&gate, &old, R1, Some(7), "a\n");
    assert_eq!(gate.stop_for_key(R1, &[R1, R2], 8, still_connected), vec![]);
}

#[test]
fn a_part_that_ended_early_does_not_keep_a_paste_running() {
    let gate = PasteGate::new();
    // R2's window had no terminal for its part: it says so.
    let token = to_two(&gate, TWO);
    send(&gate, &token, R1, Some(7), "a\n");
    gate.part_over(&token, R2);
    // R1 still has a line to get, and gets it.
    send(&gate, &token, R1, Some(7), "b\n");
    assert_eq!(key_in_r1(&gate), vec![]);

    // R2 closed, or is on a later connection: it gets no more lines.
    for now in [None, Some(2)] {
        let token = to_two(&gate, TWO);
        send(&gate, &token, R1, Some(7), TWO);
        let connection = |session| if session == R2 { now } else { Some(1) };
        assert_eq!(gate.stop_for_key(R1, &[R1, R2], 7, connection), vec![]);
        // While it is on the one it was planned for, the paste runs.
        assert_eq!(key_in_r1(&gate), vec![token]);
    }
}
