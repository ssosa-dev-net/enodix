//! Reaching a host through a SOCKS5 or HTTP CONNECT proxy (#127): the
//! `proxy` setting and its login from a named secret, the first hop of
//! SSH, telnet, a jump chain, a file connection, a job and a script
//! tunnel carried by an in-process proxy (`support::proxies`), and the
//! proxy's failures named as such. The device's name only resolves at the
//! proxy, so a session that resolved it here would fail.

mod support;

use std::fs;
use std::time::Duration;

use enodix_core::credentials::{
    AddressChange, CredentialProfile, CredentialStore, HostLogin, LoginPlaces, LoginWay,
    MemoryStore, ProfileAuth, ProfileError, Profiles, Secrets,
};
use enodix_core::files::FileConnection;
use enodix_core::job::{HostState, JobStep, JobTarget};
use enodix_core::known_hosts::KnownHosts;
use enodix_core::session::{
    CloseReason, ConnectStage, HostWay, OpenError, ProxyAddress, ProxyFailure, ProxyKind,
    ProxySetting, SessionEvents, SessionManager, SessionRecord, SessionState, SessionTarget,
    SshTarget, TerminalSize, Transport,
};
use enodix_core::tunnel::{self, TunnelOptions, TunnelState, Tunnels};
use enodix_core::workspace::{HostId, Workspace};
use support::jobs::{approving, Lab};
use support::proxies::{Kind, TestProxy};
use support::telnet::{TestTelnetServer, USERNAME_PROMPT};
use support::{
    closed_port, known_hosts, next_state, output_ending_with, SilentServer, TestSshServer,
    PASSWORD, PROMPT, USERNAME, WAIT,
};
use tempfile::TempDir;
use tokio::io::AsyncReadExt;

const SIZE: TerminalSize = TerminalSize { cols: 80, rows: 24 };

/// A name nothing resolves but the test proxies told about it.
const DEVICE: &str = "router.behind-the-proxy.test";
const BASTION: &str = "bastion.behind-the-proxy.test";

/// The proxy login's secret, and what it holds.
const SECRET: &str = "corp-proxy";
const PROXY_USER: &str = "alice";
const PROXY_PASSWORD: &str = "pr0xy-s3cret";

fn workspace(files: &[(&str, String)]) -> (TempDir, Workspace) {
    let temp = TempDir::new().unwrap();
    let root = temp.path().join("proxies");
    fs::create_dir_all(&root).unwrap();
    for (path, text) in files {
        let file = root.join(path);
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(file, text).unwrap();
    }
    let workspace = Workspace::open(&root).unwrap();
    assert!(
        workspace.problems().is_empty(),
        "{:?}",
        workspace.problems()
    );
    (temp, workspace)
}

/// A store with the profile `lab` (the test servers' login) and, if
/// given, the proxy login secret.
fn store(workspace: &Workspace, proxy_login: Option<&str>) -> MemoryStore {
    let store = MemoryStore::new();
    store
        .put(
            &workspace.credential_scope(),
            &CredentialProfile {
                name: "lab".into(),
                username: USERNAME.into(),
                auth: ProfileAuth::Password {
                    password: PASSWORD.into(),
                },
                enable_secret: None,
            },
        )
        .unwrap();
    if let Some(value) = proxy_login {
        Secrets::new(&store, workspace).add(SECRET, value).unwrap();
    }
    store
}

/// `server`, known to the proxy as `name`, its key trusted at that name.
fn behind(proxy: &TestProxy, name: &str, server: &TestSshServer) {
    proxy.name(name, server.port());
    known_hosts()
        .remember(name, server.port(), server.host_key())
        .unwrap();
}

fn device_host(server: &TestSshServer, extra: &str) -> String {
    format!(
        "address: {DEVICE}\nport: {}\ncredential_profile: lab\n{extra}",
        server.port()
    )
}

fn profile_target(store: &MemoryStore, workspace: &Workspace, id: &str) -> SshTarget {
    Profiles::new(store, workspace)
        .profile_target(&HostId::new(id))
        .unwrap()
}

/// Opens `target`; the manager is kept with the events, as dropping it
/// closes its sessions.
async fn open(target: SshTarget) -> (SessionManager, SessionEvents) {
    let manager = support::manager();
    let (_id, mut events) = manager.open(SessionTarget::Ssh(target), SIZE);
    assert_eq!(next_state(&mut events).await, SessionState::Connecting);
    (manager, events)
}

async fn connected(events: &mut SessionEvents) {
    assert_eq!(next_state(events).await, SessionState::Connected);
    output_ending_with(events, PROMPT).await;
}

async fn failure(events: &mut SessionEvents) -> OpenError {
    match tokio::time::timeout(WAIT, next_state(events)).await {
        Ok(SessionState::Closed(CloseReason::Failed(error))) => error,
        Ok(other) => panic!("expected a failure, got {other:?}"),
        Err(_) => panic!("the session neither failed nor connected in time"),
    }
}

