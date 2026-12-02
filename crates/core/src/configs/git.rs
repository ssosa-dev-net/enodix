//! The git store (#163, part 3): the newest configuration of each host a
//! backup run kept, written into a git repository the user names, one file
//! per host and one commit per run.
//!
//! The repository is the user's: it is found with the system `git` (their
//! own configuration, hooks and signing apply as they are), only the files
//! of the run are committed (`git commit -- paths`, so anything else in the
//! working tree or the index stays as it was) and nothing is ever pushed.
//! A failure here never fails a backup: it comes back as
//! [`GitOutcome::Failed`] for the caller to report.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::PoisonError;

use serde::Serialize;

use super::{version_entries, version_path, ConfigStore};
use crate::workspace::HostId;

/// The extension of a host's file in the repository.
pub const GIT_FILE_EXTENSION: &str = "cfg";

/// What [`ConfigStore::commit_run`] did.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum GitOutcome {
    /// One commit holds `files` (their paths in the repository, those that
    /// changed) out of `hosts` hosts backed up.
    Committed {
        commit: String,
        hosts: usize,
        files: Vec<String>,
    },
    /// Every one of the `hosts` hosts' files is in the repository as it is:
    /// nothing was committed.
    Unchanged { hosts: usize },
    /// The repository could not be used, for `reason`.
    Failed { reason: String },
}

impl GitOutcome {
    /// One line for the user.
    pub fn summary(&self) -> String {
        match self {
            Self::Committed {
                commit,
                hosts,
                files,
            } => format!(
                "Committed {commit} to the git store: {} of {hosts} host{} changed.",
                files.len(),
                if *hosts == 1 { "" } else { "s" },
            ),
            Self::Unchanged { hosts } => format!(
                "Nothing to commit to the git store: {hosts} host{} unchanged.",
                if *hosts == 1 { "" } else { "s" },
            ),
            Self::Failed { reason } => format!("The git store was not updated: {reason}"),
        }
    }
}

impl ConfigStore {
    /// Names the git repository (a folder on this computer) the newest
    /// version of every backed-up host is written to after each run, or
    /// none: off, as it starts. Clones share it.
    pub fn set_git_repository(&self, folder: Option<PathBuf>) {
        *self.git.lock().unwrap_or_else(PoisonError::into_inner) = folder;
    }

