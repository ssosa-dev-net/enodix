//! The free space a file job looks at before it sends anything (#686): the
//! check of every device first (`job::check_space`), which sends nothing
//! and says of each host whether the file fits, does not, or cannot be told;
//! and the job's own look at each host just before its file goes.

mod support;

use std::collections::BTreeMap;
use std::fs;
use std::path::PathBuf;

use enodix_core::approvals::Approvals;
use enodix_core::job::{
    self, HostSpace, HostState, JobOptions, JobPlan, JobStep, SpaceEvent, SpaceReading, StartError,
};
use enodix_core::platform;
use enodix_core::workspace::HostId;
use support::jobs::{folder, host, run, Lab};
use support::{TestSshServer, WAIT};
use tempfile::TempDir;

const SIZE: usize = 200_000;

/// The step that sends `file` to `destination`.
fn send(file: &str, destination: &str, overwrite: bool) -> JobStep {
    JobStep::SendFile {
        file: file.into(),
        destination: destination.into(),
        overwrite,
    }
}

/// A file of [`SIZE`] bytes called `image.bin`, outside the workspace.
fn image(lab: &Lab) -> String {
    let path: PathBuf = lab.folder("local").join("image.bin");
    fs::write(&path, vec![7u8; SIZE]).unwrap();
    path.to_string_lossy().into_owned()
}

/// A device that offers only SCP and answers `dir flash:` with `free` bytes
/// free (and `listed`, lines of files), as IOS does.
async fn ios(free: usize, listed: &str) -> (TestSshServer, TempDir) {
    let server = TestSshServer::start().await;
    let remote = TempDir::new().unwrap();
    server.serve_scp(remote.path());
    server.answer_command("dir flash:", &dir(free, listed));
    (server, remote)
}

fn dir(free: usize, listed: &str) -> String {
    let body = if listed.is_empty() {
        "No files in directory\r\n".to_string()
    } else {
        format!("{listed}\r\n")
    };
    format!("Directory of flash:/\r\n\r\n{body}\r\n99999999 bytes total ({free} bytes free)\r\n")
}

/// A device with SFTP that says `space` is free (nothing, if `None`).
async fn sftp(space: Option<u64>) -> (TestSshServer, TempDir) {
    let server = TestSshServer::start().await;
    let remote = TempDir::new().unwrap();
    server.serve_sftp(remote.path());
    if let Some(free) = space {
        server.sftp_quirks().report_space(free, 99_999_999);
    }
    (server, remote)
}

fn options(plan: &JobPlan) -> JobOptions {
    support::jobs::approved(plan)
}

/// The check of `plan` followed to its end: what it says of each host last.
async fn checked(plan: &JobPlan, options: &JobOptions) -> BTreeMap<String, HostSpace> {
    let mut check = job::check_space(&support::manager(), plan, options).unwrap();
    let mut said = BTreeMap::new();
    tokio::time::timeout(WAIT, async {
        while let Some(event) = check.next().await {
            match event {
                SpaceEvent::Host { host, space } => {
                    said.insert(host.as_str().to_string(), space);
                }
                SpaceEvent::WaitsFor { .. } => {}
                SpaceEvent::Finished => break,
            }
        }
    })
    .await
    .expect("the check ends in time");
    assert!(check.next().await.is_none(), "nothing after its end");
    assert!(said.values().all(HostSpace::is_final), "{said:?}");
    said
}

fn commands(server: &TestSshServer) -> Vec<String> {
    (server.exec_commands().iter())
        .map(|line| String::from_utf8_lossy(line).into_owned())
        .collect()
}

