//! What the steps editor of the snippet tab relies on (#162): the core
//! tells every problem of steps being written, field by field, and agrees
//! with what saving refuses; a snippet's steps saved from the editor come
//! back as written, in a file that keeps its other snippets and comments.

use std::fs;

use enodix_core::steps::{Capture, Step, StepField, Steps, Wait};
use enodix_core::workspace::{Snippet, Workspace, SNIPPETS_FILE};
use tempfile::TempDir;

fn fields(steps: &Steps) -> Vec<StepField> {
    steps
        .check()
        .into_iter()
        .map(|problem| problem.field)
        .collect()
}

fn kept(name: &str, pattern: &str) -> Capture {
    Capture {
        name: name.into(),
        pattern: pattern.into(),
    }
}

#[test]
fn good_steps_have_no_problem() {
    let mut keeping = Step::send("show version").capturing("ver", "/Version (\\S+)/");
    keeping.timeout_secs = Some(5);
    let steps = Steps::new(vec![keeping, Step::send("echo {{ver}}")])
        .answering("Proceed", "y")
        .stopping_at("% Invalid");
    assert_eq!(steps.check(), []);
    assert_eq!(steps.problem(), None);
}

#[test]
fn every_problem_is_told_with_its_field() {
    let mut nothing = Step::send("x");
    nothing.send = None;
    nothing.wait = Wait::Nothing;
    let steps = Steps::new(vec![
        Step::send("a").waiting(Wait::For("/[unclosed/".into())),
        nothing,
        // Uses a value kept only by the step after it.
        Step::send("echo {{later}}"),
        Step::send("b").capturing("later", "/(y)/").within(0),
        Step::send("c").only_if("/(bad/"),
    ])
    .answering("/(/", "{{later}}")
    .stopping_at("");

    let problems = steps.check();
    let has = |field: StepField| problems.iter().any(|problem| problem.field == field);
    assert!(has(StepField::Wait { step: 0 }), "{problems:?}");
    assert!(has(StepField::Send { step: 1 }), "{problems:?}");
    assert!(has(StepField::Send { step: 2 }), "{problems:?}");
    assert!(has(StepField::Timeout { step: 3 }), "{problems:?}");
    assert!(has(StepField::Condition { step: 4 }), "{problems:?}");
    assert!(has(StepField::AnswerWhen { index: 0 }), "{problems:?}");
    assert!(has(StepField::AnswerSend { index: 0 }), "{problems:?}");
    assert!(has(StepField::Stop { index: 0 }), "{problems:?}");
    let used_early = problems
        .iter()
        .find(|problem| problem.field == StepField::Send { step: 2 })
        .unwrap();
    assert!(used_early.message.contains("{{later}}"), "{used_early:?}");
    assert!(used_early.message.contains("step 4"), "{used_early:?}");
    // Saving would be refused with these.
    assert!(steps.problem().is_some());
}

#[test]
fn a_step_with_nothing_to_do_and_no_steps_at_all_are_problems() {
    assert_eq!(fields(&Steps::new(vec![])), [StepField::Steps]);
    let mut empty = Step::send("x");
    empty.send = None;
    empty.wait = Wait::Nothing;
    assert_eq!(
        fields(&Steps::new(vec![empty])),
        [StepField::Send { step: 0 }]
    );
}

#[test]
fn conditions_and_captures_are_checked_against_the_steps_around_them() {
    let first = Step::send("a").only_if("x");
    assert_eq!(
        fields(&Steps::new(vec![first])),
        [StepField::Condition { step: 0 }]
    );
    let mut silent = Step::send("a");
    silent.wait = Wait::Nothing;
    silent.capture = vec![kept("v", "x"), kept("{bad}", "y")];
    let found = fields(&Steps::new(vec![silent]));
    assert!(found.contains(&StepField::Capture { step: 0, index: 0 }));
    assert!(found.contains(&StepField::CaptureName { step: 0, index: 1 }));
}

