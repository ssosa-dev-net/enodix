//! RSA login keys that can sign only with SHA-1, as the server does not say
//! that it accepts SHA-2 (#497): every such login still works, and the user
//! is told that a coming release refuses it unless Legacy crypto is on. (What
//! a policy adds is in `policy_enforcement.rs`.)

mod support;

use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use enodix_core::credentials::{CredentialProfile, ProfileAuth, Profiles};
use enodix_core::files::{FileConnection, OpeningEvent};
use enodix_core::job::results::RunStore;
use enodix_core::job::{HostState, JobEvent, JobStep};
use enodix_core::logging::LogFolder;
use enodix_core::session::{
    CloseReason, NegotiatedAlgorithms, SessionEvent, SessionManager, SessionState, SessionTarget,
    Sha1Login, SshAgent, SshAuth, SshTarget, TerminalSize,
};
use enodix_core::tunnel::{self, TunnelOptions, TunnelState, Tunnels};
use enodix_core::workspace::HostId;
use russh::keys::{load_secret_key, Algorithm, PrivateKey};
use russh::{kex, Preferred};
use support::agent::TestAgent;
use support::jobs::{approved, folder, run, snippet, Lab};
use support::telnet::{TestTelnetServer, ENABLE_SECRET, USERNAME_PROMPT};
use support::{
    known_hosts, manager, rsa_client_key, rsa_stranger_key, TestSshServer, PROMPT, USERNAME, WAIT,
};

const SIZE: TerminalSize = TerminalSize { cols: 80, rows: 24 };
const WARNING: &str = "did not say that it accepts SHA-2 signatures";

/// Modern but for this: it says that it takes no RSA key with SHA-2.
fn no_sha2() -> Preferred {
    Preferred {
        kex: vec![kex::CURVE25519].into(),
        key: vec![Algorithm::Ed25519].into(),
        ..Preferred::default()
    }
}

fn rsa() -> PrivateKey {
    load_secret_key(rsa_client_key(), None).unwrap()
}

async fn server_without_sha2() -> TestSshServer {
    let server = TestSshServer::start_with_algorithms(no_sha2()).await;
    server.quirks().authorize(rsa().public_key());
    server
}

fn key_file(key_file: PathBuf) -> SshAuth {
    SshAuth::PrivateKey {
        owner: None,
        key_file,
        passphrase: None,
    }
}

fn target(server: &TestSshServer, auth: SshAuth, legacy_crypto: bool) -> SshTarget {
    SshTarget {
        auth,
        legacy_crypto,
        ..support::target_at("127.0.0.1", server.port())
    }
}

/// Opens a session, which must connect: what its connections agreed on, and
/// what its terminal shows up to the first prompt.
async fn connects(
    manager: &SessionManager,
    target: SshTarget,
) -> (Vec<NegotiatedAlgorithms>, String) {
    let (_id, mut events) = manager.open(SessionTarget::Ssh(target), SIZE);
    let mut agreed = Vec::new();
    let mut shown = Vec::new();
    tokio::time::timeout(WAIT, async {
        while !shown.ends_with(PROMPT) {
            match events.next().await.expect("the session goes on") {
                SessionEvent::Output(bytes) => {
                    events.acknowledge(bytes.len());
                    shown.extend(bytes);
                }
                SessionEvent::Algorithms(algorithms) => agreed = algorithms,
                SessionEvent::State(SessionState::Closed(reason)) => panic!("closed: {reason:?}"),
                _ => {}
            }
        }
    })
    .await
    .expect("connected in time");
    (agreed, String::from_utf8(shown).unwrap())
}

#[tokio::test]
async fn a_key_file_that_signs_with_sha1_logs_in_and_the_user_is_warned() {
    let server = server_without_sha2().await;

    let (agreed, shown) = connects(
        &manager(),
        target(&server, key_file(rsa_client_key()), false),
    )
    .await;

    assert_eq!(server.quirks().signatures(), ["ssh-rsa"]);
    assert_eq!(agreed[0].sha1_login, Some(Sha1Login::NeedsLegacyCrypto));
    assert!(agreed[0].legacy.is_empty(), "{agreed:?}");
    assert!(shown.contains(&format!("this device {WARNING}")), "{shown}");
    assert!(
        shown.contains("will refuse this login unless Legacy crypto is on"),
        "{shown}"
    );
    assert_eq!(shown.matches(WARNING).count(), 1, "{shown}");
}

