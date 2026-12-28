//! The fetch job (#165): one named file fetched from each host into
//! `<folder>/<host>/`, through the transfer engine, each host over its own
//! unattended file connection to an in-process SSH server serving a folder
//! over SFTP (or SCP only). Where files land (safe, unique folder names; no
//! writing through a link), a host without the file, a file already there,
//! pre-flight, and the kept run.

mod support;

use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

use enodix_core::approvals::Approvals;
use enodix_core::credentials::{
    CredentialProfile, CredentialStore, MemoryStore, ProfileAuth, Profiles,
};
use enodix_core::job::results::RunStore;
use enodix_core::job::{
    self, HostState, Job, JobEvent, JobOptions, JobPlan, JobReport, JobStep, JobTarget, PlanError,
    SkipReason,
};
use enodix_core::session::SessionManager;
use enodix_core::workspace::{HostId, SavedJob, Workspace};
use sha2::Digest;
use support::{TestSshServer, PASSWORD, USERNAME, WAIT};
use tempfile::TempDir;

fn workspace(temp: &TempDir, files: &[(&str, String)]) -> Workspace {
    let root = temp.path().join("workspace");
    fs::create_dir_all(&root).unwrap();
    for (path, text) in files {
        let file = root.join(path);
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(file, text).unwrap();
    }
    let mut workspace = Workspace::open(&root).unwrap();
    workspace.ensure_id().unwrap();
    assert!(
        workspace.problems().is_empty(),
        "{:?}",
        workspace.problems()
    );
    workspace
}

fn host(server: &TestSshServer, extra: &str) -> String {
    format!(
        "address: 127.0.0.1\nport: {}\ncredential_profile: lab\n{extra}",
        server.port()
    )
}

fn store(workspace: &Workspace) -> MemoryStore {
    let store = MemoryStore::new();
    store
        .put(
            &workspace.credential_scope(),
            &CredentialProfile {
                name: "lab".into(),
                username: USERNAME.into(),
                auth: ProfileAuth::Password {
                    password: PASSWORD.into(),
                },
                enable_secret: None,
            },
        )
        .unwrap();
    store
}

/// A server serving a new folder over SFTP.
async fn sftp_server() -> (TestSshServer, TempDir) {
    let server = TestSshServer::start().await;
    let folder = TempDir::new().unwrap();
    server.serve_sftp(folder.path());
    (server, folder)
}

fn content(seed: u32, size: usize) -> Vec<u8> {
    let mut state = 0x2545_f491_u32 ^ seed;
    (0..size)
        .map(|_| {
            state ^= state << 13;
            state ^= state >> 17;
            state ^= state << 5;
            state as u8
        })
        .collect()
}

fn fetch(path: &str, into: &Path, overwrite: bool) -> JobStep {
    JobStep::FetchFile {
        path: path.into(),
        folder: into.to_string_lossy().into_owned(),
        overwrite,
    }
}

fn folder(path: &str) -> JobTarget {
    JobTarget::Folder { path: path.into() }
}

fn plan(workspace: &Workspace, store: &MemoryStore, target: &JobTarget, step: &JobStep) -> JobPlan {
    job::plan(workspace, &Profiles::new(store, workspace), target, step).unwrap()
}

fn options(plan: &JobPlan) -> JobOptions {
    JobOptions {
        parallel: plan.default_parallel,
        ..support::jobs::approved(plan)
    }
}

struct Ran {
    report: JobReport,
    states: BTreeMap<HostId, Vec<HostState>>,
    events: Vec<JobEvent>,
}

async fn follow(mut job: Job) -> Ran {
    let mut states: BTreeMap<HostId, Vec<HostState>> = BTreeMap::new();
    let mut events = Vec::new();
    let report = tokio::time::timeout(WAIT * 3, async {
        loop {
            let event = job.next().await.expect("the job ended without a report");
            events.push(event.clone());
            match event {
                JobEvent::State { host, state } => states.entry(host).or_default().push(state),
                JobEvent::Finished(report) => return report,
                _ => {}
            }
        }
    })
    .await
    .expect("the job did not finish in time");
    assert!(job.next().await.is_none(), "events after the report");
    Ran {
        report,
        states,
        events,
    }
}

