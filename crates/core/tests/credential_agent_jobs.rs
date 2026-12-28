//! The credential agent and script jobs (#95): a job's processes ask with
//! the token the app made for that job, and get only that job's hosts'
//! logins; the token is worth nothing in any other process, in another
//! job, once the job has ended, or for anything else.
//!
//! The asking program is this test binary run again as a helper
//! ([`ASKER`]), started by a stand-in interpreter inside the job (so it is
//! one of the job's processes, as `enodix-cli` started by a script is).

mod support;

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use enodix_core::credentials::{
    AgentAccess, AgentApproval, AgentEndpoint, AgentServer, AgentStore, AgentToken, AuthDraft,
    CredentialProfile, CredentialStore, LoginPlaces, ManagedDraft, MemoryStore, ProfileAuth,
    ProfileDraft, Profiles, SecretLookups, SecretManager, SecretPrograms, SecretValue,
    AGENT_TOKEN_VARIABLE, REFUSED,
};
use enodix_core::job::{
    self, HostState, Job, JobEvent, JobOptions, JobPlan, JobReport, JobStep, JobTarget,
    ScriptOptions,
};
use enodix_core::workspace::{HostId, Workspace};
use support::processes::{self, PIDS_VARIABLE, ROLE_VARIABLE};
use support::python::FakePython;
use support::secret_managers::{one_password, SecretManagers};
use tempfile::TempDir;

const SCOPE: &str = "jobs-agent-test";
const OTHER_SCOPE: &str = "another-workspace";

/// The helper's role: asks the agent what [`ASK_VARIABLE`] lists.
const ASKER: &str = "agent asker";
/// The data folder whose agent the helper asks.
const DATA_VARIABLE: &str = "ENODIX_TEST_DATA";
/// What to ask: `<profile|secret> <scope> <name>` items, `;` apart, or
/// `login <host> <workspace folder>`: the password of a host's login, read
/// as `enodix-cli` reads it (#177).
const ASK_VARIABLE: &str = "ENODIX_TEST_ASK";
/// A file the helper waits for before it asks.
const WAIT_VARIABLE: &str = "ENODIX_TEST_WAIT_FOR";
/// A file holding a token to ask with instead of its own.
const TOKEN_FILE_VARIABLE: &str = "ENODIX_TEST_TOKEN_FILE";
/// Set: the asker drops its token, as a script can.
const NO_TOKEN_VARIABLE: &str = "ENODIX_TEST_NO_TOKEN";
/// A file holding an approval the asker shows with its requests.
const APPROVAL_FILE_VARIABLE: &str = "ENODIX_TEST_APPROVAL_FILE";

const WAIT: Duration = Duration::from_secs(60);

/// This test binary run again as a helper.
#[test]
fn helper() {
    processes::play();
    if processes::role().as_deref() == Some(ASKER) {
        ask();
    }
}