#[tokio::test]
async fn every_device_is_asked_before_anything_is_sent_and_the_plan_still_starts() {
    let (roomy, roomy_files) = ios(1_000_000, "").await;
    let (full, full_files) = ios(1_000, "").await;
    let (linux, linux_files) = sftp(Some(5_000_000)).await;
    let (tight, _tight_files) = sftp(Some(10)).await;
    let (silent, _silent_files) = sftp(None).await;
    let lab = Lab::new(&[
        ("full.yaml", host(&full, "ios", "")),
        ("linux.yaml", host(&linux, "frr", "")),
        ("roomy.yaml", host(&roomy, "ios", "")),
        ("silent.yaml", host(&silent, "frr", "")),
        ("tight.yaml", host(&tight, "frr", "")),
    ]);
    let file = image(&lab);
    // FRR's machine has the folder `/`; IOS its own.
    for (id, destination) in [("roomy.yaml", "flash:"), ("linux.yaml", "/")] {
        let plan = lab.plan(
            &job::JobTarget::Hosts {
                ids: vec![HostId::new(id)],
            },
            &send(&file, destination, true),
        );
        let said = checked(&plan, &options(&plan)).await;
        assert!(
            matches!(said[id], HostSpace::Enough { free } if free >= 1_000_000),
            "{said:?}"
        );
    }
    assert_eq!(fs::read_dir(roomy_files.path()).unwrap().count(), 0);
    assert_eq!(fs::read_dir(linux_files.path()).unwrap().count(), 0);

    let ask = |ids: &[&str], destination: &str| {
        lab.plan(
            &job::JobTarget::Hosts {
                ids: ids.iter().map(|id| HostId::new(*id)).collect(),
            },
            &send(&file, destination, true),
        )
    };
    let plan = ask(&["full.yaml", "roomy.yaml"], "flash:");
    let said = checked(&plan, &options(&plan)).await;
    assert_eq!(
        said["full.yaml"],
        HostSpace::Short {
            free: 1_000,
            needed: SIZE as u64
        }
    );
    assert_eq!(said["roomy.yaml"], HostSpace::Enough { free: 1_000_000 });
    assert_eq!(fs::read_dir(full_files.path()).unwrap().count(), 0);
    assert!(
        commands(&full).iter().all(|line| line == "dir flash:"),
        "{:?}",
        commands(&full)
    );

    let sftp_hosts = ask(&["silent.yaml", "tight.yaml"], "/");
    let said = checked(&sftp_hosts, &options(&sftp_hosts)).await;
    assert_eq!(
        said["tight.yaml"],
        HostSpace::Short {
            free: 10,
            needed: SIZE as u64
        }
    );
    match &said["silent.yaml"] {
        HostSpace::Unknown { reason } => {
            assert_eq!(reason, "the platform frr has no free space command")
        }
        other => panic!("nothing is guessed: {other:?}"),
    }

    // The plan that was checked starts: the full device gets nothing.
    let started = options(&plan);
    let ran = run(&support::manager(), plan, started, WAIT).await;
    assert_eq!(*ran.state("roomy.yaml"), HostState::Done);
    assert_eq!(
        ran.failure("full.yaml"),
        "the device has 1000 bytes free in flash: and the file is 200000 bytes: it would not fit. Nothing was sent"
    );
    assert_eq!(fs::read_dir(full_files.path()).unwrap().count(), 0);
}

#[tokio::test]
async fn a_short_device_gets_the_file_when_the_user_says_so() {
    let (full, files) = ios(1_000, "").await;
    let (tight, tight_files) = sftp(Some(10)).await;
    let lab = Lab::new(&[
        ("Scp/full.yaml", host(&full, "ios", "")),
        ("Sftp/tight.yaml", host(&tight, "ios", "")),
    ]);
    let file = image(&lab);
    // Over SFTP into `/`: the server's own disk has no `flash:` on Windows.
    for (site, name, destination, files) in [
        ("Scp", "Scp/full.yaml", "flash:", &files),
        ("Sftp", "Sftp/tight.yaml", "/", &tight_files),
    ] {
        let plan = lab.plan(&folder(site), &send(&file, destination, true));
        let options = JobOptions {
            ignore_space: true,
            ..options(&plan)
        };
        let ran = run(&support::manager(), plan, options, WAIT).await;
        assert_eq!(*ran.state(name), HostState::Done);
        assert_eq!(fs::read_dir(files.path()).unwrap().count(), 1, "{name}");
    }
}

#[tokio::test]
async fn a_device_that_cannot_say_is_sent_the_file_and_the_output_says_so() {
    let server = TestSshServer::start().await;
    let remote = TempDir::new().unwrap();
    server.serve_scp(remote.path());
    server.answer_command("dir flash:", "% Authorization failed.\r\n");
    let lab = Lab::new(&[("r1.yaml", host(&server, "ios", ""))]);
    let file = image(&lab);
    let plan = lab.plan(&folder(""), &send(&file, "", true));
    let said = checked(&plan, &options(&plan)).await;
    assert!(
        matches!(&said["r1.yaml"], HostSpace::Unknown { reason } if reason.contains("% Authorization failed.")),
        "{said:?}"
    );
    let options = options(&plan);
    let ran = run(&support::manager(), plan, options, WAIT).await;
    assert_eq!(*ran.state("r1.yaml"), HostState::Done);
    let output = &ran.result("r1.yaml").output;
    assert!(
        output.contains("Whether the file fits is not known: ")
            && output.contains("% Authorization failed."),
        "{output}"
    );
}