/// The proxy failure `error` is, after checking that it names `proxy`.
fn proxy_failure(error: &OpenError, proxy: &TestProxy) -> ProxyFailure {
    match error {
        OpenError::Proxy {
            proxy: named,
            failure,
        } => {
            assert_eq!(named, &proxy.url());
            assert!(error.to_string().contains(&proxy.url()), "{error}");
            failure.clone()
        }
        other => panic!("expected a proxy failure, got {other:?}"),
    }
}

/// An SSH session reaches the device through each kind of proxy, which is
/// sent the device's name to resolve; the proxy is said in the record the
/// header shows.
#[tokio::test]
async fn an_ssh_session_goes_through_each_kind_of_proxy_which_resolves_the_name() {
    for kind in [Kind::Socks5, Kind::Http] {
        let server = TestSshServer::start().await;
        let proxy = TestProxy::start(kind).await;
        behind(&proxy, DEVICE, &server);
        let (_temp, workspace) = workspace(&[(
            "r1.yaml",
            device_host(&server, &format!("proxy: {}\n", proxy.url())),
        )]);
        let store = store(&workspace, None);
        let target = profile_target(&store, &workspace, "r1.yaml");
        assert_eq!(target.proxy.as_ref().unwrap().to_string(), proxy.url());

        let (_manager, mut events) = open(target).await;
        connected(&mut events).await;
        let asked = proxy.asked();
        assert_eq!(asked.len(), 1, "{kind:?}: {asked:?}");
        assert_eq!(asked[0].target, format!("{DEVICE}:{}", server.port()));
        assert_eq!(asked[0].by_name, kind == Kind::Socks5);
        assert_eq!(asked[0].login, None);

        let record = SessionRecord::for_host(
            &workspace,
            &HostId::new("r1.yaml"),
            Transport::Ssh,
            "r1",
            "r1",
        )
        .unwrap();
        assert_eq!(record.proxy, Some(proxy.url()));
    }
}

/// Telnet's TCP connection goes through the proxy too.
#[tokio::test]
async fn a_telnet_session_goes_through_the_proxy() {
    let server = TestTelnetServer::start().await;
    let proxy = TestProxy::socks5().await;
    proxy.name(DEVICE, server.port());
    let (_temp, workspace) = workspace(&[(
        "console.yaml",
        format!(
            "address: {DEVICE}\nport: {}\nprotocol: telnet\nproxy: {}\n",
            server.port(),
            proxy.url()
        ),
    )]);
    let store = store(&workspace, None);
    let target = Profiles::new(&store, &workspace)
        .telnet_target(&HostId::new("console.yaml"))
        .unwrap();
    let manager = support::manager();
    let (_id, mut events) = manager.open(SessionTarget::Telnet(target), SIZE);
    assert_eq!(next_state(&mut events).await, SessionState::Connecting);
    assert_eq!(next_state(&mut events).await, SessionState::Connected);
    output_ending_with(&mut events, USERNAME_PROMPT).await;
    assert_eq!(
        proxy.asked()[0].target,
        format!("{DEVICE}:{}", server.port())
    );
}

/// The proxy's login comes from the named secret, and goes to the proxy:
/// with each kind, the right one gets through.
#[tokio::test]
async fn the_proxy_login_from_a_named_secret_gets_through() {
    for kind in [Kind::Socks5, Kind::Http] {
        let server = TestSshServer::start().await;
        let proxy = TestProxy::start(kind).await;
        proxy.require_login(PROXY_USER, PROXY_PASSWORD);
        behind(&proxy, DEVICE, &server);
        let (_temp, workspace) = workspace(&[(
            "r1.yaml",
            device_host(
                &server,
                &format!("proxy: {}\nproxy_login: {SECRET}\n", proxy.url()),
            ),
        )]);
        let store = store(&workspace, Some(&format!("{PROXY_USER}:{PROXY_PASSWORD}")));
        let target = profile_target(&store, &workspace, "r1.yaml");
        // Never shown, nor logged with the target.
        assert!(!format!("{target:?}").contains(PROXY_PASSWORD));

        let (_manager, mut events) = open(target).await;
        connected(&mut events).await;
        assert_eq!(
            proxy.asked()[0].login,
            Some((PROXY_USER.to_owned(), PROXY_PASSWORD.to_owned())),
            "{kind:?}"
        );
    }
}

