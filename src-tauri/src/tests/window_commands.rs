//! Each window may call what its page uses, and nothing else (#493): the
//! lists of `src-tauri/permissions/`, which Tauri holds every call to before
//! it reaches the shell. That each list is what the page uses is the
//! interface's test (`src/lib/windowCommands.test.ts`).

use serde_json::{json, Value};
use tauri::ipc::Origin;

use super::app::TestApp;
use super::made_for::commands;
use super::workspace_lock::shell_sources;
use crate::MAIN_WINDOW;

const RUN_WINDOW: &str = "run-2026-12-25_10-00-00";
/// The config history of the host `r1`.
const CONFIG_WINDOW: &str = "config-7231";
const SESSION_WINDOW: &str = "session-1";

/// Whether `answer` is Tauri's refusal of a command its window may not call.
fn not_allowed(answer: &Result<Value, Value>) -> bool {
    matches!(answer, Err(error) if error.as_str().is_some_and(|said| said.contains("not allowed")))
}

#[test]
fn a_job_run_window_is_refused_what_its_page_does_not_use() {
    let app = TestApp::start();
    for command in [
        // Logs in to a host, or starts a job on some.
        "session_open",
        "files_open",
        "host_forwards_open",
        "job_plan",
        "job_start",
        "job_space_check",
        "job_run_again",
        // Types into an open session.
        "session_input",
        "session_write",
        // Writes the workspace, and what is saved for it.
        "host_save",
        "saved_job_save",
        "secret_save",
        "job_run_delete",
        // Starts a program, or chooses which one.
        "own_shell_save",
        "python_use_interpreter",
        // The vault, and what the user allowed.
        "vault_unlock",
        "vault_turn_off",
        "workspace_folder_approve",
        // Another kind of window's own.
        "config_version",
        "session_window_take",
    ] {
        let answer = app.invoke_from_label(RUN_WINDOW, command, json!({}));
        assert!(not_allowed(&answer), "{command} answered {answer:?}");
    }
    // What it shows is still there.
    for command in ["app_name", "jobs_live", "preferences_get"] {
        let answer = app.invoke_from_label(RUN_WINDOW, command, json!({}));
        assert!(answer.is_ok(), "{command} answered {answer:?}");
    }
}

#[test]
fn the_other_windows_are_held_to_their_lists_too() {
    let app = TestApp::start();
    for (window, command) in [
        (CONFIG_WINDOW, "session_open"),
        (CONFIG_WINDOW, "job_cancel"),
        (SESSION_WINDOW, "host_save"),
        (SESSION_WINDOW, "secret_save"),
        (SESSION_WINDOW, "host_forwards_open"),
        (MAIN_WINDOW, "session_window_take"),
        // A window of no kind the app has.
        ("another", "app_name"),
    ] {
        let answer = app.invoke_from_label(window, command, json!({}));
        assert!(not_allowed(&answer), "{command} from {window}: {answer:?}");
    }
    for window in [CONFIG_WINDOW, SESSION_WINDOW, MAIN_WINDOW] {
        let answer = app.invoke_from_label(window, "app_name", json!({}));
        assert!(answer.is_ok(), "{window}: {answer:?}");
    }
}

/// The other windows act on the app's events ("open this host", "send this
/// snippet"), so a page that only shows something sends none.
#[test]
fn a_window_that_only_shows_something_sends_no_events() {
    let mut context = crate::context::<tauri::test::MockRuntime>();
    let authority = context.runtime_authority_mut();
    let may = |window: &str, command: &str| {
        authority
            .resolve_access(command, window, window, &Origin::Local)
            .is_some()
    };
    for window in [RUN_WINDOW, CONFIG_WINDOW] {
        assert!(may(window, "plugin:event|listen"), "{window}");
        assert!(!may(window, "plugin:event|emit"), "{window}");
        assert!(!may(window, "plugin:event|emit_to"), "{window}");
    }
}

/// A new command needs a decision: which windows call it.
#[test]
fn every_command_is_in_the_list_of_some_window() {
    let mut context = crate::context::<tauri::test::MockRuntime>();
    let authority = context.runtime_authority_mut();
    let mut missing = Vec::new();
    let mut found = 0;
    for (_, source) in shell_sources() {
        for command in commands(&source) {
            found += 1;
            let some_window = [MAIN_WINDOW, SESSION_WINDOW, RUN_WINDOW, CONFIG_WINDOW]
                .iter()
                .any(|window| {
                    authority
                        .resolve_access(&command.name, window, window, &Origin::Local)
                        .is_some()
                });
            if !some_window {
                missing.push(command.name);
            }
        }
    }
    assert!(found > 300, "found only {found} commands");
    assert!(
        missing.is_empty(),
        "in no list of src-tauri/permissions/, so no window may call them: {missing:?}"
    );
}

/// Every window's page is kept to the app's own address: all of them are
/// built by `pages::window`.
#[test]
fn every_window_is_built_in_one_place() {
    let built: Vec<String> = shell_sources()
        .into_iter()
        .filter(|(_, source)| source.contains("WebviewWindowBuilder::new"))
        .map(|(file, _)| file)
        .collect();
    assert_eq!(built, ["pages.rs"]);
}
