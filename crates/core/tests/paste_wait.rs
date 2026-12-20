//! A paste that waits for the device's prompt between its lines (#115),
//! through the public API as the window uses it: each line is written, then
//! the core is asked to wait until the device shows its prompt again.

mod support;

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use enodix_core::paste::{LineWait, PasteWaits};
use enodix_core::session::{
    SessionEvent, SessionEvents, SessionId, SessionManager, SessionState, SessionTarget,
    TerminalSize,
};
use support::{
    device_prompt, known_hosts, next_state, output_ending_with, TestSshServer, HALT_REST,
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