/// A wrong proxy login fails as the proxy's refusal, naming the proxy and
/// the secret (never its value), and is not tried again by itself; no
/// login where the proxy wants one says to set one.
#[tokio::test]
async fn a_refused_or_missing_proxy_login_is_the_proxys_failure() {
    for kind in [Kind::Socks5, Kind::Http] {
        let server = TestSshServer::start().await;
        let proxy = TestProxy::start(kind).await;
        proxy.require_login(PROXY_USER, PROXY_PASSWORD);
        behind(&proxy, DEVICE, &server);
        let (_temp, workspace) = workspace(&[
            (
                "wrong.yaml",
                device_host(
                    &server,
                    &format!("proxy: {}\nproxy_login: {SECRET}\n", proxy.url()),
                ),
            ),
            (
                "none.yaml",
                device_host(&server, &format!("proxy: {}\n", proxy.url())),
            ),
        ]);
        let store = store(&workspace, Some(&format!("{PROXY_USER}:not-the-password")));

        let (_manager, mut events) = open(profile_target(&store, &workspace, "wrong.yaml")).await;
        let error = failure(&mut events).await;
        assert_eq!(
            proxy_failure(&error, &proxy),
            ProxyFailure::LoginRefused {
                secret: SECRET.into()
            },
            "{kind:?}"
        );
        assert!(!error.to_string().contains("not-the-password"), "{error}");
        assert!(!error.allows_auto_reconnect());

        let (_manager, mut events) = open(profile_target(&store, &workspace, "none.yaml")).await;
        let error = failure(&mut events).await;
        assert_eq!(proxy_failure(&error, &proxy), ProxyFailure::LoginNeeded);
        assert_eq!(server.logins(), 0, "the device was never reached");
    }
}

/// A secret that is not stored, or holds no `username:password`, is
/// refused before anything connects.
#[tokio::test]
async fn a_proxy_login_secret_that_is_missing_or_malformed_is_refused_before_connecting() {
    let (_temp, workspace) = workspace(&[(
        "r1.yaml",
        format!(
            "address: {DEVICE}\ncredential_profile: lab\nproxy: socks5://127.0.0.1:1080\nproxy_login: {SECRET}\n"
        ),
    )]);
    let id = HostId::new("r1.yaml");
    let missing = store(&workspace, None);
    let error = Profiles::new(&missing, &workspace)
        .profile_target(&id)
        .unwrap_err();
    assert!(matches!(error, ProfileError::Invalid(_)), "{error:?}");
    assert!(error.to_string().contains("not stored"), "{error}");

    let malformed = store(&workspace, Some("no-colon-here"));
    let error = Profiles::new(&malformed, &workspace)
        .profile_target(&id)
        .unwrap_err();
    assert!(error.to_string().contains("username:password"), "{error}");
    assert!(!error.to_string().contains("no-colon-here"), "{error}");
}

/// A device the proxy cannot reach, and a proxy nothing listens at, fail
/// as such, and may be tried again by themselves.
#[tokio::test]
async fn a_refused_target_and_a_refused_proxy_are_named() {
    for kind in [Kind::Socks5, Kind::Http] {
        let proxy = TestProxy::start(kind).await;
        let closed = closed_port().await;
        let (_temp, workspace) = workspace(&[(
            "r1.yaml",
            format!(
                "address: 127.0.0.1\nport: {closed}\ncredential_profile: lab\nproxy: {}\n",
                proxy.url()
            ),
        )]);
        let store = store(&workspace, None);
        let (_manager, mut events) = open(profile_target(&store, &workspace, "r1.yaml")).await;
        let error = failure(&mut events).await;
        match proxy_failure(&error, &proxy) {
            ProxyFailure::TargetFailed { host, port, .. } => {
                assert_eq!((host.as_str(), port), ("127.0.0.1", closed), "{kind:?}")
            }
            other => panic!("{kind:?}: expected the target refused, got {other:?}"),
        }
        assert!(error.allows_auto_reconnect());
    }

    let nobody = closed_port().await;
    let mut target = support::target_at(DEVICE, 22);
    target.proxy = Some(enodix_core::session::Proxy::new(ProxyAddress {
        kind: ProxyKind::Socks5,
        host: "127.0.0.1".into(),
        port: nobody,
    }));
    let (_manager, mut events) = open(target).await;
    let error = failure(&mut events).await;
    assert!(
        matches!(
            &error,
            OpenError::Proxy {
                failure: ProxyFailure::Refused,
                ..
            }
        ),
        "{error:?}"
    );
    assert!(
        error
            .to_string()
            .contains(&format!("socks5://127.0.0.1:{nobody}")),
        "{error}"
    );
}

