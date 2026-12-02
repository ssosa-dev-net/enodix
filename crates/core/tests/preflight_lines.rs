//! Pre-flight shows the lines (#158): each host's exact lines with its
//! variables filled in, the privilege and paging commands the run sends
//! first, the secrets hidden, the hosts that differ marked; and a start
//! refuses a plan that sends anything but what was shown.

mod support;

use std::collections::BTreeMap;
use std::time::Duration;

use enodix_core::credentials::CredentialProfile;
use enodix_core::job::{
    self, HostState, JobOptions, JobPlan, JobStep, LineKind, PlannedHost, StartError, HIDDEN_SECRET,
};
use support::jobs::{folder, host_at, profile, run, Lab};
use support::TestSshServer;

fn planned<'a>(plan: &'a JobPlan, id: &str) -> &'a PlannedHost {
    plan.hosts
        .iter()
        .find(|host| host.id.as_str() == id)
        .unwrap_or_else(|| panic!("{id} is not planned"))
}

fn texts(plan: &JobPlan, id: &str) -> Vec<String> {
    planned(plan, id)
        .lines
        .iter()
        .map(|line| line.text.clone())
        .collect()
}

fn with_answers(name: &str, answers: &[(&str, &str)]) -> JobStep {
    JobStep::Snippet {
        name: name.into(),
        answers: answers
            .iter()
            .map(|(name, value)| (name.to_string(), value.to_string()))
            .collect::<BTreeMap<_, _>>(),
        carry_on: false,
    }
}

fn enable_profile(name: &str, secret: &str) -> CredentialProfile {
    CredentialProfile {
        enable_secret: Some(secret.into()),
        ..profile(name, "admin")
    }
}

/// A lab of two eos hosts and one frr host (no privilege command, a
/// paging command of its own), each with its own gateway.
fn lab() -> Lab {
    let lab = Lab::new(&[
        (
            "r1.yaml",
            host_at(
                22,
                "eos",
                "credential_profile: enable\ncustom:\n  gateway: 192.0.2.1\n",
            ),
        ),
        (
            "r2.yaml",
            host_at(
                22,
                "eos",
                "credential_profile: enable\ncustom:\n  gateway: 192.0.2.1\n",
            ),
        ),
        (
            "r3.yaml",
            host_at(
                22,
                "eos",
                "credential_profile: enable\ncustom:\n  gateway: 192.0.2.9\n",
            ),
        ),
        (
            "_snippets.yaml",
            "Route: |\n  no ip route 0.0.0.0 0.0.0.0 {{gateway}}\n  login {{password}}\n".into(),
        ),
    ]);
    lab.put(enable_profile("enable", support::ENABLE_SECRET));
    lab
}

#[test]
fn each_host_gets_its_lines_with_variables_filled_and_the_run_s_first_commands() {
    let lab = lab();
    let plan = lab.plan(
        &folder(""),
        &with_answers("Route", &[("password", "hunter2")]),
    );

    assert_eq!(
        texts(&plan, "r1.yaml"),
        [
            "enable",
            HIDDEN_SECRET,
            "terminal length 0",
            "no ip route 0.0.0.0 0.0.0.0 192.0.2.1",
            &format!("login {HIDDEN_SECRET}"),
        ]
    );
    let kinds: Vec<LineKind> = planned(&plan, "r1.yaml")
        .lines
        .iter()
        .map(|line| line.kind)
        .collect();
    assert_eq!(
        kinds,
        [
            LineKind::Privilege,
            LineKind::EnableSecret,
            LineKind::Paging,
            LineKind::Line,
            LineKind::Line
        ]
    );
    assert_eq!(
        texts(&plan, "r3.yaml")[3],
        "no ip route 0.0.0.0 0.0.0.0 192.0.2.9"
    );
}

#[test]
fn secrets_never_reach_what_the_interface_gets() {
    let lab = lab();
    let plan = lab.plan(
        &folder(""),
        &with_answers("Route", &[("password", "hunter2")]),
    );
    let shown = serde_json::to_string(&plan).unwrap();
    // The answer the user typed is in the step they gave (as before); what
    // the lines show of it, and the enable secret, never leave the core.
    let lines = serde_json::to_string(
        &plan
            .hosts
            .iter()
            .map(|host| &host.lines)
            .collect::<Vec<_>>(),
    )
    .unwrap();
    assert!(!lines.contains("hunter2"), "{lines}");
    assert!(!shown.contains(support::ENABLE_SECRET), "{shown}");
    assert!(shown.contains("no ip route 0.0.0.0 0.0.0.0 192.0.2.1"));
    assert!(!format!("{plan:?}").contains(support::ENABLE_SECRET));
}