#[tokio::test]
async fn so_does_a_key_in_an_agent() {
    let server = server_without_sha2().await;
    let agent = TestAgent::start(&[rsa()]).await;
    let auth = SshAuth::Agent(SshAgent::At(agent.path().to_path_buf()));

    let (agreed, shown) = connects(&manager(), target(&server, auth, false)).await;

    assert_eq!(server.quirks().signatures(), ["ssh-rsa"]);
    assert_eq!(agreed[0].sha1_login, Some(Sha1Login::NeedsLegacyCrypto));
    assert!(shown.contains(WARNING), "{shown}");
}

/// It goes on working, so there is nothing to do; the header still lists it.
#[tokio::test]
async fn with_legacy_crypto_on_nothing_is_said() {
    let server = server_without_sha2().await;

    let (agreed, shown) = connects(
        &manager(),
        target(&server, key_file(rsa_client_key()), true),
    )
    .await;

    assert_eq!(server.quirks().signatures(), ["ssh-rsa"]);
    assert_eq!(agreed[0].sha1_login, Some(Sha1Login::Allowed));
    assert!(!shown.contains("SHA-"), "{shown}");
}

#[tokio::test]
async fn an_rsa_key_that_signs_with_sha2_is_no_news() {
    let server = TestSshServer::start().await;

    let (agreed, shown) = connects(
        &manager(),
        target(&server, key_file(rsa_client_key()), false),
    )
    .await;

    assert_eq!(server.quirks().signatures(), ["rsa-sha2-512"]);
    assert_eq!(agreed[0].sha1_login, None);
    assert!(!shown.contains("SHA-"), "{shown}");
}

/// The coming release leaves out the RSA key, and this login goes on as it
/// is: only the key that logs in counts.
#[tokio::test]
async fn an_rsa_key_refused_before_another_logs_in_is_no_news() {
    let server = TestSshServer::start_with_algorithms(no_sha2()).await;
    let stranger = load_secret_key(rsa_stranger_key(), None).unwrap();
    let agent = TestAgent::start_with_sha1_rsa_before(stranger, server.client_key().clone()).await;
    let auth = SshAuth::Agent(SshAgent::At(agent.path().to_path_buf()));

    let (agreed, shown) = connects(&manager(), target(&server, auth, false)).await;

    assert_eq!(server.quirks().signatures(), ["ssh-rsa", "ssh-ed25519"]);
    assert_eq!(agreed[0].sha1_login, None);
    assert!(!shown.contains("SHA-"), "{shown}");
}

fn rsa_profile() -> CredentialProfile {
    CredentialProfile {
        name: "rsa".into(),
        username: USERNAME.into(),
        auth: ProfileAuth::PrivateKey {
            key_file: rsa_client_key(),
            passphrase: None,
        },
        enable_secret: None,
    }
}

/// A router behind a bastion that takes the RSA key with SHA-1 only.
async fn behind_a_bastion() -> (Lab, [TestSshServer; 2]) {
    let bastion = server_without_sha2().await;
    let router = TestSshServer::start_device("r1").await;
    let lab = Lab::new(&[
        (
            "bastion.yaml",
            support::jobs::host(&bastion, "ios", "credential_profile: rsa\n"),
        ),
        (
            "Site/r1.yaml",
            support::jobs::host(&router, "ios", "jump_host: bastion.yaml\n"),
        ),
        ("_snippets.yaml", "Size: size\n".into()),
    ]);
    lab.put(rsa_profile());
    (lab, [bastion, router])
}

/// The jump host is named, and also to a session that goes over its
/// connection later; the device behind it is not.
#[tokio::test]
async fn a_jump_host_is_warned_about_by_name_also_over_a_shared_connection() {
    let (lab, [bastion, _router]) = behind_a_bastion().await;
    let manager = manager();
    let target = || {
        Profiles::new(&lab.store, &lab.workspace)
            .with_shared_jumps(&manager.shared_jumps())
            .profile_target(&HostId::new("Site/r1.yaml"))
            .unwrap()
    };

    let (_first, mut events) = manager.open(SessionTarget::Ssh(target()), SIZE);
    let mut again = manager.open(SessionTarget::Ssh(target()), SIZE).1;
    for events in [&mut events, &mut again] {
        let mut shown = Vec::new();
        let mut agreed = Vec::new();
        tokio::time::timeout(WAIT, async {
            loop {
                match events.next().await.expect("the session goes on") {
                    SessionEvent::Output(bytes) => {
                        events.acknowledge(bytes.len());
                        shown.extend(bytes);
                    }
                    SessionEvent::Algorithms(algorithms) => agreed = algorithms,
                    SessionEvent::State(SessionState::Connected) => return,
                    SessionEvent::State(SessionState::Closed(reason)) => panic!("{reason:?}"),
                    _ => {}
                }
            }
        })
        .await
        .expect("connected in time");
        let shown = String::from_utf8(shown).unwrap();
        assert!(
            shown.contains(&format!("the jump host bastion.yaml {WARNING}")),
            "{shown}"
        );
        assert_eq!(shown.matches(WARNING).count(), 1, "{shown}");
        assert_eq!(agreed[0].sha1_login, Some(Sha1Login::NeedsLegacyCrypto));
        assert_eq!(agreed[1].sha1_login, None);
    }
    assert_eq!(bastion.logins(), 1, "the second went over the first's");
}

