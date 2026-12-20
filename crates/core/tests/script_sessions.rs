//! Live sessions a script drives (#161): granted by the user for each run,
//! sent to through the paste's gates, never to the multi-send group,
//! taken back by the user's typing, read beside the window without
//! holding the session's output back.
//!
//! The script's run is a job's grant ([`AgentAccess::grant`]); the agent's
//! channel, which recognises a job's processes by their token, is tested
//! in `script_sessions_agent.rs`.

mod support;

use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use enodix_core::credentials::{AgentAccess, JobGrant};
use enodix_core::layout::InputOrigin;
use enodix_core::paste::{PasteRules, PasteSafety, SessionNow};
use enodix_core::script_sessions::{
    ScriptAsk, ScriptError, ScriptQuestion, ScriptRun, ScriptSessions, ScriptSessionsHost,
    MAX_SEND_CHARS, READ_LIMIT,
};
use enodix_core::session::{
    SessionEvent, SessionEvents, SessionId, SessionManager, SessionRecord, SessionRecords,
    SessionState, SessionTarget, TerminalSize,
};
use enodix_core::workspace::{Environment, HostId};
use support::{device_prompt, known_hosts, next_state, output_ending_with, TestSshServer, WAIT};
use tempfile::TempDir;
use tokio::sync::mpsc;

const SIZE: TerminalSize = TerminalSize { cols: 80, rows: 24 };
const JOB: &str = "scripts/drive.py";

/// Everything the session showed, as its window keeps acknowledging it.
#[derive(Clone, Default)]
struct Shown(Arc<Mutex<Vec<u8>>>);

impl Shown {
    fn text(&self) -> String {
        String::from_utf8_lossy(&self.0.lock().unwrap()).into_owned()
    }

    async fn shows(&self, text: &str) {
        let until = Instant::now() + WAIT;
        while !self.text().contains(text) {
            assert!(
                Instant::now() < until,
                "{text:?} never showed in {:?}",
                self.text()
            );
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }
}

/// Takes the session's events as a window would: output acknowledged and
/// kept, until the session closes.
fn consume(mut events: SessionEvents) -> Shown {
    let shown = Shown::default();
    let kept = shown.clone();
    tokio::spawn(async move {
        while let Some(event) = events.next().await {
            if let SessionEvent::Output(bytes) = event {
                events.acknowledge(bytes.len());
                kept.0.lock().unwrap().extend_from_slice(&bytes);
            }
        }
    });
    shown
}

/// What the app says of its sessions: their records, no workspace open
/// (each keeps the safety it opened with), the paste preferences.
struct Host {
    manager: SessionManager,
    records: Arc<SessionRecords>,
    rules: Mutex<PasteRules>,
}

impl ScriptSessionsHost for Host {
    fn now(&self, session: SessionId) -> SessionNow {
        SessionNow::of(&self.manager, &self.records, session, None)
    }

    fn rules(&self) -> PasteRules {
        *self.rules.lock().unwrap()
    }

    fn sessions(&self) -> Vec<(SessionId, SessionRecord)> {
        self.records.all()
    }
}

struct Lab {
    _temp: TempDir,
    root: PathBuf,
    manager: SessionManager,
    records: Arc<SessionRecords>,
    host: Arc<Host>,
    scripts: ScriptSessions,
    access: Arc<AgentAccess>,
    questions: mpsc::UnboundedReceiver<ScriptQuestion>,
    servers: Vec<TestSshServer>,
}

impl Lab {
    fn new() -> Self {
        let temp = TempDir::new().unwrap();
        let root = temp.path().join("ws");
        let manager = SessionManager::new(known_hosts());
        let records = Arc::new(SessionRecords::new());
        let host = Arc::new(Host {
            manager: manager.clone(),
            records: records.clone(),
            rules: Mutex::new(PasteRules::default()),
        });
        let scripts = ScriptSessions::new(manager.clone(), host.clone());
        let access = AgentAccess::new();
        scripts.follow(&access);
        let (asked, questions) = mpsc::unbounded_channel();
        scripts.on_question(move |question| asked.send(question.clone()).is_ok());
        Self {
            _temp: temp,
            root,
            manager,
            records,
            host,
            scripts,
            access,
            questions,
            servers: Vec::new(),
        }
    }

