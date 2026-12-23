//! The plans on screen (#121): each pre-flight's plan is kept under an id
//! of its own, so that a Start runs exactly the plan its tab showed, and a
//! plan with production hosts starts only when the start says they were
//! confirmed for that plan. Nothing here connects to anything.

use std::fs;

use enodix_core::credentials::{
    CredentialProfile, CredentialStore, MemoryStore, ProfileAuth, Profiles,
};
use enodix_core::job::{
    self, GuardAnswer, JobEvent, JobReport, JobStep, JobTarget, KeptPlan, KeptPlans, LiveJobs,
    NewLiveJob, PlanRefused, MAX_KEPT_PLANS,
};
use enodix_core::workspace::{HostId, Workspace};
use tempfile::TempDir;

/// A workspace with a Lab folder (two hosts) and a Production folder (two
/// production hosts, one named like a lab host), and a snippet.
fn workspace() -> (TempDir, Workspace, MemoryStore) {
    let temp = TempDir::new().unwrap();
    let root = temp.path().join("plans");
    let host = |extra: &str| format!("address: 127.0.0.1\nplatform: eos\n{extra}");
    for (path, text) in [
        ("_folder.yaml", "credential_profile: lab\n".to_string()),
        ("Lab/l1.yaml", host("")),
        ("Lab/l2.yaml", host("")),
        (
            "Production/_folder.yaml",
            "environment: production\n".into(),
        ),
        ("Production/p1.yaml", host("")),
        ("Production/p2.yaml", host("")),
        (
            "_snippets.yaml",
            "Reload: reload\nClock: show clock\n".into(),
        ),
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
    store
        .put(
            &workspace.credential_scope(),
            &CredentialProfile {
                name: "lab".into(),
                username: "engineer".into(),
                auth: ProfileAuth::Password {
                    password: "secret".into(),
                },
                enable_secret: None,
            },
        )
        .unwrap();
    (temp, workspace, store)
}

fn kept(workspace: &Workspace, store: &MemoryStore, folder: &str) -> KeptPlan {
    kept_snippet(workspace, store, folder, "Reload")
}

/// The guarded lines confirmed (#120): what the tests of other rules pass.
const ANSWERED: GuardAnswer = GuardAnswer {
    confirmed: true,
    outside_production: true,
};

fn kept_snippet(
    workspace: &Workspace,
    store: &MemoryStore,
    folder: &str,
    snippet: &str,
) -> KeptPlan {
    let target = JobTarget::Folder {
        path: folder.into(),
    };
    let plan = job::plan(
        workspace,
        &Profiles::new(store, workspace),
        &target,
        &JobStep::Snippet {
            name: snippet.into(),
            answers: Default::default(),
            carry_on: false,
        },
    )
    .unwrap();
    KeptPlan {
        workspace: workspace.id().map(str::to_string),
        target,
        plan,
        logins_as_of: None,
    }
}

fn ids(kept: &KeptPlan) -> Vec<&str> {
    kept.plan
        .hosts
        .iter()
        .map(|host| host.id.as_str())
        .collect()
}

fn production() -> Vec<HostId> {
    vec![
        HostId::new("Production/p1.yaml"),
        HostId::new("Production/p2.yaml"),
    ]
}

/// Two tabs at pre-flight: each start finds its own plan, whichever was
/// made last, and starting one leaves the other kept.
#[test]
fn each_plan_is_kept_under_its_own_id() {
    let (_temp, workspace, store) = workspace();
    let mut plans = KeptPlans::new();
    let production_plan = plans.keep(kept(&workspace, &store, "Production"));
    let lab_plan = plans.keep(kept(&workspace, &store, "Lab"));
    assert_ne!(production_plan, lab_plan);
    assert_eq!(plans.len(), 2);

    let lab = plans.ready(lab_plan, &[], ANSWERED).unwrap();
    assert_eq!(ids(lab), ["Lab/l1.yaml", "Lab/l2.yaml"]);
    let prod = plans
        .ready(production_plan, &production(), ANSWERED)
        .unwrap();
    assert_eq!(ids(prod), ["Production/p1.yaml", "Production/p2.yaml"]);

    // The lab job started: its plan is used up, the other stays.
    assert!(plans.forget(lab_plan));
    assert_eq!(
        plans.ready(lab_plan, &[], ANSWERED).unwrap_err(),
        PlanRefused::Gone
    );
    assert!(!plans.forget(lab_plan));
    assert!(plans
        .ready(production_plan, &production(), ANSWERED)
        .is_ok());
}

/// A plan with production hosts starts only if the start names every one
/// of them as confirmed; a confirmation for another plan's hosts does not
/// count, and the refusal names the hosts left.
#[test]
fn production_hosts_must_be_confirmed_for_the_plan_started() {
    let (_temp, workspace, store) = workspace();
    let mut plans = KeptPlans::new();
    let id = plans.keep(kept(&workspace, &store, "Production"));

    let refused = plans.ready(id, &[], ANSWERED).unwrap_err();
    assert_eq!(
        refused,
        PlanRefused::ProductionNotConfirmed(vec!["p1".into(), "p2".into()])
    );
    assert_eq!(
        refused.to_string(),
        "the production hosts p1, p2 were not confirmed for this job: confirm them in its pre-flight"
    );
    let partly = plans
        .ready(id, &[HostId::new("Production/p1.yaml")], ANSWERED)
        .unwrap_err();
    assert_eq!(
        partly.to_string(),
        "the production host p2 was not confirmed for this job: confirm it in its pre-flight"
    );
    // Another plan's (lab) hosts confirm nothing here.
    assert!(plans
        .ready(
            id,
            &[HostId::new("Lab/l1.yaml"), HostId::new("Lab/l2.yaml")],
            ANSWERED
        )
        .is_err());
    assert!(plans.ready(id, &production(), ANSWERED).is_ok());
    // Refusals keep the plan.
    assert_eq!(plans.len(), 1);
}

/// At most `MAX_KEPT_PLANS` plans are kept: making one more forgets the
/// oldest. Opening another workspace forgets them all. Ids are never
/// reused.
#[test]
fn the_kept_plans_are_bounded_and_cleared() {
    let (_temp, workspace, store) = workspace();
    let mut plans = KeptPlans::new();
    let first = plans.keep(kept(&workspace, &store, "Lab"));
    let second = plans.keep(kept(&workspace, &store, "Lab"));
    for _ in 2..MAX_KEPT_PLANS {
        plans.keep(kept(&workspace, &store, "Lab"));
    }
    assert_eq!(plans.len(), MAX_KEPT_PLANS);
    assert!(plans.ready(first, &[], ANSWERED).is_ok());
    let newest = plans.keep(kept(&workspace, &store, "Lab"));
    assert_eq!(plans.len(), MAX_KEPT_PLANS);
    assert_eq!(
        plans.ready(first, &[], ANSWERED).unwrap_err(),
        PlanRefused::Gone
    );
    assert!(plans.ready(second, &[], ANSWERED).is_ok());
    assert!(PlanRefused::Gone.to_string().contains("plan the job again"));

    plans.clear();
    assert!(plans.is_empty());
    assert_eq!(
        plans.ready(newest, &[], ANSWERED).unwrap_err(),
        PlanRefused::Gone
    );
    let after = plans.keep(kept(&workspace, &store, "Lab"));
    assert!(after > newest, "ids are not reused");
}

/// The command guard in a job (#120): pre-flight lists each host's line
/// that can take a device down, numbered as its lines; the start needs it
/// confirmed, on production always, elsewhere as the preference says.
#[test]
fn a_job_lists_its_guarded_lines_and_starts_only_once_they_are_confirmed() {
    let (_temp, workspace, store) = workspace();
    let lab = kept(&workspace, &store, "Lab");
    for host in &lab.plan.hosts {
        assert_eq!(host.guarded.len(), 1, "{:?}", host.lines);
        let hit = &host.guarded[0];
        assert_eq!(hit.line, "reload");
        assert_eq!(hit.command, "rel[oad]");
        // Numbered as the host's pre-flight lines (enable and paging first).
        assert_eq!(host.lines[hit.number - 1].text, "reload");
    }
    let mut plans = KeptPlans::new();
    let lab_id = plans.keep(lab);
    let production_id = plans.keep(kept(&workspace, &store, "Production"));
    let unanswered = |outside_production| GuardAnswer {
        confirmed: false,
        outside_production,
    };
    // Outside production: the preference decides.
    let refused = plans.ready(lab_id, &[], unanswered(true)).unwrap_err();
    assert_eq!(refused, PlanRefused::GuardedNotConfirmed);
    assert!(refused.to_string().contains("take a device down"));
    assert!(plans.ready(lab_id, &[], unanswered(false)).is_ok());
    // Production: always, whatever the preference.
    assert_eq!(
        plans
            .ready(production_id, &production(), unanswered(false))
            .unwrap_err(),
        PlanRefused::GuardedNotConfirmed
    );
    assert!(plans
        .ready(
            production_id,
            &production(),
            GuardAnswer {
                confirmed: true,
                outside_production: false,
            },
        )
        .is_ok());
}

#[test]
fn a_job_without_a_guarded_line_needs_no_such_yes() {
    let (_temp, workspace, store) = workspace();
    let clock = kept_snippet(&workspace, &store, "Production", "Clock");
    assert!(clock.plan.hosts.iter().all(|host| host.guarded.is_empty()));
    assert!(!clock.plan.guard_asks(true));
    let mut plans = KeptPlans::new();
    let id = plans.keep(clock);
    assert!(plans
        .ready(
            id,
            &production(),
            GuardAnswer {
                confirmed: false,
                outside_production: true,
            },
        )
        .is_ok());
}

/// #96: locking the vault drops the plans on screen with the logins they
/// hold; a Start of one says the vault was locked and asks to plan again,
/// and a plan made after the lock starts as usual.
#[test]
fn a_lock_drops_the_plans_and_their_start_says_so() {
    let (_temp, workspace, store) = workspace();
    let mut plans = KeptPlans::new();
    let before = plans.keep(kept(&workspace, &store, "Lab"));

    assert_eq!(plans.forget_for_lock(), 1);

    assert_eq!(plans.len(), 0);
    let refused = plans.ready(before, &[], ANSWERED).unwrap_err();
    assert_eq!(refused, PlanRefused::VaultLocked);
    assert!(
        refused.to_string().contains("plan the job again"),
        "{refused}"
    );
    let after = plans.keep(kept(&workspace, &store, "Lab"));
    assert!(plans.ready(after, &[], ANSWERED).is_ok());
}

/// A plan worked out just before a lock is not kept after it: its keeping
/// is refused, as its start would be (#96).
#[test]
fn a_plan_worked_out_before_a_lock_is_not_kept_after_it() {
    let (_temp, workspace, store) = workspace();
    let mut plans = KeptPlans::new();
    let as_of = plans.locks();
    let worked_out = kept(&workspace, &store, "Lab");

    plans.forget_for_lock();

    assert_eq!(
        plans.keep_as_of(worked_out, as_of),
        Err(PlanRefused::VaultLocked)
    );
    assert!(plans.is_empty());
    let as_of = plans.locks();
    assert!(plans
        .keep_as_of(kept(&workspace, &store, "Lab"), as_of)
        .is_ok());
}

/// The record of a started job shows it, and holds none of the logins it
/// runs with: neither while it runs nor once it has ended (#96).
#[test]
fn a_started_jobs_record_holds_no_login() {
    let (_temp, workspace, store) = workspace();
    let planned = kept(&workspace, &store, "Lab");
    assert!(planned.plan.holds_logins());
    let mut live = LiveJobs::default();

    live.start(NewLiveJob {
        id: 1,
        workspace: "lab".into(),
        run: "run-1".into(),
        label: "Lab".into(),
        target: planned.target.clone(),
        plan: planned.plan.clone(),
    });
    live.record(
        1,
        &JobEvent::Finished(JobReport {
            hosts: Vec::new(),
            file: None,
            logins: Vec::new(),
        }),
    );

    let record = live.job(1).unwrap();
    assert!(record.finished);
    assert_eq!(record.plan.hosts.len(), planned.plan.hosts.len());
    assert!(!record.plan.holds_logins());
}
