//! Saved jobs: loading the jobs file of the `jobs` fixture (good entries,
//! entries whose step or target is gone, bad entries), planning a saved job,
//! and saving, renaming and deleting them on a copy.

#[path = "support/as_listed.rs"]
mod as_listed;
mod support;

use as_listed::AsListed;
use std::collections::BTreeMap;
use std::fs;

use enodix_core::credentials::{
    CredentialProfile, CredentialStore, MemoryStore, ProfileAuth, Profiles,
};
use enodix_core::job::{self, JobPlan, JobStep, JobTarget, PlanError};
use enodix_core::workspace::{
    secret_answers, EditError, HostId, SavedJob, ScriptError, Workspace, JOBS_FILE,
};
use support::workspaces::{fixture, fixture_copy, read};

fn open() -> Workspace {
    Workspace::open(fixture("jobs")).unwrap()
}

fn snippet(name: &str) -> JobStep {
    JobStep::Snippet {
        name: name.into(),
        answers: BTreeMap::new(),
        carry_on: false,
    }
}

fn folder(path: &str) -> JobTarget {
    JobTarget::Folder { path: path.into() }
}

fn job(name: &str, step: JobStep, target: JobTarget) -> SavedJob {
    SavedJob::new(name, step, target)
}

/// A store holding the profile every host of the fixture logs in with.
fn store(workspace: &Workspace) -> MemoryStore {
    let store = MemoryStore::new();
    store
        .put(
            &workspace.credential_scope(),
            &CredentialProfile {
                name: "lab".into(),
                username: "admin".into(),
                auth: ProfileAuth::Password {
                    password: "secret".into(),
                },
                enable_secret: None,
            },
        )
        .unwrap();
    store
}

/// The saved job `name` planned; its target is the saved job's.
fn plan_saved(workspace: &Workspace, name: &str) -> Result<JobPlan, PlanError> {
    let store = store(workspace);
    let (target, plan) = job::plan_saved(workspace, &Profiles::new(&store, workspace), name)?;
    assert_eq!(
        Some(&target),
        workspace.saved_job(name).map(|job| &job.target)
    );
    Ok(plan)
}

/// The hosts a plan covers, run or skipped, in target order.
fn covered(plan: &JobPlan) -> Vec<String> {
    let mut ids: Vec<String> = plan.hosts.iter().map(|h| h.id.to_string()).collect();
    ids.extend(plan.skipped.iter().map(|h| h.id.to_string()));
    ids
}

fn names(workspace: &Workspace) -> Vec<&str> {
    workspace
        .saved_jobs()
        .iter()
        .map(|job| job.name.as_str())
        .collect()
}

fn problems(workspace: &Workspace) -> Vec<String> {
    workspace
        .problems()
        .iter()
        .filter(|problem| problem.file == JOBS_FILE)
        .map(|problem| problem.message.clone())
        .collect()
}

// --- Loading ---

#[test]
fn saved_jobs_load_in_file_order_with_their_step_and_target() {
    let workspace = open();
    assert_eq!(
        names(&workspace),
        [
            "Madrid versions",
            "Core interfaces",
            "Check r1",
            "Everything",
            "Gone snippet",
            "Gone script",
            "Gone folder",
            "Gone filter",
            "Gone host",
        ]
    );
    let jobs = workspace.saved_jobs();
    assert_eq!(
        jobs[0],
        job("Madrid versions", snippet("Show version"), folder("Madrid"))
    );
    assert_eq!(
        jobs[1],
        job(
            "Core interfaces",
            JobStep::Snippet {
                name: "Interface".into(),
                answers: BTreeMap::from([("interface".into(), "Ethernet1".into())]),
                carry_on: false,
            },
            JobTarget::Filter {
                name: "Core".into()
            },
        )
    );
    assert_eq!(
        jobs[2],
        job(
            "Check r1",
            JobStep::Script {
                path: "scripts/check.py".into()
            },
            JobTarget::Hosts {
                ids: vec![HostId::new("Madrid/r1.yaml")]
            },
        )
    );
    assert_eq!(jobs[3].target, folder(""));
    assert_eq!(
        workspace.saved_job("  madrid VERSIONS ").map(|j| &j.name),
        Some(&"Madrid versions".to_string())
    );
    assert!(workspace.saved_job("Nothing").is_none());
}

