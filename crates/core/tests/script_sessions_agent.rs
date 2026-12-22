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
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use enodix_core::credentials::{
    AgentAccess, AgentEndpoint, AgentError, AgentRequest, AgentRequestKind, AgentServer,
    AgentSessionUse, AgentSessions, AgentStore, AgentToken, CredentialStore, MemoryStore, Profiles,
    SecretValue, AGENT_TOKEN_VARIABLE, RECENT_REQUESTS, REFUSED,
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
const JOB: &str = "scripts/drive.py";

/// The helper's role: makes the calls [`CALLS_VARIABLE`] lists.
const CALLER: &str = "session caller";
/// The data folder whose agent the helper asks.
const DATA_VARIABLE: &str = "ENODIX_TEST_DATA";
/// What to do, `;` apart: `list`, `ask <host>` (`ask` alone: any), `send
/// <text>`, `read`, `expect <pattern>`, `wait <pattern>` (an expect of
/// 300 ms), the last four on the first session `ask` granted, or on the one
/// `on <id>` names; `pause <file>` waits for the file, `fresh <n>` makes the
/// calls listed after it in `n` new processes instead, one after the other;
/// `beside <calls>`, first, makes those (`,` between them) in a second
/// process meanwhile, its answers in the folder `beside`.
const CALLS_VARIABLE: &str = "ENODIX_TEST_CALLS";
/// Set: the caller drops its token, as a script can.
const NO_TOKEN_VARIABLE: &str = "ENODIX_TEST_NO_TOKEN";
/// A file whose token the caller shows instead of its own.
const TOKEN_FILE_VARIABLE: &str = "ENODIX_TEST_TOKEN_FILE";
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
    let calls = std::env::var(CALLS_VARIABLE).unwrap();
    if let Some((times, calls)) = calls
        .strip_prefix("fresh ")
        .and_then(|rest| rest.split_once(';'))
    {
        for _ in 0..times.parse::<usize>().unwrap() {
            let done = std::process::Command::new(std::env::current_exe().unwrap())
                .args(std::env::args_os().skip(1))
                .env(CALLS_VARIABLE, calls)
                .status()
                .unwrap();
            assert!(done.success());
        }
        std::process::exit(0);
    }
    let (beside, calls) = match calls
        .strip_prefix("beside ")
        .and_then(|rest| rest.split_once(';'))
    {
        Some((others, calls)) => {
            let folder = out.join("beside");
            fs::create_dir_all(&folder).unwrap();
            let started = std::process::Command::new(std::env::current_exe().unwrap())
                .args(std::env::args_os().skip(1))
                .env(CALLS_VARIABLE, others.replace(',', ";"))
                .env(PIDS_VARIABLE, folder)
                .spawn()
                .unwrap();
            (Some(started), calls.to_string())
        }
        None => (None, calls),
    };
    let token = match (
        std::env::var_os(NO_TOKEN_VARIABLE),
        std::env::var_os(TOKEN_FILE_VARIABLE),
    ) {
        (Some(_), _) => None,
        (None, Some(file)) => Some(AgentToken::from_text(
            read_when_there(Path::new(&file)).trim(),
        )),
        (None, None) => AgentToken::from_environment(),
    };
    let data = PathBuf::from(std::env::var_os(DATA_VARIABLE).unwrap());
    let sessions = AgentSessions::connect_with(&AgentEndpoint::for_data_folder(&data), token)
        .unwrap()
        .expect("the agent listens");
    let mut granted: Option<u64> = None;
    let answers: Vec<String> = calls
        .split(';')
        .map(|item| {
            let (what, rest) = item.split_once(' ').unwrap_or((item, ""));
            let session = granted.unwrap_or(0);
            let answer: Result<String, AgentError> = match what {
                "list" => sessions
                    .list()
                    .map(|list| format!("{} sessions", list.len())),
                "ask" => {
                    let hosts: Vec<String> = rest.split_whitespace().map(str::to_string).collect();
                    sessions.ask(&hosts).map(|list| {
                        granted = list.first().map(|session| session.session);
                        format!("granted {}", list.len())
                    })
                }
                "on" => {
                    granted = Some(rest.parse().unwrap());
                    Ok("on it".into())
                }
                "pause" => {
                    read_when_there(Path::new(rest));
                    Ok("went on".into())
                }
                "read" => sessions.read(session).map(|_| "read".to_string()),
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
    if let Some(mut beside) = beside {
        assert!(beside.wait().unwrap().success());
    }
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
    busy: Busy,
}

/// A session the app is slow to look at, as when something else holds the
/// workspace, until it is let go.
#[derive(Clone, Default)]
struct Busy(Arc<(Mutex<Option<SessionId>>, Condvar)>);

impl Busy {
    fn with(&self, session: Option<SessionId>) {
        *self.0 .0.lock().unwrap() = session;
        self.0 .1.notify_all();
    }

    fn wait(&self, session: SessionId) {
        let busy = self.0 .0.lock().unwrap();
        let waited = self
            .0
             .1
            .wait_timeout_while(busy, WAIT, |busy| *busy == Some(session));
        drop(waited.unwrap());
    }
}

impl ScriptSessionsHost for Host {
    fn now(&self, session: SessionId) -> SessionNow {
        self.busy.wait(session);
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
    busy: Busy,
    scripts: ScriptSessions,
    questions: mpsc::UnboundedReceiver<ScriptQuestion>,
    store: Arc<MemoryStore>,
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
        let busy = Busy::default();
        let scripts = ScriptSessions::new(
            manager.clone(),
            Arc::new(Host {
                manager: manager.clone(),
                records: records.clone(),
                busy: busy.clone(),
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
            let store = store.clone();
            AgentServer::start_with_sessions(endpoint, store, access.clone(), scripts.clone())
        } else {
            AgentServer::start(endpoint, store.clone(), access.clone())
        }
        .unwrap();
        Self {
            temp,
            workspace,
            access,
            manager,
            records,
            busy,
            scripts,
            questions,
            store,
            _agent: agent,
        }
    }

    fn data(&self) -> PathBuf {
        self.temp.path().join("data")
    }

    /// The user answers the next grant question with a yes to all it
    /// offers, or a no.
    async fn answer(&mut self, allow: bool) {
        let question = tokio::time::timeout(WAIT, self.questions.recv())
            .await
            .unwrap()
            .unwrap();
        let ScriptAsk::Grant { sessions, .. } = &question.ask else {
            panic!("{question:?}");
        };
        let offered: Vec<SessionId> = sessions.iter().map(|s| SessionId(s.session)).collect();
        assert!(self.scripts.answer_question(question.id, allow, &offered));
    }

    /// What the list of what programs asked (#484) is told from now on.
    fn heard(&self) -> std::sync::mpsc::Receiver<AgentRequest> {
        let (tell, told) = std::sync::mpsc::channel();
        self.access.on_request(move |request| {
            let _ = tell.send(request.clone());
        });
        told
    }

    /// A program outside every job, showing `token`.
    fn outsider(&self, token: Option<AgentToken>) -> AgentSessions {
        AgentSessions::connect_with(&AgentEndpoint::for_data_folder(&self.data()), token)
            .unwrap()
            .expect("the agent listens")
    }

    /// Records the session `id`, open or not, as one to `host`.
    fn recorded(&self, id: u64, host: &str) {
        self.records.record(
            SessionId(id),
            SessionRecord {
                host: Some(HostId::new(host)),
                workspace: Some(self.workspace.root().to_path_buf()),
                ..SessionRecord::new("tab", "admin@tab")
            },
        );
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
    // Both refusals are listed (#484), as the job's own.
    let listed = lab.access.recent();
    let names: Vec<&str> = listed.iter().map(|request| request.name.as_str()).collect();
    assert_eq!(names, ["Site/r1.yaml", ""]);
    for request in &listed {
        assert_eq!(request.kind, AgentRequestKind::Session);
        assert_eq!(request.job.as_deref(), Some(JOB));
        assert!(!request.outside && !request.found);
        let why = request.refused.as_deref().unwrap();
        assert!(why.contains("only with its run's token"), "{why}");
    }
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
    assert_eq!(
        reasons(&lab.access.recent()),
        [("", "this app offers no live sessions to scripts")]
    );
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

// --- What is listed under "Asked by programs" (#484) ---

/// What was refused, newest first: the session and why.
fn reasons(requests: &[AgentRequest]) -> Vec<(&str, &str)> {
    requests
        .iter()
        .filter_map(|request| Some((request.name.as_str(), request.refused.as_deref()?)))
        .collect()
}

#[tokio::test]
async fn a_session_a_script_uses_is_listed_once_with_what_it_did_there() {
    let mut lab = Lab::new(true);
    let (_server, _r1, _shown) = lab.open_r1().await;
    let told = lab.heard();
    let out = lab.temp.path().join("job");
    // Waiting in vain reads too; an empty list is no use of anything.
    let calls = "list;ask r1;wait not-there;send echo first-line;expect first-line;send echo again;read;read;list;ask r1";
    let mut job = lab.start(&out, calls, &[]);
    lab.answer(true).await;
    assert_done(&finish(&mut job).await);
    let got = answers(&out);
    assert!(
        got.iter().all(|answer| !answer.starts_with("refused")),
        "{got:?}"
    );

    let listed = lab.access.recent();
    let [entry] = listed.as_slice() else {
        panic!("{listed:?}");
    };
    assert_eq!(entry.kind, AgentRequestKind::Session);
    assert_eq!(entry.name, "Site/r1.yaml");
    assert_eq!(entry.scope, SCOPE);
    assert_eq!(entry.job.as_deref(), Some(JOB));
    assert!(entry.program.is_some());
    assert!(entry.found && !entry.outside);
    assert_eq!((entry.refused.as_deref(), entry.count), (None, 1));
    assert_eq!(entry.uses, [AgentSessionUse::Read, AgentSessionUse::Typed]);
    // Told as it was let in, first read and first typed, no more.
    let told: Vec<Vec<AgentSessionUse>> = told.try_iter().map(|request| request.uses).collect();
    assert_eq!(
        told,
        [
            vec![],
            vec![AgentSessionUse::Read],
            vec![AgentSessionUse::Read, AgentSessionUse::Typed]
        ]
    );
}

/// Sessions are let in one after the other, and the script may have several
/// processes: one uses the first session while another still asks.
#[tokio::test]
async fn a_session_used_while_the_script_is_let_into_others_is_listed_with_its_uses() {
    let mut lab = Lab::new(true);
    let (_server, r1, _shown) = lab.open_r1().await;
    let (_second, r2, _shown) = lab.open_r1().await;
    lab.recorded(r2.0, "Site/r2.yaml");
    let told = lab.heard();
    let out = lab.temp.path().join("job");
    let go_on = lab.temp.path().join("go-on");
    let calls = format!(
        "beside pause {},on {},read,send echo unseen;ask",
        go_on.display(),
        r1.0
    );
    let mut job = lab.start(&out, &calls, &[]);
    let question = tokio::time::timeout(WAIT, lab.questions.recv())
        .await
        .unwrap()
        .unwrap();
    lab.busy.with(Some(r2));
    assert!(lab.scripts.answer_question(question.id, true, &[r1, r2]));
    let until = Instant::now() + WAIT;
    while lab.scripts.grants().is_empty() {
        assert!(Instant::now() < until, "nothing was granted");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    fs::write(&go_on, "").unwrap();
    let beside = out.join("beside");
    let used = tokio::task::spawn_blocking(move || answers(&beside))
        .await
        .unwrap();
    assert_eq!(used[2..], ["ok read", "ok sent 1"]);

    // The asking process has no answer yet: the list has the session.
    assert!(!out.join("answers.txt").exists());
    let both = [AgentSessionUse::Read, AgentSessionUse::Typed];
    let listed = lab.access.recent();
    let [entry] = listed.as_slice() else {
        panic!("{listed:?}");
    };
    assert_eq!(entry.name, "Site/r1.yaml");
    assert_eq!(entry.uses, both);

    lab.busy.with(None);
    assert_done(&finish(&mut job).await);
    assert_eq!(answers(&out), ["ok granted 2"]);
    let listed: Vec<(String, Vec<AgentSessionUse>)> = lab
        .access
        .recent()
        .into_iter()
        .map(|request| (request.name, request.uses))
        .collect();
    assert_eq!(
        listed,
        [
            ("Site/r2.yaml".to_string(), vec![]),
            ("Site/r1.yaml".to_string(), both.to_vec()),
        ]
    );
    assert_eq!(told.try_iter().count(), 4);
}

/// Any program can ask with as many names as a request holds: the agent has
/// one thread, and answers nobody else while it looks them up.
#[tokio::test]
async fn a_request_naming_very_many_hosts_does_not_hold_the_agent_up() {
    let lab = Lab::new(true);
    for index in 0..200 {
        lab.recorded(index, &format!("Site/h{index}.yaml"));
    }
    let mut names = vec!["x".to_string(); 60_000];
    names.push(" site/H7 ".into());
    let started = Instant::now();
    let asked = lab.outsider(None).ask(&names);
    let took = started.elapsed();
    assert_eq!(asked.unwrap_err().to_string(), REFUSED);
    assert_eq!(lab.access.recent()[0].name, "Site/h7.yaml");
    assert!(took < Duration::from_secs(10), "it took {took:?}");
}

#[tokio::test]
async fn a_script_waiting_for_output_is_listed_as_reading_while_it_waits() {
    let mut lab = Lab::new(true);
    let (_server, _r1, _shown) = lab.open_r1().await;
    let out = lab.temp.path().join("job");
    let mut job = lab.start(&out, "ask r1;expect never-shows", &[]);
    lab.answer(true).await;
    let until = Instant::now() + Duration::from_secs(10);
    while lab.access.recent().first().map(|entry| entry.uses.clone())
        != Some(vec![AgentSessionUse::Read])
    {
        assert!(Instant::now() < until, "{:?}", lab.access.recent());
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    // Cancelled as it waits: its own end is no refusal.
    job.canceller().cancel();
    finish(&mut job).await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(reasons(&lab.access.recent()), []);
    assert_eq!(lab.access.recent().len(), 1);
}

#[tokio::test]
async fn what_a_script_is_refused_is_listed_with_why_and_never_what_it_sent() {
    let mut lab = Lab::new(true);
    let (_server, r1, _shown) = lab.open_r1().await;
    let out = lab.temp.path().join("job");
    let go_on = lab.temp.path().join("go-on");
    let calls = format!(
        "ask hunter2;on {r1};read;ask r1;send hunter2\u{1b};send hunter2;expect /hunter2(/;wait hunter2;read;pause {};send hunter2",
        go_on.display(),
        r1 = r1.0,
    );
    let mut job = lab.start(&out, &calls, &[]);
    lab.answer(true).await;
    let until = Instant::now() + WAIT;
    while !lab
        .access
        .recent()
        .iter()
        .any(|request| request.uses.contains(&AgentSessionUse::Read))
    {
        assert!(Instant::now() < until, "{:?}", lab.access.recent());
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let run = lab.scripts.grants()[0].run;
    assert!(lab.scripts.revoke(run, Some(r1)));
    fs::write(&go_on, "").unwrap();
    assert_done(&finish(&mut job).await);

    let listed = lab.access.recent();
    let r1 = "Site/r1.yaml";
    let expected = [
        (
            r1,
            "it may no longer drive the session: the user took it back",
        ),
        (r1, "the pattern to wait for was not valid"),
        (r1, "the text held a control character"),
        (r1, "you did not let it into that session"),
        ("", "no session it asked for is open in the app"),
    ];
    assert_eq!(reasons(&listed), expected);
    for request in &listed {
        assert!(!request.outside);
        assert_eq!(request.job.as_deref(), Some(JOB));
    }
    let written = format!("{listed:?}{}", serde_json::to_string(&listed).unwrap());
    assert!(!written.contains("hunter2"), "{written}");
}

#[tokio::test]
async fn a_no_to_a_script_is_listed_once_however_many_processes_ask_again() {
    let mut lab = Lab::new(true);
    let (_server, _r1, _shown) = lab.open_r1().await;
    let told = lab.heard();
    let out = lab.temp.path().join("job");
    // As `enodix-cli session ask` in a loop: a new process each time.
    let mut job = lab.start(&out, "fresh 6;ask r1", &[]);
    lab.answer(false).await;
    assert_done(&finish(&mut job).await);
    let listed = lab.access.recent();
    assert_eq!(
        reasons(&listed),
        [
            (
                "Site/r1.yaml",
                "you said no to this run once, so it asks no more"
            ),
            ("Site/r1.yaml", "you said no"),
        ]
    );
    assert_eq!((listed[0].count, listed[1].count), (5, 1));
    assert_eq!(told.try_iter().count(), 2);
}

#[tokio::test]
async fn a_stolen_token_tried_on_sessions_is_listed_and_told_at_once() {
    let mut lab = Lab::new(true);
    let (_server, r1, _shown) = lab.open_r1().await;
    let out = lab.temp.path().join("job");
    let go_on = lab.temp.path().join("go-on");
    let mut job = lab.start(&out, "list", &[(WAIT_VARIABLE, &go_on)]);
    let token = AgentToken::from_text(read_when_there(&out.join("token.txt")).trim());
    let told = lab.heard();
    let thief = lab.outsider(Some(token.clone()));
    for _ in 0..3 {
        assert_eq!(thief.read(r1.0).unwrap_err().to_string(), REFUSED);
        thief.send(r1.0, "hunter2", true).unwrap_err();
    }
    let shown = told.try_recv().unwrap();
    assert!(told.try_recv().is_err(), "the same is told once");
    assert_eq!(shown.kind, AgentRequestKind::Session);
    assert_eq!(shown.name, "Site/r1.yaml");
    assert_eq!(shown.scope, SCOPE);
    assert_eq!(shown.job.as_deref(), Some(JOB));
    assert!(shown.outside && !shown.found);
    assert_eq!(shown.process, Some(std::process::id()));
    assert_eq!(
        shown.refused.as_deref(),
        Some("the asking program is not one of the job's processes")
    );
    assert_eq!(lab.access.recent()[0].count, 6);

    // With no token at all, it is some program outside every job.
    lab.outsider(None).ask(&["r1".into()]).unwrap_err();
    let nobody = told.try_recv().unwrap();
    assert_eq!((nobody.job, nobody.outside), (None, true));
    assert_eq!(nobody.refused.as_deref(), Some("it showed no job's token"));

    // A process of another job is outside the job whose token it shows.
    let other = lab.temp.path().join("other");
    let mut another = lab.start(
        &other,
        "list",
        &[(TOKEN_FILE_VARIABLE, &out.join("token.txt"))],
    );
    assert_done(&finish(&mut another).await);
    refused(&answers(&other)[0], "not this script run's");
    let crossed = told.try_recv().unwrap();
    assert_eq!(crossed.job.as_deref(), Some(JOB));
    assert_eq!((crossed.name.as_str(), crossed.outside), ("", true));

    fs::write(&go_on, "").unwrap();
    assert_done(&finish(&mut job).await);
    thief.list().unwrap_err();
    let late = told.try_recv().unwrap();
    assert_eq!((late.job, late.outside), (None, true));
    assert_eq!(
        late.refused.as_deref(),
        Some("the job's token is not known (has the job ended?)")
    );
    assert!(lab.questions.try_recv().is_err(), "nobody was asked");
}

/// A script that drives more sessions than the list keeps, and is refused
/// about more than it keeps, pushes out nothing else.
#[tokio::test]
async fn a_noisy_script_pushes_out_neither_a_login_nor_a_stolen_token() {
    let mut lab = Lab::new(true);
    // A secret given to a program the user said yes to, and a stolen token.
    lab.store
        .put_secret(SCOPE, "netbox", &SecretValue::new("a-token"))
        .unwrap();
    lab.access.set_open_scopes([SCOPE.to_string()]);
    let answering = Arc::downgrade(&lab.access);
    lab.access.on_question(move |question| {
        let access = answering.upgrade().unwrap();
        access.answer_question(question.id, true)
    });
    let endpoint = AgentEndpoint::for_data_folder(&lab.data());
    let asker = AgentStore::connect_with(&endpoint, None).unwrap().unwrap();
    assert!(asker.get_secret(SCOPE, "netbox").unwrap().is_some());
    let thief = lab.outsider(Some(AgentToken::from_text("0".repeat(64))));
    thief.list().unwrap_err();

    // More open sessions than the list keeps, all let in.
    let server = TestSshServer::start_device("r1").await;
    let many = RECENT_REQUESTS + 5;
    let mut open = Vec::new();
    for index in 0..many {
        let (id, mut events) = lab.manager.open(SessionTarget::Ssh(server.target()), SIZE);
        assert_eq!(next_state(&mut events).await, SessionState::Connecting);
        assert_eq!(next_state(&mut events).await, SessionState::Connected);
        output_ending_with(&mut events, &device_prompt("r1")).await;
        lab.recorded(id.0, &format!("Site/h{index}.yaml"));
        open.push((id, events));
    }
    let mut calls = String::from("ask");
    // Each let in, all read over and over; the first one's entry has left
    // the list by then and comes back once.
    for _ in 0..2 {
        for (id, _) in &open {
            calls.push_str(&format!(";on {};read", id.0));
        }
    }
    // Then refused about as many it was not let into.
    for index in 0..many as u64 {
        lab.recorded(10_000 + index, &format!("Site/gone{index}.yaml"));
        calls.push_str(&format!(";on {};read", 10_000 + index));
    }
    let told = lab.heard();
    let out = lab.temp.path().join("job");
    let mut job = lab.start(&out, &calls, &[]);
    lab.answer(true).await;
    assert_done(&finish(&mut job).await);

    let listed = lab.access.recent();
    let count = |keep: &dyn Fn(&AgentRequest) -> bool| listed.iter().filter(|r| keep(r)).count();
    let session = AgentRequestKind::Session;
    assert_eq!(count(&|r| r.found && r.kind == session), RECENT_REQUESTS);
    assert_eq!(
        count(&|r| !r.found && r.kind == session && !r.outside),
        RECENT_REQUESTS
    );
    assert_eq!(count(&|r| r.name == "netbox" && r.found), 1);
    assert_eq!(count(&|r| r.outside && !r.found), 1);
    // Let in, first read, refused: once each, however often it read.
    assert_eq!(told.try_iter().count(), 3 * many);
}
