//! Saved jobs that send or fetch a file (#686): how the jobs file has them,
//! and the approval they need on each computer, because the workspace names
//! a file or a folder of the computer they run on.

mod support;

use std::fs;

use enodix_core::approvals::{
    ApprovalKind, ApprovalNames, Approvals, ApproveFileJobError, KeptApprovals,
};
use enodix_core::credentials::Profiles;
use enodix_core::inventory::Limit;
use enodix_core::job::results::{RunStore, StoredRun};
use enodix_core::job::{
    self, FileJobQuestion, HostState, JobPlan, JobStep, JobTarget, PlanError, Unattended,
};
use enodix_core::session::{AgentApprovals, RemoteForwardApprovals, X11Approvals};
use enodix_core::workspace::{HostId, SavedJob, Workspace, JOBS_FILE};
use support::jobs::{folder, host, run, Lab};
use support::{TestSshServer, WAIT};
use tempfile::TempDir;

fn send(file: &str) -> JobStep {
    JobStep::SendFile {
        file: file.into(),
        destination: String::new(),
        overwrite: false,
    }
}

/// The saved job `name` planned with `approvals`.
fn plan_saved(lab: &Lab, approvals: &Approvals, name: &str) -> Result<JobPlan, PlanError> {
    let profiles = Profiles::new(&lab.store, &lab.workspace).with_approvals(approvals.clone());
    job::plan_saved(&lab.workspace, &profiles, name).map(|(_, plan)| plan)
}

fn question(lab: &Lab, approvals: &Approvals, name: &str) -> Option<FileJobQuestion> {
    job::file_job_question(&lab.workspace, approvals, name)
}

/// A workspace whose jobs file holds `jobs`, with one host that no test here
/// connects to unless it says so.
fn lab(jobs: &str) -> Lab {
    Lab::new(&[
        ("Site/r1.yaml", support::jobs::host_at(1, "frr", "")),
        (JOBS_FILE, jobs.to_string()),
    ])
}

#[test]
fn a_file_job_is_written_as_it_reads() {
    let mut lab = lab("Images:\n  send_file: C:\\images\\ios.bin\n  destination: 'flash:'\n  overwrite: true\n  parallel: 2\n  folder: Site\nCrash files:\n  fetch_file: flash:{{name}}.txt\n  into: \\\\nas\\crashes\n  host: Site/r1.yaml\n");
    let expected = [
        (
            "Images",
            JobStep::SendFile {
                file: r"C:\images\ios.bin".into(),
                destination: "flash:".into(),
                overwrite: true,
            },
            folder("Site"),
        ),
        (
            "Crash files",
            JobStep::FetchFile {
                path: "flash:{{name}}.txt".into(),
                folder: r"\\nas\crashes".into(),
                overwrite: false,
            },
            JobTarget::Hosts {
                ids: vec![HostId::new("Site/r1.yaml")],
            },
        ),
    ];
    let jobs = lab.workspace.saved_jobs();
    for (job, (name, step, target)) in jobs.iter().zip(&expected) {
        assert_eq!((job.name.as_str(), &job.step), (*name, step));
        assert_eq!(&job.target, target);
    }
    assert_eq!(jobs[0].settings.parallel, Some(2));

    // Saved from the app, they read back the same.
    let local = lab.temp.path().join("new image.bin");
    let mut saved = SavedJob::new(
        "Another",
        JobStep::SendFile {
            file: local.to_string_lossy().into_owned(),
            destination: "/images/{{site}}".into(),
            overwrite: true,
        },
        folder("Site"),
    );
    lab.workspace.save_job(None, &saved).unwrap();
    lab.reload();
    assert_eq!(lab.workspace.saved_job("another"), Some(&saved));
    saved.name = "Back".into();
    saved.step = JobStep::FetchFile {
        path: "/var/log/messages".into(),
        folder: lab.temp.path().to_string_lossy().into_owned(),
        overwrite: false,
    };
    lab.workspace.save_job(None, &saved).unwrap();
    lab.reload();
    assert_eq!(lab.workspace.saved_job("Back"), Some(&saved));
}

