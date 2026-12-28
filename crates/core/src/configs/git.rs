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
//!
//! The repository may be shared, so what is in it is not trusted (#358):
//! the folder named must be the top of its own work tree, and each host's file is written without
//! following a link, junction or hard link on the way
//! ([`crate::serve::names`]); one in the way fails that host's file, with
//! the reason, and the others are committed.
//!
//! A folder inside another repository commits into that one, and what is
//! committed may be pushed from there. So it is refused until the user, told
//! so in Preferences, allowed that folder of that repository on this computer
//! ([`ConfigStore::outer_repository`], [`GitFolderKey`]). That repository is
//! one the user works in: nothing is written while it is in the middle of a
//! merge, a rebase or the like, or on no branch ([`why_not_now`]).
//!
//! A file is named after the host's place in its workspace, so one
//! repository takes one workspace (#531): each names its own
//! ([`GitRepositories`]), and the first to write into a repository is
//! recorded in git's own folder ([`WORKSPACE_MARK`]); another is refused.

use std::collections::{BTreeMap, HashSet};
use std::fs;
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::Ordering;
use std::sync::{mpsc, PoisonError};
use std::thread;
use std::time::{Duration, Instant, SystemTime};

use serde::{Deserialize, Serialize};

use super::{mask_config, version_entries, version_path, ConfigStore, MaskRules};
use crate::approvals::GitFolderKey;
use crate::serve::names::{self, NameRefusal};
use crate::workspace::HostId;

/// The extension of a host's file in the repository.
pub const GIT_FILE_EXTENSION: &str = "cfg";

/// How long one `git` call may take before it is stopped.
pub const GIT_TIMEOUT: Duration = Duration::from_secs(60);

/// How many characters of what git says of a failure are given.
const MAX_SAID: usize = 2000;

/// How long a `git` that was asked to stop has to clean up after itself
/// before it is killed (#531).
#[cfg(unix)]
const GIT_STOP_GRACE: Duration = Duration::from_secs(5);

/// The file in git's own folder (never committed) that holds the id of the
/// workspace whose configurations the repository takes (#531).
const WORKSPACE_MARK: &str = "enodix-workspace";

/// The git repositories (folders on this computer) backup runs are
/// committed to, by workspace (#531).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct GitRepositories {
    /// For a workspace that is not in `own`: none, as it starts.
    pub others: Option<PathBuf>,
    /// By workspace id; `None`: that workspace is committed nowhere.
    pub own: BTreeMap<String, Option<PathBuf>>,
}

impl GitRepositories {
    /// The repository of the workspace with the id `workspace`, if any.
    pub fn of(&self, workspace: &str) -> Option<&Path> {
        match self.own.get(workspace) {
            Some(own) => own.as_deref(),
            None => self.others.as_deref(),
        }
    }
}

/// The repository around a folder that is not the top of one.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OuterRepository {
    /// The folder, links followed (but for one that a link kept in another
    /// repository leads to: as the user named it).
    pub folder: String,
    /// The top folder of the repository it is in; `folder` itself when that
    /// is a submodule.
    pub repository: String,
    /// The user allowed commits from the one into the other.
    pub approved: bool,
}

/// What [`ConfigStore::commit_run`] did. Kept with the run (#532).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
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
        #[serde(
            default,
            rename = "mayHoldSecret",
            skip_serializing_if = "Vec::is_empty"
        )]
        may_hold_secret: Vec<MayHoldSecret>,
        /// The hosts' files that could not be written, and why (#358).
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        refused: Vec<RefusedFile>,
    },
    /// Every one of the `hosts` hosts' files that could be written is in
    /// the repository as it is: nothing was committed.
    Unchanged {
        hosts: usize,
        /// The hosts' files that could not be written, and why (#358).
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        refused: Vec<RefusedFile>,
    },
    /// The repository could not be used, for `reason`.
    Failed { reason: String },
}

/// A host's file the git store did not write (#358): a link, junction or
/// hard link in its way, say.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RefusedFile {
    /// The file's path in the repository.
    pub file: String,
    /// Why, for the user.
    pub reason: String,
}

