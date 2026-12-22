//! The headless binary's `session` commands (#161): a script the app runs
//! as a job drives the live sessions the user grants it. This test process
//! plays the app: it serves the core's credential agent with live sessions
//! (`AgentServer::start_with_sessions`), keeps a session open to a device
//! that echoes what it gets (a raw TCP port), and runs a script job whose
//! stand-in interpreter runs the built binary, so the binary is one of the
//! job's processes and holds its token, as under a real script.
//!
//! What is checked is what a script sees: the exit status, the JSON on
//! standard output, the reason on standard error; and what the device got.

use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use enodix_core::credentials::{
    AgentAccess, AgentEndpoint, AgentServer, MemoryStore, Profiles, AGENT_TOKEN_VARIABLE, REFUSED,
};
use enodix_core::job::{
    self, HostState, JobEvent, JobOptions, JobReport, JobStep, JobTarget, ScriptOptions,
};
use enodix_core::known_hosts::KnownHosts;
use enodix_core::paste::{PasteRules, SessionNow};
use enodix_core::script_sessions::{ScriptAsk, ScriptQuestion, ScriptSessions, ScriptSessionsHost};
use enodix_core::session::{
    SessionEvent, SessionId, SessionManager, SessionRecord, SessionRecords, SessionState,
    SessionTarget, TelnetTarget, TerminalSize, TerminalType, DEFAULT_CONNECT_TIMEOUT,
};
use enodix_core::tunnel::{Planned, TunnelPlan, TunnelPlanner};
use enodix_core::workspace::{HostId, Workspace};
use serde_json::Value;
use tempfile::TempDir;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use tokio::sync::mpsc;

const BINARY: &str = env!("CARGO_BIN_EXE_enodix-cli");
const DATA_DIR_VARIABLE: &str = "ENODIX_DATA_DIR";
const SCOPE: &str = "cli-sessions-test";
const WAIT: Duration = Duration::from_secs(60);
const SIZE: TerminalSize = TerminalSize { cols: 80, rows: 24 };

/// The binary run outside any job, with the data folder `data`.
fn outside(data: &Path, args: &[&str]) -> Output {
    Command::new(BINARY)
        .args(args)
        .env(DATA_DIR_VARIABLE, data)
        .env_remove(AGENT_TOKEN_VARIABLE)
        .output()
        .unwrap()
}

fn stderr(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr).into_owned()
}

#[test]
fn what_it_refuses_before_asking_anything() {
    let temp = TempDir::new().unwrap();
    for (args, why) in [
        (&["session"][..], "session needs one of"),
        (&["session", "steal"][..], "unknown session call"),
        (&["session", "list", "extra"][..], "unexpected argument"),
        (&["session", "list", "--all"][..], "--all"),
        (&["session", "read"][..], "session read needs a session"),
        (&["session", "read", "r1"][..], "is not a session"),
        (&["session", "read", "-1"][..], "-1"),
        (&["session", "send"][..], "session send needs a session"),
        (
            &["session", "send", "1", "a", "b"][..],
            "unexpected argument",
        ),
        (&["session", "send", "1", "--quiet", "a"][..], "--quiet"),
        (&["session", "expect", "1"][..], "a session and a pattern"),
        (
            &["session", "expect", "1", "x", "--timeout", "0"][..],
            "--timeout takes seconds",
        ),
        (
            &["session", "expect", "1", "x", "--timeout", "3601"][..],
            "--timeout takes seconds",
        ),
        (
            &["session", "expect", "1", "x", "--timeout", "soon"][..],
            "--timeout takes seconds",
        ),
    ] {
        let output = outside(temp.path(), args);
        assert_eq!(
            output.status.code(),
            Some(2),
            "{args:?}: {}",
            stderr(&output)
        );
        assert!(
            stderr(&output).contains(why),
            "{args:?}: {}",
            stderr(&output)
        );
        assert!(output.stdout.is_empty(), "{args:?}");
    }
    // Outside a job, nothing is even asked of the app.
    for args in [
        &["session", "list"][..],
        &["session", "ask", "r1"][..],
        &["session", "send", "1", "show version"][..],
        &["session", "send", "1"][..],
        &["session", "read", "1"][..],
        &["session", "expect", "1", "#"][..],
    ] {
        let output = outside(temp.path(), args);
        assert_eq!(output.status.code(), Some(1), "{args:?}");
        assert!(
            stderr(&output).contains("only when") && stderr(&output).contains("as a job"),
            "{args:?}: {}",
            stderr(&output)
        );
    }
}

