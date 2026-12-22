//! A log folder with a life (#154): two copies of the app log sessions to it,
//! rename hosts and delete old logs, in an order a seed gives, and then
//! somebody who can write the folder and knows how the record is made does
//! something to it. What the app does goes through the core's public API;
//! the sessions are real ones, to a device that is a TCP port.
//!
//! [`World::live`] is what the check must have nothing to say against,
//! [`tamper`] what it must find or at least name ([`Tampered::is_told`]).
//!
//! Not in the harness's `mod.rs`: only the tests of the logs need it, and the
//! shell's tests, which share the harness, have not all it uses.

// Each test binary uses some of it.
#![allow(dead_code)]

use std::collections::BTreeSet;
use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, SystemTime};

use enodix_core::configs::ConfigStore;
use enodix_core::history;
use enodix_core::logging::{
    wait_until_recorded, LogCheck, LogFolder, LogNameTemplate, SessionLog, RECORD_FOLDER,
};
use enodix_core::session::{
    SessionEvent, SessionEvents, SessionId, SessionManager, SessionRecords, SessionState,
    SessionTarget, TelnetTarget, TerminalSize, TerminalType, DEFAULT_CONNECT_TIMEOUT,
};
use enodix_core::workspace::{HostId, Workspace};
use rand::rngs::StdRng;
use rand::{RngExt, SeedableRng};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use tempfile::TempDir;

use crate::support;
use crate::support::tcp::TcpService;

const LONG: Duration = Duration::from_secs(60);
const DAY: Duration = Duration::from_secs(86_400);

/// Names of hosts and quick connections: few, so that they are used again.
const NAMES: [&str; 5] = ["r1", "R1", "sw1", "SW1", "core"];

const TEMPLATES: [&str; 4] = ["", "{date}_{host}", "{address}", "{host}_{time}"];

pub fn sha256(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

/// Whether two names that differ only in the case of their letters are two
/// files in `folder`.
pub fn case_counts(folder: &Path) -> bool {
    let probe = folder.join("case-probe");
    fs::write(&probe, "").unwrap();
    let counts = !folder.join("CASE-PROBE").exists();
    fs::remove_file(probe).unwrap();
    counts
}

/// The files below the two folders logs go to, by the names the record gives
/// them.
pub fn log_files(root: &Path) -> Vec<String> {
    let mut files = Vec::new();
    let mut folders = vec!["quick connect".to_owned(), "workspaces".to_owned()];
    while let Some(folder) = folders.pop() {
        for entry in fs::read_dir(root.join(&folder)).into_iter().flatten() {
            let entry = entry.unwrap();
            let name = format!("{folder}/{}", entry.file_name().to_str().unwrap());
            if entry.file_type().unwrap().is_dir() {
                folders.push(name);
            } else {
                files.push(name);
            }
        }
    }
    files.sort();
    files
}

/// The record's files, in order.
pub fn records(root: &Path) -> Vec<PathBuf> {
    let mut files: Vec<PathBuf> = fs::read_dir(root.join(RECORD_FOLDER))
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .filter(|path| {
            path.extension()
                .is_some_and(|extension| extension == "jsonl")
                && !path.ends_with("to-copy.jsonl")
        })
        .collect();
    files.sort();
    files
}

/// Adds lines that fit to the end of the record, each with what `entries`
/// say, as someone who knows how would.
pub fn forge(root: &Path, entries: &[Value]) {
    let record = records(root).pop().unwrap();
    let text = fs::read_to_string(&record).unwrap();
    let mut last = text.lines().last().unwrap().to_owned();
    let mut record = fs::OpenOptions::new().append(true).open(record).unwrap();
    for entry in entries {
        let mut line = json!({
            "prev": sha256(last.as_bytes()),
            "at": chrono::Local::now().to_rfc3339(),
        });
        let line_object = line.as_object_mut().unwrap();
        line_object.extend(entry.as_object().unwrap().clone());
        last = line.to_string();
        record.write_all(format!("{last}\n").as_bytes()).unwrap();
    }
}

/// Holds the lock of the record in `root`, as another program can: until this
/// is dropped, no copy of the app writes there, and what each did waits. Who
/// is first after that is left to chance.
pub fn hold(root: &Path) -> fs::File {
    let folder = root.join(RECORD_FOLDER);
    fs::create_dir_all(&folder).unwrap();
    let mut options = fs::OpenOptions::new();
    options.write(true).create(true).truncate(false);
    let lock = options.open(folder.join(".lock")).unwrap();
    lock.lock().unwrap();
    lock
}

/// One copy of the app, with a writer of its own for the record.
struct App {
    manager: SessionManager,
    logs: LogFolder,
}

struct Open {
    app: usize,
    id: SessionId,
    events: SessionEvents,
    /// The disk its log is on is full.
    full: Arc<AtomicBool>,
}

/// A disk that is full from when a test says so.
pub struct FullWhen(pub fs::File, pub Arc<AtomicBool>);

impl Write for FullWhen {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        if self.1.load(Ordering::SeqCst) {
            return Err(io::Error::other("the disk is full"));
        }
        self.0.write(bytes)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.0.flush()
    }
}

