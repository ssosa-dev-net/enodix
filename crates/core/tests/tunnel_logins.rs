//! Tunnels that log in to the device themselves (#667), for scripts whose
//! SSH library lacks the outdated algorithms it needs: against test servers
//! that offer nothing newer, with a client that knows nothing older. Judged by
//! what the script gets and what the device saw.

mod support;

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use enodix_core::credentials::{
    CredentialProfile, CredentialStore, MemoryStore, ProfileAuth, Profiles,
};
use enodix_core::known_hosts::KnownHosts;
use enodix_core::session::{SessionManager, UnreadLimits};
use enodix_core::tunnel::{
    self, Planned, TunnelEvent, TunnelLogin, TunnelOptions, TunnelPlan, TunnelState, Tunnels,
};
use enodix_core::workspace::{HostId, Workspace};
use russh::client::{self, Handle};
use russh::keys::{PublicKey, PublicKeyOrCertificate};
use russh::{Channel, ChannelMsg};
use support::algorithms::old_device;
use support::tcp::TcpService;
use support::{Misbehaviour, Stage, TestSshServer, OTP_USERNAME, PASSWORD, USERNAME};
use tempfile::TempDir;

const SOON: Duration = Duration::from_secs(20);
const LEGACY: &str = "legacy_crypto: true\n";

struct World {
    _temp: TempDir,
    workspace: Workspace,
    store: MemoryStore,
    known_hosts: KnownHosts,
}

impl World {
    fn new(files: &[(&str, String)]) -> Self {
        let temp = TempDir::new().unwrap();
        let root = temp.path().join("logins");
        std::fs::create_dir_all(&root).unwrap();
        for (path, text) in files {
            std::fs::write(root.join(path), text).unwrap();
        }
        let workspace = Workspace::open(&root).unwrap();
        assert!(workspace.problems().is_empty());
        let store = MemoryStore::new();
        for (name, username, password) in [
            ("lab", USERNAME, PASSWORD),
            ("wrong", USERNAME, "not the password"),
            ("asked", OTP_USERNAME, PASSWORD),
        ] {
            let profile = CredentialProfile {
                name: name.into(),
                username: username.into(),
                auth: ProfileAuth::Password {
                    password: password.into(),
                },
                enable_secret: None,
            };
            let scope = workspace.credential_scope();
            store.put(&scope, &profile).unwrap();
        }
        Self {
            _temp: temp,
            workspace,
            store,
            known_hosts: support::known_hosts(),
        }
    }

    fn plan(&self, manager: &SessionManager, hosts: &[&str], ports: &[u16]) -> TunnelPlan {
        let ids: Vec<HostId> = hosts.iter().map(|id| HostId::new(*id)).collect();
        let jumps = manager.shared_jumps();
        let profiles = Profiles::new(&self.store, &self.workspace).with_shared_jumps(&jumps);
        tunnel::plan_logging_in(&self.workspace, &profiles, &self.known_hosts, &ids, ports)
    }

    async fn open(&self, hosts: &[&str]) -> Open {
        self.open_with(hosts, &[], TunnelOptions::default()).await
    }

    async fn open_with(&self, hosts: &[&str], ports: &[u16], options: TunnelOptions) -> Open {
        let manager = SessionManager::new(self.known_hosts.clone());
        let plan = self.plan(&manager, hosts, ports);
        let events: Arc<Mutex<Vec<TunnelEvent>>> = Arc::default();
        let kept = events.clone();
        let report = move |event| kept.lock().unwrap().push(event);
        let tunnels = Tunnels::open_with(&manager, plan, options, report)
            .await
            .unwrap();
        Open {
            tunnels,
            events,
            _manager: manager,
        }
    }
}

fn host(server: &TestSshServer, more: &str) -> String {
    let port = server.port();
    format!("address: 127.0.0.1\nport: {port}\ncredential_profile: lab\n{more}")
}

async fn old_router() -> TestSshServer {
    TestSshServer::start_device_with_algorithms("r1", old_device()).await
}

/// One old device reached directly, and its tunnel.
async fn one_device() -> (TestSshServer, World, Open) {
    let router = old_router().await;
    let world = World::new(&[("r1.yaml", host(&router, LEGACY))]);
    let open = world.open(&["r1.yaml"]).await;
    (router, world, open)
}

