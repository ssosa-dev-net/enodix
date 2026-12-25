//! A paste that waits for the device's prompt between its lines (#115),
//! through the public API as the window uses it: each line is written, then
//! the core is asked to wait until the device shows its prompt again.

//!
//! A device that writes past its prompt (a console's log message, #597)
//! gets Enter, once, to show it again; one that may be busy, or asking
//! something, never does.

mod support;

use std::future::Future;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use enodix_core::paste::{LineWait, PasteWaits};
use enodix_core::session::{
    OutputOptions, SerialParameters, SerialTarget, SessionEvent, SessionEvents, SessionId,
    SessionManager, SessionState, SessionTarget, TerminalSize,
};
use support::serial::{VirtualDevice, VirtualSerialPorts};
use support::telnet::{TestTelnetServer, PASSWORD_PROMPT, TELNET_PROMPT, USERNAME_PROMPT};
use support::{
    device_prompt, known_hosts, next_state, output_ending_with, TestSshServer, HALT_REST, PASSWORD,
    USERNAME,
};

const SIZE: TerminalSize = TerminalSize { cols: 80, rows: 24 };
const LONG: Duration = Duration::from_secs(20);

/// Everything the session showed, as its consumer keeps acknowledging it.
#[derive(Clone, Default)]
struct Shown(Arc<Mutex<Vec<u8>>>);

impl Shown {
    fn text(&self) -> String {
        String::from_utf8_lossy(&self.0.lock().unwrap()).into_owned()
    }
}

fn consume(mut events: SessionEvents) -> Shown {
    let shown = Shown::default();
    let kept = shown.clone();
    tokio::spawn(async move {
        while let Some(event) = events.next().await {
            if let SessionEvent::Output(bytes) = event {
                events.acknowledge(bytes.len());
                kept.0.lock().unwrap().extend_from_slice(&bytes);
            }
        }
    });
    shown
}

/// A session to a device-mode SSH server called `r1`, at its prompt.
async fn device() -> (TestSshServer, SessionManager, SessionId, Shown) {
    let server = TestSshServer::start_device("r1").await;
    let manager = SessionManager::new(known_hosts());
    let (id, mut events) = manager.open(SessionTarget::Ssh(server.target()), SIZE);
    assert_eq!(next_state(&mut events).await, SessionState::Connecting);
    assert_eq!(next_state(&mut events).await, SessionState::Connected);
    output_ending_with(&mut events, &device_prompt("r1")).await;
    (server, manager, id, consume(events))
}

fn send(manager: &SessionManager, id: SessionId, line: &str) {
    manager.write(id, format!("{line}\r").into_bytes()).unwrap();
}

#[tokio::test]
async fn the_next_line_waits_for_the_device_to_be_back_at_its_prompt() {
    let (_server, manager, id, shown) = device().await;
    let waits = PasteWaits::new();
    waits.begin(&manager, id, None).unwrap();
    let started = Instant::now();
    // `drip` shows three lines 150 ms apart, then the prompt.
    send(&manager, id, "drip 3 150");
    let waited = waits
        .after_line(id, 1, "drip 3 150", Duration::ZERO, Duration::from_secs(10))
        .await;
    assert_eq!(waited, LineWait::Ready);
    assert!(started.elapsed() >= Duration::from_millis(450));
    send(&manager, id, "echo second");
    assert_eq!(
        waits
            .after_line(
                id,
                2,
                "echo second",
                Duration::ZERO,
                Duration::from_secs(10)
            )
            .await,
        LineWait::Ready
    );
    // The second line was typed only after the last line and the prompt.
    let text = shown.text();
    assert!(text.contains("line 3\r\nr1# echo second"), "{text:?}");
    assert!(text.ends_with("second\r\nr1# "), "{text:?}");
    waits.end(id);
}

