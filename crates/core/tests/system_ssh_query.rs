//! What the system ssh tab asks the client before it starts it (#408):
//! `ssh -Q cipher|mac|kex|key`, which decides the outdated algorithms it
//! is allowed. A stand-in client (`support::ssh_client`) answers late,
//! never, or not at all for one list, and notes how often it was run.
//!
//! Since #413 the tab asks in its own session: it exists at once, says
//! what it waits for, and a close while it waits ends the questions and
//! starts nothing.

mod support;

use std::time::{Duration, Instant};

use enodix_core::known_hosts::KnownHosts;
use enodix_core::session::{
    ask_client_algorithms, ask_client_algorithms_within, legacy_options, system_ssh_target_asking,
    CloseReason, SessionEvent, SessionEvents, SessionId, SessionManager, SessionState,
    SessionTarget, SystemSshHost, TerminalSize, QUERY_LIMIT, TYPED_WHILE_ASKING,
    WAITING_FOR_CLIENT,
};
use support::next_state;
use support::ssh_client::{FakeSshClient, NEVER};
use tempfile::TempDir;

fn option<'a>(options: &'a [(&'static str, String)], name: &str) -> Option<&'a str> {
    options
        .iter()
        .find(|(option, _)| *option == name)
        .map(|(_, value)| value.as_str())
}

/// A client slow to start (an antivirus scanning it, a cold disk) answers
/// after the 10 s the tab used to give it: the answer is still taken, and
/// the outdated algorithms are passed.
#[tokio::test]
async fn a_client_that_answers_late_still_gives_its_algorithms() {
    assert!(QUERY_LIMIT >= Duration::from_secs(30));
    let folder = TempDir::new().unwrap();
    let client = FakeSshClient::answering_after(folder.path(), 12, None);
    let answer = ask_client_algorithms(Some(&client.program())).await;
    assert_eq!(answer.unasked, None);
    let options = legacy_options(&answer);
    assert_eq!(
        option(&options, "KexAlgorithms"),
        Some("+diffie-hellman-group14-sha1")
    );
    assert_eq!(option(&options, "Ciphers"), Some("+aes128-cbc"));
}

/// A client that never answers is given up on at the limit, with each list
/// missing and the reason in plain words; it is asked again next time.
#[tokio::test]
async fn a_client_that_never_answers_is_given_up_on_and_says_why() {
    let folder = TempDir::new().unwrap();
    let client = FakeSshClient::answering_after(folder.path(), NEVER, None);
    let started = Instant::now();
    let answer =
        ask_client_algorithms_within(Some(&client.program()), Duration::from_secs(2)).await;
    assert!(
        started.elapsed() < Duration::from_secs(20),
        "{:?}",
        started.elapsed()
    );
    assert_eq!(
        (&answer.cipher, &answer.mac, &answer.kex, &answer.key),
        (&None, &None, &None, &None)
    );
    assert!(legacy_options(&answer).is_empty());
    let why = answer.unasked.as_deref().unwrap();
    assert!(
        why.contains("ssh -Q kex did not answer within 2 s"),
        "{why}"
    );
    assert_eq!(client.runs(), 4);

    // Not kept: the next tab asks again (and gets it this time).
    client.replace(0, None, "");
    let again =
        ask_client_algorithms_within(Some(&client.program()), Duration::from_secs(20)).await;
    assert_eq!(again.unasked, None);
    assert!(again.kex.is_some());
}

/// A whole answer is kept for the run: the next tab does not run the client
/// again, until the client's file changes or another client is found.
#[tokio::test]
async fn a_whole_answer_is_kept_until_the_client_changes() {
    let folder = TempDir::new().unwrap();
    let client = FakeSshClient::answering_after(folder.path(), 0, None);
    let first = ask_client_algorithms(Some(&client.program())).await;
    assert_eq!(first.unasked, None);
    assert_eq!(client.runs(), 4);
    let second = ask_client_algorithms(Some(&client.program())).await;
    assert_eq!(second, first);
    assert_eq!(client.runs(), 4, "the kept answer was not used");

    // Replaced in place (an upgrade): asked again.
    client.replace(0, None, "upgraded");
    let third = ask_client_algorithms(Some(&client.program())).await;
    assert_eq!(third.unasked, None);
    assert_eq!(client.runs(), 8);

    // Another client at another path: asked, whatever was kept for the first.
    let elsewhere = TempDir::new().unwrap();
    let other = FakeSshClient::answering_after(elsewhere.path(), 0, None);
    ask_client_algorithms(Some(&other.program())).await;
    assert_eq!(other.runs(), 4);
    assert_eq!(client.runs(), 8);
}

/// A list the client could not give leaves only its option out, says which
/// and why, and the answer is not kept.
#[tokio::test]
async fn a_failed_list_is_said_and_not_kept() {
    let folder = TempDir::new().unwrap();
    let client = FakeSshClient::answering_after(folder.path(), 0, Some("kex"));
    let answer = ask_client_algorithms(Some(&client.program())).await;
    assert_eq!(answer.kex, None);
    assert!(answer.cipher.is_some());
    let why = answer.unasked.as_deref().unwrap();
    assert!(why.starts_with("ssh -Q kex failed"), "{why}");
    let options = legacy_options(&answer);
    assert_eq!(option(&options, "KexAlgorithms"), None);
    assert_eq!(option(&options, "Ciphers"), Some("+aes128-cbc"));
    ask_client_algorithms(Some(&client.program())).await;
    assert_eq!(client.runs(), 8);
}

const SIZE: TerminalSize = TerminalSize {
    cols: 120,
    rows: 30,
};

/// A system ssh tab whose session asks `client` what it knows when it
/// starts, as the app opens it (#413), with its first state read.
fn open_asking(
    client: &FakeSshClient,
    data: &TempDir,
) -> (SessionManager, SessionId, SessionEvents) {
    let manager = SessionManager::new(KnownHosts::in_data_folder(data.path()));
    let host = SystemSshHost {
        host: "127.0.0.1".into(),
        port: 1,
        username: Some("admin".into()),
        identity_file: None,
        agent_key: None,
        jumps: None,
    };
    let target = system_ssh_target_asking(Some(&client.program()), &host, Vec::new());
    let (id, events) = manager.open(SessionTarget::SystemSsh(target), SIZE);
    (manager, id, events)
}

/// The first event that is not output (acknowledged on the way).
async fn next_event(events: &mut SessionEvents) -> SessionEvent {
    tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            match events.next().await.expect("the session's events ended") {
                SessionEvent::Output(bytes) => events.acknowledge(bytes.len()),
                other => return other,
            }
        }
    })
    .await
    .expect("no event within 10 s")
}

