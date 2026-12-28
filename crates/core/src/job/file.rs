//! Running a file job (#107): one local file sent to each host through the
//! transfer engine, at most [`super::JobOptions::parallel`] hosts at once,
//! each over an unattended file connection of its own (SFTP, or SCP with
//! the engine's connection per transfer).
//!
//! Per host: wait for room, connect (an untrusted host key or a login
//! question fails the host with the reason, as every job), reach its files,
//! then, without overwrite, look whether the file is there: another size
//! fails, and a device that cannot tell (SCP) fails asking for overwrite. One
//! of the same size is [`HostState::AlreadyThere`] once the platform's
//! checksum command says it is the file (#522): another checksum fails, and
//! where it cannot be checked the output says that it was not, unless its
//! last upload failed its check, which fails the host too. Then its free space
//! is looked at (#686, `super::space`), and the file is sent,
//! its progress reported as [`JobEvent::Progress`]. Every host gets the
//! file pre-flight read (#137): its hashes are read once at the start, a
//! host whose file changed (size or modification time) since pre-flight is
//! sent nothing, and one whose sent bytes hash otherwise fails, what was
//! sent left on the device (of a pinned file, #159, over SFTP: removed
//! before it takes its place). Cancel stops the run:
//! hosts not started end cancelled, a running transfer is cancelled through
//! the engine, which deals with its partial file.

use std::sync::Arc;
use std::time::Duration;

use tokio::sync::{mpsc, watch, Semaphore};
use tokio::time::Instant;

use super::gated::{self, Place};
use super::held::JobLogins;
use super::run::results_of;
use super::space::{self, Room};
use super::{
    HostResult, HostState, JobEvent, JobPlan, JobReport, PlannedFile, PlannedHost, SentFile,
    HOST_VAULT_LOCKED, PROGRESS_EVERY,
};
use crate::approvals::Approvals;
use crate::files::{
    check, hash_file, Done, FileConnection, Files, Hashes, Link, Outcome, Partial, Presence,
    Protocol, Status, Transfer, TransferError, TransferId, TransferWatch, Transfers, UploadCheck,
    Verification,
};
use crate::known_hosts::KnownHosts;
use crate::session::{real_path, JobJumps, JumpUse, NegotiatedAlgorithms};
use crate::workspace::HostId;

/// Why a host fails when its device cannot say whether the file is there.
const CANNOT_TELL: &str =
    "this device cannot say whether the file is there; tick overwrite to send it anyway";

/// Runs the planned file job, reporting on `events`.
#[allow(clippy::too_many_arguments)]
pub(super) fn spawn(
    plan: JobPlan,
    logins: Arc<JobLogins>,
    overwrite: bool,
    parallel: usize,
    known_hosts: KnownHosts,
    jumps: &JobJumps,
    (approvals, ignore_space): (Approvals, bool),
    events: mpsc::UnboundedSender<JobEvent>,
    cancel: watch::Receiver<bool>,
) {
    let file = plan.file.clone().expect("a file job plans its file");
    for host in &plan.hosts {
        let _ = events.send(JobEvent::State {
            host: host.id.clone(),
            state: HostState::Waiting,
        });
    }
    // The planned file's hashes, read once at the start: what every host
    // must get (#137). Each host waits for them once its file is sent.
    let (planned, reference) = watch::channel(None);
    let hashed = file.clone();
    tokio::spawn(async move {
        let hashes = tokio::task::spawn_blocking(move || planned_hashes(&hashed))
            .await
            .unwrap_or_else(|error| Err(Reference::Unreadable(error.to_string())));
        planned.send_replace(Some(Arc::new(hashes)));
    });
    let room = Arc::new(Semaphore::new(parallel));
    let transfers = Transfers::new();
    let mut tasks: Vec<_> = logins
        .likeliest_first(plan.hosts)
        .into_iter()
        .map(|(index, host)| {
            let named = (host.id.clone(), host.name.clone());
            let login = (logins.clone(), index);
            let sender = Sender {
                id: host.id.clone(),
                events: events.clone(),
                transfers: transfers.clone(),
                known_hosts: known_hosts.clone(),
                jumps: JumpUse::of_job(jumps).for_host(&host.name, host.work.profile.as_deref()),
                file: file.clone(),
                reference: reference.clone(),
                overwrite,
                output: String::new(),
                login_warnings: Vec::new(),
                approvals: approvals.clone(),
                ignore_space,
            };
            (
                index,
                named,
                tokio::spawn(sender.run(host, login, Place::next_in(&room), cancel.clone())),
            )
        })
        .collect();
    tasks.sort_by_key(|(index, ..)| *index);
    tokio::spawn(async move {
        let hosts = results_of(tasks, &events).await;
        // A cancelled run ends now: hashing a large file is not waited for
        // (it goes on in the background and is dropped). A host that got the
        // file had waited for that, so then it is known.
        let known = if *cancel.borrow() {
            reference.borrow().clone()
        } else {
            planned_reference(reference).await
        };
        let hashes = match known.as_deref() {
            Some(Ok(hashes)) => Some(hashes.clone()),
            _ => None,
        };
        let file = SentFile {
            name: file.name,
            size: file.size,
            hashes,
        };
        let _ = events.send(JobEvent::Finished(JobReport {
            hosts,
            file: Some(file),
            logins: logins.outcomes(),
        }));
    });
}

