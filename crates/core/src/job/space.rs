//! "Check the free space of every device first" (#686): before a file job
//! sends anything, each of its hosts is logged in to as the job would, and
//! asked how much room it has where the file goes ([`check_space`]). Nothing
//! is sent; what each said is the user's to decide on, and one that cannot
//! say is told apart from one with room ([`HostSpace`]).
//!
//! The job itself looks again at each host, just before its file is sent
//! ([`room`]): a run without a window has no other check, and room can go
//! in between. A host known to be short is sent nothing
//! ([`JobOptions::ignore_space`] sends it anyway), and one that cannot say is
//! sent the file, which its output notes.

use std::sync::Arc;

use serde::Serialize;
use tokio::sync::{mpsc, watch, Semaphore};

use super::file::{cancelled, close_connection, open_link, Ready};
use super::gated::Place;
use super::held::JobLogins;
use super::{
    HostState, JobCanceller, JobEvent, JobOptions, JobPlan, JobStep, PlannedHost, StartError,
    HOST_VAULT_LOCKED,
};
use crate::approvals::Approvals;
use crate::files::{free_space, FreeSpace, Presence, SpaceCheck};
use crate::known_hosts::KnownHosts;
use crate::session::{JumpUse, SessionManager};
use crate::workspace::HostId;

/// How a file job learns how much room a host has, as pre-flight shows it.
/// A device whose SFTP says it is asked nothing else.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum SpaceReading {
    /// Where SFTP does not say, this command is run on the device.
    Command { command: String },
    /// Where SFTP does not say, it is not known: why.
    Unavailable { reason: String },
}

/// How the room on `host` is read, for a host that is sent a file (`None`
/// for any other job). With `approvals`, a definition from the workspace
/// that is not approved makes the command unavailable.
pub(super) fn space_reading(
    work: &super::HostWork,
    approvals: Option<&Approvals>,
) -> Option<SpaceReading> {
    let remote = work.remote.as_deref()?;
    let reading = SpaceCheck::of(work.listed.as_ref(), approvals).line(remote);
    Some(match reading {
        Ok(command) => SpaceReading::Command { command },
        Err(reason) => SpaceReading::Unavailable { reason },
    })
}

/// What the check says of a host.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum HostSpace {
    /// Not started yet: other hosts take all the room.
    Waiting,
    /// Being logged in to and asked.
    Checking,
    /// The file fits.
    Enough { free: u64 },
    /// It does not: the device has `free` bytes and the file is `needed`.
    Short { free: u64, needed: u64 },
    /// The device does not say, or not in words the app reads: why.
    Unknown { reason: String },
    /// A file of that name and size is there, and the job does not
    /// overwrite.
    AlreadyThere,
    /// It could not be reached or logged in to, or may not be sent to.
    Failed { reason: String },
    /// Its password was not sent ([`HostState::NotTried`]).
    NotTried { reason: String },
    /// The check was cancelled first.
    Cancelled,
}

impl HostSpace {
    /// Whether it says all it will.
    pub fn is_final(&self) -> bool {
        !matches!(self, Self::Waiting | Self::Checking)
    }
}

/// What a check reports.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum SpaceEvent {
    /// A host got to `space`.
    Host { host: HostId, space: HostSpace },
    /// What the login of `host` waits for now (a touch of the security
    /// key); `None` once that is over.
    WaitsFor { host: HostId, what: Option<String> },
    /// Every host said all it will. The last event.
    Finished,
}

/// A running check: its events, and a way to cancel it.
pub struct SpaceRun {
    events: mpsc::UnboundedReceiver<SpaceEvent>,
    cancel: JobCanceller,
}

impl SpaceRun {
    /// The next event; `None` after [`SpaceEvent::Finished`].
    pub async fn next(&mut self) -> Option<SpaceEvent> {
        self.events.recv().await
    }

    /// Something that cancels the check: hosts not asked yet end
    /// [`HostSpace::Cancelled`].
    pub fn canceller(&self) -> JobCanceller {
        self.cancel.clone()
    }
}