/// What the tab showed until it closed: its output, answering the cursor
/// position request ConPTY makes before it runs the client (Windows), and
/// each [`SessionEvent::Waiting`] with how much output came before it.
struct Shown {
    text: String,
    waits: Vec<(Option<String>, usize)>,
}

async fn output_until_closed(
    manager: &SessionManager,
    id: SessionId,
    events: &mut SessionEvents,
) -> Shown {
    let mut output = Vec::new();
    let mut waits = Vec::new();
    let mut answered = 0;
    tokio::time::timeout(Duration::from_secs(60), async {
        loop {
            match events.next().await.expect("the session's events ended") {
                SessionEvent::Output(bytes) => {
                    events.acknowledge(bytes.len());
                    output.extend_from_slice(&bytes);
                    let asked = output.windows(4).filter(|part| *part == b"\x1b[6n").count();
                    while answered < asked {
                        manager.write(id, b"\x1b[1;1R".to_vec()).unwrap();
                        answered += 1;
                    }
                }
                SessionEvent::Waiting(what) => waits.push((what, output.len())),
                SessionEvent::State(SessionState::Closed(_)) => return,
                _ => {}
            }
        }
    })
    .await
    .unwrap_or_else(|_| panic!("still open: {}", String::from_utf8_lossy(&output)));
    Shown {
        text: String::from_utf8_lossy(&output).into_owned(),
        waits,
    }
}