#[test]
fn bad_entries_are_problems_on_the_jobs_file_and_are_left_out() {
    let workspace = open();
    assert_eq!(
        problems(&workspace),
        [
            "saved job `Just text`: expected `snippet`, `script`, `send_file` or `fetch_file`, and `folder`, `filter` or `host`",
            "saved job `No step`: missing `snippet`, `script`, `send_file` or `fetch_file`",
            "saved job `No target`: missing `folder`, `filter` or `host`",
            "saved job `Two steps`: give one of `snippet`, `script`, `send_file` or `fetch_file`, not several",
            "saved job `Two targets`: give one of `folder`, `filter` and `host`, not several",
            "saved job `Answers for a script`: `answers` only go with a `snippet`",
            "saved job `Unknown key`: unknown key `when`",
            "saved job `Bad answers`: `answers` must map variable names to values",
            "saved job `madrid VERSIONS` is defined twice",
        ]
    );
    // The rest of the workspace loads as ever.
    assert_eq!(workspace.snippets().len(), 2);
    assert_eq!(workspace.filters().len(), 1);
}

#[test]
fn a_jobs_file_that_is_not_a_mapping_is_one_problem() {
    let (_temp, root) = fixture_copy("jobs");
    fs::write(root.join(JOBS_FILE), "- just\n- a list\n").unwrap();
    let workspace = Workspace::open(&root).unwrap();
    assert!(workspace.saved_jobs().is_empty());
    assert_eq!(problems(&workspace).len(), 1);
}

// --- What is gone, and planning ---

#[test]
fn a_saved_job_whose_step_or_target_is_gone_says_so() {
    let workspace = open();
    let problem = |name: &str| {
        job::saved_job_problem(&workspace, workspace.saved_job(name).unwrap())
            .map(|error| error.to_string())
    };
    for good in [
        "Madrid versions",
        "Core interfaces",
        "Check r1",
        "Everything",
    ] {
        assert_eq!(problem(good), None, "{good}");
    }
    assert_eq!(
        problem("Gone snippet").as_deref(),
        Some("there is no snippet called Show clock")
    );
    assert!(matches!(
        job::saved_job_problem(&workspace, workspace.saved_job("Gone script").unwrap()),
        Some(PlanError::NoSuchScript(ScriptError::NotFound(_)))
    ));
    assert_eq!(
        problem("Gone folder").as_deref(),
        Some("there is no folder \"Lisbon\" in the workspace")
    );
    assert_eq!(
        problem("Gone filter").as_deref(),
        Some("there is no saved filter called Edge")
    );
    assert_eq!(
        problem("Gone host").as_deref(),
        Some("Madrid/r9.yaml is no longer in the workspace")
    );

    // Planning refuses the same way, instead of running.
    for gone in [
        "Gone snippet",
        "Gone script",
        "Gone folder",
        "Gone filter",
        "Gone host",
    ] {
        assert_eq!(
            plan_saved(&workspace, gone).unwrap_err().to_string(),
            problem(gone).unwrap()
        );
    }
    assert_eq!(
        plan_saved(&workspace, "Nothing").unwrap_err(),
        PlanError::NoSuchJob("Nothing".into())
    );
}

#[test]
fn a_saved_job_plans_its_step_on_its_target_as_the_workspace_is_now() {
    let workspace = open();

    let plan = plan_saved(&workspace, "madrid versions").unwrap();
    assert_eq!(plan.step, snippet("Show version"));
    assert_eq!(covered(&plan), ["Madrid/r1.yaml", "Madrid/r2.yaml"]);
    assert!(plan.ready(), "{plan:?}");

    // A filter target: the hosts it shows, in tree order; the kept answers
    // fill the variable.
    let plan = plan_saved(&workspace, "Core interfaces").unwrap();
    assert_eq!(covered(&plan), ["Madrid/r1.yaml", "Paris/p1.yaml"]);
    assert!(plan.ready(), "{plan:?}");

    let plan = plan_saved(&workspace, "Check r1").unwrap();
    assert_eq!(covered(&plan), ["Madrid/r1.yaml"]);
    assert_eq!(plan.hosts.len(), 1);

    // Without answers, the variable is asked for, as for any snippet job.
    let plan = plan_saved(&workspace, "Everything").unwrap();
    assert_eq!(
        covered(&plan),
        ["Madrid/r1.yaml", "Madrid/r2.yaml", "Paris/p1.yaml"]
    );
    assert_eq!(plan.missing_variables, ["interface"]);
}