async fn run(manager: &SessionManager, plan: JobPlan) -> Ran {
    let options = options(&plan);
    follow(job::start(manager, plan, options).unwrap()).await
}

fn result<'a>(report: &'a JobReport, id: &str) -> &'a job::HostResult {
    report
        .hosts
        .iter()
        .find(|host| host.id.as_str() == id)
        .unwrap_or_else(|| panic!("{id} is not in the report"))
}

fn state(report: &JobReport, id: &str) -> HostState {
    result(report, id).state.clone()
}

fn failure(report: &JobReport, id: &str) -> String {
    match state(report, id) {
        HostState::Failed { reason } => reason,
        other => panic!("{id} should have failed, but is {other:?}"),
    }
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// The names in `folder`, sorted.
fn names(folder: &Path) -> Vec<String> {
    let mut names: Vec<String> = fs::read_dir(folder)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    names
}

/// A link (a symbolic link, or a junction on Windows) at `link` to the
/// folder `target`.
fn link_folder(link: &Path, target: &Path) {
    #[cfg(unix)]
    std::os::unix::fs::symlink(target, link).unwrap();
    #[cfg(windows)]
    {
        let made = std::process::Command::new("cmd")
            .args(["/C", "mklink", "/J"])
            .arg(link)
            .arg(target)
            .output()
            .unwrap();
        assert!(made.status.success(), "{made:?}");
    }
}

#[tokio::test]
async fn each_host_file_lands_in_its_own_folder_with_its_size_and_checksums_kept() {
    let temp = TempDir::new().unwrap();
    let into = TempDir::new().unwrap();
    let servers = [sftp_server().await, sftp_server().await];
    let bundles: Vec<Vec<u8>> = vec![content(1, 1_500_000), content(2, 40_000)];
    for ((_, remote), (index, bytes)) in servers.iter().zip(bundles.iter().enumerate()) {
        fs::create_dir(remote.path().join("flash")).unwrap();
        // The path has a host variable: each device has its own file.
        let name = ["r1", "r2"][index];
        fs::write(remote.path().join(format!("flash/{name}-tech.tgz")), bytes).unwrap();
    }
    let mut workspace = workspace(
        &temp,
        &[
            ("Site/r1.yaml", host(&servers[0].0, "")),
            ("Site/r2.yaml", host(&servers[1].0, "")),
        ],
    );
    let store = store(&workspace);
    let step = fetch("/flash/{{name}}-tech.tgz", into.path(), false);
    let planned = plan(&workspace, &store, &folder("Site"), &step);
    assert!(planned.ready());
    assert_eq!(planned.default_parallel, job::DEFAULT_FILE_PARALLEL);
    // Planning again with the job's settings (as the app does) keeps it.
    let again = planned.clone().with_settings(&Default::default()).unwrap();
    assert_eq!(again.default_parallel, job::DEFAULT_FILE_PARALLEL);
    assert_eq!(
        planned.hosts[0].fetch_from.as_deref(),
        Some("/flash/r1-tech.tgz")
    );
    assert_eq!(
        planned.hosts[1].fetch_into.as_deref(),
        Some(into.path().join("r2").to_str().unwrap())
    );
    // Pre-flight made nothing.
    assert!(names(into.path()).is_empty());

    let runs = RunStore::new(temp.path().join("jobs"));
    let workspace_id = workspace.id().unwrap().to_string();
    let mut recorder = runs
        .begin(&workspace_id, &folder("Site"), &planned)
        .unwrap();
    let run_id = recorder.id().to_string();
    let ran = run(&support::manager(), planned).await;
    for event in &ran.events {
        recorder.record(event).unwrap();
    }

    for (id, name, bytes) in [
        ("Site/r1.yaml", "r1", &bundles[0]),
        ("Site/r2.yaml", "r2", &bundles[1]),
    ] {
        assert_eq!(state(&ran.report, id), HostState::Done, "{id}");
        assert_eq!(
            ran.states[&HostId::new(id)],
            [
                HostState::Waiting,
                HostState::Connecting,
                HostState::Running,
                HostState::Done
            ]
        );
        let saved = into.path().join(name).join(format!("{name}-tech.tgz"));
        assert!(fs::read(&saved).unwrap() == *bytes, "{id} byte for byte");
        // Only the file: no `.part` is left beside it.
        assert_eq!(names(&into.path().join(name)), [format!("{name}-tech.tgz")]);
        let host = result(&ran.report, id);
        assert_eq!(host.bytes, Some(bytes.len() as u64));
        let fetched = host.fetched.as_ref().expect("what was fetched");
        assert_eq!(Path::new(&fetched.path), saved);
        assert_eq!(fetched.size, bytes.len() as u64);
        let hashes = fetched.hashes.as_ref().unwrap();
        assert_eq!(hashes.md5, hex(&md5::compute(bytes).0));
        assert_eq!(hashes.sha256, hex(&sha2::Sha256::digest(bytes)));
    }
    assert!(ran.report.file.is_none());

    // The kept run has the same: where, how big, the checksums.
    let stored = runs.run(&workspace_id, &run_id).unwrap();
    assert!(stored.ended());
    assert_eq!(stored.step, step);
    let kept = stored.host(&HostId::new("Site/r2.yaml")).unwrap();
    assert_eq!(kept.state, HostState::Done);
    assert_eq!(kept.bytes, Some(40_000));
    assert_eq!(kept.destination.as_deref(), Some("/flash/r2-tech.tgz"));
    let fetched = kept.fetched.as_ref().unwrap();
    assert_eq!(fetched.size, 40_000);
    assert_eq!(
        fetched.hashes.as_ref().unwrap().sha256,
        hex(&sha2::Sha256::digest(&bundles[1]))
    );

    // Run again plans the same step, and so does the job saved from it (#686).
    let profiles = Profiles::new(&store, &workspace);
    let again = job::plan_again(&workspace, &profiles, &stored).unwrap();
    assert_eq!(again.step, step);
    workspace
        .save_job(
            None,
            &SavedJob {
                name: "Tech support".into(),
                step: step.clone(),
                target: folder("Site"),
                ignored_answers: Vec::new(),
                settings: Default::default(),
            },
        )
        .unwrap();
    // Allowed on this computer as the question shows it.
    let approvals = Approvals::in_data_folder(temp.path());
    let asked = job::file_job_question(&workspace, &approvals, "Tech support").unwrap();
    approvals
        .approve_file_job(&workspace, "Tech support", &asked.digest)
        .unwrap();
    let profiles = Profiles::new(&store, &workspace).with_approvals(approvals);
    let (target, saved) = job::plan_saved(&workspace, &profiles, "Tech support").unwrap();
    assert_eq!((target, saved.step), (folder("Site"), step));
}

#[tokio::test]
async fn a_host_without_the_file_fails_with_the_device_message_and_the_others_go_on() {
    let temp = TempDir::new().unwrap();
    let into = TempDir::new().unwrap();
    let (has, has_remote) = sftp_server().await;
    let (lacks, _lacks_remote) = sftp_server().await;
    fs::write(has_remote.path().join("crash.txt"), b"core dump").unwrap();
    let workspace = workspace(
        &temp,
        &[
            ("has.yaml", host(&has, "")),
            ("lacks.yaml", host(&lacks, "")),
        ],
    );
    let store = store(&workspace);
    let planned = plan(
        &workspace,
        &store,
        &folder(""),
        &fetch("/crash.txt", into.path(), false),
    );
    let ran = run(&support::manager(), planned).await;
    assert_eq!(state(&ran.report, "has.yaml"), HostState::Done);
    let reason = failure(&ran.report, "lacks.yaml");
    assert!(
        reason.to_lowercase().contains("no such file")
            || reason.to_lowercase().contains("not found"),
        "the device's own message: {reason}"
    );
    assert!(result(&ran.report, "lacks.yaml").fetched.is_none());
    assert_eq!(
        fs::read(into.path().join("has/crash.txt")).unwrap(),
        b"core dump"
    );
    // No empty folder is left for the host that had nothing.
    assert_eq!(names(into.path()), ["has"]);
}

#[tokio::test]
async fn a_file_already_there_is_never_replaced_it_gets_a_numbered_name_unless_overwrite_is_chosen()
{
    let temp = TempDir::new().unwrap();
    let into = TempDir::new().unwrap();
    let (server, remote) = sftp_server().await;
    fs::write(remote.path().join("tech.tgz"), b"first").unwrap();
    let workspace = workspace(&temp, &[("r1.yaml", host(&server, ""))]);
    let store = store(&workspace);
    let manager = support::manager();
    let step = fetch("/tech.tgz", into.path(), false);

    let first = run(&manager, plan(&workspace, &store, &folder(""), &step)).await;
    assert_eq!(state(&first.report, "r1.yaml"), HostState::Done);
    fs::write(remote.path().join("tech.tgz"), b"second").unwrap();
    let second = run(&manager, plan(&workspace, &store, &folder(""), &step)).await;
    assert_eq!(state(&second.report, "r1.yaml"), HostState::Done);
    let third = run(&manager, plan(&workspace, &store, &folder(""), &step)).await;
    assert_eq!(state(&third.report, "r1.yaml"), HostState::Done);
    let dir = into.path().join("r1");
    assert_eq!(names(&dir), ["tech (2).tgz", "tech (3).tgz", "tech.tgz"]);
    assert_eq!(fs::read(dir.join("tech.tgz")).unwrap(), b"first");
    assert_eq!(fs::read(dir.join("tech (2).tgz")).unwrap(), b"second");
    let output = &result(&second.report, "r1.yaml").output;
    assert!(
        output.contains("already in") && output.contains("tech (2).tgz"),
        "{output}"
    );
    let fetched = result(&second.report, "r1.yaml").fetched.clone().unwrap();
    assert!(fetched.path.ends_with("tech (2).tgz"), "{}", fetched.path);

    // What a device gave is this user's alone, and so is what holds it.
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = |path: &Path| fs::metadata(path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode(&dir), 0o700);
        assert_eq!(mode(&dir.join("tech.tgz")), 0o600);
        fs::set_permissions(dir.join("tech.tgz"), fs::Permissions::from_mode(0o640)).unwrap();
    }

    // Overwrite replaces the file at its own name.
    let replaced = run(
        &manager,
        plan(
            &workspace,
            &store,
            &folder(""),
            &fetch("/tech.tgz", into.path(), true),
        ),
    )
    .await;
    assert_eq!(state(&replaced.report, "r1.yaml"), HostState::Done);
    assert_eq!(fs::read(dir.join("tech.tgz")).unwrap(), b"second");
    assert_eq!(names(&dir).len(), 3);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = |name: &str| dir.join(name).metadata().unwrap().permissions().mode() & 0o777;
        // The one replaced keeps its permissions; a new one is private here
        // too.
        assert_eq!(mode("tech.tgz"), 0o640);
        fs::remove_file(dir.join("tech.tgz")).unwrap();
        let step = fetch("/tech.tgz", into.path(), true);
        let new = run(&manager, plan(&workspace, &store, &folder(""), &step)).await;
        assert_eq!(state(&new.report, "r1.yaml"), HostState::Done);
        assert_eq!(mode("tech.tgz"), 0o600);
    }
}

