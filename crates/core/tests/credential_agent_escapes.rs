//! A script that has a process outside its job ask the credential agent
//! (#95): on Linux and macOS through `setsid`, on Windows through WMI. To
//! the agent that process is any program outside a job, so it gets
//! nothing without the user's yes. And cancelling the job (Linux) ends a
//! process that left the job's process group while the script still ran.
//!
//! The processes are this test binary run again as helpers: the job's
//! "script" ([`ESCAPER`]) starts the asking program ([`ASKER`]) outside the
//! job, without the job's token.

mod support;

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use enodix_core::credentials::{
    AgentAccess, AgentEndpoint, AgentQuestion, AgentServer, AgentStore, CredentialProfile,
    CredentialStore, MemoryStore, ProfileAuth, Profiles,
};
use enodix_core::job::{
    self, HostState, Job, JobEvent, JobOptions, JobReport, JobStep, JobTarget, ScriptOptions,
};
use enodix_core::workspace::Workspace;
use support::processes::{self, PIDS_VARIABLE, ROLE_VARIABLE};
use support::python::FakePython;
use tempfile::TempDir;

const SCOPE: &str = "escapes-test";
const ASKER: &str = "escaped asker";
const ESCAPER: &str = "escaper";
#[cfg(target_os = "linux")]
const SLEEPER: &str = "escaped sleeper";
const DATA_VARIABLE: &str = "ENODIX_TEST_DATA";
/// How the escaper starts the asker: `setsid` (Unix), `wmi` (Windows),
/// `sleeper` (Linux: a process that only waits).
const WAY_VARIABLE: &str = "ENODIX_TEST_ESCAPE";
const WAIT: Duration = Duration::from_secs(60);

#[test]
fn helper() {
    processes::play();
    match processes::role().as_deref() {
        Some(ASKER) => ask(),
        Some(ESCAPER) => escape(),
        #[cfg(target_os = "linux")]
        Some(SLEEPER) => sleep(),
        _ => {}
    }
}

fn out_dir() -> PathBuf {
    PathBuf::from(std::env::var_os(PIDS_VARIABLE).unwrap())
}

fn write_whole(path: &Path, text: &str) {
    let temporary = path.with_extension("tmp");
    fs::write(&temporary, text).unwrap();
    fs::rename(&temporary, path).unwrap();
}

/// Asks for the `lab` profile without a token; writes what it got.
fn ask() -> ! {
    let data = PathBuf::from(std::env::var_os(DATA_VARIABLE).unwrap());
    let store = AgentStore::connect_with(&AgentEndpoint::for_data_folder(&data), None)
        .unwrap()
        .expect("the agent listens");
    let got = match store.get(SCOPE, "lab") {
        Ok(Some(profile)) => format!("given {}", profile.username),
        Ok(None) => "none".into(),
        Err(error) => format!("refused {error}"),
    };
    write_whole(&out_dir().join("answers.txt"), &got);
    std::process::exit(0)
}

#[cfg(target_os = "linux")]
fn sleep() -> ! {
    write_whole(
        &out_dir().join("sleeper.pid"),
        &std::process::id().to_string(),
    );
    std::thread::sleep(WAIT);
    std::process::exit(0)
}