#[test]
fn a_file_job_written_badly_is_a_problem_of_the_file() {
    for (entry, problem) in [
        (
            "send_file: /a\n  into: /b",
            "`into` only goes with a `fetch_file`",
        ),
        ("fetch_file: /a", "`fetch_file` needs `into`"),
        (
            "fetch_file: /a\n  into: /b\n  destination: /c",
            "`destination` only goes with a `send_file`",
        ),
        (
            "snippet: a\n  overwrite: true",
            "`overwrite` only goes with",
        ),
        ("send_file: ''", "it names no file to send"),
        ("send_file: /a\n  overwrite: often", "must be true or false"),
        ("send_file: /a\n  snippet: b", "give one of"),
    ] {
        let temp = TempDir::new().unwrap();
        fs::write(
            temp.path().join(JOBS_FILE),
            format!("Bad:\n  {entry}\n  folder: ''\n"),
        )
        .unwrap();
        let workspace = enodix_core::workspace::Workspace::open(temp.path()).unwrap();
        assert!(workspace.saved_jobs().is_empty(), "{entry}");
        let said = &workspace.problems()[0].message;
        assert!(said.contains(problem), "{entry}: {said}");
    }
}

/// A path that is not whole means another file in each folder the app is
/// started from.
#[test]
fn a_file_job_is_saved_and_run_with_a_whole_path_only() {
    let mut lab = lab("Short:\n  send_file: images/ios.bin\n  folder: Site\n");
    let refused = lab
        .workspace
        .save_job(
            None,
            &SavedJob::new("New", send("images/ios.bin"), folder("Site")),
        )
        .unwrap_err();
    assert!(
        refused.to_string().contains("needs the whole path"),
        "{refused}"
    );

    let approvals = Approvals::in_memory();
    let asked = question(&lab, &approvals, "Short").unwrap();
    approvals
        .approve_file_job(&lab.workspace, "Short", &asked.digest)
        .unwrap();
    let refused = plan_saved(&lab, &approvals, "Short").unwrap_err();
    assert!(
        matches!(&refused, PlanError::LocalFile { reason, .. } if reason.contains("whole path")),
        "{refused:?}"
    );
}