#[tokio::test]
async fn the_delay_is_the_least_wait_even_when_the_prompt_is_back() {
    let (_server, manager, id, _shown) = device().await;
    let waits = PasteWaits::new();
    waits.begin(&manager, id, None).unwrap();
    let started = Instant::now();
    send(&manager, id, "echo quick");
    let waited = waits
        .after_line(
            id,
            1,
            "echo quick",
            Duration::from_millis(1500),
            Duration::from_secs(10),
        )
        .await;
    assert_eq!(waited, LineWait::Ready);
    assert!(started.elapsed() >= Duration::from_millis(1500));
}

#[tokio::test]
async fn a_device_that_never_shows_its_prompt_stops_the_paste_at_that_line() {
    let (_server, manager, id, _shown) = device().await;
    let waits = PasteWaits::new();
    waits.begin(&manager, id, None).unwrap();
    send(&manager, id, "echo fine");
    assert_eq!(
        waits
            .after_line(id, 1, "echo fine", Duration::ZERO, Duration::from_secs(5))
            .await,
        LineWait::Ready
    );
    let started = Instant::now();
    // `hang` never gives the prompt back.
    send(&manager, id, "hang");
    let waited = waits
        .after_line(id, 2, "hang", Duration::ZERO, Duration::from_secs(1))
        .await;
    let LineWait::TimedOut {
        line,
        seconds,
        message,
    } = waited
    else {
        panic!("expected a timeout, got {waited:?}");
    };
    assert_eq!((line, seconds), (2, 1));
    assert!(message.contains("line 2"), "{message}");
    assert!(message.contains("1 s"), "{message}");
    assert!(started.elapsed() >= Duration::from_secs(1));
    assert!(started.elapsed() < Duration::from_secs(5));
}

#[tokio::test]
async fn the_platform_prompt_is_the_one_waited_for() {
    let (_server, manager, id, _shown) = device().await;
    let waits = PasteWaits::new();
    // A prompt this device does not show: the wait runs out.
    waits.begin(&manager, id, Some("nowhere>")).unwrap();
    send(&manager, id, "echo hello");
    assert!(matches!(
        waits
            .after_line(id, 1, "echo hello", Duration::ZERO, Duration::from_secs(1))
            .await,
        LineWait::TimedOut { line: 1, .. }
    ));
    // The device's own, written as its platform does.
    waits.begin(&manager, id, Some(r"r1#")).unwrap();
    send(&manager, id, "echo again");
    assert_eq!(
        waits
            .after_line(id, 1, "echo again", Duration::ZERO, Duration::from_secs(10))
            .await,
        LineWait::Ready
    );
    // A pattern that is no expression is refused at the start.
    assert!(waits.begin(&manager, id, Some("(")).is_err());
}

#[tokio::test]
async fn ending_the_paste_ends_a_wait_in_progress() {
    let (_server, manager, id, _shown) = device().await;
    let waits = PasteWaits::new();
    waits.begin(&manager, id, None).unwrap();
    send(&manager, id, "hang");
    let waiting = {
        let waits = waits.clone();
        tokio::spawn(async move {
            waits
                .after_line(id, 1, "hang", Duration::ZERO, Duration::from_secs(60))
                .await
        })
    };
    tokio::time::sleep(Duration::from_millis(300)).await;
    let started = Instant::now();
    waits.end(id);
    let waited = tokio::time::timeout(LONG, waiting).await.unwrap().unwrap();
    assert_eq!(waited, LineWait::Cancelled);
    assert!(started.elapsed() < Duration::from_secs(5));
    // With no paste in flight, a wait has nothing to wait for.
    assert_eq!(
        waits
            .after_line(id, 2, "hang", Duration::ZERO, Duration::from_secs(1))
            .await,
        LineWait::Cancelled
    );
}

#[tokio::test]
async fn the_session_closing_ends_the_wait() {
    let (_server, manager, id, _shown) = device().await;
    let waits = PasteWaits::new();
    waits.begin(&manager, id, None).unwrap();
    send(&manager, id, "hang");
    let waiting = {
        let waits = waits.clone();
        tokio::spawn(async move {
            waits
                .after_line(id, 1, "hang", Duration::ZERO, Duration::from_secs(60))
                .await
        })
    };
    tokio::time::sleep(Duration::from_millis(300)).await;
    manager.close(id).unwrap();
    let waited = tokio::time::timeout(LONG, waiting).await.unwrap().unwrap();
    assert_eq!(waited, LineWait::SessionEnded);
}