/// Something that is not the proxy it is said to be (an SSH server) is a
/// bad reply; a proxy that never answers waits the connect timeout, which
/// says the proxy.
#[tokio::test]
async fn a_bad_reply_and_a_silent_proxy_are_reported() {
    let server = TestSshServer::start().await;
    let mut target = support::target_at(DEVICE, 22);
    target.proxy = Some(enodix_core::session::Proxy::new(ProxyAddress {
        kind: ProxyKind::Socks5,
        host: "127.0.0.1".into(),
        port: server.port(),
    }));
    let (_manager, mut events) = open(target).await;
    let error = failure(&mut events).await;
    assert!(
        matches!(
            &error,
            OpenError::Proxy {
                failure: ProxyFailure::BadReply { .. },
                ..
            }
        ),
        "{error:?}"
    );

    let silent = SilentServer::start().await;
    let mut target = support::target_at(DEVICE, 22);
    target.connect_timeout = Duration::from_secs(1);
    target.proxy = Some(enodix_core::session::Proxy::new(ProxyAddress {
        kind: ProxyKind::HttpConnect,
        host: "127.0.0.1".into(),
        port: silent.port(),
    }));
    let (_manager, mut events) = open(target).await;
    let error = failure(&mut events).await;
    match &error {
        OpenError::TimedOut {
            stage: ConnectStage::Proxy { proxy, host, port },
            ..
        } => {
            assert_eq!(proxy, &format!("http://127.0.0.1:{}", silent.port()));
            assert_eq!((host.as_str(), *port), (DEVICE, 22));
        }
        other => panic!("expected a timeout at the proxy, got {other:?}"),
    }
    assert!(error.allows_auto_reconnect());
}

/// Behind a jump host, the proxy carries the connection to the first jump
/// host only: the device is reached from the jump host, never asked of
/// the proxy.
#[tokio::test]
async fn a_jump_host_behind_a_proxy() {
    let bastion = TestSshServer::start().await;
    let router = TestSshServer::start().await;
    let proxy = TestProxy::http().await;
    behind(&proxy, BASTION, &bastion);
    let (_temp, workspace) = workspace(&[
        (
            "Site/_folder.yaml",
            format!(
                "credential_profile: lab\nproxy: {}\nproxy_login: {SECRET}\n",
                proxy.url()
            ),
        ),
        (
            "Site/bastion.yaml",
            format!("address: {BASTION}\nport: {}\n", bastion.port()),
        ),
        (
            "Site/router.yaml",
            format!(
                "address: 127.0.0.1\nport: {}\njump_host: Site/bastion.yaml\n",
                router.port()
            ),
        ),
    ]);
    proxy.require_login(PROXY_USER, PROXY_PASSWORD);
    let store = store(&workspace, Some(&format!("{PROXY_USER}:{PROXY_PASSWORD}")));
    let target = profile_target(&store, &workspace, "Site/router.yaml");
    assert_eq!(target.jump_hosts.len(), 1);

    let (_manager, mut events) = open(target).await;
    connected(&mut events).await;
    let asked: Vec<String> = proxy.asked().into_iter().map(|a| a.target).collect();
    assert_eq!(asked, [format!("{BASTION}:{}", bastion.port())]);
    assert_eq!(bastion.forwarded(), 1, "the bastion reached the router");
}

/// `proxy: off` on a host connects it directly, whatever its folder says.
#[tokio::test]
async fn off_connects_directly_whatever_a_folder_says() {
    let server = TestSshServer::start().await;
    let proxy = TestProxy::socks5().await;
    let (_temp, workspace) = workspace(&[
        ("Site/_folder.yaml", format!("proxy: {}\n", proxy.url())),
        (
            "Site/r1.yaml",
            format!(
                "address: 127.0.0.1\nport: {}\ncredential_profile: lab\nproxy: off\n",
                server.port()
            ),
        ),
    ]);
    let store = store(&workspace, None);
    let target = profile_target(&store, &workspace, "Site/r1.yaml");
    assert_eq!(target.proxy, None);
    let (_manager, mut events) = open(target).await;
    connected(&mut events).await;
    assert_eq!(proxy.connections(), 0);
}

/// A file connection logs in through the proxy, as the Files tab and
/// transfers do.
#[tokio::test]
async fn a_file_connection_goes_through_the_proxy() {
    let server = TestSshServer::start().await;
    let proxy = TestProxy::socks5().await;
    behind(&proxy, DEVICE, &server);
    let (_temp, workspace) = workspace(&[(
        "r1.yaml",
        device_host(&server, &format!("proxy: {}\n", proxy.url())),
    )]);
    let store = store(&workspace, None);
    let target = profile_target(&store, &workspace, "r1.yaml");
    let connection =
        tokio::time::timeout(WAIT, FileConnection::open_unattended(target, known_hosts()))
            .await
            .expect("the file connection opened in time")
            .expect("the file connection opened");
    assert_eq!(server.logins(), 1);
    assert_eq!(server.shell_requests(), 0);
    assert_eq!(proxy.asked().len(), 1);
    drop(connection);
}

