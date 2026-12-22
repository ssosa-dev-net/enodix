//! A script's live sessions over the credential agent's channel (#161):
//! only a process of the running job, showing that job's token, is
//! answered; the token is worth nothing outside the job, without the job's
//! process, or once the job has ended.
//!
//! The asking program is this test binary run again as a helper
//! ([`CALLER`]), started by a stand-in interpreter inside the job (so it
//! is one of the job's processes, as `enodix-cli` started by a script is).

mod support;

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use enodix_core::credentials::{
    AgentAccess, AgentEndpoint, AgentError, AgentServer, AgentSessions, AgentToken, MemoryStore,
    Profiles, AGENT_TOKEN_VARIABLE, REFUSED,
};
use enodix_core::job::{
    self, HostState, Job, JobEvent, JobOptions, JobPlan, JobReport, JobStep, JobTarget,
    ScriptOptions,
};
use enodix_core::paste::{PasteRules, SessionNow};
use enodix_core::script_sessions::{
    ScriptAsk, ScriptQuestion, ScriptSessions, ScriptSessionsHost, MAX_SEND_BYTES,
};
use enodix_core::session::{
    SessionEvent, SessionId, SessionManager, SessionRecord, SessionRecords, SessionState,
    SessionTarget, TerminalSize,
};
use enodix_core::workspace::{HostId, Workspace};
use support::processes::{self, PIDS_VARIABLE, ROLE_VARIABLE};
use support::python::FakePython;
use support::{device_prompt, known_hosts, next_state, output_ending_with, TestSshServer};
use tempfile::TempDir;
use tokio::sync::mpsc;

const SCOPE: &str = "script-sessions-test";

/// The helper's role: makes the calls [`CALLS_VARIABLE`] lists.
const CALLER: &str = "session caller";
/// The data folder whose agent the helper asks.
const DATA_VARIABLE: &str = "ENODIX_TEST_DATA";
/// What to do, `;` apart: `list`, `ask <host>`, `send <text>`, `expect
/// <pattern>`, `wait <pattern>` (an expect of 300 ms), the last three on
/// the first session `ask` granted.
const CALLS_VARIABLE: &str = "ENODIX_TEST_CALLS";
/// Set: the caller drops its token, as a script can.
const NO_TOKEN_VARIABLE: &str = "ENODIX_TEST_NO_TOKEN";
/// A file the helper waits for before it calls.
const WAIT_VARIABLE: &str = "ENODIX_TEST_WAIT_FOR";

const WAIT: Duration = Duration::from_secs(60);
const SIZE: TerminalSize = TerminalSize { cols: 80, rows: 24 };

/// This test binary run again as a helper.
#[test]
fn helper() {
    processes::play();
    if processes::role().as_deref() == Some(CALLER) {
        call();
    }
}

/// The [`CALLER`]: writes its token to `token.txt`, waits if told to,
/// makes its calls and writes one line for each to `answers.txt`: `ok
/// <what>` or `refused <why>`.
fn call() -> ! {
    let out = PathBuf::from(std::env::var_os(PIDS_VARIABLE).unwrap());
    let own = std::env::var(AGENT_TOKEN_VARIABLE).unwrap_or_default();
    write_whole(&out.join("token.txt"), &own);
    if let Some(file) = std::env::var_os(WAIT_VARIABLE) {
        let until = Instant::now() + WAIT;
        while !Path::new(&file).exists() && Instant::now() < until {
            std::thread::sleep(Duration::from_millis(20));
        }
    }
    let token = match std::env::var_os(NO_TOKEN_VARIABLE) {
        Some(_) => None,
        None => AgentToken::from_environment(),
    };
    let data = PathBuf::from(std::env::var_os(DATA_VARIABLE).unwrap());
    let sessions = AgentSessions::connect_with(&AgentEndpoint::for_data_folder(&data), token)
        .unwrap()
        .expect("the agent listens");
    let mut granted: Option<u64> = None;
    let answers: Vec<String> = std::env::var(CALLS_VARIABLE)
        .unwrap()
        .split(';')
        .map(|item| {
            let (what, rest) = item.split_once(' ').unwrap_or((item, ""));
            let session = granted.unwrap_or(0);
            let answer: Result<String, AgentError> = match what {
                "list" => sessions
                    .list()
                    .map(|list| format!("{} sessions", list.len())),
                "ask" => sessions.ask(&[rest.to_string()]).map(|list| {
                    granted = list.first().map(|session| session.session);
                    format!("granted {}", list.len())
                }),
                "send" => sessions
                    .send(session, rest, true)
                    .map(|sent| format!("sent {}", sent.lines)),
                "wait" => sessions
                    .expect(session, rest, Some(Duration::from_millis(300)))
                    .map(|shown| shown.text),
                _ => sessions
                    .expect(session, rest, Some(Duration::from_secs(20)))
                    .map(|shown| shown.text.replace(['\r', '\n'], " ")),
            };
            match answer {
                Ok(what) => format!("ok {what}"),
                Err(AgentError::TimedOut(why)) => format!("timed out {why}"),
                Err(error) => format!("refused {error}"),
            }
        })
        .collect();
    write_whole(&out.join("answers.txt"), &answers.join("\n"));
    std::process::exit(0);
}

