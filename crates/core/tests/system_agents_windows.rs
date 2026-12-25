//! Windows, where the system's agent (`SshAgent::System`) is two: the
//! Windows OpenSSH agent, then Pageant. A session that forwards it forwards
//! the one whose key logged in, and never an empty one while the other holds
//! keys (#543). Both are test agents standing where the real ones listen; if
//! either is running, its address is taken and the test is skipped, so the
//! user's own agents are never reached. It is the one test of this binary:
//! changing the environment while other tests run would be a race.

#![cfg(windows)]

mod support;

use std::path::PathBuf;

use enodix_core::session::{
    OpenOptions, SessionManager, SessionState, SessionTarget, SshAgent, SshAuth, SshTarget,
    TerminalSize,
};
use russh::keys::{Algorithm, PrivateKey};
use support::agent::TestAgent;
use support::{
    next_state, output_ending_with, TestSshServer, AGENT_KEYS, PASSWORD, PROMPT, USERNAME,
};

const SIZE: TerminalSize = TerminalSize { cols: 80, rows: 24 };

fn random_key() -> PrivateKey {
    PrivateKey::random(&mut rand::rng(), Algorithm::Ed25519).unwrap()
}

async fn openssh_agent(keys: &[PrivateKey]) -> Option<TestAgent> {
    TestAgent::start_at(PathBuf::from(r"\\.\pipe\openssh-ssh-agent"), keys).await
}

/// Once the session is over the app lets go of `agent`: a named pipe has no
/// "nothing more to come", so the agent cannot be the one to hang up.
async fn is_let_go(agent: &TestAgent) {
    for _ in 0..200 {
        if agent.clients() == 0 {
            return;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    panic!(
        "{} connections to the agent are still open",
        agent.clients()
    );
}

/// Logs in with `auth`, forwarding the agent: the one the device reaches
/// must hold `keys` keys.
async fn the_device_reaches(
    manager: &SessionManager,
    server: &TestSshServer,
    auth: SshAuth,
    keys: usize,
) {
    let target = SshTarget {
        username: USERNAME.into(),
        auth,
        agent_forwarding: true,
        ..server.target()
    };
    let options = OpenOptions {
        forward_agent_without_asking: true,
        ..OpenOptions::default()
    };
    let (id, mut events) = manager.open_with(SessionTarget::Ssh(target), SIZE, options);
    assert_eq!(next_state(&mut events).await, SessionState::Connecting);
    assert_eq!(next_state(&mut events).await, SessionState::Connected);
    output_ending_with(&mut events, PROMPT).await;
    manager.write(id, b"agent\r".to_vec()).unwrap();
    let answer = format!("{AGENT_KEYS}{keys}\r\n");
    output_ending_with(&mut events, answer.as_bytes()).await;
    manager.close(id).unwrap();
}

#[tokio::test]
async fn the_agent_forwarded_is_the_one_that_logged_in() {
    std::env::remove_var("SSH_AUTH_SOCK");
    let server = TestSshServer::start().await;
    let manager = support::manager();
    let system = || SshAuth::Agent(SshAgent::System);
    let one_key = [random_key()];
    let (Some(openssh), Some(pageant)) = (
        openssh_agent(&one_key).await,
        TestAgent::start_as_pageant(&[server.client_key().clone(), random_key()]).await,
    ) else {
        eprintln!("skipped: an agent is running, and the test does not use the user's");
        return;
    };

    // The OpenSSH agent's one key is refused, one of Pageant's two logs in.
    the_device_reaches(&manager, &server, system(), 2).await;

    // A login with no agent: the first that holds a key.
    let password = || SshAuth::Password(PASSWORD.into());
    the_device_reaches(&manager, &server, password(), 1).await;

    is_let_go(&openssh).await;
    is_let_go(&pageant).await;

    // The issue's case: the OpenSSH agent runs with no key.
    drop(openssh);
    let mut empty = None;
    for _ in 0..100 {
        empty = openssh_agent(&[]).await;
        if empty.is_some() {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    let _empty = empty.expect("the pipe is free again");
    for auth in [system(), password()] {
        the_device_reaches(&manager, &server, auth, 2).await;
    }
}