#[test]
fn with_a_token_but_no_app_running_it_says_so() {
    let temp = TempDir::new().unwrap();
    let output = Command::new(BINARY)
        .args(["session", "list"])
        .env(DATA_DIR_VARIABLE, temp.path())
        .env(AGENT_TOKEN_VARIABLE, "made-up")
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(1));
    assert!(
        stderr(&output).contains("is not running"),
        "{}",
        stderr(&output)
    );
}

#[tokio::test]
async fn a_token_from_outside_a_job_is_refused() {
    let lab = Lab::new();
    let output = Command::new(BINARY)
        .args(["session", "ask", "r1"])
        .env(DATA_DIR_VARIABLE, lab.data())
        .env(AGENT_TOKEN_VARIABLE, "made-up")
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(1));
    assert!(stderr(&output).contains(REFUSED), "{}", stderr(&output));
    assert!(output.stdout.is_empty());
}

/// One run of the binary inside the job: its arguments, and what it
/// reads on standard input (`None`: nothing given).
struct Call {
    args: &'static [&'static str],
    input: Option<&'static str>,
}

/// What one [`Call`] gave.
struct Done {
    status: i32,
    stdout: String,
    stderr: String,
}

impl Done {
    fn json(&self) -> Value {
        assert_eq!(self.status, 0, "{}", self.stderr);
        serde_json::from_str(&self.stdout).unwrap_or_else(|_| panic!("{}", self.stdout))
    }
}

#[tokio::test]
async fn a_script_s_binary_drives_the_session_the_user_grants() {
    let mut lab = Lab::new();
    let (device, r1) = lab.open_r1().await;
    let calls = [
        Call {
            args: &["session", "list"],
            input: None,
        },
        Call {
            args: &["session", "ask", "r1"],
            input: None,
        },
        Call {
            args: &["session", "send", "SESSION", "echo first"],
            input: None,
        },
        // The text from standard input: a password stays off the command
        // line.
        Call {
            args: &["session", "send", "SESSION"],
            input: Some("echo second"),
        },
        Call {
            args: &["session", "expect", "SESSION", "/sec+ond/"],
            input: None,
        },
        Call {
            args: &[
                "session",
                "expect",
                "SESSION",
                "never-shows",
                "--timeout",
                "0.3",
            ],
            input: None,
        },
        Call {
            args: &["session", "send", "SESSION", "--no-enter", "third"],
            input: None,
        },
        Call {
            args: &["session", "read", "SESSION"],
            input: None,
        },
        Call {
            args: &["session", "list"],
            input: None,
        },
    ];
    let out = lab.temp.path().join("job");
    let mut job = lab.start(&out, &calls, r1);
    let question = tokio::time::timeout(WAIT, lab.questions.recv())
        .await
        .expect("the user is asked")
        .unwrap();
    assert_eq!(question.job, "scripts/drive.py");
    let ScriptAsk::Grant { sessions, .. } = &question.ask else {
        panic!("{question:?}");
    };
    assert_eq!(sessions.len(), 1);
    assert!(lab.scripts.answer_question(question.id, true, &[r1]));
    let report = finish(&mut job).await;
    let [result] = report.hosts.as_slice() else {
        panic!("{report:?}");
    };
    assert_eq!(result.state, HostState::Done, "{}", result.output);
    let done = results(&out, calls.len());

    // Nothing granted before the user said so.
    assert_eq!(done[0].json()["format"], 1);
    assert_eq!(done[0].json()["sessions"], Value::Array(Vec::new()));
    let granted = done[1].json();
    let [session] = granted["sessions"].as_array().unwrap().as_slice() else {
        panic!("{granted}");
    };
    assert_eq!(session["session"], r1.0);
    assert_eq!(session["name"], "r1");
    assert_eq!(session["host"], "Site/r1.yaml");
    assert_eq!(session["ended"], Value::Null);
    assert_eq!(done[2].json()["lines"], 1);
    assert_eq!(done[3].json()["lines"], 1);
    let shown = done[4].json();
    let text = shown["text"].as_str().unwrap();
    assert!(text.contains("echo first"), "{shown}");
    assert!(text.ends_with("second"), "{shown}");
    assert_eq!(shown["dropped"], false);
    // A pattern that never shows: exit status 6, saying what it waited for.
    assert_eq!(done[5].status, 6, "{}", done[5].stderr);
    assert!(done[5].stderr.contains("never-shows"), "{}", done[5].stderr);
    assert!(done[5].stdout.is_empty());
    assert_eq!(done[6].json()["lines"], 1);
    // Still granted, and the session shows what was sent.
    assert!(done[7].json()["text"].is_string());
    let listed = done[8].json();
    assert_eq!(listed["sessions"][0]["session"], r1.0);
    assert_eq!(listed["sessions"][0]["ended"], Value::Null);

    // The device got the lines, each with Enter but the last.
    let received = device.received();
    let first = received.find("echo first").expect(&received);
    let second = received.find("echo second").expect(&received);
    assert!(first < second, "{received:?}");
    assert!(received.ends_with("third"), "{received:?}");
    assert!(!received.ends_with("third\r"), "{received:?}");
    // The run ended with its job, and its grant with it.
    assert!(lab.scripts.grants().is_empty());
}

