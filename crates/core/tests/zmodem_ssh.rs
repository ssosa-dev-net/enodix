//! ZMODEM over an SSH session (#135): `sz` and `rz` run in the test
//! server's shell (a device of `support::zmodem` the channel is relayed
//! to), offered, then received and sent, and the shell's prompt back
//! after; telnet sessions and the other protocols over SSH are refused.

mod support;

use std::fs;
use std::time::Duration;

use enodix_core::session::{
    ModemProtocol, ReceiveLimits, SessionEvent, SessionEvents, SessionId, SessionManager,
    SessionState, SessionTarget, TerminalSize, TransferAction, TransferDirection, TransferError,
    TransferQuestion, TransferRequest, TransferState, TransferStatus, TransferTimeouts,
};
use support::zmodem::ZEnded;
use support::{next_state, output_ending_with, TestSshServer, PROMPT, WAIT};

const SIZE: TerminalSize = TerminalSize { cols: 80, rows: 24 };

async fn open_shell(
    manager: &SessionManager,
    server: &TestSshServer,
) -> (SessionId, SessionEvents) {
    let (id, mut events) = manager.open(SessionTarget::Ssh(server.target()), SIZE);
    assert_eq!(next_state(&mut events).await, SessionState::Connecting);
    assert_eq!(next_state(&mut events).await, SessionState::Connected);
    output_ending_with(&mut events, PROMPT).await;
    (id, events)
}

async fn offered(events: &mut SessionEvents) -> TransferDirection {
    tokio::time::timeout(WAIT, async {
        loop {
            match events.next().await {
                Some(SessionEvent::ZmodemOffer(direction)) => return direction,
                Some(SessionEvent::Output(bytes)) => events.acknowledge(bytes.len()),
                Some(_) => {}
                None => panic!("the session ended"),
            }
        }
    })
    .await
    .expect("no offer")
}

async fn until_ended(events: &mut SessionEvents) -> TransferStatus {
    tokio::time::timeout(WAIT * 3, async {
        loop {
            match events.next().await {
                Some(SessionEvent::Transfer(status)) if status.state.ended() => return status,
                Some(SessionEvent::Output(bytes)) => events.acknowledge(bytes.len()),
                Some(_) => {}
                None => panic!("the session ended"),
            }
        }
    })
    .await
    .expect("the transfer did not end in time")
}

fn request(action: TransferAction) -> TransferRequest {
    TransferRequest {
        protocol: ModemProtocol::Zmodem,
        action,
        timeouts: TransferTimeouts::default(),
        resume: false,
        limits: ReceiveLimits::default(),
    }
}

