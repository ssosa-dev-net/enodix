//! What a test of port forwards waits for and reads: the forward questions,
//! the session logged in with the forwards it reported, the port a forward
//! listens on, and the first line a service behind it sends.

use std::time::Duration;

use enodix_core::session::{
    ForwardState, ForwardStatus, RemoteForwardQuestion, SessionEvent, SessionEvents, SessionId,
    SessionManager, SessionState,
};
use tokio::io::AsyncReadExt;
use tokio::net::TcpStream;

use super::{next_state, PROMPT, WAIT};

/// Waits for the first question, asked once the session starts connecting.
pub async fn first_question(events: &mut SessionEvents) -> RemoteForwardQuestion {
    assert_eq!(next_state(events).await, SessionState::Connecting);
    next_question(events).await
}

/// Waits for the next forward question.
pub async fn next_question(events: &mut SessionEvents) -> RemoteForwardQuestion {
    match tokio::time::timeout(WAIT, events.next()).await {
        Ok(Some(SessionEvent::RemoteForward(question))) => question,
        other => panic!("expected a forward question, got {other:?}"),
    }
}

/// Waits until the session shows its prompt and the device has answered for
/// each remote forward, failing on any question on the way; the forwards it
/// reported last, if any.
pub async fn logged_in(events: &mut SessionEvents) -> Option<Vec<ForwardStatus>> {
    let mut forwards: Option<Vec<ForwardStatus>> = None;
    let mut connected = false;
    let mut output = Vec::new();
    let waited = tokio::time::timeout(WAIT, async {
        while !connected || !output.ends_with(PROMPT) || forwards.iter().flatten().any(is_waiting) {
            match events.next().await {
                Some(SessionEvent::Forwards(now)) => forwards = Some(now),
                Some(SessionEvent::State(SessionState::Connected)) => connected = true,
                Some(SessionEvent::State(SessionState::Connecting)) => {}
                Some(SessionEvent::Output(bytes)) => {
                    events.acknowledge(bytes.len());
                    output.extend_from_slice(&bytes);
                }
                Some(SessionEvent::Algorithms(_)) => {}
                other => panic!("expected the session to connect, got {other:?}"),
            }
        }
    })
    .await;
    assert!(
        waited.is_ok(),
        "timed out waiting for the session to connect (connected: {connected}, forwards: \
         {forwards:?}, output: {:?})",
        String::from_utf8_lossy(&output)
    );
    forwards
}

/// Whether the device has yet to answer for this remote forward.
pub fn is_waiting(status: &ForwardStatus) -> bool {
    status.state == ForwardState::Waiting
}

/// The port the forward `name` of session `id` listens on, waiting for it.
pub async fn listening_port(manager: &SessionManager, id: SessionId, name: &str) -> u16 {
    tokio::time::timeout(WAIT, async {
        loop {
            let found = manager
                .forwards(id)
                .unwrap()
                .into_iter()
                .find(|status| status.name == name);
            if let Some(ForwardStatus {
                state: ForwardState::Listening { port, .. },
                ..
            }) = found
            {
                return port;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .unwrap_or_else(|_| panic!("{name} never listened: {:?}", manager.forwards(id)))
}

/// The first line a connection to `port` of the loopback address reads.
pub async fn banner(port: u16) -> String {
    let mut socket = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
    let mut line = Vec::new();
    let mut byte = [0u8; 1];
    tokio::time::timeout(WAIT, async {
        while socket.read(&mut byte).await.unwrap() == 1 {
            if byte[0] == b'\n' {
                break;
            }
            line.push(byte[0]);
        }
    })
    .await
    .expect("timed out reading the banner");
    String::from_utf8(line).unwrap()
}