#[tokio::test]
async fn hosts_with_the_same_name_ignoring_case_get_folders_of_their_own() {
    let temp = TempDir::new().unwrap();
    let into = TempDir::new().unwrap();
    let (one, one_remote) = sftp_server().await;
    let (other, other_remote) = sftp_server().await;
    fs::write(one_remote.path().join("tech.tgz"), b"from lower").unwrap();
    fs::write(other_remote.path().join("tech.tgz"), b"from upper").unwrap();
    let workspace = workspace(
        &temp,
        &[
            ("A/edge.yaml", host(&one, "")),
            ("B/EDGE.yaml", host(&other, "")),
        ],
    );
    let store = store(&workspace);
    let planned = plan(
        &workspace,
        &store,
        &folder(""),
        &fetch("/tech.tgz", into.path(), false),
    );
    let ran = run(&support::manager(), planned).await;
    assert_eq!(state(&ran.report, "A/edge.yaml"), HostState::Done);
    assert_eq!(state(&ran.report, "B/EDGE.yaml"), HostState::Done);
    let dirs = names(into.path());
    assert_eq!(dirs.len(), 2, "{dirs:?}");
    let mut contents: Vec<Vec<u8>> = dirs
        .iter()
        .map(|dir| fs::read(into.path().join(dir).join("tech.tgz")).unwrap())
        .collect();
    contents.sort();
    assert_eq!(contents, [b"from lower".to_vec(), b"from upper".to_vec()]);
}

