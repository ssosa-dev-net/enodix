//! Trials for #543 on throwaway computers, never merged.
mod support;
use enodix_core::workspace::{WatchOptions, Workspace, WorkspaceWatcher};
use std::path::PathBuf;
use std::sync::mpsc;
use std::time::{Duration, Instant};

/// TRY_SHARE: the share as this computer mounts it. TRY_BEHIND: the same
/// folder on the server's own disk, written without the mount knowing.
#[test]
#[ignore]
fn share() {
    let share = PathBuf::from(std::env::var("TRY_SHARE").unwrap());
    let behind = PathBuf::from(std::env::var("TRY_BEHIND").unwrap());
    let mut failed = false;
    let cases = [
        ("the system's notices alone", Duration::from_secs(3600), false),
        ("the app as it is", Duration::from_secs(60), false),
        ("the app, back at its window after 5 s", Duration::from_secs(3600), true),
    ];
    let threads: Vec<_> = cases
        .into_iter()
        .enumerate()
        .map(|(n, (what, every, look))| {
            let (root, other) = (share.join(format!("ws{n}")), behind.join(format!("ws{n}")));
            std::thread::spawn(move || {
                Workspace::open(&root).unwrap();
                let (send, changes) = mpsc::channel();
                let options = WatchOptions { compare_every: every, ..WatchOptions::default() };
                let watcher = WorkspaceWatcher::start(&root, options, move |c| {
                    let _ = send.send((Instant::now(), c));
                })
                .unwrap();
                std::thread::sleep(Duration::from_secs(5));
                while changes.try_recv().is_ok() {}
                std::fs::write(other.join("r1.yaml"), "address: 10.9.9.9 # by a colleague\n").unwrap();
                let wrote = Instant::now();
                if look {
                    std::thread::sleep(Duration::from_secs(5));
                    watcher.look_now();
                }
                let got = changes.recv_timeout(Duration::from_secs(if look { 20 } else { 130 }));
                let workspace = Workspace::open(&root).unwrap();
                let address = workspace
                    .host(&enodix_core::workspace::HostId::new("r1.yaml"))
                    .map(|h| h.address.clone());
                match &got {
                    Ok((at, c)) => println!("TRY {what}: noticed after {:.1} s, {:?}, now shows {address:?}", (*at - wrote).as_secs_f32(), c.files),
                    Err(_) => println!("TRY {what}: NOT noticed"),
                }
                (n, got.is_ok())
            })
        })
        .collect();
    for t in threads {
        let (n, noticed) = t.join().unwrap();
        failed |= n > 0 && !noticed;
    }
    assert!(!failed);
}

/// The real Windows OpenSSH agent (no key) and the real Pageant (two keys,
/// one of which logs in).
#[cfg(windows)]
#[tokio::test]
#[ignore]
async fn real_agents() {
    use enodix_core::session::*;
    use russh::keys::{agent::client::AgentClient, Algorithm, PrivateKey};
    use support::*;
    std::env::remove_var("SSH_AUTH_SOCK");
    let server = TestSshServer::start().await;
    let mut openssh = AgentClient::connect_named_pipe(r"\\.\pipe\openssh-ssh-agent").await.unwrap();
    println!("TRY OpenSSH agent holds {} keys", openssh.request_identities().await.unwrap().len());
    let mut pageant = AgentClient::connect_pageant().await.unwrap();
    pageant.add_identity(server.client_key(), &[]).await.unwrap();
    let other = PrivateKey::random(&mut rand::rng(), Algorithm::Ed25519).unwrap();
    pageant.add_identity(&other, &[]).await.unwrap();
    println!("TRY Pageant holds {} keys", pageant.request_identities().await.unwrap().len());
    drop((openssh, pageant));
    let manager = support::manager();
    for (what, auth) in [
        ("login by agent", SshAuth::Agent(SshAgent::System)),
        ("login by password", SshAuth::Password(PASSWORD.into())),
    ] {
        let target = SshTarget { username: USERNAME.into(), auth, agent_forwarding: true, ..server.target() };
        let options = OpenOptions { forward_agent_without_asking: true, ..OpenOptions::default() };
        let (id, mut events) = manager.open_with(SessionTarget::Ssh(target), TerminalSize { cols: 80, rows: 24 }, options);
        assert_eq!(next_state(&mut events).await, SessionState::Connecting);
        assert_eq!(next_state(&mut events).await, SessionState::Connected);
        output_ending_with(&mut events, PROMPT).await;
        manager.write(id, b"agent\r".to_vec()).unwrap();
        output_ending_with(&mut events, format!("{AGENT_KEYS}2\r\n").as_bytes()).await;
        println!("TRY {what}: the device reaches the agent with 2 keys (Pageant)");
        manager.close(id).unwrap();
    }
}
