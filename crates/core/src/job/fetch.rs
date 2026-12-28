//! Running a fetch job (#165): one named file fetched from each host into
//! `<folder>/<host>/`, through the transfer engine, at most
//! [`super::JobOptions::parallel`] hosts at once, each over an unattended
//! file connection of its own (SFTP, or SCP with the engine's connection
//! per transfer). For tech-support bundles and crash files.
//!
//! Where a file lands:
//!
//! - the host's folder is its name made safe as one folder name
//!   ([`safe_component`]): no separator, no `..`, no character Windows
//!   refuses, no Windows device name, no trailing dot or space. Two hosts
//!   whose folder names are one name ignoring case (or that were made
//!   equal by that) get `name`, `name (2)` and so on, in plan order, so
//!   that no host's file lands in another's folder;
//! - the file keeps the name it has on the device, made safe the same way;
//! - nothing is written through a link: a host folder that is a link (a
//!   symbolic link, a junction) or not a folder fails the host, and a file
//!   is only ever created new or renamed over, never opened for writing at
//!   its name (the engine writes a `.part` file of its own and renames it);
//! - a file already there is never replaced silently. Without overwrite
//!   the new file gets a numbered name (`name (2).ext`) and the output says
//!   so; with overwrite it replaces the old one, as the Files tab does.
//!
//! A host without the file fails with the device's message; the others go
//! on. The host folder is made only once the host is reached, and removed
//! again if the fetch left nothing in it that was not there before.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use tokio::sync::{mpsc, watch, Semaphore};

use super::file::{
    await_outcome, cancelled, close_connection, failed, open_link, or_cancelled, Tick,
};
use super::gated::Place;
use super::held::JobLogins;
use super::run::results_of;
use super::{FetchedFile, HostResult, HostState, JobEvent, JobPlan, JobReport, PlanError};
use super::{PlannedHost, HOST_VAULT_LOCKED};
use crate::files::{hash_file, Outcome, Partial, Transfer, Transfers};
use crate::known_hosts::KnownHosts;
use crate::session::{real_path, JobJumps, JumpUse};
use crate::workspace::HostId;

/// Where and what a host fetches.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct FetchWork {
    /// The path on the device, host variables filled in.
    pub(super) remote: String,
    /// The folder the job fetches into.
    pub(super) folder: PathBuf,
    /// Where that led when the job was planned ([`PlannedFolder::real`]).
    pub(super) real: PathBuf,
    /// The host's folder in it: its name made safe, and unique among the
    /// job's hosts (set by [`assign_folders`]).
    pub(super) dir: String,
}

/// The local folder of a fetch job.
pub(super) struct PlannedFolder {
    pub(super) path: PathBuf,
    /// Where it leads, links followed: the run writes nothing once it leads
    /// elsewhere.
    pub(super) real: PathBuf,
}

/// The local folder of a fetch job, or why it cannot be used. It may
/// not exist yet: the run makes it. `root` is the workspace's folder.
pub(super) fn planned_folder(
    path: &str,
    folder: &str,
    root: &Path,
) -> Result<PlannedFolder, PlanError> {
    if path.trim().is_empty() {
        return Err(PlanError::NoFetchPath);
    }
    let refused = |reason: &str| PlanError::LocalFolder {
        path: folder.to_string(),
        reason: reason.to_string(),
    };
    let folder = folder.trim();
    if folder.is_empty() {
        return Err(refused("no folder was chosen"));
    }
    let path = PathBuf::from(folder);
    let real = super::led_by_links(&path, root).map_err(|reason| refused(&reason))?;
    match std::fs::metadata(&path) {
        Ok(metadata) if !metadata.is_dir() => Err(refused("it is not a folder")),
        Err(error) if error.kind() != std::io::ErrorKind::NotFound => {
            Err(refused(&error.to_string()))
        }
        _ => Ok(PlannedFolder { path, real }),
    }
}

/// The folder name a host named `name` gets in a fetch job's folder, before
/// it is made unique among the job's hosts ([`safe_component`]). Never a
/// hidden one: programs keep their settings in those (`.ssh`, `.git`), and
/// the workspace names the hosts.
pub fn folder_name(name: &str) -> String {
    let name = safe_component(name, "host");
    match name.starts_with('.') {
        true => format!("_{name}"),
        false => name,
    }
}

/// Gives each of the planned `hosts` its own folder in `folder`.
pub(super) fn assign_folders(folder: &Path, hosts: &mut [PlannedHost]) {
    let mut taken: HashSet<String> = HashSet::new();
    for host in hosts {
        let base = folder_name(&host.name);
        let mut dir = base.clone();
        let mut count = 1u32;
        while taken.contains(&crate::names::folded(&dir)) {
            count += 1;
            dir = format!("{base} ({count})");
        }
        taken.insert(crate::names::folded(&dir));
        host.fetch_into = Some(folder.join(&dir).display().to_string());
        if let Some(work) = &mut host.work.fetch {
            work.dir = dir;
        }
    }
}