#[test]
fn a_host_name_becomes_one_safe_folder_name() {
    for (given, safe) in [
        ("core-1", "core-1"),
        ("..", "host"),
        (".", "host"),
        ("", "host"),
        ("../etc", "_.._etc"),
        (".ssh", "_.ssh"),
        ("a/b", "a_b"),
        ("a\\b", "a_b"),
        ("C:\\x", "C__x"),
        ("\\\\server\\share", "__server_share"),
        ("CON", "_CON"),
        ("nul.txt", "_nul.txt"),
        ("com1", "_com1"),
        ("lpt9", "_lpt9"),
        // The one reserved-name rule (#359): COM0, LPT0 and the
        // superscript digits are Windows devices too.
        ("COM0", "_COM0"),
        ("lpt0.log", "_lpt0.log"),
        ("COM\u{b2}", "_COM\u{b2}"),
        ("COM10", "COM10"),
        ("edge.", "edge"),
        ("edge. . ", "edge"),
        ("  edge  ", "edge"),
        ("what?*", "what__"),
        ("bell\u{7}", "bell_"),
    ] {
        assert_eq!(job::fetch_folder_name(given), safe, "{given:?}");
    }
}

#[tokio::test]
async fn nothing_is_written_once_the_folder_leads_elsewhere_than_when_planned() {
    let temp = TempDir::new().unwrap();
    let elsewhere = TempDir::new().unwrap();
    let (server, remote) = sftp_server().await;
    fs::write(remote.path().join("tech.tgz"), b"through").unwrap();
    let into = temp.path().join("bundles");
    let workspace = workspace(&temp, &[("r1.yaml", host(&server, ""))]);
    let store = store(&workspace);
    let step = fetch("/tech.tgz", &into, true);
    let planned = plan(&workspace, &store, &folder(""), &step);
    link_folder(&into, elsewhere.path());
    let ran = run(&support::manager(), planned).await;
    let reason = failure(&ran.report, "r1.yaml");
    assert!(reason.contains("leads to another place"), "{reason}");
    assert!(names(elsewhere.path()).is_empty(), "written elsewhere");
}

