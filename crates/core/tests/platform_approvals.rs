//! A shared workspace cannot have commands, or the enable secret, sent out
//! of sight on its own (#89): a platform definition it defines or changes
//! drives a job only once the user has approved it on this computer, by its
//! digest, and pre-flight says which definition drives each host and
//! whether it is the workspace's. (The backup on login's question is in
//! `login_backup.rs`.)

mod support;

use std::fs;
use std::time::Duration;

use enodix_core::approvals::{Approvals, LoginBackupKey, FILE_NAME};
use enodix_core::credentials::CredentialProfile;
use enodix_core::job::{HostState, JobOptions};
use enodix_core::platform::{built_in_platform, PlatformDefinition, PlatformInUse, PlatformSource};
use support::jobs::{folder, host, profile, run, snippet, Lab};
use support::{TestSshServer, USERNAME};
use tempfile::TempDir;

const RUN_WITHIN: Duration = Duration::from_secs(20);

/// The built-in EOS with another ignored-lines pattern: changed by the
/// workspace, and still driving the test device as before.
const CHANGED_EOS: &str = "eos:\n  ignored_lines: '^! (Command|Time|device|Startup):'\n";

/// The workspace's own definition, driving the test device as EOS does.
const OWN: &str = "mine:\n  prompt: '[\\w.\\-]+(\\(\\S+\\))?[>#]'\n  privilege_command: enable\n  privilege_prompt: '(?i)password:\\s*$'\n  disable_paging: terminal length 0\n";

fn eos() -> PlatformDefinition {
    built_in_platform("eos").unwrap().definition()
}

#[test]
fn a_definition_s_digest_changes_with_any_of_its_fields() {
    let base = eos();
    assert_eq!(base.digest(), eos().digest());
    assert_eq!(base.digest().len(), 64);
    let changes: [fn(&mut PlatformDefinition); 10] = [
        |d| d.name = "eos2".into(),
        |d| d.other_names.push("mine".into()),
        |d| d.prompt.push('x'),
        |d| d.disable_paging = Some("terminal length 1".into()),
        |d| d.privilege_command = None,
        |d| d.privilege_prompt = Some(".".into()),
        |d| d.show_config = Some("show startup-config".into()),
        |d| d.ignored_lines = None,
        |d| d.file_folder = Some("/tmp".into()),
        // A value moved from one field to another is another definition.
        |d| {
            d.privilege_command = d.disable_paging.take();
        },
    ];
    let mut seen = vec![base.digest()];
    for (index, change) in changes.iter().enumerate() {
        let mut changed = eos();
        change(&mut changed);
        let digest = changed.digest();
        assert!(!seen.contains(&digest), "change {index} kept a digest");
        seen.push(digest);
    }
}

#[test]
fn approvals_are_kept_in_the_data_folder_by_digest() {
    let temp = TempDir::new().unwrap();
    let approvals = Approvals::in_data_folder(temp.path());
    let mut mine = eos();
    mine.ignored_lines = Some("^!".into());
    let changed = PlatformInUse {
        digest: mine.digest(),
        definition: mine.clone(),
        source: PlatformSource::Changed,
    };
    assert!(!approvals.trusts(&changed));
    // Nothing written until something is approved.
    assert!(!temp.path().join(FILE_NAME).exists());

    approvals.approve_platform(&mine).unwrap();
    assert!(approvals.trusts(&changed));
    // Another handle over the same folder (another window, a restart).
    let again = Approvals::in_data_folder(temp.path());
    assert!(again.trusts(&changed));
    assert_eq!(again.approved_platforms().len(), 1);
    assert_eq!(again.approved_platforms()[0].name, "eos");

    // Changed once more: not approved.
    let mut more = mine.clone();
    more.privilege_prompt = Some(".".into());
    assert!(!again.trusts(&PlatformInUse {
        digest: more.digest(),
        definition: more,
        source: PlatformSource::Changed,
    }));
    // The digest given counts for nothing: the definition's own does.
    let mut lying = changed.clone();
    lying.definition.privilege_prompt = Some(".".into());
    assert!(!again.trusts(&lying));

    // Login backups, per host of a workspace.
    let key = LoginBackupKey {
        workspace: "w1".into(),
        host: "r1.yaml".into(),
    };
    assert!(!again.login_backup_approved(&key));
    again.approve_login_backup(key.clone()).unwrap();
    assert!(approvals.login_backup_approved(&key));
    assert!(!approvals.login_backup_approved(&LoginBackupKey {
        host: "r2.yaml".into(),
        ..key.clone()
    }));
    assert!(!approvals.login_backup_approved(&LoginBackupKey {
        workspace: "w2".into(),
        ..key
    }));
}