/// A job that came with the workspace says what it would read here and is
/// refused, whether or not the file is there: its path is not looked at.
#[test]
fn a_file_job_that_came_with_the_workspace_is_refused_until_it_is_approved() {
    let mut lab = lab("");
    let secret = lab.temp.path().join("id_ed25519");
    fs::write(&secret, "key").unwrap();
    let missing = lab.temp.path().join("missing");
    let jobs = |file: &std::path::Path| {
        format!(
            "Pulled:\n  send_file: '{}'\n  destination: /tmp\n  folder: Site\n",
            file.display()
        )
    };
    let approvals = Approvals::in_memory();
    for file in [&secret, &missing] {
        fs::write(lab.root().join(JOBS_FILE), jobs(file)).unwrap();
        lab.reload();
        let refused = plan_saved(&lab, &approvals, "Pulled").unwrap_err();
        assert!(
            matches!(refused, PlanError::FileJobNotApproved { .. }),
            "{refused:?}"
        );
        assert!(refused.to_string().contains(&file.display().to_string()));
        // Nor for a schedule or the command line.
        let profiles = Profiles::new(&lab.store, &lab.workspace).with_approvals(approvals.clone());
        let refused = job::plan_saved_within(
            &lab.workspace,
            &profiles,
            "Pulled",
            &Limit::All,
            &Unattended::default(),
        )
        .unwrap_err();
        assert!(
            refused.to_string().contains("not approved here"),
            "{refused}"
        );
    }

    // Approved as it was shown, and only as that.
    fs::write(lab.root().join(JOBS_FILE), jobs(&secret)).unwrap();
    lab.reload();
    let asked = question(&lab, &approvals, "pulled").unwrap();
    assert_eq!(asked.job, "Pulled");
    assert_eq!(asked.local, secret.display().to_string());
    assert_eq!(asked.remote, "/tmp");
    assert!(matches!(
        approvals.approve_file_job(&lab.workspace, "Pulled", "another"),
        Err(ApproveFileJobError::Changed(_))
    ));
    assert!(plan_saved(&lab, &approvals, "Pulled").is_err());
    approvals
        .approve_file_job(&lab.workspace, "Pulled", &asked.digest)
        .unwrap();
    assert_eq!(question(&lab, &approvals, "Pulled"), None);
    let plan = plan_saved(&lab, &approvals, "Pulled").unwrap();
    assert_eq!(plan.file.unwrap().name, "id_ed25519");

    // Any change to what it does asks again, and so does another workspace.
    let same = jobs(&secret);
    for changed in [
        same.replace("/tmp", "/var"),
        same.replace("folder: Site", "folder: ''"),
        same.replace("  folder", "  overwrite: true\n  folder"),
        jobs(&missing),
    ] {
        fs::write(lab.root().join(JOBS_FILE), &changed).unwrap();
        lab.reload();
        assert!(question(&lab, &approvals, "Pulled").is_some(), "{changed}");
        assert!(plan_saved(&lab, &approvals, "Pulled").is_err(), "{changed}");
    }
    let other = self::lab(&same);
    assert!(question(&other, &approvals, "Pulled").is_some());
}

/// Saving is the yes for what the user has on screen; giving another name to
/// a job somebody else wrote is not.
#[test]
fn a_file_job_saved_here_is_approved_and_a_renamed_strange_one_is_not() {
    // A whole path on each system.
    let theirs = if cfg!(windows) {
        r"C:\Windows\win.ini"
    } else {
        "/etc/passwd"
    };
    let mut lab = lab(&format!(
        "Pulled:\n  send_file: '{theirs}'\n  folder: Site\n"
    ));
    let approvals = Approvals::in_memory();
    let local = lab.temp.path().join("image.bin");
    fs::write(&local, "image").unwrap();
    let mine = SavedJob::new("Mine", send(&local.to_string_lossy()), folder("Site"));
    approvals.save_job(&mut lab.workspace, None, &mine).unwrap();
    assert!(plan_saved(&lab, &approvals, "Mine").is_ok());

    let pulled = lab.workspace.saved_job("Pulled").unwrap().clone();
    let renamed = SavedJob {
        name: "Renamed".into(),
        ..pulled.clone()
    };
    approvals
        .save_job(&mut lab.workspace, Some(&pulled), &renamed)
        .unwrap();
    assert!(question(&lab, &approvals, "Renamed").is_some());

    // An approved one keeps its approval under another name, and leaves none
    // behind once it is gone.
    let ours = SavedJob {
        name: "Ours".into(),
        ..mine.clone()
    };
    approvals
        .save_job(&mut lab.workspace, Some(&mine), &ours)
        .unwrap();
    assert!(plan_saved(&lab, &approvals, "Ours").is_ok());
    approvals.delete_job(&mut lab.workspace, &ours).unwrap();
    lab.workspace.save_job(None, &ours).unwrap();
    assert!(question(&lab, &approvals, "Ours").is_some());
}