#[tokio::test]
async fn nothing_is_written_through_a_link_in_place_of_a_host_folder() {
    let temp = TempDir::new().unwrap();
    let into = TempDir::new().unwrap();
    let elsewhere = TempDir::new().unwrap();
    let (linked, linked_remote) = sftp_server().await;
    let (plain, plain_remote) = sftp_server().await;
    fs::write(linked_remote.path().join("tech.tgz"), b"through").unwrap();
    fs::write(plain_remote.path().join("tech.tgz"), b"direct").unwrap();
    link_folder(&into.path().join("linked"), elsewhere.path());
    let workspace = workspace(
        &temp,
        &[
            ("linked.yaml", host(&linked, "")),
            ("plain.yaml", host(&plain, "")),
        ],
    );
    let store = store(&workspace);
    let planned = plan(
        &workspace,
        &store,
        &folder(""),
        &fetch("/tech.tgz", into.path(), true),
    );
    let ran = run(&support::manager(), planned).await;
    let reason = failure(&ran.report, "linked.yaml");
    assert!(reason.contains("is a link"), "{reason}");
    assert!(
        names(elsewhere.path()).is_empty(),
        "written through the link"
    );
    assert_eq!(state(&ran.report, "plain.yaml"), HostState::Done);
    assert_eq!(
        fs::read(into.path().join("plain/tech.tgz")).unwrap(),
        b"direct"
    );
}

