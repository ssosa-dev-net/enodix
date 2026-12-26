//! Break over SSH and raw TCP (#136): Send break types the sequence the
//! host's console server takes (`break_sequence`), once the user approved
//! that very text, and nothing a workspace wrote is typed unseen: not a
//! guarded command, not a changed text, not one the user said no to.

mod support;

use std::fs;
use std::time::{Duration, Instant};

use enodix_core::approvals::{ApprovalKind, Approvals, KeptApprovals};
use enodix_core::credentials::{MemoryStore, Profiles};
use enodix_core::logging::LogFolder;
use enodix_core::session::{
    AgentApprovals, BreakPlan, BreakQuestion, ModemProtocol, OpenOptions, ReceiveLimits,
    RemoteForwardApprovals, SessionError, SessionEvent, SessionEvents, SessionId, SessionManager,
    SessionRecord, SessionRecords, SessionState, SessionTarget, TerminalSize, TransferAction,
    TransferRequest, TransferTimeouts, Transport, X11Approvals,
};
use enodix_core::workspace::{Effective, HostId, Origin, Settings, Workspace};
use support::modem::Ended;
use support::raw::RawDevice;
use support::{next_state, output_ending_with, TestSshServer, PASSWORD, PROMPT, USERNAME, WAIT};
use tempfile::TempDir;

const SIZE: TerminalSize = TerminalSize { cols: 80, rows: 24 };

/// A session to a host of a workspace, opened as the shell opens one.
struct Console {
    manager: SessionManager,
    id: SessionId,
    events: SessionEvents,
    _temp: TempDir,
}

fn workspace_of(host: &str, platforms: &str) -> (TempDir, Workspace) {
    let temp = TempDir::new().unwrap();
    fs::write(temp.path().join("con1.yaml"), host).unwrap();
    fs::write(temp.path().join("_platforms.yaml"), platforms).unwrap();
    let workspace = Workspace::open(temp.path()).unwrap();
    assert!(
        workspace.problems().is_empty(),
        "{:?}",
        workspace.problems()
    );
    (temp, workspace)
}

/// What a session to `con1.yaml` opens with, as its settings say.
fn options_of(workspace: &Workspace) -> OpenOptions {
    let host = workspace.resolve_host(&HostId::new("con1.yaml")).unwrap();
    OpenOptions {
        break_sequence: host.break_sequence(),
        encoding: host.settings.encoding.value,
        ..OpenOptions::default()
    }
}

impl Console {
    async fn open(server: &TestSshServer, settings: &str, approvals: &Approvals) -> Self {
        Self::open_with(server, settings, "", approvals).await
    }

    async fn open_with(
        server: &TestSshServer,
        settings: &str,
        platforms: &str,
        approvals: &Approvals,
    ) -> Self {
        let (temp, workspace) = workspace_of(
            &format!("address: 127.0.0.1\nport: {}\n{settings}", server.port()),
            platforms,
        );
        let target = Profiles::new(&MemoryStore::new(), &workspace)
            .prompted_target(&HostId::new("con1.yaml"), USERNAME.into(), PASSWORD.into())
            .unwrap();
        let mut options = options_of(&workspace);
        options.log = Some(LogFolder::new(temp.path().join("logs")).quick_log("con1"));
        let manager = support::manager().with_approvals(approvals.clone());
        let (id, mut events) = manager.open_with(SessionTarget::Ssh(target), SIZE, options);
        assert_eq!(next_state(&mut events).await, SessionState::Connecting);
        assert_eq!(next_state(&mut events).await, SessionState::Connected);
        output_ending_with(&mut events, PROMPT).await;
        Self {
            manager,
            id,
            events,
            _temp: temp,
        }
    }

    fn question(&self) -> BreakQuestion {
        match self.manager.plan_break(self.id).unwrap() {
            BreakPlan::Ask(question) => question,
            other => panic!("expected a question, got {other:?}"),
        }
    }

    /// What the device's shell was typed since it last answered: a line is
    /// ended and the shell's echo of it read.
    async fn typed(&mut self) -> String {
        self.manager.write(self.id, b"|\r".to_vec()).unwrap();
        let shown = output_ending_with(&mut self.events, PROMPT).await;
        let shown = String::from_utf8_lossy(&shown).into_owned();
        shown.split('|').next().unwrap().to_owned()
    }
}