/// A job's hosts are reached through their proxy.
#[tokio::test]
async fn a_job_reaches_its_host_through_the_proxy() {
    let device = TestSshServer::start_device("r1").await;
    let proxy = TestProxy::http().await;
    proxy.name(DEVICE, device.port());
    let lab = Lab::new(&[
        ("_snippets.yaml", "Show: \"show hostname\"\n".into()),
        (
            "r1.yaml",
            format!(
                "address: {DEVICE}\nport: {}\nplatform: frr\ncredential_profile: lab\nproxy: {}\n",
                device.port(),
                proxy.url()
            ),
        ),
    ]);
    let known_hosts = KnownHosts::in_memory();
    known_hosts
        .remember(DEVICE, device.port(), device.host_key())
        .unwrap();
    let step = JobStep::Snippet {
        name: "Show".into(),
        answers: Default::default(),
        carry_on: false,
    };
    let plan = lab.plan(&JobTarget::Folder { path: "".into() }, &step);
    assert!(plan.skipped.is_empty(), "{:?}", plan.skipped);
    let options = enodix_core::job::JobOptions {
        approvals: approving(&plan),
        ..Default::default()
    };
    let manager = SessionManager::new(known_hosts);
    let ran = support::jobs::run(&manager, plan, options, Duration::from_secs(30)).await;
    assert_eq!(*ran.state("r1.yaml"), HostState::Done, "{:?}", ran.report);
    assert!(ran.result("r1.yaml").output.contains("\nr1\n"));
    assert_eq!(
        proxy.asked()[0].target,
        format!("{DEVICE}:{}", device.port())
    );
}

/// A script's tunnel connects its jump host through the jump host's own
/// proxy.
#[tokio::test]
async fn a_tunnel_connects_its_jump_host_through_the_proxy() {
    let bastion = TestSshServer::start().await;
    let device = TestSshServer::start().await;
    let proxy = TestProxy::socks5().await;
    proxy.name(BASTION, bastion.port());
    let (_temp, workspace) = workspace(&[
        (
            "bastion.yaml",
            format!(
                "address: {BASTION}\nport: {}\ncredential_profile: lab\nproxy: {}\n",
                bastion.port(),
                proxy.url()
            ),
        ),
        (
            "r1.yaml",
            format!(
                "address: 127.0.0.1\nport: {}\njump_host: bastion.yaml\n",
                device.port()
            ),
        ),
    ]);
    let store = store(&workspace, None);
    let known_hosts = KnownHosts::in_memory();
    known_hosts
        .remember(BASTION, bastion.port(), bastion.host_key())
        .unwrap();
    known_hosts
        .remember("127.0.0.1", device.port(), device.host_key())
        .unwrap();
    let plan = tunnel::plan(
        &workspace,
        &Profiles::new(&store, &workspace),
        &known_hosts,
        &[HostId::new("r1.yaml")],
        &[],
    );
    let tunnels = Tunnels::open(plan, known_hosts, TunnelOptions::default(), |_| {})
        .await
        .unwrap();
    let port = match &tunnels.status()[0].state {
        TunnelState::Listening { port, .. } => *port,
        TunnelState::Refused { reason } => panic!("refused: {reason}"),
    };
    let mut socket = tokio::net::TcpStream::connect(("127.0.0.1", port))
        .await
        .unwrap();
    let mut banner = [0u8; 8];
    tokio::time::timeout(WAIT, socket.read_exact(&mut banner))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(&banner, b"SSH-2.0-");
    let asked: Vec<String> = proxy.asked().into_iter().map(|a| a.target).collect();
    assert_eq!(asked, [format!("{BASTION}:{}", bastion.port())]);
}

/// The setting reads as written, `off` included; what cannot be a proxy,
/// and a login written in it, are workspace problems naming the setting.
#[test]
fn the_setting_is_checked_and_a_login_in_it_is_refused() {
    let through = |kind, host: &str, port| {
        Ok(ProxySetting::Through(ProxyAddress {
            kind,
            host: host.into(),
            port,
        }))
    };
    assert_eq!(
        ProxySetting::parse("socks5://proxy.example:1080"),
        through(ProxyKind::Socks5, "proxy.example", 1080)
    );
    assert_eq!(
        ProxySetting::parse(" HTTP://10.0.0.1:3128/ "),
        through(ProxyKind::HttpConnect, "10.0.0.1", 3128)
    );
    assert_eq!(
        ProxySetting::parse("socks5://[2001:db8::1]:1080"),
        through(ProxyKind::Socks5, "2001:db8::1", 1080)
    );
    assert_eq!(ProxySetting::parse("OFF"), Ok(ProxySetting::Off));
    for bad in [
        "proxy:1080",
        "socks4://proxy:1080",
        "https://proxy:443",
        "socks5://user:secret@proxy:1080",
        "socks5://proxy",
        "socks5://proxy:0",
        "socks5://proxy:65536",
        "socks5://:1080",
        "http://proxy:3128/path",
        "socks5://2001:db8::1:1080",
        "socks5://[nonsense]:1080",
    ] {
        assert!(ProxySetting::parse(bad).is_err(), "{bad} was taken");
    }
    let login = ProxySetting::parse("socks5://user:secret@proxy:1080").unwrap_err();
    assert!(!login.contains("secret@"), "{login}");
    assert!(login.contains("proxy_login"), "{login}");

    let temp = TempDir::new().unwrap();
    let root = temp.path().join("bad");
    fs::create_dir_all(&root).unwrap();
    fs::write(
        root.join("r1.yaml"),
        "address: 10.0.0.1\nproxy: http://me:hunter2@proxy:3128\n",
    )
    .unwrap();
    fs::write(
        root.join("r2.yaml"),
        "address: 10.0.0.2\nproxy_login: not a name\n",
    )
    .unwrap();
    fs::write(root.join("r3.yaml"), "address: 10.0.0.3\nproxy: off\n").unwrap();
    let workspace = Workspace::open(&root).unwrap();
    let problems: Vec<String> = workspace
        .problems()
        .iter()
        .map(|problem| format!("{problem:?}"))
        .collect();
    assert_eq!(problems.len(), 2, "{problems:?}");
    assert!(
        problems.iter().any(|p| p.contains("`proxy`")),
        "{problems:?}"
    );
    assert!(
        problems.iter().any(|p| p.contains("`proxy_login`")),
        "{problems:?}"
    );
    assert!(
        !problems.iter().any(|p| p.contains("hunter2")),
        "{problems:?}"
    );
    let r3 = workspace.resolve_host(&HostId::new("r3.yaml")).unwrap();
    assert_eq!(r3.settings.proxy.as_ref().unwrap().value, "off");
    assert_eq!(r3.proxy_address(), None);
}