#[tokio::test]
async fn a_device_that_offers_only_scp_is_fetched_from_over_scp() {
    let temp = TempDir::new().unwrap();
    let into = TempDir::new().unwrap();
    let server = TestSshServer::start().await;
    let remote = TempDir::new().unwrap();
    server.serve_scp(remote.path());
    server.close_sftp_and_hang_up();
    let bytes = content(7, 120_000);
    fs::write(remote.path().join("tech.tgz"), &bytes).unwrap();
    let workspace = workspace(&temp, &[("scp.yaml", host(&server, ""))]);
    let store = store(&workspace);
    let ran = run(
        &support::manager(),
        plan(
            &workspace,
            &store,
            &folder(""),
            &fetch("/tech.tgz", into.path(), false),
        ),
    )
    .await;
    assert_eq!(state(&ran.report, "scp.yaml"), HostState::Done);
    assert!(result(&ran.report, "scp.yaml").output.contains("over SCP"));
    assert!(fs::read(into.path().join("scp/tech.tgz")).unwrap() == bytes);
    let fetched = result(&ran.report, "scp.yaml").fetched.clone().unwrap();
    assert_eq!(
        fetched.hashes.unwrap().sha256,
        hex(&sha2::Sha256::digest(&bytes))
    );
}

#[tokio::test]
async fn pre_flight_skips_hosts_over_telnet_and_names_a_path_that_names_no_file() {
    let temp = TempDir::new().unwrap();
    let into = TempDir::new().unwrap();
    let (server, _remote) = sftp_server().await;
    let workspace = workspace(
        &temp,
        &[
            ("ok.yaml", host(&server, "")),
            ("telnet.yaml", host(&server, "protocol: telnet\n")),
            ("prod.yaml", host(&server, "environment: production\n")),
        ],
    );
    let store = store(&workspace);
    let planned = plan(
        &workspace,
        &store,
        &folder(""),
        &fetch("/crash.txt", into.path(), false),
    );
    assert_eq!(planned.hosts.len(), 2);
    assert_eq!(planned.skipped.len(), 1);
    assert!(matches!(
        planned.skipped[0].reason,
        SkipReason::NotSsh { .. }
    ));
    // As every file job: a production host is confirmed before the start.
    assert_eq!(planned.production, [HostId::new("prod.yaml")]);

    // A path ending in a separator names no file: every host is skipped.
    let nameless = plan(
        &workspace,
        &store,
        &folder(""),
        &fetch("/flash/", into.path(), false),
    );
    assert!(nameless.hosts.is_empty());
    assert!(nameless
        .skipped
        .iter()
        .any(|host| matches!(host.reason, SkipReason::NoFetchFile { .. })));

    // A variable a host has no value for skips that host.
    let variable = plan(
        &workspace,
        &store,
        &folder(""),
        &fetch("/{{site}}.txt", into.path(), false),
    );
    assert!(variable.hosts.is_empty());
    assert!(variable
        .skipped
        .iter()
        .any(|host| matches!(host.reason, SkipReason::DestinationVariables { .. })));

    for step in [
        fetch("  ", into.path(), false),
        JobStep::FetchFile {
            path: "/x".into(),
            folder: " ".into(),
            overwrite: false,
        },
    ] {
        let error = job::plan(
            &workspace,
            &Profiles::new(&store, &workspace),
            &folder(""),
            &step,
        )
        .unwrap_err();
        assert!(
            matches!(
                error,
                PlanError::NoFetchPath | PlanError::LocalFolder { .. }
            ),
            "{error:?}"
        );
    }
    let file = into.path().join("a-file");
    fs::write(&file, b"x").unwrap();
    let error = job::plan(
        &workspace,
        &Profiles::new(&store, &workspace),
        &folder(""),
        &fetch("/x", &file, false),
    )
    .unwrap_err();
    assert!(matches!(error, PlanError::LocalFolder { .. }), "{error:?}");
}