/// A router that takes the RSA key with SHA-1 only, behind a bastion that
/// does so too.
async fn both_with_sha1() -> (Lab, [TestSshServer; 2]) {
    let device = TestSshServer::start_device_with_algorithms("r1", no_sha2()).await;
    device.quirks().authorize(rsa().public_key());
    let (mut lab, [bastion, _r1]) = behind_a_bastion().await;
    std::fs::write(
        lab.root().join("Site/r1.yaml"),
        support::jobs::host(
            &device,
            "ios",
            "jump_host: bastion.yaml\ncredential_profile: rsa\n",
        ),
    )
    .unwrap();
    lab.reload();
    (lab, [bastion, device])
}

/// The jump host and the device, in that order, and nothing else.
fn both_named(warnings: &[String]) {
    assert_eq!(warnings.len(), 2, "{warnings:?}");
    for (warning, who) in warnings
        .iter()
        .zip(["the jump host bastion.yaml", "this device"])
    {
        assert!(
            warning.starts_with(&format!("{who} {WARNING}")),
            "{warning}"
        );
    }
}

/// A job's output is the device's, so it is said beside it, also in the kept
/// run; the host counts as done as before.
#[tokio::test]
async fn a_job_logs_in_too_and_its_result_says_it() {
    let (lab, [_bastion, device]) = both_with_sha1().await;
    let runs = RunStore::new(lab.folder("runs"));

    let plan = lab.plan(&folder("Site"), &snippet("Size"));
    let mut recorder = runs.begin(&lab.id(), &folder("Site"), &plan).unwrap();
    let options = approved(&plan);
    let ran = run(&manager(), plan, options, Duration::from_secs(30)).await;
    recorder
        .record(&JobEvent::Finished(ran.report.clone()))
        .unwrap();

    let result = ran.result("Site/r1.yaml");
    assert_eq!(device.quirks().signatures(), ["ssh-rsa"]);
    assert_eq!(result.state, HostState::Done);
    assert!(!result.output.contains("SHA-"), "{}", result.output);
    both_named(&result.login_warnings);
    let kept = runs.run(&lab.id(), recorder.id()).unwrap();
    assert_eq!(kept.hosts[0].state, HostState::Done);
    assert_eq!(kept.hosts[0].login_warnings, result.login_warnings);
}

/// Its own login to the device is telnet's; that to the jump host is not.
#[tokio::test]
async fn so_does_that_of_a_job_on_a_telnet_host_behind_a_jump_host() {
    let bastion = server_without_sha2().await;
    let device = TestTelnetServer::start().await;
    let lab = Lab::new(&[
        (
            "bastion.yaml",
            support::jobs::host(&bastion, "ios", "credential_profile: rsa\n"),
        ),
        (
            "Site/r1.yaml",
            support::jobs::host_at(
                device.port(),
                "ios",
                "protocol: telnet\nanswer_login: true\njump_host: bastion.yaml\n",
            ),
        ),
        ("_snippets.yaml", "Size: size\n".into()),
    ]);
    lab.put(rsa_profile());
    lab.put(support::jobs::profile("lab", USERNAME).with_enable_secret(ENABLE_SECRET));

    let plan = lab.plan(&folder("Site"), &snippet("Size"));
    let options = approved(&plan);
    let ran = run(&manager(), plan, options, Duration::from_secs(30)).await;

    let result = ran.result("Site/r1.yaml");
    assert_eq!(result.state, HostState::Done, "{}", result.output);
    let [warning] = result.login_warnings.as_slice() else {
        panic!("{:?}", result.login_warnings);
    };
    assert!(
        warning.starts_with(&format!("the jump host bastion.yaml {WARNING}")),
        "{warning}"
    );
}