#[tokio::test]
async fn a_session_that_is_not_open_cannot_be_waited_on() {
    let manager = SessionManager::new(known_hosts());
    assert!(PasteWaits::new()
        .begin(&manager, SessionId(999), None)
        .is_err());
}

#[tokio::test]
async fn a_line_whose_echo_ends_like_a_prompt_is_not_the_prompt() {
    let (_server, manager, id, _shown) = device().await;
    let waits = PasteWaits::new();
    waits.begin(&manager, id, None).unwrap();
    // `hang` never gives the prompt back; its echo `r1# hang #` ends in `#`.
    send(&manager, id, "hang #");
    let waited = waits
        .after_line(
            id,
            1,
            "hang #
",
            Duration::ZERO,
            Duration::from_secs(1),
        )
        .await;
    assert!(
        matches!(waited, LineWait::TimedOut { line: 1, .. }),
        "the echo was taken for the prompt: {waited:?}"
    );
}

#[tokio::test]
async fn a_progress_line_that_pauses_is_not_the_prompt() {
    let (_server, manager, id, shown) = device().await;
    let waits = PasteWaits::new();
    waits.begin(&manager, id, None).unwrap();
    // `halt` shows `Copying... 50%`, stays quiet for 800 ms, then ends the
    // line and shows the rest and the prompt.
    let line = "halt 800 Copying... 50%";
    send(&manager, id, line);
    let waited = waits
        .after_line(id, 1, line, Duration::ZERO, Duration::from_secs(10))
        .await;
    assert_eq!(waited, LineWait::Ready);
    let text = shown.text();
    assert!(
        text.ends_with(&format!("50%\r\n{HALT_REST}\r\nr1# ")),
        "the progress figure was taken for the prompt: {text:?}"
    );
    waits.end(id);
}

/// What IOS shows on its console at every `end`.
const CONFIGURED: &str = "*Dec 23 10:00:00.123: %SYS-5-CONFIG_I: Configured from console by lab";

/// A console on a serial port that the test itself answers for, at its
/// prompt `r1#`.
async fn console() -> (VirtualDevice, SessionManager, SessionId, Shown) {
    let ports = VirtualSerialPorts::new();
    let console = ports.add("COM3", "USB Serial Port");
    let manager =
        SessionManager::with_serial_ports(known_hosts(), OutputOptions::default(), Arc::new(ports));
    let target = SerialTarget {
        port: "COM3".into(),
        parameters: SerialParameters::default(),
    };
    let (id, mut events) = manager.open(SessionTarget::Serial(target), SIZE);
    assert_eq!(next_state(&mut events).await, SessionState::Connecting);
    assert_eq!(next_state(&mut events).await, SessionState::Connected);
    console.send(b"r1#").unwrap();
    output_ending_with(&mut events, b"r1#").await;
    (console, manager, id, consume(events))
}

/// Sends `line` as line 1 of a paste; the console answers with `answer` and
/// nothing more. How a wait of 5 s ended, and what the console got after the
/// line.
async fn answered_with(line: &str, answer: &str) -> (LineWait, String) {
    let (console, manager, id, _shown) = console().await;
    let waits = PasteWaits::new();
    waits.begin(&manager, id, None).unwrap();
    send(&manager, id, line);
    console
        .received_ending_with(format!("{line}\r").as_bytes())
        .await;
    console.send(answer.as_bytes()).unwrap();
    let waited = waits
        .after_line(id, 1, line, Duration::ZERO, Duration::from_secs(5))
        .await;
    waits.end(id);
    (waited, typed_since(&console, &manager, id).await)
}