/// The name the file at `path` on a device has: its last part, split at
/// `/`, `\` or `:` (`flash:crash.txt`); `None` if there is none.
pub(super) fn file_name(path: &str) -> Option<String> {
    let name = path
        .rsplit(['/', '\\', ':'])
        .next()
        .unwrap_or_default()
        .trim();
    (!name.is_empty() && name != "." && name != "..").then(|| name.to_string())
}

/// `given` made safe as one file or folder name here, on every system:
/// separators and the characters Windows refuses (and control characters)
/// become `_`, a trailing dot or space (Windows drops it) goes, a name left
/// empty (or `.` and `..`) becomes `fallback`, and a name Windows keeps for
/// devices, with any extension (`NUL.txt`), gets a `_` in front.
pub(crate) fn safe_component(given: &str, fallback: &str) -> String {
    let cleaned: String = given
        .trim()
        .chars()
        .map(|char| {
            if char.is_control() || "/\\<>:\"|?*".contains(char) {
                '_'
            } else {
                char
            }
        })
        .collect();
    let cleaned = cleaned.trim_end_matches(['.', ' ']).to_string();
    if cleaned.is_empty() {
        return fallback.to_string();
    }
    // The one reserved-name rule (#359): the Files tab's, ZMODEM's and
    // the TFTP server's too.
    if crate::workspace::is_device_name(&cleaned) {
        format!("_{cleaned}")
    } else {
        cleaned
    }
}

/// Takes `name` in `folder`, or `stem (2).ext` and so on if something
/// (anything, a link included) is at that name, by creating it empty: the
/// name is ours from then on, so two jobs fetching into one folder at once
/// never pick the same one. The download is renamed over this empty file, and
/// is this user's alone as it is: what a device gives may hold its secrets.
fn reserve(folder: &Path, name: &str) -> std::io::Result<PathBuf> {
    let (stem, extension) = match name.rfind('.') {
        Some(dot) if dot > 0 => (&name[..dot], &name[dot..]),
        _ => (name, ""),
    };
    let mut count = 1u32;
    loop {
        let candidate = if count == 1 {
            name.to_string()
        } else {
            format!("{stem} ({count}){extension}")
        };
        let path = folder.join(candidate);
        let mut options = std::fs::OpenOptions::new();
        options.write(true).create_new(true);
        match crate::private::new_file(&mut options).open(&path) {
            Ok(_) => return Ok(path),
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => count += 1,
            Err(error) => return Err(error),
        }
    }
}

/// Whether `path` is still the empty file [`reserve`] made.
fn is_empty(path: &Path) -> bool {
    std::fs::symlink_metadata(path).is_ok_and(|there| there.is_file() && there.len() == 0)
}

/// The host's folder, made if it is not there, and where the file goes in
/// it; why not if it cannot be used.
struct Landing {
    /// The host's folder.
    dir: PathBuf,
    /// Whether this run made it.
    made: bool,
    /// The file's path.
    file: PathBuf,
    /// Whether another file of its name was there and it got another name.
    renamed: bool,
    /// Whether the file is an empty one this run created to hold its name.
    reserved: bool,
}

fn land(work: &FetchWork, name: &str, overwrite: bool) -> Result<Landing, String> {
    crate::private::make_folders(&work.folder).map_err(|error| {
        format!(
            "the folder {} cannot be made: {error}",
            work.folder.display()
        )
    })?;
    if real_path(&work.folder, &std::env::current_dir().unwrap_or_default()) != work.real {
        return Err(format!(
            "{} leads to another place than when the job was planned: nothing was fetched",
            work.folder.display()
        ));
    }
    let dir = work.folder.join(&work.dir);
    // Another job may make the folder between the look and the making:
    // then it is looked at again.
    let made = loop {
        match std::fs::symlink_metadata(&dir) {
            Ok(metadata) if metadata.file_type().is_symlink() => {
                return Err(format!(
                    "{} is a link, and nothing is written through a link: nothing was fetched",
                    dir.display()
                ))
            }
            Ok(metadata) if metadata.is_dir() => break false,
            Ok(_) => {
                return Err(format!(
                    "{} is not a folder: nothing was fetched",
                    dir.display()
                ))
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                match crate::private::make_folder(&dir) {
                    Ok(()) => break true,
                    Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
                    Err(error) => {
                        return Err(format!(
                            "the folder {} cannot be made: {error}",
                            dir.display()
                        ))
                    }
                }
            }
            Err(error) => return Err(format!("{} cannot be read: {error}", dir.display())),
        }
    };
    let wanted = dir.join(name);
    let reserved = !overwrite || std::fs::symlink_metadata(&wanted).is_err();
    let (file, renamed) = if !reserved {
        (wanted, false)
    } else {
        let free = reserve(&dir, name)
            .map_err(|error| format!("a name in {} cannot be taken: {error}", dir.display()))?;
        let renamed = free != wanted;
        (free, renamed)
    };
    Ok(Landing {
        dir,
        made,
        file,
        renamed,
        reserved,
    })
}

