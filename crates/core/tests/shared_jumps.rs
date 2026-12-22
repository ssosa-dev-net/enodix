//! Connections to jump hosts, logged in to once and used again (#125):
//! what goes over one, what never does, how long it lasts, and what ends
//! it. Against in-process test servers; how often a bastion was logged in
//! to is what a user would feel as "another code".

mod support;

use std::fs;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use enodix_core::credentials::{
    vault_file, ActiveStore, AuthDraft, CredentialProfile, CredentialStore, MemoryStore, Moment,
    ProfileAuth, ProfileDraft, Profiles, VaultLocker,
};
use enodix_core::files::FileConnection;
use enodix_core::known_hosts::{KnownHosts, FILE_NAME};
use enodix_core::session::{
    system_ssh_target, ClientAlgorithms, CloseReason, ForwardConnectionEvent, ForwardConnections,
    HostKeyDecision, HostWay, JumpSharing, JumpUse, OpenError, OpenOptions, RemoteForwardDecision,
    SessionEvent, SessionEvents, SessionId, SessionManager, SessionState, SessionTarget,
    SharedJumpsInUse, SshAgent, SshAuth, TerminalSize, UnreadLimits,
};
use enodix_core::tunnel::{self, TunnelOptions, TunnelState, Tunnels};
use enodix_core::workspace::{HostId, Workspace};
use russh::keys::ssh_key::certificate::CertType;
use support::agent::TestAgent;
use support::proxy::LinkProxy;
use support::raw::RawDevice;
use support::tcp::TcpService;
use support::telnet::{TestTelnetServer, USERNAME_PROMPT};
use support::{
    next_host_key_question, next_prompt, output_ending_with, output_until_closed, Stage,
    TestSshServer, CERT_USERNAME, ONE_TIME_CODE, OTP_USERNAME, PASSWORD, PROMPT, USERNAME,
};
use tempfile::TempDir;
use tokio::io::AsyncReadExt;
use tokio::net::TcpStream;

const SIZE: TerminalSize = TerminalSize { cols: 80, rows: 24 };

/// How long anything here may take.
const SOON: Duration = Duration::from_secs(20);

/// A workspace whose hosts are reached through its bastions, with the app's
/// session manager.
struct Site {
    temp: TempDir,
    workspace: Workspace,
    store: MemoryStore,
    manager: SessionManager,
    known_hosts: KnownHosts,
}

fn host(port: u16, extra: &str) -> String {
    format!("address: 127.0.0.1\nport: {port}\n{extra}")
}

fn profile(name: &str, username: &str, password: &str) -> CredentialProfile {
    CredentialProfile {
        name: name.into(),
        username: username.into(),
        auth: ProfileAuth::Password {
            password: password.into(),
        },
        enable_secret: None,
    }
}

impl Site {
    /// The hosts in `files`, with the profiles `lab` (every device's) and
    /// `bastion` (a password), and `servers`' keys known.
    fn new(files: &[(&str, String)], servers: &[&TestSshServer]) -> Self {
        let temp = TempDir::new().unwrap();
        let root = temp.path().join("site");
        fs::create_dir_all(&root).unwrap();
        for (path, text) in files {
            fs::write(root.join(path), text).unwrap();
        }
        let workspace = Workspace::open(&root).unwrap();
        assert!(
            workspace.problems().is_empty(),
            "{:?}",
            workspace.problems()
        );
        let known_hosts = KnownHosts::in_data_folder(&temp.path().join("data"));
        for server in servers {
            known_hosts
                .remember("127.0.0.1", server.port(), server.host_key())
                .unwrap();
        }
        let site = Self {
            manager: SessionManager::new(known_hosts.clone()),
            temp,
            workspace,
            store: MemoryStore::new(),
            known_hosts,
        };
        site.put(profile("lab", USERNAME, PASSWORD));
        site.put(profile("bastion", USERNAME, PASSWORD));
        site
    }

    /// `router.yaml` and `switch.yaml` behind `bastion.yaml`.
    fn two_behind(bastion: &TestSshServer, router: &TestSshServer, switch: &TestSshServer) -> Self {
        Self::new(
            &[
                (
                    "bastion.yaml",
                    host(bastion.port(), "credential_profile: bastion\n"),
                ),
                ("router.yaml", behind("bastion", router.port(), "")),
                ("switch.yaml", behind("bastion", switch.port(), "")),
            ],
            &[bastion, router, switch],
        )
    }

    fn put(&self, profile: CredentialProfile) {
        self.store
            .put(&self.workspace.credential_scope(), &profile)
            .unwrap();
    }

    fn profiles(&self) -> Profiles<'_> {
        Profiles::new(&self.store, &self.workspace).with_shared_jumps(&self.manager.shared_jumps())
    }

    fn ssh(&self, id: &str) -> SessionTarget {
        SessionTarget::Ssh(self.profiles().profile_target(&HostId::new(id)).unwrap())
    }

    fn telnet(&self, id: &str) -> SessionTarget {
        SessionTarget::Telnet(self.profiles().telnet_target(&HostId::new(id)).unwrap())
    }

    fn open(&self, target: SessionTarget) -> Tab {
        self.open_using(target, JumpUse::default())
    }

    fn open_using(&self, target: SessionTarget, jumps: JumpUse) -> Tab {
        let options = OpenOptions {
            jumps,
            ..OpenOptions::default()
        };
        let (id, events) = self.manager.open_with(target, SIZE, options);
        Tab {
            manager: self.manager.clone(),
            id,
            events,
        }
    }

    /// A terminal on `id`, up to its prompt.
    async fn terminal(&self, id: &str) -> Tab {
        let mut tab = self.open(self.ssh(id));
        tab.connected().await;
        tab
    }

    /// How many connections are kept.
    fn kept(&self) -> usize {
        self.manager.shared_jumps().list().len()
    }
}

/// A host file for a device behind the jump host `via`.
fn behind(via: &str, port: u16, extra: &str) -> String {
    host(
        port,
        &format!("credential_profile: lab\njump_host: {via}.yaml\n{extra}"),
    )
}

/// A session, as its tab sees it.
struct Tab {
    manager: SessionManager,
    id: SessionId,
    events: SessionEvents,
}

impl Tab {
    /// Its events until `done` finds what it looks for; output is taken.
    async fn until<T>(
        &mut self,
        what: &str,
        mut done: impl FnMut(&SessionEvent) -> Option<T>,
    ) -> T {
        let looking = async {
            loop {
                let Some(event) = self.events.next().await else {
                    panic!("the session ended: never {what}");
                };
                if let SessionEvent::Output(bytes) = &event {
                    self.events.acknowledge(bytes.len());
                }
                if let Some(found) = done(&event) {
                    return found;
                }
            }
        };
        tokio::time::timeout(SOON, looking)
            .await
            .unwrap_or_else(|_| panic!("never {what}"))
    }

    /// Connected, with nothing asked; its output so far.
    async fn connected(&mut self) -> String {
        let mut shown = Vec::new();
        self.until("connected", |event| match event {
            SessionEvent::State(SessionState::Connected) => Some(()),
            SessionEvent::State(SessionState::Connecting) => None,
            SessionEvent::Output(bytes) => {
                shown.extend_from_slice(bytes);
                None
            }
            SessionEvent::State(_) | SessionEvent::Prompt(_) | SessionEvent::HostKey(_) => {
                panic!("expected it connected, got {event:?}")
            }
            _ => None,
        })
        .await;
        String::from_utf8_lossy(&shown).into_owned()
    }

    /// Why it was not opened, whatever it asked before.
    async fn failed(&mut self) -> OpenError {
        let reason = self
            .until("closed", |event| match event {
                SessionEvent::State(SessionState::Closed(reason)) => Some(reason.clone()),
                _ => None,
            })
            .await;
        match reason {
            CloseReason::Failed(error) => error,
            other => panic!("expected a failure, got {other:?}"),
        }
    }

    async fn closed(&mut self) -> CloseReason {
        output_until_closed(&mut self.events, SOON).await.1
    }

    /// Whether its device still answers.
    async fn works(&mut self) {
        self.manager.write(self.id, b"size\r".to_vec()).unwrap();
        output_ending_with(&mut self.events, PROMPT).await;
    }