/// What the console got that no test has read yet.
async fn typed_since(console: &VirtualDevice, manager: &SessionManager, id: SessionId) -> String {
    manager.write(id, b"~".to_vec()).unwrap();
    let got = console.received_ending_with(b"~").await;
    String::from_utf8_lossy(got.strip_suffix(b"~").unwrap()).into_owned()
}

fn timed_out(waited: &LineWait) -> bool {
    matches!(waited, LineWait::TimedOut { .. })
}

#[tokio::test]
async fn a_paste_goes_on_though_a_log_message_follows_the_prompt() {
    let server = TestTelnetServer::start().await;
    let manager = SessionManager::new(known_hosts());
    let (id, mut events) = manager.open(SessionTarget::Telnet(server.target()), SIZE);
    assert_eq!(next_state(&mut events).await, SessionState::Connecting);
    assert_eq!(next_state(&mut events).await, SessionState::Connected);
    output_ending_with(&mut events, USERNAME_PROMPT).await;
    send(&manager, id, USERNAME);
    output_ending_with(&mut events, PASSWORD_PROMPT).await;
    send(&manager, id, PASSWORD);
    output_ending_with(&mut events, TELNET_PROMPT).await;
    let shown = consume(events);
    // Once a moment after the prompt, once in one piece with it.
    server.log_after("term", CONFIGURED);
    server.log_with("write memory", &format!("{CONFIGURED}\r\n"));

    let waits = PasteWaits::new();
    waits.begin(&manager, id, None).unwrap();
    for (index, line) in ["size", "term", "write memory", "size"].iter().enumerate() {
        send(&manager, id, line);
        let waited = waits
            .after_line(id, index + 1, line, Duration::ZERO, LONG)
            .await;
        assert_eq!(waited, LineWait::Ready, "{line}: {}", shown.text());
    }
    // Enter once after each message, and nowhere else.
    assert_eq!(
        server.lines(),
        ["size", "term", "", "write memory", "", "size"]
    );
}

#[tokio::test]
async fn a_changed_prompt_counts_only_when_a_log_message_follows_it() {
    // `end` changes the prompt: the log message says that it was one. A line
    // that only looks like a prompt is output of a device that may ask
    // something next.
    let changed = format!("end\r\nr1#\r\n{CONFIGURED}");
    let ((ended, at_end), (installed, at_install)) = tokio::join!(
        answered_with("end", &changed),
        answered_with("install", "install\r\n----->\r\nCopying\r\n"),
    );
    // The console shows nothing more, so both waits run out.
    assert!(timed_out(&ended), "{ended:?}");
    assert_eq!(at_end, "\r");
    assert!(timed_out(&installed), "{installed:?}");
    assert_eq!(at_install, "");
}

/// `reload`, answered with `answer`: no Enter.
async fn assert_no_enter(answer: &str) {
    let (waited, typed) = answered_with("reload", answer).await;
    assert!(timed_out(&waited), "{answer:?}: {waited:?}");
    assert_eq!(typed, "", "{answer:?}");
}

#[tokio::test]
async fn a_device_that_may_be_busy_or_asks_gets_no_enter() {
    // No prompt yet, only a log message: still at work.
    let busy = format!("reload\r\n{CONFIGURED}");
    // The question is on the line shown.
    let asks = format!("reload\r\nr1#\r\n{CONFIGURED}\r\nProceed with reload? [confirm]");
    // The prompt came before the line's echo: the line is still running.
    let before = format!("\r\n{CONFIGURED}\r\nr1#\r\n{CONFIGURED}\r\nreload\r\n");
    // It never showed the line, so whose prompt that is cannot be told.
    let unseen = format!("\r\nr1#\r\n{CONFIGURED}");
    tokio::join!(
        assert_no_enter(&busy),
        assert_no_enter(&asks),
        assert_no_enter(&before),
        assert_no_enter(&unseen),
    );
}