fn write_whole(path: &Path, text: &str) {
    let temporary = path.with_extension("tmp");
    fs::write(&temporary, text).unwrap();
    fs::rename(&temporary, path).unwrap();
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

/// A workspace holding `r1`, an agent offering scripts the sessions of a
/// session manager, and a session to `r1` open in it.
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
    /// `offering`: whether the agent offers sessions at all.
    fn new(offering: bool) -> Self {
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
        let manager = SessionManager::new(known_hosts());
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
        let endpoint = AgentEndpoint::for_data_folder(&data);
        let store = Arc::new(MemoryStore::new());
        let agent = if offering {
            AgentServer::start_with_sessions(endpoint, store, access.clone(), scripts.clone())
        } else {
            AgentServer::start(endpoint, store, access.clone())
        }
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

    /// A session to `r1`, of the lab's workspace, as the app records it.
    async fn open_r1(&self) -> (TestSshServer, SessionId, support_shown::Shown) {
        let server = TestSshServer::start_device("r1").await;
        let (id, mut events) = self.manager.open(SessionTarget::Ssh(server.target()), SIZE);
        assert_eq!(next_state(&mut events).await, SessionState::Connecting);
        assert_eq!(next_state(&mut events).await, SessionState::Connected);
        output_ending_with(&mut events, &device_prompt("r1")).await;
        self.records.record(
            id,
            SessionRecord {
                host: Some(HostId::new("Site/r1.yaml")),
                workspace: Some(self.workspace.root().to_path_buf()),
                ..SessionRecord::new("r1", "admin@r1")
            },
        );
        let shown = support_shown::Shown::default();
        let kept = shown.clone();
        tokio::spawn(async move {
            while let Some(event) = events.next().await {
                if let SessionEvent::Output(bytes) = event {
                    events.acknowledge(bytes.len());
                    kept.0.lock().unwrap().extend_from_slice(&bytes);
                }
            }
        });
        (server, id, shown)
    }

    fn plan(&self) -> JobPlan {
        let store = MemoryStore::new();
        let profiles = Profiles::new(&store, &self.workspace);
        job::plan(
            &self.workspace,
            &profiles,
            &JobTarget::Folder {
                path: "Site".into(),
            },
            &JobStep::Script {
                path: "scripts/drive.py".into(),
            },
        )
        .unwrap()
    }

    /// Starts a script job whose interpreter runs the [`CALLER`], writing
    /// to `out`, making `calls`, with `extra` variables.
    fn start(&self, out: &Path, calls: &str, extra: &[(&str, &Path)]) -> Job {
        fs::create_dir_all(out).unwrap();
        let python = FakePython::running(
            out,
            "caller",
            &processes::tree_line(),
            &processes::tree_line(),
        );
        let mut environment: Vec<(std::ffi::OsString, std::ffi::OsString)> = vec![
            (ROLE_VARIABLE.into(), CALLER.into()),
            (PIDS_VARIABLE.into(), out.into()),
            (DATA_VARIABLE.into(), self.data().into()),
            (CALLS_VARIABLE.into(), calls.into()),
        ];
        for (name, value) in extra {
            environment.push(((*name).into(), (*value).into()));
        }
        let options = JobOptions {
            script: Some(ScriptOptions {
                interpreter: python.path.clone(),
                cli: None,
                environment,
                agent: Some(self.access.clone()),
                tunnels: None,
            }),
            ..JobOptions::default()
        };
        job::start(&support::manager(), self.plan(), options).unwrap()
    }
}

mod support_shown {
    use std::sync::{Arc, Mutex};

    #[derive(Clone, Default)]
    pub struct Shown(pub Arc<Mutex<Vec<u8>>>);

    impl Shown {
        pub fn text(&self) -> String {
            String::from_utf8_lossy(&self.0.lock().unwrap()).into_owned()
        }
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

fn answers(out: &Path) -> Vec<String> {
    read_when_there(&out.join("answers.txt"))
        .lines()
        .map(str::to_string)
        .collect()
}

fn assert_done(report: &JobReport) {
    let [result] = report.hosts.as_slice() else {
        panic!("{report:?}");
    };
    assert_eq!(result.state, HostState::Done, "{}", result.output);
}

fn refused(answer: &str, why: &str) {
    assert!(answer.starts_with("refused "), "given: {answer}");
    assert!(answer.contains(why), "{answer}");
}

#[tokio::test]
async fn a_job_s_process_with_its_token_drives_the_session_the_user_grants() {
    let mut lab = Lab::new(true);
    let (_server, r1, shown) = lab.open_r1().await;
    let out = lab.temp.path().join("job");
    let mut job = lab.start(
        &out,
        "list;ask r1;send echo over-the-channel;expect over-the-channel;list;wait never-shows",
        &[],
    );
    let question = tokio::time::timeout(WAIT, lab.questions.recv())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(question.job, "scripts/drive.py");
    let ScriptAsk::Grant { sessions, .. } = &question.ask else {
        panic!("{question:?}");
    };
    assert_eq!(sessions.len(), 1);
    assert!(lab.scripts.answer_question(question.id, true, &[r1]));
    assert_done(&finish(&mut job).await);
    let got = answers(&out);
    assert_eq!(got[0], "ok 0 sessions");
    assert_eq!(got[1], "ok granted 1");
    assert_eq!(got[2], "ok sent 1");
    assert!(got[3].starts_with("ok "), "{}", got[3]);
    assert!(got[3].contains("over-the-channel"), "{}", got[3]);
    assert_eq!(got[4], "ok 1 sessions");
    assert!(got[5].starts_with("timed out "), "{}", got[5]);
    assert!(got[5].contains("never-shows"), "{}", got[5]);
    assert!(shown.text().contains("over-the-channel"));
    // The run ended with its job: its grant too.
    assert!(lab.scripts.grants().is_empty());
}

#[tokio::test]
async fn a_job_s_process_without_its_token_gets_nothing() {
    let mut lab = Lab::new(true);
    let (_server, _r1, _shown) = lab.open_r1().await;
    let out = lab.temp.path().join("job");
    let mut job = lab.start(&out, "list;ask r1", &[(NO_TOKEN_VARIABLE, &out)]);
    assert_done(&finish(&mut job).await);
    let got = answers(&out);
    refused(&got[0], "only with its run's token");
    refused(&got[1], "only with its run's token");
    assert!(lab.questions.try_recv().is_err(), "nobody was asked");
}

#[tokio::test]
async fn a_job_s_token_gives_nothing_outside_its_job_or_after_it() {
    let mut lab = Lab::new(true);
    let (_server, _r1, _shown) = lab.open_r1().await;
    let out = lab.temp.path().join("job");
    let go_on = lab.temp.path().join("go-on");
    let mut job = lab.start(&out, "list", &[(WAIT_VARIABLE, &go_on)]);
    let token = AgentToken::from_text(read_when_there(&out.join("token.txt")).trim());
    assert!(!token.as_str().is_empty());
    // This test's process is not the job's: told only that it is refused.
    let thief =
        AgentSessions::connect_with(&AgentEndpoint::for_data_folder(&lab.data()), Some(token))
            .unwrap()
            .unwrap();
    for error in [
        thief.list().unwrap_err(),
        thief.ask(&["r1".into()]).unwrap_err(),
        thief.send(1, "echo stolen", true).unwrap_err(),
        thief.read(1).unwrap_err(),
    ] {
        assert_eq!(error.to_string(), REFUSED);
    }
    // Nor without a token at all.
    let nobody = AgentSessions::connect_with(&AgentEndpoint::for_data_folder(&lab.data()), None)
        .unwrap()
        .unwrap();
    assert_eq!(nobody.list().unwrap_err().to_string(), REFUSED);
    fs::write(&go_on, "").unwrap();
    assert_done(&finish(&mut job).await);
    assert_eq!(answers(&out), ["ok 0 sessions"]);
    // Once the job has ended, the same token is nothing.
    assert_eq!(thief.list().unwrap_err().to_string(), REFUSED);
    assert!(lab.questions.try_recv().is_err(), "nobody was asked");
}

#[tokio::test]
async fn an_agent_that_offers_no_sessions_says_so() {
    let lab = Lab::new(false);
    let out = lab.temp.path().join("job");
    let mut job = lab.start(&out, "list", &[]);
    assert_done(&finish(&mut job).await);
    refused(&answers(&out)[0], "offers no live sessions");
}

#[tokio::test]
async fn a_send_as_long_as_the_limit_reaches_the_app_whatever_its_characters() {
    let lab = Lab::new(true);
    let connect = || {
        AgentSessions::connect_with(&AgentEndpoint::for_data_folder(&lab.data()), None)
            .unwrap()
            .expect("the agent listens")
    };
    // Quotes double once written as JSON, a control character takes six
    // bytes, a non-ASCII letter two of UTF-8: each still one request the
    // app reads (and refuses here, as this test is no job's process).
    for text in [
        "\"".repeat(MAX_SEND_BYTES),
        "\u{1}".repeat(MAX_SEND_BYTES),
        "\u{e9}".repeat(MAX_SEND_BYTES / 2),
    ] {
        match connect().send(1, &text, true) {
            Err(AgentError::Refused(why)) => assert_eq!(why, REFUSED),
            other => panic!("{other:?}"),
        }
    }
    // A byte more is refused before it goes, saying the limit.
    match connect().send(1, &"\u{e9}".repeat(MAX_SEND_BYTES / 2 + 1), true) {
        Err(AgentError::Refused(why)) => {
            assert!(why.contains(&format!("{MAX_SEND_BYTES} bytes")), "{why}")
        }
        other => panic!("{other:?}"),
    }
}
