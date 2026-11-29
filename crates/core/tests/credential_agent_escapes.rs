//! Programs outside every job that ask the credential agent (#95), and
//! what a yes covers (review round 4).
//!
//! - A script that has a process outside its job ask: on Linux through
//!   `setsid` (that process descends from the job, so it is refused with
//!   no question), on Windows through WMI (another ancestry: the user is
//!   asked, and nothing is given without a yes).
//! - A yes holds for the running program that started the headless binary
//!   (a script's interpreter, a shell), identified by its process id and
//!   start time, until it ends: not for a file. A second script asks
//!   again; so does the binary a job has WMI start after a yes given by
//!   hand.
//! - Cancelling a job (Linux) ends a process that left its process group.
//!
//! The processes are this test binary run again as helpers. The headless
//! binary is played by a copy of this test binary named `enodix-cli`.

mod support;

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use enodix_core::credentials::{
    AgentAccess, AgentEndpoint, AgentQuestion, AgentServer, AgentStore, CredentialProfile,
    CredentialStore, MemoryStore, ProfileAuth, Profiles, CLI_NAME,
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
/// Runs the headless binary's stand-in `RUNS_VARIABLE` times, one after
/// the other, then waits to be released: a script run by hand.
const CALLER: &str = "caller";
#[cfg(target_os = "linux")]
const SLEEPER: &str = "escaped sleeper";
const DATA_VARIABLE: &str = "ENODIX_TEST_DATA";
/// How the escaper starts the asker: `setsid` (Unix), `wmi` (Windows),
/// `sleeper` (Linux: a process that only waits).
const WAY_VARIABLE: &str = "ENODIX_TEST_ESCAPE";
/// The program the escaper or the caller starts as the asker (default:
/// this test binary).
const ASKER_PROGRAM_VARIABLE: &str = "ENODIX_TEST_ASKER_PROGRAM";
/// The file the asker writes its answer to (default `answers.txt`).
const ANSWERS_VARIABLE: &str = "ENODIX_TEST_ANSWERS";
const RUNS_VARIABLE: &str = "ENODIX_TEST_RUNS";
const WAIT: Duration = Duration::from_secs(60);
const HELPER_ARGS: [&str; 5] = ["--exact", "helper", "--nocapture", "--test-threads=1", "-q"];

#[test]
fn helper() {
    processes::play();
    match processes::role().as_deref() {
        Some(ASKER) => ask(),
        Some(ESCAPER) => escape(),
        Some(CALLER) => call(),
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

fn asker_program() -> PathBuf {
    std::env::var_os(ASKER_PROGRAM_VARIABLE)
        .map_or_else(|| std::env::current_exe().unwrap(), PathBuf::from)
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
    let file = std::env::var(ANSWERS_VARIABLE).unwrap_or_else(|_| "answers.txt".into());
    write_whole(&out_dir().join(file), &got);
    std::process::exit(0)
}

/// A script run by hand: runs the asker `RUNS_VARIABLE` times, each after
/// the last, then waits for `release` before it ends.
fn call() -> ! {
    let out = out_dir();
    let runs: usize = std::env::var(RUNS_VARIABLE).unwrap().parse().unwrap();
    for run in 0..runs {
        let status = Command::new(asker_program())
            .args(HELPER_ARGS)
            .env(ROLE_VARIABLE, ASKER)
            .env(ANSWERS_VARIABLE, format!("answers-{run}.txt"))
            .env_remove(enodix_core::credentials::AGENT_TOKEN_VARIABLE)
            .status()
            .unwrap();
        assert!(status.success());
    }
    let until = Instant::now() + WAIT;
    while !out.join("release").exists() && Instant::now() < until {
        std::thread::sleep(Duration::from_millis(20));
    }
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
    let exe = asker_program();
    #[cfg(target_os = "linux")]
    let role = if way == "sleeper" { SLEEPER } else { ASKER };
    #[cfg(not(target_os = "linux"))]
    let role = ASKER;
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
                .args(HELPER_ARGS)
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
            text.push_str(&format!(
                "\"{}\" {}\r\n",
                exe.display(),
                HELPER_ARGS.join(" ")
            ));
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

/// How the test's "user" answers the `n`th question (from 0): `None`, not
/// at all.
type Answers = fn(usize) -> Option<bool>;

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
        match answer {
            None => Self::answering(|_| None),
            Some(true) => Self::answering(|_| Some(true)),
            Some(false) => Self::answering(|_| Some(false)),
        }
    }

    fn answering(answers: Answers) -> Self {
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
            let index = {
                let mut kept = keeping.lock().unwrap();
                kept.push(question.clone());
                kept.len() - 1
            };
            if let (Some(allow), Some(access)) = (answers(index), answering.upgrade()) {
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

    fn data(&self) -> PathBuf {
        self.temp.path().join("data")
    }

    fn asked(&self) -> usize {
        self.questions.lock().unwrap().len()
    }

    /// A copy of this test binary named as the headless binary.
    fn cli(&self) -> PathBuf {
        let folder = self.temp.path().join("bin");
        fs::create_dir_all(&folder).unwrap();
        let cli = folder.join(format!("{CLI_NAME}{}", std::env::consts::EXE_SUFFIX));
        if !cli.exists() {
            fs::copy(std::env::current_exe().unwrap(), &cli).unwrap();
        }
        cli
    }

    /// A script run by hand (outside every job): runs `asker` `runs` times
    /// and waits in `out` until released.
    fn by_hand(&self, out: &Path, asker: &Path, runs: usize) -> std::process::Child {
        fs::create_dir_all(out).unwrap();
        Command::new(std::env::current_exe().unwrap())
            .args(HELPER_ARGS)
            .env(ROLE_VARIABLE, CALLER)
            .env(PIDS_VARIABLE, out)
            .env(DATA_VARIABLE, self.data())
            .env(ASKER_PROGRAM_VARIABLE, asker)
            .env(RUNS_VARIABLE, runs.to_string())
            .env_remove(enodix_core::credentials::AGENT_TOKEN_VARIABLE)
            .spawn()
            .unwrap()
    }

    fn start(&self, way: &str, out: &Path, asker: Option<&Path>) -> Job {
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
        let mut environment: Vec<(std::ffi::OsString, std::ffi::OsString)> = vec![
            (ROLE_VARIABLE.into(), ESCAPER.into()),
            (PIDS_VARIABLE.into(), out.into()),
            (DATA_VARIABLE.into(), self.data().into()),
            (WAY_VARIABLE.into(), way.into()),
        ];
        if let Some(asker) = asker {
            environment.push((ASKER_PROGRAM_VARIABLE.into(), asker.into()));
        }
        let options = JobOptions {
            script: Some(ScriptOptions {
                interpreter: python.path.clone(),
                cli: None,
                environment,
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

fn wait_for_exit(mut child: std::process::Child) {
    let until = Instant::now() + WAIT;
    while child.try_wait().unwrap().is_none() {
        assert!(Instant::now() < until, "the helper did not end");
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[cfg(unix)]
#[tokio::test]
async fn a_process_a_job_started_outside_its_job_is_refused_with_no_question() {
    let lab = Lab::new(Some(true));
    let out = lab.temp.path().join("job");
    let mut job = lab.start("setsid", &out, None);
    let report = finish(&mut job).await;
    assert_eq!(
        report.hosts[0].state,
        HostState::Done,
        "{}",
        report.hosts[0].output
    );
    let got = read_when_there(&out.join("answers.txt"));
    assert!(got.starts_with("refused"), "{got}");
    // Never put to the user: the job could have it ask in its place.
    assert_eq!(lab.asked(), 0);
    let request = &lab.access.recent()[0];
    assert!(request.outside, "{request:?}");
    assert!(request
        .refused
        .as_deref()
        .is_some_and(|why| why.contains("a job started outside its job")));
}

#[cfg(windows)]
#[tokio::test]
async fn a_process_wmi_starts_for_a_job_gets_nothing_without_the_users_yes() {
    let lab = Lab::new(None);
    let out = lab.temp.path().join("job");
    let mut job = lab.start("wmi", &out, None);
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
    let questions = lab.questions.lock().unwrap().clone();
    assert_eq!(questions.len(), 1, "{questions:?}");
    assert_eq!(questions[0].name, "lab");
    let request = &lab.access.recent()[0];
    assert!(request.outside, "{request:?}");
    assert_eq!(request.job, None);
    assert!(!request.found);
}

#[cfg(windows)]
#[tokio::test]
async fn a_process_wmi_starts_for_a_job_gets_the_open_workspaces_login_only_after_a_yes() {
    let lab = Lab::new(Some(true));
    let out = lab.temp.path().join("job");
    let mut job = lab.start("wmi", &out, None);
    finish(&mut job).await;
    assert_eq!(read_when_there(&out.join("answers.txt")), "given lab-user");
    assert_eq!(lab.asked(), 1);
}

/// R4-1: the yes holds for the running script that started the headless
/// binary, and only while it runs; a second script is asked again.
#[cfg(any(windows, target_os = "linux"))]
#[test]
fn a_yes_holds_for_the_script_that_runs_the_cli_until_it_ends() {
    let lab = Lab::new(Some(true));
    let cli = lab.cli();
    let first = lab.temp.path().join("first");
    let script = lab.by_hand(&first, &cli, 2);
    let script_pid = script.id();
    assert_eq!(
        read_when_there(&first.join("answers-0.txt")),
        "given lab-user"
    );
    assert_eq!(
        read_when_there(&first.join("answers-1.txt")),
        "given lab-user"
    );
    // One question for both runs of the binary: the script is the caller.
    let questions = lab.questions.lock().unwrap().clone();
    assert_eq!(questions.len(), 1, "{questions:?}");
    assert_eq!(questions[0].caller_process, Some(script_pid));
    let program = questions[0].program.to_lowercase();
    assert!(program.contains(CLI_NAME), "{program}");
    let decisions = lab.access.decisions();
    assert_eq!(decisions.len(), 1);
    assert_eq!(decisions[0].process, script_pid);
    assert!(decisions[0].allowed);

    // Another script, the same binary: asked again.
    let second = lab.temp.path().join("second");
    let other = lab.by_hand(&second, &cli, 1);
    assert_eq!(
        read_when_there(&second.join("answers-0.txt")),
        "given lab-user"
    );
    assert_eq!(lab.asked(), 2);

    // The first script ends: its yes is gone (a later process given its id
    // is another program: its start time differs).
    fs::write(first.join("release"), "").unwrap();
    wait_for_exit(script);
    assert!(lab
        .access
        .decisions()
        .iter()
        .all(|decision| decision.process != script_pid));
    fs::write(second.join("release"), "").unwrap();
    wait_for_exit(other);
}

/// R4-1, the reviewer's case: after a yes given by hand, the very same
/// binary started for a job's script by WMI (Windows) or `setsid` (Linux)
/// gets nothing, the file replaced or not.
#[cfg(any(windows, target_os = "linux"))]
#[tokio::test]
async fn a_yes_given_by_hand_does_not_cover_the_cli_a_job_starts_outside_its_job() {
    // Yes to the first question only.
    let lab = Lab::answering(|index| (index == 0).then_some(true));
    let cli = lab.cli();
    let by_hand = lab.temp.path().join("by-hand");
    let script = lab.by_hand(&by_hand, &cli, 1);
    assert_eq!(
        read_when_there(&by_hand.join("answers-0.txt")),
        "given lab-user"
    );
    // The file replaced meanwhile (as anyone of the user can).
    fs::copy(std::env::current_exe().unwrap(), &cli).unwrap();

    let out = lab.temp.path().join("job");
    let way = if cfg!(windows) { "wmi" } else { "setsid" };
    let mut job = lab.start(way, &out, Some(&cli));
    finish(&mut job).await;
    let got = read_when_there(&out.join("answers.txt"));
    assert!(got.starts_with("refused"), "{got}");
    // Windows: asked again (and no answer). Linux: not even asked.
    let expected = if cfg!(windows) { 2 } else { 1 };
    assert_eq!(lab.asked(), expected);

    fs::write(by_hand.join("release"), "").unwrap();
    wait_for_exit(script);
}

/// The user can take an answer back before the app ends.
#[cfg(any(windows, target_os = "linux"))]
#[test]
fn an_answer_taken_back_asks_again() {
    // No to the first question, yes to the next.
    let lab = Lab::answering(|index| Some(index > 0));
    let cli = lab.cli();
    let out = lab.temp.path().join("script");
    let script = lab.by_hand(&out, &cli, 1);
    let got = read_when_there(&out.join("answers-0.txt"));
    assert!(got.starts_with("refused"), "{got}");
    let decision = lab.access.decisions()[0].clone();
    assert!(!decision.allowed);
    assert!(lab.access.forget_decision(decision.id));
    assert!(lab.access.decisions().is_empty());
    fs::write(out.join("release"), "").unwrap();
    wait_for_exit(script);
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn cancelling_the_job_ends_a_process_that_left_its_group() {
    let lab = Lab::new(None);
    let out = lab.temp.path().join("job");
    let mut job = lab.start("sleeper", &out, None);
    let pid: u32 = read_when_there(&out.join("sleeper.pid")).parse().unwrap();
    assert!(processes::running(pid));
    job.cancel();
    let report = finish(&mut job).await;
    assert_eq!(report.hosts[0].state, HostState::Cancelled);
    let left = processes::wait_gone(&[pid], Duration::from_secs(10));
    assert!(left.is_empty(), "the escaped process {pid} still runs");
}
