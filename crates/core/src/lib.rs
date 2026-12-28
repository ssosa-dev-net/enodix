//! The UI-free core of enodix.
//!
//! All behaviour lives in this crate. The Tauri shell is a thin adapter over
//! its public API and the interface only renders; that public API is also the
//! single test seam (see `CONTRIBUTING.md`: tests check what a user would see,
//! through this API).

pub mod activity;
pub mod app_state;
pub mod approvals;
pub mod checks;
pub mod configs;
pub mod credentials;
pub mod data_folders;
pub mod diff;
mod downloaded;
pub mod enrich;
pub mod export;
pub mod files;
#[cfg(any(test, fuzzing))]
pub mod fuzzing;
pub mod guard;
pub mod highlight;
pub mod history;
pub mod import;
pub mod inventory;
pub mod job;
pub mod keymap;
pub mod keys;
pub mod known_hosts;
pub mod launch;
pub mod layout;
pub mod logging;
mod names;
pub mod neighbours;
pub mod nettools;
pub mod opener;
mod past_prompt;
pub mod paste;
mod plain_file;
pub mod platform;
pub mod policy;
pub mod preferences;
pub mod private;
mod process;
pub mod python;
pub mod quick;
pub mod retention;
pub mod schedule;
pub mod script_sessions;
pub mod scrollback;
pub mod serve;
pub mod session;
mod settings_file;
pub mod steps;
pub mod tables;
pub mod template;
pub mod tunnel;
pub mod update;
pub mod workspace;