/// Runs the planned fetch job, reporting on `events`.
#[allow(clippy::too_many_arguments)]
pub(super) fn spawn(
    plan: JobPlan,
    logins: Arc<JobLogins>,
    overwrite: bool,
    parallel: usize,
    known_hosts: KnownHosts,
    jumps: &JobJumps,
    events: mpsc::UnboundedSender<JobEvent>,
    cancel: watch::Receiver<bool>,
) {
    for host in &plan.hosts {
        let _ = events.send(JobEvent::State {
            host: host.id.clone(),
            state: HostState::Waiting,
        });
    }
    let room = Arc::new(Semaphore::new(parallel));
    let transfers = Transfers::new();
    let mut tasks: Vec<_> = logins
        .likeliest_first(plan.hosts)
        .into_iter()
        .map(|(index, host)| {
            let named = (host.id.clone(), host.name.clone());
            let login = (logins.clone(), index);
            let fetcher = Fetcher {
                id: host.id.clone(),
                events: events.clone(),
                transfers: transfers.clone(),
                known_hosts: known_hosts.clone(),
                jumps: JumpUse::of_job(jumps).for_host(&host.name, host.work.profile.as_deref()),
                overwrite,
                output: String::new(),
                login_warnings: Vec::new(),
            };
            (
                index,
                named,
                tokio::spawn(fetcher.run(host, login, Place::next_in(&room), cancel.clone())),
            )
        })
        .collect();
    tasks.sort_by_key(|(index, ..)| *index);
    tokio::spawn(async move {
        let hosts = results_of(tasks, &events).await;
        let _ = events.send(JobEvent::Finished(JobReport {
            hosts,
            file: None,
            logins: logins.outcomes(),
        }));
    });
}

/// Fetches the file from one host.
struct Fetcher {
    id: HostId,
    events: mpsc::UnboundedSender<JobEvent>,
    transfers: Transfers,
    known_hosts: KnownHosts,
    /// How its connections use their jump hosts' (#125).
    jumps: JumpUse,
    overwrite: bool,
    /// What happened, for the user: the host's output.
    output: String,
    /// [`HostResult::login_warnings`].
    login_warnings: Vec<String>,
}

impl Fetcher {
    async fn run(
        mut self,
        mut host: PlannedHost,
        (logins, index): (Arc<JobLogins>, usize),
        place: Place,
        mut cancel: watch::Receiver<bool>,
    ) -> HostResult {
        let permit = tokio::select! {
            biased;
            () = cancelled(&mut cancel) => None,
            permit = place.taken() => permit,
        };
        let Some(permit) = permit else {
            return self.finish(host, HostState::Cancelled, None);
        };
        // Its login, just before it connects: none after a lock (#96).
        match logins.take(index) {
            Some(work) => host.work = work,
            None => return self.finish(host, failed(HOST_VAULT_LOCKED.into()), None),
        }
        self.state(HostState::Connecting);
        let opened = tokio::select! {
            // The cancel first, as in `HostRunner::run`.
            biased;
            () = cancelled(&mut cancel) => Err(HostState::Cancelled),
            opened = open_link(
                &host,
                &logins,
                (&self.known_hosts, &self.jumps),
                "fetching",
                &self.events,
                &mut self.login_warnings,
            ) => opened,
        };
        let (state, fetched) = match opened {
            Ok((ready, said)) => {
                self.line(&said);
                self.fetch(&host, ready, &mut cancel).await
            }
            Err(state) => (or_cancelled(state, &cancel), None),
        };
        let result = self.finish(host, state, fetched);
        drop(permit);
        result
    }