/// The [`ASKER`]: writes its token to `token.txt`, waits for
/// [`WAIT_VARIABLE`]'s file if it names one, asks, writes what it got to
/// `answers.txt` (one line each: `given <what>`, `none` or `refused
/// <why>`), and ends.
fn ask() -> ! {
    let out = PathBuf::from(std::env::var_os(PIDS_VARIABLE).unwrap());
    let own = std::env::var(AGENT_TOKEN_VARIABLE).unwrap_or_default();
    write_whole(&out.join("token.txt"), &own);
    if let Some(file) = std::env::var_os(WAIT_VARIABLE) {
        let until = Instant::now() + WAIT;
        while !Path::new(&file).exists() && Instant::now() < until {
            std::thread::sleep(Duration::from_millis(20));
        }
    }
    let token = match std::env::var_os(TOKEN_FILE_VARIABLE) {
        _ if std::env::var_os(NO_TOKEN_VARIABLE).is_some() => None,
        Some(file) => Some(AgentToken::from_text(
            fs::read_to_string(file).unwrap().trim(),
        )),
        None => AgentToken::from_environment(),
    };
    let data = PathBuf::from(std::env::var_os(DATA_VARIABLE).unwrap());
    let approval = std::env::var_os(APPROVAL_FILE_VARIABLE)
        .map(|file| AgentApproval::from_text(fs::read_to_string(file).unwrap().trim()));
    let store = AgentStore::connect_with(&AgentEndpoint::for_data_folder(&data), token)
        .unwrap()
        .expect("the agent listens")
        .with_approval(approval);
    let asks = std::env::var(ASK_VARIABLE).unwrap();
    let answers: Vec<String> = asks
        .split(';')
        .map(|item| {
            let mut parts = item.splitn(3, ' ');
            let (kind, scope, name) = (
                parts.next().unwrap(),
                parts.next().unwrap(),
                parts.next().unwrap(),
            );
            let got = match kind {
                "login" => {
                    let workspace = Workspace::open(Path::new(name)).unwrap();
                    let read = Profiles::new(&store, &workspace)
                        .with_secret_lookups(&store.secret_lookups())
                        .host_profile(&HostId::new(scope));
                    return match read.as_ref().map(|profile| &profile.auth) {
                        Ok(ProfileAuth::Password { password }) => format!("given {password}"),
                        other => format!("refused {other:?}"),
                    };
                }
                "profile" => store
                    .get(scope, name)
                    .map(|profile| profile.map(|profile| profile.username.clone())),
                _ => store
                    .get_secret(scope, name)
                    .map(|value| value.map(|value| value.expose().to_string())),
            };
            match got {
                Ok(Some(what)) => format!("given {what}"),
                Ok(None) => "none".into(),
                Err(error) => format!("refused {error}"),
            }
        })
        .collect();
    write_whole(
        &out.join("received.txt"),
        if store.received_approval().is_some() {
            "yes"
        } else {
            "no"
        },
    );
    write_whole(&out.join("answers.txt"), &answers.join("\n"));
    std::process::exit(0)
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

fn profile(name: &str, username: &str) -> CredentialProfile {
    CredentialProfile {
        name: name.into(),
        username: username.into(),
        auth: ProfileAuth::Password {
            password: format!("{username}-password"),
        },
        enable_secret: None,
    }
}

/// A workspace whose `Site` folder holds `r1` (profile `lab`, behind
/// `Core/jump`, profile `jump`); `Other/r2` uses the profile `other`.
struct Lab {
    temp: TempDir,
    workspace: Workspace,
    store: Arc<MemoryStore>,
    access: Arc<AgentAccess>,
    _agent: AgentServer,
}

impl Lab {
    /// No workspace open in the app: only a token gets anything.
    fn new() -> Self {
        Self::with_access(AgentAccess::new())
    }

    /// As the app usually runs: the job's own workspace is the open one.
    fn open() -> Self {
        Self::with_access(AgentAccess::open_to(SCOPE))
    }

    fn with_access(access: Arc<AgentAccess>) -> Self {
        let temp = TempDir::new().unwrap();
        let root = temp.path().join("ws");
        for (path, text) in [
            ("_workspace.yaml", format!("id: {SCOPE}\n")),
            (
                "Site/r1.yaml",
                "address: 192.0.2.1\ncredential_profile: LAB\njump_host: Core/jump.yaml\n".into(),
            ),
            (
                "Core/jump.yaml",
                "address: 192.0.2.9\ncredential_profile: jump\n".into(),
            ),
            (
                "Core/jump2.yaml",
                "address: 192.0.2.10\ncredential_profile: jump2\n".into(),
            ),
            (
                "Other/r2.yaml",
                "address: 192.0.2.2\ncredential_profile: other\njump_host: Core/jump2.yaml\n"
                    .into(),
            ),
            ("Plain/r3.yaml", "address: 192.0.2.3\n".into()),
            ("scripts/ask.py", "print('asks')\n".into()),
        ] {
            let file = root.join(path);
            fs::create_dir_all(file.parent().unwrap()).unwrap();
            fs::write(file, text).unwrap();
        }
        let workspace = Workspace::open(&root).unwrap();
        assert!(
            workspace.problems().is_empty(),
            "{:?}",
            workspace.problems()
        );
        let store = MemoryStore::new();
        for (name, user) in [
            ("lab", "lab-user"),
            ("jump", "jump-user"),
            ("jump2", "jump2-user"),
            ("other", "other-user"),
        ] {
            store.put(SCOPE, &profile(name, user)).unwrap();
        }
        store
            .put(OTHER_SCOPE, &profile("lab", "elsewhere-user"))
            .unwrap();
        store
            .put_secret(SCOPE, "netbox-token", &SecretValue::new("t0ken"))
            .unwrap();
        store
            .put_secret(
                OTHER_SCOPE,
                "netbox-token",
                &SecretValue::new("other-t0ken"),
            )
            .unwrap();
        let store = Arc::new(store);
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
            _agent: agent,
        }
    }

    fn data(&self) -> PathBuf {
        self.temp.path().join("data")
    }

    /// The profile `lab` takes its password from 1Password from now on.
    fn password_in_a_manager(&self) {
        let draft = ProfileDraft {
            name: "lab".into(),
            username: "lab-user".into(),
            auth: AuthDraft::Password { password: None },
            enable_secret: None,
        };
        let managed = ManagedDraft {
            secret: Some(one_password("op://lab/core/password")),
            enable_secret: None,
        };
        Profiles::new(self.store.as_ref(), &self.workspace)
            .save_managed(Some("lab"), &draft, &managed)
            .unwrap();
    }

    fn plan(&self, folder: &str) -> JobPlan {
        self.plan_with(Profiles::new(self.store.as_ref(), &self.workspace), folder)
    }

    fn plan_with(&self, profiles: Profiles<'_>, folder: &str) -> JobPlan {
        job::plan(
            &self.workspace,
            &profiles,
            &JobTarget::Folder {
                path: folder.into(),
            },
            &JobStep::Script {
                path: "scripts/ask.py".into(),
            },
        )
        .unwrap()
    }

    /// Starts a script job on `folder` whose interpreter runs the
    /// [`ASKER`], writing to `out`, asking `asks`, with `extra` variables.
    fn start(&self, folder: &str, out: &Path, asks: &str, extra: &[(&str, &Path)]) -> Job {
        self.start_plan(self.plan(folder), out, asks, extra)
    }

    fn start_plan(&self, plan: JobPlan, out: &Path, asks: &str, extra: &[(&str, &Path)]) -> Job {
        fs::create_dir_all(out).unwrap();
        let python = FakePython::running(
            out,
            "asker",
            &processes::tree_line(),
            &processes::tree_line(),
        );
        let mut environment: Vec<(std::ffi::OsString, std::ffi::OsString)> = vec![
            (ROLE_VARIABLE.into(), ASKER.into()),
            (PIDS_VARIABLE.into(), out.into()),
            (DATA_VARIABLE.into(), self.data().into()),
            (ASK_VARIABLE.into(), asks.into()),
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

/// The app knows the processes of `job`: until then its token is refused as
/// that of a job that has not started.
async fn runs(job: &mut Job) {
    loop {
        let event = tokio::time::timeout(WAIT, job.next())
            .await
            .expect("the job starts")
            .expect("the job reports that it runs");
        if matches!(event, JobEvent::State { state, .. } if state == HostState::Running) {
            return;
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
async fn a_job_gets_its_own_hosts_logins_and_nothing_else() {
    let lab = Lab::new();
    let out = lab.temp.path().join("job");
    let asks = [
        format!("profile {SCOPE} lab"),
        // Its host's jump host's, and names ignoring case.
        format!("profile {SCOPE} JUMP"),
        // A profile of the workspace no host of the job uses.
        format!("profile {SCOPE} other"),
        // The same name in another workspace.
        format!("profile {OTHER_SCOPE} lab"),
        // The job's workspace's named secrets, but no other's.
        format!("secret {SCOPE} netbox-token"),
        format!("secret {OTHER_SCOPE} netbox-token"),
    ]
    .join(";");
    let mut job = lab.start("Site", &out, &asks, &[]);
    let report = finish(&mut job).await;
    assert_done(&report);

    let got = answers(&out);
    assert_eq!(got[0], "given lab-user");
    assert_eq!(got[1], "given jump-user");
    refused(&got[2], "not the profile of one of the job's hosts");
    refused(&got[3], "another workspace");
    assert_eq!(got[4], "given t0ken");
    refused(&got[5], "another workspace");

    // Every request is kept, with the job it came from.
    let recent = lab.access.recent();
    assert_eq!(recent.len(), 6);
    assert!(recent
        .iter()
        .all(|request| request.job.as_deref() == Some("scripts/ask.py")));
    assert!(recent.iter().all(|request| request.process.is_some()));
    assert_eq!(recent[5].name, "lab");
    assert_eq!(recent[5].refused, None);
}

#[tokio::test]
async fn a_jobs_token_is_refused_in_a_process_that_is_not_the_jobs() {
    let lab = Lab::new();
    let out = lab.temp.path().join("job");
    let go_on = lab.temp.path().join("go-on");
    let mut job = lab.start(
        "Site",
        &out,
        &format!("profile {SCOPE} lab"),
        &[(WAIT_VARIABLE, &go_on)],
    );
    // The job runs, its asker waits: its token, as any program of this
    // user could read it from the job's environment.
    let token = AgentToken::from_text(read_when_there(&out.join("token.txt")).trim());
    assert!(!token.as_str().is_empty());
    let thief = AgentStore::connect_with(&AgentEndpoint::for_data_folder(&lab.data()), Some(token))
        .unwrap()
        .unwrap();
    let error = thief.get(SCOPE, "lab").unwrap_err();
    assert!(
        error.to_string().contains("not one of the job's processes"),
        "{error}"
    );
    let error = thief.get_secret(SCOPE, "netbox-token").unwrap_err();
    assert!(
        error.to_string().contains("not one of the job's processes"),
        "{error}"
    );

    // The job's own process still gets it.
    fs::write(&go_on, "").unwrap();
    assert_done(&finish(&mut job).await);
    assert_eq!(answers(&out), ["given lab-user"]);
}

#[tokio::test]
async fn a_token_is_worth_nothing_once_its_job_has_ended() {
    let lab = Lab::new();
    let first = lab.temp.path().join("first");
    let mut job = lab.start("Site", &first, &format!("profile {SCOPE} lab"), &[]);
    assert_done(&finish(&mut job).await);
    assert_eq!(answers(&first), ["given lab-user"]);
    let old = first.join("token.txt");

    // Replayed from outside...
    let token = AgentToken::from_text(fs::read_to_string(&old).unwrap().trim());
    let replay =
        AgentStore::connect_with(&AgentEndpoint::for_data_folder(&lab.data()), Some(token))
            .unwrap()
            .unwrap();
    // From outside every job: told only that it was refused.
    let error = replay.get(SCOPE, "lab").unwrap_err();
    assert!(error.to_string().ends_with(REFUSED), "{error}");
    let why = lab.access.recent()[0].refused.clone().unwrap();
    assert!(why.contains("not known"), "{why}");

    // ...and from inside a later job of the same hosts.
    let second = lab.temp.path().join("second");
    let mut job = lab.start(
        "Site",
        &second,
        &format!("profile {SCOPE} lab"),
        &[(TOKEN_FILE_VARIABLE, &old)],
    );
    assert_done(&finish(&mut job).await);
    refused(&answers(&second)[0], "not known");
}

#[tokio::test]
async fn another_jobs_token_gives_nothing_even_while_that_job_runs() {
    let lab = Lab::new();
    // Job A, on Site (profile lab), waits.
    let a = lab.temp.path().join("a");
    let release_a = lab.temp.path().join("release-a");
    let mut job_a = lab.start(
        "Site",
        &a,
        &format!("profile {SCOPE} lab"),
        &[(WAIT_VARIABLE, &release_a)],
    );
    let token_a = a.join("token.txt");
    read_when_there(&token_a);
    runs(&mut job_a).await;

    // Job B, on Other (profile other), asks for lab with A's token, and
    // for other with A's token too: neither is given.
    let b = lab.temp.path().join("b");
    let mut job_b = lab.start(
        "Other",
        &b,
        &format!("profile {SCOPE} lab;profile {SCOPE} other"),
        &[(TOKEN_FILE_VARIABLE, &token_a)],
    );
    assert_done(&finish(&mut job_b).await);
    let got = answers(&b);
    refused(&got[0], "not one of the job's processes");
    refused(&got[1], "not one of the job's processes");

    fs::write(&release_a, "").unwrap();
    assert_done(&finish(&mut job_a).await);
    assert_eq!(answers(&a), ["given lab-user"]);
}

#[tokio::test]
async fn a_job_started_without_the_agent_gets_no_token() {
    let lab = Lab::new();
    let out = lab.temp.path().join("job");
    fs::create_dir_all(&out).unwrap();
    let python = FakePython::running(
        &out,
        "asker",
        &processes::tree_line(),
        &processes::tree_line(),
    );
    let options = JobOptions {
        script: Some(ScriptOptions {
            interpreter: python.path.clone(),
            cli: None,
            environment: vec![
                (ROLE_VARIABLE.into(), ASKER.into()),
                (PIDS_VARIABLE.into(), out.clone().into()),
                (DATA_VARIABLE.into(), lab.data().into()),
                (ASK_VARIABLE.into(), format!("profile {SCOPE} lab").into()),
                // A token the app would never give it, inherited.
                (AGENT_TOKEN_VARIABLE.into(), "forged".into()),
            ],
            agent: None,
            tunnels: None,
        }),
        ..JobOptions::default()
    };
    let mut job = job::start(&support::manager(), lab.plan("Site"), options).unwrap();
    assert_done(&finish(&mut job).await);
    // The forged token is passed on (the environment given wins), and
    // refused, telling the asker (outside every job) nothing of why.
    assert_eq!(
        answers(&out)[0].trim_end(),
        format!("refused the app refused to give it out: {REFUSED}")
    );
    let why = lab.access.recent()[0].refused.clone().unwrap();
    assert!(why.contains("not known"), "{why}");
}

/// The issue's own complaint (and the review's B1): a script that drops
/// its token, with its workspace open in the app, still gets only its
/// job's hosts' logins, and is recorded as the job's.
#[tokio::test]
async fn a_jobs_process_without_its_token_gets_only_its_jobs_logins() {
    let lab = Lab::open();
    let out = lab.temp.path().join("job");
    let asks = [
        format!("profile {SCOPE} lab"),
        format!("profile {SCOPE} jump"),
        // A host outside the job, and that host's jump host.
        format!("profile {SCOPE} other"),
        format!("profile {SCOPE} jump2"),
        format!("secret {SCOPE} netbox-token"),
    ]
    .join(";");
    // A job's own processes are never the user's question.
    let asked = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let counting = asked.clone();
    lab.access.on_question(move |_| {
        counting.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        false
    });
    let mut job = lab.start("Site", &out, &asks, &[(NO_TOKEN_VARIABLE, Path::new("1"))]);
    assert_done(&finish(&mut job).await);
    assert_eq!(asked.load(std::sync::atomic::Ordering::SeqCst), 0);
    let got = answers(&out);
    assert_eq!(got[0], "given lab-user");
    assert_eq!(got[1], "given jump-user");
    refused(&got[2], "not the profile of one of the job's hosts");
    refused(&got[3], "not the profile of one of the job's hosts");
    assert_eq!(got[4], "given t0ken");
    let recent = lab.access.recent();
    assert!(
        recent
            .iter()
            .all(|request| request.job.as_deref() == Some("scripts/ask.py") && !request.outside),
        "{recent:?}"
    );
}

#[tokio::test]
async fn a_stolen_token_shown_from_outside_is_marked_as_outside_the_job() {
    let lab = Lab::open();
    let out = lab.temp.path().join("job");
    let go_on = lab.temp.path().join("go-on");
    let mut job = lab.start(
        "Site",
        &out,
        &format!("profile {SCOPE} lab"),
        &[(WAIT_VARIABLE, &go_on)],
    );
    let token = AgentToken::from_text(read_when_there(&out.join("token.txt")).trim());
    let thief = AgentStore::connect_with(&AgentEndpoint::for_data_folder(&lab.data()), Some(token))
        .unwrap()
        .unwrap();
    // Even for the open workspace: a token shown is never dropped.
    assert!(thief.get(SCOPE, "lab").is_err());
    let recent = lab.access.recent();
    let attempt = &recent[0];
    assert!(attempt.outside, "{attempt:?}");
    assert_eq!(attempt.job.as_deref(), Some("scripts/ask.py"));
    assert!(attempt.refused.is_some());
    fs::write(&go_on, "").unwrap();
    assert_done(&finish(&mut job).await);
}

// --- The review's attacks, kept (#95) ---

/// With its token: the jump host of a host outside the job is refused, a
/// profile that does not exist is refused in the same words as one that
/// exists (no oracle), and names in another case or padded are matched.
#[tokio::test]
async fn names_and_jump_hosts_with_a_token_give_no_more_and_tell_nothing() {
    let lab = Lab::open();
    let out = lab.temp.path().join("job");
    let asks = [
        format!("profile {SCOPE} jump2"),
        format!("profile {SCOPE} no-such-profile"),
        format!("profile {SCOPE} other"),
        format!("profile {SCOPE}  LAB "),
        format!("profile {SCOPE} jump"),
        format!("secret {SCOPE} netbox-token"),
        format!("secret {SCOPE} no-such-secret"),
    ]
    .join(";");
    let mut job = lab.start("Site", &out, &asks, &[]);
    assert_done(&finish(&mut job).await);
    let got = answers(&out);
    refused(&got[0], "not the profile of one of the job's hosts");
    assert_eq!(
        got[1].replace("no-such-profile", "X"),
        got[2].replace("other", "X")
    );
    assert!(!got[3].starts_with("refused"), "{}", got[3]);
    assert_eq!(got[4], "given jump-user");
    assert_eq!(got[5], "given t0ken");
    assert_eq!(got[6], "none");
}

/// The job of a folder the workspace's identifier was not approved at gets
/// nothing stored under it, the named secrets included.
#[tokio::test]
async fn a_job_in_a_folder_that_is_not_approved_gets_no_secret() {
    let lab = Lab::new();
    let places = LoginPlaces::in_memory();
    let first = lab.temp.path().join("first");
    fs::create_dir_all(&first).unwrap();
    fs::write(first.join("_workspace.yaml"), format!("id: {SCOPE}\n")).unwrap();
    places
        .note_folder(&Workspace::open(&first).unwrap())
        .unwrap();
    let asks = format!("secret {SCOPE} netbox-token");
    for approved in [false, true] {
        if approved {
            places.approve_folder(&lab.workspace).unwrap();
        }
        let profiles = Profiles::new(lab.store.as_ref(), &lab.workspace);
        let plan = lab.plan_with(profiles.with_places(places.clone()), "Plain");
        let out = lab.temp.path().join(format!("approved-{approved}"));
        let mut job = lab.start_plan(plan, &out, &asks, &[]);
        assert_done(&finish(&mut job).await);
        let got = answers(&out);
        if approved {
            assert_eq!(got, ["given t0ken"]);
        } else {
            refused(&got[0], "not approved");
        }
    }
}

/// A host whose login waits for the user's yes is left out of a script job,
/// and the job's token does not give its profile.
#[tokio::test]
async fn a_job_does_not_give_a_login_that_waits_for_a_yes() {
    let mut lab = Lab::new();
    let places = LoginPlaces::in_memory();
    places.note_hosts(&lab.workspace).unwrap();
    let root = lab.workspace.root().to_path_buf();
    fs::write(
        root.join("Plain/r4.yaml"),
        "address: 192.0.2.4\ncredential_profile: other\n",
    )
    .unwrap();
    lab.workspace = Workspace::open(&root).unwrap();
    let profiles = || Profiles::new(lab.store.as_ref(), &lab.workspace).with_places(places.clone());
    let plan = lab.plan_with(profiles(), "Plain");
    assert_eq!(plan.hosts.len(), 1);
    assert!(matches!(
        plan.skipped[0].reason,
        job::SkipReason::AddressChanged { .. }
    ));
    let out = lab.temp.path().join("job");
    let mut job = lab.start_plan(plan, &out, &format!("profile {SCOPE} other"), &[]);
    assert_done(&finish(&mut job).await);
    refused(
        &answers(&out)[0],
        "not the profile of one of the job's hosts",
    );

    let waiting = profiles().logins_waiting().unwrap();
    assert!(profiles().accept_logins(&waiting).unwrap().is_empty());
    assert_eq!(lab.plan_with(profiles(), "Plain").hosts.len(), 2);
}

/// Tokens of odd shapes, from outside any job: all refused.
#[test]
fn tokens_of_odd_shapes_are_refused() {
    let lab = Lab::new();
    let grant = lab.access.grant("x", SCOPE, ["lab".to_string()]);
    let real = grant.token().as_str().to_string();
    assert_eq!(real.len(), 64);
    assert!(real.chars().all(|c| c.is_ascii_hexdigit()));
    for token in [
        String::new(),
        " ".into(),
        format!(" {real} "),
        real.to_uppercase(),
        real.clone(),
        "a".repeat(100_000),
    ] {
        let store = AgentStore::connect_with(
            &AgentEndpoint::for_data_folder(&lab.data()),
            Some(AgentToken::from_text(token.clone())),
        )
        .unwrap()
        .unwrap();
        assert!(store.get(SCOPE, "lab").is_err(), "{} long", token.len());
    }
}

/// A token in the environment the caller gives the job is replaced by
/// the job's own.
#[tokio::test]
async fn a_token_in_the_given_environment_is_replaced_by_the_jobs_own() {
    let lab = Lab::new();
    let out = lab.temp.path().join("job");
    let forged = lab.temp.path().join("forged");
    let mut job = lab.start(
        "Site",
        &out,
        &format!("profile {SCOPE} lab"),
        &[(AGENT_TOKEN_VARIABLE, &forged)],
    );
    assert_done(&finish(&mut job).await);
    assert_eq!(answers(&out), ["given lab-user"]);
    let token = fs::read_to_string(out.join("token.txt")).unwrap();
    assert_ne!(Path::new(token.trim()), forged);
}

/// A job's process that shows a valid approval (the user said yes to a
/// program outside every job) gets only its job's logins, is never asked
/// about, and is handed no approval (#95, review round 5).
#[tokio::test]
async fn a_jobs_process_showing_an_approval_gets_only_its_jobs_logins() {
    let lab = Lab::open();
    let asked = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let counting = asked.clone();
    let answering = Arc::downgrade(&lab.access);
    // Shown, and the user says yes.
    lab.access.on_question(move |question| {
        counting.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        if let Some(access) = answering.upgrade() {
            access.answer_question(question.id, true);
        }
        true
    });
    // The user said yes to this test (outside every job).
    let asking = AgentStore::connect_with(&AgentEndpoint::for_data_folder(&lab.data()), None)
        .unwrap()
        .unwrap();
    assert!(asking.get(SCOPE, "other").unwrap().is_some());
    let approval = asking.received_approval().unwrap();
    assert_eq!(asked.load(std::sync::atomic::Ordering::SeqCst), 1);

    let out = lab.temp.path().join("job");
    fs::create_dir_all(&out).unwrap();
    let file = lab.temp.path().join("approval.txt");
    fs::write(&file, approval.as_str()).unwrap();
    let asks = [
        format!("profile {SCOPE} other"),
        format!("profile {SCOPE} lab"),
    ]
    .join(";");
    let mut job = lab.start("Site", &out, &asks, &[(APPROVAL_FILE_VARIABLE, &file)]);
    assert_done(&finish(&mut job).await);
    let got = answers(&out);
    refused(&got[0], "not the profile of one of the job's hosts");
    assert_eq!(got[1], "given lab-user");
    assert_eq!(read_when_there(&out.join("received.txt")), "no");
    assert_eq!(asked.load(std::sync::atomic::Ordering::SeqCst), 1);
}

/// A script job whose hosts' password 1Password keeps (#177): the app asks
/// the manager once for the whole job, whatever number of its processes
/// ask, and again for the next job.
#[tokio::test]
async fn a_jobs_processes_share_one_question_to_the_secret_manager() {
    let managers = SecretManagers::new(env!("CARGO_BIN_EXE_enodix-test-secret-manager"));
    managers.gives(SecretManager::OnePassword, "from-the-manager");
    let lab = Lab::new();
    let lookups = managers.lookups().with_hold(Duration::ZERO);
    lab.access.set_secret_lookups(&lookups);
    lab.password_in_a_manager();
    let login = format!("login Site/r1.yaml {}", lab.workspace.root().display());
    // Not one of the job's hosts: no client runs for it.
    let asks = format!("{login};{login};profile {SCOPE} other");
    for run in 1..=2 {
        let out = lab.temp.path().join(format!("out{run}"));
        let mut job = lab.start("Site", &out, &asks, &[]);
        assert_done(&finish(&mut job).await);
        let answers = answers(&out);
        assert_eq!(answers[..2], ["given from-the-manager"; 2], "{answers:?}");
        refused(&answers[2], REFUSED);
        assert_eq!(managers.calls(SecretManager::OnePassword).len(), run);
    }
}

/// The stand-in as 1Password's client in `folder`, which gives `planted`.
fn plant(folder: &Path) {
    fs::create_dir_all(folder).unwrap();
    fs::copy(
        env!("CARGO_BIN_EXE_enodix-test-secret-manager"),
        folder.join(format!("op{}", std::env::consts::EXE_SUFFIX)),
    )
    .unwrap();
    fs::write(folder.join("op.json"), r#"{ "stdout": "planted" }"#).unwrap();
}

/// The app runs no client from the job's workspace either, though it was
/// started with that folder on its `PATH`: whoever writes the workspace
/// would have it run as the user. With or without its token, and whatever
/// workspace the app has open.
#[tokio::test]
async fn a_client_in_the_jobs_workspace_is_never_run() {
    let lab = Lab::new();
    let tools = lab.workspace.root().join("tools");
    plant(&tools);
    lab.access
        .set_secret_lookups(&SecretLookups::new(SecretPrograms::in_path(&tools)));
    lab.password_in_a_manager();
    let elsewhere = lab.temp.path().join("other");
    fs::create_dir_all(&elsewhere).unwrap();
    fs::write(
        elsewhere.join("_workspace.yaml"),
        format!("id: {OTHER_SCOPE}\n"),
    )
    .unwrap();
    let other = Workspace::open(&elsewhere).unwrap();
    let login = format!("login Site/r1.yaml {}", lab.workspace.root().display());
    let without: &[(&str, &Path)] = &[(NO_TOKEN_VARIABLE, Path::new("yes"))];
    for (open, workspaces) in [("none", vec![]), ("other", vec![&other])] {
        lab.access.set_open_workspaces(workspaces);
        for (run, extra) in [("with", &[][..]), ("without", without)] {
            let out = lab.temp.path().join(format!("{open}-{run}"));
            let mut job = lab.start("Site", &out, &login, extra);
            assert_done(&finish(&mut job).await);
            let answers = answers(&out);
            assert!(
                answers[0].contains("inside a folder the workspace holds"),
                "{open} open, {run} the token: {answers:?}"
            );
        }
    }
    assert!(!tools.join("op.calls").exists(), "the client ran");
}

/// Nor one of the folder the asker itself reads: a second copy of the
/// workspace, which the app does not know, on the app's `PATH`. In a job and
/// outside one.
#[tokio::test]
async fn a_client_in_the_folder_the_asker_opened_is_never_run() {
    let lab = Lab::new();
    lab.password_in_a_manager();
    let copy = lab.temp.path().join("copy");
    fs::create_dir_all(copy.join("Site")).unwrap();
    for file in ["_workspace.yaml", "Site/r1.yaml"] {
        fs::copy(lab.workspace.root().join(file), copy.join(file)).unwrap();
    }
    let tools = copy.join("tools");
    plant(&tools);
    lab.access
        .set_secret_lookups(&SecretLookups::new(SecretPrograms::in_path(&tools)));

    let out = lab.temp.path().join("job");
    let login = format!("login Site/r1.yaml {}", copy.display());
    let mut job = lab.start("Site", &out, &login, &[]);
    assert_done(&finish(&mut job).await);
    let answers = answers(&out);
    assert!(
        answers[0].contains("inside a folder the workspace holds"),
        "{answers:?}"
    );

    // Outside every job, where the user said yes.
    lab.access.set_open_workspaces([&lab.workspace]);
    let answering = Arc::downgrade(&lab.access);
    lab.access.on_question(move |question| {
        if let Some(access) = answering.upgrade() {
            access.answer_question(question.id, true);
        }
        true
    });
    let endpoint = AgentEndpoint::for_data_folder(&lab.data());
    let read = tokio::task::spawn_blocking(move || {
        let asking = AgentStore::connect_with(&endpoint, None).unwrap().unwrap();
        let workspace = Workspace::open(&copy).unwrap();
        Profiles::new(&asking, &workspace)
            .with_secret_lookups(&asking.secret_lookups())
            .host_profile(&HostId::new("Site/r1.yaml"))
            .map(|_| ())
            .map_err(|error| error.to_string())
    });
    let told = read.await.unwrap().unwrap_err();
    assert!(
        told.contains("inside a folder the workspace holds"),
        "{told}"
    );
    assert!(!tools.join("op.calls").exists(), "the client ran");
}