    /// A run of the script [`JOB`] in the lab's workspace.
    fn run(&self) -> (JobGrant, ScriptRun) {
        let grant = self.access.grant(JOB, "lab-scope", []);
        grant.in_workspace(&self.root);
        let run = grant.script_run();
        (grant, run)
    }

    /// A session to a device called `name` in the lab's workspace (or
    /// `root`), at its prompt, in `environment`.
    async fn open_in(
        &mut self,
        name: &str,
        environment: Option<Environment>,
        root: Option<PathBuf>,
    ) -> (SessionId, Shown) {
        let server = TestSshServer::start_device(name).await;
        let (id, mut events) = self.manager.open(SessionTarget::Ssh(server.target()), SIZE);
        assert_eq!(next_state(&mut events).await, SessionState::Connecting);
        assert_eq!(next_state(&mut events).await, SessionState::Connected);
        output_ending_with(&mut events, &device_prompt(name)).await;
        self.servers.push(server);
        let record = SessionRecord {
            host: Some(HostId::new(format!("{name}.yaml"))),
            workspace: Some(root.unwrap_or_else(|| self.root.clone())),
            safety: PasteSafety {
                environment,
                ..PasteSafety::default()
            },
            ..SessionRecord::new(name, format!("admin@{name}"))
        };
        self.records.record(id, record);
        (id, consume(events))
    }

    async fn open(&mut self, name: &str, environment: Option<Environment>) -> (SessionId, Shown) {
        self.open_in(name, environment, None).await
    }

    async fn question(&mut self) -> ScriptQuestion {
        tokio::time::timeout(WAIT, self.questions.recv())
            .await
            .expect("a question comes")
            .expect("the questioner is there")
    }