#[test]
fn the_host_whose_lines_differ_from_the_others_is_marked() {
    let lab = lab();
    let plan = lab.plan(
        &folder(""),
        &with_answers("Route", &[("password", "hunter2")]),
    );
    assert!(!planned(&plan, "r1.yaml").differs);
    assert!(!planned(&plan, "r2.yaml").differs);
    assert!(planned(&plan, "r3.yaml").differs);

    // Hosts that all get the same lines: nobody is marked.
    let same = Lab::new(&[
        (
            "a.yaml",
            host_at(22, "eos", "custom:\n  gateway: 1.1.1.1\n"),
        ),
        (
            "b.yaml",
            host_at(22, "eos", "custom:\n  gateway: 1.1.1.1\n"),
        ),
        (
            "_snippets.yaml",
            "Route: no ip route 0.0.0.0 0.0.0.0 {{gateway}}\n".into(),
        ),
    ]);
    let plan = same.lab_plan();
    assert!(plan.hosts.iter().all(|host| !host.differs));
}

trait LabPlan {
    fn lab_plan(&self) -> JobPlan;
}

impl LabPlan for Lab {
    fn lab_plan(&self) -> JobPlan {
        self.plan(&folder(""), &with_answers("Route", &[]))
    }
}

#[test]
fn the_digest_follows_what_is_sent_not_how_it_is_shown() {
    let lab = lab();
    let one = lab.plan(&folder(""), &with_answers("Route", &[("password", "a")]));
    let again = lab.plan(&folder(""), &with_answers("Route", &[("password", "a")]));
    let other = lab.plan(&folder(""), &with_answers("Route", &[("password", "b")]));
    assert_eq!(one.digest(), again.digest());
    // Shown the same (hidden), sent differently.
    assert_eq!(texts(&one, "r1.yaml"), texts(&other, "r1.yaml"));
    assert_ne!(one.digest(), other.digest());
}

#[tokio::test]
async fn a_start_refuses_a_plan_that_changed_since_it_was_shown() {
    let lab = lab();
    let shown = lab.plan(&folder(""), &with_answers("Route", &[("password", "a")]));
    let changed = lab.plan(&folder(""), &with_answers("Route", &[("password", "b")]));
    let options = JobOptions {
        previewed: Some(shown.digest()),
        ..support::jobs::approved(&changed)
    };
    let refused = job::start(&support::manager(), changed, options);
    assert!(matches!(refused, Err(StartError::Changed)));
    assert!(StartError::Changed.to_string().contains("changed"));
}

#[tokio::test]
async fn a_start_with_the_digest_shown_runs() {
    let server = TestSshServer::start_device("r1").await;
    let lab = Lab::new(&[
        ("r1.yaml", host_at(server.port(), "frr", "")),
        ("_snippets.yaml", "Show: show hostname\n".into()),
    ]);
    let plan = lab.plan(&folder(""), &with_answers("Show", &[]));
    assert_eq!(texts(&plan, "r1.yaml").last().unwrap(), "show hostname");
    let options = JobOptions {
        previewed: Some(plan.digest()),
        ..support::jobs::approved(&plan)
    };
    let ran = run(&support::manager(), plan, options, Duration::from_secs(30)).await;
    assert_eq!(*ran.state("r1.yaml"), HostState::Done);
}

#[test]
fn hosts_that_differ_only_in_a_hidden_secret_are_not_marked() {
    let lab = Lab::new(&[
        ("a.yaml", host_at(22, "eos", "credential_profile: one\n")),
        ("b.yaml", host_at(22, "eos", "credential_profile: two\n")),
        ("_snippets.yaml", "Show: show version\n".into()),
    ]);
    lab.put(enable_profile("one", "first secret"));
    lab.put(enable_profile("two", "second secret"));
    let plan = lab.plan(&folder(""), &with_answers("Show", &[]));
    assert_eq!(texts(&plan, "a.yaml"), texts(&plan, "b.yaml"));
    assert!(plan.hosts.iter().all(|host| !host.differs));
    // What is sent still differs, and the digest follows it without
    // being a hash anyone can check a guessed secret against.
    let digest = plan.digest();
    assert_eq!(digest.len(), 64);
    // A change of the secret alone changes what is sent, so the digest.
    lab.put(enable_profile("two", "changed secret"));
    let again = lab.plan(&folder(""), &with_answers("Show", &[]));
    assert_eq!(texts(&again, "b.yaml"), texts(&plan, "b.yaml"));
    assert_ne!(again.digest(), digest);
}