#[tokio::test]
async fn a_script_s_binary_refused_by_the_user_or_the_gates_says_why() {
    let mut lab = Lab::new();
    let (device, r1) = lab.open_r1().await;
    let calls = [
        // Not granted yet: nothing reaches the session.
        Call {
            args: &["session", "send", "SESSION", "echo early"],
            input: None,
        },
        Call {
            args: &["session", "ask", "r1"],
            input: None,
        },
        // A control character, as #342 refuses in a snippet's steps.
        Call {
            args: &["session", "send", "SESSION", "-"],
            input: Some("echo ok\necho \u{1b}[2J"),
        },
        Call {
            args: &["session", "list"],
            input: None,
        },
    ];
    let out = lab.temp.path().join("job");
    let mut job = lab.start(&out, &calls, r1);
    let question = tokio::time::timeout(WAIT, lab.questions.recv())
        .await
        .expect("the user is asked")
        .unwrap();
    assert!(lab.scripts.answer_question(question.id, true, &[r1]));
    finish(&mut job).await;
    let done = results(&out, calls.len());
    assert_eq!(done[0].status, 1);
    assert!(done[0].stdout.is_empty());
    assert!(
        done[0].stderr.contains("is not granted to this script run"),
        "{}",
        done[0].stderr
    );
    assert_eq!(done[1].json()["sessions"].as_array().unwrap().len(), 1);
    assert_eq!(done[2].status, 1, "{}", done[2].stdout);
    assert!(done[2].stderr.contains("line 2"), "{}", done[2].stderr);
    assert_eq!(done[3].json()["sessions"].as_array().unwrap().len(), 1);
    let received = device.received();
    assert!(!received.contains("echo"), "{received:?}");
}

/// In a script job `tunnel` asks the app (#125) and prints its answer in the
/// form it always had; an app that opens none leaves it to the binary.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_scripts_tunnels_are_asked_of_the_app() {
    let lab = Lab::new();
    let site = lab.workspace.root().join("Site");
    fs::write(site.join("jump.yaml"), "address: 192.0.2.9\n").unwrap();
    fs::write(
        site.join("r1.yaml"),
        "address: 192.0.2.1\njump_host: Site/jump.yaml\n",
    )
    .unwrap();
    let calls = [Call {
        args: &["tunnel", "WORKSPACE", "--port", "443"],
        input: None,
    }];
    let planner = TunnelPlanner::new(|asked| {
        assert_eq!(asked.ports(), [443]);
        let refused = |host: &HostId| Planned::Refused {
            host: host.clone(),
            reason: "the app says so".into(),
        };
        Ok(TunnelPlan {
            hosts: asked.hosts().iter().map(refused).collect(),
        })
    });
    for (name, planner, reason) in [
        ("app", Some(planner), "the app says so"),
        ("here", None, "no stored credential profile"),
    ] {
        let out = lab.temp.path().join(name);
        let mut job = lab.start_with(&out, &calls, SessionId(1), planner);
        let asked_app = name == "app";
        finish(&mut job).await;
        let done = results(&out, 1).remove(0);
        assert_eq!(done.status, 0, "{}", done.stderr);
        let line = done.json();
        assert_eq!(line["format"], 1);
        let [entry] = line["tunnels"].as_array().unwrap().as_slice() else {
            panic!("{line}")
        };
        assert_eq!(entry["host"], "Site/r1.yaml");
        assert_eq!(entry["status"], "refused");
        assert!(entry["reason"].as_str().unwrap().contains(reason), "{line}");
        assert_eq!(done.stderr.contains("opened here"), !asked_app);
    }
}

