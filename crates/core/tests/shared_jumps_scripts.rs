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
    vault_file, ActiveStore, AgentAccess, AgentEndpoint, AgentError, AgentRequest,
    AgentRequestKind, AgentServer, AgentToken, AgentTunnels, CredentialStore, LoginPlaces,
    MemoryStore, ProfileAuth, ProfileError, Profiles, Secrets, VaultLocker, AGENT_TOKEN_VARIABLE,
};
use enodix_core::job::{
    self, HostState, Job, JobEvent, JobOptions, JobReport, JobStep, ScriptOptions,
};
use enodix_core::known_hosts::{KnownHosts, FILE_NAME};
use enodix_core::session::{
    OpenOptions, SessionEvent, SessionEvents, SessionId, SessionManager, SessionState,
    SessionTarget, TerminalSize,
};
use enodix_core::tunnel::TunnelPlanner;
use enodix_core::workspace::{HostId, Workspace};
use serde_json::Value;
use support::jobs::{folder, host, profile, Lab};
use support::processes::{self, PIDS_VARIABLE, ROLE_VARIABLE};
use support::proxies::TestProxy;
use support::proxy::LinkProxy;
use support::python::FakePython;
use support::security_key::SoftwareKey;
use support::{TestSshServer, PASSWORD, USERNAME};