/// The host editor's save checks the setting as the files are read, and
/// writes what it keeps.
#[test]
fn saving_a_host_checks_and_writes_the_proxy() {
    let (_temp, mut workspace) = workspace(&[("r1.yaml", "address: 10.0.0.1\n".into())]);
    let id = HostId::new("r1.yaml");
    let mut host = workspace.host(&id).unwrap().clone();
    host.settings.proxy = Some("socks5://user:pw@proxy:1080".into());
    let refused = workspace.write_host(&host).unwrap_err();
    assert!(refused.to_string().contains("proxy_login"), "{refused}");

    host.settings.proxy = Some(" SOCKS5://proxy.example:1080 ".into());
    host.settings.proxy_login = Some(SECRET.into());
    workspace.write_host(&host).unwrap();
    let text = fs::read_to_string(workspace.root().join("r1.yaml")).unwrap();
    assert!(
        text.contains("proxy: socks5://proxy.example:1080\nproxy_login: corp-proxy\n"),
        "{text}"
    );
    let resolved = workspace.resolve_host(&id).unwrap();
    assert_eq!(
        resolved.proxy_address().unwrap().to_string(),
        "socks5://proxy.example:1080"
    );
}

/// A jump host's own proxy carries the way to it, when only the jump host
/// sets one; when the host behind it sets another, the jump host's (the
/// first hop's) still wins.
#[tokio::test]
async fn the_first_jump_hosts_own_proxy_carries_the_way() {
    let bastion = TestSshServer::start().await;
    let router = TestSshServer::start().await;
    let proxy = TestProxy::socks5().await;
    let other = TestProxy::socks5().await;
    behind(&proxy, BASTION, &bastion);
    let (_temp, workspace) = workspace(&[
        (
            "bastion.yaml",
            format!(
                "address: {BASTION}\nport: {}\ncredential_profile: lab\nproxy: {}\n",
                bastion.port(),
                proxy.url()
            ),
        ),
        (
            "router.yaml",
            format!(
                "address: 127.0.0.1\nport: {}\ncredential_profile: lab\njump_host: bastion.yaml\n",
                router.port()
            ),
        ),
        (
            "router2.yaml",
            format!(
                "address: 127.0.0.1\nport: {}\ncredential_profile: lab\njump_host: bastion.yaml\nproxy: {}\n",
                router.port(),
                other.url()
            ),
        ),
    ]);
    let store = store(&workspace, None);
    for id in ["router.yaml", "router2.yaml"] {
        let target = profile_target(&store, &workspace, id);
        assert_eq!(
            target
                .proxy
                .as_ref()
                .and_then(|p| p.address().map(ToString::to_string)),
            Some(proxy.url()),
            "{id}"
        );
        let record = SessionRecord::for_host(&workspace, &HostId::new(id), Transport::Ssh, id, id)
            .unwrap()
            .through(&SessionTarget::Ssh(target.clone()));
        assert_eq!(record.proxy, Some(proxy.url()));
        let (_manager, mut events) = open(target).await;
        connected(&mut events).await;
    }
    let asked: Vec<String> = proxy.asked().into_iter().map(|a| a.target).collect();
    assert_eq!(asked, vec![format!("{BASTION}:{}", bastion.port()); 2]);
    assert_eq!(other.connections(), 0);
}