/// The job's script: starts the asker outside the job, then waits for its
/// answer (or, for the sleeper, until it is cancelled).
fn escape() -> ! {
    let out = out_dir();
    let way = std::env::var(WAY_VARIABLE).unwrap();
    let exe = std::env::current_exe().unwrap();
    let args = ["--exact", "helper", "--nocapture", "--test-threads=1", "-q"];
    let role = if way == "sleeper" {
        "escaped sleeper"
    } else {
        ASKER
    };
    let vars: Vec<(String, String)> = vec![
        (ROLE_VARIABLE.into(), role.into()),
        (PIDS_VARIABLE.into(), out.display().to_string()),
        (DATA_VARIABLE.into(), std::env::var(DATA_VARIABLE).unwrap()),
    ];
    let started: Result<(), String> = match way.as_str() {
        #[cfg(unix)]
        "setsid" | "sleeper" => {
            use std::os::unix::process::CommandExt;
            let mut command = Command::new(&exe);
            command
                .args(args)
                .env_remove(enodix_core::credentials::AGENT_TOKEN_VARIABLE);
            for (name, value) in &vars {
                command.env(name, value);
            }
            // SAFETY: setsid is async-signal-safe.
            unsafe {
                command.pre_exec(|| {
                    libc::setsid();
                    Ok(())
                });
            }
            command.spawn().map(|_| ()).map_err(|e| e.to_string())
        }
        #[cfg(windows)]
        "wmi" => {
            // Started by the WMI service: none of our environment, so a
            // batch file sets it (not the job's own `asker.cmd`).
            let batch = out.join("escaped.cmd");
            let mut text = String::from("@echo off\r\n");
            for (name, value) in &vars {
                text.push_str(&format!("set \"{name}={value}\"\r\n"));
            }
            text.push_str(&format!("\"{}\" {}\r\n", exe.display(), args.join(" ")));
            fs::write(&batch, text).unwrap();
            let line = format!("cmd /c \"{}\"", batch.display());
            let script = format!(
                "$r = Invoke-CimMethod -ClassName Win32_Process -MethodName Create -Arguments @{{CommandLine='{}'}}; exit $r.ReturnValue",
                line.replace('\'', "''")
            );
            Command::new("powershell")
                .args(["-NoProfile", "-NonInteractive", "-Command", &script])
                .status()
                .map_err(|e| e.to_string())
                .and_then(|s| {
                    if s.success() {
                        Ok(())
                    } else {
                        Err(format!("wmi: {s}"))
                    }
                })
        }
        other => Err(format!("no way {other} here")),
    };
    write_whole(
        &out.join("escape.txt"),
        &started.map_or_else(|e| format!("failed {e}"), |()| "started".into()),
    );
    let until = Instant::now() + WAIT;
    while way != "sleeper" && !out.join("answers.txt").exists() && Instant::now() < until {
        std::thread::sleep(Duration::from_millis(20));
    }
    if way == "sleeper" {
        std::thread::sleep(WAIT);
    }
    std::process::exit(0)
}

fn read_when_there(path: &Path) -> String {
    let until = Instant::now() + WAIT;
    loop {
        if let Ok(text) = fs::read_to_string(path) {
            return text;
        }
        assert!(Instant::now() < until, "{} never came", path.display());
        std::thread::sleep(Duration::from_millis(20));
    }
}

struct Lab {
    temp: TempDir,
    workspace: Workspace,
    store: Arc<MemoryStore>,
    access: Arc<AgentAccess>,
    questions: Arc<Mutex<Vec<AgentQuestion>>>,
    _agent: AgentServer,
}

impl Lab {
    /// The job's workspace open in the app; the user answers each question
    /// with `answer` (`None`: never).
    fn new(answer: Option<bool>) -> Self {
        let temp = TempDir::new().unwrap();
        let root = temp.path().join("ws");
        for (path, text) in [
            ("_workspace.yaml", format!("id: {SCOPE}\n")),
            (
                "Site/r1.yaml",
                "address: 192.0.2.1\ncredential_profile: lab\n".into(),
            ),
            ("scripts/escape.py", "print('escapes')\n".into()),
        ] {
            let file = root.join(path);
            fs::create_dir_all(file.parent().unwrap()).unwrap();
            fs::write(file, text).unwrap();
        }
        let workspace = Workspace::open(&root).unwrap();
        let store = MemoryStore::new();
        store
            .put(
                SCOPE,
                &CredentialProfile {
                    name: "lab".into(),
                    username: "lab-user".into(),
                    auth: ProfileAuth::Password {
                        password: "pw".into(),
                    },
                    enable_secret: None,
                },
            )
            .unwrap();
        let store = Arc::new(store);
        let access = AgentAccess::open_to(SCOPE);
        access.set_question_timeout(Duration::from_millis(500));
        let questions = Arc::new(Mutex::new(Vec::new()));
        let keeping = questions.clone();
        let answering = Arc::downgrade(&access);
        access.on_question(move |question| {
            keeping.lock().unwrap().push(question.clone());
            if let (Some(allow), Some(access)) = (answer, answering.upgrade()) {
                access.answer_question(question.id, allow);
            }
            true
        });
        let data = temp.path().join("data");
        fs::create_dir_all(&data).unwrap();
        let agent = AgentServer::start(
            AgentEndpoint::for_data_folder(&data),
            store.clone(),
            access.clone(),
        )
        .unwrap();
        Self {
            temp,
            workspace,
            store,
            access,
            questions,
            _agent: agent,
        }
    }