/// Runs the job's calls: one line each in the stand-in interpreter, its
/// status, standard output and standard error to `<n>.code`, `<n>.out`
/// and `<n>.err` in `out`. `SESSION` in the arguments is the session's
/// number, `WORKSPACE` the job's workspace. The text given on standard input is written to `<n>.in` first.
fn interpreter(out: &Path, calls: &[Call]) -> PathBuf {
    let mut windows = String::from("@echo off\r\n");
    let mut unix = String::from("#!/bin/sh\n");
    for (n, call) in calls.iter().enumerate() {
        let file = |end: &str| out.join(format!("{n}.{end}"));
        let input = call.input.map(|text| {
            fs::write(file("in"), text).unwrap();
            file("in")
        });
        let windows_args: Vec<String> = call
            .args
            .iter()
            .map(|arg| match *arg {
                "SESSION" => "%SESSION%".to_string(),
                "WORKSPACE" => "\"%ENODIX_WORKSPACE%\"".to_string(),
                arg => format!("\"{arg}\""),
            })
            .collect();
        let unix_args: Vec<String> = call
            .args
            .iter()
            .map(|arg| match *arg {
                "SESSION" => "\"$SESSION\"".to_string(),
                "WORKSPACE" => "\"$ENODIX_WORKSPACE\"".to_string(),
                arg => format!("'{arg}'"),
            })
            .collect();
        let windows_input = input
            .as_ref()
            .map(|path| format!(" < \"{}\"", path.display()))
            .unwrap_or_else(|| " < nul".into());
        let unix_input = input
            .as_ref()
            .map(|path| format!(" < '{}'", path.display()))
            .unwrap_or_else(|| " < /dev/null".into());
        windows.push_str(&format!(
            "\"%ENODIX_CLI%\" {}{windows_input} > \"{}\" 2> \"{}\"\r\n> \"{}\" echo %ERRORLEVEL%\r\n",
            windows_args.join(" "),
            file("out").display(),
            file("err").display(),
            file("code").display(),
        ));
        unix.push_str(&format!(
            "\"$ENODIX_CLI\" {}{unix_input} > '{}' 2> '{}'\necho $? > '{}'\n",
            unix_args.join(" "),
            file("out").display(),
            file("err").display(),
            file("code").display(),
        ));
    }
    let path = out.join(if cfg!(windows) {
        "python.cmd"
    } else {
        "python"
    });
    if cfg!(windows) {
        fs::write(&path, windows).unwrap();
    } else {
        fs::write(&path, unix).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
        }
    }
    path
}

fn results(out: &Path, count: usize) -> Vec<Done> {
    (0..count)
        .map(|n| {
            let read = |end: &str| fs::read_to_string(out.join(format!("{n}.{end}")));
            let status = read("code")
                .unwrap_or_else(|_| panic!("call {n} never ran"))
                .trim()
                .parse()
                .unwrap();
            Done {
                status,
                stdout: read("out").unwrap(),
                stderr: read("err").unwrap(),
            }
        })
        .collect()
}

async fn finish(job: &mut job::Job) -> JobReport {
    loop {
        let event = tokio::time::timeout(WAIT, job.next())
            .await
            .expect("the job ends")
            .expect("the job reports its end");
        if let JobEvent::Finished(report) = event {
            return report;
        }
    }
}

/// A device on a raw TCP port that echoes what it gets and keeps it.
struct Echo {
    port: u16,
    received: Arc<Mutex<Vec<u8>>>,
}

impl Echo {
    async fn start() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let received = Arc::new(Mutex::new(Vec::new()));
        let kept = received.clone();
        tokio::spawn(async move {
            while let Ok((mut stream, _)) = listener.accept().await {
                let kept = kept.clone();
                tokio::spawn(async move {
                    let mut buffer = [0u8; 4096];
                    while let Ok(read) = stream.read(&mut buffer).await {
                        if read == 0 {
                            break;
                        }
                        kept.lock().unwrap().extend_from_slice(&buffer[..read]);
                        if stream.write_all(&buffer[..read]).await.is_err() {
                            break;
                        }
                    }
                });
            }
        });
        Self { port, received }
    }

    fn target(&self) -> TelnetTarget {
        TelnetTarget {
            line: Default::default(),
            tls: None,
            anti_idle: None,
            host: "127.0.0.1".into(),
            port: self.port,
            connect_timeout: DEFAULT_CONNECT_TIMEOUT,
            jump_hosts: Vec::new(),
            terminal_type: TerminalType::default(),
            proxy: None,
        }
    }

    fn received(&self) -> String {
        String::from_utf8_lossy(&self.received.lock().unwrap()).into_owned()
    }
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