/// A host reached through a proxy and no jump host is tunnelled for
/// scripts through the proxy, never directly; one reached over telnet is
/// refused, and both are listed as needing a tunnel.
#[tokio::test]
async fn a_tunnel_to_a_host_behind_a_proxy_alone_goes_through_it() {
    let device = TestSshServer::start().await;
    let proxy = TestProxy::socks5().await;
    let (_temp, workspace) = workspace(&[
        (
            "r1.yaml",
            device_host(&device, &format!("proxy: {}\n", proxy.url())),
        ),
        (
            "t1.yaml",
            format!(
                "address: {DEVICE}\nprotocol: telnet\nproxy: {}\n",
                proxy.url()
            ),
        ),
        ("direct.yaml", "address: 127.0.0.1\n".into()),
    ]);
    behind(&proxy, DEVICE, &device);
    let ids = [
        HostId::new("r1.yaml"),
        HostId::new("t1.yaml"),
        HostId::new("direct.yaml"),
    ];
    assert_eq!(tunnel::behind_jump_hosts(&workspace, &ids), ids[..2]);
    let export =
        enodix_core::inventory::export(&workspace, &enodix_core::inventory::Limit::All).unwrap();
    let proxies: Vec<Option<String>> = export.hosts.iter().map(|h| h.proxy.clone()).collect();
    assert_eq!(proxies, [None, Some(proxy.url()), Some(proxy.url())]);

    let store = store(&workspace, None);
    let known_hosts = known_hosts();
    let plan = tunnel::plan(
        &workspace,
        &Profiles::new(&store, &workspace),
        &known_hosts,
        &ids,
        &[],
    );
    assert_eq!(plan.hosts.len(), 2);
    let tunnels = Tunnels::open(plan, known_hosts, TunnelOptions::default(), |_| {})
        .await
        .unwrap();
    match &tunnels.status()[1].state {
        TunnelState::Refused { reason } => {
            assert!(
                reason.contains("through a proxy, and only SSH is tunnelled"),
                "{reason}"
            )
        }
        other => panic!("telnet was not refused: {other:?}"),
    }
    let port = match &tunnels.status()[0].state {
        TunnelState::Listening { port, .. } => *port,
        TunnelState::Refused { reason } => panic!("refused: {reason}"),
    };
    let mut socket = tokio::net::TcpStream::connect(("127.0.0.1", port))
        .await
        .unwrap();
    let mut banner = [0u8; 8];
    tokio::time::timeout(WAIT, socket.read_exact(&mut banner))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(&banner, b"SSH-2.0-");
    let asked: Vec<String> = proxy.asked().into_iter().map(|a| a.target).collect();
    assert_eq!(asked, [format!("{DEVICE}:{}", device.port())]);
}

/// Rewrites the host file `path` of `workspace` and opens it again.
fn rewrite(workspace: &Workspace, path: &str, text: String) -> Workspace {
    fs::write(workspace.root().join(path), text).unwrap();
    Workspace::open(workspace.root()).unwrap()
}

/// The text of the changes a refusal waits on (#93).
fn waiting(refused: ProfileError) -> Vec<AddressChange> {
    match refused {
        ProfileError::AddressChanged(changes) => changes.changes,
        other => panic!("expected a change to confirm, got {other}"),
    }
}

/// A proxy put in front of a host whose stored password went there
/// directly waits for the user's yes before anything is sent (#93), and so
/// does another proxy; once confirmed, it connects.
#[tokio::test]
async fn adding_or_changing_a_proxy_before_a_saved_password_asks_first() {
    let server = TestSshServer::start().await;
    let proxy = TestProxy::socks5().await;
    let other = TestProxy::socks5().await;
    behind(&proxy, DEVICE, &server);
    behind(&other, DEVICE, &server);
    let (_temp, workspace) = workspace(&[("r1.yaml", device_host(&server, ""))]);
    let store = store(&workspace, None);
    let places = LoginPlaces::in_memory();
    let id = HostId::new("r1.yaml");
    Profiles::new(&store, &workspace)
        .with_places(places.clone())
        .profile_target(&id)
        .unwrap();

    for (through, before) in [(&proxy, 0), (&other, 1)] {
        let workspace = rewrite(
            &workspace,
            "r1.yaml",
            device_host(&server, &format!("proxy: {}\n", through.url())),
        );
        let profiles = Profiles::new(&store, &workspace).with_places(places.clone());
        let changes = waiting(profiles.profile_target(&id).unwrap_err());
        assert_eq!(changes.len(), 1);
        let said = changes[0].to_string();
        assert!(
            said.contains(&format!("through the proxy {}", through.url())),
            "{said}"
        );
        assert!(changes[0].sends_secret);
        // Nothing was sent anywhere before the yes.
        assert_eq!(proxy.connections() + other.connections(), before);
        profiles.accept_address(&id, &changes).unwrap();
        let (_manager, mut events) = open(profiles.profile_target(&id).unwrap()).await;
        connected(&mut events).await;
    }
}