    /// The repository set with [`ConfigStore::set_git_repository`].
    pub fn git_repository(&self) -> Option<PathBuf> {
        self.git
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// Writes the newest version of each of `hosts` (hosts with none are
    /// left out) into the git repository and commits them in one commit
    /// named after `label` and the time; `None` when no repository is set.
    /// Blocks while `git` runs: call it from a blocking thread.
    pub fn commit_run(&self, workspace: &str, hosts: &[HostId], label: &str) -> Option<GitOutcome> {
        let repository = self.git_repository()?;
        Some(
            self.commit_run_in(&repository, workspace, hosts, label)
                .unwrap_or_else(|reason| GitOutcome::Failed { reason }),
        )
    }

    fn commit_run_in(
        &self,
        repository: &Path,
        workspace: &str,
        hosts: &[HostId],
        label: &str,
    ) -> Result<GitOutcome, String> {
        check_repository(repository)?;
        // One run at a time in a repository: git itself would refuse the
        // second one's index lock.
        let _git = self
            .git_running
            .lock()
            .unwrap_or_else(PoisonError::into_inner);

        let mut paths = Vec::new();
        {
            let _saving = self.saving.lock().unwrap_or_else(PoisonError::into_inner);
            for host in hosts {
                let folder = self
                    .host_folder(workspace, host)
                    .map_err(|e| e.to_string())?;
                let Some((newest, _)) = version_entries(&folder)
                    .map_err(|e| e.to_string())?
                    .into_iter()
                    .next()
                else {
                    continue;
                };
                let path = version_path(&folder, &newest);
                let text = fs::read(&path).map_err(|e| format!("{}: {e}", path.display()))?;
                let relative = self.repository_path(workspace, host, &folder)?;
                write_if_changed(repository, &relative, &text)?;
                paths.push(relative);
            }
        }
        let count = paths.len();
        if count == 0 {
            return Ok(GitOutcome::Unchanged { hosts: 0 });
        }
        let mut add = vec!["add", "--"];
        add.extend(paths.iter().map(String::as_str));
        git(repository, &add)?;
        let mut staged = vec!["diff", "--cached", "--name-only", "--"];
        staged.extend(paths.iter().map(String::as_str));
        let changed: Vec<String> = git(repository, &staged)?
            .lines()
            .map(|line| line.trim().to_string())
            .filter(|line| !line.is_empty())
            .collect();
        if changed.is_empty() {
            return Ok(GitOutcome::Unchanged { hosts: count });
        }
        let stamp = chrono::DateTime::format(&(self.clock.0)(), "%Y-%m-%d %H:%M:%SZ");
        let subject = format!(
            "{label} {stamp}: {count} host(s), {} changed",
            changed.len()
        );
        let body = changed.join("\n");
        let mut commit = vec!["commit", "-m", &subject, "-m", &body, "--"];
        commit.extend(paths.iter().map(String::as_str));
        git(repository, &commit)?;
        let id = git(repository, &["rev-parse", "--short", "HEAD"])?
            .trim()
            .to_string();
        Ok(GitOutcome::Committed {
            commit: id,
            hosts: count,
            files: changed,
        })
    }

    /// `<tree path>/<host folder>.cfg`, with `/` whatever the system.
    fn repository_path(
        &self,
        workspace: &str,
        host: &HostId,
        folder: &Path,
    ) -> Result<String, String> {
        let relative = folder
            .strip_prefix(self.root().join(workspace))
            .map_err(|_| format!("{host} has no place in the git store"))?;
        let mut parts: Vec<String> = relative
            .components()
            .map(|part| part.as_os_str().to_string_lossy().into_owned())
            .collect();
        let file = parts
            .pop()
            .ok_or_else(|| format!("{host} has no place in the git store"))?;
        parts.push(format!("{file}.{GIT_FILE_EXTENSION}"));
        Ok(parts.join("/"))
    }
}

/// Writes `text` to `relative` in `repository` unless it is there already.
fn write_if_changed(repository: &Path, relative: &str, text: &[u8]) -> Result<(), String> {
    let path = relative
        .split('/')
        .fold(repository.to_path_buf(), |path, part| path.join(part));
    match fs::read(&path) {
        Ok(kept) if kept == text => return Ok(()),
        Ok(_) => {}
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => return Err(format!("{}: {error}", path.display())),
    }
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("{}: {e}", parent.display()))?;
    }
    fs::write(&path, text).map_err(|e| format!("{}: {e}", path.display()))
}

/// Why `repository` cannot be committed to, if it cannot.
fn check_repository(repository: &Path) -> Result<(), String> {
    if !repository.is_dir() {
        return Err(format!("{} is not a folder", repository.display()));
    }
    match git(repository, &["rev-parse", "--is-inside-work-tree"]) {
        Ok(answer) if answer.trim() == "true" => Ok(()),
        Ok(_) => Err(format!(
            "{} is not a git repository with a working tree",
            repository.display()
        )),
        Err(error) if error.starts_with("git is not installed") => Err(error),
        Err(_) => Err(format!(
            "{} is not a git repository (run git init there first)",
            repository.display()
        )),
    }
}

/// Runs `git` in `repository` with the user's own configuration; its
/// output, or what it said when it failed.
fn git(repository: &Path, args: &[&str]) -> Result<String, String> {
    let mut command = Command::new("git");
    command
        .args(["-c", "core.quotepath=off"])
        .arg("-C")
        .arg(repository)
        .args(args)
        .env("GIT_TERMINAL_PROMPT", "0")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(crate::process::NO_WINDOW);
    }
    let output = command.output().map_err(|error| {
        if error.kind() == io::ErrorKind::NotFound {
            "git is not installed (or is not on the PATH)".to_string()
        } else {
            format!("git could not be started: {error}")
        }
    })?;
    if output.status.success() {
        return Ok(String::from_utf8_lossy(&output.stdout).into_owned());
    }
    let said = String::from_utf8_lossy(&output.stderr);
    let said = said.trim();
    let said = if said.is_empty() {
        String::from_utf8_lossy(&output.stdout).trim().to_string()
    } else {
        said.to_string()
    };
    Err(format!(
        "git {} failed: {said}",
        args.first().unwrap_or(&"")
    ))
}