/// Two log messages between two lines, the prompt drawn again after each:
/// the prompt the device wrote past is not the second line's.
#[tokio::test]
async fn a_prompt_from_before_the_line_is_not_its_answer() {
    let (console, manager, id, _shown) = console().await;
    let waits = PasteWaits::new();
    waits.begin(&manager, id, None).unwrap();
    send(&manager, id, "one");
    console.received_ending_with(b"one\r").await;
    console.send(b"one\r\nr1#").unwrap();
    let wait = |line, text, secs| {
        waits.after_line(id, line, text, Duration::ZERO, Duration::from_secs(secs))
    };
    assert_eq!(wait(1, "one", 20).await, LineWait::Ready);
    let message = format!("\r\n{CONFIGURED}\r\nr1#");
    console.send(message.repeat(2).as_bytes()).unwrap();
    send(&manager, id, "reload");
    console.received_ending_with(b"reload\r").await;
    console.send(b"reload\r\n").unwrap();
    let waited = wait(2, "reload", 5).await;
    assert!(timed_out(&waited), "{waited:?}");
    assert_eq!(typed_since(&console, &manager, id).await, "");
}

/// `end`, whose prompt a log message hides, waited on for 9 s; after 1 s
/// `meanwhile` happens. How the wait ended, and what the console got.
async fn prompt_hidden<F: Future<Output = ()>>(
    meanwhile: impl FnOnce(Arc<VirtualDevice>, SessionManager, SessionId, PasteWaits) -> F,
) -> (LineWait, String) {
    let (console, manager, id, _shown) = console().await;
    let console = Arc::new(console);
    let waits = PasteWaits::new();
    waits.begin(&manager, id, None).unwrap();
    send(&manager, id, "end");
    console.received_ending_with(b"end\r").await;
    let hidden = format!("end\r\nr1#\r\n{CONFIGURED}");
    console.send(hidden.as_bytes()).unwrap();
    let (waited, ()) = tokio::join!(
        waits.after_line(id, 1, "end", Duration::ZERO, Duration::from_secs(9)),
        async {
            tokio::time::sleep(Duration::from_secs(1)).await;
            meanwhile(console.clone(), manager.clone(), id, waits.clone()).await;
        }
    );
    (waited, typed_since(&console, &manager, id).await)
}

/// The prompt that Enter brings back is hidden again.
#[tokio::test]
async fn enter_is_pressed_once_in_a_wait() {
    let (waited, typed) = prompt_hidden(|console, _, _, _| async move {
        console.received_ending_with(b"\r").await;
        let again = format!("\r\nr1#\r\n{CONFIGURED}");
        console.send(again.as_bytes()).unwrap();
    })
    .await;
    assert!(timed_out(&waited), "{waited:?}");
    assert_eq!(typed, "");
}

/// A script sent a line of its own at the hidden prompt: the device is busy
/// with that, and may ask something.
#[tokio::test]
async fn no_enter_is_pressed_behind_a_line_someone_else_sent() {
    let (waited, typed) = prompt_hidden(|console, manager, id, _| async move {
        send(&manager, id, "reload");
        console.received_ending_with(b"reload\r").await;
        console.send(b"reload\r\n").unwrap();
    })
    .await;
    assert!(timed_out(&waited), "{waited:?}");
    assert_eq!(typed, "");
}

/// The same with that line only half shown, right behind the message: Enter
/// would send it.
#[tokio::test]
async fn no_enter_is_pressed_behind_what_someone_else_types() {
    for typed_there in ["reload", " "] {
        let (waited, typed) = prompt_hidden(|console, _, _, _| async move {
            console.send(typed_there.as_bytes()).unwrap();
        })
        .await;
        assert!(timed_out(&waited), "{typed_there:?}: {waited:?}");
        assert_eq!(typed, "", "{typed_there:?}");
    }
}

#[tokio::test]
async fn no_enter_is_pressed_once_the_paste_is_over() {
    let (waited, typed) = prompt_hidden(|_, _, id, waits| async move {
        waits.end(id);
        tokio::time::sleep(Duration::from_secs(4)).await;
    })
    .await;
    assert_eq!(waited, LineWait::Cancelled);
    assert_eq!(typed, "");
}