#[test]
fn built_in_definitions_need_no_approval_but_only_as_built_in() {
    let approvals = Approvals::in_memory();
    let built_in = PlatformInUse {
        digest: eos().digest(),
        definition: eos(),
        source: PlatformSource::BuiltIn,
    };
    assert!(approvals.trusts(&built_in));
    // Said to be built in, but not the app's own.
    let mut forged = built_in.clone();
    forged.definition.privilege_prompt = Some(".".into());
    assert!(!approvals.trusts(&forged));
}

#[test]
fn a_file_that_cannot_be_read_approves_nothing_and_is_never_overwritten() {
    let temp = TempDir::new().unwrap();
    let file = temp.path().join(FILE_NAME);
    fs::write(&file, "not json").unwrap();
    let approvals = Approvals::in_data_folder(temp.path());
    let mut mine = eos();
    mine.ignored_lines = None;
    assert!(approvals.approve_platform(&mine).is_err());
    assert!(!approvals.platform_approved(&mine.digest()));
    assert_eq!(fs::read_to_string(&file).unwrap(), "not json");
}

/// A workspace whose `_platforms.yaml` changes EOS and adds its own
/// definition, with a host on each and one on a built-in definition.
async fn three_hosts() -> (Lab, [TestSshServer; 3]) {
    let changed = TestSshServer::start_device("r1").await;
    let own = TestSshServer::start_device("r2").await;
    let built_in = TestSshServer::start_device("r3").await;
    let lab = Lab::new(&[
        ("_platforms.yaml", format!("{CHANGED_EOS}{OWN}")),
        ("_snippets.yaml", "Show: show hostname\n".into()),
        ("r1.yaml", host(&changed, "eos", "")),
        ("r2.yaml", host(&own, "mine", "")),
        ("r3.yaml", host(&built_in, "ios", "")),
    ]);
    (lab, [changed, own, built_in])
}

#[tokio::test]
async fn pre_flight_says_which_definition_drives_each_host_and_whether_it_is_the_workspace_s() {
    let (lab, _servers) = three_hosts().await;
    let mut plan = lab.plan(&folder(""), &snippet("Show"));
    let source = |plan: &enodix_core::job::JobPlan, id: &str| {
        let host = plan.hosts.iter().find(|h| h.id.as_str() == id).unwrap();
        let platform = host.platform_in_use.as_ref().unwrap();
        (platform.definition.name.clone(), platform.source)
    };
    assert_eq!(
        source(&plan, "r1.yaml"),
        ("eos".into(), PlatformSource::Changed)
    );
    assert_eq!(
        source(&plan, "r2.yaml"),
        ("mine".into(), PlatformSource::Workspace)
    );
    assert_eq!(
        source(&plan, "r3.yaml"),
        ("ios".into(), PlatformSource::BuiltIn)
    );

    let approvals = Approvals::in_memory();
    plan.check_platforms(&approvals);
    let warned: Vec<&str> = plan
        .hosts
        .iter()
        .filter(|h| h.platform_warning.is_some())
        .map(|h| h.id.as_str())
        .collect();
    assert_eq!(warned, ["r1.yaml", "r2.yaml"]);
    let warning = plan.hosts[0].platform_warning.as_deref().unwrap();
    assert!(
        warning.contains("eos is a built-in one the workspace changes"),
        "{warning}"
    );
    assert!(
        warning.contains("not approved on this computer"),
        "{warning}"
    );
    // Each definition to read once, with every command and pattern.
    let listed: Vec<&str> = plan
        .unapproved_platforms
        .iter()
        .map(|p| p.definition.name.as_str())
        .collect();
    assert_eq!(listed, ["eos", "mine"]);
    let mine = &plan.unapproved_platforms[1];
    assert_eq!(mine.definition.privilege_command.as_deref(), Some("enable"));
    assert_eq!(mine.digest, mine.definition.digest());

    // Approved: checking again clears it.
    approvals.approve_platform(&mine.definition).unwrap();
    plan.check_platforms(&approvals);
    assert_eq!(plan.unapproved_platforms.len(), 1);
    assert!(plan.hosts[1].platform_warning.is_none());
    assert!(plan.hosts[0].platform_warning.is_some());
}