/// Asks every host of `plan`, a job that sends a file, how much room it has,
/// at most [`JobOptions::parallel`] at once, sending no file. Refused where
/// [`super::start`] would be. The plan can be started afterwards.
///
/// It keeps no run, so where the policy requires a record of every job it is
/// refused ([`StartError::NotRecorded`]): the job then looks at each host
/// itself.
///
/// Must be called from within a Tokio runtime.
pub fn check_space(
    manager: &SessionManager,
    plan: &JobPlan,
    options: &JobOptions,
) -> Result<SpaceRun, StartError> {
    super::check(plan, options)?;
    let (JobStep::SendFile { overwrite, .. }, Some(file)) = (&plan.step, &plan.file) else {
        return Err(StartError::NothingToRun);
    };
    if crate::policy::in_force().session_logs().are_required() {
        return Err(StartError::NotRecorded);
    }
    // The plan goes on holding its own: the job needs them after this.
    let jumps = plan.share_jumps()?;
    let mut hosts = plan.hosts.clone();
    let as_of = options
        .logins_as_of
        .unwrap_or_else(|| manager.logins_generation());
    let (events, received) = mpsc::unbounded_channel();
    let (cancel_tx, cancel) = watch::channel(false);
    let run = manager
        .login_gate()
        .job(options.go_on_anyway, manager.lock_gate(as_of))
        .holding(options.held_logins.clone())
        .until(cancel.clone());
    jumps.log_in_through(run.clone());
    let logins = JobLogins::hold(manager, as_of, &mut hosts, run);
    for host in &hosts {
        let _ = events.send(SpaceEvent::Host {
            host: host.id.clone(),
            space: HostSpace::Waiting,
        });
    }
    let room = Arc::new(Semaphore::new(options.parallel));
    let tasks: Vec<_> = logins
        .likeliest_first(hosts)
        .into_iter()
        .map(|(index, host)| {
            let id = host.id.clone();
            let asker = Asker {
                events: events.clone(),
                known_hosts: manager.known_hosts(),
                jumps: JumpUse::of_job(&jumps).for_host(&host.name, host.work.profile.as_deref()),
                approvals: options.approvals.clone(),
                needed: file.size,
                overwrite: *overwrite,
            };
            let login = (logins.clone(), index);
            let asked = asker.run(host, login, Place::next_in(&room), cancel.clone());
            (id, tokio::spawn(asked))
        })
        .collect();
    tokio::spawn(async move {
        for (host, task) in tasks {
            if let Err(error) = task.await {
                let reason = format!("the check stopped on this host: {error}");
                let space = HostSpace::Failed { reason };
                let _ = events.send(SpaceEvent::Host { host, space });
            }
        }
        let _ = events.send(SpaceEvent::Finished);
    });
    Ok(SpaceRun {
        events: received,
        cancel: JobCanceller::new(cancel_tx),
    })
}

/// Asks one host.
struct Asker {
    events: mpsc::UnboundedSender<SpaceEvent>,
    known_hosts: KnownHosts,
    jumps: JumpUse,
    approvals: Approvals,
    needed: u64,
    overwrite: bool,
}

impl Asker {
    async fn run(
        self,
        mut host: PlannedHost,
        (logins, index): (Arc<JobLogins>, usize),
        place: Place,
        mut cancel: watch::Receiver<bool>,
    ) {
        let id = host.id.clone();
        let tell = |space: HostSpace| {
            let _ = self.events.send(SpaceEvent::Host {
                host: id.clone(),
                space,
            });
        };
        let permit = tokio::select! {
            biased;
            () = cancelled(&mut cancel) => None,
            permit = place.taken() => permit,
        };
        let Some(_permit) = permit else {
            return tell(HostSpace::Cancelled);
        };
        let Some(work) = logins.take(index) else {
            let reason = HOST_VAULT_LOCKED.into();
            return tell(HostSpace::Failed { reason });
        };
        host.work = work;
        tell(HostSpace::Checking);
        let space = tokio::select! {
            biased;
            () = cancelled(&mut cancel) => HostSpace::Cancelled,
            space = self.ask(&host, &logins) => space,
        };
        // A login that waited for another's ends with the cancel too.
        tell(match space {
            HostSpace::NotTried { .. } if *cancel.borrow() => HostSpace::Cancelled,
            space => space,
        });
    }