    fn start(&self, way: &str, out: &Path) -> Job {
        fs::create_dir_all(out).unwrap();
        let python = FakePython::running(
            out,
            "asker",
            &processes::tree_line(),
            &processes::tree_line(),
        );
        let profiles = Profiles::new(self.store.as_ref(), &self.workspace);
        let plan = job::plan(
            &self.workspace,
            &profiles,
            &JobTarget::Folder {
                path: "Site".into(),
            },
            &JobStep::Script {
                path: "scripts/escape.py".into(),
            },
        )
        .unwrap();
        let options = JobOptions {
            script: Some(ScriptOptions {
                interpreter: python.path.clone(),
                cli: None,
                environment: vec![
                    (ROLE_VARIABLE.into(), ESCAPER.into()),
                    (PIDS_VARIABLE.into(), out.into()),
                    (DATA_VARIABLE.into(), self.temp.path().join("data").into()),
                    (WAY_VARIABLE.into(), way.into()),
                ],
                agent: Some(self.access.clone()),
            }),
            ..JobOptions::default()
        };
        job::start(&support::manager(), plan, options).unwrap()
    }
}

async fn finish(job: &mut Job) -> JobReport {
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

/// The way this system's script gets a process outside its job.
fn way() -> &'static str {
    if cfg!(windows) {
        "wmi"
    } else {
        "setsid"
    }
}

#[tokio::test]
async fn a_process_outside_the_job_gets_nothing_without_the_users_yes() {
    let lab = Lab::new(None);
    let out = lab.temp.path().join("job");
    let mut job = lab.start(way(), &out);
    let report = finish(&mut job).await;
    assert_eq!(
        report.hosts[0].state,
        HostState::Done,
        "{}",
        report.hosts[0].output
    );
    assert_eq!(read_when_there(&out.join("escape.txt")), "started");
    let got = read_when_there(&out.join("answers.txt"));
    assert!(got.starts_with("refused"), "{got}");
    // The user was asked, about the program the system names.
    let questions = lab.questions.lock().unwrap().clone();
    assert_eq!(questions.len(), 1, "{questions:?}");
    assert_eq!(questions[0].name, "lab");
    let request = &lab.access.recent()[0];
    assert!(request.outside, "{request:?}");
    assert_eq!(request.job, None);
    assert!(!request.found);
}

#[tokio::test]
async fn a_process_outside_the_job_gets_the_open_workspaces_login_only_after_a_yes() {
    let lab = Lab::new(Some(true));
    let out = lab.temp.path().join("job");
    let mut job = lab.start(way(), &out);
    finish(&mut job).await;
    assert_eq!(read_when_there(&out.join("answers.txt")), "given lab-user");
    assert_eq!(lab.questions.lock().unwrap().len(), 1);
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn cancelling_the_job_ends_a_process_that_left_its_group() {
    let lab = Lab::new(None);
    let out = lab.temp.path().join("job");
    let mut job = lab.start("sleeper", &out);
    let pid: u32 = read_when_there(&out.join("sleeper.pid")).parse().unwrap();
    assert!(processes::running(pid));
    job.cancel();
    let report = finish(&mut job).await;
    assert_eq!(report.hosts[0].state, HostState::Cancelled);
    let left = processes::wait_gone(&[pid], Duration::from_secs(10));
    assert!(left.is_empty(), "the escaped process {pid} still runs");
}
