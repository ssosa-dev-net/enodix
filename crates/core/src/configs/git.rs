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

use std::collections::HashSet;
use std::fs;
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::Ordering;
use std::sync::{mpsc, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use serde::Serialize;

use super::{mask_config, version_entries, version_path, ConfigStore, MaskRules};
use crate::workspace::HostId;

/// The extension of a host's file in the repository.
pub const GIT_FILE_EXTENSION: &str = "cfg";

/// How long one `git` call may take before it is killed.
pub const GIT_TIMEOUT: Duration = Duration::from_secs(60);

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
        /// Lines of the changed files that the masking check found a
        /// value on that the rules had left (#346): masked as well, but a
        /// rule may be missing. Empty when masking is off.
        #[serde(rename = "mayHoldSecret", skip_serializing_if = "Vec::is_empty")]
        may_hold_secret: Vec<MayHoldSecret>,
    },
    /// Every one of the `hosts` hosts' files is in the repository as it is:
    /// nothing was committed.
    Unchanged { hosts: usize },
    /// The repository could not be used, for `reason`.
    Failed { reason: String },
}

/// The lines of one file in the git store that may hold a secret the
/// masking rules missed (#346).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct MayHoldSecret {
    /// The file's path in the repository.
    pub file: String,
    /// Its lines, counted from 1.
    pub lines: Vec<usize>,
}

