//! A script job's tunnels over the connections to jump hosts the app shares
//! (#125): the job's processes ask the app for them with their job's token,
//! get only their job's hosts, and only for as long as they and the job
//! last.
//!
//! The asking program is this test binary run again as a helper
//! ([`ASKER`]), started by a stand-in interpreter inside the job, as
//! `enodix-cli tunnel` is by a script.

mod support;

use std::ffi::OsString;
use std::fs;
use std::io::Read;
use std::net::TcpStream;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use enodix_core::credentials::{
    vault_file, ActiveStore, AgentAccess, AgentEndpoint, AgentError, AgentServer, AgentToken,
    AgentTunnels, CredentialStore, LoginPlaces, MemoryStore, ProfileError, Profiles, Secrets,
    VaultLocker, AGENT_TOKEN_VARIABLE,
};
use enodix_core::job::{
    self, HostState, Job, JobEvent, JobOptions, JobReport, JobStep, ScriptOptions,
};
use enodix_core::known_hosts::{KnownHosts, FILE_NAME};
use enodix_core::session::{
    SessionEvent, SessionEvents, SessionId, SessionManager, SessionState, SessionTarget,
    TerminalSize,
};
use enodix_core::tunnel::{self, TunnelPlanner};
use enodix_core::workspace::{HostId, Workspace};
use serde_json::Value;
use support::jobs::{folder, host, profile, Lab};
use support::processes::{self, PIDS_VARIABLE, ROLE_VARIABLE};
use support::proxies::TestProxy;
use support::proxy::LinkProxy;
use support::python::FakePython;
use support::{TestSshServer, PASSWORD, USERNAME};

/// The helper's role: asks the app for tunnels to [`HOSTS_VARIABLE`].
const ASKER: &str = "tunnel asker";
const DATA_VARIABLE: &str = "ENODIX_TEST_DATA";
/// The hosts asked for, `;` apart.
const HOSTS_VARIABLE: &str = "ENODIX_TEST_HOSTS";
const WITHIN: Duration = Duration::from_secs(60);
/// What puts a host behind the bastion.
const BEHIND: &str = "jump_host: bastion.yaml\n";
/// The secret with a proxy's login.
const PROXY_SECRET: &str = "corp-proxy";
/// The vault's master password.
const MASTER: &str = "correct horse battery staple";

/// This test binary run again as a helper.
#[test]
fn helper() {
    processes::play();
    if processes::role().as_deref() == Some(ASKER) {
        ask();
    }
}

/// The [`ASKER`], in the folder [`PIDS_VARIABLE`] names: writes its token to
/// `token.txt`; opens the tunnels and writes how each went to `tunnels.json`
/// (or why not to `refused.txt`); lets go of them once `let-go` is there,
/// writing `gone.txt`; and ends once `end` is.
fn ask() -> ! {
    let out = PathBuf::from(std::env::var_os(PIDS_VARIABLE).unwrap());
    let own = std::env::var(AGENT_TOKEN_VARIABLE).unwrap_or_default();
    write_whole(&out.join("token.txt"), &own);
    let data = PathBuf::from(std::env::var_os(DATA_VARIABLE).unwrap());
    let hosts: Vec<HostId> = std::env::var(HOSTS_VARIABLE)
        .unwrap()
        .split(';')
        .map(HostId::new)
        .collect();
    let opened = AgentTunnels::open(
        &AgentEndpoint::for_data_folder(&data),
        &AgentToken::from_text(&own),
        &hosts,
        &[],
    );
    match opened {
        Ok(tunnels) => {
            let tunnels = tunnels.expect("the app listens");
            write_whole(&out.join("tunnels.json"), &tunnels.status().to_string());
            read_when_there(&out.join("let-go"));
            drop(tunnels);
            write_whole(&out.join("gone.txt"), "gone");
        }
        Err(error) => write_whole(&out.join("refused.txt"), &error.to_string()),
    }
    read_when_there(&out.join("end"));
    std::process::exit(0)
}

fn write_whole(path: &Path, text: &str) {
    let temporary = path.with_extension("tmp");
    fs::write(&temporary, text).unwrap();
    fs::rename(&temporary, path).unwrap();
}

