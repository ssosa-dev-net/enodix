//! Plays the running app for a script that drives a live session (#161),
//! for the Python package's tests (`npm run test:python`):
//!
//! ```text
//! cargo run -p enodix-core --example script_sessions_app -- <data folder> <workspace> <host id> <script> <python> [--answer yes|no] [--production]
//! ```
//!
//! It opens a session to a device of its own (a raw TCP port that echoes
//! what it gets and shows the prompt `<host># ` after each line), records
//! it as the workspace's `<host id>` (in production with `--production`),
//! serves the credential agent of `<data folder>` with live sessions, and
//! runs `<script>` (a path in the workspace) as a script job with the
//! interpreter `<python>`; `ENODIX_CLI` is passed on from its own
//! environment. The user's questions are answered at once: the grant with
//! `--answer` (yes, every session offered, by default), a send's
//! production question with yes. At the end it prints one JSON line:
//! `{"state", "exit_status", "output", "received", "questions"}`, where
//! `received` is what the device got and `questions` lists each question
//! (`{"kind": "grant", "sessions": [names]}` or `{"kind": "send",
//! "lines": <count>, "shown": <the text shown>}`).

use std::ffi::OsString;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use enodix_core::credentials::{AgentAccess, AgentEndpoint, AgentServer, MemoryStore, Profiles};
use enodix_core::job::{self, JobEvent, JobOptions, JobStep, JobTarget, ScriptOptions};
use enodix_core::known_hosts::KnownHosts;
use enodix_core::paste::{PasteRules, PasteSafety, SessionNow};
use enodix_core::script_sessions::{ScriptAsk, ScriptSessions, ScriptSessionsHost};
use enodix_core::session::{
    SessionEvent, SessionId, SessionManager, SessionRecord, SessionRecords, SessionState,
    SessionTarget, TelnetTarget, TerminalSize, TerminalType, DEFAULT_CONNECT_TIMEOUT,
};
use enodix_core::workspace::{Environment, HostId, Workspace};
use serde_json::{json, Value};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

const SIZE: TerminalSize = TerminalSize { cols: 80, rows: 24 };

fn usage() -> ! {
    eprintln!(
        "usage: script_sessions_app <data folder> <workspace> <host id> <script> <python> [--answer yes|no] [--production]"
    );
    std::process::exit(2)
}

struct Host {
    manager: SessionManager,
    records: Arc<SessionRecords>,
}

impl ScriptSessionsHost for Host {
    fn now(&self, session: SessionId) -> SessionNow {
        SessionNow::of(&self.manager, &self.records, session, None)
    }

    fn rules(&self) -> PasteRules {
        PasteRules::default()
    }

    fn sessions(&self) -> Vec<(SessionId, SessionRecord)> {
        self.records.all()
    }
}

/// A device on a raw TCP port: shows `<name># `, echoes what it gets, and
/// after each Enter shows the prompt again. Keeps what it got.
async fn device(name: String, received: Arc<Mutex<Vec<u8>>>) -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move {
        while let Ok((mut stream, _)) = listener.accept().await {
            let received = received.clone();
            let prompt = format!("{name}# ");
            tokio::spawn(async move {
                if stream.write_all(prompt.as_bytes()).await.is_err() {
                    return;
                }
                let mut buffer = [0u8; 4096];
                while let Ok(read) = stream.read(&mut buffer).await {
                    if read == 0 {
                        break;
                    }
                    received.lock().unwrap().extend_from_slice(&buffer[..read]);
                    let mut answer = Vec::new();
                    for byte in &buffer[..read] {
                        if *byte == b'\r' {
                            answer.extend_from_slice(b"\r\n");
                            answer.extend_from_slice(prompt.as_bytes());
                        } else if *byte != b'\n' {
                            answer.push(*byte);
                        }
                    }
                    if stream.write_all(&answer).await.is_err() {
                        break;
                    }
                }
            });
        }
    });
    port
}