fn sent(result: Result<(), SessionError>) -> String {
    match result {
        Err(SessionError::BreakRefused(reason)) => reason,
        other => panic!("expected a refusal, got {other:?}"),
    }
}

#[tokio::test]
async fn an_approved_sequence_is_typed_into_the_session_and_an_unapproved_one_is_not() {
    let server = TestSshServer::start().await;
    let approvals = Approvals::in_memory();
    let mut console = Console::open(&server, "break_sequence: '~B'\n", &approvals).await;

    let question = console.question();
    assert_eq!(question.shown, "~B");
    assert_eq!(question.bytes, 2);
    assert!(!question.production);
    assert_eq!(question.cannot_remember, None);
    sent(console.manager.send_break(console.id));
    assert_eq!(console.typed().await, "", "typed before the user's yes");

    let (manager, id) = (console.manager.clone(), console.id);
    manager.approve_break(id, &question.digest, false).unwrap();
    assert_eq!(
        manager.plan_break(id).unwrap(),
        BreakPlan::Type("~B".into())
    );
    manager.send_break(id).unwrap();
    assert_eq!(console.typed().await, "~B");

    // Yes for this tab only: another one asks.
    let other = Console::open(&server, "break_sequence: '~B'\n", &approvals).await;
    other.question();
}

#[tokio::test]
async fn a_yes_for_good_holds_in_every_tab_until_the_text_changes() {
    let server = TestSshServer::start().await;
    let approvals = Approvals::in_memory();
    let console = Console::open(&server, "break_sequence: '~B'\n", &approvals).await;
    let digest = console.question().digest;
    let (manager, id) = (&console.manager, console.id);
    manager.approve_break(id, &digest, true).unwrap();

    let mut other = Console::open(&server, "break_sequence: '~B'\n", &approvals).await;
    other.manager.send_break(other.id).unwrap();
    assert_eq!(other.typed().await, "~B");
    let changed = Console::open(&server, "break_sequence: '~C'\n", &approvals).await;
    assert_eq!(changed.question().shown, "~C");
    // Nor is it a yes to typing that text while idle, and back.
    assert!(!approvals.anti_idle_text_approved(&digest));
    approvals.approve_anti_idle_text("~C").unwrap();
    changed.question();
}

/// A yes for good is in the list of approvals (#211), and once taken back
/// the next Send break asks, in the open tab it was given in too.
#[tokio::test]
async fn a_yes_for_good_that_is_taken_back_asks_again_in_the_same_tab() {
    let server = TestSshServer::start().await;
    let approvals = Approvals::in_memory();
    let mut console = Console::open(&server, "break_sequence: '~B'\n", &approvals).await;
    let digest = console.question().digest;
    let (manager, id) = (console.manager.clone(), console.id);
    manager.approve_break(id, &digest, true).unwrap();
    manager.send_break(id).unwrap();
    assert_eq!(console.typed().await, "~B");

    let kept = KeptApprovals::new(
        &approvals,
        &AgentApprovals::in_memory(),
        &X11Approvals::in_memory(),
        &RemoteForwardApprovals::in_memory(),
    );
    let listed = kept.list(&Default::default()).approvals;
    assert_eq!(listed.len(), 1, "{listed:?}");
    assert_eq!(listed[0].kind, ApprovalKind::BreakSequence);
    kept.take_back(listed[0].kind, &listed[0].id).unwrap();
    assert_eq!(console.question().digest, digest);
    sent(manager.send_break(id));
    assert_eq!(console.typed().await, "");
    // For the tab: that yes is in no list, and holds.
    manager.approve_break(id, &digest, false).unwrap();
    assert_eq!(kept.take_back_all().taken, 0);
    manager.send_break(id).unwrap();
}

/// The yes names the text shown: a card left open while the host's
/// settings changed approves nothing else.
#[tokio::test]
async fn a_yes_to_another_text_than_the_one_in_force_approves_nothing() {
    let server = TestSshServer::start().await;
    let approvals = Approvals::in_memory();
    let shown = Console::open(&server, "break_sequence: '~B'\n", &approvals).await;
    let digest = shown.question().digest;
    let console = Console::open(&server, "break_sequence: 'x'\n", &approvals).await;
    let refused = sent(console.manager.approve_break(console.id, &digest, true));
    assert!(refused.contains("no longer"), "{refused}");
    console.question();
    assert!(!approvals.break_sequence_approved(&digest));
}