fn read_when_there(path: &Path) -> String {
    let until = Instant::now() + WITHIN;
    loop {
        if let Ok(text) = fs::read_to_string(path) {
            return text;
        }
        assert!(Instant::now() < until, "never written: {}", path.display());
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// [`read_when_there`] while the servers of this process go on.
async fn written(path: PathBuf) -> String {
    tokio::task::spawn_blocking(move || read_when_there(&path))
        .await
        .unwrap()
}

/// The app's side: `Site/r1` and `Other/r9` on one device behind a bastion,
/// with the vault on and unlocked.
struct App {
    bastion: TestSshServer,
    /// The way to the bastion.
    link: LinkProxy,
    device: TestSshServer,
    lab: Lab,
    manager: SessionManager,
    access: Arc<AgentAccess>,
    store: Arc<ActiveStore>,
    places: LoginPlaces,
    _agent: AgentServer,
}

/// A terminal to the device, connected.
type Tab = (SessionId, SessionEvents);

impl App {
    /// The bastion asks for its login, and a terminal through it is open.
    async fn asking() -> (Self, Tab) {
        let app = Self::start("", BEHIND).await;
        let tab = app.terminal().await.unwrap();
        (app, tab)
    }

    /// The bastion's login is a stored profile, and nobody logged in yet.
    async fn stored() -> Self {
        Self::start("credential_profile: bastion\n", BEHIND).await
    }

    /// `bastions` and `routers`: more settings of the bastion and of the
    /// hosts.
    async fn start(bastions: &str, routers: &str) -> Self {
        let bastion = TestSshServer::start().await;
        let device = TestSshServer::start_device("r1").await;
        let link = LinkProxy::start(bastion.port()).await;
        let behind = || host(&device, "ios", routers);
        let lab = Lab::new(&[
            (
                "bastion.yaml",
                format!("address: 127.0.0.1\nport: {}\n{bastions}", link.port()),
            ),
            ("Site/r1.yaml", behind()),
            ("Other/r9.yaml", behind()),
            ("scripts/reach.py", "print('reaches')\n".into()),
        ]);
        let data = lab.folder("data");
        fs::create_dir_all(&data).unwrap();
        let known_hosts = KnownHosts::in_data_folder(&data);
        for (port, server) in [(link.port(), &bastion), (device.port(), &device)] {
            known_hosts
                .remember("127.0.0.1", port, server.host_key())
                .unwrap();
        }
        let store = Arc::new(ActiveStore::new(
            Box::new(MemoryStore::new()),
            vault_file(&data),
        ));
        store.turn_on(MASTER, MASTER).unwrap();
        for name in ["lab", "bastion"] {
            store
                .put(&lab.workspace.credential_scope(), &profile(name, USERNAME))
                .unwrap();
        }
        let places = LoginPlaces::in_memory();
        places
            .mark_proxy_login(&lab.workspace.credential_scope(), PROXY_SECRET, true)
            .unwrap();
        let access = AgentAccess::new();
        let agent = AgentServer::start(
            AgentEndpoint::for_data_folder(&data),
            store.clone(),
            access.clone(),
        )
        .unwrap();
        Self {
            bastion,
            link,
            device,
            lab,
            manager: SessionManager::new(known_hosts),
            access,
            store,
            places,
            _agent: agent,
        }
    }

    fn profiles(&self) -> Profiles<'_> {
        Profiles::new(&*self.store, &self.lab.workspace)
            .with_places(self.places.clone())
            .with_shared_jumps(&self.manager.shared_jumps())
    }

    /// A new terminal to the device, the bastion's questions answered; or why
    /// there is none.
    async fn terminal(&self) -> Result<Tab, String> {
        let target = self
            .profiles()
            .profile_target(&HostId::new("Site/r1.yaml"))
            .map_err(|error| error.to_string())?;
        let size = TerminalSize { cols: 80, rows: 24 };
        let (tab, mut events) = self.manager.open(SessionTarget::Ssh(target), size);
        tokio::time::timeout(WITHIN, async {
            loop {
                match events.next().await.expect("it ends up") {
                    SessionEvent::State(SessionState::Connected) => return Ok(()),
                    SessionEvent::State(SessionState::Closed(reason)) => {
                        return Err(reason.to_string())
                    }
                    SessionEvent::Output(bytes) => events.acknowledge(bytes.len()),
                    SessionEvent::Prompt(_) => self
                        .manager
                        .answer(tab, vec![USERNAME.into(), PASSWORD.into()])
                        .unwrap(),
                    _ => {}
                }
            }
        })
        .await
        .unwrap()?;
        Ok((tab, events))
    }

    /// The job of [`Self::job`] with its script's tunnel to `Site/r1` open,
    /// working in `out`; and the tunnel's port.
    async fn tunnelled(&self, out: &Path) -> (Job, u16) {
        let job = self.job(out, "Site/r1.yaml");
        let tunnels: Value =
            serde_json::from_str(&written(out.join("tunnels.json")).await).unwrap();
        let port = port_of(&tunnels[0]);
        assert_eq!(greeting(port).await.as_deref(), Some("SSH-2.0-"));
        (job, port)
    }

    /// The bastion's connection drops, and the app has noticed.
    async fn bastion_drops(&self) {
        self.link.cut();
        self.none_kept().await;
    }

    async fn none_kept(&self) {
        let until = Instant::now() + WITHIN;
        while !self.manager.shared_jumps().list().is_empty() {
            assert!(Instant::now() < until, "a connection is still kept");
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }

    fn data(&self) -> PathBuf {
        self.lab.folder("data")
    }

    /// Starts the script job on `Site`, whose helper asks for `hosts` and
    /// works in `out`.
    fn job(&self, out: &Path, hosts: &str) -> Job {
        let plan = job::plan(
            &self.lab.workspace,
            &self.profiles(),
            &folder("Site"),
            &JobStep::Script {
                path: "scripts/reach.py".into(),
            },
        )
        .unwrap();
        assert_eq!(plan.hosts.len(), 1, "{:?}", plan.skipped);
        fs::create_dir_all(out).unwrap();
        let line = processes::tree_line();
        let python = FakePython::running(out, "asker", &line, &line);
        let environment: Vec<(OsString, OsString)> = vec![
            (ROLE_VARIABLE.into(), ASKER.into()),
            (PIDS_VARIABLE.into(), out.into()),
            (DATA_VARIABLE.into(), self.data().into()),
            (HOSTS_VARIABLE.into(), hosts.into()),
        ];
        let root = self.lab.root().to_path_buf();
        let known_hosts = self.manager.known_hosts();
        let pool = self.manager.shared_jumps();
        let store = self.store.clone();
        let places = self.places.clone();
        let planner = TunnelPlanner::new(move |hosts, ports| {
            let workspace = Workspace::open(&root).map_err(|error| error.to_string())?;
            let profiles = Profiles::new(&*store, &workspace)
                .with_places(places.clone())
                .with_shared_jumps(&pool);
            Ok(tunnel::plan(
                &workspace,
                &profiles,
                &known_hosts,
                hosts,
                ports,
            ))
        });
        let options = JobOptions {
            script: Some(ScriptOptions {
                interpreter: python.path.clone(),
                cli: None,
                environment,
                agent: Some(self.access.clone()),
                tunnels: Some(planner),
            }),
            ..JobOptions::default()
        };
        job::start(&self.manager, plan, options).unwrap()
    }
}

async fn finish(mut job: Job) -> JobReport {
    loop {
        let event = tokio::time::timeout(WITHIN, job.next())
            .await
            .expect("the job ends")
            .expect("the job reports its end");
        if let JobEvent::Finished(report) = event {
            return report;
        }
    }
}

/// The start of what answers at `port` of this computer, if anything does.
async fn greeting(port: u16) -> Option<String> {
    tokio::task::spawn_blocking(move || {
        let mut socket = TcpStream::connect(("127.0.0.1", port)).ok()?;
        socket.set_read_timeout(Some(WITHIN)).unwrap();
        let mut start = [0u8; 8];
        socket.read_exact(&mut start).ok()?;
        Some(String::from_utf8_lossy(&start).into_owned())
    })
    .await
    .unwrap()
}

async fn closes(port: u16) {
    let until = Instant::now() + WITHIN;
    while greeting(port).await.is_some() {
        assert!(Instant::now() < until, "port {port} still answers");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

fn port_of(entry: &Value) -> u16 {
    assert_eq!(entry["status"], "listening", "{entry}");
    u16::try_from(entry["port"].as_u64().unwrap()).unwrap()
}

/// Behind a bastion somebody logged in to by hand, a script reaches its
/// job's host over that login, and no other host; its tunnels end as it lets
/// go of them, though the job goes on.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_script_reaches_its_hosts_over_the_open_connection() {
    let (app, _tab) = App::asking().await;
    let out = app.lab.temp.path().join("job");
    let job = app.job(&out, "Site/r1.yaml;Other/r9.yaml");
    let tunnels: Value = serde_json::from_str(&written(out.join("tunnels.json")).await).unwrap();
    let entries = tunnels.as_array().unwrap();
    assert_eq!(entries.len(), 2, "{tunnels}");
    assert_eq!(entries[0]["host"], "Site/r1.yaml");
    assert_eq!(entries[1]["host"], "Other/r9.yaml");
    assert_eq!(entries[1]["status"], "refused");
    assert_eq!(entries[1]["reason"], "it is not one of the job's hosts");
    let port = port_of(&entries[0]);
    assert_eq!(greeting(port).await.as_deref(), Some("SSH-2.0-"));
    assert_eq!(app.bastion.logins(), 1);
    assert_eq!(app.bastion.connections(), 1);
    assert_eq!(app.device.connections(), 2);

    fs::write(out.join("let-go"), "").unwrap();
    written(out.join("gone.txt")).await;
    closes(port).await;
    fs::write(out.join("end"), "").unwrap();
    let report = finish(job).await;
    assert_eq!(report.hosts[0].state, HostState::Done);
}

/// A script that ends without letting go, or is cancelled: its tunnels end
/// with the job, and the bastion's connection with its last user.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_scripts_tunnels_end_with_its_job() {
    let (app, (tab, _events)) = App::asking().await;
    app.manager
        .shared_jumps()
        .set_sharing(enodix_core::session::JumpSharing::for_minutes(0));
    let out = app.lab.temp.path().join("job");
    let job = app.job(&out, "Site/r1.yaml");
    let tunnels: Value = serde_json::from_str(&written(out.join("tunnels.json")).await).unwrap();
    let port = port_of(&tunnels[0]);
    assert!(greeting(port).await.is_some());
    // The job uses the connection: it outlives the tab.
    app.manager.close(tab).unwrap();
    assert!(greeting(port).await.is_some());
    // A lock does not end what runs, nor what it holds.
    app.manager.shared_jumps().lock();
    assert!(greeting(port).await.is_some());

    job.canceller().cancel();
    finish(job).await;
    closes(port).await;
    let until = Instant::now() + WITHIN;
    while app.bastion.connections_alive() > 0 {
        assert!(Instant::now() < until, "the bastion's connection stays");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

/// A bastion that is logged in to by nobody meanwhile: the script is told
/// why its host has no tunnel.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_script_is_not_asked_for_a_login() {
    let (app, _tab) = App::asking().await;
    let out = app.lab.temp.path().join("job");
    let pool = app.manager.shared_jumps();
    let job = app.job(&out, "Site/r1.yaml");
    pool.close_all();
    let tunnels: Value = serde_json::from_str(&written(out.join("tunnels.json")).await).unwrap();
    assert_eq!(tunnels[0]["status"], "refused", "{tunnels}");
    let reason = tunnels[0]["reason"].as_str().unwrap();
    assert!(
        reason.contains("you closed the shared connection"),
        "{reason}"
    );
    assert_eq!(app.bastion.connections(), 1);
    job.canceller().cancel();
    finish(job).await;
}

/// The token is worth nothing outside the job's own processes, and nothing
/// once the job has ended.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn nobody_else_gets_tunnels() {
    let (app, _tab) = App::asking().await;
    let out = app.lab.temp.path().join("job");
    let job = app.job(&out, "Site/r1.yaml");
    let token = written(out.join("token.txt")).await;
    let endpoint = AgentEndpoint::for_data_folder(&app.data());
    let ask = move || {
        let hosts = [HostId::new("Site/r1.yaml")];
        AgentTunnels::open(&endpoint, &AgentToken::from_text(&token), &hosts, &[])
    };
    let again = ask.clone();
    let stolen = tokio::task::spawn_blocking(again).await.unwrap();
    assert!(matches!(stolen, Err(AgentError::Refused(_))), "{stolen:?}");
    for name in ["let-go", "end"] {
        fs::write(out.join(name), "").unwrap();
    }
    finish(job).await;
    let late = tokio::task::spawn_blocking(ask).await.unwrap();
    assert!(matches!(late, Err(AgentError::Refused(_))), "{late:?}");
}

/// The vault is locked while a script runs: what it has open goes on, but
/// the app logs in to the bastion for it no more, with a login it read before.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn after_a_lock_a_scripts_tunnel_goes_on_and_logs_in_no_more() {
    let app = App::stored().await;
    let out = app.lab.temp.path().join("job");
    let (job, port) = app.tunnelled(&out).await;
    let locker = VaultLocker::new(app.store.clone(), app.manager.clone());
    assert!(locker.lock().unwrap());
    assert!(greeting(port).await.is_some(), "what is open goes on");
    assert_eq!(app.bastion.logins(), 1);

    app.bastion_drops().await;
    assert_eq!(greeting(port).await, None);
    assert_eq!(app.bastion.logins(), 1);
    // Not after the vault is unlocked either: its logins are gone.
    app.store.unlock(MASTER).unwrap();
    assert_eq!(greeting(port).await, None);
    assert_eq!(app.bastion.logins(), 1);
    job.canceller().cancel();
    finish(job).await;
}

/// The same for a host reached through a proxy alone: the proxy's login is
/// sent no more after a lock.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn after_a_lock_a_scripts_tunnel_sends_no_proxy_login() {
    let proxy = TestProxy::http().await;
    proxy.require_login("alice", "pr0xy-s3cret");
    let way = format!("proxy: {}\nproxy_login: {PROXY_SECRET}\n", proxy.url());
    let app = App::start("", &way).await;
    Secrets::new(&*app.store, &app.lab.workspace)
        .add(PROXY_SECRET, "alice:pr0xy-s3cret")
        .unwrap();
    // The user's yes to the login's first use at this proxy.
    let id = HostId::new("Site/r1.yaml");
    if let Err(ProfileError::AddressChanged(changes)) = app.profiles().profile_target(&id) {
        app.profiles()
            .accept_address(&id, &changes.changes)
            .unwrap();
    }
    let out = app.lab.temp.path().join("job");
    let (job, port) = app.tunnelled(&out).await;
    let asked = proxy.connections();
    let locker = VaultLocker::new(app.store.clone(), app.manager.clone());
    assert!(locker.lock().unwrap());
    assert_eq!(greeting(port).await, None);
    assert_eq!(proxy.connections(), asked);
    job.canceller().cancel();
    finish(job).await;
}