    /// `run` asks for `hosts`, and the user grants what is offered.
    async fn granted(&mut self, run: &ScriptRun, hosts: &[&str]) -> Vec<u64> {
        let hosts: Vec<String> = hosts.iter().map(|host| (*host).to_string()).collect();
        let scripts = self.scripts.clone();
        let asking = run.clone();
        let task = tokio::spawn(async move { scripts.ask(&asking, &hosts).await });
        let question = self.question().await;
        let ScriptAsk::Grant { sessions, .. } = &question.ask else {
            panic!("{question:?}");
        };
        let offered: Vec<SessionId> = sessions.iter().map(|s| SessionId(s.session)).collect();
        assert!(self.scripts.answer_question(question.id, true, &offered));
        let granted = task.await.unwrap().unwrap();
        granted.iter().map(|session| session.session).collect()
    }
}

fn refusal<T: std::fmt::Debug>(result: Result<T, ScriptError>) -> String {
    result.unwrap_err().to_string()
}

#[tokio::test]
async fn nothing_is_reachable_without_a_grant() {
    let mut lab = Lab::new();
    let (id, shown) = lab.open("r1", None).await;
    let (_grant, run) = lab.run();
    assert!(lab.scripts.list(&run).is_empty());
    let refused = refusal(lab.scripts.send(&run, id, "echo never", true).await);
    assert!(refused.contains("not granted"), "{refused}");
    assert!(lab.scripts.read(&run, id).await.is_err());
    assert!(lab
        .scripts
        .expect(&run, id, "r1#", Some(Duration::from_millis(100)))
        .await
        .is_err());
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(!shown.text().contains("never"));
    assert!(lab.questions.try_recv().is_err(), "nobody was asked");
}

#[tokio::test]
async fn a_grant_covers_only_the_sessions_the_user_chose_for_that_run() {
    let mut lab = Lab::new();
    let (r1, r1_shown) = lab.open("r1", None).await;
    let (r2, r2_shown) = lab.open("r2", None).await;
    let elsewhere = lab._temp.path().join("another-workspace");
    let (_r3, _) = lab.open_in("r3", None, Some(elsewhere)).await;
    let (_grant, run) = lab.run();

    // A session of another workspace is never offered.
    let refused = refusal(lab.scripts.ask(&run, &["r3".into()]).await);
    assert!(refused.contains("no session to r3"), "{refused}");

    // Asked for r1 by name: only r1 is offered, named for the user.
    let scripts = lab.scripts.clone();
    let asking = run.clone();
    let task = tokio::spawn(async move { scripts.ask(&asking, &["R1".into()]).await });
    let question = lab.question().await;
    assert_eq!(question.job, JOB);
    assert_eq!(question.run, run.id());
    let ScriptAsk::Grant { sessions, asked } = &question.ask else {
        panic!("{question:?}");
    };
    assert_eq!(asked, &["R1"]);
    assert_eq!(sessions.len(), 1);
    assert_eq!(sessions[0].session, r1.0);
    assert_eq!(sessions[0].name, "r1");
    // A yes for a session that was not offered gives nothing of it.
    assert!(lab.scripts.answer_question(question.id, true, &[r1, r2]));
    let granted = task.await.unwrap().unwrap();
    assert_eq!(granted.len(), 1);
    assert_eq!(granted[0].session, r1.0);
    assert_eq!(lab.scripts.list(&run), granted);

    lab.scripts
        .send(&run, r1, "echo from-the-script", true)
        .await
        .unwrap();
    r1_shown.shows("from-the-script").await;
    let read = lab.scripts.expect(&run, r1, "r1#", None).await.unwrap();
    assert!(read.text.contains("from-the-script"), "{read:?}");
    let refused = refusal(lab.scripts.send(&run, r2, "echo not-for-r2", true).await);
    assert!(refused.contains("not granted"), "{refused}");

    // Another run of the same script holds nothing.
    let (_other_grant, other) = lab.run();
    let refused = refusal(lab.scripts.send(&other, r1, "echo other-run", true).await);
    assert!(refused.contains("not granted"), "{refused}");
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(!r2_shown.text().contains("not-for-r2"));
    assert!(!r1_shown.text().contains("other-run"));
    assert_eq!(lab.scripts.grants().len(), 1);
}

#[tokio::test]
async fn a_no_grants_nothing_and_the_run_asks_no_more() {
    let mut lab = Lab::new();
    let (r1, _) = lab.open("r1", None).await;
    let (_grant, run) = lab.run();
    let scripts = lab.scripts.clone();
    let asking = run.clone();
    let task = tokio::spawn(async move { scripts.ask(&asking, &[]).await });
    let question = lab.question().await;
    assert!(lab.scripts.answer_question(question.id, false, &[r1]));
    let refused = refusal(task.await.unwrap());
    assert!(refused.contains("said no"), "{refused}");
    let refused = refusal(lab.scripts.ask(&run, &[]).await);
    assert!(refused.contains("asks no more"), "{refused}");
    assert!(lab.questions.try_recv().is_err());
    assert!(lab.scripts.list(&run).is_empty());
}

#[tokio::test]
async fn a_revoked_grant_or_an_ended_run_reaches_nothing() {
    let mut lab = Lab::new();
    let (r1, shown) = lab.open("r1", None).await;
    let (grant, run) = lab.run();
    lab.granted(&run, &["r1"]).await;
    assert!(lab.scripts.revoke(run.id(), Some(r1)));
    let refused = refusal(lab.scripts.send(&run, r1, "echo revoked", true).await);
    assert!(refused.contains("took it back"), "{refused}");
    assert!(lab.scripts.grants().is_empty());

    // Granted again, then the run ends: its job's grant is dropped.
    lab.granted(&run, &["r1"]).await;
    assert_eq!(lab.scripts.grants().len(), 1);
    drop(grant);
    assert!(lab.scripts.grants().is_empty());
    assert!(lab
        .scripts
        .send(&run, r1, "echo ended", true)
        .await
        .is_err());
    let refused = refusal(lab.scripts.ask(&run, &["r1".into()]).await);
    assert!(refused.contains("ended"), "{refused}");
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(!shown.text().contains("revoked"));
    assert!(!shown.text().contains("ended"));
}

#[tokio::test]
async fn a_closed_session_ends_its_grant() {
    let mut lab = Lab::new();
    let (r1, _) = lab.open("r1", None).await;
    let (_grant, run) = lab.run();
    lab.granted(&run, &["r1"]).await;
    lab.manager.close(r1).unwrap();
    let until = Instant::now() + WAIT;
    while lab.manager.is_connected(r1) {
        assert!(Instant::now() < until);
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let refused = refusal(lab.scripts.send(&run, r1, "echo x", true).await);
    assert!(refused.contains("closed"), "{refused}");
    assert!(lab.scripts.grants().is_empty());
}

#[tokio::test]
async fn production_shows_the_lines_and_asks_before_the_first_goes() {
    let mut lab = Lab::new();
    let (r1, shown) = lab.open("r1", Some(Environment::Production)).await;
    let (_grant, run) = lab.run();
    lab.granted(&run, &["r1"]).await;

    for allow in [false, true] {
        let scripts = lab.scripts.clone();
        let sending = run.clone();
        let task = tokio::spawn(async move {
            scripts
                .send(&sending, r1, "echo first-line\necho second-line", true)
                .await
        });
        let question = lab.question().await;
        let ScriptAsk::Send {
            session,
            environment,
            lines,
            shown: text,
            ..
        } = &question.ask
        else {
            panic!("{question:?}");
        };
        assert_eq!(*session, r1.0);
        assert_eq!(*environment, Some(Environment::Production));
        assert_eq!(*lines, 2);
        assert!(text.contains("echo first-line"), "{text}");
        assert!(text.contains("echo second-line"), "{text}");
        // Nothing went before the answer.
        tokio::time::sleep(Duration::from_millis(200)).await;
        assert!(!shown.text().contains("first-line"));
        assert!(lab.scripts.answer_question(question.id, allow, &[]));
        let sent = task.await.unwrap();
        if allow {
            assert_eq!(sent.unwrap().lines, 2);
            shown.shows("second-line").await;
        } else {
            let refused = refusal(sent);
            assert!(refused.contains("said no"), "{refused}");
            tokio::time::sleep(Duration::from_millis(200)).await;
            assert!(!shown.text().contains("first-line"));
        }
    }
}

#[tokio::test]
async fn a_guarded_command_asks_as_a_paste_would() {
    let mut lab = Lab::new();
    let (r1, shown) = lab.open("r1", Some(Environment::Lab)).await;
    let (_grant, run) = lab.run();
    lab.granted(&run, &["r1"]).await;

    // A plain line on a lab host goes at once, no question.
    lab.scripts
        .send(&run, r1, "echo plain", true)
        .await
        .unwrap();
    shown.shows("plain").await;
    assert!(lab.questions.try_recv().is_err());

    let scripts = lab.scripts.clone();
    let sending = run.clone();
    let task = tokio::spawn(async move { scripts.send(&sending, r1, "reload", true).await });
    let question = lab.question().await;
    let ScriptAsk::Send { guarded, .. } = &question.ask else {
        panic!("{question:?}");
    };
    assert_eq!(guarded.len(), 1, "{guarded:?}");
    assert_eq!(guarded[0].line, "reload");
    assert!(lab.scripts.answer_question(question.id, false, &[]));
    let refused = refusal(task.await.unwrap());
    assert!(refused.contains("said no"), "{refused}");

    // With the guard outside production turned off, as for a paste.
    lab.host.rules.lock().unwrap().guard_outside_production = false;
    lab.scripts
        .send(&run, r1, "echo after-reload-question", true)
        .await
        .unwrap();
    shown.shows("after-reload-question").await;
}

#[tokio::test]
async fn control_characters_are_refused_and_nothing_is_sent() {
    let mut lab = Lab::new();
    let (r1, shown) = lab.open("r1", None).await;
    let (_grant, run) = lab.run();
    lab.granted(&run, &["r1"]).await;
    for text in [
        "echo bad\u{1b}[2K",
        "echo first\necho bad\tword",
        "echo bad\u{15}reload",
        "echo bad\rreload",
        "echo bad\u{202e}",
    ] {
        let refused = refusal(lab.scripts.send(&run, r1, text, true).await);
        assert!(
            refused.contains("control character") || refused.contains("never sent"),
            "{text:?}: {refused}"
        );
    }
    let refused = refusal(
        lab.scripts
            .send(&run, r1, "echo first\necho bad\tword", true)
            .await,
    );
    assert!(refused.starts_with("line 2 "), "{refused}");
    assert!(refused.contains("^I (U+0009)"), "{refused}");
    let long = "x".repeat(MAX_SEND_CHARS + 1);
    assert!(refusal(lab.scripts.send(&run, r1, &long, true).await).contains("too long"));
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(!shown.text().contains("bad"), "{}", shown.text());
    assert!(!shown.text().contains("first"), "{}", shown.text());
}

#[tokio::test]
async fn the_multi_send_group_never_gets_a_script_s_line() {
    let mut lab = Lab::new();
    let (r1, r1_shown) = lab.open("r1", None).await;
    let (r2, r2_shown) = lab.open("r2", None).await;
    let (_grant, run) = lab.run();
    lab.granted(&run, &["r1"]).await;
    let group = lab.manager.multi_send_sessions();
    group.insert(r1);
    group.insert(r2);
    let refused = refusal(lab.scripts.send(&run, r1, "echo to-the-group", true).await);
    assert!(refused.contains("multi-send group"), "{refused}");
    // Offered while a member, the question says so.
    let (_second_grant, second) = lab.run();
    let scripts = lab.scripts.clone();
    let task = tokio::spawn(async move { scripts.ask(&second, &["r2".into()]).await });
    let question = lab.question().await;
    let ScriptAsk::Grant { sessions, .. } = &question.ask else {
        panic!("{question:?}");
    };
    assert!(sessions[0].in_group);
    lab.scripts.answer_question(question.id, false, &[]);
    let _ = task.await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(!r1_shown.text().contains("to-the-group"));
    assert!(!r2_shown.text().contains("to-the-group"));
    // Out of the group, it goes to r1 alone.
    group.remove(r1);
    group.remove(r2);
    lab.scripts
        .send(&run, r1, "echo r1-alone", true)
        .await
        .unwrap();
    r1_shown.shows("r1-alone").await;
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert!(!r2_shown.text().contains("r1-alone"));
}

#[tokio::test]
async fn the_user_typing_takes_the_session_back_and_the_script_is_told() {
    let mut lab = Lab::new();
    let (r1, shown) = lab.open("r1", None).await;
    let (r2, _) = lab.open("r2", None).await;
    let (_grant, run) = lab.run();
    lab.granted(&run, &["r1"]).await;

    // The terminal's replies to the device do not.
    assert_eq!(lab.scripts.user_input(vec![r1], InputOrigin::Reply), [r1]);
    // A script waiting for output is told at once when the user types.
    let scripts = lab.scripts.clone();
    let waiting = run.clone();
    let task = tokio::spawn(async move {
        scripts
            .expect(&waiting, r1, "never-shows", Some(Duration::from_secs(30)))
            .await
    });
    tokio::time::sleep(Duration::from_millis(200)).await;
    let started = Instant::now();
    // The key that takes it back is not sent; another session typed to
    // (multi-send) still gets it.
    assert_eq!(
        lab.scripts.user_input(vec![r1, r2], InputOrigin::Typed),
        [r2]
    );
    let refused = refusal(task.await.unwrap());
    assert!(started.elapsed() < Duration::from_secs(10));
    assert!(refused.contains("you typed into it"), "{refused}");
    let refused = refusal(lab.scripts.send(&run, r1, "echo after-typing", true).await);
    assert!(refused.contains("you typed into it"), "{refused}");
    let listed = lab.scripts.list(&run);
    assert_eq!(listed[0].ended.as_deref(), Some("you typed into it"));
    // Now the user's: typing goes through.
    assert_eq!(lab.scripts.user_input(vec![r1], InputOrigin::Typed), [r1]);
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert!(!shown.text().contains("after-typing"));
}

#[tokio::test]
async fn a_send_waiting_for_its_question_stops_when_the_user_types() {
    let mut lab = Lab::new();
    let (r1, shown) = lab.open("r1", Some(Environment::Production)).await;
    let (_grant, run) = lab.run();
    lab.granted(&run, &["r1"]).await;
    let scripts = lab.scripts.clone();
    let sending = run.clone();
    let task =
        tokio::spawn(async move { scripts.send(&sending, r1, "echo never-sent", true).await });
    let question = lab.question().await;
    assert!(lab
        .scripts
        .user_input(vec![r1], InputOrigin::Pasted)
        .is_empty());
    let refused = refusal(task.await.unwrap());
    assert!(refused.contains("you pasted into it"), "{refused}");
    assert!(lab.scripts.questions().is_empty(), "the question closed");
    assert!(!lab.scripts.answer_question(question.id, true, &[]));
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert!(!shown.text().contains("never-sent"));
}

#[tokio::test]
async fn expect_gives_up_at_its_timeout_and_a_later_read_still_sees_the_output() {
    let mut lab = Lab::new();
    let (r1, _) = lab.open("r1", None).await;
    let (_grant, run) = lab.run();
    lab.granted(&run, &["r1"]).await;
    lab.scripts
        .send(&run, r1, "echo hello", true)
        .await
        .unwrap();
    let started = Instant::now();
    let refused = refusal(
        lab.scripts
            .expect(&run, r1, "/never ?shows/", Some(Duration::from_millis(500)))
            .await,
    );
    assert!(started.elapsed() >= Duration::from_millis(500));
    assert!(refused.contains("in vain"), "{refused}");
    assert!(refused.contains("/never ?shows/"), "{refused}");
    // Nothing was taken by the wait that failed.
    let read = lab.scripts.read(&run, r1).await.unwrap();
    assert!(read.text.contains("hello"), "{read:?}");
    assert!(!read.dropped);
    // Read once: a second read has nothing new.
    assert_eq!(lab.scripts.read(&run, r1).await.unwrap().text, "");
    let refused = refusal(lab.scripts.expect(&run, r1, "", None).await);
    assert!(refused.contains("empty"), "{refused}");
}

#[tokio::test]
async fn a_script_that_does_not_read_never_holds_the_session_back() {
    let mut lab = Lab::new();
    let (r1, shown) = lab.open("r1", None).await;
    let (_grant, run) = lab.run();
    lab.granted(&run, &["r1"]).await;
    // Far more than the session's flow-control window (256 KiB) and the
    // script's own copy (1 MiB), which the window acknowledges while the
    // script reads nothing.
    lab.scripts.send(&run, r1, "flood", true).await.unwrap();
    let until = Instant::now() + WAIT;
    while shown.0.lock().unwrap().len() < 4 * 1024 * 1024 {
        assert!(Instant::now() < until, "the flood stopped");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    // The script reads it later, from its own copy: bounded, the oldest
    // dropped, and it is told so.
    let read = lab.scripts.read(&run, r1).await.unwrap();
    assert!(read.dropped);
    assert!(read.text.len() <= READ_LIMIT + 1024, "{}", read.text.len());
    assert!(read.text.contains("flood flood"));
    lab.manager.close(r1).unwrap();
}