/// The lines of one file in the git store that may hold a secret the
/// masking rules missed (#346).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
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
                refused,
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
                text + &refused_text(refused)
            }
            Self::Unchanged { hosts, refused } => {
                format!(
                    "Nothing to commit to the git store: {hosts} host{} unchanged.",
                    if *hosts == 1 { "" } else { "s" },
                ) + &refused_text(refused)
            }
            Self::Failed { reason } => format!("The git store was not updated: {reason}"),
        }
    }
}

impl ConfigStore {
    /// Names the git repositories the newest version of every backed-up
    /// host is written to after each run, by workspace: none, as it starts.
    /// Clones share them.
    pub fn set_git_repositories(&self, repositories: GitRepositories) {
        *self.git.lock().unwrap_or_else(PoisonError::into_inner) = repositories;
    }

    /// [`ConfigStore::set_git_repositories`] with one folder, or none, for
    /// whichever workspace is backed up. The first one keeps it.
    pub fn set_git_repository(&self, folder: Option<PathBuf>) {
        self.set_git_repositories(GitRepositories {
            others: folder,
            own: BTreeMap::new(),
        });
    }

    /// How long one `git` call may take before it is stopped and the run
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

    /// The repository the workspace with the id `workspace` is committed
    /// to ([`ConfigStore::set_git_repositories`]).
    pub fn git_repository(&self, workspace: &str) -> Option<PathBuf> {
        self.git
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .of(workspace)
            .map(Path::to_path_buf)
    }