pub struct World {
    temp: TempDir,
    pub root: PathBuf,
    rng: StdRng,
    device: TcpService,
    case_counts: bool,
    workspace: Workspace,
    configs: ConfigStore,
    apps: Vec<App>,
    open: Vec<Open>,
    /// The lock of the record, while somebody else has it.
    held: Option<fs::File>,
    /// What was done, for who reads that a seed failed.
    pub did: Vec<String>,
}

impl World {
    /// A new one, with `logs` applied to each app's log folder. `writers`:
    /// how many there are for the record, one for both apps or two.
    pub async fn new(
        seed: u64,
        writers: usize,
        mut logs: impl FnMut(LogFolder) -> LogFolder,
    ) -> Self {
        let mut rng = StdRng::seed_from_u64(seed);
        let temp = TempDir::new().unwrap();
        let root = temp.path().join("logs");
        fs::create_dir_all(&root).unwrap();
        let lab = temp.path().join("lab");
        fs::create_dir_all(lab.join("Site")).unwrap();
        fs::write(lab.join("_workspace.yaml"), "id: lab-1\n").unwrap();
        fs::write(lab.join("r1.yaml"), "address: 127.0.0.1\n").unwrap();
        fs::write(lab.join("SW1.yaml"), "address: 127.0.0.1\n").unwrap();
        let template = TEMPLATES[rng.random_range(0..TEMPLATES.len())];
        let mut did = vec![format!("file names: {template:?}")];
        if rng.random_bool(0.5) {
            // An older version logged here.
            let folder = root
                .join("quick connect")
                .join(NAMES[rng.random_range(0..NAMES.len())]);
            fs::create_dir_all(&folder).unwrap();
            fs::write(folder.join("2026-01-01_10-00-00.log"), "old\n").unwrap();
            fs::write(folder.join("127.0.0.1.log"), "older\n").unwrap();
            did.push(format!("logs from before the record in {folder:?}"));
        }
        // One folder by two names: each has a writer of its own, which only
        // the lock on the file keeps from the other's, as in two processes.
        let other = match writers {
            1 => root.clone(),
            _ => root.join("..").join("logs"),
        };
        let apps = [root.clone(), other]
            .into_iter()
            .map(|root| App {
                manager: support::manager(),
                logs: logs(
                    LogFolder::new(root)
                        .with_name_template(LogNameTemplate::parse(template).unwrap()),
                ),
            })
            .collect();
        Self {
            case_counts: case_counts(temp.path()),
            workspace: Workspace::open(&lab).unwrap(),
            configs: ConfigStore::new(temp.path().join("configs")),
            device: TcpService::echo("interface up").await,
            temp,
            root,
            rng,
            apps,
            open: Vec::new(),
            held: None,
            did,
        }
    }