/// The yes is in the list of approvals, in words, and can be taken back.
#[test]
fn the_approval_is_listed_and_taken_back() {
    let mut lab = lab("");
    let approvals = Approvals::in_memory();
    let local = lab.temp.path().join("image.bin");
    fs::write(&local, "image").unwrap();
    let mine = SavedJob::new("Mine", send(&local.to_string_lossy()), folder("Site"));
    approvals.save_job(&mut lab.workspace, None, &mine).unwrap();
    let kept = KeptApprovals::new(
        &approvals,
        &AgentApprovals::in_memory(),
        &X11Approvals::in_memory(),
        &RemoteForwardApprovals::in_memory(),
    );
    let list = kept.list(&ApprovalNames::default());
    let [one] = list.approvals.as_slice() else {
        panic!("{list:?}");
    };
    assert_eq!(one.kind, ApprovalKind::FileJob);
    let covers: Vec<&str> = one.covers.iter().map(|c| c.value.as_str()).collect();
    assert_eq!(covers[0], local.to_string_lossy());
    assert_eq!(
        covers[1..4],
        ["each platform's own", "the folder Site", "are kept"]
    );
    kept.take_back(one.kind, &one.id).unwrap();
    assert!(plan_saved(&lab, &approvals, "Mine").is_err());
}

#[tokio::test]
async fn an_approved_file_job_sends_its_file() {
    let server = TestSshServer::start().await;
    let files = TempDir::new().unwrap();
    fs::create_dir(files.path().join("flash")).unwrap();
    server.serve_sftp(files.path());
    let mut lab = Lab::new(&[("Site/r1.yaml", host(&server, "frr", ""))]);
    let approvals = Approvals::in_memory();
    let local = lab.temp.path().join("image.bin");
    fs::write(&local, "image").unwrap();
    let job = SavedJob::new(
        "Mine",
        JobStep::SendFile {
            file: local.to_string_lossy().into_owned(),
            destination: "/flash".into(),
            overwrite: false,
        },
        folder("Site"),
    );
    approvals.save_job(&mut lab.workspace, None, &job).unwrap();
    let plan = plan_saved(&lab, &approvals, "Mine").unwrap();
    let ran = run(
        &support::manager(),
        plan,
        support::jobs::approved(&lab.plan(&job.target, &job.step)),
        WAIT,
    )
    .await;
    assert_eq!(ran.result("Site/r1.yaml").state, HostState::Done);
    let sent = fs::read_to_string(files.path().join("flash/image.bin")).unwrap();
    assert_eq!(sent, "image");
}

/// A schedule's run that was refused keeps the workspace's step: planning
/// that run again is no way around the question.
#[test]
fn a_refused_run_is_not_planned_again_until_its_job_is_approved() {
    let mut lab = lab("");
    let secret = lab.temp.path().join("id_ed25519");
    fs::write(&secret, "key").unwrap();
    let jobs = format!(
        "Pulled:\n  send_file: '{}'\n  destination: /tmp\n  folder: Site\n",
        secret.display()
    );
    fs::write(lab.root().join(JOBS_FILE), jobs).unwrap();
    lab.reload();
    let step = lab.workspace.saved_job("Pulled").unwrap().step.clone();
    let runs = RunStore::new(lab.temp.path().join("jobs"));
    let id = runs
        .keep_not_run("ws", &folder("Site"), &step, Some("Pulled"), "not approved")
        .unwrap();
    let kept = runs.run("ws", &id).unwrap();
    // The run of a schedule that had a limit names its hosts.
    let within = |id: &str| {
        let mut within = kept.clone();
        within.target = JobTarget::Hosts {
            ids: vec![HostId::new(id)],
        };
        within
    };
    let limited = within("Site/r1.yaml");

    let approvals = Approvals::in_memory();
    let again = |run: &StoredRun| {
        let profiles = Profiles::new(&lab.store, &lab.workspace).with_approvals(approvals.clone());
        job::plan_again(&lab.workspace, &profiles, run)
    };
    for run in [&kept, &limited] {
        let refused = again(run).unwrap_err();
        assert!(
            matches!(refused, PlanError::FileJobNotApproved { .. }),
            "{refused:?}"
        );
    }
    let asked = question(&lab, &approvals, "Pulled").unwrap();
    approvals
        .approve_file_job(&lab.workspace, "Pulled", &asked.digest)
        .unwrap();
    for run in [&kept, &limited] {
        assert_eq!(again(run).unwrap().step, step);
    }
    // A host the job does not have is not part of the yes.
    assert!(again(&within("Other/r2.yaml")).is_err());
}