    /// Answers the bastion's question with the one-time code.
    async fn code(&mut self) {
        self.until("asked for a code", |event| match event {
            SessionEvent::Prompt(_) => Some(()),
            SessionEvent::State(SessionState::Closed(_)) => panic!("{event:?}"),
            _ => None,
        })
        .await;
        self.manager
            .answer(self.id, vec![ONE_TIME_CODE.into()])
            .unwrap();
    }

    fn close(self) {
        self.manager.close(self.id).unwrap();
    }
}

async fn eventually(what: &str, check: impl Fn() -> bool) {
    let deadline = Instant::now() + SOON;
    while !check() {
        assert!(Instant::now() < deadline, "never: {what}");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

async fn three() -> [TestSshServer; 3] {
    [
        TestSshServer::start().await,
        TestSshServer::start().await,
        TestSshServer::start().await,
    ]
}

// ---- What goes over one ----

#[tokio::test]
async fn one_code_serves_every_terminal_through_the_bastion() {
    let [bastion, router, switch] = three().await;
    let site = Site::two_behind(&bastion, &router, &switch);
    site.put(profile("bastion", OTP_USERNAME, PASSWORD));

    let mut first = site.open(site.ssh("router.yaml"));
    first.code().await;
    let own = first.connected().await;
    assert!(!own.contains("shared connection"), "{own:?}");

    let mut second = site.open(site.ssh("switch.yaml"));
    let told = second.connected().await;
    assert!(
        told.contains("reached through the shared connection to bastion.yaml, logged in at"),
        "{told:?}"
    );
    assert!(told.contains(&format!("as {OTP_USERNAME}")), "{told:?}");
    first.works().await;
    second.works().await;

    assert_eq!(bastion.logins(), 1);
    assert_eq!(bastion.connections(), 1);
    let kept = site.manager.shared_jumps().list();
    assert_eq!(kept.len(), 1, "{kept:?}");
    assert_eq!(kept[0].hop.jump_host, "bastion.yaml");
    assert_eq!(kept[0].hop.user, OTP_USERNAME);
    assert_eq!(kept[0].sessions, 2);
    assert!(!kept[0].closing);
}

/// The one that logged in may go; the other goes on, and the bastion keeps
/// one channel only.
#[tokio::test]
async fn the_session_that_logged_in_may_close_first() {
    let [bastion, router, switch] = three().await;
    let site = Site::two_behind(&bastion, &router, &switch);
    let first = site.terminal("router.yaml").await;
    let mut second = site.terminal("switch.yaml").await;

    first.close();
    eventually("the first channel closes", || {
        bastion.quirks().forwards_open() == 1
    })
    .await;
    eventually("the router's connection ends", || {
        router.connections_alive() == 0
    })
    .await;
    second.works().await;
    assert_eq!(bastion.logins(), 1);
}

#[tokio::test]
async fn telnet_raw_and_file_connections_go_over_the_terminals_connection() {
    let bastion = TestSshServer::start().await;
    let router = TestSshServer::start().await;
    let console = TestTelnetServer::start().await;
    let raw = RawDevice::answering(b"ready", &[]).await;
    let files = TempDir::new().unwrap();
    router.serve_sftp(files.path());
    let site = Site::new(
        &[
            (
                "bastion.yaml",
                host(bastion.port(), "credential_profile: bastion\n"),
            ),
            ("router.yaml", behind("bastion", router.port(), "")),
            (
                "console.yaml",
                behind("bastion", console.port(), "protocol: telnet\n"),
            ),
            (
                "port.yaml",
                behind("bastion", raw.port(), "protocol: raw\n"),
            ),
        ],
        &[&bastion, &router],
    );
    let mut terminal = site.terminal("router.yaml").await;

    let mut telnet = site.open(site.telnet("console.yaml"));
    telnet.connected().await;
    output_ending_with(&mut telnet.events, USERNAME_PROMPT).await;
    let SessionTarget::Telnet(target) = site.telnet("port.yaml") else {
        unreachable!()
    };
    let mut port = site.open(SessionTarget::Raw(target));
    port.connected().await;
    output_ending_with(&mut port.events, b"ready").await;
    let SessionTarget::Ssh(target) = site.ssh("router.yaml") else {
        unreachable!()
    };
    let connection = FileConnection::open_unattended(target, site.known_hosts.clone())
        .await
        .unwrap();
    let shared = connection.shared_jumps();
    assert_eq!(shared.len(), 1, "{shared:?}");
    connection.start_sftp().await.unwrap().home().await.unwrap();

    assert_eq!(bastion.logins(), 1);
    assert_eq!(site.manager.shared_jumps().list()[0].sessions, 4);
    drop(connection);
    telnet.close();
    port.close();
    eventually("their channels close", || {
        bastion.quirks().forwards_open() == 1
    })
    .await;
    terminal.works().await;
}

/// The Forwards tab and tunnels go over it too; once the bastion opens no
/// more channels on it, a tunnel logs in anew.
#[tokio::test]
async fn port_forwards_and_tunnels_go_over_it() {
    let [bastion, router, switch] = three().await;
    bastion.quirks().most_forwards(3);
    let service = TcpService::echo("echo\n").await;
    let forwards = format!("forwards:\n  echo: L 0:127.0.0.1:{}\n", service.port());
    let site = Site::new(
        &[
            (
                "bastion.yaml",
                host(bastion.port(), "credential_profile: bastion\n"),
            ),
            ("router.yaml", behind("bastion", router.port(), &forwards)),
            ("switch.yaml", behind("bastion", switch.port(), "")),
        ],
        &[&bastion, &router, &switch],
    );
    let mut terminal = site.terminal("router.yaml").await;

    let id = HostId::new("router.yaml");
    let tabs = ForwardConnections::new(&site.manager);
    let session = site
        .profiles()
        .host_session(&id, HostWay::Ssh { typed: None })
        .unwrap();
    let forwards = site.workspace.resolve_host(&id).unwrap().port_forwards();
    let (tab, mut events) = tabs.open(session, forwards, tabs.locks(), None).unwrap();
    let listens = async {
        loop {
            match events.recv().await.expect("it goes on") {
                ForwardConnectionEvent::Connected { .. } => return,
                ForwardConnectionEvent::Forward { question } => {
                    let once = RemoteForwardDecision::OpenThisSession;
                    tabs.decide_forward(tab, question.id, &question.spec, once);
                }
                ForwardConnectionEvent::Failed { reason, .. } => panic!("{reason}"),
                _ => {}
            }
        }
    };
    tokio::time::timeout(SOON, listens).await.unwrap();
    assert_eq!(bastion.logins(), 1);

    let ids = [HostId::new("switch.yaml")];
    let plan = tunnel::plan(
        &site.workspace,
        &site.profiles(),
        &site.known_hosts,
        &ids,
        &[],
    );
    let known_hosts = site.known_hosts.clone();
    let tunnels = Tunnels::open(plan, known_hosts, TunnelOptions::default(), |_| {})
        .await
        .unwrap();
    let TunnelState::Listening { port, .. } = tunnels.status()[0].state else {
        panic!("{:?}", tunnels.status())
    };
    let mut carried = Vec::new();
    for logins in [1, 2, 2] {
        let mut socket = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
        let mut greeting = [0u8; 8];
        tokio::time::timeout(SOON, socket.read_exact(&mut greeting))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(&greeting, b"SSH-2.0-");
        assert_eq!(bastion.logins(), logins);
        carried.push(socket);
    }
    terminal.works().await;
}

/// The computer's own `ssh` program, for a device the app cannot speak to,
/// goes over it as well; when the bastion goes, its tab ends naming it
/// though the program itself does not notice.
#[tokio::test]
async fn the_system_ssh_client_goes_over_it() {
    let [bastion, router, switch] = three().await;
    let link = LinkProxy::to_ssh(&bastion).await;
    let site = Site::new(
        &[
            (
                "bastion.yaml",
                host(link.port(), "credential_profile: bastion\n"),
            ),
            ("router.yaml", behind("bastion", router.port(), "")),
            ("switch.yaml", behind("bastion", switch.port(), "")),
        ],
        &[&router, &switch],
    );
    site.known_hosts
        .remember("127.0.0.1", link.port(), bastion.host_key())
        .unwrap();
    let _terminal = site.terminal("router.yaml").await;
    let program = support::waiting_program(site.temp.path());
    let target = system_ssh_target(
        program.to_str(),
        &site
            .profiles()
            .system_ssh_host(&HostId::new("switch.yaml"))
            .unwrap(),
        Vec::new(),
        &ClientAlgorithms::default(),
    );
    let mut tab = site.open(SessionTarget::SystemSsh(target));
    tab.connected().await;
    assert_eq!(bastion.logins(), 1);
    link.cut();
    let reason = tab.closed().await;
    assert_eq!(
        reason.to_string(),
        "connection lost: the connection to the jump host bastion.yaml ended"
    );
}

/// A chain is shared as far as it is the same: the second bastion, reached
/// over the first, is logged in to once as well.
#[tokio::test]
async fn a_chain_of_two_is_shared_whole_and_in_part() {
    let [outer, inner, router] = three().await;
    let switch = TestSshServer::start().await;
    let site = Site::new(
        &[
            (
                "outer.yaml",
                host(outer.port(), "credential_profile: bastion\n"),
            ),
            (
                "inner.yaml",
                host(
                    inner.port(),
                    "credential_profile: bastion\njump_host: outer.yaml\n",
                ),
            ),
            ("router.yaml", behind("inner", router.port(), "")),
            ("switch.yaml", behind("outer", switch.port(), "")),
        ],
        &[&outer, &inner, &router, &switch],
    );
    let mut far = site.terminal("router.yaml").await;
    let mut near = site.terminal("switch.yaml").await;
    let mut again = site.terminal("router.yaml").await;
    for tab in [&mut far, &mut near, &mut again] {
        tab.works().await;
    }
    assert_eq!((outer.logins(), inner.logins()), (1, 1));
    assert_eq!(site.kept(), 2);
}

/// Several asked for at once: one logs in, the others wait and are told.
#[tokio::test]
async fn terminals_opened_together_wait_for_one_login() {
    let [bastion, router, switch] = three().await;
    let site = Site::two_behind(&bastion, &router, &switch);
    site.put(profile("bastion", OTP_USERNAME, PASSWORD));

    let mut first = site.open(site.ssh("router.yaml"));
    first
        .until("the first is asked", |event| {
            matches!(event, SessionEvent::Prompt(_)).then_some(())
        })
        .await;
    let mut second = site.open(site.ssh("switch.yaml"));
    let waiting = second
        .until("the second waits", |event| match event {
            SessionEvent::Waiting(Some(what)) => Some(what.clone()),
            SessionEvent::Prompt(_) => panic!("the second is asked too"),
            _ => None,
        })
        .await;
    assert!(waiting.contains("bastion.yaml"), "{waiting}");
    first
        .manager
        .answer(first.id, vec![ONE_TIME_CODE.into()])
        .unwrap();
    first.connected().await;
    second.connected().await;
    assert_eq!(bastion.logins(), 1);
}

/// The one being asked is closed: the next one is asked itself.
#[tokio::test]
async fn a_login_given_up_is_asked_of_the_next_that_waits() {
    let [bastion, router, switch] = three().await;
    let site = Site::two_behind(&bastion, &router, &switch);
    site.put(profile("bastion", OTP_USERNAME, PASSWORD));

    let mut first = site.open(site.ssh("router.yaml"));
    first
        .until("the first is asked", |event| {
            matches!(event, SessionEvent::Prompt(_)).then_some(())
        })
        .await;
    let mut second = site.open(site.ssh("switch.yaml"));
    second
        .until("the second waits", |event| {
            matches!(event, SessionEvent::Waiting(Some(_))).then_some(())
        })
        .await;
    first.close();
    second.code().await;
    second.connected().await;
    assert_eq!(bastion.logins(), 1);
}

/// One nobody sits at meets the question first: the tab that waited for it
/// is asked, and the unattended one ends saying what was asked.
#[tokio::test]
async fn a_question_nobody_can_answer_is_asked_of_a_tab_that_waits() {
    let [bastion, router, switch] = three().await;
    let site = Site::two_behind(&bastion, &router, &switch);
    site.put(profile("bastion", OTP_USERNAME, PASSWORD));
    bastion
        .quirks()
        .pause_at(Stage::Login, Duration::from_millis(500));

    let mut unattended = site.open_using(site.ssh("router.yaml"), JumpUse::unattended());
    eventually("it connects", || bastion.connections() == 1).await;
    let mut tab = site.open(site.ssh("switch.yaml"));
    tab.code().await;
    tab.connected().await;
    let error = unattended.failed().await;
    assert!(
        matches!(&error, OpenError::JumpHost { name, .. } if name == "bastion.yaml"),
        "{error:?}"
    );
    assert_eq!(bastion.logins(), 1);
}

// ---- What never does ----

/// Another password, user name, profile, setting or folder is another way:
/// each logs in for itself.
#[tokio::test]
async fn a_way_that_differs_in_anything_logs_in_for_itself() {
    let [bastion, router, switch] = three().await;
    let site = Site::two_behind(&bastion, &router, &switch);
    let mut first = site.terminal("router.yaml").await;
    assert_eq!(bastion.logins(), 1);

    // Another password, though the bastion takes only the right one.
    site.put(profile("bastion", USERNAME, "not this one"));
    let error = {
        let mut tab = site.open(site.ssh("switch.yaml"));
        tab.failed().await
    };
    assert!(
        matches!(&error, OpenError::JumpHost { error, .. } if **error == OpenError::AuthenticationFailed),
        "{error:?}"
    );
    // Another user name.
    site.put(profile("bastion", OTP_USERNAME, PASSWORD));
    let mut other_user = site.open(site.ssh("switch.yaml"));
    other_user.code().await;
    other_user.connected().await;
    assert_eq!(bastion.logins(), 2);
    // Another profile with the same login, and another setting of the
    // bastion.
    site.put(profile("bastion", USERNAME, PASSWORD));
    site.put(profile("second", USERNAME, PASSWORD));
    for (extra, logins) in [
        ("credential_profile: second\n", 3),
        ("credential_profile: bastion\nlegacy_crypto: true\n", 4),
    ] {
        let mut site = Site {
            temp: TempDir::new().unwrap(),
            workspace: Workspace::open(site.workspace.root()).unwrap(),
            store: MemoryStore::new(),
            manager: site.manager.clone(),
            known_hosts: site.known_hosts.clone(),
        };
        for name in ["lab", "bastion", "second"] {
            site.put(profile(name, USERNAME, PASSWORD));
        }
        fs::write(
            site.workspace.root().join("bastion.yaml"),
            host(bastion.port(), extra),
        )
        .unwrap();
        site.workspace = Workspace::open(site.workspace.root()).unwrap();
        site.terminal("switch.yaml").await.close();
        assert_eq!(bastion.logins(), logins, "{extra}");
    }
    first.works().await;
}

/// A copy of the workspace elsewhere has its own connections, though it
/// names the same bastion and login.
#[tokio::test]
async fn a_copy_of_the_workspace_elsewhere_logs_in_for_itself() {
    let [bastion, router, switch] = three().await;
    let site = Site::two_behind(&bastion, &router, &switch);
    let _first = site.terminal("router.yaml").await;

    let copy = site.temp.path().join("copy");
    fs::create_dir_all(&copy).unwrap();
    for file in fs::read_dir(site.workspace.root()).unwrap() {
        let file = file.unwrap();
        if file.file_type().unwrap().is_file() {
            fs::copy(file.path(), copy.join(file.file_name())).unwrap();
        }
    }
    let other = Site {
        temp: TempDir::new().unwrap(),
        workspace: Workspace::open(&copy).unwrap(),
        store: MemoryStore::new(),
        manager: site.manager.clone(),
        known_hosts: site.known_hosts.clone(),
    };
    other.put(profile("lab", USERNAME, PASSWORD));
    other.put(profile("bastion", USERNAME, PASSWORD));
    let _second = other.terminal("switch.yaml").await;
    assert_eq!(bastion.logins(), 2);
}

/// "Trust once" was said of one connection: nothing else goes over it.
#[tokio::test]
async fn a_bastion_trusted_once_is_not_shared() {
    let [bastion, router, switch] = three().await;
    let mut site = Site::two_behind(&bastion, &router, &switch);
    let known_hosts = KnownHosts::in_memory();
    for server in [&router, &switch] {
        known_hosts
            .remember("127.0.0.1", server.port(), server.host_key())
            .unwrap();
    }
    site.manager = SessionManager::new(known_hosts);
    let mut tabs = Vec::new();
    for id in ["router.yaml", "switch.yaml"] {
        let mut tab = site.open(site.ssh(id));
        support::next_state(&mut tab.events).await;
        next_host_key_question(&mut tab.events).await;
        tab.manager
            .decide_host_key(tab.id, HostKeyDecision::TrustOnce)
            .unwrap();
        tab.connected().await;
        tabs.push(tab);
    }
    assert_eq!(bastion.logins(), 2);
    assert_eq!(site.kept(), 0);
    for tab in &mut tabs {
        tab.works().await;
    }
}

/// The bastion's key was revoked (or taken out) since: the open connection
/// takes nobody, and the new login is refused as ever.
#[tokio::test]
async fn a_host_key_revoked_since_lets_nobody_on() {
    let [bastion, router, switch] = three().await;
    let site = Site::two_behind(&bastion, &router, &switch);
    let mut first = site.terminal("router.yaml").await;

    let file = site.temp.path().join("data").join(FILE_NAME);
    let known = fs::read_to_string(&file).unwrap();
    let key = bastion.host_key().to_openssh().unwrap();
    fs::write(&file, format!("{known}@revoked * {key}\n")).unwrap();

    let error = site.open(site.ssh("switch.yaml")).failed().await;
    assert!(
        matches!(&error, OpenError::JumpHost { error, .. } if error.to_string().contains("revoked")),
        "{error:?}"
    );
    first.works().await;
}

/// The key file the bastion was logged in to with is gone: the next session
/// logs in anew, and says so if it cannot.
#[tokio::test]
async fn a_key_file_gone_since_lets_nobody_on() {
    let [bastion, router, switch] = three().await;
    let site = Site::two_behind(&bastion, &router, &switch);
    let key_file = site.temp.path().join("bastion_key");
    bastion.write_client_key(&key_file, None);
    site.put(key_profile(USERNAME, key_file.clone()));
    let _first = site.terminal("router.yaml").await;
    site.terminal("switch.yaml").await.close();
    assert_eq!(bastion.logins(), 1);

    fs::remove_file(&key_file).unwrap();
    let error = site.open(site.ssh("switch.yaml")).failed().await;
    assert!(
        matches!(&error, OpenError::JumpHost { error, .. } if matches!(**error, OpenError::PrivateKey { .. })),
        "{error:?}"
    );
}

/// The agent whose key the bastion was logged in to with no longer answers,
/// or no longer has it: the next session does not get on.
#[tokio::test]
async fn an_agent_key_gone_since_lets_nobody_on() {
    let [bastion, router, switch] = three().await;
    let site = Site::two_behind(&bastion, &router, &switch);
    let agent = TestAgent::start(std::slice::from_ref(bastion.client_key())).await;
    let with_agent = |id: &str| {
        let SessionTarget::Ssh(mut target) = site.ssh(id) else {
            unreachable!()
        };
        target.jump_hosts[0].auth = SshAuth::Agent(SshAgent::At(agent.path().to_path_buf()));
        SessionTarget::Ssh(target)
    };
    let mut first = site.open(with_agent("router.yaml"));
    first.connected().await;
    let mut second = site.open(with_agent("switch.yaml"));
    second.connected().await;
    assert_eq!(bastion.logins(), 1);

    let third = with_agent("switch.yaml");
    drop(agent);
    let error = site.open(third).failed().await;
    assert!(matches!(error, OpenError::JumpHost { .. }), "{error:?}");
    first.works().await;
}

/// A login with a short-lived certificate serves others only as long as the
/// certificate is valid.
#[tokio::test]
async fn a_certificate_that_ran_out_lets_nobody_on() {
    let [bastion, router, switch] = three().await;
    let site = Site::two_behind(&bastion, &router, &switch);
    let key_file = site.temp.path().join("bastion_key");
    bastion.write_client_key(&key_file, None);
    let now = support::unix_now();
    support::write_certificate_beside(
        &key_file,
        &support::certificate(
            bastion.client_key().public_key(),
            CertType::User,
            &[CERT_USERNAME],
            support::user_ca(),
            now - 60..now + 3,
        ),
    );
    site.put(key_profile(CERT_USERNAME, key_file));
    let mut first = site.terminal("router.yaml").await;
    site.terminal("switch.yaml").await.close();
    assert_eq!(bastion.logins(), 1);

    while support::unix_now() < now + 4 {
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    let error = site.open(site.ssh("switch.yaml")).failed().await;
    assert!(matches!(error, OpenError::JumpHost { .. }), "{error:?}");
    first.works().await;
}

fn key_profile(username: &str, key_file: PathBuf) -> CredentialProfile {
    CredentialProfile {
        name: "bastion".into(),
        username: username.into(),
        auth: ProfileAuth::PrivateKey {
            key_file,
            passphrase: None,
        },
        enable_secret: None,
    }
}

/// With sharing off, and through a target that no pool was given to.
#[tokio::test]
async fn nothing_is_shared_when_it_is_off() {
    let [bastion, router, switch] = three().await;
    let site = Site::two_behind(&bastion, &router, &switch);
    site.manager
        .shared_jumps()
        .set_sharing(JumpSharing::never());
    let _first = site.terminal("router.yaml").await;
    let _second = site.terminal("switch.yaml").await;
    assert_eq!(bastion.logins(), 2);
    assert_eq!(site.kept(), 0);

    let own = Profiles::new(&site.store, &site.workspace)
        .profile_target(&HostId::new("router.yaml"))
        .unwrap();
    site.manager
        .shared_jumps()
        .set_sharing(JumpSharing::default());
    let _third = site.terminal("router.yaml").await;
    let mut fourth = site.open(SessionTarget::Ssh(own));
    fourth.connected().await;
    assert_eq!(bastion.logins(), 4);
}

// ---- How long ----

#[tokio::test]
async fn a_connection_closes_after_its_grace_time() {
    let [bastion, router, switch] = three().await;
    let site = Site::two_behind(&bastion, &router, &switch);
    let jumps = site.manager.shared_jumps();
    jumps.set_sharing(JumpSharing {
        enabled: true,
        grace: Duration::from_millis(1500),
        ..JumpSharing::default()
    });
    site.terminal("router.yaml").await.close();
    eventually("the session leaves", || {
        jumps.list().first().is_some_and(|jump| jump.sessions == 0)
    })
    .await;
    // Within the time: used again, and the time starts anew.
    tokio::time::sleep(Duration::from_millis(700)).await;
    let left = {
        site.terminal("switch.yaml").await.close();
        Instant::now()
    };
    assert_eq!(bastion.logins(), 1);
    tokio::time::sleep(Duration::from_millis(1000)).await;
    assert_eq!(bastion.connections_alive(), 1);
    eventually("it closes", || bastion.connections_alive() == 0).await;
    assert!(left.elapsed() >= Duration::from_millis(1400));
    eventually("it is off the list", || jumps.list().is_empty()).await;
}

#[tokio::test]
async fn without_a_grace_time_it_closes_with_its_last_session() {
    let [bastion, router, switch] = three().await;
    let site = Site::two_behind(&bastion, &router, &switch);
    site.manager
        .shared_jumps()
        .set_sharing(JumpSharing::for_minutes(0));
    let first = site.terminal("router.yaml").await;
    let mut second = site.terminal("switch.yaml").await;
    assert_eq!(bastion.logins(), 1);
    first.close();
    tokio::time::sleep(Duration::from_millis(300)).await;
    second.works().await;
    second.close();
    eventually("it closes", || bastion.connections_alive() == 0).await;
}

/// Both hops of a chain close when their time is up, not one time after
/// the other.
#[tokio::test]
async fn a_chain_closes_after_one_grace_time() {
    let [outer, inner, router] = three().await;
    let site = chain(&outer, &inner, &router);
    site.manager.shared_jumps().set_sharing(JumpSharing {
        enabled: true,
        grace: Duration::from_millis(1500),
        ..JumpSharing::default()
    });
    site.terminal("router.yaml").await.close();
    let left = Instant::now();
    eventually("both close", || {
        outer.connections_alive() + inner.connections_alive() == 0
    })
    .await;
    let took = left.elapsed();
    assert!(took < Duration::from_millis(2900), "{took:?}");
}

/// Shared, but a login serves for `longest` only.
fn at_most(longest: Duration) -> JumpSharing {
    JumpSharing {
        longest,
        ..JumpSharing::default()
    }
}

/// A login made since `started` is too old in a second at most: set once all
/// that needs it is done, however long that took.
fn soon_past(started: Instant) -> JumpSharing {
    at_most(started.elapsed() + Duration::from_secs(1))
}

/// A code typed in the morning is not good for ever because a tab stays
/// open: after its time the next session is asked for another, what is open
/// goes on, and the old connection closes with its last session.
#[tokio::test]
async fn a_login_lets_nobody_new_in_after_its_longest_time() {
    let [bastion, router, switch] = three().await;
    let site = Site::two_behind(&bastion, &router, &switch);
    site.put(profile("bastion", OTP_USERNAME, PASSWORD));
    let jumps = site.manager.shared_jumps();
    let started = Instant::now();
    let mut first = site.open(site.ssh("router.yaml"));
    first.code().await;
    first.connected().await;
    // Used all the time, by one that shares it and by one that stays.
    site.terminal("switch.yaml").await.close();
    assert_eq!(bastion.logins(), 1);
    jumps.set_sharing(soon_past(started));

    // Whoever shows the connections is told by then.
    let mut changes = jumps.changes();
    let told = tokio::time::timeout(SOON, async {
        while !jumps.list()[0].closing {
            changes.changed().await.unwrap();
        }
    });
    told.await.expect("it takes nothing new, and says so");
    first.works().await;

    jumps.set_sharing(JumpSharing::default());
    let mut second = site.open(site.ssh("switch.yaml"));
    second.code().await;
    second.connected().await;
    assert_eq!(bastion.logins(), 2);
    first.works().await;
    first.close();
    eventually("the old one closes", || bastion.connections_alive() == 1).await;
    second.works().await;
}

/// One that nobody uses closes at its time, whatever the time it would be
/// kept after its last use.
#[tokio::test]
async fn an_unused_connection_closes_at_its_longest_time() {
    let [bastion, router, switch] = three().await;
    let site = Site::two_behind(&bastion, &router, &switch);
    let started = Instant::now();
    site.terminal("router.yaml").await.close();
    assert_eq!(bastion.connections_alive(), 1);
    site.manager.shared_jumps().set_sharing(soon_past(started));
    eventually("it closes", || bastion.connections_alive() == 0).await;
}

/// The way to a second jump host goes through the login to the first: its
/// time is the first's, though it was logged in to later.
#[tokio::test]
async fn a_jump_host_beyond_one_ends_with_its_login() {
    let [outer, inner, router] = three().await;
    let site = chain(&outer, &inner, &router);
    let jumps = site.manager.shared_jumps();
    let _outer = site.terminal("outer-device.yaml").await;
    let between = Instant::now();
    tokio::time::sleep(Duration::from_secs(1)).await;
    let mut first = site.terminal("router.yaml").await;
    assert_eq!((outer.logins(), inner.logins()), (1, 1));
    // The first login is older than that, the second is not.
    jumps.set_sharing(at_most(between.elapsed()));
    assert!(jumps.list().iter().all(|jump| jump.closing));
    // The pool acts on it, and what it took back stays so.
    tokio::time::sleep(Duration::from_millis(300)).await;
    jumps.set_sharing(JumpSharing::default());
    assert!(jumps.list().iter().all(|jump| jump.closing));
    let mut second = site.terminal("router.yaml").await;
    assert_eq!((outer.logins(), inner.logins()), (2, 2));
    first.works().await;
    second.works().await;
}

/// A tab that waits for another's login to the second jump host does not go
/// on over a login to the first that became too old meanwhile.
#[tokio::test]
async fn a_tab_that_waited_too_long_logs_in_from_the_start() {
    let [outer, inner, router] = three().await;
    let site = chain(&outer, &inner, &router);
    site.put(profile("inner", OTP_USERNAME, PASSWORD));
    let jumps = site.manager.shared_jumps();
    let _outer = site.terminal("outer-device.yaml").await;
    let first = site.open(site.ssh("router.yaml"));
    eventually("the first logs in to the second jump host", || {
        inner.connections() == 1
    })
    .await;
    let mut second = site.open(site.ssh("router.yaml"));
    second
        .until("waits for the first", |event| {
            matches!(event, SessionEvent::Waiting(Some(_))).then_some(())
        })
        .await;
    jumps.set_sharing(at_most(Duration::ZERO));
    // The pool acts on it, and what it took back stays so.
    tokio::time::sleep(Duration::from_millis(300)).await;
    jumps.set_sharing(JumpSharing::default());
    first.close();
    second.code().await;
    second.connected().await;
    assert_eq!(outer.logins(), 2);
}

/// Nobody can ask for more than the longest time.
#[tokio::test]
async fn no_login_is_shared_for_longer_than_twelve_hours() {
    let jumps = support::manager().shared_jumps();
    jumps.set_sharing(at_most(Duration::MAX));
    assert_eq!(jumps.sharing().longest, Duration::from_secs(12 * 60 * 60));
}

/// `router.yaml` behind `inner.yaml` behind `outer.yaml`, each with a
/// profile of its own.
fn chain(outer: &TestSshServer, inner: &TestSshServer, router: &TestSshServer) -> Site {
    let site = Site::new(
        &[
            (
                "outer.yaml",
                host(outer.port(), "credential_profile: outer\n"),
            ),
            (
                "inner.yaml",
                host(
                    inner.port(),
                    "credential_profile: inner\njump_host: outer.yaml\n",
                ),
            ),
            ("router.yaml", behind("inner", router.port(), "")),
            ("outer-device.yaml", behind("outer", router.port(), "")),
        ],
        &[outer, inner, router],
    );
    site.put(profile("outer", USERNAME, PASSWORD));
    site.put(profile("inner", USERNAME, PASSWORD));
    site
}

// ---- What ends one ----

/// Everything that takes a connection back: how, by name.
type Takes = (&'static str, fn(&Site));

const TAKES: [Takes; 4] = [
    ("the lock", |site| site.manager.shared_jumps().lock()),
    ("never", |site| {
        site.manager
            .shared_jumps()
            .set_sharing(JumpSharing::never());
        site.manager
            .shared_jumps()
            .set_sharing(JumpSharing::default());
    }),
    ("the workspace closed", |site| {
        site.manager
            .shared_jumps()
            .workspace_closed(site.workspace.root());
    }),
    ("its profile saved", |site| {
        let draft = ProfileDraft {
            name: "Bastion".into(),
            username: USERNAME.into(),
            auth: AuthDraft::Password { password: None },
            enable_secret: None,
        };
        site.profiles().save(Some("bastion"), &draft).unwrap();
    }),
];

/// What goes over it goes on; the next session logs in anew; and it closes
/// with its last.
#[tokio::test]
async fn one_taken_back_takes_no_new_session_and_closes_with_its_last() {
    for (what, take) in TAKES {
        let [bastion, router, switch] = three().await;
        let site = Site::two_behind(&bastion, &router, &switch);
        let mut first = site.terminal("router.yaml").await;
        take(&site);
        assert!(site.manager.shared_jumps().list()[0].closing, "{what}");
        let mut second = site.terminal("switch.yaml").await;
        assert_eq!(bastion.logins(), 2, "{what}");
        first.works().await;
        second.works().await;
        first.close();
        eventually(what, || bastion.connections_alive() == 1).await;
        second.works().await;
        // Unused, it closes at once.
        second.close();
        eventually(what, || site.manager.shared_jumps().list()[0].sessions == 0).await;
        take(&site);
        eventually(what, || bastion.connections_alive() == 0).await;
    }
}

/// Things that have nothing to do with a connection leave it alone.
#[tokio::test]
async fn another_profile_or_workspace_does_not_take_it_back() {
    let [bastion, router, switch] = three().await;
    let site = Site::two_behind(&bastion, &router, &switch);
    let _first = site.terminal("router.yaml").await;
    let jumps = site.manager.shared_jumps();
    let scope = site.workspace.credential_scope();
    jumps.profile_changed(&scope, "lab");
    jumps.profile_changed("another workspace", "bastion");
    jumps.workspace_closed(site.temp.path());
    let _second = site.terminal("switch.yaml").await;
    assert_eq!(bastion.logins(), 1);
}

/// A session that logs in with a profile read before it was deleted has its
/// connection for itself alone.
#[tokio::test]
async fn a_login_with_a_profile_that_is_gone_is_not_shared() {
    let [bastion, router, switch] = three().await;
    let site = Site::two_behind(&bastion, &router, &switch);
    let target = site.ssh("router.yaml");
    site.profiles().delete("bastion").unwrap();
    let mut tab = site.open(target);
    tab.connected().await;
    assert_eq!(site.kept(), 0);
    tab.close();
    eventually("it closes", || bastion.connections_alive() == 0).await;
}

/// Taken back while its login still ran: the session that logged in goes
/// on alone, and nothing else goes over it.
#[tokio::test]
async fn a_login_that_ends_after_it_was_taken_back_is_not_shared() {
    for (what, take) in TAKES {
        let [bastion, router, switch] = three().await;
        let site = Site::two_behind(&bastion, &router, &switch);
        bastion
            .quirks()
            .pause_at(Stage::Login, Duration::from_millis(400));
        let mut first = site.open(site.ssh("router.yaml"));
        eventually("it logs in", || bastion.connections() == 1).await;
        take(&site);
        first.connected().await;
        assert_eq!(site.kept(), 0, "{what}");
        let mut second = site.terminal("switch.yaml").await;
        assert_eq!(bastion.logins(), 2, "{what}");
        first.works().await;
        second.works().await;
        first.close();
        eventually(what, || bastion.connections_alive() == 1).await;
    }
}

/// Every way the app is locked stops new use, with no vault at all, and
/// though the vault is not to lock with the computer; what is open goes on.
#[tokio::test]
async fn a_lock_stops_new_use_with_the_vault_off() {
    type Lock = (&'static str, fn(&VaultLocker));
    let locks: [Lock; 4] = [
        ("Lock now", |locker| {
            assert!(locker.lock().is_err(), "there is no vault");
        }),
        ("the computer locked", |locker| {
            locker.set_lock_with_computer(true);
            assert!(!locker.computer_locked());
        }),
        (
            "the computer locked, which is not to lock the vault",
            |locker| {
                locker.set_lock_with_computer(false);
                assert!(!locker.computer_locked());
            },
        ),
        ("nobody was there", |locker| {
            locker.set_idle_minutes(5);
            let now = Moment::now();
            assert!(!locker.lock_if_idle(now.after(Duration::from_secs(60))));
            assert!(!locker.lock_if_idle(now.after(Duration::from_secs(6 * 60))));
        }),
    ];
    for (what, lock) in locks {
        let [bastion, router, switch] = three().await;
        let site = Site::two_behind(&bastion, &router, &switch);
        let store = Arc::new(ActiveStore::new(
            Box::new(MemoryStore::new()),
            vault_file(site.temp.path()),
        ));
        let locker = VaultLocker::new(store, site.manager.clone());
        let mut first = site.terminal("router.yaml").await;
        site.terminal("switch.yaml").await.close();
        assert_eq!(bastion.logins(), 1, "{what}");
        lock(&locker);
        let _second = site.terminal("switch.yaml").await;
        assert_eq!(bastion.logins(), 2, "{what}");
        first.works().await;
    }
}

/// What took back the first jump host's connection takes the one beyond it
/// along: it was logged in to over it.
#[tokio::test]
async fn a_hop_taken_back_takes_those_beyond_it_along() {
    type Change = (&'static str, fn(&Site, &TestSshServer));
    let changes: [Change; 2] = [
        ("the outer one's profile", |site, _| {
            site.manager
                .shared_jumps()
                .profile_changed(&site.workspace.credential_scope(), "outer");
        }),
        ("the outer one's host key", |site, outer| {
            let file = site.temp.path().join("data").join(FILE_NAME);
            let known: String = fs::read_to_string(&file)
                .unwrap()
                .lines()
                .filter(|line| !line.contains(&outer.port().to_string()))
                .map(|line| format!("{line}\n"))
                .collect();
            fs::write(&file, known).unwrap();
        }),
    ];
    for (what, change) in changes {
        let [outer, inner, router] = three().await;
        let site = chain(&outer, &inner, &router);
        let mut first = site.terminal("router.yaml").await;
        change(&site, &outer);
        let mut second = site.open(site.ssh("router.yaml"));
        if what.contains("key") {
            support::next_state(&mut second.events).await;
            let question = next_host_key_question(&mut second.events).await;
            assert_eq!(question.port, outer.port());
            second
                .manager
                .decide_host_key(second.id, HostKeyDecision::TrustAndRemember)
                .unwrap();
        }
        second.connected().await;
        assert_eq!((outer.logins(), inner.logins()), (2, 2), "{what}");
        first.works().await;
    }
}

/// "Close shared connections": every session over one ends, saying so, and
/// does not come back by itself.
#[tokio::test]
async fn closing_them_ends_every_session_over_one() {
    let [bastion, router, switch] = three().await;
    let site = Site::two_behind(&bastion, &router, &switch);
    let mut first = site.terminal("router.yaml").await;
    let mut second = site.terminal("switch.yaml").await;
    let jumps = site.manager.shared_jumps();
    let expected = SharedJumpsInUse {
        connections: 1,
        sessions: 2,
        jobs: 0,
    };
    assert_eq!(jumps.in_use(), expected);
    assert_eq!(jumps.close_all(), expected);
    for tab in [&mut first, &mut second] {
        let reason = tab.closed().await;
        assert_eq!(reason, closed_by_the_user());
        assert_eq!(
            reason.to_string(),
            "you closed the shared connection to the jump host bastion.yaml"
        );
        assert!(!reason.allows_auto_reconnect());
    }
    jumps.closed(SOON).await;
    eventually("the bastion's end", || bastion.connections_alive() == 0).await;

    // An automatic reconnect that waited meanwhile is refused; by hand it
    // logs in again.
    let (id, manager) = (first.id, site.manager.clone());
    first.events = manager.reconnect_automatically(id, SIZE).unwrap();
    assert_eq!(first.closed().await, closed_by_the_user());
    first.events = manager.reconnect(id, SIZE).unwrap();
    first.connected().await;
    assert_eq!(bastion.logins(), 2);
}

fn closed_by_the_user() -> CloseReason {
    CloseReason::JumpHostClosed {
        name: "bastion.yaml".into(),
    }
}

/// Closed while a login is under way, and while another waits for it: both
/// end, and nothing is left logged in.
#[tokio::test]
async fn closing_them_ends_a_login_under_way() {
    let [bastion, router, switch] = three().await;
    let site = Site::two_behind(&bastion, &router, &switch);
    site.put(profile("bastion", OTP_USERNAME, PASSWORD));
    let mut first = site.open(site.ssh("router.yaml"));
    first
        .until("asked", |event| {
            matches!(event, SessionEvent::Prompt(_)).then_some(())
        })
        .await;
    let mut second = site.open(site.ssh("switch.yaml"));
    second
        .until("waiting", |event| {
            matches!(event, SessionEvent::Waiting(Some(_))).then_some(())
        })
        .await;
    site.manager.shared_jumps().close_all();
    for tab in [&mut first, &mut second] {
        assert_eq!(tab.closed().await, closed_by_the_user());
    }
    eventually("nothing is left", || bastion.connections_alive() == 0).await;
    assert_eq!(bastion.logins(), 0);
}

/// From a plain thread, with a two-hop chain: as Windows tells the app of a
/// lock.
#[tokio::test(flavor = "multi_thread")]
async fn they_can_be_locked_and_closed_from_any_thread() {
    for close in [false, true] {
        let [outer, inner, router] = three().await;
        let site = chain(&outer, &inner, &router);
        let tab = site.terminal("router.yaml").await;
        if !close {
            tab.close();
            eventually("the session leaves", || {
                site.manager.shared_jumps().in_use().sessions == 0
            })
            .await;
        }
        let jumps = site.manager.shared_jumps();
        std::thread::spawn(move || {
            if close {
                jumps.close_all();
            } else {
                jumps.lock();
            }
        })
        .join()
        .unwrap();
        eventually("both end", || {
            outer.connections_alive() + inner.connections_alive() == 0
        })
        .await;
    }
}

/// The bastion goes: every session over it ends naming it, and may come
/// back by itself; the first to do so logs in, the other uses that.
#[tokio::test]
async fn a_bastion_that_goes_is_named_and_its_sessions_may_come_back() {
    let bastion = TestSshServer::start().await;
    let router = TestSshServer::start().await;
    let console = TestTelnetServer::start().await;
    let link = LinkProxy::to_ssh(&bastion).await;
    let site = Site::new(
        &[
            (
                "bastion.yaml",
                host(link.port(), "credential_profile: bastion\n"),
            ),
            ("router.yaml", behind("bastion", router.port(), "")),
            (
                "console.yaml",
                behind("bastion", console.port(), "protocol: telnet\n"),
            ),
        ],
        &[&router],
    );
    site.known_hosts
        .remember("127.0.0.1", link.port(), bastion.host_key())
        .unwrap();
    let mut ssh = site.terminal("router.yaml").await;
    let mut telnet = site.open(site.telnet("console.yaml"));
    telnet.connected().await;
    link.cut();
    for tab in [&mut ssh, &mut telnet] {
        let reason = tab.closed().await;
        assert_eq!(
            reason.to_string(),
            "connection lost: the connection to the jump host bastion.yaml ended"
        );
        assert!(reason.allows_auto_reconnect());
    }
    for tab in [&mut ssh, &mut telnet] {
        tab.events = site.manager.reconnect_automatically(tab.id, SIZE).unwrap();
    }
    ssh.connected().await;
    telnet.connected().await;
    assert_eq!(bastion.logins(), 2);
}

/// A bastion that stopped answering is not used: the next session logs in
/// anew rather than waiting on it.
#[tokio::test]
async fn a_connection_that_does_not_answer_is_not_used() {
    let [bastion, router, switch] = three().await;
    let link = LinkProxy::to_ssh(&bastion).await;
    let site = Site::new(
        &[
            (
                "bastion.yaml",
                host(
                    link.port(),
                    "credential_profile: bastion\nconnect_timeout: 5\n",
                ),
            ),
            ("router.yaml", behind("bastion", router.port(), "")),
            ("switch.yaml", behind("bastion", switch.port(), "")),
        ],
        &[&router, &switch],
    );
    site.known_hosts
        .remember("127.0.0.1", link.port(), bastion.host_key())
        .unwrap();
    let _first = site.terminal("router.yaml").await;
    link.stall();
    // Longer than a connection counts as just heard from.
    tokio::time::sleep(Duration::from_millis(3200)).await;
    let asked = Instant::now();
    let mut second = site.open(site.ssh("switch.yaml"));
    eventually("a new connection is made", || link.open() == 2).await;
    assert!(asked.elapsed() < Duration::from_secs(7));
    // The link holds the new one up as well until it goes on.
    link.resume();
    second.connected().await;
    assert_eq!(bastion.logins(), 2);
}

// ---- A bastion with limits, and one that is slow ----

/// Behind a slow line that a session keeps full, the bastion's answer waits
/// behind its output: the connection is still used, not given up.
#[tokio::test(flavor = "multi_thread")]
async fn a_busy_slow_connection_is_still_used() {
    let bastion = TestSshServer::start().await;
    let router = TestSshServer::start().await;
    let link = LinkProxy::to_ssh(&bastion).await;
    let raw = RawDevice::sending(
        (0..60)
            .map(|_| (Duration::ZERO, vec![b'x'; 256 * 1024]))
            .collect(),
    )
    .await;
    let site = Site::new(
        &[
            (
                "bastion.yaml",
                host(link.port(), "credential_profile: bastion\n"),
            ),
            // Its login waits behind what the line still has to carry, which
            // on some systems is many megabytes.
            (
                "router.yaml",
                behind("bastion", router.port(), "connect_timeout: 90\n"),
            ),
            (
                "port.yaml",
                behind("bastion", raw.port(), "protocol: raw\n"),
            ),
        ],
        &[&router],
    );
    site.known_hosts
        .remember("127.0.0.1", link.port(), bastion.host_key())
        .unwrap();
    // Logged in to before the line is slow.
    let first = site.terminal("router.yaml").await;
    link.slow_down(Duration::from_millis(30));
    let SessionTarget::Telnet(target) = site.telnet("port.yaml") else {
        unreachable!()
    };
    let mut transfer = site.open(SessionTarget::Raw(target));
    let reading = tokio::spawn(async move {
        while let Some(event) = transfer.events.next().await {
            if let SessionEvent::Output(bytes) = event {
                transfer.events.acknowledge(bytes.len());
            }
        }
    });
    tokio::time::sleep(Duration::from_secs(4)).await;
    let mut second = site.open(site.ssh("router.yaml"));
    let connected = async {
        while let Some(event) = second.events.next().await {
            match event {
                SessionEvent::State(SessionState::Connected) => return,
                SessionEvent::State(SessionState::Closed(reason)) => panic!("{reason}"),
                _ => {}
            }
        }
        panic!("the session ended");
    };
    tokio::time::timeout(Duration::from_secs(90), connected)
        .await
        .expect("it connects, however slow the line");
    assert_eq!(bastion.logins(), 1);
    assert_eq!(link.open(), 1);
    reading.abort();
    first.close();
}

/// Some bastions carry only so many sessions on one connection: the next
/// session logs in anew, once.
#[tokio::test]
async fn a_bastion_that_opens_no_more_channels_is_logged_in_to_again() {
    let bastion = TestSshServer::start().await;
    let router = TestSshServer::start().await;
    let console = TestTelnetServer::start().await;
    bastion.quirks().most_forwards(2);
    let site = Site::new(
        &[
            (
                "bastion.yaml",
                host(bastion.port(), "credential_profile: bastion\n"),
            ),
            ("router.yaml", behind("bastion", router.port(), "")),
            (
                "console.yaml",
                behind("bastion", console.port(), "protocol: telnet\n"),
            ),
        ],
        &[&bastion, &router],
    );
    let mut tabs = Vec::new();
    for logins in [1, 1, 2, 2, 3] {
        tabs.push(site.terminal("router.yaml").await);
        assert_eq!(bastion.logins(), logins);
    }
    let mut telnet = site.open(site.telnet("console.yaml"));
    telnet.connected().await;
    let mut telnet = site.open(site.telnet("console.yaml"));
    telnet.connected().await;
    assert_eq!(bastion.logins(), 4);
    for tab in &mut tabs {
        tab.works().await;
    }
}

/// The first of two bastions opens no more channels while several tabs wait
/// for the login to the second: each looks again, over a login of its own to
/// the first.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn tabs_that_wait_look_again_when_the_bastion_before_is_full() {
    let [outer, inner, router] = three().await;
    outer.quirks().most_forwards(1);
    let site = Site::new(
        &[
            (
                "outer.yaml",
                host(outer.port(), "credential_profile: bastion\n"),
            ),
            (
                "inner.yaml",
                host(
                    inner.port(),
                    "credential_profile: bastion\njump_host: outer.yaml\n",
                ),
            ),
            ("near.yaml", behind("outer", router.port(), "")),
            ("far.yaml", behind("inner", router.port(), "")),
        ],
        &[&outer, &inner, &router],
    );
    let _near = site.terminal("near.yaml").await;
    let mut tabs: Vec<Tab> = (0..4).map(|_| site.open(site.ssh("far.yaml"))).collect();
    for tab in &mut tabs {
        tab.connected().await;
    }
    assert_eq!((outer.logins(), inner.logins()), (2, 1));
}

/// A bastion that opens no channel at all is not logged in to over and over.
#[tokio::test]
async fn a_bastion_that_opens_no_channel_is_not_logged_in_to_for_ever() {
    let [bastion, router, switch] = three().await;
    bastion.quirks().most_forwards(0);
    let site = Site::two_behind(&bastion, &router, &switch);
    let error = site.open(site.ssh("router.yaml")).failed().await;
    assert!(error.to_string().contains("ResourceShortage"), "{error}");
    assert_eq!(bastion.logins(), 2);
}

/// A channel confirmed after its tab was closed is closed at once: the
/// device sees its connection end, and the other session goes on.
#[tokio::test]
async fn a_channel_confirmed_after_its_tab_closed_does_not_stay() {
    let [bastion, router, switch] = three().await;
    let site = Site::two_behind(&bastion, &router, &switch);
    let mut first = site.terminal("router.yaml").await;
    bastion
        .quirks()
        .confirm_forwards_after(Duration::from_millis(600));
    let second = site.open(site.ssh("switch.yaml"));
    eventually("the device is reached", || switch.connections() == 1).await;
    second.close();
    tokio::time::sleep(Duration::from_millis(700)).await;
    eventually("its channel closes", || {
        bastion.quirks().forwards_open() == 1
    })
    .await;
    eventually("the device's connection ends", || {
        switch.connections_alive() == 0
    })
    .await;
    first.works().await;
    assert_eq!(bastion.logins(), 1);
}

/// One session whose output nobody reads does not stop the others over the
/// same connection, and ends once too much waits.
#[tokio::test(flavor = "multi_thread")]
async fn output_nobody_reads_does_not_stop_the_other_sessions() {
    let bastion = TestSshServer::start().await;
    let router = TestSshServer::start().await;
    let line = vec![b'x'; 1024 * 1024];
    let pieces = (0..100).map(|_| (Duration::from_millis(100), line.clone()));
    let raw = RawDevice::sending(pieces.collect()).await;
    let site = Site::new(
        &[
            (
                "bastion.yaml",
                host(bastion.port(), "credential_profile: bastion\n"),
            ),
            ("router.yaml", behind("bastion", router.port(), "")),
            (
                "port.yaml",
                behind("bastion", raw.port(), "protocol: raw\n"),
            ),
        ],
        &[&bastion, &router],
    );
    site.manager.shared_jumps().set_unread_limits(UnreadLimits {
        limit: 4 * 1024 * 1024,
        stalled: Duration::from_secs(2),
        ..UnreadLimits::default()
    });
    let mut terminal = site.terminal("router.yaml").await;
    let SessionTarget::Telnet(target) = site.telnet("port.yaml") else {
        unreachable!()
    };
    let mut unread = site.open(SessionTarget::Raw(target));
    for _ in 0..10 {
        terminal.works().await;
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    // Nothing is taken from it: it ends saying so.
    let reason = tokio::time::timeout(SOON, async {
        loop {
            match unread.events.next().await {
                Some(SessionEvent::State(SessionState::Closed(reason))) => return reason,
                Some(_) => {}
                None => panic!("it ended without a reason"),
            }
        }
    })
    .await
    .expect("it ends");
    assert_eq!(reason, CloseReason::OutputNotRead);
    terminal.works().await;
    assert_eq!(bastion.logins(), 1);
}

/// Much output read slowly, but read, arrives whole: past the limit, which
/// only ends what nobody reads.
#[tokio::test(flavor = "multi_thread")]
async fn much_output_read_slowly_arrives_whole() {
    const PIECES: usize = 40;
    let bastion = TestSshServer::start().await;
    let line = vec![b'x'; 1024 * 1024];
    let raw = RawDevice::sending(
        (0..PIECES)
            .map(|_| (Duration::ZERO, line.clone()))
            .collect(),
    )
    .await;
    let site = Site::new(
        &[
            (
                "bastion.yaml",
                host(bastion.port(), "credential_profile: bastion\n"),
            ),
            (
                "port.yaml",
                behind("bastion", raw.port(), "protocol: raw\n"),
            ),
        ],
        &[&bastion],
    );
    site.manager.shared_jumps().set_unread_limits(UnreadLimits {
        limit: 1024 * 1024,
        stalled: Duration::from_secs(2),
        ..UnreadLimits::default()
    });
    let SessionTarget::Telnet(target) = site.telnet("port.yaml") else {
        unreachable!()
    };
    let mut tab = site.open(SessionTarget::Raw(target));
    let mut taken = 0;
    while taken < PIECES * 1024 * 1024 {
        match tokio::time::timeout(SOON, tab.events.next()).await.unwrap() {
            Some(SessionEvent::Output(bytes)) => {
                taken += bytes.iter().filter(|byte| **byte == b'x').count();
                tokio::time::sleep(Duration::from_millis(20)).await;
                tab.events.acknowledge(bytes.len());
            }
            Some(SessionEvent::State(SessionState::Closed(reason))) => {
                panic!("it ended after {taken} bytes: {reason:?}")
            }
            Some(_) => {}
            None => panic!("it ended"),
        }
    }
}

// ---- A login that is refused ----

/// Restored tabs, and what reconnects by itself, try a refused login once
/// between them; a tab opened by hand tries again.
#[tokio::test]
async fn a_refused_login_is_not_tried_again_by_itself() {
    let [bastion, router, switch] = three().await;
    let site = Site::two_behind(&bastion, &router, &switch);
    site.put(profile("bastion", USERNAME, "wrong"));
    let mut tabs: Vec<Tab> = (0..6)
        .map(|n| {
            let id = ["router.yaml", "switch.yaml"][n % 2];
            site.open_using(site.ssh(id), JumpUse::restored())
        })
        .collect();
    for tab in &mut tabs {
        let error = tab.failed().await;
        assert!(
            matches!(&error, OpenError::JumpHost { error, .. } if **error == OpenError::AuthenticationFailed),
            "{error:?}"
        );
    }
    let attempts = bastion.quirks().password_attempts();
    assert_eq!(bastion.connections(), 1);
    tabs[0].events = site
        .manager
        .reconnect_automatically(tabs[0].id, SIZE)
        .unwrap();
    tabs[0].failed().await;
    assert_eq!(bastion.connections(), 1);
    assert_eq!(bastion.quirks().password_attempts(), attempts);

    site.open(site.ssh("router.yaml")).failed().await;
    assert_eq!(bastion.connections(), 2);
}

/// The user of a login that was typed is known, and shown.
#[tokio::test]
async fn a_login_that_was_typed_is_used_again_and_shown_by_its_user() {
    let [bastion, router, switch] = three().await;
    let site = Site::new(
        &[
            ("bastion.yaml", host(bastion.port(), "")),
            ("router.yaml", behind("bastion", router.port(), "")),
            ("switch.yaml", behind("bastion", switch.port(), "")),
        ],
        &[&bastion, &router, &switch],
    );
    let mut first = site.open(site.ssh("router.yaml"));
    support::next_state(&mut first.events).await;
    let prompt = next_prompt(&mut first.events).await;
    assert_eq!(prompt.name, "Jump host bastion.yaml");
    first
        .manager
        .answer(first.id, vec![USERNAME.into(), PASSWORD.into()])
        .unwrap();
    first.connected().await;
    let mut second = site.open(site.ssh("switch.yaml"));
    let shown = second
        .until("told of it", |event| match event {
            SessionEvent::SharedJumps(shared) => Some(shared.clone()),
            SessionEvent::Prompt(_) => panic!("asked again"),
            _ => None,
        })
        .await;
    assert_eq!(shown.len(), 1);
    assert_eq!(shown[0].user, USERNAME);
    second.connected().await;
    assert_eq!(bastion.logins(), 1);
}

/// Who shows the list hears of each change.
#[tokio::test]
async fn changes_are_told() {
    let [bastion, router, switch] = three().await;
    let site = Site::two_behind(&bastion, &router, &switch);
    let jumps = site.manager.shared_jumps();
    let mut changes = jumps.changes();
    let counts = Arc::new(std::sync::Mutex::new(Vec::new()));
    let (counting, watched) = (counts.clone(), jumps.clone());
    tokio::spawn(async move {
        while changes.changed().await.is_ok() {
            let users = watched.in_use();
            let now = (users.connections, users.sessions);
            let mut counts = counting.lock().unwrap();
            if counts.last() != Some(&now) {
                counts.push(now);
            }
        }
    });
    let first = site.terminal("router.yaml").await;
    eventually("one session", || {
        counts.lock().unwrap().last() == Some(&(1, 1))
    })
    .await;
    let _second = site.terminal("switch.yaml").await;
    eventually("two sessions", || {
        counts.lock().unwrap().last() == Some(&(1, 2))
    })
    .await;
    first.close();
    eventually("one again", || {
        counts.lock().unwrap().last() == Some(&(1, 1))
    })
    .await;
    jumps.close_all();
    eventually("none", || counts.lock().unwrap().last() == Some(&(0, 0))).await;
}