#[tokio::test]
async fn one_with_a_line_break_or_a_control_character_is_asked_about_in_every_tab() {
    let server = TestSshServer::start().await;
    let approvals = Approvals::in_memory();
    for (written, shown) in [("\"\\r~B\"", "\\r~B"), ("\"\\x1cb\"", "\\u{001C}b")] {
        let settings = format!("break_sequence: {written}\n");
        let console = Console::open(&server, &settings, &approvals).await;
        let question = console.question();
        assert_eq!(question.shown, shown);
        assert!(question.cannot_remember.is_some());
        // Even a yes for good is one for this tab.
        let (manager, id) = (&console.manager, console.id);
        manager.approve_break(id, &question.digest, true).unwrap();
        manager.send_break(id).unwrap();
        assert!(!approvals.break_sequence_approved(&question.digest));
        Console::open(&server, &settings, &approvals)
            .await
            .question();
    }
}

#[tokio::test]
async fn one_that_runs_a_guarded_command_is_never_sent_nor_asked_about() {
    let server = TestSshServer::start().await;
    let approvals = Approvals::in_memory();
    approvals.approve_break_sequence("reload\r").unwrap();
    for (settings, platforms) in [
        ("break_sequence: \"reload\\r\"\n", ""),
        ("break_sequence: \"rel\\x00oad\\r\"\n", ""),
        (
            "platform: mine\nbreak_sequence: \"nuke\\r\"\n",
            "mine:\n  prompt: '>'\n  guarded_commands: 'nuke'\n",
        ),
    ] {
        let mut console = Console::open_with(&server, settings, platforms, &approvals).await;
        let refused = sent(console.manager.plan_break(console.id).map(|_| ()));
        assert!(refused.contains("guarded"), "{settings}: {refused}");
        sent(console.manager.send_break(console.id));
        assert_eq!(console.typed().await, "", "{settings}");
    }
}

/// The rules of an anti-idle text are all of them (#462): one that makes a
/// guarded command only when it is typed again, and one with a key that
/// brings back earlier text.
#[tokio::test]
async fn one_that_completes_a_guarded_command_later_is_never_sent_nor_asked_about() {
    let server = TestSshServer::start().await;
    let approvals = Approvals::in_memory();
    for (written, why) in [
        ("load\\rre", "rel[oad]"),
        ("\\x10load\\r", "earlier text"),
        ("\\e[A", "earlier text"),
    ] {
        let settings = format!("break_sequence: \"{written}\"\n");
        let mut console = Console::open(&server, &settings, &approvals).await;
        let refused = sent(console.manager.plan_break(console.id).map(|_| ()));
        assert!(refused.contains(why), "{written}: {refused}");
        sent(console.manager.send_break(console.id));
        assert_eq!(console.typed().await, "", "{written}");
    }
}

/// The longest texts a workspace may give, full of control characters, are
/// checked in every order while a session opens (#470).
#[test]
fn the_longest_texts_full_of_control_characters_are_checked_at_once() {
    let started = Instant::now();
    for piece in ["\\x01a", "\\x0fa", "\\x01\\t", "\\x0f?"] {
        let settings = format!(
            "address: 127.0.0.1\nanti_idle: 60\nanti_idle_send: \"{}\"\nbreak_sequence: \"{}\"\n",
            piece.repeat(128),
            piece.repeat(16),
        );
        let (_temp, workspace) = workspace_of(&settings, "");
        assert!(options_of(&workspace).break_sequence.is_some());
    }
    let took = started.elapsed();
    assert!(took < Duration::from_secs(20), "{took:?}");
}