    pub fn path(&self) -> &Path {
        self.temp.path()
    }

    /// The log folder, as each copy of the app has it.
    pub fn logs(&self) -> impl Iterator<Item = &LogFolder> {
        self.apps.iter().map(|app| &app.logs)
    }

    pub fn rng(&mut self) -> &mut StdRng {
        &mut self.rng
    }

    fn pick<T: Clone>(&mut self, from: &[T]) -> T {
        from[self.rng.random_range(0..from.len())].clone()
    }

    /// Does `steps` things the app or its user does.
    pub async fn live(&mut self, steps: usize) {
        for _ in 0..steps {
            if self.held.is_none() && self.rng.random_bool(0.15) {
                self.did.push("the record is locked".into());
                self.held = Some(hold(&self.root));
            }
            match self.rng.random_range(0..100) {
                0..38 => self.start().await,
                38..58 => self.finish().await,
                58..74 => self.rename(),
                74..80 => self.add_host(),
                80..92 => self.age(),
                92..96 => self.crash_while_logging(),
                _ => self.crash_while_recording(),
            }
            // The record's times are in milliseconds. That two copies of the
            // app do something to one log in the same one is left out: which
            // was first, nobody can tell then.
            tokio::time::sleep(Duration::from_millis(2)).await;
            // Often the next thing happens before this one is recorded.
            let settles = if self.held.is_some() { 0.3 } else { 0.6 };
            if self.rng.random_bool(settles) {
                self.settle();
            }
        }
    }

    /// Waits until the record has everything.
    pub fn settle(&mut self) {
        if let Some(lock) = self.held.take() {
            self.did.push("the record is free".into());
            lock.unlock().unwrap();
        }
        for app in &self.apps {
            assert!(wait_until_recorded(app.logs.root(), LONG));
        }
    }

    async fn start(&mut self) {
        let app = self.rng.random_range(0..self.apps.len());
        let hosts: Vec<HostId> = self.hosts();
        let logs = &self.apps[app].logs;
        let (name, log) = if self.rng.random_bool(0.6) && !hosts.is_empty() {
            let host = hosts[self.rng.random_range(0..hosts.len())].clone();
            let log = logs.host_log(&self.workspace, &host).unwrap();
            (host.to_string(), log)
        } else {
            let name = NAMES[self.rng.random_range(0..NAMES.len())];
            (format!("quick {name}"), logs.quick_log(name))
        };
        let keep = self.rng.random_bool(0.6);
        let bare = self.rng.random_bool(0.2);
        let log = log
            .with_keep_days(keep.then_some(30))
            .with_raw(self.rng.random_bool(0.2))
            // Without it, two logs can hold the same.
            .with_header(!bare);
        self.did.push(format!(
            "app {app} logs {name}{}",
            if keep { ", deleting old ones" } else { "" }
        ));
        self.log(app, log, !bare).await;
    }

    async fn log(&mut self, app: usize, log: SessionLog, says_more: bool) {
        let target = SessionTarget::Raw(TelnetTarget {
            host: "127.0.0.1".into(),
            port: self.device.port(),
            line: Default::default(),
            tls: None,
            anti_idle: None,
            connect_timeout: DEFAULT_CONNECT_TIMEOUT,
            terminal_type: TerminalType::default(),
            jump_hosts: Vec::new(),
            proxy: None,
        });
        let size = TerminalSize { cols: 80, rows: 24 };
        let full = Arc::new(AtomicBool::new(false));
        let disk = full.clone();
        let log = log.with_sink(move |file| Box::new(FullWhen(file, disk.clone())));
        let (id, events) = self.apps[app].manager.open_logged(target, size, Some(log));
        let mut open = Open {
            app,
            id,
            events,
            full,
        };
        open.until("up").await;
        if says_more {
            let word = format!("w{:08x}", self.rng.random::<u32>());
            let line = format!("{word}\r").into_bytes();
            self.apps[app].manager.write(id, line).unwrap();
            open.until(&word).await;
        }
        self.open.push(open);
        if self.rng.random_bool(0.6) {
            self.finish_one(self.open.len() - 1).await;
        }
    }

