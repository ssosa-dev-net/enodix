//! The commands that change the workspace, and those that act on it, one
//! after another and off the window's own thread (#494).
//!
//! Tauri runs a command that is not `async` on the main thread, which also
//! draws the window. An edit writes files while it holds the workspace, and on
//! a file server each write can take seconds. So these commands go to one
//! thread of their own as they come in. It runs them in that order, whichever
//! window sent them: two edits never overtake each other, and what acts on a
//! host finds the edit that was sent before it done.
//!
//! What only shows something of the workspace, and what is typed or pasted,
//! is not here: it reads the workspace as the last finished change left it
//! (`Shell::workspace`) and waits for nothing.

use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::mpsc;
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use tauri::ipc::Invoke;

use crate::Runtime;

/// The commands that run here from their start to their end: none of them is
/// `async`. Every such command that holds the workspace is one
/// (`tests/in_order.rs`).
pub(crate) const RUN: &[&str] = &[
    // Edits of the workspace.
    "comments_let_go",
    "folder_create",
    "folder_rename",
    "folder_move",
    "folder_delete",
    "folder_set_description",
    "folder_save_settings",
    "folder_set_tags",
    "host_create",
    "host_rename",
    "host_move",
    "host_delete",
    "host_save",
    "host_save_quick",
    "hosts_setting_write",
    "hosts_move",
    "hosts_delete",
    "filter_save",
    "filter_delete",
    "highlight_rule_save",
    "highlight_rule_delete",
    "check_rule_save",
    "check_rule_delete",
    "platform_save",
    "platform_delete",
    "snippet_save",
    "snippet_delete",
    "nornir_import_run",
    "enrich_apply",
    "neighbours_add",
    // What the user allows or keeps on this computer for what the workspace
    // holds: for it as it is after the edits sent before.
    "workspace_folder_approve",
    "platform_approve",
    "saved_job_approve",
    "log_folder_approve",
    "retention_approve",
    "retention_delete_held",
    "own_forward_add",
    "own_forward_change",
    "own_forward_remove",
    "own_forward_keep_here",
    // What works out or writes something from the hosts as they are then.
    "hosts_connect_plan",
    "layout_connect_restored",
    "hosts_setting_plan",
    "enrich_preview",
    "web_link_open",
    "logs_open_folder",
    // What reads a host's config history: a rename moves it.
    "retention_asks",
    "config_versions",
    "config_backed_up",
    "config_version",
    "config_diff",
    "config_compare_hosts",
    "config_export",
    "config_text_for_export",
];

/// The `async` commands that start here, once the ones before them are done,
/// and then go on by themselves, holding nothing up.
pub(crate) const START: &[&str] = &[
    // Another workspace opens once the edits of this one are made.
    "workspace_open",
    "workspace_create",
    "workspace_restore",
    // What connects to hosts, or works out what will.
    "log_ticket_needed",
    "session_open",
    "session_reconnect",
    "files_open",
    "host_forwards_planned",
    "host_forwards_open",
    "host_login",
    "login_address_accept",
    "logins_accept",
    "job_plan",
    "job_run_again",
    "saved_job_plan",
    "schedule_plan",
    "schedule_set",
    "schedule_move_here",
    // What opens a kept layout next, by which hosts are production then.
    "layout_read",
    // What writes a file the user picked from the hosts as they are then:
    // that file's disk holds no edit up.
    "hosts_export",
    // What reads the hosts' config history: a rename moves it.
    "config_search",
    // What an import would make of the hosts as they are then.
    "nornir_import_preview",
    "csv_import_preview",
    "ssh_config_import_preview",
    "session_import_preview",
    // Edits that reach the keychain or the system's scheduler too, on the
    // blocking pool (`edit_off_main`).
    "saved_job_save",
    "saved_job_delete",
    "csv_import_run",
    "ssh_config_import_run",
    "session_import_run",
];

/// How long the app waits, as it quits, for the edits still being written: a
/// file server that answers takes a moment.
const QUIT_WAIT: Duration = Duration::from_secs(10);

/// How long one that started ([`START`]) counts as unfinished: an edit among
/// them says that it is under way ([`InOrder::under_way`]) as soon as the
/// app's runtime gets to it.
const START_WAIT: Duration = Duration::from_secs(1);

/// The commands sent and not yet run ([`RUN`]) or started ([`START`]), and
/// the edits that go on after they started ([`InOrder::under_way`]).
#[derive(Clone, Default)]
pub(crate) struct InOrder(Arc<Unfinished>);

#[derive(Default)]
struct Unfinished {
    commands: Mutex<usize>,
    /// Told when there is none left.
    none: Condvar,
}

impl Unfinished {
    fn lock(&self) -> MutexGuard<'_, usize> {
        self.commands.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// One of them, until this is dropped.
pub(crate) struct UnderWay(Arc<Unfinished>);

impl Drop for UnderWay {
    fn drop(&mut self) {
        let mut left = self.0.lock();
        *left -= 1;
        if *left == 0 {
            self.0.none.notify_all();
        }
    }
}

impl InOrder {
    /// What answers the app's commands: `commands`, called on the thread the
    /// command came in on, or, for the ones named here, on the one thread
    /// that runs them in order. It ends with the app.
    pub(crate) fn handler(
        &self,
        commands: impl Fn(Invoke<Runtime>) -> bool + Send + Sync + 'static,
    ) -> impl Fn(Invoke<Runtime>) -> bool + Send + Sync + 'static {
        let commands = Arc::new(commands);
        let (send, sent) = mpsc::channel::<(Invoke<Runtime>, UnderWay)>();
        let run = commands.clone();
        std::thread::Builder::new()
            .name("in order".into())
            .spawn(move || {
                // Some of them start work on the app's runtime.
                let runtime = tauri::async_runtime::handle();
                let _entered = runtime.inner().enter();
                for (invoke, under_way) in sent {
                    let (command, answer) =
                        (invoke.message.command().to_owned(), invoke.resolver.clone());
                    // One that fails this way holds up none of the next.
                    if catch_unwind(AssertUnwindSafe(|| run(invoke))).is_err() {
                        answer.reject(format!("{command} failed: the app has a fault"));
                    }
                    if START.contains(&command.as_str()) {
                        runtime.inner().spawn(async move {
                            tokio::time::sleep(START_WAIT).await;
                            drop(under_way);
                        });
                    }
                }
            })
            .expect("the system starts a thread");
        let all = self.clone();
        move |invoke| {
            let command = invoke.message.command();
            if !RUN.contains(&command) && !START.contains(&command) {
                return commands(invoke);
            }
            // The thread is there as long as the app, and this with it.
            let _ = send.send((invoke, all.under_way()));
            true
        }
    }

    /// An edit that the app, as it quits, waits for until the answer is
    /// dropped.
    pub(crate) fn under_way(&self) -> UnderWay {
        *self.0.lock() += 1;
        UnderWay(self.0.clone())
    }

    /// Waits for the commands sent so far, for at most `at_most`. Whether
    /// they are done.
    fn finish(&self, at_most: Duration) -> bool {
        let (left, _) = self
            .0
            .none
            .wait_timeout_while(self.0.lock(), at_most, |left| *left > 0)
            .unwrap_or_else(PoisonError::into_inner);
        *left == 0
    }

    /// The app is closing: an edit under way is written to its end, and the
    /// ones sent after it are made, if the disk answers in time.
    pub(crate) fn finish_with_the_app(&self) {
        if !self.finish(QUIT_WAIT) {
            eprintln!("some changes were not written when the app closed: the disk did not answer");
        }
    }
}