/// The run decides: a host driven by a definition from the workspace that
/// is not approved is not even connected to, so neither its commands nor
/// the enable secret reach anything; built-in hosts run as before.
#[tokio::test]
async fn a_job_refuses_hosts_whose_definition_from_the_workspace_is_not_approved() {
    let (lab, [changed, own, built_in]) = three_hosts().await;
    lab.put(CredentialProfile {
        enable_secret: Some(support::ENABLE_SECRET.into()),
        ..profile("lab", USERNAME)
    });
    let plan = lab.plan(&folder(""), &snippet("Show"));
    let manager = support::manager();
    let ran = run(&manager, plan, JobOptions::default(), RUN_WITHIN).await;

    for id in ["r1.yaml", "r2.yaml"] {
        let reason = ran.failure(id);
        assert!(reason.contains("not approved on this computer"), "{reason}");
        assert!(reason.contains("nothing was sent to it"), "{reason}");
        assert!(ran.result(id).output.is_empty());
    }
    assert_eq!(changed.connections(), 0);
    assert_eq!(own.connections(), 0);
    assert_eq!(*ran.state("r3.yaml"), HostState::Done);
    assert_eq!(built_in.connections(), 1);

    // Approved (as pre-flight does): they run, the secret answering the
    // approved definition's privilege question.
    let approvals = Approvals::in_memory();
    for listed in lab.workspace.platforms() {
        if listed.source.from_workspace() {
            approvals.approve_platform(&listed.definition).unwrap();
        }
    }
    let plan = lab.plan(&folder(""), &snippet("Show"));
    let options = JobOptions {
        approvals,
        ..JobOptions::default()
    };
    let ran = run(&manager, plan, options, RUN_WITHIN).await;
    for id in ["r1.yaml", "r2.yaml", "r3.yaml"] {
        assert_eq!(*ran.state(id), HostState::Done, "{}", ran.result(id).output);
    }
    let r2 = &ran.result("r2.yaml").output;
    // The workspace's own commands, once approved.
    assert!(r2.contains("# enable\n"), "{r2}");
    assert!(r2.contains("# terminal length 0\n"), "{r2}");
    assert!(r2.contains("show hostname\nr2\n"), "{r2}");
    assert!(!r2.contains(support::ENABLE_SECRET), "{r2}");
}

/// The approval is of the definition as it was: one the workspace changes
/// afterwards is refused again.
#[tokio::test]
async fn a_definition_changed_after_its_approval_is_refused_again() {
    let server = TestSshServer::start_device("r1").await;
    let mut lab = Lab::new(&[
        ("_platforms.yaml", OWN.into()),
        ("_snippets.yaml", "Show: show hostname\n".into()),
        ("r1.yaml", host(&server, "mine", "")),
    ]);
    let approvals = Approvals::in_memory();
    approvals
        .approve_platform(lab.workspace.platform("mine").unwrap())
        .unwrap();

    fs::write(
        lab.root().join("_platforms.yaml"),
        format!("{OWN}  show_config: show startup-config\n"),
    )
    .unwrap();
    lab.reload();
    let mut plan = lab.plan(&folder(""), &snippet("Show"));
    plan.check_platforms(&approvals);
    assert!(plan.hosts[0].platform_warning.is_some());
    let options = JobOptions {
        approvals,
        ..JobOptions::default()
    };
    let ran = run(&support::manager(), plan, options, RUN_WITHIN).await;
    assert!(ran.failure("r1.yaml").contains("not approved"));
    assert_eq!(server.connections(), 0);
}