    async fn ask(&self, host: &PlannedHost, logins: &JobLogins) -> HostSpace {
        // As the job does: a destination taken from a definition that is
        // not approved is nothing to connect for.
        let refused =
            || super::refused_platform(&self.approvals, &host.work, "nothing was sent to it");
        if let Some(reason) = refused() {
            return HostSpace::Failed { reason };
        }
        // What the login waits for is all a check has to say of it.
        let (waits, mut heard) = mpsc::unbounded_channel();
        let events = self.events.clone();
        tokio::spawn(async move {
            while let Some(event) = heard.recv().await {
                if let JobEvent::WaitsFor { host, what } = event {
                    let _ = events.send(SpaceEvent::WaitsFor { host, what });
                }
            }
        });
        let opened = open_link(
            host,
            logins,
            (&self.known_hosts, &self.jumps),
            "checking",
            &waits,
            &mut Vec::new(),
        )
        .await;
        let ready = match opened {
            Ok((ready, _)) => ready,
            Err(HostState::NotTried { reason }) => return HostSpace::NotTried { reason },
            Err(HostState::Failed { reason }) => return HostSpace::Failed { reason },
            Err(state) => {
                let reason = format!("it ended {state:?}");
                return HostSpace::Failed { reason };
            }
        };
        let space = match refused() {
            Some(reason) => HostSpace::Failed { reason },
            None => self.look(host, &ready).await,
        };
        close_connection(ready.connection).await;
        space
    }

    async fn look(&self, host: &PlannedHost, ready: &Ready) -> HostSpace {
        let remote = super::file::remote(host);
        let needed = self.needed;
        if !self.overwrite {
            if let Ok(Presence::Exists { size: Some(size) }) = ready.link.presence(remote).await {
                if size == needed {
                    return HostSpace::AlreadyThere;
                }
            }
        }
        let how = SpaceCheck::of(host.work.listed.as_ref(), Some(&self.approvals));
        match free_space(&ready.link, remote, &how).await {
            FreeSpace::Unknown(reason) => HostSpace::Unknown { reason },
            FreeSpace::OverSftp { free } if free < needed => HostSpace::Short { free, needed },
            FreeSpace::ByCommand { free, replaced } if free.saturating_add(replaced) < needed => {
                HostSpace::Short { free, needed }
            }
            FreeSpace::OverSftp { free } | FreeSpace::ByCommand { free, .. } => {
                HostSpace::Enough { free }
            }
        }
    }
}

/// What a job says of a host's room just before it sends `needed` bytes.
pub(super) enum Room {
    /// There is room, or the transfer looks at it itself (over SFTP).
    Fine,
    /// The device says it has less than the file needs: why the host fails.
    Short(String),
    /// It is not known, for the reason given.
    Unknown(String),
}

/// The room on `host`, which `ready` is connected to.
pub(super) async fn room(
    host: &PlannedHost,
    ready: &Ready,
    needed: u64,
    approvals: &Approvals,
) -> Room {
    let remote = super::file::remote(host);
    let how = SpaceCheck::of(host.work.listed.as_ref(), Some(approvals));
    match free_space(&ready.link, remote, &how).await {
        FreeSpace::ByCommand { free, replaced } if free.saturating_add(replaced) < needed => {
            let folder = crate::files::parent_folder(remote).unwrap_or_default();
            Room::Short(format!(
                "the device has {free} bytes free in {folder} and the file is {needed} bytes: it would not fit. Nothing was sent"
            ))
        }
        FreeSpace::OverSftp { .. } | FreeSpace::ByCommand { .. } => Room::Fine,
        FreeSpace::Unknown(reason) => Room::Unknown(reason),
    }
}