struct Open {
    tunnels: Tunnels,
    events: Arc<Mutex<Vec<TunnelEvent>>>,
    _manager: SessionManager,
}

/// Where a script connects to, and what with.
struct Door {
    port: u16,
    host_keys: Vec<String>,
    login: TunnelLogin,
}

impl Open {
    fn state(&self, host: &str) -> &TunnelState {
        let mut status = self.tunnels.status().iter();
        let status = status.find(|status| status.host.as_str() == host);
        &status.expect("it is listed").state
    }

    fn door(&self, host: &str) -> Door {
        match self.state(host) {
            TunnelState::Listening {
                port,
                host_keys,
                login: Some(login),
                ..
            } => Door {
                port: *port,
                host_keys: host_keys.clone(),
                login: login.clone(),
            },
            other => panic!("{host} is not logged in to: {other:?}"),
        }
    }

    fn failures(&self) -> Vec<String> {
        let events = self.events.lock().unwrap();
        let failures = events.iter().filter_map(|event| match event {
            TunnelEvent::Failed { reason, .. } => Some(reason.clone()),
            _ => None,
        });
        failures.collect()
    }

    async fn failure(&self, wanted: &str) {
        let until = Instant::now() + SOON;
        while !self.failures().iter().any(|reason| reason.contains(wanted)) {
            let heard = self.failures();
            assert!(Instant::now() < until, "no {wanted:?}, only {heard:?}");
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }
}

async fn soon(true_at_last: impl Fn() -> bool) {
    let until = Instant::now() + SOON;
    while !true_at_last() {
        assert!(Instant::now() < until, "it never came to that");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

/// The script's side: russh as it comes, without outdated algorithms.
#[derive(Default)]
struct Script {
    shown: Arc<Mutex<Option<String>>>,
}

impl client::Handler for Script {
    type Error = russh::Error;

    async fn check_server_key(
        &mut self,
        key: &PublicKeyOrCertificate,
    ) -> Result<bool, Self::Error> {
        if let PublicKeyOrCertificate::PublicKey { key, .. } = key {
            *self.shown.lock().unwrap() = Some(openssh(key));
        }
        Ok(true)
    }
}

fn openssh(key: &PublicKey) -> String {
    let text = key.to_openssh().unwrap();
    let parts: Vec<&str> = text.split_whitespace().take(2).collect();
    parts.join(" ")
}

impl Door {
    async fn connect(&self) -> Handle<Script> {
        let script = Script::default();
        let shown = script.shown.clone();
        let config = Arc::new(client::Config::default());
        let handle = client::connect(config, ("127.0.0.1", self.port), script)
            .await
            .unwrap();
        // As the library checks it.
        assert_eq!(shown.lock().unwrap().iter().collect::<Vec<_>>(), {
            self.host_keys.iter().collect::<Vec<_>>()
        });
        handle
    }

    async fn try_login(&self, password: &str) -> Result<Handle<Script>, String> {
        let mut handle = self.connect().await;
        let user = &self.login.username;
        match handle.authenticate_password(user, password).await {
            Ok(result) if result.success() => Ok(handle),
            other => Err(format!("{other:?}")),
        }
    }

    async fn log_in(&self) -> Handle<Script> {
        self.try_login(&self.login.password).await.unwrap()
    }

    /// Logged in, with a shell at its prompt.
    async fn shell(&self) -> (Handle<Script>, Channel<client::Msg>) {
        let handle = self.log_in().await;
        let mut channel = handle.channel_open_session().await.unwrap();
        channel
            .request_pty(true, "vt100", 80, 24, 0, 0, &[])
            .await
            .unwrap();
        channel.request_shell(true).await.unwrap();
        until(&mut channel, "r1# ").await;
        (handle, channel)
    }
}

/// What the script reads up to and with `end`.
async fn until(channel: &mut Channel<client::Msg>, end: &str) -> String {
    let mut read = Vec::new();
    tokio::time::timeout(SOON, async {
        while !read.ends_with(end.as_bytes()) {
            match channel.wait().await {
                Some(ChannelMsg::Data { data }) => read.extend_from_slice(&data),
                Some(_) => {}
                None => panic!("it ended: {:?}", String::from_utf8_lossy(&read)),
            }
        }
    })
    .await
    .unwrap_or_else(|_| panic!("only {:?}", String::from_utf8_lossy(&read)));
    String::from_utf8(read).unwrap()
}

async fn type_line(channel: &Channel<client::Msg>, line: &str) {
    channel
        .data_bytes(format!("{line}\r").into_bytes())
        .await
        .unwrap();
}

/// The device has nothing newer than SHA-1 and CBC, the script nothing older
/// than what is current: it works on the device all the same, and who runs it
/// is told of the algorithms once.
#[tokio::test]
async fn a_script_reaches_a_device_with_only_outdated_algorithms() {
    let (router, _world, open) = one_device().await;
    let door = open.door("r1.yaml");
    assert_eq!(router.connections(), 0, "nothing before the script does");
    assert_ne!(door.host_keys, [openssh(router.host_key())]);
    assert_ne!(door.login.password, PASSWORD);
    match open.state("r1.yaml") {
        TunnelState::Listening {
            address,
            device_host_keys,
            ..
        } => {
            assert_eq!(address, "127.0.0.1");
            assert_eq!(device_host_keys, &[openssh(router.host_key())]);
        }
        other => panic!("{other:?}"),
    }
    for _ in 0..2 {
        let (_handle, mut channel) = door.shell().await;
        type_line(&channel, "lines 3").await;
        assert!(until(&mut channel, "r1# ").await.contains("line 3"));
    }
    assert_eq!(router.logins(), 2, "one for each of the script's");
    let events = open.events.lock().unwrap().clone();
    let told = events.iter().filter_map(|event| match event {
        TunnelEvent::Outdated { algorithms, .. } => Some((algorithms, event.to_string())),
        _ => None,
    });
    let told: Vec<_> = told.collect();
    let [(algorithms, text)] = told.as_slice() else {
        panic!("{events:?}");
    };
    assert!(algorithms.iter().any(|name| name == "aes128-cbc"));
    assert!(text.contains("outdated algorithms"), "{text}");
}

/// Without being asked to, tunnels are as they were.
#[tokio::test]
async fn only_hosts_with_legacy_crypto_on_are_logged_in_to() {
    let router = old_router().await;
    let world = World::new(&[
        ("r1.yaml", host(&router, LEGACY)),
        ("r2.yaml", host(&router, "")),
        (
            "r3.yaml",
            host(&router, "legacy_crypto: true\nprotocol: telnet\n"),
        ),
    ]);
    let hosts = ["r1.yaml", "r2.yaml", "r3.yaml"].map(HostId::new);
    let profiles = Profiles::new(&world.store, &world.workspace);
    let plain = tunnel::plan(&world.workspace, &profiles, &world.known_hosts, &hosts, &[]);
    assert_eq!(plain, TunnelPlan::default());
    let asked = tunnel::plan_logging_in(
        &world.workspace,
        &profiles,
        &world.known_hosts,
        &hosts,
        &[830],
    );
    let [Planned::Ready(request)] = asked.hosts.as_slice() else {
        panic!("{asked:?}");
    };
    assert_eq!(request.host, hosts[0]);
    assert!(request.login.is_some());
    assert!(request.ports.is_empty(), "they need no tunnel");
    assert_eq!(
        tunnel::tunnelled_logging_in(&world.workspace, &hosts),
        [hosts[0].clone()]
    );
}

/// Only the tunnel's own login opens it, and nothing reaches the device for
/// any other.
#[tokio::test]
async fn a_wrong_login_never_reaches_the_device() {
    let (router, _world, open) = one_device().await;
    let door = open.door("r1.yaml");
    door.try_login(PASSWORD).await.err().expect("refused");
    let mut handle = door.connect().await;
    for user in ["root", USERNAME, &door.login.username] {
        let taken = handle.authenticate_password(user, PASSWORD).await;
        assert!(!taken.is_ok_and(|result| result.success()));
    }
    soon(|| handle.is_closed()).await;
    let mut handle = door.connect().await;
    let taken = handle.authenticate_none(&door.login.username).await;
    assert!(!taken.is_ok_and(|result| result.success()));
    assert!(handle.channel_open_session().await.is_err());
    assert_eq!(router.connections(), 0);
    // Nobody finds it where it is written out.
    let shown = format!("{:?}", open.tunnels.status());
    assert!(!shown.contains(&door.login.password), "{shown}");
}

/// The login of one tunnel opens no other.
#[tokio::test]
async fn each_host_has_a_login_and_a_key_of_its_own() {
    let router = old_router().await;
    let files = ["r1.yaml", "r2.yaml"].map(|name| (name, host(&router, LEGACY)));
    let world = World::new(&files);
    let open = world.open(&["r1.yaml", "r2.yaml"]).await;
    let (first, second) = (open.door("r1.yaml"), open.door("r2.yaml"));
    assert_ne!(first.host_keys, second.host_keys);
    assert!(second.try_login(&first.login.password).await.is_err());
    assert_eq!(router.connections(), 0);
}

/// A device that refuses the login refuses the script's, once: neither it nor
/// a device with the same profile is sent the password again (#488).
#[tokio::test]
async fn a_refused_password_is_sent_once() {
    let (first, second) = (old_router().await, old_router().await);
    let wrong = |server: &TestSshServer| host(server, LEGACY).replace(": lab", ": wrong");
    let world = World::new(&[("r1.yaml", wrong(&first)), ("r2.yaml", wrong(&second))]);
    let open = world.open(&["r1.yaml", "r2.yaml"]).await;
    let door = open.door("r1.yaml");
    assert!(door.try_login(&door.login.password).await.is_err());
    open.failure("authentication failed").await;
    let sent = first.quirks().passwords_sent();
    assert_eq!(sent, 1);
    assert!(door.try_login(&door.login.password).await.is_err());
    open.failure("not tried again").await;
    let door = open.door("r2.yaml");
    assert!(door.try_login(&door.login.password).await.is_err());
    assert_eq!(first.quirks().passwords_sent(), 1);
    assert_eq!(second.quirks().passwords_sent(), 0, "{:?}", open.failures());
}

/// Nor is one that hangs up on it: it may have counted it.
#[tokio::test]
async fn a_device_that_hangs_up_on_the_login_is_not_tried_again() {
    let (router, _world, open) = one_device().await;
    router
        .quirks()
        .misbehave_at(Stage::Login, Misbehaviour::Close);
    let door = open.door("r1.yaml");
    for _ in 0..2 {
        assert!(door.try_login(&door.login.password).await.is_err());
    }
    open.failure("not tried again").await;
    assert_eq!(router.connections(), 1);
}

/// A login that asks for a code asks nobody.
#[tokio::test]
async fn a_login_question_is_refused() {
    let router = old_router().await;
    let asked = host(&router, LEGACY).replace(": lab", ": asked");
    let world = World::new(&[("r1.yaml", asked)]);
    let open = world.open(&["r1.yaml"]).await;
    let door = open.door("r1.yaml");
    assert!(door.try_login(&door.login.password).await.is_err());
    open.failure("Verification code").await;
}

/// A device that cannot be reached is not told as a wrong password, and the
/// next connection tries again.
#[tokio::test]
async fn a_device_out_of_reach_refuses_the_channels() {
    let mut router = old_router().await;
    let known_hosts = KnownHosts::in_memory();
    let port = router.port();
    let trusted = known_hosts.remember("127.0.0.1", port, router.host_key());
    trusted.unwrap();
    let world = World {
        known_hosts,
        ..World::new(&[("r1.yaml", host(&router, LEGACY))])
    };
    let open = world.open(&["r1.yaml"]).await;
    let door = open.door("r1.yaml");
    // Another key than the one that is trusted: no login is sent.
    router.replace_with_new_host_key().await;
    let handle = door.log_in().await;
    assert!(handle.channel_open_session().await.is_err());
    open.failure("host key").await;
    assert_eq!(router.quirks().passwords_sent(), 0);
}

/// One with no trusted key, or no stored login, is left to the script as
/// before, and why is said.
#[tokio::test]
async fn a_device_that_cannot_be_logged_in_to_is_left_to_the_script() {
    let stranger = old_router().await;
    let world = World::new(&[
        ("r1.yaml", host(&stranger, LEGACY)),
        (
            "r2.yaml",
            host(&stranger, LEGACY).replace(": lab", ": gone"),
        ),
    ]);
    let open = world.open(&["r2.yaml"]).await;
    let TunnelState::Direct { legacy_login_error } = open.state("r2.yaml") else {
        panic!("{:?}", open.state("r2.yaml"));
    };
    assert!(legacy_login_error.contains("gone"), "{legacy_login_error}");

    let empty = TempDir::new().unwrap();
    let world = World {
        known_hosts: KnownHosts::in_data_folder(empty.path()),
        ..world
    };
    let open = world.open(&["r1.yaml"]).await;
    let TunnelState::Direct { legacy_login_error } = open.state("r1.yaml") else {
        panic!("{:?}", open.state("r1.yaml"));
    };
    assert!(
        legacy_login_error.contains("has not trusted its host key"),
        "{legacy_login_error}"
    );
    assert_eq!(stranger.connections(), 0);
}

/// Behind a jump host: one login there for all of the script's connections,
/// and the device's other ports as before.
#[tokio::test]
async fn an_old_device_behind_a_jump_host() {
    let (bastion, router) = (TestSshServer::start().await, old_router().await);
    let api = TcpService::echo("api").await;
    let behind = |profile: &str| {
        host(&router, "legacy_crypto: true\njump_host: bastion.yaml\n").replace(": lab", profile)
    };
    let world = World::new(&[
        ("bastion.yaml", host(&bastion, "")),
        ("r1.yaml", behind(": lab")),
        ("r2.yaml", behind(": gone")),
    ]);
    let hosts = ["r1.yaml", "r2.yaml"];
    let open = world
        .open_with(&hosts, &[api.port()], TunnelOptions::default())
        .await;
    let door = open.door("r1.yaml");
    let (_one, mut first) = door.shell().await;
    let (_two, _second) = door.shell().await;
    type_line(&first, "lines 2").await;
    assert!(until(&mut first, "r1# ").await.contains("line 2"));
    assert_eq!((bastion.logins(), router.logins()), (1, 2));
    match open.state("r1.yaml") {
        TunnelState::Listening { extra_ports, .. } => {
            assert_eq!(extra_ports.keys().collect::<Vec<_>>(), [&api.port()]);
        }
        other => panic!("{other:?}"),
    }
    // Without a stored login it has the tunnel it always had.
    match open.state("r2.yaml") {
        TunnelState::Listening {
            host_keys,
            login: None,
            legacy_login_error: Some(why),
            ..
        } => {
            assert_eq!(host_keys, &[openssh(router.host_key())]);
            assert!(why.contains("gone"), "{why}");
        }
        other => panic!("{other:?}"),
    }
}

/// What a session is made of goes both ways: the terminal's size, a refused
/// command, how the shell ended. That is an ordinary end.
#[tokio::test]
async fn a_session_is_carried_whole() {
    let (router, _world, open) = one_device().await;
    let door = open.door("r1.yaml");
    let (handle, mut channel) = door.shell().await;
    channel.window_change(132, 50, 0, 0).await.unwrap();
    type_line(&channel, "size").await;
    let size = until(&mut channel, "r1# ").await;
    assert!(size.contains("132x50"), "{size}");

    let mut command = handle.channel_open_session().await.unwrap();
    command.exec(true, "reload in 5").await.unwrap();
    assert!(matches!(command.wait().await, Some(ChannelMsg::Failure)));
    assert_eq!(router.exec_commands(), [b"reload in 5".to_vec()]);
    command.close().await.unwrap();

    type_line(&channel, "exit 7").await;
    let mut status = None;
    while let Some(message) = tokio::time::timeout(SOON, channel.wait()).await.unwrap() {
        if let ChannelMsg::ExitStatus { exit_status } = message {
            status = Some(exit_status);
        }
    }
    assert_eq!(status, Some(7));
    assert_eq!(open.failures(), Vec::<String>::new());
    // It goes nowhere but to the device's own sessions.
    let forwarded = handle
        .channel_open_direct_tcpip("127.0.0.1", 22, "127.0.0.1", 1)
        .await;
    assert!(forwarded.is_err());
    assert!(handle.tcpip_forward("127.0.0.1", 0).await.is_err());
    assert_eq!(router.forwarded(), 0);
}

/// Files too (NAPALM and Netmiko send them over a session of their own).
#[tokio::test]
async fn a_subsystem_is_carried() {
    let (router, world, open) = one_device().await;
    let files = world._temp.path().join("flash");
    std::fs::create_dir_all(&files).unwrap();
    std::fs::write(files.join("startup-config"), vec![b'x'; 3_000_000]).unwrap();
    router.serve_sftp(&files);
    let handle = open.door("r1.yaml").log_in().await;
    let channel = handle.channel_open_session().await.unwrap();
    channel.request_subsystem(true, "sftp").await.unwrap();
    let sftp = russh_sftp::client::SftpSession::new(channel.into_stream())
        .await
        .unwrap();
    let read = sftp.read("startup-config").await.unwrap();
    assert_eq!(read.len(), 3_000_000);
    sftp.write("startup-config", &[]).await.ok();
}

/// Types 3000 commands without reading, as the device answers each.
async fn paste_and_read(channel: Channel<client::Msg>) {
    let (mut reading, writing) = channel.split();
    let typing = tokio::spawn(async move {
        for _ in 0..3_000 {
            writing.data_bytes(b"lines 20\r".to_vec()).await.unwrap();
        }
        writing.data_bytes(b"lines 21\r".to_vec()).await.unwrap();
        writing
    });
    let mut total = 0;
    let mut last = Vec::new();
    let read = async {
        while !String::from_utf8_lossy(&last).contains("line 21") {
            if let Some(ChannelMsg::Data { data }) = reading.wait().await {
                total += data.len();
                last.extend_from_slice(&data);
                let old = last.len().saturating_sub(200);
                last.drain(..old);
            }
        }
    };
    if tokio::time::timeout(SOON, read).await.is_err() {
        panic!(
            "stuck after {total} bytes: {:?}",
            String::from_utf8_lossy(&last)
        );
    }
    typing.await.unwrap();
}

/// A way to `port` that takes 32 KiB every 20 ms from it, and holds little.
async fn slowly(port: u16) -> u16 {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let here = listener.local_addr().unwrap().port();
    tokio::spawn(async move {
        let (script, _) = listener.accept().await.unwrap();
        let socket = tokio::net::TcpSocket::new_v4().unwrap();
        socket.set_recv_buffer_size(32 * 1024).unwrap();
        let tunnel = socket.connect(([127, 0, 0, 1], port).into()).await.unwrap();
        let (mut from_script, mut to_script) = script.into_split();
        let (mut from_tunnel, mut to_tunnel) = tunnel.into_split();
        tokio::spawn(async move { tokio::io::copy(&mut from_script, &mut to_tunnel).await });
        let mut buffer = vec![0; 32 * 1024];
        while let Ok(read @ 1..) = from_tunnel.read(&mut buffer).await {
            to_script.write_all(&buffer[..read]).await.unwrap();
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    });
    here
}

/// The device ends its connection as soon as it has said all: a script that
/// is far behind still gets the whole of it.
#[tokio::test]
async fn a_slow_script_gets_all_that_a_device_said_before_it_left() {
    let (_router, _world, open) = one_device().await;
    let mut door = open.door("r1.yaml");
    door.port = slowly(door.port).await;
    let (_handle, mut channel) = door.shell().await;
    type_line(&channel, "burst 200000 bye").await;
    let (mut read, mut status) = (Vec::new(), None);
    while let Some(message) = tokio::time::timeout(SOON, channel.wait()).await.unwrap() {
        match message {
            ChannelMsg::Data { data } => read.extend_from_slice(&data),
            ChannelMsg::ExitStatus { exit_status } => status = Some(exit_status),
            _ => {}
        }
    }
    let said = String::from_utf8(read).unwrap();
    assert!(said.trim_end().ends_with("line 200000"), "{}", said.len());
    assert_eq!(status, Some(0));
    assert_eq!(open.failures(), Vec::<String>::new());
}

/// The script goes as soon as it has typed its last command, though the
/// device takes longer over what came before than a silent one is given: the
/// device gets it.
#[tokio::test]
async fn the_last_command_of_a_script_that_leaves_arrives() {
    let router = TestSshServer::start_small_device("r1", old_device(), 4096).await;
    let world = World::new(&[("r1.yaml", host(&router, LEGACY))]);
    let open = world.open(&["r1.yaml"]).await;
    let door = open.door("r1.yaml");
    router
        .quirks()
        .read_input_slowly(Duration::from_millis(250));
    let handle = door.log_in().await;
    let channel = handle.channel_open_session().await.unwrap();
    channel.request_shell(false).await.unwrap();
    // More than the device takes at once, so that some still waits here.
    type_line(&channel, "hang").await;
    channel.data_bytes(vec![b'x'; 100_000]).await.unwrap();
    channel.data_bytes(vec![0x03]).await.unwrap();
    type_line(&channel, "configure ip domain-lookup").await;
    channel.close().await.unwrap();
    drop(channel);
    let by = russh::Disconnect::ByApplication;
    handle.disconnect(by, "", "").await.unwrap();
    drop(handle);
    soon(|| router.connections_alive() == 0).await;

    let (_handle, mut channel) = door.shell().await;
    type_line(&channel, "terminal length 0").await;
    until(&mut channel, "r1# ").await;
    type_line(&channel, "show running-config").await;
    let shown = until(&mut channel, "r1# ").await;
    assert!(shown.contains("ip domain-lookup"), "{shown}");
}

/// The script goes while the device takes nothing more: the login does not stay
/// open for ever, and what was lost is said.
async fn leave_a_hung_device(sent: usize, reset: bool) -> String {
    let router = TestSshServer::start_small_device("r1", old_device(), 4096).await;
    let world = World::new(&[("r1.yaml", host(&router, LEGACY))]);
    let options = TunnelOptions {
        unread: UnreadLimits {
            stalled: Duration::from_secs(1),
            ..UnreadLimits::default()
        },
        ..TunnelOptions::default()
    };
    let open = world.open_with(&["r1.yaml"], &[], options).await;
    let mut door = open.door("r1.yaml");
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let tunnel = std::mem::replace(&mut door.port, listener.local_addr().unwrap().port());
    let script = tokio::spawn(async move {
        let (mut here, _) = listener.accept().await.unwrap();
        let there = tokio::net::TcpStream::connect(("127.0.0.1", tunnel));
        let mut there = there.await.unwrap();
        if reset {
            there.set_zero_linger().unwrap();
        }
        let _ = tokio::io::copy_bidirectional(&mut here, &mut there).await;
    });
    let (_handle, channel) = door.shell().await;
    router.quirks().read_input_slowly(Duration::from_secs(12));
    tokio::spawn(async move {
        let _ = channel.data_bytes(vec![b'x'; sent]).await;
    });
    tokio::time::sleep(Duration::from_secs(1)).await;
    script.abort();
    open.failure("the device").await;
    soon(|| router.connections_alive() == 0).await;
    let mut failures = open.failures();
    assert_eq!(failures.len(), 1, "{failures:?}");
    failures.remove(0)
}

#[tokio::test]
async fn a_script_that_leaves_a_hung_device() {
    let said = leave_a_hung_device(100_000, false).await;
    assert!(said.contains("did not take all that it had sent"), "{said}");
}

/// The same with more under way than there is room for. Whether it then shows
/// that the script has gone is up to the system.
#[tokio::test]
async fn a_script_that_leaves_a_hung_device_in_an_upload() {
    let said = leave_a_hung_device(16_000_000, false).await;
    let either = [
        "the device took nothing more",
        "did not take all that it had sent",
    ];
    assert!(either.iter().any(|one| said.contains(one)), "{said}");
}

/// A connection that is reset, as by a script that is killed, shows even then.
#[tokio::test]
async fn a_script_that_is_cut_off_from_a_hung_device_in_an_upload() {
    let said = leave_a_hung_device(16_000_000, true).await;
    assert!(said.contains("did not take all that it had sent"), "{said}");
}

/// Whoever breaks off before it has shown the login is not kept: its sockets
/// are this computer's.
#[tokio::test]
async fn connections_that_never_log_in_are_closed() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let (router, _world, open) = one_device().await;
    let door = open.door("r1.yaml");
    let mut held = Vec::new();
    for _ in 0..40 {
        let mut socket = tokio::net::TcpStream::connect(("127.0.0.1", door.port))
            .await
            .unwrap();
        let _ = socket.write_all(b"SSH-2.0-x\r\n\xff\xff\xff\xffxxxx").await;
        held.push(socket);
    }
    open.failure("had not shown the login").await;
    // Each hears of its end; soon after, the server lets go of it too.
    for socket in &mut held {
        let read = async { while matches!(socket.read(&mut [0; 4096]).await, Ok(1..)) {} };
        tokio::time::timeout(SOON, read).await.unwrap();
    }
    let gone = |socket: &tokio::net::TcpStream| {
        let written = socket.try_write(b"x");
        matches!(written, Err(error) if error.kind() != std::io::ErrorKind::WouldBlock)
    };
    let until = Instant::now() + SOON;
    while !held.iter().all(gone) {
        assert!(Instant::now() < until, "some are still held");
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert_eq!(router.connections(), 0);
    door.shell().await;
}

/// A lot both ways at once: neither side's connection waits for the other's.
#[tokio::test]
async fn a_long_paste_while_the_device_prints() {
    let (_router, _world, open) = one_device().await;
    let (_handle, channel) = open.door("r1.yaml").shell().await;
    paste_and_read(channel).await;
}

/// A script that reads nothing is cut off, not left to fill the memory.
#[tokio::test]
async fn a_script_that_reads_nothing_is_cut_off() {
    let router = old_router().await;
    let world = World::new(&[("r1.yaml", host(&router, LEGACY))]);
    let options = TunnelOptions {
        unread: UnreadLimits {
            limit: 256 * 1024,
            stalled: Duration::from_millis(500),
            ..UnreadLimits::default()
        },
        ..TunnelOptions::default()
    };
    let open = world.open_with(&["r1.yaml"], &[], options).await;
    let (handle, channel) = open.door("r1.yaml").shell().await;
    type_line(&channel, "flood").await;
    open.failure("did not read its output in time").await;
    drop(channel);
    soon(|| handle.is_closed()).await;
    soon(|| router.connections_alive() == 0).await;
}

/// The device goes away in the middle: the script is cut off, and why is
/// said.
#[tokio::test]
async fn a_lost_device_ends_the_scripts_connection() {
    let (router, _world, open) = one_device().await;
    let (handle, _channel) = open.door("r1.yaml").shell().await;
    router.sever_connections();
    soon(|| handle.is_closed()).await;
    open.failure("was lost before it had sent everything").await;
}

/// The script goes away while the device takes its time over the login: so
/// does the login.
#[tokio::test]
async fn a_script_that_leaves_takes_its_login_along() {
    let (router, _world, open) = one_device().await;
    router
        .quirks()
        .misbehave_at(Stage::Login, Misbehaviour::Pause(Duration::from_secs(300)));
    let door = open.door("r1.yaml");
    let mut handle = door.connect().await;
    let login = (door.login.username.clone(), door.login.password.clone());
    let asking =
        tokio::spawn(async move { handle.authenticate_password(login.0, login.1).await.is_ok() });
    soon(|| router.connections_alive() == 1).await;
    asking.abort();
    soon(|| router.connections_alive() == 0).await;
}

/// The tunnels end: so do the script's connections and the device's, and
/// nobody listens any more.
#[tokio::test]
async fn closing_the_tunnels_ends_the_devices_connections() {
    let (router, _world, open) = one_device().await;
    let door = open.door("r1.yaml");
    let (handle, _channel) = door.shell().await;
    drop(open.tunnels);
    soon(|| handle.is_closed()).await;
    soon(|| router.connections_alive() == 0).await;
    let config = Arc::new(client::Config::default());
    let again = client::connect(config, ("127.0.0.1", door.port), Script::default());
    assert!(tokio::time::timeout(SOON, again).await.unwrap().is_err());
}