/// Waits until `done` holds, for at most `bound`.
async fn until(bound: Duration, done: impl Fn() -> bool) -> bool {
    let started = Instant::now();
    while started.elapsed() < bound {
        if done() {
            return true;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    done()
}

/// #413: a client slow to answer no longer holds the tab back. The tab
/// is there at once, connecting, and says what it waits for; closing it
/// meanwhile ends the questions (no client gets past its wait) and never
/// starts the client for a session.
#[tokio::test]
async fn a_slow_client_is_waited_for_in_the_tab_and_a_close_starts_nothing() {
    let folder = TempDir::new().unwrap();
    let client = FakeSshClient::answering_after(folder.path(), 4, None);
    let data = TempDir::new().unwrap();
    let started = Instant::now();
    let (manager, id, mut events) = open_asking(&client, &data);
    assert_eq!(next_state(&mut events).await, SessionState::Connecting);
    match next_event(&mut events).await {
        SessionEvent::Waiting(what) => assert_eq!(what.as_deref(), Some(WAITING_FOR_CLIENT)),
        other => panic!("expected what the tab waits for, got {other:?}"),
    }
    assert!(
        started.elapsed() < Duration::from_secs(3),
        "the tab waited for the client before saying so: {:?}",
        started.elapsed()
    );
    // All four questions under way, none answered yet.
    assert!(
        until(Duration::from_secs(3), || client.runs() == 4).await,
        "{} runs",
        client.runs()
    );
    // Typing meanwhile is said, once, not to be sent.
    manager.write(id, b"show version\r".to_vec()).unwrap();
    manager.write(id, b"x".to_vec()).unwrap();
    manager.close(id).unwrap();
    let mut text = String::new();
    let closed = tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            match events.next().await.expect("the session's events ended") {
                SessionEvent::Output(bytes) => {
                    events.acknowledge(bytes.len());
                    text.push_str(&String::from_utf8_lossy(&bytes));
                }
                SessionEvent::State(state) => return state,
                other => panic!("expected output or the end, got {other:?}"),
            }
        }
    })
    .await
    .expect("not closed within 10 s");
    assert_eq!(closed, SessionState::Closed(CloseReason::ClosedLocally));
    assert_eq!(text.matches(TYPED_WHILE_ASKING).count(), 1, "{text}");
    // Well past the client's wait: had it been left running, it would
    // have answered by now.
    tokio::time::sleep(Duration::from_secs(7)).await;
    assert_eq!(client.answered(), 0, "a question ran on after the close");
    assert!(!client.started_for_a_session());
    assert_eq!(client.runs(), 4);
}

/// Once the client has answered, the tab goes on and starts it, with no
/// notice: everything was asked.
#[tokio::test]
async fn once_the_client_answers_the_tab_starts_it() {
    let folder = TempDir::new().unwrap();
    let client = FakeSshClient::answering_after(folder.path(), 1, None);
    let data = TempDir::new().unwrap();
    let (manager, id, mut events) = open_asking(&client, &data);
    let shown = output_until_closed(&manager, id, &mut events).await;
    let text = &shown.text;
    assert!(client.started_for_a_session(), "{text}");
    assert!(!text.contains("could not ask ssh"), "{text}");
    // Said while asked, and no longer once answered: before anything else
    // (a key fetch, a host-key question, the client) shows.
    assert_eq!(
        shown.waits,
        [(Some(WAITING_FOR_CLIENT.to_owned()), 0), (None, 0)],
        "{text}"
    );
}

/// A client whose answer is kept from an earlier tab is not asked again,
/// and the tab never says it is asking.
#[tokio::test]
async fn a_kept_answer_is_not_waited_for() {
    let folder = TempDir::new().unwrap();
    let client = FakeSshClient::answering_after(folder.path(), 0, None);
    assert_eq!(
        ask_client_algorithms(Some(&client.program())).await.unasked,
        None
    );
    assert_eq!(client.runs(), 4);
    let data = TempDir::new().unwrap();
    let (manager, id, mut events) = open_asking(&client, &data);
    let shown = output_until_closed(&manager, id, &mut events).await;
    assert!(client.started_for_a_session(), "{}", shown.text);
    assert_eq!(shown.waits, [], "{}", shown.text);
}

/// A list the client could not give is still said in the tab (#408), now
/// after the wait it showed.
#[tokio::test]
async fn a_list_asked_in_the_tab_that_failed_is_said_there() {
    let folder = TempDir::new().unwrap();
    let client = FakeSshClient::answering_after(folder.path(), 0, Some("kex"));
    let data = TempDir::new().unwrap();
    let (manager, id, mut events) = open_asking(&client, &data);
    let text = output_until_closed(&manager, id, &mut events).await.text;
    assert!(
        text.contains("could not ask ssh which algorithms it supports: ssh -Q kex failed"),
        "{text}"
    );
    assert!(client.started_for_a_session(), "{text}");
}