/// The host's anti-idle text is typed into the same line, before the
/// sequence or after it: together they must not make a guarded command.
#[tokio::test]
async fn one_that_makes_a_guarded_command_with_the_anti_idle_text_is_never_sent() {
    let device = RawDevice::sending(vec![(Duration::ZERO, b"> ".to_vec())]).await;
    let manager = support::manager().with_approvals(Approvals::in_memory());
    for (settings, refused) in [
        (
            "anti_idle: 60\nanti_idle_send: \"load\\r\"\nbreak_sequence: re\n",
            true,
        ),
        (
            "anti_idle: 60\nanti_idle_send: re\nbreak_sequence: \"load\\r\"\n",
            true,
        ),
        // The anti-idle text first, with nothing before the sequence to
        // begin a line.
        (
            "anti_idle: 60\nanti_idle_send: re\nbreak_sequence: load\n",
            true,
        ),
        // Pressed twice between two of the anti-idle text, and between the
        // end of one and the start of the next.
        (
            "anti_idle: 60\nanti_idle_send: \"\\rpowero\"\nbreak_sequence: f\n",
            true,
        ),
        (
            "anti_idle: 60\nanti_idle_send: \"t\\rreb\"\nbreak_sequence: o\n",
            true,
        ),
        // A tab of the one completes the word of the other (#470).
        (
            "anti_idle: 60\nanti_idle_send: \"\\t\\r\"\nbreak_sequence: rebo\n",
            true,
        ),
        // A key of the one that moves the cursor among the letters of the
        // other.
        (
            "anti_idle: 60\nanti_idle_send: load\nbreak_sequence: \"\\x01re\"\n",
            true,
        ),
        // Harmless in every order.
        (
            "anti_idle: 60\nanti_idle_send: \"show clock\\r\"\nbreak_sequence: \"\\r~b\"\n",
            false,
        ),
        (
            "anti_idle: 60\nanti_idle_send: \" \\b\"\nbreak_sequence: '~break'\n",
            false,
        ),
        (
            "anti_idle: 60\nanti_idle_send: ' '\nbreak_sequence: \"\\x01b\"\n",
            false,
        ),
        // An anti-idle text that is not typed joins nothing: none is sent
        // without an interval, and never one refused itself.
        ("anti_idle_send: \"load\\r\"\nbreak_sequence: re\n", false),
        (
            "anti_idle: 60\nanti_idle_send: \"reload\\r\"\nbreak_sequence: '~B'\n",
            false,
        ),
        (
            "anti_idle: 60\nanti_idle_send: ' '\nbreak_sequence: '~B'\n",
            false,
        ),
    ] {
        let (_temp, workspace) = workspace_of(&format!("address: 127.0.0.1\n{settings}"), "");
        let raw = SessionTarget::Raw(device.telnet_target());
        let (id, mut events) = manager.open_with(raw, SIZE, options_of(&workspace));
        assert_eq!(next_state(&mut events).await, SessionState::Connecting);
        assert_eq!(next_state(&mut events).await, SessionState::Connected);
        let plan = manager.plan_break(id);
        if refused {
            let why = sent(plan.map(|_| ()));
            assert!(
                why.contains("anti-idle") && why.contains("guarded"),
                "{settings}: {why}"
            );
            sent(manager.send_break(id));
        } else {
            assert!(
                matches!(plan, Ok(BreakPlan::Ask(_))),
                "{settings}: {plan:?}"
            );
        }
    }
}

/// What Send break says on a session to a host of `platform` with this
/// break sequence and this anti-idle text: why it is never sent, or `None`
/// when it is asked about.
async fn refused_beside(
    device: &RawDevice,
    platform: &str,
    sequence: &str,
    anti_idle: &str,
) -> Option<String> {
    // YAML takes DEL only written out.
    let del = ["\\", "x7f"].concat();
    let quoted = |text: &str| serde_json::to_string(text).unwrap().replace('\u{7f}', &del);
    let platform = match platform {
        "" => String::new(),
        platform => format!("platform: {platform}\n"),
    };
    let (_temp, workspace) = workspace_of(
        &format!(
            "address: 127.0.0.1\n{platform}anti_idle: 60\nanti_idle_send: {}\nbreak_sequence: {}\n",
            quoted(anti_idle),
            quoted(sequence)
        ),
        "",
    );
    let manager = support::manager();
    let raw = SessionTarget::Raw(device.telnet_target());
    let (id, mut events) = manager.open_with(raw, SIZE, options_of(&workspace));
    assert_eq!(next_state(&mut events).await, SessionState::Connecting);
    assert_eq!(next_state(&mut events).await, SessionState::Connected);
    match manager.plan_break(id) {
        Ok(BreakPlan::Ask(_)) => None,
        other => Some(sent(other.map(|_| ()))),
    }
}