/// Its last line, which has the free space, was not read.
#[tokio::test]
async fn an_answer_that_is_too_long_says_nothing_of_the_free_space() {
    let server = TestSshServer::start().await;
    let remote = TempDir::new().unwrap();
    server.serve_scp(remote.path());
    let files = "   12  -rw-   1   Nov 25 2026 19:03:40 +00:00  a.bin\r\n".repeat(6_000);
    server.answer_command("dir flash:", &format!("99999999 bytes free\r\n{files}"));
    let lab = Lab::new(&[("r1.yaml", host(&server, "ios", ""))]);
    let file = image(&lab);
    let plan = lab.plan(&folder(""), &send(&file, "", true));
    let said = checked(&plan, &options(&plan)).await;
    assert!(
        matches!(&said["r1.yaml"], HostSpace::Unknown { reason } if reason.contains("too long")),
        "{said:?}"
    );
}

/// SCP writes over the file that is there, whose room it takes.
#[tokio::test]
async fn a_file_sent_again_needs_only_what_the_old_one_does_not_hold() {
    let listed =
        "   12  -rw-      150000   Nov 25 2026 19:03:40 +00:00  image.bin\r\n   13  -rw-      150000   Nov 25 2026 19:03:40 +00:00  other.bin";
    let (server, _files) = ios(60_000, listed).await;
    let lab = Lab::new(&[("r1.yaml", host(&server, "ios", ""))]);
    let file = image(&lab);
    let plan = lab.plan(&folder(""), &send(&file, "", true));
    let said = checked(&plan, &options(&plan)).await;
    assert_eq!(said["r1.yaml"], HostSpace::Enough { free: 60_000 });

    server.answer_command("dir flash:", &dir(40_000, listed));
    let said = checked(&plan, &options(&plan)).await;
    assert!(matches!(said["r1.yaml"], HostSpace::Short { .. }));
}

#[tokio::test]
async fn a_file_that_is_there_needs_no_room() {
    let (server, remote) = sftp(Some(10)).await;
    fs::write(remote.path().join("image.bin"), vec![7u8; SIZE]).unwrap();
    let lab = Lab::new(&[("r1.yaml", host(&server, "frr", ""))]);
    let file = image(&lab);
    let plan = lab.plan(&folder(""), &send(&file, "/", false));
    let said = checked(&plan, &options(&plan)).await;
    assert_eq!(said["r1.yaml"], HostSpace::AlreadyThere);
}

/// The workspace's own command is sent out of sight, so it runs only once
/// the definition is approved on this computer.
#[tokio::test]
async fn a_workspace_s_command_runs_only_once_approved() {
    let server = TestSshServer::start().await;
    let remote = TempDir::new().unwrap();
    server.serve_scp(remote.path());
    server.answer_command("list disk0:", "1000000 bytes free\r\n");
    let lab = Lab::new(&[
        ("r1.yaml", host(&server, "mine", "")),
        (
            "_platforms.yaml",
            "mine:\n  prompt: '#'\n  free_space_command: 'list {folder}'\n".into(),
        ),
    ]);
    let file = image(&lab);
    // A typed destination: nothing else of the definition is used.
    let mut plan = lab.plan(&folder(""), &send(&file, "disk0:", true));
    let approvals = Approvals::in_memory();
    plan.check_platforms(&approvals);
    let refusal = "the platform definition mine comes from the workspace and is not approved on this computer, so its free space command was not run";
    assert_eq!(
        plan.hosts[0].space_reading,
        Some(SpaceReading::Unavailable {
            reason: refusal.into()
        })
    );
    let with = |approvals: &Approvals| JobOptions {
        approvals: approvals.clone(),
        ..JobOptions::default()
    };
    let said = checked(&plan, &with(&approvals)).await;
    assert_eq!(
        said["r1.yaml"],
        HostSpace::Unknown {
            reason: refusal.into()
        }
    );
    assert!(commands(&server).is_empty(), "{:?}", commands(&server));

    let listed = lab.workspace.platforms();
    let mine = (listed.iter())
        .find(|listed| listed.definition.name == "mine")
        .unwrap();
    approvals.approve_platform(&mine.definition).unwrap();
    plan.check_platforms(&approvals);
    assert_eq!(
        plan.hosts[0].space_reading,
        Some(SpaceReading::Command {
            command: "list disk0:".into()
        })
    );
    let said = checked(&plan, &with(&approvals)).await;
    assert_eq!(said["r1.yaml"], HostSpace::Enough { free: 1_000_000 });
}