/// Why the planned file's hashes are not known.
#[derive(Debug)]
enum Reference {
    /// It is no longer the file pre-flight read: why.
    Changed(String),
    /// It could not be read.
    Unreadable(String),
}

/// The planned file's hashes, if it is still the file pre-flight read
/// before and after they are read (blocking).
fn planned_hashes(file: &PlannedFile) -> Result<Hashes, Reference> {
    let unchanged = || match std::fs::metadata(&file.path) {
        Ok(metadata) => match differs(file, &metadata) {
            None => Ok(()),
            Some(how) => Err(Reference::Changed(how)),
        },
        // Pinned, it is sent only as the bytes that were planned.
        Err(error) if file.sha256.is_some() => Err(Reference::Changed(format!(
            "it could not be read again: {error}"
        ))),
        Err(error) => Err(Reference::Unreadable(error.to_string())),
    };
    unchanged()?;
    let hashes = hash_file(&file.path).map_err(|error| match file.sha256.is_some() {
        true => Reference::Changed(format!("it could not be read again: {error}")),
        false => Reference::Unreadable(error.to_string()),
    })?;
    unchanged()?;
    // Its content pinned when it was planned (#159): the same size and
    // time do not make other bytes the planned file.
    if file
        .sha256
        .as_ref()
        .is_some_and(|pinned| *pinned != hashes.sha256)
    {
        return Err(Reference::Changed(
            "its content is not the content it had when it was planned".into(),
        ));
    }
    Ok(hashes)
}

/// How the local file, as `metadata` describes it, differs from the one
/// pre-flight read (its size, its modification time or where its path
/// leads); `None` if it does not. Looks at the disk.
fn differs(file: &PlannedFile, metadata: &std::fs::Metadata) -> Option<String> {
    let size = metadata.len();
    if size != file.size {
        return Some(format!(
            "it was {} bytes at pre-flight and is {size} bytes now",
            file.size
        ));
    }
    let modified = metadata.modified().ok();
    if modified.is_some() && file.modified.is_some() && modified != file.modified {
        return Some("it was written to since pre-flight (its modification time changed)".into());
    }
    if real_path(&file.path, &std::env::current_dir().unwrap_or_default()) != file.real {
        return Some("its path leads to another file than at pre-flight".into());
    }
    None
}

/// The words for a host's file not sent because the file changed.
fn changed_before(how: &str) -> String {
    format!(
        "the file changed since pre-flight ({how}): nothing was sent; plan the job again to send the file as it is now"
    )
}

/// The planned file's hashes, or why there are none, once read.
async fn planned_reference(
    mut reference: watch::Receiver<Option<Arc<Result<Hashes, Reference>>>>,
) -> Option<Arc<Result<Hashes, Reference>>> {
    reference
        .wait_for(Option::is_some)
        .await
        .ok()
        .and_then(|read| read.clone())
}

/// Resolves once the job is cancelled (never, if its handle is gone).
pub(super) async fn cancelled(cancel: &mut watch::Receiver<bool>) {
    if cancel.wait_for(|cancelled| *cancelled).await.is_err() {
        std::future::pending::<()>().await;
    }
}