/// The two in any order and however often: a key that rubs out leaves of
/// one what the other completes, and a console server takes its escape out
/// from between them. The message names the setting that is easy to change.
#[tokio::test]
async fn one_that_makes_a_guarded_command_in_the_long_run_is_never_sent() {
    let device = RawDevice::sending(vec![(Duration::ZERO, b"> ".to_vec())]).await;
    for (sequence, anti_idle) in [
        // Three intervals rub out the three `x`, and the next press of
        // Send break types `load` after the `re`.
        ("load\rrexxx", "\u{7f}"),
        ("load\rrexxxxxxxxxxxxxxxxx", "\u{7f}"),
        ("\u{7f}", "load\rrexxx"),
        ("\u{8}", "load\rrexxx"),
        ("\u{17}", "load\rre-x"),
        // The escape in one, the command split over the two.
        ("\r~bre", "load\r"),
        ("\r~", "breload\r"),
        ("load\r", "\r~bre"),
        ("\u{1a}", "breload\r"),
        // A key that takes the next one.
        ("re\u{16}", "\u{7f}load\r"),
        ("re\u{1d}", "xload\r"),
        // The console server takes `~b`, so each interval rubs out an `x`.
        ("load\rrexxx", "~b\u{7f}"),
        ("load\rrexxx", "~break\u{7f}"),
        ("load\rrexxx", "~.\u{8}"),
        ("load\rrexxx", "#b\u{7f}"),
        ("load\rrexxx", "?b\u{7f}"),
        ("~b\u{7f}", "load\rrexxx"),
        // The escape at the end of one, what it takes in the other.
        ("load\rrexxx~", "b\u{7f}"),
        ("load\rrexxx~bre", "ak\u{7f}"),
    ] {
        for platform in ["", "ios", "eos", "junos"] {
            let why = refused_beside(&device, platform, sequence, anti_idle)
                .await
                .unwrap_or_else(|| panic!("{platform:?} {sequence:?} {anti_idle:?}: asked about"));
            assert!(
                why.contains("guarded") && why.contains("anti_idle_send"),
                "{platform:?} {sequence:?} {anti_idle:?}: {why}"
            );
        }
    }
}

/// What console servers take for a break works beside what usually keeps a
/// session from being logged out, on every platform.
#[tokio::test]
async fn an_ordinary_one_is_asked_about_beside_an_ordinary_anti_idle_text() {
    let device = RawDevice::sending(vec![(Duration::ZERO, b"> ".to_vec())]).await;
    let mut refused = Vec::new();
    for platform in ["", "srlinux", "eos", "frr", "ios", "nxos", "junos"] {
        for sequence in [
            "~b",
            "\r~b",
            "~break",
            "~.",
            "\u{1}b",
            "\u{1a}b",
            "\u{5}cl0",
            "\u{1d}send brk",
            "\u{1d}send brk\r",
            "\u{1c}",
            "\r ",
        ] {
            for anti_idle in [
                "\r",
                " ",
                " \r",
                " \u{8}",
                "show clock\r",
                "show version\r",
                "show users\r",
            ] {
                if let Some(why) = refused_beside(&device, platform, sequence, anti_idle).await {
                    refused.push(format!("{platform:?} {sequence:?} {anti_idle:?}: {why}"));
                }
            }
        }
    }
    assert!(refused.is_empty(), "{refused:#?}");
}

/// The texts come from files other people write, and are checked while a
/// session opens: the worst of them take no time a user would notice.
#[test]
fn the_longest_texts_are_checked_at_once() {
    let most = 1_000;
    let own: String = (0..most).map(|n| format!("    - nuke{n} all\n")).collect();
    let platforms = format!("mine:\n  prompt: '>'\n  guarded_commands:\n{own}");
    // As long as a text may be: 256 bytes, and 32.
    let mut texts: Vec<(String, String)> = [
        ";?\\t\\x01",
        ";?\\t\\x15",
        ";?\\t \\b",
        ";?\\t|",
        "relod \\x01",
        "relod;\\t?",
        "sudo ",
        "\\x01a",
        "\\e[1;",
    ]
    .into_iter()
    .map(|piece| {
        let bytes = serde_norway::from_str::<String>(&format!("\"{piece}\"")).unwrap();
        (
            piece.repeat(256 / bytes.len()),
            piece.repeat(32 / bytes.len()),
        )
    })
    .collect();
    // As many marks as are read, and every letter of the commands.
    for mark in [";", "?", "\\t", "\\x15", " \\b", "\\x01", "~"] {
        texts.push((
            format!("ekun 0123456789 all;{mark}do;").repeat(5),
            format!("{mark}sudo sudo sudo sudo sudo"),
        ));
    }
    for (anti_idle, sequence) in texts {
        let settings = format!(
            "address: 127.0.0.1\nplatform: mine\nanti_idle: 60\nanti_idle_send: \"{anti_idle}\"\nbreak_sequence: \"{sequence}\"\n",
        );
        let (_temp, workspace) = workspace_of(&settings, &platforms);
        let started = Instant::now();
        assert!(options_of(&workspace).break_sequence.is_some());
        let took = started.elapsed();
        println!("{sequence}: {took:?}");
        assert!(took < Duration::from_secs(3), "{sequence}: {took:?}");
    }
}