/// The app's side: a workspace holding `r1`, a session manager and its
/// records, and the agent offering scripts its sessions.
struct Lab {
    temp: TempDir,
    workspace: Workspace,
    access: Arc<AgentAccess>,
    manager: SessionManager,
    records: Arc<SessionRecords>,
    scripts: ScriptSessions,
    questions: mpsc::UnboundedReceiver<ScriptQuestion>,
    _agent: AgentServer,
}

impl Lab {
    fn new() -> Self {
        let temp = TempDir::new().unwrap();
        let root = temp.path().join("ws");
        for (path, text) in [
            ("_workspace.yaml", format!("id: {SCOPE}\n")),
            ("Site/r1.yaml", "address: 192.0.2.1\n".into()),
            ("scripts/drive.py", "print('drives')\n".into()),
        ] {
            let file = root.join(path);
            fs::create_dir_all(file.parent().unwrap()).unwrap();
            fs::write(file, text).unwrap();
        }
        let workspace = Workspace::open(&root).unwrap();
        let access = AgentAccess::new();
        let manager = SessionManager::new(KnownHosts::in_memory());
        let records = Arc::new(SessionRecords::new());
        let scripts = ScriptSessions::new(
            manager.clone(),
            Arc::new(Host {
                manager: manager.clone(),
                records: records.clone(),
            }),
        );
        scripts.follow(&access);
        let (asked, questions) = mpsc::unbounded_channel();
        scripts.on_question(move |question| asked.send(question.clone()).is_ok());
        let data = temp.path().join("data");
        fs::create_dir_all(&data).unwrap();
        let agent = AgentServer::start_with_sessions(
            AgentEndpoint::for_data_folder(&data),
            Arc::new(MemoryStore::new()),
            access.clone(),
            scripts.clone(),
        )
        .unwrap();
        Self {
            temp,
            workspace,
            access,
            manager,
            records,
            scripts,
            questions,
            _agent: agent,
        }
    }

    fn data(&self) -> PathBuf {
        self.temp.path().join("data")
    }

    /// A session to `r1` (the echoing device), as the app records it,
    /// its output read and acknowledged as a terminal would.
    async fn open_r1(&self) -> (Echo, SessionId) {
        let device = Echo::start().await;
        let (id, mut events) = self.manager.open(SessionTarget::Raw(device.target()), SIZE);
        tokio::time::timeout(WAIT, async {
            loop {
                match events.next().await {
                    Some(SessionEvent::State(SessionState::Connected)) => break,
                    Some(SessionEvent::Output(bytes)) => events.acknowledge(bytes.len()),
                    Some(SessionEvent::State(SessionState::Connecting)) => {}
                    other => panic!("{other:?}"),
                }
            }
        })
        .await
        .expect("the session connects");
        self.records.record(
            id,
            SessionRecord {
                host: Some(HostId::new("Site/r1.yaml")),
                workspace: Some(self.workspace.root().to_path_buf()),
                ..SessionRecord::new("r1", "r1")
            },
        );
        tokio::spawn(async move {
            while let Some(event) = events.next().await {
                if let SessionEvent::Output(bytes) = event {
                    events.acknowledge(bytes.len());
                }
            }
        });
        (device, id)
    }

    /// Starts the script job on `r1`, its interpreter making `calls` with
    /// `session` for `SESSION`.
    fn start(&self, out: &Path, calls: &[Call], session: SessionId) -> job::Job {
        self.start_with(out, calls, session, None)
    }

    /// The same, the app opening the script's tunnels as `tunnels` plans
    /// them.
    fn start_with(
        &self,
        out: &Path,
        calls: &[Call],
        session: SessionId,
        tunnels: Option<TunnelPlanner>,
    ) -> job::Job {
        fs::create_dir_all(out).unwrap();
        let interpreter = interpreter(out, calls);
        let store = MemoryStore::new();
        let profiles = Profiles::new(&store, &self.workspace);
        let plan = job::plan(
            &self.workspace,
            &profiles,
            &JobTarget::Folder {
                path: "Site".into(),
            },
            &JobStep::Script {
                path: "scripts/drive.py".into(),
            },
        )
        .unwrap();
        let environment: Vec<(OsString, OsString)> = vec![
            (DATA_DIR_VARIABLE.into(), self.data().into()),
            ("SESSION".into(), session.0.to_string().into()),
        ];
        let options = JobOptions {
            script: Some(ScriptOptions {
                interpreter,
                cli: Some(PathBuf::from(BINARY)),
                environment,
                agent: Some(self.access.clone()),
                tunnels,
            }),
            ..JobOptions::default()
        };
        job::start(&self.manager, plan, options).unwrap()
    }
}