/// The bastion's host key is revoked while a script runs: its tunnel opens
/// nothing more over the connection, though it stays open.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_scripts_tunnel_stops_using_a_connection_that_was_undone() {
    let app = App::stored().await;
    let out = app.lab.temp.path().join("job");
    let (job, port) = app.tunnelled(&out).await;
    let file = app.data().join(FILE_NAME);
    let known = fs::read_to_string(&file).unwrap();
    let key = app.bastion.host_key().to_openssh().unwrap();
    fs::write(&file, format!("{known}@revoked * {key}\n")).unwrap();
    assert_eq!(greeting(port).await, None);
    assert_eq!(app.bastion.logins(), 1);
    job.canceller().cancel();
    finish(job).await;
}

/// The bastion's profile is deleted while a script runs: its tunnel leaves
/// the connection for one of its own, with the login it was opened with. No
/// one else uses that one, and it ends with the job.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_scripts_tunnel_logs_in_for_itself_once_the_profile_is_gone() {
    let app = App::stored().await;
    let out = app.lab.temp.path().join("job");
    let (job, port) = app.tunnelled(&out).await;
    app.profiles().delete("bastion").unwrap();
    assert!(greeting(port).await.is_some());
    assert_eq!(app.bastion.logins(), 2);
    assert!(greeting(port).await.is_some());
    assert_eq!(app.bastion.logins(), 2);
    let kept = app.manager.shared_jumps().list();
    assert!(kept.iter().all(|jump| jump.closing), "{kept:?}");
    job.canceller().cancel();
    finish(job).await;
    // At once, not after the grace time.
    app.none_kept().await;
}