/// Steps started meanwhile have the session: Enter could answer a question
/// of theirs.
#[tokio::test]
async fn no_enter_goes_between_the_steps_of_a_snippet() {
    let (console, manager, id, _shown) = console().await;
    let waits = PasteWaits::new();
    waits.begin(&manager, id, None).unwrap();
    send(&manager, id, "end");
    console.received_ending_with(b"end\r").await;
    manager.step_run_sessions().insert(id);
    console
        .send(format!("end\r\nr1#\r\n{CONFIGURED}\r\n").as_bytes())
        .unwrap();
    let waited = waits
        .after_line(id, 1, "end", Duration::ZERO, Duration::from_secs(5))
        .await;
    assert!(timed_out(&waited), "{waited:?}");
    assert_eq!(typed_since(&console, &manager, id).await, "");
}

/// A line of only the prompt's last character (#614): the prompt ends with
/// it, but is not its echo.
#[tokio::test]
async fn a_line_that_the_prompt_ends_with_does_not_stop_the_paste() {
    for (prompt, line) in [
        ("r1#", "#"),
        ("root@r1:~# ", "#"),
        ("r1>", ">"),
        ("$ ", "$"),
    ] {
        let (console, manager, id, _shown) = console().await;
        let waits = PasteWaits::new();
        waits.begin(&manager, id, None).unwrap();
        // First with the prompt not seen by the wait, then with it, then
        // where the line changed the prompt.
        for (index, prompt) in [prompt, prompt, "other#"].into_iter().enumerate() {
            send(&manager, id, line);
            console
                .received_ending_with(format!("{line}\r").as_bytes())
                .await;
            console
                .send(format!("{line}\r\n{prompt}").as_bytes())
                .unwrap();
            let waited = waits
                .after_line(id, index + 1, line, Duration::ZERO, LONG)
                .await;
            assert_eq!(waited, LineWait::Ready, "{line:?} at {prompt:?}");
        }
    }
}

/// A device that shows nothing of the line, only the prompt it was typed at
/// again.
#[tokio::test]
async fn a_prompt_shown_again_without_the_line_is_the_prompt() {
    let (console, manager, id, _shown) = console().await;
    let waits = PasteWaits::new();
    waits.begin(&manager, id, None).unwrap();
    for (index, (line, answer)) in [("one", "one\r\nr1#"), ("#", "\r\nr1#")].iter().enumerate() {
        send(&manager, id, line);
        console
            .received_ending_with(format!("{line}\r").as_bytes())
            .await;
        console.send(answer.as_bytes()).unwrap();
        let waited = waits
            .after_line(id, index + 1, line, Duration::ZERO, LONG)
            .await;
        assert_eq!(waited, LineWait::Ready, "{line:?}");
    }
}

/// The echo of such a line, not completed yet, is no prompt: not alone, nor
/// behind the prompt, nor after a log message, nor drawn a second time.
#[tokio::test]
async fn the_echo_of_a_line_that_the_prompt_ends_with_is_not_the_prompt() {
    let (console, manager, id, _shown) = console().await;
    let waits = PasteWaits::new();
    waits.begin(&manager, id, None).unwrap();
    let again = format!("#\r\n{CONFIGURED}\r\nr1# #");
    let logged = format!("\r\n{CONFIGURED}\r\n#");
    // The first with the prompt it is typed at not seen by the wait.
    for (index, echo) in ["#", "#", &logged, &again].into_iter().enumerate() {
        let line = index + 1;
        let wait =
            |secs| waits.after_line(id, line, "#", Duration::ZERO, Duration::from_secs(secs));
        send(&manager, id, "#");
        console.received_ending_with(b"#\r").await;
        console.send(echo.as_bytes()).unwrap();
        let waited = wait(1).await;
        assert!(timed_out(&waited), "{echo:?}: {waited:?}");
        // With a blank: the next echo, `r1# #`, ends like a prompt.
        console.send(b"\r\nr1# ").unwrap();
        assert_eq!(wait(20).await, LineWait::Ready, "after {echo:?}");
    }
}