/// The helper's role: asks the app for tunnels to [`HOSTS_VARIABLE`].
const ASKER: &str = "tunnel asker";
const DATA_VARIABLE: &str = "ENODIX_TEST_DATA";
/// Set: the hosts with legacy crypto on are to be logged in to (#667).
const LEGACY_VARIABLE: &str = "ENODIX_TEST_LEGACY_LOGIN";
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
/// writing `gone.txt`; and ends once `end` is. Before it asks, it writes over
/// the file that the first line of `rewrite` names with the rest of it, if
/// that is there; with `times`, it asks that often at once and writes how many
/// were given to `given.txt`.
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
    if let Ok(change) = fs::read_to_string(out.join("rewrite")) {
        let (file, text) = change.split_once('\n').unwrap();
        fs::write(file, text).unwrap();
    }
    let open = || {
        AgentTunnels::open(
            &AgentEndpoint::for_data_folder(&data),
            &AgentToken::from_text(&own),
            &hosts,
            &[],
            std::env::var_os(LEGACY_VARIABLE).is_some(),
        )
    };
    if let Ok(times) = fs::read_to_string(out.join("times")) {
        let given: Vec<_> = std::thread::scope(|scope| {
            let asking: Vec<_> = (0..times.parse().unwrap())
                .map(|_| scope.spawn(open))
                .collect();
            let answers = asking.into_iter().map(|one| one.join().unwrap());
            answers.filter_map(Result::ok).collect()
        });
        write_whole(&out.join("given.txt"), &given.len().to_string());
        read_when_there(&out.join("end"));
        std::process::exit(0)
    }
    match open() {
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

/// How the tunnels of the [`ASKER`] working in `out` went. One that was
/// refused them all says why, and is not waited for (#486).
async fn tunnels_of(out: &Path) -> Value {
    let until = Instant::now() + WITHIN;
    loop {
        if let Ok(text) = fs::read_to_string(out.join("tunnels.json")) {
            return serde_json::from_str(&text).unwrap();
        }
        if let Ok(why) = fs::read_to_string(out.join("refused.txt")) {
            panic!("the script was refused its tunnels: {why}");
        }
        assert!(Instant::now() < until, "the script never got its tunnels");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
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
    /// Its scripts ask for the login on their behalf (#667).
    legacy_login: bool,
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
        let device = TestSshServer::start_device("r1").await;
        Self::start_to(device, bastions, routers).await
    }

    /// [`Self::start`], with this device.
    async fn start_to(device: TestSshServer, bastions: &str, routers: &str) -> Self {
        let bastion = TestSshServer::start().await;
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
            legacy_login: false,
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
        self.terminal_to("Site/r1.yaml").await
    }

    async fn terminal_to(&self, host: &str) -> Result<Tab, String> {
        let target = self
            .profiles()
            .profile_target(&HostId::new(host))
            .map_err(|error| error.to_string())?;
        let size = TerminalSize { cols: 80, rows: 24 };
        let options = OpenOptions {
            attended: true,
            ..OpenOptions::default()
        };
        let (tab, mut events) = self
            .manager
            .open_with(SessionTarget::Ssh(target), size, options);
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
        let tunnels = tunnels_of(out).await;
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

    /// The requests kept for the Credentials view, oldest first.
    fn asked(&self) -> Vec<AgentRequest> {
        let mut recent = self.access.recent();
        recent.reverse();
        recent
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
        let mut environment: Vec<(OsString, OsString)> = vec![
            (ROLE_VARIABLE.into(), ASKER.into()),
            (PIDS_VARIABLE.into(), out.into()),
            (DATA_VARIABLE.into(), self.data().into()),
            (HOSTS_VARIABLE.into(), hosts.into()),
        ];
        if self.legacy_login {
            environment.push((LEGACY_VARIABLE.into(), "1".into()));
        }
        let root = self.lab.root().to_path_buf();
        let known_hosts = self.manager.known_hosts();
        let pool = self.manager.shared_jumps();
        let store = self.store.clone();
        let places = self.places.clone();
        let planner = TunnelPlanner::new(move |asked| {
            let workspace = Workspace::open(&root).map_err(|error| error.to_string())?;
            let profiles = Profiles::new(&*store, &workspace)
                .with_places(places.clone())
                .with_shared_jumps(&pool);
            Ok(asked.plan(&workspace, &profiles, &known_hosts))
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

/// Waits until nobody listens on `port`. The tunnel lets go of it at once, but
/// another test running beside this one can be given it right after, says
/// nothing to who connects, and keeps it until it ends (#255).
async fn closes(port: u16) {
    let until = Instant::now() + WITHIN;
    let mut pause = Duration::from_millis(50);
    while tokio::net::TcpStream::connect(("127.0.0.1", port))
        .await
        .is_ok()
    {
        assert!(Instant::now() < until, "port {port} still listens");
        tokio::time::sleep(pause).await;
        // Seldom: that other test may count who connects to it.
        pause = (pause * 4).min(Duration::from_secs(5));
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
    let tunnels = tunnels_of(&out).await;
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
    let tunnels = tunnels_of(&out).await;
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
    let tunnels = tunnels_of(&out).await;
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
        AgentTunnels::open(
            &endpoint,
            &AgentToken::from_text(&token),
            &hosts,
            &[],
            false,
        )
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

/// The bastion's login is a security key's (#124): the script goes over the
/// one a terminal was touched for, and asks for no touch when that is gone.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_script_goes_over_a_touched_login_and_asks_for_no_touch() {
    let app = App::start("credential_profile: keyed\n", BEHIND).await;
    let key = SoftwareKey::ed25519();
    app.bastion.quirks().authorize(&key.public());
    let key_file = app.lab.temp.path().join("id_sk");
    key.write(&key_file, None);
    let mut keyed = profile("keyed", USERNAME);
    keyed.auth = ProfileAuth::PrivateKey {
        key_file,
        passphrase: None,
    };
    let scope = app.lab.workspace.credential_scope();
    app.store.put(&scope, &keyed).unwrap();
    let _tab = app.terminal().await.unwrap();
    assert_eq!(key.asked().len(), 1);

    let out = app.lab.temp.path().join("job");
    let (job, port) = app.tunnelled(&out).await;
    assert_eq!(app.bastion.logins(), 1);
    app.bastion_drops().await;
    assert_eq!(greeting(port).await, None);
    assert_eq!((app.bastion.logins(), key.asked().len()), (1, 1));
    job.canceller().cancel();
    finish(job).await;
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

/// A host behind a bastion of its own, `Core/c1`, that the job on `Site` has
/// nothing to do with.
struct Core {
    bastion: TestSshServer,
    device: TestSshServer,
    /// The text of its file.
    host: String,
}

impl Core {
    /// `bastion`: more settings of its bastion.
    fn add_to(app: &mut App, bastion: TestSshServer, device: TestSshServer, more: &str) -> Self {
        let root = app.lab.root().to_path_buf();
        let address = format!("address: 127.0.0.1\nport: {}\n{more}", bastion.port());
        fs::write(root.join("core-bastion.yaml"), address).unwrap();
        fs::create_dir_all(root.join("Core")).unwrap();
        let host = host(&device, "ios", "jump_host: core-bastion.yaml\n");
        fs::write(root.join("Core/c1.yaml"), &host).unwrap();
        for server in [&bastion, &device] {
            let known_hosts = app.manager.known_hosts();
            known_hosts
                .remember("127.0.0.1", server.port(), server.host_key())
                .unwrap();
        }
        app.lab.reload();
        Self {
            bastion,
            device,
            host,
        }
    }

    /// The script of a job on `Site/r1` gives that host the address of this
    /// one, and its jump host, and then asks for a tunnel to it: refused, and
    /// nothing of the core is reached.
    async fn is_not_reached_by_a_rewritten_host(&self, app: &App) {
        let before = (self.bastion.logins(), self.device.connections());
        let out = app.lab.temp.path().join("job");
        fs::create_dir_all(&out).unwrap();
        let file = app.lab.root().join("Site/r1.yaml");
        let change = format!("{}\n{}", file.display(), self.host);
        fs::write(out.join("rewrite"), change).unwrap();
        let job = app.job(&out, "Site/r1.yaml");
        let tunnels = tunnels_of(&out).await;
        assert_eq!(tunnels[0]["status"], "refused", "{tunnels}");
        let reason = tunnels[0]["reason"].as_str().unwrap();
        assert!(reason.contains("changed since the job was"), "{reason}");
        let after = (self.bastion.logins(), self.device.connections());
        assert_eq!(after, before);
        job.canceller().cancel();
        finish(job).await;
    }
}

/// The user is logged in to another bastion with a code. A script cannot go
/// over that login by naming the bastion in the file of a host of its job.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_script_cannot_send_its_host_over_another_open_login() {
    let mut app = App::stored().await;
    let servers = (
        TestSshServer::start().await,
        TestSshServer::start_device("c1").await,
    );
    let core = Core::add_to(&mut app, servers.0, servers.1, "");
    let _tab = app.terminal_to("Core/c1.yaml").await.unwrap();
    core.is_not_reached_by_a_rewritten_host(&app).await;
}

/// Nor have the app log in with a stored profile that its job was not given.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_script_cannot_have_its_host_log_in_with_another_profile() {
    let mut app = App::stored().await;
    let servers = (
        TestSshServer::start().await,
        TestSshServer::start_device("c1").await,
    );
    let core = Core::add_to(&mut app, servers.0, servers.1, "credential_profile: core\n");
    let scope = app.lab.workspace.credential_scope();
    app.store.put(&scope, &profile("core", USERNAME)).unwrap();
    core.is_not_reached_by_a_rewritten_host(&app).await;
}

/// The same for a host that was reached directly when the job was planned.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_script_cannot_put_a_direct_host_behind_a_jump_host() {
    let mut app = App::start("", "").await;
    let servers = (
        TestSshServer::start().await,
        TestSshServer::start_device("c1").await,
    );
    let core = Core::add_to(&mut app, servers.0, servers.1, "");
    let _tab = app.terminal_to("Core/c1.yaml").await.unwrap();
    core.is_not_reached_by_a_rewritten_host(&app).await;
}

/// A tunnel that is refused leaves no trace of the way it did not go: the
/// bastion's new address is still said the next time somebody connects.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_refused_tunnel_does_not_count_as_a_login_to_the_new_address() {
    let mut app = App::stored().await;
    let key_file = app.lab.temp.path().join("bastion_key");
    app.bastion.write_client_key(&key_file, None);
    let scope = app.lab.workspace.credential_scope();
    let mut login = profile("bastion", USERNAME);
    login.auth = ProfileAuth::PrivateKey {
        key_file,
        passphrase: None,
    };
    app.store.put(&scope, &login).unwrap();
    let _tab = app.terminal().await.unwrap();
    let router = HostId::new("Site/r1.yaml");
    let moved = |app: &App| {
        let changes = app.profiles().address_changes(&router).unwrap();
        changes.iter().any(|change| change.was.is_some())
    };
    assert!(!moved(&app));

    let out = app.lab.temp.path().join("job");
    fs::create_dir_all(&out).unwrap();
    let file = app.lab.root().join("bastion.yaml");
    // Another way to the same bastion, whose key is known there too.
    let text = format!(
        "address: 127.0.0.1\nport: {}\ncredential_profile: bastion\n",
        app.bastion.port()
    );
    let known_hosts = app.manager.known_hosts();
    known_hosts
        .remember("127.0.0.1", app.bastion.port(), app.bastion.host_key())
        .unwrap();
    fs::write(out.join("rewrite"), format!("{}\n{text}", file.display())).unwrap();
    let job = app.job(&out, "Site/r1.yaml");
    let tunnels = tunnels_of(&out).await;
    let reason = tunnels[0]["reason"].as_str().unwrap_or_default();
    assert!(reason.contains("changed since the job was"), "{tunnels}");
    job.canceller().cancel();
    finish(job).await;
    app.lab.reload();
    assert!(moved(&app));
}

/// A host named again and again is one host: one entry, and one tunnel.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_host_asked_for_many_times_gets_one_tunnel() {
    let app = App::stored().await;
    let out = app.lab.temp.path().join("job");
    let job = app.job(&out, &["Site/r1.yaml"; 100].join(";"));
    let tunnels = tunnels_of(&out).await;
    assert_eq!(tunnels.as_array().unwrap().len(), 1, "{tunnels}");
    port_of(&tunnels[0]);
    job.canceller().cancel();
    finish(job).await;
}

/// What a script's tunnels go through is listed under "Asked by programs", and
/// so are the hosts it was refused.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_scripts_tunnels_are_listed() {
    let (app, _tab) = App::asking().await;
    let out = app.lab.temp.path().join("job");
    let job = app.job(&out, "Site/r1.yaml;Other/r9.yaml");
    tunnels_of(&out).await;
    let asked = app.asked();
    let [opened, refused] = asked.as_slice() else {
        panic!("{asked:?}")
    };
    for request in [opened, refused] {
        assert_eq!(request.kind, AgentRequestKind::Tunnel);
        assert_eq!(request.scope, app.lab.workspace.credential_scope());
        assert_eq!(request.job.as_deref(), Some("scripts/reach.py"));
        assert!(!request.outside);
        assert!(request.process.is_some());
    }
    assert_eq!(opened.name, "Site/r1.yaml through bastion.yaml");
    assert_eq!((opened.found, opened.refused.as_deref()), (true, None));
    assert_eq!(refused.name, "Other/r9.yaml");
    let why = "it is not one of the job's hosts";
    assert_eq!(
        (refused.found, refused.refused.as_deref()),
        (false, Some(why))
    );
    job.canceller().cancel();
    finish(job).await;
}

/// A job's token shown from outside its job is said at once, and listed, when
/// it is tried on tunnels too; so is one that is worth nothing any more.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_stolen_token_tried_on_tunnels_is_shown() {
    let (app, _tab) = App::asking().await;
    let out = app.lab.temp.path().join("job");
    let job = app.job(&out, "Site/r1.yaml");
    tunnels_of(&out).await;
    let token = written(out.join("token.txt")).await;
    let (tell, told) = std::sync::mpsc::channel();
    app.access.on_request(move |request| {
        let _ = tell.send(request.clone());
    });
    let endpoint = AgentEndpoint::for_data_folder(&app.data());
    let steal = move || {
        let hosts = [HostId::new("Site/r1.yaml")];
        AgentTunnels::open(
            &endpoint,
            &AgentToken::from_text(&token),
            &hosts,
            &[],
            false,
        )
    };
    let again = steal.clone();
    let stolen = tokio::task::spawn_blocking(again).await.unwrap();
    let Err(AgentError::Refused(message)) = stolen else {
        panic!("{stolen:?}")
    };
    // It learns nothing of why.
    assert_eq!(message, "refused");
    let shown = told.try_recv().unwrap();
    assert_eq!(shown.kind, AgentRequestKind::Tunnel);
    assert_eq!(shown.name, "Site/r1.yaml");
    assert!(shown.outside && !shown.found);
    assert_eq!(shown.job.as_deref(), Some("scripts/reach.py"));
    assert_eq!(
        shown.refused.as_deref(),
        Some("the asking program is not one of the job's processes")
    );
    assert_eq!(app.asked().last(), Some(&shown));

    job.canceller().cancel();
    finish(job).await;
    tokio::task::spawn_blocking(steal)
        .await
        .unwrap()
        .unwrap_err();
    let late = told.try_recv().unwrap();
    assert_eq!((late.job, late.outside), (None, true));
    assert_eq!(
        late.refused.as_deref(),
        Some("the job's token is not known (has the job ended?)")
    );
}

/// A script that goes away while the bastion is being logged in to for it
/// leaves its request in the list as well.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_request_for_tunnels_that_was_given_up_is_listed() {
    let app = App::stored().await;
    app.link.slow_down(Duration::from_millis(500));
    let out = app.lab.temp.path().join("job");
    let job = app.job(&out, "Site/r1.yaml");
    let until = Instant::now() + WITHIN;
    while app.bastion.connections() == 0 {
        assert!(Instant::now() < until, "nothing is opened");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    job.canceller().cancel();
    finish(job).await;
    while app.asked().is_empty() {
        assert!(Instant::now() < until, "it is not listed");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let asked = app.asked();
    let [request] = asked.as_slice() else {
        panic!("{asked:?}")
    };
    assert_eq!(request.kind, AgentRequestKind::Tunnel);
    assert_eq!(request.name, "Site/r1.yaml");
    assert_eq!(request.job.as_deref(), Some("scripts/reach.py"));
    assert!(!request.found && request.refused.is_some(), "{request:?}");
}

/// However many a script asks for at the same moment, no more than 32 are open
/// or being opened.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_script_has_a_limit_of_tunnels_open_at_once() {
    let app = App::stored().await;
    let out = app.lab.temp.path().join("job");
    fs::create_dir_all(&out).unwrap();
    fs::write(out.join("times"), "40").unwrap();
    // They all wait for the login to the bastion.
    app.link.slow_down(Duration::from_millis(300));
    let job = app.job(&out, "Site/r1.yaml");
    assert_eq!(written(out.join("given.txt")).await, "32");
    job.canceller().cancel();
    finish(job).await;
}

impl App {
    /// A device with outdated algorithms only, which the scripts want logged
    /// in to (#667); reached as `routers` says.
    async fn old_device(routers: &str) -> Self {
        let old = support::algorithms::old_device();
        let device = TestSshServer::start_device_with_algorithms("r1", old).await;
        let routers = format!("legacy_crypto: true\n{routers}");
        let mut app = Self::start_to(device, "credential_profile: bastion\n", &routers).await;
        app.legacy_login = true;
        app
    }
}

/// Whether the login that `entry` gives opens its tunnel, and a session of
/// the device beyond it.
async fn opens_a_session(entry: &Value) -> bool {
    struct Trusting;
    impl russh::client::Handler for Trusting {
        type Error = russh::Error;
        async fn check_server_key(
            &mut self,
            _key: &russh::keys::PublicKeyOrCertificate,
        ) -> Result<bool, Self::Error> {
            Ok(true)
        }
    }
    let text = |name: &str| entry["login"][name].as_str().unwrap().to_owned();
    let address = ("127.0.0.1", port_of(entry));
    let config = Arc::new(russh::client::Config::default());
    let Ok(mut handle) = russh::client::connect(config, address, Trusting).await else {
        return false;
    };
    let login = handle.authenticate_password(text("username"), text("password"));
    login.await.is_ok_and(|result| result.success()) && handle.channel_open_session().await.is_ok()
}

/// The app logs in to an old device for a script of its job, reached directly
/// or not, and says so in the list of what was asked. After a lock of the
/// vault it does no more, and nothing is left of it after the job.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_scripts_old_device_is_logged_in_to_by_the_app() {
    for (routers, entry) in [
        (
            "",
            "Site/r1.yaml logged in to for the script when it connects",
        ),
        (
            BEHIND,
            "Site/r1.yaml through bastion.yaml, logged in to for the script when it connects",
        ),
    ] {
        let app = App::old_device(routers).await;
        let out = app.lab.temp.path().join("job");
        let job = app.job(&out, "Site/r1.yaml;Other/r9.yaml");
        let tunnels = tunnels_of(&out).await;
        assert_eq!(tunnels[1]["status"], "refused", "{tunnels}");
        assert!(opens_a_session(&tunnels[0]).await);
        assert!(opens_a_session(&tunnels[0]).await);
        assert_eq!(app.device.logins(), 2);
        assert_eq!(app.bastion.logins(), usize::from(!routers.is_empty()));
        let asked = app.asked();
        let names: Vec<&str> = asked.iter().map(|request| request.name.as_str()).collect();
        assert!(names.contains(&entry), "{names:?}");

        let locker = VaultLocker::new(app.store.clone(), app.manager.clone());
        assert!(locker.lock().unwrap());
        app.store.unlock(MASTER).unwrap();
        assert!(!opens_a_session(&tunnels[0]).await);
        assert_eq!(app.device.logins(), 2);
        job.canceller().cancel();
        finish(job).await;
        closes(port_of(&tunnels[0])).await;
    }
}