#[test]
fn a_filter_target_follows_the_filter_and_must_exist() {
    let (_temp, root) = fixture_copy("jobs");
    let mut workspace = Workspace::open(&root).unwrap();
    let store = MemoryStore::new();
    let core = JobTarget::Filter {
        name: "core".into(),
    };
    let plan = |workspace: &Workspace, target: &JobTarget| {
        job::plan(
            workspace,
            &Profiles::new(&store, workspace),
            target,
            &snippet("Show version"),
        )
    };
    assert_eq!(
        covered(&plan(&workspace, &core).unwrap()),
        ["Madrid/r1.yaml", "Paris/p1.yaml"]
    );
    fs::write(
        root.join("Madrid/r2.yaml"),
        "address: 10.0.0.2\ntags: [core]\n",
    )
    .unwrap();
    assert!(workspace.refresh().unwrap());
    assert_eq!(
        covered(&plan(&workspace, &core).unwrap()),
        ["Madrid/r1.yaml", "Madrid/r2.yaml", "Paris/p1.yaml"]
    );
    assert_eq!(
        plan(
            &workspace,
            &JobTarget::Filter {
                name: "Edge".into()
            }
        )
        .unwrap_err(),
        PlanError::NoSuchFilter("Edge".into())
    );
}

// --- Saving, renaming, deleting ---

#[test]
fn a_new_saved_job_goes_after_the_others_and_reloads() {
    let (_temp, root) = fixture_copy("jobs");
    let mut workspace = Workspace::open(&root).unwrap();
    let before = workspace.revision();
    workspace
        .save_job(
            None,
            &job(
                "  Nightly  ",
                JobStep::Snippet {
                    name: " Interface ".into(),
                    answers: BTreeMap::from([("interface".into(), "Ethernet2".into())]),
                    carry_on: false,
                },
                folder("/Paris/"),
            ),
        )
        .unwrap();
    assert!(workspace.revision() > before);
    assert_eq!(
        workspace.saved_job("nightly").unwrap(),
        &job(
            "Nightly",
            JobStep::Snippet {
                name: "Interface".into(),
                answers: BTreeMap::from([("interface".into(), "Ethernet2".into())]),
                carry_on: false,
            },
            folder("Paris"),
        )
    );
    assert_eq!(names(&workspace).last(), Some(&"Nightly"));
    let text = read(&root, JOBS_FILE);
    assert!(
        text.ends_with(
            "Nightly:\n  snippet: Interface\n  answers:\n    interface: Ethernet2\n  folder: Paris\n"
        ),
        "{text}"
    );
    // Bad entries stay in the file, still problems.
    assert!(text.contains("Unknown key:"), "{text}");
    assert_eq!(problems(&workspace).len(), 9);

    workspace
        .save_job(
            None,
            &job(
                "Audit",
                JobStep::Script {
                    path: "scripts\\check.py".into(),
                },
                JobTarget::Filter {
                    name: "Core".into(),
                },
            ),
        )
        .unwrap();
    workspace
        .save_job(
            None,
            &job(
                "One",
                snippet("Show version"),
                JobTarget::Hosts {
                    ids: vec![HostId::new("Paris/p1.yaml")],
                },
            ),
        )
        .unwrap();
    workspace
        .save_job(None, &job("Root", snippet("Show version"), folder("")))
        .unwrap();
    let text = read(&root, JOBS_FILE);
    assert!(
        text.ends_with(concat!(
            "Audit:\n  script: scripts/check.py\n  filter: Core\n",
            "One:\n  snippet: Show version\n  host: Paris/p1.yaml\n",
            "Root:\n  snippet: Show version\n  folder: ''\n",
        )),
        "{text}"
    );
    // Read back as saved.
    let reopened = Workspace::open(&root).unwrap();
    assert_eq!(reopened.saved_jobs(), workspace.saved_jobs());
}

