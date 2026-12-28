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

use enodix_core::approvals::Approvals;
use enodix_core::credentials::{AgentAccess, JobGrant};
use enodix_core::layout::InputOrigin;
use enodix_core::paste::{PasteRules, PasteSafety, SessionNow};
use enodix_core::script_sessions::{
    ScriptAsk, ScriptError, ScriptQuestion, ScriptRun, ScriptSessions, ScriptSessionsHost,
    MAX_SEND_BYTES, READ_LIMIT,
};
use enodix_core::session::{
    AntiIdle, AntiIdleText, SessionEvent, SessionEvents, SessionId, SessionManager, SessionRecord,
    SessionRecords, SessionState, SessionTarget, SshTarget, TelnetTarget, TerminalSize,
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
    /// Called instead of nothing on a later look at a session: after
    /// skipping the given number of looks ([`Lab::on_look`]).
    hook: Mutex<Option<Hook>>,
}

type Hook = (usize, Box<dyn FnOnce() + Send>);

impl ScriptSessionsHost for Host {
    fn now(&self, session: SessionId) -> SessionNow {
        let fire = {
            let mut hook = self.hook.lock().unwrap();
            match hook.as_mut() {
                Some((0, _)) => hook.take().map(|(_, fire)| fire),
                Some((skip, _)) => {
                    *skip -= 1;
                    None
                }
                None => None,
            }
        };
        if let Some(fire) = fire {
            fire();
        }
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
        // The text one test's anti-idle types.
        let approvals = Approvals::in_memory();
        approvals.approve_anti_idle_text("Q").unwrap();
        let manager = SessionManager::new(known_hosts()).with_approvals(approvals);
        let records = Arc::new(SessionRecords::new());
        let host = Arc::new(Host {
            manager: manager.clone(),
            records: records.clone(),
            rules: Mutex::new(PasteRules::default()),
            hook: Mutex::new(None),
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

    /// Calls `fire` as the app is asked about a session, after `skip`
    /// such looks: in the middle of what a script asked for.
    fn on_look(&self, skip: usize, fire: impl FnOnce() + Send + 'static) {
        *self.host.hook.lock().unwrap() = Some((skip, Box::new(fire)));
    }

    /// Sets what the session `id` pastes with: `line_delay_ms` between
    /// lines.
    fn line_delay(&self, id: SessionId, line_delay_ms: u32) {
        let mut record = self.records.get(id).unwrap();
        record.safety.line_delay_ms = line_delay_ms;
        self.records.record(id, record);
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

/// A script's send during a file transfer (#136) waits for its end, as what
/// the user types does: none of it lands in the file.
#[tokio::test]
async fn a_send_during_a_file_transfer_waits_for_its_end() {
    use enodix_core::session::{ModemProtocol, TransferAction, TransferRequest};
    let mut lab = Lab::new();
    let (id, shown) = lab.open("r1", None).await;
    let (_grant, run) = lab.run();
    lab.granted(&run, &["r1"]).await;
    lab.manager.write(id, b"rx-slow\r".to_vec()).unwrap();
    shown.shows("rx-slow\r\n").await;
    let file = lab._temp.path().join("image.bin");
    std::fs::write(&file, vec![0x55; 3000]).unwrap();
    let request = TransferRequest {
        protocol: ModemProtocol::Xmodem1k,
        action: TransferAction::Send(vec![file]),
        timeouts: Default::default(),
        resume: false,
        limits: Default::default(),
    };
    lab.manager.start_transfer(id, request).await.unwrap();
    let scripts = lab.scripts.clone();
    let sending =
        tokio::spawn(async move { scripts.send(&run, id, "from-the-script", true).await });

    let until = Instant::now() + WAIT;
    let seen = loop {
        if let Some(seen) = lab.servers[0].quirks().modem_seen().first() {
            break seen.clone();
        }
        assert!(Instant::now() < until, "the transfer never ended");
        tokio::time::sleep(Duration::from_millis(20)).await;
    };
    let support::modem::Ended::Done(files) = &seen.ended else {
        panic!("{seen:?}");
    };
    let mut padded = vec![0x55; 3000];
    padded.resize(3072, support::modem::SUB);
    assert_eq!(files[0].1, padded);
    assert_eq!(seen.before, b"");
    // At the prompt: not to the program, which may lose it as it ends.
    let after = String::from_utf8_lossy(&seen.after).into_owned();
    assert!(!after.contains("from-the-script"), "{after:?}");
    shown.shows("from-the-script").await;
    sending.await.unwrap().unwrap();
}

/// A line that still waits behind a file transfer when the user takes the
/// session back never goes.
#[tokio::test]
async fn a_line_that_waits_for_a_file_transfer_goes_with_the_grant() {
    use enodix_core::session::{ModemProtocol, TransferAction, TransferRequest};
    let mut lab = Lab::new();
    let (id, shown) = lab.open("r1", None).await;
    let (_grant, run) = lab.run();
    lab.granted(&run, &["r1"]).await;
    lab.manager.write(id, b"rx-slow\r".to_vec()).unwrap();
    shown.shows("rx-slow\r\n").await;
    let file = lab._temp.path().join("image.bin");
    std::fs::write(&file, vec![0x55; 3000]).unwrap();
    let request = TransferRequest {
        protocol: ModemProtocol::Xmodem1k,
        action: TransferAction::Send(vec![file]),
        timeouts: Default::default(),
        resume: false,
        limits: Default::default(),
    };
    lab.manager.start_transfer(id, request).await.unwrap();
    let scripts = lab.scripts.clone();
    let sender = run.clone();
    let sending =
        tokio::spawn(async move { scripts.send(&sender, id, "from-the-script", true).await });
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert!(!sending.is_finished());
    assert!(lab.servers[0].quirks().modem_seen().is_empty(), "too late");

    assert!(lab.scripts.revoke(run.id(), Some(id)));
    let _ = sending.await.unwrap();

    let until = Instant::now() + WAIT;
    while lab.servers[0].quirks().modem_seen().is_empty() {
        assert!(Instant::now() < until, "the transfer never ended");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    lab.manager.write(id, b"from-the-user\r".to_vec()).unwrap();
    shown.shows("from-the-user").await;
    assert!(
        !shown.text().contains("from-the-script"),
        "{:?}",
        shown.text()
    );
}

/// A console server's port keeps what was typed when the connection to it
/// ends: the next connection's Enter ends that line.
#[tokio::test]
async fn a_line_left_on_a_console_is_still_there_after_a_reconnect() {
    let mut lab = Lab::new();
    let server = support::telnet::TestTelnetServer::start().await;
    let target = TelnetTarget {
        anti_idle: Some(AntiIdle {
            every: Duration::from_millis(100),
            send: Some(AntiIdleText::new("Q")),
        }),
        ..server.target()
    };
    let (id, mut events) = lab.manager.open(SessionTarget::Telnet(target), SIZE);
    assert_eq!(next_state(&mut events).await, SessionState::Connecting);
    assert_eq!(next_state(&mut events).await, SessionState::Connected);
    let shown = consume(events);
    let record = SessionRecord {
        host: Some(HostId::new("r1.yaml")),
        workspace: Some(lab.root.clone()),
        ..SessionRecord::new("r1", "r1")
    };
    lab.records.record(id, record);
    let (_grant, run) = lab.run();
    lab.granted(&run, &["r1"]).await;
    while !shown.text().contains('Q') {
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    lab.scripts.send(&run, id, "relo", false).await.unwrap();

    lab.manager.close(id).unwrap();
    let mut events = loop {
        match lab.manager.reconnect(id, SIZE) {
            Ok(events) => break events,
            Err(_) => tokio::time::sleep(Duration::from_millis(20)).await,
        }
    };
    assert_eq!(next_state(&mut events).await, SessionState::Connecting);
    assert_eq!(next_state(&mut events).await, SessionState::Connected);
    let shown = consume(events);
    tokio::time::sleep(Duration::from_millis(600)).await;
    assert!(!shown.text().contains('Q'), "{}", shown.text());
    let (_grant, later) = lab.run();
    lab.granted(&later, &["r1"]).await;
    let scripts = lab.scripts.clone();
    let task = tokio::spawn(async move { scripts.send(&later, id, "ad", true).await });
    let question = asked(&mut lab, &task)
        .await
        .expect("it asks as the whole line would");
    let ScriptAsk::Send { shown, .. } = &question.ask else {
        panic!("{question:?}");
    };
    assert!(shown.contains("reload"), "{shown}");
    lab.scripts.answer_question(question.id, false, &[]);
    assert!(refusal(task.await.unwrap()).contains("said no"));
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
    let long = "x".repeat(MAX_SEND_BYTES + 1);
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

// --- Review fixes (#161) ---

/// The question a send waiting at `task` puts, within a few seconds; or
/// `None` if the send ended without asking.
async fn asked<T: std::fmt::Debug>(
    lab: &mut Lab,
    task: &tokio::task::JoinHandle<T>,
) -> Option<ScriptQuestion> {
    let until = Instant::now() + Duration::from_secs(10);
    loop {
        if let Ok(question) = lab.questions.try_recv() {
            return Some(question);
        }
        if task.is_finished() || Instant::now() > until {
            return None;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

#[tokio::test]
async fn a_command_sent_without_its_enter_is_asked_about_with_the_enter() {
    let mut lab = Lab::new();
    let (r1, _) = lab.open("r1", Some(Environment::Production)).await;
    let (_grant, run) = lab.run();
    lab.granted(&run, &["r1"]).await;

    // On production every send asks, with its Enter or without.
    let scripts = lab.scripts.clone();
    let sending = run.clone();
    let task = tokio::spawn(async move { scripts.send(&sending, r1, "reload", false).await });
    let question = asked(&mut lab, &task)
        .await
        .expect("a send without Enter asks on production");
    let ScriptAsk::Send { shown, .. } = &question.ask else {
        panic!("{question:?}");
    };
    assert!(shown.contains("reload"), "{shown}");
    assert!(lab.scripts.answer_question(question.id, true, &[]));
    task.await.unwrap().unwrap();

    // Its Enter alone shows the whole line it ends.
    let scripts = lab.scripts.clone();
    let sending = run.clone();
    let task = tokio::spawn(async move { scripts.send(&sending, r1, "", true).await });
    let question = asked(&mut lab, &task)
        .await
        .expect("the Enter asks on production");
    let ScriptAsk::Send { shown, .. } = &question.ask else {
        panic!("{question:?}");
    };
    assert!(shown.contains("reload"), "{shown}");
    assert!(lab.scripts.answer_question(question.id, false, &[]));
    assert!(refusal(task.await.unwrap()).contains("said no"));
}

#[tokio::test]
async fn a_guarded_command_split_across_sends_is_still_guarded() {
    let mut lab = Lab::new();
    let (r1, _) = lab.open("r1", Some(Environment::Lab)).await;
    let (_grant, run) = lab.run();
    lab.granted(&run, &["r1"]).await;

    for (first, then) in [("reload", ""), ("rel", "oad")] {
        // The start of the line goes: no command runs without its Enter.
        lab.scripts.send(&run, r1, first, false).await.unwrap();
        let scripts = lab.scripts.clone();
        let sending = run.clone();
        let then = then.to_string();
        let task = tokio::spawn(async move { scripts.send(&sending, r1, &then, true).await });
        let question = asked(&mut lab, &task)
            .await
            .expect("the line's Enter asks as the whole line would");
        let ScriptAsk::Send { guarded, shown, .. } = &question.ask else {
            panic!("{question:?}");
        };
        assert_eq!(guarded.len(), 1, "{guarded:?}");
        assert_eq!(guarded[0].line, "reload");
        assert!(shown.contains("reload"), "{shown}");
        assert!(lab.scripts.answer_question(question.id, false, &[]));
        assert!(refusal(task.await.unwrap()).contains("said no"));
        // The user takes the session back and clears the line the script
        // left (^U), then grants it again.
        lab.scripts.user_input(vec![r1], InputOrigin::Typed);
        lab.scripts.user_wrote(&[r1], b"\x15");
        lab.granted(&run, &["r1"]).await;
    }
}

// #446: IOS shows help at a `?` and leaves the line without it, so the
// Enter runs `reload` wherever the sends are split.
#[tokio::test]
async fn a_help_question_mark_does_not_hide_a_script_s_guarded_command() {
    let mut lab = Lab::new();
    let (r1, _) = lab.open("r1", Some(Environment::Lab)).await;
    let (_grant, run) = lab.run();
    lab.granted(&run, &["r1"]).await;

    // A line with a `?` that runs nothing guarded goes at once.
    lab.scripts.send(&run, r1, "show ?", false).await.unwrap();
    lab.scripts.send(&run, r1, "clock", true).await.unwrap();
    assert!(lab.questions.try_recv().is_err(), "nobody was asked");

    for sends in [
        &["reload?"][..],
        &["reload?", ""],
        &["reload", "?", ""],
        &["rel?", "oad"],
        &["rel", "?oad"],
        &["write ?", "er?", "ase"],
    ] {
        let (last, before) = sends.split_last().unwrap();
        for part in before {
            lab.scripts.send(&run, r1, part, false).await.unwrap();
        }
        let scripts = lab.scripts.clone();
        let sending = run.clone();
        let last = last.to_string();
        let task = tokio::spawn(async move { scripts.send(&sending, r1, &last, true).await });
        let question = asked(&mut lab, &task)
            .await
            .unwrap_or_else(|| panic!("{sends:?} went without a question"));
        let ScriptAsk::Send { guarded, .. } = &question.ask else {
            panic!("{question:?}");
        };
        assert_eq!(guarded.len(), 1, "{sends:?}: {guarded:?}");
        assert_eq!(guarded[0].line, sends.concat().replace('?', ""));
        assert!(lab.scripts.answer_question(question.id, false, &[]));
        assert!(refusal(task.await.unwrap()).contains("said no"));
        // The user clears the line the script left, and grants again.
        lab.scripts.user_input(vec![r1], InputOrigin::Typed);
        lab.scripts.user_wrote(&[r1], b"\x15");
        lab.granted(&run, &["r1"]).await;
    }
}

#[tokio::test]
async fn snippet_steps_starting_take_the_session_back() {
    let mut lab = Lab::new();
    let (r1, _) = lab.open("r1", None).await;
    let (_grant, run) = lab.run();
    lab.granted(&run, &["r1"]).await;
    let steps = lab.manager.step_run_sessions();
    steps.insert(r1);
    let refused = refusal(lab.scripts.send(&run, r1, "echo during-steps", true).await);
    assert!(refused.contains("snippet steps"), "{refused}");
    assert!(
        lab.scripts.list(&run)[0].ended.is_some(),
        "the hold ended: {:?}",
        lab.scripts.list(&run)
    );
    // Once the steps end, it is still not the script's.
    steps.remove(r1);
    let refused = refusal(lab.scripts.send(&run, r1, "echo after-steps", true).await);
    assert!(refused.contains("snippet steps"), "{refused}");
}

#[tokio::test]
async fn a_send_under_way_stops_when_snippet_steps_start() {
    let mut lab = Lab::new();
    let (r1, shown) = lab.open("r1", None).await;
    lab.host.rules.lock().unwrap().confirm_multi_line = false;
    lab.line_delay(r1, 400);
    let (_grant, run) = lab.run();
    lab.granted(&run, &["r1"]).await;
    let scripts = lab.scripts.clone();
    let sending = run.clone();
    let task = tokio::spawn(async move {
        scripts
            .send(
                &sending,
                r1,
                "echo paced-1\necho paced-2\necho paced-3\necho paced-4",
                true,
            )
            .await
    });
    shown.shows("paced-1").await;
    lab.manager.step_run_sessions().insert(r1);
    let refused = refusal(task.await.unwrap());
    assert!(refused.contains("snippet steps"), "{refused}");
    tokio::time::sleep(Duration::from_millis(1000)).await;
    assert!(!shown.text().contains("paced-4"), "{}", shown.text());
}

#[tokio::test]
async fn a_pager_line_wiped_and_redrawn_is_read_whole() {
    for like_ios in [false, true] {
        let mut lab = Lab::new();
        let (r1, _) = lab.open("r1", None).await;
        if like_ios {
            lab.servers.last().unwrap().quirks().erase_like_ios();
        }
        let (_grant, run) = lab.run();
        lab.granted(&run, &["r1"]).await;
        lab.scripts.send(&run, r1, "lines 30", true).await.unwrap();
        let page = lab
            .scripts
            .expect(&run, r1, "--More--", None)
            .await
            .unwrap();
        assert!(page.text.contains("line 24\n"), "{page:?}");
        lab.scripts.send(&run, r1, " ", false).await.unwrap();
        let rest = lab.scripts.expect(&run, r1, "r1#", None).await.unwrap();
        assert!(
            rest.text.trim_start().starts_with("line 25\n"),
            "ios {like_ios}: {rest:?}"
        );
        assert!(rest.text.contains("line 30\n"), "{rest:?}");
        assert!(!rest.text.contains("More"), "{rest:?}");
    }
}

#[tokio::test]
async fn a_progress_line_rewritten_in_place_is_read_as_it_ends() {
    let mut lab = Lab::new();
    let (r1, _) = lab.open("r1", None).await;
    let (_grant, run) = lab.run();
    lab.granted(&run, &["r1"]).await;
    lab.scripts
        .send(&run, r1, "progress 100", true)
        .await
        .unwrap();
    let first = lab
        .scripts
        .expect(&run, r1, "progress 10%", None)
        .await
        .unwrap();
    assert!(first.text.ends_with("progress 10%"), "{first:?}");
    let rest = lab.scripts.expect(&run, r1, "r1#", None).await.unwrap();
    assert!(rest.text.contains("progress 100%\ndone\n"), "{rest:?}");
}

#[tokio::test]
async fn a_prompt_waiting_after_its_blank_is_found() {
    let mut lab = Lab::new();
    let (r1, _) = lab.open("r1", None).await;
    let (_grant, run) = lab.run();
    lab.granted(&run, &["r1"]).await;
    // Unprivileged, `enable` asks for the secret at `Password: `.
    lab.scripts.send(&run, r1, "disable", true).await.unwrap();
    lab.scripts.send(&run, r1, "enable", true).await.unwrap();
    let shown = lab
        .scripts
        .expect(&run, r1, "Password: ", Some(Duration::from_secs(5)))
        .await
        .unwrap();
    assert!(shown.text.ends_with("Password: "), "{shown:?}");
}

#[tokio::test]
async fn a_hold_ends_as_its_connection_ends_and_the_window_is_told() {
    let mut lab = Lab::new();
    let (r1, _) = lab.open("r1", None).await;
    let changes = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let counted = changes.clone();
    lab.scripts.on_changed(move || {
        counted.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    });
    let (_grant, run) = lab.run();
    lab.granted(&run, &["r1"]).await;
    let before = changes.load(std::sync::atomic::Ordering::SeqCst);
    let scripts = lab.scripts.clone();
    let waiting = run.clone();
    let task = tokio::spawn(async move {
        scripts
            .expect(&waiting, r1, "never-shows", Some(Duration::from_secs(30)))
            .await
    });
    tokio::time::sleep(Duration::from_millis(200)).await;
    lab.manager.close(r1).unwrap();
    // Without any call from the script, the window hears of it.
    let until = Instant::now() + Duration::from_secs(10);
    while changes.load(std::sync::atomic::Ordering::SeqCst) == before {
        assert!(Instant::now() < until, "the window was never told");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert!(lab.scripts.grants().is_empty());
    let refused = refusal(task.await.unwrap());
    assert!(refused.contains("closed"), "{refused}");

    // The same session connected again is not the script's.
    let events = loop {
        match lab.manager.reconnect(r1, SIZE) {
            Ok(events) => break events,
            Err(_) => tokio::time::sleep(Duration::from_millis(20)).await,
        }
    };
    let mut events = events;
    assert_eq!(next_state(&mut events).await, SessionState::Connecting);
    assert_eq!(next_state(&mut events).await, SessionState::Connected);
    let shown = consume(events);
    let refused = refusal(
        lab.scripts
            .send(&run, r1, "echo after-reconnect", true)
            .await,
    );
    assert!(refused.contains("may no longer drive"), "{refused}");
    assert!(lab.scripts.list(&run)[0].ended.is_some());
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(!shown.text().contains("after-reconnect"));
}

#[tokio::test]
async fn no_line_goes_once_the_user_took_the_session_back() {
    let mut lab = Lab::new();
    let (r1, shown) = lab.open("r1", None).await;
    let (_grant, run) = lab.run();
    lab.granted(&run, &["r1"]).await;
    // The user types just as the line is about to go: after the send's
    // plan, as the line is checked.
    let scripts = lab.scripts.clone();
    lab.on_look(1, move || {
        scripts.user_input(vec![r1], InputOrigin::Typed);
    });
    let refused = refusal(lab.scripts.send(&run, r1, "echo raced", true).await);
    assert!(refused.contains("you typed into it"), "{refused}");
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert!(!shown.text().contains("raced"), "{}", shown.text());
}

#[tokio::test]
async fn a_session_another_run_holds_is_not_offered() {
    let mut lab = Lab::new();
    let (_r1, _) = lab.open("r1", None).await;
    let (_grant, run) = lab.run();
    lab.granted(&run, &["r1"]).await;
    let (_other_grant, other) = lab.run();
    let scripts = lab.scripts.clone();
    let task = tokio::spawn(async move { scripts.ask(&other, &["r1".into()]).await });
    let answer = tokio::time::timeout(Duration::from_secs(10), task)
        .await
        .expect("asked nobody")
        .unwrap();
    let refused = refusal(answer);
    assert!(refused.contains("another script"), "{refused}");
    assert!(lab.questions.try_recv().is_err(), "nobody was asked");
}

#[tokio::test]
async fn a_read_does_not_wait_behind_an_expect() {
    let mut lab = Lab::new();
    let (r1, shown) = lab.open("r1", None).await;
    let (_grant, run) = lab.run();
    lab.granted(&run, &["r1"]).await;
    let scripts = lab.scripts.clone();
    let waiting = run.clone();
    let task = tokio::spawn(async move {
        scripts
            .expect(&waiting, r1, "never-shows", Some(Duration::from_secs(20)))
            .await
    });
    tokio::time::sleep(Duration::from_millis(200)).await;
    lab.scripts
        .send(&run, r1, "echo while-waiting", true)
        .await
        .unwrap();
    shown.shows("while-waiting").await;
    tokio::time::sleep(Duration::from_millis(200)).await;
    let read = tokio::time::timeout(Duration::from_secs(3), lab.scripts.read(&run, r1))
        .await
        .expect("the read answers at once")
        .unwrap();
    assert!(read.text.contains("while-waiting"), "{read:?}");
    task.abort();
}

#[tokio::test]
async fn two_unanswered_grant_questions_count_as_a_no() {
    let mut lab = Lab::new();
    let (_r1, _) = lab.open("r1", None).await;
    lab.scripts.set_question_timeout(Duration::from_millis(300));
    let (_grant, run) = lab.run();
    for _ in 0..2 {
        let refused = refusal(lab.scripts.ask(&run, &[]).await);
        assert!(refused.contains("did not answer"), "{refused}");
        lab.question().await;
    }
    let refused = refusal(lab.scripts.ask(&run, &[]).await);
    assert!(refused.contains("asks no more"), "{refused}");
    assert!(lab.questions.try_recv().is_err(), "nobody was asked");
}

#[tokio::test]
async fn no_line_of_the_paste_that_takes_a_session_back_is_sent() {
    let mut lab = Lab::new();
    let (r1, _) = lab.open("r1", None).await;
    let (_grant, run) = lab.run();
    lab.granted(&run, &["r1"]).await;
    // A two-line paste: the window sends each line as its own input, with
    // the paste's id.
    for _line in 0..2 {
        let input = lab
            .scripts
            .user_input_of(vec![r1], InputOrigin::Pasted, Some(7));
        assert!(input.targets.is_empty(), "{input:?}");
        let [(session, why)] = input.withheld.as_slice() else {
            panic!("{input:?}");
        };
        assert_eq!(*session, r1);
        assert!(why.contains("none of its lines was sent"), "{why}");
        assert!(why.contains(JOB), "{why}");
    }
    let refused = refusal(lab.scripts.send(&run, r1, "echo x", true).await);
    assert!(refused.contains("you pasted into it"), "{refused}");
    // Another paste, and typing, are the user's as usual.
    let input = lab
        .scripts
        .user_input_of(vec![r1], InputOrigin::Pasted, Some(8));
    assert_eq!(input.targets, [r1]);
    assert!(input.withheld.is_empty());
    assert_eq!(lab.scripts.user_input(vec![r1], InputOrigin::Typed), [r1]);
}

#[tokio::test]
async fn a_break_the_user_sends_takes_the_session_back() {
    let mut lab = Lab::new();
    let (r1, _) = lab.open("r1", None).await;
    let (_grant, run) = lab.run();
    lab.granted(&run, &["r1"]).await;
    lab.scripts.user_break(r1);
    let refused = refusal(lab.scripts.send(&run, r1, "echo x", true).await);
    assert!(refused.contains("you sent a break"), "{refused}");
    assert!(lab.scripts.grants().is_empty());
}

#[tokio::test]
async fn steps_started_stop_a_script_waiting_for_output_at_once() {
    let mut lab = Lab::new();
    let (r1, _) = lab.open("r1", None).await;
    let (_grant, run) = lab.run();
    lab.granted(&run, &["r1"]).await;
    let scripts = lab.scripts.clone();
    let waiting = run.clone();
    let task = tokio::spawn(async move {
        scripts
            .expect(&waiting, r1, "never-shows", Some(Duration::from_secs(30)))
            .await
    });
    tokio::time::sleep(Duration::from_millis(200)).await;
    let started = Instant::now();
    lab.manager.step_run_sessions().insert(r1);
    lab.scripts.steps_started(r1);
    let refused = refusal(task.await.unwrap());
    assert!(started.elapsed() < Duration::from_secs(10));
    assert!(refused.contains("snippet steps"), "{refused}");
}

#[tokio::test]
async fn a_question_says_when_the_run_asking_started() {
    let mut lab = Lab::new();
    let (r1, _) = lab.open("r1", Some(Environment::Production)).await;
    let (_grant, run) = lab.run();
    assert!(run.started_ms() > 0);
    let scripts = lab.scripts.clone();
    let asking = run.clone();
    let task = tokio::spawn(async move { scripts.ask(&asking, &[]).await });
    let question = lab.question().await;
    assert_eq!(question.run_started_ms, run.started_ms());
    assert!(question.run_started_ms <= question.at_ms);
    lab.scripts.answer_question(question.id, true, &[r1]);
    task.await.unwrap().unwrap();
}

#[tokio::test]
async fn two_sends_at_once_never_split_a_command_from_its_enter() {
    let mut lab = Lab::new();
    let (r1, shown) = lab.open("r1", Some(Environment::Lab)).await;
    let (_grant, run) = lab.run();
    lab.granted(&run, &["r1"]).await;
    // While the Enter's send is being planned (its line read as empty), a
    // second send types `reload` without Enter.
    let other: Arc<Mutex<Option<tokio::task::JoinHandle<Result<_, ScriptError>>>>> = Arc::default();
    let (scripts, typing, kept) = (lab.scripts.clone(), run.clone(), other.clone());
    let runtime = tokio::runtime::Handle::current();
    lab.on_look(0, move || {
        let task = runtime.spawn(async move { scripts.send(&typing, r1, "reload", false).await });
        *kept.lock().unwrap() = Some(task);
        std::thread::sleep(Duration::from_millis(1000));
    });
    let scripts = lab.scripts.clone();
    let sending = run.clone();
    let enter = tokio::spawn(async move { scripts.send(&sending, r1, "", true).await });
    if let Some(question) = asked(&mut lab, &enter).await {
        // Asked about: it must show the command it runs.
        let ScriptAsk::Send { shown, .. } = &question.ask else {
            panic!("{question:?}");
        };
        assert!(shown.contains("reload"), "{shown}");
        lab.scripts.answer_question(question.id, false, &[]);
    }
    let _ = enter.await.unwrap();
    let typed = other
        .lock()
        .unwrap()
        .take()
        .expect("the second send started");
    let _ = typed.await.unwrap();
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert!(
        !shown.text().contains("reload\r\n"),
        "reload ran unasked: {:?}",
        shown.text()
    );
}

#[tokio::test]
async fn a_line_left_without_its_enter_is_still_seen_by_the_next_grant() {
    let mut lab = Lab::new();
    let (r1, _) = lab.open("r1", Some(Environment::Lab)).await;
    let (grant, run) = lab.run();
    lab.granted(&run, &["r1"]).await;
    lab.scripts.send(&run, r1, "reload", false).await.unwrap();
    // Taken back, and the run ends: nothing cleared the device's line.
    assert!(lab.scripts.revoke(run.id(), Some(r1)));
    drop(grant);
    let (_grant, later) = lab.run();
    lab.granted(&later, &["r1"]).await;
    let scripts = lab.scripts.clone();
    let sending = later.clone();
    let task = tokio::spawn(async move { scripts.send(&sending, r1, "", true).await });
    let question = asked(&mut lab, &task)
        .await
        .expect("the Enter asks as the line it ends would");
    let ScriptAsk::Send {
        guarded,
        shown,
        continued,
        ..
    } = &question.ask
    else {
        panic!("{question:?}");
    };
    assert_eq!(guarded.len(), 1, "{guarded:?}");
    assert!(shown.contains("reload"), "{shown}");
    assert!(continued);
    lab.scripts.answer_question(question.id, false, &[]);
    assert!(refusal(task.await.unwrap()).contains("said no"));

    // Once the user's own Enter went to the session, the line is theirs.
    lab.scripts.user_wrote(&[r1], b"\r");
    lab.scripts.send(&later, r1, "", true).await.unwrap();
    assert!(lab.questions.try_recv().is_err(), "nobody was asked");
}

/// An anti-idle text is not typed after what a script left on the line.
#[tokio::test]
async fn anti_idle_waits_while_a_script_s_text_stands_on_the_line() {
    let mut lab = Lab::new();
    let approvals = enodix_core::approvals::Approvals::in_memory();
    approvals.approve_anti_idle_text("Z").unwrap();
    let manager = SessionManager::new(known_hosts()).with_approvals(approvals);
    let host = Arc::new(Host {
        manager: manager.clone(),
        records: lab.records.clone(),
        rules: Mutex::new(PasteRules::default()),
        hook: Mutex::new(None),
    });
    lab.scripts = ScriptSessions::new(manager.clone(), host.clone());
    lab.scripts.follow(&lab.access);
    let (asked, questions) = mpsc::unbounded_channel();
    lab.scripts
        .on_question(move |question| asked.send(question.clone()).is_ok());
    (lab.manager, lab.host, lab.questions) = (manager, host, questions);

    let server = TestSshServer::start_device("r1").await;
    let every = Duration::from_millis(1500);
    let target = SshTarget {
        anti_idle: Some(AntiIdle {
            every,
            send: Some(AntiIdleText::new("Z")),
        }),
        ..server.target()
    };
    let (r1, mut events) = lab.manager.open(SessionTarget::Ssh(target), SIZE);
    assert_eq!(next_state(&mut events).await, SessionState::Connecting);
    assert_eq!(next_state(&mut events).await, SessionState::Connected);
    let record = SessionRecord {
        host: Some(HostId::new("r1.yaml")),
        workspace: Some(lab.root.clone()),
        ..SessionRecord::new("r1", "admin@r1")
    };
    lab.records.record(r1, record);
    let shown = consume(events);
    shown.shows("Z").await;

    let (_grant, run) = lab.run();
    lab.granted(&run, &["r1"]).await;
    lab.scripts.send(&run, r1, "show", false).await.unwrap();
    shown.shows("show").await;
    tokio::time::sleep(every * 3).await;
    let text = shown.text();
    assert!(text.ends_with("show"), "{text:?}");
}

/// Two questions of one run for one session, both answered yes: the hold of
/// the first stays, with what it has not read and the send going on in it.
#[tokio::test]
async fn a_second_grant_of_a_session_keeps_the_hold_the_run_has() {
    let mut lab = Lab::new();
    let (r1, shown) = lab.open("r1", None).await;
    let (_grant, run) = lab.run();
    let ask = |lab: &Lab| {
        let (scripts, asking) = (lab.scripts.clone(), run.clone());
        tokio::spawn(async move { scripts.ask(&asking, &[]).await })
    };
    let first = ask(&lab);
    let question = lab.question().await;
    // The second looked at what the run holds before the first is answered.
    lab.on_look(0, || std::thread::sleep(Duration::from_millis(1000)));
    let second = ask(&lab);
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert!(lab.scripts.answer_question(question.id, true, &[r1]));
    first.await.unwrap().unwrap();
    lab.scripts
        .send(&run, r1, "echo early", true)
        .await
        .unwrap();
    shown.shows("echo early").await;
    let question = lab.question().await;
    assert!(lab.scripts.answer_question(question.id, true, &[r1]));
    let granted = second.await.unwrap().unwrap();
    assert_eq!(granted.len(), 1);
    let read = lab.scripts.read(&run, r1).await.unwrap();
    assert!(read.text.contains("echo early"), "{read:?}");
}

/// A key a pager took is not on the device's line, though the script sent it.
#[tokio::test]
async fn a_command_after_a_key_that_a_pager_takes_asks() {
    for before in [&["q", "rel"][..], &["qrel"], &["  ", " qrel"]] {
        let mut lab = Lab::new();
        let (r1, _) = lab.open("r1", Some(Environment::Lab)).await;
        let (_grant, run) = lab.run();
        lab.granted(&run, &["r1"]).await;
        for text in before {
            lab.scripts.send(&run, r1, text, false).await.unwrap();
        }
        let (scripts, sending) = (lab.scripts.clone(), run.clone());
        let task = tokio::spawn(async move { scripts.send(&sending, r1, "oad", true).await });
        let question = asked(&mut lab, &task).await.expect("it asks");
        let ScriptAsk::Send { guarded, .. } = &question.ask else {
            panic!("{question:?}");
        };
        assert_eq!(guarded[0].line, "reload", "{guarded:?}");
        lab.scripts.answer_question(question.id, false, &[]);
        assert!(refusal(task.await.unwrap()).contains("said no"));
    }
    // However many pages went by before.
    let mut lab = Lab::new();
    let (r1, _) = lab.open("r1", Some(Environment::Lab)).await;
    let (_grant, run) = lab.run();
    lab.granted(&run, &["r1"]).await;
    for _ in 0..300 {
        lab.scripts.send(&run, r1, " ", false).await.unwrap();
    }
    lab.scripts.no_line_left(r1).expect("blanks join no line");
    for key in "q".repeat(300).chars().chain("reloa".chars()) {
        let key = key.to_string();
        lab.scripts.send(&run, r1, &key, false).await.unwrap();
    }
    let (scripts, sending) = (lab.scripts.clone(), run.clone());
    let task = tokio::spawn(async move { scripts.send(&sending, r1, "d", true).await });
    let question = asked(&mut lab, &task).await.expect("it asks");
    lab.scripts.answer_question(question.id, false, &[]);
    assert!(refusal(task.await.unwrap()).contains("said no"));
    // With more sends than are looked at, any line asks at its Enter.
    let (scripts, sending) = (lab.scripts.clone(), run.clone());
    let task = tokio::spawn(async move { scripts.send(&sending, r1, " x", true).await });
    let question = asked(&mut lab, &task).await.expect("it asks");
    lab.scripts.answer_question(question.id, false, &[]);
    assert!(refusal(task.await.unwrap()).contains("said no"));
    // An ordinary line typed in two sends does not.
    let mut lab = Lab::new();
    let (r1, _) = lab.open("r1", Some(Environment::Lab)).await;
    let (_grant, run) = lab.run();
    lab.granted(&run, &["r1"]).await;
    lab.scripts
        .send(&run, r1, "show reload", false)
        .await
        .unwrap();
    lab.scripts.send(&run, r1, "", true).await.unwrap();
    assert!(lab.questions.try_recv().is_err(), "nobody was asked");
}

#[tokio::test]
async fn steps_do_not_start_behind_what_a_script_left_on_the_line() {
    let mut lab = Lab::new();
    let (r1, _) = lab.open("r1", Some(Environment::Lab)).await;
    let (_grant, run) = lab.run();
    lab.granted(&run, &["r1"]).await;
    lab.scripts.send(&run, r1, "reload ", false).await.unwrap();
    let refused = lab.scripts.before_steps(r1).unwrap_err();
    assert!(refused.contains("reload "), "{refused}");
    // The user clears the line: they start, and the script holds it no more.
    lab.scripts.user_wrote(&[r1], b"\x03");
    lab.scripts.before_steps(r1).unwrap();
    let refused = refusal(lab.scripts.send(&run, r1, "show clock", true).await);
    assert!(refused.contains("snippet steps"), "{refused}");
}

/// Looks that nobody waits for any more do not pile up: the next waits for
/// its turn, within its own time.
#[tokio::test]
async fn an_expect_waits_for_the_look_before_it_within_its_time() {
    let mut lab = Lab::new();
    let (r1, shown) = lab.open("r1", None).await;
    let (_grant, run) = lab.run();
    lab.granted(&run, &["r1"]).await;
    for number in 0..4 {
        let line = format!("echo {}{number}end\r", "x".repeat(2000));
        lab.manager.write(r1, line.into_bytes()).unwrap();
        shown.shows(&format!("{number}end")).await;
    }
    let expect = |pattern: &'static str| {
        let (scripts, run) = (lab.scripts.clone(), run.clone());
        async move {
            let timeout = Some(Duration::from_secs(1));
            scripts.expect(&run, r1, pattern, timeout).await
        }
    };
    let slow = "/[ -~\\n]{4000}[^ -~\\n]/";
    assert!(refusal(expect(slow).await).contains("waited 1 s"));
    // The look goes on, and this one, which would find its text, waits.
    let started = Instant::now();
    assert!(refusal(expect("0end").await).contains("waited 1 s"));
    assert!(started.elapsed() < Duration::from_secs(4));
    // Once it is over, it is found.
    let until = Instant::now() + Duration::from_secs(60);
    while expect("0end").await.is_err() {
        assert!(Instant::now() < until, "never found");
    }
}

/// The agent serves the logins of other programs on the same thread.
#[tokio::test]
async fn a_large_pattern_leaves_the_thread_to_others() {
    let mut lab = Lab::new();
    let (r1, shown) = lab.open("r1", None).await;
    let (_grant, run) = lab.run();
    lab.granted(&run, &["r1"]).await;
    for number in 0..4 {
        let line = format!("echo {}{number}end", "x".repeat(2000));
        lab.manager
            .write(r1, format!("{line}\r").into_bytes())
            .unwrap();
        shown.shows(&format!("{number}end")).await;
    }
    let (scripts, waiting) = (lab.scripts.clone(), run.clone());
    let task = tokio::spawn(async move {
        let pattern = "/[ -~\\n]{4000}[^ -~\\n]/";
        let timeout = Some(Duration::from_secs(1));
        scripts.expect(&waiting, r1, pattern, timeout).await
    });
    let mut longest = Duration::ZERO;
    while !task.is_finished() {
        let before = Instant::now();
        tokio::time::sleep(Duration::from_millis(10)).await;
        longest = longest.max(before.elapsed());
    }
    assert!(refusal(task.await.unwrap()).contains("waited 1 s"));
    assert!(longest < Duration::from_millis(500), "{longest:?}");
}