#[tokio::test]
async fn so_does_that_of_a_job_that_sends_or_fetches_a_file() {
    let (lab, [_bastion, device]) = both_with_sha1().await;
    let served = lab.folder("served");
    std::fs::write(served.join("running.cfg"), "hostname r1").unwrap();
    device.serve_sftp(&served);
    let image = lab.folder("local").join("image.bin");
    std::fs::write(&image, "image").unwrap();
    let send = JobStep::SendFile {
        file: image.to_string_lossy().into_owned(),
        destination: String::new(),
        overwrite: false,
    };
    let fetch = JobStep::FetchFile {
        path: "running.cfg".into(),
        folder: lab.folder("fetched").to_string_lossy().into_owned(),
        overwrite: false,
    };

    for step in [send, fetch] {
        let plan = lab.plan(&folder("Site"), &step);
        let options = approved(&plan);
        let ran = run(&manager(), plan, options, Duration::from_secs(30)).await;

        let result = ran.result("Site/r1.yaml");
        assert_eq!(result.state, HostState::Done, "{}", result.output);
        both_named(&result.login_warnings);
    }
}

/// Nothing to say, nothing kept: a run's file is as it was before.
#[tokio::test]
async fn a_job_whose_logins_go_on_working_says_nothing() {
    let router = TestSshServer::start_device("r1").await;
    let lab = Lab::new(&[
        ("Site/r1.yaml", support::jobs::host(&router, "ios", "")),
        ("_snippets.yaml", "Size: size\n".into()),
    ]);
    let plan = lab.plan(&folder("Site"), &snippet("Size"));
    let options = approved(&plan);
    let ran = run(&manager(), plan, options, Duration::from_secs(30)).await;

    let result = ran.result("Site/r1.yaml");
    assert_eq!(result.state, HostState::Done);
    let shown = serde_json::to_value(result).unwrap();
    assert_eq!(shown.get("login_warnings"), None, "{shown}");
}

/// A script's tunnels say it where the rest that happens to them is said,
/// once for the jump host that two chains share; how each host went stays
/// as it is.
#[tokio::test]
async fn the_tunnels_of_a_script_say_it_once_for_a_jump_host() {
    let bastion = server_without_sha2().await;
    let second = TestSshServer::start().await;
    let router = TestSshServer::start().await;
    let behind = |jumps: &str| support::jobs::host(&router, "ios", jumps);
    let lab = Lab::new(&[
        (
            "bastion.yaml",
            support::jobs::host(&bastion, "ios", "credential_profile: rsa\n"),
        ),
        (
            "second.yaml",
            support::jobs::host(&second, "ios", "jump_host: bastion.yaml\n"),
        ),
        ("r1.yaml", behind("jump_host: bastion.yaml\n")),
        ("r2.yaml", behind("jump_host: second.yaml\n")),
    ]);
    lab.put(rsa_profile());
    let known_hosts = known_hosts();
    let hosts = ["r1.yaml", "r2.yaml"].map(HostId::new);
    let plan = tunnel::plan(
        &lab.workspace,
        &Profiles::new(&lab.store, &lab.workspace),
        &known_hosts,
        &hosts,
        &[],
    );
    let said: Arc<Mutex<Vec<String>>> = Arc::default();
    let told = said.clone();

    let tunnels = Tunnels::open(plan, known_hosts, TunnelOptions::default(), move |event| {
        told.lock().unwrap().push(event.to_string());
    })
    .await
    .unwrap();

    for status in tunnels.status() {
        assert!(
            matches!(status.state, TunnelState::Listening { .. }),
            "{status:?}"
        );
    }
    let said = said.lock().unwrap();
    assert_eq!(said.len(), 1, "{said:?}");
    assert!(
        said[0].starts_with(&format!("the jump host bastion.yaml {WARNING}")),
        "{said:?}"
    );
}

#[tokio::test]
async fn a_file_connection_says_it_as_it_opens() {
    let server = server_without_sha2().await;
    let target = target(&server, key_file(rsa_client_key()), false);

    let mut opening = FileConnection::open(target, known_hosts());

    let mut notices = Vec::new();
    let connection = tokio::time::timeout(WAIT, async {
        loop {
            match opening.next().await.expect("an outcome") {
                OpeningEvent::Notice(text) => notices.push(text),
                OpeningEvent::Opened(connection) => return connection,
                OpeningEvent::Failed(error) => panic!("{error}"),
                _ => {}
            }
        }
    })
    .await
    .expect("opened in time");
    assert_eq!(notices.len(), 1, "{notices:?}");
    assert!(notices[0].contains(WARNING), "{notices:?}");
    assert_eq!(
        connection.algorithms()[0].sha1_login,
        Some(Sha1Login::NeedsLegacyCrypto)
    );
}