/// How a host ended whose login was waiting for another's, as `state`:
/// cancelled, if the job was. The cancel also ends the login that it waited
/// for, and this host can see that first.
pub(super) fn or_cancelled(state: HostState, cancel: &watch::Receiver<bool>) -> HostState {
    if matches!(state, HostState::NotTried { .. }) && *cancel.borrow() {
        return HostState::Cancelled;
    }
    state
}

/// Sends the file to one host.
struct Sender {
    id: HostId,
    events: mpsc::UnboundedSender<JobEvent>,
    transfers: Transfers,
    known_hosts: KnownHosts,
    /// How its connections use their jump hosts' (#125).
    jumps: JumpUse,
    file: PlannedFile,
    /// The planned file's hashes, once read at the start.
    reference: watch::Receiver<Option<Arc<Result<Hashes, Reference>>>>,
    overwrite: bool,
    /// What happened, for the user: the host's output.
    output: String,
    /// [`HostResult::login_warnings`].
    login_warnings: Vec<String>,
    /// What the user approved on this computer (#89).
    approvals: Approvals,
    /// [`super::JobOptions::ignore_space`].
    ignore_space: bool,
}

/// A host connected and ready to send to.
pub(super) struct Ready {
    pub(super) link: Link,
    /// The SFTP connection, closed once the file is sent (SCP connects
    /// per transfer, in the engine).
    pub(super) connection: Option<Arc<FileConnection>>,
}

/// Connects to `host` over an unattended file connection and reaches its
/// files (SFTP, or SCP where it has no SFTP); the line to put in its
/// output (`doing` is "sending" or "fetching"), or why the host fails.
/// `events` hear what its login waits for.
/// `warnings` gets what is to be said of its logins, also if it fails then.
pub(super) async fn open_link(
    host: &PlannedHost,
    logins: &JobLogins,
    (known_hosts, jumps): (&KnownHosts, &JumpUse),
    doing: &str,
    events: &mpsc::UnboundedSender<JobEvent>,
    warnings: &mut Vec<String>,
) -> Result<(Ready, String), HostState> {
    let target = host
        .work
        .target
        .clone()
        .ok_or_else(|| failed("there is nothing to connect it with".into()))?;
    let connection =
        FileConnection::open_unattended_using(target, known_hosts.clone(), jumps.clone(), |what| {
            let _ = events.send(JobEvent::WaitsFor {
                host: host.id.clone(),
                what,
            });
        })
        .await
        .map_err(|error| gated::not_opened(&error))?;
    *warnings = NegotiatedAlgorithms::login_warnings(connection.algorithms());
    // A lock while it logged in (#96): the connection is not the
    // manager's, so nothing refused it; it is closed before it is used.
    if logins.locked() {
        connection.close().await;
        return Err(failed(HOST_VAULT_LOCKED.into()));
    }
    let files = connection
        .start_files(host.work.definition.as_ref())
        .await
        .map_err(|error| failed(format!("its files cannot be reached: {error}")))?;
    Ok(match files {
        Files::Sftp { connection, sftp } => {
            let connection = Arc::new(connection);
            (
                Ready {
                    link: Link::sftp_on(sftp, &connection),
                    connection: Some(connection),
                },
                "Connected over SFTP.".to_string(),
            )
        }
        Files::Scp(scp) => {
            let said = format!(
                "This device offers no SFTP ({}): {doing} over SCP.",
                scp.no_sftp()
            );
            (
                Ready {
                    link: Link::scp(scp),
                    connection: None,
                },
                said,
            )
        }
    })
}

/// Something worth reporting while a transfer runs.
pub(super) enum Tick {
    /// `done` of `total` bytes moved (at most every [`PROGRESS_EVERY`]).
    Progress { done: u64, total: Option<u64> },
    /// An upload is being checked on the device.
    Verifying,
}

/// A transfer of a job must move [`PACE_BYTES`] in every one of these: far
/// below any real link, but a device that sends a byte now and then would
/// otherwise keep a scheduled job from ever ending.
const PACE_WINDOW: Duration = Duration::from_secs(30 * 60);
const PACE_BYTES: u64 = 64 * 1024;