/// 'Always send', and the look-up before the first approval was ever kept,
/// wait for the file of approvals when another copy of the app hangs while
/// it saves one: no other tab waits with them.
#[tokio::test(flavor = "multi_thread")]
async fn a_yes_for_good_that_waits_for_the_file_holds_no_other_session_up() {
    let device = RawDevice::sending(vec![(Duration::ZERO, b"> ".to_vec())]).await;
    let data = TempDir::new().unwrap();
    let approvals = Approvals::in_data_folder(data.path());
    let manager = support::manager().with_approvals(approvals.clone());
    let (_temp, workspace) = workspace_of("address: 127.0.0.1\nbreak_sequence: '~B'\n", "");
    let mut ids = Vec::new();
    let mut kept = Vec::new();
    for _ in 0..3 {
        let raw = SessionTarget::Raw(device.telnet_target());
        let (id, mut events) = manager.open_with(raw, SIZE, options_of(&workspace));
        assert_eq!(next_state(&mut events).await, SessionState::Connecting);
        assert_eq!(next_state(&mut events).await, SessionState::Connected);
        ids.push(id);
        kept.push(events);
    }
    let (asking, looking, typing) = (ids[0], ids[1], ids[2]);
    let BreakPlan::Ask(question) = manager.plan_break(asking).unwrap() else {
        panic!("not asked");
    };
    let hung = fs::File::create(data.path().join("approvals.json.lock")).unwrap();
    hung.lock().unwrap();

    let saving = std::thread::spawn({
        let manager = manager.clone();
        move || manager.approve_break(asking, &question.digest, true)
    });
    let planning = std::thread::spawn({
        let manager = manager.clone();
        move || manager.plan_break(looking)
    });
    std::thread::sleep(Duration::from_millis(200));
    let started = Instant::now();
    manager.write(typing, b"x".to_vec()).unwrap();
    let waited = started.elapsed();
    assert!(waited < Duration::from_secs(1), "waited {waited:?}");
    assert!(!saving.is_finished(), "the save did not wait");

    // It could not be kept, so it holds for that tab alone.
    saving.join().unwrap().unwrap();
    assert!(matches!(planning.join().unwrap(), Ok(BreakPlan::Ask(_))));
    hung.unlock().unwrap();
    assert_eq!(manager.plan_break(asking), Ok(BreakPlan::Type("~B".into())));
    assert!(matches!(manager.plan_break(looking), Ok(BreakPlan::Ask(_))));
}

#[tokio::test]
async fn one_the_host_s_encoding_cannot_hold_is_never_sent() {
    let server = TestSshServer::start().await;
    let settings = "encoding: iso-8859-1\nbreak_sequence: '~→'\n";
    let console = Console::open(&server, settings, &Approvals::in_memory()).await;
    let refused = sent(console.manager.send_break(console.id));
    assert!(refused.contains("encoding"), "{refused}");
}

#[tokio::test]
async fn on_a_production_host_the_question_says_so() {
    let server = TestSshServer::start().await;
    let settings = "environment: production\nbreak_sequence: '~B'\n";
    let console = Console::open(&server, settings, &Approvals::in_memory()).await;
    assert!(console.question().production);
}