    async fn finish(&mut self) {
        if !self.open.is_empty() {
            let one = self.rng.random_range(0..self.open.len());
            self.finish_one(one).await;
        }
    }

    async fn finish_one(&mut self, one: usize) {
        let mut open = self.open.remove(one);
        if self.rng.random_bool(0.2) {
            // Its log ends before it does.
            self.did
                .push(format!("a log of app {} cannot be written", open.app));
            open.full.store(true, Ordering::SeqCst);
            let line = b"and so on\r".to_vec();
            self.apps[open.app].manager.write(open.id, line).unwrap();
            open.until_the_log_fails().await;
        }
        self.did.push(format!("app {} ends a session", open.app));
        self.apps[open.app].manager.close(open.id).unwrap();
        open.until_closed().await;
    }

    /// Ends every session.
    pub async fn finish_all(&mut self) {
        while !self.open.is_empty() {
            self.finish_one(0).await;
        }
        self.settle();
    }

    fn hosts(&self) -> Vec<HostId> {
        let mut hosts = Vec::new();
        for folder in ["", "Site/"] {
            for file in fs::read_dir(self.workspace.root().join(folder)).unwrap() {
                let file = file.unwrap().file_name().into_string().unwrap();
                if file.ends_with(".yaml") && !file.starts_with('_') {
                    hosts.push(HostId::new(format!("{folder}{file}")));
                }
            }
        }
        hosts.sort();
        hosts
    }

    /// Whether a host file can be made for `name`, but for the host `not`.
    fn is_free(&self, name: &str, not: Option<&HostId>) -> bool {
        let file = format!("{name}.yaml");
        self.hosts().iter().all(|host| {
            let same = if self.case_counts {
                host.as_str() == file
            } else {
                host.as_str().eq_ignore_ascii_case(&file)
            };
            !same || Some(host) == not
        })
    }

    fn rename(&mut self) {
        let hosts = self.hosts();
        if hosts.is_empty() {
            return;
        }
        let host = self.pick(&hosts);
        let moved = if self.rng.random_bool(0.2) {
            let folder = if host.as_str().contains('/') {
                ""
            } else {
                "Site"
            };
            self.did.push(format!("{host} goes to folder {folder:?}"));
            self.workspace.move_host(&host, folder)
        } else {
            let name = self.pick(&NAMES);
            if !host.as_str().contains('/') && !self.is_free(name, Some(&host)) {
                return;
            }
            self.did.push(format!("{host} is renamed to {name}"));
            self.workspace.rename_host(&host, name)
        };
        let Ok(moved) = moved else {
            self.did.push("(which was refused)".into());
            return;
        };
        let app = &self.apps[self.rng.random_range(0..self.apps.len())];
        let records = SessionRecords::new();
        let sessions = history::Sessions {
            manager: &app.manager,
            records: &records,
        };
        // Logs of an earlier host of that name may be in the way: they stay.
        let carried = history::carry(
            &self.workspace,
            &moved.hosts,
            &app.logs,
            &self.configs,
            Some(sessions),
        );
        if !carried.left.is_empty() {
            self.did.push("(some of its logs stayed)".into());
        }
    }

    fn add_host(&mut self) {
        let name = self.pick(&NAMES);
        if self.is_free(name, None) {
            self.did.push(format!("new host {name}"));
            let file = self.workspace.root().join(format!("{name}.yaml"));
            fs::write(file, "address: 127.0.0.1\n").unwrap();
            self.workspace = Workspace::open(self.workspace.root()).unwrap();
        }
    }

