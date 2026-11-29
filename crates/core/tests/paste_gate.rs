//! The paste question enforced in the core (#116): a pasted line goes out
//! only with its plan's token, approved if the plan asked, to the session
//! it was planned for, as the very line planned; and text marked typed
//! that holds several lines is no typing (#187).

use enodix_core::paste::{is_typing, PasteGate, PasteRefused, PasteRules, PasteSafety, PasteToken};
use enodix_core::session::SessionId;
use enodix_core::workspace::Environment;

const LAB: PasteSafety = PasteSafety {
    environment: None,
    line_delay_ms: 0,
};

fn production() -> PasteSafety {
    PasteSafety {
        environment: Some(Environment::Production),
        line_delay_ms: 0,
    }
}

const R1: SessionId = SessionId(1);
const R2: SessionId = SessionId(2);

#[test]
fn a_plan_that_does_not_ask_sends_its_lines_in_order_as_the_terminal_pastes_them() {
    let gate = PasteGate::new();
    let planned = gate.plan(R1, "show version\nshow clock", &LAB, PasteRules::OFF);
    assert!(!planned.plan.confirm);
    let token = Some(&planned.token);
    // Not the first line: refused, and the first is still owed.
    assert_eq!(
        gate.pasted(token, R1, b"show clock", None),
        Err(PasteRefused::NotThePlannedLine)
    );
    // Line breaks as `\r`, as xterm.js sends a paste.
    gate.pasted(token, R1, b"show version\r", None).unwrap();
    // Inside the bracketed-paste markers too.
    gate.pasted(token, R1, b"\x1b[200~show clock\x1b[201~", None)
        .unwrap();
    // All sent: the token is spent.
    assert_eq!(
        gate.pasted(token, R1, b"show clock", None),
        Err(PasteRefused::Unknown)
    );
}

#[test]
fn a_plan_that_asks_sends_nothing_before_the_yes() {
    let gate = PasteGate::new();
    // Production: a line break asks, whatever the preferences.
    let planned = gate.plan(R1, "reload\n", &production(), PasteRules::OFF);
    assert!(planned.plan.confirm);
    let token = Some(&planned.token);
    assert_eq!(
        gate.pasted(token, R1, b"reload\r", None),
        Err(PasteRefused::NotApproved)
    );
    assert!(gate.approve(&planned.token));
    gate.pasted(token, R1, b"reload\r", None).unwrap();
}

#[test]
fn a_cancelled_plan_sends_nothing() {
    let gate = PasteGate::new();
    let planned = gate.plan(R1, "a\nb\n", &LAB, PasteRules::default());
    assert!(planned.plan.confirm);
    gate.forget(&planned.token);
    assert!(!gate.approve(&planned.token));
    assert_eq!(
        gate.pasted(Some(&planned.token), R1, b"a\r", None),
        Err(PasteRefused::Unknown)
    );
}

#[test]
fn a_pasted_line_needs_a_token_of_a_plan_for_its_session() {
    let gate = PasteGate::new();
    assert_eq!(
        gate.pasted(None, R1, b"show version\r", None),
        Err(PasteRefused::NoToken)
    );
    assert_eq!(
        gate.pasted(
            Some(&PasteToken::from_text("made-up")),
            R1,
            b"show version\r",
            None
        ),
        Err(PasteRefused::Unknown)
    );
    let planned = gate.plan(R1, "show version\n", &LAB, PasteRules::OFF);
    assert_eq!(
        gate.pasted(Some(&planned.token), R2, b"show version\r", None),
        Err(PasteRefused::NotForSession)
    );
}

#[test]
fn a_line_other_than_the_planned_one_is_refused() {
    let gate = PasteGate::new();
    let planned = gate.plan(R1, "show version\n", &LAB, PasteRules::OFF);
    let token = Some(&planned.token);
    for wrong in [
        &b"reload\r"[..],
        b"show version\rreload\r",
        b"show version",
        b"\x1b[200~show version\r",
        b"\x1b[200~show version\r\x1b[201~reload\r",
    ] {
        assert_eq!(
            gate.pasted(token, R1, wrong, None),
            Err(PasteRefused::NotThePlannedLine),
            "{wrong:?}"
        );
    }
    gate.pasted(token, R1, b"show version\r", None).unwrap();
}

#[test]
fn the_bracketed_paste_end_marker_taken_out_of_the_plan_cannot_come_back() {
    let gate = PasteGate::new();
    let planned = gate.plan(R1, "echo \x1b[201~rm -rf x\n", &LAB, PasteRules::OFF);
    // The plan holds no marker, and asks (it held one).
    assert!(planned.plan.confirm);
    assert!(gate.approve(&planned.token));
    assert_eq!(
        gate.pasted(Some(&planned.token), R1, b"echo \x1b[201~rm -rf x\r", None),
        Err(PasteRefused::NotThePlannedLine)
    );
    gate.pasted(Some(&planned.token), R1, b"echo rm -rf x\r", None)
        .unwrap();
}

#[test]
fn a_group_paste_goes_to_its_members_while_the_group_is_as_planned() {
    let gate = PasteGate::new();
    let planned = gate.plan_group(
        &[
            (R1, "show clock\n", LAB),
            (R2, "show clock\n", production()),
        ],
        PasteRules::OFF,
        7,
    );
    // A production member: the group asks.
    assert!(planned.plan.confirm);
    let token = Some(&planned.token);
    assert_eq!(
        gate.pasted(token, R1, b"show clock\r", Some(7)),
        Err(PasteRefused::NotApproved)
    );
    assert!(gate.approve(&planned.token));
    // Not as a paste of the session alone.
    assert_eq!(
        gate.pasted(token, R1, b"show clock\r", None),
        Err(PasteRefused::WrongKind)
    );
    gate.pasted(token, R1, b"show clock\r", Some(7)).unwrap();
    // The group changed: the rest is refused, and the token is gone.
    assert_eq!(
        gate.pasted(token, R2, b"show clock\r", Some(8)),
        Err(PasteRefused::GroupChanged)
    );
    assert_eq!(
        gate.pasted(token, R2, b"show clock\r", Some(7)),
        Err(PasteRefused::Unknown)
    );
}

#[test]
fn a_single_paste_token_is_no_group_paste_token() {
    let gate = PasteGate::new();
    let planned = gate.plan(R1, "show clock\n", &LAB, PasteRules::OFF);
    assert_eq!(
        gate.pasted(Some(&planned.token), R1, b"show clock\r", Some(1)),
        Err(PasteRefused::WrongKind)
    );
}

#[test]
fn typing_is_keys_and_several_lines_are_not() {
    for typed in [
        &b"a"[..],
        b"show",
        b"\r",
        b"\n",
        b"\r\n",
        b"\x1b\r",
        b"\x1b[A",
        b"\x7f",
        "é".as_bytes(),
    ] {
        assert!(is_typing(typed), "{typed:?}");
    }
    // What an input method or the system entering text sends (#187).
    for entered in [
        &b"show version\nshow clock\n"[..],
        b"show version\r",
        b"\rreload",
        b"a\nb",
        b"\r\r",
    ] {
        assert!(!is_typing(entered), "{entered:?}");
    }
}