#[test]
fn a_saved_job_is_renamed_and_changed_in_place() {
    let (_temp, root) = fixture_copy("jobs");
    let mut workspace = Workspace::open(&root).unwrap();
    let listed = workspace.listed_job("madrid versions");
    workspace
        .save_job(
            Some(&listed),
            &job("Madrid check", snippet("Show version"), folder("Paris")),
        )
        .unwrap();
    assert_eq!(&names(&workspace)[..2], ["Madrid check", "Core interfaces"]);
    assert!(workspace.saved_job("Madrid versions").is_none());
    let text = read(&root, JOBS_FILE);
    assert!(
        text.contains("Madrid check:\n  snippet: Show version\n  folder: Paris\nCore interfaces:"),
        "{text}"
    );
    // A change of case only is a rename too.
    let listed = workspace.listed_job("Madrid check");
    workspace
        .save_job(
            Some(&listed),
            &job("MADRID check", snippet("Show version"), folder("Paris")),
        )
        .unwrap();
    assert_eq!(names(&workspace)[0], "MADRID check");
}

#[test]
fn saving_refuses_clashes_backups_host_lists_and_blank_names() {
    let (_temp, root) = fixture_copy("jobs");
    let mut workspace = Workspace::open(&root).unwrap();
    let original = read(&root, JOBS_FILE);
    let check = workspace.listed_job("Check r1");
    let nothing = SavedJob {
        name: "Nothing".into(),
        ..check.clone()
    };
    let refused = |workspace: &mut Workspace, shown: Option<&SavedJob>, job: SavedJob| {
        workspace.save_job(shown, &job).unwrap_err()
    };

    assert!(matches!(
        refused(
            &mut workspace,
            None,
            job("check R1", snippet("Show version"), folder("Madrid"))
        ),
        EditError::AlreadyExists(_)
    ));
    assert!(matches!(
        refused(
            &mut workspace,
            Some(&check),
            job("Everything", snippet("Show version"), folder("Madrid"))
        ),
        EditError::AlreadyExists(_)
    ));
    // An entry defined badly is never written over.
    assert!(matches!(
        refused(
            &mut workspace,
            None,
            job("unknown KEY", snippet("Show version"), folder("Madrid"))
        ),
        EditError::AlreadyExists(_)
    ));
    assert!(matches!(
        refused(
            &mut workspace,
            Some(&nothing),
            job("New", snippet("Show version"), folder("Madrid"))
        ),
        EditError::ChangedSinceShown { now: None, .. }
    ));
    for (bad, message) in [
        (
            job("Backup", JobStep::ConfigBackup, folder("Madrid")),
            "the job cannot be saved: a config backup cannot be saved as a job",
        ),
        (
            job(
                "Two",
                snippet("Show version"),
                JobTarget::Hosts {
                    ids: vec![
                        HostId::new("Madrid/r1.yaml"),
                        HostId::new("Madrid/r2.yaml"),
                    ],
                },
            ),
            "the job cannot be saved: a saved job runs on a folder, a saved filter or one host, not a list of hosts",
        ),
        (
            job(" ", snippet("Show version"), folder("Madrid")),
            "the job cannot be saved: it has no name",
        ),
        (
            job("Blank", snippet(" "), folder("Madrid")),
            "the job cannot be saved: it names no snippet",
        ),
    ] {
        assert_eq!(
            refused(&mut workspace, None, bad).to_string(),
            message
        );
    }
    assert_eq!(read(&root, JOBS_FILE), original, "no refused edit writes");
}