    /// Time goes by for the logs there are.
    fn age(&mut self) {
        self.did.push("40 days go by".into());
        for file in log_files(&self.root) {
            // An open one can be gone by now.
            if let Ok(file) = fs::File::options().write(true).open(self.root.join(file)) {
                let _ = file.set_modified(SystemTime::now() - 40 * DAY);
            }
        }
    }

    fn newest_record(&self) -> Option<PathBuf> {
        // The folder may be there and hold no record yet.
        let folder = self.root.join(RECORD_FOLDER).exists();
        folder.then(|| records(&self.root).pop()).flatten()
    }

    /// Another copy of the app is killed while it logs.
    fn crash_while_logging(&mut self) {
        self.settle();
        // Nor on a line another crash cut short.
        let record = self.newest_record();
        if !record.is_some_and(|record| fs::read(record).unwrap().ends_with(b"\n")) {
            return;
        }
        let name = self.pick(&NAMES);
        let folder = self.root.join("quick connect").join(name);
        let file = format!("crashed-{}.log", self.rng.random::<u32>());
        fs::create_dir_all(&folder).unwrap();
        fs::write(folder.join(&file), "half a li").unwrap();
        // The folder as it is spelled there.
        let there = fs::read_dir(self.root.join("quick connect"))
            .unwrap()
            .map(|entry| entry.unwrap().file_name().to_str().unwrap().to_owned())
            .filter(|other| other.eq_ignore_ascii_case(name))
            .find(|other| !self.case_counts || other == name)
            .unwrap();
        self.did.push(format!("a crash while {name} is logged"));
        let id = format!("{:032x}", self.rng.random::<u128>());
        forge(
            &self.root,
            &[json!({
                "kind": "started",
                "file": format!("quick connect/{there}/{file}"),
                "id": id,
            })],
        );
    }

    /// Or while it writes the record.
    fn crash_while_recording(&mut self) {
        self.settle();
        if let Some(record) = self.newest_record() {
            self.did.push("a crash while the record is written".into());
            let mut record = fs::OpenOptions::new().append(true).open(record).unwrap();
            record.write_all(b"{\"prev\":\"12").unwrap();
        }
    }
}

impl Open {
    async fn until(&mut self, text: &str) {
        let mut seen = Vec::new();
        while !String::from_utf8_lossy(&seen).contains(text) {
            let event = tokio::time::timeout(LONG, self.events.next()).await;
            match event.unwrap().unwrap() {
                SessionEvent::Output(bytes) => {
                    self.events.acknowledge(bytes.len());
                    seen.extend_from_slice(&bytes);
                }
                SessionEvent::State(SessionState::Closed(why)) => panic!("closed: {why:?}"),
                _ => {}
            }
        }
    }

    async fn until_the_log_fails(&mut self) {
        loop {
            let event = tokio::time::timeout(LONG, self.events.next()).await;
            match event.unwrap().unwrap() {
                SessionEvent::Output(bytes) => self.events.acknowledge(bytes.len()),
                SessionEvent::LogFailed(_) => return,
                _ => {}
            }
        }
    }

    async fn until_closed(&mut self) {
        loop {
            let event = tokio::time::timeout(LONG, self.events.next()).await;
            match event.unwrap().unwrap() {
                SessionEvent::Output(bytes) => self.events.acknowledge(bytes.len()),
                SessionEvent::State(SessionState::Closed(_)) => return,
                _ => {}
            }
        }
    }
}

/// What somebody did to a folder with logs.
#[derive(Debug)]
pub struct Tampered {
    pub what: String,
    /// Each file it was done to, by the names it had and has.
    files: Vec<Vec<String>>,
    /// What was put into the record, to explain it.
    forged: Vec<Value>,
    /// Only the check failing will do.
    must_fail: bool,
    case_counts: bool,
    /// Another log holds the same as the one it was done to.
    twin: bool,
}