    fn git_in<'a>(&self, repository: &'a Path) -> Git<'a> {
        Git {
            repository,
            timeout: *self
                .git_timeout
                .lock()
                .unwrap_or_else(PoisonError::into_inner),
        }
    }

    /// The repository that backups into `folder` would be committed to, when
    /// that is one around it and not its own (`None`): the user is told and
    /// asked before the first commit. An error is why `folder` cannot be
    /// used at all. Blocks while `git` runs.
    pub fn outer_repository(&self, folder: &Path) -> Result<Option<OuterRepository>, String> {
        let place = check_repository(&self.git_in(folder))?;
        Ok(place.outer.map(|key| OuterRepository {
            approved: self.approvals.git_folder_approved(&key),
            folder: key.folder,
            repository: key.repository,
        }))
    }

    /// Allows commits from `folder` into the repository around it, as
    /// [`ConfigStore::outer_repository`] showed the two to the user: refused
    /// when they are others by now. Blocks while `git` runs.
    pub fn approve_outer_repository(&self, folder: &str, repository: &str) -> Result<(), String> {
        let shown = GitFolderKey {
            folder: folder.to_string(),
            repository: repository.to_string(),
        };
        let place = check_repository(&self.git_in(Path::new(folder)))?;
        if place.outer.as_ref() != Some(&shown) {
            return Err(format!(
                "{folder} is no longer a folder of the git repository {repository}"
            ));
        }
        self.approvals
            .approve_git_folder(shown)
            .map_err(|error| format!("the approval could not be kept: {error}"))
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
        let repository = self.git_repository(workspace)?;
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
        // One run at a time in a repository: git itself would refuse the
        // second one's index lock. Before anything is checked, so that what
        // was found and allowed still holds after the wait.
        let _git = self
            .git_running
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let git = self.git_in(repository);
        let Place { root, outer } = check_repository(&git)?;
        if let Some(key) = &outer {
            if !self.approvals.git_folder_approved(key) {
                let what = if key.folder == key.repository {
                    "is a submodule of another git repository,".into()
                } else if Path::new(&key.folder).starts_with(&key.repository) {
                    format!("is inside another git repository, {},", key.repository)
                } else {
                    format!(
                        "goes through a link, kept in one git repository, into another, {},",
                        key.repository
                    )
                };
                return Err(format!(
                    "{} {what} and committing there has not been allowed: allow it in the app, \
                     in Settings under Config git store, or choose another folder there",
                    repository.display()
                ));
            }
        }
        let git_folder = git.folder("--absolute-git-dir")?;
        if let Some(key) = &outer {
            if let Some(why) = why_not_now(&git, &git_folder)? {
                return Err(format!(
                    "the git repository {} {why}. Finish that first: the next backup that finds \
                     it ready commits what is new",
                    key.repository
                ));
            }
        }
        claim_repository(repository, &git_folder, workspace)?;
        let locks = Locks::of(&git, &git_folder)?;

        let masked = self.git_masking();
        let mut paths = Vec::new();
        let mut flagged = Vec::new();
        let mut refused = Vec::new();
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
                let (text, lines) = if masked {
                    let masked = mask_config(&String::from_utf8_lossy(&text), rules);
                    (masked.text.into_bytes(), masked.may_hold_secret)
                } else {
                    (text, Vec::new())
                };
                if let Err(reason) = write_if_changed(&root, &relative, &text) {
                    refused.push(RefusedFile {
                        file: relative,
                        reason,
                    });
                    continue;
                }
                if !lines.is_empty() {
                    flagged.push(MayHoldSecret {
                        file: relative.clone(),
                        lines,
                    });
                }
                paths.push(relative);
            }
        }
        let hosts = paths.len() + refused.len();
        if paths.is_empty() {
            if !refused.is_empty() {
                return Err(format!(
                    "no host's file could be written:{}",
                    refused_list(&refused)
                ));
            }
            return Ok(GitOutcome::Unchanged { hosts: 0, refused });
        }
        let own = nul_separated(&paths);
        let added = git.change(&locks, &["add", FROM_STDIN, NUL], &own);
        match added.and_then(|_| self.commit_added(&git, &locks, &paths, hosts, &own, label)) {
            Ok(Some((commit, files))) => {
                // Only what this commit changed: the rest was reported
                // when it was committed.
                flagged.retain(|flag| files.contains(&flag.file));
                Ok(GitOutcome::Committed {
                    commit,
                    hosts,
                    files,
                    may_hold_secret: flagged,
                    refused,
                })
            }
            Ok(None) => Ok(GitOutcome::Unchanged {
                hosts: paths.len(),
                refused,
            }),
            Err(error) => {
                // Nothing of ours is left staged in the user's index.
                let _ = git.change(&locks, &["reset", "-q", FROM_STDIN, NUL], &own);
                Err(error)
            }
        }
    }

    /// Commits what `git add` staged of `paths`, for a run of `count`
    /// hosts: the commit and the files it changed, or `None` when none did.
    fn commit_added(
        &self,
        git: &Git,
        locks: &Locks,
        paths: &[String],
        count: usize,
        own: &[u8],
        label: &str,
    ) -> Result<Option<(String, Vec<String>)>, String> {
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
            return Ok(None);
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
        git.change(
            locks,
            &["commit", "-m", &subject, "-m", &body, FROM_STDIN, NUL],
            own,
        )?;
        let id = git
            .run(&["rev-parse", "--short", "HEAD"], None)?
            .trim()
            .to_string();
        Ok(Some((id, changed)))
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

/// ` Not written: Site/r1.cfg (a link or junction is in its way).`, or
/// nothing.
fn refused_text(refused: &[RefusedFile]) -> String {
    if refused.is_empty() {
        return String::new();
    }
    format!(" Not written:{}.", refused_list(refused))
}

/// ` Site/r1.cfg (why); Site/r2.cfg (why)`.
fn refused_list(refused: &[RefusedFile]) -> String {
    let list = refused
        .iter()
        .map(|refused| format!("{} ({})", refused.file, refused.reason))
        .collect::<Vec<_>>()
        .join("; ");
    format!(" {list}")
}

/// Writes `text` to `relative` (`/` separated) in the repository whose
/// canonical folder is `root`, unless it is there already. Nothing on the
/// way is followed: a link, junction or hard link in the way, a part that
/// names git's own folder, is refused with the reason.
fn write_if_changed(root: &Path, relative: &str, text: &[u8]) -> Result<(), String> {
    let parts: Vec<&str> = relative.split('/').collect();
    let (name, folders) = parts.split_last().ok_or("an empty path")?;
    for part in &parts {
        if part.is_empty() || *part == "." || *part == ".." {
            return Err("a path that leaves the repository".into());
        }
        // `.git`, `.GIT` and, on Windows, `.git.` or `.git ` are all git's
        // own folder.
        if part
            .trim_end_matches(['.', ' '])
            .eq_ignore_ascii_case(".git")
        {
            return Err("a path inside git's own folder".into());
        }
    }
    let folder = names::open_folder_creating(root, folders).map_err(refusal_text)?;
    if names::read_plain_file(root, &folder, name)
        .map_err(refusal_text)?
        .is_some_and(|kept| kept == text)
    {
        return Ok(());
    }
    names::replace_file(root, &folder, name, text).map_err(refusal_text)
}

/// Why a host's file was not written, for the user.
fn refusal_text(refusal: NameRefusal) -> String {
    match refusal {
        NameRefusal::Link => "a link or junction is in its way".into(),
        NameRefusal::Outside => "it would be written outside the repository".into(),
        NameRefusal::HardLinked => "the file there has other hard links".into(),
        NameRefusal::NotAFile => "a folder is in the way of the file".into(),
        NameRefusal::NotFound => "a file is in the way of a folder".into(),
        other => other.reason(),
    }
}

/// Where a run is written and committed.
struct Place {
    /// The canonical folder the hosts' files are written to.
    root: PathBuf,
    /// Set when `root` is not the top of its work tree, or was chosen by
    /// another repository: a submodule, or a link kept there leads to it.
    outer: Option<GitFolderKey>,
}

/// Why `repository` cannot be committed to, if it cannot; else its place.
/// Whether an outer repository may be used is the caller's to ask.
fn check_repository(git: &Git) -> Result<Place, String> {
    let repository = git.repository;
    if !repository.is_absolute() {
        return Err(format!(
            "{} is not a full path: name the repository's folder from its drive or /",
            repository.display()
        ));
    }
    if !repository.is_dir() {
        return Err(format!("{} is not a folder", repository.display()));
    }
    let own_git_folder = || {
        format!(
            "{} is taken for git's own folder, as it or a folder around it holds HEAD, objects \
             and refs: what is in such a folder decides which programs git runs. Remove those \
             files, or choose another folder",
            repository.display()
        )
    };
    match git.run(&["rev-parse", "--is-inside-work-tree"], None) {
        Ok(answer) if answer.trim() == "true" => {}
        Ok(_) => {
            return Err(format!(
                "{} is not a git repository with a working tree",
                repository.display()
            ))
        }
        Err(error) if did_not_answer(&error) => return Err(error),
        Err(error) if error.contains(BARE_REPOSITORY) => return Err(own_git_folder()),
        Err(_) => {
            return Err(format!(
                "{} is not a git repository (run git init there first)",
                repository.display()
            ))
        }
    }
    let top = git.run(&["rev-parse", "--show-toplevel"], None)?;
    let top = top.trim_end_matches(['\r', '\n']);
    let canonical = |path: &Path| {
        fs::canonicalize(path).map_err(|error| format!("{}: {error}", path.display()))
    };
    let root = canonical(repository)?;
    // For a git too old to know that setting.
    if root.starts_with(canonical(&git.folder("--absolute-git-dir")?)?) {
        return Err(own_git_folder());
    }
    // A subfolder of some other repository (a home folder's dotfiles, say)
    // commits into that one.
    let top = canonical(Path::new(top))?;
    let outer = if top == root {
        // Whoever writes to a repository chooses its submodules, and where
        // they are pushed: one is asked about too, or it could be put in the
        // place of a folder that was allowed.
        if is_submodule(git)? {
            let folder = exact_text(&root)?;
            Some(GitFolderKey {
                repository: folder.clone(),
                folder,
            })
        } else if is_committed_link(git)? {
            // So may the links in it be chosen, and where they lead.
            Some(GitFolderKey {
                folder: exact_text(repository)?,
                repository: exact_text(&root)?,
            })
        } else {
            None
        }
    } else {
        Some(GitFolderKey {
            folder: exact_text(&root)?,
            repository: exact_text(&top)?,
        })
    };
    Ok(Place { root, outer })
}

/// Git's setting for which folders without a `.git` it takes for a repository.
const BARE_REPOSITORY: &str = "safe.bareRepository";

/// Whether `error` is of a `git` that could not be asked.
fn did_not_answer(error: &str) -> bool {
    error.starts_with("git is not installed") || error.starts_with("git did not finish")
}

/// Whether the folder is reached through a link that is itself a file of a
/// git repository: whoever writes to that one chooses where it leads.
fn is_committed_link(git: &Git) -> Result<bool, String> {
    let mut path = git.repository.to_path_buf();
    // More than any system follows.
    for _ in 0..64 {
        let mut on_the_way = PathBuf::new();
        let link = path.components().find_map(|part| {
            on_the_way.push(part);
            let about = on_the_way.symlink_metadata().ok()?;
            about.file_type().is_symlink().then(|| on_the_way.clone())
        });
        let Some(link) = link else {
            return Ok(false);
        };
        let (Some(folder), Some(name)) = (link.parent(), link.file_name()) else {
            return Ok(false);
        };
        let around = Git {
            repository: folder,
            timeout: git.timeout,
        };
        match around.run(&["ls-files", "--", &name.to_string_lossy()], None) {
            Ok(files) if !files.is_empty() => return Ok(true),
            Err(error) if did_not_answer(&error) => return Err(error),
            // The user's own link, in a repository or not.
            _ => {}
        }
        let to = fs::read_link(&link).map_err(|error| format!("{}: {error}", link.display()))?;
        let rest = path.strip_prefix(&link).unwrap_or(Path::new(""));
        path = folder.join(to).join(rest);
    }
    Ok(true)
}

/// Whether the work tree is a submodule. Git names the repository around it
/// only while that lists it; one taken out of that again keeps its own git
/// folder in the `modules` of the other's.
fn is_submodule(git: &Git) -> Result<bool, String> {
    let around = git.run(&["rev-parse", "--show-superproject-working-tree"], None)?;
    if !around.trim().is_empty() {
        return Ok(true);
    }
    let git_folder = git.folder("--absolute-git-dir")?;
    let mut parts = git_folder.components().map(|part| part.as_os_str());
    // Below it, as another work tree may be called so.
    Ok(parts.any(|part| part == ".git")
        && parts.any(|part| part == "modules")
        && parts.next().is_some())
}

/// The real path `path` as an approval keeps it and the user reads it:
/// without the `\\?\` it has on Windows. One that is not text would be
/// mistaken for another.
fn exact_text(path: &Path) -> Result<String, String> {
    let text = path
        .to_str()
        .ok_or_else(|| format!("{} has a name that is not valid text", path.display()))?;
    Ok(match text.strip_prefix(r"\\?\UNC\") {
        Some(share) => format!(r"\\{share}"),
        None => text.strip_prefix(r"\\?\").unwrap_or(text).to_string(),
    })
}

/// What a `git` that waits for the user leaves in its folder meanwhile.
const UNDER_WAY: [(&str, &str); 7] = [
    ("rebase-merge", "is in the middle of a rebase"),
    (
        "rebase-apply",
        "is in the middle of a rebase or of applying patches",
    ),
    ("MERGE_HEAD", "is in the middle of a merge"),
    ("CHERRY_PICK_HEAD", "is in the middle of a cherry-pick"),
    ("REVERT_HEAD", "is in the middle of a revert"),
    ("sequencer", "is in the middle of a cherry-pick or a revert"),
    ("BISECT_LOG", "is in the middle of a bisect"),
];

/// Why the user's own repository, whose git folder is `git_folder`, takes no
/// commit now, if so: one in the middle of a rebase would become part of it,
/// one on no branch would be lost at the next checkout, and `git add` would
/// mark a file in conflict as solved (one elsewhere in it makes `git diff
/// --relative` crash, seen with git 2.43). Any commit deletes the message that
/// a squash or a pick left for the one the user has yet to make.
fn why_not_now(git: &Git, git_folder: &Path) -> Result<Option<String>, String> {
    if let Some((_, what)) = UNDER_WAY
        .iter()
        .find(|(name, _)| is_there(&git_folder.join(name)))
    {
        return Ok(Some((*what).to_string()));
    }
    if git.run(&["symbolic-ref", "-q", "HEAD"], None).is_err() {
        return Ok(Some("is on no branch (a detached HEAD)".into()));
    }
    // Of the whole repository, wherever the folder is.
    let staged = |filter: &str| {
        git.run(&["diff", "--cached", "--name-only", filter], None)
            .map(|names| !names.is_empty())
    };
    if staged("--diff-filter=U")? {
        return Ok(Some("has files in conflict".into()));
    }
    // The message alone may be left of one that was given up.
    let prepared = ["SQUASH_MSG", "MERGE_MSG"];
    if prepared.iter().any(|name| is_there(&git_folder.join(name))) && staged("--no-renames")? {
        return Ok(Some("has a commit prepared that is not made yet".into()));
    }
    Ok(None)
}

/// Keeps the repository for the workspace with the id `workspace`, or says
/// why not: it holds another one's configurations, under the same file
/// names (#531). `git_folder` is git's own folder of this work tree.
fn claim_repository(repository: &Path, git_folder: &Path, workspace: &str) -> Result<(), String> {
    let mark = git_folder.join(WORKSPACE_MARK);
    let failed = |error: io::Error| format!("{}: {error}", mark.display());
    let owner = match fs::read_to_string(&mark) {
        Ok(owner) => owner,
        Err(error) if error.kind() == io::ErrorKind::NotFound => String::new(),
        Err(error) => return Err(failed(error)),
    };
    match owner.trim() {
        "" => fs::write(&mark, format!("{workspace}\n")).map_err(failed),
        owner if owner == workspace => Ok(()),
        _ => Err(format!(
            "{} holds the configurations of another workspace, and files of the two could have \
             the same name: give this workspace a repository of its own in Settings (or, to \
             use this one for it from now on, delete {})",
            repository.display(),
            mark.display()
        )),
    }
}

/// The files that say `git` is changing the repository. A `git` that is
/// killed leaves its own behind, and every later one, the user's too, stops
/// at them (#531).
struct Locks {
    /// Git's own folder of the work tree.
    folder: PathBuf,
    index: PathBuf,
    index_lock: PathBuf,
    /// Of what a commit moves: `HEAD` and its branch.
    ref_locks: Vec<PathBuf>,
}

/// The [`Locks`] as they were before a `git` call that changes something.
struct LocksBefore<'a> {
    locks: &'a Locks,
    /// The index's time and length: another one once a call has written it.
    index: Option<(SystemTime, u64)>,
    index_locked: bool,
    /// The indexes of commits of some paths that were there.
    commit_indexes: HashSet<PathBuf>,
    /// The locks on what a commit moves that were not there.
    free: Vec<&'a Path>,
}

impl Locks {
    fn of(git: &Git, git_folder: &Path) -> Result<Self, String> {
        let lock = |folder: &Path, name: &str| folder.join(format!("{name}.lock"));
        let mut ref_locks = vec![lock(git_folder, "HEAD")];
        // On no branch, only `HEAD` moves.
        if let Ok(branch) = git.run(&["symbolic-ref", "-q", "HEAD"], None) {
            let common = git.folder("--git-common-dir")?;
            ref_locks.push(lock(&common, branch.trim_end_matches(['\r', '\n'])));
        }
        Ok(Self {
            folder: git_folder.to_path_buf(),
            index: git_folder.join("index"),
            index_lock: lock(git_folder, "index"),
            ref_locks,
        })
    }

    fn index_now(&self) -> Option<(SystemTime, u64)> {
        let about = fs::metadata(&self.index).ok()?;
        Some((about.modified().ok()?, about.len()))
    }

    /// The files `next-index-<process>.lock`: beside the index's lock, a
    /// commit of some paths only (ours) has an index of its own.
    fn commit_indexes(&self) -> HashSet<PathBuf> {
        let Ok(entries) = fs::read_dir(&self.folder) else {
            return HashSet::new();
        };
        entries
            .flatten()
            .filter(|entry| {
                let name = entry.file_name();
                let name = name.to_string_lossy();
                name.starts_with("next-index-") && name.ends_with(".lock")
            })
            .map(|entry| entry.path())
            .collect()
    }

    fn before(&self) -> LocksBefore<'_> {
        LocksBefore {
            locks: self,
            index: self.index_now(),
            index_locked: is_there(&self.index_lock),
            commit_indexes: self.commit_indexes(),
            free: self
                .ref_locks
                .iter()
                .map(PathBuf::as_path)
                .filter(|lock| !is_there(lock))
                .collect(),
        }
    }
}