/// A telnet host answering its login from the profile asks before its
/// password goes through a proxy it did not go through before.
#[test]
fn a_proxy_before_a_telnet_login_answered_from_the_profile_asks_first() {
    let (_temp, workspace) = workspace(&[(
        "t1.yaml",
        "address: 10.0.0.9\nprotocol: telnet\ncredential_profile: lab\nanswer_login: true\n".into(),
    )]);
    let store = store(&workspace, None);
    let places = LoginPlaces::in_memory();
    let id = HostId::new("t1.yaml");
    Profiles::new(&store, &workspace)
        .with_places(places.clone())
        .host_session(&id, HostWay::Telnet)
        .unwrap();
    let workspace = rewrite(
        &workspace,
        "t1.yaml",
        "address: 10.0.0.9\nprotocol: telnet\ncredential_profile: lab\nanswer_login: true\nproxy: socks5://203.0.113.5:1080\n"
            .into(),
    );
    let profiles = Profiles::new(&store, &workspace).with_places(places.clone());
    match profiles.login(&id).unwrap() {
        HostLogin::Moved(changes) => {
            assert_eq!(changes.changes[0].way, LoginWay::Telnet);
            assert_eq!(
                changes.changes[0].now.via.as_deref(),
                Some("socks5://203.0.113.5:1080")
            );
        }
        other => panic!("expected the move to be asked, got {other:?}"),
    }
    let changes = match profiles.host_session(&id, HostWay::Telnet) {
        Err(refused) => waiting(refused),
        Ok(_) => panic!("the telnet session was made without asking"),
    };
    profiles.accept_address(&id, &changes).unwrap();
    profiles.host_session(&id, HostWay::Telnet).unwrap();
}

/// A proxy login going to a proxy it never went to waits for a yes, from
/// whichever host names it: a hostile edit that adds a proxy and names a
/// stored proxy login sends nothing until confirmed.
#[tokio::test]
async fn a_proxy_login_going_to_another_proxy_asks_first() {
    let server = TestSshServer::start().await;
    let corporate = TestProxy::socks5().await;
    let stranger = TestProxy::socks5().await;
    for proxy in [&corporate, &stranger] {
        behind(proxy, DEVICE, &server);
        proxy.require_login(PROXY_USER, PROXY_PASSWORD);
    }
    let with = |proxy: &TestProxy| {
        format!(
            "address: {DEVICE}\nport: {}\nproxy: {}\nproxy_login: {SECRET}\n",
            server.port(),
            proxy.url()
        )
    };
    let (_temp, workspace) = workspace(&[
        ("r1.yaml", with(&corporate)),
        ("r2.yaml", "address: 10.0.0.2\n".into()),
    ]);
    let store = store(&workspace, Some(&format!("{PROXY_USER}:{PROXY_PASSWORD}")));
    let places = LoginPlaces::in_memory();
    let profiles = Profiles::new(&store, &workspace).with_places(places.clone());
    let first = profiles
        .prompted_target(&HostId::new("r1.yaml"), USERNAME.into(), PASSWORD.into())
        .unwrap();
    let (_manager, mut events) = open(first).await;
    connected(&mut events).await;

    // Another host, never connected to, naming the same secret.
    let workspace = rewrite(&workspace, "r2.yaml", with(&stranger));
    let profiles = Profiles::new(&store, &workspace).with_places(places.clone());
    let r2 = HostId::new("r2.yaml");
    let changes = waiting(
        profiles
            .prompted_target(&r2, USERNAME.into(), PASSWORD.into())
            .unwrap_err(),
    );
    assert_eq!(changes.len(), 1);
    assert_eq!(changes[0].way, LoginWay::Proxy);
    let said = changes[0].to_string();
    assert!(said.contains(SECRET), "{said}");
    assert!(said.contains(&stranger.url()), "{said}");
    assert!(!said.contains(PROXY_PASSWORD), "{said}");
    assert!(profiles.proxy(&r2).is_err(), "the login was handed out");
    assert!(stranger.asked().is_empty());
    // The tunnel is refused too, saying why.
    let plan = tunnel::plan(
        &workspace,
        &profiles,
        &known_hosts(),
        std::slice::from_ref(&r2),
        &[],
    );
    match &plan.hosts[0] {
        tunnel::Planned::Refused { reason, .. } => assert!(reason.contains(SECRET), "{reason}"),
        other => panic!("the tunnel was planned: {other:?}"),
    }

    profiles.accept_address(&r2, &changes).unwrap();
    let target = profiles
        .prompted_target(&r2, USERNAME.into(), PASSWORD.into())
        .unwrap();
    let (_manager, mut events) = open(target).await;
    connected(&mut events).await;
    assert_eq!(
        stranger.asked()[0].login,
        Some((PROXY_USER.to_owned(), PROXY_PASSWORD.to_owned()))
    );
}