impl Tampered {
    /// Whether `check` found it, or names each file it was done to among
    /// those it cannot vouch for or the record tells something of.
    pub fn is_told(&self, check: &LogCheck) -> bool {
        !check.passed || (!self.must_fail && self.is_named(check))
    }

    fn is_named(&self, check: &LogCheck) -> bool {
        let mut told = BTreeSet::new();
        told.extend(&check.unfinished);
        told.extend(&check.earlier);
        if !self.forged.is_empty() {
            told.extend(check.deleted.iter().map(|log| &log.file));
            let since = check.since_kept.as_ref().unwrap();
            told.extend(since.moved.iter().flat_map(|log| [&log.from, &log.file]));
            told.extend(since.finished.iter().chain(&since.started));
            told.extend(&since.restored);
        }
        let same = |a: &str, b: &str| a == b || (!self.case_counts && a.eq_ignore_ascii_case(b));
        let is_told = |name: &String| told.iter().any(|told| same(told, name));
        self.files.iter().all(|names| names.iter().any(is_told))
    }

    /// [`Tampered::is_told`] for a copy, which `before` had checked.
    pub fn is_told_in_copy(&self, check: &LogCheck, before: &LogCheck) -> bool {
        self.is_told(check)
            // One the app deleted is listed as such once its copy is gone.
            || check.deleted.len() > before.deleted.len()
            // One file is the copy of all that hold the same.
            || (self.twin && !self.forged.is_empty() && self.is_named(check))
            || self.only_numbers(check)
    }

    /// Whether all it did was to change the number that a copy of a log got
    /// because its name was taken: `x.log` and `x.log (2)`. One that is not
    /// the app's is named.
    fn only_numbers(&self, check: &LogCheck) -> bool {
        let names = self.files.iter().flatten();
        let logs: BTreeSet<_> = names.map(|file| file.split(" (").next()).collect();
        let is_named = || {
            let new = self.what.split_once("renamed to ").map(|(_, new)| new);
            new.is_some_and(|new| check.numbered.iter().any(|name| name == new))
        };
        logs.len() == 1 && (self.what.contains("swapped with") || is_named())
    }
}

/// The line of `entries` that a log is `kind` with the id of `file`, if the
/// record of `root` has one.
fn id_of(root: &Path, file: &str) -> Option<String> {
    let mut id = None;
    for record in records(root) {
        for line in fs::read_to_string(record).unwrap().lines() {
            let line: Value = serde_json::from_str(line).unwrap_or_default();
            if line["kind"] == "started" && line["file"] == file {
                id = line["id"].as_str().map(Into::into);
            }
        }
    }
    id
}