/// Follows the transfer `id` to its outcome, reporting its progress at most
/// every [`PROGRESS_EVERY`]; one that hardly moves ([`PACE_WINDOW`]) is
/// stopped and has failed; cancelling the job cancels the transfer, and
/// the engine's outcome (with its partial file dealt with) is what comes
/// back.
pub(super) async fn await_outcome(
    transfers: &Transfers,
    id: TransferId,
    mut watch: TransferWatch,
    cancel: &mut watch::Receiver<bool>,
    mut tick: impl FnMut(Tick),
) -> Outcome {
    let mut sent_at: Option<Instant> = None;
    let mut unsent: Option<(u64, Option<u64>)> = None;
    let mut cancelling = false;
    let mut verifying = false;
    let mut too_slow = false;
    let mut pace = (0, Instant::now() + PACE_WINDOW);
    let ended = |outcome, too_slow| match outcome {
        Outcome::Cancelled { partial } if too_slow => Outcome::Failed {
            error: TransferError::TooSlow { after: PACE_WINDOW },
            partial,
        },
        outcome => outcome,
    };
    loop {
        let flush = sent_at.map_or_else(Instant::now, |at| at + PROGRESS_EVERY);
        tokio::select! {
            status = watch.changed() => match status {
                Some(Status::Finished(outcome)) => return ended(outcome, too_slow),
                None => match watch.status() {
                    Status::Finished(outcome) => return ended(outcome, too_slow),
                    _ => unreachable!("a watch ends finished"),
                },
                Some(Status::Running { done, total }) => {
                    if done.abs_diff(pace.0) >= PACE_BYTES {
                        pace = (done, Instant::now() + PACE_WINDOW);
                    }
                    if sent_at.is_some_and(|at| at.elapsed() < PROGRESS_EVERY) {
                        unsent = Some((done, total));
                    } else {
                        tick(Tick::Progress { done, total });
                        sent_at = Some(Instant::now());
                        unsent = None;
                    }
                }
                Some(Status::Verifying) => {
                    if !verifying {
                        verifying = true;
                        tick(Tick::Verifying);
                    }
                }
                Some(Status::Waiting | Status::Connecting) => {}
            },
            () = tokio::time::sleep_until(flush), if unsent.is_some() => {
                if let Some((done, total)) = unsent.take() {
                    tick(Tick::Progress { done, total });
                    sent_at = Some(Instant::now());
                }
            }
            // The check on the device has a limit of its own.
            () = tokio::time::sleep_until(pace.1), if !cancelling && !verifying => {
                cancelling = true;
                too_slow = true;
                transfers.cancel(id);
            }
            () = cancelled(cancel), if !cancelling => {
                cancelling = true;
                transfers.cancel(id);
            }
        }
    }
}

/// Closes the SFTP connection once the file is sent: the link's own handle
/// on it is weak, so this is the last one.
pub(super) async fn close_connection(connection: Option<Arc<FileConnection>>) {
    if let Some(connection) = connection.and_then(|shared| Arc::try_unwrap(shared).ok()) {
        connection.close().await;
    }
}