#[test]
fn deleting_saved_jobs_and_the_file_goes_with_the_last() {
    let (_temp, root) = fixture_copy("jobs");
    let mut workspace = Workspace::open(&root).unwrap();
    let gone = workspace.listed_job("GONE HOST");
    workspace.delete_job(&gone).unwrap();
    assert!(workspace.saved_job("Gone host").is_none());
    assert!(!read(&root, JOBS_FILE).contains("Gone host:"));
    assert!(matches!(
        workspace.delete_job(&gone),
        Err(EditError::ChangedSinceShown { now: None, .. })
    ));

    fs::remove_file(root.join(JOBS_FILE)).unwrap();
    workspace.refresh().unwrap();
    workspace
        .save_job(
            None,
            &job("Only", snippet("Show version"), folder("Madrid")),
        )
        .unwrap();
    assert_eq!(
        read(&root, JOBS_FILE),
        "Only:\n  snippet: Show version\n  folder: Madrid\n"
    );
    workspace.delete_job(&workspace.listed_job("only")).unwrap();
    assert!(!root.join(JOBS_FILE).exists());
    assert!(workspace.saved_jobs().is_empty());
}

#[test]
fn an_external_edit_of_the_jobs_file_is_picked_up_by_a_refresh() {
    let (_temp, root) = fixture_copy("jobs");
    let mut workspace = Workspace::open(&root).unwrap();
    assert!(!workspace.refresh().unwrap(), "nothing changed yet");
    fs::write(
        root.join(JOBS_FILE),
        "Pulled:\n  snippet: Show version\n  filter: Core\nBroken: {}\n",
    )
    .unwrap();
    assert!(workspace.refresh().unwrap());
    assert_eq!(names(&workspace), ["Pulled"]);
    assert_eq!(
        problems(&workspace),
        ["saved job `Broken`: missing `snippet`, `script`, `send_file` or `fetch_file`"]
    );
}

// --- Answers that look like secrets (#126) ---

/// A copy of the fixture with a snippet asking a VLAN and an enable
/// password, and a jobs file holding `jobs`.
fn with_secret_snippet(jobs: &str) -> (tempfile::TempDir, std::path::PathBuf) {
    let (temp, root) = fixture_copy("jobs");
    let snippets = read(&root, "_snippets.yaml");
    fs::write(
        root.join("_snippets.yaml"),
        format!("{snippets}Vlan: vlan {{{{vlan}}}} secret {{{{enable_password}}}}\n"),
    )
    .unwrap();
    if jobs.is_empty() {
        fs::remove_file(root.join(JOBS_FILE)).unwrap();
    } else {
        fs::write(root.join(JOBS_FILE), jobs).unwrap();
    }
    (temp, root)
}

fn answers(pairs: &[(&str, &str)]) -> BTreeMap<String, String> {
    pairs
        .iter()
        .map(|(name, answer)| (name.to_string(), answer.to_string()))
        .collect()
}

#[test]
fn which_answers_look_like_secrets_follows_the_imports_rule() {
    let step = JobStep::Snippet {
        name: "Any".into(),
        answers: answers(&[
            ("vlan", "10"),
            ("enable_password", "x"),
            ("snmp-community", "x"),
            ("api_token", "x"),
            ("Secret", "x"),
            ("interface", "Ethernet1"),
            ("keychain", "x"),
        ]),
        carry_on: false,
    };
    assert_eq!(
        secret_answers(&step),
        ["Secret", "api_token", "enable_password", "snmp-community"]
    );
    assert!(secret_answers(&JobStep::Script {
        path: "scripts/check.py".into()
    })
    .is_empty());
}

/// Saving keeps the VLAN's answer and never writes the password's: it is
/// asked at each run.
#[test]
fn a_secret_looking_answer_is_not_saved_and_is_asked_at_each_run() {
    let (_temp, root) = with_secret_snippet("");
    let mut workspace = Workspace::open(&root).unwrap();
    let step = JobStep::Snippet {
        name: "Vlan".into(),
        answers: answers(&[("vlan", "10"), ("enable_password", "hunter2")]),
        carry_on: false,
    };
    workspace
        .save_job(None, &job("Vlan ten", step, folder("Madrid")))
        .unwrap();

    let text = read(&root, JOBS_FILE);
    assert_eq!(
        text,
        "Vlan ten:\n  snippet: Vlan\n  answers:\n    vlan: '10'\n  folder: Madrid\n"
    );
    let saved = workspace.saved_job("Vlan ten").unwrap();
    assert_eq!(
        saved.step,
        JobStep::Snippet {
            name: "Vlan".into(),
            answers: answers(&[("vlan", "10")]),
            carry_on: false,
        }
    );
    assert!(saved.ignored_answers.is_empty());

    let plan = plan_saved(&workspace, "Vlan ten").unwrap();
    assert_eq!(plan.missing_variables, ["enable_password"]);
}