#[tokio::main]
async fn main() {
    let mut given: Vec<String> = Vec::new();
    let mut allow = true;
    let mut production = false;
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--answer" => {
                allow = match args.next().as_deref() {
                    Some("yes") => true,
                    Some("no") => false,
                    _ => usage(),
                }
            }
            "--production" => production = true,
            _ if arg.starts_with("--") => usage(),
            _ => given.push(arg),
        }
    }
    let [data, root, host, script, python] = &given[..] else {
        usage()
    };
    let workspace = Workspace::open(root).unwrap_or_else(|error| {
        eprintln!("cannot open the workspace: {error}");
        std::process::exit(1)
    });
    let host = HostId::new(host.as_str());
    let name = host
        .as_str()
        .rsplit('/')
        .next()
        .unwrap_or_default()
        .trim_end_matches(".yaml")
        .to_string();

    let received = Arc::new(Mutex::new(Vec::new()));
    let port = device(name.clone(), received.clone()).await;
    let manager = SessionManager::new(KnownHosts::in_memory());
    let records = Arc::new(SessionRecords::new());
    let (session, mut events) = manager.open(
        SessionTarget::Raw(TelnetTarget {
            line: Default::default(),
            tls: None,
            anti_idle: None,
            host: "127.0.0.1".into(),
            port,
            connect_timeout: DEFAULT_CONNECT_TIMEOUT,
            jump_hosts: Vec::new(),
            terminal_type: TerminalType::default(),
            proxy: None,
        }),
        SIZE,
    );
    loop {
        match events.next().await {
            Some(SessionEvent::State(SessionState::Connected)) => break,
            Some(SessionEvent::Output(bytes)) => events.acknowledge(bytes.len()),
            Some(SessionEvent::State(_)) => {}
            other => {
                eprintln!("the session did not connect: {other:?}");
                std::process::exit(1)
            }
        }
    }
    records.record(
        session,
        SessionRecord {
            host: Some(host.clone()),
            workspace: Some(workspace.root().to_path_buf()),
            safety: PasteSafety {
                environment: production.then_some(Environment::Production),
                ..PasteSafety::default()
            },
            ..SessionRecord::new(&name, &name)
        },
    );
    // A terminal showing it: reads and acknowledges everything.
    tokio::spawn(async move {
        while let Some(event) = events.next().await {
            if let SessionEvent::Output(bytes) = event {
                events.acknowledge(bytes.len());
            }
        }
    });

    let access = AgentAccess::new();
    let scripts = ScriptSessions::new(
        manager.clone(),
        Arc::new(Host {
            manager: manager.clone(),
            records: records.clone(),
        }),
    );
    scripts.follow(&access);
    let questions: Arc<Mutex<Vec<Value>>> = Arc::default();
    let asked = questions.clone();
    let answering = scripts.clone();
    scripts.on_question(move |question| {
        let (entry, chosen) = match &question.ask {
            ScriptAsk::Grant { sessions, .. } => (
                json!({
                    "kind": "grant",
                    "sessions": sessions.iter().map(|s| s.name.clone()).collect::<Vec<_>>(),
                }),
                (
                    allow,
                    sessions.iter().map(|s| SessionId(s.session)).collect(),
                ),
            ),
            ScriptAsk::Send { lines, shown, .. } => (
                json!({"kind": "send", "lines": lines, "shown": shown}),
                (true, Vec::new()),
            ),
        };
        asked.lock().unwrap().push(entry);
        // Answered off this call, as the user would answer later.
        let answering = answering.clone();
        let id = question.id;
        std::thread::spawn(move || answering.answer_question(id, chosen.0, &chosen.1));
        true
    });
    let _agent = AgentServer::start_with_sessions(
        AgentEndpoint::for_data_folder(&PathBuf::from(data)),
        Arc::new(MemoryStore::new()),
        access.clone(),
        scripts.clone(),
    )
    .unwrap_or_else(|error| {
        eprintln!("cannot serve the agent: {error}");
        std::process::exit(1)
    });

    let store = MemoryStore::new();
    let profiles = Profiles::new(&store, &workspace);
    let plan = job::plan(
        &workspace,
        &profiles,
        &JobTarget::Hosts {
            ids: vec![host.clone()],
        },
        &JobStep::Script {
            path: script.clone(),
        },
    )
    .unwrap_or_else(|error| {
        eprintln!("cannot plan the job: {error}");
        std::process::exit(1)
    });
    let options = JobOptions {
        script: Some(ScriptOptions {
            interpreter: PathBuf::from(python),
            cli: std::env::var_os("ENODIX_CLI").map(PathBuf::from),
            environment: vec![(OsString::from("ENODIX_DATA_DIR"), OsString::from(data))],
            agent: Some(access.clone()),
            tunnels: None,
        }),
        ..JobOptions::default()
    };
    let mut job = job::start(&manager, plan, options).unwrap_or_else(|error| {
        eprintln!("cannot start the job: {error}");
        std::process::exit(1)
    });
    let report = loop {
        match tokio::time::timeout(Duration::from_secs(150), job.next()).await {
            Ok(Some(JobEvent::Finished(report))) => break report,
            Ok(Some(_)) => {}
            Ok(None) | Err(_) => {
                eprintln!("the job never finished");
                std::process::exit(1)
            }
        }
    };
    let result = report.hosts.first();
    let summary = json!({
        "state": result.map(|result| format!("{:?}", result.state)),
        "exit_status": result.and_then(|result| result.exit_status),
        "output": result.map(|result| result.output.clone()),
        "received": String::from_utf8_lossy(&received.lock().unwrap()),
        "questions": *questions.lock().unwrap(),
    });
    println!("{summary}");
}