#[tokio::test]
async fn the_yes_of_a_tab_holds_after_its_reconnect() {
    let server = TestSshServer::start().await;
    let approvals = Approvals::in_memory();
    let mut console = Console::open(&server, "break_sequence: \"\\r~B\"\n", &approvals).await;
    let digest = console.question().digest;
    let (manager, id) = (console.manager.clone(), console.id);
    manager.approve_break(id, &digest, false).unwrap();
    manager.close(id).unwrap();
    while !matches!(
        next_state(&mut console.events).await,
        SessionState::Closed(_)
    ) {}
    // Closed, there is nothing to send it to.
    assert_eq!(manager.send_break(id), Err(SessionError::NotFound));

    console.events = manager.reconnect(id, SIZE).unwrap();
    assert_eq!(
        next_state(&mut console.events).await,
        SessionState::Connecting
    );
    // Nor while it connects: it would be dropped.
    assert_eq!(manager.send_break(id), Err(SessionError::NotConnected));
    assert_eq!(
        next_state(&mut console.events).await,
        SessionState::Connected
    );
    output_ending_with(&mut console.events, PROMPT).await;
    manager.send_break(id).unwrap();
}

/// Typed input like any other: it waits for the end of a file transfer.
#[tokio::test]
async fn during_a_file_transfer_it_waits_as_typing_does() {
    let server = TestSshServer::start().await;
    let approvals = Approvals::in_memory();
    approvals.approve_break_sequence("~B").unwrap();
    let mut console = Console::open(&server, "break_sequence: '~B'\n", &approvals).await;
    let (manager, id) = (console.manager.clone(), console.id);
    let folder = TempDir::new().unwrap();
    let file = folder.path().join("image.bin");
    fs::write(&file, vec![0x55; 3000]).unwrap();
    manager.write(id, b"rx\r".to_vec()).unwrap();
    output_ending_with(&mut console.events, b"rx\r\nC").await;
    let request = TransferRequest {
        protocol: ModemProtocol::Xmodem1k,
        action: TransferAction::Send(vec![file]),
        timeouts: TransferTimeouts::default(),
        resume: false,
        limits: ReceiveLimits::default(),
    };
    manager.start_transfer(id, request).await.unwrap();
    manager.send_break(id).unwrap();
    tokio::time::timeout(WAIT, async {
        loop {
            match console.events.next().await {
                Some(SessionEvent::Transfer(status)) if status.state.ended() => return,
                Some(SessionEvent::Output(bytes)) => console.events.acknowledge(bytes.len()),
                Some(_) => {}
                None => panic!("the session ended"),
            }
        }
    })
    .await
    .unwrap();
    output_ending_with(&mut console.events, PROMPT).await;
    let seen = server.quirks().modem_seen();
    assert!(matches!(seen[0].ended, Ended::Done(_)), "{seen:?}");
    // It came after the file, to the program or to the shell behind it.
    let after = String::from_utf8_lossy(&seen[0].after).into_owned();
    if !after.contains("~B") {
        assert_eq!(console.typed().await, "~B");
    }
}