async fn seen_once(server: &TestSshServer) -> Vec<support::zmodem::ZSeen> {
    tokio::time::timeout(WAIT, async {
        loop {
            let seen = server.quirks().zmodem_seen();
            if !seen.is_empty() {
                return seen;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("the device did not end")
}

#[tokio::test]
async fn receives_what_sz_sends_once_the_user_says_yes() {
    let server = TestSshServer::start().await;
    let manager = support::manager();
    let (id, mut events) = open_shell(&manager, &server).await;
    let folder = tempfile::tempdir().unwrap();

    manager
        .write(id, b"sz config.txt 50000\r".to_vec())
        .unwrap();
    assert_eq!(offered(&mut events).await, TransferDirection::Receive);
    // Nothing is written before the user starts it.
    assert_eq!(fs::read_dir(folder.path()).unwrap().count(), 0);
    manager
        .start_transfer(id, request(TransferAction::Receive(folder.path().into())))
        .await
        .unwrap();
    let status = until_ended(&mut events).await;
    assert_eq!(status.state, TransferState::Done, "{status:?}");
    let expected: Vec<u8> = (0..50_000).map(|index| (index * 13 % 256) as u8).collect();
    assert_eq!(
        fs::read(folder.path().join("config.txt")).unwrap(),
        expected
    );
    // The shell is back.
    output_ending_with(&mut events, PROMPT).await;
    assert_eq!(seen_once(&server).await[0].ended, ZEnded::Done(Vec::new()));
}

/// A file larger than the receive's total waits for the user's answer
/// over SSH too (#351): yes takes it.
#[tokio::test]
async fn a_file_past_the_total_waits_for_the_users_yes() {
    let server = TestSshServer::start().await;
    let manager = support::manager();
    let (id, mut events) = open_shell(&manager, &server).await;
    let folder = tempfile::tempdir().unwrap();

    manager
        .write(id, b"sz config.txt 50000\r".to_vec())
        .unwrap();
    offered(&mut events).await;
    let request = TransferRequest {
        limits: ReceiveLimits {
            bytes: 10_000,
            ..ReceiveLimits::default()
        },
        ..request(TransferAction::Receive(folder.path().into()))
    };
    manager.start_transfer(id, request).await.unwrap();
    let asked = tokio::time::timeout(WAIT, async {
        loop {
            match events.next().await {
                Some(SessionEvent::Transfer(status)) if status.question.is_some() => return status,
                Some(SessionEvent::Output(bytes)) => events.acknowledge(bytes.len()),
                Some(_) => {}
                None => panic!("the session ended"),
            }
        }
    })
    .await
    .expect("nothing was asked");
    assert_eq!(
        asked.question,
        Some(TransferQuestion::Larger {
            id: asked.question.as_ref().unwrap().id(),
            file: "config.txt".into(),
            size: Some(50_000),
            left: 10_000
        })
    );
    assert_eq!(fs::read_dir(folder.path()).unwrap().count(), 0);
    manager
        .answer_transfer(id, asked.question.as_ref().unwrap().id(), true)
        .unwrap();
    let status = until_ended(&mut events).await;
    assert_eq!(status.state, TransferState::Done, "{status:?}");
    assert_eq!(
        fs::metadata(folder.path().join("config.txt"))
            .unwrap()
            .len(),
        50_000
    );
    output_ending_with(&mut events, PROMPT).await;
}

#[tokio::test]
async fn sends_to_rz_and_a_refused_offer_stops_the_device() {
    let server = TestSshServer::start().await;
    let manager = support::manager();
    let (id, mut events) = open_shell(&manager, &server).await;
    let folder = tempfile::tempdir().unwrap();
    let file = folder.path().join("image.bin");
    let data: Vec<u8> = (0..70_000u32)
        .map(|index| (index * 31 % 256) as u8)
        .collect();
    fs::write(&file, &data).unwrap();

    manager.write(id, b"rz\r".to_vec()).unwrap();
    assert_eq!(offered(&mut events).await, TransferDirection::Send);
    // Typing meanwhile waits for the transfer.
    manager
        .start_transfer(id, request(TransferAction::Send(vec![file])))
        .await
        .unwrap();
    let status = until_ended(&mut events).await;
    assert_eq!(status.state, TransferState::Done, "{status:?}");
    output_ending_with(&mut events, PROMPT).await;
    assert_eq!(
        seen_once(&server).await[0].ended,
        ZEnded::Done(vec![("image.bin".into(), data)])
    );

    // An `sz` turned down: the device is cancelled and the prompt returns.
    manager.write(id, b"sz\r".to_vec()).unwrap();
    assert_eq!(offered(&mut events).await, TransferDirection::Receive);
    manager.refuse_zmodem(id).unwrap();
    output_ending_with(&mut events, PROMPT).await;
    let seen = server.quirks().zmodem_seen();
    assert_eq!(seen.len(), 2);
    assert_eq!(seen[1].ended, ZEnded::CancelledBySession);
}

/// A hostile `rz` floods the channel with requests for the same window,
/// each acknowledged: the session reads it only as fast as it sends, so it
/// holds little, and the transfer fails as the same data is asked for
/// again and again; what it sent in all is a few windows.
#[tokio::test]
async fn a_flooding_rz_cannot_make_the_session_queue_without_end() {
    let server = TestSshServer::start().await;
    let manager = support::manager();
    let (id, mut events) = open_shell(&manager, &server).await;
    let folder = tempfile::tempdir().unwrap();
    let file = folder.path().join("image.bin");
    fs::write(&file, vec![0x55; 70_000]).unwrap();

    manager.write(id, b"rzflood 20000\r".to_vec()).unwrap();
    assert_eq!(offered(&mut events).await, TransferDirection::Send);
    manager
        .start_transfer(id, request(TransferAction::Send(vec![file])))
        .await
        .unwrap();
    let status = until_ended(&mut events).await;
    assert!(
        matches!(status.state, TransferState::Failed { .. }),
        "{status:?}"
    );
    // The rest of the flood reaches the terminal; then the prompt.
    output_ending_with(&mut events, PROMPT).await;
    let seen = seen_once(&server).await;
    assert!(
        seen[0].received < 256 * 1024,
        "the session sent {} bytes",
        seen[0].received
    );
}

#[tokio::test]
async fn only_zmodem_runs_over_ssh() {
    let server = TestSshServer::start().await;
    let manager = support::manager();
    let (id, _events) = open_shell(&manager, &server).await;
    let folder = tempfile::tempdir().unwrap();
    let refused = manager
        .start_transfer(
            id,
            TransferRequest {
                protocol: ModemProtocol::Ymodem,
                ..request(TransferAction::Receive(folder.path().into()))
            },
        )
        .await;
    assert_eq!(refused, Err(TransferError::Unsupported));
}