/// Somebody does something to the logs in `root`, or to the record up to the
/// line of the hash `kept`, and may add lines that fit to the record.
/// `before` is the check with that hash. `None`: there was nothing to do it
/// to.
pub fn tamper(rng: &mut StdRng, root: &Path, kept: &str, before: &LogCheck) -> Option<Tampered> {
    let files = log_files(root);
    if files.is_empty() {
        return None;
    }
    let file = files[rng.random_range(0..files.len())].clone();
    let other = files[rng.random_range(0..files.len())].clone();
    let (path, beside) = (root.join(&file), root.join(&other));
    let folder = file.rsplit_once('/').unwrap().0.to_owned();
    let n: u16 = rng.random();
    // A name nothing has, sometimes in another folder.
    let new = match rng.random_range(0..3) {
        0 => format!("quick connect/new/{n}.log"),
        1 => format!("{folder}/{n}.log"),
        _ => format!("{file} (2)"),
    };
    if files.contains(&new) {
        return None;
    }
    let id = |rng: &mut StdRng| format!("{:032x}", rng.random::<u128>());
    let started = |file: &str, id: &str| json!({ "kind": "started", "file": file, "id": id });
    let finished = |file: &str, id: &str, bytes: &[u8]| {
        json!({
            "kind": "finished", "file": file, "id": id,
            "size": bytes.len(), "sha256": sha256(bytes),
        })
    };
    let moved = |from: &str, file: &str| json!({ "kind": "moved", "from": from, "file": file });
    let deleted =
        |file: &str| json!({ "kind": "deleted", "file": file, "why": "kept for 30 days" });
    let log = |rng: &mut StdRng, file: &str, bytes: &[u8]| {
        let id = id(rng);
        vec![started(file, &id), finished(file, &id, bytes)]
    };
    let bytes = fs::read(&path).unwrap();
    let since = before.since_kept.as_ref().unwrap();
    // A log is named as it is called now, and as it was at the kept hash.
    let names = |file: &String| {
        let mut names = vec![file.clone()];
        let moved = since.moved.iter().filter(|log| log.file == *file);
        names.extend(moved.map(|log| log.from.clone()));
        names
    };
    let is_earlier = |file: &String| before.earlier.contains(file);
    let mut done = Tampered {
        what: String::new(),
        files: vec![names(&file)],
        forged: Vec::new(),
        must_fail: false,
        case_counts: case_counts(root),
        twin: {
            let mut others = files.iter().filter(|other| **other != file);
            others.any(|other| fs::read(root.join(other)).unwrap() == bytes)
        },
    };
    match rng.random_range(0..7) {
        0 => {
            done.what = "changed".into();
            let mut other = bytes.clone();
            other.push(b'!');
            fs::write(&path, &other).unwrap();
            done.forged = match rng.random_range(0..7) {
                0 => vec![],
                1 => vec![finished(&file, "", &other)],
                2 => vec![finished(
                    &file,
                    &id_of(root, &file).unwrap_or_default(),
                    &other,
                )],
                3 => vec![started(&file, &id(rng))],
                4 => [vec![deleted(&file)], log(rng, &file, &other)].concat(),
                5 => log(rng, &file, &other),
                _ => [
                    vec![moved(&file, "quick connect/away.log")],
                    log(rng, &file, &other),
                ]
                .concat(),
            };
        }
        1 => {
            done.what = "removed".into();
            fs::remove_file(&path).unwrap();
            done.forged = match rng.random_range(0..7) {
                0 => vec![],
                1 => vec![deleted(&file)],
                2 if other != file => vec![moved(&file, &other)],
                2 | 3 => vec![moved(&file, &new)],
                4 => vec![moved(&folder, "quick connect/other")],
                5 => vec![json!({ "kind": "earlier", "files": [file] })],
                _ => vec![started(&file, &id(rng))],
            };
            // Whatever it says, only a deleted log may be away.
            done.must_fail = done
                .forged
                .first()
                .is_none_or(|line| line["kind"] != "deleted");
            // Or one that nobody knows what it held can pass for another such
            // log, from before the record: both are named.
            if done.forged.first() == Some(&moved(&file, &other)) && is_earlier(&other) {
                done.must_fail = false;
                done.files.push(names(&other));
                if since.started.contains(&file) {
                    done.files[0].push(other.clone());
                }
            }
        }
        2 => {
            done.what = format!("renamed to {new}");
            fs::create_dir_all(root.join(&new).parent().unwrap()).unwrap();
            fs::rename(&path, root.join(&new)).unwrap();
            done.files[0].push(new.clone());
            done.forged = match rng.random_range(0..3) {
                0 => vec![],
                1 => vec![moved(&file, &new)],
                _ => [vec![deleted(&file)], log(rng, &new, &bytes)].concat(),
            };
            done.must_fail = done.forged.is_empty();
        }
        3 => {
            let others = fs::read(&beside).unwrap();
            if others == bytes {
                return None;
            }
            done.what = format!("swapped with {other}");
            fs::write(&path, &others).unwrap();
            fs::write(&beside, &bytes).unwrap();
            done.files.push(names(&other));
            done.forged = match rng.random_range(0..3) {
                0 => vec![],
                1 => vec![
                    moved(&file, "quick connect/away.log"),
                    moved(&other, &file),
                    moved("quick connect/away.log", &other),
                ],
                _ => [
                    vec![deleted(&file), deleted(&other)],
                    log(rng, &file, &others),
                    log(rng, &other, &bytes),
                ]
                .concat(),
            };
        }
        4 => {
            done.what = format!("beside a new file {new}");
            done.files = vec![vec![new.clone()]];
            fs::create_dir_all(root.join(&new).parent().unwrap()).unwrap();
            fs::write(root.join(&new), "never logged\n").unwrap();
            done.forged = match rng.random_range(0..5) {
                0 => vec![],
                1 => log(rng, &new, b"never logged\n"),
                2 => vec![finished(&new, "", b"never logged\n")],
                3 => vec![started(&new, &id(rng))],
                _ => vec![moved("quick connect/away.log", &new)],
            };
            done.must_fail = done.forged.is_empty();
        }
        5 if other != file => {
            done.what = format!("removed, and {other} put in its place");
            fs::remove_file(&path).unwrap();
            fs::rename(&beside, &path).unwrap();
            done.files.push(names(&other));
            // One started since then is named as it is called now.
            if since.started.contains(&other) {
                done.files[1].push(file.clone());
            }
            done.forged = match rng.random_range(0..3) {
                0 => vec![],
                1 => vec![moved(&other, &file)],
                _ => vec![deleted(&file), moved(&other, &file)],
            };
            done.must_fail = done.forged.is_empty();
        }
        _ => {
            // One line up to the kept one is taken out or changed, or a line
            // put in before it.
            let mut all = Vec::new();
            for record in records(root) {
                let text = fs::read_to_string(&record).unwrap();
                all.push((record, text));
            }
            let lines: Vec<(usize, usize)> = all
                .iter()
                .enumerate()
                .flat_map(|(day, (_, text))| (0..text.lines().count()).map(move |n| (day, n)))
                .collect();
            let hash =
                |(day, n): (usize, usize)| sha256(all[day].1.lines().nth(n).unwrap().as_bytes());
            let end = lines.iter().position(|line| hash(*line) == kept).unwrap();
            let (day, n) = lines[rng.random_range(0..=end)];
            let (record, text) = &all[day];
            let mut now: Vec<String> = text.lines().map(Into::into).collect();
            match rng.random_range(0..3) {
                0 => drop(now.remove(n)),
                1 => now[n] = now[n].replacen("\"at\":\"2", "\"at\":\"3", 1),
                _ => now.insert(n, now[n].clone()),
            }
            fs::write(record, now.join("\n") + "\n").unwrap();
            done.what = format!("beside line {n} of {record:?}");
            done.files.clear();
            done.must_fail = true;
        }
    }
    if !done.forged.is_empty() {
        if rng.random_bool(0.4) {
            // They may lie about when, too: as if late, or yet to come.
            let mut text = String::new();
            for record in records(root) {
                text.push_str(&fs::read_to_string(record).unwrap());
            }
            let lines: Vec<&str> = text.lines().collect();
            for entry in &mut done.forged {
                let line = lines[rng.random_range(0..lines.len())];
                entry["at"] = match serde_json::from_str::<Value>(line) {
                    Ok(line) if rng.random_bool(0.8) => line["at"].clone(),
                    _ => "2099-01-01T00:00:00Z".into(),
                };
            }
        }
        forge(root, &done.forged);
    }
    done.what = format!("{file} {}", done.what);
    Some(done)
}

/// The seeds to try: `count` of them, or those that the environment
/// variable `ENODIX_LOG_SEEDS` says (`100..2000`), for a longer run by hand.
pub fn seeds(count: u64) -> std::ops::Range<u64> {
    let Ok(range) = std::env::var("ENODIX_LOG_SEEDS") else {
        return 0..count;
    };
    let (from, to) = range.split_once("..").expect("a range as 100..2000");
    from.parse().unwrap()..to.parse().unwrap()
}