impl GitOutcome {
    /// One line for the user.
    pub fn summary(&self) -> String {
        match self {
            Self::Committed {
                commit,
                hosts,
                files,
                may_hold_secret,
            } => {
                let mut text = format!(
                    "Committed {commit} to the git store: {} of {hosts} host{} changed.",
                    files.len(),
                    if *hosts == 1 { "" } else { "s" },
                );
                if !may_hold_secret.is_empty() {
                    text.push_str(&format!(
                        " May hold a secret (masked by the check, worth a look): {}.",
                        may_hold_secret_text(may_hold_secret)
                    ));
                }
                text
            }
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

    /// How long one `git` call may take before it is killed and the run
    /// reported as failed: [`GIT_TIMEOUT`] as it starts. Clones share it.
    pub fn set_git_timeout(&self, timeout: Duration) {
        *self
            .git_timeout
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = timeout;
    }

    /// Whether what the git store commits has its secrets masked
    /// ([`super::mask_secrets`]): on as it starts, because a repository is
    /// meant to be read and shared. The kept versions stay as they are.
    /// Clones share it.
    pub fn set_git_masking(&self, masked: bool) {
        self.git_mask.store(masked, Ordering::Relaxed);
    }

    /// The setting of [`ConfigStore::set_git_masking`].
    pub fn git_masking(&self) -> bool {
        self.git_mask.load(Ordering::Relaxed)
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
        let hosts: Vec<(HostId, MaskRules)> = hosts
            .iter()
            .map(|host| (host.clone(), MaskRules::default()))
            .collect();
        self.commit_run_masking(workspace, &hosts, label)
    }

    /// [`ConfigStore::commit_run`] with each host's own masking rules (its
    /// platform's, [`MaskRules::of`]), used when masking is on.
    pub fn commit_run_masking(
        &self,
        workspace: &str,
        hosts: &[(HostId, MaskRules)],
        label: &str,
    ) -> Option<GitOutcome> {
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
        hosts: &[(HostId, MaskRules)],
        label: &str,
    ) -> Result<GitOutcome, String> {
        let git = Git {
            repository,
            timeout: *self
                .git_timeout
                .lock()
                .unwrap_or_else(PoisonError::into_inner),
        };
        check_repository(&git)?;
        // One run at a time in a repository: git itself would refuse the
        // second one's index lock.
        let _git = self
            .git_running
            .lock()
            .unwrap_or_else(PoisonError::into_inner);

        let masked = self.git_masking();
        let mut paths = Vec::new();
        let mut flagged = Vec::new();
        {
            let _saving = self.saving.lock().unwrap_or_else(PoisonError::into_inner);
            for (host, rules) in hosts {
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
                let text = if masked {
                    let masked = mask_config(&String::from_utf8_lossy(&text), rules);
                    if !masked.may_hold_secret.is_empty() {
                        flagged.push(MayHoldSecret {
                            file: relative.clone(),
                            lines: masked.may_hold_secret,
                        });
                    }
                    masked.text.into_bytes()
                } else {
                    text
                };
                write_if_changed(repository, &relative, &text)?;
                paths.push(relative);
            }
        }
        let count = paths.len();
        if count == 0 {
            return Ok(GitOutcome::Unchanged { hosts: 0 });
        }
        let own = nul_separated(&paths);
        git.run(&["add", FROM_STDIN, NUL], Some(&own))?;
        match self.commit_added(&git, &paths, &own, label) {
            Ok(GitOutcome::Committed {
                commit,
                hosts,
                files,
                ..
            }) => {
                // Only what this commit changed: the rest was reported
                // when it was committed.
                flagged.retain(|flag| files.contains(&flag.file));
                Ok(GitOutcome::Committed {
                    commit,
                    hosts,
                    files,
                    may_hold_secret: flagged,
                })
            }
            Ok(outcome) => Ok(outcome),
            Err(error) => {
                // Nothing of ours is left staged in the user's index.
                let _ = git.run(&["reset", "-q", FROM_STDIN, NUL], Some(&own));
                Err(error)
            }
        }
    }

    /// Commits what `git add` staged of `paths`.
    fn commit_added(
        &self,
        git: &Git,
        paths: &[String],
        own: &[u8],
        label: &str,
    ) -> Result<GitOutcome, String> {
        let count = paths.len();
        // Every staged file, the user's too: ours are picked out here, so
        // that no path rides on the command line.
        let ours: HashSet<&str> = paths.iter().map(String::as_str).collect();
        let changed: Vec<String> = git
            .run(
                &["diff", "--cached", "--name-only", "-z", "--relative"],
                None,
            )?
            .split('\0')
            .filter(|name| ours.contains(name))
            .map(str::to_string)
            .collect();
        if changed.is_empty() {
            return Ok(GitOutcome::Unchanged { hosts: count });
        }
        let stamp = chrono::DateTime::format(&(self.clock.0)(), "%Y-%m-%d %H:%M:%SZ");
        let subject = format!(
            "{label} {stamp}: {count} host(s), {} changed",
            changed.len()
        );
        // The message rides on the command line: a long list is cut.
        let mut body = changed
            .iter()
            .take(MESSAGE_FILES)
            .map(String::as_str)
            .collect::<Vec<_>>()
            .join("\n");
        if changed.len() > MESSAGE_FILES {
            body.push_str(&format!("\n... and {} more", changed.len() - MESSAGE_FILES));
        }
        git.run(
            &["commit", "-m", &subject, "-m", &body, FROM_STDIN, NUL],
            Some(own),
        )?;
        let id = git
            .run(&["rev-parse", "--short", "HEAD"], None)?
            .trim()
            .to_string();
        Ok(GitOutcome::Committed {
            commit: id,
            hosts: count,
            files: changed,
            may_hold_secret: Vec::new(),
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

/// `r1.cfg line 4, r2.cfg lines 2, 9`.
fn may_hold_secret_text(flags: &[MayHoldSecret]) -> String {
    flags
        .iter()
        .map(|flag| {
            let lines: Vec<String> = flag.lines.iter().map(usize::to_string).collect();
            format!(
                "{} line{} {}",
                flag.file,
                if flag.lines.len() == 1 { "" } else { "s" },
                lines.join(", ")
            )
        })
        .collect::<Vec<_>>()
        .join("; ")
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
fn check_repository(git: &Git) -> Result<(), String> {
    let repository = git.repository;
    if !repository.is_dir() {
        return Err(format!("{} is not a folder", repository.display()));
    }
    match git.run(&["rev-parse", "--is-inside-work-tree"], None) {
        Ok(answer) if answer.trim() == "true" => Ok(()),
        Ok(_) => Err(format!(
            "{} is not a git repository with a working tree",
            repository.display()
        )),
        Err(error)
            if error.starts_with("git is not installed")
                || error.starts_with("git did not finish") =>
        {
            Err(error)
        }
        Err(_) => Err(format!(
            "{} is not a git repository (run git init there first)",
            repository.display()
        )),
    }
}

/// How many changed files a commit message lists.
const MESSAGE_FILES: usize = 50;

/// `git`'s options to read the pathspecs from its standard input.
const FROM_STDIN: &str = "--pathspec-from-file=-";
const NUL: &str = "--pathspec-file-nul";

/// Environment variables that would point git somewhere else than the
/// repository named.
const INHERITED: [&str; 8] = [
    "GIT_DIR",
    "GIT_WORK_TREE",
    "GIT_INDEX_FILE",
    "GIT_OBJECT_DIRECTORY",
    "GIT_ALTERNATE_OBJECT_DIRECTORIES",
    "GIT_CEILING_DIRECTORIES",
    "GIT_NAMESPACE",
    "GIT_COMMON_DIR",
];

/// Paths as `git --pathspec-from-file=- --pathspec-file-nul` reads them.
fn nul_separated(paths: &[String]) -> Vec<u8> {
    let mut bytes = Vec::new();
    for path in paths {
        bytes.extend_from_slice(path.as_bytes());
        bytes.push(0);
    }
    bytes
}

/// Where `git` runs and for how long it may.
struct Git<'a> {
    repository: &'a Path,
    timeout: Duration,
}

impl Git<'_> {
    /// Runs `git` in the repository with the user's own configuration; its
    /// output, or what it said when it failed. Pathspecs are literal (a host
    /// called `r[1]` is not a pattern); `stdin` is what git reads (pathspecs,
    /// NUL separated), never a terminal; a call that outlives the timeout is
    /// killed.
    fn run(&self, args: &[&str], stdin: Option<&[u8]>) -> Result<String, String> {
        let mut command = Command::new("git");
        command
            .arg("--literal-pathspecs")
            .args(["-c", "core.quotepath=off"])
            .arg("-C")
            .arg(self.repository)
            .args(args)
            .env("GIT_TERMINAL_PROMPT", "0")
            .stdin(if stdin.is_some() {
                Stdio::piped()
            } else {
                Stdio::null()
            })
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        // The repository is the one named, whatever the app was started with.
        for name in INHERITED {
            command.env_remove(name);
        }
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            command.creation_flags(crate::process::NO_WINDOW);
        }
        let mut child = command.spawn().map_err(|error| {
            if error.kind() == io::ErrorKind::NotFound {
                "git is not installed (or is not on the PATH)".to_string()
            } else {
                format!("git could not be started: {error}")
            }
        })?;
        if let (Some(bytes), Some(mut pipe)) = (stdin, child.stdin.take()) {
            let bytes = bytes.to_vec();
            // A thread, so that a git that stops reading cannot hold us.
            thread::spawn(move || {
                let _ = pipe.write_all(&bytes);
            });
        }
        let out = drain(child.stdout.take());
        let err = drain(child.stderr.take());
        let deadline = Instant::now() + self.timeout;
        let status = loop {
            match child.try_wait() {
                Ok(Some(status)) => break status,
                Ok(None) if Instant::now() >= deadline => {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err(format!(
                        "git did not finish within {} s (a hook or a signing prompt?)",
                        self.timeout.as_secs()
                    ));
                }
                Ok(None) => thread::sleep(Duration::from_millis(10)),
                Err(error) => return Err(format!("git could not be waited for: {error}")),
            }
        };
        // A hook that outlives git keeps the pipes open: do not wait for it.
        let stdout = out.recv_timeout(Duration::from_secs(5)).unwrap_or_default();
        let stderr = err.recv_timeout(Duration::from_secs(5)).unwrap_or_default();
        if status.success() {
            return Ok(String::from_utf8_lossy(&stdout).into_owned());
        }
        let said = String::from_utf8_lossy(&stderr);
        let said = said.trim();
        let said = if said.is_empty() {
            String::from_utf8_lossy(&stdout).trim().to_string()
        } else {
            said.to_string()
        };
        Err(format!(
            "git {} failed: {said}",
            args.first().unwrap_or(&"")
        ))
    }
}

/// Reads `pipe` to its end on a thread of its own.
fn drain(pipe: Option<impl Read + Send + 'static>) -> mpsc::Receiver<Vec<u8>> {
    let (tx, rx) = mpsc::channel();
    thread::spawn(move || {
        let mut bytes = Vec::new();
        if let Some(mut pipe) = pipe {
            let _ = pipe.read_to_end(&mut bytes);
        }
        let _ = tx.send(bytes);
    });
    rx
}