impl LocksBefore<'_> {
    /// Removes the locks that the call held when it was killed. A lock on
    /// the index is somebody else's, and is left, when it was there before
    /// the call, or when it came after the call let its own go, by when it
    /// has written the index. Nothing the call waits for runs before it
    /// has its own ([`Git::run_holding`] turns the file system monitor
    /// off), and a call that finds a lock ends at once.
    fn remove_left(&self) {
        let locks = self.locks;
        if self.index_locked || !is_there(&locks.index_lock) || self.index != locks.index_now() {
            return;
        }
        let commit_indexes = locks.commit_indexes();
        // The index's own last: until then no other git can start.
        let left = commit_indexes
            .difference(&self.commit_indexes)
            .map(PathBuf::as_path)
            .chain(self.free.iter().copied())
            .chain([&*locks.index_lock]);
        for lock in left {
            // Windows may take a moment to let go of a killed program's
            // files.
            let until = Instant::now() + Duration::from_secs(2);
            while let Err(error) = fs::remove_file(lock) {
                if error.kind() == io::ErrorKind::NotFound || Instant::now() >= until {
                    break;
                }
                thread::sleep(Duration::from_millis(50));
            }
        }
    }
}

fn is_there(path: &Path) -> bool {
    path.symlink_metadata().is_ok()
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
    /// The folder `git rev-parse` answers `which` with.
    fn folder(&self, which: &str) -> Result<PathBuf, String> {
        let answer = self.run(&["rev-parse", which], None)?;
        // `--git-common-dir` may be relative to the repository.
        Ok(self.repository.join(answer.trim_end_matches(['\r', '\n'])))
    }

    /// [`Git::run`] for a call that changes the repository, and so holds
    /// `locks`: none of its own is left if it has to be killed.
    fn change(&self, locks: &Locks, args: &[&str], stdin: &[u8]) -> Result<String, String> {
        self.run_holding(Some(locks), args, Some(stdin))
    }

    /// Runs `git` in the repository with the user's own configuration; its
    /// output, or what it said when it failed. Pathspecs are literal (a host
    /// called `r[1]` is not a pattern); `stdin` is what git reads (pathspecs,
    /// NUL separated), never a terminal; a call that outlives the timeout is
    /// stopped ([`stop`]).
    fn run(&self, args: &[&str], stdin: Option<&[u8]>) -> Result<String, String> {
        self.run_holding(None, args, stdin)
    }

    /// Runs `git` ([`Git::run`]), holding `locks` if it changes something
    /// ([`Git::change`]).
    fn run_holding(
        &self,
        locks: Option<&Locks>,
        args: &[&str],
        stdin: Option<&[u8]>,
    ) -> Result<String, String> {
        let mut command = Command::new("git");
        command
            .arg("--literal-pathspecs")
            .args(["-c", "core.quotepath=off"])
            // `git diff` tells of the whole repository unless asked.
            .args(["-c", "diff.relative=false"])
            // No file system monitor: git may start and wait for it before
            // it locks the index. Empty, as an old git would run a program
            // called `false`.
            .args(["-c", "core.fsmonitor="])
            // Only a `.git` makes a repository, never files that a
            // repository can hold itself and so came with a pull.
            .args(["-c", &format!("{BARE_REPOSITORY}=explicit")])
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
        let before = locks.map(Locks::before);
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
                    // One that ended by itself has removed its locks: one
                    // there now is not its own.
                    let cleaned_up = stop(&mut child);
                    if let (false, Some(before)) = (cleaned_up, before) {
                        before.remove_left();
                    }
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
            "git {} failed: {}",
            args.first().unwrap_or(&""),
            start_of(&said)
        ))
    }
}

/// The start of what git or a hook `said`: the run keeps it (#532), and a
/// hook can print without end.
fn start_of(said: &str) -> String {
    match said.char_indices().nth(MAX_SAID) {
        None => said.to_string(),
        Some((end, _)) => format!("{} (and more)", said[..end].trim_end()),
    }
}

/// Ends a `git` that took too long: asks it to stop, so that it removes its
/// locks, and kills it if it has not a few seconds later. A hook it waited
/// for may go on by itself. Windows has no way to ask, so there it is killed
/// at once, with the programs it started, a hook too (the `git` on the
/// `PATH` may only be a small one that started the real one). Returns
/// whether it ended by itself.
fn stop(child: &mut Child) -> bool {
    #[cfg(unix)]
    if let Ok(id) = libc::pid_t::try_from(child.id()) {
        // SAFETY: a plain system call; the child has not been waited for, so
        // the id is still its own.
        unsafe {
            libc::kill(id, libc::SIGTERM);
        }
        let until = Instant::now() + GIT_STOP_GRACE;
        while Instant::now() < until {
            if matches!(child.try_wait(), Ok(Some(_))) {
                return true;
            }
            thread::sleep(Duration::from_millis(10));
        }
    }
    crate::process::end_with_its_programs(child);
    false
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
