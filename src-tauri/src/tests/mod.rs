//! The shell's own tests (#70): the app as `run` builds it, its state, its
//! main window and every command, on Tauri's mock runtime. No window shows
//! and no webview runs; commands are called through the same IPC the
//! interface uses, with the same arguments, and the channels it would pass
//! come back here instead of to a page.
//!
//! `app` is the harness, `sessions` opens each kind of session through
//! `session_open`, `workspace_lock` checks that nothing that locks the
//! workspace is called while it is held, `made_for` that a command which
//! names something of a workspace says which, `in_order` that the main thread
//! waits for no change of the workspace, `window_commands` that each window is
//! refused what its page does not use. The test servers are the core's
//! (`crates/core/tests/support`).

#[path = "../../../crates/core/tests/support/mod.rs"]
mod support;
#[path = "../../../crates/core/tests/support/syslog.rs"]
mod syslog;

mod agent;
mod app;
mod approvals;
mod changed_on_disk;
mod checks;
mod drag_out;
mod file_jobs;
mod files;
mod folder_delete;
mod forwards;
mod ftp;
mod imports;
mod in_order;
mod job_records;
mod jumps;
mod layouts;
mod lost_comments;
mod made_for;
mod neighbours;
mod nettools;
mod paste;
mod policy;
mod python;
mod retention;
mod run_retention;
mod schedules;
mod scripts;
mod secret_managers;
mod sessions;
mod sftp;
#[cfg(unix)]
mod slow_files;
mod test_run;
mod tftp;
mod updater;
mod vault_lock;
mod window_commands;
mod workspace_lock;