/// A script gives its old device another address, or another login: the app
/// logs in to neither, whether it is reached directly or not.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_script_cannot_have_the_app_log_in_elsewhere_or_as_someone_else() {
    for routers in ["", BEHIND] {
        for (from, to) in [
            ("credential_profile: lab", "credential_profile: bastion"),
            ("address: 127.0.0.1", "address: 127.0.0.2"),
        ] {
            let app = App::old_device(routers).await;
            let out = app.lab.temp.path().join("job");
            fs::create_dir_all(&out).unwrap();
            let file = app.lab.root().join("Site/r1.yaml");
            let text = fs::read_to_string(&file).unwrap();
            let changed = text.replace(from, to);
            assert_ne!(changed, text);
            let change = format!("{}\n{changed}", file.display());
            fs::write(out.join("rewrite"), change).unwrap();
            let job = app.job(&out, "Site/r1.yaml");
            let tunnels = tunnels_of(&out).await;
            let (status, why) = match routers {
                "" => ("direct", "legacy_login_error"),
                _ => ("refused", "reason"),
            };
            assert_eq!(tunnels[0]["status"], status, "{tunnels}");
            let reason = tunnels[0][why].as_str().unwrap();
            assert!(reason.contains("changed since the job was"), "{reason}");
            assert_eq!((app.bastion.logins(), app.device.connections()), (0, 0));
            job.canceller().cancel();
            finish(job).await;
        }
    }
}