    /// Fetches the file; the final state and what was fetched.
    async fn fetch(
        &mut self,
        host: &PlannedHost,
        ready: super::file::Ready,
        cancel: &mut watch::Receiver<bool>,
    ) -> (HostState, Option<FetchedFile>) {
        let work = host
            .work
            .fetch
            .clone()
            .expect("a fetch job plans each host's file");
        let name = safe_component(&file_name(&work.remote).unwrap_or_default(), "file");
        let landing = {
            let (work, name, overwrite) = (work.clone(), name.clone(), self.overwrite);
            tokio::task::spawn_blocking(move || {
                let landing = land(&work, &name, overwrite)?;
                let mut transfer = Transfer::download(&work.remote, &landing.file);
                if landing.reserved {
                    // Over the empty file that holds the name, and nothing
                    // that was put there meanwhile (#524).
                    transfer = transfer.replacing_only(true);
                }
                Ok((landing, transfer))
            })
            .await
        };
        let (landing, transfer) = match landing {
            Ok(Ok(landed)) => landed,
            Ok(Err(reason)) => {
                close_connection(ready.connection).await;
                return (failed(reason), None);
            }
            Err(error) => {
                close_connection(ready.connection).await;
                return (failed(format!("the local folder failed: {error}")), None);
            }
        };
        if landing.renamed {
            self.line(&format!(
                "{name} is already in {}: the new file is saved as {}.",
                landing.dir.display(),
                landing
                    .file
                    .file_name()
                    .map(|name| name.to_string_lossy().into_owned())
                    .unwrap_or_default()
            ));
        } else if !landing.reserved {
            self.line(&format!(
                "{} is replaced with the new file.",
                landing.file.display()
            ));
        }
        self.state(HostState::Running);
        self.line(&format!(
            "Fetching {} to {}.",
            work.remote,
            landing.file.display()
        ));
        let key = host.id.as_str();
        self.transfers.connect(key, ready.link);
        let (id, watch) = self.transfers.add(key, transfer);
        let transfers = self.transfers.clone();
        let outcome = await_outcome(&transfers, id, watch, cancel, |tick| {
            if let Tick::Progress { done, total } = tick {
                let _ = self.events.send(JobEvent::Progress {
                    host: self.id.clone(),
                    done,
                    total,
                });
            }
        })
        .await;
        self.transfers.close(key);
        close_connection(ready.connection).await;
        let result = match outcome {
            Outcome::Done(done) => {
                self.line(&format!("Fetched {} bytes; {}.", done.bytes, done.size));
                let file = done.placed.at(&landing.file).to_path_buf();
                if file != landing.file {
                    self.line(&format!(
                        "A file came to {} meanwhile, and it stays.",
                        landing.file.display()
                    ));
                }
                let path = file.clone();
                let hashes = tokio::task::spawn_blocking(move || hash_file(&path))
                    .await
                    .ok()
                    .and_then(Result::ok);
                match &hashes {
                    Some(hashes) => self.line(&format!(
                        "Saved as {}: SHA-256 {}, MD5 {}.",
                        file.display(),
                        hashes.sha256,
                        hashes.md5
                    )),
                    None => self.line(&format!(
                        "Saved as {}; its checksum could not be read.",
                        file.display()
                    )),
                }
                (
                    HostState::Done,
                    Some(FetchedFile {
                        path: file.display().to_string(),
                        size: done.bytes,
                        hashes,
                    }),
                )
            }
            Outcome::Failed { error, partial } => {
                let reason = match partial {
                    Partial::Nothing => error.to_string(),
                    partial => format!("{error}; {partial}"),
                };
                (failed(reason), None)
            }
            Outcome::Cancelled { partial } => {
                self.line(&format!("Cancelled: {partial}."));
                (HostState::Cancelled, None)
            }
        };
        if result.1.is_none() && landing.reserved && is_empty(&landing.file) {
            // The name was taken for a file that did not come: given back,
            // unless something was put there meanwhile (#524).
            let _ = std::fs::remove_file(&landing.file);
        }
        if result.1.is_none() && landing.made {
            // Nothing was fetched into the folder this run made: not left
            // behind empty (it fails if anything is in it).
            let _ = std::fs::remove_dir(&landing.dir);
        }
        result
    }

    fn finish(
        mut self,
        host: PlannedHost,
        state: HostState,
        fetched: Option<FetchedFile>,
    ) -> HostResult {
        if let HostState::Failed { reason } = &state {
            self.line(&format!("Failed: {reason}"));
        }
        self.state(state.clone());
        HostResult {
            output: self.output,
            bytes: fetched.as_ref().map(|fetched| fetched.size),
            fetched,
            login_warnings: self.login_warnings,
            ..HostResult::ended(host.id, host.name, state)
        }
    }

    /// One line of the host's output.
    fn line(&mut self, text: &str) {
        let text = format!("{text}\n");
        self.output.push_str(&text);
        let _ = self.events.send(JobEvent::Output {
            host: self.id.clone(),
            text,
        });
    }

    fn state(&self, state: HostState) {
        let _ = self.events.send(JobEvent::State {
            host: self.id.clone(),
            state,
        });
    }
}