impl Sender {
    async fn run(
        mut self,
        mut host: PlannedHost,
        (logins, index): (Arc<JobLogins>, usize),
        place: Place,
        mut cancel: watch::Receiver<bool>,
    ) -> HostResult {
        // Read as the host starts, as for the other jobs (#89): a
        // destination taken from a definition from the workspace that is
        // not approved is never written to.
        if let Err(refused) = self.approved(&host) {
            return self.finish(host, refused, None);
        }
        // A pinned file (#159) is checked before anything is sent: other
        // bytes in its place never reach the device.
        if self.file.sha256.is_some() {
            let reference = tokio::select! {
                biased;
                () = cancelled(&mut cancel) => {
                    return self.finish(host, HostState::Cancelled, None);
                }
                reference = planned_reference(self.reference.clone()) => reference,
            };
            if let Some(Err(Reference::Changed(how))) = reference.as_deref() {
                let reason = changed_before(how);
                return self.finish(host, HostState::Failed { reason }, None);
            }
        }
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
            None => {
                let reason = HOST_VAULT_LOCKED.into();
                return self.finish(host, HostState::Failed { reason }, None);
            }
        }
        // It may have waited long for its place (#211).
        if let Err(refused) = self.approved(&host) {
            return self.finish(host, refused, None);
        }
        self.state(HostState::Connecting);
        let connect_cancel = cancel.clone();
        let ready = tokio::select! {
            // The cancel first, as in `HostRunner::run`.
            biased;
            () = cancelled(&mut cancel) => Err(HostState::Cancelled),
            ready = self.connect(&host, &logins, connect_cancel) => ready,
        };
        let (state, bytes) = match ready {
            Ok(ready) => self.send(&host, ready, &mut cancel).await,
            Err(state) => (or_cancelled(state, &cancel), None),
        };
        let result = self.finish(host, state, bytes);
        drop(permit);
        result
    }

    /// Whether `host` may still be sent to: its destination is not taken
    /// from a definition that is not approved now.
    fn approved(&self, host: &PlannedHost) -> Result<(), HostState> {
        let refused =
            super::refused_platform(&self.approvals, &host.work, "nothing was sent to it");
        refused.map_or(Ok(()), |reason| Err(failed(reason)))
    }

    /// Connects, reaches the host's files and, without overwrite, looks
    /// whether the file is there; the host's final state if it ends here.
    async fn connect(
        &mut self,
        host: &PlannedHost,
        logins: &JobLogins,
        cancel: watch::Receiver<bool>,
    ) -> Result<Ready, HostState> {
        let remote = remote(host);
        let (ready, said) = open_link(
            host,
            logins,
            (&self.known_hosts, &self.jumps),
            "sending",
            &self.events,
            &mut self.login_warnings,
        )
        .await?;
        self.line(&said);
        // The login took its time too: it may have asked a secret manager.
        if let Err(refused) = self.approved(host) {
            close_connection(ready.connection).await;
            return Err(refused);
        }
        if self.overwrite {
            return self.with_room(host, ready).await;
        }
        let size = self.file.size;
        let ended = match ready.link.presence(remote).await {
            Ok(Presence::Absent) => None,
            Ok(Presence::Exists { size: Some(found) }) if found == size => {
                Some(self.already_there(host, &ready.link, cancel).await)
            }
            Ok(Presence::Exists { size: Some(found) }) => Some(failed(format!(
                "a file of that name exists with another size ({found} bytes on the device, {size} to send); tick overwrite to replace it"
            ))),
            Ok(Presence::Exists { size: None }) => Some(failed(
                "a file of that name is there and the device does not say its size; tick overwrite to replace it".into(),
            )),
            Ok(Presence::CannotTell) => Some(failed(CANNOT_TELL.into())),
            Err(error) => Some(failed(format!(
                "whether the file is there could not be checked: {error}"
            ))),
        };
        match ended {
            None => self.with_room(host, ready).await,
            Some(state) => {
                close_connection(ready.connection).await;
                Err(state)
            }
        }
    }

    /// `ready`, unless its device says that the file does not fit (#686).
    /// One that cannot say is sent the file, and the output says so.
    async fn with_room(&mut self, host: &PlannedHost, ready: Ready) -> Result<Ready, HostState> {
        if self.ignore_space {
            return Ok(ready);
        }
        match space::room(host, &ready, self.file.size, &self.approvals).await {
            Room::Fine => {}
            Room::Unknown(reason) => self.line(&format!(
                "Whether the file fits is not known: {reason}. It is sent anyway."
            )),
            Room::Short(reason) => {
                close_connection(ready.connection).await;
                return Err(failed(reason));
            }
        }
        Ok(ready)
    }

    /// What becomes of a host that has a file of that name and size: it
    /// counts as done unless it is known not to be the file (#522).
    async fn already_there(
        &mut self,
        host: &PlannedHost,
        link: &Link,
        cancel: watch::Receiver<bool>,
    ) -> HostState {
        let remote = remote(host);
        let size = self.file.size;
        let how = self
            .approvals
            .gate_check(host.work.upload_check.clone(), host.work.listed.as_ref());
        let reason = match how {
            UploadCheck::Off => "checking uploads is off for this host".to_string(),
            UploadCheck::Unavailable(reason) => reason,
            UploadCheck::Command(command) => {
                self.line(&format!(
                    "{remote} is there with the same size ({size} bytes): checking it on the device."
                ));
                let reference = planned_reference(self.reference.clone()).await;
                let hashes = match reference.as_deref() {
                    Some(Ok(hashes)) => Some(hashes),
                    Some(Err(Reference::Changed(how))) => return failed(changed_before(how)),
                    Some(Err(Reference::Unreadable(_))) | None => None,
                };
                match check(link, &command, remote, hashes, cancel).await {
                    Ok(Verification::Verified { algorithm, hash }) => {
                        if let Ok(Some(note)) = link.upload_note(remote).await {
                            link.forget_upload(&note.path).await;
                        }
                        self.line(&format!(
                            "{remote} is already there with the same size ({size} bytes): nothing sent."
                        ));
                        self.line(&format!(
                            "Verified on the device: its {algorithm} checksum {hash} is the file's."
                        ));
                        return HostState::AlreadyThere;
                    }
                    Ok(Verification::NotVerified { reason }) => reason,
                    Ok(Verification::Off) => "it was not checked".to_string(),
                    Err(TransferError::ChecksumDiffers {
                        algorithm,
                        sent,
                        device,
                    }) => {
                        return failed(format!(
                            "a file of that name exists with the same size ({size} bytes) but is not the file to send: its {algorithm} checksum on the device is {device}, the file's is {sent}; tick overwrite to replace it"
                        ))
                    }
                    Err(error) => return failed(error.to_string()),
                }
            }
        };
        match link.upload_note(remote).await {
            Ok(None) => {
                self.line(&format!(
                    "{remote} is already there: same size ({size} bytes), not verified. Nothing sent."
                ));
                self.line(&format!("Not verified on the device: {reason}."));
                HostState::AlreadyThere
            }
            Ok(Some(note)) => failed(format!(
                "the file is there with the same size ({size} bytes), but its last upload {} and it could not be checked now ({reason}); tick overwrite to send it again",
                match (note.checking, note.cut_short) {
                    (true, _) => "is still being checked, or was never checked to its end",
                    (_, true) => "was cut short",
                    _ => "failed its checksum",
                }
            )),
            Err(error) => failed(format!(
                "the file is there with the same size ({size} bytes), but it could not be checked ({reason}), and what became of its last upload is not known: {error}"
            )),
        }
    }

    /// Sends the file through the engine, reporting progress; cancelling
    /// cancels the transfer and waits for the engine to deal with its
    /// partial file. The final state and the bytes sent.
    async fn send(
        &mut self,
        host: &PlannedHost,
        ready: Ready,
        cancel: &mut watch::Receiver<bool>,
    ) -> (HostState, Option<u64>) {
        let remote = remote(host);
        // SCP, and SFTP where the device cannot rename, write over the file
        // there as they go, so a pinned file is read again whole; a copy
        // beside it is compared before it takes its place. A file gone is the
        // engine's to say (it names the file).
        let whole = self.file.sha256.is_some()
            && (self.overwrite || ready.link.protocol() == Protocol::Scp);
        let file = self.file.clone();
        let changed = tokio::task::spawn_blocking(move || match whole {
            true => match planned_hashes(&file) {
                Err(Reference::Changed(how)) => Some(how),
                _ => None,
            },
            false => {
                let metadata = std::fs::metadata(&file.path).ok()?;
                differs(&file, &metadata)
            }
        })
        .await
        .unwrap_or_else(|error| Some(error.to_string()));
        if let Some(how) = changed {
            close_connection(ready.connection).await;
            return (failed(changed_before(&how)), None);
        }
        self.state(HostState::Running);
        self.line(&format!("Sending {} to {remote}.", self.file.name));
        let key = host.id.as_str();
        self.transfers.connect(key, ready.link);
        // The platform's checksum command is sent out of sight: only as an
        // approved definition's (#166).
        let check = self
            .approvals
            .gate_check(host.work.upload_check.clone(), host.work.listed.as_ref());
        let mut transfer = Transfer::upload(&self.file.path, remote)
            .in_place(self.overwrite)
            .ignore_space(self.ignore_space)
            .checking(check);
        if let Some(pinned) = &self.file.sha256 {
            transfer = transfer.of_content(pinned.clone());
        }
        let (id, watch) = self.transfers.add(key, transfer);
        let transfers = self.transfers.clone();
        let outcome = await_outcome(&transfers, id, watch, cancel, |tick| match tick {
            Tick::Progress { done, total } => self.progress(done, total),
            Tick::Verifying => self.line(&format!("Sent {remote}: checking it on the device.")),
        })
        .await;
        self.transfers.close(key);
        close_connection(ready.connection).await;
        match outcome {
            Outcome::Done(done) => {
                self.line(&format!(
                    "Sent {} bytes to {remote}; {}.",
                    done.bytes, done.size
                ));
                if let Some(note) = done.placed.note() {
                    self.line(&format!("Note: {note}."));
                }
                match &done.verification {
                    Verification::Off => {}
                    Verification::Verified { algorithm, hash } => self.line(&format!(
                        "Verified on the device: its {algorithm} checksum {hash} is the file's."
                    )),
                    Verification::NotVerified { reason } => {
                        self.line(&format!("Not verified on the device: {reason}."));
                    }
                }
                match self.checked(&done, cancel).await {
                    None => (HostState::Done, Some(done.bytes)),
                    Some(reason) => (failed(reason), None),
                }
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
        }
    }

    /// Whether what was sent is the file pre-flight read, by its hashes:
    /// `None` if it is, or if that cannot be told (said in the output);
    /// else why the host fails. What was sent stays on the device.
    async fn checked(&mut self, done: &Done, cancel: &mut watch::Receiver<bool>) -> Option<String> {
        let reference = tokio::select! {
            reference = planned_reference(self.reference.clone()) => reference,
            () = cancelled(cancel) => {
                self.line("Not checked against the file pre-flight read: the job was cancelled first.");
                return None;
            }
        };
        match reference.as_deref() {
            Some(Ok(planned)) => match &done.hashes {
                Some(sent) if sent != planned => Some(format!(
                    "the file changed while it was sent: the device got another file than the one pre-flight read (SHA-256 {} sent, {} planned); what was sent was left on the device",
                    sent.sha256, planned.sha256
                )),
                _ => None,
            },
            Some(Err(Reference::Changed(how))) => Some(format!(
                "the file changed during the run ({how}), so what was sent may not be the file pre-flight read; it was left on the device"
            )),
            Some(Err(Reference::Unreadable(error))) => {
                self.line(&format!(
                    "Not checked against the file pre-flight read: it could not be read again ({error})."
                ));
                None
            }
            None => None,
        }
    }

    fn finish(mut self, host: PlannedHost, state: HostState, bytes: Option<u64>) -> HostResult {
        if let HostState::Failed { reason } = &state {
            self.line(&format!("Failed: {reason}"));
        }
        self.state(state.clone());
        HostResult {
            output: self.output,
            bytes,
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

    fn progress(&self, done: u64, total: Option<u64>) {
        let _ = self.events.send(JobEvent::Progress {
            host: self.id.clone(),
            done,
            total,
        });
    }

    fn state(&self, state: HostState) {
        let _ = self.events.send(JobEvent::State {
            host: self.id.clone(),
            state,
        });
    }
}

/// The path the file gets on `host`.
pub(super) fn remote(host: &PlannedHost) -> &str {
    host.work
        .remote
        .as_deref()
        .expect("a file job plans each host's destination")
}

pub(super) fn failed(reason: String) -> HostState {
    HostState::Failed { reason }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::files::{Connect, Connecting};

    /// A device that keeps the app busy and never gives anything.
    struct Never;

    impl Connect for Never {
        fn connect(&self) -> Connecting<'_> {
            Box::pin(std::future::pending())
        }
    }

    #[tokio::test(start_paused = true)]
    async fn a_transfer_that_does_not_move_ends_without_anybody_stopping_it() {
        let folder = tempfile::TempDir::new().unwrap();
        let transfers = Transfers::new();
        transfers.connect("r1", Link::scp(Never));
        let download = Transfer::download("flash:x", folder.path().join("x"));
        let (id, watch) = transfers.add("r1", download);
        let (_stop, mut cancel) = watch::channel(false);
        let began = Instant::now();
        let outcome = await_outcome(&transfers, id, watch, &mut cancel, |_| {}).await;
        assert!(began.elapsed() < PACE_WINDOW * 2);
        match outcome {
            Outcome::Failed { error, .. } => {
                assert_eq!(error, TransferError::TooSlow { after: PACE_WINDOW });
                assert!(error.to_string().contains("30 minutes"), "{error}");
            }
            other => panic!("expected a failure, got {other:?}"),
        }
    }
}