/// A folder made from a host's fields is never read by the device as more
/// than a folder.
#[tokio::test]
async fn a_folder_the_command_line_could_misread_is_not_asked_about() {
    let (server, _remote) = ios(1_000_000, "").await;
    let lab = Lab::new(&[(
        "r1.yaml",
        host(&server, "ios", "custom:\n  place: 'flash:/a; reload'\n"),
    )]);
    let file = image(&lab);
    let plan = lab.plan(&folder(""), &send(&file, "{{place}}", true));
    let said = checked(&plan, &options(&plan)).await;
    assert!(
        matches!(&said["r1.yaml"], HostSpace::Unknown { reason } if reason.contains("cannot be trusted with")),
        "{said:?}"
    );
    assert!(commands(&server).is_empty());
}

#[tokio::test]
async fn a_cancelled_check_ends_each_host_and_leaves_the_plan() {
    let server = TestSshServer::start().await;
    let remote = TempDir::new().unwrap();
    server.serve_scp(remote.path());
    server.answer_command("dir flash:", &dir(1_000_000, ""));
    let lab = Lab::new(&[
        ("r1.yaml", host(&server, "ios", "")),
        ("r2.yaml", host(&server, "ios", "")),
    ]);
    let file = image(&lab);
    let plan = lab.plan(&folder(""), &send(&file, "", true));
    let mut check = job::check_space(
        &support::manager(),
        &plan,
        &JobOptions {
            parallel: 1,
            ..options(&plan)
        },
    )
    .unwrap();
    check.canceller().cancel();
    let mut last = BTreeMap::new();
    tokio::time::timeout(WAIT, async {
        while let Some(event) = check.next().await {
            if let SpaceEvent::Host { host, space } = event {
                last.insert(host.as_str().to_string(), space);
            }
        }
    })
    .await
    .expect("it ends");
    assert_eq!(last["r1.yaml"], HostSpace::Cancelled);
    assert_eq!(last["r2.yaml"], HostSpace::Cancelled);
    let options = options(&plan);
    let ran = run(&support::manager(), plan, options, WAIT).await;
    assert_eq!(*ran.state("r1.yaml"), HostState::Done);
}

#[tokio::test]
async fn a_host_that_cannot_be_logged_in_to_says_so_and_other_jobs_have_no_check() {
    let (server, _remote) = ios(1_000_000, "").await;
    let (other, _files) = ios(1_000_000, "").await;
    let lab = Lab::new(&[
        ("r1.yaml", host(&server, "ios", "")),
        (
            "r2.yaml",
            host(&other, "ios", "credential_profile: wrong\n"),
        ),
        ("_snippets.yaml", "Show: show version\n".into()),
    ]);
    lab.put(support::jobs::profile("wrong", "nobody"));
    let file = image(&lab);
    let plan = lab.plan(&folder(""), &send(&file, "", true));
    let said = checked(&plan, &options(&plan)).await;
    assert_eq!(said["r1.yaml"], HostSpace::Enough { free: 1_000_000 });
    assert!(
        matches!(said["r2.yaml"], HostSpace::Failed { .. }),
        "{said:?}"
    );

    let plan = lab.plan(&folder(""), &support::jobs::snippet("Show"));
    assert_eq!(plan.hosts[0].space_reading, None);
    let refused = job::check_space(&support::manager(), &plan, &options(&plan));
    assert!(matches!(refused, Err(StartError::NothingToRun)));
}

/// The built-in command is a default of the app's, not part of the
/// definition: no approval of a changed one is asked for again, and a blank
/// one clears it.
#[test]
fn the_built_in_command_is_supplied_beside_the_definition() {
    for (name, command) in [
        ("ios", Some("dir {folder}")),
        ("nxos", Some("dir {folder}")),
        ("eos", None),
        ("junos", None),
    ] {
        let built = platform::built_in_platform(name).unwrap();
        assert_eq!(built.definition().free_space_command, None);
        assert_eq!(
            platform::free_space_command(&built.definition(), platform::PlatformSource::Changed)
                .as_deref(),
            command,
            "{name}"
        );
    }
    let lab = Lab::new(&[("_platforms.yaml", "ios:\n  free_space_command: ''\n".into())]);
    let listed = lab.workspace.platforms();
    let ios = (listed.iter())
        .find(|listed| listed.definition.name == "ios")
        .unwrap();
    assert_eq!(
        platform::free_space_command(&ios.definition, ios.source),
        None
    );
}