#[tokio::test]
async fn two_jobs_fetching_into_one_folder_at_once_never_replace_each_others_file() {
    let into = TempDir::new().unwrap();
    let manager = support::manager();
    let mut jobs = Vec::new();
    let mut keep = Vec::new();
    for (index, bytes) in [content(11, 400_000), content(12, 400_000)]
        .into_iter()
        .enumerate()
    {
        let temp = TempDir::new().unwrap();
        let (server, remote) = sftp_server().await;
        fs::write(remote.path().join("tech.tgz"), &bytes).unwrap();
        // The same host name in both: the same folder in the one folder.
        let workspace = workspace(&temp, &[("r1.yaml", host(&server, ""))]);
        let store = store(&workspace);
        let planned = plan(
            &workspace,
            &store,
            &folder(""),
            &fetch("/tech.tgz", into.path(), false),
        );
        let options = options(&planned);
        jobs.push((bytes, job::start(&manager, planned, options).unwrap()));
        keep.push((temp, server, remote, index));
    }
    let mut got = Vec::new();
    for (bytes, started) in jobs {
        let ran = follow(started).await;
        assert_eq!(state(&ran.report, "r1.yaml"), HostState::Done);
        got.push((
            bytes,
            result(&ran.report, "r1.yaml").fetched.clone().unwrap().path,
        ));
    }
    assert_ne!(got[0].1, got[1].1, "both jobs took one name");
    for (bytes, path) in &got {
        assert!(fs::read(path).unwrap() == *bytes, "{path} was replaced");
    }
    assert_eq!(names(&into.path().join("r1")), ["tech (2).tgz", "tech.tgz"]);
}