#[test]
fn check_and_problem_agree_on_whether_steps_can_run() {
    let cases = [
        Steps::new(vec![Step::send("a")]),
        Steps::new(vec![]),
        Steps::new(vec![Step::send("a").within(0)]),
        Steps::new(vec![Step::send("a")]).within(0),
        Steps::new(vec![Step::send("a"), Step::send("b").unless("(")]),
        Steps::new(vec![Step::send("a"), Step::send("b").unless("ok")]),
        Steps::new(vec![Step::send("a")]).answering("(", ""),
    ];
    for steps in cases {
        assert_eq!(
            steps.check().is_empty(),
            steps.problem().is_none(),
            "{steps:?}"
        );
    }
}

const FILE: &str = "# Our snippets\nShow version: show version\n\n# the backup, kept\nBackup:\n  group: Changes\n  steps:\n    - show clock\n";

fn workspace() -> (TempDir, Workspace) {
    let temp = TempDir::new().unwrap();
    fs::write(temp.path().join(SNIPPETS_FILE), FILE).unwrap();
    let workspace = Workspace::open(temp.path()).unwrap();
    (temp, workspace)
}

#[test]
fn steps_edited_and_saved_come_back_as_written_beside_the_rest_of_the_file() {
    let (temp, mut workspace) = workspace();
    let mut step = Step::send("show version").capturing("ver", "/Version (\\S+)/");
    step.timeout_secs = Some(5);
    let steps = Steps::new(vec![
        step,
        Step::send("echo {{ver}}").only_if("/Version/"),
        Step::send("y").waiting(Wait::Nothing),
    ])
    .answering("Proceed", "")
    .stopping_at("% Invalid")
    .within(45);
    assert_eq!(steps.check(), []);
    let edited = Snippet::with_steps("Backup", steps.clone()).in_group("Changes");
    workspace
        .save_snippet(workspace.snippet("Backup").cloned().as_ref(), &edited)
        .unwrap();

    let reopened = Workspace::open(temp.path()).unwrap();
    assert!(reopened.problems().is_empty(), "{:?}", reopened.problems());
    assert_eq!(reopened.snippet("Backup").unwrap().steps, Some(steps));
    // The other snippet is still there, as with any snippet save (the
    // file is rewritten: its comments do not survive a save).
    assert_eq!(
        reopened.snippet("Show version").unwrap().text,
        "show version"
    );
}

#[test]
fn steps_with_a_problem_are_not_saved_and_the_file_is_left_alone() {
    let (temp, mut workspace) = workspace();
    let bad = Snippet::with_steps(
        "Backup",
        Steps::new(vec![Step::send("a").waiting(Wait::For("/(/".into()))]),
    );
    assert!(
        !Steps::new(vec![Step::send("a").waiting(Wait::For("/(/".into()))])
            .check()
            .is_empty()
    );
    assert!(workspace
        .save_snippet(workspace.snippet("Backup").cloned().as_ref(), &bad)
        .is_err());
    assert_eq!(
        fs::read_to_string(temp.path().join(SNIPPETS_FILE)).unwrap(),
        FILE
    );
}

#[test]
fn a_step_that_sends_just_enter_survives_a_save_unchanged() {
    let temp = TempDir::new().unwrap();
    fs::write(
        temp.path().join(SNIPPETS_FILE),
        "Confirm:\n  steps:\n    - send: reload\n      wait: /confirm/\n    - \"\"\n    - wait: prompt\n",
    )
    .unwrap();
    let mut workspace = Workspace::open(temp.path()).unwrap();
    let before = workspace.snippet("Confirm").unwrap().clone();
    assert_eq!(
        before.steps.as_ref().unwrap().steps[1].send,
        Some(String::new())
    );
    // Saved untouched (as a rename or a regroup in the editor does).
    workspace
        .save_snippet(workspace.snippet("Confirm").cloned().as_ref(), &before)
        .unwrap();
    let reopened = Workspace::open(temp.path()).unwrap();
    assert_eq!(reopened.snippet("Confirm").unwrap(), &before);
}