/// A jobs file that already holds such an answer is read as it is, never
/// rewritten: the saved job names the answer as ignored, its value is used
/// nowhere (not in the job, not in its plan), and a rename keeps it in the
/// file for the user to remove.
#[test]
fn a_secret_looking_answer_already_in_the_file_is_ignored_and_left_there() {
    let original = "Vlan twenty:\n  snippet: Vlan\n  answers:\n    vlan: '20'\n    enable_password: hunter2\n  folder: Madrid\n";
    let (_temp, root) = with_secret_snippet(original);
    let mut workspace = Workspace::open(&root).unwrap();
    assert!(
        problems(&workspace).is_empty(),
        "{:?}",
        problems(&workspace)
    );

    let saved = workspace.saved_job("Vlan twenty").unwrap();
    assert_eq!(saved.ignored_answers, ["enable_password"]);
    assert_eq!(
        saved.step,
        JobStep::Snippet {
            name: "Vlan".into(),
            answers: answers(&[("vlan", "20")]),
            carry_on: false,
        }
    );
    assert!(!format!("{saved:?}").contains("hunter2"));
    let shown = serde_json::to_string(saved).unwrap();
    assert!(
        shown.contains(r#""ignored_answers":["enable_password"]"#) && !shown.contains("hunter2"),
        "{shown}"
    );
    assert_eq!(read(&root, JOBS_FILE), original, "not rewritten on load");

    let plan = plan_saved(&workspace, "Vlan twenty").unwrap();
    assert_eq!(plan.missing_variables, ["enable_password"]);
    assert!(!format!("{plan:?}").contains("hunter2"));
    assert!(!serde_json::to_string(&plan).unwrap().contains("hunter2"));

    // A rename (as the interface sends it: the job as listed) keeps the
    // answer in the file, and the job still says it is ignored.
    let listed = workspace.saved_job("Vlan twenty").unwrap().clone();
    workspace
        .save_job(
            Some(&listed),
            &SavedJob::new("Vlan 20", listed.step.clone(), listed.target.clone()),
        )
        .unwrap();
    let text = read(&root, JOBS_FILE);
    assert!(
        text.contains("Vlan 20:") && text.contains("enable_password: hunter2"),
        "{text}"
    );
    assert_eq!(
        workspace.saved_job("Vlan 20").unwrap().ignored_answers,
        ["enable_password"]
    );
    assert_eq!(
        plan_saved(&workspace, "Vlan 20").unwrap().missing_variables,
        ["enable_password"]
    );
}

/// "Carry on after errors" (#156) is kept in the jobs file as `carry_on`,
/// written only when set; a job saved before it existed, or without the
/// key, reads as off; it only goes with a snippet.
#[test]
fn a_saved_job_keeps_carry_on_after_errors_and_old_ones_read_as_off() {
    let (_temp, root) = fixture_copy("jobs");
    let mut workspace = Workspace::open(&root).unwrap();
    let step = |carry_on| JobStep::Snippet {
        name: "Interface".into(),
        answers: BTreeMap::new(),
        carry_on,
    };
    workspace
        .save_job(None, &job("Careless", step(true), folder("Paris")))
        .unwrap();
    workspace
        .save_job(None, &job("Careful", step(false), folder("Paris")))
        .unwrap();
    let text = read(&root, JOBS_FILE);
    assert!(
        text.contains("Careless:\n  snippet: Interface\n  carry_on: true\n  folder: Paris\n"),
        "{text}"
    );
    assert!(
        text.ends_with("Careful:\n  snippet: Interface\n  folder: Paris\n"),
        "{text}"
    );

    let reloaded = Workspace::open(&root).unwrap();
    assert_eq!(reloaded.saved_job("careless").unwrap().step, step(true));
    assert_eq!(reloaded.saved_job("careful").unwrap().step, step(false));
    // Jobs of the fixture, written before the key existed.
    assert!(reloaded
        .saved_jobs()
        .iter()
        .filter(|saved| saved.name != "Careless")
        .all(|saved| !matches!(saved.step, JobStep::Snippet { carry_on: true, .. })));

    // The job planned says which rule applies to its hosts.
    let planned = plan_saved(&reloaded, "Careless").unwrap();
    assert!(matches!(
        planned.step,
        JobStep::Snippet { carry_on: true, .. }
    ));
    assert!(planned
        .hosts
        .iter()
        .all(|host| host.on_error == Some(job::ErrorRule::CarryOn)));
    let planned = plan_saved(&reloaded, "Careful").unwrap();
    assert!(planned.hosts.iter().all(|host| matches!(
        host.on_error,
        Some(job::ErrorRule::Stop { .. } | job::ErrorRule::NoPatterns)
    )));

    // A script cannot carry on; a bad value is a problem on the file.
    fs::write(
        root.join(JOBS_FILE),
        "Odd:\n  script: scripts/check.py\n  carry_on: true\n  folder: Paris\nBad:\n  snippet: Interface\n  carry_on: maybe\n  folder: Paris\nOk:\n  snippet: Interface\n  carry_on: true\n  folder: Paris\n",
    )
    .unwrap();
    let odd = Workspace::open(&root).unwrap();
    assert_eq!(names(&odd), ["Ok"]);
    let problems = problems(&odd);
    assert!(
        problems
            .iter()
            .any(|p| p.contains("`carry_on` only goes with")),
        "{problems:?}"
    );
    assert!(
        problems
            .iter()
            .any(|p| p.contains("`carry_on` must be true or false")),
        "{problems:?}"
    );
}

/// A step kept as JSON before the option existed (a kept run, a live job)
/// reads as off.
#[test]
fn a_snippet_step_without_carry_on_reads_as_off() {
    let step: JobStep =
        serde_json::from_str(r#"{"kind":"snippet","name":"Show","answers":{"a":"b"}}"#).unwrap();
    assert_eq!(
        step,
        JobStep::Snippet {
            name: "Show".into(),
            answers: BTreeMap::from([("a".into(), "b".into())]),
            carry_on: false
        }
    );
    let on: JobStep =
        serde_json::from_str(r#"{"kind":"snippet","name":"Show","carryOn":true}"#).unwrap();
    assert!(matches!(on, JobStep::Snippet { carry_on: true, .. }));
}

/// A job's own times and hosts at once (#157) are kept in the jobs file,
/// written only when set; the saved job planned carries them; an edit
/// out of range is refused.
#[test]
fn a_saved_job_keeps_its_times_and_hosts_at_once() {
    use enodix_core::job::JobSettings;
    let (_temp, root) = fixture_copy("jobs");
    let mut workspace = Workspace::open(&root).unwrap();
    let mut timed = job("Timed", snippet("Interface"), folder("Paris"));
    timed.settings = JobSettings {
        quiet_timeout: Some(120),
        command_timeout: Some(900),
        parallel: Some(3),
    };
    workspace.save_job(None, &timed).unwrap();
    let text = read(&root, JOBS_FILE);
    assert!(
        text.contains(
            "Timed:\n  snippet: Interface\n  quiet_timeout: 120\n  command_timeout: 900\n  parallel: 3\n  folder: Paris\n"
        ),
        "{text}"
    );
    let reloaded = Workspace::open(&root).unwrap();
    assert_eq!(
        reloaded.saved_job("Timed").unwrap().settings,
        timed.settings
    );
    let planned = plan_saved(&reloaded, "Timed").unwrap();
    assert_eq!(planned.settings, timed.settings);
    assert_eq!(planned.default_parallel, 3);
    assert!(planned.hosts.iter().all(|host| {
        let times = host.timeouts.unwrap();
        times.quiet.seconds == 120 && times.longest.seconds == 900
    }));

    let shown = workspace.listed_job("Timed");
    timed.settings.parallel = Some(99);
    assert!(matches!(
        workspace.save_job(Some(&shown), &timed),
        Err(EditError::Invalid(_))
    ));
}