/// Whoever did not read it in time finds it in the log.
#[tokio::test]
async fn the_sessions_log_says_it() {
    let server = server_without_sha2().await;
    let lab = Lab::new(&[("r1.yaml", support::jobs::host(&server, "ios", ""))]);
    let logs = LogFolder::new(lab.folder("logs"));
    let id = HostId::new("r1.yaml");
    let manager = manager();
    let (session, mut events) = manager.open_logged(
        SessionTarget::Ssh(target(&server, key_file(rsa_client_key()), false)),
        SIZE,
        logs.host_log(&lab.workspace, &id),
    );
    assert_eq!(
        support::next_state(&mut events).await,
        SessionState::Connecting
    );
    assert_eq!(
        support::next_state(&mut events).await,
        SessionState::Connected
    );
    support::output_ending_with(&mut events, PROMPT).await;

    manager.close(session).unwrap();
    assert_eq!(
        support::next_state(&mut events).await,
        SessionState::Closed(CloseReason::ClosedLocally)
    );

    let log = only_log(&lab.folder("logs"));
    assert_eq!(log.matches(WARNING).count(), 1, "{log}");
}

/// A session that is not SSH's own says it of its jump host, and so does its
/// log. A host's name, which a shared workspace gives, does not drive the
/// terminal (only Windows refuses such a file name).
#[tokio::test]
async fn a_telnet_session_and_its_log_say_it_of_the_jump_host() {
    let (file, shown_as, named) = if cfg!(windows) {
        ("bastion.yaml", "bastion.yaml", "bastion.yaml")
    } else {
        (
            "bas\u{7}tion.yaml",
            "bas tion.yaml",
            "\"bas\\u0007tion.yaml\"",
        )
    };
    let bastion = server_without_sha2().await;
    let device = TestTelnetServer::start().await;
    let lab = Lab::new(&[
        (
            file,
            support::jobs::host(&bastion, "ios", "credential_profile: rsa\n"),
        ),
        (
            "console.yaml",
            support::jobs::host_at(
                device.port(),
                "ios",
                &format!("protocol: telnet\njump_host: {named}\n"),
            ),
        ),
    ]);
    lab.put(rsa_profile());
    let logs = LogFolder::new(lab.folder("logs"));
    let id = HostId::new("console.yaml");
    let target = Profiles::new(&lab.store, &lab.workspace)
        .telnet_target(&id)
        .unwrap();
    let manager = manager();

    let (session, mut events) = manager.open_logged(
        SessionTarget::Telnet(target),
        SIZE,
        logs.host_log(&lab.workspace, &id),
    );
    let mut shown = Vec::new();
    tokio::time::timeout(WAIT, async {
        while !shown.ends_with(USERNAME_PROMPT) {
            match events.next().await.expect("the session goes on") {
                SessionEvent::Output(bytes) => {
                    events.acknowledge(bytes.len());
                    shown.extend(bytes);
                }
                SessionEvent::State(SessionState::Closed(reason)) => panic!("{reason:?}"),
                _ => {}
            }
        }
    })
    .await
    .expect("connected in time");
    let shown = String::from_utf8(shown).unwrap();
    manager.close(session).unwrap();
    while support::next_state(&mut events).await != SessionState::Closed(CloseReason::ClosedLocally)
    {
    }

    let warning = format!("the jump host {shown_as} {WARNING}");
    assert_eq!(shown.matches(&warning).count(), 1, "{shown:?}");
    let log = only_log(&lab.folder("logs"));
    assert_eq!(log.matches(WARNING).count(), 1, "{log}");
}

/// The one log file below `folder`.
fn only_log(folder: &std::path::Path) -> String {
    let mut found = Vec::new();
    let mut folders = vec![folder.to_path_buf()];
    while let Some(folder) = folders.pop() {
        for entry in std::fs::read_dir(folder).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                folders.push(path);
            } else if path.extension().is_some_and(|extension| extension == "log") {
                found.push(path);
            }
        }
    }
    assert_eq!(found.len(), 1, "{found:?}");
    std::fs::read_to_string(&found[0]).unwrap()
}