/// A fetch into `into` of a file held back half way, with `meanwhile` done
/// to its name before the rest comes, or before it is cancelled.
async fn fetch_with(into: &TempDir, meanwhile: impl FnOnce(&Path), cancel: bool) -> Ran {
    let temp = TempDir::new().unwrap();
    let (server, remote) = sftp_server().await;
    fs::write(remote.path().join("tech.tgz"), content(13, 2_000_000)).unwrap();
    server.sftp_quirks().hold_from(1_000_000);
    let workspace = workspace(&temp, &[("r1.yaml", host(&server, ""))]);
    let store = store(&workspace);
    let planned = plan(
        &workspace,
        &store,
        &folder(""),
        &fetch("/tech.tgz", into.path(), false),
    );
    let options = options(&planned);
    let manager = support::manager();
    let started = job::start(&manager, planned, options).unwrap();
    let dir = into.path().join("r1");
    let taken = dir.join("tech.tgz");
    // The part beside it: the download is under way.
    tokio::time::timeout(WAIT, async {
        while !dir.exists() || names(&dir).len() < 2 {
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("the download did not begin");
    meanwhile(&taken);
    if cancel {
        started.cancel();
    } else {
        server.sftp_quirks().release();
    }
    follow(started).await
}

fn put_there(taken: &Path) {
    fs::write(taken, b"someone else's").unwrap();
}

#[tokio::test]
async fn a_share_that_changes_the_time_of_the_name_taken_costs_nothing() {
    let into = TempDir::new().unwrap();
    let an_hour_ago = std::time::SystemTime::now() - std::time::Duration::from_secs(3600);
    let change_time = |taken: &Path| {
        let file = fs::OpenOptions::new().write(true).open(taken).unwrap();
        file.set_modified(an_hour_ago).unwrap();
    };
    let ran = fetch_with(&into, change_time, false).await;
    assert_eq!(state(&ran.report, "r1.yaml"), HostState::Done);
    let dir = into.path().join("r1");
    assert_eq!(names(&dir), ["tech.tgz"]);
    assert!(fs::read(dir.join("tech.tgz")).unwrap() == content(13, 2_000_000));
}

#[tokio::test]
async fn a_file_put_at_the_name_while_a_fetch_runs_stays() {
    let into = TempDir::new().unwrap();
    let ran = fetch_with(&into, put_there, false).await;
    assert_eq!(state(&ran.report, "r1.yaml"), HostState::Done);
    let dir = into.path().join("r1");
    assert_eq!(names(&dir), ["tech (2).tgz", "tech.tgz"]);
    assert_eq!(fs::read(dir.join("tech.tgz")).unwrap(), b"someone else's");
    assert!(fs::read(dir.join("tech (2).tgz")).unwrap() == content(13, 2_000_000));
    // What the run keeps is about the file that was fetched.
    let result = result(&ran.report, "r1.yaml");
    let fetched = result.fetched.clone().unwrap();
    assert!(fetched.path.ends_with("tech (2).tgz"), "{}", fetched.path);
    assert!(
        fetched.hashes.is_some() && result.output.contains("meanwhile, and it stays"),
        "{}",
        result.output
    );
}

#[tokio::test]
async fn a_cancelled_fetch_leaves_a_file_that_was_put_at_its_name() {
    let into = TempDir::new().unwrap();
    let ran = fetch_with(&into, put_there, true).await;
    assert_eq!(state(&ran.report, "r1.yaml"), HostState::Cancelled);
    let dir = into.path().join("r1");
    assert_eq!(names(&dir), ["tech.tgz"]);
    assert_eq!(fs::read(dir.join("tech.tgz")).unwrap(), b"someone else's");
}

#[tokio::test]
async fn a_device_that_sends_more_than_it_announced_fails_the_host_and_leaves_no_file() {
    let temp = TempDir::new().unwrap();
    let into = TempDir::new().unwrap();
    let (server, remote) = sftp_server().await;
    fs::write(remote.path().join("tech.tgz"), content(5, 2_000_000)).unwrap();
    server.sftp_quirks().understate_sizes(1_000_000);
    let workspace = workspace(&temp, &[("liar.yaml", host(&server, ""))]);
    let store = store(&workspace);
    let ran = run(
        &support::manager(),
        plan(
            &workspace,
            &store,
            &folder(""),
            &fetch("/tech.tgz", into.path(), false),
        ),
    )
    .await;
    let reason = failure(&ran.report, "liar.yaml");
    assert!(
        reason.contains("announced") && reason.contains("arrived"),
        "{reason}"
    );
    // Stopped at once: not the whole file counted.
    assert!(!reason.contains("2000000 bytes arrived"), "{reason}");
    assert!(names(into.path()).is_empty(), "{:?}", names(into.path()));
}

#[tokio::test]
async fn a_fetch_reaches_a_device_through_its_jump_host() {
    let temp = TempDir::new().unwrap();
    let into = TempDir::new().unwrap();
    let bastion = TestSshServer::start().await;
    let (server, remote) = sftp_server().await;
    fs::write(remote.path().join("tech.tgz"), b"behind the bastion").unwrap();
    let workspace = workspace(
        &temp,
        &[
            ("bastion.yaml", host(&bastion, "")),
            ("Site/_folder.yaml", "jump_host: bastion.yaml\n".into()),
            ("Site/edge1.yaml", host(&server, "")),
        ],
    );
    let store = store(&workspace);
    let planned = plan(
        &workspace,
        &store,
        &folder("Site"),
        &fetch("/tech.tgz", into.path(), false),
    );
    let ran = run(&support::manager(), planned).await;
    assert_eq!(state(&ran.report, "Site/edge1.yaml"), HostState::Done);
    assert_eq!(
        fs::read(into.path().join("edge1/tech.tgz")).unwrap(),
        b"behind the bastion"
    );
    assert!(bastion.forwarded() >= 1, "not through the bastion");
}

#[tokio::test]
async fn a_host_variable_with_dots_and_slashes_cannot_take_the_file_out_of_the_host_folder() {
    let temp = TempDir::new().unwrap();
    let base = TempDir::new().unwrap();
    let into = base.path().join("into");
    let (server, remote) = sftp_server().await;
    fs::create_dir(remote.path().join("flash")).unwrap();
    fs::write(remote.path().join("tech.tgz"), b"bundle").unwrap();
    let workspace = workspace(
        &temp,
        &[("r1.yaml", host(&server, "custom:\n  where: ../tech.tgz\n"))],
    );
    let store = store(&workspace);
    let ran = run(
        &support::manager(),
        plan(
            &workspace,
            &store,
            &folder(""),
            &fetch("/flash/{{custom.where}}", &into, false),
        ),
    )
    .await;
    assert_eq!(state(&ran.report, "r1.yaml"), HostState::Done);
    assert_eq!(names(base.path()), ["into"]);
    assert_eq!(names(&into), ["r1"]);
    assert_eq!(names(&into.join("r1")), ["tech.tgz"]);
}