/// The same on raw TCP, whose transfers hold what is typed (#465): nothing
/// of it goes into the file, and it goes out once the transfer is over.
#[tokio::test]
async fn during_a_file_transfer_over_raw_tcp_it_waits_too() {
    let (_temp, workspace) = workspace_of("address: 127.0.0.1\nbreak_sequence: '~B'\n", "");
    let approvals = Approvals::in_memory();
    approvals.approve_break_sequence("~B").unwrap();
    let manager = support::manager().with_approvals(approvals);
    let device = RawDevice::sending(vec![(Duration::ZERO, b"> ".to_vec())]).await;
    let raw = SessionTarget::Raw(device.telnet_target());
    let (id, mut events) = manager.open_with(raw, SIZE, options_of(&workspace));
    assert_eq!(next_state(&mut events).await, SessionState::Connecting);
    assert_eq!(next_state(&mut events).await, SessionState::Connected);
    output_ending_with(&mut events, b"> ").await;
    let folder = TempDir::new().unwrap();
    let file = folder.path().join("image.bin");
    fs::write(&file, vec![0x55; 3000]).unwrap();
    let request = TransferRequest {
        protocol: ModemProtocol::Xmodem1k,
        action: TransferAction::Send(vec![file]),
        timeouts: TransferTimeouts::default(),
        resume: false,
        limits: ReceiveLimits::default(),
    };
    // It waits for a receiver that never starts.
    manager.start_transfer(id, request).await.unwrap();
    manager.send_break(id).unwrap();
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(device.received(), b"", "typed into the transfer");
    manager.cancel_transfer(id).unwrap();
    tokio::time::timeout(WAIT, async {
        while !device.received().ends_with(b"~B") {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("the sequence never came");
}

/// Raw TCP has no break either; telnet and serial send their own whatever
/// the host sets, and a session without a sequence says it has none.
#[tokio::test]
async fn it_is_for_the_sessions_that_have_no_break_of_their_own() {
    let (_temp, workspace) = workspace_of("address: 127.0.0.1\nbreak_sequence: '~B'\n", "");
    let options = options_of(&workspace);
    let approvals = Approvals::in_memory();
    approvals.approve_break_sequence("~B").unwrap();
    let manager = support::manager().with_approvals(approvals);
    let connected = |mut events: SessionEvents| async move {
        assert_eq!(next_state(&mut events).await, SessionState::Connecting);
        assert_eq!(next_state(&mut events).await, SessionState::Connected);
        events
    };

    let device = RawDevice::sending(vec![(Duration::ZERO, b"> ".to_vec())]).await;
    let raw = SessionTarget::Raw(device.telnet_target());
    let (id, events) = manager.open_with(raw.clone(), SIZE, options.clone());
    let _raw = connected(events).await;
    manager.send_break(id).unwrap();
    tokio::time::timeout(WAIT, async {
        while device.received() != b"~B" {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("the sequence never came");
    let (id, events) = manager.open(raw, SIZE);
    let _none = connected(events).await;
    assert_eq!(manager.send_break(id), Err(SessionError::BreakUnsupported));

    let telnet = SessionTarget::Telnet(device.telnet_target());
    let (id, events) = manager.open_with(telnet, SIZE, options);
    let _telnet = connected(events).await;
    assert_eq!(manager.plan_break(id), Ok(BreakPlan::Signal));
}

#[test]
fn the_setting_inherits_is_written_and_is_checked() {
    let temp = TempDir::new().unwrap();
    let root = temp.path();
    fs::create_dir(root.join("DC")).unwrap();
    fs::write(root.join("DC/_folder.yaml"), "break_sequence: '~B'\n").unwrap();
    fs::write(root.join("DC/a.yaml"), "address: 10.0.0.1\n").unwrap();
    let mut workspace = Workspace::open(root).unwrap();
    let a = HostId::new("DC/a.yaml");
    let resolved = workspace.resolve_host(&a).unwrap();
    assert_eq!(
        resolved.settings.break_sequence,
        Some(Effective {
            value: "~B".into(),
            origin: Origin::Folder { path: "DC".into() },
        })
    );
    // The header's menu knows it, for the sessions that would type it.
    let record = |transport| SessionRecord::for_host(&workspace, &a, transport, "a", "a").unwrap();
    assert_eq!(
        serde_json::to_value(record(Transport::Ssh)).unwrap()["breakSequence"],
        "~B"
    );
    assert_eq!(record(Transport::Raw).break_sequence, Some("~B".into()));
    assert_eq!(record(Transport::Telnet).break_sequence, None);
    assert_eq!(record(Transport::Serial).break_sequence, None);

    // Kept with the session, and what a reconnect connects it with (the
    // telnet one sends its own break whatever the host sets).
    let records = SessionRecords::new();
    for (session, transport) in [
        (SessionId(1), Transport::Ssh),
        (SessionId(2), Transport::Telnet),
    ] {
        records.record(session, record(transport));
    }

    let mut settings = Settings {
        break_sequence: Some("\r~B".into()),
        ..Settings::default()
    };
    workspace.write_folder_settings("DC", &settings).unwrap();
    assert_eq!(
        fs::read_to_string(root.join("DC/_folder.yaml")).unwrap(),
        "break_sequence: \"\\r~B\"\n"
    );
    let again = |session, transport| {
        let record = records.reconnected(session, transport, &workspace).unwrap();
        assert_eq!(records.get(session), Some(record.clone()));
        record.break_sequence
    };
    assert_eq!(again(SessionId(1), Transport::Ssh), Some("\\r~B".into()));
    assert_eq!(again(SessionId(2), Transport::Telnet), None);
    settings.break_sequence = Some("x".repeat(33));
    assert!(workspace.write_folder_settings("DC", &settings).is_err());
    fs::write(
        root.join("DC/_folder.yaml"),
        format!("break_sequence: {}\n", "x".repeat(33)),
    )
    .unwrap();
    let workspace = Workspace::open(root).unwrap();
    assert!(
        format!("{:?}", workspace.problems()).contains("break_sequence"),
        "{:?}",
        workspace.problems()
    );
}