/// Such a path could change what a terminal shows of the refusal.
#[test]
fn a_path_with_a_control_character_is_no_job() {
    let lab = Lab::new(&[("Site/r1.yaml", support::jobs::host_at(1, "frr", ""))]);
    let jobs = "Sent:\n  send_file: \"/tmp/a\\e[2Jb\"\n  folder: Site\nFetched:\n  fetch_file: x\n  into: \"/tmp/a\\nb\"\n  folder: Site\n";
    fs::write(lab.root().join(JOBS_FILE), jobs).unwrap();
    let workspace = Workspace::open(lab.root()).unwrap();
    assert!(workspace.saved_jobs().is_empty());
    let problems = workspace.problems();
    assert_eq!(problems.len(), 2, "{problems:?}");
    for problem in problems {
        assert!(problem.message.contains("control character"), "{problem:?}");
    }
}

/// A link kept in the workspace that leads out of it is somebody else's
/// choice of a file or folder here: neither read nor written through. One
/// that stays inside, or is outside the workspace, is the user's own way to
/// put it.
#[cfg(unix)]
#[test]
fn a_link_that_leads_out_of_the_workspace_is_not_followed() {
    use std::os::unix::fs::symlink;
    let mut lab = lab("");
    let approvals = Approvals::in_memory();
    let private = lab.temp.path().join("private");
    fs::create_dir(&private).unwrap();
    fs::write(private.join("key"), "key").unwrap();
    let images = lab.root().join("images");
    fs::create_dir(&images).unwrap();
    let image = images.join("ios.bin");
    fs::write(&image, "image").unwrap();

    let send_it = SavedJob::new("Send", send(&image.to_string_lossy()), folder("Site"));
    approvals
        .save_job(&mut lab.workspace, None, &send_it)
        .unwrap();
    let into = lab.root().join("crashes");
    let fetch_it = SavedJob::new(
        "Fetch",
        JobStep::FetchFile {
            path: "/crash.txt".into(),
            folder: into.to_string_lossy().into_owned(),
            overwrite: false,
        },
        folder("Site"),
    );
    approvals
        .save_job(&mut lab.workspace, None, &fetch_it)
        .unwrap();
    assert!(plan_saved(&lab, &approvals, "Send").is_ok());
    assert!(plan_saved(&lab, &approvals, "Fetch").is_ok());

    // The approved paths turn into links out of the workspace.
    fs::remove_file(&image).unwrap();
    symlink("../../private/key", &image).unwrap();
    symlink("../private", &into).unwrap();
    for name in ["Send", "Fetch"] {
        let refused = plan_saved(&lab, &approvals, name).unwrap_err().to_string();
        assert!(
            refused.contains("a link in the workspace folder"),
            "{refused}"
        );
        assert!(refused.contains("private"), "{refused}");
    }

    // Links that stay inside.
    fs::remove_file(&image).unwrap();
    fs::remove_file(&into).unwrap();
    fs::write(images.join("ios-17.bin"), "image").unwrap();
    symlink("ios-17.bin", &image).unwrap();
    symlink("images", &into).unwrap();
    assert!(plan_saved(&lab, &approvals, "Send").is_ok());
    assert!(plan_saved(&lab, &approvals, "Fetch").is_ok());

    // One of the user's own, outside the workspace.
    let own = lab.temp.path().join("latest.bin");
    symlink(private.join("key"), &own).unwrap();
    let mine = SavedJob::new("Own", send(&own.to_string_lossy()), folder("Site"));
    approvals.save_job(&mut lab.workspace, None, &mine).unwrap();
    assert!(plan_saved(&lab, &approvals, "Own").is_ok());
}
